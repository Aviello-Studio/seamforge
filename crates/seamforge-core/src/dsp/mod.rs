mod biquad;
mod cache;
mod candidates;
mod features;
pub mod full_loop;
pub mod key;
pub mod loudness;
mod math;
mod rhythm;
mod seam;
pub mod stretch;
pub mod transition;
mod types;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};
use crate::par::prelude::*;

use self::cache::extract_features_and_rhythm_cached;
use self::math::check_cancelled;
use self::types::LONG_TRACK_SEC;

pub use cache::TrackAnalysisCache;
pub use full_loop::{
    FullLoopConfig, FullLoopRenderParams, FullLoopStrategy, FullTrackLoopResult, LoopScope,
    compute_full_loop_preview, find_full_track_loops, find_full_track_loops_with_cache,
    render_full_track_loop,
};
pub use seam::{
    compute_seam_preview, render_loop_and_preview, render_seamless_loop, snap_to_zero_crossing,
};
pub use transition::{
    TransitionAnalysisResult, TransitionCandidate, TransitionConfig, TransitionPreviewData,
    TransitionRenderParams, TransitionStyle, analyze_transition, analyze_transition_with_cache,
    render_transition, render_transition_with_cache,
};
pub use types::{
    ANALYSIS_STAGE_KEYS, AnalysisConfig, AnalysisMode, AnalysisRegime, AnalysisResult,
    AnalysisStage, CandidateDiagnostics, CrossfadeCurve, LoopCandidate, LoopTiming,
    ProgressCallback, RenderedLoop, RenderedLoopMeta, SeamMetrics, SeamPreviewData,
};

const MAX_FINAL_CANDIDATES: usize = 8;

pub fn find_musical_loops(
    data: &AudioData,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<AnalysisResult, AppError> {
    find_musical_loops_with_config(data, &AnalysisConfig::default(), cancel, on_progress)
}

pub fn find_musical_loops_with_config(
    data: &AudioData,
    config: &AnalysisConfig,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<AnalysisResult, AppError> {
    let mut cache = TrackAnalysisCache::default();
    find_musical_loops_with_cache(data, config, &mut cache, cancel, on_progress)
}

pub fn find_musical_loops_with_cache(
    data: &AudioData,
    config: &AnalysisConfig,
    cache: &mut TrackAnalysisCache,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<AnalysisResult, AppError> {
    let total_frames = validate_uniform_channels(&data.channels)?;
    if data.channels.is_empty() || total_frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if config
        .min_loop_sec
        .is_some_and(|v| !v.is_finite() || v < 0.0)
    {
        return Err(AppError::InvalidRange(
            "min_loop_sec must be a finite non-negative number".to_string(),
        ));
    }

    check_cancelled(cancel)?;
    on_progress(0.03, AnalysisStage::Preparing);

    let sr = data.sample_rate as f64;
    let duration = total_frames as f64 / sr;
    let min_frame_size = features::main_frame_size(data.sample_rate);

    if total_frames < min_frame_size || duration < 0.6 {
        on_progress(1.0, AnalysisStage::Done);
        return Ok(build_fallback_result(duration, data.sample_rate, None));
    }

    let (feat, rhythm_res) = extract_features_and_rhythm_cached(
        data,
        config.mode,
        cache,
        cancel,
        on_progress,
        0.08,
        0.30,
    )?;

    check_cancelled(cancel)?;
    on_progress(0.56, AnalysisStage::Candidates);

    let raw_pool = candidates::discover_candidates(
        &feat,
        &rhythm_res,
        config.mode,
        duration,
        config.min_loop_sec,
    );

    check_cancelled(cancel)?;
    on_progress(0.68, AnalysisStage::Candidates);

    if raw_pool.is_empty() {
        on_progress(1.0, AnalysisStage::Done);
        return Ok(build_fallback_result(
            duration,
            data.sample_rate,
            Some(&rhythm_res),
        ));
    }

    check_cancelled(cancel)?;
    on_progress(0.78, AnalysisStage::SeamAlign);

    let total_candidates = raw_pool.len();
    let done_candidates = AtomicUsize::new(0);
    let progress_stride = (total_candidates / 12).max(1);
    let track_stats = seam::TrackSeamStats::from_features(&feat);
    let scorer = seam::SeamScorer {
        data,
        feat: &feat,
        beat_times: &rhythm_res.beat_times,
        bpm: rhythm_res.bpm,
        beats_per_bar: rhythm_res.beats_per_bar,
        downbeat_offset: rhythm_res.downbeat_offset,
        max_crossfade_ms: config.max_crossfade_ms,
        allow_long_span: false,
        track_stats: &track_stats,
    };

    let evaluated_res: Result<Vec<seam::EvaluatedCandidate>, AppError> = raw_pool
        .par_iter()
        .map_init(seam::SeamEvalScratch::new, |scratch, raw| {
            check_cancelled(cancel)?;
            let res = scorer.score(raw, scratch);
            let done = done_candidates.fetch_add(1, Ordering::Relaxed) + 1;
            if done == total_candidates || done.is_multiple_of(progress_stride) {
                let frac = (done as f32 / total_candidates as f32).clamp(0.0, 1.0);
                on_progress(0.78 + 0.16 * frac, AnalysisStage::SeamAlign);
            }
            Ok(res)
        })
        .collect();

    let mut evaluated = evaluated_res?;
    check_cancelled(cancel)?;
    on_progress(0.95, AnalysisStage::Ranking);

    evaluated.sort_by(|a, b| {
        b.raw_score
            .total_cmp(&a.raw_score)
            .then_with(|| b.loop_duration.total_cmp(&a.loop_duration))
    });

    let mut final_candidates: Vec<LoopCandidate> = Vec::with_capacity(MAX_FINAL_CANDIDATES);
    let mut deferred_for_diversity: Vec<seam::EvaluatedCandidate> = Vec::new();
    let enforce_duration_diversity = duration > LONG_TRACK_SEC;

    for cand in evaluated {
        if is_near_duplicate(&final_candidates, &cand) {
            continue;
        }
        if enforce_duration_diversity && !final_candidates.is_empty() {
            let same_band = final_candidates
                .iter()
                .filter(|kept| {
                    let max_d = kept.loop_duration.max(cand.loop_duration).max(1e-6);
                    (kept.loop_duration - cand.loop_duration).abs() <= 0.25 * max_d
                })
                .count();
            if same_band >= 2 {
                deferred_for_diversity.push(cand);
                continue;
            }
        }
        final_candidates.push(to_loop_candidate((final_candidates.len() + 1) as u32, cand));
        if final_candidates.len() >= MAX_FINAL_CANDIDATES {
            break;
        }
    }

    for cand in deferred_for_diversity {
        if final_candidates.len() >= MAX_FINAL_CANDIDATES {
            break;
        }
        if !is_near_duplicate(&final_candidates, &cand) {
            final_candidates.push(to_loop_candidate((final_candidates.len() + 1) as u32, cand));
        }
    }

    on_progress(1.0, AnalysisStage::Done);
    Ok(AnalysisResult {
        bpm: (rhythm_res.bpm * 10.0).round() / 10.0,
        beats_per_bar: rhythm_res.beats_per_bar,
        beat_times: rhythm_res.beat_times.clone(),
        candidates: final_candidates,
        downbeat_offset: rhythm_res.downbeat_offset,
        regime: rhythm_res.regime,
        meter_confidence: rhythm_res.meter_confidence,
        bpm_confidence: rhythm_res.bpm_confidence,
        duration_sec: duration,
        sample_rate: data.sample_rate,
    })
}

fn is_near_duplicate(kept: &[LoopCandidate], cand: &seam::EvaluatedCandidate) -> bool {
    kept.iter()
        .any(|c| (c.start - cand.start).abs() < 0.35 && (c.end - cand.end).abs() < 0.35)
}

fn to_loop_candidate(id: u32, cand: seam::EvaluatedCandidate) -> LoopCandidate {
    LoopCandidate {
        id,
        start: cand.start,
        end: cand.end,
        loop_duration: cand.loop_duration,
        confidence: cand.confidence,
        crossfade_ms: cand.crossfade_ms,
        curve: cand.curve,
        bars: cand.bars,
        diagnostics: cand.diagnostics,
        seam_metrics: cand.seam_metrics,
        bar_phase: cand.bar_phase,
    }
}

fn build_fallback_result(
    duration: f64,
    sample_rate: u32,
    rhythm: Option<&rhythm::RhythmAnalysis>,
) -> AnalysisResult {
    let (bpm, bpm_confidence, beats_per_bar, downbeat_offset, meter_confidence, regime, beat_times) =
        match rhythm {
            Some(r) => (
                r.bpm,
                r.bpm_confidence,
                r.beats_per_bar,
                r.downbeat_offset,
                r.meter_confidence,
                r.regime,
                r.beat_times.clone(),
            ),
            None => (
                120.0,
                0.0,
                4,
                0,
                0.0,
                AnalysisRegime::BeatlessContinuous,
                Vec::new(),
            ),
        };
    let crossfade_ms = ((duration * 40.0).clamp(8.0, 60.0)).round();
    let fade_sec = (crossfade_ms / 1000.0).min(duration * 0.25);
    let loop_duration = (duration - fade_sec).max(0.0);

    AnalysisResult {
        bpm: (bpm * 10.0).round() / 10.0,
        beats_per_bar,
        beat_times,
        candidates: vec![LoopCandidate {
            id: 1,
            start: 0.0,
            end: duration,
            loop_duration,
            confidence: 45,
            crossfade_ms,
            curve: CrossfadeCurve::EqualPower,
            bars: None,
            diagnostics: CandidateDiagnostics {
                harmony: 0.5,
                recurrence: 0.5,
                rhythm: 0.5,
                phase: 0.5,
                timbre: 0.5,
            },
            seam_metrics: SeamMetrics::default(),
            bar_phase: 0,
        }],
        downbeat_offset,
        regime,
        meter_confidence,
        bpm_confidence,
        duration_sec: duration,
        sample_rate,
    }
}

#[cfg(test)]
mod tests;

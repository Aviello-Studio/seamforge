mod bounds;
mod discover;
mod preview;
mod render;
#[cfg(test)]
mod tests;
mod types;

use std::sync::atomic::AtomicBool;

use self::bounds::detect_active_bounds;
use self::discover::{discover_edge_wrap_candidates, discover_tail_foldback_candidates};
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{
    ExtractedFeatures, extract_features_with_progress, main_frame_size, precondition_audio,
};
use crate::dsp::key::{KeyMode, MusicalKey, estimate_key_from_frames};
use crate::dsp::math::check_cancelled;
use crate::dsp::rhythm::{RhythmAnalysis, analyze_rhythm};
use crate::dsp::seam::{EvaluatedCandidate, SeamEvalScratch, SeamScorer, TrackSeamStats};
use crate::dsp::types::{
    AnalysisRegime, AnalysisStage, CandidateDiagnostics, CrossfadeCurve, LoopCandidate,
    ProgressCallback, SeamMetrics,
};
use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};
use crate::par::prelude::*;

pub use self::render::{compute_full_loop_preview, render_full_track_loop};
pub use self::types::{
    DEFAULT_TAIL_MS, FullLoopConfig, FullLoopRenderParams, FullLoopStrategy, FullTrackLoopResult,
    LoopScope, MAX_MICRO_STRETCH, MAX_TAIL_MS, MIN_MICRO_STRETCH, MIN_TAIL_MS,
};

const MAX_FULL_LOOP_CANDIDATES: usize = 6;

/// Analyzes an audio track for full-track seamless looping (`EdgeWrap` or `TailFoldback`),
/// detecting active audio bounds, musical key, rhythm, and ranked full-length candidates.
pub fn find_full_track_loops(
    data: &AudioData,
    config: &FullLoopConfig,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<FullTrackLoopResult, AppError> {
    let total_frames = validate_uniform_channels(&data.channels)?;
    if data.channels.is_empty() || total_frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    check_cancelled(cancel)?;
    on_progress(0.04, AnalysisStage::Preparing);

    let sr = data.sample_rate as f64;
    let duration = total_frames as f64 / sr;
    let (active_start, active_end) = detect_active_bounds(&data.channels, data.sample_rate);
    let pre = precondition_audio(&data.channels, data.sample_rate);
    let min_frame_size = main_frame_size(data.sample_rate);

    if total_frames < min_frame_size || duration < 0.6 {
        drop(pre);
        on_progress(1.0, AnalysisStage::Done);
        return Ok(short_fallback_result(
            duration,
            data.sample_rate,
            active_start,
            active_end,
            config,
        ));
    }

    check_cancelled(cancel)?;
    on_progress(0.10, AnalysisStage::Features);
    let feat = extract_features_with_progress(&pre, cancel, on_progress)?;
    let key = estimate_key_from_frames(&feat.frames);

    check_cancelled(cancel)?;
    on_progress(0.35, AnalysisStage::Tempo);
    let rhythm = analyze_rhythm(&pre, &feat, config.mode, cancel)?;
    drop(pre);

    check_cancelled(cancel)?;
    on_progress(0.60, AnalysisStage::Candidates);
    let raw_pool = match config.strategy {
        FullLoopStrategy::EdgeWrap => {
            discover_edge_wrap_candidates(&feat, &rhythm, active_start, active_end, duration)
        }
        FullLoopStrategy::TailFoldback => {
            discover_tail_foldback_candidates(&feat, &rhythm, active_start, active_end, duration)
        }
    };

    check_cancelled(cancel)?;
    on_progress(0.76, AnalysisStage::SeamAlign);
    let evaluated = evaluate_pool(data, &feat, &rhythm, &raw_pool, config.strategy, cancel)?;

    check_cancelled(cancel)?;
    on_progress(0.95, AnalysisStage::Ranking);
    let mut candidates = select_diverse_candidates(evaluated, active_start, active_end);
    if candidates.is_empty() {
        candidates.push(fallback_candidate(
            active_start,
            active_end,
            config.strategy,
        ));
    }

    let best = &candidates[0];
    let recommended_micro_stretch = compute_recommended_micro_stretch(best, &rhythm, config);
    let recommended_tail_ms = compute_recommended_tail_ms(best, active_end, config);
    let (bpm_opt, bpb_opt) = if rhythm.regime == AnalysisRegime::BeatlessContinuous {
        (None, None)
    } else {
        (
            Some((rhythm.bpm * 10.0).round() / 10.0),
            Some(rhythm.beats_per_bar),
        )
    };

    on_progress(1.0, AnalysisStage::Done);
    Ok(FullTrackLoopResult {
        bpm: bpm_opt,
        beats_per_bar: bpb_opt,
        beat_times: rhythm.beat_times,
        downbeat_offset: rhythm.downbeat_offset as u32,
        regime: rhythm.regime,
        key,
        duration_sec: duration,
        sample_rate: data.sample_rate,
        active_start_sec: active_start,
        active_end_sec: active_end,
        candidates,
        recommended_micro_stretch,
        recommended_tail_ms,
    })
}

fn evaluate_pool(
    data: &AudioData,
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    raw_pool: &[RawCandidate],
    strategy: FullLoopStrategy,
    cancel: &AtomicBool,
) -> Result<Vec<EvaluatedCandidate>, AppError> {
    if raw_pool.is_empty() {
        return Ok(Vec::new());
    }
    let track_stats = TrackSeamStats::from_features(feat);
    let scorer = SeamScorer {
        data,
        feat,
        beat_times: &rhythm.beat_times,
        bpm: rhythm.bpm,
        beats_per_bar: rhythm.beats_per_bar,
        downbeat_offset: rhythm.downbeat_offset,
        max_crossfade_ms: if strategy == FullLoopStrategy::TailFoldback {
            Some(80)
        } else {
            None
        },
        track_stats: &track_stats,
    };

    raw_pool
        .par_iter()
        .map_init(SeamEvalScratch::new, |scratch, raw| {
            check_cancelled(cancel)?;
            let mut eval = scorer.score(raw, scratch);
            if strategy == FullLoopStrategy::TailFoldback {
                eval.start = raw.start_sec;
                eval.end = raw.end_sec;
                eval.loop_duration = (raw.end_sec - raw.start_sec).max(0.0);
                eval.bars = compute_bar_count(
                    eval.loop_duration,
                    rhythm.bpm,
                    rhythm.beats_per_bar,
                    raw.regime,
                );
                eval.raw_score = (0.55 * raw.musical_score + 0.45 * eval.raw_score).clamp(0.0, 1.0);
                eval.confidence = (10.0 + eval.raw_score * 89.0).round().clamp(1.0, 99.0) as u8;
            }
            Ok(eval)
        })
        .collect()
}

fn select_diverse_candidates(
    mut evaluated: Vec<EvaluatedCandidate>,
    active_start: f64,
    active_end: f64,
) -> Vec<LoopCandidate> {
    let active_span = (active_end - active_start).max(1e-3);
    evaluated.sort_by(|a, b| {
        let sa = a.raw_score + 0.06 * (a.loop_duration / active_span).clamp(0.0, 1.0);
        let sb = b.raw_score + 0.06 * (b.loop_duration / active_span).clamp(0.0, 1.0);
        sb.total_cmp(&sa)
            .then_with(|| b.loop_duration.total_cmp(&a.loop_duration))
    });

    let mut out: Vec<LoopCandidate> = Vec::with_capacity(MAX_FULL_LOOP_CANDIDATES);
    for cand in evaluated {
        let dup = out
            .iter()
            .any(|k| (k.start - cand.start).abs() < 0.30 && (k.end - cand.end).abs() < 0.30);
        if dup {
            continue;
        }
        out.push(LoopCandidate {
            id: (out.len() + 1) as u32,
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
        });
        if out.len() >= MAX_FULL_LOOP_CANDIDATES {
            break;
        }
    }
    out
}

fn compute_recommended_micro_stretch(
    best: &LoopCandidate,
    rhythm: &RhythmAnalysis,
    config: &FullLoopConfig,
) -> f64 {
    if config.strategy != FullLoopStrategy::EdgeWrap
        || !config.enable_micro_stretch
        || rhythm.regime != AnalysisRegime::Metered
        || rhythm.bpm_confidence < 0.35
        || rhythm.bpm <= 1.0
    {
        return 1.0;
    }

    let bar_sec = (60.0 / rhythm.bpm) * rhythm.beats_per_bar.max(1) as f64;
    let bars_target = (best.loop_duration / bar_sec).round().max(1.0);
    let delta_sec = bars_target * bar_sec - best.loop_duration;
    if delta_sec.abs() < 0.004 {
        return 1.0;
    }

    let phrase_sec = micro_stretch_phrase_sec(best.loop_duration);
    if phrase_sec <= 0.25 || phrase_sec + delta_sec <= 0.1 {
        return 1.0;
    }
    let ratio = phrase_sec / (phrase_sec + delta_sec);
    if (MIN_MICRO_STRETCH..=MAX_MICRO_STRETCH).contains(&ratio) {
        (ratio * 10_000.0).round() / 10_000.0
    } else {
        1.0
    }
}

fn compute_recommended_tail_ms(
    best: &LoopCandidate,
    active_end: f64,
    config: &FullLoopConfig,
) -> f64 {
    let max_tail = config.clamped_tail_ms();
    if config.strategy != FullLoopStrategy::TailFoldback {
        return max_tail;
    }
    let post_end_ms = (active_end - best.end).max(0.0) * 1000.0;
    if post_end_ms >= MIN_TAIL_MS {
        post_end_ms.clamp(MIN_TAIL_MS, max_tail).round()
    } else {
        max_tail
    }
}

fn fallback_candidate(start: f64, end: f64, strategy: FullLoopStrategy) -> LoopCandidate {
    let span = (end - start).max(0.0);
    let crossfade_ms = if strategy == FullLoopStrategy::TailFoldback {
        (span * 25.0).clamp(8.0, 60.0).round()
    } else {
        (span * 40.0).clamp(8.0, 80.0).round()
    };
    let loop_duration = if strategy == FullLoopStrategy::TailFoldback {
        span
    } else {
        (span - (crossfade_ms / 1000.0).min(span * 0.25)).max(0.0)
    };
    LoopCandidate {
        id: 1,
        start,
        end,
        loop_duration,
        confidence: 50,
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
    }
}

pub(super) fn micro_stretch_phrase_sec(region_sec: f64) -> f64 {
    8.0f64.min(region_sec * 0.40)
}

fn compute_bar_count(
    loop_duration: f64,
    bpm: f64,
    beats_per_bar: u32,
    regime: AnalysisRegime,
) -> Option<u32> {
    if regime == AnalysisRegime::BeatlessContinuous || bpm <= 1.0 {
        return None;
    }
    let bar_sec = (60.0 / bpm) * beats_per_bar.max(1) as f64;
    let bars_exact = loop_duration / bar_sec;
    let bars_rounded = bars_exact.round();
    if bars_rounded >= 1.0 && (bars_exact - bars_rounded).abs() <= 0.18 {
        Some(bars_rounded as u32)
    } else {
        None
    }
}

fn short_fallback_result(
    duration: f64,
    sample_rate: u32,
    active_start: f64,
    active_end: f64,
    config: &FullLoopConfig,
) -> FullTrackLoopResult {
    FullTrackLoopResult {
        bpm: None,
        beats_per_bar: None,
        beat_times: Vec::new(),
        downbeat_offset: 0,
        regime: AnalysisRegime::BeatlessContinuous,
        key: MusicalKey::new(0, KeyMode::Major, 0.0),
        duration_sec: duration,
        sample_rate,
        active_start_sec: active_start,
        active_end_sec: active_end,
        candidates: vec![fallback_candidate(
            active_start,
            active_end,
            config.strategy,
        )],
        recommended_micro_stretch: 1.0,
        recommended_tail_ms: config.clamped_tail_ms(),
    }
}

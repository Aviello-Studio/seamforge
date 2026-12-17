mod bounds;
mod discover;
mod discover_foldback;
mod dj_wrap;
mod dj_wrap_mix;
mod dj_wrap_plan;
#[cfg(test)]
mod dj_wrap_tests;
mod foldback;
mod preview;
mod render;
#[cfg(test)]
mod render_tests;
mod score_pair;
#[cfg(test)]
mod tests;
mod types;

use std::sync::atomic::AtomicBool;

use self::bounds::{
    BodyBounds, detect_active_bounds, estimate_decay_tail_ms, estimate_musical_body_bounds,
};
use self::discover::discover_edge_wrap_candidates;
use self::discover_foldback::discover_tail_foldback_candidates;
use self::dj_wrap::promote_full_track_wrap_fade;
use self::dj_wrap_plan::is_natural_seam;
use self::types::{FullLoopRawCandidate, fallback_candidate, short_fallback_result};
use crate::dsp::cache::{TrackAnalysisCache, extract_features_and_rhythm_cached};
use crate::dsp::features::{ExtractedFeatures, main_frame_size};
use crate::dsp::key::estimate_key_from_frames;
use crate::dsp::math::check_cancelled;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::seam::{EvaluatedCandidate, SeamEvalScratch, SeamScorer, TrackSeamStats};
use crate::dsp::types::{AnalysisRegime, AnalysisStage, LoopCandidate, ProgressCallback};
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
    let mut cache = TrackAnalysisCache::default();
    find_full_track_loops_with_cache(data, config, &mut cache, cancel, on_progress)
}

/// Cache-aware counterpart of `find_full_track_loops` that reuses previously extracted features
/// and rhythm analysis across scope/strategy toggles.
pub fn find_full_track_loops_with_cache(
    data: &AudioData,
    config: &FullLoopConfig,
    cache: &mut TrackAnalysisCache,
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
    let min_frame_size = main_frame_size(data.sample_rate);

    if total_frames < min_frame_size || duration < 0.6 {
        on_progress(1.0, AnalysisStage::Done);
        return Ok(short_fallback_result(
            duration,
            data.sample_rate,
            active_start,
            active_end,
            config,
        ));
    }

    let (feat, rhythm) = extract_features_and_rhythm_cached(
        data,
        config.mode,
        cache,
        cancel,
        on_progress,
        0.10,
        0.35,
    )?;
    let key = estimate_key_from_frames(&feat.frames);

    check_cancelled(cancel)?;
    on_progress(0.60, AnalysisStage::Candidates);
    let body = estimate_musical_body_bounds(&feat, active_start, active_end);
    let raw_pool = match config.strategy {
        FullLoopStrategy::EdgeWrap => discover_edge_wrap_candidates(
            &feat,
            &rhythm,
            config.mode,
            active_start,
            active_end,
            body,
            duration,
        ),
        FullLoopStrategy::TailFoldback => discover_tail_foldback_candidates(
            &feat,
            &rhythm,
            active_start,
            active_end,
            body,
            duration,
        ),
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
    let recommended_tail_ms = compute_recommended_tail_ms(&feat, best, active_end, body, config);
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
        beat_times: rhythm.beat_times.clone(),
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
    raw_pool: &[FullLoopRawCandidate],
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
        allow_long_span: true,
        track_stats: &track_stats,
    };

    let scored: Result<Vec<Option<EvaluatedCandidate>>, AppError> = raw_pool
        .par_iter()
        .map_init(SeamEvalScratch::new, |scratch, item| {
            check_cancelled(cancel)?;
            let raw = &item.raw;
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
                let clean_musical =
                    (raw.musical_score - raw.seam_penalty - 0.30 * raw.mid_vocal_cut)
                        .clamp(0.0, 1.0);
                eval.raw_score = (0.55 * clean_musical + 0.45 * eval.raw_score).clamp(0.0, 1.0);
                eval.confidence = (10.0 + eval.raw_score * 89.0).round().clamp(1.0, 99.0) as u8;
                Ok(Some(eval))
            } else if item.from_ssm {
                // SSM candidates exist solely to surface genuine recurring seamless sections;
                // drop non-matching SSM pairs so only overlap-trajectory edge pairs drive DJ wraps.
                if is_natural_seam(&eval, raw) {
                    Ok(Some(eval))
                } else {
                    Ok(None)
                }
            } else {
                promote_full_track_wrap_fade(&mut eval, raw, rhythm);
                Ok(Some(eval))
            }
        })
        .collect();
    Ok(scored?.into_iter().flatten().collect())
}

fn select_diverse_candidates(
    mut evaluated: Vec<EvaluatedCandidate>,
    active_start: f64,
    active_end: f64,
) -> Vec<LoopCandidate> {
    let active_span = (active_end - active_start).max(1e-3);
    evaluated.sort_by(|a, b| {
        let cov_w = |c: &EvaluatedCandidate| {
            if c.crossfade_ms >= dj_wrap::DJ_WRAP_MIN_MS {
                0.04
            } else {
                0.14
            }
        };
        let sa = a.raw_score + cov_w(a) * (a.loop_duration / active_span).clamp(0.0, 1.0);
        let sb = b.raw_score + cov_w(b) * (b.loop_duration / active_span).clamp(0.0, 1.0);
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
        || best.crossfade_ms >= dj_wrap::DJ_WRAP_MIN_MS
        || rhythm.regime != AnalysisRegime::Metered
        || rhythm.bpm_confidence < 0.35
        || rhythm.bpm <= 1.0
    {
        return 1.0;
    }

    let bar_sec = (60.0 / rhythm.bpm) * rhythm.beats_per_bar.max(1) as f64;
    let bars_target = (best.loop_duration / bar_sec).round().max(1.0);
    let delta_sec = bars_target * bar_sec - best.loop_duration;
    // Skip vocoder micro-stretch when the WSOLA-aligned loop is already tight on the bar grid
    // (< 14 ms) so we never smear transients or disturb sub-bass phase lock unnecessarily.
    if delta_sec.abs() < 0.014 {
        return 1.0;
    }

    let phrase_sec = micro_stretch_phrase_sec(best.loop_duration);
    if phrase_sec <= 0.25 || phrase_sec + delta_sec <= 0.1 {
        return 1.0;
    }
    let ratio = phrase_sec / (phrase_sec + delta_sec);
    if (MIN_MICRO_STRETCH..=MAX_MICRO_STRETCH).contains(&ratio) && (ratio - 1.0).abs() <= 0.015 {
        (ratio * 10_000.0).round() / 10_000.0
    } else {
        1.0
    }
}

fn compute_recommended_tail_ms(
    feat: &ExtractedFeatures,
    best: &LoopCandidate,
    active_end: f64,
    body: BodyBounds,
    config: &FullLoopConfig,
) -> f64 {
    let max_tail = config.clamped_tail_ms();
    if config.strategy != FullLoopStrategy::TailFoldback {
        return max_tail;
    }
    estimate_decay_tail_ms(feat, best.end, active_end, body.p85_rms_db, max_tail)
}

pub(super) fn micro_stretch_phrase_sec(region_sec: f64) -> f64 {
    8.0f64.min(region_sec * 0.40)
}

fn compute_bar_count(
    loop_duration: f64,
    bpm: f64,
    bpb: u32,
    regime: AnalysisRegime,
) -> Option<u32> {
    if regime == AnalysisRegime::BeatlessContinuous || bpm <= 1.0 {
        return None;
    }
    let bar_sec = (60.0 / bpm) * bpb.max(1) as f64;
    let bars_exact = loop_duration / bar_sec;
    let bars_rounded = bars_exact.round();
    (bars_rounded >= 1.0 && (bars_exact - bars_rounded).abs() <= 0.18)
        .then_some(bars_rounded as u32)
}

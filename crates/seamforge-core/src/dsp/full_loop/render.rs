use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::dj_wrap::{DJ_WRAP_MIN_MS, DjWrapSpec, preview_dj_edge_wrap, render_dj_edge_wrap};
use super::foldback::{preview_tail_foldback, render_tail_foldback};
use super::micro_stretch_phrase_sec;
use super::preview::build_micro_stretch_seam_window;
use super::{FullLoopRenderParams, FullLoopStrategy, MAX_MICRO_STRETCH, MIN_MICRO_STRETCH};
use crate::dsp::loudness::apply_soft_limiter;
use crate::dsp::math::check_cancelled;
use crate::dsp::seam::{compute_seam_preview, render_loop_and_preview};
use crate::dsp::stretch::time_stretch_pitch_shift;
use crate::dsp::types::{RenderedLoop, SeamPreviewData};
use crate::error::AppError;
use crate::model::{finite_or_zero, validate_uniform_channels};

const LIMITER_CEILING_DBTP: f32 = -1.0;
const MICRO_STRETCH_EPS: f64 = 1e-4;
const SPLICE_XFADE_SEC: f64 = 0.015;

/// Renders a full-track seamless loop using either `EdgeWrap` (DJ multi-bar wrap or optional
/// final-phrase micro-stretch with dual-band crossfade) or `TailFoldback` (100% body preservation
/// with cosine-folded reverb tail and `-1.0 dBTP` soft peak limiting).
pub fn render_full_track_loop(
    channels: &[Vec<f32>],
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let total_frames = validate_render_inputs(channels, sample_rate, params)?;
    check_cancelled(cancel)?;

    match params.strategy {
        FullLoopStrategy::EdgeWrap => {
            render_edge_wrap(channels, total_frames, sample_rate, params, cancel)
        }
        FullLoopStrategy::TailFoldback => {
            render_tail_foldback(channels, total_frames, sample_rate, params, cancel)
        }
    }
}

/// Computes `SeamPreviewData` for a full-track seamless loop configuration directly from the
/// seam/overlap/tail boundary slices without allocating or limiting the full-track body.
pub fn compute_full_loop_preview(
    channels: &[Vec<f32>],
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<SeamPreviewData, AppError> {
    let total_frames = validate_render_inputs(channels, sample_rate, params)?;
    check_cancelled(cancel)?;

    match params.strategy {
        FullLoopStrategy::EdgeWrap => {
            preview_edge_wrap(channels, total_frames, sample_rate, params, cancel)
        }
        FullLoopStrategy::TailFoldback => {
            preview_tail_foldback(channels, total_frames, sample_rate, params, cancel)
        }
    }
}

fn validate_render_inputs(
    channels: &[Vec<f32>],
    sample_rate: u32,
    params: &FullLoopRenderParams,
) -> Result<usize, AppError> {
    let total_frames = validate_uniform_channels(channels)?;
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if !(params.start_sec.is_finite()
        && params.end_sec.is_finite()
        && params.crossfade_ms.is_finite()
        && params.tail_ms.is_finite()
        && params.micro_stretch_ratio.is_finite())
    {
        return Err(AppError::InvalidRange(
            "Full-loop render parameters must be finite numbers".to_string(),
        ));
    }
    Ok(total_frames)
}

pub(super) fn resolve_sample_span(
    total_frames: usize,
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
) -> Result<(usize, usize), AppError> {
    let sr = sample_rate as f64;
    let max_dur = total_frames as f64 / sr;
    let start_idx = ((start_sec.clamp(0.0, max_dur) * sr).round() as usize).min(total_frames);
    let end_idx = ((end_sec.clamp(0.0, max_dur) * sr).round() as usize).min(total_frames);
    if end_idx < start_idx + 2 {
        return Err(AppError::InvalidRange(
            "Loop end must be at least 2 samples after start".to_string(),
        ));
    }
    Ok((start_idx, end_idx))
}

struct StretchedPhrase {
    start_idx: usize,
    end_idx: usize,
    prefix_len: usize,
    splice_len: usize,
    stretched: Vec<Vec<f32>>,
}

fn prepare_micro_stretched_phrase(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<Option<StretchedPhrase>, AppError> {
    let ratio = params
        .micro_stretch_ratio
        .clamp(MIN_MICRO_STRETCH, MAX_MICRO_STRETCH);
    if (ratio - 1.0).abs() < MICRO_STRETCH_EPS {
        return Ok(None);
    }
    let sr = sample_rate as f64;
    let (start_idx, end_idx) =
        resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
    let region_len = end_idx - start_idx;
    let phrase_len = (micro_stretch_phrase_sec(region_len as f64 / sr) * sr).round() as usize;
    if phrase_len < 256 {
        return Ok(None);
    }
    let splice_len = ((SPLICE_XFADE_SEC * sr).round() as usize)
        .min(phrase_len / 4)
        .min((region_len - phrase_len) / 2);

    // Include `splice_len` pre-roll before `split_idx` so both sides of the splice align in time.
    let split_idx = end_idx - phrase_len;
    let phrase_start = split_idx - splice_len;
    let phrase_in: Vec<Vec<f32>> = channels
        .iter()
        .map(|ch| {
            ch[phrase_start..end_idx]
                .iter()
                .copied()
                .map(finite_or_zero)
                .collect()
        })
        .collect();
    let stretched = time_stretch_pitch_shift(&phrase_in, sample_rate, ratio, 0.0, cancel)?;
    check_cancelled(cancel)?;
    Ok(Some(StretchedPhrase {
        start_idx,
        end_idx,
        prefix_len: split_idx - start_idx,
        splice_len,
        stretched,
    }))
}

fn render_edge_wrap(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let sr = sample_rate as f64;
    if params.crossfade_ms >= DJ_WRAP_MIN_MS {
        let (start_idx, end_idx) =
            resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
        let fade_samples = ((params.crossfade_ms / 1000.0) * sr).round() as usize;
        return render_dj_edge_wrap(
            channels,
            total_frames,
            DjWrapSpec {
                sample_rate,
                start_idx,
                end_idx,
                requested_fade: fade_samples,
                curve: params.curve,
            },
            cancel,
        );
    }
    let Some(phrase) =
        prepare_micro_stretched_phrase(channels, total_frames, sample_rate, params, cancel)?
    else {
        return render_loop_and_preview(
            channels,
            sample_rate,
            params.start_sec,
            params.end_sec,
            params.crossfade_ms,
            params.curve,
        );
    };

    let assembled = splice_prefix_and_tail(
        channels,
        phrase.start_idx,
        phrase.prefix_len,
        &phrase.stretched,
        phrase.splice_len,
    );
    let assembled_dur = assembled[0].len() as f64 / sr;
    let (mut rendered, preview) = render_loop_and_preview(
        &assembled,
        sample_rate,
        0.0,
        assembled_dur,
        params.crossfade_ms,
        params.curve,
    )?;
    rendered.source_start_sec = phrase.start_idx as f64 / sr;
    rendered.source_end_sec = phrase.end_idx as f64 / sr;
    Ok((rendered, preview))
}

fn preview_edge_wrap(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<SeamPreviewData, AppError> {
    let sr = sample_rate as f64;
    if params.crossfade_ms >= DJ_WRAP_MIN_MS {
        let (start_idx, end_idx) =
            resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
        let fade_samples = ((params.crossfade_ms / 1000.0) * sr).round() as usize;
        return preview_dj_edge_wrap(
            channels,
            total_frames,
            DjWrapSpec {
                sample_rate,
                start_idx,
                end_idx,
                requested_fade: fade_samples,
                curve: params.curve,
            },
            cancel,
        );
    }
    let Some(phrase) =
        prepare_micro_stretched_phrase(channels, total_frames, sample_rate, params, cancel)?
    else {
        return compute_seam_preview(
            channels,
            sample_rate,
            params.start_sec,
            params.end_sec,
            params.crossfade_ms,
            params.curve,
        );
    };

    let tail_len = phrase.stretched.first().map_or(0, Vec::len);
    let overlap = phrase.splice_len.min(phrase.prefix_len).min(tail_len);
    let assembled_frames = phrase.prefix_len + tail_len.saturating_sub(overlap);
    let requested_fade = ((params.crossfade_ms.max(0.0) / 1000.0) * sr).round() as usize;
    let fade_samples = requested_fade.min(assembled_frames.saturating_sub(1) / 2);
    let margin = ((0.025 * sr).round() as usize).max(1);
    let preroll_pad = ((0.050 * sr).round() as usize).max(64);
    let side_len = fade_samples + margin + preroll_pad;

    if assembled_frames <= 2 * side_len + 64 {
        let assembled = splice_prefix_and_tail(
            channels,
            phrase.start_idx,
            phrase.prefix_len,
            &phrase.stretched,
            phrase.splice_len,
        );
        return compute_seam_preview(
            &assembled,
            sample_rate,
            0.0,
            assembled[0].len() as f64 / sr,
            params.crossfade_ms,
            params.curve,
        );
    }

    let seam_buf = build_micro_stretch_seam_window(
        channels,
        phrase.start_idx,
        phrase.prefix_len,
        &phrase.stretched,
        overlap,
        side_len,
    );
    let mut preview = compute_seam_preview(
        &seam_buf,
        sample_rate,
        0.0,
        (2 * side_len) as f64 / sr,
        params.crossfade_ms,
        params.curve,
    )?;
    preview.loop_duration = (assembled_frames - fade_samples) as f64 / sr;
    Ok(preview)
}

fn splice_prefix_and_tail(
    channels: &[Vec<f32>],
    start_idx: usize,
    prefix_len: usize,
    stretched: &[Vec<f32>],
    splice_len: usize,
) -> Vec<Vec<f32>> {
    let tail_len = stretched.first().map_or(0, Vec::len);
    let overlap = splice_len.min(prefix_len).min(tail_len);
    let out_len = prefix_len + tail_len.saturating_sub(overlap);

    channels
        .iter()
        .zip(stretched.iter())
        .map(|(src, tail)| {
            let mut dst = Vec::with_capacity(out_len);
            let keep_prefix = prefix_len - overlap;
            dst.extend(
                src[start_idx..start_idx + keep_prefix]
                    .iter()
                    .copied()
                    .map(finite_or_zero),
            );
            for i in 0..overlap {
                let t = (i as f64 + 0.5) / overlap as f64;
                let w_in = 0.5 - 0.5 * (PI * t).cos();
                let a = finite_or_zero(src[start_idx + keep_prefix + i]) as f64;
                let b = finite_or_zero(tail[i]) as f64;
                dst.push((a * (1.0 - w_in) + b * w_in) as f32);
            }
            dst.extend(tail[overlap..].iter().copied().map(finite_or_zero));
            dst
        })
        .collect()
}

pub(super) fn limit_if_over_ceiling(channels: &mut [Vec<f32>], sample_rate: u32) {
    let ceiling = 10.0f32.powf(LIMITER_CEILING_DBTP / 20.0);
    let max_peak = channels
        .iter()
        .flat_map(|ch| ch.iter())
        .fold(0.0f32, |acc, &s| acc.max(s.abs()));
    if max_peak > ceiling {
        apply_soft_limiter(channels, sample_rate, LIMITER_CEILING_DBTP);
    }
}

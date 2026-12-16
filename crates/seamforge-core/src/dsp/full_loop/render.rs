use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::micro_stretch_phrase_sec;
use super::preview::build_foldback_preview;
use super::{
    FullLoopRenderParams, FullLoopStrategy, MAX_MICRO_STRETCH, MAX_TAIL_MS, MIN_MICRO_STRETCH,
    MIN_TAIL_MS,
};
use crate::dsp::loudness::apply_soft_limiter;
use crate::dsp::math::check_cancelled;
use crate::dsp::seam::render_loop_and_preview;
use crate::dsp::stretch::time_stretch_pitch_shift;
use crate::dsp::types::{RenderedLoop, SeamPreviewData};
use crate::error::AppError;
use crate::model::{finite_or_zero, validate_uniform_channels};

const LIMITER_CEILING_DBTP: f32 = -1.0;
const MICRO_STRETCH_EPS: f64 = 1e-4;
const SPLICE_XFADE_SEC: f64 = 0.015;
const HEAD_DECLICK_SEC: f64 = 0.002;
const EOF_ROOM_BLEED_MS: f64 = 250.0;

/// Renders a full-track seamless loop using either `EdgeWrap` (optional final-phrase micro-stretch
/// with dual-band crossfade) or `TailFoldback` (100% body preservation with cosine-folded reverb
/// tail and `-1.0 dBTP` soft peak limiting).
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

/// Computes `SeamPreviewData` for a full-track seamless loop configuration.
pub fn compute_full_loop_preview(
    channels: &[Vec<f32>],
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<SeamPreviewData, AppError> {
    let (_, preview) = render_full_track_loop(channels, sample_rate, params, cancel)?;
    Ok(preview)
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

fn resolve_sample_span(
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

fn render_edge_wrap(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let ratio = params
        .micro_stretch_ratio
        .clamp(MIN_MICRO_STRETCH, MAX_MICRO_STRETCH);
    if (ratio - 1.0).abs() < MICRO_STRETCH_EPS {
        return render_loop_and_preview(
            channels,
            sample_rate,
            params.start_sec,
            params.end_sec,
            params.crossfade_ms,
            params.curve,
        );
    }

    let (start_idx, end_idx) =
        resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
    let sr = sample_rate as f64;
    let region_len = end_idx - start_idx;
    let phrase_len = (micro_stretch_phrase_sec(region_len as f64 / sr) * sr).round() as usize;
    let splice_len = ((SPLICE_XFADE_SEC * sr).round() as usize)
        .min(phrase_len / 4)
        .min((region_len - phrase_len) / 2);
    if phrase_len < 256 {
        return render_loop_and_preview(
            channels,
            sample_rate,
            params.start_sec,
            params.end_sec,
            params.crossfade_ms,
            params.curve,
        );
    }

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

    let assembled = splice_prefix_and_tail(
        channels,
        start_idx,
        split_idx - start_idx,
        &stretched,
        splice_len,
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
    rendered.source_start_sec = start_idx as f64 / sr;
    rendered.source_end_sec = end_idx as f64 / sr;
    Ok((rendered, preview))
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

fn render_tail_foldback(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let (start_idx, end_idx) =
        resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
    let sr = sample_rate as f64;
    let tail_ms = params.tail_ms.clamp(MIN_TAIL_MS, MAX_TAIL_MS);
    let avail_post = total_frames.saturating_sub(end_idx);

    if avail_post < 8 {
        return render_eof_foldback(
            channels,
            start_idx,
            end_idx,
            sample_rate,
            params,
            tail_ms,
            cancel,
        );
    }

    let body_len = end_idx - start_idx;
    let tail_samples = ((tail_ms / 1000.0) * sr).round() as usize;
    let mut out: Vec<Vec<f32>> = channels
        .iter()
        .map(|ch| {
            ch[start_idx..end_idx]
                .iter()
                .copied()
                .map(finite_or_zero)
                .collect()
        })
        .collect();

    let fold_samples = fold_post_end_tail(
        channels,
        &mut out,
        end_idx,
        avail_post.min(tail_samples),
        sample_rate,
    );
    check_cancelled(cancel)?;
    limit_if_over_ceiling(&mut out, sample_rate);

    let duration = body_len as f64 / sr;
    let preview = build_foldback_preview(
        channels,
        &out,
        start_idx,
        end_idx,
        sample_rate,
        fold_samples,
    );
    // Out[0] aligns directly with start_idx (no crossfade head shift), so fade_samples = 0 keeps
    // LoopTiming playhead mapping and WAV intro export exact.
    let rendered = RenderedLoop {
        channels: out,
        sample_rate,
        duration,
        source_start_sec: start_idx as f64 / sr,
        source_end_sec: end_idx as f64 / sr,
        fade_samples: 0,
    };
    Ok((rendered, preview))
}

/// EOF fallback when no post-end audio exists: uses dual-band seam crossfade (<= 80 ms) plus a
/// zero-attack exponential room-tail bleed into the head so wrap continuity is click-free.
fn render_eof_foldback(
    channels: &[Vec<f32>],
    start_idx: usize,
    end_idx: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    tail_ms: f64,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let sr = sample_rate as f64;
    let blend_ms = params.crossfade_ms.clamp(0.0, 80.0);
    let (mut rendered, preview) = render_loop_and_preview(
        channels,
        sample_rate,
        start_idx as f64 / sr,
        end_idx as f64 / sr,
        blend_ms,
        params.curve,
    )?;
    check_cancelled(cancel)?;

    let out_len = rendered.frame_count();
    let bleed_ms = tail_ms.min(EOF_ROOM_BLEED_MS);
    let bleed_len = (((bleed_ms / 1000.0) * sr).round() as usize).min(out_len / 3);
    if bleed_len > 4 {
        let attack_len = (bleed_len / 12).max(2);
        let denom = bleed_len as f64;
        for ch in rendered.channels.iter_mut() {
            let tail_snap: Vec<f32> = ch[out_len - bleed_len..out_len].to_vec();
            for (i, &snap) in tail_snap.iter().enumerate() {
                let u = i as f64 / denom;
                let ramp = if i < attack_len {
                    0.5 - 0.5 * (PI * i as f64 / attack_len as f64).cos()
                } else {
                    1.0
                };
                let env = ramp * (-4.0 * u).exp() * (1.0 - u) * 0.20;
                ch[i] = (ch[i] as f64 + snap as f64 * env) as f32;
            }
        }
    }

    limit_if_over_ceiling(&mut rendered.channels, sample_rate);
    Ok((rendered, preview))
}

fn fold_post_end_tail(
    channels: &[Vec<f32>],
    out: &mut [Vec<f32>],
    end_idx: usize,
    tail_len: usize,
    sample_rate: u32,
) -> usize {
    let body_len = out[0].len();
    let fold_len = tail_len.min(body_len);
    let declick_len = ((sample_rate as f64 * HEAD_DECLICK_SEC).round() as usize).min(body_len / 4);

    for (src, dst) in channels.iter().zip(out.iter_mut()) {
        if declick_len > 1 && dst[0].abs() > 0.015 {
            for (i, sample) in dst[..declick_len].iter_mut().enumerate() {
                let w = 0.5 - 0.5 * (PI * i as f64 / declick_len as f64).cos();
                *sample = (*sample as f64 * w) as f32;
            }
        }
        for i in 0..fold_len {
            let t = i as f64 / fold_len as f64;
            let fade_out = 0.5 * (1.0 + (PI * t).cos());
            let tail_s = finite_or_zero(src[end_idx + i]) as f64 * fade_out;
            dst[i] = (dst[i] as f64 + tail_s) as f32;
        }
    }
    fold_len
}

fn limit_if_over_ceiling(channels: &mut [Vec<f32>], sample_rate: u32) {
    let ceiling = 10.0f32.powf(LIMITER_CEILING_DBTP / 20.0);
    let max_peak = channels
        .iter()
        .flat_map(|ch| ch.iter())
        .fold(0.0f32, |acc, &s| acc.max(s.abs()));
    if max_peak > ceiling {
        apply_soft_limiter(channels, sample_rate, LIMITER_CEILING_DBTP);
    }
}

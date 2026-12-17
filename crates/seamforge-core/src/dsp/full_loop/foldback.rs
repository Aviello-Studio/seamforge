use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::preview::{FoldbackPreviewSpec, build_foldback_preview, build_foldback_preview_slices};
use super::render::{limit_if_over_ceiling, resolve_sample_span};
use super::{FullLoopRenderParams, MAX_TAIL_MS, MIN_TAIL_MS};
use crate::dsp::biquad::Biquad;
use crate::dsp::math::check_cancelled;
use crate::dsp::seam::{compute_seam_preview, render_loop_and_preview};
use crate::dsp::types::{RenderedLoop, SeamPreviewData};
use crate::error::AppError;
use crate::model::finite_or_zero;

const HEAD_DECLICK_SEC: f64 = 0.005;
const TAIL_HPF_HZ: f64 = 110.0;
const RHYTHMIC_TAIL_HPF_HZ: f64 = 180.0;
const RHYTHMIC_TAIL_LPF_HZ: f64 = 2_600.0;
const TAIL_HPF_RAMP_SEC: f64 = 0.015;
const EOF_ROOM_BLEED_MS: f64 = 250.0;
const TRANSIENT_FAST_SEC: f64 = 0.004;
const TRANSIENT_SLOW_SEC: f64 = 0.055;
const TRANSIENT_RATIO_CAP: f64 = 1.45;

pub(super) fn render_tail_foldback(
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
        body_len,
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

/// Lightweight preview counterpart of `render_tail_foldback`: computes foldback only over the
/// seam boundary windows (`±40 ms`) without allocating or limiting the full-track body.
pub(super) fn preview_tail_foldback(
    channels: &[Vec<f32>],
    total_frames: usize,
    sample_rate: u32,
    params: &FullLoopRenderParams,
    cancel: &AtomicBool,
) -> Result<SeamPreviewData, AppError> {
    let (start_idx, end_idx) =
        resolve_sample_span(total_frames, sample_rate, params.start_sec, params.end_sec)?;
    let sr = sample_rate as f64;
    let tail_ms = params.tail_ms.clamp(MIN_TAIL_MS, MAX_TAIL_MS);
    let avail_post = total_frames.saturating_sub(end_idx);

    if avail_post < 8 {
        let blend_ms = params.crossfade_ms.clamp(0.0, 80.0);
        return compute_seam_preview(
            channels,
            sample_rate,
            start_idx as f64 / sr,
            end_idx as f64 / sr,
            blend_ms,
            params.curve,
        );
    }

    let body_len = end_idx - start_idx;
    let tail_samples = ((tail_ms / 1000.0) * sr).round() as usize;
    let fold_len = avail_post.min(tail_samples).min(body_len);
    let margin = ((0.040 * sr).round() as usize).min(body_len / 2).max(1);

    if body_len <= fold_len + margin {
        let (_, preview) =
            render_tail_foldback(channels, total_frames, sample_rate, params, cancel)?;
        return Ok(preview);
    }

    let lookahead = ((0.010 * sr).round() as usize).max(16);
    let head_len = (margin + lookahead).min(body_len);
    let mut head_win: Vec<Vec<f32>> = channels
        .iter()
        .map(|ch| {
            ch[start_idx..start_idx + head_len]
                .iter()
                .copied()
                .map(finite_or_zero)
                .collect()
        })
        .collect();
    let fold_samples = fold_post_end_tail(
        channels,
        &mut head_win,
        end_idx,
        body_len,
        avail_post.min(tail_samples),
        sample_rate,
    );
    check_cancelled(cancel)?;
    limit_if_over_ceiling(&mut head_win, sample_rate);

    let mut tail_win: Vec<Vec<f32>> = channels
        .iter()
        .map(|ch| {
            ch[end_idx - margin..end_idx]
                .iter()
                .copied()
                .map(finite_or_zero)
                .collect()
        })
        .collect();
    limit_if_over_ceiling(&mut tail_win, sample_rate);

    let tail_slices: Vec<&[f32]> = tail_win.iter().map(Vec::as_slice).collect();
    let head_slices: Vec<&[f32]> = head_win.iter().map(|ch| &ch[..margin]).collect();
    Ok(build_foldback_preview_slices(&FoldbackPreviewSpec {
        source: channels,
        rendered_tail: &tail_slices,
        rendered_head: &head_slices,
        body_len,
        start_idx,
        end_idx,
        sample_rate,
        fold_samples,
    }))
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

fn is_rhythmic_sustained_tail(channels: &[Vec<f32>], end_idx: usize, fold_len: usize) -> bool {
    if channels.is_empty() || fold_len < 64 {
        return false;
    }
    let head_len = (fold_len / 6).max(16);
    let late_start = end_idx + (fold_len / 4);
    let late_end = end_idx + fold_len;
    if late_end <= late_start {
        return false;
    }
    let head_rms = slice_rms(channels, end_idx, end_idx + head_len);
    let late_rms = slice_rms(channels, late_start, late_end);
    head_rms > 1e-4 && late_rms >= 0.03 && (late_rms / head_rms) >= 0.55
}

fn slice_rms(channels: &[Vec<f32>], start: usize, end: usize) -> f64 {
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    for ch in channels {
        let hi = end.min(ch.len());
        if hi <= start {
            continue;
        }
        for &s in &ch[start..hi] {
            let v = finite_or_zero(s) as f64;
            sum_sq += v * v;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum_sq / count as f64).sqrt()
    }
}

fn fold_post_end_tail(
    channels: &[Vec<f32>],
    out: &mut [Vec<f32>],
    end_idx: usize,
    body_len: usize,
    tail_len: usize,
    sample_rate: u32,
) -> usize {
    let out_len = out[0].len();
    let fold_len = tail_len.min(body_len);
    let fold_write = fold_len.min(out_len);
    let sr = sample_rate as f64;
    let declick_len = ((sr * HEAD_DECLICK_SEC).round() as usize).min(body_len / 4);
    let declick_write = declick_len.min(out_len);
    let hpf_ramp = ((sr * TAIL_HPF_RAMP_SEC).round() as usize)
        .min(fold_len / 2)
        .max(1);
    let rhythmic = is_rhythmic_sustained_tail(channels, end_idx, fold_len);
    let hpf_hz = if rhythmic {
        RHYTHMIC_TAIL_HPF_HZ
    } else {
        TAIL_HPF_HZ
    };
    let decay_rate = if rhythmic { 2.6 } else { 0.85 };
    let alpha_fast = 1.0 - (-1.0 / (TRANSIENT_FAST_SEC * sr).max(1.0)).exp();
    let alpha_slow = 1.0 - (-1.0 / (TRANSIENT_SLOW_SEC * sr).max(1.0)).exp();

    for (src, dst) in channels.iter().zip(out.iter_mut()) {
        // Smoothly ramp the head in from 0 over ~5 ms so `out[0] == src[end_idx]` matches
        // `out[body_len - 1] == src[end_idx - 1]` with guaranteed sample-level continuity.
        if declick_len > 1 {
            for (i, sample) in dst[..declick_write].iter_mut().enumerate() {
                let w = 0.5 - 0.5 * (PI * i as f64 / declick_len as f64).cos();
                *sample = (*sample as f64 * w) as f32;
            }
        }
        let mut hpf = Biquad::highpass(hpf_hz, sr);
        let mut lpf = Biquad::lowpass(RHYTHMIC_TAIL_LPF_HZ, sr);
        let mut fast_env = finite_or_zero(src[end_idx]).abs() as f64;
        let mut slow_env = fast_env.max(1e-4);

        for i in 0..fold_write {
            let t = i as f64 / fold_len as f64;
            let fade_out = 0.5 * (1.0 + (PI * t).cos()) * (-decay_rate * t).exp();
            let raw_tail = finite_or_zero(src[end_idx + i]) as f64;
            let mut filtered = hpf.process(raw_tail);
            if rhythmic {
                filtered = lpf.process(filtered);
            }
            let abs_s = raw_tail.abs();
            fast_env += alpha_fast * (abs_s - fast_env);
            slow_env += alpha_slow * (abs_s - slow_env);
            let transient_gain = if fast_env > TRANSIENT_RATIO_CAP * slow_env && fast_env > 1e-4 {
                (TRANSIENT_RATIO_CAP * slow_env / fast_env).clamp(0.20, 1.0)
            } else {
                1.0
            };
            let wet_mix = if i < hpf_ramp {
                0.5 * (1.0 - (PI * i as f64 / hpf_ramp as f64).cos())
            } else {
                1.0
            };
            let shaped_tail = raw_tail * (1.0 - wet_mix) + (filtered * transient_gain) * wet_mix;
            dst[i] = (dst[i] as f64 + shaped_tail * fade_out) as f32;
        }
    }
    fold_len
}

use std::f64::consts::{FRAC_PI_2, PI};

use super::filters::{DUAL_BAND_CROSSOVER_HZ, extract_low_band_with_preroll, sanitize_f32};
use crate::dsp::types::{CrossfadeCurve, RenderedLoop, SeamPreviewData};
use crate::error::AppError;

pub(super) const SEAM_PREVIEW_POINTS: usize = 240;

#[derive(Debug, Clone, Copy)]
struct LoopBounds {
    start_idx: usize,
    end_idx: usize,
    fade_samples: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CorrRms {
    pub corr: f64,
    pub rms_a: f64,
    pub rms_b: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct OverlapContinuity {
    pub avg_corr: f64,
    pub worst_corr: f64,
    pub rms_match: f64,
    pub edge_smoothness: f64,
}

pub(super) struct FadeWeights {
    curve: CrossfadeCurve,
    cg: Vec<(f64, f64)>,
    ep: Vec<(f64, f64)>,
}

impl FadeWeights {
    pub(super) fn new(fade_samples: usize, curve: CrossfadeCurve) -> Self {
        let need_cg = fade_samples > 0
            && (curve == CrossfadeCurve::ConstantGain
                || (curve == CrossfadeCurve::EqualPower && fade_samples >= 32));
        let need_ep = fade_samples > 0 && curve == CrossfadeCurve::EqualPower;

        let cg = if need_cg {
            build_curve_weights(fade_samples, CrossfadeCurve::ConstantGain)
        } else {
            Vec::new()
        };
        let ep = if need_ep {
            build_curve_weights(fade_samples, CrossfadeCurve::EqualPower)
        } else {
            Vec::new()
        };

        Self { curve, cg, ep }
    }

    fn primary(&self) -> &[(f64, f64)] {
        match self.curve {
            CrossfadeCurve::ConstantGain => &self.cg,
            CrossfadeCurve::EqualPower => &self.ep,
        }
    }
}

#[inline]
fn crossfade_weights(t: f64, curve: CrossfadeCurve) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    match curve {
        CrossfadeCurve::ConstantGain => {
            let fade_in = 0.5 - 0.5 * (t * PI).cos();
            let fade_out = 1.0 - fade_in;
            (fade_out, fade_in)
        }
        CrossfadeCurve::EqualPower => {
            let fade_in = (t * FRAC_PI_2).sin();
            let fade_out = (t * FRAC_PI_2).cos();
            (fade_out, fade_in)
        }
    }
}

fn build_curve_weights(fade_samples: usize, curve: CrossfadeCurve) -> Vec<(f64, f64)> {
    (0..fade_samples)
        .map(|i| {
            let t = (i as f64 + 0.5) / fade_samples as f64;
            crossfade_weights(t, curve)
        })
        .collect()
}

// Dual-band crossfade engages only when the sub-bass is phase-coherent AND loud enough
// relative to the full band; otherwise a plain crossfade keeps the low end honest.
const DUAL_BAND_CORR_MIN: f64 = 0.55;
const DUAL_BAND_RMS_RATIO_MIN: f64 = 0.08;

fn should_use_dual_band(
    tail_low: &[f32],
    head_low: &[f32],
    tail_full: &[f32],
    head_full: &[f32],
) -> bool {
    let low_stats = pearson_and_rms(tail_low, head_low);
    let full_stats = pearson_and_rms(tail_full, head_full);
    let low_rms = 0.5 * (low_stats.rms_a + low_stats.rms_b);
    let full_rms = (0.5 * (full_stats.rms_a + full_stats.rms_b)).max(1e-6);
    low_stats.corr >= DUAL_BAND_CORR_MIN && low_rms >= DUAL_BAND_RMS_RATIO_MIN * full_rms
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CrossfadeSpan {
    pub sr: f64,
    pub tail_start: usize,
    pub head_start: usize,
    pub fade_samples: usize,
}

/// Shared single-channel crossfade kernel used by loop rendering, seam preview, and seam scoring.
/// Splits phase-coherent sub-bass (< 150 Hz) onto ConstantGain during EqualPower crossfades.
pub(super) fn blend_channel_crossfade_with(
    ch: &[f32],
    span: CrossfadeSpan,
    dc: f32,
    weights: &FadeWeights,
    mut emit: impl FnMut(usize, f64),
) {
    if span.fade_samples == 0 {
        return;
    }
    let dc64 = dc as f64;
    if weights.curve == CrossfadeCurve::EqualPower && span.fade_samples >= 32 {
        let tail_low = extract_low_band_with_preroll(
            ch,
            span.sr,
            span.tail_start,
            span.fade_samples,
            DUAL_BAND_CROSSOVER_HZ,
        );
        let head_low = extract_low_band_with_preroll(
            ch,
            span.sr,
            span.head_start,
            span.fade_samples,
            DUAL_BAND_CROSSOVER_HZ,
        );
        if should_use_dual_band(
            &tail_low,
            &head_low,
            &ch[span.tail_start..span.tail_start + span.fade_samples],
            &ch[span.head_start..span.head_start + span.fade_samples],
        ) {
            for i in 0..span.fade_samples {
                let t_full = sanitize_f32(ch[span.tail_start + i]) as f64 - dc64;
                let h_full = sanitize_f32(ch[span.head_start + i]) as f64 - dc64;
                let t_lo = tail_low[i] as f64 - dc64;
                let h_lo = head_low[i] as f64 - dc64;
                let t_hi = t_full - t_lo;
                let h_hi = h_full - h_lo;
                let (lo_fo, lo_fi) = weights.cg[i];
                let (hi_fo, hi_fi) = weights.ep[i];
                emit(i, t_lo * lo_fo + h_lo * lo_fi + t_hi * hi_fo + h_hi * hi_fi);
            }
            return;
        }
    }

    for (i, &(fo, fi)) in weights.primary().iter().enumerate() {
        let tail_sample = sanitize_f32(ch[span.tail_start + i]) as f64 - dc64;
        let head_sample = sanitize_f32(ch[span.head_start + i]) as f64 - dc64;
        emit(i, tail_sample * fo + head_sample * fi);
    }
}

fn resolve_loop_bounds(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
) -> Result<LoopBounds, AppError> {
    if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if !start_sec.is_finite() || !end_sec.is_finite() || !crossfade_ms.is_finite() {
        return Err(AppError::InvalidRange(
            "Loop parameters must be finite numbers".to_string(),
        ));
    }

    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let max_dur = total_frames as f64 / sr;

    let start_clamped = start_sec.clamp(0.0, max_dur);
    let end_clamped = end_sec.clamp(0.0, max_dur);
    let start_idx = ((start_clamped * sr).round() as usize).min(total_frames);
    let end_idx = ((end_clamped * sr).round() as usize).min(total_frames);

    if end_idx <= start_idx + 1 {
        return Err(AppError::InvalidRange(
            "Selected region is too short for a loop".to_string(),
        ));
    }

    let region_len = end_idx - start_idx;
    let requested_fade = ((crossfade_ms.max(0.0) / 1000.0) * sr).round() as usize;
    let max_fade = (region_len.saturating_sub(1)) / 2;
    let fade_samples = requested_fade.min(max_fade);

    Ok(LoopBounds {
        start_idx,
        end_idx,
        fade_samples,
    })
}

fn compute_channel_dc_offsets(channels: &[Vec<f32>], start_idx: usize, end_idx: usize) -> Vec<f32> {
    channels
        .iter()
        .map(|ch| {
            let slice = &ch[start_idx..end_idx];
            if slice.is_empty() {
                return 0.0;
            }
            let mut sum = 0.0f64;
            let mut sum_sq = 0.0f64;
            for &raw in slice {
                let v = sanitize_f32(raw) as f64;
                sum += v;
                sum_sq += v * v;
            }
            let nf = slice.len() as f64;
            let mean = sum / nf;
            let var = (sum_sq / nf - mean * mean).max(0.0);
            let ac_rms = var.sqrt();
            if ac_rms > 1e-4 && mean.abs() > 0.01 {
                mean as f32
            } else {
                0.0
            }
        })
        .collect()
}

fn render_channels_and_optional_fade_mono(
    channels: &[Vec<f32>],
    sample_rate: u32,
    bounds: LoopBounds,
    dc_offsets: &[f32],
    weights: &FadeWeights,
    mut fade_mono: Option<&mut [f32]>,
) -> RenderedLoop {
    let sr = sample_rate as f64;
    let region_len = bounds.end_idx - bounds.start_idx;
    let out_len = region_len - bounds.fade_samples;
    let body_start = bounds.start_idx + bounds.fade_samples;
    let body_end = bounds.end_idx - bounds.fade_samples;
    let inv_ch = 1.0 / channels.len() as f32;

    let rendered_channels: Vec<Vec<f32>> = channels
        .iter()
        .enumerate()
        .map(|(ci, ch)| {
            let dc = dc_offsets[ci];
            let mut out = Vec::with_capacity(out_len);
            if body_end > body_start {
                out.extend(
                    ch[body_start..body_end]
                        .iter()
                        .map(|&v| sanitize_f32(v) - dc),
                );
            }

            if bounds.fade_samples > 0 {
                let span = CrossfadeSpan {
                    sr,
                    tail_start: body_end,
                    head_start: bounds.start_idx,
                    fade_samples: bounds.fade_samples,
                };
                let fade_acc = fade_mono.as_deref_mut();
                match fade_acc {
                    Some(mono) => {
                        blend_channel_crossfade_with(ch, span, dc, weights, |i, sample| {
                            let s32 = sample as f32;
                            out.push(s32);
                            mono[i] += s32 * inv_ch;
                        });
                    }
                    None => {
                        blend_channel_crossfade_with(ch, span, dc, weights, |_, sample| {
                            out.push(sample as f32);
                        });
                    }
                }
            }

            if dc != 0.0 {
                let max_abs = out.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
                if max_abs > 1.0 {
                    let scale = 0.999 / max_abs;
                    for v in &mut out {
                        *v *= scale;
                    }
                }
            }
            out
        })
        .collect();

    RenderedLoop {
        channels: rendered_channels,
        sample_rate,
        duration: out_len as f64 / sr,
        source_start_sec: bounds.start_idx as f64 / sr,
        source_end_sec: bounds.end_idx as f64 / sr,
        fade_samples: bounds.fade_samples,
    }
}

fn build_preview_from_fade_mono(
    channels: &[Vec<f32>],
    sample_rate: u32,
    bounds: LoopBounds,
    dc_offsets: &[f32],
    fade_mono: &[f32],
) -> SeamPreviewData {
    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let region_len = bounds.end_idx - bounds.start_idx;
    let loop_duration = (region_len - bounds.fade_samples) as f64 / sr;

    let max_margin = ((0.025 * sr).round() as usize).max(1);
    let min_margin = ((0.004 * sr).round() as usize).max(1);
    let margin = if bounds.fade_samples > 0 {
        (bounds.fade_samples / 2).clamp(min_margin, max_margin)
    } else {
        ((0.020 * sr).round() as usize).min(region_len / 2).max(1)
    };
    let win_len = (bounds.fade_samples + 2 * margin).max(2);

    let inv_ch = 1.0 / channels.len() as f32;
    let sample_mono = |idx: isize| -> f32 {
        if idx < 0 || (idx as usize) >= total_frames {
            return 0.0;
        }
        let i = idx as usize;
        let mut sum = 0.0f32;
        for (ci, ch) in channels.iter().enumerate() {
            sum += sanitize_f32(ch[i]) - dc_offsets[ci];
        }
        sum * inv_ch
    };

    let mut tail_raw = Vec::with_capacity(win_len);
    let mut head_raw = Vec::with_capacity(win_len);
    let mut blended_raw = Vec::with_capacity(win_len);

    let tail_origin = bounds.end_idx as isize - bounds.fade_samples as isize;
    let head_origin = bounds.start_idx as isize;

    for k in 0..win_len {
        let offset = k as isize - margin as isize;
        let t_s = sample_mono(tail_origin + offset);
        let h_s = sample_mono(head_origin + offset);
        let b_s = if k < margin {
            t_s
        } else if k < margin + bounds.fade_samples {
            fade_mono[k - margin]
        } else {
            h_s
        };
        tail_raw.push(t_s);
        head_raw.push(h_s);
        blended_raw.push(b_s);
    }

    let tail = downsample_waveform_curve(&tail_raw, SEAM_PREVIEW_POINTS);
    let head = downsample_waveform_curve(&head_raw, SEAM_PREVIEW_POINTS);
    let blended = downsample_waveform_curve(&blended_raw, SEAM_PREVIEW_POINTS);

    let crossfade_start_ratio = margin as f64 / win_len as f64;
    let crossfade_end_ratio = (margin + bounds.fade_samples) as f64 / win_len as f64;

    let corr_len = if bounds.fade_samples >= 8 {
        bounds.fade_samples
    } else {
        ((0.020 * sr).round() as usize).min(region_len / 2).max(1)
    };
    let tail_corr_start = bounds.end_idx.saturating_sub(corr_len);
    let head_corr_start = bounds.start_idx.min(total_frames.saturating_sub(corr_len));

    let cont = compute_overlap_continuity(
        channels,
        tail_corr_start,
        head_corr_start,
        corr_len,
        bounds.end_idx.saturating_sub(bounds.fade_samples),
        bounds.start_idx + bounds.fade_samples,
    );

    let phase_correlation = cont.avg_corr.clamp(-1.0, 1.0);
    let phase_norm = (0.5 * (0.6 * cont.worst_corr + 0.4 * cont.avg_corr) + 0.5).clamp(0.0, 1.0);
    let seam_continuity =
        (0.50 * phase_norm + 0.25 * cont.rms_match + 0.25 * cont.edge_smoothness).clamp(0.0, 1.0);

    SeamPreviewData {
        tail,
        head,
        blended,
        crossfade_start_ratio,
        crossfade_end_ratio,
        phase_correlation,
        seam_continuity,
        loop_duration,
    }
}

/// Renders a seamless loop, splitting coherent sub-bass onto a constant-gain path during
/// EqualPower crossfades to avoid +3 dB low-end bumps while keeping mid/high energy flat.
pub fn render_seamless_loop(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
) -> Result<RenderedLoop, AppError> {
    let bounds = resolve_loop_bounds(channels, sample_rate, start_sec, end_sec, crossfade_ms)?;
    let dc_offsets = compute_channel_dc_offsets(channels, bounds.start_idx, bounds.end_idx);
    let weights = FadeWeights::new(bounds.fade_samples, curve);
    Ok(render_channels_and_optional_fade_mono(
        channels,
        sample_rate,
        bounds,
        &dc_offsets,
        &weights,
        None,
    ))
}

pub fn compute_seam_preview(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
) -> Result<SeamPreviewData, AppError> {
    let bounds = resolve_loop_bounds(channels, sample_rate, start_sec, end_sec, crossfade_ms)?;
    let dc_offsets = compute_channel_dc_offsets(channels, bounds.start_idx, bounds.end_idx);
    let weights = FadeWeights::new(bounds.fade_samples, curve);

    let sr = sample_rate as f64;
    let body_end = bounds.end_idx - bounds.fade_samples;
    let inv_ch = 1.0 / channels.len() as f32;
    let mut fade_mono = vec![0.0f32; bounds.fade_samples];
    if bounds.fade_samples > 0 {
        let span = CrossfadeSpan {
            sr,
            tail_start: body_end,
            head_start: bounds.start_idx,
            fade_samples: bounds.fade_samples,
        };
        for (ci, ch) in channels.iter().enumerate() {
            blend_channel_crossfade_with(ch, span, dc_offsets[ci], &weights, |i, sample| {
                fade_mono[i] += (sample as f32) * inv_ch;
            });
        }
    }

    Ok(build_preview_from_fade_mono(
        channels,
        sample_rate,
        bounds,
        &dc_offsets,
        &fade_mono,
    ))
}

/// Renders the seamless loop and computes its seam preview in a single pass so bounds resolution,
/// DC offset measurement, and zero-phase LR4 low-band crossfade filtering execute once.
pub fn render_loop_and_preview(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let bounds = resolve_loop_bounds(channels, sample_rate, start_sec, end_sec, crossfade_ms)?;
    let dc_offsets = compute_channel_dc_offsets(channels, bounds.start_idx, bounds.end_idx);
    let weights = FadeWeights::new(bounds.fade_samples, curve);
    let mut fade_mono = vec![0.0f32; bounds.fade_samples];

    let rendered = render_channels_and_optional_fade_mono(
        channels,
        sample_rate,
        bounds,
        &dc_offsets,
        &weights,
        Some(&mut fade_mono),
    );
    let preview =
        build_preview_from_fade_mono(channels, sample_rate, bounds, &dc_offsets, &fade_mono);
    Ok((rendered, preview))
}

pub(super) fn compute_overlap_continuity(
    channels: &[Vec<f32>],
    tail_start: usize,
    head_start: usize,
    len: usize,
    body_end_idx: usize,
    body_start_idx: usize,
) -> OverlapContinuity {
    let perfect = OverlapContinuity {
        avg_corr: 1.0,
        worst_corr: 1.0,
        rms_match: 1.0,
        edge_smoothness: 1.0,
    };
    if channels.is_empty() || len == 0 {
        return perfect;
    }
    let total_frames = channels[0].len();
    let usable_len = len
        .min(total_frames.saturating_sub(tail_start))
        .min(total_frames.saturating_sub(head_start));
    if usable_len == 0 {
        return perfect;
    }

    let mut sum_corr = 0.0f64;
    let mut worst_corr = 1.0f64;
    let mut sum_rms_tail = 0.0f64;
    let mut sum_rms_head = 0.0f64;
    let mut edge_err_sum = 0.0f64;

    for ch in channels {
        let a = &ch[tail_start..tail_start + usable_len];
        let b = &ch[head_start..head_start + usable_len];
        let stats = pearson_and_rms(a, b);
        sum_corr += stats.corr;
        if stats.corr < worst_corr {
            worst_corr = stats.corr;
        }
        sum_rms_tail += stats.rms_a;
        sum_rms_head += stats.rms_b;

        let local_scale = (stats.rms_a + stats.rms_b).max(1e-4);
        let jump_start =
            if body_end_idx > 0 && body_end_idx < total_frames && tail_start < total_frames {
                (sanitize_f32(ch[body_end_idx - 1]) - sanitize_f32(ch[tail_start])).abs() as f64
            } else {
                0.0
            };
        let jump_end = if body_start_idx < total_frames {
            let last_head = (head_start + usable_len - 1).min(total_frames - 1);
            (sanitize_f32(ch[body_start_idx]) - sanitize_f32(ch[last_head])).abs() as f64
        } else {
            0.0
        };
        edge_err_sum += (jump_start + jump_end) / (2.0 * local_scale);
    }

    let n_ch = channels.len() as f64;
    let avg_corr = sum_corr / n_ch;
    let rms_tail = sum_rms_tail / n_ch;
    let rms_head = sum_rms_head / n_ch;
    let rms_match = if rms_tail < 1e-6 && rms_head < 1e-6 {
        1.0
    } else {
        (1.0 - (rms_tail - rms_head).abs() / (rms_tail + rms_head + 1e-9)).clamp(0.0, 1.0)
    };
    let edge_smoothness = (-(edge_err_sum / n_ch) * 0.6).exp().clamp(0.0, 1.0);

    OverlapContinuity {
        avg_corr,
        worst_corr,
        rms_match,
        edge_smoothness,
    }
}

#[inline]
fn silence_corr_rms(raw_rms_a: f64, raw_rms_b: f64) -> Option<CorrRms> {
    if raw_rms_a < 1e-6 && raw_rms_b < 1e-6 {
        Some(CorrRms {
            corr: 1.0,
            rms_a: raw_rms_a,
            rms_b: raw_rms_b,
        })
    } else if raw_rms_a < 1e-6 || raw_rms_b < 1e-6 {
        Some(CorrRms {
            corr: 0.0,
            rms_a: raw_rms_a,
            rms_b: raw_rms_b,
        })
    } else {
        None
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn finalize_corr_rms(
    raw_rms_a: f64,
    raw_rms_b: f64,
    mean_a: f64,
    mean_b: f64,
    num: f64,
    den_a: f64,
    den_b: f64,
    nf: f64,
) -> CorrRms {
    let denom = (den_a * den_b).sqrt();
    let (corr, rms_a, rms_b) = if denom > 1e-12 {
        (
            (num / denom).clamp(-1.0, 1.0),
            (den_a / nf).sqrt(),
            (den_b / nf).sqrt(),
        )
    } else if (mean_a - mean_b).abs() < 1e-5 {
        (1.0, raw_rms_a, raw_rms_b)
    } else if mean_a * mean_b > 0.0 {
        (0.8, raw_rms_a, raw_rms_b)
    } else {
        (-0.5, raw_rms_a, raw_rms_b)
    };
    CorrRms { corr, rms_a, rms_b }
}

/// Computes single-slice AC RMS (matching `pearson_and_rms(slice, slice).rms_a` without redundant work).
pub(super) fn ac_rms_f32(slice: &[f32]) -> f64 {
    let n = slice.len();
    if n == 0 {
        return 0.0;
    }
    let nf = n as f64;
    let mut sum = 0.0f64;
    let mut sq = 0.0f64;
    for &raw in slice {
        let v = raw as f64;
        sum += v;
        sq += v * v;
    }
    if !sum.is_finite() || !sq.is_finite() {
        return ac_rms_f32_safe(slice);
    }
    let raw_rms = (sq / nf).sqrt();
    if raw_rms < 1e-6 {
        return raw_rms;
    }
    let mean = sum / nf;
    let den = sq - nf * mean * mean;
    if den <= 1e-8 * sq {
        return ac_rms_f32_safe(slice);
    }
    if den > 1e-12 {
        (den / nf).sqrt()
    } else {
        raw_rms
    }
}

#[cold]
fn ac_rms_f32_safe(slice: &[f32]) -> f64 {
    let n = slice.len();
    if n == 0 {
        return 0.0;
    }
    let nf = n as f64;
    let mut sum = 0.0f64;
    let mut sq = 0.0f64;
    for &raw in slice {
        let v = sanitize_f32(raw) as f64;
        sum += v;
        sq += v * v;
    }
    let raw_rms = (sq / nf).sqrt();
    if raw_rms < 1e-6 {
        return raw_rms;
    }
    let mean = sum / nf;
    let mut den = 0.0f64;
    for &raw in slice {
        let d = sanitize_f32(raw) as f64 - mean;
        den += d * d;
    }
    if den > 1e-12 {
        (den / nf).sqrt()
    } else {
        raw_rms
    }
}

pub(super) fn pearson_and_rms(a: &[f32], b: &[f32]) -> CorrRms {
    let n = a.len().min(b.len());
    if n == 0 {
        return CorrRms {
            corr: 1.0,
            rms_a: 0.0,
            rms_b: 0.0,
        };
    }
    let a = &a[..n];
    let b = &b[..n];
    let nf = n as f64;

    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sq_a = 0.0f64;
    let mut sq_b = 0.0f64;
    let mut dot = 0.0f64;
    for i in 0..n {
        let va = a[i] as f64;
        let vb = b[i] as f64;
        sum_a += va;
        sum_b += vb;
        sq_a += va * va;
        sq_b += vb * vb;
        dot += va * vb;
    }

    if !(sum_a.is_finite()
        && sum_b.is_finite()
        && sq_a.is_finite()
        && sq_b.is_finite()
        && dot.is_finite())
    {
        return pearson_and_rms_safe(a, b);
    }

    let raw_rms_a = (sq_a / nf).sqrt();
    let raw_rms_b = (sq_b / nf).sqrt();
    if let Some(silent) = silence_corr_rms(raw_rms_a, raw_rms_b) {
        return silent;
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let den_a = sq_a - nf * mean_a * mean_a;
    let den_b = sq_b - nf * mean_b * mean_b;
    if den_a <= 1e-8 * sq_a || den_b <= 1e-8 * sq_b {
        return pearson_and_rms_safe(a, b);
    }

    let num = dot - nf * mean_a * mean_b;
    finalize_corr_rms(raw_rms_a, raw_rms_b, mean_a, mean_b, num, den_a, den_b, nf)
}

#[cold]
fn pearson_and_rms_safe(a: &[f32], b: &[f32]) -> CorrRms {
    let n = a.len().min(b.len());
    if n == 0 {
        return CorrRms {
            corr: 1.0,
            rms_a: 0.0,
            rms_b: 0.0,
        };
    }
    let nf = n as f64;
    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sq_a = 0.0f64;
    let mut sq_b = 0.0f64;
    for i in 0..n {
        let va = sanitize_f32(a[i]) as f64;
        let vb = sanitize_f32(b[i]) as f64;
        sum_a += va;
        sum_b += vb;
        sq_a += va * va;
        sq_b += vb * vb;
    }
    let raw_rms_a = (sq_a / nf).sqrt();
    let raw_rms_b = (sq_b / nf).sqrt();
    if let Some(silent) = silence_corr_rms(raw_rms_a, raw_rms_b) {
        return silent;
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let mut num = 0.0f64;
    let mut den_a = 0.0f64;
    let mut den_b = 0.0f64;
    for i in 0..n {
        let da = sanitize_f32(a[i]) as f64 - mean_a;
        let db = sanitize_f32(b[i]) as f64 - mean_b;
        num += da * db;
        den_a += da * da;
        den_b += db * db;
    }

    finalize_corr_rms(raw_rms_a, raw_rms_b, mean_a, mean_b, num, den_a, den_b, nf)
}

fn downsample_waveform_curve(samples: &[f32], target_points: usize) -> Vec<f32> {
    if samples.is_empty() || target_points == 0 {
        return Vec::new();
    }
    if samples.len() == 1 {
        return vec![sanitize_f32(samples[0]); target_points];
    }

    if samples.len() <= target_points {
        let mut out = Vec::with_capacity(target_points);
        let max_src = (samples.len() - 1) as f64;
        let denom = (target_points.saturating_sub(1)).max(1) as f64;
        for i in 0..target_points {
            let pos = (i as f64 / denom) * max_src;
            let lo = pos.floor() as usize;
            let hi = (lo + 1).min(samples.len() - 1);
            let frac = (pos - lo as f64) as f32;
            out.push(sanitize_f32(samples[lo]) * (1.0 - frac) + sanitize_f32(samples[hi]) * frac);
        }
        return out;
    }

    let mut out = Vec::with_capacity(target_points);
    for i in 0..target_points {
        let start = ((i as u64 * samples.len() as u64) / target_points as u64) as usize;
        let end = ((((i + 1) as u64 * samples.len() as u64) / target_points as u64) as usize)
            .max(start + 1)
            .min(samples.len());
        let mut best = sanitize_f32(samples[start]);
        let mut best_abs = best.abs();
        for &raw_v in &samples[start + 1..end] {
            let v = sanitize_f32(raw_v);
            let av = v.abs();
            if av > best_abs {
                best_abs = av;
                best = v;
            }
        }
        out.push(best);
    }
    out
}

/// Snaps a boundary timestamp to the lowest-cost rising zero crossing in a local search window.
/// Subtracts per-channel local DC first and penalizes stereo amplitude to avoid L/R clicks.
pub fn snap_to_zero_crossing(channels: &[Vec<f32>], sample_rate: u32, time_sec: f64) -> f64 {
    if !time_sec.is_finite() {
        return 0.0;
    }
    if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
        return time_sec.max(0.0);
    }

    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let center =
        ((time_sec * sr).round() as isize).clamp(0, total_frames.saturating_sub(1) as isize);
    let radius = ((0.015 * sr).round() as isize).max(1);
    let lo = (center - radius).max(1) as usize;
    let hi = (center + radius).min(total_frames.saturating_sub(1) as isize) as usize;

    if hi <= lo {
        return center as f64 / sr;
    }

    let dc_radius = ((0.025 * sr).round() as isize).max(radius);
    let dc_lo = (center - dc_radius).max(0) as usize;
    let dc_hi = (center + dc_radius).min(total_frames.saturating_sub(1) as isize) as usize;
    let dc_cnt = (dc_hi - dc_lo + 1).max(1) as f64;
    let dc_means: Vec<f32> = channels
        .iter()
        .map(|ch| {
            let sum: f64 = ch[dc_lo..=dc_hi]
                .iter()
                .map(|&v| sanitize_f32(v) as f64)
                .sum();
            (sum / dc_cnt) as f32
        })
        .collect();

    let n_ch = channels.len() as f32;
    let inv_ch = 1.0 / n_ch;
    let mono_ac = |idx: usize| -> f32 {
        let mut s = 0.0f32;
        for (c, ch) in channels.iter().enumerate() {
            s += sanitize_f32(ch[idx]) - dc_means[c];
        }
        s * inv_ch
    };
    let stereo_abs_ac = |idx: usize| -> f64 {
        let mut s = 0.0f64;
        for (c, ch) in channels.iter().enumerate() {
            s += (sanitize_f32(ch[idx]) - dc_means[c]).abs() as f64;
        }
        s * inv_ch as f64
    };

    let rms_win = ((0.001 * sr).round() as usize).max(2);
    let local_rms = |idx: usize| -> f64 {
        let a = idx.saturating_sub(rms_win);
        let b = (idx + rms_win).min(total_frames);
        let mut sq = 0.0f64;
        for i in a..b {
            let v = mono_ac(i) as f64;
            sq += v * v;
        }
        (sq / (b - a).max(1) as f64).sqrt()
    };

    let mut best_rising: Option<(usize, f64)> = None;
    let mut best_quiet: (usize, f64) = (center as usize, f64::INFINITY);

    for idx in lo..=hi {
        let prev = mono_ac(idx - 1);
        let curr = mono_ac(idx);
        let dist_penalty = ((idx as isize - center).abs() as f64) / (radius as f64) * 0.015;
        let stereo_amp = stereo_abs_ac(idx);

        let quiet_cost = stereo_amp + dist_penalty;
        if quiet_cost < best_quiet.1 {
            best_quiet = (idx, quiet_cost);
        }

        if prev <= 0.0 && curr > 0.0 {
            let crossing_amp = (prev.abs() + curr.abs()) as f64 * 0.5;
            let cost = crossing_amp + 0.40 * stereo_amp + local_rms(idx) * 0.30 + dist_penalty;
            if best_rising.is_none_or(|(_, best_cost)| cost < best_cost) {
                best_rising = Some((idx, cost));
            }
        }
    }

    let chosen = best_rising.map_or(best_quiet.0, |(idx, _)| idx);
    chosen as f64 / sr
}

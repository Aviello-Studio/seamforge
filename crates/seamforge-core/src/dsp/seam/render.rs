use std::f64::consts::{FRAC_PI_2, PI};

use super::correlation::pearson_and_rms;
use super::filters::{DUAL_BAND_CROSSOVER_HZ, extract_low_band_with_preroll, sanitize_f32};
use super::preview::build_preview_from_fade_mono;
use crate::dsp::types::{CrossfadeCurve, RenderedLoop, SeamPreviewData};
use crate::error::AppError;
use crate::model::validate_uniform_channels;

#[derive(Debug, Clone, Copy)]
pub(super) struct LoopBounds {
    pub start_idx: usize,
    pub end_idx: usize,
    pub fade_samples: usize,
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

pub(super) fn resolve_loop_bounds(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
) -> Result<LoopBounds, AppError> {
    let total_frames = validate_uniform_channels(channels)?;
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if !start_sec.is_finite() || !end_sec.is_finite() || !crossfade_ms.is_finite() {
        return Err(AppError::InvalidRange(
            "Loop parameters must be finite numbers".to_string(),
        ));
    }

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

pub(super) fn compute_channel_dc_offsets(
    channels: &[Vec<f32>],
    start_idx: usize,
    end_idx: usize,
) -> Vec<f32> {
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

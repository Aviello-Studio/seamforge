use super::correlation::compute_overlap_continuity;
use super::filters::sanitize_f32;
use super::render::{
    CrossfadeSpan, FadeWeights, LoopBounds, blend_channel_crossfade_with,
    compute_channel_dc_offsets, resolve_loop_bounds,
};
use crate::dsp::types::{CrossfadeCurve, SeamPreviewData};
use crate::error::AppError;

pub(super) const SEAM_PREVIEW_POINTS: usize = 240;

pub(super) fn build_preview_from_fade_mono(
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

pub(crate) fn downsample_waveform_curve(samples: &[f32], target_points: usize) -> Vec<f32> {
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
    let total_frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return time_sec.max(0.0);
    }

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

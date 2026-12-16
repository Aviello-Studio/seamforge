use crate::dsp::types::SeamPreviewData;
use crate::model::finite_or_zero;

const PREVIEW_POINTS: usize = 240;

pub(super) fn build_foldback_preview(
    source: &[Vec<f32>],
    rendered: &[Vec<f32>],
    start_idx: usize,
    end_idx: usize,
    sample_rate: u32,
    fold_samples: usize,
) -> SeamPreviewData {
    let body_len = rendered[0].len();
    let total_src = source[0].len();
    let sr = sample_rate as f64;
    let margin = ((0.040 * sr).round() as usize).min(body_len / 2).max(1);
    let win_len = (2 * margin).max(2);
    let inv_ch = 1.0 / rendered.len() as f32;

    let mono_rendered =
        |idx: usize| -> f32 { rendered.iter().map(|ch| ch[idx]).sum::<f32>() * inv_ch };
    let mono_source = |idx: isize| -> f32 {
        if idx < 0 || idx as usize >= total_src {
            return 0.0;
        }
        source
            .iter()
            .map(|ch| finite_or_zero(ch[idx as usize]))
            .sum::<f32>()
            * inv_ch
    };

    let mut tail_raw = Vec::with_capacity(win_len);
    let mut head_raw = Vec::with_capacity(win_len);
    let mut blended_raw = Vec::with_capacity(win_len);

    for k in 0..win_len {
        let offset = k as isize - margin as isize;
        tail_raw.push(mono_source(end_idx as isize + offset));
        head_raw.push(mono_source(start_idx as isize + offset));
        let b = if k < margin {
            mono_rendered(body_len - margin + k)
        } else {
            mono_rendered(k - margin)
        };
        blended_raw.push(b);
    }

    // Correlate same-phase post-seam slices (post-end reverb tail vs beat-1 head).
    let corr = slice_corr(&tail_raw[margin..], &head_raw[margin..]);
    let jump = (blended_raw[margin] - blended_raw[margin - 1]).abs() as f64;
    let edge_smooth = (-jump * 6.0).exp().clamp(0.0, 1.0);
    let seam_continuity = (0.5 * (corr * 0.5 + 0.5) + 0.5 * edge_smooth).clamp(0.0, 1.0);
    let fold_ratio = (fold_samples as f64 / win_len as f64).min(0.5);

    SeamPreviewData {
        tail: downsample_curve_peaks(&tail_raw, PREVIEW_POINTS),
        head: downsample_curve_peaks(&head_raw, PREVIEW_POINTS),
        blended: downsample_curve_peaks(&blended_raw, PREVIEW_POINTS),
        crossfade_start_ratio: 0.5,
        crossfade_end_ratio: (0.5 + fold_ratio).min(1.0),
        phase_correlation: corr.clamp(-1.0, 1.0),
        seam_continuity,
        loop_duration: body_len as f64 / sr,
    }
}

fn slice_corr(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let mut num = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for i in 0..n {
        let x = a[i] as f64;
        let y = b[i] as f64;
        num += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom <= 1e-12 {
        1.0
    } else {
        (num / denom).clamp(-1.0, 1.0)
    }
}

/// Bucket peak-picking downsample matching `seam/preview.rs` so HF transients never alias.
fn downsample_curve_peaks(samples: &[f32], target_points: usize) -> Vec<f32> {
    if samples.is_empty() || target_points == 0 {
        return Vec::new();
    }
    if samples.len() == 1 {
        return vec![finite_or_zero(samples[0]); target_points];
    }
    if samples.len() <= target_points {
        let mut out = Vec::with_capacity(target_points);
        let max_src = (samples.len() - 1) as f64;
        let denom = target_points.saturating_sub(1).max(1) as f64;
        for i in 0..target_points {
            let pos = (i as f64 / denom) * max_src;
            let lo = pos.floor() as usize;
            let hi = (lo + 1).min(samples.len() - 1);
            let frac = (pos - lo as f64) as f32;
            out.push(finite_or_zero(
                samples[lo] * (1.0 - frac) + samples[hi] * frac,
            ));
        }
        return out;
    }

    let mut out = Vec::with_capacity(target_points);
    for i in 0..target_points {
        let lo = (i * samples.len()) / target_points;
        let hi = (((i + 1) * samples.len()) / target_points)
            .max(lo + 1)
            .min(samples.len());
        let mut peak = 0.0f32;
        for &s in &samples[lo..hi] {
            let v = finite_or_zero(s);
            if v.abs() > peak.abs() {
                peak = v;
            }
        }
        out.push(peak);
    }
    out
}

use std::f64::consts::PI;

use crate::dsp::seam::downsample_waveform_curve;
use crate::dsp::types::SeamPreviewData;
use crate::model::finite_or_zero;

const PREVIEW_POINTS: usize = 240;

pub(super) struct FoldbackPreviewSpec<'a> {
    pub source: &'a [Vec<f32>],
    pub rendered_tail: &'a [&'a [f32]],
    pub rendered_head: &'a [&'a [f32]],
    pub body_len: usize,
    pub start_idx: usize,
    pub end_idx: usize,
    pub sample_rate: u32,
    pub fold_samples: usize,
}

pub(super) fn build_foldback_preview(
    source: &[Vec<f32>],
    rendered: &[Vec<f32>],
    start_idx: usize,
    end_idx: usize,
    sample_rate: u32,
    fold_samples: usize,
) -> SeamPreviewData {
    let body_len = rendered[0].len();
    let sr = sample_rate as f64;
    let margin = ((0.040 * sr).round() as usize).min(body_len / 2).max(1);
    let tail_slices: Vec<&[f32]> = rendered
        .iter()
        .map(|ch| &ch[body_len - margin..body_len])
        .collect();
    let head_slices: Vec<&[f32]> = rendered.iter().map(|ch| &ch[..margin]).collect();
    build_foldback_preview_slices(&FoldbackPreviewSpec {
        source,
        rendered_tail: &tail_slices,
        rendered_head: &head_slices,
        body_len,
        start_idx,
        end_idx,
        sample_rate,
        fold_samples,
    })
}

pub(super) fn build_foldback_preview_slices(spec: &FoldbackPreviewSpec<'_>) -> SeamPreviewData {
    let total_src = spec.source[0].len();
    let sr = spec.sample_rate as f64;
    let margin = ((0.040 * sr).round() as usize)
        .min(spec.body_len / 2)
        .max(1);
    let win_len = (2 * margin).max(2);
    let inv_ch = 1.0 / spec.rendered_tail.len().max(1) as f32;

    let mono_slice = |slices: &[&[f32]], idx: usize| -> f32 {
        slices.iter().map(|ch| ch[idx]).sum::<f32>() * inv_ch
    };
    let mono_source = |idx: isize| -> f32 {
        if idx < 0 || idx as usize >= total_src {
            return 0.0;
        }
        spec.source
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
        tail_raw.push(mono_source(spec.end_idx as isize + offset));
        head_raw.push(mono_source(spec.start_idx as isize + offset));
        let b = if k < margin {
            mono_slice(spec.rendered_tail, k)
        } else {
            mono_slice(spec.rendered_head, k - margin)
        };
        blended_raw.push(b);
    }

    // Correlate same-phase post-seam slices (post-end reverb tail vs beat-1 head).
    let corr = slice_corr(&tail_raw[margin..], &head_raw[margin..]);
    let jump = (blended_raw[margin] - blended_raw[margin - 1]).abs() as f64;
    let edge_smooth = (-jump * 6.0).exp().clamp(0.0, 1.0);
    let seam_continuity = (0.5 * (corr * 0.5 + 0.5) + 0.5 * edge_smooth).clamp(0.0, 1.0);
    let fold_ratio = (spec.fold_samples as f64 / win_len as f64).min(0.5);

    SeamPreviewData {
        tail: downsample_waveform_curve(&tail_raw, PREVIEW_POINTS),
        head: downsample_waveform_curve(&head_raw, PREVIEW_POINTS),
        blended: downsample_waveform_curve(&blended_raw, PREVIEW_POINTS),
        crossfade_start_ratio: 0.5,
        crossfade_end_ratio: (0.5 + fold_ratio).min(1.0),
        phase_correlation: corr.clamp(-1.0, 1.0),
        seam_continuity,
        loop_duration: spec.body_len as f64 / sr,
    }
}

pub(super) fn build_dj_wrap_preview(
    source: &[Vec<f32>],
    sample_rate: u32,
    start_idx: usize,
    end_idx: usize,
    fade_samples: usize,
    fade_mono: &[f32],
) -> SeamPreviewData {
    let total_src = source.first().map_or(0, Vec::len);
    let sr = sample_rate as f64;
    let region_len = end_idx.saturating_sub(start_idx);
    let loop_duration = region_len.saturating_sub(fade_samples) as f64 / sr;
    let margin = (fade_samples / 10).clamp(16, ((0.200 * sr).round() as usize).max(16));
    let win_len = (fade_samples + 2 * margin).max(2);
    let inv_ch = 1.0 / source.len().max(1) as f32;

    let sample_mono = |idx: isize| -> f32 {
        if idx < 0 || (idx as usize) >= total_src {
            return 0.0;
        }
        source
            .iter()
            .map(|ch| finite_or_zero(ch[idx as usize]))
            .sum::<f32>()
            * inv_ch
    };

    let tail_origin = end_idx as isize - fade_samples as isize;
    let head_origin = start_idx as isize;
    let mut tail_raw = Vec::with_capacity(win_len);
    let mut head_raw = Vec::with_capacity(win_len);
    let mut blended_raw = Vec::with_capacity(win_len);

    for k in 0..win_len {
        let offset = k as isize - margin as isize;
        let t_s = sample_mono(tail_origin + offset);
        let h_s = sample_mono(head_origin + offset);
        let b_s = if k < margin {
            t_s
        } else if k < margin + fade_samples {
            fade_mono[k - margin]
        } else {
            h_s
        };
        tail_raw.push(t_s);
        head_raw.push(h_s);
        blended_raw.push(b_s);
    }

    let edge_in_jump = (blended_raw[margin] - blended_raw[margin - 1]).abs() as f64;
    let end_k = (margin + fade_samples).min(win_len - 1);
    let edge_out_jump = (blended_raw[end_k] - blended_raw[end_k.saturating_sub(1)]).abs() as f64;
    let edge_smooth = (-edge_in_jump.max(edge_out_jump) * 6.0)
        .exp()
        .clamp(0.0, 1.0);
    let rms_tail = slice_rms(&tail_raw[margin..margin + fade_samples]);
    let rms_head = slice_rms(&head_raw[margin..margin + fade_samples]);
    let rms_blend = slice_rms(fade_mono);
    let ref_rms = 0.5 * (rms_tail + rms_head);
    let rms_match = if ref_rms > 1e-6 {
        (1.0 - (rms_blend - ref_rms).abs() / (ref_rms + 1e-6)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let seam_continuity = (0.55 * edge_smooth + 0.45 * rms_match).clamp(0.0, 1.0);
    let phase_corr = (0.55 * rms_match + 0.45 * edge_smooth).clamp(0.0, 1.0);

    SeamPreviewData {
        tail: downsample_waveform_curve(&tail_raw, PREVIEW_POINTS),
        head: downsample_waveform_curve(&head_raw, PREVIEW_POINTS),
        blended: downsample_waveform_curve(&blended_raw, PREVIEW_POINTS),
        crossfade_start_ratio: margin as f64 / win_len as f64,
        crossfade_end_ratio: (margin + fade_samples) as f64 / win_len as f64,
        phase_correlation: phase_corr,
        seam_continuity,
        loop_duration,
    }
}

fn slice_rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = s as f64;
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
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

pub(super) fn build_micro_stretch_seam_window(
    channels: &[Vec<f32>],
    start_idx: usize,
    prefix_len: usize,
    stretched: &[Vec<f32>],
    overlap: usize,
    side_len: usize,
) -> Vec<Vec<f32>> {
    let keep_prefix = prefix_len - overlap;
    let tail_len = stretched.first().map_or(0, Vec::len);
    let assembled_frames = prefix_len + tail_len.saturating_sub(overlap);
    let tail_origin = assembled_frames - side_len;

    let sample_at = |src: &[f32], tail: &[f32], pos: usize| -> f32 {
        if pos < keep_prefix {
            finite_or_zero(src[start_idx + pos])
        } else if pos < prefix_len {
            let i = pos - keep_prefix;
            let t = (i as f64 + 0.5) / overlap as f64;
            let w_in = 0.5 - 0.5 * (PI * t).cos();
            let a = finite_or_zero(src[start_idx + keep_prefix + i]) as f64;
            let b = finite_or_zero(tail[i]) as f64;
            (a * (1.0 - w_in) + b * w_in) as f32
        } else {
            finite_or_zero(tail[pos - keep_prefix])
        }
    };

    channels
        .iter()
        .zip(stretched.iter())
        .map(|(src, tail)| {
            let mut dst = Vec::with_capacity(2 * side_len);
            for pos in 0..side_len {
                dst.push(sample_at(src, tail, pos));
            }
            for offset in 0..side_len {
                dst.push(sample_at(src, tail, tail_origin + offset));
            }
            dst
        })
        .collect()
}

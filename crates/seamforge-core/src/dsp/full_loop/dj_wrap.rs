use std::sync::atomic::AtomicBool;

use super::dj_wrap_mix::{
    blend_channel_dj_wrap, blend_stereo_mid_side_dj_wrap, compute_wrap_rms_shift_db,
    has_true_stereo_width,
};
use super::preview::build_dj_wrap_preview;
use super::render::limit_if_over_ceiling;
use crate::dsp::math::blend_edge_cosine;
use crate::dsp::seam::{compute_seam_preview, render_loop_and_preview};
use crate::dsp::transition::{OnsetAlignSpec, align_entry_b_to_onsets};
use crate::dsp::types::{CrossfadeCurve, RenderedLoop, SeamPreviewData};
use crate::error::AppError;
use crate::model::finite_or_zero;

pub(super) use super::dj_wrap_plan::{DJ_WRAP_MIN_MS, promote_full_track_wrap_fade};

const ONSET_MARGIN_SEC: f64 = 0.044;

pub(super) struct DjWrapSpec {
    pub sample_rate: u32,
    pub start_idx: usize,
    pub end_idx: usize,
    pub requested_fade: usize,
    pub curve: CrossfadeCurve,
}

struct AlignedWrap {
    start_idx: usize,
    end_idx: usize,
    fade_samples: usize,
}

struct WrapWindow {
    body_start: usize,
    body_end: usize,
    safe_start: usize,
    safe_end: usize,
    fade_samples: usize,
    sample_rate: u32,
    shift_db: f64,
}

enum DjWrapPlan {
    ShortFallback(usize),
    Ready {
        win: WrapWindow,
        use_stereo_ms: bool,
    },
}

fn plan_dj_edge_wrap(channels: &[Vec<f32>], total_frames: usize, spec: &DjWrapSpec) -> DjWrapPlan {
    let sr = spec.sample_rate as f64;
    let raw_span = spec.end_idx.saturating_sub(spec.start_idx);
    let align_margin = (ONSET_MARGIN_SEC * sr).ceil() as usize;
    let max_fade = if raw_span > align_margin + 64 {
        (raw_span - align_margin - 1) / 2
    } else {
        raw_span.saturating_sub(1) / 2
    };
    let initial_fade = spec.requested_fade.min(max_fade);
    if initial_fade < 32 {
        return DjWrapPlan::ShortFallback(initial_fade);
    }

    let aligned = align_wrap_endpoints(
        channels,
        total_frames,
        spec.start_idx,
        spec.end_idx,
        initial_fade,
        spec.sample_rate,
    );
    let safe_start = aligned.start_idx;
    let safe_end = aligned.end_idx;
    let fade_samples = aligned.fade_samples;
    let tail_start = safe_end - fade_samples;
    let body_start = safe_start + fade_samples;
    let body_end = tail_start;

    let shift_db = compute_wrap_rms_shift_db(channels, tail_start, safe_start, fade_samples);
    let use_stereo_ms = channels.len() == 2
        && spec.curve == CrossfadeCurve::EqualPower
        && has_true_stereo_width(
            &channels[0][tail_start..safe_end],
            &channels[1][tail_start..safe_end],
            &channels[0][safe_start..safe_start + fade_samples],
            &channels[1][safe_start..safe_start + fade_samples],
        );

    DjWrapPlan::Ready {
        win: WrapWindow {
            body_start,
            body_end,
            safe_start,
            safe_end,
            fade_samples,
            sample_rate: spec.sample_rate,
            shift_db,
        },
        use_stereo_ms,
    }
}

/// Renders a musical multi-beat / multi-bar full-track wrap (`>= 450 ms`) by onset-locking the
/// outgoing outro `[end - fade .. end]` against the incoming intro `[start .. start + fade]` and
/// blending them via stereo Mid/Side vocal-handoff 3-band LR4 (or mono fallback for dual-mono)
/// with capped RMS leveling and 20 ms dry boundary edge blending.
pub(super) fn render_dj_edge_wrap(
    channels: &[Vec<f32>],
    total_frames: usize,
    spec: DjWrapSpec,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
    let sr = spec.sample_rate as f64;
    let (win, use_stereo_ms) = match plan_dj_edge_wrap(channels, total_frames, &spec) {
        DjWrapPlan::ShortFallback(initial_fade) => {
            return render_loop_and_preview(
                channels,
                spec.sample_rate,
                spec.start_idx as f64 / sr,
                spec.end_idx as f64 / sr,
                (initial_fade as f64 / sr) * 1000.0,
                spec.curve,
            );
        }
        DjWrapPlan::Ready { win, use_stereo_ms } => (win, use_stereo_ms),
    };

    let (wrap_channels, fade_mono) =
        render_dj_wrap_slice(channels, &win, use_stereo_ms, spec.curve, cancel)?;
    let out_len = win.body_end.saturating_sub(win.body_start) + win.fade_samples;
    let mut out_channels = Vec::with_capacity(channels.len());
    for (src, wrap) in channels.iter().zip(&wrap_channels) {
        let mut dst = Vec::with_capacity(out_len);
        if win.body_end > win.body_start {
            dst.extend(
                src[win.body_start..win.body_end]
                    .iter()
                    .copied()
                    .map(finite_or_zero),
            );
        }
        dst.extend_from_slice(wrap);
        out_channels.push(dst);
    }

    limit_if_over_ceiling(&mut out_channels, win.sample_rate);

    let preview = build_dj_wrap_preview(
        channels,
        win.sample_rate,
        win.safe_start,
        win.safe_end,
        win.fade_samples,
        &fade_mono,
    );
    let rendered = RenderedLoop {
        channels: out_channels,
        sample_rate: win.sample_rate,
        duration: out_len as f64 / sr,
        source_start_sec: win.safe_start as f64 / sr,
        source_end_sec: win.safe_end as f64 / sr,
        fade_samples: win.fade_samples,
    };
    Ok((rendered, preview))
}

/// Lightweight preview counterpart of `render_dj_edge_wrap`: computes only the overlap blend
/// slice without allocating or limiting the full-track body.
pub(super) fn preview_dj_edge_wrap(
    channels: &[Vec<f32>],
    total_frames: usize,
    spec: DjWrapSpec,
    cancel: &AtomicBool,
) -> Result<SeamPreviewData, AppError> {
    let sr = spec.sample_rate as f64;
    let (win, use_stereo_ms) = match plan_dj_edge_wrap(channels, total_frames, &spec) {
        DjWrapPlan::ShortFallback(initial_fade) => {
            return compute_seam_preview(
                channels,
                spec.sample_rate,
                spec.start_idx as f64 / sr,
                spec.end_idx as f64 / sr,
                (initial_fade as f64 / sr) * 1000.0,
                spec.curve,
            );
        }
        DjWrapPlan::Ready { win, use_stereo_ms } => (win, use_stereo_ms),
    };

    let (_, fade_mono) = render_dj_wrap_slice(channels, &win, use_stereo_ms, spec.curve, cancel)?;
    Ok(build_dj_wrap_preview(
        channels,
        win.sample_rate,
        win.safe_start,
        win.safe_end,
        win.fade_samples,
        &fade_mono,
    ))
}

fn align_wrap_endpoints(
    channels: &[Vec<f32>],
    total_frames: usize,
    start_idx: usize,
    end_idx: usize,
    fade_samples: usize,
    sample_rate: u32,
) -> AlignedWrap {
    let sr = sample_rate as f64;
    let align_margin = (ONSET_MARGIN_SEC * sr).ceil() as usize;
    let tail_start = end_idx - fade_samples;

    // Reserve symmetric +/-36 ms negative-lag headroom even when `start_idx` is near frame 0.
    let probe_pad = if start_idx < align_margin {
        let need = align_margin - start_idx;
        if fade_samples > need + sample_rate as usize {
            need
        } else {
            0
        }
    } else {
        0
    };
    let probe_a = tail_start + probe_pad;
    let probe_b = start_idx + probe_pad;
    let probe_overlap_sec = fade_samples.saturating_sub(probe_pad) as f64 / sr;

    let aligned_probe_b = align_entry_b_to_onsets(&OnsetAlignSpec {
        ch_a: channels,
        ch_b: channels,
        exit_a_frame: probe_a,
        entry_b_frame: probe_b,
        overlap_sec: probe_overlap_sec,
        sr: sample_rate,
        speed_ratio_b: 1.0,
        use_ramp: false,
    });
    let delta = aligned_probe_b as isize - probe_b as isize;
    let fallback = AlignedWrap {
        start_idx,
        end_idx,
        fade_samples,
    };

    if delta == 0 {
        return fallback;
    }
    if delta > 0 {
        let d = delta as usize;
        if start_idx + d + fade_samples * 2 <= end_idx
            && start_idx + d + fade_samples <= total_frames
        {
            return AlignedWrap {
                start_idx: start_idx + d,
                end_idx,
                fade_samples,
            };
        }
        return fallback;
    }

    let d = (-delta) as usize;
    if start_idx >= d {
        return AlignedWrap {
            start_idx: start_idx - d,
            end_idx,
            fade_samples,
        };
    }
    let rem = d - start_idx;
    if end_idx + rem <= total_frames {
        return AlignedWrap {
            start_idx: 0,
            end_idx: end_idx + rem,
            fade_samples,
        };
    }
    if fade_samples > rem + 64 {
        return AlignedWrap {
            start_idx: 0,
            end_idx,
            fade_samples: fade_samples - rem,
        };
    }
    fallback
}

fn render_dj_wrap_slice(
    channels: &[Vec<f32>],
    win: &WrapWindow,
    use_stereo_ms: bool,
    curve: CrossfadeCurve,
    cancel: &AtomicBool,
) -> Result<(Vec<Vec<f32>>, Vec<f32>), AppError> {
    let tail_start = win.safe_end - win.fade_samples;
    if use_stereo_ms {
        let tail_l = &channels[0][tail_start..win.safe_end];
        let tail_r = &channels[1][tail_start..win.safe_end];
        let head_l = &channels[0][win.safe_start..win.safe_start + win.fade_samples];
        let head_r = &channels[1][win.safe_start..win.safe_start + win.fade_samples];

        let (mut wrap_l, mut wrap_r) = blend_stereo_mid_side_dj_wrap(
            (tail_l, tail_r),
            (head_l, head_r),
            win.sample_rate as f64,
            win.shift_db,
            cancel,
        )?;
        blend_edge_cosine(&mut wrap_l, tail_l, head_l, win.sample_rate);
        blend_edge_cosine(&mut wrap_r, tail_r, head_r, win.sample_rate);

        let fade_mono: Vec<f32> = wrap_l
            .iter()
            .zip(&wrap_r)
            .map(|(&l, &r)| 0.5 * (l + r))
            .collect();
        return Ok((vec![wrap_l, wrap_r], fade_mono));
    }

    let inv_ch = 1.0 / channels.len() as f32;
    let mut wrap_channels = Vec::with_capacity(channels.len());
    let mut fade_mono = vec![0.0f32; win.fade_samples];

    for ch in channels {
        let tail = &ch[tail_start..win.safe_end];
        let head = &ch[win.safe_start..win.safe_start + win.fade_samples];
        let mut wrap = blend_channel_dj_wrap(
            tail,
            head,
            win.sample_rate as f64,
            curve,
            win.shift_db,
            cancel,
        )?;
        blend_edge_cosine(&mut wrap, tail, head, win.sample_rate);
        for (m, &s) in fade_mono.iter_mut().zip(&wrap) {
            *m += s * inv_ch;
        }
        wrap_channels.push(wrap);
    }
    Ok((wrap_channels, fade_mono))
}

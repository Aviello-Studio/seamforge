use std::borrow::Cow;
use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::sync::atomic::AtomicBool;

use crate::dsp::biquad::Biquad;
use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

pub(super) const LOW_CROSSOVER_HZ: f64 = 150.0;
pub(super) const HIGH_CROSSOVER_HZ: f64 = 3_200.0;

/// Time-varying Butterworth biquad that preserves `z1`/`z2` across smooth cutoff updates.
pub(super) struct SweepBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
    sr: f64,
    highpass: bool,
}

impl SweepBiquad {
    pub(super) fn new(fc: f64, sr: f64, highpass: bool) -> Self {
        let mut flt = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
            sr,
            highpass,
        };
        flt.set_cutoff(fc);
        flt
    }

    pub(super) fn set_cutoff(&mut self, fc: f64) {
        let max_hz = 0.45 * self.sr;
        if !self.sr.is_finite() || !fc.is_finite() || self.sr <= 0.0 || max_hz < 1.0 {
            return;
        }
        let fc_c = fc.clamp(10.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_c / self.sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let num = if self.highpass {
            1.0 + cos_w0
        } else {
            1.0 - cos_w0
        };
        self.b0 = num * 0.5 / a0;
        self.b1 = if self.highpass { -num / a0 } else { num / a0 };
        self.b2 = self.b0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    #[inline]
    pub(super) fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub(super) fn match_channel_count(channels: &[Vec<f32>], target_ch: usize) -> Cow<'_, [Vec<f32>]> {
    if channels.len() == target_ch {
        return Cow::Borrowed(channels);
    }
    if channels.len() == 1 {
        return Cow::Owned(vec![channels[0].clone(); target_ch]);
    }
    Cow::Owned(
        (0..target_ch)
            .map(|c| channels[c % channels.len()].clone())
            .collect(),
    )
}

/// Resamples planar audio from `src_sr` to `dst_sr` using anti-aliased Catmull-Rom interpolation.
pub(super) fn resample_channels(
    channels: &[Vec<f32>],
    src_sr: u32,
    dst_sr: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let in_frames = channels.first().map_or(0, Vec::len);
    if in_frames == 0 || src_sr == 0 || dst_sr == 0 {
        return Ok(vec![Vec::new(); channels.len()]);
    }
    let stride = src_sr as f64 / dst_sr as f64;
    let out_frames = ((in_frames as f64 / stride).round().max(1.0)) as usize;
    let downsample = dst_sr < src_sr;
    let cutoff = 0.45 * dst_sr as f64;

    let mut out = Vec::with_capacity(channels.len());
    for ch in channels {
        let filtered: Option<Vec<f32>> = if downsample {
            let mut lp1 = Biquad::lowpass(cutoff, src_sr as f64);
            let mut lp2 = Biquad::lowpass(cutoff, src_sr as f64);
            Some(
                ch.iter()
                    .map(|&s| lp2.process(lp1.process(finite_or_zero(s) as f64)) as f32)
                    .collect(),
            )
        } else {
            None
        };
        let src = filtered.as_deref().unwrap_or(ch.as_slice());

        let mut dst = Vec::with_capacity(out_frames);
        let last = in_frames.saturating_sub(1);
        for i in 0..out_frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let pos = i as f64 * stride;
            let idx = (pos.floor() as usize).min(last);
            let frac = (pos - idx as f64).clamp(0.0, 1.0);
            let y0 = finite_or_zero(src[idx.saturating_sub(1)]) as f64;
            let y1 = finite_or_zero(src[idx]) as f64;
            let y2 = finite_or_zero(src[(idx + 1).min(last)]) as f64;
            let y3 = finite_or_zero(src[(idx + 2).min(last)]) as f64;
            dst.push(catmull_rom(y0, y1, y2, y3, frac) as f32);
        }
        out.push(dst);
    }
    Ok(out)
}

#[inline]
fn catmull_rom(y0: f64, y1: f64, y2: f64, y3: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

pub(super) fn blend_start_from_dry_a(
    overlap: &mut [Vec<f32>],
    ch_a: &[Vec<f32>],
    exit_a_frame: usize,
    splice_len: usize,
) {
    if splice_len < 2 {
        return;
    }
    let denom = splice_len as f64;
    for ch in 0..overlap.len() {
        let dst = &mut overlap[ch];
        let src = &ch_a[ch];
        for i in 0..splice_len {
            let w = 0.5 * (1.0 - (PI * i as f64 / denom).cos());
            let dry = finite_or_zero(src[exit_a_frame + i]) as f64;
            dst[i] = (dry * (1.0 - w) + dst[i] as f64 * w) as f32;
        }
    }
}

pub(super) fn blend_end_into_post_b(overlap: &mut [Vec<f32>], post_b: &[Vec<f32>], preroll: usize) {
    let ov_len = overlap.first().map_or(0, Vec::len);
    if preroll < 2 || ov_len < preroll {
        return;
    }
    let tail_start = ov_len - preroll;
    let denom = preroll as f64;
    for ch in 0..overlap.len() {
        let dst = &mut overlap[ch];
        let src = &post_b[ch];
        for (i, &sample) in src.iter().enumerate().take(preroll) {
            let w = 0.5 * (1.0 - (PI * (i + 1) as f64 / denom).cos());
            let idx = tail_start + i;
            dst[idx] = (dst[idx] as f64 * (1.0 - w) + sample as f64 * w) as f32;
        }
    }
}

pub(super) fn concatenate_segments(
    ch_a: &[Vec<f32>],
    exit_a_frame: usize,
    overlap: &[Vec<f32>],
    post_b: &[Vec<f32>],
    post_b_skip: usize,
) -> Vec<Vec<f32>> {
    let ov_len = overlap.first().map_or(0, Vec::len);
    let post_len = post_b
        .first()
        .map_or(0, Vec::len)
        .saturating_sub(post_b_skip);
    let total = exit_a_frame + ov_len + post_len;

    (0..ch_a.len())
        .map(|c| {
            let mut dst = Vec::with_capacity(total);
            dst.extend(ch_a[c][..exit_a_frame].iter().copied().map(finite_or_zero));
            dst.extend_from_slice(&overlap[c]);
            if post_b_skip < post_b[c].len() {
                dst.extend_from_slice(&post_b[c][post_b_skip..]);
            }
            dst
        })
        .collect()
}

pub(super) fn extract_slice(
    channels: &[Vec<f32>],
    start: usize,
    end: usize,
    gain: f32,
) -> Vec<Vec<f32>> {
    channels
        .iter()
        .map(|ch| {
            ch[start..end]
                .iter()
                .map(|&s| finite_or_zero(s) * gain)
                .collect()
        })
        .collect()
}

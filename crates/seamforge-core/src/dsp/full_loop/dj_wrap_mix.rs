use std::f64::consts::{FRAC_PI_2, LN_10, PI};
use std::sync::atomic::AtomicBool;

use crate::dsp::biquad::{Biquad, ThreeBandLr4};
use crate::dsp::math::{
    center_mid_handoff_gains, check_cancelled, has_true_stereo_width as stereo_pair_has_width,
    smoothstep_cos,
};
use crate::dsp::transition::{MID_CENTER_DIP_DEPTH, eq_bass_swap_low_gains};
use crate::dsp::types::CrossfadeCurve;
use crate::error::AppError;
use crate::model::finite_or_zero;

const WRAP_LOW_CROSSOVER_HZ: f64 = 240.0;
const WRAP_HIGH_CROSSOVER_HZ: f64 = 3_200.0;
const RMS_LEVEL_THRESHOLD_DB: f64 = 2.0;
const RMS_LEVEL_MAX_SHIFT_DB: f64 = 4.0;

/// Returns `true` when either stereo `(L, R)` slice carries meaningful side energy,
/// guarding Mid/Side vocal carving so dual-mono material falls back cleanly to mono blending.
pub(super) fn has_true_stereo_width(
    tail_l: &[f32],
    tail_r: &[f32],
    head_l: &[f32],
    head_r: &[f32],
) -> bool {
    stereo_pair_has_width(tail_l, tail_r) || stereo_pair_has_width(head_l, head_r)
}

/// Computes a capped S-curve RMS leveling shift in `[-4.0, +4.0]` dB when `tail` and `head`
/// differ by more than `2.0 dB` (positive when `head` is louder than `tail`).
pub(super) fn compute_wrap_rms_shift_db(
    channels: &[Vec<f32>],
    tail_start: usize,
    head_start: usize,
    fade_samples: usize,
) -> f64 {
    if channels.is_empty() || fade_samples == 0 {
        return 0.0;
    }
    let tail_rms = multichannel_rms(channels, tail_start, fade_samples);
    let head_rms = multichannel_rms(channels, head_start, fade_samples);
    if tail_rms < 1e-4 || head_rms < 1e-4 {
        return 0.0;
    }
    let diff_db = 20.0 * (head_rms / tail_rms).log10();
    if diff_db.abs() <= RMS_LEVEL_THRESHOLD_DB {
        0.0
    } else {
        diff_db.clamp(-RMS_LEVEL_MAX_SHIFT_DB, RMS_LEVEL_MAX_SHIFT_DB)
    }
}

fn multichannel_rms(channels: &[Vec<f32>], start: usize, len: usize) -> f64 {
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    for ch in channels {
        let end = (start + len).min(ch.len());
        if end <= start {
            continue;
        }
        for &s in &ch[start..end] {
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

#[inline]
fn level_gains(ln_shift: f64, u: f64) -> (f64, f64) {
    if ln_shift == 0.0 {
        (1.0, 1.0)
    } else {
        ((ln_shift * u).exp(), (-ln_shift * (1.0 - u)).exp())
    }
}

/// Blends true-stereo `(L, R)` slices using phase-flat `240 Hz / 3.2 kHz` LR4 splitting with
/// constant-power Mid/Side vocal handoff (`0.22..0.78`), crisp `<240 Hz` bass swap (`0.36..0.64`),
/// smooth equal-power sides + highs, and capped S-curve RMS leveling.
pub(super) fn blend_stereo_mid_side_dj_wrap(
    tail: (&[f32], &[f32]),
    head: (&[f32], &[f32]),
    sr: f64,
    shift_db: f64,
    cancel: &AtomicBool,
) -> Result<(Vec<f32>, Vec<f32>), AppError> {
    let (tail_l, tail_r) = tail;
    let (head_l, head_r) = head;
    let frames = tail_l
        .len()
        .min(tail_r.len())
        .min(head_l.len())
        .min(head_r.len());
    let denom = frames.saturating_sub(1).max(1) as f64;
    let ln_shift = shift_db * LN_10 / 20.0;

    let mut out_l = vec![0.0f32; frames];
    let mut out_r = vec![0.0f32; frames];
    let mut split_al = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);
    let mut split_ar = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);
    let mut split_bl = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);
    let mut split_br = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);

    for i in 0..frames {
        if i & 4095 == 0 {
            check_cancelled(cancel)?;
        }
        let t = i as f64 / denom;
        let u = smoothstep_cos(t);
        let (lev_a, lev_b) = level_gains(ln_shift, u);

        let (al_l, am_l, ah_l) = split_al.split(finite_or_zero(tail_l[i]) as f64 * lev_a);
        let (al_r, am_r, ah_r) = split_ar.split(finite_or_zero(tail_r[i]) as f64 * lev_a);
        let (bl_l, bm_l, bh_l) = split_bl.split(finite_or_zero(head_l[i]) as f64 * lev_b);
        let (bl_r, bm_r, bh_r) = split_br.split(finite_or_zero(head_r[i]) as f64 * lev_b);

        let (g_al, g_bl) = eq_bass_swap_low_gains(t);
        let (g_am, g_bm) = center_mid_handoff_gains(t);
        let ep_a = (u * FRAC_PI_2).cos();
        let ep_b = (u * FRAC_PI_2).sin();

        let am_m = 0.5 * (am_l + am_r);
        let am_s = 0.5 * (am_l - am_r);
        let bm_m = 0.5 * (bm_l + bm_r);
        let bm_s = 0.5 * (bm_l - bm_r);

        let mid_m = am_m * g_am + bm_m * g_bm;
        let mid_s = am_s * ep_a + bm_s * ep_b;

        out_l[i] = (al_l * g_al + bl_l * g_bl + (mid_m + mid_s) + ah_l * ep_a + bh_l * ep_b) as f32;
        out_r[i] = (al_r * g_al + bl_r * g_bl + (mid_m - mid_s) + ah_r * ep_a + bh_r * ep_b) as f32;
    }
    Ok((out_l, out_r))
}

pub(super) fn blend_channel_dj_wrap(
    tail: &[f32],
    head: &[f32],
    sr: f64,
    curve: CrossfadeCurve,
    shift_db: f64,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, AppError> {
    let frames = tail.len().min(head.len());
    let denom = frames.saturating_sub(1).max(1) as f64;
    let ln_shift = shift_db * LN_10 / 20.0;
    let mut out = vec![0.0f32; frames];

    match curve {
        CrossfadeCurve::EqualPower => {
            let mut split_a = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);
            let mut split_b = ThreeBandLr4::new(WRAP_LOW_CROSSOVER_HZ, WRAP_HIGH_CROSSOVER_HZ, sr);
            for i in 0..frames {
                if i & 4095 == 0 {
                    check_cancelled(cancel)?;
                }
                let t = i as f64 / denom;
                let u = smoothstep_cos(t);
                let (lev_a, lev_b) = level_gains(ln_shift, u);
                let (al, am, ah) = split_a.split(finite_or_zero(tail[i]) as f64 * lev_a);
                let (bl, bm, bh) = split_b.split(finite_or_zero(head[i]) as f64 * lev_b);
                let (g_al, g_bl) = eq_bass_swap_low_gains(t);
                let ep_a = (u * FRAC_PI_2).cos();
                let ep_b = (u * FRAC_PI_2).sin();
                let mid_dip = 1.0 - MID_CENTER_DIP_DEPTH * (PI * t).sin().powi(2);
                let y = al * g_al
                    + bl * g_bl
                    + (am * ep_a + bm * ep_b) * mid_dip
                    + ah * ep_a
                    + bh * ep_b;
                out[i] = y as f32;
            }
        }
        CrossfadeCurve::ConstantGain => {
            let mut lp_a1 = Biquad::lowpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut lp_a2 = Biquad::lowpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut hp_a1 = Biquad::highpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut hp_a2 = Biquad::highpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut lp_b1 = Biquad::lowpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut lp_b2 = Biquad::lowpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut hp_b1 = Biquad::highpass(WRAP_LOW_CROSSOVER_HZ, sr);
            let mut hp_b2 = Biquad::highpass(WRAP_LOW_CROSSOVER_HZ, sr);
            for i in 0..frames {
                if i & 4095 == 0 {
                    check_cancelled(cancel)?;
                }
                let t = i as f64 / denom;
                let u = smoothstep_cos(t);
                let (lev_a, lev_b) = level_gains(ln_shift, u);
                let xa = finite_or_zero(tail[i]) as f64 * lev_a;
                let xb = finite_or_zero(head[i]) as f64 * lev_b;
                let al = lp_a2.process(lp_a1.process(xa));
                let ah = hp_a2.process(hp_a1.process(xa));
                let bl = lp_b2.process(lp_b1.process(xb));
                let bh = hp_b2.process(hp_b1.process(xb));
                let ep_a = (u * FRAC_PI_2).cos();
                let ep_b = (u * FRAC_PI_2).sin();
                out[i] = (al * (1.0 - u) + bl * u + ah * ep_a + bh * ep_b) as f32;
            }
        }
    }
    Ok(out)
}

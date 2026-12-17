use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::AppError;
use crate::model::finite_or_zero;

const EDGE_BLEND_SEC: f64 = 0.020;
const STEREO_WIDTH_MIN_RATIO: f64 = 0.005;
const VOCAL_HANDOFF_START: f64 = 0.22;
const VOCAL_HANDOFF_END: f64 = 0.78;
const VOCAL_CENTER_DIP: f64 = 0.10;

pub(crate) fn check_cancelled(cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        Err(AppError::Cancelled)
    } else {
        Ok(())
    }
}

#[inline]
pub(crate) fn parabolic_offset(y_prev: f64, y_curr: f64, y_next: f64, eps: f64) -> f64 {
    let denom = y_prev - 2.0 * y_curr + y_next;
    if denom < -eps {
        (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    }
}

pub(crate) trait FloatOrd: Copy {
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering;
}

impl FloatOrd for f32 {
    #[inline]
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering {
        self.total_cmp(&other)
    }
}

impl FloatOrd for f64 {
    #[inline]
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering {
        self.total_cmp(&other)
    }
}

/// Partitions `vals` in O(n) to return the `q`-quantile (`q` in `[0.0, 1.0]`).
#[inline]
pub(crate) fn quantile_in_place<T: FloatOrd>(vals: &mut [T], q: f64) -> Option<T> {
    if vals.is_empty() {
        return None;
    }
    let q_clamped = q.clamp(0.0, 1.0);
    let idx = if (q_clamped - 0.5).abs() < 1e-12 {
        vals.len() / 2
    } else {
        (((vals.len() - 1) as f64) * q_clamped + 1e-12).floor() as usize
    };
    let target = idx.min(vals.len() - 1);
    let (_, &mut val, _) = vals.select_nth_unstable_by(target, |a, b| a.total_cmp_val(*b));
    Some(val)
}

/// Fits an OLS linear beat grid slope (inter-beat interval in seconds) across `beats`.
pub(crate) fn fit_ols_ibi(beats: &[f64], fallback: f64) -> f64 {
    let m = beats.len().saturating_sub(1);
    if m < 4 {
        return fallback.max(0.1);
    }
    let count = (m + 1) as f64;
    let mean_k = 0.5 * m as f64;
    let mean_t = beats.iter().sum::<f64>() / count;
    let mut num = 0.0f64;
    let mut den = 0.0f64;
    for (idx, &t) in beats.iter().enumerate() {
        let dk = idx as f64 - mean_k;
        num += dk * (t - mean_t);
        den += dk * dk;
    }
    if den > 1e-12 {
        (num / den).max(0.1)
    } else {
        fallback.max(0.1)
    }
}

/// Zero-slope raised-cosine S-curve on `[0, 1]` so fades enter and exit imperceptibly.
#[inline]
pub(crate) fn smoothstep_cos(t: f64) -> f64 {
    0.5 * (1.0 - (PI * t.clamp(0.0, 1.0)).cos())
}

/// Constant-power Mid/Side center-vocal handoff gains across `0.22..0.78` with a subtle center dip.
#[inline]
pub(crate) fn center_mid_handoff_gains(t: f64) -> (f64, f64) {
    if t <= VOCAL_HANDOFF_START {
        (1.0, 0.0)
    } else if t >= VOCAL_HANDOFF_END {
        (0.0, 1.0)
    } else {
        let u =
            smoothstep_cos((t - VOCAL_HANDOFF_START) / (VOCAL_HANDOFF_END - VOCAL_HANDOFF_START));
        let dip = 1.0 - VOCAL_CENTER_DIP * (PI * u).sin().powi(2);
        ((u * FRAC_PI_2).cos() * dip, (u * FRAC_PI_2).sin() * dip)
    }
}

/// Returns `true` when stereo `(left, right)` carries meaningful side energy (`>= 0.5%` of total),
/// guarding Mid/Side vocal handoff so dual-mono material falls back cleanly to mono blending.
pub(crate) fn has_true_stereo_width(left: &[f32], right: &[f32]) -> bool {
    let frames = left.len().min(right.len());
    if frames == 0 {
        return false;
    }
    let stride = (frames / 4096).max(1);
    let mut mid_energy = 0.0f64;
    let mut side_energy = 0.0f64;
    let mut i = 0;
    while i < frames {
        let l = finite_or_zero(left[i]) as f64;
        let r = finite_or_zero(right[i]) as f64;
        let m = 0.5 * (l + r);
        let s = 0.5 * (l - r);
        mid_energy += m * m;
        side_energy += s * s;
        i += stride;
    }
    let total = mid_energy + side_energy;
    mid_energy > 1e-9 && total > 1e-9 && (side_energy / total) >= STEREO_WIDTH_MIN_RATIO
}

/// Blends dry `dry_start` -> wet over the opening ~20 ms and wet -> dry `dry_end` over the
/// closing ~20 ms so IIR startup transients and all-pass phase shifts never click at splices.
pub(crate) fn blend_edge_cosine(
    wet: &mut [f32],
    dry_start: &[f32],
    dry_end: &[f32],
    sample_rate: u32,
) {
    let frames = wet.len().min(dry_start.len()).min(dry_end.len());
    if frames < 2 {
        return;
    }
    let blend = (frames / 6)
        .min((EDGE_BLEND_SEC * sample_rate as f64).round() as usize)
        .max(1);
    let denom = blend as f64;
    for i in 0..blend {
        let w = 0.5 * (1.0 - (PI * i as f64 / denom).cos());
        let dry = finite_or_zero(dry_start[i]) as f64;
        wet[i] = (dry * (1.0 - w) + wet[i] as f64 * w) as f32;
    }
    let tail_start = frames - blend;
    for i in 0..blend {
        let frac = (i + 1) as f64 / denom;
        let w = 0.5 * (1.0 - (PI * frac).cos());
        let idx = tail_start + i;
        let dry = finite_or_zero(dry_end[idx]) as f64;
        wet[idx] = (wet[idx] as f64 * (1.0 - w) + dry * w) as f32;
    }
}

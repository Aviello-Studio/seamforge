use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::AppError;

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

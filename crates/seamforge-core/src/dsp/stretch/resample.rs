use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;
use crate::par::prelude::*;

const SINC_HALF_TAPS: isize = 12;
const KAISER_BETA: f64 = 6.5;

/// Anti-aliased Kaiser-windowed sinc resampler that steps through `channels` at `stride`
/// input samples per output sample, producing exactly `out_frames` frames per channel.
pub(super) fn resample_kaiser_sinc(
    channels: &[Vec<f32>],
    out_frames: usize,
    stride: f64,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let in_frames = channels.first().map_or(0, Vec::len);
    if in_frames == 0 || out_frames == 0 {
        return Ok(vec![Vec::new(); channels.len()]);
    }

    // Bandlimit below Nyquist/stride when downsampling (pitching up).
    let cutoff = if stride > 1.0 {
        (0.96 / stride).clamp(0.1, 1.0)
    } else {
        1.0
    };
    let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
    let half = SINC_HALF_TAPS as f64;

    channels
        .par_iter()
        .map(|ch| {
            let mut out = vec![0.0f32; out_frames];
            for (i, dst) in out.iter_mut().enumerate() {
                if i & 4095 == 0 {
                    check_cancelled(cancel)?;
                }
                let src_pos = i as f64 * stride;
                let center = src_pos.floor() as isize;
                let mut acc = 0.0f64;
                let mut w_sum = 0.0f64;

                for tap in (1 - SINC_HALF_TAPS)..=SINC_HALF_TAPS {
                    let idx = center + tap;
                    if idx < 0 || idx >= in_frames as isize {
                        continue;
                    }
                    let dist = src_pos - idx as f64;
                    let norm_r = dist / half;
                    if norm_r.abs() >= 1.0 {
                        continue;
                    }
                    let win = bessel_i0(KAISER_BETA * (1.0 - norm_r * norm_r).sqrt()) * inv_i0_beta;
                    let k = sinc(dist * cutoff) * cutoff * win;
                    acc += finite_or_zero(ch[idx as usize]) as f64 * k;
                    w_sum += k;
                }

                *dst = if w_sum.abs() > 1e-9 {
                    (acc / w_sum) as f32
                } else {
                    0.0
                };
            }
            Ok(out)
        })
        .collect()
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

/// Zero-order modified Bessel function of the first kind `I_0(x)`.
#[inline]
fn bessel_i0(x: f64) -> f64 {
    let half_x_sq = 0.25 * x * x;
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    for k in 1..=24 {
        let kf = k as f64;
        term *= half_x_sq / (kf * kf);
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

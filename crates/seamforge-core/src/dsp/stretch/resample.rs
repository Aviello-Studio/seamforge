use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;
use crate::par::prelude::*;

const SINC_HALF_TAPS: usize = 12;
const NUM_TAPS: usize = SINC_HALF_TAPS * 2;
const FIRST_TAP_OFFSET: isize = 1 - SINC_HALF_TAPS as isize;
const NUM_PHASES: usize = 512;
const KAISER_BETA: f64 = 6.5;

/// Precomputed 512-phase x 24-tap polyphase Kaiser-windowed sinc table (`NUM_PHASES + 1` rows
/// for branchless linear interpolation across `[0.0, 1.0]`).
struct PolyphaseLut {
    rows: Vec<[f32; NUM_TAPS]>,
}

impl PolyphaseLut {
    fn build(cutoff: f64) -> Self {
        let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
        let half = SINC_HALF_TAPS as f64;
        let mut rows = Vec::with_capacity(NUM_PHASES + 1);

        for p in 0..=NUM_PHASES {
            let frac = p as f64 / NUM_PHASES as f64;
            let mut raw = [0.0f64; NUM_TAPS];
            let mut sum = 0.0f64;

            for (t, slot) in raw.iter_mut().enumerate() {
                let tap = FIRST_TAP_OFFSET + t as isize;
                let dist = frac - tap as f64;
                let norm_r = dist / half;
                if norm_r.abs() > 1.0 {
                    continue;
                }
                let win =
                    bessel_i0(KAISER_BETA * (1.0 - norm_r * norm_r).max(0.0).sqrt()) * inv_i0_beta;
                let k = sinc(dist * cutoff) * cutoff * win;
                *slot = k;
                sum += k;
            }

            let inv_sum = if sum.abs() > 1e-9 { 1.0 / sum } else { 0.0 };
            let mut row = [0.0f32; NUM_TAPS];
            for (dst, &k) in row.iter_mut().zip(&raw) {
                *dst = (k * inv_sum) as f32;
            }
            rows.push(row);
        }

        Self { rows }
    }
}

type CutoffLutCache = Mutex<Option<(u64, Arc<PolyphaseLut>)>>;

fn lut_for_cutoff(cutoff: f64) -> Arc<PolyphaseLut> {
    static UNITY_LUT: OnceLock<Arc<PolyphaseLut>> = OnceLock::new();
    static LAST_CUTOFF_LUT: OnceLock<CutoffLutCache> = OnceLock::new();

    if (cutoff - 1.0).abs() <= 1e-12 {
        return Arc::clone(UNITY_LUT.get_or_init(|| Arc::new(PolyphaseLut::build(1.0))));
    }

    let key = cutoff.to_bits();
    let cache = LAST_CUTOFF_LUT.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((cached_key, lut)) = guard.as_ref()
        && *cached_key == key
    {
        return Arc::clone(lut);
    }

    let built = Arc::new(PolyphaseLut::build(cutoff));
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((key, Arc::clone(&built)));
    }
    built
}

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
    let lut = lut_for_cutoff(cutoff);
    let rows = &lut.rows;
    let in_len_i = in_frames as isize;
    let min_interior = -FIRST_TAP_OFFSET;
    let max_interior = in_len_i - SINC_HALF_TAPS as isize;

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
                let frac = src_pos - center as f64;
                let phase_pos = frac * NUM_PHASES as f64;
                let p0 = (phase_pos.floor() as usize).min(NUM_PHASES - 1);
                let alpha = (phase_pos - p0 as f64) as f32;
                let row0 = &rows[p0];
                let row1 = &rows[p0 + 1];

                if center >= min_interior && center < max_interior {
                    let base = (center + FIRST_TAP_OFFSET) as usize;
                    let slice = &ch[base..base + NUM_TAPS];
                    let mut acc0 = 0.0f32;
                    let mut acc1 = 0.0f32;
                    for t in 0..NUM_TAPS {
                        let s = finite_or_zero(slice[t]);
                        acc0 += s * row0[t];
                        acc1 += s * row1[t];
                    }
                    *dst = acc0 + alpha * (acc1 - acc0);
                } else {
                    let mut acc = 0.0f64;
                    let mut w_sum = 0.0f64;
                    for t in 0..NUM_TAPS {
                        let idx = center + FIRST_TAP_OFFSET + t as isize;
                        if idx < 0 || idx >= in_len_i {
                            continue;
                        }
                        let w = (row0[t] + alpha * (row1[t] - row0[t])) as f64;
                        acc += finite_or_zero(ch[idx as usize]) as f64 * w;
                        w_sum += w;
                    }
                    *dst = if w_sum.abs() > 1e-9 {
                        (acc / w_sum) as f32
                    } else {
                        0.0
                    };
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_resample_kaiser_sinc(ch: &[f32], out_frames: usize, stride: f64) -> Vec<f32> {
        let in_frames = ch.len();
        let cutoff = if stride > 1.0 {
            (0.96 / stride).clamp(0.1, 1.0)
        } else {
            1.0
        };
        let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
        let half = SINC_HALF_TAPS as f64;
        let mut out = vec![0.0f32; out_frames];

        for (i, dst) in out.iter_mut().enumerate() {
            let src_pos = i as f64 * stride;
            let center = src_pos.floor() as isize;
            let mut acc = 0.0f64;
            let mut w_sum = 0.0f64;
            for tap in FIRST_TAP_OFFSET..=(SINC_HALF_TAPS as isize) {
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
        out
    }

    #[test]
    fn polyphase_lut_matches_exact_kaiser_sinc_above_85db_snr() -> Result<(), AppError> {
        let sr = 44_100.0;
        let in_len = 8192usize;
        let sig: Vec<f32> = (0..in_len)
            .map(|i| {
                let t = i as f64 / sr;
                (0.45 * (2.0 * PI * 440.0 * t).sin()
                    + 0.30 * (2.0 * PI * 2750.0 * t + 0.4).sin()
                    + 0.20 * (2.0 * PI * 7800.0 * t + 1.1).sin()) as f32
            })
            .collect();
        let cancel = AtomicBool::new(false);

        for stride in [0.7937_f64, 1.0, 1.1892, 1.4983] {
            let out_len = ((in_len as f64) / stride).round() as usize;
            let expected = reference_resample_kaiser_sinc(&sig, out_len, stride);
            let actual =
                resample_kaiser_sinc(std::slice::from_ref(&sig), out_len, stride, &cancel)?;
            assert_eq!(actual[0].len(), expected.len());

            let mut sig_p = 0.0f64;
            let mut err_p = 0.0f64;
            for (&e, &a) in expected.iter().zip(&actual[0]) {
                assert!(a.is_finite());
                let ef = e as f64;
                let df = a as f64 - ef;
                sig_p += ef * ef;
                err_p += df * df;
            }
            let snr_db = 10.0 * (sig_p / err_p.max(1e-24)).log10();
            assert!(
                snr_db > 85.0,
                "stride={stride}: expected SNR > 85 dB vs reference, got {snr_db:.2} dB"
            );
        }
        Ok(())
    }
}

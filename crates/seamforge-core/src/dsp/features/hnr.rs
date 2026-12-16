#[cfg(test)]
use rustfft::FftPlanner;

use super::stft::{RealFftWorker, SharedRealFftPlan};
use crate::dsp::math::parabolic_offset;

#[derive(Debug, Clone, Copy)]
pub(super) struct HnrPeak {
    pub r_max: f32,
    #[cfg(test)]
    pub c_hnr: f32,
    pub f0_hz: f32,
}

#[inline]
pub(super) fn find_hnr_peak(
    eff_sr: f64,
    eff_tau_min: usize,
    eff_tau_max: usize,
    eval_tau: impl Fn(usize) -> f64,
) -> HnrPeak {
    let mut best_tau = eff_tau_min;
    let mut best_r = f64::NEG_INFINITY;
    let mut tau = eff_tau_min;
    while tau <= eff_tau_max {
        let r = eval_tau(tau);
        if r > best_r {
            best_r = r;
            best_tau = tau;
        }
        tau += 2;
    }

    let lo = best_tau.saturating_sub(2).max(eff_tau_min);
    let hi = (best_tau + 2).min(eff_tau_max);
    let mut refined_tau = best_tau;
    for t in lo..=hi {
        let r = eval_tau(t);
        if r > best_r {
            best_r = r;
            refined_tau = t;
        }
    }

    let mut f0_tau = refined_tau;
    if best_r >= 0.44 {
        let thresh = 0.94 * best_r;
        for div in [3usize, 2] {
            let sub = (refined_tau as f64 / div as f64).round() as usize;
            if sub >= eff_tau_min {
                let s_lo = sub.saturating_sub(2).max(eff_tau_min);
                let s_hi = (sub + 2).min(eff_tau_max);
                let mut sub_best_t = s_lo;
                let mut sub_best_r = f64::NEG_INFINITY;
                for t in s_lo..=s_hi {
                    let r = eval_tau(t);
                    if r > sub_best_r {
                        sub_best_r = r;
                        sub_best_t = t;
                    }
                }
                if sub_best_r >= thresh {
                    f0_tau = sub_best_t;
                    break;
                }
            }
        }
    }

    let tau_f64 = if f0_tau > eff_tau_min && f0_tau < eff_tau_max {
        f0_tau as f64
            + parabolic_offset(
                eval_tau(f0_tau - 1),
                eval_tau(f0_tau),
                eval_tau(f0_tau + 1),
                1e-12,
            )
    } else {
        f0_tau as f64
    };

    let r_max = best_r.clamp(0.0, 1.0) as f32;
    #[cfg(test)]
    let c_hnr = ((r_max - 0.48) / 0.36).clamp(0.0, 1.0);
    let f0_hz = if r_max >= 0.44 && tau_f64 > 0.0 {
        (eff_sr / tau_f64) as f32
    } else {
        0.0
    };
    HnrPeak {
        r_max,
        #[cfg(test)]
        c_hnr,
        f0_hz,
    }
}

pub(super) struct AcfFftWorker {
    fft: RealFftWorker,
    n_fft: usize,
    padded: Vec<f32>,
    pwr: Vec<f32>,
    prefix_sq: Vec<f64>,
}

impl AcfFftWorker {
    #[cfg(test)]
    pub(super) fn new(planner: &mut FftPlanner<f32>, dec_win: usize, eff_tau_max: usize) -> Self {
        let n_fft = (dec_win + eff_tau_max + 2).next_power_of_two().max(64);
        let plan = SharedRealFftPlan::new(planner, n_fft);
        Self::from_plan(&plan, n_fft, dec_win)
    }

    pub(super) fn from_plan(plan: &SharedRealFftPlan, n_fft: usize, dec_win: usize) -> Self {
        Self {
            fft: RealFftWorker::from_plan(plan),
            n_fft,
            padded: vec![0.0f32; n_fft],
            pwr: vec![0.0f32; n_fft],
            prefix_sq: vec![0.0f64; dec_win + 1],
        }
    }

    pub(super) fn compute_hnr(
        &mut self,
        mono: &[f32],
        sr: f64,
        center: usize,
        win: usize,
        tau_min: usize,
        tau_max: usize,
    ) -> HnrPeak {
        let zero = HnrPeak {
            r_max: 0.0,
            #[cfg(test)]
            c_hnr: 0.0,
            f0_hz: 0.0,
        };
        let total = mono.len();
        if total < win || tau_max <= tau_min {
            return zero;
        }
        let half = win / 2;
        let start = center.saturating_sub(half).min(total - win);
        let slice = &mono[start..start + win];

        let step = (sr / 48_000.0).floor().max(1.0) as usize;
        let dec_win = win.div_ceil(step);
        let eff_sr = sr / step as f64;
        let eff_tau_min = (tau_min / step).max(2);
        let eff_tau_max = (tau_max / step).min(dec_win / 2);
        if dec_win < 16 || eff_tau_max <= eff_tau_min || dec_win + eff_tau_max >= self.n_fft {
            return zero;
        }

        let mut mean = 0.0f64;
        if step == 1 {
            for &s in &slice[..dec_win] {
                mean += s as f64;
            }
        } else {
            for i in 0..dec_win {
                mean += slice[i * step] as f64;
            }
        }
        mean /= dec_win as f64;

        self.prefix_sq[0] = 0.0;
        if step == 1 {
            for (i, &s) in slice[..dec_win].iter().enumerate() {
                let v = s as f64 - mean;
                self.prefix_sq[i + 1] = self.prefix_sq[i] + v * v;
            }
        } else {
            for i in 0..dec_win {
                let v = slice[i * step] as f64 - mean;
                self.prefix_sq[i + 1] = self.prefix_sq[i] + v * v;
            }
        }

        let total_sq = self.prefix_sq[dec_win];
        if total_sq <= 1e-10 {
            return zero;
        }

        // Normalize into O(1) amplitude for maximal f32 FFT dynamic range;
        // scale factor cancels out exactly in the normalized correlation r(tau).
        let inv_scale = (dec_win as f64 / total_sq).sqrt();
        if step == 1 {
            for (dst, &s) in self.padded[..dec_win].iter_mut().zip(&slice[..dec_win]) {
                *dst = ((s as f64 - mean) * inv_scale) as f32;
            }
        } else {
            for (i, dst) in self.padded[..dec_win].iter_mut().enumerate() {
                *dst = ((slice[i * step] as f64 - mean) * inv_scale) as f32;
            }
        }
        self.padded[dec_win..self.n_fft].fill(0.0);

        let n_half = self.n_fft / 2;
        {
            let spec = self.fft.forward(&self.padded);
            self.pwr[0] = spec[0].norm_sqr();
            self.pwr[n_half] = spec[n_half].norm_sqr();
            for (offset, &s) in spec[1..n_half].iter().enumerate() {
                let k = offset + 1;
                let p = s.norm_sqr();
                self.pwr[k] = p;
                self.pwr[self.n_fft - k] = p;
            }
        }

        let acf_spec = self.fft.forward(&self.pwr);
        let dot_scale = total_sq / (dec_win as f64 * self.n_fft as f64);

        let prefix_sq = &self.prefix_sq;
        find_hnr_peak(eff_sr, eff_tau_min, eff_tau_max, |tau| {
            let len = dec_win - tau;
            if len < 8 {
                return 0.0;
            }
            let dot = acf_spec[tau].re as f64 * dot_scale;
            let e0 = prefix_sq[len];
            let e1 = total_sq - prefix_sq[tau];
            let denom = (e0 * e1).sqrt();
            if denom > 1e-12 {
                (dot / denom).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        })
    }
}

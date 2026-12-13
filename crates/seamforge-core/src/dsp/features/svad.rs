use std::f64::consts::PI;

use rustfft::FftPlanner;

use super::{FrameIntermediate, RealFftWorker, StftGrid};
use crate::dsp::math::{parabolic_offset, quantile_in_place};

const ANC_HZ: [f64; 7] = [320.0, 470.0, 690.0, 1015.0, 1490.0, 2190.0, 3200.0];
const VOC_BANDS: [(f64, f64); 6] = [
    (280.0, 500.0),
    (500.0, 820.0),
    (820.0, 1280.0),
    (1280.0, 1950.0),
    (1950.0, 2750.0),
    (2750.0, 3500.0),
];

#[derive(Debug, Clone, Copy)]
pub(super) struct HnrPeak {
    pub r_max: f32,
    #[cfg(test)]
    pub c_hnr: f32,
    pub f0_hz: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FormantInvariants {
    pub e_freq: [f64; 7],
    pub h_idx: [f64; 8],
    pub b_voc: [f64; 6],
}

#[inline]
fn subtract_mean(vals: &mut [f64]) {
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    for v in vals {
        *v -= mean;
    }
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
    pub(super) fn new(planner: &mut FftPlanner<f32>, dec_win: usize, eff_tau_max: usize) -> Self {
        let n_fft = (dec_win + eff_tau_max + 2).next_power_of_two().max(64);
        let fft = RealFftWorker::new(planner, n_fft);
        Self {
            fft,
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
            for i in 0..dec_win {
                let v = slice[i] as f64 - mean;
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
            for i in 0..dec_win {
                self.padded[i] = ((slice[i] as f64 - mean) * inv_scale) as f32;
            }
        } else {
            for i in 0..dec_win {
                self.padded[i] = ((slice[i * step] as f64 - mean) * inv_scale) as f32;
            }
        }
        self.padded[dec_win..self.n_fft].fill(0.0);

        let n_half = self.n_fft / 2;
        {
            let spec = self.fft.forward(&self.padded);
            self.pwr[0] = spec[0].norm_sqr();
            self.pwr[n_half] = spec[n_half].norm_sqr();
            for k in 1..n_half {
                let p = spec[k].norm_sqr();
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

#[inline]
fn harmonic_peak_power(pwr: &[f64], norm: f64, df: f64, f_k: f64, f0_hz: f64) -> f64 {
    let half = pwr.len();
    let rad = ((0.04 * f_k / df).round() as usize).min((0.40 * f0_hz / df).floor() as usize);
    let k_est = (f_k / df).round() as usize;
    let lo = k_est.saturating_sub(rad).max(1);
    let hi = (k_est + rad).min(half - 1);
    let mut k_star = lo;
    let mut pk_best = f64::NEG_INFINITY;
    for bin in lo..=hi {
        if pwr[bin] > pk_best {
            pk_best = pwr[bin];
            k_star = bin;
        }
    }
    let s_lo = k_star.saturating_sub(1).max(1);
    let s_hi = (k_star + 1).min(half - 1);
    pwr[s_lo..=s_hi].iter().sum::<f64>() * norm
}

// Extracts 3 mean-centered log-amplitude envelopes: fixed-Hz formant anchors `e_freq`,
// harmonic-index ratios `h_idx` (k=1..=8), and vocal sub-bands `b_voc` (280..3500 Hz).
pub(super) fn extract_formant_invariants(
    grid: &StftGrid,
    pwr_main: &[f64],
    pwr_long: &[f64],
    pwr_side_main: Option<&[f64]>,
    f0_hz: f64,
) -> FormantInvariants {
    let df_main = grid.sr / grid.frame_size_main as f64;
    let df_long = grid.sr / grid.frame_size_long as f64;
    let voc_k_lo = ((280.0 / df_main).floor() as usize).max(1);
    let voc_k_hi = ((3500.0 / df_main).ceil() as usize + 1).min(grid.bin_freq_main.len());
    let mut b_sums = [0.0f64; 6];
    for k in voc_k_lo..voc_k_hi {
        let f = grid.bin_freq_main[k];
        if (280.0..=3500.0).contains(&f) {
            let p = (pwr_main[k] + pwr_side_main.map_or(0.0, |ps| ps[k])) * grid.norm_main;
            for (b, &(lo, hi)) in VOC_BANDS.iter().enumerate() {
                if f >= lo && (f < hi || (b == 5 && f <= hi)) {
                    b_sums[b] += p;
                    break;
                }
            }
        }
    }
    let b_max = b_sums.iter().copied().fold(0.0f64, f64::max);
    let mut b_voc = [0.0f64; 6];
    if b_max > 1e-18 {
        let b_floor = 10.0f64.powf(-3.5) * b_max;
        for b in 0..6 {
            b_voc[b] = 0.5 * b_sums[b].max(b_floor).ln();
        }
        subtract_mean(&mut b_voc);
    }

    let k_max = (3500.0 / f0_hz.max(40.0)).floor().clamp(1.0, 36.0) as usize;
    let mut p_harm = [0.0f64; 36];
    let mut log_fk = [0.0f64; 36];
    let mut p_max = 0.0f64;

    for idx_h in 0..k_max {
        let f_k = (idx_h + 1) as f64 * f0_hz;
        log_fk[idx_h] = f_k.ln();

        let (pwr, norm, df) = if f_k < 880.0 {
            (pwr_long, grid.norm_long, df_long)
        } else {
            (pwr_main, grid.norm_main, df_main)
        };
        let p_mono = harmonic_peak_power(pwr, norm, df, f_k, f0_hz);
        let p_side = match pwr_side_main {
            Some(pwr_s) if f_k >= 300.0 => {
                harmonic_peak_power(pwr_s, grid.norm_main, df_main, f_k, f0_hz)
            }
            _ => 0.0,
        };

        let pk = p_mono + p_side;
        p_harm[idx_h] = pk;
        if pk > p_max {
            p_max = pk;
        }
    }

    if p_max <= 1e-18 {
        return FormantInvariants {
            e_freq: [0.0; 7],
            h_idx: [0.0; 8],
            b_voc,
        };
    }

    let floor_p = 10.0f64.powf(-3.5) * p_max;
    let y_min = 0.5 * floor_p.ln();
    let mut y = [0.0f64; 36];
    for idx_h in 0..k_max {
        y[idx_h] = 0.5 * p_harm[idx_h].max(floor_p).ln();
    }

    let mut e_freq = [0.0f64; 7];
    for (a, &anc) in ANC_HZ.iter().enumerate() {
        let ax = anc.ln();
        e_freq[a] = if ax <= log_fk[0] {
            y[0]
        } else if ax >= log_fk[k_max - 1] {
            y[k_max - 1]
        } else {
            let mut interp = y[k_max - 1];
            for j in 0..(k_max - 1) {
                if ax >= log_fk[j] && ax <= log_fk[j + 1] {
                    let frac = (ax - log_fk[j]) / (log_fk[j + 1] - log_fk[j]).max(1e-12);
                    interp = y[j] + frac * (y[j + 1] - y[j]);
                    break;
                }
            }
            interp
        };
    }
    subtract_mean(&mut e_freq);

    let mut h_idx = [0.0f64; 8];
    for j in 0..8 {
        h_idx[j] = if j < k_max { y[j] } else { y_min };
    }
    subtract_mean(&mut h_idx);

    FormantInvariants {
        e_freq,
        h_idx,
        b_voc,
    }
}

fn rms_dispersion<const N: usize>(rows: &[[f64; N]], indices: &[usize]) -> f64 {
    let mut mean = [0.0f64; N];
    for &u in indices {
        for d in 0..N {
            mean[d] += rows[u][d];
        }
    }
    let inv_k = 1.0 / indices.len() as f64;
    for m in &mut mean {
        *m *= inv_k;
    }
    let mut ss = 0.0f64;
    for &u in indices {
        for d in 0..N {
            let diff = rows[u][d] - mean[d];
            ss += diff * diff;
        }
    }
    (ss / (indices.len() * N) as f64).sqrt()
}

fn estimate_vocal_floor_db(inter: &[FrameIntermediate]) -> f32 {
    let mut voc_dbs: Vec<f32> = inter
        .iter()
        .map(|f| f.b_voc_st_db)
        .filter(|&db| db > -80.0)
        .collect();
    match quantile_in_place(&mut voc_dbs, 0.95) {
        Some(p95) => (p95 - 28.0).max(-54.0),
        None => -54.0,
    }
}

struct TransientMasks {
    is_onset: Vec<bool>,
    is_voc_onset: Vec<bool>,
    is_pluck_decay: Vec<bool>,
}

fn detect_vocal_transients(inter: &[FrameIntermediate], frames_per_sec: f64) -> TransientMasks {
    let num_frames = inter.len();
    let onset_mark_rad = (0.045 * frames_per_sec).round().max(2.0) as usize;
    let mut is_onset = vec![false; num_frames];
    let mut is_voc_onset = vec![false; num_frames];
    for t in 1..num_frames {
        let prev_lo = t.saturating_sub(2);
        let prev_voc_min = inter[prev_lo..t]
            .iter()
            .map(|f| f.b_voc_st_db)
            .fold(f32::INFINITY, f32::min);
        if inter[t].b_voc_st_db - prev_voc_min > 3.5 {
            is_voc_onset[t.saturating_sub(2)..(t + 3).min(num_frames)].fill(true);
            is_onset[t.saturating_sub(onset_mark_rad)..(t + onset_mark_rad + 1).min(num_frames)]
                .fill(true);
        }
    }

    let fwd_rad = (0.12 * frames_per_sec).round().max(4.0) as usize;
    let half_rad = (fwd_rad / 2).max(1);
    let mut is_pluck_decay = vec![false; num_frames];
    for t in 0..num_frames {
        let t_mid = (t + half_rad).min(num_frames - 1);
        let t_fwd = (t + fwd_rad).min(num_frames - 1);
        let d_total = inter[t].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        let d_first = inter[t].b_voc_st_db - inter[t_mid].b_voc_st_db;
        let d_second = inter[t_mid].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        is_pluck_decay[t] = d_total > 2.2 && d_first > 0.7 && d_second > 0.7;
    }

    TransientMasks {
        is_onset,
        is_voc_onset,
        is_pluck_decay,
    }
}

struct SmoothedFormants {
    ok: Vec<bool>,
    e_freq: Vec<[f64; 7]>,
    h_idx: Vec<[f64; 8]>,
    b_voc: Vec<[f64; 6]>,
}

fn smooth_voiced_formants(
    inter: &[FrameIntermediate],
    masks: &TransientMasks,
    voc_floor_db: f32,
    frames_per_sec: f64,
) -> SmoothedFormants {
    let num_frames = inter.len();
    let vib_rad = (0.085 * frames_per_sec).round().max(2.0) as usize;
    let mut ok = vec![false; num_frames];
    let mut e_freq = vec![[0.0f64; 7]; num_frames];
    let mut h_idx = vec![[0.0f64; 8]; num_frames];
    let mut b_voc = vec![[0.0f64; 6]; num_frames];

    for t in 0..num_frames {
        if !inter[t].is_voiced || inter[t].b_voc_st_db <= voc_floor_db || masks.is_pluck_decay[t] {
            continue;
        }
        let lo = t.saturating_sub(vib_rad);
        let hi = (t + vib_rad + 1).min(num_frames);
        let mut e_acc = [0.0f64; 7];
        let mut h_acc = [0.0f64; 8];
        let mut b_acc = [0.0f64; 6];
        let mut w_sum = 0.0f64;
        let mut cnt = 0usize;
        for u in lo..hi {
            if inter[u].is_voiced
                && inter[u].b_voc_st_db > voc_floor_db
                && !masks.is_onset[u]
                && !masks.is_pluck_decay[u]
            {
                let dist = (u as f64 - t as f64).abs();
                let w = 0.5 + 0.5 * (PI * dist / (vib_rad + 1) as f64).cos();
                for d in 0..7 {
                    e_acc[d] += w * inter[u].formants.e_freq[d];
                }
                for d in 0..8 {
                    h_acc[d] += w * inter[u].formants.h_idx[d];
                }
                for d in 0..6 {
                    b_acc[d] += w * inter[u].formants.b_voc[d];
                }
                w_sum += w;
                cnt += 1;
            }
        }
        if cnt >= 3 && w_sum > 1e-12 {
            ok[t] = true;
            for d in 0..7 {
                e_freq[t][d] = e_acc[d] / w_sum;
            }
            for d in 0..8 {
                h_idx[t][d] = h_acc[d] / w_sum;
            }
            for d in 0..6 {
                b_voc[t][d] = b_acc[d] / w_sum;
            }
        }
    }

    SmoothedFormants {
        ok,
        e_freq,
        h_idx,
        b_voc,
    }
}

fn measure_f0_contour_modulation(
    inter: &[FrameIntermediate],
    is_voc_onset: &[bool],
    t: usize,
    expr_rad: usize,
) -> f64 {
    let f = &inter[t];
    if f.hnr_pitch < 0.44 || f.f0_hz <= 0.0 || is_voc_onset[t] {
        return 0.0;
    }
    let num_frames = inter.len();
    let win_lo = t.saturating_sub(expr_rad);
    let win_hi = (t + expr_rad).min(num_frames - 1);
    let c_t = 1200.0 * (f.f0_hz as f64 / 440.0).log2();
    let mut min_c = c_t;
    let mut max_c = c_t;
    let mut step_sum = 0.0f64;
    let mut step_cnt = 0usize;

    let mut walk_contour = |dir: isize, steps: usize| {
        let mut prev_c = c_t;
        let mut gap = 0usize;
        let mut u = t as isize;
        for _ in 0..steps {
            u += dir;
            let idx = u as usize;
            if is_voc_onset[idx] {
                break;
            }
            let fu = &inter[idx];
            if fu.hnr_pitch >= 0.44 && fu.f0_hz > 0.0 {
                let mut cu = 1200.0 * (fu.f0_hz as f64 / 440.0).log2();
                while cu - prev_c > 600.0 {
                    cu -= 1200.0;
                }
                while prev_c - cu > 600.0 {
                    cu += 1200.0;
                }
                let step = (cu - prev_c).abs();
                if step <= 95.0 {
                    min_c = min_c.min(cu);
                    max_c = max_c.max(cu);
                    step_sum += step / (gap + 1) as f64;
                    step_cnt += 1;
                    prev_c = cu;
                    gap = 0;
                } else {
                    break;
                }
            } else {
                gap += 1;
                if gap > 2 {
                    break;
                }
            }
        }
    };
    walk_contour(-1, t - win_lo);
    walk_contour(1, win_hi - t);

    if step_cnt >= 4 {
        let span = (max_c - min_c).max(0.0);
        let mean_vel = step_sum / step_cnt as f64;
        (0.60 * ((span - 8.0) / 22.0).clamp(0.0, 1.0)
            + 0.40 * ((mean_vel - 0.8) / 2.8).clamp(0.0, 1.0))
        .clamp(0.0, 1.0)
    } else {
        0.0
    }
}

// 3-invariant formant SVAD: d_form = min(disp(e_freq), disp(h_idx), disp(b_voc)) requires
// simultaneous spectral-envelope and harmonic-ratio motion, rejecting vibrato or static-timbre instruments.
pub(super) fn compute_svad(inter: &[FrameIntermediate], frames_per_sec: f64) -> Vec<f32> {
    let num_frames = inter.len();
    let voc_floor_db = estimate_vocal_floor_db(inter);
    let masks = detect_vocal_transients(inter, frames_per_sec);
    let smoothed = smooth_voiced_formants(inter, &masks, voc_floor_db, frames_per_sec);

    let art_rad = (1.40 * frames_per_sec).round().max(6.0) as usize;
    let min_cnt = ((0.18 * frames_per_sec).round() as usize).max(5);
    let expr_rad = (0.35 * frames_per_sec).round().max(5.0) as usize;
    let mut hnr_buf = Vec::<f32>::with_capacity(art_rad * 2 + 1);
    let mut idx_ok = Vec::<usize>::with_capacity(art_rad * 2 + 1);
    let mut svad_raw_all = vec![0.0f32; num_frames];

    for t in 0..num_frames {
        let f = &inter[t];
        if f.b_voc_st_db <= voc_floor_db {
            continue;
        }

        let c_f0_mod = measure_f0_contour_modulation(inter, &masks.is_voc_onset, t, expr_rad);
        let lo = t.saturating_sub(art_rad);
        let hi = (t + art_rad + 1).min(num_frames);
        hnr_buf.clear();
        idx_ok.clear();
        let mut active_cnt = 0usize;
        let mut sustained_cnt = 0usize;
        for u in lo..hi {
            if inter[u].b_voc_st_db > voc_floor_db {
                active_cnt += 1;
                if !masks.is_pluck_decay[u] {
                    sustained_cnt += 1;
                }
                hnr_buf.push(inter[u].hnr_pitch);
            }
            if smoothed.ok[u] {
                idx_ok.push(u);
            }
        }
        if active_cnt == 0 {
            continue;
        }
        let sustained_frac = sustained_cnt as f64 / active_cnt as f64;
        let c_sustained = ((sustained_frac - 0.35) / 0.25).clamp(0.0, 1.0);

        let med_hnr = quantile_in_place(&mut hnr_buf, 0.5).unwrap_or(0.0) as f64;
        let c_hnr_win = ((med_hnr - 0.68) / 0.14).clamp(0.0, 1.0);

        let c_form_mod = if idx_ok.len() >= min_cnt {
            let d_freq = rms_dispersion(&smoothed.e_freq, &idx_ok);
            let d_idx = rms_dispersion(&smoothed.h_idx, &idx_ok);
            let d_band = rms_dispersion(&smoothed.b_voc, &idx_ok);
            let d_form = d_freq.min(d_idx).min(d_band);
            ((d_form - 0.06) / 0.16).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let c_rich = 1.0 - ((f.top1_voc_conc - 0.960) / 0.035).clamp(0.0, 1.0);
        let c_expr = (c_form_mod * c_sustained * c_hnr_win * (0.85 + 0.15 * c_f0_mod))
            .clamp(0.0, 1.0) as f32;
        let raw_svad = f.c_ratio
            * c_rich
            * (0.28 * f.c_tonal + 0.34 * f.c_hnr + 0.32 * c_expr + 0.06 * f.c_center)
            * (0.20 + 0.80 * f.c_hnr)
            * (0.03 + 0.97 * c_expr);
        svad_raw_all[t] = raw_svad.clamp(0.0, 1.0);
    }

    let mut svad_all = vec![0.0f32; num_frames];
    for t in 0..num_frames {
        let lo = t.saturating_sub(2);
        let hi = (t + 3).min(num_frames);
        svad_all[t] = svad_raw_all[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
    }
    svad_all
}

pub(super) fn compute_vocal_masks(
    f: &FrameIntermediate,
    svad: f32,
    ctx_svad: f32,
    delta_mfcc_norm: f32,
) -> (f32, f32) {
    let zcr_score = ((f.hf_zcr - 0.16) / 0.25).clamp(0.0, 1.0);
    let hf_dom = ((f.high_to_voc_ratio - 0.35) / 0.50).clamp(0.0, 1.0);
    let dm_score = (delta_mfcc_norm / 1.2).clamp(0.0, 1.0);
    let raw_cons = (0.40 * zcr_score + 0.25 * hf_dom + 0.35 * dm_score).clamp(0.0, 1.0);
    let consonant_mask = (raw_cons * ((ctx_svad - 0.20) / 0.30).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let vocal_cut_mask = svad.max(0.85 * consonant_mask);
    (consonant_mask, vocal_cut_mask)
}

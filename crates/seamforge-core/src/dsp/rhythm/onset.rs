use super::types::{NormalizedOdfs, db_to_log_energy, integrate_window, mean_square, smoothstep};
use crate::dsp::features::{ExtractedFeatures, FrameFeatures};
use crate::dsp::math::quantile_in_place;
use crate::par::prelude::*;

pub(super) fn build_normalized_odfs(
    feat: &ExtractedFeatures,
    half_win: usize,
    atk_win: usize,
) -> NormalizedOdfs {
    let n = feat.frames.len();
    let mut odf_drum_raw = vec![0.0f64; n];
    let mut odf_hat_raw = vec![0.0f64; n];
    let mut prev_sub = 0.0f64;
    let mut prev_mid = 0.0f64;
    let mut prev_hi = 0.0f64;

    for (i, f) in feat.frames.iter().enumerate() {
        let e_sub = db_to_log_energy(f.bands4[0]);
        let e_mid = db_to_log_energy(f.bands4[1]);
        let e_hi = db_to_log_energy(f.bands4[3]);
        if i > 0 {
            let sub_rel = (f.bands4[0] - (f.rms_db - 24.0)) as f64;
            let hi_rel = (f.bands4[3] - (f.rms_db - 30.0)) as f64;
            let perc_support = if f.bands4[0] > -52.0 || f.bands4[3] > -52.0 {
                smoothstep(sub_rel / 8.0).max(smoothstep(hi_rel / 8.0))
            } else {
                0.0
            };
            let voc_supp = 1.0 - 0.72 * smoothstep((f.svad as f64 - 0.30) / 0.25);
            let sub_gate = smoothstep((f.bands4[0] - (f.rms_db - 26.0)) as f64 / 6.0);
            let snare_noise_gate = smoothstep((f.flatness as f64 - 0.012) / 0.04)
                .max(smoothstep((f.bands4[3] - (f.rms_db - 38.0)) as f64 / 6.0));
            let mid_gate = perc_support * voc_supp * snare_noise_gate;
            odf_drum_raw[i] = 0.55 * sub_gate * (e_sub - prev_sub).max(0.0)
                + 0.45 * mid_gate * (e_mid - prev_mid).max(0.0);
            odf_hat_raw[i] = (e_hi - prev_hi).max(0.0);
        }
        prev_sub = e_sub;
        prev_mid = e_mid;
        prev_hi = e_hi;
    }

    let mel_int = integrate_window(&feat.odf_mel_raw, atk_win);
    let low_int = integrate_window(&feat.odf_low_raw, atk_win);
    let drum_int = integrate_window(&odf_drum_raw, atk_win);
    let hat_int = integrate_window(&odf_hat_raw, atk_win);
    let complex_int = integrate_window(&feat.odf_complex_raw, atk_win);
    let ig_int = integrate_window(&feat.odf_infogain_raw, atk_win);

    let raw_slices: [(&[f64], f64, f64); 6] = [
        (&mel_int, 0.065, 0.85),
        (&complex_int, 0.14, 1.00),
        (&low_int, 0.025, 0.85),
        (&ig_int, 0.020, 0.85),
        (&drum_int, 0.030, 0.85),
        (&hat_int, 0.030, 0.85),
    ];
    let norm_odfs: Vec<Vec<f64>> = raw_slices
        .par_iter()
        .map(|&(raw, floor, mean_coeff)| {
            adaptive_onset_envelope_with_floor(raw, half_win, floor, mean_coeff)
        })
        .collect();

    let [mel, complex, low, infogain, drum, hat]: [Vec<f64>; 6] = norm_odfs
        .try_into()
        .unwrap_or_else(|_| std::array::from_fn(|_| Vec::new()));

    let low_ms = mean_square(&low);
    let drum_ms = mean_square(&drum);
    let perc_factor = smoothstep((low_ms.max(drum_ms) - 0.008) / 0.015);
    let mut onset_flux = vec![0.0f64; n];
    for i in 0..n {
        let v_gate = perc_factor * smoothstep((feat.frames[i].svad as f64 - 0.30) / 0.25);
        let non_low_scale = 1.0 - 0.72 * v_gate;
        let bass_blend = 0.65 * low[i] + 0.35 * drum[i];
        onset_flux[i] = (non_low_scale * (0.35 * mel[i] + 0.20 * complex[i] + 0.20 * infogain[i])
            + 0.25 * low[i]
            + 0.54 * v_gate * bass_blend)
            .clamp(0.0, 1.5);
    }

    NormalizedOdfs {
        mel,
        complex,
        low,
        infogain,
        drum,
        hat,
        mel_int,
        low_int,
        onset_flux,
        low_ms,
        drum_ms,
    }
}

pub(super) fn compute_onset_crispness(odf_mel_raw: &[f64]) -> f64 {
    if odf_mel_raw.len() < 16 {
        return 0.0;
    }
    let mut vals: Vec<f64> = odf_mel_raw
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if vals.len() < 16 {
        return 0.0;
    }
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let p98 = quantile_in_place(&mut vals, 0.98).unwrap_or(0.0);
    p98 / (mean + 1e-6)
}

pub(super) fn compute_meter_low_envelope(
    frames: &[FrameFeatures],
    odf_low: &[f64],
    atk_win: usize,
) -> Vec<f64> {
    let n = frames.len();
    let mut sub_flux_raw = vec![0.0f64; n];
    let mut prev_s = db_to_log_energy(frames[0].bands4[0]);
    for i in 1..n {
        let s1 = db_to_log_energy(frames[i].bands4[0]);
        sub_flux_raw[i] = (s1 - prev_s).max(0.0);
        prev_s = s1;
    }
    let sub_int = integrate_window(&sub_flux_raw, atk_win);
    let mut meter_low = vec![0.0f64; n];
    for i in 0..n {
        meter_low[i] = 0.60 * odf_low[i] + 0.40 * sub_int[i];
    }
    meter_low
}

pub(super) fn adaptive_onset_envelope_with_floor(
    raw: &[f64],
    half_win: usize,
    noise_floor: f64,
    mean_coeff: f64,
) -> Vec<f64> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    let mut prefix = vec![0.0f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + raw[i];
    }

    let mut out = vec![0.0f64; n];
    for i in 0..n {
        let lo = i.saturating_sub(half_win);
        let hi = (i + half_win + 1).min(n);
        let local_mean = (prefix[hi] - prefix[lo]) / (hi - lo).max(1) as f64;
        out[i] = (raw[i] - mean_coeff * local_mean).max(0.0);
    }

    let mut active: Vec<f64> = out.iter().copied().filter(|&v| v > 1e-9).collect();
    let Some(raw_p99) = quantile_in_place(&mut active, 0.99) else {
        return out;
    };
    let p99 = raw_p99.max(noise_floor.max(1e-9));
    for v in &mut out {
        *v = (*v / p99).clamp(0.0, 1.5);
    }
    out
}

pub(super) fn compute_unbiased_acf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    let n = signal.len();
    let mut acf = vec![0.0f64; max_lag + 1];
    if n < 4 || max_lag == 0 {
        return acf;
    }
    let mean = signal.iter().sum::<f64>() / n as f64;
    let centered: Vec<f64> = signal.iter().map(|&v| v - mean).collect();
    let var = centered.iter().map(|&v| v * v).sum::<f64>() / n as f64;
    if var <= 1e-12 {
        return acf;
    }
    for lag in 1..=max_lag {
        let len = n - lag;
        if len < 8 {
            break;
        }
        let left = &centered[..len];
        let right = &centered[lag..lag + len];
        let (mut s0, mut s1, mut s2, mut s3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let (l_chunks, l_rem) = left.as_chunks::<4>();
        let (r_chunks, r_rem) = right.as_chunks::<4>();
        for (a, b) in l_chunks.iter().zip(r_chunks.iter()) {
            s0 += a[0] * b[0];
            s1 += a[1] * b[1];
            s2 += a[2] * b[2];
            s3 += a[3] * b[3];
        }
        let mut sum = (s0 + s1) + (s2 + s3);
        for (&a, &b) in l_rem.iter().zip(r_rem.iter()) {
            sum += a * b;
        }
        acf[lag] = (sum / len as f64) / var;
    }
    acf
}

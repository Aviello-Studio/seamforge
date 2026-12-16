use super::onset::compute_unbiased_acf;
use super::types::{OdfBank, TempoEstimate, max_in_range, mean_square, slice_median, smoothstep};
use crate::dsp::features::FrameFeatures;
use crate::dsp::math::{parabolic_offset, quantile_in_place};
use crate::par::prelude::*;

pub(super) fn beat_physical_impulse_score(
    mel_int: &[f64],
    low_int: &[f64],
    frames: &[FrameFeatures],
    beat_frames: &[usize],
    fps: f64,
) -> (f64, f64) {
    let n = mel_int.len().min(low_int.len()).min(frames.len());
    if n == 0 || beat_frames.is_empty() {
        return (0.0, 0.0);
    }
    let med_rad = ((0.120 * fps).round() as usize).clamp(4, 36);
    let phys_rad = ((0.035 * fps).round() as usize).clamp(2, 12);
    let mut mel_ex = vec![0.0f64; n];
    let mut low_ex = vec![0.0f64; n];
    let mut buf = Vec::with_capacity(med_rad * 2 + 1);
    for i in 0..n {
        let lo = i.saturating_sub(med_rad);
        let hi = (i + med_rad + 1).min(n);
        let m_bg = slice_median(&mel_int[lo..hi], &mut buf);
        let l_bg = slice_median(&low_int[lo..hi], &mut buf);
        mel_ex[i] = (mel_int[i] - m_bg).max(0.0);
        low_ex[i] = (low_int[i] - l_bg).max(0.0);
    }
    let mut comb = vec![0.0f64; n];
    for i in 0..n {
        comb[i] = mel_ex[i] + 0.8 * low_ex[i];
    }
    let mut comb_scratch = comb.clone();
    let bg_med = quantile_in_place(&mut comb_scratch, 0.5).unwrap_or(0.0);
    let comb_p95 = quantile_in_place(&mut comb_scratch, 0.95).unwrap_or(0.0);
    let global_crest = comb_p95 / (bg_med + 0.015);

    let mut beat_sum = 0.0f64;
    let mut sub_beat_cnt = 0usize;
    let mut beat_peaks = Vec::with_capacity(beat_frames.len());
    for &bf in beat_frames {
        let lo = bf.saturating_sub(phys_rad).min(n.saturating_sub(1));
        let hi = (bf + phys_rad + 1).min(n);
        let m_peak = max_in_range(&mel_ex, lo, hi);
        let l_peak = max_in_range(&low_ex, lo, hi);
        let c_peak = max_in_range(&comb, lo, hi);
        let has_real_sub = frames[lo..hi]
            .iter()
            .any(|f| f.sub_bass_db > f.rms_db - 26.0);
        if has_real_sub {
            sub_beat_cnt += 1;
        }
        let s_mel = smoothstep((m_peak - 0.030) / 0.070);
        let s_low = smoothstep((l_peak - 0.020) / 0.055) * if has_real_sub { 1.0 } else { 0.45 };
        beat_sum += s_mel.max(s_low);
        beat_peaks.push(c_peak);
    }
    let phys_score = beat_sum / beat_frames.len() as f64;
    let beat_med = quantile_in_place(&mut beat_peaks, 0.5).unwrap_or(0.0);
    let beat_snr = beat_med / (bg_med + 0.015);
    let low_crest = if sub_beat_cnt * 2 >= beat_frames.len() {
        let low_med = quantile_in_place(&mut low_ex, 0.5).unwrap_or(0.0);
        let low_p95 = quantile_in_place(&mut low_ex, 0.95).unwrap_or(0.0);
        low_p95 / (low_med + 0.015)
    } else {
        0.0
    };
    let crest_score = global_crest.max(beat_snr).max(low_crest);
    (phys_score, crest_score)
}

pub(super) fn tempo_prior(bpm: f64) -> f64 {
    let z = (bpm / 120.0).ln() / 0.62;
    let gauss = (-0.5 * z * z).exp();
    let low_taper = 0.04 + 0.96 * smoothstep((bpm - 40.0) / 24.0);
    gauss * low_taper
}

pub(super) fn best_acf_around(
    acf: &[f64],
    target_lag: usize,
    min_lag: usize,
    max_lag: usize,
    rad: usize,
) -> (usize, f64) {
    let lo = target_lag.saturating_sub(rad).max(min_lag);
    let hi = (target_lag + rad).min(max_lag);
    let mut best_l = lo;
    let mut best_v = f64::NEG_INFINITY;
    for (offset, &val) in acf[lo..=hi].iter().enumerate() {
        if val > best_v {
            best_v = val;
            best_l = lo + offset;
        }
    }
    (best_l, best_v)
}

struct PulseStats {
    drum_cov: f64,
    parity_min: f64,
    hat_only_frac: f64,
    mid_drum_cov: f64,
}

fn compute_pulse_stats(
    odfs: &OdfBank<'_>,
    period_f64: f64,
    bpm: f64,
    has_real_sub_track: bool,
    rad: usize,
) -> PulseStats {
    let n = odfs
        .mix
        .len()
        .min(odfs.drum.len())
        .min(odfs.low.len())
        .min(odfs.hat.len());
    if n < 8 || period_f64 < 2.0 {
        return PulseStats {
            drum_cov: 0.0,
            parity_min: 0.0,
            hat_only_frac: 0.0,
            mid_drum_cov: 0.0,
        };
    }
    let lag = period_f64.round() as usize;
    let mut best_phase = 0.0f64;
    let mut best_sum = f64::NEG_INFINITY;
    for p in 0..lag {
        let mut s = 0.0f64;
        let mut pos = p as f64;
        while (pos.round() as usize) < n {
            let idx = pos.round() as usize;
            s += odfs.mix[idx] + 1.2 * odfs.drum[idx];
            pos += period_f64;
        }
        if s > best_sum {
            best_sum = s;
            best_phase = p as f64;
        }
    }
    let (mut total, mut drum_sum, mut even_sum, mut even_cnt) = (0usize, 0.0f64, 0.0f64, 0usize);
    let (mut odd_sum, mut odd_cnt, mut hat_only_sum, mut active_sum) =
        (0.0f64, 0usize, 0.0f64, 0.0f64);
    let (mut mid_sum, mut mid_cnt, mut k) = (0.0f64, 0usize, 0usize);
    let low_mid_w = if has_real_sub_track {
        0.90 * smoothstep((235.0 - 2.0 * bpm) / 25.0)
    } else {
        0.0
    };
    loop {
        let pos = best_phase + k as f64 * period_f64;
        let idx = pos.round() as usize;
        if idx >= n {
            break;
        }
        let lo = idx.saturating_sub(rad);
        let hi = (idx + rad + 1).min(n);
        let d_pk = max_in_range(odfs.drum, lo, hi);
        let m_pk = max_in_range(odfs.mix, lo, hi);
        let h_pk = max_in_range(odfs.hat, lo, hi);
        let p_drum = smoothstep((d_pk - 0.05) / 0.15);
        let p_act = smoothstep((m_pk.max(d_pk) - 0.12) / 0.18);
        let hat_floor = if d_pk < 0.08 && bpm > 130.0 {
            0.65
        } else {
            0.35
        };
        let p_hat = p_act
            * (1.0 - smoothstep((d_pk - 0.04) / 0.14))
            * (hat_floor + (1.0 - hat_floor) * smoothstep((h_pk - 0.08) / 0.18));
        drum_sum += p_drum;
        active_sum += p_act;
        hat_only_sum += p_hat;
        if k % 2 == 0 {
            even_sum += p_drum;
            even_cnt += 1;
        } else {
            odd_sum += p_drum;
            odd_cnt += 1;
        }
        total += 1;
        let mid_idx = (pos + 0.5 * period_f64).round() as usize;
        if mid_idx < n {
            let mlo = mid_idx.saturating_sub(rad);
            let mhi = (mid_idx + rad + 1).min(n);
            let d_mid = max_in_range(odfs.drum, mlo, mhi);
            let l_mid = max_in_range(odfs.low, mlo, mhi);
            let md_pk = d_mid.max(low_mid_w * l_mid);
            mid_sum += smoothstep((md_pk - 0.08) / 0.18);
            mid_cnt += 1;
        }
        k += 1;
    }
    PulseStats {
        drum_cov: drum_sum / total.max(1) as f64,
        parity_min: (even_sum / even_cnt.max(1) as f64).min(odd_sum / odd_cnt.max(1) as f64),
        hat_only_frac: if active_sum > 1e-6 {
            hat_only_sum / active_sum
        } else {
            0.0
        },
        mid_drum_cov: if mid_cnt > 0 {
            mid_sum / mid_cnt as f64
        } else {
            0.0
        },
    }
}

fn parabolic_lag(acf: &[f64], lag: usize) -> f64 {
    if lag > 1 && lag + 1 < acf.len() {
        return lag as f64 + parabolic_offset(acf[lag - 1], acf[lag], acf[lag + 1], 1e-12);
    }
    lag as f64
}

struct LagBounds {
    min_lag: usize,
    max_lag: usize,
    max_acf_lag: usize,
    frames_per_sec: f64,
}

fn find_anchor_lags(a_mix: &[f64], bounds: &LagBounds) -> Option<(usize, usize)> {
    let acf_pos = |idx: usize| -> f64 { a_mix.get(idx).copied().unwrap_or(0.0).max(0.0) };
    let (mut anchor_lag, mut raw_anchor_lag) = (bounds.min_lag, bounds.min_lag);
    let (mut best_init, mut best_raw_init) = (f64::NEG_INFINITY, f64::NEG_INFINITY);

    for lag in bounds.min_lag..=bounds.max_lag {
        let val_lo = (lag / 4).max(2);
        let val_hi = (lag * 3 / 4)
            .max(val_lo + 1)
            .min(lag.saturating_sub(1).max(val_lo));
        let valley = a_mix[val_lo..=val_hi]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        if (a_mix[lag] - valley).max(0.0) < 0.05 {
            continue;
        }
        let prior = tempo_prior(60.0 * bounds.frames_per_sec / lag as f64);
        let raw_s = acf_pos(lag)
            + 0.30 * acf_pos(lag * 2)
            + 0.20 * acf_pos(lag / 2)
            + 0.12 * acf_pos(lag * 3);
        let score = raw_s * prior;
        if score > best_init {
            best_init = score;
            anchor_lag = lag;
        }
        if raw_s > best_raw_init {
            best_raw_init = raw_s;
            raw_anchor_lag = lag;
        }
    }

    (best_init > 1e-9).then_some((anchor_lag, raw_anchor_lag))
}

fn collect_octave_lag_candidates(
    a_mix: &[f64],
    anchor_lag: usize,
    raw_anchor_lag: usize,
    snap_rad: usize,
    bounds: &LagBounds,
) -> Vec<usize> {
    let ratios = [0.25f64, 1.0 / 3.0, 0.5, 1.0, 2.0, 3.0, 4.0];
    let dedup_rad = (snap_rad as isize / 2).min(2);
    let mut cands: Vec<usize> = Vec::new();
    let mut push_candidates = |seed: usize, scale_ratios: &[f64]| {
        for &r in scale_ratios {
            let raw = (seed as f64 * r).round() as usize;
            if raw >= bounds.min_lag && raw <= bounds.max_lag {
                let (snapped, _) =
                    best_acf_around(a_mix, raw, bounds.min_lag, bounds.max_lag, snap_rad);
                if !cands
                    .iter()
                    .any(|&c| (c as isize - snapped as isize).abs() <= dedup_rad)
                {
                    cands.push(snapped);
                }
            }
        }
    };
    push_candidates(anchor_lag, &ratios);
    push_candidates(raw_anchor_lag, &ratios);

    let fast_max_lag = (bounds.frames_per_sec * 60.0 / 110.0).ceil() as usize;
    let (mut fast_best, mut fast_val) = (bounds.min_lag, 0.0f64);
    for (l, &val) in a_mix
        .iter()
        .enumerate()
        .take(fast_max_lag.min(bounds.max_lag) + 1)
        .skip(bounds.min_lag)
    {
        if val > fast_val {
            fast_val = val;
            fast_best = l;
        }
    }
    if fast_val > 0.60 {
        push_candidates(fast_best, &[0.5, 1.0, 2.0]);
    }
    if cands.is_empty() {
        cands.push(anchor_lag);
    }
    cands
}

pub(super) fn estimate_tempo_octave_aware(
    odfs: &OdfBank<'_>,
    has_real_sub_track: bool,
    frames_per_sec: f64,
    beat_rad: usize,
) -> TempoEstimate {
    let n = odfs.mix.len();
    let default_bpm = 120.0;
    let default_est = TempoEstimate {
        bpm: default_bpm,
        period_frames: 60.0 * frames_per_sec / default_bpm,
        regularity: 0.0,
        conf_peak: 0.0,
        low_acf: Vec::new(),
    };
    if n < 16 {
        return default_est;
    }

    let min_lag = (frames_per_sec * 60.0 / 220.0).floor().max(2.0) as usize;
    let tau_40 = (frames_per_sec * 60.0 / 40.0).ceil();
    let max_acf_lag = ((tau_40 * 2.05).ceil() as usize).min(n.saturating_sub(8));
    let max_lag = ((tau_40.min((n * 3 / 4).max(min_lag + 1) as f64)) as usize).min(max_acf_lag);
    if max_lag <= min_lag + 2 || max_acf_lag <= min_lag {
        return default_est;
    }
    let bounds = LagBounds {
        min_lag,
        max_lag,
        max_acf_lag,
        frames_per_sec,
    };

    let acf_inputs = [odfs.mix, odfs.mel, odfs.low, odfs.drum];
    let acfs: Vec<Vec<f64>> = acf_inputs
        .par_iter()
        .map(|sig| compute_unbiased_acf(sig, max_acf_lag))
        .collect();
    let [a_mix, a_mel, a_low, a_drum]: [Vec<f64>; 4] = acfs
        .try_into()
        .unwrap_or_else(|_| std::array::from_fn(|_| Vec::new()));
    let drum_rms = mean_square(odfs.drum).sqrt();
    let drum_weight = smoothstep((drum_rms - 0.04) / 0.08);

    let Some((anchor_lag, raw_anchor_lag)) = find_anchor_lags(&a_mix, &bounds) else {
        return default_est;
    };

    let snap_rad = ((0.025 * frames_per_sec).round() as usize).clamp(2, 6);
    let cands =
        collect_octave_lag_candidates(&a_mix, anchor_lag, raw_anchor_lag, snap_rad, &bounds);

    let acf_pos = |idx: usize| -> f64 { a_mix.get(idx).copied().unwrap_or(0.0).max(0.0) };
    let (mut best_lag, mut best_u) = (anchor_lag, f64::NEG_INFINITY);
    for &lag in &cands {
        let p = parabolic_lag(&a_mix, lag);
        let bpm = 60.0 * frames_per_sec / p;
        let prior = tempo_prior(bpm);
        let a_mix_comb = acf_pos(lag) + 0.12 * acf_pos(lag * 2) + 0.12 * acf_pos(lag / 2);
        let s_acf = (1.0 - 0.15 * drum_weight) * a_mix_comb
            + 0.08 * drum_weight * a_drum[lag].max(0.0)
            + 0.07 * drum_weight * a_low[lag].max(0.0);
        let stats = compute_pulse_stats(odfs, p, bpm, has_real_sub_track, beat_rad);
        let groove = 0.35 * smoothstep((stats.drum_cov - 0.45) / 0.35)
            + 0.40 * smoothstep((stats.parity_min - 0.20) / 0.45);
        let hat_pen = 0.52
            * smoothstep((stats.hat_only_frac - 0.50) / 0.14)
            * smoothstep((0.58 - stats.drum_cov) / 0.24);
        let missed_pen = 0.95 * smoothstep((stats.mid_drum_cov - 0.25) / 0.18);
        let tri_sub = if lag / 3 >= min_lag {
            let (_, a13) = best_acf_around(&a_mix, lag / 3, min_lag, max_lag, snap_rad);
            let (_, a23) = best_acf_around(&a_mix, (lag * 2) / 3, min_lag, max_lag, snap_rad);
            a13.min(a23).max(0.0)
        } else {
            0.0
        };
        let tri_pen =
            1.10 * smoothstep((tri_sub - 0.25) / 0.18) * (1.0 - smoothstep((bpm - 50.0) / 22.0));
        let q_pulse =
            (0.82 + drum_weight * (groove - hat_pen - missed_pen) - tri_pen).clamp(0.20, 1.28);
        let u = s_acf * prior * q_pulse;
        if u > best_u {
            best_u = u;
            best_lag = lag;
        }
    }

    let period_frames = parabolic_lag(&a_mix, best_lag).max(2.0);
    let bpm = (60.0 * frames_per_sec / period_frames).clamp(40.0, 220.0);
    let (regularity, conf_peak) =
        compute_acf_peak_confidence(&a_mix, &a_mel, best_lag, period_frames, &bounds);

    TempoEstimate {
        bpm,
        period_frames,
        regularity,
        conf_peak,
        low_acf: a_low,
    }
}

fn compute_acf_peak_confidence(
    a_mix: &[f64],
    a_mel: &[f64],
    best_lag: usize,
    period_frames: f64,
    bounds: &LagBounds,
) -> (f64, f64) {
    let direct_peak_acf = a_mix[best_lag].max(0.85 * a_mel[best_lag]).clamp(0.0, 1.0);
    let sub_rad = ((0.025 * bounds.frames_per_sec).round() as isize).clamp(2, 6);
    let val_lo = (best_lag / 4).max(2);
    let val_hi = (best_lag * 3 / 4)
        .max(val_lo + 1)
        .min(best_lag.saturating_sub(1).max(val_lo));
    let sub_anchors = [best_lag / 2, best_lag / 3, (best_lag * 2) / 3, best_lag / 4];
    let mut valley = f64::INFINITY;
    for (offset, &val) in a_mix[val_lo..=val_hi].iter().enumerate() {
        let l = val_lo + offset;
        let near_sub = sub_anchors
            .iter()
            .any(|&a| a >= 2 && (l as isize - a as isize).abs() <= sub_rad);
        if !near_sub && val < valley {
            valley = val;
        }
    }
    if !valley.is_finite() {
        valley = a_mix[val_lo..=val_hi]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
    }

    let h_rad = sub_rad as usize;
    let h_bar_max = [2usize, 3, 4]
        .into_iter()
        .filter_map(|m| {
            let target = (period_frames * m as f64).round() as usize;
            if target <= bounds.max_acf_lag {
                let lo = target.saturating_sub(h_rad).max(bounds.min_lag);
                let hi = (target + h_rad).min(bounds.max_acf_lag);
                let mut best_v = 0.0f64;
                for l in lo..=hi {
                    let v = a_mix[l].max(0.85 * a_mel[l]);
                    if v > best_v {
                        best_v = v;
                    }
                }
                Some(best_v.clamp(0.0, 1.0))
            } else {
                None
            }
        })
        .fold(0.0f64, f64::max);
    let direct_prom = ((direct_peak_acf - valley) / (direct_peak_acf + 0.15)).clamp(0.0, 1.0);
    let peak_acf = if direct_peak_acf >= 0.22 && direct_prom >= 0.45 {
        direct_peak_acf.max(0.80 * h_bar_max).clamp(0.0, 1.0)
    } else {
        direct_peak_acf
    };
    let prom_ratio = ((peak_acf - valley) / (peak_acf + 0.15)).clamp(0.0, 1.0);

    let mut pos_vals: Vec<f64> = a_mix[bounds.min_lag..=bounds.max_lag]
        .iter()
        .copied()
        .map(|v| v.max(0.0))
        .collect();
    let med_pos = quantile_in_place(&mut pos_vals, 0.5).unwrap_or(0.0);
    let raw_conf_peak = ((peak_acf - med_pos) / (1.0 - med_pos + 1e-6)).clamp(0.0, 1.0);
    let conf_peak = (raw_conf_peak * prom_ratio).clamp(0.0, 1.0);

    (peak_acf, conf_peak)
}

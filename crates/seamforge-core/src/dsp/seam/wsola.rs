use super::correlation::{FixedWindowStats, ac_rms_f32, pearson_and_rms, pearson_with_fixed_b};
use super::fade_policy::LagLock;
use super::filters::extract_sub_band_channels;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::model::AudioData;

pub(super) use super::wsola_pocket::shift_quiet_pocket_stage5b;

pub(super) struct SubBandCache {
    pub(super) s_lo: usize,
    pub(super) s_hi: usize,
    pub(super) s_sub: Vec<Vec<f32>>,
    pub(super) e_lo: usize,
    pub(super) e_hi: usize,
    pub(super) e_sub: Vec<Vec<f32>>,
}

pub(super) fn lock_lag_stage5a(
    data: &AudioData,
    feat: &ExtractedFeatures,
    raw: &RawCandidate,
    base_s: isize,
    base_e: isize,
) -> (LagLock, SubBandCache) {
    let sr = data.sample_rate as f64;
    let total_frames = data.frame_count();
    let raw_period_samples = (base_e - base_s).max(32);
    let max_period_lag = (raw_period_samples / 8).max(16);
    let lag_radius = (((0.030 * sr).round() as isize)
        .max((feat.hop_size as f64 * 1.5).round() as isize)
        .max(16))
    .min(max_period_lag);
    let lag_half_win = ((0.032 * sr).round() as isize).max(24);
    let lag_coarse_step = ((0.00025 * sr).round() as isize).clamp(4, 16);

    // Widen Stage 5a's sub-bass extraction window for non-percussive tracks (55 ms search + 20 ms
    // half-window = 75 ms) so Stage 5b hits `sub_cache` without re-filtering sub-bass twice.
    let sub_cache_margin = if raw.is_percussive {
        lag_half_win.max(((0.036 * sr).round() as isize).max(24))
    } else {
        lag_half_win.max(((0.076 * sr).round() as isize).max(24))
    };

    let s_pad_lo = (base_s - sub_cache_margin).max(0) as usize;
    let s_pad_hi = (base_s + sub_cache_margin).min(total_frames as isize) as usize;
    let e_pad_lo = (base_e - lag_radius - sub_cache_margin).max(0) as usize;
    let e_pad_hi = (base_e + lag_radius + sub_cache_margin).min(total_frames as isize) as usize;

    let s_sub_ch = extract_sub_band_channels(&data.channels, sr, s_pad_lo, s_pad_hi);
    let e_sub_ch = extract_sub_band_channels(&data.channels, sr, e_pad_lo, e_pad_hi);

    let rms_lo = (base_s - lag_half_win).max(0) as usize;
    let rms_hi = (base_s + lag_half_win).min(total_frames as isize) as usize;
    let rms_sub_lo = rms_lo.saturating_sub(s_pad_lo);
    let rms_sub_hi = rms_hi.saturating_sub(s_pad_lo).min(s_pad_hi - s_pad_lo);

    let n_ch_f = data.channels.len().max(1) as f64;
    let (mut sub_rms_acc, mut full_rms_acc) = (0.0f64, 0.0f64);
    for (ci, ch) in data.channels.iter().enumerate() {
        sub_rms_acc += ac_rms_f32(&s_sub_ch[ci][rms_sub_lo..rms_sub_hi]);
        full_rms_acc += ac_rms_f32(&ch[rms_lo..rms_hi]);
    }
    let avg_sub_rms = sub_rms_acc / n_ch_f;
    let sub_ratio = sub_rms_acc / (full_rms_acc + 1e-6);
    let w_low_ncc = if avg_sub_rms >= 1e-4 {
        ((sub_ratio - 0.06) / 0.22).clamp(0.0, 0.68)
    } else {
        0.0
    };

    let canon_s_ok = base_s >= lag_half_win && (base_s + lag_half_win) <= total_frames as isize;
    let canon_s_lo = (base_s - lag_half_win).max(0) as usize;
    let canon_win_len = (2 * lag_half_win) as usize;
    let s_full_fixed: Vec<FixedWindowStats> = if canon_s_ok {
        data.channels
            .iter()
            .map(|ch| FixedWindowStats::from_slice(&ch[canon_s_lo..canon_s_lo + canon_win_len]))
            .collect()
    } else {
        Vec::new()
    };
    let s_sub_fixed: Vec<FixedWindowStats> =
        if canon_s_ok && canon_s_lo >= s_pad_lo && canon_s_lo + canon_win_len <= s_pad_hi {
            let off = canon_s_lo - s_pad_lo;
            s_sub_ch
                .iter()
                .map(|ch| FixedWindowStats::from_slice(&ch[off..off + canon_win_len]))
                .collect()
        } else {
            Vec::new()
        };

    let eval_lag = |lag: isize| -> f64 {
        if raw.is_percussive
            && raw.start_beat.is_some()
            && sub_ratio >= 0.08
            && raw.mid_vocal_cut < 0.05
            && (lag.abs() as f64) > 0.024 * sr
        {
            return f64::NEG_INFINITY;
        }
        let s = base_s;
        let e = base_e + lag;
        if s < 1 || e >= total_frames as isize - 1 || e <= s + 32 {
            return f64::NEG_INFINITY;
        }
        let back = lag_half_win.min(s).min(e);
        let fwd = lag_half_win
            .min(total_frames as isize - s)
            .min(total_frames as isize - e);
        let win_len = (back + fwd) as usize;
        if win_len < 16 {
            return f64::NEG_INFINITY;
        }
        let s_lo = (s - back) as usize;
        let e_lo = (e - back) as usize;

        let mut corr_sum = 0.0f64;
        let mut corr_min = 1.0f64;
        let mut low_sum = 0.0f64;
        let mut low_min = 1.0f64;

        let can_sub = s_lo >= s_pad_lo
            && s_lo + win_len <= s_pad_hi
            && e_lo >= e_pad_lo
            && e_lo + win_len <= e_pad_hi;
        let check_sub = can_sub && avg_sub_rms >= 1e-4 && (w_low_ncc > 0.01 || sub_ratio >= 0.08);

        let use_fixed_full = canon_s_ok && s_lo == canon_s_lo && win_len == canon_win_len;
        let use_fixed_sub = check_sub && use_fixed_full && !s_sub_fixed.is_empty();

        for (ci, ch) in data.channels.iter().enumerate() {
            let corr = if use_fixed_full {
                pearson_with_fixed_b(
                    &ch[e_lo..e_lo + win_len],
                    &ch[s_lo..s_lo + win_len],
                    &s_full_fixed[ci],
                )
                .corr
            } else {
                pearson_and_rms(&ch[e_lo..e_lo + win_len], &ch[s_lo..s_lo + win_len]).corr
            };
            corr_sum += corr;
            if corr < corr_min {
                corr_min = corr;
            }
            if check_sub {
                let so = s_lo - s_pad_lo;
                let eo = e_lo - e_pad_lo;
                let lc = if use_fixed_sub {
                    pearson_with_fixed_b(
                        &e_sub_ch[ci][eo..eo + win_len],
                        &s_sub_ch[ci][so..so + win_len],
                        &s_sub_fixed[ci],
                    )
                    .corr
                } else {
                    pearson_and_rms(
                        &e_sub_ch[ci][eo..eo + win_len],
                        &s_sub_ch[ci][so..so + win_len],
                    )
                    .corr
                };
                low_sum += lc;
                if lc < low_min {
                    low_min = lc;
                }
            }
        }
        let full_stereo = 0.55 * corr_min + 0.45 * (corr_sum / n_ch_f);
        let low_stereo_opt = check_sub.then(|| 0.55 * low_min + 0.45 * (low_sum / n_ch_f));
        let combined_corr = match low_stereo_opt {
            Some(low_stereo) => w_low_ncc * low_stereo + (1.0 - w_low_ncc) * full_stereo,
            None => full_stereo,
        };
        let low_penalty = match low_stereo_opt {
            Some(ls) if sub_ratio >= 0.08 && ls < 0.70 => (0.70 - ls) * 0.45,
            _ => 0.0,
        };
        let lag_pen_scale = if raw.is_percussive { 0.025 } else { 0.010 };
        let lag_pen = (lag as f64 / lag_radius.max(1) as f64).powi(2) * lag_pen_scale;
        combined_corr - lag_pen - low_penalty
    };

    let min_peak_sep = ((0.003 * sr).round() as isize).max(lag_coarse_step * 2);
    let mut coarse_samples: Vec<(isize, f64)> = Vec::new();
    let mut l = -lag_radius;
    while l <= lag_radius {
        let sc = eval_lag(l);
        if sc.is_finite() {
            coarse_samples.push((l, sc));
        }
        l += lag_coarse_step;
    }
    coarse_samples.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut coarse_peaks: Vec<isize> = Vec::with_capacity(5);
    for (l_cand, _) in &coarse_samples {
        if coarse_peaks
            .iter()
            .all(|&p| (l_cand - p).abs() >= min_peak_sep)
        {
            coarse_peaks.push(*l_cand);
            if coarse_peaks.len() >= 5 {
                break;
            }
        }
    }
    if coarse_peaks.is_empty() {
        coarse_peaks.push(0);
    }

    let mut best_lag = coarse_peaks[0];
    let mut best_lag_score = eval_lag(best_lag);
    for &peak in &coarse_peaks {
        for fl in
            (peak - lag_coarse_step).max(-lag_radius)..=(peak + lag_coarse_step).min(lag_radius)
        {
            let sc = eval_lag(fl);
            if sc > best_lag_score {
                best_lag_score = sc;
                best_lag = fl;
            }
        }
    }

    (
        LagLock {
            locked_end: base_e + best_lag,
            avg_sub_rms,
            sub_ratio,
            w_low_ncc,
        },
        SubBandCache {
            s_lo: s_pad_lo,
            s_hi: s_pad_hi,
            s_sub: s_sub_ch,
            e_lo: e_pad_lo,
            e_hi: e_pad_hi,
            e_sub: e_sub_ch,
        },
    )
}

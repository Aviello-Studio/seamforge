use std::f64::consts::TAU;

use rustfft::FftPlanner;

use super::filters::{
    SUB_BASS_HIGH_HZ, SUB_BASS_LOW_HZ, extract_sub_band_channels, extract_sub_band_with_preroll,
    filtfilt_2stage, sanitize_f32, seam_analytic_wrap_coh, seam_bp_20_120,
};
use super::render::{
    CrossfadeSpan, FadeWeights, blend_channel_crossfade_with, compute_overlap_continuity,
    pearson_and_rms,
};
use crate::dsp::biquad::Biquad;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::types::CrossfadeCurve;
use crate::model::AudioData;

pub(super) struct SeamContext<'a> {
    pub data: &'a AudioData,
    pub feat: &'a ExtractedFeatures,
    pub raw: &'a RawCandidate,
    pub sr: f64,
    pub total_frames: usize,
    pub n_ch_f: f64,
    pub avg_sub_rms: f64,
    pub w_low_ncc: f64,
}

impl SeamContext<'_> {
    pub(super) fn use_sub_guard(&self) -> bool {
        self.w_low_ncc > 0.01 && self.avg_sub_rms >= 1e-4
    }
}

// Coherence bands for the piecewise adaptive fade: high coherence gets a short fade, medium
// coherence a longer one, and low coherence the longest fade within each material class.
const FADE_CORR_HIGH: f64 = 0.85;
const FADE_CORR_MED: f64 = 0.55;
const FADE_CORR_HIGH_SPAN: f64 = 1.0 - FADE_CORR_HIGH;
const FADE_CORR_MED_SPAN: f64 = FADE_CORR_HIGH - FADE_CORR_MED;
const FADE_CORR_LOW_SPAN: f64 = FADE_CORR_MED + 1.0;

// Ambient material uses wider bands because continuous passages tolerate long fades.
const FADE_CORR_AMB_HIGH: f64 = 0.82;
const FADE_CORR_AMB_MED: f64 = 0.45;
const FADE_CORR_AMB_HIGH_SPAN: f64 = 1.0 - FADE_CORR_AMB_HIGH;
const FADE_CORR_AMB_MED_SPAN: f64 = FADE_CORR_AMB_HIGH - FADE_CORR_AMB_MED;
const FADE_CORR_AMB_LOW_SPAN: f64 = FADE_CORR_AMB_MED + 1.0;

#[derive(Clone, Copy)]
pub(super) struct AdaptiveFadeConfig {
    pub is_percussive: bool,
    pub is_long_ambient: bool,
    pub cap_ms: f64,
    pub min_sub_xfade_ms: f64,
}

impl AdaptiveFadeConfig {
    pub(super) fn fade_samples(&self, corr_in: f64, period_samples: usize, sr: f64) -> usize {
        let period_sec = period_samples as f64 / sr;
        let raw_xf_ms = if self.is_percussive {
            if corr_in >= FADE_CORR_HIGH {
                10.0 + (1.0 - corr_in) / FADE_CORR_HIGH_SPAN * 10.0
            } else if corr_in >= FADE_CORR_MED {
                20.0 + (FADE_CORR_HIGH - corr_in) / FADE_CORR_MED_SPAN * 22.0
            } else {
                42.0 + (FADE_CORR_MED - corr_in.clamp(-1.0, FADE_CORR_MED)) / FADE_CORR_LOW_SPAN
                    * 36.0
            }
        } else if self.is_long_ambient {
            if corr_in >= FADE_CORR_AMB_HIGH {
                150.0 + (1.0 - corr_in) / FADE_CORR_AMB_HIGH_SPAN * 120.0
            } else if corr_in >= FADE_CORR_AMB_MED {
                260.0 + (FADE_CORR_AMB_HIGH - corr_in) / FADE_CORR_AMB_MED_SPAN * 260.0
            } else {
                480.0
                    + (FADE_CORR_AMB_MED - corr_in.clamp(-1.0, FADE_CORR_AMB_MED))
                        / FADE_CORR_AMB_LOW_SPAN
                        * 400.0
            }
        } else if corr_in >= FADE_CORR_HIGH {
            18.0 + (1.0 - corr_in) / FADE_CORR_HIGH_SPAN * 22.0
        } else if corr_in >= FADE_CORR_MED {
            40.0 + (FADE_CORR_HIGH - corr_in) / FADE_CORR_MED_SPAN * 50.0
        } else {
            90.0 + (FADE_CORR_MED - corr_in.clamp(-1.0, FADE_CORR_MED)) / FADE_CORR_LOW_SPAN * 80.0
        };
        let period_cap_factor = if self.is_long_ambient { 220.0 } else { 140.0 };
        let max_xf_ms = (period_sec * period_cap_factor).clamp(10.0, self.cap_ms);
        let min_xf_ms = if self.is_long_ambient {
            100.0f64.min(max_xf_ms)
        } else {
            self.min_sub_xfade_ms.min(max_xf_ms)
        };
        let xf_ms = raw_xf_ms.clamp(min_xf_ms, max_xf_ms).round();
        ((xf_ms / 1000.0) * sr).round() as usize
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FadePlacement {
    pub start_idx: usize,
    pub end_idx: usize,
    pub fade_samples: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LagLock {
    pub locked_end: isize,
    pub avg_sub_rms: f64,
    pub sub_ratio: f64,
    pub w_low_ncc: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PocketShift {
    pub start_idx: usize,
    pub end_idx: usize,
    pub best_corr: f64,
    pub local_ref_rms: f64,
    pub eval_win: isize,
}

pub(super) fn select_crossfade_curve(is_percussive: bool, corr: f64) -> CrossfadeCurve {
    if !is_percussive && corr < FADE_CORR_HIGH {
        CrossfadeCurve::EqualPower
    } else if corr >= FADE_CORR_MED {
        CrossfadeCurve::ConstantGain
    } else {
        CrossfadeCurve::EqualPower
    }
}

pub(super) fn place_fade_window(
    s_refined: usize,
    e_refined: usize,
    mut fade_samples: usize,
    total_frames: usize,
) -> FadePlacement {
    let (start_idx, end_idx, fade_samples) = if s_refined >= fade_samples {
        (s_refined - fade_samples, e_refined, fade_samples)
    } else if e_refined + fade_samples <= total_frames {
        (s_refined, e_refined + fade_samples, fade_samples)
    } else {
        let period = e_refined.saturating_sub(s_refined);
        let available = s_refined.max(total_frames.saturating_sub(e_refined));
        fade_samples = fade_samples.min(available.max((period / 6).max(1)));
        if s_refined >= fade_samples {
            (s_refined - fade_samples, e_refined, fade_samples)
        } else {
            (
                s_refined,
                (e_refined + fade_samples).min(total_frames),
                fade_samples,
            )
        }
    };
    FadePlacement {
        start_idx,
        end_idx,
        fade_samples,
    }
}

fn rms_f64(slice: &[f64]) -> f64 {
    if slice.is_empty() {
        return 0.0;
    }
    (slice.iter().map(|&x| x * x).sum::<f64>() / slice.len() as f64).sqrt()
}

fn max_vocal_mask_near(feat: &ExtractedFeatures, sample_idx: usize, sr: f64) -> f64 {
    if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
        return 0.0;
    }
    let t = sample_idx as f64 / sr;
    let fi = ((t * feat.frames_per_sec).round() as isize).clamp(0, feat.frames.len() as isize - 1)
        as usize;
    let win_f = (0.030 * feat.frames_per_sec).ceil() as usize;
    let lo = fi.saturating_sub(win_f);
    let hi = (fi + win_f + 1).min(feat.frames.len());
    feat.frames[lo..hi]
        .iter()
        .map(|f| f.vocal_cut_mask as f64)
        .fold(0.0f64, f64::max)
}

fn sub_wrap_coherence_at(channels: &[Vec<f32>], sr: f64, wrap_idx: usize) -> (f64, f64) {
    let total_frames = channels.first().map_or(0, Vec::len);
    let half_ctx = ((0.040 * sr).round() as usize).max(32);
    let m_fit = ((0.008 * sr).round() as usize).max(8);
    let m_eval = ((0.004 * sr).round() as usize).max(6);
    if wrap_idx < half_ctx || wrap_idx + half_ctx > total_frames {
        return (1.0, 0.0);
    }
    let lo = wrap_idx - half_ctx;
    let len = 2 * half_ctx;
    let c = half_ctx;
    let cos_lo = (TAU * 140.0 / sr).cos();
    let cos_hi = (TAU * 18.0 / sr).cos();
    let mut min_rho = 1.0f64;
    let mut min_rms = f64::MAX;
    for ch in channels {
        let sub = extract_sub_band_with_preroll(ch, sr, lo, len, SUB_BASS_LOW_HZ, SUB_BASS_HIGH_HZ);
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        let mut sq_local = 0.0f64;
        for k in (c - m_fit)..c {
            let x = sub[k] as f64;
            num += x * (sub[k + 1] as f64 + sub[k - 1] as f64);
            den += 2.0 * x * x;
            sq_local += x * x;
        }
        min_rms = min_rms.min((sq_local / m_fit as f64).sqrt());
        let cos_w = if den > 1e-12 {
            (num / den).clamp(cos_lo, cos_hi)
        } else {
            (TAU * 60.0 / sr).cos()
        };
        let mut x_prev2 = sub[c - 2] as f64;
        let mut x_prev1 = sub[c - 1] as f64;
        let mut dot = 0.0f64;
        let mut na = 0.0f64;
        let mut np = 0.0f64;
        for k in 0..m_eval {
            let pred = 2.0 * cos_w * x_prev1 - x_prev2;
            let act = sub[c + k] as f64;
            dot += act * pred;
            na += act * act;
            np += pred * pred;
            x_prev2 = x_prev1;
            x_prev1 = pred;
        }
        let d_norm = (na * np).sqrt();
        let rho = if d_norm > 1e-12 {
            (dot / d_norm).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_rho = min_rho.min(rho);
    }
    (min_rho, if min_rms == f64::MAX { 0.0 } else { min_rms })
}

fn hf_band_jump_db(channels: &[Vec<f32>], sr: f64, ns: usize, ne: usize) -> Option<f64> {
    let total_frames = channels.first().map_or(0, Vec::len);
    let w25 = ((0.025 * sr).round() as usize).max(16);
    let hf_pre = ((0.030 * sr).round() as usize).max(32);
    if ns + w25 > total_frames || ne < w25 + hf_pre || ns < hf_pre {
        return None;
    }
    let band_vec = |lo_idx: usize, hi_idx: usize, ch: &[f32]| -> [f64; 3] {
        let mut b0_hp = Biquad::highpass(450.0, sr);
        let mut b0_lp = Biquad::lowpass(1000.0, sr);
        let mut b1_hp = Biquad::highpass(1000.0, sr);
        let mut b1_lp = Biquad::lowpass(2500.0, sr);
        let mut b2_hp = Biquad::highpass(2500.0, sr);
        let (mut s0, mut s1, mut s2) = (0.0f64, 0.0f64, 0.0f64);
        let active_start = hi_idx - w25;
        for (i, &v) in ch[lo_idx..hi_idx].iter().enumerate() {
            let x = sanitize_f32(v) as f64;
            let y0 = b0_lp.process(b0_hp.process(x));
            let y1 = b1_lp.process(b1_hp.process(x));
            let y2 = b2_hp.process(x);
            if lo_idx + i >= active_start {
                s0 += y0 * y0;
                s1 += y1 * y1;
                s2 += y2 * y2;
            }
        }
        let inv = 1.0 / w25 as f64;
        [(s0 * inv).sqrt(), (s1 * inv).sqrt(), (s2 * inv).sqrt()]
    };

    let (mut pre_b, mut post_b) = ([0.0f64; 3], [0.0f64; 3]);
    for ch in channels {
        let pe = band_vec(ne - w25 - hf_pre, ne, ch);
        let ps = band_vec(ns - hf_pre, ns + w25, ch);
        for k in 0..3 {
            pre_b[k] += pe[k];
            post_b[k] += ps[k];
        }
    }
    let norm_e = (pre_b[0] * pre_b[0] + pre_b[1] * pre_b[1] + pre_b[2] * pre_b[2])
        .sqrt()
        .max(1e-9);
    let norm_s = (post_b[0] * post_b[0] + post_b[1] * post_b[1] + post_b[2] * post_b[2])
        .sqrt()
        .max(1e-9);
    let mut max_db = 0.0f64;
    for k in 0..3 {
        let db = (20.0 * ((post_b[k] / norm_s + 1e-4) / (pre_b[k] / norm_e + 1e-4)).log10()).abs();
        if db > max_db {
            max_db = db;
        }
    }
    Some(max_db)
}

pub(super) fn lock_lag_stage5a(
    data: &AudioData,
    feat: &ExtractedFeatures,
    raw: &RawCandidate,
    base_s: isize,
    base_e: isize,
) -> LagLock {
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

    let s_pad_lo = (base_s - lag_half_win).max(0) as usize;
    let s_pad_hi = (base_s + lag_half_win).min(total_frames as isize) as usize;
    let e_pad_lo = (base_e - lag_radius - lag_half_win).max(0) as usize;
    let e_pad_hi = (base_e + lag_radius + lag_half_win).min(total_frames as isize) as usize;

    let s_sub_ch = extract_sub_band_channels(&data.channels, sr, s_pad_lo, s_pad_hi);
    let e_sub_ch = extract_sub_band_channels(&data.channels, sr, e_pad_lo, e_pad_hi);

    let n_ch_f = data.channels.len().max(1) as f64;
    let (mut sub_rms_acc, mut full_rms_acc) = (0.0f64, 0.0f64);
    for (ci, ch) in data.channels.iter().enumerate() {
        sub_rms_acc += pearson_and_rms(&s_sub_ch[ci], &s_sub_ch[ci]).rms_a;
        full_rms_acc += pearson_and_rms(&ch[s_pad_lo..s_pad_hi], &ch[s_pad_lo..s_pad_hi]).rms_a;
    }
    let avg_sub_rms = sub_rms_acc / n_ch_f;
    let sub_ratio = sub_rms_acc / (full_rms_acc + 1e-6);
    let w_low_ncc = if avg_sub_rms >= 1e-4 {
        ((sub_ratio - 0.06) / 0.22).clamp(0.0, 0.68)
    } else {
        0.0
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

        for (ci, ch) in data.channels.iter().enumerate() {
            let corr = pearson_and_rms(&ch[e_lo..e_lo + win_len], &ch[s_lo..s_lo + win_len]).corr;
            corr_sum += corr;
            if corr < corr_min {
                corr_min = corr;
            }
            if check_sub {
                let so = s_lo - s_pad_lo;
                let eo = e_lo - e_pad_lo;
                let lc = pearson_and_rms(
                    &e_sub_ch[ci][eo..eo + win_len],
                    &s_sub_ch[ci][so..so + win_len],
                )
                .corr;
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

    LagLock {
        locked_end: base_e + best_lag,
        avg_sub_rms,
        sub_ratio,
        w_low_ncc,
    }
}

pub(super) fn shift_quiet_pocket_stage5b(
    ctx: &SeamContext<'_>,
    base_s: isize,
    locked_e: isize,
) -> PocketShift {
    let sr = ctx.sr;
    let total_frames = ctx.total_frames;
    let (pre_radius, post_radius) = if ctx.raw.is_percussive {
        (
            ((0.014 * sr).round() as isize).max(1),
            ((0.004 * sr).round() as isize).max(1),
        )
    } else {
        (
            ((0.055 * sr).round() as isize).max(1),
            ((0.055 * sr).round() as isize).max(1),
        )
    };
    let coarse_step = ((0.001 * sr).round() as isize).max(1);
    let eval_win = ((0.022 * sr).round() as isize).max(8);
    let onset_adj_samples = ((0.012 * sr).round() as isize).max(1);
    let post_lookahead = ((0.025 * sr).round() as usize).max(8);
    let ref_lo = (base_s - pre_radius - eval_win).max(0) as usize;
    let ref_hi =
        (base_s + post_radius + post_lookahead as isize).min(total_frames as isize) as usize;
    let local_ref_rms = if ref_hi > ref_lo {
        let mut r_acc = 0.0f64;
        for ch in &ctx.data.channels {
            r_acc += pearson_and_rms(&ch[ref_lo..ref_hi], &ch[ref_lo..ref_hi]).rms_a;
        }
        (r_acc / ctx.n_ch_f).max(1e-5)
    } else {
        1e-5
    };
    let sub_half_5b = ((0.020 * sr).round() as isize).max(12);
    let sb_s_lo = (base_s - pre_radius - sub_half_5b).max(0) as usize;
    let sb_s_hi = (base_s + post_radius + sub_half_5b).min(total_frames as isize) as usize;
    let sb_e_lo = (locked_e - pre_radius - sub_half_5b).max(0) as usize;
    let sb_e_hi = (locked_e + post_radius + sub_half_5b).min(total_frames as isize) as usize;
    let use_5b_sub = ctx.use_sub_guard();
    let sb_s_sub = if use_5b_sub {
        extract_sub_band_channels(&ctx.data.channels, sr, sb_s_lo, sb_s_hi)
    } else {
        Vec::new()
    };
    let sb_e_sub = if use_5b_sub {
        extract_sub_band_channels(&ctx.data.channels, sr, sb_e_lo, sb_e_hi)
    } else {
        Vec::new()
    };
    let max_shift_rad = pre_radius.max(post_radius).max(1) as f64;

    let eval_shift = |delta: isize| -> (f64, f64) {
        let s = base_s + delta;
        let e = locked_e + delta;
        if s < 2 || e >= total_frames as isize - 1 || e <= s + 16 {
            return (f64::NEG_INFINITY, 0.0);
        }

        let win_len = (eval_win.min(s).min(e)) as usize;
        if win_len < 8 {
            return (f64::NEG_INFINITY, 0.0);
        }

        let s_lo = (s as usize) - win_len;
        let e_lo = (e as usize) - win_len;
        let su = s as usize;
        let eu = e as usize;

        let mut corr_sum = 0.0f64;
        let mut corr_min = 1.0f64;
        let mut amp_err_sum = 0.0f64;
        let mut slope_err_sum = 0.0f64;
        let mut pocket_rms_sum = 0.0f64;
        let mut post_rms_sum = 0.0f64;

        let post_hi = (su + post_lookahead).min(total_frames);
        for ch in &ctx.data.channels {
            let stats = pearson_and_rms(&ch[e_lo..eu], &ch[s_lo..su]);
            corr_sum += stats.corr;
            if stats.corr < corr_min {
                corr_min = stats.corr;
            }
            let scale = (stats.rms_a + stats.rms_b).max(1e-4);
            let amp_diff = (ch[eu] - ch[su]).abs() as f64 / scale;
            let slope_e = (ch[eu] - ch[eu - 1]) as f64;
            let slope_s = (ch[su] - ch[su - 1]) as f64;
            let slope_diff = (slope_e - slope_s).abs() / scale;

            amp_err_sum += amp_diff;
            slope_err_sum += slope_diff;
            pocket_rms_sum += 0.5 * (stats.rms_a + stats.rms_b);
            if post_hi > su {
                post_rms_sum += pearson_and_rms(&ch[su..post_hi], &ch[su..post_hi]).rms_a;
            }
        }

        let avg_corr = corr_sum / ctx.n_ch_f;
        let stereo_corr = (0.55 * corr_min + 0.45 * avg_corr).clamp(-1.0, 1.0);

        let s_back = sub_half_5b.min(s).min(e);
        let s_fwd = sub_half_5b
            .min(total_frames as isize - s)
            .min(total_frames as isize - e);
        let sub_len = (s_back + s_fwd) as usize;
        let s_sub_lo = (s - s_back) as usize;
        let e_sub_lo = (e - s_back) as usize;
        let sub_stereo_opt = if use_5b_sub
            && sub_len >= 16
            && s_sub_lo >= sb_s_lo
            && s_sub_lo + sub_len <= sb_s_hi
            && e_sub_lo >= sb_e_lo
            && e_sub_lo + sub_len <= sb_e_hi
        {
            let mut lsum = 0.0f64;
            let mut lmin = 1.0f64;
            let so = s_sub_lo - sb_s_lo;
            let eo = e_sub_lo - sb_e_lo;
            for ci in 0..ctx.data.channels.len() {
                let lc = pearson_and_rms(
                    &sb_e_sub[ci][eo..eo + sub_len],
                    &sb_s_sub[ci][so..so + sub_len],
                )
                .corr;
                lsum += lc;
                if lc < lmin {
                    lmin = lc;
                }
            }
            Some((0.55 * lmin + 0.45 * (lsum / ctx.n_ch_f)).clamp(-1.0, 1.0))
        } else {
            None
        };

        let eff_corr = match sub_stereo_opt {
            Some(sub_stereo) => ctx.w_low_ncc * sub_stereo + (1.0 - ctx.w_low_ncc) * stereo_corr,
            None => stereo_corr,
        };
        let phase_unit = (eff_corr + 1.0) * 0.5;
        let amp_cont = (-(amp_err_sum / ctx.n_ch_f) * 0.8).exp();
        let slope_cont = (-(slope_err_sum / ctx.n_ch_f) * 0.5).exp();
        let avg_pocket_rms = pocket_rms_sum / ctx.n_ch_f;
        let avg_post_rms = post_rms_sum / ctx.n_ch_f;
        let quiet_pocket = if ctx.raw.is_percussive {
            1.0 / (1.0 + 3.5 * (avg_pocket_rms / local_ref_rms))
        } else {
            (1.0 - (avg_pocket_rms - avg_post_rms).abs() / (avg_pocket_rms + avg_post_rms + 1e-5))
                .clamp(0.0, 1.0)
        };
        let sub_ok = sub_stereo_opt.is_none_or(|ss| ss >= 0.70);
        let pre_bias = if ctx.raw.is_percussive
            && delta <= 0
            && delta >= -onset_adj_samples
            && avg_post_rms > 1.15 * avg_pocket_rms
            && sub_ok
        {
            0.015
        } else {
            0.0
        };
        let shift_pen = (delta as f64 / max_shift_rad).powi(2) * 0.008;

        let fade_full_term = if !ctx.raw.is_percussive {
            let fade_chk =
                ((0.180 * sr).round() as usize).min(((locked_e - base_s).max(16) as usize) / 4);
            let s_pos = base_s + delta;
            let e_pos = locked_e + delta;
            if fade_chk >= 32
                && s_pos >= 0
                && e_pos >= fade_chk as isize
                && (s_pos as usize) + fade_chk <= total_frames
                && (e_pos as usize) <= total_frames
            {
                let mut fc_sum = 0.0f64;
                for ch in &ctx.data.channels {
                    fc_sum += pearson_and_rms(
                        &ch[(e_pos as usize) - fade_chk..(e_pos as usize)],
                        &ch[(s_pos as usize)..(s_pos as usize) + fade_chk],
                    )
                    .corr;
                }
                let fc = fc_sum / ctx.n_ch_f;
                0.28 * (0.5 * (fc + 1.0))
            } else {
                0.0
            }
        } else {
            0.0
        };

        let objective = 0.56 * phase_unit
            + 0.16 * amp_cont
            + 0.12 * slope_cont
            + 0.14 * quiet_pocket
            + fade_full_term
            + pre_bias
            - shift_pen;
        (objective, stereo_corr)
    };

    let mut best_delta = 0isize;
    let mut best_obj = f64::NEG_INFINITY;
    let mut best_corr = 0.0f64;

    let mut d = -pre_radius;
    while d <= post_radius {
        let (obj, corr) = eval_shift(d);
        if obj > best_obj {
            best_obj = obj;
            best_corr = corr;
            best_delta = d;
        }
        d += coarse_step;
    }

    let fine_radius = (coarse_step + coarse_step / 2).max(4);
    let fine_lo = (best_delta - fine_radius).max(-pre_radius);
    let fine_hi = (best_delta + fine_radius).min(post_radius);
    for fd in fine_lo..=fine_hi {
        let (obj, corr) = eval_shift(fd);
        if obj > best_obj {
            best_obj = obj;
            best_corr = corr;
            best_delta = fd;
        }
    }

    let start_idx =
        (base_s + best_delta).clamp(0, total_frames.saturating_sub(2) as isize) as usize;
    let end_idx =
        (locked_e + best_delta).clamp(start_idx as isize + 2, total_frames as isize) as usize;
    PocketShift {
        start_idx,
        end_idx,
        best_corr,
        local_ref_rms,
        eval_win,
    }
}

pub(super) fn refine_vocal_sub_wrap(ctx: &SeamContext<'_>, pocket: &mut PocketShift) {
    let sub_ratio_5b = ctx.avg_sub_rms / (pocket.local_ref_rms + 1e-6);
    if !ctx.use_sub_guard()
        || !ctx.raw.is_percussive
        || sub_ratio_5b < 0.14
        || ctx.raw.mid_vocal_cut >= 0.05
        || max_vocal_mask_near(ctx.feat, pocket.start_idx, ctx.sr) > 0.005
        || max_vocal_mask_near(ctx.feat, pocket.end_idx, ctx.sr) > 0.005
    {
        return;
    }

    let est_fade = ((0.022 * ctx.sr).round() as usize).max(16);
    let orig_sub_corr = if pocket.start_idx > est_fade && pocket.end_idx > est_fade {
        compute_true_sub_bass_corr(
            &ctx.data.channels,
            ctx.sr,
            pocket.end_idx - est_fade,
            pocket.start_idx - est_fade,
            est_fade,
            pocket.best_corr,
        ) as f64
    } else {
        pocket.best_corr
    };
    if orig_sub_corr >= 0.96 {
        return;
    }

    let (cur_rho, _) = sub_wrap_coherence_at(&ctx.data.channels, ctx.sr, pocket.start_idx);
    if cur_rho >= 0.72 {
        return;
    }

    let hw = ((0.030 * ctx.sr).round() as usize).max(16);
    let hf_rms = |slice: &[f32]| -> f64 {
        if slice.len() < 2 {
            return 0.0;
        }
        let mut sum = 0.0f64;
        for i in 1..slice.len() {
            let d = (slice[i] - slice[i - 1]) as f64;
            sum += d * d;
        }
        (sum / (slice.len() - 1) as f64).sqrt()
    };
    let seam_stats = |ns: usize, ne: usize| -> Option<(f64, f64, f64)> {
        if ns < hw || ne < hw || ns + hw > ctx.total_frames || ne + hw > ctx.total_frames {
            return None;
        }
        let (mut c_sum, mut er_sum, mut sr_sum) = (0.0f64, 0.0f64, 0.0f64);
        let (mut hfe_sum, mut hfs_sum) = (0.0f64, 0.0f64);
        for ch in &ctx.data.channels {
            let pre_st = pearson_and_rms(&ch[ne - hw..ne], &ch[ns - hw..ns]);
            let post_st = pearson_and_rms(&ch[ne..ne + hw], &ch[ns..ns + hw]);
            c_sum += pre_st.corr;
            er_sum += pre_st.rms_a;
            sr_sum += post_st.rms_b;
            hfe_sum += hf_rms(&ch[ne - hw..ne]);
            hfs_sum += hf_rms(&ch[ns..ns + hw]);
        }
        let jump_db =
            (20.0 * ((sr_sum / ctx.n_ch_f + 1e-6) / (er_sum / ctx.n_ch_f + 1e-6)).log10()).abs();
        let hf_jump_db =
            (20.0 * ((hfs_sum / ctx.n_ch_f + 1e-6) / (hfe_sum / ctx.n_ch_f + 1e-6)).log10()).abs();
        Some((c_sum / ctx.n_ch_f, jump_db, hf_jump_db))
    };

    let orig_stats = seam_stats(pocket.start_idx, pocket.end_idx);
    let mut best_cand: Option<(isize, f64)> = None;
    for ms in [-24isize, -20, -16, 16, 20, 24, -28, 28] {
        let d_samp = ((ms as f64 / 1000.0) * ctx.sr).round() as isize;
        let ns_i = pocket.start_idx as isize + d_samp;
        let ne_i = pocket.end_idx as isize + d_samp;
        if ns_i < (est_fade as isize) + 16
            || ne_i < (est_fade as isize) + 16
            || (ne_i as usize) >= ctx.total_frames
            || (ns_i as usize) >= ctx.total_frames
        {
            continue;
        }
        let ns = ns_i as usize;
        let ne = ne_i as usize;
        if max_vocal_mask_near(ctx.feat, ns, ctx.sr) > 0.005
            || max_vocal_mask_near(ctx.feat, ne, ctx.sr) > 0.005
        {
            continue;
        }
        let (rho, rms) = sub_wrap_coherence_at(&ctx.data.channels, ctx.sr, ns);
        if rho >= 0.86 && rms >= 1e-3 {
            let guard_ok = match (orig_stats, seam_stats(ns, ne)) {
                (Some((oc, oj, oh)), Some((nc, nj, nh))) => {
                    nc >= oc - 0.08 && nj <= oj + 0.6 && nh <= oh + 1.0
                }
                _ => false,
            };
            if !guard_ok {
                continue;
            }
            let sc = compute_true_sub_bass_corr(
                &ctx.data.channels,
                ctx.sr,
                ne - est_fade,
                ns - est_fade,
                est_fade,
                pocket.best_corr,
            );
            if sc >= 0.72 {
                let score = rho + 0.15 * (sc as f64) - 0.002 * (ms.abs() as f64);
                if best_cand.is_none_or(|(_, bs)| score > bs) {
                    best_cand = Some((d_samp, score));
                }
            }
        }
    }
    if let Some((d_samp, _)) = best_cand {
        pocket.start_idx = (pocket.start_idx as isize + d_samp) as usize;
        pocket.end_idx = (pocket.end_idx as isize + d_samp) as usize;
    }
}

pub(super) fn refine_percussive_hf_cliff(ctx: &SeamContext<'_>, pocket: &mut PocketShift) {
    if max_vocal_mask_near(ctx.feat, pocket.start_idx, ctx.sr) > 0.005
        || max_vocal_mask_near(ctx.feat, pocket.end_idx, ctx.sr) > 0.005
    {
        return;
    }
    let Some(orig_hf) =
        hf_band_jump_db(&ctx.data.channels, ctx.sr, pocket.start_idx, pocket.end_idx)
    else {
        return;
    };
    if orig_hf <= 3.5 {
        return;
    }

    let est_fade = ((0.022 * ctx.sr).round() as usize).max(16);
    let mut best_cliff: Option<(isize, f64)> = None;
    for ms in [-16isize, -17, -18, -20, -24] {
        let d_samp = ((ms as f64 / 1000.0) * ctx.sr).round() as isize;
        let ns_i = pocket.start_idx as isize + d_samp;
        let ne_i = pocket.end_idx as isize + d_samp;
        if ns_i < (est_fade as isize) + 16
            || ne_i < (est_fade as isize) + 16
            || (ne_i as usize) >= ctx.total_frames
            || (ns_i as usize) >= ctx.total_frames
        {
            continue;
        }
        let ns = ns_i as usize;
        let ne = ne_i as usize;
        if max_vocal_mask_near(ctx.feat, ns, ctx.sr) > 0.005
            || max_vocal_mask_near(ctx.feat, ne, ctx.sr) > 0.005
        {
            continue;
        }
        let (rho, rms) = sub_wrap_coherence_at(&ctx.data.channels, ctx.sr, ns);
        if rho >= 0.95 && rms >= 1e-3 {
            let sc = compute_true_sub_bass_corr(
                &ctx.data.channels,
                ctx.sr,
                ne - est_fade,
                ns - est_fade,
                est_fade,
                pocket.best_corr,
            );
            if sc >= 0.96
                && let Some(nhf) = hf_band_jump_db(&ctx.data.channels, ctx.sr, ns, ne)
                && nhf <= orig_hf - 1.5
            {
                let score = (orig_hf - nhf) + 2.0 * rho - 0.02 * (ms.abs() as f64);
                if best_cliff.is_none_or(|(_, bs)| score > bs) {
                    best_cliff = Some((d_samp, score));
                }
            }
        }
    }
    if let Some((d_samp, _)) = best_cliff {
        pocket.start_idx = (pocket.start_idx as isize + d_samp) as usize;
        pocket.end_idx = (pocket.end_idx as isize + d_samp) as usize;
    }
}

struct RenderedSeamEval {
    wrap_coh: f64,
    sub_dip_db: f64,
    xf_hp_dip: f64,
    sub_corr: f64,
    local_corr: f64,
    fade_samples: usize,
    ref_sub_rms: f64,
}

fn evaluate_rendered_seam(
    ctx: &SeamContext<'_>,
    fade_cfg: AdaptiveFadeConfig,
    pocket: &PocketShift,
    (ns, ne): (usize, usize),
    fft_planner: &mut FftPlanner<f64>,
) -> Option<RenderedSeamEval> {
    if ne <= ns + 32 || ne > ctx.total_frames {
        return None;
    }
    let sr = ctx.sr;
    let win_len = (pocket.eval_win as usize).min(ns).min(ne);
    let l_corr = if win_len < 8 {
        pocket.best_corr
    } else {
        let mut corr_sum = 0.0f64;
        let mut corr_min = 1.0f64;
        for ch in &ctx.data.channels {
            let c = pearson_and_rms(&ch[ne - win_len..ne], &ch[ns - win_len..ns]).corr;
            corr_sum += c;
            if c < corr_min {
                corr_min = c;
            }
        }
        (0.55 * corr_min + 0.45 * (corr_sum / ctx.n_ch_f)).clamp(-1.0, 1.0)
    };

    let init_fade = fade_cfg.fade_samples(l_corr, ne - ns, sr);
    let placed = place_fade_window(ns, ne, init_fade, ctx.total_frames);
    let fin_s = placed.start_idx;
    let fin_e = placed.end_idx;
    let fade_s = placed.fade_samples;
    if fade_s < 8 || fin_e <= fin_s + 2 * fade_s {
        return None;
    }
    let body_start = fin_s + fade_s;
    let body_end = fin_e - fade_s;
    let cont = compute_overlap_continuity(
        &ctx.data.channels,
        body_end,
        fin_s,
        fade_s,
        body_end,
        body_start,
    );
    let act_c = (0.55 * cont.worst_corr + 0.45 * cont.avg_corr).clamp(-1.0, 1.0);
    let est_curve = select_crossfade_curve(ctx.raw.is_percussive, act_c);

    let min_pre = ((0.060 * sr).round() as usize).max(32);
    let ctx_target = ((0.500 * sr).round() as usize).max(fade_s + min_pre);
    let pre_len = ctx_target
        .saturating_sub(fade_s)
        .min(body_end)
        .min(body_end.saturating_sub(body_start));
    let head_len = ctx_target
        .min(ctx.total_frames.saturating_sub(body_start))
        .min(body_end.saturating_sub(body_start));
    if pre_len < min_pre || head_len < min_pre {
        return None;
    }

    let weights = FadeWeights::new(fade_s, est_curve);
    let span = CrossfadeSpan {
        sr,
        tail_start: body_end,
        head_start: fin_s,
        fade_samples: fade_s,
    };
    let mut tail_ch: Vec<Vec<f64>> = Vec::with_capacity(ctx.data.channels.len());
    let mut head_ch: Vec<Vec<f64>> = Vec::with_capacity(ctx.data.channels.len());
    for ch in &ctx.data.channels {
        let mut t_vec = Vec::with_capacity(pre_len + fade_s);
        for &v in &ch[body_end - pre_len..body_end] {
            t_vec.push(sanitize_f32(v) as f64);
        }
        blend_channel_crossfade_with(ch, span, 0.0, &weights, |_, sample| {
            t_vec.push(sample);
        });
        let h_vec: Vec<f64> = ch[body_start..body_start + head_len]
            .iter()
            .map(|&v| sanitize_f32(v) as f64)
            .collect();
        tail_ch.push(t_vec);
        head_ch.push(h_vec);
    }

    let wrap_coh = seam_analytic_wrap_coh(&tail_ch, &head_ch, sr, fft_planner);

    let inv_ch = 1.0 / tail_ch.len().max(1) as f64;
    let t_len = tail_ch[0].len();
    let mut mono_tail = vec![0.0f64; t_len];
    for ch in &tail_ch {
        for (dst, &v) in mono_tail.iter_mut().zip(ch.iter()) {
            *dst += v * inv_ch;
        }
    }
    let mut mono_head = vec![0.0f64; head_len];
    for ch in &head_ch {
        for (dst, &v) in mono_head.iter_mut().zip(ch.iter()) {
            *dst += v * inv_ch;
        }
    }

    let pad_sub = (0.25 * sr).round() as usize;
    let sub_tail = seam_bp_20_120(&mono_tail, sr, pad_sub, false);
    let sub_head = seam_bp_20_120(&mono_head, sr, pad_sub, false);
    let ref_40 = ((0.040 * sr).round() as usize).clamp(16, pre_len.min(head_len).max(16));
    let zone_start = t_len - fade_s;
    let pre_sub_rms = rms_f64(&sub_tail[zone_start - ref_40..zone_start]);
    let post_sub_rms = rms_f64(&sub_head[..ref_40]);
    let ref_sub_rms = pre_sub_rms.min(post_sub_rms);
    let win_fade = ((0.022 * sr).round() as usize).clamp(16usize.min(fade_s), fade_s);
    let sub_step = (win_fade / 8).max(1);
    let margin = (fade_s as f64 * 0.15).round() as usize;
    let mut min_fade_sub = f64::MAX;
    let mut p = zone_start + margin;
    let scan_end = t_len.saturating_sub(margin);
    while p + win_fade <= scan_end {
        min_fade_sub = min_fade_sub.min(rms_f64(&sub_tail[p..p + win_fade]));
        p += sub_step;
    }
    if min_fade_sub == f64::MAX {
        p = zone_start;
        while p + win_fade <= t_len {
            min_fade_sub = min_fade_sub.min(rms_f64(&sub_tail[p..p + win_fade]));
            p += sub_step;
        }
    }
    let sub_dip_db = if ref_sub_rms >= 1e-3 && min_fade_sub < f64::MAX {
        (20.0 * (ref_sub_rms.max(1e-6) / min_fade_sub.max(1e-6)).log10()).max(0.0)
    } else {
        0.0
    };

    let w100 = ((0.100 * sr).round() as usize).max(32);
    let pad_hp = ((0.030 * sr).round() as usize).max(32);
    let xf_hp_dip = if pre_len >= w100 + pad_hp && head_len >= w100 + pad_hp {
        let mut hp_t = mono_tail[zone_start - w100 - pad_hp..t_len].to_vec();
        let mut hp_h = mono_head[..w100 + pad_hp].to_vec();
        filtfilt_2stage(&mut hp_t, || Biquad::highpass(140.0, sr));
        filtfilt_2stage(&mut hp_h, || Biquad::highpass(140.0, sr));
        let pre_r = rms_f64(&hp_t[pad_hp..pad_hp + w100]);
        let post_r = rms_f64(&hp_h[..w100]);
        let floor_r = pre_r.min(post_r);
        let w_hp = (fade_s / 2)
            .max(((0.005 * sr).round() as usize).max(2))
            .min(fade_s);
        let hp_step = (w_hp / 4).max(1);
        let mut min_xf = f64::MAX;
        let mut q = pad_hp + w100;
        while q + w_hp <= hp_t.len() {
            min_xf = min_xf.min(rms_f64(&hp_t[q..q + w_hp]));
            q += hp_step;
        }
        if min_xf < f64::MAX && floor_r >= 1e-3 {
            (20.0 * (floor_r / min_xf.max(1e-5)).log10()).max(0.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let sub_corr =
        compute_true_sub_bass_corr(&ctx.data.channels, sr, body_end, fin_s, fade_s, l_corr) as f64;

    Some(RenderedSeamEval {
        wrap_coh,
        sub_dip_db,
        xf_hp_dip,
        sub_corr,
        local_corr: l_corr,
        fade_samples: fade_s,
        ref_sub_rms,
    })
}

pub(super) fn refine_instrumental_rendered_seam(
    ctx: &SeamContext<'_>,
    fade_cfg: AdaptiveFadeConfig,
    pocket: &mut PocketShift,
    fft_planner: &mut FftPlanner<f64>,
) {
    let Some(orig) = evaluate_rendered_seam(
        ctx,
        fade_cfg,
        pocket,
        (pocket.start_idx, pocket.end_idx),
        fft_planner,
    ) else {
        return;
    };
    let needs_refine = if ctx.raw.is_percussive {
        orig.wrap_coh < 0.85 || orig.sub_dip_db > 3.5
    } else {
        orig.wrap_coh < 0.78 && orig.ref_sub_rms >= 1e-3
    };
    if !needs_refine {
        return;
    }

    let orig_hf_base = if ctx.raw.is_percussive {
        hf_band_jump_db(&ctx.data.channels, ctx.sr, pocket.start_idx, pocket.end_idx).unwrap_or(0.0)
    } else {
        0.0
    };
    let min_sc = (orig.sub_corr.min(0.92) - 0.14).max(0.75);
    let max_sub_dip_allow = if !ctx.raw.is_percussive {
        orig.sub_dip_db.max(4.5)
    } else if orig.sub_dip_db > 3.5 {
        3.5
    } else {
        orig.sub_dip_db.max(2.5)
    };
    let max_xf_dip_allow = if ctx.raw.is_percussive {
        orig.xf_hp_dip.max(2.9)
    } else {
        orig.xf_hp_dip.max(3.5)
    };
    let target_coh = if ctx.raw.is_percussive { 0.86 } else { 0.82 };
    let mut best_strict: Option<(isize, f64, f64)> = None;
    let mut best_fallback: Option<(isize, f64, f64)> = None;

    for ms in [
        -32isize, -28, -24, -20, -18, -16, -14, -12, -10, -8, -6, -4, -2, 2, 4, 6, 8, 10, 12, 14,
        16, 18, 20, 24, 28,
    ] {
        let d_samp = ((ms as f64 / 1000.0) * ctx.sr).round() as isize;
        let ns_i = pocket.start_idx as isize + d_samp;
        let ne_i = pocket.end_idx as isize + d_samp;
        if ns_i < 32
            || ne_i < 64
            || (ne_i as usize) >= ctx.total_frames
            || (ns_i as usize) >= ctx.total_frames
        {
            continue;
        }
        let ns = ns_i as usize;
        let ne = ne_i as usize;
        if ctx.raw.is_percussive {
            let hf_ok = hf_band_jump_db(&ctx.data.channels, ctx.sr, ns, ne)
                .is_some_and(|v| v <= orig_hf_base.max(1.5) + 1.5);
            if !hf_ok {
                continue;
            }
        }
        let Some(cand) = evaluate_rendered_seam(ctx, fade_cfg, pocket, (ns, ne), fft_planner)
        else {
            continue;
        };
        if ns < cand.fade_samples + 16 && pocket.start_idx >= cand.fade_samples + 16 {
            continue;
        }
        if cand.sub_corr < min_sc
            || cand.sub_dip_db > max_sub_dip_allow
            || cand.xf_hp_dip > max_xf_dip_allow
        {
            continue;
        }
        let coh_term = cand.wrap_coh.min(0.97);
        let pre_bonus = if ctx.raw.is_percussive && ms < 0 {
            0.06
        } else {
            0.0
        };
        let score =
            coh_term + 0.25 * cand.sub_corr - 0.08 * cand.sub_dip_db - 0.08 * cand.xf_hp_dip
                + pre_bonus
                - 0.0025 * (ms.abs() as f64);
        let update_slot = |slot: &mut Option<(isize, f64, f64)>| {
            if slot.is_none_or(|(_, _, bs)| score > bs) {
                *slot = Some((d_samp, cand.local_corr, score));
            }
        };
        if cand.wrap_coh >= target_coh && (!ctx.raw.is_percussive || cand.sub_dip_db <= 3.2) {
            update_slot(&mut best_strict);
        } else if (ctx.raw.is_percussive && orig.sub_dip_db > 3.5 && cand.wrap_coh >= 0.80)
            || cand.wrap_coh >= orig.wrap_coh + 0.06
        {
            update_slot(&mut best_fallback);
        }
    }

    if let Some((d_samp, l_corr, _)) = best_strict.or(best_fallback) {
        pocket.start_idx = (pocket.start_idx as isize + d_samp) as usize;
        pocket.end_idx = (pocket.end_idx as isize + d_samp) as usize;
        pocket.best_corr = l_corr;
    }
}

pub(super) fn compute_true_sub_bass_corr(
    channels: &[Vec<f32>],
    sr: f64,
    tail_start: usize,
    head_start: usize,
    len: usize,
    fallback_corr: f64,
) -> f32 {
    if channels.is_empty() || len < 16 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }
    let total = channels[0].len();
    let usable = len
        .min(total.saturating_sub(tail_start))
        .min(total.saturating_sub(head_start));
    if usable < 16 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }

    let mut corr_sum = 0.0f64;
    let mut corr_min = 1.0f64;
    let mut sub_rms_max = 0.0f64;
    for ch in channels {
        let a = extract_sub_band_with_preroll(
            ch,
            sr,
            tail_start,
            usable,
            SUB_BASS_LOW_HZ,
            SUB_BASS_HIGH_HZ,
        );
        let b = extract_sub_band_with_preroll(
            ch,
            sr,
            head_start,
            usable,
            SUB_BASS_LOW_HZ,
            SUB_BASS_HIGH_HZ,
        );
        let st = pearson_and_rms(&a, &b);
        sub_rms_max = sub_rms_max.max(st.rms_a).max(st.rms_b);
        corr_sum += st.corr;
        if st.corr < corr_min {
            corr_min = st.corr;
        }
    }
    if sub_rms_max < 1e-4 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }
    let avg = corr_sum / channels.len() as f64;
    (0.55 * corr_min + 0.45 * avg).clamp(-1.0, 1.0) as f32
}

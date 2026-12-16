use std::f64::consts::TAU;

use super::analytic::{SeamEvalScratch, seam_analytic_wrap_coh_with_sub_mean};
use super::correlation::{compute_overlap_continuity, pearson_and_rms};
use super::fade_policy::{
    AdaptiveFadeConfig, PocketShift, SeamContext, place_fade_window, select_crossfade_curve,
};
use super::filters::{
    SUB_BASS_HIGH_HZ, SUB_BASS_LOW_HZ, extract_sub_band_with_preroll, filtfilt_2stage, sanitize_f32,
};
use super::render::{CrossfadeSpan, FadeWeights, blend_channel_crossfade_with};
use crate::dsp::biquad::Biquad;
use crate::dsp::features::ExtractedFeatures;

fn rms_f64(slice: &[f64]) -> f64 {
    if slice.is_empty() {
        return 0.0;
    }
    (slice.iter().map(|&x| x * x).sum::<f64>() / slice.len() as f64).sqrt()
}

pub(super) fn max_vocal_mask_near(feat: &ExtractedFeatures, sample_idx: usize, sr: f64) -> f64 {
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

pub(super) fn sub_wrap_coherence_at(channels: &[Vec<f32>], sr: f64, wrap_idx: usize) -> (f64, f64) {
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
        for &act_s in &sub[c..c + m_eval] {
            let pred = 2.0 * cos_w * x_prev1 - x_prev2;
            let act = act_s as f64;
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

pub(super) fn hf_band_jump_db(channels: &[Vec<f32>], sr: f64, ns: usize, ne: usize) -> Option<f64> {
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
    let norm_e = (pre_b[0] * pre_b[0] + pre_b[1] * pre_b[1] + pre_b[2] * pre_b[2]).sqrt();
    let norm_s = (post_b[0] * post_b[0] + post_b[1] * post_b[1] + post_b[2] * post_b[2]).sqrt();
    // Skip HF cliff detection when >450 Hz contains only quantization noise (< -54 dBFS).
    let hf_floor = 2e-3 * channels.len().max(1) as f64;
    if norm_e.max(norm_s) < hf_floor {
        return Some(0.0);
    }
    let norm_e = norm_e.max(1e-9);
    let norm_s = norm_s.max(1e-9);
    let mut max_db = 0.0f64;
    for k in 0..3 {
        let db = (20.0 * ((post_b[k] / norm_s + 1e-4) / (pre_b[k] / norm_e + 1e-4)).log10()).abs();
        if db > max_db {
            max_db = db;
        }
    }
    Some(max_db)
}

pub(super) struct RenderedSeamEval {
    pub wrap_coh: f64,
    pub sub_dip_db: f64,
    pub xf_hp_dip: f64,
    pub sub_corr: f64,
    pub local_corr: f64,
    pub fade_samples: usize,
    pub ref_sub_rms: f64,
}

pub(super) fn evaluate_rendered_seam(
    ctx: &SeamContext<'_>,
    fade_cfg: AdaptiveFadeConfig,
    pocket: &PocketShift,
    (ns, ne): (usize, usize),
    scratch: &mut SeamEvalScratch,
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
    let est_curve = select_crossfade_curve(ctx.raw.is_percussive, fade_cfg.is_legato_vocal, act_c);

    let min_pre = ((0.060 * sr).round() as usize).max(64);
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
    let n_ch = ctx.data.channels.len();
    if scratch.tail_ch.len() < n_ch {
        scratch.tail_ch.resize_with(n_ch, Vec::new);
    }
    scratch.tail_ch.truncate(n_ch);
    if scratch.head_ch.len() < n_ch {
        scratch.head_ch.resize_with(n_ch, Vec::new);
    }
    scratch.head_ch.truncate(n_ch);

    for (ci, ch) in ctx.data.channels.iter().enumerate() {
        let t_vec = &mut scratch.tail_ch[ci];
        t_vec.clear();
        t_vec.reserve(pre_len + fade_s);
        for &v in &ch[body_end - pre_len..body_end] {
            t_vec.push(sanitize_f32(v) as f64);
        }
        blend_channel_crossfade_with(ch, span, 0.0, &weights, |_, sample| {
            t_vec.push(sample);
        });
        let h_vec = &mut scratch.head_ch[ci];
        h_vec.clear();
        h_vec.reserve(head_len);
        h_vec.extend(
            ch[body_start..body_start + head_len]
                .iter()
                .map(|&v| sanitize_f32(v) as f64),
        );
    }

    let wrap_coh = seam_analytic_wrap_coh_with_sub_mean(scratch, sr);

    let t_len = scratch.tail_ch[0].len();
    if scratch.sub_tail_mean.len() < t_len || scratch.sub_head_mean.len() < head_len {
        return None;
    }
    let sub_tail = &scratch.sub_tail_mean;
    let sub_head = &scratch.sub_head_mean;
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
        let inv_ch = 1.0 / n_ch.max(1) as f64;
        let hp_t_lo = zone_start - w100 - pad_hp;
        let hp_t_len = t_len - hp_t_lo;
        let hp_h_len = w100 + pad_hp;
        scratch.bp_work.hp_t.clear();
        scratch.bp_work.hp_t.resize(hp_t_len, 0.0);
        for ch in &scratch.tail_ch {
            for (dst, &v) in scratch.bp_work.hp_t.iter_mut().zip(&ch[hp_t_lo..t_len]) {
                *dst += v * inv_ch;
            }
        }
        scratch.bp_work.hp_h.clear();
        scratch.bp_work.hp_h.resize(hp_h_len, 0.0);
        for ch in &scratch.head_ch {
            for (dst, &v) in scratch.bp_work.hp_h.iter_mut().zip(&ch[..hp_h_len]) {
                *dst += v * inv_ch;
            }
        }
        filtfilt_2stage(&mut scratch.bp_work.hp_t, || Biquad::highpass(140.0, sr));
        filtfilt_2stage(&mut scratch.bp_work.hp_h, || Biquad::highpass(140.0, sr));
        let hp_t = &scratch.bp_work.hp_t;
        let hp_h = &scratch.bp_work.hp_h;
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

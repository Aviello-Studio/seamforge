use super::correlation::{ac_rms_f32, pearson_and_rms};
use super::fade_policy::{PocketShift, SeamContext};
use super::filters::{extract_sub_band_channels, sanitize_f32};
use super::wsola::SubBandCache;

pub(super) fn shift_quiet_pocket_stage5b(
    ctx: &SeamContext<'_>,
    base_s: isize,
    locked_e: isize,
    sub_cache: &SubBandCache,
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
            r_acc += ac_rms_f32(&ch[ref_lo..ref_hi]);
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
    let owned_s_sub;
    let (sb_s_base, sb_s_sub): (usize, &[Vec<f32>]) = if !use_5b_sub {
        (sb_s_lo, &[])
    } else if sb_s_lo >= sub_cache.s_lo && sb_s_hi <= sub_cache.s_hi {
        (sub_cache.s_lo, &sub_cache.s_sub)
    } else {
        owned_s_sub = extract_sub_band_channels(&ctx.data.channels, sr, sb_s_lo, sb_s_hi);
        (sb_s_lo, &owned_s_sub)
    };
    let owned_e_sub;
    let (sb_e_base, sb_e_sub): (usize, &[Vec<f32>]) = if !use_5b_sub {
        (sb_e_lo, &[])
    } else if sb_e_lo >= sub_cache.e_lo && sb_e_hi <= sub_cache.e_hi {
        (sub_cache.e_lo, &sub_cache.e_sub)
    } else {
        owned_e_sub = extract_sub_band_channels(&ctx.data.channels, sr, sb_e_lo, sb_e_hi);
        (sb_e_lo, &owned_e_sub)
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
            let e_cur = sanitize_f32(ch[eu]) as f64;
            let s_cur = sanitize_f32(ch[su]) as f64;
            let e_prev = sanitize_f32(ch[eu - 1]) as f64;
            let s_prev = sanitize_f32(ch[su - 1]) as f64;
            let amp_diff = (e_cur - s_cur).abs() / scale;
            let slope_e = e_cur - e_prev;
            let slope_s = s_cur - s_prev;
            let slope_diff = (slope_e - slope_s).abs() / scale;

            amp_err_sum += amp_diff;
            slope_err_sum += slope_diff;
            pocket_rms_sum += 0.5 * (stats.rms_a + stats.rms_b);
            if post_hi > su {
                post_rms_sum += ac_rms_f32(&ch[su..post_hi]);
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
            let so = s_sub_lo - sb_s_base;
            let eo = e_sub_lo - sb_e_base;
            for (e_sub, s_sub) in sb_e_sub.iter().zip(sb_s_sub.iter()) {
                let lc = pearson_and_rms(&e_sub[eo..eo + sub_len], &s_sub[so..so + sub_len]).corr;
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

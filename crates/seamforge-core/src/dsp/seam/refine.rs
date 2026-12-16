use super::analytic::SeamEvalScratch;
use super::correlation::pearson_and_rms;
use super::fade_policy::{AdaptiveFadeConfig, PocketShift, SeamContext};
use super::filters::sanitize_f32;
use super::rendered_eval::{
    compute_true_sub_bass_corr, evaluate_rendered_seam, hf_band_jump_db, max_vocal_mask_near,
    sub_wrap_coherence_at,
};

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
        for w in slice.windows(2) {
            let d = (sanitize_f32(w[1]) - sanitize_f32(w[0])) as f64;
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
    let natural_hf =
        hf_band_jump_db(&ctx.data.channels, ctx.sr, pocket.end_idx, pocket.end_idx).unwrap_or(0.0);
    if orig_hf <= 3.5 || orig_hf <= natural_hf + 1.5 {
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

pub(super) fn refine_instrumental_rendered_seam(
    ctx: &SeamContext<'_>,
    fade_cfg: AdaptiveFadeConfig,
    pocket: &mut PocketShift,
    scratch: &mut SeamEvalScratch,
) {
    let Some(orig) = evaluate_rendered_seam(
        ctx,
        fade_cfg,
        pocket,
        (pocket.start_idx, pocket.end_idx),
        scratch,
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
        let Some(cand) = evaluate_rendered_seam(ctx, fade_cfg, pocket, (ns, ne), scratch) else {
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

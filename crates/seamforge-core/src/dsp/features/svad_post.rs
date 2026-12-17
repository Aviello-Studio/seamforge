use super::stft::FrameIntermediate;

pub(super) struct TransientMasks {
    pub(super) is_onset: Vec<bool>,
    pub(super) is_voc_onset: Vec<bool>,
    pub(super) is_pluck_decay: Vec<bool>,
}

pub(super) fn detect_vocal_transients(
    inter: &[FrameIntermediate],
    frames_per_sec: f64,
) -> TransientMasks {
    let num_frames = inter.len();
    if num_frames == 0 {
        return TransientMasks {
            is_onset: Vec::new(),
            is_voc_onset: Vec::new(),
            is_pluck_decay: Vec::new(),
        };
    }
    let onset_mark_rad = (0.045 * frames_per_sec).round().max(2.0) as usize;
    let mut is_onset = vec![false; num_frames];
    let mut is_voc_onset = vec![false; num_frames];
    for t in 1..num_frames {
        let prev_voc_min = inter[t.saturating_sub(2)..t]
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
    let last_frame = num_frames.saturating_sub(1);
    let mut is_pluck_decay = vec![false; num_frames];
    for (t, slot) in is_pluck_decay.iter_mut().enumerate() {
        let t_mid = (t + half_rad).min(last_frame);
        let t_fwd = (t + fwd_rad).min(last_frame);
        let d_total = inter[t].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        let d_first = inter[t].b_voc_st_db - inter[t_mid].b_voc_st_db;
        let d_second = inter[t_mid].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        *slot = d_total > 2.2 && d_first > 0.7 && d_second > 0.7;
    }

    TransientMasks {
        is_onset,
        is_voc_onset,
        is_pluck_decay,
    }
}

/// Suppresses isolated sub-70 ms spikes and bridges confirmed vocal articulation seeds
/// symmetrically across continuous held sung vowels (up to 4.0 s), breaking cleanly on breaths.
pub(super) fn bridge_sustained_vowels(
    inter: &[FrameIntermediate],
    masks: &TransientMasks,
    svad_core: &[f32],
    voc_floor_db: f32,
    frames_per_sec: f64,
) -> Vec<f32> {
    let n = svad_core
        .len()
        .min(inter.len())
        .min(masks.is_pluck_decay.len())
        .min(masks.is_voc_onset.len());
    let pers_rad = (0.090 * frames_per_sec).round().max(3.0) as usize;
    let mut persisted = vec![0.0f32; n];
    let mut is_seed = vec![false; n];

    for t in 0..n {
        let lo = t.saturating_sub(pers_rad);
        let hi = (t + pers_rad + 1).min(n);
        let span = (hi - lo) as f32;
        let local_mean = svad_core[lo..hi].iter().sum::<f32>() / span;
        let strong_frac = svad_core[lo..hi].iter().filter(|&&v| v >= 0.28).count() as f32 / span;
        // Soft spike gate preserves vocal phrase edges (>= 0.08) while damping isolated noise blips.
        let pers_gate = (local_mean / 0.08).clamp(0.0, 1.0);
        persisted[t] = (svad_core[t] * pers_gate).clamp(0.0, 1.0);
        if svad_core[t] >= 0.38 && local_mean >= 0.28 && strong_frac >= 0.55 {
            is_seed[t] = true;
        }
    }

    let mut out = persisted.clone();
    let max_bridge = (4.0 * frames_per_sec).round().max(16.0) as usize;
    for t in 0..n {
        if !is_seed[t] || !(inter[t].f0_hz.is_finite() && inter[t].f0_hz > 0.0) {
            continue;
        }
        let seed_val = persisted[t];
        let seed_db = inter[t].b_voc_st_db;
        let seed_bvoc = inter[t].formants.b_voc;
        for dir in [-1isize, 1isize] {
            let mut ref_db = seed_db;
            let mut prev_f0 = inter[t].f0_hz as f64;
            let mut hnr_gap = 0usize;
            for step in 1..=max_bridge {
                let idx_i = t as isize + dir * step as isize;
                if idx_i < 0 || idx_i >= n as isize {
                    break;
                }
                let u = idx_i as usize;
                let fu = &inter[u];
                let env_dist_sq: f64 = fu
                    .formants
                    .b_voc
                    .iter()
                    .zip(seed_bvoc.iter())
                    .map(|(&a, &b)| (a - b) * (a - b))
                    .sum();
                let env_rms = (env_dist_sq / 6.0).sqrt();
                if fu.b_voc_st_db <= voc_floor_db
                    || fu.b_voc_st_db < ref_db - 4.0
                    || fu.c_ratio < 0.12
                    || fu.high_to_voc_ratio > 0.55
                    || fu.top1_voc_conc > 0.985
                    || masks.is_pluck_decay[u]
                    || masks.is_voc_onset[u]
                    || env_rms > 0.75
                {
                    break;
                }
                if !fu.is_voiced || fu.hnr_pitch < 0.58 || !(fu.f0_hz.is_finite() && fu.f0_hz > 0.0)
                {
                    hnr_gap += 1;
                    if hnr_gap > 1 {
                        break;
                    }
                } else {
                    let cur_f0 = fu.f0_hz as f64;
                    let dcents = (1200.0 * (cur_f0 / prev_f0).log2()).abs();
                    if dcents > 160.0 {
                        break;
                    }
                    prev_f0 = cur_f0;
                    hnr_gap = 0;
                    ref_db = ref_db.max(fu.b_voc_st_db).min(seed_db + 2.5);
                }
                let dist_decay = (1.0 - 0.16 * (step as f32 / max_bridge as f32)).clamp(0.78, 1.0);
                let energy_fac =
                    (1.0 - ((ref_db - fu.b_voc_st_db).max(0.0) / 6.0)).clamp(0.60, 1.0);
                let bridged = (seed_val * dist_decay * energy_fac).clamp(0.0, 1.0);
                if bridged > out[u] {
                    out[u] = bridged;
                }
            }
        }
    }
    out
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

pub(super) fn measure_f0_contour_modulation(
    f0_cents: &[f64],
    is_voc_onset: &[bool],
    t: usize,
    expr_rad: usize,
) -> f64 {
    let num_frames = f0_cents.len().min(is_voc_onset.len());
    if t >= num_frames || is_voc_onset[t] {
        return 0.0;
    }
    let c_t = f0_cents[t];
    if !c_t.is_finite() {
        return 0.0;
    }
    let win_lo = t.saturating_sub(expr_rad);
    let win_hi = (t + expr_rad).min(num_frames.saturating_sub(1));
    let (mut min_c, mut max_c, mut step_sum, mut step_cnt) = (c_t, c_t, 0.0f64, 0usize);

    let mut walk_contour = |dir: isize, steps: usize| {
        let (mut prev_c, mut gap, mut u) = (c_t, 0usize, t as isize);
        for _ in 0..steps {
            u += dir;
            let idx = u as usize;
            if is_voc_onset[idx] {
                break;
            }
            let mut cu = f0_cents[idx];
            if cu.is_finite() {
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

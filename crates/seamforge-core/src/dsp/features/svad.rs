use std::f64::consts::PI;

use super::stft::FrameIntermediate;
use crate::dsp::math::quantile_in_place;
use crate::par::prelude::*;

fn rms_dispersion<const N: usize>(
    rows: &[SmoothedFormantRow],
    indices: &[usize],
    pick: impl Fn(&SmoothedFormantRow) -> &[f64; N],
) -> f64 {
    if indices.is_empty() {
        return 0.0;
    }
    let mut mean = [0.0f64; N];
    for &u in indices {
        for (m, &val) in mean.iter_mut().zip(pick(&rows[u]).iter()) {
            *m += val;
        }
    }
    let inv_k = 1.0 / indices.len() as f64;
    for m in &mut mean {
        *m *= inv_k;
    }
    let mut ss = 0.0f64;
    for &u in indices {
        for (&val, &m) in pick(&rows[u]).iter().zip(mean.iter()) {
            let diff = val - m;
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

#[derive(Clone, Copy, Default)]
struct SmoothedFormantRow {
    ok: bool,
    e_freq: [f64; 7],
    h_idx: [f64; 8],
    b_voc: [f64; 6],
}

fn smooth_voiced_formants(
    inter: &[FrameIntermediate],
    masks: &TransientMasks,
    voc_floor_db: f32,
    frames_per_sec: f64,
) -> Vec<SmoothedFormantRow> {
    let num_frames = inter.len();
    let vib_rad = (0.085 * frames_per_sec).round().max(2.0) as usize;
    let hann_lut: Vec<f64> = (0..=vib_rad)
        .map(|dist| 0.5 + 0.5 * (PI * dist as f64 / (vib_rad + 1) as f64).cos())
        .collect();

    (0..num_frames)
        .into_par_iter()
        .map(|t| {
            let mut row = SmoothedFormantRow::default();
            if !inter[t].is_voiced
                || inter[t].b_voc_st_db <= voc_floor_db
                || masks.is_pluck_decay[t]
            {
                return row;
            }
            let lo = t.saturating_sub(vib_rad);
            let hi = (t + vib_rad + 1).min(num_frames);
            let mut e_acc = [0.0f64; 7];
            let mut h_acc = [0.0f64; 8];
            let mut b_acc = [0.0f64; 6];
            let mut w_sum = 0.0f64;
            let mut cnt = 0usize;
            for (offset, item) in inter[lo..hi].iter().enumerate() {
                let u = lo + offset;
                if item.is_voiced
                    && item.b_voc_st_db > voc_floor_db
                    && !masks.is_onset[u]
                    && !masks.is_pluck_decay[u]
                {
                    let w = hann_lut[u.abs_diff(t)];
                    for (acc, &val) in e_acc.iter_mut().zip(item.formants.e_freq.iter()) {
                        *acc += w * val;
                    }
                    for (acc, &val) in h_acc.iter_mut().zip(item.formants.h_idx.iter()) {
                        *acc += w * val;
                    }
                    for (acc, &val) in b_acc.iter_mut().zip(item.formants.b_voc.iter()) {
                        *acc += w * val;
                    }
                    w_sum += w;
                    cnt += 1;
                }
            }
            if cnt >= 3 && w_sum > 1e-12 {
                row.ok = true;
                for (dst, &acc) in row.e_freq.iter_mut().zip(e_acc.iter()) {
                    *dst = acc / w_sum;
                }
                for (dst, &acc) in row.h_idx.iter_mut().zip(h_acc.iter()) {
                    *dst = acc / w_sum;
                }
                for (dst, &acc) in row.b_voc.iter_mut().zip(b_acc.iter()) {
                    *dst = acc / w_sum;
                }
            }
            row
        })
        .collect()
}

fn measure_f0_contour_modulation(
    inter: &[FrameIntermediate],
    is_voc_onset: &[bool],
    t: usize,
    expr_rad: usize,
) -> f64 {
    let num_frames = inter.len().min(is_voc_onset.len());
    if t >= num_frames {
        return 0.0;
    }
    let f = &inter[t];
    if f.hnr_pitch < 0.44 || f.f0_hz <= 0.0 || is_voc_onset[t] {
        return 0.0;
    }
    let win_lo = t.saturating_sub(expr_rad);
    let win_hi = (t + expr_rad).min(num_frames.saturating_sub(1));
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
    if num_frames == 0 {
        return Vec::new();
    }
    let voc_floor_db = estimate_vocal_floor_db(inter);
    let masks = detect_vocal_transients(inter, frames_per_sec);
    let smoothed = smooth_voiced_formants(inter, &masks, voc_floor_db, frames_per_sec);

    let art_rad = (1.40 * frames_per_sec).round().max(6.0) as usize;
    let min_cnt = ((0.18 * frames_per_sec).round() as usize).max(5);
    let expr_rad = (0.35 * frames_per_sec).round().max(5.0) as usize;
    let win_cap = art_rad * 2 + 1;

    let svad_raw_all: Vec<f32> = (0..num_frames)
        .into_par_iter()
        .map_init(
            || {
                (
                    Vec::<f32>::with_capacity(win_cap),
                    Vec::<usize>::with_capacity(win_cap),
                )
            },
            |(hnr_buf, idx_ok), t| {
                let f = &inter[t];
                if f.b_voc_st_db <= voc_floor_db {
                    return 0.0;
                }

                let c_f0_mod =
                    measure_f0_contour_modulation(inter, &masks.is_voc_onset, t, expr_rad);
                let lo = t.saturating_sub(art_rad);
                let hi = (t + art_rad + 1).min(num_frames);
                hnr_buf.clear();
                idx_ok.clear();
                let mut active_cnt = 0usize;
                let mut sustained_cnt = 0usize;
                for (offset, item) in inter[lo..hi].iter().enumerate() {
                    let u = lo + offset;
                    if item.b_voc_st_db > voc_floor_db {
                        active_cnt += 1;
                        if !masks.is_pluck_decay[u] {
                            sustained_cnt += 1;
                        }
                        hnr_buf.push(item.hnr_pitch);
                    }
                    if smoothed[u].ok {
                        idx_ok.push(u);
                    }
                }
                if active_cnt == 0 {
                    return 0.0;
                }
                let sustained_frac = sustained_cnt as f64 / active_cnt as f64;
                let c_sustained = ((sustained_frac - 0.35) / 0.25).clamp(0.0, 1.0);

                let med_hnr = quantile_in_place(hnr_buf, 0.5).unwrap_or(0.0) as f64;
                let c_hnr_win = ((med_hnr - 0.68) / 0.14).clamp(0.0, 1.0);

                let c_form_mod = if idx_ok.len() >= min_cnt {
                    let d_freq = rms_dispersion(&smoothed, idx_ok, |r| &r.e_freq);
                    let d_idx = rms_dispersion(&smoothed, idx_ok, |r| &r.h_idx);
                    let d_band = rms_dispersion(&smoothed, idx_ok, |r| &r.b_voc);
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
                raw_svad.clamp(0.0, 1.0)
            },
        )
        .collect();

    let mut svad_all = vec![0.0f32; num_frames];
    for (t, slot) in svad_all.iter_mut().enumerate() {
        let lo = t.saturating_sub(2);
        let hi = (t + 3).min(num_frames);
        *slot = svad_raw_all[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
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

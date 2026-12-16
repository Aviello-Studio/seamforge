use std::f64::consts::PI;

use super::stft::FrameIntermediate;
pub(super) use super::svad_post::compute_vocal_masks;
use super::svad_post::{TransientMasks, bridge_sustained_vowels, detect_vocal_transients};
use crate::dsp::math::quantile_in_place;
use crate::par::prelude::*;

fn rms_dispersion<const N: usize>(
    rows: &[SmoothedFormantRow],
    indices: &[usize],
    pick: impl Fn(&SmoothedFormantRow) -> [f64; N],
) -> f64 {
    if indices.is_empty() {
        return 0.0;
    }
    let mut mean = [0.0f64; N];
    for &u in indices {
        let vals = pick(&rows[u]);
        for (m, &val) in mean.iter_mut().zip(vals.iter()) {
            *m += val;
        }
    }
    let inv_k = 1.0 / indices.len() as f64;
    for m in &mut mean {
        *m *= inv_k;
    }
    let mut ss = 0.0f64;
    for &u in indices {
        let vals = pick(&rows[u]);
        for (&val, &m) in vals.iter().zip(mean.iter()) {
            let diff = val - m;
            ss += diff * diff;
        }
    }
    (ss / (indices.len() * N) as f64).sqrt()
}

/// Largest upward envelope rise `max_{j>m}(v[j] - v[m])` in natural-log units.
/// Monotonic 1/k^p instruments (sawtooth, brass, piano) score ~0; vocal formants score > 0.5.
#[inline]
fn envelope_formant_rise(vals: &[f64]) -> f64 {
    let Some(&first) = vals.first() else {
        return 0.0;
    };
    let mut min_so_far = first;
    let mut max_rise = 0.0f64;
    for &v in &vals[1..] {
        let rise = v - min_so_far;
        if rise > max_rise {
            max_rise = rise;
        }
        if v < min_so_far {
            min_so_far = v;
        }
    }
    max_rise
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

#[derive(Clone, Copy, Default)]
struct SmoothedFormantRow {
    ok: bool,
    e_freq: [f64; 7],
    h_idx: [f64; 8],
    b_voc: [f64; 6],
    h_rise: f64,
}

fn is_subharmonic_comb_alias(f0_hz: f32, h_idx: &[f64; 8]) -> bool {
    // Sub-harmonic bass+lead aliasing locks ACF onto bass or 2x-bass (< 245 Hz) with deep
    // missing-harmonic combs (2:1, 3:1, 4:1); high-f0 vowels (>= 245 Hz) are never filtered.
    if !(f0_hz > 0.0 && f0_hz < 245.0) {
        return false;
    }
    let mut sharp_notches = 0usize;
    for j in 1..7 {
        if h_idx[j - 1] - h_idx[j] > 1.6 && h_idx[j + 1] - h_idx[j] > 1.6 {
            sharp_notches += 1;
        }
    }
    let hole_3x =
        h_idx[0] - h_idx[1] > 1.6 && h_idx[2] - h_idx[1] > 1.6 && h_idx[2] - h_idx[3] > 1.6;
    let hole_4x =
        h_idx[0] - h_idx[1] > 1.6 && h_idx[3] - h_idx[1] > 1.8 && h_idx[3] - h_idx[2] > 1.8;
    sharp_notches >= 2 || hole_3x || hole_4x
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
                    && !is_subharmonic_comb_alias(item.f0_hz, &item.formants.h_idx)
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
                row.h_rise =
                    envelope_formant_rise(&row.h_idx).max(envelope_formant_rise(&row.e_freq));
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
    let (mut min_c, mut max_c, mut step_sum, mut step_cnt) = (c_t, c_t, 0.0f64, 0usize);

    let mut walk_contour = |dir: isize, steps: usize| {
        let (mut prev_c, mut gap, mut u) = (c_t, 0usize, t as isize);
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

// 3-invariant formant SVAD with HF spectral-tilt rejection, non-linear formant curvature gating,
// temporal persistence filtering, and sustained-vowel hysteresis bridging for legato singing.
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

    let cfg = SvadWinCfg {
        voc_floor_db,
        art_rad,
        min_cnt,
        expr_rad,
    };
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
                eval_core_svad_frame(inter, &masks, &smoothed, t, cfg, hnr_buf, idx_ok)
            },
        )
        .collect();

    let mut svad_core = vec![0.0f32; num_frames];
    for (t, slot) in svad_core.iter_mut().enumerate() {
        let lo = t.saturating_sub(2);
        let hi = (t + 3).min(num_frames);
        *slot = svad_raw_all[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
    }

    bridge_sustained_vowels(inter, &masks, &svad_core, voc_floor_db, frames_per_sec)
}

#[derive(Clone, Copy)]
struct SvadWinCfg {
    voc_floor_db: f32,
    art_rad: usize,
    min_cnt: usize,
    expr_rad: usize,
}

fn eval_core_svad_frame(
    inter: &[FrameIntermediate],
    masks: &TransientMasks,
    smoothed: &[SmoothedFormantRow],
    t: usize,
    cfg: SvadWinCfg,
    hnr_buf: &mut Vec<f32>,
    idx_ok: &mut Vec<usize>,
) -> f32 {
    let f = &inter[t];
    if f.b_voc_st_db <= cfg.voc_floor_db {
        return 0.0;
    }
    let c_f0_mod = measure_f0_contour_modulation(inter, &masks.is_voc_onset, t, cfg.expr_rad);
    let lo = t.saturating_sub(cfg.art_rad);
    let hi = (t + cfg.art_rad + 1).min(inter.len());
    hnr_buf.clear();
    idx_ok.clear();
    let (mut active_cnt, mut sustained_cnt) = (0usize, 0usize);
    for (offset, item) in inter[lo..hi].iter().enumerate() {
        let u = lo + offset;
        if item.b_voc_st_db > cfg.voc_floor_db {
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
    let c_sustained = ((sustained_cnt as f64 / active_cnt as f64 - 0.35) / 0.25).clamp(0.0, 1.0);
    let med_hnr = quantile_in_place(hnr_buf, 0.5).unwrap_or(0.0) as f64;
    let c_hnr_win = ((med_hnr - 0.68) / 0.14).clamp(0.0, 1.0);

    let c_form_mod = if idx_ok.len() >= cfg.min_cnt {
        let d_freq = rms_dispersion(smoothed, idx_ok, |r| r.e_freq);
        let d_idx = rms_dispersion(smoothed, idx_ok, |r| r.h_idx);
        let d_band = rms_dispersion(smoothed, idx_ok, |r| r.b_voc);
        let mean_rise =
            idx_ok.iter().map(|&u| smoothed[u].h_rise).sum::<f64>() / idx_ok.len() as f64;
        // Require a real non-monotonic vocal formant resonance (> ~1.5..3.5 dB envelope rise) so
        // monotonic 1/k^p instruments (sawtooth leads, brass swells, piano) cannot pass as vocals.
        let c_formant_peak = ((mean_rise - 0.14) / 0.22).clamp(0.0, 1.0);
        let d_form = d_freq.min(d_idx).min(d_band);
        (((d_form - 0.06) / 0.16).clamp(0.0, 1.0)) * c_formant_peak
    } else {
        0.0
    };

    // Reject broadband HF-dominated sources (>3.4 kHz exceeding vocal-band power; high_to_voc_ratio
    // is p_high / (p_voc + p_high) in [0, 1), so 0.50 = 1x and 0.80 = 4x) while leaving real vocals
    // mixed with cymbals, snares, and fricative consonants intact.
    let c_tilt = 1.0 - ((f.high_to_voc_ratio - 0.50) / 0.30).clamp(0.0, 1.0);
    let c_rich = 1.0 - ((f.top1_voc_conc - 0.960) / 0.035).clamp(0.0, 1.0);
    let c_expr =
        (c_form_mod * c_sustained * c_hnr_win * (0.85 + 0.15 * c_f0_mod)).clamp(0.0, 1.0) as f32;
    // Close vowels (/i/, /u/) place F1 near 260..300 Hz (straddling the 300 Hz voc/lowmid split)
    // while carrying a strong upper F2 formant above 1.5 kHz; rescue only clearly voiced vocals.
    let has_upper_formant = f.formants.b_voc[4].max(f.formants.b_voc[5]) > 0.0;
    let c_ratio_eff = if c_expr >= 0.35
        && f.c_hnr >= 0.75
        && has_upper_formant
        && f.c_ratio >= 0.14
        && f.high_to_voc_ratio < 0.12
        && f.bands4[0] < f.bands4[1] - 15.0
    {
        f.c_ratio.max((f.c_ratio * 2.8).min(0.85))
    } else {
        f.c_ratio
    };
    let raw_svad = c_ratio_eff
        * c_tilt
        * c_rich
        * (0.28 * f.c_tonal + 0.34 * f.c_hnr + 0.32 * c_expr + 0.06 * f.c_center)
        * (0.20 + 0.80 * f.c_hnr)
        * (0.03 + 0.97 * c_expr);
    raw_svad.clamp(0.0, 1.0)
}

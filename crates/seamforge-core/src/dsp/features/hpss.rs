use std::f64::consts::PI;

use crate::dsp::math::parabolic_offset;
use crate::dsp::types::{NUM_BANDS, NUM_MELS, NUM_MFCC, SILENCE_FLOOR_DB};
use crate::par::prelude::*;

pub(super) const HPSS_BINS: usize = 216;
pub(super) const HPSS_BASE_HZ: f64 = 55.0;
const HPSS_BINS_PER_OCTAVE: usize = 36;
const HPSS_BINS_PER_SEMITONE: f64 = 3.0;
const CENS_H2_BIN_OFFSET: usize = HPSS_BINS_PER_OCTAVE;
const CENS_H3_BIN_OFFSET: usize = 57;
const CENS_THRESHOLDS: [f32; 4] = [0.05, 0.10, 0.20, 0.40];

pub(super) fn band_spectral_contrast_range(
    pwr: &[f64],
    norm: f64,
    k_lo: usize,
    k_hi: usize,
    mag_buf: &mut Vec<f64>,
) -> f32 {
    mag_buf.clear();
    let scale = 2.0 * norm;
    mag_buf.extend(pwr[k_lo..k_hi].iter().map(|&p| (p * scale).sqrt()));
    let kb = mag_buf.len();
    if kb == 0 {
        return 0.0;
    }
    mag_buf.sort_by(|a, b| a.total_cmp(b));
    let n_q = ((0.20 * kb as f64).round() as usize).max(1).min(kb);
    let valley: f64 = mag_buf[..n_q].iter().sum::<f64>() / n_q as f64;
    let peak: f64 = mag_buf[kb - n_q..].iter().sum::<f64>() / n_q as f64;
    ((peak + 1e-8).log10() - (valley + 1e-8).log10()).max(0.0) as f32
}

pub(super) fn compute_log_band_edges(sr: f64, frame_size: usize) -> [f64; NUM_BANDS + 1] {
    let min_f = (sr / frame_size as f64).max(40.0);
    let max_f = (sr * 0.48).min(12_000.0).max(min_f * 2.0);
    let ratio = max_f / min_f;
    let mut edges = [0.0f64; NUM_BANDS + 1];
    for (i, edge) in edges.iter_mut().enumerate() {
        *edge = min_f * ratio.powf(i as f64 / NUM_BANDS as f64);
    }
    edges
}

pub(super) fn hz_to_mel(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

pub(super) fn mel_to_hz(mel: f64) -> f64 {
    700.0 * (10.0f64.powf(mel / 2595.0) - 1.0)
}

pub(super) fn build_mel_filterbank(sr: f64, frame_size: usize) -> Vec<Vec<(usize, f64)>> {
    let half = frame_size / 2 + 1;
    let f_min = 20.0;
    let f_max = (0.48 * sr).clamp(f_min * 4.0, 16_000.0);
    let mel_min = hz_to_mel(f_min);
    let mel_max = hz_to_mel(f_max);
    let mut pts_hz = Vec::with_capacity(NUM_MELS + 2);
    for i in 0..=NUM_MELS + 1 {
        let m = mel_min + (mel_max - mel_min) * (i as f64 / (NUM_MELS + 1) as f64);
        pts_hz.push(mel_to_hz(m));
    }

    let bin_hz = sr / frame_size as f64;
    let mut filters = Vec::with_capacity(NUM_MELS);
    for m in 0..NUM_MELS {
        let f_l = pts_hz[m];
        let f_c = pts_hz[m + 1];
        let f_r = pts_hz[m + 2];
        let area_norm = 2.0 / (f_r - f_l).max(1.0);
        let mut weights = Vec::new();
        for k in 1..half {
            let f = k as f64 * bin_hz;
            if f > f_l && f < f_r {
                let w = if f <= f_c {
                    (f - f_l) / (f_c - f_l).max(1e-6)
                } else {
                    (f_r - f) / (f_r - f_c).max(1e-6)
                };
                if w > 0.0 {
                    weights.push((k, w * area_norm));
                }
            }
        }
        if weights.is_empty() {
            let k_near = ((f_c / bin_hz).round() as usize).clamp(1, half - 1);
            weights.push((k_near, area_norm));
        }
        filters.push(weights);
    }
    filters
}

pub(super) fn build_dct_matrix() -> Vec<[f64; NUM_MELS]> {
    let scale = (2.0 / NUM_MELS as f64).sqrt();
    let mut mat = Vec::with_capacity(NUM_MFCC);
    for c in 0..NUM_MFCC {
        let mut row = [0.0f64; NUM_MELS];
        for (m, cell) in row.iter_mut().enumerate() {
            *cell = scale * (PI * c as f64 * (m as f64 + 0.5) / NUM_MELS as f64).cos();
        }
        mat.push(row);
    }
    mat
}

pub(super) struct HpssProjBin {
    pub(super) use_long: bool,
    pub(super) weights: Vec<(usize, f64)>,
}

pub(super) fn build_hpss_projection(
    sr: f64,
    frame_main: usize,
    frame_long: usize,
) -> Vec<HpssProjBin> {
    let half_main = frame_main / 2 + 1;
    let half_long = frame_long / 2 + 1;
    let oct_bins = HPSS_BINS_PER_OCTAVE as f64;
    let mut out = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_c = HPSS_BASE_HZ * 2.0f64.powf(m as f64 / oct_bins);
        let f_l = HPSS_BASE_HZ * 2.0f64.powf((m as f64 - 1.0) / oct_bins);
        let f_r = HPSS_BASE_HZ * 2.0f64.powf((m as f64 + 1.0) / oct_bins);
        let use_long = f_c < 880.0;
        let (n_fft, half) = if use_long {
            (frame_long, half_long)
        } else {
            (frame_main, half_main)
        };
        let bin_hz = sr / n_fft as f64;
        let half_span = ((f_r - f_l) * 0.5).max(bin_hz);
        let lo = f_c - half_span;
        let hi = f_c + half_span;
        let mut weights = Vec::new();
        let mut w_sum = 0.0f64;
        for k in 1..half {
            let f = k as f64 * bin_hz;
            if f >= lo && f <= hi {
                let w = (1.0 - (f - f_c).abs() / half_span).max(0.0);
                if w > 0.0 {
                    weights.push((k, w));
                    w_sum += w;
                }
            }
        }
        if w_sum > 1e-12 {
            for (_, w) in &mut weights {
                *w /= w_sum;
            }
        } else {
            let k_near = ((f_c / bin_hz).round() as usize).clamp(1, half - 1);
            weights.push((k_near, 1.0));
        }
        out.push(HpssProjBin { use_long, weights });
    }
    out
}

pub(super) fn make_odd(v: usize) -> usize {
    if v.is_multiple_of(2) { v + 1 } else { v }
}

#[inline]
pub(super) fn median_stack(buf: &mut [f32]) -> f32 {
    let mid = buf.len() / 2;
    // HPSS magnitudes are finite and non-negative, where IEEE-754 bit order matches f32 order.
    let (_, val, _) = buf.select_nth_unstable_by(mid, |a, b| a.to_bits().cmp(&b.to_bits()));
    *val
}

pub(super) fn compute_hpss_harmonic(
    s_harm: &[f32],
    num_frames: usize,
    l_h: usize,
    l_p: usize,
) -> Vec<f32> {
    if num_frames == 0 {
        return Vec::new();
    }
    let h_half = l_h / 2;
    let p_half = l_p / 2;
    debug_assert!(l_h <= 32 && l_p <= 32);

    // Flat column-major median buffer [m * num_frames + t] for sequential writes in pass 1.
    let mut h_med = vec![0.0f32; HPSS_BINS * num_frames];
    h_med
        .par_chunks_mut(num_frames)
        .enumerate()
        .for_each(|(m, col)| {
            let mut win = [0.0f32; 32];
            let slice = &mut win[..l_h];
            for t in 0..num_frames {
                if t >= h_half && t + h_half < num_frames {
                    let t0 = t - h_half;
                    for j in 0..l_h {
                        slice[j] = s_harm[(t0 + j) * HPSS_BINS + m];
                    }
                } else {
                    for (j, slot) in slice.iter_mut().enumerate() {
                        let tt = (t as isize + j as isize - h_half as isize)
                            .clamp(0, num_frames as isize - 1)
                            as usize;
                        *slot = s_harm[tt * HPSS_BINS + m];
                    }
                }
                col[t] = median_stack(slice);
            }
        });

    let mut out = vec![0.0f32; num_frames * HPSS_BINS];
    out.par_chunks_mut(HPSS_BINS)
        .enumerate()
        .for_each(|(t, row)| {
            let mut p_win = [0.0f32; 32];
            let slice = &mut p_win[..l_p];
            let base = t * HPSS_BINS;
            let src_row = &s_harm[base..base + HPSS_BINS];
            for m in 0..HPSS_BINS {
                if m >= p_half && m + p_half < HPSS_BINS {
                    slice.copy_from_slice(&src_row[m - p_half..m - p_half + l_p]);
                } else {
                    for (j, slot) in slice.iter_mut().enumerate() {
                        let mm = (m as isize + j as isize - p_half as isize)
                            .clamp(0, HPSS_BINS as isize - 1)
                            as usize;
                        *slot = src_row[mm];
                    }
                }
                let p_m = median_stack(slice);
                let h_m = h_med[m * num_frames + t];
                let h2 = (h_m as f64) * (h_m as f64);
                let p2 = (p_m as f64) * (p_m as f64);
                let mask = h2 / (h2 + p2 + 1e-12);
                row[m] = (mask * src_row[m] as f64) as f32;
            }
        });

    out
}

pub(super) fn estimate_global_tuning(hist: &[f64; 25]) -> (f32, f64) {
    let total: f64 = hist.iter().sum();
    if total <= 1e-12 {
        return (0.0, 0.0);
    }
    let mut smooth = [0.0f64; 25];
    for b in 0..25 {
        smooth[b] = 0.25 * hist[(b + 24) % 25] + 0.50 * hist[b] + 0.25 * hist[(b + 1) % 25];
    }
    let mut b_star = 0usize;
    let mut best_val = f64::NEG_INFINITY;
    for (b, &v) in smooth.iter().enumerate() {
        if v > best_val {
            best_val = v;
            b_star = b;
        }
    }
    let delta_bin = parabolic_offset(
        smooth[(b_star + 24) % 25],
        smooth[b_star],
        smooth[(b_star + 1) % 25],
        1e-15,
    );
    let raw_cents = -48.0 + 4.0 * (b_star as f64 + delta_bin);
    let cents = ((raw_cents + 50.0).rem_euclid(100.0) - 50.0).clamp(-50.0, 50.0);
    (cents as f32, cents / 100.0)
}

// Folds fundamental h1 (+0), octave h2 (+36 bins = 2*f0), and fifth h3 (+57 bins ~= 3*f0)
// into tuning-compensated pitch classes (A=9 at m=0), then applies CENS L1 quantization and Hann smoothing.
pub(super) fn compute_cens_chroma(
    h: &[f32],
    rms_db: &[f32],
    num_frames: usize,
    delta_st: f64,
    frames_per_sec: f64,
) -> Vec<[f32; 12]> {
    if num_frames == 0 {
        return Vec::new();
    }

    let oct_bins = HPSS_BINS_PER_OCTAVE as f64;
    let mut bin_weights: Vec<(usize, f64)> = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_m = HPSS_BASE_HZ * 2.0f64.powf(m as f64 / oct_bins);
        let p_m = m as f64 / HPSS_BINS_PER_SEMITONE - delta_st;
        let s_m = p_m.round();
        let pc = ((s_m as i32) + 9).rem_euclid(12) as usize;
        let g = (-0.5 * ((p_m - s_m) / 0.35).powi(2)).exp();
        let rolloff = (1200.0 / f_m).powf(0.65).min(1.0);
        bin_weights.push((pc, g * rolloff));
    }

    let mut quantized = vec![[0.0f32; 12]; num_frames];
    for t in 0..num_frames {
        if rms_db[t] < SILENCE_FLOOR_DB {
            continue;
        }
        let row = &h[t * HPSS_BINS..(t + 1) * HPSS_BINS];
        let mut raw = [0.0f64; 12];
        for m in 0..HPSS_BINS {
            let h1 = row[m] as f64;
            let h2 = if m + CENS_H2_BIN_OFFSET < HPSS_BINS {
                0.35 * row[m + CENS_H2_BIN_OFFSET] as f64
            } else {
                0.0
            };
            let h3 = if m + CENS_H3_BIN_OFFSET < HPSS_BINS {
                0.15 * row[m + CENS_H3_BIN_OFFSET] as f64
            } else {
                0.0
            };
            let (pc, w) = bin_weights[m];
            raw[pc] += (h1 + h2 + h3) * w;
        }
        let l1: f64 = raw.iter().sum();
        if l1 <= 1e-9 {
            continue;
        }
        for c in 0..12 {
            let v = (raw[c] / l1) as f32;
            let mut q = 0.0f32;
            for &th in &CENS_THRESHOLDS {
                if v > th {
                    q += 1.0;
                }
            }
            quantized[t][c] = q;
        }
    }

    let win_len = make_odd((0.40 * frames_per_sec).round() as usize).clamp(15, 45);
    let half = win_len / 2;
    let hann: Vec<f64> = (0..win_len)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (win_len - 1).max(1) as f64).cos())
        .collect();

    let mut out = vec![[0.0f32; 12]; num_frames];
    for t in 0..num_frames {
        let mut acc = [0.0f64; 12];
        for (j, &w) in hann.iter().enumerate() {
            let tt = (t as isize + j as isize - half as isize).clamp(0, num_frames as isize - 1)
                as usize;
            for c in 0..12 {
                acc[c] += quantized[tt][c] as f64 * w;
            }
        }
        let norm = acc.iter().map(|v| v * v).sum::<f64>().sqrt();
        if norm > 1e-12 {
            for c in 0..12 {
                out[t][c] = (acc[c] / norm) as f32;
            }
        }
    }
    out
}

pub(crate) fn chroma_cosine(a: &[f32; 12], b: &[f32; 12]) -> f64 {
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for i in 0..12 {
        let va = a[i] as f64;
        let vb = b[i] as f64;
        dot += va * vb;
        na += va * va;
        nb += vb * vb;
    }
    if na <= 1e-12 && nb <= 1e-12 {
        return 1.0;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    (dot / (na * nb).sqrt()).clamp(0.0, 1.0)
}

use std::f64::consts::PI;

use super::filterbank::{HPSS_BASE_HZ, HPSS_BINS, HPSS_BINS_PER_OCTAVE};
use crate::dsp::math::parabolic_offset;
use crate::dsp::types::SILENCE_FLOOR_DB;
use crate::par::prelude::*;

const HPSS_BINS_PER_SEMITONE: f64 = 3.0;
const CENS_H2_BIN_OFFSET: usize = HPSS_BINS_PER_OCTAVE;
const CENS_H3_BIN_OFFSET: usize = 57;
const CENS_THRESHOLDS: [f32; 4] = [0.05, 0.10, 0.20, 0.40];

pub(super) fn make_odd(v: usize) -> usize {
    if v.is_multiple_of(2) { v + 1 } else { v }
}

// Stack-allocated sorted sliding-window median for non-negative finite f32 magnitudes
// (where IEEE-754 u32 bit order matches f32 order exactly).
struct SlidingMedian {
    buf: [u32; 32],
    len: usize,
    half: usize,
}

impl SlidingMedian {
    #[inline]
    fn init(len: usize, mut sample_at: impl FnMut(usize) -> f32) -> Self {
        let len = len.clamp(1, 32);
        let mut buf = [0u32; 32];
        for (j, slot) in buf[..len].iter_mut().enumerate() {
            *slot = sample_at(j).to_bits();
        }
        buf[..len].sort_unstable();
        Self {
            buf,
            len,
            half: len / 2,
        }
    }

    #[inline]
    fn replace(&mut self, old_v: f32, new_v: f32) {
        let old_b = old_v.to_bits();
        let new_b = new_v.to_bits();
        if old_b == new_b {
            return;
        }
        let slice = &mut self.buf[..self.len];
        let mut pos = slice.partition_point(|&v| v < old_b).min(self.len - 1);
        if new_b > old_b {
            while pos + 1 < self.len && slice[pos + 1] < new_b {
                slice[pos] = slice[pos + 1];
                pos += 1;
            }
            slice[pos] = new_b;
        } else {
            while pos > 0 && slice[pos - 1] > new_b {
                slice[pos] = slice[pos - 1];
                pos -= 1;
            }
            slice[pos] = new_b;
        }
    }

    #[inline]
    fn median(&self) -> f32 {
        f32::from_bits(self.buf[self.half])
    }
}

pub(super) fn compute_hpss_harmonic(
    s_harm: &[f32],
    num_frames: usize,
    l_h: usize,
    l_p: usize,
) -> Vec<f32> {
    if num_frames == 0 || s_harm.len() < num_frames.saturating_mul(HPSS_BINS) {
        return Vec::new();
    }
    let l_h = l_h.clamp(1, 32);
    let l_p = l_p.clamp(1, 32);
    let h_half = l_h / 2;
    let h_right = (l_h - 1 - h_half) as isize;
    let p_half = l_p / 2;
    let p_right = (l_p - 1 - p_half) as isize;
    let last_t = (num_frames - 1) as isize;
    let last_m = (HPSS_BINS - 1) as isize;

    // Flat column-major median buffer [m * num_frames + t] for sequential writes in pass 1.
    let mut h_med = vec![0.0f32; HPSS_BINS * num_frames];
    h_med
        .par_chunks_mut(num_frames)
        .enumerate()
        .for_each(|(m, col)| {
            let mut sm = SlidingMedian::init(l_h, |j| {
                let tt = (j as isize - h_half as isize).clamp(0, last_t) as usize;
                s_harm[tt * HPSS_BINS + m]
            });
            col[0] = sm.median();
            for (t, dst) in col[..num_frames].iter_mut().enumerate().skip(1) {
                let old_t = (t as isize - 1 - h_half as isize).clamp(0, last_t) as usize;
                let new_t = (t as isize + h_right).clamp(0, last_t) as usize;
                sm.replace(s_harm[old_t * HPSS_BINS + m], s_harm[new_t * HPSS_BINS + m]);
                *dst = sm.median();
            }
        });

    const TILE_FRAMES: usize = 16;
    let mut out = vec![0.0f32; num_frames * HPSS_BINS];
    out.par_chunks_mut(TILE_FRAMES * HPSS_BINS)
        .enumerate()
        .for_each(|(blk_idx, out_blk)| {
            let t0 = blk_idx * TILE_FRAMES;
            let blk_frames = out_blk.len() / HPSS_BINS;
            let mut h_tile = [0.0f32; TILE_FRAMES * HPSS_BINS];
            for m in 0..HPSS_BINS {
                let h_src = &h_med[m * num_frames + t0..m * num_frames + t0 + blk_frames];
                for (dt, &hv) in h_src.iter().enumerate() {
                    h_tile[dt * HPSS_BINS + m] = hv;
                }
            }
            for dt in 0..blk_frames {
                let t = t0 + dt;
                let src_row = &s_harm[t * HPSS_BINS..(t + 1) * HPSS_BINS];
                let h_row = &h_tile[dt * HPSS_BINS..(dt + 1) * HPSS_BINS];
                let dst_row = &mut out_blk[dt * HPSS_BINS..(dt + 1) * HPSS_BINS];

                let mut sm = SlidingMedian::init(l_p, |j| {
                    let mm = (j as isize - p_half as isize).clamp(0, last_m) as usize;
                    src_row[mm]
                });
                for m in 0..HPSS_BINS {
                    if m > 0 {
                        let old_m = (m as isize - 1 - p_half as isize).clamp(0, last_m) as usize;
                        let new_m = (m as isize + p_right).clamp(0, last_m) as usize;
                        sm.replace(src_row[old_m], src_row[new_m]);
                    }
                    let p_m = sm.median();
                    let h_m = h_row[m];
                    let h2 = (h_m as f64) * (h_m as f64);
                    let p2 = (p_m as f64) * (p_m as f64);
                    let mask = h2 / (h2 + p2 + 1e-12);
                    dst_row[m] = (mask * src_row[m] as f64) as f32;
                }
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

    let quantized: Vec<[f32; 12]> = (0..num_frames)
        .into_par_iter()
        .map(|t| {
            let mut q_frame = [0.0f32; 12];
            if rms_db[t] < SILENCE_FLOOR_DB {
                return q_frame;
            }
            let row = &h[t * HPSS_BINS..(t + 1) * HPSS_BINS];
            let mut raw = [0.0f64; 12];
            for (m, &(pc, w)) in bin_weights.iter().enumerate() {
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
                raw[pc] += (h1 + h2 + h3) * w;
            }
            let l1: f64 = raw.iter().sum();
            if l1 <= 1e-9 {
                return q_frame;
            }
            for (dst, &rc) in q_frame.iter_mut().zip(&raw) {
                let v = (rc / l1) as f32;
                let mut q = 0.0f32;
                for &th in &CENS_THRESHOLDS {
                    if v > th {
                        q += 1.0;
                    }
                }
                *dst = q;
            }
            q_frame
        })
        .collect();

    let win_len = make_odd((0.40 * frames_per_sec).round() as usize).clamp(15, 45);
    let half = win_len / 2;
    let hann: Vec<f64> = (0..win_len)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (win_len - 1).max(1) as f64).cos())
        .collect();

    let last_t = (num_frames - 1) as isize;
    (0..num_frames)
        .into_par_iter()
        .map(|t| {
            let mut acc = [0.0f64; 12];
            for (j, &w) in hann.iter().enumerate() {
                let tt = (t as isize + j as isize - half as isize).clamp(0, last_t) as usize;
                for (acc_c, &q_c) in acc.iter_mut().zip(&quantized[tt]) {
                    *acc_c += q_c as f64 * w;
                }
            }
            let norm = acc.iter().map(|v| v * v).sum::<f64>().sqrt();
            let mut out_frame = [0.0f32; 12];
            if norm > 1e-12 {
                for (dst, &a) in out_frame.iter_mut().zip(&acc) {
                    *dst = (a / norm) as f32;
                }
            }
            out_frame
        })
        .collect()
}

pub(crate) fn chroma_cosine(a: &[f32; 12], b: &[f32; 12]) -> f64 {
    let (mut dot0, mut dot1, mut dot2, mut dot3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut na0, mut na1, mut na2, mut na3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut nb0, mut nb1, mut nb2, mut nb3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (a_chunks, _) = a.as_chunks::<4>();
    let (b_chunks, _) = b.as_chunks::<4>();
    for (ca, cb) in a_chunks.iter().zip(b_chunks.iter()) {
        let (a0, a1, a2, a3) = (ca[0] as f64, ca[1] as f64, ca[2] as f64, ca[3] as f64);
        let (b0, b1, b2, b3) = (cb[0] as f64, cb[1] as f64, cb[2] as f64, cb[3] as f64);
        dot0 += a0 * b0;
        dot1 += a1 * b1;
        dot2 += a2 * b2;
        dot3 += a3 * b3;
        na0 += a0 * a0;
        na1 += a1 * a1;
        na2 += a2 * a2;
        na3 += a3 * a3;
        nb0 += b0 * b0;
        nb1 += b1 * b1;
        nb2 += b2 * b2;
        nb3 += b3 * b3;
    }
    let dot = (dot0 + dot1) + (dot2 + dot3);
    let na = (na0 + na1) + (na2 + na3);
    let nb = (nb0 + nb1) + (nb2 + nb3);
    if na <= 1e-12 && nb <= 1e-12 {
        return 1.0;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    (dot / (na * nb).sqrt()).clamp(0.0, 1.0)
}

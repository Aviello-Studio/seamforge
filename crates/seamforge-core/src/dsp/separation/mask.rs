use std::sync::atomic::{AtomicBool, Ordering};

use crate::dsp::math::{check_cancelled, quantile_in_place};
use crate::error::AppError;
use crate::par::prelude::*;

use super::{EPS, REPET_EMBED_BANDS, StftConfig};

const HPSS_TIME_LEN: usize = 17;
const HPSS_FREQ_LEN: usize = 17;
const REPET_TOP_K: usize = 7;
const REPET_MIN_SEP_SEC: f64 = 1.5;
const SUB_BASS_LOCK_HZ: f64 = 160.0;
const SUB_BASS_TRANS_HZ: f64 = 200.0;

struct SlidingMedian {
    buf: [u32; 32],
    len: usize,
    half: usize,
}

impl SlidingMedian {
    fn init(len: usize, mut sample_at: impl FnMut(usize) -> f32) -> Self {
        let len = len.clamp(1, 32);
        let mut buf = [0u32; 32];
        for (j, slot) in buf[..len].iter_mut().enumerate() {
            *slot = sample_at(j).max(0.0).to_bits();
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
        let old_b = old_v.max(0.0).to_bits();
        let new_b = new_v.max(0.0).to_bits();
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
        } else {
            while pos > 0 && slice[pos - 1] > new_b {
                slice[pos] = slice[pos - 1];
                pos -= 1;
            }
        }
        slice[pos] = new_b;
    }

    #[inline]
    fn median(&self) -> f32 {
        f32::from_bits(self.buf[self.half])
    }
}

pub(super) fn compute_hpss_harmonic(
    mag: &[f32],
    num_frames: usize,
    num_bins: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, AppError> {
    let h_med = horizontal_time_median(mag, num_frames, num_bins);
    check_cancelled(cancel)?;
    let harm = vertical_freq_harmonic(mag, &h_med, num_frames, num_bins, cancel)?;
    drop(h_med);
    Ok(harm)
}

fn horizontal_time_median(mag: &[f32], num_frames: usize, num_bins: usize) -> Vec<f32> {
    let h_half = (HPSS_TIME_LEN / 2) as isize;
    let last_t = (num_frames.saturating_sub(1)) as isize;
    let mut h_med = vec![0.0f32; num_bins * num_frames];
    h_med
        .par_chunks_mut(num_frames)
        .enumerate()
        .for_each(|(k, col)| {
            let mut sm = SlidingMedian::init(HPSS_TIME_LEN, |j| {
                let tt = (j as isize - h_half).clamp(0, last_t) as usize;
                mag[tt * num_bins + k]
            });
            col[0] = sm.median();
            for (t, dst) in col.iter_mut().enumerate().skip(1) {
                let old_t = (t as isize - 1 - h_half).clamp(0, last_t) as usize;
                let new_t = (t as isize + h_half).clamp(0, last_t) as usize;
                sm.replace(mag[old_t * num_bins + k], mag[new_t * num_bins + k]);
                *dst = sm.median();
            }
        });
    h_med
}

fn vertical_freq_harmonic(
    mag: &[f32],
    h_med: &[f32],
    num_frames: usize,
    num_bins: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, AppError> {
    let p_half = (HPSS_FREQ_LEN / 2) as isize;
    let last_k = (num_bins.saturating_sub(1)) as isize;
    let mut harm = vec![0.0f32; num_frames * num_bins];
    let cancelled = AtomicBool::new(false);

    harm.par_chunks_mut(num_bins)
        .enumerate()
        .for_each(|(t, h_row)| {
            if (t & 31 == 0 && cancel.load(Ordering::Relaxed)) || cancelled.load(Ordering::Relaxed)
            {
                cancelled.store(true, Ordering::Relaxed);
                return;
            }
            let row = &mag[t * num_bins..(t + 1) * num_bins];
            let mut sm = SlidingMedian::init(HPSS_FREQ_LEN, |j| {
                let kk = (j as isize - p_half).clamp(0, last_k) as usize;
                row[kk]
            });
            for (k, dst) in h_row.iter_mut().enumerate() {
                if k > 0 {
                    let old_k = (k as isize - 1 - p_half).clamp(0, last_k) as usize;
                    let new_k = (k as isize + p_half).clamp(0, last_k) as usize;
                    sm.replace(row[old_k], row[new_k]);
                }
                let hv = h_med[k * num_frames + t];
                let pv = sm.median();
                let h_sq = hv * hv;
                *dst = row[k] * (h_sq / (h_sq + pv * pv + EPS));
            }
        });

    if cancelled.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }
    Ok(harm)
}

/// Transforms `mono_mag_to_mask` in-place from mono STFT magnitudes into the soft Wiener
/// repeating-background mask `M_bg` (with percussive energy derived as `(mono - harm).max(0)`).
pub(super) fn compute_repet_wiener_mask_in_place(
    mono_mag_to_mask: &mut [f32],
    harm_mag: &[f32],
    embeds: &[[f32; REPET_EMBED_BANDS]],
    cfg: &StftConfig,
    cancel: &AtomicBool,
) -> Result<(), AppError> {
    let fps = cfg.sample_rate as f64 / cfg.hop as f64;
    let desired_sep = (REPET_MIN_SEP_SEC * fps).round() as usize;
    let min_sep = desired_sep
        .min((cfg.num_frames as f64 * 0.25).floor() as usize)
        .max(1);
    let cand_step = cfg.num_frames.div_ceil(1024).max(1);
    let bin_hz = cfg.sample_rate as f64 / cfg.n_fft as f64;
    let cancelled = AtomicBool::new(false);

    mono_mag_to_mask
        .par_chunks_mut(cfg.num_bins)
        .enumerate()
        .map_init(
            || Vec::with_capacity(REPET_TOP_K),
            |med_buf, (t, row)| {
                if (t & 31 == 0 && cancel.load(Ordering::Relaxed))
                    || cancelled.load(Ordering::Relaxed)
                {
                    cancelled.store(true, Ordering::Relaxed);
                    return;
                }
                let neighbors = find_nonlocal_neighbors(embeds, t, min_sep, cand_step);
                fill_frame_bg_mask(harm_mag, &neighbors, t, bin_hz, med_buf, row);
            },
        )
        .for_each(|()| {});

    if cancelled.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }
    Ok(())
}

fn fill_frame_bg_mask(
    harm_mag: &[f32],
    neighbors: &[usize],
    t: usize,
    bin_hz: f64,
    med_buf: &mut Vec<f32>,
    row: &mut [f32],
) {
    let num_bins = row.len();
    let row_off = t * num_bins;
    for (k, slot) in row.iter_mut().enumerate() {
        let freq = k as f64 * bin_hz;
        if freq <= SUB_BASS_LOCK_HZ {
            *slot = 1.0;
            continue;
        }
        let h = harm_mag[row_off + k];
        let p = (*slot - h).max(0.0);
        let w = repeating_median(harm_mag, neighbors, num_bins, k, h, med_buf);
        let h_bg = h.min(w);
        let h_fg = (h - w).max(0.0);
        let bg_e = h_bg * h_bg + p * p;
        let raw_bg = bg_e / (bg_e + h_fg * h_fg + EPS);
        *slot = apply_sub_bass_transition(raw_bg, freq);
    }
}

fn repeating_median(
    harm_mag: &[f32],
    neighbors: &[usize],
    num_bins: usize,
    k: usize,
    fallback: f32,
    med_buf: &mut Vec<f32>,
) -> f32 {
    if neighbors.is_empty() {
        return fallback;
    }
    med_buf.clear();
    for &nb in neighbors {
        med_buf.push(harm_mag[nb * num_bins + k]);
    }
    quantile_in_place(med_buf, 0.5).unwrap_or(fallback)
}

fn find_nonlocal_neighbors(
    embeds: &[[f32; REPET_EMBED_BANDS]],
    t: usize,
    min_sep: usize,
    step: usize,
) -> Vec<usize> {
    let mut best: Vec<(f32, usize)> = Vec::with_capacity(REPET_TOP_K + 1);
    let cur = &embeds[t];
    let mut j = 0usize;
    while j < embeds.len() {
        if t.abs_diff(j) >= min_sep {
            insert_top_k(&mut best, dot_embed(cur, &embeds[j]), j);
        }
        j += step;
    }
    best.into_iter().map(|(_, idx)| idx).collect()
}

fn insert_top_k(best: &mut Vec<(f32, usize)>, sim: f32, idx: usize) {
    if best.len() < REPET_TOP_K {
        best.push((sim, idx));
        return;
    }
    let Some((min_pos, &(min_sim, _))) = best
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.0.total_cmp(&b.1.0))
    else {
        return;
    };
    if sim > min_sim {
        best[min_pos] = (sim, idx);
    }
}

#[inline]
fn dot_embed(a: &[f32; REPET_EMBED_BANDS], b: &[f32; REPET_EMBED_BANDS]) -> f32 {
    let mut acc = 0.0f32;
    for i in 0..REPET_EMBED_BANDS {
        acc += a[i] * b[i];
    }
    acc
}

#[inline]
fn apply_sub_bass_transition(bg_mask: f32, freq: f64) -> f32 {
    if freq <= SUB_BASS_LOCK_HZ {
        1.0
    } else if freq < SUB_BASS_TRANS_HZ {
        let alpha = ((freq - SUB_BASS_LOCK_HZ) / (SUB_BASS_TRANS_HZ - SUB_BASS_LOCK_HZ)) as f32;
        1.0 - alpha * (1.0 - bg_mask)
    } else {
        bg_mask
    }
}

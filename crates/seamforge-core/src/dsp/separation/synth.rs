use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rustfft::{Fft, FftPlanner, num_complex::Complex};

use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

use super::{EPS, SeparatedStems, StftConfig, fill_windowed_frame};

const VOCAL_BAND_LO_HZ: f64 = 260.0;
const VOCAL_BAND_HI_HZ: f64 = 3400.0;
const VOCAL_EDGE_LO_HZ: f64 = 200.0;
const VOCAL_EDGE_HI_HZ: f64 = 4200.0;

struct SynthState<'a> {
    cfg: &'a StftConfig,
    vocal_w: Vec<f32>,
    strength: f32,
    fft_fwd: Arc<dyn Fft<f32>>,
    fft_inv: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    ch_spec: Vec<Vec<Complex<f32>>>,
    bg_buf: Vec<Complex<f32>>,
    ld_buf: Vec<Complex<f32>>,
    lead_l: Vec<Complex<f32>>,
    lead_r: Vec<Complex<f32>>,
    inv_n: f32,
}

impl<'a> SynthState<'a> {
    fn new(cfg: &'a StftConfig, num_ch: usize, strength: f32) -> Self {
        let bin_hz = cfg.sample_rate as f64 / cfg.n_fft as f64;
        let vocal_w = (0..cfg.num_bins)
            .map(|k| vocal_band_weight(k as f64 * bin_hz))
            .collect();
        let mut planner = FftPlanner::<f32>::new();
        let fft_fwd = planner.plan_fft_forward(cfg.n_fft);
        let fft_inv = planner.plan_fft_inverse(cfg.n_fft);
        let scratch_len = fft_fwd
            .get_inplace_scratch_len()
            .max(fft_inv.get_inplace_scratch_len());
        let zero = Complex::new(0.0f32, 0.0f32);
        Self {
            cfg,
            vocal_w,
            strength,
            fft_fwd,
            fft_inv,
            scratch: vec![zero; scratch_len],
            ch_spec: vec![vec![zero; cfg.n_fft]; num_ch],
            bg_buf: vec![zero; cfg.n_fft],
            ld_buf: vec![zero; cfg.n_fft],
            lead_l: vec![zero; cfg.num_bins],
            lead_r: vec![zero; cfg.num_bins],
            inv_n: 1.0f32 / cfg.n_fft as f32,
        }
    }

    fn process_stereo(
        &mut self,
        mask_row: &[f32],
        origin: usize,
        backing: &mut [Vec<f32>],
        lead: &mut [Vec<f32>],
    ) {
        for (k, &bg_m) in mask_row.iter().enumerate().take(self.cfg.num_bins) {
            let mid = (self.ch_spec[0][k] + self.ch_spec[1][k]) * 0.5;
            let side = (self.ch_spec[0][k] - self.ch_spec[1][k]) * 0.5;
            let mid_e = mid.norm_sqr();
            let center_ratio = mid_e / (mid_e + side.norm_sqr() + EPS);

            let base_lead = (1.0 - bg_m).clamp(0.0, 1.0);
            let vw = self.vocal_w[k];
            let center_boost = ((center_ratio - 0.6) / 0.4).clamp(0.0, 1.0);
            let side_keep = (center_ratio / 0.5).clamp(0.0, 1.0);

            let boosted_mid = if base_lead > 1e-6 && vw > 0.0 {
                base_lead.powf(1.0 - 0.35 * center_boost * vw)
            } else {
                base_lead
            };
            let m_mid = (boosted_mid * self.strength).clamp(0.0, 1.0);
            let side_scale = 1.0 - vw * (1.0 - 0.25 * side_keep * side_keep);
            let m_side = (base_lead * side_scale * self.strength).clamp(0.0, 1.0);

            let l_mid = mid * m_mid;
            let l_side = side * m_side;
            self.lead_l[k] = l_mid + l_side;
            self.lead_r[k] = l_mid - l_side;
        }

        for ch_idx in 0..2 {
            let ld = if ch_idx == 0 {
                &self.lead_l
            } else {
                &self.lead_r
            };
            fill_hermitian_pair(
                &self.ch_spec[ch_idx],
                ld,
                self.cfg.n_fft,
                &mut self.bg_buf,
                &mut self.ld_buf,
            );
            self.fft_inv
                .process_with_scratch(&mut self.bg_buf, &mut self.scratch);
            self.fft_inv
                .process_with_scratch(&mut self.ld_buf, &mut self.scratch);
            overlap_add(
                &self.bg_buf,
                self.cfg,
                origin,
                self.inv_n,
                &mut backing[ch_idx],
            );
            overlap_add(
                &self.ld_buf,
                self.cfg,
                origin,
                self.inv_n,
                &mut lead[ch_idx],
            );
        }
    }

    fn process_channel(
        &mut self,
        ch_idx: usize,
        mask_row: &[f32],
        origin: usize,
        backing_ch: &mut [f32],
        lead_ch: &mut [f32],
    ) {
        let full = &self.ch_spec[ch_idx];
        let n_fft = self.cfg.n_fft;
        for k in 0..self.cfg.num_bins {
            let m_lead = ((1.0 - mask_row[k]) * self.strength).clamp(0.0, 1.0);
            let ld = full[k] * m_lead;
            let bg = full[k] - ld;
            self.ld_buf[k] = ld;
            self.bg_buf[k] = bg;
            if k > 0 && k < n_fft - k {
                self.ld_buf[n_fft - k] = ld.conj();
                self.bg_buf[n_fft - k] = bg.conj();
            }
        }
        self.fft_inv
            .process_with_scratch(&mut self.bg_buf, &mut self.scratch);
        self.fft_inv
            .process_with_scratch(&mut self.ld_buf, &mut self.scratch);
        overlap_add(&self.bg_buf, self.cfg, origin, self.inv_n, backing_ch);
        overlap_add(&self.ld_buf, self.cfg, origin, self.inv_n, lead_ch);
    }
}

pub(super) fn synthesize_stems(
    channels: &[Vec<f32>],
    bg_mask: &[f32],
    cfg: &StftConfig,
    strength: f32,
    cancel: &AtomicBool,
) -> Result<SeparatedStems, AppError> {
    let num_ch = channels.len();
    let mut st = SynthState::new(cfg, num_ch, strength);
    let mut backing = vec![vec![0.0f32; cfg.total_samples]; num_ch];
    let mut lead = vec![vec![0.0f32; cfg.total_samples]; num_ch];
    let mut norm = vec![0.0f32; cfg.total_samples];

    for t in 0..cfg.num_frames {
        if t & 31 == 0 {
            check_cancelled(cancel)?;
        }
        for (c, ch) in channels.iter().enumerate() {
            fill_windowed_frame(ch, cfg, t, &mut st.ch_spec[c]);
            st.fft_fwd
                .process_with_scratch(&mut st.ch_spec[c], &mut st.scratch);
        }

        let mask_row = &bg_mask[t * cfg.num_bins..(t + 1) * cfg.num_bins];
        let origin = t * cfg.hop;
        accumulate_window_norm(&mut norm, cfg, origin);

        if num_ch == 2 {
            st.process_stereo(mask_row, origin, &mut backing, &mut lead);
        } else {
            for c in 0..num_ch {
                st.process_channel(c, mask_row, origin, &mut backing[c], &mut lead[c]);
            }
        }
    }

    normalize_cola(&mut backing, &mut lead, &norm);
    Ok(SeparatedStems { backing, lead })
}

#[inline]
fn vocal_band_weight(freq: f64) -> f32 {
    if freq <= VOCAL_EDGE_LO_HZ || freq >= VOCAL_EDGE_HI_HZ {
        0.0
    } else if freq < VOCAL_BAND_LO_HZ {
        ((freq - VOCAL_EDGE_LO_HZ) / (VOCAL_BAND_LO_HZ - VOCAL_EDGE_LO_HZ)) as f32
    } else if freq > VOCAL_BAND_HI_HZ {
        ((VOCAL_EDGE_HI_HZ - freq) / (VOCAL_EDGE_HI_HZ - VOCAL_BAND_HI_HZ)) as f32
    } else {
        1.0
    }
}

fn fill_hermitian_pair(
    full: &[Complex<f32>],
    ld: &[Complex<f32>],
    n_fft: usize,
    bg_buf: &mut [Complex<f32>],
    ld_buf: &mut [Complex<f32>],
) {
    for (k, &l) in ld.iter().enumerate() {
        let b = full[k] - l;
        ld_buf[k] = l;
        bg_buf[k] = b;
        if k > 0 && k < n_fft - k {
            ld_buf[n_fft - k] = l.conj();
            bg_buf[n_fft - k] = b.conj();
        }
    }
}

fn accumulate_window_norm(norm: &mut [f32], cfg: &StftConfig, origin: usize) {
    let n_len = norm.len();
    for (n, &w) in cfg.window.iter().enumerate() {
        let v = origin + n;
        if v >= cfg.pad && v - cfg.pad < n_len {
            norm[v - cfg.pad] += w * w;
        }
    }
}

fn overlap_add(
    time_buf: &[Complex<f32>],
    cfg: &StftConfig,
    origin: usize,
    inv_n: f32,
    dst: &mut [f32],
) {
    let n_len = dst.len();
    for (n, (&c, &w)) in time_buf.iter().zip(cfg.window.iter()).enumerate() {
        let v = origin + n;
        if v >= cfg.pad && v - cfg.pad < n_len {
            dst[v - cfg.pad] += c.re * inv_n * w;
        }
    }
}

fn normalize_cola(backing: &mut [Vec<f32>], lead: &mut [Vec<f32>], norm: &[f32]) {
    for (bg_ch, ld_ch) in backing.iter_mut().zip(lead.iter_mut()) {
        for ((b, l), &w) in bg_ch.iter_mut().zip(ld_ch.iter_mut()).zip(norm.iter()) {
            if w > 1e-8 {
                let inv = 1.0 / w;
                *b = finite_or_zero(*b * inv);
                *l = finite_or_zero(*l * inv);
            } else {
                *b = 0.0;
                *l = 0.0;
            }
        }
    }
}

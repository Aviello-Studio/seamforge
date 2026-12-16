use std::f64::consts::PI;

use crate::dsp::types::{NUM_BANDS, NUM_MELS, NUM_MFCC};

pub(super) const HPSS_BINS: usize = 216;
pub(super) const HPSS_BASE_HZ: f64 = 55.0;
pub(super) const HPSS_BINS_PER_OCTAVE: usize = 36;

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
    let n_q = ((0.20 * kb as f64).round() as usize).max(1).min(kb);
    if n_q == kb {
        return 0.0;
    }
    mag_buf.select_nth_unstable_by(n_q - 1, |a, b| a.total_cmp(b));
    let valley: f64 = mag_buf[..n_q].iter().sum::<f64>() / n_q as f64;
    let top_start = kb - n_q;
    if top_start >= n_q {
        mag_buf[n_q..].select_nth_unstable_by(top_start - n_q, |a, b| a.total_cmp(b));
    } else {
        mag_buf.select_nth_unstable_by(top_start, |a, b| a.total_cmp(b));
    }
    let peak: f64 = mag_buf[top_start..].iter().sum::<f64>() / n_q as f64;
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

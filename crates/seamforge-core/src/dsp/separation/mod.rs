mod mask;
mod synth;
#[cfg(test)]
mod tests;

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};

use rustfft::{FftPlanner, num_complex::Complex};

use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::{finite_or_zero, validate_uniform_channels};
use crate::par::prelude::*;

use self::mask::{compute_hpss_harmonic, compute_repet_wiener_mask_in_place};
use self::synth::synthesize_stems;

pub(super) const REPET_EMBED_BANDS: usize = 24;
pub(super) const EPS: f32 = 1e-12;

/// Separated backing (percussive + repeating harmonic + wide sides + sub-bass)
/// and lead (non-repeating center-focused melodic/vocal foreground) stems.
#[derive(Debug, Clone)]
pub struct SeparatedStems {
    pub backing: Vec<Vec<f32>>,
    pub lead: Vec<Vec<f32>>,
}

/// Unified stem input allowing callers to pass raw mixes (separated via pure DSP)
/// or optional pre-separated stems from external sources without refactoring.
#[derive(Debug, Clone, Copy)]
pub struct StemMixInput<'a> {
    pub mix: &'a [Vec<f32>],
    pub sample_rate: u32,
    pub preseparated_backing: Option<&'a [Vec<f32>]>,
    pub preseparated_lead: Option<&'a [Vec<f32>]>,
}

impl<'a> StemMixInput<'a> {
    pub fn from_mix(mix: &'a [Vec<f32>], sample_rate: u32) -> Self {
        Self {
            mix,
            sample_rate,
            preseparated_backing: None,
            preseparated_lead: None,
        }
    }

    pub fn from_stems(
        mix: &'a [Vec<f32>],
        backing: &'a [Vec<f32>],
        lead: &'a [Vec<f32>],
        sample_rate: u32,
    ) -> Self {
        Self {
            mix,
            sample_rate,
            preseparated_backing: Some(backing),
            preseparated_lead: Some(lead),
        }
    }

    pub fn resolve_stems(
        self,
        strength: f32,
        cancel: &AtomicBool,
    ) -> Result<SeparatedStems, AppError> {
        match (self.preseparated_backing, self.preseparated_lead) {
            (Some(backing), Some(lead)) => {
                let bg_frames = validate_uniform_channels(backing)?;
                let ld_frames = validate_uniform_channels(lead)?;
                if backing.is_empty() || bg_frames == 0 || bg_frames != ld_frames {
                    return Err(AppError::InvalidRange(
                        "Pre-separated stems must be non-empty and match in frame count"
                            .to_string(),
                    ));
                }
                if backing.len() != lead.len() {
                    return Err(AppError::InvalidRange(
                        "Pre-separated stems must have identical channel counts".to_string(),
                    ));
                }
                check_cancelled(cancel)?;
                Ok(SeparatedStems {
                    backing: sanitize_channels(backing),
                    lead: sanitize_channels(lead),
                })
            }
            (Some(_), None) | (None, Some(_)) => Err(AppError::InvalidRange(
                "Both pre-separated backing and lead stems must be provided together".to_string(),
            )),
            (None, None) => separate_backing_and_lead(self.mix, self.sample_rate, strength, cancel),
        }
    }
}

/// Pure-DSP spectral role separation combining HPSS (2D median), REPET-SIM
/// non-local repeating background modeling, and Mid/Side vocal-band refinement.
/// Guarantees energy-preserving complementarity (`backing + lead ~= original`).
pub fn separate_backing_and_lead(
    channels: &[Vec<f32>],
    sample_rate: u32,
    strength: f32,
    cancel: &AtomicBool,
) -> Result<SeparatedStems, AppError> {
    let total_frames = validate_uniform_channels(channels)?;
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    check_cancelled(cancel)?;

    let eff_strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if eff_strength <= 1e-4 {
        return Ok(SeparatedStems {
            backing: sanitize_channels(channels),
            lead: vec![vec![0.0f32; total_frames]; channels.len()],
        });
    }

    let cfg = StftConfig::new(sample_rate, total_frames);
    let (mut mono_mag, embeds) = analyze_mono_spectrogram(channels, &cfg, cancel)?;
    check_cancelled(cancel)?;

    let harm_mag = compute_hpss_harmonic(&mono_mag, cfg.num_frames, cfg.num_bins, cancel)?;
    check_cancelled(cancel)?;

    // Transform `mono_mag` in-place into the Wiener background mask to keep peak RAM low.
    compute_repet_wiener_mask_in_place(&mut mono_mag, &harm_mag, &embeds, &cfg, cancel)?;
    drop(harm_mag);
    drop(embeds);
    check_cancelled(cancel)?;

    synthesize_stems(channels, &mono_mag, &cfg, eff_strength, cancel)
}

pub(super) struct StftConfig {
    pub(super) sample_rate: u32,
    pub(super) n_fft: usize,
    pub(super) hop: usize,
    pub(super) pad: usize,
    pub(super) num_bins: usize,
    pub(super) num_frames: usize,
    pub(super) total_samples: usize,
    pub(super) window: Vec<f32>,
}

impl StftConfig {
    fn new(sample_rate: u32, total_samples: usize) -> Self {
        let n_fft = if sample_rate <= 48_000 {
            2048
        } else if sample_rate <= 96_000 {
            4096
        } else {
            8192
        };
        let hop = n_fft / 4;
        let pad = n_fft - hop;
        let num_bins = n_fft / 2 + 1;
        let num_frames = (total_samples + pad).div_ceil(hop) + 1;
        let window = (0..n_fft)
            .map(|n| (0.5 - 0.5 * (TAU * n as f64 / n_fft as f64).cos()) as f32)
            .collect();
        Self {
            sample_rate,
            n_fft,
            hop,
            pad,
            num_bins,
            num_frames,
            total_samples,
            window,
        }
    }
}

fn sanitize_channels(channels: &[Vec<f32>]) -> Vec<Vec<f32>> {
    channels
        .iter()
        .map(|ch| ch.iter().copied().map(finite_or_zero).collect())
        .collect()
}

fn analyze_mono_spectrogram(
    channels: &[Vec<f32>],
    cfg: &StftConfig,
    cancel: &AtomicBool,
) -> Result<(Vec<f32>, Vec<[f32; REPET_EMBED_BANDS]>), AppError> {
    let inv_ch = 1.0f32 / channels.len() as f32;
    let mut mono = vec![0.0f32; cfg.total_samples];
    for ch in channels {
        for (dst, &s) in mono.iter_mut().zip(ch.iter()) {
            *dst += finite_or_zero(s) * inv_ch;
        }
    }

    let band_edges = log_band_edges(cfg.num_bins, REPET_EMBED_BANDS);
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(cfg.n_fft);
    let scratch_len = fft.get_inplace_scratch_len();
    let mut mag = vec![0.0f32; cfg.num_frames * cfg.num_bins];
    let cancelled = AtomicBool::new(false);

    let embeds: Vec<[f32; REPET_EMBED_BANDS]> = mag
        .par_chunks_mut(cfg.num_bins)
        .enumerate()
        .map_init(
            || {
                (
                    vec![Complex::new(0.0f32, 0.0f32); cfg.n_fft],
                    vec![Complex::new(0.0f32, 0.0f32); scratch_len],
                )
            },
            |(buf, scratch), (t, dst_row)| {
                if (t & 31 == 0 && cancel.load(Ordering::Relaxed))
                    || cancelled.load(Ordering::Relaxed)
                {
                    cancelled.store(true, Ordering::Relaxed);
                    return [0.0f32; REPET_EMBED_BANDS];
                }
                fill_windowed_frame(&mono, cfg, t, buf);
                fft.process_with_scratch(buf, scratch);
                for (dst, c) in dst_row.iter_mut().zip(&buf[..cfg.num_bins]) {
                    *dst = c.norm();
                }
                compute_frame_embedding(dst_row, &band_edges)
            },
        )
        .collect();

    if cancelled.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }
    Ok((mag, embeds))
}

pub(super) fn fill_windowed_frame(
    src: &[f32],
    cfg: &StftConfig,
    frame_idx: usize,
    dst: &mut [Complex<f32>],
) {
    let origin = frame_idx * cfg.hop;
    let n_len = src.len();
    for (n, slot) in dst.iter_mut().enumerate() {
        let v = origin + n;
        let sample = if v >= cfg.pad && v - cfg.pad < n_len {
            finite_or_zero(src[v - cfg.pad])
        } else {
            0.0
        };
        *slot = Complex::new(sample * cfg.window[n], 0.0);
    }
}

fn log_band_edges(num_bins: usize, num_bands: usize) -> Vec<usize> {
    let max_bin = num_bins.saturating_sub(1).max(1) as f64;
    let mut edges = Vec::with_capacity(num_bands + 1);
    for b in 0..=num_bands {
        let frac = b as f64 / num_bands as f64;
        edges.push(((max_bin.powf(frac)).round() as usize).min(num_bins));
    }
    edges[0] = 1.min(num_bins);
    edges[num_bands] = num_bins;
    edges
}

fn compute_frame_embedding(mag_row: &[f32], edges: &[usize]) -> [f32; REPET_EMBED_BANDS] {
    let mut emb = [0.0f32; REPET_EMBED_BANDS];
    let mut norm_sq = 0.0f32;
    for b in 0..REPET_EMBED_BANDS {
        let lo = edges[b].min(mag_row.len());
        let hi = edges[b + 1].max(lo + 1).min(mag_row.len());
        let sum: f32 = mag_row[lo..hi].iter().map(|&m| m * m).sum();
        let val = (1.0 + 100.0 * (sum / (hi - lo).max(1) as f32).sqrt()).ln();
        emb[b] = val;
        norm_sq += val * val;
    }
    let inv_norm = if norm_sq > EPS {
        1.0 / norm_sq.sqrt()
    } else {
        0.0
    };
    for v in &mut emb {
        *v *= inv_norm;
    }
    emb
}

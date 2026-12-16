use crate::dsp::features::{NUM_BANDS, NUM_CONTRAST, NUM_MFCC};
use crate::dsp::math::quantile_in_place;
use crate::dsp::types::AnalysisRegime;

pub(super) const MI_BINS: usize = 40;

#[derive(Debug, Clone)]
pub(crate) struct BeatFeature {
    pub beat_frame: usize,
    pub chroma: [f32; 12],
    pub log_bands: [f32; NUM_BANDS],
    pub mfcc: [f32; NUM_MFCC],
    pub delta_mfcc: [f32; NUM_MFCC],
    pub contrast: [f32; NUM_CONTRAST],
    pub rms_db: f32,
    pub sub_bass_db: f32,
    pub centroid: f32,
    pub flatness: f32,
    pub onset: f32,
    pub vocal_level: f32,
    pub vocal_at_boundary: f32,
    pub vocal_prev_tail: f32,
    pub consonant_at_boundary: f32,
}

pub(crate) struct RhythmAnalysis {
    pub bpm: f64,
    pub bpm_confidence: f32,
    pub beats_per_bar: u32,
    pub downbeat_offset: usize,
    pub meter_confidence: f32,
    pub regime: AnalysisRegime,
    pub beat_times: Vec<f64>,
    pub onset_flux: Vec<f64>,
    pub beat_features: Vec<BeatFeature>,
}

pub(super) struct NormalizedOdfs {
    pub(super) mel: Vec<f64>,
    pub(super) complex: Vec<f64>,
    pub(super) low: Vec<f64>,
    pub(super) infogain: Vec<f64>,
    pub(super) drum: Vec<f64>,
    pub(super) hat: Vec<f64>,
    pub(super) mel_int: Vec<f64>,
    pub(super) low_int: Vec<f64>,
    pub(super) onset_flux: Vec<f64>,
    pub(super) low_ms: f64,
    pub(super) drum_ms: f64,
}

pub(super) struct OdfBank<'a> {
    pub(super) mix: &'a [f64],
    pub(super) mel: &'a [f64],
    pub(super) low: &'a [f64],
    pub(super) drum: &'a [f64],
    pub(super) hat: &'a [f64],
}

impl<'a> NormalizedOdfs {
    pub(super) fn as_bank(&'a self) -> OdfBank<'a> {
        OdfBank {
            mix: &self.onset_flux,
            mel: &self.mel,
            low: &self.low,
            drum: &self.drum,
            hat: &self.hat,
        }
    }

    pub(super) fn any_amp_active(&self) -> bool {
        mean_square(&self.mel) > 0.012 || self.low_ms > 0.012 || mean_square(&self.infogain) > 0.012
    }
}

pub(super) struct TempoEstimate {
    pub(super) bpm: f64,
    pub(super) period_frames: f64,
    pub(super) regularity: f64,
    pub(super) conf_peak: f64,
    pub(super) low_acf: Vec<f64>,
}

#[inline]
pub(super) fn db_to_log_energy(db: f32) -> f64 {
    (1.0 + 2000.0 * 10.0f64.powf(db as f64 / 20.0)).ln()
}

#[inline]
pub(super) fn mean_square(vals: &[f64]) -> f64 {
    vals.iter().map(|&v| v * v).sum::<f64>() / vals.len().max(1) as f64
}

#[inline]
pub(super) fn max_in_range(slice: &[f64], lo: usize, hi: usize) -> f64 {
    let hi = hi.min(slice.len());
    if lo >= hi {
        return 0.0;
    }
    slice[lo..hi].iter().copied().fold(0.0f64, f64::max)
}

#[inline]
pub(super) fn slice_median(src: &[f64], buf: &mut Vec<f64>) -> f64 {
    buf.clear();
    buf.extend_from_slice(src);
    quantile_in_place(buf, 0.5).unwrap_or(0.0)
}

pub(super) fn times_to_frames(times: &[f64], fps: f64, n: usize) -> Vec<usize> {
    let last = n.saturating_sub(1);
    times
        .iter()
        .map(|&t| ((t * fps).round() as usize).min(last))
        .collect()
}

pub(super) fn build_uniform_markers(duration: f64) -> Vec<f64> {
    if duration <= 0.1 {
        return Vec::new();
    }
    let step = (duration / 16.0).clamp(0.25, 0.75);
    let mut out = Vec::new();
    let mut t = 0.0f64;
    while t < duration - 0.05 {
        out.push(t);
        t += step;
    }
    if out.len() < 4 && duration >= 0.6 {
        out.clear();
        let s = duration / 4.0;
        for k in 0..4 {
            out.push(k as f64 * s);
        }
    }
    out
}

pub(super) fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn integrate_window(raw: &[f64], win: usize) -> Vec<f64> {
    let n = raw.len();
    if win <= 1 || n == 0 {
        return raw.to_vec();
    }
    let mut pref = vec![0.0f64; n + 1];
    for i in 0..n {
        pref[i + 1] = pref[i] + raw[i];
    }
    let mut out = vec![0.0f64; n];
    for i in 0..n {
        let lo = (i + 1).saturating_sub(win);
        out[i] = pref[i + 1] - pref[lo];
    }
    out
}

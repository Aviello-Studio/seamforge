#[cfg(test)]
mod tests;

use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use super::features::{FrameFeatures, extract_features_with_progress, precondition_audio};
use super::math::check_cancelled;
use super::types::SILENCE_FLOOR_DB;
use crate::error::AppError;
use crate::model::validate_uniform_channels;

const MAJOR_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

const MINOR_NAMES: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

// Temperley (2007) Kostka-Payne key profiles (pitch class 0 = tonic).
const TEMPERLEY_MAJOR: [f64; 12] = [
    0.748, 0.060, 0.488, 0.082, 0.670, 0.460, 0.096, 0.715, 0.104, 0.366, 0.057, 0.400,
];
const TEMPERLEY_MINOR: [f64; 12] = [
    0.712, 0.084, 0.474, 0.618, 0.049, 0.460, 0.105, 0.747, 0.404, 0.067, 0.133, 0.330,
];

// Krumhansl-Schmuckler (1990) probe-tone key profiles (pitch class 0 = tonic).
const KRUMHANSL_MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const KRUMHANSL_MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyMode {
    Major,
    Minor,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicalKey {
    pub tonic: u8,
    pub mode: KeyMode,
    pub label: String,
    pub camelot: String,
    pub confidence: f32,
}

impl MusicalKey {
    pub fn new(tonic: u8, mode: KeyMode, confidence: f32) -> Self {
        let norm_tonic = tonic % 12;
        let safe_conf = if confidence.is_finite() {
            confidence.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            tonic: norm_tonic,
            mode,
            label: format_key_label(norm_tonic, mode),
            camelot: format_camelot(norm_tonic, mode),
            confidence: safe_conf,
        }
    }
}

pub fn format_key_label(tonic: u8, mode: KeyMode) -> String {
    let idx = (tonic % 12) as usize;
    match mode {
        KeyMode::Major => format!("{} major", MAJOR_NAMES[idx]),
        KeyMode::Minor => format!("{} minor", MINOR_NAMES[idx]),
    }
}

pub fn camelot_number(tonic: u8, mode: KeyMode) -> u8 {
    let norm = tonic % 12;
    let major_tonic = match mode {
        KeyMode::Major => norm,
        KeyMode::Minor => (norm + 3) % 12,
    };
    ((major_tonic as u16 * 7 + 7) % 12) as u8 + 1
}

pub fn format_camelot(tonic: u8, mode: KeyMode) -> String {
    let num = camelot_number(tonic, mode);
    let letter = match mode {
        KeyMode::Minor => 'A',
        KeyMode::Major => 'B',
    };
    format!("{num}{letter}")
}

/// Estimates musical key directly from planar audio buffers.
pub fn estimate_key_from_audio(
    channels: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<MusicalKey, AppError> {
    let total_frames = validate_uniform_channels(channels)?;
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    check_cancelled(cancel)?;
    let pre = precondition_audio(channels, sample_rate);
    let feat = extract_features_with_progress(&pre, cancel, &|_, _| {})?;
    drop(pre);
    Ok(estimate_key_from_frames(&feat.frames))
}

/// Estimates musical key from per-frame CENS chroma weighted by RMS amplitude and tonality.
pub(crate) fn estimate_key_from_frames(frames: &[FrameFeatures]) -> MusicalKey {
    let mut accum = [0.0f64; 12];
    let mut weight_sum = 0.0f64;

    for frame in frames {
        let Some(w) = frame_tonal_weight(frame) else {
            continue;
        };
        for (dst, &c) in accum.iter_mut().zip(&frame.cens_chroma) {
            if c.is_finite() && c > 0.0 {
                *dst += (c as f64) * w;
            }
        }
        weight_sum += w;
    }

    if weight_sum <= 1e-12 {
        return MusicalKey::new(0, KeyMode::Major, 0.0);
    }

    let mut chroma = [0.0f32; 12];
    for (dst, &v) in chroma.iter_mut().zip(&accum) {
        *dst = (v / weight_sum) as f32;
    }
    estimate_key_from_chroma(&chroma)
}

fn frame_tonal_weight(frame: &FrameFeatures) -> Option<f64> {
    if !frame.rms_db.is_finite() || frame.rms_db <= SILENCE_FLOOR_DB {
        return None;
    }
    let rms_lin = 10.0f64.powf(frame.rms_db.clamp(SILENCE_FLOOR_DB, 0.0) as f64 / 20.0);
    let flatness = if frame.flatness.is_finite() {
        frame.flatness.clamp(0.0, 1.0) as f64
    } else {
        0.5
    };
    let w = rms_lin * (1.0 - flatness).max(0.15);
    if w <= 1e-12 {
        return None;
    }
    let has_chroma = frame.cens_chroma.iter().any(|&c| c.is_finite() && c > 0.0);
    has_chroma.then_some(w)
}

/// Estimates musical key from an aggregated 12-bin pitch-class profile (`0=C .. 11=B`).
pub fn estimate_key_from_chroma(chroma: &[f32; 12]) -> MusicalKey {
    let mut profile = [0.0f64; 12];
    for (dst, &v) in profile.iter_mut().zip(chroma) {
        *dst = if v.is_finite() && v > 0.0 {
            v as f64
        } else {
            0.0
        };
    }

    let mut scores: [(f64, u8, KeyMode); 24] = [(0.0, 0, KeyMode::Major); 24];
    for tonic in 0..12u8 {
        let maj_t = pearson_rotated(&profile, &TEMPERLEY_MAJOR, tonic as usize);
        let maj_k = pearson_rotated(&profile, &KRUMHANSL_MAJOR, tonic as usize);
        scores[tonic as usize] = (0.55 * maj_t + 0.45 * maj_k, tonic, KeyMode::Major);

        let min_t = pearson_rotated(&profile, &TEMPERLEY_MINOR, tonic as usize);
        let min_k = pearson_rotated(&profile, &KRUMHANSL_MINOR, tonic as usize);
        scores[12 + tonic as usize] = (0.55 * min_t + 0.45 * min_k, tonic, KeyMode::Minor);
    }

    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (best_score, best_tonic, best_mode) = scores[0];
    if best_score <= 0.0 {
        return MusicalKey::new(0, KeyMode::Major, 0.0);
    }

    let second_score = scores[1].0;
    let best_cam = camelot_number(best_tonic, best_mode);
    let best_non_relative = scores[1..]
        .iter()
        .find(|&&(_, t, m)| camelot_number(t, m) != best_cam)
        .map_or(second_score, |s| s.0);

    let margin_strict = (best_score - second_score).max(0.0);
    let margin_non_rel = (best_score - best_non_relative).max(0.0);
    let effective_margin = 0.65 * margin_strict + 0.35 * margin_non_rel;
    let conf = (best_score.clamp(0.0, 1.0) * (effective_margin / 0.18).clamp(0.0, 1.0).powf(0.65))
        .clamp(0.0, 1.0) as f32;

    MusicalKey::new(best_tonic, best_mode, conf)
}

/// Returns harmonic distance on the Camelot Wheel:
/// `0` = identical, `1` = relative maj/min or +/-1 fifth, `2` = +/-2 fifths or diagonal, `>2` = dissonant.
pub fn camelot_distance(a: &MusicalKey, b: &MusicalKey) -> u8 {
    let num_a = camelot_number(a.tonic, a.mode) as i8;
    let num_b = camelot_number(b.tonic, b.mode) as i8;
    let diff = (num_a - num_b).rem_euclid(12);
    let ring_dist = diff.min(12 - diff) as u8;
    let mode_dist = u8::from(a.mode != b.mode);
    ring_dist + mode_dist
}

/// Returns minimal transposition in `[-5..=6]` semitones to align `source` harmonically with `target`.
/// When `allow_relative` is true and modes differ, aligns `source` to `target`'s relative major/minor.
#[cfg(test)]
pub fn optimal_semitone_shift(
    source: &MusicalKey,
    target: &MusicalKey,
    allow_relative: bool,
) -> i8 {
    let target_norm = target.tonic % 12;
    let target_tonic = if allow_relative && source.mode != target.mode {
        match source.mode {
            KeyMode::Major => (target_norm + 3) % 12,
            KeyMode::Minor => (target_norm + 9) % 12,
        }
    } else {
        target_norm
    };
    let raw = (target_tonic as i8 - (source.tonic % 12) as i8).rem_euclid(12);
    if raw > 6 { raw - 12 } else { raw }
}

fn pearson_rotated(profile: &[f64; 12], template: &[f64; 12], tonic: usize) -> f64 {
    let mean_p = profile.iter().sum::<f64>() / 12.0;
    let mean_t = template.iter().sum::<f64>() / 12.0;

    let mut num = 0.0f64;
    let mut den_p = 0.0f64;
    let mut den_t = 0.0f64;
    for pc in 0..12 {
        let dp = profile[(pc + tonic) % 12] - mean_p;
        let dt = template[pc] - mean_t;
        num += dp * dt;
        den_p += dp * dp;
        den_t += dt * dt;
    }
    let denom = (den_p * den_t).sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        (num / denom).clamp(-1.0, 1.0)
    }
}

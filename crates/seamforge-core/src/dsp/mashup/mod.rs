mod analyze;
mod carve;
mod render;
mod score;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

use crate::dsp::key::MusicalKey;

pub use self::analyze::analyze_mashup;
pub use self::render::{render_mashup, render_mashup_with_stems};

pub const DEFAULT_MAX_PITCH_SHIFT: i8 = 4;
pub const MAX_ALLOWED_PITCH_SHIFT: i8 = 6;
pub const DEFAULT_SEPARATION_STRENGTH: f32 = 0.75;
pub const DEFAULT_DUCKING_DB: f32 = 5.0;
pub const MAX_DUCKING_DB: f32 = 12.0;
pub const PREVIEW_POINTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MashupRole {
    #[default]
    ABeatBVocal,
    BBeatAVocal,
    HarmonicBlend,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BassSource {
    #[default]
    Auto,
    TrackA,
    TrackB,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MashupConfig {
    #[serde(default)]
    pub role: MashupRole,
    #[serde(default = "default_max_pitch_shift")]
    pub max_pitch_shift: i8,
    #[serde(default = "default_allow_tempo_match")]
    pub allow_tempo_match: bool,
}

impl Default for MashupConfig {
    fn default() -> Self {
        Self {
            role: MashupRole::ABeatBVocal,
            max_pitch_shift: DEFAULT_MAX_PITCH_SHIFT,
            allow_tempo_match: true,
        }
    }
}

impl MashupConfig {
    pub(crate) fn clamped_max_pitch_shift(&self) -> i8 {
        self.max_pitch_shift.clamp(0, MAX_ALLOWED_PITCH_SHIFT)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MashupCandidate {
    pub id: usize,
    pub role: MashupRole,
    pub target_bpm: f64,
    pub speed_ratio_a: f64,
    pub speed_ratio_b: f64,
    pub pitch_shift_a: i8,
    pub pitch_shift_b: i8,
    pub offset_b_sec: f64,
    pub offset_bars_b: i32,
    pub mashability: f32,
    pub harmonic_score: f32,
    pub rhythm_score: f32,
    pub spectral_balance: f32,
    pub vocal_clash_risk: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MashupAnalysisResult {
    pub bpm_a: Option<f64>,
    pub bpm_b: Option<f64>,
    pub key_a: MusicalKey,
    pub key_b: MusicalKey,
    pub camelot_distance: u8,
    pub duration_a_sec: f64,
    pub duration_b_sec: f64,
    pub candidates: Vec<MashupCandidate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MashupRenderParams {
    #[serde(default)]
    pub role: MashupRole,
    pub target_bpm: f64,
    #[serde(default)]
    pub bpm_a: Option<f64>,
    #[serde(default)]
    pub bpm_b: Option<f64>,
    #[serde(default)]
    pub pitch_shift_a: i8,
    #[serde(default)]
    pub pitch_shift_b: i8,
    #[serde(default)]
    pub offset_b_sec: f64,
    #[serde(default = "default_balance")]
    pub balance: f32,
    #[serde(default = "default_separation_strength")]
    pub separation_strength: f32,
    #[serde(default = "default_ducking_db")]
    pub ducking_db: f32,
    #[serde(default)]
    pub bass_source: BassSource,
}

impl Default for MashupRenderParams {
    fn default() -> Self {
        Self {
            role: MashupRole::ABeatBVocal,
            target_bpm: 120.0,
            bpm_a: None,
            bpm_b: None,
            pitch_shift_a: 0,
            pitch_shift_b: 0,
            offset_b_sec: 0.0,
            balance: 0.5,
            separation_strength: DEFAULT_SEPARATION_STRENGTH,
            ducking_db: DEFAULT_DUCKING_DB,
            bass_source: BassSource::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MashupPreviewData {
    pub energy_a: Vec<f32>,
    pub energy_b: Vec<f32>,
    pub ducking_curve: Vec<f32>,
    pub total_duration_sec: f64,
    pub effective_bpm: f64,
    pub loudness_gain_a_db: f32,
    pub loudness_gain_b_db: f32,
}

pub(super) fn align_bpm_octave(source_bpm: f64, ref_bpm: f64) -> f64 {
    if !source_bpm.is_finite() || source_bpm <= 10.0 || !ref_bpm.is_finite() || ref_bpm <= 10.0 {
        return source_bpm;
    }
    let candidates = [source_bpm, source_bpm * 0.5, source_bpm * 2.0];
    let mut best = source_bpm;
    let mut best_dist = (source_bpm / ref_bpm).ln().abs();
    for cand in candidates {
        if (45.0..=240.0).contains(&cand) {
            let dist = (cand / ref_bpm).ln().abs();
            if dist < best_dist {
                best_dist = dist;
                best = cand;
            }
        }
    }
    best
}

fn default_max_pitch_shift() -> i8 {
    DEFAULT_MAX_PITCH_SHIFT
}

fn default_allow_tempo_match() -> bool {
    true
}

fn default_balance() -> f32 {
    0.5
}

fn default_separation_strength() -> f32 {
    DEFAULT_SEPARATION_STRENGTH
}

fn default_ducking_db() -> f32 {
    DEFAULT_DUCKING_DB
}

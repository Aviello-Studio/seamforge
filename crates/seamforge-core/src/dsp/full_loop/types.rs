use serde::{Deserialize, Serialize};

use crate::dsp::key::MusicalKey;
use crate::dsp::types::{AnalysisMode, AnalysisRegime, CrossfadeCurve, LoopCandidate};

pub const MIN_TAIL_MS: f64 = 150.0;
pub const MAX_TAIL_MS: f64 = 8000.0;
pub const DEFAULT_TAIL_MS: f64 = 2000.0;
pub const MIN_MICRO_STRETCH: f64 = 0.975;
pub const MAX_MICRO_STRETCH: f64 = 1.025;

fn default_tail_ms() -> f64 {
    DEFAULT_TAIL_MS
}

fn default_enable_micro_stretch() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoopScope {
    #[default]
    Section,
    FullTrack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FullLoopStrategy {
    #[default]
    EdgeWrap,
    TailFoldback,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullLoopConfig {
    #[serde(default)]
    pub strategy: FullLoopStrategy,
    #[serde(default)]
    pub mode: AnalysisMode,
    #[serde(default = "default_tail_ms")]
    pub tail_ms: f64,
    #[serde(default = "default_enable_micro_stretch")]
    pub enable_micro_stretch: bool,
}

impl Default for FullLoopConfig {
    fn default() -> Self {
        Self {
            strategy: FullLoopStrategy::EdgeWrap,
            mode: AnalysisMode::Auto,
            tail_ms: DEFAULT_TAIL_MS,
            enable_micro_stretch: true,
        }
    }
}

impl FullLoopConfig {
    pub fn clamped_tail_ms(self) -> f64 {
        if self.tail_ms.is_finite() {
            self.tail_ms.clamp(MIN_TAIL_MS, MAX_TAIL_MS)
        } else {
            DEFAULT_TAIL_MS
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullLoopRenderParams {
    pub strategy: FullLoopStrategy,
    pub start_sec: f64,
    pub end_sec: f64,
    pub crossfade_ms: f64,
    pub curve: CrossfadeCurve,
    pub tail_ms: f64,
    pub micro_stretch_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullTrackLoopResult {
    pub bpm: Option<f64>,
    pub beats_per_bar: Option<u32>,
    pub beat_times: Vec<f64>,
    pub downbeat_offset: u32,
    pub regime: AnalysisRegime,
    pub key: MusicalKey,
    pub duration_sec: f64,
    pub sample_rate: u32,
    pub active_start_sec: f64,
    pub active_end_sec: f64,
    pub candidates: Vec<LoopCandidate>,
    pub recommended_micro_stretch: f64,
    pub recommended_tail_ms: f64,
}

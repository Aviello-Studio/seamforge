use serde::{Deserialize, Serialize};

use crate::dsp::candidates::RawCandidate;
use crate::dsp::key::{KeyMode, MusicalKey};
use crate::dsp::types::{
    AnalysisMode, AnalysisRegime, CandidateDiagnostics, CrossfadeCurve, LoopCandidate, SeamMetrics,
};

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

pub(super) struct FullLoopRawCandidate {
    pub raw: RawCandidate,
    pub from_ssm: bool,
}

pub(super) fn fallback_candidate(
    start: f64,
    end: f64,
    strategy: FullLoopStrategy,
) -> LoopCandidate {
    let span = (end - start).max(0.0);
    let crossfade_ms = if strategy == FullLoopStrategy::TailFoldback {
        (span * 25.0).clamp(8.0, 60.0).round()
    } else {
        (span * 40.0).clamp(8.0, 80.0).round()
    };
    let loop_duration = if strategy == FullLoopStrategy::TailFoldback {
        span
    } else {
        (span - (crossfade_ms / 1000.0).min(span * 0.25)).max(0.0)
    };
    LoopCandidate {
        id: 1,
        start,
        end,
        loop_duration,
        confidence: 50,
        crossfade_ms,
        curve: CrossfadeCurve::EqualPower,
        bars: None,
        diagnostics: CandidateDiagnostics {
            harmony: 0.5,
            recurrence: 0.5,
            rhythm: 0.5,
            phase: 0.5,
            timbre: 0.5,
        },
        seam_metrics: SeamMetrics::default(),
        bar_phase: 0,
    }
}

pub(super) fn short_fallback_result(
    duration: f64,
    sample_rate: u32,
    active_start: f64,
    active_end: f64,
    config: &FullLoopConfig,
) -> FullTrackLoopResult {
    FullTrackLoopResult {
        bpm: None,
        beats_per_bar: None,
        beat_times: Vec::new(),
        downbeat_offset: 0,
        regime: AnalysisRegime::BeatlessContinuous,
        key: MusicalKey::new(0, KeyMode::Major, 0.0),
        duration_sec: duration,
        sample_rate,
        active_start_sec: active_start,
        active_end_sec: active_end,
        candidates: vec![fallback_candidate(
            active_start,
            active_end,
            config.strategy,
        )],
        recommended_micro_stretch: 1.0,
        recommended_tail_ms: config.clamped_tail_ms(),
    }
}

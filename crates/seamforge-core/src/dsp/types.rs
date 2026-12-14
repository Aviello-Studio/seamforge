use serde::{Deserialize, Serialize};

/// Progress callback invoked during analysis. Requires `Sync` on native targets where
/// DSP stages run on Rayon worker threads, and stays single-threaded on `wasm32`.
#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
pub trait ProgressCallback: Fn(f32, AnalysisStage) + Sync {}
#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
impl<F: Fn(f32, AnalysisStage) + Sync> ProgressCallback for F {}

#[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
pub trait ProgressCallback: Fn(f32, AnalysisStage) {}
#[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
impl<F: Fn(f32, AnalysisStage)> ProgressCallback for F {}

pub(crate) const NUM_BANDS: usize = 24;
pub(crate) const NUM_MELS: usize = 40;
pub(crate) const NUM_MFCC: usize = 16;
pub(crate) const NUM_CONTRAST: usize = 6;

pub(crate) const SILENCE_FLOOR_DB: f32 = -65.0;
pub(crate) const VOCAL_TRACK_MASK_THRESH: f32 = 0.25;
pub(crate) const LONG_TRACK_SEC: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalysisStage {
    Preparing,
    Features,
    Hpss,
    ChromaVocal,
    Tempo,
    Candidates,
    SeamAlign,
    Ranking,
    Rendering,
    Done,
}

impl AnalysisStage {
    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Features => "features",
            Self::Hpss => "hpss",
            Self::ChromaVocal => "chromaVocal",
            Self::Tempo => "tempo",
            Self::Candidates => "candidates",
            Self::SeamAlign => "seamAlign",
            Self::Ranking => "ranking",
            Self::Rendering => "rendering",
            Self::Done => "done",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "preparing" => Some(Self::Preparing),
            "features" => Some(Self::Features),
            "hpss" => Some(Self::Hpss),
            "chromaVocal" => Some(Self::ChromaVocal),
            "tempo" => Some(Self::Tempo),
            "candidates" => Some(Self::Candidates),
            "seamAlign" => Some(Self::SeamAlign),
            "ranking" => Some(Self::Ranking),
            "rendering" => Some(Self::Rendering),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

pub const ANALYSIS_STAGE_KEYS: &[&str] = &[
    AnalysisStage::Preparing.as_key(),
    AnalysisStage::Features.as_key(),
    AnalysisStage::Hpss.as_key(),
    AnalysisStage::ChromaVocal.as_key(),
    AnalysisStage::Tempo.as_key(),
    AnalysisStage::Candidates.as_key(),
    AnalysisStage::SeamAlign.as_key(),
    AnalysisStage::Ranking.as_key(),
    AnalysisStage::Rendering.as_key(),
    AnalysisStage::Done.as_key(),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrossfadeCurve {
    ConstantGain,
    EqualPower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalysisRegime {
    #[default]
    Metered,
    ElasticRubato,
    BeatlessContinuous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalysisMode {
    #[default]
    Auto,
    Rhythmic,
    Vocal,
    Ambient,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisConfig {
    #[serde(default)]
    pub mode: AnalysisMode,
    #[serde(default)]
    pub max_crossfade_ms: Option<u32>,
    #[serde(default)]
    pub min_loop_sec: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct RenderedLoop {
    pub channels: Vec<Vec<f32>>,
    pub sample_rate: u32,
    pub duration: f64,
    pub source_start_sec: f64,
    pub source_end_sec: f64,
    pub fade_samples: usize,
}

impl RenderedLoop {
    pub fn frame_count(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeamPreviewData {
    pub tail: Vec<f32>,
    pub head: Vec<f32>,
    pub blended: Vec<f32>,
    pub crossfade_start_ratio: f64,
    pub crossfade_end_ratio: f64,
    pub phase_correlation: f64,
    pub seam_continuity: f64,
    pub loop_duration: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDiagnostics {
    pub harmony: f64,
    pub recurrence: f64,
    pub rhythm: f64,
    pub phase: f64,
    pub timbre: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeamMetrics {
    pub sub_bass_corr: f32,
    pub energy_jump_db: f32,
    pub spectral_dist: f32,
    pub vocal_cut_risk: f32,
    pub beat_jitter_ms: f32,
    pub bar_phase_err: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopCandidate {
    pub id: u32,
    pub start: f64,
    pub end: f64,
    pub loop_duration: f64,
    pub confidence: u8,
    pub crossfade_ms: f64,
    pub curve: CrossfadeCurve,
    pub bars: Option<u32>,
    pub diagnostics: CandidateDiagnostics,
    pub seam_metrics: SeamMetrics,
    pub bar_phase: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub beat_times: Vec<f64>,
    pub candidates: Vec<LoopCandidate>,
    pub downbeat_offset: usize,
    pub regime: AnalysisRegime,
    pub meter_confidence: f32,
    pub bpm_confidence: f32,
    pub duration_sec: f64,
    pub sample_rate: u32,
}

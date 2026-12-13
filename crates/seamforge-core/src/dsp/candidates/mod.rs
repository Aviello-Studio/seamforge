mod beatless;
mod metered;
mod nms;
mod similarity;
#[cfg(test)]
mod tests;

use self::beatless::collect_beatless_candidates;
use self::metered::collect_metered_candidates;
use self::similarity::build_recurrence_matrix;
use crate::dsp::features::{ExtractedFeatures, FrameFeatures};
use crate::dsp::math::quantile_in_place;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::{AnalysisMode, AnalysisRegime, SILENCE_FLOOR_DB};

#[derive(Debug, Clone)]
pub(crate) struct RawCandidate {
    pub start_sec: f64,
    pub end_sec: f64,
    pub start_beat: Option<usize>,
    pub end_beat: Option<usize>,
    pub regime: AnalysisRegime,
    pub musical_score: f64,
    pub harmony: f64,
    pub timbre: f64,
    pub recurrence: f64,
    pub rhythm: f64,
    pub seam_penalty: f64,
    pub mid_vocal_cut: f64,
    pub vocal_hook_match: f64,
    pub duration_sec: f64,
    pub is_percussive: bool,
}

#[derive(Clone, Copy)]
pub(super) struct CandidateSearchCfg {
    pub(super) mode: AnalysisMode,
    pub(super) regime: AnalysisRegime,
    pub(super) duration: f64,
    pub(super) min_dur: f64,
    pub(super) ref_rms_db: f32,
    pub(super) track_is_silent: bool,
    pub(super) is_percussive: bool,
}

impl CandidateSearchCfg {
    fn with_regime(self, regime: AnalysisRegime) -> Self {
        Self { regime, ..self }
    }

    fn vocal_mode_boost(self) -> f64 {
        if self.mode == AnalysisMode::Vocal {
            1.25
        } else {
            1.0
        }
    }
}

fn compute_track_reference_rms_db(frames: &[FrameFeatures]) -> f32 {
    if frames.is_empty() {
        return -120.0;
    }
    let mut vals: Vec<f32> = frames
        .iter()
        .map(|f| f.rms_db)
        .filter(|v| v.is_finite())
        .collect();
    quantile_in_place(&mut vals, 0.96).unwrap_or(-120.0)
}

fn estimate_percussiveness(rhythm: &RhythmAnalysis, mode: AnalysisMode) -> bool {
    if mode == AnalysisMode::Ambient || rhythm.regime == AnalysisRegime::BeatlessContinuous {
        return false;
    }
    if mode == AnalysisMode::Rhythmic {
        return true;
    }
    if rhythm.beat_features.is_empty() {
        return false;
    }
    let mean_onset = rhythm
        .beat_features
        .iter()
        .map(|b| b.onset as f64)
        .sum::<f64>()
        / rhythm.beat_features.len() as f64;
    let max_onset = rhythm
        .beat_features
        .iter()
        .map(|b| b.onset as f64)
        .fold(0.0f64, f64::max);
    rhythm.regime == AnalysisRegime::Metered && (mean_onset >= 0.08 || max_onset >= 0.25)
}

pub(crate) fn discover_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    mode: AnalysisMode,
    duration: f64,
    min_loop_sec: Option<f64>,
) -> Vec<RawCandidate> {
    let ref_rms_db = compute_track_reference_rms_db(&feat.frames);
    let track_is_silent = ref_rms_db < SILENCE_FLOOR_DB;
    let is_percussive = estimate_percussiveness(rhythm, mode);

    let default_min_dur = (duration * 0.18).clamp(0.55, 2.0).min(duration * 0.78);
    let min_dur = min_loop_sec
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(default_min_dur, |v| v.min(duration * 0.90));

    let cfg = CandidateSearchCfg {
        mode,
        regime: rhythm.regime,
        duration,
        min_dur,
        ref_rms_db,
        track_is_silent,
        is_percussive,
    };

    let use_beatless_only =
        rhythm.regime == AnalysisRegime::BeatlessContinuous || rhythm.beat_features.len() < 4;

    if use_beatless_only {
        return collect_beatless_candidates(
            feat,
            &rhythm.onset_flux,
            &cfg.with_regime(AnalysisRegime::BeatlessContinuous),
        );
    }

    let recurrence = build_recurrence_matrix(&rhythm.beat_features);
    let mut metered_pool = collect_metered_candidates(feat, rhythm, &recurrence, &cfg);

    if rhythm.regime == AnalysisRegime::ElasticRubato || mode == AnalysisMode::Ambient {
        let mut ssm_pool = collect_beatless_candidates(feat, &rhythm.onset_flux, &cfg);
        let keep_ssm = if mode == AnalysisMode::Ambient {
            80
        } else {
            48
        };
        ssm_pool.truncate(keep_ssm);
        metered_pool.truncate(112);
        metered_pool.extend(ssm_pool);
        metered_pool.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
        metered_pool.truncate(160);
    } else if metered_pool.is_empty() {
        return collect_beatless_candidates(feat, &rhythm.onset_flux, &cfg);
    }

    metered_pool
}

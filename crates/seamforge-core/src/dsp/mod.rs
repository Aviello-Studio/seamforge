mod biquad;
mod candidates;
mod features;
mod rhythm;
mod seam;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};

use crate::audio_io::AudioData;
use crate::error::AppError;
use crate::par::prelude::*;

pub use seam::{
    compute_seam_preview, render_loop_and_preview, render_seamless_loop, snap_to_zero_crossing,
};

pub(crate) const SILENCE_FLOOR_DB: f32 = -65.0;
pub(crate) const VOCAL_TRACK_MASK_THRESH: f32 = 0.25;
pub(crate) const LONG_TRACK_SEC: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

pub fn find_musical_loops(
    data: &AudioData,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f32, &str) + Sync),
) -> Result<AnalysisResult, AppError> {
    find_musical_loops_with_config(data, &AnalysisConfig::default(), cancel, on_progress)
}

pub fn find_musical_loops_with_config(
    data: &AudioData,
    config: &AnalysisConfig,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f32, &str) + Sync),
) -> Result<AnalysisResult, AppError> {
    if data.channels.is_empty() || data.channels[0].is_empty() || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }

    check_cancelled(cancel)?;
    on_progress(0.03, AnalysisStage::Preparing.as_key());

    let sr = data.sample_rate as f64;
    let total_frames = data.frame_count();
    let duration = total_frames as f64 / sr;
    let pre = features::precondition_audio(&data.channels, data.sample_rate);
    let min_frame_size = features::main_frame_size(data.sample_rate);

    if total_frames < min_frame_size || duration < 0.6 {
        on_progress(1.0, AnalysisStage::Done.as_key());
        return Ok(build_fallback_result(duration, data.sample_rate, None));
    }

    check_cancelled(cancel)?;
    on_progress(0.08, AnalysisStage::Features.as_key());

    let feat = features::extract_features_with_progress(&pre, cancel, on_progress)?;
    check_cancelled(cancel)?;
    on_progress(0.30, AnalysisStage::Tempo.as_key());

    let rhythm_res = rhythm::analyze_rhythm(&pre, &feat, config.mode, cancel)?;

    check_cancelled(cancel)?;
    on_progress(0.44, AnalysisStage::Tempo.as_key());

    check_cancelled(cancel)?;
    on_progress(0.56, AnalysisStage::Candidates.as_key());

    let raw_pool = candidates::discover_candidates(
        &feat,
        &rhythm_res,
        config.mode,
        duration,
        config.min_loop_sec,
    );

    check_cancelled(cancel)?;
    on_progress(0.68, AnalysisStage::Candidates.as_key());

    if raw_pool.is_empty() {
        on_progress(1.0, AnalysisStage::Done.as_key());
        return Ok(build_fallback_result(
            duration,
            data.sample_rate,
            Some(rhythm_res),
        ));
    }

    check_cancelled(cancel)?;
    on_progress(0.78, AnalysisStage::SeamAlign.as_key());

    let total_candidates = raw_pool.len().max(1);
    let done_candidates = AtomicUsize::new(0);
    let progress_stride = (total_candidates / 12).max(1);
    let track_stats = seam::TrackSeamStats::from_features(&feat);
    let scorer = seam::SeamScorer {
        data,
        feat: &feat,
        beat_times: &rhythm_res.beat_times,
        bpm: rhythm_res.bpm,
        beats_per_bar: rhythm_res.beats_per_bar,
        downbeat_offset: rhythm_res.downbeat_offset,
        max_crossfade_ms: config.max_crossfade_ms,
        track_stats: &track_stats,
    };

    let evaluated_res: Result<Vec<seam::EvaluatedCandidate>, AppError> = raw_pool
        .par_iter()
        .map_init(FftPlanner::<f64>::new, |fft_planner, raw| {
            check_cancelled(cancel)?;
            let res = scorer.score(raw, fft_planner);
            let done = done_candidates.fetch_add(1, Ordering::Relaxed) + 1;
            if done == total_candidates || done.is_multiple_of(progress_stride) {
                let frac = (done as f32 / total_candidates as f32).clamp(0.0, 1.0);
                on_progress(0.78 + 0.16 * frac, AnalysisStage::SeamAlign.as_key());
            }
            Ok(res)
        })
        .collect();

    let mut evaluated = evaluated_res?;
    check_cancelled(cancel)?;
    on_progress(0.95, AnalysisStage::Ranking.as_key());

    evaluated.sort_by(|a, b| {
        b.raw_score
            .total_cmp(&a.raw_score)
            .then_with(|| b.loop_duration.total_cmp(&a.loop_duration))
    });

    let mut final_candidates: Vec<LoopCandidate> = Vec::with_capacity(8);
    let mut deferred_for_diversity: Vec<seam::EvaluatedCandidate> = Vec::new();
    let enforce_duration_diversity = duration > LONG_TRACK_SEC;

    for cand in evaluated {
        if is_near_duplicate(&final_candidates, &cand) {
            continue;
        }
        if enforce_duration_diversity && !final_candidates.is_empty() {
            let same_band = final_candidates
                .iter()
                .filter(|kept| {
                    let max_d = kept.loop_duration.max(cand.loop_duration).max(1e-6);
                    (kept.loop_duration - cand.loop_duration).abs() <= 0.25 * max_d
                })
                .count();
            if same_band >= 2 {
                deferred_for_diversity.push(cand);
                continue;
            }
        }
        final_candidates.push(to_loop_candidate((final_candidates.len() + 1) as u32, cand));
        if final_candidates.len() >= 8 {
            break;
        }
    }

    if final_candidates.len() < 8 {
        for cand in deferred_for_diversity {
            if is_near_duplicate(&final_candidates, &cand) {
                continue;
            }
            final_candidates.push(to_loop_candidate((final_candidates.len() + 1) as u32, cand));
            if final_candidates.len() >= 8 {
                break;
            }
        }
    }

    on_progress(1.0, AnalysisStage::Done.as_key());
    Ok(AnalysisResult {
        bpm: (rhythm_res.bpm * 10.0).round() / 10.0,
        beats_per_bar: rhythm_res.beats_per_bar,
        beat_times: rhythm_res.beat_times,
        candidates: final_candidates,
        downbeat_offset: rhythm_res.downbeat_offset,
        regime: rhythm_res.regime,
        meter_confidence: rhythm_res.meter_confidence,
        bpm_confidence: rhythm_res.bpm_confidence,
        duration_sec: duration,
        sample_rate: data.sample_rate,
    })
}

fn is_near_duplicate(kept: &[LoopCandidate], cand: &seam::EvaluatedCandidate) -> bool {
    kept.iter()
        .any(|c| (c.start - cand.start).abs() < 0.35 && (c.end - cand.end).abs() < 0.35)
}

fn to_loop_candidate(id: u32, cand: seam::EvaluatedCandidate) -> LoopCandidate {
    LoopCandidate {
        id,
        start: cand.start,
        end: cand.end,
        loop_duration: cand.loop_duration,
        confidence: cand.confidence,
        crossfade_ms: cand.crossfade_ms,
        curve: cand.curve,
        bars: cand.bars,
        diagnostics: cand.diagnostics,
        seam_metrics: cand.seam_metrics,
        bar_phase: cand.bar_phase,
    }
}

pub(crate) fn check_cancelled(cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        Err(AppError::Cancelled)
    } else {
        Ok(())
    }
}

#[inline]
pub(crate) fn parabolic_offset(y_prev: f64, y_curr: f64, y_next: f64, eps: f64) -> f64 {
    let denom = y_prev - 2.0 * y_curr + y_next;
    if denom < -eps {
        (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    }
}

pub(crate) trait FloatOrd: Copy {
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering;
}

impl FloatOrd for f32 {
    #[inline]
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering {
        self.total_cmp(&other)
    }
}

impl FloatOrd for f64 {
    #[inline]
    fn total_cmp_val(self, other: Self) -> std::cmp::Ordering {
        self.total_cmp(&other)
    }
}

/// Partitions `vals` in O(n) to return the `q`-quantile (`q` in `[0.0, 1.0]`).
#[inline]
pub(crate) fn quantile_in_place<T: FloatOrd>(vals: &mut [T], q: f64) -> Option<T> {
    if vals.is_empty() {
        return None;
    }
    let q_clamped = q.clamp(0.0, 1.0);
    let idx = if (q_clamped - 0.5).abs() < 1e-12 {
        vals.len() / 2
    } else {
        (((vals.len() - 1) as f64) * q_clamped + 1e-12).floor() as usize
    };
    let target = idx.min(vals.len() - 1);
    let (_, &mut val, _) = vals.select_nth_unstable_by(target, |a, b| a.total_cmp_val(*b));
    Some(val)
}

fn build_fallback_result(
    duration: f64,
    sample_rate: u32,
    rhythm: Option<rhythm::RhythmAnalysis>,
) -> AnalysisResult {
    let (bpm, bpm_confidence, beats_per_bar, downbeat_offset, meter_confidence, regime, beat_times) =
        match rhythm {
            Some(r) => (
                r.bpm,
                r.bpm_confidence,
                r.beats_per_bar,
                r.downbeat_offset,
                r.meter_confidence,
                r.regime,
                r.beat_times,
            ),
            None => (
                120.0,
                0.0,
                4,
                0,
                0.0,
                AnalysisRegime::BeatlessContinuous,
                Vec::new(),
            ),
        };
    let crossfade_ms = ((duration * 40.0).clamp(8.0, 60.0)).round();
    let fade_sec = (crossfade_ms / 1000.0).min(duration * 0.25);
    let loop_duration = (duration - fade_sec).max(0.0);

    AnalysisResult {
        bpm: (bpm * 10.0).round() / 10.0,
        beats_per_bar,
        beat_times,
        candidates: vec![LoopCandidate {
            id: 1,
            start: 0.0,
            end: duration,
            loop_duration,
            confidence: 45,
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
        }],
        downbeat_offset,
        regime,
        meter_confidence,
        bpm_confidence,
        duration_sec: duration,
        sample_rate,
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    fn assert_result_finite(res: &AnalysisResult) {
        assert!(res.bpm.is_finite(), "bpm must be finite");
        assert!(res.bpm_confidence.is_finite());
        assert!(res.meter_confidence.is_finite());
        assert!(res.duration_sec.is_finite());
        assert!(res.beat_times.iter().all(|t| t.is_finite()));
        assert!(
            !res.candidates.is_empty(),
            "must return at least one candidate"
        );
        for c in &res.candidates {
            assert!(c.start.is_finite());
            assert!(c.end.is_finite());
            assert!(c.end > c.start);
            assert!(c.loop_duration.is_finite());
            assert!(c.crossfade_ms.is_finite());
            assert!((1..=99).contains(&c.confidence));
            assert!(c.diagnostics.harmony.is_finite());
            assert!(c.diagnostics.recurrence.is_finite());
            assert!(c.diagnostics.rhythm.is_finite());
            assert!(c.diagnostics.phase.is_finite());
            assert!(c.diagnostics.timbre.is_finite());
            assert!(c.seam_metrics.sub_bass_corr.is_finite());
            assert!(c.seam_metrics.energy_jump_db.is_finite());
            assert!(c.seam_metrics.spectral_dist.is_finite());
            assert!(c.seam_metrics.vocal_cut_risk.is_finite());
            assert!(c.seam_metrics.beat_jitter_ms.is_finite());
        }
    }

    fn make_audio(channels: Vec<Vec<f32>>, sr: u32) -> AudioData {
        let duration = channels[0].len() as f64 / sr as f64;
        AudioData {
            channels,
            sample_rate: sr,
            duration,
            file_name: "synth.wav".to_string(),
            file_path: "synth.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        }
    }

    fn lcg_noise(state: &mut u64) -> f64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*state >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
    }

    #[test]
    fn find_musical_loops_handles_silence_and_silent_margins_without_nan() {
        let sr = 44_100u32;
        let cancel = AtomicBool::new(false);

        let silent = make_audio(vec![vec![0.0; sr as usize * 8]; 2], sr);
        let res_silent = find_musical_loops(&silent, &cancel, &|_, _| {}).expect("silent ok");
        assert_result_finite(&res_silent);

        let total = sr as usize * 12;
        let mut ch = vec![0.0f32; total];
        let beat_sec = 0.5;
        for i in (sr as usize * 2)..(sr as usize * 10) {
            let t = (i - sr as usize * 2) as f64 / sr as f64;
            let in_beat = t % beat_sec;
            let env = (-in_beat * 14.0).exp();
            let bar = ((t / (beat_sec * 4.0)).floor() as usize) % 2;
            let f0 = if bar == 0 { 220.0 } else { 261.63 };
            ch[i] =
                ((2.0 * PI * f0 * t).sin() * 0.4 + (2.0 * PI * 65.0 * t).sin() * env * 0.5) as f32;
        }
        let margined = make_audio(vec![ch.clone(), ch], sr);
        let res_margined = find_musical_loops(&margined, &cancel, &|_, _| {}).expect("margined ok");
        assert_result_finite(&res_margined);
    }

    #[test]
    fn find_musical_loops_tracks_fractional_123_5_bpm_without_drift() {
        let sr = 44_100u32;
        let bpm_true = 123.5f64;
        let beat_sec = 60.0 / bpm_true;
        let bar_sec = beat_sec * 4.0;
        let phrase_sec = bar_sec * 4.0;
        let duration_sec = 24.0;
        let total = (duration_sec * sr as f64).round() as usize;

        let chords: [[f64; 3]; 4] = [
            [220.0, 261.63, 329.63],
            [174.61, 220.0, 261.63],
            [261.63, 329.63, 392.00],
            [196.00, 246.94, 293.66],
        ];

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let t_phrase = t % phrase_sec;
            let beat_idx = (t_phrase / beat_sec).floor() as usize;
            let in_beat = t_phrase - beat_idx as f64 * beat_sec;
            let bar_idx = (beat_idx / 4) % 4;
            let beat_in_bar = beat_idx % 4;

            let kick_amp = if beat_in_bar == 0 { 0.55 } else { 0.34 };
            let kick_env = (-in_beat * 28.0).exp();
            let kick_freq = 55.0 + 110.0 * (-in_beat * 45.0).exp();
            let kick = (2.0 * PI * kick_freq * in_beat).sin() * kick_env * kick_amp;

            let chord_env = 0.35 + 0.65 * (-in_beat * 4.0).exp();
            let chord = chords[bar_idx];
            let mut pad_l = 0.0;
            let mut pad_r = 0.0;
            for (k, &freq) in chord.iter().enumerate() {
                let ph = 2.0 * PI * freq * t_phrase;
                pad_l += ph.sin() * (0.14 - k as f64 * 0.015);
                pad_r += (ph + 0.25 * (k as f64 + 1.0)).sin() * (0.14 - k as f64 * 0.015);
            }

            left[i] = (kick + pad_l * chord_env).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + pad_r * chord_env).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let result = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("analysis ok");
        assert_result_finite(&result);

        assert!(
            (result.bpm - bpm_true).abs() <= 1.5,
            "expected BPM near {bpm_true}, got {}",
            result.bpm
        );
        assert_eq!(result.beats_per_bar, 4, "expected 4/4 meter");

        let best = &result.candidates[0];
        let phrases = (best.loop_duration / phrase_sec).round().max(1.0);
        let expected_dur = phrases * phrase_sec;
        assert!(
            (best.loop_duration - expected_dur).abs() <= 0.15,
            "expected loop duration near {expected_dur:.3}s (phrases={phrases}), got {:.3}s",
            best.loop_duration
        );
        assert!(
            best.confidence >= 70,
            "expected high confidence on periodic track, got {}",
            best.confidence
        );
    }

    #[test]
    fn find_musical_loops_respects_cancellation() {
        let sr = 44_100u32;
        let audio = make_audio(vec![vec![0.1; sr as usize * 4]], sr);
        let cancel = AtomicBool::new(true);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {});
        assert!(matches!(res, Err(AppError::Cancelled)));
    }

    #[test]
    fn electronic_edm_128bpm_locks_drop_phase_and_avoids_buildup() {
        let sr = 44_100u32;
        let bpm_true = 128.0f64;
        let beat_sec = 60.0 / bpm_true;
        let bar_sec = beat_sec * 4.0;
        let phrase_sec = bar_sec * 4.0;
        let duration_sec = phrase_sec * 3.0;
        let total = (duration_sec * sr as f64).round() as usize;

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];

        let chord = [174.61f64, 207.65, 261.63, 349.23];
        let mut lcg = 0x1234_5678u64;

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let in_drop = t >= phrase_sec;
            let t_local = t % phrase_sec;
            let beat_idx = (t_local / beat_sec).floor() as usize;
            let in_beat = t_local - beat_idx as f64 * beat_sec;
            let in_eighth = t_local % (beat_sec * 0.5);

            let sidechain = if in_drop {
                (1.0 - (-in_beat * 18.0).exp()).clamp(0.12, 1.0)
            } else {
                0.65
            };
            let mut saw_l = 0.0;
            let mut saw_r = 0.0;
            for (k, &f) in chord.iter().enumerate() {
                let ph = 2.0 * PI * f * t_local;
                saw_l += (ph.sin() + 0.5 * (2.0 * ph).sin() + 0.25 * (3.0 * ph).sin()) * 0.06;
                saw_r += ((ph + 0.4 * (k + 1) as f64).sin()
                    + 0.5 * (2.0 * ph + 0.3).sin()
                    + 0.25 * (3.0 * ph).sin())
                    * 0.06;
            }

            let (kick, sub, hat) = if in_drop {
                let kick_env = (-in_beat * 36.0).exp();
                let kick_f = 48.0 + 135.0 * (-in_beat * 55.0).exp();
                let k = (2.0 * PI * kick_f * in_beat).sin() * kick_env * 0.62;
                let s = (2.0 * PI * 58.27 * t_local).sin() * sidechain * 0.34;
                let hat_env = if in_eighth > beat_sec * 0.22 {
                    (-((in_eighth - beat_sec * 0.22) * 90.0)).exp()
                } else {
                    0.0
                };
                let h = lcg_noise(&mut lcg) * hat_env * 0.14;
                (k, s, h)
            } else {
                let ramp = (t / phrase_sec).clamp(0.0, 1.0);
                let h = lcg_noise(&mut lcg) * (0.04 + 0.12 * ramp);
                (0.0, 0.0, h)
            };

            let gain = if in_drop { 1.0 } else { 0.52 };
            left[i] = ((kick + sub + saw_l * sidechain * gain + hat).clamp(-0.98, 0.98)) as f32;
            right[i] = ((kick + sub + saw_r * sidechain * gain + hat).clamp(-0.98, 0.98)) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("edm ok");
        let best = &res.candidates[0];
        let preview = compute_seam_preview(
            &audio.channels,
            sr,
            best.start,
            best.end,
            best.crossfade_ms,
            best.curve,
        )
        .expect("preview");

        assert!((res.bpm - 128.0).abs() <= 1.5, "EDM BPM wrong: {}", res.bpm);
        assert!(
            best.start >= phrase_sec - 0.5,
            "EDM loop started in buildup ({:.3}s) instead of drop (>={:.3}s)",
            best.start,
            phrase_sec
        );
        assert!(
            (best.loop_duration - phrase_sec).abs() <= 0.08,
            "EDM loop duration drifted: {:.4}s vs {:.4}s",
            best.loop_duration,
            phrase_sec
        );
        assert!(
            preview.phase_correlation >= 0.85,
            "EDM seam phase correlation too low: {:.3}",
            preview.phase_correlation
        );
        assert!(
            best.confidence >= 85,
            "EDM drop confidence unexpectedly low: {}",
            best.confidence
        );
    }

    #[test]
    fn vocal_track_avoids_cutting_mid_phrase_and_prefers_breath_boundaries() {
        let sr = 44_100u32;
        let bpm_true = 112.0f64;
        let beat_sec = 60.0 / bpm_true;
        let bar_sec = beat_sec * 4.0;
        let phrase_sec = bar_sec * 4.0;
        let duration_sec = phrase_sec * 2.5;
        let total = (duration_sec * sr as f64).round() as usize;

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let t_phrase = t % phrase_sec;
            let in_beat = t % beat_sec;

            let kick = (2.0 * PI * 60.0 * in_beat).sin() * (-in_beat * 26.0).exp() * 0.28;
            let pad_l = (2.0 * PI * 220.0 * t_phrase).sin() * 0.14
                + (2.0 * PI * 329.63 * t_phrase).sin() * 0.10;
            let pad_r = (2.0 * PI * 220.0 * t_phrase + 1.4).sin() * 0.14
                + (2.0 * PI * 329.63 * t_phrase + 1.8).sin() * 0.10;

            let vocal_env = if t_phrase >= 0.20 && t_phrase <= phrase_sec - 0.30 {
                let attack = ((t_phrase - 0.20) / 0.08).clamp(0.0, 1.0);
                let release = ((phrase_sec - 0.30 - t_phrase) / 0.08).clamp(0.0, 1.0);
                attack * release
            } else {
                0.0
            };
            let f0 = 330.0
                + 40.0 * (2.0 * PI * 0.35 * t_phrase).sin()
                + 4.0 * (2.0 * PI * 5.5 * t).sin();
            let vocal = vocal_env
                * 0.38
                * ((2.0 * PI * f0 * t_phrase).sin() * 0.50
                    + (2.0 * PI * 2.0 * f0 * t_phrase).sin() * 0.32
                    + (2.0 * PI * 3.0 * f0 * t_phrase).sin() * 0.18);

            left[i] = (kick + pad_l + vocal).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + pad_r + vocal).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("vocal ok");
        let best = &res.candidates[0];
        let start_in_phrase = best.start % phrase_sec;
        let dist_to_breath = start_in_phrase.min(phrase_sec - start_in_phrase);

        assert!(
            dist_to_breath <= 0.45,
            "Vocal loop cut mid-singing (regime={:?}, bpm={:.1}, beats={}, start={:.3}s, end={:.3}s, dur={:.3}s, phrase={:.3}s, dist_to_breath={:.3}s, vocal_risk={:.3}, conf={}, top3={:?})",
            res.regime,
            res.bpm,
            res.beat_times.len(),
            best.start,
            best.end,
            best.loop_duration,
            phrase_sec,
            dist_to_breath,
            best.seam_metrics.vocal_cut_risk,
            best.confidence,
            res.candidates
                .iter()
                .take(3)
                .map(|c| (
                    (c.start * 100.0).round() / 100.0,
                    (c.end * 100.0).round() / 100.0,
                    c.confidence,
                    (c.seam_metrics.vocal_cut_risk * 100.0).round() / 100.0,
                ))
                .collect::<Vec<_>>()
        );
        assert!(
            (best.loop_duration - phrase_sec).abs() <= 0.12
                || (best.loop_duration - phrase_sec * 2.0).abs() <= 0.15,
            "Vocal loop duration didn't respect 4-bar vocal phrase: {:.3}s vs {:.3}s",
            best.loop_duration,
            phrase_sec
        );
    }

    #[test]
    fn electronic_dnb_174bpm_tracks_fast_tempo_and_locks_phase() {
        let sr = 44_100u32;
        let bpm_true = 174.0f64;
        let beat_sec = 60.0 / bpm_true;
        let phrase_sec = beat_sec * 16.0;
        let duration_sec = phrase_sec * 3.0;
        let total = (duration_sec * sr as f64).round() as usize;

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];
        let mut lcg = 0x9876_5432u64;

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let tp = t % phrase_sec;
            let beat_idx = (tp / beat_sec).floor() as usize;
            let in_beat = tp - beat_idx as f64 * beat_sec;
            let beat_in_bar = beat_idx % 4;

            let kick = if beat_in_bar == 0 || beat_in_bar == 2 {
                (2.0 * PI * (50.0 + 120.0 * (-in_beat * 65.0).exp()) * in_beat).sin()
                    * (-in_beat * 40.0).exp()
                    * 0.55
            } else {
                0.0
            };
            let snare = if beat_in_bar == 1 || beat_in_bar == 3 {
                (lcg_noise(&mut lcg) * 0.35 + (2.0 * PI * 210.0 * in_beat).sin() * 0.25)
                    * (-in_beat * 34.0).exp()
            } else {
                0.0
            };
            let reese_l =
                (2.0 * PI * 55.0 * tp).sin() * 0.28 + (2.0 * PI * 110.4 * tp).sin() * 0.10;
            let reese_r =
                (2.0 * PI * 55.0 * tp).sin() * 0.28 + (2.0 * PI * 109.6 * tp).sin() * 0.10;

            left[i] = (kick + snare + reese_l).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + snare + reese_r).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("dnb ok");
        let best = &res.candidates[0];
        let preview = compute_seam_preview(
            &audio.channels,
            sr,
            best.start,
            best.end,
            best.crossfade_ms,
            best.curve,
        )
        .expect("preview");

        assert!(
            (res.bpm - 174.0).abs() <= 2.5,
            "DnB BPM fell to half-time or drifted: {}",
            res.bpm
        );
        assert!(
            preview.phase_correlation >= 0.85,
            "DnB seam phase correlation too low: {:.3} (start={:.4}s, end={:.4}s, dur={:.4}s vs phrase={:.4}s, xfade={:.1}ms, sub_corr={:.3}, bars={:?}, regime={:?})",
            preview.phase_correlation,
            best.start,
            best.end,
            best.loop_duration,
            phrase_sec,
            best.crossfade_ms,
            best.seam_metrics.sub_bass_corr,
            best.bars,
            res.regime
        );
    }

    #[test]
    fn vocal_track_different_verses_avoids_mid_word_cut() {
        let sr = 44_100u32;
        let bpm_true = 116.0f64;
        let beat_sec = 60.0 / bpm_true;
        let bar_sec = beat_sec * 4.0;
        let phrase_sec = bar_sec * 4.0;
        let duration_sec = phrase_sec * 3.0;
        let total = (duration_sec * sr as f64).round() as usize;

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];

        let phrase_base_f0 = [329.63f64, 392.00, 349.23];
        for i in 0..total {
            let t = i as f64 / sr as f64;
            let phrase_idx = ((t / phrase_sec).floor() as usize).min(2);
            let tp = t - phrase_idx as f64 * phrase_sec;
            let in_beat = t % beat_sec;

            let kick = (2.0 * PI * 62.0 * in_beat).sin() * (-in_beat * 28.0).exp() * 0.28;
            let t_bar = t % bar_sec;
            let pad_l =
                (2.0 * PI * 220.0 * t_bar).sin() * 0.14 + (2.0 * PI * 261.63 * t_bar).sin() * 0.10;
            let pad_r = (2.0 * PI * 220.0 * t_bar + 1.5).sin() * 0.14
                + (2.0 * PI * 261.63 * t_bar + 1.9).sin() * 0.10;

            let vocal_env = if tp >= 0.25 && tp <= phrase_sec - 0.35 {
                let a = ((tp - 0.25) / 0.08).clamp(0.0, 1.0);
                let r = ((phrase_sec - 0.35 - tp) / 0.08).clamp(0.0, 1.0);
                a * r
            } else {
                0.0
            };
            let f0 = phrase_base_f0[phrase_idx] + 35.0 * (2.0 * PI * 0.4 * tp).sin();
            let vocal = vocal_env
                * 0.42
                * ((2.0 * PI * f0 * tp).sin() * 0.50
                    + (2.0 * PI * 2.0 * f0 * tp).sin() * 0.32
                    + (2.0 * PI * 3.0 * f0 * tp).sin() * 0.18);

            left[i] = (kick + pad_l + vocal).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + pad_r + vocal).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("vocal verses ok");
        let best = &res.candidates[0];
        let s_mod = best.start % phrase_sec;
        let e_mod = best.end % phrase_sec;
        let s_dist = s_mod.min(phrase_sec - s_mod);
        let e_dist = e_mod.min(phrase_sec - e_mod);

        assert!(
            s_dist <= 0.45 && e_dist <= 0.45,
            "Cut mid-vocal across different verses: start={:.3}s (dist {:.3}s), end={:.3}s (dist {:.3}s)",
            best.start,
            s_dist,
            best.end,
            e_dist
        );
    }

    #[test]
    fn beatless_ambient_pad_finds_smooth_long_crossfade_loop() {
        let sr = 44_100u32;
        let dur = 18.0f64;
        let total = (dur * sr as f64) as usize;
        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];
        let freqs = [110.0f64, 164.81, 220.0, 277.18, 329.63];

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let swell = 0.60 + 0.35 * (2.0 * PI * t / 6.0).sin();
            let mut l = 0.0;
            let mut r = 0.0;
            for (k, &f) in freqs.iter().enumerate() {
                let ph = 2.0 * PI * f * t;
                let w = 0.14 / (1.0 + 0.25 * k as f64);
                l += ph.sin() * w;
                r += (ph + 0.35 * (k + 1) as f64).sin() * w;
            }
            left[i] = (l * swell) as f32;
            right[i] = (r * swell) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("ambient ok");
        assert_result_finite(&res);
        assert_eq!(res.regime, AnalysisRegime::BeatlessContinuous);

        let best = &res.candidates[0];
        assert!(
            best.crossfade_ms >= 100.0,
            "Ambient loop should use smooth adaptive crossfade (>=100 ms), got {} ms",
            best.crossfade_ms
        );
        assert!(
            best.seam_metrics.energy_jump_db <= 1.5,
            "Ambient seam energy jump too large: {:.2} dB",
            best.seam_metrics.energy_jump_db
        );
        assert!(
            best.seam_metrics.spectral_dist <= 0.18,
            "Ambient seam spectral dist too high: {:.3}",
            best.seam_metrics.spectral_dist
        );
    }

    #[test]
    fn odd_meter_5_4_and_7_8_find_bar_aligned_loops() {
        let sr = 44_100u32;
        let bpm = 120.0f64;
        let beat_sec = 60.0 / bpm;
        let bpb = 5usize;
        let bar_sec = beat_sec * bpb as f64;
        let phrase_sec = bar_sec * 2.0;
        let dur = phrase_sec * 3.0;
        let total = (dur * sr as f64).round() as usize;

        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];
        let bar_roots = [146.83f64, 196.00]; // D3, G3
        for i in 0..total {
            let t = i as f64 / sr as f64;
            let tp = t % phrase_sec;
            let beat_idx = (tp / beat_sec).floor() as usize;
            let in_beat = tp - beat_idx as f64 * beat_sec;
            let bar_idx = (beat_idx / bpb) % 2;
            let bib = beat_idx % bpb;

            let kick = if bib == 0 {
                (2.0 * PI * 58.0 * in_beat).sin() * (-in_beat * 26.0).exp() * 0.62
            } else if bib == 3 {
                (2.0 * PI * 72.0 * in_beat).sin() * (-in_beat * 28.0).exp() * 0.40
            } else {
                (2.0 * PI * 190.0 * in_beat).sin() * (-in_beat * 36.0).exp() * 0.18
            };
            let root = bar_roots[bar_idx];
            let pad_l =
                (2.0 * PI * root * tp).sin() * 0.18 + (2.0 * PI * root * 1.5 * tp).sin() * 0.12;
            let pad_r = (2.0 * PI * root * tp + 0.5).sin() * 0.18
                + (2.0 * PI * root * 1.5 * tp + 0.8).sin() * 0.12;
            left[i] = (kick + pad_l).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + pad_r).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("5/4 ok");
        assert_result_finite(&res);
        assert_eq!(
            res.beats_per_bar, 5,
            "expected 5/4 meter, got {}",
            res.beats_per_bar
        );
        let best = &res.candidates[0];
        assert_eq!(
            best.seam_metrics.bar_phase_err, 0,
            "5/4 loop must preserve bar phase"
        );
        assert!(
            best.seam_metrics.sub_bass_corr >= 0.80,
            "5/4 sub-bass correlation too low: {:.3} (start={:.4}s, end={:.4}s, dur={:.4}s vs phrase={:.4}s, xfade={:.1}ms, bars={:?}, regime={:?})",
            best.seam_metrics.sub_bass_corr,
            best.start,
            best.end,
            best.loop_duration,
            phrase_sec,
            best.crossfade_ms,
            best.bars,
            res.regime
        );
    }

    #[test]
    fn silence_margins_and_fade_out_tail_are_avoided() {
        let sr = 44_100u32;
        let bpm = 124.0f64;
        let beat_sec = 60.0 / bpm;
        let phrase_sec = beat_sec * 8.0;
        let lead_silence = 2.0;
        let music_dur = phrase_sec * 3.0;
        let tail_silence = 3.0;
        let total = ((lead_silence + music_dur + tail_silence) * sr as f64).round() as usize;
        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];

        for i in 0..total {
            let t = i as f64 / sr as f64;
            if t < lead_silence || t >= lead_silence + music_dur {
                continue;
            }
            let tm = t - lead_silence;
            let tp = tm % phrase_sec;
            let in_beat = tp % beat_sec;
            let fade_tail = if tm > music_dur - 1.5 {
                ((music_dur - tm) / 1.5).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let kick = (2.0 * PI * 56.0 * in_beat).sin() * (-in_beat * 28.0).exp() * 0.50;
            let synth = (2.0 * PI * 220.0 * tp).sin() * 0.22 + (2.0 * PI * 330.0 * tp).sin() * 0.14;
            left[i] = ((kick + synth) * fade_tail) as f32;
            right[i] = ((kick + synth * 0.95) * fade_tail) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cancel = AtomicBool::new(false);
        let res = find_musical_loops(&audio, &cancel, &|_, _| {}).expect("tails ok");
        assert_result_finite(&res);
        let best = &res.candidates[0];
        assert!(
            best.start >= lead_silence - 0.25 && best.end <= lead_silence + music_dur - 0.5,
            "Loop spilled into silent margins/fade-out tail: {:.2}..{:.2}s",
            best.start,
            best.end
        );
    }

    #[test]
    #[ignore = "Reproducible 180s 44.1kHz stereo wall-clock benchmark; run with --release -- --ignored --nocapture"]
    fn bench_180s_stereo_44k1_wall_clock() {
        let sr = 44_100u32;
        let duration_sec = 180.0f64;
        let total = (duration_sec * sr as f64).round() as usize;
        let bpm = 124.0f64;
        let beat_sec = 60.0 / bpm;
        let bar_sec = beat_sec * 4.0;
        let phrase_sec = bar_sec * 4.0;
        let chords: [[f64; 3]; 4] = [
            [220.0, 261.63, 329.63],
            [174.61, 220.0, 261.63],
            [261.63, 329.63, 392.0],
            [196.0, 246.94, 293.66],
        ];
        let mut left = vec![0.0f32; total];
        let mut right = vec![0.0f32; total];
        let mut lcg = 0x1234_5678u64;
        let two_pi = 2.0 * PI;

        for i in 0..total {
            let t = i as f64 / sr as f64;
            let t_phrase = t % phrase_sec;
            let beat_idx = (t_phrase / beat_sec).floor() as usize;
            let in_beat = t_phrase - beat_idx as f64 * beat_sec;
            let bar_idx = (beat_idx / 4) % 4;
            let bib = beat_idx % 4;

            let kick_amp = if bib == 0 { 0.52 } else { 0.32 };
            let kick_env = (-in_beat * 28.0).exp();
            let kick_freq = 55.0 + 110.0 * (-in_beat * 45.0).exp();
            let kick = (two_pi * kick_freq * in_beat).sin() * kick_env * kick_amp;
            let sub = (two_pi * 55.0 * t_phrase).sin() * 0.22;

            let chord_env = 0.35 + 0.65 * (-in_beat * 4.0).exp();
            let chord = chords[bar_idx];
            let mut pad_l = 0.0;
            let mut pad_r = 0.0;
            for (k, &freq) in chord.iter().enumerate() {
                let ph = two_pi * freq * t_phrase;
                let w = 0.12 - k as f64 * 0.015;
                pad_l += ph.sin() * w;
                pad_r += (ph + 0.28 * (k + 1) as f64).sin() * w;
            }

            let vocal = if t_phrase >= 0.3 && t_phrase <= phrase_sec - 0.4 {
                let a = ((t_phrase - 0.3) / 0.08).min(1.0);
                let r = ((phrase_sec - 0.4 - t_phrase) / 0.08).min(1.0);
                let f0 = 330.0
                    + 35.0 * (two_pi * 0.35 * t_phrase).sin()
                    + 4.0 * (two_pi * 5.5 * t).sin();
                a * r
                    * 0.24
                    * (0.5 * (two_pi * f0 * t_phrase).sin()
                        + 0.32 * (two_pi * 2.0 * f0 * t_phrase).sin()
                        + 0.18 * (two_pi * 3.0 * f0 * t_phrase).sin())
            } else {
                0.0
            };

            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0;
            let hat_env = (-((t_phrase % (beat_sec * 0.5)) * 80.0)).exp();
            let hat = noise * hat_env * 0.08;

            left[i] = (kick + sub + pad_l * chord_env + vocal + hat).clamp(-0.98, 0.98) as f32;
            right[i] = (kick + sub + pad_r * chord_env + vocal + hat).clamp(-0.98, 0.98) as f32;
        }

        let audio = make_audio(vec![left, right], sr);
        let cfg = AnalysisConfig::default();
        let cancel = AtomicBool::new(false);
        let threads = crate::par::current_num_threads();

        let mut times_ms = Vec::with_capacity(3);
        let mut last_res = None;
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            let res = find_musical_loops_with_config(&audio, &cfg, &cancel, &|_, _| {})
                .expect("benchmark analysis ok");
            times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            last_res = Some(res);
        }
        let mut sorted = times_ms.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median_ms = sorted[sorted.len() / 2];
        let res = last_res.expect("result");
        let best = &res.candidates[0];
        println!(
            "BENCH 180s 44.1kHz stereo | threads={threads} | runs_ms={times_ms:.1?} | median_ms={median_ms:.1} | bpm={:.2} meter={}/4 regime={:?} candidates={} top_conf={} top_dur={:.3}s",
            res.bpm,
            res.beats_per_bar,
            res.regime,
            res.candidates.len(),
            best.confidence,
            best.loop_duration
        );
        assert_result_finite(&res);
        assert!(!res.candidates.is_empty());
    }

    #[test]
    fn find_musical_loops_emits_only_canonical_ascii_stage_keys() {
        use std::collections::HashSet;
        use std::sync::Mutex;

        assert_eq!(ANALYSIS_STAGE_KEYS.len(), 10);
        let unique: HashSet<&str> = ANALYSIS_STAGE_KEYS.iter().copied().collect();
        assert_eq!(unique.len(), 10, "stage keys must be unique");
        for &key in ANALYSIS_STAGE_KEYS {
            assert!(key.is_ascii(), "stage key must be ASCII: {key}");
        }

        let sr = 44_100u32;
        let beat_sec = 0.5;
        let total = sr as usize * 10;
        let mut ch = vec![0.0f32; total];
        for (i, sample) in ch.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let in_beat = t % beat_sec;
            let kick = (2.0 * PI * 65.0 * in_beat).sin() * (-in_beat * 20.0).exp() * 0.5;
            let pad = (2.0 * PI * 220.0 * t).sin() * 0.25;
            *sample = (kick + pad) as f32;
        }
        let audio = make_audio(vec![ch.clone(), ch], sr);
        let cancel = AtomicBool::new(false);
        let recorded: Mutex<Vec<(f32, String)>> = Mutex::new(Vec::new());

        let res = find_musical_loops(&audio, &cancel, &|progress, stage| {
            recorded
                .lock()
                .expect("record progress")
                .push((progress, stage.to_string()));
        })
        .expect("analysis ok");
        assert_result_finite(&res);

        let events = recorded.into_inner().expect("recorded events");
        assert!(!events.is_empty(), "analysis must emit progress events");
        for (progress, stage) in &events {
            assert!(
                progress.is_finite() && (0.0..=1.0).contains(progress),
                "progress out of bounds: {progress}"
            );
            assert!(stage.is_ascii(), "emitted stage must be ASCII: {stage}");
            assert!(
                ANALYSIS_STAGE_KEYS.contains(&stage.as_str()),
                "emitted stage '{stage}' not in ANALYSIS_STAGE_KEYS"
            );
        }

        let emitted: HashSet<&str> = events.iter().map(|(_, s)| s.as_str()).collect();
        for required in [
            "preparing",
            "features",
            "hpss",
            "chromaVocal",
            "tempo",
            "candidates",
            "seamAlign",
            "ranking",
            "done",
        ] {
            assert!(
                emitted.contains(required),
                "expected analysis to emit stage '{required}', got {emitted:?}"
            );
        }
        assert_eq!(
            events.last().map(|(_, s)| s.as_str()),
            Some("done"),
            "final emitted stage must be 'done'"
        );
    }
}

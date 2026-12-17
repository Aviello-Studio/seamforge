use std::sync::atomic::AtomicBool;

use super::scoring::{PairScoringContext, discover_and_score_pairs, select_diverse_candidates};
use super::{TransitionAnalysisResult, TransitionConfig, resolve_speed_ratio_octave_aware};
use crate::dsp::cache::{TrackAnalysisCache, extract_features_and_rhythm_cached};
use crate::dsp::features::{ExtractedFeatures, main_frame_size};
use crate::dsp::key::{KeyMode, MusicalKey, camelot_distance, estimate_key_from_frames};
use crate::dsp::math::check_cancelled;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::{AnalysisMode, AnalysisRegime, AnalysisStage, ProgressCallback};
use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};

pub(super) struct TrackSummary {
    pub duration: f64,
    pub bpm: Option<f64>,
    pub beats_per_bar: u32,
    pub downbeat_offset: usize,
    pub beat_times: Vec<f64>,
    pub key: MusicalKey,
    pub frames_per_sec: f64,
    pub rms_db: Vec<f32>,
    pub svad: Vec<f32>,
    pub chroma: Vec<[f32; 12]>,
}

pub fn analyze_transition(
    track_a: &AudioData,
    track_b: &AudioData,
    config: &TransitionConfig,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<TransitionAnalysisResult, AppError> {
    let mut cache_a = TrackAnalysisCache::default();
    let mut cache_b = TrackAnalysisCache::default();
    analyze_transition_with_cache(
        track_a,
        track_b,
        config,
        &mut cache_a,
        &mut cache_b,
        cancel,
        on_progress,
    )
}

pub fn analyze_transition_with_cache(
    track_a: &AudioData,
    track_b: &AudioData,
    config: &TransitionConfig,
    cache_a: &mut TrackAnalysisCache,
    cache_b: &mut TrackAnalysisCache,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<TransitionAnalysisResult, AppError> {
    validate_track(track_a)?;
    validate_track(track_b)?;
    check_cancelled(cancel)?;
    on_progress(0.02, AnalysisStage::Preparing);

    let sum_a = analyze_single_track(track_a, cache_a, cancel, &|p, stage| {
        on_progress(0.02 + 0.42 * p.clamp(0.0, 1.0), stage);
    })?;
    check_cancelled(cancel)?;

    let sum_b = analyze_single_track(track_b, cache_b, cancel, &|p, stage| {
        on_progress(0.44 + 0.42 * p.clamp(0.0, 1.0), stage);
    })?;
    check_cancelled(cancel)?;
    on_progress(0.88, AnalysisStage::Candidates);

    let raw_camelot_dist = camelot_distance(&sum_a.key, &sum_b.key);
    let pitch_shift_b = choose_pitch_shift(&sum_a.key, &sum_b.key, config.enable_key_match);
    let shifted_key_b = transpose_key(&sum_b.key, pitch_shift_b);
    let eff_camelot_dist = camelot_distance(&sum_a.key, &shifted_key_b);

    let (speed_ratio_b, tempo_score, target_bpm) = compute_tempo_alignment(
        sum_a.bpm,
        sum_b.bpm,
        config.enable_tempo_ramp,
        config.clamped_max_stretch_pct(),
    );

    let ctx = PairScoringContext {
        sum_a: &sum_a,
        sum_b: &sum_b,
        style: config.style,
        target_bpm,
        speed_ratio_b,
        pitch_shift_b,
        eff_camelot_dist,
        tempo_score,
    };
    let scored = discover_and_score_pairs(&ctx, config.clamped_overlap_bars(), cancel)?;

    on_progress(0.95, AnalysisStage::Ranking);
    let candidates = select_diverse_candidates(&ctx, scored);

    on_progress(1.0, AnalysisStage::Done);
    Ok(TransitionAnalysisResult {
        bpm_a: sum_a.bpm.map(round_tenth),
        bpm_b: sum_b.bpm.map(round_tenth),
        key_a: sum_a.key,
        key_b: sum_b.key,
        camelot_distance: raw_camelot_dist,
        recommended_pitch_shift_b: pitch_shift_b,
        duration_a_sec: sum_a.duration,
        duration_b_sec: sum_b.duration,
        beat_times_a: sum_a.beat_times,
        beat_times_b: sum_b.beat_times,
        candidates,
    })
}

fn validate_track(data: &AudioData) -> Result<(), AppError> {
    let frames = validate_uniform_channels(&data.channels)?;
    if data.channels.is_empty() || frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    Ok(())
}

fn analyze_single_track(
    data: &AudioData,
    cache: &mut TrackAnalysisCache,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<TrackSummary, AppError> {
    let total_frames = data.frame_count();
    let duration = total_frames as f64 / data.sample_rate as f64;
    let min_frame = main_frame_size(data.sample_rate);

    if total_frames < min_frame || duration < 0.6 {
        return Ok(TrackSummary {
            duration,
            bpm: None,
            beats_per_bar: 4,
            downbeat_offset: 0,
            beat_times: Vec::new(),
            key: MusicalKey::new(0, KeyMode::Major, 0.0),
            frames_per_sec: 1.0,
            rms_db: Vec::new(),
            svad: Vec::new(),
            chroma: Vec::new(),
        });
    }

    let (feat, rhythm) = extract_features_and_rhythm_cached(
        data,
        AnalysisMode::Auto,
        cache,
        cancel,
        on_progress,
        0.10,
        0.55,
    )?;

    let key = estimate_key_from_frames(&feat.frames);
    Ok(pack_track_summary(duration, &feat, &rhythm, key))
}

fn pack_track_summary(
    duration: f64,
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    key: MusicalKey,
) -> TrackSummary {
    let bpm = if rhythm.regime != AnalysisRegime::BeatlessContinuous
        && rhythm.bpm.is_finite()
        && rhythm.bpm > 20.0
    {
        Some(rhythm.bpm)
    } else {
        None
    };
    let rms_db = feat.frames.iter().map(|f| f.rms_db).collect();
    let svad = feat.frames.iter().map(|f| f.svad).collect();
    let chroma = feat.frames.iter().map(|f| f.cens_chroma).collect();
    TrackSummary {
        duration,
        bpm,
        beats_per_bar: rhythm.beats_per_bar.max(1),
        downbeat_offset: rhythm.downbeat_offset,
        beat_times: rhythm.beat_times.clone(),
        key,
        frames_per_sec: feat.frames_per_sec.max(1.0),
        rms_db,
        svad,
        chroma,
    }
}

fn choose_pitch_shift(key_a: &MusicalKey, key_b: &MusicalKey, enable_key_match: bool) -> i8 {
    if !enable_key_match || key_a.confidence <= 0.05 || key_b.confidence <= 0.05 {
        return 0;
    }
    let mut best_shift = 0i8;
    let mut best_dist = camelot_distance(key_a, key_b);
    for shift in [-1i8, 1, -2, 2] {
        let candidate = transpose_key(key_b, shift);
        let dist = camelot_distance(key_a, &candidate);
        if dist < best_dist {
            best_dist = dist;
            best_shift = shift;
        }
    }
    best_shift
}

fn transpose_key(key: &MusicalKey, semitones: i8) -> MusicalKey {
    let shifted_tonic = (key.tonic as i16 + semitones as i16).rem_euclid(12) as u8;
    MusicalKey::new(shifted_tonic, key.mode, key.confidence)
}

fn compute_tempo_alignment(
    bpm_a: Option<f64>,
    bpm_b: Option<f64>,
    enable_tempo_ramp: bool,
    max_stretch_pct: f64,
) -> (f64, f32, Option<f64>) {
    match (bpm_a, bpm_b) {
        (Some(a), Some(b)) => {
            let (ratio, eff_b) = resolve_speed_ratio_octave_aware(a, b);
            let stretch_pct = ((ratio - 1.0).abs() * 100.0).min(100.0);
            let norm = (stretch_pct / max_stretch_pct.max(1.0)).clamp(0.0, 2.0);
            let score = (1.0 - 0.55 * norm.min(1.0) - 0.45 * (norm - 1.0).max(0.0)).clamp(0.0, 1.0);
            let target = if enable_tempo_ramp {
                Some(round_tenth(eff_b))
            } else {
                Some(round_tenth(a))
            };
            (ratio, score as f32, target)
        }
        (Some(a), None) => (1.0, 0.75, Some(round_tenth(a))),
        (None, Some(b)) => (1.0, 0.75, Some(round_tenth(b))),
        (None, None) => (1.0, 0.80, None),
    }
}

fn round_tenth(val: f64) -> f64 {
    (val * 10.0).round() / 10.0
}

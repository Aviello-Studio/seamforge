use std::sync::atomic::AtomicBool;

use crate::dsp::features::{
    ExtractedFeatures, extract_features_with_progress, main_frame_size, precondition_audio,
};
use crate::dsp::key::{
    KeyMode, MusicalKey, camelot_distance, estimate_key_from_frames, optimal_semitone_shift,
};
use crate::dsp::math::check_cancelled;
use crate::dsp::rhythm::{RhythmAnalysis, analyze_rhythm};
use crate::dsp::types::{
    AnalysisMode, AnalysisRegime, AnalysisStage, ProgressCallback, SILENCE_FLOOR_DB,
};
use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};

use super::score::{
    CandidateQuery, resolve_tempo_for_role, score_candidate, select_diverse_candidates,
};
use super::{MashupAnalysisResult, MashupConfig, MashupRole};

const BAR_OFFSETS: [i32; 7] = [0, -1, 1, -2, 2, -4, 4];

pub(super) struct BeatSummary {
    pub(super) chroma: [f32; 12],
    pub(super) onset: f32,
    pub(super) bands4: [f32; 4],
    pub(super) svad: f32,
}

pub(super) struct TrackProfile {
    pub(super) duration_sec: f64,
    pub(super) bpm: Option<f64>,
    pub(super) raw_bpm: f64,
    pub(super) beats_per_bar: usize,
    pub(super) downbeat_offset: usize,
    pub(super) downbeat_time_sec: f64,
    pub(super) key: MusicalKey,
    pub(super) global_chroma: [f32; 12],
    pub(super) global_bands4: [f32; 4],
    pub(super) vocal_density: f32,
    pub(super) beats: Vec<BeatSummary>,
}

/// Analyzes two tracks for mashup compatibility across pitch shifts, bar-aligned phrase offsets,
/// and vocal/backing role assignments, returning ranked diverse mashup candidates.
pub fn analyze_mashup(
    track_a: &AudioData,
    track_b: &AudioData,
    config: &MashupConfig,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
) -> Result<MashupAnalysisResult, AppError> {
    validate_track(track_a)?;
    validate_track(track_b)?;
    check_cancelled(cancel)?;
    on_progress(0.03, AnalysisStage::Preparing);

    let prof_a = extract_track_profile(track_a, cancel, 0.05, 0.42, on_progress)?;
    check_cancelled(cancel)?;
    let prof_b = extract_track_profile(track_b, cancel, 0.44, 0.80, on_progress)?;
    check_cancelled(cancel)?;

    on_progress(0.84, AnalysisStage::Candidates);
    let rec_role = recommend_role(&prof_a, &prof_b, config.role);
    let roles = build_candidate_roles(config.role, rec_role);
    let shifts = build_shift_pairs(&prof_a.key, &prof_b.key, config.clamped_max_pitch_shift());

    let mut raw_candidates = Vec::new();
    for &role in &roles {
        let (target_bpm, speed_a, speed_b) =
            resolve_tempo_for_role(prof_a.bpm, prof_b.bpm, role, config.allow_tempo_match);
        for &(shift_a, shift_b) in &shifts {
            for &bar_off in &BAR_OFFSETS {
                raw_candidates.push(score_candidate(
                    &prof_a,
                    &prof_b,
                    CandidateQuery {
                        role,
                        target_bpm,
                        speed_a,
                        speed_b,
                        shift_a,
                        shift_b,
                        bar_off,
                        recommended_role: rec_role,
                    },
                ));
            }
        }
    }

    check_cancelled(cancel)?;
    on_progress(0.94, AnalysisStage::Ranking);
    let candidates = select_diverse_candidates(raw_candidates, &prof_a, &prof_b, rec_role);
    let cam_dist = camelot_distance(&prof_a.key, &prof_b.key);

    on_progress(1.0, AnalysisStage::Done);
    Ok(MashupAnalysisResult {
        bpm_a: prof_a.bpm,
        bpm_b: prof_b.bpm,
        key_a: prof_a.key,
        key_b: prof_b.key,
        camelot_distance: cam_dist,
        duration_a_sec: prof_a.duration_sec,
        duration_b_sec: prof_b.duration_sec,
        candidates,
    })
}

fn validate_track(data: &AudioData) -> Result<usize, AppError> {
    let frames = validate_uniform_channels(&data.channels)?;
    if data.channels.is_empty() || frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    Ok(frames)
}

fn extract_track_profile(
    data: &AudioData,
    cancel: &AtomicBool,
    p_lo: f32,
    p_hi: f32,
    on_progress: &dyn ProgressCallback,
) -> Result<TrackProfile, AppError> {
    let total_frames = data.frame_count();
    let duration_sec = total_frames as f64 / data.sample_rate as f64;
    if total_frames < main_frame_size(data.sample_rate) || duration_sec < 0.6 {
        on_progress(p_hi, AnalysisStage::Tempo);
        return Ok(short_fallback_profile(duration_sec));
    }

    let pre = precondition_audio(&data.channels, data.sample_rate);
    let span = p_hi - p_lo;
    let feat = extract_features_with_progress(&pre, cancel, &|p, st| {
        on_progress(p_lo + p.clamp(0.0, 1.0) * 0.72 * span, st);
    })?;
    let key = estimate_key_from_frames(&feat.frames);

    check_cancelled(cancel)?;
    on_progress(p_lo + 0.78 * span, AnalysisStage::Tempo);
    let rhythm = analyze_rhythm(&pre, &feat, AnalysisMode::Auto, cancel)?;
    drop(pre);

    Ok(build_profile(duration_sec, key, &feat, &rhythm))
}

fn short_fallback_profile(duration_sec: f64) -> TrackProfile {
    TrackProfile {
        duration_sec,
        bpm: None,
        raw_bpm: 120.0,
        beats_per_bar: 4,
        downbeat_offset: 0,
        downbeat_time_sec: 0.0,
        key: MusicalKey::new(0, KeyMode::Major, 0.0),
        global_chroma: [1.0 / 12.0; 12],
        global_bands4: [0.25; 4],
        vocal_density: 0.0,
        beats: Vec::new(),
    }
}

fn build_profile(
    duration_sec: f64,
    key: MusicalKey,
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
) -> TrackProfile {
    let mut chroma_acc = [0.0f64; 12];
    let mut band_acc = [0.0f64; 4];
    let mut svad_sum = 0.0f64;
    let mut active_count = 0usize;

    for f in &feat.frames {
        if !f.rms_db.is_finite() || f.rms_db <= SILENCE_FLOOR_DB {
            continue;
        }
        let lin_w = 10.0f64.powf(f.rms_db.clamp(SILENCE_FLOOR_DB, 0.0) as f64 / 20.0);
        for (dst, &c) in chroma_acc.iter_mut().zip(&f.cens_chroma) {
            if c.is_finite() && c > 0.0 {
                *dst += c as f64 * lin_w;
            }
        }
        let b4 = bands4_db_to_power(&f.bands4);
        for (dst, &p) in band_acc.iter_mut().zip(&b4) {
            *dst += p as f64;
        }
        svad_sum += f.svad.clamp(0.0, 1.0) as f64;
        active_count += 1;
    }

    let global_chroma = l2_normalize_chroma(&chroma_acc);
    let global_bands4 = normalize_bands4(&band_acc);
    let vocal_density = if active_count > 0 {
        (svad_sum / active_count as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let beats = aggregate_beat_summaries(feat, rhythm);
    let bpm_opt = if rhythm.regime == AnalysisRegime::BeatlessContinuous
        || rhythm.bpm_confidence < 0.20
        || !rhythm.bpm.is_finite()
        || rhythm.bpm <= 20.0
    {
        None
    } else {
        Some((rhythm.bpm * 10.0).round() / 10.0)
    };
    let downbeat_offset = rhythm
        .downbeat_offset
        .min(rhythm.beat_times.len().saturating_sub(1));
    let downbeat_time_sec = rhythm
        .beat_times
        .get(downbeat_offset)
        .copied()
        .unwrap_or(0.0);

    TrackProfile {
        duration_sec,
        bpm: bpm_opt,
        raw_bpm: rhythm.bpm.clamp(50.0, 220.0),
        beats_per_bar: rhythm.beats_per_bar.clamp(2, 8) as usize,
        downbeat_offset,
        downbeat_time_sec,
        key,
        global_chroma,
        global_bands4,
        vocal_density,
        beats,
    }
}

fn aggregate_beat_summaries(feat: &ExtractedFeatures, rhythm: &RhythmAnalysis) -> Vec<BeatSummary> {
    let num_frames = feat.frames.len();
    let mut out = Vec::with_capacity(rhythm.beat_features.len());

    for (idx, bf) in rhythm.beat_features.iter().enumerate() {
        let f_start = bf.beat_frame.min(num_frames);
        let f_end = rhythm
            .beat_features
            .get(idx + 1)
            .map_or(num_frames, |next| next.beat_frame)
            .max(f_start + 1)
            .min(num_frames);

        let mut band_acc = [0.0f64; 4];
        let mut svad_acc = 0.0f64;
        let mut count = 0usize;
        for frame in &feat.frames[f_start..f_end] {
            let p = bands4_db_to_power(&frame.bands4);
            for (dst, &v) in band_acc.iter_mut().zip(&p) {
                *dst += v as f64;
            }
            svad_acc += frame.svad.clamp(0.0, 1.0) as f64;
            count += 1;
        }
        let chroma_f64: [f64; 12] = std::array::from_fn(|k| bf.chroma[k].max(0.0) as f64);
        let svad = if count > 0 {
            ((svad_acc / count as f64) as f32).max(bf.vocal_level.clamp(0.0, 1.0))
        } else {
            bf.vocal_level.clamp(0.0, 1.0)
        };
        out.push(BeatSummary {
            chroma: l2_normalize_chroma(&chroma_f64),
            onset: bf.onset.max(0.0),
            bands4: normalize_bands4(&band_acc),
            svad,
        });
    }
    out
}

fn recommend_role(a: &TrackProfile, b: &TrackProfile, requested: MashupRole) -> MashupRole {
    if b.vocal_density > a.vocal_density + 0.06 && b.vocal_density > 0.12 {
        MashupRole::ABeatBVocal
    } else if a.vocal_density > b.vocal_density + 0.06 && a.vocal_density > 0.12 {
        MashupRole::BBeatAVocal
    } else if a.vocal_density <= 0.12 && b.vocal_density <= 0.12 {
        MashupRole::HarmonicBlend
    } else if requested == MashupRole::Custom {
        MashupRole::ABeatBVocal
    } else {
        requested
    }
}

fn build_candidate_roles(requested: MashupRole, recommended: MashupRole) -> Vec<MashupRole> {
    let mut roles = vec![recommended];
    if !roles.contains(&requested) {
        roles.push(requested);
    }
    for alt in [
        MashupRole::ABeatBVocal,
        MashupRole::BBeatAVocal,
        MashupRole::HarmonicBlend,
    ] {
        if !roles.contains(&alt) {
            roles.push(alt);
        }
    }
    roles
}

fn build_shift_pairs(key_a: &MusicalKey, key_b: &MusicalKey, max_shift: i8) -> Vec<(i8, i8)> {
    let mut pairs: Vec<(i8, i8)> = Vec::new();
    for sb in -max_shift..=max_shift {
        pairs.push((0, sb));
    }
    let opt_b = optimal_semitone_shift(key_b, key_a, true);
    if opt_b.abs() >= 2 && opt_b.abs() <= max_shift.saturating_mul(2) {
        let sa = -(opt_b / 2);
        let sb = opt_b + sa;
        if sa.abs() <= max_shift && sb.abs() <= max_shift && !pairs.contains(&(sa, sb)) {
            pairs.push((sa, sb));
        }
    }
    let opt_a = optimal_semitone_shift(key_a, key_b, true);
    if opt_a.abs() <= max_shift && !pairs.contains(&(opt_a, 0)) {
        pairs.push((opt_a, 0));
    }
    pairs
}

fn bands4_db_to_power(bands4_db: &[f32; 4]) -> [f32; 4] {
    std::array::from_fn(|k| {
        let db = bands4_db[k];
        if db.is_finite() {
            10.0f32.powf(db.clamp(-90.0, 0.0) / 10.0)
        } else {
            0.0
        }
    })
}

fn normalize_bands4(acc: &[f64; 4]) -> [f32; 4] {
    let sum: f64 = acc.iter().sum();
    if sum <= 1e-12 {
        return [0.25; 4];
    }
    std::array::from_fn(|k| (acc[k] / sum) as f32)
}

fn l2_normalize_chroma(acc: &[f64; 12]) -> [f32; 12] {
    let norm = acc.iter().map(|&v| v * v).sum::<f64>().sqrt();
    if norm <= 1e-12 {
        return [1.0 / (12.0f32).sqrt(); 12];
    }
    std::array::from_fn(|k| (acc[k] / norm) as f32)
}

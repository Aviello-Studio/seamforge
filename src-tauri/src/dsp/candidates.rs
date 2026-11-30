use rayon::prelude::*;

use crate::dsp::features::{
    ExtractedFeatures, FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, chroma_cosine,
};
use crate::dsp::rhythm::{BeatFeature, RhythmAnalysis};
use crate::dsp::{AnalysisMode, AnalysisRegime};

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

#[derive(Clone)]
struct SuperFrame {
    time_sec: f64,
    chroma: [f32; 12],
    mfcc: [f32; NUM_MFCC],
    delta_mfcc: [f32; NUM_MFCC],
    contrast: [f32; NUM_CONTRAST],
    log_bands: [f32; NUM_BANDS],
    rms_db: f32,
    sub_bass_db: f32,
    vocal_cut: f32,
    consonant: f32,
    onset: f32,
}

pub(crate) fn mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    let mut sq = 0.0f64;
    for i in 1..NUM_MFCC {
        let d = (a[i] - b[i]) as f64;
        sq += d * d;
    }
    let rms_dist = (sq / (NUM_MFCC - 1) as f64).sqrt();
    (-rms_dist * 0.24).exp().clamp(0.0, 1.0)
}

pub(crate) fn delta_mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    let mut sq = 0.0f64;
    for i in 1..NUM_MFCC {
        let d = (a[i] - b[i]) as f64;
        sq += d * d;
    }
    let rms_dist = (sq / (NUM_MFCC - 1) as f64).sqrt();
    (-rms_dist * 0.55).exp().clamp(0.0, 1.0)
}

pub(crate) fn contrast_similarity(a: &[f32; NUM_CONTRAST], b: &[f32; NUM_CONTRAST]) -> f64 {
    let mut sq = 0.0f64;
    for i in 0..NUM_CONTRAST {
        let d = (a[i] - b[i]) as f64;
        sq += d * d;
    }
    let rms_dist = (sq / NUM_CONTRAST as f64).sqrt();
    (-rms_dist / 10.0).exp().clamp(0.0, 1.0)
}

pub(crate) fn timbre_similarity(a: &BeatFeature, b: &BeatFeature) -> f64 {
    let mut sq = 0.0f64;
    for i in 0..NUM_BANDS {
        let d = (a.log_bands[i] - b.log_bands[i]) as f64;
        sq += d * d;
    }
    let band_sim = (-(sq / NUM_BANDS as f64).sqrt() * 0.65).exp();
    let cent_diff =
        ((a.centroid - b.centroid).abs() as f64) / (a.centroid.max(b.centroid).max(200.0) as f64);
    let cent_sim = (-cent_diff * 1.4).exp();
    let flat_sim = (1.0 - (a.flatness - b.flatness).abs() as f64).clamp(0.0, 1.0);
    let mfcc_sim = mfcc_similarity(&a.mfcc, &b.mfcc);
    let contrast_sim = contrast_similarity(&a.contrast, &b.contrast);

    (0.36 * band_sim
        + 0.32 * mfcc_sim
        + 0.14 * contrast_sim
        + 0.11 * cent_sim
        + 0.07 * flat_sim)
        .clamp(0.0, 1.0)
}

pub(crate) fn energy_similarity(db_a: f32, db_b: f32) -> f64 {
    (-((db_a - db_b).abs() as f64) / 8.5)
        .exp()
        .clamp(0.0, 1.0)
}

pub(crate) fn sub_bass_similarity(sub_a: f32, sub_b: f32) -> f64 {
    (-((sub_a - sub_b).abs() as f64) / 7.5)
        .exp()
        .clamp(0.0, 1.0)
}

pub(crate) fn build_recurrence_matrix(beats: &[BeatFeature]) -> Vec<Vec<f32>> {
    let n = beats.len();
    (0..n)
        .into_par_iter()
        .map(|i| {
            let mut row = vec![0.0f32; n];
            for j in 0..n {
                if i == j {
                    row[j] = 1.0;
                } else {
                    let h = chroma_cosine(&beats[i].chroma, &beats[j].chroma);
                    let t = timbre_similarity(&beats[i], &beats[j]);
                    let dm = delta_mfcc_similarity(&beats[i].delta_mfcc, &beats[j].delta_mfcc);
                    let e = energy_similarity(beats[i].rms_db, beats[j].rms_db);
                    let sb = sub_bass_similarity(beats[i].sub_bass_db, beats[j].sub_bass_db);
                    let v = (1.0 - (beats[i].vocal_level - beats[j].vocal_level).abs() as f64)
                        .clamp(0.0, 1.0);
                    row[j] =
                        (0.32 * h + 0.28 * t + 0.10 * dm + 0.12 * e + 0.10 * sb + 0.08 * v) as f32;
                }
            }
            row
        })
        .collect()
}

fn recurrence_path_score_weighted(
    matrix: &[Vec<f32>],
    a: usize,
    b: usize,
    span: usize,
    pre_weight: f64,
) -> f64 {
    let n = matrix.len();
    if n == 0 || a >= n || b >= n {
        return 0.0;
    }
    let half = (span / 2).max(1) as isize;
    let mut weighted_sum = 0.0f64;
    let mut weight_total = 0.0f64;

    for k in -half..=half {
        let ia = a as isize + k;
        let ib = b as isize + k;
        if ia >= 0 && ib >= 0 && (ia as usize) < n && (ib as usize) < n {
            let base_w = 1.0 - (k.abs() as f64) / (half as f64 + 1.5);
            let w = if k < 0 { base_w * pre_weight } else { base_w };
            weighted_sum += matrix[ia as usize][ib as usize] as f64 * w;
            weight_total += w;
        }
    }

    if weight_total > 1e-9 {
        (weighted_sum / weight_total).clamp(0.0, 1.0)
    } else {
        matrix[a][b] as f64
    }
}

fn is_clean_phrase_entry(beats: &[BeatFeature], idx: usize) -> bool {
    let next_voc = if idx + 1 < beats.len() {
        beats[idx + 1].vocal_level
    } else {
        beats[idx].vocal_level
    };
    let post_voc = beats[idx].vocal_level.max(next_voc);
    beats[idx].vocal_prev_tail < 0.14
        && beats[idx].vocal_at_boundary < 0.16
        && post_voc > beats[idx].vocal_prev_tail + 0.08
}

fn verify_vocal_hook_match(
    frames: &[FrameFeatures],
    frame_s: usize,
    frame_e: usize,
    fps: f64,
) -> f64 {
    let n = frames.len();
    if n == 0 || frame_s >= n || frame_e >= n {
        return 0.0;
    }
    let half_span = ((0.85 * fps).round() as isize).clamp(4, 96);
    let step = (half_span / 10).max(1);

    let mut sum = 0.0f64;
    let mut w_total = 0.0f64;
    let mut k = -half_span;
    while k <= half_span {
        let is = frame_s as isize + k;
        let ie = frame_e as isize + k;
        if is >= 0 && ie >= 0 && (is as usize) < n && (ie as usize) < n {
            let fs = &frames[is as usize];
            let fe = &frames[ie as usize];
            let m_sim = mfcc_similarity(&fs.mfcc, &fe.mfcc);
            let dm_sim = delta_mfcc_similarity(&fs.delta_mfcc, &fe.delta_mfcc);
            let c_sim = chroma_cosine(&fs.cens_chroma, &fe.cens_chroma);
            let p_sim = (1.0 - (fs.hnr_pitch - fe.hnr_pitch).abs() as f64).clamp(0.0, 1.0);
            let e_sim = energy_similarity(fs.rms_db, fe.rms_db);
            let frame_sim = 0.36 * m_sim + 0.24 * dm_sim + 0.20 * c_sim + 0.10 * p_sim + 0.10 * e_sim;
            let w = 1.0 - 0.5 * (k.abs() as f64 / (half_span as f64 + 1.0));
            sum += frame_sim * w;
            w_total += w;
        }
        k += step;
    }

    if w_total > 1e-9 {
        (sum / w_total).clamp(0.0, 1.0)
    } else {
        0.0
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
    if vals.is_empty() {
        return -120.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let idx = ((vals.len() as f64) * 0.96).floor() as usize;
    vals[idx.min(vals.len() - 1)]
}

fn estimate_percussiveness(
    rhythm: &RhythmAnalysis,
    mode: AnalysisMode,
) -> bool {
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
    let track_is_silent = ref_rms_db < -65.0;
    let is_percussive = estimate_percussiveness(rhythm, mode);

    let default_min_dur = (duration * 0.18).clamp(0.55, 2.0).min(duration * 0.78);
    let min_dur = min_loop_sec
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(default_min_dur, |v| v.min(duration * 0.90));

    let use_beatless_only = rhythm.regime == AnalysisRegime::BeatlessContinuous
        || rhythm.beat_features.len() < 4;

    if use_beatless_only {
        return collect_beatless_candidates(
            feat,
            &rhythm.onset_flux,
            duration,
            ref_rms_db,
            track_is_silent,
            min_dur,
            mode,
            AnalysisRegime::BeatlessContinuous,
        );
    }

    let recurrence = build_recurrence_matrix(&rhythm.beat_features);
    let mut metered_pool = collect_metered_candidates(
        feat,
        &rhythm.beat_features,
        &rhythm.beat_times,
        &recurrence,
        rhythm.beats_per_bar,
        rhythm.downbeat_offset,
        rhythm.regime,
        mode,
        duration,
        ref_rms_db,
        track_is_silent,
        min_dur,
        is_percussive,
    );

    if rhythm.regime == AnalysisRegime::ElasticRubato || mode == AnalysisMode::Ambient {
        let mut ssm_pool = collect_beatless_candidates(
            feat,
            &rhythm.onset_flux,
            duration,
            ref_rms_db,
            track_is_silent,
            min_dur,
            mode,
            rhythm.regime,
        );
        // Merge top beatless/continuous candidates alongside beat-tracked rubato candidates
        let keep_ssm = if mode == AnalysisMode::Ambient { 80 } else { 48 };
        ssm_pool.truncate(keep_ssm);
        metered_pool.truncate(112);
        metered_pool.extend(ssm_pool);
        metered_pool.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
        metered_pool.truncate(160);
    } else if metered_pool.is_empty() {
        return collect_beatless_candidates(
            feat,
            &rhythm.onset_flux,
            duration,
            ref_rms_db,
            track_is_silent,
            min_dur,
            mode,
            rhythm.regime,
        );
    }

    metered_pool
}

#[allow(clippy::too_many_arguments)]
fn collect_metered_candidates(
    feat: &ExtractedFeatures,
    beats: &[BeatFeature],
    beat_times: &[f64],
    recurrence: &[Vec<f32>],
    beats_per_bar: u32,
    downbeat_offset: usize,
    regime: AnalysisRegime,
    mode: AnalysisMode,
    duration: f64,
    ref_rms_db: f32,
    track_is_silent: bool,
    min_dur: f64,
    is_percussive: bool,
) -> Vec<RawCandidate> {
    let n = beats.len();
    let bpb = (beats_per_bar as usize).max(2);
    let min_beats = if n < bpb * 2 {
        (n / 2).max(2)
    } else {
        bpb.min(n.saturating_sub(1)).max(2)
    };
    let path_span = (bpb * 2).clamp(3, 8);
    let quiet_threshold = ref_rms_db - 26.0;
    let is_rubato = regime == AnalysisRegime::ElasticRubato;
    let vocal_mode_boost = if mode == AnalysisMode::Vocal { 1.25 } else { 1.0 };

    // Prefix sum of beat RMS (linear power) to detect loops spanning mostly silent tails
    let mut active_prefix = vec![0u32; n + 1];
    for i in 0..n {
        let is_active = track_is_silent || beats[i].rms_db >= quiet_threshold;
        active_prefix[i + 1] = active_prefix[i] + u32::from(is_active);
    }

    let med_ibi = if beat_times.len() >= 2 {
        let mut ibis: Vec<f64> = beat_times
            .windows(2)
            .map(|w| (w[1] - w[0]).max(1e-4))
            .collect();
        ibis.sort_by(|a, b| a.total_cmp(b));
        ibis[ibis.len() / 2]
    } else {
        0.5
    };

    // For very long tracks (>650 beats, e.g. 5+ min), prioritize bar-aligned or 2-beat-aligned pairs
    let sparse_step_guard = n > 650 && !is_rubato;

    let all_candidates: Vec<RawCandidate> = (0..n.saturating_sub(min_beats))
        .into_par_iter()
        .flat_map_iter(|s| {
            let mut local = Vec::new();
            let s_silent = !track_is_silent && beats[s].rms_db < quiet_threshold;
            let downbeat_aligned = (s + bpb - (downbeat_offset % bpb)) % bpb == 0;

            for e in (s + min_beats)..n {
                let len_beats = e - s;
                if sparse_step_guard && len_beats % bpb != 0 && len_beats % 2 != 0 {
                    continue;
                }
                let dur = beat_times[e] - beat_times[s];
                if dur < min_dur {
                    continue;
                }

                let e_silent = !track_is_silent && beats[e].rms_db < quiet_threshold;
                let active_frac =
                    (active_prefix[e] - active_prefix[s]) as f64 / len_beats.max(1) as f64;

                // Vocal / consonant boundary guardrail
                let cons_s = if beats[s].vocal_at_boundary > 0.08 || beats[s].vocal_prev_tail > 0.08 {
                    beats[s].consonant_at_boundary as f64
                } else {
                    0.0
                };
                let cons_e = if beats[e].vocal_at_boundary > 0.08 || beats[e].vocal_prev_tail > 0.08 {
                    beats[e].consonant_at_boundary as f64
                } else {
                    0.0
                };
                let cons_cut = 0.5 * (cons_s + cons_e);
                let mid_cut_s = (beats[s].vocal_prev_tail.min(beats[s].vocal_at_boundary) as f64
                    - 0.07)
                    .max(0.0);
                let tail_cut_e = (beats[e]
                    .vocal_prev_tail
                    .min(beats[e].vocal_at_boundary)
                    .max(beats[e].vocal_prev_tail * 0.78) as f64
                    - 0.07)
                    .max(0.0);
                let raw_mid_vocal_cut =
                    ((0.5 * (mid_cut_s + tail_cut_e) / 0.34) + 0.30 * cons_cut).clamp(0.0, 1.0);
                let clean_breath_entry = raw_mid_vocal_cut < 0.08
                    && is_clean_phrase_entry(beats, s)
                    && is_clean_phrase_entry(beats, e);

                // Context matching across seam (end -> start): shift toward post-seam on clean breath entries
                let harmony_post = chroma_cosine(&beats[s].chroma, &beats[e].chroma);
                let harmony_pre = if s > 0 {
                    chroma_cosine(&beats[s - 1].chroma, &beats[e - 1].chroma)
                } else {
                    harmony_post
                };
                let harmony_next = if e + 1 < n && s + 1 < n {
                    chroma_cosine(&beats[s + 1].chroma, &beats[e + 1].chroma)
                } else {
                    harmony_post
                };
                let harmony = if clean_breath_entry {
                    0.65 * harmony_post + 0.25 * harmony_next + 0.10 * harmony_pre
                } else {
                    0.50 * harmony_post + 0.30 * harmony_pre + 0.20 * harmony_next
                };

                let timbre_post = timbre_similarity(&beats[s], &beats[e]);
                let timbre_pre = if s > 0 {
                    timbre_similarity(&beats[s - 1], &beats[e - 1])
                } else {
                    timbre_post
                };
                let timbre_next = if e + 1 < n && s + 1 < n {
                    timbre_similarity(&beats[s + 1], &beats[e + 1])
                } else {
                    timbre_post
                };
                let timbre = if clean_breath_entry {
                    0.65 * timbre_post + 0.25 * timbre_next + 0.10 * timbre_pre
                } else {
                    0.50 * timbre_post + 0.30 * timbre_pre + 0.20 * timbre_next
                };

                let rec = recurrence_path_score_weighted(
                    recurrence,
                    s,
                    e,
                    path_span,
                    if clean_breath_entry { 0.25 } else { 1.0 },
                );

                let bar_aligned = len_beats % bpb == 0;
                let bar_count = if bar_aligned { len_beats / bpb } else { 0 };
                let power_of_two_phrase = bar_count > 0
                    && (bar_count == 4 || bar_count == 8 || bar_count == 16 || bar_count == 32);
                let four_bar_mult = bar_count >= 4 && bar_count % 4 == 0;

                let mut rhythm: f64 = if is_rubato { 0.42 } else { 0.22 };
                if bar_aligned {
                    rhythm += if is_rubato { 0.24 } else { 0.34 };
                    if power_of_two_phrase {
                        rhythm += 0.24;
                    } else if four_bar_mult {
                        rhythm += 0.18;
                    } else if bar_count == 2 {
                        rhythm += if bpb >= 5 || duration < 14.0 { 0.20 } else { 0.14 };
                    } else if bar_count == 1 && (bpb >= 7 || duration < 8.0) {
                        rhythm += 0.14;
                    } else if bar_count % 2 == 0 {
                        rhythm += 0.06;
                    }
                } else if len_beats % 2 == 0 {
                    rhythm += 0.08;
                }
                if downbeat_aligned {
                    rhythm += if is_rubato { 0.10 } else { 0.20 };
                }
                let rhythm = rhythm.clamp(0.0, 1.0);

                let energy_post = energy_similarity(beats[s].rms_db, beats[e].rms_db);
                let energy_pre = if s > 0 {
                    energy_similarity(beats[s - 1].rms_db, beats[e - 1].rms_db)
                } else {
                    energy_post
                };
                let energy_sim = if clean_breath_entry {
                    0.85 * energy_post + 0.15 * energy_pre
                } else {
                    0.60 * energy_post + 0.40 * energy_pre
                };

                let sub_post = sub_bass_similarity(beats[s].sub_bass_db, beats[e].sub_bass_db);
                let sub_pre = if s > 0 {
                    sub_bass_similarity(beats[s - 1].sub_bass_db, beats[e - 1].sub_bass_db)
                } else {
                    sub_post
                };
                let sub_match = if clean_breath_entry {
                    0.85 * sub_post + 0.15 * sub_pre
                } else {
                    0.60 * sub_post + 0.40 * sub_pre
                };

                let vocal_diff_cur = (beats[s].vocal_level - beats[e].vocal_level).abs() as f64;
                let vocal_diff_prev = if s > 0 {
                    (beats[s - 1].vocal_level - beats[e - 1].vocal_level).abs() as f64
                } else {
                    vocal_diff_cur
                };
                let vocal_mismatch = if clean_breath_entry {
                    0.85 * vocal_diff_cur + 0.15 * vocal_diff_prev
                } else {
                    0.60 * vocal_diff_cur + 0.40 * vocal_diff_prev
                };

                let silence_penalty = if s_silent && e_silent {
                    0.34
                } else if s_silent || e_silent {
                    0.20
                } else {
                    0.0
                } + if !track_is_silent && active_frac < 0.75 {
                    (0.75 - active_frac) * 0.40
                } else {
                    0.0
                };

                let vocal_mismatch_pen = (0.24 * vocal_mismatch * vocal_mode_boost).min(0.28);
                let sub_mismatch_penalty = (1.0 - sub_match) * 0.14;
                let seam_penalty =
                    (silence_penalty + vocal_mismatch_pen + sub_mismatch_penalty).min(0.50);

                let provisional_vocal_pen = (0.38 * raw_mid_vocal_cut * vocal_mode_boost).min(0.45);
                let total_pool_penalty = (seam_penalty + provisional_vocal_pen).min(0.62);

                let drift_pen = if !is_rubato && n >= 8 && s + 1 < n && e > 0 {
                    let ibi_s = (beat_times[s + 1] - beat_times[s]).max(1e-4);
                    let ibi_e = (beat_times[e] - beat_times[e - 1]).max(1e-4);
                    let local_mismatch = ((ibi_s - ibi_e).abs() / med_ibi).clamp(0.0, 0.5);
                    let grid_err = ((dur - len_beats as f64 * med_ibi).abs() / med_ibi)
                        .clamp(0.0, 0.50);
                    let loop_ibi = dur / (len_beats.max(1) as f64);
                    let mut phase_err_sum = 0.0f64;
                    for k in 1..len_beats {
                        let actual_t = beat_times[s + k] - beat_times[s];
                        let uniform_t = k as f64 * loop_ibi;
                        phase_err_sum += (actual_t - uniform_t).abs() / med_ibi;
                    }
                    let mean_phase_drift = (phase_err_sum / (len_beats.max(1) as f64)).clamp(0.0, 0.5);
                    let half_drift = if len_beats >= 8 && len_beats % 2 == 0 {
                        let half = len_beats / 2;
                        let mut h_sum = 0.0f64;
                        for k in 0..half {
                            let h_dur = beat_times[s + k + half] - beat_times[s + k];
                            h_sum += (h_dur - 0.5 * dur).abs() / med_ibi;
                        }
                        (h_sum / (half as f64)).clamp(0.0, 0.5)
                    } else {
                        mean_phase_drift
                    };
                    let half_rms_mismatch = if len_beats >= 8 && len_beats % 2 == 0 {
                        let half = len_beats / 2;
                        let mut r_sum = 0.0f64;
                        for k in 0..half {
                            r_sum += (beats[s + k].rms_db - beats[s + k + half].rms_db).abs() as f64;
                        }
                        ((r_sum / (half as f64)) / 12.0).clamp(0.0, 0.35)
                    } else {
                        0.0
                    };
                    let phrase_drift_pen = if bar_aligned
                        && !four_bar_mult
                        && bar_count >= 5
                        && (half_drift > 0.015 || mean_phase_drift > 0.015)
                    {
                        0.12 + (1.5 * half_drift).clamp(0.0, 0.12)
                    } else {
                        0.0
                    };
                    0.16 * local_mismatch
                        + 0.90 * grid_err
                        + 0.30 * mean_phase_drift
                        + 0.45 * half_drift
                        + 0.20 * half_rms_mismatch
                        + phrase_drift_pen
                } else {
                    0.0
                };

                let musical_score = if is_rubato {
                    (0.27 * harmony
                        + 0.30 * rec
                        + 0.10 * rhythm
                        + 0.17 * timbre
                        + 0.10 * energy_sim
                        + 0.06 * sub_match
                        - total_pool_penalty)
                        .clamp(0.0, 1.0)
                } else {
                    (0.23 * harmony
                        + 0.27 * rec
                        + 0.21 * rhythm
                        + 0.14 * timbre
                        + 0.08 * energy_sim
                        + 0.07 * sub_match
                        - total_pool_penalty
                        - drift_pen)
                        .clamp(0.0, 1.0)
                };

                local.push(RawCandidate {
                    start_sec: beat_times[s],
                    end_sec: beat_times[e],
                    start_beat: Some(s),
                    end_beat: Some(e),
                    regime,
                    musical_score,
                    harmony,
                    timbre,
                    recurrence: rec,
                    rhythm,
                    seam_penalty,
                    mid_vocal_cut: raw_mid_vocal_cut,
                    vocal_hook_match: 0.0,
                    duration_sec: dur,
                    is_percussive,
                });
            }
            local
        })
        .collect();

    if all_candidates.is_empty() {
        return Vec::new();
    }

    let mut pooled = stratified_pool(all_candidates, duration, 160);

    // Run symmetric ±0.85s frame-level vocal-hook verification on pooled candidates that touch vocal regions
    pooled.par_iter_mut().for_each(|cand| {
        if cand.mid_vocal_cut > 0.08 {
            if let (Some(sb), Some(eb)) = (cand.start_beat, cand.end_beat) {
                let hook = verify_vocal_hook_match(
                    &feat.frames,
                    beats[sb].beat_frame,
                    beats[eb].beat_frame,
                    feat.frames_per_sec,
                );
                cand.vocal_hook_match = hook;
                if hook >= 0.90 {
                    let discount = ((hook - 0.90) / 0.10).clamp(0.0, 1.0);
                    let rebate = 0.05 * cand.mid_vocal_cut * discount;
                    cand.musical_score = (cand.musical_score + rebate).clamp(0.0, 1.0);
                }
            }
        }
    });

    pooled.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pooled
}

#[allow(clippy::too_many_arguments)]
fn collect_beatless_candidates(
    feat: &ExtractedFeatures,
    onset_flux: &[f64],
    duration: f64,
    ref_rms_db: f32,
    track_is_silent: bool,
    min_dur: f64,
    mode: AnalysisMode,
    regime: AnalysisRegime,
) -> Vec<RawCandidate> {
    let n_frames = feat.frames.len();
    if n_frames < 8 || duration <= 0.5 {
        return Vec::new();
    }

    let fps = feat.frames_per_sec.max(1.0);
    let target_super = 380usize;
    let stride = (n_frames / target_super).max(1);
    let n_super = (n_frames + stride - 1) / stride;
    if n_super < 6 {
        return Vec::new();
    }

    let mut sframes = Vec::with_capacity(n_super);
    for idx in 0..n_super {
        let lo = idx * stride;
        let hi = (lo + stride).min(n_frames);
        let cnt = (hi - lo).max(1) as f64;

        let mut chroma = [0.0f64; 12];
        let mut mfcc = [0.0f64; NUM_MFCC];
        let mut dmfcc = [0.0f64; NUM_MFCC];
        let mut contrast = [0.0f64; NUM_CONTRAST];
        let mut log_bands = [0.0f64; NUM_BANDS];
        let mut rms_db = 0.0f64;
        let mut sub_db = 0.0f64;
        let mut vocal_cut = 0.0f64;
        let mut consonant = 0.0f32;
        let mut onset = 0.0f64;

        for fi in lo..hi {
            let f = &feat.frames[fi];
            for c in 0..12 {
                chroma[c] += f.cens_chroma[c] as f64;
            }
            for m in 0..NUM_MFCC {
                mfcc[m] += f.mfcc[m] as f64;
                dmfcc[m] += f.delta_mfcc[m] as f64;
            }
            for k in 0..NUM_CONTRAST {
                contrast[k] += f.contrast[k] as f64;
            }
            for b in 0..NUM_BANDS {
                log_bands[b] += f.log_bands[b] as f64;
            }
            rms_db += f.rms_db as f64;
            sub_db += f.sub_bass_db as f64;
            vocal_cut += f.vocal_cut_mask as f64;
            if f.consonant_mask > consonant {
                consonant = f.consonant_mask;
            }
            if fi < onset_flux.len() {
                onset += onset_flux[fi];
            }
        }

        let norm: f64 = chroma.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut chroma_f = [0.0f32; 12];
        if norm > 1e-12 {
            for c in 0..12 {
                chroma_f[c] = (chroma[c] / norm) as f32;
            }
        }
        let mut mfcc_f = [0.0f32; NUM_MFCC];
        let mut dmfcc_f = [0.0f32; NUM_MFCC];
        for m in 0..NUM_MFCC {
            mfcc_f[m] = (mfcc[m] / cnt) as f32;
            dmfcc_f[m] = (dmfcc[m] / cnt) as f32;
        }
        let mut contrast_f = [0.0f32; NUM_CONTRAST];
        for k in 0..NUM_CONTRAST {
            contrast_f[k] = (contrast[k] / cnt) as f32;
        }
        let mut bands_f = [0.0f32; NUM_BANDS];
        for b in 0..NUM_BANDS {
            bands_f[b] = (log_bands[b] / cnt) as f32;
        }

        let center_frame = (lo + hi) / 2;
        let time_sec = ((center_frame as f64 * feat.hop_size as f64
            + feat.frame_size_main as f64 * 0.5)
            / (fps * feat.hop_size as f64))
            .clamp(0.0, duration);

        sframes.push(SuperFrame {
            time_sec,
            chroma: chroma_f,
            mfcc: mfcc_f,
            delta_mfcc: dmfcc_f,
            contrast: contrast_f,
            log_bands: bands_f,
            rms_db: (rms_db / cnt) as f32,
            sub_bass_db: (sub_db / cnt) as f32,
            vocal_cut: (vocal_cut / cnt) as f32,
            consonant,
            onset: (onset / cnt) as f32,
        });
    }

    let step_sec = (duration / n_super as f64).max(1e-4);
    let min_steps = ((min_dur / step_sec).ceil() as usize).clamp(2, n_super.saturating_sub(1));
    let diag_half = ((0.90 / step_sec).round() as isize).clamp(1, 10);
    let nov_half = ((0.65 / step_sec).round() as isize).clamp(1, 8);
    let quiet_threshold = ref_rms_db - 26.0;
    let vocal_mode_boost = if mode == AnalysisMode::Vocal { 1.25 } else { 1.0 };

    // Build full N_super x N_super multi-feature SSM in parallel
    let ssm: Vec<Vec<f32>> = (0..n_super)
        .into_par_iter()
        .map(|i| {
            let mut row = vec![0.0f32; n_super];
            for j in 0..n_super {
                if i == j {
                    row[j] = 1.0;
                } else {
                    row[j] = superframe_similarity(&sframes[i], &sframes[j]) as f32;
                }
            }
            row
        })
        .collect();

    // Checkerboard novelty along diagonal (low novelty = stationary/smooth region ideal for looping)
    let mut novelty = vec![0.0f64; n_super];
    for i in 0..n_super {
        let mut same = 0.0f64;
        let mut cross = 0.0f64;
        let mut same_cnt = 0.0f64;
        let mut cross_cnt = 0.0f64;
        for a in -nov_half..=nov_half {
            let ia = i as isize + a;
            if ia < 0 || ia >= n_super as isize || a == 0 {
                continue;
            }
            for b in -nov_half..=nov_half {
                let ib = i as isize + b;
                if ib < 0 || ib >= n_super as isize || b == 0 {
                    continue;
                }
                let val = ssm[ia as usize][ib as usize] as f64;
                if (a < 0) == (b < 0) {
                    same += val;
                    same_cnt += 1.0;
                } else {
                    cross += val;
                    cross_cnt += 1.0;
                }
            }
        }
        let s_avg = if same_cnt > 0.0 { same / same_cnt } else { 1.0 };
        let c_avg = if cross_cnt > 0.0 { cross / cross_cnt } else { 1.0 };
        novelty[i] = (s_avg - c_avg).clamp(0.0, 1.0);
    }

    let mut active_prefix = vec![0u32; n_super + 1];
    for i in 0..n_super {
        let active = track_is_silent || sframes[i].rms_db >= quiet_threshold;
        active_prefix[i + 1] = active_prefix[i] + u32::from(active);
    }

    let track_has_vocals = sframes
        .iter()
        .map(|s| s.vocal_cut)
        .fold(0.0f32, f32::max)
        > 0.25;

    let margin_steps = ((0.18 / step_sec).round() as usize).min(n_super / 8);
    let i_lo = margin_steps;
    let i_hi = n_super.saturating_sub(min_steps + margin_steps).max(i_lo);

    let all_candidates: Vec<RawCandidate> = (i_lo..i_hi)
        .into_par_iter()
        .flat_map_iter(|i| {
            let mut local = Vec::new();
            let i_silent = !track_is_silent && sframes[i].rms_db < quiet_threshold;
            let j_hi = n_super.saturating_sub(margin_steps);
            for j in (i + min_steps)..j_hi {
                let dur = sframes[j].time_sec - sframes[i].time_sec;
                if dur < min_dur {
                    continue;
                }
                let j_silent = !track_is_silent && sframes[j].rms_db < quiet_threshold;
                let active_frac =
                    (active_prefix[j] - active_prefix[i]) as f64 / (j - i).max(1) as f64;

                // Diagonal path recurrence score (symmetric pre + post around i and j)
                let mut diag_sum = 0.0f64;
                let mut diag_w = 0.0f64;
                for k in -diag_half..=diag_half {
                    let ii = i as isize + k;
                    let jj = j as isize + k;
                    if ii >= 0 && jj >= 0 && (ii as usize) < n_super && (jj as usize) < n_super {
                        let w = 1.0 - (k.abs() as f64) / (diag_half as f64 + 1.5);
                        diag_sum += ssm[ii as usize][jj as usize] as f64 * w;
                        diag_w += w;
                    }
                }
                let rec = if diag_w > 1e-9 {
                    (diag_sum / diag_w).clamp(0.0, 1.0)
                } else {
                    ssm[i][j] as f64
                };

                let harmony = chroma_cosine(&sframes[i].chroma, &sframes[j].chroma);
                let mfcc_sim = mfcc_similarity(&sframes[i].mfcc, &sframes[j].mfcc);
                let contrast_sim = contrast_similarity(&sframes[i].contrast, &sframes[j].contrast);
                let band_sim = log_band_similarity(&sframes[i].log_bands, &sframes[j].log_bands);
                let timbre = (0.42 * mfcc_sim + 0.38 * band_sim + 0.20 * contrast_sim).clamp(0.0, 1.0);
                let energy_cur = energy_similarity(sframes[i].rms_db, sframes[j].rms_db);
                let energy_pre = if i > 0 && j > 0 {
                    energy_similarity(sframes[i - 1].rms_db, sframes[j - 1].rms_db)
                } else {
                    energy_cur
                };
                let energy_next = if i + 1 < n_super && j + 1 < n_super {
                    energy_similarity(sframes[i + 1].rms_db, sframes[j + 1].rms_db)
                } else {
                    energy_cur
                };
                let energy_sim = 0.50 * energy_cur + 0.25 * energy_pre + 0.25 * energy_next;

                let sub_cur = sub_bass_similarity(sframes[i].sub_bass_db, sframes[j].sub_bass_db);
                let sub_next = if i + 1 < n_super && j + 1 < n_super {
                    sub_bass_similarity(sframes[i + 1].sub_bass_db, sframes[j + 1].sub_bass_db)
                } else {
                    sub_cur
                };
                let sub_sim = 0.70 * sub_cur + 0.30 * sub_next;

                let mid_vocal_cut = (0.5 * (sframes[i].vocal_cut + sframes[j].vocal_cut) as f64
                    + 0.30 * (0.5 * (sframes[i].consonant + sframes[j].consonant) as f64))
                    .clamp(0.0, 1.0);

                // Prefer stationary / low-novelty boundaries on instrumental ambient tracks,
                // clean vocal breath/phrase pockets on vocal tracks, and symmetric phrase boundaries
                // where high recurrence confirms identical transitions across both seam sides.
                let nov_mismatch = 0.5 * (novelty[i] - novelty[j]).abs()
                    + 0.5 * (0.5 * (novelty[i] + novelty[j])) * (1.0 - rec).clamp(0.0, 1.0);
                let stationarity =
                    ((1.0 - nov_mismatch) * (1.0 - 0.8 * mid_vocal_cut)).clamp(0.0, 1.0);
                let onset_quiet =
                    (1.0 - 0.35 * (sframes[i].onset + sframes[j].onset) as f64).clamp(0.0, 1.0);
                let breath_bonus = if track_has_vocals && mid_vocal_cut < 0.08 {
                    0.18
                } else {
                    0.0
                };
                let smoothness = (0.65 * stationarity + 0.35 * onset_quiet + breath_bonus)
                    .clamp(0.0, if regime == AnalysisRegime::ElasticRubato { 0.72 } else { 1.0 });

                let silence_penalty = if i_silent && j_silent {
                    0.36
                } else if i_silent || j_silent {
                    0.22
                } else {
                    0.0
                } + if !track_is_silent && active_frac < 0.72 {
                    (0.72 - active_frac) * 0.42
                } else {
                    0.0
                };

                let vocal_pen = (0.34 * mid_vocal_cut * vocal_mode_boost).min(0.42);
                let seam_penalty = (silence_penalty + (1.0 - energy_sim) * 0.14).min(0.50);

                let musical_score = (0.27 * harmony
                    + 0.33 * rec
                    + 0.15 * timbre
                    + 0.10 * smoothness
                    + 0.07 * energy_sim
                    + 0.08 * sub_sim
                    - seam_penalty
                    - vocal_pen)
                    .clamp(0.0, 1.0);

                local.push(RawCandidate {
                    start_sec: sframes[i].time_sec,
                    end_sec: sframes[j].time_sec,
                    start_beat: None,
                    end_beat: None,
                    regime,
                    musical_score,
                    harmony,
                    timbre,
                    recurrence: rec,
                    rhythm: smoothness,
                    seam_penalty,
                    mid_vocal_cut,
                    vocal_hook_match: 0.0,
                    duration_sec: dur,
                    is_percussive: false,
                });
            }
            local
        })
        .collect();

    if all_candidates.is_empty() {
        return Vec::new();
    }

    let mut pooled = stratified_pool_with_nms(
        all_candidates,
        duration,
        96,
        (duration * 0.012).clamp(0.16, 0.30),
    );

    // Verify vocal hook on any beatless candidate that crosses vocal activity
    pooled.par_iter_mut().for_each(|cand| {
        if cand.mid_vocal_cut > 0.08 {
            let fi = ((cand.start_sec * fps).round() as usize).min(n_frames.saturating_sub(1));
            let fj = ((cand.end_sec * fps).round() as usize).min(n_frames.saturating_sub(1));
            let hook = verify_vocal_hook_match(&feat.frames, fi, fj, fps);
            cand.vocal_hook_match = hook;
            if hook >= 0.90 {
                let discount = ((hook - 0.90) / 0.10).clamp(0.0, 1.0);
                cand.musical_score =
                    (cand.musical_score + 0.04 * cand.mid_vocal_cut * discount).clamp(0.0, 1.0);
            }
        }
    });

    pooled.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pooled
}

fn log_band_similarity(a: &[f32; NUM_BANDS], b: &[f32; NUM_BANDS]) -> f64 {
    let mut sq = 0.0f64;
    for i in 0..NUM_BANDS {
        let d = (a[i] - b[i]) as f64;
        sq += d * d;
    }
    (-(sq / NUM_BANDS as f64).sqrt() * 0.65)
        .exp()
        .clamp(0.0, 1.0)
}

fn superframe_similarity(a: &SuperFrame, b: &SuperFrame) -> f64 {
    let h = chroma_cosine(&a.chroma, &b.chroma);
    let m = mfcc_similarity(&a.mfcc, &b.mfcc);
    let dm = delta_mfcc_similarity(&a.delta_mfcc, &b.delta_mfcc);
    let c = contrast_similarity(&a.contrast, &b.contrast);
    let lb = log_band_similarity(&a.log_bands, &b.log_bands);
    let e = energy_similarity(a.rms_db, b.rms_db);
    let sb = sub_bass_similarity(a.sub_bass_db, b.sub_bass_db);
    (0.30 * h + 0.22 * m + 0.08 * dm + 0.12 * c + 0.12 * lb + 0.10 * e + 0.06 * sb).clamp(0.0, 1.0)
}

fn stratified_pool(
    mut all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
) -> Vec<RawCandidate> {
    if duration > 60.0 {
        return stratified_pool_long_nms(all_candidates, limit, 1.0);
    }
    all_candidates.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    let mut chosen_indices: Vec<usize> = Vec::with_capacity(limit);
    let mut picked = vec![false; all_candidates.len()];

    let mut take_bucket = |min_frac: f64, max_frac: f64, cap: usize| {
        let mut taken = 0usize;
        for (idx, c) in all_candidates.iter().enumerate() {
            if taken >= cap || chosen_indices.len() >= limit {
                break;
            }
            if picked[idx] {
                continue;
            }
            let frac = c.duration_sec / duration.max(1e-6);
            if frac >= min_frac && frac < max_frac {
                picked[idx] = true;
                chosen_indices.push(idx);
                taken += 1;
            }
        }
    };

    take_bucket(0.70, 1.01, (limit * 5) / 16);
    take_bucket(0.45, 0.70, (limit * 5) / 16);
    take_bucket(0.20, 0.45, (limit * 4) / 16);

    for idx in 0..all_candidates.len() {
        if chosen_indices.len() >= limit {
            break;
        }
        if !picked[idx] {
            picked[idx] = true;
            chosen_indices.push(idx);
        }
    }

    chosen_indices
        .into_iter()
        .map(|idx| all_candidates[idx].clone())
        .collect()
}

fn stratified_pool_long_nms(
    mut all_candidates: Vec<RawCandidate>,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    all_candidates.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    let mut chosen: Vec<RawCandidate> = Vec::with_capacity(limit);
    let mut picked = vec![false; all_candidates.len()];

    let mut take_dur_bucket = |min_sec: f64, max_sec: f64, cap: usize| {
        let mut taken = 0usize;
        for (idx, c) in all_candidates.iter().enumerate() {
            if taken >= cap || chosen.len() >= limit {
                break;
            }
            if picked[idx] || c.duration_sec < min_sec || c.duration_sec >= max_sec {
                continue;
            }
            let dup = chosen.iter().any(|k| {
                (k.start_sec - c.start_sec).abs() < nms_sec
                    && (k.end_sec - c.end_sec).abs() < nms_sec
            });
            if dup {
                continue;
            }
            picked[idx] = true;
            chosen.push(c.clone());
            taken += 1;
        }
    };

    let per_bucket = (limit / 5).max(8);
    take_dur_bucket(0.0, 12.0, per_bucket);
    take_dur_bucket(12.0, 28.0, per_bucket);
    take_dur_bucket(28.0, 65.0, per_bucket);
    take_dur_bucket(65.0, f64::INFINITY, per_bucket);

    for (idx, c) in all_candidates.iter().enumerate() {
        if chosen.len() >= limit {
            break;
        }
        if picked[idx] {
            continue;
        }
        let dup = chosen.iter().any(|k| {
            (k.start_sec - c.start_sec).abs() < nms_sec * 0.75
                && (k.end_sec - c.end_sec).abs() < nms_sec * 0.75
        });
        if dup {
            continue;
        }
        picked[idx] = true;
        chosen.push(c.clone());
    }

    for (idx, c) in all_candidates.iter().enumerate() {
        if chosen.len() >= limit {
            break;
        }
        if !picked[idx] {
            picked[idx] = true;
            chosen.push(c.clone());
        }
    }

    chosen
}

fn stratified_pool_with_nms(
    mut all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    if duration > 60.0 {
        return stratified_pool_long_nms(all_candidates, limit, nms_sec.max(1.0));
    }
    all_candidates.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    let mut chosen: Vec<RawCandidate> = Vec::with_capacity(limit);
    let mut picked = vec![false; all_candidates.len()];

    let mut take_bucket = |min_frac: f64, max_frac: f64, cap: usize| {
        let mut taken = 0usize;
        for (idx, c) in all_candidates.iter().enumerate() {
            if taken >= cap || chosen.len() >= limit {
                break;
            }
            if picked[idx] {
                continue;
            }
            let frac = c.duration_sec / duration.max(1e-6);
            if frac < min_frac || frac >= max_frac {
                continue;
            }
            let dup = chosen.iter().any(|k| {
                (k.start_sec - c.start_sec).abs() < nms_sec
                    && (k.end_sec - c.end_sec).abs() < nms_sec
            });
            if dup {
                continue;
            }
            picked[idx] = true;
            chosen.push(c.clone());
            taken += 1;
        }
    };

    // First pass: always admit global top-scoring peaks before bucket stratification
    // so a mediocre candidate in a higher duration bucket can never NMS-suppress a global winner.
    take_bucket(0.0, 1.01, (limit / 3).max(24));
    take_bucket(0.68, 1.01, (limit * 4) / 16);
    take_bucket(0.42, 0.68, (limit * 4) / 16);
    take_bucket(0.18, 0.42, (limit * 3) / 16);

    for (idx, c) in all_candidates.iter().enumerate() {
        if chosen.len() >= limit {
            break;
        }
        if picked[idx] {
            continue;
        }
        let dup = chosen.iter().any(|k| {
            (k.start_sec - c.start_sec).abs() < nms_sec * 0.75
                && (k.end_sec - c.end_sec).abs() < nms_sec * 0.75
        });
        if dup {
            continue;
        }
        picked[idx] = true;
        chosen.push(c.clone());
    }

    chosen
}

use crate::dsp::features::{
    ExtractedFeatures, FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, chroma_cosine,
};
use crate::dsp::math::quantile_in_place;
use crate::dsp::rhythm::{BeatFeature, RhythmAnalysis};
use crate::dsp::types::{
    AnalysisMode, AnalysisRegime, LONG_TRACK_SEC, SILENCE_FLOOR_DB, VOCAL_TRACK_MASK_THRESH,
};
use crate::par::prelude::*;

const SPARSE_BEAT_STEP_THRESHOLD: usize = 650;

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
struct CandidateSearchCfg {
    mode: AnalysisMode,
    regime: AnalysisRegime,
    duration: f64,
    min_dur: f64,
    ref_rms_db: f32,
    track_is_silent: bool,
    is_percussive: bool,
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

#[inline]
fn rms_distance(a: &[f32], b: &[f32]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let sq: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| {
            let d = (x - y) as f64;
            d * d
        })
        .sum();
    (sq / a.len() as f64).sqrt()
}

fn mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    (-rms_distance(&a[1..], &b[1..]) * 0.24)
        .exp()
        .clamp(0.0, 1.0)
}

fn delta_mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    (-rms_distance(&a[1..], &b[1..]) * 0.55)
        .exp()
        .clamp(0.0, 1.0)
}

fn contrast_similarity(a: &[f32; NUM_CONTRAST], b: &[f32; NUM_CONTRAST]) -> f64 {
    (-rms_distance(a, b) / 10.0).exp().clamp(0.0, 1.0)
}

fn log_band_similarity(a: &[f32; NUM_BANDS], b: &[f32; NUM_BANDS]) -> f64 {
    (-rms_distance(a, b) * 0.65).exp().clamp(0.0, 1.0)
}

fn timbre_similarity(a: &BeatFeature, b: &BeatFeature) -> f64 {
    let band_sim = log_band_similarity(&a.log_bands, &b.log_bands);
    let cent_diff =
        ((a.centroid - b.centroid).abs() as f64) / (a.centroid.max(b.centroid).max(200.0) as f64);
    let cent_sim = (-cent_diff * 1.4).exp();
    let flat_sim = (1.0 - (a.flatness - b.flatness).abs() as f64).clamp(0.0, 1.0);
    let mfcc_sim = mfcc_similarity(&a.mfcc, &b.mfcc);
    let contrast_sim = contrast_similarity(&a.contrast, &b.contrast);

    (0.36 * band_sim + 0.32 * mfcc_sim + 0.14 * contrast_sim + 0.11 * cent_sim + 0.07 * flat_sim)
        .clamp(0.0, 1.0)
}

fn energy_similarity(db_a: f32, db_b: f32) -> f64 {
    (-((db_a - db_b).abs() as f64) / 8.5).exp().clamp(0.0, 1.0)
}

fn sub_bass_similarity(sub_a: f32, sub_b: f32) -> f64 {
    (-((sub_a - sub_b).abs() as f64) / 7.5)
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

fn build_recurrence_matrix(beats: &[BeatFeature]) -> Vec<Vec<f32>> {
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
            let frame_sim =
                0.36 * m_sim + 0.24 * dm_sim + 0.20 * c_sim + 0.10 * p_sim + 0.10 * e_sim;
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

fn apply_vocal_hook_rebate(
    cand: &mut RawCandidate,
    frames: &[FrameFeatures],
    frame_s: usize,
    frame_e: usize,
    fps: f64,
    rebate_scale: f64,
) {
    if cand.mid_vocal_cut <= 0.08 {
        return;
    }
    let hook = verify_vocal_hook_match(frames, frame_s, frame_e, fps);
    cand.vocal_hook_match = hook;
    if hook >= 0.90 {
        let discount = ((hook - 0.90) / 0.10).clamp(0.0, 1.0);
        let rebate = rebate_scale * cand.mid_vocal_cut * discount;
        cand.musical_score = (cand.musical_score + rebate).clamp(0.0, 1.0);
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

// Restrict long metered tracks to bar- or 2-beat-aligned pairs to bound O(n^2) search cost,
// preserving odd-meter bar multiples (5, 7, ...) and leaving ElasticRubato unconstrained.
#[inline]
fn should_skip_sparse_beat_step(
    n_beats: usize,
    len_beats: usize,
    bpb: usize,
    regime: AnalysisRegime,
) -> bool {
    n_beats > SPARSE_BEAT_STEP_THRESHOLD
        && regime != AnalysisRegime::ElasticRubato
        && !len_beats.is_multiple_of(bpb)
        && !len_beats.is_multiple_of(2)
}

fn median_beat_interval(beat_times: &[f64]) -> f64 {
    if beat_times.len() < 2 {
        return 0.5;
    }
    let mut ibis: Vec<f64> = beat_times
        .windows(2)
        .map(|w| (w[1] - w[0]).max(1e-4))
        .collect();
    quantile_in_place(&mut ibis, 0.5).unwrap_or(0.5)
}

fn compute_metered_vocal_cut(beats: &[BeatFeature], s: usize, e: usize) -> (f64, bool) {
    let cons_cut = 0.5 * (boundary_consonant(&beats[s]) + boundary_consonant(&beats[e]));
    let mid_cut_s =
        (beats[s].vocal_prev_tail.min(beats[s].vocal_at_boundary) as f64 - 0.07).max(0.0);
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
    (raw_mid_vocal_cut, clean_breath_entry)
}

fn score_metered_rhythm(
    len_beats: usize,
    bpb: usize,
    downbeat_aligned: bool,
    is_rubato: bool,
    duration: f64,
) -> f64 {
    let bar_aligned = len_beats.is_multiple_of(bpb);
    let bar_count = if bar_aligned { len_beats / bpb } else { 0 };
    let power_of_two_phrase =
        bar_count > 0 && (bar_count == 4 || bar_count == 8 || bar_count == 16 || bar_count == 32);
    let four_bar_mult = bar_count >= 4 && bar_count % 4 == 0;

    let mut rhythm: f64 = if is_rubato { 0.42 } else { 0.22 };
    if bar_aligned {
        rhythm += if is_rubato { 0.24 } else { 0.34 };
        if power_of_two_phrase {
            rhythm += 0.24;
        } else if four_bar_mult {
            rhythm += 0.18;
        } else if bar_count == 2 {
            rhythm += if bpb >= 5 || duration < 14.0 {
                0.20
            } else {
                0.14
            };
        } else if bar_count == 1 && (bpb >= 7 || duration < 8.0) {
            rhythm += 0.14;
        } else if bar_count % 2 == 0 {
            rhythm += 0.06;
        }
    } else if len_beats.is_multiple_of(2) {
        rhythm += 0.08;
    }
    if downbeat_aligned {
        rhythm += if is_rubato { 0.10 } else { 0.20 };
    }
    rhythm.clamp(0.0, 1.0)
}

fn compute_metered_drift_penalty(
    beats: &[BeatFeature],
    beat_times: &[f64],
    s: usize,
    e: usize,
    med_ibi: f64,
    bpb: usize,
    regime: AnalysisRegime,
) -> f64 {
    let n = beats.len();
    if regime == AnalysisRegime::ElasticRubato || n < 8 || s + 1 >= n || e == 0 || e <= s {
        return 0.0;
    }
    let len_beats = e - s;
    let dur = beat_times[e] - beat_times[s];
    let bar_aligned = len_beats.is_multiple_of(bpb);
    let bar_count = if bar_aligned { len_beats / bpb } else { 0 };
    let four_bar_mult = bar_count >= 4 && bar_count % 4 == 0;

    let ibi_s = (beat_times[s + 1] - beat_times[s]).max(1e-4);
    let ibi_e = (beat_times[e] - beat_times[e - 1]).max(1e-4);
    let local_mismatch = ((ibi_s - ibi_e).abs() / med_ibi).clamp(0.0, 0.5);
    let grid_err = ((dur - len_beats as f64 * med_ibi).abs() / med_ibi).clamp(0.0, 0.50);
    let loop_ibi = dur / (len_beats.max(1) as f64);
    let mut phase_err_sum = 0.0f64;
    for k in 1..len_beats {
        let actual_t = beat_times[s + k] - beat_times[s];
        let uniform_t = k as f64 * loop_ibi;
        phase_err_sum += (actual_t - uniform_t).abs() / med_ibi;
    }
    let mean_phase_drift = (phase_err_sum / (len_beats.max(1) as f64)).clamp(0.0, 0.5);
    let (half_drift, half_rms_mismatch) = if len_beats >= 8 && len_beats.is_multiple_of(2) {
        let half = len_beats / 2;
        let mut h_sum = 0.0f64;
        let mut r_sum = 0.0f64;
        for k in 0..half {
            let h_dur = beat_times[s + k + half] - beat_times[s + k];
            h_sum += (h_dur - 0.5 * dur).abs() / med_ibi;
            r_sum += (beats[s + k].rms_db - beats[s + k + half].rms_db).abs() as f64;
        }
        let half_f = half as f64;
        (
            (h_sum / half_f).clamp(0.0, 0.5),
            ((r_sum / half_f) / 12.0).clamp(0.0, 0.35),
        )
    } else {
        (mean_phase_drift, 0.0)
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
}

struct MeteredEvalCtx<'a> {
    beats: &'a [BeatFeature],
    beat_times: &'a [f64],
    recurrence: &'a [Vec<f32>],
    active_prefix: &'a [u32],
    cfg: &'a CandidateSearchCfg,
    bpb: usize,
    path_span: usize,
    quiet_threshold: f32,
    med_ibi: f64,
}

impl MeteredEvalCtx<'_> {
    fn evaluate_pair(
        &self,
        s: usize,
        e: usize,
        s_silent: bool,
        downbeat_aligned: bool,
    ) -> RawCandidate {
        let beats = self.beats;
        let n = beats.len();
        let len_beats = e - s;
        let dur = self.beat_times[e] - self.beat_times[s];
        let is_rubato = self.cfg.regime == AnalysisRegime::ElasticRubato;
        let vocal_mode_boost = self.cfg.vocal_mode_boost();

        let e_silent = !self.cfg.track_is_silent && beats[e].rms_db < self.quiet_threshold;
        let active_frac =
            (self.active_prefix[e] - self.active_prefix[s]) as f64 / len_beats.max(1) as f64;

        let (raw_mid_vocal_cut, clean_breath_entry) = compute_metered_vocal_cut(beats, s, e);

        // Shift seam weights toward post-seam context on clean vocal breath entries.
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
        let harmony = blend_seam_3(harmony_pre, harmony_post, harmony_next, clean_breath_entry);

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
        let timbre = blend_seam_3(timbre_pre, timbre_post, timbre_next, clean_breath_entry);

        let rec = recurrence_path_score_weighted(
            self.recurrence,
            s,
            e,
            self.path_span,
            if clean_breath_entry { 0.25 } else { 1.0 },
        );

        let rhythm = score_metered_rhythm(
            len_beats,
            self.bpb,
            downbeat_aligned,
            is_rubato,
            self.cfg.duration,
        );

        let energy_post = energy_similarity(beats[s].rms_db, beats[e].rms_db);
        let energy_pre = if s > 0 {
            energy_similarity(beats[s - 1].rms_db, beats[e - 1].rms_db)
        } else {
            energy_post
        };
        let energy_sim = blend_seam_2(energy_pre, energy_post, clean_breath_entry);

        let sub_post = sub_bass_similarity(beats[s].sub_bass_db, beats[e].sub_bass_db);
        let sub_pre = if s > 0 {
            sub_bass_similarity(beats[s - 1].sub_bass_db, beats[e - 1].sub_bass_db)
        } else {
            sub_post
        };
        let sub_match = blend_seam_2(sub_pre, sub_post, clean_breath_entry);

        let vocal_diff_cur = (beats[s].vocal_level - beats[e].vocal_level).abs() as f64;
        let vocal_diff_prev = if s > 0 {
            (beats[s - 1].vocal_level - beats[e - 1].vocal_level).abs() as f64
        } else {
            vocal_diff_cur
        };
        let vocal_mismatch = blend_seam_2(vocal_diff_prev, vocal_diff_cur, clean_breath_entry);

        let silence_penalty = if s_silent && e_silent {
            0.34
        } else if s_silent || e_silent {
            0.20
        } else {
            0.0
        } + if !self.cfg.track_is_silent && active_frac < 0.75 {
            (0.75 - active_frac) * 0.40
        } else {
            0.0
        };

        let vocal_mismatch_pen = (0.24 * vocal_mismatch * vocal_mode_boost).min(0.28);
        let sub_mismatch_penalty = (1.0 - sub_match) * 0.14;
        let seam_penalty = (silence_penalty + vocal_mismatch_pen + sub_mismatch_penalty).min(0.50);

        let provisional_vocal_pen = (0.38 * raw_mid_vocal_cut * vocal_mode_boost).min(0.45);
        let total_pool_penalty = (seam_penalty + provisional_vocal_pen).min(0.62);

        let drift_pen = compute_metered_drift_penalty(
            beats,
            self.beat_times,
            s,
            e,
            self.med_ibi,
            self.bpb,
            self.cfg.regime,
        );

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

        RawCandidate {
            start_sec: self.beat_times[s],
            end_sec: self.beat_times[e],
            start_beat: Some(s),
            end_beat: Some(e),
            regime: self.cfg.regime,
            musical_score,
            harmony,
            timbre,
            recurrence: rec,
            rhythm,
            seam_penalty,
            mid_vocal_cut: raw_mid_vocal_cut,
            vocal_hook_match: 0.0,
            duration_sec: dur,
            is_percussive: self.cfg.is_percussive,
        }
    }
}

fn collect_metered_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    recurrence: &[Vec<f32>],
    cfg: &CandidateSearchCfg,
) -> Vec<RawCandidate> {
    let beats = &rhythm.beat_features;
    let beat_times = &rhythm.beat_times;
    let n = beats.len();
    let bpb = (rhythm.beats_per_bar as usize).max(2);
    let min_beats = if n < bpb * 2 {
        (n / 2).max(2)
    } else {
        bpb.min(n.saturating_sub(1)).max(2)
    };
    let path_span = (bpb * 2).clamp(3, 8);
    let quiet_threshold = cfg.ref_rms_db - 26.0;

    let mut active_prefix = vec![0u32; n + 1];
    for i in 0..n {
        let is_active = cfg.track_is_silent || beats[i].rms_db >= quiet_threshold;
        active_prefix[i + 1] = active_prefix[i] + u32::from(is_active);
    }

    let eval_ctx = MeteredEvalCtx {
        beats,
        beat_times,
        recurrence,
        active_prefix: &active_prefix,
        cfg,
        bpb,
        path_span,
        quiet_threshold,
        med_ibi: median_beat_interval(beat_times),
    };

    let all_candidates: Vec<RawCandidate> = (0..n.saturating_sub(min_beats))
        .into_par_iter()
        .flat_map_iter(|s| {
            let mut local = Vec::new();
            let s_silent = !cfg.track_is_silent && beats[s].rms_db < quiet_threshold;
            let downbeat_aligned = (s + bpb - (rhythm.downbeat_offset % bpb)).is_multiple_of(bpb);

            for e in (s + min_beats)..n {
                let len_beats = e - s;
                if should_skip_sparse_beat_step(n, len_beats, bpb, cfg.regime) {
                    continue;
                }
                let dur = beat_times[e] - beat_times[s];
                if dur < cfg.min_dur {
                    continue;
                }
                local.push(eval_ctx.evaluate_pair(s, e, s_silent, downbeat_aligned));
            }
            local
        })
        .collect();

    if all_candidates.is_empty() {
        return Vec::new();
    }

    let mut pooled = stratified_pool(all_candidates, cfg.duration, 160);
    pooled.par_iter_mut().for_each(|cand| {
        if let (Some(sb), Some(eb)) = (cand.start_beat, cand.end_beat) {
            apply_vocal_hook_rebate(
                cand,
                &feat.frames,
                beats[sb].beat_frame,
                beats[eb].beat_frame,
                feat.frames_per_sec,
                0.05,
            );
        }
    });

    pooled.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pooled
}

fn downsample_superframes(
    feat: &ExtractedFeatures,
    onset_flux: &[f64],
    duration: f64,
) -> Vec<SuperFrame> {
    let n_frames = feat.frames.len();
    let fps = feat.frames_per_sec.max(1.0);
    let target_super = 380usize;
    let stride = (n_frames / target_super).max(1);
    let n_super = n_frames.div_ceil(stride);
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
        let mfcc_f: [f32; NUM_MFCC] = std::array::from_fn(|m| (mfcc[m] / cnt) as f32);
        let dmfcc_f: [f32; NUM_MFCC] = std::array::from_fn(|m| (dmfcc[m] / cnt) as f32);
        let contrast_f: [f32; NUM_CONTRAST] = std::array::from_fn(|k| (contrast[k] / cnt) as f32);
        let bands_f: [f32; NUM_BANDS] = std::array::from_fn(|b| (log_bands[b] / cnt) as f32);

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
    sframes
}

fn build_superframe_ssm(sframes: &[SuperFrame]) -> Vec<Vec<f32>> {
    let n_super = sframes.len();
    (0..n_super)
        .into_par_iter()
        .map(|i| {
            let mut row = vec![0.0f32; n_super];
            for j in 0..n_super {
                row[j] = if i == j {
                    1.0
                } else {
                    superframe_similarity(&sframes[i], &sframes[j]) as f32
                };
            }
            row
        })
        .collect()
}

// Diagonal checkerboard novelty where lower values mark stationary regions.
fn compute_checkerboard_novelty(ssm: &[Vec<f32>], nov_half: isize) -> Vec<f64> {
    let n_super = ssm.len();
    let mut novelty = vec![0.0f64; n_super];
    for (i, slot) in novelty.iter_mut().enumerate() {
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
        let c_avg = if cross_cnt > 0.0 {
            cross / cross_cnt
        } else {
            1.0
        };
        *slot = (s_avg - c_avg).clamp(0.0, 1.0);
    }
    novelty
}

struct BeatlessEvalCtx<'a> {
    sframes: &'a [SuperFrame],
    ssm: &'a [Vec<f32>],
    novelty: &'a [f64],
    active_prefix: &'a [u32],
    cfg: &'a CandidateSearchCfg,
    diag_span: usize,
    quiet_threshold: f32,
    track_has_vocals: bool,
}

impl BeatlessEvalCtx<'_> {
    fn evaluate_pair(&self, i: usize, j: usize, i_silent: bool) -> RawCandidate {
        let sframes = self.sframes;
        let n_super = sframes.len();
        let dur = sframes[j].time_sec - sframes[i].time_sec;
        let j_silent = !self.cfg.track_is_silent && sframes[j].rms_db < self.quiet_threshold;
        let active_frac =
            (self.active_prefix[j] - self.active_prefix[i]) as f64 / (j - i).max(1) as f64;

        let rec = recurrence_path_score_weighted(self.ssm, i, j, self.diag_span, 1.0);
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

        // Favor stationary boundaries on ambient tracks, breath pockets on vocal tracks,
        // and matching transition profiles when high recurrence confirms identical context.
        let nov_mismatch = 0.5 * (self.novelty[i] - self.novelty[j]).abs()
            + 0.5 * (0.5 * (self.novelty[i] + self.novelty[j])) * (1.0 - rec).clamp(0.0, 1.0);
        let stationarity = ((1.0 - nov_mismatch) * (1.0 - 0.8 * mid_vocal_cut)).clamp(0.0, 1.0);
        let onset_quiet =
            (1.0 - 0.35 * (sframes[i].onset + sframes[j].onset) as f64).clamp(0.0, 1.0);
        let breath_bonus = if self.track_has_vocals && mid_vocal_cut < 0.08 {
            0.18
        } else {
            0.0
        };
        let max_smooth = if self.cfg.regime == AnalysisRegime::ElasticRubato {
            0.72
        } else {
            1.0
        };
        let smoothness =
            (0.65 * stationarity + 0.35 * onset_quiet + breath_bonus).clamp(0.0, max_smooth);

        let silence_penalty = if i_silent && j_silent {
            0.36
        } else if i_silent || j_silent {
            0.22
        } else {
            0.0
        } + if !self.cfg.track_is_silent && active_frac < 0.72 {
            (0.72 - active_frac) * 0.42
        } else {
            0.0
        };

        let vocal_pen = (0.34 * mid_vocal_cut * self.cfg.vocal_mode_boost()).min(0.42);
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

        RawCandidate {
            start_sec: sframes[i].time_sec,
            end_sec: sframes[j].time_sec,
            start_beat: None,
            end_beat: None,
            regime: self.cfg.regime,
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
        }
    }
}

fn collect_beatless_candidates(
    feat: &ExtractedFeatures,
    onset_flux: &[f64],
    cfg: &CandidateSearchCfg,
) -> Vec<RawCandidate> {
    let n_frames = feat.frames.len();
    if n_frames < 8 || cfg.duration <= 0.5 {
        return Vec::new();
    }

    let sframes = downsample_superframes(feat, onset_flux, cfg.duration);
    let n_super = sframes.len();
    if n_super < 6 {
        return Vec::new();
    }

    let step_sec = (cfg.duration / n_super as f64).max(1e-4);
    let min_steps = ((cfg.min_dur / step_sec).ceil() as usize).clamp(2, n_super.saturating_sub(1));
    let diag_half = ((0.90 / step_sec).round() as isize).clamp(1, 10);
    let nov_half = ((0.65 / step_sec).round() as isize).clamp(1, 8);
    let quiet_threshold = cfg.ref_rms_db - 26.0;

    let ssm = build_superframe_ssm(&sframes);
    let novelty = compute_checkerboard_novelty(&ssm, nov_half);

    let mut active_prefix = vec![0u32; n_super + 1];
    for i in 0..n_super {
        let active = cfg.track_is_silent || sframes[i].rms_db >= quiet_threshold;
        active_prefix[i + 1] = active_prefix[i] + u32::from(active);
    }

    let track_has_vocals =
        sframes.iter().map(|s| s.vocal_cut).fold(0.0f32, f32::max) > VOCAL_TRACK_MASK_THRESH;

    let eval_ctx = BeatlessEvalCtx {
        sframes: &sframes,
        ssm: &ssm,
        novelty: &novelty,
        active_prefix: &active_prefix,
        cfg,
        diag_span: (diag_half as usize) * 2,
        quiet_threshold,
        track_has_vocals,
    };

    let margin_steps = ((0.18 / step_sec).round() as usize).min(n_super / 8);
    let i_lo = margin_steps;
    let i_hi = n_super.saturating_sub(min_steps + margin_steps).max(i_lo);
    let j_hi = n_super.saturating_sub(margin_steps);

    let all_candidates: Vec<RawCandidate> = (i_lo..i_hi)
        .into_par_iter()
        .flat_map_iter(|i| {
            let mut local = Vec::new();
            let i_silent = !cfg.track_is_silent && sframes[i].rms_db < quiet_threshold;
            for j in (i + min_steps)..j_hi {
                let dur = sframes[j].time_sec - sframes[i].time_sec;
                if dur < cfg.min_dur {
                    continue;
                }
                local.push(eval_ctx.evaluate_pair(i, j, i_silent));
            }
            local
        })
        .collect();

    if all_candidates.is_empty() {
        return Vec::new();
    }

    let mut pooled = stratified_pool_with_nms(
        all_candidates,
        cfg.duration,
        96,
        (cfg.duration * 0.012).clamp(0.16, 0.30),
    );

    let fps = feat.frames_per_sec.max(1.0);
    pooled.par_iter_mut().for_each(|cand| {
        let fi = ((cand.start_sec * fps).round() as usize).min(n_frames.saturating_sub(1));
        let fj = ((cand.end_sec * fps).round() as usize).min(n_frames.saturating_sub(1));
        apply_vocal_hook_rebate(cand, &feat.frames, fi, fj, fps, 0.04);
    });

    pooled.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pooled
}

#[inline]
fn boundary_consonant(beat: &BeatFeature) -> f64 {
    if beat.vocal_at_boundary > 0.08 || beat.vocal_prev_tail > 0.08 {
        beat.consonant_at_boundary as f64
    } else {
        0.0
    }
}

#[inline]
fn blend_seam_3(pre: f64, post: f64, next: f64, clean_breath: bool) -> f64 {
    if clean_breath {
        0.65 * post + 0.25 * next + 0.10 * pre
    } else {
        0.50 * post + 0.30 * pre + 0.20 * next
    }
}

#[inline]
fn blend_seam_2(pre: f64, post: f64, clean_breath: bool) -> f64 {
    if clean_breath {
        0.85 * post + 0.15 * pre
    } else {
        0.60 * post + 0.40 * pre
    }
}

#[derive(Clone, Copy)]
struct PoolPass {
    min_val: f64,
    max_val: f64,
    cap: usize,
    nms_sec: f64,
}

fn is_nms_duplicate(chosen: &[RawCandidate], cand: &RawCandidate, nms_sec: f64) -> bool {
    nms_sec > 0.0
        && chosen.iter().any(|k| {
            (k.start_sec - cand.start_sec).abs() < nms_sec
                && (k.end_sec - cand.end_sec).abs() < nms_sec
        })
}

fn take_matching_candidates(
    all_candidates: &[RawCandidate],
    picked: &mut [bool],
    chosen: &mut Vec<RawCandidate>,
    limit: usize,
    cap: usize,
    nms_sec: f64,
    matches: impl Fn(&RawCandidate) -> bool,
) {
    let mut taken = 0usize;
    for (idx, cand) in all_candidates.iter().enumerate() {
        if taken >= cap || chosen.len() >= limit {
            break;
        }
        if picked[idx] || !matches(cand) || is_nms_duplicate(chosen, cand, nms_sec) {
            continue;
        }
        picked[idx] = true;
        chosen.push(cand.clone());
        taken += 1;
    }
}

fn run_pool_passes(
    mut all_candidates: Vec<RawCandidate>,
    limit: usize,
    duration_scale: f64,
    passes: &[PoolPass],
) -> Vec<RawCandidate> {
    all_candidates.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    let mut chosen = Vec::with_capacity(limit.min(all_candidates.len()));
    let mut picked = vec![false; all_candidates.len()];

    for pass in passes {
        take_matching_candidates(
            &all_candidates,
            &mut picked,
            &mut chosen,
            limit,
            pass.cap,
            pass.nms_sec,
            |c| {
                let val = c.duration_sec * duration_scale;
                val >= pass.min_val && val < pass.max_val
            },
        );
        if chosen.len() >= limit {
            break;
        }
    }
    chosen
}

fn stratified_pool(
    all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
) -> Vec<RawCandidate> {
    if duration > LONG_TRACK_SEC {
        return stratified_pool_long_nms(all_candidates, limit, 1.0);
    }
    let inv_dur = 1.0 / duration.max(1e-6);
    let passes = [
        PoolPass {
            min_val: 0.70,
            max_val: 1.01,
            cap: (limit * 5) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.45,
            max_val: 0.70,
            cap: (limit * 5) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.20,
            max_val: 0.45,
            cap: (limit * 4) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: 0.0,
        },
    ];
    run_pool_passes(all_candidates, limit, inv_dur, &passes)
}

fn stratified_pool_long_nms(
    all_candidates: Vec<RawCandidate>,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    // Admit global top-scoring peaks before per-duration-bucket quotas so a weaker candidate
    // in an earlier bucket (e.g. 0..12s) cannot NMS-suppress a global winner in 12..28s.
    let top_cap = (limit / 4).max(24);
    let per_bucket = (limit / 5).max(8);
    let passes = [
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: top_cap,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: 12.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 12.0,
            max_val: 28.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 28.0,
            max_val: 65.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 65.0,
            max_val: f64::INFINITY,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: nms_sec * 0.75,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: 0.0,
        },
    ];
    run_pool_passes(all_candidates, limit, 1.0, &passes)
}

fn stratified_pool_with_nms(
    all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    if duration > LONG_TRACK_SEC {
        return stratified_pool_long_nms(all_candidates, limit, nms_sec.max(1.0));
    }
    let inv_dur = 1.0 / duration.max(1e-6);
    // Admit global top-scoring peaks before bucket stratification so a weaker candidate
    // in a longer-duration bucket cannot NMS-suppress a global winner.
    let passes = [
        PoolPass {
            min_val: 0.0,
            max_val: 1.01,
            cap: (limit / 3).max(24),
            nms_sec,
        },
        PoolPass {
            min_val: 0.68,
            max_val: 1.01,
            cap: (limit * 4) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.42,
            max_val: 0.68,
            cap: (limit * 4) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.18,
            max_val: 0.42,
            cap: (limit * 3) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: nms_sec * 0.75,
        },
    ];
    run_pool_passes(all_candidates, limit, inv_dur, &passes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::features::NUM_MELS;

    fn dummy_candidate(start_sec: f64, end_sec: f64, musical_score: f64) -> RawCandidate {
        RawCandidate {
            start_sec,
            end_sec,
            start_beat: None,
            end_beat: None,
            regime: AnalysisRegime::Metered,
            musical_score,
            harmony: musical_score,
            timbre: musical_score,
            recurrence: musical_score,
            rhythm: musical_score,
            seam_penalty: 0.0,
            mid_vocal_cut: 0.0,
            vocal_hook_match: 0.0,
            duration_sec: end_sec - start_sec,
            is_percussive: true,
        }
    }

    fn make_frame(
        pitch_class: usize,
        mfcc_seed: f32,
        hnr_pitch: f32,
        rms_db: f32,
    ) -> FrameFeatures {
        let mut cens_chroma = [0.0f32; 12];
        cens_chroma[pitch_class % 12] = 1.0;
        let mfcc = std::array::from_fn(|i| mfcc_seed + i as f32 * 0.4);
        let delta_mfcc = std::array::from_fn(|i| mfcc_seed * 0.2 - i as f32 * 0.05);
        FrameFeatures {
            bands4: [-18.0; 4],
            cens_chroma,
            mel_log: [-4.0; NUM_MELS],
            mfcc,
            delta_mfcc,
            delta_mfcc_norm: 0.25,
            contrast: [1.5; NUM_CONTRAST],
            svad: 0.0,
            consonant_mask: 0.0,
            vocal_cut_mask: 0.0,
            hnr_pitch,
            log_bands: [0.8; NUM_BANDS],
            rms_db,
            sub_bass_db: rms_db - 6.0,
            centroid: 1200.0,
            flatness: 0.08,
        }
    }

    fn make_beat(beat_frame: usize, pitch_class: usize, timbral_seed: f32) -> BeatFeature {
        let mut chroma = [0.0f32; 12];
        chroma[pitch_class % 12] = 1.0;
        BeatFeature {
            beat_frame,
            chroma,
            log_bands: std::array::from_fn(|i| 0.5 + timbral_seed + i as f32 * 0.03),
            mfcc: std::array::from_fn(|i| timbral_seed * 2.0 + i as f32 * 0.2),
            delta_mfcc: std::array::from_fn(|i| timbral_seed * 0.3 - i as f32 * 0.02),
            contrast: [1.4 + timbral_seed; NUM_CONTRAST],
            rms_db: -14.0,
            sub_bass_db: -18.0,
            centroid: 1100.0 + timbral_seed * 150.0,
            flatness: 0.06,
            onset: 0.45,
            vocal_level: 0.0,
            vocal_at_boundary: 0.0,
            vocal_prev_tail: 0.0,
            consonant_at_boundary: 0.0,
        }
    }

    fn make_extracted(frames: Vec<FrameFeatures>, fps: f64) -> ExtractedFeatures {
        let n = frames.len();
        ExtractedFeatures {
            frames,
            odf_mel_raw: vec![0.0; n],
            odf_complex_raw: vec![0.0; n],
            odf_low_raw: vec![0.0; n],
            odf_infogain_raw: vec![0.0; n],
            frame_size_main: 2048,
            frame_size_long: 4096,
            hop_size: 512,
            frames_per_sec: fps,
            tuning_cents: 0.0,
        }
    }

    #[test]
    fn cross_bucket_nms_preserves_global_winners_near_12s_28s_65s_and_short_boundaries() {
        // Long track (> 60s): weaker candidates just below 12.0s, 28.0s, and 65.0s must never
        // NMS-suppress higher-scoring global winners just above each boundary.
        let mut long_cands = vec![
            dummy_candidate(10.30, 21.90, 0.72), // 11.60s (0..12 bucket), within 1.0s NMS of 12.20s winner
            dummy_candidate(10.00, 22.20, 0.98), // 12.20s (12..28 bucket), global #1
            dummy_candidate(20.25, 47.95, 0.70), // 27.70s (12..28 bucket), within 1.0s NMS of 28.30s winner
            dummy_candidate(20.00, 48.30, 0.96), // 28.30s (28..65 bucket), global #2
            dummy_candidate(5.30, 69.90, 0.68), // 64.60s (28..65 bucket), within 1.0s NMS of 65.20s winner
            dummy_candidate(5.00, 70.20, 0.95), // 65.20s (65..inf bucket), global #3
        ];
        // Add well-separated filler across all buckets so quotas are exercised rather than trivial fallback.
        for k in 0..80usize {
            let start = 2.0 + k as f64 * 1.5;
            let dur = match k % 4 {
                0 => 8.0,
                1 => 18.0,
                2 => 36.0,
                _ => 72.0,
            };
            long_cands.push(dummy_candidate(start, start + dur, 0.50 - k as f64 * 0.002));
        }

        for pooled in [
            stratified_pool(long_cands.clone(), 160.0, 40),
            stratified_pool_with_nms(long_cands, 160.0, 40, 0.30),
        ] {
            for &(exp_s, exp_e) in &[(10.00, 22.20), (20.00, 48.30), (5.00, 70.20)] {
                assert!(
                    pooled
                        .iter()
                        .any(|c| (c.start_sec - exp_s).abs() < 1e-9
                            && (c.end_sec - exp_e).abs() < 1e-9),
                    "long-track pool dropped cross-bucket global winner ({exp_s}, {exp_e})"
                );
            }
            for &(sup_s, sup_e) in &[(10.30, 21.90), (20.25, 47.95), (5.30, 69.90)] {
                assert!(
                    !pooled
                        .iter()
                        .any(|c| (c.start_sec - sup_s).abs() < 1e-9
                            && (c.end_sec - sup_e).abs() < 1e-9),
                    "weaker cross-bucket NMS neighbor ({sup_s}, {sup_e}) should have been suppressed"
                );
            }
        }

        // <= 60s beatless pool (`stratified_pool_with_nms`): boundaries at 0.18, 0.42, 0.68 of duration.
        // On a 41.2s track, 0.68 * 41.2 = 28.016s; on a 28.6s track, 0.42 * 28.6 = 12.012s.
        let short_beatless = vec![
            dummy_candidate(4.08, 16.20, 0.74), // 12.12s (>= 0.42 * 28.6, longer bucket visited before 0.18..0.42)
            dummy_candidate(4.00, 15.95, 0.97), // 11.95s (< 0.42 * 28.6, global winner within 0.30s NMS)
            dummy_candidate(2.05, 21.65, 0.73), // 19.60s (>= 0.68 * 28.6)
            dummy_candidate(2.00, 21.40, 0.95), // 19.40s (< 0.68 * 28.6, global #2 within 0.30s NMS)
        ];
        let pooled_beatless = stratified_pool_with_nms(short_beatless, 28.6, 32, 0.30);
        assert!(
            pooled_beatless
                .iter()
                .any(|c| (c.start_sec - 4.00).abs() < 1e-9 && (c.end_sec - 15.95).abs() < 1e-9),
            "short beatless pool lost 12s-boundary global winner"
        );
        assert!(
            pooled_beatless
                .iter()
                .any(|c| (c.start_sec - 2.00).abs() < 1e-9 && (c.end_sec - 21.40).abs() < 1e-9),
            "short beatless pool lost 0.68-boundary global winner"
        );

        // <= 60s metered pool (`stratified_pool`): global winners near 12.0s (0.20 * 60s) and 27.0s (0.45 * 60s)
        // must survive stratification across 60.0s boundary tracks.
        let mut short_metered = vec![
            dummy_candidate(5.00, 16.90, 0.99), // 11.90s (< 0.20 * 60.0, outside top 3 fractional buckets)
            dummy_candidate(5.00, 17.20, 0.75), // 12.20s (>= 0.20 * 60.0)
            dummy_candidate(8.00, 34.90, 0.97), // 26.90s (< 0.45 * 60.0)
            dummy_candidate(8.00, 35.20, 0.74), // 27.20s (>= 0.45 * 60.0)
        ];
        for k in 0..40usize {
            let start = 1.0 + k as f64 * 0.5;
            short_metered.push(dummy_candidate(
                start,
                start + 44.0,
                0.60 - k as f64 * 0.005,
            ));
        }
        let pooled_metered = stratified_pool(short_metered, 60.0, 32);
        assert!(
            pooled_metered
                .iter()
                .any(|c| (c.start_sec - 5.00).abs() < 1e-9 && (c.end_sec - 16.90).abs() < 1e-9),
            "<=60s metered pool dropped sub-0.20 global winner near 12s"
        );
        assert!(
            pooled_metered
                .iter()
                .any(|c| (c.start_sec - 8.00).abs() < 1e-9 && (c.end_sec - 34.90).abs() < 1e-9),
            "<=60s metered pool dropped 26.9s global winner near 27s/28s"
        );
    }

    #[test]
    fn sparse_beat_step_guard_preserves_odd_meters_5_and_7_and_disables_in_rubato() {
        // Below or at 650 beats, guard never skips any beat span.
        for len_beats in 2..=25 {
            assert!(!should_skip_sparse_beat_step(
                650,
                len_beats,
                5,
                AnalysisRegime::Metered
            ));
        }

        // Above 650 beats in Metered 5/4: odd bar multiples (5, 15, 25) and even spans survive;
        // non-bar odd spans (3, 7, 9, 11, 13) are skipped.
        for keep in [4usize, 5, 6, 8, 10, 12, 15, 20, 25] {
            assert!(
                !should_skip_sparse_beat_step(660, keep, 5, AnalysisRegime::Metered),
                "5/4 sparse guard wrongly skipped len_beats={keep}"
            );
        }
        for skip in [3usize, 7, 9, 11, 13, 17] {
            assert!(
                should_skip_sparse_beat_step(660, skip, 5, AnalysisRegime::Metered),
                "5/4 sparse guard failed to skip non-bar odd len_beats={skip}"
            );
        }

        // Above 650 beats in Metered 7/8: odd bar multiples (7, 21, 35) and even spans survive;
        // non-bar odd spans (3, 5, 9, 11, 13, 15) are skipped.
        for keep in [6usize, 7, 8, 14, 16, 21, 28, 35] {
            assert!(
                !should_skip_sparse_beat_step(660, keep, 7, AnalysisRegime::Metered),
                "7/8 sparse guard wrongly skipped len_beats={keep}"
            );
        }
        for skip in [3usize, 5, 9, 11, 13, 15] {
            assert!(
                should_skip_sparse_beat_step(660, skip, 7, AnalysisRegime::Metered),
                "7/8 sparse guard failed to skip non-bar odd len_beats={skip}"
            );
        }

        // In ElasticRubato, sparse step guard is disabled even when n > 650.
        for len_beats in [3usize, 5, 7, 9, 11, 13] {
            assert!(
                !should_skip_sparse_beat_step(660, len_beats, 4, AnalysisRegime::ElasticRubato),
                "ElasticRubato must not skip odd beat span {len_beats}"
            );
            assert!(
                !should_skip_sparse_beat_step(660, len_beats, 5, AnalysisRegime::ElasticRubato),
                "ElasticRubato 5/4 must not skip odd beat span {len_beats}"
            );
        }
    }

    #[test]
    fn vocal_hook_exception_verifies_match_and_grants_score_rebate() {
        let fps = 50.0;
        let n_frames = 300;
        let mut frames: Vec<FrameFeatures> = (0..n_frames)
            .map(|i| make_frame(i % 12, (i % 7) as f32 * 0.3, 0.25, -16.0))
            .collect();

        // Plant an identical 2-second vocal hook centered around frames 60 and 180,
        // and a contrasting verse around frame 240.
        let hook_s = 60usize;
        let hook_e = 180usize;
        let verse_e = 240usize;
        for offset in -45isize..=45 {
            let pattern_pc = ((offset + 48) as usize / 8) % 12;
            let pattern_seed = 1.5 + (offset as f32 * 0.04).sin();
            let pattern_hnr = 0.82;
            let pattern_rms = -11.5;
            let hook_frame = make_frame(pattern_pc, pattern_seed, pattern_hnr, pattern_rms);
            frames[(hook_s as isize + offset) as usize] = hook_frame.clone();
            frames[(hook_e as isize + offset) as usize] = hook_frame;

            let contrast_frame =
                make_frame((pattern_pc + 6) % 12, -pattern_seed * 2.5, 0.30, -24.0);
            frames[(verse_e as isize + offset) as usize] = contrast_frame;
        }

        let match_same = verify_vocal_hook_match(&frames, hook_s, hook_e, fps);
        let match_diff = verify_vocal_hook_match(&frames, hook_s, verse_e, fps);
        assert!(
            match_same >= 0.99,
            "identical vocal hook neighborhood should score ~1.0, got {match_same}"
        );
        assert!(
            match_diff < 0.65,
            "contrasting verse neighborhood should score well below 0.90, got {match_diff}"
        );
        assert_eq!(verify_vocal_hook_match(&[], 0, 0, fps), 0.0);
        assert_eq!(verify_vocal_hook_match(&frames, n_frames, 0, fps), 0.0);

        let mut hook_cand = RawCandidate {
            musical_score: 0.72,
            mid_vocal_cut: 0.60,
            ..dummy_candidate(1.2, 3.6, 0.72)
        };
        apply_vocal_hook_rebate(&mut hook_cand, &frames, hook_s, hook_e, fps, 0.05);
        assert!(hook_cand.vocal_hook_match >= 0.99);
        let expected_rebate =
            0.05 * 0.60 * ((hook_cand.vocal_hook_match - 0.90) / 0.10).clamp(0.0, 1.0);
        assert!(
            (hook_cand.musical_score - (0.72 + expected_rebate)).abs() < 1e-9,
            "expected vocal hook score rebate {:.4}, got {:.4}",
            0.72 + expected_rebate,
            hook_cand.musical_score
        );

        let mut verse_cand = RawCandidate {
            musical_score: 0.72,
            mid_vocal_cut: 0.60,
            ..dummy_candidate(1.2, 4.8, 0.72)
        };
        apply_vocal_hook_rebate(&mut verse_cand, &frames, hook_s, verse_e, fps, 0.05);
        assert!(verse_cand.vocal_hook_match < 0.90);
        assert!(
            (verse_cand.musical_score - 0.72).abs() < 1e-12,
            "non-matching vocal cut must not receive hook rebate"
        );
    }

    #[test]
    fn clean_vocal_breath_entry_shifts_seam_blending_to_post_boundary() {
        let mut beats: Vec<BeatFeature> = (0..16).map(|i| make_beat(i * 20, 0, 0.1)).collect();

        // Beat 4 and beat 12: quiet pre-boundary tail + quiet boundary + strong vocal phrase pickup.
        for &idx in &[4usize, 12] {
            beats[idx].vocal_prev_tail = 0.04;
            beats[idx].vocal_at_boundary = 0.06;
            beats[idx].vocal_level = 0.10;
            beats[idx + 1].vocal_level = 0.55;
        }
        assert!(is_clean_phrase_entry(&beats, 4));
        assert!(is_clean_phrase_entry(&beats, 12));

        // Sustained vocal across boundary or flat instrumental beat must not qualify as clean breath entry.
        let mut sustained = beats.clone();
        sustained[4].vocal_prev_tail = 0.25;
        assert!(!is_clean_phrase_entry(&sustained, 4));
        assert!(!is_clean_phrase_entry(&beats, 2));

        // Make pre-seam beats (3 vs 11) clash in harmony/timbre/energy while post-seam beats (4,5 vs 12,13) match.
        beats[3] = make_beat(60, 1, -0.8);
        beats[3].rms_db = -24.0;
        beats[11] = make_beat(220, 7, 1.4);
        beats[11].rms_db = -9.0;

        let beat_times: Vec<f64> = (0..16).map(|i| i as f64 * 0.5).collect();
        let recurrence = build_recurrence_matrix(&beats);
        let active_prefix: Vec<u32> = (0..=16).map(|i| i as u32).collect();
        let cfg = CandidateSearchCfg {
            mode: AnalysisMode::Vocal,
            regime: AnalysisRegime::Metered,
            duration: 8.0,
            min_dur: 2.0,
            ref_rms_db: -12.0,
            track_is_silent: false,
            is_percussive: true,
        };
        let ctx_breath = MeteredEvalCtx {
            beats: &beats,
            beat_times: &beat_times,
            recurrence: &recurrence,
            active_prefix: &active_prefix,
            cfg: &cfg,
            bpb: 4,
            path_span: 6,
            quiet_threshold: -38.0,
            med_ibi: 0.5,
        };
        let cand_breath = ctx_breath.evaluate_pair(4, 12, false, true);

        // Compare against identical acoustics without vocal pickup after the boundary (no breath-entry shift).
        let mut no_entry_beats = beats.clone();
        for &idx in &[4usize, 5, 12, 13] {
            no_entry_beats[idx].vocal_level = 0.04;
        }
        let rec_no_entry = build_recurrence_matrix(&no_entry_beats);
        let ctx_plain = MeteredEvalCtx {
            beats: &no_entry_beats,
            recurrence: &rec_no_entry,
            ..ctx_breath
        };
        let cand_plain = ctx_plain.evaluate_pair(4, 12, false, true);

        assert!(
            cand_breath.harmony > cand_plain.harmony && cand_breath.timbre > cand_plain.timbre,
            "clean breath entry should weight matching post-boundary context higher: breath=({:.3}, {:.3}) vs plain=({:.3}, {:.3})",
            cand_breath.harmony,
            cand_breath.timbre,
            cand_plain.harmony,
            cand_plain.timbre
        );
        assert!(
            cand_breath.musical_score > cand_plain.musical_score,
            "clean breath entry should improve musical_score when pre-seam tails diverge: {:.4} vs {:.4}",
            cand_breath.musical_score,
            cand_plain.musical_score
        );
    }

    #[test]
    fn tempo_and_phrase_drift_penalties_are_monotonic_in_metered_and_zero_in_rubato() {
        let n_beats = 28usize;
        let base_ibi = 0.5f64;
        let beats: Vec<BeatFeature> = (0..n_beats)
            .map(|i| make_beat(i * 20, i % 4, 0.1))
            .collect();

        let build_drifted_times = |accel: f64| -> Vec<f64> {
            let mut times = Vec::with_capacity(n_beats);
            let mut t = 0.0f64;
            for k in 0..n_beats {
                times.push(t);
                let frac = k as f64 / n_beats as f64;
                t += base_ibi * (1.0 + accel * frac);
            }
            times
        };

        // 4-bar span (s=2..e=18, len=16, four_bar_mult=true): drift penalty increases monotonically in Metered.
        let mut prev_pen = -1.0f64;
        for accel in [0.0, 0.02, 0.05, 0.10] {
            let times = build_drifted_times(accel);
            let med = median_beat_interval(&times);
            let pen_metered = compute_metered_drift_penalty(
                &beats,
                &times,
                2,
                18,
                med,
                4,
                AnalysisRegime::Metered,
            );
            let pen_rubato = compute_metered_drift_penalty(
                &beats,
                &times,
                2,
                18,
                med,
                4,
                AnalysisRegime::ElasticRubato,
            );
            assert_eq!(pen_rubato, 0.0, "ElasticRubato drift penalty must be 0.0");
            if accel == 0.0 {
                assert!(
                    pen_metered.abs() < 1e-12,
                    "uniform grid must have 0 drift penalty"
                );
            } else {
                assert!(
                    pen_metered > prev_pen,
                    "Metered drift penalty not monotonic at accel={accel}: {pen_metered} <= {prev_pen}"
                );
            }
            prev_pen = pen_metered;
        }

        // 5-bar non-4-bar-multiple span (s=2..e=22, bar_count=5) under tempo drift incurs extra phrase_drift_pen
        // compared to 4-bar span (s=2..e=18, bar_count=4) and stays 0.0 in ElasticRubato.
        let drifted_times = build_drifted_times(0.12);
        let med_drifted = median_beat_interval(&drifted_times);
        let pen_4bar = compute_metered_drift_penalty(
            &beats,
            &drifted_times,
            2,
            18,
            med_drifted,
            4,
            AnalysisRegime::Metered,
        );
        let pen_5bar = compute_metered_drift_penalty(
            &beats,
            &drifted_times,
            2,
            22,
            med_drifted,
            4,
            AnalysisRegime::Metered,
        );
        assert!(
            pen_5bar >= pen_4bar + 0.12,
            "5-bar drifting loop should incur phrase_drift_pen over 4-bar loop: 5bar={pen_5bar:.4}, 4bar={pen_4bar:.4}"
        );
        assert_eq!(
            compute_metered_drift_penalty(
                &beats,
                &drifted_times,
                2,
                22,
                med_drifted,
                4,
                AnalysisRegime::ElasticRubato
            ),
            0.0
        );

        // End-to-end metered collection confirms higher drift lowers musical_score in Metered.
        let feat = make_extracted(vec![make_frame(0, 0.1, 0.2, -14.0); n_beats * 20], 40.0);
        let rec = build_recurrence_matrix(&beats);
        let cfg = CandidateSearchCfg {
            mode: AnalysisMode::Rhythmic,
            regime: AnalysisRegime::Metered,
            duration: 14.0,
            min_dur: 2.0,
            ref_rms_db: -14.0,
            track_is_silent: false,
            is_percussive: true,
        };
        let steady_rhythm = RhythmAnalysis {
            bpm: 120.0,
            bpm_confidence: 0.9,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.9,
            regime: AnalysisRegime::Metered,
            beat_times: build_drifted_times(0.0),
            onset_flux: vec![0.3; n_beats * 20],
            beat_features: beats.clone(),
        };
        let steady_cands = collect_metered_candidates(&feat, &steady_rhythm, &rec, &cfg);
        let drifted_rhythm = RhythmAnalysis {
            beat_times: drifted_times,
            ..steady_rhythm
        };
        let drifted_cands = collect_metered_candidates(&feat, &drifted_rhythm, &rec, &cfg);
        let steady_5bar = steady_cands
            .iter()
            .find(|c| c.start_beat == Some(0) && c.end_beat == Some(20))
            .expect("steady 5-bar candidate");
        let drifted_5bar = drifted_cands
            .iter()
            .find(|c| c.start_beat == Some(0) && c.end_beat == Some(20))
            .expect("drifted 5-bar candidate");
        assert!(steady_5bar.musical_score > drifted_5bar.musical_score + 0.10);
    }

    #[test]
    fn similarity_kernels_satisfy_bounds_symmetry_identity_and_mfcc0_invariance() {
        let a_beat = make_beat(0, 2, -0.6);
        let mut b_beat = make_beat(40, 9, 1.7);
        b_beat.rms_db = -32.0;
        b_beat.sub_bass_db = -45.0;
        b_beat.flatness = 0.65;

        let check_kernel = |name: &str, sim_aa: f64, sim_bb: f64, sim_ab: f64, sim_ba: f64| {
            for (tag, v) in [
                ("aa", sim_aa),
                ("bb", sim_bb),
                ("ab", sim_ab),
                ("ba", sim_ba),
            ] {
                assert!(
                    v.is_finite() && (0.0..=1.0).contains(&v),
                    "{name} ({tag}) out of [0, 1]: {v}"
                );
            }
            assert!(
                (sim_aa - 1.0).abs() < 1e-12,
                "{name} identity failed: {sim_aa}"
            );
            assert!(
                (sim_bb - 1.0).abs() < 1e-12,
                "{name} identity failed: {sim_bb}"
            );
            assert!(
                (sim_ab - sim_ba).abs() < 1e-12,
                "{name} symmetry failed: {sim_ab} vs {sim_ba}"
            );
            assert!(sim_ab < 1.0, "{name} distinct inputs should score < 1.0");
        };

        check_kernel(
            "mfcc_similarity",
            mfcc_similarity(&a_beat.mfcc, &a_beat.mfcc),
            mfcc_similarity(&b_beat.mfcc, &b_beat.mfcc),
            mfcc_similarity(&a_beat.mfcc, &b_beat.mfcc),
            mfcc_similarity(&b_beat.mfcc, &a_beat.mfcc),
        );
        check_kernel(
            "delta_mfcc_similarity",
            delta_mfcc_similarity(&a_beat.delta_mfcc, &a_beat.delta_mfcc),
            delta_mfcc_similarity(&b_beat.delta_mfcc, &b_beat.delta_mfcc),
            delta_mfcc_similarity(&a_beat.delta_mfcc, &b_beat.delta_mfcc),
            delta_mfcc_similarity(&b_beat.delta_mfcc, &a_beat.delta_mfcc),
        );
        check_kernel(
            "contrast_similarity",
            contrast_similarity(&a_beat.contrast, &a_beat.contrast),
            contrast_similarity(&b_beat.contrast, &b_beat.contrast),
            contrast_similarity(&a_beat.contrast, &b_beat.contrast),
            contrast_similarity(&b_beat.contrast, &a_beat.contrast),
        );
        check_kernel(
            "log_band_similarity",
            log_band_similarity(&a_beat.log_bands, &a_beat.log_bands),
            log_band_similarity(&b_beat.log_bands, &b_beat.log_bands),
            log_band_similarity(&a_beat.log_bands, &b_beat.log_bands),
            log_band_similarity(&b_beat.log_bands, &a_beat.log_bands),
        );
        check_kernel(
            "timbre_similarity",
            timbre_similarity(&a_beat, &a_beat),
            timbre_similarity(&b_beat, &b_beat),
            timbre_similarity(&a_beat, &b_beat),
            timbre_similarity(&b_beat, &a_beat),
        );
        check_kernel(
            "energy_similarity",
            energy_similarity(a_beat.rms_db, a_beat.rms_db),
            energy_similarity(b_beat.rms_db, b_beat.rms_db),
            energy_similarity(a_beat.rms_db, b_beat.rms_db),
            energy_similarity(b_beat.rms_db, a_beat.rms_db),
        );
        check_kernel(
            "sub_bass_similarity",
            sub_bass_similarity(a_beat.sub_bass_db, a_beat.sub_bass_db),
            sub_bass_similarity(b_beat.sub_bass_db, b_beat.sub_bass_db),
            sub_bass_similarity(a_beat.sub_bass_db, b_beat.sub_bass_db),
            sub_bass_similarity(b_beat.sub_bass_db, a_beat.sub_bass_db),
        );
        check_kernel(
            "chroma_cosine",
            chroma_cosine(&a_beat.chroma, &a_beat.chroma),
            chroma_cosine(&b_beat.chroma, &b_beat.chroma),
            chroma_cosine(&a_beat.chroma, &b_beat.chroma),
            chroma_cosine(&b_beat.chroma, &a_beat.chroma),
        );

        let sf_a = SuperFrame {
            time_sec: 1.0,
            chroma: a_beat.chroma,
            mfcc: a_beat.mfcc,
            delta_mfcc: a_beat.delta_mfcc,
            contrast: a_beat.contrast,
            log_bands: a_beat.log_bands,
            rms_db: a_beat.rms_db,
            sub_bass_db: a_beat.sub_bass_db,
            vocal_cut: 0.0,
            consonant: 0.0,
            onset: 0.1,
        };
        let sf_b = SuperFrame {
            time_sec: 5.0,
            chroma: b_beat.chroma,
            mfcc: b_beat.mfcc,
            delta_mfcc: b_beat.delta_mfcc,
            contrast: b_beat.contrast,
            log_bands: b_beat.log_bands,
            rms_db: b_beat.rms_db,
            sub_bass_db: b_beat.sub_bass_db,
            vocal_cut: 0.4,
            consonant: 0.2,
            onset: 0.6,
        };
        check_kernel(
            "superframe_similarity",
            superframe_similarity(&sf_a, &sf_a),
            superframe_similarity(&sf_b, &sf_b),
            superframe_similarity(&sf_a, &sf_b),
            superframe_similarity(&sf_b, &sf_a),
        );

        // mfcc[0] and delta_mfcc[0] carry overall log-energy / loudness and must be ignored.
        let mut loud_beat = a_beat.clone();
        loud_beat.mfcc[0] = a_beat.mfcc[0] + 125.0;
        loud_beat.delta_mfcc[0] = a_beat.delta_mfcc[0] - 90.0;
        assert!(
            (mfcc_similarity(&a_beat.mfcc, &loud_beat.mfcc) - 1.0).abs() < 1e-12,
            "mfcc_similarity must be invariant to mfcc[0] loudness offset"
        );
        assert!(
            (delta_mfcc_similarity(&a_beat.delta_mfcc, &loud_beat.delta_mfcc) - 1.0).abs() < 1e-12,
            "delta_mfcc_similarity must be invariant to delta_mfcc[0]"
        );
        assert!(
            (timbre_similarity(&a_beat, &loud_beat) - 1.0).abs() < 1e-12,
            "timbre_similarity must be invariant to mfcc[0]"
        );
        assert!(
            (mfcc_similarity(&loud_beat.mfcc, &b_beat.mfcc)
                - mfcc_similarity(&a_beat.mfcc, &b_beat.mfcc))
            .abs()
                < 1e-12
        );
    }
}

use super::nms::stratified_pool;
use super::similarity::{
    SymMatrix, apply_vocal_hook_rebate, blend_seam_2, blend_seam_3, boundary_consonant,
    energy_similarity, is_clean_phrase_entry, recurrence_path_score_weighted, sub_bass_similarity,
    timbre_similarity,
};
use super::{CandidateSearchCfg, RawCandidate};
use crate::dsp::features::{ExtractedFeatures, chroma_cosine};
use crate::dsp::math::quantile_in_place;
use crate::dsp::rhythm::{BeatFeature, RhythmAnalysis};
use crate::dsp::types::AnalysisRegime;
use crate::par::prelude::*;

pub(super) const SPARSE_BEAT_STEP_THRESHOLD: usize = 650;

// Restrict long metered tracks to bar- or 2-beat-aligned pairs to bound O(n^2) search cost,
// preserving odd-meter bar multiples (5, 7, ...) and leaving ElasticRubato unconstrained.
#[inline]
pub(super) fn should_skip_sparse_beat_step(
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

pub(super) fn median_beat_interval(beat_times: &[f64]) -> f64 {
    if beat_times.len() < 2 {
        return 0.5;
    }
    let mut ibis: Vec<f64> = beat_times
        .windows(2)
        .map(|w| (w[1] - w[0]).max(1e-4))
        .collect();
    quantile_in_place(&mut ibis, 0.5).unwrap_or(0.5)
}

pub(super) fn compute_metered_vocal_cut(beats: &[BeatFeature], s: usize, e: usize) -> (f64, bool) {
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

pub(super) fn score_metered_rhythm(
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

pub(super) fn compute_metered_drift_penalty(
    beats: &[BeatFeature],
    beat_times: &[f64],
    s: usize,
    e: usize,
    med_ibi: f64,
    bpb: usize,
    regime: AnalysisRegime,
) -> f64 {
    let n = beats.len().min(beat_times.len());
    if regime == AnalysisRegime::ElasticRubato || n < 8 || s + 1 >= n || e == 0 || e <= s || e >= n
    {
        return 0.0;
    }
    let len_beats = e - s;
    let dur = beat_times[e] - beat_times[s];
    let bar_aligned = len_beats.is_multiple_of(bpb);
    let bar_count = if bar_aligned { len_beats / bpb } else { 0 };
    let four_bar_mult = bar_count >= 4 && bar_count % 4 == 0;

    let len_f = len_beats.max(1) as f64;
    let inv_med_ibi = 1.0 / med_ibi;
    let t_s = beat_times[s];
    let ibi_s = (beat_times[s + 1] - t_s).max(1e-4);
    let ibi_e = (beat_times[e] - beat_times[e - 1]).max(1e-4);
    let local_mismatch = ((ibi_s - ibi_e).abs() * inv_med_ibi).clamp(0.0, 0.5);
    let grid_err = ((dur - len_f * med_ibi).abs() * inv_med_ibi).clamp(0.0, 0.50);
    let loop_ibi = dur / len_f;
    let mut phase_err_sum = 0.0f64;
    let mut uniform_t = loop_ibi;
    for &bt in &beat_times[s + 1..e] {
        let actual_t = bt - t_s;
        phase_err_sum += (actual_t - uniform_t).abs();
        uniform_t += loop_ibi;
    }
    let mean_phase_drift = ((phase_err_sum * inv_med_ibi) / len_f).clamp(0.0, 0.5);
    let (half_drift, half_rms_mismatch) = if len_beats >= 8 && len_beats.is_multiple_of(2) {
        let half = len_beats / 2;
        let half_dur = 0.5 * dur;
        let mut h_sum = 0.0f64;
        let mut r_sum = 0.0f64;
        for ((&bt0, &bt1), (b0, b1)) in beat_times[s..s + half]
            .iter()
            .zip(&beat_times[s + half..e])
            .zip(beats[s..s + half].iter().zip(&beats[s + half..e]))
        {
            h_sum += ((bt1 - bt0) - half_dur).abs();
            r_sum += (b0.rms_db - b1.rms_db).abs() as f64;
        }
        let half_f = half as f64;
        (
            ((h_sum * inv_med_ibi) / half_f).clamp(0.0, 0.5),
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

pub(super) struct MeteredEvalCtx<'a> {
    pub(super) beats: &'a [BeatFeature],
    pub(super) beat_times: &'a [f64],
    pub(super) recurrence: &'a SymMatrix,
    pub(super) active_prefix: &'a [u32],
    pub(super) cfg: &'a CandidateSearchCfg,
    pub(super) bpb: usize,
    pub(super) path_span: usize,
    pub(super) quiet_threshold: f32,
    pub(super) med_ibi: f64,
    pub(super) sustained_legato: bool,
}

impl MeteredEvalCtx<'_> {
    pub(super) fn evaluate_pair(
        &self,
        s: usize,
        e: usize,
        s_silent: bool,
        downbeat_aligned: bool,
    ) -> RawCandidate {
        let beats = self.beats;
        let n = beats.len().min(self.beat_times.len());
        if n == 0 || s >= n || e >= n || e <= s || e >= self.active_prefix.len() {
            return RawCandidate {
                start_sec: 0.0,
                end_sec: 0.0,
                start_beat: None,
                end_beat: None,
                regime: self.cfg.regime,
                musical_score: 0.0,
                harmony: 0.0,
                timbre: 0.0,
                recurrence: 0.0,
                rhythm: 0.0,
                seam_penalty: 1.0,
                mid_vocal_cut: 0.0,
                vocal_hook_match: 0.0,
                duration_sec: 0.0,
                is_percussive: self.cfg.is_percussive,
            };
        }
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

        let breath_valley_bonus = if self.sustained_legato
            && raw_mid_vocal_cut < 0.06
            && beats[s].vocal_at_boundary < 0.14
            && beats[e].vocal_at_boundary < 0.14
        {
            0.035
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
                + breath_valley_bonus
                - total_pool_penalty)
                .clamp(0.0, 1.0)
        } else {
            (0.23 * harmony
                + 0.27 * rec
                + 0.21 * rhythm
                + 0.14 * timbre
                + 0.08 * energy_sim
                + 0.07 * sub_match
                + breath_valley_bonus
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

pub(super) fn collect_metered_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    recurrence: &SymMatrix,
    cfg: &CandidateSearchCfg,
) -> Vec<RawCandidate> {
    let beats = &rhythm.beat_features;
    let beat_times = &rhythm.beat_times;
    let n = beats.len().min(beat_times.len()).min(recurrence.dim());
    if n < 2 {
        return Vec::new();
    }
    let bpb = (rhythm.beats_per_bar as usize).max(2);
    let min_beats = if n < bpb * 2 {
        (n / 2).max(2)
    } else {
        bpb.min(n.saturating_sub(1)).max(2)
    };
    let med_ibi = median_beat_interval(beat_times);
    let vocal_active_frac =
        beats[..n].iter().filter(|b| b.vocal_level >= 0.28).count() as f64 / n.max(1) as f64;
    let max_vocal_run_beats = beats[..n]
        .iter()
        .fold((0usize, 0usize), |(cur, best), b| {
            if b.vocal_level >= 0.30 {
                let next = cur + 1;
                (next, best.max(next))
            } else {
                (0, best)
            }
        })
        .1;
    let sustained_legato = !cfg.is_percussive
        && vocal_active_frac >= 0.30
        && (max_vocal_run_beats as f64 * med_ibi) >= 1.8;
    let path_span = if sustained_legato {
        (bpb * 2 + 2).clamp(4, 10)
    } else {
        (bpb * 2).clamp(3, 8)
    };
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
        med_ibi,
        sustained_legato,
    };

    let all_candidates: Vec<RawCandidate> = (0..n.saturating_sub(min_beats))
        .into_par_iter()
        .flat_map_iter(|s| {
            let mut local = Vec::with_capacity(n.saturating_sub(s + min_beats));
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

use super::analytic::SeamEvalScratch;
use super::correlation::compute_overlap_continuity;
use super::fade_policy::{
    AdaptiveFadeConfig, FadePlacement, LagLock, PocketShift, SeamContext, place_fade_window,
    select_crossfade_curve,
};
use super::metrics::{
    compute_beat_jitter_ms, compute_seam_energy_jump_db, compute_seam_spectral_dist, round3,
};
use super::refine::{
    refine_instrumental_rendered_seam, refine_percussive_hf_cliff, refine_vocal_sub_wrap,
};
use super::rendered_eval::compute_true_sub_bass_corr;
use super::wsola::{lock_lag_stage5a, shift_quiet_pocket_stage5b};
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::math::quantile_in_place;
use crate::dsp::types::{
    AnalysisRegime, CandidateDiagnostics, CrossfadeCurve, LONG_TRACK_SEC, SeamMetrics,
    VOCAL_TRACK_MASK_THRESH,
};
use crate::model::AudioData;

pub(crate) struct EvaluatedCandidate {
    pub start: f64,
    pub end: f64,
    pub loop_duration: f64,
    pub confidence: u8,
    pub raw_score: f64,
    pub crossfade_ms: f64,
    pub curve: CrossfadeCurve,
    pub bars: Option<u32>,
    pub diagnostics: CandidateDiagnostics,
    pub seam_metrics: SeamMetrics,
    pub bar_phase: u32,
}

pub(crate) struct TrackSeamStats {
    track_has_vocals: bool,
    sustained_vocal_frac: f64,
    max_vocal_run_sec: f64,
    low_onset_crispness: bool,
    p90_rms_db: Option<f64>,
}

impl TrackSeamStats {
    pub(crate) fn from_features(feat: &ExtractedFeatures) -> Self {
        let track_has_vocals = feat
            .frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max)
            > VOCAL_TRACK_MASK_THRESH;
        let sustained_vocal_frac = if feat.frames.is_empty() {
            0.0
        } else {
            feat.frames.iter().filter(|f| f.svad >= 0.35).count() as f64 / feat.frames.len() as f64
        };
        let mut cur_run = 0usize;
        let mut best_run = 0usize;
        let mut dip_gap = 0usize;
        for f in &feat.frames {
            if f.svad >= 0.35 {
                cur_run += 1 + dip_gap;
                dip_gap = 0;
                best_run = best_run.max(cur_run);
            } else if cur_run > 0 && dip_gap < 1 {
                dip_gap += 1;
            } else {
                cur_run = 0;
                dip_gap = 0;
            }
        }
        let max_vocal_run_sec = if feat.frames_per_sec > 0.0 {
            best_run as f64 / feat.frames_per_sec
        } else {
            0.0
        };

        let low_onset_crispness = if feat.odf_mel_raw.len() >= 16 {
            let mut vals: Vec<f64> = feat
                .odf_mel_raw
                .iter()
                .copied()
                .filter(|v| v.is_finite())
                .collect();
            if vals.len() >= 16 {
                let mean = vals.iter().sum::<f64>() / vals.len() as f64;
                let p95 = quantile_in_place(&mut vals, 0.95).unwrap_or(0.0);
                p95 / (mean + 1e-6) < 4.0
            } else {
                false
            }
        } else {
            false
        };

        let p90_rms_db = if feat.frames.len() >= 16 && feat.frames_per_sec > 0.0 {
            let mut all_rms: Vec<f64> = feat
                .frames
                .iter()
                .map(|f| f.rms_db as f64)
                .filter(|v| v.is_finite() && *v > -80.0)
                .collect();
            if all_rms.len() >= 16 {
                quantile_in_place(&mut all_rms, 0.90)
            } else {
                None
            }
        } else {
            None
        };

        Self {
            track_has_vocals,
            sustained_vocal_frac,
            max_vocal_run_sec,
            low_onset_crispness,
            p90_rms_db,
        }
    }
}

pub(crate) struct SeamScorer<'a> {
    pub data: &'a AudioData,
    pub feat: &'a ExtractedFeatures,
    pub beat_times: &'a [f64],
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub downbeat_offset: usize,
    pub max_crossfade_ms: Option<u32>,
    pub allow_long_span: bool,
    pub track_stats: &'a TrackSeamStats,
}

struct Stage5Alignment {
    lag_lock: LagLock,
    pocket: PocketShift,
    placed: FadePlacement,
    cap_ms: f64,
    actual_corr: f64,
    sub_bass_corr: f32,
    tail_center: usize,
    head_center: usize,
}

struct CandidatePenalties {
    phase_score: f64,
    duration_bonus: f64,
    long_span_penalty: f64,
    effective_vocal_risk: f64,
    vocal_cut_penalty: f64,
    energy_jump_db: f32,
    spectral_dist: f32,
    boundary_preroll_pen: f64,
    seam_spec_pen: f64,
    quiet_body_pen: f64,
}

impl SeamScorer<'_> {
    pub(crate) fn score(
        &self,
        raw: &RawCandidate,
        scratch: &mut SeamEvalScratch,
    ) -> EvaluatedCandidate {
        let sr = self.data.sample_rate as f64;
        let total_frames = self.data.frame_count();
        if total_frames < 3 || sr <= 0.0 {
            return tiny_buffer_fallback(raw, total_frames, sr);
        }
        let duration = total_frames as f64 / sr;
        let aligned = self.run_stage5_alignment(raw, sr, total_frames, scratch);
        let penalties = self.compute_candidate_penalties(raw, &aligned, sr, duration);
        self.assemble_evaluated_candidate(raw, &aligned, &penalties, sr)
    }

    fn run_stage5_alignment(
        &self,
        raw: &RawCandidate,
        sr: f64,
        total_frames: usize,
        scratch: &mut SeamEvalScratch,
    ) -> Stage5Alignment {
        let max_s = total_frames.saturating_sub(3).max(1);
        let base_s = (raw.start_sec * sr).round().clamp(1.0, max_s as f64) as isize;
        let max_e = total_frames.saturating_sub(1) as isize;
        let min_e = (base_s + 2).min(max_e);
        let base_e = (raw.end_sec * sr)
            .round()
            .clamp(min_e as f64, max_e.max(min_e) as f64) as isize;

        let (lag_lock, sub_cache) = lock_lag_stage5a(self.data, self.feat, raw, base_s, base_e);
        let ctx = SeamContext {
            data: self.data,
            feat: self.feat,
            raw,
            sr,
            total_frames,
            n_ch_f: self.data.channels.len().max(1) as f64,
            avg_sub_rms: lag_lock.avg_sub_rms,
            w_low_ncc: lag_lock.w_low_ncc,
        };

        let mut pocket = shift_quiet_pocket_stage5b(&ctx, base_s, lag_lock.locked_end, &sub_cache);
        if self.track_stats.track_has_vocals {
            refine_vocal_sub_wrap(&ctx, &mut pocket);
        }

        let is_long_ambient = raw.regime == AnalysisRegime::BeatlessContinuous
            || (!raw.is_percussive
                && (raw.start_beat.is_none()
                    || (raw.regime == AnalysisRegime::ElasticRubato
                        && self.track_stats.low_onset_crispness)));
        let is_legato_vocal = self.is_legato_vocal(raw);
        let default_cap_ms = if is_legato_vocal {
            450.0
        } else if is_long_ambient {
            900.0
        } else if raw.is_percussive {
            85.0
        } else {
            180.0
        };
        let cap_ms = self
            .max_crossfade_ms
            .map_or(default_cap_ms, |v| (v as f64).clamp(8.0, 1200.0));
        let min_sub_xfade_ms = if lag_lock.avg_sub_rms >= 1e-4 && lag_lock.sub_ratio >= 0.12 {
            20.0
        } else {
            10.0
        };
        let fade_cfg = AdaptiveFadeConfig {
            is_percussive: raw.is_percussive,
            is_long_ambient,
            is_legato_vocal,
            cap_ms,
            min_sub_xfade_ms,
        };

        if ctx.use_sub_guard()
            && raw.mid_vocal_cut < 0.05
            && (raw.is_percussive
                || (!self.track_stats.track_has_vocals
                    && raw.regime == AnalysisRegime::BeatlessContinuous))
        {
            if raw.is_percussive {
                refine_percussive_hf_cliff(&ctx, &mut pocket);
            }
            if !self.track_stats.track_has_vocals {
                refine_instrumental_rendered_seam(&ctx, fade_cfg, &mut pocket, scratch);
            }
        }

        let musical_period_samples = pocket.end_idx.saturating_sub(pocket.start_idx);
        let init_fade = fade_cfg.fade_samples(pocket.best_corr, musical_period_samples, sr);
        let placed = place_fade_window(pocket.start_idx, pocket.end_idx, init_fade, total_frames);

        let actual_corr = if placed.fade_samples >= 8
            && placed.end_idx >= placed.fade_samples
            && placed.start_idx + placed.fade_samples <= total_frames
        {
            let cont = compute_overlap_continuity(
                &self.data.channels,
                placed.end_idx - placed.fade_samples,
                placed.start_idx,
                placed.fade_samples,
                placed.end_idx - placed.fade_samples,
                placed.start_idx + placed.fade_samples,
            );
            (0.55 * cont.worst_corr + 0.45 * cont.avg_corr).clamp(-1.0, 1.0)
        } else {
            pocket.best_corr
        };

        // Center sub-bass correlation on the seam so tail and head stay exactly loop_duration apart.
        let sub_corr_len = placed
            .fade_samples
            .max(((0.045 * sr).round() as usize).min(musical_period_samples / 2))
            .max(16);
        let tail_center = placed.end_idx.saturating_sub(placed.fade_samples / 2);
        let head_center = placed.start_idx + placed.fade_samples / 2;
        let max_back = (sub_corr_len / 2).min(tail_center).min(head_center);
        let max_fwd = (sub_corr_len - sub_corr_len / 2)
            .min(total_frames.saturating_sub(tail_center))
            .min(total_frames.saturating_sub(head_center));
        let sub_bass_corr = compute_true_sub_bass_corr(
            &self.data.channels,
            sr,
            tail_center - max_back,
            head_center - max_back,
            max_back + max_fwd,
            actual_corr,
        );

        Stage5Alignment {
            lag_lock,
            pocket,
            placed,
            cap_ms,
            actual_corr,
            sub_bass_corr,
            tail_center,
            head_center,
        }
    }

    fn compute_candidate_penalties(
        &self,
        raw: &RawCandidate,
        aligned: &Stage5Alignment,
        sr: f64,
        duration: f64,
    ) -> CandidatePenalties {
        let final_start = aligned.placed.start_idx as f64 / sr;
        let final_end = aligned.placed.end_idx as f64 / sr;
        let loop_duration = (aligned
            .placed
            .end_idx
            .saturating_sub(aligned.placed.start_idx)
            .saturating_sub(aligned.placed.fade_samples)) as f64
            / sr;

        let eff_phase_corr = if aligned.lag_lock.w_low_ncc > 0.15 {
            0.55 * aligned.actual_corr + 0.45 * aligned.sub_bass_corr as f64
        } else {
            aligned.actual_corr
        };
        let phase_score = ((eff_phase_corr + 1.0) * 0.5).clamp(0.0, 1.0);
        let duration_bonus = (loop_duration / duration.clamp(1e-6, 32.0)).clamp(0.0, 1.0) * 0.015;
        let long_span_penalty = if !self.allow_long_span && duration > LONG_TRACK_SEC {
            0.03 * ((loop_duration / duration.max(1e-6) - 0.55) / 0.45).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let exact_repeat =
            (aligned.actual_corr >= 0.93 && raw.harmony >= 0.97 && raw.timbre >= 0.95)
                || raw.vocal_hook_match >= 0.92;
        let vocal_discount = if exact_repeat {
            0.75
        } else if raw.vocal_hook_match >= 0.86 {
            0.85
        } else {
            1.0
        };
        let effective_vocal_risk = (raw.mid_vocal_cut * vocal_discount).clamp(0.0, 1.0);
        let vocal_cut_penalty = effective_vocal_risk * 0.36;

        let energy_jump_db = compute_seam_energy_jump_db(
            &self.data.channels,
            sr,
            aligned.tail_center,
            aligned.head_center,
        );
        let spectral_dist = compute_seam_spectral_dist(
            self.feat,
            aligned.head_center as f64 / sr,
            aligned.tail_center as f64 / sr,
            (1.0 - raw.timbre).clamp(0.0, 1.0) as f32,
        );
        let boundary_preroll_pen = if raw.is_percussive
            && aligned.pocket.start_idx < aligned.placed.fade_samples
            && duration > 6.0
        {
            0.04
        } else {
            0.0
        };
        let seam_spec_pen = (spectral_dist as f64 * 0.45).min(0.18);
        let quiet_body_pen = if let Some(p90_db) = self.track_stats.p90_rms_db {
            let fi_lo = ((final_start * self.feat.frames_per_sec).round() as usize)
                .min(self.feat.frames.len() - 1);
            let fi_hi = ((final_end * self.feat.frames_per_sec).round() as usize)
                .clamp(fi_lo + 1, self.feat.frames.len());
            if fi_hi > fi_lo {
                let loop_mean_db = self.feat.frames[fi_lo..fi_hi]
                    .iter()
                    .map(|f| f.rms_db as f64)
                    .sum::<f64>()
                    / (fi_hi - fi_lo) as f64;
                0.015 * (p90_db - loop_mean_db - 4.0).clamp(0.0, 8.0)
            } else {
                0.0
            }
        } else {
            0.0
        };

        CandidatePenalties {
            phase_score,
            duration_bonus,
            long_span_penalty,
            effective_vocal_risk,
            vocal_cut_penalty,
            energy_jump_db,
            spectral_dist,
            boundary_preroll_pen,
            seam_spec_pen,
            quiet_body_pen,
        }
    }

    #[inline]
    fn is_legato_vocal(&self, raw: &RawCandidate) -> bool {
        !raw.is_percussive
            && self.track_stats.sustained_vocal_frac >= 0.30
            && self.track_stats.max_vocal_run_sec >= 1.8
    }

    fn assemble_evaluated_candidate(
        &self,
        raw: &RawCandidate,
        aligned: &Stage5Alignment,
        pen: &CandidatePenalties,
        sr: f64,
    ) -> EvaluatedCandidate {
        let curve = select_crossfade_curve(
            raw.is_percussive,
            self.is_legato_vocal(raw),
            aligned.actual_corr,
        );
        let final_crossfade_ms =
            ((aligned.placed.fade_samples as f64 / sr) * 1000.0).clamp(0.0, aligned.cap_ms);
        let final_crossfade_ms = (final_crossfade_ms * 10.0).round() / 10.0;
        let final_start = aligned.placed.start_idx as f64 / sr;
        let final_end = aligned.placed.end_idx as f64 / sr;
        let loop_duration = (aligned
            .placed
            .end_idx
            .saturating_sub(aligned.placed.start_idx)
            .saturating_sub(aligned.placed.fade_samples)) as f64
            / sr;

        let combined = if raw.regime == AnalysisRegime::BeatlessContinuous {
            (0.27 * raw.harmony
                + 0.28 * raw.recurrence
                + 0.12 * raw.rhythm
                + 0.20 * pen.phase_score
                + 0.13 * raw.timbre
                + pen.duration_bonus
                - pen.long_span_penalty
                - raw.seam_penalty
                - pen.vocal_cut_penalty
                - pen.seam_spec_pen
                - pen.quiet_body_pen)
                .clamp(0.0, 1.0)
        } else {
            (0.23 * raw.harmony
                + 0.24 * raw.recurrence
                + 0.19 * raw.rhythm
                + 0.23 * pen.phase_score
                + 0.11 * raw.timbre
                + pen.duration_bonus
                - pen.long_span_penalty
                - raw.seam_penalty
                - pen.vocal_cut_penalty
                - pen.boundary_preroll_pen
                - pen.seam_spec_pen
                - pen.quiet_body_pen)
                .clamp(0.0, 1.0)
        };

        let confidence = (10.0 + combined * 89.0).round().clamp(1.0, 99.0) as u8;
        let bpb = self.beats_per_bar.max(1) as usize;
        let bars = if raw.regime != AnalysisRegime::BeatlessContinuous && self.bpm > 1.0 {
            let bar_sec = (60.0 / self.bpm) * bpb as f64;
            let bars_exact = loop_duration / bar_sec;
            let bars_rounded = bars_exact.round();
            if bars_rounded >= 1.0 && (bars_exact - bars_rounded).abs() <= 0.18 {
                Some(bars_rounded as u32)
            } else {
                None
            }
        } else {
            None
        };

        let (bar_phase, bar_phase_err) = match (raw.start_beat, raw.end_beat) {
            (Some(sb), Some(eb))
                if eb >= sb && raw.regime != AnalysisRegime::BeatlessContinuous =>
            {
                (
                    ((sb + bpb - (self.downbeat_offset % bpb)) % bpb) as u32,
                    ((eb - sb) % bpb) as u32,
                )
            }
            _ => (0, 0),
        };

        let beat_jitter_ms = compute_beat_jitter_ms(raw, self.beat_times, self.bpm, loop_duration);
        let seam_metrics = SeamMetrics {
            sub_bass_corr: aligned.sub_bass_corr,
            energy_jump_db: pen.energy_jump_db,
            spectral_dist: pen.spectral_dist,
            vocal_cut_risk: pen.effective_vocal_risk as f32,
            beat_jitter_ms,
            bar_phase_err,
        };

        EvaluatedCandidate {
            start: final_start,
            end: final_end,
            loop_duration,
            confidence,
            raw_score: combined,
            crossfade_ms: final_crossfade_ms,
            curve,
            bars,
            diagnostics: CandidateDiagnostics {
                harmony: round3(raw.harmony),
                recurrence: round3(raw.recurrence),
                rhythm: round3(raw.rhythm),
                phase: round3(pen.phase_score),
                timbre: round3(raw.timbre),
            },
            seam_metrics,
            bar_phase,
        }
    }
}

fn tiny_buffer_fallback(raw: &RawCandidate, total_frames: usize, sr: f64) -> EvaluatedCandidate {
    let safe_dur = if sr > 0.0 {
        total_frames as f64 / sr
    } else {
        0.0
    };
    EvaluatedCandidate {
        start: 0.0,
        end: safe_dur,
        loop_duration: safe_dur,
        confidence: 10,
        raw_score: 0.0,
        crossfade_ms: 0.0,
        curve: CrossfadeCurve::EqualPower,
        bars: None,
        diagnostics: CandidateDiagnostics {
            harmony: round3(raw.harmony),
            recurrence: round3(raw.recurrence),
            rhythm: round3(raw.rhythm),
            phase: 0.5,
            timbre: round3(raw.timbre),
        },
        seam_metrics: SeamMetrics::default(),
        bar_phase: 0,
    }
}

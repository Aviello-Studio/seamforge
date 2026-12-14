use rustfft::FftPlanner;

use super::align::{
    AdaptiveFadeConfig, SeamContext, compute_true_sub_bass_corr, lock_lag_stage5a,
    place_fade_window, refine_instrumental_rendered_seam, refine_percussive_hf_cliff,
    refine_vocal_sub_wrap, select_crossfade_curve, shift_quiet_pocket_stage5b,
};
use super::render::compute_overlap_continuity;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{ExtractedFeatures, NUM_MELS};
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
    pub track_stats: &'a TrackSeamStats,
}

impl SeamScorer<'_> {
    pub(crate) fn score(
        &self,
        raw: &RawCandidate,
        fft_planner: &mut FftPlanner<f64>,
    ) -> EvaluatedCandidate {
        let data = self.data;
        let feat = self.feat;
        let sr = data.sample_rate as f64;
        let total_frames = data.frame_count();
        let duration = total_frames as f64 / sr;

        let base_s = (raw.start_sec * sr)
            .round()
            .clamp(1.0, (total_frames.saturating_sub(2)) as f64) as isize;
        let base_e = (raw.end_sec * sr)
            .round()
            .clamp((base_s + 2) as f64, (total_frames.saturating_sub(1)) as f64)
            as isize;

        let lag_lock = lock_lag_stage5a(data, feat, raw, base_s, base_e);

        let ctx = SeamContext {
            data,
            feat,
            raw,
            sr,
            total_frames,
            n_ch_f: data.channels.len().max(1) as f64,
            avg_sub_rms: lag_lock.avg_sub_rms,
            w_low_ncc: lag_lock.w_low_ncc,
        };

        let mut pocket = shift_quiet_pocket_stage5b(&ctx, base_s, lag_lock.locked_end);

        if self.track_stats.track_has_vocals {
            refine_vocal_sub_wrap(&ctx, &mut pocket);
        }

        let is_long_ambient = raw.regime == AnalysisRegime::BeatlessContinuous
            || (!raw.is_percussive
                && (raw.start_beat.is_none()
                    || (raw.regime == AnalysisRegime::ElasticRubato
                        && self.track_stats.low_onset_crispness)));
        let default_cap_ms = if is_long_ambient {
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
                refine_instrumental_rendered_seam(&ctx, fade_cfg, &mut pocket, fft_planner);
            }
        }

        let s_refined = pocket.start_idx;
        let e_refined = pocket.end_idx;
        let best_corr = pocket.best_corr;

        let musical_period_samples = e_refined - s_refined;
        let init_fade = fade_cfg.fade_samples(best_corr, musical_period_samples, sr);
        let placed = place_fade_window(s_refined, e_refined, init_fade, total_frames);
        let final_start_idx = placed.start_idx;
        let final_end_idx = placed.end_idx;
        let fade_samples = placed.fade_samples;

        let actual_corr = if fade_samples >= 8
            && final_end_idx >= fade_samples
            && final_start_idx + fade_samples <= total_frames
        {
            let cont = compute_overlap_continuity(
                &data.channels,
                final_end_idx - fade_samples,
                final_start_idx,
                fade_samples,
                final_end_idx - fade_samples,
                final_start_idx + fade_samples,
            );
            (0.55 * cont.worst_corr + 0.45 * cont.avg_corr).clamp(-1.0, 1.0)
        } else {
            best_corr
        };

        // Center sub-bass correlation on the seam so tail and head stay exactly loop_duration apart.
        let sub_corr_len = fade_samples
            .max(((0.045 * sr).round() as usize).min(musical_period_samples / 2))
            .max(16);
        let tail_center = final_end_idx.saturating_sub(fade_samples / 2);
        let head_center = final_start_idx + fade_samples / 2;
        let max_back = (sub_corr_len / 2).min(tail_center).min(head_center);
        let max_fwd = (sub_corr_len - sub_corr_len / 2)
            .min(total_frames.saturating_sub(tail_center))
            .min(total_frames.saturating_sub(head_center));
        let aligned_sub_len = max_back + max_fwd;
        let sub_tail_start = tail_center - max_back;
        let sub_head_start = head_center - max_back;
        let sub_bass_corr = compute_true_sub_bass_corr(
            &data.channels,
            sr,
            sub_tail_start,
            sub_head_start,
            aligned_sub_len,
            actual_corr,
        );

        let curve = select_crossfade_curve(raw.is_percussive, actual_corr);

        let final_crossfade_ms = ((fade_samples as f64 / sr) * 1000.0).clamp(0.0, cap_ms);
        let final_crossfade_ms = (final_crossfade_ms * 10.0).round() / 10.0;
        let final_start = final_start_idx as f64 / sr;
        let final_end = final_end_idx as f64 / sr;
        let loop_duration =
            ((final_end_idx - final_start_idx).saturating_sub(fade_samples)) as f64 / sr;

        let eff_phase_corr = if lag_lock.w_low_ncc > 0.15 {
            0.55 * actual_corr + 0.45 * sub_bass_corr as f64
        } else {
            actual_corr
        };
        let phase_score = ((eff_phase_corr + 1.0) * 0.5).clamp(0.0, 1.0);
        let duration_bonus = (loop_duration / duration.clamp(1e-6, 32.0)).clamp(0.0, 1.0) * 0.015;
        let long_span_penalty = if duration > LONG_TRACK_SEC {
            0.03 * ((loop_duration / duration.max(1e-6) - 0.55) / 0.45).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let exact_repeat = (actual_corr >= 0.93 && raw.harmony >= 0.97 && raw.timbre >= 0.95)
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

        let energy_jump_db =
            compute_seam_energy_jump_db(&data.channels, sr, tail_center, head_center);
        let spectral_dist = compute_seam_spectral_dist(
            feat,
            head_center as f64 / sr,
            tail_center as f64 / sr,
            (1.0 - raw.timbre).clamp(0.0, 1.0) as f32,
        );
        let boundary_preroll_pen =
            if raw.is_percussive && s_refined < fade_samples && duration > 6.0 {
                0.04
            } else {
                0.0
            };
        let seam_spec_pen = (spectral_dist as f64 * 0.45).min(0.18);
        let quiet_body_pen = if let Some(p90_db) = self.track_stats.p90_rms_db {
            let fi_lo =
                ((final_start * feat.frames_per_sec).round() as usize).min(feat.frames.len() - 1);
            let fi_hi = ((final_end * feat.frames_per_sec).round() as usize)
                .clamp(fi_lo + 1, feat.frames.len());
            if fi_hi > fi_lo {
                let loop_mean_db = feat.frames[fi_lo..fi_hi]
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

        let combined = if raw.regime == AnalysisRegime::BeatlessContinuous {
            (0.27 * raw.harmony
                + 0.28 * raw.recurrence
                + 0.12 * raw.rhythm
                + 0.20 * phase_score
                + 0.13 * raw.timbre
                + duration_bonus
                - long_span_penalty
                - raw.seam_penalty
                - vocal_cut_penalty
                - seam_spec_pen
                - quiet_body_pen)
                .clamp(0.0, 1.0)
        } else {
            (0.23 * raw.harmony
                + 0.24 * raw.recurrence
                + 0.19 * raw.rhythm
                + 0.23 * phase_score
                + 0.11 * raw.timbre
                + duration_bonus
                - long_span_penalty
                - raw.seam_penalty
                - vocal_cut_penalty
                - boundary_preroll_pen
                - seam_spec_pen
                - quiet_body_pen)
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
            (Some(sb), Some(eb)) if raw.regime != AnalysisRegime::BeatlessContinuous => (
                ((sb + bpb - (self.downbeat_offset % bpb)) % bpb) as u32,
                ((eb - sb) % bpb) as u32,
            ),
            _ => (0, 0),
        };

        let beat_jitter_ms = compute_beat_jitter_ms(raw, self.beat_times, self.bpm, loop_duration);

        let seam_metrics = SeamMetrics {
            sub_bass_corr,
            energy_jump_db,
            spectral_dist,
            vocal_cut_risk: effective_vocal_risk as f32,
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
                phase: round3(phase_score),
                timbre: round3(raw.timbre),
            },
            seam_metrics,
            bar_phase,
        }
    }
}

fn compute_seam_spectral_dist(
    feat: &ExtractedFeatures,
    start_sec: f64,
    end_sec: f64,
    fallback_dist: f32,
) -> f32 {
    let n = feat.frames.len();
    if n < 4 || feat.frames_per_sec <= 0.0 {
        return fallback_dist;
    }
    let fps = feat.frames_per_sec;
    let fi_start = ((start_sec * fps).round() as usize).min(n - 1);
    let fi_end = ((end_sec * fps).round() as usize).min(n - 1);
    let win = ((0.080 * fps).round() as usize).clamp(1, 8);

    let avg_mel = |lo: usize, hi: usize| -> [f64; NUM_MELS] {
        let mut acc = [0.0f64; NUM_MELS];
        let count = (hi - lo).max(1) as f64;
        for f in &feat.frames[lo..hi] {
            for m in 0..NUM_MELS {
                acc[m] += f.mel_log[m] as f64;
            }
        }
        for v in &mut acc {
            *v /= count;
        }
        acc
    };

    let pre_back = (win / 2).min(fi_end).min(fi_start);
    let pre_fwd = (win - win / 2).min(n - fi_end).min(n - fi_start);
    let (pre_lo, pre_hi, post_lo, post_hi) = if pre_back + pre_fwd >= 1 {
        (
            fi_end - pre_back,
            fi_end + pre_fwd,
            fi_start - pre_back,
            fi_start + pre_fwd,
        )
    } else {
        let pre_lo = fi_end.saturating_sub(win);
        let pre_hi = fi_end.max(pre_lo + 1).min(n);
        let post_lo = fi_start.min(n - 1);
        let post_hi = (fi_start + win).max(post_lo + 1).min(n);
        (pre_lo, pre_hi, post_lo, post_hi)
    };

    let a = avg_mel(pre_lo, pre_hi);
    let b = avg_mel(post_lo, post_hi);

    // Shift log-mel to non-negative relative profile before cosine distance.
    let mut min_v = f64::INFINITY;
    for m in 0..NUM_MELS {
        min_v = min_v.min(a[m]).min(b[m]);
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for m in 0..NUM_MELS {
        let va = (a[m] - min_v).max(0.0);
        let vb = (b[m] - min_v).max(0.0);
        dot += va * vb;
        na += va * va;
        nb += vb * vb;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-9 {
        let mel_dist = (1.0 - (dot / denom).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        (0.65 * mel_dist + 0.35 * fallback_dist as f64).clamp(0.0, 1.0) as f32
    } else {
        fallback_dist
    }
}

pub(super) fn compute_beat_jitter_ms(
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    loop_duration: f64,
) -> f32 {
    if raw.regime == AnalysisRegime::BeatlessContinuous
        || !loop_duration.is_finite()
        || loop_duration <= 0.0
    {
        return 0.0;
    }

    let bpm_ibi_raw = if bpm.is_finite() && bpm > 1.0 {
        60.0 / bpm.max(30.0)
    } else {
        0.5
    };

    let (ref_ibi, boundary_phase_err_sec) = match (raw.start_beat, raw.end_beat) {
        (Some(sb), Some(eb))
            if eb > sb
                && eb < beat_times.len()
                && beat_times[sb..=eb].iter().all(|v| v.is_finite()) =>
        {
            let m = eb - sb;
            let span_dur = (beat_times[eb] - beat_times[sb]).max(1e-4);
            let span_ibi = (span_dur / m as f64).max(0.1);

            // Fit an OLS linear beat grid across [sb..=eb] so zero-mean inner-beat onset scatter cancels.
            let slope_ibi = if m >= 4 {
                let count = (m + 1) as f64;
                let mean_k = 0.5 * m as f64;
                let mean_t = beat_times[sb..=eb].iter().sum::<f64>() / count;
                let mut num = 0.0f64;
                let mut den = 0.0f64;
                for (idx, &t) in beat_times[sb..=eb].iter().enumerate() {
                    let dk = idx as f64 - mean_k;
                    num += dk * (t - mean_t);
                    den += dk * dk;
                }
                if den > 1e-12 {
                    (num / den).max(0.1)
                } else {
                    span_ibi
                }
            } else {
                span_ibi
            };

            let bpm_aligned = [0.5 * bpm_ibi_raw, bpm_ibi_raw, 2.0 * bpm_ibi_raw]
                .into_iter()
                .min_by(|a, b| (a - slope_ibi).abs().total_cmp(&(b - slope_ibi).abs()))
                .unwrap_or(bpm_ibi_raw);
            let ref_p = if m < 4 && (span_ibi - bpm_aligned).abs() / bpm_aligned.max(0.1) < 0.05 {
                0.5 * (span_ibi + bpm_aligned)
            } else {
                slope_ibi
            };

            let span_err = (span_dur - m as f64 * ref_p).abs();
            (ref_p, span_err)
        }
        _ => (bpm_ibi_raw, 0.0),
    };

    if ref_ibi <= 1e-4 || !ref_ibi.is_finite() {
        return 0.0;
    }

    let n_beats = (loop_duration / ref_ibi).round().max(1.0);
    let dur_err_sec = (loop_duration - n_beats * ref_ibi).abs();
    ((dur_err_sec.max(boundary_phase_err_sec)) * 1000.0) as f32
}

fn compute_seam_energy_jump_db(
    channels: &[Vec<f32>],
    sr: f64,
    tail_center: usize,
    head_center: usize,
) -> f32 {
    if channels.is_empty() || channels[0].is_empty() {
        return 0.0;
    }
    let total = channels[0].len();
    let win = ((0.050 * sr).round() as usize).max(16);
    let back = (win / 2).min(tail_center).min(head_center);
    let fwd = (win - win / 2)
        .min(total.saturating_sub(tail_center))
        .min(total.saturating_sub(head_center));
    if back + fwd == 0 {
        return 0.0;
    }
    let pre_lo = tail_center - back;
    let pre_hi = tail_center + fwd;
    let post_lo = head_center - back;
    let post_hi = head_center + fwd;

    let rms_db = |lo: usize, hi: usize| -> f64 {
        let mut sq = 0.0f64;
        let mut cnt = 0usize;
        for ch in channels {
            let slice = &ch[lo..hi];
            if slice.is_empty() {
                continue;
            }
            let mean = slice
                .iter()
                .map(|&s| crate::model::finite_or_zero(s) as f64)
                .sum::<f64>()
                / slice.len() as f64;
            for &s in slice {
                let d = crate::model::finite_or_zero(s) as f64 - mean;
                sq += d * d;
                cnt += 1;
            }
        }
        let rms = (sq / cnt.max(1) as f64).sqrt();
        if rms > 1e-6 {
            20.0 * rms.log10()
        } else {
            -120.0
        }
    };

    (rms_db(pre_lo, pre_hi) - rms_db(post_lo, post_hi)).abs() as f32
}

fn round3(v: f64) -> f64 {
    if v.is_finite() {
        (v.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

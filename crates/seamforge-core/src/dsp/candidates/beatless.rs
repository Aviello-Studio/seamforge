use super::nms::stratified_pool_with_nms;
use super::similarity::{
    SuperFrame, apply_vocal_hook_rebate, contrast_similarity, energy_similarity,
    log_band_similarity, mfcc_similarity, recurrence_path_score_weighted, sub_bass_similarity,
    superframe_similarity,
};
use super::{CandidateSearchCfg, RawCandidate};
use crate::dsp::features::{ExtractedFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, chroma_cosine};
use crate::dsp::types::{AnalysisRegime, VOCAL_TRACK_MASK_THRESH};
use crate::par::prelude::*;

pub(super) fn downsample_superframes(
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

pub(super) fn build_superframe_ssm(sframes: &[SuperFrame]) -> Vec<Vec<f32>> {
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
pub(super) fn compute_checkerboard_novelty(ssm: &[Vec<f32>], nov_half: isize) -> Vec<f64> {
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

pub(super) fn collect_beatless_candidates(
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

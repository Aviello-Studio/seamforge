use std::sync::atomic::AtomicBool;

use super::agreement::mutual_agreement_gate;
use super::onset::compute_unbiased_acf;
use super::types::{NormalizedOdfs, TempoEstimate, max_in_range, mean_square};
use crate::dsp::features::{ExtractedFeatures, PreconditionedAudio};
use crate::dsp::math::check_cancelled;
use crate::dsp::types::AnalysisMode;
use crate::error::AppError;
use crate::par::prelude::*;

pub(super) struct MultiTrackerSelection {
    pub(super) beat_frames: Vec<usize>,
    pub(super) beat_times: Vec<f64>,
    pub(super) conf_agree: f64,
    pub(super) active_tracker_count: usize,
}

pub(super) struct RhythmTrackCtx<'a> {
    pub(super) pre: &'a PreconditionedAudio,
    pub(super) feat: &'a ExtractedFeatures,
    pub(super) odfs: &'a NormalizedOdfs,
    pub(super) frame_rms: &'a [f32],
    pub(super) tempo: &'a TempoEstimate,
    pub(super) fps: f64,
    pub(super) mode: AnalysisMode,
}

pub(super) fn run_multi_odf_trackers(
    ctx: &RhythmTrackCtx<'_>,
    has_real_sub_track: bool,
    beat_rad: usize,
    cancel: &AtomicBool,
) -> Result<MultiTrackerSelection, AppError> {
    let n = ctx.feat.frames.len();
    let duration = ctx.pre.duration_sec;
    let mean_vcm = ctx
        .feat
        .frames
        .iter()
        .map(|f| f.vocal_cut_mask as f64)
        .sum::<f64>()
        / n.max(1) as f64;
    let low_acf_peak = if ctx.odfs.low_ms > 0.012 && n > 16 {
        let target = (ctx.tempo.period_frames.round() as usize).max(2);
        let max_l = (target + beat_rad).min(n.saturating_sub(8));
        let lo = target.saturating_sub(beat_rad).max(1);
        let hi = (target + beat_rad).min(max_l);
        if max_l >= 2 && lo <= hi && max_l >= lo {
            if ctx.tempo.low_acf.len() > hi {
                max_in_range(&ctx.tempo.low_acf, lo, hi + 1)
            } else {
                let a_low = compute_unbiased_acf(&ctx.odfs.low, max_l);
                max_in_range(&a_low, lo, hi + 1)
            }
        } else {
            0.0
        }
    } else {
        0.0
    };
    let low_periodic = ctx.odfs.low_ms > 0.012 && low_acf_peak >= 0.40;
    let use_vocal_attenuated =
        mean_vcm > 0.12 && (ctx.odfs.low_ms > 0.012 || ctx.odfs.drum_ms > 0.012);

    let (odf_mel_voc, odf_complex_voc, odf_infogain_voc) = if use_vocal_attenuated {
        let attenuate = |src: &[f64]| -> Vec<f64> {
            src.iter()
                .enumerate()
                .map(|(i, &v)| {
                    let s = ctx.feat.frames[i].svad as f64;
                    (v * (1.0 - 0.75 * s) + 0.35 * s * ctx.odfs.drum[i]).clamp(0.0, 1.5)
                })
                .collect()
        };
        (
            attenuate(&ctx.odfs.mel),
            attenuate(&ctx.odfs.complex),
            attenuate(&ctx.odfs.infogain),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let odf_refs: [&[f64]; 4] = if use_vocal_attenuated {
        [
            &odf_mel_voc,
            &odf_complex_voc,
            &ctx.odfs.low,
            &odf_infogain_voc,
        ]
    } else {
        [
            &ctx.odfs.mel,
            &ctx.odfs.complex,
            &ctx.odfs.low,
            &ctx.odfs.infogain,
        ]
    };
    let fwd_hops = if ctx.mode == AnalysisMode::Vocal {
        2usize
    } else {
        4usize
    };

    let tracker_outputs: Vec<Option<(Vec<usize>, Vec<f64>)>> = odf_refs
        .par_iter()
        .map(|odf| {
            if mean_square(odf) <= 0.012 {
                return None;
            }
            let penalty_w = 4.0 + 10.0 * ctx.tempo.regularity.clamp(0.0, 1.0);
            let frames_tracked =
                track_beats_dp_adaptive(odf, ctx.frame_rms, ctx.tempo.period_frames, penalty_w);
            if frames_tracked.is_empty() {
                return None;
            }
            let times = refine_beat_times(ctx.pre, ctx.feat, &frames_tracked, fwd_hops);
            Some((frames_tracked, times))
        })
        .collect();

    check_cancelled(cancel)?;

    let mut active_trackers: Vec<(&[usize], &[f64])> = Vec::with_capacity(4);
    let mut low_tracker_idx: Option<usize> = None;
    for (slot, opt) in tracker_outputs.iter().enumerate() {
        if let Some((f, t)) = opt {
            if slot == 2
                && low_periodic
                && (mean_vcm > 0.12 || (has_real_sub_track && low_acf_peak >= 0.48))
            {
                low_tracker_idx = Some(active_trackers.len());
            }
            active_trackers.push((f.as_slice(), t.as_slice()));
        }
    }

    let (conf_agree, winner_idx) = mutual_agreement_gate(
        &active_trackers,
        duration,
        ctx.tempo.conf_peak,
        low_tracker_idx,
    );
    let active_tracker_count = active_trackers.len();

    let (beat_frames, beat_times) = if let Some(&(bf, bt)) = active_trackers.get(winner_idx) {
        (bf.to_vec(), bt.to_vec())
    } else {
        let penalty_w = 4.0 + 10.0 * ctx.tempo.regularity.clamp(0.0, 1.0);
        let bf = track_beats_dp_adaptive(
            &ctx.odfs.onset_flux,
            ctx.frame_rms,
            ctx.tempo.period_frames,
            penalty_w,
        );
        let bt = refine_beat_times(ctx.pre, ctx.feat, &bf, fwd_hops);
        (bf, bt)
    };

    Ok(MultiTrackerSelection {
        beat_frames,
        beat_times,
        conf_agree,
        active_tracker_count,
    })
}

pub(super) fn refine_beat_times(
    pre: &PreconditionedAudio,
    feat: &ExtractedFeatures,
    frames: &[usize],
    fwd_hops: usize,
) -> Vec<f64> {
    frames
        .iter()
        .map(|&f| {
            refine_onset_time_sec(
                &pre.mono,
                pre.sample_rate as f64,
                f,
                feat.hop_size,
                feat.frame_size_main,
                pre.duration_sec,
                fwd_hops,
            )
        })
        .collect()
}

pub(super) fn track_beats_dp_adaptive(
    onset_flux: &[f64],
    frame_rms: &[f32],
    period_frames: f64,
    penalty_weight: f64,
) -> Vec<usize> {
    let n = onset_flux.len();
    if n < 4 || !period_frames.is_finite() || period_frames < 2.0 {
        return Vec::new();
    }

    let mut local_onset = vec![0.0f64; n];
    for (i, dst) in local_onset.iter_mut().enumerate() {
        let prev = if i > 0 {
            onset_flux[i - 1]
        } else {
            onset_flux[i]
        };
        let next = if i + 1 < n {
            onset_flux[i + 1]
        } else {
            onset_flux[i]
        };
        *dst = 0.25 * prev + 0.5 * onset_flux[i] + 0.25 * next;
    }

    let flux_energy: f64 = local_onset.iter().sum();
    if flux_energy <= 1e-6 {
        return Vec::new();
    }

    let min_step = (0.5 * period_frames).round().max(1.0) as usize;
    let max_step = (2.0 * period_frames).round().max(min_step as f64 + 1.0) as usize;
    let penalties: Vec<f64> = (0..=max_step)
        .map(|d| {
            if d >= min_step {
                penalty_weight * (d as f64 / period_frames).ln().powi(2)
            } else {
                0.0
            }
        })
        .collect();

    let mut dp = vec![0.0f64; n];
    let mut back = vec![usize::MAX; n];

    for t in 0..n {
        let mut best_val = local_onset[t];
        let mut best_prev = usize::MAX;
        if t >= min_step {
            let start_prev = t.saturating_sub(max_step);
            let end_prev = t - min_step;
            for (prev, &dp_prev) in dp.iter().enumerate().take(end_prev + 1).skip(start_prev) {
                let candidate = dp_prev - penalties[t - prev] + local_onset[t];
                if candidate > best_val {
                    best_val = candidate;
                    best_prev = prev;
                }
            }
        }
        dp[t] = best_val;
        back[t] = best_prev;
    }

    let tail_start = n.saturating_sub((1.5 * period_frames).round() as usize);
    let mut cur = tail_start;
    let mut best_end = dp[cur];
    for (t, &score) in dp.iter().enumerate().skip(tail_start) {
        if score > best_end {
            best_end = score;
            cur = t;
        }
    }

    let mut beats = Vec::new();
    while cur != usize::MAX {
        beats.push(cur);
        cur = back[cur];
    }
    beats.reverse();

    if let Some(&first) = beats.first() {
        let f_f64 = first as f64;
        if f_f64 >= 0.70 * period_frames
            && f_f64 <= 1.35 * period_frames
            && frame_rms.first().copied().unwrap_or(-120.0) > -55.0
        {
            let est = (f_f64 - period_frames).round().max(0.0) as usize;
            let search_hi = (est + 3).min(first.saturating_sub(min_step));
            let mut best_init = est;
            let mut best_init_o = local_onset[est];
            for (idx, &val) in local_onset
                .iter()
                .enumerate()
                .take(search_hi + 1)
                .skip(est.saturating_sub(2))
            {
                if val > best_init_o {
                    best_init_o = val;
                    best_init = idx;
                }
            }
            beats.insert(0, best_init);
        }
    }

    beats
}

pub(super) fn refine_onset_time_sec(
    mono: &[f32],
    sr: f64,
    frame_idx: usize,
    hop_size: usize,
    frame_size: usize,
    duration: f64,
    fwd_hops: usize,
) -> f64 {
    let total = mono.len();
    if total == 0 || sr <= 0.0 {
        return 0.0;
    }
    let approx = (frame_idx * hop_size + frame_size / 2).min(total.saturating_sub(1));
    let near_start = frame_idx <= 2 || approx <= frame_size + hop_size;
    let search_back = (hop_size * 2).min(approx);
    let search_fwd = (hop_size * fwd_hops).min(total.saturating_sub(1).saturating_sub(approx));
    let lo = if near_start { 0 } else { approx - search_back };
    let hi = approx + search_fwd;
    let step = ((0.002 * sr).round() as usize).max(1);
    let win = ((0.006 * sr).round() as usize).max(4);

    let rms_of = |start: usize| -> f64 {
        let end = (start + win).min(total);
        if end <= start {
            return 0.0;
        }
        let mut sq = 0.0f64;
        for &s in &mono[start..end] {
            sq += (s as f64) * (s as f64);
        }
        (sq / (end - start) as f64).sqrt()
    };

    let mut best_pos = approx;
    let mut best_rise = 0.0f64;
    let mut pos = lo.max(win);
    while pos + win <= hi {
        let before = rms_of(pos - win);
        let after = rms_of(pos);
        let rise = (after - before).max(0.0);
        if rise > best_rise {
            best_rise = rise;
            best_pos = pos;
        }
        pos += step;
    }

    if near_start {
        let mut max_rms = 0.0f64;
        let mut p = 0usize;
        while p + win <= hi {
            max_rms = max_rms.max(rms_of(p));
            p += step;
        }
        let rms_0 = rms_of(0);
        if max_rms > 1e-6 && rms_0 >= 0.35 * max_rms && best_rise < 0.30 * max_rms {
            return 0.0;
        }
    }

    (best_pos as f64 / sr).clamp(0.0, duration)
}

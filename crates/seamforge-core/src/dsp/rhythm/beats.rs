use std::sync::atomic::AtomicBool;

use super::onset::compute_unbiased_acf;
use super::types::{
    BeatFeature, MI_BINS, NormalizedOdfs, TempoEstimate, max_in_range, mean_square,
};
use crate::dsp::features::{
    ExtractedFeatures, FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, PreconditionedAudio,
};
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
        if max_l >= 2 {
            let a_low = compute_unbiased_acf(&ctx.odfs.low, max_l);
            let lo = target.saturating_sub(beat_rad).max(1);
            let hi = (target + beat_rad).min(max_l);
            max_in_range(&a_low, lo, hi + 1)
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
    if n < 4 || period_frames < 2.0 {
        return Vec::new();
    }

    let mut local_onset = vec![0.0f64; n];
    for i in 0..n {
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
        local_onset[i] = 0.25 * prev + 0.5 * onset_flux[i] + 0.25 * next;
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
            for prev in start_prev..=end_prev {
                let candidate = dp[prev] - penalties[t - prev] + local_onset[t];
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
            for idx in est.saturating_sub(2)..=search_hi {
                if local_onset[idx] > best_init_o {
                    best_init_o = local_onset[idx];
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

pub(super) fn directional_phase_entropy(
    beats_a: &[f64],
    beats_b: &[f64],
    trim_lo: f64,
    trim_hi: f64,
) -> f64 {
    let mut hist = [0.0f64; MI_BINS];
    let mut count = 0.0f64;
    if beats_b.len() < 2 {
        return (MI_BINS as f64).log2();
    }

    for &ta in beats_a {
        if ta < trim_lo || ta > trim_hi {
            continue;
        }
        let idx = beats_b.partition_point(|&tb| tb < ta);
        let (nearest_b, ibi) = if idx == 0 {
            (beats_b[0], (beats_b[1] - beats_b[0]).max(0.05))
        } else if idx >= beats_b.len() {
            let last = beats_b.len() - 1;
            (beats_b[last], (beats_b[last] - beats_b[last - 1]).max(0.05))
        } else {
            let d_prev = (ta - beats_b[idx - 1]).abs();
            let d_next = (beats_b[idx] - ta).abs();
            let local_ibi = (beats_b[idx] - beats_b[idx - 1]).max(0.05);
            if d_prev <= d_next {
                (beats_b[idx - 1], local_ibi)
            } else {
                (beats_b[idx], local_ibi)
            }
        };

        let mut e = (ta - nearest_b) / ibi;
        while e > 0.5 {
            e -= 1.0;
        }
        while e < -0.5 {
            e += 1.0;
        }
        let bin =
            (((e + 0.5) * MI_BINS as f64).floor() as isize).rem_euclid(MI_BINS as isize) as usize;
        let prev_bin = (bin + MI_BINS - 1) % MI_BINS;
        let next_bin = (bin + 1) % MI_BINS;
        hist[prev_bin] += 0.15;
        hist[bin] += 0.70;
        hist[next_bin] += 0.15;
        count += 1.0;
    }

    if count < 2.0 {
        return (MI_BINS as f64).log2();
    }

    let mut entropy = 0.0f64;
    for &c in &hist {
        if c > 0.0 {
            let p = c / count;
            entropy -= p * p.log2();
        }
    }
    entropy
}

pub(super) fn mutual_agreement_gate(
    trackers: &[(&[usize], &[f64])],
    duration_sec: f64,
    conf_peak: f64,
    low_tracker_idx: Option<usize>,
) -> (f64, usize) {
    let k = trackers.len();
    if k == 0 {
        return (0.0, 0);
    }
    if k == 1 {
        return ((0.5 * conf_peak).clamp(0.0, 1.0), 0);
    }

    let trim_sec = (0.10 * duration_sec).min(1.5);
    let trim_lo = trim_sec;
    let trim_hi = (duration_sec - trim_sec).max(trim_lo + 0.2);
    let max_h = (MI_BINS as f64).log2();

    let num_pairs = k * (k - 1) / 2;
    let mut pair_scores = Vec::with_capacity(num_pairs);
    let mut pair_weights = Vec::with_capacity(num_pairs);
    let mut per_tracker_sum = vec![0.0f64; k];
    let mut per_tracker_w = vec![0.0f64; k];

    for i in 0..k {
        for j in (i + 1)..k {
            let h_ab = directional_phase_entropy(trackers[i].1, trackers[j].1, trim_lo, trim_hi);
            let h_ba = directional_phase_entropy(trackers[j].1, trackers[i].1, trim_lo, trim_hi);
            let len_min = trackers[i].1.len().min(trackers[j].1.len()) as f64;
            let len_max = trackers[i].1.len().max(trackers[j].1.len()).max(1) as f64;
            let cnt_ratio = len_min / len_max;
            let has_low = low_tracker_idx == Some(i) || low_tracker_idx == Some(j);
            let h_eff = if (0.40..=0.60).contains(&cnt_ratio) {
                0.65 * h_ab.min(h_ba) + 0.35 * h_ab.max(h_ba)
            } else if cnt_ratio < 0.85 && has_low {
                0.60 * h_ab.min(h_ba) + 0.40 * h_ab.max(h_ba)
            } else {
                h_ab.max(h_ba)
            };
            let i_sym = ((max_h - h_eff) / max_h).clamp(0.0, 1.0);
            let pw = if has_low { 2.5 } else { 1.0 };
            pair_scores.push(i_sym);
            pair_weights.push(pw);
            per_tracker_sum[i] += i_sym * pw;
            per_tracker_sum[j] += i_sym * pw;
            per_tracker_w[i] += pw;
            per_tracker_w[j] += pw;
        }
    }

    let conf_agree = if pair_scores.is_empty() {
        0.5 * conf_peak
    } else if pair_scores.len() >= 3 {
        let w_tot: f64 = pair_weights.iter().sum();
        let all_mean = pair_scores
            .iter()
            .zip(pair_weights.iter())
            .map(|(&s, &w)| s * w)
            .sum::<f64>()
            / w_tot.max(1e-9);
        let mut sorted = pair_scores.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let top_n = sorted.len().div_ceil(2);
        let top_mean = sorted[..top_n].iter().sum::<f64>() / top_n as f64;
        0.70 * top_mean + 0.30 * all_mean
    } else {
        pair_scores.iter().sum::<f64>() / pair_scores.len() as f64
    };

    let mut winner = 0usize;
    let mut best_mean = f64::NEG_INFINITY;
    for i in 0..k {
        let m = if per_tracker_w[i] > 1e-9 {
            per_tracker_sum[i] / per_tracker_w[i]
        } else {
            0.0
        };
        if m > best_mean {
            best_mean = m;
            winner = i;
        }
    }
    if let Some(low_i) = low_tracker_idx
        && low_i < k
        && per_tracker_w[low_i] > 1e-9
    {
        let m_low = per_tracker_sum[low_i] / per_tracker_w[low_i];
        if m_low >= 0.70 * best_mean || m_low >= 0.55 {
            winner = low_i;
        }
    }

    (conf_agree.clamp(0.0, 1.0), winner)
}

pub(super) fn compute_ibi_cv(beat_times: &[f64]) -> f64 {
    if beat_times.len() < 4 {
        return 0.0;
    }
    let ibis: Vec<f64> = beat_times
        .windows(2)
        .map(|w| (w[1] - w[0]).max(1e-4))
        .collect();
    let mean = ibis.iter().sum::<f64>() / ibis.len() as f64;
    if mean <= 1e-6 {
        return 0.0;
    }
    let var = ibis.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / ibis.len() as f64;
    var.sqrt() / mean
}

pub(super) fn build_beat_features(
    frames: &[FrameFeatures],
    onset_flux: &[f64],
    beat_frames: &[usize],
    frames_per_sec: f64,
) -> Vec<BeatFeature> {
    let mut out = Vec::with_capacity(beat_frames.len());
    let total = frames.len();
    if total == 0 {
        return out;
    }
    let boundary_rad = ((0.055 * frames_per_sec).round() as usize).max(2);
    let tail_len = ((0.120 * frames_per_sec).round() as usize).max(3);

    for i in 0..beat_frames.len() {
        let start = beat_frames[i].min(total.saturating_sub(1));
        let end = if i + 1 < beat_frames.len() {
            beat_frames[i + 1].min(total)
        } else {
            total
        }
        .max(start + 1)
        .min(total);

        let count = (end - start) as f64;
        let mut chroma = [0.0f64; 12];
        let mut log_bands = [0.0f64; NUM_BANDS];
        let mut mfcc_sum = [0.0f64; NUM_MFCC];
        let mut dmfcc_sum = [0.0f64; NUM_MFCC];
        let mut contrast_sum = [0.0f64; NUM_CONTRAST];
        let mut rms_sum = 0.0f64;
        let mut sub_db_sum = 0.0f64;
        let mut centroid_sum = 0.0f64;
        let mut flatness_sum = 0.0f64;
        let mut vocal_sum = 0.0f64;

        for f in &frames[start..end] {
            for c in 0..12 {
                chroma[c] += f.cens_chroma[c] as f64;
            }
            for b in 0..NUM_BANDS {
                log_bands[b] += f.log_bands[b] as f64;
            }
            for m in 0..NUM_MFCC {
                mfcc_sum[m] += f.mfcc[m] as f64;
                dmfcc_sum[m] += f.delta_mfcc[m] as f64;
            }
            for k in 0..NUM_CONTRAST {
                contrast_sum[k] += f.contrast[k] as f64;
            }
            rms_sum += f.rms_db as f64;
            sub_db_sum += f.sub_bass_db as f64;
            centroid_sum += f.centroid as f64;
            flatness_sum += f.flatness as f64;
            vocal_sum += f.vocal_cut_mask as f64;
        }

        let norm: f64 = chroma.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut chroma_f32 = [0.0f32; 12];
        if norm > 1e-12 {
            for c in 0..12 {
                chroma_f32[c] = (chroma[c] / norm) as f32;
            }
        }

        let mut bands_f32 = [0.0f32; NUM_BANDS];
        for b in 0..NUM_BANDS {
            bands_f32[b] = (log_bands[b] / count) as f32;
        }
        let mut mfcc_f32 = [0.0f32; NUM_MFCC];
        let mut dmfcc_f32 = [0.0f32; NUM_MFCC];
        for m in 0..NUM_MFCC {
            mfcc_f32[m] = (mfcc_sum[m] / count) as f32;
            dmfcc_f32[m] = (dmfcc_sum[m] / count) as f32;
        }
        let mut contrast_f32 = [0.0f32; NUM_CONTRAST];
        for k in 0..NUM_CONTRAST {
            contrast_f32[k] = (contrast_sum[k] / count) as f32;
        }

        let onset_lo = start.saturating_sub(1);
        let onset_hi = (start + 2).min(onset_flux.len());
        let onset = max_in_range(onset_flux, onset_lo, onset_hi) as f32;

        let vb_lo = start.saturating_sub(boundary_rad);
        let vb_hi = (start + boundary_rad + 1).min(total);
        let (vocal_at_boundary, consonant_at_boundary) = if vb_hi > vb_lo {
            let denom = (vb_hi - vb_lo) as f64;
            let v_mean = frames[vb_lo..vb_hi]
                .iter()
                .map(|f| f.vocal_cut_mask as f64)
                .sum::<f64>()
                / denom;
            let c_peak = frames[vb_lo..vb_hi]
                .iter()
                .map(|f| f.consonant_mask)
                .fold(0.0f32, f32::max);
            (v_mean as f32, c_peak)
        } else {
            (0.0, 0.0)
        };

        let vt_lo = start.saturating_sub(tail_len);
        let vocal_prev_tail = if start > vt_lo {
            (frames[vt_lo..start]
                .iter()
                .map(|f| f.vocal_cut_mask as f64)
                .sum::<f64>()
                / (start - vt_lo) as f64) as f32
        } else {
            0.0
        };

        out.push(BeatFeature {
            beat_frame: start,
            chroma: chroma_f32,
            log_bands: bands_f32,
            mfcc: mfcc_f32,
            delta_mfcc: dmfcc_f32,
            contrast: contrast_f32,
            rms_db: (rms_sum / count) as f32,
            sub_bass_db: (sub_db_sum / count) as f32,
            centroid: (centroid_sum / count) as f32,
            flatness: (flatness_sum / count) as f32,
            onset,
            vocal_level: (vocal_sum / count) as f32,
            vocal_at_boundary,
            vocal_prev_tail,
            consonant_at_boundary,
        });
    }
    out
}

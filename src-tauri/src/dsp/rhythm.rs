use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::dsp::features::{
    ExtractedFeatures, FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, PreconditionedAudio,
    chroma_cosine,
};
use crate::dsp::{AnalysisMode, AnalysisRegime};
use crate::error::AppError;

const CANDIDATE_METERS: [usize; 10] = [2, 3, 4, 5, 6, 7, 8, 9, 11, 12];
const MI_BINS: usize = 40;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct BeatFeature {
    pub beat_frame: usize,
    pub chroma: [f32; 12],
    pub log_bands: [f32; NUM_BANDS],
    pub mfcc: [f32; NUM_MFCC],
    pub delta_mfcc: [f32; NUM_MFCC],
    pub contrast: [f32; NUM_CONTRAST],
    pub rms_db: f32,
    pub sub_bass_db: f32,
    pub centroid: f32,
    pub low_ratio: f32,
    pub flatness: f32,
    pub onset: f32,
    pub hnr_pitch: f32,
    pub vocal_level: f32,
    pub svad_level: f32,
    pub vocal_at_boundary: f32,
    pub vocal_prev_tail: f32,
    pub consonant_at_boundary: f32,
}

#[allow(dead_code)]
pub(crate) struct RhythmAnalysis {
    pub bpm: f64,
    pub bpm_confidence: f32,
    pub beats_per_bar: u32,
    pub downbeat_offset: usize,
    pub meter_confidence: f32,
    pub regime: AnalysisRegime,
    pub beat_frames: Vec<usize>,
    pub beat_times: Vec<f64>,
    pub onset_flux: Vec<f64>,
    pub beat_features: Vec<BeatFeature>,
}

pub(crate) fn analyze_rhythm(
    pre: &PreconditionedAudio,
    feat: &ExtractedFeatures,
    mode: AnalysisMode,
    cancel: &AtomicBool,
) -> Result<RhythmAnalysis, AppError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }

    let n = feat.frames.len();
    let fps = feat.frames_per_sec.max(1.0);
    let duration = pre.duration_sec;

    if n < 16 || duration < 0.6 {
        let beat_times = build_uniform_markers(duration);
        return Ok(RhythmAnalysis {
            bpm: 120.0,
            bpm_confidence: 0.0,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.0,
            regime: AnalysisRegime::BeatlessContinuous,
            beat_frames: Vec::new(),
            beat_times,
            onset_flux: vec![0.0; n],
            beat_features: Vec::new(),
        });
    }

    let peak_rms_db = feat
        .frames
        .iter()
        .map(|f| f.rms_db)
        .fold(-120.0f32, f32::max);

    let half_win = ((0.10 * fps).round() as usize).clamp(4, 32);
    let atk_win = ((0.025 * fps).round() as usize).clamp(1, 10);
    let beat_rad = ((0.032 * fps).round() as usize).clamp(1, 10);

    let mut odf_drum_raw = vec![0.0f64; n];
    let mut odf_hat_raw = vec![0.0f64; n];
    let mut prev_sub = 0.0f64;
    let mut prev_mid = 0.0f64;
    let mut prev_hi = 0.0f64;
    for (i, f) in feat.frames.iter().enumerate() {
        let e_sub = (1.0 + 2000.0 * 10.0f64.powf(f.bands4[0] as f64 / 20.0)).ln();
        let e_mid = (1.0 + 2000.0 * 10.0f64.powf(f.bands4[1] as f64 / 20.0)).ln();
        let e_hi = (1.0 + 2000.0 * 10.0f64.powf(f.bands4[3] as f64 / 20.0)).ln();
        if i > 0 {
            let sub_rel = (f.bands4[0] - (f.rms_db - 24.0)) as f64;
            let hi_rel = (f.bands4[3] - (f.rms_db - 30.0)) as f64;
            let perc_support = if f.bands4[0] > -52.0 || f.bands4[3] > -52.0 {
                smoothstep(sub_rel / 8.0).max(smoothstep(hi_rel / 8.0))
            } else {
                0.0
            };
            let voc_supp = 1.0 - 0.72 * smoothstep((f.svad as f64 - 0.30) / 0.25);
            let sub_gate = smoothstep((f.bands4[0] - (f.rms_db - 26.0)) as f64 / 6.0);
            let snare_noise_gate = smoothstep((f.flatness as f64 - 0.012) / 0.04)
                .max(smoothstep((f.bands4[3] - (f.rms_db - 38.0)) as f64 / 6.0));
            let mid_gate = perc_support * voc_supp * snare_noise_gate;
            odf_drum_raw[i] = 0.55 * sub_gate * (e_sub - prev_sub).max(0.0)
                + 0.45 * mid_gate * (e_mid - prev_mid).max(0.0);
            odf_hat_raw[i] = (e_hi - prev_hi).max(0.0);
        }
        prev_sub = e_sub;
        prev_mid = e_mid;
        prev_hi = e_hi;
    }

    let mel_int = integrate_window(&feat.odf_mel_raw, atk_win);
    let low_int = integrate_window(&feat.odf_low_raw, atk_win);
    let drum_int = integrate_window(&odf_drum_raw, atk_win);
    let hat_int = integrate_window(&odf_hat_raw, atk_win);
    let complex_int = integrate_window(&feat.odf_complex_raw, atk_win);
    let ig_int = integrate_window(&feat.odf_infogain_raw, atk_win);

    let raw_slices: [(&[f64], f64, f64); 6] = [
        (&mel_int, 0.065, 0.85),
        (&complex_int, 0.14, 1.00),
        (&low_int, 0.025, 0.85),
        (&ig_int, 0.020, 0.85),
        (&drum_int, 0.030, 0.85),
        (&hat_int, 0.030, 0.85),
    ];
    let norm_odfs: Vec<Vec<f64>> = raw_slices
        .par_iter()
        .map(|&(raw, floor, mean_coeff)| {
            adaptive_onset_envelope_with_floor(raw, half_win, floor, mean_coeff)
        })
        .collect();

    let odf_mel = &norm_odfs[0];
    let odf_complex = &norm_odfs[1];
    let odf_low = &norm_odfs[2];
    let odf_infogain = &norm_odfs[3];
    let odf_drum = &norm_odfs[4];
    let odf_hat = &norm_odfs[5];

    let low_ms = odf_low.iter().map(|&v| v * v).sum::<f64>() / n.max(1) as f64;
    let drum_ms = odf_drum.iter().map(|&v| v * v).sum::<f64>() / n.max(1) as f64;
    let perc_factor = smoothstep((low_ms.max(drum_ms) - 0.008) / 0.015);
    let mut onset_flux = vec![0.0f64; n];
    for i in 0..n {
        let v_gate = perc_factor * smoothstep((feat.frames[i].svad as f64 - 0.30) / 0.25);
        let non_low_scale = 1.0 - 0.72 * v_gate;
        let bass_blend = 0.65 * odf_low[i] + 0.35 * odf_drum[i];
        onset_flux[i] = (non_low_scale
            * (0.35 * odf_mel[i] + 0.20 * odf_complex[i] + 0.20 * odf_infogain[i])
            + 0.25 * odf_low[i]
            + 0.54 * v_gate * bass_blend)
            .clamp(0.0, 1.5);
    }

    if peak_rms_db < -65.0 {
        let beat_times = build_uniform_markers(duration);
        let beat_frames: Vec<usize> = beat_times
            .iter()
            .map(|&t| ((t * fps).round() as usize).min(n - 1))
            .collect();
        let beat_features = build_beat_features(&feat.frames, &onset_flux, &beat_frames, fps);
        return Ok(RhythmAnalysis {
            bpm: 120.0,
            bpm_confidence: 0.0,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.0,
            regime: AnalysisRegime::BeatlessContinuous,
            beat_frames,
            beat_times,
            onset_flux,
            beat_features,
        });
    }

    let has_real_sub_track = feat
        .frames
        .iter()
        .filter(|f| f.sub_bass_db > f.rms_db - 26.0)
        .count()
        * 10
        >= n;

    let (bpm, period_frames, tempo_regularity, conf_peak) = estimate_tempo_octave_aware(
        &onset_flux,
        odf_mel,
        odf_low,
        odf_drum,
        odf_hat,
        has_real_sub_track,
        fps,
        beat_rad,
    );

    let mean_vcm = feat
        .frames
        .iter()
        .map(|f| f.vocal_cut_mask as f64)
        .sum::<f64>()
        / n.max(1) as f64;
    let low_acf_peak = if low_ms > 0.012 && n > 16 {
        let target = (period_frames.round() as usize).max(2);
        let max_l = (target + beat_rad).min(n.saturating_sub(8));
        if max_l >= 2 {
            let a_low = compute_unbiased_acf(odf_low, max_l);
            let lo = target.saturating_sub(beat_rad).max(1);
            let hi = (target + beat_rad).min(max_l);
            a_low[lo..=hi].iter().copied().fold(0.0f64, f64::max)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let low_periodic = low_ms > 0.012 && low_acf_peak >= 0.40;
    let use_vocal_attenuated = mean_vcm > 0.12 && (low_ms > 0.012 || drum_ms > 0.012);

    let (odf_mel_voc, odf_complex_voc, odf_infogain_voc) = if use_vocal_attenuated {
        let attenuate = |src: &[f64]| -> Vec<f64> {
            src.iter()
                .enumerate()
                .map(|(i, &v)| {
                    let s = feat.frames[i].svad as f64;
                    (v * (1.0 - 0.75 * s) + 0.35 * s * odf_drum[i]).clamp(0.0, 1.5)
                })
                .collect()
        };
        (
            attenuate(odf_mel),
            attenuate(odf_complex),
            attenuate(odf_infogain),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let frame_rms: Vec<f32> = feat.frames.iter().map(|f| f.rms_db).collect();
    let odf_refs: [&[f64]; 4] = if use_vocal_attenuated {
        [&odf_mel_voc, &odf_complex_voc, odf_low, &odf_infogain_voc]
    } else {
        [odf_mel, odf_complex, odf_low, odf_infogain]
    };
    let fwd_hops = if mode == AnalysisMode::Vocal { 2usize } else { 4usize };
    let tracker_outputs: Vec<Option<(Vec<usize>, Vec<f64>)>> = odf_refs
        .par_iter()
        .map(|odf| {
            let ms_energy = odf.iter().map(|&v| v * v).sum::<f64>() / odf.len().max(1) as f64;
            if ms_energy <= 0.012 {
                return None;
            }
            let penalty_w = 4.0 + 10.0 * tempo_regularity.clamp(0.0, 1.0);
            let frames_tracked =
                track_beats_dp_adaptive(odf, &frame_rms, period_frames, penalty_w);
            if frames_tracked.is_empty() {
                return None;
            }
            let times: Vec<f64> = frames_tracked
                .iter()
                .map(|&f| {
                    refine_onset_time_sec(
                        &pre.mono,
                        pre.sample_rate as f64,
                        f,
                        feat.hop_size,
                        feat.frame_size_main,
                        duration,
                        fwd_hops,
                    )
                })
                .collect();
            Some((frames_tracked, times))
        })
        .collect();

    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }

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

    let any_amp_odf_active = [0usize, 2, 3].iter().any(|&idx| {
        let o = &norm_odfs[idx];
        o.iter().map(|&v| v * v).sum::<f64>() / o.len().max(1) as f64 > 0.012
    });
    let (conf_agree, winner_idx) =
        mutual_agreement_gate(&active_trackers, duration, conf_peak, low_tracker_idx);

    let (mut beat_frames, mut beat_times) = if let Some(&(bf, bt)) = active_trackers.get(winner_idx)
    {
        (bf.to_vec(), bt.to_vec())
    } else {
        let penalty_w = 4.0 + 10.0 * tempo_regularity.clamp(0.0, 1.0);
        let bf = track_beats_dp_adaptive(&onset_flux, &frame_rms, period_frames, penalty_w);
        let bt = bf
            .iter()
            .map(|&f| {
                refine_onset_time_sec(
                    &pre.mono,
                    pre.sample_rate as f64,
                    f,
                    feat.hop_size,
                    feat.frame_size_main,
                    duration,
                    fwd_hops,
                )
            })
            .collect();
        (bf, bt)
    };

    let (phys_score, crest_score) =
        beat_physical_impulse_score(&mel_int, &low_int, &feat.frames, &beat_frames, fps);
    let g_phys = if !any_amp_odf_active {
        0.0
    } else {
        let (lo_s, span_s, lo_c, span_c) =
            if matches!(mode, AnalysisMode::Auto | AnalysisMode::Ambient) {
                (0.30, 0.38, 5.5, 9.0)
            } else {
                (0.12, 0.28, 3.0, 6.0)
            };
        let g_beat = smoothstep((phys_score - lo_s) / span_s);
        let g_crest = smoothstep((crest_score - lo_c) / span_c);
        (g_beat * g_crest).clamp(0.0, 1.0)
    };

    let base_conf = if active_trackers.len() <= 1 {
        0.35 * conf_peak
    } else {
        0.55 * conf_agree + 0.45 * conf_peak
    };
    let raw_conf = base_conf * (0.12 + 0.88 * g_phys);
    let bpm_confidence = raw_conf.clamp(0.0, 1.0) as f32;

    let ibi_cv = compute_ibi_cv(&beat_times);
    let rubato_cv_thresh = 0.085_f64.max(0.9 / period_frames.max(1.0));
    let (thresh_beat, thresh_rubato) = match mode {
        AnalysisMode::Auto => (0.50f32, 0.26f32),
        AnalysisMode::Rhythmic => (0.36f32, 0.18f32),
        AnalysisMode::Vocal => (0.38f32, 0.24f32),
        AnalysisMode::Ambient => (0.74f32, 0.50f32),
    };

    let regime = if active_trackers.is_empty()
        || conf_peak < 0.15
        || bpm_confidence < thresh_rubato
        || beat_frames.len() < 4
    {
        if mode != AnalysisMode::Ambient && !active_trackers.is_empty() && any_amp_odf_active {
            let rubato_bf = track_beats_dp_adaptive(&onset_flux, &frame_rms, period_frames, 3.0);
            let (r_phys, r_crest) =
                beat_physical_impulse_score(&mel_int, &low_int, &feat.frames, &rubato_bf, fps);
            let onset_crispness = if feat.odf_mel_raw.len() >= 16 {
                let mut sorted: Vec<f64> = feat
                    .odf_mel_raw
                    .iter()
                    .copied()
                    .filter(|v| v.is_finite())
                    .collect();
                if sorted.len() >= 16 {
                    sorted.sort_by(|a, b| a.total_cmp(b));
                    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
                    let p98 = sorted[(sorted.len() * 98) / 100];
                    p98 / (mean + 1e-6)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            if rubato_bf.len() >= 4 && r_phys >= 0.42 && r_crest >= 7.0 && onset_crispness >= 5.0 {
                beat_frames = rubato_bf;
                beat_times = beat_frames
                    .iter()
                    .map(|&f| {
                        refine_onset_time_sec(
                            &pre.mono,
                            pre.sample_rate as f64,
                            f,
                            feat.hop_size,
                            feat.frame_size_main,
                            duration,
                            fwd_hops,
                        )
                    })
                    .collect();
                AnalysisRegime::ElasticRubato
            } else {
                AnalysisRegime::BeatlessContinuous
            }
        } else {
            AnalysisRegime::BeatlessContinuous
        }
    } else if bpm_confidence < thresh_beat || ibi_cv > rubato_cv_thresh {
        if ibi_cv > rubato_cv_thresh {
            beat_frames = track_beats_dp_adaptive(&onset_flux, &frame_rms, period_frames, 3.5);
            beat_times = beat_frames
                .iter()
                .map(|&f| {
                    refine_onset_time_sec(
                        &pre.mono,
                        pre.sample_rate as f64,
                        f,
                        feat.hop_size,
                        feat.frame_size_main,
                        duration,
                        fwd_hops,
                    )
                })
                .collect();
        }
        AnalysisRegime::ElasticRubato
    } else {
        AnalysisRegime::Metered
    };

    if regime == AnalysisRegime::BeatlessContinuous {
        if beat_times.len() < 4 {
            beat_times = build_uniform_markers(duration);
            beat_frames = beat_times
                .iter()
                .map(|&t| ((t * fps).round() as usize).min(n - 1))
                .collect();
        }
        let beat_features = build_beat_features(&feat.frames, &onset_flux, &beat_frames, fps);
        return Ok(RhythmAnalysis {
            bpm,
            bpm_confidence,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.0,
            regime,
            beat_frames,
            beat_times,
            onset_flux,
            beat_features,
        });
    }

    let beat_features = build_beat_features(&feat.frames, &onset_flux, &beat_frames, fps);
    let mut sub_flux_raw = vec![0.0f64; n];
    for i in 1..n {
        let s0 = (1.0 + 2000.0 * 10.0f64.powf(feat.frames[i - 1].bands4[0] as f64 / 20.0)).ln();
        let s1 = (1.0 + 2000.0 * 10.0f64.powf(feat.frames[i].bands4[0] as f64 / 20.0)).ln();
        sub_flux_raw[i] = (s1 - s0).max(0.0);
    }
    let sub_int = integrate_window(&sub_flux_raw, atk_win);
    let mut meter_low = vec![0.0f64; n];
    for i in 0..n {
        meter_low[i] = 0.60 * odf_low[i] + 0.40 * sub_int[i];
    }
    let (beats_per_bar, downbeat_offset, meter_confidence) =
        detect_meter_dbn(&beat_features, &beat_frames, &meter_low, odf_drum, &onset_flux, fps);

    Ok(RhythmAnalysis {
        bpm,
        bpm_confidence,
        beats_per_bar,
        downbeat_offset,
        meter_confidence,
        regime,
        beat_frames,
        beat_times,
        onset_flux,
        beat_features,
    })
}

fn build_uniform_markers(duration: f64) -> Vec<f64> {
    if duration <= 0.1 {
        return Vec::new();
    }
    let step = (duration / 16.0).clamp(0.25, 0.75);
    let mut out = Vec::new();
    let mut t = 0.0f64;
    while t < duration - 0.05 {
        out.push(t);
        t += step;
    }
    if out.len() < 4 && duration >= 0.6 {
        out.clear();
        let s = duration / 4.0;
        for k in 0..4 {
            out.push(k as f64 * s);
        }
    }
    out
}

pub(crate) fn adaptive_onset_envelope_with_floor(
    raw: &[f64],
    half_win: usize,
    noise_floor: f64,
    mean_coeff: f64,
) -> Vec<f64> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    let mut prefix = vec![0.0f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + raw[i];
    }

    let mut out = vec![0.0f64; n];
    for i in 0..n {
        let lo = i.saturating_sub(half_win);
        let hi = (i + half_win + 1).min(n);
        let local_mean = (prefix[hi] - prefix[lo]) / (hi - lo).max(1) as f64;
        out[i] = (raw[i] - mean_coeff * local_mean).max(0.0);
    }

    let mut sorted: Vec<f64> = out.iter().copied().filter(|&v| v > 1e-9).collect();
    if sorted.is_empty() {
        return out;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p99 = sorted[(sorted.len() - 1) * 99 / 100].max(noise_floor.max(1e-9));
    for v in &mut out {
        *v = (*v / p99).clamp(0.0, 1.5);
    }
    out
}

fn compute_unbiased_acf(signal: &[f64], max_lag: usize) -> Vec<f64> {
    let n = signal.len();
    let mut acf = vec![0.0f64; max_lag + 1];
    if n < 4 || max_lag == 0 {
        return acf;
    }
    let mean = signal.iter().sum::<f64>() / n as f64;
    let centered: Vec<f64> = signal.iter().map(|&v| v - mean).collect();
    let var = centered.iter().map(|&v| v * v).sum::<f64>() / n as f64;
    if var <= 1e-12 {
        return acf;
    }
    for lag in 1..=max_lag {
        let len = n - lag;
        if len < 8 {
            break;
        }
        let mut sum = 0.0f64;
        for i in 0..len {
            sum += centered[i] * centered[i + lag];
        }
        acf[lag] = (sum / len as f64) / var;
    }
    acf
}

fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn integrate_window(raw: &[f64], win: usize) -> Vec<f64> {
    let n = raw.len();
    if win <= 1 || n == 0 {
        return raw.to_vec();
    }
    let mut pref = vec![0.0f64; n + 1];
    for i in 0..n {
        pref[i + 1] = pref[i] + raw[i];
    }
    let mut out = vec![0.0f64; n];
    for i in 0..n {
        let lo = (i + 1).saturating_sub(win);
        out[i] = pref[i + 1] - pref[lo];
    }
    out
}

fn beat_physical_impulse_score(
    mel_int: &[f64],
    low_int: &[f64],
    frames: &[FrameFeatures],
    beat_frames: &[usize],
    fps: f64,
) -> (f64, f64) {
    let n = mel_int.len().min(low_int.len()).min(frames.len());
    if n == 0 || beat_frames.is_empty() {
        return (0.0, 0.0);
    }
    let med_rad = ((0.120 * fps).round() as usize).clamp(4, 36);
    let phys_rad = ((0.035 * fps).round() as usize).clamp(2, 12);
    let mut mel_ex = vec![0.0f64; n];
    let mut low_ex = vec![0.0f64; n];
    let mut buf = Vec::with_capacity(med_rad * 2 + 1);
    for i in 0..n {
        let lo = i.saturating_sub(med_rad);
        let hi = (i + med_rad + 1).min(n);
        buf.clear();
        buf.extend_from_slice(&mel_int[lo..hi]);
        let mid = buf.len() / 2;
        let (_, m_bg_ref, _) = buf.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        let m_bg = *m_bg_ref;
        buf.clear();
        buf.extend_from_slice(&low_int[lo..hi]);
        let (_, l_bg_ref, _) = buf.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        let l_bg = *l_bg_ref;
        mel_ex[i] = (mel_int[i] - m_bg).max(0.0);
        low_ex[i] = (low_int[i] - l_bg).max(0.0);
    }
    let mut comb = vec![0.0f64; n];
    for i in 0..n {
        comb[i] = mel_ex[i] + 0.8 * low_ex[i];
    }
    let mut comb_sorted = comb.clone();
    comb_sorted.sort_by(|a, b| a.total_cmp(b));
    let bg_med = comb_sorted[n / 2];
    let p95 = comb_sorted[(n - 1) * 95 / 100];
    let global_crest = p95 / (bg_med + 0.015);

    let mut beat_sum = 0.0f64;
    let mut sub_beat_cnt = 0usize;
    let mut beat_peaks = Vec::with_capacity(beat_frames.len());
    for &bf in beat_frames {
        let lo = bf.saturating_sub(phys_rad).min(n.saturating_sub(1));
        let hi = (bf + phys_rad + 1).min(n);
        let m_peak = mel_ex[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let l_peak = low_ex[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let c_peak = comb[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let has_real_sub = frames[lo..hi]
            .iter()
            .any(|f| f.sub_bass_db > f.rms_db - 26.0);
        if has_real_sub {
            sub_beat_cnt += 1;
        }
        let s_mel = smoothstep((m_peak - 0.030) / 0.070);
        let s_low = smoothstep((l_peak - 0.020) / 0.055) * if has_real_sub { 1.0 } else { 0.45 };
        beat_sum += s_mel.max(s_low);
        beat_peaks.push(c_peak);
    }
    let phys_score = beat_sum / beat_frames.len() as f64;
    beat_peaks.sort_by(|a, b| a.total_cmp(b));
    let beat_med = beat_peaks[beat_peaks.len() / 2];
    let beat_snr = beat_med / (bg_med + 0.015);
    let low_crest = if sub_beat_cnt * 2 >= beat_frames.len() {
        let mut low_sorted = low_ex;
        low_sorted.sort_by(|a, b| a.total_cmp(b));
        let low_med = low_sorted[n / 2];
        let low_p95 = low_sorted[(n - 1) * 95 / 100];
        low_p95 / (low_med + 0.015)
    } else {
        0.0
    };
    let crest_score = global_crest.max(beat_snr).max(low_crest);
    (phys_score, crest_score)
}

fn tempo_prior(bpm: f64) -> f64 {
    let z = (bpm / 120.0).ln() / 0.62;
    let gauss = (-0.5 * z * z).exp();
    let low_taper = 0.04 + 0.96 * smoothstep((bpm - 40.0) / 24.0);
    gauss * low_taper
}

fn best_acf_around(
    acf: &[f64],
    target_lag: usize,
    min_lag: usize,
    max_lag: usize,
    rad: usize,
) -> (usize, f64) {
    let lo = target_lag.saturating_sub(rad).max(min_lag);
    let hi = (target_lag + rad).min(max_lag);
    let mut best_l = lo;
    let mut best_v = f64::NEG_INFINITY;
    for l in lo..=hi {
        if acf[l] > best_v {
            best_v = acf[l];
            best_l = l;
        }
    }
    (best_l, best_v)
}

struct PulseStats {
    drum_cov: f64,
    parity_min: f64,
    hat_only_frac: f64,
    mid_drum_cov: f64,
}

fn compute_pulse_stats(
    odf_mix: &[f64],
    odf_drum: &[f64],
    odf_low: &[f64],
    odf_hat: &[f64],
    period_f64: f64,
    bpm: f64,
    has_real_sub_track: bool,
    rad: usize,
) -> PulseStats {
    let n = odf_mix
        .len()
        .min(odf_drum.len())
        .min(odf_low.len())
        .min(odf_hat.len());
    if n < 8 || period_f64 < 2.0 {
        return PulseStats {
            drum_cov: 0.0,
            parity_min: 0.0,
            hat_only_frac: 0.0,
            mid_drum_cov: 0.0,
        };
    }
    let lag = period_f64.round() as usize;
    let mut best_phase = 0.0f64;
    let mut best_sum = f64::NEG_INFINITY;
    for p in 0..lag {
        let mut s = 0.0f64;
        let mut pos = p as f64;
        while (pos.round() as usize) < n {
            let idx = pos.round() as usize;
            s += odf_mix[idx] + 1.2 * odf_drum[idx];
            pos += period_f64;
        }
        if s > best_sum {
            best_sum = s;
            best_phase = p as f64;
        }
    }
    let (mut total, mut drum_sum, mut even_sum, mut even_cnt) = (0usize, 0.0f64, 0.0f64, 0usize);
    let (mut odd_sum, mut odd_cnt, mut hat_only_sum, mut active_sum) =
        (0.0f64, 0usize, 0.0f64, 0.0f64);
    let (mut mid_sum, mut mid_cnt, mut k) = (0.0f64, 0usize, 0usize);
    let low_mid_w = if has_real_sub_track {
        0.90 * smoothstep((235.0 - 2.0 * bpm) / 25.0)
    } else {
        0.0
    };
    loop {
        let pos = best_phase + k as f64 * period_f64;
        let idx = pos.round() as usize;
        if idx >= n {
            break;
        }
        let lo = idx.saturating_sub(rad);
        let hi = (idx + rad + 1).min(n);
        let d_pk = odf_drum[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let m_pk = odf_mix[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let h_pk = odf_hat[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let p_drum = smoothstep((d_pk - 0.05) / 0.15);
        let p_act = smoothstep((m_pk.max(d_pk) - 0.12) / 0.18);
        let hat_floor = if d_pk < 0.08 && bpm > 130.0 {
            0.65
        } else {
            0.35
        };
        let p_hat = p_act
            * (1.0 - smoothstep((d_pk - 0.04) / 0.14))
            * (hat_floor + (1.0 - hat_floor) * smoothstep((h_pk - 0.08) / 0.18));
        drum_sum += p_drum;
        active_sum += p_act;
        hat_only_sum += p_hat;
        if k % 2 == 0 {
            even_sum += p_drum;
            even_cnt += 1;
        } else {
            odd_sum += p_drum;
            odd_cnt += 1;
        }
        total += 1;
        let mid_idx = (pos + 0.5 * period_f64).round() as usize;
        if mid_idx < n {
            let mlo = mid_idx.saturating_sub(rad);
            let mhi = (mid_idx + rad + 1).min(n);
            let d_mid = odf_drum[mlo..mhi].iter().copied().fold(0.0f64, f64::max);
            let l_mid = odf_low[mlo..mhi].iter().copied().fold(0.0f64, f64::max);
            let md_pk = d_mid.max(low_mid_w * l_mid);
            mid_sum += smoothstep((md_pk - 0.08) / 0.18);
            mid_cnt += 1;
        }
        k += 1;
    }
    PulseStats {
        drum_cov: drum_sum / total.max(1) as f64,
        parity_min: (even_sum / even_cnt.max(1) as f64).min(odd_sum / odd_cnt.max(1) as f64),
        hat_only_frac: if active_sum > 1e-6 {
            hat_only_sum / active_sum
        } else {
            0.0
        },
        mid_drum_cov: if mid_cnt > 0 {
            mid_sum / mid_cnt as f64
        } else {
            0.0
        },
    }
}

fn parabolic_lag(acf: &[f64], lag: usize) -> f64 {
    if lag > 1 && lag + 1 < acf.len() {
        let y_prev = acf[lag - 1];
        let y_curr = acf[lag];
        let y_next = acf[lag + 1];
        let denom = y_prev - 2.0 * y_curr + y_next;
        if denom < -1e-12 {
            return lag as f64 + (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5);
        }
    }
    lag as f64
}

#[allow(clippy::too_many_arguments)]
fn estimate_tempo_octave_aware(
    odf_mix: &[f64],
    odf_mel: &[f64],
    odf_low: &[f64],
    odf_drum: &[f64],
    odf_hat: &[f64],
    has_real_sub_track: bool,
    frames_per_sec: f64,
    beat_rad: usize,
) -> (f64, f64, f64, f64) {
    let n = odf_mix.len();
    let default_bpm = 120.0;
    let default_period = 60.0 * frames_per_sec / default_bpm;
    if n < 16 {
        return (default_bpm, default_period, 0.0, 0.0);
    }

    let min_lag = (frames_per_sec * 60.0 / 220.0).floor().max(2.0) as usize;
    let tau_40 = (frames_per_sec * 60.0 / 40.0).ceil();
    let max_lag = (tau_40.min((n * 3 / 4).max(min_lag + 1) as f64)) as usize;
    if max_lag <= min_lag + 2 {
        return (default_bpm, default_period, 0.0, 0.0);
    }

    let max_acf_lag = ((tau_40 * 2.05).ceil() as usize).min(n.saturating_sub(8));
    if max_acf_lag <= min_lag {
        return (default_bpm, default_period, 0.0, 0.0);
    }

    let a_mix = compute_unbiased_acf(odf_mix, max_acf_lag);
    let a_mel = compute_unbiased_acf(odf_mel, max_acf_lag);
    let a_low = compute_unbiased_acf(odf_low, max_acf_lag);
    let a_drum = compute_unbiased_acf(odf_drum, max_acf_lag);
    let drum_rms = (odf_drum.iter().map(|&v| v * v).sum::<f64>() / n as f64).sqrt();
    let drum_weight = smoothstep((drum_rms - 0.04) / 0.08);

    let (mut anchor_lag, mut raw_anchor_lag) = (min_lag, min_lag);
    let (mut best_init, mut best_raw_init) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for lag in min_lag..=max_lag {
        let val_lo = (lag / 4).max(2);
        let val_hi = (lag * 3 / 4).max(val_lo + 1).min(lag - 1);
        let valley = a_mix[val_lo..=val_hi]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        if (a_mix[lag] - valley).max(0.0) < 0.05 {
            continue;
        }
        let prior = tempo_prior(60.0 * frames_per_sec / lag as f64);
        let h1 = a_mix[lag].max(0.0);
        let h2 = if lag * 2 <= max_acf_lag {
            a_mix[lag * 2].max(0.0)
        } else {
            0.0
        };
        let h_half = if lag / 2 >= 1 {
            a_mix[lag / 2].max(0.0)
        } else {
            0.0
        };
        let h3 = if lag * 3 <= max_acf_lag {
            a_mix[lag * 3].max(0.0)
        } else {
            0.0
        };
        let raw_s = h1 + 0.30 * h2 + 0.20 * h_half + 0.12 * h3;
        let score = raw_s * prior;
        if score > best_init {
            best_init = score;
            anchor_lag = lag;
        }
        if raw_s > best_raw_init {
            best_raw_init = raw_s;
            raw_anchor_lag = lag;
        }
    }

    if best_init <= 1e-9 {
        return (default_bpm, default_period, 0.0, 0.0);
    }

    let ratios = [0.25f64, 1.0 / 3.0, 0.5, 1.0, 2.0, 3.0, 4.0];
    let snap_rad = ((0.025 * frames_per_sec).round() as usize).clamp(2, 6);
    let dedup_rad = (snap_rad as isize / 2).min(2);
    let mut cands: Vec<usize> = Vec::new();
    for &seed in &[anchor_lag, raw_anchor_lag] {
        for &r in &ratios {
            let raw = (seed as f64 * r).round() as usize;
            if raw >= min_lag && raw <= max_lag {
                let (snapped, _) = best_acf_around(&a_mix, raw, min_lag, max_lag, snap_rad);
                if !cands
                    .iter()
                    .any(|&c| (c as isize - snapped as isize).abs() <= dedup_rad)
                {
                    cands.push(snapped);
                }
            }
        }
    }
    let fast_max_lag = (frames_per_sec * 60.0 / 110.0).ceil() as usize;
    let (mut fast_best, mut fast_val) = (min_lag, 0.0f64);
    for (l, &val) in a_mix.iter().enumerate().take(fast_max_lag.min(max_lag) + 1).skip(min_lag) {
        if val > fast_val {
            fast_val = val;
            fast_best = l;
        }
    }
    if fast_val > 0.60 {
        for &r in &[0.5f64, 1.0, 2.0] {
            let raw = (fast_best as f64 * r).round() as usize;
            if raw >= min_lag && raw <= max_lag {
                let (snapped, _) = best_acf_around(&a_mix, raw, min_lag, max_lag, snap_rad);
                if !cands
                    .iter()
                    .any(|&c| (c as isize - snapped as isize).abs() <= dedup_rad)
                {
                    cands.push(snapped);
                }
            }
        }
    }
    if cands.is_empty() {
        cands.push(anchor_lag);
    }

    let (mut best_lag, mut best_u) = (anchor_lag, f64::NEG_INFINITY);
    for &lag in &cands {
        let p = parabolic_lag(&a_mix, lag);
        let bpm = 60.0 * frames_per_sec / p;
        let prior = tempo_prior(bpm);
        let h1 = a_mix[lag].max(0.0);
        let h2 = if lag * 2 <= max_acf_lag {
            a_mix[lag * 2].max(0.0)
        } else {
            0.0
        };
        let h_half = if lag / 2 >= 1 {
            a_mix[lag / 2].max(0.0)
        } else {
            0.0
        };
        let a_mix_comb = h1 + 0.12 * h2 + 0.12 * h_half;
        let s_acf = (1.0 - 0.15 * drum_weight) * a_mix_comb
            + 0.08 * drum_weight * a_drum[lag].max(0.0)
            + 0.07 * drum_weight * a_low[lag].max(0.0);
        let stats = compute_pulse_stats(
            odf_mix,
            odf_drum,
            odf_low,
            odf_hat,
            p,
            bpm,
            has_real_sub_track,
            beat_rad,
        );
        let groove = 0.35 * smoothstep((stats.drum_cov - 0.45) / 0.35)
            + 0.40 * smoothstep((stats.parity_min - 0.20) / 0.45);
        let hat_pen = 0.52
            * smoothstep((stats.hat_only_frac - 0.50) / 0.14)
            * smoothstep((0.58 - stats.drum_cov) / 0.24);
        let missed_pen = 0.95 * smoothstep((stats.mid_drum_cov - 0.25) / 0.18);
        let tri_sub = if lag / 3 >= min_lag {
            let (_, a13) = best_acf_around(&a_mix, lag / 3, min_lag, max_lag, snap_rad);
            let (_, a23) = best_acf_around(&a_mix, (lag * 2) / 3, min_lag, max_lag, snap_rad);
            a13.min(a23).max(0.0)
        } else {
            0.0
        };
        let tri_pen =
            1.10 * smoothstep((tri_sub - 0.25) / 0.18) * (1.0 - smoothstep((bpm - 50.0) / 22.0));
        let q_pulse =
            (0.82 + drum_weight * (groove - hat_pen - missed_pen) - tri_pen).clamp(0.20, 1.28);
        let u = s_acf * prior * q_pulse;
        if u > best_u {
            best_u = u;
            best_lag = lag;
        }
    }

    let delta = if best_lag > 1 && best_lag + 1 <= max_acf_lag {
        let y_prev = a_mix[best_lag - 1];
        let y_curr = a_mix[best_lag];
        let y_next = a_mix[best_lag + 1];
        let denom = y_prev - 2.0 * y_curr + y_next;
        if denom < -1e-12 {
            (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let period_frames = (best_lag as f64 + delta).max(2.0);
    let bpm = (60.0 * frames_per_sec / period_frames).clamp(40.0, 220.0);
    let direct_peak_acf = a_mix[best_lag].max(0.85 * a_mel[best_lag]).clamp(0.0, 1.0);

    let sub_rad = ((0.025 * frames_per_sec).round() as isize).clamp(2, 6);
    let val_lo = (best_lag / 4).max(2);
    let val_hi = (best_lag * 3 / 4)
        .max(val_lo + 1)
        .min(best_lag.saturating_sub(1).max(val_lo));
    let sub_anchors = [
        best_lag / 2,
        best_lag / 3,
        (best_lag * 2) / 3,
        best_lag / 4,
    ];
    let mut valley = f64::INFINITY;
    for l in val_lo..=val_hi {
        let near_sub = sub_anchors
            .iter()
            .any(|&a| a >= 2 && (l as isize - a as isize).abs() <= sub_rad);
        if !near_sub && a_mix[l] < valley {
            valley = a_mix[l];
        }
    }
    if !valley.is_finite() {
        valley = a_mix[val_lo..=val_hi]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
    }

    let h_rad = sub_rad as usize;
    let h_bar_max = [2usize, 3, 4]
        .into_iter()
        .filter_map(|m| {
            let target = (period_frames * m as f64).round() as usize;
            if target <= max_acf_lag {
                let lo = target.saturating_sub(h_rad).max(min_lag);
                let hi = (target + h_rad).min(max_acf_lag);
                let mut best_v = 0.0f64;
                for l in lo..=hi {
                    let v = a_mix[l].max(0.85 * a_mel[l]);
                    if v > best_v {
                        best_v = v;
                    }
                }
                Some(best_v.clamp(0.0, 1.0))
            } else {
                None
            }
        })
        .fold(0.0f64, f64::max);
    let direct_prom = ((direct_peak_acf - valley) / (direct_peak_acf + 0.15)).clamp(0.0, 1.0);
    let peak_acf = if direct_peak_acf >= 0.22 && direct_prom >= 0.45 {
        direct_peak_acf.max(0.80 * h_bar_max).clamp(0.0, 1.0)
    } else {
        direct_peak_acf
    };
    let prom_ratio = ((peak_acf - valley) / (peak_acf + 0.15)).clamp(0.0, 1.0);

    let mut pos_vals: Vec<f64> = a_mix[min_lag..=max_lag]
        .iter()
        .copied()
        .map(|v| v.max(0.0))
        .collect();
    let med_pos = if pos_vals.is_empty() {
        0.0
    } else {
        pos_vals.sort_by(|a, b| a.total_cmp(b));
        pos_vals[pos_vals.len() / 2]
    };
    let raw_conf_peak = ((peak_acf - med_pos) / (1.0 - med_pos + 1e-6)).clamp(0.0, 1.0);
    let conf_peak = (raw_conf_peak * prom_ratio).clamp(0.0, 1.0);

    (bpm, period_frames, peak_acf, conf_peak)
}

fn track_beats_dp_adaptive(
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
        let prev = if i > 0 { onset_flux[i - 1] } else { onset_flux[i] };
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
    let max_step = (2.0 * period_frames)
        .round()
        .max(min_step as f64 + 1.0) as usize;

    let mut dp = vec![0.0f64; n];
    let mut back = vec![usize::MAX; n];

    for t in 0..n {
        let mut best_val = local_onset[t];
        let mut best_prev = usize::MAX;
        if t >= min_step {
            let start_prev = t.saturating_sub(max_step);
            let end_prev = t - min_step;
            for prev in start_prev..=end_prev {
                let ratio = (t - prev) as f64 / period_frames;
                let penalty = penalty_weight * ratio.ln().powi(2);
                let candidate = dp[prev] - penalty + local_onset[t];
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

fn refine_onset_time_sec(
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

fn directional_phase_entropy(beats_a: &[f64], beats_b: &[f64], trim_lo: f64, trim_hi: f64) -> f64 {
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
        let bin = (((e + 0.5) * MI_BINS as f64).floor() as isize).rem_euclid(MI_BINS as isize)
            as usize;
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

fn mutual_agreement_gate(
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

    let mut pair_scores = Vec::new();
    let mut pair_weights = Vec::new();
    let mut per_tracker_sum = vec![0.0f64; k];
    let mut per_tracker_w = vec![0.0f64; k];

    for i in 0..k {
        for j in (i + 1)..k {
            let h_ab = directional_phase_entropy(trackers[i].1, trackers[j].1, trim_lo, trim_hi);
            let h_ba = directional_phase_entropy(trackers[j].1, trackers[i].1, trim_lo, trim_hi);
            let len_min = trackers[i].1.len().min(trackers[j].1.len()) as f64;
            let len_max = trackers[i].1.len().max(trackers[j].1.len()).max(1) as f64;
            let cnt_ratio = len_min / len_max;
            let h_eff = if (0.40..=0.60).contains(&cnt_ratio) {
                0.65 * h_ab.min(h_ba) + 0.35 * h_ab.max(h_ba)
            } else if cnt_ratio < 0.85 && (low_tracker_idx == Some(i) || low_tracker_idx == Some(j))
            {
                0.60 * h_ab.min(h_ba) + 0.40 * h_ab.max(h_ba)
            } else {
                h_ab.max(h_ba)
            };
            let i_sym = ((max_h - h_eff) / max_h).clamp(0.0, 1.0);
            let pw = if low_tracker_idx == Some(i) || low_tracker_idx == Some(j) {
                2.5
            } else {
                1.0
            };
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
        let top_n = (sorted.len() + 1) / 2;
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
    if let Some(low_i) = low_tracker_idx {
        if low_i < k && per_tracker_w[low_i] > 1e-9 {
            let m_low = per_tracker_sum[low_i] / per_tracker_w[low_i];
            if m_low >= 0.70 * best_mean || m_low >= 0.55 {
                winner = low_i;
            }
        }
    }

    (conf_agree.clamp(0.0, 1.0), winner)
}

fn compute_ibi_cv(beat_times: &[f64]) -> f64 {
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

pub(crate) fn build_beat_features(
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
        let mut low_sum = 0.0f64;
        let mut flatness_sum = 0.0f64;
        let mut hnr_sum = 0.0f64;
        let mut vocal_sum = 0.0f64;
        let mut svad_sum = 0.0f64;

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
            low_sum += f.low_ratio as f64;
            flatness_sum += f.flatness as f64;
            hnr_sum += f.hnr_pitch as f64;
            vocal_sum += f.vocal_cut_mask as f64;
            svad_sum += f.svad as f64;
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
        let onset = onset_flux[onset_lo..onset_hi]
            .iter()
            .copied()
            .fold(0.0f64, f64::max) as f32;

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
            low_ratio: (low_sum / count) as f32,
            flatness: (flatness_sum / count) as f32,
            onset,
            hnr_pitch: (hnr_sum / count) as f32,
            vocal_level: (vocal_sum / count) as f32,
            svad_level: (svad_sum / count) as f32,
            vocal_at_boundary,
            vocal_prev_tail,
            consonant_at_boundary,
        });
    }
    out
}

fn mod_gated_zscore(vals: &[f64]) -> Vec<f64> {
    let n = vals.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let end_i = if n > 4 { n - 1 } else { n };
    let interior = &vals[1..end_i];
    let ni = interior.len() as f64;
    let mean = interior.iter().sum::<f64>() / ni;
    let var = interior.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / ni;
    let mut sorted = interior.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let sn = sorted.len();
    let p10 = sorted[(sn - 1) * 10 / 100];
    let p96 = sorted[(sn - 1) * 96 / 100];
    let rel_mod = (p96 - p10) / (p96 + 1e-6);
    let mod_gate = smoothstep(((p96 - p10) - 0.08) / 0.16) * smoothstep((rel_mod - 0.26) / 0.20);
    let denom = (var + 0.08 * 0.08).sqrt();
    vals.iter().map(|&v| mod_gate * (v - mean) / denom).collect()
}

fn detect_meter_dbn(
    beats: &[BeatFeature],
    beat_frames: &[usize],
    low_int: &[f64],
    odf_drum: &[f64],
    odf_mix: &[f64],
    fps: f64,
) -> (u32, usize, f32) {
    let nb = beats.len();
    if nb < 4 || low_int.is_empty() || odf_mix.is_empty() {
        return (4, 0, 0.0);
    }

    let phys_rad = ((0.032 * fps).round() as usize).clamp(1, 10);
    let med_rad = ((0.35 * fps).round() as usize).clamp(4, 60);
    let (mut raw_low, mut raw_drum, mut raw_nov, mut raw_harm) = (
        vec![0.0; nb],
        vec![0.0; nb],
        vec![0.0; nb],
        vec![0.0; nb],
    );
    for b in 0..nb {
        let bf = beat_frames[b].min(low_int.len() - 1);
        let lo = bf.saturating_sub(phys_rad);
        let hi = (bf + phys_rad + 1).min(low_int.len());
        raw_low[b] = low_int[lo..hi].iter().copied().fold(0.0f64, f64::max);
        raw_drum[b] = odf_drum[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let mix_pk = odf_mix[lo..hi].iter().copied().fold(0.0f64, f64::max);
        let m_lo = bf.saturating_sub(med_rad);
        let m_hi = (bf + med_rad + 1).min(odf_mix.len());
        let mut med_buf: Vec<f64> = odf_mix[m_lo..m_hi].to_vec();
        let mid = med_buf.len() / 2;
        let (_, med_ref, _) = med_buf.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        raw_nov[b] = (mix_pk / (*med_ref + 0.12)).clamp(0.0, 2.0) / 2.0;
        raw_harm[b] = if b > 0 {
            1.0 - chroma_cosine(&beats[b - 1].chroma, &beats[b].chroma)
        } else {
            0.0
        };
    }

    let norm_by_p90 = |v: &[f64], floor: f64| -> Vec<f64> {
        let mut nz: Vec<f64> = v.iter().copied().filter(|&x| x > 1e-9).collect();
        let p90 = if nz.is_empty() {
            floor
        } else {
            nz.sort_by(|a, b| a.total_cmp(b));
            nz[(nz.len() - 1) * 90 / 100].max(floor)
        };
        v.iter().map(|&x| (x / p90).clamp(0.0, 1.5)).collect()
    };
    let d_low = norm_by_p90(&raw_low, 0.02);
    let d_drum = norm_by_p90(&raw_drum, 0.05);
    let d_nov = raw_nov;
    let d_harm = raw_harm;
    let (u_low, u_drum, u_nov, u_harm) = (
        mod_gated_zscore(&d_low),
        mod_gated_zscore(&d_drum),
        mod_gated_zscore(&d_nov),
        mod_gated_zscore(&d_harm),
    );
    let acf_norm = |sig: &[f64], lag: usize| -> f64 {
        if nb <= lag + 2 {
            return 0.0;
        }
        let (mut num, mut den_a, mut den_b) = (0.0f64, 0.0f64, 0.0f64);
        for b in 1..(nb - lag) {
            num += sig[b] * sig[b + lag];
            den_a += sig[b] * sig[b];
            den_b += sig[b + lag] * sig[b + lag];
        }
        let den = (den_a * den_b).sqrt();
        if den > 1e-6 {
            (num / den).clamp(-1.0, 1.0)
        } else {
            1.0
        }
    };
    let rms_mod = |v: &[f64]| -> f64 {
        (v.iter().map(|&x| x * x).sum::<f64>() / v.len().max(1) as f64).sqrt()
    };
    let low_mod = rms_mod(&u_low) > 0.10;
    let drum_mod = rms_mod(&u_drum) > 0.10;
    let harm_mod = rms_mod(&u_harm) > 0.10;
    if !low_mod && !drum_mod && !harm_mod {
        return (4, 0, 0.50);
    }
    let rhy_acf = |lag: usize| -> f64 {
        let al = if low_mod { acf_norm(&u_low, lag) } else { 0.0 };
        let ad = if drum_mod { acf_norm(&u_drum, lag) } else { 0.0 };
        al.max(ad)
    };
    let even_rhy_acf = [2usize, 4]
        .into_iter()
        .filter(|&lag| nb > lag + 2)
        .map(rhy_acf)
        .fold(0.0f64, f64::max);
    let odd_rhy_acf = [3usize, 5, 7, 11]
        .into_iter()
        .filter(|&lag| nb > lag + 2)
        .map(rhy_acf)
        .fold(0.0f64, f64::max);
    let even_drum_groove =
        (low_mod || drum_mod) && even_rhy_acf >= 0.35 && odd_rhy_acf < even_rhy_acf - 0.18;
    let (w_l_bar, w_d_bar, w_h_bar) = if even_drum_groove {
        (0.50, 0.30, 0.12)
    } else {
        (0.45, 0.22, 0.30)
    };
    let (w_l_r, w_d_r, w_h_r) = if even_drum_groove {
        (0.45, 0.43, 0.12)
    } else {
        (0.40, 0.35, 0.25)
    };

    let (mut u_rhythm, mut u_bar_accent, mut u_downbeat) =
        (vec![0.0f64; nb], vec![0.0f64; nb], vec![0.0f64; nb]);
    for b in 0..nb {
        u_rhythm[b] = 0.55 * u_low[b] + 0.30 * u_drum[b] + 0.15 * u_nov[b];
        u_bar_accent[b] =
            w_l_bar * u_low[b] + w_d_bar * u_drum[b] + 0.08 * u_nov[b] + w_h_bar * u_harm[b];
        u_downbeat[b] = 0.58 * u_low[b] + 0.34 * u_harm[b] + 0.08 * u_drum[b];
    }

    let mut r_bar_cache = vec![0.0f64; 13];
    let mut r_harm_cache = vec![0.0f64; 13];
    for m in 2..=12 {
        if nb <= m + 2 {
            continue;
        }
        let (acf_l, acf_d, acf_h) = (
            acf_norm(&u_low, m),
            acf_norm(&u_drum, m),
            acf_norm(&u_harm, m),
        );
        let (mut s_sum, mut cnt) = (0.0f64, 0usize);
        for b in 1..(nb.saturating_sub(1 + m)) {
            let r_l = (1.0 - (d_low[b] - d_low[b + m]).abs()).clamp(0.0, 1.0);
            let r_d = (1.0 - (d_drum[b] - d_drum[b + m]).abs()).clamp(0.0, 1.0);
            let r_h = (1.0 - (d_harm[b] - d_harm[b + m]).abs()).clamp(0.0, 1.0);
            s_sum += w_l_r * r_l + w_d_r * r_d + w_h_r * r_h;
            cnt += 1;
        }
        let l1_sim = if cnt > 0 { s_sum / cnt as f64 } else { 0.0 };
        let pearson = w_l_r * acf_l + w_d_r * acf_d + w_h_r * acf_h;
        r_bar_cache[m] = 0.45 * l1_sim + 0.55 * (0.5 * (pearson + 1.0));
        r_harm_cache[m] = 0.5 * (acf_h + 1.0);
    }

    let mut scores: Vec<(usize, usize, f64)> = Vec::new();
    for &m in &CANDIDATE_METERS {
        if nb < m + 2 || (m >= 7 && (m % 2 == 1 || m == 9) && nb < 2 * m) {
            continue;
        }
        let mut weights = vec![0.0f64; m];
        weights[0] = 1.0;
        if m >= 4 && m % 2 == 0 {
            weights[m / 2] = 0.20;
            let w_weak = -1.20 / (m - 2) as f64;
            for (phi, w) in weights.iter_mut().enumerate() {
                if phi != 0 && phi != m / 2 {
                    *w = w_weak;
                }
            }
        } else {
            let w_weak = -1.0 / (m - 1) as f64;
            for w in weights.iter_mut().skip(1) {
                *w = w_weak;
            }
        }

        let mut dp = vec![vec![f64::NEG_INFINITY; m]; nb];
        let mut back = vec![vec![0usize; m]; nb];
        for phi in 0..m {
            dp[0][phi] = weights[phi] * u_bar_accent[0];
        }
        for b in 1..nb {
            for phi in 0..m {
                let emit = weights[phi] * u_bar_accent[b];
                let (prev_normal, prev_stay, prev_skip) =
                    ((phi + m - 1) % m, phi, (phi + m - 2) % m);
                let (mut best_p, mut best_v) = (prev_normal, dp[b - 1][prev_normal]);
                let stay_v = dp[b - 1][prev_stay] - 7.0;
                if stay_v > best_v {
                    best_v = stay_v;
                    best_p = prev_stay;
                }
                if m > 2 {
                    let skip_v = dp[b - 1][prev_skip] - 7.0;
                    if skip_v > best_v {
                        best_v = skip_v;
                        best_p = prev_skip;
                    }
                }
                dp[b][phi] = best_v + emit;
                back[b][phi] = best_p;
            }
        }

        let mut cur_phi = 0usize;
        let mut best_final = dp[nb - 1][0];
        for (phi, &v) in dp[nb - 1].iter().enumerate().skip(1) {
            if v > best_final {
                best_final = v;
                cur_phi = phi;
            }
        }
        let mut path = vec![0usize; nb];
        path[nb - 1] = cur_phi;
        for b in (1..nb).rev() {
            path[b - 1] = back[b][path[b]];
        }

        let (mut phase_sum, mut phase_rhy_sum, mut phase_harm_sum, mut phase_cnt) = (
            vec![0.0; m],
            vec![0.0; m],
            vec![0.0; m],
            vec![0usize; m],
        );
        let (mut offset_votes, mut offset_downbeat_score) = (vec![0usize; m], vec![0.0f64; m]);
        for b in 0..nb {
            let p = path[b];
            if b > 0 && (b + 1 < nb || nb <= 6) {
                phase_sum[p] += u_bar_accent[b];
                phase_rhy_sum[p] += u_rhythm[b];
                phase_harm_sum[p] += u_harm[b];
                phase_cnt[p] += 1;
                offset_downbeat_score[b % m] += u_downbeat[b];
            }
            let off = (b as isize - p as isize).rem_euclid(m as isize) as usize;
            offset_votes[off] += 1;
        }
        let u_bar: Vec<f64> = (0..m)
            .map(|p| {
                if phase_cnt[p] > 0 {
                    phase_sum[p] / phase_cnt[p] as f64
                } else {
                    0.0
                }
            })
            .collect();
        let u_rhy_bar: Vec<f64> = (0..m)
            .map(|p| {
                if phase_cnt[p] > 0 {
                    phase_rhy_sum[p] / phase_cnt[p] as f64
                } else {
                    0.0
                }
            })
            .collect();
        let u_harm_bar: Vec<f64> = (0..m)
            .map(|p| {
                if phase_cnt[p] > 0 {
                    phase_harm_sum[p] / phase_cnt[p] as f64
                } else {
                    0.0
                }
            })
            .collect();
        let u_max_other = u_bar[1..].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let contrast = if m == 4 {
            let u_mean_weak = 0.5 * (u_bar[1] + u_bar[3]);
            0.80 * (u_bar[0] - u_mean_weak) + 0.20 * (u_bar[0] - u_bar[2]).max(0.0)
        } else if m == 6 {
            let u_mean_weak = 0.25 * (u_bar[1] + u_bar[2] + u_bar[4] + u_bar[5]);
            0.82 * (u_bar[0] - u_mean_weak) + 0.18 * (u_bar[0] - u_bar[3]).max(0.0)
        } else if m >= 8 && m % 2 == 0 {
            let (mut weak_sum, mut weak_cnt) = (0.0, 0);
            for (phi, &val) in u_bar.iter().enumerate() {
                if phi != 0 && phi != m / 2 {
                    weak_sum += val;
                    weak_cnt += 1;
                }
            }
            0.65 * (u_bar[0] - weak_sum / weak_cnt.max(1) as f64) + 0.35 * (u_bar[0] - u_max_other)
        } else if m >= 5 && m % 2 == 1 {
            let u_mean_other = u_bar[1..].iter().sum::<f64>() / (m - 1).max(1) as f64;
            0.55 * (u_bar[0] - u_mean_other) + 0.45 * (u_bar[0] - u_max_other)
        } else {
            u_bar[0] - u_max_other
        };

        let r_bar = r_bar_cache[m];
        let mut sub_pen = 0.0f64;
        if m >= 6 {
            for div in [2usize, 3usize] {
                if m % div == 0 && m / div >= 2 {
                    let step = m / div;
                    if m == 6 && div == 2 && rhy_acf(3) < 0.20 && rhy_acf(6) >= 0.35 {
                        continue;
                    }
                    if m == 6 && div == 3 && rhy_acf(2) < 0.20 && rhy_acf(6) >= 0.35 {
                        continue;
                    }
                    let (mut min_du, mut min_du_rhy, mut min_du_harm) =
                        (f64::INFINITY, f64::INFINITY, f64::INFINITY);
                    for k in 1..div {
                        min_du = min_du.min(u_bar[0] - u_bar[k * step]);
                        min_du_rhy = min_du_rhy.min(u_rhy_bar[0] - u_rhy_bar[k * step]);
                        min_du_harm = min_du_harm.min(u_harm_bar[0] - u_harm_bar[k * step]);
                    }
                    let same_drum_subbar = even_drum_groove
                        && rhy_acf(step) >= 0.45
                        && (min_du_rhy < 0.55
                            || (m >= 8
                                && m % 4 == 0
                                && rhy_acf(step) >= 0.70
                                && r_bar_cache[step] >= 0.75));
                    let eff_du = if m >= 8 {
                        let base_du = min_du.min(min_du_rhy + 0.10);
                        if same_drum_subbar {
                            base_du
                        } else if u_harm_bar[0] > 0.25 {
                            base_du.min(0.25 * base_du + 0.75 * min_du_harm)
                        } else {
                            base_du
                        }
                    } else {
                        min_du
                    };
                    let raw_dr = r_bar - r_bar_cache[step];
                    let dr = if m >= 8 && u_harm_bar[0] > 0.25 && !same_drum_subbar {
                        raw_dr.min((r_harm_cache[m] - r_harm_cache[step]) + 0.05)
                    } else {
                        raw_dr
                    };
                    let (dr_thresh, du_thresh) = if same_drum_subbar {
                        (0.16, 1.15)
                    } else if m >= 8 {
                        (0.16, 0.78)
                    } else {
                        (0.12, 0.65)
                    };
                    sub_pen = sub_pen.max(
                        0.62 * smoothstep((du_thresh - eff_du) / 0.35)
                            * smoothstep((dr_thresh - dr) / 0.09),
                    );
                    if same_drum_subbar
                        && m >= 8
                        && m % 4 == 0
                        && rhy_acf(step) >= 0.70
                        && r_bar_cache[step] >= 0.75
                    {
                        sub_pen = sub_pen.max(0.62 * smoothstep((0.24 - raw_dr) / 0.10));
                    }
                }
            }
        }
        let prior = match m {
            4 => {
                if rhy_acf(6) > rhy_acf(4) + 0.25
                    && rhy_acf(3) < 0.25
                    && r_bar_cache[6] > r_bar_cache[4] + 0.05
                {
                    0.02
                } else {
                    0.12
                }
            }
            3 => 0.03,
            2 => -0.24,
            5 | 7 | 9 | 11 => {
                if even_drum_groove
                    || (rhy_acf(m) < 0.25 && (!harm_mod || r_harm_cache[m] < 0.65))
                {
                    -0.14
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        let total_score =
            0.45 * contrast + 0.45 * r_bar - sub_pen - 0.04 * (m as f64).ln() + prior;
        let modal_offset = offset_votes
            .iter()
            .enumerate()
            .max_by_key(|&(_, &cnt)| cnt)
            .map_or(0, |(off, _)| off);
        let best_db_off = offset_downbeat_score
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(modal_offset, |(off, _)| off);
        let slips = path.windows(2).filter(|w| w[1] != (w[0] + 1) % m).count();
        let chosen_offset = if slips == 0
            && offset_downbeat_score[best_db_off] > offset_downbeat_score[modal_offset] + 0.15
        {
            best_db_off
        } else {
            modal_offset
        };
        scores.push((m, chosen_offset, total_score));
    }

    if scores.is_empty() {
        return (4, 0, 0.0);
    }

    scores.sort_by(|a, b| b.2.total_cmp(&a.2));
    let (mut best_m, mut best_off, best_s) = scores[0];
    let second_s = scores.get(1).map_or(best_s - 0.25, |x| x.2);
    let mut meter_conf = ((best_s - second_s) / 0.25).clamp(0.0, 1.0) as f32;
    if !harm_mod
        && (best_m == 3 || best_m == 6)
        && meter_conf < 0.20
        && let Some(&(m4, off4, s4)) = scores.iter().find(|x| x.0 == 4)
        && best_s - s4 < 0.12
    {
        best_m = m4;
        best_off = off4;
        meter_conf = 0.25;
    }

    (best_m as u32, best_off, meter_conf)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;
    use crate::dsp::features::{extract_features, precondition_audio};

    fn run_stage2(channels: Vec<Vec<f32>>, sr: u32, mode: AnalysisMode) -> RhythmAnalysis {
        let cancel = AtomicBool::new(false);
        let pre = precondition_audio(&channels, sr);
        let feat = extract_features(&pre, &cancel).unwrap();
        analyze_rhythm(&pre, &feat, mode, &cancel).unwrap()
    }

    #[test]
    fn rhythm_dnb_174bpm_tracks_174_not_87() {
        let sr = 44_100u32;
        let bpm = 174.0f64;
        let beat_sec = 60.0 / bpm;
        let dur = 16.0;
        let total = (dur * sr as f64).round() as usize;
        let mut sig = vec![0.0f32; total];
        let mut lcg = 0x1122_3344u64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        for (i, s) in sig.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let beat_idx = (t / beat_sec).floor() as usize;
            let in_beat = t - beat_idx as f64 * beat_sec;
            let b = beat_idx % 4;
            let kick = if b == 0 || b == 2 {
                (2.0 * PI * (50.0 + 125.0 * (-in_beat * 65.0).exp()) * in_beat).sin()
                    * (-in_beat * 40.0).exp()
                    * 0.55
            } else {
                0.0
            };
            let snare = if b == 1 || b == 3 {
                (next_noise() * 0.35 + (2.0 * PI * 215.0 * in_beat).sin() * 0.25)
                    * (-in_beat * 34.0).exp()
            } else {
                0.0
            };
            let reese = (2.0 * PI * 55.0 * t).sin() * 0.25;
            *s = (kick + snare + reese).clamp(-0.98, 0.98) as f32;
        }
        let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
        assert_eq!(r.regime, AnalysisRegime::Metered);
        assert!(
            (r.bpm - 174.0).abs() <= 2.5,
            "DnB BPM wrong: got {:.2}",
            r.bpm
        );
        assert_eq!(r.beats_per_bar, 4);
        assert!(
            r.bpm_confidence >= 0.50,
            "DnB bpm_confidence too low: {}",
            r.bpm_confidence
        );
    }

    #[test]
    fn rhythm_phonk_trap_75bpm_does_not_double_to_150() {
        let sr = 44_100u32;
        let bpm = 75.0f64;
        let beat_sec = 60.0 / bpm; // 0.8s
        let dur = 19.2; // 6 bars
        let total = (dur * sr as f64).round() as usize;
        let mut sig = vec![0.0f32; total];
        let mut lcg = 0xDEAD_BEEFu64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let mut hat_hp = 0.0f64;
        let mut prev_n = 0.0f64;
        for (i, s) in sig.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let bar_sec = beat_sec * 4.0;
            let in_bar = t % bar_sec;
            let in_beat_pos = in_bar / beat_sec;

            let kick_times = [0.0, 2.5];
            let mut kick = 0.0;
            for &kt in &kick_times {
                let dt = (in_beat_pos - kt) * beat_sec;
                if dt >= 0.0 && dt < 0.28 {
                    kick += (2.0 * PI * (45.0 + 95.0 * (-dt * 40.0).exp()) * dt).sin()
                        * (-dt * 14.0).exp()
                        * 0.58;
                }
            }

            let dt_snare = (in_beat_pos - 2.0) * beat_sec;
            let snare = if dt_snare >= 0.0 && dt_snare < 0.15 {
                (next_noise() * 0.25 + (2.0 * PI * 190.0 * dt_snare).sin() * 0.22)
                    * (-dt_snare * 30.0).exp()
            } else {
                0.0
            };

            let sub16 = t % (beat_sec * 0.25);
            let n_raw = next_noise();
            hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
            prev_n = n_raw;
            let hat = hat_hp * (-sub16 * 120.0).exp() * 0.22;

            *s = (kick + snare + hat).clamp(-0.98, 0.98) as f32;
        }
        let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
        assert_eq!(r.regime, AnalysisRegime::Metered);
        assert!(
            (r.bpm - 75.0).abs() <= 2.0,
            "Phonk/Trap 75 BPM doubled or drifted: got {:.2} (bpm_conf={:.3}, bpb={}, beats={})",
            r.bpm, r.bpm_confidence, r.beats_per_bar, r.beat_times.len()
        );
    }

    fn synth_meter_track(
        sr: u32,
        bpm: f64,
        meter: usize,
        offset: usize,
        bars: usize,
    ) -> Vec<f32> {
        let beat_sec = 60.0 / bpm;
        let total_beats = offset + bars * meter + 1;
        let total = (total_beats as f64 * beat_sec * sr as f64).round() as usize;
        let chords: [[f64; 3]; 3] = [
            [220.0, 261.63, 329.63],
            [174.61, 220.0, 261.63],
            [196.00, 246.94, 293.66],
        ];
        let mut out = vec![0.0f32; total];
        for (i, s) in out.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat_sec).floor() as usize;
            let in_beat = t - b_idx as f64 * beat_sec;
            let (bar_idx, phase) = if b_idx >= offset {
                let adj = b_idx - offset;
                (adj / meter, adj % meter)
            } else {
                (0, (b_idx + meter - offset) % meter)
            };
            let is_downbeat = b_idx >= offset && phase == 0;
            let is_secondary = meter == 6 && phase == 3;
            let kick_amp = if is_downbeat {
                0.65
            } else if is_secondary {
                0.30
            } else {
                0.15
            };
            let kick_f = if is_downbeat { 55.0 } else { 110.0 };
            let kick = (2.0 * PI * (kick_f + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
                * (-in_beat * 32.0).exp()
                * kick_amp;
            let ch = chords[bar_idx % chords.len()];
            let chord_sig = ((2.0 * PI * ch[0] * t).sin()
                + 0.7 * (2.0 * PI * ch[1] * t).sin()
                + 0.5 * (2.0 * PI * ch[2] * t).sin())
                * 0.14;
            *s = (kick + chord_sig).clamp(-0.98, 0.98) as f32;
        }
        out
    }

    #[test]
    fn rhythm_multi_meter_dbn_odd_and_compound_meters_and_downbeat_offset() {
        let sr = 44_100u32;
        let cases: [(f64, usize, usize, usize); 5] = [
            (120.0, 4, 0, 8),
            (116.0, 3, 1, 10),
            (124.0, 5, 2, 8),
            (132.0, 7, 3, 7),
            (138.0, 6, 0, 8),
        ];
        for (bpm, meter, offset, bars) in cases {
            let sig = synth_meter_track(sr, bpm, meter, offset, bars);
            let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
            assert_eq!(
                r.beats_per_bar, meter as u32,
                "Meter mismatch for {meter} beats/bar (offset={offset}): got {}",
                r.beats_per_bar
            );
            assert_eq!(
                r.downbeat_offset, offset,
                "Downbeat offset mismatch for meter={meter}: got {}, expected {offset}",
                r.downbeat_offset
            );
            assert!(
                r.meter_confidence >= 0.35,
                "Meter confidence too low for meter={meter}: {} (bpm={:.2}, beats={})",
                r.meter_confidence, r.bpm, r.beat_times.len()
            );
        }
    }

    #[test]
    fn rhythm_live_rock_metal_tempo_drift_and_cymbal_wash() {
        let sr = 44_100u32;
        let dur = 16.0f64;
        let total = (dur * sr as f64).round() as usize;

        let mut true_beats = Vec::new();
        let mut t = 0.0f64;
        while t < dur {
            true_beats.push(t);
            let bpm_t = 130.0 + 10.0 * (t / dur);
            t += 60.0 / bpm_t;
        }

        let mut sig = vec![0.0f32; total];
        let mut lcg = 0xFACE_B00Cu64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let mut cym_hp = 0.0f64;
        let mut prev_n = 0.0f64;
        let mut b_ptr = 0usize;
        for (i, s) in sig.iter_mut().enumerate() {
            let cur_t = i as f64 / sr as f64;
            while b_ptr + 1 < true_beats.len() && cur_t >= true_beats[b_ptr + 1] {
                b_ptr += 1;
            }
            let in_beat = (cur_t - true_beats[b_ptr]).max(0.0);
            let kick = (2.0 * PI * (60.0 + 115.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                * (-in_beat * 26.0).exp()
                * 0.55;
            let guitar = ((2.0 * PI * 110.0 * cur_t).sin() + 0.7 * (2.0 * PI * 165.0 * cur_t).sin())
                .tanh()
                * 0.24;
            let n_raw = next_noise();
            cym_hp = 0.65 * (cym_hp + n_raw - prev_n);
            prev_n = n_raw;
            let cymbal = cym_hp * 0.14;
            *s = (kick + guitar + cymbal).clamp(-0.98, 0.98) as f32;
        }

        let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
        assert_ne!(r.regime, AnalysisRegime::BeatlessContinuous);

        let mut errs_ms: Vec<f64> = true_beats[2..true_beats.len() - 2]
            .iter()
            .map(|&tb| {
                r.beat_times
                    .iter()
                    .map(|&eb| (eb - tb).abs() * 1000.0)
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        errs_ms.sort_by(|a, b| a.total_cmp(b));
        let med_err = errs_ms[errs_ms.len() / 2];
        assert!(
            med_err <= 40.0,
            "Median beat tracking error under rock drift too large: {med_err:.2} ms"
        );
    }

    #[test]
    fn rhythm_beatless_ambient_routes_to_beatless_continuous() {
        let sr = 44_100u32;
        let dur = 16.0f64;
        let total = (dur * sr as f64).round() as usize;
        let freqs = [146.83f64, 220.0, 293.66, 329.63];
        let sig: Vec<f32> = (0..total)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let swell = 0.5 + 0.45 * (2.0 * PI * 0.125 * t).sin();
                let mut acc = 0.0;
                for &f in &freqs {
                    acc += (2.0 * PI * f * t).sin() * 0.12;
                }
                (acc * swell) as f32
            })
            .collect();

        for mode in [AnalysisMode::Auto, AnalysisMode::Ambient] {
            let r = run_stage2(vec![sig.clone()], sr, mode);
            assert_eq!(
                r.regime,
                AnalysisRegime::BeatlessContinuous,
                "Ambient swells failed to route to BeatlessContinuous in {mode:?} (bpm={:.2}, bpm_conf={:.3}, beats={})",
                r.bpm, r.bpm_confidence, r.beat_times.len()
            );
            assert!(
                r.bpm_confidence < 0.30,
                "Ambient bpm_confidence too high: {}",
                r.bpm_confidence
            );
            assert!(r.beat_times.windows(2).all(|w| w[1] > w[0]));
            assert!(r.beat_times.iter().all(|t| t.is_finite()));
        }
    }

    #[test]
    fn rhythm_edge_cases_short_3s_clip_silence_and_dc() {
        let sr = 44_100u32;
        let n_short = sr as usize * 3;
        let beat_sec = 0.5;
        let short_120: Vec<f32> = (0..n_short)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let in_beat = t % beat_sec;
                let kick = (2.0 * PI * (55.0 + 110.0 * (-in_beat * 45.0).exp()) * in_beat).sin()
                    * (-in_beat * 28.0).exp()
                    * 0.55;
                let pad = (2.0 * PI * 220.0 * t).sin() * 0.15;
                (kick + pad).clamp(-0.98, 0.98) as f32
            })
            .collect();
        let r_short = run_stage2(vec![short_120], sr, AnalysisMode::Auto);
        assert!(
            (r_short.bpm - 120.0).abs() <= 3.5,
            "Short 3s 120 BPM clip wrong: {:.2}",
            r_short.bpm
        );

        let n_sil = sr as usize * 6;
        let silence_dc = vec![0.4f32; n_sil];
        let r_sil = run_stage2(vec![silence_dc], sr, AnalysisMode::Auto);
        assert_eq!(r_sil.regime, AnalysisRegime::BeatlessContinuous);
        assert_eq!(r_sil.meter_confidence, 0.0);
        assert!(r_sil.bpm.is_finite());
        assert!(r_sil.beat_times.iter().all(|t| t.is_finite()));
    }

    #[test]
    fn rhythm_twostep_dnb_174_and_fast_odd_compound_avoid_quarter_and_third_collapse() {
        let sr = 44_100u32;
        let bpm = 174.0f64;
        let beat_sec = 60.0 / bpm;
        let dur = 16.0f64;
        let total = (dur * sr as f64).round() as usize;
        let mut lcg = 0xBEEF_4321u64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let mut hat_hp = 0.0f64;
        let mut prev_n = 0.0f64;
        let mut dnb = vec![0.0f32; total];
        let chords = [[220.0, 261.63, 329.63], [196.0, 246.94, 293.66], [174.61, 220.0, 261.63], [164.81, 196.0, 246.94]];
        for (i, s) in dnb.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let bar_sec = beat_sec * 4.0;
            let bar_idx = (t / bar_sec).floor() as usize;
            let in_bar_beats = (t % bar_sec) / beat_sec;
            let mut kick = 0.0;
            for &kt in &[0.0f64, 2.5f64] {
                let dt = (in_bar_beats - kt) * beat_sec;
                if dt >= 0.0 && dt < 0.18 {
                    kick += (2.0 * PI * (50.0 + 120.0 * (-dt * 65.0).exp()) * dt).sin()
                        * (-dt * 38.0).exp()
                        * 0.58;
                }
            }
            let mut snare = 0.0;
            for &(st, amp) in &[(1.0f64, 0.50f64), (3.0, 0.50), (1.75, 0.16), (3.75, 0.16)] {
                let dt = (in_bar_beats - st) * beat_sec;
                if dt >= 0.0 && dt < 0.14 {
                    snare += (next_noise() * 0.35 + (2.0 * PI * 210.0 * dt).sin() * 0.25)
                        * (-dt * 32.0).exp()
                        * amp
                        * 2.0;
                }
            }
            let n_raw = next_noise();
            hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
            prev_n = n_raw;
            let in_eighth = t % (beat_sec * 0.5);
            let hat = hat_hp * (-in_eighth * 110.0).exp() * 0.16;
            let ch = chords[bar_idx % 4];
            let reese = ((2.0 * PI * 55.0 * t).sin() * 0.24)
                + ((2.0 * PI * ch[0] * t).sin() + (2.0 * PI * ch[1] * t).sin()) * 0.08;
            *s = (kick + snare + hat + reese).clamp(-0.98, 0.98) as f32;
        }
        let r_dnb = run_stage2(vec![dnb], sr, AnalysisMode::Auto);
        assert_eq!(
            r_dnb.regime,
            AnalysisRegime::Metered,
            "Two-step DnB regime wrong: got {:?} (bpm={:.2}, conf={:.3}, bpb={}, beats={})",
            r_dnb.regime, r_dnb.bpm, r_dnb.bpm_confidence, r_dnb.beats_per_bar, r_dnb.beat_times.len()
        );
        assert!(
            (r_dnb.bpm - 174.0).abs() <= 2.5,
            "Two-step DnB collapsed from 174 BPM: got {:.2} (bpb={})",
            r_dnb.bpm, r_dnb.beats_per_bar
        );
        assert_eq!(r_dnb.beats_per_bar, 4);

        let r_78_fast = run_stage2(vec![synth_meter_track(sr, 180.0, 7, 2, 10)], sr, AnalysisMode::Auto);
        assert_eq!(r_78_fast.regime, AnalysisRegime::Metered);
        assert!(
            (r_78_fast.bpm - 180.0).abs() <= 2.5,
            "Fast 7/8 180 BPM collapsed: got {:.2}",
            r_78_fast.bpm
        );
        assert_eq!(r_78_fast.beats_per_bar, 7);
        assert_eq!(r_78_fast.downbeat_offset, 2);

        let r_68_fast = run_stage2(vec![synth_meter_track(sr, 165.0, 6, 0, 10)], sr, AnalysisMode::Auto);
        assert_eq!(r_68_fast.regime, AnalysisRegime::Metered);
        assert!(
            (r_68_fast.bpm - 165.0).abs() <= 2.5,
            "Fast 6/8 165 BPM collapsed: got {:.2}",
            r_68_fast.bpm
        );
        assert_eq!(r_68_fast.beats_per_bar, 6);
        assert_eq!(r_68_fast.downbeat_offset, 0);

        // Two-step DnB 174 BPM WITHOUT ghost snares or hi-hats + 4-bar chord pad
        let mut dnb_clean = vec![0.0f32; total];
        for (i, s) in dnb_clean.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let bar_sec = beat_sec * 4.0;
            let bar_idx = (t / bar_sec).floor() as usize;
            let in_bar_beats = (t % bar_sec) / beat_sec;
            let mut kick = 0.0;
            for &kt in &[0.0f64, 2.5f64] {
                let dt = (in_bar_beats - kt) * beat_sec;
                if dt >= 0.0 && dt < 0.18 {
                    kick += (2.0 * PI * (50.0 + 120.0 * (-dt * 65.0).exp()) * dt).sin()
                        * (-dt * 38.0).exp()
                        * 0.58;
                }
            }
            let mut snare = 0.0;
            for &st in &[1.0f64, 3.0f64] {
                let dt = (in_bar_beats - st) * beat_sec;
                if dt >= 0.0 && dt < 0.14 {
                    snare += (next_noise() * 0.35 + (2.0 * PI * 210.0 * dt).sin() * 0.25)
                        * (-dt * 32.0).exp();
                }
            }
            let ch = chords[bar_idx % 4];
            let reese = ((2.0 * PI * 55.0 * t).sin() * 0.24)
                + ((2.0 * PI * ch[0] * t).sin() + (2.0 * PI * ch[1] * t).sin()) * 0.08;
            *s = (kick + snare + reese).clamp(-0.98, 0.98) as f32;
        }
        let r_dnb_clean = run_stage2(vec![dnb_clean], sr, AnalysisMode::Auto);
        assert_eq!(r_dnb_clean.regime, AnalysisRegime::Metered);
        assert!(
            (r_dnb_clean.bpm - 174.0).abs() <= 2.5,
            "Clean two-step DnB collapsed from 174 BPM: got {:.2} (bpb={})",
            r_dnb_clean.bpm, r_dnb_clean.beats_per_bar
        );
    }

    #[test]
    fn rhythm_four_four_with_two_bar_chords_does_not_inflate_to_eight_and_7_8_136_holds() {
        let sr = 44_100u32;
        let bpm = 120.0f64;
        let beat_sec = 60.0 / bpm;
        let dur = 16.0f64;
        let total = (dur * sr as f64).round() as usize;
        let mut lcg = 0x1357_2468u64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63]];
        let mut pop = vec![0.0f32; total];
        for (i, s) in pop.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat_sec).floor() as usize;
            let in_beat = t - b_idx as f64 * beat_sec;
            let bar = (b_idx / 4) % 2;
            let phase = b_idx % 4;
            let kick = if phase == 0 || phase == 2 {
                (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                    * (-in_beat * 28.0).exp()
                    * 0.58
            } else {
                0.0
            };
            let snare = if phase == 1 || phase == 3 {
                (next_noise() * 0.30 + (2.0 * PI * 200.0 * in_beat).sin() * 0.22)
                    * (-in_beat * 30.0).exp()
            } else {
                0.0
            };
            let ch = chords[bar];
            let pad = ((2.0 * PI * ch[0] * t).sin()
                + 0.7 * (2.0 * PI * ch[1] * t).sin()
                + 0.5 * (2.0 * PI * ch[2] * t).sin())
                * 0.14;
            *s = (kick + snare + pad).clamp(-0.98, 0.98) as f32;
        }
        let r_pop = run_stage2(vec![pop], sr, AnalysisMode::Auto);
        assert_eq!(r_pop.regime, AnalysisRegime::Metered);
        assert!(
            (r_pop.bpm - 120.0).abs() <= 2.0,
            "4/4 pop BPM drifted: {:.2}",
            r_pop.bpm
        );
        assert_eq!(
            r_pop.beats_per_bar, 4,
            "4/4 with 2-bar alternating chords inflated to {}/4",
            r_pop.beats_per_bar
        );

        let r_78 = run_stage2(vec![synth_meter_track(sr, 136.0, 7, 2, 9)], sr, AnalysisMode::Auto);
        assert_eq!(r_78.regime, AnalysisRegime::Metered);
        assert!(
            (r_78.bpm - 136.0).abs() <= 2.5,
            "7/8 136 BPM wrong: {:.2}",
            r_78.bpm
        );
        assert_eq!(r_78.beats_per_bar, 7);
        assert_eq!(r_78.downbeat_offset, 2);

        // 6/8 at 138 BPM with 2-bar alternating chords (must stay 6, not inflate to 12)
        let beat68 = 60.0 / 138.0;
        let tot68 = (beat68 * 6.0 * 10.0 * sr as f64).round() as usize;
        let mut sig68 = vec![0.0f32; tot68];
        for (i, s) in sig68.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat68).floor() as usize;
            let in_beat = t - b_idx as f64 * beat68;
            let bar = (b_idx / 6) % 2;
            let phase = b_idx % 6;
            let amp = if phase == 0 {
                0.65
            } else if phase == 3 {
                0.32
            } else {
                0.15
            };
            let kf = if phase == 0 { 55.0 } else { 110.0 };
            let kick = (2.0 * PI * (kf + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
                * (-in_beat * 32.0).exp()
                * amp;
            let ch = chords[bar];
            let pad = ((2.0 * PI * ch[0] * t).sin()
                + 0.7 * (2.0 * PI * ch[1] * t).sin()
                + 0.5 * (2.0 * PI * ch[2] * t).sin())
                * 0.14;
            *s = (kick + pad).clamp(-0.98, 0.98) as f32;
        }
        let r_68 = run_stage2(vec![sig68], sr, AnalysisMode::Auto);
        assert_eq!(r_68.regime, AnalysisRegime::Metered);
        assert_eq!(
            r_68.beats_per_bar, 6,
            "6/8 with 2-bar alternating chords inflated to {}/8 (bpm={:.2}, m_conf={:.3}, beats={}, offset={})",
            r_68.beats_per_bar, r_68.bpm, r_68.meter_confidence, r_68.beat_times.len(), r_68.downbeat_offset
        );
    }

    #[test]
    fn rhythm_slow_ballad_62bpm_is_metered_and_cosine_ambient_pad_is_beatless_in_auto() {
        let sr = 44_100u32;

        // 1. Clear 62 BPM drum+piano ballad (kick [0, 2], snare [1, 3], piano chords)
        let bpm = 62.0f64;
        let beat_sec = 60.0 / bpm;
        let dur = 24.0f64;
        let total = (dur * sr as f64).round() as usize;
        let mut lcg = 0xAAAA_5555u64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let chords = [
            [261.63, 329.63, 392.00],
            [220.00, 261.63, 329.63],
            [174.61, 220.00, 261.63],
            [196.00, 246.94, 293.66],
        ];
        let mut ballad = vec![0.0f32; total];
        for (i, s) in ballad.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat_sec).floor() as usize;
            let in_beat = t - b_idx as f64 * beat_sec;
            let bar = (b_idx / 4) % 4;
            let phase = b_idx % 4;
            let kick = if phase == 0 || phase == 2 {
                (2.0 * PI * (52.0 + 95.0 * (-in_beat * 42.0).exp()) * in_beat).sin()
                    * (-in_beat * 22.0).exp()
                    * 0.56
            } else {
                0.0
            };
            let snare = if phase == 1 || phase == 3 {
                (next_noise() * 0.28 + (2.0 * PI * 195.0 * in_beat).sin() * 0.22)
                    * (-in_beat * 26.0).exp()
            } else {
                0.0
            };
            let pno_env = (-in_beat * 2.5).exp();
            let ch = chords[bar];
            let pno = ((2.0 * PI * ch[0] * t).sin()
                + 0.7 * (2.0 * PI * ch[1] * t).sin()
                + 0.5 * (2.0 * PI * ch[2] * t).sin())
                * 0.14
                * pno_env;
            *s = (kick + snare + pno).clamp(-0.98, 0.98) as f32;
        }
        let r_ballad = run_stage2(vec![ballad], sr, AnalysisMode::Auto);
        assert_eq!(
            r_ballad.regime,
            AnalysisRegime::Metered,
            "62 BPM slow ballad misrouted (bpm={:.2}, conf={:.3}, bpb={})",
            r_ballad.bpm, r_ballad.bpm_confidence, r_ballad.beats_per_bar
        );
        assert!((r_ballad.bpm - 62.0).abs() <= 2.0);
        assert_eq!(r_ballad.beats_per_bar, 4);

        // 2. Smooth cosine-crossfaded pure-sine ambient pad (4.0s and 5.3s periods)
        for period_sec in [4.0f64, 5.3f64] {
            let n_amb = sr as usize * 18;
            let c0 = [174.61f64, 220.00, 261.63, 329.63];
            let c1 = [196.00f64, 246.94, 293.66, 392.00];
            let pad: Vec<f32> = (0..n_amb)
                .map(|i| {
                    let t = i as f64 / sr as f64;
                    let w1 = 0.5 - 0.5 * (2.0 * PI * t / period_sec).cos();
                    let w0 = 1.0 - w1;
                    let mut s0 = 0.0;
                    let mut s1 = 0.0;
                    for k in 0..4 {
                        s0 += (2.0 * PI * c0[k] * t).sin() * 0.10;
                        s1 += (2.0 * PI * c1[k] * t).sin() * 0.10;
                    }
                    (w0 * s0 + w1 * s1) as f32
                })
                .collect();
            let r_pad = run_stage2(vec![pad], sr, AnalysisMode::Auto);
            assert_eq!(
                r_pad.regime,
                AnalysisRegime::BeatlessContinuous,
                "Cosine ambient pad ({period_sec}s) misrouted in Auto (bpm={:.2}, conf={:.3})",
                r_pad.bpm, r_pad.bpm_confidence
            );
            assert!(r_pad.bpm_confidence < 0.26);
        }
    }

    #[test]
    fn rhythm_phonk_trap_and_dnb_continuous_sweeps() {
        let sr = 44_100u32;
        for bpm in [72.0f64, 75.0, 80.0, 83.0, 85.0, 90.0] {
            let beat_sec = 60.0 / bpm;
            let total = (beat_sec * 24.0 * sr as f64).round() as usize;
            let mut sig = vec![0.0f32; total];
            let mut lcg = 0xDEAD_BEEFu64;
            let mut next_noise = || -> f64 {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
            };
            let mut hat_hp = 0.0f64;
            let mut prev_n = 0.0f64;
            for (i, s) in sig.iter_mut().enumerate() {
                let t = i as f64 / sr as f64;
                let in_beat_pos = (t % (beat_sec * 4.0)) / beat_sec;
                let mut kick = 0.0;
                for &kt in &[0.0, 2.5] {
                    let dt = (in_beat_pos - kt) * beat_sec;
                    if dt >= 0.0 && dt < 0.28 {
                        kick += (2.0 * PI * (45.0 + 95.0 * (-dt * 40.0).exp()) * dt).sin()
                            * (-dt * 14.0).exp()
                            * 0.58;
                    }
                }
                let dt_snare = (in_beat_pos - 2.0) * beat_sec;
                let snare = if dt_snare >= 0.0 && dt_snare < 0.15 {
                    (next_noise() * 0.25 + (2.0 * PI * 190.0 * dt_snare).sin() * 0.22)
                        * (-dt_snare * 30.0).exp()
                } else {
                    0.0
                };
                let sub16 = t % (beat_sec * 0.25);
                let n_raw = next_noise();
                hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
                prev_n = n_raw;
                let hat = hat_hp * (-sub16 * 120.0).exp() * 0.22;
                *s = (kick + snare + hat).clamp(-0.98, 0.98) as f32;
            }
            let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
            assert_eq!(r.regime, AnalysisRegime::Metered);
            assert!(
                (r.bpm - bpm).abs() <= 2.0,
                "Phonk {bpm} BPM sweep failed: got {:.2}",
                r.bpm
            );
            assert_eq!(r.beats_per_bar, 4);
        }

        let chords = [
            [220.0, 261.63, 329.63],
            [196.0, 246.94, 293.66],
            [174.61, 220.0, 261.63],
            [164.81, 196.0, 246.94],
        ];
        for bpm in [160.0f64, 164.0, 166.0, 170.0, 174.0, 178.0] {
            let beat_sec = 60.0 / bpm;
            let total = (16.0 * sr as f64).round() as usize;
            let mut dnb = vec![0.0f32; total];
            let mut lcg = 0xBEEF_4321u64;
            let mut next_noise = || -> f64 {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
            };
            let mut hat_hp = 0.0f64;
            let mut prev_n = 0.0f64;
            for (i, s) in dnb.iter_mut().enumerate() {
                let t = i as f64 / sr as f64;
                let bar_sec = beat_sec * 4.0;
                let bar_idx = (t / bar_sec).floor() as usize;
                let in_bar_beats = (t % bar_sec) / beat_sec;
                let mut kick = 0.0;
                for &kt in &[0.0f64, 2.5f64] {
                    let dt = (in_bar_beats - kt) * beat_sec;
                    if dt >= 0.0 && dt < 0.18 {
                        kick += (2.0 * PI * (50.0 + 120.0 * (-dt * 65.0).exp()) * dt).sin()
                            * (-dt * 38.0).exp()
                            * 0.58;
                    }
                }
                let mut snare = 0.0;
                for &(st, amp) in &[(1.0f64, 0.50f64), (3.0, 0.50), (1.75, 0.16), (3.75, 0.16)] {
                    let dt = (in_bar_beats - st) * beat_sec;
                    if dt >= 0.0 && dt < 0.14 {
                        snare += (next_noise() * 0.35 + (2.0 * PI * 210.0 * dt).sin() * 0.25)
                            * (-dt * 32.0).exp()
                            * amp
                            * 2.0;
                    }
                }
                let n_raw = next_noise();
                hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
                prev_n = n_raw;
                let hat = hat_hp * (-(t % (beat_sec * 0.5)) * 110.0).exp() * 0.16;
                let ch = chords[bar_idx % 4];
                let reese = (2.0 * PI * 55.0 * t).sin() * 0.34
                    + ((2.0 * PI * ch[0] * t).sin() + (2.0 * PI * ch[1] * t).sin()) * 0.08;
                *s = (kick + snare + hat + reese).clamp(-0.98, 0.98) as f32;
            }
            let r = run_stage2(vec![dnb], sr, AnalysisMode::Auto);
            assert_eq!(r.regime, AnalysisRegime::Metered);
            assert!(
                (r.bpm - bpm).abs() <= 2.5,
                "DnB {bpm} BPM sweep failed: got {:.2}",
                r.bpm
            );
            assert_eq!(r.beats_per_bar, 4);
            assert_eq!(r.downbeat_offset, 0);
        }
    }

    #[test]
    fn rhythm_meter_sweeps_2bar_uniform_compound_odd_and_192khz() {
        let sr = 44_100u32;
        let chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63]];
        let synth_2bar_pop = |sample_rate: u32, bpm: f64| -> Vec<f32> {
            let beat_sec = 60.0 / bpm;
            let total = (16.0 * sample_rate as f64).round() as usize;
            let mut lcg = 0x1357_2468u64;
            let mut next_noise = || -> f64 {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
            };
            let mut pop = vec![0.0f32; total];
            for (i, s) in pop.iter_mut().enumerate() {
                let t = i as f64 / sample_rate as f64;
                let b_idx = (t / beat_sec).floor() as usize;
                let in_beat = t - b_idx as f64 * beat_sec;
                let bar = (b_idx / 4) % 2;
                let phase = b_idx % 4;
                let kick = if phase == 0 || phase == 2 {
                    (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                        * (-in_beat * 28.0).exp()
                        * 0.58
                } else {
                    0.0
                };
                let snare = if phase == 1 || phase == 3 {
                    (next_noise() * 0.30 + (2.0 * PI * 200.0 * in_beat).sin() * 0.22)
                        * (-in_beat * 30.0).exp()
                } else {
                    0.0
                };
                let ch = chords[bar];
                let pad = ((2.0 * PI * ch[0] * t).sin()
                    + 0.7 * (2.0 * PI * ch[1] * t).sin()
                    + 0.5 * (2.0 * PI * ch[2] * t).sin())
                    * 0.14;
                *s = (kick + snare + pad).clamp(-0.98, 0.98) as f32;
            }
            pop
        };

        for bpm in [105.0f64, 115.0, 125.0, 128.0, 132.0, 138.0] {
            let r = run_stage2(vec![synth_2bar_pop(sr, bpm)], sr, AnalysisMode::Auto);
            assert_eq!(r.regime, AnalysisRegime::Metered);
            assert_eq!(r.beats_per_bar, 4, "4/4 2-bar pop failed at {bpm} BPM: got {}", r.beats_per_bar);
        }

        let r_192 = run_stage2(vec![synth_2bar_pop(192_000, 120.0)], 192_000, AnalysisMode::Auto);
        assert_eq!(r_192.regime, AnalysisRegime::Metered);
        assert!((r_192.bpm - 120.0).abs() <= 2.0);
        assert_eq!(r_192.beats_per_bar, 4);

        let uniform_total = (14.0 * sr as f64).round() as usize;
        let uniform: Vec<f32> = (0..uniform_total)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let in_beat = t % 0.5;
                let kick = (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                    * (-in_beat * 28.0).exp()
                    * 0.60;
                let pad = (2.0 * PI * 220.0 * t).sin() * 0.12;
                (kick + pad).clamp(-0.98, 0.98) as f32
            })
            .collect();
        let r_uni = run_stage2(vec![uniform], sr, AnalysisMode::Auto);
        assert_eq!(r_uni.regime, AnalysisRegime::Metered);
        assert_eq!(r_uni.beats_per_bar, 4);

        for bpm68 in [138.0f64, 165.0] {
            let beat68 = 60.0 / bpm68;
            let tot68 = (beat68 * 6.0 * 10.0 * sr as f64).round() as usize;
            let mut lcg = 0x9988_7766u64;
            let mut next_noise = || -> f64 {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
            };
            let mut hat_hp = 0.0f64;
            let mut prev_n = 0.0f64;
            let mut sig68 = vec![0.0f32; tot68];
            for (i, s) in sig68.iter_mut().enumerate() {
                let t = i as f64 / sr as f64;
                let b_idx = (t / beat68).floor() as usize;
                let in_beat = t - b_idx as f64 * beat68;
                let bar = (b_idx / 6) % 2;
                let phase = b_idx % 6;
                let kick = if phase == 0 {
                    (2.0 * PI * (55.0 + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
                        * (-in_beat * 32.0).exp()
                        * 0.65
                } else {
                    0.0
                };
                let snare = if phase == 3 {
                    (next_noise() * 0.25 + (2.0 * PI * 195.0 * in_beat).sin() * 0.20)
                        * (-in_beat * 30.0).exp()
                } else {
                    0.0
                };
                let n_raw = next_noise();
                hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
                prev_n = n_raw;
                let hat = hat_hp * (-in_beat * 95.0).exp() * 0.14;
                let ch = chords[bar];
                let pad = ((2.0 * PI * ch[0] * t).sin() + 0.7 * (2.0 * PI * ch[1] * t).sin()) * 0.14;
                *s = (kick + snare + hat + pad).clamp(-0.98, 0.98) as f32;
            }
            let r_68 = run_stage2(vec![sig68], sr, AnalysisMode::Auto);
            assert_eq!(r_68.regime, AnalysisRegime::Metered);
            assert_eq!(r_68.beats_per_bar, 6, "6/8+snare+hats failed at {bpm68} BPM: got {}", r_68.beats_per_bar);
            assert_eq!(r_68.downbeat_offset, 0);
        }

        let r_11 = run_stage2(vec![synth_meter_track(sr, 154.0, 11, 3, 6)], sr, AnalysisMode::Auto);
        assert_eq!(r_11.regime, AnalysisRegime::Metered);
        assert!((r_11.bpm - 154.0).abs() <= 2.5, "11/8 154 BPM halved: got {:.2}", r_11.bpm);
        assert_eq!(r_11.beats_per_bar, 11);
        assert_eq!(r_11.downbeat_offset, 3);
    }

    #[test]
    fn rhythm_slow_ballad_sweep_and_beatless_ambient_variants() {
        let sr = 44_100u32;
        let chords = [
            [261.63, 329.63, 392.00],
            [220.00, 261.63, 329.63],
            [174.61, 220.00, 261.63],
            [196.00, 246.94, 293.66],
        ];
        for bpm in [52.0f64, 54.0, 56.0, 57.5, 59.0, 62.0, 66.0] {
            let beat_sec = 60.0 / bpm;
            let dur = if bpm < 55.0 { 26.0 } else { 24.0 };
            let total = (dur * sr as f64).round() as usize;
            let mut lcg = 0xAAAA_5555u64;
            let mut next_noise = || -> f64 {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
            };
            let mut ballad = vec![0.0f32; total];
            for (i, s) in ballad.iter_mut().enumerate() {
                let t = i as f64 / sr as f64;
                let b_idx = (t / beat_sec).floor() as usize;
                let in_beat = t - b_idx as f64 * beat_sec;
                let bar = (b_idx / 4) % 4;
                let phase = b_idx % 4;
                let kick = if phase == 0 || phase == 2 {
                    (2.0 * PI * (52.0 + 95.0 * (-in_beat * 42.0).exp()) * in_beat).sin()
                        * (-in_beat * 22.0).exp()
                        * 0.56
                } else {
                    0.0
                };
                let snare = if phase == 1 || phase == 3 {
                    (next_noise() * 0.28 + (2.0 * PI * 195.0 * in_beat).sin() * 0.22)
                        * (-in_beat * 26.0).exp()
                } else {
                    0.0
                };
                let ch = chords[bar];
                let pno = ((2.0 * PI * ch[0] * t).sin()
                    + 0.7 * (2.0 * PI * ch[1] * t).sin()
                    + 0.5 * (2.0 * PI * ch[2] * t).sin())
                    * 0.14
                    * (-in_beat * 2.5).exp();
                *s = (kick + snare + pno).clamp(-0.98, 0.98) as f32;
            }
            let r = run_stage2(vec![ballad], sr, AnalysisMode::Auto);
            assert_eq!(
                r.regime,
                AnalysisRegime::Metered,
                "Slow ballad {bpm} BPM cliffed: conf={:.3}",
                r.bpm_confidence
            );
            assert!((r.bpm - bpm).abs() <= 2.0);
            assert_eq!(r.beats_per_bar, 4);
        }

        let n_amb = sr as usize * 16;
        let drone: Vec<f32> = (0..n_amb)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let swell = 0.5 + 0.45 * (2.0 * PI * 0.15 * t).sin();
                ((2.0 * PI * 55.0 * t).sin() * 0.35 * swell) as f32
            })
            .collect();
        let r_drone = run_stage2(vec![drone], sr, AnalysisMode::Auto);
        assert_eq!(r_drone.regime, AnalysisRegime::BeatlessContinuous);
        assert!(r_drone.bpm_confidence < 0.26);

        let mut lcg = 0x1234_5678u64;
        let mut lp = 0.0f64;
        let ocean: Vec<f32> = (0..n_amb)
            .map(|i| {
                let t = i as f64 / sr as f64;
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let n_raw = ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0;
                lp = 0.96 * lp + 0.04 * n_raw;
                let swell = 0.45 + 0.40 * (2.0 * PI * 0.12 * t).sin();
                (lp * swell * 0.5) as f32
            })
            .collect();
        let r_ocean = run_stage2(vec![ocean], sr, AnalysisMode::Auto);
        assert_eq!(r_ocean.regime, AnalysisRegime::BeatlessContinuous);
        assert!(r_ocean.bpm_confidence < 0.26);
    }
}

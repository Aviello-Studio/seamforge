mod agreement;
mod beat_features;
mod beats;
mod meter;
mod onset;
mod tempo;
#[cfg(test)]
mod tests;
mod types;

use std::sync::atomic::AtomicBool;

use self::agreement::compute_ibi_cv;
use self::beat_features::build_beat_features;
use self::beats::{
    MultiTrackerSelection, RhythmTrackCtx, refine_beat_times, run_multi_odf_trackers,
    track_beats_dp_adaptive,
};
use self::meter::detect_meter_dbn;
use self::onset::{build_normalized_odfs, compute_meter_low_envelope, compute_onset_crispness};
use self::tempo::{beat_physical_impulse_score, estimate_tempo_octave_aware};
pub(crate) use self::types::{BeatFeature, RhythmAnalysis};
use self::types::{build_uniform_markers, smoothstep, times_to_frames};
use crate::dsp::features::{ExtractedFeatures, PreconditionedAudio};
use crate::dsp::math::check_cancelled;
use crate::dsp::types::{AnalysisMode, AnalysisRegime, SILENCE_FLOOR_DB};
use crate::error::AppError;

fn classify_rhythm_regime(
    ctx: &RhythmTrackCtx<'_>,
    sel: &mut MultiTrackerSelection,
) -> (AnalysisRegime, f32) {
    let any_amp_odf_active = ctx.odfs.any_amp_active();
    let (phys_score, crest_score) = beat_physical_impulse_score(
        &ctx.odfs.mel_int,
        &ctx.odfs.low_int,
        &ctx.feat.frames,
        &sel.beat_frames,
        ctx.fps,
    );
    let g_phys = if !any_amp_odf_active {
        0.0
    } else {
        let (lo_s, span_s, lo_c, span_c) =
            if matches!(ctx.mode, AnalysisMode::Auto | AnalysisMode::Ambient) {
                (0.30, 0.38, 5.5, 9.0)
            } else {
                (0.12, 0.28, 3.0, 6.0)
            };
        let g_beat = smoothstep((phys_score - lo_s) / span_s);
        let g_crest = smoothstep((crest_score - lo_c) / span_c);
        (g_beat * g_crest).clamp(0.0, 1.0)
    };

    let base_conf = if sel.active_tracker_count <= 1 {
        0.35 * ctx.tempo.conf_peak
    } else {
        0.55 * sel.conf_agree + 0.45 * ctx.tempo.conf_peak
    };
    let bpm_confidence = (base_conf * (0.12 + 0.88 * g_phys)).clamp(0.0, 1.0) as f32;

    let ibi_cv = compute_ibi_cv(&sel.beat_times);
    let rubato_cv_thresh = 0.085_f64.max(0.9 / ctx.tempo.period_frames.max(1.0));
    let (thresh_beat, thresh_rubato) = match ctx.mode {
        AnalysisMode::Auto => (0.50f32, 0.26f32),
        AnalysisMode::Rhythmic => (0.36f32, 0.18f32),
        AnalysisMode::Vocal => (0.38f32, 0.24f32),
        AnalysisMode::Ambient => (0.74f32, 0.50f32),
    };
    let fwd_hops = if ctx.mode == AnalysisMode::Vocal {
        2usize
    } else {
        4usize
    };

    let regime = if sel.active_tracker_count == 0
        || ctx.tempo.conf_peak < 0.15
        || bpm_confidence < thresh_rubato
        || sel.beat_frames.len() < 4
    {
        if ctx.mode != AnalysisMode::Ambient && sel.active_tracker_count > 0 && any_amp_odf_active {
            let rubato_bf = track_beats_dp_adaptive(
                &ctx.odfs.onset_flux,
                ctx.frame_rms,
                ctx.tempo.period_frames,
                3.0,
            );
            let (r_phys, r_crest) = if rubato_bf == sel.beat_frames {
                (phys_score, crest_score)
            } else {
                beat_physical_impulse_score(
                    &ctx.odfs.mel_int,
                    &ctx.odfs.low_int,
                    &ctx.feat.frames,
                    &rubato_bf,
                    ctx.fps,
                )
            };
            let onset_crispness = compute_onset_crispness(&ctx.feat.odf_mel_raw);
            if rubato_bf.len() >= 4 && r_phys >= 0.42 && r_crest >= 7.0 && onset_crispness >= 5.0 {
                sel.beat_frames = rubato_bf;
                sel.beat_times = refine_beat_times(ctx.pre, ctx.feat, &sel.beat_frames, fwd_hops);
                AnalysisRegime::ElasticRubato
            } else {
                AnalysisRegime::BeatlessContinuous
            }
        } else {
            AnalysisRegime::BeatlessContinuous
        }
    } else if bpm_confidence < thresh_beat || ibi_cv > rubato_cv_thresh {
        if ibi_cv > rubato_cv_thresh {
            sel.beat_frames = track_beats_dp_adaptive(
                &ctx.odfs.onset_flux,
                ctx.frame_rms,
                ctx.tempo.period_frames,
                3.5,
            );
            sel.beat_times = refine_beat_times(ctx.pre, ctx.feat, &sel.beat_frames, fwd_hops);
        }
        AnalysisRegime::ElasticRubato
    } else {
        AnalysisRegime::Metered
    };

    (regime, bpm_confidence)
}

pub(crate) fn analyze_rhythm(
    pre: &PreconditionedAudio,
    feat: &ExtractedFeatures,
    mode: AnalysisMode,
    cancel: &AtomicBool,
) -> Result<RhythmAnalysis, AppError> {
    check_cancelled(cancel)?;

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

    let odfs = build_normalized_odfs(feat, half_win, atk_win);

    if peak_rms_db < SILENCE_FLOOR_DB {
        let beat_times = build_uniform_markers(duration);
        let beat_frames = times_to_frames(&beat_times, fps, n);
        let beat_features = build_beat_features(&feat.frames, &odfs.onset_flux, &beat_frames, fps);
        return Ok(RhythmAnalysis {
            bpm: 120.0,
            bpm_confidence: 0.0,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.0,
            regime: AnalysisRegime::BeatlessContinuous,
            beat_times,
            onset_flux: odfs.onset_flux,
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

    let tempo = estimate_tempo_octave_aware(&odfs.as_bank(), has_real_sub_track, fps, beat_rad);
    let frame_rms: Vec<f32> = feat.frames.iter().map(|f| f.rms_db).collect();
    let track_ctx = RhythmTrackCtx {
        pre,
        feat,
        odfs: &odfs,
        frame_rms: &frame_rms,
        tempo: &tempo,
        fps,
        mode,
    };

    let mut sel = run_multi_odf_trackers(&track_ctx, has_real_sub_track, beat_rad, cancel)?;
    let (regime, bpm_confidence) = classify_rhythm_regime(&track_ctx, &mut sel);

    if regime == AnalysisRegime::BeatlessContinuous {
        if sel.beat_times.len() < 4 {
            sel.beat_times = build_uniform_markers(duration);
            sel.beat_frames = times_to_frames(&sel.beat_times, fps, n);
        }
        let beat_features =
            build_beat_features(&feat.frames, &odfs.onset_flux, &sel.beat_frames, fps);
        return Ok(RhythmAnalysis {
            bpm: tempo.bpm,
            bpm_confidence,
            beats_per_bar: 4,
            downbeat_offset: 0,
            meter_confidence: 0.0,
            regime,
            beat_times: sel.beat_times,
            onset_flux: odfs.onset_flux,
            beat_features,
        });
    }

    let beat_features = build_beat_features(&feat.frames, &odfs.onset_flux, &sel.beat_frames, fps);
    let meter_low = compute_meter_low_envelope(&feat.frames, &odfs.low, atk_win);
    let meter = detect_meter_dbn(
        &beat_features,
        &sel.beat_frames,
        &meter_low,
        &odfs.drum,
        &odfs.onset_flux,
        fps,
    );

    Ok(RhythmAnalysis {
        bpm: tempo.bpm,
        bpm_confidence,
        beats_per_bar: meter.beats_per_bar,
        downbeat_offset: meter.downbeat_offset,
        meter_confidence: meter.confidence,
        regime,
        beat_times: sel.beat_times,
        onset_flux: odfs.onset_flux,
        beat_features,
    })
}

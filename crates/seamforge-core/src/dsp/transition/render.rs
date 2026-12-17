use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

use super::align::{OnsetAlignSpec, align_entry_b_to_onsets};
use super::filters::{
    blend_end_into_post_b, blend_start_from_dry_a, concatenate_segments, extract_slice,
    match_channel_count, resample_channels,
};
use super::styles::mix_overlap;
use super::{
    TransitionPreviewData, TransitionRenderParams, build_preview_curves,
    resolve_speed_ratio_octave_aware,
};
use crate::dsp::cache::TrackAnalysisCache;
use crate::dsp::loudness::{apply_soft_limiter, compute_loudness_match_gain, integrated_lufs};
use crate::dsp::math::check_cancelled;
use crate::dsp::stretch::{time_stretch_pitch_shift, time_stretch_tempo_ramp};
use crate::dsp::types::RenderedLoop;
use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};

const LIMITER_CEILING_DBTP: f32 = -1.0;
const MAX_LOUDNESS_SHIFT_DB: f32 = 9.0;
const MIN_PITCH_SHIFT: i8 = -12;
const MAX_PITCH_SHIFT: i8 = 12;
const VOCODER_SPLICE_SEC: f64 = 0.012;

pub fn render_transition(
    track_a: &AudioData,
    track_b: &AudioData,
    params: &TransitionRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, TransitionPreviewData), AppError> {
    let mut cache_a = TrackAnalysisCache::default();
    let mut cache_b = TrackAnalysisCache::default();
    render_transition_with_cache(track_a, track_b, params, &mut cache_a, &mut cache_b, cancel)
}

pub fn render_transition_with_cache(
    track_a: &AudioData,
    track_b: &AudioData,
    params: &TransitionRenderParams,
    cache_a: &mut TrackAnalysisCache,
    cache_b: &mut TrackAnalysisCache,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, TransitionPreviewData), AppError> {
    let frames_a = validate_audio(track_a)?;
    let _frames_b_raw = validate_audio(track_b)?;
    validate_params(params)?;
    check_cancelled(cancel)?;

    let sr = track_a.sample_rate;
    let target_ch = track_a.channels.len().max(track_b.channels.len());
    let ch_a = match_channel_count(&track_a.channels, target_ch);
    let ch_b_raw = match_channel_count(&track_b.channels, target_ch);
    let ch_b: Cow<'_, [Vec<f32>]> = if track_b.sample_rate != sr {
        Cow::Owned(resample_channels(
            &ch_b_raw,
            track_b.sample_rate,
            sr,
            cancel,
        )?)
    } else {
        ch_b_raw
    };
    let frames_b = ch_b.first().map_or(0, Vec::len);
    if frames_b == 0 {
        return Err(AppError::NoAudioLoaded);
    }

    let (lufs_a, lufs_b) = resolve_pair_lufs(&ch_a, &ch_b, sr, target_ch, cache_a, cache_b);
    let gain_b =
        compute_loudness_match_gain(lufs_b, lufs_a, MAX_LOUDNESS_SHIFT_DB, MAX_LOUDNESS_SHIFT_DB);
    let loudness_gain_b_db = if gain_b > 1e-6 {
        20.0 * gain_b.log10()
    } else {
        0.0
    };

    let (speed_ratio_b, use_ramp) = resolve_render_tempo(params);
    let exit_a_frame =
        ((params.exit_a_sec.max(0.0) * sr as f64).round() as usize).min(frames_a.saturating_sub(1));
    let raw_entry_b_frame = ((params.entry_b_sec.max(0.0) * sr as f64).round() as usize)
        .min(frames_b.saturating_sub(1));

    // Sub-beat onset micro-alignment (±36 ms): eliminates kick/transient flamming caused by
    // beat-tracker hop quantization while leaving beatless/ambient tracks untouched.
    let entry_b_frame = align_entry_b_to_onsets(&OnsetAlignSpec {
        ch_a: &ch_a,
        ch_b: &ch_b,
        exit_a_frame,
        entry_b_frame: raw_entry_b_frame,
        overlap_sec: params.overlap_sec,
        sr,
        speed_ratio_b,
        use_ramp,
    });

    let (ov_a_frames, ov_b_frames) = compute_overlap_spans(
        frames_a - exit_a_frame,
        frames_b - entry_b_frame,
        params.overlap_sec,
        sr,
        speed_ratio_b,
        use_ramp,
    );

    let slice_a = extract_slice(&ch_a, exit_a_frame, exit_a_frame + ov_a_frames, 1.0);
    let slice_b = extract_slice(&ch_b, entry_b_frame, entry_b_frame + ov_b_frames, gain_b);
    let pitch_st = params.pitch_shift_b as f64;

    let warped = warp_overlap_slices(
        slice_a,
        slice_b,
        sr,
        speed_ratio_b,
        use_ramp,
        pitch_st,
        cancel,
    )?;

    let mut mixed_overlap =
        mix_overlap(&warped.a, &warped.b, sr, params.style, params.bpm_a, cancel)?;
    let overlap_out_frames = mixed_overlap.first().map_or(0, Vec::len);

    // When Track A's overlap was time-stretched, crossfade its opening edge against dry Track A
    // continuation so the splice at `exit_a_frame` stays click-free.
    if use_ramp {
        let splice_in = overlap_out_frames
            .min(frames_a.saturating_sub(exit_a_frame))
            .min((VOCODER_SPLICE_SEC * sr as f64).round() as usize);
        blend_start_from_dry_a(&mut mixed_overlap, &ch_a, exit_a_frame, splice_in);
    }

    let post_b_start = (entry_b_frame + ov_b_frames).min(frames_b);
    let post_b_speed = if use_ramp { 1.0 } else { speed_ratio_b };
    let b_warped = use_ramp || (speed_ratio_b - 1.0).abs() > 1e-3 || pitch_st.abs() > 1e-3;
    let post_spec = PostBSpec {
        start: post_b_start,
        end: frames_b,
        gain_b,
        sr,
        speed: post_b_speed,
        pitch_st,
        b_warped,
        overlap_out_frames,
    };
    let (post_b, post_b_preroll) = prepare_post_b(&ch_b, &post_spec, cancel)?;

    if post_b_preroll > 0 {
        blend_end_into_post_b(&mut mixed_overlap, &post_b, post_b_preroll);
    }

    let mut combined =
        concatenate_segments(&ch_a, exit_a_frame, &mixed_overlap, &post_b, post_b_preroll);
    apply_soft_limiter(&mut combined, sr, LIMITER_CEILING_DBTP);

    let total_frames = combined.first().map_or(0, Vec::len);
    let transition_start_sec = exit_a_frame as f64 / sr as f64;
    let transition_end_sec = (exit_a_frame + overlap_out_frames) as f64 / sr as f64;
    let total_duration_sec = total_frames as f64 / sr as f64;

    let curves = build_preview_curves(params.style);
    let rendered = RenderedLoop {
        channels: combined,
        sample_rate: sr,
        duration: total_duration_sec,
        source_start_sec: 0.0,
        source_end_sec: total_duration_sec,
        fade_samples: 0,
    };
    let preview = TransitionPreviewData {
        curve_a_low: curves.curve_a_low,
        curve_b_low: curves.curve_b_low,
        curve_a_mid_high: curves.curve_a_mid_high,
        curve_b_mid_high: curves.curve_b_mid_high,
        transition_start_sec,
        transition_end_sec,
        total_duration_sec,
        loudness_gain_b_db,
    };
    Ok((rendered, preview))
}

fn resolve_pair_lufs(
    ch_a: &[Vec<f32>],
    ch_b: &[Vec<f32>],
    sr: u32,
    target_ch: usize,
    cache_a: &mut TrackAnalysisCache,
    cache_b: &mut TrackAnalysisCache,
) -> (f32, f32) {
    let cached_a = cache_a.lufs_for(sr, target_ch);
    let cached_b = cache_b.lufs_for(sr, target_ch);
    let (lufs_a, lufs_b) = crate::par::join(
        || cached_a.unwrap_or_else(|| integrated_lufs(ch_a, sr)),
        || cached_b.unwrap_or_else(|| integrated_lufs(ch_b, sr)),
    );
    if cached_a.is_none() {
        cache_a.set_lufs(sr, target_ch, lufs_a);
    }
    if cached_b.is_none() {
        cache_b.set_lufs(sr, target_ch, lufs_b);
    }
    (lufs_a, lufs_b)
}

fn validate_audio(data: &AudioData) -> Result<usize, AppError> {
    let frames = validate_uniform_channels(&data.channels)?;
    if data.channels.is_empty() || frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    Ok(frames)
}

fn validate_params(params: &TransitionRenderParams) -> Result<(), AppError> {
    if !params.exit_a_sec.is_finite()
        || !params.entry_b_sec.is_finite()
        || !params.overlap_sec.is_finite()
        || params.exit_a_sec < 0.0
        || params.entry_b_sec < 0.0
        || params.overlap_sec <= 0.0
    {
        return Err(AppError::InvalidRange(
            "Transition cue times and overlap must be finite positive numbers".to_string(),
        ));
    }
    if !(MIN_PITCH_SHIFT..=MAX_PITCH_SHIFT).contains(&params.pitch_shift_b) {
        return Err(AppError::InvalidRange(format!(
            "pitch_shift_b must be within [{MIN_PITCH_SHIFT}, {MAX_PITCH_SHIFT}]"
        )));
    }
    Ok(())
}

fn resolve_render_tempo(params: &TransitionRenderParams) -> (f64, bool) {
    let bpm_a = params.bpm_a.filter(|b| b.is_finite() && *b > 20.0);
    let bpm_b = params.bpm_b.filter(|b| b.is_finite() && *b > 20.0);
    let target = params.target_bpm.filter(|b| b.is_finite() && *b > 20.0);
    match (bpm_a, bpm_b) {
        (Some(a), Some(b)) => {
            if params.enable_tempo_ramp {
                let (ratio, _) = resolve_speed_ratio_octave_aware(a, b);
                (ratio, (ratio - 1.0).abs() > 1e-3)
            } else {
                let ref_bpm = target.unwrap_or(a);
                let (ratio, _) = resolve_speed_ratio_octave_aware(ref_bpm, b);
                (ratio, false)
            }
        }
        (None, Some(b)) if target.is_some() => {
            let ref_bpm = target.unwrap_or(b);
            let (ratio, _) = resolve_speed_ratio_octave_aware(ref_bpm, b);
            (ratio, false)
        }
        _ => (1.0, false),
    }
}

fn compute_overlap_spans(
    avail_a: usize,
    avail_b: usize,
    overlap_sec: f64,
    sr: u32,
    speed_ratio_b: f64,
    use_ramp: bool,
) -> (usize, usize) {
    let desired_a = ((overlap_sec * sr as f64).round().max(1.0) as usize).min(avail_a.max(1));
    let scale_b = if use_ramp || (speed_ratio_b - 1.0).abs() > 1e-3 {
        speed_ratio_b
    } else {
        1.0
    };
    let desired_b = ((desired_a as f64 * scale_b).round().max(1.0) as usize).min(avail_b.max(1));
    let clamped_a = ((desired_b as f64 / scale_b).round().max(1.0) as usize).min(desired_a);
    (clamped_a.max(1), desired_b.max(1))
}

struct WarpedOverlap {
    a: Vec<Vec<f32>>,
    b: Vec<Vec<f32>>,
}

fn warp_overlap_slices(
    slice_a: Vec<Vec<f32>>,
    slice_b: Vec<Vec<f32>>,
    sr: u32,
    speed_ratio_b: f64,
    use_ramp: bool,
    pitch_st: f64,
    cancel: &AtomicBool,
) -> Result<WarpedOverlap, AppError> {
    let (mut warped_a, mut warped_b) = if use_ramp {
        let end_speed_a = (1.0 / speed_ratio_b).clamp(0.5, 2.0);
        let start_speed_b = speed_ratio_b.clamp(0.5, 2.0);
        let (res_a, res_b) = crate::par::join(
            || time_stretch_tempo_ramp(&slice_a, sr, 1.0, end_speed_a, 0.0, cancel),
            || time_stretch_tempo_ramp(&slice_b, sr, start_speed_b, 1.0, pitch_st, cancel),
        );
        (res_a?, res_b?)
    } else {
        let b = if (speed_ratio_b - 1.0).abs() > 1e-3 || pitch_st.abs() > 1e-3 {
            time_stretch_pitch_shift(&slice_b, sr, speed_ratio_b, pitch_st, cancel)?
        } else {
            slice_b
        };
        (slice_a, b)
    };

    let common = warped_a
        .first()
        .map_or(0, Vec::len)
        .min(warped_b.first().map_or(0, Vec::len));
    for ch in &mut warped_a {
        ch.truncate(common);
    }
    for ch in &mut warped_b {
        ch.truncate(common);
    }
    Ok(WarpedOverlap {
        a: warped_a,
        b: warped_b,
    })
}

struct PostBSpec {
    start: usize,
    end: usize,
    gain_b: f32,
    sr: u32,
    speed: f64,
    pitch_st: f64,
    b_warped: bool,
    overlap_out_frames: usize,
}

fn prepare_post_b(
    ch_b: &[Vec<f32>],
    spec: &PostBSpec,
    cancel: &AtomicBool,
) -> Result<(Vec<Vec<f32>>, usize), AppError> {
    if spec.start >= spec.end {
        return Ok((vec![Vec::new(); ch_b.len()], 0));
    }
    let want_out_splice = if spec.b_warped && spec.overlap_out_frames >= 2 {
        (spec.overlap_out_frames / 6).min((VOCODER_SPLICE_SEC * spec.sr as f64).round() as usize)
    } else {
        0
    };
    let in_preroll = ((want_out_splice as f64 * spec.speed).round() as usize).min(spec.start);
    let slice = extract_slice(ch_b, spec.start - in_preroll, spec.end, spec.gain_b);
    let out = if (spec.speed - 1.0).abs() > 1e-3 || spec.pitch_st.abs() > 1e-3 {
        time_stretch_pitch_shift(&slice, spec.sr, spec.speed, spec.pitch_st, cancel)?
    } else {
        slice
    };
    let out_len = out.first().map_or(0, Vec::len);
    let out_preroll = ((in_preroll as f64 / spec.speed).round() as usize)
        .min(spec.overlap_out_frames)
        .min(out_len);
    Ok((out, out_preroll))
}

use std::f64::consts::FRAC_PI_2;
use std::sync::atomic::AtomicBool;

use crate::dsp::loudness::{apply_soft_limiter, compute_loudness_match_gain, integrated_lufs};
use crate::dsp::math::check_cancelled;
use crate::dsp::separation::{SeparatedStems, StemMixInput, separate_backing_and_lead};
use crate::dsp::stretch::{MAX_SPEED_RATIO, MIN_SPEED_RATIO, time_stretch_pitch_shift};
use crate::dsp::types::RenderedLoop;
use crate::error::AppError;
use crate::model::{AudioData, finite_or_zero, validate_uniform_channels};

use super::carve::{
    CarvingCfg, align_timeline, apply_lr4_hpf, apply_role_carving, match_channel_count,
    resample_lanczos3,
};
use super::{
    MAX_DUCKING_DB, MashupPreviewData, MashupRenderParams, MashupRole, PREVIEW_POINTS,
    align_bpm_octave,
};

const LIMITER_CEILING_DBTP: f32 = -1.0;
const VOCAL_HPF_HZ: f64 = 160.0;

/// Renders a 2-track mashup (`Track A + Track B`) with sample-rate/channel alignment,
/// tempo & pitch matching, role-based separation, dynamic spectral ducking, low-end arbitration,
/// LUFS loudness balancing, and `-1.0 dBTP` soft true-peak limiting.
pub fn render_mashup(
    track_a: &AudioData,
    track_b: &AudioData,
    params: &MashupRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, MashupPreviewData), AppError> {
    let input_a = StemMixInput::from_mix(&track_a.channels, track_a.sample_rate);
    let input_b = StemMixInput::from_mix(&track_b.channels, track_b.sample_rate);
    render_mashup_with_stems(input_a, input_b, params, cancel)
}

/// Renders a 2-track mashup from `StemMixInput` sources, supporting either pure-DSP separation
/// or optional pre-separated backing/lead stems.
pub fn render_mashup_with_stems(
    input_a: StemMixInput<'_>,
    input_b: StemMixInput<'_>,
    params: &MashupRenderParams,
    cancel: &AtomicBool,
) -> Result<(RenderedLoop, MashupPreviewData), AppError> {
    validate_stem_input(&input_a)?;
    validate_stem_input(&input_b)?;
    validate_render_params(params)?;
    check_cancelled(cancel)?;

    let out_sr = input_a.sample_rate.max(input_b.sample_rate);
    let out_ch = input_a.mix.len().max(input_b.mix.len()).clamp(1, 2);
    let (eff_bpm, speed_a, speed_b) = resolve_render_speeds(params);
    let pitch_a = params.pitch_shift_a.clamp(-12, 12) as f64;
    let pitch_b = params.pitch_shift_b.clamp(-12, 12) as f64;
    let sep_strength = params.separation_strength.clamp(0.0, 1.0);
    let duck_db = params.ducking_db.clamp(0.0, MAX_DUCKING_DB);

    let prep = RolePrepCfg {
        cfg_a: TrackPrepCfg {
            out_sr,
            out_ch,
            speed: speed_a,
            pitch: pitch_a,
        },
        cfg_b: TrackPrepCfg {
            out_sr,
            out_ch,
            speed: speed_b,
            pitch: pitch_b,
        },
        role: params.role,
        sep_strength,
    };
    let (raw_a, raw_b) = prepare_role_tracks(input_a, input_b, &prep, cancel)?;
    check_cancelled(cancel)?;

    let (mut aligned_a, mut aligned_b) =
        align_timeline(&raw_a, &raw_b, params.offset_b_sec, out_sr);
    let duck_trace = apply_role_carving(
        &mut aligned_a,
        &mut aligned_b,
        &CarvingCfg {
            sr: out_sr,
            role: params.role,
            bass_source: params.bass_source,
            sep_strength,
            duck_db,
        },
    );
    check_cancelled(cancel)?;

    mix_and_finalize(
        &aligned_a,
        &aligned_b,
        &duck_trace,
        out_sr,
        eff_bpm,
        params.balance.clamp(0.0, 1.0),
    )
}

fn validate_stem_input(input: &StemMixInput<'_>) -> Result<(), AppError> {
    let frames = validate_uniform_channels(input.mix)?;
    if input.mix.is_empty() || frames == 0 || input.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    match (input.preseparated_backing, input.preseparated_lead) {
        (None, None) => Ok(()),
        (Some(_), None) | (None, Some(_)) => Err(AppError::InvalidRange(
            "Both preseparated_backing and preseparated_lead must be provided together".to_string(),
        )),
        (Some(bg), Some(ld)) => {
            let bg_frames = validate_uniform_channels(bg)?;
            let ld_frames = validate_uniform_channels(ld)?;
            if bg.is_empty() || bg_frames == 0 || bg_frames != ld_frames || bg.len() != ld.len() {
                return Err(AppError::InvalidRange(
                    "Pre-separated stems must be non-empty with matching channel and frame counts"
                        .to_string(),
                ));
            }
            Ok(())
        }
    }
}

fn validate_render_params(params: &MashupRenderParams) -> Result<(), AppError> {
    if !params.target_bpm.is_finite()
        || !params.offset_b_sec.is_finite()
        || !params.balance.is_finite()
        || !params.separation_strength.is_finite()
        || !params.ducking_db.is_finite()
        || params.bpm_a.is_some_and(|b| !b.is_finite())
        || params.bpm_b.is_some_and(|b| !b.is_finite())
    {
        return Err(AppError::InvalidRange(
            "Mashup render parameters must be finite numbers".to_string(),
        ));
    }
    Ok(())
}

fn resolve_render_speeds(params: &MashupRenderParams) -> (f64, f64, f64) {
    let valid_a = params.bpm_a.filter(|b| b.is_finite() && *b > 20.0);
    let valid_b = params.bpm_b.filter(|b| b.is_finite() && *b > 20.0);
    let eff_bpm = if (30.0..=260.0).contains(&params.target_bpm) {
        params.target_bpm
    } else {
        valid_a.or(valid_b).unwrap_or(120.0).clamp(50.0, 220.0)
    };
    let speed_a = valid_a.map_or(1.0, |ba| {
        let aligned = align_bpm_octave(ba, eff_bpm);
        (eff_bpm / aligned).clamp(MIN_SPEED_RATIO, MAX_SPEED_RATIO)
    });
    let speed_b = valid_b.map_or(1.0, |bb| {
        let aligned = align_bpm_octave(bb, eff_bpm);
        (eff_bpm / aligned).clamp(MIN_SPEED_RATIO, MAX_SPEED_RATIO)
    });
    (eff_bpm, speed_a, speed_b)
}

struct TrackPrepCfg {
    out_sr: u32,
    out_ch: usize,
    speed: f64,
    pitch: f64,
}

struct RolePrepCfg {
    cfg_a: TrackPrepCfg,
    cfg_b: TrackPrepCfg,
    role: MashupRole,
    sep_strength: f32,
}

fn prepare_aligned_buffer(
    channels: &[Vec<f32>],
    src_sr: u32,
    cfg: &TrackPrepCfg,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let matched_ch = match_channel_count(channels, cfg.out_ch);
    let resampled = if src_sr != cfg.out_sr {
        resample_lanczos3(&matched_ch, src_sr, cfg.out_sr, cancel)?
    } else {
        matched_ch
    };
    time_stretch_pitch_shift(&resampled, cfg.out_sr, cfg.speed, cfg.pitch, cancel)
}

fn prepare_stems_or_mix(
    input: StemMixInput<'_>,
    cfg: &TrackPrepCfg,
    need_separation: bool,
    cancel: &AtomicBool,
) -> Result<SeparatedStems, AppError> {
    if let (Some(bg), Some(ld)) = (input.preseparated_backing, input.preseparated_lead) {
        let backing = prepare_aligned_buffer(bg, input.sample_rate, cfg, cancel)?;
        let lead = prepare_aligned_buffer(ld, input.sample_rate, cfg, cancel)?;
        return Ok(SeparatedStems { backing, lead });
    }
    let stretched = prepare_aligned_buffer(input.mix, input.sample_rate, cfg, cancel)?;
    if need_separation {
        separate_backing_and_lead(&stretched, cfg.out_sr, 1.0, cancel)
    } else {
        let zeros = vec![vec![0.0f32; stretched[0].len()]; stretched.len()];
        Ok(SeparatedStems {
            backing: stretched,
            lead: zeros,
        })
    }
}

type PlanarAudio = Vec<Vec<f32>>;

fn prepare_role_tracks(
    input_a: StemMixInput<'_>,
    input_b: StemMixInput<'_>,
    prep: &RolePrepCfg,
    cancel: &AtomicBool,
) -> Result<(PlanarAudio, PlanarAudio), AppError> {
    let need_sep = prep.sep_strength > 1e-4
        && matches!(prep.role, MashupRole::ABeatBVocal | MashupRole::BBeatAVocal);
    let stems_a = prepare_stems_or_mix(input_a, &prep.cfg_a, need_sep, cancel)?;
    check_cancelled(cancel)?;
    let stems_b = prepare_stems_or_mix(input_b, &prep.cfg_b, need_sep, cancel)?;

    let (mut track_a, mut track_b) = match prep.role {
        MashupRole::ABeatBVocal if need_sep => (
            blend_stems(&stems_a.backing, &stems_a.lead, 1.0 - prep.sep_strength),
            blend_stems(&stems_b.lead, &stems_b.backing, 1.0 - prep.sep_strength),
        ),
        MashupRole::BBeatAVocal if need_sep => (
            blend_stems(&stems_a.lead, &stems_a.backing, 1.0 - prep.sep_strength),
            blend_stems(&stems_b.backing, &stems_b.lead, 1.0 - prep.sep_strength),
        ),
        _ => (
            blend_stems(&stems_a.backing, &stems_a.lead, 1.0),
            blend_stems(&stems_b.backing, &stems_b.lead, 1.0),
        ),
    };

    if prep.role == MashupRole::ABeatBVocal {
        apply_lr4_hpf(&mut track_b, VOCAL_HPF_HZ, prep.cfg_b.out_sr);
    } else if prep.role == MashupRole::BBeatAVocal {
        apply_lr4_hpf(&mut track_a, VOCAL_HPF_HZ, prep.cfg_a.out_sr);
    }
    Ok((track_a, track_b))
}

fn blend_stems(primary: &[Vec<f32>], secondary: &[Vec<f32>], sec_gain: f32) -> Vec<Vec<f32>> {
    primary
        .iter()
        .zip(secondary.iter())
        .map(|(p, s)| {
            p.iter()
                .zip(s.iter())
                .map(|(&pv, &sv)| finite_or_zero(pv) + finite_or_zero(sv) * sec_gain)
                .collect()
        })
        .collect()
}

fn mix_and_finalize(
    a: &[Vec<f32>],
    b: &[Vec<f32>],
    duck_trace: &[f32],
    sr: u32,
    eff_bpm: f64,
    balance: f32,
) -> Result<(RenderedLoop, MashupPreviewData), AppError> {
    let num_ch = a.len();
    let total_frames = a[0].len();
    let lufs_a = integrated_lufs(a, sr);
    let lufs_b = integrated_lufs(b, sr);
    let target_lufs = choose_target_lufs(lufs_a, lufs_b);

    let gain_a = compute_loudness_match_gain(lufs_a, target_lufs, 9.0, 12.0);
    let gain_b = compute_loudness_match_gain(lufs_b, target_lufs, 9.0, 12.0);
    let angle = (balance as f64) * FRAC_PI_2;
    let scale_a = gain_a * angle.cos() as f32;
    let scale_b = gain_b * angle.sin() as f32;

    let mut mixed = vec![vec![0.0f32; total_frames]; num_ch];
    for c in 0..num_ch {
        for i in 0..total_frames {
            mixed[c][i] = finite_or_zero(a[c][i]) * scale_a + finite_or_zero(b[c][i]) * scale_b;
        }
    }
    apply_soft_limiter(&mut mixed, sr, LIMITER_CEILING_DBTP);

    let duration = total_frames as f64 / sr as f64;
    let (energy_a, energy_b, ducking_curve) =
        build_preview_curves(a, b, duck_trace, scale_a, scale_b);

    Ok((
        RenderedLoop {
            channels: mixed,
            sample_rate: sr,
            duration,
            source_start_sec: 0.0,
            source_end_sec: duration,
            fade_samples: 0,
        },
        MashupPreviewData {
            energy_a,
            energy_b,
            ducking_curve,
            total_duration_sec: duration,
            effective_bpm: eff_bpm,
            loudness_gain_a_db: 20.0 * gain_a.max(1e-6).log10(),
            loudness_gain_b_db: 20.0 * gain_b.max(1e-6).log10(),
        },
    ))
}

fn choose_target_lufs(lufs_a: f32, lufs_b: f32) -> f32 {
    let valid_a = lufs_a.is_finite() && lufs_a > -65.0;
    let valid_b = lufs_b.is_finite() && lufs_b > -65.0;
    match (valid_a, valid_b) {
        (true, true) => (0.5 * (lufs_a + lufs_b)).clamp(-20.0, -10.0),
        (true, false) => lufs_a.clamp(-20.0, -10.0),
        (false, true) => lufs_b.clamp(-20.0, -10.0),
        (false, false) => -14.0,
    }
}

fn build_preview_curves(
    a: &[Vec<f32>],
    b: &[Vec<f32>],
    duck_trace: &[f32],
    scale_a: f32,
    scale_b: f32,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let total_frames = a[0].len();
    let mut ea = vec![0.0f32; PREVIEW_POINTS];
    let mut eb = vec![0.0f32; PREVIEW_POINTS];
    let mut dc = vec![0.0f32; PREVIEW_POINTS];
    let mut peak_e = 1e-6f32;

    for idx in 0..PREVIEW_POINTS {
        let s0 = ((idx as u64 * total_frames as u64) / PREVIEW_POINTS as u64) as usize;
        let s1 = ((((idx + 1) as u64 * total_frames as u64) / PREVIEW_POINTS as u64) as usize)
            .max(s0 + 1)
            .min(total_frames);
        let ra = bucket_rms(a, s0, s1) * scale_a.abs();
        let rb = bucket_rms(b, s0, s1) * scale_b.abs();
        ea[idx] = ra;
        eb[idx] = rb;
        peak_e = peak_e.max(ra).max(rb);

        let d_sum: f32 = duck_trace[s0..s1].iter().copied().sum();
        dc[idx] = (d_sum / (s1 - s0).max(1) as f32).clamp(0.0, 1.0);
    }
    let inv_peak = 1.0 / peak_e;
    for idx in 0..PREVIEW_POINTS {
        ea[idx] = (ea[idx] * inv_peak).clamp(0.0, 1.0);
        eb[idx] = (eb[idx] * inv_peak).clamp(0.0, 1.0);
    }
    (ea, eb, dc)
}

fn bucket_rms(channels: &[Vec<f32>], s0: usize, s1: usize) -> f32 {
    let count = ((s1 - s0) * channels.len()).max(1) as f64;
    let mut sum_sq = 0.0f64;
    for ch in channels {
        for &s in &ch[s0..s1] {
            let v = finite_or_zero(s) as f64;
            sum_sq += v * v;
        }
    }
    (sum_sq / count).sqrt() as f32
}

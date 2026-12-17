mod real_fft;
mod resample;
#[cfg(test)]
mod tests;
mod vocoder;

use std::sync::atomic::AtomicBool;

use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::{finite_or_zero, validate_uniform_channels};

use self::resample::resample_kaiser_sinc;
use self::vocoder::phase_locked_time_stretch;

#[derive(Debug, Clone, Copy)]
pub(super) enum SpeedProfile {
    Constant(f64),
    Ramp { start: f64, end: f64 },
}

impl SpeedProfile {
    pub(super) fn max_speed(self) -> f64 {
        match self {
            Self::Constant(s) => s,
            Self::Ramp { start, end } => start.max(end),
        }
    }

    pub(super) fn input_pos(self, out_pos: f64, input_frames: usize) -> f64 {
        match self {
            Self::Constant(s) => out_pos * s,
            Self::Ramp { start, end } => {
                let delta = end - start;
                if delta.abs() < 1e-9 {
                    return out_pos * start;
                }
                let n = input_frames as f64;
                let ramp_end_out = n * (end / start).ln() / delta;
                if out_pos >= ramp_end_out {
                    return n + (out_pos - ramp_end_out) * end;
                }
                n * (start / delta) * ((delta / n) * out_pos).exp_m1()
            }
        }
    }
}

pub const MIN_SPEED_RATIO: f64 = 0.5;
pub const MAX_SPEED_RATIO: f64 = 2.0;
pub const MIN_SEMITONES: f64 = -12.0;
pub const MAX_SEMITONES: f64 = 12.0;

const SPEED_BYPASS_EPS: f64 = 1e-4;
const SEMITONE_BYPASS_EPS: f64 = 1e-3;
const RAMP_FLAT_EPS: f64 = 1e-5;

/// Time-stretches and/or pitch-shifts planar audio using a stereo-phase-locked STFT vocoder
/// combined with anti-aliased Kaiser-windowed sinc resampling.
///
/// `speed_ratio` follows `target_bpm / source_bpm`, so output length is
/// `(input_frames as f64 / speed_ratio).round()`.
pub fn time_stretch_pitch_shift(
    channels: &[Vec<f32>],
    sample_rate: u32,
    speed_ratio: f64,
    semitones: f64,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let input_frames = validate_inputs(channels, sample_rate, semitones)?;
    validate_speed("speed_ratio", speed_ratio)?;
    check_cancelled(cancel)?;

    if (speed_ratio - 1.0).abs() < SPEED_BYPASS_EPS && semitones.abs() < SEMITONE_BYPASS_EPS {
        return Ok(sanitize_copy(channels));
    }

    let final_out_frames = (input_frames as f64 / speed_ratio).round().max(1.0) as usize;
    if semitones.abs() < SEMITONE_BYPASS_EPS {
        return phase_locked_time_stretch(
            channels,
            sample_rate,
            SpeedProfile::Constant(speed_ratio),
            final_out_frames,
            cancel,
        );
    }

    let pitch_factor = 2.0f64.powf(semitones / 12.0);
    let pv_speed = speed_ratio / pitch_factor;
    let mid_frames = (final_out_frames as f64 * pitch_factor).round().max(1.0) as usize;
    let stretched = phase_locked_time_stretch(
        channels,
        sample_rate,
        SpeedProfile::Constant(pv_speed),
        mid_frames,
        cancel,
    )?;
    check_cancelled(cancel)?;

    resample_kaiser_sinc(&stretched, final_out_frames, pitch_factor, cancel)
}

/// Applies a smooth linear tempo ramp from `start_speed` to `end_speed` across the input audio,
/// optionally combined with a constant `semitones` pitch transposition.
///
/// Output duration matches the exact integral `integral_0^T dt / speed(t)`, where
/// `speed(t) = start_speed + (end_speed - start_speed) * (t / T)`.
pub fn time_stretch_tempo_ramp(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_speed: f64,
    end_speed: f64,
    semitones: f64,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let input_frames = validate_inputs(channels, sample_rate, semitones)?;
    validate_speed("start_speed", start_speed)?;
    validate_speed("end_speed", end_speed)?;
    check_cancelled(cancel)?;

    if (start_speed - 1.0).abs() < SPEED_BYPASS_EPS
        && (end_speed - 1.0).abs() < SPEED_BYPASS_EPS
        && semitones.abs() < SEMITONE_BYPASS_EPS
    {
        return Ok(sanitize_copy(channels));
    }

    if (start_speed - end_speed).abs() < RAMP_FLAT_EPS {
        return time_stretch_pitch_shift(
            channels,
            sample_rate,
            0.5 * (start_speed + end_speed),
            semitones,
            cancel,
        );
    }

    let final_out_frames = ramp_output_frames(input_frames, start_speed, end_speed);
    if semitones.abs() < SEMITONE_BYPASS_EPS {
        return phase_locked_time_stretch(
            channels,
            sample_rate,
            SpeedProfile::Ramp {
                start: start_speed,
                end: end_speed,
            },
            final_out_frames,
            cancel,
        );
    }

    let pitch_factor = 2.0f64.powf(semitones / 12.0);
    let pv_start = start_speed / pitch_factor;
    let pv_end = end_speed / pitch_factor;
    let mid_frames = (final_out_frames as f64 * pitch_factor).round().max(1.0) as usize;
    let stretched = phase_locked_time_stretch(
        channels,
        sample_rate,
        SpeedProfile::Ramp {
            start: pv_start,
            end: pv_end,
        },
        mid_frames,
        cancel,
    )?;
    check_cancelled(cancel)?;

    resample_kaiser_sinc(&stretched, final_out_frames, pitch_factor, cancel)
}

pub(crate) fn ramp_output_frames(input_frames: usize, start_speed: f64, end_speed: f64) -> usize {
    let n = input_frames as f64;
    let out = if (end_speed - start_speed).abs() < 1e-9 {
        n / start_speed
    } else {
        n * (end_speed / start_speed).ln() / (end_speed - start_speed)
    };
    out.round().max(1.0) as usize
}

fn validate_inputs(
    channels: &[Vec<f32>],
    sample_rate: u32,
    semitones: f64,
) -> Result<usize, AppError> {
    let input_frames = validate_uniform_channels(channels)?;
    if channels.is_empty() || input_frames == 0 || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if !semitones.is_finite() || !(MIN_SEMITONES..=MAX_SEMITONES).contains(&semitones) {
        return Err(AppError::InvalidRange(format!(
            "semitones must be finite and within [{MIN_SEMITONES}, {MAX_SEMITONES}]"
        )));
    }
    Ok(input_frames)
}

fn validate_speed(name: &str, speed: f64) -> Result<(), AppError> {
    if !speed.is_finite() || !(MIN_SPEED_RATIO..=MAX_SPEED_RATIO).contains(&speed) {
        return Err(AppError::InvalidRange(format!(
            "{name} must be finite and within [{MIN_SPEED_RATIO}, {MAX_SPEED_RATIO}]"
        )));
    }
    Ok(())
}

fn sanitize_copy(channels: &[Vec<f32>]) -> Vec<Vec<f32>> {
    channels
        .iter()
        .map(|ch| ch.iter().copied().map(finite_or_zero).collect())
        .collect()
}

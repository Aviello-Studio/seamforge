mod analyze;
mod render;
mod scoring;
mod styles;
#[cfg(test)]
mod tests;

use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use super::biquad::Biquad;
use super::key::MusicalKey;
use super::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

pub use analyze::analyze_transition;
pub use render::render_transition;

pub const PREVIEW_CURVE_POINTS: usize = 64;
const MIN_OVERLAP_BARS: u32 = 2;
const MAX_OVERLAP_BARS: u32 = 32;
const MIN_STRETCH_PCT: f64 = 1.0;
const MAX_STRETCH_PCT: f64 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionStyle {
    #[default]
    EqBassSwap,
    SmoothCrossfade,
    FilterSweep,
    EchoOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionConfig {
    #[serde(default)]
    pub style: TransitionStyle,
    #[serde(default = "default_overlap_bars")]
    pub overlap_bars: u32,
    #[serde(default = "default_true")]
    pub enable_key_match: bool,
    #[serde(default = "default_true")]
    pub enable_tempo_ramp: bool,
    #[serde(default = "default_max_tempo_stretch_pct")]
    pub max_tempo_stretch_pct: f64,
}

fn default_overlap_bars() -> u32 {
    8
}

fn default_true() -> bool {
    true
}

fn default_max_tempo_stretch_pct() -> f64 {
    18.0
}

impl Default for TransitionConfig {
    fn default() -> Self {
        Self {
            style: TransitionStyle::EqBassSwap,
            overlap_bars: default_overlap_bars(),
            enable_key_match: true,
            enable_tempo_ramp: true,
            max_tempo_stretch_pct: default_max_tempo_stretch_pct(),
        }
    }
}

impl TransitionConfig {
    pub(crate) fn clamped_overlap_bars(&self) -> u32 {
        self.overlap_bars.clamp(MIN_OVERLAP_BARS, MAX_OVERLAP_BARS)
    }

    pub(crate) fn clamped_max_stretch_pct(&self) -> f64 {
        if self.max_tempo_stretch_pct.is_finite() {
            self.max_tempo_stretch_pct
                .clamp(MIN_STRETCH_PCT, MAX_STRETCH_PCT)
        } else {
            default_max_tempo_stretch_pct()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionCandidate {
    pub id: usize,
    pub exit_a_sec: f64,
    pub entry_b_sec: f64,
    pub overlap_sec: f64,
    pub overlap_bars: u32,
    pub style: TransitionStyle,
    pub target_bpm: Option<f64>,
    pub speed_ratio_b: f64,
    pub pitch_shift_b: i8,
    pub confidence: f32,
    pub harmonic_compatibility: f32,
    pub camelot_distance: u8,
    pub vocal_clash_risk: f32,
    pub tempo_match_score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionAnalysisResult {
    pub bpm_a: Option<f64>,
    pub bpm_b: Option<f64>,
    pub key_a: MusicalKey,
    pub key_b: MusicalKey,
    pub camelot_distance: u8,
    pub recommended_pitch_shift_b: i8,
    pub duration_a_sec: f64,
    pub duration_b_sec: f64,
    pub beat_times_a: Vec<f64>,
    pub beat_times_b: Vec<f64>,
    pub candidates: Vec<TransitionCandidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionRenderParams {
    pub exit_a_sec: f64,
    pub entry_b_sec: f64,
    pub overlap_sec: f64,
    pub style: TransitionStyle,
    pub enable_tempo_ramp: bool,
    pub pitch_shift_b: i8,
    pub target_bpm: Option<f64>,
    pub bpm_a: Option<f64>,
    pub bpm_b: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionPreviewData {
    pub curve_a_low: Vec<f32>,
    pub curve_b_low: Vec<f32>,
    pub curve_a_mid_high: Vec<f32>,
    pub curve_b_mid_high: Vec<f32>,
    pub transition_start_sec: f64,
    pub transition_end_sec: f64,
    pub total_duration_sec: f64,
    pub loudness_gain_b_db: f32,
}

/// Computes the octave-aware (`0.5x`, `1.0x`, `2.0x`) speed ratio needed to lock Track B's tempo
/// to Track A's tempo (`target_bpm / effective_bpm_b`), clamped to `[0.5, 2.0]`.
pub(crate) fn resolve_speed_ratio_octave_aware(bpm_a: f64, bpm_b: f64) -> (f64, f64) {
    if !bpm_a.is_finite() || !bpm_b.is_finite() || bpm_a <= 1.0 || bpm_b <= 1.0 {
        return (1.0, bpm_b.max(0.0));
    }
    let mut best_ratio = 1.0f64;
    let mut best_eff_b = bpm_b;
    let mut best_err = f64::INFINITY;
    for mult in [0.5f64, 1.0, 2.0] {
        let eff_b = bpm_b * mult;
        let ratio = bpm_a / eff_b;
        let err = (ratio - 1.0).abs();
        if err < best_err {
            best_err = err;
            best_ratio = ratio;
            best_eff_b = eff_b;
        }
    }
    (best_ratio.clamp(0.5, 2.0), best_eff_b)
}

pub(crate) const BASS_SWAP_FLOOR_GAIN: f64 = 0.063_095_734; // -24 dB
pub(crate) const BASS_SWAP_START: f64 = 0.45;
pub(crate) const BASS_SWAP_END: f64 = 0.55;
pub(crate) const MID_CENTER_DIP_DEPTH: f64 = 0.158_6; // -1.5 dB at t = 0.5

pub(crate) struct PreviewCurves {
    pub curve_a_low: Vec<f32>,
    pub curve_b_low: Vec<f32>,
    pub curve_a_mid_high: Vec<f32>,
    pub curve_b_mid_high: Vec<f32>,
}

pub(crate) fn eq_bass_swap_low_gains(t: f64) -> (f64, f64) {
    if t < BASS_SWAP_START {
        (1.0, BASS_SWAP_FLOOR_GAIN)
    } else if t > BASS_SWAP_END {
        (0.0, 1.0)
    } else {
        let u = (t - BASS_SWAP_START) / (BASS_SWAP_END - BASS_SWAP_START);
        let w = 0.5 * (1.0 - (PI * u).cos());
        (1.0 - w, BASS_SWAP_FLOOR_GAIN * (1.0 - w) + w)
    }
}

pub(crate) fn echo_dry_a_gain(t: f64) -> f64 {
    if t <= 0.15 {
        1.0
    } else if t >= 0.65 {
        0.0
    } else {
        ((t - 0.15) / 0.50 * FRAC_PI_2).cos()
    }
}

pub(crate) fn echo_entry_b_gain(t: f64) -> f64 {
    if t <= 0.25 {
        0.0
    } else if t >= 0.85 {
        1.0
    } else {
        ((t - 0.25) / 0.60 * FRAC_PI_2).sin()
    }
}

pub(crate) fn build_preview_curves(style: TransitionStyle) -> PreviewCurves {
    let mut curve_a_low = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_b_low = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_a_mid_high = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_b_mid_high = Vec::with_capacity(PREVIEW_CURVE_POINTS);

    for i in 0..PREVIEW_CURVE_POINTS {
        let u = i as f64 / (PREVIEW_CURVE_POINTS - 1) as f64;
        let ep_a = (u * FRAC_PI_2).cos();
        let ep_b = (u * FRAC_PI_2).sin();
        let (al, bl, amh, bmh) = match style {
            TransitionStyle::EqBassSwap => {
                let (al, bl) = eq_bass_swap_low_gains(u);
                let dip = 1.0 - MID_CENTER_DIP_DEPTH * (PI * u).sin().powi(2);
                (al, bl, ep_a * (0.5 + 0.5 * dip), ep_b * (0.5 + 0.5 * dip))
            }
            TransitionStyle::SmoothCrossfade => (1.0 - u, u, ep_a, ep_b),
            TransitionStyle::FilterSweep => (
                ep_a * (1.0 - u).powi(2),
                ep_b,
                ep_a,
                ep_b * (0.25 + 0.75 * u),
            ),
            TransitionStyle::EchoOut => {
                let dry_a = echo_dry_a_gain(u);
                let in_b = echo_entry_b_gain(u);
                (dry_a, in_b, (dry_a + 0.42 * (1.0 - u)).min(1.0), in_b)
            }
        };
        curve_a_low.push(al as f32);
        curve_b_low.push(bl as f32);
        curve_a_mid_high.push(amh as f32);
        curve_b_mid_high.push(bmh as f32);
    }

    PreviewCurves {
        curve_a_low,
        curve_b_low,
        curve_a_mid_high,
        curve_b_mid_high,
    }
}

pub(crate) fn match_channel_count(channels: &[Vec<f32>], target_ch: usize) -> Vec<Vec<f32>> {
    if channels.len() == target_ch {
        return channels.to_vec();
    }
    if channels.len() == 1 {
        return vec![channels[0].clone(); target_ch];
    }
    (0..target_ch)
        .map(|c| channels[c % channels.len()].clone())
        .collect()
}

/// Resamples planar audio from `src_sr` to `dst_sr` using anti-aliased Catmull-Rom interpolation.
pub(crate) fn resample_channels(
    channels: &[Vec<f32>],
    src_sr: u32,
    dst_sr: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let in_frames = channels.first().map_or(0, Vec::len);
    if in_frames == 0 || src_sr == 0 || dst_sr == 0 {
        return Ok(vec![Vec::new(); channels.len()]);
    }
    let stride = src_sr as f64 / dst_sr as f64;
    let out_frames = ((in_frames as f64 / stride).round().max(1.0)) as usize;
    let downsample = dst_sr < src_sr;
    let cutoff = 0.45 * dst_sr as f64;

    let mut out = Vec::with_capacity(channels.len());
    for ch in channels {
        let src: Vec<f32> = if downsample {
            let mut lp1 = Biquad::lowpass(cutoff, src_sr as f64);
            let mut lp2 = Biquad::lowpass(cutoff, src_sr as f64);
            ch.iter()
                .map(|&s| lp2.process(lp1.process(finite_or_zero(s) as f64)) as f32)
                .collect()
        } else {
            ch.iter().copied().map(finite_or_zero).collect()
        };

        let mut dst = Vec::with_capacity(out_frames);
        let last = in_frames.saturating_sub(1);
        for i in 0..out_frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let pos = i as f64 * stride;
            let idx = (pos.floor() as usize).min(last);
            let frac = (pos - idx as f64).clamp(0.0, 1.0);
            let y0 = src[idx.saturating_sub(1)] as f64;
            let y1 = src[idx] as f64;
            let y2 = src[(idx + 1).min(last)] as f64;
            let y3 = src[(idx + 2).min(last)] as f64;
            dst.push(catmull_rom(y0, y1, y2, y3, frac) as f32);
        }
        out.push(dst);
    }
    Ok(out)
}

#[inline]
fn catmull_rom(y0: f64, y1: f64, y2: f64, y3: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

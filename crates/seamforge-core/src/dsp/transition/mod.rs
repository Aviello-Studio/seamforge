mod align;
mod analyze;
mod filters;
mod render;
mod scoring;
mod styles;
#[cfg(test)]
mod styles_tests;
#[cfg(test)]
mod tests;

use std::f64::consts::{FRAC_PI_2, PI};

use serde::{Deserialize, Serialize};

use super::key::MusicalKey;
use crate::dsp::math::{center_mid_handoff_gains, smoothstep_cos};

pub(crate) use align::{OnsetAlignSpec, align_entry_b_to_onsets};
pub use analyze::{analyze_transition, analyze_transition_with_cache};
pub use render::{render_transition, render_transition_with_cache};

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

pub(crate) const BASS_SWAP_START: f64 = 0.36;
pub(crate) const BASS_SWAP_END: f64 = 0.64;
pub(crate) const MID_CENTER_DIP_DEPTH: f64 = 0.20; // ~-1.9 dB gentle mid-carve at overlap center
const FADE_CENTER_DIP_DEPTH: f64 = 0.08; // ~-0.7 dB loudness-leveling dip for SmoothCrossfade
const RISE_ENERGY_LIFT: f64 = 0.14; // ~+0.7 dB smooth pre-drop lift for FilterSweep ("Rise")

pub(crate) struct PreviewCurves {
    pub curve_a_low: Vec<f32>,
    pub curve_b_low: Vec<f32>,
    pub curve_a_mid_high: Vec<f32>,
    pub curve_b_mid_high: Vec<f32>,
}

pub(crate) fn eq_bass_swap_low_gains(t: f64) -> (f64, f64) {
    if t <= BASS_SWAP_START {
        (1.0, 0.0)
    } else if t >= BASS_SWAP_END {
        (0.0, 1.0)
    } else {
        let u = smoothstep_cos((t - BASS_SWAP_START) / (BASS_SWAP_END - BASS_SWAP_START));
        ((u * FRAC_PI_2).cos(), (u * FRAC_PI_2).sin())
    }
}

#[inline]
pub(super) fn fade_center_dip(t: f64) -> f64 {
    1.0 - FADE_CENTER_DIP_DEPTH * (PI * t.clamp(0.0, 1.0)).sin().powi(2)
}

#[inline]
pub(super) fn rise_energy_lift(t: f64, u: f64) -> f64 {
    1.0 + RISE_ENERGY_LIFT * (PI * t.clamp(0.0, 1.0)).sin().powi(2) * u.clamp(0.0, 1.0)
}

pub(crate) fn echo_dry_a_gain(t: f64) -> f64 {
    if t <= 0.10 {
        1.0
    } else if t >= 0.68 {
        0.0
    } else {
        let u = smoothstep_cos((t - 0.10) / 0.58);
        (u * FRAC_PI_2).cos()
    }
}

pub(crate) fn echo_entry_b_gain(t: f64) -> f64 {
    if t <= 0.20 {
        0.0
    } else if t >= 0.86 {
        1.0
    } else {
        let u = smoothstep_cos((t - 0.20) / 0.66);
        (u * FRAC_PI_2).sin()
    }
}

pub(crate) fn build_preview_curves(style: TransitionStyle) -> PreviewCurves {
    let mut curve_a_low = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_b_low = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_a_mid_high = Vec::with_capacity(PREVIEW_CURVE_POINTS);
    let mut curve_b_mid_high = Vec::with_capacity(PREVIEW_CURVE_POINTS);

    for i in 0..PREVIEW_CURVE_POINTS {
        let t = i as f64 / (PREVIEW_CURVE_POINTS - 1) as f64;
        let u = smoothstep_cos(t);
        let ep_a = (u * FRAC_PI_2).cos();
        let ep_b = (u * FRAC_PI_2).sin();
        let (al, bl, amh, bmh) = match style {
            TransitionStyle::EqBassSwap => {
                let (al, bl) = eq_bass_swap_low_gains(t);
                let (g_am, g_bm) = center_mid_handoff_gains(t);
                (al, bl, 0.5 * (ep_a + g_am), 0.5 * (ep_b + g_bm))
            }
            TransitionStyle::SmoothCrossfade => {
                let dip = fade_center_dip(t);
                (1.0 - u, u, ep_a * dip, ep_b * dip)
            }
            TransitionStyle::FilterSweep => {
                let lift = rise_energy_lift(t, u);
                (
                    ep_a * (1.0 - u).powi(2),
                    ep_b,
                    ep_a,
                    (ep_b * (0.20 + 0.80 * u) * lift).min(1.0),
                )
            }
            TransitionStyle::EchoOut => {
                let dry_a = echo_dry_a_gain(t);
                let in_b = echo_entry_b_gain(t);
                (dry_a, in_b, (dry_a + 0.38 * (1.0 - u)).min(1.0), in_b)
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

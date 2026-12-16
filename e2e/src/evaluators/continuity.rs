use std::f64::consts::TAU;

use super::filters::{is_valid_planar, mono_mix};
use super::spectral::{circular_acf_at, circular_multiband_flux_envelope, circular_onset_envelope};
use super::types::{ClickAndDcMetrics, PeriodicityMetrics};

pub fn measure_click_and_dc(channels: &[Vec<f32>], sample_rate: u32) -> ClickAndDcMetrics {
    if !is_valid_planar(channels, 8, sample_rate) {
        return ClickAndDcMetrics {
            wrap_step: 0.0,
            internal_max_step: 0.0,
            step_spike_ratio: 1.0,
            accel_jump: 0.0,
            global_dc: 0.0,
            seam_dc_step: 0.0,
        };
    }
    let n = channels[0].len();

    let max_w = (n / 2).max(1);
    let min_w = 4usize.min(max_w);
    let w_25ms = ((0.025 * sample_rate as f64).round() as usize).clamp(min_w, max_w);
    let w_200ms = ((0.200 * sample_rate as f64).round() as usize).clamp(min_w, max_w);

    let mut wrap_step = 0.0f64;
    let mut internal_max_step = 0.0f64;
    let mut accel_jump = 0.0f64;
    let mut global_dc = 0.0f64;
    let mut seam_dc_step = 0.0f64;

    for ch in channels {
        let s0 = ch[0] as f64;
        let s1 = ch[1] as f64;
        let sn1 = ch[n - 1] as f64;
        let sn2 = ch[n - 2] as f64;

        let ws = (s0 - sn1).abs();
        wrap_step = wrap_step.max(ws);

        let d_pre = sn1 - sn2;
        let d_wrap = s0 - sn1;
        let d_post = s1 - s0;
        accel_jump = accel_jump
            .max((d_wrap - d_pre).abs())
            .max((d_post - d_wrap).abs());

        for k in (n - w_25ms + 1)..n {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }
        for k in 1..w_25ms {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }

        let mean_all = ch.iter().map(|&x| x as f64).sum::<f64>() / n as f64;
        global_dc = global_dc.max(mean_all.abs());

        // Hann-weighted mean suppresses low-frequency sub-bass AC leakage while preserving DC steps.
        let mut hann_sum = 0.0f64;
        let mut weighted_post = 0.0f64;
        let mut weighted_pre = 0.0f64;
        for k in 0..w_200ms {
            let w = 0.5 * (1.0 - (TAU * (k as f64 + 0.5) / w_200ms as f64).cos());
            hann_sum += w;
            weighted_post += w * ch[k] as f64;
            weighted_pre += w * ch[n - w_200ms + k] as f64;
        }
        let denom = hann_sum.max(1e-9);
        let mean_post = weighted_post / denom;
        let mean_pre = weighted_pre / denom;
        seam_dc_step = seam_dc_step.max((mean_post - mean_pre).abs());
    }

    let step_spike_ratio = wrap_step / internal_max_step.max(1e-4);
    ClickAndDcMetrics {
        wrap_step,
        internal_max_step,
        step_spike_ratio,
        accel_jump,
        global_dc,
        seam_dc_step,
    }
}

pub fn measure_periodicity_alignment(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expected_bpm: Option<f64>,
    expected_beats_per_bar: Option<u32>,
) -> PeriodicityMetrics {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 {
        n as f64 / sample_rate as f64
    } else {
        0.0
    };
    if !is_valid_planar(channels, 64, sample_rate) {
        return PeriodicityMetrics {
            duration_sec: if duration_sec.is_finite() {
                duration_sec
            } else {
                0.0
            },
            beat_phase_err_ms: None,
            bar_phase_err_beats: None,
            circular_onset_acf: 0.0,
            best_acf_bpm: 0.0,
        };
    }

    let valid_bpm = expected_bpm.filter(|b| b.is_finite() && *b > 0.0);

    let beat_phase_err_ms = valid_bpm.map(|bpm| {
        let beat_sec = 60.0 / bpm;
        let beats = duration_sec / beat_sec;
        (beats - beats.round()).abs() * beat_sec * 1000.0
    });

    let bar_phase_err_beats = match (valid_bpm, expected_beats_per_bar) {
        (Some(bpm), Some(bpb)) if bpb > 0 => {
            let bar_sec = (60.0 / bpm) * bpb as f64;
            let bars = duration_sec / bar_sec;
            Some((bars - bars.round()).abs() * bpb as f64)
        }
        _ => None,
    };

    let mono = mono_mix(channels);
    let (centered, var, hop_sec) = circular_onset_envelope(&mono, sample_rate);
    let m_frames = centered.len();
    if m_frames < 8 {
        return PeriodicityMetrics {
            duration_sec,
            beat_phase_err_ms,
            bar_phase_err_beats,
            circular_onset_acf: 0.0,
            best_acf_bpm: 0.0,
        };
    }
    let (centered_flux, var_flux, _) = circular_multiband_flux_envelope(&mono, sample_rate);
    let mut tau_ranges: Vec<(usize, usize)> = Vec::new();
    let push_tau_range = |ranges: &mut Vec<(usize, usize)>, period_sec: f64, max_tau: usize| {
        let t_min = ((period_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
        let t_max = ((period_sec * 1.03) / hop_sec)
            .ceil()
            .min((m_frames - 1) as f64) as usize;
        if t_min <= t_max && t_max <= max_tau {
            ranges.push((t_min, t_max));
        }
    };
    match valid_bpm {
        Some(bpm) => {
            let beat_sec = 60.0 / bpm;
            push_tau_range(&mut tau_ranges, beat_sec, m_frames - 1);
            let max_non_trivial = (m_frames * 3) / 4;
            if let Some(bpb) = expected_beats_per_bar
                && bpb > 1
            {
                let bar_sec = beat_sec * bpb as f64;
                push_tau_range(&mut tau_ranges, bar_sec, max_non_trivial);
                push_tau_range(&mut tau_ranges, 2.0 * bar_sec, max_non_trivial);
                let total_bars = duration_sec / bar_sec;
                if total_bars >= 5.5 && (total_bars - total_bars.round()).abs() * bpb as f64 <= 0.25
                {
                    push_tau_range(&mut tau_ranges, 4.0 * bar_sec, max_non_trivial);
                }
            } else {
                let total_beats = duration_sec / beat_sec;
                for mult in [2usize, 3, 4, 5, 6, 7, 8, 9, 11, 12] {
                    let bars = total_beats / mult as f64;
                    if mult != 2
                        && mult != 4
                        && (bars.round() < 2.0 || (bars - bars.round()).abs() * mult as f64 > 0.18)
                    {
                        continue;
                    }
                    push_tau_range(&mut tau_ranges, mult as f64 * beat_sec, max_non_trivial);
                }
            }
        }
        None => {
            let t_min = ((60.0 / 220.0) / hop_sec).floor().max(2.0) as usize;
            let t_max = ((60.0 / 40.0) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
            if t_min <= t_max {
                tau_ranges.push((t_min, t_max));
            }
        }
    }

    let max_acf_over_ranges = |env: &[f64], env_var: f64| -> (f64, f64) {
        if env_var <= 1e-12 || env.len() != m_frames || tau_ranges.is_empty() {
            return (0.0, 0.0);
        }
        let mut best_r = -1.0f64;
        let mut best_b = 0.0f64;
        for &(tau_min, tau_max) in &tau_ranges {
            for tau in tau_min..=tau_max {
                let r = circular_acf_at(env, env_var, tau);
                if r > best_r {
                    best_r = r;
                    best_b = 60.0 / (tau as f64 * hop_sec);
                }
            }
        }
        (best_r, best_b)
    };

    let (acf_rms, bpm_rms) = max_acf_over_ranges(&centered, var);
    let (acf_flux, bpm_flux) = max_acf_over_ranges(&centered_flux, var_flux);
    let (best_acf, best_bpm) = if acf_flux > acf_rms {
        (acf_flux, bpm_flux)
    } else {
        (acf_rms, bpm_rms)
    };

    PeriodicityMetrics {
        duration_sec,
        beat_phase_err_ms,
        bar_phase_err_beats,
        circular_onset_acf: best_acf,
        best_acf_bpm: best_bpm,
    }
}

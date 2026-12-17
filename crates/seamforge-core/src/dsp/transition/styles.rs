use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::atomic::AtomicBool;

use super::filters::{HIGH_CROSSOVER_HZ, LOW_CROSSOVER_HZ, SweepBiquad};
use super::{
    MID_CENTER_DIP_DEPTH, TransitionStyle, echo_dry_a_gain, echo_entry_b_gain,
    eq_bass_swap_low_gains, fade_center_dip, rise_energy_lift,
};
use crate::dsp::biquad::{Biquad, ThreeBandLr4};
use crate::dsp::math::{
    blend_edge_cosine, center_mid_handoff_gains, check_cancelled,
    has_true_stereo_width as stereo_pair_has_width, smoothstep_cos,
};
use crate::error::AppError;
use crate::model::finite_or_zero;

const SWEEP_UPDATE_STRIDE: usize = 16;
const RISE_HPF_START_HZ: f64 = 30.0;
const RISE_HPF_END_HZ: f64 = 3_800.0;
const RISE_LPF_START_HZ: f64 = 260.0;
const RISE_LPF_END_HZ: f64 = 18_000.0;
const ECHO_FEEDBACK: f64 = 0.52;
const ECHO_WET_GAIN: f64 = 0.60;
const ECHO_HPF_HZ: f64 = 320.0;
const ECHO_LPF_HZ: f64 = 4_200.0;

pub(super) fn mix_overlap(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    style: TransitionStyle,
    bpm_a: Option<f64>,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let mut out = match style {
        TransitionStyle::EqBassSwap => {
            render_eq_bass_swap(overlap_a, overlap_b, sample_rate, cancel)?
        }
        TransitionStyle::SmoothCrossfade => {
            render_smooth_crossfade(overlap_a, overlap_b, sample_rate, cancel)?
        }
        TransitionStyle::FilterSweep => {
            render_filter_sweep(overlap_a, overlap_b, sample_rate, cancel)?
        }
        TransitionStyle::EchoOut => {
            render_echo_out(overlap_a, overlap_b, sample_rate, bpm_a, cancel)?
        }
    };
    blend_overlap_edges(&mut out, overlap_a, overlap_b, sample_rate);
    Ok(out)
}

fn blend_overlap_edges(
    out: &mut [Vec<f32>],
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
) {
    for ch in 0..out.len() {
        blend_edge_cosine(&mut out[ch], &overlap_a[ch], &overlap_b[ch], sample_rate);
    }
}

/// Returns true when a 2-channel slice carries genuine stereo width (not dual-mono or tiny tilt),
/// so Mid/Side vocal-pocket handoff preserves continuous stereo beds without hollowing dual-mono.
pub(super) fn has_true_stereo_width(channels: &[Vec<f32>]) -> bool {
    channels.len() == 2 && stereo_pair_has_width(&channels[0], &channels[1])
}

fn render_eq_bass_swap(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    if overlap_a.len() == 2
        && overlap_b.len() == 2
        && (has_true_stereo_width(overlap_a) || has_true_stereo_width(overlap_b))
    {
        return render_eq_bass_swap_stereo_ms(overlap_a, overlap_b, sample_rate, cancel);
    }

    let frames = overlap_a.first().map_or(0, Vec::len);
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;
    let mut out = vec![vec![0.0f32; frames]; overlap_a.len()];

    for ch in 0..overlap_a.len() {
        let mut split_a = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);
        let mut split_b = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);
        let a_ch = &overlap_a[ch];
        let b_ch = &overlap_b[ch];
        let dst = &mut out[ch];

        for i in 0..frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let t = i as f64 / denom;
            let u = smoothstep_cos(t);
            let (al, am, ah) = split_a.split(finite_or_zero(a_ch[i]) as f64);
            let (bl, bm, bh) = split_b.split(finite_or_zero(b_ch[i]) as f64);

            let (g_al, g_bl) = eq_bass_swap_low_gains(t);
            let ep_a = (u * FRAC_PI_2).cos();
            let ep_b = (u * FRAC_PI_2).sin();
            let mid_dip = 1.0 - MID_CENTER_DIP_DEPTH * (PI * t).sin().powi(2);

            let y =
                al * g_al + bl * g_bl + (am * ep_a + bm * ep_b) * mid_dip + ah * ep_a + bh * ep_b;
            dst[i] = y as f32;
        }
    }
    Ok(out)
}

/// Spotify "Blend"-inspired stereo 3-band bass-swap with constant-power Mid/Side vocal handoff:
/// lows swap crisply across `0.36..0.64`, center mid (`M`) hands off over `0.22..0.78`,
/// and stereo sides (`S`) + highs glide over `0..1`.
fn render_eq_bass_swap_stereo_ms(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let frames = overlap_a[0].len();
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;
    let mut out_l = vec![0.0f32; frames];
    let mut out_r = vec![0.0f32; frames];

    let mut split_a_l = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);
    let mut split_a_r = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);
    let mut split_b_l = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);
    let mut split_b_r = ThreeBandLr4::new(LOW_CROSSOVER_HZ, HIGH_CROSSOVER_HZ, sr);

    for i in 0..frames {
        if i & 4095 == 0 {
            check_cancelled(cancel)?;
        }
        let t = i as f64 / denom;
        let u = smoothstep_cos(t);

        let (al_l, am_l, ah_l) = split_a_l.split(finite_or_zero(overlap_a[0][i]) as f64);
        let (al_r, am_r, ah_r) = split_a_r.split(finite_or_zero(overlap_a[1][i]) as f64);
        let (bl_l, bm_l, bh_l) = split_b_l.split(finite_or_zero(overlap_b[0][i]) as f64);
        let (bl_r, bm_r, bh_r) = split_b_r.split(finite_or_zero(overlap_b[1][i]) as f64);

        let (g_al, g_bl) = eq_bass_swap_low_gains(t);
        let ep_a = (u * FRAC_PI_2).cos();
        let ep_b = (u * FRAC_PI_2).sin();
        let (g_am_center, g_bm_center) = center_mid_handoff_gains(t);

        let am_m = 0.5 * (am_l + am_r);
        let am_s = 0.5 * (am_l - am_r);
        let bm_m = 0.5 * (bm_l + bm_r);
        let bm_s = 0.5 * (bm_l - bm_r);

        let mid_m = am_m * g_am_center + bm_m * g_bm_center;
        let mid_s = am_s * ep_a + bm_s * ep_b;

        out_l[i] = (al_l * g_al + bl_l * g_bl + (mid_m + mid_s) + ah_l * ep_a + bh_l * ep_b) as f32;
        out_r[i] = (al_r * g_al + bl_r * g_bl + (mid_m - mid_s) + ah_r * ep_a + bh_r * ep_b) as f32;
    }

    Ok(vec![out_l, out_r])
}

fn render_smooth_crossfade(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let frames = overlap_a.first().map_or(0, Vec::len);
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;
    let mut out = vec![vec![0.0f32; frames]; overlap_a.len()];

    for ch in 0..overlap_a.len() {
        let mut lp_a1 = Biquad::lowpass(LOW_CROSSOVER_HZ, sr);
        let mut lp_a2 = Biquad::lowpass(LOW_CROSSOVER_HZ, sr);
        let mut hp_a1 = Biquad::highpass(LOW_CROSSOVER_HZ, sr);
        let mut hp_a2 = Biquad::highpass(LOW_CROSSOVER_HZ, sr);
        let mut lp_b1 = Biquad::lowpass(LOW_CROSSOVER_HZ, sr);
        let mut lp_b2 = Biquad::lowpass(LOW_CROSSOVER_HZ, sr);
        let mut hp_b1 = Biquad::highpass(LOW_CROSSOVER_HZ, sr);
        let mut hp_b2 = Biquad::highpass(LOW_CROSSOVER_HZ, sr);

        for i in 0..frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let t = i as f64 / denom;
            let u = smoothstep_cos(t);
            let xa = finite_or_zero(overlap_a[ch][i]) as f64;
            let xb = finite_or_zero(overlap_b[ch][i]) as f64;
            let al = lp_a2.process(lp_a1.process(xa));
            let ah = hp_a2.process(hp_a1.process(xa));
            let bl = lp_b2.process(lp_b1.process(xb));
            let bh = hp_b2.process(hp_b1.process(xb));

            let dip = fade_center_dip(t);
            let ep_a = (u * FRAC_PI_2).cos() * dip;
            let ep_b = (u * FRAC_PI_2).sin() * dip;
            out[ch][i] = (al * (1.0 - u) + bl * u + ah * ep_a + bh * ep_b) as f32;
        }
    }
    Ok(out)
}

fn render_filter_sweep(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let frames = overlap_a.first().map_or(0, Vec::len);
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;
    let mut out = vec![vec![0.0f32; frames]; overlap_a.len()];

    for ch in 0..overlap_a.len() {
        let mut hpf_a = SweepBiquad::new(RISE_HPF_START_HZ, sr, true);
        let mut lpf_b = SweepBiquad::new(RISE_LPF_START_HZ, sr, false);

        for i in 0..frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let t = i as f64 / denom;
            let u = smoothstep_cos(t);
            if i % SWEEP_UPDATE_STRIDE == 0 {
                let fc_a = RISE_HPF_START_HZ * (RISE_HPF_END_HZ / RISE_HPF_START_HZ).powf(u);
                let fc_b = RISE_LPF_START_HZ * (RISE_LPF_END_HZ / RISE_LPF_START_HZ).powf(u);
                hpf_a.set_cutoff(fc_a);
                lpf_b.set_cutoff(fc_b);
            }
            let ya = hpf_a.process(finite_or_zero(overlap_a[ch][i]) as f64);
            let yb = lpf_b.process(finite_or_zero(overlap_b[ch][i]) as f64);
            let ep_a = (u * FRAC_PI_2).cos();
            let ep_b = (u * FRAC_PI_2).sin();
            let lift = rise_energy_lift(t, u);
            out[ch][i] = (ya * ep_a + yb * ep_b * lift) as f32;
        }
    }
    Ok(out)
}

fn render_echo_out(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    bpm_a: Option<f64>,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let frames = overlap_a.first().map_or(0, Vec::len);
    let num_ch = overlap_a.len();
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;

    let ibi = bpm_a
        .filter(|b| b.is_finite() && *b > 20.0)
        .map_or(0.5, |b| 60.0 / b);
    let delay_sec = (0.75 * ibi).clamp(0.120, 0.600);
    let delay_samples = (delay_sec * sr).round().max(1.0) as usize;

    let mut delay_lines = vec![vec![0.0f64; delay_samples]; num_ch];
    let mut hpfs: Vec<Biquad> = (0..num_ch)
        .map(|_| Biquad::highpass(ECHO_HPF_HZ, sr))
        .collect();
    let mut lpfs: Vec<Biquad> = (0..num_ch)
        .map(|_| Biquad::lowpass(ECHO_LPF_HZ, sr))
        .collect();
    let mut out = vec![vec![0.0f32; frames]; num_ch];
    let mut read_buf = vec![0.0f64; num_ch];

    for i in 0..frames {
        if i & 4095 == 0 {
            check_cancelled(cancel)?;
        }
        let t = i as f64 / denom;
        let dry_a = echo_dry_a_gain(t);
        let send_a = if t <= 0.42 {
            smoothstep_cos((t / 0.08).min(1.0))
        } else if t >= 0.56 {
            0.0
        } else {
            1.0 - smoothstep_cos((t - 0.42) / 0.14)
        };
        let tail_fade = if t > 0.85 {
            1.0 - smoothstep_cos((t - 0.85) / 0.15)
        } else {
            1.0
        };
        let in_b = echo_entry_b_gain(t);
        let d_idx = i % delay_samples;

        for ch in 0..num_ch {
            read_buf[ch] = delay_lines[ch][d_idx];
        }

        for ch in 0..num_ch {
            let xa = finite_or_zero(overlap_a[ch][i]) as f64;
            let xb = finite_or_zero(overlap_b[ch][i]) as f64;
            let wet = read_buf[ch] * tail_fade;
            out[ch][i] = (xa * dry_a + wet * ECHO_WET_GAIN + xb * in_b) as f32;

            // Stereo ping-pong crosses feedback L <-> R with warm band-limited dub tone.
            let fb_src = if num_ch == 2 {
                read_buf[1 - ch]
            } else {
                read_buf[ch]
            };
            let filtered = lpfs[ch].process(hpfs[ch].process(xa * send_a + fb_src * ECHO_FEEDBACK));
            delay_lines[ch][d_idx] = filtered;
        }
    }
    Ok(out)
}

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};
use std::sync::atomic::AtomicBool;

use super::{
    MID_CENTER_DIP_DEPTH, TransitionStyle, echo_dry_a_gain, echo_entry_b_gain,
    eq_bass_swap_low_gains,
};
use crate::dsp::biquad::Biquad;
use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

const LOW_CROSSOVER_HZ: f64 = 150.0;
const HIGH_CROSSOVER_HZ: f64 = 3_200.0;
const SWEEP_UPDATE_STRIDE: usize = 64;
const ECHO_FEEDBACK: f64 = 0.52;
const ECHO_HPF_HZ: f64 = 350.0;
const EDGE_BLEND_SEC: f64 = 0.012;
const BASS_RAMP_SEC: f64 = 0.010;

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

/// Blends dry `overlap_a` -> wet over the opening ~12 ms and wet -> dry `overlap_b` over the
/// closing ~12 ms so IIR startup transients and all-pass phase inversion never click at splices.
fn blend_overlap_edges(
    out: &mut [Vec<f32>],
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
) {
    let frames = out.first().map_or(0, Vec::len);
    if frames < 2 {
        return;
    }
    let blend = (frames / 6)
        .min((EDGE_BLEND_SEC * sample_rate as f64).round() as usize)
        .max(1);
    let denom = blend as f64;
    for ch in 0..out.len() {
        let dst = &mut out[ch];
        let a_ch = &overlap_a[ch];
        let b_ch = &overlap_b[ch];
        for i in 0..blend {
            let w = 0.5 * (1.0 - (PI * i as f64 / denom).cos());
            let dry = finite_or_zero(a_ch[i]) as f64;
            dst[i] = (dry * (1.0 - w) + dst[i] as f64 * w) as f32;
        }
        let tail_start = frames - blend;
        for i in 0..blend {
            let frac = (i + 1) as f64 / denom;
            let w = 0.5 * (1.0 - (PI * frac).cos());
            let idx = tail_start + i;
            let dry = finite_or_zero(b_ch[idx]) as f64;
            dst[idx] = (dst[idx] as f64 * (1.0 - w) + dry * w) as f32;
        }
    }
}

struct ThreeBandLr4 {
    lp_low_1: Biquad,
    lp_low_2: Biquad,
    hp_low_1: Biquad,
    hp_low_2: Biquad,
    lp_high_1: Biquad,
    lp_high_2: Biquad,
    hp_high_1: Biquad,
    hp_high_2: Biquad,
}

impl ThreeBandLr4 {
    fn new(sr: f64) -> Self {
        Self {
            lp_low_1: Biquad::lowpass(LOW_CROSSOVER_HZ, sr),
            lp_low_2: Biquad::lowpass(LOW_CROSSOVER_HZ, sr),
            hp_low_1: Biquad::highpass(LOW_CROSSOVER_HZ, sr),
            hp_low_2: Biquad::highpass(LOW_CROSSOVER_HZ, sr),
            lp_high_1: Biquad::lowpass(HIGH_CROSSOVER_HZ, sr),
            lp_high_2: Biquad::lowpass(HIGH_CROSSOVER_HZ, sr),
            hp_high_1: Biquad::highpass(HIGH_CROSSOVER_HZ, sr),
            hp_high_2: Biquad::highpass(HIGH_CROSSOVER_HZ, sr),
        }
    }

    #[inline]
    fn split(&mut self, x: f64) -> (f64, f64, f64) {
        let low = self.lp_low_2.process(self.lp_low_1.process(x));
        let mid_high = self.hp_low_2.process(self.hp_low_1.process(x));
        let mid = self.lp_high_2.process(self.lp_high_1.process(mid_high));
        let high = self.hp_high_2.process(self.hp_high_1.process(mid_high));
        (low, mid, high)
    }
}

fn render_eq_bass_swap(
    overlap_a: &[Vec<f32>],
    overlap_b: &[Vec<f32>],
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let frames = overlap_a.first().map_or(0, Vec::len);
    let sr = sample_rate as f64;
    let denom = frames.saturating_sub(1).max(1) as f64;
    let bass_ramp = ((BASS_RAMP_SEC * sr).round() as usize).min(frames / 4);
    let mut out = vec![vec![0.0f32; frames]; overlap_a.len()];

    for ch in 0..overlap_a.len() {
        let mut split_a = ThreeBandLr4::new(sr);
        let mut split_b = ThreeBandLr4::new(sr);
        let a_ch = &overlap_a[ch];
        let b_ch = &overlap_b[ch];
        let dst = &mut out[ch];

        for i in 0..frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let t = i as f64 / denom;
            let (al, am, ah) = split_a.split(finite_or_zero(a_ch[i]) as f64);
            let (bl, bm, bh) = split_b.split(finite_or_zero(b_ch[i]) as f64);

            let (g_al, raw_g_bl) = eq_bass_swap_low_gains(t);
            let g_bl = if bass_ramp > 0 && i < bass_ramp {
                raw_g_bl * 0.5 * (1.0 - (PI * i as f64 / bass_ramp as f64).cos())
            } else {
                raw_g_bl
            };
            let ep_a = (t * FRAC_PI_2).cos();
            let ep_b = (t * FRAC_PI_2).sin();
            let mid_dip = 1.0 - MID_CENTER_DIP_DEPTH * (PI * t).sin().powi(2);

            let y =
                al * g_al + bl * g_bl + (am * ep_a + bm * ep_b) * mid_dip + ah * ep_a + bh * ep_b;
            dst[i] = y as f32;
        }
    }
    Ok(out)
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
            let xa = finite_or_zero(overlap_a[ch][i]) as f64;
            let xb = finite_or_zero(overlap_b[ch][i]) as f64;
            let al = lp_a2.process(lp_a1.process(xa));
            let ah = hp_a2.process(hp_a1.process(xa));
            let bl = lp_b2.process(lp_b1.process(xb));
            let bh = hp_b2.process(hp_b1.process(xb));

            let ep_a = (t * FRAC_PI_2).cos();
            let ep_b = (t * FRAC_PI_2).sin();
            out[ch][i] = (al * (1.0 - t) + bl * t + ah * ep_a + bh * ep_b) as f32;
        }
    }
    Ok(out)
}

/// Time-varying Butterworth biquad that preserves `z1`/`z2` across smooth cutoff updates.
struct SweepBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
    sr: f64,
    highpass: bool,
}

impl SweepBiquad {
    fn new(fc: f64, sr: f64, highpass: bool) -> Self {
        let mut flt = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
            sr,
            highpass,
        };
        flt.set_cutoff(fc);
        flt
    }

    fn set_cutoff(&mut self, fc: f64) {
        let max_hz = 0.45 * self.sr;
        if !self.sr.is_finite() || !fc.is_finite() || self.sr <= 0.0 || max_hz < 1.0 {
            return;
        }
        let fc_c = fc.clamp(10.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_c / self.sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let num = if self.highpass {
            1.0 + cos_w0
        } else {
            1.0 - cos_w0
        };
        self.b0 = num * 0.5 / a0;
        self.b1 = if self.highpass { -num / a0 } else { num / a0 };
        self.b2 = self.b0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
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
        let mut hpf_a = SweepBiquad::new(40.0, sr, true);
        let mut lpf_b = SweepBiquad::new(500.0, sr, false);

        for i in 0..frames {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let t = i as f64 / denom;
            if i % SWEEP_UPDATE_STRIDE == 0 {
                let fc_a = 40.0 * (2_400.0f64 / 40.0).powf(t);
                let fc_b = 500.0 * (18_000.0f64 / 500.0).powf(t);
                hpf_a.set_cutoff(fc_a);
                lpf_b.set_cutoff(fc_b);
            }
            let ya = hpf_a.process(finite_or_zero(overlap_a[ch][i]) as f64);
            let yb = lpf_b.process(finite_or_zero(overlap_b[ch][i]) as f64);
            let ep_a = (t * FRAC_PI_2).cos();
            let ep_b = (t * FRAC_PI_2).sin();
            out[ch][i] = (ya * ep_a + yb * ep_b) as f32;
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
    let mut out = vec![vec![0.0f32; frames]; num_ch];
    let mut read_buf = vec![0.0f64; num_ch];

    for i in 0..frames {
        if i & 4095 == 0 {
            check_cancelled(cancel)?;
        }
        let t = i as f64 / denom;
        let dry_a = echo_dry_a_gain(t);
        let send_a = if t <= 0.50 {
            1.0
        } else if t >= 0.55 {
            0.0
        } else {
            0.5 * (1.0 + (PI * (t - 0.50) / 0.05).cos())
        };
        let tail_fade = if t > 0.90 {
            ((1.0 - t) / 0.10).clamp(0.0, 1.0)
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
            out[ch][i] = (xa * dry_a + wet * 0.65 + xb * in_b) as f32;

            // Stereo ping-pong crosses feedback L <-> R; mono/other channels self-feed cleanly.
            let fb_src = if num_ch == 2 {
                read_buf[1 - ch]
            } else {
                read_buf[ch]
            };
            let filtered = hpfs[ch].process(xa * send_a + fb_src * ECHO_FEEDBACK);
            delay_lines[ch][d_idx] = filtered;
        }
    }
    Ok(out)
}

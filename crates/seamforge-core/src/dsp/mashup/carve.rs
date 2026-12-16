use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use crate::dsp::biquad::Biquad;
use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

use super::{BassSource, MAX_DUCKING_DB, MashupRole};

const BASS_SPLIT_HZ: f64 = 150.0;
const DUCK_BAND_LO_HZ: f64 = 300.0;
const DUCK_BAND_HI_HZ: f64 = 3400.0;
const DUCK_ATTACK_SEC: f64 = 0.015;
const DUCK_RELEASE_SEC: f64 = 0.120;
const LANCZOS_A: isize = 3;

pub(super) struct CarvingCfg {
    pub(super) sr: u32,
    pub(super) role: MashupRole,
    pub(super) bass_source: BassSource,
    pub(super) sep_strength: f32,
    pub(super) duck_db: f32,
}

pub(super) fn apply_role_carving(
    a: &mut [Vec<f32>],
    b: &mut [Vec<f32>],
    cfg: &CarvingCfg,
) -> Vec<f32> {
    let total_frames = a[0].len();
    match cfg.role {
        MashupRole::ABeatBVocal => apply_spectral_ducking(a, b, cfg.sr, cfg.duck_db),
        MashupRole::BBeatAVocal => apply_spectral_ducking(b, a, cfg.sr, cfg.duck_db),
        MashupRole::HarmonicBlend | MashupRole::Custom => {
            apply_bass_arbitration(a, b, cfg.sr, cfg.bass_source);
            apply_complementary_mid_tilt(a, b, cfg.sr);
            let scale = if cfg.role == MashupRole::HarmonicBlend {
                0.5 * cfg.sep_strength
            } else {
                cfg.sep_strength
            };
            let eff_duck = cfg.duck_db * scale;
            if eff_duck > 0.05 {
                apply_spectral_ducking(a, b, cfg.sr, eff_duck)
            } else {
                vec![0.0f32; total_frames]
            }
        }
    }
}

pub(super) fn apply_lr4_hpf(channels: &mut [Vec<f32>], cutoff_hz: f64, sr: u32) {
    let fs = sr as f64;
    for ch in channels.iter_mut() {
        let mut s1 = Biquad::highpass(cutoff_hz, fs);
        let mut s2 = Biquad::highpass(cutoff_hz, fs);
        for sample in ch.iter_mut() {
            *sample = s2.process(s1.process(finite_or_zero(*sample) as f64)) as f32;
        }
    }
}

pub(super) fn match_channel_count(channels: &[Vec<f32>], target_ch: usize) -> Vec<Vec<f32>> {
    if channels.len() == target_ch {
        return channels
            .iter()
            .map(|c| c.iter().copied().map(finite_or_zero).collect())
            .collect();
    }
    if channels.len() == 1 && target_ch == 2 {
        let mono: Vec<f32> = channels[0].iter().copied().map(finite_or_zero).collect();
        return vec![mono.clone(), mono];
    }
    let frames = channels[0].len();
    if target_ch == 1 {
        let inv = 1.0f32 / channels.len() as f32;
        let mut mono = vec![0.0f32; frames];
        for ch in channels {
            for (dst, &s) in mono.iter_mut().zip(ch.iter()) {
                *dst += finite_or_zero(s) * inv;
            }
        }
        return vec![mono];
    }
    channels[..target_ch]
        .iter()
        .map(|c| c.iter().copied().map(finite_or_zero).collect())
        .collect()
}

pub(super) fn align_timeline(
    a: &[Vec<f32>],
    b: &[Vec<f32>],
    offset_b_sec: f64,
    sr: u32,
) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let num_ch = a.len();
    let len_a = a[0].len();
    let len_b = b[0].len();
    let raw_off = (offset_b_sec * sr as f64).round() as isize;
    let clamped_off = raw_off.clamp(-(len_b.saturating_sub(1) as isize), len_a as isize);

    let (b_read_start, b_write_start) = if clamped_off >= 0 {
        (0usize, clamped_off as usize)
    } else {
        ((-clamped_off) as usize, 0usize)
    };
    let b_copy_len = len_b.saturating_sub(b_read_start);
    let total_frames = len_a.max(b_write_start + b_copy_len).max(1);

    let mut out_a = vec![vec![0.0f32; total_frames]; num_ch];
    let mut out_b = vec![vec![0.0f32; total_frames]; num_ch];
    for c in 0..num_ch {
        out_a[c][..len_a].copy_from_slice(&a[c]);
        out_b[c][b_write_start..b_write_start + b_copy_len]
            .copy_from_slice(&b[c][b_read_start..b_read_start + b_copy_len]);
    }
    (out_a, out_b)
}

pub(super) fn resample_lanczos3(
    channels: &[Vec<f32>],
    src_sr: u32,
    dst_sr: u32,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let in_len = channels[0].len();
    let ratio = dst_sr as f64 / src_sr as f64;
    let out_len = (in_len as f64 * ratio).round().max(1.0) as usize;
    let stride = src_sr as f64 / dst_sr as f64;
    let cutoff = if stride > 1.0 { 0.95 / stride } else { 1.0 };

    let mut out = vec![vec![0.0f32; out_len]; channels.len()];
    for (ch_idx, src) in channels.iter().enumerate() {
        for (i, dst) in out[ch_idx].iter_mut().enumerate() {
            if i & 4095 == 0 {
                check_cancelled(cancel)?;
            }
            let pos = i as f64 * stride;
            let base = pos.floor() as isize;
            let mut acc = 0.0f64;
            let mut wsum = 0.0f64;
            for tap in (1 - LANCZOS_A)..=LANCZOS_A {
                let idx = base + tap;
                if idx < 0 || idx >= in_len as isize {
                    continue;
                }
                let x = pos - idx as f64;
                let w = sinc(x * cutoff) * cutoff * sinc(x / LANCZOS_A as f64);
                acc += finite_or_zero(src[idx as usize]) as f64 * w;
                wsum += w;
            }
            *dst = if wsum.abs() > 1e-9 {
                (acc / wsum) as f32
            } else {
                0.0
            };
        }
    }
    Ok(out)
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

fn apply_spectral_ducking(
    bed: &mut [Vec<f32>],
    lead: &[Vec<f32>],
    sr: u32,
    duck_db: f32,
) -> Vec<f32> {
    let total_frames = bed[0].len();
    if duck_db <= 0.05 || total_frames == 0 {
        return vec![0.0f32; total_frames];
    }

    let env = compute_vocal_envelope(lead, sr);
    let rms_sq: f64 = env.iter().map(|&v| v * v).sum::<f64>() / total_frames as f64;
    let ref_lvl = (rms_sq.sqrt() * 1.5).max(0.02);

    let mut gain_mid = vec![1.0f64; total_frames];
    let mut trace = vec![0.0f32; total_frames];
    let depth_norm = (duck_db / MAX_DUCKING_DB).clamp(0.0, 1.0);
    for i in 0..total_frames {
        let amount = ((env[i] - 0.12 * ref_lvl) / (0.88 * ref_lvl)).clamp(0.0, 1.0);
        gain_mid[i] = 10.0f64.powf(-(duck_db as f64) * amount / 20.0);
        trace[i] = (amount as f32) * depth_norm;
    }

    let fs = sr as f64;
    for ch in bed.iter_mut() {
        let mut lp300_a = Biquad::lowpass(DUCK_BAND_LO_HZ, fs);
        let mut lp300_b = Biquad::lowpass(DUCK_BAND_LO_HZ, fs);
        let mut hp300_a = Biquad::highpass(DUCK_BAND_LO_HZ, fs);
        let mut hp300_b = Biquad::highpass(DUCK_BAND_LO_HZ, fs);
        let mut lp3400_a = Biquad::lowpass(DUCK_BAND_HI_HZ, fs);
        let mut lp3400_b = Biquad::lowpass(DUCK_BAND_HI_HZ, fs);
        let mut hp3400_a = Biquad::highpass(DUCK_BAND_HI_HZ, fs);
        let mut hp3400_b = Biquad::highpass(DUCK_BAND_HI_HZ, fs);

        for (sample, &gm) in ch.iter_mut().zip(gain_mid.iter()) {
            let x = finite_or_zero(*sample) as f64;
            let low = lp300_b.process(lp300_a.process(x));
            let mid_hi = hp300_b.process(hp300_a.process(x));
            let mid = lp3400_b.process(lp3400_a.process(mid_hi));
            let high = hp3400_b.process(hp3400_a.process(mid_hi));
            *sample = (low + gm * mid + high) as f32;
        }
    }
    trace
}

fn compute_vocal_envelope(lead: &[Vec<f32>], sr: u32) -> Vec<f64> {
    let n = lead[0].len();
    let fs = sr as f64;
    let inv_ch = 1.0 / lead.len() as f64;
    let mut hp = Biquad::highpass(DUCK_BAND_LO_HZ, fs);
    let mut lp = Biquad::lowpass(DUCK_BAND_HI_HZ, fs);
    let alpha_atk = (-1.0 / (DUCK_ATTACK_SEC * fs).max(1.0)).exp();
    let alpha_rel = (-1.0 / (DUCK_RELEASE_SEC * fs).max(1.0)).exp();

    let mut env = vec![0.0f64; n];
    let mut state = 0.0f64;
    for (i, dst) in env.iter_mut().enumerate() {
        let mut mono = 0.0f64;
        for ch in lead {
            mono += finite_or_zero(ch[i]) as f64;
        }
        let rect = lp.process(hp.process(mono * inv_ch)).abs();
        let coeff = if rect > state { alpha_atk } else { alpha_rel };
        state = coeff * state + (1.0 - coeff) * rect;
        *dst = state;
    }
    env
}

fn apply_bass_arbitration(a: &mut [Vec<f32>], b: &mut [Vec<f32>], sr: u32, source: BassSource) {
    match source {
        BassSource::TrackA => apply_lr4_hpf(b, BASS_SPLIT_HZ, sr),
        BassSource::TrackB => apply_lr4_hpf(a, BASS_SPLIT_HZ, sr),
        BassSource::Both => {}
        BassSource::Auto => {
            if sub_bass_rms(a, sr) >= sub_bass_rms(b, sr) {
                apply_lr4_hpf(b, BASS_SPLIT_HZ, sr);
            } else {
                apply_lr4_hpf(a, BASS_SPLIT_HZ, sr);
            }
        }
    }
}

fn sub_bass_rms(channels: &[Vec<f32>], sr: u32) -> f64 {
    let n = channels[0].len();
    if n == 0 {
        return 0.0;
    }
    let fs = sr as f64;
    let inv_ch = 1.0 / channels.len() as f64;
    let mut lp1 = Biquad::lowpass(BASS_SPLIT_HZ, fs);
    let mut lp2 = Biquad::lowpass(BASS_SPLIT_HZ, fs);
    let mut sum_sq = 0.0f64;
    for i in 0..n {
        let mut m = 0.0f64;
        for ch in channels {
            m += finite_or_zero(ch[i]) as f64;
        }
        let y = lp2.process(lp1.process(m * inv_ch));
        sum_sq += y * y;
    }
    (sum_sq / n as f64).sqrt()
}

fn apply_complementary_mid_tilt(a: &mut [Vec<f32>], b: &mut [Vec<f32>], sr: u32) {
    // Gentle +/-1.2 dB complementary mid pocket around 1.1 kHz to reduce harmonic masking.
    let fs = sr as f64;
    let split = 1100.0;
    let boost = 1.12f64;
    let cut = 0.89f64;
    for (tracks, (lo_g, hi_g)) in [(a, (boost, cut)), (b, (cut, boost))] {
        for ch in tracks.iter_mut() {
            let mut lp_a = Biquad::lowpass(split, fs);
            let mut lp_b = Biquad::lowpass(split, fs);
            let mut hp_a = Biquad::highpass(split, fs);
            let mut hp_b = Biquad::highpass(split, fs);
            for sample in ch.iter_mut() {
                let x = finite_or_zero(*sample) as f64;
                let lo = lp_b.process(lp_a.process(x));
                let hi = hp_b.process(hp_a.process(x));
                *sample = (lo * lo_g + hi * hi_g) as f32;
            }
        }
    }
}

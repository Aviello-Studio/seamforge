use std::f64::consts::{FRAC_1_SQRT_2, PI};

use crate::dsp::biquad::Biquad;

#[derive(Debug, Clone)]
pub(crate) struct PreconditionedAudio {
    pub mono: Vec<f32>,
    pub mono_vocal_bp: Vec<f32>,
    pub side_vocal_bp: Vec<f32>,
    pub sample_rate: u32,
    pub duration_sec: f64,
    pub is_stereo: bool,
}

pub(crate) fn precondition_audio(channels: &[Vec<f32>], sample_rate: u32) -> PreconditionedAudio {
    let total_frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    let sr = sample_rate as f64;
    let duration_sec = if sample_rate > 0 {
        total_frames as f64 / sr
    } else {
        0.0
    };

    if total_frames == 0 || channels.is_empty() || sample_rate == 0 {
        return PreconditionedAudio {
            mono: Vec::new(),
            mono_vocal_bp: Vec::new(),
            side_vocal_bp: Vec::new(),
            sample_rate,
            duration_sec: 0.0,
            is_stereo: false,
        };
    }

    let sanitize = |v: f32| -> f64 { if v.is_finite() { v as f64 } else { 0.0 } };

    let n_ch = channels.len();
    let is_stereo = n_ch >= 2;
    let mut mono_f64 = vec![0.0f64; total_frames];
    let mut side_f64 = if is_stereo {
        vec![0.0f64; total_frames]
    } else {
        Vec::new()
    };

    match n_ch {
        1 => {
            let ch0 = &channels[0];
            for i in 0..total_frames {
                mono_f64[i] = sanitize(ch0[i]);
            }
        }
        2 => {
            let l_ch = &channels[0];
            let r_ch = &channels[1];
            for i in 0..total_frames {
                let l = sanitize(l_ch[i]);
                let r = sanitize(r_ch[i]);
                mono_f64[i] = 0.5 * (l + r);
                side_f64[i] = 0.5 * (l - r);
            }
        }
        _ if n_ch >= 6 => {
            let has_rear = n_ch >= 8;
            let c_w = FRAC_1_SQRT_2;
            let s_w = FRAC_1_SQRT_2;
            let lfe_w = 0.5;
            let rear_w = if has_rear { 0.5 } else { 0.0 };
            let norm = 1.0 / (1.0 + c_w * c_w + s_w * s_w + lfe_w * lfe_w + rear_w * rear_w).sqrt();
            for i in 0..total_frames {
                let l = sanitize(channels[0][i]);
                let r = sanitize(channels[1][i]);
                let c = sanitize(channels[2][i]);
                let lfe = sanitize(channels[3][i]);
                let ls = sanitize(channels[4][i]);
                let rs = sanitize(channels[5][i]);
                let (lrs, rrs) = if has_rear {
                    (sanitize(channels[6][i]), sanitize(channels[7][i]))
                } else {
                    (0.0, 0.0)
                };
                let l_sum = l + c_w * c + s_w * ls + lfe_w * lfe + rear_w * lrs;
                let r_sum = r + c_w * c + s_w * rs + lfe_w * lfe + rear_w * rrs;
                mono_f64[i] = 0.5 * (l_sum + r_sum) * norm;
                side_f64[i] = 0.5 * (l_sum - r_sum) * norm;
            }
        }
        _ => {
            let inv = 1.0 / n_ch as f64;
            for i in 0..total_frames {
                let mut sum = 0.0;
                for ch in channels {
                    sum += sanitize(ch[i]);
                }
                mono_f64[i] = sum * inv;
                side_f64[i] = 0.5 * (sanitize(channels[0][i]) - sanitize(channels[1][i]));
            }
        }
    }

    remove_dc_two_stage(&mut mono_f64, sr);
    if is_stereo {
        remove_dc_two_stage(&mut side_f64, sr);
    }

    let mono: Vec<f32> = mono_f64.iter().map(|&v| v as f32).collect();
    let mono_vocal_bp = bandpass_to_f32(&mono_f64, 260.0, 3400.0, sr);
    let side_vocal_bp = if is_stereo {
        bandpass_to_f32(&side_f64, 300.0, 3400.0, sr)
    } else {
        Vec::new()
    };

    PreconditionedAudio {
        mono,
        mono_vocal_bp,
        side_vocal_bp,
        sample_rate,
        duration_sec,
        is_stereo,
    }
}

fn bandpass_to_f32(signal: &[f64], hp_hz: f64, lp_hz: f64, sr: f64) -> Vec<f32> {
    let mut hpf = Biquad::highpass(hp_hz, sr);
    let mut lpf = Biquad::lowpass(lp_hz, sr);
    signal
        .iter()
        .map(|&s| lpf.process(hpf.process(s)) as f32)
        .collect()
}

fn remove_dc_two_stage(signal: &mut [f64], sr: f64) {
    if signal.is_empty() {
        return;
    }
    let mean = signal.iter().sum::<f64>() / signal.len() as f64;
    let r = (1.0 - 2.0 * PI * 15.0 / sr).clamp(0.995, 0.9999);
    let mut prev_x = 0.0f64;
    let mut prev_y = 0.0f64;
    let mut post_sum = 0.0f64;
    for s in signal.iter_mut() {
        let x = *s - mean;
        let y = x - prev_x + r * prev_y;
        prev_x = x;
        prev_y = y;
        *s = y;
        post_sum += y;
    }
    let post_mean = post_sum / signal.len() as f64;
    for s in signal.iter_mut() {
        *s -= post_mean;
    }
}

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

#[inline]
fn sanitize(v: f32) -> f64 {
    if v.is_finite() { v as f64 } else { 0.0 }
}

fn downmix_mono(channels: &[Vec<f32>], total_frames: usize) -> (Vec<f64>, f64) {
    let n_ch = channels.len();
    let mut mono = vec![0.0f64; total_frames];
    let mut sum = 0.0f64;

    match n_ch {
        1 => {
            for (dst, &s) in mono.iter_mut().zip(&channels[0][..total_frames]) {
                let v = sanitize(s);
                *dst = v;
                sum += v;
            }
        }
        2 => {
            for (dst, (&l, &r)) in mono.iter_mut().zip(
                channels[0][..total_frames]
                    .iter()
                    .zip(&channels[1][..total_frames]),
            ) {
                let v = 0.5 * (sanitize(l) + sanitize(r));
                *dst = v;
                sum += v;
            }
        }
        _ if n_ch >= 6 => {
            let has_rear = n_ch >= 8;
            let c_w = FRAC_1_SQRT_2;
            let s_w = FRAC_1_SQRT_2;
            let lfe_w = 0.5;
            let rear_w = if has_rear { 0.5 } else { 0.0 };
            let norm = 1.0 / (1.0 + c_w * c_w + s_w * s_w + lfe_w * lfe_w + rear_w * rear_w).sqrt();
            for (i, dst) in mono.iter_mut().enumerate() {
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
                let v = 0.5 * (l_sum + r_sum) * norm;
                *dst = v;
                sum += v;
            }
        }
        _ => {
            let inv = 1.0 / n_ch as f64;
            for (i, dst) in mono.iter_mut().enumerate() {
                let mut ch_sum = 0.0;
                for ch in channels {
                    ch_sum += sanitize(ch[i]);
                }
                let v = ch_sum * inv;
                *dst = v;
                sum += v;
            }
        }
    }

    (mono, sum)
}

fn downmix_side(channels: &[Vec<f32>], total_frames: usize) -> (Vec<f64>, f64) {
    let n_ch = channels.len();
    let mut side = vec![0.0f64; total_frames];
    let mut sum = 0.0f64;

    if n_ch >= 6 {
        let has_rear = n_ch >= 8;
        let c_w = FRAC_1_SQRT_2;
        let s_w = FRAC_1_SQRT_2;
        let lfe_w = 0.5;
        let rear_w = if has_rear { 0.5 } else { 0.0 };
        let norm = 1.0 / (1.0 + c_w * c_w + s_w * s_w + lfe_w * lfe_w + rear_w * rear_w).sqrt();
        for (i, dst) in side.iter_mut().enumerate() {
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
            let v = 0.5 * (l_sum - r_sum) * norm;
            *dst = v;
            sum += v;
        }
    } else {
        for (dst, (&l, &r)) in side.iter_mut().zip(
            channels[0][..total_frames]
                .iter()
                .zip(&channels[1][..total_frames]),
        ) {
            let v = 0.5 * (sanitize(l) - sanitize(r));
            *dst = v;
            sum += v;
        }
    }

    (side, sum)
}

fn dc_block_in_place(signal: &mut [f64], sum: f64, sr: f64) -> f64 {
    if signal.is_empty() {
        return 0.0;
    }
    let mean = sum / signal.len() as f64;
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
    post_sum / signal.len() as f64
}

fn process_mono_branch(
    channels: &[Vec<f32>],
    total_frames: usize,
    sr: f64,
) -> (Vec<f32>, Vec<f32>) {
    let (mut mono_f64, sum) = downmix_mono(channels, total_frames);
    let post_mean = dc_block_in_place(&mut mono_f64, sum, sr);

    let mut hpf = Biquad::highpass(260.0, sr);
    let mut lpf = Biquad::lowpass(3400.0, sr);
    let mut mono = Vec::with_capacity(total_frames);
    let mut mono_vocal_bp = Vec::with_capacity(total_frames);
    for &s in &mono_f64 {
        let y = s - post_mean;
        mono.push(y as f32);
        mono_vocal_bp.push(lpf.process(hpf.process(y)) as f32);
    }
    (mono, mono_vocal_bp)
}

fn process_side_branch(channels: &[Vec<f32>], total_frames: usize, sr: f64) -> Vec<f32> {
    let (mut side_f64, sum) = downmix_side(channels, total_frames);
    let post_mean = dc_block_in_place(&mut side_f64, sum, sr);

    let mut hpf = Biquad::highpass(300.0, sr);
    let mut lpf = Biquad::lowpass(3400.0, sr);
    side_f64
        .iter()
        .map(|&s| lpf.process(hpf.process(s - post_mean)) as f32)
        .collect()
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

    let is_stereo = channels.len() >= 2;
    let ((mono, mono_vocal_bp), side_vocal_bp) = if is_stereo {
        crate::par::join(
            || process_mono_branch(channels, total_frames, sr),
            || process_side_branch(channels, total_frames, sr),
        )
    } else {
        (process_mono_branch(channels, total_frames, sr), Vec::new())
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

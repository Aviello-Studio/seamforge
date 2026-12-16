use std::collections::VecDeque;

use crate::model::finite_or_zero;

const LIMITER_LOOKAHEAD_SEC: f64 = 0.005;
const LIMITER_ATTACK_TAU_SEC: f64 = 0.001_2;
const LIMITER_RELEASE_TAU_SEC: f64 = 0.060;
const LIMITER_KNEE_RATIO: f64 = 0.96;

/// Applies a linked-stereo 5 ms lookahead soft true-peak limiter with 2x cubic ISP detection,
/// smooth 5 ms attack / 60 ms release envelope, and a C1 linked-stereo tanh safety knee.
pub fn apply_soft_limiter(channels: &mut [Vec<f32>], sample_rate: u32, ceiling_dbtp: f32) {
    if channels.is_empty() || sample_rate == 0 {
        return;
    }
    let frame_count = channels.iter().map(Vec::len).min().unwrap_or(0);
    if frame_count == 0 {
        return;
    }

    let ceiling_db = if ceiling_dbtp.is_finite() {
        ceiling_dbtp.clamp(-24.0, 0.0) as f64
    } else {
        -1.0
    };
    let ceiling = 10.0f64.powf(ceiling_db / 20.0);
    let peaks = compute_linked_isp_peaks(channels, frame_count);

    let sr = sample_rate as f64;
    let lookahead = (sr * LIMITER_LOOKAHEAD_SEC).round().max(1.0) as usize;
    let alpha_attack = (-1.0 / (sr * LIMITER_ATTACK_TAU_SEC).max(1.0)).exp();
    let alpha_release = (-1.0 / (sr * LIMITER_RELEASE_TAU_SEC).max(1.0)).exp();
    let knee_start = ceiling * LIMITER_KNEE_RATIO;
    let headroom = (ceiling - knee_start).max(1e-9);

    let mut deque: VecDeque<(usize, f64)> = VecDeque::with_capacity(lookahead + 2);
    let prefill_end = lookahead.min(frame_count);
    for (idx, &p) in peaks[..prefill_end].iter().enumerate() {
        push_monotonic_max(&mut deque, idx, p);
    }

    let init_peak = peaks[..=lookahead.min(frame_count - 1)]
        .iter()
        .copied()
        .fold(0.0f64, f64::max);
    let mut gain = if init_peak > ceiling {
        ceiling / init_peak
    } else {
        1.0
    };
    for i in 0..frame_count {
        let enter_idx = i + lookahead;
        if enter_idx < frame_count {
            push_monotonic_max(&mut deque, enter_idx, peaks[enter_idx]);
        }
        while deque.front().is_some_and(|&(idx, _)| idx < i) {
            deque.pop_front();
        }

        let win_peak = deque.front().map_or(0.0, |&(_, p)| p);
        let target_gain = if win_peak > ceiling {
            ceiling / win_peak
        } else {
            1.0
        };
        let coeff = if target_gain < gain {
            alpha_attack
        } else {
            alpha_release
        };
        gain = coeff * gain + (1.0 - coeff) * target_gain;

        apply_linked_sample_gain(channels, i, gain, knee_start, headroom, ceiling);
    }
}

fn apply_linked_sample_gain(
    channels: &mut [Vec<f32>],
    idx: usize,
    gain: f64,
    knee_start: f64,
    headroom: f64,
    ceiling: f64,
) {
    let mut scaled_peak = 0.0f64;
    for ch in channels.iter() {
        let s = (finite_or_zero(ch[idx]) as f64 * gain).abs();
        if s > scaled_peak {
            scaled_peak = s;
        }
    }

    let total_gain = if scaled_peak > knee_start {
        let compressed = knee_start + headroom * ((scaled_peak - knee_start) / headroom).tanh();
        gain * (compressed / scaled_peak)
    } else {
        gain
    };

    for ch in channels.iter_mut() {
        let y = (finite_or_zero(ch[idx]) as f64) * total_gain;
        ch[idx] = y.clamp(-ceiling, ceiling) as f32;
    }
}

fn compute_linked_isp_peaks(channels: &[Vec<f32>], frame_count: usize) -> Vec<f64> {
    let mut peaks = vec![0.0f64; frame_count];
    for ch in channels {
        for i in 0..frame_count {
            let s0 = finite_or_zero(ch[i]) as f64;
            let sm1 = if i > 0 {
                finite_or_zero(ch[i - 1]) as f64
            } else {
                s0
            };
            let s1 = if i + 1 < frame_count {
                finite_or_zero(ch[i + 1]) as f64
            } else {
                s0
            };
            let s2 = if i + 2 < frame_count {
                finite_or_zero(ch[i + 2]) as f64
            } else {
                s1
            };
            // 4-point Catmull-Rom midpoint (2x oversampled inter-sample peak estimate).
            let mid = (-sm1 + 9.0 * s0 + 9.0 * s1 - s2) * 0.0625;
            let local_peak = s0.abs().max(mid.abs());
            if local_peak > peaks[i] {
                peaks[i] = local_peak;
            }
        }
    }
    peaks
}

#[inline]
fn push_monotonic_max(deque: &mut VecDeque<(usize, f64)>, idx: usize, val: f64) {
    while deque.back().is_some_and(|&(_, back_val)| back_val <= val) {
        deque.pop_back();
    }
    deque.push_back((idx, val));
}

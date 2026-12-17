mod limiter;
#[cfg(test)]
mod tests;

use std::f64::consts::PI;

use super::biquad::Biquad;
use crate::model::finite_or_zero;
use crate::par::prelude::*;

pub use self::limiter::apply_soft_limiter;

const LUFS_SILENCE_FLOOR: f32 = -70.0;
const ABSOLUTE_GATE_LUFS: f64 = -70.0;
const RELATIVE_GATE_OFFSET_LU: f64 = -10.0;
const LUFS_OFFSET_DB: f64 = -0.691;
const BLOCK_DURATION_SEC: f64 = 0.4;
const SUB_BLOCKS_PER_BLOCK: usize = 4;

// ITU-R BS.1770-4 K-weighting analog prototype parameters.
const K_SHELF_DB: f64 = 3.999_843_853_973_347;
const K_SHELF_F0_HZ: f64 = 1_681.974_450_955_533;
const K_SHELF_Q: f64 = 0.707_175_236_955_419_6;
const K_SHELF_VB_EXP: f64 = 0.499_666_774_154_541_6;

const K_RLB_F0_HZ: f64 = 38.135_470_876_024_44;
const K_RLB_Q: f64 = 0.500_327_037_323_877_3;

/// Builds the two-stage ITU-R BS.1770-4 K-weighting filter cascade for any sample rate.
fn k_weighting_filters(sample_rate: u32) -> (Biquad, Biquad) {
    let fs = sample_rate as f64;
    if !fs.is_finite() || fs < 100.0 {
        return (
            Biquad::from_coeffs(1.0, 0.0, 0.0, 0.0, 0.0),
            Biquad::from_coeffs(1.0, 0.0, 0.0, 0.0, 0.0),
        );
    }

    // Stage 1: +4 dB acoustic head-effect high-shelf via exact bilinear transform.
    let f1 = K_SHELF_F0_HZ.min(0.45 * fs);
    let k1 = (PI * f1 / fs).tan();
    let vh = 10.0f64.powf(K_SHELF_DB / 20.0);
    let vb = vh.powf(K_SHELF_VB_EXP);
    let a0_1 = 1.0 + k1 / K_SHELF_Q + k1 * k1;
    let stage1 = Biquad::from_coeffs(
        (vh + vb * k1 / K_SHELF_Q + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - vh) / a0_1,
        (vh - vb * k1 / K_SHELF_Q + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - 1.0) / a0_1,
        (1.0 - k1 / K_SHELF_Q + k1 * k1) / a0_1,
    );

    // Stage 2: Revised Low-frequency B-weighting (RLB) high-pass via exact bilinear transform.
    let f2 = K_RLB_F0_HZ.min(0.45 * fs);
    let k2 = (PI * f2 / fs).tan();
    let a0_2 = 1.0 + k2 / K_RLB_Q + k2 * k2;
    let stage2 = Biquad::from_coeffs(
        1.0 / a0_2,
        -2.0 / a0_2,
        1.0 / a0_2,
        2.0 * (k2 * k2 - 1.0) / a0_2,
        (1.0 - k2 / K_RLB_Q + k2 * k2) / a0_2,
    );

    (stage1, stage2)
}

/// Returns ITU-R BS.1770-4 channel weight `G_i` (L/R/C = 1.0, LFE = 0.0, surrounds = 1.41).
fn channel_weight(ch_idx: usize, total_channels: usize) -> f64 {
    match total_channels {
        0..=3 => 1.0,
        4 => {
            if ch_idx < 2 {
                1.0
            } else {
                1.41
            }
        }
        5 => {
            if ch_idx < 3 {
                1.0
            } else {
                1.41
            }
        }
        _ => match ch_idx {
            0..=2 => 1.0,
            3 => 0.0,
            _ => 1.41,
        },
    }
}

/// Computes ITU-R BS.1770-4 integrated loudness in LUFS using 400 ms blocks (75% overlap),
/// `-70 LUFS` absolute gate, and `-10 LU` relative gate. Returns `-70.0` for silence.
pub fn integrated_lufs(channels: &[Vec<f32>], sample_rate: u32) -> f32 {
    if channels.is_empty() || sample_rate == 0 {
        return LUFS_SILENCE_FLOOR;
    }
    let frame_count = channels.iter().map(Vec::len).min().unwrap_or(0);
    if frame_count == 0 {
        return LUFS_SILENCE_FLOOR;
    }

    let step = ((sample_rate as f64) * (BLOCK_DURATION_SEC / SUB_BLOCKS_PER_BLOCK as f64))
        .round()
        .max(1.0) as usize;
    let block_len = step * SUB_BLOCKS_PER_BLOCK;

    if frame_count < block_len {
        let z = single_block_energy(channels, frame_count, sample_rate);
        return energy_to_lufs(z).max(LUFS_SILENCE_FLOOR as f64) as f32;
    }

    let sub_energy = stream_sub_block_energies(channels, frame_count, sample_rate, step, block_len);
    gate_and_integrate(&sub_energy)
}

fn stream_sub_block_energies(
    channels: &[Vec<f32>],
    frame_count: usize,
    sample_rate: u32,
    step: usize,
    block_len: usize,
) -> Vec<f64> {
    let num_sub = frame_count / step;
    let total_ch = channels.len();
    let inv_block_len = 1.0 / block_len as f64;

    // Stream K-weighting directly into 100 ms sub-block sums (O(duration) memory),
    // evaluating channels in parallel on native targets and summing in deterministic order.
    let per_ch: Vec<Vec<f64>> = (0..total_ch)
        .into_par_iter()
        .map(|ch_idx| {
            let g = channel_weight(ch_idx, total_ch);
            if g <= 0.0 {
                return Vec::new();
            }
            let ch = &channels[ch_idx];
            let (mut s1, mut s2) = k_weighting_filters(sample_rate);
            let mut ch_sub = Vec::with_capacity(num_sub);
            for sub_idx in 0..num_sub {
                let start = sub_idx * step;
                let end = start + step;
                let mut sum_sq = 0.0f64;
                for &sample in &ch[start..end] {
                    let y = s2.process(s1.process(finite_or_zero(sample) as f64));
                    sum_sq += y * y;
                }
                ch_sub.push(g * sum_sq * inv_block_len);
            }
            ch_sub
        })
        .collect();

    let mut sub_energy = vec![0.0f64; num_sub];
    for ch_sub in per_ch {
        for (dst, &val) in sub_energy.iter_mut().zip(&ch_sub) {
            *dst += val;
        }
    }
    sub_energy
}

fn gate_and_integrate(sub_energy: &[f64]) -> f32 {
    let num_blocks = sub_energy.len().saturating_sub(SUB_BLOCKS_PER_BLOCK - 1);
    let abs_gate_z = 10.0f64.powf((ABSOLUTE_GATE_LUFS - LUFS_OFFSET_DB) / 10.0);
    let mut block_z = Vec::with_capacity(num_blocks);
    let mut abs_sum = 0.0f64;

    for b in 0..num_blocks {
        let z = sub_energy[b] + sub_energy[b + 1] + sub_energy[b + 2] + sub_energy[b + 3];
        if z > abs_gate_z {
            block_z.push(z);
            abs_sum += z;
        }
    }
    if block_z.is_empty() {
        return LUFS_SILENCE_FLOOR;
    }

    let ungated_lufs = energy_to_lufs(abs_sum / block_z.len() as f64);
    let rel_gate_z = 10.0f64.powf((ungated_lufs + RELATIVE_GATE_OFFSET_LU - LUFS_OFFSET_DB) / 10.0);

    let mut rel_sum = 0.0f64;
    let mut rel_count = 0usize;
    for &z in &block_z {
        if z > rel_gate_z {
            rel_sum += z;
            rel_count += 1;
        }
    }
    if rel_count == 0 {
        return LUFS_SILENCE_FLOOR;
    }

    energy_to_lufs(rel_sum / rel_count as f64).max(LUFS_SILENCE_FLOOR as f64) as f32
}

fn single_block_energy(channels: &[Vec<f32>], frame_count: usize, sample_rate: u32) -> f64 {
    let total_ch = channels.len();
    let inv_len = 1.0 / frame_count as f64;
    let mut total_z = 0.0f64;
    for (ch_idx, ch) in channels.iter().enumerate() {
        let g = channel_weight(ch_idx, total_ch);
        if g <= 0.0 {
            continue;
        }
        let (mut s1, mut s2) = k_weighting_filters(sample_rate);
        let mut sum_sq = 0.0f64;
        for &sample in &ch[..frame_count] {
            let y = s2.process(s1.process(finite_or_zero(sample) as f64));
            sum_sq += y * y;
        }
        total_z += g * sum_sq * inv_len;
    }
    total_z
}

#[inline]
fn energy_to_lufs(z: f64) -> f64 {
    if z <= 0.0 || !z.is_finite() {
        return ABSOLUTE_GATE_LUFS;
    }
    LUFS_OFFSET_DB + 10.0 * z.log10()
}

/// Computes a clamped linear gain multiplier to move `source_lufs` toward `target_lufs`.
pub fn compute_loudness_match_gain(
    source_lufs: f32,
    target_lufs: f32,
    max_boost_db: f32,
    max_cut_db: f32,
) -> f32 {
    if !source_lufs.is_finite() || !target_lufs.is_finite() || source_lufs <= -69.9 {
        return 1.0;
    }
    let boost_cap = if max_boost_db.is_finite() {
        max_boost_db.abs()
    } else {
        0.0
    };
    let cut_cap = if max_cut_db.is_finite() {
        max_cut_db.abs()
    } else {
        0.0
    };
    let delta_db = (target_lufs - source_lufs).clamp(-cut_cap, boost_cap);
    10.0f32.powf(delta_db / 20.0)
}

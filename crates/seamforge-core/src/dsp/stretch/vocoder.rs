use std::f64::consts::{PI, TAU};
use std::sync::atomic::AtomicBool;

use rustfft::num_complex::Complex;

use super::SpeedProfile;
use super::real_fft::RealFftPair;
use crate::dsp::math::check_cancelled;
use crate::error::AppError;
use crate::model::finite_or_zero;

struct VocoderBuffers {
    win_size: usize,
    num_bins: usize,
    window: Vec<f32>,
    fft: RealFftPair,
    rot_phasor: Vec<Complex<f32>>,
    curr_spec: Vec<Vec<Complex<f32>>>,
    prev_spec: Vec<Vec<Complex<f32>>>,
    curr_mag: Vec<f64>,
    prev_mag: Vec<f64>,
    curr_rot: Vec<f64>,
    prev_rot: Vec<f64>,
    peaks: Vec<usize>,
    flux_ema: f64,
    transient_cooldown: usize,
}

impl VocoderBuffers {
    fn new(win_size: usize, num_channels: usize) -> Self {
        let half = win_size / 2;
        let num_bins = half + 1;
        let window: Vec<f32> = (0..win_size)
            .map(|n| (0.5 - 0.5 * (TAU * n as f64 / win_size as f64).cos()) as f32)
            .collect();

        Self {
            win_size,
            num_bins,
            window,
            fft: RealFftPair::new(win_size),
            rot_phasor: vec![Complex::new(1.0, 0.0); half],
            curr_spec: vec![vec![Complex::new(0.0, 0.0); num_bins]; num_channels],
            prev_spec: vec![vec![Complex::new(0.0, 0.0); num_bins]; num_channels],
            curr_mag: vec![0.0; num_bins],
            prev_mag: vec![0.0; num_bins],
            curr_rot: vec![0.0; num_bins],
            prev_rot: vec![0.0; num_bins],
            peaks: Vec::with_capacity(num_bins / 4),
            flux_ema: 0.0,
            transient_cooldown: 0,
        }
    }
}

/// Phase-locked multi-channel STFT time-stretcher with Laroche & Dolson vertical peak phase
/// locking and shared cross-channel phase rotations for exact stereo coherence.
pub(super) fn phase_locked_time_stretch(
    channels: &[Vec<f32>],
    sample_rate: u32,
    profile: SpeedProfile,
    out_frames: usize,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>, AppError> {
    let num_channels = channels.len();
    let input_frames = channels[0].len();
    let win_size = window_size_for_sr(sample_rate);
    let syn_hop = synthesis_hop(win_size, profile.max_speed());
    let half = win_size / 2;

    let mut st = VocoderBuffers::new(win_size, num_channels);
    let mut output = vec![vec![0.0f32; out_frames]; num_channels];
    let mut norm = vec![0.0f32; out_frames];

    let num_frames = (out_frames + half).div_ceil(syn_hop).max(1);
    let mut prev_in_center = 0isize;

    for frame_idx in 0..num_frames {
        if frame_idx & 31 == 0 {
            check_cancelled(cancel)?;
        }
        let out_center = frame_idx * syn_hop;
        let in_center = profile.input_pos(out_center as f64, input_frames).round() as isize;
        let actual_ana_hop = (in_center - prev_in_center) as f64;

        analyze_all_channels(channels, in_center, &mut st);

        if frame_idx == 0 {
            st.curr_rot.fill(0.0);
        } else if detect_transient_reset(&mut st, frame_idx) {
            // Preserve exact original transient phase on sharp drum attacks to prevent smearing.
            st.curr_rot.fill(0.0);
        } else {
            update_peak_locked_rotations(&mut st, actual_ana_hop, syn_hop as f64);
        }

        synthesize_and_overlap_add(&mut st, out_center, &mut output, &mut norm);

        std::mem::swap(&mut st.curr_spec, &mut st.prev_spec);
        std::mem::swap(&mut st.curr_mag, &mut st.prev_mag);
        std::mem::swap(&mut st.curr_rot, &mut st.prev_rot);
        prev_in_center = in_center;
    }

    normalize_ola(&mut output, &norm);
    Ok(output)
}

fn window_size_for_sr(sample_rate: u32) -> usize {
    if sample_rate <= 48_000 {
        2048
    } else if sample_rate <= 96_000 {
        4096
    } else {
        8192
    }
}

fn synthesis_hop(win_size: usize, max_speed: f64) -> usize {
    if max_speed <= 1.5 {
        win_size / 4
    } else if max_speed <= 3.0 {
        win_size / 8
    } else {
        (win_size / 16).max(64)
    }
}

fn analyze_all_channels(channels: &[Vec<f32>], in_center: isize, st: &mut VocoderBuffers) {
    let half = st.win_size / 2;
    let src_start = in_center - half as isize;
    let in_len = channels[0].len();
    let interior = src_start >= 0 && (src_start as usize) + st.win_size <= in_len;
    let inv_ch = 1.0 / channels.len() as f64;
    st.curr_mag.fill(0.0);

    for (ch_idx, ch) in channels.iter().enumerate() {
        if interior {
            let start = src_start as usize;
            let (src_pairs, _) = ch[start..start + st.win_size].as_chunks::<2>();
            let (win_pairs, _) = st.window.as_chunks::<2>();
            for ((dst, s_pair), w_pair) in st
                .fft
                .buf
                .iter_mut()
                .zip(src_pairs.iter())
                .zip(win_pairs.iter())
            {
                *dst = Complex::new(
                    finite_or_zero(s_pair[0]) * w_pair[0],
                    finite_or_zero(s_pair[1]) * w_pair[1],
                );
            }
        } else {
            let in_len_i = in_len as isize;
            for (m, dst) in st.fft.buf.iter_mut().enumerate() {
                let n0 = m * 2;
                let i0 = src_start + n0 as isize;
                let i1 = i0 + 1;
                let s0 = if i0 >= 0 && i0 < in_len_i {
                    finite_or_zero(ch[i0 as usize])
                } else {
                    0.0
                };
                let s1 = if i1 >= 0 && i1 < in_len_i {
                    finite_or_zero(ch[i1 as usize])
                } else {
                    0.0
                };
                *dst = Complex::new(s0 * st.window[n0], s1 * st.window[n0 + 1]);
            }
        }

        let dst_spec = &mut st.curr_spec[ch_idx];
        st.fft.forward_packed(dst_spec);

        for (&val, mag_acc) in dst_spec.iter().zip(&mut st.curr_mag) {
            let pwr = (val.re as f64) * (val.re as f64) + (val.im as f64) * (val.im as f64);
            *mag_acc += pwr * inv_ch;
        }
    }
    for m in &mut st.curr_mag {
        *m = m.sqrt();
    }
}

fn detect_transient_reset(st: &mut VocoderBuffers, frame_idx: usize) -> bool {
    let k_lo = (st.num_bins / 16).max(4);
    let k_hi = ((st.num_bins * 3) / 4).min(st.num_bins);
    let mut pos_flux = 0.0f64;
    let mut prev_sum = 0.0f64;
    for k in k_lo..k_hi {
        pos_flux += (st.curr_mag[k] - st.prev_mag[k]).max(0.0);
        prev_sum += st.prev_mag[k];
    }
    let rel_flux = pos_flux / (prev_sum + 1e-6);
    let triggered = frame_idx > 2
        && st.transient_cooldown == 0
        && pos_flux > 1e-3
        && rel_flux > 0.65
        && st.flux_ema > 0.0
        && pos_flux > st.flux_ema * 2.8;
    st.flux_ema = if st.flux_ema <= 0.0 {
        pos_flux
    } else {
        0.85 * st.flux_ema + 0.15 * pos_flux
    };
    if triggered {
        st.transient_cooldown = 2;
    } else {
        st.transient_cooldown = st.transient_cooldown.saturating_sub(1);
    }
    triggered
}

fn update_peak_locked_rotations(st: &mut VocoderBuffers, ana_hop: f64, syn_hop: f64) {
    st.curr_rot.fill(0.0);
    st.peaks.clear();

    let last_inner = st.num_bins.saturating_sub(1);
    for k in 1..last_inner {
        let m = st.curr_mag[k];
        if m > 1e-9 && m >= st.curr_mag[k - 1] && m >= st.curr_mag[k + 1] {
            st.peaks.push(k);
        }
    }
    if st.peaks.is_empty() {
        return;
    }

    let win_f = st.win_size as f64;
    let num_peaks = st.peaks.len();
    let mut region_start = 1usize;

    for idx in 0..num_peaks {
        let p = st.peaks[idx];
        let region_end = if idx + 1 < num_peaks {
            find_valley(&st.curr_mag, p, st.peaks[idx + 1])
        } else {
            last_inner - 1
        };

        let peak_rot = compute_peak_rotation(st, p, ana_hop, syn_hop, win_f);
        for dst in &mut st.curr_rot[region_start..=region_end] {
            *dst = peak_rot;
        }
        region_start = region_end + 1;
    }
}

fn find_valley(mag: &[f64], p_left: usize, p_right: usize) -> usize {
    let mut best_k = usize::midpoint(p_left, p_right);
    let mut best_v = f64::INFINITY;
    for (k, &v) in mag.iter().enumerate().take(p_right).skip(p_left) {
        if v < best_v {
            best_v = v;
            best_k = k;
        }
    }
    best_k
}

fn compute_peak_rotation(
    st: &VocoderBuffers,
    peak_bin: usize,
    ana_hop: f64,
    syn_hop: f64,
    win_f: f64,
) -> f64 {
    if ana_hop < 1.0 {
        return weighted_prev_rotation(&st.prev_rot, &st.prev_mag, peak_bin);
    }

    // Energy-weighted Hermitian cross-channel product preserves exact phase advance even for
    // wide/anti-phase stereo material without L/R cancellation.
    let mut cross_re = 0.0f64;
    let mut cross_im = 0.0f64;
    for ch in 0..st.curr_spec.len() {
        let cur = st.curr_spec[ch][peak_bin];
        let prv = st.prev_spec[ch][peak_bin];
        cross_re += (cur.re as f64) * (prv.re as f64) + (cur.im as f64) * (prv.im as f64);
        cross_im += (cur.im as f64) * (prv.re as f64) - (cur.re as f64) * (prv.im as f64);
    }
    if cross_re * cross_re + cross_im * cross_im <= 1e-24 {
        return 0.0;
    }

    let raw_delta = cross_im.atan2(cross_re);
    let expected = TAU * (peak_bin as f64) * ana_hop / win_f;
    let dev = princarg(raw_delta - expected);
    let true_omega = (expected + dev) / ana_hop;
    let syn_advance = true_omega * syn_hop;
    let prev_r = weighted_prev_rotation(&st.prev_rot, &st.prev_mag, peak_bin);
    princarg(prev_r + syn_advance - raw_delta)
}

fn weighted_prev_rotation(prev_rot: &[f64], prev_mag: &[f64], peak_bin: usize) -> f64 {
    let lo = peak_bin.saturating_sub(1);
    let hi = (peak_bin + 1).min(prev_rot.len().saturating_sub(1));
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    for k in lo..=hi {
        let w = prev_mag[k];
        if w > 1e-12 {
            let (s, c) = prev_rot[k].sin_cos();
            re += w * c;
            im += w * s;
        }
    }
    if re * re + im * im <= 1e-24 {
        prev_rot[peak_bin]
    } else {
        im.atan2(re)
    }
}

fn synthesize_and_overlap_add(
    st: &mut VocoderBuffers,
    out_center: usize,
    output: &mut [Vec<f32>],
    norm: &mut [f32],
) {
    let win_size = st.win_size;
    let half = win_size / 2;
    let out_len = norm.len();
    let inv_n = 1.0 / win_size as f32;

    let n_start = half.saturating_sub(out_center);
    let n_end = win_size.min(out_len + half - out_center);
    if n_start >= n_end {
        return;
    }

    // Hoist shared phase-rotation trig once per frame across all channels.
    for (dst, &angle) in st.rot_phasor[1..half].iter_mut().zip(&st.curr_rot[1..half]) {
        let (sin_a, cos_a) = angle.sin_cos();
        *dst = Complex::new(cos_a as f32, sin_a as f32);
    }

    let full_interior = n_start == 0 && n_end == win_size;
    let out_start = out_center + n_start - half;
    let out_end = out_center + n_end - half;

    for (spec, dst_ch) in st.curr_spec.iter().zip(output.iter_mut()) {
        st.fft.inverse_rotated_packed(spec, &st.rot_phasor);

        if full_interior {
            let (dst_pairs, _) = dst_ch[out_start..out_end].as_chunks_mut::<2>();
            let (win_pairs, _) = st.window.as_chunks::<2>();
            for ((dst_pair, &c), w_pair) in
                dst_pairs.iter_mut().zip(&st.fft.buf).zip(win_pairs.iter())
            {
                dst_pair[0] += c.re * inv_n * w_pair[0];
                dst_pair[1] += c.im * inv_n * w_pair[1];
            }
        } else {
            for n in n_start..n_end {
                let c = st.fft.buf[n >> 1];
                let real_s = if (n & 1) == 0 { c.re } else { c.im };
                let out_idx = out_center + n - half;
                dst_ch[out_idx] += real_s * inv_n * st.window[n];
            }
        }
    }

    for (dst, &w) in norm[out_start..out_end]
        .iter_mut()
        .zip(&st.window[n_start..n_end])
    {
        *dst += w * w;
    }
}

fn normalize_ola(output: &mut [Vec<f32>], norm: &[f32]) {
    for ch in output.iter_mut() {
        for (sample, &w_sum) in ch.iter_mut().zip(norm.iter()) {
            *sample = if w_sum > 1e-6 {
                finite_or_zero(*sample / w_sum)
            } else {
                0.0
            };
        }
    }
}

#[inline]
fn princarg(phase: f64) -> f64 {
    let mut wrapped = (phase + PI).rem_euclid(TAU) - PI;
    if wrapped <= -PI {
        wrapped += TAU;
    }
    wrapped
}

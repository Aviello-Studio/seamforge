use std::f64::consts::TAU;

use rustfft::{FftPlanner, num_complex::Complex};

use super::filters::{
    analytic_signal, fill_damped_c1_forward, is_valid_planar, min_window_rms, mono_mix, rms_slice,
    rms_slice_f32, zero_phase_bandpass_20_120, zero_phase_bandpass_20_120_opt,
};
use super::types::{RmsJumpMetrics, SubBassContinuityMetrics};

fn classify_sub_bass_fft(signal: &[f64], sr: u32, max_full_rms: f64) -> bool {
    if signal.len() < 64 || sr == 0 || max_full_rms <= 1e-9 {
        return false;
    }
    let min_fft = (sr as f64 / 1.5).ceil() as usize;
    let n_fft = min_fft.next_power_of_two().clamp(32_768, 262_144);
    let used = signal.len().min(n_fft);
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];
    let mut win_sq_sum = 0.0f64;
    for i in 0..used {
        let w = 0.5 * (1.0 - (TAU * i as f64 / used as f64).cos());
        buf[i] = Complex::new(signal[i] * w, 0.0);
        win_sq_sum += w * w;
    }
    fft.process(&mut buf);

    let df = sr as f64 / n_fft as f64;
    let half = n_fft / 2;
    let res_hz = sr as f64 / used as f64;
    let f_low_max = (104.0 - 2.5 * res_hz).clamp(60.0, 92.0);
    let f_100_hi = if used as f64 >= 0.42 * sr as f64 {
        (104.0 - 1.0 * res_hz).clamp(96.0, 102.0)
    } else {
        103.5
    };
    let mut p_low = 0.0f64;
    let mut p_92_102 = 0.0f64;
    let mut p_104_125 = 0.0f64;
    // Parseval scaling for single-sided RMS from zero-padded windowed FFT
    let scale = 2.0 / (n_fft as f64 * win_sq_sum.max(1e-12));
    for (k, bin) in buf.iter().enumerate().take(half + 1).skip(1) {
        let f = k as f64 * df;
        let p = bin.norm_sqr() * scale;
        if (20.0..=f_low_max).contains(&f) {
            p_low += p;
        } else if f > f_low_max && f <= f_100_hi {
            p_92_102 += p;
        }
        if (104.0..=125.0).contains(&f) {
            p_104_125 += p;
        }
    }
    let rms_low = p_low.sqrt();
    let rms_100 = p_92_102.sqrt();
    let ratio_100 = if used as f64 >= 0.42 * sr as f64 {
        0.08
    } else {
        2.5
    };
    let has_under_92 =
        (rms_low >= 1e-3) && (rms_low / max_full_rms >= 0.04) && (p_low >= 0.01 * p_104_125);
    let has_100hz_sub = (rms_100 >= 1e-3)
        && (rms_100 / max_full_rms >= 0.05)
        && (p_92_102 >= ratio_100 * p_104_125);
    has_under_92 || has_100hz_sub
}

pub fn measure_sub_bass_continuity(
    channels: &[Vec<f32>],
    sample_rate: u32,
    fade_samples_hint: Option<usize>,
) -> SubBassContinuityMetrics {
    if !is_valid_planar(channels, 128, sample_rate) {
        return SubBassContinuityMetrics {
            sub_bass_present: false,
            wrap_phase_coherence: 1.0,
            cancellation_dip_db: 0.0,
            ref_sub_rms: 0.0,
            min_fade_sub_rms: 0.0,
        };
    }
    let n = channels[0].len();

    let pad_len = (0.25 * sample_rate as f64).round() as usize;
    let ctx_len = ((0.5 * sample_rate as f64).round() as usize)
        .min(n / 2)
        .max(64);
    let target_fft = ((0.20 * sample_rate as f64).round() as usize).next_power_of_two();
    let m_fft = target_fft
        .clamp(4096, 131_072)
        .min((2 * ctx_len).next_power_of_two())
        .max(256);
    let half_fft = m_fft / 2;
    let copy_left = half_fft.min(ctx_len);
    let max_omega = copy_left.saturating_sub(1).max(1);
    let m_omega =
        ((0.006 * sample_rate as f64).round() as usize).clamp(16usize.min(max_omega), max_omega);
    let m_eval =
        ((0.004 * sample_rate as f64).round() as usize).clamp(16usize.min(ctx_len), ctx_len);

    let mono = mono_mix(channels);
    let max_full_rms = channels
        .iter()
        .map(|ch| rms_slice_f32(ch))
        .fold(0.0f64, f64::max);
    let spec_ctx = ((0.50 * sample_rate as f64).round() as usize)
        .min(n / 2)
        .max(64);
    let tail_has_sub = classify_sub_bass_fft(&mono[n - spec_ctx..n], sample_rate, max_full_rms);
    let head_has_sub = classify_sub_bass_fft(&mono[0..spec_ctx], sample_rate, max_full_rms);

    let mut min_coherence = 1.0f64;
    for ch in channels {
        let tail_raw: Vec<f64> = ch[n - ctx_len..n].iter().map(|&s| s as f64).collect();
        let head_raw: Vec<f64> = ch[0..ctx_len].iter().map(|&s| s as f64).collect();

        // Filter tail and head separately so zero-phase filtering never smears a seam phase jump.
        let tail_filt = zero_phase_bandpass_20_120(&tail_raw, sample_rate, pad_len);
        let head_filt = zero_phase_bandpass_20_120(&head_raw, sample_rate, pad_len);

        // Extend tail with a C1 damped oscillator so the Hilbert transform stays clean up to N-1.
        let mut slice = vec![0.0f64; m_fft];
        slice[half_fft - copy_left..half_fft]
            .copy_from_slice(&tail_filt[tail_filt.len() - copy_left..]);
        fill_damped_c1_forward(&mut slice[half_fft..], &tail_filt, sample_rate);

        let z = analytic_signal(&slice);
        let c_loc = half_fft;

        let mut phase_acc = Complex::new(0.0, 0.0);
        for k in (c_loc - m_omega)..(c_loc - 1) {
            phase_acc += z[k + 1] * z[k].conj();
        }
        let omega_hat = phase_acc.im.atan2(phase_acc.re);
        let z_ref = z[c_loc - 1];

        let mut num = 0.0f64;
        let mut den_actual = 0.0f64;
        let mut den_pred = 0.0f64;
        for (k, &actual) in head_filt.iter().take(m_eval).enumerate() {
            let angle = omega_hat * (k + 1) as f64;
            let pred = (z_ref * Complex::new(angle.cos(), angle.sin())).re;
            num += actual * pred;
            den_actual += actual * actual;
            den_pred += pred * pred;
        }

        let denom = (den_actual * den_pred).sqrt();
        let rho = if denom > 1e-12 {
            (num / denom).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_coherence = min_coherence.min(rho);
    }

    let max_zone = (n / 3).max(1);
    let min_zone = 64usize.min(max_zone);
    let zone = fade_samples_hint
        .unwrap_or((0.12 * sample_rate as f64) as usize)
        .clamp(min_zone, max_zone);
    let max_ref = (n / 4).max(1);
    let min_ref = 32usize.min(max_ref);
    let ref_len = ((0.040 * sample_rate as f64).round() as usize).clamp(min_ref, max_ref);
    let pre_zone_start = n.saturating_sub(zone + ref_len);
    let ctx_tail_start = pre_zone_start.saturating_sub((0.30 * sample_rate as f64) as usize);
    let head_ctx_len = (ref_len + (0.30 * sample_rate as f64) as usize).min(n);

    let filtered_tail =
        zero_phase_bandpass_20_120_opt(&mono[ctx_tail_start..n], sample_rate, pad_len, false);
    let filtered_head =
        zero_phase_bandpass_20_120_opt(&mono[0..head_ctx_len], sample_rate, pad_len, false);

    let tail_len = filtered_tail.len();
    let zone_start_in_filt = tail_len - zone;
    let pre_ref_start = tail_len.saturating_sub(zone + ref_len);
    let pre_ref_rms = rms_slice(&filtered_tail[pre_ref_start..zone_start_in_filt]);
    let post_ref_rms = rms_slice(&filtered_head[0..ref_len]);
    let ref_sub_rms = pre_ref_rms.min(post_ref_rms);

    let min_win = 16usize.min(zone);
    let win_fade = ((0.022 * sample_rate as f64).round() as usize).clamp(min_win, zone);
    let step = (win_fade / 8).max(1);
    let margin = (zone as f64 * 0.15).round() as usize;
    let scan_start = zone_start_in_filt + margin;
    let scan_end = tail_len.saturating_sub(margin);
    let min_fade_sub_rms = min_window_rms(&filtered_tail, scan_start, scan_end, win_fade, step)
        .or_else(|| min_window_rms(&filtered_tail, zone_start_in_filt, tail_len, win_fade, step))
        .unwrap_or(ref_sub_rms);

    let cancellation_dip_db =
        (20.0 * (ref_sub_rms.max(1e-6) / min_fade_sub_rms.max(1e-6)).log10()).max(0.0);
    let sub_bass_present = (ref_sub_rms >= 1e-3)
        && (ref_sub_rms / max_full_rms.max(1e-9) >= 0.05)
        && tail_has_sub
        && head_has_sub;

    SubBassContinuityMetrics {
        sub_bass_present,
        wrap_phase_coherence: min_coherence,
        cancellation_dip_db,
        ref_sub_rms,
        min_fade_sub_rms,
    }
}

pub fn measure_sub_bass_slice_correlation(
    tail: &[Vec<f32>],
    head: &[Vec<f32>],
    sample_rate: u32,
) -> f64 {
    if tail.is_empty() || tail.len() != head.len() || sample_rate == 0 {
        return 0.0;
    }
    let len = tail
        .iter()
        .chain(head.iter())
        .map(Vec::len)
        .min()
        .unwrap_or(0);
    if len < 32
        || tail.iter().any(|c| c[..len].iter().any(|s| !s.is_finite()))
        || head.iter().any(|c| c[..len].iter().any(|s| !s.is_finite()))
    {
        return 0.0;
    }
    let pad = (0.25 * sample_rate as f64).round() as usize;
    let mut min_corr = 1.0f64;
    for (tc, hc) in tail.iter().zip(head.iter()) {
        let t_f64: Vec<f64> = tc[..len].iter().map(|&x| x as f64).collect();
        let h_f64: Vec<f64> = hc[..len].iter().map(|&x| x as f64).collect();
        let ft = zero_phase_bandpass_20_120(&t_f64, sample_rate, pad);
        let fh = zero_phase_bandpass_20_120(&h_f64, sample_rate, pad);
        let mean_t = ft.iter().sum::<f64>() / len as f64;
        let mean_h = fh.iter().sum::<f64>() / len as f64;
        let mut num = 0.0;
        let mut dt = 0.0;
        let mut dh = 0.0;
        for i in 0..len {
            let a = ft[i] - mean_t;
            let b = fh[i] - mean_h;
            num += a * b;
            dt += a * a;
            dh += b * b;
        }
        let denom = (dt * dh).sqrt();
        let corr = if denom > 1e-12 {
            (num / denom).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_corr = min_corr.min(corr);
    }
    min_corr
}

pub(super) fn compare_rms_windows(
    channels: &[Vec<f32>],
    mono: &[f64],
    a_start: usize,
    b_start: usize,
    w: usize,
) -> f64 {
    let rms_a = rms_slice(&mono[a_start..a_start + w]).max(1e-5);
    let rms_b = rms_slice(&mono[b_start..b_start + w]).max(1e-5);
    let mut max_db = (20.0 * (rms_b / rms_a).log10()).abs();
    for ch in channels {
        let ca = rms_slice_f32(&ch[a_start..a_start + w]).max(1e-5);
        let cb = rms_slice_f32(&ch[b_start..b_start + w]).max(1e-5);
        max_db = max_db.max((20.0 * (cb / ca).log10()).abs());
    }
    max_db
}

pub fn measure_rms_jump_db(channels: &[Vec<f32>], sample_rate: u32) -> RmsJumpMetrics {
    if !is_valid_planar(channels, 4, sample_rate) {
        return RmsJumpMetrics {
            jump_25ms_db: 0.0,
            jump_100ms_db: 0.0,
            pre_dbfs: -100.0,
            post_dbfs: -100.0,
        };
    }
    let n = channels[0].len();

    let mono = mono_mix(channels);
    let max_w = (n / 2).max(1);
    let min_w = 2usize.min(max_w);
    let compute_jump = |win_sec: f64| -> (f64, f64, f64) {
        let w = ((win_sec * sample_rate as f64).round() as usize).clamp(min_w, max_w);
        let pre_m = rms_slice(&mono[n - w..n]).max(1e-5);
        let post_m = rms_slice(&mono[0..w]).max(1e-5);
        let max_db = compare_rms_windows(channels, &mono, n - w, 0, w);
        (max_db, 20.0 * pre_m.log10(), 20.0 * post_m.log10())
    };

    let (jump_25ms_db, _, _) = compute_jump(0.025);
    let (jump_100ms_db, pre_dbfs, post_dbfs) = compute_jump(0.100);

    RmsJumpMetrics {
        jump_25ms_db,
        jump_100ms_db,
        pre_dbfs,
        post_dbfs,
    }
}

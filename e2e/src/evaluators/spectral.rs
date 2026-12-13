use std::f64::consts::TAU;

use rustfft::{FftPlanner, num_complex::Complex};

pub(super) fn welch_power_spectrum(samples: &[f64], n_fft: usize) -> Vec<f64> {
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let half = n_fft / 2 + 1;
    let mut acc = vec![0.0f64; half];

    let starts: Vec<usize> = if samples.len() >= n_fft + n_fft / 2 {
        vec![0, samples.len() - n_fft]
    } else {
        vec![0]
    };
    let count = starts.len() as f64;
    let hann: Vec<f64> = (0..n_fft)
        .map(|i| 0.5 * (1.0 - (TAU * i as f64 / n_fft as f64).cos()))
        .collect();
    let norm: f64 = hann.iter().map(|w| w * w).sum::<f64>().max(1.0);

    for start in starts {
        let mut buf: Vec<Complex<f64>> = (0..n_fft)
            .map(|i| {
                let s = samples.get(start + i).copied().unwrap_or(0.0);
                Complex::new(s * hann[i], 0.0)
            })
            .collect();
        fft.process(&mut buf);
        for (k, c) in buf.iter().take(half).enumerate() {
            acc[k] += c.norm_sqr() / (norm * count);
        }
    }
    acc
}

pub(super) fn log_band_profile(
    power: &[f64],
    sr: u32,
    n_fft: usize,
    f_min: f64,
    f_max: f64,
    num_bands: usize,
) -> Vec<f64> {
    let df = sr as f64 / n_fft as f64;
    let half = power.len();
    let mut profile = Vec::with_capacity(num_bands);
    let log_min = f_min.ln();
    let log_max = f_max.max(f_min + 1.0).ln();
    let total_p: f64 = power.iter().sum();
    let floor = (total_p * 1e-6).max(1e-8);

    for b in 0..num_bands {
        let f0 = (log_min + (log_max - log_min) * (b as f64 / num_bands as f64)).exp();
        let f1 = (log_min + (log_max - log_min) * ((b + 1) as f64 / num_bands as f64)).exp();
        let k0 = ((f0 / df).floor() as usize).clamp(1, half - 1);
        let k1 = ((f1 / df).ceil() as usize).clamp(k0 + 1, half);
        let mean_p = power[k0..k1].iter().sum::<f64>() / (k1 - k0) as f64;
        profile.push(10.0 * (floor + mean_p).log10());
    }
    profile
}

pub(super) fn compare_log_profiles(pre: &[f64], post: &[f64]) -> (f64, f64, f64) {
    let n = pre.len().min(post.len()).max(1);
    let mean_pre = pre.iter().take(n).sum::<f64>() / n as f64;
    let mean_post = post.iter().take(n).sum::<f64>() / n as f64;

    let mut sum_raw_sq = 0.0;
    let mut sum_shape_sq = 0.0;
    let mut dot = 0.0;
    let mut norm_pre = 0.0;
    let mut norm_post = 0.0;

    for i in 0..n {
        let raw_diff = pre[i] - post[i];
        sum_raw_sq += raw_diff * raw_diff;

        let a = pre[i] - mean_pre;
        let b = post[i] - mean_post;
        let shape_diff = a - b;
        sum_shape_sq += shape_diff * shape_diff;
        dot += a * b;
        norm_pre += a * a;
        norm_post += b * b;
    }

    let shape_db = (sum_shape_sq / n as f64).sqrt();
    let raw_db = (sum_raw_sq / n as f64).sqrt();
    let denom = (norm_pre * norm_post).sqrt();
    let cosine_dist = if denom > 1e-12 {
        (1.0 - (dot / denom).clamp(-1.0, 1.0)).max(0.0)
    } else {
        0.0
    };
    (shape_db, raw_db, cosine_dist)
}

pub(super) fn compare_spectral_slices_with_min(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
    full_f_min: f64,
) -> (f64, f64) {
    let pa = welch_power_spectrum(a, n_fft);
    let pb = welch_power_spectrum(b, n_fft);
    let voc_a = log_band_profile(&pa, sample_rate, n_fft, 300.0, 3400.0, 16);
    let voc_b = log_band_profile(&pb, sample_rate, n_fft, 300.0, 3400.0, 16);
    let (voc_shape, _, _) = compare_log_profiles(&voc_a, &voc_b);

    let f_top = 16_000.0f64.min(0.45 * sample_rate as f64);
    let full_a = log_band_profile(&pa, sample_rate, n_fft, full_f_min, f_top, 24);
    let full_b = log_band_profile(&pb, sample_rate, n_fft, full_f_min, f_top, 24);
    let (full_shape, _, _) = compare_log_profiles(&full_a, &full_b);
    (voc_shape, full_shape)
}

pub(super) fn compare_spectral_slices(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
) -> (f64, f64) {
    compare_spectral_slices_with_min(a, b, sample_rate, n_fft, 20.0)
}

pub(super) fn compare_spectral_range(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
    f_min: f64,
    f_max: f64,
    n_bands: usize,
) -> f64 {
    let pa = welch_power_spectrum(a, n_fft);
    let pb = welch_power_spectrum(b, n_fft);
    let prof_a = log_band_profile(&pa, sample_rate, n_fft, f_min, f_max, n_bands);
    let prof_b = log_band_profile(&pb, sample_rate, n_fft, f_min, f_max, n_bands);
    let (shape, _, _) = compare_log_profiles(&prof_a, &prof_b);
    shape
}

pub(super) fn band_rms_range(
    samples: &[f64],
    sr: u32,
    n_fft: usize,
    f_min: f64,
    f_max: f64,
) -> f64 {
    if samples.is_empty() || sr == 0 || n_fft < 2 {
        return 0.0;
    }
    let p = welch_power_spectrum(samples, n_fft);
    let df = sr as f64 / n_fft as f64;
    let scale = 2.0 / n_fft as f64;
    let mut sum_p = 0.0f64;
    for (k, &pk) in p.iter().enumerate().skip(1) {
        let f = k as f64 * df;
        if f >= f_min && f <= f_max {
            sum_p += pk * scale;
        }
    }
    sum_p.sqrt()
}

pub(super) fn band_rms_500_3400(samples: &[f64], sr: u32, n_fft: usize) -> f64 {
    band_rms_range(samples, sr, n_fft, 500.0, 3400.0)
}

pub(super) fn smooth_and_center_circular(raw: &[f64]) -> (Vec<f64>, f64) {
    let m_frames = raw.len();
    let mut onsets = Vec::with_capacity(m_frames);
    for m in 0..m_frames {
        let prev = (m + m_frames - 1) % m_frames;
        let next = (m + 1) % m_frames;
        onsets.push(0.25 * raw[prev] + 0.50 * raw[m] + 0.25 * raw[next]);
    }
    let mean_o = onsets.iter().sum::<f64>() / m_frames as f64;
    let centered: Vec<f64> = onsets.iter().map(|&o| o - mean_o).collect();
    let var: f64 = centered.iter().map(|&o| o * o).sum();
    (centered, var)
}

pub(super) fn circular_acf_at(env: &[f64], var: f64, tau: usize) -> f64 {
    let m_frames = env.len();
    let mut num = 0.0;
    for m in 0..m_frames {
        num += env[m] * env[(m + tau) % m_frames];
    }
    num / var
}

pub(super) fn circular_onset_envelope(mono: &[f64], sample_rate: u32) -> (Vec<f64>, f64, f64) {
    let hop = ((0.010 * sample_rate as f64).round() as usize).max(1);
    let win = ((0.035 * sample_rate as f64).round() as usize).max(hop);
    let m_frames = mono.len() / hop;
    if m_frames < 8 {
        return (Vec::new(), 0.0, hop as f64 / sample_rate as f64);
    }
    let hann: Vec<f64> = (0..win)
        .map(|k| 0.5 * (1.0 - (TAU * k as f64 / win as f64).cos()))
        .collect();
    let hann_sum: f64 = hann.iter().sum::<f64>().max(1e-9);
    let energies: Vec<f64> = (0..m_frames)
        .map(|m| {
            let start = m * hop;
            let mut sum_sq = 0.0;
            for k in 0..win {
                let s = mono[(start + k) % mono.len()];
                sum_sq += hann[k] * s * s;
            }
            (sum_sq / hann_sum).sqrt()
        })
        .collect();
    let raw_onsets: Vec<f64> = (0..m_frames)
        .map(|m| {
            let prev = (m + m_frames - 1) % m_frames;
            ((1e-5 + energies[m]).ln() - (1e-5 + energies[prev]).ln()).max(0.0)
        })
        .collect();
    let (centered, var) = smooth_and_center_circular(&raw_onsets);
    (centered, var, hop as f64 / sample_rate as f64)
}

pub(super) fn circular_multiband_flux_envelope(
    mono: &[f64],
    sample_rate: u32,
) -> (Vec<f64>, f64, f64) {
    let hop = ((0.010 * sample_rate as f64).round() as usize).max(1);
    let win = ((0.046 * sample_rate as f64).round() as usize).max(hop);
    let m_frames = mono.len() / hop;
    let hop_sec = hop as f64 / sample_rate.max(1) as f64;
    if m_frames < 8 || sample_rate == 0 {
        return (Vec::new(), 0.0, hop_sec);
    }

    let n_fft = win.next_power_of_two().max(256);
    let half = n_fft / 2;
    let df = sample_rate as f64 / n_fft as f64;
    let f_top = (0.48 * sample_rate as f64).max(2500.0);
    let band_bounds: [(usize, usize); 4] = [
        (20.0, 150.0),
        (150.0, 600.0),
        (600.0, 2500.0),
        (2500.0, f_top),
    ]
    .map(|(f0, f1)| {
        let k0 = (f0 / df).floor().max(1.0) as usize;
        let k1 = (f1 / df).ceil().min((half + 1) as f64) as usize;
        (k0.min(half + 1), k1.min(half + 1))
    });

    let hann: Vec<f64> = (0..win)
        .map(|k| 0.5 * (1.0 - (TAU * k as f64 / win as f64).cos()))
        .collect();
    let hann_sum = hann.iter().sum::<f64>().max(1e-9);

    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];

    let mut compute_frame_log_mag = |frame_idx: usize, out: &mut [f64]| {
        let start = frame_idx * hop;
        for k in 0..win {
            buf[k] = Complex::new(mono[(start + k) % mono.len()] * hann[k], 0.0);
        }
        for slot in &mut buf[win..n_fft] {
            *slot = Complex::new(0.0, 0.0);
        }
        fft.process(&mut buf);
        for k in 1..=half {
            out[k] = (1e-4 + buf[k].norm() / hann_sum).ln();
        }
    };

    let mut prev_mag = vec![0.0f64; half + 1];
    let mut curr_mag = vec![0.0f64; half + 1];
    compute_frame_log_mag(m_frames - 1, &mut prev_mag);

    let mut band_flux = vec![vec![0.0f64; m_frames]; 4];
    for m in 0..m_frames {
        compute_frame_log_mag(m, &mut curr_mag);
        for (flux_band, &(k0, k1)) in band_flux.iter_mut().zip(band_bounds.iter()) {
            if k0 < k1 {
                let mut acc = 0.0f64;
                for k in k0..k1 {
                    let d = curr_mag[k] - prev_mag[k];
                    if d > 0.0 {
                        acc += d;
                    }
                }
                flux_band[m] = acc / (k1 - k0) as f64;
            }
        }
        std::mem::swap(&mut prev_mag, &mut curr_mag);
    }

    let mut combined = vec![0.0f64; m_frames];
    for flux in &band_flux {
        let rms_b = (flux.iter().map(|&v| v * v).sum::<f64>() / m_frames as f64).sqrt();
        if rms_b > 1e-4 {
            for (dst, &v) in combined.iter_mut().zip(flux.iter()) {
                *dst += v / rms_b;
            }
        }
    }

    let (centered, var) = smooth_and_center_circular(&combined);
    (centered, var, hop_sec)
}

pub(super) fn infer_beats_per_bar(
    mono: &[f64],
    sample_rate: u32,
    bpm: f64,
    min_margin: usize,
) -> usize {
    let n = mono.len();
    let beat_sec = 60.0 / bpm;
    let beat_frames = (beat_sec * sample_rate as f64).round() as usize;
    let duration_sec = n as f64 / sample_rate as f64;
    let total_beats = duration_sec / beat_sec;
    let (centered, var, hop_sec) = circular_onset_envelope(mono, sample_rate);
    let m_frames = centered.len();
    if var <= 1e-12 || m_frames < 8 {
        return 4;
    }

    let candidates = [4usize, 3, 2, 6, 5, 7, 8, 9, 11, 12];
    let mut best_m = 4usize;
    let mut best_score = f64::NEG_INFINITY;
    for &m in &candidates {
        let bar_f = m * beat_frames;
        if bar_f < min_margin || bar_f + min_margin > n {
            continue;
        }
        let bars = total_beats / m as f64;
        if bars.round() < 2.0 || (bars - bars.round()).abs() * m as f64 > 0.25 {
            continue;
        }
        let bar_sec = m as f64 * beat_sec;
        let t_min = ((bar_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
        let t_max = ((bar_sec * 1.03) / hop_sec)
            .ceil()
            .min((m_frames - 1) as f64) as usize;
        if t_min > t_max {
            continue;
        }
        let acf = (t_min..=t_max)
            .map(|tau| circular_acf_at(&centered, var, tau))
            .fold(-1.0f64, f64::max);
        if acf > best_score + 0.03 {
            best_score = acf;
            best_m = m;
        }
    }
    best_m
}

pub(super) fn shifted_ref_end(
    r: usize,
    shift: isize,
    ctx: usize,
    fade: usize,
    use_fade: bool,
    n: usize,
) -> Option<usize> {
    let rr = usize::try_from(r as isize + shift).ok()?;
    let ref_end = if use_fade {
        rr.checked_sub(ctx + fade).map(|_| rr - fade)?
    } else if rr >= ctx {
        rr
    } else {
        return None;
    };
    (ref_end <= n).then_some(ref_end)
}

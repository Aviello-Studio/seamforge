use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use rustfft::{FftPlanner, num_complex::Complex};

use super::*;

fn make_sine(freq_hz: f64, sr: u32, dur_sec: f64, phase_rad: f64) -> Vec<f32> {
    let len = (sr as f64 * dur_sec).round() as usize;
    (0..len)
        .map(|i| (0.6 * (2.0 * PI * freq_hz * i as f64 / sr as f64 + phase_rad).sin()) as f32)
        .collect()
}

/// Estimates dominant spectral peak frequency in Hz via Hann-windowed FFT + parabolic refinement.
fn dominant_frequency_hz(signal: &[f32], sr: u32) -> f64 {
    let n = 16_384usize
        .min(signal.len().next_power_of_two() / 2)
        .max(1024);
    let start = signal.len().saturating_sub(n) / 2;
    let slice = &signal[start..(start + n).min(signal.len())];
    let mut buf = vec![Complex::new(0.0f64, 0.0f64); n];
    for (i, &s) in slice.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
        buf[i] = Complex::new(s as f64 * w, 0.0);
    }
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n);
    fft.process(&mut buf);

    let half = n / 2;
    let mut best_k = 1usize;
    let mut best_mag = -1.0f64;
    for (k, c) in buf.iter().enumerate().take(half).skip(1) {
        let m = c.norm();
        if m > best_mag {
            best_mag = m;
            best_k = k;
        }
    }
    let y0 = buf[best_k.saturating_sub(1)].norm().max(1e-12).ln();
    let y1 = buf[best_k].norm().max(1e-12).ln();
    let y2 = buf[(best_k + 1).min(half - 1)].norm().max(1e-12).ln();
    let denom = y0 - 2.0 * y1 + y2;
    let delta = if denom.abs() > 1e-12 {
        (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    (best_k as f64 + delta) * sr as f64 / n as f64
}

fn pearson_corr(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    let mean_a = a[..n].iter().map(|&v| v as f64).sum::<f64>() / n as f64;
    let mean_b = b[..n].iter().map(|&v| v as f64).sum::<f64>() / n as f64;
    let mut num = 0.0f64;
    let mut da = 0.0f64;
    let mut db = 0.0f64;
    for i in 0..n {
        let x = a[i] as f64 - mean_a;
        let y = b[i] as f64 - mean_b;
        num += x * y;
        da += x * x;
        db += y * y;
    }
    let denom = (da * db).sqrt();
    if denom <= 1e-12 { 0.0 } else { num / denom }
}

#[test]
fn bypass_is_bit_identical_for_finite_audio() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let l = make_sine(440.0, sr, 0.5, 0.0);
    let r = make_sine(660.0, sr, 0.5, 0.7);
    let out = time_stretch_pitch_shift(&[l.clone(), r.clone()], sr, 1.0, 0.0, &cancel)?;
    assert_eq!(out[0], l);
    assert_eq!(out[1], r);
    Ok(())
}

#[test]
fn time_stretch_preserves_440hz_pitch_and_exact_length() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let sine = make_sine(440.0, sr, 1.5, 0.0);
    let input = vec![sine.clone(), sine];

    for speed in [0.85f64, 1.20f64] {
        let out = time_stretch_pitch_shift(&input, sr, speed, 0.0, &cancel)?;
        let expected_len = (input[0].len() as f64 / speed).round();
        let len_err_pct = ((out[0].len() as f64 - expected_len).abs() / expected_len) * 100.0;
        assert!(
            len_err_pct <= 1.0,
            "speed={speed}: length error {len_err_pct:.3}% exceeded 1%"
        );

        let freq = dominant_frequency_hz(&out[0], sr);
        assert!(
            (freq - 440.0).abs() <= 2.0,
            "speed={speed}: expected 440 Hz +/- 2 Hz, got {freq:.2} Hz"
        );
        assert!(out.iter().all(|ch| ch.iter().all(|s| s.is_finite())));
    }
    Ok(())
}

#[test]
fn pitch_shift_preserves_duration_and_shifts_frequency_accurately() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let sine = make_sine(440.0, sr, 1.5, 0.0);
    let input = vec![sine.clone(), sine];

    for (semitones, expected_hz) in [(2.0f64, 493.883f64), (-3.0f64, 369.994f64)] {
        let out = time_stretch_pitch_shift(&input, sr, 1.0, semitones, &cancel)?;
        assert_eq!(
            out[0].len(),
            input[0].len(),
            "pitch shift with speed=1.0 must preserve exact frame count"
        );
        let freq = dominant_frequency_hz(&out[0], sr);
        assert!(
            (freq - expected_hz).abs() <= 3.0,
            "semitones={semitones}: expected {expected_hz:.2} Hz +/- 3 Hz, got {freq:.2} Hz"
        );
        assert!(out.iter().all(|ch| ch.iter().all(|s| s.is_finite())));
    }
    Ok(())
}

#[test]
fn stereo_correlated_signal_keeps_high_lr_correlation() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let len = (sr as f64 * 1.5).round() as usize;
    let mut left = vec![0.0f32; len];
    let mut right = vec![0.0f32; len];
    for i in 0..len {
        let t = i as f64 / sr as f64;
        let common = 0.45 * (2.0 * PI * 220.0 * t).sin()
            + 0.30 * (2.0 * PI * 330.0 * t).sin()
            + 0.20 * (2.0 * PI * 554.37 * t).sin();
        let side = 0.08 * (2.0 * PI * 660.0 * t + 0.4).sin();
        left[i] = (common + side) as f32;
        right[i] = (common - side) as f32;
    }

    let out = time_stretch_pitch_shift(&[left, right], sr, 1.10, 0.0, &cancel)?;
    let margin = sr as usize / 10;
    let corr = pearson_corr(
        &out[0][margin..out[0].len() - margin],
        &out[1][margin..out[1].len() - margin],
    );
    assert!(
        corr >= 0.92,
        "expected stereo L/R correlation >= 0.92, got {corr:.4}"
    );
    Ok(())
}

#[test]
fn tempo_ramp_matches_exact_integral_and_stays_clean() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let sine = make_sine(330.0, sr, 2.0, 0.0);
    let input = vec![sine.clone(), sine];

    let out = time_stretch_tempo_ramp(&input, sr, 1.0, 1.15, 0.0, &cancel)?;

    let expected_len = input[0].len() as f64 * (1.15f64 / 1.0).ln() / (1.15 - 1.0);
    let err_pct = ((out[0].len() as f64 - expected_len).abs() / expected_len) * 100.0;
    assert!(
        err_pct <= 2.0,
        "tempo ramp length error {err_pct:.3}% exceeded 2%"
    );

    for ch in &out {
        for &s in ch {
            assert!(s.is_finite(), "tempo ramp emitted non-finite sample");
            assert!(s.abs() <= 1.05, "tempo ramp clipped sample: {s}");
        }
    }
    Ok(())
}

#[test]
fn invalid_params_and_cancellation_fail_cleanly() {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let ch = vec![make_sine(440.0, sr, 0.2, 0.0)];

    for (speed, st) in [
        (0.4, 0.0),
        (2.1, 0.0),
        (f64::NAN, 0.0),
        (1.0, 13.0),
        (1.0, -13.0),
    ] {
        let err = time_stretch_pitch_shift(&ch, sr, speed, st, &cancel);
        assert!(matches!(err, Err(AppError::InvalidRange(_))));
    }

    let cancelled = AtomicBool::new(true);
    let err = time_stretch_pitch_shift(&ch, sr, 1.1, 0.0, &cancelled);
    assert!(matches!(err, Err(AppError::Cancelled)));
}

#[test]
fn short_buffer_tempo_ramp_never_overflows() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    for len in [1usize, 10, 64] {
        let ch = vec![vec![0.25f32; len]; 2];
        let out = time_stretch_tempo_ramp(&ch, sr, 0.5, 2.0, 0.0, &cancel)?;
        assert!(!out[0].is_empty());
        assert!(out.iter().all(|c| c.iter().all(|s| s.is_finite())));
    }
    Ok(())
}

use std::f64::consts::PI;

use super::*;

fn make_sine(freq_hz: f64, amplitude: f64, sr: u32, dur_sec: f64) -> Vec<f32> {
    let len = (sr as f64 * dur_sec).round() as usize;
    (0..len)
        .map(|i| (amplitude * (2.0 * PI * freq_hz * i as f64 / sr as f64).sin()) as f32)
        .collect()
}

#[test]
fn integrated_lufs_matches_bs1770_calibration_and_linearity() {
    for sr in [44_100u32, 48_000, 96_000] {
        // EBU Tech 3341 / BS.1770-4 reference: 1 kHz stereo 0 dBFS peak sine -> ~0.0 LUFS.
        let full_l = make_sine(1000.0, 1.0, sr, 2.0);
        let full_stereo = vec![full_l.clone(), full_l.clone()];
        let lufs_0db = integrated_lufs(&full_stereo, sr);
        assert!(
            lufs_0db.abs() < 0.25,
            "sr={sr}: expected ~0.0 LUFS for 0 dBFS stereo 1 kHz sine, got {lufs_0db}"
        );

        // Mono 1 kHz 0 dBFS peak sine -> ~-3.01 LUFS.
        let lufs_mono = integrated_lufs(&[full_l], sr);
        assert!(
            (lufs_mono - (-3.01)).abs() < 0.25,
            "sr={sr}: expected ~-3.01 LUFS for 0 dBFS mono 1 kHz sine, got {lufs_mono}"
        );

        // -20 dBFS stereo sine -> exact -20.0 LU delta below 0 dBFS.
        let minus20_amp = 10.0f64.powf(-20.0 / 20.0);
        let quiet_l = make_sine(1000.0, minus20_amp, sr, 2.0);
        let lufs_m20 = integrated_lufs(&[quiet_l.clone(), quiet_l], sr);
        let delta = lufs_m20 - lufs_0db;
        assert!(
            (delta - (-20.0)).abs() < 0.05,
            "sr={sr}: expected exact -20.0 LU delta, got {delta}"
        );
        assert!(
            (lufs_m20 - (-20.0)).abs() < 0.25,
            "sr={sr}: expected ~-20.0 LUFS, got {lufs_m20}"
        );
    }

    for sr in [8_000u32, 192_000] {
        let amp = 10.0f64.powf(-23.0 / 20.0);
        let ch = make_sine(1000.0, amp, sr, 1.5);
        let lufs = integrated_lufs(&[ch.clone(), ch], sr);
        assert!(
            (lufs - (-23.0)).abs() < 0.5,
            "sr={sr}: expected ~-23.0 LUFS, got {lufs}"
        );
    }
}

#[test]
fn integrated_lufs_silence_and_relative_gate() {
    let sr = 48_000u32;
    assert_eq!(integrated_lufs(&[vec![0.0; sr as usize]], sr), -70.0);
    assert_eq!(integrated_lufs(&[], sr), -70.0);
    assert_eq!(integrated_lufs(&[vec![0.5; 100]], 0), -70.0);

    // 4 s of -14 dBFS followed by 4 s of -30 dBFS (above -70 abs gate, excluded by -10 LU rel gate).
    let loud_amp = 10.0f64.powf(-14.0 / 20.0);
    let quiet_amp = 10.0f64.powf(-30.0 / 20.0);
    let mut ch = make_sine(1000.0, loud_amp, sr, 4.0);
    ch.extend(make_sine(1000.0, quiet_amp, sr, 4.0));
    let lufs = integrated_lufs(&[ch.clone(), ch], sr);
    assert!(
        (lufs - (-14.0)).abs() < 0.5,
        "relative gate should exclude -30 LUFS tail, got {lufs}"
    );
}

#[test]
fn loudness_match_gain_clamps_properly() {
    let g = compute_loudness_match_gain(-20.0, -14.0, 6.0, 12.0);
    assert!((g - 10.0f32.powf(6.0 / 20.0)).abs() < 1e-5);

    let g_clamped = compute_loudness_match_gain(-30.0, -14.0, 6.0, 12.0);
    assert!((g_clamped - 10.0f32.powf(6.0 / 20.0)).abs() < 1e-5);

    let g_cut = compute_loudness_match_gain(-4.0, -24.0, 6.0, 12.0);
    assert!((g_cut - 10.0f32.powf(-12.0 / 20.0)).abs() < 1e-5);

    assert_eq!(compute_loudness_match_gain(-70.0, -14.0, 12.0, 12.0), 1.0);
    assert_eq!(
        compute_loudness_match_gain(f32::NAN, -14.0, 12.0, 12.0),
        1.0
    );
}

#[test]
fn soft_limiter_enforces_ceiling_and_preserves_stereo_balance() {
    let sr = 48_000u32;
    let hot_gain = 10.0f64.powf(6.0 / 20.0);
    let left = make_sine(440.0, hot_gain, sr, 0.5);
    let right: Vec<f32> = left.iter().map(|&v| v * 0.5).collect();
    let mut stereo = vec![left, right];
    stereo[0][100] = f32::NAN;
    stereo[1][200] = f32::INFINITY;

    apply_soft_limiter(&mut stereo, sr, -1.0);

    let ceiling = 10.0f32.powf(-1.0 / 20.0);
    for ch in &stereo {
        for &s in ch {
            assert!(s.is_finite(), "limiter produced non-finite sample");
            assert!(
                s.abs() <= ceiling + 1e-3,
                "sample {} exceeded ceiling {}",
                s.abs(),
                ceiling
            );
        }
    }

    let mut ratio_errs = 0usize;
    let mut checked = 0usize;
    let skip = sr as usize / 10;
    for (&l, &r) in stereo[0][skip..].iter().zip(&stereo[1][skip..]) {
        if l.abs() > 0.1 {
            checked += 1;
            if ((r / l) - 0.5).abs() > 1e-4 {
                ratio_errs += 1;
            }
        }
    }
    assert!(checked > 1000);
    assert_eq!(ratio_errs, 0, "limiter altered L/R stereo balance");
}

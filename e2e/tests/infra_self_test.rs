use std::f64::consts::TAU;
use std::time::Instant;

use rustfft::{FftPlanner, num_complex::Complex};
use seamforge_e2e::evaluators::{
    AuditExpectation, AuditProfile, audit_rendered_loop_wav, audit_wav_file,
    measure_sub_bass_slice_correlation,
};
use seamforge_e2e::fixtures::{
    DeterministicRng, ExpectedRegime, FixtureSpec, PlantedDefect, TempWav, WavEncoding,
    generate_fixture, generate_rendered_loop_fixture, read_wav,
};

fn rms(s: &[f32]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let sum: f64 = s.iter().map(|&x| (x as f64) * (x as f64)).sum();
    (sum / s.len() as f64).sqrt()
}

fn lowpass_rms_under_120hz(s: &[f32], sr: u32) -> f64 {
    // Simple FFT bin energy in 20..120 Hz
    let n = s.len().min(65536).next_power_of_two() / 2;
    if n < 256 {
        return 0.0;
    }
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n);
    let mut buf: Vec<Complex<f64>> = s[..n].iter().map(|&x| Complex::new(x as f64, 0.0)).collect();
    fft.process(&mut buf);
    let df = sr as f64 / n as f64;
    let k0 = (20.0 / df).floor() as usize;
    let k1 = (120.0 / df).ceil() as usize;
    let energy: f64 = buf[k0..=k1.min(n / 2)]
        .iter()
        .map(|c| c.norm_sqr())
        .sum::<f64>()
        * (2.0 / (n as f64 * n as f64));
    energy.sqrt()
}

fn dominant_freq_near(s: &[f32], sr: u32, min_hz: f64, max_hz: f64) -> f64 {
    let n = 65536usize.min(s.len().next_power_of_two() / 2).max(1024);
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n);
    let mut buf: Vec<Complex<f64>> = (0..n)
        .map(|i| {
            let w = 0.5 * (1.0 - (TAU * i as f64 / n as f64).cos());
            Complex::new(s.get(i).copied().unwrap_or(0.0) as f64 * w, 0.0)
        })
        .collect();
    fft.process(&mut buf);
    let df = sr as f64 / n as f64;
    let k0 = (min_hz / df).floor().max(1.0) as usize;
    let k1 = (max_hz / df).ceil().min((n / 2) as f64) as usize;
    let mut best_k = k0;
    let mut best_p = -1.0f64;
    for (offset, c) in buf[k0..=k1].iter().enumerate() {
        let p = c.norm_sqr();
        if p > best_p {
            best_p = p;
            best_k = k0 + offset;
        }
    }
    best_k as f64 * df
}

#[test]
fn test_deterministic_rng_and_temp_wav_raii() {
    let mut r1 = DeterministicRng::new(12345);
    let mut r2 = DeterministicRng::new(12345);
    for _ in 0..100 {
        assert_eq!(r1.next_u64(), r2.next_u64());
    }
    let f1 = r1.fork(1);
    let f2 = r1.fork(2);
    assert_ne!(f1.clone().next_u64(), f2.clone().next_u64());

    let path_copy;
    {
        let signal = vec![vec![0.1f32, -0.2, 0.3, -0.4]; 2];
        let wav = TempWav::write("raii_check", &signal, 44_100, WavEncoding::Float32)
            .expect("write TempWav");
        path_copy = wav.path().to_path_buf();
        assert!(path_copy.exists());
        assert_eq!(wav.frames(), 4);
        assert_eq!(wav.channels(), 2);
        assert_eq!(wav.sample_rate(), 44_100);
    }
    assert!(!path_copy.exists(), "TempWav should delete file on drop");
}

#[test]
fn test_wav_encoding_roundtrips_and_byte_determinism() {
    let sr_list = [44_100u32, 48_000u32];
    let encodings = [WavEncoding::Pcm16, WavEncoding::Pcm24, WavEncoding::Float32];

    for &sr in &sr_list {
        for &ch_count in &[1usize, 2usize] {
            let frames = sr as usize / 10;
            let mut channels = Vec::with_capacity(ch_count);
            for c in 0..ch_count {
                let freq = 220.0 * (c as f64 + 1.0);
                let buf: Vec<f32> = (0..frames)
                    .map(|i| (TAU * freq * i as f64 / sr as f64).sin() as f32 * 0.65)
                    .collect();
                channels.push(buf);
            }

            for &enc in &encodings {
                let wav = TempWav::write_with_seed("rt", &channels, sr, enc, 42).expect("write");
                let dec = read_wav(wav.path()).expect("read");
                assert_eq!(dec.sample_rate, sr);
                assert_eq!(dec.channels.len(), ch_count);
                assert_eq!(dec.frames, frames);

                let tol = match enc {
                    WavEncoding::Pcm16 => 2.5e-4,
                    WavEncoding::Pcm24 => 5.0e-6,
                    WavEncoding::Float32 => 1.0e-6,
                };
                for (c_orig, c_dec) in channels.iter().zip(dec.channels.iter()) {
                    for (&a, &b) in c_orig.iter().zip(c_dec.iter()) {
                        assert!((a - b).abs() <= tol, "diff {} > tol {} for {:?}", (a - b).abs(), tol, enc);
                    }
                }
            }

            // Byte-identical Pcm16 with same seed
            let w1 = TempWav::write_with_seed("det1", &channels, sr, WavEncoding::Pcm16, 777).unwrap();
            let w2 = TempWav::write_with_seed("det2", &channels, sr, WavEncoding::Pcm16, 777).unwrap();
            assert_eq!(std::fs::read(w1.path()).unwrap(), std::fs::read(w2.path()).unwrap());
        }
    }

    // Verify fast stereo Pcm16 TPDF dither is zero-mean symmetric (no -0.5 LSB DC bias)
    let zeros = vec![vec![0.0f32; 100_000]; 2];
    let zw = TempWav::write_with_seed("tpdf_zero", &zeros, 44_100, WavEncoding::Pcm16, 999).unwrap();
    let zd = read_wav(zw.path()).unwrap();
    for ch in &zd.channels {
        let mean = ch.iter().map(|&x| x as f64).sum::<f64>() / ch.len() as f64;
        assert!(mean.abs() < 1e-5, "TPDF dither DC bias too large: {}", mean);
    }
}

#[test]
fn test_all_12_genre_fixtures_generate_and_decode_validly() {
    let specs = [
        FixtureSpec::Edm128BuildupDrop,
        FixtureSpec::Dnb174BreakSub,
        FixtureSpec::Phonk75HalfTime,
        FixtureSpec::Techno132Driving,
        FixtureSpec::PopVocalCenter115 { different_verses: false },
        FixtureSpec::PopVocalCenter115 { different_verses: true },
        FixtureSpec::PopVocalWideDouble115,
        FixtureSpec::Rap92BeatAdlibs,
        FixtureSpec::Rock148LiveDrift,
        FixtureSpec::Metal206DoubleKick,
        FixtureSpec::OrchestralStringsBrass,
        FixtureSpec::AmbientPads30s,
        FixtureSpec::AcousticFingerpicked96,
        FixtureSpec::ClassicalSoloPiano96,
        FixtureSpec::RubatoPiano,
        FixtureSpec::BeatlessDrone,
        FixtureSpec::Odd3_4,
        FixtureSpec::Odd5_4,
        FixtureSpec::Odd7_8,
        FixtureSpec::Odd11_8,
    ];

    for spec in specs {
        let fx = generate_fixture(spec, 44_100, WavEncoding::Pcm24, 99)
            .unwrap_or_else(|e| panic!("failed {:?}: {}", spec, e));
        let dec = read_wav(fx.wav.path()).expect("read genre wav");
        assert_eq!(dec.channels.len(), fx.meta.channels);
        assert_eq!(dec.sample_rate, 44_100);
        assert!((dec.duration_sec - fx.meta.duration_sec).abs() < 1e-3);
        for ch in &dec.channels {
            assert!(ch.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        }

        // Genre-specific structural checks
        match spec {
            FixtureSpec::Edm128BuildupDrop => {
                let p1 = (7.5 * 44_100.0) as usize;
                let build_sub = lowpass_rms_under_120hz(&dec.channels[0][..p1], 44_100);
                let drop_sub = lowpass_rms_under_120hz(&dec.channels[0][p1..2 * p1], 44_100);
                assert!(
                    build_sub < drop_sub * 0.1,
                    "EDM buildup sub ({}) should be << drop sub ({})",
                    build_sub,
                    drop_sub
                );
            }
            FixtureSpec::PopVocalWideDouble115 => {
                let n = dec.channels[0].len();
                let mid: Vec<f32> = (0..n).map(|i| 0.5 * (dec.channels[0][i] + dec.channels[1][i])).collect();
                let side: Vec<f32> = (0..n).map(|i| 0.5 * (dec.channels[0][i] - dec.channels[1][i])).collect();
                assert!(rms(&side) / rms(&mid).max(1e-6) >= 0.15);
            }
            FixtureSpec::AcousticFingerpicked96 | FixtureSpec::ClassicalSoloPiano96 => {
                assert!(!fx.meta.has_vocals);
                let p1 = (10.0 * 44_100.0) as usize;
                assert!(rms(&dec.channels[0][..p1]) < rms(&dec.channels[0][p1..2 * p1]));
            }
            FixtureSpec::AmbientPads30s | FixtureSpec::BeatlessDrone => {
                assert_eq!(fx.meta.expected_regime, ExpectedRegime::BeatlessContinuous);
            }
            FixtureSpec::RubatoPiano => {
                assert_eq!(fx.meta.expected_regime, ExpectedRegime::ElasticRubato);
            }
            FixtureSpec::Odd3_4 => assert_eq!(fx.meta.planted_beats_per_bar, Some(3)),
            FixtureSpec::Odd5_4 => assert_eq!(fx.meta.planted_beats_per_bar, Some(5)),
            FixtureSpec::Odd7_8 => assert_eq!(fx.meta.planted_beats_per_bar, Some(7)),
            FixtureSpec::Odd11_8 => assert_eq!(fx.meta.planted_beats_per_bar, Some(11)),
            _ => {}
        }
    }
}

#[test]
fn test_all_8_boundary_fixtures_and_5min_speed() {
    let t0 = Instant::now();
    let long_fx = generate_fixture(FixtureSpec::LongTrack5MinPlus, 44_100, WavEncoding::Pcm16, 1)
        .expect("long track");
    let elapsed = t0.elapsed();
    eprintln!("LongTrack5MinPlus synth+write elapsed: {:.3}s", elapsed.as_secs_f64());
    assert!(long_fx.meta.duration_sec >= 300.0);
    assert!(
        elapsed.as_secs_f64() < 3.5,
        "LongTrack5MinPlus synth+write took {:.3}s (must be < 3.5s)",
        elapsed.as_secs_f64()
    );

    let short2 = generate_fixture(FixtureSpec::Short2_4s, 44_100, WavEncoding::Pcm16, 2).unwrap();
    assert!((short2.meta.duration_sec - 2.4).abs() < 0.01);

    let short4 = generate_fixture(FixtureSpec::Short4_5s, 44_100, WavEncoding::Pcm16, 3).unwrap();
    assert!((short4.meta.duration_sec - 4.5).abs() < 0.01);

    let sil = generate_fixture(FixtureSpec::SilenceAndFadeOutTails, 44_100, WavEncoding::Pcm24, 4).unwrap();
    let f2 = (1.9 * 44_100.0) as usize;
    let f18 = (18.1 * 44_100.0) as usize;
    assert!(rms(&sil.channels[0][..f2]) < 1e-5);
    assert!(rms(&sil.channels[0][f18..]) < 1e-5);

    let dc = generate_fixture(FixtureSpec::DcOffsetTrack, 44_100, WavEncoding::Float32, 5).unwrap();
    let mean_l = dc.channels[0].iter().map(|&x| x as f64).sum::<f64>() / dc.channels[0].len() as f64;
    let mean_r = dc.channels[1].iter().map(|&x| x as f64).sum::<f64>() / dc.channels[1].len() as f64;
    assert!((mean_l - 0.18).abs() < 0.02);
    assert!((mean_r + 0.12).abs() < 0.02);

    let mono = generate_fixture(FixtureSpec::Mono1Ch, 44_100, WavEncoding::Pcm16, 6).unwrap();
    assert_eq!(mono.channels.len(), 1);
    let wide = generate_fixture(FixtureSpec::WideStereo2Ch, 44_100, WavEncoding::Pcm16, 7).unwrap();
    assert_eq!(wide.channels.len(), 2);

    let hot = generate_fixture(FixtureSpec::HotClipping0dbfs, 44_100, WavEncoding::Float32, 8).unwrap();
    let hot_peak = hot.channels[0].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    assert!(hot_peak >= 0.999);

    let quiet = generate_fixture(FixtureSpec::QuietMinus40dbfs, 44_100, WavEncoding::Float32, 9).unwrap();
    let quiet_peak = quiet.channels[0].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    assert!((quiet_peak - 0.01).abs() < 0.002);

    let ht = generate_fixture(FixtureSpec::HalfTimeTrap72, 44_100, WavEncoding::Pcm16, 10).unwrap();
    assert_eq!(ht.meta.planted_bpm, Some(72.0));
    let dt = generate_fixture(FixtureSpec::DoubleTimeTrap176, 44_100, WavEncoding::Pcm16, 11).unwrap();
    assert_eq!(dt.meta.planted_bpm, Some(176.0));

    let t432 = generate_fixture(FixtureSpec::Tuning432Hz, 44_100, WavEncoding::Pcm24, 12).unwrap();
    let t445 = generate_fixture(FixtureSpec::Tuning445Hz, 44_100, WavEncoding::Pcm24, 13).unwrap();
    let f_432 = dominant_freq_near(&t432.channels[0][..32768], 44_100, 200.0, 240.0);
    let f_445 = dominant_freq_near(&t445.channels[0][..32768], 44_100, 200.0, 240.0);
    assert!(f_432 < f_445, "expected 432Hz peak ({}) < 445Hz peak ({})", f_432, f_445);
}

#[test]
fn test_evaluators_pass_clean_and_catch_all_planted_defects() {
    // 1. Clean loop passes StrictClean via audit_wav_file
    let (clean_wav, _clean_ch, fade_hint, bpm, bpb) =
        generate_rendered_loop_fixture(PlantedDefect::NoneClean, 44_100, WavEncoding::Pcm24, 100)
            .expect("clean fixture");
    let mut exp = AuditExpectation::new(AuditProfile::StrictClean);
    exp.fade_samples_hint = fade_hint;
    exp.expected_bpm = bpm;
    exp.expected_beats_per_bar = bpb;

    let clean_report = audit_wav_file(clean_wav.path(), &exp).expect("audit clean wav");
    assert!(
        clean_report.passed,
        "NoneClean should pass StrictClean, failures: {:?}",
        clean_report.failures
    );

    // 2. Hard-cut phase-inverted sub-bass
    let (_w, ch, fh, bpm, bpb) = generate_rendered_loop_fixture(
        PlantedDefect::PhaseInvertedSubBassHardCut,
        44_100,
        WavEncoding::Pcm24,
        101,
    )
    .unwrap();
    exp.fade_samples_hint = fh;
    exp.expected_bpm = bpm;
    exp.expected_beats_per_bar = bpb;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "PhaseInvertedSubBassHardCut must fail");
    assert!(r.sub_bass.wrap_phase_coherence < 0.0, "got {}", r.sub_bass.wrap_phase_coherence);

    // 3. Crossfaded phase-inverted sub-bass
    let (_w, ch, fh, _, _) = generate_rendered_loop_fixture(
        PlantedDefect::PhaseInvertedSubBassCrossfaded,
        44_100,
        WavEncoding::Pcm24,
        102,
    )
    .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "PhaseInvertedSubBassCrossfaded must fail");
    assert!(r.sub_bass.cancellation_dip_db > 6.0, "got {}", r.sub_bass.cancellation_dip_db);

    // 4. Mid-word vocal cut
    let (_w, ch, fh, _, _) = generate_rendered_loop_fixture(
        PlantedDefect::MidWordVocalCut,
        44_100,
        WavEncoding::Pcm24,
        103,
    )
    .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "MidWordVocalCut must fail");
    assert!(r.spectral.vocal_shape_db > 6.0, "got {}", r.spectral.vocal_shape_db);

    // 5. RMS step jump
    let (_w, ch, fh, _, _) =
        generate_rendered_loop_fixture(PlantedDefect::RmsStepJump, 44_100, WavEncoding::Pcm24, 104)
            .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "RmsStepJump must fail");
    assert!(r.rms_jump.jump_100ms_db > 6.0, "got {}", r.rms_jump.jump_100ms_db);

    // 6. Click discontinuity
    let (_w, ch, fh, _, _) = generate_rendered_loop_fixture(
        PlantedDefect::ClickDiscontinuity,
        44_100,
        WavEncoding::Pcm24,
        105,
    )
    .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "ClickDiscontinuity must fail");
    assert!(r.click_dc.wrap_step > 0.25, "got {}", r.click_dc.wrap_step);
    assert!(r.click_dc.step_spike_ratio > 3.0, "got {}", r.click_dc.step_spike_ratio);

    // 7. DC step jump
    let (_w, ch, fh, _, _) =
        generate_rendered_loop_fixture(PlantedDefect::DcStepJump, 44_100, WavEncoding::Pcm24, 106)
            .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "DcStepJump must fail");
    assert!(r.click_dc.seam_dc_step > 0.20, "got {}", r.click_dc.seam_dc_step);

    // 8. Off-beat periodicity cut
    let (_w, ch, fh, _, _) = generate_rendered_loop_fixture(
        PlantedDefect::OffBeatPeriodicityCut,
        44_100,
        WavEncoding::Pcm24,
        107,
    )
    .unwrap();
    exp.fade_samples_hint = fh;
    let r = audit_rendered_loop_wav(&ch, 44_100, &exp);
    assert!(!r.passed, "OffBeatPeriodicityCut must fail");
    assert!(
        r.periodicity.beat_phase_err_ms.unwrap() > 100.0,
        "got {:?}",
        r.periodicity.beat_phase_err_ms
    );

    // 9. Direct slice correlation helper
    let n = 4410usize; // 100 ms
    let s_pos: Vec<f32> = (0..n).map(|i| (TAU * 55.0 * i as f64 / 44_100.0).sin() as f32).collect();
    let s_neg: Vec<f32> = s_pos.iter().map(|&x| -x).collect();
    let corr_same = measure_sub_bass_slice_correlation(&[s_pos.clone()], &[s_pos.clone()], 44_100);
    let corr_inv = measure_sub_bass_slice_correlation(&[s_pos], &[s_neg], 44_100);
    assert!(corr_same > 0.95, "same phase corr = {}", corr_same);
    assert!(corr_inv < -0.95, "inv phase corr = {}", corr_inv);
}

#[test]
fn test_edge_case_safety_no_panics_or_nans() {
    use seamforge_e2e::evaluators::{
        measure_click_and_dc, measure_periodicity_alignment, measure_rms_jump_db,
        measure_spectral_distance, measure_sub_bass_continuity,
    };

    let exp = AuditExpectation::new(AuditProfile::StrictClean);

    // 1. Short buffers n = 0..=256 (including 0, 1, 63, 64, 65, 100, 127, 128, 256)
    for n in [0usize, 1, 3, 7, 8, 31, 32, 63, 64, 65, 100, 127, 128, 192, 256] {
        let buf = if n == 0 { vec![vec![]] } else { vec![vec![0.05f32; n], vec![-0.05f32; n]] };
        let sub = measure_sub_bass_continuity(&buf, 44_100, None);
        assert!(sub.wrap_phase_coherence.is_finite());
        assert!(sub.cancellation_dip_db.is_finite());
        let rms_m = measure_rms_jump_db(&buf, 44_100);
        assert!(rms_m.jump_25ms_db.is_finite() && rms_m.jump_100ms_db.is_finite());
        let spec_m = measure_spectral_distance(&buf, 44_100);
        assert!(spec_m.vocal_shape_db.is_finite() && spec_m.full_shape_db.is_finite());
        let click_m = measure_click_and_dc(&buf, 44_100);
        assert!(click_m.wrap_step.is_finite() && click_m.seam_dc_step.is_finite());
        let per_m = measure_periodicity_alignment(&buf, 44_100, Some(120.0), Some(4));
        assert!(per_m.circular_onset_acf.is_finite());

        let rep = audit_rendered_loop_wav(&buf, 44_100, &exp);
        assert!(!rep.passed, "short buffer n={} must fail min_duration_sec", n);
        assert!(rep.sub_bass.wrap_phase_coherence.is_finite());
        assert!(rep.spectral.vocal_shape_db.is_finite());
        assert!(rep.spectral.full_shape_db.is_finite());
    }

    // 2. Empty channels & sample_rate = 0
    let empty_rep = audit_rendered_loop_wav(&[], 44_100, &exp);
    assert!(!empty_rep.passed);
    let zero_sr_rep = audit_rendered_loop_wav(&[vec![0.1; 1000]], 0, &exp);
    assert!(!zero_sr_rep.passed);

    // 3. Mismatched channel lengths [10000, 5000] and [200, 199]
    for (a, b) in [(10_000usize, 5_000usize), (200, 199)] {
        let mis = vec![vec![0.0f32; a], vec![0.0f32; b]];
        let rep = audit_rendered_loop_wav(&mis, 44_100, &exp);
        assert!(!rep.passed);
        assert!(rep.failures.iter().any(|f| f.contains("channel lengths differ")));
        assert!(rep.sub_bass.wrap_phase_coherence.is_finite());
        assert!(rep.spectral.vocal_shape_db.is_finite());
    }

    // 4. NaN / Inf buffers
    let mut nan_buf = vec![vec![0.0f32; 44_100], vec![0.0f32; 44_100]];
    nan_buf[0][100] = f32::NAN;
    let nan_rep = audit_rendered_loop_wav(&nan_buf, 44_100, &exp);
    assert!(!nan_rep.passed);
    assert!(nan_rep.failures.iter().any(|f| f.contains("non-finite")));
    assert!(nan_rep.sub_bass.wrap_phase_coherence.is_finite());
    assert!(nan_rep.rms_jump.jump_100ms_db.is_finite());
    assert!(nan_rep.spectral.vocal_shape_db.is_finite());
    assert!(nan_rep.spectral.full_shape_db.is_finite());
    assert!(nan_rep.click_dc.wrap_step.is_finite());
    assert!(nan_rep.periodicity.circular_onset_acf.is_finite());

    let mut inf_buf = vec![vec![0.0f32; 44_100]];
    inf_buf[0][50] = f32::INFINITY;
    let inf_rep = audit_rendered_loop_wav(&inf_buf, 44_100, &exp);
    assert!(!inf_rep.passed);
    assert!(inf_rep.spectral.vocal_shape_db.is_finite());

    // 5. generate_fixture & generate_rendered_loop_fixture with sample_rate = 0
    assert!(generate_fixture(FixtureSpec::Edm128BuildupDrop, 0, WavEncoding::Pcm16, 1).is_err());
    assert!(generate_fixture(FixtureSpec::PopVocalCenter115 { different_verses: false }, 0, WavEncoding::Pcm16, 1).is_err());
    assert!(generate_rendered_loop_fixture(PlantedDefect::NoneClean, 0, WavEncoding::Pcm16, 1).is_err());
}

/// Simulates `render_seamless_loop` layout with zero-phase sub-bass WSOLA alignment
/// and adaptive ConstantGain/EqualPower curve selection (`corr >= 0.55`).
fn make_wsola_crossfaded_loop(
    ch: &[Vec<f32>],
    sr: u32,
    start_sec: f64,
    end_sec: f64,
    fade_ms: f64,
) -> (Vec<Vec<f32>>, usize) {
    let mut s_idx = (start_sec * sr as f64).round() as usize;
    let mut e_base = (end_sec * sr as f64).round() as usize;
    let fade = ((fade_ms * 0.001 * sr as f64).round() as usize).min((e_base - s_idx) / 4);
    let search = (0.011 * sr as f64).round() as usize;
    if e_base + fade + search > ch[0].len() && s_idx >= fade + search {
        let shift = (e_base + fade + search) - ch[0].len();
        s_idx -= shift;
        e_base -= shift;
    }
    let alpha = (TAU * 85.0 / sr as f64).clamp(0.001, 0.5);
    let lp_slice = |start: usize, len: usize| -> Vec<f64> {
        let mut v: Vec<f64> = (start..start + len)
            .map(|i| ch.iter().map(|c| c[i] as f64).sum::<f64>() / ch.len() as f64)
            .collect();
        for _ in 0..2 {
            let mut y = v[0];
            for x in &mut v {
                y += alpha * (*x - y);
                *x = y;
            }
            for x in v.iter_mut().rev() {
                y += alpha * (*x - y);
                *x = y;
            }
        }
        v
    };
    let target_e = (e_base + fade).min(ch[0].len().saturating_sub(1));
    let search = search.min(target_e);
    let mut best_e = target_e;
    let mut best_corr = f64::NEG_INFINITY;
    let cmp_len = fade.max(1024).min(e_base - s_idx);
    if target_e >= search + cmp_len && target_e + search <= ch[0].len() && s_idx + cmp_len <= ch[0].len() {
        let head_lp = lp_slice(s_idx, cmp_len);
        let tail_win_start = target_e - search - cmp_len;
        let tail_lp = lp_slice(tail_win_start, cmp_len + 2 * search);
        for delta in -(search as isize)..=(search as isize) {
            let offset = (delta + search as isize) as usize;
            let mut num = 0.0f64;
            let mut d1 = 0.0f64;
            let mut d2 = 0.0f64;
            for k in 0..cmp_len {
                let a = tail_lp[offset + k];
                let b = head_lp[k];
                num += a * b;
                d1 += a * a;
                d2 += b * b;
            }
            let corr = num / (d1 * d2).sqrt().max(1e-12);
            if corr > best_corr {
                best_corr = corr;
                best_e = (target_e as isize + delta) as usize;
            }
        }
    }
    let e_idx = best_e;
    let body_len = e_idx - s_idx - 2 * fade;
    let total_len = body_len + fade;
    let use_constant_gain = best_corr >= 0.55;
    let mut out = vec![vec![0.0f32; total_len]; ch.len()];
    for c in 0..ch.len() {
        out[c][..body_len].copy_from_slice(&ch[c][s_idx + fade..e_idx - fade]);
        for k in 0..fade {
            let t = k as f64 / fade as f64;
            let (w_tail, w_head) = if use_constant_gain {
                ((1.0 - t) as f32, t as f32)
            } else {
                let u = t * std::f64::consts::FRAC_PI_2;
                (u.cos() as f32, u.sin() as f32)
            };
            out[c][body_len + k] = ch[c][e_idx - fade + k] * w_tail + ch[c][s_idx + k] * w_head;
        }
    }
    (out, fade)
}

fn make_kick_beat1_loop(sr: u32) -> Vec<Vec<f32>> {
    let frames = 8 * sr as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    for b in 0..16 {
        let start = b * (sr as usize / 2);
        let kick_len = (0.28 * sr as f64) as usize;
        let mut phase = 0.0f64;
        for k in 0..kick_len.min(frames - start) {
            let t = k as f64 / sr as f64;
            let atk = (t / 0.002).min(1.0);
            let f = 50.0 + 115.0 * (-55.0 * t).exp();
            phase += TAU * f / sr as f64;
            let env = (-28.0 * t).exp() * atk;
            let s = (phase.sin() * env * 0.55) as f32;
            l[start + k] += s;
            r[start + k] += s;
        }
    }
    for i in 0..frames {
        let pad = (TAU * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.12;
        l[i] += pad;
        r[i] += pad;
    }
    vec![l, r]
}

#[test]
fn test_rhythmic_profile_clean_loops_and_defect_catches() {
    let sr = 44_100u32;

    // 1. Clean 120 BPM 8.0s loop with punchy kick on beat 1 (zero seam discontinuity, 100% beat-periodic)
    {
        let kick_loop = make_kick_beat1_loop(sr);
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(120.0);
        exp.expected_beats_per_bar = Some(4);
        let rep = audit_rendered_loop_wav(&kick_loop, sr, &exp);
        assert!(
            rep.passed,
            "clean_kick_beat1 should pass Rhythmic, failures: {:?}, sub={:?}, rms={:?}, spec={:?}, per={:?}",
            rep.failures, rep.sub_bass, rep.rms_jump, rep.spectral, rep.periodicity
        );
    }

    // 2. All 13 metered rhythmic genre fixtures (WSOLA-aligned crossfaded) across 44.1/48/96 kHz
    let specs = [
        FixtureSpec::Edm128BuildupDrop,
        FixtureSpec::Dnb174BreakSub,
        FixtureSpec::Phonk75HalfTime,
        FixtureSpec::Techno132Driving,
        FixtureSpec::PopVocalCenter115 { different_verses: false },
        FixtureSpec::PopVocalWideDouble115,
        FixtureSpec::Rap92BeatAdlibs,
        FixtureSpec::AcousticFingerpicked96,
        FixtureSpec::ClassicalSoloPiano96,
        FixtureSpec::Odd3_4,
        FixtureSpec::Odd5_4,
        FixtureSpec::Odd7_8,
        FixtureSpec::Odd11_8,
    ];

    let mut genre_failures = Vec::new();
    for &test_sr in &[44_100u32, 48_000, 96_000] {
        for spec in specs {
            let fx = generate_fixture(spec, test_sr, WavEncoding::Float32, 42).unwrap();
            let region = &fx.meta.expected_loop_regions[0];
            // Edm128BuildupDrop has beat-0 sidechain ducking (duck=0 at 7.5s) and corr>=0.85,
            // matching seam.rs's 15 ms crossfade selection for high-correlation seams.
            let fade_ms = if spec == FixtureSpec::Edm128BuildupDrop { 15.0 } else { 40.0 };
            let (xf_slice, fade) =
                make_wsola_crossfaded_loop(&fx.channels, test_sr, region.start_sec, region.end_sec, fade_ms);

            let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
            exp.expected_bpm = fx.meta.planted_bpm;
            exp.expected_beats_per_bar = fx.meta.planted_beats_per_bar;
            exp.fade_samples_hint = Some(fade);

            let xf_rep = audit_rendered_loop_wav(&xf_slice, test_sr, &exp);
            if !xf_rep.passed {
                genre_failures.push(format!("{}Hz {:?}: {:?}", test_sr, spec, xf_rep.failures));
            }
        }
    }
    assert!(genre_failures.is_empty(), "Genre failures:\n{}", genre_failures.join("\n"));

    // 3. Odd meters & BeatlessDrone must NOT falsely detect 110 Hz A2 as sub_bass_present
    for spec in [
        FixtureSpec::Odd3_4,
        FixtureSpec::Odd5_4,
        FixtureSpec::Odd7_8,
        FixtureSpec::Odd11_8,
        FixtureSpec::BeatlessDrone,
    ] {
        let fx = generate_fixture(spec, sr, WavEncoding::Float32, 42).unwrap();
        let region = &fx.meta.expected_loop_regions[0];
        let s_idx = (region.start_sec * sr as f64).round() as usize;
        let e_idx = (region.end_sec * sr as f64).round() as usize;
        let slice: Vec<Vec<f32>> = fx.channels.iter().map(|c| c[s_idx..e_idx].to_vec()).collect();
        let sub = seamforge_e2e::evaluators::measure_sub_bass_continuity(&slice, sr, None);
        assert!(
            !sub.sub_bass_present,
            "{:?} (110 Hz A2 without sub) should have sub_bass_present=false, got ref_sub_rms={}",
            spec, sub.ref_sub_rms
        );
    }

    // 4. Genuine sub-bass frequencies (35, 43.65, 55, 58, 100 Hz) MUST be detected as sub_bass_present=true
    //    and 45-deg / 90-deg hard-cut phase jumps MUST fail StrictClean and Rhythmic
    for &freq in &[35.0f64, 43.65, 55.0, 58.0, 100.0] {
        let frames = 2 * sr as usize;
        let clean: Vec<f32> = (0..frames)
            .map(|i| (TAU * freq * i as f64 / sr as f64).sin() as f32 * 0.4)
            .collect();
        let sub_clean = seamforge_e2e::evaluators::measure_sub_bass_continuity(&[clean.clone(), clean.clone()], sr, None);
        assert!(sub_clean.sub_bass_present, "{} Hz must be detected as sub_bass_present", freq);

        for &deg in &[45.0f64, 90.0f64] {
            let phase_shift = deg.to_radians();
            let mut drifted = clean.clone();
            for (i, sample) in drifted.iter_mut().enumerate().skip(frames / 2) {
                *sample = (TAU * freq * i as f64 / sr as f64 + phase_shift).sin() as f32 * 0.4;
            }
            for profile in [AuditProfile::StrictClean, AuditProfile::Rhythmic] {
                let exp = AuditExpectation::new(profile);
                let rep = audit_rendered_loop_wav(&[drifted.clone(), drifted.clone()], sr, &exp);
                assert!(!rep.passed, "{} Hz {} deg drift must fail {:?}", freq, deg, profile);
            }
        }
    }

    // 5. All 7 PlantedDefects + 20ms & 40ms vocal cuts MUST fail under BOTH StrictClean and Rhythmic
    let defects = [
        PlantedDefect::PhaseInvertedSubBassHardCut,
        PlantedDefect::PhaseInvertedSubBassCrossfaded,
        PlantedDefect::MidWordVocalCut,
        PlantedDefect::RmsStepJump,
        PlantedDefect::ClickDiscontinuity,
        PlantedDefect::DcStepJump,
        PlantedDefect::OffBeatPeriodicityCut,
    ];
    for defect in defects {
        let (_w, ch, fh, bpm, bpb) =
            generate_rendered_loop_fixture(defect, sr, WavEncoding::Pcm24, 200).unwrap();
        for profile in [AuditProfile::StrictClean, AuditProfile::Rhythmic] {
            let mut exp = AuditExpectation::new(profile);
            exp.fade_samples_hint = fh;
            exp.expected_bpm = bpm;
            exp.expected_beats_per_bar = bpb;
            let rep = audit_rendered_loop_wav(&ch, sr, &exp);
            assert!(
                !rep.passed,
                "{:?} MUST FAIL under {:?}, but passed!",
                defect, profile
            );
            if defect == PlantedDefect::OffBeatPeriodicityCut {
                assert!(rep.periodicity.beat_phase_err_ms.unwrap() > 100.0);
                assert!(rep.periodicity.bar_phase_err_beats.unwrap() > 1.0);
            }
        }
    }

    // Verify 20 ms and 40 ms vocal cuts fail under BOTH StrictClean and Rhythmic
    let (_w, mut base_ch, fh, bpm, bpb) =
        generate_rendered_loop_fixture(PlantedDefect::NoneClean, sr, WavEncoding::Float32, 300).unwrap();
    let (_w2, cut_ch, _, _, _) =
        generate_rendered_loop_fixture(PlantedDefect::MidWordVocalCut, sr, WavEncoding::Float32, 300).unwrap();
    for &cut_ms in &[20.0f64, 40.0f64] {
        let cut_len = ((cut_ms * 0.001) * sr as f64).round() as usize;
        let mut ch = base_ch.clone();
        for c in 0..ch.len() {
            ch[c][..cut_len].copy_from_slice(&cut_ch[c][..cut_len]);
        }
        for profile in [AuditProfile::StrictClean, AuditProfile::Rhythmic] {
            let mut exp = AuditExpectation::new(profile);
            exp.fade_samples_hint = fh;
            exp.expected_bpm = bpm;
            exp.expected_beats_per_bar = bpb;
            let rep = audit_rendered_loop_wav(&ch, sr, &exp);
            assert!(!rep.passed, "{} ms vocal cut MUST fail {:?}", cut_ms, profile);
        }
    }
    let _ = &mut base_ch;
}

#[test]
fn test_sub_bass_low_hz_mixed_110_and_high_sr_safety() {
    use seamforge_e2e::evaluators::measure_sub_bass_continuity;

    // 1. 22 Hz & 25 Hz clean continuous sines pass StrictClean (coh >= 0.90) at 44.1/48/96 kHz
    for &sr in &[44_100u32, 48_000, 96_000] {
        for &freq in &[22.0f64, 25.0] {
            let frames = 2 * sr as usize;
            let wave: Vec<f32> = (0..frames)
                .map(|i| (TAU * freq * i as f64 / sr as f64).sin() as f32 * 0.45)
                .collect();
            let sub = measure_sub_bass_continuity(&[wave.clone(), wave.clone()], sr, None);
            assert!(
                sub.sub_bass_present && sub.wrap_phase_coherence >= 0.90,
                "{} Hz @ {} Hz failed: {:?}",
                freq, sr, sub
            );
            let exp = AuditExpectation::new(AuditProfile::StrictClean);
            let rep = audit_rendered_loop_wav(&[wave.clone(), wave], sr, &exp);
            assert!(rep.passed, "{} Hz @ {} Hz StrictClean failures: {:?}", freq, sr, rep.failures);
        }
    }

    // 2. 40/55/80 Hz (0.15) + 110 Hz (0.30) detected as sub_bass_present = true;
    //    40/55/80 Hz (0.30) + 110 Hz (0.30) inverted, 40/55/80 Hz (0.15 cos) + 110 Hz (0.30) inverted,
    //    and 55+110 -> -100 Hz transitions all caught and fail StrictClean & Rhythmic
    let sr = 44_100u32;
    let frames = 2 * sr as usize;
    for &sub_hz in &[40.0f64, 55.0, 80.0] {
        let mut sig_weak = vec![0.0f32; frames];
        let mut sig_cos_inv = vec![0.0f32; frames];
        let mut sig_eq = vec![0.0f32; frames];
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            let sign = if i >= frames / 2 { -1.0 } else { 1.0 };
            sig_weak[i] = (sign * 0.15 * (TAU * sub_hz * t).sin() + 0.30 * (TAU * 110.0 * t).sin()) as f32;
            sig_cos_inv[i] = (sign * 0.15 * (TAU * sub_hz * t).cos() + 0.30 * (TAU * 110.0 * t).sin()) as f32;
            sig_eq[i] = (sign * 0.30 * (TAU * sub_hz * t).sin() + 0.30 * (TAU * 110.0 * t).sin()) as f32;
        }
        let sub_w = measure_sub_bass_continuity(&[sig_weak.clone(), sig_weak], sr, None);
        assert!(sub_w.sub_bass_present, "{} Hz (0.15) + 110 Hz (0.30) must be detected", sub_hz);

        let sub_e = measure_sub_bass_continuity(&[sig_eq.clone(), sig_eq.clone()], sr, None);
        assert!(sub_e.sub_bass_present && sub_e.wrap_phase_coherence < 0.0, "{} Hz (0.30) + 110 Hz coh={}", sub_hz, sub_e.wrap_phase_coherence);

        for bad in [sig_cos_inv, sig_eq] {
            for profile in [AuditProfile::StrictClean, AuditProfile::Rhythmic] {
                let exp = AuditExpectation::new(profile);
                let rep = audit_rendered_loop_wav(&[bad.clone(), bad.clone()], sr, &exp);
                assert!(!rep.passed, "{} Hz + 110 Hz inverted must fail {:?}", sub_hz, profile);
            }
        }
    }
    {
        let mut sig = vec![0.0f32; frames];
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            sig[i] = if i < frames / 2 {
                (0.25 * (TAU * 55.0 * t).sin() + 0.25 * (TAU * 110.0 * t).sin()) as f32
            } else {
                (-0.25 * (TAU * 100.0 * t).sin()) as f32
            };
        }
        let sub = measure_sub_bass_continuity(&[sig.clone(), sig.clone()], sr, None);
        assert!(sub.sub_bass_present, "55+110 -> -100 Hz must be detected");
        assert!(sub.wrap_phase_coherence < 0.0, "55+110 -> -100 Hz coh={}", sub.wrap_phase_coherence);
        for profile in [AuditProfile::StrictClean, AuditProfile::Rhythmic] {
            let exp = AuditExpectation::new(profile);
            let rep = audit_rendered_loop_wav(&[sig.clone(), sig.clone()], sr, &exp);
            assert!(!rep.passed, "55+110 -> -100 Hz must fail {:?}", profile);
        }
    }

    // 3. 105 / 110 / 115 / 120 Hz pure tones (0.25s, 0.5s, 2.0s) remain sub_bass_present = false
    for &freq in &[105.0f64, 110.0, 115.0, 120.0] {
        for &dur in &[0.25f64, 0.5, 2.0] {
            let len = (dur * sr as f64).round() as usize;
            let tone: Vec<f32> = (0..len)
                .map(|i| (TAU * freq * i as f64 / sr as f64).sin() as f32 * 0.4)
                .collect();
            let sub = measure_sub_bass_continuity(&[tone.clone(), tone], sr, None);
            assert!(
                !sub.sub_bass_present,
                "{} Hz ({} s) falsely classified as sub_bass_present: {:?}",
                freq, dur, sub
            );
        }
    }

    // 4. High & extreme sample rates (1, 192_000, 352_800, 384_000 Hz) never panic or produce NaN
    for &extreme_sr in &[1u32, 192_000, 352_800, 384_000] {
        let len = if extreme_sr == 1 {
            256
        } else {
            (0.8 * extreme_sr as f64) as usize
        };
        let buf: Vec<f32> = (0..len)
            .map(|i| (TAU * 55.0 * i as f64 / extreme_sr as f64).sin() as f32 * 0.35)
            .collect();
        let sub = measure_sub_bass_continuity(&[buf.clone(), buf.clone()], extreme_sr, None);
        assert!(sub.wrap_phase_coherence.is_finite() && sub.cancellation_dip_db.is_finite());
        let exp = AuditExpectation::new(AuditProfile::StrictClean);
        let rep = audit_rendered_loop_wav(&[buf.clone(), buf], extreme_sr, &exp);
        assert!(rep.sub_bass.wrap_phase_coherence.is_finite());
        assert!(rep.rms_jump.jump_100ms_db.is_finite());
        assert!(rep.spectral.vocal_shape_db.is_finite());
        assert!(rep.spectral.full_shape_db.is_finite());
    }
}

#[test]
fn test_ambient_rubato_and_periodicity_edge_cases() {
    use seamforge_e2e::evaluators::measure_periodicity_alignment;

    // 1. AmbientPads30s (WSOLA+CG) and RubatoPiano (WSOLA+CG and (s-fade, e)) pass their profiles
    for &sr in &[44_100u32, 48_000, 96_000] {
        let amb = generate_fixture(FixtureSpec::AmbientPads30s, sr, WavEncoding::Float32, 42).unwrap();
        let amb_reg = &amb.meta.expected_loop_regions[0];
        let (amb_loop, amb_fade) =
            make_wsola_crossfaded_loop(&amb.channels, sr, amb_reg.start_sec, amb_reg.end_sec, 200.0);
        let mut amb_exp = AuditExpectation::new(AuditProfile::AmbientOrchestral);
        amb_exp.fade_samples_hint = Some(amb_fade);
        let amb_rep = audit_rendered_loop_wav(&amb_loop, sr, &amb_exp);
        assert!(
            amb_rep.passed,
            "AmbientPads30s @ {} Hz failed: {:?}",
            sr, amb_rep.failures
        );

        let rub = generate_fixture(FixtureSpec::RubatoPiano, sr, WavEncoding::Float32, 42).unwrap();
        let rub_reg = &rub.meta.expected_loop_regions[0];
        let (rub_wsola, rub_fade) =
            make_wsola_crossfaded_loop(&rub.channels, sr, rub_reg.start_sec, rub_reg.end_sec, 200.0);
        let mut rub_exp = AuditExpectation::new(AuditProfile::RubatoBeatless);
        rub_exp.fade_samples_hint = Some(rub_fade);
        let rub_wsola_rep = audit_rendered_loop_wav(&rub_wsola, sr, &rub_exp);
        assert!(
            rub_wsola_rep.passed,
            "RubatoPiano WSOLA+CG @ {} Hz failed: {:?}",
            sr, rub_wsola_rep.failures
        );

        // (s - fade, e) seam.rs layout with ConstantGain
        let s_idx = (rub_reg.start_sec * sr as f64).round() as usize;
        let e_idx = (rub_reg.end_sec * sr as f64).round() as usize;
        let fade = (0.200 * sr as f64).round() as usize;
        let s_xf = s_idx - fade;
        let body_len = e_idx - s_xf - 2 * fade;
        let total_len = body_len + fade;
        let mut rub_seam = vec![vec![0.0f32; total_len]; rub.channels.len()];
        for c in 0..rub.channels.len() {
            rub_seam[c][..body_len].copy_from_slice(&rub.channels[c][s_xf + fade..e_idx - fade]);
            for k in 0..fade {
                let t = k as f64 / fade as f64;
                rub_seam[c][body_len + k] = rub.channels[c][e_idx - fade + k] * (1.0 - t) as f32
                    + rub.channels[c][s_xf + k] * t as f32;
            }
        }
        let rub_seam_rep = audit_rendered_loop_wav(&rub_seam, sr, &rub_exp);
        assert!(
            rub_seam_rep.passed,
            "RubatoPiano (s-fade, e) @ {} Hz failed: {:?}",
            sr, rub_seam_rep.failures
        );
    }

    // 2. 2-beat/bar half-time groove (bpb = None): 8-beat loop passes, 3-beat off-bar cut fails
    {
        let sr = 44_100u32;
        let bpm = 120.0;
        let beat_frames = (0.5 * sr as f64).round() as usize;
        let make_halftime = |beats: usize| -> Vec<Vec<f32>> {
            let frames = beats * beat_frames;
            let mut l = vec![0.0f32; frames];
            let mut r = vec![0.0f32; frames];
            let kick_len = (0.18 * sr as f64) as usize;
            let snare_len = (0.14 * sr as f64) as usize;
            let mut rng = DeterministicRng::new(77);
            for b in 0..beats {
                let start = b * beat_frames;
                if b % 2 == 0 {
                    let mut phase = 0.0f64;
                    for k in 0..kick_len.min(frames - start) {
                        let t = k as f64 / sr as f64;
                        let f = 50.0 + 110.0 * (-50.0 * t).exp();
                        phase += TAU * f / sr as f64;
                        let s = (phase.sin() * (-24.0 * t).exp() * 0.45) as f32;
                        l[start + k] += s;
                        r[start + k] += s;
                    }
                } else {
                    for k in 0..snare_len.min(frames - start) {
                        let t = k as f64 / sr as f64;
                        let s = (rng.next_bipolar() as f32) * ((-32.0 * t).exp() as f32) * 0.30;
                        l[start + k] += s;
                        r[start + k] += s;
                    }
                }
            }
            for i in 0..frames {
                let pad = (TAU * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.12;
                l[i] += pad;
                r[i] += pad;
            }
            vec![l, r]
        };

        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(bpm);
        exp.expected_beats_per_bar = None;

        let pass_loop = make_halftime(8);
        let pass_rep = audit_rendered_loop_wav(&pass_loop, sr, &exp);
        assert!(
            pass_rep.passed && pass_rep.periodicity.circular_onset_acf >= 0.50,
            "8-beat half-time (bpb=None) must pass: {:?}",
            pass_rep
        );

        let fail_loop = make_halftime(3);
        let fail_rep = audit_rendered_loop_wav(&fail_loop, sr, &exp);
        assert!(
            !fail_rep.passed,
            "3-beat off-bar half-time (bpb=None) must fail, acf={}",
            fail_rep.periodicity.circular_onset_acf
        );
    }

    // 3. Invalid expected_bpm (0.0, -120.0, NaN, Inf) yields None phase errors and zero NaNs
    {
        let sr = 44_100u32;
        let kick = make_kick_beat1_loop(sr);
        for &bad_bpm in &[0.0f64, -120.0, f64::NAN, f64::INFINITY] {
            let p = measure_periodicity_alignment(&kick, sr, Some(bad_bpm), Some(4));
            assert!(p.beat_phase_err_ms.is_none(), "bad_bpm={} produced {:?}", bad_bpm, p.beat_phase_err_ms);
            assert!(p.bar_phase_err_beats.is_none(), "bad_bpm={} produced {:?}", bad_bpm, p.bar_phase_err_beats);
            assert!(p.circular_onset_acf.is_finite() && p.best_acf_bpm.is_finite());

            let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
            exp.expected_bpm = Some(bad_bpm);
            exp.expected_beats_per_bar = Some(4);
            let rep = audit_rendered_loop_wav(&kick, sr, &exp);
            assert!(rep.periodicity.beat_phase_err_ms.is_none());
            assert!(rep.periodicity.bar_phase_err_beats.is_none());
            assert!(rep.rms_jump.jump_100ms_db.is_finite());
            assert!(rep.spectral.vocal_shape_db.is_finite());
            assert!(rep.spectral.full_shape_db.is_finite());
        }
    }
}

#[test]
fn test_rhythmic_defect_catches_straddle_prefade_cliff_dip_and_verses() {
    let sr = 44_100u32;
    let (_w, base_ch, fh, bpm, bpb) =
        generate_rendered_loop_fixture(PlantedDefect::NoneClean, sr, WavEncoding::Float32, 400).unwrap();
    let (_w2, cut_ch, _, _, _) =
        generate_rendered_loop_fixture(PlantedDefect::MidWordVocalCut, sr, WavEncoding::Float32, 400).unwrap();

    let mut exp_base = AuditExpectation::new(AuditProfile::Rhythmic);
    exp_base.fade_samples_hint = fh;
    exp_base.expected_bpm = bpm;
    exp_base.expected_beats_per_bar = bpb;

    // 1. Straddling 20 ms and 80 ms vocal cuts
    for &total_cut_ms in &[20.0f64, 80.0] {
        let half = ((total_cut_ms * 0.5 * 0.001) * sr as f64).round() as usize;
        let n = base_ch[0].len();
        let mut ch = base_ch.clone();
        for c in 0..ch.len() {
            ch[c][n - half..n].copy_from_slice(&cut_ch[c][..half]);
            ch[c][..half].copy_from_slice(&cut_ch[c][..half]);
        }
        let rep = audit_rendered_loop_wav(&ch, sr, &exp_base);
        assert!(!rep.passed, "straddling {} ms vocal cut MUST fail Rhythmic", total_cut_ms);
    }

    // 2. Pre-fade 20 ms and 40 ms vocal cuts ([N - fade - cut .. N - fade], fade = 40 ms)
    let fade = fh.unwrap();
    for &cut_ms in &[20.0f64, 40.0] {
        let cut_len = ((cut_ms * 0.001) * sr as f64).round() as usize;
        let n = base_ch[0].len();
        let mut ch = base_ch.clone();
        for c in 0..ch.len() {
            ch[c][n - fade - cut_len..n - fade].copy_from_slice(&cut_ch[c][..cut_len]);
        }
        let rep = audit_rendered_loop_wav(&ch, sr, &exp_base);
        assert!(!rep.passed, "pre-fade {} ms vocal cut MUST fail Rhythmic", cut_ms);
    }

    // 3. PopDifferentVerses 40 ms-xf FORBIDDEN barline & mid-phrase cuts
    {
        let pop_diff = generate_fixture(
            FixtureSpec::PopVocalCenter115 { different_verses: true },
            sr,
            WavEncoding::Float32,
            42,
        )
        .unwrap();
        let pop_bpm = 115.0;
        let bar_sec = 4.0 * 60.0 / pop_bpm;
        let phrase_sec = 4.0 * bar_sec;
        for &(label, start_s) in &[
            ("FORBIDDEN barline", bar_sec),
            ("mid-phrase", 0.5),
        ] {
            let (slice, pop_fade) =
                make_wsola_crossfaded_loop(&pop_diff.channels, sr, start_s, start_s + phrase_sec, 40.0);
            let mut pop_exp = AuditExpectation::new(AuditProfile::Rhythmic);
            pop_exp.expected_bpm = pop_diff.meta.planted_bpm;
            pop_exp.expected_beats_per_bar = pop_diff.meta.planted_beats_per_bar;
            pop_exp.fade_samples_hint = Some(pop_fade);
            let rep = audit_rendered_loop_wav(&slice, sr, &pop_exp);
            assert!(
                !rep.passed,
                "PopDifferentVerses 40ms-xf {} cut MUST fail Rhythmic",
                label
            );
        }
    }

    // 4. kick_beat1 -6.5 dB cliff
    {
        let mut ch = make_kick_beat1_loop(sr);
        let half = ch[0].len() / 2;
        let gain = 10.0f32.powf(-6.5 / 20.0);
        for c in &mut ch {
            for s in &mut c[..half] {
                *s *= gain;
            }
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(120.0);
        exp.expected_beats_per_bar = Some(4);
        let rep = audit_rendered_loop_wav(&ch, sr, &exp);
        assert!(!rep.passed, "kick_beat1 -6.5 dB cliff MUST fail Rhythmic");
    }

    // 5. kick_beat1 -18 dB 100 ms fade dip (fade_samples_hint = Some(4410), no sub-bass)
    {
        let mut ch = make_kick_beat1_loop(sr);
        let fade_100 = 4410usize;
        let n = ch[0].len();
        let dip_gain = 10.0f32.powf(-18.0 / 20.0);
        for c in &mut ch {
            for k in 0..fade_100 {
                let u = (k as f32 / (fade_100 - 1) as f32) * std::f32::consts::PI;
                let g = 1.0 - (1.0 - dip_gain) * u.sin();
                c[n - fade_100 + k] *= g;
            }
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(120.0);
        exp.expected_beats_per_bar = Some(4);
        exp.fade_samples_hint = Some(fade_100);
        let rep = audit_rendered_loop_wav(&ch, sr, &exp);
        assert!(!rep.passed, "kick_beat1 -18 dB 100 ms fade dip MUST fail Rhythmic");
    }
}

#[test]
fn test_challenger_r3_regressions_breath_gap_1bar_odd_bpb_100hz_and_ambient_sfade() {
    use seamforge_e2e::evaluators::measure_sub_bass_continuity;
    let sr = 44_100u32;

    // 1. AmbientPads30s WSOLA+CG and canonical (s-fade, e) EqualPower @ 44.1/48/96 kHz pass AmbientOrchestral
    for &test_sr in &[44_100u32, 48_000, 96_000] {
        let amb = generate_fixture(FixtureSpec::AmbientPads30s, test_sr, WavEncoding::Float32, 42).unwrap();
        let reg = &amb.meta.expected_loop_regions[0];
        let (wsola_ch, wsola_fade) =
            make_wsola_crossfaded_loop(&amb.channels, test_sr, reg.start_sec, reg.end_sec, 200.0);
        let mut exp_w = AuditExpectation::new(AuditProfile::AmbientOrchestral);
        exp_w.fade_samples_hint = Some(wsola_fade);
        let rep_w = audit_rendered_loop_wav(&wsola_ch, test_sr, &exp_w);
        assert!(
            rep_w.passed,
            "AmbientPads30s WSOLA+CG @ {} Hz failed: {:?}",
            test_sr, rep_w.failures
        );

        let s_idx = (reg.start_sec * test_sr as f64).round() as usize;
        let e_idx = (reg.end_sec * test_sr as f64).round() as usize;
        let fade = (0.200 * test_sr as f64).round() as usize;
        let s_xf = s_idx - fade;
        let body_len = e_idx - s_xf - 2 * fade;
        let mut loop_ch = vec![vec![0.0f32; body_len + fade]; amb.channels.len()];
        for c in 0..amb.channels.len() {
            loop_ch[c][..body_len].copy_from_slice(&amb.channels[c][s_xf + fade..e_idx - fade]);
            for k in 0..fade {
                let u = (k as f64 / fade as f64) * std::f64::consts::FRAC_PI_2;
                loop_ch[c][body_len + k] = amb.channels[c][e_idx - fade + k] * u.cos() as f32
                    + amb.channels[c][s_xf + k] * u.sin() as f32;
            }
        }
        let mut exp = AuditExpectation::new(AuditProfile::AmbientOrchestral);
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&loop_ch, test_sr, &exp);
        assert!(
            rep.passed,
            "AmbientPads30s (s-fade, e) EP @ {} Hz failed: {:?}",
            test_sr, rep.failures
        );
    }

    // 2. 100 Hz_inv (0.30) + 110 Hz (0.30) 120 ms crossfaded -> sub_bass_present=true & FAILS Rhythmic
    {
        let frames = 2 * sr as usize;
        let fade = (0.120 * sr as f64).round() as usize;
        let mut sig = vec![0.0f32; frames];
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            let s110 = 0.30 * (TAU * 110.0 * t).sin();
            let s100_pos = 0.30 * (TAU * 100.0 * t).sin();
            let sub = if i < frames / 2 {
                s100_pos
            } else if i < frames - fade {
                -s100_pos
            } else {
                let u = ((i - (frames - fade)) as f64 / fade as f64) * std::f64::consts::FRAC_PI_2;
                -s100_pos * u.cos() + s100_pos * u.sin()
            };
            sig[i] = (sub + s110) as f32;
        }
        let sub = measure_sub_bass_continuity(&[sig.clone(), sig.clone()], sr, Some(fade));
        assert!(sub.sub_bass_present, "100 Hz (0.30) + 110 Hz (0.30) must be detected");
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&[sig.clone(), sig], sr, &exp);
        assert!(!rep.passed, "100 Hz_inv (0.30) + 110 Hz (0.30) 120 ms xf MUST fail Rhythmic");
    }

    // 3. Probe_2F2: -3.6 dB 100 ms fade dip FAILS Rhythmic
    {
        let mut ch = make_kick_beat1_loop(sr);
        let fade_100 = 4410usize;
        let n = ch[0].len();
        let dip_gain = 10.0f32.powf(-3.6 / 20.0);
        for c in &mut ch {
            for k in 0..fade_100 {
                let u = (k as f32 / (fade_100 - 1) as f32) * std::f32::consts::PI;
                let g = 1.0 - (1.0 - dip_gain) * u.sin();
                c[n - fade_100 + k] *= g;
            }
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(120.0);
        exp.expected_beats_per_bar = Some(4);
        exp.fade_samples_hint = Some(fade_100);
        let rep = audit_rendered_loop_wav(&ch, sr, &exp);
        assert!(!rep.passed, "kick_beat1 -3.6 dB 100 ms fade dip MUST fail Rhythmic");
    }

    // 4. Probe_2F1: clean 1-bar kick/snare loop (kick on beats 0,2; snare on beats 1,3) PASSES Rhythmic
    {
        let bpm = 120.0;
        let beat_frames = (0.5 * sr as f64).round() as usize;
        let frames = 4 * beat_frames;
        let mut l = vec![0.0f32; frames];
        let mut r = vec![0.0f32; frames];
        let mut rng = DeterministicRng::new(99);
        for b in 0..4 {
            let start = b * beat_frames;
            if b % 2 == 0 {
                let mut phase = 0.0f64;
                for k in 0..((0.20 * sr as f64) as usize).min(frames - start) {
                    let t = k as f64 / sr as f64;
                    phase += TAU * (50.0 + 115.0 * (-55.0 * t).exp()) / sr as f64;
                    let s = (phase.sin() * (-25.0 * t).exp() * 0.45) as f32;
                    l[start + k] += s;
                    r[start + k] += s;
                }
            } else {
                for k in 0..((0.14 * sr as f64) as usize).min(frames - start) {
                    let t = k as f64 / sr as f64;
                    let s = (rng.next_bipolar() as f32) * ((-32.0 * t).exp() as f32) * 0.30;
                    l[start + k] += s;
                    r[start + k] += s;
                }
            }
        }
        for i in 0..frames {
            let pad = (TAU * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.12;
            l[i] += pad;
            r[i] += pad;
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(bpm);
        exp.expected_beats_per_bar = Some(4);
        let rep = audit_rendered_loop_wav(&[l, r], sr, &exp);
        assert!(rep.passed, "1-bar kick/snare loop must pass Rhythmic: {:?}", rep.failures);
    }

    // 5. Probe_2F4: Odd3_4, Odd5_4, Odd7_8, Odd11_8 WSOLA slices PASS with expected_beats_per_bar = None
    for spec in [
        FixtureSpec::Odd3_4,
        FixtureSpec::Odd5_4,
        FixtureSpec::Odd7_8,
        FixtureSpec::Odd11_8,
    ] {
        let fx = generate_fixture(spec, sr, WavEncoding::Float32, 42).unwrap();
        let region = &fx.meta.expected_loop_regions[0];
        let (xf_slice, fade) =
            make_wsola_crossfaded_loop(&fx.channels, sr, region.start_sec, region.end_sec, 40.0);
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = fx.meta.planted_bpm;
        exp.expected_beats_per_bar = None;
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&xf_slice, sr, &exp);
        assert!(rep.passed, "{:?} with bpb=None failed: {:?}", spec, rep.failures);
    }

    // 6. Clean breath-gap vocal loops (40, 55, 70, 85 ms gap, 40 ms fade) PASS;
    //    Probe_2A (145->255 Hz clash) and Probe_2C (fade-interior /s/ splice) FAIL
    let build_breath_gap_loop = |gap_ms: f64| -> (Vec<Vec<f32>>, usize) {
        let bpm = 115.0;
        let beat_sec = 60.0 / bpm;
        let beat_frames_f = beat_sec * sr as f64;
        let bar_frames = (4.0 * beat_frames_f).round() as usize;
        let loop_frames = 4 * bar_frames;
        let total_frames = 8 * bar_frames;
        let mut l = vec![0.0f32; total_frames];
        let mut r = vec![0.0f32; total_frames];
        let half_gap = ((0.5 * gap_ms * 0.001) * sr as f64).round() as usize;
        let ramp = (0.015 * sr as f64).round() as usize;

        for b in 0..32 {
            let start = (b as f64 * beat_frames_f).round() as usize;
            let mut phase = 0.0f64;
            for k in 0..((0.18 * sr as f64) as usize).min(total_frames - start) {
                let t = k as f64 / sr as f64;
                phase += TAU * (50.0 + 100.0 * (-50.0 * t).exp()) / sr as f64;
                let s = (phase.sin() * (-24.0 * t).exp() * 0.42) as f32;
                l[start + k] += s;
                r[start + k] += s;
            }
        }
        for i in 0..total_frames {
            let t = i as f64 / sr as f64;
            let pad = 0.14 * ((TAU * 220.0 * t).sin() as f32 + 0.7 * (TAU * 330.0 * t).sin() as f32);
            let pos_in_phrase = i % loop_frames;
            let dist_to_seam = pos_in_phrase.min(loop_frames - pos_in_phrase);
            let env = if dist_to_seam <= half_gap {
                0.0
            } else if dist_to_seam < half_gap + ramp {
                (dist_to_seam - half_gap) as f32 / ramp as f32
            } else {
                1.0
            };
            let voc = env * (0.16 * (TAU * 520.0 * t).sin() as f32 + 0.08 * (TAU * 1040.0 * t).sin() as f32);
            l[i] += pad + voc;
            r[i] += pad + voc;
        }
        make_wsola_crossfaded_loop(&[l, r], sr, loop_frames as f64 / sr as f64, (2 * loop_frames) as f64 / sr as f64, 40.0)
    };

    for &gap_ms in &[40.0f64, 55.0, 70.0, 85.0] {
        let (loop_ch, fade) = build_breath_gap_loop(gap_ms);
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(115.0);
        exp.expected_beats_per_bar = Some(4);
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&loop_ch, sr, &exp);
        assert!(rep.passed, "Clean_4bar_breath_gap_{}ms failed: {:?}", gap_ms, rep.failures);
    }

    // Probe_2A: 145 -> 255 Hz low-mid clash at breath-gap seam MUST FAIL
    {
        let (mut loop_ch, fade) = build_breath_gap_loop(240.0);
        let n = loop_ch[0].len();
        for i in 0..n {
            let t = i as f64 / sr as f64;
            let f = if i < n / 2 { 255.0 } else { 145.0 };
            let tone = 0.28 * (TAU * f * t).sin() as f32;
            loop_ch[0][i] += tone;
            loop_ch[1][i] += tone;
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = Some(115.0);
        exp.expected_beats_per_bar = Some(4);
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&loop_ch, sr, &exp);
        assert!(!rep.passed, "Probe_2A 145->255 Hz breath-gap clash MUST fail Rhythmic");
    }

    // Probe_2C: [n - 35ms .. n - 15ms] /s/ splice inside 40 ms breath-gap fade MUST FAIL
    {
        let pop = generate_fixture(
            FixtureSpec::PopVocalCenter115 { different_verses: false },
            sr,
            WavEncoding::Float32,
            42,
        )
        .unwrap();
        let reg = &pop.meta.expected_loop_regions[0];
        let (mut slice, fade) =
            make_wsola_crossfaded_loop(&pop.channels, sr, reg.start_sec, reg.end_sec, 40.0);
        let n = slice[0].len();
        let s_start = n - ((0.035 * sr as f64).round() as usize);
        let s_end = n - ((0.015 * sr as f64).round() as usize);
        let mut rng = DeterministicRng::new(1234);
        for i in s_start..s_end {
            let noise = rng.next_bipolar() as f32 * 0.25;
            let prev = if i > s_start { noise } else { 0.0 };
            let hp = noise - 0.6 * prev;
            slice[0][i] += hp;
            slice[1][i] += hp;
        }
        let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
        exp.expected_bpm = pop.meta.planted_bpm;
        exp.expected_beats_per_bar = pop.meta.planted_beats_per_bar;
        exp.fade_samples_hint = Some(fade);
        let rep = audit_rendered_loop_wav(&slice, sr, &exp);
        assert!(!rep.passed, "Probe_2C fade-interior /s/ splice MUST fail Rhythmic");
    }
}

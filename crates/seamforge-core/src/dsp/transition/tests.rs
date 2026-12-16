use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::dsp::key::KeyMode;
use crate::dsp::types::LoopTiming;
use crate::error::AppError;
use crate::model::AudioData;

fn make_rhythmic_track(
    name: &str,
    sr: u32,
    duration_sec: f64,
    bpm: f64,
    minor_tonic_midi: i32,
    channels: usize,
) -> AudioData {
    let frames = (sr as f64 * duration_sec).round() as usize;
    let ibi = 60.0 / bpm;
    let midi_to_hz = |m: i32| 440.0 * 2.0f64.powf((m - 69) as f64 / 12.0);

    // Minor triad (root, minor 3rd, fifth) plus octave root for unambiguous key detection.
    let chord = [
        midi_to_hz(minor_tonic_midi),
        midi_to_hz(minor_tonic_midi + 3),
        midi_to_hz(minor_tonic_midi + 7),
        midi_to_hz(minor_tonic_midi + 12),
    ];

    let mut planar = vec![vec![0.0f32; frames]; channels];
    for i in 0..frames {
        let t = i as f64 / sr as f64;
        let beat_phase = (t % ibi) / ibi;
        let bar_beat = ((t / ibi).floor() as usize) % 4;
        let kick_env = (-beat_phase * 22.0).exp();
        let kick_freq = 55.0 + 70.0 * (-beat_phase * 40.0).exp();
        let kick = (2.0 * PI * kick_freq * (beat_phase * ibi)).sin() * kick_env * 0.42;
        let downbeat_accent = if bar_beat == 0 { 1.25 } else { 0.85 };

        let mut pad = 0.0f64;
        for (idx, &f) in chord.iter().enumerate() {
            let weight = if idx == 0 { 0.16 } else { 0.11 };
            pad += (2.0 * PI * f * t).sin() * weight;
        }
        let sample = (kick * downbeat_accent + pad) as f32;
        for (ch_idx, ch) in planar.iter_mut().enumerate() {
            let stereo_tilt = if ch_idx % 2 == 0 { 1.0 } else { 0.96 };
            ch[i] = sample * stereo_tilt;
        }
    }

    AudioData::from_planar(
        planar,
        sr,
        format!("{name}.wav"),
        format!("{name}.wav"),
        "WAV".to_string(),
        Some(16),
    )
    .expect("valid synthetic track")
}

#[test]
fn analyze_and_render_all_four_styles_on_124_c_minor_to_128_d_minor() {
    let sr = 44_100u32;
    // C minor (MIDI 60 = C4) at 124 BPM -> D minor (MIDI 62 = D4) at 128 BPM.
    let track_a = make_rhythmic_track("track_a", sr, 18.0, 124.0, 60, 2);
    let track_b = make_rhythmic_track("track_b", sr, 18.0, 128.0, 62, 2);

    let cancel = AtomicBool::new(false);
    let cfg = TransitionConfig {
        style: TransitionStyle::EqBassSwap,
        overlap_bars: 4,
        enable_key_match: true,
        enable_tempo_ramp: true,
        max_tempo_stretch_pct: 18.0,
    };

    let analysis = analyze_transition(&track_a, &track_b, &cfg, &cancel, &|_, _| {})
        .expect("analyze_transition should succeed");

    assert_eq!(analysis.key_a.tonic, 0, "Track A should detect C");
    assert_eq!(analysis.key_a.mode, KeyMode::Minor);
    assert_eq!(analysis.key_b.tonic, 2, "Track B should detect D");
    assert_eq!(analysis.key_b.mode, KeyMode::Minor);
    assert_eq!(
        analysis.camelot_distance, 2,
        "5A to 7A is Camelot distance 2"
    );
    assert_eq!(
        analysis.recommended_pitch_shift_b, -2,
        "D minor -> C minor requires -2 semitones"
    );
    assert!(!analysis.candidates.is_empty());

    let best = &analysis.candidates[0];
    assert!(best.confidence > 50.0);
    assert!(best.overlap_sec >= 0.5);

    let ceiling_lin = 10.0f32.powf(-0.95 / 20.0);
    for style in [
        TransitionStyle::EqBassSwap,
        TransitionStyle::SmoothCrossfade,
        TransitionStyle::FilterSweep,
        TransitionStyle::EchoOut,
    ] {
        let params = TransitionRenderParams {
            exit_a_sec: best.exit_a_sec,
            entry_b_sec: best.entry_b_sec,
            overlap_sec: best.overlap_sec.min(4.0),
            style,
            enable_tempo_ramp: true,
            pitch_shift_b: best.pitch_shift_b,
            target_bpm: best.target_bpm,
            bpm_a: analysis.bpm_a,
            bpm_b: analysis.bpm_b,
        };

        let (rendered, preview) =
            render_transition(&track_a, &track_b, &params, &cancel).expect("render_transition");

        assert_eq!(rendered.sample_rate, sr);
        assert_eq!(rendered.channels.len(), 2);
        assert!(rendered.duration > 10.0);
        assert_eq!(preview.curve_a_low.len(), PREVIEW_CURVE_POINTS);
        assert_eq!(preview.curve_b_low.len(), PREVIEW_CURVE_POINTS);
        assert_eq!(preview.curve_a_mid_high.len(), PREVIEW_CURVE_POINTS);
        assert_eq!(preview.curve_b_mid_high.len(), PREVIEW_CURVE_POINTS);
        assert!(preview.transition_end_sec > preview.transition_start_sec);
        assert!((preview.total_duration_sec - rendered.duration).abs() < 1e-6);

        let mut peak = 0.0f32;
        for ch in &rendered.channels {
            for &s in ch {
                assert!(s.is_finite(), "non-finite sample in style {style:?}");
                peak = peak.max(s.abs());
            }
        }
        assert!(
            peak <= ceiling_lin,
            "style {style:?} peak {peak} exceeded -0.95 dBTP ({ceiling_lin})"
        );
    }
}

#[test]
fn render_transition_handles_sample_rate_and_mono_stereo_mismatch_safely() {
    let track_a = make_rhythmic_track("mono_44k", 44_100, 6.0, 120.0, 60, 1);
    let track_b = make_rhythmic_track("stereo_48k", 48_000, 6.0, 120.0, 60, 2);
    let cancel = AtomicBool::new(false);

    let params = TransitionRenderParams {
        exit_a_sec: 3.0,
        entry_b_sec: 0.5,
        overlap_sec: 2.0,
        style: TransitionStyle::EqBassSwap,
        enable_tempo_ramp: false,
        pitch_shift_b: 0,
        target_bpm: Some(120.0),
        bpm_a: Some(120.0),
        bpm_b: Some(120.0),
    };

    let (rendered, preview) =
        render_transition(&track_a, &track_b, &params, &cancel).expect("mismatched render");
    assert_eq!(rendered.sample_rate, 44_100);
    assert_eq!(rendered.channels.len(), 2);
    // 3.0s pre-A + 2.0s overlap + 3.5s post-B = 8.5s total.
    assert!(
        (rendered.duration - 8.5).abs() < 0.15,
        "expected ~8.5s duration, got {}",
        rendered.duration
    );
    assert!((preview.transition_start_sec - 3.0).abs() < 0.02);
    assert!((preview.transition_end_sec - 5.0).abs() < 0.05);
    assert!(
        rendered
            .channels
            .iter()
            .all(|ch| ch.iter().all(|s| s.is_finite()))
    );
}

#[test]
fn analyze_and_render_handle_short_tracks_and_cancellation() {
    let sr = 22_050u32;
    let track_a = make_rhythmic_track("short_a", sr, 1.2, 120.0, 60, 2);
    let track_b = make_rhythmic_track("short_b", sr, 1.2, 125.0, 60, 2);

    let cancel = AtomicBool::new(false);
    let analysis = analyze_transition(
        &track_a,
        &track_b,
        &TransitionConfig::default(),
        &cancel,
        &|_, _| {},
    )
    .expect("short tracks must produce fallback candidate");
    assert!(!analysis.candidates.is_empty());

    let cancelled = AtomicBool::new(true);
    let err = analyze_transition(
        &track_a,
        &track_b,
        &TransitionConfig::default(),
        &cancelled,
        &|_, _| {},
    )
    .expect_err("cancelled analysis must error");
    assert!(matches!(err, AppError::Cancelled));

    let render_err = render_transition(
        &track_a,
        &track_b,
        &TransitionRenderParams {
            exit_a_sec: 0.5,
            entry_b_sec: 0.0,
            overlap_sec: 0.5,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        &cancelled,
    )
    .expect_err("cancelled render must error");
    assert!(matches!(render_err, AppError::Cancelled));
}

#[test]
fn loop_timing_roundtrip_and_post_b_tempo_continuity_when_ramp_disabled() {
    let sr = 44_100u32;
    let track_a = make_rhythmic_track("a_120", sr, 6.0, 120.0, 60, 2);
    let track_b = make_rhythmic_track("b_140", sr, 6.0, 140.0, 60, 2);
    let cancel = AtomicBool::new(false);

    // Track B is 140 BPM locked to Track A's 120 BPM (speed_ratio_b = 120/140 ~= 0.8571 -> post-B stretches longer).
    let params = TransitionRenderParams {
        exit_a_sec: 3.0,
        entry_b_sec: 0.0,
        overlap_sec: 2.0,
        style: TransitionStyle::SmoothCrossfade,
        enable_tempo_ramp: false,
        pitch_shift_b: 0,
        target_bpm: Some(120.0),
        bpm_a: Some(120.0),
        bpm_b: Some(140.0),
    };
    let (rendered, _preview) =
        render_transition(&track_a, &track_b, &params, &cancel).expect("non-ramp render");

    assert_eq!(rendered.source_start_sec, 0.0);
    assert!((rendered.source_end_sec - rendered.duration).abs() < 1e-9);
    assert_eq!(rendered.fade_samples, 0);

    let timing = LoopTiming::from_rendered(&rendered);
    for probe in [0.0, 1.5, 4.0, rendered.duration * 0.8] {
        let pos = timing.offset_to_source_sec(probe);
        let back = timing.source_sec_to_offset(pos);
        assert!((pos - probe).abs() < 1e-6);
        assert!((back - probe).abs() < 1e-6);
    }

    // 3.0s pre-A + 2.0s overlap + (6.0 - 2.0 * 120/140) / (120/140) = 5.0 + 5.0 = 10.0s total.
    assert!(
        (rendered.duration - 10.0).abs() < 0.15,
        "post-B must stay stretched at 120/140x (expected ~10.0s, got {})",
        rendered.duration
    );
}

#[test]
fn sine_150hz_transition_boundaries_are_click_free() {
    let sr = 44_100u32;
    let frames = sr as usize * 4;
    let make_sine = |name: &str| -> AudioData {
        let ch: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 150.0 * i as f64 / sr as f64).sin() as f32 * 0.45)
            .collect();
        AudioData::from_planar(
            vec![ch.clone(), ch],
            sr,
            name.to_string(),
            name.to_string(),
            "WAV".to_string(),
            Some(16),
        )
        .expect("sine")
    };
    let a = make_sine("sine_a.wav");
    let b = make_sine("sine_b.wav");
    let cancel = AtomicBool::new(false);

    for style in [
        TransitionStyle::EqBassSwap,
        TransitionStyle::SmoothCrossfade,
    ] {
        for enable_tempo_ramp in [false, true] {
            let params = TransitionRenderParams {
                exit_a_sec: 1.5,
                entry_b_sec: 0.5,
                overlap_sec: 1.5,
                style,
                enable_tempo_ramp,
                pitch_shift_b: 0,
                target_bpm: Some(120.0),
                bpm_a: Some(120.0),
                bpm_b: Some(if enable_tempo_ramp { 126.0 } else { 120.0 }),
            };
            let (rendered, preview) =
                render_transition(&a, &b, &params, &cancel).expect("sine render");

            let start_idx = (preview.transition_start_sec * sr as f64).round() as usize;
            let end_idx = (preview.transition_end_sec * sr as f64).round() as usize;
            let ch = &rendered.channels[0];
            for boundary in [start_idx, end_idx] {
                let lo = boundary.saturating_sub(4).max(1);
                let hi = (boundary + 4).min(ch.len().saturating_sub(1));
                let max_jump = (lo..=hi)
                    .map(|i| (ch[i] - ch[i - 1]).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    max_jump < 0.04,
                    "click at boundary {boundary} for {style:?} ramp={enable_tempo_ramp}: max_jump={max_jump}"
                );
            }
        }
    }
}

#[test]
fn ultra_short_clips_invalid_params_and_96khz_resampling_are_safe() {
    let cancel = AtomicBool::new(false);

    // 2-sample clips must stay bounded (overlap_sec <= min(dur_a, dur_b)) and render cleanly.
    let tiny = |name: &str| {
        AudioData::from_planar(
            vec![vec![0.1, -0.1]],
            44_100,
            name.to_string(),
            name.to_string(),
            "WAV".to_string(),
            Some(16),
        )
        .expect("2-sample audio")
    };
    let a2 = tiny("a2.wav");
    let b2 = tiny("b2.wav");
    let tiny_res = analyze_transition(&a2, &b2, &TransitionConfig::default(), &cancel, &|_, _| {})
        .expect("2-sample analyze");
    assert!(!tiny_res.candidates.is_empty());
    let min_dur = a2.duration.min(b2.duration);
    assert!(
        tiny_res.candidates[0].overlap_sec <= min_dur + 1e-12,
        "2-sample overlap_sec {} exceeded min duration {}",
        tiny_res.candidates[0].overlap_sec,
        min_dur
    );
    let (tiny_rendered, _) = render_transition(
        &a2,
        &b2,
        &TransitionRenderParams {
            exit_a_sec: 0.0,
            entry_b_sec: 0.0,
            overlap_sec: tiny_res.candidates[0].overlap_sec,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        &cancel,
    )
    .expect("2-sample render");
    assert!(tiny_rendered.channels[0].iter().all(|s| s.is_finite()));

    // Invalid params (NaN, Inf, zero overlap, OOB pitch shift) must fail with InvalidRange.
    for bad in [
        TransitionRenderParams {
            exit_a_sec: f64::NAN,
            entry_b_sec: 0.0,
            overlap_sec: 1.0,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        TransitionRenderParams {
            exit_a_sec: 0.0,
            entry_b_sec: 0.0,
            overlap_sec: f64::INFINITY,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        TransitionRenderParams {
            exit_a_sec: 0.0,
            entry_b_sec: 0.0,
            overlap_sec: 0.0,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        TransitionRenderParams {
            exit_a_sec: 0.0,
            entry_b_sec: 0.0,
            overlap_sec: 1.0,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 13,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
    ] {
        let err = render_transition(&a2, &b2, &bad, &cancel).expect_err("invalid params");
        assert!(matches!(err, AppError::InvalidRange(_)));
    }

    // 96 kHz downsampling to 44.1 kHz must render finite audio with expected duration.
    let a_44k = make_rhythmic_track("a44", 44_100, 2.0, 120.0, 60, 2);
    let b_96k = make_rhythmic_track("b96", 96_000, 2.0, 120.0, 60, 2);
    let (res_96, _) = render_transition(
        &a_44k,
        &b_96k,
        &TransitionRenderParams {
            exit_a_sec: 1.0,
            entry_b_sec: 0.0,
            overlap_sec: 0.8,
            style: TransitionStyle::EchoOut,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: Some(120.0),
            bpm_a: Some(120.0),
            bpm_b: Some(120.0),
        },
        &cancel,
    )
    .expect("96 kHz downsample render");
    assert_eq!(res_96.sample_rate, 44_100);
    assert!((res_96.duration - 3.0).abs() < 0.1);
    assert!(
        res_96
            .channels
            .iter()
            .all(|ch| ch.iter().all(|s| s.is_finite()))
    );
}

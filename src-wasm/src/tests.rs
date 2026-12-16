use super::*;
use std::f64::consts::PI;

fn make_planar_sine(sr: u32, duration_sec: f64) -> Vec<f32> {
    let frames = (sr as f64 * duration_sec).round() as usize;
    let mut planar = Vec::with_capacity(frames * 2);
    for ch in 0..2 {
        let phase = ch as f64 * 0.4;
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            planar.push((2.0 * PI * 220.0 * t + phase).sin() as f32 * 0.5);
        }
    }
    planar
}

#[test]
fn strict_enum_parsers_reject_unknown_values_with_invalid_params_kind() {
    assert_eq!(
        parse_enum_str::<CrossfadeCurve>("constantGain", "crossfade curve").unwrap(),
        CrossfadeCurve::ConstantGain
    );
    assert_eq!(
        parse_enum_str::<CrossfadeCurve>("equalPower", "crossfade curve").unwrap(),
        CrossfadeCurve::EqualPower
    );
    assert_eq!(
        parse_enum_str::<WavFormat>("pcm16", "WAV format").unwrap(),
        WavFormat::Pcm16
    );
    assert_eq!(
        parse_enum_str::<WavFormat>("pcm24", "WAV format").unwrap(),
        WavFormat::Pcm24
    );
    assert_eq!(
        parse_enum_str::<WavFormat>("float32", "WAV format").unwrap(),
        WavFormat::Float32
    );
    assert_eq!(
        parse_enum_str::<ExportMode>("loopOnly", "export mode").unwrap(),
        ExportMode::LoopOnly
    );
    assert_eq!(
        parse_enum_str::<ExportMode>("taggedWav", "export mode").unwrap(),
        ExportMode::TaggedWav
    );
    assert_eq!(
        parse_enum_str::<ExportMode>("splitIntroLoop", "export mode").unwrap(),
        ExportMode::SplitIntroLoop
    );

    let bad_curve = parse_enum_str::<CrossfadeCurve>("linear", "crossfade curve")
        .expect_err("unknown curve must error");
    assert_eq!(bad_curve.kind(), "invalidParams");
    let bad_fmt =
        parse_enum_str::<WavFormat>("pcm32", "WAV format").expect_err("unknown format must error");
    assert_eq!(bad_fmt.kind(), "invalidParams");
    let bad_mode =
        parse_enum_str::<ExportMode>("zipAll", "export mode").expect_err("unknown mode must error");
    assert_eq!(bad_mode.kind(), "invalidParams");

    let mut engine = SeamForgeEngine::new();
    let sr = 44_100u32;
    let planar = make_planar_sine(sr, 1.0);
    engine
        .load_pcm_inner(
            &planar,
            2,
            sr,
            PcmTrackMeta {
                file_name: "t.wav".to_string(),
                file_path: "t.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("load_pcm");
    engine.apply_trim_inner(0.0, 1.0).expect("apply_trim");

    let update_err = engine
        .update_loop_params_inner(0.1, 0.9, 20.0, "bogus")
        .expect_err("invalid curve must fail");
    assert_eq!(update_err.kind(), "invalidParams");

    let preview_err = engine
        .preview_seam_params_inner(0.1, 0.9, 20.0, "bogus")
        .expect_err("invalid preview curve must fail");
    assert_eq!(preview_err.kind(), "invalidParams");

    let preview = engine
        .preview_seam_params_inner(0.1, 0.9, 20.0, "equalPower")
        .expect("valid preview must succeed without committing render");
    assert!(preview.loop_duration > 0.0);
    assert!(!engine.session.has_rendered_loop());

    engine
        .update_loop_params_inner(0.1, 0.9, 20.0, "equalPower")
        .expect("valid update");
    let export_err = engine
        .export_loop_inner("out.wav", "mp3", "loopOnly")
        .expect_err("invalid format must fail");
    assert_eq!(export_err.kind(), "invalidParams");
}

#[test]
fn apply_trim_falls_back_to_active_audio_for_retrim_and_errors_when_empty() {
    let mut engine = SeamForgeEngine::new();
    let empty_err = engine
        .apply_trim_inner(0.0, 1.0)
        .expect_err("apply_trim without audio must fail");
    assert!(matches!(empty_err, AppError::NoPendingAudio));

    let sr = 44_100u32;
    let planar = make_planar_sine(sr, 2.0);
    engine
        .load_pcm_inner(
            &planar,
            2,
            sr,
            PcmTrackMeta {
                file_name: "track.wav".to_string(),
                file_path: "track.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(24),
            },
        )
        .expect("load_pcm");

    let first_trim = engine
        .apply_trim_inner(0.2, 1.8)
        .expect("initial trim from pending_audio");
    assert!((first_trim.duration - 1.6).abs() < 1e-6);
    assert!(!engine.session.has_pending_audio());
    assert!(engine.session.has_active_audio());

    engine
        .update_loop_params_inner(0.1, 1.5, 30.0, "equalPower")
        .expect("render loop before re-trim");
    assert!(engine.session.has_rendered_loop());

    let second_trim = engine
        .apply_trim_inner(0.3, 1.1)
        .expect("re-trim should fall back to active_audio");
    assert!((second_trim.duration - 0.8).abs() < 1e-6);
    assert!(!engine.session.has_rendered_loop());
}

#[test]
fn pending_export_files_clear_on_apply_trim_load_pcm_and_clear_audio() {
    let mut engine = SeamForgeEngine::new();
    let sr = 48_000u32;
    let planar = make_planar_sine(sr, 1.5);

    engine
        .load_pcm(
            &planar,
            2,
            sr,
            "song.wav".to_string(),
            "song.wav".to_string(),
            "WAV".to_string(),
            Some(24),
        )
        .expect("load_pcm");
    engine.apply_trim(0.0, 1.5).expect("apply_trim");
    engine
        .update_loop_params(0.2, 1.2, 25.0, "constantGain")
        .expect("update_loop_params");

    engine
        .export_loop("song-seamless.Wav", "pcm24", "splitIntroLoop")
        .expect("split export");
    assert_eq!(engine.pending_export_files.len(), 2);
    assert!(
        engine.pending_export_files[0]
            .as_ref()
            .is_some_and(|bytes| !bytes.is_empty())
    );

    engine.apply_trim(0.1, 1.3).expect("re-trim");
    assert!(engine.pending_export_files.is_empty());

    engine
        .update_loop_params(0.1, 1.0, 25.0, "equalPower")
        .expect("update_loop_params after re-trim");
    engine
        .export_loop("song.wav", "float32", "loopOnly")
        .expect("loopOnly export");
    assert_eq!(engine.pending_export_files.len(), 1);

    engine
        .load_pcm(
            &planar,
            2,
            sr,
            "next.wav".to_string(),
            "next.wav".to_string(),
            "WAV".to_string(),
            Some(24),
        )
        .expect("second load_pcm");
    assert!(engine.pending_export_files.is_empty());
    assert!(engine.session.has_rendered_loop());

    engine.cancel_trim();
    assert!(!engine.session.has_pending_audio());
    assert!(engine.session.has_rendered_loop());

    engine
        .load_pcm(
            &planar,
            2,
            sr,
            "next.wav".to_string(),
            "next.wav".to_string(),
            "WAV".to_string(),
            Some(24),
        )
        .expect("re-stage second track");
    engine.apply_trim(0.0, 1.0).expect("trim second track");
    engine
        .update_loop_params(0.1, 0.9, 20.0, "equalPower")
        .expect("render second track");
    engine
        .export_loop("next.wav", "pcm16", "taggedWav")
        .expect("tagged export");
    assert_eq!(engine.pending_export_files.len(), 1);
    let taken = engine.take_exported_file(0).expect("take file 0");
    assert!(!taken.is_empty());
    assert!(engine.pending_export_files[0].is_none());

    engine.clear_audio();
    assert!(engine.pending_export_files.is_empty());
    assert!(!engine.session.has_active_audio());
    assert!(!engine.session.has_rendered_loop());
}

#[test]
fn take_exported_file_twice_returns_invalid_params_error() {
    let mut engine = SeamForgeEngine::new();
    let sr = 48_000u32;
    let planar = make_planar_sine(sr, 1.0);
    engine
        .load_pcm_inner(
            &planar,
            2,
            sr,
            PcmTrackMeta {
                file_name: "loop.wav".to_string(),
                file_path: "loop.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("load_pcm");
    engine.apply_trim_inner(0.0, 1.0).expect("apply_trim");
    engine
        .update_loop_params_inner(0.1, 0.9, 20.0, "equalPower")
        .expect("update_loop_params");
    engine
        .export_loop_inner("loop.wav", "pcm16", "loopOnly")
        .expect("export_loop");

    let first = engine
        .take_exported_file_inner(0)
        .expect("first take should return WAV bytes");
    assert!(!first.is_empty());

    let second = engine
        .take_exported_file_inner(0)
        .expect_err("second take must fail instead of returning empty bytes");
    assert!(matches!(second, AppError::InvalidRange(_)));
    assert_eq!(second.kind(), "invalidParams");

    let oob = engine
        .take_exported_file_inner(1)
        .expect_err("out-of-bounds index must fail");
    assert!(matches!(oob, AppError::InvalidRange(_)));
    assert_eq!(oob.kind(), "invalidParams");
}

#[test]
fn load_pcm_rejects_invalid_buffers_and_sanitizes_non_finite_samples() {
    let mut engine = SeamForgeEngine::new();
    let meta = || PcmTrackMeta {
        file_name: "edge.wav".to_string(),
        file_path: "edge.wav".to_string(),
        format_label: "WAV".to_string(),
        bit_depth: None,
    };

    for (samples, channels, sr, label) in [
        (&[][..], 2usize, 48_000u32, "empty buffer"),
        (&[0.1f32, 0.2][..], 0usize, 48_000u32, "zero channels"),
        (&[0.1f32, 0.2][..], 2usize, 0u32, "zero sample rate"),
        (
            &[0.1f32, 0.2, 0.3, 0.4, 0.5][..],
            2usize,
            48_000u32,
            "unaligned channel length",
        ),
    ] {
        let err = engine
            .load_pcm_inner(samples, channels, sr, meta())
            .expect_err(label);
        assert!(matches!(err, AppError::Decode(_)), "{label}: {err:?}");
    }

    // Non-finite samples must be sanitized to 0.0 without failing load or summary generation.
    let mixed = vec![
        0.5f32,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.25,
        f32::NAN,
        0.75,
        f32::INFINITY,
    ];
    let summary = engine
        .load_pcm_inner(&mixed, 2, 48_000, meta())
        .expect("non-finite samples must sanitize cleanly");
    assert_eq!(summary.channels, 2);
    assert!(summary.duration.is_finite() && summary.duration > 0.0);
    assert!(
        summary
            .peaks
            .iter()
            .all(|[lo, hi]| lo.is_finite() && hi.is_finite())
    );

    let (pending, _) = engine.session.trim_source().expect("pending audio staged");
    assert_eq!(pending.channels[0], vec![0.5, 0.0, 0.0, 0.0]);
    assert_eq!(pending.channels[1], vec![-0.25, 0.0, 0.75, 0.0]);
}

#[test]
fn apply_trim_render_loop_and_split_export_handle_edge_cases() {
    let mut engine = SeamForgeEngine::new();
    let sr = 48_000u32;
    let planar = make_planar_sine(sr, 1.0);
    engine
        .load_pcm_inner(
            &planar,
            2,
            sr,
            PcmTrackMeta {
                file_name: "edge.wav".to_string(),
                file_path: "edge.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("load_pcm");

    for (start, end) in [(f64::NAN, 0.5), (0.5, f64::INFINITY), (0.6, 0.4)] {
        let err = engine
            .apply_trim_inner(start, end)
            .expect_err("invalid trim bounds must fail");
        assert!(matches!(err, AppError::InvalidRange(_)));
        assert_eq!(err.kind(), "invalidParams");
    }

    engine.apply_trim_inner(0.0, 1.0).expect("valid trim");

    // Zero crossfade and oversized crossfade exceeding loop length both render finite loops.
    for xfade_ms in [0.0, 10_000.0] {
        let preview = engine
            .update_loop_params_inner(0.1, 0.9, xfade_ms, "equalPower")
            .expect("edge crossfade must render");
        assert!(preview.loop_duration.is_finite() && preview.loop_duration > 0.0);
        assert!(preview.seam_continuity.is_finite());
        assert!(preview.phase_correlation.is_finite());
    }

    // Split intro+loop export: each slot can be taken once, second take or OOB fails cleanly.
    let export = engine
        .export_loop_inner("edge.wav", "pcm16", "splitIntroLoop")
        .expect("split export");
    assert_eq!(export.files.len(), 2);

    let intro = engine.take_exported_file_inner(0).expect("take intro");
    assert!(!intro.is_empty());
    let dup_intro = engine
        .take_exported_file_inner(0)
        .expect_err("second take of slot 0 must error");
    assert_eq!(dup_intro.kind(), "invalidParams");

    let loop_part = engine.take_exported_file_inner(1).expect("take loop");
    assert!(!loop_part.is_empty());
    let dup_loop = engine
        .take_exported_file_inner(1)
        .expect_err("second take of slot 1 must error");
    assert_eq!(dup_loop.kind(), "invalidParams");

    let oob = engine
        .take_exported_file_inner(2)
        .expect_err("out-of-bounds index must error");
    assert_eq!(oob.kind(), "invalidParams");
}

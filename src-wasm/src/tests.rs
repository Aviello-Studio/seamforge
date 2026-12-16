use std::f64::consts::PI;
use std::sync::Arc;

use seamforge_core::audio_io::ExportMode;
use seamforge_core::dsp::{
    CrossfadeCurve, FullLoopRenderParams, MashupRenderParams, TransitionRenderParams,
};

use super::*;
use crate::upload::{MAX_PCM_CHANNELS, MAX_TOTAL_PCM_SAMPLES};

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
    assert!(engine.pending_export_files.is_empty());
    assert_eq!(engine.pending_export_files.capacity(), 0);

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

#[test]
fn chunked_pcm_load_matches_load_pcm_and_rejects_overflow_or_incomplete_uploads() {
    let sr = 44_100u32;
    let planar = make_planar_sine(sr, 1.0);
    let total_frames = planar.len() / 2;
    let meta = || PcmTrackMeta {
        file_name: "streamed.wav".to_string(),
        file_path: "streamed.wav".to_string(),
        format_label: "WAV".to_string(),
        bit_depth: Some(16),
    };

    let mut direct = SeamForgeEngine::new();
    let direct_summary = direct
        .load_pcm_inner(&planar, 2, sr, meta())
        .expect("direct load_pcm");

    let mut chunked = SeamForgeEngine::new();
    chunked
        .begin_pcm_load_inner(2, total_frames, sr, meta())
        .expect("begin_pcm_load");

    // Stream uneven chunks per channel to exercise boundary handling.
    let chunk_size = 4096usize;
    for ch in 0..2 {
        let ch_slice = &planar[ch * total_frames..(ch + 1) * total_frames];
        for piece in ch_slice.chunks(chunk_size) {
            chunked
                .push_pcm_channel_chunk_inner(ch, piece)
                .expect("push chunk");
        }
    }
    let chunked_summary = chunked.finish_pcm_load_inner().expect("finish_pcm_load");

    assert_eq!(chunked_summary.sample_rate, direct_summary.sample_rate);
    assert_eq!(chunked_summary.channels, direct_summary.channels);
    assert!((chunked_summary.duration - direct_summary.duration).abs() < 1e-12);
    assert_eq!(chunked_summary.peaks, direct_summary.peaks);

    let (direct_audio, _) = direct.session.trim_source().expect("direct audio");
    let (chunked_audio, _) = chunked.session.trim_source().expect("chunked audio");
    assert_eq!(chunked_audio.channels, direct_audio.channels);

    // Reject invalid bounds in begin_pcm_load.
    for (ch, frames, rate, label) in [
        (0usize, 100usize, sr, "zero channels"),
        (2usize, 0usize, sr, "zero frames"),
        (2usize, 100usize, 0u32, "zero sample rate"),
        (MAX_PCM_CHANNELS + 1, 100usize, sr, "too many channels"),
        (
            2usize,
            MAX_TOTAL_PCM_SAMPLES,
            sr,
            "exceeds max total samples",
        ),
    ] {
        let err = chunked
            .begin_pcm_load_inner(ch, frames, rate, meta())
            .expect_err(label);
        assert!(matches!(err, AppError::Decode(_)), "{label}: {err:?}");
    }

    // Reject channel overflow and OOB channel index.
    chunked
        .begin_pcm_load_inner(2, 8, sr, meta())
        .expect("begin small upload");
    let oob_ch = chunked
        .push_pcm_channel_chunk_inner(2, &[0.0; 4])
        .expect_err("OOB channel must fail");
    assert!(matches!(oob_ch, AppError::InvalidRange(_)));
    chunked
        .push_pcm_channel_chunk_inner(0, &[0.1; 5])
        .expect("first 5 frames");
    let overflow = chunked
        .push_pcm_channel_chunk_inner(0, &[0.1; 4])
        .expect_err("overflow chunk must fail");
    assert!(matches!(overflow, AppError::Decode(_)));

    // Reject incomplete finish and verify pending_upload is released.
    let incomplete = chunked
        .finish_pcm_load_inner()
        .expect_err("incomplete upload must fail");
    assert!(matches!(incomplete, AppError::Decode(_)));
    assert!(chunked.pending_upload.is_none());

    // cancel_trim and clear_audio both discard in-flight uploads.
    chunked
        .begin_pcm_load_inner(1, 16, sr, meta())
        .expect("begin upload before cancel");
    assert!(chunked.pending_upload.is_some());
    chunked.cancel_trim();
    assert!(chunked.pending_upload.is_none());

    chunked
        .begin_pcm_load_inner(1, 16, sr, meta())
        .expect("begin upload before clear");
    chunked.clear_audio();
    assert!(chunked.pending_upload.is_none());
}

#[test]
fn full_file_trim_reuses_arc_and_memory_stats_tracks_lifecycle() {
    let mut engine = SeamForgeEngine::new();
    let parse_stats = |eng: &SeamForgeEngine| -> serde_json::Value {
        serde_json::from_str(&eng.memory_stats()).expect("valid memory_stats json")
    };

    let empty = parse_stats(&engine);
    assert_eq!(empty["pendingPcmBytes"], 0);
    assert_eq!(empty["activePcmBytes"], 0);
    assert_eq!(empty["secondaryPcmBytes"], 0);
    assert_eq!(empty["renderedPcmBytes"], 0);
    assert_eq!(empty["exportBytes"], 0);

    let sr = 48_000u32;
    let planar = make_planar_sine(sr, 1.0);
    let total_frames = planar.len() / 2;
    let expected_pcm_bytes = planar.len() * std::mem::size_of::<f32>();

    engine
        .begin_pcm_load_inner(
            2,
            total_frames,
            sr,
            PcmTrackMeta {
                file_name: "full.wav".to_string(),
                file_path: "full.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("begin_pcm_load");

    let mid_upload = parse_stats(&engine);
    assert_eq!(mid_upload["pendingPcmBytes"], expected_pcm_bytes);
    assert_eq!(mid_upload["activePcmBytes"], 0);

    for ch in 0..2 {
        let slice = &planar[ch * total_frames..(ch + 1) * total_frames];
        engine
            .push_pcm_channel_chunk_inner(ch, slice)
            .expect("push full channel");
    }
    engine.finish_pcm_load_inner().expect("finish_pcm_load");

    let (staged_arc, _) = engine.session.trim_source().expect("staged audio");
    let after_load = parse_stats(&engine);
    assert_eq!(after_load["pendingPcmBytes"], expected_pcm_bytes);
    assert_eq!(after_load["activePcmBytes"], 0);

    // Full-file trim must reuse staged Arc without cloning channel buffers.
    engine.apply_trim_inner(0.0, 1.0).expect("full-file trim");
    let (active_arc, _) = engine.session.active_snapshot().expect("active audio");
    assert!(
        Arc::ptr_eq(&staged_arc, &active_arc),
        "full-file apply_trim must zero-copy reuse staged AudioData Arc"
    );

    let after_trim = parse_stats(&engine);
    assert_eq!(after_trim["pendingPcmBytes"], 0);
    assert_eq!(after_trim["activePcmBytes"], expected_pcm_bytes);
    assert_eq!(after_trim["secondaryPcmBytes"], 0);
    assert_eq!(after_trim["renderedPcmBytes"], 0);

    // Secondary audio (Track B) bytes appear in memory_stats and clear on clear_secondary/clear_audio.
    engine
        .session
        .stage_secondary_audio(Arc::clone(&active_arc));
    let with_secondary = parse_stats(&engine);
    assert_eq!(with_secondary["secondaryPcmBytes"], expected_pcm_bytes);
    engine.session.clear_secondary();
    assert_eq!(parse_stats(&engine)["secondaryPcmBytes"], 0);
    engine
        .session
        .stage_secondary_audio(Arc::clone(&active_arc));
    assert_eq!(
        parse_stats(&engine)["secondaryPcmBytes"],
        expected_pcm_bytes
    );

    engine
        .update_loop_params_inner(0.1, 0.9, 20.0, "equalPower")
        .expect("render loop");
    let after_render = parse_stats(&engine);
    assert!(after_render["renderedPcmBytes"].as_u64().unwrap_or(0) > 0);

    engine
        .export_loop_inner("full.wav", "pcm16", "splitIntroLoop")
        .expect("split export");
    let after_export = parse_stats(&engine);
    assert!(after_export["exportBytes"].as_u64().unwrap_or(0) > 0);

    let f0 = engine.take_exported_file_inner(0).expect("take intro");
    assert!(!f0.is_empty());
    assert!(!engine.pending_export_files.is_empty());
    let f1 = engine.take_exported_file_inner(1).expect("take loop");
    assert!(!f1.is_empty());
    assert!(engine.pending_export_files.is_empty());
    assert_eq!(engine.pending_export_files.capacity(), 0);

    let after_take = parse_stats(&engine);
    assert_eq!(after_take["exportBytes"], 0);

    engine.clear_audio();
    let after_clear = parse_stats(&engine);
    assert_eq!(after_clear["pendingPcmBytes"], 0);
    assert_eq!(after_clear["activePcmBytes"], 0);
    assert_eq!(after_clear["secondaryPcmBytes"], 0);
    assert_eq!(after_clear["renderedPcmBytes"], 0);
    assert_eq!(after_clear["exportBytes"], 0);
}

#[test]
fn wasm_engine_full_loop_secondary_chunked_transition_and_mashup_pipelines() {
    let mut engine = SeamForgeEngine::new();
    let sr = 22_050u32;
    let planar_a = make_planar_sine(sr, 2.0);
    let planar_b = make_planar_sine(sr, 2.0);
    let frames = planar_a.len() / 2;

    // Load Track A via load_pcm and commit full-file trim.
    engine
        .load_pcm_inner(
            &planar_a,
            2,
            sr,
            PcmTrackMeta {
                file_name: "track_a.wav".to_string(),
                file_path: "track_a.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("load track A");
    engine.apply_trim_inner(0.0, 2.0).expect("trim track A");

    // 1. Full-Track Seamless Loop analysis, preview, and committed render.
    let full_res = engine
        .analyze_full_track_loop_inner(None, &|_, _| {})
        .expect("analyze_full_track_loop");
    assert!(!full_res.candidates.is_empty());

    let full_params_json = serde_json::to_string(&FullLoopRenderParams {
        strategy: seamforge_core::dsp::FullLoopStrategy::TailFoldback,
        start_sec: 0.0,
        end_sec: 1.8,
        crossfade_ms: 40.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 200.0,
        micro_stretch_ratio: 1.0,
    })
    .expect("serialize full loop params");
    let full_preview = engine
        .preview_full_loop_params_inner(&full_params_json)
        .expect("preview_full_loop_params");
    assert!(full_preview.loop_duration > 0.0);
    assert!(!engine.session.has_rendered_loop());

    let full_rendered_preview = engine
        .update_full_loop_params_inner(&full_params_json)
        .expect("update_full_loop_params");
    assert!(full_rendered_preview.loop_duration > 0.0);
    assert!(engine.session.has_rendered_loop());

    // 2. Dual-track transition/mashup must reject before Track B is loaded.
    assert!(matches!(
        engine.analyze_transition_inner(None, &|_, _| {}),
        Err(AppError::NoAudioLoaded)
    ));
    assert!(matches!(
        engine.analyze_mashup_inner(None, &|_, _| {}),
        Err(AppError::NoAudioLoaded)
    ));

    // Load Track B via chunked streaming API.
    engine
        .begin_secondary_pcm_load_inner(
            2,
            frames,
            sr,
            PcmTrackMeta {
                file_name: "track_b.wav".to_string(),
                file_path: "track_b.wav".to_string(),
                format_label: "WAV".to_string(),
                bit_depth: Some(16),
            },
        )
        .expect("begin_secondary_pcm_load");
    assert!(engine.memory_stats_inner().secondary_pcm_bytes > 0);
    for ch in 0..2 {
        let slice = &planar_b[ch * frames..(ch + 1) * frames];
        for piece in slice.chunks(4096) {
            engine
                .push_secondary_pcm_channel_chunk_inner(ch, piece)
                .expect("push secondary chunk");
        }
    }
    let summary_b = engine
        .finish_secondary_pcm_load_inner()
        .expect("finish_secondary_pcm_load");
    assert_eq!(summary_b.channels, 2);
    assert!(engine.session.has_secondary_audio());

    // 3. DJ Transition analysis + render commits playable RenderedLoop.
    let trans_res = engine
        .analyze_transition_inner(None, &|_, _| {})
        .expect("analyze_transition");
    assert!(!trans_res.candidates.is_empty());
    let trans_params_json = serde_json::to_string(&TransitionRenderParams {
        exit_a_sec: 1.0,
        entry_b_sec: 0.0,
        overlap_sec: 0.8,
        style: seamforge_core::dsp::TransitionStyle::EqBassSwap,
        enable_tempo_ramp: false,
        pitch_shift_b: 0,
        target_bpm: None,
        bpm_a: None,
        bpm_b: None,
    })
    .expect("serialize transition params");
    let trans_preview = engine
        .render_transition_mix_inner(&trans_params_json)
        .expect("render_transition_mix");
    assert!(trans_preview.total_duration_sec > 2.0);
    assert!(engine.session.has_rendered_loop());

    // 4. Mashup analysis + render commits playable RenderedLoop.
    let mash_res = engine
        .analyze_mashup_inner(None, &|_, _| {})
        .expect("analyze_mashup");
    assert!(!mash_res.candidates.is_empty());
    let mash_params_json =
        serde_json::to_string(&MashupRenderParams::default()).expect("serialize mashup params");
    let mash_preview = engine
        .render_mashup_mix_inner(&mash_params_json)
        .expect("render_mashup_mix");
    assert!(mash_preview.total_duration_sec > 0.0);
    assert!(engine.session.has_rendered_loop());

    // 5. clear_secondary_audio releases Track B & rendered loop while preserving Track A.
    engine.clear_secondary_audio();
    assert!(!engine.session.has_secondary_audio());
    assert!(engine.session.has_active_audio());
    assert!(!engine.session.has_rendered_loop());
    assert_eq!(engine.memory_stats_inner().secondary_pcm_bytes, 0);
}

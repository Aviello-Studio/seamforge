use super::super::atomics::PlaybackAtomics;
use super::super::mixer::{perceptual_gain, sample_for_output_channel};
use super::super::protocol::{GARBAGE_QUEUE_CAPACITY, garbage_queue};
use super::*;

pub(in crate::playback) fn make_test_loop(frames: usize) -> Arc<RenderedLoop> {
    let sr = 48_000u32;
    let duration = frames as f64 / sr as f64;
    Arc::new(RenderedLoop {
        channels: vec![vec![0.25; frames], vec![-0.25; frames]],
        sample_rate: sr,
        duration,
        source_start_sec: 0.0,
        source_end_sec: duration,
        fade_samples: 0,
    })
}

pub(in crate::playback) fn make_test_audio(frames: usize) -> Arc<AudioData> {
    let sr = 48_000u32;
    let duration = frames as f64 / sr as f64;
    Arc::new(AudioData {
        channels: vec![vec![0.25; frames]],
        sample_rate: sr,
        duration,
        file_name: "test.wav".to_string(),
        file_path: "test.wav".to_string(),
        bit_depth: Some(16),
        format_label: "WAV".to_string(),
    })
}

#[test]
fn loop_position_mapping_roundtrips_cleanly() {
    let sr = 48_000u32;
    let fade_samples = 1920;
    let loop_buf = RenderedLoop {
        channels: vec![vec![0.0; sr as usize * 8]],
        sample_rate: sr,
        duration: 8.0,
        source_start_sec: 2.0,
        source_end_sec: 10.04,
        fade_samples,
    };
    let timing = LoopTiming::from_rendered(&loop_buf);

    let pos0 = timing.offset_to_source_sec(0.0);
    assert!((pos0 - 2.04).abs() < 1e-6);
    assert!(timing.source_sec_to_offset(pos0).abs() < 1e-6);

    let pos_mid = timing.offset_to_source_sec(4.0);
    assert!((pos_mid - 6.04).abs() < 1e-6);
    assert!((timing.source_sec_to_offset(pos_mid) - 4.0).abs() < 1e-6);

    let offset_head = timing.source_sec_to_offset(2.02);
    assert!((offset_head - 7.98).abs() < 1e-6);
}

#[test]
fn channel_mapping_handles_mono_downmix_stereo_upmix_and_multichannel_interfaces() {
    let stereo = vec![vec![0.8, 0.8], vec![-0.2, -0.2]];
    let mono = sample_for_output_channel(&stereo, 0, 1, 0.0, 0, 1);
    assert!((mono - 0.3).abs() < 1e-6);

    assert!((sample_for_output_channel(&stereo, 0, 1, 0.0, 0, 6) - 0.8).abs() < 1e-6);
    assert!((sample_for_output_channel(&stereo, 0, 1, 0.0, 1, 6) - (-0.2)).abs() < 1e-6);
    assert_eq!(sample_for_output_channel(&stereo, 0, 1, 0.0, 2, 6), 0.0);
    assert_eq!(sample_for_output_channel(&stereo, 0, 1, 0.0, 5, 6), 0.0);

    let mono_src = vec![vec![0.5, 0.5]];
    assert!((sample_for_output_channel(&mono_src, 0, 1, 0.0, 0, 4) - 0.5).abs() < 1e-6);
    assert!((sample_for_output_channel(&mono_src, 0, 1, 0.0, 1, 4) - 0.5).abs() < 1e-6);
    assert_eq!(sample_for_output_channel(&mono_src, 0, 1, 0.0, 2, 4), 0.0);
    assert_eq!(sample_for_output_channel(&mono_src, 0, 1, 0.0, 3, 4), 0.0);
}

#[test]
fn audio_engine_renders_loop_across_sample_rate_mismatch() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    atomics.set_volume(1.0);
    let (garbage_tx, _garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);
    let loop_buf = Arc::new(RenderedLoop {
        channels: vec![vec![0.5; 4410], vec![-0.5; 4410]],
        sample_rate: 44_100,
        duration: 0.1,
        source_start_sec: 0.0,
        source_end_sec: 0.1,
        fade_samples: 0,
    });

    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: loop_buf,
        start_from_sec: Some(0.0),
    });

    // Render past the fade-in ramp so output reaches steady-state gain.
    let mut out = vec![0.0f32; 480 * 2];
    engine.render(&mut out);

    let last_l = out[out.len() - 2];
    let last_r = out[out.len() - 1];
    assert!((last_l - 0.5).abs() < 1e-3, "expected ~0.5 L, got {last_l}");
    assert!(
        (last_r + 0.5).abs() < 1e-3,
        "expected ~-0.5 R, got {last_r}"
    );
    assert!(atomics.snapshot().playing);
}

#[test]
fn empty_buffer_play_loop_audition_seam_and_play_trim_reset_to_idle() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    let (garbage_tx, mut garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);
    let valid_loop = make_test_loop(4800);
    let empty_loop = make_test_loop(0);
    let empty_audio = make_test_audio(0);

    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: Arc::clone(&valid_loop),
        start_from_sec: Some(0.05),
    });
    assert!(atomics.snapshot().playing);
    assert_eq!(atomics.snapshot().mode, PlaybackMode::Loop);

    engine.handle_command(CallbackCommand::AuditionSeam {
        buffer: Arc::clone(&empty_loop),
        lead_seconds: 1.0,
    });
    let snap = atomics.snapshot();
    assert_eq!(snap.mode, PlaybackMode::Idle);
    assert!(!snap.playing);
    assert_eq!(snap.position_sec, 0.0);
    assert_eq!(snap.loop_offset_sec, 0.0);
    assert_eq!(snap.loop_duration_sec, 0.0);
    assert_eq!(engine.src_pos, 0.0);

    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: Arc::clone(&valid_loop),
        start_from_sec: Some(0.05),
    });
    assert!(atomics.snapshot().playing);

    engine.handle_command(CallbackCommand::PlayTrim {
        audio: empty_audio,
        start_sec: 0.0,
        end_sec: 0.0,
        from_sec: None,
    });
    let snap = atomics.snapshot();
    assert_eq!(snap.mode, PlaybackMode::Idle);
    assert!(!snap.playing);
    assert_eq!(snap.position_sec, 0.0);
    assert_eq!(snap.loop_offset_sec, 0.0);
    assert_eq!(snap.loop_duration_sec, 0.0);
    assert_eq!(engine.src_pos, 0.0);

    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: valid_loop,
        start_from_sec: Some(0.05),
    });
    assert!(atomics.snapshot().playing);

    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: empty_loop,
        start_from_sec: None,
    });
    let snap = atomics.snapshot();
    assert_eq!(snap.mode, PlaybackMode::Idle);
    assert!(!snap.playing);
    assert_eq!(snap.position_sec, 0.0);
    assert_eq!(snap.loop_duration_sec, 0.0);
    assert_eq!(engine.src_pos, 0.0);

    garbage_rx.drain();
}

#[test]
fn play_loop_resume_maps_elapsed_time_through_the_old_buffers_sample_rate() {
    let atomics = Arc::new(PlaybackAtomics::new());
    let (garbage_tx, _garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);

    // Old loop: 48 kHz, 1.0 s, playhead parked at 0.5 s (frame 24_000).
    let old_buf = Arc::new(RenderedLoop {
        channels: vec![vec![0.0; 48_000]],
        sample_rate: 48_000,
        duration: 1.0,
        source_start_sec: 0.0,
        source_end_sec: 1.0,
        fade_samples: 0,
    });
    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: Arc::clone(&old_buf),
        start_from_sec: Some(0.0),
    });
    engine.src_pos = 24_000.0;

    // Resume into a 44.1 kHz loop: 0.5 s elapsed must land on frame 22_050, not 22_676.
    let new_buf = Arc::new(RenderedLoop {
        channels: vec![vec![0.0; 44_100]],
        sample_rate: 44_100,
        duration: 1.0,
        source_start_sec: 0.0,
        source_end_sec: 1.0,
        fade_samples: 0,
    });
    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: new_buf,
        start_from_sec: None,
    });
    assert!(
        (engine.src_pos - 22_050.0).abs() < 1.0,
        "expected resume at 44.1 kHz frame 22_050, got {}",
        engine.src_pos
    );
}

#[test]
fn garbage_ring_overflow_never_frees_on_rt_thread_and_is_counted() {
    let (mut producer, mut consumer) = garbage_queue();
    let mut weak_refs = Vec::with_capacity(GARBAGE_QUEUE_CAPACITY + 8);

    for _ in 0..(GARBAGE_QUEUE_CAPACITY + 8) {
        let buf = make_test_loop(64);
        weak_refs.push(Arc::downgrade(&buf));
        producer.retire_loop(buf);
    }

    let drained = consumer.drain();
    assert_eq!(drained, GARBAGE_QUEUE_CAPACITY);
    assert_eq!(consumer.overflow_count(), 8);

    // Drained items were freed off the RT thread; overflowed items were leaked, so their
    // Arcs still hold strong_count == 1 and were never dropped on the producing thread.
    for weak in weak_refs.iter().take(GARBAGE_QUEUE_CAPACITY) {
        assert_eq!(weak.strong_count(), 0);
    }
    for weak in weak_refs.iter().skip(GARBAGE_QUEUE_CAPACITY) {
        assert_eq!(
            weak.strong_count(),
            1,
            "overflowed buffer must not be freed on RT thread"
        );
    }
}

#[test]
fn perceptual_gain_taper_curves_smoothly_between_endpoints() {
    assert!((perceptual_gain(0.0) - 0.0).abs() < 1e-6);
    assert!((perceptual_gain(1.0) - 1.0).abs() < 1e-6);
    assert!(perceptual_gain(0.5) < 0.5 && perceptual_gain(0.5) > 0.2);
}

#[test]
fn retired_arc_buffers_keep_strong_count_until_garbage_queue_drains() {
    let atomics = Arc::new(PlaybackAtomics::new());
    let (garbage_tx, mut garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);

    let loop1 = make_test_loop(2400);
    let loop2 = make_test_loop(3600);
    let loop3 = make_test_loop(4800);
    let empty_loop = make_test_loop(0);
    let audio1 = make_test_audio(2400);
    let audio2 = make_test_audio(4800);

    let w_loop1 = Arc::downgrade(&loop1);
    let w_loop2 = Arc::downgrade(&loop2);
    let w_loop3 = Arc::downgrade(&loop3);
    let w_empty_loop = Arc::downgrade(&empty_loop);
    let w_audio1 = Arc::downgrade(&audio1);
    let w_audio2 = Arc::downgrade(&audio2);

    // Move sole owning Arcs into engine commands and retire them across all replacement paths.
    engine.handle_command(CallbackCommand::PlayLoop {
        buffer: loop1,
        start_from_sec: Some(0.0),
    });
    engine.handle_command(CallbackCommand::UpdateLoopBuffer { buffer: loop2 });
    engine.handle_command(CallbackCommand::AuditionSeam {
        buffer: loop3,
        lead_seconds: 0.02,
    });
    engine.handle_command(CallbackCommand::PlayTrim {
        audio: audio1,
        start_sec: 0.0,
        end_sec: 0.05,
        from_sec: None,
    });
    engine.handle_command(CallbackCommand::PlayTrim {
        audio: audio2,
        start_sec: 0.0,
        end_sec: 0.1,
        from_sec: None,
    });
    engine.handle_command(CallbackCommand::UpdateLoopBuffer { buffer: empty_loop });
    engine.handle_command(CallbackCommand::Reset);

    // Every replaced or cleared Arc must remain alive (strong_count == 1 in garbage queue)
    // so zero heap deallocation occurred during real-time callback command handling.
    assert_eq!(w_loop1.strong_count(), 1, "loop1 dropped on RT thread");
    assert_eq!(w_loop2.strong_count(), 1, "loop2 dropped on RT thread");
    assert_eq!(w_loop3.strong_count(), 1, "loop3 dropped on RT thread");
    assert_eq!(
        w_empty_loop.strong_count(),
        1,
        "empty_loop dropped on RT thread"
    );
    assert_eq!(w_audio1.strong_count(), 1, "audio1 dropped on RT thread");
    assert_eq!(w_audio2.strong_count(), 1, "audio2 dropped on RT thread");

    let drained = garbage_rx.drain();
    assert_eq!(drained, 6);

    assert_eq!(w_loop1.strong_count(), 0);
    assert_eq!(w_loop2.strong_count(), 0);
    assert_eq!(w_loop3.strong_count(), 0);
    assert_eq!(w_empty_loop.strong_count(), 0);
    assert_eq!(w_audio1.strong_count(), 0);
    assert_eq!(w_audio2.strong_count(), 0);
}

#[test]
fn play_loop_guards_non_finite_start_positions_without_poisoning_src_pos() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    atomics.set_volume(1.0);
    let (garbage_tx, mut garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);
    let loop_buf = make_test_loop(4800);

    for bad_pos in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            LoopTiming::from_rendered(&loop_buf).source_sec_to_offset(bad_pos),
            0.0
        );

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: Arc::clone(&loop_buf),
            start_from_sec: Some(bad_pos),
        });
        assert!(
            engine.src_pos.is_finite(),
            "src_pos must stay finite for start_from_sec={bad_pos:?}"
        );
        assert_eq!(engine.src_pos, 0.0);

        let mut out = vec![0.0f32; 256 * 2];
        engine.render(&mut out);
        assert!(
            out.iter().all(|s| s.is_finite()),
            "rendered audio must stay finite for start_from_sec={bad_pos:?}"
        );
        let snap = atomics.snapshot();
        assert!(snap.position_sec.is_finite());
        assert!(snap.loop_offset_sec.is_finite());
    }

    garbage_rx.drain();
}

#[test]
fn render_handles_ragged_channels_without_panicking() {
    let sr = 48_000u32;
    let ragged_loop = Arc::new(RenderedLoop {
        channels: vec![vec![0.5; 480], vec![-0.25; 16]],
        sample_rate: sr,
        duration: 480.0 / sr as f64,
        source_start_sec: 0.0,
        source_end_sec: 480.0 / sr as f64,
        fade_samples: 0,
    });

    for out_ch in [1usize, 2usize] {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        atomics.set_volume(1.0);
        let (garbage_tx, mut garbage_rx) = garbage_queue();
        let mut engine = AudioEngineState::new(
            sr as f64,
            out_ch,
            atomics.create_snapshot_writer(),
            garbage_tx,
        );
        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: Arc::clone(&ragged_loop),
            start_from_sec: Some(0.0),
        });

        let mut out = vec![0.0f32; 480 * out_ch];
        engine.render(&mut out);
        assert!(out.iter().all(|s| s.is_finite()));
        if out_ch == 2 {
            // Past frame 16, missing right-channel samples fall back to 0.0 while left stays live.
            assert!(out[400 * 2].abs() > 0.1);
            assert_eq!(out[400 * 2 + 1], 0.0);
        }

        garbage_rx.drain();
    }
}

#[test]
fn audition_seam_and_trim_seek_guard_non_finite_and_extreme_values() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    atomics.set_volume(1.0);
    let (garbage_tx, mut garbage_rx) = garbage_queue();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);
    let loop_buf = make_test_loop(48_000); // 1.0 s

    for lead_seconds in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -5.0, 99.0] {
        engine.handle_command(CallbackCommand::AuditionSeam {
            buffer: Arc::clone(&loop_buf),
            lead_seconds,
        });
        assert!(
            engine.src_pos.is_finite() && engine.src_pos >= 0.0 && engine.src_pos < 48_000.0,
            "AuditionSeam src_pos out of range for lead={lead_seconds:?}: {}",
            engine.src_pos
        );

        let mut out = vec![0.0f32; 256 * 2];
        engine.render(&mut out);
        assert!(out.iter().all(|s| s.is_finite()));
        let snap = atomics.snapshot();
        assert!(snap.position_sec.is_finite());
        assert!(snap.loop_offset_sec.is_finite());
    }

    // Trim mode Seek with non-finite positions must keep src_pos finite inside the trim window.
    let audio = make_test_audio(48_000);
    engine.handle_command(CallbackCommand::PlayTrim {
        audio,
        start_sec: 0.2,
        end_sec: 0.8,
        from_sec: Some(0.3),
    });
    for bad_pos in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        engine.handle_command(CallbackCommand::Seek {
            position_sec: bad_pos,
        });
        assert!(
            engine.src_pos.is_finite() && engine.src_pos >= 9_600.0 && engine.src_pos < 38_400.0,
            "Trim Seek src_pos out of bounds for position={bad_pos:?}: {}",
            engine.src_pos
        );
        let mut out = vec![0.0f32; 128 * 2];
        engine.render(&mut out);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    garbage_rx.drain();
}

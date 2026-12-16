use std::sync::{Arc, Barrier, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::error::AppError;

use super::atomics::{EngineSnapshot, PlaybackAtomics, PlaybackMode};
use super::controller::PlaybackController;
use super::device::OutputStreamHandle;
use super::engine::AudioEngineState;
use super::engine::tests::{make_test_audio, make_test_loop};
use super::protocol::{COMMAND_QUEUE_CAPACITY, CallbackCommand, SequencedCommand, garbage_queue};
use super::worker::{
    ControllerCommand, forward_callback_command, run_controller_loop_with_factory,
};

#[test]
fn disconnected_controller_commands_clear_playing_and_mark_audio_unavailable() {
    let valid_loop = make_test_loop(4800);
    let valid_audio = make_test_audio(4800);

    for case in 0..3 {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        let (tx, rx) = mpsc::channel::<ControllerCommand>();
        drop(rx);
        let controller = PlaybackController::from_parts(tx, Arc::clone(&atomics));

        let state = match case {
            0 => controller.play_loop(Arc::clone(&valid_loop), Some(0.0)),
            1 => controller.audition_seam(Arc::clone(&valid_loop), 0.5),
            _ => controller.play_trim_preview(Arc::clone(&valid_audio), 0.0, 0.05, Some(0.0)),
        };

        assert!(!state.playing, "case {case} should not leave playing=true");
        assert!(
            !state.audio_available,
            "case {case} should mark audio_available=false"
        );
        assert!(
            state.audio_error.is_some(),
            "case {case} should record audio_error"
        );

        let polled = controller.get_state();
        assert!(!polled.playing);
        assert!(!polled.audio_available);
        assert!(polled.audio_error.is_some());

        let raw = atomics.snapshot();
        assert!(!raw.playing);
        assert!(!raw.audio_available);
        assert!(raw.audio_error.is_some());
    }
}

#[test]
fn disconnected_stream_channel_marks_audio_unavailable_and_stops_playing() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    let mut writer = atomics.create_snapshot_writer();
    writer.publish(EngineSnapshot {
        playing: true,
        mode: PlaybackMode::Loop,
        position_sec: 1.5,
        loop_offset_sec: 0.5,
        loop_duration_sec: 4.0,
        applied_cmd_seq: 1,
    });

    let (cb_tx, cb_rx) = rtrb::RingBuffer::<SequencedCommand>::new(COMMAND_QUEUE_CAPACITY);
    let (_garbage_tx, garbage_rx) = garbage_queue();
    drop(cb_rx);
    let mut endpoint = OutputStreamHandle {
        stream: None,
        cb_tx,
        garbage_rx,
    };

    let forwarded = forward_callback_command(
        &mut endpoint,
        SequencedCommand {
            seq: 2,
            command: CallbackCommand::Pause,
        },
        &atomics,
    );
    assert!(!forwarded);

    let snap = atomics.snapshot();
    assert!(!snap.playing);
    assert!(!snap.audio_available);
    assert!(snap.audio_error.is_some());
}

#[test]
fn seek_in_loop_and_trim_modes_updates_optimistic_loop_offset_sec() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_available();
    let (tx, _rx) = mpsc::channel::<ControllerCommand>();
    let controller = PlaybackController::from_parts(tx, Arc::clone(&atomics));

    let sr = 48_000u32;
    let loop_buf = Arc::new(RenderedLoop {
        channels: vec![vec![0.0; sr as usize * 8]],
        sample_rate: sr,
        duration: 8.0,
        source_start_sec: 2.0,
        source_end_sec: 10.04,
        fade_samples: 1920, // 0.04s crossfade head
    });

    let started = controller.play_loop(Arc::clone(&loop_buf), Some(2.04));
    assert_eq!(started.mode, PlaybackMode::Loop);
    assert!(started.playing);
    assert!((started.position_sec - 2.04).abs() < 1e-6);
    assert!(started.loop_offset_sec.abs() < 1e-6);

    // Seek into the middle of the loop body before the audio callback drains the command queue.
    let mid = controller.seek(6.04);
    assert!((mid.position_sec - 6.04).abs() < 1e-6);
    assert!(
        (mid.loop_offset_sec - 4.0).abs() < 1e-6,
        "expected loop_offset_sec=4.0, got {}",
        mid.loop_offset_sec
    );

    // Seek into the crossfade head [2.00, 2.04) wraps to the tail of RenderedLoop (7.98s).
    let head = controller.seek(2.02);
    assert!(
        (head.loop_offset_sec - 7.98).abs() < 1e-6,
        "expected wrapped loop_offset_sec=7.98, got {}",
        head.loop_offset_sec
    );

    // Trim preview seek clamps to [start_sec, end_sec] and updates offset relative to trim start.
    let audio = make_test_audio(sr as usize * 10);
    let trim_started = controller.play_trim_preview(audio, 1.5, 5.5, Some(2.0));
    assert_eq!(trim_started.mode, PlaybackMode::Trim);
    assert!((trim_started.loop_offset_sec - 0.5).abs() < 1e-6);

    let trim_seek = controller.seek(3.75);
    assert!((trim_seek.position_sec - 3.75).abs() < 1e-6);
    assert!((trim_seek.loop_offset_sec - 2.25).abs() < 1e-6);

    // Updating loop buffer while in Trim mode must not clobber trim duration.
    controller.update_loop_buffer(loop_buf);
    let after_update = controller.get_state();
    assert_eq!(after_update.mode, PlaybackMode::Trim);
    assert!((after_update.loop_duration_sec - 4.0).abs() < 1e-6);
}

#[test]
fn async_stream_init_forwards_commands_queued_before_ready_and_drains_retired_arcs() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_initializing();
    let (tx, rx) = mpsc::channel::<ControllerCommand>();
    let controller = PlaybackController::from_parts(tx, Arc::clone(&atomics));

    let init_gate = Arc::new(Barrier::new(2));
    let init_gate_bg = Arc::clone(&init_gate);
    let (cb_tx, mut cb_rx) = rtrb::RingBuffer::<SequencedCommand>::new(COMMAND_QUEUE_CAPACITY);
    let (garbage_tx, garbage_rx) = garbage_queue();
    let atomics_bg = Arc::clone(&atomics);

    let bg = thread::spawn(move || {
        run_controller_loop_with_factory(rx, atomics_bg, move || {
            init_gate_bg.wait();
            Ok(OutputStreamHandle {
                stream: None,
                cb_tx,
                garbage_rx,
            })
        });
    });

    // Queue commands while stream initialization is still paused in the background.
    let loop1 = make_test_loop(2400);
    let loop2 = make_test_loop(4800);
    let weak_loop1 = Arc::downgrade(&loop1);

    let optimistic = controller.play_loop(loop1, Some(0.01));
    assert!(optimistic.playing);
    assert!(optimistic.audio_available);
    controller.update_loop_buffer(loop2);

    // Release stream initialization and run the simulated audio callback.
    init_gate.wait();
    let mut engine =
        AudioEngineState::new(48_000.0, 2, atomics.create_snapshot_writer(), garbage_tx);
    for _ in 0..2 {
        let deadline = Instant::now() + Duration::from_secs(2);
        let cmd = loop {
            if let Ok(cmd) = cb_rx.pop() {
                break cmd;
            }
            assert!(
                Instant::now() < deadline,
                "queued command must be forwarded after init"
            );
            thread::sleep(Duration::from_millis(2));
        };
        engine.handle_sequenced_command(cmd);
    }

    // Wait for controller loop's periodic drain or shutdown to reclaim retired loop1 off-RT.
    controller.shutdown();
    bg.join().expect("controller thread panicked");
    assert_eq!(
        weak_loop1.strong_count(),
        0,
        "controller thread must drain retired Arc buffers"
    );
}

#[test]
fn async_stream_init_failure_clears_optimistic_pending_state_and_surfaces_error() {
    let atomics = Arc::new(PlaybackAtomics::new());
    atomics.mark_initializing();
    let (tx, rx) = mpsc::channel::<ControllerCommand>();
    let controller = PlaybackController::from_parts(tx, Arc::clone(&atomics));

    let init_gate = Arc::new(Barrier::new(2));
    let init_gate_bg = Arc::clone(&init_gate);
    let atomics_bg = Arc::clone(&atomics);

    let bg = thread::spawn(move || {
        run_controller_loop_with_factory(rx, atomics_bg, move || {
            init_gate_bg.wait();
            Err(AppError::AudioDevice("WASAPI unavailable".to_string()))
        });
    });

    let optimistic = controller.play_loop(make_test_loop(2400), Some(0.0));
    assert!(optimistic.playing);
    assert!(optimistic.audio_available);

    init_gate.wait();

    let deadline = Instant::now() + Duration::from_secs(2);
    while controller.get_state().audio_available && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }

    let settled = controller.get_state();
    assert!(!settled.playing);
    assert!(!settled.audio_available);
    assert_eq!(
        settled.audio_error.as_deref(),
        Some("Audio device error: WASAPI unavailable")
    );

    controller.shutdown();
    bg.join().expect("controller thread panicked");
}

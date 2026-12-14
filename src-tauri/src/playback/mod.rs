mod atomics;
mod device;
mod engine;

use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use crate::runtime::lock_or_recover;

pub use self::atomics::{PlaybackMode, PlaybackState};

use self::atomics::{EngineSnapshot, PlaybackAtomics};
use self::device::{OutputStreamHandle, create_output_stream};
use self::engine::{
    CallbackCommand, LoopTiming, SequencedCommand, compute_audition_offset,
    loop_offset_to_source_sec,
};

const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(350);
const GARBAGE_DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(25);
const COMMAND_FORWARD_TIMEOUT: Duration = Duration::from_millis(300);

enum ControllerCommand {
    Forward(SequencedCommand),
    Shutdown,
}

struct ControllerState {
    tx: mpsc::Sender<ControllerCommand>,
    next_cmd_seq: u64,
    pending: Option<EngineSnapshot>,
    loop_timing: Option<LoopTiming>,
    trim_range: Option<(f64, f64)>,
}

impl ControllerState {
    fn new(tx: mpsc::Sender<ControllerCommand>) -> Self {
        Self {
            tx,
            next_cmd_seq: 1,
            pending: None,
            loop_timing: None,
            trim_range: None,
        }
    }

    fn send(&mut self, atomics: &PlaybackAtomics, command: CallbackCommand) -> Option<u64> {
        let seq = self.next_cmd_seq;
        self.next_cmd_seq = self.next_cmd_seq.wrapping_add(1);
        match self.tx.send(ControllerCommand::Forward(SequencedCommand {
            seq,
            command,
        })) {
            Ok(()) => Some(seq),
            Err(_) => {
                self.pending = None;
                atomics.mark_unavailable_if_no_error("Audio controller thread is not running");
                None
            }
        }
    }

    fn dispatch_with_pending(
        &mut self,
        atomics: &PlaybackAtomics,
        command: CallbackCommand,
        mut next: EngineSnapshot,
    ) {
        if let Some(seq) = self.send(atomics, command) {
            next.applied_cmd_seq = seq;
            self.pending = Some(next);
        }
    }

    fn resolve_state(&mut self, atomics: &PlaybackAtomics) -> PlaybackState {
        let (snap, applied_seq) = atomics.snapshot_with_seq();
        if !snap.audio_available {
            self.pending = None;
            return snap;
        }
        if let Some(expected) = self.pending {
            if applied_seq >= expected.applied_cmd_seq {
                self.pending = None;
            } else {
                return PlaybackState {
                    playing: expected.playing,
                    mode: expected.mode,
                    position_sec: expected.position_sec,
                    loop_offset_sec: expected.loop_offset_sec,
                    loop_duration_sec: expected.loop_duration_sec,
                    audio_available: snap.audio_available,
                    audio_error: snap.audio_error,
                };
            }
        }
        snap
    }

    fn compute_optimistic_seek(&self, current: &PlaybackState, clamped_pos: f64) -> (f64, f64) {
        match current.mode {
            PlaybackMode::Loop => {
                if let Some(timing) = self.loop_timing {
                    if timing.duration > 0.0 {
                        let offset = timing.source_sec_to_offset(clamped_pos);
                        let pos = timing.offset_to_source_sec(offset);
                        (pos, offset)
                    } else {
                        (timing.source_start_sec, 0.0)
                    }
                } else if current.loop_duration_sec > 0.0 {
                    let body_start = current.position_sec - current.loop_offset_sec;
                    let offset = (clamped_pos - body_start).rem_euclid(current.loop_duration_sec);
                    (clamped_pos, offset)
                } else {
                    (clamped_pos, 0.0)
                }
            }
            PlaybackMode::Trim => {
                let (start_sec, end_sec) = self.trim_range.unwrap_or_else(|| {
                    let s = (current.position_sec - current.loop_offset_sec).max(0.0);
                    (s, s + current.loop_duration_sec.max(0.0))
                });
                let pos = clamped_pos.clamp(start_sec, end_sec);
                (pos, (pos - start_sec).max(0.0))
            }
            PlaybackMode::Idle => (0.0, 0.0),
        }
    }
}

struct ExitSignal(Arc<(Mutex<bool>, Condvar)>);

impl Drop for ExitSignal {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        *lock_or_recover(lock) = true;
        cv.notify_all();
    }
}

pub struct PlaybackController {
    state: Mutex<ControllerState>,
    atomics: Arc<PlaybackAtomics>,
    exited: Arc<(Mutex<bool>, Condvar)>,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
}

impl PlaybackController {
    pub fn new() -> Self {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_initializing();
        let (tx, rx) = mpsc::channel::<ControllerCommand>();
        let atomics_bg = Arc::clone(&atomics);
        let exited = Arc::new((Mutex::new(false), Condvar::new()));
        let exited_bg = Arc::clone(&exited);

        // Initialize the OS audio device asynchronously on the controller thread so slow
        // audio drivers never stall AppState construction or main window startup.
        let handle = match thread::Builder::new()
            .name("seamforge-audio".to_string())
            .spawn(move || {
                let _exit_signal = ExitSignal(exited_bg);
                audio_controller_loop(rx, atomics_bg);
            }) {
            Ok(handle) => Some(handle),
            Err(err) => {
                *lock_or_recover(&exited.0) = true;
                atomics.mark_unavailable(format!("Failed to start audio thread: {err}"));
                None
            }
        };

        Self {
            state: Mutex::new(ControllerState::new(tx)),
            atomics,
            exited,
            thread_handle: Mutex::new(handle),
        }
    }

    #[cfg(test)]
    fn from_parts(tx: mpsc::Sender<ControllerCommand>, atomics: Arc<PlaybackAtomics>) -> Self {
        Self {
            state: Mutex::new(ControllerState::new(tx)),
            atomics,
            exited: Arc::new((Mutex::new(true), Condvar::new())),
            thread_handle: Mutex::new(None),
        }
    }

    pub fn get_state(&self) -> PlaybackState {
        lock_or_recover(&self.state).resolve_state(&self.atomics)
    }

    pub fn play_loop(
        &self,
        buffer: Arc<RenderedLoop>,
        start_from_sec: Option<f64>,
    ) -> PlaybackState {
        let mut state = lock_or_recover(&self.state);
        if !self.atomics.is_audio_available() {
            state.pending = None;
            return self.atomics.snapshot();
        }
        if buffer.frame_count() == 0 || buffer.sample_rate == 0 {
            state.loop_timing = None;
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::PlayLoop {
                    buffer,
                    start_from_sec,
                },
                EngineSnapshot::idle(0),
            );
            return state.resolve_state(&self.atomics);
        }
        let timing = LoopTiming::from_rendered(&buffer);
        let offset = match start_from_sec {
            Some(pos_sec) => timing.source_sec_to_offset(pos_sec),
            None => {
                let st = state.resolve_state(&self.atomics);
                if st.mode == PlaybackMode::Loop && st.loop_offset_sec < buffer.duration {
                    st.loop_offset_sec.max(0.0)
                } else {
                    0.0
                }
            }
        };
        let duration = buffer.duration;
        state.loop_timing = Some(timing);
        state.dispatch_with_pending(
            &self.atomics,
            CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            },
            EngineSnapshot {
                playing: true,
                mode: PlaybackMode::Loop,
                position_sec: timing.offset_to_source_sec(offset),
                loop_offset_sec: offset,
                loop_duration_sec: duration,
                applied_cmd_seq: 0,
            },
        );
        state.resolve_state(&self.atomics)
    }

    pub fn update_loop_buffer(&self, buffer: Arc<RenderedLoop>) {
        let mut state = lock_or_recover(&self.state);
        let current = state.resolve_state(&self.atomics);
        let valid = buffer.frame_count() > 0 && buffer.sample_rate > 0;
        state.loop_timing = valid.then(|| LoopTiming::from_rendered(&buffer));

        let next_pending = if current.mode == PlaybackMode::Loop {
            if !valid {
                EngineSnapshot::idle(0)
            } else {
                let offset = if buffer.duration > 0.0 {
                    current.loop_offset_sec.rem_euclid(buffer.duration)
                } else {
                    0.0
                };
                EngineSnapshot {
                    playing: current.playing,
                    mode: PlaybackMode::Loop,
                    position_sec: loop_offset_to_source_sec(&buffer, offset),
                    loop_offset_sec: offset,
                    loop_duration_sec: buffer.duration,
                    applied_cmd_seq: 0,
                }
            }
        } else {
            EngineSnapshot {
                playing: current.playing,
                mode: current.mode,
                position_sec: current.position_sec,
                loop_offset_sec: current.loop_offset_sec,
                loop_duration_sec: current.loop_duration_sec,
                applied_cmd_seq: 0,
            }
        };

        if current.audio_available {
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::UpdateLoopBuffer { buffer },
                next_pending,
            );
        } else {
            let _ = state.send(&self.atomics, CallbackCommand::UpdateLoopBuffer { buffer });
        }
    }

    pub fn audition_seam(&self, buffer: Arc<RenderedLoop>, lead_seconds: f64) -> PlaybackState {
        let mut state = lock_or_recover(&self.state);
        if !self.atomics.is_audio_available() {
            state.pending = None;
            return self.atomics.snapshot();
        }
        if buffer.frame_count() == 0 || buffer.sample_rate == 0 {
            state.loop_timing = None;
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::AuditionSeam {
                    buffer,
                    lead_seconds,
                },
                EngineSnapshot::idle(0),
            );
            return state.resolve_state(&self.atomics);
        }
        let timing = LoopTiming::from_rendered(&buffer);
        let offset = compute_audition_offset(&buffer, lead_seconds);
        let duration = buffer.duration;
        state.loop_timing = Some(timing);
        state.dispatch_with_pending(
            &self.atomics,
            CallbackCommand::AuditionSeam {
                buffer,
                lead_seconds,
            },
            EngineSnapshot {
                playing: true,
                mode: PlaybackMode::Loop,
                position_sec: timing.offset_to_source_sec(offset),
                loop_offset_sec: offset,
                loop_duration_sec: duration,
                applied_cmd_seq: 0,
            },
        );
        state.resolve_state(&self.atomics)
    }

    pub fn play_trim_preview(
        &self,
        audio: Arc<AudioData>,
        start_sec: f64,
        end_sec: f64,
        from_sec: Option<f64>,
    ) -> PlaybackState {
        let mut state = lock_or_recover(&self.state);
        if !self.atomics.is_audio_available() {
            state.pending = None;
            return self.atomics.snapshot();
        }
        if audio.frame_count() == 0 || audio.sample_rate == 0 {
            state.trim_range = None;
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::PlayTrim {
                    audio,
                    start_sec,
                    end_sec,
                    from_sec,
                },
                EngineSnapshot::idle(0),
            );
            return state.resolve_state(&self.atomics);
        }
        let s = start_sec.clamp(0.0, audio.duration);
        let e = end_sec.clamp(s, audio.duration);
        let dur = (e - s).max(0.0);
        let pos = match from_sec {
            Some(f) if f >= s && f < e => f,
            _ => s,
        };
        state.trim_range = Some((s, e));
        state.dispatch_with_pending(
            &self.atomics,
            CallbackCommand::PlayTrim {
                audio,
                start_sec: s,
                end_sec: e,
                from_sec,
            },
            EngineSnapshot {
                playing: true,
                mode: PlaybackMode::Trim,
                position_sec: pos,
                loop_offset_sec: (pos - s).max(0.0),
                loop_duration_sec: dur,
                applied_cmd_seq: 0,
            },
        );
        state.resolve_state(&self.atomics)
    }

    pub fn pause(&self) -> PlaybackState {
        let mut state = lock_or_recover(&self.state);
        let current = state.resolve_state(&self.atomics);
        if current.audio_available {
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::Pause,
                EngineSnapshot {
                    playing: false,
                    mode: current.mode,
                    position_sec: current.position_sec,
                    loop_offset_sec: current.loop_offset_sec,
                    loop_duration_sec: current.loop_duration_sec,
                    applied_cmd_seq: 0,
                },
            );
        } else {
            let _ = state.send(&self.atomics, CallbackCommand::Pause);
        }
        state.resolve_state(&self.atomics)
    }

    pub fn seek(&self, position_sec: f64) -> PlaybackState {
        let clamped = if position_sec.is_finite() {
            position_sec.max(0.0)
        } else {
            0.0
        };
        let mut state = lock_or_recover(&self.state);
        let current = state.resolve_state(&self.atomics);
        if current.audio_available {
            let (next_pos, next_offset) = state.compute_optimistic_seek(&current, clamped);
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::Seek {
                    position_sec: clamped,
                },
                EngineSnapshot {
                    playing: current.playing,
                    mode: current.mode,
                    position_sec: next_pos,
                    loop_offset_sec: next_offset,
                    loop_duration_sec: current.loop_duration_sec,
                    applied_cmd_seq: 0,
                },
            );
        } else {
            let _ = state.send(
                &self.atomics,
                CallbackCommand::Seek {
                    position_sec: clamped,
                },
            );
        }
        state.resolve_state(&self.atomics)
    }

    pub fn set_volume(&self, volume: f32) -> f32 {
        self.atomics.set_volume(volume)
    }

    pub fn reset(&self) {
        let mut state = lock_or_recover(&self.state);
        state.loop_timing = None;
        state.trim_range = None;
        if self.atomics.is_audio_available() {
            state.dispatch_with_pending(
                &self.atomics,
                CallbackCommand::Reset,
                EngineSnapshot::idle(0),
            );
        } else {
            let _ = state.send(&self.atomics, CallbackCommand::Reset);
            state.pending = None;
        }
    }

    pub fn shutdown(&self) {
        {
            let mut state = lock_or_recover(&self.state);
            state.pending = None;
            state.loop_timing = None;
            state.trim_range = None;
            self.atomics.mark_stopped();
            let _ = state.tx.send(ControllerCommand::Shutdown);
        }
        if let Some(handle) = lock_or_recover(&self.thread_handle).take() {
            // Wait briefly for the controller thread to pause and drop the audio stream cleanly
            // without stalling app exit if an audio driver hangs.
            let (lock, cv) = &*self.exited;
            let done = lock_or_recover(lock);
            let (done, _) = cv
                .wait_timeout_while(done, SHUTDOWN_JOIN_TIMEOUT, |exited| !*exited)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *done {
                let _ = handle.join();
            }
        }
    }
}

impl Default for PlaybackController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PlaybackController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn forward_callback_command(
    endpoint: &mut OutputStreamHandle,
    mut cb_cmd: SequencedCommand,
    atomics: &PlaybackAtomics,
) -> bool {
    let deadline = Instant::now() + COMMAND_FORWARD_TIMEOUT;
    loop {
        endpoint.garbage_rx.drain();
        if endpoint.cb_tx.is_abandoned() {
            atomics.mark_unavailable_if_no_error("Audio output stream stopped accepting commands");
            return false;
        }
        match endpoint.cb_tx.push(cb_cmd) {
            Ok(()) => return true,
            Err(rtrb::PushError::Full(unsent)) => {
                if Instant::now() >= deadline {
                    atomics.mark_unavailable_if_no_error(
                        "Audio output command queue overflowed (stream stalled)",
                    );
                    return false;
                }
                cb_cmd = unsent;
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

fn audio_controller_loop(rx: mpsc::Receiver<ControllerCommand>, atomics: Arc<PlaybackAtomics>) {
    let atomics_init = Arc::clone(&atomics);
    run_controller_loop_with_factory(rx, atomics, move || create_output_stream(atomics_init));
}

fn run_controller_loop_with_factory<F>(
    rx: mpsc::Receiver<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    init_stream: F,
) where
    F: FnOnce() -> Result<OutputStreamHandle, AppError>,
{
    let mut endpoint = match init_stream() {
        Ok(ep) => {
            atomics.mark_available();
            Some(ep)
        }
        Err(err) => {
            atomics.mark_unavailable(err.to_string());
            None
        }
    };

    let mut last_sent_seq = 0u64;

    loop {
        let needs_drain_poll = endpoint.is_some()
            && !atomics.has_fatal_stream_error()
            && atomics.applied_cmd_seq() < last_sent_seq;

        let next_cmd = if needs_drain_poll {
            match rx.recv_timeout(GARBAGE_DRAIN_POLL_INTERVAL) {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(ref mut ep) = endpoint {
                        ep.garbage_rx.drain();
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            if let Some(ref mut ep) = endpoint {
                ep.garbage_rx.drain();
            }
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };

        match next_cmd {
            ControllerCommand::Forward(cb_cmd) => {
                let failed = if let Some(ref mut ep) = endpoint {
                    let cmd_seq = cb_cmd.seq;
                    if forward_callback_command(ep, cb_cmd, &atomics) {
                        last_sent_seq = cmd_seq;
                        ep.garbage_rx.drain();
                        false
                    } else {
                        true
                    }
                } else {
                    false
                };

                if failed && let Some(ep) = endpoint.take() {
                    ep.stop_and_drop();
                }
            }
            ControllerCommand::Shutdown => break,
        }
    }

    if let Some(ep) = endpoint {
        ep.stop_and_drop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::engine::tests::{make_test_audio, make_test_loop};
    use crate::playback::engine::{AudioEngineState, COMMAND_QUEUE_CAPACITY, garbage_queue};
    use std::sync::Barrier;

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
}

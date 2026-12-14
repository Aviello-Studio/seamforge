mod atomics;
mod device;
mod engine;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::model::AudioData;

pub use self::atomics::{PlaybackMode, PlaybackState};

use self::atomics::PlaybackAtomics;
use self::device::create_output_stream;
use self::engine::{
    CallbackCommand, GARBAGE_QUEUE_CAPACITY, LoopTiming, SequencedCommand, compute_audition_offset,
    loop_offset_to_source_sec,
};

const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(350);
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);
const GARBAGE_DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_UNAPPLIED_CALLBACK_CMDS: u64 = (GARBAGE_QUEUE_CAPACITY / 2) as u64;

enum ControllerCommand {
    Forward(SequencedCommand),
    Shutdown,
}

#[derive(Debug, Clone, Copy)]
struct PendingState {
    seq: u64,
    playing: bool,
    mode: PlaybackMode,
    position_sec: f64,
    loop_offset_sec: f64,
    loop_duration_sec: f64,
}

impl PendingState {
    fn idle(seq: u64) -> Self {
        Self {
            seq,
            playing: false,
            mode: PlaybackMode::Idle,
            position_sec: 0.0,
            loop_offset_sec: 0.0,
            loop_duration_sec: 0.0,
        }
    }
}

#[derive(Default)]
struct ControllerMirror {
    pending: Option<PendingState>,
    loop_timing: Option<LoopTiming>,
    trim_range: Option<(f64, f64)>,
}

pub struct PlaybackController {
    tx: mpsc::Sender<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    next_cmd_seq: AtomicU64,
    mirror: Mutex<ControllerMirror>,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
}

impl PlaybackController {
    pub fn new() -> Self {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_initializing();
        let (tx, rx) = mpsc::channel::<ControllerCommand>();
        let atomics_bg = Arc::clone(&atomics);

        // Initialize the OS audio device asynchronously on the controller thread so slow
        // audio drivers never stall AppState construction or main window startup.
        let handle = match thread::Builder::new()
            .name("seamforge-audio".to_string())
            .spawn(move || {
                audio_controller_loop(rx, atomics_bg);
            }) {
            Ok(handle) => Some(handle),
            Err(err) => {
                atomics.mark_unavailable(format!("Failed to start audio thread: {err}"));
                None
            }
        };

        Self {
            tx,
            atomics,
            next_cmd_seq: AtomicU64::new(1),
            mirror: Mutex::new(ControllerMirror::default()),
            thread_handle: Mutex::new(handle),
        }
    }

    #[cfg(test)]
    fn from_parts(tx: mpsc::Sender<ControllerCommand>, atomics: Arc<PlaybackAtomics>) -> Self {
        Self {
            tx,
            atomics,
            next_cmd_seq: AtomicU64::new(1),
            mirror: Mutex::new(ControllerMirror::default()),
            thread_handle: Mutex::new(None),
        }
    }

    fn set_pending(&self, state: PendingState) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.pending = Some(state);
        }
    }

    fn set_loop_timing(&self, timing: Option<LoopTiming>) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.loop_timing = timing;
        }
    }

    fn set_trim_range(&self, range: Option<(f64, f64)>) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.trim_range = range;
        }
    }

    fn clear_pending(&self) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.pending = None;
        }
    }

    fn clear_mirror(&self) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.pending = None;
            mirror.loop_timing = None;
            mirror.trim_range = None;
        }
    }

    fn compute_optimistic_seek(&self, current: &PlaybackState, clamped_pos: f64) -> (f64, f64) {
        let (loop_timing, trim_range) = match self.mirror.lock() {
            Ok(mirror) => (mirror.loop_timing, mirror.trim_range),
            Err(_) => (None, None),
        };

        match current.mode {
            PlaybackMode::Loop => {
                if let Some(timing) = loop_timing {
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
                let (start_sec, end_sec) = trim_range.unwrap_or_else(|| {
                    let s = (current.position_sec - current.loop_offset_sec).max(0.0);
                    (s, s + current.loop_duration_sec.max(0.0))
                });
                let pos = clamped_pos.clamp(start_sec, end_sec);
                (pos, (pos - start_sec).max(0.0))
            }
            PlaybackMode::Idle => (0.0, 0.0),
        }
    }

    fn send(&self, command: CallbackCommand) -> Option<u64> {
        let seq = self.next_cmd_seq.fetch_add(1, Ordering::Relaxed);
        match self.tx.send(ControllerCommand::Forward(SequencedCommand {
            seq,
            command,
        })) {
            Ok(()) => Some(seq),
            Err(_) => {
                self.clear_pending();
                self.atomics
                    .mark_unavailable_if_no_error("Audio controller thread is not running");
                None
            }
        }
    }

    pub fn get_state(&self) -> PlaybackState {
        let (snap, applied_seq) = self.atomics.snapshot_with_seq();
        if !snap.audio_available {
            self.clear_pending();
            return snap;
        }
        if let Ok(mut mirror) = self.mirror.lock()
            && let Some(expected) = mirror.pending
        {
            if applied_seq >= expected.seq {
                mirror.pending = None;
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

    pub fn play_loop(
        &self,
        buffer: Arc<RenderedLoop>,
        start_from_sec: Option<f64>,
    ) -> PlaybackState {
        if !self.atomics.is_audio_available() {
            self.clear_pending();
            return self.atomics.snapshot();
        }
        let loop_frames = buffer.channels.first().map_or(0, Vec::len);
        if loop_frames == 0 || buffer.sample_rate == 0 {
            self.set_loop_timing(None);
            if let Some(seq) = self.send(CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            }) {
                self.set_pending(PendingState::idle(seq));
            }
            return self.get_state();
        }
        let timing = LoopTiming::from_rendered(&buffer);
        let offset = match start_from_sec {
            Some(pos_sec) => timing.source_sec_to_offset(pos_sec),
            None => {
                let st = self.get_state();
                if st.mode == PlaybackMode::Loop && st.loop_offset_sec < buffer.duration {
                    st.loop_offset_sec.max(0.0)
                } else {
                    0.0
                }
            }
        };
        let pos_sec = timing.offset_to_source_sec(offset);
        let duration = buffer.duration;
        self.set_loop_timing(Some(timing));
        if let Some(seq) = self.send(CallbackCommand::PlayLoop {
            buffer,
            start_from_sec,
        }) {
            self.set_pending(PendingState {
                seq,
                playing: true,
                mode: PlaybackMode::Loop,
                position_sec: pos_sec,
                loop_offset_sec: offset,
                loop_duration_sec: duration,
            });
        }
        self.get_state()
    }

    pub fn update_loop_buffer(&self, buffer: Arc<RenderedLoop>) {
        let current = self.get_state();
        let loop_frames = buffer.channels.first().map_or(0, Vec::len);
        let valid = loop_frames > 0 && buffer.sample_rate > 0;
        let timing = valid.then(|| LoopTiming::from_rendered(&buffer));
        self.set_loop_timing(timing);

        let next_pending = if current.mode == PlaybackMode::Loop {
            if !valid {
                PendingState::idle(0)
            } else {
                let offset = if buffer.duration > 0.0 {
                    current.loop_offset_sec.rem_euclid(buffer.duration)
                } else {
                    0.0
                };
                let pos = loop_offset_to_source_sec(&buffer, offset);
                PendingState {
                    seq: 0,
                    playing: current.playing,
                    mode: PlaybackMode::Loop,
                    position_sec: pos,
                    loop_offset_sec: offset,
                    loop_duration_sec: buffer.duration,
                }
            }
        } else {
            PendingState {
                seq: 0,
                playing: current.playing,
                mode: current.mode,
                position_sec: current.position_sec,
                loop_offset_sec: current.loop_offset_sec,
                loop_duration_sec: buffer.duration,
            }
        };
        if let Some(seq) = self.send(CallbackCommand::UpdateLoopBuffer { buffer })
            && current.audio_available
        {
            self.set_pending(PendingState {
                seq,
                ..next_pending
            });
        }
    }

    pub fn audition_seam(&self, buffer: Arc<RenderedLoop>, lead_seconds: f64) -> PlaybackState {
        if !self.atomics.is_audio_available() {
            self.clear_pending();
            return self.atomics.snapshot();
        }
        let loop_frames = buffer.channels.first().map_or(0, Vec::len);
        if loop_frames == 0 || buffer.sample_rate == 0 {
            self.set_loop_timing(None);
            if let Some(seq) = self.send(CallbackCommand::AuditionSeam {
                buffer,
                lead_seconds,
            }) {
                self.set_pending(PendingState::idle(seq));
            }
            return self.get_state();
        }
        let timing = LoopTiming::from_rendered(&buffer);
        let offset = compute_audition_offset(&buffer, lead_seconds);
        let pos = timing.offset_to_source_sec(offset);
        let duration = buffer.duration;
        self.set_loop_timing(Some(timing));
        if let Some(seq) = self.send(CallbackCommand::AuditionSeam {
            buffer,
            lead_seconds,
        }) {
            self.set_pending(PendingState {
                seq,
                playing: true,
                mode: PlaybackMode::Loop,
                position_sec: pos,
                loop_offset_sec: offset,
                loop_duration_sec: duration,
            });
        }
        self.get_state()
    }

    pub fn play_trim_preview(
        &self,
        audio: Arc<AudioData>,
        start_sec: f64,
        end_sec: f64,
        from_sec: Option<f64>,
    ) -> PlaybackState {
        if !self.atomics.is_audio_available() {
            self.clear_pending();
            return self.atomics.snapshot();
        }
        if audio.frame_count() == 0 || audio.sample_rate == 0 {
            self.set_trim_range(None);
            if let Some(seq) = self.send(CallbackCommand::PlayTrim {
                audio,
                start_sec,
                end_sec,
                from_sec,
            }) {
                self.set_pending(PendingState::idle(seq));
            }
            return self.get_state();
        }
        let s = start_sec.clamp(0.0, audio.duration);
        let e = end_sec.clamp(s, audio.duration);
        let dur = (e - s).max(0.0);
        let pos = match from_sec {
            Some(f) if f >= s && f < e => f,
            _ => s,
        };
        self.set_trim_range(Some((s, e)));
        if let Some(seq) = self.send(CallbackCommand::PlayTrim {
            audio,
            start_sec: s,
            end_sec: e,
            from_sec,
        }) {
            self.set_pending(PendingState {
                seq,
                playing: true,
                mode: PlaybackMode::Trim,
                position_sec: pos,
                loop_offset_sec: (pos - s).max(0.0),
                loop_duration_sec: dur,
            });
        }
        self.get_state()
    }

    pub fn pause(&self) -> PlaybackState {
        let current = self.get_state();
        if let Some(seq) = self.send(CallbackCommand::Pause)
            && current.audio_available
        {
            self.set_pending(PendingState {
                seq,
                playing: false,
                mode: current.mode,
                position_sec: current.position_sec,
                loop_offset_sec: current.loop_offset_sec,
                loop_duration_sec: current.loop_duration_sec,
            });
        }
        self.get_state()
    }

    pub fn seek(&self, position_sec: f64) -> PlaybackState {
        let clamped = if position_sec.is_finite() {
            position_sec.max(0.0)
        } else {
            0.0
        };
        let current = self.get_state();
        if let Some(seq) = self.send(CallbackCommand::Seek {
            position_sec: clamped,
        }) && current.audio_available
        {
            let (next_pos, next_offset) = self.compute_optimistic_seek(&current, clamped);
            self.set_pending(PendingState {
                seq,
                playing: current.playing,
                mode: current.mode,
                position_sec: next_pos,
                loop_offset_sec: next_offset,
                loop_duration_sec: current.loop_duration_sec,
            });
        }
        self.get_state()
    }

    pub fn set_volume(&self, volume: f32) -> f32 {
        self.atomics.set_volume(volume)
    }

    pub fn reset(&self) {
        self.set_loop_timing(None);
        self.set_trim_range(None);
        if let Some(seq) = self.send(CallbackCommand::Reset) {
            if self.atomics.is_audio_available() {
                self.set_pending(PendingState::idle(seq));
            } else {
                self.clear_pending();
            }
        }
    }

    pub fn shutdown(&self) {
        self.clear_mirror();
        self.atomics.mark_stopped();
        let _ = self.tx.send(ControllerCommand::Shutdown);
        if let Ok(mut guard) = self.thread_handle.lock()
            && let Some(handle) = guard.take()
        {
            // Give the audio controller thread a brief window to pause and drop the audio
            // output stream cleanly without hanging app exit if the audio driver stalls.
            let deadline = Instant::now() + SHUTDOWN_JOIN_TIMEOUT;
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(SHUTDOWN_POLL_INTERVAL);
            }
            if handle.is_finished() {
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

trait StreamEndpoint {
    fn sender(&mut self) -> &mut rtrb::Producer<SequencedCommand>;
    fn drain_garbage(&mut self);
    fn stop_and_drop(self);
}

impl StreamEndpoint for device::OutputStreamHandle {
    fn sender(&mut self) -> &mut rtrb::Producer<SequencedCommand> {
        &mut self.cb_tx
    }

    fn drain_garbage(&mut self) {
        self.garbage_rx.drain();
    }

    fn stop_and_drop(self) {
        device::OutputStreamHandle::stop_and_drop(self);
    }
}

fn forward_callback_command(
    cb_tx: &mut rtrb::Producer<SequencedCommand>,
    mut cb_cmd: SequencedCommand,
    atomics: &PlaybackAtomics,
) -> bool {
    let deadline = Instant::now() + GARBAGE_DRAIN_POLL_INTERVAL;
    loop {
        if cb_tx.is_abandoned() {
            atomics.mark_unavailable_if_no_error("Audio output stream stopped accepting commands");
            return false;
        }
        match cb_tx.push(cb_cmd) {
            Ok(()) => return true,
            Err(rtrb::PushError::Full(unsent)) => {
                if Instant::now() >= deadline {
                    atomics.mark_unavailable_if_no_error(
                        "Audio output command queue overflowed (stream stalled)",
                    );
                    return false;
                }
                cb_cmd = unsent;
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn audio_controller_loop(rx: mpsc::Receiver<ControllerCommand>, atomics: Arc<PlaybackAtomics>) {
    let atomics_init = Arc::clone(&atomics);
    run_controller_loop_with_factory(rx, atomics, move || create_output_stream(atomics_init));
}

fn run_controller_loop_with_factory<E, F>(
    rx: mpsc::Receiver<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    init_stream: F,
) where
    E: StreamEndpoint,
    F: FnOnce() -> Result<E, crate::error::AppError>,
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
                        ep.drain_garbage();
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            if let Some(ref mut ep) = endpoint {
                ep.drain_garbage();
            }
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };

        match next_cmd {
            ControllerCommand::Forward(cb_cmd) => {
                let failed = if let Some(ref mut ep) = endpoint {
                    ep.drain_garbage();
                    let throttle_deadline = Instant::now() + GARBAGE_DRAIN_POLL_INTERVAL;
                    while last_sent_seq.saturating_sub(atomics.applied_cmd_seq())
                        >= MAX_UNAPPLIED_CALLBACK_CMDS
                        && !atomics.has_fatal_stream_error()
                        && Instant::now() < throttle_deadline
                    {
                        thread::sleep(Duration::from_millis(2));
                        ep.drain_garbage();
                    }

                    let cmd_seq = cb_cmd.seq;
                    if forward_callback_command(ep.sender(), cb_cmd, &atomics) {
                        last_sent_seq = cmd_seq;
                        ep.drain_garbage();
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
    use super::atomics::EngineSnapshot;
    use super::*;
    use crate::error::AppError;
    use crate::playback::engine::tests::{make_test_audio, make_test_loop};
    use crate::playback::engine::{
        AudioEngineState, COMMAND_QUEUE_CAPACITY, GarbageConsumer, garbage_queue,
    };
    use std::sync::Barrier;

    struct MockEndpoint {
        cb_tx: rtrb::Producer<SequencedCommand>,
        garbage_rx: GarbageConsumer,
    }

    impl StreamEndpoint for MockEndpoint {
        fn sender(&mut self) -> &mut rtrb::Producer<SequencedCommand> {
            &mut self.cb_tx
        }

        fn drain_garbage(&mut self) {
            self.garbage_rx.drain();
        }

        fn stop_and_drop(mut self) {
            drop(self.cb_tx);
            self.garbage_rx.drain();
        }
    }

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

        let (mut cb_tx, cb_rx) = rtrb::RingBuffer::<SequencedCommand>::new(COMMAND_QUEUE_CAPACITY);
        drop(cb_rx);

        let forwarded = forward_callback_command(
            &mut cb_tx,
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
                Ok(MockEndpoint { cb_tx, garbage_rx })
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
            run_controller_loop_with_factory::<MockEndpoint, _>(rx, atomics_bg, move || {
                init_gate_bg.wait();
                Err(AppError::AudioDevice(
                    "No audio output device found".to_string(),
                ))
            });
        });

        let optimistic = controller.play_loop(make_test_loop(2400), Some(0.0));
        assert!(optimistic.playing);

        init_gate.wait();
        controller.shutdown();
        bg.join().expect("controller thread panicked");

        // Verify direct failure path without shutdown override.
        let failed_atomics = Arc::new(PlaybackAtomics::new());
        failed_atomics.mark_initializing();
        let (tx2, rx2) = mpsc::channel::<ControllerCommand>();
        let controller2 = PlaybackController::from_parts(tx2, Arc::clone(&failed_atomics));
        let _ = controller2.play_loop(make_test_loop(2400), Some(0.0));

        let bg2 = thread::spawn({
            let atomics_bg2 = Arc::clone(&failed_atomics);
            move || {
                run_controller_loop_with_factory::<MockEndpoint, _>(rx2, atomics_bg2, || {
                    Err(AppError::AudioDevice("WASAPI unavailable".to_string()))
                });
            }
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while controller2.get_state().audio_available && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }

        let settled = controller2.get_state();
        assert!(!settled.playing);
        assert!(!settled.audio_available);
        assert_eq!(
            settled.audio_error.as_deref(),
            Some("Audio device error: WASAPI unavailable")
        );

        controller2.shutdown();
        bg2.join().expect("controller2 thread panicked");
    }
}

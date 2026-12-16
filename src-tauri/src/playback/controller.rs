use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use seamforge_core::dsp::{LoopTiming, RenderedLoop};
use seamforge_core::model::AudioData;

use crate::runtime::lock_or_recover;

use super::atomics::{EngineSnapshot, PlaybackAtomics, PlaybackMode, PlaybackState};
use super::protocol::{CallbackCommand, SequencedCommand};
use super::worker::{ControllerCommand, ExitSignal, audio_controller_loop};

const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(350);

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

#[cfg(test)]
pub(crate) struct TestPlaybackDrain {
    _rx: mpsc::Receiver<ControllerCommand>,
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
    pub(super) fn from_parts(
        tx: mpsc::Sender<ControllerCommand>,
        atomics: Arc<PlaybackAtomics>,
    ) -> Self {
        Self {
            state: Mutex::new(ControllerState::new(tx)),
            atomics,
            exited: Arc::new((Mutex::new(true), Condvar::new())),
            thread_handle: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test() -> (Self, TestPlaybackDrain) {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        let (tx, rx) = mpsc::channel::<ControllerCommand>();
        (Self::from_parts(tx, atomics), TestPlaybackDrain { _rx: rx })
    }

    fn dispatch_when_available<F>(&self, build: F) -> PlaybackState
    where
        F: FnOnce(&mut ControllerState) -> (CallbackCommand, EngineSnapshot),
    {
        let mut state = lock_or_recover(&self.state);
        if !self.atomics.is_audio_available() {
            state.pending = None;
            return self.atomics.snapshot();
        }
        let (command, next) = build(&mut state);
        state.dispatch_with_pending(&self.atomics, command, next);
        state.resolve_state(&self.atomics)
    }

    pub fn get_state(&self) -> PlaybackState {
        lock_or_recover(&self.state).resolve_state(&self.atomics)
    }

    pub fn play_loop(
        &self,
        buffer: Arc<RenderedLoop>,
        start_from_sec: Option<f64>,
    ) -> PlaybackState {
        self.dispatch_when_available(|state| {
            if buffer.frame_count() == 0 || buffer.sample_rate == 0 {
                state.loop_timing = None;
                return (
                    CallbackCommand::PlayLoop {
                        buffer,
                        start_from_sec,
                    },
                    EngineSnapshot::idle(0),
                );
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
            (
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
            )
        })
    }

    pub fn update_loop_buffer(&self, buffer: Arc<RenderedLoop>) {
        let mut state = lock_or_recover(&self.state);
        let current = state.resolve_state(&self.atomics);
        let valid = buffer.frame_count() > 0 && buffer.sample_rate > 0;
        let timing = valid.then(|| LoopTiming::from_rendered(&buffer));
        state.loop_timing = timing;

        let next_pending = if current.mode == PlaybackMode::Loop {
            match timing {
                None => EngineSnapshot::idle(0),
                Some(timing) => {
                    let offset = if buffer.duration > 0.0 {
                        current.loop_offset_sec.rem_euclid(buffer.duration)
                    } else {
                        0.0
                    };
                    EngineSnapshot {
                        playing: current.playing,
                        mode: PlaybackMode::Loop,
                        position_sec: timing.offset_to_source_sec(offset),
                        loop_offset_sec: offset,
                        loop_duration_sec: buffer.duration,
                        applied_cmd_seq: 0,
                    }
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
        self.dispatch_when_available(|state| {
            if buffer.frame_count() == 0 || buffer.sample_rate == 0 {
                state.loop_timing = None;
                return (
                    CallbackCommand::AuditionSeam {
                        buffer,
                        lead_seconds,
                    },
                    EngineSnapshot::idle(0),
                );
            }
            let timing = LoopTiming::from_rendered(&buffer);
            let offset = timing.compute_audition_offset(lead_seconds);
            let duration = buffer.duration;
            state.loop_timing = Some(timing);
            (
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
            )
        })
    }

    pub fn play_trim_preview(
        &self,
        audio: Arc<AudioData>,
        start_sec: f64,
        end_sec: f64,
        from_sec: Option<f64>,
    ) -> PlaybackState {
        self.dispatch_when_available(|state| {
            if audio.frame_count() == 0 || audio.sample_rate == 0 {
                state.trim_range = None;
                return (
                    CallbackCommand::PlayTrim {
                        audio,
                        start_sec,
                        end_sec,
                        from_sec,
                    },
                    EngineSnapshot::idle(0),
                );
            }
            let s = start_sec.clamp(0.0, audio.duration);
            let e = end_sec.clamp(s, audio.duration);
            let dur = (e - s).max(0.0);
            let pos = match from_sec {
                Some(f) if f >= s && f < e => f,
                _ => s,
            };
            state.trim_range = Some((s, e));
            (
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
            )
        })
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

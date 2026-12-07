use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    ErrorKind, FromSample, I24, OutputCallbackInfo, SampleFormat, SizedSample, Stream,
    StreamConfig, SupportedStreamConfig, U24,
};
use serde::Serialize;

use crate::audio_io::AudioData;
use crate::dsp::RenderedLoop;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackMode {
    Idle,
    Loop,
    Trim,
}

impl PlaybackMode {
    fn to_u8(self) -> u8 {
        match self {
            PlaybackMode::Idle => 0,
            PlaybackMode::Loop => 1,
            PlaybackMode::Trim => 2,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => PlaybackMode::Loop,
            2 => PlaybackMode::Trim,
            _ => PlaybackMode::Idle,
        }
    }
}

const STREAM_ERR_NONE: u8 = 0;
const STREAM_ERR_DEVICE_NOT_AVAILABLE: u8 = 1;
const STREAM_ERR_STREAM_INVALIDATED: u8 = 2;
const STREAM_ERR_HOST_UNAVAILABLE: u8 = 3;
const STREAM_ERR_DEVICE_BUSY: u8 = 4;
const STREAM_ERR_PERMISSION_DENIED: u8 = 5;
const STREAM_ERR_RESOURCE_EXHAUSTED: u8 = 6;
const STREAM_ERR_UNSUPPORTED_CONFIG: u8 = 7;
const STREAM_ERR_UNSUPPORTED_OPERATION: u8 = 8;
const STREAM_ERR_INVALID_INPUT: u8 = 9;
const STREAM_ERR_BACKEND: u8 = 10;
const STREAM_ERR_OTHER: u8 = 11;

fn cpal_error_to_code(err: &cpal::Error) -> u8 {
    match err.kind() {
        // Non-fatal notifications where CPAL keeps the stream running.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun => STREAM_ERR_NONE,
        ErrorKind::DeviceNotAvailable => STREAM_ERR_DEVICE_NOT_AVAILABLE,
        ErrorKind::StreamInvalidated => STREAM_ERR_STREAM_INVALIDATED,
        ErrorKind::HostUnavailable => STREAM_ERR_HOST_UNAVAILABLE,
        ErrorKind::DeviceBusy => STREAM_ERR_DEVICE_BUSY,
        ErrorKind::PermissionDenied => STREAM_ERR_PERMISSION_DENIED,
        ErrorKind::ResourceExhausted => STREAM_ERR_RESOURCE_EXHAUSTED,
        ErrorKind::UnsupportedConfig => STREAM_ERR_UNSUPPORTED_CONFIG,
        ErrorKind::UnsupportedOperation => STREAM_ERR_UNSUPPORTED_OPERATION,
        ErrorKind::InvalidInput => STREAM_ERR_INVALID_INPUT,
        ErrorKind::BackendError => STREAM_ERR_BACKEND,
        ErrorKind::Other | _ => STREAM_ERR_OTHER,
    }
}

fn stream_error_message(code: u8) -> Option<&'static str> {
    match code {
        STREAM_ERR_NONE => None,
        STREAM_ERR_DEVICE_NOT_AVAILABLE => Some("Audio output device is no longer available"),
        STREAM_ERR_STREAM_INVALIDATED => Some("Audio output stream was invalidated"),
        STREAM_ERR_HOST_UNAVAILABLE => Some("Audio host subsystem is unavailable"),
        STREAM_ERR_DEVICE_BUSY => Some("Audio output device is busy"),
        STREAM_ERR_PERMISSION_DENIED => Some("Permission denied for audio output device"),
        STREAM_ERR_RESOURCE_EXHAUSTED => Some("Audio subsystem resource limit reached"),
        STREAM_ERR_UNSUPPORTED_CONFIG => Some("Audio output stream configuration is unsupported"),
        STREAM_ERR_UNSUPPORTED_OPERATION => Some("Unsupported audio output operation"),
        STREAM_ERR_INVALID_INPUT => Some("Invalid audio output parameter"),
        STREAM_ERR_BACKEND => Some("Audio backend error"),
        _ => Some("Audio output stream error"),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackState {
    pub playing: bool,
    pub mode: PlaybackMode,
    pub position_sec: f64,
    pub loop_offset_sec: f64,
    pub loop_duration_sec: f64,
    pub audio_available: bool,
    pub audio_error: Option<String>,
}

struct PlaybackAtomics {
    // Single-writer seqlock sequence counter (even = quiescent, odd = write in progress).
    // Only the real-time audio engine writes the seqlock fields.
    seq: AtomicU64,
    playing: AtomicBool,
    mode: AtomicU8,
    position_bits: AtomicU64,
    loop_offset_bits: AtomicU64,
    loop_duration_bits: AtomicU64,
    applied_cmd_seq: AtomicU64,
    volume_bits: AtomicU32,
    audio_available: AtomicBool,
    playback_halted: AtomicBool,
    stream_error_code: AtomicU8,
    // Control-plane error message; never accessed from CPAL data or error callbacks.
    setup_error: Mutex<Option<String>>,
}

impl PlaybackAtomics {
    fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            mode: AtomicU8::new(PlaybackMode::Idle.to_u8()),
            position_bits: AtomicU64::new(0.0f64.to_bits()),
            loop_offset_bits: AtomicU64::new(0.0f64.to_bits()),
            loop_duration_bits: AtomicU64::new(0.0f64.to_bits()),
            applied_cmd_seq: AtomicU64::new(0),
            volume_bits: AtomicU32::new(0.85f32.to_bits()),
            audio_available: AtomicBool::new(false),
            playback_halted: AtomicBool::new(false),
            stream_error_code: AtomicU8::new(STREAM_ERR_NONE),
            setup_error: Mutex::new(None),
        }
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    fn set_volume(&self, volume: f32) -> f32 {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.85
        };
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
        clamped
    }

    fn is_audio_available(&self) -> bool {
        let raw_available = self.audio_available.load(Ordering::Acquire);
        let halted = self.playback_halted.load(Ordering::Acquire);
        let stream_code = self.stream_error_code.load(Ordering::Acquire);
        raw_available && !halted && stream_code == STREAM_ERR_NONE
    }

    fn has_fatal_stream_error(&self) -> bool {
        self.stream_error_code.load(Ordering::Acquire) != STREAM_ERR_NONE
    }

    // Real-time safe: performs only lock-free atomic stores with no allocation or blocking.
    fn record_stream_error(&self, err: &cpal::Error) {
        let code = cpal_error_to_code(err);
        if code == STREAM_ERR_NONE {
            return;
        }
        self.stream_error_code.store(code, Ordering::Release);
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    fn mark_available(&self) {
        if let Ok(mut guard) = self.setup_error.lock() {
            *guard = None;
        }
        self.stream_error_code
            .store(STREAM_ERR_NONE, Ordering::Release);
        self.playback_halted.store(false, Ordering::Release);
        self.audio_available.store(true, Ordering::Release);
    }

    fn mark_unavailable(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.setup_error.lock() {
            *guard = Some(message.into());
        }
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    fn mark_unavailable_if_no_error(&self, message: impl Into<String>) {
        if self.stream_error_code.load(Ordering::Acquire) == STREAM_ERR_NONE
            && let Ok(mut guard) = self.setup_error.lock()
            && guard.is_none()
        {
            *guard = Some(message.into());
        }
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    fn mark_stopped(&self) {
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    fn snapshot(&self) -> PlaybackState {
        self.snapshot_with_seq().0
    }

    fn snapshot_with_seq(&self) -> (PlaybackState, u64) {
        let mut spins = 0u32;
        let (raw_playing, mode, position_sec, loop_offset_sec, loop_duration_sec, applied_seq) =
            loop {
                let seq1 = self.seq.load(Ordering::Acquire);
                if seq1 & 1 != 0 {
                    spins = spins.wrapping_add(1);
                    if spins & 63 == 0 {
                        thread::yield_now();
                    } else {
                        std::hint::spin_loop();
                    }
                    continue;
                }

                let playing = self.playing.load(Ordering::Relaxed);
                let mode = PlaybackMode::from_u8(self.mode.load(Ordering::Relaxed));
                let position_sec = f64::from_bits(self.position_bits.load(Ordering::Relaxed));
                let loop_offset_sec = f64::from_bits(self.loop_offset_bits.load(Ordering::Relaxed));
                let loop_duration_sec =
                    f64::from_bits(self.loop_duration_bits.load(Ordering::Relaxed));
                let applied_seq = self.applied_cmd_seq.load(Ordering::Relaxed);

                fence(Ordering::Acquire);
                let seq2 = self.seq.load(Ordering::Relaxed);
                if seq1 == seq2 {
                    break (
                        playing,
                        mode,
                        position_sec,
                        loop_offset_sec,
                        loop_duration_sec,
                        applied_seq,
                    );
                }

                spins = spins.wrapping_add(1);
                if spins & 63 == 0 {
                    thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            };

        let raw_available = self.audio_available.load(Ordering::Acquire);
        let halted = self.playback_halted.load(Ordering::Acquire);
        let stream_code = self.stream_error_code.load(Ordering::Acquire);

        let audio_available = raw_available && !halted && stream_code == STREAM_ERR_NONE;
        let playing = raw_playing && !halted && stream_code == STREAM_ERR_NONE;
        let audio_error = if stream_code != STREAM_ERR_NONE {
            stream_error_message(stream_code).map(str::to_string)
        } else if !audio_available {
            self.setup_error.lock().ok().and_then(|guard| guard.clone())
        } else {
            None
        };

        (
            PlaybackState {
                playing,
                mode,
                position_sec,
                loop_offset_sec,
                loop_duration_sec,
                audio_available,
                audio_error,
            },
            applied_seq,
        )
    }

    fn store_all(
        &self,
        playing: bool,
        mode: PlaybackMode,
        position_sec: f64,
        loop_offset_sec: f64,
        loop_duration_sec: f64,
        applied_cmd_seq: u64,
    ) {
        let playing = playing && mode != PlaybackMode::Idle;
        let seq = self.seq.load(Ordering::Relaxed);
        debug_assert!(seq & 1 == 0);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);

        self.playing.store(playing, Ordering::Relaxed);
        self.mode.store(mode.to_u8(), Ordering::Relaxed);
        self.position_bits
            .store(position_sec.to_bits(), Ordering::Relaxed);
        self.loop_offset_bits
            .store(loop_offset_sec.to_bits(), Ordering::Relaxed);
        self.loop_duration_bits
            .store(loop_duration_sec.to_bits(), Ordering::Relaxed);
        self.applied_cmd_seq
            .store(applied_cmd_seq, Ordering::Relaxed);

        self.seq.store(seq.wrapping_add(2), Ordering::Release);
    }

    fn store_idle(&self, applied_cmd_seq: u64) {
        self.store_all(false, PlaybackMode::Idle, 0.0, 0.0, 0.0, applied_cmd_seq);
    }
}

enum CallbackCommand {
    PlayLoop {
        buffer: Arc<RenderedLoop>,
        start_from_sec: Option<f64>,
    },
    UpdateLoopBuffer {
        buffer: Arc<RenderedLoop>,
    },
    AuditionSeam {
        buffer: Arc<RenderedLoop>,
        lead_seconds: f64,
    },
    PlayTrim {
        audio: Arc<AudioData>,
        start_sec: f64,
        end_sec: f64,
        from_sec: Option<f64>,
    },
    Pause,
    Seek {
        position_sec: f64,
    },
    Reset,
}

struct SequencedCommand {
    seq: u64,
    command: CallbackCommand,
}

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

fn handle_ready_wait_result(
    atomics: &PlaybackAtomics,
    result: Result<(), mpsc::RecvTimeoutError>,
) {
    match result {
        Ok(()) => {}
        Err(mpsc::RecvTimeoutError::Timeout) => {
            atomics.mark_unavailable(
                "Timed out waiting for audio output device initialization",
            );
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            atomics.mark_unavailable_if_no_error(
                "Audio controller thread exited during initialization",
            );
        }
    }
}

pub struct PlaybackController {
    tx: mpsc::Sender<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    next_cmd_seq: AtomicU64,
    pending: Mutex<Option<PendingState>>,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
}

impl PlaybackController {
    pub fn new() -> Self {
        let atomics = Arc::new(PlaybackAtomics::new());
        let (tx, rx) = mpsc::channel::<ControllerCommand>();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let atomics_bg = Arc::clone(&atomics);

        let handle = match thread::Builder::new()
            .name("seamforge-audio".to_string())
            .spawn(move || {
                audio_controller_loop(rx, atomics_bg, ready_tx);
            }) {
            Ok(handle) => {
                handle_ready_wait_result(
                    &atomics,
                    ready_rx.recv_timeout(std::time::Duration::from_secs(4)),
                );
                Some(handle)
            }
            Err(err) => {
                atomics.mark_unavailable(format!("Failed to start audio thread: {err}"));
                None
            }
        };

        Self {
            tx,
            atomics,
            next_cmd_seq: AtomicU64::new(1),
            pending: Mutex::new(None),
            thread_handle: Mutex::new(handle),
        }
    }

    #[cfg(test)]
    fn from_parts(tx: mpsc::Sender<ControllerCommand>, atomics: Arc<PlaybackAtomics>) -> Self {
        Self {
            tx,
            atomics,
            next_cmd_seq: AtomicU64::new(1),
            pending: Mutex::new(None),
            thread_handle: Mutex::new(None),
        }
    }

    fn set_pending(&self, state: PendingState) {
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(state);
        }
    }

    fn clear_pending(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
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
        if let Ok(mut pending) = self.pending.lock()
            && let Some(expected) = *pending
        {
            if applied_seq >= expected.seq {
                *pending = None;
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
            if let Some(seq) = self.send(CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            }) {
                self.set_pending(PendingState::idle(seq));
            }
            return self.get_state();
        }
        let offset = match start_from_sec {
            Some(pos_sec) => source_sec_to_loop_offset(&buffer, pos_sec),
            None => {
                let st = self.get_state();
                if st.mode == PlaybackMode::Loop && st.loop_offset_sec < buffer.duration {
                    st.loop_offset_sec.max(0.0)
                } else {
                    0.0
                }
            }
        };
        let pos_sec = loop_offset_to_source_sec(&buffer, offset);
        let duration = buffer.duration;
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
        let next_pending = if current.mode == PlaybackMode::Loop {
            if loop_frames == 0 || buffer.sample_rate == 0 {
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
            if let Some(seq) = self.send(CallbackCommand::AuditionSeam {
                buffer,
                lead_seconds,
            }) {
                self.set_pending(PendingState::idle(seq));
            }
            return self.get_state();
        }
        let offset = compute_audition_offset(&buffer, lead_seconds);
        let pos = loop_offset_to_source_sec(&buffer, offset);
        let duration = buffer.duration;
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
            self.set_pending(PendingState {
                seq,
                playing: current.playing,
                mode: current.mode,
                position_sec: clamped,
                loop_offset_sec: current.loop_offset_sec,
                loop_duration_sec: current.loop_duration_sec,
            });
        }
        self.get_state()
    }

    pub fn set_volume(&self, volume: f32) -> f32 {
        self.atomics.set_volume(volume)
    }

    pub fn reset(&self) {
        if let Some(seq) = self.send(CallbackCommand::Reset) {
            if self.atomics.is_audio_available() {
                self.set_pending(PendingState::idle(seq));
            } else {
                self.clear_pending();
            }
        }
    }

    pub fn shutdown(&self) {
        self.clear_pending();
        self.atomics.mark_stopped();
        let _ = self.tx.send(ControllerCommand::Shutdown);
        if let Ok(mut guard) = self.thread_handle.lock()
            && let Some(handle) = guard.take()
        {
            // Give the audio controller thread a brief window to pause and drop the audio
            // output stream cleanly without hanging app exit if the audio driver stalls.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(350);
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(std::time::Duration::from_millis(10));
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

pub fn loop_offset_to_source_sec(buffer: &RenderedLoop, loop_offset_sec: f64) -> f64 {
    if buffer.duration <= 0.0 {
        return buffer.source_start_sec;
    }
    let fade_sec = buffer.fade_samples as f64 / buffer.sample_rate.max(1) as f64;
    let offset = loop_offset_sec.rem_euclid(buffer.duration);
    (buffer.source_start_sec + fade_sec + offset).clamp(buffer.source_start_sec, buffer.source_end_sec)
}

pub fn source_sec_to_loop_offset(buffer: &RenderedLoop, position_sec: f64) -> f64 {
    if buffer.duration <= 0.0 {
        return 0.0;
    }
    let fade_sec = buffer.fade_samples as f64 / buffer.sample_rate.max(1) as f64;
    let body_dur = (buffer.duration - fade_sec).max(0.0);
    let p = position_sec.clamp(buffer.source_start_sec, buffer.source_end_sec);
    let body_start_sec = buffer.source_start_sec + fade_sec;
    if p >= body_start_sec {
        (p - body_start_sec).clamp(0.0, buffer.duration)
    } else {
        (body_dur + (p - buffer.source_start_sec)).clamp(0.0, buffer.duration)
    }
}

fn perceptual_gain(volume: f32) -> f32 {
    // Perceptual taper for finer control at low slider positions.
    volume.clamp(0.0, 1.0).powf(1.6)
}

fn compute_audition_offset(buffer: &RenderedLoop, lead_seconds: f64) -> f64 {
    if buffer.duration <= 0.0 {
        return 0.0;
    }
    let lead = lead_seconds.max(0.1).min(buffer.duration * 0.45);
    (buffer.duration - lead).max(0.0)
}

fn forward_callback_command(
    cb_tx: &mpsc::Sender<SequencedCommand>,
    cb_cmd: SequencedCommand,
    atomics: &PlaybackAtomics,
) -> bool {
    if cb_tx.send(cb_cmd).is_err() {
        atomics.mark_unavailable_if_no_error("Audio output stream stopped accepting commands");
        return false;
    }
    true
}

fn audio_controller_loop(
    rx: mpsc::Receiver<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    ready_tx: mpsc::Sender<()>,
) {
    let mut stream_and_tx = match create_output_stream(Arc::clone(&atomics)) {
        Ok(pair) => {
            atomics.mark_available();
            Some(pair)
        }
        Err(err) => {
            atomics.mark_unavailable(err.to_string());
            None
        }
    };

    let _ = ready_tx.send(());

    while let Ok(cmd) = rx.recv() {
        match cmd {
            ControllerCommand::Forward(cb_cmd) => {
                let failed = match stream_and_tx {
                    Some((_, ref cb_tx)) => !forward_callback_command(cb_tx, cb_cmd, &atomics),
                    None => false,
                };
                if failed && let Some((stream, cb_tx)) = stream_and_tx.take() {
                    drop(cb_tx);
                    let _ = stream.pause();
                    drop(stream);
                }
            }
            ControllerCommand::Shutdown => break,
        }
    }

    if let Some((stream, cb_tx)) = stream_and_tx {
        drop(cb_tx);
        let _ = stream.pause();
        drop(stream);
    }
}

fn create_output_stream(
    atomics: Arc<PlaybackAtomics>,
) -> Result<(Stream, mpsc::Sender<SequencedCommand>), AppError> {
    let default_host = cpal::default_host();
    let default_id = default_host.id();
    let mut hosts = vec![default_host];

    for host_id in cpal::available_hosts() {
        if host_id != default_id
            && let Ok(host) = cpal::host_from_id(host_id)
        {
            hosts.push(host);
        }
    }

    let mut last_err: Option<AppError> = None;

    for host in &hosts {
        if let Some(device) = host.default_output_device() {
            match open_device_stream(&device, Arc::clone(&atomics)) {
                Ok(pair) => return Ok(pair),
                Err(err) => last_err = Some(err),
            }
        }

        if let Ok(devices) = host.output_devices() {
            for device in devices {
                match open_device_stream(&device, Arc::clone(&atomics)) {
                    Ok(pair) => return Ok(pair),
                    Err(err) => last_err = Some(err),
                }
            }
        }
    }

    Err(last_err
        .unwrap_or_else(|| AppError::AudioDevice("No audio output device found".to_string())))
}

fn open_device_stream(
    device: &cpal::Device,
    atomics: Arc<PlaybackAtomics>,
) -> Result<(Stream, mpsc::Sender<SequencedCommand>), AppError> {
    let mut last_err: Option<AppError> = None;

    if let Ok(supported) = device.default_output_config() {
        match open_stream_with_config(device, supported, Arc::clone(&atomics)) {
            Ok(pair) => return Ok(pair),
            Err(err) => last_err = Some(err),
        }
    }

    if let Some(fallback) = select_fallback_output_config(device) {
        match open_stream_with_config(device, fallback, atomics) {
            Ok(pair) => return Ok(pair),
            Err(err) => last_err = Some(err),
        }
    }

    Err(last_err.unwrap_or_else(|| {
        AppError::AudioDevice("Failed to select a supported audio output configuration".to_string())
    }))
}

fn select_fallback_output_config(device: &cpal::Device) -> Option<SupportedStreamConfig> {
    let ranges = device.supported_output_configs().ok()?;
    let mut best: Option<(i32, SupportedStreamConfig)> = None;

    for range in ranges {
        let fmt = range.sample_format();
        let fmt_score = match fmt {
            SampleFormat::F32 => 50,
            SampleFormat::I16 => 40,
            SampleFormat::I32 => 35,
            SampleFormat::I24 => 30,
            SampleFormat::F64 => 25,
            SampleFormat::U16 | SampleFormat::U24 | SampleFormat::U32 => 20,
            SampleFormat::I8 | SampleFormat::U8 | SampleFormat::I64 | SampleFormat::U64 => 10,
            _ => continue,
        };

        let ch = range.channels();
        if ch == 0 {
            continue;
        }
        let ch_score = match ch {
            2 => 30,
            1 => 20,
            _ => 10 - (ch as i32).min(10),
        };

        let target_rate = [48_000u32, 44_100u32]
            .into_iter()
            .find(|&r| r >= range.min_sample_rate() && r <= range.max_sample_rate());
        let (rate_score, chosen) = match target_rate {
            Some(48_000) => (20, range.with_sample_rate(48_000)),
            Some(rate) => (18, range.with_sample_rate(rate)),
            None => (5, range.with_max_sample_rate()),
        };

        let total_score = fmt_score + ch_score + rate_score;
        if best.as_ref().is_none_or(|(score, _)| total_score > *score) {
            best = Some((total_score, chosen));
        }
    }

    best.map(|(_, cfg)| cfg)
}

fn open_stream_with_config(
    device: &cpal::Device,
    supported: SupportedStreamConfig,
    atomics: Arc<PlaybackAtomics>,
) -> Result<(Stream, mpsc::Sender<SequencedCommand>), AppError> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let (cb_tx, cb_rx) = mpsc::channel::<SequencedCommand>();

    let stream = match sample_format {
        SampleFormat::F32 => build_typed_stream::<f32>(device, config, cb_rx, atomics)?,
        SampleFormat::F64 => build_typed_stream::<f64>(device, config, cb_rx, atomics)?,
        SampleFormat::I8 => build_typed_stream::<i8>(device, config, cb_rx, atomics)?,
        SampleFormat::U8 => build_typed_stream::<u8>(device, config, cb_rx, atomics)?,
        SampleFormat::I16 => build_typed_stream::<i16>(device, config, cb_rx, atomics)?,
        SampleFormat::U16 => build_typed_stream::<u16>(device, config, cb_rx, atomics)?,
        SampleFormat::I24 => build_typed_stream::<I24>(device, config, cb_rx, atomics)?,
        SampleFormat::U24 => build_typed_stream::<U24>(device, config, cb_rx, atomics)?,
        SampleFormat::I32 => build_typed_stream::<i32>(device, config, cb_rx, atomics)?,
        SampleFormat::U32 => build_typed_stream::<u32>(device, config, cb_rx, atomics)?,
        SampleFormat::I64 => build_typed_stream::<i64>(device, config, cb_rx, atomics)?,
        SampleFormat::U64 => build_typed_stream::<u64>(device, config, cb_rx, atomics)?,
        other => {
            return Err(AppError::AudioDevice(format!(
                "Unsupported output sample format: {other:?}"
            )));
        }
    };

    stream
        .play()
        .map_err(|err| AppError::AudioDevice(err.to_string()))?;
    Ok((stream, cb_tx))
}

fn build_typed_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    cb_rx: mpsc::Receiver<SequencedCommand>,
    atomics: Arc<PlaybackAtomics>,
) -> Result<Stream, AppError>
where
    T: SizedSample + FromSample<f32>,
{
    let device_sr = (config.sample_rate as f64).max(1.0);
    let out_channels = (config.channels as usize).max(1);
    let err_atomics = Arc::clone(&atomics);
    let mut engine = AudioEngineState::new(device_sr, out_channels, atomics);

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _info: &OutputCallbackInfo| {
                while let Ok(sequenced) = cb_rx.try_recv() {
                    engine.handle_sequenced_command(sequenced);
                }
                engine.render(data);
            },
            move |err: cpal::Error| {
                err_atomics.record_stream_error(&err);
            },
            None,
        )
        .map_err(|err| AppError::AudioDevice(err.to_string()))
}

struct AudioEngineState {
    device_sr: f64,
    out_channels: usize,
    fade_len: usize,
    atomics: Arc<PlaybackAtomics>,
    last_cmd_seq: u64,

    mode: PlaybackMode,
    playing: bool,
    pausing: bool,

    loop_buf: Option<Arc<RenderedLoop>>,
    trim_audio: Option<Arc<AudioData>>,
    trim_start_idx: usize,
    trim_end_idx: usize,
    trim_start_sec: f64,
    trim_end_sec: f64,

    src_pos: f64,

    gain_ramp: f32,
    gain_step: f32,
    smoothed_volume: f32,
    xfade_remaining: usize,
    prev_out: Vec<f32>,
    xfade_hold: Vec<f32>,
}

impl AudioEngineState {
    fn new(device_sr: f64, out_channels: usize, atomics: Arc<PlaybackAtomics>) -> Self {
        let fade_len = ((0.004 * device_sr).round() as usize).max(1);
        let init_vol = perceptual_gain(atomics.volume());
        Self {
            device_sr,
            out_channels,
            fade_len,
            atomics,
            last_cmd_seq: 0,
            mode: PlaybackMode::Idle,
            playing: false,
            pausing: false,
            loop_buf: None,
            trim_audio: None,
            trim_start_idx: 0,
            trim_end_idx: 0,
            trim_start_sec: 0.0,
            trim_end_sec: 0.0,
            src_pos: 0.0,
            gain_ramp: 0.0,
            gain_step: 1.0 / fade_len as f32,
            smoothed_volume: init_vol,
            xfade_remaining: 0,
            prev_out: vec![0.0; out_channels],
            xfade_hold: vec![0.0; out_channels],
        }
    }

    fn reset_to_idle(&mut self) {
        self.playing = false;
        self.pausing = false;
        self.mode = PlaybackMode::Idle;
        self.src_pos = 0.0;
        self.gain_ramp = 0.0;
        self.xfade_remaining = 0;
        self.prev_out.fill(0.0);
        self.publish_atomics();
    }

    fn handle_sequenced_command(&mut self, sequenced: SequencedCommand) {
        self.last_cmd_seq = sequenced.seq;
        self.handle_command(sequenced.command);
    }

    fn trigger_continuity_fade(&mut self) {
        self.xfade_hold.copy_from_slice(&self.prev_out);
        self.xfade_remaining = self.fade_len;
    }

    fn begin_playback(&mut self, mode: PlaybackMode) {
        let was_playing = self.playing && !self.pausing;
        self.mode = mode;
        self.playing = true;
        self.pausing = false;
        if was_playing {
            self.trigger_continuity_fade();
            self.gain_ramp = 1.0;
        } else {
            self.gain_ramp = 0.0;
        }
    }

    fn handle_command(&mut self, cmd: CallbackCommand) {
        match cmd {
            CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.reset_to_idle();
                    return;
                }

                let target_offset_sec = match start_from_sec {
                    Some(pos) => source_sec_to_loop_offset(&buffer, pos),
                    None if self.mode == PlaybackMode::Loop => {
                        let cur_sec = self.src_pos / buffer.sample_rate as f64;
                        if cur_sec.is_finite() && cur_sec < buffer.duration {
                            cur_sec.max(0.0)
                        } else {
                            0.0
                        }
                    }
                    None => 0.0,
                };

                self.src_pos = (target_offset_sec * buffer.sample_rate as f64)
                    .rem_euclid(loop_frames as f64);
                self.loop_buf = Some(buffer);
                self.begin_playback(PlaybackMode::Loop);
                self.publish_atomics();
            }
            CallbackCommand::UpdateLoopBuffer { buffer } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.loop_buf = None;
                    if self.mode == PlaybackMode::Loop {
                        self.reset_to_idle();
                    } else {
                        self.publish_atomics();
                    }
                    return;
                }
                let old_sr = self
                    .loop_buf
                    .as_ref()
                    .map_or(buffer.sample_rate, |b| b.sample_rate);
                let cur_offset_sec = self.src_pos / old_sr.max(1) as f64;

                if self.mode == PlaybackMode::Loop {
                    self.src_pos = (cur_offset_sec * buffer.sample_rate as f64)
                        .rem_euclid(loop_frames as f64);
                    if self.playing && !self.pausing {
                        self.trigger_continuity_fade();
                    }
                }
                self.loop_buf = Some(buffer);
                self.publish_atomics();
            }
            CallbackCommand::AuditionSeam {
                buffer,
                lead_seconds,
            } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.reset_to_idle();
                    return;
                }
                let offset = compute_audition_offset(&buffer, lead_seconds);
                self.src_pos =
                    (offset * buffer.sample_rate as f64).rem_euclid(loop_frames as f64);
                self.loop_buf = Some(buffer);
                self.begin_playback(PlaybackMode::Loop);
                self.publish_atomics();
            }
            CallbackCommand::PlayTrim {
                audio,
                start_sec,
                end_sec,
                from_sec,
            } => {
                let total = audio.frame_count();
                if total == 0 || audio.sample_rate == 0 {
                    self.reset_to_idle();
                    return;
                }
                let sr = audio.sample_rate as f64;
                let s_idx = ((start_sec.clamp(0.0, audio.duration) * sr).round() as usize)
                    .min(total.saturating_sub(1));
                let e_idx =
                    ((end_sec.clamp(0.0, audio.duration) * sr).round() as usize).clamp(s_idx + 1, total);
                let start_pos = match from_sec {
                    Some(f) if f >= start_sec && f < end_sec => {
                        (f * sr).clamp(s_idx as f64, (e_idx - 1) as f64)
                    }
                    _ => s_idx as f64,
                };

                self.trim_audio = Some(audio);
                self.trim_start_idx = s_idx;
                self.trim_end_idx = e_idx;
                self.trim_start_sec = s_idx as f64 / sr;
                self.trim_end_sec = e_idx as f64 / sr;
                self.src_pos = start_pos;
                self.begin_playback(PlaybackMode::Trim);
                self.publish_atomics();
            }
            CallbackCommand::Pause => {
                if self.playing && !self.pausing {
                    self.pausing = true;
                }
                self.publish_atomics();
            }
            CallbackCommand::Seek { position_sec } => {
                match self.mode {
                    PlaybackMode::Loop => {
                        if let Some(ref buf) = self.loop_buf {
                            let frames = buf.channels.first().map_or(0, Vec::len);
                            if frames > 0 {
                                let offset = source_sec_to_loop_offset(buf, position_sec);
                                self.src_pos =
                                    (offset * buf.sample_rate as f64).rem_euclid(frames as f64);
                                if self.playing && !self.pausing {
                                    self.trigger_continuity_fade();
                                }
                            }
                        }
                    }
                    PlaybackMode::Trim => {
                        if let Some(ref audio) = self.trim_audio {
                            let sr = audio.sample_rate as f64;
                            let target = (position_sec * sr)
                                .clamp(self.trim_start_idx as f64, self.trim_end_idx.saturating_sub(1) as f64);
                            self.src_pos = target;
                            if self.playing && !self.pausing {
                                self.trigger_continuity_fade();
                            }
                        }
                    }
                    PlaybackMode::Idle => {}
                }
                self.publish_atomics();
            }
            CallbackCommand::Reset => {
                self.loop_buf = None;
                self.trim_audio = None;
                self.trim_start_idx = 0;
                self.trim_end_idx = 0;
                self.trim_start_sec = 0.0;
                self.trim_end_sec = 0.0;
                self.reset_to_idle();
            }
        }
    }

    fn render<T>(&mut self, output: &mut [T])
    where
        T: SizedSample + FromSample<f32>,
    {
        if self.atomics.has_fatal_stream_error() {
            if self.playing || self.mode != PlaybackMode::Idle {
                self.reset_to_idle();
            }
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }
        if !self.playing {
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }

        let out_ch = self.out_channels;
        for frame in output.chunks_exact_mut(out_ch) {
            if !self.playing {
                fill_silence(frame);
                self.prev_out.fill(0.0);
                continue;
            }

            if self.pausing {
                self.gain_ramp = (self.gain_ramp - self.gain_step).max(0.0);
                if self.gain_ramp <= 0.0 {
                    self.playing = false;
                    self.pausing = false;
                    fill_silence(frame);
                    self.prev_out.fill(0.0);
                    continue;
                }
            } else if self.gain_ramp < 1.0 {
                self.gain_ramp = (self.gain_ramp + self.gain_step).min(1.0);
            }

            let target_vol = perceptual_gain(self.atomics.volume());
            let delta = target_vol - self.smoothed_volume;
            if delta.abs() <= self.gain_step {
                self.smoothed_volume = target_vol;
            } else {
                self.smoothed_volume += delta.signum() * self.gain_step;
            }
            let gain = self.gain_ramp * self.smoothed_volume;
            let xfade_alpha = if self.xfade_remaining > 0 {
                let a = self.xfade_remaining as f32 / self.fade_len as f32;
                self.xfade_remaining -= 1;
                a
            } else {
                0.0
            };

            match self.mode {
                PlaybackMode::Loop => {
                    let Some(ref buf) = self.loop_buf else {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    };
                    let frames = buf.channels.first().map_or(0, Vec::len);
                    if frames == 0 || buf.channels.is_empty() {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    }

                    let idx0 = (self.src_pos.floor() as usize) % frames;
                    let idx1 = (idx0 + 1) % frames;
                    let frac = (self.src_pos - self.src_pos.floor()) as f32;

                    write_mixed_frame(
                        &buf.channels,
                        FrameMix {
                            idx0,
                            idx1,
                            frac,
                            gain,
                            xfade_alpha,
                        },
                        &self.xfade_hold,
                        &mut self.prev_out,
                        frame,
                    );

                    self.src_pos += buf.sample_rate as f64 / self.device_sr;
                    while self.src_pos >= frames as f64 {
                        self.src_pos -= frames as f64;
                    }
                }
                PlaybackMode::Trim => {
                    let Some(ref audio) = self.trim_audio else {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    };
                    if audio.channels.is_empty() || self.trim_end_idx <= self.trim_start_idx {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    }

                    let idx0 = (self.src_pos.floor() as usize)
                        .clamp(self.trim_start_idx, self.trim_end_idx - 1);
                    let idx1 = (idx0 + 1).min(self.trim_end_idx - 1);
                    let frac = (self.src_pos - self.src_pos.floor()) as f32;

                    write_mixed_frame(
                        &audio.channels,
                        FrameMix {
                            idx0,
                            idx1,
                            frac,
                            gain,
                            xfade_alpha,
                        },
                        &self.xfade_hold,
                        &mut self.prev_out,
                        frame,
                    );

                    self.src_pos += audio.sample_rate as f64 / self.device_sr;
                    if self.src_pos >= self.trim_end_idx as f64 {
                        self.src_pos = self.trim_end_idx as f64;
                        self.pausing = true;
                    }
                }
                PlaybackMode::Idle => {
                    self.playing = false;
                    fill_silence(frame);
                }
            }
        }

        self.publish_atomics();
    }

    fn publish_atomics(&self) {
        let is_playing = self.playing && !self.pausing;
        match self.mode {
            PlaybackMode::Loop => {
                if let Some(ref buf) = self.loop_buf {
                    let offset = (self.src_pos / buf.sample_rate.max(1) as f64)
                        .clamp(0.0, buf.duration);
                    let pos = loop_offset_to_source_sec(buf, offset);
                    self.atomics.store_all(
                        is_playing,
                        PlaybackMode::Loop,
                        pos,
                        offset,
                        buf.duration,
                        self.last_cmd_seq,
                    );
                } else {
                    self.atomics.store_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Trim => {
                if let Some(ref audio) = self.trim_audio {
                    let sr = audio.sample_rate.max(1) as f64;
                    let pos = (self.src_pos / sr).clamp(self.trim_start_sec, self.trim_end_sec);
                    let offset = (pos - self.trim_start_sec).max(0.0);
                    let dur = (self.trim_end_sec - self.trim_start_sec).max(0.0);
                    self.atomics.store_all(
                        is_playing,
                        PlaybackMode::Trim,
                        pos,
                        offset,
                        dur,
                        self.last_cmd_seq,
                    );
                } else {
                    self.atomics.store_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Idle => {
                self.atomics.store_idle(self.last_cmd_seq);
            }
        }
    }
}

#[inline]
fn fill_silence<T: SizedSample + FromSample<f32>>(buf: &mut [T]) {
    for sample in buf.iter_mut() {
        *sample = T::from_sample(0.0f32);
    }
}

#[derive(Clone, Copy)]
struct FrameMix {
    idx0: usize,
    idx1: usize,
    frac: f32,
    gain: f32,
    xfade_alpha: f32,
}

#[inline]
fn write_mixed_frame<T: SizedSample + FromSample<f32>>(
    channels: &[Vec<f32>],
    mix: FrameMix,
    xfade_hold: &[f32],
    prev_out: &mut [f32],
    frame: &mut [T],
) {
    let out_ch = frame.len();
    for (c, out_slot) in frame.iter_mut().enumerate() {
        let raw = sample_for_output_channel(channels, mix.idx0, mix.idx1, mix.frac, c, out_ch);
        let mut sample = raw * mix.gain;
        if mix.xfade_alpha > 0.0 {
            sample = xfade_hold[c] * mix.xfade_alpha + sample * (1.0 - mix.xfade_alpha);
        }
        let clamped = sample.clamp(-1.0, 1.0);
        prev_out[c] = clamped;
        *out_slot = T::from_sample(clamped);
    }
}

#[inline]
fn sample_for_output_channel(
    channels: &[Vec<f32>],
    idx0: usize,
    idx1: usize,
    frac: f32,
    out_ch_idx: usize,
    out_channels: usize,
) -> f32 {
    let src_ch = channels.len();
    if src_ch == 0 {
        return 0.0;
    }
    let w0 = 1.0 - frac;
    if out_channels == 1 && src_ch > 1 {
        let mut sum = 0.0f32;
        for ch in channels {
            sum += ch[idx0] * w0 + ch[idx1] * frac;
        }
        return sum / src_ch as f32;
    }
    if src_ch == 1 {
        return if out_ch_idx < 2 {
            channels[0][idx0] * w0 + channels[0][idx1] * frac
        } else {
            0.0
        };
    }
    if out_ch_idx < src_ch {
        let ch = &channels[out_ch_idx];
        ch[idx0] * w0 + ch[idx1] * frac
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let pos0 = loop_offset_to_source_sec(&loop_buf, 0.0);
        assert!((pos0 - 2.04).abs() < 1e-6);
        assert!(source_sec_to_loop_offset(&loop_buf, pos0).abs() < 1e-6);

        let pos_mid = loop_offset_to_source_sec(&loop_buf, 4.0);
        assert!((pos_mid - 6.04).abs() < 1e-6);
        assert!((source_sec_to_loop_offset(&loop_buf, pos_mid) - 4.0).abs() < 1e-6);

        let offset_head = source_sec_to_loop_offset(&loop_buf, 2.02);
        assert!((offset_head - 7.98).abs() < 1e-6);
    }

    #[test]
    fn volume_clamps_and_scales_perceptually() {
        let atomics = PlaybackAtomics::new();
        assert!((atomics.set_volume(1.5) - 1.0).abs() < 1e-6);
        assert!((atomics.set_volume(-0.2) - 0.0).abs() < 1e-6);
        assert!((atomics.set_volume(f32::NAN) - 0.85).abs() < 1e-6);
        assert!((perceptual_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((perceptual_gain(1.0) - 1.0).abs() < 1e-6);
        assert!(perceptual_gain(0.5) < 0.5 && perceptual_gain(0.5) > 0.2);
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
        atomics.set_volume(1.0);
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics));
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
        assert!((last_r + 0.5).abs() < 1e-3, "expected ~-0.5 R, got {last_r}");
        assert!(atomics.snapshot().playing);
    }

    fn make_test_loop(frames: usize) -> Arc<RenderedLoop> {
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

    fn make_test_audio(frames: usize) -> Arc<AudioData> {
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
    fn empty_buffer_play_loop_audition_seam_and_play_trim_reset_to_idle() {
        let atomics = Arc::new(PlaybackAtomics::new());
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics));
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
        atomics.store_all(true, PlaybackMode::Loop, 1.5, 0.5, 4.0, 1);

        let (cb_tx, cb_rx) = mpsc::channel::<SequencedCommand>();
        drop(cb_rx);

        let forwarded = forward_callback_command(
            &cb_tx,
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
    fn playback_atomics_seqlock_prevents_torn_reads_under_contention() {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        let done = Arc::new(AtomicBool::new(false));

        let writer_atomics = Arc::clone(&atomics);
        let writer_done = Arc::clone(&done);
        let writer = thread::spawn(move || {
            for i in 0u64..120_000 {
                match i % 3 {
                    0 => writer_atomics.store_idle(i),
                    1 => {
                        let k = (i % 1000) as f64;
                        writer_atomics.store_all(
                            true,
                            PlaybackMode::Loop,
                            k + 1.0,
                            k * 0.5,
                            k + 10.0,
                            i,
                        );
                    }
                    _ => {
                        let k = (i % 1000) as f64;
                        writer_atomics.store_all(
                            true,
                            PlaybackMode::Trim,
                            k + 2.0,
                            k * 0.25,
                            k + 20.0,
                            i,
                        );
                    }
                }
            }
            writer_done.store(true, Ordering::Release);
        });

        let mut observed = 0usize;
        while !done.load(Ordering::Acquire) || observed < 1000 {
            let snap = atomics.snapshot();
            observed += 1;
            if snap.playing {
                assert_ne!(snap.mode, PlaybackMode::Idle);
            }
            match snap.mode {
                PlaybackMode::Idle => {
                    assert!(!snap.playing);
                    assert_eq!(snap.position_sec, 0.0);
                    assert_eq!(snap.loop_offset_sec, 0.0);
                    assert_eq!(snap.loop_duration_sec, 0.0);
                }
                PlaybackMode::Loop => {
                    assert!(snap.playing);
                    let k = snap.position_sec - 1.0;
                    assert!(
                        (snap.loop_duration_sec - (k + 10.0)).abs() < 1e-9,
                        "torn loop duration: {snap:?}"
                    );
                    assert!(
                        (snap.loop_offset_sec - (k * 0.5)).abs() < 1e-9,
                        "torn loop offset: {snap:?}"
                    );
                }
                PlaybackMode::Trim => {
                    assert!(snap.playing);
                    let k = snap.position_sec - 2.0;
                    assert!(
                        (snap.loop_duration_sec - (k + 20.0)).abs() < 1e-9,
                        "torn trim duration: {snap:?}"
                    );
                    assert!(
                        (snap.loop_offset_sec - (k * 0.25)).abs() < 1e-9,
                        "torn trim offset: {snap:?}"
                    );
                }
            }
        }

        writer.join().expect("writer thread panicked");
        assert!(observed >= 1000);
    }

    #[test]
    fn cpal_error_code_mapping_and_stream_error_surfacing() {
        let fatal_kinds = [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::HostUnavailable,
            ErrorKind::DeviceBusy,
            ErrorKind::PermissionDenied,
            ErrorKind::ResourceExhausted,
            ErrorKind::UnsupportedConfig,
            ErrorKind::UnsupportedOperation,
            ErrorKind::InvalidInput,
            ErrorKind::BackendError,
            ErrorKind::Other,
        ];
        for kind in fatal_kinds {
            let code = cpal_error_to_code(&cpal::Error::new(kind));
            assert_ne!(code, STREAM_ERR_NONE, "expected fatal code for {kind:?}");
            let msg = stream_error_message(code);
            assert!(
                msg.is_some_and(|text| !text.is_empty()),
                "expected message for {kind:?}"
            );
        }

        for non_fatal in [
            ErrorKind::DeviceChanged,
            ErrorKind::RealtimeDenied,
            ErrorKind::Xrun,
        ] {
            let code = cpal_error_to_code(&cpal::Error::new(non_fatal));
            assert_eq!(code, STREAM_ERR_NONE, "expected non-fatal code for {non_fatal:?}");
        }

        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        atomics.store_all(true, PlaybackMode::Loop, 1.0, 0.5, 4.0, 1);

        atomics.record_stream_error(&cpal::Error::new(ErrorKind::RealtimeDenied));
        let still_ok = atomics.snapshot();
        assert!(still_ok.playing);
        assert!(still_ok.audio_available);
        assert!(still_ok.audio_error.is_none());

        atomics.record_stream_error(&cpal::Error::new(ErrorKind::DeviceNotAvailable));
        let failed = atomics.snapshot();
        assert!(!failed.playing);
        assert!(!failed.audio_available);
        assert_eq!(
            failed.audio_error.as_deref(),
            Some("Audio output device is no longer available")
        );
    }

    #[test]
    fn device_open_and_init_errors_surface_and_serialize_in_camel_case() {
        let atomics = PlaybackAtomics::new();
        atomics.mark_unavailable(AppError::AudioDevice("No audio output device found".to_string()).to_string());
        let snap = atomics.snapshot();
        assert!(!snap.audio_available);
        assert!(!snap.playing);
        assert_eq!(
            snap.audio_error.as_deref(),
            Some("Audio device error: No audio output device found")
        );

        let json = serde_json::to_value(&snap).expect("PlaybackState should serialize");
        assert_eq!(json["playing"], false);
        assert_eq!(json["mode"], "idle");
        assert_eq!(json["positionSec"], 0.0);
        assert_eq!(json["loopOffsetSec"], 0.0);
        assert_eq!(json["loopDurationSec"], 0.0);
        assert_eq!(json["audioAvailable"], false);
        assert_eq!(
            json["audioError"],
            "Audio device error: No audio output device found"
        );

        let timeout_atomics = PlaybackAtomics::new();
        handle_ready_wait_result(&timeout_atomics, Err(mpsc::RecvTimeoutError::Timeout));
        let timeout_snap = timeout_atomics.snapshot();
        assert!(!timeout_snap.audio_available);
        assert!(
            timeout_snap
                .audio_error
                .as_deref()
                .is_some_and(|m| m.contains("Timed out"))
        );

        let disconnected_atomics = PlaybackAtomics::new();
        handle_ready_wait_result(
            &disconnected_atomics,
            Err(mpsc::RecvTimeoutError::Disconnected),
        );
        let disconnected_snap = disconnected_atomics.snapshot();
        assert!(!disconnected_snap.audio_available);
        assert!(
            disconnected_snap
                .audio_error
                .as_deref()
                .is_some_and(|m| m.contains("exited"))
        );

        timeout_atomics.mark_available();
        let recovered = timeout_atomics.snapshot();
        assert!(recovered.audio_available);
        assert!(recovered.audio_error.is_none());
    }
}

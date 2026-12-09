use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::thread;

use cpal::ErrorKind;
use serde::Serialize;

pub(crate) const DEFAULT_VOLUME: f32 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackMode {
    Idle,
    Loop,
    Trim,
}

impl PlaybackMode {
    pub(super) fn to_u8(self) -> u8 {
        match self {
            PlaybackMode::Idle => 0,
            PlaybackMode::Loop => 1,
            PlaybackMode::Trim => 2,
        }
    }

    pub(super) fn from_u8(v: u8) -> Self {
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

pub(super) struct PlaybackAtomics {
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
    initializing: AtomicBool,
    audio_available: AtomicBool,
    playback_halted: AtomicBool,
    stream_error_code: AtomicU8,
    // Control-plane error message; never accessed from CPAL data or error callbacks.
    setup_error: Mutex<Option<String>>,
}

impl PlaybackAtomics {
    pub(super) fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            mode: AtomicU8::new(PlaybackMode::Idle.to_u8()),
            position_bits: AtomicU64::new(0.0f64.to_bits()),
            loop_offset_bits: AtomicU64::new(0.0f64.to_bits()),
            loop_duration_bits: AtomicU64::new(0.0f64.to_bits()),
            applied_cmd_seq: AtomicU64::new(0),
            volume_bits: AtomicU32::new(DEFAULT_VOLUME.to_bits()),
            initializing: AtomicBool::new(false),
            audio_available: AtomicBool::new(false),
            playback_halted: AtomicBool::new(false),
            stream_error_code: AtomicU8::new(STREAM_ERR_NONE),
            setup_error: Mutex::new(None),
        }
    }

    pub(super) fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    pub(super) fn set_volume(&self, volume: f32) -> f32 {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            DEFAULT_VOLUME
        };
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
        clamped
    }

    pub(super) fn applied_cmd_seq(&self) -> u64 {
        self.applied_cmd_seq.load(Ordering::Acquire)
    }

    pub(super) fn is_audio_available(&self) -> bool {
        let raw_available = self.audio_available.load(Ordering::Acquire);
        let initializing = self.initializing.load(Ordering::Acquire);
        let halted = self.playback_halted.load(Ordering::Acquire);
        let stream_code = self.stream_error_code.load(Ordering::Acquire);
        (raw_available || initializing) && !halted && stream_code == STREAM_ERR_NONE
    }

    pub(super) fn has_fatal_stream_error(&self) -> bool {
        self.stream_error_code.load(Ordering::Acquire) != STREAM_ERR_NONE
    }

    // Real-time safe: performs only lock-free atomic stores with no allocation or blocking.
    pub(super) fn record_stream_error(&self, err: &cpal::Error) {
        let code = cpal_error_to_code(err);
        if code == STREAM_ERR_NONE {
            return;
        }
        self.stream_error_code.store(code, Ordering::Release);
        self.initializing.store(false, Ordering::Release);
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    pub(super) fn mark_initializing(&self) {
        self.initializing.store(true, Ordering::Release);
    }

    pub(super) fn mark_available(&self) {
        if let Ok(mut guard) = self.setup_error.lock() {
            *guard = None;
        }
        self.stream_error_code
            .store(STREAM_ERR_NONE, Ordering::Release);
        self.playback_halted.store(false, Ordering::Release);
        self.audio_available.store(true, Ordering::Release);
        self.initializing.store(false, Ordering::Release);
    }

    pub(super) fn mark_unavailable(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.setup_error.lock() {
            *guard = Some(message.into());
        }
        self.initializing.store(false, Ordering::Release);
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    pub(super) fn mark_unavailable_if_no_error(&self, message: impl Into<String>) {
        if self.stream_error_code.load(Ordering::Acquire) == STREAM_ERR_NONE
            && let Ok(mut guard) = self.setup_error.lock()
            && guard.is_none()
        {
            *guard = Some(message.into());
        }
        self.initializing.store(false, Ordering::Release);
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    pub(super) fn mark_stopped(&self) {
        self.initializing.store(false, Ordering::Release);
        self.playback_halted.store(true, Ordering::Release);
        self.audio_available.store(false, Ordering::Release);
    }

    pub(super) fn snapshot(&self) -> PlaybackState {
        self.snapshot_with_seq().0
    }

    pub(super) fn snapshot_with_seq(&self) -> (PlaybackState, u64) {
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
        let initializing = self.initializing.load(Ordering::Acquire);
        let halted = self.playback_halted.load(Ordering::Acquire);
        let stream_code = self.stream_error_code.load(Ordering::Acquire);

        let audio_available =
            (raw_available || initializing) && !halted && stream_code == STREAM_ERR_NONE;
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

    pub(super) fn store_all(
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
        // Prevent payload stores below from reordering before the odd sequence store,
        // pairing with the reader's Acquire fence between payload loads and seq2 check.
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

    pub(super) fn store_idle(&self, applied_cmd_seq: u64) {
        self.store_all(false, PlaybackMode::Idle, 0.0, 0.0, 0.0, applied_cmd_seq);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppError;
    use crate::playback::engine::perceptual_gain;
    use std::sync::Arc;

    #[test]
    fn volume_clamps_and_scales_perceptually() {
        let atomics = PlaybackAtomics::new();
        assert!((atomics.set_volume(1.5) - 1.0).abs() < 1e-6);
        assert!((atomics.set_volume(-0.2) - 0.0).abs() < 1e-6);
        assert!((atomics.set_volume(f32::NAN) - DEFAULT_VOLUME).abs() < 1e-6);
        assert!((perceptual_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((perceptual_gain(1.0) - 1.0).abs() < 1e-6);
        assert!(perceptual_gain(0.5) < 0.5 && perceptual_gain(0.5) > 0.2);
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
            assert_eq!(
                code, STREAM_ERR_NONE,
                "expected non-fatal code for {non_fatal:?}"
            );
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
        atomics.mark_initializing();
        assert!(atomics.is_audio_available());
        assert!(atomics.snapshot().audio_available);
        assert!(atomics.snapshot().audio_error.is_none());

        atomics.mark_unavailable(
            AppError::AudioDevice("No audio output device found".to_string()).to_string(),
        );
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

        atomics.mark_available();
        let recovered = atomics.snapshot();
        assert!(recovered.audio_available);
        assert!(recovered.audio_error.is_none());
    }
}

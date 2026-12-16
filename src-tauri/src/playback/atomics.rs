use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::ErrorKind;
use serde::Serialize;

use crate::runtime::lock_or_recover;

const DEFAULT_VOLUME: f32 = 0.85;

// Single-byte lifecycle state eliminates torn reads and prevents `mark_available`
// from clobbering a concurrent fatal stream error or shutdown.
const STATE_UNAVAILABLE: u8 = 0;
const STATE_INITIALIZING: u8 = 1;
const STATE_AVAILABLE: u8 = 2;
const STATE_STOPPED: u8 = 3;
const STREAM_ERROR_BASE: u8 = 10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackMode {
    #[default]
    Idle,
    Loop,
    Trim,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamErrorCode {
    None = 0,
    DeviceNotAvailable = 1,
    StreamInvalidated = 2,
    HostUnavailable = 3,
    DeviceBusy = 4,
    PermissionDenied = 5,
    ResourceExhausted = 6,
    UnsupportedConfig = 7,
    UnsupportedOperation = 8,
    InvalidInput = 9,
    Backend = 10,
    Other = 11,
}

impl StreamErrorCode {
    fn from_cpal(err: &cpal::Error) -> Self {
        match err.kind() {
            // Non-fatal notifications where CPAL keeps the stream running.
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun => Self::None,
            ErrorKind::DeviceNotAvailable => Self::DeviceNotAvailable,
            ErrorKind::StreamInvalidated => Self::StreamInvalidated,
            ErrorKind::HostUnavailable => Self::HostUnavailable,
            ErrorKind::DeviceBusy => Self::DeviceBusy,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::ResourceExhausted => Self::ResourceExhausted,
            ErrorKind::UnsupportedConfig => Self::UnsupportedConfig,
            ErrorKind::UnsupportedOperation => Self::UnsupportedOperation,
            ErrorKind::InvalidInput => Self::InvalidInput,
            ErrorKind::BackendError => Self::Backend,
            _ => Self::Other,
        }
    }

    fn from_lifecycle(state: u8) -> Self {
        if state < STREAM_ERROR_BASE {
            return Self::None;
        }
        match state - STREAM_ERROR_BASE {
            1 => Self::DeviceNotAvailable,
            2 => Self::StreamInvalidated,
            3 => Self::HostUnavailable,
            4 => Self::DeviceBusy,
            5 => Self::PermissionDenied,
            6 => Self::ResourceExhausted,
            7 => Self::UnsupportedConfig,
            8 => Self::UnsupportedOperation,
            9 => Self::InvalidInput,
            10 => Self::Backend,
            _ => Self::Other,
        }
    }

    fn message(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::DeviceNotAvailable => Some("Audio output device is no longer available"),
            Self::StreamInvalidated => Some("Audio output stream was invalidated"),
            Self::HostUnavailable => Some("Audio host subsystem is unavailable"),
            Self::DeviceBusy => Some("Audio output device is busy"),
            Self::PermissionDenied => Some("Permission denied for audio output device"),
            Self::ResourceExhausted => Some("Audio subsystem resource limit reached"),
            Self::UnsupportedConfig => Some("Audio output stream configuration is unsupported"),
            Self::UnsupportedOperation => Some("Unsupported audio output operation"),
            Self::InvalidInput => Some("Invalid audio output parameter"),
            Self::Backend => Some("Audio backend error"),
            Self::Other => Some("Audio output stream error"),
        }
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

/// Snapshot published wait-free from the real-time audio callback to UI/IPC readers.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EngineSnapshot {
    pub playing: bool,
    pub mode: PlaybackMode,
    pub position_sec: f64,
    pub loop_offset_sec: f64,
    pub loop_duration_sec: f64,
    pub applied_cmd_seq: u64,
}

impl EngineSnapshot {
    pub(super) fn idle(applied_cmd_seq: u64) -> Self {
        Self {
            applied_cmd_seq,
            ..Self::default()
        }
    }
}

/// Single-writer handle moved onto the real-time audio thread.
/// Every method here is wait-free and performs zero heap allocation or locking.
pub(super) struct SnapshotWriter {
    tx: triple_buffer::Input<EngineSnapshot>,
    atomics: Arc<PlaybackAtomics>,
}

impl SnapshotWriter {
    pub(super) fn publish(&mut self, mut snap: EngineSnapshot) {
        snap.playing = snap.playing && snap.mode != PlaybackMode::Idle;
        let seq = snap.applied_cmd_seq;
        self.tx.write(snap);
        self.atomics.applied_cmd_seq.store(seq, Ordering::Release);
    }

    pub(super) fn publish_idle(&mut self, applied_cmd_seq: u64) {
        self.publish(EngineSnapshot::idle(applied_cmd_seq));
    }

    pub(super) fn volume(&self) -> f32 {
        self.atomics.volume()
    }

    pub(super) fn has_fatal_stream_error(&self) -> bool {
        self.atomics.has_fatal_stream_error()
    }
}

pub(super) struct PlaybackAtomics {
    // Control-plane reader half of the triple buffer; never locked from the RT audio thread.
    snapshot_rx: Mutex<Option<triple_buffer::Output<EngineSnapshot>>>,
    applied_cmd_seq: AtomicU64,
    volume_bits: AtomicU32,
    lifecycle: AtomicU8,
    // Control-plane error message; never accessed from CPAL data or error callbacks.
    setup_error: Mutex<Option<String>>,
}

impl PlaybackAtomics {
    pub(super) fn new() -> Self {
        Self {
            snapshot_rx: Mutex::new(None),
            applied_cmd_seq: AtomicU64::new(0),
            volume_bits: AtomicU32::new(DEFAULT_VOLUME.to_bits()),
            lifecycle: AtomicU8::new(STATE_UNAVAILABLE),
            setup_error: Mutex::new(None),
        }
    }

    /// Creates a fresh wait-free triple buffer and binds its consumer side to this state.
    pub(super) fn create_snapshot_writer(self: &Arc<Self>) -> SnapshotWriter {
        let (tx, rx) = triple_buffer::triple_buffer(&EngineSnapshot::default());
        *lock_or_recover(&self.snapshot_rx) = Some(rx);
        SnapshotWriter {
            tx,
            atomics: Arc::clone(self),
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
        matches!(
            self.lifecycle.load(Ordering::Acquire),
            STATE_INITIALIZING | STATE_AVAILABLE
        )
    }

    pub(super) fn has_fatal_stream_error(&self) -> bool {
        self.lifecycle.load(Ordering::Acquire) >= STREAM_ERROR_BASE
    }

    // Real-time safe lock-free CAS transition compatible across Rust 1.90..1.100+.
    fn transition_lifecycle(&self, mut next: impl FnMut(u8) -> Option<u8>) -> bool {
        let mut cur = self.lifecycle.load(Ordering::Acquire);
        while let Some(target) = next(cur) {
            match self.lifecycle.compare_exchange_weak(
                cur,
                target,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => cur = observed,
            }
        }
        false
    }

    // Real-time safe: performs a lock-free atomic CAS with no allocation or blocking.
    pub(super) fn record_stream_error(&self, err: &cpal::Error) {
        let code = StreamErrorCode::from_cpal(err);
        if code == StreamErrorCode::None {
            return;
        }
        let next_state = STREAM_ERROR_BASE + code as u8;
        let _ = self.transition_lifecycle(|cur| (cur != STATE_STOPPED).then_some(next_state));
    }

    pub(super) fn mark_initializing(&self) {
        self.lifecycle.store(STATE_INITIALIZING, Ordering::Release);
    }

    pub(super) fn mark_available(&self) {
        // Never clobber a concurrent fatal stream error or shutdown transition.
        let transitioned = self.transition_lifecycle(|cur| {
            matches!(cur, STATE_INITIALIZING | STATE_UNAVAILABLE).then_some(STATE_AVAILABLE)
        });
        if transitioned {
            *lock_or_recover(&self.setup_error) = None;
        }
    }

    pub(super) fn mark_unavailable(&self, message: impl Into<String>) {
        let transitioned = self.transition_lifecycle(|cur| {
            (cur < STREAM_ERROR_BASE && cur != STATE_STOPPED).then_some(STATE_UNAVAILABLE)
        });
        if transitioned {
            *lock_or_recover(&self.setup_error) = Some(message.into());
        }
    }

    pub(super) fn mark_unavailable_if_no_error(&self, message: impl Into<String>) {
        let transitioned = self.transition_lifecycle(|cur| {
            matches!(cur, STATE_INITIALIZING | STATE_AVAILABLE).then_some(STATE_UNAVAILABLE)
        });
        if transitioned {
            let mut guard = lock_or_recover(&self.setup_error);
            if guard.is_none() {
                *guard = Some(message.into());
            }
        }
    }

    pub(super) fn mark_stopped(&self) {
        self.lifecycle.store(STATE_STOPPED, Ordering::Release);
    }

    pub(super) fn snapshot(&self) -> PlaybackState {
        self.snapshot_with_seq().0
    }

    pub(super) fn snapshot_with_seq(&self) -> (PlaybackState, u64) {
        let engine_snap = lock_or_recover(&self.snapshot_rx)
            .as_mut()
            .map(|rx| *rx.read())
            .unwrap_or_default();

        let state = self.lifecycle.load(Ordering::Acquire);
        let stream_code = StreamErrorCode::from_lifecycle(state);
        let audio_available = matches!(state, STATE_INITIALIZING | STATE_AVAILABLE);
        let playing = engine_snap.playing && audio_available;
        let audio_error = if stream_code != StreamErrorCode::None {
            stream_code.message().map(str::to_string)
        } else if state == STATE_UNAVAILABLE {
            lock_or_recover(&self.setup_error).clone()
        } else {
            None
        };

        (
            PlaybackState {
                playing,
                mode: engine_snap.mode,
                position_sec: engine_snap.position_sec,
                loop_offset_sec: engine_snap.loop_offset_sec,
                loop_duration_sec: engine_snap.loop_duration_sec,
                audio_available,
                audio_error,
            },
            engine_snap.applied_cmd_seq,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seamforge_core::error::AppError;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    #[test]
    fn volume_clamps_and_handles_non_finite_values() {
        let atomics = PlaybackAtomics::new();
        assert!((atomics.set_volume(1.5) - 1.0).abs() < 1e-6);
        assert!((atomics.set_volume(-0.2) - 0.0).abs() < 1e-6);
        assert!((atomics.set_volume(f32::NAN) - DEFAULT_VOLUME).abs() < 1e-6);
    }

    #[test]
    fn playback_atomics_triple_buffer_prevents_torn_reads_under_contention() {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        let mut writer_tx = atomics.create_snapshot_writer();
        let done = Arc::new(AtomicBool::new(false));

        let writer_done = Arc::clone(&done);
        let writer = thread::spawn(move || {
            for i in 0u64..120_000 {
                match i % 3 {
                    0 => writer_tx.publish_idle(i),
                    1 => {
                        let k = (i % 1000) as f64;
                        writer_tx.publish(EngineSnapshot {
                            playing: true,
                            mode: PlaybackMode::Loop,
                            position_sec: k + 1.0,
                            loop_offset_sec: k * 0.5,
                            loop_duration_sec: k + 10.0,
                            applied_cmd_seq: i,
                        });
                    }
                    _ => {
                        let k = (i % 1000) as f64;
                        writer_tx.publish(EngineSnapshot {
                            playing: true,
                            mode: PlaybackMode::Trim,
                            position_sec: k + 2.0,
                            loop_offset_sec: k * 0.25,
                            loop_duration_sec: k + 20.0,
                            applied_cmd_seq: i,
                        });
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
            let code = StreamErrorCode::from_cpal(&cpal::Error::new(kind));
            assert_ne!(
                code,
                StreamErrorCode::None,
                "expected fatal code for {kind:?}"
            );
            assert!(
                code.message().is_some_and(|text| !text.is_empty()),
                "expected message for {kind:?}"
            );
        }

        for non_fatal in [
            ErrorKind::DeviceChanged,
            ErrorKind::RealtimeDenied,
            ErrorKind::Xrun,
        ] {
            let code = StreamErrorCode::from_cpal(&cpal::Error::new(non_fatal));
            assert_eq!(
                code,
                StreamErrorCode::None,
                "expected non-fatal code for {non_fatal:?}"
            );
        }

        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.mark_available();
        let mut writer = atomics.create_snapshot_writer();
        writer.publish(EngineSnapshot {
            playing: true,
            mode: PlaybackMode::Loop,
            position_sec: 1.0,
            loop_offset_sec: 0.5,
            loop_duration_sec: 4.0,
            applied_cmd_seq: 1,
        });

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

        // A fatal stream error must never be overwritten by a late mark_available().
        atomics.record_stream_error(&cpal::Error::new(ErrorKind::StreamInvalidated));
        atomics.mark_available();
        let still_failed = atomics.snapshot();
        assert!(!still_failed.audio_available);
        assert_eq!(
            still_failed.audio_error.as_deref(),
            Some("Audio output stream was invalidated")
        );
    }

    #[test]
    fn record_stream_error_preserves_state_stopped() {
        let atomics = PlaybackAtomics::new();
        atomics.mark_available();
        atomics.mark_stopped();

        atomics.record_stream_error(&cpal::Error::new(ErrorKind::DeviceNotAvailable));
        assert!(!atomics.has_fatal_stream_error());

        let snap = atomics.snapshot();
        assert!(!snap.playing);
        assert!(!snap.audio_available);
        assert!(
            snap.audio_error.is_none(),
            "late stream error must not overwrite STATE_STOPPED: {snap:?}"
        );
    }
}

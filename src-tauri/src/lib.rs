pub mod audio_io;
pub(crate) mod decode;
pub mod platform_decode;
pub mod playback;
pub use seamforge_core::dsp;
pub use seamforge_core::error;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

/// Locks a mutex, transparently recovering from poison (the previous
/// `unwrap_or_else(|poisoned| poisoned.into_inner())` idiom used throughout).
fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

use crate::audio_io::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, ExportMode, ExportResult, WavFormat,
    export_loop_audio, trim_audio,
};
use crate::decode::decode_audio_file_cancellable;
use crate::dsp::{
    AnalysisConfig, AnalysisResult, CrossfadeCurve, RenderedLoop, SeamPreviewData,
    compute_seam_preview, find_musical_loops_with_config, render_loop_and_preview,
    snap_to_zero_crossing as dsp_snap_to_zero_crossing,
};
use crate::error::AppError;
use crate::playback::{PlaybackController, PlaybackMode, PlaybackState};

const DECODE_SHUTDOWN_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalysisProgressEvent {
    progress: f32,
    stage: String,
}

#[derive(Default)]
pub struct SessionState {
    pub pending_audio: Option<Arc<AudioData>>,
    pub active_audio: Option<Arc<AudioData>>,
    pub rendered_loop: Option<Arc<RenderedLoop>>,
    pub generation: u64,
    pub render_seq: u64,
}

impl SessionState {
    fn trim_source(&self) -> Result<(Arc<AudioData>, u64), AppError> {
        let audio = self
            .pending_audio
            .as_ref()
            .or(self.active_audio.as_ref())
            .map(Arc::clone)
            .ok_or(AppError::NoPendingAudio)?;
        Ok((audio, self.generation))
    }

    fn active_snapshot(&self) -> Result<(Arc<AudioData>, u64), AppError> {
        let audio = self
            .active_audio
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)?;
        Ok((audio, self.generation))
    }

    fn next_render_snapshot(&mut self) -> Result<(Arc<AudioData>, u64, u64), AppError> {
        let audio = self
            .active_audio
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)?;
        self.render_seq = self.render_seq.wrapping_add(1);
        Ok((audio, self.generation, self.render_seq))
    }

    fn snap_source(&self) -> Result<Arc<AudioData>, AppError> {
        self.active_audio
            .as_ref()
            .or(self.pending_audio.as_ref())
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)
    }

    fn rendered_loop(&self) -> Result<Arc<RenderedLoop>, AppError> {
        self.rendered_loop
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoLoopRendered)
    }

    fn commit_pending_audio(
        &mut self,
        expected_gen: u64,
        decoded: Arc<AudioData>,
    ) -> Result<u64, AppError> {
        if self.generation != expected_gen {
            return Err(AppError::Cancelled);
        }
        // Staging a new file leaves active_audio untouched, so rendered_loop stays paired with
        // active_audio until commit_trimmed_audio or clear replaces it.
        self.pending_audio = Some(decoded);
        self.generation = self.generation.wrapping_add(1);
        Ok(self.generation)
    }

    fn commit_trimmed_audio(
        &mut self,
        expected_gen: u64,
        trimmed: Arc<AudioData>,
    ) -> Result<u64, AppError> {
        if self.generation != expected_gen {
            return Err(AppError::Cancelled);
        }
        self.active_audio = Some(trimmed);
        self.pending_audio = None;
        self.rendered_loop = None;
        self.generation = self.generation.wrapping_add(1);
        Ok(self.generation)
    }

    fn commit_rendered_loop(
        &mut self,
        expected_gen: u64,
        expected_render_seq: u64,
        rendered: Arc<RenderedLoop>,
    ) -> Result<(), AppError> {
        if self.generation != expected_gen
            || self.render_seq != expected_render_seq
            || self.active_audio.is_none()
        {
            return Err(AppError::Cancelled);
        }
        self.rendered_loop = Some(rendered);
        Ok(())
    }

    fn verify_generation(&self, expected_gen: u64) -> Result<(), AppError> {
        if self.generation != expected_gen {
            return Err(AppError::Cancelled);
        }
        Ok(())
    }

    fn cancel_trim(&mut self) {
        self.pending_audio = None;
    }

    fn clear(&mut self) {
        self.pending_audio = None;
        self.active_audio = None;
        self.rendered_loop = None;
        self.generation = self.generation.wrapping_add(1);
    }
}

fn select_export_context(
    session: &SessionState,
) -> (Option<Arc<AudioData>>, Option<Arc<RenderedLoop>>) {
    (session.active_audio.clone(), session.rendered_loop.clone())
}

#[derive(Default)]
struct CancelSlotState {
    active: Option<Arc<AtomicBool>>,
    closed: bool,
}

#[derive(Default)]
struct CancelSlot {
    state: Mutex<CancelSlotState>,
}

impl CancelSlot {
    fn next_token(&self) -> Arc<AtomicBool> {
        let mut guard = lock_or_recover(&self.state);
        if guard.closed {
            return Arc::new(AtomicBool::new(true));
        }
        let next = Arc::new(AtomicBool::new(false));
        if let Some(prev) = guard.active.replace(Arc::clone(&next)) {
            prev.store(true, Ordering::Release);
        }
        next
    }

    fn cancel_current(&self) {
        let mut guard = lock_or_recover(&self.state);
        if let Some(token) = guard.active.take() {
            token.store(true, Ordering::Release);
        }
    }

    fn finish_token(&self, token: &Arc<AtomicBool>) {
        let mut guard = lock_or_recover(&self.state);
        if guard
            .active
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, token))
        {
            guard.active = None;
        }
    }

    fn shutdown(&self) {
        let mut guard = lock_or_recover(&self.state);
        guard.closed = true;
        if let Some(token) = guard.active.take() {
            token.store(true, Ordering::Release);
        }
    }
}

#[derive(Default)]
struct DecodeTracker {
    cancel: CancelSlot,
    active_workers: Mutex<usize>,
    idle_cv: Condvar,
}

struct DecodeWorkerGuard {
    tracker: Arc<DecodeTracker>,
    token: Arc<AtomicBool>,
}

impl Drop for DecodeWorkerGuard {
    fn drop(&mut self) {
        self.tracker.cancel.finish_token(&self.token);
        let mut count = lock_or_recover(&self.tracker.active_workers);
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.tracker.idle_cv.notify_all();
        }
    }
}

impl DecodeTracker {
    fn begin(self: &Arc<Self>) -> (Arc<AtomicBool>, DecodeWorkerGuard) {
        let mut count = lock_or_recover(&self.active_workers);
        *count += 1;
        drop(count);

        let token = self.cancel.next_token();
        let guard = DecodeWorkerGuard {
            tracker: Arc::clone(self),
            token: Arc::clone(&token),
        };
        (token, guard)
    }

    fn cancel_current(&self) {
        self.cancel.cancel_current();
    }

    fn shutdown(&self, wait_timeout: Duration) {
        self.cancel.shutdown();
        let count = lock_or_recover(&self.active_workers);
        let _ = self
            .idle_cv
            .wait_timeout_while(count, wait_timeout, |&mut active| active > 0);
    }
}

pub struct AppState {
    pub session: Mutex<SessionState>,
    analysis_cancel: CancelSlot,
    decode_tracker: Arc<DecodeTracker>,
    pub playback: PlaybackController,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(SessionState::default()),
            analysis_cancel: CancelSlot::default(),
            decode_tracker: Arc::new(DecodeTracker::default()),
            playback: PlaybackController::new(),
        }
    }

    fn lock_session(&self) -> Result<MutexGuard<'_, SessionState>, AppError> {
        self.session
            .lock()
            .map_err(|_| AppError::Internal("Lock error".to_string()))
    }

    pub fn shutdown(&self) {
        self.analysis_cancel.shutdown();
        self.decode_tracker.shutdown(DECODE_SHUTDOWN_WAIT);
        self.playback.shutdown();
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[tauri::command]
async fn load_audio(path: String, state: State<'_, AppState>) -> Result<AudioSummary, AppError> {
    state.playback.pause();
    let expected_gen = state.lock_session()?.generation;
    let (cancel, worker_guard) = state.decode_tracker.begin();

    let (decoded, summary) = tauri::async_runtime::spawn_blocking(move || {
        let _guard = worker_guard;
        let decoded = Arc::new(decode_audio_file_cancellable(
            Path::new(&path),
            Some(&cancel),
        )?);
        let summary = decoded.summary(DEFAULT_WAVEFORM_BUCKETS);
        Ok::<_, AppError>((decoded, summary))
    })
    .await
    .map_err(|err| AppError::Internal(format!("Decode worker thread interrupted: {err}")))??;

    state
        .lock_session()?
        .commit_pending_audio(expected_gen, decoded)?;
    Ok(summary)
}

#[tauri::command]
async fn apply_trim(
    start_sec: f64,
    end_sec: f64,
    state: State<'_, AppState>,
) -> Result<AudioSummary, AppError> {
    state.playback.reset();

    let (source, expected_gen) = state.lock_session()?.trim_source()?;
    let (trimmed, summary) = tauri::async_runtime::spawn_blocking(move || {
        let trimmed = Arc::new(trim_audio(&source, start_sec, end_sec)?);
        let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
        Ok::<_, AppError>((trimmed, summary))
    })
    .await
    .map_err(|err| AppError::Internal(format!("Trim worker thread interrupted: {err}")))??;

    let mut session = state.lock_session()?;
    session.commit_trimmed_audio(expected_gen, trimmed)?;
    state.playback.reset();
    drop(session);

    Ok(summary)
}

#[tauri::command]
fn cancel_trim(state: State<'_, AppState>) -> Result<(), AppError> {
    if state.playback.get_state().mode == PlaybackMode::Trim {
        state.playback.pause();
    }
    state.lock_session()?.cancel_trim();
    Ok(())
}

#[tauri::command]
fn clear_audio(state: State<'_, AppState>) -> Result<(), AppError> {
    state.analysis_cancel.cancel_current();
    state.decode_tracker.cancel_current();
    state.playback.reset();
    state.lock_session()?.clear();
    Ok(())
}

#[tauri::command]
async fn analyze_loops(
    config: Option<AnalysisConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AnalysisResult, AppError> {
    let (audio, expected_gen) = state.lock_session()?.active_snapshot()?;

    let cancel = state.analysis_cancel.next_token();
    let run_cancel = Arc::clone(&cancel);
    let cfg = config.unwrap_or_default();

    let worker_res = tauri::async_runtime::spawn_blocking(move || {
        find_musical_loops_with_config(&audio, &cfg, &run_cancel, &|progress, stage| {
            if !run_cancel.load(Ordering::Relaxed) {
                let _ = app.emit(
                    "analysis-progress",
                    AnalysisProgressEvent {
                        progress,
                        stage: stage.to_string(),
                    },
                );
            }
        })
    })
    .await
    .map_err(|err| AppError::Internal(format!("Analysis worker thread interrupted: {err}")));

    state.analysis_cancel.finish_token(&cancel);
    let result = worker_res??;

    state.lock_session()?.verify_generation(expected_gen)?;
    Ok(result)
}

#[tauri::command]
fn cancel_analysis(state: State<'_, AppState>) -> Result<(), AppError> {
    state.analysis_cancel.cancel_current();
    Ok(())
}

#[tauri::command]
async fn update_loop_params(
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let (audio, expected_gen, expected_render_seq) =
        state.lock_session()?.next_render_snapshot()?;

    let (rendered, preview) = tauri::async_runtime::spawn_blocking(move || {
        let (rendered, preview) = render_loop_and_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )?;
        Ok::<_, AppError>((Arc::new(rendered), preview))
    })
    .await
    .map_err(|err| AppError::Internal(format!("Render worker thread interrupted: {err}")))??;

    // Commit rendered_loop and forward to playback under the same session lock so
    // an older worker cannot overtake a newer worker between session commit and audio queue.
    let mut session = state.lock_session()?;
    session.commit_rendered_loop(expected_gen, expected_render_seq, Arc::clone(&rendered))?;
    state.playback.update_loop_buffer(rendered);
    drop(session);

    Ok(preview)
}

/// Lightweight seam-metrics-only counterpart of `update_loop_params` used during boundary
/// drags: computes the preview without committing a render or forwarding to playback, so
/// dragging does not pay the full loop-render cost on every debounced tick. The frontend
/// guarantees a full render before playback starts while a preview-only sync is pending.
#[tauri::command]
async fn preview_seam_params(
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let audio = state.lock_session()?.active_snapshot()?.0;

    let preview = tauri::async_runtime::spawn_blocking(move || {
        compute_seam_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
    })
    .await
    .map_err(|err| AppError::Internal(format!("Preview worker thread interrupted: {err}")))??;

    Ok(preview)
}

#[tauri::command]
fn snap_to_zero_crossing(
    time_sec: f64,
    is_end: bool,
    state: State<'_, AppState>,
) -> Result<f64, AppError> {
    let audio = state.lock_session()?.snap_source()?;

    let snapped = dsp_snap_to_zero_crossing(&audio.channels, audio.sample_rate, time_sec);
    let min_val = if is_end {
        1.0 / audio.sample_rate.max(1) as f64
    } else {
        0.0
    };
    Ok(snapped.clamp(min_val, audio.duration))
}

#[tauri::command]
fn play_loop(
    start_from_sec: Option<f64>,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
    let rendered = state.lock_session()?.rendered_loop()?;

    Ok(state.playback.play_loop(rendered, start_from_sec))
}

#[tauri::command]
fn audition_seam(lead_seconds: f64, state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    let rendered = state.lock_session()?.rendered_loop()?;

    Ok(state.playback.audition_seam(rendered, lead_seconds))
}

#[tauri::command]
fn play_trim_preview(
    start_sec: f64,
    end_sec: f64,
    from_sec: Option<f64>,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
    let (audio, _) = state.lock_session()?.trim_source()?;

    if !start_sec.is_finite() || !end_sec.is_finite() || end_sec <= start_sec {
        return Err(AppError::InvalidRange(
            "Invalid preview playback range".to_string(),
        ));
    }

    Ok(state
        .playback
        .play_trim_preview(audio, start_sec, end_sec, from_sec))
}

#[tauri::command]
fn pause_playback(state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    Ok(state.playback.pause())
}

#[tauri::command]
fn seek_playback(position_sec: f64, state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    Ok(state.playback.seek(position_sec))
}

#[tauri::command]
fn get_playback_state(state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    Ok(state.playback.get_state())
}

#[tauri::command]
fn set_playback_volume(volume: f32, state: State<'_, AppState>) -> Result<f32, AppError> {
    Ok(state.playback.set_volume(volume))
}

#[tauri::command]
async fn export_loop(
    output_path: String,
    format: WavFormat,
    mode: ExportMode,
    state: State<'_, AppState>,
) -> Result<ExportResult, AppError> {
    let (maybe_active, maybe_loop) = {
        let session = state.lock_session()?;
        select_export_context(&session)
    };

    tauri::async_runtime::spawn_blocking(move || {
        export_loop_audio(
            Path::new(&output_path),
            maybe_active.as_deref(),
            maybe_loop.as_deref(),
            format,
            mode,
        )
    })
    .await
    .map_err(|err| AppError::Internal(format!("Export worker thread interrupted: {err}")))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            load_audio,
            apply_trim,
            cancel_trim,
            clear_audio,
            analyze_loops,
            cancel_analysis,
            update_loop_params,
            preview_seam_params,
            snap_to_zero_crossing,
            play_loop,
            audition_seam,
            play_trim_preview,
            pause_playback,
            seek_playback,
            get_playback_state,
            set_playback_volume,
            export_loop,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SeamForge application");

    let _ = app.run_return(|app_handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { .. },
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
        }
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
            #[cfg(target_os = "macos")]
            app_handle.exit(0);
        }
        RunEvent::Exit => {
            app_handle.state::<AppState>().shutdown();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform_decode::{TempDecodedWav, next_temp_wav_path, run_command_with_timeout};
    use std::process::Command;

    fn sample_audio(label: &str, value: f32) -> Arc<AudioData> {
        Arc::new(AudioData {
            channels: vec![vec![value; 4800]],
            sample_rate: 48_000,
            duration: 0.1,
            file_name: format!("{label}.wav"),
            file_path: format!("{label}.wav"),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        })
    }

    fn sample_loop(value: f32) -> Arc<RenderedLoop> {
        Arc::new(RenderedLoop {
            channels: vec![vec![value; 2400]],
            sample_rate: 48_000,
            duration: 0.05,
            source_start_sec: 0.01,
            source_end_sec: 0.06,
            fade_samples: 120,
        })
    }

    fn sorted_keys(value: &serde_json::Value) -> Vec<String> {
        let mut keys: Vec<String> = value
            .as_object()
            .expect("DTO must serialize as an object")
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    }

    /// Guards the hand-mirrored frontend contract in src/api/types.ts: if a Rust field is
    /// renamed or a serde attribute changes, this test fails and points at the TS interface
    /// that has to be updated in lockstep.
    #[test]
    fn ipc_dto_serialization_matches_the_frontend_camel_case_contract() {
        use crate::dsp::{AnalysisRegime, CandidateDiagnostics, LoopCandidate, SeamMetrics};
        use crate::playback::PlaybackState;

        let summary = AudioData {
            channels: vec![vec![0.0f32; 8]],
            sample_rate: 48_000,
            duration: 8.0 / 48_000.0,
            file_name: "t.wav".to_string(),
            file_path: "t.wav".to_string(),
            bit_depth: Some(16),
            format_label: "WAV".to_string(),
        }
        .summary(4);
        assert_eq!(
            sorted_keys(&serde_json::to_value(&summary).unwrap()),
            vec![
                "bitDepth", "channels", "duration", "fileName", "filePath", "formatLabel",
                "peaks", "sampleRate"
            ]
        );

        let export = ExportResult {
            files: vec!["loop.wav".to_string()],
            loop_start_sample: 0,
            loop_length_samples: 8,
            sample_rate: 48_000,
        };
        assert_eq!(
            sorted_keys(&serde_json::to_value(&export).unwrap()),
            vec!["files", "loopLengthSamples", "loopStartSample", "sampleRate"]
        );

        let candidate = LoopCandidate {
            id: 1,
            start: 0.0,
            end: 1.0,
            loop_duration: 1.0,
            confidence: 90,
            crossfade_ms: 40.0,
            curve: CrossfadeCurve::EqualPower,
            bars: Some(4),
            diagnostics: CandidateDiagnostics {
                harmony: 0.5,
                recurrence: 0.5,
                rhythm: 0.5,
                phase: 0.5,
                timbre: 0.5,
            },
            seam_metrics: SeamMetrics::default(),
            bar_phase: 0,
        };
        let candidate_value = serde_json::to_value(&candidate).unwrap();
        assert_eq!(
            sorted_keys(&candidate_value),
            vec![
                "barPhase", "bars", "confidence", "crossfadeMs", "curve", "diagnostics", "end",
                "id", "loopDuration", "seamMetrics", "start"
            ]
        );
        assert_eq!(
            sorted_keys(candidate_value.get("diagnostics").unwrap()),
            vec!["harmony", "phase", "recurrence", "rhythm", "timbre"]
        );
        assert_eq!(
            sorted_keys(candidate_value.get("seamMetrics").unwrap()),
            vec![
                "barPhaseErr", "beatJitterMs", "energyJumpDb", "spectralDist", "subBassCorr",
                "vocalCutRisk"
            ]
        );

        let analysis = AnalysisResult {
            bpm: 120.0,
            beats_per_bar: 4,
            beat_times: vec![0.5],
            candidates: vec![candidate],
            downbeat_offset: 0,
            regime: AnalysisRegime::Metered,
            meter_confidence: 0.9,
            bpm_confidence: 0.9,
            duration_sec: 1.0,
            sample_rate: 48_000,
        };
        assert_eq!(
            sorted_keys(&serde_json::to_value(&analysis).unwrap()),
            vec![
                "beatTimes", "beatsPerBar", "bpm", "bpmConfidence", "candidates",
                "downbeatOffset", "durationSec", "meterConfidence", "regime", "sampleRate"
            ]
        );

        let preview = SeamPreviewData {
            tail: vec![0.0],
            head: vec![0.0],
            blended: vec![0.0],
            crossfade_start_ratio: 0.2,
            crossfade_end_ratio: 0.8,
            phase_correlation: 0.9,
            seam_continuity: 0.9,
            loop_duration: 1.0,
        };
        assert_eq!(
            sorted_keys(&serde_json::to_value(&preview).unwrap()),
            vec![
                "blended", "crossfadeEndRatio", "crossfadeStartRatio", "head", "loopDuration",
                "phaseCorrelation", "seamContinuity", "tail"
            ]
        );

        let playback = PlaybackState {
            playing: false,
            mode: crate::playback::PlaybackMode::Idle,
            position_sec: 0.0,
            loop_offset_sec: 0.0,
            loop_duration_sec: 0.0,
            audio_available: true,
            audio_error: None,
        };
        assert_eq!(
            sorted_keys(&serde_json::to_value(&playback).unwrap()),
            vec![
                "audioAvailable", "audioError", "loopDurationSec", "loopOffsetSec", "mode",
                "playing", "positionSec"
            ]
        );

        let progress = AnalysisProgressEvent {
            progress: 0.5,
            stage: "features".to_string(),
        };
        assert_eq!(
            sorted_keys(&serde_json::to_value(&progress).unwrap()),
            vec!["progress", "stage"]
        );

        let err = AppError::NoLoopRendered;
        let err_val = serde_json::to_value(&err).unwrap();
        assert_eq!(sorted_keys(&err_val), vec!["kind", "message"]);
        assert_eq!(err_val.get("kind").unwrap(), "noLoopRendered");

        assert_eq!(
            serde_json::to_value(CrossfadeCurve::ConstantGain).unwrap(),
            "constantGain"
        );
        assert_eq!(
            serde_json::to_value(CrossfadeCurve::EqualPower).unwrap(),
            "equalPower"
        );
        assert_eq!(
            serde_json::to_value(ExportMode::LoopOnly).unwrap(),
            "loopOnly"
        );
        assert_eq!(
            serde_json::to_value(ExportMode::TaggedWav).unwrap(),
            "taggedWav"
        );
        assert_eq!(
            serde_json::to_value(ExportMode::SplitIntroLoop).unwrap(),
            "splitIntroLoop"
        );
        assert_eq!(serde_json::to_value(WavFormat::Pcm16).unwrap(), "pcm16");
        assert_eq!(serde_json::to_value(WavFormat::Pcm24).unwrap(), "pcm24");
        assert_eq!(serde_json::to_value(WavFormat::Float32).unwrap(), "float32");
        assert_eq!(
            serde_json::to_value(crate::dsp::AnalysisMode::Auto).unwrap(),
            "auto"
        );
        assert_eq!(
            serde_json::to_value(crate::dsp::AnalysisMode::Rhythmic).unwrap(),
            "rhythmic"
        );
        assert_eq!(
            serde_json::to_value(crate::dsp::AnalysisMode::Vocal).unwrap(),
            "vocal"
        );
        assert_eq!(
            serde_json::to_value(crate::dsp::AnalysisMode::Ambient).unwrap(),
            "ambient"
        );
        assert_eq!(
            serde_json::to_value(AnalysisRegime::Metered).unwrap(),
            "metered"
        );
        assert_eq!(
            serde_json::to_value(AnalysisRegime::ElasticRubato).unwrap(),
            "elasticRubato"
        );
        assert_eq!(
            serde_json::to_value(AnalysisRegime::BeatlessContinuous).unwrap(),
            "beatlessContinuous"
        );
        assert_eq!(
            serde_json::to_value(crate::playback::PlaybackMode::Idle).unwrap(),
            "idle"
        );
        assert_eq!(
            serde_json::to_value(crate::playback::PlaybackMode::Loop).unwrap(),
            "loop"
        );
        assert_eq!(
            serde_json::to_value(crate::playback::PlaybackMode::Trim).unwrap(),
            "trim"
        );
    }

    #[test]
    fn staging_pending_audio_and_cancelling_trim_preserves_active_rendered_loop() {
        let mut session = SessionState::default();
        let track_a = sample_audio("track_a", 0.25);
        let gen1 = session
            .commit_pending_audio(0, Arc::clone(&track_a))
            .expect("stage track_a");
        let gen2 = session
            .commit_trimmed_audio(gen1, Arc::clone(&track_a))
            .expect("commit track_a");
        let (_, active_gen, seq) = session.next_render_snapshot().expect("render snapshot");
        let loop_a = sample_loop(0.25);
        session
            .commit_rendered_loop(active_gen, seq, Arc::clone(&loop_a))
            .expect("commit loop_a");

        // Staging track_b while track_a is active must keep loop_a intact if the user cancels.
        let track_b = sample_audio("track_b", 0.75);
        session
            .commit_pending_audio(gen2, Arc::clone(&track_b))
            .expect("stage track_b");
        assert!(session.rendered_loop.is_some());

        session.cancel_trim();
        assert!(session.pending_audio.is_none());
        let preserved = session
            .rendered_loop()
            .expect("rendered loop for track_a must survive trim cancel");
        assert_eq!(preserved.channels[0][0], 0.25);
    }

    #[test]
    fn session_generation_rejects_stale_commits_after_trim_reload_or_clear() {
        let mut session = SessionState::default();
        assert_eq!(session.generation, 0);

        let track_a = sample_audio("track_a", 0.25);
        let gen1 = session
            .commit_pending_audio(0, Arc::clone(&track_a))
            .expect("initial load should commit");
        assert_eq!(gen1, 1);

        let (_, trim_gen) = session.trim_source().expect("pending trim source");
        assert_eq!(trim_gen, 1);

        let gen2 = session
            .commit_trimmed_audio(trim_gen, Arc::clone(&track_a))
            .expect("trim commit should succeed");
        assert_eq!(gen2, 2);
        assert!(session.pending_audio.is_none());
        assert!(session.rendered_loop.is_none());

        let (_, active_gen, render_seq1) = session.next_render_snapshot().expect("render snapshot");
        assert_eq!(active_gen, 2);
        assert_eq!(render_seq1, 1);

        let loop_a = sample_loop(0.25);
        session
            .commit_rendered_loop(active_gen, render_seq1, Arc::clone(&loop_a))
            .expect("matching generation and render_seq should commit rendered loop");
        assert!(session.rendered_loop.is_some());

        // Simulate a newer load + trim advancing generation while an older worker was in flight.
        let track_b = sample_audio("track_b", 0.75);
        let gen3 = session
            .commit_pending_audio(gen2, Arc::clone(&track_b))
            .expect("second load should commit");
        assert_eq!(gen3, 3);
        let gen4 = session
            .commit_trimmed_audio(gen3, Arc::clone(&track_b))
            .expect("second trim should commit");
        assert_eq!(gen4, 4);

        // Stale render and analysis from generation 2 must be rejected.
        let stale_render = session.commit_rendered_loop(active_gen, render_seq1, sample_loop(0.1));
        assert!(matches!(stale_render, Err(AppError::Cancelled)));
        assert!(
            session.rendered_loop.is_none(),
            "stale render must not overwrite post-trim empty rendered_loop"
        );
        assert!(matches!(
            session.verify_generation(active_gen),
            Err(AppError::Cancelled)
        ));
        assert!(matches!(
            session.commit_pending_audio(gen2, sample_audio("late", 0.5)),
            Err(AppError::Cancelled)
        ));
        assert!(matches!(
            session.commit_trimmed_audio(gen3, sample_audio("late_trim", 0.5)),
            Err(AppError::Cancelled)
        ));

        // Clear advances generation and invalidates generation 4 snapshots.
        let (_, _, render_seq2) = session.next_render_snapshot().expect("gen4 render");
        session.clear();
        assert_eq!(session.generation, 5);
        assert!(matches!(
            session.commit_rendered_loop(gen4, render_seq2, sample_loop(0.75)),
            Err(AppError::Cancelled)
        ));
        assert!(matches!(
            session.verify_generation(gen4),
            Err(AppError::Cancelled)
        ));
    }

    #[test]
    fn session_render_seq_rejects_stale_out_of_order_loop_commits() {
        let mut session = SessionState::default();
        let track = sample_audio("track_a", 0.4);
        let gen1 = session
            .commit_pending_audio(0, Arc::clone(&track))
            .expect("load track");
        let gen2 = session
            .commit_trimmed_audio(gen1, Arc::clone(&track))
            .expect("trim track");

        // Worker 1 starts first (render_seq = 1), followed by Worker 2 (render_seq = 2)
        // within the exact same audio generation.
        let (_, g_w1, seq_w1) = session.next_render_snapshot().expect("worker 1 snapshot");
        let (_, g_w2, seq_w2) = session.next_render_snapshot().expect("worker 2 snapshot");
        assert_eq!(g_w1, gen2);
        assert_eq!(g_w2, gen2);
        assert_eq!(seq_w1, 1);
        assert_eq!(seq_w2, 2);

        // Even if Worker 1 finishes first, Worker 2 is already in flight so Worker 1 is stale.
        assert!(matches!(
            session.commit_rendered_loop(g_w1, seq_w1, sample_loop(0.1)),
            Err(AppError::Cancelled)
        ));
        assert!(session.rendered_loop.is_none());

        // Worker 2 finishes and commits cleanly.
        let newest_loop = sample_loop(0.9);
        session
            .commit_rendered_loop(g_w2, seq_w2, Arc::clone(&newest_loop))
            .expect("newest render_seq must commit");
        assert_eq!(
            session.rendered_loop.as_ref().map(|l| l.channels[0][0]),
            Some(0.9)
        );

        // A late retry or second stale worker from seq_w1 after seq_w2 committed is also rejected.
        assert!(matches!(
            session.commit_rendered_loop(g_w1, seq_w1, sample_loop(0.2)),
            Err(AppError::Cancelled)
        ));
        assert_eq!(
            session.rendered_loop.as_ref().map(|l| l.channels[0][0]),
            Some(0.9)
        );
    }

    #[test]
    fn analysis_cancel_slot_isolates_per_run_tokens_on_mode_switch() {
        let slot = CancelSlot::default();
        let run1 = slot.next_token();
        assert!(!run1.load(Ordering::Acquire));

        // Starting Run 2 (e.g. switching AnalysisMode) cancels Run 1 and issues a fresh false token.
        let run2 = slot.next_token();
        assert!(
            run1.load(Ordering::Acquire),
            "Run 1 token must stay cancelled when Run 2 starts"
        );
        assert!(
            !run2.load(Ordering::Acquire),
            "Run 2 token must start uncancelled"
        );

        // Late completion of Run 1 must not clear Run 2's active token.
        slot.finish_token(&run1);
        slot.cancel_current();
        assert!(
            run2.load(Ordering::Acquire),
            "cancel_current must still cancel Run 2 after Run 1 finished"
        );

        slot.shutdown();
        let after_shutdown = slot.next_token();
        assert!(after_shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn decode_tracker_shutdown_terminates_active_subprocess_and_drops_temp_wav() {
        let tracker = Arc::new(DecodeTracker::default());
        let (cancel, worker_guard) = tracker.begin();
        let tmp_path = next_temp_wav_path("shutdown_drop_check");
        std::fs::write(&tmp_path, b"RIFF").expect("create temp wav marker");
        assert!(tmp_path.exists());

        let started_barrier = Arc::new(std::sync::Barrier::new(2));
        let started_bg = Arc::clone(&started_barrier);
        let tmp_path_bg = tmp_path.clone();

        let worker = std::thread::spawn(move || {
            let _guard = worker_guard;
            let temp_wav = TempDecodedWav::new(tmp_path_bg);
            #[cfg(windows)]
            let mut cmd = {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut c = Command::new("ping");
                c.args(["-n", "6", "127.0.0.1"])
                    .creation_flags(CREATE_NO_WINDOW);
                c
            };
            #[cfg(not(windows))]
            let mut cmd = {
                let mut c = Command::new("sleep");
                c.arg("5");
                c
            };

            started_bg.wait();
            let res = run_command_with_timeout(
                &mut cmd,
                "ffmpeg",
                Duration::from_secs(10),
                Some(&cancel),
            );
            drop(temp_wav);
            res
        });

        started_barrier.wait();
        std::thread::sleep(Duration::from_millis(30));

        tracker.shutdown(Duration::from_secs(2));
        assert!(
            !tmp_path.exists(),
            "TempDecodedWav must be dropped before DecodeTracker::shutdown returns"
        );

        let res = worker.join().expect("decode worker panicked");
        assert!(matches!(res, Err(AppError::Cancelled)));
    }

    #[test]
    fn select_export_context_preserves_consistent_pairing() {
        let mut session = SessionState::default();
        let (ctx_active, ctx_loop) = select_export_context(&session);
        assert!(ctx_active.is_none());
        assert!(ctx_loop.is_none());

        let track_a = sample_audio("track_a", 0.25);
        let gen1 = session
            .commit_pending_audio(0, Arc::clone(&track_a))
            .expect("load track_a");
        let gen2 = session
            .commit_trimmed_audio(gen1, Arc::clone(&track_a))
            .expect("trim track_a");

        let (ctx_active, ctx_loop) = select_export_context(&session);
        assert_eq!(
            ctx_active.as_ref().map(|a| a.file_name.as_str()),
            Some("track_a.wav")
        );
        assert!(ctx_loop.is_none());

        let (_, render_gen, render_seq) = session.next_render_snapshot().expect("render snapshot");
        assert_eq!(render_gen, gen2);
        let loop_a = sample_loop(0.25);
        session
            .commit_rendered_loop(render_gen, render_seq, Arc::clone(&loop_a))
            .expect("commit rendered loop");
        let (ctx_active, ctx_loop) = select_export_context(&session);
        assert_eq!(
            ctx_active.as_ref().map(|a| a.file_name.as_str()),
            Some("track_a.wav")
        );
        assert_eq!(ctx_loop.as_ref().map(|l| l.channels[0][0]), Some(0.25));

        // Re-trimming to a new track atomically clears rendered_loop so old loop is never paired with new track.
        let track_b = sample_audio("track_b", 0.9);
        let gen3 = session
            .commit_pending_audio(gen2, Arc::clone(&track_b))
            .expect("load track_b");
        let _gen4 = session
            .commit_trimmed_audio(gen3, Arc::clone(&track_b))
            .expect("trim track_b");
        let (ctx_active, ctx_loop) = select_export_context(&session);
        assert_eq!(
            ctx_active.as_ref().map(|a| a.file_name.as_str()),
            Some("track_b.wav")
        );
        assert!(ctx_loop.is_none());
    }
}

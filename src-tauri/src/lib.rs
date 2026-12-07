pub mod audio_io;
pub mod dsp;
pub mod error;
pub mod platform_decode;
pub mod playback;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

use crate::audio_io::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, ExportMode, ExportResult, WavFormat,
    decode_audio_file, export_loop_audio, export_wav as write_wav_file, trim_audio,
};
use crate::dsp::{
    AnalysisConfig, AnalysisResult, CrossfadeCurve, RenderedLoop, SeamPreviewData,
    compute_seam_preview, find_musical_loops_with_config, render_seamless_loop,
    snap_to_zero_crossing as dsp_snap_to_zero_crossing,
};
use crate::error::AppError;
use crate::playback::{PlaybackController, PlaybackMode, PlaybackState};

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
}

#[derive(Debug)]
enum ExportWavSource {
    Rendered(Arc<RenderedLoop>),
    Active(Arc<AudioData>),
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
        rendered: Arc<RenderedLoop>,
    ) -> Result<(), AppError> {
        if self.generation != expected_gen || self.active_audio.is_none() {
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

fn select_export_loop(session: &SessionState) -> Result<ExportWavSource, AppError> {
    if let Some(rendered) = session.rendered_loop.as_ref() {
        return Ok(ExportWavSource::Rendered(Arc::clone(rendered)));
    }
    if let Some(active) = session.active_audio.as_ref() {
        return Ok(ExportWavSource::Active(Arc::clone(active)));
    }
    Err(AppError::NoLoopRendered)
}

fn select_export_context(
    session: &SessionState,
) -> (Option<Arc<AudioData>>, Option<Arc<RenderedLoop>>) {
    (session.active_audio.clone(), session.rendered_loop.clone())
}

pub struct AppState {
    pub session: Mutex<SessionState>,
    pub analysis_cancel: Arc<AtomicBool>,
    pub playback: PlaybackController,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(SessionState::default()),
            analysis_cancel: Arc::new(AtomicBool::new(false)),
            playback: PlaybackController::new(),
        }
    }

    fn lock_session(&self) -> Result<MutexGuard<'_, SessionState>, AppError> {
        self.session
            .lock()
            .map_err(|_| AppError::Internal("Lock error".to_string()))
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[tauri::command]
async fn load_audio(path: String, state: State<'_, AppState>) -> Result<AudioSummary, AppError> {
    state.playback.pause();
    let expected_gen = state.lock_session()?.generation;

    let decoded = tauri::async_runtime::spawn_blocking(move || decode_audio_file(Path::new(&path)))
        .await
        .map_err(|err| AppError::Internal(format!("Decode worker thread interrupted: {err}")))??;

    let decoded = Arc::new(decoded);
    let summary = decoded.summary(DEFAULT_WAVEFORM_BUCKETS);
    state
        .lock_session()?
        .commit_pending_audio(expected_gen, decoded)?;
    Ok(summary)
}

#[tauri::command]
fn apply_trim(
    start_sec: f64,
    end_sec: f64,
    state: State<'_, AppState>,
) -> Result<AudioSummary, AppError> {
    state.playback.reset();

    let (source, expected_gen) = state.lock_session()?.trim_source()?;
    let trimmed = Arc::new(trim_audio(&source, start_sec, end_sec)?);
    let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);

    state
        .lock_session()?
        .commit_trimmed_audio(expected_gen, trimmed)?;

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
    state.analysis_cancel.store(true, Ordering::SeqCst);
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

    state.analysis_cancel.store(false, Ordering::SeqCst);
    let cancel = Arc::clone(&state.analysis_cancel);
    let cfg = config.unwrap_or_default();

    let result = tauri::async_runtime::spawn_blocking(move || {
        find_musical_loops_with_config(&audio, &cfg, &cancel, &|progress, stage| {
            let _ = app.emit(
                "analysis-progress",
                AnalysisProgressEvent {
                    progress,
                    stage: stage.to_string(),
                },
            );
        })
    })
    .await
    .map_err(|err| AppError::Internal(format!("Analysis worker thread interrupted: {err}")))??;

    state.lock_session()?.verify_generation(expected_gen)?;
    Ok(result)
}

#[tauri::command]
fn cancel_analysis(state: State<'_, AppState>) -> Result<(), AppError> {
    state.analysis_cancel.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
fn update_loop_params(
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let (audio, expected_gen) = state.lock_session()?.active_snapshot()?;

    let rendered = Arc::new(render_seamless_loop(
        &audio.channels,
        audio.sample_rate,
        start_sec,
        end_sec,
        crossfade_ms,
        curve,
    )?);

    let preview = compute_seam_preview(
        &audio.channels,
        audio.sample_rate,
        start_sec,
        end_sec,
        crossfade_ms,
        curve,
    )?;

    state
        .lock_session()?
        .commit_rendered_loop(expected_gen, Arc::clone(&rendered))?;

    state.playback.update_loop_buffer(rendered);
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
fn audition_seam(
    lead_seconds: f64,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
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
fn seek_playback(
    position_sec: f64,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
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
fn export_wav(
    output_path: String,
    format: WavFormat,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    let source = {
        let session = state.lock_session()?;
        select_export_loop(&session)?
    };

    match source {
        ExportWavSource::Rendered(rendered) => {
            write_wav_file(
                Path::new(&output_path),
                &rendered.channels,
                rendered.sample_rate,
                format,
            )?;
        }
        ExportWavSource::Active(active) => {
            write_wav_file(
                Path::new(&output_path),
                &active.channels,
                active.sample_rate,
                format,
            )?;
        }
    }
    Ok(output_path)
}

#[tauri::command]
fn export_loop(
    output_path: String,
    format: WavFormat,
    mode: ExportMode,
    state: State<'_, AppState>,
) -> Result<ExportResult, AppError> {
    let (maybe_active, maybe_loop) = {
        let session = state.lock_session()?;
        select_export_context(&session)
    };

    export_loop_audio(
        Path::new(&output_path),
        maybe_active.as_deref(),
        maybe_loop.as_deref(),
        format,
        mode,
    )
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
            snap_to_zero_crossing,
            play_loop,
            audition_seam,
            play_trim_preview,
            pause_playback,
            seek_playback,
            get_playback_state,
            set_playback_volume,
            export_wav,
            export_loop,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SeamForge application");

    app.run(|app_handle, event| match event {
        RunEvent::WindowEvent {
            event: tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed,
            ..
        }
        | RunEvent::ExitRequested { .. }
        | RunEvent::Exit => {
            let state = app_handle.state::<AppState>();
            state.analysis_cancel.store(true, Ordering::SeqCst);
            state.playback.shutdown();
            std::process::exit(0);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let (_, active_gen) = session.active_snapshot().expect("active snapshot");
        assert_eq!(active_gen, 2);

        let loop_a = sample_loop(0.25);
        session
            .commit_rendered_loop(active_gen, Arc::clone(&loop_a))
            .expect("matching generation should commit rendered loop");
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
        let stale_render = session.commit_rendered_loop(active_gen, sample_loop(0.1));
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
        session.clear();
        assert_eq!(session.generation, 5);
        assert!(matches!(
            session.commit_rendered_loop(gen4, sample_loop(0.75)),
            Err(AppError::Cancelled)
        ));
        assert!(matches!(
            session.verify_generation(gen4),
            Err(AppError::Cancelled)
        ));
    }

    #[test]
    fn select_export_helpers_preserve_consistent_pairing() {
        let mut session = SessionState::default();
        assert!(matches!(
            select_export_loop(&session),
            Err(AppError::NoLoopRendered)
        ));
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

        // Before rendering a loop, export_wav falls back to active audio and export_loop sees no loop.
        match select_export_loop(&session).expect("active fallback") {
            ExportWavSource::Active(active) => assert_eq!(active.file_name, "track_a.wav"),
            ExportWavSource::Rendered(_) => panic!("expected active audio fallback"),
        }
        let (ctx_active, ctx_loop) = select_export_context(&session);
        assert_eq!(
            ctx_active.as_ref().map(|a| a.file_name.as_str()),
            Some("track_a.wav")
        );
        assert!(ctx_loop.is_none());

        // After rendering at matching generation, both helpers return the paired track + loop.
        let loop_a = sample_loop(0.25);
        session
            .commit_rendered_loop(gen2, Arc::clone(&loop_a))
            .expect("commit rendered loop");
        match select_export_loop(&session).expect("rendered source") {
            ExportWavSource::Rendered(r) => assert_eq!(r.channels[0][0], 0.25),
            ExportWavSource::Active(_) => panic!("expected rendered loop"),
        }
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

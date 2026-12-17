pub(crate) mod mix_commands;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::audio_io::{ExportMode, ExportResult, WavFormat, export_loop_audio};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisResult, AnalysisStage, CrossfadeCurve, RenderedLoop, SeamPreviewData,
    find_musical_loops_with_cache,
};
use seamforge_core::error::AppError;
use seamforge_core::model::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, trim_arc_and_summarize,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::decode::decode_audio_file_cancellable;
use crate::playback::{PlaybackMode, PlaybackState};
use crate::runtime::AppState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AnalysisProgressEvent {
    pub(crate) progress: f32,
    pub(crate) stage: AnalysisStage,
}

pub(super) async fn run_blocking<T, F>(label: &'static str, f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|err| AppError::Internal(format!("{label} worker thread interrupted: {err}")))?
}

fn commit_loaded_audio(
    state: &AppState,
    expected_gen: u64,
    decoded: Arc<AudioData>,
) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    session.commit_pending_audio(expected_gen, decoded)?;
    state.playback().pause();
    Ok(())
}

fn commit_trimmed_audio_with_peaks(
    state: &AppState,
    expected_gen: u64,
    trimmed: Arc<AudioData>,
    peaks: Option<Vec<[f32; 2]>>,
) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    let new_gen = session.commit_trimmed_audio(expected_gen, trimmed)?;
    if let Some(p) = peaks {
        session.set_active_peaks(new_gen, p);
    }
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.playback().reset();
    Ok(())
}

#[cfg(test)]
fn commit_trimmed_audio_and_reset(
    state: &AppState,
    expected_gen: u64,
    trimmed: Arc<AudioData>,
) -> Result<(), AppError> {
    commit_trimmed_audio_with_peaks(state, expected_gen, trimmed, None)
}

pub(super) fn commit_rendered_and_update_playback(
    state: &AppState,
    expected_gen: u64,
    expected_render_seq: u64,
    rendered: Arc<RenderedLoop>,
) -> Result<(), AppError> {
    // Commit rendered_loop and forward to playback under the same session lock so
    // an older worker cannot overtake a newer worker between session commit and audio queue.
    let mut session = state.lock_session()?;
    session.commit_rendered_loop(expected_gen, expected_render_seq, Arc::clone(&rendered))?;
    state.playback().update_loop_buffer(rendered);
    Ok(())
}

pub(super) fn verify_preview_generation(
    state: &AppState,
    expected_gen: u64,
) -> Result<(), AppError> {
    state.lock_session()?.verify_generation(expected_gen)
}

#[tauri::command]
pub(crate) async fn load_audio(
    path: String,
    state: State<'_, AppState>,
) -> Result<AudioSummary, AppError> {
    let expected_gen = state.lock_session()?.generation();
    let (cancel, worker_guard) = state.decode_tracker().begin();

    let (decoded, summary) = run_blocking("Decode", move || {
        let _guard = worker_guard;
        let decoded = Arc::new(decode_audio_file_cancellable(
            Path::new(&path),
            Some(&cancel),
        )?);
        let summary = decoded.summary(DEFAULT_WAVEFORM_BUCKETS);
        Ok((decoded, summary))
    })
    .await?;

    commit_loaded_audio(&state, expected_gen, decoded)?;
    Ok(summary)
}

#[tauri::command]
pub(crate) async fn apply_trim(
    start_sec: f64,
    end_sec: f64,
    state: State<'_, AppState>,
) -> Result<AudioSummary, AppError> {
    let (source, expected_gen) = state.lock_session()?.trim_source()?;
    let (trimmed, summary) = run_blocking("Trim", move || {
        trim_arc_and_summarize(&source, start_sec, end_sec)
    })
    .await?;

    commit_trimmed_audio_with_peaks(&state, expected_gen, trimmed, Some(summary.peaks.clone()))?;
    Ok(summary)
}

#[tauri::command]
pub(crate) fn cancel_trim(state: State<'_, AppState>) -> Result<(), AppError> {
    if state.playback().get_state().mode == PlaybackMode::Trim {
        state.playback().pause();
    }
    state.lock_session()?.cancel_trim();
    Ok(())
}

#[tauri::command]
pub(crate) fn clear_audio(state: State<'_, AppState>) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    session.clear();
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.decode_tracker().cancel_current();
    state.playback().reset();
    Ok(())
}

#[tauri::command]
pub(crate) async fn analyze_loops(
    config: Option<AnalysisConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AnalysisResult, AppError> {
    let ((audio, expected_gen), mut cache) = {
        let session = state.lock_session()?;
        (session.active_snapshot()?, session.active_cache())
    };
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let (result, cache) = run_blocking("Analysis", move || {
        let res = find_musical_loops_with_cache(
            &audio,
            &cfg,
            &mut cache,
            &cancel,
            &|progress, stage| {
                if !cancel.load(Ordering::Relaxed) {
                    let _ = app.emit(
                        "analysis-progress",
                        AnalysisProgressEvent { progress, stage },
                    );
                }
            },
        )?;
        Ok((res, cache))
    })
    .await?;

    state
        .lock_session()?
        .update_active_cache(expected_gen, cache)?;
    Ok(result)
}

#[tauri::command]
pub(crate) fn cancel_analysis(state: State<'_, AppState>) -> Result<(), AppError> {
    state.analysis_cancel().cancel_current();
    Ok(())
}

#[tauri::command]
pub(crate) async fn update_loop_params(
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let (audio, expected_gen, expected_render_seq) = {
        let mut session = state.lock_session()?;
        let snapshot = session.next_render_snapshot()?;
        state.render_tracker().cancel_current();
        snapshot
    };

    let (rendered, preview) = run_blocking("Render", move || {
        let (rendered, preview) =
            audio.render_loop_and_preview(start_sec, end_sec, crossfade_ms, curve)?;
        Ok((Arc::new(rendered), preview))
    })
    .await?;

    commit_rendered_and_update_playback(&state, expected_gen, expected_render_seq, rendered)?;
    Ok(preview)
}

/// Lightweight seam-metrics-only counterpart of `update_loop_params` used during boundary
/// drags: computes the preview without committing a render or forwarding to playback.
#[tauri::command]
pub(crate) async fn preview_seam_params(
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let (audio, expected_gen) = state.lock_session()?.active_snapshot()?;

    let preview = run_blocking("Preview", move || {
        audio.compute_seam_preview(start_sec, end_sec, crossfade_ms, curve)
    })
    .await?;

    verify_preview_generation(&state, expected_gen)?;
    Ok(preview)
}

#[tauri::command]
pub(crate) fn snap_to_zero_crossing(
    time_sec: f64,
    is_end: bool,
    state: State<'_, AppState>,
) -> Result<f64, AppError> {
    state.lock_session()?.snap_boundary(time_sec, is_end)
}

fn validate_start_from_sec(start_from_sec: Option<f64>) -> Result<Option<f64>, AppError> {
    if let Some(pos) = start_from_sec
        && !pos.is_finite()
    {
        return Err(AppError::InvalidRange(
            "Invalid playback start position".to_string(),
        ));
    }
    Ok(start_from_sec)
}

#[tauri::command]
pub(crate) fn play_loop(
    start_from_sec: Option<f64>,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
    let start_from_sec = validate_start_from_sec(start_from_sec)?;
    let rendered = state.lock_session()?.rendered_loop()?;
    Ok(state.playback().play_loop(rendered, start_from_sec))
}

#[tauri::command]
pub(crate) fn audition_seam(
    lead_seconds: f64,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
    let rendered = state.lock_session()?.rendered_loop()?;
    Ok(state.playback().audition_seam(rendered, lead_seconds))
}

#[tauri::command]
pub(crate) fn play_trim_preview(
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
        .playback()
        .play_trim_preview(audio, start_sec, end_sec, from_sec))
}

#[tauri::command]
pub(crate) fn pause_playback(state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    Ok(state.playback().pause())
}

#[tauri::command]
pub(crate) fn seek_playback(
    position_sec: f64,
    state: State<'_, AppState>,
) -> Result<PlaybackState, AppError> {
    Ok(state.playback().seek(position_sec))
}

#[tauri::command]
pub(crate) fn get_playback_state(state: State<'_, AppState>) -> Result<PlaybackState, AppError> {
    Ok(state.playback().get_state())
}

#[tauri::command]
pub(crate) fn set_playback_volume(
    volume: f32,
    state: State<'_, AppState>,
) -> Result<f32, AppError> {
    Ok(state.playback().set_volume(volume))
}

#[tauri::command]
pub(crate) async fn export_loop(
    output_path: String,
    format: WavFormat,
    mode: ExportMode,
    state: State<'_, AppState>,
) -> Result<ExportResult, AppError> {
    let ctx = state.lock_session()?.export_context()?;

    run_blocking("Export", move || {
        export_loop_audio(
            Path::new(&output_path),
            Some(&ctx.active_audio),
            &ctx.rendered_loop,
            format,
            mode,
        )
    })
    .await
}

#[cfg(test)]
mod tests;

pub(crate) mod mix_commands;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::audio_io::{ExportMode, ExportResult, WavFormat, export_loop_audio};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisResult, AnalysisStage, CrossfadeCurve, RenderedLoop, SeamPreviewData,
    find_musical_loops_with_config,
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

fn commit_trimmed_audio_and_reset(
    state: &AppState,
    expected_gen: u64,
    trimmed: Arc<AudioData>,
) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    session.commit_trimmed_audio(expected_gen, trimmed)?;
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.playback().reset();
    Ok(())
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

    commit_trimmed_audio_and_reset(&state, expected_gen, trimmed)?;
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
    let (audio, expected_gen) = state.lock_session()?.active_snapshot()?;
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let result = run_blocking("Analysis", move || {
        find_musical_loops_with_config(&audio, &cfg, &cancel, &|progress, stage| {
            if !cancel.load(Ordering::Relaxed) {
                let _ = app.emit(
                    "analysis-progress",
                    AnalysisProgressEvent { progress, stage },
                );
            }
        })
    })
    .await?;

    state.lock_session()?.verify_generation(expected_gen)?;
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
mod tests {
    use super::*;
    use seamforge_core::dsp::RenderedLoop;

    fn make_audio(frames: usize) -> Arc<AudioData> {
        let sr = 48_000u32;
        Arc::new(AudioData {
            channels: vec![vec![0.25; frames], vec![-0.25; frames]],
            sample_rate: sr,
            duration: frames as f64 / sr as f64,
            file_name: "track.wav".to_string(),
            file_path: "track.wav".to_string(),
            bit_depth: Some(16),
            format_label: "WAV".to_string(),
        })
    }

    fn make_loop(frames: usize) -> Arc<RenderedLoop> {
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

    #[test]
    fn validate_start_from_sec_rejects_non_finite_positions() {
        assert_eq!(validate_start_from_sec(None).unwrap(), None);
        assert_eq!(validate_start_from_sec(Some(1.25)).unwrap(), Some(1.25));

        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let err = validate_start_from_sec(Some(bad))
                .expect_err("non-finite start_from_sec must fail at IPC boundary");
            assert!(matches!(err, AppError::InvalidRange(_)));
            assert_eq!(err.kind(), "invalidParams");
        }
    }

    #[test]
    fn commit_loaded_audio_only_pauses_playback_when_generation_matches() {
        let (state, _drain) = AppState::new_for_test();
        let initial_gen = state.lock_session().unwrap().generation();
        state.playback().play_loop(make_loop(4800), Some(0.0));
        assert!(state.playback().get_state().playing);

        state.lock_session().unwrap().clear();

        let stale_err = commit_loaded_audio(&state, initial_gen, make_audio(4800))
            .expect_err("superseded decode must fail with Cancelled");
        assert!(matches!(stale_err, AppError::Cancelled));
        assert!(state.playback().get_state().playing);

        let current_gen = state.lock_session().unwrap().generation();
        commit_loaded_audio(&state, current_gen, make_audio(4800))
            .expect("current decode must commit");
        assert!(!state.playback().get_state().playing);
    }

    #[test]
    fn commit_trimmed_audio_only_cancels_analysis_and_resets_playback_on_success() {
        let (state, _drain) = AppState::new_for_test();
        let source = make_audio(48_000);
        let load_gen = state.lock_session().unwrap().generation();
        commit_loaded_audio(&state, load_gen, Arc::clone(&source)).unwrap();
        let (_, trim_gen) = state.lock_session().unwrap().trim_source().unwrap();
        commit_trimmed_audio_and_reset(&state, trim_gen, Arc::clone(&source)).unwrap();

        state.playback().play_loop(make_loop(4800), Some(0.0));
        let (analysis_cancel, _analysis_guard) = state.analysis_cancel().begin();
        let (render_cancel, _render_guard) = state.render_tracker().begin();
        assert!(state.playback().get_state().playing);
        assert!(!analysis_cancel.load(Ordering::Acquire));
        assert!(!render_cancel.load(Ordering::Acquire));

        let stale_gen = state.lock_session().unwrap().generation().wrapping_sub(1);
        let stale_err = commit_trimmed_audio_and_reset(&state, stale_gen, make_audio(24_000))
            .expect_err("stale trim must fail with Cancelled");
        assert!(matches!(stale_err, AppError::Cancelled));
        assert!(state.playback().get_state().playing);
        assert!(!analysis_cancel.load(Ordering::Acquire));
        assert!(!render_cancel.load(Ordering::Acquire));

        let (_, active_gen) = state.lock_session().unwrap().trim_source().unwrap();
        commit_trimmed_audio_and_reset(&state, active_gen, make_audio(24_000))
            .expect("valid trim must commit");
        assert!(analysis_cancel.load(Ordering::Acquire));
        assert!(render_cancel.load(Ordering::Acquire));
        let pb = state.playback().get_state();
        assert!(!pb.playing);
        assert_eq!(pb.mode, PlaybackMode::Idle);
    }

    #[test]
    fn preview_seam_generation_guard_rejects_stale_session() {
        let (state, _drain) = AppState::new_for_test();
        let load_gen = state.lock_session().unwrap().generation();
        commit_loaded_audio(&state, load_gen, make_audio(48_000)).unwrap();
        let (_, trim_gen) = state.lock_session().unwrap().trim_source().unwrap();
        commit_trimmed_audio_and_reset(&state, trim_gen, make_audio(48_000)).unwrap();

        let (_, expected_gen) = state.lock_session().unwrap().active_snapshot().unwrap();
        verify_preview_generation(&state, expected_gen)
            .expect("matching generation must accept preview");

        state.lock_session().unwrap().clear();
        let stale_err = verify_preview_generation(&state, expected_gen)
            .expect_err("stale preview generation must be rejected");
        assert!(matches!(stale_err, AppError::Cancelled));
    }
}

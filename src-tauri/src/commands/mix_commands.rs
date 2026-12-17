use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::dsp::{
    FullLoopConfig, FullLoopRenderParams, FullTrackLoopResult, SeamPreviewData,
    TransitionAnalysisResult, TransitionConfig, TransitionPreviewData, TransitionRenderParams,
    analyze_transition_with_cache, compute_full_loop_preview, find_full_track_loops_with_cache,
    render_full_track_loop, render_transition_with_cache,
};
use seamforge_core::error::AppError;
use seamforge_core::model::{AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS};
use tauri::{AppHandle, Emitter, State};

use super::{
    AnalysisProgressEvent, commit_rendered_and_update_playback, run_blocking,
    verify_preview_generation,
};
use crate::decode::decode_audio_file_cancellable;
use crate::runtime::AppState;

fn commit_secondary_with_peaks(
    state: &AppState,
    expected_gen: u64,
    decoded: Arc<AudioData>,
    peaks: Option<Vec<[f32; 2]>>,
) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    let new_gen = session.commit_secondary_audio(expected_gen, decoded)?;
    if let Some(p) = peaks {
        session.set_secondary_peaks(new_gen, p);
    }
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.playback().reset();
    Ok(())
}

#[cfg(test)]
fn commit_secondary_and_reset(
    state: &AppState,
    expected_gen: u64,
    decoded: Arc<AudioData>,
) -> Result<(), AppError> {
    commit_secondary_with_peaks(state, expected_gen, decoded, None)
}

fn clear_secondary_and_reset(state: &AppState) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    session.clear_secondary();
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.decode_tracker().cancel_current();
    state.playback().reset();
    Ok(())
}

#[cfg(test)]
fn swap_tracks_and_reset(state: &AppState) -> Result<(Arc<AudioData>, Arc<AudioData>), AppError> {
    let mut session = state.lock_session()?;
    let swapped = session.swap_tracks()?;
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.playback().reset();
    Ok(swapped)
}

#[tauri::command]
pub(crate) async fn load_secondary_audio(
    path: String,
    state: State<'_, AppState>,
) -> Result<AudioSummary, AppError> {
    let expected_gen = state.lock_session()?.generation();
    let (cancel, worker_guard) = state.decode_tracker().begin();

    let (decoded, summary) = run_blocking("DecodeSecondary", move || {
        let _guard = worker_guard;
        let decoded = Arc::new(decode_audio_file_cancellable(
            Path::new(&path),
            Some(&cancel),
        )?);
        let summary = decoded.summary(DEFAULT_WAVEFORM_BUCKETS);
        Ok((decoded, summary))
    })
    .await?;

    commit_secondary_with_peaks(&state, expected_gen, decoded, Some(summary.peaks.clone()))?;
    Ok(summary)
}

#[tauri::command]
pub(crate) fn clear_secondary_audio(state: State<'_, AppState>) -> Result<(), AppError> {
    clear_secondary_and_reset(&state)
}

#[tauri::command]
pub(crate) async fn swap_tracks(state: State<'_, AppState>) -> Result<[AudioSummary; 2], AppError> {
    let (track_a, track_b, cached_a, cached_b, new_gen) = {
        let mut session = state.lock_session()?;
        let (track_a, track_b) = session.swap_tracks()?;
        let cached_a = session.active_cache().peaks();
        let cached_b = session.secondary_cache().peaks();
        let new_gen = session.generation();
        state.analysis_cancel().cancel_current();
        state.render_tracker().cancel_current();
        state.playback().reset();
        (track_a, track_b, cached_a, cached_b, new_gen)
    };
    if let (Some(pa), Some(pb)) = (cached_a, cached_b) {
        return Ok([
            track_a.summary_with_peaks(pa),
            track_b.summary_with_peaks(pb),
        ]);
    }
    let summaries = run_blocking("SwapTracksSummary", move || {
        Ok([
            track_a.summary(DEFAULT_WAVEFORM_BUCKETS),
            track_b.summary(DEFAULT_WAVEFORM_BUCKETS),
        ])
    })
    .await?;
    let mut session = state.lock_session()?;
    session.set_active_peaks(new_gen, summaries[0].peaks.clone());
    session.set_secondary_peaks(new_gen, summaries[1].peaks.clone());
    Ok(summaries)
}

#[tauri::command]
pub(crate) async fn analyze_full_track_loop(
    config: Option<FullLoopConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<FullTrackLoopResult, AppError> {
    let ((audio, expected_gen), mut cache) = {
        let session = state.lock_session()?;
        (session.active_snapshot()?, session.active_cache())
    };
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let (result, cache) = run_blocking("FullLoopAnalysis", move || {
        let res = find_full_track_loops_with_cache(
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
pub(crate) async fn update_full_loop_params(
    params: FullLoopRenderParams,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let ((audio, expected_gen, expected_render_seq), (cancel, _cancel_guard)) = {
        let mut session = state.lock_session()?;
        let snapshot = session.next_render_snapshot()?;
        let cancel_pair = state.render_tracker().begin();
        (snapshot, cancel_pair)
    };

    let (rendered, preview) = run_blocking("FullLoopRender", move || {
        let (rendered, preview) =
            render_full_track_loop(&audio.channels, audio.sample_rate, &params, &cancel)?;
        Ok((Arc::new(rendered), preview))
    })
    .await?;

    commit_rendered_and_update_playback(&state, expected_gen, expected_render_seq, rendered)?;
    Ok(preview)
}

#[tauri::command]
pub(crate) async fn preview_full_loop_params(
    params: FullLoopRenderParams,
    state: State<'_, AppState>,
) -> Result<SeamPreviewData, AppError> {
    let ((audio, expected_gen), (cancel, _cancel_guard)) = {
        let session = state.lock_session()?;
        let snapshot = session.active_snapshot()?;
        let cancel_pair = state.render_tracker().begin();
        (snapshot, cancel_pair)
    };

    let preview = run_blocking("FullLoopPreview", move || {
        compute_full_loop_preview(&audio.channels, audio.sample_rate, &params, &cancel)
    })
    .await?;

    verify_preview_generation(&state, expected_gen)?;
    Ok(preview)
}

#[tauri::command]
pub(crate) async fn analyze_transition(
    config: Option<TransitionConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<TransitionAnalysisResult, AppError> {
    let ((track_a, track_b, expected_gen), mut cache_a, mut cache_b) = {
        let session = state.lock_session()?;
        (
            session.dual_audio_snapshot()?,
            session.active_cache(),
            session.secondary_cache(),
        )
    };
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let (result, cache_a, cache_b) = run_blocking("TransitionAnalysis", move || {
        let res = analyze_transition_with_cache(
            &track_a,
            &track_b,
            &cfg,
            &mut cache_a,
            &mut cache_b,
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
        Ok((res, cache_a, cache_b))
    })
    .await?;

    state
        .lock_session()?
        .update_dual_caches(expected_gen, cache_a, cache_b)?;
    Ok(result)
}

#[tauri::command]
pub(crate) async fn render_transition_mix(
    params: TransitionRenderParams,
    state: State<'_, AppState>,
) -> Result<TransitionPreviewData, AppError> {
    let (
        (track_a, track_b, expected_gen, expected_render_seq),
        mut cache_a,
        mut cache_b,
        (cancel, _cancel_guard),
    ) = {
        let mut session = state.lock_session()?;
        let snapshot = session.next_dual_render_snapshot()?;
        let cache_a = session.active_cache();
        let cache_b = session.secondary_cache();
        let cancel_pair = state.render_tracker().begin();
        (snapshot, cache_a, cache_b, cancel_pair)
    };

    let (rendered, preview, cache_a, cache_b) = run_blocking("TransitionRender", move || {
        let (rendered, preview) = render_transition_with_cache(
            &track_a,
            &track_b,
            &params,
            &mut cache_a,
            &mut cache_b,
            &cancel,
        )?;
        Ok((Arc::new(rendered), preview, cache_a, cache_b))
    })
    .await?;

    commit_rendered_and_update_playback(&state, expected_gen, expected_render_seq, rendered)?;
    let _ = state
        .lock_session()?
        .update_dual_caches(expected_gen, cache_a, cache_b);
    Ok(preview)
}

#[cfg(test)]
#[path = "mix_commands_tests.rs"]
mod tests;

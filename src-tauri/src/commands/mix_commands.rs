use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::dsp::{
    FullLoopConfig, FullLoopRenderParams, FullTrackLoopResult, MashupAnalysisResult, MashupConfig,
    MashupPreviewData, MashupRenderParams, SeamPreviewData, TransitionAnalysisResult,
    TransitionConfig, TransitionPreviewData, TransitionRenderParams,
    analyze_mashup as core_analyze_mashup, analyze_transition as core_analyze_transition,
    compute_full_loop_preview, find_full_track_loops, render_full_track_loop, render_mashup,
    render_transition,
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

fn commit_secondary_and_reset(
    state: &AppState,
    expected_gen: u64,
    decoded: Arc<AudioData>,
) -> Result<(), AppError> {
    let mut session = state.lock_session()?;
    session.commit_secondary_audio(expected_gen, decoded)?;
    state.analysis_cancel().cancel_current();
    state.render_tracker().cancel_current();
    state.playback().reset();
    Ok(())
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

    commit_secondary_and_reset(&state, expected_gen, decoded)?;
    Ok(summary)
}

#[tauri::command]
pub(crate) fn clear_secondary_audio(state: State<'_, AppState>) -> Result<(), AppError> {
    clear_secondary_and_reset(&state)
}

#[tauri::command]
pub(crate) async fn analyze_full_track_loop(
    config: Option<FullLoopConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<FullTrackLoopResult, AppError> {
    let (audio, expected_gen) = state.lock_session()?.active_snapshot()?;
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let result = run_blocking("FullLoopAnalysis", move || {
        find_full_track_loops(&audio, &cfg, &cancel, &|progress, stage| {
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
    let (track_a, track_b, expected_gen) = state.lock_session()?.dual_audio_snapshot()?;
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let result = run_blocking("TransitionAnalysis", move || {
        core_analyze_transition(&track_a, &track_b, &cfg, &cancel, &|progress, stage| {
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
pub(crate) async fn render_transition_mix(
    params: TransitionRenderParams,
    state: State<'_, AppState>,
) -> Result<TransitionPreviewData, AppError> {
    let ((track_a, track_b, expected_gen, expected_render_seq), (cancel, _cancel_guard)) = {
        let mut session = state.lock_session()?;
        let snapshot = session.next_dual_render_snapshot()?;
        let cancel_pair = state.render_tracker().begin();
        (snapshot, cancel_pair)
    };

    let (rendered, preview) = run_blocking("TransitionRender", move || {
        let (rendered, preview) = render_transition(&track_a, &track_b, &params, &cancel)?;
        Ok((Arc::new(rendered), preview))
    })
    .await?;

    commit_rendered_and_update_playback(&state, expected_gen, expected_render_seq, rendered)?;
    Ok(preview)
}

#[tauri::command]
pub(crate) async fn analyze_mashup(
    config: Option<MashupConfig>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<MashupAnalysisResult, AppError> {
    let (track_a, track_b, expected_gen) = state.lock_session()?.dual_audio_snapshot()?;
    let (cancel, _cancel_guard) = state.analysis_cancel().begin();
    let cfg = config.unwrap_or_default();

    let result = run_blocking("MashupAnalysis", move || {
        core_analyze_mashup(&track_a, &track_b, &cfg, &cancel, &|progress, stage| {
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
pub(crate) async fn render_mashup_mix(
    params: MashupRenderParams,
    state: State<'_, AppState>,
) -> Result<MashupPreviewData, AppError> {
    let ((track_a, track_b, expected_gen, expected_render_seq), (cancel, _cancel_guard)) = {
        let mut session = state.lock_session()?;
        let snapshot = session.next_dual_render_snapshot()?;
        let cancel_pair = state.render_tracker().begin();
        (snapshot, cancel_pair)
    };

    let (rendered, preview) = run_blocking("MashupRender", move || {
        let (rendered, preview) = render_mashup(&track_a, &track_b, &params, &cancel)?;
        Ok((Arc::new(rendered), preview))
    })
    .await?;

    commit_rendered_and_update_playback(&state, expected_gen, expected_render_seq, rendered)?;
    Ok(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::PlaybackMode;
    use seamforge_core::dsp::RenderedLoop;

    fn make_audio(name: &str, frames: usize) -> Arc<AudioData> {
        let sr = 48_000u32;
        Arc::new(AudioData {
            channels: vec![vec![0.25; frames], vec![-0.25; frames]],
            sample_rate: sr,
            duration: frames as f64 / sr as f64,
            file_name: format!("{name}.wav"),
            file_path: format!("{name}.wav"),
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
    fn commit_secondary_and_reset_guards_generation_and_resets_playback() -> Result<(), AppError> {
        let (state, _drain) = AppState::new_for_test();
        let track_a = make_audio("track_a", 48_000);
        let gen1 = state
            .lock_session()?
            .stage_pending_audio(Arc::clone(&track_a));
        let gen2 = state
            .lock_session()?
            .commit_trimmed_audio(gen1, Arc::clone(&track_a))?;

        let rendered = make_loop(4800);
        let (_, active_gen, seq) = state.lock_session()?.next_render_snapshot()?;
        commit_rendered_and_update_playback(&state, active_gen, seq, Arc::clone(&rendered))?;
        state.playback().play_loop(rendered, Some(0.0));
        let (analysis_cancel, _analysis_guard) = state.analysis_cancel().begin();
        let (render_cancel, _render_guard) = state.render_tracker().begin();
        assert!(state.playback().get_state().playing);

        // Stale generation must be rejected without touching playback or active analysis.
        let stale = commit_secondary_and_reset(&state, gen1, make_audio("stale_b", 48_000));
        assert!(matches!(stale, Err(AppError::Cancelled)));
        assert!(state.playback().get_state().playing);
        assert!(!analysis_cancel.load(Ordering::Acquire));
        assert!(!render_cancel.load(Ordering::Acquire));
        assert!(!state.lock_session()?.has_secondary_audio());

        // Matching generation commits Track B, cancels analysis/renders, and resets playback to Idle.
        commit_secondary_and_reset(&state, gen2, make_audio("track_b", 48_000))?;
        assert!(state.lock_session()?.has_secondary_audio());
        assert!(!state.lock_session()?.has_rendered_loop());
        assert!(analysis_cancel.load(Ordering::Acquire));
        assert!(render_cancel.load(Ordering::Acquire));
        let pb = state.playback().get_state();
        assert!(!pb.playing);
        assert_eq!(pb.mode, PlaybackMode::Idle);
        Ok(())
    }

    #[test]
    fn clear_secondary_and_reset_cancels_workers_resets_playback_and_keeps_track_a()
    -> Result<(), AppError> {
        let (state, _drain) = AppState::new_for_test();
        let track_a = make_audio("track_a", 48_000);
        let gen1 = state
            .lock_session()?
            .stage_pending_audio(Arc::clone(&track_a));
        let gen2 = state
            .lock_session()?
            .commit_trimmed_audio(gen1, Arc::clone(&track_a))?;
        commit_secondary_and_reset(&state, gen2, make_audio("track_b", 48_000))?;

        let rendered = make_loop(4800);
        let (_, _, dual_gen, seq) = state.lock_session()?.next_dual_render_snapshot()?;
        commit_rendered_and_update_playback(&state, dual_gen, seq, Arc::clone(&rendered))?;
        state.playback().play_loop(rendered, Some(0.0));
        let (analysis_cancel, _analysis_guard) = state.analysis_cancel().begin();
        let (render_cancel, _render_guard) = state.render_tracker().begin();
        let (decode_cancel, _decode_guard) = state.decode_tracker().begin();
        assert!(state.playback().get_state().playing);

        clear_secondary_and_reset(&state)?;
        assert!(analysis_cancel.load(Ordering::Acquire));
        assert!(render_cancel.load(Ordering::Acquire));
        assert!(decode_cancel.load(Ordering::Acquire));
        assert!(state.lock_session()?.has_active_audio());
        assert!(!state.lock_session()?.has_secondary_audio());
        assert!(!state.lock_session()?.has_rendered_loop());
        let pb = state.playback().get_state();
        assert!(!pb.playing);
        assert_eq!(pb.mode, PlaybackMode::Idle);
        Ok(())
    }
}

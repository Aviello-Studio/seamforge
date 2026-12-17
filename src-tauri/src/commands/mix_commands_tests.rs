use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use super::super::commit_rendered_and_update_playback;
use super::{clear_secondary_and_reset, commit_secondary_and_reset, swap_tracks_and_reset};
use crate::playback::PlaybackMode;
use crate::runtime::AppState;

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

#[test]
fn swap_tracks_and_reset_swaps_tracks_cancels_workers_and_resets_playback() -> Result<(), AppError>
{
    let (state, _drain) = AppState::new_for_test();
    let track_a = make_audio("deck_a", 48_000);
    let track_b = make_audio("deck_b", 24_000);
    let gen1 = state
        .lock_session()?
        .stage_pending_audio(Arc::clone(&track_a));
    let gen2 = state
        .lock_session()?
        .commit_trimmed_audio(gen1, Arc::clone(&track_a))?;
    commit_secondary_and_reset(&state, gen2, Arc::clone(&track_b))?;

    let (swapped_a, swapped_b) = swap_tracks_and_reset(&state)?;
    assert_eq!(swapped_a.file_name, "deck_b.wav");
    assert_eq!(swapped_b.file_name, "deck_a.wav");
    let pb = state.playback().get_state();
    assert!(!pb.playing);
    assert_eq!(pb.mode, PlaybackMode::Idle);
    Ok(())
}

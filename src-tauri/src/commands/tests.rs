use std::sync::Arc;
use std::sync::atomic::Ordering;

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use super::{
    commit_loaded_audio, commit_trimmed_audio_and_reset, validate_start_from_sec,
    verify_preview_generation,
};
use crate::playback::PlaybackMode;
use crate::runtime::AppState;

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
    commit_loaded_audio(&state, current_gen, make_audio(4800)).expect("current decode must commit");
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

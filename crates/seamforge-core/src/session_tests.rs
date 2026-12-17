use std::sync::Arc;

use super::*;

fn sample_audio(name: &str, sample_value: f32) -> Arc<AudioData> {
    Arc::new(AudioData {
        channels: vec![vec![sample_value; 4800]],
        sample_rate: 48_000,
        duration: 0.1,
        file_name: format!("{name}.wav"),
        file_path: format!("{name}.wav"),
        bit_depth: Some(16),
        format_label: "WAV".to_string(),
    })
}

fn sample_loop(sample_value: f32) -> Arc<RenderedLoop> {
    Arc::new(RenderedLoop {
        channels: vec![vec![sample_value; 2400]],
        sample_rate: 48_000,
        duration: 0.05,
        source_start_sec: 0.02,
        source_end_sec: 0.07,
        fade_samples: 0,
    })
}

#[test]
fn session_generation_rejects_stale_commits_after_trim_reload_or_clear() {
    let mut session = Session::new();
    assert_eq!(session.generation(), 0);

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
    assert!(!session.has_pending_audio());
    assert!(!session.has_rendered_loop());

    let (_, active_gen, render_seq1) = session.next_render_snapshot().expect("render snapshot");
    assert_eq!(active_gen, 2);
    assert_eq!(render_seq1, 1);

    let loop_a = sample_loop(0.25);
    session
        .commit_rendered_loop(active_gen, render_seq1, Arc::clone(&loop_a))
        .expect("matching generation and render_seq should commit rendered loop");
    assert!(session.has_rendered_loop());

    let track_b = sample_audio("track_b", 0.75);
    let gen3 = session
        .commit_pending_audio(gen2, Arc::clone(&track_b))
        .expect("second load should commit");
    assert_eq!(gen3, 3);
    let gen4 = session
        .commit_trimmed_audio(gen3, Arc::clone(&track_b))
        .expect("second trim should commit");
    assert_eq!(gen4, 4);

    let stale_render = session.commit_rendered_loop(active_gen, render_seq1, sample_loop(0.1));
    assert!(matches!(stale_render, Err(AppError::Cancelled)));
    assert!(!session.has_rendered_loop());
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

    let (_, _, render_seq2) = session.next_render_snapshot().expect("gen4 render");
    session.clear();
    assert_eq!(session.generation(), 5);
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
    let mut session = Session::new();
    let track = sample_audio("track_a", 0.4);
    let gen1 = session
        .commit_pending_audio(0, Arc::clone(&track))
        .expect("load track");
    let gen2 = session
        .commit_trimmed_audio(gen1, Arc::clone(&track))
        .expect("trim track");

    let (_, g_w1, seq_w1) = session.next_render_snapshot().expect("worker 1 snapshot");
    let (_, g_w2, seq_w2) = session.next_render_snapshot().expect("worker 2 snapshot");
    assert_eq!(g_w1, gen2);
    assert_eq!(g_w2, gen2);
    assert_eq!(seq_w1, 1);
    assert_eq!(seq_w2, 2);

    assert!(matches!(
        session.commit_rendered_loop(g_w1, seq_w1, sample_loop(0.1)),
        Err(AppError::Cancelled)
    ));
    assert!(!session.has_rendered_loop());

    session
        .commit_rendered_loop(g_w2, seq_w2, sample_loop(0.9))
        .expect("newest render_seq must commit");
    assert_eq!(
        session.rendered_loop().expect("rendered loop").channels[0][0],
        0.9
    );

    assert!(matches!(
        session.commit_rendered_loop(g_w1, seq_w1, sample_loop(0.2)),
        Err(AppError::Cancelled)
    ));
    assert_eq!(
        session.rendered_loop().expect("still newest").channels[0][0],
        0.9
    );
}

#[test]
fn staging_pending_audio_and_cancelling_trim_preserves_active_rendered_loop() {
    let mut session = Session::new();
    let track_a = sample_audio("track_a", 0.25);
    let gen1 = session
        .commit_pending_audio(0, Arc::clone(&track_a))
        .expect("stage track_a");
    let gen2 = session
        .commit_trimmed_audio(gen1, Arc::clone(&track_a))
        .expect("commit track_a");
    let (_, active_gen, seq) = session.next_render_snapshot().expect("render snapshot");
    session
        .commit_rendered_loop(active_gen, seq, sample_loop(0.25))
        .expect("commit loop_a");

    let track_b = sample_audio("track_b", 0.75);
    session
        .commit_pending_audio(gen2, Arc::clone(&track_b))
        .expect("stage track_b");
    assert!(session.has_rendered_loop());

    session.cancel_trim();
    assert!(!session.has_pending_audio());
    let preserved = session
        .rendered_loop()
        .expect("rendered loop for track_a must survive trim cancel");
    assert_eq!(preserved.channels[0][0], 0.25);
}

#[test]
fn export_context_preserves_consistent_pairing_and_requires_render() {
    let mut session = Session::new();
    assert!(matches!(
        session.export_context(),
        Err(AppError::NoAudioLoaded)
    ));

    let track = sample_audio("track_a", 0.5);
    let gen1 = session
        .commit_pending_audio(0, Arc::clone(&track))
        .expect("stage track");
    session
        .commit_trimmed_audio(gen1, Arc::clone(&track))
        .expect("commit track");
    assert!(matches!(
        session.export_context(),
        Err(AppError::NoLoopRendered)
    ));

    let (_, active_gen, seq) = session.next_render_snapshot().expect("snapshot");
    session
        .commit_rendered_loop(active_gen, seq, sample_loop(0.5))
        .expect("commit loop");
    let ctx = session.export_context().expect("consistent export context");
    assert_eq!(ctx.active_audio.file_name, "track_a.wav");
    assert_eq!(ctx.rendered_loop.channels[0][0], 0.5);
}

#[test]
fn trim_arc_and_summarize_reuses_source_arc_on_full_file_trim() {
    let source = sample_audio("full", 0.3);
    let (full_trimmed, full_summary) =
        crate::model::trim_arc_and_summarize(&source, 0.0, source.duration)
            .expect("full-file trim should succeed");
    assert!(
        Arc::ptr_eq(&source, &full_trimmed),
        "full-file trim must reuse source Arc without cloning channel buffers"
    );
    assert!((full_summary.duration - source.duration).abs() < 1e-9);

    let (clamped_full, _) = crate::model::trim_arc_and_summarize(&source, -1.0, 99.0)
        .expect("out-of-range full clamp should still reuse Arc");
    assert!(Arc::ptr_eq(&source, &clamped_full));

    let (partial_trimmed, partial_summary) =
        crate::model::trim_arc_and_summarize(&source, 0.02, 0.08)
            .expect("partial trim should succeed");
    assert!(!Arc::ptr_eq(&source, &partial_trimmed));
    assert!((partial_summary.duration - 0.06).abs() < 1e-6);
    assert_eq!(partial_trimmed.frame_count(), 2880);
}

#[test]
fn session_memory_stats_tracks_pending_active_and_rendered_bytes() {
    let mut session = Session::new();
    assert_eq!(session.memory_stats(), SessionMemoryStats::default());

    let track = sample_audio("track", 0.25);
    let expected_track_bytes = 4800 * std::mem::size_of::<f32>();
    let gen1 = session.stage_pending_audio(Arc::clone(&track));
    assert_eq!(
        session.memory_stats(),
        SessionMemoryStats {
            pending_pcm_bytes: expected_track_bytes,
            active_pcm_bytes: 0,
            secondary_pcm_bytes: 0,
            rendered_pcm_bytes: 0,
        }
    );

    let (trimmed, _) =
        crate::model::trim_arc_and_summarize(&track, 0.0, track.duration).expect("full-file trim");
    session
        .commit_trimmed_audio(gen1, trimmed)
        .expect("commit trim");
    assert_eq!(
        session.memory_stats(),
        SessionMemoryStats {
            pending_pcm_bytes: 0,
            active_pcm_bytes: expected_track_bytes,
            secondary_pcm_bytes: 0,
            rendered_pcm_bytes: 0,
        }
    );

    let (_, active_gen, seq) = session.next_render_snapshot().expect("render snapshot");
    session
        .commit_rendered_loop(active_gen, seq, sample_loop(0.25))
        .expect("commit loop");
    assert_eq!(
        session.memory_stats(),
        SessionMemoryStats {
            pending_pcm_bytes: 0,
            active_pcm_bytes: expected_track_bytes,
            secondary_pcm_bytes: 0,
            rendered_pcm_bytes: 2400 * std::mem::size_of::<f32>(),
        }
    );

    session.clear();
    assert_eq!(session.memory_stats(), SessionMemoryStats::default());
}

#[test]
fn trim_arc_and_summarize_sanitizes_dirty_samples_and_non_finite_duration() {
    let dirty_samples = Arc::new(AudioData {
        channels: vec![vec![0.25, f32::NAN, f32::INFINITY, f32::NEG_INFINITY]],
        sample_rate: 4_000,
        duration: 0.001,
        file_name: "dirty.wav".to_string(),
        file_path: "dirty.wav".to_string(),
        bit_depth: Some(16),
        format_label: "WAV".to_string(),
    });
    let (cleaned, cleaned_summary) =
        crate::model::trim_arc_and_summarize(&dirty_samples, 0.0, 0.001)
            .expect("dirty full-file trim must sanitize");
    assert!(
        !Arc::ptr_eq(&dirty_samples, &cleaned),
        "dirty samples must not take the zero-copy Arc::clone path"
    );
    assert_eq!(cleaned.channels[0], vec![0.25, 0.0, 0.0, 0.0]);
    assert!((cleaned_summary.duration - 0.001).abs() < 1e-12);

    let nan_duration = Arc::new(AudioData {
        channels: vec![vec![0.1; 4_000]],
        sample_rate: 4_000,
        duration: f64::NAN,
        file_name: "nan_dur.wav".to_string(),
        file_path: "nan_dur.wav".to_string(),
        bit_depth: Some(16),
        format_label: "WAV".to_string(),
    });
    let (fixed_dur, fixed_summary) = crate::model::trim_arc_and_summarize(&nan_duration, 0.0, 1.0)
        .expect("NaN duration full-file trim must recompute duration");
    assert!(
        !Arc::ptr_eq(&nan_duration, &fixed_dur),
        "non-finite duration must not take the zero-copy Arc::clone path"
    );
    assert!(fixed_dur.duration.is_finite());
    assert!((fixed_dur.duration - 1.0).abs() < 1e-12);
    assert!((fixed_summary.duration - 1.0).abs() < 1e-12);
}

#[test]
fn secondary_audio_dual_snapshots_generation_invalidation_and_memory_stats() {
    let mut session = Session::new();
    let expected_bytes = 4800 * std::mem::size_of::<f32>();

    assert!(!session.has_secondary_audio());
    assert!(matches!(
        session.secondary_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));
    assert!(matches!(
        session.dual_audio_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));
    assert!(matches!(
        session.next_dual_render_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));

    // Load Track A only -> dual snapshots must still return NoAudioLoaded.
    let track_a = sample_audio("track_a", 0.2);
    let gen1 = session.stage_pending_audio(Arc::clone(&track_a));
    let gen2 = session
        .commit_trimmed_audio(gen1, Arc::clone(&track_a))
        .expect("commit track A");
    assert!(matches!(
        session.dual_audio_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));
    assert!(matches!(
        session.next_dual_render_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));

    // Commit a rendered loop on Track A, then commit Track B -> must clear rendered_loop and advance generation.
    let (_, active_gen, seq1) = session.next_render_snapshot().expect("track A render");
    session
        .commit_rendered_loop(active_gen, seq1, sample_loop(0.2))
        .expect("commit track A loop");
    assert!(session.has_rendered_loop());

    let track_b = sample_audio("track_b", 0.8);
    assert!(matches!(
        session.commit_secondary_audio(gen1, Arc::clone(&track_b)),
        Err(AppError::Cancelled)
    ));
    let gen3 = session
        .commit_secondary_audio(gen2, Arc::clone(&track_b))
        .expect("commit track B");
    assert_eq!(gen3, gen2 + 1);
    assert!(session.has_secondary_audio());
    assert!(!session.has_rendered_loop());
    assert!(matches!(
        session.commit_rendered_loop(active_gen, seq1, sample_loop(0.2)),
        Err(AppError::Cancelled)
    ));

    let (sec_audio, sec_gen) = session.secondary_snapshot().expect("secondary snapshot");
    assert!(Arc::ptr_eq(&sec_audio, &track_b));
    assert_eq!(sec_gen, gen3);

    let (dual_a, dual_b, dual_gen) = session.dual_audio_snapshot().expect("dual snapshot");
    assert!(Arc::ptr_eq(&dual_a, &track_a));
    assert!(Arc::ptr_eq(&dual_b, &track_b));
    assert_eq!(dual_gen, gen3);

    assert_eq!(
        session.memory_stats(),
        SessionMemoryStats {
            pending_pcm_bytes: 0,
            active_pcm_bytes: expected_bytes,
            secondary_pcm_bytes: expected_bytes,
            rendered_pcm_bytes: 0,
        }
    );

    // Dual render snapshots advance render_seq and reject out-of-order commits.
    let (ra1, rb1, rg1, rseq1) = session
        .next_dual_render_snapshot()
        .expect("first dual render snapshot");
    let (_, _, rg2, rseq2) = session
        .next_dual_render_snapshot()
        .expect("second dual render snapshot");
    assert!(Arc::ptr_eq(&ra1, &track_a));
    assert!(Arc::ptr_eq(&rb1, &track_b));
    assert_eq!(rg1, gen3);
    assert_eq!(rg2, gen3);
    assert_eq!(rseq2, rseq1 + 1);

    assert!(matches!(
        session.commit_rendered_loop(rg1, rseq1, sample_loop(0.3)),
        Err(AppError::Cancelled)
    ));
    session
        .commit_rendered_loop(rg2, rseq2, sample_loop(0.6))
        .expect("newest dual render_seq commits");
    assert!(session.has_rendered_loop());

    // clear_secondary clears Track B + rendered_loop, advances generation, preserves Track A.
    session.clear_secondary();
    assert!(!session.has_secondary_audio());
    assert!(session.has_active_audio());
    assert!(!session.has_rendered_loop());
    assert_eq!(session.generation(), gen3 + 1);
    assert!(matches!(
        session.commit_rendered_loop(rg2, rseq2, sample_loop(0.6)),
        Err(AppError::Cancelled)
    ));
    assert!(matches!(
        session.dual_audio_snapshot(),
        Err(AppError::NoAudioLoaded)
    ));
    assert_eq!(session.memory_stats().secondary_pcm_bytes, 0);
    assert_eq!(session.memory_stats().active_pcm_bytes, expected_bytes);

    // stage_secondary_audio unconditionally stages Track B and clear() wipes everything.
    let track_b2 = sample_audio("track_b2", 0.5);
    let gen5 = session.stage_secondary_audio(Arc::clone(&track_b2));
    assert_eq!(gen5, gen3 + 2);
    assert!(session.has_secondary_audio());
    assert_eq!(session.memory_stats().secondary_pcm_bytes, expected_bytes);

    session.clear();
    assert!(!session.has_active_audio());
    assert!(!session.has_secondary_audio());
    assert!(!session.has_rendered_loop());
    assert_eq!(session.memory_stats(), SessionMemoryStats::default());
}

#[test]
fn swap_tracks_exchanges_a_and_b_in_place_and_advances_generation() -> Result<(), AppError> {
    let mut session = Session::new();
    assert!(matches!(
        session.swap_tracks(),
        Err(AppError::NoAudioLoaded)
    ));

    let track_a = sample_audio("track_a", 0.25);
    let track_b = sample_audio("track_b", 0.75);
    let gen1 = session.stage_pending_audio(Arc::clone(&track_a));
    session.commit_trimmed_audio(gen1, Arc::clone(&track_a))?;
    assert!(matches!(
        session.swap_tracks(),
        Err(AppError::NoAudioLoaded)
    ));

    let gen_before = session.stage_secondary_audio(Arc::clone(&track_b));
    let (new_a, new_b) = session.swap_tracks()?;
    assert!(Arc::ptr_eq(&new_a, &track_b));
    assert!(Arc::ptr_eq(&new_b, &track_a));
    assert_eq!(session.generation(), gen_before + 1);
    assert!(!session.has_rendered_loop());

    let (snap_a, snap_b, _) = session.dual_audio_snapshot()?;
    assert!(Arc::ptr_eq(&snap_a, &track_b));
    assert!(Arc::ptr_eq(&snap_b, &track_a));
    Ok(())
}

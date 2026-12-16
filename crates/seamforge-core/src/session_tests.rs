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

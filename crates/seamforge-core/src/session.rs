use std::sync::Arc;

use crate::dsp::{
    CrossfadeCurve, RenderedLoop, SeamPreviewData, compute_seam_preview, snap_to_zero_crossing,
};
use crate::error::AppError;
use crate::model::AudioData;

/// Consistent `(active_audio, rendered_loop)` snapshot captured atomically for WAV export.
pub struct ExportContext {
    pub active_audio: Option<Arc<AudioData>>,
    pub rendered_loop: Arc<RenderedLoop>,
}

/// Platform-independent editing session shared by desktop (`src-tauri`) and WebAssembly (`src-wasm`).
///
/// Guards the invariants between `pending_audio`, `active_audio`, `rendered_loop`, `generation`,
/// and `render_seq`:
/// - Staging a new file in `pending_audio` leaves `active_audio` and `rendered_loop` intact so
///   cancelling the trim modal keeps the active track immediately playable and exportable.
/// - Committing a trim replaces `active_audio`, clears `pending_audio` and `rendered_loop`, and
///   advances `generation` so any in-flight worker from the prior audio is rejected.
/// - Out-of-order loop renders within the same `generation` are rejected via `render_seq`.
#[derive(Default)]
pub struct Session {
    pending_audio: Option<Arc<AudioData>>,
    active_audio: Option<Arc<AudioData>>,
    rendered_loop: Option<Arc<RenderedLoop>>,
    generation: u64,
    render_seq: u64,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn has_pending_audio(&self) -> bool {
        self.pending_audio.is_some()
    }

    pub fn has_active_audio(&self) -> bool {
        self.active_audio.is_some()
    }

    pub fn has_rendered_loop(&self) -> bool {
        self.rendered_loop.is_some()
    }

    pub fn trim_source(&self) -> Result<(Arc<AudioData>, u64), AppError> {
        let source = self
            .pending_audio
            .as_ref()
            .or(self.active_audio.as_ref())
            .map(Arc::clone)
            .ok_or(AppError::NoPendingAudio)?;
        Ok((source, self.generation))
    }

    pub fn active_snapshot(&self) -> Result<(Arc<AudioData>, u64), AppError> {
        let audio = self
            .active_audio
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)?;
        Ok((audio, self.generation))
    }

    pub fn next_render_snapshot(&mut self) -> Result<(Arc<AudioData>, u64, u64), AppError> {
        let audio = self
            .active_audio
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)?;
        self.render_seq = self.render_seq.wrapping_add(1);
        Ok((audio, self.generation, self.render_seq))
    }

    pub fn snap_source(&self) -> Result<Arc<AudioData>, AppError> {
        self.active_audio
            .as_ref()
            .or(self.pending_audio.as_ref())
            .map(Arc::clone)
            .ok_or(AppError::NoAudioLoaded)
    }

    pub fn rendered_loop(&self) -> Result<Arc<RenderedLoop>, AppError> {
        self.rendered_loop
            .as_ref()
            .map(Arc::clone)
            .ok_or(AppError::NoLoopRendered)
    }

    /// Returns a consistent `(active_audio, rendered_loop)` pair for WAV export.
    pub fn export_context(&self) -> Result<ExportContext, AppError> {
        match (&self.active_audio, &self.rendered_loop) {
            (Some(active), Some(rendered)) => Ok(ExportContext {
                active_audio: Some(Arc::clone(active)),
                rendered_loop: Arc::clone(rendered),
            }),
            (None, Some(rendered)) => Ok(ExportContext {
                active_audio: None,
                rendered_loop: Arc::clone(rendered),
            }),
            (Some(_), None) => Err(AppError::NoLoopRendered),
            (None, None) => Err(AppError::NoAudioLoaded),
        }
    }

    /// Commits a decoded file into `pending_audio` if `generation` has not moved since decoding began.
    pub fn commit_pending_audio(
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

    /// Unconditionally stages a decoded file into `pending_audio` (synchronous single-threaded callers).
    pub fn stage_pending_audio(&mut self, decoded: Arc<AudioData>) -> u64 {
        self.pending_audio = Some(decoded);
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn commit_trimmed_audio(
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

    pub fn commit_rendered_loop(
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

    pub fn verify_generation(&self, expected_gen: u64) -> Result<(), AppError> {
        if self.generation != expected_gen {
            return Err(AppError::Cancelled);
        }
        Ok(())
    }

    pub fn cancel_trim(&mut self) {
        self.pending_audio = None;
    }

    pub fn clear(&mut self) {
        self.pending_audio = None;
        self.active_audio = None;
        self.rendered_loop = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn snap_boundary(&self, time_sec: f64, is_end: bool) -> Result<f64, AppError> {
        let audio = self.snap_source()?;
        snap_audio_to_zero_crossing(&audio, time_sec, is_end)
    }

    pub fn preview_seam(
        &self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve: CrossfadeCurve,
    ) -> Result<SeamPreviewData, AppError> {
        let audio = self.active_audio.as_ref().ok_or(AppError::NoAudioLoaded)?;
        compute_seam_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
    }
}

/// Shared zero-crossing snap + `[min_val, duration]` boundary clamp used by desktop and WASM.
pub fn snap_audio_to_zero_crossing(
    audio: &AudioData,
    time_sec: f64,
    is_end: bool,
) -> Result<f64, AppError> {
    if !time_sec.is_finite() {
        return Err(AppError::InvalidRange(
            "Snap position must be a finite number".to_string(),
        ));
    }
    let snapped = snap_to_zero_crossing(&audio.channels, audio.sample_rate, time_sec);
    let min_val = if is_end {
        1.0 / audio.sample_rate.max(1) as f64
    } else {
        0.0
    };
    Ok(snapped.clamp(min_val, audio.duration))
}

#[cfg(test)]
mod tests {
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
        assert!(ctx.active_audio.is_some());
        assert_eq!(ctx.rendered_loop.channels[0][0], 0.5);
    }
}

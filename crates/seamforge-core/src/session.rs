use std::sync::Arc;

use crate::dsp::{
    CrossfadeCurve, RenderedLoop, SeamPreviewData, compute_seam_preview, snap_to_zero_crossing,
};
use crate::error::AppError;
use crate::model::{AudioData, validate_uniform_channels};

/// Consistent `(active_audio, rendered_loop)` snapshot captured atomically for WAV export.
pub struct ExportContext {
    pub active_audio: Arc<AudioData>,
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
        let active = self.active_audio.as_ref().ok_or(AppError::NoAudioLoaded)?;
        let rendered = self
            .rendered_loop
            .as_ref()
            .ok_or(AppError::NoLoopRendered)?;
        Ok(ExportContext {
            active_audio: Arc::clone(active),
            rendered_loop: Arc::clone(rendered),
        })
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
    let frame_count = validate_uniform_channels(&audio.channels)?;
    let snapped = snap_to_zero_crossing(&audio.channels, audio.sample_rate, time_sec);
    let max_dur = if audio.duration.is_finite() && audio.duration >= 0.0 {
        audio.duration
    } else {
        frame_count as f64 / audio.sample_rate.max(1) as f64
    };
    let min_val = if is_end {
        (1.0 / audio.sample_rate.max(1) as f64).min(max_dur)
    } else {
        0.0
    };
    Ok(snapped.clamp(min_val, max_dur))
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

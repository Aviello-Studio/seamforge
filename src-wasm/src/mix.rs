use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use serde::de::{DeserializeOwned, IntoDeserializer};

use seamforge_core::audio_io::{ExportMode, ExportResult, WavFormat, export_loop_bytes};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisResult, CrossfadeCurve, FullLoopConfig, FullLoopRenderParams,
    FullTrackLoopResult, MashupAnalysisResult, MashupConfig, MashupPreviewData, MashupRenderParams,
    ProgressCallback, SeamPreviewData, TransitionAnalysisResult, TransitionConfig,
    TransitionPreviewData, TransitionRenderParams, analyze_mashup as core_analyze_mashup,
    analyze_transition as core_analyze_transition, compute_full_loop_preview,
    find_full_track_loops, find_musical_loops_with_config, render_full_track_loop, render_mashup,
    render_transition,
};
use seamforge_core::error::AppError;
use seamforge_core::model::{AudioSummary, DEFAULT_WAVEFORM_BUCKETS, trim_arc_and_summarize};

use crate::SeamForgeEngine;
use crate::upload::{
    PcmTrackMeta, PendingPcmUpload, begin_upload_slot, build_audio_from_planar, finish_upload_slot,
    push_upload_chunk,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EngineMemoryStats {
    pub(crate) pending_pcm_bytes: usize,
    pub(crate) active_pcm_bytes: usize,
    pub(crate) secondary_pcm_bytes: usize,
    pub(crate) rendered_pcm_bytes: usize,
    pub(crate) export_bytes: usize,
}

pub(crate) fn parse_enum_str<T: DeserializeOwned>(raw: &str, label: &str) -> Result<T, AppError> {
    let deserializer: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
        raw.into_deserializer();
    T::deserialize(deserializer)
        .map_err(|_| AppError::InvalidRange(format!("Unsupported {label}: {raw}")))
}

fn parse_optional_json<T: DeserializeOwned + Default>(
    raw: Option<&str>,
    label: &str,
) -> Result<T, AppError> {
    match raw {
        Some(text) if !text.is_empty() => serde_json::from_str(text)
            .map_err(|e| AppError::InvalidRange(format!("Invalid {label}: {e}"))),
        _ => Ok(T::default()),
    }
}

fn parse_required_json<T: DeserializeOwned>(raw: &str, label: &str) -> Result<T, AppError> {
    serde_json::from_str(raw).map_err(|e| AppError::InvalidRange(format!("Invalid {label}: {e}")))
}

impl SeamForgeEngine {
    pub(crate) fn load_pcm_inner(
        &mut self,
        planar_samples: &[f32],
        num_channels: usize,
        sample_rate: u32,
        meta: PcmTrackMeta,
    ) -> Result<AudioSummary, AppError> {
        let data = build_audio_from_planar(planar_samples, num_channels, sample_rate, meta)?;
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_pending_audio(data);
        self.pending_upload = None;
        self.pending_export_files = Vec::new();
        Ok(summary)
    }

    pub(crate) fn load_secondary_pcm_inner(
        &mut self,
        planar_samples: &[f32],
        num_channels: usize,
        sample_rate: u32,
        meta: PcmTrackMeta,
    ) -> Result<AudioSummary, AppError> {
        let data = build_audio_from_planar(planar_samples, num_channels, sample_rate, meta)?;
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_secondary_audio(data);
        self.secondary_upload = None;
        self.pending_export_files = Vec::new();
        Ok(summary)
    }

    pub(crate) fn begin_pcm_load_inner(
        &mut self,
        num_channels: usize,
        total_frames: usize,
        sample_rate: u32,
        meta: PcmTrackMeta,
    ) -> Result<(), AppError> {
        begin_upload_slot(
            &mut self.pending_upload,
            num_channels,
            total_frames,
            sample_rate,
            meta,
        )
    }

    pub(crate) fn push_pcm_channel_chunk_inner(
        &mut self,
        channel_idx: usize,
        chunk: &[f32],
    ) -> Result<(), AppError> {
        push_upload_chunk(&mut self.pending_upload, channel_idx, chunk)
    }

    pub(crate) fn finish_pcm_load_inner(&mut self) -> Result<AudioSummary, AppError> {
        let data = finish_upload_slot(&mut self.pending_upload)?;
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_pending_audio(data);
        self.pending_export_files = Vec::new();
        Ok(summary)
    }

    pub(crate) fn begin_secondary_pcm_load_inner(
        &mut self,
        num_channels: usize,
        total_frames: usize,
        sample_rate: u32,
        meta: PcmTrackMeta,
    ) -> Result<(), AppError> {
        begin_upload_slot(
            &mut self.secondary_upload,
            num_channels,
            total_frames,
            sample_rate,
            meta,
        )
    }

    pub(crate) fn push_secondary_pcm_channel_chunk_inner(
        &mut self,
        channel_idx: usize,
        chunk: &[f32],
    ) -> Result<(), AppError> {
        push_upload_chunk(&mut self.secondary_upload, channel_idx, chunk)
    }

    pub(crate) fn finish_secondary_pcm_load_inner(&mut self) -> Result<AudioSummary, AppError> {
        let data = finish_upload_slot(&mut self.secondary_upload)?;
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_secondary_audio(data);
        self.pending_export_files = Vec::new();
        Ok(summary)
    }

    pub(crate) fn apply_trim_inner(
        &mut self,
        start_sec: f64,
        end_sec: f64,
    ) -> Result<AudioSummary, AppError> {
        let (source, expected_gen) = self.session.trim_source()?;
        let (trimmed, summary) = trim_arc_and_summarize(&source, start_sec, end_sec)?;
        self.session.commit_trimmed_audio(expected_gen, trimmed)?;
        self.pending_upload = None;
        self.pending_export_files = Vec::new();
        Ok(summary)
    }

    pub(crate) fn analyze_loops_inner(
        &self,
        config_json: Option<&str>,
        on_progress: &dyn ProgressCallback,
    ) -> Result<AnalysisResult, AppError> {
        let (audio, _) = self.session.active_snapshot()?;
        let config: AnalysisConfig = parse_optional_json(config_json, "analysis config")?;
        let cancel = AtomicBool::new(false);
        find_musical_loops_with_config(&audio, &config, &cancel, on_progress)
    }

    pub(crate) fn analyze_full_track_loop_inner(
        &self,
        config_json: Option<&str>,
        on_progress: &dyn ProgressCallback,
    ) -> Result<FullTrackLoopResult, AppError> {
        let (audio, _) = self.session.active_snapshot()?;
        let config: FullLoopConfig = parse_optional_json(config_json, "full-loop config")?;
        let cancel = AtomicBool::new(false);
        find_full_track_loops(&audio, &config, &cancel, on_progress)
    }

    pub(crate) fn update_full_loop_params_inner(
        &mut self,
        params_json: &str,
    ) -> Result<SeamPreviewData, AppError> {
        let (audio, expected_gen, expected_seq) = self.session.next_render_snapshot()?;
        let params: FullLoopRenderParams = parse_required_json(params_json, "full-loop params")?;
        let cancel = AtomicBool::new(false);
        let (rendered, preview) =
            render_full_track_loop(&audio.channels, audio.sample_rate, &params, &cancel)?;
        self.session
            .commit_rendered_loop(expected_gen, expected_seq, Arc::new(rendered))?;
        Ok(preview)
    }

    pub(crate) fn preview_full_loop_params_inner(
        &self,
        params_json: &str,
    ) -> Result<SeamPreviewData, AppError> {
        let (audio, _) = self.session.active_snapshot()?;
        let params: FullLoopRenderParams = parse_required_json(params_json, "full-loop params")?;
        let cancel = AtomicBool::new(false);
        compute_full_loop_preview(&audio.channels, audio.sample_rate, &params, &cancel)
    }

    pub(crate) fn analyze_transition_inner(
        &self,
        config_json: Option<&str>,
        on_progress: &dyn ProgressCallback,
    ) -> Result<TransitionAnalysisResult, AppError> {
        let (track_a, track_b, _) = self.session.dual_audio_snapshot()?;
        let config: TransitionConfig = parse_optional_json(config_json, "transition config")?;
        let cancel = AtomicBool::new(false);
        core_analyze_transition(&track_a, &track_b, &config, &cancel, on_progress)
    }

    pub(crate) fn render_transition_mix_inner(
        &mut self,
        params_json: &str,
    ) -> Result<TransitionPreviewData, AppError> {
        let (track_a, track_b, expected_gen, expected_seq) =
            self.session.next_dual_render_snapshot()?;
        let params: TransitionRenderParams =
            parse_required_json(params_json, "transition render params")?;
        let cancel = AtomicBool::new(false);
        let (rendered, preview) = render_transition(&track_a, &track_b, &params, &cancel)?;
        self.session
            .commit_rendered_loop(expected_gen, expected_seq, Arc::new(rendered))?;
        Ok(preview)
    }

    pub(crate) fn analyze_mashup_inner(
        &self,
        config_json: Option<&str>,
        on_progress: &dyn ProgressCallback,
    ) -> Result<MashupAnalysisResult, AppError> {
        let (track_a, track_b, _) = self.session.dual_audio_snapshot()?;
        let config: MashupConfig = parse_optional_json(config_json, "mashup config")?;
        let cancel = AtomicBool::new(false);
        core_analyze_mashup(&track_a, &track_b, &config, &cancel, on_progress)
    }

    pub(crate) fn render_mashup_mix_inner(
        &mut self,
        params_json: &str,
    ) -> Result<MashupPreviewData, AppError> {
        let (track_a, track_b, expected_gen, expected_seq) =
            self.session.next_dual_render_snapshot()?;
        let params: MashupRenderParams = parse_required_json(params_json, "mashup render params")?;
        let cancel = AtomicBool::new(false);
        let (rendered, preview) = render_mashup(&track_a, &track_b, &params, &cancel)?;
        self.session
            .commit_rendered_loop(expected_gen, expected_seq, Arc::new(rendered))?;
        Ok(preview)
    }

    pub(crate) fn update_loop_params_inner(
        &mut self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<SeamPreviewData, AppError> {
        let (audio, expected_gen, expected_seq) = self.session.next_render_snapshot()?;
        let curve = parse_enum_str::<CrossfadeCurve>(curve_str, "crossfade curve")?;
        let (rendered, preview) =
            audio.render_loop_and_preview(start_sec, end_sec, crossfade_ms, curve)?;
        self.session
            .commit_rendered_loop(expected_gen, expected_seq, Arc::new(rendered))?;
        Ok(preview)
    }

    pub(crate) fn preview_seam_params_inner(
        &self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<SeamPreviewData, AppError> {
        let curve = parse_enum_str::<CrossfadeCurve>(curve_str, "crossfade curve")?;
        self.session
            .preview_seam(start_sec, end_sec, crossfade_ms, curve)
    }

    pub(crate) fn export_loop_inner(
        &mut self,
        output_name: &str,
        format_str: &str,
        mode_str: &str,
    ) -> Result<ExportResult, AppError> {
        let format = parse_enum_str::<WavFormat>(format_str, "WAV format")?;
        let mode = parse_enum_str::<ExportMode>(mode_str, "export mode")?;
        let ctx = self.session.export_context()?;
        let (result, payloads) = export_loop_bytes(
            output_name,
            Some(&ctx.active_audio),
            &ctx.rendered_loop,
            format,
            mode,
        )?;
        self.pending_export_files = payloads.into_iter().map(Some).collect();
        Ok(result)
    }

    pub(crate) fn take_exported_file_inner(&mut self, idx: usize) -> Result<Vec<u8>, AppError> {
        let bytes = {
            let slot = self.pending_export_files.get_mut(idx).ok_or_else(|| {
                AppError::InvalidRange("Exported file index out of bounds".to_string())
            })?;
            slot.take()
                .ok_or_else(|| AppError::InvalidRange("Exported file already taken".to_string()))?
        };
        if self.pending_export_files.iter().all(Option::is_none) {
            self.pending_export_files = Vec::new();
        }
        Ok(bytes)
    }

    pub(crate) fn memory_stats_inner(&self) -> EngineMemoryStats {
        let session_stats = self.session.memory_stats();
        let upload_bytes = self
            .pending_upload
            .as_ref()
            .map_or(0, PendingPcmUpload::byte_capacity);
        let secondary_upload_bytes = self
            .secondary_upload
            .as_ref()
            .map_or(0, PendingPcmUpload::byte_capacity);
        let export_bytes: usize = self
            .pending_export_files
            .iter()
            .map(|slot| slot.as_ref().map_or(0, Vec::len))
            .sum();
        EngineMemoryStats {
            pending_pcm_bytes: session_stats.pending_pcm_bytes.saturating_add(upload_bytes),
            active_pcm_bytes: session_stats.active_pcm_bytes,
            secondary_pcm_bytes: session_stats
                .secondary_pcm_bytes
                .saturating_add(secondary_upload_bytes),
            rendered_pcm_bytes: session_stats.rendered_pcm_bytes,
            export_bytes,
        }
    }
}

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use serde::de::{DeserializeOwned, IntoDeserializer};
use wasm_bindgen::prelude::*;

use seamforge_core::audio_io::{
    ExportMode, ExportResult, WavFormat, export_loop_bytes, export_wav_bytes,
};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisResult, CrossfadeCurve, ProgressCallback, SeamPreviewData,
    find_musical_loops_with_config,
};
use seamforge_core::error::AppError;
use seamforge_core::model::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, trim_and_summarize,
};
use seamforge_core::session::Session;

#[cfg(target_arch = "wasm32")]
fn to_js_err(err: AppError) -> JsValue {
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str("kind"),
        &JsValue::from_str(err.kind()),
    );
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str("message"),
        &JsValue::from_str(&err.to_string()),
    );
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
fn to_js_err(_err: AppError) -> JsValue {
    JsValue::NULL
}

fn to_json<T: Serialize>(val: &T) -> Result<String, JsValue> {
    serde_json::to_string(val).map_err(|e| to_js_err(AppError::Internal(e.to_string())))
}

fn parse_enum_str<T: DeserializeOwned>(raw: &str, label: &str) -> Result<T, AppError> {
    let deserializer: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
        raw.into_deserializer();
    T::deserialize(deserializer)
        .map_err(|_| AppError::InvalidRange(format!("Unsupported {label}: {raw}")))
}

#[wasm_bindgen]
#[derive(Default)]
pub struct SeamForgeEngine {
    session: Session,
    pending_export_files: Vec<Option<Vec<u8>>>,
}

struct PcmTrackMeta {
    file_name: String,
    file_path: String,
    format_label: String,
    bit_depth: Option<u32>,
}

impl SeamForgeEngine {
    fn load_pcm_inner(
        &mut self,
        planar_samples: &[f32],
        num_channels: usize,
        sample_rate: u32,
        meta: PcmTrackMeta,
    ) -> Result<AudioSummary, AppError> {
        if num_channels == 0 || sample_rate == 0 || planar_samples.is_empty() {
            return Err(AppError::Decode("Empty audio buffer".to_string()));
        }
        if !planar_samples.len().is_multiple_of(num_channels) {
            return Err(AppError::Decode(
                "Channel buffer length is not aligned".to_string(),
            ));
        }

        let frames_per_channel = planar_samples.len() / num_channels;
        let channels: Vec<Vec<f32>> = planar_samples
            .chunks_exact(frames_per_channel)
            .map(<[f32]>::to_vec)
            .collect();

        let data = Arc::new(AudioData::from_planar(
            channels,
            sample_rate,
            meta.file_name,
            meta.file_path,
            meta.format_label,
            meta.bit_depth,
        )?);
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_pending_audio(data);
        self.pending_export_files.clear();
        Ok(summary)
    }

    fn apply_trim_inner(&mut self, start_sec: f64, end_sec: f64) -> Result<AudioSummary, AppError> {
        let (source, expected_gen) = self.session.trim_source()?;
        let (trimmed, summary) = trim_and_summarize(&source, start_sec, end_sec)?;
        self.session
            .commit_trimmed_audio(expected_gen, Arc::new(trimmed))?;
        self.pending_export_files.clear();
        Ok(summary)
    }

    fn analyze_loops_inner(
        &self,
        config_json: Option<&str>,
        on_progress: &dyn ProgressCallback,
    ) -> Result<AnalysisResult, AppError> {
        let (audio, _) = self.session.active_snapshot()?;
        let config: AnalysisConfig = match config_json {
            Some(raw) if !raw.is_empty() => serde_json::from_str(raw)
                .map_err(|e| AppError::InvalidRange(format!("Invalid analysis config: {e}")))?,
            _ => AnalysisConfig::default(),
        };
        let cancel = AtomicBool::new(false);
        find_musical_loops_with_config(&audio, &config, &cancel, on_progress)
    }

    fn update_loop_params_inner(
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

    fn preview_seam_params_inner(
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

    fn export_loop_inner(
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

    fn take_exported_file_inner(&mut self, idx: usize) -> Result<Vec<u8>, AppError> {
        let slot = self.pending_export_files.get_mut(idx).ok_or_else(|| {
            AppError::InvalidRange("Exported file index out of bounds".to_string())
        })?;
        slot.take()
            .ok_or_else(|| AppError::InvalidRange("Exported file already taken".to_string()))
    }
}

#[wasm_bindgen]
impl SeamForgeEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    // Preserves the 7-parameter Web Worker WASM constructor/loader ABI used by seamforge-web.
    #[allow(clippy::too_many_arguments)]
    pub fn load_pcm(
        &mut self,
        planar_samples: &[f32],
        num_channels: usize,
        sample_rate: u32,
        file_name: String,
        file_path: String,
        format_label: String,
        bit_depth: Option<u32>,
    ) -> Result<String, JsValue> {
        let summary = self
            .load_pcm_inner(
                planar_samples,
                num_channels,
                sample_rate,
                PcmTrackMeta {
                    file_name,
                    file_path,
                    format_label,
                    bit_depth,
                },
            )
            .map_err(to_js_err)?;
        to_json(&summary)
    }

    pub fn apply_trim(&mut self, start_sec: f64, end_sec: f64) -> Result<String, JsValue> {
        let summary = self
            .apply_trim_inner(start_sec, end_sec)
            .map_err(to_js_err)?;
        to_json(&summary)
    }

    pub fn cancel_trim(&mut self) {
        self.session.cancel_trim();
    }

    pub fn clear_audio(&mut self) {
        self.session.clear();
        self.pending_export_files.clear();
    }

    pub fn analyze_loops(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        #[cfg(target_arch = "wasm32")]
        let result = self
            .analyze_loops_inner(config_json.as_deref(), &|progress, stage| {
                let _ = on_progress.call2(
                    &JsValue::NULL,
                    &JsValue::from_f64(progress as f64),
                    &JsValue::from_str(stage.as_key()),
                );
            })
            .map_err(to_js_err)?;
        #[cfg(not(target_arch = "wasm32"))]
        let result = {
            let _ = on_progress;
            self.analyze_loops_inner(config_json.as_deref(), &|_, _| {})
                .map_err(to_js_err)?
        };
        to_json(&result)
    }

    pub fn update_loop_params(
        &mut self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<String, JsValue> {
        let preview = self
            .update_loop_params_inner(start_sec, end_sec, crossfade_ms, curve_str)
            .map_err(to_js_err)?;
        to_json(&preview)
    }

    pub fn preview_seam_params(
        &self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<String, JsValue> {
        let preview = self
            .preview_seam_params_inner(start_sec, end_sec, crossfade_ms, curve_str)
            .map_err(to_js_err)?;
        to_json(&preview)
    }

    pub fn get_rendered_loop_meta(&self) -> Result<String, JsValue> {
        let rendered = self.session.rendered_loop().map_err(to_js_err)?;
        to_json(&rendered.meta())
    }

    pub fn get_rendered_loop_channel(
        &self,
        channel_idx: usize,
    ) -> Result<js_sys::Float32Array, JsValue> {
        let rendered = self.session.rendered_loop().map_err(to_js_err)?;
        let ch = rendered.channels.get(channel_idx).ok_or_else(|| {
            to_js_err(AppError::InvalidRange(
                "Channel index out of bounds".to_string(),
            ))
        })?;
        Ok(js_sys::Float32Array::from(ch.as_slice()))
    }

    pub fn snap_to_zero_crossing(&self, time_sec: f64, is_end: bool) -> Result<f64, JsValue> {
        self.session
            .snap_boundary(time_sec, is_end)
            .map_err(to_js_err)
    }

    pub fn export_wav_bytes(&self, format_str: &str) -> Result<Vec<u8>, JsValue> {
        let rendered = self.session.rendered_loop().map_err(to_js_err)?;
        let format = parse_enum_str::<WavFormat>(format_str, "WAV format").map_err(to_js_err)?;
        export_wav_bytes(&rendered.channels, rendered.sample_rate, format).map_err(to_js_err)
    }

    pub fn export_loop(
        &mut self,
        output_name: &str,
        format_str: &str,
        mode_str: &str,
    ) -> Result<String, JsValue> {
        let result = self
            .export_loop_inner(output_name, format_str, mode_str)
            .map_err(to_js_err)?;
        to_json(&result)
    }

    pub fn take_exported_file(&mut self, idx: usize) -> Result<Vec<u8>, JsValue> {
        self.take_exported_file_inner(idx).map_err(to_js_err)
    }
}

#[cfg(test)]
mod tests;

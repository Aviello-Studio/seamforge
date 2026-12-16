#![forbid(unsafe_code)]

mod mix;
mod upload;

use serde::Serialize;
use wasm_bindgen::prelude::*;

use seamforge_core::audio_io::{WavFormat, export_wav_bytes};
use seamforge_core::dsp::ProgressCallback;
use seamforge_core::error::AppError;
use seamforge_core::session::Session;

use self::mix::parse_enum_str;
use self::upload::{PcmTrackMeta, PendingPcmUpload};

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

fn run_with_js_progress<T, F>(on_progress: &js_sys::Function, f: F) -> Result<T, JsValue>
where
    F: FnOnce(&dyn ProgressCallback) -> Result<T, AppError>,
{
    #[cfg(target_arch = "wasm32")]
    let res = f(&|progress, stage| {
        let _ = on_progress.call2(
            &JsValue::NULL,
            &JsValue::from_f64(progress as f64),
            &JsValue::from_str(stage.as_key()),
        );
    });
    #[cfg(not(target_arch = "wasm32"))]
    let res = {
        let _ = on_progress;
        f(&|_, _| {})
    };
    res.map_err(to_js_err)
}

#[wasm_bindgen]
#[derive(Default)]
pub struct SeamForgeEngine {
    pub(crate) session: Session,
    pub(crate) pending_upload: Option<PendingPcmUpload>,
    pub(crate) secondary_upload: Option<PendingPcmUpload>,
    pub(crate) pending_export_files: Vec<Option<Vec<u8>>>,
}

#[wasm_bindgen]
impl SeamForgeEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the 7-parameter Web Worker wasm-bindgen loader ABI used by seamforge-web"
    )]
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
        let meta = PcmTrackMeta {
            file_name,
            file_path,
            format_label,
            bit_depth,
        };
        let summary = self
            .load_pcm_inner(planar_samples, num_channels, sample_rate, meta)
            .map_err(to_js_err)?;
        to_json(&summary)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Matches the 7-parameter chunked Web Worker wasm-bindgen loader ABI paired with load_pcm"
    )]
    pub fn begin_pcm_load(
        &mut self,
        num_channels: usize,
        total_frames: usize,
        sample_rate: u32,
        file_name: String,
        file_path: String,
        format_label: String,
        bit_depth: Option<u32>,
    ) -> Result<(), JsValue> {
        let meta = PcmTrackMeta {
            file_name,
            file_path,
            format_label,
            bit_depth,
        };
        self.begin_pcm_load_inner(num_channels, total_frames, sample_rate, meta)
            .map_err(to_js_err)
    }

    pub fn push_pcm_channel_chunk(
        &mut self,
        channel_idx: usize,
        chunk: &[f32],
    ) -> Result<(), JsValue> {
        self.push_pcm_channel_chunk_inner(channel_idx, chunk)
            .map_err(to_js_err)
    }

    pub fn finish_pcm_load(&mut self) -> Result<String, JsValue> {
        let summary = self.finish_pcm_load_inner().map_err(to_js_err)?;
        to_json(&summary)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Matches the 7-parameter Web Worker wasm-bindgen loader ABI for Track B"
    )]
    pub fn load_secondary_pcm(
        &mut self,
        planar_samples: &[f32],
        num_channels: usize,
        sample_rate: u32,
        file_name: String,
        file_path: String,
        format_label: String,
        bit_depth: Option<u32>,
    ) -> Result<String, JsValue> {
        let meta = PcmTrackMeta {
            file_name,
            file_path,
            format_label,
            bit_depth,
        };
        let summary = self
            .load_secondary_pcm_inner(planar_samples, num_channels, sample_rate, meta)
            .map_err(to_js_err)?;
        to_json(&summary)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Matches the 7-parameter chunked Web Worker wasm-bindgen loader ABI for Track B"
    )]
    pub fn begin_secondary_pcm_load(
        &mut self,
        num_channels: usize,
        total_frames: usize,
        sample_rate: u32,
        file_name: String,
        file_path: String,
        format_label: String,
        bit_depth: Option<u32>,
    ) -> Result<(), JsValue> {
        let meta = PcmTrackMeta {
            file_name,
            file_path,
            format_label,
            bit_depth,
        };
        self.begin_secondary_pcm_load_inner(num_channels, total_frames, sample_rate, meta)
            .map_err(to_js_err)
    }

    pub fn push_secondary_pcm_channel_chunk(
        &mut self,
        channel_idx: usize,
        chunk: &[f32],
    ) -> Result<(), JsValue> {
        self.push_secondary_pcm_channel_chunk_inner(channel_idx, chunk)
            .map_err(to_js_err)
    }

    pub fn finish_secondary_pcm_load(&mut self) -> Result<String, JsValue> {
        let summary = self.finish_secondary_pcm_load_inner().map_err(to_js_err)?;
        to_json(&summary)
    }

    pub fn clear_secondary_audio(&mut self) {
        self.session.clear_secondary();
        self.secondary_upload = None;
        self.pending_export_files = Vec::new();
    }

    pub fn apply_trim(&mut self, start_sec: f64, end_sec: f64) -> Result<String, JsValue> {
        let summary = self
            .apply_trim_inner(start_sec, end_sec)
            .map_err(to_js_err)?;
        to_json(&summary)
    }

    pub fn cancel_trim(&mut self) {
        self.session.cancel_trim();
        self.pending_upload = None;
    }

    pub fn clear_audio(&mut self) {
        self.session.clear();
        self.pending_upload = None;
        self.secondary_upload = None;
        self.pending_export_files = Vec::new();
    }

    pub fn memory_stats(&self) -> String {
        serde_json::to_string(&self.memory_stats_inner()).unwrap_or_else(|_| {
            r#"{"pendingPcmBytes":0,"activePcmBytes":0,"secondaryPcmBytes":0,"renderedPcmBytes":0,"exportBytes":0}"#
                .to_string()
        })
    }

    pub fn analyze_loops(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        let result = run_with_js_progress(on_progress, |cb| {
            self.analyze_loops_inner(config_json.as_deref(), cb)
        })?;
        to_json(&result)
    }

    pub fn analyze_full_track_loop(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        let result = run_with_js_progress(on_progress, |cb| {
            self.analyze_full_track_loop_inner(config_json.as_deref(), cb)
        })?;
        to_json(&result)
    }

    pub fn update_full_loop_params(&mut self, params_json: &str) -> Result<String, JsValue> {
        let preview = self
            .update_full_loop_params_inner(params_json)
            .map_err(to_js_err)?;
        to_json(&preview)
    }

    pub fn preview_full_loop_params(&self, params_json: &str) -> Result<String, JsValue> {
        let preview = self
            .preview_full_loop_params_inner(params_json)
            .map_err(to_js_err)?;
        to_json(&preview)
    }

    pub fn analyze_transition(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        let result = run_with_js_progress(on_progress, |cb| {
            self.analyze_transition_inner(config_json.as_deref(), cb)
        })?;
        to_json(&result)
    }

    pub fn render_transition_mix(&mut self, params_json: &str) -> Result<String, JsValue> {
        let preview = self
            .render_transition_mix_inner(params_json)
            .map_err(to_js_err)?;
        to_json(&preview)
    }

    pub fn analyze_mashup(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        let result = run_with_js_progress(on_progress, |cb| {
            self.analyze_mashup_inner(config_json.as_deref(), cb)
        })?;
        to_json(&result)
    }

    pub fn render_mashup_mix(&mut self, params_json: &str) -> Result<String, JsValue> {
        let preview = self
            .render_mashup_mix_inner(params_json)
            .map_err(to_js_err)?;
        to_json(&preview)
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

mod audio_io;

#[allow(dead_code)]
#[path = "../../src-tauri/src/error.rs"]
mod error;

#[allow(dead_code, unused_imports)]
#[path = "../../src-tauri/src/dsp/mod.rs"]
mod dsp;

use std::sync::atomic::AtomicBool;

use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::audio_io::{
    AudioData, DEFAULT_WAVEFORM_BUCKETS, ExportMode, WavFormat, export_loop_bytes,
    export_wav_bytes, trim_audio,
};
use crate::dsp::{
    AnalysisConfig, CrossfadeCurve, RenderedLoop, compute_seam_preview,
    find_musical_loops_with_config, render_seamless_loop, snap_to_zero_crossing,
};
use crate::error::AppError;

struct SyncJsCallback(js_sys::Function);

// WebAssembly runs single-threaded inside a dedicated Web Worker.
unsafe impl Sync for SyncJsCallback {}

impl SyncJsCallback {
    fn call(&self, progress: f32, stage: &str) {
        let _ = self.0.call2(
            &JsValue::NULL,
            &JsValue::from_f64(progress as f64),
            &JsValue::from_str(stage),
        );
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderedLoopMeta {
    sample_rate: u32,
    num_channels: usize,
    frame_count: usize,
    duration: f64,
    source_start_sec: f64,
    source_end_sec: f64,
    fade_samples: usize,
}

fn to_js_err(err: AppError) -> JsValue {
    JsValue::from_str(&err.to_string())
}

fn to_json<T: Serialize>(value: &T) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub struct SeamForgeEngine {
    pending_audio: Option<AudioData>,
    active_audio: Option<AudioData>,
    rendered_loop: Option<RenderedLoop>,
    pending_export_files: Vec<Vec<u8>>,
}

#[wasm_bindgen]
impl SeamForgeEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            pending_audio: None,
            active_audio: None,
            rendered_loop: None,
            pending_export_files: Vec::new(),
        }
    }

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
        if num_channels == 0 || sample_rate == 0 || planar_samples.is_empty() {
            return Err(to_js_err(AppError::Decode(
                "Empty audio stream or invalid sample rate".to_string(),
            )));
        }
        if planar_samples.len() % num_channels != 0 {
            return Err(to_js_err(AppError::Decode(
                "Channel buffer length is not aligned".to_string(),
            )));
        }

        let frames_per_channel = planar_samples.len() / num_channels;
        let mut channels = Vec::with_capacity(num_channels);
        for c in 0..num_channels {
            let start = c * frames_per_channel;
            let end = start + frames_per_channel;
            channels.push(planar_samples[start..end].to_vec());
        }

        let duration = frames_per_channel as f64 / sample_rate as f64;
        let data = AudioData {
            channels,
            sample_rate,
            duration,
            file_name,
            file_path,
            bit_depth,
            format_label,
        };
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.pending_audio = Some(data);
        to_json(&summary)
    }

    pub fn apply_trim(&mut self, start_sec: f64, end_sec: f64) -> Result<String, JsValue> {
        let pending = self
            .pending_audio
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoPendingAudio))?;
        let trimmed = trim_audio(pending, start_sec, end_sec).map_err(to_js_err)?;
        let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.active_audio = Some(trimmed);
        self.pending_audio = None;
        self.rendered_loop = None;
        to_json(&summary)
    }

    pub fn cancel_trim(&mut self) {
        self.pending_audio = None;
    }

    pub fn clear_audio(&mut self) {
        self.pending_audio = None;
        self.active_audio = None;
        self.rendered_loop = None;
        self.pending_export_files.clear();
    }

    pub fn analyze_loops(
        &self,
        config_json: Option<String>,
        on_progress: &js_sys::Function,
    ) -> Result<String, JsValue> {
        let audio = self
            .active_audio
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoAudioLoaded))?;
        let config: AnalysisConfig = match config_json {
            Some(ref raw) if !raw.is_empty() => serde_json::from_str(raw)
                .map_err(|e| JsValue::from_str(&format!("Invalid analysis config: {e}")))?,
            _ => AnalysisConfig::default(),
        };

        let cancel = AtomicBool::new(false);
        let cb = SyncJsCallback(on_progress.clone());
        let progress_fn = move |progress: f32, stage: &str| {
            cb.call(progress, stage);
        };

        let result = find_musical_loops_with_config(audio, &config, &cancel, &progress_fn)
            .map_err(to_js_err)?;
        to_json(&result)
    }

    pub fn update_loop_params(
        &mut self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<String, JsValue> {
        let audio = self
            .active_audio
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoAudioLoaded))?;
        let curve: CrossfadeCurve = match curve_str {
            "constantGain" => CrossfadeCurve::ConstantGain,
            _ => CrossfadeCurve::EqualPower,
        };
        let rendered = render_seamless_loop(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
        .map_err(to_js_err)?;
        let preview = compute_seam_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
        .map_err(to_js_err)?;
        self.rendered_loop = Some(rendered);
        to_json(&preview)
    }

    pub fn get_rendered_loop_meta(&self) -> Result<String, JsValue> {
        let rendered = self
            .rendered_loop
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoLoopRendered))?;
        let meta = RenderedLoopMeta {
            sample_rate: rendered.sample_rate,
            num_channels: rendered.channels.len(),
            frame_count: rendered.channels.first().map_or(0, Vec::len),
            duration: rendered.duration,
            source_start_sec: rendered.source_start_sec,
            source_end_sec: rendered.source_end_sec,
            fade_samples: rendered.fade_samples,
        };
        to_json(&meta)
    }

    pub fn get_rendered_loop_channel(&self, channel_idx: usize) -> Result<Vec<f32>, JsValue> {
        let rendered = self
            .rendered_loop
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoLoopRendered))?;
        rendered
            .channels
            .get(channel_idx)
            .cloned()
            .ok_or_else(|| JsValue::from_str("Channel index out of bounds"))
    }

    pub fn snap_to_zero_crossing(&self, time_sec: f64, is_end: bool) -> Result<f64, JsValue> {
        let audio = self
            .active_audio
            .as_ref()
            .or(self.pending_audio.as_ref())
            .ok_or_else(|| to_js_err(AppError::NoAudioLoaded))?;
        let snapped = snap_to_zero_crossing(&audio.channels, audio.sample_rate, time_sec);
        let min_val = if is_end {
            1.0 / audio.sample_rate.max(1) as f64
        } else {
            0.0
        };
        Ok(snapped.clamp(min_val, audio.duration))
    }

    pub fn export_wav_bytes(&self, format_str: &str) -> Result<Vec<u8>, JsValue> {
        let rendered = self
            .rendered_loop
            .as_ref()
            .ok_or_else(|| to_js_err(AppError::NoLoopRendered))?;
        let format = match format_str {
            "pcm16" => WavFormat::Pcm16,
            "float32" => WavFormat::Float32,
            _ => WavFormat::Pcm24,
        };
        export_wav_bytes(&rendered.channels, rendered.sample_rate, format).map_err(to_js_err)
    }

    pub fn export_loop(
        &mut self,
        output_name: &str,
        format_str: &str,
        mode_str: &str,
    ) -> Result<String, JsValue> {
        let format = match format_str {
            "pcm16" => WavFormat::Pcm16,
            "float32" => WavFormat::Float32,
            _ => WavFormat::Pcm24,
        };
        let mode = match mode_str {
            "taggedWav" => ExportMode::TaggedWav,
            "splitIntroLoop" => ExportMode::SplitIntroLoop,
            _ => ExportMode::LoopOnly,
        };
        self.pending_export_files.clear();
        let (result, payloads) = export_loop_bytes(
            output_name,
            self.active_audio.as_ref(),
            self.rendered_loop.as_ref(),
            format,
            mode,
        )
        .map_err(to_js_err)?;
        self.pending_export_files = payloads;
        to_json(&result)
    }

    pub fn take_exported_file(&mut self, idx: usize) -> Result<Vec<u8>, JsValue> {
        let slot = self
            .pending_export_files
            .get_mut(idx)
            .ok_or_else(|| JsValue::from_str("Exported file index out of bounds"))?;
        Ok(std::mem::take(slot))
    }
}

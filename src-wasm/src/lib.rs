use std::sync::atomic::AtomicBool;

use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::prelude::*;

use seamforge_core::audio_io::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, ExportMode, ExportResult, WavFormat,
    export_loop_bytes, export_wav_bytes, trim_audio,
};
use seamforge_core::dsp::{
    AnalysisConfig, CrossfadeCurve, RenderedLoop, SeamPreviewData, find_musical_loops_with_config,
    render_loop_and_preview, snap_to_zero_crossing,
};
use seamforge_core::error::AppError;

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

fn error_payload(err: &AppError) -> (&'static str, String) {
    (err.kind(), err.to_string())
}

#[cfg(target_arch = "wasm32")]
fn to_js_err(err: AppError) -> JsValue {
    let (kind, message) = error_payload(&err);
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("kind"), &JsValue::from_str(kind));
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str("message"),
        &JsValue::from_str(&message),
    );
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
fn to_js_err(err: AppError) -> JsValue {
    let _ = error_payload(&err);
    JsValue::NULL
}

fn to_json<T: Serialize>(value: &T) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|e| to_js_err(AppError::Internal(e.to_string())))
}

fn parse_enum_str<T: DeserializeOwned>(raw: &str, label: &str) -> Result<T, AppError> {
    serde_json::from_value(serde_json::Value::String(raw.to_string()))
        .map_err(|_| AppError::InvalidRange(format!("Invalid {label}: {raw}")))
}

fn parse_crossfade_curve(raw: &str) -> Result<CrossfadeCurve, AppError> {
    parse_enum_str(raw, "crossfade curve")
}

fn parse_wav_format(raw: &str) -> Result<WavFormat, AppError> {
    parse_enum_str(raw, "WAV format")
}

fn parse_export_mode(raw: &str) -> Result<ExportMode, AppError> {
    parse_enum_str(raw, "export mode")
}

#[wasm_bindgen]
#[derive(Default)]
pub struct SeamForgeEngine {
    pending_audio: Option<AudioData>,
    active_audio: Option<AudioData>,
    rendered_loop: Option<RenderedLoop>,
    pending_export_files: Vec<Vec<u8>>,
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
            return Err(AppError::Decode(
                "Empty audio stream or invalid sample rate".to_string(),
            ));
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

        let duration = frames_per_channel as f64 / sample_rate as f64;
        let data = AudioData {
            channels,
            sample_rate,
            duration,
            file_name: meta.file_name,
            file_path: meta.file_path,
            bit_depth: meta.bit_depth,
            format_label: meta.format_label,
        };
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        // Parity with desktop SessionState: staging pending_audio leaves active_audio untouched,
        // so rendered_loop stays valid if the user cancels trim; apply_trim/clear_audio clear it.
        self.pending_audio = Some(data);
        self.pending_export_files.clear();
        Ok(summary)
    }

    fn apply_trim_inner(&mut self, start_sec: f64, end_sec: f64) -> Result<AudioSummary, AppError> {
        let source = self
            .pending_audio
            .as_ref()
            .or(self.active_audio.as_ref())
            .ok_or(AppError::NoPendingAudio)?;
        let trimmed = trim_audio(source, start_sec, end_sec)?;
        let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.active_audio = Some(trimmed);
        self.pending_audio = None;
        self.rendered_loop = None;
        self.pending_export_files.clear();
        Ok(summary)
    }

    fn update_loop_params_inner(
        &mut self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve_str: &str,
    ) -> Result<SeamPreviewData, AppError> {
        let audio = self.active_audio.as_ref().ok_or(AppError::NoAudioLoaded)?;
        let curve = parse_crossfade_curve(curve_str)?;
        let (rendered, preview) = render_loop_and_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )?;
        self.rendered_loop = Some(rendered);
        Ok(preview)
    }

    fn export_loop_inner(
        &mut self,
        output_name: &str,
        format_str: &str,
        mode_str: &str,
    ) -> Result<ExportResult, AppError> {
        let format = parse_wav_format(format_str)?;
        let mode = parse_export_mode(mode_str)?;
        self.pending_export_files.clear();
        let (result, payloads) = export_loop_bytes(
            output_name,
            self.active_audio.as_ref(),
            self.rendered_loop.as_ref(),
            format,
            mode,
        )?;
        self.pending_export_files = payloads;
        Ok(result)
    }

    fn take_exported_file_inner(&mut self, idx: usize) -> Result<Vec<u8>, AppError> {
        let slot = self.pending_export_files.get_mut(idx).ok_or_else(|| {
            AppError::InvalidRange("Exported file index out of bounds".to_string())
        })?;
        Ok(std::mem::take(slot))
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
            Some(ref raw) if !raw.is_empty() => serde_json::from_str(raw).map_err(|e| {
                to_js_err(AppError::InvalidRange(format!(
                    "Invalid analysis config: {e}"
                )))
            })?,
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
        let preview = self
            .update_loop_params_inner(start_sec, end_sec, crossfade_ms, curve_str)
            .map_err(to_js_err)?;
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
        rendered.channels.get(channel_idx).cloned().ok_or_else(|| {
            to_js_err(AppError::InvalidRange(
                "Channel index out of bounds".to_string(),
            ))
        })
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
        let format = parse_wav_format(format_str).map_err(to_js_err)?;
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
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn make_planar_sine(sr: u32, seconds: f64) -> Vec<f32> {
        let frames = (sr as f64 * seconds).round() as usize;
        let mut planar = Vec::with_capacity(frames * 2);
        for c in 0..2 {
            let freq = if c == 0 { 220.0 } else { 330.0 };
            for i in 0..frames {
                let s = (2.0 * PI * freq * i as f64 / sr as f64).sin() as f32 * 0.5;
                planar.push(s);
            }
        }
        planar
    }

    #[test]
    fn strict_enum_parsers_reject_unknown_values_with_invalid_params_kind() {
        assert_eq!(
            parse_crossfade_curve("constantGain").unwrap(),
            CrossfadeCurve::ConstantGain
        );
        assert_eq!(
            parse_crossfade_curve("equalPower").unwrap(),
            CrossfadeCurve::EqualPower
        );
        for bad in ["", "EqualPower", "linear", "constant_gain"] {
            let err = parse_crossfade_curve(bad).expect_err("unknown curve must fail");
            assert!(matches!(err, AppError::InvalidRange(_)));
            assert_eq!(error_payload(&err).0, "invalidParams");
        }

        assert_eq!(parse_wav_format("pcm16").unwrap(), WavFormat::Pcm16);
        assert_eq!(parse_wav_format("pcm24").unwrap(), WavFormat::Pcm24);
        assert_eq!(parse_wav_format("float32").unwrap(), WavFormat::Float32);
        for bad in ["", "Pcm24", "pcm32", "f32"] {
            let err = parse_wav_format(bad).expect_err("unknown format must fail");
            assert!(matches!(err, AppError::InvalidRange(_)));
            assert_eq!(error_payload(&err).0, "invalidParams");
        }

        assert_eq!(parse_export_mode("loopOnly").unwrap(), ExportMode::LoopOnly);
        assert_eq!(
            parse_export_mode("taggedWav").unwrap(),
            ExportMode::TaggedWav
        );
        assert_eq!(
            parse_export_mode("splitIntroLoop").unwrap(),
            ExportMode::SplitIntroLoop
        );
        for bad in ["", "LoopOnly", "split", "tagged_wav"] {
            let err = parse_export_mode(bad).expect_err("unknown mode must fail");
            assert!(matches!(err, AppError::InvalidRange(_)));
            assert_eq!(error_payload(&err).0, "invalidParams");
        }
    }

    #[test]
    fn apply_trim_falls_back_to_active_audio_for_retrim_and_errors_when_empty() {
        let mut engine = SeamForgeEngine::new();
        let empty_err = engine
            .apply_trim_inner(0.0, 0.5)
            .expect_err("trim without audio must fail");
        assert!(matches!(empty_err, AppError::NoPendingAudio));
        assert_eq!(error_payload(&empty_err).0, "noAudioLoaded");

        let sr = 48_000u32;
        let planar = make_planar_sine(sr, 2.0);
        engine
            .load_pcm(
                &planar,
                2,
                sr,
                "track.wav".to_string(),
                "track.wav".to_string(),
                "WAV".to_string(),
                Some(24),
            )
            .expect("load_pcm should succeed");

        let first_trim = engine
            .apply_trim_inner(0.2, 1.8)
            .expect("initial trim from pending_audio");
        assert!((first_trim.duration - 1.6).abs() < 1e-6);
        assert!(engine.pending_audio.is_none());
        assert!(engine.active_audio.is_some());

        engine
            .update_loop_params(0.1, 1.2, 30.0, "equalPower")
            .expect("render loop on trimmed audio");
        assert!(engine.rendered_loop.is_some());

        // Re-trimming when pending_audio is None must trim active_audio and clear rendered_loop.
        let second_trim = engine
            .apply_trim_inner(0.3, 1.1)
            .expect("re-trim should fall back to active_audio");
        assert!((second_trim.duration - 0.8).abs() < 1e-6);
        assert!(engine.rendered_loop.is_none());
    }

    #[test]
    fn pending_export_files_clear_on_apply_trim_load_pcm_and_clear_audio() {
        let mut engine = SeamForgeEngine::new();
        let sr = 48_000u32;
        let planar = make_planar_sine(sr, 1.5);

        engine
            .load_pcm(
                &planar,
                2,
                sr,
                "song.wav".to_string(),
                "song.wav".to_string(),
                "WAV".to_string(),
                Some(24),
            )
            .expect("load_pcm");
        engine.apply_trim(0.0, 1.5).expect("apply_trim");
        engine
            .update_loop_params(0.2, 1.2, 25.0, "constantGain")
            .expect("update_loop_params");

        engine
            .export_loop("song-seamless.Wav", "pcm24", "splitIntroLoop")
            .expect("split export");
        assert_eq!(engine.pending_export_files.len(), 2);
        assert!(!engine.pending_export_files[0].is_empty());

        // Re-trimming must drop stale exported WAV buffers.
        engine.apply_trim(0.1, 1.3).expect("re-trim");
        assert!(engine.pending_export_files.is_empty());

        // Re-render + export, then verify load_pcm also drops stale exported buffers.
        engine
            .update_loop_params(0.1, 1.0, 25.0, "equalPower")
            .expect("update_loop_params after re-trim");
        engine
            .export_loop("song.wav", "float32", "loopOnly")
            .expect("loopOnly export");
        assert_eq!(engine.pending_export_files.len(), 1);

        engine
            .load_pcm(
                &planar,
                2,
                sr,
                "next.wav".to_string(),
                "next.wav".to_string(),
                "WAV".to_string(),
                Some(24),
            )
            .expect("second load_pcm");
        assert!(
            engine.pending_export_files.is_empty(),
            "load_pcm must clear stale pending_export_files"
        );
        assert!(
            engine.rendered_loop.is_some(),
            "staging a new file must preserve the active rendered_loop until apply_trim"
        );
        engine.cancel_trim();
        assert!(engine.pending_audio.is_none());
        assert!(
            engine.rendered_loop.is_some(),
            "cancelling trim must leave the active rendered_loop playable and exportable"
        );
        engine
            .load_pcm(
                &planar,
                2,
                sr,
                "next.wav".to_string(),
                "next.wav".to_string(),
                "WAV".to_string(),
                Some(24),
            )
            .expect("re-stage second track");

        // Verify clear_audio clears everything.
        engine.apply_trim(0.0, 1.0).expect("trim second track");
        engine
            .update_loop_params(0.1, 0.9, 20.0, "equalPower")
            .expect("render second track");
        engine
            .export_loop("next.wav", "pcm16", "taggedWav")
            .expect("tagged export");
        assert_eq!(engine.pending_export_files.len(), 1);
        let taken = engine.take_exported_file(0).expect("take file 0");
        assert!(!taken.is_empty());
        assert!(engine.pending_export_files[0].is_empty());

        engine.clear_audio();
        assert!(engine.pending_export_files.is_empty());
        assert!(engine.active_audio.is_none());
        assert!(engine.rendered_loop.is_none());
    }
}

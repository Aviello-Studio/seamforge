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
    find_musical_loops_with_config, render_loop_and_preview,
};
use seamforge_core::error::AppError;
use seamforge_core::model::{
    AudioData, AudioSummary, DEFAULT_WAVEFORM_BUCKETS, finite_or_zero, trim_audio,
};
use seamforge_core::session::Session;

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
            .map(|plane| plane.iter().copied().map(finite_or_zero).collect())
            .collect();

        let duration = frames_per_channel as f64 / sample_rate as f64;
        let data = Arc::new(AudioData {
            channels,
            sample_rate,
            duration,
            file_name: meta.file_name,
            file_path: meta.file_path,
            bit_depth: meta.bit_depth,
            format_label: meta.format_label,
        });
        let summary = data.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.stage_pending_audio(data);
        self.pending_export_files.clear();
        Ok(summary)
    }

    fn apply_trim_inner(&mut self, start_sec: f64, end_sec: f64) -> Result<AudioSummary, AppError> {
        let (source, expected_gen) = self.session.trim_source()?;
        let trimmed = Arc::new(trim_audio(&source, start_sec, end_sec)?);
        let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
        self.session.commit_trimmed_audio(expected_gen, trimmed)?;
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
        let (rendered, preview) = render_loop_and_preview(
            &audio.channels,
            audio.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )?;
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
        let meta = RenderedLoopMeta {
            sample_rate: rendered.sample_rate,
            num_channels: rendered.channels.len(),
            frame_count: rendered.frame_count(),
            duration: rendered.duration,
            source_start_sec: rendered.source_start_sec,
            source_end_sec: rendered.source_end_sec,
            fade_samples: rendered.fade_samples,
        };
        to_json(&meta)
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
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn make_planar_sine(sr: u32, duration_sec: f64) -> Vec<f32> {
        let frames = (sr as f64 * duration_sec).round() as usize;
        let mut planar = Vec::with_capacity(frames * 2);
        for ch in 0..2 {
            let phase = ch as f64 * 0.4;
            for i in 0..frames {
                let t = i as f64 / sr as f64;
                planar.push((2.0 * PI * 220.0 * t + phase).sin() as f32 * 0.5);
            }
        }
        planar
    }

    #[test]
    fn strict_enum_parsers_reject_unknown_values_with_invalid_params_kind() {
        assert_eq!(
            parse_enum_str::<CrossfadeCurve>("constantGain", "crossfade curve").unwrap(),
            CrossfadeCurve::ConstantGain
        );
        assert_eq!(
            parse_enum_str::<CrossfadeCurve>("equalPower", "crossfade curve").unwrap(),
            CrossfadeCurve::EqualPower
        );
        assert_eq!(
            parse_enum_str::<WavFormat>("pcm16", "WAV format").unwrap(),
            WavFormat::Pcm16
        );
        assert_eq!(
            parse_enum_str::<WavFormat>("pcm24", "WAV format").unwrap(),
            WavFormat::Pcm24
        );
        assert_eq!(
            parse_enum_str::<WavFormat>("float32", "WAV format").unwrap(),
            WavFormat::Float32
        );
        assert_eq!(
            parse_enum_str::<ExportMode>("loopOnly", "export mode").unwrap(),
            ExportMode::LoopOnly
        );
        assert_eq!(
            parse_enum_str::<ExportMode>("taggedWav", "export mode").unwrap(),
            ExportMode::TaggedWav
        );
        assert_eq!(
            parse_enum_str::<ExportMode>("splitIntroLoop", "export mode").unwrap(),
            ExportMode::SplitIntroLoop
        );

        let bad_curve = parse_enum_str::<CrossfadeCurve>("linear", "crossfade curve")
            .expect_err("unknown curve must error");
        assert_eq!(bad_curve.kind(), "invalidParams");
        let bad_fmt = parse_enum_str::<WavFormat>("pcm32", "WAV format")
            .expect_err("unknown format must error");
        assert_eq!(bad_fmt.kind(), "invalidParams");
        let bad_mode = parse_enum_str::<ExportMode>("zipAll", "export mode")
            .expect_err("unknown mode must error");
        assert_eq!(bad_mode.kind(), "invalidParams");

        let mut engine = SeamForgeEngine::new();
        let sr = 44_100u32;
        let planar = make_planar_sine(sr, 1.0);
        engine
            .load_pcm_inner(
                &planar,
                2,
                sr,
                PcmTrackMeta {
                    file_name: "t.wav".to_string(),
                    file_path: "t.wav".to_string(),
                    format_label: "WAV".to_string(),
                    bit_depth: Some(16),
                },
            )
            .expect("load_pcm");
        engine.apply_trim_inner(0.0, 1.0).expect("apply_trim");

        let update_err = engine
            .update_loop_params_inner(0.1, 0.9, 20.0, "bogus")
            .expect_err("invalid curve must fail");
        assert_eq!(update_err.kind(), "invalidParams");

        let preview_err = engine
            .preview_seam_params_inner(0.1, 0.9, 20.0, "bogus")
            .expect_err("invalid preview curve must fail");
        assert_eq!(preview_err.kind(), "invalidParams");

        let preview = engine
            .preview_seam_params_inner(0.1, 0.9, 20.0, "equalPower")
            .expect("valid preview must succeed without committing render");
        assert!(preview.loop_duration > 0.0);
        assert!(!engine.session.has_rendered_loop());

        engine
            .update_loop_params_inner(0.1, 0.9, 20.0, "equalPower")
            .expect("valid update");
        let export_err = engine
            .export_loop_inner("out.wav", "mp3", "loopOnly")
            .expect_err("invalid format must fail");
        assert_eq!(export_err.kind(), "invalidParams");
    }

    #[test]
    fn apply_trim_falls_back_to_active_audio_for_retrim_and_errors_when_empty() {
        let mut engine = SeamForgeEngine::new();
        let empty_err = engine
            .apply_trim_inner(0.0, 1.0)
            .expect_err("apply_trim without audio must fail");
        assert!(matches!(empty_err, AppError::NoPendingAudio));

        let sr = 44_100u32;
        let planar = make_planar_sine(sr, 2.0);
        engine
            .load_pcm_inner(
                &planar,
                2,
                sr,
                PcmTrackMeta {
                    file_name: "track.wav".to_string(),
                    file_path: "track.wav".to_string(),
                    format_label: "WAV".to_string(),
                    bit_depth: Some(24),
                },
            )
            .expect("load_pcm");

        let first_trim = engine
            .apply_trim_inner(0.2, 1.8)
            .expect("initial trim from pending_audio");
        assert!((first_trim.duration - 1.6).abs() < 1e-6);
        assert!(!engine.session.has_pending_audio());
        assert!(engine.session.has_active_audio());

        engine
            .update_loop_params_inner(0.1, 1.5, 30.0, "equalPower")
            .expect("render loop before re-trim");
        assert!(engine.session.has_rendered_loop());

        let second_trim = engine
            .apply_trim_inner(0.3, 1.1)
            .expect("re-trim should fall back to active_audio");
        assert!((second_trim.duration - 0.8).abs() < 1e-6);
        assert!(!engine.session.has_rendered_loop());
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

        engine.apply_trim(0.1, 1.3).expect("re-trim");
        assert!(engine.pending_export_files.is_empty());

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
        assert!(engine.pending_export_files.is_empty());
        assert!(engine.session.has_rendered_loop());

        engine.cancel_trim();
        assert!(!engine.session.has_pending_audio());
        assert!(engine.session.has_rendered_loop());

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
        assert!(!engine.session.has_active_audio());
        assert!(!engine.session.has_rendered_loop());
    }
}

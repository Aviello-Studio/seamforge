use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::dsp::{
    CrossfadeCurve, RenderedLoop, SeamPreviewData, compute_seam_preview, render_loop_and_preview,
};
use crate::error::AppError;
use crate::par::prelude::*;

pub const DEFAULT_WAVEFORM_BUCKETS: usize = 1800;

#[derive(Debug, Clone)]
pub struct AudioData {
    pub channels: Vec<Vec<f32>>,
    pub sample_rate: u32,
    pub duration: f64,
    pub file_name: String,
    pub file_path: String,
    pub bit_depth: Option<u32>,
    pub format_label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSummary {
    pub file_name: String,
    pub file_path: String,
    pub sample_rate: u32,
    pub channels: usize,
    pub duration: f64,
    pub bit_depth: Option<u32>,
    pub format_label: String,
    pub peaks: Vec<[f32; 2]>,
}

impl AudioData {
    pub fn from_planar(
        mut channels: Vec<Vec<f32>>,
        sample_rate: u32,
        file_name: String,
        file_path: String,
        format_label: String,
        bit_depth: Option<u32>,
    ) -> Result<Self, AppError> {
        let frame_count = validate_uniform_channels(&channels)?;
        if channels.is_empty() || frame_count == 0 || sample_rate == 0 {
            return Err(AppError::Decode("Empty audio buffer".to_string()));
        }
        for ch in &mut channels {
            for sample in ch.iter_mut() {
                *sample = finite_or_zero(*sample);
            }
        }
        let duration = frame_count as f64 / sample_rate as f64;
        Ok(Self {
            channels,
            sample_rate,
            duration,
            file_name,
            file_path,
            bit_depth,
            format_label,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn pcm_byte_len(&self) -> usize {
        self.channels
            .iter()
            .map(|ch| ch.len().saturating_mul(std::mem::size_of::<f32>()))
            .sum()
    }

    pub fn summary(&self, max_buckets: usize) -> AudioSummary {
        self.summary_with_peaks(compute_waveform_peaks(&self.channels, max_buckets))
    }

    pub fn summary_with_peaks(&self, peaks: Vec<[f32; 2]>) -> AudioSummary {
        AudioSummary {
            file_name: self.file_name.clone(),
            file_path: self.file_path.clone(),
            sample_rate: self.sample_rate,
            channels: self.channels.len(),
            duration: self.duration,
            bit_depth: self.bit_depth,
            format_label: self.format_label.clone(),
            peaks,
        }
    }

    pub fn render_loop_and_preview(
        &self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve: CrossfadeCurve,
    ) -> Result<(RenderedLoop, SeamPreviewData), AppError> {
        render_loop_and_preview(
            &self.channels,
            self.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
    }

    pub fn compute_seam_preview(
        &self,
        start_sec: f64,
        end_sec: f64,
        crossfade_ms: f64,
        curve: CrossfadeCurve,
    ) -> Result<SeamPreviewData, AppError> {
        compute_seam_preview(
            &self.channels,
            self.sample_rate,
            start_sec,
            end_sec,
            crossfade_ms,
            curve,
        )
    }
}

#[inline]
pub fn finite_or_zero(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

pub(crate) fn validate_uniform_channels(channels: &[Vec<f32>]) -> Result<usize, AppError> {
    let Some(first) = channels.first() else {
        return Ok(0);
    };
    let expected_len = first.len();
    if channels.iter().any(|ch| ch.len() != expected_len) {
        return Err(AppError::InvalidRange(
            "Audio channels must have identical frame counts".to_string(),
        ));
    }
    Ok(expected_len)
}

pub fn path_metadata(
    path: &Path,
    default_name: &str,
    default_format: &str,
) -> (String, String, String) {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(default_name)
        .to_string();
    let file_path = path.to_string_lossy().to_string();
    let format_label = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_uppercase)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_format.to_string());
    (file_name, file_path, format_label)
}

fn resolve_trim_bounds(
    data: &AudioData,
    start_sec: f64,
    end_sec: f64,
) -> Result<(usize, usize, usize), AppError> {
    if !start_sec.is_finite() || !end_sec.is_finite() {
        return Err(AppError::InvalidRange(
            "Trim boundaries must be finite numbers".to_string(),
        ));
    }

    let total_frames = validate_uniform_channels(&data.channels)?;
    if total_frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }

    let sr = data.sample_rate as f64;
    let max_dur = if data.duration.is_finite() {
        data.duration.max(0.0)
    } else {
        total_frames as f64 / sr
    };
    let start_clamped = start_sec.clamp(0.0, max_dur);
    let end_clamped = end_sec.clamp(0.0, max_dur);

    let start_idx = ((start_clamped * sr).round() as usize).min(total_frames);
    let end_idx = ((end_clamped * sr).round() as usize).min(total_frames);

    if end_idx <= start_idx {
        return Err(AppError::InvalidRange(
            "Trim end must be greater than start".to_string(),
        ));
    }

    Ok((start_idx, end_idx, total_frames))
}

fn trim_audio_slice(data: &AudioData, start_idx: usize, end_idx: usize) -> AudioData {
    let sr = data.sample_rate as f64;
    let channels: Vec<Vec<f32>> = data
        .channels
        .iter()
        .map(|ch| {
            ch[start_idx..end_idx]
                .iter()
                .copied()
                .map(finite_or_zero)
                .collect()
        })
        .collect();
    let duration = (end_idx - start_idx) as f64 / sr;

    AudioData {
        channels,
        sample_rate: data.sample_rate,
        duration,
        file_name: data.file_name.clone(),
        file_path: data.file_path.clone(),
        bit_depth: data.bit_depth,
        format_label: data.format_label.clone(),
    }
}

pub fn trim_audio(data: &AudioData, start_sec: f64, end_sec: f64) -> Result<AudioData, AppError> {
    let (start_idx, end_idx, _) = resolve_trim_bounds(data, start_sec, end_sec)?;
    Ok(trim_audio_slice(data, start_idx, end_idx))
}

#[cfg(test)]
pub fn trim_and_summarize(
    source: &AudioData,
    start_sec: f64,
    end_sec: f64,
) -> Result<(AudioData, AudioSummary), AppError> {
    let trimmed = trim_audio(source, start_sec, end_sec)?;
    let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
    Ok((trimmed, summary))
}

pub fn trim_arc_and_summarize(
    source: &Arc<AudioData>,
    start_sec: f64,
    end_sec: f64,
) -> Result<(Arc<AudioData>, AudioSummary), AppError> {
    let (start_idx, end_idx, total_frames) = resolve_trim_bounds(source, start_sec, end_sec)?;
    let expected_duration = total_frames as f64 / source.sample_rate as f64;
    let can_reuse = start_idx == 0
        && end_idx == total_frames
        && source.duration.is_finite()
        && (source.duration - expected_duration).abs() <= 1e-9
        && source
            .channels
            .iter()
            .all(|ch| ch.iter().all(|sample| sample.is_finite()));
    let trimmed = if can_reuse {
        Arc::clone(source)
    } else {
        Arc::new(trim_audio_slice(source, start_idx, end_idx))
    };
    let summary = trimmed.summary(DEFAULT_WAVEFORM_BUCKETS);
    Ok((trimmed, summary))
}

pub fn compute_waveform_peaks(channels: &[Vec<f32>], max_buckets: usize) -> Vec<[f32; 2]> {
    if channels.is_empty() || max_buckets == 0 {
        return Vec::new();
    }
    let min_len = channels.iter().map(Vec::len).min().unwrap_or(0);
    if min_len == 0 {
        return Vec::new();
    }

    let buckets = max_buckets.min(min_len);
    let compute_bucket = |b: usize| -> [f32; 2] {
        // Compute in u64 so 32-bit wasm32 targets cannot overflow `b * min_len`.
        let start = ((b as u64 * min_len as u64) / buckets as u64) as usize;
        let end = ((((b + 1) as u64 * min_len as u64) / buckets as u64) as usize)
            .max(start + 1)
            .min(min_len);

        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;

        for ch in channels {
            for &s in &ch[start..end] {
                if s.is_finite() {
                    min_v = min_v.min(s);
                    max_v = max_v.max(s);
                }
            }
        }

        if !min_v.is_finite() || !max_v.is_finite() {
            [0.0, 0.0]
        } else {
            [min_v.clamp(-1.0, 1.0), max_v.clamp(-1.0, 1.0)]
        }
    };

    if min_len >= 65_536 && buckets >= 64 {
        (0..buckets).into_par_iter().map(compute_bucket).collect()
    } else {
        (0..buckets).map(compute_bucket).collect()
    }
}

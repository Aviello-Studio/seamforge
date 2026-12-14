use std::path::Path;

use serde::Serialize;

use crate::error::AppError;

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
    pub fn frame_count(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn summary(&self, max_buckets: usize) -> AudioSummary {
        AudioSummary {
            file_name: self.file_name.clone(),
            file_path: self.file_path.clone(),
            sample_rate: self.sample_rate,
            channels: self.channels.len(),
            duration: self.duration,
            bit_depth: self.bit_depth,
            format_label: self.format_label.clone(),
            peaks: compute_waveform_peaks(&self.channels, max_buckets),
        }
    }
}

#[inline]
pub fn finite_or_zero(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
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

pub fn trim_audio(data: &AudioData, start_sec: f64, end_sec: f64) -> Result<AudioData, AppError> {
    if !start_sec.is_finite() || !end_sec.is_finite() {
        return Err(AppError::InvalidRange(
            "Trim boundaries must be finite numbers".to_string(),
        ));
    }

    let total_frames = data.frame_count();
    if total_frames == 0 || data.sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }

    let sr = data.sample_rate as f64;
    let start_clamped = start_sec.clamp(0.0, data.duration);
    let end_clamped = end_sec.clamp(0.0, data.duration);

    let start_idx = ((start_clamped * sr).round() as usize).min(total_frames);
    let end_idx = ((end_clamped * sr).round() as usize).min(total_frames);

    if end_idx <= start_idx {
        return Err(AppError::InvalidRange(
            "Trim end must be greater than start".to_string(),
        ));
    }

    let channels: Vec<Vec<f32>> = data
        .channels
        .iter()
        .map(|ch| ch[start_idx..end_idx].to_vec())
        .collect();
    let duration = (end_idx - start_idx) as f64 / sr;

    Ok(AudioData {
        channels,
        sample_rate: data.sample_rate,
        duration,
        file_name: data.file_name.clone(),
        file_path: data.file_path.clone(),
        bit_depth: data.bit_depth,
        format_label: data.format_label.clone(),
    })
}

pub fn compute_waveform_peaks(channels: &[Vec<f32>], max_buckets: usize) -> Vec<[f32; 2]> {
    if channels.is_empty() || max_buckets == 0 {
        return Vec::new();
    }
    let total_frames = channels[0].len();
    if total_frames == 0 {
        return Vec::new();
    }

    let buckets = max_buckets.min(total_frames);
    let mut peaks = Vec::with_capacity(buckets);

    for b in 0..buckets {
        // Compute in u64 so 32-bit wasm32 targets cannot overflow `b * total_frames`.
        let start = ((b as u64 * total_frames as u64) / buckets as u64) as usize;
        let end = ((((b + 1) as u64 * total_frames as u64) / buckets as u64) as usize)
            .max(start + 1)
            .min(total_frames);

        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;

        for ch in channels {
            for &s in &ch[start..end] {
                if s < min_v {
                    min_v = s;
                }
                if s > max_v {
                    max_v = s;
                }
            }
        }

        if !min_v.is_finite() || !max_v.is_finite() {
            peaks.push([0.0, 0.0]);
        } else {
            peaks.push([min_v.clamp(-1.0, 1.0), max_v.clamp(-1.0, 1.0)]);
        }
    }

    peaks
}

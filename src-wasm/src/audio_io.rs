use std::io::Cursor;

use hound::{SampleFormat as HoundSampleFormat, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WavFormat {
    Pcm16,
    Pcm24,
    Float32,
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

pub fn trim_audio(data: &AudioData, start_sec: f64, end_sec: f64) -> Result<AudioData, AppError> {
    if !start_sec.is_finite() || !end_sec.is_finite() {
        return Err(AppError::InvalidRange(
            "Границы обрезки должны быть конечными числами".to_string(),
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
            "Конец обрезки должен быть позже начала".to_string(),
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
        let start = (b * total_frames) / buckets;
        let end = (((b + 1) * total_frames) / buckets)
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

pub fn export_wav_bytes(
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<Vec<u8>, AppError> {
    if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
        return Err(AppError::Encode(
            "Нет аудиоданных для экспорта".to_string(),
        ));
    }

    let num_channels = channels.len();
    let num_frames = channels[0].len();
    if channels.iter().any(|ch| ch.len() != num_frames) {
        return Err(AppError::Encode(
            "Длины каналов не совпадают".to_string(),
        ));
    }

    let (bits_per_sample, sample_format) = match format {
        WavFormat::Pcm16 => (16, HoundSampleFormat::Int),
        WavFormat::Pcm24 => (24, HoundSampleFormat::Int),
        WavFormat::Float32 => (32, HoundSampleFormat::Float),
    };

    let spec = WavSpec {
        channels: u16::try_from(num_channels)
            .map_err(|_| AppError::Encode("Слишком много аудиоканалов".to_string()))?,
        sample_rate,
        bits_per_sample,
        sample_format,
    };

    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut writer =
            WavWriter::new(&mut cursor, spec).map_err(|err| AppError::Encode(err.to_string()))?;

        match format {
            WavFormat::Pcm16 => {
                let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
                for frame_idx in 0..num_frames {
                    for ch in channels {
                        let s = ch[frame_idx];
                        let clamped = if s.is_finite() {
                            s.clamp(-1.0, 1.0) as f64
                        } else {
                            0.0
                        };
                        let r1 = xorshift64_unit(&mut rng);
                        let r2 = xorshift64_unit(&mut rng);
                        let dither = (r1 - r2) / 32_768.0;
                        let quantized = ((clamped + dither) * 32_767.0)
                            .round()
                            .clamp(-32_768.0, 32_767.0) as i16;
                        writer
                            .write_sample(quantized)
                            .map_err(|err| AppError::Encode(err.to_string()))?;
                    }
                }
            }
            WavFormat::Pcm24 => {
                for frame_idx in 0..num_frames {
                    for ch in channels {
                        let s = ch[frame_idx];
                        let clamped = if s.is_finite() {
                            s.clamp(-1.0, 1.0) as f64
                        } else {
                            0.0
                        };
                        let quantized = (clamped * 8_388_607.0)
                            .round()
                            .clamp(-8_388_608.0, 8_388_607.0) as i32;
                        writer
                            .write_sample(quantized)
                            .map_err(|err| AppError::Encode(err.to_string()))?;
                    }
                }
            }
            WavFormat::Float32 => {
                for frame_idx in 0..num_frames {
                    for ch in channels {
                        let s = ch[frame_idx];
                        let val = if s.is_finite() { s } else { 0.0 };
                        writer
                            .write_sample(val)
                            .map_err(|err| AppError::Encode(err.to_string()))?;
                    }
                }
            }
        }

        writer
            .finalize()
            .map_err(|err| AppError::Encode(err.to_string()))?;
    }

    Ok(cursor.into_inner())
}

#[inline]
fn xorshift64_unit(state: &mut u64) -> f64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    ((x >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

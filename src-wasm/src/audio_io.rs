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
        return Err(AppError::Encode("No audio data to export".to_string()));
    }

    let num_channels = channels.len();
    let num_frames = channels[0].len();
    if channels.iter().any(|ch| ch.len() != num_frames) {
        return Err(AppError::Encode("Channel lengths do not match".to_string()));
    }

    let (bits_per_sample, sample_format) = match format {
        WavFormat::Pcm16 => (16, HoundSampleFormat::Int),
        WavFormat::Pcm24 => (24, HoundSampleFormat::Int),
        WavFormat::Float32 => (32, HoundSampleFormat::Float),
    };

    let spec = WavSpec {
        channels: u16::try_from(num_channels)
            .map_err(|_| AppError::Encode("Too many audio channels".to_string()))?,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportMode {
    #[default]
    LoopOnly,
    TaggedWav,
    SplitIntroLoop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub files: Vec<String>,
    pub loop_start_sample: u64,
    pub loop_length_samples: u64,
    pub sample_rate: u32,
}

pub fn append_wav_loop_metadata_bytes(
    wav: &mut Vec<u8>,
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<(), AppError> {
    if sample_rate == 0 {
        return Err(AppError::Encode(
            "Sample rate for WAV loop metadata cannot be 0".to_string(),
        ));
    }
    if loop_length == 0 {
        return Err(AppError::Encode(
            "Loop length for WAV metadata cannot be 0".to_string(),
        ));
    }
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(AppError::Encode(
            "Buffer is not a valid RIFF WAVE container".to_string(),
        ));
    }

    let loop_end_u64 = loop_start
        .checked_add(loop_length - 1)
        .ok_or_else(|| AppError::Encode("Loop end position overflow".to_string()))?;
    let dw_start = u32::try_from(loop_start).map_err(|_| {
        AppError::Encode("Loop start position exceeds RIFF WAV u32 limit".to_string())
    })?;
    let dw_end = u32::try_from(loop_end_u64).map_err(|_| {
        AppError::Encode("Loop end position exceeds RIFF WAV u32 limit".to_string())
    })?;

    if wav.len() % 2 == 1 {
        wav.push(0);
    }

    let sample_period_ns = 1_000_000_000u32 / sample_rate;
    let mut smpl_chunk = Vec::with_capacity(68);
    smpl_chunk.extend_from_slice(b"smpl");
    smpl_chunk.extend_from_slice(&60u32.to_le_bytes());
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwManufacturer
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwProduct
    smpl_chunk.extend_from_slice(&sample_period_ns.to_le_bytes()); // dwSamplePeriod
    smpl_chunk.extend_from_slice(&60u32.to_le_bytes()); // dwMIDIUnityNote
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwMIDIPitchFraction
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwSMPTEFormat
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwSMPTEOffset
    smpl_chunk.extend_from_slice(&1u32.to_le_bytes()); // dwNumSampleLoops
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwSamplerData
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwIdentifier
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwType (forward)
    smpl_chunk.extend_from_slice(&dw_start.to_le_bytes()); // dwStart
    smpl_chunk.extend_from_slice(&dw_end.to_le_bytes()); // dwEnd
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwFraction
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwPlayCount (infinite)
    debug_assert_eq!(smpl_chunk.len(), 68);

    let comment = format!("LOOPSTART={loop_start} LOOPLENGTH={loop_length}\0");
    let icmt_bytes = comment.as_bytes();
    let icmt_size = u32::try_from(icmt_bytes.len())
        .map_err(|_| AppError::Encode("ICMT tag exceeds u32 length".to_string()))?;
    let icmt_pad = icmt_bytes.len() % 2;
    let list_body_size = 4u32
        .checked_add(8)
        .and_then(|v| v.checked_add(icmt_size))
        .and_then(|v| v.checked_add(icmt_pad as u32))
        .ok_or_else(|| AppError::Encode("LIST chunk size overflow".to_string()))?;

    let mut list_chunk = Vec::with_capacity(8 + list_body_size as usize);
    list_chunk.extend_from_slice(b"LIST");
    list_chunk.extend_from_slice(&list_body_size.to_le_bytes());
    list_chunk.extend_from_slice(b"INFO");
    list_chunk.extend_from_slice(b"ICMT");
    list_chunk.extend_from_slice(&icmt_size.to_le_bytes());
    list_chunk.extend_from_slice(icmt_bytes);
    if icmt_pad == 1 {
        list_chunk.push(0);
    }

    wav.reserve(smpl_chunk.len() + list_chunk.len());
    wav.extend_from_slice(&smpl_chunk);
    wav.extend_from_slice(&list_chunk);

    let new_riff_size = u32::try_from(wav.len() - 8)
        .map_err(|_| AppError::Encode("WAV file size exceeds RIFF 4 GiB limit".to_string()))?;
    wav[4..8].copy_from_slice(&new_riff_size.to_le_bytes());
    Ok(())
}

pub fn derive_split_export_names(base_name: &str) -> (String, String) {
    let trimmed = base_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(base_name);
    let raw_stem = trimmed
        .strip_suffix(".wav")
        .or_else(|| trimmed.strip_suffix(".WAV"))
        .unwrap_or(trimmed);

    let mut stem = raw_stem;
    loop {
        let lower = stem.to_ascii_lowercase();
        let next = if lower.ends_with("-seamless") {
            &stem[..stem.len() - "-seamless".len()]
        } else if lower.ends_with("-loop") {
            &stem[..stem.len() - "-loop".len()]
        } else if lower.ends_with("_seamless") {
            &stem[..stem.len() - "_seamless".len()]
        } else if lower.ends_with("_loop") {
            &stem[..stem.len() - "_loop".len()]
        } else {
            break;
        };
        if next.is_empty() {
            break;
        }
        stem = next;
    }
    let clean_stem = if stem.is_empty() { "audio" } else { stem };
    (format!("{clean_stem}-intro.wav"), format!("{clean_stem}-loop.wav"))
}

fn resolve_export_loop_start_frame(
    active: Option<&AudioData>,
    rendered: &crate::dsp::RenderedLoop,
) -> usize {
    let Some(active) = active else {
        return 0;
    };
    if active.sample_rate != rendered.sample_rate
        || active.channels.len() != rendered.channels.len()
        || active.frame_count() == 0
    {
        return 0;
    }
    let active_frames = active.frame_count();
    let sr = rendered.sample_rate as f64;
    let start_idx = ((rendered.source_start_sec.max(0.0) * sr).round() as usize).min(active_frames);
    if start_idx == 0 {
        return 0;
    }
    start_idx
        .saturating_add(rendered.fade_samples)
        .min(active_frames)
}

fn build_intro_channels(
    active: &AudioData,
    rendered: &crate::dsp::RenderedLoop,
    loop_start_frame: usize,
) -> Vec<Vec<f32>> {
    let sr = active.sample_rate.max(1) as usize;
    let ramp_max = (sr / 100).clamp(16, 512);
    active
        .channels
        .iter()
        .enumerate()
        .map(|(ci, ch)| {
            let mut intro: Vec<f32> = ch[..loop_start_frame]
                .iter()
                .map(|&v| if v.is_finite() { v } else { 0.0 })
                .collect();

            if loop_start_frame < ch.len() && !rendered.channels[ci].is_empty() {
                let src_next = if ch[loop_start_frame].is_finite() {
                    ch[loop_start_frame]
                } else {
                    0.0
                };
                let loop_first = rendered.channels[ci][0];
                let dc_delta = loop_first - src_next;
                if dc_delta.abs() > 1e-5 {
                    let ramp_len = intro.len().min(ramp_max);
                    let ramp_start = intro.len() - ramp_len;
                    for (k, sample) in intro[ramp_start..].iter_mut().enumerate() {
                        let t = (k + 1) as f32 / (ramp_len + 1) as f32;
                        let w = 0.5 - 0.5 * (std::f32::consts::PI * t).cos();
                        *sample = (*sample + dc_delta * w).clamp(-1.0, 1.0);
                    }
                }
            }
            intro
        })
        .collect()
}

pub fn export_loop_bytes(
    output_name: &str,
    active: Option<&AudioData>,
    rendered: Option<&crate::dsp::RenderedLoop>,
    format: WavFormat,
    mode: ExportMode,
) -> Result<(ExportResult, Vec<Vec<u8>>), AppError> {
    let (loop_channels, sample_rate, loop_start_frame) = match rendered {
        Some(r) => {
            let start_frame = resolve_export_loop_start_frame(active, r);
            (&r.channels, r.sample_rate, start_frame)
        }
        None => {
            let a = active.ok_or(AppError::NoLoopRendered)?;
            (&a.channels, a.sample_rate, 0)
        }
    };

    if loop_channels.is_empty() || loop_channels[0].is_empty() || sample_rate == 0 {
        return Err(AppError::Encode("No audio data to export".to_string()));
    }

    let loop_len = loop_channels[0].len() as u64;

    match mode {
        ExportMode::LoopOnly => {
            let mut bytes = export_wav_bytes(loop_channels, sample_rate, format)?;
            append_wav_loop_metadata_bytes(&mut bytes, sample_rate, 0, loop_len)?;
            Ok((
                ExportResult {
                    files: vec![output_name.to_string()],
                    loop_start_sample: 0,
                    loop_length_samples: loop_len,
                    sample_rate,
                },
                vec![bytes],
            ))
        }
        ExportMode::TaggedWav => {
            if loop_start_frame == 0 {
                let mut bytes = export_wav_bytes(loop_channels, sample_rate, format)?;
                append_wav_loop_metadata_bytes(&mut bytes, sample_rate, 0, loop_len)?;
                return Ok((
                    ExportResult {
                        files: vec![output_name.to_string()],
                        loop_start_sample: 0,
                        loop_length_samples: loop_len,
                        sample_rate,
                    },
                    vec![bytes],
                ));
            }

            let active_audio = active.ok_or(AppError::NoAudioLoaded)?;
            let rendered_loop = rendered.ok_or(AppError::NoLoopRendered)?;
            let intro_channels = build_intro_channels(active_audio, rendered_loop, loop_start_frame);
            let combined: Vec<Vec<f32>> = intro_channels
                .into_iter()
                .zip(loop_channels.iter())
                .map(|(mut intro, loop_ch)| {
                    intro.reserve(loop_ch.len());
                    intro.extend_from_slice(loop_ch);
                    intro
                })
                .collect();

            let mut bytes = export_wav_bytes(&combined, sample_rate, format)?;
            append_wav_loop_metadata_bytes(
                &mut bytes,
                sample_rate,
                loop_start_frame as u64,
                loop_len,
            )?;
            Ok((
                ExportResult {
                    files: vec![output_name.to_string()],
                    loop_start_sample: loop_start_frame as u64,
                    loop_length_samples: loop_len,
                    sample_rate,
                },
                vec![bytes],
            ))
        }
        ExportMode::SplitIntroLoop => {
            let (intro_name, loop_name) = derive_split_export_names(output_name);
            let mut file_names = Vec::with_capacity(2);
            let mut payloads = Vec::with_capacity(2);

            if loop_start_frame > 0 {
                let active_audio = active.ok_or(AppError::NoAudioLoaded)?;
                let rendered_loop = rendered.ok_or(AppError::NoLoopRendered)?;
                let intro_channels =
                    build_intro_channels(active_audio, rendered_loop, loop_start_frame);
                let intro_bytes = export_wav_bytes(&intro_channels, sample_rate, format)?;
                file_names.push(intro_name);
                payloads.push(intro_bytes);
            }

            let mut loop_bytes = export_wav_bytes(loop_channels, sample_rate, format)?;
            append_wav_loop_metadata_bytes(&mut loop_bytes, sample_rate, 0, loop_len)?;
            file_names.push(loop_name);
            payloads.push(loop_bytes);

            Ok((
                ExportResult {
                    files: file_names,
                    loop_start_sample: loop_start_frame as u64,
                    loop_length_samples: loop_len,
                    sample_rate,
                },
                payloads,
            ))
        }
    }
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

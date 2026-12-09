use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use hound::{SampleFormat as HoundSampleFormat, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};

pub use crate::decode::decode_audio_file;
use crate::error::AppError;

pub const DEFAULT_WAVEFORM_BUCKETS: usize = 1800;

// Fixed xorshift64 seed so 16-bit PCM TPDF dithering is reproducible across identical exports.
const TPDF_DITHER_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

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

#[inline]
pub(crate) fn finite_or_zero(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

pub(crate) fn path_metadata(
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

pub fn export_wav(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<(), AppError> {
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

    let file = File::create(path).map_err(|err| AppError::Encode(err.to_string()))?;
    let mut writer = WavWriter::new(BufWriter::new(file), spec)
        .map_err(|err| AppError::Encode(err.to_string()))?;

    match format {
        WavFormat::Pcm16 => {
            let mut rng: u64 = TPDF_DITHER_SEED;
            for frame_idx in 0..num_frames {
                for ch in channels {
                    let clamped = finite_or_zero(ch[frame_idx]).clamp(-1.0, 1.0) as f64;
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
                    let clamped = finite_or_zero(ch[frame_idx]).clamp(-1.0, 1.0) as f64;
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
                    writer
                        .write_sample(finite_or_zero(ch[frame_idx]))
                        .map_err(|err| AppError::Encode(err.to_string()))?;
                }
            }
        }
    }

    writer
        .finalize()
        .map_err(|err| AppError::Encode(err.to_string()))?;
    Ok(())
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

pub fn append_wav_loop_metadata(
    path: &Path,
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<(), AppError> {
    use std::fs::OpenOptions;
    use std::io::{Read, Seek, SeekFrom, Write};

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

    let loop_end_u64 = loop_start
        .checked_add(loop_length - 1)
        .ok_or_else(|| AppError::Encode("Loop end position overflow".to_string()))?;
    let dw_start = u32::try_from(loop_start).map_err(|_| {
        AppError::Encode("Loop start position exceeds RIFF WAV u32 limit".to_string())
    })?;
    let dw_end = u32::try_from(loop_end_u64).map_err(|_| {
        AppError::Encode("Loop end position exceeds RIFF WAV u32 limit".to_string())
    })?;

    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)
        .map_err(|err| AppError::Encode(format!("Failed to read RIFF WAV header: {err}")))?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError::Encode(
            "File is not a valid RIFF WAVE container".to_string(),
        ));
    }

    let existing_len = file.seek(SeekFrom::End(0))?;
    let pre_pad = (existing_len % 2) as usize;

    let sample_period_ns = 1_000_000_000u32 / sample_rate;
    let mut smpl_chunk = Vec::with_capacity(68);
    smpl_chunk.extend_from_slice(b"smpl");
    // RIFF smpl layout: 36-byte header + one 24-byte forward infinite loop entry at MIDI C4 (60).
    let smpl_fields: [u32; 16] = [
        60,
        0,
        0,
        sample_period_ns,
        60,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        dw_start,
        dw_end,
        0,
        0,
    ];
    for field in smpl_fields {
        smpl_chunk.extend_from_slice(&field.to_le_bytes());
    }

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

    let appended_len = pre_pad as u64 + smpl_chunk.len() as u64 + list_chunk.len() as u64;
    let new_total_len = existing_len
        .checked_add(appended_len)
        .ok_or_else(|| AppError::Encode("WAV file size overflow".to_string()))?;
    let new_riff_size = u32::try_from(new_total_len - 8)
        .map_err(|_| AppError::Encode("WAV file size exceeds RIFF 4 GiB limit".to_string()))?;

    if pre_pad == 1 {
        file.write_all(&[0u8])?;
    }
    file.write_all(&smpl_chunk)?;
    file.write_all(&list_chunk)?;

    file.seek(SeekFrom::Start(4))?;
    file.write_all(&new_riff_size.to_le_bytes())?;
    file.flush()?;
    Ok(())
}

pub fn derive_split_export_paths(base_path: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let raw_stem = base_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("audio");

    const SUFFIXES: [&str; 4] = ["-seamless", "-loop", "_seamless", "_loop"];
    let mut stem = raw_stem;
    while let Some(next) = SUFFIXES.iter().find_map(|suffix| {
        stem.len()
            .checked_sub(suffix.len())
            .filter(|&cut| stem.is_char_boundary(cut) && stem[cut..].eq_ignore_ascii_case(suffix))
            .map(|cut| &stem[..cut])
    }) {
        if next.is_empty() {
            break;
        }
        stem = next;
    }
    let clean_stem = if stem.is_empty() { "audio" } else { stem };

    let intro_name = format!("{clean_stem}-intro.wav");
    let loop_name = format!("{clean_stem}-loop.wav");

    match base_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            (parent.join(intro_name), parent.join(loop_name))
        }
        _ => (
            std::path::PathBuf::from(intro_name),
            std::path::PathBuf::from(loop_name),
        ),
    }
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
    // RenderedLoop starts at start_idx + fade_samples so the loop tail blends into the head.
    // Ending the intro at the same frame keeps both intro-to-loop and wraparound continuous.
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
                .map(|&v| finite_or_zero(v))
                .collect();

            if loop_start_frame < ch.len() && !rendered.channels[ci].is_empty() {
                let src_next = finite_or_zero(ch[loop_start_frame]);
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

fn write_tagged_loop(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
    loop_start_sample: u64,
    loop_length_samples: u64,
) -> Result<ExportResult, AppError> {
    export_wav(path, channels, sample_rate, format)?;
    append_wav_loop_metadata(path, sample_rate, loop_start_sample, loop_length_samples)?;
    Ok(ExportResult {
        files: vec![path.to_string_lossy().to_string()],
        loop_start_sample,
        loop_length_samples,
        sample_rate,
    })
}

pub fn export_loop_audio(
    output_path: &Path,
    active: Option<&AudioData>,
    rendered: Option<&crate::dsp::RenderedLoop>,
    format: WavFormat,
    mode: ExportMode,
) -> Result<ExportResult, AppError> {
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
            write_tagged_loop(output_path, loop_channels, sample_rate, format, 0, loop_len)
        }
        ExportMode::TaggedWav if loop_start_frame == 0 => {
            write_tagged_loop(output_path, loop_channels, sample_rate, format, 0, loop_len)
        }
        ExportMode::TaggedWav => {
            let active_audio = active.ok_or(AppError::NoAudioLoaded)?;
            let rendered_loop = rendered.ok_or(AppError::NoLoopRendered)?;
            let combined: Vec<Vec<f32>> =
                build_intro_channels(active_audio, rendered_loop, loop_start_frame)
                    .into_iter()
                    .zip(loop_channels.iter())
                    .map(|(mut intro, loop_ch)| {
                        intro.reserve(loop_ch.len());
                        intro.extend_from_slice(loop_ch);
                        intro
                    })
                    .collect();

            write_tagged_loop(
                output_path,
                &combined,
                sample_rate,
                format,
                loop_start_frame as u64,
                loop_len,
            )
        }
        ExportMode::SplitIntroLoop => {
            let (intro_path, loop_path) = derive_split_export_paths(output_path);
            let mut files = Vec::with_capacity(2);

            if loop_start_frame > 0 {
                let active_audio = active.ok_or(AppError::NoAudioLoaded)?;
                let rendered_loop = rendered.ok_or(AppError::NoLoopRendered)?;
                let intro_channels =
                    build_intro_channels(active_audio, rendered_loop, loop_start_frame);
                export_wav(&intro_path, &intro_channels, sample_rate, format)?;
                files.push(intro_path.to_string_lossy().to_string());
            }

            export_wav(&loop_path, loop_channels, sample_rate, format)?;
            append_wav_loop_metadata(&loop_path, sample_rate, 0, loop_len)?;
            files.push(loop_path.to_string_lossy().to_string());

            Ok(ExportResult {
                files,
                loop_start_sample: loop_start_frame as u64,
                loop_length_samples: loop_len,
                sample_rate,
            })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct WavLoopMetadata {
        sample_period_ns: u32,
        midi_unity_note: u32,
        loop_type: u32,
        loop_start: u32,
        loop_end: u32,
        play_count: u32,
        info_comment: Option<String>,
    }

    fn read_wav_loop_metadata(path: &Path) -> Result<Option<WavLoopMetadata>, AppError> {
        use std::io::{Read, Seek, SeekFrom};

        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < 12 {
            return Err(AppError::Decode(
                "WAV file is too short for a RIFF header".to_string(),
            ));
        }

        let mut header = [0u8; 12];
        file.read_exact(&mut header)?;
        if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
            return Err(AppError::Decode("Invalid RIFF WAVE header".to_string()));
        }
        let riff_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;
        if riff_size + 8 != file_len {
            return Err(AppError::Decode(format!(
                "RIFF size ({}) does not match file size ({})",
                riff_size + 8,
                file_len
            )));
        }

        let mut pos = 12u64;
        let mut smpl_meta: Option<WavLoopMetadata> = None;
        let mut info_comment: Option<String> = None;

        while pos + 8 <= file_len {
            file.seek(SeekFrom::Start(pos))?;
            let mut chunk_hdr = [0u8; 8];
            file.read_exact(&mut chunk_hdr)?;
            let chunk_id = &chunk_hdr[0..4];
            let chunk_size =
                u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]) as u64;
            let data_start = pos + 8;
            let data_end = data_start
                .checked_add(chunk_size)
                .ok_or_else(|| AppError::Decode("WAV chunk offset overflow".to_string()))?;
            if data_end > file_len {
                return Err(AppError::Decode(
                    "WAV chunk size extends past end of file".to_string(),
                ));
            }

            if chunk_id == b"smpl" && chunk_size >= 60 {
                let mut body = [0u8; 60];
                file.read_exact(&mut body)?;
                let read_u32 = |off: usize| -> u32 {
                    u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]])
                };
                let num_loops = read_u32(28);
                if num_loops >= 1 {
                    smpl_meta = Some(WavLoopMetadata {
                        sample_period_ns: read_u32(8),
                        midi_unity_note: read_u32(12),
                        loop_type: read_u32(40),
                        loop_start: read_u32(44),
                        loop_end: read_u32(48),
                        play_count: read_u32(56),
                        info_comment: None,
                    });
                }
            } else if chunk_id == b"LIST" && chunk_size >= 4 {
                let mut list_type = [0u8; 4];
                file.read_exact(&mut list_type)?;
                if &list_type == b"INFO" {
                    let mut sub_pos = data_start + 4;
                    while sub_pos + 8 <= data_end {
                        file.seek(SeekFrom::Start(sub_pos))?;
                        let mut sub_hdr = [0u8; 8];
                        file.read_exact(&mut sub_hdr)?;
                        let sub_id = &sub_hdr[0..4];
                        let sub_size = u32::from_le_bytes([
                            sub_hdr[4], sub_hdr[5], sub_hdr[6], sub_hdr[7],
                        ]) as u64;
                        let sub_data_start = sub_pos + 8;
                        let sub_data_end = sub_data_start + sub_size;
                        if sub_data_end > data_end {
                            break;
                        }
                        if sub_id == b"ICMT" {
                            let mut text_buf = vec![0u8; sub_size as usize];
                            file.read_exact(&mut text_buf)?;
                            while text_buf.last() == Some(&0) {
                                text_buf.pop();
                            }
                            info_comment = Some(String::from_utf8_lossy(&text_buf).into_owned());
                        }
                        sub_pos = sub_data_end + (sub_size % 2);
                    }
                }
            }

            pos = data_end + (chunk_size % 2);
        }

        if let Some(mut meta) = smpl_meta {
            meta.info_comment = info_comment;
            Ok(Some(meta))
        } else {
            Ok(None)
        }
    }

    fn temp_wav_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "seamforge_test_{}_{}_{}.wav",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ))
    }

    #[test]
    fn trim_audio_preserves_exact_samples_and_sample_rate() {
        let sr = 48_000u32;
        let frames = sr as usize;
        let left: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.5)
            .collect();
        let right: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 660.0 * i as f64 / sr as f64).cos() as f32 * 0.4)
            .collect();

        let data = AudioData {
            channels: vec![left.clone(), right.clone()],
            sample_rate: sr,
            duration: 1.0,
            file_name: "test.wav".to_string(),
            file_path: "test.wav".to_string(),
            bit_depth: Some(24),
            format_label: "WAV".to_string(),
        };

        let trimmed = trim_audio(&data, 0.25, 0.75).expect("trim should succeed");
        assert_eq!(trimmed.sample_rate, sr);
        assert_eq!(trimmed.channels.len(), 2);
        assert_eq!(trimmed.frame_count(), 24_000);
        assert!((trimmed.duration - 0.5).abs() < 1e-6);
        assert_eq!(trimmed.channels[0], left[12_000..36_000]);
        assert_eq!(trimmed.channels[1], right[12_000..36_000]);

        assert!(trim_audio(&data, 0.6, 0.4).is_err());
    }

    #[test]
    fn compute_waveform_peaks_clamps_and_captures_extrema() {
        let mut ch0 = vec![0.0f32; 1000];
        let mut ch1 = vec![0.0f32; 1000];
        ch0[150] = 0.85;
        ch1[151] = -0.92;
        ch0[800] = 1.5;

        let peaks = compute_waveform_peaks(&[ch0, ch1], 100);
        assert_eq!(peaks.len(), 100);
        assert!((peaks[15][0] - (-0.92)).abs() < 1e-5);
        assert!((peaks[15][1] - 0.85).abs() < 1e-5);
        assert_eq!(peaks[80][1], 1.0);
    }

    #[test]
    fn export_wav_and_decode_roundtrip_all_formats() {
        let sr = 48_000u32;
        let frames = 4800usize;
        let left: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 330.0 * i as f64 / sr as f64).sin() as f32 * 0.7)
            .collect();
        let right: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 550.0 * i as f64 / sr as f64).cos() as f32 * 0.6)
            .collect();
        let channels = vec![left, right];

        for (format, tol, tag) in [
            (WavFormat::Pcm16, 2.0e-4f32, "pcm16"),
            (WavFormat::Pcm24, 5.0e-6f32, "pcm24"),
            (WavFormat::Float32, 1.0e-6f32, "f32"),
        ] {
            let path = temp_wav_path(tag);
            export_wav(&path, &channels, sr, format).expect("export should succeed");
            let decoded = decode_audio_file(&path).expect("decode should succeed");
            let _ = std::fs::remove_file(&path);

            assert_eq!(decoded.sample_rate, sr, "sample rate mismatch for {tag}");
            assert_eq!(decoded.channels.len(), 2, "channel count mismatch for {tag}");
            assert_eq!(
                decoded.frame_count(),
                frames,
                "frame count mismatch for {tag}"
            );

            let mut max_err = 0.0f32;
            for c in 0..2 {
                for i in 0..frames {
                    let err = (decoded.channels[c][i] - channels[c][i]).abs();
                    if err > max_err {
                        max_err = err;
                    }
                }
            }
            assert!(
                max_err <= tol,
                "roundtrip error {max_err} exceeded tolerance {tol} for {tag}"
            );
        }

        let p1 = temp_wav_path("pcm16_det_a");
        let p2 = temp_wav_path("pcm16_det_b");
        export_wav(&p1, &channels, sr, WavFormat::Pcm16).expect("export a");
        export_wav(&p2, &channels, sr, WavFormat::Pcm16).expect("export b");
        let bytes1 = std::fs::read(&p1).expect("read a");
        let bytes2 = std::fs::read(&p2).expect("read b");
        let _ = std::fs::remove_file(&p1);
        let _ = std::fs::remove_file(&p2);
        assert_eq!(bytes1, bytes2, "PCM16 TPDF dithering must be deterministic");
    }

    #[test]
    fn wav_loop_metadata_roundtrip_all_formats_and_odd_mono_24bit() {
        let sr = 48_000u32;
        let frames = 2400usize;
        let left: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.65)
            .collect();
        let right: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 330.0 * i as f64 / sr as f64).cos() as f32 * 0.55)
            .collect();
        let stereo = vec![left, right];

        for (format, tag, start, len) in [
            (WavFormat::Pcm16, "meta_pcm16", 0u64, frames as u64),
            (WavFormat::Pcm24, "meta_pcm24", 400u64, 2000u64),
            (WavFormat::Float32, "meta_f32", 123u64, 2277u64),
        ] {
            let path = temp_wav_path(tag);
            export_wav(&path, &stereo, sr, format).expect("export wav");
            append_wav_loop_metadata(&path, sr, start, len).expect("append loop metadata");

            let meta = read_wav_loop_metadata(&path)
                .expect("read metadata")
                .expect("smpl chunk should exist");
            assert_eq!(meta.sample_period_ns, 1_000_000_000u32 / sr);
            assert_eq!(meta.midi_unity_note, 60);
            assert_eq!(meta.loop_type, 0);
            assert_eq!(meta.loop_start, start as u32);
            assert_eq!(meta.loop_end, (start + len - 1) as u32);
            assert_eq!(meta.play_count, 0);
            assert_eq!(
                meta.info_comment.as_deref(),
                Some(format!("LOOPSTART={start} LOOPLENGTH={len}").as_str())
            );

            let decoded = decode_audio_file(&path).expect("tagged wav must decode cleanly");
            let _ = std::fs::remove_file(&path);
            assert_eq!(decoded.sample_rate, sr);
            assert_eq!(decoded.channels.len(), 2);
            assert_eq!(decoded.frame_count(), frames);
        }

        // Odd byte count in the data chunk exercises RIFF word-alignment padding.
        let odd_frames = 101usize;
        let mono: Vec<f32> = (0..odd_frames)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin() as f32 * 0.5)
            .collect();
        let odd_path = temp_wav_path("meta_mono24_odd");
        export_wav(&odd_path, &[mono], 44_100, WavFormat::Pcm24).expect("export odd mono 24-bit");
        append_wav_loop_metadata(&odd_path, 44_100, 10, 91).expect("append on odd data chunk");

        let odd_meta = read_wav_loop_metadata(&odd_path)
            .expect("read odd metadata")
            .expect("smpl chunk present");
        assert_eq!(odd_meta.sample_period_ns, 1_000_000_000u32 / 44_100);
        assert_eq!(odd_meta.loop_start, 10);
        assert_eq!(odd_meta.loop_end, 100);
        assert_eq!(
            odd_meta.info_comment.as_deref(),
            Some("LOOPSTART=10 LOOPLENGTH=91")
        );

        let decoded_odd = decode_audio_file(&odd_path).expect("decode odd mono 24-bit tagged wav");
        let _ = std::fs::remove_file(&odd_path);
        assert_eq!(decoded_odd.sample_rate, 44_100);
        assert_eq!(decoded_odd.channels.len(), 1);
        assert_eq!(decoded_odd.frame_count(), odd_frames);
    }

    #[test]
    fn derive_split_export_paths_strips_suffixes_cleanly() {
        let cases = [
            (
                "boss-theme-seamless.wav",
                "boss-theme-intro.wav",
                "boss-theme-loop.wav",
            ),
            (
                "boss-theme-loop.wav",
                "boss-theme-intro.wav",
                "boss-theme-loop.wav",
            ),
            (
                "boss_theme_LOOP.wav",
                "boss_theme-intro.wav",
                "boss_theme-loop.wav",
            ),
            ("boss-seamless-loop.wav", "boss-intro.wav", "boss-loop.wav"),
            ("battle.wav", "battle-intro.wav", "battle-loop.wav"),
            (
                "музыка-seamless.wav",
                "музыка-intro.wav",
                "музыка-loop.wav",
            ),
        ];

        for (input, expected_intro, expected_loop) in cases {
            let dir = std::path::Path::new("exports");
            let (intro, lp) = derive_split_export_paths(&dir.join(input));
            assert_eq!(intro, dir.join(expected_intro), "intro path for {input}");
            assert_eq!(lp, dir.join(expected_loop), "loop path for {input}");
        }
    }

    #[test]
    fn export_loop_audio_guarantees_sample_continuity_across_all_modes() {
        use crate::dsp::{CrossfadeCurve, render_seamless_loop};

        let sr = 48_000u32;
        let total_frames = sr as usize;
        // Integer cycles over the loop period give an exact analytic discontinuity bound.
        let f_l = 100.0;
        let f_r = 200.0;
        let left: Vec<f32> = (0..total_frames)
            .map(|i| (2.0 * PI * f_l * i as f64 / sr as f64).sin() as f32 * 0.6)
            .collect();
        let right: Vec<f32> = (0..total_frames)
            .map(|i| (2.0 * PI * f_r * i as f64 / sr as f64).cos() as f32 * 0.5)
            .collect();

        let active = AudioData {
            channels: vec![left, right],
            sample_rate: sr,
            duration: 1.0,
            file_name: "theme.wav".to_string(),
            file_path: "theme.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };

        let rendered = render_seamless_loop(
            &active.channels,
            sr,
            0.25,
            0.75,
            40.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render loop");
        assert_eq!(rendered.fade_samples, 1920);
        assert_eq!(rendered.channels[0].len(), 22_080);

        let p_loop = temp_wav_path("mode_loop_only");
        let res_loop = export_loop_audio(
            &p_loop,
            Some(&active),
            Some(&rendered),
            WavFormat::Float32,
            ExportMode::LoopOnly,
        )
        .expect("LoopOnly export");
        assert_eq!(res_loop.files.len(), 1);
        assert_eq!(res_loop.loop_start_sample, 0);
        assert_eq!(res_loop.loop_length_samples, 22_080);
        let meta_loop = read_wav_loop_metadata(&p_loop).unwrap().unwrap();
        assert_eq!(meta_loop.loop_start, 0);
        assert_eq!(meta_loop.loop_end, 22_079);
        assert_eq!(
            meta_loop.info_comment.as_deref(),
            Some("LOOPSTART=0 LOOPLENGTH=22080")
        );
        let dec_loop = decode_audio_file(&p_loop).expect("decode LoopOnly");
        let _ = std::fs::remove_file(&p_loop);
        assert_eq!(dec_loop.frame_count(), 22_080);

        let p_tagged = temp_wav_path("mode_tagged");
        let res_tagged = export_loop_audio(
            &p_tagged,
            Some(&active),
            Some(&rendered),
            WavFormat::Float32,
            ExportMode::TaggedWav,
        )
        .expect("TaggedWav export");
        assert_eq!(res_tagged.files.len(), 1);
        assert_eq!(res_tagged.loop_start_sample, 13_920);
        assert_eq!(res_tagged.loop_length_samples, 22_080);
        let meta_tagged = read_wav_loop_metadata(&p_tagged).unwrap().unwrap();
        assert_eq!(meta_tagged.loop_start, 13_920);
        assert_eq!(meta_tagged.loop_end, 35_999);
        assert_eq!(
            meta_tagged.info_comment.as_deref(),
            Some("LOOPSTART=13920 LOOPLENGTH=22080")
        );
        let dec_tagged = decode_audio_file(&p_tagged).expect("decode TaggedWav");
        let _ = std::fs::remove_file(&p_tagged);
        assert_eq!(dec_tagged.frame_count(), 36_000);

        let expected_step_l = (2.0 * PI * f_l / sr as f64 * 0.6) as f32 + 1e-4;
        let expected_step_r = (2.0 * PI * f_r / sr as f64 * 0.5) as f32 + 1e-4;
        let intro_junc_l = (dec_tagged.channels[0][13_920] - dec_tagged.channels[0][13_919]).abs();
        let intro_junc_r = (dec_tagged.channels[1][13_920] - dec_tagged.channels[1][13_919]).abs();
        assert!(
            intro_junc_l <= expected_step_l,
            "Intro->Loop L discontinuity: {intro_junc_l} > {expected_step_l}"
        );
        assert!(
            intro_junc_r <= expected_step_r,
            "Intro->Loop R discontinuity: {intro_junc_r} > {expected_step_r}"
        );

        let wrap_junc_l = (dec_tagged.channels[0][13_920] - dec_tagged.channels[0][35_999]).abs();
        let wrap_junc_r = (dec_tagged.channels[1][13_920] - dec_tagged.channels[1][35_999]).abs();
        assert!(
            wrap_junc_l <= expected_step_l,
            "LoopEnd->LoopStart L discontinuity: {wrap_junc_l} > {expected_step_l}"
        );
        assert!(
            wrap_junc_r <= expected_step_r,
            "LoopEnd->LoopStart R discontinuity: {wrap_junc_r} > {expected_step_r}"
        );

        let base_split = temp_wav_path("mode_split-seamless");
        let res_split = export_loop_audio(
            &base_split,
            Some(&active),
            Some(&rendered),
            WavFormat::Float32,
            ExportMode::SplitIntroLoop,
        )
        .expect("SplitIntroLoop export");
        assert_eq!(res_split.files.len(), 2);
        assert!(res_split.files[0].ends_with("-intro.wav"));
        assert!(res_split.files[1].ends_with("-loop.wav"));
        assert!(!res_split.files[1].ends_with("-seamless-loop.wav"));

        let intro_path = Path::new(&res_split.files[0]);
        let loop_path = Path::new(&res_split.files[1]);
        assert!(
            read_wav_loop_metadata(intro_path).unwrap().is_none(),
            "intro file should not carry smpl loop metadata"
        );
        let split_loop_meta = read_wav_loop_metadata(loop_path).unwrap().unwrap();
        assert_eq!(split_loop_meta.loop_start, 0);
        assert_eq!(split_loop_meta.loop_end, 22_079);

        let dec_intro = decode_audio_file(intro_path).expect("decode split intro");
        let dec_split_loop = decode_audio_file(loop_path).expect("decode split loop");
        let _ = std::fs::remove_file(intro_path);
        let _ = std::fs::remove_file(loop_path);
        assert_eq!(dec_intro.frame_count(), 13_920);
        assert_eq!(dec_split_loop.frame_count(), 22_080);

        let split_junc_l =
            (dec_split_loop.channels[0][0] - dec_intro.channels[0][dec_intro.frame_count() - 1])
                .abs();
        assert!(
            split_junc_l <= expected_step_l,
            "Split Intro->Loop discontinuity: {split_junc_l} > {expected_step_l}"
        );

        let rendered_zero = render_seamless_loop(
            &active.channels,
            sr,
            0.0,
            0.5,
            40.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render zero-start loop");
        let p_zero_tagged = temp_wav_path("mode_zero_tagged");
        let res_zero_tagged = export_loop_audio(
            &p_zero_tagged,
            Some(&active),
            Some(&rendered_zero),
            WavFormat::Float32,
            ExportMode::TaggedWav,
        )
        .expect("zero-start TaggedWav");
        assert_eq!(res_zero_tagged.loop_start_sample, 0);
        assert_eq!(
            res_zero_tagged.loop_length_samples,
            rendered_zero.channels[0].len() as u64
        );
        let meta_zero = read_wav_loop_metadata(&p_zero_tagged).unwrap().unwrap();
        assert_eq!(meta_zero.loop_start, 0);
        let _ = std::fs::remove_file(&p_zero_tagged);

        let p_zero_split = temp_wav_path("mode_zero_split-loop");
        let res_zero_split = export_loop_audio(
            &p_zero_split,
            Some(&active),
            Some(&rendered_zero),
            WavFormat::Float32,
            ExportMode::SplitIntroLoop,
        )
        .expect("zero-start SplitIntroLoop");
        assert_eq!(res_zero_split.files.len(), 1);
        assert!(res_zero_split.files[0].ends_with("-loop.wav"));
        assert!(!res_zero_split.files[0].ends_with("-loop-loop.wav"));
        let _ = std::fs::remove_file(&res_zero_split.files[0]);
    }

    #[test]
    fn export_loop_audio_handles_dc_offset_smoothly_at_intro_junction() {
        use crate::dsp::{CrossfadeCurve, render_seamless_loop};

        let sr = 48_000u32;
        let total_frames = sr as usize;
        let ch: Vec<f32> = (0..total_frames)
            .map(|i| 0.25 + (2.0 * PI * 100.0 * i as f64 / sr as f64).sin() as f32 * 0.4)
            .collect();
        let active = AudioData {
            channels: vec![ch],
            sample_rate: sr,
            duration: 1.0,
            file_name: "dc.wav".to_string(),
            file_path: "dc.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let rendered = render_seamless_loop(
            &active.channels,
            sr,
            0.25,
            0.75,
            40.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render dc loop");

        let path = temp_wav_path("dc_tagged");
        let res = export_loop_audio(
            &path,
            Some(&active),
            Some(&rendered),
            WavFormat::Float32,
            ExportMode::TaggedWav,
        )
        .expect("dc TaggedWav");
        let decoded = decode_audio_file(&path).expect("decode dc TaggedWav");
        let _ = std::fs::remove_file(&path);

        let j = res.loop_start_sample as usize;
        let jump = (decoded.channels[0][j] - decoded.channels[0][j - 1]).abs();
        assert!(
            jump < 0.015,
            "DC-biased TaggedWav should transition smoothly at Intro->Loop junction, got jump={jump}"
        );
    }
}

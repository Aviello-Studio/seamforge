use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Cursor, Seek, Write};
use std::path::Path;

use hound::{SampleFormat as HoundSampleFormat, WavSpec, WavWriter};

use super::WavFormat;
use super::riff_meta::append_wav_loop_metadata_io;
use crate::error::AppError;
use crate::model::finite_or_zero;

// Fixed xorshift64 seed so 16-bit PCM TPDF dithering is reproducible across identical exports.
const TPDF_DITHER_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

fn validate_wav_spec(
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<(WavSpec, usize), AppError> {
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
    Ok((spec, num_frames))
}

fn encode_wav_samples<W: Write + Seek>(
    sink: W,
    spec: WavSpec,
    channels: &[Vec<f32>],
    num_frames: usize,
    format: WavFormat,
) -> Result<(), AppError> {
    let mut writer = WavWriter::new(sink, spec).map_err(|err| AppError::Encode(err.to_string()))?;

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
            // No dither for 24-bit: quantization noise sits near -144 dBFS, far below any
            // audible playback noise floor, so dither would only add noise.
            for frame_idx in 0..num_frames {
                for ch in channels {
                    let clamped = finite_or_zero(ch[frame_idx]).clamp(-1.0, 1.0) as f64;
                    let quantized = (clamped * 8_388_607.0)
                        .round()
                        .clamp(-8_388_608.0, 8_388_607.0)
                        as i32;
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

pub fn export_wav(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<(), AppError> {
    let (spec, num_frames) = validate_wav_spec(channels, sample_rate, format)?;
    let file = File::create(path).map_err(|err| AppError::Encode(err.to_string()))?;
    encode_wav_samples(BufWriter::new(file), spec, channels, num_frames, format)
}

pub fn export_wav_bytes(
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<Vec<u8>, AppError> {
    let (spec, num_frames) = validate_wav_spec(channels, sample_rate, format)?;
    let bytes_per_sample = (spec.bits_per_sample as usize) / 8;
    let est_bytes = 44usize
        .saturating_add(
            num_frames
                .saturating_mul(spec.channels as usize)
                .saturating_mul(bytes_per_sample),
        )
        .saturating_add(128);
    let mut cursor = Cursor::new(Vec::with_capacity(est_bytes));
    encode_wav_samples(&mut cursor, spec, channels, num_frames, format)?;
    Ok(cursor.into_inner())
}

pub(super) fn export_wav_with_optional_tags(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
    loop_tags: Option<(u64, u64)>,
) -> Result<(), AppError> {
    let (spec, num_frames) = validate_wav_spec(channels, sample_rate, format)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|err| AppError::Encode(err.to_string()))?;
    let mut buf_writer = BufWriter::new(file);
    encode_wav_samples(&mut buf_writer, spec, channels, num_frames, format)?;
    let mut file = buf_writer
        .into_inner()
        .map_err(|err| AppError::Encode(err.into_error().to_string()))?;
    if let Some((loop_start, loop_len)) = loop_tags {
        append_wav_loop_metadata_io(&mut file, sample_rate, loop_start, loop_len)?;
    }
    Ok(())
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

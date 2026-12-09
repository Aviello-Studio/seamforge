use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hound::{SampleFormat as HoundSampleFormat, WavReader, WavSpec, WavWriter};

use super::primitives::DeterministicRng;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavEncoding {
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}

#[derive(Debug)]
pub struct FixtureError(pub String);

impl fmt::Display for FixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixtureError: {}", self.0)
    }
}

impl Error for FixtureError {}

impl From<std::io::Error> for FixtureError {
    fn from(err: std::io::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<hound::Error> for FixtureError {
    fn from(err: hound::Error) -> Self {
        Self(err.to_string())
    }
}

#[derive(Debug)]
pub struct TempWav {
    path: PathBuf,
    sample_rate: u32,
    channels: usize,
    frames: usize,
    encoding: WavEncoding,
    delete_on_drop: bool,
}

impl TempWav {
    pub fn write(
        prefix: &str,
        channels: &[Vec<f32>],
        sample_rate: u32,
        encoding: WavEncoding,
    ) -> Result<Self, FixtureError> {
        Self::write_with_seed(
            prefix,
            channels,
            sample_rate,
            encoding,
            0x9E37_79B9_7F4A_7C15,
        )
    }

    pub fn write_with_seed(
        prefix: &str,
        channels: &[Vec<f32>],
        sample_rate: u32,
        encoding: WavEncoding,
        dither_seed: u64,
    ) -> Result<Self, FixtureError> {
        if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
            return Err(FixtureError("cannot write empty WAV buffer".to_string()));
        }
        let frames = channels[0].len();
        if channels.iter().any(|c| c.len() != frames) {
            return Err(FixtureError("channel length mismatch".to_string()));
        }

        let safe_prefix: String = prefix
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sf_e2e_{}_{}_{}.wav",
            safe_prefix,
            std::process::id(),
            id
        ));

        let (bits_per_sample, sample_format) = match encoding {
            WavEncoding::Pcm16 => (16, HoundSampleFormat::Int),
            WavEncoding::Pcm24 => (24, HoundSampleFormat::Int),
            WavEncoding::Pcm32 => (32, HoundSampleFormat::Int),
            WavEncoding::Float32 => (32, HoundSampleFormat::Float),
        };
        let spec = WavSpec {
            channels: u16::try_from(channels.len())
                .map_err(|_| FixtureError("too many channels".to_string()))?,
            sample_rate,
            bits_per_sample,
            sample_format,
        };

        let file = File::create(&path)?;
        let mut buf = BufWriter::with_capacity(262_144, file);

        // Write stereo PCM16 in chunks to avoid per-sample hound overhead in debug builds.
        if encoding == WavEncoding::Pcm16
            && channels.len() == 2
            && frames.saturating_mul(4) <= (u32::MAX as usize - 36)
        {
            write_fast_stereo_pcm16(&mut buf, channels, frames, sample_rate, dither_seed)?;
        } else {
            write_hound_samples(buf, spec, channels, frames, encoding, dither_seed)?;
        }

        Ok(Self {
            path,
            sample_rate,
            channels: channels.len(),
            frames,
            encoding,
            delete_on_drop: true,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn duration_sec(&self) -> f64 {
        self.frames as f64 / self.sample_rate as f64
    }

    pub fn encoding(&self) -> WavEncoding {
        self.encoding
    }

    pub fn set_delete_on_drop(&mut self, delete: bool) {
        self.delete_on_drop = delete;
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        if self.delete_on_drop {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn write_fast_stereo_pcm16(
    buf: &mut BufWriter<File>,
    channels: &[Vec<f32>],
    frames: usize,
    sample_rate: u32,
    dither_seed: u64,
) -> Result<(), FixtureError> {
    use std::io::Write;

    let data_bytes = (frames * 4) as u32;
    let riff_size = 36u32 + data_bytes;
    let byte_rate = sample_rate * 4;
    let mut hdr = [0u8; 44];
    hdr[0..4].copy_from_slice(b"RIFF");
    hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
    hdr[8..12].copy_from_slice(b"WAVE");
    hdr[12..16].copy_from_slice(b"fmt ");
    hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
    hdr[20..22].copy_from_slice(&1u16.to_le_bytes());
    hdr[22..24].copy_from_slice(&2u16.to_le_bytes());
    hdr[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    hdr[32..34].copy_from_slice(&4u16.to_le_bytes());
    hdr[34..36].copy_from_slice(&16u16.to_le_bytes());
    hdr[36..40].copy_from_slice(b"data");
    hdr[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    buf.write_all(&hdr)?;

    let ch0 = &channels[0];
    let ch1 = &channels[1];
    let mut rng_state = dither_seed ^ 0x9E37_79B9_7F4A_7C15;
    if rng_state == 0 {
        rng_state = 0x9E37_79B9_7F4A_7C15;
    }
    let mut quantize = |s: f32| -> i16 {
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        let tpdf = ((rng_state >> 48) as i64) - (((rng_state >> 32) & 0xFFFF) as i64);
        if s.is_finite() {
            let scaled = (s.clamp(-1.0, 1.0) as f64 * (32_767.0 * 65_536.0)) as i64;
            ((scaled + tpdf + 32_768) >> 16).clamp(-32_768, 32_767) as i16
        } else {
            0
        }
    };
    let mut chunk = [0u8; 65_536];
    let mut pos = 0usize;
    for i in 0..frames {
        let b0 = quantize(ch0[i]).to_le_bytes();
        let b1 = quantize(ch1[i]).to_le_bytes();
        chunk[pos..pos + 2].copy_from_slice(&b0);
        chunk[pos + 2..pos + 4].copy_from_slice(&b1);
        pos += 4;
        if pos == chunk.len() {
            buf.write_all(&chunk)?;
            pos = 0;
        }
    }
    if pos > 0 {
        buf.write_all(&chunk[..pos])?;
    }
    buf.flush()?;
    Ok(())
}

fn write_hound_samples(
    buf: BufWriter<File>,
    spec: WavSpec,
    channels: &[Vec<f32>],
    frames: usize,
    encoding: WavEncoding,
    dither_seed: u64,
) -> Result<(), FixtureError> {
    let mut writer = WavWriter::new(buf, spec)?;

    match encoding {
        WavEncoding::Pcm16 => {
            let mut rng = DeterministicRng::new(dither_seed);
            for i in 0..frames {
                for ch in channels {
                    let s = ch[i];
                    let clamped = if s.is_finite() {
                        s.clamp(-1.0, 1.0) as f64
                    } else {
                        0.0
                    };
                    let dither = (rng.next_f64() - rng.next_f64()) / 32_768.0;
                    let q = ((clamped + dither) * 32_767.0)
                        .round()
                        .clamp(-32_768.0, 32_767.0) as i16;
                    writer.write_sample(q)?;
                }
            }
        }
        WavEncoding::Pcm24 => {
            for i in 0..frames {
                for ch in channels {
                    let s = ch[i];
                    let clamped = if s.is_finite() {
                        s.clamp(-1.0, 1.0) as f64
                    } else {
                        0.0
                    };
                    let q = (clamped * 8_388_607.0)
                        .round()
                        .clamp(-8_388_608.0, 8_388_607.0) as i32;
                    writer.write_sample(q)?;
                }
            }
        }
        WavEncoding::Pcm32 => {
            for i in 0..frames {
                for ch in channels {
                    let s = ch[i];
                    let clamped = if s.is_finite() {
                        s.clamp(-1.0, 1.0) as f64
                    } else {
                        0.0
                    };
                    let q = (clamped * 2_147_483_647.0)
                        .round()
                        .clamp(-2_147_483_648.0, 2_147_483_647.0)
                        as i32;
                    writer.write_sample(q)?;
                }
            }
        }
        WavEncoding::Float32 => {
            for i in 0..frames {
                for ch in channels {
                    let s = ch[i];
                    let val = if s.is_finite() { s } else { 0.0 };
                    writer.write_sample(val)?;
                }
            }
        }
    }

    writer.finalize()?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DecodedWav {
    pub channels: Vec<Vec<f32>>,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub encoding: WavEncoding,
    pub frames: usize,
    pub duration_sec: f64,
}

pub fn read_wav(path: &Path) -> Result<DecodedWav, FixtureError> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let num_ch = spec.channels.max(1) as usize;
    let sr = spec.sample_rate;
    let total_samples = reader.len() as usize;
    let est_frames = total_samples / num_ch;
    let mut channels = vec![Vec::with_capacity(est_frames); num_ch];

    let encoding = match (spec.sample_format, spec.bits_per_sample) {
        (HoundSampleFormat::Int, 16) => {
            for (idx, sample) in reader.samples::<i16>().enumerate() {
                let s = sample? as f32 / 32_768.0;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm16
        }
        (HoundSampleFormat::Int, 24) => {
            for (idx, sample) in reader.samples::<i32>().enumerate() {
                let s = sample? as f32 / 8_388_608.0;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm24
        }
        (HoundSampleFormat::Int, 32) => {
            for (idx, sample) in reader.samples::<i32>().enumerate() {
                let s = (sample? as f64 / 2_147_483_648.0) as f32;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm32
        }
        (HoundSampleFormat::Float, 32) => {
            for (idx, sample) in reader.samples::<f32>().enumerate() {
                channels[idx % num_ch].push(sample?);
            }
            WavEncoding::Float32
        }
        (fmt, bits) => {
            return Err(FixtureError(format!(
                "unsupported WAV format: {:?} {} bits",
                fmt, bits
            )));
        }
    };

    let frames = channels.first().map_or(0, Vec::len);
    Ok(DecodedWav {
        channels,
        sample_rate: sr,
        bits_per_sample: spec.bits_per_sample,
        encoding,
        frames,
        duration_sec: frames as f64 / sr.max(1) as f64,
    })
}

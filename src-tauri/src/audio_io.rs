use std::fs::File;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use hound::{SampleFormat as HoundSampleFormat, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::codecs::{CodecParameters, audio::AudioDecoderOptions};
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::error::AppError;

static CODEC_REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();

fn symphonia_codec_registry() -> &'static CodecRegistry {
    CODEC_REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    })
}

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

pub fn decode_audio_file(path: &Path) -> Result<AudioData, AppError> {
    if !path.exists() {
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Файл не найден",
        )));
    }

    match decode_with_symphonia(path) {
        Ok(data) => Ok(data),
        Err(symphonia_err) => {
            #[cfg(windows)]
            let fallback_err = match decode_with_media_foundation(path) {
                Ok(data) => return Ok(data),
                Err(mf_err) => AppError::Decode(format!(
                    "Не удалось извлечь аудиодорожку ({symphonia_err}; Media Foundation: {mf_err})"
                )),
            };
            #[cfg(not(windows))]
            let fallback_err = match crate::platform_decode::decode_platform_fallback(path) {
                Ok(guard) => match decode_with_symphonia(guard.path()) {
                    Ok(mut data) => {
                        data.file_name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("media")
                            .to_string();
                        data.file_path = path.to_string_lossy().to_string();
                        data.format_label = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|s| s.to_ascii_uppercase())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "MEDIA".to_string());
                        return Ok(data);
                    }
                    Err(err) => err,
                },
                Err(_) => symphonia_err,
            };

            if let Ok(data) = decode_with_system_ffmpeg(path) {
                return Ok(data);
            }

            Err(fallback_err)
        }
    }
}

fn decode_with_symphonia(path: &Path) -> Result<AudioData, AppError> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if let Some(ref ext_str) = ext {
        hint.with_extension(ext_str);
    }

    let mut reader = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|err| AppError::Decode(err.to_string()))?;

    let track = reader
        .default_track(TrackType::Audio)
        .ok_or_else(|| AppError::Decode("Аудиодорожка не найдена".to_string()))?;

    let track_id = track.id;
    let audio_params = match track.codec_params.as_ref() {
        Some(CodecParameters::Audio(params)) => params.clone(),
        _ => {
            return Err(AppError::Decode(
                "Отсутствуют параметры аудиокодека".to_string(),
            ));
        }
    };

    let mut sample_rate = audio_params.sample_rate.unwrap_or(0);
    let bit_depth = audio_params.bits_per_sample;
    let mut channel_count = audio_params
        .channels
        .as_ref()
        .map(|ch| ch.count())
        .unwrap_or(0);

    let mut decoder = symphonia_codec_registry()
        .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
        .map_err(|err| AppError::Decode(format!("{err} (codec={:?})", audio_params.codec)))?;

    let mut channels: Vec<Vec<f32>> = if channel_count > 0 {
        let cap = track.num_frames.unwrap_or(0).min(10_000_000) as usize;
        (0..channel_count)
            .map(|_| Vec::with_capacity(cap))
            .collect()
    } else {
        Vec::new()
    };

    let mut interleaved: Vec<f32> = Vec::new();

    loop {
        let packet = match reader.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(AppError::Decode(err.to_string())),
        };

        if packet.track_id != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(err) => return Err(AppError::Decode(err.to_string())),
        };

        let spec = decoded.spec();
        if sample_rate == 0 {
            sample_rate = spec.rate();
        }
        let decoded_channels = spec.channels().count();
        if decoded_channels == 0 {
            continue;
        }

        if channels.is_empty() {
            channel_count = decoded_channels;
            channels = (0..channel_count).map(|_| Vec::new()).collect();
        }

        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        interleaved.clear();
        decoded.copy_to_vec_interleaved(&mut interleaved);

        let actual_ch = channels.len();
        if decoded_channels == actual_ch {
            for frame in interleaved.chunks_exact(actual_ch) {
                for (ch, &sample) in channels.iter_mut().zip(frame.iter()) {
                    ch.push(if sample.is_finite() { sample } else { 0.0 });
                }
            }
        } else {
            for frame in interleaved.chunks_exact(decoded_channels) {
                for (idx, ch) in channels.iter_mut().enumerate() {
                    let s = frame[idx % decoded_channels];
                    ch.push(if s.is_finite() { s } else { 0.0 });
                }
            }
        }
    }

    if sample_rate == 0 || channels.is_empty() || channels[0].is_empty() {
        return Err(AppError::Decode(
            "Аудиофайл пуст или не содержит декодируемых сэмплов".to_string(),
        ));
    }

    let duration = channels[0].len() as f64 / sample_rate as f64;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("audio")
        .to_string();
    let file_path = path.to_string_lossy().to_string();
    let format_label = ext
        .as_deref()
        .map(str::to_ascii_uppercase)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "AUDIO".to_string());

    Ok(AudioData {
        channels,
        sample_rate,
        duration,
        file_name,
        file_path,
        bit_depth,
        format_label,
    })
}

#[cfg(windows)]
fn decode_with_media_foundation(path: &Path) -> Result<AudioData, AppError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::MediaFoundation::{
        MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
        MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
        MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFAudioFormat_Float, MFAudioFormat_PCM,
        MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFSTARTUP_LITE,
        MFShutdown, MFStartup,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::PCWSTR;

    #[derive(Clone, Copy)]
    enum MfSampleEncoding {
        Float32,
        Pcm16,
        Pcm24,
        Pcm32,
    }

    impl MfSampleEncoding {
        fn bytes_per_sample(self) -> usize {
            match self {
                Self::Float32 | Self::Pcm32 => 4,
                Self::Pcm24 => 3,
                Self::Pcm16 => 2,
            }
        }

        #[inline]
        fn read_sample(self, bytes: &[u8]) -> f32 {
            match self {
                Self::Float32 => {
                    let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    if v.is_finite() { v } else { 0.0 }
                }
                Self::Pcm16 => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
                Self::Pcm24 => {
                    let sign = if (bytes[2] & 0x80) != 0 { 0xFF } else { 0x00 };
                    let raw = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], sign]);
                    (raw as f32) / 8_388_608.0
                }
                Self::Pcm32 => {
                    let raw = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    (raw as f64 / 2_147_483_648.0) as f32
                }
            }
        }
    }

    struct MfGuard {
        com_initialized: bool,
        mf_started: bool,
    }

    impl Drop for MfGuard {
        fn drop(&mut self) {
            unsafe {
                if self.mf_started {
                    let _ = MFShutdown();
                }
                if self.com_initialized {
                    CoUninitialize();
                }
            }
        }
    }

    unsafe {
        let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let com_initialized = if com_hr.is_ok() {
            true
        } else if com_hr == RPC_E_CHANGED_MODE {
            false
        } else {
            return Err(AppError::Decode(format!(
                "Ошибка инициализации COM: {com_hr:?}"
            )));
        };

        let mut guard = MfGuard {
            com_initialized,
            mf_started: false,
        };

        MFStartup(MF_VERSION, MFSTARTUP_LITE)
            .map_err(|err| AppError::Decode(format!("MFStartup: {err}")))?;
        guard.mf_started = true;

        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), None)
            .map_err(|err| AppError::Decode(format!("Контейнер не поддерживается: {err}")))?;

        let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

        reader
            .SetStreamSelection(all_streams, false)
            .map_err(|err| AppError::Decode(format!("SetStreamSelection(all): {err}")))?;
        reader
            .SetStreamSelection(audio_stream, true)
            .map_err(|_| AppError::Decode("Аудиодорожка в файле не найдена".to_string()))?;

        // Prefer 32-bit float; fall back to 16-bit PCM for codecs whose MFT only outputs integer PCM.
        let float_type = MFCreateMediaType()
            .map_err(|err| AppError::Decode(format!("MFCreateMediaType: {err}")))?;
        float_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|err| AppError::Decode(format!("SetGUID(major): {err}")))?;
        float_type
            .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)
            .map_err(|err| AppError::Decode(format!("SetGUID(sub): {err}")))?;

        if let Err(float_err) = reader.SetCurrentMediaType(audio_stream, None, &float_type) {
            let pcm_type = MFCreateMediaType()
                .map_err(|err| AppError::Decode(format!("MFCreateMediaType(pcm): {err}")))?;
            pcm_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(|err| AppError::Decode(format!("SetGUID(major): {err}")))?;
            pcm_type
                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                .map_err(|err| AppError::Decode(format!("SetGUID(pcm): {err}")))?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                .map_err(|err| AppError::Decode(format!("SetUINT32(bits): {err}")))?;

            if let Err(pcm_err) = reader.SetCurrentMediaType(audio_stream, None, &pcm_type) {
                return Err(AppError::Decode(format!(
                    "Не удалось декодировать аудиокодек: {float_err} (PCM fallback: {pcm_err})"
                )));
            }
        }

        let detect_encoding = |mt: &windows::Win32::Media::MediaFoundation::IMFMediaType| -> Result<MfSampleEncoding, AppError> {
            let subtype = mt
                .GetGUID(&MF_MT_SUBTYPE)
                .map_err(|err| AppError::Decode(format!("MF_MT_SUBTYPE: {err}")))?;
            if subtype == MFAudioFormat_Float {
                return Ok(MfSampleEncoding::Float32);
            }
            if subtype == MFAudioFormat_PCM {
                let bits = mt.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(16);
                return match bits {
                    16 => Ok(MfSampleEncoding::Pcm16),
                    24 => Ok(MfSampleEncoding::Pcm24),
                    32 => Ok(MfSampleEncoding::Pcm32),
                    other => Err(AppError::Decode(format!(
                        "Неподдерживаемая разрядность PCM из Media Foundation: {other}"
                    ))),
                };
            }
            Err(AppError::Decode(
                "Media Foundation вернул неподдерживаемый формат сэмплов".to_string(),
            ))
        };

        let mut actual_type = reader
            .GetCurrentMediaType(audio_stream)
            .map_err(|err| AppError::Decode(format!("GetCurrentMediaType: {err}")))?;
        let mut encoding = detect_encoding(&actual_type)?;
        let mut sample_rate = actual_type
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .map_err(|err| AppError::Decode(format!("sample_rate: {err}")))?;
        let mut num_channels = actual_type
            .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
            .map_err(|err| AppError::Decode(format!("num_channels: {err}")))?
            as usize;

        if sample_rate == 0 || num_channels == 0 {
            return Err(AppError::Decode(
                "Некорректные параметры аудиодорожки".to_string(),
            ));
        }

        let mut channels: Vec<Vec<f32>> = (0..num_channels).map(|_| Vec::new()).collect();

        loop {
            let mut flags = 0u32;
            let mut sample = None;
            reader
                .ReadSample(
                    audio_stream,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
                .map_err(|err| AppError::Decode(format!("ReadSample: {err}")))?;

            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                actual_type = reader
                    .GetCurrentMediaType(audio_stream)
                    .map_err(|err| AppError::Decode(format!("GetCurrentMediaType: {err}")))?;
                encoding = detect_encoding(&actual_type).unwrap_or(encoding);
                sample_rate = actual_type
                    .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                    .unwrap_or(sample_rate);
                num_channels = actual_type
                    .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                    .unwrap_or(num_channels as u32) as usize;
                if channels.is_empty() && num_channels > 0 {
                    channels = (0..num_channels).map(|_| Vec::new()).collect();
                }
            }

            if let Some(sample) = sample {
                let buffer = sample
                    .ConvertToContiguousBuffer()
                    .map_err(|err| AppError::Decode(format!("ConvertToContiguousBuffer: {err}")))?;
                let mut ptr = std::ptr::null_mut();
                let mut current_len = 0u32;
                buffer
                    .Lock(&mut ptr, None, Some(&mut current_len))
                    .map_err(|err| AppError::Decode(format!("Buffer::Lock: {err}")))?;

                let bps = encoding.bytes_per_sample();
                if !ptr.is_null() && current_len as usize >= bps {
                    let bytes = std::slice::from_raw_parts(ptr, current_len as usize);
                    let decoded_ch = num_channels.max(1);
                    let actual_ch = channels.len();
                    let frame_bytes = decoded_ch * bps;
                    for frame in bytes.chunks_exact(frame_bytes) {
                        if decoded_ch == actual_ch {
                            for (ch_idx, ch) in channels.iter_mut().enumerate() {
                                let start = ch_idx * bps;
                                ch.push(encoding.read_sample(&frame[start..start + bps]));
                            }
                        } else {
                            for (ch_idx, ch) in channels.iter_mut().enumerate() {
                                let start = (ch_idx % decoded_ch) * bps;
                                ch.push(encoding.read_sample(&frame[start..start + bps]));
                            }
                        }
                    }
                }

                let _ = buffer.Unlock();
            }

            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                break;
            }
        }

        drop(reader);
        drop(guard);

        if channels.is_empty() || channels[0].is_empty() {
            return Err(AppError::Decode(
                "Аудиодорожка пуста или не содержит сэмплов".to_string(),
            ));
        }

        let duration = channels[0].len() as f64 / sample_rate as f64;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("media")
            .to_string();
        let file_path = path.to_string_lossy().to_string();
        let format_label = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "MEDIA".to_string());

        Ok(AudioData {
            channels,
            sample_rate,
            duration,
            file_name,
            file_path,
            bit_depth: None,
            format_label,
        })
    }
}

fn decode_with_system_ffmpeg(path: &Path) -> Result<AudioData, AppError> {
    use std::process::{Command, Stdio};

    static FFMPEG_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempFileGuard(std::path::PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    let seq = FFMPEG_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_wav = std::env::temp_dir().join(format!(
        "seamforge_ffmpeg_{}_{}.wav",
        std::process::id(),
        seq
    ));
    let _cleanup = TempFileGuard(tmp_wav.clone());

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-i",
    ])
    .arg(path)
    .args(["-vn", "-map", "0:a:0", "-c:a", "pcm_f32le"])
    .arg(&tmp_wav)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|err| AppError::Decode(format!("ffmpeg unavailable: {err}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Decode(format!(
            "ffmpeg failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    let mut data = decode_with_symphonia(&tmp_wav)?;
    data.file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("media")
        .to_string();
    data.file_path = path.to_string_lossy().to_string();
    data.format_label = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "MEDIA".to_string());
    Ok(data)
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

pub fn export_wav(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: WavFormat,
) -> Result<(), AppError> {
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

    let mut writer =
        WavWriter::create(path, spec).map_err(|err| AppError::Encode(err.to_string()))?;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavLoopMetadata {
    pub sample_period_ns: u32,
    pub midi_unity_note: u32,
    pub loop_type: u32,
    pub loop_start: u32,
    pub loop_end: u32,
    pub play_count: u32,
    pub info_comment: Option<String>,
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
            "Частота дискретизации для метаданных петли не может быть 0".to_string(),
        ));
    }
    if loop_length == 0 {
        return Err(AppError::Encode(
            "Длина петли для метаданных WAV не может быть 0".to_string(),
        ));
    }

    let loop_end_u64 = loop_start
        .checked_add(loop_length - 1)
        .ok_or_else(|| AppError::Encode("Переполнение позиции конца петли".to_string()))?;
    let dw_start = u32::try_from(loop_start).map_err(|_| {
        AppError::Encode("Позиция начала петли превышает лимит RIFF WAV (u32)".to_string())
    })?;
    let dw_end = u32::try_from(loop_end_u64).map_err(|_| {
        AppError::Encode("Позиция конца петли превышает лимит RIFF WAV (u32)".to_string())
    })?;

    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).map_err(|err| {
        AppError::Encode(format!("Не удалось прочитать заголовок RIFF WAV: {err}"))
    })?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError::Encode(
            "Файл не является корректным контейнером RIFF WAVE".to_string(),
        ));
    }

    let existing_len = file.seek(SeekFrom::End(0))?;
    let pre_pad = (existing_len % 2) as usize;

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
    // Sample loop entry #0 (forward infinite loop)
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwIdentifier
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwType = forward
    smpl_chunk.extend_from_slice(&dw_start.to_le_bytes()); // dwStart
    smpl_chunk.extend_from_slice(&dw_end.to_le_bytes()); // dwEnd
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwFraction
    smpl_chunk.extend_from_slice(&0u32.to_le_bytes()); // dwPlayCount = infinite

    let comment = format!("LOOPSTART={loop_start} LOOPLENGTH={loop_length}\0");
    let icmt_bytes = comment.as_bytes();
    let icmt_size = u32::try_from(icmt_bytes.len())
        .map_err(|_| AppError::Encode("Слишком длинный тег ICMT".to_string()))?;
    let icmt_pad = icmt_bytes.len() % 2;
    let list_body_size = 4u32
        .checked_add(8)
        .and_then(|v| v.checked_add(icmt_size))
        .and_then(|v| v.checked_add(icmt_pad as u32))
        .ok_or_else(|| AppError::Encode("Переполнение размера LIST-чанка".to_string()))?;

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
        .ok_or_else(|| AppError::Encode("Переполнение размера WAV-файла".to_string()))?;
    let new_riff_size = u32::try_from(new_total_len - 8).map_err(|_| {
        AppError::Encode("Размер WAV-файла превышает лимит RIFF (4 ГБ)".to_string())
    })?;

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

pub fn read_wav_loop_metadata(path: &Path) -> Result<Option<WavLoopMetadata>, AppError> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Err(AppError::Decode(
            "WAV-файл слишком короткий для заголовка RIFF".to_string(),
        ));
    }

    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError::Decode(
            "Некорректный заголовок RIFF WAVE".to_string(),
        ));
    }
    let riff_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;
    if riff_size + 8 != file_len {
        return Err(AppError::Decode(format!(
            "Размер RIFF ({}) не соответствует размеру файла ({})",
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
            .ok_or_else(|| AppError::Decode("Переполнение смещения чанка WAV".to_string()))?;
        if data_end > file_len {
            return Err(AppError::Decode(
                "Размер чанка WAV выходит за пределы файла".to_string(),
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
                    let sub_size =
                        u32::from_le_bytes([sub_hdr[4], sub_hdr[5], sub_hdr[6], sub_hdr[7]]) as u64;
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

pub fn derive_split_export_paths(base_path: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let raw_stem = base_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("audio");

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
    // RenderedLoop[0] begins at `body_start = start_idx + fade_samples` so the crossfade
    // at the end of the loop blends tail -> [start_idx..start_idx + fade_samples] and wraps
    // sample-accurately into [start_idx + fade_samples]. Ending the intro at `body_start`
    // keeps BOTH the Intro -> Loop junction and Loop End -> Loop Start wraparound continuous.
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
        return Err(AppError::Encode(
            "Нет аудиоданных для экспорта".to_string(),
        ));
    }

    let loop_len = loop_channels[0].len() as u64;

    match mode {
        ExportMode::LoopOnly => {
            export_wav(output_path, loop_channels, sample_rate, format)?;
            append_wav_loop_metadata(output_path, sample_rate, 0, loop_len)?;
            Ok(ExportResult {
                files: vec![output_path.to_string_lossy().to_string()],
                loop_start_sample: 0,
                loop_length_samples: loop_len,
                sample_rate,
            })
        }
        ExportMode::TaggedWav => {
            if loop_start_frame == 0 {
                export_wav(output_path, loop_channels, sample_rate, format)?;
                append_wav_loop_metadata(output_path, sample_rate, 0, loop_len)?;
                return Ok(ExportResult {
                    files: vec![output_path.to_string_lossy().to_string()],
                    loop_start_sample: 0,
                    loop_length_samples: loop_len,
                    sample_rate,
                });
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

            export_wav(output_path, &combined, sample_rate, format)?;
            append_wav_loop_metadata(
                output_path,
                sample_rate,
                loop_start_frame as u64,
                loop_len,
            )?;
            Ok(ExportResult {
                files: vec![output_path.to_string_lossy().to_string()],
                loop_start_sample: loop_start_frame as u64,
                loop_length_samples: loop_len,
                sample_rate,
            })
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
            assert_eq!(decoded.frame_count(), frames, "frame count mismatch for {tag}");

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

        // Verify deterministic TPDF dithering for Pcm16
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

    #[cfg(windows)]
    #[test]
    fn media_foundation_decodes_stereo_audio_accurately() {
        let sr = 48_000u32;
        let frames = 4800usize;
        let left: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.6)
            .collect();
        let right: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 660.0 * i as f64 / sr as f64).cos() as f32 * 0.5)
            .collect();
        let path = temp_wav_path("mf_test");
        export_wav(&path, &[left.clone(), right.clone()], sr, WavFormat::Float32)
            .expect("export should succeed");
        let decoded = decode_with_media_foundation(&path).expect("Media Foundation decode failed");
        let _ = std::fs::remove_file(&path);

        assert_eq!(decoded.sample_rate, sr);
        assert_eq!(decoded.channels.len(), 2);
        assert_eq!(decoded.frame_count(), frames);
        let max_err = decoded.channels[0]
            .iter()
            .zip(left.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 1e-4, "unexpected MF error: {max_err}");
    }

    #[test]
    fn symphonia_codec_registry_supports_opus_decoder() {
        use symphonia::core::codecs::audio::{AudioCodecParameters, well_known::CODEC_ID_OPUS};
        use symphonia::core::audio::{Channels, Position};

        // Standard RFC 7845 OpusHead header: stereo, pre-skip=312, 48 kHz, gain=0, mapping family 0
        let opus_head: Vec<u8> = vec![
            b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd',
            1,    // version
            2,    // channels
            0x38, 0x01, // pre-skip = 312
            0x80, 0xBB, 0x00, 0x00, // input sample rate = 48000
            0x00, 0x00, // output gain = 0
            0,    // channel mapping family = 0
        ];

        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_OPUS)
            .with_sample_rate(48_000)
            .with_channels(Channels::Positioned(Position::FRONT_LEFT | Position::FRONT_RIGHT))
            .with_extra_data(opus_head.into_boxed_slice());

        let decoder = symphonia_codec_registry()
            .make_audio_decoder(&params, &AudioDecoderOptions::default());
        assert!(
            decoder.is_ok(),
            "OpusDecoder must be registered in Symphonia codec registry: {:?}",
            decoder.err()
        );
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

        // Mono 24-bit with odd frame count (101 * 3 = 303 data bytes) exercises RIFF odd-byte padding.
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
            ("boss-theme-seamless.wav", "boss-theme-intro.wav", "boss-theme-loop.wav"),
            ("boss-theme-loop.wav", "boss-theme-intro.wav", "boss-theme-loop.wav"),
            ("boss_theme_LOOP.wav", "boss_theme-intro.wav", "boss_theme-loop.wav"),
            ("boss-seamless-loop.wav", "boss-intro.wav", "boss-loop.wav"),
            ("battle.wav", "battle-intro.wav", "battle-loop.wav"),
            ("музыка-seamless.wav", "музыка-intro.wav", "музыка-loop.wav"),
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
        let total_frames = sr as usize; // 1.0s
        // Choose frequencies whose integer cycles fit cleanly in loop period (22080 / 48000 = 0.46s -> 100 Hz = 46 cycles, 200 Hz = 92 cycles)
        let f_l = 100.0;
        let f_r = 200.0;
        let left: Vec<f32> = (0..total_frames)
            .map(|i| (2.0 * PI * f_l * i as f64 / sr as f64).sin() as f32 * 0.6)
            .collect();
        let right: Vec<f32> = (0..total_frames)
            .map(|i| (2.0 * PI * f_r * i as f64 / sr as f64).cos() as f32 * 0.5)
            .collect();

        let active = AudioData {
            channels: vec![left.clone(), right.clone()],
            sample_rate: sr,
            duration: 1.0,
            file_name: "theme.wav".to_string(),
            file_path: "theme.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };

        // start = 0.25s (12000), end = 0.75s (36000), crossfade = 40ms (1920)
        // body_start = 13920, loop_len = 22080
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

        // 1. LoopOnly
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

        // 2. TaggedWav (Intro + Loop)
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

        // Verify sample-accurate continuity at Intro -> Loop junction (13919 -> 13920)
        // AND Loop End -> Loop Start wraparound (35999 -> 13920)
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

        // 3. SplitIntroLoop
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

        let split_junc_l = (dec_split_loop.channels[0][0]
            - dec_intro.channels[0][dec_intro.frame_count() - 1])
            .abs();
        assert!(
            split_junc_l <= expected_step_l,
            "Split Intro->Loop discontinuity: {split_junc_l} > {expected_step_l}"
        );

        // 4. Loop starting at 0.0s (no intro): TaggedWav behaves like LoopOnly; Split skips intro file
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
        assert_eq!(res_zero_tagged.loop_length_samples, rendered_zero.channels[0].len() as u64);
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

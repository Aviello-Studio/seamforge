use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFAudioFormat_Float, MFAudioFormat_PCM,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown,
    MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, PCWSTR};

use crate::audio_io::{AudioData, finite_or_zero, path_metadata};
use crate::error::AppError;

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
                finite_or_zero(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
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

impl MfGuard {
    fn init() -> Result<Self, AppError> {
        unsafe {
            let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let com_initialized = if com_hr.is_ok() {
                true
            } else if com_hr == RPC_E_CHANGED_MODE {
                false
            } else {
                return Err(AppError::Decode(format!(
                    "COM initialization failed: {com_hr:?}"
                )));
            };

            let mut guard = Self {
                com_initialized,
                mf_started: false,
            };

            MFStartup(MF_VERSION, MFSTARTUP_LITE)
                .map_err(|err| AppError::Decode(format!("MFStartup: {err}")))?;
            guard.mf_started = true;
            Ok(guard)
        }
    }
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

unsafe fn make_audio_media_type(
    subtype: &GUID,
    bits_per_sample: Option<u32>,
) -> Result<IMFMediaType, AppError> {
    unsafe {
        let mt = MFCreateMediaType()
            .map_err(|err| AppError::Decode(format!("MFCreateMediaType: {err}")))?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|err| AppError::Decode(format!("SetGUID(major): {err}")))?;
        mt.SetGUID(&MF_MT_SUBTYPE, subtype)
            .map_err(|err| AppError::Decode(format!("SetGUID(sub): {err}")))?;
        if let Some(bits) = bits_per_sample {
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)
                .map_err(|err| AppError::Decode(format!("SetUINT32(bits): {err}")))?;
        }
        Ok(mt)
    }
}

unsafe fn configure_output_media_type(
    reader: &IMFSourceReader,
    audio_stream: u32,
) -> Result<(), AppError> {
    unsafe {
        // Prefer 32-bit float; fall back to 16-bit PCM for codecs whose MFT only outputs integer PCM.
        let float_type = make_audio_media_type(&MFAudioFormat_Float, None)?;
        if let Err(float_err) = reader.SetCurrentMediaType(audio_stream, None, &float_type) {
            let pcm_type = make_audio_media_type(&MFAudioFormat_PCM, Some(16))?;
            if let Err(pcm_err) = reader.SetCurrentMediaType(audio_stream, None, &pcm_type) {
                return Err(AppError::Decode(format!(
                    "Failed to decode audio codec: {float_err} (PCM fallback: {pcm_err})"
                )));
            }
        }
        Ok(())
    }
}

unsafe fn detect_encoding(mt: &IMFMediaType) -> Result<MfSampleEncoding, AppError> {
    unsafe {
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
                    "Unsupported Media Foundation PCM bit depth: {other}"
                ))),
            };
        }
        Err(AppError::Decode(
            "Media Foundation returned an unsupported sample format".to_string(),
        ))
    }
}

fn append_decoded_bytes(
    bytes: &[u8],
    encoding: MfSampleEncoding,
    decoded_channels: usize,
    channels: &mut [Vec<f32>],
) {
    let bps = encoding.bytes_per_sample();
    let decoded_ch = decoded_channels.max(1);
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

pub(super) fn decode_with_media_foundation(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(AppError::Cancelled);
    }

    let guard = MfGuard::init()?;

    unsafe {
        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), None)
            .map_err(|err| AppError::Decode(format!("Unsupported container: {err}")))?;

        let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

        reader
            .SetStreamSelection(all_streams, false)
            .map_err(|err| AppError::Decode(format!("SetStreamSelection(all): {err}")))?;
        reader
            .SetStreamSelection(audio_stream, true)
            .map_err(|_| AppError::Decode("No audio track found in file".to_string()))?;

        configure_output_media_type(&reader, audio_stream)?;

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
                "Invalid audio track parameters".to_string(),
            ));
        }

        let mut channels: Vec<Vec<f32>> = (0..num_channels).map(|_| Vec::new()).collect();

        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(AppError::Cancelled);
            }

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
                    append_decoded_bytes(bytes, encoding, num_channels, &mut channels);
                }

                let _ = buffer.Unlock();
            }

            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                break;
            }
        }

        // Release COM reader before MFShutdown runs inside MfGuard::drop.
        drop(reader);
        drop(guard);

        if channels.is_empty() || channels[0].is_empty() {
            return Err(AppError::Decode(
                "Audio track is empty or contains no samples".to_string(),
            ));
        }

        let duration = channels[0].len() as f64 / sample_rate as f64;
        let (file_name, file_path, format_label) = path_metadata(path, "media", "MEDIA");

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{WavFormat, export_wav};
    use crate::platform_decode::{TempDecodedWav, next_temp_wav_path};
    use std::f64::consts::PI;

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
        let guard = TempDecodedWav::new(next_temp_wav_path("mf_test"));
        export_wav(
            guard.path(),
            &[left.clone(), right],
            sr,
            WavFormat::Float32,
        )
        .expect("export should succeed");
        let decoded = decode_with_media_foundation(guard.path(), None)
            .expect("Media Foundation decode failed");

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
}

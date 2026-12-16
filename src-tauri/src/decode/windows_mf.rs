use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use seamforge_core::error::AppError;
use seamforge_core::model::{AudioData, path_metadata};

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
            Self::Float32 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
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

// Windows Media Foundation is a Win32 COM API; isolate all FFI `unsafe` blocks in this submodule
// so the pure-Rust sample decoding and orchestration outside it stay under `#![deny(unsafe_code)]`.
#[expect(
    unsafe_code,
    reason = "Windows Media Foundation Win32 COM FFI requires unsafe calls isolated in this submodule"
)]
mod mf_ffi {
    use std::marker::PhantomData;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::MediaFoundation::{
        IMFMediaBuffer, IMFMediaType, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE,
        MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
        MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION,
        MFAudioFormat_Float, MFAudioFormat_PCM, MFCreateMediaType, MFCreateSourceReaderFromURL,
        MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown, MFStartup,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::{GUID, PCWSTR};

    use seamforge_core::error::AppError;

    use super::MfSampleEncoding;

    /// RAII guard for COM + Media Foundation lifetime on the current thread.
    struct MfGuard {
        com_initialized: bool,
        mf_started: bool,
    }

    impl MfGuard {
        fn init() -> Result<Self, AppError> {
            // SAFETY: Standard Win32 COM initialization for this worker thread; matched in Drop.
            let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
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

            // SAFETY: MFStartup pairs with MFShutdown in Drop once `mf_started` is set.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
                .map_err(|err| AppError::Decode(format!("MFStartup: {err}")))?;
            guard.mf_started = true;
            Ok(guard)
        }
    }

    impl Drop for MfGuard {
        fn drop(&mut self) {
            if self.mf_started {
                // SAFETY: Paired with successful MFStartup in `MfGuard::init`.
                let _ = unsafe { MFShutdown() };
            }
            if self.com_initialized {
                // SAFETY: Paired with successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Safe wrapper over a contiguous `IMFMediaBuffer` bound to the owning `MfAudioReader`'s
    /// lifetime so it can never outlive `MFShutdown()`/`CoUninitialize()`.
    pub(super) struct ContiguousBuffer<'a> {
        raw: IMFMediaBuffer,
        _reader: PhantomData<&'a MfAudioReader>,
    }

    impl ContiguousBuffer<'_> {
        pub(super) fn lock(&self) -> Result<LockedMediaBuffer<'_>, AppError> {
            LockedMediaBuffer::lock(&self.raw)
        }
    }

    /// RAII guard for a locked `IMFMediaBuffer`, ensuring `Unlock` runs even on early exit.
    pub(super) struct LockedMediaBuffer<'a> {
        buffer: &'a IMFMediaBuffer,
        ptr: *const u8,
        len: usize,
    }

    impl<'a> LockedMediaBuffer<'a> {
        fn lock(buffer: &'a IMFMediaBuffer) -> Result<Self, AppError> {
            let mut ptr = std::ptr::null_mut();
            let mut current_len = 0u32;
            // SAFETY: `buffer` is a valid COM interface pointer; `Lock` yields a readable byte range
            // valid until `Unlock` is called in `Drop`.
            unsafe { buffer.Lock(&mut ptr, None, Some(&mut current_len)) }
                .map_err(|err| AppError::Decode(format!("Buffer::Lock: {err}")))?;
            Ok(Self {
                buffer,
                ptr: ptr.cast_const(),
                len: current_len as usize,
            })
        }

        pub(super) fn as_bytes(&self) -> &[u8] {
            if self.ptr.is_null() || self.len == 0 {
                return &[];
            }
            // SAFETY: `IMFMediaBuffer::Lock` guarantees `self.ptr` is valid for `self.len` readable
            // bytes for the lifetime of `&self` (until `Unlock` in `Drop`).
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    impl Drop for LockedMediaBuffer<'_> {
        fn drop(&mut self) {
            // SAFETY: Paired with successful `IMFMediaBuffer::Lock` in `LockedMediaBuffer::lock`.
            let _ = unsafe { self.buffer.Unlock() };
        }
    }

    pub(super) struct ReadSampleOutcome<'a> {
        pub(super) updated_params: Option<(MfSampleEncoding, u32, usize)>,
        pub(super) buffer: Option<ContiguousBuffer<'a>>,
        pub(super) end_of_stream: bool,
    }

    pub(super) struct MfAudioReader {
        reader: IMFSourceReader,
        audio_stream: u32,
        // Dropped after `reader` so COM interfaces release before `MFShutdown`/`CoUninitialize`.
        _guard: MfGuard,
    }

    impl MfAudioReader {
        pub(super) fn open(path: &Path) -> Result<(Self, MfSampleEncoding, u32, usize), AppError> {
            let guard = MfGuard::init()?;
            let wide_path: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            // SAFETY: `wide_path` is NUL-terminated UTF-16 and lives for the duration of the call.
            let reader =
                unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide_path.as_ptr()), None) }
                    .map_err(|err| AppError::Decode(format!("Unsupported container: {err}")))?;

            let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
            let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

            // SAFETY: Standard stream selection on valid `IMFSourceReader`.
            unsafe { reader.SetStreamSelection(all_streams, false) }
                .map_err(|err| AppError::Decode(format!("SetStreamSelection(all): {err}")))?;
            // SAFETY: Standard stream selection on valid `IMFSourceReader`.
            unsafe { reader.SetStreamSelection(audio_stream, true) }
                .map_err(|_| AppError::Decode("No audio track found in file".to_string()))?;

            configure_output_media_type(&reader, audio_stream)?;

            // SAFETY: Reading negotiated output media type from valid `IMFSourceReader`.
            let initial_type = unsafe { reader.GetCurrentMediaType(audio_stream) }
                .map_err(|err| AppError::Decode(format!("GetCurrentMediaType: {err}")))?;
            let (encoding, sample_rate, num_channels) = query_stream_params(&initial_type)?;

            Ok((
                Self {
                    reader,
                    audio_stream,
                    _guard: guard,
                },
                encoding,
                sample_rate,
                num_channels,
            ))
        }

        pub(super) fn read_sample(&self) -> Result<ReadSampleOutcome<'_>, AppError> {
            let mut flags = 0u32;
            let mut sample = None;
            // SAFETY: Passing valid mutable out-pointers to `IMFSourceReader::ReadSample`.
            unsafe {
                self.reader.ReadSample(
                    self.audio_stream,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
            }
            .map_err(|err| AppError::Decode(format!("ReadSample: {err}")))?;

            let updated_params = if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)
                != 0
            {
                // SAFETY: Reading updated negotiated output media type from valid `IMFSourceReader`.
                let updated_type = unsafe { self.reader.GetCurrentMediaType(self.audio_stream) }
                    .map_err(|err| AppError::Decode(format!("GetCurrentMediaType: {err}")))?;
                Some(query_stream_params(&updated_type)?)
            } else {
                None
            };

            let buffer = match sample {
                Some(sample) => {
                    // SAFETY: Converting valid `IMFSample` into a contiguous `IMFMediaBuffer`.
                    let raw = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|err| {
                        AppError::Decode(format!("ConvertToContiguousBuffer: {err}"))
                    })?;
                    Some(ContiguousBuffer {
                        raw,
                        _reader: PhantomData,
                    })
                }
                None => None,
            };

            let end_of_stream = (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0;
            Ok(ReadSampleOutcome {
                updated_params,
                buffer,
                end_of_stream,
            })
        }
    }

    fn make_audio_media_type(
        subtype: &GUID,
        bits_per_sample: Option<u32>,
    ) -> Result<IMFMediaType, AppError> {
        // SAFETY: Standard Media Foundation COM property setters on a newly created IMFMediaType.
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

    fn configure_output_media_type(
        reader: &IMFSourceReader,
        audio_stream: u32,
    ) -> Result<(), AppError> {
        // Prefer 32-bit float; fall back to 16-bit PCM for codecs whose MFT only outputs integer PCM.
        let float_type = make_audio_media_type(&MFAudioFormat_Float, None)?;
        // SAFETY: Valid COM interfaces (`reader`, `float_type`).
        if let Err(float_err) =
            unsafe { reader.SetCurrentMediaType(audio_stream, None, &float_type) }
        {
            let pcm_type = make_audio_media_type(&MFAudioFormat_PCM, Some(16))?;
            // SAFETY: Valid COM interfaces (`reader`, `pcm_type`).
            if let Err(pcm_err) =
                unsafe { reader.SetCurrentMediaType(audio_stream, None, &pcm_type) }
            {
                return Err(AppError::Decode(format!(
                    "Failed to decode audio codec: {float_err} (PCM fallback: {pcm_err})"
                )));
            }
        }
        Ok(())
    }

    fn detect_encoding(mt: &IMFMediaType) -> Result<MfSampleEncoding, AppError> {
        // SAFETY: `mt` is a valid COM interface returned by `GetCurrentMediaType`.
        let subtype = unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }
            .map_err(|err| AppError::Decode(format!("MF_MT_SUBTYPE: {err}")))?;
        if subtype == MFAudioFormat_Float {
            return Ok(MfSampleEncoding::Float32);
        }
        if subtype == MFAudioFormat_PCM {
            // SAFETY: Querying standard UINT32 attribute on valid `mt`.
            let bits = unsafe { mt.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE) }.unwrap_or(16);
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

    fn query_stream_params(mt: &IMFMediaType) -> Result<(MfSampleEncoding, u32, usize), AppError> {
        let encoding = detect_encoding(mt)?;
        // SAFETY: Querying standard audio format attributes on a valid `IMFMediaType`.
        let sample_rate = unsafe { mt.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }
            .map_err(|err| AppError::Decode(format!("sample_rate: {err}")))?;
        // SAFETY: Querying channel count attribute on a valid `IMFMediaType`.
        let num_channels = unsafe { mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }
            .map_err(|err| AppError::Decode(format!("num_channels: {err}")))?
            as usize;
        Ok((encoding, sample_rate, num_channels))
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

    let (reader, mut encoding, mut sample_rate, mut num_channels) =
        mf_ffi::MfAudioReader::open(path)?;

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

        let outcome = reader.read_sample()?;
        if let Some((next_enc, next_sr, next_ch)) = outcome.updated_params {
            encoding = next_enc;
            if next_sr > 0 {
                sample_rate = next_sr;
            }
            if next_ch > 0 {
                num_channels = next_ch;
            }
        }

        if let Some(buffer) = outcome.buffer {
            let locked = buffer.lock()?;
            let bytes = locked.as_bytes();
            if bytes.len() >= encoding.bytes_per_sample() {
                append_decoded_bytes(bytes, encoding, num_channels, &mut channels);
            }
        }

        if outcome.end_of_stream {
            break;
        }
    }

    if channels.is_empty() || channels[0].is_empty() {
        return Err(AppError::Decode(
            "Audio track is empty or contains no samples".to_string(),
        ));
    }

    let (file_name, file_path, format_label) = path_metadata(path, "media", "MEDIA");
    AudioData::from_planar(
        channels,
        sample_rate,
        file_name,
        file_path,
        format_label,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use seamforge_core::audio_io::{WavFormat, export_wav};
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
        let tmp_dir = tempfile::Builder::new()
            .prefix("seamforge-mf-test-")
            .tempdir()
            .expect("create temp dir");
        let wav_path = tmp_dir.path().join("mf_test.wav");
        export_wav(&wav_path, &[left.clone(), right], sr, WavFormat::Float32)
            .expect("export should succeed");
        let decoded =
            decode_with_media_foundation(&wav_path, None).expect("Media Foundation decode failed");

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

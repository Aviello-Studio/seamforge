use std::fs::File;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::codecs::{CodecParameters, audio::AudioDecoderOptions};
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use seamforge_core::error::AppError;
use seamforge_core::model::{AudioData, finite_or_zero, path_metadata};

const MAX_PREALLOC_SAMPLES: u64 = 20_000_000;
const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 64;

static CODEC_REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();

fn symphonia_codec_registry() -> &'static CodecRegistry {
    CODEC_REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    })
}

pub(super) fn decode_with_symphonia(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(AppError::Cancelled);
    }

    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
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
        .ok_or_else(|| AppError::Decode("No audio track found".to_string()))?;

    let track_id = track.id;
    let audio_params = match track.codec_params.as_ref() {
        Some(CodecParameters::Audio(params)) => params.clone(),
        _ => {
            return Err(AppError::Decode(
                "Missing audio codec parameters".to_string(),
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
        let cap = track
            .num_frames
            .unwrap_or(0)
            .min(MAX_PREALLOC_SAMPLES / channel_count as u64) as usize;
        (0..channel_count)
            .map(|_| Vec::with_capacity(cap))
            .collect()
    } else {
        Vec::new()
    };

    let mut planar: Vec<Vec<f32>> = Vec::new();
    let mut consecutive_decode_errors = 0usize;

    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(AppError::Cancelled);
        }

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
            Ok(decoded) => {
                consecutive_decode_errors = 0;
                decoded
            }
            Err(SymphoniaError::DecodeError(msg)) => {
                consecutive_decode_errors += 1;
                if consecutive_decode_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                    return Err(AppError::Decode(format!(
                        "Repeated audio packet decode errors ({msg})"
                    )));
                }
                continue;
            }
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

        if decoded.frames() == 0 {
            continue;
        }

        decoded.copy_to_vecs_planar(&mut planar);

        for (idx, ch) in channels.iter_mut().enumerate() {
            let plane = &planar[idx % decoded_channels];
            ch.extend(plane.iter().copied().map(finite_or_zero));
        }
    }

    if sample_rate == 0 || channels.is_empty() || channels[0].is_empty() {
        return Err(AppError::Decode(
            "Audio file is empty or contains no decodable samples".to_string(),
        ));
    }

    let duration = channels[0].len() as f64 / sample_rate as f64;
    let (file_name, file_path, format_label) = path_metadata(path, "audio", "AUDIO");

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symphonia_codec_registry_supports_opus_decoder() {
        use symphonia::core::audio::{Channels, Position};
        use symphonia::core::codecs::audio::{AudioCodecParameters, well_known::CODEC_ID_OPUS};

        // RFC 7845 OpusHead header (version 1, stereo, 48 kHz, pre-skip 312).
        let opus_head: Vec<u8> = vec![
            b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 2, 0x38, 0x01, 0x80, 0xBB, 0x00,
            0x00, 0x00, 0x00, 0,
        ];

        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_OPUS)
            .with_sample_rate(48_000)
            .with_channels(Channels::Positioned(
                Position::FRONT_LEFT | Position::FRONT_RIGHT,
            ))
            .with_extra_data(opus_head.into_boxed_slice());

        let decoder =
            symphonia_codec_registry().make_audio_decoder(&params, &AudioDecoderOptions::default());
        assert!(
            decoder.is_ok(),
            "OpusDecoder must be registered in Symphonia codec registry: {:?}",
            decoder.err()
        );
    }
}

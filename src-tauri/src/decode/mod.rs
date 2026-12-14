mod ffmpeg;
mod macos_afconvert;
pub(crate) mod subprocess;
mod symphonia;
#[cfg(windows)]
mod windows_mf;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use seamforge_core::error::AppError;
use seamforge_core::model::{AudioData, path_metadata};

fn decode_temp_wav_as(
    tmp_wav: &Path,
    original_path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    let mut data = symphonia::decode_with_symphonia(tmp_wav, cancel)?;
    let (file_name, file_path, format_label) = path_metadata(original_path, "media", "MEDIA");
    data.file_name = file_name;
    data.file_path = file_path;
    data.format_label = format_label;
    Ok(data)
}

fn decode_error_detail(err: &AppError) -> String {
    match err {
        AppError::Decode(msg) => msg.clone(),
        other => other.to_string(),
    }
}

fn format_decoder_failures(failures: &[(&str, String)]) -> String {
    let joined = failures
        .iter()
        .map(|(label, detail)| format!("{label}: {detail}"))
        .collect::<Vec<_>>()
        .join("; ");
    format!("All decoders failed ({joined})")
}

#[cfg(test)]
pub fn decode_audio_file(path: &Path) -> Result<AudioData, AppError> {
    decode_audio_file_cancellable(path, None)
}

pub(crate) fn decode_audio_file_cancellable(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(AppError::Cancelled);
    }
    if !path.exists() {
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "File not found",
        )));
    }

    let mut failures: Vec<(&'static str, String)> = Vec::with_capacity(3);

    match symphonia::decode_with_symphonia(path, cancel) {
        Ok(data) => return Ok(data),
        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
        Err(err) => failures.push(("Symphonia", decode_error_detail(&err))),
    }

    #[cfg(windows)]
    match windows_mf::decode_with_media_foundation(path, cancel) {
        Ok(data) => return Ok(data),
        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
        Err(err) => failures.push(("Media Foundation", decode_error_detail(&err))),
    }

    #[cfg(target_os = "macos")]
    match macos_afconvert::decode_with_afconvert(path, cancel) {
        Ok(data) => return Ok(data),
        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
        Err(err) => failures.push(("afconvert", decode_error_detail(&err))),
    }

    match ffmpeg::decode_with_system_ffmpeg(path, cancel) {
        Ok(data) => return Ok(data),
        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
        Err(err) => failures.push(("ffmpeg", decode_error_detail(&err))),
    }

    Err(AppError::Decode(format_decoder_failures(&failures)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use seamforge_core::audio_io::{
        ExportMode, WavFormat, append_wav_loop_metadata, export_loop_audio, export_wav,
    };
    use seamforge_core::dsp::{CrossfadeCurve, render_seamless_loop};
    use std::f64::consts::PI;

    #[test]
    fn decode_audio_file_reports_all_attempted_decoders_on_invalid_file() {
        let tmp_dir = tempfile::Builder::new()
            .prefix("seamforge-decode-test-")
            .tempdir()
            .expect("create temp dir");
        let invalid_path = tmp_dir.path().join("invalid_payload.wav");
        std::fs::write(&invalid_path, b"not a valid audio stream")
            .expect("write invalid test file");
        let err = decode_audio_file(&invalid_path).expect_err("invalid file must fail decoding");

        assert!(
            matches!(err, AppError::Decode(_)),
            "expected AppError::Decode, got {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("Symphonia"), "missing Symphonia error: {msg}");
        assert!(msg.contains("ffmpeg"), "missing ffmpeg error: {msg}");
        #[cfg(windows)]
        assert!(
            msg.contains("Media Foundation"),
            "missing Media Foundation error: {msg}"
        );
        #[cfg(target_os = "macos")]
        assert!(msg.contains("afconvert"), "missing afconvert error: {msg}");
        #[cfg(not(any(windows, target_os = "macos")))]
        assert!(
            !msg.contains("Platform decoder") && !msg.contains("No OS-native fallback"),
            "Linux must skip empty Tier-2 error: {msg}"
        );
    }

    #[test]
    fn format_decoder_failures_omits_absent_tier_and_cancelled_decode_short_circuits() {
        let linux_msg = format_decoder_failures(&[
            ("Symphonia", "unsupported format".to_string()),
            ("ffmpeg", "ffmpeg unavailable".to_string()),
        ]);
        assert_eq!(
            linux_msg,
            "All decoders failed (Symphonia: unsupported format; ffmpeg: ffmpeg unavailable)"
        );

        let tmp_dir = tempfile::Builder::new()
            .prefix("seamforge-cancel-test-")
            .tempdir()
            .expect("create temp dir");
        let path = tmp_dir.path().join("pre_cancelled.wav");
        std::fs::write(&path, b"not a valid audio stream").expect("write test file");
        let cancel = AtomicBool::new(true);
        let err = decode_audio_file_cancellable(&path, Some(&cancel))
            .expect_err("cancelled flag must abort before probing");
        assert!(matches!(err, AppError::Cancelled));
    }

    #[test]
    fn exported_and_tagged_wavs_decode_cleanly_across_formats_and_odd_mono_24bit() {
        let tmp_dir = tempfile::Builder::new()
            .prefix("seamforge-roundtrip-")
            .tempdir()
            .expect("create temp dir");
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
            let path = tmp_dir.path().join(format!("{tag}.wav"));
            export_wav(&path, &channels, sr, format).expect("export should succeed");
            append_wav_loop_metadata(&path, sr, 240, (frames - 240) as u64)
                .expect("append loop metadata");
            let decoded = decode_audio_file(&path).expect("decode should succeed");

            assert_eq!(decoded.sample_rate, sr);
            assert_eq!(decoded.channels.len(), 2);
            assert_eq!(decoded.frame_count(), frames);

            let mut max_err = 0.0f32;
            for (dec, src) in decoded.channels.iter().zip(&channels) {
                for (&a, &b) in dec.iter().zip(src) {
                    max_err = max_err.max((a - b).abs());
                }
            }
            assert!(
                max_err <= tol,
                "decode roundtrip error {max_err} exceeded tolerance {tol} for {tag}"
            );
        }

        let odd_frames = 101usize;
        let mono: Vec<f32> = (0..odd_frames)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin() as f32 * 0.5)
            .collect();
        let odd_path = tmp_dir.path().join("odd_mono24.wav");
        export_wav(&odd_path, &[mono], 44_100, WavFormat::Pcm24).expect("export odd mono 24-bit");
        append_wav_loop_metadata(&odd_path, 44_100, 10, 91).expect("append on odd data chunk");
        let decoded_odd = decode_audio_file(&odd_path).expect("decode odd mono 24-bit tagged wav");
        assert_eq!(decoded_odd.sample_rate, 44_100);
        assert_eq!(decoded_odd.channels.len(), 1);
        assert_eq!(decoded_odd.frame_count(), odd_frames);

        let active = AudioData {
            channels: channels.clone(),
            sample_rate: sr,
            duration: frames as f64 / sr as f64,
            file_name: "theme.wav".to_string(),
            file_path: "theme.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let rendered = render_seamless_loop(
            &active.channels,
            sr,
            0.02,
            0.08,
            10.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render loop");
        let split_base = tmp_dir.path().join("split-seamless.wav");
        let split_res = export_loop_audio(
            &split_base,
            Some(&active),
            &rendered,
            WavFormat::Float32,
            ExportMode::SplitIntroLoop,
        )
        .expect("split intro+loop export");
        assert_eq!(split_res.files.len(), 2);
        for file_path in &split_res.files {
            let decoded_part = decode_audio_file(Path::new(file_path)).expect("decode split WAV");
            assert_eq!(decoded_part.sample_rate, sr);
            assert_eq!(decoded_part.channels.len(), 2);
        }
    }
}

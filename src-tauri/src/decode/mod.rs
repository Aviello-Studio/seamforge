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
    use super::subprocess::{TempDecodedWav, next_temp_wav_path};
    use super::*;

    #[test]
    fn decode_audio_file_reports_all_attempted_decoders_on_invalid_file() {
        let guard = TempDecodedWav::new(next_temp_wav_path("invalid_payload"));
        std::fs::write(guard.path(), b"not a valid audio stream").expect("write invalid test file");
        let err = decode_audio_file(guard.path()).expect_err("invalid file must fail decoding");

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

        let guard = TempDecodedWav::new(next_temp_wav_path("pre_cancelled"));
        std::fs::write(guard.path(), b"not a valid audio stream").expect("write test file");
        let cancel = AtomicBool::new(true);
        let err = decode_audio_file_cancellable(guard.path(), Some(&cancel))
            .expect_err("cancelled flag must abort before probing");
        assert!(matches!(err, AppError::Cancelled));
    }
}

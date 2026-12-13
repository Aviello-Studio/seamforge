#[cfg(any(target_os = "macos", test))]
use std::ffi::OsString;
#[cfg(any(target_os = "macos", test))]
use std::path::Path;

#[cfg(target_os = "macos")]
use std::process::Command;
#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "macos")]
use seamforge_core::error::AppError;
#[cfg(target_os = "macos")]
use seamforge_core::model::AudioData;

#[cfg(target_os = "macos")]
use super::subprocess::{
    DECODE_SUBPROCESS_TIMEOUT, TempDecodedWav, next_temp_wav_path, run_command_with_timeout,
};

#[cfg(any(target_os = "macos", test))]
fn build_afconvert_args(input: &Path, output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-f"),
        OsString::from("WAVE"),
        OsString::from("-d"),
        OsString::from("LEF32"),
        input.as_os_str().to_os_string(),
        output.as_os_str().to_os_string(),
    ]
}

/// Transcodes unsupported formats to a temporary 32-bit float WAV via CoreAudio `afconvert`.
#[cfg(target_os = "macos")]
pub(super) fn decode_with_afconvert(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    let guard = TempDecodedWav::new(next_temp_wav_path("afconvert"));
    let afconvert_bin = if Path::new("/usr/bin/afconvert").exists() {
        "/usr/bin/afconvert"
    } else {
        "afconvert"
    };

    let mut cmd = Command::new(afconvert_bin);
    cmd.args(build_afconvert_args(path, guard.path()));
    let output =
        run_command_with_timeout(&mut cmd, "afconvert", DECODE_SUBPROCESS_TIMEOUT, cancel)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Decode(format!(
            "afconvert failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    let meta = std::fs::metadata(guard.path())
        .map_err(|err| AppError::Decode(format!("afconvert output missing: {err}")))?;
    if meta.len() == 0 {
        return Err(AppError::Decode(
            "afconvert produced an empty file".to_string(),
        ));
    }

    super::decode_temp_wav_as(guard.path(), path, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn afconvert_args_preserve_float32_wav_format_and_paths() {
        let input = Path::new("/tmp/sample track.m4a");
        let output = Path::new("/tmp/seamforge_out.wav");
        let args = build_afconvert_args(input, output);
        assert_eq!(
            args,
            vec![
                OsString::from("-f"),
                OsString::from("WAVE"),
                OsString::from("-d"),
                OsString::from("LEF32"),
                OsString::from("/tmp/sample track.m4a"),
                OsString::from("/tmp/seamforge_out.wav"),
            ]
        );
    }
}

#[cfg(any(target_os = "macos", test))]
use std::ffi::OsString;
#[cfg(any(target_os = "macos", test))]
use std::path::Path;

#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "macos")]
use seamforge_core::error::AppError;
#[cfg(target_os = "macos")]
use seamforge_core::model::AudioData;

#[cfg(target_os = "macos")]
use super::subprocess::decode_via_subprocess;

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
    let afconvert_bin = if Path::new("/usr/bin/afconvert").exists() {
        "/usr/bin/afconvert"
    } else {
        "afconvert"
    };
    decode_via_subprocess(
        afconvert_bin,
        "afconvert",
        path,
        build_afconvert_args,
        cancel,
    )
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

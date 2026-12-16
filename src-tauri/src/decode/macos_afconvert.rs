#[cfg(any(target_os = "macos", test))]
use std::ffi::OsString;
#[cfg(any(target_os = "macos", test))]
use std::path::{Component, Path};

#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "macos")]
use seamforge_core::error::AppError;
#[cfg(target_os = "macos")]
use seamforge_core::model::AudioData;

#[cfg(target_os = "macos")]
use super::subprocess::decode_via_subprocess;

#[cfg(any(target_os = "macos", test))]
fn anchor_afconvert_path(path: &Path) -> OsString {
    let starts_with_dash = path.as_os_str().as_encoded_bytes().starts_with(b"-");
    if starts_with_dash && matches!(path.components().next(), Some(Component::Normal(_))) {
        let mut anchored = OsString::from("./");
        anchored.push(path.as_os_str());
        anchored
    } else {
        path.as_os_str().to_os_string()
    }
}

#[cfg(any(target_os = "macos", test))]
fn build_afconvert_args(input: &Path, output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-f"),
        OsString::from("WAVE"),
        OsString::from("-d"),
        OsString::from("LEF32"),
        anchor_afconvert_path(input),
        anchor_afconvert_path(output),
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

    #[test]
    fn afconvert_args_anchor_relative_leading_dash_paths() {
        let args = build_afconvert_args(Path::new("-leading.m4a"), Path::new("-out.wav"));
        assert_eq!(
            args,
            vec![
                OsString::from("-f"),
                OsString::from("WAVE"),
                OsString::from("-d"),
                OsString::from("LEF32"),
                OsString::from("./-leading.m4a"),
                OsString::from("./-out.wav"),
            ]
        );

        let already = build_afconvert_args(Path::new("./-safe.m4a"), Path::new("plain.wav"));
        assert_eq!(already[4], OsString::from("./-safe.m4a"));
        assert_eq!(already[5], OsString::from("plain.wav"));
    }
}

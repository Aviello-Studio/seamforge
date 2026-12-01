use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::AppError;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
static PLATFORM_DECODE_SEQ: AtomicU64 = AtomicU64::new(1);

/// RAII guard for a temporary WAV file created by a platform audio decoder.
/// Removes the temporary file automatically when dropped.
#[derive(Debug)]
pub struct TempDecodedWav {
    pub path: PathBuf,
}

impl TempDecodedWav {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDecodedWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn next_temp_wav_path(prefix: &str) -> PathBuf {
    let seq = PLATFORM_DECODE_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "seamforge_{prefix}_{}_{}.wav",
        std::process::id(),
        seq
    ))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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

/// Platform-native fallback decoder that transcodes an unsupported container/codec
/// into a temporary 32-bit IEEE float WAV at the original sample rate.
///
/// - On macOS, uses the built-in CoreAudio `afconvert` utility (handles M4A, AAC,
///   ALAC, CAF, MOV, MP4 without external installs).
/// - On other non-Windows platforms (e.g. Linux), returns an informative error so
///   the caller falls through to the system `ffmpeg` fallback.
#[cfg(target_os = "macos")]
pub fn decode_platform_fallback(path: &Path) -> Result<TempDecodedWav, AppError> {
    use std::process::{Command, Stdio};

    let guard = TempDecodedWav::new(next_temp_wav_path("afconvert"));
    let afconvert_bin = if Path::new("/usr/bin/afconvert").exists() {
        "/usr/bin/afconvert"
    } else {
        "afconvert"
    };

    let output = Command::new(afconvert_bin)
        .args(build_afconvert_args(path, guard.path()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| AppError::Decode(format!("afconvert unavailable: {err}")))?;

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
        return Err(AppError::Decode("afconvert produced an empty file".to_string()));
    }

    Ok(guard)
}

/// Non-macOS stub: returns an informative error so the caller proceeds cleanly
/// to the system `ffmpeg` fallback (Windows handles Media Foundation directly in `audio_io.rs`).
#[cfg(not(target_os = "macos"))]
pub fn decode_platform_fallback(_path: &Path) -> Result<TempDecodedWav, AppError> {
    Err(AppError::Decode(
        "No OS-native fallback decoder available on this platform".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_decoded_wav_removes_file_on_drop() {
        let tmp_path = next_temp_wav_path("unit_test");
        std::fs::write(&tmp_path, b"RIFF").expect("should create temp wav marker");
        assert!(tmp_path.exists());

        {
            let guard = TempDecodedWav::new(tmp_path.clone());
            assert_eq!(guard.path(), tmp_path.as_path());
            assert!(guard.path.exists());
        }

        assert!(
            !tmp_path.exists(),
            "TempDecodedWav must remove temporary file when dropped"
        );
    }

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
    fn temp_wav_paths_are_unique() {
        let a = next_temp_wav_path("uniq");
        let b = next_temp_wav_path("uniq");
        assert_ne!(a, b);
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("wav"));
    }
}

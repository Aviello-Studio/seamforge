use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::error::AppError;

static PLATFORM_DECODE_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const DECODE_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub(crate) struct BoundedCommandOutput {
    pub status: ExitStatus,
    pub stderr: Vec<u8>,
}

fn format_timeout(timeout: Duration) -> String {
    if timeout.subsec_nanos() == 0 {
        format!("{}s", timeout.as_secs())
    } else {
        format!("{}ms", timeout.as_millis())
    }
}

pub(crate) fn run_command_with_timeout(
    cmd: &mut Command,
    label: &str,
    timeout: Duration,
) -> Result<BoundedCommandOutput, AppError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| AppError::Decode(format!("{label} unavailable: {err}")))?;

    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let start = Instant::now();
    let poll_interval = Duration::from_millis(20);

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = stderr_handle {
                        let _ = handle.join();
                    }
                    return Err(AppError::Decode(format!(
                        "{label} timed out after {}",
                        format_timeout(timeout)
                    )));
                }
                std::thread::sleep(poll_interval.min(timeout - elapsed));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_handle {
                    let _ = handle.join();
                }
                return Err(AppError::Decode(format!("{label} wait failed: {err}")));
            }
        }
    };

    let stderr = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    Ok(BoundedCommandOutput { status, stderr })
}

/// Temporary WAV file deleted on drop.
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

pub(crate) fn next_temp_wav_path(prefix: &str) -> PathBuf {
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

/// Transcodes unsupported formats to a temporary 32-bit float WAV via CoreAudio `afconvert`.
#[cfg(target_os = "macos")]
pub fn decode_platform_fallback(path: &Path) -> Result<TempDecodedWav, AppError> {
    let guard = TempDecodedWav::new(next_temp_wav_path("afconvert"));
    let afconvert_bin = if Path::new("/usr/bin/afconvert").exists() {
        "/usr/bin/afconvert"
    } else {
        "afconvert"
    };

    let mut cmd = Command::new(afconvert_bin);
    cmd.args(build_afconvert_args(path, guard.path()));
    let output = run_command_with_timeout(&mut cmd, "afconvert", DECODE_SUBPROCESS_TIMEOUT)?;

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

    Ok(guard)
}

// Windows uses Media Foundation in audio_io.rs; Linux falls through to ffmpeg.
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

    #[test]
    fn run_command_with_timeout_kills_stalled_child_and_returns_decode_error() {
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut c = Command::new("ping");
            c.args(["-n", "6", "127.0.0.1"])
                .creation_flags(CREATE_NO_WINDOW);
            c
        };

        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sleep");
            c.arg("5");
            c
        };

        let started = Instant::now();
        let err = run_command_with_timeout(&mut cmd, "test-decoder", Duration::from_millis(120))
            .expect_err("stalled command should time out");
        let elapsed = started.elapsed();

        assert!(
            matches!(err, AppError::Decode(_)),
            "expected AppError::Decode on timeout, got {err:?}"
        );
        let msg = err.to_string().to_ascii_lowercase();
        assert!(
            msg.contains("timed out") && msg.contains("test-decoder"),
            "timeout error should mention decoder and timeout: {msg}"
        );
        assert!(
            elapsed < Duration::from_secs(3),
            "child should be killed promptly on timeout, elapsed={elapsed:?}"
        );
    }
}

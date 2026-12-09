use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::AppError;

static PLATFORM_DECODE_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const DECODE_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(120);
const SUBPROCESS_POLL_INTERVAL: Duration = Duration::from_millis(20);
const MAX_STDERR_BYTES: u64 = 64 * 1024;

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

fn terminate_child(child: &mut Child, stderr_handle: Option<JoinHandle<Vec<u8>>>) {
    let _ = child.kill();
    let _ = child.wait();
    if let Some(handle) = stderr_handle {
        let _ = handle.join();
    }
}

pub(crate) fn run_command_with_timeout(
    cmd: &mut Command,
    label: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<BoundedCommandOutput, AppError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(AppError::Cancelled);
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| AppError::Decode(format!("{label} unavailable: {err}")))?;

    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut pipe).take(MAX_STDERR_BYTES).read_to_end(&mut buf);
            // Drain excess output into sink so a chatty subprocess cannot block on a full OS pipe.
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            buf
        })
    });

    let start = Instant::now();

    let status = loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            terminate_child(&mut child, stderr_handle);
            return Err(AppError::Cancelled);
        }

        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    terminate_child(&mut child, stderr_handle);
                    return Err(AppError::Decode(format!(
                        "{label} timed out after {}",
                        format_timeout(timeout)
                    )));
                }
                std::thread::sleep(SUBPROCESS_POLL_INTERVAL.min(timeout - elapsed));
            }
            Err(err) => {
                terminate_child(&mut child, stderr_handle);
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
    path: PathBuf,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[cfg(windows)]
    fn build_stalled_command() -> Command {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "6", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW);
        cmd
    }

    #[cfg(not(windows))]
    fn build_stalled_command() -> Command {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        cmd
    }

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
    fn temp_wav_paths_are_unique() {
        let a = next_temp_wav_path("uniq");
        let b = next_temp_wav_path("uniq");
        assert_ne!(a, b);
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("wav"));
    }

    #[test]
    fn run_command_with_timeout_kills_stalled_child_and_returns_decode_error() {
        let mut cmd = build_stalled_command();

        let started = Instant::now();
        let err =
            run_command_with_timeout(&mut cmd, "test-decoder", Duration::from_millis(120), None)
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

    #[test]
    fn run_command_with_timeout_kills_child_promptly_when_cancelled() {
        let mut cmd = build_stalled_command();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);

        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cancel_bg.store(true, Ordering::Release);
        });

        let started = Instant::now();
        let err = run_command_with_timeout(
            &mut cmd,
            "cancel-decoder",
            Duration::from_secs(10),
            Some(&cancel),
        )
        .expect_err("cancelled command must abort");
        let elapsed = started.elapsed();
        trigger.join().expect("trigger thread panicked");

        assert!(
            matches!(err, AppError::Cancelled),
            "expected AppError::Cancelled, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "cancelled child should terminate promptly, elapsed={elapsed:?}"
        );
    }

    #[test]
    fn run_command_with_timeout_caps_captured_stderr_to_64_kib() {
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut c = Command::new("cmd");
            c.args([
                "/C",
                "for /L %i in (1,1,2200) do @echo 0123456789012345678901234567890123456789 1>&2",
            ])
            .creation_flags(CREATE_NO_WINDOW);
            c
        };

        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                "i=0; while [ $i -lt 2200 ]; do echo 0123456789012345678901234567890123456789 >&2; i=$((i+1)); done",
            ]);
            c
        };

        let output =
            run_command_with_timeout(&mut cmd, "noisy-stderr", Duration::from_secs(10), None)
                .expect("noisy stderr command should exit cleanly without pipe deadlock");
        assert!(output.status.success());
        assert_eq!(output.stderr.len(), MAX_STDERR_BYTES as usize);
    }
}

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

pub(crate) const DECODE_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(120);
const INITIAL_POLL_INTERVAL: Duration = Duration::from_millis(2);
const MAX_POLL_INTERVAL: Duration = Duration::from_millis(20);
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

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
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

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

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
    let mut poll_interval = INITIAL_POLL_INTERVAL;

    let status = loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            terminate_child(&mut child);
            // Detach stderr reader on forced kill so a grandchild inheriting stderr cannot hang exit.
            drop(stderr_handle);
            return Err(AppError::Cancelled);
        }

        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    terminate_child(&mut child);
                    drop(stderr_handle);
                    return Err(AppError::Decode(format!(
                        "{label} timed out after {}",
                        format_timeout(timeout)
                    )));
                }
                std::thread::sleep(poll_interval.min(timeout - elapsed));
                poll_interval = (poll_interval * 2).min(MAX_POLL_INTERVAL);
            }
            Err(err) => {
                terminate_child(&mut child);
                drop(stderr_handle);
                return Err(AppError::Decode(format!("{label} wait failed: {err}")));
            }
        }
    };

    let stderr = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    Ok(BoundedCommandOutput { status, stderr })
}

/// Runs an external audio transcoder into a private `tempfile::TempDir`, validates the output,
/// and decodes the resulting temporary WAV via Symphonia while preserving original path metadata.
pub(super) fn decode_via_subprocess(
    program: &str,
    label: &str,
    input_path: &Path,
    build_args: impl FnOnce(&Path, &Path) -> Vec<OsString>,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    let tmp_dir = tempfile::Builder::new()
        .prefix(&format!("seamforge-{label}-"))
        .tempdir()
        .map_err(|err| AppError::Decode(format!("Failed to create temporary directory: {err}")))?;
    let tmp_wav = tmp_dir.path().join("decoded.wav");

    let mut cmd = Command::new(program);
    cmd.args(build_args(input_path, &tmp_wav));

    let output = run_command_with_timeout(&mut cmd, label, DECODE_SUBPROCESS_TIMEOUT, cancel)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Decode(format!(
            "{label} failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    let meta = std::fs::metadata(&tmp_wav)
        .map_err(|err| AppError::Decode(format!("{label} output missing: {err}")))?;
    if meta.len() == 0 {
        return Err(AppError::Decode(format!("{label} produced an empty file")));
    }

    super::decode_temp_wav_as(&tmp_wav, input_path, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[cfg(windows)]
    fn build_stalled_command() -> Command {
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "6", "127.0.0.1"]);
        cmd
    }

    #[cfg(not(windows))]
    fn build_stalled_command() -> Command {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        cmd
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
            let mut c = Command::new("cmd");
            c.args([
                "/C",
                "for /L %i in (1,1,2200) do @echo 0123456789012345678901234567890123456789 1>&2",
            ]);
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

        let out = run_command_with_timeout(&mut cmd, "noisy-stderr", Duration::from_secs(10), None)
            .expect("noisy stderr command should finish without pipe deadlock");
        assert!(out.status.success());
        assert_eq!(out.stderr.len(), MAX_STDERR_BYTES as usize);
    }
}

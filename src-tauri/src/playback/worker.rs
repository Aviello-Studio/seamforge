use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use seamforge_core::error::AppError;

use crate::runtime::lock_or_recover;

use super::atomics::PlaybackAtomics;
use super::device::{OutputStreamHandle, create_output_stream};
use super::protocol::SequencedCommand;

const GARBAGE_DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(25);
const COMMAND_FORWARD_TIMEOUT: Duration = Duration::from_millis(300);

pub(super) enum ControllerCommand {
    Forward(SequencedCommand),
    Shutdown,
}

pub(super) struct ExitSignal(pub(super) Arc<(Mutex<bool>, Condvar)>);

impl Drop for ExitSignal {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        *lock_or_recover(lock) = true;
        cv.notify_all();
    }
}

pub(super) fn forward_callback_command(
    endpoint: &mut OutputStreamHandle,
    mut cb_cmd: SequencedCommand,
    atomics: &PlaybackAtomics,
) -> bool {
    let deadline = Instant::now() + COMMAND_FORWARD_TIMEOUT;
    loop {
        endpoint.garbage_rx.drain();
        if endpoint.cb_tx.is_abandoned() {
            atomics.mark_unavailable_if_no_error("Audio output stream stopped accepting commands");
            return false;
        }
        match endpoint.cb_tx.push(cb_cmd) {
            Ok(()) => return true,
            Err(rtrb::PushError::Full(unsent)) => {
                if Instant::now() >= deadline {
                    atomics.mark_unavailable_if_no_error(
                        "Audio output command queue overflowed (stream stalled)",
                    );
                    return false;
                }
                cb_cmd = unsent;
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

pub(super) fn audio_controller_loop(
    rx: mpsc::Receiver<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
) {
    let atomics_init = Arc::clone(&atomics);
    run_controller_loop_with_factory(rx, atomics, move || create_output_stream(atomics_init));
}

pub(super) fn run_controller_loop_with_factory<F>(
    rx: mpsc::Receiver<ControllerCommand>,
    atomics: Arc<PlaybackAtomics>,
    init_stream: F,
) where
    F: FnOnce() -> Result<OutputStreamHandle, AppError>,
{
    let mut endpoint = match init_stream() {
        Ok(ep) => {
            atomics.mark_available();
            Some(ep)
        }
        Err(err) => {
            atomics.mark_unavailable(err.to_string());
            None
        }
    };

    let mut last_sent_seq = 0u64;

    loop {
        let needs_drain_poll = endpoint.is_some()
            && !atomics.has_fatal_stream_error()
            && atomics.applied_cmd_seq() < last_sent_seq;

        let next_cmd = if needs_drain_poll {
            match rx.recv_timeout(GARBAGE_DRAIN_POLL_INTERVAL) {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(ref mut ep) = endpoint {
                        ep.garbage_rx.drain();
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            if let Some(ref mut ep) = endpoint {
                ep.garbage_rx.drain();
            }
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };

        match next_cmd {
            ControllerCommand::Forward(cb_cmd) => {
                let failed = if let Some(ref mut ep) = endpoint {
                    let cmd_seq = cb_cmd.seq;
                    if forward_callback_command(ep, cb_cmd, &atomics) {
                        last_sent_seq = cmd_seq;
                        ep.garbage_rx.drain();
                        false
                    } else {
                        true
                    }
                } else {
                    false
                };

                if failed && let Some(ep) = endpoint.take() {
                    ep.stop_and_drop();
                }
            }
            ControllerCommand::Shutdown => break,
        }
    }

    if let Some(ep) = endpoint {
        ep.stop_and_drop();
    }
}

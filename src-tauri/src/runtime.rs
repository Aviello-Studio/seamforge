use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use seamforge_core::error::AppError;
use seamforge_core::session::Session;

use crate::playback::PlaybackController;

const DECODE_SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// Locks a mutex, recovering the inner value if a previous holder panicked.
pub(crate) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
struct CancelSlotState {
    active: Option<Arc<AtomicBool>>,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct CancelSlot {
    state: Mutex<CancelSlotState>,
}

impl CancelSlot {
    pub(crate) fn next_token(&self) -> Arc<AtomicBool> {
        let mut guard = lock_or_recover(&self.state);
        if guard.closed {
            return Arc::new(AtomicBool::new(true));
        }
        let next = Arc::new(AtomicBool::new(false));
        if let Some(prev) = guard.active.replace(Arc::clone(&next)) {
            prev.store(true, Ordering::Release);
        }
        next
    }

    pub(crate) fn cancel_current(&self) {
        let mut guard = lock_or_recover(&self.state);
        if let Some(token) = guard.active.take() {
            token.store(true, Ordering::Release);
        }
    }

    pub(crate) fn finish_token(&self, token: &Arc<AtomicBool>) {
        let mut guard = lock_or_recover(&self.state);
        if guard
            .active
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, token))
        {
            guard.active = None;
        }
    }

    pub(crate) fn shutdown(&self) {
        let mut guard = lock_or_recover(&self.state);
        guard.closed = true;
        if let Some(token) = guard.active.take() {
            token.store(true, Ordering::Release);
        }
    }
}

#[derive(Default)]
pub(crate) struct DecodeTracker {
    cancel: CancelSlot,
    active_workers: Mutex<usize>,
    idle_cv: Condvar,
}

pub(crate) struct DecodeWorkerGuard {
    tracker: Arc<DecodeTracker>,
    token: Arc<AtomicBool>,
}

impl Drop for DecodeWorkerGuard {
    fn drop(&mut self) {
        self.tracker.cancel.finish_token(&self.token);
        let mut count = lock_or_recover(&self.tracker.active_workers);
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.tracker.idle_cv.notify_all();
        }
    }
}

impl DecodeTracker {
    pub(crate) fn begin(self: &Arc<Self>) -> (Arc<AtomicBool>, DecodeWorkerGuard) {
        let mut count = lock_or_recover(&self.active_workers);
        *count += 1;
        drop(count);

        let token = self.cancel.next_token();
        let guard = DecodeWorkerGuard {
            tracker: Arc::clone(self),
            token: Arc::clone(&token),
        };
        (token, guard)
    }

    pub(crate) fn cancel_current(&self) {
        self.cancel.cancel_current();
    }

    pub(crate) fn shutdown(&self, wait_timeout: Duration) {
        self.cancel.shutdown();
        let count = lock_or_recover(&self.active_workers);
        let _ = self
            .idle_cv
            .wait_timeout_while(count, wait_timeout, |&mut active| active > 0);
    }
}

pub(crate) struct AppState {
    session: Mutex<Session>,
    analysis_cancel: CancelSlot,
    decode_tracker: Arc<DecodeTracker>,
    playback: PlaybackController,
}

impl AppState {
    pub(crate) fn new() -> Self {
        Self {
            session: Mutex::new(Session::new()),
            analysis_cancel: CancelSlot::default(),
            decode_tracker: Arc::new(DecodeTracker::default()),
            playback: PlaybackController::new(),
        }
    }

    pub(crate) fn lock_session(&self) -> Result<MutexGuard<'_, Session>, AppError> {
        self.session
            .lock()
            .map_err(|_| AppError::Internal("Lock error".to_string()))
    }

    pub(crate) fn playback(&self) -> &PlaybackController {
        &self.playback
    }

    pub(crate) fn analysis_cancel(&self) -> &CancelSlot {
        &self.analysis_cancel
    }

    pub(crate) fn decode_tracker(&self) -> &Arc<DecodeTracker> {
        &self.decode_tracker
    }

    pub(crate) fn shutdown(&self) {
        self.analysis_cancel.shutdown();
        self.decode_tracker.shutdown(DECODE_SHUTDOWN_WAIT);
        self.playback.shutdown();
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::subprocess::{TempDecodedWav, next_temp_wav_path, run_command_with_timeout};
    use std::process::Command;

    #[test]
    fn analysis_cancel_slot_isolates_per_run_tokens_on_mode_switch() {
        let slot = CancelSlot::default();

        let run1 = slot.next_token();
        assert!(!run1.load(Ordering::Acquire));

        let run2 = slot.next_token();
        assert!(run1.load(Ordering::Acquire));
        assert!(!run2.load(Ordering::Acquire));

        slot.finish_token(&run1);
        assert!(!run2.load(Ordering::Acquire));

        slot.cancel_current();
        assert!(run2.load(Ordering::Acquire));

        slot.shutdown();
        let after_shutdown = slot.next_token();
        assert!(after_shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn decode_tracker_shutdown_terminates_active_subprocess_and_drops_temp_wav() {
        let tracker = Arc::new(DecodeTracker::default());
        let (cancel, worker_guard) = tracker.begin();

        let tmp_path = next_temp_wav_path("shutdown_test");
        std::fs::write(&tmp_path, b"RIFF").expect("create temp wav marker");
        let tmp_path_check = tmp_path.clone();

        let worker = std::thread::spawn(move || {
            let _worker_guard = worker_guard;
            let _temp_guard = TempDecodedWav::new(tmp_path);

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

            run_command_with_timeout(
                &mut cmd,
                "shutdown-decoder",
                Duration::from_secs(10),
                Some(&cancel),
            )
        });

        std::thread::sleep(Duration::from_millis(60));
        tracker.shutdown(Duration::from_secs(2));

        let worker_result = worker.join().expect("decode worker panicked");
        assert!(
            matches!(worker_result, Err(AppError::Cancelled)),
            "expected AppError::Cancelled on shutdown, got {worker_result:?}"
        );
        assert!(
            !tmp_path_check.exists(),
            "shutdown must wait for worker Drop so TempDecodedWav is removed before exit"
        );
    }
}

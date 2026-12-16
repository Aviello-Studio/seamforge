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

pub(crate) struct CancelGuard<'a> {
    slot: &'a CancelSlot,
    token: Arc<AtomicBool>,
}

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        self.slot.finish_token(&self.token);
    }
}

impl CancelSlot {
    pub(crate) fn begin(&self) -> (Arc<AtomicBool>, CancelGuard<'_>) {
        let token = self.next_token();
        let guard = CancelGuard {
            slot: self,
            token: Arc::clone(&token),
        };
        (token, guard)
    }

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
    cancel_slot: CancelSlot,
    active_workers: Mutex<usize>,
    idle_cv: Condvar,
}

pub(crate) struct DecodeWorkerGuard {
    tracker: Arc<DecodeTracker>,
    token: Arc<AtomicBool>,
}

impl Drop for DecodeWorkerGuard {
    fn drop(&mut self) {
        self.tracker.cancel_slot.finish_token(&self.token);
        let mut active_workers = lock_or_recover(&self.tracker.active_workers);
        *active_workers = active_workers.saturating_sub(1);
        if *active_workers == 0 {
            self.tracker.idle_cv.notify_all();
        }
    }
}

impl DecodeTracker {
    pub(crate) fn begin(self: &Arc<Self>) -> (Arc<AtomicBool>, DecodeWorkerGuard) {
        {
            let mut active_workers = lock_or_recover(&self.active_workers);
            *active_workers += 1;
        }
        let token = self.cancel_slot.next_token();

        let worker_guard = DecodeWorkerGuard {
            tracker: Arc::clone(self),
            token: Arc::clone(&token),
        };
        (token, worker_guard)
    }

    pub(crate) fn cancel_current(&self) {
        self.cancel_slot.cancel_current();
    }

    pub(crate) fn shutdown(&self, wait_timeout: Duration) {
        self.cancel_slot.shutdown();
        let active_workers = lock_or_recover(&self.active_workers);
        let _ = self
            .idle_cv
            .wait_timeout_while(active_workers, wait_timeout, |count| *count > 0);
    }
}

pub(crate) struct AppState {
    session: Mutex<Session>,
    analysis_cancel: CancelSlot,
    render_tracker: CancelSlot,
    decode_tracker: Arc<DecodeTracker>,
    playback: PlaybackController,
    shut_down: AtomicBool,
}

impl AppState {
    pub(crate) fn new() -> Self {
        Self {
            session: Mutex::new(Session::new()),
            analysis_cancel: CancelSlot::default(),
            render_tracker: CancelSlot::default(),
            decode_tracker: Arc::new(DecodeTracker::default()),
            playback: PlaybackController::new(),
            shut_down: AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test() -> (Self, crate::playback::TestPlaybackDrain) {
        let (playback, drain) = PlaybackController::new_for_test();
        (
            Self {
                session: Mutex::new(Session::new()),
                analysis_cancel: CancelSlot::default(),
                render_tracker: CancelSlot::default(),
                decode_tracker: Arc::new(DecodeTracker::default()),
                playback,
                shut_down: AtomicBool::new(false),
            },
            drain,
        )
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

    pub(crate) fn render_tracker(&self) -> &CancelSlot {
        &self.render_tracker
    }

    pub(crate) fn decode_tracker(&self) -> &Arc<DecodeTracker> {
        &self.decode_tracker
    }

    pub(crate) fn shutdown(&self) {
        if self.shut_down.swap(true, Ordering::AcqRel) {
            return;
        }
        self.analysis_cancel.shutdown();
        self.render_tracker.shutdown();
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
    use crate::decode::subprocess::run_command_with_timeout;
    use std::process::Command;

    #[test]
    fn analysis_cancel_slot_isolates_per_run_tokens_on_mode_switch() {
        let slot = CancelSlot::default();

        let (run1, guard1) = slot.begin();
        assert!(!run1.load(Ordering::Acquire));

        let (run2, guard2) = slot.begin();
        assert!(run1.load(Ordering::Acquire));
        assert!(!run2.load(Ordering::Acquire));

        drop(guard1);
        assert!(!run2.load(Ordering::Acquire));

        slot.cancel_current();
        assert!(run2.load(Ordering::Acquire));
        drop(guard2);

        slot.shutdown();
        let after_shutdown = slot.next_token();
        assert!(after_shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn render_tracker_cancels_prior_token_when_new_render_begins() {
        let (state, _drain) = AppState::new_for_test();

        let (render1, guard1) = state.render_tracker().begin();
        assert!(!render1.load(Ordering::Acquire));

        let (render2, guard2) = state.render_tracker().begin();
        assert!(render1.load(Ordering::Acquire));
        assert!(!render2.load(Ordering::Acquire));

        drop(guard1);
        assert!(!render2.load(Ordering::Acquire));

        state.shutdown();
        assert!(render2.load(Ordering::Acquire));
        drop(guard2);
    }

    #[test]
    fn decode_tracker_shutdown_terminates_active_subprocess_and_drops_temp_dir() {
        let tracker = Arc::new(DecodeTracker::default());
        let (cancel, worker_guard) = tracker.begin();

        let tmp_dir = tempfile::Builder::new()
            .prefix("seamforge-shutdown-test-")
            .tempdir()
            .expect("create temp dir");
        let tmp_path = tmp_dir.path().join("decoded.wav");
        std::fs::write(&tmp_path, b"RIFF").expect("create temp wav marker");
        let tmp_path_check = tmp_path.clone();

        let worker = std::thread::spawn(move || {
            let _worker_guard = worker_guard;
            let _temp_dir = tmp_dir;

            #[cfg(windows)]
            let mut cmd = {
                let mut c = Command::new("ping");
                c.args(["-n", "6", "127.0.0.1"]);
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
            "shutdown must wait for worker Drop so temp files are removed before exit"
        );
    }
}

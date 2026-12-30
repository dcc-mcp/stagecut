//! Route console cancellation to the current take. Requesting a stop is
//! separate from proving that a window was destroyed or a video was saved.
use anyhow::{ensure, Context, Result};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

#[derive(Default)]
struct Signals {
    at: Arc<OnceLock<Instant>>,
    cause: OnceLock<&'static str>,
    #[cfg(windows)]
    released: std::sync::atomic::AtomicBool,
}

impl Signals {
    fn request(&self, cause: &'static str, now: Instant) {
        self.cause.get_or_init(|| {
            let _ = self.at.set(now);
            cause
        });
    }
}

static ACTIVE: Mutex<Weak<Signals>> = Mutex::new(Weak::new());

fn active() -> Option<Arc<Signals>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
}

pub(super) struct RecordingControl {
    signals: Arc<Signals>,
    pub attached: bool,
}

impl RecordingControl {
    pub fn install() -> Result<Self> {
        let signals = Arc::new(Signals::default());
        {
            let mut slot = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(
                slot.upgrade().is_none(),
                "Recording controls are already in use"
            );
            *slot = Arc::downgrade(&signals);
        }
        let attached = platform::install().context("Install recording control handler")?;
        Ok(Self { signals, attached })
    }

    pub fn interrupted(&self) -> Arc<OnceLock<Instant>> {
        self.signals.at.clone()
    }

    pub fn cause(&self) -> Option<&'static str> {
        self.signals.cause.get().copied()
    }
}

impl Drop for RecordingControl {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            self.signals
                .released
                .store(true, std::sync::atomic::Ordering::Release);
            if self.attached {
                platform::uninstall();
            }
        }
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Weak::new();
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use windows::core::BOOL;
    use windows::Win32::System::Console::{
        GetConsoleCP, SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT,
        CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };

    fn classify(code: u32) -> Option<(&'static str, bool)> {
        match code {
            CTRL_C_EVENT => Some(("ctrl_c", false)),
            CTRL_BREAK_EVENT => Some(("ctrl_break", false)),
            CTRL_CLOSE_EVENT => Some(("console_close", true)),
            CTRL_LOGOFF_EVENT => Some(("logoff", true)),
            CTRL_SHUTDOWN_EVENT => Some(("shutdown", true)),
            _ => None,
        }
    }

    // Returning immediately from CTRL_CLOSE may lose the encoder trailer.
    // Wait only for publication/error, never indefinitely or with a lock held.
    fn notify(signals: &Signals, code: u32, close_budget: Duration) -> bool {
        let Some((cause, closing)) = classify(code) else {
            return false;
        };
        let now = Instant::now();
        signals.request(cause, now);
        if closing {
            while !signals.released.load(Ordering::Acquire) {
                let left = close_budget.saturating_sub(now.elapsed());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
        }
        true
    }

    unsafe extern "system" fn handle(code: u32) -> BOOL {
        BOOL::from(active().is_some_and(|signals| notify(&signals, code, Duration::from_secs(4))))
    }

    pub(super) fn install() -> Result<bool> {
        // CREATE_NO_WINDOW has no console. Target destruction and deadlines
        // must work independently of delivery of any console notification.
        if unsafe { GetConsoleCP() } == 0 {
            return Ok(false);
        }
        unsafe { SetConsoleCtrlHandler(Some(handle), true) }?;
        Ok(true)
    }

    pub(super) fn uninstall() {
        let _ = unsafe { SetConsoleCtrlHandler(Some(handle), false) };
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn control_codes_are_not_source_destruction_and_unknown_events_pass_through() {
            for (code, expected) in [
                (CTRL_C_EVENT, "ctrl_c"),
                (CTRL_BREAK_EVENT, "ctrl_break"),
                (CTRL_CLOSE_EVENT, "console_close"),
                (CTRL_LOGOFF_EVENT, "logoff"),
                (CTRL_SHUTDOWN_EVENT, "shutdown"),
            ] {
                let signals = Signals::default();
                assert!(notify(&signals, code, Duration::ZERO));
                assert!(signals.at.get().is_some());
                assert_eq!(signals.cause.get(), Some(&expected));
            }
            let signals = Signals::default();
            assert!(!notify(&signals, u32::MAX, Duration::ZERO));
            assert!(signals.at.get().is_none());
        }

        #[test]
        fn repeated_controls_keep_first_cutoff_and_close_wait_is_bounded() {
            let signals = Signals::default();
            let first = Instant::now();
            signals.request("ctrl_break", first);
            assert!(notify(
                &signals,
                CTRL_CLOSE_EVENT,
                Duration::from_millis(15)
            ));
            assert_eq!(signals.cause.get(), Some(&"ctrl_break"));
            assert_eq!(signals.at.get(), Some(&first));
            assert!(first.elapsed() < Duration::from_secs(1));
            signals.released.store(true, Ordering::Release);
            let start = Instant::now();
            assert!(notify(&signals, CTRL_CLOSE_EVENT, Duration::from_secs(3)));
            assert!(start.elapsed() < Duration::from_secs(1));
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub(super) fn install() -> Result<bool> {
        static HANDLER: OnceLock<Result<bool, String>> = OnceLock::new();
        let result = HANDLER.get_or_init(|| {
            match ctrlc::set_handler(|| {
                if let Some(signals) = active() {
                    signals.request("ctrl_c", Instant::now());
                }
            }) {
                Ok(()) => Ok(true),
                Err(ctrlc::Error::MultipleHandlers) => Ok(false),
                Err(e) => Err(e.to_string()),
            }
        });
        result.clone().map_err(anyhow::Error::msg)
    }
}

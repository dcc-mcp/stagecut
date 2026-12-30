//! Default policy: once the window hides, stop using WGC. An application may destroy
//! the HWND a little later while shutting down its WebViews.
use super::{Source, WindowOwner};
use anyhow::{ensure, Result};
use std::fmt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{OpenThread, WaitForSingleObject, THREAD_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible};

// The original short wait is the maximum when Windows denies a thread
// handle. Only a binding pinned before WGC starts gets the longer deadline.
const SHORT_WAIT: Duration = Duration::from_secs(2);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Debug)]
pub(super) struct WindowBinding {
    pub(super) owner: WindowOwner,
    thread: Option<Arc<OwnedHandle>>,
}

fn pin_thread(id: u32) -> Option<Arc<OwnedHandle>> {
    // Synchronization only. Hold the original object through WGC teardown.
    let handle = unsafe { OpenThread(THREAD_SYNCHRONIZE, false, id) }.ok()?;
    // SAFETY: OpenThread returned a new, non-inheritable owned handle.
    Some(Arc::new(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
}

/// Metadata-only proof can outlive the WGC worker and its native teardown.
#[derive(Clone, Debug)]
pub(in crate::record) struct HiddenWindow(pub(super) WindowBinding);

impl fmt::Display for HiddenWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Capture window is hidden and destruction has not been verified")
    }
}

impl std::error::Error for HiddenWindow {}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum State {
    Hidden,
    Destroyed,
}

fn classify(
    bound: WindowOwner,
    current: Option<WindowOwner>,
    exists: bool,
    minimized: bool,
    visible: bool,
) -> Result<State> {
    ensure!(!minimized, "Capture window was minimized");
    ensure!(
        !visible,
        "Capture window is visible again or its client is unavailable"
    );
    if current.is_none() && !exists {
        return Ok(State::Destroyed);
    }
    ensure!(
        current == Some(bound) && exists,
        "Capture window identity changed or is unavailable"
    );
    Ok(State::Hidden)
}

fn check_generation(owner: WindowOwner, before: Option<WindowOwner>, exited: bool) -> Result<()> {
    ensure!(
        before.is_none() || (!exited && before == Some(owner)),
        "Capture window identity changed"
    );
    Ok(())
}

impl WindowBinding {
    pub(super) fn pinned(owner: WindowOwner) -> Result<Self> {
        let thread = pin_thread(owner.thread);
        ensure!(thread.is_some(), "Cannot pin the original window thread");
        let binding = Self { owner, thread };
        ensure!(
            binding.current_owner()? == Some(owner),
            "Capture window identity changed"
        );
        Ok(binding)
    }

    pub(super) fn bind(source: &Source) -> Result<Self> {
        let owner = WindowOwner::bind(source)?;
        let thread = pin_thread(owner.thread);
        ensure!(owner.current(), "Capture window identity changed");
        Ok(Self { owner, thread })
    }

    fn thread_exited(&self) -> Result<bool> {
        let Some(thread) = &self.thread else {
            return Ok(false);
        };
        // The signal can disqualify a recycled owner, never prove destruction.
        match unsafe { WaitForSingleObject(HANDLE(thread.as_raw_handle()), 0) } {
            WAIT_TIMEOUT => Ok(false),
            WAIT_OBJECT_0 => Ok(true),
            _ => anyhow::bail!("Capture window thread state is unavailable"),
        }
    }

    pub(super) fn current_owner(&self) -> Result<Option<WindowOwner>> {
        let exited = self.thread_exited()?;
        let current = WindowOwner::lookup(self.owner.handle);
        check_generation(self.owner, current, exited)?;
        Ok(current)
    }

    pub(super) fn probe(&self) -> Result<State> {
        let owner = self.owner;
        let hwnd = HWND(owner.handle as *mut _);
        // Reject even a transient change of owner. Never follow a different
        // window, infer destruction from visibility, or consult the desktop.
        let before = self.current_owner()?;
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let current = WindowOwner::lookup(owner.handle);
        let exists = unsafe { IsWindow(Some(hwnd)).as_bool() };
        ensure!(
            before.is_some() || current.is_none(),
            "Capture window identity changed"
        );
        classify(owner, current, exists, minimized, visible)
    }
}

fn destruction_budget(pinned: bool) -> Duration {
    if pinned {
        SHUTDOWN_WAIT
    } else {
        SHORT_WAIT
    }
}

impl HiddenWindow {
    pub(in crate::record) fn confirm(
        &self,
        since: Instant,
        interrupted: impl Fn() -> bool,
    ) -> Result<Duration> {
        wait_for_destruction(
            destruction_budget(self.0.thread.is_some()),
            || since.elapsed(),
            || {
                ensure!(
                    !interrupted(),
                    "Interrupted before window destruction was verified"
                );
                self.0.probe()
            },
            std::thread::sleep,
        )
    }
}

fn wait_for_destruction(
    budget: Duration,
    elapsed: impl Fn() -> Duration,
    mut sample: impl FnMut() -> Result<State>,
    mut wait: impl FnMut(Duration),
) -> Result<Duration> {
    // A single clock starts at first hide. WGC teardown, probes and scheduler
    // overruns all count. No sample can renew the deadline or extend the video.
    while elapsed() <= budget {
        let state = sample()?;
        let at = elapsed();
        if state == State::Destroyed && at <= budget {
            return Ok(at);
        }
        if at >= budget {
            break;
        }
        wait(POLL.min(budget - at));
    }
    anyhow::bail!(
        "Capture window destruction was not confirmed within {} ms of hiding",
        budget.as_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const OWNER: WindowOwner = WindowOwner {
        handle: 101,
        pid: 22,
        thread: 33,
    };

    #[test]
    fn teardown_may_take_several_polls_but_stops_at_verifiable_destruction() {
        let elapsed = Cell::new(Duration::ZERO);
        let result = wait_for_destruction(
            destruction_budget(false),
            || elapsed.get(),
            || {
                let live = elapsed.get() < Duration::from_millis(750);
                classify(OWNER, live.then_some(OWNER), live, false, false)
            },
            |delay| elapsed.set(elapsed.get() + delay),
        );
        assert_eq!(result.unwrap(), Duration::from_millis(750));
    }

    #[test]
    fn slow_webview_shutdown_can_outlive_the_old_two_second_deadline() {
        // WGC teardown can itself consume more than two seconds. The
        // original HWND stays hidden until the application destroys it.
        let elapsed = Cell::new(Duration::from_millis(2_350));
        let destroyed_at = Duration::from_millis(8_475);
        let result = wait_for_destruction(
            destruction_budget(true),
            || elapsed.get(),
            || {
                let live = elapsed.get() < destroyed_at;
                classify(OWNER, live.then_some(OWNER), live, false, false)
            },
            |delay| elapsed.set(elapsed.get() + delay),
        );
        assert_eq!(result.unwrap(), destroyed_at);
        assert_eq!(elapsed.get(), destroyed_at);
    }

    #[test]
    fn a_tray_window_is_not_a_shutdown_even_at_the_deadline() {
        for (pinned, seconds) in [(false, 2), (true, 15)] {
            let elapsed = Cell::new(Duration::from_millis(7));
            let result = wait_for_destruction(
                destruction_budget(pinned),
                || elapsed.get(),
                || Ok(State::Hidden),
                |delay| {
                    assert!(delay <= POLL && !delay.is_zero());
                    elapsed.set(elapsed.get() + delay);
                },
            );
            assert!(result.is_err());
            assert_eq!(elapsed.get(), Duration::from_secs(seconds));
        }
    }

    #[test]
    fn deadline_counts_teardown_and_the_duration_of_the_last_probe() {
        let deadline = destruction_budget(true);
        let elapsed = Cell::new(deadline);
        let no_sleep = |_| panic!("deadline already reached");
        let result = wait_for_destruction(
            deadline,
            || elapsed.get(),
            || Ok(State::Destroyed),
            no_sleep,
        );
        assert_eq!(result.unwrap(), deadline);
        assert!(wait_for_destruction(
            deadline,
            || elapsed.get(),
            || {
                elapsed.set(deadline + Duration::from_nanos(1));
                Ok(State::Destroyed)
            },
            no_sleep,
        )
        .is_err());
        assert!(wait_for_destruction(
            deadline,
            || elapsed.get(),
            || panic!("teardown already consumed the budget"),
            no_sleep,
        )
        .is_err());
    }

    #[test]
    fn hidden_marker_retains_the_original_kernel_thread_after_capture_drops() {
        // Exercise a real kernel handle without creating or probing a window.
        let (tx, rx) = std::sync::mpsc::channel();
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            tx.send(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() })
                .unwrap();
            let _ = hold.recv();
        });
        let id = rx.recv().unwrap();
        let binding = WindowBinding {
            owner: WindowOwner {
                thread: id,
                ..OWNER
            },
            thread: pin_thread(id),
        };
        assert!(binding.thread.is_some());
        let hidden = HiddenWindow(binding.clone());
        drop(binding);
        assert!(!hidden.0.thread_exited().unwrap());
        drop(release);
        worker.join().unwrap();
        assert!(hidden.0.thread_exited().unwrap());
    }

    #[test]
    fn thread_exit_rejects_recycled_ids_but_does_not_prove_hwnd_destruction() {
        assert!(check_generation(OWNER, Some(OWNER), false).is_ok());
        assert!(check_generation(OWNER, Some(OWNER), true).is_err());
        assert!(check_generation(OWNER, None, true).is_ok());
        assert!(classify(OWNER, None, true, false, false).is_err());
        assert_eq!(
            classify(OWNER, None, false, false, false).unwrap(),
            State::Destroyed
        );
    }

    #[test]
    fn ambiguous_or_replaced_owner_cannot_confirm_destruction() {
        for replacement in [
            WindowOwner {
                handle: 102,
                ..OWNER
            },
            WindowOwner { pid: 23, ..OWNER },
            WindowOwner {
                thread: 34,
                ..OWNER
            },
        ] {
            assert!(check_generation(OWNER, Some(replacement), false).is_err());
            assert!(classify(OWNER, Some(replacement), true, false, false).is_err());
            assert!(classify(OWNER, Some(replacement), false, false, false).is_err());
        }
        assert!(classify(OWNER, None, true, false, false).is_err());
        assert!(classify(OWNER, Some(OWNER), false, false, false).is_err());
    }

    #[test]
    fn minimized_reappeared_or_unknown_stops_the_wait_immediately() {
        for (minimized, visible, current) in [
            (true, false, Some(OWNER)),
            (true, true, Some(OWNER)),
            (false, true, Some(OWNER)),
            (false, false, None),
            (false, false, Some(WindowOwner { pid: 44, ..OWNER })),
        ] {
            let elapsed = Cell::new(SHORT_WAIT);
            let result = wait_for_destruction(
                destruction_budget(true),
                || elapsed.get(),
                || {
                    if elapsed.get() == SHORT_WAIT {
                        return Ok(State::Hidden);
                    }
                    classify(OWNER, current, true, minimized, visible)
                },
                |delay| elapsed.set(elapsed.get() + delay),
            );
            assert!(result.is_err());
            assert_eq!(elapsed.get(), SHORT_WAIT + POLL);
        }
    }
}

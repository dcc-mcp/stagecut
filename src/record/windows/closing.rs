//! Once the bound window hides, stop using WGC. An application may destroy
//! the HWND a little later while shutting down its WebViews.
use super::WindowOwner;
use anyhow::{ensure, Result};
use std::fmt;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible};

const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(25);

/// A provisional stop. Only the recording worker can turn it into a
/// confirmed end after dropping the capture session and freezing its clock.
#[derive(Debug)]
pub(in crate::record) struct HiddenWindow(pub(super) WindowOwner);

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

impl HiddenWindow {
    pub(super) fn probe(&self) -> Result<State> {
        let owner = self.0;
        let hwnd = HWND(owner.handle as *mut _);
        // Reject even a transient change of owner. Never follow a different
        // window, infer destruction from visibility, or consult the desktop.
        let before = WindowOwner::lookup(owner.handle);
        ensure!(
            before.is_none_or(|v| v == owner),
            "Capture window identity changed"
        );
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

    pub(in crate::record) fn confirm(&self, since: Instant) -> Result<Duration> {
        wait_for_destruction(
            || {
                // Closing the WGC session itself can consume the deadline.
                ensure!(since.elapsed() <= GRACE, "{}", timeout_message());
                Ok((self.probe()?, since.elapsed()))
            },
            std::thread::sleep,
        )
    }
}

fn timeout_message() -> String {
    format!(
        "Capture window destruction was not confirmed within {} ms of hiding",
        GRACE.as_millis()
    )
}

fn wait_for_destruction(
    mut sample: impl FnMut() -> Result<(State, Duration)>,
    mut wait: impl FnMut(Duration),
) -> Result<Duration> {
    loop {
        let (state, elapsed) = sample()?;
        if state == State::Destroyed && elapsed <= GRACE {
            return Ok(elapsed);
        }
        ensure!(elapsed < GRACE, "{}", timeout_message());
        wait(POLL.min(GRACE - elapsed));
    }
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
            || {
                let at = elapsed.get();
                let live = at < Duration::from_millis(750);
                let state = classify(OWNER, live.then_some(OWNER), live, false, false)?;
                Ok((state, at))
            },
            |delay| elapsed.set(elapsed.get() + delay),
        );
        assert_eq!(result.unwrap(), Duration::from_millis(750));
    }

    #[test]
    fn a_tray_window_is_not_a_shutdown_even_at_the_deadline() {
        let elapsed = Cell::new(Duration::ZERO);
        let result = wait_for_destruction(
            || Ok((State::Hidden, elapsed.get())),
            |delay| elapsed.set(elapsed.get() + delay),
        );
        assert!(result.is_err());
        assert_eq!(elapsed.get(), GRACE);
        assert!(wait_for_destruction(
            || Ok((State::Destroyed, GRACE + Duration::from_millis(1))),
            |_| panic!("deadline already passed"),
        )
        .is_err());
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
            let mut step = 0;
            let result = wait_for_destruction(
                || {
                    step += 1;
                    match step {
                        1 => Ok((State::Hidden, Duration::ZERO)),
                        2 => Ok((classify(OWNER, current, true, minimized, visible)?, POLL)),
                        _ => panic!("must not wait for a later disappearance"),
                    }
                },
                |_| {},
            );
            assert!(result.is_err());
            assert_eq!(step, 2);
        }
    }
}

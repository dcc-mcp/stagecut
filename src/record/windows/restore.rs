//! Opt-in Windows recovery. A single worker owns the original thread handle,
//! the window lifetime watch and exactly one WGC item for the entire take.
use super::closing::{HiddenWindow, WindowBinding};
use super::window::WgcCapture;
use super::{enable_dpi_awareness, window_source, WindowOwner};
use crate::record::{
    CapturedFrame, CursorMode, PlatformCaptureSession, RecordingTarget, Source, StartupGap,
};
use anyhow::{bail, ensure, Context, Result};
use std::cell::Cell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassLongW, IsIconic, IsWindow, IsWindowVisible, PeekMessageW,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_MINIMIZESTART, GA_ROOT, GCW_ATOM, MSG, OBJID_WINDOW,
    PM_NOREMOVE, WINEVENT_OUTOFCONTEXT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::record) struct Paused(pub(in crate::record) &'static str);

impl std::fmt::Display for Paused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Capture window was {}", self.0)
    }
}

impl std::error::Error for Paused {}

// The worker has no application windows. Out-of-context notifications arrive
// on this thread only, including during the startup wait before WGC can bind.
// A new window on the same GUI thread may recycle all three numeric IDs.
#[derive(Clone, Copy, Default)]
struct WindowEvents {
    handle: usize,
    replaced: bool,
    interrupted: Option<Paused>,
}

thread_local! {
    static WATCH: Cell<WindowEvents> = Cell::new(WindowEvents::default());
}

unsafe extern "system" fn lifecycle(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0 && child == 0 {
        let mut state = WATCH.get();
        if state.handle == 0 || hwnd.0 as usize != state.handle {
            return;
        }
        // A complete hide/restore can fall between the pre/post readback probes.
        // A show event cannot clear an interruption or a lifetime change.
        match event {
            EVENT_OBJECT_CREATE | EVENT_OBJECT_DESTROY => state.replaced = true,
            EVENT_SYSTEM_MINIMIZESTART => state.interrupted = Some(Paused("minimized")),
            EVENT_OBJECT_HIDE => state.interrupted = Some(Paused("hidden")),
            EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
                state.interrupted = Some(Paused("cloaked"))
            }
            _ => return,
        }
        WATCH.set(state);
    }
}

struct Lifetime(Vec<HWINEVENTHOOK>);

impl Lifetime {
    fn watch(owner: WindowOwner) -> Result<Self> {
        let mut watch = Self(Vec::new());
        WATCH.set(WindowEvents {
            handle: owner.handle,
            ..Default::default()
        });
        for (start, end) in [
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            let hook = unsafe {
                SetWinEventHook(
                    start,
                    end,
                    None,
                    Some(lifecycle),
                    owner.pid,
                    owner.thread,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            ensure!(
                !hook.is_invalid(),
                "Cannot verify the original window lifetime"
            );
            watch.0.push(hook);
        }
        Ok(watch)
    }

    fn check(&self) -> Result<Option<Paused>> {
        // Pump only the recorder worker's own event queue. Never dispatch
        // commands to the captured application or change its visibility.
        unsafe {
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
        }
        let mut state = WATCH.get();
        ensure!(!state.replaced, "Capture window identity changed");
        let cause = state.interrupted.take();
        WATCH.set(state);
        Ok(cause)
    }
}

impl Drop for Lifetime {
    fn drop(&mut self) {
        for hook in self.0.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
        WATCH.set(WindowEvents::default());
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Visibility {
    Visible,
    Paused(Paused),
    Destroyed,
}

struct Identity {
    bound: WindowBinding,
    class: u32,
    lifetime: Lifetime,
}

impl Identity {
    fn pin(id: &str) -> Result<Self> {
        let handle = id.parse::<usize>().context("Invalid Windows window id")?;
        ensure!(
            handle != 0 && handle.to_string() == id,
            "Invalid Windows window id"
        );
        let owner = WindowOwner::lookup(handle).context("Unknown window source")?;
        let lifetime = Lifetime::watch(owner)?;
        let bound = WindowBinding::pinned(owner)?;
        let class = unsafe { GetClassLongW(HWND(handle as *mut _), GCW_ATOM) };
        ensure!(class != 0, "Cannot identify window class");
        Ok(Self {
            bound,
            class,
            lifetime,
        })
    }

    fn hwnd(&self) -> HWND {
        HWND(self.bound.owner.handle as *mut _)
    }

    fn probe(&self) -> Result<Visibility> {
        let hwnd = self.hwnd();
        if self.bound.current_owner()?.is_none() {
            ensure!(
                !unsafe { IsWindow(Some(hwnd)).as_bool() },
                "Window owner unavailable"
            );
            return Ok(Visibility::Destroyed);
        }
        let state = unsafe {
            ensure!(
                GetAncestor(hwnd, GA_ROOT) == hwnd && GetClassLongW(hwnd, GCW_ATOM) == self.class,
                "Capture window identity changed"
            );
            if IsIconic(hwnd).as_bool() {
                Visibility::Paused(Paused("minimized"))
            } else if !IsWindowVisible(hwnd).as_bool() {
                Visibility::Paused(Paused("hidden"))
            } else {
                let mut cloaked = 0u32;
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                )
                .context("Cannot verify window visibility")?;
                if cloaked != 0 {
                    Visibility::Paused(Paused("cloaked"))
                } else if self.bound.owner.client_bounds().is_none() {
                    Visibility::Paused(Paused("client_unavailable"))
                } else {
                    Visibility::Visible
                }
            }
        };
        let interruption = self.lifetime.check()?;
        ensure!(
            self.bound.current_owner()? == Some(self.bound.owner),
            "Capture window identity changed"
        );
        match state {
            Visibility::Visible => Ok(interruption.map_or(state, Visibility::Paused)),
            _ => Ok(state),
        }
    }
}

fn wait_for_source(
    budget: Duration,
    interrupted: &OnceLock<Instant>,
    mut probe: impl FnMut() -> Result<Visibility>,
    mut source: impl FnMut() -> Option<Source>,
    now: impl Fn() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> Result<(Source, Option<StartupGap>)> {
    let mut startup_gap: Option<StartupGap> = None;
    loop {
        ensure!(
            interrupted.get().is_none(),
            "Capture interrupted before first frame"
        );
        let observed = now();
        ensure!(
            startup_gap.is_none_or(|(at, _)| observed < at + budget),
            "Window did not return within {} ms",
            budget.as_millis()
        );
        let reason = match probe()? {
            Visibility::Destroyed => bail!("Window destroyed before first frame"),
            Visibility::Paused(pause) => pause.0,
            Visibility::Visible => {
                if let Some(source) = source() {
                    match probe()? {
                        Visibility::Visible => {
                            ensure!(
                                startup_gap.is_none_or(|(at, _)| now() < at + budget),
                                "Window did not return within {} ms",
                                budget.as_millis()
                            );
                            return Ok((source, startup_gap));
                        }
                        Visibility::Destroyed => bail!("Window destroyed before first frame"),
                        Visibility::Paused(pause) => pause.0,
                    }
                } else {
                    "client_unavailable"
                }
            }
        };
        let (at, _) = *startup_gap.get_or_insert((observed, reason));
        let remaining = (at + budget).saturating_duration_since(now());
        ensure!(
            !remaining.is_zero(),
            "Window did not return within {} ms",
            budget.as_millis()
        );
        sleep(Duration::from_millis(12).min(remaining));
    }
}

pub(in crate::record) fn open(
    id: &str,
    cursor: CursorMode,
    follow: bool,
    budget: Duration,
    interrupted: &OnceLock<Instant>,
) -> Result<(Box<dyn PlatformCaptureSession>, RecordingTarget)> {
    enable_dpi_awareness();
    let identity = Identity::pin(id)?;
    let (source, startup_gap) = wait_for_source(
        budget,
        interrupted,
        || identity.probe(),
        || unsafe { window_source(identity.hwnd()) },
        Instant::now,
        std::thread::sleep,
    )?;
    let freshness = if startup_gap.is_some() {
        Freshness::WaitingAfter(qpc_time()?)
    } else {
        Freshness::Live
    };
    let target = RecordingTarget {
        source: source.clone(),
        backend: "windows".into(),
        startup_gap,
        window_owner: Some(identity.bound.owner),
    };
    let capture = WgcCapture::open_bound_window(source, cursor, follow, identity.bound.clone())?;
    Ok((
        Box::new(Session {
            identity,
            capture,
            freshness,
        }),
        target,
    ))
}

// SystemRelativeTime is in 100 ns units of the performance counter. A
// notification or a nonempty frame pool alone says nothing about freshness.
fn qpc_time() -> Result<i64> {
    let (mut counter, mut frequency) = (0, 0);
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut counter)?;
    }
    ensure!(frequency > 0 && counter >= 0, "Invalid compositor clock");
    Ok((i128::from(counter) * 10_000_000 / i128::from(frequency)).try_into()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freshness {
    Live,
    Suspended,
    WaitingAfter(i64),
}

struct Session {
    identity: Identity,
    capture: WgcCapture,
    freshness: Freshness,
}

impl Freshness {
    fn pause(&mut self, cause: Paused) -> Result<CapturedFrame> {
        *self = Self::Suspended;
        Err(cause.into())
    }

    fn poll(
        &mut self,
        mut probe: impl FnMut() -> Result<Visibility>,
        clock: impl FnOnce() -> Result<i64>,
        read: impl FnOnce(Option<i64>) -> Result<CapturedFrame>,
    ) -> Result<CapturedFrame> {
        match probe()? {
            Visibility::Destroyed => return Ok(CapturedFrame::SourceEnded),
            Visibility::Paused(cause) => return self.pause(cause),
            Visibility::Visible => {}
        }
        if *self == Self::Suspended {
            *self = Self::WaitingAfter(clock()?);
        }
        let after = match *self {
            Self::WaitingAfter(at) => Some(at),
            _ => None,
        };
        let result = read(after);
        // A hide during readback invalidates the entire in-flight image.
        match probe()? {
            Visibility::Destroyed => return Ok(CapturedFrame::SourceEnded),
            Visibility::Paused(cause) => return self.pause(cause),
            Visibility::Visible => {}
        }
        match result {
            Err(e) if e.is::<HiddenWindow>() => self.pause(Paused("hidden")),
            Err(e) => match e.downcast::<Paused>() {
                Ok(cause) => self.pause(cause),
                Err(error) => Err(error),
            },
            Ok(CapturedFrame::Image(image)) => {
                *self = Self::Live;
                Ok(CapturedFrame::Image(image))
            }
            other => other,
        }
    }
}

impl PlatformCaptureSession for Session {
    fn capture_mode(&self) -> &'static str {
        self.capture.capture_mode()
    }

    fn is_event_driven(&self) -> bool {
        true
    }

    fn has_content(&self) -> bool {
        self.capture.has_content()
    }

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        let suspended = self.freshness == Freshness::Suspended;
        let result = self.freshness.poll(
            || self.identity.probe(),
            qpc_time,
            |after| {
                if suspended {
                    self.capture.prepare_resume()?;
                }
                self.capture.next_frame_since(after)
            },
        );
        ensure!(
            !self.capture.closed() || matches!(result, Ok(CapturedFrame::SourceEnded)),
            "Original window capture item closed"
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::SourceKind;

    fn source() -> Source {
        Source {
            id: "10".into(),
            kind: SourceKind::Window,
            name: "fixture".into(),
            width: 100,
            height: 100,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn only_explicit_startup_wait_can_retry_a_minimized_source() {
        #[derive(Default)]
        struct Minimized(usize);
        impl PlatformCaptureSession for Minimized {
            fn next_frame(&mut self) -> Result<CapturedFrame> {
                self.0 += 1;
                Err(Paused("minimized").into())
            }
        }
        let mut session = Minimized::default();
        let mut target = RecordingTarget {
            source: source(),
            backend: "windows".into(),
            startup_gap: None,
            window_owner: None,
        };
        let strict = target.startup_frame(&mut session, None);
        assert_eq!(
            strict.err().unwrap().to_string(),
            "Capture window was minimized"
        );
        assert!(target.startup_gap.is_none());
        let wait = Some(Duration::from_secs(1));
        assert!(matches!(
            target.startup_frame(&mut session, wait),
            Ok(CapturedFrame::Pending)
        ));
        assert_eq!(target.startup_gap.unwrap().1, "minimized");
        target.startup_gap = Some((Instant::now() - Duration::from_secs(2), "minimized"));
        assert!(target.startup_frame(&mut session, wait).is_err());
        assert_eq!(session.0, 2, "do not read pixels after the deadline");
    }

    #[test]
    fn startup_waits_for_the_original_window_before_selecting_a_client() {
        let start = Instant::now();
        let now = Cell::new(start);
        let (selected, gap) = wait_for_source(
            Duration::from_millis(50),
            &OnceLock::new(),
            || {
                Ok(match now.get().duration_since(start).as_millis() {
                    0 => Visibility::Paused(Paused("hidden")),
                    12 => Visibility::Paused(Paused("minimized")),
                    _ => Visibility::Visible,
                })
            },
            || {
                assert_eq!(now.get() - start, Duration::from_millis(24));
                Some(source())
            },
            || now.get(),
            |d| now.set(now.get() + d),
        )
        .unwrap();
        assert_eq!(selected.id, "10");
        assert_eq!(gap, Some((start, "hidden")));
    }

    #[test]
    fn startup_never_follows_recycled_windows_or_renews_a_deadline() {
        let start = Instant::now();
        let now = Cell::new(start);
        let budget = Duration::from_millis(25);
        let result = wait_for_source(
            budget,
            &OnceLock::new(),
            || Ok(Visibility::Paused(Paused("minimized"))),
            || panic!("must not query hidden client"),
            || now.get(),
            |d| now.set(now.get() + d),
        );
        assert!(result.is_err());
        assert_eq!(now.get() - start, budget);
        let mut first = true;
        assert!(wait_for_source(
            budget,
            &OnceLock::new(),
            || if std::mem::take(&mut first) {
                Ok(Visibility::Visible)
            } else {
                bail!("identity changed")
            },
            || Some(source()),
            || now.get(),
            |_| panic!("identity loss ends the wait"),
        )
        .is_err());
        let interrupted = OnceLock::from(start);
        assert!(wait_for_source(
            budget,
            &interrupted,
            || panic!("interrupted"),
            || None,
            || start,
            |_| panic!(),
        )
        .is_err());
    }

    #[test]
    fn window_lifetime_rejects_same_thread_handle_reuse_and_ignores_child_events() {
        let event = |handle: usize, object, child| unsafe {
            lifecycle(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_DESTROY,
                HWND(handle as *mut _),
                object,
                child,
                22,
                0,
            );
        };
        WATCH.set(WindowEvents {
            handle: 10,
            ..Default::default()
        });
        event(11, 0, 0);
        event(10, 1, 0);
        event(10, 0, 1);
        assert!(!WATCH.get().replaced);
        event(10, 0, 0);
        event(11, 0, 0);
        assert!(WATCH.get().replaced);
        WATCH.set(WindowEvents::default());
    }

    #[test]
    fn a_show_between_probes_cannot_erase_a_brief_interruption() {
        use windows::Win32::UI::WindowsAndMessaging::EVENT_OBJECT_SHOW;
        for (events, cause) in [
            (&[EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW][..], "hidden"),
            (
                &[EVENT_SYSTEM_MINIMIZESTART, EVENT_OBJECT_SHOW][..],
                "minimized",
            ),
            (
                &[EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED][..],
                "cloaked",
            ),
        ] {
            WATCH.set(WindowEvents {
                handle: 10,
                ..Default::default()
            });
            for &kind in events {
                unsafe {
                    lifecycle(
                        HWINEVENTHOOK::default(),
                        kind,
                        HWND(10 as *mut _),
                        0,
                        0,
                        22,
                        0,
                    )
                };
            }
            assert_eq!(WATCH.get().interrupted, Some(Paused(cause)));
            assert!(!WATCH.get().replaced);
        }
        WATCH.set(WindowEvents::default());
    }

    #[test]
    fn a_hide_during_readback_discards_pixels_until_a_fresh_frame_arrives() {
        let mut gate = Freshness::Live;
        let mut before = true;
        let image = || Ok(CapturedFrame::Image(image::RgbaImage::new(8, 8)));
        let lost = gate.poll(
            || {
                Ok(if std::mem::take(&mut before) {
                    Visibility::Visible
                } else {
                    Visibility::Paused(Paused("hidden"))
                })
            },
            || panic!("live"),
            |_| image(),
        );
        assert!(lost.err().unwrap().is::<Paused>());
        assert!(gate
            .poll(
                || Ok(Visibility::Paused(Paused("minimized"))),
                || panic!("not visible"),
                |_| panic!("must not sample"),
            )
            .is_err());
        let visible = || Ok(Visibility::Visible);
        let pending = gate.poll(
            visible,
            || Ok(123),
            |after| {
                assert_eq!(after, Some(123));
                Ok(CapturedFrame::Pending)
            },
        );
        assert!(matches!(pending, Ok(CapturedFrame::Pending)));
        assert_eq!(gate, Freshness::WaitingAfter(123));
        let resumed = gate.poll(
            visible,
            || panic!("keep the same clock"),
            |after| {
                assert_eq!(after, Some(123));
                image()
            },
        );
        assert!(matches!(resumed, Ok(CapturedFrame::Image(_))));
        assert_eq!(gate, Freshness::Live);
    }

    #[test]
    fn destruction_and_uncertain_identity_never_resume_an_in_flight_frame() {
        let mut gate = Freshness::Suspended;
        let mut before = true;
        let changed = gate.poll(
            || {
                if std::mem::take(&mut before) {
                    Ok(Visibility::Visible)
                } else {
                    bail!("identity changed")
                }
            },
            || Ok(42),
            |_| Ok(CapturedFrame::Image(image::RgbaImage::new(8, 8))),
        );
        assert!(!changed.err().unwrap().is::<Paused>());
        assert!(matches!(
            gate.poll(
                || Ok(Visibility::Destroyed),
                || panic!(),
                |_| panic!("must not sample"),
            ),
            Ok(CapturedFrame::SourceEnded)
        ));
    }
}

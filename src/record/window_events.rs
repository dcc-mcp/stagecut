//! Observe clicks and a fixed set of editing accelerators during an opted-in
//! window recording. Install listeners only while that exact window is active.
use std::{
    cell::RefCell,
    sync::mpsc::{channel, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context, Result};
use windows::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64},
    UI::{
        HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::*,
    },
};

use super::Source;
use crate::screenplay::{Button, Event, Point};

const EDIT_KEYS: &[u8] = b"ACFNOPSVXYZ";

struct Track {
    target: HWND,
    process_id: u32,
    epoch: Instant,
    held: u32,
    events: Vec<Event>,
}

thread_local! {
    static TRACK: RefCell<Option<Track>> = const { RefCell::new(None) };
}

fn owner(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut id));
    }
    id
}

fn focused(track: &Track) -> bool {
    unsafe { GetForegroundWindow() == track.target && owner(track.target) == track.process_id }
}

// Windows supplies the tick of the input, even if the recorder thread ran late.
fn source_ms(elapsed_ms: u64, current_tick: u32, input_tick: u32) -> Option<i64> {
    elapsed_ms
        .checked_sub(u64::from(current_tick.wrapping_sub(input_tick)))
        .and_then(|ms| i64::try_from(ms).ok())
}

fn time_of(track: &Track, tick: u32) -> Option<i64> {
    source_ms(
        track.epoch.elapsed().as_millis() as u64,
        unsafe { GetTickCount64() } as u32,
        tick,
    )
}

fn position(target: HWND, mut point: POINT) -> Option<Point> {
    unsafe {
        if GetAncestor(WindowFromPoint(point), GA_ROOT) != target
            || !ScreenToClient(target, &mut point).as_bool()
        {
            return None;
        }
        let mut client = RECT::default();
        GetClientRect(target, &mut client).ok()?;
        (point.x >= 0
            && point.x < (client.right & !1)
            && point.y >= 0
            && point.y < (client.bottom & !1))
            .then_some(Point {
                x: point.x as f64,
                y: point.y as f64,
            })
    }
}

unsafe extern "system" fn mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let button = match msg.0 as u32 {
            WM_LBUTTONDOWN => Some(Button::Left),
            WM_RBUTTONDOWN => Some(Button::Right),
            WM_MBUTTONDOWN => Some(Button::Middle),
            _ => None,
        };
        if let Some(button) = button {
            TRACK.with_borrow_mut(|slot| {
                let track = slot.as_mut().filter(|t| focused(t))?;
                let input = &*(data.0 as *const MSLLHOOKSTRUCT);
                let source_ms = time_of(track, input.time)?;
                let position = position(track.target, input.pt)?;
                track.events.push(Event::Click {
                    source_ms,
                    position,
                    button,
                });
                Some(())
            });
        }
    }
    CallNextHookEx(None, code, msg, data)
}

fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

unsafe extern "system" fn accelerator(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        TRACK.with_borrow_mut(|slot| {
            let track = slot.as_mut().filter(|t| focused(t))?;
            let input = &*(data.0 as *const KBDLLHOOKSTRUCT);
            let key = u8::try_from(input.vkCode).ok()?;
            let bit = 1u32 << EDIT_KEYS.iter().position(|k| *k == key)?;
            match msg.0 as u32 {
                WM_KEYUP | WM_SYSKEYUP => track.held &= !bit,
                WM_KEYDOWN
                    if down(VK_CONTROL.0)
                        && !down(VK_MENU.0)
                        && !down(VK_LWIN.0)
                        && !down(VK_RWIN.0)
                        && track.held & bit == 0 =>
                {
                    let source_ms = time_of(track, input.time)?;
                    track.held |= bit;
                    let mut modifiers = vec![String::from("CTRL")];
                    if down(VK_SHIFT.0) {
                        modifiers.push(String::from("SHIFT"));
                    }
                    track.events.push(Event::Shortcut {
                        source_ms,
                        key: char::from(key).to_string(),
                        modifiers,
                    });
                }
                _ => {}
            }
            Some(())
        });
    }
    CallNextHookEx(None, code, msg, data)
}

struct Hook(HHOOK);
impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

fn listeners() -> Result<[Hook; 2]> {
    unsafe {
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let pointer = Hook(SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse),
            Some(module),
            0,
        )?);
        let keys = Hook(SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(accelerator),
            Some(module),
            0,
        )?);
        Ok([pointer, keys])
    }
}

fn observe(
    raw: usize,
    pid: u32,
    epoch: Instant,
    done: Receiver<()>,
    ready: Sender<()>,
) -> Result<Vec<Event>> {
    let hwnd = HWND(raw as *mut _);
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    TRACK.set(Some(Track {
        target: hwnd,
        process_id: pid,
        epoch,
        events: Vec::new(),
        held: 0,
    }));
    let mut hooks = None;
    let mut ready = Some(ready);
    while owner(hwnd) == pid {
        if unsafe { GetForegroundWindow() } == hwnd {
            if hooks.is_none() {
                hooks = Some(listeners().context("Start window interaction listeners")?);
            }
        } else if hooks.take().is_some() {
            TRACK.with_borrow_mut(|s| {
                if let Some(t) = s {
                    t.held = 0;
                }
            });
        }
        if let Some(tx) = ready.take() {
            let _ = tx.send(());
        }
        // Low-level callbacks are dispatched on the installing thread's message pump.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if done.recv_timeout(Duration::from_millis(3)).is_ok() {
            break;
        }
    }
    drop(hooks);
    let mut events = TRACK.take().expect("initialized event track").events;
    events.sort_by_key(Event::source_ms);
    Ok(events)
}

pub(super) struct WindowEvents {
    stop: Sender<()>,
    thread: Option<JoinHandle<Result<Vec<Event>>>>,
}

impl WindowEvents {
    pub fn start(source: &Source, epoch: Instant) -> Result<Self> {
        let raw: usize = source.id.parse()?;
        let pid = owner(HWND(raw as *mut _));
        anyhow::ensure!(pid != 0, "Window disappeared before input capture");
        let (stop, done) = channel();
        let (ready, started) = channel();
        let thread = thread::Builder::new()
            .name("stagecut-window-events".into())
            .spawn(move || observe(raw, pid, epoch, done, ready))?;
        let recorder = Self {
            stop,
            thread: Some(thread),
        };
        if started.recv().is_err() {
            recorder.finish()?;
            anyhow::bail!("Input capture window closed during startup");
        }
        Ok(recorder)
    }
    pub fn finish(mut self) -> Result<Vec<Event>> {
        let _ = self.stop.send(());
        self.thread
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow!("Window input capture thread failed"))?
    }
}
impl Drop for WindowEvents {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn message_timestamps_preserve_short_taps_and_tick_wrap() {
        assert_eq!(source_ms(20, 5, u32::MAX - 3), Some(11));
        assert_eq!(source_ms(1, 5, 2), None);
        assert_eq!(source_ms(150, 1000, 981), Some(131));
    }
}

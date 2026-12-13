//! Windows screen and window enumeration and capture backend.
//!
//! Uses DPI-aware Win32 enumeration (`EnumDisplayMonitors`, `EnumWindows`,
//! `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `GetClientRect`, `ClientToScreen`)
//! using canonical source IDs (`"0"`, `"1"`, ... for screens; decimal
//! `HWND` for windows) with Windows Graphics Capture for HWNDs and GDI for monitors.

mod window;

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{anyhow, bail, Result};
use image::RgbaImage;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HDC, HMONITOR, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, EnumWindows, GetClientRect, GetCursorInfo, GetForegroundWindow, GetIconInfo,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
};

use super::{CapturedFrame, CursorMode, Listing, PlatformCaptureSession, Source, SourceKind};

fn enable_dpi_awareness() {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn list_sources() -> Result<Listing> {
    enable_dpi_awareness();
    let mut sources: Vec<Source> = Vec::new();

    // 1. Enumerate physical monitors in desktop order.
    unsafe {
        let mut rects: Vec<RECT> = Vec::new();
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum_proc),
            LPARAM(&mut rects as *mut Vec<RECT> as isize),
        );

        for (idx, r) in rects.into_iter().enumerate() {
            let w = (r.right - r.left).max(0) as u32;
            let h = (r.bottom - r.top).max(0) as u32;
            if w > 0 && h > 0 {
                sources.push(Source {
                    id: idx.to_string(),
                    kind: SourceKind::Screen,
                    name: format!("Display {idx}"),
                    x: r.left,
                    y: r.top,
                    width: w,
                    height: h,
                });
            }
        }
    }

    // 2. Enumerate visible, non-minimized, non-cloaked top-level windows with titles.
    unsafe {
        let mut win_sources: Vec<Source> = Vec::new();
        let _ = EnumWindows(
            Some(window_enum_proc),
            LPARAM(&mut win_sources as *mut Vec<Source> as isize),
        );
        sources.extend(win_sources);
    }

    let status = if sources.is_empty() {
        "display_unavailable"
    } else {
        "available"
    };

    Ok(Listing {
        backend: "windows".to_string(),
        sources,
        status: status.to_string(),
    })
}

unsafe extern "system" fn monitor_enum_proc(
    _hmon: HMONITOR,
    _hdc: HDC,
    rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if !rect.is_null() {
        let list = &mut *(lparam.0 as *mut Vec<RECT>);
        list.push(*rect);
    }
    BOOL(1)
}

unsafe extern "system" fn window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        size_of::<u32>() as u32,
    );
    if hr.is_ok() && cloaked != 0 {
        return BOOL(1);
    }

    let title_len = GetWindowTextLengthW(hwnd);
    if title_len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; (title_len as usize) + 1];
    let got = GetWindowTextW(hwnd, &mut buf);
    if got <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..got as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return BOOL(1);
    }

    let mut client = RECT::default();
    if GetClientRect(hwnd, &mut client).is_err() {
        return BOOL(1);
    }
    let w = (client.right - client.left).max(0) as u32;
    let h = (client.bottom - client.top).max(0) as u32;
    if w == 0 || h == 0 {
        return BOOL(1);
    }

    let mut origin = POINT { x: 0, y: 0 };
    if !ClientToScreen(hwnd, &mut origin).as_bool() {
        return BOOL(1);
    }

    let list = &mut *(lparam.0 as *mut Vec<Source>);
    list.push(Source {
        id: (hwnd.0 as usize).to_string(),
        kind: SourceKind::Window,
        name: title,
        x: origin.x,
        y: origin.y,
        width: w,
        height: h,
    });
    BOOL(1)
}

fn current_source_rect(source: &Source) -> Result<Option<(i32, i32, u32, u32)>> {
    enable_dpi_awareness();
    match source.kind {
        SourceKind::Screen => Ok(Some((source.x, source.y, source.width, source.height))),
        SourceKind::Window => {
            let raw_id: usize = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid window id '{}'", source.id))?;
            let hwnd = HWND(raw_id as *mut c_void);
            unsafe {
                if !IsWindow(Some(hwnd)).as_bool()
                    || !IsWindowVisible(hwnd).as_bool()
                    || IsIconic(hwnd).as_bool()
                {
                    return Ok(None);
                }
                let mut client = RECT::default();
                if GetClientRect(hwnd, &mut client).is_err() {
                    return Ok(None);
                }
                let w = (client.right - client.left).max(0) as u32;
                let h = (client.bottom - client.top).max(0) as u32;
                if w == 0 || h == 0 {
                    return Ok(None);
                }
                let mut origin = POINT { x: 0, y: 0 };
                if !ClientToScreen(hwnd, &mut origin).as_bool() {
                    return Ok(None);
                }
                Ok(Some((origin.x, origin.y, w, h)))
            }
        }
    }
}

pub fn capture_frame(source: &Source, cursor: CursorMode) -> Result<RgbaImage> {
    let mut session = start_session(source.clone(), cursor)?;
    let started = std::time::Instant::now();
    let mut fallback: Option<(std::time::Instant, RgbaImage)> = None;
    let repaint_grace = std::time::Duration::from_millis(500);
    while started.elapsed() < super::FIRST_FRAME_TIMEOUT {
        match session.next_frame()? {
            CapturedFrame::Image(img) => {
                if source.kind != SourceKind::Window || !super::is_uniform_frame(&img) {
                    return Ok(img);
                }
                let seen_at = fallback
                    .as_ref()
                    .map(|(t, _)| *t)
                    .unwrap_or_else(std::time::Instant::now);
                fallback = Some((seen_at, img));
                if seen_at.elapsed() >= repaint_grace {
                    break;
                }
            }
            CapturedFrame::Pending => {
                if let Some((seen_at, _)) = &fallback {
                    if seen_at.elapsed() >= repaint_grace {
                        break;
                    }
                }
            }
            CapturedFrame::SourceEnded => break,
        }
    }
    if let Some((_, img)) = fallback {
        return Ok(img);
    }
    bail!("No frame from the selected capture target")
}

/// WGC binds the window once. Reject a recycled HWND without requiring the
/// target to own keyboard focus or changing desktop z-order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowOwner {
    handle: usize,
    pid: u32,
    thread: u32,
}

impl WindowOwner {
    pub(super) fn bind(source: &Source) -> Result<Self> {
        let handle = source.id.parse::<usize>()?;
        Self::lookup(handle).ok_or_else(|| anyhow!("Window is no longer available"))
    }

    fn lookup(handle: usize) -> Option<Self> {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(HWND(handle as *mut _), Some(&mut pid)) };
        (pid != 0 && thread != 0).then_some(Self {
            handle,
            pid,
            thread,
        })
    }

    fn current(self) -> bool {
        Self::lookup(self.handle) == Some(self)
    }

    fn focused(self) -> bool {
        unsafe { GetForegroundWindow() }.0 as usize == self.handle && self.current()
    }
}

fn capture_desktop_region(x: i32, y: i32, w: u32, h: u32, cursor: CursorMode) -> Result<RgbaImage> {
    enable_dpi_awareness();
    if w == 0 || h == 0 {
        bail!("Invalid capture region dimensions");
    }

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            bail!("Failed to acquire desktop device context");
        }

        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            bail!("Failed to create compatible device context");
        }

        let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        if bitmap.is_invalid() {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
            bail!("Failed to create capture bitmap");
        }

        let prev_obj = SelectObject(mem_dc, bitmap.into());
        let blt_res = BitBlt(
            mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            Some(screen_dc),
            x,
            y,
            SRCCOPY,
        );

        if blt_res.is_ok() && cursor == CursorMode::Visible {
            draw_host_cursor(mem_dc, x, y);
        }

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        // Negative height requests a top-down DIB.
        bmi.bmiHeader.biHeight = -(h as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        SelectObject(mem_dc, prev_obj);
        let lines = if blt_res.is_ok() {
            GetDIBits(
                mem_dc,
                bitmap,
                0,
                h,
                Some(bgra.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if blt_res.is_err() || lines != h as i32 {
            bail!("Failed to capture desktop region pixels");
        }

        // Convert BGRA (opaque desktop pixels) -> RGBA.
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        RgbaImage::from_raw(w, h, bgra).ok_or_else(|| anyhow!("Construct captured RGBA image"))
    }
}

unsafe fn draw_host_cursor(mem_dc: HDC, region_x: i32, region_y: i32) {
    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    if GetCursorInfo(&mut ci).is_err() || (ci.flags.0 & CURSOR_SHOWING.0) == 0 {
        return;
    }
    let mut ii = ICONINFO::default();
    let (hx, hy) = if GetIconInfo(ci.hCursor.into(), &mut ii).is_ok() {
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask.into());
        }
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor.into());
        }
        (ii.xHotspot as i32, ii.yHotspot as i32)
    } else {
        (0, 0)
    };
    let draw_x = ci.ptScreenPos.x - region_x - hx;
    let draw_y = ci.ptScreenPos.y - region_y - hy;
    let _ = DrawIconEx(
        mem_dc,
        draw_x,
        draw_y,
        ci.hCursor.into(),
        0,
        0,
        0,
        None,
        DI_NORMAL,
    );
}

struct MonitorCapture {
    source: Source,
    cursor: CursorMode,
}

impl PlatformCaptureSession for MonitorCapture {
    fn next_frame(&mut self) -> Result<CapturedFrame> {
        let Some((x, y, w, h)) = current_source_rect(&self.source)? else {
            return Ok(CapturedFrame::SourceEnded);
        };
        let img = capture_desktop_region(x, y, w, h, self.cursor)?;
        Ok(CapturedFrame::Image(img))
    }
}

pub fn start_session(
    source: Source,
    cursor: CursorMode,
) -> Result<Box<dyn PlatformCaptureSession>> {
    match source.kind {
        SourceKind::Screen => Ok(Box::new(MonitorCapture { source, cursor })),
        SourceKind::Window => Ok(Box::new(window::WindowCapture::open(source, cursor)?)),
    }
}

// Deliberately fixed set of presentation controls. No text conversion, hooks,
// clipboard access or polling outside an explicitly selected foreground window.
const TUTORIAL_KEYS: [(i32, &str); 10] = [
    (0x57, "W"),
    (0x41, "A"),
    (0x53, "S"),
    (0x44, "D"),
    (0x20, "Space"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x46, "F"),
];

/// Poll the allowlist independently from the capture and encoder cadence.
/// Dropping the sender also stops sampling on an early capture error.
pub(super) struct KeySampler {
    stop: std::sync::mpsc::Sender<()>,
    worker: std::thread::JoinHandle<Result<TutorialKeys>>,
}

impl KeySampler {
    pub fn start(owner: WindowOwner, start: std::time::Instant) -> Self {
        let (stop, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut keys = TutorialKeys::default();
            loop {
                keys.sample(owner, start.elapsed().as_millis() as u64);
                match rx.recv_timeout(std::time::Duration::from_millis(8)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    _ => return Ok(keys),
                }
            }
        });
        Self { stop, worker }
    }

    pub fn finish(self, elapsed: std::time::Duration) -> Result<Vec<serde_json::Value>> {
        drop(self.stop);
        let keys = self
            .worker
            .join()
            .map_err(|_| anyhow!("Key sampler stopped unexpectedly"))??;
        Ok(keys.finish(elapsed.as_millis() as u64))
    }
}

#[derive(Default)]
struct TutorialKeys {
    held: [Option<u64>; TUTORIAL_KEYS.len()],
    suspended: bool,
    ignore_until_up: [bool; TUTORIAL_KEYS.len()],
    events: Vec<serde_json::Value>,
}

impl TutorialKeys {
    fn sample(&mut self, owner: WindowOwner, at: u64) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let sample = if owner.focused() {
            let down = |code| unsafe { GetAsyncKeyState(code) < 0 };
            let ctrl = down(0x11);
            let state = TUTORIAL_KEYS.map(|(code, _)| (code != 0x46 || ctrl) && down(code));
            owner.focused().then_some(state)
        } else {
            None
        };
        self.observe(sample, at);
    }

    fn observe(&mut self, sample: Option<[bool; TUTORIAL_KEYS.len()]>, at: u64) {
        let Some(mut state) = sample else {
            if !self.suspended {
                self.update([false; TUTORIAL_KEYS.len()], at);
                self.suspended = true;
            }
            return;
        };
        // A key held when focus returns may have been pressed in another app.
        if self.suspended {
            self.ignore_until_up = state;
            self.suspended = false;
        }
        for (skip, pressed) in self.ignore_until_up.iter_mut().zip(&mut state) {
            *skip &= *pressed;
            *pressed &= !*skip;
        }
        self.update(state, at);
    }

    fn update(&mut self, state: [bool; TUTORIAL_KEYS.len()], at: u64) {
        for (i, pressed) in state.into_iter().enumerate() {
            if pressed {
                self.held[i].get_or_insert(at);
            } else if let Some(start) = self.held[i].take() {
                if start >= at {
                    continue;
                }
                let key = TUTORIAL_KEYS[i].1;
                let modifiers = if key == "F" { vec!["CTRL"] } else { vec![] };
                self.events.push(serde_json::json!({
                    "type":"shortcut","source_ms":start,"duration_ms":(at-start).max(1),
                    "key":key,"modifiers":modifiers
                }));
            }
        }
    }

    pub(super) fn finish(mut self, end: u64) -> Vec<serde_json::Value> {
        self.update([false; TUTORIAL_KEYS.len()], end);
        self.events.retain_mut(|event| {
            let start = event["source_ms"].as_u64().unwrap();
            if start >= end {
                return false;
            }
            let duration = event["duration_ms"].as_u64().unwrap().min(end - start);
            event["duration_ms"] = duration.into();
            true
        });
        self.events.sort_by_key(|e| e["source_ms"].as_u64());
        self.events
    }
}

#[test]
fn simultaneous_presentation_keys_keep_press_order_and_end_at_stop() {
    let mut keys = TutorialKeys::default();
    let mut state = [false; TUTORIAL_KEYS.len()];
    state[0] = true;
    keys.update(state, 0);
    state[3] = true;
    keys.update(state, 200);
    state[3] = false;
    keys.update(state, 350);
    let events = keys.finish(400);
    assert_eq!(events[0]["key"], "W");
    assert_eq!(events[0]["duration_ms"], 400);
    assert_eq!(events[1]["duration_ms"], 150);
}

#[test]
fn background_intervals_do_not_import_other_windows_keys() {
    let mut keys = TutorialKeys::default();
    let mut down = [false; TUTORIAL_KEYS.len()];
    down[0] = true;
    keys.observe(Some(down), 10);
    keys.observe(None, 50);
    keys.observe(Some(down), 100);
    keys.observe(Some(down), 120);
    keys.observe(Some([false; TUTORIAL_KEYS.len()]), 135);
    keys.observe(Some(down), 150);
    let events = keys.finish(200);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["duration_ms"], 40);
    assert_eq!(events[1]["source_ms"], 150);
}

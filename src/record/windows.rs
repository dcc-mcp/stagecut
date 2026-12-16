//! Windows screen and window enumeration and capture backend.
//!
//! Uses DPI-aware Win32 enumeration (`EnumDisplayMonitors`, `EnumWindows`,
//! `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `GetClientRect`, `ClientToScreen`)
//! using canonical source IDs (`"0"`, `"1"`, ... for screens; decimal
//! `HWND` for windows) with Windows Graphics Capture for both HWNDs and
//! per-monitor displays, falling back to cached GDI when WGC is unavailable.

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
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR, SRCCOPY,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, EnumWindows, GetClientRect, GetCursorInfo, GetCursorPos, GetForegroundWindow,
    GetIconInfo, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
};

use super::{CapturedFrame, CursorMode, Listing, PlatformCaptureSession, Source, SourceKind};

fn enable_dpi_awareness() {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// RAII guard enabling 1 ms Windows timer resolution during live capture so
/// `thread::sleep` / `recv_timeout` do not overshoot by the default 15.6 ms
/// timer quantum at 30–60 fps.
pub(super) struct HighResTimerGuard {
    active: bool,
}

impl HighResTimerGuard {
    pub fn acquire() -> Self {
        let active = unsafe { timeBeginPeriod(1) == 0 };
        Self { active }
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

fn enumerate_monitors() -> Vec<(HMONITOR, RECT)> {
    enable_dpi_awareness();
    let mut monitors: Vec<(HMONITOR, RECT)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum_proc),
            LPARAM(&mut monitors as *mut Vec<(HMONITOR, RECT)> as isize),
        );
    }
    monitors
}

fn find_monitor_handle(source: &Source) -> Option<HMONITOR> {
    let idx: usize = source.id.parse().ok()?;
    let monitors = enumerate_monitors();
    monitors
        .into_iter()
        .filter(|(_, r)| (r.right - r.left) > 0 && (r.bottom - r.top) > 0)
        .nth(idx)
        .map(|(hmon, _)| hmon)
}

pub fn list_sources() -> Result<Listing> {
    enable_dpi_awareness();
    let mut sources: Vec<Source> = Vec::new();

    // 1. Enumerate physical monitors in desktop order.
    for (idx, (_, r)) in enumerate_monitors().into_iter().enumerate() {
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
        environment: Some(super::environment::detect_capture_environment()),
    })
}

unsafe extern "system" fn monitor_enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if !rect.is_null() {
        let list = &mut *(lparam.0 as *mut Vec<(HMONITOR, RECT)>);
        list.push((hmon, *rect));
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

    fn client_bounds(self) -> Option<(i32, i32, u32, u32)> {
        let hwnd = HWND(self.handle as *mut _);
        let mut rect = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            if GetClientRect(hwnd, &mut rect).is_err() {
                return None;
            }
            if !ClientToScreen(hwnd, &mut origin).as_bool() {
                return None;
            }
        }
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        (w > 0 && h > 0).then_some((origin.x, origin.y, w, h))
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

struct CachedGdiResources {
    screen_dc: HDC,
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev_obj: HGDIOBJ,
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

impl CachedGdiResources {
    fn create(w: u32, h: u32) -> Result<Self> {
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
            Ok(Self {
                screen_dc,
                mem_dc,
                bitmap,
                prev_obj,
                width: w,
                height: h,
                bgra: vec![0u8; (w as usize) * (h as usize) * 4],
            })
        }
    }

    fn capture(&mut self, x: i32, y: i32, cursor: CursorMode) -> Result<RgbaImage> {
        enable_dpi_awareness();
        unsafe {
            let blt_res = BitBlt(
                self.mem_dc,
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(self.screen_dc),
                x,
                y,
                SRCCOPY,
            );
            if blt_res.is_ok() && cursor == CursorMode::Visible {
                draw_host_cursor(self.mem_dc, x, y);
            }

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = self.width as i32;
            bmi.bmiHeader.biHeight = -(self.height as i32);
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;

            // Deselect bitmap temporarily as required by GetDIBits documentation.
            SelectObject(self.mem_dc, self.prev_obj);
            let lines = if blt_res.is_ok() {
                GetDIBits(
                    self.mem_dc,
                    self.bitmap,
                    0,
                    self.height,
                    Some(self.bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };
            self.prev_obj = SelectObject(self.mem_dc, self.bitmap.into());

            if blt_res.is_err() || lines != self.height as i32 {
                bail!("Failed to capture desktop region pixels");
            }

            let mut rgba = vec![0u8; self.bgra.len()];
            for (s, d) in self
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0)
            {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
            RgbaImage::from_raw(self.width, self.height, rgba)
                .ok_or_else(|| anyhow!("Construct captured RGBA image"))
        }
    }
}

impl Drop for CachedGdiResources {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.prev_obj);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem_dc);
            ReleaseDC(None, self.screen_dc);
        }
    }
}

struct MonitorCapture {
    source: Source,
    cursor: CursorMode,
    gdi: Option<CachedGdiResources>,
}

impl PlatformCaptureSession for MonitorCapture {
    fn capture_mode(&self) -> &'static str {
        "gdi-cached"
    }

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        let Some((x, y, w, h)) = current_source_rect(&self.source)? else {
            return Ok(CapturedFrame::SourceEnded);
        };
        let needs_alloc = self
            .gdi
            .as_ref()
            .is_none_or(|g| g.width != w || g.height != h);
        if needs_alloc {
            self.gdi = Some(CachedGdiResources::create(w, h)?);
        }
        let img = self
            .gdi
            .as_mut()
            .expect("GDI cache initialized")
            .capture(x, y, self.cursor)?;
        Ok(CapturedFrame::Image(img))
    }
}

pub fn start_session(
    source: Source,
    cursor: CursorMode,
) -> Result<Box<dyn PlatformCaptureSession>> {
    match source.kind {
        SourceKind::Screen => {
            // Prefer per-monitor WGC (`CreateForMonitor`) to isolate multi-screen
            // refresh rates and DPI scaling; gracefully fall back to cached GDI.
            if let Some(hmon) = find_monitor_handle(&source) {
                if let Ok(wgc) = window::WgcCapture::open_monitor(source.clone(), hmon, cursor) {
                    return Ok(Box::new(wgc));
                }
            }
            Ok(Box::new(MonitorCapture {
                source,
                cursor,
                gdi: None,
            }))
        }
        SourceKind::Window => Ok(Box::new(window::WgcCapture::open_window(source, cursor)?)),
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
            let mut keys = TutorialKeys {
                suspended: true,
                ..TutorialKeys::default()
            };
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

/// Poll pointer position and primary/secondary mouse buttons independently from
/// the capture and encoder cadence, emitting StageCut `move`, `click`,
/// `double_click`, and `drag` events in encoded window pixels.
pub(super) struct PointerSampler {
    stop: std::sync::mpsc::Sender<()>,
    worker: std::thread::JoinHandle<Result<PointerTracker>>,
}

impl PointerSampler {
    pub fn start(
        owner: WindowOwner,
        start: std::time::Instant,
        enc_w: u32,
        enc_h: u32,
    ) -> Self {
        let (stop, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            enable_dpi_awareness();
            // The first sample may already have a button held from before capture.
            let mut tracker = PointerTracker {
                suspended: true,
                ..PointerTracker::default()
            };
            loop {
                tracker.sample(owner, enc_w, enc_h, start.elapsed().as_millis() as u64);
                match rx.recv_timeout(std::time::Duration::from_millis(12)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    _ => return Ok(tracker),
                }
            }
        });
        Self { stop, worker }
    }

    pub fn finish(self, elapsed: std::time::Duration) -> Result<Vec<serde_json::Value>> {
        drop(self.stop);
        let tracker = self
            .worker
            .join()
            .map_err(|_| anyhow!("Pointer sampler stopped unexpectedly"))??;
        Ok(tracker.finish(elapsed.as_millis() as u64))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PointerSample {
    x: f64,
    y: f64,
    left: bool,
    right: bool,
    inside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActivePress {
    button: &'static str,
    start_ms: u64,
    start_x: f64,
    start_y: f64,
    crossed_drag_threshold: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LastClick {
    event_idx: usize,
    button: &'static str,
    at_ms: u64,
    x: f64,
    y: f64,
}

#[derive(Default)]
struct PointerTracker {
    suspended: bool,
    ignore_left_until_up: bool,
    ignore_right_until_up: bool,
    active_press: Option<ActivePress>,
    last_move: Option<(u64, f64, f64)>,
    last_click: Option<LastClick>,
    events: Vec<serde_json::Value>,
}

impl PointerTracker {
    const MOVE_MIN_DIST_PX: f64 = 6.0;
    const MOVE_MIN_INTERVAL_MS: u64 = 28;
    const DRAG_THRESHOLD_PX: f64 = 12.0;
    const DOUBLE_CLICK_MAX_MS: u64 = 350;
    const DOUBLE_CLICK_MAX_DIST_PX: f64 = 12.0;

    fn sample(&mut self, owner: WindowOwner, enc_w: u32, enc_h: u32, at: u64) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        if !owner.focused() {
            self.observe(None, at);
            return;
        }
        let Some((origin_x, origin_y, client_w, client_h)) = owner.client_bounds() else {
            self.observe(None, at);
            return;
        };
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            self.observe(None, at);
            return;
        }
        let left = unsafe { GetAsyncKeyState(0x01) < 0 };
        let right = unsafe { GetAsyncKeyState(0x02) < 0 };
        if !owner.focused() {
            self.observe(None, at);
            return;
        }
        let raw_x = (pt.x - origin_x) as f64;
        let raw_y = (pt.y - origin_y) as f64;
        let inside =
            raw_x >= 0.0 && raw_y >= 0.0 && raw_x < client_w as f64 && raw_y < client_h as f64;
        let scale_x = enc_w as f64 / client_w as f64;
        let scale_y = enc_h as f64 / client_h as f64;
        let x = (raw_x * scale_x).clamp(0.0, enc_w.saturating_sub(1) as f64).round();
        let y = (raw_y * scale_y).clamp(0.0, enc_h.saturating_sub(1) as f64).round();
        self.observe(Some(PointerSample { x, y, left, right, inside }), at);
    }

    fn emit_move(&mut self, at: u64, x: f64, y: f64) {
        self.events.push(serde_json::json!({
            "type": "move",
            "source_ms": at,
            "position": { "x": x, "y": y }
        }));
        self.last_move = Some((at, x, y));
    }

    fn observe(&mut self, sample: Option<PointerSample>, at: u64) {
        let Some(mut s) = sample else {
            if !self.suspended {
                self.active_press = None;
                self.last_click = None;
                self.last_move = None;
                self.suspended = true;
            }
            return;
        };
        // A button already held when focus returns may have originated in another window.
        if self.suspended {
            self.ignore_left_until_up = s.left;
            self.ignore_right_until_up = s.right;
            self.suspended = false;
        }
        // Keep tracking a drag that started inside, but never synthesize a
        // press when an external drag enters the client.
        if !s.inside {
            let active = self.active_press.map(|p| p.button);
            self.ignore_left_until_up |= s.left && active != Some("left");
            self.ignore_right_until_up |= s.right && active != Some("right");
            if s.left || s.right {
                self.last_click = None;
            }
        }
        self.ignore_left_until_up &= s.left;
        self.ignore_right_until_up &= s.right;
        s.left &= !self.ignore_left_until_up;
        s.right &= !self.ignore_right_until_up;

        // Emit move waypoints when inside the client area and not mid-press
        // (held-drag trajectories are represented cleanly by the press-origin move
        // paired with the release-time `drag` event for `CursorTrack::build`).
        if s.inside && self.active_press.is_none() && !s.left && !s.right {
            let should_emit_move = match self.last_move {
                None => true,
                Some((prev_ms, prev_x, prev_y)) => {
                    let dist = (s.x - prev_x).hypot(s.y - prev_y);
                    dist >= Self::MOVE_MIN_DIST_PX
                        && at.saturating_sub(prev_ms) >= Self::MOVE_MIN_INTERVAL_MS
                }
            };
            if should_emit_move {
                self.emit_move(at, s.x, s.y);
            }
        }

        // Update active press threshold state and handle release.
        if let Some(mut press) = self.active_press {
            let dist = (s.x - press.start_x).hypot(s.y - press.start_y);
            if dist >= Self::DRAG_THRESHOLD_PX {
                press.crossed_drag_threshold = true;
            }
            let still_down = match press.button {
                "left" => s.left,
                "right" => s.right,
                _ => false,
            };
            if still_down {
                self.active_press = Some(press);
            } else {
                self.active_press = None;
                if press.crossed_drag_threshold {
                    // Emit `drag` at release time `at` so `CursorTrack::build` marks
                    // the preceding press-origin `move` at `press.start_ms` as the drag
                    // start and places `to` at `at`, preserving the full held-drag trail.
                    self.events.push(serde_json::json!({
                        "type": "drag",
                        "source_ms": at,
                        "from": { "x": press.start_x, "y": press.start_y },
                        "to": { "x": s.x, "y": s.y },
                        "button": press.button
                    }));
                    self.last_move = Some((at, s.x, s.y));
                    self.last_click = None;
                } else if !s.inside {
                    self.last_click = None;
                } else if let Some(prev) = self.last_click {
                    let close_in_time =
                        press.start_ms.saturating_sub(prev.at_ms) <= Self::DOUBLE_CLICK_MAX_MS;
                    let close_in_space = (press.start_x - prev.x).hypot(press.start_y - prev.y)
                        <= Self::DOUBLE_CLICK_MAX_DIST_PX;
                    if prev.button == press.button && close_in_time && close_in_space {
                        if let Some(ev) = self.events.get_mut(prev.event_idx) {
                            ev["type"] = serde_json::json!("double_click");
                        }
                        self.last_click = None;
                    } else {
                        self.push_click(press);
                    }
                } else {
                    self.push_click(press);
                }
            }
        }

        // Start a new press only when inside the client area.
        if s.inside && self.active_press.is_none() {
            let pressed_button = if s.left {
                Some("left")
            } else if s.right {
                Some("right")
            } else {
                None
            };
            if let Some(button) = pressed_button {
                self.emit_move(at, s.x, s.y);
                self.active_press = Some(ActivePress {
                    button,
                    start_ms: at,
                    start_x: s.x,
                    start_y: s.y,
                    crossed_drag_threshold: false,
                });
            }
        }
    }

    fn push_click(&mut self, press: ActivePress) {
        let idx = self.events.len();
        self.events.push(serde_json::json!({
            "type": "click",
            "source_ms": press.start_ms,
            "position": { "x": press.start_x, "y": press.start_y },
            "button": press.button
        }));
        self.last_click = Some(LastClick {
            event_idx: idx,
            button: press.button,
            at_ms: press.start_ms,
            x: press.start_x,
            y: press.start_y,
        });
    }

    pub(super) fn finish(mut self, end: u64) -> Vec<serde_json::Value> {
        self.events
            .retain(|e| e["source_ms"].as_u64().map(|t| t < end).unwrap_or(false));
        self.events.sort_by_key(|e| e["source_ms"].as_u64());
        self.events
    }
}

#[test]
fn preheld_keys_are_ignored_until_released() {
    let mut keys = TutorialKeys { suspended: true, ..TutorialKeys::default() };
    let mut down = [false; TUTORIAL_KEYS.len()];
    down[0] = true;
    keys.observe(Some(down), 0);
    keys.observe(Some([false; TUTORIAL_KEYS.len()]), 100);
    keys.observe(Some(down), 150);
    let events = keys.finish(240);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["source_ms"], 150);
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

#[test]
fn preheld_buttons_and_outside_releases_do_not_generate_clicks() {
    let mut tracker = PointerTracker { suspended: true, ..PointerTracker::default() };
    let sample = |right, inside| Some(PointerSample { x: 0., y: 20., left: false, right, inside });
    tracker.observe(sample(true, true), 0);
    tracker.observe(sample(false, true), 40);
    tracker.observe(sample(true, true), 100);
    tracker.observe(sample(false, false), 130);
    tracker.observe(sample(true, true), 170);
    tracker.observe(sample(false, true), 200);
    let events = tracker.finish(250);
    let actions: Vec<_> = events.iter().filter(|e| e["type"] != "move").collect();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["type"], "click");
    assert_eq!(actions[0]["source_ms"], 170);
}

#[test]
fn focus_and_external_presses_break_click_sequences() {
    let mut tracker = PointerTracker::default();
    let sample = |left, inside| Some(PointerSample { x: 10., y: 20., left, right: false, inside });
    tracker.observe(sample(true, true), 10);
    tracker.observe(sample(false, true), 20);
    tracker.observe(None, 30);
    tracker.observe(sample(false, true), 40);
    tracker.observe(sample(true, true), 50);
    tracker.observe(sample(false, true), 60);
    tracker.observe(sample(true, false), 80);
    tracker.observe(sample(true, true), 90);
    tracker.observe(sample(false, true), 100);
    let events = tracker.finish(200);
    let clicks: Vec<_> = events.iter().filter(|e| e["type"] == "click").collect();
    assert_eq!(clicks.len(), 2);
    assert_eq!(clicks[1]["source_ms"], 50);
    assert!(!events.iter().any(|e| e["type"] == "double_click" || e["type"] == "drag"));
}

#[test]
fn pointer_tracker_emits_moves_and_left_click() {
    let mut tracker = PointerTracker::default();
    tracker.observe(Some(PointerSample { x: 100.0, y: 120.0, left: false, right: false, inside: true }), 10);
    tracker.observe(Some(PointerSample { x: 180.0, y: 200.0, left: false, right: false, inside: true }), 60);
    tracker.observe(Some(PointerSample { x: 180.0, y: 200.0, left: true, right: false, inside: true }), 100);
    tracker.observe(Some(PointerSample { x: 182.0, y: 201.0, left: false, right: false, inside: true }), 140);
    let events = tracker.finish(500);
    let clicks: Vec<_> = events.iter().filter(|e| e["type"] == "click").collect();
    assert_eq!(clicks.len(), 1);
    assert_eq!(clicks[0]["source_ms"], 100);
    assert_eq!(clicks[0]["button"], "left");
    assert_eq!(clicks[0]["position"]["x"], 180.0);
    assert_eq!(clicks[0]["position"]["y"], 200.0);
    assert!(events.iter().any(|e| e["type"] == "move"));
}

#[test]
fn pointer_tracker_upgrades_rapid_nearby_clicks_to_double_click() {
    let mut tracker = PointerTracker::default();
    tracker.observe(Some(PointerSample { x: 300.0, y: 240.0, left: true, right: false, inside: true }), 100);
    tracker.observe(Some(PointerSample { x: 300.0, y: 240.0, left: false, right: false, inside: true }), 140);
    tracker.observe(Some(PointerSample { x: 302.0, y: 241.0, left: true, right: false, inside: true }), 250);
    tracker.observe(Some(PointerSample { x: 302.0, y: 241.0, left: false, right: false, inside: true }), 290);
    let events = tracker.finish(500);
    let dclicks: Vec<_> = events.iter().filter(|e| e["type"] == "double_click").collect();
    let clicks: Vec<_> = events.iter().filter(|e| e["type"] == "click").collect();
    assert_eq!(dclicks.len(), 1);
    assert_eq!(clicks.len(), 0);
    assert_eq!(dclicks[0]["source_ms"], 100);
}

#[test]
fn pointer_tracker_emits_drag_at_release_time_and_keeps_return_to_origin_as_drag() {
    let mut tracker = PointerTracker::default();
    tracker.observe(Some(PointerSample { x: 50.0, y: 60.0, left: true, right: false, inside: true }), 100);
    tracker.observe(Some(PointerSample { x: 150.0, y: 60.0, left: true, right: false, inside: true }), 150);
    // Returning to start position before releasing still counts as a drag, not a click.
    tracker.observe(Some(PointerSample { x: 50.0, y: 60.0, left: false, right: false, inside: true }), 200);
    let events = tracker.finish(500);
    let drags: Vec<_> = events.iter().filter(|e| e["type"] == "drag").collect();
    let clicks: Vec<_> = events.iter().filter(|e| e["type"] == "click").collect();
    assert_eq!(drags.len(), 1);
    assert_eq!(clicks.len(), 0);
    assert_eq!(drags[0]["source_ms"], 200);
    assert_eq!(drags[0]["from"]["x"], 50.0);
    assert_eq!(drags[0]["to"]["x"], 50.0);
    assert_eq!(drags[0]["button"], "left");
    // Preceding press-origin move stays at 100 ms so CursorTrack preserves [100..200] drag trail.
    assert_eq!(events[0]["type"], "move");
    assert_eq!(events[0]["source_ms"], 100);
}

#[test]
fn pointer_tracker_ignores_foreign_focus_and_clears_preheld_buttons_outside_client() {
    let mut tracker = PointerTracker::default();
    tracker.observe(Some(PointerSample { x: 40.0, y: 40.0, left: true, right: false, inside: true }), 10);
    tracker.observe(None, 50);
    // Focus returns while button is still held outside client area, then released outside.
    tracker.observe(Some(PointerSample { x: 0.0, y: 0.0, left: true, right: false, inside: false }), 100);
    tracker.observe(Some(PointerSample { x: 0.0, y: 0.0, left: false, right: false, inside: false }), 130);
    // First fresh click inside client area must be recorded immediately.
    tracker.observe(Some(PointerSample { x: 80.0, y: 90.0, left: true, right: false, inside: true }), 180);
    tracker.observe(Some(PointerSample { x: 80.0, y: 90.0, left: false, right: false, inside: true }), 210);
    let events = tracker.finish(300);
    let clicks: Vec<_> = events.iter().filter(|e| e["type"] == "click").collect();
    assert_eq!(clicks.len(), 1);
    assert_eq!(clicks[0]["source_ms"], 180);
}

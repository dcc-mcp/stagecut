//! Windows screen and window enumeration and capture backend.
//!
//! Uses DPI-aware Win32 enumeration (`EnumDisplayMonitors`, `EnumWindows`,
//! `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `GetClientRect`, `ClientToScreen`)
//! using canonical source IDs (`"0"`, `"1"`, ... for screens; decimal
//! `HWND` for windows) and GDI `BitBlt`/`GetDIBits` frame capture.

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
    DrawIconEx, EnumWindows, GetClientRect, GetCursorInfo, GetIconInfo, GetWindowTextLengthW,
    GetWindowTextW, IsIconic, IsWindow, IsWindowVisible, CURSORINFO, CURSOR_SHOWING, DI_NORMAL,
    ICONINFO,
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
    let title = String::from_utf16_lossy(&buf[..got as usize]).trim().to_string();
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
    let (x, y, w, h) = current_source_rect(source)?
        .ok_or_else(|| anyhow!("Capture target '{}' is no longer available", source.id))?;
    capture_desktop_region(x, y, w, h, cursor)
}

fn capture_desktop_region(
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    cursor: CursorMode,
) -> Result<RgbaImage> {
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

        SelectObject(mem_dc, prev_obj);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if blt_res.is_err() || lines == 0 {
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

struct WindowsCaptureSession {
    source: Source,
    cursor: CursorMode,
}

impl PlatformCaptureSession for WindowsCaptureSession {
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
    Ok(Box::new(WindowsCaptureSession { source, cursor }))
}

//! macOS CoreGraphics / Screen Recording backend.
//!
//! Enumerates active displays (`CGGetActiveDisplayList` + `CGDisplayBounds`)
//! and visible windows (`CGWindowListCopyWindowInfo`), and captures individual
//! displays (`CGDisplayCreateImage`) or windows (`CGWindowListCreateImage`)
//! with per-display isolation for multi-monitor & Retina setups.

use std::ffi::{c_char, c_void, CStr};
use std::ptr;

use anyhow::{anyhow, bail, Result};
use image::RgbaImage;

use super::{CapturedFrame, CursorMode, Listing, PlatformCaptureSession, Source, SourceKind};

type CGDirectDisplayID = u32;
type CGWindowID = u32;
type CGError = i32;
type CGImageRef = *mut c_void;
type CGDataProviderRef = *mut c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFDataRef = *const c_void;
type CFStringRef = *const c_void;
type CFNumberRef = *const c_void;
type CFTypeRef = *const c_void;
type CFIndex = isize;

const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
const K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW: u32 = 1 << 3;
const K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING: u32 = 1 << 0;
const K_CG_WINDOW_IMAGE_NOMINAL_RESOLUTION: u32 = 1 << 4;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: i32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

const CG_RECT_NULL: CGRect = CGRect {
    origin: CGPoint {
        x: f64::INFINITY,
        y: f64::INFINITY,
    },
    size: CGSize {
        width: 0.0,
        height: 0.0,
    },
};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    fn CGDisplayIsOnline(display: CGDirectDisplayID) -> u32;
    fn CGDisplayCreateImage(display: CGDirectDisplayID) -> CGImageRef;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: CGWindowID) -> CFArrayRef;
    fn CGWindowListCreateImage(
        screen_bounds: CGRect,
        list_option: u32,
        window_id: CGWindowID,
        image_option: u32,
    ) -> CGImageRef;
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageGetBytesPerRow(image: CGImageRef) -> usize;
    fn CGImageGetBitsPerPixel(image: CGImageRef) -> usize;
    fn CGImageGetDataProvider(image: CGImageRef) -> CGDataProviderRef;
    fn CGDataProviderCopyData(provider: CGDataProviderRef) -> CFDataRef;
    fn CGImageRelease(image: CGImageRef);
    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: bool,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> bool;
    fn CFNumberGetValue(number: CFNumberRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn CFDataGetLength(the_data: CFDataRef) -> CFIndex;
    fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
}

struct CfGuard(CFTypeRef);
impl Drop for CfGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

pub(super) fn has_screen_recording_permission() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

unsafe fn cf_string(s: &str) -> CfGuard {
    let ptr = CFStringCreateWithBytes(
        ptr::null(),
        s.as_ptr(),
        s.len() as CFIndex,
        K_CF_STRING_ENCODING_UTF8,
        false,
    );
    CfGuard(ptr)
}

unsafe fn dict_get_i64(dict: CFDictionaryRef, key: &str) -> Option<i64> {
    let cf_key = cf_string(key);
    if cf_key.0.is_null() {
        return None;
    }
    let val = CFDictionaryGetValue(dict, cf_key.0);
    if val.is_null() {
        return None;
    }
    let mut out: i64 = 0;
    if CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, (&mut out as *mut i64).cast()) {
        Some(out)
    } else {
        None
    }
}

unsafe fn dict_get_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
    let cf_key = cf_string(key);
    if cf_key.0.is_null() {
        return None;
    }
    let val = CFDictionaryGetValue(dict, cf_key.0);
    if val.is_null() {
        return None;
    }
    let mut buf = [0u8; 512];
    if CFStringGetCString(
        val,
        buf.as_mut_ptr().cast::<c_char>(),
        buf.len() as CFIndex,
        K_CF_STRING_ENCODING_UTF8,
    ) {
        let s = CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_string_lossy()
            .trim()
            .to_string();
        (!s.is_empty()).then_some(s)
    } else {
        None
    }
}

unsafe fn dict_get_rect(dict: CFDictionaryRef, key: &str) -> Option<CGRect> {
    let cf_key = cf_string(key);
    if cf_key.0.is_null() {
        return None;
    }
    let val = CFDictionaryGetValue(dict, cf_key.0);
    if val.is_null() {
        return None;
    }
    let mut rect = CGRect::default();
    if CGRectMakeWithDictionaryRepresentation(val, &mut rect) {
        Some(rect)
    } else {
        None
    }
}

fn active_display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids = [0u32; 32];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())].to_vec()
}

pub fn list_sources(request_permission: bool) -> Result<Listing> {
    let granted = unsafe {
        if request_permission {
            CGRequestScreenCaptureAccess()
        } else {
            CGPreflightScreenCaptureAccess()
        }
    };
    if !granted {
        return Ok(Listing {
            backend: "coregraphics".to_string(),
            sources: Vec::new(),
            status: "permission_required".to_string(),
            environment: Some(super::environment::detect_capture_environment()),
        });
    }

    let mut sources = Vec::new();

    // 1. Active physical displays (isolated per CGDirectDisplayID for multi-monitor support).
    for (idx, display_id) in active_display_ids().into_iter().enumerate() {
        let bounds = unsafe { CGDisplayBounds(display_id) };
        let w = bounds.size.width.round().max(0.0) as u32;
        let h = bounds.size.height.round().max(0.0) as u32;
        if w > 0 && h > 0 {
            sources.push(Source {
                id: idx.to_string(),
                kind: SourceKind::Screen,
                name: format!("Display {idx}"),
                x: bounds.origin.x.round() as i32,
                y: bounds.origin.y.round() as i32,
                width: w,
                height: h,
            });
        }
    }

    // 2. Visible normal-layer windows with non-empty titles.
    unsafe {
        let arr = CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        );
        if !arr.is_null() {
            let _arr_guard = CfGuard(arr);
            let count = CFArrayGetCount(arr);
            for i in 0..count {
                let dict = CFArrayGetValueAtIndex(arr, i);
                if dict.is_null() {
                    continue;
                }
                let layer = dict_get_i64(dict, "kCGWindowLayer").unwrap_or(-1);
                if layer != 0 {
                    continue;
                }
                let Some(win_id) = dict_get_i64(dict, "kCGWindowNumber") else {
                    continue;
                };
                let title = dict_get_string(dict, "kCGWindowName")
                    .or_else(|| dict_get_string(dict, "kCGWindowOwnerName"));
                let Some(title) = title else {
                    continue;
                };
                let Some(bounds) = dict_get_rect(dict, "kCGWindowBounds") else {
                    continue;
                };
                let w = bounds.size.width.round().max(0.0) as u32;
                let h = bounds.size.height.round().max(0.0) as u32;
                if w == 0 || h == 0 {
                    continue;
                }
                sources.push(Source {
                    id: win_id.to_string(),
                    kind: SourceKind::Window,
                    name: title,
                    x: bounds.origin.x.round() as i32,
                    y: bounds.origin.y.round() as i32,
                    width: w,
                    height: h,
                });
            }
        }
    }

    let status = if sources.is_empty() {
        "display_unavailable"
    } else {
        "available"
    };

    Ok(Listing {
        backend: "coregraphics".to_string(),
        sources,
        status: status.to_string(),
        environment: Some(super::environment::detect_capture_environment()),
    })
}

fn cgimage_to_rgba(image: CGImageRef) -> Result<RgbaImage> {
    if image.is_null() {
        bail!("CoreGraphics returned a null capture image (check Screen Recording permission)");
    }
    struct ImgGuard(CGImageRef);
    impl Drop for ImgGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGImageRelease(self.0) };
            }
        }
    }
    let _img_guard = ImgGuard(image);

    unsafe {
        let w = CGImageGetWidth(image);
        let h = CGImageGetHeight(image);
        let bytes_per_row = CGImageGetBytesPerRow(image);
        let bpp = CGImageGetBitsPerPixel(image);
        if w == 0 || h == 0 || bpp != 32 || bytes_per_row < w * 4 {
            bail!("Unsupported CoreGraphics pixel layout ({w}x{h}, {bpp}bpp, stride {bytes_per_row})");
        }
        let provider = CGImageGetDataProvider(image);
        if provider.is_null() {
            bail!("CoreGraphics image missing data provider");
        }
        let data = CGDataProviderCopyData(provider);
        if data.is_null() {
            bail!("Failed to copy CoreGraphics image data");
        }
        let _data_guard = CfGuard(data);
        let len = CFDataGetLength(data) as usize;
        let ptr = CFDataGetBytePtr(data);
        if ptr.is_null() || len < bytes_per_row * h {
            bail!("Truncated CoreGraphics image buffer");
        }

        let mut rgba = vec![0u8; w * h * 4];
        let row_bytes = w * 4;
        for row in 0..h {
            let src = std::slice::from_raw_parts(ptr.add(row * bytes_per_row), row_bytes);
            let dst = &mut rgba[row * row_bytes..(row + 1) * row_bytes];
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                // CoreGraphics screen buffers are 32-bit little-endian BGRA (premultiplied).
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        RgbaImage::from_raw(w as u32, h as u32, rgba)
            .ok_or_else(|| anyhow!("Construct RGBA image from CoreGraphics frame"))
    }
}

pub fn capture_frame(source: &Source, _cursor: CursorMode) -> Result<RgbaImage> {
    if !has_screen_recording_permission() {
        bail!(
            "Screen Recording permission is required on macOS. Run `stagecut record --list --request-permission` \
             outside any sandbox, grant access in System Settings > Privacy & Security > Screen Recording, and retry."
        );
    }
    match source.kind {
        SourceKind::Screen => {
            let idx: usize = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid screen id '{}'", source.id))?;
            let displays = active_display_ids();
            let display_id = *displays
                .get(idx)
                .ok_or_else(|| anyhow!("Display '{}' is no longer active", source.id))?;
            let img = unsafe { CGDisplayCreateImage(display_id) };
            cgimage_to_rgba(img)
        }
        SourceKind::Window => {
            let win_id: CGWindowID = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid window id '{}'", source.id))?;
            let img = unsafe {
                CGWindowListCreateImage(
                    CG_RECT_NULL,
                    K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW,
                    win_id,
                    K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING | K_CG_WINDOW_IMAGE_NOMINAL_RESOLUTION,
                )
            };
            cgimage_to_rgba(img)
        }
    }
}

enum MacCaptureTarget {
    Display(CGDirectDisplayID),
    Window(CGWindowID),
}

struct MacCaptureSession {
    target: MacCaptureTarget,
}

impl PlatformCaptureSession for MacCaptureSession {
    fn capture_mode(&self) -> &'static str {
        "coregraphics"
    }

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        if !has_screen_recording_permission() {
            bail!("Screen Recording permission was revoked during capture");
        }
        match self.target {
            MacCaptureTarget::Display(display_id) => {
                if unsafe { CGDisplayIsOnline(display_id) } == 0 {
                    return Ok(CapturedFrame::SourceEnded);
                }
                let img = unsafe { CGDisplayCreateImage(display_id) };
                if img.is_null() {
                    if unsafe { CGDisplayIsOnline(display_id) } == 0 {
                        return Ok(CapturedFrame::SourceEnded);
                    }
                    bail!("CoreGraphics failed to capture display {display_id}");
                }
                Ok(CapturedFrame::Image(cgimage_to_rgba(img)?))
            }
            MacCaptureTarget::Window(win_id) => {
                let img = unsafe {
                    CGWindowListCreateImage(
                        CG_RECT_NULL,
                        K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW,
                        win_id,
                        K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING
                            | K_CG_WINDOW_IMAGE_NOMINAL_RESOLUTION,
                    )
                };
                if img.is_null() {
                    return Ok(CapturedFrame::SourceEnded);
                }
                Ok(CapturedFrame::Image(cgimage_to_rgba(img)?))
            }
        }
    }
}

pub fn start_session(
    source: Source,
    _cursor: CursorMode,
    _fps: u32,
    system_audio: bool,
) -> Result<Box<dyn PlatformCaptureSession>> {
    if system_audio {
        bail!(
            "macOS --system-audio requires ScreenCaptureKit audio stream bindings; \
             record without --system-audio for CoreGraphics video capture"
        );
    }
    if !has_screen_recording_permission() {
        bail!(
            "Screen Recording permission is required on macOS. Grant access in \
             System Settings > Privacy & Security > Screen Recording (outside any sandbox)."
        );
    }
    let target = match source.kind {
        SourceKind::Screen => {
            let idx: usize = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid screen id '{}'", source.id))?;
            let displays = active_display_ids();
            let display_id = *displays
                .get(idx)
                .ok_or_else(|| anyhow!("Display '{}' is no longer active", source.id))?;
            MacCaptureTarget::Display(display_id)
        }
        SourceKind::Window => {
            let win_id: CGWindowID = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid window id '{}'", source.id))?;
            MacCaptureTarget::Window(win_id)
        }
    };
    Ok(Box::new(MacCaptureSession { target }))
}

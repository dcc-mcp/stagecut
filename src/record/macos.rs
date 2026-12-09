//! macOS ScreenCaptureKit / CoreGraphics backend scaffold.
//!
//! Uses CoreGraphics permission checks (`CGPreflightScreenCaptureAccess` /
//! `CGRequestScreenCaptureAccess`) and `screencapture` / ScreenCaptureKit
//! bindings when compiled on macOS targets.

use anyhow::{bail, Result};
use image::RgbaImage;

use super::{CursorMode, Listing, PlatformCaptureSession, Source};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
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
            backend: "screencapturekit".to_string(),
            sources: Vec::new(),
            status: "permission_required".to_string(),
        });
    }
    Ok(Listing {
        backend: "screencapturekit".to_string(),
        sources: Vec::new(),
        status: "available".to_string(),
    })
}

pub fn capture_frame(_source: &Source, _cursor: CursorMode) -> Result<RgbaImage> {
    bail!("ScreenCaptureKit live capture requires building with macOS ScreenCaptureKit framework bindings")
}

pub fn start_session(
    _source: Source,
    _cursor: CursorMode,
    _fps: u32,
    _system_audio: bool,
) -> Result<Box<dyn PlatformCaptureSession>> {
    bail!("ScreenCaptureKit live recording requires building with macOS ScreenCaptureKit framework bindings")
}

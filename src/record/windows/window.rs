//! Capture a single HWND or physical HMONITOR through Windows Graphics Capture.
//!
//! - Uses `CreateForWindow(HWND)` for windows (never substituting desktop pixels).
//! - Uses `CreateForMonitor(HMONITOR)` for per-display multi-monitor capture so
//!   mixed-DPI / mixed-refresh-rate setups are isolated per display.
//! - Automatically falls back from `D3D_DRIVER_TYPE_HARDWARE` to
//!   `D3D_DRIVER_TYPE_WARP` in sandboxed/headless environments without hardware
//!   D3D11 acceleration.
//! - Drains queued WGC frames to always read the latest compositor surface
//!   without falling behind or failing on duplicate `FrameArrived` signals.

use super::closing::{HiddenWindow, State as CloseState, WindowBinding};
use super::{
    current_source_rect, CapturedFrame, CursorMode, PlatformCaptureSession, Source, WindowOwner,
};
use anyhow::{ensure, Context, Result};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{factory, Interface, HRESULT};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{ERROR_INVALID_WINDOW_HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};

enum WgcTarget {
    Window(WindowBinding),
    Monitor,
}

const POOL_DEPTH: i32 = 2;

type ClientRect = (i32, i32, u32, u32);

fn invalid_window_handle(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|e| e.code() == HRESULT::from_win32(ERROR_INVALID_WINDOW_HANDLE.0))
}

// A transport or readback failure cannot start the hidden-window grace
// period. Only an already-destroyed target can explain a lost handle here.
fn already_destroyed(owner: WindowOwner) -> bool {
    WindowOwner::lookup(owner.handle).is_none()
        && !unsafe { IsWindow(Some(HWND(owner.handle as *mut _))).as_bool() }
}

// A failed client query also occurs for a hidden or minimized window. Only
// report EOF if both the owner and the native handle have disappeared.
fn checked_region(
    bound: WindowOwner,
    current: Option<WindowOwner>,
    region: Option<ClientRect>,
    closed: bool,
    is_window: impl FnOnce() -> bool,
) -> Result<Option<ClientRect>> {
    if current.is_none() && !is_window() {
        return Ok(None);
    }
    ensure!(current == Some(bound), "Capture window identity changed");
    ensure!(!closed, "Capture item closed while the window still exists");
    region
        .context("Capture window is hidden, minimized or unavailable")
        .map(Some)
}

// Time out only when geometry stops advancing while the surfaces disagree.
#[derive(Default)]
struct ResizeWait(Option<(ClientRect, Instant)>);

impl ResizeWait {
    fn observe(&mut self, region: ClientRect, now: Instant) -> Result<()> {
        match self.0 {
            Some((last, since)) if last == region => ensure!(
                now.duration_since(since) < Duration::from_secs(3),
                "Window resize did not settle"
            ),
            _ => self.0 = Some((region, now)),
        }
        Ok(())
    }
}

fn client_area(
    bounds: RECT,
    region: ClientRect,
    expected: (u32, u32),
    follow: bool,
) -> Result<Option<D3D11_BOX>> {
    let (x, y, w, h) = region;
    let fits = (w, h) == expected
        && x >= bounds.left
        && y >= bounds.top
        && i64::from(x) + i64::from(w) <= i64::from(bounds.right)
        && i64::from(y) + i64::from(h) <= i64::from(bounds.bottom);
    if !fits {
        ensure!(follow, "Window client area changed");
        return Ok(None);
    }
    let left = (i64::from(x) - i64::from(bounds.left)) as u32;
    let top = (i64::from(y) - i64::from(bounds.top)) as u32;
    Ok(Some(D3D11_BOX {
        left,
        top,
        right: left + w,
        bottom: top + h,
        front: 0,
        back: 1,
    }))
}

#[derive(Default)]
struct WindowFrames {
    resize_wait: ResizeWait,
    has_content: bool,
}

impl WindowFrames {
    fn destroyed(&self) -> Result<CapturedFrame> {
        ensure!(
            self.has_content,
            "Window destroyed before its first complete, non-blank frame"
        );
        Ok(CapturedFrame::SourceEnded)
    }

    fn finish_readback(
        &mut self,
        region: ClientRect,
        after: Option<ClientRect>,
        img: Option<RgbaImage>,
        canvas: Option<(u32, u32)>,
    ) -> Result<CapturedFrame> {
        // A dialog may close during readback. Discard the in-flight image
        // before it can count as evidence, even in resize-following mode.
        let Some(after) = after else {
            return self.destroyed();
        };
        if canvas.is_some() && (img.is_none() || after != region) {
            self.resize_wait.observe(region, Instant::now())?;
            return Ok(CapturedFrame::Pending);
        }
        ensure!(after == region, "Window moved during capture");
        let img = img.context("Missing window frame")?;
        self.resize_wait = ResizeWait::default();
        // Check the client before padding, and only until content is seen.
        self.has_content = self.has_content || !super::super::is_uniform_frame(&img);
        Ok(CapturedFrame::Image(match canvas {
            Some(canvas) => super::super::fit::fit_window(img, canvas),
            None => img,
        }))
    }
}

pub(super) struct WgcCapture {
    source: Source,
    canvas: Option<(u32, u32)>,
    window_frames: WindowFrames,
    device: ID3D11Device,
    winrt: IDirect3DDevice,
    target: WgcTarget,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    ready: Receiver<()>,
    token: i64,
    closed: Arc<AtomicBool>,
    closed_token: i64,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    size: SizeInt32,
    software_renderer: bool,
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext, bool)> {
    let try_create = |driver| -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.context("Create D3D11 capture device")?;
        let context = context.context("Create D3D11 capture context")?;
        Ok((device, context))
    };

    match try_create(D3D_DRIVER_TYPE_HARDWARE) {
        Ok((device, context)) => Ok((device, context, false)),
        Err(_hw_err) => {
            let (device, context) = try_create(D3D_DRIVER_TYPE_WARP)
                .context("Create D3D11 capture device (hardware and WARP fallback both failed)")?;
            Ok((device, context, true))
        }
    }
}

impl WgcCapture {
    pub fn open_window(source: Source, cursor: CursorMode, follow_resize: bool) -> Result<Self> {
        let bound = WindowBinding::bind(&source)?;
        Self::open_bound_window(source, cursor, follow_resize, bound)
    }

    pub(super) fn open_bound_window(
        source: Source,
        cursor: CursorMode,
        follow_resize: bool,
        bound: WindowBinding,
    ) -> Result<Self> {
        let hwnd = HWND(bound.owner.handle as *mut _);
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable"
        );
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }?;
        let canvas = follow_resize.then_some((source.width, source.height));
        let mut capture = Self::open_item(source, WgcTarget::Window(bound), item, cursor, true)?;
        capture.canvas = canvas;
        Ok(capture)
    }

    pub fn open_monitor(source: Source, hmonitor: HMONITOR, cursor: CursorMode) -> Result<Self> {
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable"
        );
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(hmonitor) }?;
        Self::open_item(source, WgcTarget::Monitor, item, cursor, false)
    }

    fn open_item(
        source: Source,
        target: WgcTarget,
        item: GraphicsCaptureItem,
        cursor: CursorMode,
        use_source_staging_dims: bool,
    ) -> Result<Self> {
        let size = item.Size()?;
        ensure!(
            size.Width > 0 && size.Height > 0,
            "Capture target has no pixels"
        );

        let (device, context, software_renderer) = create_d3d11_device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        let winrt: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_DEPTH,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(cursor == CursorMode::Visible)?;
        // Hide the yellow capture border on Windows 11 / 20H1+ when supported.
        let _ = session.SetIsBorderRequired(false);

        let (staging_w, staging_h) = if use_source_staging_dims {
            (source.width, source.height)
        } else {
            (size.Width as u32, size.Height as u32)
        };
        let staging = staging_texture(&device, staging_w, staging_h)?;

        let (tx, ready) = sync_channel(POOL_DEPTH as usize);
        let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            let _ = tx.try_send(());
            Ok(())
        }))?;
        let closed = Arc::new(AtomicBool::new(false));
        let closed_flag = Arc::clone(&closed);
        let closed_token = item.Closed(&TypedEventHandler::new(move |_, _| {
            closed_flag.store(true, Ordering::SeqCst);
            Ok(())
        }))?;

        let capture = Self {
            source,
            canvas: None,
            window_frames: WindowFrames::default(),
            device,
            winrt,
            target,
            pool,
            session,
            item,
            ready,
            token,
            closed,
            closed_token,
            context,
            staging,
            size,
            software_renderer,
        };
        capture.session.StartCapture()?;
        Ok(capture)
    }

    /// Drain at most one pool's worth. A producer refilling released slots
    /// cannot starve cancellation or the next native identity check.
    fn drain_latest_frame(&self) -> Option<Direct3D11CaptureFrame> {
        let mut latest: Option<Direct3D11CaptureFrame> = None;
        for _ in 0..POOL_DEPTH {
            if self.closed() {
                break;
            }
            let Ok(frame) = self.pool.TryGetNextFrame() else {
                break;
            };
            if let Some(stale) = latest.replace(frame) {
                let _ = stale.Close();
            }
        }
        latest
    }

    fn window_region(&self, bound: &WindowBinding) -> Result<Option<ClientRect>> {
        let owner = bound.owner;
        let region = current_source_rect(&self.source)?;
        let closed = self.closed.load(Ordering::SeqCst);
        let current = bound.current_owner()?;
        if region.is_none() && current == Some(owner) && self.window_frames.has_content {
            return match bound.probe()? {
                CloseState::Hidden => Err(HiddenWindow(bound.clone()).into()),
                CloseState::Destroyed => Ok(None),
            };
        }
        checked_region(owner, current, region, closed, || unsafe {
            IsWindow(Some(HWND(owner.handle as *mut _))).as_bool()
        })
    }

    // The client and compositor can report the new bounds on different ticks.
    // Recreate only the pool and staging buffer, never rebind a numeric HWND.
    // No old-size frame or uninitialized texture margin may reach the encoder.
    fn resize_pool(&mut self, size: SizeInt32, width: u32, height: u32) -> Result<()> {
        ensure!(
            size.Width > 0 && size.Height > 0,
            "Window has no capture area"
        );
        let staging = staging_texture(&self.device, width, height)?;
        self.pool.Recreate(
            &self.winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_DEPTH,
            size,
        )?;
        self.size = size;
        self.staging = staging;
        self.source.width = width;
        self.source.height = height;
        Ok(())
    }

    fn read_window_frame(
        &self,
        frame: Direct3D11CaptureFrame,
        region: ClientRect,
        restoring: bool,
    ) -> Result<Option<RgbaImage>> {
        let res = (|| -> Result<Option<RgbaImage>> {
            ensure!(
                frame.ContentSize()? == self.size
                    && (self.canvas.is_some() || self.item.Size()? == self.size),
                "Window resized during capture"
            );
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let texture: ID3D11Texture2D = unsafe { access.GetInterface() }?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            ensure!(
                desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                    && desc.Width == self.size.Width as u32
                    && desc.Height == self.size.Height as u32,
                "Window texture format or size changed"
            );

            let hwnd = HWND(self.source.id.parse::<usize>()? as *mut _);
            let mut outer = RECT::default();
            let mut visible = RECT::default();
            unsafe {
                GetWindowRect(hwnd, &mut outer)?;
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut visible as *mut RECT).cast(),
                    std::mem::size_of::<RECT>() as u32,
                )?;
            }
            let bounds = [visible, outer].into_iter().find(|r| {
                r.right - r.left == self.size.Width && r.bottom - r.top == self.size.Height
            });
            // A Win32 resize may precede the corresponding DWM frame.
            // Discard the mismatched frame, never crop it with the new bounds.
            let wait_for_geometry = self.canvas.is_some() || restoring;
            if wait_for_geometry && bounds.is_none() {
                return Ok(None);
            }
            let bounds =
                bounds.context("Window capture dimensions do not match the native window")?;
            let Some(area) = client_area(
                bounds,
                region,
                (self.source.width, self.source.height),
                wait_for_geometry,
            )?
            else {
                return Ok(None);
            };
            self.copy_and_map(&texture, Some(&area), region.2, region.3)
                .map(Some)
        })();
        let _ = frame.Close();
        res
    }

    fn read_monitor_frame(&self, frame: Direct3D11CaptureFrame) -> Result<RgbaImage> {
        let res = (|| -> Result<RgbaImage> {
            ensure!(
                frame.ContentSize()? == self.size && self.item.Size()? == self.size,
                "Display resized during capture"
            );
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let texture: ID3D11Texture2D = unsafe { access.GetInterface() }?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            let w = self.size.Width as u32;
            let h = self.size.Height as u32;
            ensure!(
                desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM && desc.Width == w && desc.Height == h,
                "Display texture format or size changed"
            );
            self.copy_and_map(&texture, None, w, h)
        })();
        let _ = frame.Close();
        res
    }

    fn copy_and_map(
        &self,
        texture: &ID3D11Texture2D,
        area: Option<&D3D11_BOX>,
        w: u32,
        h: u32,
    ) -> Result<RgbaImage> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut out = RgbaImage::new(w, h);
        unsafe {
            match area {
                Some(b) => self.context.CopySubresourceRegion(
                    &self.staging,
                    0,
                    0,
                    0,
                    0,
                    texture,
                    0,
                    Some(b),
                ),
                None => self.context.CopyResource(&self.staging, texture),
            }
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let pitch = mapped.RowPitch as usize;
        let row_bytes = w as usize * 4;
        let valid = !mapped.pData.is_null()
            && pitch >= row_bytes
            && pitch
                .checked_mul(h as usize)
                .is_some_and(|n| n <= isize::MAX as usize);
        if valid {
            for (row, dst) in out.as_mut().chunks_exact_mut(row_bytes).enumerate() {
                // Map owns the staging texture until Unmap. Copy only initialized row bytes.
                let src = unsafe {
                    std::slice::from_raw_parts(
                        mapped.pData.cast::<u8>().add(row * pitch),
                        row_bytes,
                    )
                };
                for (s, d) in src
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst.as_chunks_mut::<4>().0)
                {
                    d.copy_from_slice(&[s[2], s[1], s[0], 255]);
                }
            }
        }
        unsafe { self.context.Unmap(&self.staging, 0) };
        ensure!(valid, "Invalid capture readback stride");
        Ok(out)
    }
}

fn staging_texture(device: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut staging = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging))? };
    staging.context("Create CPU readback texture")
}

impl PlatformCaptureSession for WgcCapture {
    fn capture_mode(&self) -> &'static str {
        if self.software_renderer {
            "wgc-warp"
        } else {
            "wgc-hardware"
        }
    }

    fn is_event_driven(&self) -> bool {
        true
    }

    fn has_content(&self) -> bool {
        matches!(self.target, WgcTarget::Monitor) || self.window_frames.has_content
    }

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        self.next_frame_since(None)
    }
}

impl WgcCapture {
    pub(super) fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(super) fn prepare_resume(&mut self) -> Result<()> {
        // Re-arm only the existing pool, never the session or item. This
        // drops queued surfaces and releases buffer slots held during hide.
        self.window_frames.resize_wait = ResizeWait::default();
        self.pool.Recreate(
            &self.winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_DEPTH,
            self.size,
        )?;
        Ok(())
    }

    pub(super) fn next_frame_since(&mut self, after_qpc: Option<i64>) -> Result<CapturedFrame> {
        match &self.target {
            WgcTarget::Window(bound) => {
                let owner = bound.owner;
                let Some(region) = self.window_region(bound)? else {
                    return self.window_frames.destroyed();
                };
                let client_changed =
                    (region.2, region.3) != (self.source.width, self.source.height);
                let wait = &mut self.window_frames.resize_wait;
                if self.canvas.is_some() && (client_changed || wait.0.is_some()) {
                    wait.observe(region, Instant::now())?;
                }
                // Check if a frame is already queued before waiting.
                let frame = match self.drain_latest_frame() {
                    Some(f) => f,
                    None => match self.ready.recv_timeout(Duration::from_millis(12)) {
                        Err(RecvTimeoutError::Timeout) => return Ok(CapturedFrame::Pending),
                        Err(RecvTimeoutError::Disconnected) => {
                            ensure!(
                                already_destroyed(owner),
                                "Window capture channel disconnected"
                            );
                            return self.window_frames.destroyed();
                        }
                        Ok(()) => match self.drain_latest_frame() {
                            Some(f) => f,
                            None => return Ok(CapturedFrame::Pending),
                        },
                    },
                };
                if let Some(after) = after_qpc {
                    // The pool may still contain a pre-minimize or hidden
                    // surface. Check its compositor time before mapping it.
                    let size = frame.ContentSize()?;
                    if frame.SystemRelativeTime()?.Duration <= after
                        || size.Width <= 0
                        || size.Height <= 0
                        || (self.canvas.is_none()
                            && (client_changed
                                || size != self.size
                                || self.item.Size()? != self.size))
                    {
                        frame.Close()?;
                        return Ok(CapturedFrame::Pending);
                    }
                }
                if self.canvas.is_some() {
                    let size = frame.ContentSize()?;
                    if size != self.size || client_changed {
                        frame.Close()?;
                        drop(frame);
                        if self.window_region(bound)?.is_none() {
                            return self.window_frames.destroyed();
                        }
                        self.resize_pool(size, region.2, region.3)?;
                        // Receiving a changed compositor size is progress even
                        // if Win32 already reported the final client region.
                        self.window_frames.resize_wait = ResizeWait(Some((region, Instant::now())));
                        return Ok(CapturedFrame::Pending);
                    }
                }
                let img = match self.read_window_frame(frame, region, after_qpc.is_some()) {
                    Err(e) if invalid_window_handle(&e) && already_destroyed(owner) => {
                        return self.window_frames.destroyed();
                    }
                    result => result?,
                };
                let after = self.window_region(bound)?;
                if after_qpc.is_some()
                    && after.is_some()
                    && (after != Some(region)
                        || img.as_ref().is_none_or(super::super::is_uniform_frame))
                {
                    return Ok(CapturedFrame::Pending);
                }
                self.window_frames
                    .finish_readback(region, after, img, self.canvas)
            }
            WgcTarget::Monitor => {
                if self.closed.load(Ordering::SeqCst) {
                    return Ok(CapturedFrame::SourceEnded);
                }
                let frame = match self.drain_latest_frame() {
                    Some(f) => f,
                    None => match self.ready.recv_timeout(Duration::from_millis(12)) {
                        Err(RecvTimeoutError::Timeout) => return Ok(CapturedFrame::Pending),
                        Err(RecvTimeoutError::Disconnected) => {
                            return Ok(CapturedFrame::SourceEnded)
                        }
                        Ok(()) => match self.drain_latest_frame() {
                            Some(f) => f,
                            None => return Ok(CapturedFrame::Pending),
                        },
                    },
                };
                let img = self.read_monitor_frame(frame)?;
                Ok(CapturedFrame::Image(img))
            }
        }
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: WindowOwner = WindowOwner {
        handle: 10,
        pid: 20,
        thread: 30,
    };
    const REGION: ClientRect = (40, 50, 8, 8);

    fn client() -> RgbaImage {
        let mut image = RgbaImage::from_pixel(8, 8, image::Rgba([24, 24, 28, 255]));
        image.put_pixel(4, 4, image::Rgba([244, 244, 244, 255]));
        image
    }

    #[test]
    fn only_native_invalid_hwnd_errors_are_candidates_for_a_destruction_check() {
        let native = |hr| anyhow::Error::new(windows::core::Error::from_hresult(hr));
        assert!(invalid_window_handle(&native(HRESULT::from_win32(
            ERROR_INVALID_WINDOW_HANDLE.0
        ))));
        assert!(!invalid_window_handle(&native(
            windows::Win32::Foundation::E_ACCESSDENIED
        )));
        assert!(!invalid_window_handle(&anyhow::anyhow!(
            "Window moved during capture"
        )));
    }

    #[test]
    fn destroyed_during_readback_drops_the_unverified_frame_and_ends_the_take() {
        for canvas in [None, Some((12, 12))] {
            let mut frames = WindowFrames::default();
            let before = checked_region(OWNER, Some(OWNER), Some(REGION), false, || true);
            assert!(matches!(
                frames.finish_readback(REGION, before.unwrap(), Some(client()), canvas),
                Ok(CapturedFrame::Image(_))
            ));
            // The Win32 handle may vanish before WGC's Closed callback.
            let after = checked_region(OWNER, None, None, false, || false).unwrap();
            assert!(matches!(
                frames.finish_readback(REGION, after, Some(client()), canvas),
                Ok(CapturedFrame::SourceEnded)
            ));
        }
    }

    #[test]
    fn closing_before_valid_content_cannot_publish_a_blank_or_in_flight_frame() {
        let mut frames = WindowFrames::default();
        let gone = checked_region(OWNER, None, None, true, || false).unwrap();
        assert!(frames.destroyed().is_err());
        assert!(frames
            .finish_readback(REGION, gone, Some(client()), None)
            .is_err());
        let blank = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        frames
            .finish_readback(REGION, Some(REGION), Some(blank), Some((12, 12)))
            .unwrap();
        assert!(frames.destroyed().is_err(), "padding is not client content");
    }

    #[test]
    fn unavailable_live_or_reused_window_is_never_a_clean_end() {
        for current in [
            Some(OWNER),
            Some(WindowOwner { pid: 21, ..OWNER }),
            Some(WindowOwner {
                thread: 31,
                ..OWNER
            }),
            None,
        ] {
            assert!(checked_region(OWNER, current, None, false, || true).is_err());
            assert!(checked_region(OWNER, current, Some(REGION), true, || true).is_err());
            if current != Some(OWNER) {
                assert!(checked_region(OWNER, current, Some(REGION), false, || true).is_err());
            }
        }
    }

    #[test]
    fn live_movement_and_missing_readback_remain_errors_in_fixed_mode() {
        let mut frames = WindowFrames::default();
        frames
            .finish_readback(REGION, Some(REGION), Some(client()), None)
            .unwrap();
        let moved = Some((41, 50, 8, 8));
        assert!(frames
            .finish_readback(REGION, moved, Some(client()), None)
            .is_err());
        assert!(frames
            .finish_readback(REGION, Some(REGION), None, None)
            .is_err());
        assert!(matches!(
            frames.finish_readback(REGION, moved, Some(client()), Some((8, 8))),
            Ok(CapturedFrame::Pending)
        ));
    }

    #[test]
    fn moving_the_window_before_readback_discards_stale_client_coordinates_only_when_enabled() {
        let bounds = RECT {
            left: 200,
            top: 100,
            right: 1016,
            bottom: 738,
        };
        let stale = (108, 130, 800, 600);
        assert!(client_area(bounds, stale, (800, 600), true)
            .unwrap()
            .is_none());
        assert!(client_area(bounds, stale, (800, 600), false).is_err());
        let valid = (208, 130, 800, 600);
        let crop = client_area(bounds, valid, (800, 600), true)
            .unwrap()
            .unwrap();
        assert_eq!(
            (crop.left, crop.top, crop.right, crop.bottom),
            (8, 30, 808, 630)
        );
    }

    #[test]
    fn long_drag_keeps_making_progress_but_stalled_geometry_times_out() {
        let start = Instant::now();
        let mut wait = ResizeWait::default();
        for second in 0..=6 {
            let region = (0, 0, 800 + second as u32, 600);
            wait.observe(region, start + Duration::from_secs(second))
                .unwrap();
        }
        let last = (0, 0, 806, 600);
        wait.observe(last, start + Duration::from_secs(8)).unwrap();
        assert!(wait.observe(last, start + Duration::from_secs(9)).is_err());
    }
}

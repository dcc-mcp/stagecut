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

use super::{
    current_source_rect, CapturedFrame, CursorMode, PlatformCaptureSession, Source, WindowOwner,
};
use anyhow::{ensure, Context, Result};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{factory, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

enum WgcTarget {
    Window { owner: WindowOwner },
    Monitor,
}

type ClientRect = (i32, i32, u32, u32);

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

pub(super) struct WgcCapture {
    source: Source,
    canvas: Option<(u32, u32)>,
    resize_wait: ResizeWait,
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
        let owner = WindowOwner::bind(&source)?;
        let hwnd = HWND(source.id.parse::<usize>()? as *mut _);
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable"
        );
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }?;
        let canvas = follow_resize.then_some((source.width, source.height));
        let mut capture = Self::open_item(
            source,
            WgcTarget::Window { owner },
            item,
            cursor,
            true,
        )?;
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
        ensure!(size.Width > 0 && size.Height > 0, "Capture target has no pixels");

        let (device, context, software_renderer) = create_d3d11_device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        let winrt: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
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

        let (tx, ready) = sync_channel(2);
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
            resize_wait: ResizeWait::default(),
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

    /// Drain all queued frames from the pool, closing stale intermediate frames
    /// and returning only the freshest compositor frame.
    fn drain_latest_frame(&self) -> Option<Direct3D11CaptureFrame> {
        let mut latest: Option<Direct3D11CaptureFrame> = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(stale) = latest.replace(frame) {
                let _ = stale.Close();
            }
        }
        latest
    }

    // The client and compositor can report the new bounds on different ticks.
    // Recreate only the pool and staging buffer, never rebind a numeric HWND.
    // No old-size frame or uninitialized texture margin may reach the encoder.
    fn resize_pool(&mut self, size: SizeInt32, width: u32, height: u32) -> Result<()> {
        ensure!(size.Width > 0 && size.Height > 0, "Window has no capture area");
        let staging = staging_texture(&self.device, width, height)?;
        self.pool.Recreate(
            &self.winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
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
            if self.canvas.is_some() && bounds.is_none() {
                return Ok(None);
            }
            let bounds = bounds.context("Window capture dimensions do not match the native window")?;
            let Some(area) = client_area(
                bounds,
                region,
                (self.source.width, self.source.height),
                self.canvas.is_some(),
            )? else {
                return Ok(None);
            };
            self.copy_and_map(&texture, Some(&area), region.2, region.3).map(Some)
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
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * pitch), row_bytes)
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

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        if self.closed.load(Ordering::SeqCst) {
            return Ok(CapturedFrame::SourceEnded);
        }
        match self.target {
            WgcTarget::Window { owner } => {
                let Some(region) = current_source_rect(&self.source)? else {
                    return Ok(CapturedFrame::SourceEnded);
                };
                ensure!(owner.current(), "Capture window identity changed");
                let client_changed = (region.2, region.3) != (self.source.width, self.source.height);
                if self.canvas.is_some() && (client_changed || self.resize_wait.0.is_some()) {
                    self.resize_wait.observe(region, Instant::now())?;
                }
                // Check if a frame is already queued before waiting.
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
                if self.canvas.is_some() {
                    let size = frame.ContentSize()?;
                    if size != self.size || client_changed {
                        frame.Close()?;
                        drop(frame);
                        ensure!(owner.current(), "Capture window identity changed");
                        self.resize_pool(size, region.2, region.3)?;
                        // Receiving a changed compositor size is progress even
                        // if Win32 already reported the final client region.
                        self.resize_wait = ResizeWait(Some((region, Instant::now())));
                        return Ok(CapturedFrame::Pending);
                    }
                }
                let img = self.read_window_frame(frame, region)?;
                ensure!(owner.current(), "Capture window identity changed");
                let after = current_source_rect(&self.source)?;
                if let Some(canvas) = self.canvas {
                    let Some(img) = img.filter(|_| after == Some(region)) else {
                        self.resize_wait.observe(region, Instant::now())?;
                        return Ok(CapturedFrame::Pending);
                    };
                    self.resize_wait = ResizeWait::default();
                    return Ok(CapturedFrame::Image(super::super::fit::fit_window(
                        img, canvas,
                    )));
                }
                ensure!(
                    after == Some(region),
                    "Window moved during capture"
                );
                Ok(CapturedFrame::Image(img.context("Missing window frame")?))
            }
            WgcTarget::Monitor => {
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

    #[test]
    fn moving_the_window_before_readback_discards_stale_client_coordinates_only_when_enabled() {
        let bounds = RECT { left: 200, top: 100, right: 1016, bottom: 738 };
        let stale = (108, 130, 800, 600);
        assert!(client_area(bounds, stale, (800, 600), true).unwrap().is_none());
        assert!(client_area(bounds, stale, (800, 600), false).is_err());
        let valid = (208, 130, 800, 600);
        let crop = client_area(bounds, valid, (800, 600), true).unwrap().unwrap();
        assert_eq!((crop.left, crop.top, crop.right, crop.bottom), (8, 30, 808, 630));
    }

    #[test]
    fn long_drag_keeps_making_progress_but_stalled_geometry_times_out() {
        let start = Instant::now();
        let mut wait = ResizeWait::default();
        for second in 0..=6 {
            let region = (0, 0, 800 + second as u32, 600);
            wait.observe(region, start + Duration::from_secs(second)).unwrap();
        }
        let last = (0, 0, 806, 600);
        wait.observe(last, start + Duration::from_secs(8)).unwrap();
        assert!(wait.observe(last, start + Duration::from_secs(9)).is_err());
    }
}

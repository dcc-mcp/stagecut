//! Capture a single HWND through Windows Graphics Capture. Never substitute
//! desktop pixels when the item, texture, or client geometry cannot be verified.
use super::{
    current_source_rect, CapturedFrame, CursorMode, PlatformCaptureSession, Source, WindowOwner,
};
use anyhow::{ensure, Context, Result};
use image::RgbaImage;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::Duration;
use windows::core::{factory, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

pub(super) struct WindowCapture {
    source: Source,
    owner: WindowOwner,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    ready: Receiver<()>,
    token: i64,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    size: SizeInt32,
}

impl WindowCapture {
    pub fn open(source: Source, cursor: CursorMode) -> Result<Self> {
        let owner = WindowOwner::bind(&source)?;
        let hwnd = HWND(source.id.parse::<usize>()? as *mut _);
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture is unavailable"
        );
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }?;
        let size = item.Size()?;
        ensure!(size.Width > 0 && size.Height > 0, "Window has no pixels");
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?
        };
        let device = device.context("Create window capture device")?;
        let context = context.context("Create capture context")?;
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
        let desc = D3D11_TEXTURE2D_DESC {
            Width: source.width,
            Height: source.height,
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
        let staging = staging.context("Create CPU readback texture")?;
        let (tx, ready) = sync_channel(2);
        let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            let _ = tx.try_send(());
            Ok(())
        }))?;
        let capture = Self {
            source,
            owner,
            pool,
            session,
            item,
            ready,
            token,
            context,
            staging,
            size,
        };
        capture.session.StartCapture()?;
        Ok(capture)
    }

    fn read(&self, region: (i32, i32, u32, u32)) -> Result<RgbaImage> {
        let frame = self.pool.TryGetNextFrame()?;
        ensure!(
            frame.ContentSize()? == self.size && self.item.Size()? == self.size,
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
        let bounds = [visible, outer]
            .into_iter()
            .find(|r| r.right - r.left == self.size.Width && r.bottom - r.top == self.size.Height)
            .context("Window capture dimensions do not match the native window")?;
        let (x, y, w, h) = region;
        ensure!(
            w == self.source.width
                && h == self.source.height
                && x >= bounds.left
                && y >= bounds.top
                && i64::from(x) + i64::from(w) <= i64::from(bounds.right)
                && i64::from(y) + i64::from(h) <= i64::from(bounds.bottom),
            "Window client area changed"
        );
        let left = (x - bounds.left) as u32;
        let top = (y - bounds.top) as u32;
        let area = D3D11_BOX {
            left,
            top,
            right: left + w,
            bottom: top + h,
            front: 0,
            back: 1,
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut out = RgbaImage::new(w, h);
        unsafe {
            self.context
                .CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &texture, 0, Some(&area));
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let pitch = mapped.RowPitch as usize;
        let width = w as usize * 4;
        let valid = !mapped.pData.is_null()
            && pitch >= width
            && pitch
                .checked_mul(h as usize)
                .is_some_and(|n| n <= isize::MAX as usize);
        if valid {
            for (row, dst) in out.as_mut().chunks_exact_mut(width).enumerate() {
                // Map owns the staging texture until Unmap. Copy only initialized row bytes.
                let src = unsafe {
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * pitch), width)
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
        ensure!(valid, "Invalid window readback stride");
        frame.Close()?;
        Ok(out)
    }
}

impl PlatformCaptureSession for WindowCapture {
    fn next_frame(&mut self) -> Result<CapturedFrame> {
        let Some(region) = current_source_rect(&self.source)? else {
            return Ok(CapturedFrame::SourceEnded);
        };
        ensure!(self.owner.current(), "Capture window identity changed");
        match self.ready.recv_timeout(Duration::from_millis(12)) {
            Err(RecvTimeoutError::Timeout) => return Ok(CapturedFrame::Pending),
            Err(RecvTimeoutError::Disconnected) => return Ok(CapturedFrame::SourceEnded),
            Ok(()) => {}
        }
        let img = self.read(region)?;
        ensure!(self.owner.current(), "Capture window identity changed");
        ensure!(
            current_source_rect(&self.source)? == Some(region),
            "Window moved during capture"
        );
        Ok(CapturedFrame::Image(img))
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

//! Linux X11 screen and window listing and capture backend (`x11rb`).
//!
//! Explicitly reports `wayland_unsupported` when `WAYLAND_DISPLAY` is set
//! without an X11 `DISPLAY`, and `display_unavailable` if X11 cannot connect.

use anyhow::{anyhow, bail, Result};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, ImageFormat, MapState};

use super::{CapturedFrame, CursorMode, Listing, PlatformCaptureSession, Source, SourceKind};

pub fn list_sources() -> Result<Listing> {
    let has_display = std::env::var("DISPLAY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    if !has_display && has_wayland {
        return Ok(Listing {
            backend: "x11".to_string(),
            sources: Vec::new(),
            status: "wayland_unsupported".to_string(),
            environment: Some(super::environment::detect_capture_environment()),
        });
    }

    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        return Ok(Listing {
            backend: "x11".to_string(),
            sources: Vec::new(),
            status: if has_wayland {
                "wayland_unsupported"
            } else {
                "display_unavailable"
            }
            .to_string(),
            environment: Some(super::environment::detect_capture_environment()),
        });
    };

    let mut sources = Vec::new();
    for (idx, screen) in conn.setup().roots.iter().enumerate() {
        sources.push(Source {
            id: idx.to_string(),
            kind: SourceKind::Screen,
            name: format!("Display {idx}"),
            x: 0,
            y: 0,
            width: u32::from(screen.width_in_pixels),
            height: u32::from(screen.height_in_pixels),
        });
    }

    let root = conn.setup().roots[screen_num].root;
    let net_wm_name = conn
        .intern_atom(false, b"_NET_WM_NAME")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);
    let utf8_string = conn
        .intern_atom(false, b"UTF8_STRING")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);

    if let Some(tree) = conn.query_tree(root).ok().and_then(|c| c.reply().ok()) {
        for win in tree.children {
            let Some(attrs) = conn
                .get_window_attributes(win)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            if attrs.map_state != MapState::VIEWABLE {
                continue;
            }
            let Some(geom) = conn.get_geometry(win).ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            if geom.width == 0 || geom.height == 0 {
                continue;
            }
            let title = read_window_title(&conn, win, net_wm_name, utf8_string).unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let (abs_x, abs_y) = conn
                .translate_coordinates(win, root, 0, 0)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| (i32::from(r.dst_x), i32::from(r.dst_y)))
                .unwrap_or((i32::from(geom.x), i32::from(geom.y)));

            sources.push(Source {
                id: win.to_string(),
                kind: SourceKind::Window,
                name: title,
                x: abs_x,
                y: abs_y,
                width: u32::from(geom.width),
                height: u32::from(geom.height),
            });
        }
    }

    Ok(Listing {
        backend: "x11".to_string(),
        sources,
        status: "available".to_string(),
        environment: Some(super::environment::detect_capture_environment()),
    })
}

fn read_window_title(
    conn: &impl Connection,
    win: u32,
    net_wm_name: Option<u32>,
    utf8_string: Option<u32>,
) -> Option<String> {
    if let (Some(prop), Some(ty)) = (net_wm_name, utf8_string) {
        if let Some(reply) = conn
            .get_property(false, win, prop, ty, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            let s = String::from_utf8_lossy(&reply.value).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    let reply = conn
        .get_property(false, win, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    let s = String::from_utf8_lossy(&reply.value).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn capture_frame(source: &Source, _cursor: CursorMode) -> Result<RgbaImage> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|e| anyhow!("Connect to X11 display: {e}"))?;
    let (drawable, x, y, w, h) = match source.kind {
        SourceKind::Screen => {
            let idx: usize = source.id.parse().unwrap_or(screen_num);
            let scr = conn
                .setup()
                .roots
                .get(idx)
                .ok_or_else(|| anyhow!("Unknown screen '{}'", source.id))?;
            (
                scr.root,
                0i16,
                0i16,
                scr.width_in_pixels,
                scr.height_in_pixels,
            )
        }
        SourceKind::Window => {
            let win: u32 = source
                .id
                .parse()
                .map_err(|_| anyhow!("Invalid X11 window id '{}'", source.id))?;
            let geom = conn
                .get_geometry(win)?
                .reply()
                .map_err(|e| anyhow!("Query window geometry: {e}"))?;
            (win, 0i16, 0i16, geom.width, geom.height)
        }
    };

    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, drawable, x, y, w, h, !0u32)?
        .reply()?;
    let mut data = reply.data;
    if data.len() < (w as usize) * (h as usize) * 4 {
        bail!("Unexpected X11 image pixel depth ({})", reply.depth);
    }
    data.truncate((w as usize) * (h as usize) * 4);
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    RgbaImage::from_raw(u32::from(w), u32::from(h), data)
        .ok_or_else(|| anyhow!("Construct X11 captured image"))
}

struct X11Session {
    source: Source,
    cursor: CursorMode,
}

impl PlatformCaptureSession for X11Session {
    fn capture_mode(&self) -> &'static str {
        "x11"
    }

    fn next_frame(&mut self) -> Result<CapturedFrame> {
        match capture_frame(&self.source, self.cursor) {
            Ok(img) => Ok(CapturedFrame::Image(img)),
            Err(_) => Ok(CapturedFrame::SourceEnded),
        }
    }
}

pub fn start_session(
    source: Source,
    cursor: CursorMode,
) -> Result<Box<dyn PlatformCaptureSession>> {
    Ok(Box::new(X11Session { source, cursor }))
}

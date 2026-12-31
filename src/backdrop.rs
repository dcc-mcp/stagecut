//! Desktop framing, window chrome shells, and studio backdrops.

use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use image::{imageops, Rgba, RgbaImage};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::compositor::rounded_rect_path;
use crate::effects::{round_rect_distance, soft_blur};
use crate::fonts::FontChain;
use crate::scaling::Crop;
use crate::screenplay::{
    parse_hex_color, Backdrop, BackdropSource, ChromeTheme, DesktopPreset, WindowChrome,
};

#[derive(Clone, Debug)]
enum Wallpaper {
    Desktop(DesktopPreset),
    Gradient([u8; 3], [u8; 3]),
    Image(Arc<RgbaImage>),
    Video,
}

#[derive(Clone, Debug)]
pub(crate) struct BackdropFrame {
    pub win_region: Crop,
    pub pure_backdrop: RgbaImage,
    pub backdrop_weight: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct CompiledBackdrop {
    pub padding: u32,
    source: Wallpaper,
    size: (u32, u32),
    radius: f32,
    shadow: f32,
    blur: f32,
    scale: f32,
    pub chrome: Option<WindowChrome>,
    pub chrome_theme: ChromeTheme,
}

impl CompiledBackdrop {
    pub fn compile(spec: &Backdrop, root: &Path, w: u32, h: u32) -> Result<Self> {
        let scale = w.min(h) as f32 / 720.0;
        let blur = spec
            .blur
            .unwrap_or(if matches!(spec.source, BackdropSource::Video) {
                24.0
            } else {
                0.0
            });
        if !(0.0..=300.0).contains(&spec.padding)
            || !(0.0..=128.0).contains(&spec.radius)
            || !(0.0..=1.0).contains(&spec.shadow)
            || !(0.0..=64.0).contains(&blur)
        {
            bail!("Expected padding 0..=300, radius 0..=128, shadow 0..=1 and blur 0..=64");
        }
        let source = match &spec.source {
            BackdropSource::Desktop { preset } => Wallpaper::Desktop(*preset),
            BackdropSource::Image { path } => {
                let pixels = image::open(root.join(path))
                    .with_context(|| format!("Decode wallpaper {path}"))?
                    .into_rgba8();
                if pixels.width() == 0 || pixels.height() == 0 {
                    bail!("Empty wallpaper");
                }
                Wallpaper::Image(Arc::new(pixels))
            }
            BackdropSource::Gradient { from, to } => {
                Wallpaper::Gradient(parse_hex_color(from)?, parse_hex_color(to)?)
            }
            BackdropSource::Solid { color } => {
                let rgb = parse_hex_color(color)?;
                Wallpaper::Gradient(rgb, rgb)
            }
            BackdropSource::Video => Wallpaper::Video,
        };
        Ok(Self {
            source,
            size: (w, h),
            scale,
            padding: (spec.padding * scale).round() as u32,
            radius: spec.radius * scale,
            shadow: spec.shadow,
            blur: blur * scale,
            chrome: spec.chrome.clone(),
            chrome_theme: spec.chrome_theme,
        })
    }

    pub fn desktop_preset(&self) -> Option<DesktopPreset> {
        match &self.source {
            Wallpaper::Desktop(preset) => Some(*preset),
            _ => None,
        }
    }

    pub fn chrome_header_height(&self) -> u32 {
        match &self.chrome {
            None => 0,
            Some(WindowChrome::Macos { .. } | WindowChrome::Terminal { .. }) => {
                (34.0 * self.scale).round().max(22.0) as u32
            }
            Some(WindowChrome::Browser { .. }) => (40.0 * self.scale).round().max(26.0) as u32,
            Some(WindowChrome::Phone) => (22.0 * self.scale).round().max(14.0) as u32,
        }
    }

    pub fn window_region(&self, content_region: Crop) -> Crop {
        let hdr = self.chrome_header_height();
        if hdr == 0 {
            return content_region;
        }
        let top = content_region.y.saturating_sub(hdr);
        Crop {
            x: content_region.x,
            y: top,
            width: content_region.width,
            height: content_region.height + (content_region.y - top),
        }
    }

    /// Precompute the wallpaper, blur and drop shadow once for still backgrounds.
    pub fn prepare(&self, region: Crop) -> Option<RgbaImage> {
        let (w, h) = self.size;
        let mut canvas = match &self.source {
            Wallpaper::Video => return None,
            Wallpaper::Desktop(preset) => desktop(*preset, w, h),
            Wallpaper::Gradient(a, b) => RgbaImage::from_fn(w, h, |x, y| {
                let t = (x as f32 / (w - 1).max(1) as f32 + y as f32 / (h - 1).max(1) as f32) * 0.5;
                interpolate(*a, *b, t)
            }),
            Wallpaper::Image(pixels) => {
                let mut opaque =
                    RgbaImage::from_pixel(pixels.width(), pixels.height(), Rgba([0, 0, 0, 255]));
                imageops::overlay(&mut opaque, pixels.as_ref(), 0, 0);
                cover(&opaque, w, h)
            }
        };
        if self.blur > 0.0 {
            canvas = soft_blur(&canvas, self.blur);
        }
        let shadow_region = self.window_region(region);
        self.shade(&mut canvas, shadow_region);
        Some(canvas)
    }

    fn shade(&self, canvas: &mut RgbaImage, region: Crop) {
        if self.shadow == 0.0 {
            return;
        }
        let hw = region.width as f32 * 0.5;
        let hh = region.height as f32 * 0.5;
        let cx = region.x as f32 + hw;
        let cy = region.y as f32 + hh + 8.0 * self.scale;
        let radius = self.radius.min(hw).min(hh);
        let spread = 16.0 * self.scale;
        for (x, y, px) in canvas.enumerate_pixels_mut() {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d = round_rect_distance(dx, dy, hw, hh, radius).max(0.0);
            let brightness = 1.0 - self.shadow * (-0.5 * (d / spread).powi(2)).exp();
            for color in &mut px.0[..3] {
                *color = (*color as f32 * brightness).round() as u8;
            }
        }
    }

    /// Iterate just the four corner tiles, in content-local coordinates.
    pub fn for_each_corner(&self, region: Crop, mut visit: impl FnMut(u32, u32, f32)) {
        let (w, h) = (region.width, region.height);
        if w == 0 || h == 0 {
            return;
        }
        let radius = self.radius.min(w.min(h) as f32 * 0.5);
        for y in 0..radius.ceil() as u32 {
            let y2 = h - 1 - y;
            let ys = if y2 == y { &[y][..] } else { &[y, y2][..] };
            for x in 0..radius.ceil() as u32 {
                let d =
                    ((radius - x as f32 - 0.5).powi(2) + (radius - y as f32 - 0.5).powi(2)).sqrt();
                let coverage = (radius - d + 0.5).clamp(0.0, 1.0);
                if coverage < 1.0 {
                    let x2 = w - 1 - x;
                    let xs = if x2 == x { &[x][..] } else { &[x, x2][..] };
                    for &ix in xs {
                        for &iy in ys {
                            visit(ix, iy, coverage);
                        }
                    }
                }
            }
        }
    }

    pub fn composite(
        &self,
        cached: Option<&RgbaImage>,
        region: Crop,
        content: RgbaImage,
    ) -> RgbaImage {
        self.composite_tilted(cached, region, content, 0.0, 0.0, 1200.0)
    }

    pub fn composite_with_backdrop(
        &self,
        cached: Option<&RgbaImage>,
        region: Crop,
        content: RgbaImage,
        capture_backdrop: bool,
    ) -> (RgbaImage, Option<BackdropFrame>) {
        self.composite_tilted_with_backdrop(
            cached,
            region,
            content,
            0.0,
            0.0,
            1200.0,
            capture_backdrop,
        )
    }

    pub fn composite_tilted(
        &self,
        cached: Option<&RgbaImage>,
        region: Crop,
        content: RgbaImage,
        tilt_x: f64,
        tilt_y: f64,
        perspective: f64,
    ) -> RgbaImage {
        self.composite_tilted_with_backdrop(
            cached,
            region,
            content,
            tilt_x,
            tilt_y,
            perspective,
            false,
        )
        .0
    }

    pub fn composite_tilted_with_backdrop(
        &self,
        cached: Option<&RgbaImage>,
        region: Crop,
        content: RgbaImage,
        tilt_x: f64,
        tilt_y: f64,
        perspective: f64,
        capture_backdrop: bool,
    ) -> (RgbaImage, Option<BackdropFrame>) {
        let mut canvas = if let Some(still) = cached {
            still.clone()
        } else {
            let (w, h) = self.size;
            // Defocus at a reduced resolution before enlarging the cover crop.
            let step = (self.blur / 3.0).clamp(1.0, 16.0) as u32;
            let mut bg = cover(&content, w.div_ceil(step), h.div_ceil(step));
            if self.blur > 0.0 {
                bg = imageops::fast_blur(&bg, self.blur / step as f32);
            }
            if step > 1 {
                bg = imageops::resize(&bg, w, h, imageops::FilterType::Triangle);
            }
            let shadow_region = self.window_region(region);
            self.shade(&mut bg, shadow_region);
            bg
        };

        let win_region = self.window_region(region);
        let mut window_img = if let Some(chrome) = &self.chrome {
            assemble_window_chrome(
                &content,
                chrome,
                self.chrome_theme,
                win_region.height - region.height,
                self.scale,
            )
        } else {
            content
        };

        let is_tilted = tilt_x.abs() >= 0.05 || tilt_y.abs() >= 0.05;
        if is_tilted {
            // Apply rounded corner alpha directly before warping so edges stay crisp in 3D space.
            let r_local = Crop {
                x: 0,
                y: 0,
                width: window_img.width(),
                height: window_img.height(),
            };
            self.for_each_corner(r_local, |ix, iy, cov| {
                let px = &mut window_img[(ix, iy)];
                px[3] = (px[3] as f32 * cov).round().clamp(0.0, 255.0) as u8;
            });
            let warped =
                crate::effects::perspective::apply_perspective_tilt(&window_img, tilt_x, tilt_y, perspective);
            overlay_alpha(&mut canvas, &warped, win_region.x, win_region.y);
            return (canvas, None);
        }

        let backdrop_frame = capture_backdrop.then(|| BackdropFrame {
            win_region,
            pure_backdrop: canvas.clone(),
            backdrop_weight: 1.0,
        });

        // Fast 2D path: blend only the four corner tiles against the background.
        let win_local = Crop {
            x: win_region.x,
            y: win_region.y,
            width: window_img.width(),
            height: window_img.height(),
        };
        self.for_each_corner(win_local, |ix, iy, coverage| {
            let bg = canvas[(win_region.x + ix, win_region.y + iy)];
            let fg = &mut window_img[(ix, iy)];
            for c in 0..3 {
                fg[c] = (bg[c] as f32 + (fg[c] as f32 - bg[c] as f32) * coverage).round() as u8;
            }
        });
        imageops::replace(&mut canvas, &window_img, win_region.x.into(), win_region.y.into());
        (canvas, backdrop_frame)
    }
}

fn overlay_alpha(canvas: &mut RgbaImage, fg: &RgbaImage, ox: u32, oy: u32) {
    let cw = canvas.width();
    let ch = canvas.height();
    for y in 0..fg.height() {
        let dy = oy + y;
        if dy >= ch {
            break;
        }
        for x in 0..fg.width() {
            let dx = ox + x;
            if dx >= cw {
                break;
            }
            let sp = fg[(x, y)].0;
            let a = sp[3] as f32 / 255.0;
            if a <= 0.002 {
                continue;
            }
            if a >= 0.998 {
                canvas[(dx, dy)] = Rgba([sp[0], sp[1], sp[2], 255]);
            } else {
                let dp = canvas[(dx, dy)].0;
                let inv = 1.0 - a;
                canvas[(dx, dy)] = Rgba([
                    (sp[0] as f32 * a + dp[0] as f32 * inv).round() as u8,
                    (sp[1] as f32 * a + dp[1] as f32 * inv).round() as u8,
                    (sp[2] as f32 * a + dp[2] as f32 * inv).round() as u8,
                    255,
                ]);
            }
        }
    }
}

fn assemble_window_chrome(
    content: &RgbaImage,
    chrome: &WindowChrome,
    theme: ChromeTheme,
    header_h: u32,
    scale: f32,
) -> RgbaImage {
    let w = content.width();
    let total_h = content.height() + header_h;
    let (bar_bg, border_rgb, text_rgb, pill_bg) = match theme {
        ChromeTheme::Dark => ([26, 29, 36], [56, 62, 74], [218, 224, 236], [17, 20, 26]),
        ChromeTheme::Light => ([240, 242, 246], [212, 218, 228], [32, 38, 48], [255, 255, 255]),
    };

    let mut out = RgbaImage::from_pixel(w, total_h, Rgba([bar_bg[0], bar_bg[1], bar_bg[2], 255]));
    imageops::replace(&mut out, content, 0, header_h as i64);

    if header_h == 0 {
        return out;
    }

    // Bottom separator line under header
    let sep_y = header_h.saturating_sub(1);
    for x in 0..w {
        out[(x, sep_y)] = Rgba([border_rgb[0], border_rgb[1], border_rgb[2], 255]);
    }

    let fonts = FontChain::default_ui();
    let cy = header_h as f32 * 0.5;

    match chrome {
        WindowChrome::Phone => {
            // Dynamic Island pill centered in header
            let pill_w = (w as f32 * 0.28).clamp(52.0, 140.0);
            let pill_h = (header_h as f32 * 0.56).clamp(8.0, 20.0);
            let px = (w as f32 - pill_w) * 0.5;
            let py = (header_h as f32 - pill_h) * 0.5;
            if let Some(mut pm) = Pixmap::new(w, header_h) {
                if let Some(path) = rounded_rect_path(px, py, pill_w, pill_h, pill_h * 0.5) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(10, 12, 16, 255);
                    pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
                }
                composite_pixmap(&mut out, &pm);
            }
            return out;
        }
        WindowChrome::Macos { title } | WindowChrome::Terminal { title } => {
            draw_traffic_lights(&mut out, header_h, scale);
            if let Some(label) = title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let fs = (13.0 * scale).clamp(10.0, 20.0);
                let fitted = fonts.fit_text_width(label, fs, (w as f32 * 0.6).max(40.0));
                let tw = fonts.measure_text_width(&fitted, fs);
                fonts.draw_text_centered_y(
                    &mut out,
                    &fitted,
                    (w as f32 - tw) * 0.5,
                    cy,
                    fs,
                    text_rgb,
                    0.92,
                );
            }
        }
        WindowChrome::Browser { url } => {
            draw_traffic_lights(&mut out, header_h, scale);
            let bar_w = (w as f32 * 0.52).clamp(100.0, 560.0);
            let bar_h = (header_h as f32 * 0.62).clamp(16.0, 30.0);
            let bx = (w as f32 - bar_w) * 0.5;
            let by = (header_h as f32 - bar_h) * 0.5;
            if let Some(mut pm) = Pixmap::new(w, header_h) {
                if let Some(path) = rounded_rect_path(bx, by, bar_w, bar_h, bar_h * 0.45) {
                    let mut fill = Paint::default();
                    fill.anti_alias = true;
                    fill.set_color_rgba8(pill_bg[0], pill_bg[1], pill_bg[2], 245);
                    let mut stroke = Paint::default();
                    stroke.anti_alias = true;
                    stroke.set_color_rgba8(border_rgb[0], border_rgb[1], border_rgb[2], 180);
                    let mut st = Stroke::default();
                    st.width = 1.0;
                    pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);
                    pm.stroke_path(&path, &stroke, &st, Transform::identity(), None);
                }
                composite_pixmap(&mut out, &pm);
            }
            let display_url = url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("https://localhost");
            let fs = (12.0 * scale).clamp(9.0, 18.0);
            let fitted = fonts.fit_text_width(display_url, fs, (bar_w - 20.0).max(24.0));
            let tw = fonts.measure_text_width(&fitted, fs);
            fonts.draw_text_centered_y(
                &mut out,
                &fitted,
                (w as f32 - tw) * 0.5,
                cy,
                fs,
                text_rgb,
                0.85,
            );
        }
    }

    out
}

fn draw_traffic_lights(out: &mut RgbaImage, header_h: u32, scale: f32) {
    let w = out.width();
    let Some(mut pm) = Pixmap::new(w, header_h) else {
        return;
    };
    let r = (5.5 * scale).clamp(3.2, 9.0);
    let cy = header_h as f32 * 0.5;
    let start_x = (16.0 * scale).clamp(10.0, 28.0);
    let step = (18.0 * scale).clamp(11.0, 30.0);
    let colors = [[255, 95, 87], [254, 188, 46], [40, 200, 64]];
    for (i, [cr, cg, cb]) in colors.iter().enumerate() {
        if let Some(circle) = PathBuilder::from_circle(start_x + i as f32 * step, cy, r) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(*cr, *cg, *cb, 255);
            pm.fill_path(&circle, &p, FillRule::Winding, Transform::identity(), None);
        }
    }
    composite_pixmap(out, &pm);
}

fn composite_pixmap(out: &mut RgbaImage, pm: &Pixmap) {
    let w = out.width() as usize;
    let row_bytes = w * 4;
    for (y, src) in pm.data().chunks_exact(row_bytes).enumerate() {
        let dst = &mut out.as_mut()[y * row_bytes..(y + 1) * row_bytes];
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let sa = s[3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
                d[3] = 255;
            } else {
                let inv = 255 - sa;
                d[0] = (s[0] as u32 + (d[0] as u32 * inv + 127) / 255).min(255) as u8;
                d[1] = (s[1] as u32 + (d[1] as u32 * inv + 127) / 255).min(255) as u8;
                d[2] = (s[2] as u32 + (d[2] as u32 * inv + 127) / 255).min(255) as u8;
                d[3] = 255;
            }
        }
    }
}

/// Crop first so a portrait image on a very wide canvas needs no oversized buffer.
fn cover(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let scale = (src.width() as f64 / w as f64).min(src.height() as f64 / h as f64);
    let cw = ((w as f64 * scale).round() as u32).clamp(1, src.width());
    let ch = ((h as f64 * scale).round() as u32).clamp(1, src.height());
    let crop = imageops::crop_imm(src, (src.width() - cw) / 2, (src.height() - ch) / 2, cw, ch);
    imageops::resize(&*crop, w, h, imageops::FilterType::Triangle)
}

fn interpolate(a: [u8; 3], b: [u8; 3], t: f32) -> Rgba<u8> {
    let mut pixel = Rgba([0, 0, 0, 255]);
    for c in 0..3 {
        pixel[c] = (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t).round() as u8;
    }
    pixel
}

/// Generate a full-canvas Studio backdrop image (used by backdrop framing and native cards).
pub(crate) fn desktop_backdrop(preset: DesktopPreset, w: u32, h: u32) -> RgbaImage {
    desktop(preset, w, h)
}

// Original layered waves using the pinned Studio palette plus curated editorial/technical themes.
fn desktop(preset: DesktopPreset, w: u32, h: u32) -> RgbaImage {
    match preset {
        DesktopPreset::LightEditorial => return editorial_paper(w, h),
        DesktopPreset::GraphiteTechnical => return technical_grid(w, h, [22, 26, 34], [38, 46, 62], [68, 92, 128], 0.16),
        DesktopPreset::WarmFilm => return warm_film(w, h),
        DesktopPreset::InkGrid => return technical_grid(w, h, [11, 14, 20], [20, 26, 38], [56, 189, 248], 0.14),
        DesktopPreset::SoftMonochrome => return soft_monochrome(w, h),
        _ => {}
    }
    let colors = match preset {
        DesktopPreset::Ocean => [[16, 37, 68], [33, 90, 196], [22, 185, 230], [98, 198, 210]],
        DesktopPreset::Dusk => [[13, 23, 40], [70, 87, 133], [139, 92, 246], [241, 157, 144]],
        DesktopPreset::Dawn => [
            [57, 39, 53],
            [229, 101, 80],
            [233, 173, 85],
            [255, 246, 229],
        ],
        _ => unreachable!(),
    };
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w.max(1) as f32;
        let v = y as f32 / h.max(1) as f32;
        let wave = v + 0.34 * u + 0.16 * (u * 5.0 - v * 1.6).sin();
        let mut px = interpolate(
            colors[0],
            colors[2],
            (0.13 + u * 0.84 - v * 0.35).clamp(0.0, 1.0),
        );
        for (edge, a, b) in [(0.30, 1, 3), (0.66, 2, 1), (0.97, 0, 2)] {
            let s = ((wave - edge) / 0.055 + 0.5).clamp(0.0, 1.0);
            let t = (0.95 - u * 0.65 - (wave - edge) * 1.45).clamp(0.0, 1.0);
            let layer = interpolate(colors[a], colors[b], t);
            let alpha = s * s * (3.0 - 2.0 * s);
            for c in 0..3 {
                px[c] = (px[c] as f32 + (layer[c] as f32 - px[c] as f32) * alpha).round() as u8;
            }
        }
        px
    })
}

/// Clean warm-white editorial paper backdrop with subtle architectural hairlines.
fn editorial_paper(w: u32, h: u32) -> RgbaImage {
    let step = (w.min(h) as f32 / 14.0).round().max(32.0) as u32;
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w.max(1) as f32;
        let v = y as f32 / h.max(1) as f32;
        let base = interpolate([248, 246, 241], [233, 236, 242], (u * 0.55 + v * 0.45).clamp(0.0, 1.0));
        let on_line = x % step == 0 || y % step == 0;
        if on_line {
            interpolate([base[0], base[1], base[2]], [203, 211, 224], 0.32)
        } else {
            base
        }
    })
}

/// Deep graphite / ink engineering backdrop with crisp, restrained drafting grid lines.
fn technical_grid(
    w: u32,
    h: u32,
    bg_a: [u8; 3],
    bg_b: [u8; 3],
    line_rgb: [u8; 3],
    line_alpha: f32,
) -> RgbaImage {
    let step = (w.min(h) as f32 / 12.0).round().max(36.0) as u32;
    let major = step * 4;
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w.max(1) as f32;
        let v = y as f32 / h.max(1) as f32;
        let dx = u - 0.5;
        let dy = v - 0.45;
        let radial = (1.0 - (dx * dx + dy * dy).sqrt() * 1.35).clamp(0.0, 1.0);
        let base = interpolate(bg_a, bg_b, radial * 0.72 + (1.0 - v) * 0.28);
        let is_major = x % major == 0 || y % major == 0;
        let is_minor = x % step == 0 || y % step == 0;
        if is_major {
            interpolate([base[0], base[1], base[2]], line_rgb, (line_alpha * 1.65).min(0.45))
        } else if is_minor {
            interpolate([base[0], base[1], base[2]], line_rgb, line_alpha)
        } else {
            base
        }
    })
}

/// Warm film slate backdrop with gentle amber-terracotta falloff.
fn warm_film(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w.max(1) as f32;
        let v = y as f32 / h.max(1) as f32;
        let glow = (1.0 - ((u - 0.78).powi(2) + (v - 0.22).powi(2)).sqrt() * 1.15).clamp(0.0, 1.0);
        let base = interpolate([28, 25, 24], [64, 48, 39], (u * 0.4 + (1.0 - v) * 0.6).clamp(0.0, 1.0));
        let warm = interpolate([base[0], base[1], base[2]], [217, 138, 72], glow * glow * 0.36);
        let vig = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
        let shade = (1.0 - (vig - 0.28).max(0.0) * 0.55).clamp(0.68, 1.0);
        Rgba([
            (warm[0] as f32 * shade).round() as u8,
            (warm[1] as f32 * shade).round() as u8,
            (warm[2] as f32 * shade).round() as u8,
            255,
        ])
    })
}

/// Soft neutral monochrome studio gradient that avoids distracting UI color judgments.
fn soft_monochrome(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w.max(1) as f32;
        let v = y as f32 / h.max(1) as f32;
        let t = (0.18 + u * 0.48 + v * 0.34).clamp(0.0, 1.0);
        interpolate([236, 238, 242], [202, 207, 216], t)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenplay::{FontPairing, StudioThemePolicy, ThemeSelectionMode};

    #[test]
    fn all_desktop_presets_render_distinct_palettes() {
        let mut signatures = Vec::new();
        for &preset in DesktopPreset::ALL {
            assert_eq!(DesktopPreset::parse_name(preset.as_str()), Some(preset));
            let img = desktop_backdrop(preset, 160, 90);
            assert_eq!(img.dimensions(), (160, 90));
            let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
            for p in img.pixels() {
                r += p[0] as u64;
                g += p[1] as u64;
                b += p[2] as u64;
            }
            let n = (160 * 90) as u64;
            signatures.push((preset, r / n, g / n, b / n));
        }
        assert!(DesktopPreset::parse_name("light-editorial") == Some(DesktopPreset::LightEditorial));
        assert!(DesktopPreset::parse_name("nonexistent").is_none());
        // Check that curated presets produce visibly distinct average colors.
        for i in 0..signatures.len() {
            for j in (i + 1)..signatures.len() {
                let a = signatures[i];
                let b = signatures[j];
                let dist = (a.1 as i64 - b.1 as i64).abs()
                    + (a.2 as i64 - b.2 as i64).abs()
                    + (a.3 as i64 - b.3 as i64).abs();
                assert!(dist > 8, "presets {:?} and {:?} look too similar", a.0, b.0);
            }
        }
    }

    #[test]
    fn studio_theme_policy_is_deterministic_excludes_recent_and_supports_pin() {
        let policy = StudioThemePolicy {
            mode: ThemeSelectionMode::SeededShuffle,
            seed: Some("demo-project-alpha".to_string()),
            pin: None,
            exclude_recent: None,
            font_pairing: None,
        };
        let first = policy.resolve(DesktopPreset::Dusk);
        let second = policy.resolve(DesktopPreset::Dusk);
        assert_eq!(first, second);
        assert_eq!(first.seed.as_deref(), Some("demo-project-alpha"));

        let excluded = StudioThemePolicy {
            exclude_recent: Some(first.backdrop_preset),
            ..policy.clone()
        }
        .resolve(DesktopPreset::Dusk);
        assert_ne!(excluded.backdrop_preset, first.backdrop_preset);

        let pinned = StudioThemePolicy {
            pin: Some(DesktopPreset::LightEditorial),
            font_pairing: Some(FontPairing::TechnicalMono),
            ..policy
        }
        .resolve(DesktopPreset::Dusk);
        assert_eq!(pinned.backdrop_preset, DesktopPreset::LightEditorial);
        assert_eq!(pinned.font_pairing, FontPairing::TechnicalMono);
    }

    #[test]
    fn font_pairings_load_and_cover_latin_and_cjk() {
        for pairing in [
            FontPairing::DefaultUi,
            FontPairing::EditorialSans,
            FontPairing::TechnicalMono,
            FontPairing::HumanistClean,
        ] {
            let chain = FontChain::for_pairing(pairing, None).unwrap();
            assert!(chain.loaded_font_count() >= 1);
            assert!(chain.has_glyph('A'));
            assert!(chain.has_glyph('0'));
            #[cfg(windows)]
            assert!(
                chain.has_glyph('中') && chain.has_glyph('演'),
                "pairing {pairing:?} missing CJK fallback on Windows"
            );
        }
    }
}

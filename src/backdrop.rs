//! Desktop framing. Only the masked, visible camera view may feed a live backdrop.

use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use image::{imageops, Rgba, RgbaImage};

use crate::effects::{round_rect_distance, soft_blur};
use crate::scaling::Crop;
use crate::screenplay::{parse_hex_color, Backdrop, BackdropSource, DesktopPreset};

#[derive(Clone, Debug)]
enum Wallpaper {
    Desktop(DesktopPreset),
    Gradient([u8; 3], [u8; 3]),
    Image(Arc<RgbaImage>),
    Video,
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
        })
    }

    /// Precompute the wallpaper, blur and drop shadow once for still backgrounds.
    pub fn prepare(&self, region: Crop) -> Option<RgbaImage> {
        let (w, h) = self.size;
        let mut canvas = match &self.source {
            Wallpaper::Video => return None,
            Wallpaper::Desktop(preset) => desktop(*preset, w, h),
            Wallpaper::Gradient(a, b) => RgbaImage::from_fn(w, h, |x, y| {
                let t = (x as f32 / (w - 1) as f32 + y as f32 / (h - 1) as f32) * 0.5;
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
        self.shade(&mut canvas, region);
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
        let radius = self.radius.min(w.min(h) as f32 * 0.5);
        for y in 0..radius.ceil() as u32 {
            for x in 0..radius.ceil() as u32 {
                let d =
                    ((radius - x as f32 - 0.5).powi(2) + (radius - y as f32 - 0.5).powi(2)).sqrt();
                let coverage = (radius - d + 0.5).clamp(0.0, 1.0);
                for (ix, iy) in [
                    (x, y),
                    (w - 1 - x, y),
                    (x, h - 1 - y),
                    (w - 1 - x, h - 1 - y),
                ] {
                    if coverage < 1.0 {
                        visit(ix, iy, coverage);
                    }
                }
            }
        }
    }

    pub fn composite(
        &self,
        cached: Option<&RgbaImage>,
        region: Crop,
        mut content: RgbaImage,
    ) -> RgbaImage {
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
            self.shade(&mut bg, region);
            bg
        };

        // Only corner pixels need alpha blending. Copy the rest at full precision.
        self.for_each_corner(region, |ix, iy, coverage| {
            let bg = canvas[(region.x + ix, region.y + iy)];
            let fg = &mut content[(ix, iy)];
            for c in 0..3 {
                fg[c] = (bg[c] as f32 + (fg[c] as f32 - bg[c] as f32) * coverage).round() as u8;
            }
        });
        imageops::replace(&mut canvas, &content, region.x.into(), region.y.into());
        canvas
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

// Original layered waves using the pinned Studio palette.
fn desktop(preset: DesktopPreset, w: u32, h: u32) -> RgbaImage {
    let colors = match preset {
        DesktopPreset::Ocean => [[16, 37, 68], [33, 90, 196], [22, 185, 230], [98, 198, 210]],
        DesktopPreset::Dusk => [[13, 23, 40], [70, 87, 133], [139, 92, 246], [241, 157, 144]],
        DesktopPreset::Dawn => [
            [57, 39, 53],
            [229, 101, 80],
            [233, 173, 85],
            [255, 246, 229],
        ],
    };
    RgbaImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w as f32;
        let v = y as f32 / h as f32;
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

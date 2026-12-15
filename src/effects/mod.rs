//! Source masks run before any operation that samples neighbouring pixels.

pub(crate) mod color;
pub mod lut3d;
pub(crate) mod motion_blur;
pub(crate) mod perspective;
mod spotlight;
mod magnifier;
pub mod stylize;
pub(crate) mod lut;
pub(crate) mod privacy;

use image::{imageops, Rgba, RgbaImage};

use crate::compositor::{apply_frosted_redaction, fill_opaque_rect};
use crate::screenplay::{Rect, Redaction, RedactionStyle};

pub(crate) use spotlight::SpotlightPass;
pub(crate) use magnifier::Lens;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Mask {
    pub rect: Rect,
    pub style: RedactionStyle,
    pub strength: Option<u32>,
}

impl Mask {
    pub fn from_redaction(red: &Redaction, default: RedactionStyle) -> Self {
        Self {
            rect: red.rect,
            style: red.style.unwrap_or(default),
            strength: red.strength,
        }
    }

    pub fn apply(self, img: &mut RgbaImage) {
        let r = self.rect;
        let x = (r.x.floor() as u32).min(img.width());
        let y = (r.y.floor() as u32).min(img.height());
        let right = ((r.x + r.width).ceil() as u32).min(img.width());
        let bottom = ((r.y + r.height).ceil() as u32).min(img.height());
        if x >= right || y >= bottom {
            return;
        }
        let (w, h) = (right - x, bottom - y);
        match self.style {
            RedactionStyle::SolidBlack => fill_opaque_rect(img, r),
            RedactionStyle::Frosted => apply_frosted_redaction(img, r),
            RedactionStyle::Blur => {
                // Include neighbouring pixels for a natural boundary. fast_blur extends
                // the closest edge sample when the support reaches the image boundary.
                let sigma = self.strength.unwrap_or(14);
                let support = 3 * (sigma + 1);
                let (left, top) = (x.saturating_sub(support), y.saturating_sub(support));
                let sw = right.saturating_add(support).min(img.width()) - left;
                let sh = bottom.saturating_add(support).min(img.height()) - top;
                let patch = imageops::crop_imm(img, left, top, sw, sh).to_image();
                let blurred = imageops::fast_blur(&patch, sigma as f32);
                let inner = imageops::crop_imm(&blurred, x - left, y - top, w, h);
                imageops::replace(img, &*inner, x.into(), y.into());

                // Subtle spotlight-like frosted glass veil strictly within [x..right, y..bottom]
                // so soft blur feels intentional rather than a harsh box or rendering bug.
                let veil = [238.0_f32, 244.0_f32, 255.0_f32];
                let veil_a = 0.055_f32;
                let inv_a = 1.0 - veil_a;
                for py in y..bottom {
                    for px in x..right {
                        let p = img.get_pixel_mut(px, py);
                        p[0] = (p[0] as f32 * inv_a + veil[0] * veil_a).round().clamp(0.0, 255.0) as u8;
                        p[1] = (p[1] as f32 * inv_a + veil[1] * veil_a).round().clamp(0.0, 255.0) as u8;
                        p[2] = (p[2] as f32 * inv_a + veil[2] * veil_a).round().clamp(0.0, 255.0) as u8;
                        p[3] = 255;
                    }
                }
                if w >= 16 && h >= 16 {
                    if let Some(rim) = crate::compositor::rounded_rect_path(
                        x as f32 + 1.0,
                        y as f32 + 1.0,
                        (w as f32 - 2.0).max(1.0),
                        (h as f32 - 2.0).max(1.0),
                        5.0,
                    ) {
                        let mut border = tiny_skia::Paint::default();
                        border.anti_alias = true;
                        border.set_color_rgba8(255, 255, 255, 26);
                        let mut stroke = tiny_skia::Stroke::default();
                        stroke.width = 1.0;
                        crate::compositor::paint_region(
                            img,
                            [x as f32 + 1.0, y as f32 + 1.0, (w as f32 - 2.0).max(1.0), (h as f32 - 2.0).max(1.0)],
                            |pm, offset| {
                                pm.stroke_path(&rim, &border, &stroke, offset, None);
                            },
                        );
                    }
                }
            }
            RedactionStyle::Pixelate => {
                // Evenly divide the region to avoid a final one-pixel sliver.
                let size = self.strength.unwrap_or(16);
                let nx = (w / size).max(1);
                let ny = (h / size).max(1);
                let edge = |i: u32, len: u32, n: u32| {
                    (u64::from(i) * u64::from(len) / u64::from(n)) as u32
                };
                for j in 0..ny {
                    for i in 0..nx {
                        let x0 = x + edge(i, w, nx);
                        let x1 = x + edge(i + 1, w, nx);
                        let y0 = y + edge(j, h, ny);
                        let y1 = y + edge(j + 1, h, ny);
                        let mut sums = [0u32; 3];
                        for ty in y0..y1 {
                            for tx in x0..x1 {
                                let px = img[(tx, ty)];
                                for c in 0..3 {
                                    sums[c] += u32::from(px[c]);
                                }
                            }
                        }
                        let n = (x1 - x0) * (y1 - y0);
                        let [r, g, b] = sums.map(|sum| ((sum + n / 2) / n) as u8);
                        for ty in y0..y1 {
                            for tx in x0..x1 {
                                img[(tx, ty)] = Rgba([r, g, b, 255]);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Opaque regions take precedence even if a larger blur is listed first.
/// Restore them after filtering so insets also see the exact mask.
pub(crate) fn apply_masks(img: &mut RgbaImage, masks: impl Iterator<Item = Mask> + Clone) {
    let bounds = [0, 0, img.width(), img.height()];
    apply_masks_inside(img, masks, bounds);
}

pub(crate) fn apply_masks_inside(img: &mut RgbaImage, masks: impl Iterator<Item = Mask> + Clone, bounds: [u32; 4]) {
    // Seal *all* secrets before the first neighbouring sample. Otherwise
    // the halo of one rectangle could carry pixels out of an adjacent one.
    let opaque = masks.clone().filter(|m| m.style.opaque());
    for mask in opaque.clone() {
        fill_opaque_rect(img, mask.rect);
    }
    for mask in masks.filter(|m| !m.style.opaque()) {
        mask.apply(img);
    }
    for mask in opaque.clone().filter(|m| m.style == RedactionStyle::Frosted) {
        privacy::frost_inside(img, mask.rect, bounds);
    }
    for mask in opaque.filter(|m| m.style == RedactionStyle::SolidBlack) {
        mask.apply(img);
    }
}

/// A smaller working surface bounds the cost of defocusing a full video frame.
pub(crate) fn soft_blur(img: &RgbaImage, sigma: f32) -> RgbaImage {
    let step = (sigma / 3.0).clamp(1.0, 16.0) as u32;
    if step == 1 {
        return imageops::fast_blur(img, sigma);
    }
    let (w, h) = img.dimensions();
    let small = imageops::thumbnail(img, w.div_ceil(step), h.div_ceil(step));
    let blurred = imageops::fast_blur(&small, sigma / step as f32);
    imageops::resize(&blurred, w, h, imageops::FilterType::Triangle)
}

/// Signed distance from a rounded rectangle centered at the origin.
pub(crate) fn round_rect_distance(x: f32, y: f32, hw: f32, hh: f32, radius: f32) -> f32 {
    let dx = x.abs() - hw + radius;
    let dy = y.abs() - hh + radius;
    (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius
}

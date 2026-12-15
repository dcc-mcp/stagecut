use image::RgbaImage;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::motion::CameraState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
}

impl Crop {
    pub(crate) fn fits(self, w: u32, h: u32) -> bool {
        self.width > 0 && self.height > 0
            && self.width <= w && self.height <= h
            && self.x <= w - self.width && self.y <= h - self.height
    }
}

pub(crate) fn fitted_region(crop: Crop, canvas_width: u32, canvas_height: u32) -> Crop {
    let source_scaled_width = u64::from(crop.width) * u64::from(canvas_height);
    let canvas_scaled_width = u64::from(canvas_width) * u64::from(crop.height);
    let (width, height) = if source_scaled_width > canvas_scaled_width {
        let height = (canvas_scaled_width / u64::from(crop.width)).max(1);
        (canvas_width, height as u32)
    } else {
        let width = (source_scaled_width / u64::from(crop.height)).max(1);
        (width as u32, canvas_height)
    };
    Crop {
        x: (canvas_width - width) / 2,
        y: (canvas_height - height) / 2,
        width,
        height,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub crop_x0: u32,
    pub crop_y0: u32,
    pub crop_x1: u32,
    pub crop_y1: u32,
    pub left: f64,
    pub top: f64,
    pub step_x: f64,
    pub step_y: f64,
}

impl View {
    pub fn from_camera(crop: Crop, camera: CameraState, out_w: u32, out_h: u32) -> Self {
        let zoom = camera.zoom.max(1.0);
        let view_w = crop.width as f64 / zoom;
        let view_h = crop.height as f64 / zoom;
        let center_x = crop.x as f64 + camera.center_norm[0] * crop.width as f64;
        let center_y = crop.y as f64 + camera.center_norm[1] * crop.height as f64;

        let min_left = crop.x as f64;
        let max_left = crop.x as f64 + crop.width as f64 - view_w;
        let min_top = crop.y as f64;
        let max_top = crop.y as f64 + crop.height as f64 - view_h;

        let left = (center_x - view_w * 0.5).clamp(min_left, max_left);
        let top = (center_y - view_h * 0.5).clamp(min_top, max_top);
        let step_x = view_w / out_w as f64;
        let step_y = view_h / out_h as f64;

        Self {
            crop_x0: crop.x,
            crop_y0: crop.y,
            crop_x1: crop.x + crop.width,
            crop_y1: crop.y + crop.height,
            left,
            top,
            step_x,
            step_y,
        }
    }

    pub(crate) fn positioned_in(mut self, region: Crop) -> Self {
        self.left -= f64::from(region.x) * self.step_x;
        self.top -= f64::from(region.y) * self.step_y;
        self
    }

    pub fn map_point(&self, src_x: f64, src_y: f64) -> [f64; 2] {
        [(src_x - self.left) / self.step_x, (src_y - self.top) / self.step_y]
    }

    pub fn map_rect(&self, x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
        let p0 = self.map_point(x, y);
        let p1 = self.map_point(x + w, y + h);
        [p0[0], p0[1], p1[0] - p0[0], p1[1] - p0[1]]
    }
}

#[inline]
pub fn catmull_rom(x: f64) -> f64 {
    let x = x.abs();
    if x <= 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

/// Resample `src` according to `view` into `(out_w, out_h)` using a 4x4 Catmull-Rom
/// bicubic filter.
pub fn resample_bicubic(src: &RgbaImage, view: View, out_w: u32, out_h: u32) -> RgbaImage {
    if out_w == 0 || out_h == 0 {
        return RgbaImage::new(out_w, out_h);
    }
    let sw = src.width() as usize;
    let raw_src = src.as_raw();

    // Fast path: 1:1 unzoomed, uncropped identity copy
    if view.crop_x0 == 0
        && view.crop_y0 == 0
        && view.crop_x1 == src.width()
        && view.crop_y1 == src.height()
        && out_w == src.width()
        && out_h == src.height()
        && view.left.abs() < 1e-6
        && view.top.abs() < 1e-6
        && (view.step_x - 1.0).abs() < 1e-6
        && (view.step_y - 1.0).abs() < 1e-6
    {
        return src.clone();
    }

    let min_x = view.crop_x0 as i32;
    let max_x = (view.crop_x1 as i32 - 1).max(min_x);
    let min_y = view.crop_y0 as i32;
    let max_y = (view.crop_y1 as i32 - 1).max(min_y);

    // Precompute X sample indices and weights for every output column.
    let mut x_taps = Vec::with_capacity(out_w as usize);
    for ox in 0..out_w {
        let fx = view.left + (ox as f64 + 0.5) * view.step_x - 0.5;
        let ix = fx.floor() as i32;
        let mut sx = [0usize; 4];
        let mut wx = [0.0f64; 4];
        let mut wsum = 0.0;
        for k in 0..4 {
            let xx = ix - 1 + k as i32;
            let w = catmull_rom(fx - xx as f64);
            sx[k] = xx.clamp(min_x, max_x) as usize;
            wx[k] = w;
            wsum += w;
        }
        if wsum != 0.0 {
            for w in &mut wx {
                *w /= wsum;
            }
        }
        x_taps.push((sx, wx));
    }

    let mut dst = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let row_bytes = (out_w as usize) * 4;
    dst.par_chunks_exact_mut(row_bytes)
        .enumerate()
        .for_each_init(|| vec![[0.0_f64; 4]; sw], |vertical, (oy, row_slice)| {
            let fy = view.top + (oy as f64 + 0.5) * view.step_y - 0.5;
            let iy = fy.floor() as i32;
            let mut sy = [0usize; 4];
            let mut wy = [0.0f64; 4];
            let mut wsum_y = 0.0;
            for k in 0..4 {
                let yy = iy - 1 + k as i32;
                let w = catmull_rom(fy - yy as f64);
                sy[k] = yy.clamp(min_y, max_y) as usize;
                wy[k] = w;
                wsum_y += w;
            }
            if wsum_y != 0.0 {
                for w in &mut wy {
                    *w /= wsum_y;
                }
            }

            // Separable Catmull-Rom. Share vertical taps between adjacent
            // output pixels without allocating a full floating-point image.
            let first = x_taps[0].0[0].min(x_taps[out_w as usize - 1].0[0]);
            let last = x_taps[out_w as usize - 1].0[3].max(x_taps[0].0[3]);
            for (x, result) in vertical.iter_mut().enumerate().take(last + 1).skip(first) {
                let mut sum = [0.0; 4];
                for k in 0..4 {
                    let off = (sy[k] * sw + x) * 4;
                    for c in 0..4 {
                        sum[c] += raw_src[off + c] as f64 * wy[k];
                    }
                }
                *result = sum;
            }
            for (ox, (sx, wx)) in x_taps.iter().enumerate() {
                let mut acc = [0.0_f64; 4];
                for k in 0..4 {
                    for (dst, channel) in acc.iter_mut().zip(vertical[sx[k]]) {
                        *dst += channel * wx[k];
                    }
                }
                let doff = ox * 4;
                row_slice[doff] = acc[0].round().clamp(0.0, 255.0) as u8;
                row_slice[doff + 1] = acc[1].round().clamp(0.0, 255.0) as u8;
                row_slice[doff + 2] = acc[2].round().clamp(0.0, 255.0) as u8;
                row_slice[doff + 3] = acc[3].round().clamp(0.0, 255.0) as u8;
            }
        });

    RgbaImage::from_raw(out_w, out_h, dst).expect("resampled image dimensions match buffer")
}

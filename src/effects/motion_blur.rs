//! Directional and radial camera motion blur driven by camera pan/zoom velocity.

use image::RgbaImage;
use rayon::prelude::*;

/// Apply 5-tap directional/zoom camera motion blur when the camera moves rapidly.
/// `vel_norm` is normalized pan delta per frame; `zoom_delta` is relative zoom delta per frame.
pub(crate) fn apply_camera_motion_blur(
    img: &mut RgbaImage,
    vel_norm: [f64; 2],
    zoom_delta: f64,
    strength: f32,
) {
    if strength <= 1e-4 {
        return;
    }
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return;
    }
    let pan_px_x = vel_norm[0] * w as f64 * strength as f64 * 1.6;
    let pan_px_y = vel_norm[1] * h as f64 * strength as f64 * 1.6;
    let radial = zoom_delta * strength as f64 * 2.2;
    let max_disp = pan_px_x.hypot(pan_px_y) + radial.abs() * (w.max(h) as f64 * 0.5);
    if max_disp < 1.2 {
        return;
    }

    let src = img.clone();
    let raw_src = src.as_raw();
    let sw = w as usize;
    let sh = h as usize;
    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let stride = sw * 4;

    img.as_mut()
        .par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let cy = y as f64 - hh;
            for x in 0..sw {
                let cx = x as f64 - hw;
                let vx = (pan_px_x + cx * radial).clamp(-28.0, 28.0);
                let vy = (pan_px_y + cy * radial).clamp(-28.0, 28.0);

                let mut acc = [0.0_f64; 4];
                for tap in -2_i32..=2 {
                    let frac = tap as f64 * 0.25;
                    let sx = (x as f64 - vx * frac).round().clamp(0.0, (sw - 1) as f64) as usize;
                    let sy = (y as f64 - vy * frac).round().clamp(0.0, (sh - 1) as f64) as usize;
                    let off = (sy * sw + sx) * 4;
                    acc[0] += raw_src[off] as f64;
                    acc[1] += raw_src[off + 1] as f64;
                    acc[2] += raw_src[off + 2] as f64;
                    acc[3] += raw_src[off + 3] as f64;
                }
                let off = x * 4;
                row[off] = (acc[0] * 0.2).round().clamp(0.0, 255.0) as u8;
                row[off + 1] = (acc[1] * 0.2).round().clamp(0.0, 255.0) as u8;
                row[off + 2] = (acc[2] * 0.2).round().clamp(0.0, 255.0) as u8;
                row[off + 3] = (acc[3] * 0.2).round().clamp(0.0, 255.0) as u8;
            }
        });
}

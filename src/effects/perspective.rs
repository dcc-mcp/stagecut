//! 2.5D perspective homography tilt for framed recordings.

use image::RgbaImage;
use rayon::prelude::*;

/// Apply a subtle 2.5D perspective tilt around the canvas center, keeping
/// transparent pixels outside the warped quad so the studio backdrop shows behind it.
pub(crate) fn apply_perspective_tilt(
    content: &RgbaImage,
    tilt_x_deg: f64,
    tilt_y_deg: f64,
    perspective_px: f64,
) -> RgbaImage {
    if tilt_x_deg.abs() < 0.05 && tilt_y_deg.abs() < 0.05 {
        return content.clone();
    }
    let (w, h) = content.dimensions();
    if w < 4 || h < 4 {
        return content.clone();
    }

    let rx = tilt_x_deg.clamp(-15.0, 15.0).to_radians();
    let ry = tilt_y_deg.clamp(-15.0, 15.0).to_radians();
    let d = perspective_px.clamp(300.0, 10000.0);

    // Rotation R = Rx(rx) * Ry(ry)
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();

    // Forward 3D plane point (u, v, 0) rotated and projected:
    // X = cy*u + sy*sx*v? Standard Ry then Rx:
    // x' = cy*u + sy*0 -> wait: P_rot = Rx * Ry * [u, v, 0]^T
    // Ry * [u, v, 0] = [cy*u, v, -sy*u]
    // Rx * [cy*u, v, -sy*u] = [cy*u, cx*v + sx*sy*u, sx*v - cx*sy*u]
    let r00 = cy;
    let r01 = 0.0;
    let r10 = sx * sy;
    let r11 = cx;
    let r20 = -cx * sy;
    let r21 = sx;

    // Slight scale-down (0.94) when tilted so rotated corners never clip outside the region.
    let tilt_mag = (tilt_x_deg.abs() + tilt_y_deg.abs()).min(30.0) / 30.0;
    let s = 1.0 - 0.06 * tilt_mag;

    // Forward homography mapping source offset (u, v) -> dest offset (dx, dy):
    // dx = d * (r00*s*u + r01*s*v) / (d + r20*s*u + r21*s*v)
    // dy = d * (r10*s*u + r11*s*v) / (d + r20*s*u + r21*s*v)
    // In homogeneous 3x3 matrix M:
    let m = [
        [d * r00 * s, d * r01 * s, 0.0],
        [d * r10 * s, d * r11 * s, 0.0],
        [r20 * s, r21 * s, d],
    ];
    let Some(inv) = invert_3x3(m) else {
        return content.clone();
    };

    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let src_raw = content.as_raw();
    let sw = w as usize;
    let mut dst = vec![0u8; sw * (h as usize) * 4];
    let stride = sw * 4;

    dst.par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(oy, row)| {
            let dy = oy as f64 + 0.5 - hh;
            for ox in 0..sw {
                let dx = ox as f64 + 0.5 - hw;
                let w_h = inv[2][0] * dx + inv[2][1] * dy + inv[2][2];
                if w_h.abs() < 1e-9 {
                    continue;
                }
                let su = (inv[0][0] * dx + inv[0][1] * dy + inv[0][2]) / w_h + hw - 0.5;
                let sv = (inv[1][0] * dx + inv[1][1] * dy + inv[1][2]) / w_h + hh - 0.5;

                // Soft 1.2px edge anti-aliasing around the projected quad boundary.
                let edge_dist = su
                    .min(sv)
                    .min((w as f64 - 1.0) - su)
                    .min((h as f64 - 1.0) - sv);
                if edge_dist <= -1.0 {
                    continue;
                }
                let cov = (edge_dist + 1.0).clamp(0.0, 1.0);
                let cx0 = su.clamp(0.0, (w - 1) as f64);
                let cy0 = sv.clamp(0.0, (h - 1) as f64);
                let px = sample_bilinear_rgba(src_raw, w, h, cx0, cy0);
                let off = ox * 4;
                row[off] = px[0];
                row[off + 1] = px[1];
                row[off + 2] = px[2];
                row[off + 3] = ((px[3] as f64) * cov).round().clamp(0.0, 255.0) as u8;
            }
        });

    RgbaImage::from_raw(w, h, dst).expect("perspective warp buffer matches dimensions")
}

#[inline]
fn sample_bilinear_rgba(raw: &[u8], w: u32, h: u32, x: f64, y: f64) -> [u8; 4] {
    let x0 = (x.floor() as u32).min(w - 1);
    let y0 = (y.floor() as u32).min(h - 1);
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let sw = w as usize;
    let idx = |px: u32, py: u32| (py as usize * sw + px as usize) * 4;
    let i00 = idx(x0, y0);
    let i10 = idx(x1, y0);
    let i01 = idx(x0, y1);
    let i11 = idx(x1, y1);
    let mut out = [0u8; 4];
    for c in 0..4 {
        let top = raw[i00 + c] as f64 * (1.0 - fx) + raw[i10 + c] as f64 * fx;
        let bot = raw[i01 + c] as f64 * (1.0 - fx) + raw[i11 + c] as f64 * fx;
        out[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn invert_3x3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
    let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);
    let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
    let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];

    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    Some([
        [c00 * inv_det, c10 * inv_det, c20 * inv_det],
        [c01 * inv_det, c11 * inv_det, c21 * inv_det],
        [c02 * inv_det, c12 * inv_det, c22 * inv_det],
    ])
}

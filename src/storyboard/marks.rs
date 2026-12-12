use crate::screenplay::Rect;
use anyhow::{ensure, Result};
use image::RgbaImage;

/// Connected strokes, including diagonal pen tracks. Ambiguous targets need
/// a separate reference, a distinct pen color, or an explicit rectangle.
pub(super) fn locate(img: &RgbaImage, color: Option<[u8; 3]>, arrow: bool) -> Result<Rect> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut ink: Vec<_> = img
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0;
            a > 140
                && match color {
                    Some(rgb) => rgb.iter().zip([r, g, b]).all(|(&c, v)| c.abs_diff(v) < 42),
                    None => r >= 190 && g < 84 && b < 96,
                }
        })
        .collect();
    let mut found = Vec::new();
    for start in 0..ink.len() {
        if !ink[start] {
            continue;
        }
        let mut points = vec![(start % w, start / w)];
        ink[start] = false;
        let mut i = 0;
        while i < points.len() {
            let (x, y) = points[i];
            i += 1;
            for row in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if std::mem::take(&mut ink[row * w + col]) {
                        points.push((col, row))
                    }
                }
            }
        }
        if points.len() < 24 {
            continue;
        }
        let (left, top, right, bottom) =
            points.iter().fold((w, h, 0, 0), |(l, t, r, b), &(x, y)| {
                (l.min(x), t.min(y), r.max(x), b.max(y))
            });
        let (rw, rh) = (right - left + 1, bottom - top + 1);
        if rw.max(rh) < 20 || rw.min(rh) < 5 {
            continue;
        }
        let band = (rw.min(rh) / 6).max(2);
        let edge_count = points
            .iter()
            .filter(|&&(x, y)| (x - left).min(right - x).min(y - top).min(bottom - y) < band)
            .count();
        let is_box = edge_count * 10 >= points.len() * 8
            && points.len() >= 2 * (rw + rh) - 4
            && [left, right].into_iter().all(|x| {
                points
                    .iter()
                    .filter(|(px, _)| px.abs_diff(x) < band)
                    .count()
                    >= rh / 2
            })
            && [top, bottom].into_iter().all(|y| {
                points
                    .iter()
                    .filter(|(_, py)| py.abs_diff(y) < band)
                    .count()
                    >= rw / 2
            });
        if is_box && !arrow {
            found.push(Rect {
                x: left as f64,
                y: top as f64,
                width: rw as f64,
                height: rh as f64,
            });
        } else if arrow && !is_box {
            let Some((x, y)) = tip(&points) else { continue };
            // Reference coordinates describe pixel edges. Clip symmetrically
            // around the tip pixel center, even in the first or last column.
            let dx = 22.min(x).min(w - 1 - x);
            let dy = 16.min(y).min(h - 1 - y);
            found.push(Rect {
                x: (x - dx) as f64,
                y: (y - dy) as f64,
                width: (2 * dx + 1) as f64,
                height: (2 * dy + 1) as f64,
            });
        }
    }
    ensure!(
        found.len() == 1,
        "expected one clear mark, found {}. Specify a pen color or a target rect",
        found.len()
    );
    Ok(found[0])
}

/// Project onto the stroke axis. The arrowhead is wider than the shaft.
/// A plain line has no directional evidence and must not produce a target.
fn tip(points: &[(usize, usize)]) -> Option<(usize, usize)> {
    let n = points.len() as f64;
    let cx = points.iter().map(|p| p.0 as f64).sum::<f64>() / n;
    let cy = points.iter().map(|p| p.1 as f64).sum::<f64>() / n;
    let (xx, xy, yy) = points.iter().fold((0., 0., 0.), |(xx, xy, yy), &(x, y)| {
        let (a, b) = (x as f64 - cx, y as f64 - cy);
        (xx + a * a, xy + a * b, yy + b * b)
    });
    let (sin, cos) = (0.5 * (2.0 * xy).atan2(xx - yy)).sin_cos();
    let along = |(x, y): (usize, usize)| (x as f64 - cx) * cos + (y as f64 - cy) * sin;
    let mut lo = points[0];
    let mut hi = points[0];
    for &p in points {
        if along(p) < along(lo) {
            lo = p
        }
        if along(p) > along(hi) {
            hi = p
        }
    }
    let len = along(hi) - along(lo);
    let mut widths = [0f64; 2];
    for &p in points {
        let q = (along(p) - along(lo)) / len;
        if !(0.4..=0.6).contains(&q) {
            let across = ((p.1 as f64 - cy) * cos - (p.0 as f64 - cx) * sin).abs();
            let i = usize::from(q > 0.5);
            widths[i] = widths[i].max(across);
        }
    }
    let wide = widths[0].max(widths[1]);
    if wide < 3.0 || wide < 1.65 * widths[0].min(widths[1]) || wide > len * 0.4 {
        return None;
    }
    Some(if widths[0] > widths[1] { lo } else { hi })
}

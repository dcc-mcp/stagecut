//! Presentation of verified input and text callouts.

use super::{
    blend_pixel, cursor_pixels, draw_text_centered_y, measure_text_width, paint_region,
    rounded_rect_path, INPUT_BADGE_DURATION_MS,
};
use crate::model::{CompiledStory, MappedInputEvent};
use image::RgbaImage;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Keep the fingertip fixed. The knuckle bends and the palm moves toward the
/// contact point on each press, including both pulses of a double-click.
pub(super) fn pointing_hand(pressure: f32) -> RgbaImage {
    let mut pm = Pixmap::new(256, 256).unwrap();
    let mut path = PathBuilder::new();
    let y = -23.0 * pressure;
    let bend = 11.0 * pressure;
    path.move_to(72.0, 132.0 + y);
    path.line_to(72.0 + bend, 72.0 + y);
    path.line_to(72.0, 42.0);
    path.cubic_to(72.0, 16.0, 110.0, 16.0, 110.0, 42.0);
    path.line_to(110.0 + bend, 72.0 + y);
    path.line_to(110.0, 96.0 + y);
    path.cubic_to(110.0, 72.0 + y, 146.0, 72.0 + y, 146.0, 98.0 + y);
    path.cubic_to(152.0, 82.0 + y, 180.0, 86.0 + y, 181.0, 110.0 + y);
    path.cubic_to(196.0, 99.0 + y, 216.0, 111.0 + y, 215.0, 132.0 + y);
    path.line_to(212.0, 164.0 + y);
    path.cubic_to(210.0, 191.0 + y, 189.0, 203.0 + y, 189.0, 226.0 + y);
    path.line_to(98.0, 226.0 + y);
    path.cubic_to(92.0, 205.0 + y, 69.0, 192.0 + y, 55.0, 171.0 + y);
    path.line_to(28.0, 132.0 + y);
    path.cubic_to(15.0, 112.0 + y, 39.0, 95.0 + y, 56.0, 115.0 + y);
    path.close();
    let outline = path.finish().unwrap();
    let mut ink = Paint::default();
    ink.set_color_rgba8(16, 37, 68, 255);
    let mut fill = Paint::default();
    fill.set_color_rgba8(255, 254, 248, 255);
    let stroke = Stroke {
        width: 10.0,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    };
    pm.fill_path(
        &outline,
        &fill,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    pm.stroke_path(&outline, &ink, &stroke, Transform::identity(), None);
    let mut folds = PathBuilder::new();
    for (x, top) in [(110.0, 96.0), (146.0, 98.0), (181.0, 110.0)] {
        folds.move_to(x, top + y);
        folds.line_to(x, top + y + 20.0);
    }
    pm.stroke_path(
        &folds.finish().unwrap(),
        &ink,
        &Stroke {
            width: 7.0,
            ..stroke
        },
        Transform::identity(),
        None,
    );
    cursor_pixels(&pm)
}

pub(super) fn marker(
    img: &mut RgbaImage,
    rect: [f64; 4],
    bounds: [f32; 4],
    sweep: f64,
    opacity: f64,
) {
    let [x, y, w, h] = rect;
    let [l, t, r, b] = bounds;
    let x0 = x.max(l as f64) as u32;
    let x1 = (x + w * sweep).min(r as f64).ceil() as u32;
    let y0 = y.max(t as f64) as u32;
    let y1 = (y + h).min(b as f64).ceil() as u32;
    for row in y0..y1 {
        let underline = row as f64 >= y + h - (h * 0.1).clamp(2.0, 5.0);
        for col in x0..x1 {
            blend_pixel(
                img,
                col,
                row,
                255,
                203,
                70,
                opacity * if underline { 0.98 } else { 0.33 },
            );
        }
    }
}

pub(super) fn badge_end(ev: &MappedInputEvent) -> f64 {
    ev.release_ms
        .map_or(ev.second_at_ms.unwrap_or(ev.start_ms) + INPUT_BADGE_DURATION_MS, |end| end + 320.0)
}

pub(super) fn keycaps(img: &mut RgbaImage, story: &CompiledStory, now: f64, y: f32, scale: f32) {
    let mut keys: Vec<(&str, f64, f64)> = Vec::new();
    for ev in story.input_events.iter().rev() {
        let start = ev.start_ms;
        let end = badge_end(ev);
        if start > now || end <= now {
            continue;
        }
        let remaining = ((end - now) / 160.0).min(1.0);
        let down = match ev.second_at_ms {
            Some(second) if now < second => start + ((second-start)*0.4).min(110.),
            Some(second) => second + 140.,
            None => ev.release_ms.unwrap_or(start + 160.0),
        };
        let press = if story.reduced_motion {
            0.0
        } else {
            let fade = ev.second_at_ms.map_or(100.,|second| ((second-start)*0.4).clamp(1.,100.));
            ((down + fade - now) / fade).clamp(0.0, 1.0)
        };
        for key in ev.keys.iter().rev() {
            if let Some(old) = keys.iter_mut().find(|k| k.0 == key) {
                old.1 = old.1.max(remaining);
                old.2 = old.2.max(press);
            } else if keys.len() < 8 {
                keys.push((key, remaining, press));
            }
        }
    }
    keys.reverse();
    // Keep shared modifiers in front when an overlapping key is added.
    keys.sort_by_key(|(key,_,_)| !matches!(*key, "Ctrl" | "Shift" | "Alt" | "Super" | "⌃" | "⇧" | "⌥" | "⌘"));
    let font_size = 19.0 * scale;
    let width = |key: &str| (measure_text_width(key, font_size) + 22.0 * scale).max(38.0 * scale);
    let gap = 6.0 * scale;
    let total = keys.iter().map(|k| width(k.0) + gap).sum::<f32>() - gap;
    if total <= 0.0 {
        return;
    }
    let fit = ((img.width() as f32 - 8.0).max(1.0) / total).min(1.0);
    let mut x = (img.width() as f32 - total * fit) * 0.5;
    for (key, alpha, press) in keys {
        let w = width(key) * fit;
        let h = 36.0 * scale * fit;
        let z = 4.0 * scale * fit;
        let top = y + z * press as f32;
        let [r, g, b] = story.accent_rgb;
        let face = if press > 0.5 {
            [255, 203, 70]
        } else {
            [255, 254, 248]
        };
        paint_region(img, [x, y, w, h + z], |pm, offset| {
            for (ty, hue) in [(y + z, [r, g, b]), (top, face)] {
                let Some(path) = rounded_rect_path(x, ty, w, h, 7.0 * scale * fit) else {
                    continue;
                };
                let mut paint = Paint::default();
                paint.set_color_rgba8(hue[0], hue[1], hue[2], (alpha * 255.0) as u8);
                pm.fill_path(&path, &paint, FillRule::Winding, offset, None);
            }
        });
        let size = font_size * fit;
        draw_text_centered_y(
            img,
            key,
            x + (w - measure_text_width(key, size)) * 0.5,
            top + h * 0.5,
            size,
            [16, 37, 68],
            alpha,
        );
        x += w + gap * fit;
    }
}

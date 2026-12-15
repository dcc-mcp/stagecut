//! Compact, time-bound parameter readbacks. Values are literal strings.
//! Colors follow the pinned Artwork dark surface and type tokens.
use anyhow::{ensure, Result};
use image::RgbaImage;
use tiny_skia::{FillRule, Paint, Rect};

use crate::compositor::{paint_region, rounded_rect_path};
use crate::fonts::FontChain;
use crate::screenplay::{CardSpec, ReadoutRow, WatermarkPosition};

pub(crate) fn validate(card: &CardSpec) -> Result<()> {
    if let CardSpec::Readout { title, rows, .. } = card {
        let line = |s: &str| !s.trim().is_empty() && !s.chars().any(char::is_control);
        ensure!(
            line(title)
                && (1..=6).contains(&rows.len())
                && rows.iter().all(|r| line(&r.label) && line(&r.value)),
            "readout requires a title and 1–6 single-line labels and values"
        );
    }
    Ok(())
}

pub(super) fn draw(
    img: &mut RgbaImage,
    fonts: &FontChain,
    title: &str,
    rows: &[ReadoutRow],
    position: WatermarkPosition,
    accent: [u8; 3],
    opacity: f64,
) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let scale = w.min(h) / 720.;
    let margin = 28. * scale;
    let pad = 20. * scale;
    let gap = 24. * scale;
    let title_size = 18. * scale;
    let size = 20. * scale;
    let mut label_w = 0f32;
    let mut value_w = 0f32;
    for row in rows {
        label_w = label_w.max(fonts.measure_text_width(&row.label, size));
        value_w = value_w.max(fonts.measure_text_width(&row.value, size));
    }
    let width = (2. * pad
        + (label_w + gap + value_w).max(fonts.measure_text_width(title, title_size)))
    .max(246. * scale)
    .min((w - 2. * margin).min(490. * scale));
    let height = (64. + 34. * rows.len() as f32) * scale;
    let x = match position {
        WatermarkPosition::TopLeft | WatermarkPosition::BottomLeft => margin,
        _ => w - width - margin,
    };
    let y = match position {
        WatermarkPosition::TopLeft | WatermarkPosition::TopRight => 56. * scale,
        _ => h - height - if h > w { h * 0.3 } else { 96. * scale },
    };
    paint_region(img, [x, y, width, height], |pm, offset| {
        let mut p = Paint::default();
        p.set_color_rgba8(13, 23, 40, (239. * opacity) as u8);
        if let Some(body) = rounded_rect_path(x, y, width, height, 12. * scale) {
            pm.fill_path(&body, &p, FillRule::Winding, offset, None);
        }
        p.set_color_rgba8(accent[0], accent[1], accent[2], (255. * opacity) as u8);
        if let Some(line) = Rect::from_xywh(
            x + pad,
            y + 45. * scale,
            width - 2. * pad,
            (1.5 * scale).max(1.),
        ) {
            pm.fill_rect(line, &p, offset, None);
        }
    });
    let inside = width - 2. * pad;
    let heading = fonts.fit_text_width(title, title_size, inside);
    fonts.draw_text_centered_y(
        img,
        &heading,
        x + pad,
        y + 24. * scale,
        title_size,
        [241, 247, 252],
        opacity,
    );
    let value_space = value_w
        .min((inside - gap) * 0.62)
        .max((inside - gap - label_w).min(value_w));
    for (i, row) in rows.iter().enumerate() {
        let cy = y + (69. + 34. * i as f32) * scale;
        let name = fonts.fit_text_width(&row.label, size, inside - gap - value_space);
        fonts.draw_text_centered_y(img, &name, x + pad, cy, size, [178, 196, 217], opacity);
        let actual = fonts.measure_text_width(&row.value, size);
        let value_size = size * (value_space / actual.max(1.)).min(1.);
        let right = x + width - pad - fonts.measure_text_width(&row.value, value_size);
        fonts.draw_text_centered_y(
            img,
            &row.value,
            right,
            cy,
            value_size,
            [241, 247, 252],
            opacity,
        );
    }
}

//! Native Rust motion graphics cards: TitleCard, OutroCard, LowerThird, VlogStamp, CodeCard, DiffCard.

pub(crate) mod readout;

use std::path::Path;

use image::{imageops, RgbaImage};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::backdrop::desktop_backdrop;
use crate::compositor::rounded_rect_path;
use crate::fonts::FontChain;
use crate::motion::{ease_out_expo, smootherstep};
use crate::screenplay::{CardSpec, DesktopPreset, WatermarkPosition};

/// Render a standalone full-frame native card scene (or overlay card at `local_ms`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_card_scene(
    card: &CardSpec,
    width: u32,
    height: u32,
    local_ms: f64,
    duration_ms: f64,
    accent: [u8; 3],
    backdrop_preset: DesktopPreset,
    root: &Path,
    fonts: &FontChain,
) -> RgbaImage {
    let mut canvas = desktop_backdrop(backdrop_preset, width, height);
    // Subtle dark vignette veil over Studio wallpaper so typography pops cleanly
    for px in canvas.pixels_mut() {
        px.0[0] = (px.0[0] as f32 * 0.48) as u8;
        px.0[1] = (px.0[1] as f32 * 0.48) as u8;
        px.0[2] = (px.0[2] as f32 * 0.52) as u8;
    }
    draw_card_overlay(
        &mut canvas,
        card,
        local_ms,
        duration_ms,
        accent,
        root,
        fonts,
        true,
    );
    canvas
}

/// Draw any `CardSpec` onto an existing frame (used both for full-card scenes and timed overlays).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_card_overlay(
    img: &mut RgbaImage,
    card: &CardSpec,
    local_ms: f64,
    duration_ms: f64,
    accent: [u8; 3],
    root: &Path,
    fonts: &FontChain,
    is_full_scene: bool,
) {
    let dur = duration_ms.max(1.0);
    let enter = smootherstep((local_ms / 380.0).clamp(0.0, 1.0));
    let exit = if is_full_scene {
        1.0
    } else {
        smootherstep(((dur - local_ms) / 260.0).clamp(0.0, 1.0))
    };
    let opacity = enter.min(exit);
    if opacity <= 0.005 {
        return;
    }

    let (w, h) = img.dimensions();
    let scale = (w.min(h) as f32 / 720.0).clamp(0.5, 2.2);

    match card {
        CardSpec::Readout { title, rows, position } => {
            readout::draw(img, fonts, title, rows, *position, accent, opacity);
        }
        CardSpec::TitleCard {
            title,
            subtitle,
            eyebrow,
            logo,
        } => {
            let ease = ease_out_expo((local_ms / 440.0).clamp(0.0, 1.0)) as f32;
            let cy = h as f32 * 0.5 + (1.0 - ease) * 20.0 * scale;
            let cx = w as f32 * 0.5;
            let mut cur_y = cy - if subtitle.is_some() { 34.0 * scale } else { 10.0 * scale };

            if let Some(logo_rel) = logo {
                let logo_path = root.join(logo_rel);
                if let Ok(dyn_img) = image::open(&logo_path) {
                    let rgba = dyn_img.into_rgba8();
                    let lh = (64.0 * scale).round() as u32;
                    let lw = ((rgba.width() as f32 / rgba.height().max(1) as f32) * lh as f32)
                        .round()
                        .max(1.0) as u32;
                    let resized =
                        imageops::resize(&rgba, lw, lh, imageops::FilterType::Lanczos3);
                    let lx = (cx - lw as f32 * 0.5).round() as i32;
                    let ly = (cur_y - lh as f32 - 22.0 * scale).round() as i32;
                    blend_rgba_at(img, &resized, lx, ly, opacity);
                }
            }

            if let Some(eb) = eyebrow.as_deref().filter(|s| !s.trim().is_empty()) {
                let fs = (15.0 * scale).clamp(11.0, 24.0);
                let pw = fonts.measure_text_width(eb, fs) + 28.0 * scale;
                let ph = 30.0 * scale;
                let px = cx - pw * 0.5;
                let py = cur_y - ph - 20.0 * scale;
                draw_glass_pill(img, px, py, pw, ph, accent, 0.28 * opacity, accent, opacity);
                let tw = fonts.measure_text_width(eb, fs);
                fonts.draw_text_centered_y(
                    img,
                    eb,
                    cx - tw * 0.5,
                    py + ph * 0.5,
                    fs,
                    [235, 244, 255],
                    opacity,
                );
            }

            let title_fs = (46.0 * scale).clamp(22.0, 74.0);
            let max_tw = w as f32 * 0.84;
            let title_lines = crate::compositor::wrap_text_balanced(title, title_fs, max_tw);
            let line_h = title_fs * 1.24;
            for line in &title_lines {
                let tw = fonts.measure_text_width(line, title_fs);
                fonts.draw_text_centered_y(
                    img,
                    line,
                    cx - tw * 0.5,
                    cur_y,
                    title_fs,
                    [255, 255, 255],
                    opacity,
                );
                cur_y += line_h;
            }

            if let Some(sub) = subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
                cur_y += 8.0 * scale;
                let sub_fs = (21.0 * scale).clamp(13.0, 34.0);
                let sub_lines = crate::compositor::wrap_text_balanced(sub, sub_fs, w as f32 * 0.78);
                for line in &sub_lines {
                    let sw = fonts.measure_text_width(line, sub_fs);
                    fonts.draw_text_centered_y(
                        img,
                        line,
                        cx - sw * 0.5,
                        cur_y,
                        sub_fs,
                        [200, 214, 232],
                        opacity * 0.92,
                    );
                    cur_y += sub_fs * 1.32;
                }
            }
        }
        CardSpec::OutroCard { headline, cta, logo } => {
            let ease = ease_out_expo((local_ms / 420.0).clamp(0.0, 1.0)) as f32;
            let cy = h as f32 * 0.48 + (1.0 - ease) * 16.0 * scale;
            let cx = w as f32 * 0.5;
            if let Some(logo_rel) = logo {
                let logo_path = root.join(logo_rel);
                if let Ok(dyn_img) = image::open(&logo_path) {
                    let rgba = dyn_img.into_rgba8();
                    let lh = (56.0 * scale).round() as u32;
                    let lw = ((rgba.width() as f32 / rgba.height().max(1) as f32) * lh as f32)
                        .round()
                        .max(1.0) as u32;
                    let resized =
                        imageops::resize(&rgba, lw, lh, imageops::FilterType::Lanczos3);
                    let lx = (cx - lw as f32 * 0.5).round() as i32;
                    let ly = (cy - lh as f32 - 36.0 * scale).round() as i32;
                    blend_rgba_at(img, &resized, lx, ly, opacity);
                }
            }
            let h_fs = (38.0 * scale).clamp(20.0, 62.0);
            let lines = crate::compositor::wrap_text_balanced(headline, h_fs, w as f32 * 0.84);
            let mut y = cy;
            for line in &lines {
                let lw = fonts.measure_text_width(line, h_fs);
                fonts.draw_text_centered_y(
                    img,
                    line,
                    cx - lw * 0.5,
                    y,
                    h_fs,
                    [255, 255, 255],
                    opacity,
                );
                y += h_fs * 1.25;
            }
            if let Some(cta_text) = cta.as_deref().filter(|s| !s.trim().is_empty()) {
                let cta_fs = (19.0 * scale).clamp(13.0, 30.0);
                let pw = (fonts.measure_text_width(cta_text, cta_fs) + 38.0 * scale)
                    .min(w as f32 * 0.86);
                let ph = 42.0 * scale;
                let px = cx - pw * 0.5;
                let py = y + 18.0 * scale;
                draw_glass_pill(img, px, py, pw, ph, accent, 0.90 * opacity, [255, 255, 255], opacity);
                let fitted = fonts.fit_text_width(cta_text, cta_fs, pw - 24.0 * scale);
                let tw = fonts.measure_text_width(&fitted, cta_fs);
                fonts.draw_text_centered_y(
                    img,
                    &fitted,
                    cx - tw * 0.5,
                    py + ph * 0.5,
                    cta_fs,
                    [255, 255, 255],
                    opacity,
                );
            }
        }
        CardSpec::LowerThird { title, subtitle } => {
            let slide = (1.0 - enter as f32) * 44.0 * scale;
            let margin = 28.0 * scale;
            let t_fs = (20.0 * scale).clamp(14.0, 30.0);
            let s_fs = (14.5 * scale).clamp(11.0, 22.0);
            let tw = fonts.measure_text_width(title, t_fs);
            let sw = subtitle
                .as_deref()
                .map(|s| fonts.measure_text_width(s, s_fs))
                .unwrap_or(0.0);
            let pad_x = 18.0 * scale;
            let accent_w = 5.0 * scale;
            let box_w = (tw.max(sw) + pad_x * 2.0 + accent_w + 10.0 * scale).min(w as f32 * 0.72);
            let box_h = if subtitle.is_some() {
                64.0 * scale
            } else {
                44.0 * scale
            };
            let is_portrait = h > w;
            let bx = margin - slide;
            let by = if is_portrait {
                h as f32 * 0.72 - box_h
            } else {
                h as f32 - margin - box_h - 46.0 * scale
            };
            draw_card_box(img, bx, by, box_w, box_h, accent, opacity, scale);
            let tx = bx + accent_w + pad_x;
            let title_y = if subtitle.is_some() {
                by + box_h * 0.36
            } else {
                by + box_h * 0.5
            };
            let fitted_t = fonts.fit_text_width(title, t_fs, box_w - accent_w - pad_x * 1.5);
            fonts.draw_text_centered_y(img, &fitted_t, tx, title_y, t_fs, [255, 255, 255], opacity);
            if let Some(sub) = subtitle {
                let fitted_s = fonts.fit_text_width(sub, s_fs, box_w - accent_w - pad_x * 1.5);
                fonts.draw_text_centered_y(
                    img,
                    &fitted_s,
                    tx,
                    by + box_h * 0.69,
                    s_fs,
                    [196, 210, 228],
                    opacity * 0.92,
                );
            }
        }
        CardSpec::VlogStamp {
            location,
            date,
            rec_badge,
            position,
        } => {
            let margin = 24.0 * scale;
            let is_portrait = h > w;
            let loc_fs = (17.0 * scale).clamp(12.0, 26.0);
            let date_fs = (13.0 * scale).clamp(10.0, 20.0);
            let label = if *rec_badge {
                format!("● REC  {location}")
            } else {
                format!("📍 {location}")
            };
            let lw = fonts.measure_text_width(&label, loc_fs);
            let dw = date
                .as_deref()
                .map(|d| fonts.measure_text_width(d, date_fs))
                .unwrap_or(0.0);
            let pad_x = 16.0 * scale;
            let bw = (lw.max(dw) + pad_x * 2.0).min(w as f32 * 0.78);
            let bh = if date.is_some() {
                54.0 * scale
            } else {
                36.0 * scale
            };
            let safe_top = if is_portrait { h as f32 * 0.08 } else { margin };
            let safe_bottom = if is_portrait { h as f32 * 0.24 } else { margin };
            let (bx, by) = match position {
                WatermarkPosition::TopLeft => (margin, safe_top),
                WatermarkPosition::TopRight => ((w as f32 - margin - bw).max(8.0), safe_top),
                WatermarkPosition::BottomLeft => (margin, (h as f32 - safe_bottom - bh).max(8.0)),
                WatermarkPosition::BottomRight => (
                    (w as f32 - margin - bw).max(8.0),
                    (h as f32 - safe_bottom - bh).max(8.0),
                ),
            };
            draw_glass_pill(img, bx, by, bw, bh, [14, 17, 23], 0.76 * opacity, [255, 255, 255], opacity * 0.3);
            let cy = if date.is_some() {
                by + bh * 0.37
            } else {
                by + bh * 0.5
            };
            let fitted_l = fonts.fit_text_width(&label, loc_fs, bw - pad_x * 1.5);
            fonts.draw_text_centered_y(img, &fitted_l, bx + pad_x, cy, loc_fs, [255, 255, 255], opacity);
            if let Some(d) = date {
                let fitted_d = fonts.fit_text_width(d, date_fs, bw - pad_x * 1.5);
                fonts.draw_text_centered_y(
                    img,
                    &fitted_d,
                    bx + pad_x,
                    by + bh * 0.70,
                    date_fs,
                    [198, 212, 230],
                    opacity * 0.9,
                );
            }
        }
        CardSpec::CodeCard {
            title,
            code,
            highlight_lines,
            reveal_ms,
        } => {
            draw_code_or_diff_card(
                img,
                title.as_deref(),
                code,
                highlight_lines,
                *reveal_ms,
                local_ms,
                accent,
                opacity,
                scale,
                false,
            );
        }
        CardSpec::DiffCard {
            title,
            diff,
            reveal_ms,
        } => {
            draw_code_or_diff_card(
                img,
                title.as_deref(),
                diff,
                &[],
                *reveal_ms,
                local_ms,
                accent,
                opacity,
                scale,
                true,
            );
        }
        CardSpec::AnimatedLabel {
            text,
            eyebrow,
            position,
        } => {
            draw_animated_label(
                img,
                fonts,
                text,
                eyebrow.as_deref(),
                *position,
                local_ms,
                accent,
                opacity,
                scale,
            );
        }
        CardSpec::ShapeReveal {
            title,
            subtitle,
            position,
        } => {
            draw_shape_reveal(
                img,
                fonts,
                title,
                subtitle.as_deref(),
                *position,
                local_ms,
                accent,
                opacity,
                scale,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_animated_label(
    img: &mut RgbaImage,
    fonts: &FontChain,
    text: &str,
    eyebrow: Option<&str>,
    position: WatermarkPosition,
    local_ms: f64,
    accent: [u8; 3],
    opacity: f64,
    scale: f32,
) {
    let (w, h) = img.dimensions();
    let w_f = w as f32;
    let h_f = h as f32;
    let ease = ease_out_expo((local_ms / 340.0).clamp(0.0, 1.0)) as f32;
    let margin = 24.0 * scale;
    let text_fs = (15.5 * scale).clamp(11.0, 26.0);
    let eb_fs = (11.5 * scale).clamp(9.0, 18.0);
    let has_eb = eyebrow.is_some_and(|s| !s.trim().is_empty());
    let tw = fonts.measure_text_width(text, text_fs);
    let ebw = eyebrow
        .filter(|s| !s.trim().is_empty())
        .map(|s| fonts.measure_text_width(s, eb_fs))
        .unwrap_or(0.0);
    let dot_w = 18.0 * scale;
    let pad_x = 16.0 * scale;
    let max_w = (w_f - margin * 2.0).max(80.0);
    let pill_w = (tw.max(ebw) + dot_w + pad_x * 2.0).min(max_w);
    let pill_h = if has_eb { 48.0 * scale } else { 34.0 * scale };
    let is_portrait = h > w;
    let bottom_safe = if is_portrait {
        (h_f * 0.24).max(margin)
    } else {
        margin + 54.0 * scale
    };
    let (base_x, y) = match position {
        WatermarkPosition::TopLeft => (margin, margin),
        WatermarkPosition::TopRight => (w_f - margin - pill_w, margin),
        WatermarkPosition::BottomLeft => (margin, (h_f - bottom_safe - pill_h).max(margin)),
        WatermarkPosition::BottomRight => (
            w_f - margin - pill_w,
            (h_f - bottom_safe - pill_h).max(margin),
        ),
    };
    let slide_dir = match position {
        WatermarkPosition::TopLeft | WatermarkPosition::BottomLeft => -1.0,
        WatermarkPosition::TopRight | WatermarkPosition::BottomRight => 1.0,
    };
    let x = (base_x + (1.0 - ease) * 28.0 * scale * slide_dir).clamp(8.0, (w_f - pill_w - 8.0).max(8.0));

    draw_glass_pill(img, x, y, pill_w, pill_h, [15, 20, 30], 0.86 * opacity, accent, opacity);

    // Accent indicator dot
    let dot_r = (4.0 * scale).clamp(2.5, 7.0);
    let dot_cx = x + pad_x + dot_r * 0.5;
    let dot_cy = y + pill_h * 0.5;
    if let Some(mut pm) = Pixmap::new(w, h) {
        if let Some(circle) = PathBuilder::from_circle(dot_cx, dot_cy, dot_r) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(accent[0], accent[1], accent[2], (245.0 * opacity).round() as u8);
            pm.fill_path(&circle, &p, FillRule::Winding, Transform::identity(), None);
        }
        composite_pm(img, &pm);
    }

    let tx = x + pad_x + dot_w;
    let text_budget = (pill_w - pad_x * 2.0 - dot_w).max(24.0);
    if let Some(eb) = eyebrow.filter(|s| !s.trim().is_empty()) {
        let fitted_eb = fonts.fit_text_width(eb, eb_fs, text_budget);
        fonts.draw_text_centered_y(
            img,
            &fitted_eb,
            tx,
            y + pill_h * 0.31,
            eb_fs,
            [
                ((accent[0] as u16 + 255) / 2) as u8,
                ((accent[1] as u16 + 255) / 2) as u8,
                ((accent[2] as u16 + 255) / 2) as u8,
            ],
            opacity * 0.92,
        );
        let fitted_text = fonts.fit_text_width(text, text_fs, text_budget);
        fonts.draw_text_centered_y(
            img,
            &fitted_text,
            tx,
            y + pill_h * 0.68,
            text_fs,
            [248, 250, 255],
            opacity,
        );
    } else {
        let fitted_text = fonts.fit_text_width(text, text_fs, text_budget);
        fonts.draw_text_centered_y(
            img,
            &fitted_text,
            tx,
            y + pill_h * 0.5,
            text_fs,
            [248, 250, 255],
            opacity,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shape_reveal(
    img: &mut RgbaImage,
    fonts: &FontChain,
    title: &str,
    subtitle: Option<&str>,
    position: WatermarkPosition,
    local_ms: f64,
    accent: [u8; 3],
    opacity: f64,
    scale: f32,
) {
    let (w, h) = img.dimensions();
    let w_f = w as f32;
    let h_f = h as f32;
    let ease = ease_out_expo((local_ms / 420.0).clamp(0.0, 1.0)) as f32;
    let margin = 26.0 * scale;
    let t_fs = (21.0 * scale).clamp(14.0, 34.0);
    let s_fs = (14.0 * scale).clamp(10.5, 22.0);
    let has_sub = subtitle.is_some_and(|s| !s.trim().is_empty());
    let tw = fonts.measure_text_width(title, t_fs);
    let sw = subtitle
        .filter(|s| !s.trim().is_empty())
        .map(|s| fonts.measure_text_width(s, s_fs))
        .unwrap_or(0.0);
    let pad_x = 20.0 * scale;
    let bar_w = 6.0 * scale;
    let max_w = (w_f - margin * 2.0).max(120.0);
    let full_w = (tw.max(sw) + pad_x * 2.0 + bar_w + 10.0 * scale).min(max_w);
    let cur_w = (full_w * ease.max(0.05)).max(bar_w + 4.0);
    let box_h = if has_sub { 68.0 * scale } else { 46.0 * scale };
    let is_portrait = h > w;
    let bottom_safe = if is_portrait {
        (h_f * 0.24).max(margin)
    } else {
        margin + 54.0 * scale
    };
    let (bx, by) = match position {
        WatermarkPosition::TopLeft => (margin, margin),
        WatermarkPosition::TopRight => (w_f - margin - cur_w, margin),
        WatermarkPosition::BottomLeft => (margin, (h_f - bottom_safe - box_h).max(margin)),
        WatermarkPosition::BottomRight => (
            w_f - margin - cur_w,
            (h_f - bottom_safe - box_h).max(margin),
        ),
    };
    draw_card_box(img, bx, by, cur_w, box_h, accent, opacity, scale);

    let text_alpha = ((ease - 0.35) / 0.65).clamp(0.0, 1.0) as f64 * opacity;
    if text_alpha > 0.02 {
        let tx = bx + bar_w + pad_x;
        let budget = (cur_w - bar_w - pad_x * 2.0).max(16.0);
        if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
            let ft = fonts.fit_text_width(title, t_fs, budget);
            let fs = fonts.fit_text_width(sub, s_fs, budget);
            fonts.draw_text_centered_y(
                img,
                &ft,
                tx,
                by + box_h * 0.35,
                t_fs,
                [252, 253, 255],
                text_alpha,
            );
            fonts.draw_text_centered_y(
                img,
                &fs,
                tx,
                by + box_h * 0.70,
                s_fs,
                [198, 210, 228],
                text_alpha * 0.90,
            );
        } else {
            let ft = fonts.fit_text_width(title, t_fs, budget);
            fonts.draw_text_centered_y(
                img,
                &ft,
                tx,
                by + box_h * 0.5,
                t_fs,
                [252, 253, 255],
                text_alpha,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_code_or_diff_card(
    img: &mut RgbaImage,
    title: Option<&str>,
    text: &str,
    highlight_lines: &[usize],
    reveal_ms: Option<u32>,
    local_ms: f64,
    accent: [u8; 3],
    opacity: f64,
    scale: f32,
    is_diff: bool,
) {
    let (w, h) = img.dimensions();
    let mono = FontChain::default_mono();
    let ui = FontChain::default_ui();

    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len().max(1);
    let visible_count = match reveal_ms {
        Some(ms) if ms > 0 => {
            let frac = (local_ms / ms as f64).clamp(0.0, 1.0);
            ((total_lines as f64 * frac).ceil() as usize).clamp(1, total_lines)
        }
        _ => total_lines,
    };

    let card_w = (w as f32 * 0.84).min(980.0 * scale).max(240.0);
    let header_h = 36.0 * scale;
    let code_fs = (15.5 * scale).clamp(11.0, 22.0);
    let line_h = (code_fs * 1.48).round();
    let pad_v = 18.0 * scale;
    let pad_h = 22.0 * scale;
    let max_card_h = h as f32 * 0.82;
    let max_lines = (((max_card_h - header_h - pad_v * 2.0) / line_h).floor() as usize).max(1);
    let shown_lines = total_lines.min(max_lines);
    let card_h = header_h + pad_v * 2.0 + shown_lines as f32 * line_h;
    let cx = (w as f32 - card_w) * 0.5;
    let cy = (h as f32 - card_h) * 0.5;

    // Editor window background
    if let Some(mut pm) = Pixmap::new(w, h) {
        if let Some(shadow) = rounded_rect_path(cx + 4.0, cy + 10.0, card_w, card_h, 14.0 * scale) {
            let mut sp = Paint::default();
            sp.anti_alias = true;
            sp.set_color_rgba8(0, 0, 0, (110.0 * opacity).round() as u8);
            pm.fill_path(&shadow, &sp, FillRule::Winding, Transform::identity(), None);
        }
        if let Some(body) = rounded_rect_path(cx, cy, card_w, card_h, 14.0 * scale) {
            let mut bp = Paint::default();
            bp.anti_alias = true;
            bp.set_color_rgba8(20, 23, 31, (242.0 * opacity).round() as u8);
            let mut stp = Paint::default();
            stp.anti_alias = true;
            stp.set_color_rgba8(72, 82, 102, (160.0 * opacity).round() as u8);
            let mut st = Stroke::default();
            st.width = 1.2;
            pm.fill_path(&body, &bp, FillRule::Winding, Transform::identity(), None);
            pm.stroke_path(&body, &stp, &st, Transform::identity(), None);
        }
        // Traffic lights
        let r = (5.0 * scale).clamp(3.0, 8.0);
        let ty = cy + header_h * 0.5;
        for (i, [cr, cg, cb]) in [[255, 95, 87], [254, 188, 46], [40, 200, 64]].iter().enumerate() {
            if let Some(c) = PathBuilder::from_circle(cx + 20.0 * scale + i as f32 * 16.0 * scale, ty, r) {
                let mut p = Paint::default();
                p.anti_alias = true;
                p.set_color_rgba8(*cr, *cg, *cb, (255.0 * opacity).round() as u8);
                pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        composite_pm(img, &pm);
    }

    if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
        let t_fs = (13.0 * scale).clamp(10.0, 18.0);
        let tw = ui.measure_text_width(t, t_fs);
        ui.draw_text_centered_y(
            img,
            t,
            cx + (card_w - tw) * 0.5,
            cy + header_h * 0.5,
            t_fs,
            [185, 198, 218],
            opacity * 0.9,
        );
    }

    let text_top = cy + header_h + pad_v * 0.6;
    for (idx, raw_line) in lines.iter().take(shown_lines).enumerate() {
        if idx >= visible_count {
            break;
        }
        let line_no = idx + 1;
        let ly = text_top + idx as f32 * line_h;

        let (bg_tint, fg_rgb) = if is_diff {
            if raw_line.starts_with('+') && !raw_line.starts_with("+++") {
                (Some([34, 197, 94, 42]), [167, 243, 208])
            } else if raw_line.starts_with('-') && !raw_line.starts_with("---") {
                (Some([239, 68, 68, 42]), [254, 202, 202])
            } else if raw_line.starts_with("@@") {
                (Some([accent[0], accent[1], accent[2], 36]), [147, 197, 253])
            } else {
                (None, [218, 224, 236])
            }
        } else if highlight_lines.contains(&line_no) {
            (Some([accent[0], accent[1], accent[2], 48]), [255, 255, 255])
        } else {
            (None, [226, 232, 240])
        };

        if let Some([br, bg, bb, ba]) = bg_tint {
            if let Some(mut pm) = Pixmap::new(w, h) {
                if let Some(rect) = rounded_rect_path(cx + 8.0 * scale, ly, card_w - 16.0 * scale, line_h, 4.0) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(br, bg, bb, (ba as f64 * opacity).round() as u8);
                    pm.fill_path(&rect, &p, FillRule::Winding, Transform::identity(), None);
                }
                composite_pm(img, &pm);
            }
        }

        let fitted = mono.fit_text_width(raw_line, code_fs, card_w - pad_h * 2.0);
        mono.draw_text_centered_y(
            img,
            &fitted,
            cx + pad_h,
            ly + line_h * 0.5,
            code_fs,
            fg_rgb,
            opacity,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_pill(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill_rgb: [u8; 3],
    fill_alpha: f64,
    border_rgb: [u8; 3],
    border_alpha: f64,
) {
    let Some(mut pm) = Pixmap::new(img.width(), img.height()) else {
        return;
    };
    if let Some(path) = rounded_rect_path(x, y, w, h, h * 0.48) {
        let mut fill = Paint::default();
        fill.anti_alias = true;
        fill.set_color_rgba8(
            fill_rgb[0],
            fill_rgb[1],
            fill_rgb[2],
            (fill_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        let mut border = Paint::default();
        border.anti_alias = true;
        border.set_color_rgba8(
            border_rgb[0],
            border_rgb[1],
            border_rgb[2],
            (border_alpha.clamp(0.0, 1.0) * 160.0).round() as u8,
        );
        let mut st = Stroke::default();
        st.width = 1.2;
        pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);
        pm.stroke_path(&path, &border, &st, Transform::identity(), None);
    }
    composite_pm(img, &pm);
}

#[allow(clippy::too_many_arguments)]
fn draw_card_box(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    accent: [u8; 3],
    opacity: f64,
    scale: f32,
) {
    let Some(mut pm) = Pixmap::new(img.width(), img.height()) else {
        return;
    };
    if let Some(path) = rounded_rect_path(x, y, w, h, 10.0 * scale) {
        let mut fill = Paint::default();
        fill.anti_alias = true;
        fill.set_color_rgba8(14, 17, 24, (224.0 * opacity).round() as u8);
        let mut border = Paint::default();
        border.anti_alias = true;
        border.set_color_rgba8(255, 255, 255, (48.0 * opacity).round() as u8);
        let mut st = Stroke::default();
        st.width = 1.0;
        pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);
        pm.stroke_path(&path, &border, &st, Transform::identity(), None);
    }
    if let Some(bar) = rounded_rect_path(x + 6.0 * scale, y + 8.0 * scale, 4.5 * scale, h - 16.0 * scale, 2.2 * scale) {
        let mut bp = Paint::default();
        bp.anti_alias = true;
        bp.set_color_rgba8(accent[0], accent[1], accent[2], (245.0 * opacity).round() as u8);
        pm.fill_path(&bar, &bp, FillRule::Winding, Transform::identity(), None);
    }
    composite_pm(img, &pm);
}

fn blend_rgba_at(dst: &mut RgbaImage, src: &RgbaImage, ox: i32, oy: i32, opacity: f64) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    for y in 0..src.height() {
        let dy = oy + y as i32;
        if dy < 0 || dy >= dh {
            continue;
        }
        for x in 0..src.width() {
            let dx = ox + x as i32;
            if dx < 0 || dx >= dw {
                continue;
            }
            let sp = src[(x, y)].0;
            let a = (sp[3] as f64 / 255.0) * opacity;
            if a > 0.002 {
                let dp = dst.get_pixel_mut(dx as u32, dy as u32);
                let inv = 1.0 - a;
                dp.0[0] = (sp[0] as f64 * a + dp.0[0] as f64 * inv).round() as u8;
                dp.0[1] = (sp[1] as f64 * a + dp.0[1] as f64 * inv).round() as u8;
                dp.0[2] = (sp[2] as f64 * a + dp.0[2] as f64 * inv).round() as u8;
                dp.0[3] = 255;
            }
        }
    }
}

fn composite_pm(img: &mut RgbaImage, pm: &Pixmap) {
    let row_bytes = img.width() as usize * 4;
    for (y, src) in pm.data().chunks_exact(row_bytes).enumerate() {
        let dst = &mut img.as_mut()[y * row_bytes..(y + 1) * row_bytes];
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

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn animated_label_and_shape_reveal_render_on_landscape_and_portrait() {
        let fonts = FontChain::default_ui();
        let label = CardSpec::AnimatedLabel {
            text: "Word-timed captions".to_string(),
            eyebrow: Some("NEW".to_string()),
            position: WatermarkPosition::TopRight,
        };
        let reveal = CardSpec::ShapeReveal {
            title: "Studio Themes".to_string(),
            subtitle: Some("8 curated palettes · 4 font pairings".to_string()),
            position: WatermarkPosition::BottomLeft,
        };
        for card in [&label, &reveal] {
            let json = serde_json::to_string(card).unwrap();
            let decoded: CardSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(&decoded, card);
            for (w, h) in [(640u32, 360u32), (360u32, 640u32)] {
                let mut base = RgbaImage::from_pixel(w, h, image::Rgba([22, 26, 36, 255]));
                let expected = base.clone();
                draw_card_overlay(&mut base, card, 450.0, 2000.0, [56, 189, 248], Path::new("."), fonts, false);
                assert_ne!(base.as_raw(), expected.as_raw());
            }
        }
    }
}

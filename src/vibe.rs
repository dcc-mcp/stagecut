//! Vibe Motion creative visual & typographic polish engine (`Scene::Clip`, `Scene::Image`, `Scene::Diagram`).
//! Combines 2.5D breathing float, beat-synced punch zoom, sweeping anamorphic light leaks,
//! radial chromatic aberration, deterministic parallax particles, and kinetic editorial headlines.

use image::{imageops, RgbaImage};
use rayon::prelude::*;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::compositor::{rounded_rect_path, wrap_text_balanced};
use crate::fonts::FontChain;
use crate::motion::{ease_out_back, ease_out_expo, smootherstep};
use crate::screenplay::{
    parse_hex_color, HeadlinePosition, KineticHeadline, KineticTextStyle, ParticleStyle, VibeMotion,
};

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F | 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xFF00..=0xFFEF
    )
}

pub(crate) fn is_vibe_active(vibe: &VibeMotion) -> bool {
    vibe.float_3d > 0.005
        || vibe.beat_pulse > 0.005
        || vibe.light_leak > 0.005
        || vibe.chromatic_aberration > 0.005
        || vibe.particles != ParticleStyle::None
        || vibe.kinetic_title.is_some()
}

pub(crate) fn apply_vibe_motion(
    mut img: RgbaImage,
    vibe: &VibeMotion,
    local_ms: f64,
    _duration_ms: f64,
    story_ms: f64,
    accent: [u8; 3],
    fonts: &FontChain,
) -> RgbaImage {
    if !is_vibe_active(vibe) {
        return img;
    }

    let t_sec = story_ms / 1000.0;
    let beat_phase = (t_sec * (vibe.bpm.clamp(40.0, 220.0) as f64) / 60.0).fract();
    let pulse = if vibe.beat_pulse > 0.005 {
        (-beat_phase * 8.0).exp() * (vibe.beat_pulse.clamp(0.0, 1.0) as f64)
    } else {
        0.0
    };

    // 1. Beat punch zoom + 2.5D breathing float warp (fused single-pass homography with overscan so edges stay solid)
    if vibe.float_3d > 0.005 || pulse > 0.003 {
        let tilt_x = (t_sec * 1.15).sin() * 4.2 * (vibe.float_3d.clamp(0.0, 1.0) as f64);
        let tilt_y = (t_sec * 0.85).cos() * 5.2 * (vibe.float_3d.clamp(0.0, 1.0) as f64);
        let overscan = 1.0 + 0.085 * (vibe.float_3d.clamp(0.0, 1.0) as f64) + 0.048 * pulse;
        img = warp_vibe_3d(&img, tilt_x, tilt_y, 920.0, overscan);
    }

    // 2. Radial chromatic aberration + sweeping anamorphic light leak + beat highlight lift (fused rayon pass)
    let chroma = vibe.chromatic_aberration.clamp(0.0, 1.0) * (1.0 + 0.85 * pulse as f32);
    let leak = vibe.light_leak.clamp(0.0, 1.0);
    if chroma > 0.01 || leak > 0.01 || pulse > 0.01 {
        apply_optics_pass(&mut img, chroma, leak, pulse as f32, t_sec as f32, accent);
    }

    // 3. Atmospheric parallax particles
    if vibe.particles != ParticleStyle::None {
        draw_particles(&mut img, vibe.particles, t_sec, accent);
    }

    // 4. Kinetic poster headline
    if let Some(headline) = &vibe.kinetic_title {
        draw_kinetic_headline(&mut img, headline, local_ms, accent, fonts);
    }

    img
}

fn warp_vibe_3d(src: &RgbaImage, tilt_x_deg: f64, tilt_y_deg: f64, d: f64, scale: f64) -> RgbaImage {
    let (w, h) = src.dimensions();
    if w < 4 || h < 4 {
        return src.clone();
    }
    let rx = tilt_x_deg.clamp(-12.0, 12.0).to_radians();
    let ry = tilt_y_deg.clamp(-12.0, 12.0).to_radians();
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();

    let r00 = cy;
    let r01 = 0.0;
    let r10 = sx * sy;
    let r11 = cx;
    let r20 = -cx * sy;
    let r21 = sx;

    let m = [
        [d * r00 * scale, d * r01 * scale, 0.0],
        [d * r10 * scale, d * r11 * scale, 0.0],
        [r20 * scale, r21 * scale, d],
    ];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return src.clone();
    }
    let id = 1.0 / det;
    let inv = [
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * id,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * id,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * id,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * id,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * id,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * id,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * id,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * id,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * id,
        ],
    ];

    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let sw = w as usize;
    let src_raw = src.as_raw();
    let stride = sw * 4;
    let mut dst = vec![0_u8; src_raw.len()];

    dst.par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(oy, row)| {
            let dy = oy as f64 + 0.5 - hh;
            for ox in 0..sw {
                let dx = ox as f64 + 0.5 - hw;
                let wh = inv[2][0] * dx + inv[2][1] * dy + inv[2][2];
                if wh.abs() < 1e-9 {
                    continue;
                }
                let su = ((inv[0][0] * dx + inv[0][1] * dy + inv[0][2]) / wh + hw - 0.5)
                    .clamp(0.0, (w - 1) as f64);
                let sv = ((inv[1][0] * dx + inv[1][1] * dy + inv[1][2]) / wh + hh - 0.5)
                    .clamp(0.0, (h - 1) as f64);

                let x0 = su.floor() as usize;
                let y0 = sv.floor() as usize;
                let x1 = (x0 + 1).min(w as usize - 1);
                let y1 = (y0 + 1).min(h as usize - 1);
                let fx = (su - x0 as f64) as f32;
                let fy = (sv - y0 as f64) as f32;
                let i00 = (y0 * sw + x0) * 4;
                let i10 = (y0 * sw + x1) * 4;
                let i01 = (y1 * sw + x0) * 4;
                let i11 = (y1 * sw + x1) * 4;
                let di = ox * 4;
                for c in 0..4 {
                    let top = src_raw[i00 + c] as f32 * (1.0 - fx) + src_raw[i10 + c] as f32 * fx;
                    let bot = src_raw[i01 + c] as f32 * (1.0 - fx) + src_raw[i11 + c] as f32 * fx;
                    row[di + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        });

    RgbaImage::from_raw(w, h, dst).expect("warp_vibe_3d matches source dimensions")
}

fn apply_optics_pass(
    img: &mut RgbaImage,
    chroma: f32,
    leak: f32,
    pulse: f32,
    t_sec: f32,
    accent: [u8; 3],
) {
    let w = img.width().max(1);
    let h = img.height().max(1);
    let src_copy = if chroma > 0.01 {
        Some(img.as_raw().clone())
    } else {
        None
    };
    let stride = (w as usize) * 4;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let inv_w = 1.0 / (w as f32).max(1.0);
    let inv_h = 1.0 / (h as f32).max(1.0);

    // Sweeping light leak centers
    let sweep_x = 0.5 + 0.48 * (t_sec * 0.72).sin();
    let sweep_y = 0.35 + 0.30 * (t_sec * 0.54).cos();
    let leak2_x = 0.5 - 0.44 * (t_sec * 0.65).cos();
    let leak2_y = 0.65 + 0.25 * (t_sec * 0.48).sin();

    img.as_mut()
        .par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let ny = (y as f32 - cy) * inv_h;
            let yn = y as f32 * inv_h;
            for x in 0..w as usize {
                let nx = (x as f32 - cx) * inv_w;
                let xn = x as f32 * inv_w;
                let r2 = (nx * nx + ny * ny).min(1.0);
                let di = x * 4;

                let (mut rr, mut gg, mut bb) = if let Some(ref raw) = src_copy {
                    let shift = chroma * 7.5 * r2;
                    let rx = ((x as f32 + nx * shift).round() as i32).clamp(0, w as i32 - 1) as usize;
                    let bx = ((x as f32 - nx * shift).round() as i32).clamp(0, w as i32 - 1) as usize;
                    let ry = ((y as f32 + ny * shift).round() as i32).clamp(0, h as i32 - 1) as usize;
                    let by = ((y as f32 - ny * shift).round() as i32).clamp(0, h as i32 - 1) as usize;
                    (
                        raw[(ry * w as usize + rx) * 4] as f32,
                        row[di + 1] as f32,
                        raw[(by * w as usize + bx) * 4 + 2] as f32,
                    )
                } else {
                    (row[di] as f32, row[di + 1] as f32, row[di + 2] as f32)
                };

                if pulse > 0.01 {
                    let lift = 1.0 + pulse * 0.08 * (1.0 - r2 * 0.5);
                    rr *= lift;
                    gg *= lift;
                    bb *= lift;
                }

                if leak > 0.01 {
                    let dx1 = xn - sweep_x;
                    let dy1 = (yn - sweep_y) * 0.7;
                    let d1 = (-10.5 * (dx1 * dx1 + dy1 * dy1)).exp() * leak * 62.0;

                    let dx2 = xn - leak2_x;
                    let dy2 = (yn - leak2_y) * 0.8;
                    let d2 = (-11.0 * (dx2 * dx2 + dy2 * dy2)).exp() * leak * 48.0;

                    // Warm amber + accent anamorphic bloom (screen-like soft clamp)
                    rr += d1 * 1.15 + d2 * (accent[0] as f32 / 255.0);
                    gg += d1 * 0.68 + d2 * (accent[1] as f32 / 255.0);
                    bb += d1 * 0.25 + d2 * (accent[2] as f32 / 255.0);
                }

                row[di] = rr.round().clamp(0.0, 255.0) as u8;
                row[di + 1] = gg.round().clamp(0.0, 255.0) as u8;
                row[di + 2] = bb.round().clamp(0.0, 255.0) as u8;
            }
        });
}

fn draw_particles(img: &mut RgbaImage, style: ParticleStyle, t_sec: f64, accent: [u8; 3]) {
    let w = img.width().max(1);
    let h = img.height().max(1);
    let Some(mut pm) = Pixmap::new(w, h) else {
        return;
    };
    let count = match style {
        ParticleStyle::None => 0,
        ParticleStyle::Stars => 68,
        ParticleStyle::Dust | ParticleStyle::Embers | ParticleStyle::Snow => 52,
    };
    let scale = (w.min(h) as f32 / 720.0).clamp(0.55, 1.8);

    for i in 0..count {
        let h1 = (i as u32).wrapping_mul(2654435761).wrapping_add(1013904223);
        let h2 = h1.wrapping_mul(1664525).wrapping_add(1013904223);
        let h3 = h2.wrapping_mul(22695477).wrapping_add(1);
        let u0 = (h1 & 0xffff) as f64 / 65535.0;
        let v0 = (h2 & 0xffff) as f64 / 65535.0;
        let depth = 0.45 + ((h3 & 0xff) as f64 / 255.0) * 0.95;

        let (px_n, py_n, rad, rgb, alpha) = match style {
            ParticleStyle::Stars => {
                let tw = 0.45 + 0.55 * (t_sec * (1.8 + depth) + i as f64 * 0.7).sin().abs();
                let px = (u0 + t_sec * 0.008 * depth).rem_euclid(1.0);
                let py = v0;
                let col = match i % 5 {
                    0 => [190, 222, 255],
                    1 => [255, 234, 185],
                    _ => [246, 249, 255],
                };
                (px, py, (1.1 + (i % 4) as f32 * 0.45) * scale, col, (185.0 * tw).round() as u8)
            }
            ParticleStyle::Dust => {
                let px = (u0 + t_sec * 0.025 * depth + (t_sec * 0.7 + i as f64).sin() * 0.015).rem_euclid(1.0);
                let py = (v0 - t_sec * 0.018 * depth).rem_euclid(1.0);
                (px, py, (1.6 + (i % 4) as f32 * 0.7) * scale, [255, 240, 210], (70 + (i % 4) * 22) as u8)
            }
            ParticleStyle::Embers => {
                let px = (u0 + (t_sec * 1.4 + i as f64 * 0.6).sin() * 0.028 * depth).rem_euclid(1.0);
                let py = (v0 - t_sec * (0.09 + 0.06 * depth)).rem_euclid(1.0);
                let col = if i % 3 == 0 { accent } else if i % 2 == 0 { [255, 175, 65] } else { [255, 224, 120] };
                let tw = 0.65 + 0.35 * (t_sec * 4.5 + i as f64).sin().abs();
                (px, py, (1.8 + (i % 4) as f32 * 0.65) * scale, col, (195.0 * tw).round() as u8)
            }
            ParticleStyle::Snow => {
                let px = (u0 + (t_sec * 0.85 + i as f64).sin() * 0.025 * depth).rem_euclid(1.0);
                let py = (v0 + t_sec * (0.06 + 0.04 * depth)).rem_euclid(1.0);
                (px, py, (1.8 + (i % 5) as f32 * 0.6) * scale, [244, 249, 255], (115 + (i % 3) * 28) as u8)
            }
            ParticleStyle::None => continue,
        };

        let sx = px_n as f32 * w as f32;
        let sy = py_n as f32 * h as f32;
        if let Some(glow) = PathBuilder::from_circle(sx, sy, rad * 2.1) {
            let mut gp = Paint::default();
            gp.anti_alias = true;
            gp.set_color_rgba8(rgb[0], rgb[1], rgb[2], alpha / 4);
            pm.fill_path(&glow, &gp, FillRule::Winding, Transform::identity(), None);
        }
        if let Some(core) = PathBuilder::from_circle(sx, sy, rad) {
            let mut cp = Paint::default();
            cp.anti_alias = true;
            cp.set_color_rgba8(rgb[0], rgb[1], rgb[2], alpha);
            pm.fill_path(&core, &cp, FillRule::Winding, Transform::identity(), None);
        }
    }

    let overlay = RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())
        .expect("particles pixmap matches canvas");
    imageops::overlay(img, &overlay, 0, 0);
}

fn tokenize_kinetic_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
        } else if is_cjk(ch) {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.push(ch.to_string());
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn draw_kinetic_headline(
    img: &mut RgbaImage,
    headline: &KineticHeadline,
    local_ms: f64,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let w = img.width() as f32;
    let h = img.height() as f32;
    let is_portrait = h > w;
    let scale = (w.min(h) / 720.0).clamp(0.55, 1.85);
    let col = headline
        .color
        .as_deref()
        .and_then(|s| parse_hex_color(s).ok())
        .unwrap_or([255, 255, 255]);

    let title_fs = (if is_portrait { 44.0 } else { 52.0 } * scale).clamp(24.0, 82.0);
    let max_tw = w * 0.84;
    let lines = wrap_text_balanced(&headline.text, title_fs, max_tw);
    let line_h = title_fs * 1.24;
    let block_h = lines.len() as f32 * line_h + if headline.kicker.is_some() { 42.0 * scale } else { 0.0 };

    let (anchor_x, anchor_y, centered) = match headline.position {
        HeadlinePosition::Center => (w * 0.5, if is_portrait { h * 0.25 } else { h * 0.44 }, true),
        HeadlinePosition::UpperLeft => (44.0 * scale, if is_portrait { h * 0.16 } else { h * 0.18 }, false),
        HeadlinePosition::LowerLeft => (44.0 * scale, if is_portrait { h * 0.56 } else { h * 0.62 }, false),
    };

    let enter_t = (local_ms / 520.0).clamp(0.0, 1.0);
    let base_slide = (1.0 - ease_out_expo(enter_t) as f32) * 26.0 * scale;

    // Subtle localized dark scrim behind headline block so poster typography pops on bright AI highlights
    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        let sx = if centered { w * 0.08 } else { anchor_x - 20.0 * scale };
        let sw = if centered { w * 0.84 } else { (w - sx - 28.0 * scale).max(160.0) };
        let sy = anchor_y - 24.0 * scale;
        let sh = block_h + 44.0 * scale;
        if let Some(scrim) = rounded_rect_path(sx, sy, sw, sh, 20.0 * scale) {
            let mut sp = Paint::default();
            sp.anti_alias = true;
            sp.set_color_rgba8(8, 10, 18, (118.0 * smootherstep(enter_t)).round() as u8);
            pm.fill_path(&scrim, &sp, FillRule::Winding, Transform::identity(), None);
            let overlay = RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())
                .expect("scrim matches canvas");
            imageops::overlay(img, &overlay, 0, 0);
        }
    }

    let mut cur_y = anchor_y + base_slide;
    if let Some(kicker) = headline.kicker.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let k_fs = (14.5 * scale).clamp(10.5, 22.0);
        let kw = fonts.measure_text_width(kicker, k_fs);
        let pw = kw + 24.0 * scale;
        let ph = 28.0 * scale;
        let px = if centered { anchor_x - pw * 0.5 } else { anchor_x };
        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            if let Some(pill) = rounded_rect_path(px, cur_y, pw, ph, ph * 0.5) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(accent[0], accent[1], accent[2], (195.0 * smootherstep(enter_t)).round() as u8);
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
                let overlay = RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())
                    .expect("kicker pill matches canvas");
                imageops::overlay(img, &overlay, 0, 0);
            }
        }
        fonts.draw_text_centered_y(img, kicker, px + 12.0 * scale, cur_y + ph * 0.5, k_fs, [255, 255, 255], enter_t);
        cur_y += ph + 14.0 * scale;
    }

    let outline_px = (title_fs * 0.08).round().clamp(2.0, 4.0) as i32;
    for (li, line) in lines.iter().enumerate() {
        let cy = cur_y + (li as f32 + 0.5) * line_h;
        match headline.style {
            KineticTextStyle::WordPop => {
                let toks = tokenize_kinetic_words(line);
                let space_w = fonts.measure_text_width(" ", title_fs);
                let mut total_w = 0.0_f32;
                let mut prev_cjk = false;
                for (ti, tok) in toks.iter().enumerate() {
                    let c_cjk = tok.chars().next().map(is_cjk).unwrap_or(false);
                    if ti > 0 && !(prev_cjk && c_cjk) {
                        total_w += space_w;
                    }
                    total_w += fonts.measure_text_width(tok, title_fs);
                    prev_cjk = tok.chars().last().map(is_cjk).unwrap_or(false);
                }
                let mut pen_x = if centered { anchor_x - total_w * 0.5 } else { anchor_x };
                let mut prev = false;
                for (ti, tok) in toks.iter().enumerate() {
                    let c_cjk = tok.chars().next().map(is_cjk).unwrap_or(false);
                    if ti > 0 && !(prev && c_cjk) {
                        pen_x += space_w;
                    }
                    let delay = (li * 4 + ti) as f64 * 45.0;
                    let p = ((local_ms - delay) / 260.0).clamp(0.0, 1.0);
                    if p > 0.02 {
                        let e = ease_out_back(p) as f32;
                        let dy = (1.0 - e) * 18.0 * scale;
                        fonts.draw_text_outlined_centered_y(
                            img,
                            tok,
                            pen_x,
                            cy + dy,
                            title_fs * (0.92 + 0.08 * e),
                            col,
                            [10, 12, 18],
                            outline_px,
                            smootherstep(p),
                        );
                    }
                    pen_x += fonts.measure_text_width(tok, title_fs);
                    prev = tok.chars().last().map(is_cjk).unwrap_or(false);
                }
            }
            KineticTextStyle::GlitchSplit => {
                let lw = fonts.measure_text_width(line, title_fs);
                let tx = if centered { anchor_x - lw * 0.5 } else { anchor_x };
                let p = ((local_ms - li as f64 * 90.0) / 360.0).clamp(0.0, 1.0);
                let glitch = (1.0 - ease_out_expo(p) as f32) * 14.0 * scale;
                if glitch > 0.6 {
                    fonts.draw_text_centered_y(img, line, tx - glitch, cy, title_fs, [0, 235, 255], 0.72);
                    fonts.draw_text_centered_y(img, line, tx + glitch, cy, title_fs, [255, 65, 145], 0.72);
                }
                fonts.draw_text_outlined_centered_y(img, line, tx, cy, title_fs, col, [10, 12, 18], outline_px, smootherstep(p));
            }
            KineticTextStyle::SlideUp => {
                let lw = fonts.measure_text_width(line, title_fs);
                let tx = if centered { anchor_x - lw * 0.5 } else { anchor_x };
                let p = ((local_ms - li as f64 * 110.0) / 340.0).clamp(0.0, 1.0);
                let dy = (1.0 - ease_out_expo(p) as f32) * 28.0 * scale;
                fonts.draw_text_outlined_centered_y(img, line, tx, cy + dy, title_fs, col, [10, 12, 18], outline_px, smootherstep(p));
            }
            KineticTextStyle::TypeReveal => {
                let chars: Vec<char> = line.chars().collect();
                let show_n = (((local_ms - li as f64 * 160.0) / 38.0).floor().max(0.0) as usize).min(chars.len());
                let vis: String = chars[..show_n].iter().collect();
                if !vis.is_empty() {
                    let lw = fonts.measure_text_width(line, title_fs);
                    let tx = if centered { anchor_x - lw * 0.5 } else { anchor_x };
                    fonts.draw_text_outlined_centered_y(img, &vis, tx, cy, title_fs, col, [10, 12, 18], outline_px, 1.0);
                }
            }
        }
    }
}

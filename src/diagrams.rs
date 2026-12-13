//! Pure-Rust vector knowledge/science/tech explainer renderer (`Scene::Diagram`).
//! Supports five animated diagram archetypes: `Flow`, `Sequence`, `Orbit`, `Stats`, `Timeline`.

use std::collections::HashMap;

use image::{imageops, Rgba, RgbaImage};
use rayon::prelude::*;
use tiny_skia::{
    FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, StrokeDash, Transform,
};

use crate::compositor::rounded_rect_path;
use crate::fonts::FontChain;
use crate::motion::{ease_out_back, smootherstep};
use crate::screenplay::{
    parse_hex_color, DiagramSpec, DiagramTheme, FlowEdge, FlowNode, NodeShape, OrbitBody,
    SequenceActor, SequenceMessage, StatItem, StatsLayout, TimelineStep,
};

struct ThemeColors {
    bg_inner: [u8; 3],
    bg_outer: [u8; 3],
    grid: [u8; 4],
    card_bg: [u8; 4],
    fg: [u8; 3],
    muted: [u8; 3],
    line: [u8; 3],
}

fn theme_colors(theme: DiagramTheme) -> ThemeColors {
    match theme {
        DiagramTheme::Midnight => ThemeColors {
            bg_inner: [24, 33, 56],
            bg_outer: [10, 14, 24],
            grid: [110, 140, 200, 20],
            card_bg: [22, 29, 46, 236],
            fg: [242, 246, 255],
            muted: [164, 178, 204],
            line: [120, 146, 190],
        },
        DiagramTheme::Cosmos => ThemeColors {
            bg_inner: [18, 24, 54],
            bg_outer: [5, 7, 16],
            grid: [140, 165, 255, 16],
            card_bg: [16, 20, 42, 232],
            fg: [246, 248, 255],
            muted: [168, 180, 218],
            line: [130, 150, 220],
        },
        DiagramTheme::Blueprint => ThemeColors {
            bg_inner: [18, 56, 108],
            bg_outer: [10, 30, 66],
            grid: [120, 200, 255, 34],
            card_bg: [14, 44, 88, 232],
            fg: [240, 249, 255],
            muted: [162, 212, 248],
            line: [110, 205, 255],
        },
        DiagramTheme::Paper => ThemeColors {
            bg_inner: [250, 248, 243],
            bg_outer: [236, 232, 223],
            grid: [60, 72, 92, 22],
            card_bg: [255, 255, 255, 245],
            fg: [22, 26, 36],
            muted: [92, 102, 122],
            line: [72, 86, 114],
        },
    }
}

fn resolve_hex(hex: Option<&str>, fallback: [u8; 3]) -> [u8; 3] {
    hex.and_then(|s| parse_hex_color(s).ok()).unwrap_or(fallback)
}

fn composite_pm(dst: &mut RgbaImage, pm: &Pixmap) {
    let overlay = RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())
        .expect("pixmap dimensions match RgbaImage");
    imageops::overlay(dst, &overlay, 0, 0);
}

fn render_theme_bg(theme: DiagramTheme, width: u32, height: u32, local_ms: f64) -> (RgbaImage, ThemeColors) {
    let tc = theme_colors(theme);
    let w = width.max(1);
    let h = height.max(1);
    let mut img = RgbaImage::new(w, h);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.45;
    let inv_r = 1.0 / (cx * cx + cy * cy).sqrt().max(1.0);

    for y in 0..h {
        let dy = y as f32 - cy;
        for x in 0..w {
            let dx = x as f32 - cx;
            let t = ((dx * dx + dy * dy).sqrt() * inv_r).clamp(0.0, 1.0);
            let s = t * t * (3.0 - 2.0 * t);
            let r = (tc.bg_inner[0] as f32 + (tc.bg_outer[0] as f32 - tc.bg_inner[0] as f32) * s).round() as u8;
            let g = (tc.bg_inner[1] as f32 + (tc.bg_outer[1] as f32 - tc.bg_inner[1] as f32) * s).round() as u8;
            let b = (tc.bg_inner[2] as f32 + (tc.bg_outer[2] as f32 - tc.bg_inner[2] as f32) * s).round() as u8;
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    if let Some(mut pm) = Pixmap::new(w, h) {
        if theme == DiagramTheme::Cosmos {
            // Deterministic hash starfield with gentle twinkle
            let star_count = 96_u32;
            for i in 0..star_count {
                let h1 = i.wrapping_mul(2654435761).wrapping_add(1013904223);
                let h2 = h1.wrapping_mul(1664525).wrapping_add(1013904223);
                let sx = ((h1 & 0xffff) as f32 / 65535.0) * w as f32;
                let sy = ((h2 & 0xffff) as f32 / 65535.0) * h as f32;
                let rad = 0.8 + ((i % 5) as f32) * 0.35;
                let twinkle = 0.55 + 0.45 * ((local_ms * 0.0022 + i as f64 * 0.9).sin() as f32);
                let alpha = ((90.0 + ((i % 4) as f32) * 32.0) * twinkle).round().clamp(24.0, 230.0) as u8;
                let star_rgb = match i % 7 {
                    0 => [180, 210, 255],
                    1 => [255, 232, 185],
                    _ => [242, 246, 255],
                };
                if let Some(c) = PathBuilder::from_circle(sx, sy, rad) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(star_rgb[0], star_rgb[1], star_rgb[2], alpha);
                    pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
                }
            }
        } else {
            let step = (w.min(h) as f32 * 0.055).clamp(24.0, 48.0);
            let mut gp = Paint::default();
            gp.anti_alias = false;
            gp.set_color_rgba8(tc.grid[0], tc.grid[1], tc.grid[2], tc.grid[3]);
            let mut st = Stroke::default();
            st.width = 1.0;

            let mut pb = PathBuilder::new();
            let mut gx = step;
            while gx < w as f32 {
                pb.move_to(gx, 0.0);
                pb.line_to(gx, h as f32);
                gx += step;
            }
            let mut gy = step;
            while gy < h as f32 {
                pb.move_to(0.0, gy);
                pb.line_to(w as f32, gy);
                gy += step;
            }
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &gp, &st, Transform::identity(), None);
            }
        }
        composite_pm(&mut img, &pm);
    }

    (img, tc)
}

#[derive(Clone, Copy)]
struct ContentBox {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
}

fn draw_header_and_box(
    img: &mut RgbaImage,
    title: Option<&str>,
    subtitle: Option<&str>,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) -> ContentBox {
    let w = img.width() as f32;
    let h = img.height() as f32;
    let scale = (w.min(h) / 720.0).clamp(0.55, 1.8);
    let is_portrait = h > w;

    let top_margin = if is_portrait { 58.0 * scale } else { 26.0 * scale };
    let mut cur_y = top_margin;
    let max_tw = w * 0.86;

    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        let t_fs = (if is_portrait { 30.0 } else { 32.0 } * scale).clamp(16.0, 52.0);
        let fitted = fonts.fit_text_width(t, t_fs, max_tw);
        let tw = fonts.measure_text_width(&fitted, t_fs);
        fonts.draw_text_centered_y(
            img,
            &fitted,
            (w - tw) * 0.5,
            cur_y + t_fs * 0.55,
            t_fs,
            tc.fg,
            1.0,
        );
        cur_y += t_fs * 1.25;
        // Thin centered accent rule under title
        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            let rw = (tw * 0.45).clamp(48.0 * scale, 160.0 * scale);
            if let Some(bar) = rounded_rect_path((w - rw) * 0.5, cur_y, rw, (3.0 * scale).max(2.0), 1.5) {
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(accent[0], accent[1], accent[2], 220);
                pm.fill_path(&bar, &bp, FillRule::Winding, Transform::identity(), None);
                composite_pm(img, &pm);
            }
        }
        cur_y += 10.0 * scale;
    }

    if let Some(sub) = subtitle.map(str::trim).filter(|s| !s.is_empty()) {
        let s_fs = (if is_portrait { 16.0 } else { 15.5 } * scale).clamp(11.0, 26.0);
        let fitted = fonts.fit_text_width(sub, s_fs, max_tw);
        let sw = fonts.measure_text_width(&fitted, s_fs);
        fonts.draw_text_centered_y(
            img,
            &fitted,
            (w - sw) * 0.5,
            cur_y + s_fs * 0.55,
            s_fs,
            tc.muted,
            0.95,
        );
        cur_y += s_fs * 1.45;
    }

    let side_pad = (if is_portrait { 28.0 } else { 44.0 }) * scale;
    let bottom_reserve = if is_portrait { h * 0.24 } else { 76.0 * scale };
    let content_y = cur_y + 10.0 * scale;
    let content_h = (h - bottom_reserve - content_y).max(120.0);

    ContentBox {
        x: side_pad,
        y: content_y,
        w: (w - side_pad * 2.0).max(160.0),
        h: content_h,
        scale,
    }
}

/// Dispatch rendering for a single `DiagramSpec` frame.
pub(crate) fn render_diagram_scene(
    spec: &DiagramSpec,
    width: u32,
    height: u32,
    local_ms: f64,
    duration_ms: f64,
    accent: [u8; 3],
    fonts: &FontChain,
) -> RgbaImage {
    let dur = duration_ms.max(1.0);
    let progress = (local_ms / dur).clamp(0.0, 1.0);

    let mut out = match spec {
        DiagramSpec::Flow {
            title,
            subtitle,
            theme,
            nodes,
            edges,
        } => {
            let (mut img, tc) = render_theme_bg(*theme, width, height, local_ms);
            let box_rect = draw_header_and_box(&mut img, title.as_deref(), subtitle.as_deref(), &tc, accent, fonts);
            draw_flow(&mut img, box_rect, nodes, edges, progress, &tc, accent, fonts);
            img
        }
        DiagramSpec::Sequence {
            title,
            subtitle,
            theme,
            actors,
            messages,
        } => {
            let (mut img, tc) = render_theme_bg(*theme, width, height, local_ms);
            let box_rect = draw_header_and_box(&mut img, title.as_deref(), subtitle.as_deref(), &tc, accent, fonts);
            draw_sequence(&mut img, box_rect, actors, messages, progress, &tc, accent, fonts);
            img
        }
        DiagramSpec::Orbit {
            title,
            subtitle,
            theme,
            center_label,
            center_color,
            center_radius,
            bodies,
        } => {
            let (mut img, tc) = render_theme_bg(*theme, width, height, local_ms);
            let box_rect = draw_header_and_box(&mut img, title.as_deref(), subtitle.as_deref(), &tc, accent, fonts);
            draw_orbit(
                &mut img,
                box_rect,
                center_label,
                center_color.as_deref(),
                *center_radius,
                bodies,
                progress,
                &tc,
                accent,
                fonts,
            );
            img
        }
        DiagramSpec::Stats {
            title,
            subtitle,
            theme,
            layout,
            items,
        } => {
            let (mut img, tc) = render_theme_bg(*theme, width, height, local_ms);
            let box_rect = draw_header_and_box(&mut img, title.as_deref(), subtitle.as_deref(), &tc, accent, fonts);
            draw_stats(&mut img, box_rect, *layout, items, progress, &tc, accent, fonts);
            img
        }
        DiagramSpec::Timeline {
            title,
            subtitle,
            theme,
            steps,
        } => {
            let (mut img, tc) = render_theme_bg(*theme, width, height, local_ms);
            let box_rect = draw_header_and_box(&mut img, title.as_deref(), subtitle.as_deref(), &tc, accent, fonts);
            draw_timeline(&mut img, box_rect, steps, progress, &tc, accent, fonts);
            img
        }
    };

    // Subtle seek-safe camera micro-zoom drift (1.00 -> 1.032) so vector explainers breathe smoothly.
    let zoom = 1.0 + 0.032 * smootherstep(progress);
    if zoom > 1.001 {
        out = apply_micro_zoom(&out, zoom as f32);
    }
    out
}

fn apply_micro_zoom(src: &RgbaImage, zoom: f32) -> RgbaImage {
    let w = src.width().max(1);
    let h = src.height().max(1);
    let inv = 1.0 / zoom.max(1.0);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let src_raw = src.as_raw();
    let stride = (w as usize) * 4;
    let mut dst = vec![0_u8; src_raw.len()];

    dst.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        let sy = (y as f32 - cy) * inv + cy;
        let y0 = (sy.floor() as i32).clamp(0, h as i32 - 1) as usize;
        let y1 = (y0 + 1).min(h as usize - 1);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);
        let wy0 = 1.0 - fy;
        let row0 = &src_raw[y0 * stride..(y0 + 1) * stride];
        let row1 = &src_raw[y1 * stride..(y1 + 1) * stride];

        for x in 0..w as usize {
            let sx = (x as f32 - cx) * inv + cx;
            let x0 = (sx.floor() as i32).clamp(0, w as i32 - 1) as usize;
            let x1 = (x0 + 1).min(w as usize - 1);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);
            let wx0 = 1.0 - fx;

            let i00 = x0 * 4;
            let i10 = x1 * 4;
            let di = x * 4;
            for c in 0..4 {
                let top = row0[i00 + c] as f32 * wx0 + row0[i10 + c] as f32 * fx;
                let bot = row1[i00 + c] as f32 * wx0 + row1[i10 + c] as f32 * fx;
                row[di + c] = (top * wy0 + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    });

    RgbaImage::from_raw(w, h, dst).expect("zoomed buffer matches dimensions")
}

fn draw_arrow_head(pm: &mut Pixmap, tip_x: f32, tip_y: f32, dir_x: f32, dir_y: f32, size: f32, rgb: [u8; 3], alpha: u8) {
    let len = (dir_x * dir_x + dir_y * dir_y).sqrt().max(0.001);
    let ux = dir_x / len;
    let uy = dir_y / len;
    let nx = -uy;
    let ny = ux;
    let base_x = tip_x - ux * size;
    let base_y = tip_y - uy * size;
    let half_w = size * 0.46;

    let mut pb = PathBuilder::new();
    pb.move_to(tip_x, tip_y);
    pb.line_to(base_x + nx * half_w, base_y + ny * half_w);
    pb.line_to(base_x - nx * half_w, base_y - ny * half_w);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color_rgba8(rgb[0], rgb[1], rgb[2], alpha);
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

fn build_node_shape(cx: f32, cy: f32, w: f32, h: f32, shape: NodeShape) -> Option<Path> {
    let x = cx - w * 0.5;
    let y = cy - h * 0.5;
    match shape {
        NodeShape::Rounded => rounded_rect_path(x, y, w, h, (h * 0.22).min(14.0)),
        NodeShape::Pill => rounded_rect_path(x, y, w, h, h * 0.48),
        NodeShape::Circle => {
            let r = (w.min(h) * 0.52).max(16.0);
            PathBuilder::from_circle(cx, cy, r)
        }
        NodeShape::Database => rounded_rect_path(x, y, w, h, (h * 0.16).min(10.0)),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_flow(
    img: &mut RgbaImage,
    area: ContentBox,
    nodes: &[FlowNode],
    edges: &[FlowEdge],
    progress: f64,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let scale = area.scale;
    let box_w = (area.w * 0.21).clamp(112.0 * scale, 224.0 * scale);
    let box_h = (64.0 * scale).clamp(44.0, 92.0);
    let mut node_pos: HashMap<&str, (f32, f32, [u8; 3])> = HashMap::new();

    for n in nodes {
        let px = (area.x + n.x as f32 * area.w)
            .clamp(area.x + box_w * 0.52, area.x + area.w - box_w * 0.52);
        let py = (area.y + n.y as f32 * area.h)
            .clamp(area.y + box_h * 0.55, area.y + area.h - box_h * 0.55);
        let c = resolve_hex(n.color.as_deref(), accent);
        node_pos.insert(n.id.as_str(), (px, py, c));
    }

    let edge_count = edges.len().max(1);
    let mut edge_labels: Vec<(f32, f32, String, [u8; 3], f64)> = Vec::new();
    let mut active_nodes: HashMap<&str, bool> = HashMap::new();

    // 1. Draw edges & animated packets
    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        for (idx, edge) in edges.iter().enumerate() {
            let Some(&(x0, y0, c_from)) = node_pos.get(edge.from.as_str()) else { continue };
            let Some(&(x1, y1, _)) = node_pos.get(edge.to.as_str()) else { continue };
            let step_idx = edge.step.unwrap_or(idx as u32) as f64;
            let max_step = edges.iter().map(|e| e.step.unwrap_or(0) as usize).max().unwrap_or(edge_count - 1).max(edge_count - 1).max(1) as f64;
            let start_p = (step_idx / (max_step + 1.0)) * 0.72;
            let local_p = ((progress - start_p) / 0.24).clamp(0.0, 1.0);
            if local_p <= 0.01 {
                continue;
            }
            if local_p < 0.98 {
                active_nodes.insert(edge.from.as_str(), true);
                active_nodes.insert(edge.to.as_str(), true);
            }

            let dx = x1 - x0;
            let dy = y1 - y0;
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let ux = dx / dist;
            let uy = dy / dist;
            let inset_a = (box_w * 0.36 * ux.abs() + box_h * 0.36 * uy.abs()).min(dist * 0.35);
            let sx = x0 + ux * inset_a;
            let sy = y0 + uy * inset_a;
            let ex_full = x1 - ux * inset_a;
            let ey_full = y1 - uy * inset_a;

            let draw_t = smootherstep((local_p * 1.45).clamp(0.0, 1.0)) as f32;
            let ex = sx + (ex_full - sx) * draw_t;
            let ey = sy + (ey_full - sy) * draw_t;

            let mut pb = PathBuilder::new();
            pb.move_to(sx, sy);
            pb.line_to(ex, ey);
            if let Some(p) = pb.finish() {
                let mut lp = Paint::default();
                lp.anti_alias = true;
                let col = if draw_t < 0.99 { c_from } else { tc.line };
                lp.set_color_rgba8(col[0], col[1], col[2], if draw_t < 0.99 { 235 } else { 175 });
                let mut st = Stroke::default();
                st.width = (2.6 * scale).clamp(1.6, 4.2);
                pm.stroke_path(&p, &lp, &st, Transform::identity(), None);
            }

            if draw_t > 0.25 {
                let col = if draw_t < 0.99 { c_from } else { tc.line };
                draw_arrow_head(&mut pm, ex, ey, ux, uy, (10.0 * scale).clamp(6.0, 14.0), col, 220);
                if edge.bidirectional && draw_t >= 0.95 {
                    draw_arrow_head(&mut pm, sx, sy, -ux, -uy, (9.0 * scale).clamp(6.0, 13.0), col, 200);
                }
            }

            if edge.animated_packet && draw_t > 0.15 {
                let packet_u = ((progress * 2.4 + idx as f64 * 0.23) % 1.0) as f32;
                let px = sx + (ex - sx) * packet_u;
                let py = sy + (ey - sy) * packet_u;
                if let Some(halo) = PathBuilder::from_circle(px, py, 8.5 * scale) {
                    let mut hp = Paint::default();
                    hp.anti_alias = true;
                    hp.set_color_rgba8(c_from[0], c_from[1], c_from[2], 78);
                    pm.fill_path(&halo, &hp, FillRule::Winding, Transform::identity(), None);
                }
                if let Some(orb) = PathBuilder::from_circle(px, py, 4.2 * scale) {
                    let mut op = Paint::default();
                    op.anti_alias = true;
                    op.set_color_rgba8(255, 255, 255, 240);
                    pm.fill_path(&orb, &op, FillRule::Winding, Transform::identity(), None);
                }
            }

            if let Some(lbl) = edge.label.as_deref().filter(|s| !s.trim().is_empty()) {
                edge_labels.push(((sx + ex_full) * 0.5, (sy + ey_full) * 0.5, lbl.to_string(), c_from, local_p));
            }
        }
        composite_pm(img, &pm);
    }

    // 2. Draw nodes on top
    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        for (ni, n) in nodes.iter().enumerate() {
            let appear_raw = ((progress - ni as f64 * 0.04) / 0.16).clamp(0.0, 1.0);
            let appear = smootherstep(appear_raw);
            let pop_scale = (0.90 + 0.10 * ease_out_back(appear_raw)) as f32;
            let nw = box_w * pop_scale;
            let nh = box_h * pop_scale;
            if appear <= 0.02 {
                continue;
            }
            let &(cx, cy, c) = node_pos.get(n.id.as_str()).unwrap();
            let is_active = active_nodes.contains_key(n.id.as_str());
            if is_active {
                if let Some(halo) = build_node_shape(cx, cy, nw + 12.0 * scale, nh + 12.0 * scale, n.shape) {
                    let mut hp = Paint::default();
                    hp.anti_alias = true;
                    hp.set_color_rgba8(c[0], c[1], c[2], (46.0 * appear).round() as u8);
                    pm.fill_path(&halo, &hp, FillRule::Winding, Transform::identity(), None);
                }
            }
            if let Some(shadow) = build_node_shape(cx + 2.0 * scale, cy + 7.0 * scale, nw, nh, n.shape) {
                let mut sp = Paint::default();
                sp.anti_alias = true;
                sp.set_color_rgba8(0, 0, 0, (110.0 * appear).round() as u8);
                pm.fill_path(&shadow, &sp, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(shape_path) = build_node_shape(cx, cy, nw, nh, n.shape) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(
                    tc.card_bg[0],
                    tc.card_bg[1],
                    tc.card_bg[2],
                    (tc.card_bg[3] as f64 * appear).round() as u8,
                );
                pm.fill_path(&shape_path, &fp, FillRule::Winding, Transform::identity(), None);

                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(
                    c[0],
                    c[1],
                    c[2],
                    ((if is_active { 245.0 } else { 175.0 }) * appear).round() as u8,
                );
                let mut st = Stroke::default();
                st.width = (if is_active { 2.4 } else { 1.4 }) * scale;
                pm.stroke_path(&shape_path, &bp, &st, Transform::identity(), None);
            }
            // Top accent band inside node
            if n.shape == NodeShape::Database {
                if let Some(cap) = rounded_rect_path(cx - box_w * 0.44, cy - box_h * 0.42, box_w * 0.88, 6.0 * scale, 3.0) {
                    let mut cp = Paint::default();
                    cp.anti_alias = true;
                    cp.set_color_rgba8(c[0], c[1], c[2], (190.0 * appear).round() as u8);
                    pm.fill_path(&cap, &cp, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        composite_pm(img, &pm);
    }

    for (ni, n) in nodes.iter().enumerate() {
        let appear = smootherstep(((progress - ni as f64 * 0.04) / 0.16).clamp(0.0, 1.0));
        if appear <= 0.02 {
            continue;
        }
        let &(cx, cy, _) = node_pos.get(n.id.as_str()).unwrap();
        let max_inner_w = (box_w - 18.0 * scale).max(40.0);
        let lbl_fs = (14.5 * scale).clamp(10.0, 22.0);
        let sub_fs = (11.0 * scale).clamp(8.5, 16.0);
        let fitted_lbl = fonts.fit_text_width(&n.label, lbl_fs, max_inner_w);
        let lw = fonts.measure_text_width(&fitted_lbl, lbl_fs);

        if let Some(sub) = n.sublabel.as_deref().filter(|s| !s.trim().is_empty()) {
            let fitted_sub = fonts.fit_text_width(sub, sub_fs, max_inner_w);
            let sw = fonts.measure_text_width(&fitted_sub, sub_fs);
            fonts.draw_text_centered_y(img, &fitted_lbl, cx - lw * 0.5, cy - 8.5 * scale, lbl_fs, tc.fg, appear);
            fonts.draw_text_centered_y(img, &fitted_sub, cx - sw * 0.5, cy + 12.0 * scale, sub_fs, tc.muted, appear * 0.92);
        } else {
            fonts.draw_text_centered_y(img, &fitted_lbl, cx - lw * 0.5, cy, lbl_fs, tc.fg, appear);
        }
    }

    // 3. Draw edge label pills on top
    for (lx, ly, text, col, op) in edge_labels {
        let fs = (11.5 * scale).clamp(9.0, 17.0);
        let fitted = fonts.fit_text_width(&text, fs, area.w * 0.28);
        let tw = fonts.measure_text_width(&fitted, fs);
        let pw = tw + 16.0 * scale;
        let ph = fs * 1.65;
        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            if let Some(pill) = rounded_rect_path(lx - pw * 0.5, ly - ph * 0.5, pw, ph, ph * 0.45) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], (235.0 * op).round() as u8);
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(col[0], col[1], col[2], (160.0 * op).round() as u8);
                let mut st = Stroke::default();
                st.width = 1.0;
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&pill, &bp, &st, Transform::identity(), None);
                composite_pm(img, &pm);
            }
        }
        fonts.draw_text_centered_y(img, &fitted, lx - tw * 0.5, ly, fs, tc.fg, op);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sequence(
    img: &mut RgbaImage,
    area: ContentBox,
    actors: &[SequenceActor],
    messages: &[SequenceMessage],
    progress: f64,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let scale = area.scale;
    let n = actors.len().max(1);
    let col_step = area.w / n as f32;
    let actor_w = (col_step * 0.78).clamp(84.0 * scale, 195.0 * scale);
    let actor_h = (52.0 * scale).clamp(36.0, 74.0);
    let actor_y = area.y + 4.0 * scale;
    let life_top = actor_y + actor_h + 10.0 * scale;
    let life_bottom = area.y + area.h - 10.0 * scale;

    let mut actor_x: HashMap<&str, (f32, [u8; 3])> = HashMap::new();
    for (i, a) in actors.iter().enumerate() {
        let cx = area.x + col_step * (i as f32 + 0.5);
        actor_x.insert(a.id.as_str(), (cx, resolve_hex(a.color.as_deref(), accent)));
    }

    // 1. Actor boxes + lifelines
    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        for a in actors {
            let &(cx, col) = actor_x.get(a.id.as_str()).unwrap();
            let mut pb = PathBuilder::new();
            pb.move_to(cx, life_top);
            pb.line_to(cx, life_bottom);
            if let Some(lp) = pb.finish() {
                let mut p = Paint::default();
                p.anti_alias = true;
                p.set_color_rgba8(tc.line[0], tc.line[1], tc.line[2], 125);
                let mut st = Stroke::default();
                st.width = (1.6 * scale).max(1.2);
                st.dash = StrokeDash::new(vec![6.0 * scale, 5.0 * scale], 0.0);
                pm.stroke_path(&lp, &p, &st, Transform::identity(), None);
            }
            if let Some(rect) = rounded_rect_path(cx - actor_w * 0.5, actor_y, actor_w, actor_h, 10.0 * scale) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], tc.card_bg[3]);
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(col[0], col[1], col[2], 210);
                let mut st = Stroke::default();
                st.width = 1.6 * scale;
                pm.fill_path(&rect, &fp, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&rect, &bp, &st, Transform::identity(), None);
            }
        }
        composite_pm(img, &pm);
    }

    for a in actors {
        let &(cx, _) = actor_x.get(a.id.as_str()).unwrap();
        let l_fs = (14.0 * scale).clamp(10.0, 21.0);
        let s_fs = (10.5 * scale).clamp(8.5, 15.0);
        let max_w = (actor_w - 14.0 * scale).max(36.0);
        let lbl = fonts.fit_text_width(&a.label, l_fs, max_w);
        let lw = fonts.measure_text_width(&lbl, l_fs);
        if let Some(sub) = a.sublabel.as_deref().filter(|s| !s.trim().is_empty()) {
            let fitted_sub = fonts.fit_text_width(sub, s_fs, max_w);
            let sw = fonts.measure_text_width(&fitted_sub, s_fs);
            fonts.draw_text_centered_y(img, &lbl, cx - lw * 0.5, actor_y + actor_h * 0.36, l_fs, tc.fg, 1.0);
            fonts.draw_text_centered_y(img, &fitted_sub, cx - sw * 0.5, actor_y + actor_h * 0.72, s_fs, tc.muted, 0.9);
        } else {
            fonts.draw_text_centered_y(img, &lbl, cx - lw * 0.5, actor_y + actor_h * 0.5, l_fs, tc.fg, 1.0);
        }
    }

    // 2. Animated message arrows
    let m_count = messages.len().max(1);
    let lane_h = ((life_bottom - life_top - 24.0 * scale) / m_count as f32).clamp(34.0 * scale, 78.0 * scale);
    let first_y = life_top + 28.0 * scale;
    let slice = 0.86 / m_count as f64;

    for (i, msg) in messages.iter().enumerate() {
        let start_p = i as f64 * slice;
        let local_p = ((progress - start_p) / (slice * 0.85)).clamp(0.0, 1.0);
        if local_p <= 0.01 {
            continue;
        }
        let &(fx, fc) = actor_x.get(msg.from.as_str()).unwrap();
        let &(tx, _) = actor_x.get(msg.to.as_str()).unwrap();
        let col = resolve_hex(msg.color.as_deref(), fc);
        let y = first_y + i as f32 * lane_h;
        let anim = smootherstep(local_p) as f32;
        let cur_x = fx + (tx - fx) * anim;
        let dir = if tx >= fx { 1.0 } else { -1.0 };

        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            let mut pb = PathBuilder::new();
            pb.move_to(fx, y);
            pb.line_to(cur_x, y);
            if let Some(path) = pb.finish() {
                let mut lp = Paint::default();
                lp.anti_alias = true;
                lp.set_color_rgba8(col[0], col[1], col[2], 235);
                let mut st = Stroke::default();
                st.width = (2.6 * scale).clamp(1.6, 4.0);
                if msg.dashed {
                    st.dash = StrokeDash::new(vec![7.0 * scale, 5.0 * scale], 0.0);
                }
                pm.stroke_path(&path, &lp, &st, Transform::identity(), None);
            }
            if anim > 0.15 {
                draw_arrow_head(&mut pm, cur_x, y, dir, 0.0, (9.5 * scale).clamp(6.0, 13.0), col, 240);
            }
            if local_p < 0.99 {
                if let Some(orb) = PathBuilder::from_circle(cur_x, y, 4.5 * scale) {
                    let mut op = Paint::default();
                    op.anti_alias = true;
                    op.set_color_rgba8(255, 255, 255, 245);
                    pm.fill_path(&orb, &op, FillRule::Winding, Transform::identity(), None);
                }
            }
            composite_pm(img, &pm);
        }

        let mid_x = (fx + tx) * 0.5;
        let l_fs = (12.5 * scale).clamp(9.5, 19.0);
        let fitted = fonts.fit_text_width(&msg.label, l_fs, (tx - fx).abs().max(actor_w) * 1.15);
        let lw = fonts.measure_text_width(&fitted, l_fs);
        let pw = lw + 16.0 * scale;
        let ph = l_fs * 1.55;
        let py = y - ph * 0.5 - 12.0 * scale;
        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            if let Some(pill) = rounded_rect_path(mid_x - pw * 0.5, py, pw, ph, ph * 0.42) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], (235.0 * anim as f64).round() as u8);
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
                composite_pm(img, &pm);
            }
        }
        fonts.draw_text_centered_y(img, &fitted, mid_x - lw * 0.5, py + ph * 0.5, l_fs, tc.fg, anim as f64);

        if let Some(det) = msg.detail.as_deref().filter(|s| !s.trim().is_empty()) {
            let d_fs = (10.0 * scale).clamp(8.5, 14.0);
            let f_det = fonts.fit_text_width(det, d_fs, (tx - fx).abs().max(actor_w) * 1.25);
            let dw = fonts.measure_text_width(&f_det, d_fs);
            fonts.draw_text_centered_y(img, &f_det, mid_x - dw * 0.5, y + 13.0 * scale, d_fs, tc.muted, anim as f64 * 0.9);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_orbit(
    img: &mut RgbaImage,
    area: ContentBox,
    center_label: &str,
    center_color: Option<&str>,
    center_radius: Option<f64>,
    bodies: &[OrbitBody],
    progress: f64,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let scale = area.scale;
    let is_portrait = img.height() > img.width();
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let max_rx = (area.w * 0.44).min(area.h * (if is_portrait { 0.45 } else { 0.56 }));
    let y_squash = if is_portrait { 0.88 } else { 0.72 };
    let sun_col = resolve_hex(center_color, [255, 188, 66]);
    let sun_r = (center_radius.unwrap_or(28.0) as f32 * scale).clamp(16.0, 58.0);

    // 1. Orbit ellipses + central glowing star
    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        for b in bodies {
            let rx = max_rx * b.orbit_radius as f32;
            let ry = rx * y_squash;
            let mut pb = PathBuilder::new();
            let segs = 72;
            for s in 0..=segs {
                let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
                let px = cx + rx * a.cos();
                let py = cy + ry * a.sin();
                if s == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            if let Some(op) = pb.finish() {
                let mut p = Paint::default();
                p.anti_alias = true;
                p.set_color_rgba8(tc.line[0], tc.line[1], tc.line[2], 95);
                let mut st = Stroke::default();
                st.width = (1.2 * scale).max(1.0);
                st.dash = StrokeDash::new(vec![4.0 * scale, 4.0 * scale], 0.0);
                pm.stroke_path(&op, &p, &st, Transform::identity(), None);
            }
        }

        for (mult, alpha) in [(2.1_f32, 28_u8), (1.55, 58), (1.22, 110)] {
            if let Some(c) = PathBuilder::from_circle(cx, cy, sun_r * mult) {
                let mut p = Paint::default();
                p.anti_alias = true;
                p.set_color_rgba8(sun_col[0], sun_col[1], sun_col[2], alpha);
                pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        if let Some(core) = PathBuilder::from_circle(cx, cy, sun_r) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(sun_col[0], sun_col[1], sun_col[2], 255);
            pm.fill_path(&core, &p, FillRule::Winding, Transform::identity(), None);
        }
        composite_pm(img, &pm);
    }

    let c_fs = (12.0 * scale).clamp(9.5, 18.0);
    let clbl = fonts.fit_text_width(center_label, c_fs, sun_r * 3.2);
    let cw = fonts.measure_text_width(&clbl, c_fs);
    fonts.draw_text_centered_y(img, &clbl, cx - cw * 0.5, cy + sun_r + 12.0 * scale, c_fs, tc.fg, 0.96);

    // 2. Orbiting bodies sorted top-to-bottom for clean depth
    let mut positioned: Vec<(f32, f32, f32, [u8; 3], &OrbitBody)> = bodies
        .iter()
        .map(|b| {
            let rx = max_rx * b.orbit_radius as f32;
            let ry = rx * y_squash;
            let angle = b.phase_deg.to_radians() + std::f64::consts::TAU * b.speed * progress;
            let px = cx + rx * angle.cos() as f32;
            let py = cy + ry * angle.sin() as f32;
            let pr = (b.size as f32 * scale * 0.85).clamp(4.5, 36.0);
            let col = resolve_hex(Some(&b.color), accent);
            (px, py, pr, col, b)
        })
        .collect();
    positioned.sort_by(|a, b| a.1.total_cmp(&b.1));

    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        for &(px, py, pr, col, b) in &positioned {
            if b.ring {
                let mut pb = PathBuilder::new();
                for s in 0..=40 {
                    let a = (s as f32 / 40.0) * std::f32::consts::TAU;
                    let rx = pr * 1.95;
                    let ry = pr * 0.58;
                    let x = px + rx * a.cos() * 0.94 - ry * a.sin() * 0.34;
                    let y = py + rx * a.cos() * 0.34 + ry * a.sin() * 0.94;
                    if s == 0 {
                        pb.move_to(x, y);
                    } else {
                        pb.line_to(x, y);
                    }
                }
                pb.close();
                if let Some(rp) = pb.finish() {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(235, 214, 175, 200);
                    let mut st = Stroke::default();
                    st.width = (2.4 * scale).max(1.5);
                    pm.stroke_path(&rp, &p, &st, Transform::identity(), None);
                }
            }
            if let Some(glow) = PathBuilder::from_circle(px, py, pr * 1.55) {
                let mut gp = Paint::default();
                gp.anti_alias = true;
                gp.set_color_rgba8(col[0], col[1], col[2], 62);
                pm.fill_path(&glow, &gp, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(body) = PathBuilder::from_circle(px, py, pr) {
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(col[0], col[1], col[2], 255);
                pm.fill_path(&body, &bp, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(spec) = PathBuilder::from_circle(px - pr * 0.28, py - pr * 0.28, (pr * 0.32).max(1.5)) {
                let mut sp = Paint::default();
                sp.anti_alias = true;
                sp.set_color_rgba8(255, 255, 255, 110);
                pm.fill_path(&spec, &sp, FillRule::Winding, Transform::identity(), None);
            }
        }
        composite_pm(img, &pm);
    }

    let lbl_fs = (11.0 * scale).clamp(8.5, 16.0);
    for &(px, py, pr, col, b) in &positioned {
        let text = if let Some(sub) = b.sublabel.as_deref().filter(|s| !s.trim().is_empty()) {
            format!("{} · {}", b.label, sub)
        } else {
            b.label.clone()
        };
        let fitted = fonts.fit_text_width(&text, lbl_fs, area.w * 0.34);
        let tw = fonts.measure_text_width(&fitted, lbl_fs);
        let pw = tw + 12.0 * scale;
        let ph = lbl_fs * 1.48;
        let lx = (px - pw * 0.5).clamp(area.x + 2.0, area.x + area.w - pw - 2.0);
        let ly = if py < cy {
            (py - pr - ph - 5.0 * scale).max(area.y)
        } else {
            (py + pr + 5.0 * scale).min(area.y + area.h - ph)
        };
        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            if let Some(pill) = rounded_rect_path(lx, ly, pw, ph, ph * 0.45) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], 215);
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(col[0], col[1], col[2], 145);
                let mut st = Stroke::default();
                st.width = 1.0;
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&pill, &bp, &st, Transform::identity(), None);
                composite_pm(img, &pm);
            }
        }
        fonts.draw_text_centered_y(img, &fitted, lx + 6.0 * scale, ly + ph * 0.5, lbl_fs, tc.fg, 0.96);
    }
}

fn format_stat_num(val: f64, target: f64) -> String {
    if target.fract().abs() < 0.01 {
        format!("{}", val.round() as i64)
    } else if target.abs() < 10.0 {
        format!("{val:.2}")
    } else {
        format!("{val:.1}")
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_stats(
    img: &mut RgbaImage,
    area: ContentBox,
    layout: StatsLayout,
    items: &[StatItem],
    progress: f64,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let scale = area.scale;
    let is_portrait = img.height() > img.width();
    let max_val = items
        .iter()
        .map(|it| it.max_value.unwrap_or(it.value).abs())
        .fold(1.0_f64, f64::max);

    match layout {
        StatsLayout::Bars => {
            let n = items.len().max(1);
            let row_h = (area.h / n as f32).clamp(44.0 * scale, 88.0 * scale);
            let top_y = area.y + ((area.h - row_h * n as f32) * 0.5).max(0.0);
            for (i, item) in items.iter().enumerate() {
                let p = smootherstep(((progress - i as f64 * 0.07) / 0.45).clamp(0.0, 1.0));
                let col = resolve_hex(item.color.as_deref(), accent);
                let ry = top_y + i as f32 * row_h;
                let ratio = ((item.value.abs() / item.max_value.unwrap_or(max_val).max(1e-6)) * p)
                    .clamp(0.0, 1.0) as f32;
                let bar_h = (row_h * 0.28).clamp(12.0 * scale, 22.0 * scale);
                let bar_y = ry + row_h * 0.50;

                if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
                    if let Some(track) = rounded_rect_path(area.x, bar_y, area.w, bar_h, bar_h * 0.5) {
                        let mut tp = Paint::default();
                        tp.anti_alias = true;
                        tp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], 215);
                        pm.fill_path(&track, &tp, FillRule::Winding, Transform::identity(), None);
                    }
                    let fw = (area.w * ratio).max(bar_h);
                    if ratio > 0.01 {
                        if let Some(fill) = rounded_rect_path(area.x, bar_y, fw, bar_h, bar_h * 0.5) {
                            let mut fp = Paint::default();
                            fp.anti_alias = true;
                            fp.set_color_rgba8(col[0], col[1], col[2], 238);
                            pm.fill_path(&fill, &fp, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                    composite_pm(img, &pm);
                }

                let l_fs = (15.5 * scale).clamp(11.0, 24.0);
                let v_str = format!(
                    "{}{}{}",
                    item.prefix.as_deref().unwrap_or(""),
                    format_stat_num(item.value * p, item.value),
                    item.unit.as_deref().unwrap_or("")
                );
                let vw = fonts.measure_text_width(&v_str, l_fs);
                let lbl = fonts.fit_text_width(&item.label, l_fs, (area.w - vw - 20.0 * scale).max(60.0));
                fonts.draw_text_centered_y(img, &lbl, area.x, bar_y - 14.0 * scale, l_fs, tc.fg, p.max(0.25));
                fonts.draw_text_centered_y(img, &v_str, area.x + area.w - vw, bar_y - 14.0 * scale, l_fs, col, 1.0);
                if let Some(note) = item.note.as_deref().filter(|s| !s.trim().is_empty()) {
                    let n_fs = (11.5 * scale).clamp(9.0, 16.0);
                    let fnote = fonts.fit_text_width(note, n_fs, area.w);
                    fonts.draw_text_centered_y(img, &fnote, area.x, bar_y + bar_h + 12.0 * scale, n_fs, tc.muted, 0.9);
                }
            }
        }
        StatsLayout::Cards => {
            let cols = if is_portrait { 2.min(items.len().max(1)) } else { items.len().clamp(1, 4) };
            let rows = (items.len() + cols - 1) / cols;
            let gap = 16.0 * scale;
            let cw = (area.w - gap * (cols as f32 - 1.0)) / cols as f32;
            let ch = ((area.h - gap * (rows as f32 - 1.0)) / rows as f32).clamp(90.0 * scale, 200.0 * scale);
            let start_y = area.y + ((area.h - (rows as f32 * ch + (rows as f32 - 1.0) * gap)) * 0.5).max(0.0);

            for (i, item) in items.iter().enumerate() {
                let p = smootherstep(((progress - i as f64 * 0.08) / 0.42).clamp(0.0, 1.0));
                let col = resolve_hex(item.color.as_deref(), accent);
                let c_idx = i % cols;
                let r_idx = i / cols;
                let x = area.x + c_idx as f32 * (cw + gap);
                let y = start_y + r_idx as f32 * (ch + gap);

                if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
                    if let Some(card) = rounded_rect_path(x, y, cw, ch, 14.0 * scale) {
                        let mut fp = Paint::default();
                        fp.anti_alias = true;
                        fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], tc.card_bg[3]);
                        let mut bp = Paint::default();
                        bp.anti_alias = true;
                        bp.set_color_rgba8(col[0], col[1], col[2], 195);
                        let mut st = Stroke::default();
                        st.width = 1.6 * scale;
                        pm.fill_path(&card, &fp, FillRule::Winding, Transform::identity(), None);
                        pm.stroke_path(&card, &bp, &st, Transform::identity(), None);
                        composite_pm(img, &pm);
                    }
                }

                let v_fs = (30.0 * scale).clamp(18.0, 50.0);
                let v_str = format!(
                    "{}{}{}",
                    item.prefix.as_deref().unwrap_or(""),
                    format_stat_num(item.value * p, item.value),
                    item.unit.as_deref().unwrap_or("")
                );
                let fv = fonts.fit_text_width(&v_str, v_fs, cw - 20.0 * scale);
                let vw = fonts.measure_text_width(&fv, v_fs);
                fonts.draw_text_centered_y(img, &fv, x + (cw - vw) * 0.5, y + ch * 0.38, v_fs, col, 1.0);

                let l_fs = (14.0 * scale).clamp(10.0, 21.0);
                let fl = fonts.fit_text_width(&item.label, l_fs, cw - 20.0 * scale);
                let lw = fonts.measure_text_width(&fl, l_fs);
                fonts.draw_text_centered_y(img, &fl, x + (cw - lw) * 0.5, y + ch * 0.68, l_fs, tc.fg, 0.96);

                if let Some(note) = item.note.as_deref().filter(|s| !s.trim().is_empty()) {
                    let n_fs = (11.0 * scale).clamp(8.5, 15.0);
                    let fn_str = fonts.fit_text_width(note, n_fs, cw - 20.0 * scale);
                    let nw = fonts.measure_text_width(&fn_str, n_fs);
                    fonts.draw_text_centered_y(img, &fn_str, x + (cw - nw) * 0.5, y + ch * 0.85, n_fs, tc.muted, 0.88);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timeline(
    img: &mut RgbaImage,
    area: ContentBox,
    steps: &[TimelineStep],
    progress: f64,
    tc: &ThemeColors,
    accent: [u8; 3],
    fonts: &FontChain,
) {
    let scale = area.scale;
    let is_portrait = img.height() > img.width();
    let n = steps.len().max(1);
    let beam = smootherstep((progress / 0.85).clamp(0.0, 1.0)) as f32;

    if is_portrait {
        let sx = area.x + 36.0 * scale;
        let top_y = area.y + 32.0 * scale;
        let bot_y = area.y + area.h - 32.0 * scale;
        let span = (bot_y - top_y).max(40.0);
        let step_y = if n > 1 { span / (n - 1) as f32 } else { 0.0 };

        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            let mut pb = PathBuilder::new();
            pb.move_to(sx, top_y);
            pb.line_to(sx, bot_y);
            if let Some(p) = pb.finish() {
                let mut lp = Paint::default();
                lp.anti_alias = true;
                lp.set_color_rgba8(tc.line[0], tc.line[1], tc.line[2], 95);
                let mut st = Stroke::default();
                st.width = 3.0 * scale;
                pm.stroke_path(&p, &lp, &st, Transform::identity(), None);
            }
            let mut apb = PathBuilder::new();
            apb.move_to(sx, top_y);
            apb.line_to(sx, top_y + span * beam);
            if let Some(p) = apb.finish() {
                let mut lp = Paint::default();
                lp.anti_alias = true;
                lp.set_color_rgba8(accent[0], accent[1], accent[2], 235);
                let mut st = Stroke::default();
                st.width = 4.0 * scale;
                pm.stroke_path(&p, &lp, &st, Transform::identity(), None);
            }
            composite_pm(img, &pm);
        }

        let card_x = sx + 34.0 * scale;
        let card_w = (area.x + area.w - card_x).max(140.0);
        let card_h = (if n > 1 { step_y * 0.78 } else { 96.0 * scale }).clamp(58.0 * scale, 112.0 * scale);
        for (i, stp) in steps.iter().enumerate() {
            let cy = if n == 1 { area.y + area.h * 0.5 } else { top_y + i as f32 * step_y };
            let thresh = i as f64 / n.max(1) as f64 * 0.85;
            let op = smootherstep(((progress - thresh) / 0.16).clamp(0.0, 1.0));
            if op <= 0.02 {
                continue;
            }
            let col = resolve_hex(stp.color.as_deref(), accent);
            if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
                if let Some(c) = PathBuilder::from_circle(sx, cy, 14.0 * scale) {
                    let mut fp = Paint::default();
                    fp.anti_alias = true;
                    fp.set_color_rgba8(col[0], col[1], col[2], (240.0 * op).round() as u8);
                    pm.fill_path(&c, &fp, FillRule::Winding, Transform::identity(), None);
                }
                if let Some(card) = rounded_rect_path(card_x, cy - card_h * 0.5, card_w, card_h, 12.0 * scale) {
                    let mut fp = Paint::default();
                    fp.anti_alias = true;
                    fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], (tc.card_bg[3] as f64 * op).round() as u8);
                    let mut bp = Paint::default();
                    bp.anti_alias = true;
                    bp.set_color_rgba8(col[0], col[1], col[2], (190.0 * op).round() as u8);
                    let mut strk = Stroke::default();
                    strk.width = 1.4 * scale;
                    pm.fill_path(&card, &fp, FillRule::Winding, Transform::identity(), None);
                    pm.stroke_path(&card, &bp, &strk, Transform::identity(), None);
                }
                composite_pm(img, &pm);
            }
            let b_fs = (11.5 * scale).clamp(9.0, 16.0);
            let t_fs = (16.0 * scale).clamp(11.5, 24.0);
            let d_fs = (12.5 * scale).clamp(9.5, 18.0);
            fonts.draw_text_centered_y(img, &stp.badge, card_x + 14.0 * scale, cy - card_h * 0.28, b_fs, col, op);
            let ft = fonts.fit_text_width(&stp.title, t_fs, card_w - 28.0 * scale);
            fonts.draw_text_centered_y(img, &ft, card_x + 14.0 * scale, cy + 2.0 * scale, t_fs, tc.fg, op);
            if let Some(det) = stp.detail.as_deref().filter(|s| !s.trim().is_empty()) {
                let fd = fonts.fit_text_width(det, d_fs, card_w - 28.0 * scale);
                fonts.draw_text_centered_y(img, &fd, card_x + 14.0 * scale, cy + card_h * 0.30, d_fs, tc.muted, op * 0.92);
            }
        }
        return;
    }

    // Horizontal spine for 16:9 / landscape
    let left_x = area.x + 68.0 * scale;
    let right_x = area.x + area.w - 68.0 * scale;
    let spine_y = area.y + area.h * 0.50;
    let span = (right_x - left_x).max(60.0);
    let step_x = if n > 1 { span / (n - 1) as f32 } else { 0.0 };

    if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
        let mut pb = PathBuilder::new();
        pb.move_to(left_x, spine_y);
        pb.line_to(right_x, spine_y);
        if let Some(p) = pb.finish() {
            let mut lp = Paint::default();
            lp.anti_alias = true;
            lp.set_color_rgba8(tc.line[0], tc.line[1], tc.line[2], 95);
            let mut st = Stroke::default();
            st.width = 3.2 * scale;
            pm.stroke_path(&p, &lp, &st, Transform::identity(), None);
        }
        let mut apb = PathBuilder::new();
        apb.move_to(left_x, spine_y);
        apb.line_to(left_x + span * beam, spine_y);
        if let Some(p) = apb.finish() {
            let mut lp = Paint::default();
            lp.anti_alias = true;
            lp.set_color_rgba8(accent[0], accent[1], accent[2], 235);
            let mut st = Stroke::default();
            st.width = 4.2 * scale;
            pm.stroke_path(&p, &lp, &st, Transform::identity(), None);
        }
        composite_pm(img, &pm);
    }

    let card_w = ((span / n.max(1) as f32) * 1.32).clamp(150.0 * scale, 250.0 * scale);
    let card_h = (area.h * 0.34).clamp(76.0 * scale, 128.0 * scale);
    for (i, stp) in steps.iter().enumerate() {
        let cx = if n == 1 { area.x + area.w * 0.5 } else { left_x + i as f32 * step_x };
        let thresh = i as f64 / n.max(1) as f64 * 0.82;
        let op = smootherstep(((progress - thresh) / 0.16).clamp(0.0, 1.0));
        if op <= 0.02 {
            continue;
        }
        let col = resolve_hex(stp.color.as_deref(), accent);
        let above = i % 2 == 0;
        let card_x = (cx - card_w * 0.5).clamp(area.x, area.x + area.w - card_w);
        let card_y = if above {
            (spine_y - 28.0 * scale - card_h).max(area.y)
        } else {
            (spine_y + 28.0 * scale).min(area.y + area.h - card_h)
        };

        if let Some(mut pm) = Pixmap::new(img.width(), img.height()) {
            let mut stem = PathBuilder::new();
            stem.move_to(cx, spine_y);
            stem.line_to(cx, if above { card_y + card_h } else { card_y });
            if let Some(sp) = stem.finish() {
                let mut lp = Paint::default();
                lp.anti_alias = true;
                lp.set_color_rgba8(col[0], col[1], col[2], (190.0 * op).round() as u8);
                let mut strk = Stroke::default();
                strk.width = 1.6 * scale;
                pm.stroke_path(&sp, &lp, &strk, Transform::identity(), None);
            }
            if let Some(dot) = PathBuilder::from_circle(cx, spine_y, 11.0 * scale) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(col[0], col[1], col[2], (245.0 * op).round() as u8);
                pm.fill_path(&dot, &fp, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(card) = rounded_rect_path(card_x, card_y, card_w, card_h, 12.0 * scale) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(tc.card_bg[0], tc.card_bg[1], tc.card_bg[2], (tc.card_bg[3] as f64 * op).round() as u8);
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(col[0], col[1], col[2], (190.0 * op).round() as u8);
                let mut strk = Stroke::default();
                strk.width = 1.5 * scale;
                pm.fill_path(&card, &fp, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&card, &bp, &strk, Transform::identity(), None);
            }
            composite_pm(img, &pm);
        }

        let b_fs = (11.0 * scale).clamp(8.5, 16.0);
        let t_fs = (14.5 * scale).clamp(11.0, 22.0);
        let d_fs = (11.5 * scale).clamp(9.0, 16.0);
        let fb = fonts.fit_text_width(&stp.badge, b_fs, card_w - 22.0 * scale);
        let ft = fonts.fit_text_width(&stp.title, t_fs, card_w - 22.0 * scale);
        fonts.draw_text_centered_y(img, &fb, card_x + 12.0 * scale, card_y + card_h * 0.24, b_fs, col, op);
        fonts.draw_text_centered_y(img, &ft, card_x + 12.0 * scale, card_y + card_h * 0.50, t_fs, tc.fg, op);
        if let Some(det) = stp.detail.as_deref().filter(|s| !s.trim().is_empty()) {
            let fd = fonts.fit_text_width(det, d_fs, card_w - 22.0 * scale);
            fonts.draw_text_centered_y(img, &fd, card_x + 12.0 * scale, card_y + card_h * 0.77, d_fs, tc.muted, op * 0.92);
        }
    }
}

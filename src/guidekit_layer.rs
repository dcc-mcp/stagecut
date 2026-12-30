//! Native GuideKit annotation & raster integration for StageCut videos and screenshots.
//!
//! Embeds the pure-Rust `guidekit` protocol + pixel rasterizer (Beer-Lambert wet
//! ink, 4×4 MSAA non-darkening chisel highlighter, animated two-pass marching-ants
//! + 8-handle marquee selection, frosted glass platters) directly inside StageCut
//! with camera-view coordinate locking and StageCut `FontChain` typography.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Result};
use guidekit::ink::{InkSample, InkStroke};
use guidekit::presentation::{
    Bounds, NoteAppearance, Placement, Point, RenderFrame, RenderedMark, TextAlign,
};
use guidekit::raster::{
    frame_ink_duration, render_frame_at, PixelFormat, RasterBuffer, Rgba as GkRgba,
};
use image::RgbaImage;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::fonts::FontChain;
use crate::scaling::{Crop, View};
use crate::screenplay::Rect;

fn default_ink_style() -> String {
    "hand".to_string()
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_true() -> bool {
    true
}

fn default_scale() -> f32 {
    1.0
}

fn default_coord_space() -> String {
    "surface".to_string()
}

/// Timed GuideKit annotation cue on `edit.guidekit`, mapped through StageCut's
/// camera view so hand-drawn ink, chisel highlights, and marquees stay locked to UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuideKitCue {
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    /// GuideKit `guidekit.agent-mark.v1` mark objects (`brush`, `marquee`, `circle`, `arrow`, `platter`, ...).
    #[schemars(length(min = 1))]
    pub marks: Vec<Value>,
    /// Optional named target rectangles in recording pixels (for `anchor: { target_id }`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub targets: BTreeMap<String, Rect>,
    /// Default stroke rendering style: `"hand"` (default) or `"clean"`.
    #[serde(default = "default_ink_style")]
    pub ink_style: String,
    /// Theme palette tokens: `"dark"` (default) or `"light"`.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Replay pen-stroke timing & marching ants over story time (default `true`).
    #[serde(default = "default_true")]
    pub animate_pen: bool,
    /// Logical surface scale (`1.0`, `1.5`, or `2.0`).
    #[serde(default = "default_scale")]
    pub scale: f32,
    /// Input coordinate space: `"surface"` (default), `"normalized_1000"`, or `"picture_px"`.
    #[serde(default = "default_coord_space")]
    pub coordinate_space: String,
}

#[derive(Debug, Clone)]
pub struct CompiledGuideKitCue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub animate_pen: bool,
    pub frame: RenderFrame,
    pub ink_duration_s: f64,
}

/// Validate and pre-compile all `edit.guidekit` cues against source dimensions.
pub fn compile_guidekit_cues(
    cues: &[GuideKitCue],
    surface_w: u32,
    surface_h: u32,
    story_duration_ms: f64,
) -> Result<Vec<CompiledGuideKitCue>> {
    let mut compiled = Vec::with_capacity(cues.len());
    for (idx, cue) in cues.iter().enumerate() {
        if cue.start_ms < 0
            || cue.end_ms <= cue.start_ms
            || (cue.end_ms as f64) > story_duration_ms + 1.0
        {
            bail!("edit.guidekit[{idx}]: interval must stay within story duration");
        }
        if cue.marks.is_empty() {
            bail!("edit.guidekit[{idx}]: marks must not be empty");
        }
        let frame = compile_marks_to_frame(
            &format!("stagecut_cue_{idx}"),
            &cue.marks,
            &cue.targets,
            surface_w,
            surface_h,
            &cue.ink_style,
            &cue.theme,
            cue.scale,
            &cue.coordinate_space,
        )
        .map_err(|e| anyhow!("edit.guidekit[{idx}]: {e}"))?;
        let ink_duration_s = frame_ink_duration(&frame);
        compiled.push(CompiledGuideKitCue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            animate_pen: cue.animate_pen,
            frame,
            ink_duration_s,
        });
    }
    Ok(compiled)
}

#[allow(clippy::too_many_arguments)]
fn compile_marks_to_frame(
    step_id: &str,
    marks: &[Value],
    targets: &BTreeMap<String, Rect>,
    width: u32,
    height: u32,
    ink_style: &str,
    theme: &str,
    scale: f32,
    coordinate_space: &str,
) -> Result<RenderFrame> {
    let target_map: serde_json::Map<String, Value> = targets
        .iter()
        .map(|(k, r)| {
            (
                k.clone(),
                json!({
                    "x": r.x,
                    "y": r.y,
                    "width": r.width,
                    "height": r.height
                }),
            )
        })
        .collect();
    let mut req = json!({
        "protocol": guidekit::AGENT_MARK_PROTOCOL,
        "operation": "show",
        "guide_id": "stagecut",
        "step_id": step_id,
        "surface": {
            "id": "stagecut.canvas",
            "clip": { "x": 0.0, "y": 0.0, "width": width as f64, "height": height as f64 },
            "scale": scale,
            "theme": theme,
            "ink_style": ink_style
        },
        "coordinate_space": coordinate_space,
        "targets": target_map,
        "marks": marks,
        "generation": 1
    });
    if coordinate_space == "picture_px" {
        req["picture"] = json!({ "width": width as f64, "height": height as f64 });
    }
    let raw = guidekit::render_agent_mark_json(&req.to_string()).map_err(|e| anyhow!(e))?;
    let frame: RenderFrame =
        serde_json::from_str(&raw).map_err(|e| anyhow!("decode guidekit frame: {e}"))?;
    Ok(frame)
}

/// Ensure card `Note` marks never violate `guidekit::raster`'s internal `12 px`
/// card margin clamp when rendering to compact output thumbnails (e.g. `320×180`).
fn clamp_frame_for_output(mut frame: RenderFrame, out_w: u32, out_h: u32) -> RenderFrame {
    let has_card_note = frame.items.iter().any(|item| {
        matches!(
            item,
            RenderedMark::Note {
                appearance: NoteAppearance::Card,
                ..
            }
        )
    });
    if has_card_note {
        let avail_w = (out_w as f32 - 26.0).max(0.0);
        let avail_h = (out_h as f32 - 26.0).max(0.0);
        if avail_w < 1.0 || avail_h < 1.0 {
            frame.items.retain(|item| {
                !matches!(
                    item,
                    RenderedMark::Note {
                        appearance: NoteAppearance::Card,
                        ..
                    }
                )
            });
        } else {
            let max_scale = (avail_w / 276.0).min(avail_h / 94.0);
            if frame.scale > max_scale {
                frame.scale = max_scale;
            }
        }
    }
    frame
}

/// Render all active `edit.guidekit` cues onto the output canvas frame, mapped
/// through `view` and clipped cleanly inside `output_region`.
pub fn render_guidekit_cues(
    out: &mut RgbaImage,
    view: View,
    output_region: Crop,
    cues: &[CompiledGuideKitCue],
    story_ms: f64,
    reduced_motion: bool,
    fonts: &FontChain,
) {
    if cues.is_empty() {
        return;
    }
    let out_w = out.width();
    let out_h = out.height();
    let mut buf = RasterBuffer::new(out_w, out_h, PixelFormat::Rgba8Premul);

    for cue in cues {
        let s = cue.start_ms as f64;
        let e = cue.end_ms as f64;
        if story_ms < s || story_ms >= e {
            continue;
        }
        let opacity = cue_interval_fade(story_ms, s, e) as f32;
        if opacity <= 0.001 {
            continue;
        }
        let mapped = clamp_frame_for_output(map_frame_through_view(&cue.frame, view), out_w, out_h);
        let elapsed_s = if cue.animate_pen && !reduced_motion {
            ((story_ms - s) / 1000.0).max(0.0)
        } else {
            cue.ink_duration_s + 1.0
        };
        buf.clear();
        let dirty = render_frame_at(&mapped, elapsed_s, 1.0, &mut buf);
        if !dirty.is_empty() {
            composite_clipped_premul_rgba(out, &buf, output_region, opacity);
        }
        render_typography(
            out,
            &mapped,
            output_region,
            elapsed_s,
            opacity as f64,
            fonts,
        );
    }
}

/// Render GuideKit marks directly onto a still PNG screenshot (`stagecut annotate`).
pub fn render_guidekit_marks_onto_image(
    img: &mut RgbaImage,
    marks: &[Value],
    ink_style: Option<&str>,
    theme: Option<&str>,
    elapsed_s: Option<f64>,
    fonts: &FontChain,
) -> Result<()> {
    if marks.is_empty() {
        return Ok(());
    }
    let w = img.width();
    let h = img.height();
    let frame = compile_marks_to_frame(
        "annotate",
        marks,
        &BTreeMap::new(),
        w,
        h,
        ink_style.unwrap_or("hand"),
        theme.unwrap_or("dark"),
        1.0,
        "surface",
    )?;
    let t = elapsed_s.unwrap_or_else(|| frame_ink_duration(&frame) + 1.0);
    let frame = clamp_frame_for_output(frame, w, h);
    let mut buf = RasterBuffer::new(w, h, PixelFormat::Rgba8Premul);
    render_frame_at(&frame, t, 1.0, &mut buf);
    let full = Crop {
        x: 0,
        y: 0,
        width: w,
        height: h,
    };
    composite_clipped_premul_rgba(img, &buf, full, 1.0);
    render_typography(img, &frame, full, t, 1.0, fonts);
    Ok(())
}

fn cue_interval_fade(ms: f64, start_ms: f64, end_ms: f64) -> f64 {
    let fade = 140.0_f64.min((end_ms - start_ms) * 0.25).max(1.0);
    let fin = ((ms - start_ms) / fade).clamp(0.0, 1.0);
    let fout = ((end_ms - ms) / fade).clamp(0.0, 1.0);
    fin.min(fout)
}

fn map_point(view: View, p: Point) -> Point {
    let [mx, my] = view.map_point(p.x as f64, p.y as f64);
    Point {
        x: mx as f32,
        y: my as f32,
    }
}

fn map_bounds(view: View, b: Bounds) -> Bounds {
    let [mx, my, mw, mh] = view.map_rect(b.x as f64, b.y as f64, b.width as f64, b.height as f64);
    Bounds {
        x: mx as f32,
        y: my as f32,
        width: mw.max(0.0) as f32,
        height: mh.max(0.0) as f32,
    }
}

fn map_strokes(view: View, strokes: &[InkStroke], scale_mul: f32) -> Vec<InkStroke> {
    strokes
        .iter()
        .map(|st| {
            st.iter()
                .map(|s| {
                    let [mx, my] = view.map_point(s.x as f64, s.y as f64);
                    InkSample {
                        x: mx as f32,
                        y: my as f32,
                        w: (s.w * scale_mul).max(0.5),
                        t: s.t,
                    }
                })
                .collect()
        })
        .collect()
}

fn map_frame_through_view(frame: &RenderFrame, view: View) -> RenderFrame {
    let sx = (1.0 / view.step_x.abs().max(1e-6)) as f32;
    let sy = (1.0 / view.step_y.abs().max(1e-6)) as f32;
    let scale_mul = sx.min(sy).clamp(0.25, 8.0);
    let items = frame
        .items
        .iter()
        .map(|item| match item {
            RenderedMark::Circle {
                id,
                bounds,
                stroke_width,
                perspective_tilt,
                color,
                ink,
            } => RenderedMark::Circle {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                stroke_width: stroke_width * scale_mul,
                perspective_tilt: *perspective_tilt,
                color: color.clone(),
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Arrow {
                id,
                from,
                to,
                stroke_width,
                elevation,
                color,
                ink,
            } => RenderedMark::Arrow {
                id: id.clone(),
                from: map_point(view, *from),
                to: map_point(view, *to),
                stroke_width: stroke_width * scale_mul,
                elevation: elevation * scale_mul,
                color: color.clone(),
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Underline {
                id,
                from,
                to,
                stroke_width,
                color,
                ink,
            } => RenderedMark::Underline {
                id: id.clone(),
                from: map_point(view, *from),
                to: map_point(view, *to),
                stroke_width: stroke_width * scale_mul,
                color: color.clone(),
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Note {
                id,
                anchor,
                placement,
                heading,
                heading_font,
                body,
                body_font,
                appearance,
                badge_number,
                color,
            } => RenderedMark::Note {
                id: id.clone(),
                anchor: map_point(view, *anchor),
                placement: *placement,
                heading: heading.clone(),
                heading_font: heading_font.clone(),
                body: body.clone(),
                body_font: body_font.clone(),
                appearance: *appearance,
                badge_number: *badge_number,
                color: color.clone(),
            },
            RenderedMark::Freehand {
                id,
                segments,
                stroke_width,
                ink,
            } => RenderedMark::Freehand {
                id: id.clone(),
                segments: segments
                    .iter()
                    .map(|s| s.iter().map(|p| map_point(view, *p)).collect())
                    .collect(),
                stroke_width: stroke_width * scale_mul,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Polyline {
                id,
                segments,
                stroke_width,
                ink,
            } => RenderedMark::Polyline {
                id: id.clone(),
                segments: segments
                    .iter()
                    .map(|s| s.iter().map(|p| map_point(view, *p)).collect())
                    .collect(),
                stroke_width: stroke_width * scale_mul,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Brush {
                id,
                segments,
                stroke_width,
                stroke_color,
                opacity,
                cap,
                join,
                nib,
                ink,
            } => RenderedMark::Brush {
                id: id.clone(),
                segments: segments
                    .iter()
                    .map(|s| s.iter().map(|p| map_point(view, *p)).collect())
                    .collect(),
                stroke_width: stroke_width * scale_mul,
                stroke_color: stroke_color.clone(),
                opacity: *opacity,
                cap: *cap,
                join: *join,
                nib: *nib,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Text {
                id,
                position,
                text,
                font,
                font_family,
                font_size,
                line_height,
                text_style,
                emphasized,
                color,
                max_width,
                align,
            } => RenderedMark::Text {
                id: id.clone(),
                position: map_point(view, *position),
                text: text.clone(),
                font: *font,
                font_family: font_family.clone(),
                font_size: font_size * scale_mul,
                line_height: line_height.map(|l| l * scale_mul),
                text_style: *text_style,
                emphasized: *emphasized,
                color: color.clone(),
                max_width: max_width.map(|w| w * scale_mul),
                align: *align,
            },
            RenderedMark::Gesture {
                id,
                from,
                to,
                duration_ms,
                animated,
                ghost_pointer,
                stroke_width,
            } => RenderedMark::Gesture {
                id: id.clone(),
                from: map_point(view, *from),
                to: map_point(view, *to),
                duration_ms: *duration_ms,
                animated: *animated,
                ghost_pointer: ghost_pointer.map(|p| map_point(view, p)),
                stroke_width: stroke_width * scale_mul,
            },
            RenderedMark::Pointer {
                id,
                position,
                state,
                button,
                angle,
                label,
                label_font,
                color,
                motion,
                settle_ms,
                treatment,
                speed_preset,
                trail,
                smear,
            } => RenderedMark::Pointer {
                id: id.clone(),
                position: map_point(view, *position),
                state: *state,
                button: *button,
                angle: *angle,
                label: label.clone(),
                label_font: label_font.clone(),
                color: color.clone(),
                motion: *motion,
                settle_ms: *settle_ms,
                treatment: *treatment,
                speed_preset: *speed_preset,
                trail: *trail,
                smear: *smear,
            },
            RenderedMark::Ripple {
                id,
                center,
                radius,
                duration_ms,
                animated,
                color,
                stroke_width,
            } => RenderedMark::Ripple {
                id: id.clone(),
                center: map_point(view, *center),
                radius: radius * scale_mul,
                duration_ms: *duration_ms,
                animated: *animated,
                color: color.clone(),
                stroke_width: stroke_width * scale_mul,
            },
            RenderedMark::Spotlight {
                id,
                hole,
                radius,
                dim,
            } => RenderedMark::Spotlight {
                id: id.clone(),
                hole: map_bounds(view, *hole),
                radius: radius * scale_mul,
                dim: *dim,
            },
            RenderedMark::Rect {
                id,
                bounds,
                radius,
                fill,
                stroke,
                stroke_width,
                opacity,
                ink,
            } => RenderedMark::Rect {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                radius: radius * scale_mul,
                fill: fill.clone(),
                stroke: stroke.clone(),
                stroke_width: stroke_width * scale_mul,
                opacity: *opacity,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Line {
                id,
                from,
                to,
                stroke_width,
                color,
                opacity,
                cap,
                dashed,
                ink,
            } => RenderedMark::Line {
                id: id.clone(),
                from: map_point(view, *from),
                to: map_point(view, *to),
                stroke_width: stroke_width * scale_mul,
                color: color.clone(),
                opacity: *opacity,
                cap: *cap,
                dashed: *dashed,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Arc {
                id,
                center,
                radius,
                start_degrees,
                end_degrees,
                stroke_width,
                color,
                opacity,
                cap,
                ink,
            } => RenderedMark::Arc {
                id: id.clone(),
                center: map_point(view, *center),
                radius: radius * scale_mul,
                start_degrees: *start_degrees,
                end_degrees: *end_degrees,
                stroke_width: stroke_width * scale_mul,
                color: color.clone(),
                opacity: *opacity,
                cap: *cap,
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Platter {
                id,
                bounds,
                desired_bounds,
                placement_offset,
                heading,
                heading_font,
                body,
                body_font,
                text_style,
                font_size,
                line_height,
                emphasized,
                tint,
                foreground,
                radius,
                padding_x,
                padding_y,
                dismissible,
                motion,
                settle_ms,
            } => RenderedMark::Platter {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                desired_bounds: desired_bounds.map(|b| map_bounds(view, b)),
                placement_offset: *placement_offset,
                heading: heading.clone(),
                heading_font: heading_font.clone(),
                body: body.clone(),
                body_font: body_font.clone(),
                text_style: *text_style,
                font_size: font_size * scale_mul,
                line_height: line_height * scale_mul,
                emphasized: *emphasized,
                tint: tint.clone(),
                foreground: foreground.clone(),
                radius: radius * scale_mul,
                padding_x: padding_x * scale_mul,
                padding_y: padding_y * scale_mul,
                dismissible: *dismissible,
                motion: *motion,
                settle_ms: *settle_ms,
            },
            RenderedMark::Marquee {
                id,
                bounds,
                points,
                radius,
                marching_ants,
                handles,
                dim_outside,
                drag_sweep,
                size_badge,
                label,
                color,
                action,
            } => RenderedMark::Marquee {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                points: points.iter().map(|p| map_point(view, *p)).collect(),
                radius: radius * scale_mul,
                marching_ants: *marching_ants,
                handles: *handles,
                dim_outside: *dim_outside,
                drag_sweep: *drag_sweep,
                size_badge: *size_badge,
                label: label.clone(),
                color: color.clone(),
                action: *action,
            },
            RenderedMark::Whiteboard {
                id,
                bounds,
                title,
                paper,
                background,
                border,
                radius,
                pull_out,
                dim_outside,
                dismissible,
            } => RenderedMark::Whiteboard {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                title: title.clone(),
                paper: *paper,
                background: background.clone(),
                border: border.clone(),
                radius: radius * scale_mul,
                pull_out: *pull_out,
                dim_outside: *dim_outside,
                dismissible: *dismissible,
            },
            RenderedMark::Reply {
                id,
                bounds,
                desired_bounds,
                placement_offset,
                title,
                lines,
                interval_ms,
                instant,
                font_family,
                font_size,
                line_height,
                tint,
                foreground,
                accent,
                radius,
                padding_x,
                padding_y,
                motion,
                settle_ms,
            } => RenderedMark::Reply {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                desired_bounds: desired_bounds.map(|b| map_bounds(view, b)),
                placement_offset: *placement_offset,
                title: title.clone(),
                lines: lines.clone(),
                interval_ms: *interval_ms,
                instant: *instant,
                font_family: font_family.clone(),
                font_size: font_size * scale_mul,
                line_height: line_height * scale_mul,
                tint: tint.clone(),
                foreground: foreground.clone(),
                accent: accent.clone(),
                radius: radius * scale_mul,
                padding_x: padding_x * scale_mul,
                padding_y: padding_y * scale_mul,
                motion: *motion,
                settle_ms: *settle_ms,
            },
            RenderedMark::Callout {
                id,
                anchor,
                badge_center,
                step,
                label,
                placement,
                color,
                ink,
            } => RenderedMark::Callout {
                id: id.clone(),
                anchor: map_point(view, *anchor),
                badge_center: map_point(view, *badge_center),
                step: *step,
                label: label.clone(),
                placement: *placement,
                color: color.clone(),
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::Box3d {
                id,
                bounds,
                front,
                back,
                stroke_width,
                color,
                fill_opacity,
                show_axes,
                label,
                ink,
            } => RenderedMark::Box3d {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                front: front.map(|p| map_point(view, p)),
                back: back.map(|p| map_point(view, p)),
                stroke_width: stroke_width * scale_mul,
                color: color.clone(),
                fill_opacity: *fill_opacity,
                show_axes: *show_axes,
                label: label.clone(),
                ink: map_strokes(view, ink, scale_mul),
            },
            RenderedMark::StatusPill {
                id,
                bounds,
                variant,
                title,
                detail,
                countdown_ms,
                shimmer_period_ms,
                color,
                dismissible,
            } => RenderedMark::StatusPill {
                id: id.clone(),
                bounds: map_bounds(view, *bounds),
                variant: *variant,
                title: title.clone(),
                detail: detail.clone(),
                countdown_ms: *countdown_ms,
                shimmer_period_ms: *shimmer_period_ms,
                color: color.clone(),
                dismissible: *dismissible,
            },
        })
        .collect();
    RenderFrame {
        clip: map_bounds(view, frame.clip),
        scale: (frame.scale * scale_mul).clamp(0.5, 4.0),
        items,
        ..frame.clone()
    }
}

fn composite_clipped_premul_rgba(
    dst: &mut RgbaImage,
    src: &RasterBuffer,
    region: Crop,
    opacity: f32,
) {
    let x0 = region.x.min(dst.width());
    let y0 = region.y.min(dst.height());
    let x1 = (region.x + region.width).min(dst.width()).min(src.width());
    let y1 = (region.y + region.height)
        .min(dst.height())
        .min(src.height());
    let stride = src.stride();
    let src_data = src.data();
    let dst_w = dst.width() as usize;
    let dst_raw = dst.as_mut();
    let op = opacity.clamp(0.0, 1.0);
    for y in y0..y1 {
        let s_row = y as usize * stride;
        let d_row = y as usize * dst_w * 4;
        for x in x0..x1 {
            let so = s_row + x as usize * 4;
            let sa_raw = src_data[so + 3];
            if sa_raw == 0 {
                continue;
            }
            let sr = (src_data[so] as f32 / 255.0) * op;
            let sg = (src_data[so + 1] as f32 / 255.0) * op;
            let sb = (src_data[so + 2] as f32 / 255.0) * op;
            let sa = (sa_raw as f32 / 255.0) * op;
            let inv = 1.0 - sa;
            let doff = d_row + x as usize * 4;
            let dr = dst_raw[doff] as f32 / 255.0;
            let dg = dst_raw[doff + 1] as f32 / 255.0;
            let db = dst_raw[doff + 2] as f32 / 255.0;
            dst_raw[doff] = ((sr + dr * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
            dst_raw[doff + 1] = ((sg + dg * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
            dst_raw[doff + 2] = ((sb + db * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
            dst_raw[doff + 3] = 255;
        }
    }
}

fn hex_to_rgb(hex: &str) -> [u8; 3] {
    let c = GkRgba::from_hex(hex, 1.0);
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn render_typography(
    out: &mut RgbaImage,
    frame: &RenderFrame,
    region: Crop,
    elapsed_s: f64,
    opacity: f64,
    fonts: &FontChain,
) {
    let accent_rgb = hex_to_rgb(&frame.tokens.accent);
    for item in &frame.items {
        match item {
            RenderedMark::Text {
                position,
                text,
                font_size,
                line_height,
                color,
                max_width,
                align,
                ..
            } => {
                let rgb = hex_to_rgb(color);
                let lum = 0.299 * (rgb[0] as f32 / 255.0)
                    + 0.587 * (rgb[1] as f32 / 255.0)
                    + 0.114 * (rgb[2] as f32 / 255.0);
                let size = font_size.clamp(10.0, 96.0);
                let lh = line_height.unwrap_or(size * 1.38);
                let box_w = max_width.unwrap_or(0.0);
                for (li, raw_line) in text.split('\n').enumerate() {
                    let fitted = match max_width {
                        Some(mw) => fonts.fit_text_width(raw_line, size, *mw),
                        None => std::borrow::Cow::Borrowed(raw_line),
                    };
                    let tw = fonts.measure_text_width(&fitted, size);
                    let lx = match align {
                        TextAlign::Left => position.x,
                        TextAlign::Center => {
                            if box_w > 0.0 {
                                position.x + ((box_w - tw) * 0.5).max(0.0)
                            } else {
                                position.x - tw * 0.5
                            }
                        }
                        TextAlign::Right => {
                            if box_w > 0.0 {
                                position.x + (box_w - tw).max(0.0)
                            } else {
                                position.x - tw
                            }
                        }
                    };
                    let ly = position.y + size + li as f32 * lh;
                    if lum > 0.48 {
                        fonts.draw_text_baseline(
                            out,
                            &fitted,
                            lx + 1.5,
                            ly + 1.5,
                            size,
                            [0, 0, 0],
                            opacity * 0.65,
                        );
                    }
                    fonts.draw_text_baseline(out, &fitted, lx, ly, size, rgb, opacity);
                }
            }
            RenderedMark::Platter {
                bounds,
                heading,
                body,
                font_size,
                foreground,
                padding_x,
                padding_y,
                ..
            } => {
                let fg_rgb = hex_to_rgb(foreground);
                let size = font_size.clamp(11.0, 48.0);
                let x = bounds.x + padding_x;
                let max_w = (bounds.width - padding_x * 2.0).max(40.0);
                let mut y = bounds.y + padding_y + size;
                if let Some(h) = heading {
                    let fitted_h = fonts.fit_text_width(h, size + 2.0, max_w);
                    fonts.draw_text_baseline(out, &fitted_h, x, y, size + 2.0, accent_rgb, opacity);
                    y += size + 8.0;
                }
                let fitted_b = fonts.fit_text_width(body, size, max_w);
                fonts.draw_text_baseline(out, &fitted_b, x, y, size, fg_rgb, opacity);
            }
            RenderedMark::Note {
                anchor,
                placement,
                heading,
                body,
                appearance,
                badge_number,
                color,
                ..
            } => {
                let note_rgb = color.as_deref().map(hex_to_rgb).unwrap_or(accent_rgb);
                if *appearance == NoteAppearance::Margin {
                    let size = (13.5 * frame.scale).clamp(11.0, 32.0);
                    let max_margin_w = (region.width as f32 * 0.45).max(1.0);
                    let margin_w =
                        (290.0 * frame.scale).clamp(160.0_f32.min(max_margin_w), max_margin_w);
                    let gap = 24.0 * frame.scale;
                    let pad_x = 12.0_f32.min((region.width as f32 - margin_w).max(0.0) * 0.5);
                    let min_x = region.x as f32 + pad_x;
                    let max_x = (region.x as f32 + region.width as f32 - margin_w - pad_x).max(min_x);
                    let x = match placement {
                        Placement::Left => (anchor.x - gap - margin_w).clamp(min_x, max_x),
                        _ => (anchor.x + gap).clamp(min_x, max_x),
                    };
                    let badge = badge_number.map(|n| match n {
                        1..=20 => char::from_u32(0x2460 + (n - 1))
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| format!("({n})")),
                        _ => format!("({n})"),
                    });
                    let mut ty = (anchor.y - 6.0 * frame.scale + size).max(region.y as f32 + size);
                    if let Some(h) = heading {
                        let line = match &badge {
                            Some(b) => format!("{b} {h}"),
                            None => h.clone(),
                        };
                        let fh = fonts.fit_text_width(&line, size + 1.0, margin_w);
                        fonts.draw_text_baseline(out, &fh, x, ty, size + 1.0, note_rgb, opacity);
                        ty += size * 1.48;
                    }
                    for (li, part) in body.split('\n').enumerate() {
                        let line = if li == 0 && heading.is_none() {
                            match &badge {
                                Some(b) => format!("{b} {part}"),
                                None => part.to_string(),
                            }
                        } else {
                            part.to_string()
                        };
                        let fb = fonts.fit_text_width(&line, size, margin_w);
                        fonts.draw_text_baseline(out, &fb, x, ty, size, note_rgb, opacity);
                        ty += size * 1.42;
                    }
                } else {
                    let size = (13.5 * frame.scale).clamp(11.0, 32.0);
                    let max_card_w = (region.width as f32 * 0.6).max(1.0);
                    let card_w = (276.0 * frame.scale).clamp(140.0_f32.min(max_card_w), max_card_w);
                    let max_card_h = (region.height as f32 - 8.0).max(1.0);
                    let card_h = (if heading.is_some() { 94.0 } else { 66.0 } * frame.scale)
                        .clamp(48.0_f32.min(max_card_h), max_card_h);
                    let gap = 20.0 * frame.scale;
                    let (mut cx, mut cy) = match placement {
                        Placement::Right => (anchor.x + gap, anchor.y - card_h * 0.5),
                        Placement::Left => (anchor.x - gap - card_w, anchor.y - card_h * 0.5),
                        Placement::Top => (anchor.x - card_w * 0.5, anchor.y - gap - card_h),
                        Placement::Bottom => (anchor.x - card_w * 0.5, anchor.y + gap),
                    };
                    let pad_x = 12.0_f32.min((region.width as f32 - card_w).max(0.0) * 0.5);
                    let min_cx = region.x as f32 + pad_x;
                    let max_cx =
                        (region.x as f32 + region.width as f32 - card_w - pad_x).max(min_cx);
                    cx = cx.clamp(min_cx, max_cx);
                    let pad_y = 12.0_f32.min((region.height as f32 - card_h).max(0.0) * 0.5);
                    let min_cy = region.y as f32 + pad_y;
                    let max_cy =
                        (region.y as f32 + region.height as f32 - card_h - pad_y).max(min_cy);
                    cy = cy.clamp(min_cy, max_cy);
                    let fg_rgb = hex_to_rgb(&frame.tokens.note_fg);
                    let pad = 12.0 * frame.scale;
                    let max_w = (card_w - pad * 2.0).max(40.0);
                    let mut ty = cy + pad + size;
                    if let Some(h) = heading {
                        let fh = fonts.fit_text_width(h, size + 2.0, max_w);
                        fonts.draw_text_baseline(
                            out,
                            &fh,
                            cx + pad,
                            ty,
                            size + 2.0,
                            note_rgb,
                            opacity,
                        );
                        ty += size + 10.0;
                    }
                    let fb = fonts.fit_text_width(body, size, max_w);
                    fonts.draw_text_baseline(out, &fb, cx + pad, ty, size, fg_rgb, opacity);
                }
            }
            RenderedMark::StatusPill {
                bounds,
                title,
                detail,
                color,
                dismissible,
                ..
            } => {
                let x = bounds.x + 34.0 * frame.scale;
                let max_w = (bounds.width
                    - (34.0 + if *dismissible { 32.0 } else { 12.0 }) * frame.scale)
                    .max(40.0);
                let size = (13.0 * frame.scale).clamp(11.0, 28.0);
                let ft = fonts.fit_text_width(title, size, max_w);
                if let Some(det) = detail {
                    fonts.draw_text_baseline(
                        out,
                        &ft,
                        x,
                        bounds.y + 8.0 * frame.scale + size,
                        size,
                        [248, 250, 252],
                        opacity,
                    );
                    let ds = (11.5 * frame.scale).clamp(10.0, 24.0);
                    let fd = fonts.fit_text_width(det, ds, max_w);
                    fonts.draw_text_baseline(
                        out,
                        &fd,
                        x,
                        bounds.y + 28.0 * frame.scale + ds,
                        ds,
                        hex_to_rgb(color),
                        opacity,
                    );
                } else {
                    fonts.draw_text_centered_y(
                        out,
                        &ft,
                        x,
                        bounds.y + bounds.height * 0.5,
                        size,
                        [248, 250, 252],
                        opacity,
                    );
                }
            }
            RenderedMark::Box3d {
                front, back, label, ..
            } => {
                if let Some(txt) = label {
                    let top_y = front[0].y.min(back[0].y);
                    let size = (12.0 * frame.scale).clamp(10.0, 24.0);
                    fonts.draw_text_baseline(
                        out,
                        txt,
                        front[0].x + 6.0 * frame.scale,
                        (top_y - 10.0 * frame.scale).max(region.y as f32 + size),
                        size,
                        [248, 250, 252],
                        opacity,
                    );
                }
            }
            RenderedMark::Whiteboard {
                bounds,
                title,
                background,
                ..
            } => {
                if let Some(t) = title {
                    let bg = GkRgba::from_hex(background, 1.0);
                    let is_light = (0.299 * bg.r + 0.587 * bg.g + 0.114 * bg.b) > 0.55;
                    let rgb = if is_light {
                        [24, 30, 44]
                    } else {
                        [248, 250, 252]
                    };
                    let size = (14.0 * frame.scale).clamp(11.0, 28.0);
                    let max_w = (bounds.width - 76.0 * frame.scale).max(40.0);
                    let fitted = fonts.fit_text_width(t, size, max_w);
                    fonts.draw_text_baseline(
                        out,
                        &fitted,
                        bounds.x + 62.0 * frame.scale,
                        bounds.y + 23.0 * frame.scale,
                        size,
                        rgb,
                        opacity,
                    );
                }
            }
            RenderedMark::Reply {
                bounds,
                title,
                lines,
                interval_ms,
                instant,
                font_size,
                line_height,
                foreground,
                accent,
                padding_x,
                padding_y,
                ..
            } => {
                let fg_rgb = hex_to_rgb(foreground);
                let ac_rgb = hex_to_rgb(accent);
                let size = font_size.clamp(11.0, 42.0);
                let x = bounds.x + padding_x;
                let max_w = (bounds.width - padding_x * 2.0).max(40.0);
                let mut y = bounds.y + padding_y + size;
                if let Some(t) = title {
                    let ft = fonts.fit_text_width(t, size + 1.5, (max_w - 18.0).max(40.0));
                    fonts.draw_text_baseline(
                        out,
                        &ft,
                        x + 16.0 * frame.scale,
                        y,
                        size + 1.5,
                        ac_rgb,
                        opacity,
                    );
                    y += 28.0 * frame.scale;
                }
                let visible_count = if *instant {
                    lines.len()
                } else {
                    let step_s = (f64::from(*interval_ms) / 1000.0).max(0.012);
                    ((elapsed_s / step_s).floor() as usize + 1).min(lines.len())
                };
                for line in lines.iter().take(visible_count) {
                    let fl = fonts.fit_text_width(line, size, max_w);
                    fonts.draw_text_baseline(out, &fl, x, y, size, fg_rgb, opacity);
                    y += *line_height;
                }
            }
            RenderedMark::Callout {
                anchor,
                badge_center,
                label,
                placement,
                ..
            } => {
                if let Some(txt) = label {
                    let layout = guidekit::callout_pill_layout(
                        *anchor,
                        *badge_center,
                        *placement,
                        txt.chars().count(),
                        frame.scale,
                        1.0,
                        (region.x + region.width) as f32,
                        (region.y + region.height) as f32,
                    );
                    let size = (13.0 * frame.scale).clamp(11.0, 28.0);
                    fonts.draw_text_centered_y(
                        out,
                        txt,
                        layout.text_x,
                        layout.pill.y + layout.pill.height * 0.5,
                        size,
                        [248, 250, 252],
                        opacity,
                    );
                }
            }
            _ => {}
        }
    }
}

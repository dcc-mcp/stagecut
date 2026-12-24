//! Automated screenplay heuristic linting (`stagecut lint`) and 3x3 visual review contact sheets (`stagecut review-sheet`).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{bail, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::Serialize;
use tiny_skia::{FillRule, Paint, Pixmap, Stroke, Transform};

use crate::annotation::{save_png_no_overwrite, validate_png_output_path};
use crate::audit::{default_blind_review_checklist, FrameSignature};
use crate::compositor::rounded_rect_path;
use crate::fonts::FontChain;
use crate::media::{PreviewSession, inspect_video, VideoReader};
use crate::model::CompiledStory;
use crate::screenplay::{
    CaptionPosition, CardSpec, RenderPreset, Scene, Screenplay,
    WatermarkPosition,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize)]
pub struct LintIssue {
    pub code: &'static str,
    pub severity: LintSeverity,
    pub at_ms: i64,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LintReport {
    pub ok: bool,
    pub warnings: usize,
    pub infos: usize,
    pub duration_ms: f64,
    pub dimensions: [u32; 2],
    pub issues: Vec<LintIssue>,
}

/// Inspect a screenplay for readability, pacing, social safe-zone collisions, and privacy leaks.
pub fn lint_screenplay(
    story: &CompiledStory,
    screenplay: &Screenplay,
    platform_override: Option<RenderPreset>,
) -> LintReport {
    let mut issues = Vec::new();
    let dur = story.story_duration_ms;
    let preset = platform_override.or(story.render_preset);
    let is_vertical_social = preset.is_some_and(|p| p.is_vertical_social())
        || story.output_height > story.output_width;

    // 1. Opening & closing holds for single-source UI walkthroughs
    if story.compiled_scenes.is_empty() && !story.pointer_events.is_empty() {
        let first_ev_ms = story.pointer_events.first().map(|e| e.at_ms()).unwrap_or(dur);
        if first_ev_ms < 350.0 {
            issues.push(LintIssue {
                code: "short_opening_hold",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: format!("First pointer interaction occurs at {first_ev_ms:.0} ms (< 350 ms hold)"),
                fix: "Leave 400-800 ms of steady framing before the first click or add edit.fade_in_ms".into(),
            });
        }
        let last_ev_ms = story.pointer_events.last().map(|e| e.at_ms()).unwrap_or(0.0);
        if dur - last_ev_ms < 700.0 && dur > 2000.0 {
            issues.push(LintIssue {
                code: "short_closing_hold",
                severity: LintSeverity::Warning,
                at_ms: last_ev_ms.round() as i64,
                message: format!(
                    "Only {:.0} ms remains after the final pointer event",
                    (dur - last_ev_ms).max(0.0)
                ),
                fix: "Extend the final clip by 1200-2000 ms so viewers can read the outcome".into(),
            });
        }
    }

    // Catch hand-authored tracks too. Leave deliberate edits intact.
    let mut lights: Vec<_> = story.spotlights.iter().collect();
    lights.sort_by_key(|light| light.start_ms);
    let limit = crate::auto_camera::default_spotlight_limit(dur.ceil() as i64);
    let crowded = lights.windows(2).find(|pair| pair[1].start_ms - pair[0].end_ms < 1500);
    if let Some(light) = crowded.map(|pair| pair[1]).or_else(|| lights.get(limit).copied()) {
        issues.push(LintIssue {
            code: "frequent_spotlights",
            severity: LintSeverity::Warning,
            at_ms: light.start_ms,
            message: "Frequent spotlights interrupt the view of the workspace".into(),
            fix: "Review with the camera alone. Keep both the trigger and result readable and remove redundant dimming.".into(),
        });
    }

    // 2. Caption reading speed & overlap checks
    for cap in &story.captions {
        let span_s = ((cap.end_ms - cap.start_ms) as f64 / 1000.0).max(0.1);
        let cjk_count = cap.text.chars().filter(|c| (*c as u32) >= 0x3000).count();
        let non_cjk_chars = cap.text.chars().count().saturating_sub(cjk_count);
        let eff_weight = cjk_count as f64 * 2.2 + non_cjk_chars as f64;
        if eff_weight / span_s > 22.0 {
            issues.push(LintIssue {
                code: "caption_too_fast",
                severity: LintSeverity::Warning,
                at_ms: cap.start_ms,
                message: format!("Caption '{}' is too dense for {:.1}s", cap.text, span_s),
                fix: "Shorten caption wording or extend its [start_ms, end_ms] window".into(),
            });
        }

        // Bottom spotlight/inset overlap check when caption_position is explicitly Bottom
        if story.caption_position == CaptionPosition::Bottom && !is_vertical_social {
            let bottom_inset = story.insets.iter().any(|ins| {
                ins.start_ms < cap.end_ms
                    && ins.end_ms > cap.start_ms
                    && matches!(
                        ins.position,
                        WatermarkPosition::BottomLeft | WatermarkPosition::BottomRight
                    )
            });
            if bottom_inset {
                issues.push(LintIssue {
                    code: "caption_inset_crowding",
                    severity: LintSeverity::Info,
                    at_ms: cap.start_ms,
                    message: "Bottom-anchored caption shares space with a bottom PiP inset".into(),
                    fix: "Set edit.style.caption_position = \"auto\" to lift captions cleanly".into(),
                });
            }
        }
    }

    // 3. Vertical 9:16 social safe-zone checks (Douyin / TikTok / Shorts)
    if is_vertical_social {
        if story.caption_position == CaptionPosition::Bottom {
            issues.push(LintIssue {
                code: "social_bottom_safe_zone",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: "9:16 social video uses caption_position=\"bottom\", risking overlap with Douyin/TikTok bottom description overlay".into(),
                fix: "Set edit.style.caption_position = \"auto\" (automatically lifts captions above bottom 22%)".into(),
            });
        }
        if let Some(wm) = &story.watermark {
            if matches!(wm.position, WatermarkPosition::BottomRight) {
                issues.push(LintIssue {
                    code: "social_right_rail_collision",
                    severity: LintSeverity::Warning,
                    at_ms: 0,
                    message: "Bottom-right watermark sits under Douyin/TikTok like/comment action rail".into(),
                    fix: "Move edit.watermark.position to \"top_left\" or \"top_right\"".into(),
                });
            }
        }
    }

    // 4. Long unaccelerated dead-time check (single-source)
    if story.compiled_scenes.is_empty() && dur > 5000.0 {
        let mut activity: Vec<_> = screenplay.edit.activity_intervals().into_iter()
            .map(|(a, b)| (a as f64, b as f64))
            .collect();
        activity.extend(story.pointer_events.iter().map(|e| {
            use crate::model::MappedPointerEvent::*;
            match e {
                Hold { at_ms, release_ms, .. } => (*at_ms,*release_ms),
                Drag { at_ms, press_ms, .. } => (press_ms.unwrap_or(*at_ms),*at_ms),
                DoubleClick { at_ms, second_at_ms, .. } => (*at_ms,*second_at_ms),
                _ => (e.at_ms(), e.at_ms()),
            }
        }));
        activity.extend(story.input_events.iter().map(|e| (e.start_ms, e.release_ms.unwrap_or(e.start_ms))));
        if !story.reduced_motion {
            activity.extend(story.camera.iter().map(|k| (k.at_ms as f64, k.at_ms as f64)));
            activity.extend(story.camera_moves().map(|(a, b)| (a as f64, b as f64)));
        }
        activity.extend(story.fast_forward.iter().map(|f| (f.from_ms, f.to_ms)));
        activity.push((dur, dur));
        activity.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut last_end: f64 = 0.0;
        for (start, end) in activity {
            let gap = start.min(dur) - last_end;
            if gap > 4200.0 {
                issues.push(LintIssue {
                    code: "unaccelerated_idle_gap",
                    severity: LintSeverity::Info,
                    at_ms: last_end.round() as i64,
                    message: format!("No input, camera move, timed effect or fast-forward for {:.1}s", gap / 1000.0),
                    fix: "Trim or speed up waiting spans with edit.clips or `stagecut auto-camera --trim-idle`".into(),
                });
            }
            last_end = last_end.max(end);
        }
    }

    // 4b. Static single-source camera check (no zoom, pan, or tilt over >= 5s walkthrough)
    if story.compiled_scenes.is_empty() && dur >= 5000.0
        && story.magnifiers.is_empty() && !story.reduced_motion {
        let first_center = story.camera.first().map(|k| k.center_norm);
        let has_camera_motion = story.camera.iter().any(|k| {
            k.zoom > 1.02
                || k.tilt_x.abs() > 0.25
                || k.tilt_y.abs() > 0.25
                || first_center.is_some_and(|fc| {
                    (k.center_norm[0] - fc[0]).abs() > 0.015
                        || (k.center_norm[1] - fc[1]).abs() > 0.015
                })
        });
        if !has_camera_motion {
            issues.push(LintIssue {
                code: "no_camera_motion",
                severity: LintSeverity::Info,
                at_ms: 0,
                message: format!(
                    "Single-source recording ({:.1}s) has no camera zoom, pan, or 2.5D tilt",
                    dur / 1000.0
                ),
                fix: "Add edit.camera keyframes ([hold, arrive, dwell, return] at 1.2x-1.6x) or run `stagecut auto-camera`".into(),
            });
        }
    }

    // 4c. Multi-scene static dead-frame check (>3.5s still image with no Ken Burns or Vibe motion)
    if !screenplay.edit.scenes.is_empty() {
        for (idx, sc) in screenplay.edit.scenes.iter().enumerate() {
            if let Scene::Image {
                duration_ms,
                ken_burns,
                vibe,
                ..
            } = sc
            {
                let has_vibe = vibe.as_ref().is_some_and(crate::vibe::is_vibe_active);
                if *duration_ms > 3500 && ken_burns.is_none() && !has_vibe {
                    let at_ms = story
                        .compiled_scenes
                        .get(idx)
                        .map(|c| c.story_start_ms.round() as i64)
                        .unwrap_or(0);
                    issues.push(LintIssue {
                        code: "static_scene_hold",
                        severity: LintSeverity::Warning,
                        at_ms,
                        message: format!(
                            "Image scene #{idx} holds statically for {:.1}s (>3.5s) with no Ken Burns drift or Vibe motion",
                            *duration_ms as f64 / 1000.0
                        ),
                        fix: "Add `ken_burns: { \"kind\": \"zoom_in\" }` or `vibe` motion, or trim duration <= 3500 ms".into(),
                    });
                }
            }
        }

        // 4d. Warn when single-source-only overlays are attached to a multi-scene screenplay
        if !screenplay.edit.camera.is_empty() || screenplay.edit.camera_auto.is_some_and(|c| c.enabled) {
            issues.push(LintIssue {
                code: "multi_scene_ignored_overlay",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: "Multi-scene timelines ignore edit.camera and edit.camera_auto".into(),
                fix: "Use camera keyframes on each clip scene, ken_burns or a single recording".into(),
            });
        }

        // 4e. Verify multi-scene redactions sit inside output canvas bounds
        let cw = story.output_width as f64;
        let ch = story.output_height as f64;
        for red in &screenplay.edit.redactions {
            if red.rect.x >= cw || red.rect.y >= ch || red.rect.x + red.rect.width <= 0.0 || red.rect.y + red.rect.height <= 0.0 {
                issues.push(LintIssue {
                    code: "redaction_out_of_bounds",
                    severity: LintSeverity::Warning,
                    at_ms: red.start_ms,
                    message: format!(
                        "Multi-scene redaction rect ({:.0},{:.0} {:.0}x{:.0}) lies outside output canvas {}x{}",
                        red.rect.x, red.rect.y, red.rect.width, red.rect.height, story.output_width, story.output_height
                    ),
                    fix: "Specify multi-scene edit.redactions coordinates in output canvas pixels".into(),
                });
            }
        }
    }

    // 5. Missing fade_in / fade_out on multi-scene exports
    if story.compiled_scenes.len() >= 2 && (story.fade_in_ms.is_none() || story.fade_out_ms.is_none()) {
        issues.push(LintIssue {
            code: "missing_story_fades",
            severity: LintSeverity::Info,
            at_ms: 0,
            message: "Multi-scene video omits edit.fade_in_ms or edit.fade_out_ms".into(),
            fix: "Add fade_in_ms: 250 and fade_out_ms: 400 for clean opening/ending polish".into(),
        });
    }

    // 5b. Knowledge / diagram explainers without voiceover narration
    let has_diagram = screenplay
        .edit
        .scenes
        .iter()
        .any(|s| matches!(s, Scene::Diagram { .. }));
    let has_any_vo = screenplay
        .edit
        .scenes
        .iter()
        .any(|s| s.voiceover().is_some());
    if has_diagram && !has_any_vo {
        issues.push(LintIssue {
            code: "silent_explainer",
            severity: LintSeverity::Info,
            at_ms: 0,
            message: "Diagram/explainer scenes have no spoken voiceover; science and concept videos perform much better with narration".into(),
            fix: "Add `voiceover` text per scene and run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json`, or pass `--narration`".into(),
        });
    }

    // 6. Secret / local-path leak scan across captions, labels, and scripted terminals
    let mut texts_to_scan: Vec<(i64, String)> = Vec::new();
    for cap in &screenplay.edit.captions {
        texts_to_scan.push((cap.start_ms, cap.text.clone()));
    }
    for hl in &screenplay.edit.highlights {
        if let Some(l) = &hl.label {
            texts_to_scan.push((hl.start_ms, l.clone()));
        }
    }
    let timed = story.cards.iter().map(|tc| (tc.start_ms, &tc.card));
    let standalone = story.compiled_scenes.iter().filter_map(|scene| {
        if let crate::model::CompiledSceneKind::Card { card } = &scene.kind {
            Some((scene.story_start_ms.round() as i64, card))
        } else {
            None
        }
    });
    for (at, card) in timed.chain(standalone) {
        match card {
            CardSpec::CodeCard { code, .. } | CardSpec::DiffCard { diff: code, .. } => {
                texts_to_scan.push((at, code.clone()));
            }
            CardSpec::Readout { title, rows, .. } => {
                texts_to_scan.push((at, title.clone()));
                for row in rows {
                    texts_to_scan.push((at, row.label.clone()));
                    texts_to_scan.push((at, row.value.clone()));
                }
            }
            _ => {}
        }
    }
    for scene in &story.compiled_scenes {
        if let crate::model::CompiledSceneKind::Terminal { renderer } = &scene.kind {
            texts_to_scan.push((scene.story_start_ms.round() as i64, renderer.review_text()));
        }
    }
    for (at_ms, txt) in texts_to_scan {
        if let Some(reason) = crate::privacy_text::detect_sensitive_text(&txt) {
            issues.push(LintIssue {
                code: "potential_secret_or_local_path",
                severity: LintSeverity::Warning,
                at_ms,
                message: format!("Text may expose {reason}"),
                fix: "Mask sensitive tokens/local user paths or add terminal redact_patterns".into(),
            });
        }
    }

    for (index, scene) in story.compiled_scenes.iter().enumerate() {
        let at_ms = scene.story_start_ms.round() as i64;
        if let Some(tr) = scene.transition_in {
            if index == 0 || tr.duration_ms as f64 >= scene.story_end_ms - scene.story_start_ms {
                issues.push(LintIssue {
                    code: "transition_consumes_shot",
                    severity: LintSeverity::Warning,
                    at_ms,
                    message: format!("Scene {index} has no preceding shot or no hold after its transition"),
                    fix: "Remove the first transition or shorten it to leave a readable hold".into(),
                });
            }
        }
        if let crate::model::CompiledSceneKind::Clip { speed, speed_ramp, audio_gain, audio_streams, .. } = &scene.kind {
            if *audio_streams > 0 && *audio_gain > 0.0001
                && (speed_ramp.is_some() || (*speed - 1.0).abs() > 0.001)
            {
                issues.push(LintIssue {
                    code: "retimed_source_audio",
                    severity: LintSeverity::Warning,
                    at_ms,
                    message: format!("Scene {index} drops source audio during retiming"),
                    fix: "Use normal speed, supply timed narration or explicitly mute with audio_gain=0".into(),
                });
            }
        }
    }

    let warnings = issues
        .iter()
        .filter(|i| i.severity == LintSeverity::Warning)
        .count();
    let infos = issues.len() - warnings;

    LintReport {
        ok: warnings == 0,
        warnings,
        infos,
        duration_ms: dur,
        dimensions: [story.output_width, story.output_height],
        issues,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewSheetReport {
    pub output: String,
    pub frames: usize,
    pub timestamps_ms: Vec<i64>,
    pub dimensions: [u32; 2],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub motion_mads: Vec<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blind_review_checklist: Option<Vec<String>>,
    /// Objective color statistics averaged over the sampled contact-sheet frames.
    pub color_scopes: crate::color_scopes::ColorScopes,
}

/// Render up to 9 salient timestamps into a labeled 3x3 contact-sheet PNG for rapid Agent QA.
///
/// When `blind` is true, frame labels omit motion deltas and the report carries the
/// script-blind review checklist, matching the encoded-video path.
pub fn render_review_sheet(
    story: &CompiledStory,
    output_path: &Path,
    blind: bool,
) -> Result<ReviewSheetReport> {
    validate_png_output_path(output_path)?;
    let timestamps = sheet_sample_times(select_salient_timestamps(story), story.fps, story.story_frames);
    if timestamps.is_empty() {
        bail!("No frames available for review sheet");
    }
    let mut preview = PreviewSession::new(story);
    let frames = timestamps.into_iter()
        .map(|ts| Ok((ts.round() as i64, preview.frame(ts)?)));
    compose_contact_sheet(
        frames,
        story.output_width,
        story.output_height,
        3,
        480,
        output_path,
        blind,
        false,
    )
}

/// Render a 3x3 contact-sheet PNG directly from an encoded `.mp4`/`.webm` video so visual QA
/// inspects the real post-encode pixels (catching compression artifacts, color shifts, cover flashes).
pub fn render_review_sheet_from_video(
    video_path: &Path,
    output_path: &Path,
    blind: bool,
) -> Result<ReviewSheetReport> {
    validate_png_output_path(output_path)?;
    let info = inspect_video(video_path)?;
    let dur = info.duration_ms.floor().max(0.0) as i64;
    let mut timestamps = Vec::with_capacity(9);
    if dur <= 0 {
        timestamps.push(0);
    } else {
        for i in 0..9 {
            let t = if i == 8 {
                (dur - 120).max(0)
            } else {
                ((dur as f64 * i as f64) / 8.0).round() as i64
            };
            if timestamps.last().copied() != Some(t) {
                timestamps.push(t.clamp(0, dur));
            }
        }
    }
    let mut reader = VideoReader::open(video_path)?;
    let frames = timestamps.into_iter()
        .map(|ts| Ok((ts, reader.frame_at(ts as f64)?.clone())));
    compose_contact_sheet(frames, info.width, info.height, 3, 480, output_path, blind, false)
}

/// Render a high-resolution micro-burst temporal strip from a screenplay around `at_ms`
/// for auditing drags, clicks, transitions, and frame-to-frame motion smoothness.
pub fn render_review_strip_from_story(
    story: &CompiledStory,
    at_ms: i64,
    count: usize,
    step_ms: i64,
    output_path: &Path,
    blind: bool,
) -> Result<ReviewSheetReport> {
    validate_png_output_path(output_path)?;
    let n = count.clamp(2, 12);
    let step = step_ms.max(1);
    let dur = story.story_duration_ms.floor().max(0.0) as i64;
    let start = at_ms.clamp(0, dur);
    let mut preview = PreviewSession::new(story);
    let frames = (0..n).map(|i| start.saturating_add((i as i64).saturating_mul(step)).min(dur))
        .map(|ts| Ok((ts, preview.frame(ts as f64)?)));
    let cols = if n <= 4 { n as u32 } else { 3 };
    compose_contact_sheet(
        frames,
        story.output_width,
        story.output_height,
        cols,
        640,
        output_path,
        blind,
        true,
    )
}

/// Render a high-resolution micro-burst temporal strip directly from an encoded video around `at_ms`.
pub fn render_review_strip_from_video(
    video_path: &Path,
    at_ms: i64,
    count: usize,
    step_ms: i64,
    output_path: &Path,
    blind: bool,
) -> Result<ReviewSheetReport> {
    validate_png_output_path(output_path)?;
    let info = inspect_video(video_path)?;
    let n = count.clamp(2, 12);
    let step = step_ms.max(1);
    let dur = info.duration_ms.floor().max(0.0) as i64;
    let start = at_ms.clamp(0, dur);
    let mut reader = VideoReader::open(video_path)?;
    let frames = (0..n).map(|i| start.saturating_add((i as i64).saturating_mul(step)).min(dur))
        .map(|ts| Ok((ts, reader.frame_at(ts as f64)?.clone())));
    let cols = if n <= 4 { n as u32 } else { 3 };
    compose_contact_sheet(frames, info.width, info.height, cols, 640, output_path, blind, true)
}

/// Render an arbitrary list of `(label, frame)` tiles into a crisp 3-column studio contact sheet PNG
/// (used by `stagecut analyze-ref --out-sheet` for shot-by-shot visual reference storyboards).
pub(crate) fn render_custom_labeled_sheet(
    items: &[(String, RgbaImage)],
    tile_w: u32,
    output_path: &Path,
) -> Result<[u32; 2]> {
    validate_png_output_path(output_path)?;
    if items.is_empty() {
        bail!("No frames available for storyboard sheet");
    }
    let cols = if items.len() <= 2 {
        items.len() as u32
    } else {
        3_u32
    };
    let rows = ((items.len() as u32) + cols - 1) / cols;
    let first = &items[0].1;
    let aspect = first.height() as f64 / first.width().max(1) as f64;
    let tile_h = ((tile_w as f64 * aspect).round() as u32).clamp(180, 960);
    let pad = 16_u32;
    let sheet_w = cols * tile_w + (cols + 1) * pad;
    let sheet_h = rows * tile_h + (rows + 1) * pad;

    let mut sheet = RgbaImage::from_pixel(sheet_w, sheet_h, Rgba([16, 19, 25, 255]));
    let fonts = FontChain::default_ui();

    for (idx, (label, frame)) in items.iter().enumerate() {
        let thumb = imageops::resize(frame, tile_w, tile_h, imageops::FilterType::Triangle);
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let ox = pad + col * (tile_w + pad);
        let oy = pad + row * (tile_h + pad);
        imageops::replace(&mut sheet, &thumb, ox.into(), oy.into());

        if let Some(mut pm) = Pixmap::new(sheet_w, sheet_h) {
            if let Some(border) =
                rounded_rect_path(ox as f32, oy as f32, tile_w as f32, tile_h as f32, 6.0)
            {
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(74, 86, 108, 190);
                let mut st = Stroke::default();
                st.width = 1.5;
                pm.stroke_path(&border, &bp, &st, Transform::identity(), None);
            }
            let max_lw = (tile_w as f32 - 16.0).max(40.0);
            let lw = (fonts.measure_text_width(label, 13.5) + 16.0).min(max_lw);
            if let Some(pill) = rounded_rect_path(ox as f32 + 8.0, oy as f32 + 8.0, lw, 24.0, 12.0)
            {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(12, 14, 20, 224);
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
            }
            composite_pm(&mut sheet, &pm);
            fonts.draw_text_centered_y(
                &mut sheet,
                label,
                ox as f32 + 16.0,
                oy as f32 + 20.0,
                13.5,
                [245, 248, 255],
                1.0,
            );
        }
    }

    save_png_no_overwrite(&sheet, output_path)?;
    Ok([sheet_w, sheet_h])
}

#[allow(clippy::too_many_arguments)]
fn compose_contact_sheet(
    frames: impl ExactSizeIterator<Item = Result<(i64, RgbaImage)>>,
    src_w: u32,
    src_h: u32,
    cols: u32,
    tile_w: u32,
    output_path: &Path,
    blind: bool,
    show_motion_delta: bool,
) -> Result<ReviewSheetReport> {
    if frames.len() == 0 {
        bail!("No frames available for review sheet");
    }
    let cols = cols.max(1);
    let rows = ((frames.len() as u32) + cols - 1) / cols;
    let aspect = src_h as f64 / src_w.max(1) as f64;
    let tile_h = ((tile_w as f64 * aspect).round() as u32).clamp(180, 960);
    let pad = 16_u32;
    let sheet_w = cols * tile_w + (cols + 1) * pad;
    let sheet_h = rows * tile_h + (rows + 1) * pad;

    let mut sheet = RgbaImage::from_pixel(sheet_w, sheet_h, Rgba([16, 19, 25, 255]));
    let fonts = FontChain::default_ui();

    let mut motion_mads = Vec::with_capacity(frames.len());
    let mut frame_scopes = Vec::with_capacity(frames.len());
    let mut prev_sig: Option<FrameSignature> = None;
    let mut timestamps = Vec::with_capacity(frames.len());

    for (idx, item) in frames.enumerate() {
        let (ts, frame) = item?;
        timestamps.push(ts);
        frame_scopes.push(crate::color_scopes::ColorScopes::from_image(&frame));
        let sig = FrameSignature::extract(ts as f64, &frame);
        let mad = prev_sig
            .as_ref()
            .map(|p| (p.luma_mad(&sig) * 100.0).round() / 100.0)
            .unwrap_or(0.0);
        motion_mads.push(mad);
        prev_sig = Some(sig);

        let thumb = imageops::resize(&frame, tile_w, tile_h, imageops::FilterType::Triangle);
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let ox = pad + col * (tile_w + pad);
        let oy = pad + row * (tile_h + pad);
        imageops::replace(&mut sheet, &thumb, ox.into(), oy.into());

        // Crisp border & timestamp pill around each tile
        if let Some(mut pm) = Pixmap::new(sheet_w, sheet_h) {
            if let Some(border) =
                rounded_rect_path(ox as f32, oy as f32, tile_w as f32, tile_h as f32, 6.0)
            {
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(74, 86, 108, 190);
                let mut st = Stroke::default();
                st.width = 1.5;
                pm.stroke_path(&border, &bp, &st, Transform::identity(), None);
            }
            let label = if !blind && show_motion_delta && idx > 0 {
                format!("#{}  {:.3}s  Δ{:.1}", idx + 1, ts as f64 / 1000.0, mad)
            } else if show_motion_delta {
                format!("#{}  {:.3}s", idx + 1, ts as f64 / 1000.0)
            } else {
                format!("#{}  {:.2}s", idx + 1, ts as f64 / 1000.0)
            };
            let lw = fonts.measure_text_width(&label, 14.0) + 16.0;
            if let Some(pill) = rounded_rect_path(ox as f32 + 8.0, oy as f32 + 8.0, lw, 24.0, 12.0) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(12, 14, 20, 220);
                pm.fill_path(&pill, &fp, FillRule::Winding, Transform::identity(), None);
            }
            composite_pm(&mut sheet, &pm);
            fonts.draw_text_centered_y(
                &mut sheet,
                &label,
                ox as f32 + 16.0,
                oy as f32 + 20.0,
                14.0,
                [245, 248, 255],
                1.0,
            );
        }
    }

    save_png_no_overwrite(&sheet, output_path)?;

    Ok(ReviewSheetReport {
        output: output_path.to_string_lossy().into_owned(),
        frames: timestamps.len(),
        timestamps_ms: timestamps,
        dimensions: [sheet_w, sheet_h],
        motion_mads: if show_motion_delta { motion_mads } else { Vec::new() },
        blind_review_checklist: blind.then(default_blind_review_checklist),
        color_scopes: crate::color_scopes::ColorScopes::average(&frame_scopes)?,
    })
}

/// Sample the same fractional timestamps as the renderer. Rounding to whole
/// milliseconds before decoding can put two comparison panes one frame apart.
fn sheet_sample_times(requests: Vec<i64>, fps: u32, frame_count: usize) -> Vec<f64> {
    let last = frame_count.saturating_sub(1);
    let mut indices: Vec<_> = requests
        .into_iter()
        .map(|ms| ((ms as f64 * fps as f64 / 1000.0).round() as usize).min(last))
        .collect();
    indices.dedup();
    indices
        .into_iter()
        .map(|idx| idx as f64 * 1000.0 / fps as f64)
        .collect()
}

fn select_salient_timestamps(story: &CompiledStory) -> Vec<i64> {
    let dur = story.story_duration_ms.floor() as i64;
    if dur <= 0 {
        return vec![0];
    }
    let mut set = BTreeSet::new();
    set.insert(story.cover.at_ms.clamp(0, dur));
    set.insert((dur as f64 * 0.10).round() as i64);
    set.insert((dur as f64 * 0.50).round() as i64);
    set.insert((dur - 150).max(0));

    // Add camera zoom peak, first caption mid, scene transitions, compare midpoint
    if let Some(zoom_kf) = story.camera.iter().find(|k| k.zoom > 1.05) {
        set.insert(zoom_kf.at_ms.clamp(0, dur));
    }
    if let Some(cap) = story.captions.first() {
        set.insert(((cap.start_ms + cap.end_ms) / 2).clamp(0, dur));
    }
    for sc in &story.compiled_scenes {
        let mid = ((sc.story_start_ms + sc.story_end_ms) * 0.5).round() as i64;
        set.insert(mid.clamp(0, dur));
        if let Some(tr) = sc.transition_in {
            set.insert((sc.story_start_ms + tr.duration_ms as f64 * 0.5).round() as i64);
        }
    }
    if let Some(red) = story.redactions.first() {
        set.insert(((red.start_ms + red.end_ms) / 2).clamp(0, dur));
    }

    // Fill uniformly up to 9 points if fewer than 9
    let mut pts: Vec<i64> = set.into_iter().collect();
    if pts.len() < 9 {
        for i in 1..9 {
            let t = ((dur as f64 * i as f64) / 9.0).round() as i64;
            if !pts.iter().any(|&p| (p - t).abs() < 120) {
                pts.push(t.clamp(0, dur));
            }
            if pts.len() >= 9 {
                break;
            }
        }
    }
    pts.sort_unstable();
    if pts.len() > 9 {
        // Subsample evenly preserving first and last
        let mut sampled = Vec::with_capacity(9);
        for i in 0..9 {
            let idx = (i * (pts.len() - 1)) / 8;
            sampled.push(pts[idx]);
        }
        sampled.dedup();
        sampled
    } else {
        pts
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
mod tests {
    use super::sheet_sample_times;

    #[test]
    fn review_samples_use_exact_output_frames_and_clamp_to_the_last_frame() {
        let times = sheet_sample_times(vec![0, 3333, 3334, 15000], 24, 360);
        assert_eq!(times, [0.0, 80000.0 / 24.0, 359000.0 / 24.0]);
        // One 24 fps cover frame in the edited pane, skipped with a 42 ms offset.
        let frame = |ms: f64| (ms * 24.0 / 1000.0).floor() as i64;
        for ms in times {
            assert_eq!(frame(ms), frame(ms + 42.0) - 1);
        }
    }
}

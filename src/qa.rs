//! Automated screenplay heuristic linting (`stagecut lint`) and 3x3 visual review contact sheets (`stagecut review-sheet`).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{bail, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::Serialize;
use tiny_skia::{FillRule, Paint, Pixmap, Stroke, Transform};

use crate::annotation::{save_png_no_overwrite, validate_png_output_path};
use crate::compositor::rounded_rect_path;
use crate::fonts::FontChain;
use crate::media::compose_frame_at_ms;
use crate::model::CompiledStory;
use crate::screenplay::{
    CaptionPosition, CardSpec, RenderPreset, Scene, Screenplay, TerminalInput, TerminalStep,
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
        let mut marks: Vec<f64> = vec![0.0, dur];
        marks.extend(story.pointer_events.iter().map(|e| e.at_ms()));
        marks.extend(story.input_events.iter().map(|e| e.start_ms));
        marks.extend(story.camera.iter().map(|k| k.at_ms as f64));
        marks.sort_by(|a, b| a.total_cmp(b));
        for w in marks.windows(2) {
            let gap = w[1] - w[0];
            if gap > 4200.0 && story.active_fast_forward(w[0] + gap * 0.5).is_none() {
                issues.push(LintIssue {
                    code: "unaccelerated_idle_gap",
                    severity: LintSeverity::Info,
                    at_ms: w[0].round() as i64,
                    message: format!("Idle segment of {:.1}s has no events, camera move, or fast-forward", gap / 1000.0),
                    fix: "Trim or speed up waiting spans with edit.clips or `stagecut auto-camera --trim-idle`".into(),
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
    for tc in &screenplay.edit.cards {
        if let CardSpec::CodeCard { code, .. } | CardSpec::DiffCard { diff: code, .. } = &tc.card {
            texts_to_scan.push((tc.start_ms, code.clone()));
        }
    }
    for sc in &screenplay.edit.scenes {
        if let Scene::Terminal { terminal, .. } = sc {
            if let TerminalInput::Script { steps, .. } = &terminal.input {
                for st in steps {
                    if let TerminalStep::Type { text, .. } | TerminalStep::Output { text, .. } = st {
                        texts_to_scan.push((0, text.clone()));
                    }
                }
            }
        }
    }
    for (at_ms, txt) in texts_to_scan {
        if let Some(reason) = detect_sensitive_text(&txt) {
            issues.push(LintIssue {
                code: "potential_secret_or_local_path",
                severity: LintSeverity::Warning,
                at_ms,
                message: format!("Text may expose {reason}"),
                fix: "Mask sensitive tokens/local user paths or add terminal redact_patterns".into(),
            });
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

fn detect_sensitive_text(text: &str) -> Option<&'static str> {
    if text.contains("ghp_") || text.contains("gho_") || text.contains("github_pat_") {
        return Some("a GitHub token");
    }
    if text.contains("sk-proj-") || text.contains("AKIA") {
        return Some("an API/cloud key");
    }
    if text.contains("C:\\Users\\") || text.contains("/Users/") {
        return Some("a local user home path");
    }
    None
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewSheetReport {
    pub output: String,
    pub frames: usize,
    pub timestamps_ms: Vec<i64>,
    pub dimensions: [u32; 2],
}

/// Render up to 9 salient timestamps into a labeled 3x3 contact-sheet PNG for rapid Agent QA.
pub fn render_review_sheet(story: &CompiledStory, output_path: &Path) -> Result<ReviewSheetReport> {
    validate_png_output_path(output_path)?;
    let timestamps = select_salient_timestamps(story);
    if timestamps.is_empty() {
        bail!("No frames available for review sheet");
    }

    let cols = 3_u32;
    let rows = ((timestamps.len() as u32) + cols - 1) / cols;
    let tile_w = 480_u32;
    let aspect = story.output_height as f64 / story.output_width.max(1) as f64;
    let tile_h = ((tile_w as f64 * aspect).round() as u32).clamp(180, 860);
    let pad = 16_u32;
    let sheet_w = cols * tile_w + (cols + 1) * pad;
    let sheet_h = rows * tile_h + (rows + 1) * pad;

    let mut sheet = RgbaImage::from_pixel(sheet_w, sheet_h, Rgba([16, 19, 25, 255]));
    let fonts = FontChain::default_ui();

    for (idx, &ts) in timestamps.iter().enumerate() {
        let frame = compose_frame_at_ms(story, ts)?;
        let thumb = imageops::resize(&frame, tile_w, tile_h, imageops::FilterType::Triangle);
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let ox = pad + col * (tile_w + pad);
        let oy = pad + row * (tile_h + pad);
        imageops::replace(&mut sheet, &thumb, ox.into(), oy.into());

        // Crisp border around tile
        if let Some(mut pm) = Pixmap::new(sheet_w, sheet_h) {
            if let Some(border) = rounded_rect_path(ox as f32, oy as f32, tile_w as f32, tile_h as f32, 6.0) {
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(74, 86, 108, 190);
                let mut st = Stroke::default();
                st.width = 1.5;
                pm.stroke_path(&border, &bp, &st, Transform::identity(), None);
            }
            let label = format!("#{}  {:.2}s", idx + 1, ts as f64 / 1000.0);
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
    })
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

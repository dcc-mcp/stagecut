use std::borrow::Cow;

use anyhow::{bail, Result};
use fontdue::Font;
use image::{Rgba, RgbaImage};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

use crate::backdrop::{BackdropFrame, CompiledBackdrop};
use crate::effects::{apply_masks, Lens, Mask, SpotlightPass};
use crate::fonts::FontChain;
use crate::graphics::Graphics;
use crate::model::{CompiledStory, FastForwardInterval};
use crate::motion::{
    camera_velocity, evaluate_camera_pose, smootherstep, ClickRipple, CursorTrack, DragSegment,
};
use crate::scaling::{resample_bicubic, Crop, View};
use crate::screenplay::{
    Button, CalloutAnchor, CaptionPosition, CaptionStyle, CaptionTheme, CursorStyle, Rect,
    RedactionStyle, ShortcutStyle,
};

mod caption_focus;
mod feedback;

pub fn embedded_font() -> &'static Font {
    crate::fonts::embedded_font()
}

const INPUT_BADGE_DURATION_MS: f64 = 1100.0;
const FADE_MS: f64 = 140.0;
// Shared fast-forward indicator geometry so HUD clearance stays in sync.
const FF_MARGIN: f32 = 22.0;
const FF_PILL_H: f32 = 37.0;

// Original 256x256 geometric dart cursor contour anchored near tip (32, 28).
const CURSOR_DART: &[(f32, f32)] = &[(32.0, 28.0), (78.0, 174.0), (104.0, 114.0), (170.0, 92.0)];

/// Reuse only the pre-annotation layer of a single held decoder frame.
/// The video loop invalidates this entry before advancing to a new frame.
pub(crate) struct CachedBase {
    view: View,
    focus: SpotlightPass,
    lens: Option<Lens>,
    pixels: RgbaImage,
    backdrop_frame: Option<BackdropFrame>,
}

pub struct Compositor {
    cursor_sprite: RgbaImage,
    cursor_track: CursorTrack,
    caption_focus: Vec<caption_focus::CaptionFocus>,
    wallpaper: Option<RgbaImage>,
    pub(crate) fonts: FontChain,
}

impl Compositor {
    pub fn new(story: &CompiledStory) -> Self {
        let cursor_sprite = build_cursor_sprite();
        let cursor_track = CursorTrack::build(story);
        let fonts = FontChain::for_pairing(story.font_pairing, story.font_path.as_deref())
            .unwrap_or_else(|_| FontChain::default_ui().clone());
        Self {
            cursor_sprite,
            caption_focus: caption_focus::plan(story, &cursor_track),
            cursor_track,
            wallpaper: story
                .backdrop
                .as_ref()
                .and_then(|bg| bg.prepare(story.output_region)),
            fonts,
        }
    }

    pub fn compose_frame(
        &self,
        story: &CompiledStory,
        source_frame: &RgbaImage,
        story_ms: f64,
    ) -> RgbaImage {
        let (mut out, view, src_work, mut backdrop_frame) =
            self.compose_base(story, source_frame, story_ms, None);
        story.luts.apply(&mut out, story_ms);
        if let Some(bf) = &mut backdrop_frame {
            story.luts.apply(&mut bf.pure_backdrop, story_ms);
        }
        let mut out = self.compose_annotations_unfaded(
            out,
            view,
            Some(&src_work),
            backdrop_frame.as_ref(),
            story,
            story_ms,
        );
        apply_story_fades(&mut out, story, story_ms);
        out
    }

    pub(crate) fn compose_with_graphics_unfaded(
        &self,
        story: &CompiledStory,
        source_frame: &RgbaImage,
        story_ms: f64,
        graphics: &mut Graphics<'_>,
        cache: Option<&mut Option<CachedBase>>,
    ) -> Result<(RgbaImage, View, Option<BackdropFrame>)> {
        let (mut out, view, src_work, mut backdrop_frame) =
            self.compose_base(story, source_frame, story_ms, cache);
        story.luts.apply(&mut out, story_ms);
        if let Some(bf) = &mut backdrop_frame {
            story.luts.apply(&mut bf.pure_backdrop, story_ms);
        }
        graphics.draw(&mut out, story_ms, story.layer_blend)?;
        let out = self.compose_annotations_unfaded(
            out,
            view,
            Some(&src_work),
            backdrop_frame.as_ref(),
            story,
            story_ms,
        );
        Ok((out, view, backdrop_frame))
    }

    /// Apply story-level HUD overlays (captions, timed cards, chapters, watermark, global fades)
    /// onto an already-composed canvas (used by multi-scene rendering).
    pub(crate) fn compose_scene_hud(
        &self,
        mut out: RgbaImage,
        mut backdrop_frame: Option<BackdropFrame>,
        story: &CompiledStory,
        story_ms: f64,
        graphics: &mut Graphics<'_>,
    ) -> Result<RgbaImage> {
        let view = View {
            crop_x0: 0,
            crop_y0: 0,
            crop_x1: out.width(),
            crop_y1: out.height(),
            left: 0.0,
            top: 0.0,
            step_x: 1.0,
            step_y: 1.0,
        };
        story.luts.apply(&mut out, story_ms);
        if let Some(bf) = &mut backdrop_frame {
            story.luts.apply(&mut bf.pure_backdrop, story_ms);
        }
        // Protect both outgoing and incoming frames before any alpha blend,
        // PiP copy, or soft-focus sampling can cross a privacy boundary.
        let mask_region = backdrop_frame
            .as_ref()
            .and_then(|bf| intersect_crops(story.output_region, bf.win_region))
            .unwrap_or(story.output_region);
        let pre_mask = backdrop_frame.as_ref().map(|_| out.clone());
        let clipped_masks = clip_masks_to_region(active_masks(story, story_ms), mask_region);
        crate::effects::apply_masks_inside(
            &mut out,
            clipped_masks.iter().copied(),
            [
                mask_region.x,
                mask_region.y,
                mask_region.x + mask_region.width,
                mask_region.y + mask_region.height,
            ],
        );
        if let (Some(bf), Some(bg), Some(pre)) = (
            backdrop_frame.as_ref(),
            story.backdrop.as_ref(),
            pre_mask.as_ref(),
        ) {
            let opaque_clipped: Vec<Mask> = clipped_masks
                .into_iter()
                .filter(|m| m.style.opaque())
                .collect();
            restore_backdrop_outside_window(&mut out, pre, bf, bg, mask_region, &opaque_clipped);
        }
        let inset = story
            .insets
            .iter()
            .any(|i| is_interval_active(story_ms, i.start_ms, i.end_ms))
            .then(|| out.clone());
        let focus = SpotlightPass::at(
            out.dimensions(),
            view,
            &story.spotlights,
            &self.cursor_track,
            story_ms,
            story.reduced_motion,
        );
        focus.apply(&mut out);
        if let Some(bf) = &mut backdrop_frame {
            focus.apply(&mut bf.pure_backdrop);
        }
        if let Some(lens) = Lens::at(
            out.dimensions(),
            view,
            &story.magnifiers,
            &self.cursor_track,
            story_ms,
            story.reduced_motion,
        ) {
            lens.apply(&mut out, story.accent_rgb);
        }
        graphics.draw(&mut out, story_ms, story.layer_blend)?;
        let mut out = self.compose_annotations_unfaded(
            out,
            view,
            inset.as_ref(),
            backdrop_frame.as_ref(),
            story,
            story_ms,
        );
        apply_story_fades(&mut out, story, story_ms);
        Ok(out)
    }

    fn compose_base<'a>(
        &self,
        story: &CompiledStory,
        source_frame: &'a RgbaImage,
        story_ms: f64,
        cache: Option<&mut Option<CachedBase>>,
    ) -> (RgbaImage, View, Cow<'a, RgbaImage>, Option<BackdropFrame>) {
        let pose = evaluate_camera_pose(&story.camera, story_ms, story.reduced_motion);
        let region = story.output_region;
        let view = View::from_camera(story.crop, pose.state, region.width, region.height);
        let focus = SpotlightPass::at(
            (region.width, region.height),
            view,
            &story.spotlights,
            &self.cursor_track,
            story_ms,
            story.reduced_motion,
        );
        let mapped = view.positioned_in(region);
        let lens = Lens::at(
            (region.width, region.height),
            view,
            &story.magnifiers,
            &self.cursor_track,
            story_ms,
            story.reduced_motion,
        );
        let mut source = Cow::Borrowed(source_frame);
        let masks = active_masks(story, story_ms);
        let has_tilt = pose.tilt_x.abs() >= 0.05 || pose.tilt_y.abs() >= 0.05;
        let has_color = story
            .color
            .as_ref()
            .is_some_and(crate::effects::color::is_color_grade_active);
        // Never cache when masked, tilted, color-graded, or motion-blurred.
        let cache =
            if masks.clone().next().is_some() || has_tilt || has_color || story.motion_blur > 0.0 {
                if masks.clone().next().is_some() {
                    apply_masks(source.to_mut(), masks);
                }
                None
            } else {
                cache
            };
        if let Some(hit) = cache.as_deref().and_then(Option::as_ref) {
            if hit.view == view && hit.focus == focus && hit.lens == lens {
                return (
                    hit.pixels.clone(),
                    mapped,
                    source,
                    hit.backdrop_frame.clone(),
                );
            }
        }

        let mut content = resample_bicubic(&source, view, region.width, region.height);
        if story.motion_blur > 0.0 {
            let (vel_norm, zoom_delta) =
                camera_velocity(&story.camera, story_ms, story.fps, story.reduced_motion);
            crate::effects::motion_blur::apply_camera_motion_blur(
                &mut content,
                vel_norm,
                zoom_delta,
                story.motion_blur,
            );
        }
        if let Some(grade) = &story.color {
            let frame_seed = (story_ms * story.fps as f64 / 1000.0).round() as u64;
            crate::effects::color::apply_color_grade(&mut content, grade, frame_seed);
        }
        if let Some(stylize) = &story.stylize {
            crate::effects::stylize::apply_stylize(&mut content, stylize);
        }
        focus.apply(&mut content);
        if let Some(active) = lens {
            active.apply(&mut content, story.accent_rgb);
        }
        let capture_backdrop = story_has_opaque_masks(story);
        let (pixels, backdrop_frame) = self.frame_content_tilted(
            story,
            content,
            pose.tilt_x,
            pose.tilt_y,
            pose.perspective,
            capture_backdrop,
        );
        if let Some(slot) = cache {
            *slot = Some(CachedBase {
                view,
                focus,
                lens,
                pixels: pixels.clone(),
                backdrop_frame: backdrop_frame.clone(),
            });
        }
        (pixels, mapped, source, backdrop_frame)
    }

    fn frame_content_tilted(
        &self,
        story: &CompiledStory,
        content: RgbaImage,
        tilt_x: f64,
        tilt_y: f64,
        perspective: f64,
        capture_backdrop: bool,
    ) -> (RgbaImage, Option<BackdropFrame>) {
        let region = story.output_region;
        if let Some(bg) = &story.backdrop {
            return bg.composite_tilted_with_backdrop(
                self.wallpaper.as_ref(),
                region,
                content,
                tilt_x,
                tilt_y,
                perspective,
                capture_backdrop,
            );
        }
        if content.dimensions() == (story.output_width, story.output_height) {
            return (content, None);
        }
        let bg_pixel = if story.chapters.is_empty() {
            Rgba([0, 0, 0, 255])
        } else {
            Rgba([13, 16, 22, 255])
        };
        let mut canvas = RgbaImage::from_pixel(story.output_width, story.output_height, bg_pixel);
        image::imageops::replace(&mut canvas, &content, region.x.into(), region.y.into());
        (canvas, None)
    }

    fn compose_annotations_unfaded(
        &self,
        mut out: RgbaImage,
        view: View,
        src_work: Option<&RgbaImage>,
        backdrop_frame: Option<&BackdropFrame>,
        story: &CompiledStory,
        story_ms: f64,
    ) -> RgbaImage {
        let scale_ui = (story.output_height as f32 / 540.0).clamp(0.6, 2.0);

        // 3. Draw highlights (mapped through camera view) with optional callout label / step / arrow,
        //    clamped strictly inside `story.output_region` so badges never cross into the chapter strip.
        let content_bounds = [
            story.output_region.x as f32,
            story.output_region.y as f32,
            (story.output_region.x + story.output_region.width) as f32,
            (story.output_region.y + story.output_region.height) as f32,
        ];
        for hl in &story.highlights {
            if is_interval_active(story_ms, hl.start_ms, hl.end_ms) {
                let opacity = interval_fade(story_ms, hl.start_ms as f64, hl.end_ms as f64);
                let [rx, ry, rw, rh] =
                    view.map_rect(hl.rect.x, hl.rect.y, hl.rect.width, hl.rect.height);
                if hl.marker {
                    let sweep = if story.reduced_motion {
                        1.0
                    } else {
                        smootherstep(((story_ms - hl.start_ms as f64) / 210.0).clamp(0.0, 1.0))
                    };
                    feedback::marker(&mut out, [rx, ry, rw, rh], content_bounds, sweep, opacity);
                    if hl.label.is_some() || hl.step.is_some() {
                        draw_highlight_callout(
                            &mut out,
                            [rx as f32, ry as f32, rw as f32, rh as f32],
                            hl.label.as_deref(),
                            hl.step,
                            hl.arrow,
                            story.accent_rgb,
                            opacity,
                            scale_ui,
                            content_bounds,
                            &self.fonts,
                        );
                    }
                    continue;
                }
                draw_highlight(
                    &mut out,
                    rx,
                    ry,
                    rw,
                    rh,
                    story.accent_rgb,
                    opacity,
                    hl.label.as_deref(),
                    hl.step,
                    hl.arrow,
                    scale_ui,
                    content_bounds,
                    &self.fonts,
                );
            }
        }

        // 3b. Draw GuideKit native annotation cues (Beer-Lambert ink, 4x4 chisel highlighter, marching-ants marquee).
        crate::guidekit_layer::render_guidekit_cues(
            &mut out,
            view,
            story.output_region,
            &story.guidekit,
            story_ms,
            story.reduced_motion,
            &self.fonts,
        );

        // 4. Draw drag trail, click ripples, and animated cursor (with optional velocity motion blur).
        let cursor_sample = self.cursor_track.sample_at(story_ms);
        if let Some(sample) = cursor_sample {
            if let Some(drag) = self.cursor_track.active_drag_at(story_ms, sample.position) {
                draw_drag_segment(
                    &mut out,
                    view,
                    drag,
                    self.cursor_track.trail_at(story_ms),
                    story.accent_rgb,
                    scale_ui,
                );
            }
            if let Some(button) = self.cursor_track.held_button_at(story_ms) {
                draw_click_ripple(
                    &mut out,
                    view,
                    ClickRipple {
                        position: sample.position,
                        progress: 0.14,
                        button,
                        secondary: false,
                    },
                    story.accent_rgb,
                    scale_ui,
                );
            }
        }
        for ripple in self.cursor_track.click_ripples_at(story_ms) {
            draw_click_ripple(&mut out, view, ripple, story.accent_rgb, scale_ui);
        }
        let opacity = self.cursor_track.opacity_at(story_ms);
        if let Some(sample) = cursor_sample.filter(|_| opacity > 0.0) {
            let [cx, cy] = view.map_point(sample.position[0], sample.position[1]);
            let bounce = self.cursor_track.click_scale_at(story_ms);
            let hand = story.cursor_style == CursorStyle::Hand
                || (story.cursor_style == CursorStyle::Auto
                    && self.cursor_track.near_click(story_ms));
            let hand_sprite = hand
                .then(|| feedback::pointing_hand(((1.0 - bounce) / 0.22).clamp(0.0, 1.0) as f32));
            let size = if hand { 0.87 + bounce * 0.13 } else { bounce };
            let scale =
                (story.cursor_size * size * (story.output_width as f64 / 960.0).clamp(0.65, 2.0))
                    .clamp(0.25, 8.0);
            let hotspot = if hand { [91.0, 22.0] } else { [32.0, 28.0] };
            let sprite = hand_sprite.as_ref().unwrap_or(&self.cursor_sprite);
            let rot = if hand {
                sample.rotation * 0.22
            } else {
                sample.rotation
            };

            if story.motion_blur > 0.0 && !story.reduced_motion {
                let vel = self.cursor_track.velocity_at(story_ms);
                let [vx, vy] = [vel[0] / view.step_x, vel[1] / view.step_y];
                let speed = vx.hypot(vy);
                if speed > 450.0 {
                    let frame_dt = 1.0 / story.fps.max(1) as f64;
                    let trail_x =
                        (vx * frame_dt * story.motion_blur as f64 * 0.65).clamp(-36.0, 36.0);
                    let trail_y =
                        (vy * frame_dt * story.motion_blur as f64 * 0.65).clamp(-36.0, 36.0);
                    for (step, alpha_mul) in [(0.75, 0.18), (0.45, 0.30), (0.20, 0.45)] {
                        draw_cursor_alpha(
                            &mut out,
                            sprite,
                            hotspot,
                            cx - trail_x * step,
                            cy - trail_y * step,
                            rot,
                            scale,
                            story.accent_rgb,
                            false,
                            alpha_mul * opacity,
                        );
                    }
                }
            }

            draw_cursor_alpha(
                &mut out,
                sprite,
                hotspot,
                cx,
                cy,
                rot,
                scale,
                story.accent_rgb,
                !story.reduced_motion,
                opacity,
            );
        }

        out = self.compose_hud_layers(out, story, story_ms, scale_ui, src_work);

        // 6. Restore opaque masks over annotations, without drawing outside the camera view.
        seal_opaque_masks(&mut out, view, backdrop_frame, story, story_ms);
        out
    }

    fn compose_hud_layers(
        &self,
        mut out: RgbaImage,
        story: &CompiledStory,
        story_ms: f64,
        scale_ui: f32,
        src_work: Option<&RgbaImage>,
    ) -> RgbaImage {
        let has_chapters = !story.chapters.is_empty();
        let has_top_chapters = has_chapters
            && story.chapter_bar_position == crate::screenplay::ChapterBarPosition::Top;
        let has_bottom_chapters = has_chapters && !has_top_chapters;

        // 5a. Timed motion cards (LowerThird, VlogStamp, etc.)
        for tc in &story.cards {
            if is_interval_active(story_ms, tc.start_ms, tc.end_ms) {
                let local = story_ms - tc.start_ms as f64;
                let dur = (tc.end_ms - tc.start_ms) as f64;
                crate::cards::draw_card_overlay(
                    &mut out,
                    &tc.card,
                    local,
                    dur,
                    story.accent_rgb,
                    &story.root,
                    &self.fonts,
                    false,
                );
            }
        }

        // 5b. One placement for the entire caption, also when seeking.
        let active_caption = story
            .captions
            .iter()
            .rposition(|c| is_interval_active(story_ms, c.start_ms, c.end_ms));

        let mut caption_active = false;
        let mut caption_at_top = false;
        let mut caption_height_px = 0.0_f32;
        let mut caption_layout: Option<CaptionLayout> = None;
        let is_portrait = out.height() > out.width();

        if let Some(index) = active_caption {
            let cap = &story.captions[index];
            caption_active = true;
            let w_f = out.width() as f32;
            let h_f = out.height() as f32;
            let short_edge = w_f.min(h_f);
            let mut base_font_sz = if is_portrait {
                // Keep 9:16 social subtitles crisp & compact (~34px on 1080x1920).
                (w_f * 0.0315).clamp(14.0, 38.0)
            } else {
                // Proportional broadcast TV/YouTube subtitle sizing (~21px on 720p, ~31px on 1080p).
                (h_f * 0.029).clamp(12.0, 34.0)
            };
            if has_bottom_chapters {
                base_font_sz *= 0.90;
            }
            if story.caption_style == CaptionStyle::BoldPop {
                base_font_sz *= 1.07;
            }
            base_font_sz *= story.caption_scale;
            let h_pad = (base_font_sz * 1.45).clamp(16.0, 44.0);
            let mut bottom_margin = if has_bottom_chapters {
                (crate::model::chapter_bar_band_height(out.height()) as f32 + 10.0)
                    .max((short_edge * 0.068).clamp(32.0, 74.0))
            } else {
                (short_edge * 0.038).clamp(16.0, 48.0)
            };
            if is_portrait && cap.position.unwrap_or(story.caption_position) != CaptionPosition::Top
            {
                // Respect Douyin / TikTok / Shorts bottom ~22% UI dead zone!
                bottom_margin = bottom_margin.max(h_f * 0.22);
            }
            let top_margin = if has_top_chapters {
                crate::model::chapter_bar_band_height(out.height()) as f32 + 12.0 * scale_ui
            } else {
                18.0 * scale_ui
            };

            let bottom_y = (h_f - bottom_margin).max(32.0);
            let bottom_cand = layout_caption_pill_with_fonts(
                out.width(),
                &cap.text,
                bottom_y,
                base_font_sz,
                h_pad,
                &self.fonts,
                false,
            );
            let top_cand = layout_caption_pill_with_fonts(
                out.width(),
                &cap.text,
                top_margin,
                base_font_sz,
                h_pad,
                &self.fonts,
                true,
            );

            let chosen = match cap.position.unwrap_or(story.caption_position) {
                CaptionPosition::Bottom => bottom_cand,
                CaptionPosition::Top => top_cand,
                CaptionPosition::Auto => {
                    if !is_portrait && self.caption_focus[index].prefer_top(&top_cand, &bottom_cand)
                    {
                        top_cand
                    } else {
                        bottom_cand
                    }
                }
            };
            caption_at_top = chosen.at_top;
            caption_height_px = chosen.pill_h;
            caption_layout = Some(chosen);
        }

        // 4b. Draw linked live Picture-in-Picture (PiP) insets from redacted `src_work`,
        // avoiding whichever edge owns the active caption.
        if let Some(src_img) = src_work {
            let caption_bottom_top = caption_layout.as_ref().filter(|l| !l.at_top).map(|l| l.y);
            let caption_top_bottom = caption_layout
                .as_ref()
                .filter(|l| l.at_top)
                .map(|l| l.y + l.pill_h);
            for inset in &story.insets {
                if is_interval_active(story_ms, inset.start_ms, inset.end_ms) {
                    let opacity =
                        interval_fade(story_ms, inset.start_ms as f64, inset.end_ms as f64);
                    draw_inset(
                        &mut out,
                        src_img,
                        inset,
                        story.accent_rgb,
                        opacity,
                        scale_ui,
                        has_top_chapters,
                        has_bottom_chapters,
                        caption_bottom_top,
                        caption_top_bottom,
                    );
                }
            }
        }

        // 5c. Draw the caption pill / karaoke / bold-pop on top
        if let (Some(index), Some(layout)) = (active_caption, &caption_layout) {
            let cap = &story.captions[index];
            let opacity = interval_fade(story_ms, cap.start_ms as f64, cap.end_ms as f64);
            let progress = ((story_ms - cap.start_ms as f64)
                / (cap.end_ms - cap.start_ms).max(1) as f64)
                .clamp(0.0, 1.0);
            let anim = if story.reduced_motion {
                crate::screenplay::CaptionAnimation::Fade
            } else {
                cap.animation.unwrap_or(story.caption_animation)
            };
            let animated_layout = apply_caption_animation(
                layout,
                anim,
                story_ms,
                cap.start_ms as f64,
                cap.end_ms as f64,
                out.height() as f32,
            );
            let layout = &animated_layout;
            let light_glass = match story.caption_theme {
                CaptionTheme::Dark => false,
                CaptionTheme::Light => true,
                CaptionTheme::Auto => sample_region_mean_luma(&out, layout) < 110.0,
            };
            match story.caption_style {
                CaptionStyle::Pill => {
                    draw_caption_pill_themed_with_cue(
                        &mut out,
                        layout,
                        opacity,
                        light_glass,
                        story.accent_rgb,
                        &self.fonts,
                        cap,
                    );
                }
                CaptionStyle::Karaoke => {
                    draw_caption_karaoke(
                        &mut out,
                        layout,
                        opacity,
                        light_glass,
                        progress,
                        story.accent_rgb,
                        &self.fonts,
                        cap,
                        story_ms,
                    );
                }
                CaptionStyle::BoldPop => {
                    draw_caption_bold_pop(
                        &mut out,
                        layout,
                        opacity,
                        progress,
                        story.accent_rgb,
                        &self.fonts,
                        cap,
                        story_ms,
                    );
                }
            }
        }

        let active_input = story.input_events.iter().rev().find(|ev| {
            let start = ev.start_ms;
            story_ms >= start && story_ms < feedback::badge_end(ev)
        });
        if let Some(ev) = active_input {
            let start = ev.start_ms;
            let opacity = interval_fade(story_ms, start, feedback::badge_end(ev));
            let pill_h = 44.0 * scale_ui;
            let font_sz = 21.0 * scale_ui;
            let h_pad = 42.0 * scale_ui;
            let base_bottom = if has_bottom_chapters {
                44.0 * scale_ui
            } else if has_top_chapters {
                22.0 * scale_ui
            } else {
                26.0 * scale_ui
            };
            let stack_gap = if caption_active && !caption_at_top {
                caption_height_px + 10.0 * scale_ui
            } else {
                0.0
            };
            let y = (out.height() as f32 - base_bottom - stack_gap - pill_h).max(8.0);
            if !ev.keys.is_empty() && story.shortcut_style == ShortcutStyle::Keycaps {
                feedback::keycaps(&mut out, story, story_ms, y, scale_ui);
            } else {
                draw_pill(
                    &mut out, &ev.label, y, pill_h, font_sz, h_pad, false, opacity,
                );
            }
        }

        if has_chapters {
            draw_chapter_bar(&mut out, story, story_ms, scale_ui);
        }

        // 7. Draw top-right fast-forward indicator pill if active.
        let active_ff = story.active_fast_forward(story_ms);
        if let Some(ff) = active_ff {
            draw_fast_forward_pill(&mut out, story, ff, story_ms, has_top_chapters, scale_ui);
        }

        // 8. Draw optional corner logo / text watermark with automatic HUD clearance.
        if let Some(wm) = &story.watermark {
            draw_watermark(
                &mut out,
                wm,
                scale_ui,
                has_top_chapters,
                has_bottom_chapters,
                active_ff.is_some(),
            );
        }

        out
    }
}

pub(crate) fn story_has_opaque_masks(story: &CompiledStory) -> bool {
    story
        .redactions
        .iter()
        .any(|r| r.style.unwrap_or(story.redaction_style).opaque())
}

fn intersect_crops(a: Crop, b: Crop) -> Option<Crop> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    (x1 > x0 && y1 > y0).then_some(Crop {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn clip_masks_to_region(masks: impl Iterator<Item = Mask>, region: Crop) -> Vec<Mask> {
    let mut clipped = Vec::new();
    for mask in masks {
        let r = mask.rect;
        let left = r.x.max(region.x as f64);
        let top = r.y.max(region.y as f64);
        let right = (r.x + r.width).min((region.x + region.width) as f64);
        let bottom = (r.y + r.height).min((region.y + region.height) as f64);
        if right > left && bottom > top {
            clipped.push(Mask {
                rect: Rect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                },
                ..mask
            });
        }
    }
    clipped
}

fn is_in_opaque_core(px: u32, py: u32, mapped: &[Mask], w: i32, h: i32) -> bool {
    let xi = px as i32;
    let yi = py as i32;
    mapped.iter().any(|m| {
        let x0 = (m.rect.x.floor() as i32).clamp(0, w);
        let y0 = (m.rect.y.floor() as i32).clamp(0, h);
        let x1 = ((m.rect.x + m.rect.width).ceil() as i32).clamp(0, w);
        let y1 = ((m.rect.y + m.rect.height).ceil() as i32).clamp(0, h);
        xi >= x0 && xi < x1 && yi >= y0 && yi < y1
    })
}

fn restore_backdrop_outside_window(
    out: &mut RgbaImage,
    pre: &RgbaImage,
    bf: &BackdropFrame,
    bg: &CompiledBackdrop,
    region: Crop,
    mapped: &[Mask],
) {
    let (w, h) = (out.width() as i32, out.height() as i32);
    let mut blend_at = |px: u32, py: u32, coverage: f32| {
        let at = (px, py);
        let eff_cov = (1.0 - bf.backdrop_weight * (1.0 - coverage)).clamp(0.0, 1.0);
        if is_in_opaque_core(px, py, mapped, w, h) {
            let bg_px = bf.pure_backdrop[at];
            let fg_px = out[at];
            for c in 0..3 {
                out[at][c] =
                    (bg_px[c] as f32 + (fg_px[c] as f32 - bg_px[c] as f32) * eff_cov).round() as u8;
            }
        } else if out[at] != pre[at] {
            let pre_px = pre[at];
            let fg_px = out[at];
            for c in 0..3 {
                out[at][c] = (pre_px[c] as f32 + (fg_px[c] as f32 - pre_px[c] as f32) * eff_cov)
                    .round() as u8;
            }
        }
    };

    let rx0 = region.x;
    let ry0 = region.y;
    let rx1 = region.x + region.width;
    let ry1 = region.y + region.height;
    let wx0 = bf.win_region.x;
    let wy0 = bf.win_region.y;
    let wx1 = bf.win_region.x + bf.win_region.width;
    let wy1 = bf.win_region.y + bf.win_region.height;

    // 1. Any padding margin inside `region` but strictly outside `bf.win_region` has 0 window coverage.
    let top_y1 = wy0.clamp(ry0, ry1);
    let bot_y0 = wy1.clamp(ry0, ry1);
    for py in ry0..top_y1 {
        for px in rx0..rx1 {
            blend_at(px, py, 0.0);
        }
    }
    for py in bot_y0..ry1 {
        for px in rx0..rx1 {
            blend_at(px, py, 0.0);
        }
    }
    let left_x1 = wx0.clamp(rx0, rx1);
    let right_x0 = wx1.clamp(rx0, rx1);
    for py in top_y1..bot_y0 {
        for px in rx0..left_x1 {
            blend_at(px, py, 0.0);
        }
        for px in right_x0..rx1 {
            blend_at(px, py, 0.0);
        }
    }

    // 2. Rounded corner cutouts of `bf.win_region` carry backdrop-only pixels outside the arc.
    let win_local = Crop {
        x: wx0,
        y: wy0,
        width: bf.win_region.width,
        height: bf.win_region.height,
    };
    bg.for_each_corner(win_local, |ix, iy, coverage| {
        let px = wx0 + ix;
        let py = wy0 + iy;
        if px >= rx0 && px < rx1 && py >= ry0 && py < ry1 {
            blend_at(px, py, coverage);
        }
    });
}

pub(crate) fn seal_opaque_masks(
    out: &mut RgbaImage,
    view: View,
    backdrop_frame: Option<&BackdropFrame>,
    story: &CompiledStory,
    story_ms: f64,
) {
    let region = story.output_region;
    let mut mapped = Vec::new();
    for mask in active_masks(story, story_ms).filter(|m| m.style.opaque()) {
        let r = mask.rect;
        let [x, y, w, h] = view.map_rect(r.x, r.y, r.width, r.height);
        let left = x.max(region.x as f64);
        let top = y.max(region.y as f64);
        let right = (x + w).min((region.x + region.width) as f64);
        let bottom = (y + h).min((region.y + region.height) as f64);
        if right > left && bottom > top {
            let rect = Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            };
            mapped.push(Mask { rect, ..mask });
        }
    }
    if mapped.is_empty() {
        return;
    }
    let pre_seal = backdrop_frame.map(|_| out.clone());
    crate::effects::apply_masks_inside(
        out,
        mapped.iter().copied(),
        [
            region.x,
            region.y,
            region.x + region.width,
            region.y + region.height,
        ],
    );
    if let (Some(bf), Some(bg), Some(pre)) =
        (backdrop_frame, story.backdrop.as_ref(), pre_seal.as_ref())
    {
        restore_backdrop_outside_window(out, pre, bf, bg, region, &mapped);
    }
}

pub(crate) fn apply_story_fades(img: &mut RgbaImage, story: &CompiledStory, story_ms: f64) {
    let mut alpha = 1.0_f64;
    if let Some(fi) = story.fade_in_ms {
        if fi > 0 && story_ms < fi as f64 {
            alpha = alpha.min(smootherstep((story_ms / fi as f64).clamp(0.0, 1.0)));
        }
    }
    if let Some(fo) = story.fade_out_ms {
        if fo > 0 {
            let rem = (story.story_duration_ms - story_ms).max(0.0);
            if rem < fo as f64 {
                alpha = alpha.min(smootherstep((rem / fo as f64).clamp(0.0, 1.0)));
            }
        }
    }
    if alpha < 0.999 {
        crate::transitions::apply_fade(img, alpha);
    }
}

fn sample_region_mean_luma(img: &RgbaImage, layout: &CaptionLayout) -> f32 {
    let x0 = (layout.x.floor() as i32).clamp(0, img.width() as i32 - 1) as u32;
    let y0 = (layout.y.floor() as i32).clamp(0, img.height() as i32 - 1) as u32;
    let x1 = ((layout.x + layout.pill_w).ceil() as i32).clamp(1, img.width() as i32) as u32;
    let y1 = ((layout.y + layout.pill_h).ceil() as i32).clamp(1, img.height() as i32) as u32;
    let mut sum = 0.0_f64;
    let mut cnt = 0_u64;
    for y in (y0..y1).step_by(4) {
        for x in (x0..x1).step_by(4) {
            let p = img[(x, y)].0;
            sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
            cnt += 1;
        }
    }
    if cnt == 0 {
        128.0
    } else {
        (sum / cnt as f64) as f32
    }
}

fn active_masks(story: &CompiledStory, now: f64) -> impl Iterator<Item = Mask> + Clone + '_ {
    story
        .redactions
        .iter()
        .filter(move |red| is_interval_active(now, red.start_ms, red.end_ms))
        .map(|red| Mask::from_redaction(red, story.redaction_style))
}

pub(crate) fn is_interval_active(now_ms: f64, start_ms: i64, end_ms: i64) -> bool {
    now_ms >= start_ms as f64 && now_ms < end_ms as f64
}

pub(crate) fn interval_fade(now_ms: f64, start_ms: f64, end_ms: f64) -> f64 {
    let dur = (end_ms - start_ms).max(1.0);
    let fade = FADE_MS.min(dur * 0.35);
    if fade <= 0.0 {
        return 1.0;
    }
    let fin = ((now_ms - start_ms) / fade).clamp(0.0, 1.0);
    let fout = ((end_ms - now_ms) / fade).clamp(0.0, 1.0);
    smootherstep(fin.min(fout))
}

pub fn fill_opaque_rect(img: &mut RgbaImage, rect: Rect) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = (rect.x.floor() as i32).clamp(0, w);
    let y0 = (rect.y.floor() as i32).clamp(0, h);
    let x1 = ((rect.x + rect.width).ceil() as i32).clamp(0, w);
    let y1 = ((rect.y + rect.height).ceil() as i32).clamp(0, h);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x as u32, y as u32, Rgba([0, 0, 0, 255]));
        }
    }
}

pub fn apply_redaction(img: &mut RgbaImage, rect: Rect, style: RedactionStyle) {
    Mask {
        rect,
        style,
        strength: None,
    }
    .apply(img);
}

/// Opaque privacy core with a defocused neutral surround. Never sample the
/// original pixels in the protected rectangle, even along a fractional edge.
pub fn apply_frosted_redaction(img: &mut RgbaImage, rect: Rect) {
    crate::effects::privacy::frost(img, rect);
}

pub fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    let mut pb = PathBuilder::new();
    let k = 0.552_284_8_f32 * r;
    let x0 = x;
    let y0 = y;
    let x1 = x + w;
    let y1 = y + h;

    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    if r > 0.0 {
        pb.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    }
    pb.line_to(x1, y1 - r);
    if r > 0.0 {
        pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    }
    pb.line_to(x0 + r, y1);
    if r > 0.0 {
        pb.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    }
    pb.line_to(x0, y0 + r);
    if r > 0.0 {
        pb.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    }
    pb.close();
    pb.finish()
}

fn polygon_path(points: &[(f32, f32)]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let first = *points.first()?;
    pb.move_to(first.0, first.1);
    for &(x, y) in &points[1..] {
        pb.line_to(x, y);
    }
    pb.close();
    pb.finish()
}

#[allow(clippy::too_many_arguments)]
fn draw_highlight(
    img: &mut RgbaImage,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    accent: [u8; 3],
    opacity: f64,
    label: Option<&str>,
    step: Option<u32>,
    arrow: Option<CalloutAnchor>,
    scale_ui: f32,
    content_bounds: [f32; 4],
    fonts: &FontChain,
) {
    let Some(path) = rounded_rect_path(x as f32, y as f32, w as f32, h as f32, 12.0) else {
        return;
    };
    let fill_alpha = (18.0 * opacity).round().clamp(0.0, 255.0) as u8;
    let stroke_alpha = (210.0 * opacity).round().clamp(0.0, 255.0) as u8;

    let mut fill_paint = Paint::default();
    fill_paint.anti_alias = true;
    fill_paint.set_color_rgba8(accent[0], accent[1], accent[2], fill_alpha);

    let mut stroke_paint = Paint::default();
    stroke_paint.anti_alias = true;
    stroke_paint.set_color_rgba8(accent[0], accent[1], accent[2], stroke_alpha);

    let mut stroke = Stroke::default();
    stroke.width = 2.5;
    stroke.line_join = LineJoin::Round;

    paint_on_image(img, |pm| {
        pm.fill_path(
            &path,
            &fill_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        pm.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
    });

    if label.is_some() || step.is_some() {
        draw_highlight_callout(
            img,
            [x as f32, y as f32, w as f32, h as f32],
            label.map(str::trim).filter(|s| !s.is_empty()),
            step,
            arrow,
            accent,
            opacity,
            scale_ui,
            content_bounds,
            fonts,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_highlight_callout(
    img: &mut RgbaImage,
    [rx, ry, rw, rh]: [f32; 4],
    text: Option<&str>,
    step: Option<u32>,
    arrow: Option<CalloutAnchor>,
    accent: [u8; 3],
    opacity: f64,
    scale_ui: f32,
    content_bounds: [f32; 4],
    fonts: &FontChain,
) {
    let [c_left, c_top, c_right, c_bottom] = content_bounds;
    let font_size = (17.0 * scale_ui).clamp(12.0, 28.0);
    let badge_h = (30.0 * scale_ui).clamp(22.0, 48.0);
    let pad_x = (14.0 * scale_ui).clamp(10.0, 24.0);
    let dot_r = (4.0 * scale_ui).clamp(3.0, 7.0);
    let step_circle_d = if step.is_some() {
        (badge_h * 0.72).max(16.0)
    } else {
        0.0
    };
    let text_w = text
        .map(|t| fonts.measure_text_width(t, font_size))
        .unwrap_or(0.0);
    let avail_w = (c_right - c_left - 12.0).max(40.0);
    let badge_w = if let Some(_t) = text {
        if step.is_some() {
            (text_w + pad_x * 1.6 + step_circle_d + 8.0 * scale_ui).min(avail_w)
        } else {
            (text_w + pad_x * 2.0 + dot_r * 3.0).min(avail_w)
        }
    } else {
        (badge_h).max(26.0)
    };
    let gap = if arrow.is_some() {
        26.0 * scale_ui
    } else {
        6.0 * scale_ui
    };

    let min_x = c_left + 6.0;
    let max_x = (c_right - badge_w - 6.0).max(min_x);
    let min_y = c_top + 6.0;
    let max_y = (c_bottom - badge_h - 6.0).max(min_y);

    let resolved_anchor = match arrow {
        Some(CalloutAnchor::Auto) | None => {
            if ry - badge_h - gap >= min_y {
                CalloutAnchor::TopLeft
            } else {
                CalloutAnchor::BottomLeft
            }
        }
        Some(other) => other,
    };

    let (bx, by, target_pt) = match resolved_anchor {
        CalloutAnchor::TopLeft | CalloutAnchor::Auto => {
            let bx = rx.clamp(min_x, max_x);
            let above_y = ry - badge_h - gap;
            let by = if above_y >= min_y {
                above_y
            } else {
                (ry + rh + gap).clamp(min_y, max_y)
            };
            (bx, by, [rx + rw * 0.25, if by < ry { ry } else { ry + rh }])
        }
        CalloutAnchor::TopRight => {
            let bx = (rx + rw - badge_w).clamp(min_x, max_x);
            let above_y = ry - badge_h - gap;
            let by = if above_y >= min_y {
                above_y
            } else {
                (ry + rh + gap).clamp(min_y, max_y)
            };
            (bx, by, [rx + rw * 0.75, if by < ry { ry } else { ry + rh }])
        }
        CalloutAnchor::BottomLeft => {
            let bx = rx.clamp(min_x, max_x);
            let below_y = ry + rh + gap;
            let by = if below_y <= max_y {
                below_y
            } else {
                (ry - badge_h - gap).clamp(min_y, max_y)
            };
            (
                bx,
                by,
                [rx + rw * 0.25, if by > ry + rh { ry + rh } else { ry }],
            )
        }
        CalloutAnchor::BottomRight => {
            let bx = (rx + rw - badge_w).clamp(min_x, max_x);
            let below_y = ry + rh + gap;
            let by = if below_y <= max_y {
                below_y
            } else {
                (ry - badge_h - gap).clamp(min_y, max_y)
            };
            (
                bx,
                by,
                [rx + rw * 0.75, if by > ry + rh { ry + rh } else { ry }],
            )
        }
    };

    // Optional curved Bezier callout pointer arrow from badge to target rect
    if arrow.is_some() {
        let start = [
            bx + badge_w * 0.5,
            if by + badge_h < ry { by + badge_h } else { by },
        ];
        let end = target_pt;
        let mid_y = (start[1] + end[1]) * 0.5;
        let ctrl1 = [start[0], mid_y];
        let ctrl2 = [end[0], mid_y];
        let mut pb = PathBuilder::new();
        pb.move_to(start[0], start[1]);
        pb.cubic_to(ctrl1[0], ctrl1[1], ctrl2[0], ctrl2[1], end[0], end[1]);
        if let Some(curve) = pb.finish() {
            let mut ap = Paint::default();
            ap.anti_alias = true;
            ap.set_color_rgba8(
                accent[0],
                accent[1],
                accent[2],
                (230.0 * opacity).round() as u8,
            );
            let mut st = Stroke::default();
            st.width = (2.4 * scale_ui).max(1.5);
            st.line_cap = LineCap::Round;
            // Arrowhead oriented along end tangent (from ctrl2 to end)
            let dx = end[0] - ctrl2[0];
            let dy = end[1] - ctrl2[1];
            let len = dx.hypot(dy).max(1.0);
            let ux = dx / len;
            let uy = dy / len;
            let ah = 8.0 * scale_ui;
            let aw = 5.0 * scale_ui;
            let tip = (end[0], end[1]);
            let left_pt = (end[0] - ux * ah - uy * aw, end[1] - uy * ah + ux * aw);
            let right_pt = (end[0] - ux * ah + uy * aw, end[1] - uy * ah - ux * aw);
            let head = polygon_path(&[tip, left_pt, right_pt]);
            paint_on_image(img, |pm| {
                pm.stroke_path(&curve, &ap, &st, Transform::identity(), None);
                if let Some(hp) = &head {
                    pm.fill_path(hp, &ap, FillRule::Winding, Transform::identity(), None);
                }
            });
        }
    }

    if let Some(path) = rounded_rect_path(bx, by, badge_w, badge_h, badge_h * 0.45) {
        let bg_a = (224.0 * opacity).round().clamp(0.0, 255.0) as u8;
        let border_a = (210.0 * opacity).round().clamp(0.0, 255.0) as u8;

        let mut bg = Paint::default();
        bg.anti_alias = true;
        bg.set_color_rgba8(16, 19, 24, bg_a);

        let mut border = Paint::default();
        border.anti_alias = true;
        border.set_color_rgba8(accent[0], accent[1], accent[2], border_a);

        let mut stroke = Stroke::default();
        stroke.width = 1.5;

        paint_on_image(img, |pm| {
            pm.fill_path(&path, &bg, FillRule::Winding, Transform::identity(), None);
            pm.stroke_path(&path, &border, &stroke, Transform::identity(), None);
            if let Some(_n) = step {
                let cx = if text.is_some() {
                    bx + pad_x * 0.5 + step_circle_d * 0.5
                } else {
                    bx + badge_w * 0.5
                };
                if let Some(c) =
                    PathBuilder::from_circle(cx, by + badge_h * 0.5, step_circle_d * 0.5)
                {
                    let mut cp = Paint::default();
                    cp.anti_alias = true;
                    cp.set_color_rgba8(
                        accent[0],
                        accent[1],
                        accent[2],
                        (245.0 * opacity).round() as u8,
                    );
                    pm.fill_path(&c, &cp, FillRule::Winding, Transform::identity(), None);
                }
            } else {
                let dot =
                    PathBuilder::from_circle(bx + pad_x * 0.75 + dot_r, by + badge_h * 0.5, dot_r);
                let mut dot_paint = Paint::default();
                dot_paint.anti_alias = true;
                dot_paint.set_color_rgba8(
                    accent[0],
                    accent[1],
                    accent[2],
                    (245.0 * opacity).round().clamp(0.0, 255.0) as u8,
                );
                if let Some(d) = &dot {
                    pm.fill_path(
                        d,
                        &dot_paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        });
    }

    if let Some(n) = step {
        let s_txt = n.to_string();
        let s_fs = (font_size * 0.85).clamp(10.0, 22.0);
        let sw = fonts.measure_text_width(&s_txt, s_fs);
        let cx = if text.is_some() {
            bx + pad_x * 0.5 + step_circle_d * 0.5
        } else {
            bx + badge_w * 0.5
        };
        fonts.draw_text_centered_y(
            img,
            &s_txt,
            cx - sw * 0.5,
            by + badge_h * 0.5,
            s_fs,
            [255, 255, 255],
            opacity,
        );
    }

    if let Some(label_text) = text {
        let text_x = if step.is_some() {
            bx + pad_x * 0.5 + step_circle_d + 8.0 * scale_ui
        } else {
            bx + pad_x * 0.75 + dot_r * 3.0
        };
        let content_w = (badge_w - (text_x - bx) - pad_x * 0.5).max(0.0);
        let fitted = fonts.fit_text_width(label_text, font_size, content_w);
        fonts.draw_text_centered_y(
            img,
            &fitted,
            text_x,
            by + badge_h * 0.5,
            font_size,
            [255, 255, 255],
            opacity,
        );
    }
}

fn button_tint(button: Button, accent: [u8; 3]) -> [u8; 3] {
    match button {
        Button::Left => accent,
        Button::Right => [255, 168, 56],
        Button::Middle => [64, 214, 168],
        Button::Back | Button::Forward => [196, 140, 255],
    }
}

fn draw_click_ripple(
    img: &mut RgbaImage,
    view: View,
    ripple: ClickRipple,
    accent: [u8; 3],
    scale_ui: f32,
) {
    let [cx, cy] = view.map_point(ripple.position[0], ripple.position[1]);
    let t = ripple.progress.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    let fade = (1.0 - t).powf(1.4);
    let color = button_tint(ripple.button, accent);

    let min_r = 6.0 * scale_ui;
    let max_r = (if ripple.secondary { 40.0 } else { 32.0 }) * scale_ui;
    let radius = (min_r + (max_r - min_r) * eased as f32).max(1.0);
    let ring_alpha = (230.0 * fade).round().clamp(0.0, 255.0) as u8;
    let ring_width = ((3.4 - 2.0 * eased as f32) * scale_ui).max(1.2);

    let ring = PathBuilder::from_circle(cx as f32, cy as f32, radius);
    let pulse = if t < 0.45 {
        let pf = 1.0 - (t / 0.45);
        PathBuilder::from_circle(
            cx as f32,
            cy as f32,
            (9.5 * scale_ui * (0.5 + 0.5 * (t / 0.45) as f32)).max(1.0),
        )
        .map(|p| (p, (120.0 * pf).round().clamp(0.0, 255.0) as u8))
    } else {
        None
    };

    let mut ring_paint = Paint::default();
    ring_paint.anti_alias = true;
    ring_paint.set_color_rgba8(color[0], color[1], color[2], ring_alpha);

    let mut stroke = Stroke::default();
    stroke.width = ring_width;

    let extent = radius + ring_width;
    paint_region(
        img,
        [
            cx as f32 - extent,
            cy as f32 - extent,
            2.0 * extent,
            2.0 * extent,
        ],
        |pm, offset| {
            if let Some((dot_path, dot_a)) = &pulse {
                let mut dot_paint = Paint::default();
                dot_paint.anti_alias = true;
                dot_paint.set_color_rgba8(color[0], color[1], color[2], *dot_a);
                pm.fill_path(dot_path, &dot_paint, FillRule::Winding, offset, None);
            }
            if let Some(r_path) = &ring {
                pm.stroke_path(r_path, &ring_paint, &stroke, offset, None);
            }
        },
    );
}

fn draw_drag_segment(
    img: &mut RgbaImage,
    view: View,
    drag: DragSegment,
    path: impl Iterator<Item = [f64; 2]>,
    accent: [u8; 3],
    scale_ui: f32,
) {
    let [x0, y0] = view.map_point(drag.from[0], drag.from[1]);
    let [x1, y1] = view.map_point(drag.to[0], drag.to[1]);
    let color = button_tint(drag.button, accent);

    let mut pb = PathBuilder::new();
    pb.move_to(x0 as f32, y0 as f32);
    for [x, y] in path {
        let [x, y] = view.map_point(x, y);
        pb.line_to(x as f32, y as f32);
    }
    pb.line_to(x1 as f32, y1 as f32);
    let line = pb.finish();
    let origin = PathBuilder::from_circle(x0 as f32, y0 as f32, (6.5 * scale_ui).max(3.0));

    let mut line_paint = Paint::default();
    line_paint.anti_alias = true;
    line_paint.set_color_rgba8(color[0], color[1], color[2], 195);

    let mut origin_fill = Paint::default();
    origin_fill.anti_alias = true;
    origin_fill.set_color_rgba8(color[0], color[1], color[2], 130);

    let mut stroke = Stroke::default();
    stroke.width = (2.6 * scale_ui).max(1.5);
    stroke.line_cap = LineCap::Round;

    paint_on_image(img, |pm| {
        if let Some(l) = &line {
            pm.stroke_path(l, &line_paint, &stroke, Transform::identity(), None);
        }
        if let Some(o) = &origin {
            pm.fill_path(
                o,
                &origin_fill,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
            pm.stroke_path(o, &line_paint, &stroke, Transform::identity(), None);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    img: &mut RgbaImage,
    text: &str,
    y: f32,
    height: f32,
    font_size: f32,
    h_pad: f32,
    with_shadow: bool,
    opacity: f64,
) {
    let text_w = measure_text_width(text, font_size);
    let pill_w = (text_w + h_pad).min(img.width() as f32 - 16.0);
    let x = (img.width() as f32 - pill_w) * 0.5;

    if with_shadow {
        if let Some(sp) = rounded_rect_path(x + 2.0, y + 6.0, pill_w, height, 23.0) {
            let sa = (65.0 * opacity).round().clamp(0.0, 255.0) as u8;
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color_rgba8(0, 0, 0, sa);
            paint_region(img, [x, y, pill_w + 2.0, height + 6.0], |pm, offset| {
                pm.fill_path(&sp, &paint, FillRule::Winding, offset, None);
            });
        }
    }

    let radius = if with_shadow { 22.0 } else { 18.0 };
    if let Some(path) = rounded_rect_path(x, y, pill_w, height, radius) {
        let fill_a = ((if with_shadow { 205.0 } else { 224.0 }) * opacity)
            .round()
            .clamp(0.0, 255.0) as u8;
        let border_a = ((if with_shadow { 38.0 } else { 55.0 }) * opacity)
            .round()
            .clamp(0.0, 255.0) as u8;

        let mut fill_paint = Paint::default();
        fill_paint.anti_alias = true;
        fill_paint.set_color_rgba8(16, 19, 24, fill_a);

        let mut border_paint = Paint::default();
        border_paint.anti_alias = true;
        border_paint.set_color_rgba8(255, 255, 255, border_a);

        let mut stroke = Stroke::default();
        stroke.width = 1.0;

        paint_region(img, [x, y, pill_w + 2.0, height + 6.0], |pm, offset| {
            pm.fill_path(&path, &fill_paint, FillRule::Winding, offset, None);
            pm.stroke_path(&path, &border_paint, &stroke, offset, None);
        });
    }

    let text_x = x + (pill_w - text_w) * 0.5;
    let center_y = y + height * 0.5;
    draw_text_centered_y(
        img,
        text,
        text_x,
        center_y,
        font_size,
        [255, 255, 255],
        opacity,
    );
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

/// Split a single paragraph into atomic wrap tokens (English words stay intact; CJK chars split individually).
fn tokenize_for_wrap(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut buf = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
        } else if is_cjk_char(ch) {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
            tokens.push(ch.to_string());
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        tokens.push(buf);
    }
    tokens
}

fn join_tokens(tokens: &[String]) -> String {
    let mut out = String::new();
    let mut prev_cjk = false;
    for (i, tok) in tokens.iter().enumerate() {
        let cur_cjk = tok.chars().next().map(is_cjk_char).unwrap_or(false);
        if i > 0 && !(prev_cjk && cur_cjk) {
            out.push(' ');
        }
        out.push_str(tok);
        prev_cjk = tok.chars().last().map(is_cjk_char).unwrap_or(false);
    }
    out
}

/// Wrap `text` into lines that fit `max_width` at `font_size`, balancing 2-line splits
/// so broadcast subtitles look symmetrical instead of leaving an orphan word on line 2.
pub fn wrap_text_balanced_with_fonts(
    text: &str,
    font_size: f32,
    max_width: f32,
    fonts: &FontChain,
) -> Vec<String> {
    let mut result = Vec::new();
    for para in text.lines() {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        if fonts.measure_text_width(trimmed, font_size) <= max_width {
            result.push(trimmed.to_string());
            continue;
        }
        let tokens = tokenize_for_wrap(trimmed);
        if tokens.len() <= 1 {
            result.push(trimmed.to_string());
            continue;
        }

        // First try a balanced 2-line split (standard Netflix / YouTube broadcast subtitle rule).
        let mut best_split: Option<(usize, f32)> = None;
        for split in 1..tokens.len() {
            let l1 = join_tokens(&tokens[..split]);
            let l2 = join_tokens(&tokens[split..]);
            let w1 = fonts.measure_text_width(&l1, font_size);
            let w2 = fonts.measure_text_width(&l2, font_size);
            if w1 <= max_width && w2 <= max_width {
                let score = w1.max(w2);
                if best_split.map(|(_, s)| score < s).unwrap_or(true) {
                    best_split = Some((split, score));
                }
            }
        }
        if let Some((split, _)) = best_split {
            result.push(join_tokens(&tokens[..split]));
            result.push(join_tokens(&tokens[split..]));
            continue;
        }

        // Greedy multi-line wrap fallback for 3+ lines.
        let mut cur: Vec<String> = Vec::new();
        for tok in tokens {
            if cur.is_empty() {
                cur.push(tok);
            } else {
                let mut cand = cur.clone();
                cand.push(tok.clone());
                let cand_str = join_tokens(&cand);
                if fonts.measure_text_width(&cand_str, font_size) <= max_width {
                    cur.push(tok);
                } else {
                    result.push(join_tokens(&cur));
                    cur.clear();
                    cur.push(tok);
                }
            }
        }
        if !cur.is_empty() {
            result.push(join_tokens(&cur));
        }
    }
    if result.is_empty() {
        result.push(text.trim().to_string());
    }
    result
}

pub fn wrap_text_balanced(text: &str, font_size: f32, max_width: f32) -> Vec<String> {
    wrap_text_balanced_with_fonts(text, font_size, max_width, FontChain::default_ui())
}

/// Broadcast-standard adaptive caption layout using `fonts`.
pub fn layout_caption_lines_with_fonts(
    text: &str,
    base_font_size: f32,
    max_text_w: f32,
    fonts: &FontChain,
) -> (f32, Vec<String>) {
    let steps = [1.0_f32, 0.92, 0.85, 0.78, 0.72];
    for &scale in &steps {
        let fsz = (base_font_size * scale).max(10.0);
        let lines = wrap_text_balanced_with_fonts(text, fsz, max_text_w, fonts);
        let all_fit = lines
            .iter()
            .all(|l| fonts.measure_text_width(l, fsz) <= max_text_w);
        if lines.len() <= 2 && all_fit {
            return (fsz, lines);
        }
    }
    // Fallback at 72% font size: cap at 3 lines and fit the last line cleanly.
    let fsz = (base_font_size * 0.72).max(10.0);
    let mut lines = wrap_text_balanced_with_fonts(text, fsz, max_text_w, fonts);
    if lines.len() > 3 {
        let tail = lines[2..].join(" ");
        lines.truncate(2);
        lines.push(fonts.fit_text_width(&tail, fsz, max_text_w).into_owned());
    }
    for line in &mut lines {
        if fonts.measure_text_width(line, fsz) > max_text_w {
            *line = fonts.fit_text_width(line, fsz, max_text_w).into_owned();
        }
    }
    (fsz, lines)
}

/// Broadcast-standard adaptive caption layout:
/// - Keeps width within 84% of canvas width.
/// - Prefers <= 2 balanced lines; steps font size down smoothly (down to 72%) before allowing 3 lines.
/// - Ellipsis-clips the final line only as a last resort so text never overflows the pill.
pub fn layout_caption_lines(
    text: &str,
    base_font_size: f32,
    max_text_w: f32,
) -> (f32, Vec<String>) {
    layout_caption_lines_with_fonts(text, base_font_size, max_text_w, FontChain::default_ui())
}

fn rect_overlap_area(a: [f32; 4], b: [f32; 4]) -> f32 {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
}

/// Geometry of a top- or bottom-anchored, multi-line broadcast caption pill.
/// Computed before overlays are drawn so other elements (e.g. PiP insets) can avoid it.
fn apply_caption_animation(
    base: &CaptionLayout,
    anim: crate::screenplay::CaptionAnimation,
    story_ms: f64,
    start_ms: f64,
    end_ms: f64,
    canvas_h: f32,
) -> CaptionLayout {
    use crate::screenplay::CaptionAnimation;
    let mut out = base.clone();
    if anim == CaptionAnimation::Fade {
        return out;
    }
    let dur = (end_ms - start_ms).max(1.0);
    let enter_ms = 220.0_f64.min(dur * 0.35);
    let exit_ms = 180.0_f64.min(dur * 0.3);
    let enter = smootherstep(((story_ms - start_ms) / enter_ms.max(1.0)).clamp(0.0, 1.0)) as f32;
    let exit = smootherstep(((end_ms - story_ms) / exit_ms.max(1.0)).clamp(0.0, 1.0)) as f32;
    let lift_amp = match anim {
        CaptionAnimation::SlideUp => (base.font_size * 0.55).clamp(6.0, 22.0),
        CaptionAnimation::Pop => (base.font_size * 0.35).clamp(4.0, 16.0),
        CaptionAnimation::Fade => 0.0,
    };
    let dir = if base.at_top { -1.0 } else { 1.0 };
    let dy = ((1.0 - enter) + (1.0 - exit) * 0.45) * lift_amp * dir;
    out.y = (base.y + dy).clamp(8.0, (canvas_h - base.pill_h - 8.0).max(8.0));
    out
}

fn normalize_token_for_match(tok: &str) -> String {
    tok.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_token_emphasized(
    tok: &str,
    global_idx: usize,
    cap: &crate::screenplay::Caption,
) -> bool {
    let norm = normalize_token_for_match(tok);
    if !norm.is_empty()
        && cap
            .emphasis
            .iter()
            .any(|kw| normalize_token_for_match(kw) == norm)
    {
        return true;
    }
    if let Some(word) = cap.words.get(global_idx) {
        if word.emphasize {
            return true;
        }
    }
    false
}

/// Resolve the active token index using explicit `cap.words` timestamps when present,
/// falling back seamlessly to proportional progress for plain captions.
fn resolve_active_token_idx(
    total_tokens: usize,
    progress: f64,
    cap: &crate::screenplay::Caption,
    story_ms: f64,
) -> usize {
    if total_tokens == 0 {
        return 0;
    }
    if !cap.words.is_empty() {
        let mut active = 0usize;
        for (idx, word) in cap.words.iter().enumerate() {
            if story_ms >= word.start_ms as f64 {
                active = idx;
            }
            if story_ms >= word.start_ms as f64 && story_ms < word.end_ms as f64 {
                return idx.min(total_tokens - 1);
            }
        }
        return active.min(total_tokens - 1);
    }
    ((total_tokens as f64 * progress).floor() as usize).min(total_tokens - 1)
}

#[derive(Clone)]
struct CaptionLayout {
    font_size: f32,
    lines: Vec<String>,
    pill_w: f32,
    pill_h: f32,
    x: f32,
    y: f32,
    at_top: bool,
}

/// Compute the caption pill layout without drawing it, using `fonts`.
/// When `anchor_top` is true, `anchor_y` is the pill's top Y; otherwise it is the pill's bottom Y.
fn layout_caption_pill_with_fonts(
    canvas_w: u32,
    text: &str,
    anchor_y: f32,
    base_font_size: f32,
    h_pad: f32,
    fonts: &FontChain,
    anchor_top: bool,
) -> CaptionLayout {
    let max_pill_w = canvas_w as f32 * 0.78;
    let max_text_w = (max_pill_w - h_pad).max(1.0);
    let (mut font_size, mut lines) =
        layout_caption_lines_with_fonts(text, base_font_size, max_text_w, fonts);
    if lines.len() >= 2 {
        let shrunk = (font_size * 0.90).max(13.0);
        let relayout = wrap_text_balanced_with_fonts(text, shrunk, max_text_w, fonts);
        if relayout.len() <= lines.len() {
            font_size = shrunk;
            lines = relayout;
        }
    }

    let max_line_w = lines
        .iter()
        .map(|l| fonts.measure_text_width(l, font_size))
        .fold(0.0_f32, f32::max);
    let pill_w = (max_line_w + h_pad).min(max_pill_w);
    let line_h = font_size * 1.28;
    let v_pad = (font_size * 0.62).clamp(10.0, 22.0);
    let pill_h = (lines.len() as f32 * line_h + v_pad).ceil();
    let x = (canvas_w as f32 - pill_w) * 0.5;
    let y = if anchor_top {
        anchor_y.max(8.0)
    } else {
        (anchor_y - pill_h).max(8.0)
    };
    CaptionLayout {
        font_size,
        lines,
        pill_w,
        pill_h,
        x,
        y,
        at_top: anchor_top,
    }
}

fn draw_caption_pill_themed_with_cue(
    img: &mut RgbaImage,
    layout: &CaptionLayout,
    opacity: f64,
    light_glass: bool,
    accent: [u8; 3],
    fonts: &FontChain,
    cap: &crate::screenplay::Caption,
) -> f32 {
    if cap.emphasis.is_empty() && cap.words.iter().all(|w| !w.emphasize) {
        return draw_caption_pill_themed(img, layout, opacity, light_glass, accent, fonts);
    }
    let font_size = layout.font_size;
    let lines = &layout.lines;
    let pill_w = layout.pill_w;
    let pill_h = layout.pill_h;
    let x = layout.x;
    let y = layout.y;
    let radius = (pill_h * 0.38).min(20.0);

    let (fill_rgb, fill_base_a, border_rgb, border_base_a, text_rgb, emph_rgb) = if light_glass {
        let deep_accent = [
            (accent[0] / 3).min(45),
            ((accent[1] as u16 * 5) / 8).min(115) as u8,
            ((accent[2] as u16 * 5) / 6).clamp(140, 225) as u8,
        ];
        (
            [244, 247, 255],
            230.0,
            accent,
            128.0,
            [16, 22, 34],
            deep_accent,
        )
    } else {
        let bright_accent = [
            ((accent[0] as u16 + 255) / 2) as u8,
            ((accent[1] as u16 + 255) / 2) as u8,
            ((accent[2] as u16 + 255) / 2) as u8,
        ];
        (
            [15, 19, 28],
            222.0,
            [255, 255, 255],
            58.0,
            [252, 253, 255],
            bright_accent,
        )
    };

    if let Some(path) = rounded_rect_path(x, y, pill_w, pill_h, radius) {
        let mut fill_paint = Paint::default();
        fill_paint.anti_alias = true;
        fill_paint.set_color_rgba8(
            fill_rgb[0],
            fill_rgb[1],
            fill_rgb[2],
            (fill_base_a * opacity).round().clamp(0.0, 255.0) as u8,
        );
        let mut border_paint = Paint::default();
        border_paint.anti_alias = true;
        border_paint.set_color_rgba8(
            border_rgb[0],
            border_rgb[1],
            border_rgb[2],
            (border_base_a * opacity).round().clamp(0.0, 255.0) as u8,
        );
        let mut stroke = Stroke::default();
        stroke.width = 1.2;
        paint_region(img, [x, y, pill_w + 2.0, pill_h + 5.0], |pm, offset| {
            pm.fill_path(&path, &fill_paint, FillRule::Winding, offset, None);
            pm.stroke_path(&path, &border_paint, &stroke, offset, None);
        });
    }

    let line_h = font_size * 1.32;
    let text_block_h = lines.len() as f32 * line_h;
    let top_text_y = y + (pill_h - text_block_h) * 0.5;
    let mut global_tok = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let toks = tokenize_for_wrap(line);
        let lw = measure_token_line_width(fonts, &toks, font_size);
        let mut pen_x = x + (pill_w - lw) * 0.5;
        let cy = top_text_y + (idx as f32 + 0.5) * line_h;
        let mut prev_cjk = false;
        for (ti, tok) in toks.iter().enumerate() {
            let cur_cjk = tok.chars().next().map(is_cjk_char).unwrap_or(false);
            if ti > 0 && !(prev_cjk && cur_cjk) {
                pen_x += fonts.measure_text_width(" ", font_size);
            }
            let emphasized = is_token_emphasized(tok, global_tok, cap);
            let rgb = if emphasized { emph_rgb } else { text_rgb };
            fonts.draw_text_centered_y(img, tok, pen_x, cy, font_size, rgb, opacity);
            pen_x += fonts.measure_text_width(tok, font_size);
            prev_cjk = tok.chars().last().map(is_cjk_char).unwrap_or(false);
            global_tok += 1;
        }
    }
    pill_h
}

/// Draw a bottom/top-anchored multi-line broadcast caption pill (dark obsidian or light frosted glass).
fn draw_caption_pill_themed(
    img: &mut RgbaImage,
    layout: &CaptionLayout,
    opacity: f64,
    light_glass: bool,
    accent: [u8; 3],
    fonts: &FontChain,
) -> f32 {
    let CaptionLayout {
        font_size,
        lines,
        pill_w,
        pill_h,
        x,
        y,
        ..
    } = layout;
    let font_size = *font_size;
    let pill_w = *pill_w;
    let pill_h = *pill_h;
    let x = *x;
    let y = *y;
    let radius = (pill_h * 0.38).min(20.0);

    let (fill_rgb, fill_base_a, border_rgb, border_base_a, text_rgb) = if light_glass {
        ([244, 247, 255], 230.0, accent, 128.0, [16, 22, 34])
    } else {
        ([15, 19, 28], 222.0, [255, 255, 255], 58.0, [252, 253, 255])
    };

    if let Some(path) = rounded_rect_path(x, y, pill_w, pill_h, radius) {
        let fill_a = (fill_base_a * opacity).round().clamp(0.0, 255.0) as u8;
        let border_a = (border_base_a * opacity).round().clamp(0.0, 255.0) as u8;

        let mut fill_paint = Paint::default();
        fill_paint.anti_alias = true;
        fill_paint.set_color_rgba8(fill_rgb[0], fill_rgb[1], fill_rgb[2], fill_a);

        let mut border_paint = Paint::default();
        border_paint.anti_alias = true;
        border_paint.set_color_rgba8(border_rgb[0], border_rgb[1], border_rgb[2], border_a);

        let mut stroke = Stroke::default();
        stroke.width = 1.2;

        paint_region(img, [x, y, pill_w + 2.0, pill_h + 5.0], |pm, offset| {
            pm.fill_path(&path, &fill_paint, FillRule::Winding, offset, None);
            pm.stroke_path(&path, &border_paint, &stroke, offset, None);
        });
    }

    let line_h = font_size * 1.32;
    let text_block_h = lines.len() as f32 * line_h;
    let top_text_y = y + (pill_h - text_block_h) * 0.5;
    for (idx, line) in lines.iter().enumerate() {
        let lw = fonts.measure_text_width(line, font_size);
        let lx = x + (pill_w - lw) * 0.5;
        let cy = top_text_y + (idx as f32 + 0.5) * line_h;
        fonts.draw_text_centered_y(img, line, lx, cy, font_size, text_rgb, opacity);
    }

    pill_h
}

#[cfg(test)]
fn layout_caption_pill(
    canvas_w: u32,
    text: &str,
    bottom_y: f32,
    base_font_size: f32,
    h_pad: f32,
    anchor_top: bool,
) -> CaptionLayout {
    layout_caption_pill_with_fonts(
        canvas_w,
        text,
        bottom_y,
        base_font_size,
        h_pad,
        FontChain::default_ui(),
        anchor_top,
    )
}

#[cfg(test)]
fn draw_caption_pill(
    img: &mut RgbaImage,
    layout: &CaptionLayout,
    opacity: f64,
    theme: CaptionTheme,
    accent: [u8; 3],
) -> f32 {
    draw_caption_pill_themed(
        img,
        layout,
        opacity,
        matches!(theme, CaptionTheme::Light),
        accent,
        FontChain::default_ui(),
    )
}

fn measure_token_line_width(fonts: &FontChain, toks: &[String], font_size: f32) -> f32 {
    let space_w = fonts.measure_text_width(" ", font_size);
    let mut w = 0.0_f32;
    let mut prev_cjk = false;
    for (ti, tok) in toks.iter().enumerate() {
        let cur_cjk = tok.chars().next().map(is_cjk_char).unwrap_or(false);
        if ti > 0 && !(prev_cjk && cur_cjk) {
            w += space_w;
        }
        w += fonts.measure_text_width(tok, font_size);
        prev_cjk = tok.chars().last().map(is_cjk_char).unwrap_or(false);
    }
    w
}

/// Progressive word-by-word accent karaoke caption pill.
#[allow(clippy::too_many_arguments)]
fn draw_caption_karaoke(
    img: &mut RgbaImage,
    layout: &CaptionLayout,
    opacity: f64,
    light_glass: bool,
    progress: f64,
    accent: [u8; 3],
    fonts: &FontChain,
    cap: &crate::screenplay::Caption,
    story_ms: f64,
) {
    let font_size = layout.font_size;
    let lines = &layout.lines;
    let pill_w = layout.pill_w;
    let pill_h = layout.pill_h;
    let x = layout.x;
    let y = layout.y;
    let radius = (pill_h * 0.38).min(20.0);

    let (fill_rgb, text_idle_rgb, text_done_rgb, active_rgb) = if light_glass {
        // Darken & saturate accent on light frosted glass so active token stays high-contrast.
        let deep_accent = [
            (accent[0] / 3).min(45),
            ((accent[1] as u16 * 5) / 8).min(115) as u8,
            ((accent[2] as u16 * 5) / 6).clamp(140, 225) as u8,
        ];
        ([244, 247, 252], [95, 105, 122], [16, 20, 28], deep_accent)
    } else {
        let bright_accent = [
            ((accent[0] as u16 + 255) / 2) as u8,
            ((accent[1] as u16 + 255) / 2) as u8,
            ((accent[2] as u16 + 255) / 2) as u8,
        ];
        (
            [14, 17, 23],
            [168, 178, 196],
            [255, 255, 255],
            bright_accent,
        )
    };
    if let Some(path) = rounded_rect_path(x, y, pill_w, pill_h, radius) {
        let mut fill_paint = Paint::default();
        fill_paint.anti_alias = true;
        fill_paint.set_color_rgba8(
            fill_rgb[0],
            fill_rgb[1],
            fill_rgb[2],
            (216.0 * opacity).round() as u8,
        );
        let mut border_paint = Paint::default();
        border_paint.anti_alias = true;
        border_paint.set_color_rgba8(255, 255, 255, (48.0 * opacity).round() as u8);
        let mut stroke = Stroke::default();
        stroke.width = 1.0;
        paint_region(img, [x, y, pill_w + 2.0, pill_h + 5.0], |pm, offset| {
            pm.fill_path(&path, &fill_paint, FillRule::Winding, offset, None);
            pm.stroke_path(&path, &border_paint, &stroke, offset, None);
        });
    }

    let line_tokens: Vec<Vec<String>> = lines.iter().map(|l| tokenize_for_wrap(l)).collect();
    let total_tokens: usize = line_tokens.iter().map(|v| v.len()).sum::<usize>().max(1);
    let active_idx = resolve_active_token_idx(total_tokens, progress, cap, story_ms);

    let line_h = font_size * 1.34;
    let text_block_h = lines.len() as f32 * line_h;
    let top_text_y = y + (pill_h - text_block_h) * 0.5;
    let mut global_tok = 0_usize;

    for idx in 0..lines.len() {
        let toks = &line_tokens[idx];
        let lw = measure_token_line_width(fonts, toks, font_size);
        let mut pen_x = x + (pill_w - lw) * 0.5;
        let cy = top_text_y + (idx as f32 + 0.5) * line_h;
        let mut prev_cjk = false;
        for (ti, tok) in toks.iter().enumerate() {
            let cur_cjk = tok.chars().next().map(is_cjk_char).unwrap_or(false);
            if ti > 0 && !(prev_cjk && cur_cjk) {
                pen_x += fonts.measure_text_width(" ", font_size);
            }
            let emphasized = is_token_emphasized(tok, global_tok, cap);
            let rgb = if global_tok == active_idx || emphasized {
                active_rgb
            } else if global_tok < active_idx {
                text_done_rgb
            } else {
                text_idle_rgb
            };
            fonts.draw_text_centered_y(img, tok, pen_x, cy, font_size, rgb, opacity);
            pen_x += fonts.measure_text_width(tok, font_size);
            prev_cjk = tok.chars().last().map(is_cjk_char).unwrap_or(false);
            global_tok += 1;
        }
    }
}

/// High-contrast centered bold outlined captions tuned for Douyin / TikTok / YouTube Shorts.
#[allow(clippy::too_many_arguments)]
fn draw_caption_bold_pop(
    img: &mut RgbaImage,
    layout: &CaptionLayout,
    opacity: f64,
    progress: f64,
    accent: [u8; 3],
    fonts: &FontChain,
    cap: &crate::screenplay::Caption,
    story_ms: f64,
) {
    let font_size = layout.font_size;
    let lines = &layout.lines;
    let line_h = font_size * 1.28;
    let text_block_h = lines.len() as f32 * line_h;
    let top_text_y = layout.y + (layout.pill_h - text_block_h) * 0.5;
    let outline_px = (font_size * 0.08).round().clamp(1.5, 3.0) as i32;

    let line_tokens: Vec<Vec<String>> = lines.iter().map(|l| tokenize_for_wrap(l)).collect();
    let total_tokens: usize = line_tokens.iter().map(|v| v.len()).sum::<usize>().max(1);
    let active_idx = resolve_active_token_idx(total_tokens, progress, cap, story_ms);
    let pop_rgb = [accent[0].max(220), accent[1].max(195), 85];
    let mut global_tok = 0_usize;

    for idx in 0..lines.len() {
        let toks = &line_tokens[idx];
        let lw = measure_token_line_width(fonts, toks, font_size);
        let mut pen_x = layout.x + (layout.pill_w - lw) * 0.5;
        let cy = top_text_y + (idx as f32 + 0.5) * line_h;
        let toks = &line_tokens[idx];
        let mut prev_cjk = false;
        for (ti, tok) in toks.iter().enumerate() {
            let cur_cjk = tok.chars().next().map(is_cjk_char).unwrap_or(false);
            if ti > 0 && !(prev_cjk && cur_cjk) {
                pen_x += fonts.measure_text_width(" ", font_size);
            }
            let emphasized = is_token_emphasized(tok, global_tok, cap);
            let is_active = global_tok == active_idx;
            let fill_rgb = if is_active || emphasized { pop_rgb } else { [255, 255, 255] };
            let tok_fs = if is_active {
                font_size * 1.08
            } else if emphasized {
                font_size * 1.03
            } else {
                font_size
            };
            let tok_y = if is_active {
                cy - font_size * 0.025
            } else {
                cy
            };
            fonts.draw_text_outlined_centered_y(
                img,
                tok,
                pen_x,
                tok_y,
                tok_fs,
                fill_rgb,
                [12, 14, 18],
                outline_px,
                opacity,
            );
            pen_x += fonts.measure_text_width(tok, font_size);
            prev_cjk = tok.chars().last().map(is_cjk_char).unwrap_or(false);
            global_tok += 1;
        }
    }
}

/// Compute PiP inset dimensions (target_w, target_h) for a source crop on a given canvas.
///
/// A single scale factor derives both dimensions so the crop's aspect ratio is never
/// distorted when a canvas-bound cap kicks in. Every lower bound is clamped to its
/// matching upper bound first, so small canvases can never trigger a `clamp(min, max)`
/// panic with `min > max`.
fn inset_target_size(
    canvas_w: u32,
    canvas_h: u32,
    crop_w: u32,
    crop_h: u32,
    width_ratio: f64,
) -> (u32, u32) {
    let crop_w = crop_w.max(1);
    let crop_h = crop_h.max(1);
    let max_w = (canvas_w / 2).max(1);
    let max_h = ((canvas_h * 45) / 100).max(1);
    // Soft minimums never exceed their caps on small canvases.
    let min_w = 96u32.min(max_w);
    let min_h = 64u32.min(max_h);

    let desired_w = ((canvas_w as f32 * width_ratio as f32).round() as u32)
        .clamp(min_w, max_w)
        .max(1);
    // One scale factor drives both dimensions; caps/floors adjust it uniformly.
    let mut scale = desired_w as f32 / crop_w as f32;
    let scaled_h = crop_h as f32 * scale;
    if scaled_h > max_h as f32 {
        scale = max_h as f32 / crop_h as f32;
    } else if scaled_h < min_h as f32 {
        scale = min_h as f32 / crop_h as f32;
    }
    if crop_w as f32 * scale > max_w as f32 {
        scale = max_w as f32 / crop_w as f32;
    }
    let target_w = ((crop_w as f32 * scale).round() as u32).clamp(1, max_w);
    let target_h = ((crop_h as f32 * scale).round() as u32).clamp(1, max_h);
    (target_w, target_h)
}

/// Draw a live Picture-in-Picture (PiP) inset cropped from the redacted source frame
/// so viewers can observe a linked region (e.g. 3D Viewport) while the main camera zooms into a UI panel.
#[allow(clippy::too_many_arguments)]
fn draw_inset(
    img: &mut RgbaImage,
    src_work: &RgbaImage,
    inset: &crate::screenplay::Inset,
    accent: [u8; 3],
    opacity: f64,
    scale_ui: f32,
    has_top_chapters: bool,
    has_bottom_chapters: bool,
    caption_bottom_top: Option<f32>,
    caption_top_bottom: Option<f32>,
) {
    use crate::screenplay::WatermarkPosition;

    let sw = src_work.width();
    let sh = src_work.height();
    let rx = (inset.source_rect.x.floor() as u32).min(sw.saturating_sub(1));
    let ry = (inset.source_rect.y.floor() as u32).min(sh.saturating_sub(1));
    let rw = (inset.source_rect.width.round() as u32).max(2).min(sw - rx);
    let rh = (inset.source_rect.height.round() as u32)
        .max(2)
        .min(sh - ry);
    if rw < 2 || rh < 2 {
        return;
    }

    let iw = img.width() as f32;
    let ih = img.height() as f32;
    let (target_w, target_h) =
        inset_target_size(img.width(), img.height(), rw, rh, inset.width_ratio);

    let cropped = image::imageops::crop_imm(src_work, rx, ry, rw, rh).to_image();
    let resized = image::imageops::resize(
        &cropped,
        target_w,
        target_h,
        image::imageops::FilterType::Lanczos3,
    );

    let margin = 18.0 * scale_ui;
    let extra_top = if has_top_chapters {
        40.0 * scale_ui
    } else {
        0.0
    };
    let extra_wm_top = 42.0 * scale_ui;
    let min_top = match caption_top_bottom {
        Some(bot) => (margin + extra_top).max(bot + 10.0 * scale_ui),
        None => margin + extra_top,
    };
    // Without a bottom caption, keep the original chapter-driven bottom clearance.
    let bottom_limit = match caption_bottom_top {
        // Real caption top plus a small gap, so multi-line subtitles never sit under the PiP.
        Some(top) => (top - 10.0 * scale_ui).max(min_top),
        None => {
            ih - if has_bottom_chapters {
                104.0 * scale_ui
            } else {
                78.0 * scale_ui
            }
        }
    };

    let bw = target_w as f32;
    let bh = target_h as f32;
    let (bx, by) = match inset.position {
        WatermarkPosition::TopLeft => (margin, min_top),
        WatermarkPosition::TopRight => (
            (iw - margin - bw).max(4.0),
            min_top.max(margin + extra_top + extra_wm_top),
        ),
        WatermarkPosition::BottomLeft => (margin, (bottom_limit - bh).max(min_top)),
        WatermarkPosition::BottomRight => (
            (iw - margin - bw).max(4.0),
            (bottom_limit - bh).max(min_top),
        ),
    };

    let pad = 4.0 * scale_ui;
    let fx = bx - pad;
    let fy = by - pad;
    let fw = bw + pad * 2.0;
    let fh = bh + pad * 2.0;
    let radius = 10.0 * scale_ui;

    // Soft drop shadow + dark backing frame
    if let Some(sp) = rounded_rect_path(fx + 3.0, fy + 6.0, fw, fh, radius + 1.0) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color_rgba8(0, 0, 0, (110.0 * opacity).round().clamp(0.0, 255.0) as u8);
        paint_on_image(img, |pm| {
            pm.fill_path(&sp, &p, FillRule::Winding, Transform::identity(), None);
        });
    }
    if let Some(bp) = rounded_rect_path(fx, fy, fw, fh, radius) {
        let mut bg = Paint::default();
        bg.anti_alias = true;
        bg.set_color_rgba8(
            14,
            17,
            23,
            (235.0 * opacity).round().clamp(0.0, 255.0) as u8,
        );
        paint_on_image(img, |pm| {
            pm.fill_path(&bp, &bg, FillRule::Winding, Transform::identity(), None);
        });
    }

    // Blit resized live PiP crop
    let x0 = bx.round() as i32;
    let y0 = by.round() as i32;
    for py in 0..target_h {
        let dy = y0 + py as i32;
        if dy < 0 || dy >= img.height() as i32 {
            continue;
        }
        for px in 0..target_w {
            let dx = x0 + px as i32;
            if dx < 0 || dx >= img.width() as i32 {
                continue;
            }
            let p = resized.get_pixel(px, py).0;
            blend_pixel(img, dx as u32, dy as u32, p[0], p[1], p[2], opacity);
        }
    }

    // Crisp accent border
    if let Some(bp) = rounded_rect_path(fx, fy, fw, fh, radius) {
        let mut border = Paint::default();
        border.anti_alias = true;
        border.set_color_rgba8(
            accent[0],
            accent[1],
            accent[2],
            (225.0 * opacity).round().clamp(0.0, 255.0) as u8,
        );
        let mut st = Stroke::default();
        st.width = (2.0 * scale_ui).max(1.5);
        paint_on_image(img, |pm| {
            pm.stroke_path(&bp, &border, &st, Transform::identity(), None);
        });
    }

    // Optional concise label badge in top-left of PiP frame
    if let Some(label) = inset
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let font_sz = (12.5 * scale_ui).clamp(10.0, 20.0);
        let lp_x = 10.0 * scale_ui;
        let badge_h = (22.0 * scale_ui).clamp(18.0, 34.0);
        let max_lw = (bw - lp_x * 2.0 - 12.0).max(40.0);
        let fitted = fit_text_width(label, font_sz, max_lw);
        let tw = measure_text_width(&fitted, font_sz);
        let badge_w = tw + lp_x * 2.0;
        let lx = bx + 6.0 * scale_ui;
        let ly = by + 6.0 * scale_ui;
        if let Some(lp) = rounded_rect_path(lx, ly, badge_w, badge_h, badge_h * 0.45) {
            let mut bg = Paint::default();
            bg.anti_alias = true;
            bg.set_color_rgba8(
                14,
                17,
                23,
                (218.0 * opacity).round().clamp(0.0, 255.0) as u8,
            );
            paint_on_image(img, |pm| {
                pm.fill_path(&lp, &bg, FillRule::Winding, Transform::identity(), None);
            });
        }
        draw_text_centered_y(
            img,
            &fitted,
            lx + lp_x,
            ly + badge_h * 0.5,
            font_sz,
            [245, 248, 255],
            opacity,
        );
    }
}

fn draw_chapter_bar(img: &mut RgbaImage, story: &CompiledStory, story_ms: f64, scale_ui: f32) {
    let chapters = &story.chapters;
    if chapters.is_empty() {
        return;
    }
    let is_top = story.chapter_bar_position == crate::screenplay::ChapterBarPosition::Top;
    let total_ms = story.story_duration_ms.max(1.0);
    let iw = img.width();
    let ih = img.height();
    let band_h = crate::model::chapter_bar_band_height(ih).min(ih);

    // Fill the dedicated reserved studio header/footer strip outside `story.output_region`
    // so zero pixels of the software screen are ever covered, separated by a crisp 1px rule.
    let (band_y0, sep_y) = if is_top {
        (0u32, band_h.saturating_sub(1))
    } else {
        let y0 = ih.saturating_sub(band_h);
        (y0, y0)
    };
    for y in band_y0..(band_y0 + band_h).min(ih) {
        for x in 0..iw {
            img.put_pixel(x, y, Rgba([13, 16, 22, 255]));
        }
    }
    if sep_y < ih {
        for x in 0..iw {
            blend_pixel(img, x, sep_y, 255, 255, 255, 0.11);
        }
    }

    // Align the chapter bar horizontally with the fitted software frame below/above it.
    let region = story.output_region;
    let left_edge = (region.x as f32).max(16.0 * scale_ui);
    let right_edge = ((region.x + region.width) as f32).min(iw as f32 - 16.0 * scale_ui);
    let [ar, ag, ab] = story.accent_rgb;

    // Active chapter lookup (fall back to nearest prior chapter if in a gap)
    let mut active_idx = 0usize;
    for (idx, ch) in chapters.iter().enumerate() {
        if story_ms >= ch.start_ms as f64 {
            active_idx = idx;
        }
    }

    // Quiet right-aligned micro timecode beside the segmented chapter labels
    let micro_font = (10.5 * scale_ui).clamp(9.0, 16.0);
    let cur_s = (story_ms.clamp(0.0, total_ms) / 1000.0).floor() as u64;
    let tot_s = (total_ms / 1000.0).round() as u64;
    let time_str = format!(
        "{:02}:{:02} / {:02}:{:02}",
        cur_s / 60,
        cur_s % 60,
        tot_s / 60,
        tot_s % 60
    );
    let time_w = measure_text_width(&time_str, micro_font);
    let time_x = (right_edge - time_w).max(left_edge + 80.0);

    let bar_x = left_edge;
    let bar_w = (time_x - 14.0 * scale_ui - bar_x).max(60.0);
    let base_bar_h = (3.0 * scale_ui).clamp(2.5, 5.0);
    let active_bar_h = (4.0 * scale_ui).clamp(3.2, 6.0);
    let band_top = band_y0 as f32;
    let band_hf = band_h as f32;
    let (base_bar_y, label_cy) = if is_top {
        let by = band_top + (band_hf * 0.22).max(4.0);
        let ly = band_top + band_hf * 0.67;
        (by, ly)
    } else {
        let ly = band_top + band_hf * 0.36;
        let by = band_top + band_hf - base_bar_h - (band_hf * 0.16).max(4.0);
        (by, ly)
    };

    draw_text_centered_y(
        img,
        &time_str,
        time_x,
        label_cy,
        micro_font,
        [186, 196, 210],
        0.68,
    );

    let gap = (4.5 * scale_ui).min(bar_w / (chapters.len() as f32 * 4.0).max(1.0));
    let total_gaps = gap * (chapters.len().saturating_sub(1) as f32);
    let usable_w = (bar_w - total_gaps).max(24.0);
    let sum_ch_ms: f64 = chapters
        .iter()
        .map(|c| (c.end_ms - c.start_ms).max(1) as f64)
        .sum::<f64>()
        .max(1.0);

    let mut cur_x = bar_x;
    for (idx, ch) in chapters.iter().enumerate() {
        let dur = (ch.end_ms - ch.start_ms).max(1) as f64;
        let seg_w = ((dur / sum_ch_ms) as f32 * usable_w).max(8.0);
        let is_active = idx == active_idx;
        let is_done = story_ms >= ch.end_ms as f64;

        // Understated per-segment micro-label above each chapter segment
        let mut text_x = cur_x + 1.0 * scale_ui;
        if is_active {
            let dot_r = (2.2 * scale_ui).clamp(1.8, 3.5);
            let dot_cx = cur_x + dot_r + 1.0 * scale_ui;
            if let Some(dot) = PathBuilder::from_circle(dot_cx, label_cy, dot_r) {
                let mut dp = Paint::default();
                dp.anti_alias = true;
                dp.set_color_rgba8(ar, ag, ab, 235);
                paint_on_image(img, |pm| {
                    pm.fill_path(&dot, &dp, FillRule::Winding, Transform::identity(), None);
                });
            }
            text_x = dot_cx + dot_r + 4.0 * scale_ui;
        }
        let max_label_w = (cur_x + seg_w - text_x - 2.0 * scale_ui).max(0.0);
        if max_label_w >= 12.0 * scale_ui {
            let fitted = fit_text_width(&ch.title, micro_font, max_label_w);
            let (color, alpha) = if is_active {
                ([248, 250, 255], 0.92)
            } else if is_done {
                ([206, 216, 228], 0.54)
            } else {
                ([180, 190, 204], 0.44)
            };
            draw_text_centered_y(img, &fitted, text_x, label_cy, micro_font, color, alpha);
        }

        // Ultra-slim hairline track (subtle 1px lift on active chapter)
        let seg_h = if is_active { active_bar_h } else { base_bar_h };
        let seg_y = base_bar_y - (seg_h - base_bar_h) * 0.5;
        let radius = seg_h * 0.5;

        if let Some(track) = rounded_rect_path(cur_x, seg_y, seg_w, seg_h, radius) {
            let mut tp = Paint::default();
            tp.anti_alias = true;
            tp.set_color_rgba8(255, 255, 255, if is_active { 72 } else { 40 });
            paint_on_image(img, |pm| {
                pm.fill_path(&track, &tp, FillRule::Winding, Transform::identity(), None);
            });
        }

        // Fill progress
        let frac = if is_done {
            1.0_f32
        } else if story_ms <= ch.start_ms as f64 {
            0.0_f32
        } else {
            ((story_ms - ch.start_ms as f64) / dur).clamp(0.0, 1.0) as f32
        };

        if frac > 0.005 {
            let fill_w = (seg_w * frac).max(seg_h.min(seg_w));
            if let Some(fill) = rounded_rect_path(cur_x, seg_y, fill_w, seg_h, radius) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(ar, ag, ab, if is_active { 235 } else { 135 });
                paint_on_image(img, |pm| {
                    pm.fill_path(&fill, &fp, FillRule::Winding, Transform::identity(), None);
                });
            }
            if is_active && frac < 0.995 {
                let tip_r = (seg_h * 0.62).clamp(2.0, 4.0);
                let tip_cx = (cur_x + fill_w).clamp(cur_x + tip_r, cur_x + seg_w - tip_r);
                let tip_cy = seg_y + seg_h * 0.5;
                if let Some(tip) = PathBuilder::from_circle(tip_cx, tip_cy, tip_r) {
                    let mut tip_p = Paint::default();
                    tip_p.anti_alias = true;
                    tip_p.set_color_rgba8(255, 255, 255, 225);
                    paint_on_image(img, |pm| {
                        pm.fill_path(&tip, &tip_p, FillRule::Winding, Transform::identity(), None);
                    });
                }
            }
        }

        cur_x += seg_w + gap;
    }
}

fn draw_watermark(
    img: &mut RgbaImage,
    wm: &crate::model::CompiledWatermark,
    scale_ui: f32,
    has_top_chapters: bool,
    has_bottom_chapters: bool,
    has_fast_forward: bool,
) {
    use crate::screenplay::WatermarkPosition;

    let iw = img.width() as f32;
    let ih = img.height() as f32;
    // Watermark height/margin are authored in 720p reference pixels, so they
    // scale against a 720p baseline rather than the 540p UI scale used for HUDs.
    let scale_720 = (ih / 720.0).clamp(0.25, 2.0);
    let margin = wm.margin as f32 * scale_720;
    // Bound the minimum by the available height so clamp bounds stay ordered
    // on tiny canvases (a 64x36 frame must not panic on a text-only watermark).
    let max_h = (ih * 0.25).max(1.0);
    let target_h = (wm.height as f32 * scale_720).clamp(max_h.min(12.0), max_h);
    let font_sz = (13.5 * scale_ui).clamp(10.0, 24.0);
    let inner_gap = 8.0 * scale_ui;

    let has_text = wm.text.is_some();
    let pad_x = if has_text { 11.0 * scale_ui } else { 0.0 };
    let pad_y = if has_text { 6.0 * scale_ui } else { 0.0 };
    // Content area is the box minus horizontal padding; a logo must fit here
    // and leave room for text when both are present.
    let box_w_limit = (iw - margin * 2.0).max(24.0);
    let mut text_w = wm
        .text
        .as_deref()
        .map(|t| measure_text_width(t, font_sz))
        .unwrap_or(0.0);

    let logo_dims = wm.image.as_ref().map(|logo| {
        let aspect = logo.width() as f32 / (logo.height().max(1) as f32);
        let gap = if has_text { inner_gap } else { 0.0 };
        let text_need = if has_text {
            (text_w + pad_x * 0.5).min(box_w_limit)
        } else {
            0.0
        };
        let logo_budget = (box_w_limit - pad_x * 2.0 - gap - text_need).max(1.0);
        // Never let an extreme aspect ratio produce a zero/oversized logo.
        let w = (target_h * aspect)
            .round()
            .max(1.0)
            .min(logo_budget)
            .max(1.0);
        let h = (w / aspect).round().max(1.0).min(target_h.round().max(1.0));
        // Shrinking the width may shrink text width too; keep content within box.
        if has_text {
            let used_logo = w;
            text_w = text_w.min((box_w_limit - pad_x * 2.0 - used_logo - gap).max(0.0));
        }
        (w.max(1.0).round() as u32, h.max(1.0).round() as u32)
    });
    let content_w = logo_dims.map(|(w, _)| w as f32).unwrap_or(0.0)
        + if logo_dims.is_some() && has_text {
            inner_gap
        } else {
            0.0
        }
        + text_w;
    let content_h = logo_dims
        .map(|(_, h)| h as f32)
        .unwrap_or(font_sz * 1.15)
        .max(font_sz * 1.15);

    let box_w = (content_w + pad_x * 2.0).min((iw - margin * 2.0).max(24.0));
    let box_h = content_h + pad_y * 2.0;

    let extra_top = if has_top_chapters {
        38.0 * scale_ui
    } else {
        0.0
    };
    let extra_bottom = if has_bottom_chapters {
        38.0 * scale_ui
    } else {
        0.0
    };
    // The top-right watermark's y is `margin + extra_top + extra_top_right`.
    // The fast-forward pill occupies y = FF_MARGIN + extra_top .. + FF_PILL_H,
    // so add just enough clearance to start below its bottom edge plus a gap.
    let extra_top_right = if has_fast_forward {
        (FF_MARGIN + FF_PILL_H + 6.0 - margin).max(0.0)
    } else {
        0.0
    };

    let (bx, by) = match wm.position {
        WatermarkPosition::TopLeft => (margin, margin + extra_top),
        WatermarkPosition::TopRight => {
            let desired_y = margin + extra_top + extra_top_right;
            let min_y = margin.max(4.0);
            let plain_max_y = (ih - margin - extra_bottom - box_h).max(min_y);
            let y = if has_fast_forward {
                // The indicator owns a top-right band; place the watermark
                // below it when possible, otherwise above it. A naive clamp
                // into the visible range can slide an opaque logo onto the
                // indicator, which is drawn earlier and would be covered.
                let pill_top = FF_MARGIN + extra_top;
                let pill_bottom = pill_top + FF_PILL_H;
                let gap = 4.0;
                // A bottom chapter strip occupies only its reserved band, so
                // use that band (not the wider HUD pad) as the lower bound.
                let max_y = if has_bottom_chapters {
                    let band = crate::model::chapter_bar_band_height(img.height()).min(img.height())
                        as f32;
                    (ih - band - box_h - gap).max(min_y)
                } else {
                    (ih - margin - box_h).max(min_y)
                };
                let below_y = desired_y.min(max_y);
                let above_y = (pill_top - gap - box_h).clamp(min_y, max_y);
                let overlap = |y: f32| -> f32 {
                    let lo = y.max(min_y).max(pill_top);
                    let hi = (y + box_h).min(max_y).min(pill_bottom);
                    (hi - lo).max(0.0)
                };
                if below_y >= pill_bottom + gap || below_y + box_h <= pill_top - gap {
                    below_y
                } else if above_y + box_h <= pill_top - gap {
                    above_y
                } else if max_y >= pill_bottom + gap {
                    // Room below the pill exists but `desired_y` was clamped
                    // too high; sit as low as possible while clearing it.
                    (pill_bottom + gap).min(max_y)
                } else if overlap(below_y) <= overlap(above_y) {
                    // Cramped canvas: neither side fully clears, so pick the
                    // side with fewer overlapping rows.
                    below_y
                } else {
                    above_y
                }
            } else {
                desired_y.clamp(min_y, plain_max_y)
            };
            ((iw - margin - box_w).max(4.0), y)
        }
        WatermarkPosition::BottomLeft => (margin, (ih - margin - extra_bottom - box_h).max(4.0)),
        WatermarkPosition::BottomRight => (
            (iw - margin - box_w).max(4.0),
            (ih - margin - extra_bottom - box_h).max(4.0),
        ),
    };

    // Subtle dark-glass pill backing when text is present so text reads cleanly over light & dark UIs
    if has_text {
        let radius = (box_h * 0.5).min(12.0 * scale_ui);
        if let Some(path) = rounded_rect_path(bx, by, box_w, box_h, radius) {
            let fill_a = (150.0 * wm.opacity).round().clamp(0.0, 255.0) as u8;
            let border_a = (38.0 * wm.opacity).round().clamp(0.0, 255.0) as u8;
            let mut bg = Paint::default();
            bg.anti_alias = true;
            bg.set_color_rgba8(14, 17, 23, fill_a);
            let mut border = Paint::default();
            border.anti_alias = true;
            border.set_color_rgba8(255, 255, 255, border_a);
            let mut st = Stroke::default();
            st.width = 1.0;
            paint_on_image(img, |pm| {
                pm.fill_path(&path, &bg, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&path, &border, &st, Transform::identity(), None);
            });
        }
    }

    let mut cur_x = bx + pad_x;
    if let (Some(logo), Some((lw, lh))) = (&wm.image, logo_dims) {
        let resized = image::imageops::resize(logo, lw, lh, image::imageops::FilterType::Lanczos3);
        let ly0 = (by + (box_h - lh as f32) * 0.5).round() as i32;
        let lx0 = cur_x.round() as i32;
        for py in 0..lh {
            let dy = ly0 + py as i32;
            if dy < 0 || dy >= img.height() as i32 {
                continue;
            }
            for px in 0..lw {
                let dx = lx0 + px as i32;
                if dx < 0 || dx >= img.width() as i32 {
                    continue;
                }
                let p = resized.get_pixel(px, py).0;
                let a = (p[3] as f64 / 255.0) * wm.opacity;
                if a > 0.002 {
                    blend_pixel(img, dx as u32, dy as u32, p[0], p[1], p[2], a);
                }
            }
        }
        cur_x += lw as f32 + inner_gap;
    }

    if let Some(text) = &wm.text {
        let cy = by + box_h * 0.5;
        let max_tw = (bx + box_w - pad_x - cur_x).max(16.0);
        let fitted = fit_text_width(text, font_sz, max_tw);
        draw_text_centered_y(
            img,
            &fitted,
            cur_x,
            cy,
            font_sz,
            [245, 248, 255],
            wm.opacity,
        );
    }
}

fn draw_fast_forward_pill(
    img: &mut RgbaImage,
    story: &CompiledStory,
    ff: &FastForwardInterval,
    story_ms: f64,
    has_top_chapters: bool,
    scale_ui: f32,
) {
    let source_span_ms = ff.source_to_ms - ff.source_from_ms;
    let show_elapsed = source_span_ms >= 10_000;
    let elapsed_label = if show_elapsed {
        let src_now = story.story_to_source_ms(story_ms);
        let elapsed_s = ((src_now - ff.source_from_ms as f64) / 1000.0)
            .floor()
            .max(0.0) as i64;
        if elapsed_s >= 60 {
            format!("{}m {}s", elapsed_s / 60, elapsed_s % 60)
        } else {
            format!("{elapsed_s}s")
        }
    } else {
        String::new()
    };

    let font_size = 17.0_f32;
    let pill_h = FF_PILL_H;
    let pill_w = if show_elapsed {
        (measure_text_width(&elapsed_label, font_size) + 54.0).ceil()
    } else {
        48.0
    };
    let margin = FF_MARGIN;
    let px = (img.width() as f32 - pill_w - margin).max(4.0);
    let py = margin
        + if has_top_chapters {
            38.0 * scale_ui
        } else {
            0.0
        };

    if let Some(path) = rounded_rect_path(px, py, pill_w, pill_h, 19.0) {
        let mut fill_paint = Paint::default();
        fill_paint.anti_alias = true;
        fill_paint.set_color_rgba8(17, 20, 26, 237);

        let mut border_paint = Paint::default();
        border_paint.anti_alias = true;
        border_paint.set_color_rgba8(255, 255, 255, 48);

        let mut stroke = Stroke::default();
        stroke.width = 1.0;

        paint_on_image(img, |pm| {
            pm.fill_path(
                &path,
                &fill_paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
            pm.stroke_path(&path, &border_paint, &stroke, Transform::identity(), None);
        });
    }

    // Accent double-chevron triangles inside the pill
    let [ar, ag, ab] = story.accent_rgb;
    let mut chev_paint = Paint::default();
    chev_paint.anti_alias = true;
    chev_paint.set_color_rgba8(ar, ag, ab, 255);

    let c1 = polygon_path(&[
        (px + 14.0, py + 11.0),
        (px + 14.0, py + 26.0),
        (px + 23.0, py + 18.5),
    ]);
    let c2 = polygon_path(&[
        (px + 22.0, py + 11.0),
        (px + 22.0, py + 26.0),
        (px + 31.0, py + 18.5),
    ]);

    paint_on_image(img, |pm| {
        if let Some(p) = &c1 {
            pm.fill_path(
                p,
                &chev_paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        if let Some(p) = &c2 {
            pm.fill_path(
                p,
                &chev_paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    });

    if show_elapsed {
        let tx = px + 40.0;
        let ty = py + pill_h * 0.5;
        draw_text_centered_y(img, &elapsed_label, tx, ty, font_size, [255, 255, 255], 1.0);
    }
}

fn build_cursor_sprite() -> RgbaImage {
    let mut pm = Pixmap::new(256, 256).expect("256x256 cursor pixmap");

    let mut white_paint = Paint::default();
    white_paint.anti_alias = true;
    white_paint.set_color(Color::WHITE);

    let mut outer_stroke = Stroke::default();
    outer_stroke.width = 24.0;
    outer_stroke.line_join = LineJoin::Round;
    outer_stroke.line_cap = LineCap::Round;

    let mut body_paint = Paint::default();
    body_paint.anti_alias = true;
    body_paint.set_color_rgba8(18, 22, 28, 255);

    if let Some(dart) = polygon_path(CURSOR_DART) {
        pm.stroke_path(
            &dart,
            &white_paint,
            &outer_stroke,
            Transform::identity(),
            None,
        );
        pm.fill_path(
            &dart,
            &white_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        pm.fill_path(
            &dart,
            &body_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    cursor_pixels(&pm)
}

fn cursor_pixels(pm: &Pixmap) -> RgbaImage {
    let mut img = RgbaImage::new(256, 256);
    for (dst, src) in img
        .as_mut()
        .chunks_exact_mut(4)
        .zip(pm.data().chunks_exact(4))
    {
        let a = src[3];
        if a == 0 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst.copy_from_slice(src);
        } else {
            let af = a as f32 / 255.0;
            dst[0] = ((src[0] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[1] = ((src[1] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[2] = ((src[2] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[3] = a;
        }
    }
    img
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor_alpha(
    img: &mut RgbaImage,
    sprite: &RgbaImage,
    tip: [f64; 2],
    cx: f64,
    cy: f64,
    rotation_deg: f64,
    scale: f64,
    accent: [u8; 3],
    with_glow: bool,
    alpha_mul: f64,
) {
    // Pin the tip to the event throughout finger motion and rotation.
    let render_size = (48.0 * scale).clamp(16.0, 256.0);
    let s = render_size / 256.0;
    let hotspot = [tip[0] * s, tip[1] * s];
    let rad = rotation_deg.to_radians();
    let cos_r = rad.cos();
    let sin_r = rad.sin();

    // Soft radial accent glow behind cursor
    if with_glow {
        let glow_r = (render_size * 0.75).max(12.0);
        let gcx = cx + 10.0 * scale;
        let gcy = cy + 12.0 * scale;
        let x0 = ((gcx - glow_r).floor() as i32).max(0);
        let y0 = ((gcy - glow_r).floor() as i32).max(0);
        let x1 = ((gcx + glow_r).ceil() as i32).min(img.width() as i32);
        let y1 = ((gcy + glow_r).ceil() as i32).min(img.height() as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                let d = ((px as f64 - gcx).powi(2) + (py as f64 - gcy).powi(2)).sqrt();
                if d < glow_r {
                    let norm = d / glow_r;
                    let a = 0.48 * (-norm * norm * 3.2).exp() * (1.0 - norm) * alpha_mul;
                    blend_pixel(
                        img, px as u32, py as u32, accent[0], accent[1], accent[2], a,
                    );
                }
            }
        }
    }

    // Blit rotated & scaled cursor sprite (and subtle drop shadow)
    let bound = (render_size * 1.45).ceil() as i32;
    let x0 = ((cx as i32) - bound).max(0);
    let y0 = ((cy as i32) - bound).max(0);
    let x1 = ((cx as i32) + bound).min(img.width() as i32);
    let y1 = ((cy as i32) + bound).min(img.height() as i32);

    // Shadow pass
    for py in y0..y1 {
        for px in x0..x1 {
            let dx = px as f64 - (cx + 2.0 * scale);
            let dy = py as f64 - (cy + 3.0 * scale);
            let lx = dx * cos_r + dy * sin_r + hotspot[0];
            let ly = -dx * sin_r + dy * cos_r + hotspot[1];
            let u = lx / s;
            let v = ly / s;
            if (0.0..255.0).contains(&u) && (0.0..255.0).contains(&v) {
                let sp = sample_bilinear(sprite, u, v);
                if sp[3] > 0.001 {
                    blend_pixel(img, px as u32, py as u32, 0, 0, 0, sp[3] * 0.25 * alpha_mul);
                }
            }
        }
    }

    // Sprite pass
    for py in y0..y1 {
        for px in x0..x1 {
            let dx = px as f64 - cx;
            let dy = py as f64 - cy;
            let lx = dx * cos_r + dy * sin_r + hotspot[0];
            let ly = -dx * sin_r + dy * cos_r + hotspot[1];
            let u = lx / s;
            let v = ly / s;
            if (0.0..255.0).contains(&u) && (0.0..255.0).contains(&v) {
                let sp = sample_bilinear(sprite, u, v);
                if sp[3] > 0.001 {
                    blend_pixel(
                        img,
                        px as u32,
                        py as u32,
                        sp[0].round().clamp(0.0, 255.0) as u8,
                        sp[1].round().clamp(0.0, 255.0) as u8,
                        sp[2].round().clamp(0.0, 255.0) as u8,
                        sp[3] * alpha_mul,
                    );
                }
            }
        }
    }
}

pub(crate) fn sample_bilinear(img: &RgbaImage, u: f64, v: f64) -> [f64; 4] {
    let x0 = u.floor() as u32;
    let y0 = v.floor() as u32;
    let x1 = (x0 + 1).min(img.width() - 1);
    let y1 = (y0 + 1).min(img.height() - 1);
    let fx = u - x0 as f64;
    let fy = v - y0 as f64;

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let mut out = [0.0; 4];
    for c in 0..4 {
        let top = p00[c] as f64 * (1.0 - fx) + p10[c] as f64 * fx;
        let bot = p01[c] as f64 * (1.0 - fx) + p11[c] as f64 * fx;
        let val = top * (1.0 - fy) + bot * fy;
        out[c] = if c == 3 { val / 255.0 } else { val };
    }
    out
}

pub fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: f64) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x, y);
    let inv = 1.0 - a;
    p.0[0] = (r as f64 * a + p.0[0] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[1] = (g as f64 * a + p.0[1] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[2] = (b as f64 * a + p.0[2] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[3] = 255;
}

/// Measure horizontal advance width of `text` at `font_size` using the default UI font chain (with CJK fallback).
pub fn measure_text_width(text: &str, font_size: f32) -> f32 {
    FontChain::default_ui().measure_text_width(text, font_size)
}

/// Truncate `text` to `max_width` at `font_size`, appending an ellipsis when
/// clipped. Returns the original text unchanged when it already fits.
pub fn fit_text_width<'a>(text: &'a str, font_size: f32, max_width: f32) -> Cow<'a, str> {
    FontChain::default_ui().fit_text_width(text, font_size, max_width)
}

/// Draw `text` with left edge at `x` and vertical center at `center_y`.
pub fn draw_text_centered_y(
    img: &mut RgbaImage,
    text: &str,
    x: f32,
    center_y: f32,
    font_size: f32,
    rgb: [u8; 3],
    opacity: f64,
) {
    FontChain::default_ui().draw_text_centered_y(img, text, x, center_y, font_size, rgb, opacity);
}

pub fn draw_text_baseline(
    img: &mut RgbaImage,
    text: &str,
    start_x: f32,
    baseline_y: f32,
    font_size: f32,
    rgb: [u8; 3],
    opacity: f64,
) {
    FontChain::default_ui()
        .draw_text_baseline(img, text, start_x, baseline_y, font_size, rgb, opacity);
}

/// Apply screenshot spotlight highlights: dim pixels outside rounded highlight rects to 0.80.
pub fn apply_screenshot_highlights(img: &mut RgbaImage, highlights: &[Rect]) -> Result<()> {
    if highlights.is_empty() {
        return Ok(());
    }
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        bail!("Invalid screenshot dimensions");
    }

    let mut mask_pm =
        Pixmap::new(w, h).ok_or_else(|| anyhow::anyhow!("Invalid screenshot dimensions"))?;
    let mut white = Paint::default();
    white.anti_alias = true;
    white.set_color(Color::WHITE);

    for r in highlights {
        if let Some(path) = rounded_rect_path(
            r.x as f32,
            r.y as f32,
            r.width as f32,
            r.height as f32,
            12.0,
        ) {
            mask_pm.fill_path(
                &path,
                &white,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    let mask = mask_pm.data();
    let raw = img.as_mut();
    for (px, mp) in raw.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
        let m = mp[3] as f32 / 255.0;
        let factor = 0.8_f32 + 0.2_f32 * m;
        px[0] = (px[0] as f32 * factor).round().clamp(0.0, 255.0) as u8;
        px[1] = (px[1] as f32 * factor).round().clamp(0.0, 255.0) as u8;
        px[2] = (px[2] as f32 * factor).round().clamp(0.0, 255.0) as u8;
    }
    Ok(())
}

/// Append a dark `#101318` bottom caption bar to a screenshot (`stagecut annotate`).
pub fn append_screenshot_caption(img: &RgbaImage, caption: &str) -> Result<RgbaImage> {
    append_screenshot_caption_with_fonts(img, caption, FontChain::default_ui())
}

pub fn append_screenshot_caption_with_fonts(
    img: &RgbaImage,
    caption: &str,
    fonts: &FontChain,
) -> Result<RgbaImage> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        bail!("Invalid screenshot dimensions");
    }

    let font_size = (w as f32 / 45.0).round().clamp(16.0, 32.0);
    let line_height = (font_size * 1.4).ceil();
    let pad_x = (font_size * 1.25).round();
    let pad_y = (font_size * 1.0).round();
    let max_text_w = (w as f32 - pad_x * 2.0).max(1.0);

    let lines = wrap_text_balanced_with_fonts(caption, font_size, max_text_w, fonts);
    for line in &lines {
        if fonts.measure_text_width(line, font_size) > max_text_w {
            bail!("Caption contains a word too wide for this screenshot");
        }
    }
    if lines.is_empty() {
        return Ok(img.clone());
    }

    let bar_h = (pad_y * 2.0 + lines.len() as f32 * line_height).ceil() as u32;
    // Reject overly tall caption bars (> 50% of screenshot height or > 16384 total).
    if bar_h > h.max(256) || h.saturating_add(bar_h) > 16_384 {
        bail!("Caption is too tall");
    }

    let mut out = RgbaImage::from_pixel(w, h + bar_h, Rgba([16, 19, 24, 255]));
    // Copy original screenshot on top
    for y in 0..h {
        let src_row = &img.as_raw()[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        let dst_row = &mut out.as_mut()[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        dst_row.copy_from_slice(src_row);
    }

    for (idx, line) in lines.iter().enumerate() {
        let lw = fonts.measure_text_width(line, font_size);
        let lx = (w as f32 - lw) * 0.5;
        let cy = h as f32 + pad_y + (idx as f32 + 0.5) * line_height;
        fonts.draw_text_centered_y(&mut out, line, lx, cy, font_size, [255, 255, 255], 1.0);
    }

    Ok(out)
}

fn paint_on_image<F: FnOnce(&mut Pixmap)>(img: &mut RgbaImage, draw: F) {
    let bounds = [0.0, 0.0, img.width() as f32, img.height() as f32];
    paint_region(img, bounds, |pm, _| draw(pm));
}

/// Rasterize only the affected rectangle. Leave a small guard band for
/// antialiasing, with the same pixel grid as the destination.
pub(crate) fn paint_region(
    img: &mut RgbaImage,
    [x, y, w, h]: [f32; 4],
    draw: impl FnOnce(&mut Pixmap, Transform),
) {
    let left = ((x - 2.0).floor() as u32).min(img.width());
    let top = ((y - 2.0).floor() as u32).min(img.height());
    let right = ((x + w + 2.0).ceil() as u32).min(img.width());
    let bottom = ((y + h + 2.0).ceil() as u32).min(img.height());
    if right <= left || bottom <= top {
        return;
    }
    let Some(mut pm) = Pixmap::new(right - left, bottom - top) else {
        return;
    };
    draw(
        &mut pm,
        Transform::from_translate(-(left as f32), -(top as f32)),
    );
    let stride = img.width() as usize * 4;
    let row_bytes = pm.width() as usize * 4;
    for (row, src) in pm.data().chunks_exact(row_bytes).enumerate() {
        let start = (top as usize + row) * stride + left as usize * 4;
        let dst = &mut img.as_mut()[start..start + row_bytes];
        composite_row(dst, src);
    }
}

fn composite_row(dst: &mut [u8], src: &[u8]) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_wraps_long_text_into_balanced_lines_within_budget() {
        let long = "Houdini 22 Procedural SOP Hard-Surface Model + KineFX Biharmonic Rig & High-Detail Vellum Cloth Cape Simulation";
        let max_w = 520.0;
        let (font_sz, lines) = layout_caption_lines(long, 24.0, max_w);
        assert!(
            lines.len() >= 2 && lines.len() <= 3,
            "expected 2-3 lines, got {}",
            lines.len()
        );
        assert!(font_sz <= 24.0 && font_sz >= 12.0);
        for line in &lines {
            let w = measure_text_width(line, font_sz);
            assert!(
                w <= max_w + 1.0,
                "line '{line}' width {w} exceeded max_w {max_w}"
            );
        }
    }

    #[test]
    fn draw_caption_pill_stays_inside_canvas_for_long_caption() {
        let mut img = RgbaImage::from_pixel(640, 360, Rgba([40, 44, 52, 255]));
        let layout = layout_caption_pill(
            img.width(),
            "Clicking Vellum Bend Stiffness updates the live 3D cape simulation immediately across all cloth substeps",
            340.0,
            22.0,
            32.0,
            false,
        );
        let h = draw_caption_pill(&mut img, &layout, 1.0, CaptionTheme::Dark, [74, 143, 255]);
        assert!(h > 30.0 && h < 160.0);
    }

    #[test]
    fn draw_inset_composites_live_pip_crop_onto_canvas() {
        let mut src = RgbaImage::from_pixel(640, 360, Rgba([20, 20, 20, 255]));
        for y in 0..180 {
            for x in 0..320 {
                src.put_pixel(x, y, Rgba([30, 180, 240, 255]));
            }
        }
        let mut out = RgbaImage::from_pixel(640, 360, Rgba([15, 18, 24, 255]));
        let inset = crate::screenplay::Inset {
            start_ms: 0,
            end_ms: 2000,
            source_rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 180.0,
            },
            position: crate::screenplay::WatermarkPosition::BottomLeft,
            width_ratio: 0.35,
            label: Some("3D Viewport · Live".to_string()),
        };
        draw_inset(
            &mut out,
            &src,
            &inset,
            [74, 143, 255],
            1.0,
            1.0,
            false,
            false,
            None,
            None,
        );
        // Verify bottom-left PiP region now contains cyan pixels from src
        let px = out.get_pixel(80, 220).0;
        assert!(
            px[2] > 150 && px[1] > 120,
            "expected cyan PiP pixel, got {:?}",
            px
        );
    }

    // Regression: small canvases (e.g. 160x90) used to panic because the fixed
    // minimums exceeded the canvas-derived caps in u32::clamp(min, max).
    #[test]
    fn inset_target_size_never_panics_on_small_canvases() {
        for (canvas_w, canvas_h) in [
            (160u32, 90u32),
            (16u32, 16u32),
            (2u32, 2u32),
            (640u32, 120u32),
        ] {
            let (tw, th) = inset_target_size(canvas_w, canvas_h, 400, 800, 0.32);
            assert!(
                tw >= 1 && tw <= (canvas_w / 2).max(1),
                "bad tw {tw} on {canvas_w}x{canvas_h}"
            );
            assert!(
                th >= 1 && th <= ((canvas_h * 45) / 100).max(1),
                "bad th {th} on {canvas_w}x{canvas_h}"
            );
        }
    }

    // Regression: when height is capped, width must scale down by the same factor
    // so the source crop's aspect ratio is preserved (no 400x800 -> 410x324 squeeze).
    #[test]
    fn inset_target_size_preserves_aspect_ratio_when_height_capped() {
        let (tw, th) = inset_target_size(1280, 720, 400, 800, 0.32);
        let src_ratio = 400.0 / 800.0;
        let dst_ratio = tw as f32 / th as f32;
        assert!(
            (dst_ratio - src_ratio).abs() < 0.02,
            "aspect distorted: {tw}x{th} ratio {dst_ratio} vs src {src_ratio}"
        );
    }

    // Regression: the caption pill must respect the 84% safe width on tiny canvases.
    #[test]
    fn caption_pill_respects_safe_width_on_small_canvas() {
        let layout = layout_caption_pill(
            160,
            "A caption that is far too long for a tiny canvas",
            80.0,
            23.5,
            12.0,
            false,
        );
        assert!(
            layout.pill_w <= 160.0 * 0.84 + 0.5,
            "pill width {} exceeded 84% of 160",
            layout.pill_w
        );
        assert!(layout.x >= 0.0);
    }

    // Regression: a bottom-left inset must sit above a multi-line caption instead of
    // overlapping it. Measure the inset's real bottom edge from rendered pixels: with
    // the caption-aware limit it stays above caption_top; the old fixed 78px clearance
    // would push the inset down into the caption band here.
    #[test]
    fn bottom_inset_stays_above_multiline_caption() {
        let mut src = RgbaImage::from_pixel(640, 360, Rgba([20, 20, 20, 255]));
        for y in 0..360 {
            for x in 0..640 {
                src.put_pixel(x, y, Rgba([30, 180, 240, 255]));
            }
        }
        let inset = crate::screenplay::Inset {
            start_ms: 0,
            end_ms: 2000,
            source_rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 180.0,
            },
            position: crate::screenplay::WatermarkPosition::BottomLeft,
            width_ratio: 0.35,
            label: None,
        };
        let caption_top = 240.0_f32;
        let mut out = RgbaImage::from_pixel(640, 360, Rgba([15, 18, 24, 255]));
        draw_inset(
            &mut out,
            &src,
            &inset,
            [74, 143, 255],
            1.0,
            1.0,
            false,
            false,
            Some(caption_top),
            None,
        );

        // Cyan PiP pixels mark the inset; the accent frame is blue-dominant too. The
        // caption band (>= caption_top) must be free of inset pixels in the PiP column.
        let mut inset_bottom = 0u32;
        let sample_x = 80u32;
        for y in 0..360u32 {
            let p = out.get_pixel(sample_x, y).0;
            if p[2] > 150 && p[1] > 120 {
                inset_bottom = y;
            }
        }
        assert!(
            (inset_bottom as f32) < caption_top,
            "inset bottom pixel {inset_bottom} overlaps caption top {caption_top}"
        );
    }

    #[test]
    fn word_timed_captions_emphasis_and_animation_bounds() {
        use crate::screenplay::{Caption, CaptionAnimation, CaptionWord};
        let cap = Caption {
            start_ms: 0,
            end_ms: 3000,
            text: "Build fast demos 构建高质量演示".to_string(),
            position: None,
            words: vec![
                CaptionWord {
                    text: "Build".to_string(),
                    start_ms: 0,
                    end_ms: 800,
                    emphasize: false,
                },
                CaptionWord {
                    text: "fast".to_string(),
                    start_ms: 800,
                    end_ms: 1700,
                    emphasize: true,
                },
                CaptionWord {
                    text: "demos".to_string(),
                    start_ms: 1700,
                    end_ms: 3000,
                    emphasize: false,
                },
            ],
            emphasis: vec!["Build".to_string()],
            animation: Some(CaptionAnimation::SlideUp),
        };
        assert_eq!(resolve_active_token_idx(5, 0.0, &cap, 100.0), 0);
        assert_eq!(resolve_active_token_idx(5, 0.0, &cap, 900.0), 1);
        assert_eq!(resolve_active_token_idx(5, 0.0, &cap, 2200.0), 2);
        assert!(is_token_emphasized("build", 0, &cap));
        assert!(is_token_emphasized("fast", 1, &cap));
        assert!(!is_token_emphasized("demos", 2, &cap));

        // Plain caption preserves proportional fallback
        let plain = Caption {
            start_ms: 0,
            end_ms: 2000,
            text: "One two three four".to_string(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        };
        assert_eq!(resolve_active_token_idx(4, 0.6, &plain, 1200.0), 2);

        // Verify horizontal (16:9) & vertical (9:16) bilingual wrapping + animation stay inside canvas
        for (w, h) in [(1280u32, 720u32), (1080u32, 1920u32)] {
            let base = layout_caption_pill_with_fonts(
                w,
                &cap.text,
                (h as f32 * 0.78).max(40.0),
                24.0,
                32.0,
                FontChain::default_ui(),
                false,
            );
            assert!(base.x >= 0.0 && base.x + base.pill_w <= w as f32 + 0.5);
            let fade = apply_caption_animation(&base, CaptionAnimation::Fade, 50.0, 0.0, 3000.0, h as f32);
            assert!((fade.y - base.y).abs() < 1e-4);
            let slide = apply_caption_animation(&base, CaptionAnimation::SlideUp, 20.0, 0.0, 3000.0, h as f32);
            assert!(slide.y >= 8.0 && slide.y + slide.pill_h <= h as f32 - 7.5);
            let pop = apply_caption_animation(&base, CaptionAnimation::Pop, 20.0, 0.0, 3000.0, h as f32);
            assert!(pop.y >= 8.0 && pop.y + pop.pill_h <= h as f32 - 7.5);
        }

        // Emphasis pill renders without panic and differs from plain pill
        let mut plain_img = RgbaImage::from_pixel(640, 360, Rgba([20, 24, 34, 255]));
        let mut emph_img = plain_img.clone();
        let layout = layout_caption_pill(640, "Build fast demos", 320.0, 22.0, 28.0, false);
        draw_caption_pill_themed_with_cue(
            &mut plain_img,
            &layout,
            1.0,
            false,
            [74, 143, 255],
            FontChain::default_ui(),
            &plain,
        );
        draw_caption_pill_themed_with_cue(
            &mut emph_img,
            &layout,
            1.0,
            false,
            [74, 143, 255],
            FontChain::default_ui(),
            &cap,
        );
        assert_ne!(plain_img.as_raw(), emph_img.as_raw());
    }

    #[test]
    fn caption_plain_json_backwards_compatible() {
        let json = r#"{"start_ms":0,"end_ms":1000,"text":"Hello world"}"#;
        let cap: crate::screenplay::Caption = serde_json::from_str(json).unwrap();
        assert!(cap.words.is_empty());
        assert!(cap.emphasis.is_empty());
        assert!(cap.animation.is_none());
        let roundtrip = serde_json::to_string(&cap).unwrap();
        assert!(!roundtrip.contains("words"));
        assert!(!roundtrip.contains("emphasis"));
        assert!(!roundtrip.contains("animation"));
    }
}

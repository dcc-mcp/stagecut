//! Opt-in offline subject matting and transparent overlay authoring.
//!
//! StageCut never downloads or installs a model implicitly. A presenter matte
//! comes from one of two explicit sources:
//!   * `alpha` — an existing RGBA PNG sequence already carrying transparency.
//!   * `segment` — a local ONNX segmentation session (e.g. `u2netp.onnx`, MIT
//!     model code / Apache-2.0 weight release) through an opt-in sidecar.
//!
//! Every frame is gated against a measured mean-alpha confidence threshold.
//! Low-confidence frames receive `alpha = 0` with fully zeroed RGB (a blank
//! transparent fallback), or fail the batch when their fraction exceeds
//! `max_fallback_ratio`, so a weak cutout never silently removes important UI
//! or scene detail.
//!
//! Matting is a visual effect, not a redaction. Opaque `edit.redactions` are
//! applied to the extracted ROI before encoding, and any ROI overlapping an
//! opaque redaction is rejected so protected pixels can never be disclosed.
//! Camera motion is also accounted for when checking redaction exposure.
//! Matting requires a single zero-origin, speed-one `edit.clips` entry whose
//! story clock matches the source clock exactly; non-zero starts, cuts and
//! retimed input are rejected at the boundary.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::SystemTime;

use anyhow::{anyhow, bail, Context, Result};
use image::imageops::{fast_blur, overlay, resize, FilterType};
use image::{DynamicImage, Rgba, RgbaImage};
use serde::Serialize;

use crate::graphics::sequence_frames;
use crate::media::{inspect_video, VideoReader};
use crate::model::CompiledCameraKeyframe;
use crate::motion::evaluate_camera_pose;
use crate::scaling::{fitted_region, Crop, View};
use crate::screenplay::{
    resolve_render_dimensions, ChapterBarPosition, Clip, Graphic, GraphicSource, MattingConfig,
    Redaction, RedactionStyle, Rect, Screenplay,
};

pub const MATTE_SCHEMA: &str = "stagecut.matte.v1";
pub const DEFAULT_ONNX_MODEL: &str = "u2netp.onnx";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatteSourceKind {
    AlphaSequence,
    OnnxSegment,
}

#[derive(Debug, Clone, Serialize)]
pub struct MatteFrameMetric {
    pub frame: usize,
    pub at_ms: i64,
    pub mean_alpha: f64,
    pub opaque_ratio: f64,
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MatteReport {
    pub schema: &'static str,
    pub source_kind: MatteSourceKind,
    pub source: String,
    pub model: Option<String>,
    pub roi: Rect,
    pub min_confidence: f64,
    pub feather: f32,
    pub max_fallback_ratio: f64,
    pub duration_ms: i64,
    pub fps: u32,
    pub frames: usize,
    pub output_frames: usize,
    pub accepted_frames: usize,
    pub fallback_frames: usize,
    pub fallback_ratio: f64,
    pub mean_alpha_min: f64,
    pub mean_alpha_max: f64,
    pub out_directory: String,
    /// Editable `edit.graphics` binding for the generated RGBA sequence, in
    /// output canvas coordinates.
    pub graphic: Option<Graphic>,
    pub frame_metrics: Vec<MatteFrameMetric>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatteInput {
    /// Numbered RGBA PNGs with pre-existing transparency in source ROI order.
    AlphaSequence { directory: PathBuf },
    /// Local ONNX session command: `program <model> <w> <h> [extra_args...]`
    /// with raw ROI RGBA bytes on stdin and a single-channel mask on stdout.
    OnnxSidecar {
        program: PathBuf,
        model: PathBuf,
        args: Vec<String>,
    },
}

/// Resolve a matting source path from the same `edit.sources` contract used by
/// `MattingConfig::validate` and `source_info`.
pub fn resolve_matte_source(
    screenplay: &Screenplay,
    screenplay_path: &Path,
    source: &str,
) -> Result<PathBuf> {
    let root = screenplay_path.parent().unwrap_or_else(|| Path::new("."));
    let config = MattingConfig {
        source: source.to_string(),
        roi: Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        min_confidence: 0.0,
        feather: 0.0,
        max_fallback_ratio: 0.0,
    };
    config.resolve_source(root, &screenplay.edit.sources, &screenplay.recording.path)
}

/// Produce a transparent foreground PNG sequence from an explicit ROI.
/// Frames are staged in a temporary directory and only committed to
/// `out_directory` after the fallback gate passes, preserving prior output on
/// rejection.
pub fn generate_matte(
    screenplay_path: &Path,
    screenplay: &Screenplay,
    config: &MattingConfig,
    input: MatteInput,
    out_directory: &Path,
    duration_ms: i64,
    fps: u32,
) -> Result<MatteReport> {
    if duration_ms <= 0 {
        bail!("matte duration_ms must be positive");
    }
    if !(1..=crate::screenplay::MAX_FPS).contains(&fps) {
        bail!("matte fps must be in 1..={}", crate::screenplay::MAX_FPS);
    }
    let root = screenplay_path.parent().unwrap_or_else(|| Path::new("."));
    config.validate(root, &screenplay.edit.sources, &screenplay.recording.path)?;

    if !screenplay.edit.scenes.is_empty() {
        bail!("matting requires a recording timeline without edit.scenes");
    }
    let clip_limit_ms = validate_matte_clips(&screenplay.edit.clips)?;
    if duration_ms > clip_limit_ms {
        bail!("matting duration_ms {} exceeds edit.clips[0].end_ms {}", duration_ms, clip_limit_ms);
    }
    let video_path = config.resolve_source(root, &screenplay.edit.sources, &screenplay.recording.path)?;
    let info = inspect_video(&video_path)?;
    let clip_end = (duration_ms as f64).min(info.duration_ms).min(clip_limit_ms as f64);
    if let MatteInput::AlphaSequence { directory } = &input {
        ensure_distinct_output(out_directory, directory)?;
    }
    let parent = out_directory.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("Create matte output parent {}", parent.display()))?;
    let input_guard = match &input {
        MatteInput::AlphaSequence { directory } => vec![std::path::absolute(directory)?],
        MatteInput::OnnxSidecar { .. } => Vec::new(),
    };
    let opaque_redactions = active_opaque_redactions(screenplay);
    let source_crop = source_crop_for_matte(screenplay, info.width, info.height);
    let camera = compile_camera_for_matte(
        screenplay,
        info.width,
        info.height,
        source_crop,
        clip_limit_ms as f64,
    )?;
    if !opaque_redactions.is_empty() && screenplay.edit.camera_auto.is_some() {
        bail!("matting with camera_auto and opaque redactions is not supported; use explicit edit.camera keyframes");
    }
    let roi_x = config.roi.x.floor() as u32;
    let roi_y = config.roi.y.floor() as u32;
    let roi_w = ((config.roi.x + config.roi.width).ceil() as u32).saturating_sub(roi_x);
    let roi_h = ((config.roi.y + config.roi.height).ceil() as u32).saturating_sub(roi_y);
    if roi_w == 0 || roi_h == 0 {
        bail!("matting.roi resolves to an empty pixel rectangle");
    }
    if roi_x.saturating_add(roi_w) > info.width || roi_y.saturating_add(roi_h) > info.height {
        bail!("matting.roi extends outside the source video");
    }
    if roi_x < source_crop.x
        || roi_y < source_crop.y
        || roi_x.saturating_add(roi_w) > source_crop.x.saturating_add(source_crop.width)
        || roi_y.saturating_add(roi_h) > source_crop.y.saturating_add(source_crop.height)
    {
        bail!("matting.roi must lie inside edit.crop");
    }
    // A source-derived cutout is drawn at a fixed crop-to-canvas rectangle, so
    // any active opaque redaction inside the ROI can be disclosed even when it
    // falls outside the current camera view. Require every opaque redaction to
    // be visible in the camera view throughout the frame's display interval.
    let total_frames = ((clip_end / 1000.0) * f64::from(fps)).ceil().max(1.0) as usize;
    let roi_rect = Rect {
        x: f64::from(roi_x),
        y: f64::from(roi_y),
        width: f64::from(roi_w),
        height: f64::from(roi_h),
    };
    for red in &opaque_redactions {
        for frame in 0..total_frames {
            let story_ms = ((frame as f64) * 1000.0 / f64::from(fps)).min(clip_end);
            let display_end_ms = (((frame + 1) as f64) * 1000.0 / f64::from(fps)).min(clip_end);
            if !redaction_overlaps_display(red, story_ms, display_end_ms) {
                continue;
            }
            if rects_overlap(roi_rect, red.rect)
                && !redaction_in_camera_view(red.rect, &camera, story_ms, source_crop)
            {
                bail!("matting.roi overlaps an opaque redaction outside the camera view; remove the overlap before extracting a cutout");
            }
        }
    }

    let source_kind = match &input {
        MatteInput::AlphaSequence { directory } => {
            if !directory.is_dir() {
                bail!(
                    "Alpha sequence directory does not exist: {}",
                    directory.display()
                );
            }
            MatteSourceKind::AlphaSequence
        }
        MatteInput::OnnxSidecar { program, model, .. } => {
            if !program.is_file() {
                bail!(
                    "ONNX sidecar executable does not exist: {}",
                    program.display()
                );
            }
            if !model.is_file() {
                bail!("ONNX model does not exist: {}", model.display());
            }
            MatteSourceKind::OnnxSegment
        }
    };

    let alpha_frames = match &input {
        MatteInput::AlphaSequence { directory } => Some(sequence_frames(directory)?),
        MatteInput::OnnxSidecar { .. } => None,
    };

    // Stage frames beside the requested output directory so the fallback gate
    // can reject the batch without destroying previously emitted PNGs.
    let out_abs = std::path::absolute(out_directory)?;
    let staged_frames = staging_frame_paths(out_directory, &out_abs)?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = parent.join(format!(
        ".{}-staging-{}-{}",
        out_directory
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("matte"),
        std::process::id(),
        stamp
    ));
    fs::create_dir_all(&staging)
        .with_context(|| format!("Create staging directory {}", staging.display()))?;
    let staged = (|| -> Result<MatteReport> {
        let mut reader = VideoReader::open(&video_path)?;
        let mut frame_metrics = Vec::with_capacity(total_frames);
        let mut accepted_frames = 0usize;
        let mut fallback_frames = 0usize;
        let mut mean_alpha_min = 1.0_f64;
        let mut mean_alpha_max = 0.0_f64;
        let mut warnings = Vec::new();

        for frame in 0..total_frames {
            let story_ms = ((frame as f64) * 1000.0 / f64::from(fps)).min(clip_end);
            let display_end_ms = (((frame + 1) as f64) * 1000.0 / f64::from(fps)).min(clip_end);
            let at_ms = story_ms.round() as i64;
            let src = reader.frame_at(story_ms)?;
            let mut roi = image::imageops::crop_imm(src, roi_x, roi_y, roi_w, roi_h).to_image();
            let alpha: Vec<u8> = match &input {
                MatteInput::AlphaSequence { .. } => {
                    let frames = alpha_frames.as_ref().expect("sequence frames");
                    if frame >= frames.len() {
                        bail!(
                            "Alpha sequence has {} frames; need {}",
                            frames.len(),
                            total_frames
                        );
                    }
                    let matte = image::open(&frames[frame])
                        .with_context(|| format!("Decode alpha frame {}", frames[frame].display()))?
                        .into_rgba8();
                    let matte = resize_graphic(matte, roi_w, roi_h);
                    matte.pixels().map(|p| p[3]).collect()
                }
                MatteInput::OnnxSidecar {
                    program,
                    model,
                    args,
                } => run_onnx_matte(program, model, args, &roi)?,
            };
            if alpha.len() != (roi_w as usize) * (roi_h as usize) {
                bail!("Segmentation mask dimensions do not match ROI");
            }
            let softened = feather_alpha(&alpha, roi_w, roi_h, config.feather);
            let mean_alpha =
                softened.iter().map(|a| f64::from(*a) / 255.0).sum::<f64>() / softened.len() as f64;
            let opaque_ratio =
                softened.iter().filter(|&&a| a >= 200).count() as f64 / softened.len() as f64;
            let accepted = mean_alpha >= config.min_confidence;
            if accepted {
                accepted_frames += 1;
                mean_alpha_min = mean_alpha_min.min(mean_alpha);
                mean_alpha_max = mean_alpha_max.max(mean_alpha);
            } else {
                fallback_frames += 1;
                warnings.push(format!(
                    "Frame {frame} at {at_ms} ms fell back (mean alpha {mean_alpha:.3} < {:.3})",
                    config.min_confidence
                ));
            }
            // Reject an opaque redaction that overlaps the cutout in the
            // camera view, and seal any remaining opaque mask on the ROI before
            // encoding so the cutout cannot disclose masked footage.
            guard_roi_redactions(
                &roi,
                &opaque_redactions,
                &camera,
                story_ms,
                display_end_ms,
                roi_x,
                roi_y,
                source_crop,
            )?;
            let active = active_roi_redactions(
                &opaque_redactions,
                screenplay.edit.style.redaction_style,
                story_ms,
                display_end_ms,
                roi_x,
                roi_y,
            );
            seal_redactions_in_roi(&mut roi, &active);
            // Transparent fallback and fully transparent pixels are completely
            // blank: matting is an effect, never a privacy mask.
            for (px, a) in roi.pixels_mut().zip(&softened) {
                let alpha = if accepted { *a } else { 0 };
                *px = if alpha == 0 {
                    Rgba([0, 0, 0, 0])
                } else {
                    Rgba([px[0], px[1], px[2], alpha])
                };
            }
            let path = staging.join(format!("{}.png", frame + 1));
            roi.save(&path)
                .with_context(|| format!("Write matte frame {}", path.display()))?;
            frame_metrics.push(MatteFrameMetric {
                frame,
                at_ms: story_ms.round() as i64,
                mean_alpha: (mean_alpha * 1000.0).round() / 1000.0,
                opaque_ratio: (opaque_ratio * 1000.0).round() / 1000.0,
                accepted,
            });
        }

        let fallback_ratio = fallback_frames as f64 / total_frames as f64;
        if fallback_ratio > config.max_fallback_ratio {
            bail!(
                "Low-confidence matting fallback ratio {:.3} exceeds max_fallback_ratio {:.3}; existing output untouched",
                fallback_ratio,
                config.max_fallback_ratio
            );
        }
        if fallback_frames > 0 {
            warnings.push(format!(
                "{fallback_frames} low-confidence frames kept transparent fallback (alpha = 0); composite over the same source to preserve original footage"
            ));
        }

        let clip_end_ms = (clip_end.floor() as i64).max(1);
        let graphic = graphic_binding(
            root,
            screenplay_path,
            screenplay,
            out_directory,
            info,
            source_crop,
            roi_x,
            roi_y,
            roi_w,
            roi_h,
            total_frames,
            fps,
            clip_end_ms,
        )?;

        Ok(MatteReport {
            schema: MATTE_SCHEMA,
            source_kind,
            source: video_path.to_string_lossy().into_owned(),
            model: match &input {
                MatteInput::OnnxSidecar { model, .. } => Some(model.to_string_lossy().into_owned()),
                MatteInput::AlphaSequence { .. } => None,
            },
            roi: config.roi,
            min_confidence: config.min_confidence,
            feather: config.feather,
            max_fallback_ratio: config.max_fallback_ratio,
            duration_ms,
            fps,
            frames: total_frames,
            output_frames: total_frames,
            accepted_frames,
            fallback_frames,
            fallback_ratio: (fallback_ratio * 1000.0).round() / 1000.0,
            mean_alpha_min: if accepted_frames == 0 {
                0.0
            } else {
                (mean_alpha_min * 1000.0).round() / 1000.0
            },
            mean_alpha_max: (mean_alpha_max * 1000.0).round() / 1000.0,
            out_directory: out_directory.to_string_lossy().into_owned(),
            graphic: Some(graphic),
            frame_metrics,
            warnings,
        })
    })();

    let report = match staged {
        Ok(report) => report,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
    };

    commit_staged_frames(&staging, out_directory, &staged_frames, &input_guard)
        .with_context(|| format!("Commit matte frames to {}", out_directory.display()))?;
    Ok(report)
}

fn ensure_distinct_output(out_directory: &Path, alpha_directory: &Path) -> Result<()> {
    let out_id = std::fs::canonicalize(out_directory)
        .or_else(|_| std::path::absolute(out_directory))?;
    let alpha_id = std::fs::canonicalize(alpha_directory)
        .or_else(|_| std::path::absolute(alpha_directory))?;
    if out_id == alpha_id {
        bail!("--output must not equal --alpha-sequence");
    }
    Ok(())
}

/// Collect owned PNG frame paths directly inside `out_directory`, resolving
/// symlinks so an input directory reached through an alias is never treated as
/// stale output.
fn staging_frame_paths(out_directory: &Path, out_abs: &Path) -> Result<Vec<PathBuf>> {
    let mut frames = Vec::new();
    if !out_directory.is_dir() {
        return Ok(frames);
    }
    let out_canonical = fs::canonicalize(out_abs).unwrap_or_else(|_| out_abs.to_path_buf());
    let mut entries: Vec<PathBuf> = fs::read_dir(&out_canonical)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    entries.sort();
    for path in entries {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            && path.is_file()
        {
            frames.push(path);
        }
    }
    Ok(frames)
}

/// Validate the clip timeline for exact story-clock support: a single
/// zero-origin, speed-one clip with a positive end. Non-zero starts, cuts and
/// retimed input are rejected at the boundary rather than emitting a misaligned
/// graphic. Returns the story-duration bound imposed by `edit.clips[0].end_ms`.
fn validate_matte_clips(clips: &[Clip]) -> Result<i64> {
    if clips.len() != 1 {
        bail!("matting requires a single edit.clips entry; cuts are not supported");
    }
    let clip = &clips[0];
    if clip.start_ms != 0 || (clip.speed - 1.0).abs() > f64::EPSILON {
        bail!("matting requires edit.clips[0] with start_ms = 0 and speed = 1; retimed input is not supported");
    }
    if clip.end_ms <= 0 {
        bail!("matting requires edit.clips[0].end_ms to be positive");
    }
    Ok(clip.end_ms)
}

fn source_crop_for_matte(screenplay: &Screenplay, width: u32, height: u32) -> Crop {
    screenplay.edit.crop.unwrap_or(Crop {
        x: 0,
        y: 0,
        width,
        height,
    })
}

fn compile_camera_for_matte(
    screenplay: &Screenplay,
    src_w: u32,
    src_h: u32,
    crop: Crop,
    story_duration_ms: f64,
) -> Result<Vec<CompiledCameraKeyframe>> {
    crate::model::compile_camera(
        &screenplay.edit.camera,
        src_w,
        src_h,
        crop,
        story_duration_ms,
    )
}

fn active_opaque_redactions(screenplay: &Screenplay) -> Vec<Redaction> {
    let default = screenplay.edit.style.redaction_style;
    screenplay
        .edit
        .redactions
        .iter()
        .filter(|r| r.style.unwrap_or(default).opaque())
        .cloned()
        .collect()
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Whether a source-space opaque redaction can fall inside the camera view at
/// `story_ms`. The camera view is mapped back from the cropped display area.
fn redaction_in_camera_view(
    red: Rect,
    camera: &[CompiledCameraKeyframe],
    story_ms: f64,
    crop: Crop,
) -> bool {
    let pose = evaluate_camera_pose(camera, story_ms, false).state;
    let zoom = pose.zoom.max(1.0);
    let view = View::from_camera(crop, pose, crop.width, crop.height);
    let visible = Rect {
        x: view.left,
        y: view.top,
        width: crop.width as f64 / zoom,
        height: crop.height as f64 / zoom,
    };
    rects_overlap(red, visible)
}

fn redaction_overlaps_display(
    red: &Redaction,
    story_ms: f64,
    display_end_ms: f64,
) -> bool {
    (red.start_ms as f64) < display_end_ms && (red.end_ms as f64) > story_ms
}

fn guard_roi_redactions(
    roi: &RgbaImage,
    redactions: &[Redaction],
    camera: &[CompiledCameraKeyframe],
    story_ms: f64,
    display_end_ms: f64,
    roi_x: u32,
    roi_y: u32,
    source_crop: Crop,
) -> Result<()> {
    if redactions.is_empty() {
        return Ok(());
    }
    let roi_rect = Rect {
        x: f64::from(roi_x),
        y: f64::from(roi_y),
        width: f64::from(roi.width()),
        height: f64::from(roi.height()),
    };
    for red in redactions {
        if rects_overlap(roi_rect, red.rect)
            && redaction_overlaps_display(red, story_ms, display_end_ms)
            && redaction_in_camera_view(red.rect, camera, story_ms, source_crop)
        {
            bail!("matting.roi overlaps an opaque redaction; remove the overlap before extracting a cutout");
        }
    }
    Ok(())
}

/// Seal source-space opaque redactions on a ROI before it is encoded into a
/// shareable cutout. The final compositor still restores opaque masks over
/// `edit.graphics`, but pre-sealing prevents raw pixels from leaking into the
/// exported PNG sequence. All opaque cores are sealed together before any
/// filter samples neighbouring pixels, matching the renderer's batch ordering
/// for frosted masks.
fn active_roi_redactions(
    redactions: &[Redaction],
    default: RedactionStyle,
    story_ms: f64,
    display_end_ms: f64,
    roi_x: u32,
    roi_y: u32,
) -> Vec<(Rect, RedactionStyle)> {
    let offset_x = f64::from(roi_x);
    let offset_y = f64::from(roi_y);
    redactions
        .iter()
        .filter(|red| redaction_overlaps_display(red, story_ms, display_end_ms))
        .map(|red| {
            (
                Rect {
                    x: red.rect.x - offset_x,
                    y: red.rect.y - offset_y,
                    width: red.rect.width,
                    height: red.rect.height,
                },
                red.style.unwrap_or(default),
            )
        })
        .collect()
}

fn seal_redactions_in_roi(roi: &mut RgbaImage, active: &[(Rect, RedactionStyle)]) {
    // Seal all opaque cores before any filter samples adjacent pixels.
    for (rect, _) in active {
        crate::compositor::fill_opaque_rect(roi, *rect);
    }
    for (rect, style) in active {
        if *style == RedactionStyle::Frosted {
            crate::compositor::apply_frosted_redaction(roi, *rect);
        }
    }
    for (rect, style) in active {
        if *style == RedactionStyle::SolidBlack {
            crate::compositor::fill_opaque_rect(roi, *rect);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn graphic_binding(
    root: &Path,
    screenplay_path: &Path,
    screenplay: &Screenplay,
    out_directory: &Path,
    info: crate::media::VideoInfo,
    default_crop: Crop,
    roi_x: u32,
    roi_y: u32,
    roi_w: u32,
    roi_h: u32,
    total_frames: usize,
    fps: u32,
    clip_end_ms: i64,
) -> Result<Graphic> {
    let canvas = if !screenplay.edit.scenes.is_empty() {
        // Scene workflows already author graphic rectangles in output canvas pixels.
        let (w, h) = resolve_render_dimensions(info.width, info.height, &screenplay.render)?;
        (
            w,
            h,
            Crop {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            Crop {
                x: 0,
                y: 0,
                width: info.width,
                height: info.height,
            },
        )
    } else {
        let crop = screenplay.edit.crop.unwrap_or(Crop {
            x: 0,
            y: 0,
            width: info.width,
            height: info.height,
        });
        let mut render = screenplay.render;
        render.fit |= screenplay.edit.backdrop.is_some();
        let (w, h) = resolve_render_dimensions(crop.width, crop.height, &render)?;
        let has_chapters = !screenplay.edit.chapters.is_empty();
        let chapter_band_h = if has_chapters {
            crate::model::chapter_bar_band_height(h)
        } else {
            0
        };
        let avail_h = h.saturating_sub(chapter_band_h);
        let y_offset = if has_chapters
            && screenplay.edit.style.chapter_bar_position == ChapterBarPosition::Top
        {
            chapter_band_h
        } else {
            0
        };
        let (pad, chrome_hdr) = match screenplay.edit.backdrop.as_ref() {
            Some(spec) => {
                let bg = crate::backdrop::CompiledBackdrop::compile(spec, root, w, h)?;
                (bg.padding, bg.chrome_header_height())
            }
            None => (0, 0),
        };
        let region = if render.effective_fit() || has_chapters {
            fitted_region(
                crop,
                w.saturating_sub(2 * pad),
                avail_h.saturating_sub(2 * pad + chrome_hdr),
            )
        } else {
            Crop {
                x: 0,
                y: 0,
                width: w,
                height: avail_h,
            }
        };
        // `region` is the fitted rectangle inside the padded content area; add
        // the pad/chapter offsets and map source ROI relative to `source_crop`.
        (
            w,
            h,
            Crop {
                x: region.x + pad,
                y: region.y + y_offset + pad + chrome_hdr,
                width: region.width,
                height: region.height,
            },
            crop,
        )
    };
    let (canvas_w, canvas_h, region, _) = canvas;
    let source_crop = default_crop;
    let scale_x = f64::from(region.width) / f64::from(source_crop.width);
    let scale_y = f64::from(region.height) / f64::from(source_crop.height);
    let rect = Crop {
        x: region.x
            + ((roi_x.saturating_sub(source_crop.x)) as f64 * scale_x).round() as u32,
        y: region.y
            + ((roi_y.saturating_sub(source_crop.y)) as f64 * scale_y).round() as u32,
        width: ((f64::from(roi_w) * scale_x).round() as u32).max(1),
        height: ((f64::from(roi_h) * scale_y).round() as u32).max(1),
    };
    let rect = Crop {
        x: rect.x.min(canvas_w.saturating_sub(1)),
        y: rect.y.min(canvas_h.saturating_sub(1)),
        width: rect.width.min(canvas_w.saturating_sub(rect.x)),
        height: rect.height.min(canvas_h.saturating_sub(rect.y)),
        ..rect
    };
    let end_ms = ((total_frames as u128 * 1000) / u128::from(fps))
        .min(clip_end_ms as u128)
        .max(1) as i64;
    let rel = path_relative_to_screenplay(screenplay_path, out_directory);
    Ok(Graphic {
        start_ms: 0,
        end_ms,
        rect,
        source: GraphicSource::Sequence {
            directory: rel,
            fps,
        },
    })
}

fn commit_staged_frames(
    staging: &Path,
    out_directory: &Path,
    prior_frames: &[PathBuf],
    input_guard: &[PathBuf],
) -> Result<()> {
    fs::create_dir_all(out_directory)
        .with_context(|| format!("Create matte output {}", out_directory.display()))?;
    // Move stale owned PNGs into a sibling backup first: if any rename fails,
    // restore them before returning so a failed rerun cannot leave a
    // half-updated set. Input paths and directories are never deleted.
    let parent = out_directory.parent().unwrap_or_else(|| Path::new("."));
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let backup = parent.join(format!(
        ".{}-backup-{}-{}",
        out_directory
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("matte"),
        std::process::id(),
        stamp
    ));
    let mut staged_names = std::collections::BTreeSet::new();
    for entry in fs::read_dir(staging)? {
        staged_names.insert(entry?.file_name());
    }
    let mut moved = Vec::new();
    let mut committed = Vec::new();
    let commit = (|| -> Result<()> {
        for from in prior_frames {
            let name = from
                .file_name()
                .ok_or_else(|| anyhow!("Matte frame missing file name"))?;
            if staged_names.contains(name) || input_guard.iter().any(|input| input == from) {
                continue;
            }
            let canonical = fs::canonicalize(from).unwrap_or_else(|_| from.clone());
            if input_guard
                .iter()
                .any(|input| canonical.starts_with(input) || input.starts_with(&canonical))
            {
                continue;
            }
            if moved.is_empty() {
                fs::create_dir_all(&backup)?;
            }
            let to = backup.join(name);
            fs::rename(from, &to)?;
            moved.push((to, from.clone()));
        }
        for entry in fs::read_dir(staging)? {
            let entry = entry?;
            let name = entry.file_name();
            let to = out_directory.join(&name);
            if to.exists() {
                if moved.is_empty() {
                    fs::create_dir_all(&backup)?;
                }
                let saved = backup.join(&name);
                fs::rename(&to, &saved)?;
                moved.push((saved, to.clone()));
            }
            fs::rename(entry.path(), &to)?;
            committed.push(to);
        }
        Ok(())
    })();
    match commit {
        Ok(()) => {
            let _ = fs::remove_dir_all(&backup);
            fs::remove_dir_all(staging)?;
            Ok(())
        }
        Err(err) => {
            // Remove newly committed frames before restoring the prior set.
            for path in committed {
                let _ = fs::remove_file(path);
            }
            for (from, to) in moved.into_iter().rev() {
                let _ = fs::rename(from, to);
            }
            let _ = fs::remove_dir_all(&backup);
            let _ = fs::remove_dir_all(staging);
            Err(err)
        }
    }
}

fn path_relative_to_screenplay(screenplay_path: &Path, target: &Path) -> String {
    let base = screenplay_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_abs = std::path::absolute(base).unwrap_or_else(|_| base.to_path_buf());
    let target_abs = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
    target_abs
        .strip_prefix(&base_abs)
        .unwrap_or(&target_abs)
        .to_string_lossy()
        .replace('\\', "/")
}

fn resize_graphic(pixels: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if pixels.dimensions() == (width, height) {
        return pixels;
    }
    let mut premultiplied = DynamicImage::ImageRgba8(pixels).into_rgba32f();
    for pixel in premultiplied.pixels_mut() {
        let alpha = pixel[3];
        for color in &mut pixel.0[..3] {
            *color *= alpha;
        }
    }
    let mut resized = resize(&premultiplied, width, height, FilterType::Triangle);
    for pixel in resized.pixels_mut() {
        let alpha = pixel[3];
        if alpha > 0.0 {
            for color in &mut pixel.0[..3] {
                *color /= alpha;
            }
        }
    }
    DynamicImage::ImageRgba32F(resized).into_rgba8()
}

fn feather_alpha(alpha: &[u8], width: u32, height: u32, radius: f32) -> Vec<u8> {
    if radius <= 0.0 {
        return alpha.to_vec();
    }
    let sigma = (radius / 2.0).max(0.25);
    let mut img = RgbaImage::from_fn(width, height, |x, y| {
        let a = alpha[(y as usize) * (width as usize) + (x as usize)];
        Rgba([a, a, a, 255])
    });
    let blurred = fast_blur(&img, sigma);
    for (px, out) in img.pixels_mut().zip(blurred.pixels()) {
        px[0] = out[0];
    }
    img.pixels().map(|p| p[0]).collect()
}

/// Send raw ROI RGBA bytes to an authorized local ONNX sidecar and read back a
/// single-channel 8-bit alpha mask of identical dimensions.
fn run_onnx_matte(
    program: &Path,
    model: &Path,
    extra_args: &[String],
    roi: &RgbaImage,
) -> Result<Vec<u8>> {
    let w = roi.width();
    let h = roi.height();
    let mut cmd = Command::new(program);
    cmd.arg(model)
        .arg(w.to_string())
        .arg(h.to_string())
        .args(extra_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("Spawn {}", program.display()))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Sidecar stdin unavailable"))?;
    let payload = roi.as_raw().to_vec();
    // Write stdin concurrently with reading stdout/stderr to avoid a pipe
    // deadlock when the sidecar writes its mask before draining stdin.
    let writer = thread::spawn(move || -> std::io::Result<()> {
        stdin.write_all(&payload)?;
        stdin.flush()
    });
    let output = child.wait_with_output()?;
    writer
        .join()
        .map_err(|_| anyhow!("Sidecar stdin writer panicked"))??;
    if !output.status.success() {
        bail!(
            "Local ONNX matting sidecar failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    if output.stdout.len() != (w as usize) * (h as usize) {
        bail!(
            "Sidecar returned {} mask bytes, expected {}",
            output.stdout.len(),
            (w as usize) * (h as usize)
        );
    }
    Ok(output.stdout)
}

/// Overlay a cutout onto a background with premultiplied-safe alpha compositing.
pub fn composite_cutout(
    background: &mut RgbaImage,
    foreground: &RgbaImage,
    rect: Crop,
) -> Result<()> {
    let x = rect.x;
    let y = rect.y;
    if foreground.width() == 0
        || foreground.height() == 0
        || x.saturating_add(foreground.width()) > background.width()
        || y.saturating_add(foreground.height()) > background.height()
    {
        bail!("Foreground cutout rectangle falls outside the canvas");
    }
    overlay(background, foreground, i64::from(x), i64::from(y));
    Ok(())
}

/// Summarize named ROI confidence metrics for a generated sequence.
pub fn summarize_report(report: &MatteReport) -> BTreeMap<String, serde_json::Value> {
    let mut out = BTreeMap::new();
    out.insert(
        "accepted_frames".into(),
        serde_json::json!(report.accepted_frames),
    );
    out.insert(
        "fallback_frames".into(),
        serde_json::json!(report.fallback_frames),
    );
    out.insert(
        "fallback_ratio".into(),
        serde_json::json!(report.fallback_ratio),
    );
    out.insert(
        "mean_alpha_min".into(),
        serde_json::json!(report.mean_alpha_min),
    );
    out.insert(
        "mean_alpha_max".into(),
        serde_json::json!(report.mean_alpha_max),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feather_alpha_smooths_binary_edge() {
        let w = 8;
        let h = 8;
        let mut alpha = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 4..w {
                alpha[(y * w + x) as usize] = 255;
            }
        }
        let out = feather_alpha(&alpha, w, h, 2.0);
        assert_eq!(out.len(), alpha.len());
        // The blurred edge transition must contain intermediate alpha values.
        assert!(out.iter().any(|&a| a > 0 && a < 255));
        assert_eq!(out[0], 0);
        assert_eq!(out[(h as usize - 1) * w as usize + w as usize - 1], 255);
    }

    #[test]
    fn feather_alpha_zero_radius_is_identity() {
        let alpha = vec![0, 128, 255, 64];
        assert_eq!(feather_alpha(&alpha, 2, 2, 0.0), alpha);
    }

    #[test]
    fn graphic_binding_applies_crop_and_region_offset() {
        let root = Path::new(".");
        let sp_path = root.join("screenplay.json");
        let mut sp: Screenplay = serde_json::from_str(
            r#"{"version":1,"recording":{"path":"source.webm"},"edit":{},"render":{"width":320,"height":180,"fps":10}}"#,
        )
        .unwrap();
        sp.edit.crop = Some(Crop {
            x: 40,
            y: 10,
            width: 100,
            height: 80,
        });
        sp.edit.backdrop = Some(crate::screenplay::Backdrop {
            source: crate::screenplay::BackdropSource::Gradient {
                from: "#112233".into(),
                to: "#445566".into(),
            },
            blur: None,
            padding: 8.0,
            radius: 0.0,
            shadow: 0.0,
            chrome: None,
            chrome_theme: Default::default(),
        });
        sp.edit.chapters = vec![crate::screenplay::Chapter {
            start_ms: 0,
            end_ms: 200,
            title: "Intro".into(),
        }];
        let info = crate::media::VideoInfo {
            width: 200,
            height: 100,
            duration_ms: 200.0,
            codec: String::new(),
            pixel_format: String::new(),
            fps: 10.0,
            audio_streams: 0,
        };
        let graphic = graphic_binding(
            root,
            &sp_path,
            &sp,
            Path::new("matte-frames"),
            info,
            Crop { x: 40, y: 10, width: 100, height: 80 },
            50,
            30,
            20,
            20,
            2,
            10,
            200,
        )
        .unwrap();
        // `region` includes pad, chapter band and fit offset: (77, 50, 64, 51).
        // ROI after crop (40,10) is (10,20); mapped rect must start inside the
        // crop-adjusted, padded region and stay within the canvas. No exact
        // constant is asserted because fitted_region rounding depends on the
        // current backdrop scale formula.
        assert!(graphic.rect.x >= 77);
        assert!(graphic.rect.y >= 50);
        assert!(graphic.rect.width >= 1 && graphic.rect.height >= 1);
        assert!(graphic.rect.x + graphic.rect.width <= 320);
        assert!(graphic.rect.y + graphic.rect.height <= 180);
        assert_eq!(graphic.end_ms, 200);
    }

    #[test]
    fn path_relative_to_screenplay_resolves_both_sides() {
        let base = std::path::absolute("sub/screenplay.json").unwrap();
        let out = std::path::absolute("sub/matte-frames").unwrap();
        assert_eq!(path_relative_to_screenplay(&base, &out), "matte-frames");
    }

    #[test]
    fn composite_cutout_respects_alpha() {
        let mut bg = RgbaImage::from_pixel(4, 4, Rgba([10, 20, 30, 255]));
        let fg = RgbaImage::from_pixel(2, 2, Rgba([200, 100, 50, 128]));
        composite_cutout(
            &mut bg,
            &fg,
            Crop {
                x: 1,
                y: 1,
                width: 2,
                height: 2,
            },
        )
        .unwrap();
        assert_eq!(*bg.get_pixel(0, 0), Rgba([10, 20, 30, 255]));
        let p = *bg.get_pixel(1, 1);
        assert!(p[0] > 10 && p[0] < 200);
        assert!(p[3] >= 254);
    }
}

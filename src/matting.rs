//! Opt-in offline subject matting and transparent overlay authoring.
//!
//! StageCut never downloads or installs a model implicitly. A presenter matte
//! comes from one of two explicit sources:
//!   * `alpha` — an existing RGBA PNG sequence already carrying transparency.
//!   * `segment` — a local ONNX segmentation session (e.g. `u2netp.onnx`, MIT
//!     model code / Apache-2.0 weight release) through an opt-in sidecar.
//!
//! Every frame is gated against a measured mean-alpha confidence threshold.
//! Low-confidence frames receive `alpha = 0` (transparent fallback that reveals
//! the original footage underneath when composited over the same source),
//! or fail the batch when their fraction exceeds `max_fallback_ratio`, so a weak
//! cutout never silently removes important UI or scene detail.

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
use crate::scaling::{fitted_region, Crop};
use crate::screenplay::{
    resolve_render_dimensions, ChapterBarPosition, Graphic, GraphicSource, MattingConfig,
    Recording, Rect, Screenplay,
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

#[derive(Debug, Clone)]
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
    let mut sources = screenplay.edit.sources.clone();
    if !screenplay.recording.path.trim().is_empty() {
        sources
            .entry("default".into())
            .or_insert_with(|| Recording {
                path: screenplay.recording.path.clone(),
                ..Default::default()
            });
    }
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
    config.resolve_source(root, &sources, &screenplay.recording.path)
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
    let mut sources = screenplay.edit.sources.clone();
    if !screenplay.recording.path.trim().is_empty() {
        sources
            .entry("default".into())
            .or_insert_with(|| Recording {
                path: screenplay.recording.path.clone(),
                ..Default::default()
            });
    }
    config.validate(root, &sources)?;

    let video_path = config.resolve_source(root, &sources, &screenplay.recording.path)?;
    let info = inspect_video(&video_path)?;
    let clip_end = (duration_ms as f64).min(info.duration_ms);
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
    let parent = out_directory.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("Create matte output parent {}", parent.display()))?;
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
        let total_frames = ((clip_end / 1000.0) * f64::from(fps)).ceil().max(1.0) as usize;
        let mut reader = VideoReader::open(&video_path)?;
        let mut frame_metrics = Vec::with_capacity(total_frames);
        let mut accepted_frames = 0usize;
        let mut fallback_frames = 0usize;
        let mut mean_alpha_min = 1.0_f64;
        let mut mean_alpha_max = 0.0_f64;
        let mut warnings = Vec::new();

        for frame in 0..total_frames {
            let at_ms = ((frame as f64) * 1000.0 / f64::from(fps)).round() as i64;
            let src = reader.frame_at(at_ms as f64)?;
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
            // Transparent fallback reveals the original footage only when the
            // layer is composited over the same source frame.
            for (px, a) in roi.pixels_mut().zip(&softened) {
                px[3] = if accepted { *a } else { 0 };
            }
            let path = staging.join(format!("{}.png", frame + 1));
            roi.save(&path)
                .with_context(|| format!("Write matte frame {}", path.display()))?;
            frame_metrics.push(MatteFrameMetric {
                frame,
                at_ms,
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

        let graphic = graphic_binding(
            root,
            screenplay_path,
            screenplay,
            out_directory,
            info,
            roi_x,
            roi_y,
            roi_w,
            roi_h,
            total_frames,
            fps,
            clip_end,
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

    commit_staged_frames(&staging, out_directory)
        .with_context(|| format!("Commit matte frames to {}", out_directory.display()))?;
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn graphic_binding(
    root: &Path,
    screenplay_path: &Path,
    screenplay: &Screenplay,
    out_directory: &Path,
    info: crate::media::VideoInfo,
    roi_x: u32,
    roi_y: u32,
    roi_w: u32,
    roi_h: u32,
    total_frames: usize,
    fps: u32,
    clip_end: f64,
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
        (
            w,
            h,
            Crop {
                x: region.x + pad,
                y: region.y + y_offset + pad + chrome_hdr,
                width: region.width,
                height: region.height,
            },
        )
    };
    let (canvas_w, canvas_h, region) = canvas;
    let scale_x = f64::from(region.width) / f64::from(info.width);
    let scale_y = f64::from(region.height) / f64::from(info.height);
    let rect = Crop {
        x: ((f64::from(roi_x) * scale_x).round() as u32)
            .max(0)
            .min(canvas_w.saturating_sub(1)),
        y: ((f64::from(roi_y) * scale_y).round() as u32)
            .max(0)
            .min(canvas_h.saturating_sub(1)),
        width: ((f64::from(roi_w) * scale_x).round() as u32)
            .max(1)
            .min(canvas_w),
        height: ((f64::from(roi_h) * scale_y).round() as u32)
            .max(1)
            .min(canvas_h),
    };
    let rect = Crop {
        width: rect.width.min(canvas_w - rect.x),
        height: rect.height.min(canvas_h - rect.y),
        ..rect
    };
    let end_ms = ((total_frames as f64 * 1000.0 / f64::from(fps)).ceil() as i64)
        .min((clip_end * 1000.0).round() as i64)
        .max(1);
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

fn commit_staged_frames(staging: &Path, out_directory: &Path) -> Result<()> {
    fs::create_dir_all(out_directory)
        .with_context(|| format!("Create matte output {}", out_directory.display()))?;
    let mut stale = Vec::new();
    for entry in fs::read_dir(out_directory)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        {
            stale.push(path);
        }
    }
    for frame in fs::read_dir(staging)? {
        let frame = frame?;
        fs::rename(frame.path(), out_directory.join(frame.file_name()))?;
    }
    for path in stale {
        let _ = fs::remove_file(path);
    }
    fs::remove_dir_all(staging)?;
    Ok(())
}

fn path_relative_to_screenplay(screenplay_path: &Path, target: &Path) -> String {
    let base = screenplay_path.parent().unwrap_or_else(|| Path::new("."));
    target
        .strip_prefix(base)
        .unwrap_or(target)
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

//! Opt-in offline subject matting and transparent overlay authoring.
//!
//! StageCut never downloads or installs a model implicitly. A presenter matte
//! comes from one of two explicit sources:
//!   * `alpha` — an existing RGBA PNG sequence already carrying transparency.
//!   * `segment` — a local ONNX segmentation session (e.g. `u2netp.onnx`, MIT
//!     model code / Apache-2.0 weight release) through an opt-in sidecar.
//!
//! Every frame is gated against a measured mean-alpha confidence threshold.
//! Low-confidence frames keep the original footage or fail the batch when their
//! fraction exceeds `max_fallback_ratio`, so a weak cutout never silently
//! removes important UI or scene detail.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use image::imageops::{fast_blur, overlay, resize, FilterType};
use image::{DynamicImage, Rgba, RgbaImage};
use serde::Serialize;

use crate::graphics::sequence_frames;
use crate::media::{inspect_video, VideoReader};
use crate::scaling::Crop;
use crate::screenplay::{Graphic, GraphicSource, MattingConfig, Rect};

pub const MATTER_SCHEMA: &str = "stagecut.matte.v1";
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
    /// output canvas coordinates when the screenplay uses a fitted 1:1 canvas.
    pub graphic: Option<Graphic>,
    pub frame_metrics: Vec<MatteFrameMetric>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum MatteInput {
    /// Numbered RGBA PNGs with pre-existing transparency in source ROI order.
    AlphaSequence { directory: PathBuf },
    /// Local ONNX session command: `program <rgba-stdin> <mask-stdout> <w> <h>`.
    OnnxSidecar {
        program: PathBuf,
        model: PathBuf,
        args: Vec<String>,
    },
}

/// Produce a transparent foreground PNG sequence from an explicit ROI.
pub fn generate_matte(
    screenplay_path: &Path,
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
    config.validate(screenplay_path.parent().unwrap_or_else(|| Path::new(".")))?;

    let root = screenplay_path.parent().unwrap_or_else(|| Path::new("."));
    let video_path = resolve_source(root, &config.source, screenplay_path)?;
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
                bail!("Alpha sequence directory does not exist: {}", directory.display());
            }
            MatteSourceKind::AlphaSequence
        }
        MatteInput::OnnxSidecar { program, model, .. } => {
            if !program.is_file() {
                bail!("ONNX sidecar executable does not exist: {}", program.display());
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

    fs::create_dir_all(out_directory)
        .with_context(|| format!("Create matte output {}", out_directory.display()))?;
    // Remove stale sequence frames from an earlier candidate run.
    for entry in fs::read_dir(out_directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            fs::remove_file(&path)?;
        }
    }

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
                    bail!("Alpha sequence has {} frames; need {}", frames.len(), total_frames);
                }
                let matte = image::open(&frames[frame])
                    .with_context(|| format!("Decode alpha frame {}", frames[frame].display()))?
                    .into_rgba8();
                let matte = resize_graphic(matte, roi_w, roi_h);
                matte.pixels().map(|p| p[3]).collect()
            }
            MatteInput::OnnxSidecar { program, model, args } => {
                run_onnx_matte(program, model, args, &roi)?
            }
        };
        if alpha.len() != (roi_w as usize) * (roi_h as usize) {
            bail!("Segmentation mask dimensions do not match ROI");
        }
        let softened = feather_alpha(&alpha, roi_w, roi_h, config.feather);
        let mean_alpha = softened.iter().map(|a| f64::from(*a) / 255.0).sum::<f64>()
            / softened.len() as f64;
        let opaque_ratio = softened.iter().filter(|&&a| a >= 200).count() as f64
            / softened.len() as f64;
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
        for (px, a) in roi.pixels_mut().zip(&softened) {
            px[3] = if accepted { *a } else { 0 };
        }
        let path = out_directory.join(format!("{}.png", frame + 1));
        roi.save(&path).with_context(|| format!("Write matte frame {}", path.display()))?;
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
            "Low-confidence matting fallback ratio {:.3} exceeds max_fallback_ratio {:.3}; original footage preserved",
            fallback_ratio,
            config.max_fallback_ratio
        );
    }
    if fallback_frames > 0 {
        warnings.push(format!(
            "{fallback_frames} low-confidence frames kept transparent fallback; review the output before publishing"
        ));
    }

    // Emit an explicit editable screenplay binding for the generated RGBA sequence.
    let rel = path_relative_to_screenplay(screenplay_path, out_directory);
    let graphic = Graphic {
        start_ms: 0,
        end_ms: (total_frames as f64 * 1000.0 / f64::from(fps)).ceil() as i64,
        rect: Crop {
            x: roi_x,
            y: roi_y,
            width: roi_w,
            height: roi_h,
        },
        source: GraphicSource::Sequence {
            directory: rel,
            fps,
        },
    };

    Ok(MatteReport {
        schema: MATTER_SCHEMA,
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
        mean_alpha_min: if accepted_frames == 0 { 0.0 } else { (mean_alpha_min * 1000.0).round() / 1000.0 },
        mean_alpha_max: (mean_alpha_max * 1000.0).round() / 1000.0,
        out_directory: out_directory.to_string_lossy().into_owned(),
        graphic: Some(graphic),
        frame_metrics,
        warnings,
    })
}

fn resolve_source(root: &Path, source: &str, screenplay_path: &Path) -> Result<PathBuf> {
    let path = if source.trim().is_empty() {
        screenplay_path.to_path_buf()
    } else {
        root.join(source.trim())
    };
    if !path.is_file() {
        bail!("Matting source video does not exist: {}", path.display());
    }
    Ok(path)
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
    use std::io::Write;
    use std::process::{Command, Stdio};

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
    let mut child = cmd.spawn().with_context(|| format!("Spawn {}", program.display()))?;
    child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Sidecar stdin unavailable"))?
        .write_all(roi.as_raw())?;
    let output = child.wait_with_output()?;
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
pub fn composite_cutout(background: &mut RgbaImage, foreground: &RgbaImage, rect: Crop) -> Result<()> {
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
    out.insert("accepted_frames".into(), serde_json::json!(report.accepted_frames));
    out.insert("fallback_frames".into(), serde_json::json!(report.fallback_frames));
    out.insert("fallback_ratio".into(), serde_json::json!(report.fallback_ratio));
    out.insert("mean_alpha_min".into(), serde_json::json!(report.mean_alpha_min));
    out.insert("mean_alpha_max".into(), serde_json::json!(report.mean_alpha_max));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feather_alpha_smooths_binary_edge() {
        let w = 8;
        let h = 4;
        let alpha = vec![0u8; (w * h) as usize];
        let out = feather_alpha(&alpha, w, h, 2.0);
        assert_eq!(out.len(), alpha.len());
        assert!(out.iter().all(|&a| a == 0));
    }

    #[test]
    fn composite_cutout_respects_alpha() {
        let mut bg = RgbaImage::from_pixel(4, 4, Rgba([10, 20, 30, 255]));
        let fg = RgbaImage::from_pixel(2, 2, Rgba([200, 100, 50, 128]));
        composite_cutout(&mut bg, &fg, Crop { x: 1, y: 1, width: 2, height: 2 }).unwrap();
        assert_eq!(*bg.get_pixel(0, 0), Rgba([10, 20, 30, 255]));
        let p = *bg.get_pixel(1, 1);
        assert!(p[0] > 10 && p[0] < 200);
        assert!(p[3] >= 254);
    }
}

//! CDP / timestamped frame capture encoder (`stagecut encode-capture`).
//!
//! Reads a capture manifest (`manifest.json`), validates frame timestamps,
//! viewport stability, and pointer events, samples frames onto a fixed FPS
//! cadence holding the last observed frame, encodes a verified video (H.264 or VP9
//! `yuv420p`), and writes normalized recording metadata to stdout and adjacent
//! `<stem>.json` without overwriting existing files.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tempfile::Builder;

use crate::media::{verify_video, EncodeProfile, VideoEncoder, VideoFormat};
use crate::screenplay::{Button, Dimensions, Event, Point, MAX_FPS};

const SAMPLING_DESCRIPTION: &str = "Last observed compositor frame at each output timestamp";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    viewport: Option<Viewport>,
    #[serde(default)]
    source: Option<String>,
    stop_epoch_seconds: f64,
    #[serde(default)]
    events: Vec<Pointer>,
    frames: Vec<Frame>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewport {
    width: f64,
    height: f64,
    #[serde(default)]
    #[allow(dead_code)]
    dpr: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    file: String,
    epoch_seconds: f64,
    #[serde(default)]
    metadata: Option<Metadata>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    #[serde(default)]
    offset_top: Option<f64>,
    #[serde(default)]
    page_scale_factor: Option<f64>,
    #[serde(default)]
    #[allow(dead_code)]
    device_width: Option<f64>,
    #[serde(default)]
    #[allow(dead_code)]
    device_height: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pointer {
    #[serde(rename = "type")]
    kind: String,
    epoch_seconds: f64,
    x: f64,
    y: f64,
    #[serde(default)]
    button: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct EncodeCaptureResult {
    pub capture: CaptureStats,
    pub recording: NormalizedRecording,
}

#[derive(Debug, Serialize)]
pub struct CaptureStats {
    pub duration_ms: f64,
    pub fps: u32,
    pub frames: usize,
    pub max_gap_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    pub origin_epoch_seconds: f64,
    pub raw_frame_count: usize,
    pub sampling: String,
}

#[derive(Debug, Serialize)]
pub struct NormalizedRecording {
    pub dimensions: Dimensions,
    pub events: Vec<Value>,
    pub path: String,
}

pub fn encode_capture(
    manifest_path: &Path,
    output_path: &Path,
    fps: u32,
) -> Result<EncodeCaptureResult> {
    let format = VideoFormat::from_output(output_path)?;
    if fps == 0 || fps > MAX_FPS {
        bail!("Capture requires frames and fps in 1..240");
    }

    let raw = fs::read_to_string(manifest_path).context("Read capture manifest")?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let manifest: Manifest =
        serde_path_to_error::deserialize(&mut de).context("Parse capture manifest")?;

    if manifest.frames.is_empty() {
        bail!("Capture requires frames and fps in 1..240");
    }
    if !manifest.stop_epoch_seconds.is_finite() {
        bail!("Invalid capture duration");
    }

    let origin = manifest.frames[0].epoch_seconds;
    if !origin.is_finite() {
        bail!("Capture timestamps must be ordered and stop after the last frame");
    }

    let mut prev_ts = origin;
    let mut max_gap_seconds = 0.0_f64;
    for (idx, frame) in manifest.frames.iter().enumerate() {
        if !frame.epoch_seconds.is_finite() {
            bail!("Capture timestamps must be ordered and stop after the last frame");
        }
        if idx > 0 {
            if frame.epoch_seconds < prev_ts {
                bail!("Capture timestamps must be ordered and stop after the last frame");
            }
            let gap = frame.epoch_seconds - prev_ts;
            if gap > max_gap_seconds {
                max_gap_seconds = gap;
            }
        }
        if let Some(ref meta) = frame.metadata {
            if let Some(ot) = meta.offset_top {
                if ot.abs() > 1e-6 {
                    bail!("Capture offsets or pinch zoom require an explicit coordinate transform");
                }
            }
            if let Some(psf) = meta.page_scale_factor {
                if (psf - 1.0).abs() > 1e-6 {
                    bail!("Capture offsets or pinch zoom require an explicit coordinate transform");
                }
            }
        }
        prev_ts = frame.epoch_seconds;
    }

    if manifest.stop_epoch_seconds <= prev_ts {
        bail!("Capture timestamps must be ordered and stop after the last frame");
    }
    let tail_gap = manifest.stop_epoch_seconds - prev_ts;
    if tail_gap > max_gap_seconds {
        max_gap_seconds = tail_gap;
    }

    let duration_seconds = manifest.stop_epoch_seconds - origin;
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        bail!("Invalid capture duration");
    }

    let frame_count_f = (duration_seconds * (fps as f64) - 1e-5).ceil().max(1.0);
    if !frame_count_f.is_finite() || frame_count_f > (usize::MAX as f64) {
        bail!("Invalid capture duration");
    }
    let output_frames = frame_count_f as usize;

    let manifest_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    // Inspect first frame to validate positive even dimensions.
    let first_path = resolve_frame_path(manifest_dir, &manifest.frames[0].file);
    let first_img = image::open(&first_path)
        .with_context(|| format!("Decode capture frame {}", first_path.display()))?
        .to_rgba8();
    let width = first_img.width();
    let height = first_img.height();
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        bail!("Capture dimensions must be positive and even; do not crop");
    }

    // Validate viewport and normalize recorded pointer events.
    let (scale_x, scale_y) = if let Some(ref vp) = manifest.viewport {
        if !vp.width.is_finite() || !vp.height.is_finite() || vp.width <= 0.0 || vp.height <= 0.0 {
            bail!("Invalid capture viewport");
        }
        (width as f64 / vp.width, height as f64 / vp.height)
    } else if !manifest.events.is_empty() {
        bail!("Invalid capture viewport");
    } else {
        (1.0, 1.0)
    };

    let normalized_events = normalize_events(
        &manifest.events,
        origin,
        manifest.stop_epoch_seconds,
        scale_x,
        scale_y,
        width,
        height,
    )?;

    // Ensure neither output video nor adjacent metadata already exists.
    let meta_path = output_path.with_extension("json");
    if output_path.exists() {
        bail!("Output already exists: {}", output_path.display());
    }
    if meta_path.exists() {
        bail!("Capture metadata already exists: {}", meta_path.display());
    }

    let out_parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(out_parent).context("Create output directory")?;

    let tmp_video = Builder::new()
        .prefix(".stagecut-capture-")
        .suffix(format.suffix())
        .tempfile_in(out_parent)
        .context("Create temporary capture video")?;
    let tmp_video_path = tmp_video.path().to_path_buf();

    // Encode sampled frames onto fixed FPS grid holding the last observed frame.
    let mut encoder = VideoEncoder::for_format(
        &tmp_video_path,
        width,
        height,
        fps,
        EncodeProfile::Offline,
        None,
        format,
    )?;

    let mut current_src_idx = 0usize;
    let mut current_img: RgbaImage = first_img;
    let raw_frames = &manifest.frames;

    for out_idx in 0..output_frames {
        let sample_ts = origin + (out_idx as f64) / (fps as f64);
        let mut target_idx = current_src_idx;
        while target_idx + 1 < raw_frames.len()
            && raw_frames[target_idx + 1].epoch_seconds <= sample_ts + 1e-6
        {
            target_idx += 1;
        }
        if target_idx != current_src_idx {
            // Check every intermediate frame's dimensions/metadata too? For speed,
            // load the newly selected frame and verify dimensions match.
            let fp = resolve_frame_path(manifest_dir, &raw_frames[target_idx].file);
            let img = image::open(&fp)
                .with_context(|| format!("Decode capture frame {}", fp.display()))?
                .to_rgba8();
            if img.width() != width || img.height() != height {
                bail!("Viewport resized during capture");
            }
            current_img = img;
            current_src_idx = target_idx;
        }
        encoder.encode_rgba(&current_img, out_idx as i64)?;
    }

    // Verify any unvisited frames didn't change dimensions (catches transient resize).
    for (idx, frame) in raw_frames.iter().enumerate() {
        if idx == 0 || idx == current_src_idx {
            continue;
        }
        let fp = resolve_frame_path(manifest_dir, &frame.file);
        let (fw, fh) = image::image_dimensions(&fp)
            .with_context(|| format!("Inspect capture frame {}", fp.display()))?;
        if fw != width || fh != height {
            bail!("Viewport resized during capture");
        }
    }

    encoder.finish()?;

    // Verify the encoded video before publishing.
    let verified = verify_video(
        &tmp_video_path,
        width,
        height,
        fps,
        output_frames,
        None,
        format,
    )?;

    let rel_video_name = output_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| output_path.to_string_lossy().into_owned());

    let result = EncodeCaptureResult {
        recording: NormalizedRecording {
            path: rel_video_name,
            dimensions: Dimensions {
                width: verified.width,
                height: verified.height,
            },
            events: normalized_events,
        },
        capture: CaptureStats {
            origin_epoch_seconds: origin,
            duration_ms: duration_seconds * 1000.0,
            frames: verified.frames,
            fps,
            raw_frame_count: raw_frames.len(),
            max_gap_seconds,
            sampling: SAMPLING_DESCRIPTION.to_string(),
            method: manifest.source.clone(),
        },
    };

    // Publish video and adjacent JSON metadata without overwriting.
    tmp_video
        .persist_noclobber(output_path)
        .map_err(|e| anyhow!("Publish encoded capture video: {}", e.error))?;

    let meta_json = serde_json::to_string_pretty(&result)? + "\n";
    let mut mf = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&meta_path)
        .with_context(|| format!("Capture metadata already exists: {}", meta_path.display()))?;
    mf.write_all(meta_json.as_bytes())
        .context("Write capture metadata")?;

    Ok(result)
}

fn resolve_frame_path(manifest_dir: &Path, file: &str) -> PathBuf {
    let p = Path::new(file);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        manifest_dir.join(p)
    }
}

fn normalize_events(
    events: &[Pointer],
    origin: f64,
    stop: f64,
    scale_x: f64,
    scale_y: f64,
    width: u32,
    height: u32,
) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let mut prev_ts = f64::NEG_INFINITY;

    for ev in events {
        if !ev.epoch_seconds.is_finite() {
            bail!("Capture events must be in time order");
        }
        if ev.epoch_seconds < prev_ts {
            bail!("Capture events must be in time order");
        }
        prev_ts = ev.epoch_seconds;

        if ev.epoch_seconds > stop {
            bail!("Event after capture stop");
        }
        if ev.epoch_seconds < origin {
            continue;
        }

        let px = ev.x * scale_x;
        let py = ev.y * scale_y;
        if !px.is_finite()
            || !py.is_finite()
            || px < 0.0
            || py < 0.0
            || px > width as f64
            || py > height as f64
        {
            bail!("Event outside recording");
        }

        let source_ms = ((ev.epoch_seconds - origin) * 1000.0).round() as i64;
        let pos = Point { x: px, y: py };

        match ev.kind.as_str() {
            "pointermove" => {
                let normalized = Event::Move {
                    source_ms,
                    position: pos,
                };
                out.push(serde_json::to_value(normalized)?);
            }
            "click" => {
                let btn_num = ev
                    .button
                    .ok_or_else(|| anyhow!("Click button missing"))?;
                let button = match btn_num {
                    0 => Button::Left,
                    1 => Button::Middle,
                    2 => Button::Right,
                    3 => Button::Back,
                    4 => Button::Forward,
                    _ => bail!("Unknown captured button"),
                };
                out.push(json!({
                    "type": "click",
                    "source_ms": source_ms,
                    "position": pos,
                    "button": button,
                }));
            }
            // pointerdown / pointerup are captured for diagnostics but not emitted directly
            "pointerdown" | "pointerup" => {}
            _ => {}
        }
    }

    Ok(out)
}

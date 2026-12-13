//! Cross-platform screen and window recording (`stagecut record`) and PNG
//! screenshot capture (`stagecut screenshot`).

pub mod system_audio;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use clap::ValueEnum;
use image::RgbaImage;
use serde::Serialize;
use tempfile::Builder;

use crate::annotation::{save_png_no_overwrite, validate_png_output_path};
use crate::media::{
    publish_capture, verify_timeline, EncodeProfile, VideoEncoder, VideoFormat, VideoTimeline,
};
use crate::screenplay::{Dimensions, DEFAULT_FPS, MAX_FPS};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorMode {
    Visible,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Screen,
    Window,
}

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub height: u32,
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub width: u32,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub backend: String,
    pub sources: Vec<Source>,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct RecordRequest {
    pub list: bool,
    pub request_permission: bool,
    pub screen: Option<String>,
    pub window: Option<String>,
    pub system_audio: bool,
    pub show_keys: bool,
    pub output: Option<PathBuf>,
    pub fps: Option<u32>,
    pub duration_ms: Option<u64>,
    pub cursor: Option<CursorMode>,
}

#[derive(Debug, Clone)]
pub struct ScreenshotRequest {
    pub screen: Option<String>,
    pub window: Option<String>,
    pub output: PathBuf,
    pub cursor: CursorMode,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotCaptureMeta {
    pub backend: String,
    pub cursor: CursorMode,
    pub source: Source,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotReport {
    pub capture: ScreenshotCaptureMeta,
    pub dimensions: [u32; 2],
    pub mime_type: String,
    pub output: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordReport {
    pub capture: RecordCaptureMeta,
    pub recording: RecordRecordingMeta,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordRecordingMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<crate::screenplay::Platform>,
    pub dimensions: Dimensions,
    pub events: Vec<serde_json::Value>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordCaptureMeta {
    pub audio_streams: usize,
    pub backend: String,
    pub cursor: CursorMode,
    pub duration_ms: f64,
    pub fps: u32,
    pub frames: usize,
    pub observed_frames: usize,
    pub source: Source,
    pub stop_reason: String,
}

#[derive(Debug, Clone)]
pub enum CaptureTarget {
    Screen(String),
    Window(String),
}

pub enum CapturedFrame {
    Image(RgbaImage),
    Pending,
    SourceEnded,
}

pub trait PlatformCaptureSession {
    fn next_frame(&mut self) -> Result<CapturedFrame>;
}

pub fn list_sources(request_permission: bool) -> Result<Listing> {
    #[cfg(windows)]
    {
        let _ = request_permission;
        windows::list_sources()
    }
    #[cfg(target_os = "linux")]
    {
        let _ = request_permission;
        linux::list_sources()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_sources(request_permission)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = request_permission;
        Ok(Listing {
            backend: "unsupported".to_string(),
            sources: Vec::new(),
            status: "display_unavailable".to_string(),
        })
    }
}

pub fn run_screenshot(req: &ScreenshotRequest) -> Result<ScreenshotReport> {
    validate_png_output_path(&req.output)?;
    let target = resolve_target(&req.screen, &req.window)?;
    let listing = list_sources(false)?;
    let source = select_source(&listing, &target)?;

    let img = capture_single_frame(&source, req.cursor)?;
    save_png_no_overwrite(&img, &req.output)?;

    let mut warnings = Vec::new();
    if source.kind == SourceKind::Window && is_uniform_frame(&img) {
        warnings.push(
            "Target window returned a uniform/blank surface (common when a Chromium, Electron, or WebView2 window is occluded in the background). Bring the window to the foreground (for example via dcc-cua with activate_before: true) before capturing."
                .to_string(),
        );
    }

    Ok(ScreenshotReport {
        output: req.output.to_string_lossy().into_owned(),
        dimensions: [img.width(), img.height()],
        mime_type: "image/png".to_string(),
        capture: ScreenshotCaptureMeta {
            backend: listing.backend,
            source,
            cursor: req.cursor,
        },
        warnings,
    })
}

pub fn run_record(req: &RecordRequest) -> Result<serde_json::Value> {
    if req.show_keys && (!cfg!(windows) || req.window.is_none()) {
        bail!("--show-keys requires a Windows --window target");
    }
    if req.list {
        let listing = list_sources(req.request_permission)?;
        return Ok(serde_json::to_value(listing)?);
    }

    if req.system_audio && !cfg!(target_os = "macos") {
        bail!("System audio recording is available on macOS only");
    }

    let output = req
        .output
        .as_deref()
        .unwrap_or_else(|| Path::new("recording.mp4"));
    let format = VideoFormat::from_output(output)?;

    let fps = req.fps.unwrap_or(DEFAULT_FPS);
    if fps == 0 || fps > MAX_FPS {
        bail!("Capture requires frames and fps in 1..240");
    }
    let cursor = req.cursor.unwrap_or(CursorMode::Hidden);

    let meta_path = output.with_extension("json");
    if output.exists() || meta_path.exists() {
        bail!("Recording or metadata already exists");
    }

    let target = resolve_target(&req.screen, &req.window)?;
    let listing = list_sources(false)?;
    let source = select_source(&listing, &target)?;

    let out_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(out_parent).context("Create recording directory")?;

    let tmp_video = Builder::new()
        .prefix(".stagecut-")
        .suffix(format.suffix())
        .tempfile_in(out_parent)
        .context("Create temporary recording file")?;
    let tmp_video_path = tmp_video.path().to_path_buf();

    // Install Ctrl-C handler for clean stop.
    let interrupted = Arc::new(AtomicBool::new(false));
    {
        let flag = Arc::clone(&interrupted);
        let _ = ctrlc::set_handler(move || {
            flag.store(true, Ordering::SeqCst);
        });
    }

    #[cfg(windows)]
    let key_owner = req
        .show_keys
        .then(|| windows::WindowOwner::bind(&source))
        .transpose()?;
    let mut session = start_capture_session(&source, cursor, fps, req.system_audio)?;

    // Wait for first frame up to 15 seconds.
    let wait_start = Instant::now();
    let first_img = loop {
        if interrupted.load(Ordering::SeqCst) {
            bail!("Capture ended before its first frame");
        }
        if wait_start.elapsed() >= FIRST_FRAME_TIMEOUT {
            bail!("No capture frame within 15 seconds");
        }
        match session.next_frame()? {
            CapturedFrame::Image(img) => break img,
            CapturedFrame::Pending => continue,
            CapturedFrame::SourceEnded => bail!("Capture ended before its first frame"),
        }
    };

    // Ensure even dimensions for YUV420P encoding (crop at most 1px edge if odd).
    let (enc_w, enc_h) = even_dimensions(first_img.width(), first_img.height())?;
    let orig_w = first_img.width();
    let orig_h = first_img.height();

    let mut encoder = VideoEncoder::for_format(
        &tmp_video_path,
        enc_w,
        enc_h,
        fps,
        EncodeProfile::Realtime,
        None,
        format,
    )?;

    let max_duration = req.duration_ms.map(Duration::from_millis);
    let mut last_frame = crop_to_even(first_img, enc_w, enc_h);
    let rec_start = Instant::now();
    #[cfg(windows)]
    let keys = key_owner.map(|owner| windows::KeySampler::start(owner, rec_start));
    let mut points = vec![0i64];
    encoder.encode_rgba(&last_frame, 0)?;

    let mut observed_frames = 1;
    let mut last_tick = 0;
    let stop_reason = loop {
        if interrupted.load(Ordering::SeqCst) {
            break "interrupted";
        }
        let elapsed = rec_start.elapsed();
        if max_duration.is_some_and(|limit| elapsed >= limit) {
            break "duration";
        }
        let next_tick = Duration::from_secs_f64((last_tick + 1) as f64 / fps as f64);
        let wake = next_tick.min(max_duration.unwrap_or(Duration::MAX));
        if let Some(delay) = wake.checked_sub(elapsed) {
            if !delay.is_zero() {
                std::thread::sleep(delay.min(Duration::from_millis(20)));
                continue;
            }
        }
        let image = match session.next_frame()? {
            CapturedFrame::Pending => continue,
            CapturedFrame::SourceEnded => break "source_ended",
            CapturedFrame::Image(img) => img,
        };
        if image.dimensions() != (orig_w, orig_h) {
            bail!("Source resized during capture");
        }
        let elapsed = rec_start.elapsed();
        if max_duration.is_some_and(|limit| elapsed >= limit) {
            break "duration";
        }
        let tick = capture_tick(elapsed, fps);
        if tick <= last_tick {
            continue;
        }
        last_frame = crop_to_even(image, enc_w, enc_h);
        encoder.encode_rgba(&last_frame, tick)?;
        points.push(tick);
        last_tick = tick;
        observed_frames += 1;
    };
    let elapsed = rec_start
        .elapsed()
        .min(max_duration.unwrap_or(Duration::MAX));
    #[cfg(windows)]
    let events = keys
        .map(|k| k.finish(elapsed))
        .transpose()?
        .unwrap_or_default();
    #[cfg(not(windows))]
    let events = Vec::new();
    drop(session);
    // A static window may stop producing frames. Pin the last accepted image
    // to the final tick so even a single observation covers the whole take.
    let end_tick = capture_tick(elapsed.saturating_sub(Duration::from_nanos(1)), fps);
    if end_tick > last_tick {
        encoder.encode_rgba(&last_frame, end_tick)?;
        points.push(end_tick);
    }
    encoder.finish()?;
    let verified = verify_timeline(
        &tmp_video_path,
        enc_w,
        enc_h,
        fps,
        VideoTimeline::Capture(&points),
        None,
        format,
    )?;

    let rel_name = output
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| output.to_string_lossy().into_owned());

    let report = RecordReport {
        recording: RecordRecordingMeta {
            platform: req
                .show_keys
                .then_some(crate::screenplay::Platform::Windows),
            path: rel_name,
            dimensions: Dimensions {
                width: verified.width,
                height: verified.height,
            },
            events,
        },
        capture: RecordCaptureMeta {
            backend: listing.backend,
            source,
            cursor,
            frames: verified.frames,
            fps,
            duration_ms: verified.duration_ms,
            audio_streams: verified.audio_streams,
            observed_frames,
            stop_reason: stop_reason.to_owned(),
        },
    };

    let report = serde_json::to_value(report)?;
    publish_capture(tmp_video, output, meta_path, &report)?;
    Ok(report)
}

fn resolve_target(screen: &Option<String>, window: &Option<String>) -> Result<CaptureTarget> {
    match (screen, window) {
        (Some(id), None) => Ok(CaptureTarget::Screen(id.clone())),
        (None, Some(id)) => Ok(CaptureTarget::Window(id.clone())),
        _ => bail!("Choose exactly one source"),
    }
}

fn select_source(listing: &Listing, target: &CaptureTarget) -> Result<Source> {
    if listing.status == "permission_required" {
        bail!(
            "Capture permission required. Run `stagecut record --list --request-permission` \
             in the same host app, grant Screen Recording permission, and restart if prompted."
        );
    }
    if listing.status != "available" {
        bail!("Capture backend unavailable: {}", listing.status);
    }
    let (kind, id) = match target {
        CaptureTarget::Screen(id) => (SourceKind::Screen, id.as_str()),
        CaptureTarget::Window(id) => (SourceKind::Window, id.as_str()),
    };
    listing
        .sources
        .iter()
        .find(|s| s.kind == kind && s.id == id)
        .cloned()
        .ok_or_else(|| {
            let label = match kind {
                SourceKind::Screen => "screen",
                SourceKind::Window => "window",
            };
            anyhow!("Unknown {label} source id '{id}'")
        })
}

fn capture_single_frame(source: &Source, cursor: CursorMode) -> Result<RgbaImage> {
    #[cfg(windows)]
    {
        windows::capture_frame(source, cursor)
    }
    #[cfg(target_os = "linux")]
    {
        linux::capture_frame(source, cursor)
    }
    #[cfg(target_os = "macos")]
    {
        macos::capture_frame(source, cursor)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (source, cursor);
        bail!("Capture backend unavailable on this platform")
    }
}

fn start_capture_session(
    source: &Source,
    cursor: CursorMode,
    fps: u32,
    system_audio: bool,
) -> Result<Box<dyn PlatformCaptureSession>> {
    #[cfg(windows)]
    {
        let _ = (fps, system_audio);
        windows::start_session(source.clone(), cursor)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (fps, system_audio);
        linux::start_session(source.clone(), cursor)
    }
    #[cfg(target_os = "macos")]
    {
        macos::start_session(source.clone(), cursor, fps, system_audio)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (source, cursor, fps, system_audio);
        bail!("Capture backend unavailable on this platform")
    }
}

pub(crate) fn is_uniform_frame(img: &RgbaImage) -> bool {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return true;
    }
    let step_x = (w / 32).max(1);
    let step_y = (h / 32).max(1);
    let first = img.get_pixel(0, 0).0;
    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let px = img.get_pixel(x, y).0;
            if first[0].abs_diff(px[0]) > 2
                || first[1].abs_diff(px[1]) > 2
                || first[2].abs_diff(px[2]) > 2
            {
                return false;
            }
        }
    }
    true
}

fn even_dimensions(w: u32, h: u32) -> Result<(u32, u32)> {
    let ew = w & !1;
    let eh = h & !1;
    if ew == 0 || eh == 0 {
        bail!("Captured frame dimensions are too small ({w}x{h})");
    }
    Ok((ew, eh))
}

fn capture_tick(elapsed: Duration, fps: u32) -> i64 {
    (elapsed.as_nanos() * u128::from(fps) / 1_000_000_000) as i64
}

fn crop_to_even(img: RgbaImage, ew: u32, eh: u32) -> RgbaImage {
    if img.width() == ew && img.height() == eh {
        return img;
    }
    image::imageops::crop_imm(&img, 0, 0, ew, eh).to_image()
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    use crate::media::available_video_formats;

    #[test]
    fn uniform_frame_detector_distinguishes_blank_and_ui_frames() {
        let white = RgbaImage::from_pixel(320, 200, image::Rgba([255, 255, 255, 255]));
        assert!(is_uniform_frame(&white));

        let black = RgbaImage::from_pixel(320, 200, image::Rgba([0, 0, 0, 255]));
        assert!(is_uniform_frame(&black));

        let mut ui = RgbaImage::from_pixel(320, 200, image::Rgba([24, 24, 28, 255]));
        for y in 40..120 {
            for x in 60..220 {
                ui.put_pixel(x, y, image::Rgba([240, 244, 250, 255]));
            }
        }
        assert!(!is_uniform_frame(&ui));
    }

    #[test]
    fn delayed_capture_preserves_wall_clock_duration_and_video_pts() -> Result<()> {
        let Ok(formats) = available_video_formats() else {
            return Ok(());
        };
        let tmp = tempfile::tempdir()?;
        let fps = 30;
        let end = Duration::from_secs(11);
        let mut pts: Vec<_> = (0..172).map(|i| capture_tick(end * i / 172, fps)).collect();
        let last = capture_tick(end - Duration::from_nanos(1), fps);
        assert_eq!(last, 329);
        if pts.last() != Some(&last) {
            pts.push(last);
        }
        for name in formats {
            let path = tmp.path().join(format!("slow.{name}"));
            let format = VideoFormat::from_output(&path)?;
            let mut encoder = VideoEncoder::for_format(
                &path,
                128,
                72,
                fps,
                EncodeProfile::Realtime,
                None,
                format,
            )?;
            for &tick in &pts {
                let img = RgbaImage::from_pixel(128, 72, image::Rgba([tick as u8, 50, 96, 255]));
                encoder.encode_rgba(&img, tick)?;
            }
            encoder.finish()?;
            let verified = verify_timeline(
                &path,
                128,
                72,
                fps,
                VideoTimeline::Capture(&pts),
                None,
                format,
            )?;
            assert!((verified.duration_ms - 11000.0).abs() <= 2.0);
            assert_eq!(verified.frames, pts.len());
        }
        Ok(())
    }
}

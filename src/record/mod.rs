//! Cross-platform screen and window recording (`stagecut record`) and PNG
//! screenshot capture (`stagecut screenshot`).

pub mod environment;
#[cfg(any(windows, test))]
mod fit;
pub mod system_audio;

pub use environment::{detect_capture_environment, CaptureEnvironment};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<CaptureEnvironment>,
}

#[derive(Debug, Clone)]
pub struct RecordRequest {
    pub list: bool,
    pub request_permission: bool,
    pub screen: Option<String>,
    pub window: Option<String>,
    pub system_audio: bool,
    pub show_keys: bool,
    pub show_pointer: bool,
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
    pub runtime: crate::update::RuntimeInfo,
    pub audio_streams: usize,
    pub backend: String,
    pub capture_mode: String,
    pub cursor: CursorMode,
    pub duplicated_frames: usize,
    pub duration_ms: f64,
    pub effective_capture_fps: f64,
    pub fps: u32,
    pub frames: usize,
    pub observed_frames: usize,
    pub source: Source,
    pub stop_reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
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
    fn capture_mode(&self) -> &'static str {
        "default"
    }
    /// Returns `true` when the backend is event-driven (such as WGC) and blocks
    /// internally waiting for compositor frames rather than polling immediately.
    fn is_event_driven(&self) -> bool {
        false
    }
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
            environment: Some(detect_capture_environment()),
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
    record_impl(req, false)
}

/// Keep a Windows window centered in the initial video frame as its client
/// area changes. The existing recording API keeps its strict geometry checks.
pub fn run_resizable_window_record(req: &RecordRequest) -> Result<serde_json::Value> {
    if !cfg!(windows) || req.window.is_none() || req.screen.is_some() || req.list {
        bail!("--follow-window-resize requires a Windows --window target");
    }
    if req.show_pointer {
        bail!("--show-pointer requires a fixed window coordinate space");
    }
    record_impl(req, true)
}

fn record_impl(req: &RecordRequest, follow_window_resize: bool) -> Result<serde_json::Value> {
    if req.show_keys && (!cfg!(windows) || req.window.is_none()) {
        bail!("--show-keys requires a Windows --window target");
    }
    if req.show_pointer && (!cfg!(windows) || req.window.is_none()) {
        bail!("--show-pointer requires a Windows --window target");
    }
    if req.list {
        let listing = list_sources(req.request_permission)?;
        let mut report = serde_json::to_value(listing)?;
        report["runtime"] = serde_json::to_value(crate::update::runtime_info())?;
        return Ok(report);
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
    let _high_res_timer = windows::HighResTimerGuard::acquire();

    let env_report = detect_capture_environment();

    #[cfg(windows)]
    let window_owner = (req.show_keys || req.show_pointer)
        .then(|| windows::WindowOwner::bind(&source))
        .transpose()?;

    // Decouple frame capture from encoding onto a dedicated thread so:
    // 1. OS/COM/GDI session objects remain pinned to a single owning thread.
    // 2. Capture and H.264/VP9 encoding run in parallel (pipeline latency =
    //    max(T_cap, T_enc) instead of T_cap + T_enc).
    // 3. Event-driven backends (such as WGC on static windows) never starve
    //    the encoder into emitting sparse 1-5 fps VFR files; the encoder
    //    emits a steady CFR stream holding the latest observed frame.
    struct SharedCaptureState {
        latest: Option<RgbaImage>,
        seq: usize,
        observed_frames: usize,
        source_ended: bool,
        error: Option<String>,
    }

    let shared = Arc::new(Mutex::new(SharedCaptureState {
        latest: None,
        seq: 0,
        observed_frames: 0,
        source_ended: false,
        error: None,
    }));
    let stop_capture = Arc::new(AtomicBool::new(false));
    let (init_tx, init_rx) =
        std::sync::mpsc::sync_channel::<Result<(RgbaImage, &'static str)>>(1);

    let cap_source = source.clone();
    let cap_interrupted = Arc::clone(&interrupted);
    let cap_stop = Arc::clone(&stop_capture);
    let cap_shared = Arc::clone(&shared);
    let cap_system_audio = req.system_audio;
    let capture_thread = std::thread::Builder::new()
        .name("stagecut-capture".to_string())
        .spawn(move || {
            let mut session = match start_capture_session(
                &cap_source,
                cursor,
                fps,
                cap_system_audio,
                follow_window_resize,
            ) {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                    return;
                }
            };
            let capture_mode = session.capture_mode();
            let wait_start = Instant::now();
            let first_img = loop {
                if cap_interrupted.load(Ordering::SeqCst) || cap_stop.load(Ordering::SeqCst) {
                    let _ = init_tx.send(Err(anyhow!("Capture ended before its first frame")));
                    return;
                }
                if wait_start.elapsed() >= FIRST_FRAME_TIMEOUT {
                    let _ = init_tx.send(Err(anyhow!("No capture frame within 15 seconds")));
                    return;
                }
                match session.next_frame() {
                    Ok(CapturedFrame::Image(img)) => break img,
                    Ok(CapturedFrame::Pending) => continue,
                    Ok(CapturedFrame::SourceEnded) => {
                        let _ = init_tx.send(Err(anyhow!("Capture ended before its first frame")));
                        return;
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                }
            };

            let orig_dims = first_img.dimensions();
            let Ok((enc_w, enc_h)) = even_dimensions(orig_dims.0, orig_dims.1) else {
                let _ = init_tx.send(Err(anyhow!(
                    "Captured frame dimensions are too small ({}x{})",
                    orig_dims.0,
                    orig_dims.1
                )));
                return;
            };
            {
                let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                st.observed_frames = 1;
            }
            if init_tx.send(Ok((first_img, capture_mode))).is_err() {
                return;
            }

            let event_driven = session.is_event_driven();
            let capture_interval = Duration::from_secs_f64(1.0 / fps as f64);
            let mut next_poll_at = Instant::now() + capture_interval;

            while !cap_stop.load(Ordering::SeqCst) && !cap_interrupted.load(Ordering::SeqCst) {
                if !event_driven {
                    let now = Instant::now();
                    if let Some(delay) = next_poll_at.checked_duration_since(now) {
                        std::thread::sleep(delay.min(Duration::from_millis(8)));
                        continue;
                    }
                    next_poll_at = (next_poll_at + capture_interval).max(now + capture_interval / 4);
                }
                match session.next_frame() {
                    Ok(CapturedFrame::Pending) => continue,
                    Ok(CapturedFrame::SourceEnded) => {
                        let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                        st.source_ended = true;
                        break;
                    }
                    Ok(CapturedFrame::Image(img)) => {
                        if img.dimensions() != orig_dims {
                            let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                            st.error = Some("Source resized during capture".to_string());
                            break;
                        }
                        let even = crop_to_even(img, enc_w, enc_h);
                        let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                        st.latest = Some(even);
                        st.seq += 1;
                        st.observed_frames += 1;
                    }
                    Err(e) => {
                        let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                        st.error = Some(e.to_string());
                        break;
                    }
                }
            }
        })
        .context("Spawn capture worker thread")?;

    // Ensure the capture worker is always signaled and joined even on early errors.
    struct CaptureWorkerGuard {
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }
    impl CaptureWorkerGuard {
        fn stop_and_join(&mut self) -> Result<()> {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                handle.join().map_err(|_| anyhow!("Capture worker stopped unexpectedly"))?;
            }
            Ok(())
        }
    }
    impl Drop for CaptureWorkerGuard {
        fn drop(&mut self) {
            let _ = self.stop_and_join();
        }
    }
    let mut worker_guard = CaptureWorkerGuard {
        stop: Arc::clone(&stop_capture),
        handle: Some(capture_thread),
    };

    let (first_img, capture_mode) = match init_rx.recv() {
        Ok(res) => res?,
        Err(_) => bail!("Capture worker exited before delivering its first frame"),
    };

    // Ensure even dimensions for YUV420P encoding (crop at most 1px edge if odd).
    let (enc_w, enc_h) = even_dimensions(first_img.width(), first_img.height())?;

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
    let keys = req
        .show_keys
        .then(|| window_owner.map(|owner| windows::KeySampler::start(owner, rec_start)))
        .flatten();
    #[cfg(windows)]
    let pointer = req
        .show_pointer
        .then(|| {
            window_owner
                .map(|owner| windows::PointerSampler::start(owner, rec_start, enc_w, enc_h, req.show_keys))
        })
        .flatten();

    let mut points = vec![0i64];
    encoder.encode_rgba(&last_frame, 0)?;
    // The capture worker can overwrite an unconsumed frame. Check what
    // actually reached the encoder as well as the unpadded WGC client.
    let windows_window = cfg!(windows) && source.kind == SourceKind::Window;
    let mut content_encoded = !windows_window || !is_uniform_frame(&last_frame);

    let mut next_frame_idx: i64 = 1;
    let mut last_seq: usize = 0;
    let mut duplicated_frames: usize = 0;
    let mut fatal_capture_error: Option<String> = None;

    let stop_reason = loop {
        if interrupted.load(Ordering::SeqCst) {
            break "interrupted";
        }
        let elapsed = rec_start.elapsed();
        if max_duration.is_some_and(|limit| elapsed >= limit) {
            break "duration";
        }

        let target_time = Duration::from_secs_f64(next_frame_idx as f64 / fps as f64);
        let wake = target_time.min(max_duration.unwrap_or(Duration::MAX));
        if let Some(delay) = wake.checked_sub(elapsed) {
            if !delay.is_zero() {
                std::thread::sleep(delay.min(Duration::from_millis(8)));
                continue;
            }
        }

        let now_elapsed = rec_start.elapsed();
        if max_duration.is_some_and(|limit| now_elapsed >= limit) {
            break "duration";
        }

        let (fresh_frame, source_ended, cap_err) = {
            let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
            // A failed worker must not turn an open-ended take into an
            // endless stream of duplicate frames.
            if !st.source_ended && st.error.is_none()
                && worker_guard.handle.as_ref().is_some_and(|h| h.is_finished())
                && !interrupted.load(Ordering::SeqCst)
            {
                bail!("Capture worker stopped unexpectedly");
            }
            let err = st.error.take();
            let frame = if st.seq > last_seq {
                last_seq = st.seq;
                st.latest.take()
            } else {
                None
            };
            (frame, st.source_ended, err)
        };

        if let Some(err) = cap_err {
            fatal_capture_error = Some(err);
            break "error";
        }

        if fresh_frame.is_none() && source_ended {
            break "source_ended";
        }

        // Advance CFR frame indices up to the current wall-clock tick. Fill any
        // missed intermediate ticks with the previous frame first so a newly
        // arrived image is never placed before its capture timestamp, and check
        // interruption/duration between frames.
        let target_tick = capture_tick(now_elapsed, fps).max(next_frame_idx);
        let mut tick = next_frame_idx;
        let mut interrupted_during_catchup = false;
        while tick < target_tick {
            if interrupted.load(Ordering::SeqCst) {
                interrupted_during_catchup = true;
                break;
            }
            encoder.encode_rgba(&last_frame, tick)?;
            points.push(tick);
            duplicated_frames += 1;
            tick += 1;
        }
        if interrupted_during_catchup {
            next_frame_idx = tick;
            break "interrupted";
        }
        if let Some(img) = fresh_frame {
            last_frame = img;
        } else {
            duplicated_frames += 1;
        }
        encoder.encode_rgba(&last_frame, target_tick)?;
        content_encoded = content_encoded || !is_uniform_frame(&last_frame);
        points.push(target_tick);
        next_frame_idx = target_tick + 1;
    };

    // Freeze the event cutoff and CFR endpoint before backend teardown.
    // Joining a pending capture can otherwise add a frozen tail and late clicks.
    let elapsed = rec_start.elapsed().min(max_duration.unwrap_or(Duration::MAX));
    stop_capture.store(true, Ordering::SeqCst);
    #[cfg(windows)]
    let events = {
        // Stop sampling before joining the capture backend. A late release
        // could otherwise upgrade an earlier click to a double click.
        let mut combined = pointer
            .map(|p| p.finish(elapsed))
            .transpose()?
            .unwrap_or_default();
        if let Some(k) = keys {
            let mut shortcuts = k.finish(elapsed)?;
            shortcuts.append(&mut combined);
            combined = shortcuts;
        }
        combined.sort_by_key(|e| e["source_ms"].as_u64().unwrap_or(0));
        combined
    };
    #[cfg(not(windows))]
    let events = Vec::new();
    worker_guard.stop_and_join()?;

    if fatal_capture_error.is_none() {
        fatal_capture_error = shared.lock().unwrap_or_else(|e| e.into_inner()).error.take();
    }
    if let Some(err) = fatal_capture_error {
        bail!("{err}");
    }

    let (observed_frames, window_destroyed) = {
        let st = shared.lock().unwrap_or_else(|e| e.into_inner());
        // A Windows window session emits SourceEnded only on confirmed
        // destruction. Also report it when the duration limit raced the worker.
        (st.observed_frames.max(1), windows_window && st.source_ended)
    };
    let end_warning = window_end_warning(window_destroyed, content_encoded)?;

    // Fill any remaining ticks up to the exact wall-clock stop time so the
    // verified duration matches elapsed wall-clock time at constant fps.
    let end_tick = capture_tick(elapsed.saturating_sub(Duration::from_nanos(1)), fps);
    while next_frame_idx <= end_tick {
        encoder.encode_rgba(&last_frame, next_frame_idx)?;
        points.push(next_frame_idx);
        duplicated_frames += 1;
        next_frame_idx += 1;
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

    let effective_capture_fps = if verified.duration_ms > 0.0 {
        ((observed_frames as f64) / (verified.duration_ms / 1000.0) * 10.0).round() / 10.0
    } else {
        0.0
    };
    let mut warnings = environment::capture_degradation_warnings(
        &env_report,
        capture_mode,
        fps,
        effective_capture_fps,
        verified.duration_ms,
    );
    warnings.extend(end_warning);

    let rel_name = output
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| output.to_string_lossy().into_owned());

    let report = RecordReport {
        recording: RecordRecordingMeta {
            platform: (req.show_keys || req.show_pointer)
                .then_some(crate::screenplay::Platform::Windows),
            path: rel_name,
            dimensions: Dimensions {
                width: verified.width,
                height: verified.height,
            },
            events,
        },
        capture: RecordCaptureMeta {
            runtime: crate::update::runtime_info(),
            backend: listing.backend,
            capture_mode: capture_mode.to_string(),
            source,
            cursor,
            duplicated_frames,
            effective_capture_fps,
            frames: verified.frames,
            fps,
            duration_ms: verified.duration_ms,
            audio_streams: verified.audio_streams,
            observed_frames,
            stop_reason: stop_reason.to_owned(),
            warnings,
        },
    };

    let mut report = serde_json::to_value(report)?;
    if follow_window_resize {
        report["capture"]["window_resize"] = "fit".into();
    }
    publish_capture(tmp_video, output, meta_path, &report)?;
    Ok(report)
}

fn window_end_warning(destroyed: bool, content_encoded: bool) -> Result<Option<String>> {
    if !destroyed {
        return Ok(None);
    }
    if !content_encoded {
        bail!("Window destroyed before a non-blank frame reached the encoder");
    }
    Ok(Some(
        "The selected window was destroyed. Recording stopped at the last verified window frame."
            .into(),
    ))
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
    follow_window_resize: bool,
) -> Result<Box<dyn PlatformCaptureSession>> {
    #[cfg(not(windows))]
    let _ = follow_window_resize;
    #[cfg(windows)]
    {
        let _ = (fps, system_audio);
        windows::start_session(source.clone(), cursor, follow_window_resize)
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
    fn window_destruction_requires_encoded_content_and_reports_early_stop() {
        assert!(window_end_warning(true, false).is_err());
        assert!(window_end_warning(true, true).unwrap().unwrap().contains("destroyed"));
        assert_eq!(window_end_warning(false, false).unwrap(), None);
    }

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

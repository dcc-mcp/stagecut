//! Cross-platform screen and window recording (`stagecut record`) and PNG
//! screenshot capture (`stagecut screenshot`).

mod control;
pub mod environment;
#[cfg(any(windows, test))]
mod fit;
pub mod system_audio;
mod timeline;
mod worker;

pub use environment::{detect_capture_environment, CaptureEnvironment};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
use timeline::{FrameQueue, Outcome, VideoFrames, WorkerExit};
use worker::{CaptureWorker, SHUTDOWN_BUDGET};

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
    pub status_file: Option<PathBuf>,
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

enum RecordingPlan {
    Selected(RecordingTarget),
    #[cfg(windows)]
    WaitForWindow {
        id: String,
        budget: Duration,
    },
}

type StartupGap = (Instant, &'static str);

struct RecordingTarget {
    source: Source,
    backend: String,
    startup_gap: Option<StartupGap>,
    #[cfg(windows)]
    window_owner: Option<windows::WindowOwner>,
}

impl RecordingTarget {
    fn startup_frame(
        &mut self,
        session: &mut dyn PlatformCaptureSession,
        restore_budget: Option<Duration>,
    ) -> Result<CapturedFrame> {
        let Some(budget) = restore_budget else {
            return session.next_frame();
        };
        let remaining = || {
            let elapsed = self
                .startup_gap
                .map_or(Duration::ZERO, |(at, _)| at.elapsed());
            if elapsed >= budget {
                bail!(
                    "No verified window frame within {} ms of suspension",
                    budget.as_millis()
                );
            }
            Ok(budget - elapsed)
        };
        remaining()?;
        let result = session.next_frame();
        #[cfg(not(windows))]
        remaining()?;
        #[cfg(windows)]
        {
            let time_left = remaining()?;
            if let Some(pause) = result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<windows::restore::Paused>())
            {
                self.startup_gap.get_or_insert((Instant::now(), pause.0));
                std::thread::sleep(Duration::from_millis(8).min(time_left));
                return Ok(CapturedFrame::Pending);
            }
        }
        result
    }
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
    /// Backends that fit a window into a canvas can reject blank client
    /// frames even when the surrounding padding would look like content.
    fn has_content(&self) -> bool {
        true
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
    run_record_with_ready(req, false, |_| {})
}

/// Keep a Windows window centered in the initial video frame as its client
/// area changes. The existing recording API keeps its strict geometry checks.
pub fn run_resizable_window_record(req: &RecordRequest) -> Result<serde_json::Value> {
    run_record_with_ready(req, true, |_| {})
}

/// Notify a controller once the first verified frame has reached the encoder.
/// A listing, failed startup or already-ended take never signals readiness.
pub fn run_record_with_ready(
    req: &RecordRequest,
    follow_window_resize: bool,
    on_ready: impl FnOnce(serde_json::Value),
) -> Result<serde_json::Value> {
    run_record_with_window_options(req, follow_window_resize, None, on_ready)
}

/// An explicit restore budget enables bounded waits on one pinned WGC window.
/// Existing callers keep strict startup, visibility and shutdown semantics.
pub fn run_record_with_window_options(
    req: &RecordRequest,
    follow_window_resize: bool,
    window_restore_ms: Option<u64>,
    on_ready: impl FnOnce(serde_json::Value),
) -> Result<serde_json::Value> {
    run_record_observed(
        req,
        follow_window_resize,
        window_restore_ms,
        on_ready,
        |_| {},
    )
}

/// Progress messages are diagnostics, never proof that an output was saved.
pub fn run_record_observed(
    req: &RecordRequest,
    follow_window_resize: bool,
    window_restore_ms: Option<u64>,
    on_ready: impl FnOnce(serde_json::Value),
    on_progress: impl FnMut(serde_json::Value),
) -> Result<serde_json::Value> {
    if req.list {
        if req.status_file.is_some() {
            bail!("--status-file cannot be used with --list");
        }
        return run_record_observed_inner(
            req,
            follow_window_resize,
            window_restore_ms,
            on_ready,
            on_progress,
        );
    }
    let recording_id = format!(
        "stagecut-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let mut status = req
        .status_file
        .as_deref()
        .map(|path| LifecycleStatus::create(path, &recording_id))
        .transpose()?;
    if let Some(status) = status.as_mut() {
        status.write(
            "starting",
            serde_json::json!({
                "recording_id": recording_id,
                "pid": std::process::id(),
                "follow_window_resize": follow_window_resize,
            }),
        )?;
    }
    let result = run_record_observed_inner(
        req,
        follow_window_resize,
        window_restore_ms,
        |ready| {
            if let Some(status) = status.as_mut() {
                let _ = status.write(
                    "ready",
                    serde_json::json!({
                        "recording_id": recording_id,
                        "ready": true,
                        "timing_origin": "first_verified_frame",
                        "details": ready,
                    }),
                );
            }
            on_ready(ready);
        },
        on_progress,
    );
    match result {
        Ok(mut report) => {
            report["capture"]["recording_id"] = recording_id.clone().into();
            if let Some(status) = status.as_mut() {
                status.write(
                    "stopped",
                    serde_json::json!({
                        "recording_id": recording_id,
                        "report": report,
                    }),
                )?;
            }
            Ok(report)
        }
        Err(error) => {
            if let Some(status) = status.as_mut() {
                let _ = status.write(
                    "failed",
                    serde_json::json!({
                        "recording_id": recording_id,
                        "error": error.to_string(),
                    }),
                );
            }
            Err(error)
        }
    }
}

struct LifecycleStatus {
    file: fs::File,
}

impl LifecycleStatus {
    fn create(path: &Path, recording_id: &str) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("Create StageCut status directory {}", parent.display())
                })?;
            }
        }
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .with_context(|| format!("Create StageCut status file {}", path.display()))?;
        writeln!(
            file,
            "{}",
            serde_json::json!({
                "schema": "stagecut-recording-status-v1",
                "event": "created",
                "recording_id": recording_id,
            })
        )?;
        file.sync_data()?;
        Ok(Self { file })
    }

    fn write(&mut self, event: &str, details: serde_json::Value) -> Result<()> {
        let mut row = match details {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        row.insert("schema".into(), "stagecut-recording-status-v1".into());
        row.insert("event".into(), event.into());
        row.insert(
            "written_unix_ms".into(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX)
                .into(),
        );
        writeln!(self.file, "{}", serde_json::Value::Object(row))?;
        self.file.sync_data()?;
        Ok(())
    }
}

fn run_record_observed_inner(
    req: &RecordRequest,
    follow_window_resize: bool,
    window_restore_ms: Option<u64>,
    on_ready: impl FnOnce(serde_json::Value),
    mut on_progress: impl FnMut(serde_json::Value),
) -> Result<serde_json::Value> {
    let setup_start = Instant::now();
    if let Some(ms) = window_restore_ms {
        if !cfg!(windows) || req.window.is_none() || req.screen.is_some() || req.list {
            bail!("--window-restore-ms requires a Windows --window target");
        }
        if !(1..=30_000).contains(&ms) {
            bail!("--window-restore-ms must be in 1..=30000");
        }
    }
    let restore_budget = window_restore_ms.map(Duration::from_millis);
    if follow_window_resize
        && (!cfg!(windows) || req.window.is_none() || req.screen.is_some() || req.list)
    {
        bail!("--follow-window-resize requires a Windows --window target");
    }
    if follow_window_resize && req.show_pointer {
        bail!("--show-pointer requires a fixed window coordinate space");
    }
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
    // The ordinary listing intentionally omits hidden windows. Opt-in
    // startup binds the exact native ID on the capture thread before waiting.
    let plan = match (&target, restore_budget) {
        #[cfg(windows)]
        (CaptureTarget::Window(id), Some(budget)) => RecordingPlan::WaitForWindow {
            id: id.clone(),
            budget,
        },
        _ => {
            let listing = list_sources(false)?;
            let source = select_source(&listing, &target)?;
            RecordingPlan::Selected(RecordingTarget {
                #[cfg(windows)]
                window_owner: (req.show_keys || req.show_pointer)
                    .then(|| windows::WindowOwner::bind(&source))
                    .transpose()?,
                source,
                backend: listing.backend,
                startup_gap: None,
            })
        }
    };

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

    let controls = control::RecordingControl::install()?;
    let interrupted = controls.interrupted();

    #[cfg(windows)]
    let _high_res_timer = windows::HighResTimerGuard::acquire();

    let env_report = detect_capture_environment();

    // Decouple frame capture from encoding onto a dedicated thread so:
    // 1. OS/COM/GDI session objects remain pinned to a single owning thread.
    // 2. Capture and H.264/VP9 encoding run in parallel (pipeline latency =
    //    max(T_cap, T_enc) instead of T_cap + T_enc).
    // 3. Event-driven backends (such as WGC on static windows) never starve
    //    the encoder into emitting sparse 1-5 fps VFR files; the encoder
    //    holds the latest observed frame only outside reported window gaps.
    let max_duration = req.duration_ms.map(Duration::from_millis);
    let windows_window = cfg!(windows) && matches!(target, CaptureTarget::Window(_));
    let shared = Arc::new(Mutex::new(FrameQueue::default()));
    let stop_capture = Arc::new(AtomicBool::new(false));
    let (init_tx, init_rx) = std::sync::mpsc::sync_channel(1);

    let cap_interrupted = Arc::clone(&interrupted);
    let cap_stop = Arc::clone(&stop_capture);
    let cap_shared = Arc::clone(&shared);
    let cap_system_audio = req.system_audio;
    let startup_deadline =
        Instant::now() + FIRST_FRAME_TIMEOUT + restore_budget.unwrap_or_default();
    let capture_thread = std::thread::Builder::new()
        .name("stagecut-capture".to_string())
        .spawn(move || {
            let open = match plan {
                RecordingPlan::Selected(selected) => start_capture_session(
                    &selected.source,
                    cursor,
                    fps,
                    cap_system_audio,
                    follow_window_resize,
                )
                .map(|session| (session, selected)),
                #[cfg(windows)]
                RecordingPlan::WaitForWindow { id, budget } => windows::restore::open(
                    &id,
                    cursor,
                    follow_window_resize,
                    budget,
                    &cap_interrupted,
                ),
            };
            let (mut session, mut selected) = match open {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                    return;
                }
            };
            let capture_mode = session.capture_mode();
            let wait_start = Instant::now();
            let (first_img, orig_dims, rec_start, first_wall) = loop {
                if cap_interrupted.get().is_some() || cap_stop.load(Ordering::SeqCst) {
                    let _ = init_tx.send(Err(anyhow!("Capture ended before its first frame")));
                    return;
                }
                if selected.startup_gap.is_none() && wait_start.elapsed() >= FIRST_FRAME_TIMEOUT {
                    let _ = init_tx.send(Err(anyhow!("No capture frame within 15 seconds")));
                    return;
                }
                match selected.startup_frame(session.as_mut(), restore_budget) {
                    Ok(CapturedFrame::Image(img)) => {
                        let at = Instant::now();
                        let wall = SystemTime::now();
                        let dims = img.dimensions();
                        let Ok((w, h)) = even_dimensions(dims.0, dims.1) else {
                            let _ = init_tx.send(Err(anyhow!(
                                "Captured frame dimensions are too small ({}x{})",
                                dims.0,
                                dims.1
                            )));
                            return;
                        };
                        let img = crop_to_even(img, w, h);
                        if windows_window && (!session.has_content() || is_uniform_frame(&img)) {
                            continue;
                        }
                        break (img, dims, at, wall);
                    }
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

            let (enc_w, enc_h) = first_img.dimensions();
            {
                let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                st.observed = 1;
                st.last_window_poll = windows_window.then_some(Duration::ZERO);
            }
            if init_tx
                .send(Ok((
                    first_img,
                    capture_mode,
                    rec_start,
                    first_wall,
                    selected,
                )))
                .is_err()
            {
                return;
            }

            let event_driven = session.is_event_driven();
            let capture_interval = Duration::from_secs_f64(1.0 / fps as f64);
            let mut next_poll_at = rec_start + capture_interval;

            while !cap_stop.load(Ordering::SeqCst) && cap_interrupted.get().is_none() {
                if max_duration.is_some_and(|limit| rec_start.elapsed() >= limit) {
                    break;
                }
                if let Some(budget) = restore_budget {
                    let st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                    if st.gaps.remaining(rec_start.elapsed(), budget).is_zero() {
                        break;
                    }
                }
                if !event_driven {
                    let now = Instant::now();
                    if let Some(delay) = next_poll_at.checked_duration_since(now) {
                        std::thread::sleep(delay.min(Duration::from_millis(8)));
                        continue;
                    }
                    next_poll_at =
                        (next_poll_at + capture_interval).max(now + capture_interval / 4);
                }
                // Never hold the queue lock while entering the native backend.
                let result = session.next_frame();
                let mut st = cap_shared.lock().unwrap_or_else(|e| e.into_inner());
                let at = rec_start.elapsed();
                if cap_interrupted.get().is_some()
                    || cap_stop.load(Ordering::Acquire)
                    || max_duration.is_some_and(|limit| at >= limit)
                    || restore_budget.is_some_and(|budget| st.gaps.remaining(at, budget).is_zero())
                    || !st.poll_complete(at)
                {
                    break;
                }
                match result {
                    Ok(CapturedFrame::Pending) => continue,
                    Ok(CapturedFrame::Image(img)) if img.dimensions() == orig_dims => {
                        st.push(at, fps, crop_to_even(img, enc_w, enc_h));
                        continue;
                    }
                    Ok(CapturedFrame::Image(_)) if restore_budget.is_some() => {
                        st.gaps.end(at, "window_resized");
                    }
                    Ok(CapturedFrame::Image(_)) => {
                        st.error = Some("Source resized during capture".into());
                    }
                    Ok(CapturedFrame::SourceEnded) => st.ended_at = Some(at),
                    Err(e) => {
                        #[cfg(windows)]
                        if let Some((pause, budget)) = e
                            .downcast_ref::<windows::restore::Paused>()
                            .zip(restore_budget)
                        {
                            st.gaps.pause(at, pause.0);
                            let delay = Duration::from_millis(8).min(st.gaps.remaining(at, budget));
                            drop(st);
                            std::thread::sleep(delay);
                            continue;
                        }
                        if restore_budget.is_some() {
                            st.gaps.end(at, "window_capture_failed");
                            st.partial_warning = Some(e.to_string());
                        } else {
                            #[cfg(windows)]
                            if let Some(hidden) = e.downcast_ref::<windows::HiddenWindow>() {
                                // Transfer only the pinned metadata. Confirmation must
                                // not queue behind a potentially blocked WGC Close.
                                st.hidden_at = Some(at);
                                st.pending_hide = Some(hidden.clone());
                                break;
                            }
                            st.error = Some(e.to_string());
                        }
                    }
                }
                break;
            }

            // Last hand-off precedes Drop, including WGC event removal and Close.
            // The worker never touches the media writer or publishes files.
            cap_shared.lock().unwrap_or_else(|e| e.into_inner()).sealed = true;
            cap_stop.store(true, Ordering::Release);
            drop(session);
        })
        .context("Spawn capture worker thread")?;

    let worker = CaptureWorker::new(Arc::clone(&stop_capture), capture_thread);
    let (first_img, capture_mode, rec_start, first_wall, selected) =
        worker::startup(&init_rx, startup_deadline, || interrupted.get().is_some())?;
    let source = selected.source;
    #[cfg(windows)]
    let window_owner = selected.window_owner;
    let (enc_w, enc_h) = first_img.dimensions();
    let startup = rec_start.duration_since(setup_start);
    let first_frame_unix_ms = first_wall
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis());
    let interrupted_at = || {
        interrupted
            .get()
            .map(|at| at.saturating_duration_since(rec_start))
    };

    // Sample input against the same clock, including time spent opening codecs.
    #[cfg(windows)]
    let input_target = window_owner
        .map(|owner| windows::InputTarget::new(owner, restore_budget.map(|_| Arc::clone(&shared))));
    #[cfg(windows)]
    let keys = input_target
        .clone()
        .filter(|_| req.show_keys)
        .map(|target| windows::KeySampler::start(target, rec_start, Arc::clone(&stop_capture)));
    #[cfg(windows)]
    let pointer = input_target.filter(|_| req.show_pointer).map(|target| {
        windows::PointerSampler::start(
            target,
            rec_start,
            enc_w,
            enc_h,
            req.show_keys,
            Arc::clone(&stop_capture),
        )
    });

    let encoder_start = Instant::now();
    let mut encoder = VideoEncoder::for_format(
        &tmp_video_path,
        enc_w,
        enc_h,
        fps,
        EncodeProfile::Realtime,
        None,
        format,
    )?;
    let encoder_init = encoder_start.elapsed();
    encoder.encode_rgba(&first_img, 0)?;
    let first_encoded = rec_start.elapsed();
    let mut video = VideoFrames::first(first_img, windows_window);
    let mut signal = Some(|| {
        let ready = serde_json::json!({
            "recorder_pid": std::process::id(),
            "source_id": source.id,
            "source_kind": source.kind,
            "capture_mode": capture_mode,
            "first_frame_unix_ms": first_frame_unix_ms,
            "startup_ms": ms(startup),
            "encoder_init_ms": ms(encoder_init),
            "first_encoded_ms": ms(first_encoded),
        });
        #[cfg(windows)]
        if let Some(owner) = window_owner.filter(|_| restore_budget.is_some()) {
            let mut ready = ready;
            ready["source_pid"] = owner.pid.into();
            ready["source_thread_id"] = owner.thread.into();
            return on_ready(ready);
        }
        on_ready(ready);
    });

    let decision = loop {
        let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(err) = st.error.take() {
            bail!("{err}");
        }
        let worker_done = worker.is_finished();
        let now = rec_start.elapsed();
        if let Some(stop) = st.stop(now, max_duration, interrupted_at(), restore_budget) {
            stop_capture.store(true, Ordering::Release);
            break stop;
        }
        if worker_done {
            bail!("Capture worker stopped unexpectedly");
        }
        if signal.is_some()
            && video.content_encoded
            && !stop_capture.load(Ordering::SeqCst)
            && st.ready(now, max_duration, interrupted.get().is_some())
        {
            drop(st);
            signal.take().unwrap()();
            continue;
        }
        let Some(tick) = st.next_tick(video.next_tick(), fps) else {
            drop(st);
            std::thread::sleep(Duration::from_millis(8));
            continue;
        };
        let wake = timeline::wake_at(tick, fps).min(max_duration.unwrap_or(Duration::MAX));
        if now < wake || !st.can_encode(wake) {
            drop(st);
            let poll = Duration::from_millis(8);
            std::thread::sleep(wake.checked_sub(now).unwrap_or(poll).min(poll));
            continue;
        }
        let fresh = st.take(tick, None);
        drop(st);
        video.write_at(tick, fresh, |image, pts| encoder.encode_rgba(image, pts))?;
    };
    let ready = signal.is_none();

    on_progress(serde_json::json!({
        "phase": "stopping", "stop_reason": decision.reason, "at_ms": ms(decision.at),
    }));
    // Use one shared budget for all workers. A detached native call owns no
    // references to this snapshot, encoder, temporary file or final report.
    let shutdown_start = Instant::now();
    let deadline = shutdown_start + SHUTDOWN_BUDGET;
    let joined = worker.finish(deadline)?;
    let mut st = {
        let mut queue = shared.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = std::mem::take(&mut *queue);
        // Keep gaps visible until input samplers finish their final pause_ms() check.
        queue.gaps = snapshot.gaps.clone();
        snapshot
    };
    if let Some(err) = st.error.take() {
        bail!("{err}");
    }
    #[cfg(windows)]
    if let Some(hidden) = st.pending_hide.take() {
        let at = st.hidden_at.context("Missing window hide timestamp")?;
        st.ended_at = Some(at + hidden.confirm(rec_start + at, || interrupted.get().is_some())?);
    }
    let hide_wait = st.confirmed_hide_wait()?;
    let hidden_at = st.hidden_at;
    let end = st.finish(decision, joined);
    let stop = end.video;
    let elapsed = stop.at;
    let mut shutdown_warnings = Vec::new();
    match end.worker {
        WorkerExit::Joined => {}
        WorkerExit::TeardownTimeout => shutdown_warnings.push(
            "Capture handed off its final frames but native cleanup did not finish in time."
                .to_owned(),
        ),
        WorkerExit::CaptureTimeout => shutdown_warnings.push(
            "Capture did not acknowledge stop. Only the verified prefix was retained.".to_owned(),
        ),
    }
    if stop.reason == "window_capture_stalled" {
        shutdown_warnings.push("The window backend stopped responding. No frames were added for the unverified interval.".into());
    }
    #[cfg(windows)]
    let (events, input_complete) = {
        let mut combined = Vec::new();
        let mut complete = true;
        for result in [
            keys.map(|k| k.finish(elapsed, deadline)),
            pointer.map(|p| p.finish(elapsed, deadline)),
        ]
        .into_iter()
        .flatten()
        {
            match result {
                Ok(mut events) => combined.append(&mut events),
                Err(error) => {
                    shutdown_warnings.push(error.to_string());
                    complete = false;
                }
            }
        }
        combined.sort_by_key(|e| e["source_ms"].as_u64().unwrap_or(0));
        (combined, complete)
    };
    #[cfg(not(windows))]
    let (events, input_complete) = (Vec::new(), true);
    let shutdown_wait = shutdown_start.elapsed();
    on_progress(serde_json::json!({
        "phase": "draining", "worker": end.worker, "elapsed_ms": ms(elapsed),
    }));
    // The source may have ended while the encoder was opening. Drain only
    // the real capture interval. Pending WGC polls and encoder time are not
    // new observations, and a late frame must not fill earlier empty slots.
    video.drain(&mut st, stop, fps, |image, pts| {
        encoder.encode_rgba(image, pts)
    })?;
    let observed_frames = st.observed;
    let last_observed = st.last_at;
    let last_window_poll = st.last_window_poll;
    let source_ended = st.ended_at;
    let gaps = std::mem::take(&mut st.gaps);
    let partial_warning = st.partial_warning.take();
    drop(st);
    let end_warning = window_end_warning(
        windows_window && stop.reason == "source_ended",
        video.content_encoded,
    )?;
    let duplicated_frames = video.holds;
    let encoded_source_frames = video.points.len() - duplicated_frames;
    let changed_frames = video.changes;
    let points = video.points;
    on_progress(serde_json::json!({ "phase": "flushing", "frames": points.len() }));
    encoder.finish()?;
    on_progress(serde_json::json!({ "phase": "verifying", "frames": points.len() }));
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
        ((encoded_source_frames as f64) / (verified.duration_ms / 1000.0) * 10.0).round() / 10.0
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
    warnings.extend(shutdown_warnings);
    let outcome = if interrupted.get().is_some() {
        warnings.push("Recording was interrupted. Only verified media was saved.".to_string());
        Outcome::Interrupted
    } else if !input_complete {
        Outcome::Partial
    } else {
        end.outcome
    };
    if let Some(detail) = partial_warning {
        warnings.push(format!(
            "Window capture stopped. Kept the verified portion. {detail}"
        ));
    }
    let window_gaps = gaps.report(decision, fps, &mut warnings);
    if let Some(wait) = hide_wait {
        warnings.push(format!(
            "Window destruction confirmed {:.1} ms after hiding. The metadata-only wait is excluded from the video.",
            ms(wait)
        ));
    }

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
            backend: selected.backend,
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
            stop_reason: stop.reason.to_owned(),
            warnings,
        },
    };

    let mut report = serde_json::to_value(report)?;
    report["capture"]["outcome"] = serde_json::to_value(outcome)?;
    report["capture"]["media_verified"] = true.into();
    report["capture"]["shutdown"] = serde_json::json!({
        "worker": end.worker,
        "wait_ms": ms(shutdown_wait),
        "input_complete": input_complete,
        "control_attached": controls.attached,
        "control_event": controls.cause(),
    });
    report["capture"]["timing"] = serde_json::json!({
        "origin": "first_verified_frame",
        "first_frame_unix_ms": first_frame_unix_ms,
        "startup_ms": ms(startup),
        "encoder_init_ms": ms(encoder_init),
        "first_encoded_ms": ms(first_encoded),
        "last_observed_ms": ms(last_observed),
        "last_window_poll_ms": last_window_poll.map(ms),
        "window_hidden_ms": hidden_at.map(ms),
        "destruction_wait_ms": hide_wait.map(ms),
        "source_ended_ms": source_ended.map(ms),
        "elapsed_ms": ms(elapsed),
        "ready": ready,
    });
    report["capture"]["encoded_source_frames"] = encoded_source_frames.into();
    report["capture"]["dropped_frames"] =
        observed_frames.saturating_sub(encoded_source_frames).into();
    report["capture"]["changed_frames"] = changed_frames.into();
    report["capture"]["unchanged_frames"] = (encoded_source_frames - 1 - changed_frames).into();
    if follow_window_resize {
        report["capture"]["window_resize"] = "fit".into();
    }
    if let Some(budget) = window_restore_ms {
        let startup = selected.startup_gap;
        report["capture"]["window_restore"] = serde_json::json!({
            "budget_ms": budget,
            "startup_reason": startup.map(|(_, reason)| reason),
            "startup_wait_ms": startup.map(|(at, _)| ms(rec_start.saturating_duration_since(at))),
            "gaps": window_gaps,
        });
        #[cfg(windows)]
        if let Some(owner) = window_owner {
            report["capture"]["window_restore"]["pid"] = owner.pid.into();
            report["capture"]["window_restore"]["thread_id"] = owner.thread.into();
        }
    }
    publish_capture(tmp_video, output, meta_path, &report)?;
    on_progress(serde_json::json!({ "phase": "published", "outcome": outcome }));
    Ok(report)
}

fn ms(duration: Duration) -> f64 {
    duration.as_micros() as f64 / 1000.0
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

#[cfg(test)]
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
    fn lifecycle_status_is_append_only_and_has_a_ready_contract() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nested").join("status.jsonl");
        let mut status = LifecycleStatus::create(&path, "recording-1")?;
        status.write(
            "ready",
            serde_json::json!({
                "recording_id": "recording-1",
                "ready": true,
                "timing_origin": "first_verified_frame",
            }),
        )?;
        status.write("stopped", serde_json::json!({"recording_id":"recording-1"}))?;
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)?
            .lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["event"], "created");
        assert_eq!(rows[1]["event"], "ready");
        assert_eq!(rows[1]["timing_origin"], "first_verified_frame");
        assert_eq!(rows[2]["event"], "stopped");
        Ok(())
    }

    #[test]
    fn list_mode_rejects_status_file() {
        let req = RecordRequest {
            list: true,
            request_permission: false,
            screen: None,
            window: None,
            system_audio: false,
            show_keys: false,
            show_pointer: false,
            output: None,
            fps: None,
            duration_ms: None,
            cursor: None,
            status_file: Some(PathBuf::from("status.jsonl")),
        };
        let err = run_record_with_ready(&req, false, |_| {}).unwrap_err();
        assert!(err
            .to_string()
            .contains("--status-file cannot be used with --list"));
    }

    #[test]
    fn window_budget_rejects_invalid_requests_before_source_lookup() {
        let mut req = RecordRequest {
            list: false,
            request_permission: false,
            screen: None,
            window: Some("123".into()),
            system_audio: false,
            show_keys: false,
            show_pointer: false,
            output: None,
            fps: None,
            duration_ms: None,
            cursor: None,
            status_file: None,
        };
        let rejected = |req: &RecordRequest, budget| {
            run_record_with_window_options(req, false, Some(budget), |_| panic!("unexpected ready"))
                .unwrap_err()
                .to_string()
                .contains("--window-restore-ms")
        };
        assert!(rejected(&req, 0) && rejected(&req, 30_001));
        #[cfg(not(windows))]
        assert!(rejected(&req, 500));
        req.list = true;
        assert!(rejected(&req, 500));
        req.list = false;
        req.screen = Some("0".into());
        assert!(rejected(&req, 500));
        req.window = None;
        assert!(rejected(&req, 500));
    }

    #[test]
    fn sparse_window_pts_and_truncated_tail_round_trip_through_the_native_encoder() -> Result<()> {
        let Ok(formats) = available_video_formats() else {
            return Ok(());
        };
        let tmp = tempfile::tempdir()?;
        let frame = |v| {
            let mut pixels = RgbaImage::from_pixel(128, 72, image::Rgba([v, 30, 50, 255]));
            pixels.put_pixel(0, 0, image::Rgba([255; 4]));
            pixels
        };
        let fps = 30;
        let ms = Duration::from_millis;
        for name in formats {
            let output = tmp.path().join(format!("window-{name}.{name}"));
            let format = VideoFormat::from_output(&output)?;
            let file = Builder::new()
                .suffix(format.suffix())
                .tempfile_in(tmp.path())?;
            let mut encoder = VideoEncoder::for_format(
                file.path(),
                128,
                72,
                fps,
                EncodeProfile::Realtime,
                None,
                format,
            )?;
            encoder.encode_rgba(&frame(10), 0)?;
            let mut video = VideoFrames::first(frame(10), true);
            let mut queue = FrameQueue::default();
            queue.gaps.pause(ms(200), "minimized");
            queue.push(ms(1200), fps, frame(70));
            queue.gaps.pause(ms(1500), "hidden");
            let decision = queue.stop(ms(3500), None, None, Some(ms(2000))).unwrap();
            let stop = queue.gaps.video_stop(decision);
            video.drain(&mut queue, stop, fps, |img, pts| {
                encoder.encode_rgba(img, pts)
            })?;
            encoder.finish()?;
            assert_eq!(video.points, (0..6).chain(36..45).collect::<Vec<_>>());
            let verified = verify_timeline(
                file.path(),
                128,
                72,
                fps,
                VideoTimeline::Capture(&video.points),
                None,
                format,
            )?;
            assert_eq!(verified.frames, 15);
            assert!((verified.duration_ms - 1500.).abs() < 2.);
            let gaps = queue.gaps.report(decision, fps, &mut Vec::new());
            let json = output.with_extension("json");
            publish_capture(file, &output, json.clone(), &gaps)?;
            let saved: serde_json::Value = serde_json::from_slice(&fs::read(json)?)?;
            assert_eq!(saved[0]["missing_ticks"], 30);
            assert_eq!(saved[1]["outcome"], "window_restore_timeout");
            assert!(output.is_file());
            eprintln!(
                "Verified {name} with 15 decoded frames, 30 missing ticks and a 1500 ms cutoff"
            );
        }
        Ok(())
    }

    #[test]
    fn window_destruction_requires_encoded_content_and_reports_early_stop() {
        assert!(window_end_warning(true, false).is_err());
        assert!(window_end_warning(true, true)
            .unwrap()
            .unwrap()
            .contains("destroyed"));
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

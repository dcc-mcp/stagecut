//! Local file boundary for the auto-camera command. Capture metadata never becomes an edit.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    emphasis, frame_targets, idle, keyframes_to_screenplay_camera, reframe, targets, track, visual,
    CameraPlan, FocusMode, FocusSource, ReframeOptions, ReframeReport, Shot, SpotlightDecision,
};
use crate::media::{inspect_video, VideoInfo};
use crate::model::CompiledStory;
use crate::screenplay::{Audio, Clip, Edit, Recording, Render, Screenplay, MAX_FPS};

#[derive(Debug, Default)]
pub struct DirectorOptions {
    pub zoom: Option<f64>,
    pub dwell_ms: Option<i64>,
    pub response_ms: Option<u32>,
    pub cursor_idle_ms: Option<u32>,
    pub mouse_badges: bool,
    pub spotlight: bool,
    pub magnifier: bool,
    pub visual: bool,
    pub focus_mode: FocusMode,
    pub focus_track: Option<PathBuf>,
    pub replace_camera: bool,
    pub replace_spotlights: bool,
    pub max_spotlights: Option<usize>,
    pub trim_idle: bool,
    pub reframe: Option<ReframeOptions>,
}

#[derive(Debug, Serialize)]
pub struct DirectorReport {
    pub output: Option<PathBuf>,
    pub keyframes: usize,
    pub clips: usize,
    pub duration_ms: f64,
    pub saved_ms: f64,
    pub focus_source: FocusSource,
    pub shots: Vec<Shot>,
    pub wheel: Vec<super::WheelDecision>,
    pub spotlight_limit: usize,
    pub added_spotlights: usize,
    pub removed_spotlights: usize,
    pub added_magnifiers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reframe: Option<ReframeReport>,
    pub warnings: Vec<&'static str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureReport {
    recording: Recording,
    capture: CaptureMeta,
}

#[derive(Deserialize)]
struct CaptureMeta {
    fps: u32,
    cursor: Option<String>,
}

#[derive(Deserialize)]
struct InputKind {
    capture: Option<serde::de::IgnoredAny>,
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn read_input(path: &Path, warnings: &mut Vec<&'static str>) -> Result<(Screenplay, VideoInfo)> {
    if crate::media::is_video_path(path) {
        let info = inspect_video(path)?;
        let recording = Recording {
            path: path
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid video path")?
                .to_owned(),
            ..Default::default()
        };
        let fps = if info.fps > 0.0 {
            info.fps.round().clamp(1.0, MAX_FPS as f64) as u32
        } else {
            crate::screenplay::DEFAULT_FPS
        };
        return Ok((new_recording(recording, fps, &info), info));
    }
    let text = fs::read_to_string(path).with_context(|| format!("Read {}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    // Decode the original tokens into the selected type. A JSON object map
    // would silently replace duplicate fields, including privacy masks.
    let kind: InputKind = serde_json::from_str(text)?;
    let mut input = serde_json::Deserializer::from_str(text);
    if kind.capture.is_some() {
        let report: CaptureReport = serde_path_to_error::deserialize(&mut input)?;
        let capture = report.capture;
        ensure!((1..=MAX_FPS).contains(&capture.fps), "Invalid capture.fps");
        ensure!(
            !report.recording.path.trim().is_empty(),
            "Missing recording.path"
        );
        let info = inspect_video(&parent(path).join(&report.recording.path))?;
        if capture.cursor.as_deref() == Some("visible") {
            warnings.push("The recording may already contain a cursor. Use a hidden source cursor for animated pointer effects.");
        }
        return Ok((new_recording(report.recording, capture.fps, &info), info));
    }
    let sp: Screenplay = serde_path_to_error::deserialize(&mut input)?;
    ensure!(
        sp.edit.scenes.is_empty() && !sp.recording.path.trim().is_empty(),
        "auto-camera requires a recording with edit.clips, a video or a capture report"
    );
    let info = inspect_video(&parent(path).join(&sp.recording.path))?;
    Ok((sp, info))
}

fn new_recording(recording: Recording, fps: u32, info: &VideoInfo) -> Screenplay {
    Screenplay {
        version: 1,
        recording,
        matting: None,
        edit: Edit {
            clips: vec![Clip {
                start_ms: 0,
                end_ms: info.duration_ms.round() as i64,
                speed: 1.0,
            }],
            audio: (info.audio_streams > 0).then_some(Audio { source_track: 0 }),
            ..Edit::default()
        },
        render: Render::for_recording(info.width, info.height, fps),
    }
}

fn choose_plan(
    story: &CompiledStory,
    track: Option<&track::FocusTrack>,
    options: &DirectorOptions,
    cfg: &crate::screenplay::AutoCameraConfig,
    warnings: &mut Vec<&'static str>,
) -> Result<(CameraPlan, Option<ReframeReport>)> {
    let (mut selected, mut source) = if let Some(positions) = track {
        (positions.map(story), FocusSource::Track)
    } else {
        targets(
            &story.pointer_events,
            &story.highlights,
            &story.redactions,
            story.crop,
            story.story_duration_ms.floor() as i64,
        )
    };
    if track.is_none() && selected.is_empty() && options.visual {
        selected = visual::detect(story)?;
        source = FocusSource::VisualChange;
    } else if source == FocusSource::Pointer
        && options.focus_mode == FocusMode::Hybrid
        && selected.iter().any(|t| t.is_point())
    {
        selected.sort_by_key(|t| t.start);
        let mut correlated = selected.clone();
        if visual::correlate(story, &mut correlated).is_ok() {
            selected = correlated;
            source = FocusSource::Hybrid;
        } else {
            warnings.push("Could not analyze responses. Kept pointer framing only.");
        }
    }
    let baseline = frame_targets(
        selected.clone(),
        source,
        story.crop,
        story.story_duration_ms.floor() as i64,
        cfg,
        story.camera_response_ms,
    );
    let Some(ref reframe_opts) = options.reframe else {
        return Ok((baseline, None));
    };
    let prepared = if let Some(positions) = track {
        let obs = positions.observations(story);
        let controls = positions.mapped_controls(story);
        reframe::prepare_from_track(&obs, &controls, story, reframe_opts.min_confidence)
    } else {
        reframe::prepare_from_targets(&selected, story)
    };
    let (reframed, report) =
        reframe::plan_reframe(&prepared, &baseline, source, story, cfg, reframe_opts);
    Ok((reframed, Some(report)))
}

/// Materialize a reusable track or inspect the exact same plan with no writes.
pub fn direct_recording(
    input: &Path,
    output: Option<&Path>,
    options: &DirectorOptions,
) -> Result<DirectorReport> {
    if let Some(path) = output {
        ensure!(
            !path.exists(),
            "Refusing to overwrite existing output {}",
            path.display()
        );
    }
    let mut warnings = Vec::new();
    ensure!(
        !options.visual || options.focus_track.is_none(),
        "Choose --visual or --focus-track"
    );
    ensure!(
        !(options.replace_camera && options.magnifier),
        "Choose --magnifier or --replace-camera"
    );
    ensure!(
        options.spotlight || (!options.replace_spotlights && options.max_spotlights.is_none()),
        "--replace-spotlights and --max-spotlights require --spotlight"
    );
    if let Some(ref reframe_opts) = options.reframe {
        reframe_opts.validate()?;
    }
    let (mut sp, info) = read_input(input, &mut warnings)?;
    let mut cfg = sp.edit.camera_auto.unwrap_or_default();
    cfg.enabled = true;
    if let Some(zoom) = options.zoom {
        cfg.zoom = zoom;
    }
    if let Some(ms) = options.dwell_ms {
        cfg.dwell_ms = ms;
    }
    cfg.validate()?;
    if let Some(ms) = options.response_ms {
        ensure!(
            (1..=5000).contains(&ms),
            "--response-ms must be in 1..=5000"
        );
        sp.edit.style.camera_response_ms = f64::from(ms);
    }
    if let Some(ms) = options.cursor_idle_ms {
        sp.edit.style.cursor_idle_ms = Some(ms);
    }
    sp.edit.style.mouse_badges |= options.mouse_badges;
    // Bake once. Suppress the compiler's fallback while deciding whether a manual track wins.
    sp.edit.camera_auto = None;
    let mut story = CompiledStory::compile(&sp, input, &info)?;
    let track = options
        .focus_track
        .as_ref()
        .map(|path| track::read(path, &story))
        .transpose()?;
    let original_ms = story.story_duration_ms;
    let protected = track.iter().flat_map(|t| t.intervals());
    if options.trim_idle && idle::accelerate(&mut sp, &story, protected)? {
        story = CompiledStory::compile(&sp, input, &info)?;
    }
    let wheel = super::wheel::analyze(
        &story,
        options.focus_mode == FocusMode::Hybrid && track.is_none(),
        &mut warnings,
    );
    let (mut plan, reframe_report) =
        choose_plan(&story, track.as_ref(), options, &cfg, &mut warnings)?;
    if let Some(ref report) = reframe_report {
        sp.render.width = Some(report.output_dimensions[0]);
        sp.render.height = Some(report.output_dimensions[1]);
        sp.render.fit = report.render_fit;
        sp.render.preset = None;
    }
    if plan.source == FocusSource::VisualChange || plan.shots.iter().any(|s| s.result_ms.is_some())
    {
        warnings
            .push("Visual changes are estimated focus areas. Review the shots before delivery.");
    }
    let duration = story.story_duration_ms.floor() as i64;
    let previous_lenses = sp.edit.magnifiers.len();
    let camera_kept = !sp.edit.camera.is_empty() && !options.replace_camera;
    if plan.shots.is_empty() {
        warnings.push("No usable focus in the selected clips and crop. Supply pointer events, timed highlights, --focus-track or --visual.");
    } else if options.magnifier {
        for lens in plan.magnifiers(duration, cfg.zoom) {
            if !sp.edit.magnifiers.contains(&lens) {
                sp.edit.magnifiers.push(lens);
            }
        }
    } else if camera_kept {
        warnings.push("Kept the existing camera. Use --replace-camera to bake the proposed shots.");
    } else {
        sp.edit.camera = keyframes_to_screenplay_camera(&plan.keyframes, story.crop);
    }
    if story.reduced_motion && !plan.shots.is_empty() && !options.magnifier {
        warnings.push("Reduced motion is enabled. Camera movement is suppressed during rendering.");
    }
    let mut spotlight_limit = 0;
    let mut added_spotlights = 0;
    let mut removed_spotlights = 0;
    if options.spotlight {
        spotlight_limit = options
            .max_spotlights
            .unwrap_or_else(|| emphasis::default_limit(duration));
        let skip_emphasis =
            camera_kept || story.reduced_motion || options.magnifier || plan.shots.is_empty();
        if options.replace_spotlights && (!skip_emphasis || spotlight_limit == 0) {
            removed_spotlights = sp.edit.spotlights.len();
            sp.edit.spotlights.clear();
        } else if options.replace_spotlights && skip_emphasis {
            warnings.push("Kept existing spotlights because the proposed camera was not applied. Use --max-spotlights 0 to clear them explicitly.");
        }
        if skip_emphasis {
            for shot in &mut plan.shots {
                shot.spotlight = if options.magnifier {
                    SpotlightDecision::AlreadyEmphasized
                } else {
                    SpotlightDecision::CameraKept
                };
            }
        } else {
            let selected = emphasis::select(&mut plan.shots, story.crop, &sp.edit, spotlight_limit);
            added_spotlights = selected.len();
            sp.edit.spotlights.extend(selected);
        }
        if plan
            .shots
            .iter()
            .any(|s| s.spotlight == SpotlightDecision::Budget)
        {
            warnings.push("Spotlight budget reached. Kept existing emphasis and the strongest isolated details.");
        }
    }
    let dest = output.unwrap_or(input);
    if output.is_some() {
        fs::create_dir_all(parent(dest))?;
        if parent(input).canonicalize()? != parent(dest).canonicalize()? {
            sp = crate::template::resolve_project_assets(&sp, parent(input))?;
        }
    }
    let compiled = CompiledStory::compile(&sp, dest, &info).context("Validate generated edit")?;
    if let Some(path) = output {
        let mut tmp = tempfile::NamedTempFile::new_in(parent(path))?;
        serde_json::to_writer_pretty(&mut tmp, &sp)?;
        tmp.persist_noclobber(path)
            .context("Publish auto-camera screenplay")?;
    }
    Ok(DirectorReport {
        output: output.map(Path::to_owned),
        keyframes: sp.edit.camera.len(),
        clips: sp.edit.clips.len(),
        duration_ms: compiled.story_duration_ms,
        saved_ms: original_ms - compiled.story_duration_ms,
        focus_source: plan.source,
        shots: plan.shots,
        wheel,
        spotlight_limit,
        added_spotlights,
        removed_spotlights,
        added_magnifiers: sp.edit.magnifiers.len() - previous_lenses,
        reframe: reframe_report,
        warnings,
    })
}

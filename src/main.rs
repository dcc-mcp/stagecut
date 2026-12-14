mod cua;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};
use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use serde::Serialize;

use stagecut::annotation::annotate_screenshot;
use stagecut::auto_camera::{
    detect_idle_clips, generate_auto_camera, keyframes_to_screenplay_camera,
};
use stagecut::capture::encode_capture;
use stagecut::effects::lut3d::{build_preset_lut, LutPreset};
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::media::beats::detect_beats;
use stagecut::media::{
    available_video_formats, inspect_video, render_screenplay_with_narration, render_single_frame,
};
use stagecut::model::CompiledStory;
use stagecut::motion::sample_motion_curve;
use stagecut::narrate::{synthesize_and_pace, NarrateOptions, TtsEngine};
use stagecut::otio::{
    create_empty_project_timeline, otio_from_screenplay, otio_to_screenplay, validate_otio,
    OtiodBundle,
};
use stagecut::presets::{find_preset, list_presets};
use stagecut::profile::{load_profile, save_profile};
use stagecut::project::{
    apply_commands, effect_manifest_registry, inspect_project, undo_last, EditCommand,
};
use stagecut::qa::{lint_screenplay, render_review_sheet};
use stagecut::record::{run_record, run_screenshot, CursorMode, RecordRequest, ScreenshotRequest};
use stagecut::screenplay::{
    load_screenplay, screenplay_schema, AutoCameraConfig, CaptionPosition, CaptionTheme,
    ColorPreset, DesktopPreset, RenderPreset, DEFAULT_FPS,
};
use stagecut::terminal::record_cli_to_cast;
use stagecut::vlog::{assemble_vlog, VlogAssembleOptions};

const VERSION_STRING: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(
    name = "stagecut",
    version = VERSION_STRING,
    about = "Render declarative JSON screenplays into demo videos and annotate screenshots"
)]
struct Cli {
    /// Emit compact machine-readable results and errors
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the complete supported screenplay JSON Schema
    Schema,

    /// Locate marked screenshot targets or words. Add --screenplay and -o to apply the shots.
    Storyboard {
        board: PathBuf,
        #[arg(long, requires = "output")]
        screenplay: Option<PathBuf>,
        #[arg(short = 'o', long, requires = "screenplay")]
        output: Option<PathBuf>,
    },

    Doctor,

    /// Check for a release, manage update policy, or install the verified runtime and Skills
    Update {
        #[command(subcommand)]
        action: Option<UpdateAction>,
        /// Check for the latest published version
        #[arg(long, conflicts_with = "apply")]
        check: bool,
        /// Authorize download and replacement of the runtime and official Skills
        #[arg(long)]
        apply: bool,
        /// Revalidate `policy == auto` and same-major guard before applying without prompting
        #[arg(long, requires = "apply", conflicts_with = "check")]
        auto: bool,
    },

    /// Check or start the shared project-owned DCC-CUA runtime
    EnsureCua {
        /// Read component and host status without installing or starting anything
        #[arg(long, conflicts_with = "yes")]
        status: bool,
        /// Allow dccmcp to install or repair a missing DCC-CUA component
        #[arg(long)]
        yes: bool,
    },

    /// Record a screen or window on this host
    #[command(group(
        ArgGroup::new("source")
            .required(true)
            .args(["list", "screen", "window"])
    ))]
    Record {
        /// List capturable sources without prompting for permission
        #[arg(long)]
        list: bool,

        /// Request macOS Screen Recording permission when listing
        #[arg(long)]
        request_permission: bool,

        /// Screen ID from --list
        #[arg(long)]
        screen: Option<String>,

        /// Window ID from --list (valid while the window exists)
        #[arg(long)]
        window: Option<String>,

        /// Include system audio in the recording on macOS
        #[arg(long)]
        system_audio: bool,

        /// Include WASD, arrows, Space and Ctrl+F press durations (Windows window only)
        #[arg(long, requires = "window")]
        show_keys: bool,

        /// Record pointer moves, clicks, double-clicks, and drags in window coordinates (Windows window only)
        #[arg(long, requires = "window")]
        show_pointer: bool,

        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        #[arg(long)]
        fps: Option<u32>,

        #[arg(long)]
        duration_ms: Option<u64>,

        /// Include the host cursor in the footage or hide it
        #[arg(long, value_enum)]
        cursor: Option<CursorMode>,
    },

    /// Capture a screen or window directly to PNG
    #[command(group(
        ArgGroup::new("source")
            .required(true)
            .args(["screen", "window"])
    ))]
    Screenshot {
        /// Screen ID from `stagecut record --list`
        #[arg(long)]
        screen: Option<String>,

        /// Window ID from `stagecut record --list`
        #[arg(long)]
        window: Option<String>,

        #[arg(short = 'o', long)]
        output: PathBuf,

        /// Include or hide the host cursor. Hidden by default
        #[arg(long, value_enum, default_value_t = CursorMode::Hidden)]
        cursor: CursorMode,
    },

    /// Apply static annotations to a PNG screenshot
    Annotate {
        input: PathBuf,
        annotations: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
    },

    /// Encode timestamped capture frames and normalize recorded events
    EncodeCapture {
        manifest: PathBuf,
        /// Destination .mp4 for sharing or .webm for PR workflows
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = DEFAULT_FPS)]
        fps: u32,
    },

    Validate {
        screenplay: PathBuf,
    },

    Render {
        screenplay: PathBuf,
        /// Destination .mp4 for sharing or .webm for PR workflows
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Timed speech, recorded dialogue and multilingual subtitle cues
        #[arg(long)]
        narration: Option<PathBuf>,
    },

    Frame {
        screenplay: PathBuf,
        #[arg(long)]
        at_ms: i64,
        #[arg(short = 'o', long)]
        output: PathBuf,
    },

    Inspect {
        video: PathBuf,
    },

    /// Audit a screenplay for pacing, caption readability, social safe zones, and potential leaks
    Lint {
        screenplay: PathBuf,
        #[arg(long, value_enum)]
        platform: Option<CliPreset>,
    },

    /// Render a 3x3 labeled review contact-sheet PNG of key moments
    ReviewSheet {
        screenplay: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
    },

    /// Generate click-clustered auto-camera keyframes (and optionally speed up idle gaps)
    AutoCamera {
        screenplay: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long, default_value_t = 1.6)]
        zoom: f64,
        #[arg(long)]
        trim_idle: bool,
    },

    /// Record a CLI command execution into an asciinema v2 `.cast` file
    RecordCli {
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long, default_value_t = 96)]
        cols: u16,
        #[arg(long, default_value_t = 26)]
        rows: u16,
        #[arg(long)]
        title: Option<String>,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },

    /// Detect BPM and rhythmic beat timestamps from an audio or video file
    DetectBeats {
        audio: PathBuf,
    },

    /// Assemble a multi-clip vlog / social short screenplay from media files and optional BGM
    VlogAssemble {
        #[arg(long)]
        input_dir: Option<PathBuf>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long)]
        bgm: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliPreset::Youtube)]
        preset: CliPreset,
        /// Color look (`auto` picks platform-calibrated LUT such as `mobile-bright-film` for WeChat/WeCom, or `none` to keep raw colors)
        #[arg(long, value_enum, default_value_t = CliLook::Auto)]
        look: CliLook,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        location: Option<String>,
        #[arg(long)]
        duration_ms: Option<i64>,
        #[arg(long, default_value_t = DEFAULT_FPS)]
        fps: u32,
    },

    /// Read or update standing user creative preferences (~/.stagecut/profile.json)
    Profile {
        #[command(subcommand)]
        action: Option<ProfileAction>,
    },

    /// Synthesize TTS spoken narration from scene voiceovers/captions and auto-pace scene durations
    Narrate {
        screenplay: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long)]
        out_screenplay: Option<PathBuf>,
        #[arg(long)]
        voice: Option<String>,
        #[arg(long, value_enum, default_value_t = TtsEngine::Auto)]
        engine: TtsEngine,
        #[arg(long, default_value_t = 0)]
        rate: i32,
        #[arg(long, default_value_t = 450)]
        pad_ms: i64,
        #[arg(long, default_value_t = 180)]
        lead_ms: i64,
        #[arg(long)]
        from_captions: bool,
        #[arg(long, default_value = "zh-CN")]
        lang: String,
    },

    /// Inspect built-in coordinated director style presets (colors, fonts, backdrop, transitions, voices)
    Preset {
        #[command(subcommand)]
        action: Option<PresetAction>,
    },

    /// Create, inspect, non-linearly edit, undo, or export OpenTimelineIO (`.otiod`) editable projects
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },

    /// List or generate pure-Rust Iridas `.cube` 3D LUT presets (33x33x33 tetrahedral)
    Lut {
        #[command(subcommand)]
        action: LutAction,
    },

    /// Print the AI-friendly self-describing EffectManifest & plugin protocol registry
    Registry,

    #[command(hide = true)]
    Motion {
        screenplay: PathBuf,
        #[arg(long, default_value_t = 20)]
        step_ms: i64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPreset {
    Youtube,
    Wechat,
    Wecom,
    Douyin,
    Tiktok,
    Shorts,
    Xiaohongshu,
    Bilibili4k,
    Square,
    Pr,
}

impl From<CliPreset> for RenderPreset {
    fn from(v: CliPreset) -> Self {
        match v {
            CliPreset::Youtube => Self::Youtube,
            CliPreset::Wechat => Self::Wechat,
            CliPreset::Wecom => Self::Wecom,
            CliPreset::Douyin => Self::Douyin,
            CliPreset::Tiktok => Self::Tiktok,
            CliPreset::Shorts => Self::Shorts,
            CliPreset::Xiaohongshu => Self::Xiaohongshu,
            CliPreset::Bilibili4k => Self::Bilibili4k,
            CliPreset::Square => Self::Square,
            CliPreset::Pr => Self::Pr,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliLook {
    Auto,
    None,
    MobileBrightFilm,
    NaturalCinema,
    AlpineKodak2383,
    GoldenAmber,
    ValorantGraphic,
    CinematicTealOrange,
    WarmSunset,
    FujiFilm,
    VividPop,
    MoodyDark,
    BwFilm,
}

impl CliLook {
    fn resolve(self, preset: RenderPreset) -> ColorPreset {
        match self {
            Self::Auto => preset.recommended_vlog_color_preset(),
            Self::None => ColorPreset::None,
            Self::MobileBrightFilm => ColorPreset::MobileBrightFilm,
            Self::NaturalCinema => ColorPreset::NaturalCinema,
            Self::AlpineKodak2383 => ColorPreset::AlpineKodak2383,
            Self::GoldenAmber => ColorPreset::GoldenAmber,
            Self::ValorantGraphic => ColorPreset::ValorantGraphic,
            Self::CinematicTealOrange => ColorPreset::CinematicTealOrange,
            Self::WarmSunset => ColorPreset::WarmSunset,
            Self::FujiFilm => ColorPreset::FujiFilm,
            Self::VividPop => ColorPreset::VividPop,
            Self::MoodyDark => ColorPreset::MoodyDark,
            Self::BwFilm => ColorPreset::BwFilm,
        }
    }
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Initialize an editable `.otiod` project bundle (optionally imported from a screenplay JSON)
    Init {
        /// Destination `.otiod` directory path
        output: PathBuf,
        /// Optional existing screenplay JSON to convert into a multi-track OTIO timeline
        #[arg(long)]
        from_screenplay: Option<PathBuf>,
        /// Optional project title
        #[arg(long)]
        name: Option<String>,
        /// Optional delivery preset (youtube, wechat, wecom, douyin, xiaohongshu, bilibili4k, pr)
        #[arg(long, value_enum)]
        preset: Option<CliPreset>,
        /// Timeline frame rate
        #[arg(long, default_value_t = DEFAULT_FPS)]
        fps: u32,
    },
    /// Validate OTIO v0.17+ schema structure and StageCut track/ID invariants
    Validate { project: PathBuf },
    /// Inspect revision, tracks, clips, effects, and undo history count
    Inspect { project: PathBuf },
    /// Apply an atomic JSON batch of `EditCommand` operations with undo snapshot logging
    ApplyOps {
        project: PathBuf,
        /// Path to JSON file containing an array of EditCommand objects (or a single EditCommand)
        ops_file: PathBuf,
    },
    /// Undo the latest atomic `EditCommand` batch
    Undo { project: PathBuf },
    /// Export the current `.otiod` timeline to an executable StageCut screenplay JSON
    ExportScreenplay {
        project: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
    },
}

#[derive(Subcommand)]
enum LutAction {
    /// List available built-in calibrated 3D LUT presets
    List,
    /// Generate a standard Iridas `.cube` 3D LUT file
    Generate {
        #[arg(long)]
        preset: String,
        #[arg(short = 'o', long)]
        output: PathBuf,
        #[arg(long, default_value_t = 33)]
        size: usize,
    },
}

#[derive(Subcommand)]
enum ProfileAction {
    /// Show current creative profile
    Show,
    /// Update one or more standing creative preferences
    Set {
        #[arg(long)]
        accent: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long)]
        sfx: Option<bool>,
        #[arg(long, value_enum)]
        preset: Option<CliPreset>,
        #[arg(long)]
        backdrop: Option<String>,
        #[arg(long)]
        caption_position: Option<String>,
        #[arg(long)]
        caption_theme: Option<String>,
    },
}

#[derive(Subcommand)]
enum PresetAction {
    /// List all available style presets
    List,
    /// Show detailed JSON tokens for a named preset
    Show { name: String },
}

#[derive(Subcommand)]
enum UpdateAction {
    /// Check for the latest published version
    Check,
    /// Authorize download and replacement of the runtime and official Skills
    Apply {
        /// Revalidate `policy == auto` and same-major guard before applying without prompting
        #[arg(long)]
        auto: bool,
    },
    /// Read or update the StageCut automatic update policy
    Policy {
        #[command(subcommand)]
        action: Option<PolicyAction>,
    },
}

#[derive(Subcommand)]
enum PolicyAction {
    /// Show the persisted update policy (default)
    Show,
    /// Set the update policy (`ask`, `auto`, or `off`)
    Set {
        /// Policy mode (`ask` default, `auto` same-major with `--yes`, or `off`)
        #[arg(value_enum)]
        policy: update::UpdatePolicy,
        /// Confirm opting into automatic same-major updates
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Serialize)]
struct DoctorReport {
    capture_environment: stagecut::record::CaptureEnvironment,
    ffmpeg_configuration: String,
    ffmpeg_license: String,
    scaling_backend: &'static str,
    self_contained: bool,
    system_fonts_required: bool,
    version: &'static str,
    video_formats: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<update::Status>,
}

fn emit_json<T: Serialize>(value: &T, compact: bool) -> Result<()> {
    let text = if compact {
        serde_json::to_string(value)?
    } else {
        serde_json::to_string_pretty(value)?
    };
    println!("{text}");
    Ok(())
}

fn load_and_compile(screenplay_path: &PathBuf) -> Result<CompiledStory> {
    let sp = load_screenplay(screenplay_path)?;
    CompiledStory::compile_auto(&sp, screenplay_path)
}

fn supports_update_notice(command: &Command) -> bool {
    matches!(
        command,
        Command::Doctor
            | Command::Record { .. }
            | Command::Screenshot { .. }
            | Command::Annotate { .. }
            | Command::EncodeCapture { .. }
            | Command::Render { .. }
            | Command::EnsureCua { .. }
    )
}

fn run(cli: Cli, cached_update: Option<&update::Status>) -> Result<()> {
    let compact = cli.json;
    match cli.command {
        Command::Storyboard { board, screenplay, output } => {
            let report = stagecut::storyboard::process(
                &board, screenplay.as_deref().zip(output.as_deref()),
            )?;
            emit_json(&report, compact)?;
        }
        Command::Schema => {
            let schema = screenplay_schema();
            emit_json(&schema, compact)?;
        }
        Command::Update {
            action,
            check,
            apply,
            auto,
        } => match action {
            Some(action) => {
                if check || apply || auto {
                    bail!("--check, --apply, and --auto cannot be combined with `update` subcommands");
                }
                match action {
                    UpdateAction::Check => emit_json(&update::check()?, compact)?,
                    UpdateAction::Apply { auto } => emit_json(&update::apply(auto)?, compact)?,
                    UpdateAction::Policy { action } => match action.unwrap_or(PolicyAction::Show) {
                        PolicyAction::Show => emit_json(&update::policy::show()?, compact)?,
                        PolicyAction::Set { policy, yes } => {
                            emit_json(&update::policy::set(policy, yes)?, compact)?;
                        }
                    },
                }
            }
            None => {
                if apply {
                    emit_json(&update::apply(auto)?, compact)?;
                } else {
                    emit_json(&update::check()?, compact)?;
                }
            }
        },
        Command::Doctor => {
            let ff = Ffmpeg::get()?;
            let report = DoctorReport {
                capture_environment: stagecut::record::detect_capture_environment(),
                ffmpeg_configuration: ff.configuration(),
                ffmpeg_license: ff.license(),
                scaling_backend: "cpu",
                self_contained: true,
                system_fonts_required: false,
                version: env!("CARGO_PKG_VERSION"),
                video_formats: available_video_formats()?,
                update: cached_update.cloned(),
            };
            emit_json(&report, compact)?;
        }
        Command::EnsureCua { status, yes } => {
            emit_json(&cua::ensure(status, yes)?, compact)?;
        }
        Command::Record {
            list,
            request_permission,
            screen,
            window,
            system_audio,
            show_keys,
            show_pointer,
            output,
            fps,
            duration_ms,
            cursor,
        } => {
            let req = RecordRequest {
                list,
                request_permission,
                screen,
                window,
                system_audio,
                show_keys,
                show_pointer,
                output,
                fps,
                duration_ms,
                cursor,
            };
            let result = run_record(&req)?;
            emit_json(&result, compact)?;
        }
        Command::Screenshot {
            screen,
            window,
            output,
            cursor,
        } => {
            let req = ScreenshotRequest {
                screen,
                window,
                output,
                cursor,
            };
            let report = run_screenshot(&req)?;
            emit_json(&report, compact)?;
        }
        Command::Annotate {
            input,
            annotations,
            output,
        } => {
            let report = annotate_screenshot(&input, &annotations, &output)?;
            emit_json(&report, compact)?;
        }
        Command::EncodeCapture {
            manifest,
            output,
            fps,
        } => {
            let output = output.unwrap_or_else(|| manifest.with_extension("capture.mp4"));
            let report = encode_capture(&manifest, &output, fps)?;
            emit_json(&report, compact)?;
        }
        Command::Validate { screenplay } => {
            let story = load_and_compile(&screenplay)?;
            let report = story.validate_report();
            emit_json(&report, compact)?;
        }
        Command::Render {
            screenplay,
            output,
            narration,
        } => {
            let story = load_and_compile(&screenplay)?;
            let output = output.unwrap_or_else(|| screenplay.with_extension("mp4"));
            let report = render_screenplay_with_narration(&story, &output, narration.as_deref())?;
            emit_json(&report, compact)?;
        }
        Command::Frame {
            screenplay,
            at_ms,
            output,
        } => {
            let story = load_and_compile(&screenplay)?;
            render_single_frame(&story, at_ms, &output)?;
        }
        Command::Inspect { video } => {
            let info = inspect_video(&video)?;
            emit_json(&info, compact)?;
        }
        Command::Lint {
            screenplay,
            platform,
        } => {
            let sp = load_screenplay(&screenplay)?;
            let story = CompiledStory::compile_auto(&sp, &screenplay)?;
            let report = lint_screenplay(&story, &sp, platform.map(Into::into));
            emit_json(&report, compact)?;
        }
        Command::ReviewSheet { screenplay, output } => {
            let story = load_and_compile(&screenplay)?;
            let report = render_review_sheet(&story, &output)?;
            emit_json(&report, compact)?;
        }
        Command::AutoCamera {
            screenplay,
            output,
            zoom,
            trim_idle,
        } => {
            if output.exists() {
                bail!("Refusing to overwrite existing output {}", output.display());
            }
            let mut sp = load_screenplay(&screenplay)?;
            if trim_idle && !sp.recording.path.trim().is_empty() {
                let root = screenplay
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                let vid = root.join(&sp.recording.path);
                let idle_clips = detect_idle_clips(&vid, &sp.recording.events, 2500, 5.0)?;
                if !idle_clips.is_empty() {
                    sp.edit.clips = idle_clips;
                }
            }
            let story = CompiledStory::compile_auto(&sp, &screenplay)?;
            let cfg = AutoCameraConfig {
                enabled: true,
                zoom,
                cluster_ms: 1400,
                dwell_ms: 1200,
                return_ms: 500,
                deadzone_px: 90.0,
            };
            let kfs = generate_auto_camera(
                &story.pointer_events,
                story.crop,
                story.story_duration_ms,
                &cfg,
            );
            if !kfs.is_empty() {
                sp.edit.camera = keyframes_to_screenplay_camera(&kfs, story.crop);
            }
            let out_dir = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            if !out_dir.exists() {
                std::fs::create_dir_all(out_dir)?;
            }
            let mut tmp = tempfile::NamedTempFile::new_in(out_dir)?;
            serde_json::to_writer_pretty(&mut tmp, &sp)?;
            tmp.persist_noclobber(&output)?;
            emit_json(
                &serde_json::json!({
                    "output": output.to_string_lossy(),
                    "keyframes": sp.edit.camera.len(),
                    "clips": sp.edit.clips.len(),
                }),
                compact,
            )?;
        }
        Command::RecordCli {
            output,
            cols,
            rows,
            title,
            command,
        } => {
            let Some((program, args)) = command.split_first() else {
                bail!("Command must not be empty");
            };
            let report = record_cli_to_cast(&output, cols, rows, title.as_deref(), program, args)?;
            emit_json(&report, compact)?;
        }
        Command::DetectBeats { audio } => {
            let report = detect_beats(&audio)?;
            emit_json(&report, compact)?;
        }
        Command::VlogAssemble {
            input_dir,
            inputs,
            output,
            bgm,
            preset,
            look,
            title,
            location,
            duration_ms,
            fps,
        } => {
            let resolved_preset: RenderPreset = preset.into();
            let resolved_look = look.resolve(resolved_preset);
            let report = assemble_vlog(&VlogAssembleOptions {
                input_dir,
                inputs,
                output,
                bgm,
                preset: resolved_preset,
                look: resolved_look,
                title,
                location,
                target_duration_ms: duration_ms,
                fps,
            })?;
            emit_json(&report, compact)?;
        }
        Command::Profile { action } => match action.unwrap_or(ProfileAction::Show) {
            ProfileAction::Show => {
                let p = load_profile()?;
                emit_json(&p, compact)?;
            }
            ProfileAction::Set {
                accent,
                language,
                fps,
                sfx,
                preset,
                backdrop,
                caption_position,
                caption_theme,
            } => {
                let mut p = load_profile()?;
                if let Some(a) = accent {
                    stagecut::screenplay::parse_hex_color(&a)?;
                    p.default_accent = a;
                }
                if let Some(l) = language {
                    p.language = l;
                }
                if let Some(f) = fps {
                    p.default_fps = f.clamp(15, 120);
                }
                if let Some(s) = sfx {
                    p.sfx_enabled = s;
                }
                if let Some(pr) = preset {
                    p.default_preset = Some(pr.into());
                }
                if let Some(b) = backdrop {
                    p.default_backdrop = match b.to_ascii_lowercase().as_str() {
                        "ocean" => DesktopPreset::Ocean,
                        "dusk" => DesktopPreset::Dusk,
                        "dawn" => DesktopPreset::Dawn,
                        other => bail!("Unknown backdrop preset '{other}' (use ocean, dusk, or dawn)"),
                    };
                }
                if let Some(cp) = caption_position {
                    p.caption_position = match cp.to_ascii_lowercase().as_str() {
                        "auto" => CaptionPosition::Auto,
                        "top" => CaptionPosition::Top,
                        "bottom" => CaptionPosition::Bottom,
                        other => bail!("Unknown caption_position '{other}'"),
                    };
                }
                if let Some(ct) = caption_theme {
                    p.caption_theme = match ct.to_ascii_lowercase().as_str() {
                        "auto" => CaptionTheme::Auto,
                        "dark" => CaptionTheme::Dark,
                        "light" => CaptionTheme::Light,
                        other => bail!("Unknown caption_theme '{other}'"),
                    };
                }
                let saved_at = save_profile(&p)?;
                emit_json(&serde_json::json!({"path": saved_at, "profile": p}), compact)?;
            }
        },
        Command::Narrate {
            screenplay,
            output,
            out_screenplay,
            voice,
            engine,
            rate,
            pad_ms,
            lead_ms,
            from_captions,
            lang,
        } => {
            let report = synthesize_and_pace(&NarrateOptions {
                screenplay_path: screenplay,
                out_narration: output,
                out_screenplay,
                voice,
                engine,
                rate,
                pad_ms,
                lead_ms,
                from_captions,
                subtitle_lang: lang,
            })?;
            emit_json(&report, compact)?;
        }
        Command::Preset { action } => match action.unwrap_or(PresetAction::List) {
            PresetAction::List => {
                emit_json(&list_presets(), compact)?;
            }
            PresetAction::Show { name } => {
                let Some(preset) = find_preset(&name) else {
                    bail!("Unknown preset '{name}'. Run `stagecut preset list` to inspect options.");
                };
                emit_json(&preset, compact)?;
            }
        },
        Command::Project { action } => match action {
            ProjectAction::Init {
                output,
                from_screenplay,
                name,
                preset,
                fps,
            } => {
                if output.join("content.otio").exists() {
                    bail!(
                        "Refusing to overwrite existing project {}",
                        output.display()
                    );
                }
                let tl = if let Some(sp_path) = from_screenplay {
                    let sp = load_screenplay(&sp_path)?;
                    otio_from_screenplay(&sp, name.as_deref())
                } else {
                    create_empty_project_timeline(
                        name.as_deref().unwrap_or("StageCut Project"),
                        fps,
                        preset.map(Into::into),
                    )
                };
                let bundle = OtiodBundle::create(&output, &tl)?;
                let report = inspect_project(&bundle, &tl);
                emit_json(&report, compact)?;
            }
            ProjectAction::Validate { project } => {
                let (bundle, tl) = OtiodBundle::open(&project)?;
                let report = validate_otio(&tl, Some(&bundle))?;
                emit_json(&report, compact)?;
                if !report.valid {
                    bail!("OTIO project validation failed with {} errors", report.errors.len());
                }
            }
            ProjectAction::Inspect { project } => {
                let (bundle, tl) = OtiodBundle::open(&project)?;
                let report = inspect_project(&bundle, &tl);
                emit_json(&report, compact)?;
            }
            ProjectAction::ApplyOps { project, ops_file } => {
                let (bundle, mut tl) = OtiodBundle::open(&project)?;
                let raw = std::fs::read_to_string(&ops_file)?;
                let trimmed = raw.trim_start_matches('\u{feff}').trim();
                let ops: Vec<EditCommand> = if trimmed.starts_with('[') {
                    serde_json::from_str(trimmed)?
                } else {
                    vec![serde_json::from_str(trimmed)?]
                };
                let receipt = apply_commands(&bundle, &mut tl, &ops)?;
                emit_json(&receipt, compact)?;
            }
            ProjectAction::Undo { project } => {
                let (bundle, _) = OtiodBundle::open(&project)?;
                let restored = undo_last(&bundle)?;
                let report = inspect_project(&bundle, &restored);
                emit_json(&report, compact)?;
            }
            ProjectAction::ExportScreenplay { project, output } => {
                if output.exists() {
                    bail!("Refusing to overwrite existing screenplay {}", output.display());
                }
                let (_, tl) = OtiodBundle::open(&project)?;
                let sp = otio_to_screenplay(&tl)?;
                let out_dir = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                if !out_dir.exists() {
                    std::fs::create_dir_all(out_dir)?;
                }
                let mut tmp = tempfile::NamedTempFile::new_in(out_dir)?;
                serde_json::to_writer_pretty(&mut tmp, &sp)?;
                tmp.persist_noclobber(&output)?;
                emit_json(
                    &serde_json::json!({
                        "output": output.to_string_lossy(),
                        "scenes": sp.edit.scenes.len(),
                        "captions": sp.edit.captions.len(),
                        "revision": tl.revision(),
                    }),
                    compact,
                )?;
            }
        },
        Command::Lut { action } => match action {
            LutAction::List => {
                emit_json(
                    &serde_json::json!({ "presets": LutPreset::all_names() }),
                    compact,
                )?;
            }
            LutAction::Generate {
                preset,
                output,
                size,
            } => {
                let Some(lut_preset) = LutPreset::from_name(&preset) else {
                    bail!(
                        "Unknown LUT preset '{preset}'. Available: {}",
                        LutPreset::all_names().join(", ")
                    );
                };
                let lut = build_preset_lut(lut_preset, size)?;
                lut.write_file(&output)?;
                emit_json(
                    &serde_json::json!({
                        "output": output.to_string_lossy(),
                        "preset": lut_preset.as_str(),
                        "title": lut.title,
                        "size": lut.size,
                        "entries": lut.data.len(),
                    }),
                    compact,
                )?;
            }
        },
        Command::Registry => {
            let reg = effect_manifest_registry();
            emit_json(&reg, compact)?;
        }
        Command::Motion {
            screenplay,
            step_ms,
        } => {
            if step_ms <= 0 {
                bail!("Motion step must be positive");
            }
            let story = load_and_compile(&screenplay)?;
            let points = sample_motion_curve(&story, step_ms);
            emit_json(&points, compact)?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    if update::handle_worker(&raw_args[1..]) {
        return ExitCode::SUCCESS;
    }
    let wants_json = raw_args.iter().any(|a| a == "--json");

    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            if e.use_stderr() {
                if wants_json {
                    let payload = serde_json::json!({
                        "error": { "message": e.to_string().trim() }
                    });
                    eprintln!("{payload}");
                } else {
                    eprint!("{e}");
                }
                return ExitCode::from(e.exit_code() as u8);
            } else {
                print!("{e}");
                return ExitCode::SUCCESS;
            }
        }
    };

    let json_err = cli.json;
    let is_doctor = matches!(&cli.command, Command::Doctor);
    let cached_update = if supports_update_notice(&cli.command) {
        update::cached_status()
    } else {
        None
    };
    if !json_err {
        update::report_notice(cached_update.as_ref(), false);
    }
    match run(cli, cached_update.as_ref()) {
        Ok(()) => {
            if json_err && !is_doctor {
                update::report_notice(cached_update.as_ref(), true);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            let msg = format!("{err:#}");
            if json_err {
                let payload = serde_json::json!({
                    "error": { "message": msg }
                });
                eprintln!("{payload}");
            } else {
                eprintln!("stagecut: {msg}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_update_and_policy_commands() {
        let cli = Cli::try_parse_from(["stagecut", "update", "check", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Check),
                check: false,
                apply: false,
                auto: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "apply"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Apply { auto: false }),
                check: false,
                apply: false,
                auto: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "apply", "--auto"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Apply { auto: true }),
                check: false,
                apply: false,
                auto: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "--check", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Update {
                action: None,
                check: true,
                apply: false,
                auto: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "--apply"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: None,
                check: false,
                apply: true,
                auto: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "--apply", "--auto"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: None,
                check: false,
                apply: true,
                auto: true
            }
        ));

        assert!(Cli::try_parse_from(["stagecut", "update", "--auto"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "--check", "--auto"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "--check", "--apply"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "check", "--check"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "apply", "--apply"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "policy", "--check"]).is_err());

        for bad in [
            ["stagecut", "update", "--check", "check"].as_slice(),
            ["stagecut", "update", "--apply", "check"].as_slice(),
            ["stagecut", "update", "--check", "apply"].as_slice(),
            ["stagecut", "update", "--apply", "apply"].as_slice(),
            ["stagecut", "update", "--apply", "--auto", "apply"].as_slice(),
            ["stagecut", "update", "--check", "policy"].as_slice(),
            ["stagecut", "update", "--apply", "policy"].as_slice(),
        ] {
            let cli = Cli::try_parse_from(bad).unwrap();
            assert!(run(cli, None).is_err(), "expected rejection for {bad:?}");
        }

        for interactive in [
            ["stagecut", "doctor"].as_slice(),
            ["stagecut", "record", "--list"].as_slice(),
            ["stagecut", "screenshot", "--screen", "0", "-o", "out.png"].as_slice(),
            ["stagecut", "annotate", "in.png", "ann.json", "-o", "out.png"].as_slice(),
            ["stagecut", "encode-capture", "manifest.json"].as_slice(),
            ["stagecut", "render", "sp.json"].as_slice(),
            ["stagecut", "ensure-cua", "--status"].as_slice(),
        ] {
            let cli = Cli::try_parse_from(interactive).unwrap();
            assert!(
                supports_update_notice(&cli.command),
                "expected notice enabled for {interactive:?}"
            );
        }

        for bypassed in [
            ["stagecut", "schema"].as_slice(),
            ["stagecut", "validate", "sp.json"].as_slice(),
            ["stagecut", "inspect", "v.mp4"].as_slice(),
            ["stagecut", "frame", "sp.json", "--at-ms", "0", "-o", "f.png"].as_slice(),
            ["stagecut", "motion", "sp.json"].as_slice(),
            ["stagecut", "update", "check"].as_slice(),
        ] {
            let cli = Cli::try_parse_from(bypassed).unwrap();
            assert!(
                !supports_update_notice(&cli.command),
                "expected notice bypassed for {bypassed:?}"
            );
        }

        let cli = Cli::try_parse_from(["stagecut", "update", "policy"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Policy { action: None }),
                ..
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "policy", "show"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Policy {
                    action: Some(PolicyAction::Show)
                }),
                ..
            }
        ));

        let cli =
            Cli::try_parse_from(["stagecut", "update", "policy", "set", "auto", "--yes"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Policy {
                    action: Some(PolicyAction::Set {
                        policy: update::UpdatePolicy::Auto,
                        yes: true
                    })
                }),
                ..
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "policy", "set", "auto"]).unwrap();
        assert!(run(cli, None).is_err());
    }

    #[test]
    fn parses_project_lut_registry_and_mobile_presets() {
        let cli = Cli::try_parse_from([
            "stagecut",
            "vlog-assemble",
            "--preset",
            "wecom",
            "--look",
            "auto",
            "-o",
            "out.json",
        ])
        .unwrap();
        assert!(matches!(cli.command, Command::VlogAssemble { .. }));
        assert_eq!(
            CliLook::Auto.resolve(RenderPreset::Wecom),
            ColorPreset::MobileBrightFilm
        );
        assert_eq!(
            CliLook::Auto.resolve(RenderPreset::Wechat),
            ColorPreset::MobileBrightFilm
        );
        assert_eq!(CliLook::Auto.resolve(RenderPreset::Pr), ColorPreset::None);
        assert_eq!(
            CliLook::None.resolve(RenderPreset::Wecom),
            ColorPreset::None
        );

        assert!(Cli::try_parse_from(["stagecut", "registry", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["stagecut", "lut", "list"]).is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "lut",
            "generate",
            "--preset",
            "mobile_bright_film",
            "-o",
            "mobile.cube",
            "--size",
            "33"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "project",
            "init",
            "demo.otiod",
            "--preset",
            "wechat"
        ])
        .is_ok());
    }
}

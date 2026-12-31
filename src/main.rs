mod cua;
use stagecut::update;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use serde::Serialize;

use stagecut::analyze_ref::{analyze_reference_with_options, parse_crop_spec, AnalyzeRefOptions};
use stagecut::annotation::annotate_screenshot;
use stagecut::audit::{audit_with_regions, MotionRegion};
use stagecut::auto_camera::{direct_recording, DirectorOptions};
use stagecut::capture::encode_capture;
use stagecut::effects::lut3d::{build_preset_lut, LutPreset};
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::library::{
    delete_library_item, find_library_item, list_library_entries, resolve_template_spec,
    save_library_item_from_file, LibraryKind, LibraryScope,
};
use stagecut::matting::{generate_matte, resolve_matte_source, MatteInput};
use stagecut::media::beats::detect_beats;
use stagecut::media::{
    available_video_formats, inspect_video, is_video_path, render_screenplay_range,
    render_single_frame, render_with_encoder,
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
    apply_commands, effect_manifest_registry, inspect_project, instantiate_template_from,
    latest_dirty_range_ms, undo_last, EditCommand,
};
use stagecut::qa::{
    lint_screenplay, render_review_sheet, render_review_sheet_from_video,
    render_review_strip_from_story, render_review_strip_from_video,
};
use stagecut::record::{
    run_record_observed, run_screenshot, CursorMode, RecordRequest, ScreenshotRequest,
};
use stagecut::screenplay::{
    load_screenplay, screenplay_schema, CaptionPosition, CaptionTheme, ColorPreset, DesktopPreset,
    RenderPreset, DEFAULT_FPS,
};
use stagecut::smart_cut::{self, SmartCutOptions};
use stagecut::terminal::record_cli_to_cast;
use stagecut::vlog::{assemble_vlog, VlogAssembleOptions};

// Local candidates carry SemVer build metadata without changing release manifests.
const VERSION_STRING: &str = env!("STAGECUT_BUILD_VERSION");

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

    /// Plan evidence-aware cuts and continuous time remapping from a recording screenplay
    SmartCut {
        screenplay: PathBuf,
        /// Optional SRT transcript used to protect spoken words and align gap cuts
        #[arg(long)]
        transcript: Option<PathBuf>,
        /// Optional `stagecut detect-beats --json` output for beat-aligned cut boundaries
        #[arg(long)]
        beats: Option<PathBuf>,
        /// Measure low-change idle spans locally from decoded frames
        #[arg(long)]
        detect_idle: bool,
        /// JSON file with positively marked idle spans: {"idle_ms":[[start,end],...]}
        #[arg(long)]
        idle_annotations: Option<PathBuf>,
        /// Minimum removable gap in source milliseconds
        #[arg(long, default_value_t = 1400)]
        min_gap_ms: i64,
        /// Context kept before and after each removed gap in source milliseconds
        #[arg(long, default_value_t = 320)]
        keep_context_ms: i64,
        /// Write the remapped screenplay JSON and a sibling `<name>.smart-cut.json` plan
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
    },

    /// List delivery targets or recommend a video, audio and editing profile
    Delivery {
        platform: Option<String>,
        #[arg(long, requires = "platform")]
        source_fps: Option<f64>,
        #[arg(long, default_value = "launch")]
        style: String,
        /// Sustained upload bandwidth for a live encoder handoff
        #[arg(long, requires = "platform")]
        uplink_mbps: Option<f64>,
    },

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
        /// Report browser capabilities and UI Control registry availability without capturing a window
        #[arg(long, requires = "status")]
        browser: bool,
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

        /// Include WASD, arrows, Space, Ctrl+F and Ctrl/Alt/Shift modifiers on keys and mouse gestures
        #[arg(long, requires = "window")]
        show_keys: bool,

        /// Record moves, clicks, double-clicks, holds and drag paths across five mouse buttons (Windows window only)
        #[arg(long, requires = "window")]
        show_pointer: bool,

        /// Fit a resizing Windows window inside the initial video frame (WGC only)
        #[arg(long, requires = "window", conflicts_with = "show_pointer")]
        follow_window_resize: bool,

        /// Wait up to 1..30000 ms for the same Windows window to return. Report missing frames.
        #[arg(
            long,
            requires = "window",
            conflicts_with_all = ["list", "screen"],
            value_parser = clap::value_parser!(u64).range(1..=30_000)
        )]
        window_restore_ms: Option<u64>,

        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        #[arg(long)]
        fps: Option<u32>,

        #[arg(long)]
        duration_ms: Option<u64>,

        /// Include the host cursor in the footage or hide it
        #[arg(long, value_enum)]
        cursor: Option<CursorMode>,

        /// Write append-only lifecycle events for controllers waiting on capture readiness
        #[arg(long, value_name = "JSONL")]
        status_file: Option<PathBuf>,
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

    /// Verify finalized DCC-CUA showcase media and optionally save an editable screenplay
    ImportCua {
        /// Local showcase.manifest.json beside its MP4 segments and capture JSONL
        manifest: PathBuf,
        /// Omit for verification only
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    Validate {
        screenplay: PathBuf,
    },

    Render {
        screenplay: PathBuf,
        /// Destination .mp4 for sharing, .webm for PR workflows, or .gif for animated loops
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Timed speech, recorded dialogue and multilingual subtitle cues
        #[arg(long)]
        narration: Option<PathBuf>,
        /// Optional slice start in story milliseconds for fast partial preview renders
        #[arg(long)]
        start_ms: Option<i64>,
        /// Optional slice end in story milliseconds for fast partial preview renders
        #[arg(long)]
        end_ms: Option<i64>,
        /// Use this FFmpeg executable for NVIDIA H.264 encoding (MP4 only)
        #[arg(long)]
        nvenc_ffmpeg: Option<PathBuf>,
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

    /// Audit an encoded video for cadence stutter, dead frames, flash/black glitches, and EBU R128 loudness
    Audit {
        video: PathBuf,
        /// Measure changed pixels in a named rectangle. Repeat for control regions.
        #[arg(long, value_name = "NAME=X,Y,W,H")]
        region: Vec<MotionRegion>,
        /// Minimum absolute RGB channel difference (1–255) for a changed pixel
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..), default_value_t = 18)]
        threshold: u8,
        /// First encoded timestamp for region measurements only
        #[arg(long, requires = "region")]
        start_ms: Option<i64>,
        /// Exclusive end of the region measurements. Full-film QA is unchanged.
        #[arg(long, requires = "region")]
        end_ms: Option<i64>,
    },

    /// Deconstruct a local or public HTTPS reference video into shot cuts, pacing, palette, beat sync, storyboard sheet, and template
    AnalyzeRef {
        /// Local video path OR public https:// URL (direct .mp4/.webm, YouTube, Bilibili, Vimeo)
        video: String,
        /// Optional path to write a reusable `stagecut.template.v1` JSON matching the reference rhythm
        #[arg(long)]
        out_template: Option<PathBuf>,
        /// Optional path to write a shot-by-shot midpoint storyboard PNG for visual study
        #[arg(long)]
        out_sheet: Option<PathBuf>,
        /// Optional crop rectangle `x,y,width,height` to isolate a browser player from chrome/sidebars
        #[arg(long)]
        crop: Option<String>,
        /// Automatically detect and crop dark letterbox/pillarbox bars
        #[arg(long)]
        auto_crop_bars: bool,
        /// Optional study window start in milliseconds
        #[arg(long)]
        start_ms: Option<i64>,
        /// Optional study window end in milliseconds
        #[arg(long)]
        end_ms: Option<i64>,
        /// Explicit browser name (`chrome`, `edge`, `firefox`, `safari`, `brave`) for user-installed `yt-dlp --cookies-from-browser`
        #[arg(long)]
        cookies_from_browser: Option<String>,
    },

    /// Audit a screenplay for pacing, caption readability, social safe zones, and potential leaks
    Lint {
        screenplay: PathBuf,
        #[arg(long, value_enum)]
        platform: Option<CliPreset>,
    },

    /// Render a 3x3 labeled review contact-sheet PNG from a screenplay JSON or encoded video
    ReviewSheet {
        /// Screenplay `.json` OR encoded `.mp4`/`.webm`/`.mov` video
        screenplay: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Omit script-hint annotations and emit a script-blind muted review checklist
        #[arg(long)]
        blind: bool,
    },

    /// Render a high-res consecutive micro-burst PNG strip around a click, drag, or transition seam
    ReviewStrip {
        /// Screenplay `.json` OR encoded `.mp4`/`.webm`/`.mov` video
        input: PathBuf,
        /// Starting timestamp in milliseconds
        #[arg(long)]
        at_ms: i64,
        /// Number of consecutive frames to render (2..=12)
        #[arg(long, default_value_t = 6)]
        count: usize,
        /// Step between frames in milliseconds (default 67 ms ≈ 2 frames @ 30 fps)
        #[arg(long, default_value_t = 67)]
        step_ms: i64,
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Suppress motion-delta numbers and attach a script-blind muted review checklist
        #[arg(long)]
        blind: bool,
    },

    /// Direct a capture report, recording screenplay or video into editable shots
    AutoCamera {
        input: PathBuf,
        /// Write an editable screenplay, preserving any existing camera by default
        #[arg(short = 'o', long, required_unless_present = "dry_run")]
        output: Option<PathBuf>,
        /// Inspect shots and time savings without writing a file
        #[arg(long, conflicts_with = "output")]
        dry_run: bool,
        /// Maximum magnification, 1.05–6 (default 1.6 or edit.camera_auto.zoom)
        #[arg(long)]
        zoom: Option<f64>,
        /// Hold after the last action, 200–10000 ms
        #[arg(long)]
        dwell_ms: Option<i64>,
        /// Time to zoom or pan to an action, 1–5000 ms
        #[arg(long)]
        response_ms: Option<u32>,
        /// Fade the rendered cursor after 200–60000 idle milliseconds
        #[arg(long)]
        cursor_idle_ms: Option<u32>,
        /// Display recorded mouse buttons, gestures and available modifiers with shortcut feedback
        #[arg(long)]
        mouse_badges: bool,
        /// Allow sparse emphasis on isolated details. May select zero shots
        #[arg(long)]
        spotlight: bool,
        /// Keep the overview and add a local detail lens instead of a camera track
        #[arg(long, conflicts_with = "replace_camera")]
        magnifier: bool,
        /// Analyze local pixel changes if there are no visible clicks, drags or highlights
        #[arg(long, conflicts_with = "focus_track")]
        visual: bool,
        /// Frame clicks with their visible results, or skip video analysis with pointer
        #[arg(long, value_enum, default_value_t)]
        focus_mode: stagecut::auto_camera::FocusMode,
        /// Use external target rectangles in source pixels and source milliseconds
        #[arg(long)]
        focus_track: Option<PathBuf>,
        /// Replace explicit camera keyframes when a new track can be built
        #[arg(long)]
        replace_camera: bool,
        /// Clear existing spotlights before selecting new ones
        #[arg(long, requires = "spotlight")]
        replace_spotlights: bool,
        /// Upper limit, never a quota (default one per started 15 seconds, up to four)
        #[arg(long, requires = "spotlight")]
        max_spotlights: Option<usize>,
        /// Accelerate low-change gaps in the selected clips of a silent edit
        #[arg(long)]
        trim_idle: bool,
        /// Target delivery aspect ratio (e.g. 16:9, 1:1, 9:16) with safe reframing metrics
        #[arg(long)]
        aspect: Option<String>,
        /// Safe framing margin fraction around subjects and control areas, 0.0–0.25
        #[arg(long, requires = "aspect")]
        safe_margin: Option<f64>,
        /// Minimum confidence for external focus-track observations, 0.0–1.0
        #[arg(long, requires = "aspect")]
        min_confidence: Option<f64>,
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

    /// Manage reusable camera curves, Vibe recipes, cards, looks, and `.otiod` templates
    Library {
        #[command(subcommand)]
        action: Option<LibraryAction>,
    },

    /// Inspect or bind a local/HTTPS screenplay template, or instantiate a library project
    Template {
        #[command(subcommand)]
        action: Option<TemplateAction>,
        /// Local template file or a direct HTTPS URL
        source: Option<String>,
        #[arg(long)]
        sha256: Option<String>,
        /// Slot assignment. Paths resolve relative to the output screenplay
        #[arg(long = "input", value_name = "NAME=FILE")]
        inputs: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Generate an opt-in RGBA presenter cutout from an alpha sequence or local ONNX sidecar
    Matte {
        screenplay: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Named `edit.sources` key, or empty for the primary recording
        #[arg(long)]
        source: Option<String>,
        /// Presenter ROI in source pixels as `x,y,width,height` (defaults to `matting.roi`)
        #[arg(long)]
        roi: Option<String>,
        /// Existing numbered RGBA PNG directory carrying alpha
        #[arg(long, conflicts_with_all = ["onnx_program", "onnx_model"])]
        alpha_sequence: Option<PathBuf>,
        /// Authorized local ONNX segmentation runner accepting `<model> <w> <h>` and raw RGBA on stdin
        #[arg(long, requires = "onnx_model")]
        onnx_program: Option<PathBuf>,
        /// Local ONNX model file (opt-in; never downloaded)
        #[arg(long, requires = "onnx_program")]
        onnx_model: Option<PathBuf>,
        /// Extra arguments forwarded to the ONNX sidecar
        #[arg(long, requires = "onnx_program")]
        onnx_arg: Vec<String>,
        /// Minimum mean alpha before a frame falls back (0..=1)
        #[arg(long)]
        min_confidence: Option<f64>,
        /// Matte edge feather radius in source pixels (0..=32)
        #[arg(long)]
        feather: Option<f32>,
        /// Maximum tolerated fallback frame ratio (0..=1)
        #[arg(long)]
        max_fallback_ratio: Option<f64>,
        #[arg(long, default_value_t = 30)]
        fps: u32,
        /// Duration to matte in milliseconds (defaults to the source duration)
        #[arg(long)]
        duration_ms: Option<i64>,
        /// Write an editable screenplay with the generated layer bound under `edit.graphics`
        #[arg(long)]
        out_screenplay: Option<PathBuf>,
    },

    /// Print the AI-friendly self-describing EffectManifest & plugin protocol registry
    Registry,

    /// Expose embedded GuideKit standard annotation protocol (`capabilities`, `schema`, `tools`, `mark`, `call`, `web-sdk`)
    Guidekit {
        #[command(subcommand)]
        action: GuidekitAction,
    },

    #[command(hide = true)]
    Motion {
        screenplay: PathBuf,
        #[arg(long, default_value_t = 20)]
        step_ms: i64,
    },
}

#[derive(Subcommand)]
enum GuidekitAction {
    /// Print GuideKit `guidekit.agent-mark.v1` capabilities JSON
    Capabilities,
    /// Print GuideKit JSON Schema (draft 2020-12) for all 22 mark kinds
    Schema,
    /// Print GuideKit MCP-compatible tool definitions
    Tools,
    /// Evaluate a `guidekit.agent-mark.v1` request from stdin
    Mark,
    /// Execute a `guidekit.tool-call.v1` request from stdin
    Call,
    /// Export the embedded `@guidekit/sdk` Web SDK (`index.mjs`, `dom.mjs`, `canvas.mjs`, `index.d.ts`) and `web_annotate.mjs` recorder
    WebSdk {
        /// Optional output directory to extract `@guidekit/sdk` + `web_annotate.mjs` into (omit to print embedded manifest)
        #[arg(long)]
        out: Option<PathBuf>,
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
    /// Export and render an `.otiod` project (full timeline or fast `--dirty-only` preview of the latest edit)
    Render {
        project: PathBuf,
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Timed narration JSON (optional)
        #[arg(long)]
        narration: Option<PathBuf>,
        /// Render only the merged dirty range from the latest atomic edit (±pad_ms) for fast iteration
        #[arg(long)]
        dirty_only: bool,
        /// Padding in milliseconds around `--dirty-only` edit windows (default 350 ms)
        #[arg(long, default_value_t = 350)]
        pad_ms: i64,
        /// Optional explicit slice start in milliseconds
        #[arg(long)]
        start_ms: Option<i64>,
        /// Optional explicit slice end in milliseconds
        #[arg(long)]
        end_ms: Option<i64>,
    },
}

#[derive(Subcommand)]
enum LibraryAction {
    /// List available motion components and templates (project > user > builtin)
    List {
        #[arg(long, value_enum)]
        kind: Option<LibraryKind>,
        #[arg(long)]
        tag: Option<String>,
    },
    /// Show the full JSON payload and metadata for a library item by id
    Show { id: String },
    /// Save a `stagecut.library_item.v1` or `stagecut.template.v1` JSON into the reusable library
    Save {
        file: PathBuf,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, value_enum, default_value_t = LibraryScope::User)]
        scope: LibraryScope,
        /// Optional preview PNG/GIF copied into library `previews/`
        #[arg(long)]
        preview: Option<PathBuf>,
    },
    /// Delete a saved item from the user or project library
    Delete {
        id: String,
        #[arg(long, value_enum, default_value_t = LibraryScope::User)]
        scope: LibraryScope,
    },
}

#[derive(Subcommand)]
enum TemplateAction {
    /// Instantiate a template file or library template id into a fresh `.otiod` project
    Instantiate {
        /// Path to a `stagecut.template.v1` JSON file OR a library template id (e.g. `tpl_product_launch_3beat`)
        source: String,
        /// Destination `.otiod` directory
        #[arg(short = 'o', long)]
        out: PathBuf,
        /// Slot bindings as `slot_id=value` (repeatable)
        #[arg(long = "var")]
        vars: Vec<String>,
        #[arg(long, default_value_t = DEFAULT_FPS)]
        fps: u32,
        #[arg(long, value_enum)]
        preset: Option<CliPreset>,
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
    runtime: update::RuntimeInfo,
    capture_environment: stagecut::record::CaptureEnvironment,
    ffmpeg_configuration: String,
    ffmpeg_license: String,
    output_formats: Vec<&'static str>,
    scaling_backend: &'static str,
    self_contained: bool,
    system_fonts_required: bool,
    version: &'static str,
    video_formats: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<update::Status>,
}

#[derive(Debug)]
struct RecordingInterrupted;

impl std::fmt::Display for RecordingInterrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recording interrupted. Saved a verified prefix only.")
    }
}

impl std::error::Error for RecordingInterrupted {}

fn require_complete_recording(report: &serde_json::Value) -> Result<()> {
    let capture = &report["capture"];
    if capture["media_verified"] != true {
        anyhow::bail!("Recording was not verified");
    }
    match capture["outcome"].as_str() {
        Some("completed") => Ok(()),
        Some("interrupted") => Err(RecordingInterrupted.into()),
        Some("partial") => anyhow::bail!(
            "Only a partial recording was saved ({})",
            capture["stop_reason"].as_str().unwrap_or("unknown")
        ),
        _ => anyhow::bail!("Recording completion was not confirmed"),
    }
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

fn resolve_cli_range(
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    story_duration_ms: f64,
) -> Result<Option<(i64, i64)>> {
    match (start_ms, end_ms) {
        (None, None) => Ok(None),
        (Some(s), Some(e)) => Ok(Some((s, e))),
        (Some(s), None) => Ok(Some((
            s,
            story_duration_ms.ceil().max((s + 1) as f64) as i64,
        ))),
        (None, Some(e)) => Ok(Some((0, e))),
    }
}

fn load_and_compile(screenplay_path: &std::path::Path) -> Result<CompiledStory> {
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
        Command::Storyboard {
            board,
            screenplay,
            output,
        } => {
            let report = stagecut::storyboard::process(
                &board,
                screenplay.as_deref().zip(output.as_deref()),
            )?;
            emit_json(&report, compact)?;
        }
        Command::Delivery {
            platform,
            source_fps,
            style,
            uplink_mbps,
        } => {
            if let Some(id) = platform {
                let plan = stagecut::delivery::plan(&id, source_fps, &style, uplink_mbps)?;
                emit_json(&plan, compact)?;
            } else {
                emit_json(&stagecut::delivery::TARGETS, compact)?;
            }
        }
        Command::Template {
            action,
            source,
            sha256,
            inputs,
            output,
        } => {
            if let Some(action) = action {
                if source.is_some() || output.is_some() || sha256.is_some() || !inputs.is_empty() {
                    bail!("Do not mix template file bindings with instantiate");
                }
                return run_template_action(action, compact);
            }
            let Some(source) = source else {
                bail!("Provide a template file, HTTPS URL or instantiate subcommand");
            };
            let report =
                stagecut::template::load(&source, sha256.as_deref(), &inputs, output.as_deref())?;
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
                    bail!(
                        "--check, --apply, and --auto cannot be combined with `update` subcommands"
                    );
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
            let video_formats = available_video_formats()?;
            let mut output_formats = video_formats.clone();
            output_formats.push("gif");
            let report = DoctorReport {
                runtime: update::runtime_info(),
                capture_environment: stagecut::record::detect_capture_environment(),
                ffmpeg_configuration: ff.configuration(),
                ffmpeg_license: ff.license(),
                output_formats,
                scaling_backend: "cpu",
                self_contained: true,
                system_fonts_required: false,
                version: VERSION_STRING,
                video_formats,
                update: cached_update.cloned(),
            };
            emit_json(&report, compact)?;
        }
        Command::EnsureCua {
            status,
            yes,
            browser,
        } => {
            let mut report = cua::ensure(status, yes)?;
            if browser {
                report["browser"] = cua::browser_status()?;
            }
            emit_json(&report, compact)?;
        }
        Command::Record {
            list,
            request_permission,
            screen,
            window,
            system_audio,
            show_keys,
            show_pointer,
            follow_window_resize,
            window_restore_ms,
            output,
            fps,
            duration_ms,
            cursor,
            status_file,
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
                status_file,
            };
            let result = run_record_observed(
                &req,
                follow_window_resize,
                window_restore_ms,
                |ready| {
                    if compact {
                        eprintln!("{}", serde_json::json!({ "stagecut_ready": ready }));
                    } else {
                        eprintln!("StageCut ready: first frame accepted by the encoder.");
                    }
                },
                |event| {
                    if compact {
                        eprintln!("{}", serde_json::json!({ "stagecut_finalization": event }));
                    }
                },
            )?;
            emit_json(&result, compact)?;
            if !list {
                require_complete_recording(&result)?;
            }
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
        Command::ImportCua { manifest, output } => {
            let report = stagecut::capture::import_showcase(&manifest, output.as_deref())?;
            emit_json(&report, compact)?;
        }
        Command::Validate { screenplay } => {
            let story = load_and_compile(&screenplay)?;
            let report = story.validate_report();
            emit_json(&report, compact)?;
        }
        Command::SmartCut {
            screenplay,
            transcript,
            beats,
            detect_idle,
            idle_annotations,
            min_gap_ms,
            keep_context_ms,
            output,
        } => {
            let options = SmartCutOptions {
                transcript_srt: transcript,
                beats_json: beats,
                detect_idle,
                idle_annotations,
                min_gap_ms,
                keep_context_ms,
                output,
            };
            let (report, plan) = smart_cut::run(&screenplay, &options)?;
            let payload = serde_json::json!({ "report": report, "plan": plan });
            emit_json(&payload, compact)?;
        }
        Command::Render {
            screenplay,
            output,
            narration,
            start_ms,
            end_ms,
            nvenc_ffmpeg,
        } => {
            let story = load_and_compile(&screenplay)?;
            let range = resolve_cli_range(start_ms, end_ms, story.story_duration_ms)?;
            let output = output.unwrap_or_else(|| screenplay.with_extension("mp4"));
            let report = render_with_encoder(
                &story,
                &output,
                narration.as_deref(),
                range,
                nvenc_ffmpeg.as_deref(),
            )?;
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
        Command::Audit {
            video,
            region,
            threshold,
            start_ms,
            end_ms,
        } => {
            let report = audit_with_regions(&video, &region, threshold, start_ms, end_ms)?;
            emit_json(&report, compact)?;
        }
        Command::AnalyzeRef {
            video,
            out_template,
            out_sheet,
            crop,
            auto_crop_bars,
            start_ms,
            end_ms,
            cookies_from_browser,
        } => {
            let parsed_crop = crop.as_deref().map(parse_crop_spec).transpose()?;
            let report = analyze_reference_with_options(&AnalyzeRefOptions {
                source: video,
                out_template,
                out_sheet,
                crop: parsed_crop,
                auto_crop_bars,
                start_ms,
                end_ms,
                cookies_from_browser,
            })?;
            emit_json(&report, compact)?;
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
        Command::ReviewSheet {
            screenplay,
            output,
            blind,
        } => {
            let report = if is_video_path(&screenplay) {
                render_review_sheet_from_video(&screenplay, &output, blind)?
            } else {
                let story = load_and_compile(&screenplay)?;
                render_review_sheet(&story, &output, blind)?
            };
            emit_json(&report, compact)?;
        }
        Command::ReviewStrip {
            input,
            at_ms,
            count,
            step_ms,
            output,
            blind,
        } => {
            let report = if is_video_path(&input) {
                render_review_strip_from_video(&input, at_ms, count, step_ms, &output, blind)?
            } else {
                let story = load_and_compile(&input)?;
                render_review_strip_from_story(&story, at_ms, count, step_ms, &output, blind)?
            };
            emit_json(&report, compact)?;
        }
        Command::AutoCamera {
            input,
            output,
            dry_run: _,
            zoom,
            dwell_ms,
            response_ms,
            cursor_idle_ms,
            mouse_badges,
            spotlight,
            magnifier,
            visual,
            focus_mode,
            focus_track,
            replace_camera,
            replace_spotlights,
            max_spotlights,
            trim_idle,
            aspect,
            safe_margin,
            min_confidence,
        } => {
            let reframe = aspect
                .as_deref()
                .map(|raw| -> Result<stagecut::auto_camera::ReframeOptions> {
                    Ok(stagecut::auto_camera::ReframeOptions {
                        aspect: stagecut::auto_camera::AspectRatio::parse(raw)?,
                        safe_margin: safe_margin
                            .unwrap_or(stagecut::auto_camera::DEFAULT_SAFE_MARGIN),
                        min_confidence: min_confidence
                            .unwrap_or(stagecut::auto_camera::DEFAULT_MIN_CONFIDENCE),
                    })
                })
                .transpose()?;
            let options = DirectorOptions {
                zoom,
                dwell_ms,
                response_ms,
                cursor_idle_ms,
                mouse_badges,
                spotlight,
                magnifier,
                visual,
                focus_mode,
                focus_track,
                replace_camera,
                replace_spotlights,
                max_spotlights,
                trim_idle,
                reframe,
            };
            let report = direct_recording(&input, output.as_deref(), &options)?;
            emit_json(&report, compact)?;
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
                    p.default_fps = f.clamp(15, stagecut::screenplay::MAX_FPS);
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
                        other => {
                            bail!("Unknown backdrop preset '{other}' (use ocean, dusk, or dawn)")
                        }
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
                emit_json(
                    &serde_json::json!({"path": saved_at, "profile": p}),
                    compact,
                )?;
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
        Command::Preset { action } => {
            match action.unwrap_or(PresetAction::List) {
                PresetAction::List => {
                    emit_json(&list_presets(), compact)?;
                }
                PresetAction::Show { name } => {
                    let Some(preset) = find_preset(&name) else {
                        bail!("Unknown preset '{name}'. Run `stagecut preset list` to inspect options.");
                    };
                    emit_json(&preset, compact)?;
                }
            }
        }
        Command::Project { action } => run_project_action(action, compact)?,
        Command::Library { action } => run_library_action(action, compact)?,
        Command::Lut { action } => run_lut_action(action, compact)?,
        Command::Matte {
            screenplay,
            output,
            source,
            roi,
            alpha_sequence,
            onnx_program,
            onnx_model,
            onnx_arg,
            min_confidence,
            feather,
            max_fallback_ratio,
            fps,
            duration_ms,
            out_screenplay,
        } => {
            let sp = load_screenplay(&screenplay)?;
            let mut config = sp.matting.clone().ok_or_else(|| {
                anyhow::anyhow!("Screenplay requires an explicit `matting` block")
            })?;
            if let Some(source) = source {
                config.source = source;
            }
            if let Some(value) = min_confidence {
                config.min_confidence = value;
            }
            if let Some(value) = feather {
                config.feather = value;
            }
            if let Some(value) = max_fallback_ratio {
                config.max_fallback_ratio = value;
            }
            if let Some(roi) = roi.as_deref() {
                let parts: Vec<f64> = roi
                    .split(',')
                    .map(|s| {
                        s.trim()
                            .parse::<f64>()
                            .with_context(|| format!("Parse roi `{roi}`"))
                    })
                    .collect::<Result<_>>()?;
                if parts.len() != 4 {
                    bail!("roi must be `x,y,width,height` in source pixels");
                }
                config.roi = stagecut::screenplay::Rect {
                    x: parts[0],
                    y: parts[1],
                    width: parts[2],
                    height: parts[3],
                };
            }
            let video = resolve_matte_source(&sp, &screenplay, &config.source)?;
            let info = stagecut::media::inspect_video(&video)?;
            let clip_limit = sp
                .edit
                .clips
                .first()
                .map(|clip| clip.end_ms)
                .unwrap_or(i64::MAX);
            let duration = duration_ms
                .unwrap_or_else(|| info.duration_ms.round().min(clip_limit as f64) as i64)
                .min(clip_limit);
            let input = match (alpha_sequence, onnx_program, onnx_model) {
                (Some(directory), None, None) => MatteInput::AlphaSequence { directory },
                (None, Some(program), Some(model)) => MatteInput::OnnxSidecar {
                    program,
                    model,
                    args: onnx_arg,
                },
                _ => bail!("Provide either --alpha-sequence or --onnx-program with --onnx-model"),
            };
            let report = generate_matte(&screenplay, &sp, &config, input, &output, duration, fps)?;
            if let Some(target) = out_screenplay {
                let mut edited = sp;
                edited.matting = Some(config);
                if let Some(graphic) = report.graphic.clone() {
                    edited.edit.graphics.push(graphic);
                }
                let rebased = rebase_screenplay_paths(&edited, &screenplay, &target)?;
                let target_dir = target
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                std::fs::create_dir_all(target_dir)
                    .with_context(|| format!("Create output directory {}", target_dir.display()))?;
                // Stage the JSON in the target directory and atomically rename it
                // into place so an interrupted write cannot truncate an existing
                // screenplay (including the input screenplay itself).
                let mut tmp = tempfile::NamedTempFile::new_in(target_dir)
                    .with_context(|| format!("Stage {}", target.display()))?;
                serde_json::to_writer_pretty(&mut tmp, &rebased)
                    .with_context(|| format!("Serialize {}", target.display()))?;
                use std::io::Write;
                tmp.flush()
                    .with_context(|| format!("Flush {}", target.display()))?;
                tmp.persist(&target)
                    .with_context(|| format!("Replace {}", target.display()))?;
            }
            emit_json(&report, compact)?;
        }
        Command::Registry => {
            let reg = effect_manifest_registry();
            emit_json(&reg, compact)?;
        }
        Command::Guidekit { action } => {
            use std::io::Read;
            if let GuidekitAction::WebSdk { out } = action {
                const EMBEDDED_WEB_FILES: &[(&str, &str)] = &[
                    (
                        "web_annotate.mjs",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/web_annotate.mjs"
                        ),
                    ),
                    (
                        "guidekit-sdk/index.mjs",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/guidekit-sdk/index.mjs"
                        ),
                    ),
                    (
                        "guidekit-sdk/dom.mjs",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/guidekit-sdk/dom.mjs"
                        ),
                    ),
                    (
                        "guidekit-sdk/canvas.mjs",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/guidekit-sdk/canvas.mjs"
                        ),
                    ),
                    (
                        "guidekit-sdk/index.d.ts",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/guidekit-sdk/index.d.ts"
                        ),
                    ),
                    (
                        "guidekit-sdk/package.json",
                        include_str!(
                            "../plugins/stagecut/skills/stagecut/scripts/guidekit-sdk/package.json"
                        ),
                    ),
                ];
                let mut written = Vec::new();
                if let Some(dir) = out {
                    std::fs::create_dir_all(&dir)
                        .with_context(|| format!("Create {}", dir.display()))?;
                    for (rel, body) in EMBEDDED_WEB_FILES {
                        let dest = dir.join(rel);
                        if let Some(parent) = dest.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        std::fs::write(&dest, body)
                            .with_context(|| format!("Write {}", dest.display()))?;
                        written.push(dest.display().to_string());
                    }
                }
                let report = serde_json::json!({
                    "sdk": "@guidekit/sdk",
                    "protocol": "guidekit.agent-mark.v1",
                    "mark_count": 22,
                    "files": EMBEDDED_WEB_FILES.iter().map(|(k, v)| serde_json::json!({"path": k, "bytes": v.len()})).collect::<Vec<_>>(),
                    "extracted": written,
                });
                emit_json(&report, compact)?;
                return Ok(());
            }
            let raw = match action {
                GuidekitAction::Capabilities => guidekit::agent_capabilities_json(),
                GuidekitAction::Schema => guidekit::agent_mark_request_schema().to_string(),
                GuidekitAction::Tools => guidekit::agent_tools_json(),
                GuidekitAction::Mark | GuidekitAction::Call => {
                    let mut buf = String::new();
                    std::io::stdin().read_to_string(&mut buf)?;
                    let clean = buf.trim_start_matches('\u{feff}');
                    match action {
                        GuidekitAction::Mark => guidekit::render_agent_mark_json(clean)
                            .map_err(|e| anyhow::anyhow!(e))?,
                        GuidekitAction::Call => {
                            guidekit::call_agent_tool_json(clean).map_err(|e| anyhow::anyhow!(e))?
                        }
                        _ => unreachable!(),
                    }
                }
                GuidekitAction::WebSdk { .. } => unreachable!(),
            };
            let val: serde_json::Value = serde_json::from_str(&raw)?;
            emit_json(&val, compact)?;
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

/// Construct a relative path from `base` to `target` using pure lexical
/// components, so cross-directory rebasing works without adding a dependency.
fn relative_path_from(base: &std::path::Path, target: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;

    let norm = |p: &std::path::Path| -> Vec<std::ffi::OsString> {
        let mut parts = Vec::new();
        for comp in p.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.last().is_some_and(|last| last != "..") {
                        parts.pop();
                    } else {
                        parts.push(comp.as_os_str().to_os_string());
                    }
                }
                other => parts.push(other.as_os_str().to_os_string()),
            }
        }
        parts
    };
    let base_parts = norm(base);
    let target_parts = norm(target);
    // Different Windows drive roots have no relative path between them.
    if base_parts.first() != target_parts.first()
        && base_parts.first().is_some_and(|root| {
            root.to_string_lossy().len() == 2 && root.to_string_lossy().ends_with(':')
        })
    {
        return target.to_path_buf();
    }
    let common = base_parts
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = std::path::PathBuf::new();
    for _ in common..base_parts.len() {
        out.push("..");
    }
    for part in &target_parts[common..] {
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Rebase relative asset paths when an output screenplay is written to a
/// different directory than the input screenplay.
fn rebase_screenplay_paths(
    story: &stagecut::screenplay::Screenplay,
    source_path: &std::path::Path,
    target_path: &std::path::Path,
) -> Result<stagecut::screenplay::Screenplay> {
    use serde_json::Value;

    let source_dir = source_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let target_dir = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let source_anchor = std::path::absolute(source_dir)?;
    let target_abs = std::path::absolute(target_dir)?;
    if source_anchor == target_abs {
        return Ok(story.clone());
    }
    // Resolve the existing target directory through symlinks when it exists,
    // so a symlinked export directory still resolves assets from its real
    // location rather than from the symlink's parent.
    let target_anchor = std::fs::canonicalize(&target_abs).unwrap_or_else(|_| target_abs.clone());
    let mut value = serde_json::to_value(story)?;
    fn visit_assets(
        value: &mut Value,
        visit: &mut impl FnMut(&mut String) -> Result<()>,
    ) -> Result<()> {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    if matches!(
                        key.as_str(),
                        "path" | "image" | "logo" | "font_path" | "lut_path" | "directory"
                    ) {
                        if let Value::String(path) = field {
                            visit(path)?;
                            continue;
                        }
                    }
                    visit_assets(field, visit)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit_assets(item, visit)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    visit_assets(&mut value, &mut |path| {
        let trimmed = path.trim();
        if !trimmed.is_empty()
            && !std::path::Path::new(trimmed).is_absolute()
            && !trimmed.contains("://")
            && !trimmed.starts_with("slot:")
        {
            let src = std::path::absolute(source_dir.join(trimmed))?;
            let rel = relative_path_from(&target_anchor, &src)
                .to_string_lossy()
                .replace('\\', "/");
            *path = rel;
        }
        Ok(())
    })?;
    Ok(serde_json::from_value(value)?)
}

#[inline(never)]
fn run_project_action(action: ProjectAction, compact: bool) -> Result<()> {
    match action {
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
                let base = sp_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."));
                let sp = stagecut::template::resolve_project_assets(&sp, base)?;
                let timeline = otio_from_screenplay(&sp, name.as_deref());
                for warning in validate_otio(&timeline, None)?.warnings {
                    eprintln!("Warning: {warning}");
                }
                timeline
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
                bail!(
                    "OTIO project validation failed with {} errors",
                    report.errors.len()
                );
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
                bail!(
                    "Refusing to overwrite existing screenplay {}",
                    output.display()
                );
            }
            let (bundle, tl) = OtiodBundle::open(&project)?;
            let mut sp = otio_to_screenplay(&tl)?;
            let out_dir = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            if !out_dir.exists() {
                std::fs::create_dir_all(out_dir)?;
            }
            if out_dir.canonicalize()? != bundle.root.canonicalize()? {
                sp = stagecut::template::resolve_project_assets(&sp, &bundle.root)?;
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
        ProjectAction::Render {
            project,
            output,
            narration,
            dirty_only,
            pad_ms,
            start_ms,
            end_ms,
        } => {
            let (bundle, tl) = OtiodBundle::open(&project)?;
            let sp = otio_to_screenplay(&tl)?;
            let sp_anchor = bundle.root.join("content.otio");
            let story = CompiledStory::compile_auto(&sp, &sp_anchor)?;
            let range = if start_ms.is_some() || end_ms.is_some() {
                resolve_cli_range(start_ms, end_ms, story.story_duration_ms)?
            } else if dirty_only {
                latest_dirty_range_ms(&bundle, pad_ms)?
            } else {
                None
            };
            let report = render_screenplay_range(&story, &output, narration.as_deref(), range)?;
            emit_json(&report, compact)?;
        }
    }
    Ok(())
}

#[inline(never)]
fn run_library_action(action: Option<LibraryAction>, compact: bool) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match action.unwrap_or(LibraryAction::List {
        kind: None,
        tag: None,
    }) {
        LibraryAction::List { kind, tag } => {
            let entries = list_library_entries(&cwd, kind, tag.as_deref());
            emit_json(&entries, compact)?;
        }
        LibraryAction::Show { id } => {
            let Some(item) = find_library_item(&cwd, &id) else {
                bail!(
                    "Library item '{id}' not found. Run `stagecut library list` to browse available components."
                );
            };
            emit_json(&item, compact)?;
        }
        LibraryAction::Save {
            file,
            id,
            scope,
            preview,
        } => {
            let saved =
                save_library_item_from_file(&cwd, &file, scope, id.as_deref(), preview.as_deref())?;
            emit_json(&saved, compact)?;
        }
        LibraryAction::Delete { id, scope } => {
            let removed = delete_library_item(&cwd, &id, scope)?;
            emit_json(
                &serde_json::json!({
                    "deleted": id,
                    "path": removed.to_string_lossy(),
                }),
                compact,
            )?;
        }
    }
    Ok(())
}

#[inline(never)]
fn run_template_action(action: TemplateAction, compact: bool) -> Result<()> {
    match action {
        TemplateAction::Instantiate {
            source,
            out,
            vars,
            fps,
            preset,
        } => {
            if out.join("content.otio").exists() {
                bail!("Refusing to overwrite existing project {}", out.display());
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let tpl = resolve_template_spec(&cwd, &source)?;
            let mut bindings = BTreeMap::new();
            for pair in vars {
                let Some((k, v)) = pair.split_once('=') else {
                    bail!("Invalid --var '{pair}': expected `slot_id=value`");
                };
                bindings.insert(k.trim().to_string(), v.to_string());
            }
            let receipt = instantiate_template_from(
                &cwd,
                &tpl,
                &bindings,
                &out,
                fps,
                preset.map(Into::into),
            )?;
            emit_json(
                &serde_json::json!({
                    "project": out.to_string_lossy(),
                    "template_id": tpl.id,
                    "receipt": receipt,
                }),
                compact,
            )?;
        }
    }
    Ok(())
}

#[inline(never)]
fn run_lut_action(action: LutAction, compact: bool) -> Result<()> {
    match action {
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
    let recording = matches!(
        &cli.command,
        Command::Record { .. } | Command::EncodeCapture { .. }
    );
    if json_err && matches!(&cli.command, Command::Record { list: false, .. }) {
        eprintln!(
            "{}",
            serde_json::json!({"stagecut_runtime": update::runtime_info()})
        );
    } else if recording && !json_err {
        eprintln!("{}", update::runtime_info());
    } else if !json_err {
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
            if err.is::<RecordingInterrupted>() {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_exit_requires_verified_completed_media_even_when_a_file_was_saved() {
        let report = |outcome, verified| {
            serde_json::json!({
                "capture": {"outcome": outcome, "media_verified": verified, "stop_reason": "duration"}
            })
        };
        assert!(require_complete_recording(&report("completed", true)).is_ok());
        assert!(require_complete_recording(&report("completed", false)).is_err());
        assert!(require_complete_recording(&report("partial", true)).is_err());
        assert!(require_complete_recording(&report("interrupted", true))
            .unwrap_err()
            .is::<RecordingInterrupted>());
        assert!(require_complete_recording(&serde_json::json!({})).is_err());
    }

    #[test]
    fn restore_budget_is_explicit_bounded_and_window_only() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["stagecut", "record"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        for value in ["1", "30000"] {
            assert!(matches!(
                parse(&["--window", "123", "--window-restore-ms", value])
                    .unwrap()
                    .command,
                Command::Record {
                    window_restore_ms: Some(_),
                    ..
                }
            ));
        }
        for value in ["0", "30001", "-1", "invalid"] {
            assert!(parse(&["--window", "123", "--window-restore-ms", value]).is_err());
        }
        assert!(parse(&["--list", "--window-restore-ms", "1"]).is_err());
        assert!(parse(&["--screen", "0", "--window-restore-ms", "1"]).is_err());
    }

    #[test]
    fn short_window_example_selects_exact_window_and_json_notifications() {
        let cli = Cli::try_parse_from([
            "stagecut",
            "record",
            "--window",
            "12345",
            "--fps",
            "30",
            "--duration-ms",
            "15000",
            "-o",
            "dialog.mp4",
            "--json",
        ])
        .unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Record {
                window: Some(ref id),
                window_restore_ms: None,
                screen: None,
                list: false,
                fps: Some(30),
                duration_ms: Some(15000),
                ..
            } if id == "12345"
        ));
    }

    #[test]
    fn rebase_screenplay_paths_rewrites_relative_assets_for_new_directory() {
        use serde_json::json;
        let sp: stagecut::screenplay::Screenplay = serde_json::from_value(json!({
            "version": 1,
            "recording": { "path": "media/source.webm" },
            "edit": {
                "graphics": [{
                    "start_ms": 0,
                    "end_ms": 100,
                    "rect": { "x": 0, "y": 0, "width": 10, "height": 10 },
                    "source": { "kind": "sequence", "directory": "matte-frames", "fps": 30 }
                }]
            },
            "render": { "width": 320, "height": 180, "fps": 10 }
        }))
        .unwrap();
        let rebased = rebase_screenplay_paths(
            &sp,
            std::path::Path::new("a/b/in.json"),
            std::path::Path::new("a/out.json"),
        )
        .unwrap();
        assert_eq!(rebased.recording.path, "b/media/source.webm");
        match &rebased.edit.graphics[0].source {
            stagecut::screenplay::GraphicSource::Sequence { directory, .. } => {
                assert_eq!(directory, "b/matte-frames");
            }
            other => panic!("expected sequence, got {other:?}"),
        }

        let same = rebase_screenplay_paths(
            &sp,
            std::path::Path::new("a/in.json"),
            std::path::Path::new("a/out.json"),
        )
        .unwrap();
        assert_eq!(same.recording.path, "media/source.webm");
    }

    #[cfg(windows)]
    #[test]
    fn relative_path_from_keeps_absolute_target_across_drives() {
        let target = std::path::Path::new("D:/media/source.webm");
        assert_eq!(
            relative_path_from(std::path::Path::new("C:/a/b"), target),
            target
        );
    }

    #[test]
    fn matte_source_override_distinguishes_omitted_and_empty() {
        let omitted = Cli::try_parse_from(["stagecut", "matte", "in.json", "-o", "out"]).unwrap();
        let empty =
            Cli::try_parse_from(["stagecut", "matte", "in.json", "-o", "out", "--source", ""])
                .unwrap();
        let named = Cli::try_parse_from([
            "stagecut",
            "matte",
            "in.json",
            "-o",
            "out",
            "--source",
            "presenter",
        ])
        .unwrap();
        let source_of = |cli: Cli| match cli.command {
            Command::Matte { source, .. } => source,
            _ => panic!("expected matte command"),
        };
        assert_eq!(source_of(omitted), None);
        assert_eq!(source_of(empty), Some(String::new()));
        assert_eq!(source_of(named), Some("presenter".into()));
    }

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
            [
                "stagecut", "annotate", "in.png", "ann.json", "-o", "out.png",
            ]
            .as_slice(),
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
            [
                "stagecut", "frame", "sp.json", "--at-ms", "0", "-o", "f.png",
            ]
            .as_slice(),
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

        // 0.8.0 director workflow commands: audit, analyze-ref, review-strip, library, template, slice render
        assert!(Cli::try_parse_from(["stagecut", "audit", "demo.mp4", "--json"]).is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "analyze-ref",
            "https://www.bilibili.com/video/BV1xx411c7mD",
            "--out-template",
            "ref_tpl.json",
            "--out-sheet",
            "ref_shots.png",
            "--crop",
            "100,80,1280,720",
            "--auto-crop-bars",
            "--start-ms",
            "0",
            "--end-ms",
            "30000",
            "--cookies-from-browser",
            "edge",
            "--json"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "review-sheet",
            "demo.mp4",
            "-o",
            "sheet.png",
            "--blind"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "review-strip",
            "demo.mp4",
            "--at-ms",
            "1200",
            "--count",
            "6",
            "--step-ms",
            "67",
            "-o",
            "strip.png",
            "--blind"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "render",
            "sp.json",
            "--start-ms",
            "1000",
            "--end-ms",
            "3000",
            "-o",
            "slice.mp4"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "project",
            "render",
            "demo.otiod",
            "-o",
            "dirty.mp4",
            "--dirty-only"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["stagecut", "library", "list", "--kind", "template"]).is_ok());
        assert!(Cli::try_parse_from([
            "stagecut",
            "template",
            "instantiate",
            "tpl_styleframe_dcc_reveal",
            "-o",
            "out.otiod",
            "--var",
            "styleframe_image=concept.png",
            "--var",
            "dcc_viewport_clip=blender.mp4",
            "--var",
            "final_render_clip=final.mp4"
        ])
        .is_ok());
    }

    #[test]
    fn output_help_reflects_supported_extensions() {
        use clap::CommandFactory;

        let mut cmd = Cli::command();
        let render_help = cmd
            .find_subcommand_mut("render")
            .unwrap()
            .render_help()
            .to_string();
        assert!(render_help.contains(".mp4"), "{render_help}");
        assert!(render_help.contains(".webm"), "{render_help}");
        assert!(render_help.contains(".gif"), "{render_help}");

        let encode_help = cmd
            .find_subcommand_mut("encode-capture")
            .unwrap()
            .render_help()
            .to_string();
        assert!(encode_help.contains(".mp4"), "{encode_help}");
        assert!(encode_help.contains(".webm"), "{encode_help}");
        assert!(!encode_help.contains(".gif"), "{encode_help}");
    }
}

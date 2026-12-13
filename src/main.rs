mod cua;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};
use clap::{ArgGroup, Parser, Subcommand};
use serde::Serialize;

use stagecut::annotation::annotate_screenshot;
use stagecut::capture::encode_capture;
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::media::{
    available_video_formats, inspect_video, render_screenplay_with_narration, render_single_frame,
};
use stagecut::model::CompiledStory;
use stagecut::motion::sample_motion_curve;
use stagecut::record::{run_record, run_screenshot, CursorMode, RecordRequest, ScreenshotRequest};
use stagecut::screenplay::{load_screenplay, screenplay_schema, DEFAULT_FPS};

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

    #[command(hide = true)]
    Motion {
        screenplay: PathBuf,
        #[arg(long, default_value_t = 20)]
        step_ms: i64,
    },
}

#[derive(Subcommand)]
enum UpdateAction {
    /// Check for the latest published version
    Check,
    /// Authorize download and replacement of the runtime and official Skills
    Apply,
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
    let raw_src = std::path::Path::new(&sp.recording.path);
    let resolved_src = if raw_src.is_absolute() {
        raw_src.to_path_buf()
    } else {
        screenplay_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(raw_src)
    };
    let info = inspect_video(&resolved_src)?;
    CompiledStory::compile(&sp, screenplay_path, &info)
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
        } => match action {
            Some(action) => {
                if check || apply {
                    bail!("--check and --apply cannot be combined with `update` subcommands");
                }
                match action {
                    UpdateAction::Check => emit_json(&update::check()?, compact)?,
                    UpdateAction::Apply => emit_json(&update::apply()?, compact)?,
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
                    emit_json(&update::apply()?, compact)?;
                } else {
                    emit_json(&update::check()?, compact)?;
                }
            }
        },
        Command::Doctor => {
            let ff = Ffmpeg::get()?;
            let report = DoctorReport {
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
    let cached_update = if matches!(&cli.command, Command::Update { .. }) {
        None
    } else {
        update::cached_status()
    };
    if !json_err {
        update::report_notice(cached_update.as_ref(), false);
    }
    match run(cli, cached_update.as_ref()) {
        Ok(()) => {
            if json_err {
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
                apply: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "apply"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: Some(UpdateAction::Apply),
                check: false,
                apply: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "--check", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Update {
                action: None,
                check: true,
                apply: false
            }
        ));

        let cli = Cli::try_parse_from(["stagecut", "update", "--apply"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Update {
                action: None,
                check: false,
                apply: true
            }
        ));

        assert!(Cli::try_parse_from(["stagecut", "update", "--check", "--apply"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "check", "--check"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "apply", "--apply"]).is_err());
        assert!(Cli::try_parse_from(["stagecut", "update", "policy", "--check"]).is_err());

        for bad in [
            ["stagecut", "update", "--check", "check"].as_slice(),
            ["stagecut", "update", "--apply", "check"].as_slice(),
            ["stagecut", "update", "--check", "apply"].as_slice(),
            ["stagecut", "update", "--apply", "apply"].as_slice(),
            ["stagecut", "update", "--check", "policy"].as_slice(),
            ["stagecut", "update", "--apply", "policy"].as_slice(),
        ] {
            let cli = Cli::try_parse_from(bad).unwrap();
            assert!(run(cli, None).is_err(), "expected rejection for {bad:?}");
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
}

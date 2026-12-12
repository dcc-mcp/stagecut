//! Resolve screenshot annotations to a reviewable shot list before capture.
//! Applying that list never invents recording events or dispatches input.

use crate::media::{inspect_video, VideoReader};
use crate::model::{validate_rect, CompiledStory};
use crate::screenplay::{
    load_screenplay, parse_hex_color, Camera, Dimensions, Overlay, Point, Rect, Spotlight,
    SpotlightShape,
};
use anyhow::{bail, ensure, Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod marks;
mod words;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Board {
    dimensions: Dimensions,
    shots: Vec<Shot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    start_ms: i64,
    end_ms: i64,
    #[serde(default)]
    image: Option<PathBuf>,
    target: Target,
    action: Option<String>,
    zoom: Option<f64>,
    padding: Option<f64>,
    focus: Option<Rect>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Box {
        color: Option<String>,
    },
    Arrow {
        color: Option<String>,
    },
    Keyword {
        text: String,
        occurrence: Option<usize>,
        region: Option<Rect>,
    },
    Rect {
        rect: Rect,
    },
}

#[derive(Serialize)]
struct Aim {
    start_ms: i64,
    end_ms: i64,
    action: Option<String>,
    target: Rect,
    center: Point,
    focus: Rect,
    zoom: Option<f64>,
    marker: bool,
}

fn pad(rect: Rect, amount: f64, dims: Dimensions) -> Rect {
    let x = (rect.x - amount).max(0.0);
    let y = (rect.y - amount).max(0.0);
    Rect {
        x,
        y,
        width: (rect.x + rect.width + amount).min(dims.width as f64) - x,
        height: (rect.y + rect.height + amount).min(dims.height as f64) - y,
    }
}

fn locate(shot: &Shot, dims: Dimensions, image: Option<&RgbaImage>) -> Result<Aim> {
    ensure!(
        shot.start_ms >= 0 && shot.end_ms > shot.start_ms,
        "invalid shot interval"
    );
    if let Some(z) = shot.zoom {
        ensure!(
            (1.0..=crate::screenplay::MAX_ZOOM).contains(&z),
            "invalid zoom"
        )
    }
    let pad_px = shot.padding.unwrap_or(32.0);
    ensure!(
        pad_px.is_finite() && pad_px >= 0.0,
        "padding must be non-negative"
    );
    let mut target = if let Target::Rect { rect } = shot.target {
        rect
    } else {
        let frame = image.context("provide a full reference screenshot for planning")?;
        let sx = dims.width as f64 / frame.width() as f64;
        let sy = dims.height as f64 / frame.height() as f64;
        ensure!(
            (sx / sy - 1.0).abs() < 0.015,
            "reference and recording aspect ratios differ, use a full screenshot or explicit rect"
        );
        let r = match &shot.target {
            Target::Keyword {
                text,
                occurrence,
                region,
            } => {
                let area = region.map(|r| Rect {
                    x: r.x / sx,
                    y: r.y / sy,
                    width: r.width / sx,
                    height: r.height / sy,
                });
                words::find(frame, text, occurrence.unwrap_or(1), area)?
            }
            Target::Box { color } | Target::Arrow { color } => {
                let color = color.as_deref().map(parse_hex_color).transpose()?;
                marks::locate(frame, color, matches!(shot.target, Target::Arrow { .. }))?
            }
            Target::Rect { .. } => unreachable!(),
        };
        Rect {
            x: r.x * sx,
            y: r.y * sy,
            width: r.width * sx,
            height: r.height * sy,
        }
    };
    validate_rect(target, dims.width, dims.height)?;
    let marker = matches!(shot.target, Target::Keyword { .. });
    if marker {
        target = pad(target, 3.0, dims)
    }
    if let Some(focus) = shot.focus {
        validate_rect(focus, dims.width, dims.height)?;
        ensure!(shot.padding.is_none(), "choose focus or padding");
        ensure!(
            focus.x <= target.x
                && focus.y <= target.y
                && focus.x + focus.width >= target.x + target.width
                && focus.y + focus.height >= target.y + target.height,
            "focus must enclose the detected target"
        );
    }
    let center = Point {
        x: target.x + target.width / 2.0,
        y: target.y + target.height / 2.0,
    };
    Ok(Aim {
        start_ms: shot.start_ms,
        end_ms: shot.end_ms,
        action: shot.action.clone(),
        target,
        center,
        focus: shot.focus.unwrap_or_else(|| pad(target, pad_px, dims)),
        zoom: shot.zoom,
        marker,
    })
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub fn process(board_path: &Path, apply: Option<(&Path, &Path)>) -> Result<serde_json::Value> {
    let raw = std::fs::read_to_string(board_path)?;
    let board: Board = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
    let dims = board.dimensions;
    ensure!(
        dims.width > 0 && dims.height > 0 && !board.shots.is_empty(),
        "need dimensions and at least one shot"
    );
    let mut base = None;
    if let Some((path, out)) = apply {
        ensure!(
            parent(path).canonicalize()? == parent(out).canonicalize()?,
            "save beside the original screenplay to preserve asset paths"
        );
        ensure!(!out.exists(), "output already exists");
        let sp = load_screenplay(path)?;
        let info = inspect_video(&parent(path).join(&sp.recording.path))?;
        ensure!(
            (info.width, info.height) == (dims.width, dims.height),
            "board dimensions must match recording"
        );
        let story = CompiledStory::compile(&sp, path, &info)?;
        base = Some((sp, story, info, out));
    }
    let mut reader = None;
    let mut aims = Vec::new();
    for (i, shot) in board.shots.iter().enumerate() {
        let aim = (|| -> Result<Aim> {
            if let Some(file) = &shot.image {
                let img = image::open(parent(board_path).join(file))?.into_rgba8();
                return locate(shot, dims, Some(&img));
            }
            if matches!(shot.target, Target::Keyword { .. }) {
                let (_, story, _, _) = base
                    .as_ref()
                    .context("keyword planning needs a reference image")?;
                ensure!(
                    shot.start_ms >= 0
                        && shot.end_ms > shot.start_ms
                        && shot.end_ms as f64 <= story.story_duration_ms,
                    "invalid shot interval"
                );
                let t = story.story_to_source_ms((shot.start_ms as f64 + shot.end_ms as f64) * 0.5);
                if reader.is_none() {
                    reader = Some(VideoReader::open(&story.source_path)?);
                }
                let frame = reader.as_mut().unwrap().frame_at(t)?;
                return locate(shot, dims, Some(frame));
            }
            locate(shot, dims, None)
        })()
        .with_context(|| format!("shots[{i}]"))?;
        if aims
            .last()
            .is_some_and(|last: &Aim| last.end_ms > aim.start_ms)
        {
            bail!("shots must be ordered without overlap")
        }
        aims.push(aim);
    }
    if let Some((mut sp, story, info, out)) = base {
        let drive_camera = aims.iter().any(|a| a.zoom.is_some());
        if drive_camera && !sp.edit.camera.is_empty() {
            bail!("remove shot zooms or the existing camera track to avoid overwriting it")
        }
        let crop = story.crop;
        let home = Point {
            x: crop.x as f64 + crop.width as f64 / 2.0,
            y: crop.y as f64 + crop.height as f64 / 2.0,
        };
        if drive_camera {
            sp.edit.camera.push(Camera {
                at_ms: 0,
                center: home,
                zoom: 1.0,
            });
        }
        for (i, a) in aims.iter().enumerate() {
            let r = a.target;
            ensure!(
                r.x < (crop.x + crop.width) as f64
                    && r.x + r.width > crop.x as f64
                    && r.y < (crop.y + crop.height) as f64
                    && r.y + r.height > crop.y as f64,
                "shots[{i}] target is outside edit.crop"
            );
            sp.edit.highlights.push(Overlay {
                start_ms: a.start_ms,
                end_ms: a.end_ms,
                rect: a.target,
                marker: a.marker,
                label: None,
            });
            sp.edit.spotlights.push(Spotlight {
                start_ms: a.start_ms,
                end_ms: a.end_ms,
                rect: a.focus,
                shape: SpotlightShape::RoundedRect,
                follow_cursor: false,
                dim: 0.32,
                blur: 3.0,
                feather: 88.0,
                vignette: 0.36,
            });
            if let Some(zoom) = a.zoom {
                let ease = ((a.end_ms - a.start_ms) / 4).min(360);
                ensure!(ease > 0, "camera shot too short");
                let camera = &mut sp.edit.camera;
                if camera.last().unwrap().at_ms < a.start_ms {
                    camera.push(Camera {
                        at_ms: a.start_ms,
                        center: home,
                        zoom: 1.0,
                    });
                }
                camera.push(Camera {
                    at_ms: a.start_ms + ease,
                    center: a.center,
                    zoom,
                });
                camera.push(Camera {
                    at_ms: a.end_ms - ease,
                    center: a.center,
                    zoom,
                });
                camera.push(Camera {
                    at_ms: a.end_ms,
                    center: home,
                    zoom: 1.0,
                });
            }
        }
        CompiledStory::compile(&sp, out, &info)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent(out))?;
        serde_json::to_writer_pretty(&mut tmp, &sp)?;
        tmp.persist_noclobber(out)?;
    }
    Ok(serde_json::json!({"dimensions":dims,"shots":aims,"output":apply.map(|(_,p)|p)}))
}

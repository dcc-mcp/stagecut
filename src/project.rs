//! Atomic NLE `EditCommand` Bus, immutable `.stagecut_history.jsonl` Undo Log,
//! reusable `TemplateSpec` slots, and AI-friendly self-describing `EffectManifest` Registry.
//!
//! Shared editorial contract between AI Agents (CLI / MCP) and future CapCut-style visual NLE UIs.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::effects::lut3d::AscCdl;
use crate::effects::stylize::StylizeConfig;
use crate::otio::{
    ensure_valid, Clip, Effect, MediaReference, OtiodBundle, TimeRange, Timeline, TrackItem,
    Transition,
};
use crate::screenplay::{
    Backdrop, BackdropSource, ColorPreset, DesktopPreset, Render, RenderPreset, TransitionKind,
    TransitionSpec,
};

fn default_speed() -> f64 {
    1.0
}

fn default_transition_ms() -> u32 {
    360
}

/// Atomic, undoable non-linear timeline editing operations targeting stable `stagecut.id` identifiers.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditCommand {
    InsertClip {
        track_role: String,
        #[serde(default)]
        before_clip_id: Option<String>,
        clip_id: String,
        name: String,
        media_url: String,
        start_s: f64,
        duration_s: f64,
        #[serde(default = "default_speed")]
        speed: f64,
        #[serde(default)]
        is_image: bool,
    },
    RemoveClip {
        track_role: String,
        clip_id: String,
    },
    TrimClip {
        clip_id: String,
        new_start_s: f64,
        new_duration_s: f64,
    },
    SplitClip {
        clip_id: String,
        at_offset_s: f64,
        new_second_clip_id: String,
    },
    SetColorGrade {
        #[serde(default = "default_color_effect_id")]
        effect_id: String,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        preset: Option<ColorPreset>,
        #[serde(default)]
        lut_path: Option<String>,
        #[serde(default)]
        lut_input_space: Option<crate::effects::lut3d::LutInputSpace>,
        #[serde(default)]
        reset_lut_input_space: bool,
        #[serde(default)]
        lut_intensity: Option<f32>,
        #[serde(default)]
        exposure: Option<f32>,
        #[serde(default)]
        contrast: Option<f32>,
        #[serde(default)]
        saturation: Option<f32>,
        #[serde(default)]
        temperature: Option<f32>,
        #[serde(default)]
        vignette: Option<f32>,
        #[serde(default)]
        grain: Option<f32>,
        #[serde(default)]
        halation: Option<f32>,
        #[serde(default)]
        white_balance: Option<f32>,
        #[serde(default)]
        highlight_rolloff: Option<f32>,
        #[serde(default)]
        layer_blend: Option<crate::screenplay::LayerBlendMode>,
        #[serde(default)]
        cdl: Option<AscCdl>,
    },
    SetStylize {
        #[serde(default = "default_stylize_effect_id")]
        effect_id: String,
        #[serde(default)]
        enabled: Option<bool>,
        stylize: StylizeConfig,
    },
    ToggleEffect {
        effect_id: String,
        enabled: bool,
    },
    SetEffectParam {
        effect_id: String,
        key: String,
        value: Value,
    },
    UpsertCaption {
        caption_id: String,
        start_s: f64,
        duration_s: f64,
        text: String,
    },
    SetAllTransitions {
        kinds: Vec<TransitionKind>,
        #[serde(default = "default_transition_ms")]
        duration_ms: u32,
    },
    SetLayoutMode {
        /// `"fullscreen_cinema"` | `"studio_frame"` | `"vertical_9_16"`
        layout_mode: String,
        #[serde(default)]
        render_preset: Option<RenderPreset>,
        #[serde(default)]
        backdrop_preset: Option<DesktopPreset>,
    },
    SetAudioMix {
        #[serde(default)]
        bgm_gain: Option<f32>,
        #[serde(default)]
        sfx_gain: Option<f32>,
        #[serde(default)]
        duck_db: Option<f32>,
    },
}

fn default_color_effect_id() -> String {
    "eff_color_grade".to_string()
}

fn default_stylize_effect_id() -> String {
    "eff_stylize".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirtyRange {
    pub start_s: f64,
    pub end_s: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandReceipt {
    pub revision: u64,
    pub applied_ids: Vec<String>,
    pub inverse_ops: Vec<EditCommand>,
    pub dirty_ranges: Vec<DirtyRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryEntry {
    revision: u64,
    previous_revision: u64,
    ops: Vec<EditCommand>,
    inverse_ops: Vec<EditCommand>,
    #[serde(default)]
    dirty_ranges: Vec<DirtyRange>,
    snapshot_before: Timeline,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectInspectReport {
    pub name: String,
    pub revision: u64,
    pub fps: f64,
    pub duration_seconds: f64,
    pub layout_mode: String,
    pub history_entries: usize,
    pub tracks: Vec<TrackSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackSummary {
    pub id: String,
    pub role: String,
    pub kind: String,
    pub items: usize,
    pub effects: usize,
    pub clip_ids: Vec<String>,
}

/// Inspect a `.otiod` project bundle and return structured summary metadata for Agents or NLE UIs.
pub fn inspect_project(bundle: &OtiodBundle, timeline: &Timeline) -> ProjectInspectReport {
    let history_entries = fs::read_to_string(bundle.history_path())
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    let layout_mode = timeline
        .metadata
        .get("stagecut")
        .and_then(|v| v.get("layout_mode"))
        .and_then(Value::as_str)
        .unwrap_or("fullscreen_cinema")
        .to_string();
    let tracks = timeline
        .tracks
        .children
        .iter()
        .map(|t| TrackSummary {
            id: t.stagecut_id().to_string(),
            role: t.role().to_string(),
            kind: t.kind.clone(),
            items: t.children.len(),
            effects: t.effects.len(),
            clip_ids: t
                .children
                .iter()
                .filter_map(|item| item.as_clip().and_then(Clip::stagecut_id).map(str::to_owned))
                .collect(),
        })
        .collect();
    ProjectInspectReport {
        name: timeline.name.clone(),
        revision: timeline.revision(),
        fps: timeline.fps(),
        duration_seconds: (timeline.primary_duration_seconds() * 1000.0).round() / 1000.0,
        layout_mode,
        history_entries,
        tracks,
    }
}

fn find_effect_mut<'a>(timeline: &'a mut Timeline, effect_id: &str) -> Option<&'a mut Effect> {
    for eff in &mut timeline.tracks.effects {
        if eff.stagecut_id() == Some(effect_id) {
            return Some(eff);
        }
    }
    for track in &mut timeline.tracks.children {
        for eff in &mut track.effects {
            if eff.stagecut_id() == Some(effect_id) {
                return Some(eff);
            }
        }
        for item in &mut track.children {
            if let TrackItem::Clip(c) = item {
                for eff in &mut c.effects {
                    if eff.stagecut_id() == Some(effect_id) {
                        return Some(eff);
                    }
                }
            }
        }
    }
    None
}

fn find_clip_mut<'a>(timeline: &'a mut Timeline, clip_id: &str) -> Option<&'a mut Clip> {
    for track in &mut timeline.tracks.children {
        for item in &mut track.children {
            if let TrackItem::Clip(c) = item {
                if c.stagecut_id() == Some(clip_id) {
                    return Some(c);
                }
            }
        }
    }
    None
}

/// Atomically apply a batch of `EditCommand` operations to a `.otiod` timeline, validate invariants,
/// persist `content.otio`, and append an immutable snapshot entry to `.stagecut_history.jsonl`.
pub fn apply_commands(
    bundle: &OtiodBundle,
    timeline: &mut Timeline,
    ops: &[EditCommand],
) -> Result<CommandReceipt> {
    if ops.is_empty() {
        bail!("Command batch must contain at least one EditCommand");
    }
    let snapshot_before = timeline.clone();
    let previous_revision = timeline.revision();
    let fps = timeline.fps();

    let mut applied_ids = Vec::new();
    let mut inverse_ops = Vec::new();
    let mut dirty_ranges = Vec::new();

    for op in ops {
        match op {
            EditCommand::InsertClip {
                track_role,
                before_clip_id,
                clip_id,
                name,
                media_url,
                start_s,
                duration_s,
                speed,
                is_image,
            } => {
                if *duration_s <= 0.0 || !speed.is_finite() || *speed <= 0.0 {
                    bail!("insert_clip '{clip_id}' requires positive duration_s and speed");
                }
                let track = timeline
                    .track_by_role_mut(track_role)
                    .ok_or_else(|| anyhow!("Track role '{track_role}' not found"))?;
                let avail = TimeRange::from_seconds(0.0, start_s + duration_s + 1.0, fps);
                let mr = MediaReference::external(
                    media_url.clone(),
                    avail,
                    json!({ "media_kind": if *is_image { "image" } else { "video" } }),
                );
                let mut sc = Map::new();
                sc.insert(
                    "scene_kind".to_string(),
                    json!(if *is_image { "image" } else { "clip" }),
                );
                sc.insert("fit_mode".to_string(), json!("cover"));
                let mut clip = Clip::new(
                    clip_id.clone(),
                    name.clone(),
                    TimeRange::from_seconds(*start_s, *duration_s, fps),
                    mr,
                    Some(sc),
                );
                if (*speed - 1.0).abs() > 1e-4 {
                    clip.effects.push(Effect::linear_time_warp(
                        format!("Speed {:.2}x", speed),
                        *speed,
                        &format!("warp_{clip_id}"),
                    ));
                }
                let insert_idx = if let Some(target_id) = before_clip_id {
                    track
                        .children
                        .iter()
                        .position(|item| item.stagecut_id() == Some(target_id.as_str()))
                        .ok_or_else(|| anyhow!("before_clip_id '{target_id}' not found"))?
                } else {
                    track.children.len()
                };
                let mut offset_s = 0.0;
                for item in track.children.iter().take(insert_idx) {
                    if let TrackItem::Clip(c) = item {
                        offset_s += c.timeline_duration_seconds();
                    }
                }
                track.children.insert(insert_idx, TrackItem::Clip(clip));
                applied_ids.push(clip_id.clone());
                inverse_ops.push(EditCommand::RemoveClip {
                    track_role: track_role.clone(),
                    clip_id: clip_id.clone(),
                });
                dirty_ranges.push(DirtyRange {
                    start_s: offset_s,
                    end_s: offset_s + (*duration_s / (*speed).max(0.1)),
                    reason: format!("insert_clip:{clip_id}"),
                });
            }

            EditCommand::RemoveClip {
                track_role,
                clip_id,
            } => {
                let track = timeline
                    .track_by_role_mut(track_role)
                    .ok_or_else(|| anyhow!("Track role '{track_role}' not found"))?;
                let pos = track
                    .children
                    .iter()
                    .position(|item| item.stagecut_id() == Some(clip_id.as_str()))
                    .ok_or_else(|| anyhow!("Clip '{clip_id}' not found on '{track_role}'"))?;
                let next_id = track
                    .children
                    .get(pos + 1)
                    .and_then(TrackItem::stagecut_id)
                    .map(str::to_owned);
                let removed = track.children.remove(pos);
                if let TrackItem::Clip(c) = removed {
                    let media_url = c
                        .active_media_reference()
                        .and_then(|m| m.target_url)
                        .unwrap_or_default();
                    let is_image = c
                        .metadata
                        .get("stagecut")
                        .and_then(|v| v.get("scene_kind"))
                        .and_then(Value::as_str)
                        == Some("image");
                    let speed = c.speed_scalar();
                    let start_s = c.source_range.start_seconds();
                    let duration_s = c.source_range.duration_seconds();
                    inverse_ops.push(EditCommand::InsertClip {
                        track_role: track_role.clone(),
                        before_clip_id: next_id,
                        clip_id: clip_id.clone(),
                        name: c.name,
                        media_url,
                        start_s,
                        duration_s,
                        speed,
                        is_image,
                    });
                }
                applied_ids.push(clip_id.clone());
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("remove_clip:{clip_id}"),
                });
            }

            EditCommand::TrimClip {
                clip_id,
                new_start_s,
                new_duration_s,
            } => {
                if *new_start_s < 0.0 || *new_duration_s <= 0.0 {
                    bail!("trim_clip '{clip_id}' requires non-negative start and positive duration");
                }
                let clip = find_clip_mut(timeline, clip_id)
                    .ok_or_else(|| anyhow!("Clip '{clip_id}' not found"))?;
                let old_start = clip.source_range.start_seconds();
                let old_dur = clip.source_range.duration_seconds();
                clip.source_range = TimeRange::from_seconds(*new_start_s, *new_duration_s, fps);
                applied_ids.push(clip_id.clone());
                inverse_ops.push(EditCommand::TrimClip {
                    clip_id: clip_id.clone(),
                    new_start_s: old_start,
                    new_duration_s: old_dur,
                });
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("trim_clip:{clip_id}"),
                });
            }

            EditCommand::SplitClip {
                clip_id,
                at_offset_s,
                new_second_clip_id,
            } => {
                let mut found = None;
                for (ti, track) in timeline.tracks.children.iter().enumerate() {
                    if let Some(ci) = track
                        .children
                        .iter()
                        .position(|item| item.stagecut_id() == Some(clip_id.as_str()))
                    {
                        found = Some((ti, ci));
                        break;
                    }
                }
                let (ti, ci) = found.ok_or_else(|| anyhow!("Clip '{clip_id}' not found"))?;
                let track = &mut timeline.tracks.children[ti];
                let orig = match &track.children[ci] {
                    TrackItem::Clip(c) => c.clone(),
                    _ => bail!("Item '{clip_id}' is not a Clip"),
                };
                let orig_start = orig.source_range.start_seconds();
                let orig_dur = orig.source_range.duration_seconds();
                if *at_offset_s <= 0.1 || *at_offset_s >= orig_dur - 0.1 {
                    bail!(
                        "Split offset {at_offset_s:.2}s out of clip bounds (0.1..{:.2}s)",
                        orig_dur - 0.1
                    );
                }

                let mut first = orig.clone();
                first.source_range = TimeRange::from_seconds(orig_start, *at_offset_s, fps);

                let mut second = orig.clone();
                second.name = format!("{} (Part B)", orig.name);
                second.source_range =
                    TimeRange::from_seconds(orig_start + *at_offset_s, orig_dur - *at_offset_s, fps);
                if let Some(sc) = second
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                {
                    sc.insert("id".to_string(), Value::String(new_second_clip_id.clone()));
                }

                track.children[ci] = TrackItem::Clip(first);
                track.children.insert(ci + 1, TrackItem::Clip(second));
                applied_ids.push(clip_id.clone());
                applied_ids.push(new_second_clip_id.clone());
                inverse_ops.push(EditCommand::RemoveClip {
                    track_role: track.role().to_string(),
                    clip_id: new_second_clip_id.clone(),
                });
                inverse_ops.push(EditCommand::TrimClip {
                    clip_id: clip_id.clone(),
                    new_start_s: orig_start,
                    new_duration_s: orig_dur,
                });
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("split_clip:{clip_id}"),
                });
            }

            EditCommand::SetColorGrade {
                effect_id,
                enabled,
                preset,
                lut_path,
                lut_input_space,
                reset_lut_input_space,
                lut_intensity,
                exposure,
                contrast,
                saturation,
                temperature,
                vignette,
                grain,
                halation,
                white_balance,
                highlight_rolloff,
                layer_blend,
                cdl,
            } => {
                let eff = find_effect_mut(timeline, effect_id)
                    .ok_or_else(|| anyhow!("Color grade effect '{effect_id}' not found"))?;
                let sc = eff
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| anyhow!("Effect '{effect_id}' missing stagecut metadata"))?;

                let prev_reset_lut_input_space = lut_input_space.is_some()
                    && !sc.contains_key("lut_input_space");
                let reset_white_balance = white_balance.is_some()
                    && !sc.contains_key("white_balance");
                let reset_highlight_rolloff = highlight_rolloff.is_some()
                    && !sc.contains_key("highlight_rolloff");
                let reset_layer_blend = layer_blend.is_some()
                    && !sc.contains_key("layer_blend");
                let prev = EditCommand::SetColorGrade {
                    effect_id: effect_id.clone(),
                    enabled: sc.get("enabled").and_then(Value::as_bool),
                    preset: sc
                        .get("preset")
                        .and_then(|v| serde_json::from_value(v.clone()).ok()),
                    lut_path: sc.get("lut_path").and_then(Value::as_str).map(str::to_owned),
                    lut_input_space: sc
                        .get("lut_input_space")
                        .and_then(|v| serde_json::from_value(v.clone()).ok()),
                    reset_lut_input_space: prev_reset_lut_input_space,
                    lut_intensity: sc
                        .get("lut_intensity")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32),
                    exposure: sc.get("exposure").and_then(Value::as_f64).map(|v| v as f32),
                    contrast: sc.get("contrast").and_then(Value::as_f64).map(|v| v as f32),
                    saturation: sc
                        .get("saturation")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32),
                    temperature: sc
                        .get("temperature")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32),
                    vignette: sc.get("vignette").and_then(Value::as_f64).map(|v| v as f32),
                    grain: sc.get("grain").and_then(Value::as_f64).map(|v| v as f32),
                    halation: sc.get("halation").and_then(Value::as_f64).map(|v| v as f32),
                    white_balance: sc
                        .get("white_balance")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32)
                        .or(if reset_white_balance { Some(0.5) } else { None }),
                    highlight_rolloff: sc
                        .get("highlight_rolloff")
                        .and_then(Value::as_f64)
                        .map(|v| v as f32)
                        .or(if reset_highlight_rolloff { Some(0.0) } else { None }),
                    layer_blend: sc
                        .get("layer_blend")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .or(if reset_layer_blend {
                            Some(crate::screenplay::LayerBlendMode::default())
                        } else {
                            None
                        }),
                    cdl: sc
                        .get("cdl")
                        .and_then(|v| serde_json::from_value(v.clone()).ok()),
                };

                sc.insert("enabled".to_string(), json!(enabled.unwrap_or(true)));
                if let Some(p) = preset {
                    sc.insert("preset".to_string(), serde_json::to_value(p)?);
                }
                if let Some(lp) = lut_path {
                    sc.insert("lut_path".to_string(), json!(lp));
                }
                if let Some(space) = lut_input_space {
                    sc.insert("lut_input_space".to_string(), serde_json::to_value(space)?);
                } else if *reset_lut_input_space {
                    sc.remove("lut_input_space");
                }
                if let Some(li) = lut_intensity {
                    sc.insert("lut_intensity".to_string(), json!(li.clamp(0.0, 1.0)));
                }
                if let Some(v) = exposure {
                    sc.insert("exposure".to_string(), json!(v.clamp(-1.0, 1.0)));
                }
                if let Some(v) = contrast {
                    sc.insert("contrast".to_string(), json!(v.clamp(-1.0, 1.0)));
                }
                if let Some(v) = saturation {
                    sc.insert("saturation".to_string(), json!(v.clamp(-1.0, 1.0)));
                }
                if let Some(v) = temperature {
                    sc.insert("temperature".to_string(), json!(v.clamp(-1.0, 1.0)));
                }
                if let Some(v) = vignette {
                    sc.insert("vignette".to_string(), json!(v.clamp(0.0, 1.0)));
                }
                if let Some(v) = grain {
                    sc.insert("grain".to_string(), json!(v.clamp(0.0, 1.0)));
                }
                if let Some(v) = halation {
                    sc.insert("halation".to_string(), json!(v.clamp(0.0, 1.0)));
                }
                if let Some(v) = white_balance {
                    sc.insert("white_balance".to_string(), json!(v.clamp(0.0, 1.0)));
                } else if reset_white_balance {
                    sc.remove("white_balance");
                }
                if let Some(v) = highlight_rolloff {
                    sc.insert("highlight_rolloff".to_string(), json!(v.clamp(0.0, 1.0)));
                } else if reset_highlight_rolloff {
                    sc.remove("highlight_rolloff");
                }
                if let Some(v) = layer_blend {
                    sc.insert("layer_blend".to_string(), serde_json::to_value(v)?);
                } else if reset_layer_blend {
                    sc.remove("layer_blend");
                }
                if let Some(c) = cdl {
                    sc.insert("cdl".to_string(), serde_json::to_value(c)?);
                }

                applied_ids.push(effect_id.clone());
                inverse_ops.push(prev);
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("set_color_grade:{effect_id}"),
                });
            }

            EditCommand::SetStylize {
                effect_id,
                enabled,
                stylize,
            } => {
                let is_en = enabled.unwrap_or(true);
                if let Some(eff) = find_effect_mut(timeline, effect_id) {
                    let prev_en = eff.is_enabled();
                    let prev_cfg: StylizeConfig = eff
                        .metadata
                        .get("stagecut")
                        .and_then(|v| {
                            let mut obj = v.as_object()?.clone();
                            obj.remove("id");
                            obj.remove("enabled");
                            serde_json::from_value(Value::Object(obj)).ok()
                        })
                        .unwrap_or_default();
                    let mut val = serde_json::to_value(stylize)?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("id".to_string(), json!(effect_id));
                        obj.insert("enabled".to_string(), json!(is_en));
                    }
                    eff.metadata.insert("stagecut".to_string(), val);
                    inverse_ops.push(EditCommand::SetStylize {
                        effect_id: effect_id.clone(),
                        enabled: Some(prev_en),
                        stylize: prev_cfg,
                    });
                } else {
                    let fx = timeline.ensure_track(
                        "track_fx1",
                        "FX1 Global Color & Stylize",
                        "Video",
                        "adjustment_grade",
                    );
                    let mut val = serde_json::to_value(stylize)?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("id".to_string(), json!(effect_id));
                        obj.insert("enabled".to_string(), json!(is_en));
                    }
                    fx.effects.push(Effect::new(
                        "Stylized Painterly / Ink Shader",
                        "stagecut.stylize.v1",
                        val,
                    ));
                    inverse_ops.push(EditCommand::SetStylize {
                        effect_id: effect_id.clone(),
                        enabled: Some(false),
                        stylize: StylizeConfig::default(),
                    });
                }
                applied_ids.push(effect_id.clone());
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("set_stylize:{effect_id}"),
                });
            }

            EditCommand::ToggleEffect { effect_id, enabled } => {
                let eff = find_effect_mut(timeline, effect_id)
                    .ok_or_else(|| anyhow!("Effect '{effect_id}' not found"))?;
                let sc = eff
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| anyhow!("Effect '{effect_id}' missing stagecut metadata"))?;
                let prev = sc.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                sc.insert("enabled".to_string(), json!(*enabled));
                applied_ids.push(effect_id.clone());
                inverse_ops.push(EditCommand::ToggleEffect {
                    effect_id: effect_id.clone(),
                    enabled: prev,
                });
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("toggle_effect:{effect_id}"),
                });
            }

            EditCommand::SetEffectParam {
                effect_id,
                key,
                value,
            } => {
                let eff = find_effect_mut(timeline, effect_id)
                    .ok_or_else(|| anyhow!("Effect '{effect_id}' not found"))?;
                let sc = eff
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| anyhow!("Effect '{effect_id}' missing stagecut metadata"))?;
                let prev = sc.get(key).cloned().unwrap_or(Value::Null);
                sc.insert(key.clone(), value.clone());
                applied_ids.push(effect_id.clone());
                inverse_ops.push(EditCommand::SetEffectParam {
                    effect_id: effect_id.clone(),
                    key: key.clone(),
                    value: prev,
                });
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("set_effect_param:{effect_id}.{key}"),
                });
            }

            EditCommand::UpsertCaption {
                caption_id,
                start_s,
                duration_s,
                text,
            } => {
                if text.trim().is_empty() || *duration_s <= 0.0 || *start_s < 0.0 {
                    bail!("upsert_caption '{caption_id}' requires non-empty text and valid times");
                }
                let track = timeline.ensure_track(
                    "track_v3",
                    "V3 Captions & Callouts",
                    "Video",
                    "captions_callouts",
                );
                let mut params = Map::new();
                params.insert("text".to_string(), json!(text));
                let mr = MediaReference::generator(
                    "stagecut.caption.v1",
                    TimeRange::from_seconds(*start_s, *duration_s, fps),
                    params,
                    json!({ "text": text }),
                );
                let mut sc = Map::new();
                sc.insert("timeline_start_s".to_string(), json!(start_s));
                sc.insert("text".to_string(), json!(text));
                let new_clip = Clip::new(
                    caption_id.clone(),
                    format!("Caption: {}", text.chars().take(18).collect::<String>()),
                    TimeRange::from_seconds(0.0, *duration_s, fps),
                    mr,
                    Some(sc),
                );
                if let Some(pos) = track
                    .children
                    .iter()
                    .position(|item| item.stagecut_id() == Some(caption_id.as_str()))
                {
                    if let TrackItem::Clip(prev) = &track.children[pos] {
                        let prev_sc = prev.metadata.get("stagecut");
                        inverse_ops.push(EditCommand::UpsertCaption {
                            caption_id: caption_id.clone(),
                            start_s: prev_sc
                                .and_then(|s| s.get("timeline_start_s"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0),
                            duration_s: prev.source_range.duration_seconds(),
                            text: prev_sc
                                .and_then(|s| s.get("text"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        });
                    }
                    track.children[pos] = TrackItem::Clip(new_clip);
                } else {
                    track.children.push(TrackItem::Clip(new_clip));
                    inverse_ops.push(EditCommand::RemoveClip {
                        track_role: "captions_callouts".to_string(),
                        clip_id: caption_id.clone(),
                    });
                }
                applied_ids.push(caption_id.clone());
                dirty_ranges.push(DirtyRange {
                    start_s: *start_s,
                    end_s: *start_s + *duration_s,
                    reason: format!("upsert_caption:{caption_id}"),
                });
            }

            EditCommand::SetAllTransitions { kinds, duration_ms } => {
                if kinds.is_empty() {
                    bail!("set_all_transitions requires at least one transition kind");
                }
                let dur = (*duration_ms).clamp(50, 3000);
                let v1 = timeline
                    .track_by_role_mut("primary_video")
                    .ok_or_else(|| anyhow!("primary_video track not found"))?;
                let clips: Vec<TrackItem> = v1
                    .children
                    .iter()
                    .filter(|item| matches!(item, TrackItem::Clip(_)))
                    .cloned()
                    .collect();
                let mut rebuilt = Vec::with_capacity(clips.len() * 2);
                for (i, clip) in clips.into_iter().enumerate() {
                    if i > 0 {
                        let kind = kinds[(i - 1) % kinds.len()];
                        rebuilt.push(TrackItem::Transition(Transition::from_stagecut(
                            &format!("tr_{:02}", i),
                            TransitionSpec {
                                kind,
                                duration_ms: dur,
                                softness: None,
                                motion_blur: None,
                                cubic_zoom_easing: false,
                            },
                            fps,
                        )));
                    }
                    rebuilt.push(clip);
                }
                v1.children = rebuilt;
                applied_ids.push("primary_video:transitions".to_string());
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: "set_all_transitions".to_string(),
                });
            }

            EditCommand::SetLayoutMode {
                layout_mode,
                render_preset,
                backdrop_preset,
            } => {
                let prev_mode = timeline
                    .metadata
                    .get("stagecut")
                    .and_then(|v| v.get("layout_mode"))
                    .and_then(Value::as_str)
                    .unwrap_or("fullscreen_cinema")
                    .to_string();
                let prev_preset = timeline
                    .metadata
                    .get("stagecut")
                    .and_then(|v| v.get("render"))
                    .and_then(|v| v.get("preset"))
                    .and_then(|v| serde_json::from_value(v.clone()).ok());

                if let Some(sc) = timeline
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                {
                    sc.insert("layout_mode".to_string(), json!(layout_mode));
                    if let Some(rp) = render_preset {
                        let (w, h) = rp.dimensions();
                        sc.insert("canvas".to_string(), json!([w, h]));
                        let render_obj = Render {
                            preset: Some(*rp),
                            width: None,
                            height: None,
                            fps: fps.round() as u32,
                            fit: true,
                            loop_crossfade_ms: None,
                        };
                        sc.insert("render".to_string(), serde_json::to_value(render_obj)?);
                    }
                }
                if layout_mode == "studio_frame" {
                    let fx = timeline.ensure_track(
                        "track_fx1",
                        "FX1 Global Color & Stylize",
                        "Video",
                        "adjustment_grade",
                    );
                    let bg = Backdrop {
                        source: BackdropSource::Desktop {
                            preset: backdrop_preset.unwrap_or(DesktopPreset::Dusk),
                        },
                        padding: 36.0,
                        radius: 16.0,
                        shadow: 0.44,
                        blur: None,
                        chrome: None,
                        chrome_theme: Default::default(),
                    };
                    let mut bg_val = serde_json::to_value(&bg)?;
                    if let Some(obj) = bg_val.as_object_mut() {
                        obj.insert("id".to_string(), json!("eff_backdrop"));
                        obj.insert("enabled".to_string(), json!(true));
                    }
                    if let Some(existing) = fx
                        .effects
                        .iter_mut()
                        .find(|e| e.stagecut_id() == Some("eff_backdrop"))
                    {
                        existing.metadata.insert("stagecut".to_string(), bg_val);
                    } else {
                        fx.effects.push(Effect::new(
                            "Studio Backdrop Frame",
                            "stagecut.backdrop.v1",
                            bg_val,
                        ));
                    }
                } else if let Some(bg_eff) = find_effect_mut(timeline, "eff_backdrop") {
                    if let Some(obj) = bg_eff
                        .metadata
                        .get_mut("stagecut")
                        .and_then(Value::as_object_mut)
                    {
                        obj.insert("enabled".to_string(), json!(false));
                    }
                }
                applied_ids.push("timeline:layout_mode".to_string());
                inverse_ops.push(EditCommand::SetLayoutMode {
                    layout_mode: prev_mode,
                    render_preset: prev_preset,
                    backdrop_preset: None,
                });
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: format!("set_layout_mode:{layout_mode}"),
                });
            }

            EditCommand::SetAudioMix {
                bgm_gain,
                sfx_gain,
                duck_db,
            } => {
                let eff = find_effect_mut(timeline, "eff_audio_mix")
                    .ok_or_else(|| anyhow!("eff_audio_mix not found"))?;
                let sc = eff
                    .metadata
                    .get_mut("stagecut")
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| anyhow!("eff_audio_mix missing stagecut metadata"))?;
                sc.insert("enabled".to_string(), json!(true));
                if let Some(g) = bgm_gain {
                    if let Some(bgm) = sc.get_mut("bgm").and_then(Value::as_object_mut) {
                        bgm.insert("gain".to_string(), json!(g.clamp(0.0, 2.0)));
                    }
                }
                if let Some(db) = duck_db {
                    if let Some(bgm) = sc.get_mut("bgm").and_then(Value::as_object_mut) {
                        bgm.insert("duck_db".to_string(), json!(db.clamp(-36.0, 0.0)));
                    }
                }
                if let Some(g) = sfx_gain {
                    if let Some(sfx) = sc.get_mut("sfx").and_then(Value::as_object_mut) {
                        sfx.insert("gain".to_string(), json!(g.clamp(0.0, 2.0)));
                    }
                }
                applied_ids.push("eff_audio_mix".to_string());
                dirty_ranges.push(DirtyRange {
                    start_s: 0.0,
                    end_s: timeline.primary_duration_seconds(),
                    reason: "set_audio_mix".to_string(),
                });
            }
        }
    }

    let next_rev = timeline.bump_revision();
    ensure_valid(timeline, None)?;
    bundle.save(timeline)?;

    inverse_ops.reverse();
    let entry = HistoryEntry {
        revision: next_rev,
        previous_revision,
        ops: ops.to_vec(),
        inverse_ops: inverse_ops.clone(),
        dirty_ranges: dirty_ranges.clone(),
        snapshot_before,
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(bundle.history_path())
        .context("Open .stagecut_history.jsonl")?;
    writeln!(file, "{}", serde_json::to_string(&entry)?)?;

    Ok(CommandReceipt {
        revision: next_rev,
        applied_ids,
        inverse_ops,
        dirty_ranges,
    })
}

/// Undo the most recent atomic `EditCommand` batch by restoring the prior snapshot from `.stagecut_history.jsonl`.
pub fn undo_last(bundle: &OtiodBundle) -> Result<Timeline> {
    let hpath = bundle.history_path();
    let raw = fs::read_to_string(&hpath).context("No undo history available")?;
    let mut lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines.pop().ok_or_else(|| anyhow!("Undo history is empty"))?;
    let entry: HistoryEntry = serde_json::from_str(last)?;

    let restored = entry.snapshot_before;
    ensure_valid(&restored, None)?;
    bundle.save(&restored)?;

    let remaining = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    };
    fs::write(&hpath, remaining)?;
    Ok(restored)
}

/// Compute the merged `[start_ms, end_ms]` dirty window from the most recent atomic edit
/// recorded in `.stagecut_history.jsonl`, padded by `pad_ms` on both ends so transition
/// seams around edited beats can be fast-previewed without re-rendering the entire timeline.
pub fn latest_dirty_range_ms(bundle: &OtiodBundle, pad_ms: i64) -> Result<Option<(i64, i64)>> {
    let hpath = bundle.history_path();
    if !hpath.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&hpath)?;
    let Some(last) = raw.lines().rev().find(|l| !l.trim().is_empty()) else {
        return Ok(None);
    };
    let entry: HistoryEntry = serde_json::from_str(last)?;
    if entry.dirty_ranges.is_empty() {
        return Ok(None);
    }
    let mut min_s = f64::INFINITY;
    let mut max_s = f64::NEG_INFINITY;
    for r in &entry.dirty_ranges {
        if r.start_s < min_s {
            min_s = r.start_s;
        }
        if r.end_s > max_s {
            max_s = r.end_s;
        }
    }
    if !min_s.is_finite() || !max_s.is_finite() || max_s <= min_s {
        return Ok(None);
    }
    let pad = pad_ms.max(0);
    let start_ms = ((min_s * 1000.0).floor() as i64 - pad).max(0);
    let end_ms = ((max_s * 1000.0).ceil() as i64 + pad).max(start_ms + 100);
    Ok(Some((start_ms, end_ms)))
}

/// Declarative reusable project template (`stagecut.template.v1`) with typed swappable slots.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemplateSpec {
    pub schema_version: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub slots: Vec<TemplateSlot>,
    pub default_ops: Vec<EditCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemplateSlot {
    pub slot_id: String,
    /// `"video"` | `"image"` | `"text"` | `"lut"` | `"audio"`
    pub kind: String,
    pub required: bool,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

fn substitute_value_slots(val: &mut Value, replacements: &[(String, String)]) {
    match val {
        Value::String(s) => {
            for (needle, rep) in replacements {
                if s.contains(needle.as_str()) {
                    *s = s.replace(needle.as_str(), rep);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute_value_slots(item, replacements);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                substitute_value_slots(v, replacements);
            }
        }
        _ => {}
    }
}

/// A relative path bound to a media slot is interpreted relative to the invocation directory,
/// not the `.otiod` bundle that later stores it. Convert it to an absolute path when the file
/// actually exists so the render can still open it. Text bindings, URLs, and missing files are
/// returned unchanged.
fn resolve_media_binding(base_dir: &Path, slot_kind: &str, value: &str) -> String {
    let is_media = matches!(slot_kind, "video" | "image" | "audio" | "lut");
    if !is_media {
        return value.to_string();
    }
    let p = Path::new(value);
    if p.is_absolute() || value.trim().is_empty() {
        return value.to_string();
    }
    // Do not rewrite URLs or still-unsubstituted slot placeholders.
    if value.contains("://") || value.contains("{{") {
        return value.to_string();
    }
    let candidate = base_dir.join(p);
    if candidate.is_file() {
        candidate
            .canonicalize()
            .unwrap_or(candidate)
            .to_string_lossy()
            .into_owned()
    } else {
        value.to_string()
    }
}

/// Instantiate a `TemplateSpec` into a fresh `.otiod` bundle by resolving `{{slot_id}}` bindings
/// safely inside JSON string values (preserving Windows backslashes, quotes, and newlines).
pub fn instantiate_template(
    template: &TemplateSpec,
    bindings: &BTreeMap<String, String>,
    out_otiod: &Path,
    fps: u32,
    preset: Option<RenderPreset>,
) -> Result<CommandReceipt> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    instantiate_template_from(&cwd, template, bindings, out_otiod, fps, preset)
}

/// Same as [`instantiate_template`] but resolves media-path bindings against `base_dir`.
pub fn instantiate_template_from(
    base_dir: &Path,
    template: &TemplateSpec,
    bindings: &BTreeMap<String, String>,
    out_otiod: &Path,
    fps: u32,
    preset: Option<RenderPreset>,
) -> Result<CommandReceipt> {
    let mut replacements = Vec::with_capacity(template.slots.len());
    for slot in &template.slots {
        let Some(val) = bindings
            .get(&slot.slot_id)
            .or(slot.default_value.as_ref())
        else {
            if slot.required {
                bail!("Missing required template slot '{}'", slot.slot_id);
            }
            continue;
        };
        let resolved = resolve_media_binding(base_dir, &slot.kind, val);
        replacements.push((format!("{{{{{}}}}}", slot.slot_id), resolved));
    }
    let mut ops_val = serde_json::to_value(&template.default_ops)?;
    substitute_value_slots(&mut ops_val, &replacements);
    let resolved_ops: Vec<EditCommand> =
        serde_json::from_value(ops_val).context("Resolve template operations")?;
    let mut tl = crate::otio::create_empty_project_timeline(&template.name, fps, preset);
    if let Some(sc) = tl.metadata.get_mut("stagecut").and_then(Value::as_object_mut) {
        sc.insert("template_id".to_string(), json!(template.id));
    }
    let bundle = OtiodBundle::create(out_otiod, &tl)?;
    apply_commands(&bundle, &mut tl, &resolved_ops)
}

/// Self-describing parameter metadata for both AI Agents and future visual NLE inspector widgets.
#[derive(Debug, Clone, Serialize)]
pub struct ParamDescriptor {
    pub key: &'static str,
    pub param_type: &'static str,
    pub widget: &'static str,
    pub default: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<&'static str>>,
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectManifest {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub protocol: &'static str,
    pub cost_tier: &'static str,
    pub when_to_use: &'static str,
    pub visual_effect: &'static str,
    pub parameters: Vec<ParamDescriptor>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginProtocolSpec {
    pub layer: &'static str,
    pub protocol: &'static str,
    pub ecosystem_compatibility: &'static str,
    pub execution_model: &'static str,
    pub ai_contract: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectRegistryReport {
    pub schema_version: &'static str,
    pub effects: Vec<EffectManifest>,
    pub plugin_protocols: Vec<PluginProtocolSpec>,
}

/// Return the self-describing Effect & Plugin Protocol Registry (`stagecut registry`).
pub fn effect_manifest_registry() -> EffectRegistryReport {
    EffectRegistryReport {
        schema_version: "stagecut.registry.v1",
        effects: vec![
            EffectManifest {
                id: "stagecut.color_grade.v1",
                name: "3D LUT & Filmic Color Grade",
                category: "color",
                protocol: "cube_lut_tetrahedral",
                cost_tier: "realtime_cpu",
                when_to_use: "Camera vlogs, mobile/WeChat/WeCom sharing brightness calibration, or stylized film palettes. Leave off for desktop software demos where exact UI colors matter.",
                visual_effect: "Applies OCIO-compatible 6-tetrahedra `.cube` 3D LUT interpolation with input color-space / transfer-function validation plus optional linear-light ASC CDL, exposure, white balance, highlight rolloff, contrast, temperature, halation, vignette, organic 35mm grain, and opt-in linear-light overlay blending.",
                parameters: vec![
                    ParamDescriptor {
                        key: "preset",
                        param_type: "enum",
                        widget: "select",
                        default: json!("none"),
                        range: None,
                        choices: Some(vec![
                            "none",
                            "mobile_bright_film",
                            "natural_cinema",
                            "alpine_kodak_2383",
                            "golden_amber",
                            "valorant_graphic",
                            "cinematic_teal_orange",
                            "warm_sunset",
                            "fuji_film",
                            "vivid_pop",
                            "moody_dark",
                            "bw_film",
                        ]),
                        description: "Built-in calibrated 3D LUT or analytic film look. Use `mobile_bright_film` for WeChat/WeCom overcast camera vlogs.",
                    },
                    ParamDescriptor {
                        key: "lut_path",
                        param_type: "string",
                        widget: "file_picker",
                        default: Value::Null,
                        range: None,
                        choices: None,
                        description: "Optional external Iridas `.cube` 3D LUT file path (up to 65^3).",
                    },
                    ParamDescriptor {
                        key: "lut_input_space",
                        param_type: "enum",
                        widget: "select",
                        default: json!("srgb"),
                        range: None,
                        choices: Some(vec!["srgb", "linear_rec709"]),
                        description: "Declared input color space / transfer function of the external LUT. Linear Rec.709 is opt-in; HDR PQ/HLG inputs are rejected.",
                    },
                    ParamDescriptor {
                        key: "lut_intensity",
                        param_type: "float",
                        widget: "slider",
                        default: json!(1.0),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Mix strength between ungraded source and 3D LUT output.",
                    },
                    ParamDescriptor {
                        key: "halation",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.0),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Warm Kodak 5219-style red-orange highlight bloom.",
                    },
                    ParamDescriptor {
                        key: "white_balance",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.5),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Neutral-preserving white balance; 0.5 leaves UI colors exact.",
                    },
                    ParamDescriptor {
                        key: "highlight_rolloff",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.0),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Filmic highlight shoulder compression after exposure.",
                    },
                    ParamDescriptor {
                        key: "layer_blend",
                        param_type: "enum",
                        widget: "select",
                        default: json!("over"),
                        range: None,
                        choices: Some(vec!["over", "linear_screen", "linear_multiply"]),
                        description: "Opt-in linear-light blend mode for graphic overlays.",
                    },
                    ParamDescriptor {
                        key: "cdl",
                        param_type: "object",
                        widget: "json",
                        default: Value::Null,
                        range: None,
                        choices: None,
                        description: "Optional ASC CDL (slope, offset, power, saturation) applied in linear light before the 3D LUT.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.stylize.v1",
                name: "Stylized Painterly & Comic Ink Shader",
                category: "stylize",
                protocol: "native_rust_rayon",
                cost_tier: "heavy_cpu",
                when_to_use: "Stylized game-art montages, high-energy travel reels, or creative teasers inspired by graphic animation.",
                visual_effect: "Runs 4-sector Kuwahara painterly brushwork, soft cel-shading steps, 3x3 Sobel obsidian ink outlines, 45-degree halftones, and radial RGB aberration.",
                parameters: vec![
                    ParamDescriptor {
                        key: "preset",
                        param_type: "enum",
                        widget: "select",
                        default: json!("none"),
                        range: None,
                        choices: Some(vec![
                            "none",
                            "valorant_graphic",
                            "arcane_painterly",
                            "graphic_ink",
                        ]),
                        description: "Curated stylization baseline; numeric fields override individually.",
                    },
                    ParamDescriptor {
                        key: "kuwahara_radius",
                        param_type: "int",
                        widget: "slider",
                        default: json!(0),
                        range: Some([0.0, 6.0]),
                        choices: None,
                        description: "Brushstroke kernel radius (2-4 recommended).",
                    },
                    ParamDescriptor {
                        key: "ink_strength",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.0),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Opacity of 3x3 Sobel obsidian contour outlines.",
                    },
                    ParamDescriptor {
                        key: "halftone_strength",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.0),
                        range: Some([0.0, 0.6]),
                        choices: None,
                        description: "45-degree graphic halftone dot density in mid-shadows.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.transition.v1",
                name: "CapCut-Style & Cinema Transitions",
                category: "transition",
                protocol: "native_rust_rayon",
                cost_tier: "realtime_cpu",
                when_to_use: "Between multi-scene cuts or single-source `clip_transitions` to match energy (dissolves for natural vlogs, diagonal slash / RGB glitch for stylized beat drops).",
                visual_effect: "Blends outgoing and incoming frames using smooth curves, configurable soft wipe edges, directional motion blur, optional equal-power audio crossfades, optical film burns, chromatic glitch slices, or glowing angular wipes.",
                parameters: vec![
                    ParamDescriptor {
                        key: "kind",
                        param_type: "enum",
                        widget: "select",
                        default: json!("crossfade"),
                        range: None,
                        choices: Some(vec![
                            "crossfade",
                            "dip_to_black",
                            "slide_left",
                            "slide_right",
                            "slide_up",
                            "slide_down",
                            "whip_pan",
                            "zoom_through",
                            "film_burn_leak",
                            "rgb_glitch",
                            "diagonal_slash",
                        ]),
                        description: "Transition shader variant.",
                    },
                    ParamDescriptor {
                        key: "duration_ms",
                        param_type: "int",
                        widget: "slider",
                        default: json!(350),
                        range: Some([50.0, 3000.0]),
                        choices: None,
                        description: "Transition duration in milliseconds.",
                    },
                    ParamDescriptor {
                        key: "softness",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.012),
                        range: Some([0.0, 0.25]),
                        choices: None,
                        description: "Soft edge width for wipe/reveal transitions as a fraction of the canvas.",
                    },
                    ParamDescriptor {
                        key: "motion_blur",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.0),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Directional motion blur strength for slides and whip pans.",
                    },
                    ParamDescriptor {
                        key: "audio_crossfade_ms",
                        param_type: "int",
                        widget: "slider",
                        default: json!(0),
                        range: Some([0.0, 3000.0]),
                        choices: None,
                        description: "Equal-power audio crossfade duration centered on clip transitions.",
                    },
                    ParamDescriptor {
                        key: "cubic_zoom_easing",
                        param_type: "bool",
                        widget: "toggle",
                        default: json!(false),
                        range: None,
                        choices: None,
                        description: "Use cubic ease-in/out for zoom_through transitions instead of the default smoothstep.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.camera_auto.v1",
                name: "Automatic recording camera",
                category: "camera",
                protocol: "native_rust",
                cost_tier: "realtime_cpu",
                when_to_use: "Use edit.camera_auto on recording clips, or run auto-camera --dry-run on a capture report. Use --visual only for estimates, --focus-track for measured rectangles.",
                visual_effect: "Frames gestures, widens for rapid actions and pans directly between close shots. Explicit keyframes take precedence.",
                parameters: vec![
                    ParamDescriptor {
                        key: "zoom", param_type: "float", widget: "slider",
                        default: json!(1.6), range: Some([1.05, 6.0]), choices: None,
                        description: "Maximum magnification, reduced to keep the whole interaction in frame.",
                    },
                    ParamDescriptor {
                        key: "dwell_ms", param_type: "int", widget: "slider",
                        default: json!(1200), range: Some([200.0, 10000.0]), choices: None,
                        description: "Preferred hold after a gesture before returning to the overview.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.magnifier.v1",
                name: "Detail lens",
                category: "focus",
                protocol: "native_rust",
                cost_tier: "realtime_cpu",
                when_to_use: "Use edit.magnifiers or auto-camera --magnifier to read controls while keeping a changing viewport in view.",
                visual_effect: "Magnifies masked pixels around a fixed center or the recorded pointer. Captions and cursor stay at normal size.",
                parameters: vec![
                    ParamDescriptor {
                        key: "radius", param_type: "float", widget: "slider",
                        default: json!(112.0), range: Some([24.0, 320.0]), choices: None,
                        description: "Radius in 720p reference pixels.",
                    },
                    ParamDescriptor {
                        key: "zoom", param_type: "float", widget: "slider",
                        default: json!(2.0), range: Some([1.05, 6.0]), choices: None,
                        description: "Magnification inside the lens.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.compare.v1",
                name: "Synchronized comparison",
                category: "layout",
                protocol: "native_rust",
                cost_tier: "realtime_cpu",
                when_to_use: "Use a compare scene with matching source crops for same-camera before and after motion.",
                visual_effect: "Play either or both sources at normal speed from independent offsets. Compare scenes are silent.",
                parameters: vec![
                    ParamDescriptor {
                        key: "play", param_type: "bool", widget: "toggle",
                        default: json!(false), range: None, choices: None,
                        description: "Enable per source side to play from at_ms for the full scene. Off holds a single frame.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.backdrop.v1",
                name: "Studio Desktop Backdrop & Window Chrome",
                category: "layout",
                protocol: "native_rust_skia",
                cost_tier: "realtime_cpu",
                when_to_use: "Software walkthroughs, PR demos, and DCC-MCP showcases. Omit for full-bleed camera vlogs.",
                visual_effect: "Frames recordings inside rounded studio wallpapers, drop shadows, and optional macOS/Browser/Terminal chrome.",
                parameters: vec![
                    ParamDescriptor {
                        key: "preset",
                        param_type: "enum",
                        widget: "select",
                        default: json!("dusk"),
                        range: None,
                        choices: Some(vec!["ocean", "dusk", "dawn"]),
                        description: "Built-in studio wallpaper preset.",
                    },
                    ParamDescriptor {
                        key: "padding",
                        param_type: "float",
                        widget: "slider",
                        default: json!(36.0),
                        range: Some([0.0, 300.0]),
                        choices: None,
                        description: "Outer padding in 720p reference pixels.",
                    },
                ],
            },
            EffectManifest {
                id: "stagecut.subject_matting.v1",
                name: "Opt-in Subject Matting & Transparent Overlays",
                category: "matting",
                protocol: "offline_rgba_alpha_sequence_or_local_onnx_sidecar",
                cost_tier: "offline_prepass",
                when_to_use: "Compose a consented presenter cutout over a recording or UI demo. Never enabled implicitly; prefers existing transparent PNG/alpha sources, with an optional local ONNX model selected by the operator.",
                visual_effect: "Cuts out a declared source ROI, feathers the matte edge, gates each frame on measured mean alpha with explicit fallback to original footage, and binds the generated RGBA sequence as an editable `edit.graphics` layer.",
                parameters: vec![
                    ParamDescriptor {
                        key: "source",
                        param_type: "string",
                        widget: "text",
                        default: json!(""),
                        range: None,
                        choices: None,
                        description: "Named `edit.sources` key, or empty for the primary recording.",
                    },
                    ParamDescriptor {
                        key: "roi",
                        param_type: "string",
                        widget: "rect_picker",
                        default: Value::Null,
                        range: None,
                        choices: None,
                        description: "Presenter region in source video pixels (`x,y,width,height`).",
                    },
                    ParamDescriptor {
                        key: "min_confidence",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.45),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Minimum mean alpha before a frame falls back to original footage.",
                    },
                    ParamDescriptor {
                        key: "feather",
                        param_type: "float",
                        widget: "slider",
                        default: json!(2.0),
                        range: Some([0.0, 32.0]),
                        choices: None,
                        description: "Matte edge feather radius in source pixels.",
                    },
                    ParamDescriptor {
                        key: "max_fallback_ratio",
                        param_type: "float",
                        widget: "slider",
                        default: json!(0.20),
                        range: Some([0.0, 1.0]),
                        choices: None,
                        description: "Reject the matte batch when low-confidence fallback frames exceed this ratio.",
                    },
                ],
            },
        ],
        plugin_protocols: vec![
            PluginProtocolSpec {
                layer: "Tier A · Pixel Shaders & Transitions",
                protocol: "ISF (Interactive Shader Format) + gl-transitions + WGSL",
                ecosystem_compatibility: "Drop-in compatibility with hundreds of community ISF/GLSL filters and gl-transitions, compiled cross-platform via wgpu/naga.",
                execution_model: "Single-binary zero-C++ GPU/CPU shader graph with standardized uniforms (TIME, PROGRESS, RENDERSIZE, inputImage).",
                ai_contract: "JSON header (`INPUTS`) auto-generates `EffectManifest` parameter schemas and UI widgets without hand-written bindings.",
            },
            PluginProtocolSpec {
                layer: "Tier B · Vector Motion Graphics & Titles",
                protocol: "HTML/SVG + Lottie JSON (ThorVG)",
                ecosystem_compatibility: "Compatible with LottieFiles / After Effects Bodymovin exports and declarative web motion graphics.",
                execution_model: "Deterministic frame-accurate alpha-channel rendering composited above V1/FX1 tracks.",
                ai_contract: "Typed text/color/position slot bindings exposed via `stagecut.template.v1` and `UpsertCaption` / `CardSpec`.",
            },
            PluginProtocolSpec {
                layer: "Tier C · Heavy AI & External Pipeline Nodes",
                protocol: "MCP / ONNX / ComfyUI Sidecar Protocol",
                ecosystem_compatibility: "Interoperates with local or remote AI segmentation, object tracking, super-resolution, and TTS/music generation services.",
                execution_model: "Out-of-process pre-pass producing cached alpha mattes, keyframe tracks, or audio stems referenced inside `.otiod` bundles.",
                ai_contract: "Self-describing JSON-RPC tool schemas + content-addressed `.stagecut_cache` keys for instant incremental re-renders.",
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::stylize::StylizePreset;
    use crate::otio::{create_empty_project_timeline, otio_to_screenplay};

    #[test]
    fn media_binding_resolves_relative_files_but_leaves_text_and_urls_alone() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("hook.mp4");
        std::fs::write(&media, b"headers").unwrap();
        let abs = media.canonicalize().unwrap();

        assert_eq!(
            PathBuf::from(resolve_media_binding(dir.path(), "video", "./hook.mp4")),
            abs,
            "relative media file should resolve against the invocation directory"
        );
        assert_eq!(
            resolve_media_binding(dir.path(), "text", "./hook.mp4"),
            "./hook.mp4",
            "text bindings must remain untouched"
        );
        assert_eq!(
            resolve_media_binding(dir.path(), "video", "https://example.com/a.mp4?sig=x"),
            "https://example.com/a.mp4?sig=x"
        );
        assert_eq!(
            resolve_media_binding(dir.path(), "image", "./missing.png"),
            "./missing.png",
            "unresolved paths stay as-authored"
        );
    }

    #[test]
    fn edit_command_bus_applies_exports_and_undoes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let otiod = dir.path().join("vlog.otiod");
        let mut tl = create_empty_project_timeline("Test Vlog", 30, Some(RenderPreset::Wecom));
        let bundle = OtiodBundle::create(&otiod, &tl).unwrap();

        let receipt1 = apply_commands(
            &bundle,
            &mut tl,
            &[
                EditCommand::InsertClip {
                    track_role: "primary_video".into(),
                    before_clip_id: None,
                    clip_id: "clip_01".into(),
                    name: "Opening Shot".into(),
                    media_url: "media/shot_01.mp4".into(),
                    start_s: 1.0,
                    duration_s: 6.0,
                    speed: 1.0,
                    is_image: false,
                },
                EditCommand::SetColorGrade {
                    effect_id: "eff_color_grade".into(),
                    enabled: Some(true),
                    preset: Some(ColorPreset::MobileBrightFilm),
                    lut_path: None,
                    lut_input_space: None,
                    reset_lut_input_space: false,
                    lut_intensity: Some(0.95),
                    exposure: None,
                    contrast: None,
                    saturation: None,
                    temperature: None,
                    vignette: Some(0.06),
                    grain: Some(0.04),
                    halation: Some(0.10),
                    white_balance: None,
                    highlight_rolloff: None,
                    layer_blend: None,
                    cdl: None,
                },
                EditCommand::UpsertCaption {
                    caption_id: "cap_01".into(),
                    start_s: 0.5,
                    duration_s: 2.5,
                    text: "WeCom Mobile Bright LUT".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(receipt1.revision, 2);
        assert_eq!(receipt1.applied_ids.len(), 3);

        // Batch 2: split clip, enable Valorant stylize, add diagonal slash transition
        let receipt2 = apply_commands(
            &bundle,
            &mut tl,
            &[
                EditCommand::SplitClip {
                    clip_id: "clip_01".into(),
                    at_offset_s: 3.0,
                    new_second_clip_id: "clip_02".into(),
                },
                EditCommand::SetAllTransitions {
                    kinds: vec![TransitionKind::DiagonalSlash],
                    duration_ms: 360,
                },
                EditCommand::SetStylize {
                    effect_id: "eff_stylize".into(),
                    enabled: Some(true),
                    stylize: StylizeConfig {
                        preset: StylizePreset::ValorantGraphic,
                        ..Default::default()
                    },
                },
            ],
        )
        .unwrap();
        assert_eq!(receipt2.revision, 3);

        let sp = otio_to_screenplay(&tl).unwrap();
        assert_eq!(sp.edit.scenes.len(), 2);
        assert_eq!(sp.edit.captions.len(), 1);
        assert_eq!(
            sp.edit.color.as_ref().map(|c| c.preset),
            Some(ColorPreset::MobileBrightFilm)
        );
        assert_eq!(
            sp.edit.stylize.map(|s| s.preset),
            Some(StylizePreset::ValorantGraphic)
        );

        // Undo Batch 2 -> back to revision 2 with 1 clip and stylize disabled
        let restored = undo_last(&bundle).unwrap();
        assert_eq!(restored.revision(), 2);
        let sp_restored = otio_to_screenplay(&restored).unwrap();
        assert_eq!(sp_restored.edit.scenes.len(), 1);
        assert!(sp_restored.edit.stylize.is_none());
    }

    #[test]
    fn set_color_grade_inverse_restores_absent_lut_input_space() {
        use crate::effects::lut3d::LutInputSpace;

        let dir = tempfile::tempdir().unwrap();
        let otiod = dir.path().join("vlog.otiod");
        let mut tl = create_empty_project_timeline("Test Vlog", 30, Some(RenderPreset::Wecom));
        let bundle = OtiodBundle::create(&otiod, &tl).unwrap();

        let receipt = apply_commands(
            &bundle,
            &mut tl,
            &[EditCommand::SetColorGrade {
                effect_id: "eff_color_grade".into(),
                enabled: Some(true),
                preset: None,
                lut_path: None,
                lut_input_space: Some(LutInputSpace::LinearRec709),
                reset_lut_input_space: false,
                lut_intensity: None,
                exposure: None,
                contrast: None,
                saturation: None,
                temperature: None,
                vignette: None,
                grain: None,
                halation: None,
                white_balance: None,
                highlight_rolloff: None,
                layer_blend: None,
                cdl: None,
            }],
        )
        .unwrap();
        fn color_meta<'a>(tl: &'a Timeline) -> &'a serde_json::Map<String, Value> {
            tl.tracks.children.iter()
                .flat_map(|track| &track.effects)
                .chain(&tl.tracks.effects)
                .find(|eff| eff.stagecut_id() == Some("eff_color_grade"))
                .unwrap()
                .metadata
                .get("stagecut")
                .unwrap()
                .as_object()
                .unwrap()
        }
        assert_eq!(color_meta(&tl).get("lut_input_space").unwrap(), "linear_rec709");

        // Apply the returned inverse command directly, as non-snapshot callers do.
        assert_eq!(receipt.inverse_ops.len(), 1);
        apply_commands(&bundle, &mut tl, &receipt.inverse_ops).unwrap();
        assert!(
            color_meta(&tl).get("lut_input_space").is_none(),
            "inverse command must remove an originally absent lut_input_space"
        );
    }

    #[test]
    fn registry_describes_effects_and_plugin_protocols() {
        let reg = effect_manifest_registry();
        assert_eq!(reg.schema_version, "stagecut.registry.v1");
        assert!(reg.effects.len() >= 4);
        assert_eq!(reg.plugin_protocols.len(), 3);
    }
}

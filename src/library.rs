//! Reusable, composable motion & template component library (`stagecut library`).
//!
//! Packages proven camera envelopes, Vibe Motion recipes, motion cards, diagram
//! archetypes, coordinated looks, and parameterized `.otiod` `TemplateSpec`s into a
//! searchable, layered library:
//!   1. Project-local: `.stagecut/library/<id>.json` (highest precedence, git-shareable)
//!   2. User-global:   `~/.stagecut/library/<id>.json` (or `$STAGECUT_LIBRARY_DIR`)
//!   3. Built-in:      curated production motion blocks shipped with StageCut

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::project::TemplateSpec;

pub const LIBRARY_SCHEMA_VERSION: &str = "stagecut.library_item.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    CameraCurve,
    VibeRecipe,
    CardBlock,
    DiagramBlock,
    StyleLook,
    Template,
}

impl LibraryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CameraCurve => "camera_curve",
            Self::VibeRecipe => "vibe_recipe",
            Self::CardBlock => "card_block",
            Self::DiagramBlock => "diagram_block",
            Self::StyleLook => "style_look",
            Self::Template => "template",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum LibraryScope {
    User,
    Project,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryItem {
    #[serde(default = "default_library_schema")]
    pub schema_version: String,
    pub id: String,
    pub name: String,
    pub kind: LibraryKind,
    pub description: String,
    #[serde(default)]
    pub when_to_use: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub kind: LibraryKind,
    pub description: String,
    pub when_to_use: String,
    pub tags: Vec<String>,
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedLibraryItem {
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub item: LibraryItem,
}

fn default_library_schema() -> String {
    LIBRARY_SCHEMA_VERSION.to_string()
}

pub fn user_library_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("STAGECUT_LIBRARY_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".stagecut").join("library")
}

pub fn project_library_dir(cwd: &Path) -> PathBuf {
    cwd.join(".stagecut").join("library")
}

fn validate_library_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 {
        bail!("Library item id must be 1..=64 characters");
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        bail!("Library item id '{id}' must use lowercase ASCII letters, digits, '_' or '-'");
    }
    Ok(())
}

/// Curated production motion components shipped out of the box so agents can compose
/// proven camera curves, Vibe Motion stacks, cards, and templates immediately.
pub fn builtin_library_items() -> Vec<LibraryItem> {
    vec![
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "cam_hero_push_pull".into(),
            name: "Hero Pan-Zoom Hold-Return Envelope".into(),
            kind: LibraryKind::CameraCurve,
            description: "Smooth 4-keyframe [hold, arrive, dwell, return] camera push-in at 1.45x with subtle 2.5D perspective tilt".into(),
            when_to_use: "Center bottom, corner, or dense UI panels before highlighting or spotlighting them".into(),
            tags: vec!["camera".into(), "ui".into(), "dcc".into(), "tilt".into()],
            preview: None,
            payload: json!({
                "pattern": "hold_arrive_dwell_return",
                "recommended_response_ms": 520,
                "keyframes": [
                    { "offset_ms": 0, "zoom": 1.0, "tilt_x": 0.0, "tilt_y": 0.0, "easing": "ease_in_out" },
                    { "offset_ms": 650, "zoom": 1.45, "tilt_x": 3.5, "tilt_y": -3.0, "easing": "ease_in_out" },
                    { "offset_ms": 2800, "zoom": 1.45, "tilt_x": 3.5, "tilt_y": -3.0, "easing": "ease_in_out" },
                    { "offset_ms": 3500, "zoom": 1.0, "tilt_x": 0.0, "tilt_y": 0.0, "easing": "ease_in_out" }
                ]
            }),
        },
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "vibe_launch_poster".into(),
            name: "Vibe Launch Poster Opener".into(),
            kind: LibraryKind::VibeRecipe,
            description: "2.5D breathing float + 120 BPM beat punch + drifting amber light leak + embers + glitch-split headline".into(),
            when_to_use: "Open a product launch film or AI-art styleframe hero beat before cutting to real software footage".into(),
            tags: vec!["vibe".into(), "opener".into(), "launch".into(), "ai-art".into()],
            preview: None,
            payload: json!({
                "float_3d": 0.55,
                "beat_pulse": 0.60,
                "bpm": 120.0,
                "light_leak": 0.34,
                "chromatic_aberration": 0.28,
                "particles": "embers",
                "kinetic_title": {
                    "kicker": "INTRODUCING",
                    "text": "{{title}}",
                    "position": "lower_left",
                    "style": "glitch_split"
                }
            }),
        },
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "vibe_cosmos_explainer".into(),
            name: "Cosmos Science Explainer Hook".into(),
            kind: LibraryKind::VibeRecipe,
            description: "Gentle 2.5D starfield float + subtle light leak + twinkling stars + word-pop centered title".into(),
            when_to_use: "Turn clean concept artwork or Diagram::Orbit into an engaging science/architecture hook".into(),
            tags: vec!["vibe".into(), "explainer".into(), "science".into(), "9x16".into()],
            preview: None,
            payload: json!({
                "float_3d": 0.42,
                "beat_pulse": 0.0,
                "bpm": 110.0,
                "light_leak": 0.24,
                "chromatic_aberration": 0.0,
                "particles": "stars",
                "kinetic_title": {
                    "kicker": "EXPLAINER",
                    "text": "{{title}}",
                    "position": "center",
                    "style": "word_pop"
                }
            }),
        },
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "look_studio_dark_pro".into(),
            name: "Studio Dark Pro Framing & Adaptive Captions".into(),
            kind: LibraryKind::StyleLook,
            description: "Dusk desktop backdrop (padding 36, radius 16, shadow 0.44), auto contrast captions, auto pointer, keycaps".into(),
            when_to_use: "Default studio polish for desktop apps, IDE walkthroughs, browser flows, and DCC viewports".into(),
            tags: vec!["backdrop".into(), "studio".into(), "default".into(), "dcc".into()],
            preview: None,
            payload: json!({
                "backdrop": {
                    "source": { "kind": "desktop", "preset": "dusk" },
                    "padding": 36,
                    "radius": 16,
                    "shadow": 0.44
                },
                "spotlight_defaults": { "dim": 0.28, "blur": 5, "feather": 48 },
                "style": {
                    "accent": "#4a8fff",
                    "cursor_style": "auto",
                    "shortcut_style": "keycaps",
                    "caption_position": "auto",
                    "caption_theme": "auto",
                    "caption_scale": 1.0,
                    "motion_blur": 0.45
                }
            }),
        },
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "tpl_product_launch_3beat".into(),
            name: "Product Launch 3-Beat Film Template".into(),
            kind: LibraryKind::Template,
            description: "Parameterized .otiod template: Hook clip -> Hero proof -> Feature highlight -> Smooth transitions & caption".into(),
            when_to_use: "Instantiate a repeatable product reveal or release showcase .otiod project with swappable media slots".into(),
            tags: vec!["template".into(), "launch".into(), "otiod".into(), "showcase".into()],
            preview: None,
            payload: json!({
                "schema_version": "stagecut.template.v1",
                "id": "tpl_product_launch_3beat",
                "name": "Product Launch 3-Beat Film",
                "description": "Hook -> Hero Workflow -> Verified Outcome with whip-pan cuts and clean cinema grade",
                "slots": [
                    { "slot_id": "hook_media", "kind": "video", "required": true, "description": "Opening hook clip or styleframe animation (3s)" },
                    { "slot_id": "hero_demo", "kind": "video", "required": true, "description": "Core real workflow footage (6s)" },
                    { "slot_id": "result_clip", "kind": "video", "required": true, "description": "Verified outcome / final showcase clip (4s)" },
                    { "slot_id": "hook_caption", "kind": "text", "required": false, "description": "Opening hook caption", "default_value": "Built for real production workflows" }
                ],
                "default_ops": [
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "beat_hook", "name": "Hook", "media_url": "{{hook_media}}", "start_s": 0.0, "duration_s": 3.0, "speed": 1.0, "is_image": false },
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "beat_hero", "name": "Hero Workflow", "media_url": "{{hero_demo}}", "start_s": 0.0, "duration_s": 6.0, "speed": 1.0, "is_image": false },
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "beat_result", "name": "Verified Result", "media_url": "{{result_clip}}", "start_s": 0.0, "duration_s": 4.0, "speed": 1.0, "is_image": false },
                    { "op": "set_all_transitions", "kinds": ["whip_pan", "crossfade"], "duration_ms": 260 },
                    { "op": "upsert_caption", "caption_id": "cap_hook", "start_s": 0.2, "duration_s": 2.6, "text": "{{hook_caption}}" },
                    { "op": "set_color_grade", "preset": "natural_cinema", "lut_intensity": 0.7 }
                ]
            }),
        },
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: "tpl_styleframe_dcc_reveal".into(),
            name: "Styleframe-to-DCC 3D Reveal Template".into(),
            kind: LibraryKind::Template,
            description: "Astra-style workflow template: Concept Styleframe image -> DCC (Blender/Maya) viewport build -> Final rendered turntable".into(),
            when_to_use: "Pair an ImageGen concept still with real Blender/Maya/Houdini reconstruction and final render footage".into(),
            tags: vec!["template".into(), "styleframe".into(), "blender".into(), "dcc".into(), "otiod".into()],
            preview: None,
            payload: json!({
                "schema_version": "stagecut.template.v1",
                "id": "tpl_styleframe_dcc_reveal",
                "name": "Styleframe to DCC 3D Reveal",
                "description": "Concept styleframe -> live DCC viewport build -> final 3D animation reveal",
                "slots": [
                    { "slot_id": "styleframe_image", "kind": "image", "required": true, "description": "Concept art / ImageGen target frame PNG/JPG" },
                    { "slot_id": "dcc_viewport_clip", "kind": "video", "required": true, "description": "Real Blender/Maya/Houdini scene construction recording" },
                    { "slot_id": "final_render_clip", "kind": "video", "required": true, "description": "Final animated 3D render clip" },
                    { "slot_id": "title_caption", "kind": "text", "required": false, "description": "Opening concept caption", "default_value": "Concept Styleframe -> Live 3D Production" }
                ],
                "default_ops": [
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "styleframe", "name": "Concept Styleframe", "media_url": "{{styleframe_image}}", "start_s": 0.0, "duration_s": 2.6, "speed": 1.0, "is_image": true },
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "dcc_build", "name": "DCC Scene Build", "media_url": "{{dcc_viewport_clip}}", "start_s": 0.0, "duration_s": 5.5, "speed": 1.0, "is_image": false },
                    { "op": "insert_clip", "track_role": "primary_video", "clip_id": "final_reveal", "name": "Final 3D Reveal", "media_url": "{{final_render_clip}}", "start_s": 0.0, "duration_s": 4.5, "speed": 1.0, "is_image": false },
                    { "op": "set_all_transitions", "kinds": ["zoom_through", "crossfade"], "duration_ms": 280 },
                    { "op": "upsert_caption", "caption_id": "cap_concept", "start_s": 0.15, "duration_s": 2.3, "text": "{{title_caption}}" }
                ]
            }),
        },
    ]
}

fn load_dir_items(dir: &Path, source: &'static str) -> Vec<ResolvedLibraryItem> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(item) = serde_json::from_str::<LibraryItem>(raw.trim_start_matches('\u{feff}'))
            {
                out.push(ResolvedLibraryItem {
                    source,
                    path: Some(p.to_string_lossy().into_owned()),
                    item,
                });
            }
        }
    }
    out
}

/// List all resolved library entries (project > user > builtin), optionally filtered by kind or tag.
pub fn list_library_entries(
    cwd: &Path,
    kind_filter: Option<LibraryKind>,
    tag_filter: Option<&str>,
) -> Vec<LibraryEntry> {
    let mut merged: BTreeMap<String, ResolvedLibraryItem> = BTreeMap::new();
    for item in builtin_library_items() {
        merged.insert(
            item.id.clone(),
            ResolvedLibraryItem {
                source: "builtin",
                path: None,
                item,
            },
        );
    }
    for res in load_dir_items(&user_library_dir(), "user") {
        merged.insert(res.item.id.clone(), res);
    }
    for res in load_dir_items(&project_library_dir(cwd), "project") {
        merged.insert(res.item.id.clone(), res);
    }

    let tag_lc = tag_filter.map(|t| t.trim().to_ascii_lowercase());
    merged
        .into_values()
        .filter(|r| kind_filter.is_none_or(|k| r.item.kind == k))
        .filter(|r| {
            tag_lc.as_deref().is_none_or(|needle| {
                r.item
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(needle))
            })
        })
        .map(|r| LibraryEntry {
            id: r.item.id,
            name: r.item.name,
            kind: r.item.kind,
            description: r.item.description,
            when_to_use: r.item.when_to_use,
            tags: r.item.tags,
            source: r.source,
            path: r.path,
            preview: r.item.preview,
        })
        .collect()
}

/// Resolve a single library item by id (project > user > builtin).
pub fn find_library_item(cwd: &Path, id: &str) -> Option<ResolvedLibraryItem> {
    let key = id.trim();
    for (dir, source) in [
        (project_library_dir(cwd), "project"),
        (user_library_dir(), "user"),
    ] {
        let candidate = dir.join(format!("{key}.json"));
        if candidate.exists() {
            if let Ok(raw) = fs::read_to_string(&candidate) {
                if let Ok(item) =
                    serde_json::from_str::<LibraryItem>(raw.trim_start_matches('\u{feff}'))
                {
                    return Some(ResolvedLibraryItem {
                        source,
                        path: Some(candidate.to_string_lossy().into_owned()),
                        item,
                    });
                }
            }
        }
    }
    builtin_library_items()
        .into_iter()
        .find(|i| i.id == key)
        .map(|item| ResolvedLibraryItem {
            source: "builtin",
            path: None,
            item,
        })
}

/// Save a `LibraryItem` (or raw `TemplateSpec` auto-wrapped as `LibraryKind::Template`)
/// into the user or project library directory.
pub fn save_library_item_from_file(
    cwd: &Path,
    input_path: &Path,
    scope: LibraryScope,
    id_override: Option<&str>,
    preview_override: Option<&Path>,
) -> Result<ResolvedLibraryItem> {
    let raw = fs::read_to_string(input_path)
        .with_context(|| format!("Read library item {}", input_path.display()))?;
    let trimmed = raw.trim_start_matches('\u{feff}');
    let mut item: LibraryItem = if let Ok(it) = serde_json::from_str::<LibraryItem>(trimmed) {
        it
    } else if let Ok(tpl) = serde_json::from_str::<TemplateSpec>(trimmed) {
        let payload = serde_json::to_value(&tpl)?;
        LibraryItem {
            schema_version: LIBRARY_SCHEMA_VERSION.into(),
            id: tpl.id,
            name: tpl.name,
            kind: LibraryKind::Template,
            description: tpl.description,
            when_to_use: "Instantiate via `stagecut template instantiate <id> --out project.otiod`"
                .into(),
            tags: vec!["template".into(), "otiod".into()],
            preview: None,
            payload,
        }
    } else {
        bail!(
            "Input {} must be a valid stagecut.library_item.v1 or stagecut.template.v1 JSON file",
            input_path.display()
        );
    };

    if let Some(id) = id_override {
        item.id = id.trim().to_string();
    }
    validate_library_id(&item.id)?;
    if item.schema_version.trim().is_empty() {
        item.schema_version = LIBRARY_SCHEMA_VERSION.into();
    }
    // Validate Template payloads upfront so broken templates never enter the library.
    if item.kind == LibraryKind::Template {
        serde_json::from_value::<TemplateSpec>(item.payload.clone())
            .context("Validate template payload against stagecut.template.v1")?;
    }

    let target_dir = match scope {
        LibraryScope::User => user_library_dir(),
        LibraryScope::Project => project_library_dir(cwd),
    };
    fs::create_dir_all(&target_dir)?;

    if let Some(prev) = preview_override {
        if !prev.exists() {
            bail!("Preview file not found: {}", prev.display());
        }
        let ext = prev
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png");
        let previews_dir = target_dir.join("previews");
        fs::create_dir_all(&previews_dir)?;
        let dst_prev = previews_dir.join(format!("{}.{ext}", item.id));
        fs::copy(prev, &dst_prev)?;
        item.preview = Some(dst_prev.to_string_lossy().into_owned());
    }

    let out_path = target_dir.join(format!("{}.json", item.id));
    let body = serde_json::to_string_pretty(&item)?;
    fs::write(&out_path, format!("{body}\n"))?;

    Ok(ResolvedLibraryItem {
        source: match scope {
            LibraryScope::User => "user",
            LibraryScope::Project => "project",
        },
        path: Some(out_path.to_string_lossy().into_owned()),
        item,
    })
}

/// Remove a user-saved or project-saved library item by id.
pub fn delete_library_item(cwd: &Path, id: &str, scope: LibraryScope) -> Result<PathBuf> {
    validate_library_id(id)?;
    let dir = match scope {
        LibraryScope::User => user_library_dir(),
        LibraryScope::Project => project_library_dir(cwd),
    };
    let path = dir.join(format!("{id}.json"));
    if !path.exists() {
        bail!("Library item '{id}' not found in {}", dir.display());
    }
    fs::remove_file(&path)?;
    Ok(path)
}

/// Resolve a `TemplateSpec` either from a file path on disk or from a library item ID.
pub fn resolve_template_spec(cwd: &Path, source: &str) -> Result<TemplateSpec> {
    let as_path = Path::new(source);
    if as_path.exists() && as_path.is_file() {
        let raw = fs::read_to_string(as_path)
            .with_context(|| format!("Read template {}", as_path.display()))?;
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(tpl) = serde_json::from_str::<TemplateSpec>(trimmed) {
            return Ok(tpl);
        }
        if let Ok(item) = serde_json::from_str::<LibraryItem>(trimmed) {
            if item.kind != LibraryKind::Template {
                bail!("Library file '{}' has kind '{:?}', expected 'template'", source, item.kind);
            }
            return serde_json::from_value(item.payload)
                .context("Decode template payload from library item");
        }
        bail!("File '{}' is not a valid stagecut.template.v1 JSON", source);
    }

    let resolved = find_library_item(cwd, source)
        .ok_or_else(|| anyhow!("Template '{source}' not found as file or library item id"))?;
    if resolved.item.kind != LibraryKind::Template {
        bail!(
            "Library item '{}' has kind '{:?}', expected 'template'",
            source,
            resolved.item.kind
        );
    }
    serde_json::from_value(resolved.item.payload)
        .context("Decode template payload from library item")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn lists_builtins_and_resolves_project_override_and_template() {
        let dir = tempdir().unwrap();
        let builtins = list_library_entries(dir.path(), None, None);
        assert!(builtins.len() >= 6);
        assert!(builtins.iter().any(|e| e.id == "cam_hero_push_pull"));
        assert!(builtins.iter().any(|e| e.id == "tpl_styleframe_dcc_reveal"));

        // Save a custom component into project scope and verify resolution precedence.
        let src_file = dir.path().join("custom_cam.json");
        let item = json!({
            "schema_version": LIBRARY_SCHEMA_VERSION,
            "id": "cam_custom_drift",
            "name": "Custom Drift",
            "kind": "camera_curve",
            "description": "Gentle 1.2x pan",
            "when_to_use": "Long explanation holds",
            "tags": ["camera", "custom"],
            "payload": { "zoom": 1.2 }
        });
        fs::write(&src_file, serde_json::to_string_pretty(&item).unwrap()).unwrap();

        let saved =
            save_library_item_from_file(dir.path(), &src_file, LibraryScope::Project, None, None)
                .unwrap();
        assert_eq!(saved.source, "project");
        let found = find_library_item(dir.path(), "cam_custom_drift").unwrap();
        assert_eq!(found.source, "project");
        assert_eq!(found.item.name, "Custom Drift");

        // Resolve built-in template spec cleanly.
        let tpl = resolve_template_spec(dir.path(), "tpl_product_launch_3beat").unwrap();
        assert_eq!(tpl.slots.len(), 4);

        delete_library_item(dir.path(), "cam_custom_drift", LibraryScope::Project).unwrap();
        assert!(find_library_item(dir.path(), "cam_custom_drift").is_none());
    }
}

//! Pure-Rust OpenTimelineIO (OTIO v0.17+) canonical JSON AST, `RationalTime` arithmetic,
//! `.otiod` directory bundle I/O, strict validation, and bidirectional `Screenplay` <-> `Timeline` bridge.
//!
//! Designed with zero C++ dependencies so native CLIs, AI Agents, and future visual NLE frontends
//! (including WebAssembly editors) share one canonical non-linear timeline kernel.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::effects::stylize::StylizeConfig;
use crate::screenplay::{
    Backdrop, Caption, CardSpec, ColorGrade, CompareSide, Cover, Edit, FitMode, KenBurnsSpec,
    Recording, Render, RenderPreset, Scene, Screenplay, SoundConfig, Style, TimedCard,
    TransitionKind, TransitionSpec, DEFAULT_FPS,
};

pub type Metadata = Map<String, Value>;

fn default_metadata() -> Metadata {
    Map::new()
}

/// Canonical OTIO `RationalTime.1` value (`value / rate` seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RationalTime {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub value: f64,
    pub rate: f64,
}

impl RationalTime {
    pub fn new(value: f64, rate: f64) -> Self {
        Self {
            otio_schema: "RationalTime.1".to_string(),
            value,
            rate,
        }
    }

    pub fn from_seconds(seconds: f64, rate: f64) -> Self {
        Self::new((seconds * rate).round(), rate)
    }

    pub fn from_ms(ms: i64, rate: f64) -> Self {
        // Preserve source milliseconds across project round trips. A clip
        // boundary need not land on a whole output frame before retiming.
        Self::new(ms as f64 * rate / 1000.0, rate)
    }

    pub fn to_seconds(&self) -> f64 {
        if self.rate <= 0.0 {
            0.0
        } else {
            self.value / self.rate
        }
    }

    pub fn to_ms(&self) -> i64 {
        (self.to_seconds() * 1000.0).round() as i64
    }

    pub fn rescaled_to(&self, new_rate: f64) -> Self {
        Self::from_seconds(self.to_seconds(), new_rate)
    }

    pub fn add(&self, other: &Self) -> Self {
        Self::from_seconds(self.to_seconds() + other.to_seconds(), self.rate)
    }

    pub fn sub(&self, other: &Self) -> Self {
        Self::from_seconds((self.to_seconds() - other.to_seconds()).max(0.0), self.rate)
    }
}

/// Canonical OTIO `TimeRange.1` (`[start_time, start_time + duration)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeRange {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub start_time: RationalTime,
    pub duration: RationalTime,
}

impl TimeRange {
    pub fn new(start_time: RationalTime, duration: RationalTime) -> Self {
        Self {
            otio_schema: "TimeRange.1".to_string(),
            start_time,
            duration,
        }
    }

    pub fn from_seconds(start_s: f64, duration_s: f64, rate: f64) -> Self {
        Self::new(
            RationalTime::from_seconds(start_s, rate),
            RationalTime::from_seconds(duration_s, rate),
        )
    }

    pub fn from_ms(start_ms: i64, duration_ms: i64, rate: f64) -> Self {
        Self::new(
            RationalTime::from_ms(start_ms, rate),
            RationalTime::from_ms(duration_ms, rate),
        )
    }

    pub fn start_seconds(&self) -> f64 {
        self.start_time.to_seconds()
    }

    pub fn duration_seconds(&self) -> f64 {
        self.duration.to_seconds()
    }

    pub fn end_seconds(&self) -> f64 {
        self.start_seconds() + self.duration_seconds()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub marked_range: TimeRange,
    pub color: String,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Marker {
    pub fn new(
        name: impl Into<String>,
        range: TimeRange,
        color: impl Into<String>,
        id: &str,
    ) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), json!({ "id": id }));
        Self {
            otio_schema: "Marker.2".to_string(),
            name: name.into(),
            marked_range: range,
            color: color.into(),
            metadata,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub effect_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_scalar: Option<f64>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Effect {
    pub fn new(
        name: impl Into<String>,
        effect_name: impl Into<String>,
        stagecut_payload: Value,
    ) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), stagecut_payload);
        Self {
            otio_schema: "Effect.1".to_string(),
            name: name.into(),
            effect_name: effect_name.into(),
            time_scalar: None,
            metadata,
        }
    }

    pub fn linear_time_warp(name: impl Into<String>, time_scalar: f64, id: &str) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), json!({ "id": id }));
        Self {
            otio_schema: "LinearTimeWarp.1".to_string(),
            name: name.into(),
            effect_name: "LinearTimeWarp".to_string(),
            time_scalar: Some(time_scalar),
            metadata,
        }
    }

    pub fn stagecut_id(&self) -> Option<&str> {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
    }

    pub fn is_enabled(&self) -> bool {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaReference {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Metadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_range: Option<TimeRange>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl MediaReference {
    pub fn external(
        target_url: impl Into<String>,
        available_range: TimeRange,
        stagecut_meta: Value,
    ) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), stagecut_meta);
        Self {
            otio_schema: "ExternalReference.1".to_string(),
            name: String::new(),
            target_url: Some(target_url.into()),
            generator_kind: None,
            parameters: None,
            available_range: Some(available_range),
            metadata,
        }
    }

    pub fn generator(
        kind: impl Into<String>,
        available_range: TimeRange,
        params: Metadata,
        stagecut_meta: Value,
    ) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), stagecut_meta);
        Self {
            otio_schema: "GeneratorReference.1".to_string(),
            name: String::new(),
            target_url: None,
            generator_kind: Some(kind.into()),
            parameters: Some(params),
            available_range: Some(available_range),
            metadata,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub source_range: TimeRange,
    pub media_references: Map<String, Value>,
    pub active_media_reference_key: String,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Clip {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        source_range: TimeRange,
        default_ref: MediaReference,
        extra_stagecut: Option<Map<String, Value>>,
    ) -> Self {
        let mut refs = Map::new();
        refs.insert(
            "DEFAULT_MEDIA".to_string(),
            serde_json::to_value(default_ref).expect("serialize OTIO MediaReference"),
        );
        let mut sc = extra_stagecut.unwrap_or_default();
        sc.insert("id".to_string(), Value::String(id.into()));
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), Value::Object(sc));
        Self {
            otio_schema: "Clip.2".to_string(),
            name: name.into(),
            source_range,
            media_references: refs,
            active_media_reference_key: "DEFAULT_MEDIA".to_string(),
            effects: Vec::new(),
            markers: Vec::new(),
            metadata,
        }
    }

    pub fn stagecut_id(&self) -> Option<&str> {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
    }

    pub fn active_media_reference(&self) -> Option<MediaReference> {
        self.media_references
            .get(&self.active_media_reference_key)
            .and_then(|v| serde_json::from_value::<MediaReference>(v.clone()).ok())
    }

    pub fn speed_scalar(&self) -> f64 {
        for eff in &self.effects {
            if eff.otio_schema.starts_with("LinearTimeWarp") {
                if let Some(s) = eff.time_scalar {
                    if s.is_finite() && s > 0.0 {
                        return s;
                    }
                }
            }
        }
        1.0
    }

    pub fn timeline_duration_seconds(&self) -> f64 {
        self.source_range.duration_seconds() / self.speed_scalar()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub source_range: TimeRange,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Gap {
    pub fn new(id: &str, duration: RationalTime) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), json!({ "id": id }));
        Self {
            otio_schema: "Gap.1".to_string(),
            name: String::new(),
            source_range: TimeRange::new(RationalTime::new(0.0, duration.rate), duration),
            effects: Vec::new(),
            markers: Vec::new(),
            metadata,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub transition_type: String,
    pub in_offset: RationalTime,
    pub out_offset: RationalTime,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Transition {
    pub fn from_stagecut(id: &str, spec: TransitionSpec, rate: f64) -> Self {
        Self::from_stagecut_with_audio(id, spec, rate, None)
    }

    pub fn from_stagecut_with_audio(
        id: &str,
        spec: TransitionSpec,
        rate: f64,
        audio_crossfade_ms: Option<u32>,
    ) -> Self {
        let half_s = (spec.duration_ms as f64 / 2000.0).max(0.025);
        let kind_val = serde_json::to_value(spec.kind).unwrap_or_else(|_| json!("crossfade"));
        let mut metadata = Map::new();
        metadata.insert(
            "stagecut".to_string(),
            json!({
                "id": id,
                "transition_kind": kind_val,
                "duration_ms": spec.duration_ms,
                "softness": spec.softness,
                "motion_blur": spec.motion_blur,
                "cubic_zoom_easing": spec.cubic_zoom_easing,
                "audio_crossfade_ms": audio_crossfade_ms
            }),
        );
        Self {
            otio_schema: "Transition.1".to_string(),
            name: format!("Transition {:?}", spec.kind),
            transition_type: "SMPTE_Dissolve".to_string(),
            in_offset: RationalTime::from_seconds(half_s, rate),
            out_offset: RationalTime::from_seconds(half_s, rate),
            metadata,
        }
    }

    pub fn stagecut_spec(&self) -> TransitionSpec {
        let sc = self.metadata.get("stagecut");
        let kind = sc
            .and_then(|v| v.get("transition_kind"))
            .and_then(|v| serde_json::from_value::<TransitionKind>(v.clone()).ok())
            .unwrap_or(TransitionKind::Crossfade);
        let dur_ms = sc
            .and_then(|v| v.get("duration_ms"))
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or_else(|| {
                ((self.in_offset.to_seconds() + self.out_offset.to_seconds()) * 1000.0)
                    .round()
                    .clamp(50.0, 3000.0) as u32
            });
        TransitionSpec {
            kind,
            duration_ms: dur_ms.clamp(50, 3000),
            softness: sc
                .and_then(|v| v.get("softness"))
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            motion_blur: sc
                .and_then(|v| v.get("motion_blur"))
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            cubic_zoom_easing: sc
                .and_then(|v| v.get("cubic_zoom_easing"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    pub fn stagecut_audio_crossfade_ms(&self) -> Option<u32> {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("audio_crossfade_ms"))
            .and_then(Value::as_u64)
            .map(|v| v.min(3000) as u32)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TrackItem {
    Clip(Clip),
    Transition(Transition),
    Gap(Gap),
}

impl TrackItem {
    pub fn as_clip(&self) -> Option<&Clip> {
        match self {
            Self::Clip(c) => Some(c),
            _ => None,
        }
    }

    pub fn as_clip_mut(&mut self) -> Option<&mut Clip> {
        match self {
            Self::Clip(c) => Some(c),
            _ => None,
        }
    }

    pub fn stagecut_id(&self) -> Option<&str> {
        match self {
            Self::Clip(c) => c.stagecut_id(),
            Self::Gap(g) => g
                .metadata
                .get("stagecut")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str),
            Self::Transition(t) => t
                .metadata
                .get("stagecut")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    /// `"Video"` or `"Audio"`
    pub kind: String,
    #[serde(default)]
    pub children: Vec<TrackItem>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Track {
    pub fn new(id: &str, name: impl Into<String>, kind: &str, role: &str) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), json!({ "id": id, "role": role }));
        Self {
            otio_schema: "Track.1".to_string(),
            name: name.into(),
            kind: kind.to_string(),
            children: Vec::new(),
            effects: Vec::new(),
            markers: Vec::new(),
            metadata,
        }
    }

    pub fn role(&self) -> &str {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub fn stagecut_id(&self) -> &str {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub fn total_duration_seconds(&self) -> f64 {
        let mut total = 0.0;
        for item in &self.children {
            match item {
                TrackItem::Clip(c) => total += c.timeline_duration_seconds(),
                TrackItem::Gap(g) => total += g.source_range.duration_seconds(),
                TrackItem::Transition(_) => {}
            }
        }
        total.max(0.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    #[serde(default)]
    pub children: Vec<Track>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Stack {
    pub fn new(name: impl Into<String>) -> Self {
        let mut metadata = Map::new();
        metadata.insert("stagecut".to_string(), json!({ "id": "stack_main" }));
        Self {
            otio_schema: "Stack.1".to_string(),
            name: name.into(),
            children: Vec::new(),
            effects: Vec::new(),
            markers: Vec::new(),
            metadata,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    #[serde(rename = "OTIO_SCHEMA")]
    pub otio_schema: String,
    pub name: String,
    pub global_start_time: RationalTime,
    pub tracks: Stack,
    #[serde(default = "default_metadata")]
    pub metadata: Metadata,
}

impl Timeline {
    pub fn new(name: impl Into<String>, fps: f64, canvas: [u32; 2]) -> Self {
        let mut metadata = Map::new();
        metadata.insert(
            "stagecut".to_string(),
            json!({
                "schema_version": "stagecut.project.v2",
                "revision": 1,
                "fps": fps,
                "canvas": canvas,
                "layout_mode": "fullscreen_cinema",
                "template_id": null
            }),
        );
        Self {
            otio_schema: "Timeline.1".to_string(),
            name: name.into(),
            global_start_time: RationalTime::new(0.0, fps),
            tracks: Stack::new("tracks"),
            metadata,
        }
    }

    pub fn fps(&self) -> f64 {
        self.global_start_time.rate.max(1.0)
    }

    pub fn revision(&self) -> u64 {
        self.metadata
            .get("stagecut")
            .and_then(|v| v.get("revision"))
            .and_then(Value::as_u64)
            .unwrap_or(1)
    }

    pub fn bump_revision(&mut self) -> u64 {
        let next = self.revision() + 1;
        if let Some(sc) = self
            .metadata
            .get_mut("stagecut")
            .and_then(Value::as_object_mut)
        {
            sc.insert("revision".to_string(), Value::from(next));
        }
        next
    }

    pub fn track_by_role(&self, role: &str) -> Option<&Track> {
        self.tracks.children.iter().find(|t| t.role() == role)
    }

    pub fn track_by_role_mut(&mut self, role: &str) -> Option<&mut Track> {
        self.tracks.children.iter_mut().find(|t| t.role() == role)
    }

    pub fn ensure_track(&mut self, id: &str, name: &str, kind: &str, role: &str) -> &mut Track {
        if let Some(pos) = self.tracks.children.iter().position(|t| t.role() == role) {
            return &mut self.tracks.children[pos];
        }
        self.tracks.children.push(Track::new(id, name, kind, role));
        self.tracks.children.last_mut().expect("just pushed track")
    }

    pub fn primary_duration_seconds(&self) -> f64 {
        self.track_by_role("primary_video")
            .map(Track::total_duration_seconds)
            .unwrap_or(0.0)
    }
}

/// `.otiod` OpenTimelineIO directory bundle container.
#[derive(Debug, Clone)]
pub struct OtiodBundle {
    pub root: PathBuf,
}

impl OtiodBundle {
    pub fn open(root: impl AsRef<Path>) -> Result<(Self, Timeline)> {
        let root = root.as_ref().to_path_buf();
        let content_path = root.join("content.otio");
        let raw = fs::read_to_string(&content_path)
            .with_context(|| format!("Read {}", content_path.display()))?;
        let timeline: Timeline = serde_json::from_str(&raw)
            .with_context(|| format!("Parse OTIO JSON in {}", content_path.display()))?;
        Ok((Self { root }, timeline))
    }

    pub fn create(root: impl AsRef<Path>, timeline: &Timeline) -> Result<Self> {
        if timeline
            .metadata
            .get("stagecut")
            .and_then(|meta| meta.get("unsupported_recording_overlays"))
            .is_some()
        {
            ensure_valid(timeline, None)?;
        }
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("media"))?;
        fs::create_dir_all(root.join("luts"))?;
        fs::create_dir_all(root.join("overlays"))?;
        fs::create_dir_all(root.join(".stagecut_cache"))?;
        fs::write(root.join("version.txt"), "1.0.0\n")?;
        let bundle = Self { root };
        bundle.save(timeline)?;
        Ok(bundle)
    }

    pub fn save(&self, timeline: &Timeline) -> Result<()> {
        let json = serde_json::to_string_pretty(timeline)?;
        let content_path = self.root.join("content.otio");
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
        std::io::Write::write_all(&mut tmp, json.as_bytes())?;
        std::io::Write::write_all(&mut tmp, b"\n")?;
        tmp.persist(&content_path)
            .map_err(|e| anyhow::anyhow!("Persist {}: {}", content_path.display(), e.error))?;
        Ok(())
    }

    pub fn resolve_asset_path(&self, rel_or_abs: &str) -> PathBuf {
        let p = Path::new(rel_or_abs);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root.join(p)
        }
    }

    pub fn history_path(&self) -> PathBuf {
        self.root.join(".stagecut_history.jsonl")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OtioValidationReport {
    pub valid: bool,
    pub schema_version: String,
    pub revision: u64,
    pub track_count: usize,
    pub video_clips: usize,
    pub audio_tracks: usize,
    pub motion_graphics: usize,
    pub captions: usize,
    pub markers: usize,
    pub effects: usize,
    pub duration_seconds: f64,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Validate OTIO v0.17+ compliance and StageCut NLE invariants (unique IDs, track schemas, durations).
pub fn validate_otio(
    timeline: &Timeline,
    bundle: Option<&OtiodBundle>,
) -> Result<OtioValidationReport> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if let Some(skipped) = timeline
        .metadata
        .get("stagecut")
        .and_then(|meta| meta.get("unsupported_recording_overlays"))
        .and_then(Value::as_array)
    {
        for field in skipped.iter().filter_map(Value::as_str) {
            let issue = format!("Cannot map recording-space edit.{field} to a scene timeline. Bake the recording before project export.");
            if field == "redactions" {
                errors.push(issue);
            } else {
                warnings.push(issue);
            }
        }
    }
    let mut seen_ids = HashSet::new();

    if timeline.otio_schema != "Timeline.1" {
        errors.push(format!(
            "Invalid root OTIO_SCHEMA: {}",
            timeline.otio_schema
        ));
    }
    if timeline.tracks.otio_schema != "Stack.1" {
        errors.push(format!(
            "Invalid tracks OTIO_SCHEMA: {}",
            timeline.tracks.otio_schema
        ));
    }
    if !timeline.global_start_time.rate.is_finite() || timeline.global_start_time.rate <= 0.0 {
        errors.push("global_start_time.rate must be positive and finite".to_string());
    }

    let mut video_clips = 0;
    let mut audio_tracks = 0;
    let mut motion_graphics = 0;
    let mut captions = 0;
    let mut markers = timeline.tracks.markers.len();
    let mut effects = timeline.tracks.effects.len();

    for track in &timeline.tracks.children {
        if track.otio_schema != "Track.1" {
            errors.push(format!(
                "Track '{}' has invalid OTIO_SCHEMA {}",
                track.name, track.otio_schema
            ));
        }
        if track.kind != "Video" && track.kind != "Audio" {
            errors.push(format!(
                "Track '{}' has invalid kind '{}'",
                track.name, track.kind
            ));
        }
        if track.kind == "Audio" {
            audio_tracks += 1;
        }
        let tid = track.stagecut_id();
        if tid.is_empty() {
            errors.push(format!(
                "Track '{}' missing metadata.stagecut.id",
                track.name
            ));
        } else if !seen_ids.insert(tid.to_string()) {
            errors.push(format!("Duplicate stagecut.id '{tid}'"));
        }

        markers += track.markers.len();
        effects += track.effects.len();

        for item in &track.children {
            if let Some(id) = item.stagecut_id() {
                if !seen_ids.insert(id.to_string()) {
                    errors.push(format!("Duplicate item stagecut.id '{id}'"));
                }
            } else {
                errors.push(format!(
                    "Item in track '{}' missing metadata.stagecut.id",
                    track.name
                ));
            }
            match item {
                TrackItem::Clip(c) => {
                    if !c.otio_schema.starts_with("Clip.") {
                        errors.push(format!(
                            "Clip '{}' invalid OTIO_SCHEMA {}",
                            c.name, c.otio_schema
                        ));
                    }
                    if c.source_range.duration_seconds() <= 0.0 {
                        errors.push(format!("Clip '{}' has non-positive duration", c.name));
                    }
                    match track.role() {
                        "primary_video" => video_clips += 1,
                        "motion_graphics" => motion_graphics += 1,
                        "captions_callouts" => captions += 1,
                        _ => {}
                    }
                    markers += c.markers.len();
                    effects += c.effects.len();
                    if let (Some(b), Some(mr)) = (bundle, c.active_media_reference()) {
                        if let Some(url) = mr.target_url {
                            let resolved = b.resolve_asset_path(&url);
                            if !resolved.exists() {
                                warnings.push(format!(
                                    "Clip '{}' asset not found on disk: {}",
                                    c.name,
                                    resolved.display()
                                ));
                            }
                        }
                    }
                }
                TrackItem::Transition(t) => {
                    if t.otio_schema != "Transition.1" {
                        errors.push(format!("Transition '{}' invalid OTIO_SCHEMA", t.name));
                    }
                }
                TrackItem::Gap(g) => {
                    if g.otio_schema != "Gap.1" {
                        errors.push("Gap has invalid OTIO_SCHEMA".to_string());
                    }
                }
            }
        }
    }

    if video_clips == 0 {
        warnings.push("Timeline has 0 clips on primary_video track".to_string());
    }

    Ok(OtioValidationReport {
        valid: errors.is_empty(),
        schema_version: timeline
            .metadata
            .get("stagecut")
            .and_then(|v| v.get("schema_version"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        revision: timeline.revision(),
        track_count: timeline.tracks.children.len(),
        video_clips,
        audio_tracks,
        motion_graphics,
        captions,
        markers,
        effects,
        duration_seconds: (timeline.primary_duration_seconds() * 1000.0).round() / 1000.0,
        errors,
        warnings,
    })
}

pub fn ensure_valid(timeline: &Timeline, bundle: Option<&OtiodBundle>) -> Result<()> {
    let report = validate_otio(timeline, bundle)?;
    if !report.valid {
        bail!(
            "OTIO validation failed:\n - {}",
            report.errors.join("\n - ")
        );
    }
    Ok(())
}

/// Convert a declarative StageCut `Screenplay` into an editable multi-track OTIO `Timeline`.
pub fn otio_from_screenplay(screenplay: &Screenplay, name: Option<&str>) -> Timeline {
    let fps = screenplay.render.fps.max(1) as f64;
    let w = screenplay.render.effective_width();
    let h = screenplay
        .render
        .effective_height()
        .unwrap_or_else(|| (w * 9 / 16).max(2) & !1);

    let mut tl = Timeline::new(name.unwrap_or("StageCut Project"), fps, [w, h]);
    if let Some(sc) = tl
        .metadata
        .get_mut("stagecut")
        .and_then(Value::as_object_mut)
    {
        sc.insert(
            "layout_mode".to_string(),
            Value::String(
                if screenplay.edit.backdrop.is_some() {
                    "studio_frame"
                } else if h > w {
                    "vertical_9_16"
                } else {
                    "fullscreen_cinema"
                }
                .to_string(),
            ),
        );
        sc.insert(
            "render".to_string(),
            serde_json::to_value(screenplay.render).unwrap_or(Value::Null),
        );
        sc.insert(
            "style".to_string(),
            serde_json::to_value(&screenplay.edit.style).unwrap_or(Value::Null),
        );
        sc.insert(
            "cover".to_string(),
            serde_json::to_value(screenplay.edit.cover).unwrap_or(Value::Null),
        );
        if let Some(matting) = &screenplay.matting {
            sc.insert(
                "matting".to_string(),
                serde_json::to_value(matting).unwrap_or(Value::Null),
            );
        }
        // Scene overlays are expressed in final canvas coordinates. Recording
        // overlays use a different coordinate system and cannot be copied here.
        if !screenplay.edit.scenes.is_empty() {
            let edit = &screenplay.edit;
            // A comparison can be the only consumer of its video sources. Store
            // those bindings without copying recorded events or window metadata.
            let mut compare_sources = BTreeMap::new();
            for scene in &edit.scenes {
                if let Scene::Compare { before, after, .. } = scene {
                    for side in [before, after] {
                        if let CompareSide::Source { source, .. } = side {
                            if let Some(rec) = edit
                                .sources
                                .get(source)
                                .or_else(|| (source == "default").then_some(&screenplay.recording))
                            {
                                compare_sources.insert(source, &rec.path);
                            }
                        }
                    }
                }
            }
            if !compare_sources.is_empty() {
                sc.insert("compare_sources".into(), json!(compare_sources));
            }
            sc.insert(
                "canvas_overlays".into(),
                json!({
                    "highlights": edit.highlights,
                    "guidekit": edit.guidekit,
                    "spotlights": edit.spotlights,
                    "magnifiers": edit.magnifiers,
                    "redactions": edit.redactions,
                    "insets": edit.insets,
                    "graphics": edit.graphics,
                    "luts": edit.luts
                }),
            );
        } else {
            let edit = &screenplay.edit;
            let unsupported: Vec<_> = [
                ("redactions", !edit.redactions.is_empty()),
                ("spotlights", !edit.spotlights.is_empty()),
                ("magnifiers", !edit.magnifiers.is_empty()),
                (
                    "camera",
                    !edit.camera.is_empty() || edit.camera_auto.is_some_and(|c| c.enabled),
                ),
                ("highlights", !edit.highlights.is_empty()),
                ("guidekit", !edit.guidekit.is_empty()),
                ("insets", !edit.insets.is_empty()),
                ("graphics", !edit.graphics.is_empty()),
                ("luts", !edit.luts.is_empty()),
            ]
            .into_iter()
            .filter_map(|(key, present)| present.then_some(key))
            .collect();
            if !unsupported.is_empty() {
                sc.insert("unsupported_recording_overlays".into(), json!(unsupported));
            }
        }
        if let Some(fi) = screenplay.edit.fade_in_ms {
            sc.insert("fade_in_ms".to_string(), json!(fi));
        }
        if let Some(fo) = screenplay.edit.fade_out_ms {
            sc.insert("fade_out_ms".to_string(), json!(fo));
        }
        if !screenplay.edit.chapters.is_empty() {
            sc.insert(
                "chapters".to_string(),
                serde_json::to_value(&screenplay.edit.chapters).unwrap_or(Value::Null),
            );
        }
        if let Some(wm) = &screenplay.edit.watermark {
            sc.insert(
                "watermark".to_string(),
                serde_json::to_value(wm).unwrap_or(Value::Null),
            );
        }
    }

    // Track V1: primary_video
    let mut v1 = Track::new("track_v1", "V1 Primary Video", "Video", "primary_video");
    for (idx, scene) in screenplay.edit.scenes.iter().enumerate() {
        let clip_id = format!("clip_{:02}", idx + 1);
        if idx > 0 {
            let tr = match scene {
                Scene::Clip { transition_in, .. }
                | Scene::Image { transition_in, .. }
                | Scene::Card { transition_in, .. }
                | Scene::Terminal { transition_in, .. }
                | Scene::Compare { transition_in, .. }
                | Scene::Diagram { transition_in, .. } => *transition_in,
            };
            if let Some(spec) = tr {
                v1.children
                    .push(TrackItem::Transition(Transition::from_stagecut_with_audio(
                        &format!("tr_{:02}", idx),
                        spec,
                        fps,
                        None,
                    )));
            }
        }
        match scene {
            Scene::Clip {
                source,
                crop,
                camera,
                start_ms,
                end_ms,
                speed,
                fit_mode,
                ken_burns,
                color,
                stylize,
                audio_gain,
                voiceover,
                ..
            } => {
                let media_url = screenplay
                    .edit
                    .sources
                    .get(source)
                    .map(|r| r.path.clone())
                    .unwrap_or_else(|| screenplay.recording.path.clone());
                let dur_ms = (end_ms - start_ms).max(100);
                let mr = MediaReference::external(
                    media_url,
                    TimeRange::from_ms(0, (*end_ms).max(dur_ms), fps),
                    json!({ "source_key": source, "media_kind": "video" }),
                );
                let mut extra = Map::new();
                extra.insert("scene_kind".to_string(), json!("clip"));
                extra.insert("source_key".to_string(), json!(source));
                extra.insert(
                    "fit_mode".to_string(),
                    serde_json::to_value(fit_mode).unwrap_or(json!("cover")),
                );
                extra.insert("audio_gain".to_string(), json!(audio_gain));
                if let Some(crop) = crop {
                    extra.insert("crop".to_string(), json!(crop));
                }
                if !camera.is_empty() {
                    extra.insert("camera".to_string(), json!(camera));
                }
                if let Some(kb) = ken_burns {
                    extra.insert(
                        "ken_burns".to_string(),
                        serde_json::to_value(kb).unwrap_or(Value::Null),
                    );
                }
                if let Some(c) = color {
                    extra.insert(
                        "color".to_string(),
                        serde_json::to_value(c).unwrap_or(Value::Null),
                    );
                }
                if let Some(st) = stylize {
                    extra.insert(
                        "stylize".to_string(),
                        serde_json::to_value(st).unwrap_or(Value::Null),
                    );
                }
                if let Some(vo) = voiceover {
                    extra.insert("voiceover".to_string(), json!(vo));
                }
                let mut clip = Clip::new(
                    clip_id.clone(),
                    format!("Clip {}: {}", idx + 1, source),
                    TimeRange::from_ms(*start_ms, dur_ms, fps),
                    mr,
                    Some(extra),
                );
                if (*speed - 1.0).abs() > 1e-4 {
                    clip.effects.push(Effect::linear_time_warp(
                        format!("Speed {:.2}x", speed),
                        *speed,
                        &format!("warp_{clip_id}"),
                    ));
                }
                v1.children.push(TrackItem::Clip(clip));
            }
            Scene::Image {
                path,
                duration_ms,
                fit_mode,
                ken_burns,
                color,
                stylize,
                voiceover,
                ..
            } => {
                let mr = MediaReference::external(
                    path.clone(),
                    TimeRange::from_ms(0, *duration_ms, fps),
                    json!({ "media_kind": "image" }),
                );
                let mut extra = Map::new();
                extra.insert("scene_kind".to_string(), json!("image"));
                extra.insert(
                    "fit_mode".to_string(),
                    serde_json::to_value(fit_mode).unwrap_or(json!("cover")),
                );
                if let Some(kb) = ken_burns {
                    extra.insert(
                        "ken_burns".to_string(),
                        serde_json::to_value(kb).unwrap_or(Value::Null),
                    );
                }
                if let Some(c) = color {
                    extra.insert(
                        "color".to_string(),
                        serde_json::to_value(c).unwrap_or(Value::Null),
                    );
                }
                if let Some(st) = stylize {
                    extra.insert(
                        "stylize".to_string(),
                        serde_json::to_value(st).unwrap_or(Value::Null),
                    );
                }
                if let Some(vo) = voiceover {
                    extra.insert("voiceover".to_string(), json!(vo));
                }
                let clip = Clip::new(
                    clip_id,
                    format!("Image {}", idx + 1),
                    TimeRange::from_ms(0, *duration_ms, fps),
                    mr,
                    Some(extra),
                );
                v1.children.push(TrackItem::Clip(clip));
            }
            other => {
                let dur_ms = match other {
                    Scene::Card { duration_ms, .. }
                    | Scene::Compare { duration_ms, .. }
                    | Scene::Diagram { duration_ms, .. } => *duration_ms,
                    Scene::Terminal { duration_ms, .. } => duration_ms.unwrap_or(3000),
                    _ => 2000,
                };
                let mut params = Map::new();
                params.insert(
                    "scene".to_string(),
                    serde_json::to_value(other).unwrap_or(Value::Null),
                );
                let mr = MediaReference::generator(
                    "stagecut.scene.v1",
                    TimeRange::from_ms(0, dur_ms, fps),
                    params,
                    json!({ "scene_kind": "generator" }),
                );
                let mut extra = Map::new();
                extra.insert("scene_kind".to_string(), json!("generator"));
                extra.insert(
                    "scene".to_string(),
                    serde_json::to_value(other).unwrap_or(Value::Null),
                );
                let clip = Clip::new(
                    clip_id,
                    format!("Scene {}", idx + 1),
                    TimeRange::from_ms(0, dur_ms, fps),
                    mr,
                    Some(extra),
                );
                v1.children.push(TrackItem::Clip(clip));
            }
        }
    }
    if screenplay.edit.scenes.is_empty() && !screenplay.edit.clips.is_empty() {
        for (idx, c) in screenplay.edit.clips.iter().enumerate() {
            let clip_id = format!("clip_{:02}", idx + 1);
            if idx > 0 {
                if let Some(ct) = screenplay
                    .edit
                    .clip_transitions
                    .iter()
                    .find(|t| t.after_clip + 1 == idx)
                {
                    v1.children
                        .push(TrackItem::Transition(Transition::from_stagecut_with_audio(
                            &format!("tr_{:02}", idx),
                            TransitionSpec {
                                kind: ct.kind,
                                duration_ms: ct.duration_ms,
                                softness: ct.softness,
                                motion_blur: ct.motion_blur,
                                cubic_zoom_easing: ct.cubic_zoom_easing,
                            },
                            fps,
                            ct.audio_crossfade_ms,
                        )));
                }
            }
            let dur_ms = (c.end_ms - c.start_ms).max(100);
            let mr = MediaReference::external(
                screenplay.recording.path.clone(),
                TimeRange::from_ms(0, c.end_ms.max(dur_ms), fps),
                json!({ "source_key": "recording", "media_kind": "video" }),
            );
            let mut extra = Map::new();
            extra.insert("scene_kind".to_string(), json!("clip"));
            extra.insert("source_key".to_string(), json!("recording"));
            extra.insert("fit_mode".to_string(), json!("contain"));
            let mut clip = Clip::new(
                clip_id.clone(),
                format!("Clip {}", idx + 1),
                TimeRange::from_ms(c.start_ms, dur_ms, fps),
                mr,
                Some(extra),
            );
            if (c.speed - 1.0).abs() > 1e-4 {
                clip.effects.push(Effect::linear_time_warp(
                    format!("Speed {:.2}x", c.speed),
                    c.speed,
                    &format!("warp_{clip_id}"),
                ));
            }
            v1.children.push(TrackItem::Clip(clip));
        }
    }
    tl.tracks.children.push(v1);

    // Track V2: motion_graphics (timed cards)
    let mut v2 = Track::new(
        "track_v2",
        "V2 Motion Graphics & Cards",
        "Video",
        "motion_graphics",
    );
    for (idx, tc) in screenplay.edit.cards.iter().enumerate() {
        let dur_ms = (tc.end_ms - tc.start_ms).max(100);
        let mut params = Map::new();
        params.insert(
            "card".to_string(),
            serde_json::to_value(&tc.card).unwrap_or(Value::Null),
        );
        let mr = MediaReference::generator(
            "stagecut.card.v1",
            TimeRange::from_ms(tc.start_ms, dur_ms, fps),
            params,
            json!({ "card": tc.card }),
        );
        let mut extra = Map::new();
        extra.insert(
            "timeline_start_s".to_string(),
            json!(tc.start_ms as f64 / 1000.0),
        );
        extra.insert(
            "card".to_string(),
            serde_json::to_value(&tc.card).unwrap_or(Value::Null),
        );
        v2.children.push(TrackItem::Clip(Clip::new(
            format!("card_{:02}", idx + 1),
            format!("Card {}", idx + 1),
            TimeRange::from_ms(0, dur_ms, fps),
            mr,
            Some(extra),
        )));
    }
    tl.tracks.children.push(v2);

    // Track V3: captions_callouts
    let mut v3 = Track::new(
        "track_v3",
        "V3 Captions & Callouts",
        "Video",
        "captions_callouts",
    );
    for (idx, cap) in screenplay.edit.captions.iter().enumerate() {
        let dur_ms = (cap.end_ms - cap.start_ms).max(100);
        let mut params = Map::new();
        params.insert("text".to_string(), json!(cap.text));
        let mr = MediaReference::generator(
            "stagecut.caption.v1",
            TimeRange::from_ms(cap.start_ms, dur_ms, fps),
            params,
            json!({ "text": cap.text }),
        );
        let mut extra = Map::new();
        extra.insert(
            "timeline_start_s".to_string(),
            json!(cap.start_ms as f64 / 1000.0),
        );
        extra.insert("text".to_string(), json!(cap.text));
        if let Some(pos) = cap.position {
            extra.insert(
                "position".to_string(),
                serde_json::to_value(pos).unwrap_or(Value::Null),
            );
        }
        v3.children.push(TrackItem::Clip(Clip::new(
            format!("cap_{:02}", idx + 1),
            format!("Caption {}", idx + 1),
            TimeRange::from_ms(0, dur_ms, fps),
            mr,
            Some(extra),
        )));
    }
    tl.tracks.children.push(v3);

    // Track FX1: adjustment_grade (global ColorGrade, StylizeConfig, Backdrop)
    let mut fx1 = Track::new(
        "track_fx1",
        "FX1 Global Color & Stylize",
        "Video",
        "adjustment_grade",
    );
    let mut grade_val = serde_json::to_value(screenplay.edit.color.clone().unwrap_or_default())
        .unwrap_or(json!({}));
    if let Some(obj) = grade_val.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_color_grade"));
        obj.insert(
            "enabled".to_string(),
            json!(screenplay.edit.color.is_some()),
        );
    }
    fx1.effects.push(Effect::new(
        "Global Color Grade & 3D LUT",
        "stagecut.color_grade.v1",
        grade_val,
    ));

    let mut stylize_val =
        serde_json::to_value(screenplay.edit.stylize.unwrap_or_default()).unwrap_or(json!({}));
    if let Some(obj) = stylize_val.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_stylize"));
        obj.insert(
            "enabled".to_string(),
            json!(screenplay.edit.stylize.is_some()),
        );
    }
    fx1.effects.push(Effect::new(
        "Stylized Painterly / Ink Shader",
        "stagecut.stylize.v1",
        stylize_val,
    ));

    if let Some(bg) = &screenplay.edit.backdrop {
        let mut bg_val = serde_json::to_value(bg).unwrap_or(json!({}));
        if let Some(obj) = bg_val.as_object_mut() {
            obj.insert("id".to_string(), json!("eff_backdrop"));
            obj.insert("enabled".to_string(), json!(true));
        }
        fx1.effects.push(Effect::new(
            "Studio Backdrop Frame",
            "stagecut.backdrop.v1",
            bg_val,
        ));
    }
    tl.tracks.children.push(fx1);

    // Track A1: audio_bgm
    let mut a1 = Track::new("track_a1", "A1 BGM & Soundscape", "Audio", "audio_bgm");
    let mut mix_val = serde_json::to_value(screenplay.edit.sound.clone().unwrap_or_default())
        .unwrap_or(json!({}));
    if let Some(obj) = mix_val.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_audio_mix"));
        obj.insert(
            "enabled".to_string(),
            json!(screenplay.edit.sound.is_some()),
        );
    }
    a1.effects.push(Effect::new(
        "Audio Mix & Ducking",
        "stagecut.audio_mix.v1",
        mix_val,
    ));
    tl.tracks.children.push(a1);

    tl
}

/// Export an edited OTIO `Timeline` back into an executable multi-scene StageCut `Screenplay`.
pub fn otio_to_screenplay(timeline: &Timeline) -> Result<Screenplay> {
    ensure_valid(timeline, None)?;

    let sc_root = timeline.metadata.get("stagecut");
    // Never drop malformed privacy metadata silently.
    let overlays: Edit = serde_json::from_value(
        sc_root
            .and_then(|v| v.get("canvas_overlays"))
            .cloned()
            .unwrap_or_else(|| json!({})),
    )
    .context("Invalid StageCut canvas overlays")?;
    let fps = timeline.fps().round().clamp(1.0, 240.0) as u32;
    let canvas_dims = sc_root
        .and_then(|v| v.get("canvas"))
        .and_then(Value::as_array)
        .filter(|arr| arr.len() == 2)
        .map(|arr| {
            (
                arr[0].as_u64().unwrap_or(1280) as u32,
                arr[1].as_u64().unwrap_or(720) as u32,
            )
        })
        .unwrap_or((1280, 720));

    let mut render: Render = sc_root
        .and_then(|v| v.get("render"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(Render {
            preset: None,
            width: Some(canvas_dims.0),
            height: Some(canvas_dims.1),
            fps: fps.max(1),
            fit: true,
            loop_crossfade_ms: None,
        });
    if render.fps == 0 {
        render.fps = DEFAULT_FPS;
    }

    let style: Style = sc_root
        .and_then(|v| v.get("style"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let cover: Cover = sc_root
        .and_then(|v| v.get("cover"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let fade_in_ms = sc_root
        .and_then(|v| v.get("fade_in_ms"))
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let fade_out_ms = sc_root
        .and_then(|v| v.get("fade_out_ms"))
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let chapters = sc_root
        .and_then(|v| v.get("chapters"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let watermark = sc_root
        .and_then(|v| v.get("watermark"))
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    // Extract global effects from FX1
    let mut global_color: Option<ColorGrade> = None;
    let mut global_stylize: Option<StylizeConfig> = None;
    let mut global_backdrop: Option<Backdrop> = None;

    if let Some(fx1) = timeline.track_by_role("adjustment_grade") {
        for eff in &fx1.effects {
            if !eff.is_enabled() {
                continue;
            }
            if let Some(payload) = eff.metadata.get("stagecut").and_then(Value::as_object) {
                let mut clean = payload.clone();
                clean.remove("id");
                clean.remove("enabled");
                clean.remove("engine");
                match eff.effect_name.as_str() {
                    "stagecut.color_grade.v1" => {
                        if let Ok(cg) = serde_json::from_value::<ColorGrade>(Value::Object(clean)) {
                            global_color = Some(cg);
                        }
                    }
                    "stagecut.stylize.v1" => {
                        if let Ok(st) =
                            serde_json::from_value::<StylizeConfig>(Value::Object(clean))
                        {
                            global_stylize = Some(st);
                        }
                    }
                    "stagecut.backdrop.v1" => {
                        if let Ok(bg) = serde_json::from_value::<Backdrop>(Value::Object(clean)) {
                            global_backdrop = Some(bg);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Extract audio mix from A1
    let mut sound: Option<SoundConfig> = None;
    if let Some(a1) = timeline.track_by_role("audio_bgm") {
        for eff in &a1.effects {
            if eff.effect_name == "stagecut.audio_mix.v1" && eff.is_enabled() {
                if let Some(payload) = eff.metadata.get("stagecut").and_then(Value::as_object) {
                    let mut clean = payload.clone();
                    clean.remove("id");
                    clean.remove("enabled");
                    if let Ok(sc) = serde_json::from_value::<SoundConfig>(Value::Object(clean)) {
                        if sc.bgm.is_some() || sc.sfx.is_some() {
                            sound = Some(sc);
                        }
                    }
                }
            }
        }
    }

    // Extract V1 scenes and media sources
    let mut sources: BTreeMap<String, Recording> = BTreeMap::new();
    let mut scenes: Vec<Scene> = Vec::new();
    let mut clip_transitions: Vec<crate::screenplay::ClipTransition> = Vec::new();
    let mut pending_transition: Option<(Option<TransitionSpec>, Option<u32>)> = None;
    let mut src_counter = 0usize;

    if let Some(v1) = timeline.track_by_role("primary_video") {
        for item in &v1.children {
            match item {
                TrackItem::Transition(t) => {
                    pending_transition =
                        Some((Some(t.stagecut_spec()), t.stagecut_audio_crossfade_ms()));
                }
                TrackItem::Gap(_) => {}
                TrackItem::Clip(c) => {
                    let sc = c.metadata.get("stagecut");
                    let scene_kind = sc
                        .and_then(|v| v.get("scene_kind"))
                        .and_then(Value::as_str)
                        .unwrap_or("clip");
                    let (transition_in, audio_crossfade_ms) =
                        pending_transition.take().unwrap_or((None, None));
                    if let (Some(spec), Some(audio_ms)) = (transition_in, audio_crossfade_ms) {
                        clip_transitions.push(crate::screenplay::ClipTransition {
                            after_clip: scenes.len().saturating_sub(1),
                            kind: spec.kind,
                            duration_ms: spec.duration_ms,
                            softness: spec.softness,
                            motion_blur: spec.motion_blur,
                            cubic_zoom_easing: spec.cubic_zoom_easing,
                            audio_crossfade_ms: Some(audio_ms),
                        });
                    }

                    if scene_kind == "generator" {
                        if let Some(mut s) = sc
                            .and_then(|v| v.get("scene"))
                            .and_then(|v| serde_json::from_value::<Scene>(v.clone()).ok())
                        {
                            s.set_duration_ms(c.source_range.duration.to_ms().max(100));
                            scenes.push(s);
                            continue;
                        }
                    }

                    let mr = c.active_media_reference();
                    let url = mr
                        .as_ref()
                        .and_then(|m| m.target_url.clone())
                        .unwrap_or_default();
                    let is_image = scene_kind == "image"
                        || mr.as_ref().and_then(|m| {
                            m.metadata
                                .get("stagecut")
                                .and_then(|s| s.get("media_kind"))
                                .and_then(Value::as_str)
                        }) == Some("image");

                    let fit_mode: FitMode = sc
                        .and_then(|v| v.get("fit_mode"))
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or(FitMode::Cover);
                    let ken_burns: Option<KenBurnsSpec> = sc
                        .and_then(|v| v.get("ken_burns"))
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    let clip_color: Option<ColorGrade> = sc
                        .and_then(|v| v.get("color"))
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    let clip_stylize: Option<StylizeConfig> = sc
                        .and_then(|v| v.get("stylize"))
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    let voiceover = sc
                        .and_then(|v| v.get("voiceover"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);

                    if is_image {
                        scenes.push(Scene::Image {
                            path: url,
                            duration_ms: c.source_range.duration.to_ms().max(100),
                            fit_mode,
                            ken_burns,
                            color: clip_color,
                            stylize: clip_stylize,
                            transition_in,
                            voiceover,
                            vibe: None,
                        });
                    } else {
                        let source_key = sc
                            .and_then(|v| v.get("source_key"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                src_counter += 1;
                                format!("src_{src_counter}")
                            });
                        sources
                            .entry(source_key.clone())
                            .or_insert_with(|| Recording {
                                path: url,
                                platform: None,
                                dimensions: None,
                                events: Vec::new(),
                            });
                        let start_ms = c.source_range.start_time.to_ms().max(0);
                        let end_ms =
                            (start_ms + c.source_range.duration.to_ms().max(100)).max(start_ms + 1);
                        let audio_gain = sc
                            .and_then(|v| v.get("audio_gain"))
                            .and_then(Value::as_f64)
                            .map(|v| v as f32)
                            .unwrap_or(1.0);
                        scenes.push(Scene::Clip {
                            source: source_key,
                            crop: sc
                                .and_then(|v| v.get("crop"))
                                .cloned()
                                .map(serde_json::from_value)
                                .transpose()
                                .context("Invalid clip crop")?,
                            camera: sc
                                .and_then(|v| v.get("camera"))
                                .cloned()
                                .map(serde_json::from_value)
                                .transpose()
                                .context("Invalid clip camera")?
                                .unwrap_or_default(),
                            start_ms,
                            end_ms,
                            speed: c.speed_scalar(),
                            speed_ramp: None,
                            fit_mode,
                            ken_burns,
                            color: clip_color,
                            stylize: clip_stylize,
                            audio_gain,
                            transition_in,
                            voiceover,
                            vibe: None,
                        });
                    }
                }
            }
        }
    }

    // Prefer edited V1 bindings. Restore comparison-only media from metadata.
    if let Some(paths) = sc_root.and_then(|v| v.get("compare_sources")) {
        let paths: BTreeMap<String, String> =
            serde_json::from_value(paths.clone()).context("Invalid StageCut comparison sources")?;
        for scene in &scenes {
            if let Scene::Compare { before, after, .. } = scene {
                for side in [before, after] {
                    if let CompareSide::Source { source, .. } = side {
                        if let Some(path) = paths.get(source) {
                            sources.entry(source.clone()).or_insert_with(|| Recording {
                                path: path.clone(),
                                ..Recording::default()
                            });
                        }
                    }
                }
            }
        }
    }

    // Extract V2 cards
    let mut cards: Vec<TimedCard> = Vec::new();
    if let Some(v2) = timeline.track_by_role("motion_graphics") {
        for item in &v2.children {
            if let TrackItem::Clip(c) = item {
                if let Some(sc) = c.metadata.get("stagecut") {
                    if let Some(card) = sc
                        .get("card")
                        .and_then(|v| serde_json::from_value::<CardSpec>(v.clone()).ok())
                    {
                        let start_ms = (sc
                            .get("timeline_start_s")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0)
                            * 1000.0)
                            .round()
                            .max(0.0) as i64;
                        let dur_ms = c.source_range.duration.to_ms().max(100);
                        cards.push(TimedCard {
                            start_ms,
                            end_ms: start_ms + dur_ms,
                            card,
                        });
                    }
                }
            }
        }
    }

    // Extract V3 captions
    let mut captions: Vec<Caption> = Vec::new();
    if let Some(v3) = timeline.track_by_role("captions_callouts") {
        for item in &v3.children {
            if let TrackItem::Clip(c) = item {
                if let Some(sc) = c.metadata.get("stagecut") {
                    if let Some(text) = sc.get("text").and_then(Value::as_str) {
                        if !text.trim().is_empty() {
                            let start_ms = (sc
                                .get("timeline_start_s")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0)
                                * 1000.0)
                                .round()
                                .max(0.0) as i64;
                            let dur_ms = c.source_range.duration.to_ms().max(100);
                            let position = sc
                                .get("position")
                                .and_then(|v| serde_json::from_value(v.clone()).ok());
                            captions.push(Caption {
                                start_ms,
                                end_ms: start_ms + dur_ms,
                                text: text.to_string(),
                                position,
                                words: Vec::new(),
                                emphasis: Vec::new(),
                                animation: None,
                            });
                        }
                    }
                }
            }
        }
    }

    // Clamp cover within total exported duration
    let total_ms = (timeline.primary_duration_seconds() * 1000.0).round() as i64;
    let clamped_cover = Cover {
        at_ms: if total_ms > 0 {
            cover.at_ms.clamp(0, total_ms.saturating_sub(1))
        } else {
            0
        },
    };

    let matting = sc_root
        .and_then(|v| v.get("matting"))
        .map(|v| serde_json::from_value(v.clone()).context("Invalid StageCut matting metadata"))
        .transpose()?;

    Ok(Screenplay {
        version: 1,
        recording: Recording::default(),
        matting,
        edit: Edit {
            crop: None,
            backdrop: global_backdrop,
            clips: Vec::new(),
            audio: None,
            audio_polish: None,
            cover: clamped_cover,
            camera: Vec::new(),
            captions,
            chapters,
            highlights: overlays.highlights,
            guidekit: overlays.guidekit,
            spotlights: overlays.spotlights,
            magnifiers: overlays.magnifiers,
            redactions: overlays.redactions,
            graphics: overlays.graphics,
            watermark,
            insets: overlays.insets,
            style,
            fade_in_ms,
            fade_out_ms,
            clip_transitions,
            camera_auto: None,
            luts: overlays.luts,
            color: global_color,
            stylize: global_stylize,
            cards,
            sound,
            sources,
            scenes,
        },
        render,
    })
}

/// Helper to create a clean empty `.otiod` timeline scaffold with standard StageCut tracks.
pub fn create_empty_project_timeline(
    name: &str,
    fps: u32,
    preset: Option<RenderPreset>,
) -> Timeline {
    let (w, h) = preset.map_or((1920, 1080), RenderPreset::dimensions);
    let mut tl = Timeline::new(name, f64::from(fps.max(1)), [w, h]);
    if let Some(p) = preset {
        if let Some(sc) = tl
            .metadata
            .get_mut("stagecut")
            .and_then(Value::as_object_mut)
        {
            sc.insert(
                "render".to_string(),
                serde_json::to_value(Render {
                    preset: Some(p),
                    width: None,
                    height: None,
                    fps: fps.max(1),
                    fit: true,
                    loop_crossfade_ms: None,
                })
                .unwrap_or(Value::Null),
            );
            sc.insert(
                "layout_mode".to_string(),
                json!(if p.is_vertical_social() {
                    "vertical_9_16"
                } else {
                    "fullscreen_cinema"
                }),
            );
        }
    }
    tl.ensure_track("track_v1", "V1 Primary Video", "Video", "primary_video");
    tl.ensure_track(
        "track_v2",
        "V2 Motion Graphics & Cards",
        "Video",
        "motion_graphics",
    );
    tl.ensure_track(
        "track_v3",
        "V3 Captions & Callouts",
        "Video",
        "captions_callouts",
    );
    let fx1 = tl.ensure_track(
        "track_fx1",
        "FX1 Global Color & Stylize",
        "Video",
        "adjustment_grade",
    );
    let mut default_grade = serde_json::to_value(ColorGrade::default()).unwrap_or(json!({}));
    if let Some(obj) = default_grade.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_color_grade"));
        obj.insert("enabled".to_string(), json!(false));
    }
    fx1.effects.push(Effect::new(
        "Global Color Grade & 3D LUT",
        "stagecut.color_grade.v1",
        default_grade,
    ));
    let mut default_stylize = serde_json::to_value(StylizeConfig::default()).unwrap_or(json!({}));
    if let Some(obj) = default_stylize.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_stylize"));
        obj.insert("enabled".to_string(), json!(false));
    }
    fx1.effects.push(Effect::new(
        "Stylized Painterly / Ink Shader",
        "stagecut.stylize.v1",
        default_stylize,
    ));

    let a1 = tl.ensure_track("track_a1", "A1 BGM & Soundscape", "Audio", "audio_bgm");
    let mut default_mix = serde_json::to_value(SoundConfig::default()).unwrap_or(json!({}));
    if let Some(obj) = default_mix.as_object_mut() {
        obj.insert("id".to_string(), json!("eff_audio_mix"));
        obj.insert("enabled".to_string(), json!(false));
    }
    a1.effects.push(Effect::new(
        "Audio Mix & Ducking",
        "stagecut.audio_mix.v1",
        default_mix,
    ));
    tl
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::stylize::StylizePreset;
    use crate::screenplay::ColorPreset;

    #[test]
    fn screenplay_otio_roundtrip_preserves_scenes_grade_and_captions() {
        let sp: Screenplay = serde_json::from_value(json!({
            "version": 1,
            "edit": {
                "cover": { "at_ms": 500 },
                "color": { "preset": "mobile_bright_film", "lut_intensity": 0.9, "halation": 0.12 },
                "stylize": { "preset": "valorant_graphic" },
                "captions": [
                    { "start_ms": 200, "end_ms": 1800, "text": "Editable OTIO Timeline" }
                ],
                "sources": {
                    "cam_a": { "path": "media/shot_01.mp4" }
                },
                "scenes": [
                    {
                        "kind": "clip",
                        "source": "cam_a",
                        "start_ms": 1000,
                        "end_ms": 4000,
                        "speed": 1.0,
                        "fit_mode": "cover"
                    },
                    {
                        "kind": "image",
                        "path": "media/frame.png",
                        "duration_ms": 2000,
                        "fit_mode": "cover",
                        "transition_in": { "kind": "film_burn_leak", "duration_ms": 400 }
                    }
                ]
            },
            "render": { "preset": "wechat", "fps": 30, "fit": true }
        }))
        .unwrap();

        let tl = otio_from_screenplay(&sp, Some("Roundtrip Demo"));
        let dir = tempfile::tempdir().unwrap();
        let bundle_dir = dir.path().join("demo.otiod");
        let bundle = OtiodBundle::create(&bundle_dir, &tl).unwrap();
        let (_, loaded) = OtiodBundle::open(&bundle_dir).unwrap();

        let report = validate_otio(&loaded, Some(&bundle)).unwrap();
        assert!(report.valid, "errors: {:?}", report.errors);
        assert_eq!(report.video_clips, 2);
        assert_eq!(report.captions, 1);

        let exported = otio_to_screenplay(&loaded).unwrap();
        assert_eq!(exported.edit.scenes.len(), 2);
        assert_eq!(exported.edit.captions.len(), 1);
        assert_eq!(
            exported.edit.color.as_ref().map(|c| c.preset),
            Some(ColorPreset::MobileBrightFilm)
        );
        assert_eq!(
            exported.edit.stylize.map(|s| s.preset),
            Some(StylizePreset::ValorantGraphic)
        );
        assert_eq!(exported.render.preset, Some(RenderPreset::Wechat));
    }

    #[test]
    fn v1_audio_crossfade_survives_otio_roundtrip() {
        let sp: Screenplay = serde_json::from_value(json!({
            "version": 1,
            "recording": { "path": "media/demo.mp4" },
            "edit": {
                "cover": { "at_ms": 0 },
                "clips": [
                    { "start_ms": 0, "end_ms": 1000 },
                    { "start_ms": 1000, "end_ms": 2000 }
                ],
                "clip_transitions": [{
                    "after_clip": 0,
                    "kind": "wipe_right",
                    "duration_ms": 300,
                    "softness": 0.1,
                    "audio_crossfade_ms": 250
                }]
            },
            "render": { "preset": "wechat", "fps": 30, "fit": true }
        }))
        .unwrap();
        let tl = otio_from_screenplay(&sp, Some("Audio Crossfade"));
        let exported = otio_to_screenplay(&tl).unwrap();
        assert_eq!(exported.edit.clip_transitions.len(), 1);
        let tr = &exported.edit.clip_transitions[0];
        assert_eq!(tr.after_clip, 0);
        assert_eq!(tr.audio_crossfade_ms, Some(250));
        assert_eq!(tr.softness, Some(0.1));
    }

    #[test]
    fn skipped_boundary_keeps_correct_after_clip_index() {
        let sp: Screenplay = serde_json::from_value(json!({
            "version": 1,
            "recording": { "path": "media/demo.mp4" },
            "edit": {
                "cover": { "at_ms": 0 },
                "clips": [
                    { "start_ms": 0, "end_ms": 1000 },
                    { "start_ms": 1000, "end_ms": 2000 },
                    { "start_ms": 2000, "end_ms": 3000 }
                ],
                "clip_transitions": [{
                    "after_clip": 1,
                    "kind": "crossfade",
                    "duration_ms": 300,
                    "audio_crossfade_ms": 250
                }]
            },
            "render": { "preset": "wechat", "fps": 30, "fit": true }
        }))
        .unwrap();
        let exported = otio_to_screenplay(&otio_from_screenplay(&sp, None)).unwrap();
        assert_eq!(exported.edit.clip_transitions.len(), 1);
        assert_eq!(exported.edit.clip_transitions[0].after_clip, 1);
        assert_eq!(
            exported.edit.clip_transitions[0].audio_crossfade_ms,
            Some(250)
        );
    }

    #[test]
    fn cubic_zoom_easing_survives_otio_roundtrip() {
        let sp: Screenplay = serde_json::from_value(json!({
            "version": 1,
            "edit": {
                "cover": { "at_ms": 0 },
                "scenes": [
                    { "kind": "card", "duration_ms": 1000, "card": { "kind": "title_card", "title": "A" } },
                    { "kind": "card", "duration_ms": 1000, "card": { "kind": "title_card", "title": "B" },
                      "transition_in": { "kind": "zoom_through", "duration_ms": 300,
                                         "cubic_zoom_easing": true } }
                ]
            },
            "render": { "preset": "wechat", "fps": 30, "fit": true }
        }))
        .unwrap();
        let exported = otio_to_screenplay(&otio_from_screenplay(&sp, None)).unwrap();
        match &exported.edit.scenes[1] {
            crate::screenplay::Scene::Card { transition_in, .. } => {
                assert_eq!(transition_in.unwrap().cubic_zoom_easing, true);
            }
            other => panic!("expected card scene, got {other:?}"),
        }
    }
}

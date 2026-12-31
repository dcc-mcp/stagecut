use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};

use crate::effects::stylize::StylizeConfig;
use crate::scaling::Crop;

pub const DEFAULT_ACCENT: &str = "#4a8fff";
pub const DEFAULT_CURSOR_SIZE: f64 = 1.0;
pub const DEFAULT_CAMERA_RESPONSE_MS: f64 = 520.0;
pub const MAX_DIMENSION: u32 = 16_384;
pub const MAX_FPS: u32 = 240;
pub const DEFAULT_FPS: u32 = 30;
pub const MAX_ZOOM: f64 = 1000.0;

fn default_speed() -> f64 {
    1.0
}

fn default_button() -> Button {
    Button::Left
}

fn default_accent() -> String {
    DEFAULT_ACCENT.to_string()
}

fn default_cursor_size() -> f64 {
    DEFAULT_CURSOR_SIZE
}

fn default_camera_response_ms() -> f64 {
    DEFAULT_CAMERA_RESPONSE_MS
}

/// A recorded video edit. All times are milliseconds. The selected cover is
/// encoded first for one frame; authored times refer to the story that follows.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Screenplay {
    /// Contract version supported by this executable.
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// Primary recording source. Optional when `edit.scenes` supplies all timeline items.
    #[serde(default)]
    pub recording: Recording,
    pub edit: Edit,
    /// Optional local subject matting pass for a presenter ROI; never enabled implicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matting: Option<MattingConfig>,
    /// Omit for the 1280 × 720 sharing canvas at 30 fps.
    #[serde(default)]
    pub render: Render,
}

/// Opt-in foreground cutout from a recorded presenter ROI. The generated RGBA
/// matte/video is bound explicitly under `edit.graphics`; this block records the
/// source, ROI, confidence gate, and fallback policy used to produce it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MattingConfig {
    /// Named `edit.sources` key, or empty for the primary `recording.path`.
    #[serde(default)]
    pub source: String,
    /// Presenter region in source video pixels.
    pub roi: Rect,
    /// Minimum segmentation mean alpha required to accept a frame (0..=1).
    #[serde(default = "default_min_confidence")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub min_confidence: f64,
    /// Feather radius applied to the matte edge in source pixels (0..=32).
    #[serde(default = "default_matte_feather")]
    #[schemars(range(min = 0.0, max = 32.0))]
    pub feather: f32,
    /// Fraction of low-confidence frames above which matting refuses to emit output.
    #[serde(default = "default_max_fallback_ratio")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub max_fallback_ratio: f64,
}

fn default_min_confidence() -> f64 {
    0.45
}
fn default_matte_feather() -> f32 {
    2.0
}
fn default_max_fallback_ratio() -> f64 {
    0.20
}

impl MattingConfig {
    pub fn validate(
        &self,
        root: &Path,
        sources: &BTreeMap<String, Recording>,
        primary_path: &str,
    ) -> Result<()> {
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            bail!("matting.min_confidence must be in 0..=1");
        }
        if !self.feather.is_finite() || !(0.0..=32.0).contains(&self.feather) {
            bail!("matting.feather must be in 0..=32");
        }
        if !self.max_fallback_ratio.is_finite() || !(0.0..=1.0).contains(&self.max_fallback_ratio) {
            bail!("matting.max_fallback_ratio must be in 0..=1");
        }
        let roi = [self.roi.x, self.roi.y, self.roi.width, self.roi.height];
        if roi.iter().any(|v| !v.is_finite()) {
            bail!("matting.roi must have finite coordinates");
        }
        if self.roi.width <= 0.0 || self.roi.height <= 0.0 {
            bail!("matting.roi must have positive width and height");
        }
        if let Some(info) = self.source_info(root, sources, primary_path)? {
            let w = info.width as f64;
            let h = info.height as f64;
            if self.roi.x < 0.0
                || self.roi.y < 0.0
                || self.roi.x + self.roi.width > w
                || self.roi.y + self.roi.height > h
            {
                bail!("matting.roi must fit inside the source video ({w:.0}x{h:.0})");
            }
        }
        Ok(())
    }

    /// Resolve `matting.source` against named `edit.sources` keys, with an empty
    /// value selecting the primary `recording.path`.
    pub fn resolve_source(
        &self,
        root: &Path,
        sources: &BTreeMap<String, Recording>,
        primary_path: &str,
    ) -> Result<PathBuf> {
        let source = self.source.trim();
        let raw = if source.is_empty() {
            primary_path.trim()
        } else if let Some(rec) = sources.get(source) {
            rec.path.trim()
        } else {
            bail!("matting.source `{source}` is not a named edit.sources key");
        };
        if raw.is_empty() {
            bail!("matting.source requires a non-empty recording path");
        }
        let p = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            root.join(raw)
        };
        if !p.is_file() {
            bail!("matting.source video does not exist: {}", p.display());
        }
        Ok(p)
    }

    pub fn source_info(
        &self,
        root: &Path,
        sources: &BTreeMap<String, Recording>,
        primary_path: &str,
    ) -> Result<Option<crate::media::VideoInfo>> {
        if self.source.trim().is_empty() && primary_path.trim().is_empty() {
            return Ok(None);
        }
        let p = self.resolve_source(root, sources, primary_path)?;
        crate::media::inspect_video(&p).map(Some)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    /// Recording path, relative to the screenplay file or absolute.
    #[serde(default)]
    pub path: String,
    /// Required when displaying a shortcut; determines modifier labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    /// Optional assertion of the full recording dimensions used by captured events.
    /// Actual dimensions are read from the video. Normalize capture coordinates first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<Dimensions>,
    /// Events ordered by source_ms, measured from the first video frame.
    #[serde(default)]
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Macos,
    Windows,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl Default for Button {
    fn default() -> Self {
        Button::Left
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PointerModifier {
    Ctrl,
    Alt,
    Shift,
    Meta,
}

/// A point in full recording pixels, before zoom or output resizing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    #[schemars(range(min = 0.0))]
    pub x: f64,
    #[schemars(range(min = 0.0))]
    pub y: f64,
}

/// A rectangle in full recording pixels. It must fit inside the recording.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    #[schemars(range(min = 0.0))]
    pub x: f64,
    #[schemars(range(min = 0.0))]
    pub y: f64,
    #[schemars(range(min = 0.000_001))]
    pub width: f64,
    #[schemars(range(min = 0.000_001))]
    pub height: f64,
}

/// An authentic recorded interaction. Positions use recording pixels.
/// Times start at the first recorded video frame. Clicks animate automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Move {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
    },
    Click {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
        #[serde(default = "default_button")]
        button: Button,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<PointerModifier>,
    },
    DoubleClick {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
        #[serde(default = "default_button")]
        button: Button,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<PointerModifier>,
        /// Measured gap between presses. Older projects use the animation default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(range(min = 1))]
        interval_ms: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        second_position: Option<Point>,
    },
    /// Stationary long press timed from button down.
    Hold {
        #[schemars(range(min = 0))]
        source_ms: i64,
        #[schemars(range(min = 1))]
        duration_ms: u32,
        position: Point,
        #[serde(default = "default_button")]
        button: Button,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<PointerModifier>,
    },
    Scroll {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
        /// Signed line steps, positive right and down. Legacy positions omit both axes.
        #[serde(default)]
        delta_x: i32,
        #[serde(default)]
        delta_y: i32,
        /// Native dispatch times relative to the first wheel detent.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        step_offsets_ms: Vec<u32>,
    },
    Drag {
        #[schemars(range(min = 0))]
        source_ms: i64,
        from: Point,
        to: Point,
        #[serde(default = "default_button")]
        button: Button,
        /// Source-time button down. Intermediate moves retain the measured path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(range(min = 0))]
        press_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modifiers: Vec<PointerModifier>,
    },
    Shortcut {
        #[schemars(range(min = 0))]
        source_ms: i64,
        #[schemars(length(min = 1))]
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
        /// Actual key hold time in recording milliseconds. Omit for a tap.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(range(min = 1))]
        duration_ms: Option<u32>,
    },
    /// Typing displays an explicit safe summary. Never include sensitive values.
    Typing {
        #[schemars(range(min = 0))]
        source_ms: i64,
        display: TypingDisplay,
    },
}

impl Event {
    /// A native drag ends at release. Link it to its press before cuts remove
    /// events, ignoring keyboard events interleaved with pointer samples.
    pub(crate) fn with_drag_starts(events: &[Self]) -> impl Iterator<Item = (&Self, Option<i64>)> {
        let mut press = None;
        events.iter().map(move |event| {
            let start = match event {
                Self::Shortcut { .. } | Self::Typing { .. } => None,
                Self::Move {
                    source_ms,
                    position,
                } => {
                    press = Some((*source_ms, *position));
                    None
                }
                Self::Drag { from, press_ms, .. } => {
                    let preceding = press.take().filter(|(_, pos)| pos == from);
                    press_ms.or_else(|| preceding.map(|(at, _)| at))
                }
                _ => {
                    press = None;
                    None
                }
            };
            (event, start)
        })
    }

    pub fn source_ms(&self) -> i64 {
        match self {
            Event::Move { source_ms, .. }
            | Event::Click { source_ms, .. }
            | Event::DoubleClick { source_ms, .. }
            | Event::Hold { source_ms, .. }
            | Event::Scroll { source_ms, .. }
            | Event::Drag { source_ms, .. }
            | Event::Shortcut { source_ms, .. }
            | Event::Typing { source_ms, .. } => *source_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TypingDisplay {
    Protected,
    Count {
        #[schemars(range(min = 1))]
        characters: u64,
    },
    /// Only use when the recorded text is safe to display.
    Text {
        #[schemars(length(min = 1))]
        text: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Timed RGB .cube grades on the canvas before annotations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub luts: Vec<LutCue>,
    /// Optional crop rectangle in full recording pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
    /// Fit the recording into a desktop-style frame. Omit to keep the original layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Backdrop>,
    /// Ordered forward source intervals. Duration is derived from range / speed.
    #[serde(default)]
    pub clips: Vec<Clip>,
    /// Keep one source audio track across the edit. Omit for silent output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    /// Optional deterministic audio polish for promotional copies.
    /// Off by default so evidence-mode renders stay sample-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_polish: Option<crate::media::audio_polish::AudioPolishConfig>,
    /// Composed story frame used as the first encoded frame. Must be within story duration.
    #[serde(default)]
    pub cover: Cover,
    /// Story-time keyframes. Omit for full-frame. Start at zero; last state holds.
    #[serde(default)]
    pub camera: Vec<Camera>,
    #[serde(default)]
    pub captions: Vec<Caption>,
    /// Optional ordered story-time chapters rendered as a bottom segmented progress bar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub highlights: Vec<Overlay>,
    /// Timed GuideKit annotation layers (hand-drawn Beer-Lambert wet ink, 4x4 MSAA chisel highlighters,
    /// animated two-pass marching-ants + 8-handle marquee selections, and frosted glass platters).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guidekit: Vec<crate::guidekit_layer::GuideKitCue>,
    /// Keep selected recording regions sharp while dimming or defocusing the surroundings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotlights: Vec<Spotlight>,
    /// Circular detail lenses. Omit the center to track the rendered pointer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnifiers: Vec<Magnifier>,
    /// Single recording: source pixels before camera moves. Scenes: output canvas
    /// pixels after transitions and overlays. Use opaque masks for secrets.
    #[serde(default)]
    pub redactions: Vec<Redaction>,
    /// Story-time image layers in output canvas pixels, drawn in list order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphics: Vec<Graphic>,
    /// Optional corner logo and/or text watermark rendered across all story frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<Watermark>,
    /// Optional live Picture-in-Picture (PiP) insets mirroring another region of the source frame
    /// (e.g. showing the 3D Viewport while zoomed into a parameter panel).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub insets: Vec<Inset>,
    #[serde(default)]
    pub style: Style,
    /// Optional story opening fade-in from black in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 5000))]
    pub fade_in_ms: Option<u32>,
    /// Optional story closing fade-out to black in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 5000))]
    pub fade_out_ms: Option<u32>,
    /// Optional transitions between consecutive single-source `edit.clips`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clip_transitions: Vec<ClipTransition>,
    /// Optional automatic click-clustering zoom/pan generator when `camera` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_auto: Option<AutoCameraConfig>,
    /// Global color grading look, `.cube` 3D LUT, and tone adjustments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorGrade>,
    /// Optional global stylized painterly / ink / halftone / halation shader pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stylize: Option<StylizeConfig>,
    /// Story-time native motion cards (lower thirds, vlog stamps, code/diff cards).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<TimedCard>,
    /// Procedural SFX and BGM soundtrack with automatic voiceover ducking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundConfig>,
    /// Named media sources for multi-clip vlogs, multi-app demos, and Before/After compares.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, Recording>,
    /// Multi-scene timeline (video clips, photos, cards, native terminal, split compare).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<Scene>,
}

impl Edit {
    /// Remap story cues together. Masks must cover the full source interval
    /// even when an edit places its boundaries between whole milliseconds.
    pub(crate) fn retime_story(&mut self, map: impl Fn(i64) -> f64) {
        let floor = |ms| map(ms).floor() as i64;
        self.cover.at_ms = floor(self.cover.at_ms);
        for key in &mut self.camera {
            key.at_ms = floor(key.at_ms);
        }
        for mask in &mut self.redactions {
            mask.start_ms = floor(mask.start_ms);
            mask.end_ms = map(mask.end_ms).ceil() as i64;
        }
        macro_rules! shift {
            ($($name:ident),*) => {$(
                for cue in &mut self.$name {
                    cue.start_ms = floor(cue.start_ms);
                    cue.end_ms = floor(cue.end_ms);
                }
            )*};
        }
        shift!(
            captions, chapters, cards, highlights, guidekit, spotlights, magnifiers, insets,
            graphics, luts
        );
        for cap in &mut self.captions {
            for word in &mut cap.words {
                word.start_ms = floor(word.start_ms).max(cap.start_ms);
                word.end_ms = floor(word.end_ms).min(cap.end_ms);
            }
        }
    }

    /// Story-time intervals that need their original reading or movement time.
    /// A persistent redaction alone is not evidence of activity.
    pub(crate) fn activity_intervals(&self) -> Vec<(i64, i64)> {
        let mut intervals = Vec::new();
        macro_rules! include_cues {
            ($($field:ident),*) => {$(
                intervals.extend(self.$field.iter().map(|cue| (cue.start_ms, cue.end_ms)));
            )*};
        }
        include_cues!(
            captions, cards, highlights, guidekit, spotlights, magnifiers, insets, graphics, luts
        );
        intervals
    }
}

fn default_padding() -> f32 {
    40.0
}

fn default_radius() -> f32 {
    16.0
}

fn default_shadow() -> f32 {
    0.4
}

/// Lengths are scaled relative to a 720 px short canvas edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Backdrop {
    #[serde(default)]
    pub source: BackdropSource,
    /// Minimum space around the fitted recording, inside any chapter strip.
    #[serde(default = "default_padding")]
    #[schemars(range(min = 0.0, max = 300.0))]
    pub padding: f32,
    #[serde(default = "default_radius")]
    #[schemars(range(min = 0.0, max = 128.0))]
    pub radius: f32,
    /// Drop shadow opacity.
    #[serde(default = "default_shadow")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub shadow: f32,
    /// Blur sigma. Defaults to 24 for video and zero for still backgrounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 64.0))]
    pub blur: Option<f32>,
    /// Optional window or device frame around the recording content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chrome: Option<WindowChrome>,
    /// Chrome header appearance (`dark` or `light`).
    #[serde(default)]
    pub chrome_theme: ChromeTheme,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WindowChrome {
    Macos {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Browser {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Terminal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Phone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChromeTheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopPreset {
    #[default]
    Ocean,
    Dusk,
    Dawn,
    /// Clean warm-white editorial paper backdrop with subtle architectural hairlines.
    LightEditorial,
    /// Deep graphite engineering canvas with restrained blueprint micro-grid.
    GraphiteTechnical,
    /// Warm cinema slate with subtle golden-amber vignette and fine film tone.
    WarmFilm,
    /// High-contrast ink canvas with faint drafting grid for technical demos.
    InkGrid,
    /// Soft neutral monochrome studio gradient that preserves UI color accuracy.
    SoftMonochrome,
}

impl DesktopPreset {
    pub const ALL: &'static [Self] = &[
        Self::Ocean,
        Self::Dusk,
        Self::Dawn,
        Self::LightEditorial,
        Self::GraphiteTechnical,
        Self::WarmFilm,
        Self::InkGrid,
        Self::SoftMonochrome,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ocean => "ocean",
            Self::Dusk => "dusk",
            Self::Dawn => "dawn",
            Self::LightEditorial => "light_editorial",
            Self::GraphiteTechnical => "graphite_technical",
            Self::WarmFilm => "warm_film",
            Self::InkGrid => "ink_grid",
            Self::SoftMonochrome => "soft_monochrome",
        }
    }

    pub fn parse_name(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase().replace('-', "_");
        Self::ALL.iter().copied().find(|p| p.as_str() == key)
    }

    pub fn recommended_accent(self) -> &'static str {
        match self {
            Self::Ocean => "#4a8fff",
            Self::Dusk => "#8b5cf6",
            Self::Dawn => "#ea580c",
            Self::LightEditorial => "#2563eb",
            Self::GraphiteTechnical => "#38bdf8",
            Self::WarmFilm => "#d97706",
            Self::InkGrid => "#22d3ee",
            Self::SoftMonochrome => "#475569",
        }
    }

    pub fn recommended_chrome_theme(self) -> ChromeTheme {
        match self {
            Self::LightEditorial | Self::SoftMonochrome => ChromeTheme::Light,
            _ => ChromeTheme::Dark,
        }
    }

    pub fn recommended_font_pairing(self) -> FontPairing {
        match self {
            Self::LightEditorial => FontPairing::EditorialSans,
            Self::GraphiteTechnical | Self::InkGrid => FontPairing::TechnicalMono,
            Self::WarmFilm | Self::SoftMonochrome => FontPairing::HumanistClean,
            Self::Ocean | Self::Dusk | Self::Dawn => FontPairing::DefaultUi,
        }
    }
}

/// Curated font pairing presets using locally installed licensed fonts with embedded DejaVu Sans
/// and system CJK fallback. Never downloads fonts over the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FontPairing {
    /// Existing default: embedded DejaVu Sans + system CJK fallback.
    #[default]
    DefaultUi,
    /// Editorial sans pairing tuned for product walkthroughs and documentation demos.
    EditorialSans,
    /// Technical monospace-forward pairing for CLI, SDK, and code-centric demos.
    TechnicalMono,
    /// Balanced humanist pairing with reliable CJK/Latin fallback.
    HumanistClean,
}

impl FontPairing {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DefaultUi => "default_ui",
            Self::EditorialSans => "editorial_sans",
            Self::TechnicalMono => "technical_mono",
            Self::HumanistClean => "humanist_clean",
        }
    }
}

fn is_default_font_pairing(pairing: &FontPairing) -> bool {
    *pairing == FontPairing::DefaultUi
}

/// Selection policy for deterministic studio theme variety in creative demos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSelectionMode {
    #[default]
    Pinned,
    SeededShuffle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StudioThemePolicy {
    /// `pinned` preserves explicit backdrop settings; `seeded_shuffle` chooses deterministically.
    #[serde(default)]
    pub mode: ThemeSelectionMode,
    /// Deterministic seed string (e.g. project slug). Required when `mode` is `seeded_shuffle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// Explicitly pin a backdrop preset, overriding shuffle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<DesktopPreset>,
    /// Exclude a recently used backdrop preset when more than one candidate exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_recent: Option<DesktopPreset>,
    /// Optional explicit font pairing override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_pairing: Option<FontPairing>,
}

/// Deterministically resolve a studio backdrop preset and font pairing from a policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedThemeReceipt {
    pub mode: ThemeSelectionMode,
    pub seed: Option<String>,
    pub backdrop_preset: DesktopPreset,
    pub font_pairing: FontPairing,
    pub accent: String,
    pub chrome_theme: ChromeTheme,
    pub excluded_recent: Option<DesktopPreset>,
}

impl StudioThemePolicy {
    pub fn resolve(&self, fallback_preset: DesktopPreset) -> ResolvedThemeReceipt {
        let mut chosen = self.pin.unwrap_or(fallback_preset);
        if self.pin.is_none() && self.mode == ThemeSelectionMode::SeededShuffle {
            let candidates: Vec<DesktopPreset> = DesktopPreset::ALL
                .iter()
                .copied()
                .filter(|p| Some(*p) != self.exclude_recent)
                .collect();
            let pool = if candidates.is_empty() {
                DesktopPreset::ALL
            } else {
                &candidates
            };
            let seed_bytes = self.seed.as_deref().unwrap_or("stagecut").as_bytes();
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(seed_bytes);
            let idx = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8])) as usize;
            chosen = pool[idx % pool.len()];
        }
        let font_pairing = self
            .font_pairing
            .unwrap_or_else(|| chosen.recommended_font_pairing());
        ResolvedThemeReceipt {
            mode: self.mode,
            seed: self.seed.clone(),
            backdrop_preset: chosen,
            font_pairing,
            accent: chosen.recommended_accent().to_string(),
            chrome_theme: chosen.recommended_chrome_theme(),
            excluded_recent: self.exclude_recent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BackdropSource {
    /// Built-in desktop wallpaper.
    Desktop {
        #[serde(default)]
        preset: DesktopPreset,
    },
    /// Local wallpaper fitted by a centered cover crop.
    Image {
        #[schemars(length(min = 1))]
        path: String,
    },
    Solid {
        #[schemars(regex(pattern = "^#[0-9a-fA-F]{6}$"))]
        color: String,
    },
    /// Diagonal gradient between two #RRGGBB colors.
    Gradient {
        #[schemars(regex(pattern = "^#[0-9a-fA-F]{6}$"))]
        from: String,
        #[schemars(regex(pattern = "^#[0-9a-fA-F]{6}$"))]
        to: String,
    },
    /// A cover crop of the current, already masked camera view.
    Video,
}

impl Default for BackdropSource {
    fn default() -> Self {
        Self::Desktop {
            preset: DesktopPreset::default(),
        }
    }
}

fn default_inset_width_ratio() -> f64 {
    0.32
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inset {
    /// Inclusive story time.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time, within story duration.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    /// Source rectangle in full recording pixels to mirror live inside the PiP window.
    pub source_rect: Rect,
    /// Corner anchor on the output canvas (default: top_right).
    #[serde(default)]
    pub position: WatermarkPosition,
    /// Target PiP width as a fraction of output canvas width in 0.15..=0.50 (default: 0.32).
    #[serde(default = "default_inset_width_ratio")]
    #[schemars(range(min = 0.15, max = 0.50))]
    pub width_ratio: f64,
    /// Optional concise label badge rendered on the PiP frame (e.g. "3D Viewport · Live").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkPosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

fn default_watermark_opacity() -> f64 {
    0.72
}

fn default_watermark_height() -> u32 {
    28
}

fn default_watermark_margin() -> u32 {
    18
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watermark {
    /// Optional PNG/JPEG logo image path (relative to screenplay or absolute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Optional short text label (shown alone or beside the logo image).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Corner anchor in output canvas pixels (default: top_right).
    #[serde(default)]
    pub position: WatermarkPosition,
    /// Opacity in 0.05..=1.0 (default: 0.72).
    #[serde(default = "default_watermark_opacity")]
    #[schemars(range(min = 0.05, max = 1.0))]
    pub opacity: f64,
    /// Target logo height in 720p reference pixels (scaled by output resolution, default: 28).
    #[serde(default = "default_watermark_height")]
    #[schemars(range(min = 12, max = 240))]
    pub height: u32,
    /// Inset from canvas edges in 720p reference pixels (scaled by output resolution, default: 18).
    #[serde(default = "default_watermark_margin")]
    #[schemars(range(min = 0, max = 200))]
    pub margin: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LutCue {
    pub path: String,
    pub start_ms: i64,
    pub end_ms: i64,
    #[serde(default = "default_one_f32")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub mix: f32,
    /// Reveal graded pixels from the left. Zero applies the look immediately.
    #[serde(default)]
    pub wipe_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Graphic {
    pub start_ms: i64,
    pub end_ms: i64,
    /// Destination rectangle in output canvas pixels.
    pub rect: Crop,
    pub source: GraphicSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphicSource {
    Image {
        path: String,
    },
    /// Consecutively numbered PNG files beginning at the lowest frame number.
    Sequence {
        directory: String,
        fps: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    /// Inclusive source time in milliseconds.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive source time; greater than start_ms and within the video.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    /// Positive finite playback speed. No editorial maximum. Output must contain a story frame.
    #[serde(default = "default_speed")]
    pub speed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Audio {
    /// Zero-based index among the recording's audio streams. Keep only this track.
    /// Requires contiguous clips at speed 1. The cover frame is silent.
    pub source_track: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cover {
    #[schemars(range(min = 0))]
    pub at_ms: i64,
}

fn default_perspective() -> f64 {
    1200.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// Story time before the cover frame is prepended.
    #[schemars(range(min = 0))]
    pub at_ms: i64,
    pub center: Point,
    /// 1 shows the selected region. Larger values zoom in.
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub zoom: f64,
    /// Optional 2.5D horizontal tilt angle in degrees (-15..=15).
    #[serde(default)]
    #[schemars(range(min = -15.0, max = 15.0))]
    pub tilt_x: f64,
    /// Optional 2.5D vertical tilt angle in degrees (-15..=15).
    #[serde(default)]
    #[schemars(range(min = -15.0, max = 15.0))]
    pub tilt_y: f64,
    /// Virtual camera focal distance in pixels for 2.5D tilt (default: 1200).
    #[serde(default = "default_perspective")]
    #[schemars(range(min = 300.0, max = 10000.0))]
    pub perspective: f64,
}

impl Camera {
    pub fn flat(at_ms: i64, center: Point, zoom: f64) -> Self {
        Self {
            at_ms,
            center,
            zoom,
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: default_perspective(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionPosition {
    /// Automatically lift caption to top when active spotlights/highlights overlap the bottom third.
    #[default]
    Auto,
    Bottom,
    Top,
}

fn is_default_caption_position(pos: &CaptionPosition) -> bool {
    *pos == CaptionPosition::Auto
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionTheme {
    /// Automatically choose frosted light-glass on dark UIs and dark obsidian pill on light UIs.
    #[default]
    Auto,
    Dark,
    Light,
}

fn is_default_caption_theme(theme: &CaptionTheme) -> bool {
    *theme == CaptionTheme::Auto
}

fn default_caption_scale() -> f32 {
    1.0
}

fn is_default_caption_scale(scale: &f32) -> bool {
    (*scale - 1.0).abs() < 1e-6
}

/// Optional explicit word-level timing inside a caption cue (story milliseconds).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptionWord {
    #[schemars(length(min = 1))]
    pub text: String,
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    /// Emphasize this specific word token with accent contrast and subtle lift.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub emphasize: bool,
}

/// Optional restrained entrance/exit animation for captions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionAnimation {
    /// Default fade-only behavior (unchanged for existing plain captions).
    #[default]
    Fade,
    /// Subtle vertical lift on enter and drop on exit.
    SlideUp,
    /// Restrained spring-like lift/scale entrance.
    Pop,
}

fn is_default_caption_animation(anim: &CaptionAnimation) -> bool {
    *anim == CaptionAnimation::Fade
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Caption {
    /// Inclusive story time.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time, within story duration.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    #[schemars(length(min = 1))]
    pub text: String,
    /// Optional per-caption placement override (`auto`, `bottom`, or `top`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<CaptionPosition>,
    /// Optional explicit word-level timestamps within `[start_ms, end_ms]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<CaptionWord>,
    /// Optional keywords to emphasize in caption rendering (case-insensitive match).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emphasis: Vec<String>,
    /// Optional per-caption entrance/exit animation override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<CaptionAnimation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    /// Inclusive story time.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time, within story duration.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    #[schemars(length(min = 1))]
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CalloutAnchor {
    #[default]
    Auto,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Overlay {
    /// Inclusive story time.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time, within story duration.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    pub rect: Rect,
    /// Use marker for a translucent text highlight with an animated underline.
    #[serde(default)]
    pub marker: bool,
    /// Optional concise callout label rendered beside a highlight box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub label: Option<String>,
    /// Optional numbered step badge (1, 2, 3...) displayed on the callout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 99))]
    pub step: Option<u32>,
    /// Optional curved pointer arrow connecting the callout badge to the target rect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrow: Option<CalloutAnchor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightShape {
    #[default]
    RoundedRect,
    Ellipse,
}

fn default_dim() -> f32 {
    0.32
}

fn default_feather() -> f32 {
    48.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spotlight {
    /// Inclusive story time.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    pub rect: Rect,
    #[serde(default)]
    pub shape: SpotlightShape,
    /// Recenter the rectangle on the animated recording pointer.
    #[serde(default)]
    pub follow_cursor: bool,
    /// Fraction of background brightness removed. Set to zero for blur alone.
    #[serde(default = "default_dim")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub dim: f32,
    /// Blur outside the focus area, in 720p reference pixels.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 64.0))]
    pub blur: f32,
    /// Soft edge width outside the focus area, in 720p reference pixels.
    #[serde(default = "default_feather")]
    #[schemars(range(min = 0.0, max = 256.0))]
    pub feather: f32,
    /// Additional corner falloff outside the aperture.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub vignette: f32,
}

fn default_lens_radius() -> f64 {
    112.0
}
fn default_lens_zoom() -> f64 {
    2.0
}

/// In-place detail magnification without moving the surrounding frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Magnifier {
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    /// Recording pixels, or canvas pixels for scenes. Omit to follow the pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<Point>,
    /// Radius in 720p reference pixels.
    #[serde(default = "default_lens_radius")]
    #[schemars(range(min = 24.0, max = 320.0))]
    pub radius: f64,
    #[serde(default = "default_lens_zoom")]
    #[schemars(range(min = 1.05, max = 6.0))]
    pub zoom: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Redaction {
    /// Inclusive story time. Masks never fade.
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    /// Exclusive story time.
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    pub rect: Rect,
    /// Override edit.style.redaction_style for this region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<RedactionStyle>,
    /// Source pixels. Blur sigma (default 14) or mosaic block size (default 16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 4, max = 128))]
    pub strength: Option<u32>,
    /// Accepted for compatibility with older screenplays. Never displayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum RedactionStyle {
    /// Opaque gray privacy core with a feathered, defocused surround.
    #[default]
    Frosted,
    /// Solid opaque black rectangle.
    SolidBlack,
    /// Soft blur. Retains source color and structure. Unsuitable for secrets.
    Blur,
    /// Block averages. Retains source color and structure. Unsuitable for secrets.
    Pixelate,
}

impl RedactionStyle {
    pub(crate) fn opaque(self) -> bool {
        matches!(self, Self::Frosted | Self::SolidBlack)
    }

    pub(crate) fn validate_strength(self, strength: Option<u32>) -> Result<()> {
        if let Some(value) = strength {
            if self.opaque() || !(4..=128).contains(&value) {
                bail!("strength must be 4..=128 and is only valid for blur or pixelate");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterBarPosition {
    /// Top edge of the canvas — never occluded by native video player bottom seek bars (default).
    #[default]
    Top,
    /// Bottom edge of the canvas (for borderless/kiosk playback without native player controls).
    Bottom,
}

fn is_default_chapter_bar_position(pos: &ChapterBarPosition) -> bool {
    *pos == ChapterBarPosition::Top
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Arrow,
    Hand,
    /// Switch to a pointing hand just before each click.
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutStyle {
    #[default]
    Pill,
    Keycaps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStyle {
    #[default]
    Pill,
    Karaoke,
    /// High-contrast centered bold outlined captions tuned for Douyin / TikTok / YouTube Shorts.
    BoldPop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Style {
    #[serde(default)]
    pub cursor_style: CursorStyle,
    #[serde(default)]
    pub shortcut_style: ShortcutStyle,
    /// Display mouse gestures alongside shortcuts in tutorial recordings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mouse_badges: bool,
    #[serde(default = "default_accent")]
    #[schemars(regex(pattern = "^#[0-9a-fA-F]{6}$"))]
    pub accent: String,
    /// Cursor scale relative to the built-in size.
    #[serde(default = "default_cursor_size")]
    pub cursor_size: f64,
    /// Fade the rendered pointer after this many idle milliseconds. Omit to keep it visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 200, max = 60000))]
    pub cursor_idle_ms: Option<u32>,
    /// Automatic camera approach and pan time in story milliseconds.
    #[serde(default = "default_camera_response_ms")]
    pub camera_response_ms: f64,
    /// Keep the selected region centered and disable cursor flourishes and click bounce.
    #[serde(default)]
    pub reduced_motion: bool,
    /// Default for redactions. Only frosted and solid_black replace all private pixels.
    #[serde(default)]
    pub redaction_style: RedactionStyle,
    /// Placement of the optional `edit.chapters` segmented progress bar (default: "top" so native player seek bars never cover it).
    #[serde(default, skip_serializing_if = "is_default_chapter_bar_position")]
    pub chapter_bar_position: ChapterBarPosition,
    /// Caption pill anchor placement (`auto` avoids overlapping bottom spotlights/highlights/lower-thirds, or `bottom`/`top`).
    #[serde(default, skip_serializing_if = "is_default_caption_position")]
    pub caption_position: CaptionPosition,
    /// Caption pill contrast polarity (`auto` adapts to underlying UI brightness, or `dark`/`light`).
    #[serde(default, skip_serializing_if = "is_default_caption_theme")]
    pub caption_theme: CaptionTheme,
    /// Caption font size multiplier relative to the canvas-adaptive baseline (0.6..=1.8, default: 1.0).
    #[serde(
        default = "default_caption_scale",
        skip_serializing_if = "is_default_caption_scale"
    )]
    #[schemars(range(min = 0.6, max = 1.8))]
    pub caption_scale: f32,
    #[serde(default)]
    pub caption_style: CaptionStyle,
    /// Default restrained entrance/exit animation for captions (`fade`, `slide_up`, or `pop`).
    #[serde(default, skip_serializing_if = "is_default_caption_animation")]
    pub caption_animation: CaptionAnimation,
    /// Reusable font pairing preset with local licensed fonts + CJK/Latin fallback.
    #[serde(default, skip_serializing_if = "is_default_font_pairing")]
    pub font_pairing: FontPairing,
    /// Optional seeded studio theme policy for creative demos (disabled by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_policy: Option<StudioThemePolicy>,
    /// Optional custom TTF/OTF font file path prepended to the text renderer fallback chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_path: Option<String>,
    /// Directional motion blur strength during fast cursor moves and camera pans (0.0..=1.0).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub motion_blur: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            cursor_style: CursorStyle::default(),
            shortcut_style: ShortcutStyle::default(),
            mouse_badges: false,
            accent: default_accent(),
            cursor_size: default_cursor_size(),
            cursor_idle_ms: None,
            camera_response_ms: default_camera_response_ms(),
            reduced_motion: false,
            redaction_style: RedactionStyle::Frosted,
            chapter_bar_position: ChapterBarPosition::Top,
            caption_position: CaptionPosition::Auto,
            caption_theme: CaptionTheme::Auto,
            caption_scale: default_caption_scale(),
            caption_style: CaptionStyle::Pill,
            caption_animation: CaptionAnimation::Fade,
            font_pairing: FontPairing::DefaultUi,
            theme_policy: None,
            font_path: None,
            motion_blur: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenderPreset {
    /// 1920x1080 landscape (YouTube / launch film).
    Youtube,
    /// 1920x1080 landscape BT.709 calibrated for WeChat Moments / chat sharing.
    Wechat,
    /// 1920x1080 landscape BT.709 calibrated for WeCom (Enterprise WeChat) sharing.
    Wecom,
    /// 1080x1920 vertical 9:16 (Douyin).
    Douyin,
    /// 1080x1920 vertical 9:16 (TikTok).
    Tiktok,
    /// 1080x1920 vertical 9:16 (YouTube Shorts).
    Shorts,
    /// 1080x1920 vertical 9:16 (Xiaohongshu / RED).
    Xiaohongshu,
    /// 3840x2160 4K landscape (Bilibili / archival cinema).
    Bilibili4k,
    /// 1080x1080 square social feed.
    Square,
    /// 1280x720 PR & README walkthrough.
    Pr,
}

impl RenderPreset {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Youtube | Self::Wechat | Self::Wecom => (1920, 1080),
            Self::Douyin | Self::Tiktok | Self::Shorts | Self::Xiaohongshu => (1080, 1920),
            Self::Bilibili4k => (3840, 2160),
            Self::Square => (1080, 1080),
            Self::Pr => (1280, 720),
        }
    }

    pub fn is_vertical_social(self) -> bool {
        matches!(
            self,
            Self::Douyin | Self::Tiktok | Self::Shorts | Self::Xiaohongshu
        )
    }

    /// Optional platform-calibrated default LUT look for camera vlogs when `--look auto` is selected.
    /// Desktop / PR screen recordings keep `ColorPreset::None` to preserve exact UI colors.
    pub fn recommended_vlog_color_preset(self) -> ColorPreset {
        match self {
            Self::Wechat | Self::Wecom | Self::Xiaohongshu | Self::Douyin => {
                ColorPreset::MobileBrightFilm
            }
            Self::Youtube | Self::Bilibili4k | Self::Tiktok | Self::Shorts | Self::Square => {
                ColorPreset::NaturalCinema
            }
            Self::Pr => ColorPreset::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Render {
    /// Optional platform preset resolving width/height when explicit dimensions are omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<RenderPreset>,
    /// Positive even output width. Omit to use preset width or 1280.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 2, max = 16384))]
    pub width: Option<u32>,
    /// Positive even output height. Omit to size proportionally from width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 2, max = 16384))]
    pub height: Option<u32>,
    #[serde(default = "default_fps")]
    #[schemars(range(min = 1, max = 240))]
    pub fps: u32,
    /// Center the footage inside the canvas while preserving its proportions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fit: bool,
    /// Optional seamless loop crossfade at the end of a GIF or looping video (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 50, max = 3000))]
    pub loop_crossfade_ms: Option<u32>,
}

impl Default for Render {
    fn default() -> Self {
        Self {
            preset: None,
            width: Some(1280),
            height: Some(720),
            fps: DEFAULT_FPS,
            fit: true,
            loop_crossfade_ms: None,
        }
    }
}

impl Render {
    /// New edits follow the recorded window, rounding odd edges for 4:2:0 output.
    pub(crate) fn for_recording(width: u32, height: u32, fps: u32) -> Self {
        let even = |n: u32| n.saturating_add(n % 2);
        Self {
            width: Some(even(width)),
            height: Some(even(height)),
            fps,
            ..Self::default()
        }
    }

    pub fn effective_width(&self) -> u32 {
        self.width
            .or_else(|| self.preset.map(|p| p.dimensions().0))
            .unwrap_or(1280)
    }

    pub fn effective_height(&self) -> Option<u32> {
        self.height.or_else(|| {
            if self.width.is_none() {
                self.preset.map(|p| p.dimensions().1)
            } else {
                None
            }
        })
    }

    pub fn effective_fit(&self) -> bool {
        self.fit || (self.width.is_none() && self.preset.is_some())
    }
}

fn default_fps() -> u32 {
    DEFAULT_FPS
}

fn default_true() -> bool {
    true
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_transition_ms() -> u32 {
    350
}

fn default_auto_zoom() -> f64 {
    1.6
}

fn default_cluster_ms() -> i64 {
    1400
}

fn default_dwell_ms() -> i64 {
    1200
}

fn default_return_ms() -> i64 {
    500
}

fn default_deadzone_px() -> f64 {
    90.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorPreset {
    #[default]
    None,
    /// Bright airy film 3D LUT (+0.4 EV lift, highlight roll-off) calibrated for WeChat / WeCom / mobile OLED.
    MobileBrightFilm,
    /// Detail-preserving neutral film 3D LUT protecting whites and natural skin/foliage tones.
    NaturalCinema,
    /// Classic Kodak 2383-inspired cool shadows and warm amber highlights 3D LUT.
    AlpineKodak2383,
    /// Warm documentary golden-hour amber 3D LUT.
    GoldenAmber,
    /// High-contrast tactical graphic 3D LUT with deep slate shadows and punchy crimson/gold highs.
    ValorantGraphic,
    CinematicTealOrange,
    WarmSunset,
    FujiFilm,
    VividPop,
    MoodyDark,
    BwFilm,
}

fn is_default_lut_intensity(v: &f32) -> bool {
    (*v - 1.0).abs() < 1e-6
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColorGrade {
    #[serde(default)]
    pub preset: ColorPreset,
    /// Optional external Iridas `.cube` 3D LUT path (relative to screenplay or absolute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut_path: Option<String>,
    /// Declared input color space / transfer function of external `lut_path` LUTs.
    /// Omit to require sRGB; `linear_rec709` opts into sRGB->linear decoding before lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut_input_space: Option<crate::effects::lut3d::LutInputSpace>,
    /// Blend intensity for `lut_path` or 3D LUT presets in `0.0..=1.0` (default: 1.0).
    #[serde(
        default = "default_one_f32",
        skip_serializing_if = "is_default_lut_intensity"
    )]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub lut_intensity: f32,
    #[serde(default)]
    #[schemars(range(min = -1.0, max = 1.0))]
    pub exposure: f32,
    #[serde(default)]
    #[schemars(range(min = -1.0, max = 1.0))]
    pub contrast: f32,
    #[serde(default)]
    #[schemars(range(min = -1.0, max = 1.0))]
    pub saturation: f32,
    #[serde(default)]
    #[schemars(range(min = -1.0, max = 1.0))]
    pub temperature: f32,
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub vignette: f32,
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub grain: f32,
    /// Optional warm Kodak 5219-style highlight halation bloom in `0.0..=1.0`.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub halation: f32,
    /// Optional white-balance correction in `0.0..=1.0`. Neutral gray (0.5) leaves UI colors intact;
    /// values above 0.5 warm the highlights and cool the shadows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub white_balance: Option<f32>,
    /// Optional filmic highlight roll-off in `0.0..=1.0` applied after exposure.
    /// Zero is off; positive values compress highlights smoothly toward white without clipping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub highlight_rolloff: Option<f32>,
    /// Optional linear-light sRGB blend mode for graphic overlays.
    /// Omit to keep the existing sRGB over operator and preserve UI colors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_blend: Option<LayerBlendMode>,
    /// Optional ASC CDL (Slope / Offset / Power / Saturation) applied in linear light
    /// before the 3D LUT. Omit for identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdl: Option<crate::effects::lut3d::AscCdl>,
}

/// Opt-in overlay blend modes. Default is plain sRGB over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerBlendMode {
    #[default]
    Over,
    /// Linear-light additive screen, suitable for luminous overlays and mattes.
    LinearScreen,
    /// Linear-light multiply, suitable for shadow shading and vignette mattes.
    LinearMultiply,
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self {
            preset: ColorPreset::None,
            lut_path: None,
            lut_input_space: None,
            lut_intensity: 1.0,
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            vignette: 0.0,
            grain: 0.0,
            halation: 0.0,
            white_balance: None,
            highlight_rolloff: None,
            layer_blend: None,
            cdl: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    /// Center-fit with letterbox/pillarbox or backdrop framing.
    #[default]
    Contain,
    /// Aspect-preserving fill crop with zero black bars (ideal for 9:16 Douyin/TikTok or 16:9 YouTube).
    Cover,
    /// Soft-blurred full-bleed copy of the source behind crisp centered footage (classic Douyin/TikTok mixed-aspect vlog).
    BlurFill,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KenBurnsSpec {
    ZoomIn,
    ZoomOut,
    PanLeft,
    PanRight,
    Custom {
        start_zoom: f64,
        end_zoom: f64,
        start_center: [f64; 2],
        end_center: [f64; 2],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeedRamp {
    pub start_speed: f64,
    pub mid_speed: f64,
    pub end_speed: f64,
}

impl SpeedRamp {
    pub(crate) fn mean_speed(&self) -> f64 {
        (self.start_speed + 2.0 * self.mid_speed + self.end_speed) * 0.25
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    #[default]
    Crossfade,
    DipToBlack,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    WhipPan,
    ZoomThrough,
    /// Warm 35mm golden-amber light-leak flash bloom dissolve.
    FilmBurnLeak,
    /// Rhythmic RGB chromatic split + horizontal slice glitch cut.
    RgbGlitch,
    /// Sharp 22-degree diagonal slash wipe with bright accent edge.
    DiagonalSlash,
    WipeLeft,
    WipeRight,
    WipeUp,
    WipeDown,
    DiagonalWipe,
    IrisOpen,
    IrisClose,
    BarnDoors,
    Blinds,
    DipToWhite,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransitionSpec {
    #[serde(default)]
    pub kind: TransitionKind,
    #[serde(default = "default_transition_ms")]
    #[schemars(range(min = 50, max = 3000))]
    pub duration_ms: u32,
    /// Optional soft edge width for wipe/reveal transitions in 0..=0.25 of the canvas.
    /// Omit to use the kind's calibrated default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 0.25))]
    pub softness: Option<f32>,
    /// Optional motion-blur strength during slides and whip pans in 0..=1.
    /// Omit to use the kind's calibrated default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub motion_blur: Option<f32>,
    /// Opt in to cubic in/out easing for `ZoomThrough` (default false preserves the original curve).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cubic_zoom_easing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipTransition {
    /// Zero-based index of the clip after which this transition applies.
    pub after_clip: usize,
    #[serde(default)]
    pub kind: TransitionKind,
    #[serde(default = "default_transition_ms")]
    #[schemars(range(min = 50, max = 3000))]
    pub duration_ms: u32,
    /// Optional soft edge width for wipe/reveal transitions in 0..=0.25 of the canvas.
    /// Omit to use the kind's calibrated default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 0.25))]
    pub softness: Option<f32>,
    /// Optional motion-blur strength during slides and whip pans in 0..=1.
    /// Omit to use the kind's calibrated default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub motion_blur: Option<f32>,
    /// Equal-power audio crossfade duration across the cut in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 3000))]
    pub audio_crossfade_ms: Option<u32>,
    /// Opt in to cubic in/out easing for `ZoomThrough` (default false preserves the original curve).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cubic_zoom_easing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoCameraConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_auto_zoom")]
    #[schemars(range(min = 1.05, max = 6.0))]
    pub zoom: f64,
    #[serde(default = "default_cluster_ms")]
    #[schemars(range(min = 200, max = 10000))]
    pub cluster_ms: i64,
    #[serde(default = "default_dwell_ms")]
    #[schemars(range(min = 200, max = 10000))]
    pub dwell_ms: i64,
    #[serde(default = "default_return_ms")]
    #[schemars(range(min = 150, max = 5000))]
    pub return_ms: i64,
    #[serde(default = "default_deadzone_px")]
    #[schemars(range(min = 10.0, max = 1000.0))]
    pub deadzone_px: f64,
}

impl Default for AutoCameraConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            zoom: default_auto_zoom(),
            cluster_ms: default_cluster_ms(),
            dwell_ms: default_dwell_ms(),
            return_ms: default_return_ms(),
            deadzone_px: default_deadzone_px(),
        }
    }
}

impl AutoCameraConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1.05..=6.0).contains(&self.zoom) {
            bail!("edit.camera_auto.zoom must be in 1.05..=6");
        }
        if !(200..=10000).contains(&self.cluster_ms) {
            bail!("edit.camera_auto.cluster_ms must be in 200..=10000");
        }
        if !(200..=10000).contains(&self.dwell_ms) {
            bail!("edit.camera_auto.dwell_ms must be in 200..=10000");
        }
        if !(150..=5000).contains(&self.return_ms) {
            bail!("edit.camera_auto.return_ms must be in 150..=5000");
        }
        if !(10.0..=1000.0).contains(&self.deadzone_px) {
            bail!("edit.camera_auto.deadzone_px must be in 10..=1000");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CardSpec {
    /// Display supplied settings or measurements without inventing intermediate values.
    Readout {
        #[schemars(length(min = 1))]
        title: String,
        #[schemars(length(min = 1, max = 6))]
        rows: Vec<ReadoutRow>,
        #[serde(default)]
        position: WatermarkPosition,
    },
    TitleCard {
        #[schemars(length(min = 1))]
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eyebrow: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logo: Option<String>,
    },
    OutroCard {
        #[schemars(length(min = 1))]
        headline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cta: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logo: Option<String>,
    },
    LowerThird {
        #[schemars(length(min = 1))]
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
    },
    VlogStamp {
        #[schemars(length(min = 1))]
        location: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date: Option<String>,
        #[serde(default)]
        rec_badge: bool,
        #[serde(default)]
        position: WatermarkPosition,
    },
    CodeCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[schemars(length(min = 1))]
        code: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        highlight_lines: Vec<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reveal_ms: Option<u32>,
    },
    DiffCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[schemars(length(min = 1))]
        diff: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reveal_ms: Option<u32>,
    },
    /// Reusable animated label badge with restrained slide/fade reveal and accent indicator.
    AnimatedLabel {
        #[schemars(length(min = 1))]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eyebrow: Option<String>,
        #[serde(default)]
        position: WatermarkPosition,
    },
    /// Reusable geometric shape-reveal banner for key feature callouts or section transitions.
    ShapeReveal {
        #[schemars(length(min = 1))]
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default)]
        position: WatermarkPosition,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadoutRow {
    #[schemars(length(min = 1))]
    pub label: String,
    #[schemars(length(min = 1))]
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimedCard {
    #[schemars(range(min = 0))]
    pub start_ms: i64,
    #[schemars(range(min = 1))]
    pub end_ms: i64,
    pub card: CardSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerminalTheme {
    #[default]
    CatppuccinMocha,
    Dracula,
    OneDark,
    GithubDark,
    GithubLight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalStep {
    Type {
        text: String,
        #[serde(default)]
        cps: Option<u32>,
    },
    Output {
        text: String,
        #[serde(default)]
        delay_ms: u32,
    },
    Wait {
        ms: u32,
    },
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalInput {
    Cast {
        path: String,
    },
    Script {
        #[serde(default = "default_cols")]
        cols: u16,
        #[serde(default = "default_rows")]
        rows: u16,
        steps: Vec<TerminalStep>,
    },
}

fn default_cols() -> u16 {
    96
}

fn default_rows() -> u16 {
    26
}

fn default_term_font_size() -> f32 {
    18.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalSpec {
    pub input: TerminalInput,
    #[serde(default)]
    pub theme: TerminalTheme,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default = "default_term_font_size")]
    #[schemars(range(min = 10.0, max = 40.0))]
    pub font_size: f32,
    #[serde(default = "default_true")]
    pub chrome: bool,
    #[serde(default = "default_true")]
    pub cursor_blink: bool,
    /// Mask common tokens, email addresses and user home paths during rendering.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_redact: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redact_patterns: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompareMode {
    SideBySide,
    #[default]
    WipeSlider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompareSide {
    Source {
        source: String,
        /// Source start for playback, or the held frame when play is false.
        #[serde(default)]
        #[schemars(range(min = 0))]
        at_ms: i64,
        /// Advance at 1x with the comparison clock. Omit for a still frame.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        play: bool,
        /// Optional recording-space viewport, before fitting into the pane.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Crop>,
        #[serde(default)]
        fit_mode: FitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backdrop: Option<Backdrop>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<ColorGrade>,
    },
    Image {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SfxConfig {
    #[serde(default = "default_true")]
    pub clicks: bool,
    #[serde(default = "default_true")]
    pub keystrokes: bool,
    #[serde(default = "default_true")]
    pub transitions: bool,
    #[serde(default = "default_sfx_gain")]
    #[schemars(range(min = 0.0, max = 2.0))]
    pub gain: f32,
}

fn default_sfx_gain() -> f32 {
    0.45
}

fn default_bgm_gain() -> f32 {
    0.35
}

fn default_duck_db() -> f32 {
    -14.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BgmConfig {
    pub path: String,
    #[serde(default = "default_bgm_gain")]
    #[schemars(range(min = 0.0, max = 2.0))]
    pub gain: f32,
    #[serde(default = "default_duck_db")]
    #[schemars(range(min = -36.0, max = 0.0))]
    pub duck_db: f32,
    #[serde(default = "default_true")]
    pub loop_audio: bool,
    #[serde(default)]
    pub fade_in_ms: u32,
    #[serde(default)]
    pub fade_out_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct SoundConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sfx: Option<SfxConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bgm: Option<BgmConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiagramTheme {
    #[default]
    Midnight,
    Cosmos,
    Blueprint,
    Paper,
}

fn default_diagram_cosmos() -> DiagramTheme {
    DiagramTheme::Cosmos
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeShape {
    #[default]
    Rounded,
    Circle,
    Pill,
    Database,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum StatsLayout {
    #[default]
    Bars,
    Cards,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowNode {
    #[schemars(length(min = 1))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sublabel: Option<String>,
    #[schemars(range(min = 0.05, max = 0.95))]
    pub x: f64,
    #[schemars(range(min = 0.12, max = 0.90))]
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub shape: NodeShape,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowEdge {
    #[schemars(length(min = 1))]
    pub from: String,
    #[schemars(length(min = 1))]
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub bidirectional: bool,
    #[serde(default = "default_true")]
    pub animated_packet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequenceActor {
    #[schemars(length(min = 1))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sublabel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequenceMessage {
    #[schemars(length(min = 1))]
    pub from: String,
    #[schemars(length(min = 1))]
    pub to: String,
    #[schemars(length(min = 1))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub dashed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrbitBody {
    #[schemars(length(min = 1))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sublabel: Option<String>,
    #[schemars(range(min = 0.12, max = 0.96))]
    pub orbit_radius: f64,
    #[schemars(range(min = 4.0, max = 64.0))]
    pub size: f64,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default)]
    pub phase_deg: f64,
    #[schemars(length(min = 1))]
    pub color: String,
    #[serde(default)]
    pub ring: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatItem {
    #[schemars(length(min = 1))]
    pub label: String,
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineStep {
    #[schemars(length(min = 1))]
    pub badge: String,
    #[schemars(length(min = 1))]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiagramSpec {
    Flow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default)]
        theme: DiagramTheme,
        nodes: Vec<FlowNode>,
        edges: Vec<FlowEdge>,
    },
    Sequence {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default)]
        theme: DiagramTheme,
        actors: Vec<SequenceActor>,
        messages: Vec<SequenceMessage>,
    },
    Orbit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default = "default_diagram_cosmos")]
        theme: DiagramTheme,
        #[schemars(length(min = 1))]
        center_label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center_radius: Option<f64>,
        bodies: Vec<OrbitBody>,
    },
    Stats {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default)]
        theme: DiagramTheme,
        #[serde(default)]
        layout: StatsLayout,
        items: Vec<StatItem>,
    },
    Timeline {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default)]
        theme: DiagramTheme,
        steps: Vec<TimelineStep>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ParticleStyle {
    #[default]
    None,
    Dust,
    Stars,
    Embers,
    Snow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum KineticTextStyle {
    #[default]
    WordPop,
    SlideUp,
    GlitchSplit,
    TypeReveal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum HeadlinePosition {
    #[default]
    Center,
    LowerLeft,
    UpperLeft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KineticHeadline {
    #[schemars(length(min = 1))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kicker: Option<String>,
    #[serde(default)]
    pub position: HeadlinePosition,
    #[serde(default)]
    pub style: KineticTextStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

fn default_vibe_bpm() -> f32 {
    120.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct VibeMotion {
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub float_3d: f32,
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub beat_pulse: f32,
    #[serde(default = "default_vibe_bpm")]
    #[schemars(range(min = 40.0, max = 220.0))]
    pub bpm: f32,
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub light_leak: f32,
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub chromatic_aberration: f32,
    #[serde(default)]
    pub particles: ParticleStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinetic_title: Option<KineticHeadline>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scene {
    Clip {
        source: String,
        /// Source pixels to keep before fitting or animating this clip.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Crop>,
        /// Flat keyframes in full source pixels, timed from the start of this scene.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        camera: Vec<Camera>,
        #[schemars(range(min = 0))]
        start_ms: i64,
        #[schemars(range(min = 1))]
        end_ms: i64,
        #[serde(default = "default_speed")]
        speed: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed_ramp: Option<SpeedRamp>,
        #[serde(default)]
        fit_mode: FitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ken_burns: Option<KenBurnsSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<ColorGrade>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stylize: Option<StylizeConfig>,
        #[serde(default = "default_one_f32")]
        #[schemars(range(min = 0.0, max = 2.0))]
        audio_gain: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vibe: Option<VibeMotion>,
    },
    Image {
        path: String,
        #[schemars(range(min = 100))]
        duration_ms: i64,
        #[serde(default)]
        fit_mode: FitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ken_burns: Option<KenBurnsSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<ColorGrade>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stylize: Option<StylizeConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vibe: Option<VibeMotion>,
    },
    Card {
        #[schemars(range(min = 100))]
        duration_ms: i64,
        card: CardSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
    },
    Terminal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<i64>,
        terminal: TerminalSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
    },
    Compare {
        #[schemars(range(min = 100))]
        duration_ms: i64,
        before: CompareSide,
        after: CompareSide,
        #[serde(default)]
        mode: CompareMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sweep_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
    },
    Diagram {
        #[schemars(range(min = 100))]
        duration_ms: i64,
        diagram: DiagramSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition_in: Option<TransitionSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vibe: Option<VibeMotion>,
    },
}

impl Scene {
    pub fn voiceover(&self) -> Option<&str> {
        match self {
            Self::Clip { voiceover, .. }
            | Self::Image { voiceover, .. }
            | Self::Card { voiceover, .. }
            | Self::Terminal { voiceover, .. }
            | Self::Compare { voiceover, .. }
            | Self::Diagram { voiceover, .. } => {
                voiceover.as_deref().filter(|s| !s.trim().is_empty())
            }
        }
    }

    pub fn set_duration_ms(&mut self, dur_ms: i64) {
        let clamped = dur_ms.max(100);
        match self {
            Self::Image { duration_ms, .. }
            | Self::Card { duration_ms, .. }
            | Self::Compare { duration_ms, .. }
            | Self::Diagram { duration_ms, .. } => *duration_ms = clamped,
            Self::Terminal { duration_ms, .. } => *duration_ms = Some(clamped),
            Self::Clip {
                start_ms,
                end_ms,
                speed,
                speed_ramp,
                ..
            } => {
                // Slow down clip slightly if speech is slightly longer, or leave unchanged if invalid.
                let base_dur = (*end_ms - *start_ms) as f64;
                if base_dur > 10.0 && *speed > 0.0 {
                    let cur_ms = base_dur / *speed;
                    if (clamped as f64) > cur_ms {
                        *speed_ramp = None;
                        *speed = (base_dur / clamped as f64).clamp(0.25, 2.0);
                    }
                }
            }
        }
    }
}

pub fn load_screenplay(path: &Path) -> Result<Screenplay> {
    let raw = fs::read_to_string(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let screenplay: Screenplay =
        serde_path_to_error::deserialize(&mut de).map_err(|e| anyhow!("{e}"))?;
    de.end()?;
    Ok(screenplay)
}

/// Resolve output `(width, height)` from source/crop dimensions and `render` spec.
pub fn resolve_render_dimensions(
    region_w: u32,
    region_h: u32,
    render: &Render,
) -> Result<(u32, u32)> {
    let width = render.effective_width();
    if width == 0 || width % 2 != 0 || render.fps == 0 {
        bail!("Output dimensions must be positive and even and frame rate positive");
    }
    if width > MAX_DIMENSION || render.fps > MAX_FPS {
        bail!("Output exceeds supported rendering limits");
    }
    let proportional_h = proportional_even_height(width, region_w, region_h);
    let height = match render.effective_height() {
        None => proportional_h,
        Some(h) => {
            if h == 0 || h % 2 != 0 {
                bail!("Output dimensions must be positive and even and frame rate positive");
            }
            if h > MAX_DIMENSION {
                bail!("Output exceeds supported rendering limits");
            }
            // Check aspect ratio distortion (allow <= 1% or exact proportional even height).
            let src_ratio = region_w as f64 / region_h as f64;
            let dst_ratio = width as f64 / h as f64;
            let rel_diff = ((dst_ratio - src_ratio) / src_ratio).abs();
            if !render.effective_fit() && h != proportional_h && rel_diff > 0.01 {
                bail!(
                    "render: {}x{} would change the proportions of the {}x{} region. Use {}x{} or omit render.height",
                    width,
                    h,
                    region_w,
                    region_h,
                    width,
                    proportional_h
                );
            }
            h
        }
    };
    if height == 0 || height > MAX_DIMENSION || height % 2 != 0 {
        bail!("Output exceeds supported rendering limits");
    }
    Ok((width, height))
}

pub fn proportional_even_height(width: u32, region_w: u32, region_h: u32) -> u32 {
    let raw = (width as f64) * (region_h as f64) / (region_w as f64);
    let even = ((raw / 2.0).round() as u32) * 2;
    even.max(2)
}

pub fn parse_hex_color(s: &str) -> Result<[u8; 3]> {
    let hex = s
        .strip_prefix('#')
        .ok_or_else(|| anyhow!("Accent must use #RRGGBB"))?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Accent must use #RRGGBB");
    }
    let r = u8::from_str_radix(&hex[0..2], 16)?;
    let g = u8::from_str_radix(&hex[2..4], 16)?;
    let b = u8::from_str_radix(&hex[4..6], 16)?;
    Ok([r, g, b])
}

/// Produce the authoritative JSON Schema for `stagecut schema` (draft 2020-12).
pub fn screenplay_schema() -> serde_json::Value {
    let mut schema = serde_json::to_value(schema_for!(Screenplay))
        .expect("serializing Screenplay JSON schema must succeed");

    // Enrich with exact multipleOf, exclusiveMinimum, and checked example.
    if let Some(defs) = schema.get_mut("$defs").and_then(|v| v.as_object_mut()) {
        if let Some(render) = defs.get_mut("Render").and_then(|v| v.get_mut("properties")) {
            if let Some(w) = render.get_mut("width").and_then(|v| v.as_object_mut()) {
                w.insert("multipleOf".into(), serde_json::json!(2));
            }
            if let Some(h) = render.get_mut("height").and_then(|v| v.as_object_mut()) {
                h.insert("multipleOf".into(), serde_json::json!(2));
            }
        }
        if let Some(clip) = defs.get_mut("Clip").and_then(|v| v.get_mut("properties")) {
            if let Some(end) = clip.get_mut("end_ms").and_then(|v| v.as_object_mut()) {
                end.remove("minimum");
                end.insert("exclusiveMinimum".into(), serde_json::json!(0));
            }
            if let Some(speed) = clip.get_mut("speed").and_then(|v| v.as_object_mut()) {
                speed.insert("default".into(), serde_json::json!(1.0));
                speed.insert("exclusiveMinimum".into(), serde_json::json!(0));
            }
        }
        if let Some(style) = defs.get_mut("Style").and_then(|v| v.get_mut("properties")) {
            if let Some(cr) = style
                .get_mut("camera_response_ms")
                .and_then(|v| v.as_object_mut())
            {
                cr.insert("exclusiveMinimum".into(), serde_json::json!(0));
            }
            if let Some(cs) = style.get_mut("cursor_size").and_then(|v| v.as_object_mut()) {
                cs.insert("exclusiveMinimum".into(), serde_json::json!(0));
            }
        }
        if let Some(rect) = defs.get_mut("Rect").and_then(|v| v.get_mut("properties")) {
            for k in ["width", "height"] {
                if let Some(p) = rect.get_mut(k).and_then(|v| v.as_object_mut()) {
                    p.remove("minimum");
                    p.insert("exclusiveMinimum".into(), serde_json::json!(0));
                }
            }
        }
        for k in ["Caption", "Overlay", "Redaction", "Spotlight", "Magnifier"] {
            if let Some(obj) = defs.get_mut(k).and_then(|v| v.get_mut("properties")) {
                if let Some(end) = obj.get_mut("end_ms").and_then(|v| v.as_object_mut()) {
                    end.remove("minimum");
                    end.insert("exclusiveMinimum".into(), serde_json::json!(0));
                }
            }
        }
    }

    if let Some(obj) = schema.as_object_mut() {
        obj.insert(
            "examples".into(),
            serde_json::json!([checked_example_screenplay()]),
        );
    }

    schema
}

pub fn checked_example_screenplay() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "recording": {
            "path": "recording.webm",
            "platform": "macos",
            "dimensions": { "width": 960, "height": 540 },
            "events": [
                { "type": "move", "source_ms": 0, "position": { "x": 100, "y": 180 } },
                { "type": "shortcut", "source_ms": 800, "key": "K", "modifiers": ["CMD"] },
                { "type": "click", "source_ms": 1500, "position": { "x": 650, "y": 200 } },
                { "type": "double_click", "source_ms": 2500, "position": { "x": 180, "y": 220 } },
                { "type": "drag", "source_ms": 15500, "from": { "x": 180, "y": 300 }, "to": { "x": 650, "y": 320 } },
                { "type": "typing", "source_ms": 16000, "display": { "mode": "protected" } },
                { "type": "scroll", "source_ms": 16500, "position": { "x": 650, "y": 350 } }
            ]
        },
        "edit": {
            "clips": [
                { "start_ms": 0, "end_ms": 3000, "speed": 1.0 },
                { "start_ms": 3000, "end_ms": 15000, "speed": 6.0 },
                { "start_ms": 15000, "end_ms": 18000, "speed": 1.0 }
            ],
            "cover": { "at_ms": 2000 },
            "backdrop": {
                "source": { "kind": "desktop", "preset": "ocean" },
                "padding": 40, "radius": 16, "shadow": 0.4
            },
            "camera": [
                { "at_ms": 0, "center": { "x": 480.0, "y": 270.0 }, "zoom": 1 },
                { "at_ms": 1000, "center": { "x": 384.0, "y": 270.0 }, "zoom": 1.4 },
                { "at_ms": 3000, "center": { "x": 480.0, "y": 270.0 }, "zoom": 1 },
                { "at_ms": 8000, "center": { "x": 480.0, "y": 270.0 }, "zoom": 1 }
            ],
            "captions": [
                { "start_ms": 0, "end_ms": 3000, "text": "Curved cursor, clicks and camera" },
                { "start_ms": 5000, "end_ms": 8000, "text": "Drag and protected input" }
            ],
            "highlights": [
                { "start_ms": 800, "end_ms": 2700, "rect": { "x": 384.0, "y": 162.0, "width": 336.0, "height": 81.0 } }
            ],
            "spotlights": [
                { "start_ms": 800, "end_ms": 2700, "rect": { "x": 372.0, "y": 150.0, "width": 360.0, "height": 105.0 }, "dim": 0.4, "blur": 8 }
            ],
            "redactions": [
                { "start_ms": 0, "end_ms": 8000, "rect": { "x": 800.0, "y": 85.0, "width": 130.0, "height": 51.0 } }
            ],
            "style": { "accent": "#4a8fff" }
        },
        "render": { "width": 960, "height": 540, "fps": 24 }
    })
}

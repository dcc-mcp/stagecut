use std::fs;
use std::path::Path;

use anyhow::{anyhow, bail, Result};
use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};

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
    pub recording: Recording,
    pub edit: Edit,
    /// Omit for the 1280 × 720 sharing canvas at 30 fps.
    #[serde(default)]
    pub render: Render,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    /// Recording path, relative to the screenplay file or absolute.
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
    },
    DoubleClick {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
        #[serde(default = "default_button")]
        button: Button,
    },
    Scroll {
        #[schemars(range(min = 0))]
        source_ms: i64,
        position: Point,
    },
    Drag {
        #[schemars(range(min = 0))]
        source_ms: i64,
        from: Point,
        to: Point,
        #[serde(default = "default_button")]
        button: Button,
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
    pub fn source_ms(&self) -> i64 {
        match self {
            Event::Move { source_ms, .. }
            | Event::Click { source_ms, .. }
            | Event::DoubleClick { source_ms, .. }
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Optional crop rectangle in full recording pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
    /// Fit the recording into a desktop-style frame. Omit to keep the original layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Backdrop>,
    /// Ordered forward source intervals. Duration is derived from range / speed.
    #[schemars(length(min = 1))]
    pub clips: Vec<Clip>,
    /// Keep one source audio track across the edit. Omit for silent output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    /// Composed story frame used as the first encoded frame. Must be within story duration.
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
    /// Keep selected recording regions sharp while dimming or defocusing the surroundings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotlights: Vec<Spotlight>,
    /// Applied to the source before any filtering or camera moves. Use opaque masks for secrets.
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
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopPreset {
    #[default]
    Ocean,
    Dusk,
    Dawn,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cover {
    #[schemars(range(min = 0))]
    pub at_ms: i64,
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
    /// Source pixels. Blur sigma (default 12) or mosaic block size (default 16).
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
    /// Opaque, source-independent frosted panel.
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Style {
    #[serde(default)]
    pub cursor_style: CursorStyle,
    #[serde(default)]
    pub shortcut_style: ShortcutStyle,
    #[serde(default = "default_accent")]
    #[schemars(regex(pattern = "^#[0-9a-fA-F]{6}$"))]
    pub accent: String,
    /// Cursor scale relative to the built-in size.
    #[serde(default = "default_cursor_size")]
    pub cursor_size: f64,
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
    /// Caption pill anchor placement (`auto` avoids overlapping bottom spotlights/highlights, or `bottom`/`top`).
    #[serde(default, skip_serializing_if = "is_default_caption_position")]
    pub caption_position: CaptionPosition,
    /// Caption pill contrast polarity (`auto` adapts to underlying UI brightness, or `dark`/`light`).
    #[serde(default, skip_serializing_if = "is_default_caption_theme")]
    pub caption_theme: CaptionTheme,
    /// Caption font size multiplier relative to the canvas-adaptive baseline (0.6..=1.6, default: 1.0).
    #[serde(default = "default_caption_scale", skip_serializing_if = "is_default_caption_scale")]
    #[schemars(range(min = 0.6, max = 1.6))]
    pub caption_scale: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            cursor_style: CursorStyle::default(),
            shortcut_style: ShortcutStyle::default(),
            accent: default_accent(),
            cursor_size: default_cursor_size(),
            camera_response_ms: default_camera_response_ms(),
            reduced_motion: false,
            redaction_style: RedactionStyle::Frosted,
            chapter_bar_position: ChapterBarPosition::Top,
            caption_position: CaptionPosition::Auto,
            caption_theme: CaptionTheme::Auto,
            caption_scale: default_caption_scale(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Render {
    /// Positive even output width.
    #[schemars(range(min = 2, max = 16384))]
    pub width: u32,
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
}

impl Default for Render {
    fn default() -> Self {
        Self {
            width: 1280,
            height: Some(720),
            fps: DEFAULT_FPS,
            fit: true,
        }
    }
}

fn default_fps() -> u32 {
    DEFAULT_FPS
}

pub fn load_screenplay(path: &Path) -> Result<Screenplay> {
    let raw = fs::read_to_string(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let screenplay: Screenplay =
        serde_path_to_error::deserialize(&mut de).map_err(|e| anyhow!("{e}"))?;
    Ok(screenplay)
}

/// Resolve output `(width, height)` from source/crop dimensions and `render` spec.
pub fn resolve_render_dimensions(region_w: u32, region_h: u32, render: &Render) -> Result<(u32, u32)> {
    if render.width == 0 || render.width % 2 != 0 || render.fps == 0 {
        bail!("Output dimensions must be positive and even and frame rate positive");
    }
    if render.width > MAX_DIMENSION || render.fps > MAX_FPS {
        bail!("Output exceeds supported rendering limits");
    }
    let proportional_h = proportional_even_height(render.width, region_w, region_h);
    let height = match render.height {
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
            let dst_ratio = render.width as f64 / h as f64;
            let rel_diff = ((dst_ratio - src_ratio) / src_ratio).abs();
            if !render.fit && h != proportional_h && rel_diff > 0.01 {
                bail!(
                    "render: {}x{} would change the proportions of the {}x{} region. Use {}x{} or omit render.height",
                    render.width,
                    h,
                    region_w,
                    region_h,
                    render.width,
                    proportional_h
                );
            }
            h
        }
    };
    if height == 0 || height > MAX_DIMENSION || height % 2 != 0 {
        bail!("Output exceeds supported rendering limits");
    }
    Ok((render.width, height))
}

pub fn proportional_even_height(width: u32, region_w: u32, region_h: u32) -> u32 {
    let raw = (width as f64) * (region_h as f64) / (region_w as f64);
    let even = ((raw / 2.0).round() as u32) * 2;
    even.max(2)
}

pub fn parse_hex_color(s: &str) -> Result<[u8; 3]> {
    let hex = s.strip_prefix('#').ok_or_else(|| anyhow!("Accent must use #RRGGBB"))?;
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
        for k in ["Caption", "Overlay", "Redaction", "Spotlight"] {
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

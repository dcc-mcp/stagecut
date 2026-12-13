use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::backdrop::CompiledBackdrop;
use crate::graphics::GraphicLayer;
use crate::media::VideoInfo;
use crate::scaling::{fitted_region, Crop};
use crate::screenplay::{
    parse_hex_color, resolve_render_dimensions, Button, Camera, Caption, CaptionPosition,
    CaptionTheme, Chapter, ChapterBarPosition, Cover, CursorStyle, Event, Inset, Overlay,
    Platform, Point, Rect, Redaction, RedactionStyle, Screenplay, ShortcutStyle, Spotlight,
    TypingDisplay, Watermark, WatermarkPosition, MAX_ZOOM,
};

/// Dedicated non-overlapping strip height reserved for `edit.chapters` so the
/// segmented chapter bar never covers the application's UI or viewport.
pub fn chapter_bar_band_height(output_height: u32) -> u32 {
    let scale_ui = (output_height as f32 / 540.0).clamp(0.6, 2.0);
    let band = (29.0 * scale_ui).round() as u32;
    band.min(output_height / 5).max(22)
}

#[derive(Debug, Clone)]
pub struct ClipSegment {
    pub source_start_ms: i64,
    pub source_end_ms: i64,
    pub speed: f64,
    pub story_start_ms: f64,
    pub story_end_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FastForwardInterval {
    pub from_ms: f64,
    pub to_ms: f64,
    pub source_from_ms: i64,
    pub source_to_ms: i64,
    pub max_speed: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MappedPointerEvent {
    Move {
        at_ms: f64,
        source_ms: i64,
        position: Point,
    },
    Click {
        at_ms: f64,
        source_ms: i64,
        position: Point,
        button: Button,
    },
    DoubleClick {
        at_ms: f64,
        source_ms: i64,
        position: Point,
        button: Button,
    },
    Scroll {
        at_ms: f64,
        source_ms: i64,
        position: Point,
    },
    Drag {
        at_ms: f64,
        source_ms: i64,
        from: Point,
        to: Point,
        button: Button,
    },
}

impl MappedPointerEvent {
    pub fn at_ms(&self) -> f64 {
        match self {
            MappedPointerEvent::Move { at_ms, .. }
            | MappedPointerEvent::Click { at_ms, .. }
            | MappedPointerEvent::DoubleClick { at_ms, .. }
            | MappedPointerEvent::Scroll { at_ms, .. }
            | MappedPointerEvent::Drag { at_ms, .. } => *at_ms,
        }
    }

    pub fn position(&self) -> Point {
        match self {
            MappedPointerEvent::Move { position, .. }
            | MappedPointerEvent::Click { position, .. }
            | MappedPointerEvent::DoubleClick { position, .. }
            | MappedPointerEvent::Scroll { position, .. } => *position,
            MappedPointerEvent::Drag { to, .. } => *to,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MappedInputEvent {
    /// Preserve sub-millisecond clip positions while reporting rounded at_ms.
    #[serde(skip)]
    pub start_ms: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_ms: Option<f64>,
    pub action: String,
    pub at_ms: i64,
    pub label: String,
    pub source_ms: i64,
}

#[derive(Debug, Clone)]
pub struct CompiledCameraKeyframe {
    pub at_ms: i64,
    /// Normalized center in [0, 1] x [0, 1] relative to the active crop region.
    pub center_norm: [f64; 2],
    pub zoom: f64,
}

#[derive(Debug, Clone)]
pub struct CompiledWatermark {
    pub image: Option<image::RgbaImage>,
    pub text: Option<String>,
    pub position: WatermarkPosition,
    pub opacity: f64,
    pub height: u32,
    pub margin: u32,
}

#[derive(Debug, Clone)]
pub struct CompiledStory {
    pub(crate) graphics: Vec<GraphicLayer>,
    pub(crate) backdrop: Option<CompiledBackdrop>,
    pub watermark: Option<CompiledWatermark>,
    pub source_path: PathBuf,
    pub source_width: u32,
    pub source_height: u32,
    pub source_duration_ms: f64,
    pub crop: Crop,
    pub output_width: u32,
    pub output_height: u32,
    pub(crate) output_region: Crop,
    pub fps: u32,
    pub clips: Vec<ClipSegment>,
    pub story_duration_ms: f64,
    pub story_frames: usize,
    pub cover: Cover,
    pub audio_source_track: Option<usize>,
    pub audio_source_range_ms: Option<(i64, i64)>,
    pub camera: Vec<CompiledCameraKeyframe>,
    pub captions: Vec<Caption>,
    pub chapters: Vec<Chapter>,
    pub highlights: Vec<Overlay>,
    pub redactions: Vec<Redaction>,
    pub spotlights: Vec<Spotlight>,
    pub insets: Vec<Inset>,
    pub pointer_events: Vec<MappedPointerEvent>,
    pub input_events: Vec<MappedInputEvent>,
    pub fast_forward: Vec<FastForwardInterval>,
    pub accent_rgb: [u8; 3],
    pub cursor_size: f64,
    pub cursor_style: CursorStyle,
    pub shortcut_style: ShortcutStyle,
    pub camera_response_ms: f64,
    pub reduced_motion: bool,
    pub redaction_style: RedactionStyle,
    pub chapter_bar_position: ChapterBarPosition,
    pub caption_position: CaptionPosition,
    pub caption_theme: CaptionTheme,
    pub caption_scale: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidateReport {
    pub clips: usize,
    pub spotlights: usize,
    pub backdrop: bool,
    pub cover: Cover,
    pub dimensions: [u32; 2],
    pub duration_ms: f64,
    pub events: Vec<MappedPointerEvent>,
    pub fast_forward: Vec<FastForwardInterval>,
    pub input_events: Vec<MappedInputEvent>,
    pub redactions: usize,
    pub source: String,
}

impl CompiledStory {
    pub fn compile(
        screenplay: &Screenplay,
        screenplay_path: &Path,
        video_info: &VideoInfo,
    ) -> Result<Self> {
        if screenplay.version != 1 {
            bail!("version: expected 1");
        }

        let raw_source = Path::new(&screenplay.recording.path);
        let resolved = if raw_source.is_absolute() {
            raw_source.to_path_buf()
        } else {
            screenplay_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(raw_source)
        };
        let source_path = std::fs::canonicalize(&resolved).unwrap_or(resolved);

        let src_w = video_info.width;
        let src_h = video_info.height;
        let src_dur = video_info.duration_ms;

        if let Some(dims) = screenplay.recording.dimensions {
            if dims.width != src_w || dims.height != src_h {
                bail!("recording.dimensions: does not match video");
            }
        }

        // Crop validation
        let crop = match screenplay.edit.crop {
            None => Crop {
                x: 0,
                y: 0,
                width: src_w,
                height: src_h,
            },
            Some(c) => {
                if c.width == 0
                    || c.height == 0
                    || c.x.saturating_add(c.width) > src_w
                    || c.y.saturating_add(c.height) > src_h
                {
                    bail!("edit.crop must be nonempty and inside the recording");
                }
                c
            }
        };

        // Render dimensions — when `edit.chapters` is requested, reserve a dedicated
        // non-overlapping top or bottom strip so the chapter bar never covers the software UI.
        let mut render = screenplay.render;
        render.fit |= screenplay.edit.backdrop.is_some();
        let (output_width, output_height) =
            resolve_render_dimensions(crop.width, crop.height, &render)?;
        let has_chapters = !screenplay.edit.chapters.is_empty();
        let chapter_band_h = if has_chapters {
            chapter_bar_band_height(output_height)
        } else {
            0
        };
        if chapter_band_h >= output_height {
            bail!("Chapter strip leaves no room for the recording");
        }
        let avail_h = output_height - chapter_band_h;
        let y_offset = if has_chapters
            && screenplay.edit.style.chapter_bar_position == ChapterBarPosition::Top
        {
            chapter_band_h
        } else {
            0
        };
        let root = screenplay_path.parent().unwrap_or_else(|| Path::new("."));
        let backdrop = screenplay.edit.backdrop.as_ref()
            .map(|spec| CompiledBackdrop::compile(spec, root, output_width, output_height))
            .transpose()
            .context("edit.backdrop")?;
        let pad = backdrop.as_ref().map_or(0, |bg| bg.padding);
        if pad * 2 >= output_width.min(avail_h) {
            bail!("edit.backdrop.padding leaves no room for the recording");
        }
        let mut output_region = if render.fit || has_chapters {
            fitted_region(crop, output_width - 2 * pad, avail_h - 2 * pad)
        } else {
            Crop { x: 0, y: 0, width: output_width, height: avail_h }
        };
        output_region.x += pad;
        output_region.y += y_offset + pad;
        let fps = screenplay.render.fps;

        // Style validation
        let accent_rgb = parse_hex_color(&screenplay.edit.style.accent)?;
        let cursor_size = screenplay.edit.style.cursor_size;
        if !cursor_size.is_finite() || cursor_size <= 0.0 {
            bail!("style.cursor_size must be a finite positive number");
        }
        let camera_response_ms = screenplay.edit.style.camera_response_ms;
        if !camera_response_ms.is_finite() || camera_response_ms <= 0.0 {
            bail!("Invalid camera response");
        }
        let caption_scale = screenplay.edit.style.caption_scale;
        if !caption_scale.is_finite() || !(0.6..=1.6).contains(&caption_scale) {
            bail!("style.caption_scale must be in 0.6..=1.6");
        }

        // Clips validation & story timeline mapping
        if screenplay.edit.clips.is_empty() {
            bail!("Screenplay requires at least one clip");
        }
        let mut clips = Vec::with_capacity(screenplay.edit.clips.len());
        let mut story_cursor_ms = 0.0_f64;
        let mut prev_end_ms: Option<i64> = None;

        for (i, clip) in screenplay.edit.clips.iter().enumerate() {
            if clip.start_ms < 0
                || clip.end_ms <= clip.start_ms
                || !clip.speed.is_finite()
                || clip.speed <= 0.0
            {
                bail!("edit.clips[{i}]: invalid range or speed");
            }
            if let Some(prev_end) = prev_end_ms {
                if clip.start_ms < prev_end {
                    bail!("Clips must move forward without overlap");
                }
            }
            if clip.end_ms as f64 > src_dur + 1.0 {
                bail!("edit.clips[{i}] exceeds recording duration");
            }
            let seg_dur = (clip.end_ms - clip.start_ms) as f64 / clip.speed;
            if !seg_dur.is_finite() || seg_dur <= 0.0 {
                bail!("edit.clips[{i}]: duration is not representable");
            }
            let story_start = story_cursor_ms;
            let story_end = story_cursor_ms + seg_dur;
            if !story_end.is_finite() {
                bail!("Invalid total duration");
            }
            clips.push(ClipSegment {
                source_start_ms: clip.start_ms,
                source_end_ms: clip.end_ms,
                speed: clip.speed,
                story_start_ms: story_start,
                story_end_ms: story_end,
            });
            story_cursor_ms = story_end;
            prev_end_ms = Some(clip.end_ms);
        }

        let story_duration_ms = story_cursor_ms;
        if !story_duration_ms.is_finite() || story_duration_ms <= 0.0 {
            bail!("Invalid total duration");
        }
        let story_frames = ((story_duration_ms / 1000.0) * (fps as f64)).round() as usize;
        if story_frames == 0 {
            bail!("Screenplay must render at least one story frame");
        }

        // Cover validation
        if screenplay.edit.cover.at_ms < 0
            || (screenplay.edit.cover.at_ms as f64) > story_duration_ms
        {
            bail!("Thumbnail must stay within actual duration");
        }

        // Audio validation
        let (audio_source_track, audio_source_range_ms) = if let Some(audio) = screenplay.edit.audio
        {
            if audio.source_track >= video_info.audio_streams {
                bail!(
                    "edit.audio.source_track: recording has no audio track {} (zero-based)",
                    audio.source_track
                );
            }
            // Requires contiguous clips at speed 1.0
            let all_speed_one = clips.iter().all(|c| (c.speed - 1.0).abs() <= 1e-9);
            let contiguous = clips
                .windows(2)
                .all(|w| w[0].source_end_ms == w[1].source_start_ms);
            if !all_speed_one || !contiguous {
                bail!("edit.audio requires one continuous source interval at normal speed");
            }
            let start = clips.first().unwrap().source_start_ms;
            let end = clips.last().unwrap().source_end_ms;
            (Some(audio.source_track), Some((start, end)))
        } else {
            (None, None)
        };

        // Fast-forward intervals (merge contiguous clips with speed > 1.0)
        let mut fast_forward: Vec<FastForwardInterval> = Vec::new();
        for c in &clips {
            if c.speed > 1.0 {
                if let Some(last) = fast_forward.last_mut() {
                    if (last.to_ms - c.story_start_ms).abs() < 1e-6
                        && last.source_to_ms == c.source_start_ms
                    {
                        last.to_ms = c.story_end_ms;
                        last.source_to_ms = c.source_end_ms;
                        if c.speed > last.max_speed {
                            last.max_speed = c.speed;
                        }
                        continue;
                    }
                }
                fast_forward.push(FastForwardInterval {
                    from_ms: c.story_start_ms,
                    to_ms: c.story_end_ms,
                    source_from_ms: c.source_start_ms,
                    source_to_ms: c.source_end_ms,
                    max_speed: c.speed,
                });
            }
        }

        // Camera keyframes
        let camera = compile_camera(&screenplay.edit.camera, src_w, src_h, crop, story_duration_ms)?;

        // Captions
        for cap in &screenplay.edit.captions {
            if cap.text.trim().is_empty() {
                bail!("Caption text is empty");
            }
            if cap.start_ms < 0
                || cap.end_ms <= cap.start_ms
                || (cap.end_ms as f64) > story_duration_ms
            {
                bail!("Captions must stay within actual duration");
            }
        }

        // Chapters (ordered, non-overlapping story-time segments)
        let mut prev_ch_end: Option<i64> = None;
        for ch in &screenplay.edit.chapters {
            if ch.title.trim().is_empty() {
                bail!("Chapter title is empty");
            }
            if ch.start_ms < 0
                || ch.end_ms <= ch.start_ms
                || (ch.end_ms as f64) > story_duration_ms + 1.0
            {
                bail!("Chapters must stay within actual duration");
            }
            if let Some(prev_end) = prev_ch_end {
                if ch.start_ms < prev_end {
                    bail!("Chapters must be ordered without overlap");
                }
            }
            prev_ch_end = Some(ch.end_ms);
        }

        let validate_region = |start: i64, end: i64, rect: Rect, label: Option<&str>| {
            if start < 0 || end <= start || end as f64 > story_duration_ms {
                bail!("Invalid overlay range or region");
            }
            if label.is_some_and(|s| s.trim().is_empty()) {
                bail!("Overlay label must not be empty");
            }
            validate_rect(rect, src_w, src_h)
        };
        for hl in &screenplay.edit.highlights {
            validate_region(hl.start_ms, hl.end_ms, hl.rect, hl.label.as_deref())?;
        }
        for (i, red) in screenplay.edit.redactions.iter().enumerate() {
            validate_region(red.start_ms, red.end_ms, red.rect, red.label.as_deref())
                .with_context(|| format!("edit.redactions[{i}]"))?;
            red.style.unwrap_or(screenplay.edit.style.redaction_style)
                .validate_strength(red.strength)
                .with_context(|| format!("edit.redactions[{i}]"))?;
        }
        for (i, spot) in screenplay.edit.spotlights.iter().enumerate() {
            validate_region(spot.start_ms, spot.end_ms, spot.rect, None)
                .with_context(|| format!("edit.spotlights[{i}]"))?;
            if !(0.0..=1.0).contains(&spot.dim)
                || !(0.0..=64.0).contains(&spot.blur)
                || !(0.0..=256.0).contains(&spot.feather)
                || !(0.0..=1.0).contains(&spot.vignette)
                || (spot.dim == 0.0 && spot.blur == 0.0 && spot.vignette == 0.0)
            {
                bail!("edit.spotlights[{i}] needs dim and vignette in 0..=1, blur in 0..=64, feather in 0..=256 and a visible effect");
            }
        }

        // Events validation & mapping
        let mut pointer_events = Vec::new();
        let mut input_events = Vec::new();
        let mut prev_event_ms: Option<i64> = None;

        for ev in &screenplay.recording.events {
            let ms = ev.source_ms();
            if ms < 0 || (ms as f64) > src_dur + 1.0 {
                bail!("recording.events: times must be ordered and inside recording");
            }
            if let Some(prev) = prev_event_ms {
                if ms < prev {
                    bail!("recording.events: times must be ordered and inside recording");
                }
            }
            prev_event_ms = Some(ms);

            match ev {
                Event::Move { position, .. } => {
                    validate_point(*position, src_w, src_h)?;
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        pointer_events.push(MappedPointerEvent::Move {
                            at_ms,
                            source_ms: ms,
                            position: *position,
                        });
                    }
                }
                Event::Click {
                    position, button, ..
                } => {
                    validate_point(*position, src_w, src_h)?;
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        pointer_events.push(MappedPointerEvent::Click {
                            at_ms,
                            source_ms: ms,
                            position: *position,
                            button: *button,
                        });
                    }
                }
                Event::DoubleClick {
                    position, button, ..
                } => {
                    validate_point(*position, src_w, src_h)?;
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        pointer_events.push(MappedPointerEvent::DoubleClick {
                            at_ms,
                            source_ms: ms,
                            position: *position,
                            button: *button,
                        });
                    }
                }
                Event::Scroll { position, .. } => {
                    validate_point(*position, src_w, src_h)?;
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        pointer_events.push(MappedPointerEvent::Scroll {
                            at_ms,
                            source_ms: ms,
                            position: *position,
                        });
                    }
                }
                Event::Drag {
                    from, to, button, ..
                } => {
                    validate_point(*from, src_w, src_h)?;
                    validate_point(*to, src_w, src_h)?;
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        pointer_events.push(MappedPointerEvent::Drag {
                            at_ms,
                            source_ms: ms,
                            from: *from,
                            to: *to,
                            button: *button,
                        });
                    }
                }
                Event::Shortcut { key, modifiers, duration_ms, .. } => {
                    if key.trim().is_empty() {
                        bail!("Shortcut key is empty");
                    }
                    if modifiers.iter().any(|m| m.trim().is_empty()) {
                        bail!("Empty key or modifier");
                    }
                    let platform = screenplay.recording.platform.ok_or_else(|| {
                        anyhow::anyhow!("Recorded press_key requires an authentic source platform")
                    })?;
                    let keys = shortcut_keys(platform, modifiers, key);
                    let label = join_keys(platform, &keys);
                    if *duration_ms == Some(0) {
                        bail!("Shortcut duration_ms must be positive");
                    }
                    let mut press = |source_ms, start_ms: f64, release_ms| {
                        input_events.push(MappedInputEvent {
                            keys: keys.clone(),
                            start_ms,
                            release_ms,
                            action: "press_key".to_string(),
                            at_ms: start_ms.round() as i64,
                            label: label.clone(),
                            source_ms,
                        });
                    };
                    if let Some(duration) = duration_ms {
                        // Split held intervals at cuts. A tap can also land on the final endpoint.
                        for clip in &clips {
                            let start = ms.max(clip.source_start_ms);
                            let end = ms.saturating_add(i64::from(*duration)).min(clip.source_end_ms);
                            if start < end {
                                let map = |t| clip.story_start_ms + (t - clip.source_start_ms) as f64 / clip.speed;
                                press(start, map(start), Some(map(end)));
                            }
                        }
                    } else if let Some(at) = map_source_to_story(&clips, ms) {
                        press(ms, at, None);
                    }
                }
                Event::Typing { display, .. } => {
                    let label = match display {
                        TypingDisplay::Protected => "Protected input".to_string(),
                        TypingDisplay::Count { characters } => {
                            if *characters == 0 {
                                bail!("Typing count must be positive");
                            }
                            if *characters == 1 {
                                "Typing 1 character".to_string()
                            } else {
                                format!("Typing {characters} characters")
                            }
                        }
                        TypingDisplay::Text { text } => {
                            if text.trim().is_empty() {
                                bail!("Typing text is empty");
                            }
                            text.clone()
                        }
                    };
                    if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        input_events.push(MappedInputEvent {
                            keys: Vec::new(),
                            start_ms: at_ms,
                            release_ms: None,
                            action: "type_text".to_string(),
                            at_ms: at_ms.round() as i64,
                            label,
                            source_ms: ms,
                        });
                    }
                }
            }
        }

        input_events.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        if pointer_events.is_empty() && screenplay.edit.spotlights.iter().any(|s| s.follow_cursor) {
            bail!("edit.spotlights: follow_cursor requires a pointer event in the edited clips");
        }
        let graphics = screenplay
            .edit
            .graphics
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                GraphicLayer::compile(spec, root, output_width, output_height, story_duration_ms)
                    .with_context(|| format!("edit.graphics[{i}]"))
            })
            .collect::<Result<Vec<_>>>()?;

        let watermark = match &screenplay.edit.watermark {
            Some(wm) => Some(compile_watermark(wm, root).context("edit.watermark")?),
            None => None,
        };

        for (i, inset) in screenplay.edit.insets.iter().enumerate() {
            if inset.start_ms < 0
                || inset.end_ms <= inset.start_ms
                || inset.end_ms as f64 > story_duration_ms + 1.0
            {
                bail!("edit.insets[{i}]: invalid time range");
            }
            if !inset.width_ratio.is_finite() || !(0.15..=0.50).contains(&inset.width_ratio) {
                bail!("edit.insets[{i}].width_ratio must be in 0.15..=0.50");
            }
            let r = inset.source_rect;
            if !r.x.is_finite()
                || !r.y.is_finite()
                || !r.width.is_finite()
                || !r.height.is_finite()
                || r.x < 0.0
                || r.y < 0.0
                || r.width <= 0.0
                || r.height <= 0.0
                || r.x + r.width > src_w as f64 + 0.5
                || r.y + r.height > src_h as f64 + 0.5
            {
                bail!("edit.insets[{i}].source_rect must fit inside the recording");
            }
        }

        Ok(Self {
            graphics,
            backdrop,
            watermark,
            source_path,
            source_width: src_w,
            source_height: src_h,
            source_duration_ms: src_dur,
            crop,
            output_width,
            output_height,
            output_region,
            fps,
            clips,
            story_duration_ms,
            story_frames,
            cover: screenplay.edit.cover,
            audio_source_track,
            audio_source_range_ms,
            camera,
            captions: screenplay.edit.captions.clone(),
            chapters: screenplay.edit.chapters.clone(),
            highlights: screenplay.edit.highlights.clone(),
            redactions: screenplay.edit.redactions.clone(),
            spotlights: screenplay.edit.spotlights.clone(),
            insets: screenplay.edit.insets.clone(),
            pointer_events,
            input_events,
            fast_forward,
            accent_rgb,
            cursor_size,
            cursor_style: screenplay.edit.style.cursor_style,
            shortcut_style: screenplay.edit.style.shortcut_style,
            camera_response_ms,
            reduced_motion: screenplay.edit.style.reduced_motion,
            redaction_style: screenplay.edit.style.redaction_style,
            chapter_bar_position: screenplay.edit.style.chapter_bar_position,
            caption_position: screenplay.edit.style.caption_position,
            caption_theme: screenplay.edit.style.caption_theme,
            caption_scale,
        })
    }

    pub fn validate_report(&self) -> ValidateReport {
        ValidateReport {
            clips: self.clips.len(),
            spotlights: self.spotlights.len(),
            backdrop: self.backdrop.is_some(),
            cover: self.cover,
            dimensions: [self.output_width, self.output_height],
            duration_ms: self.story_duration_ms,
            events: self.pointer_events.clone(),
            fast_forward: self.fast_forward.clone(),
            input_events: self.input_events.clone(),
            redactions: self.redactions.len(),
            source: self.source_path.to_string_lossy().into_owned(),
        }
    }

    /// Map a story timestamp (in ms) back to the source video timestamp (in ms).
    pub fn story_to_source_ms(&self, story_ms: f64) -> f64 {
        let t = story_ms.clamp(0.0, self.story_duration_ms);
        for c in &self.clips {
            if t < c.story_end_ms {
                let local = (t - c.story_start_ms).max(0.0);
                let src = c.source_start_ms as f64 + local * c.speed;
                return src.min(c.source_end_ms as f64);
            }
        }
        self.clips
            .last()
            .map(|c| c.source_end_ms as f64)
            .unwrap_or(0.0)
    }

    /// Find the active fast-forward interval at `story_ms`, if any.
    pub fn active_fast_forward(&self, story_ms: f64) -> Option<&FastForwardInterval> {
        self.fast_forward
            .iter()
            .find(|ff| story_ms >= ff.from_ms && story_ms < ff.to_ms)
    }
}

fn validate_point(p: Point, w: u32, h: u32) -> Result<()> {
    if !p.x.is_finite() || !p.y.is_finite() || p.x < 0.0 || p.y < 0.0 || p.x > w as f64 || p.y > h as f64 {
        bail!("Event or camera position is outside recording");
    }
    Ok(())
}

pub fn validate_rect(r: Rect, w: u32, h: u32) -> Result<()> {
    if !r.x.is_finite()
        || !r.y.is_finite()
        || !r.width.is_finite()
        || !r.height.is_finite()
        || r.width <= 0.0
        || r.height <= 0.0
    {
        bail!("Invalid rectangle size");
    }
    if r.x < 0.0 || r.y < 0.0 || r.x + r.width > w as f64 || r.y + r.height > h as f64 {
        bail!("Invalid overlay range or region");
    }
    Ok(())
}

fn compile_camera(
    keyframes: &[Camera],
    src_w: u32,
    src_h: u32,
    crop: Crop,
    story_dur: f64,
) -> Result<Vec<CompiledCameraKeyframe>> {
    if keyframes.is_empty() {
        return Ok(vec![CompiledCameraKeyframe {
            at_ms: 0,
            center_norm: [0.5, 0.5],
            zoom: 1.0,
        }]);
    }
    if keyframes[0].at_ms != 0 {
        bail!("Camera requires keyframes starting at zero");
    }
    let mut prev_t: Option<i64> = None;
    let mut out = Vec::with_capacity(keyframes.len());
    for kf in keyframes {
        if kf.at_ms < 0 || (kf.at_ms as f64) > story_dur {
            bail!("Camera keyframe outside story");
        }
        if let Some(pt) = prev_t {
            if kf.at_ms < pt {
                bail!("Unsorted camera keyframes");
            }
        }
        prev_t = Some(kf.at_ms);

        if !kf.zoom.is_finite() || kf.zoom < 1.0 || kf.zoom > MAX_ZOOM {
            bail!("Invalid camera scale");
        }
        validate_point(kf.center, src_w, src_h)?;
        let cx = (kf.center.x - crop.x as f64) / crop.width as f64;
        let cy = (kf.center.y - crop.y as f64) / crop.height as f64;
        if cx < 0.0 || cx > 1.0 || cy < 0.0 || cy > 1.0 {
            bail!("Camera center must be inside display");
        }
        out.push(CompiledCameraKeyframe {
            at_ms: kf.at_ms,
            center_norm: [cx, cy],
            zoom: kf.zoom,
        });
    }
    Ok(out)
}

fn map_source_to_story(clips: &[ClipSegment], source_ms: i64) -> Option<f64> {
    for (idx, c) in clips.iter().enumerate() {
        let is_last = idx + 1 == clips.len();
        if source_ms >= c.source_start_ms
            && (source_ms < c.source_end_ms || (is_last && source_ms == c.source_end_ms))
        {
            return Some(c.story_start_ms + (source_ms - c.source_start_ms) as f64 / c.speed);
        }
    }
    None
}

pub fn format_shortcut(platform: Platform, modifiers: &[String], key: &str) -> String {
    join_keys(platform, &shortcut_keys(platform, modifiers, key))
}

fn shortcut_keys(platform: Platform, modifiers: &[String], key: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::with_capacity(modifiers.len() + 1);
    for m in modifiers {
        parts.push(normalize_modifier(platform, m));
    }
    parts.push(normalize_key(key));
    parts
}

fn join_keys(platform: Platform, parts: &[String]) -> String {
    let sep = match platform {
        Platform::Macos => " ",
        Platform::Windows | Platform::Linux => " + ",
    };
    parts.join(sep)
}

fn normalize_modifier(platform: Platform, raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    match platform {
        Platform::Macos => match upper.as_str() {
            "CMD" | "COMMAND" | "META" | "SUPER" => "⌘".to_string(),
            "CTRL" | "CONTROL" => "⌃".to_string(),
            "ALT" | "OPTION" => "⌥".to_string(),
            "SHIFT" => "⇧".to_string(),
            _ => raw.trim().to_string(),
        },
        Platform::Windows | Platform::Linux => match upper.as_str() {
            "CMD" | "COMMAND" | "META" | "SUPER" => "Super".to_string(),
            "CTRL" | "CONTROL" => "Ctrl".to_string(),
            "ALT" | "OPTION" => "Alt".to_string(),
            "SHIFT" => "Shift".to_string(),
            _ => raw.trim().to_string(),
        },
    }
}

fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "enter" | "return" => "↵".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "Del".to_string(),
        "escape" | "esc" => "Esc".to_string(),
        "arrowup" | "up" => "↑".to_string(),
        "arrowdown" | "down" => "↓".to_string(),
        "arrowleft" | "left" => "←".to_string(),
        "arrowright" | "right" => "→".to_string(),
        _ => trimmed.to_string(),
    }
}

fn compile_watermark(wm: &Watermark, root: &Path) -> Result<CompiledWatermark> {
    if !wm.opacity.is_finite() || !(0.05..=1.0).contains(&wm.opacity) {
        bail!("opacity must be in 0.05..=1.0");
    }
    if !(12..=240).contains(&wm.height) {
        bail!("height must be in 12..=240");
    }
    if wm.margin > 200 {
        bail!("margin must be <= 200");
    }
    let text = wm
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let image = match wm.image.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw_path) => {
            let p = Path::new(raw_path);
            let resolved = if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            };
            let img = image::open(&resolved)
                .with_context(|| format!("failed to load watermark image '{}'", resolved.display()))?
                .into_rgba8();
            if img.width() == 0 || img.height() == 0 {
                bail!("watermark image has zero dimensions");
            }
            Some(img)
        }
        None => None,
    };
    if image.is_none() && text.is_none() {
        bail!("watermark requires at least one of 'image' or non-empty 'text'");
    }
    Ok(CompiledWatermark {
        image,
        text,
        position: wm.position,
        opacity: wm.opacity,
        height: wm.height,
        margin: wm.margin,
    })
}

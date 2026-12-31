mod gestures;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::backdrop::CompiledBackdrop;
use crate::effects::lut3d::cached_file_lut;
use crate::effects::stylize::StylizeConfig;
use crate::graphics::GraphicLayer;
use crate::media::{inspect_video, VideoInfo};
use crate::scaling::{fitted_region, Crop};
use crate::screenplay::{
    parse_hex_color, resolve_render_dimensions, Button, Camera, Caption, CaptionAnimation,
    CaptionPosition, CaptionStyle, CaptionTheme, CardSpec, Chapter, ChapterBarPosition,
    ClipTransition, ColorGrade, FontPairing, ResolvedThemeReceipt,
    CompareMode, CompareSide, Cover, CursorStyle, DiagramSpec, Event, FitMode, Inset, KenBurnsSpec,
    LayerBlendMode, Magnifier, Overlay, Platform, Point, Rect, Redaction, RedactionStyle,
    RenderPreset, Scene, Screenplay, ShortcutStyle, SoundConfig, SpeedRamp, Spotlight, TimedCard,
    TransitionSpec, TypingDisplay, VibeMotion, Watermark, WatermarkPosition, MAX_ZOOM,
};
use crate::terminal::TerminalRenderer;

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
        second_at_ms: f64,
        second_position: Point,
    },
    Hold {
        at_ms: f64,
        source_ms: i64,
        position: Point,
        button: Button,
        release_ms: f64,
    },
    Scroll {
        at_ms: f64,
        source_ms: i64,
        position: Point,
        delta_x: i32,
        delta_y: i32,
    },
    Drag {
        at_ms: f64,
        source_ms: i64,
        /// First retained instant of the native drag, in story time.
        #[serde(skip)]
        press_ms: Option<f64>,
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
            | MappedPointerEvent::Hold { at_ms, .. }
            | MappedPointerEvent::Scroll { at_ms, .. }
            | MappedPointerEvent::Drag { at_ms, .. } => *at_ms,
        }
    }

    pub fn position(&self) -> Point {
        match self {
            MappedPointerEvent::Move { position, .. }
            | MappedPointerEvent::Click { position, .. }
            | MappedPointerEvent::DoubleClick { position, .. }
            | MappedPointerEvent::Hold { position, .. }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_at_ms: Option<f64>,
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
    pub tilt_x: f64,
    pub tilt_y: f64,
    pub perspective: f64,
}

#[derive(Debug, Clone)]
pub struct CompiledSource {
    pub path: PathBuf,
    pub info: VideoInfo,
}

#[derive(Debug, Clone)]
pub(crate) enum CompiledCompareSide {
    Source {
        source_path: PathBuf,
        at_ms: i64,
        play: bool,
        crop: Option<Crop>,
        fit_mode: FitMode,
        label: String,
        backdrop: Option<CompiledBackdrop>,
        color: Option<ColorGrade>,
    },
    Image {
        path: PathBuf,
        label: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum CompiledSceneKind {
    Clip {
        source_key: String,
        source_path: PathBuf,
        crop: Option<Crop>,
        camera: Vec<CompiledCameraKeyframe>,
        source_start_ms: i64,
        source_end_ms: i64,
        speed: f64,
        speed_ramp: Option<SpeedRamp>,
        fit_mode: FitMode,
        ken_burns: Option<KenBurnsSpec>,
        color: Option<ColorGrade>,
        stylize: Option<StylizeConfig>,
        audio_gain: f32,
        audio_streams: usize,
        vibe: Option<VibeMotion>,
    },
    Image {
        path: PathBuf,
        fit_mode: FitMode,
        ken_burns: Option<KenBurnsSpec>,
        color: Option<ColorGrade>,
        stylize: Option<StylizeConfig>,
        vibe: Option<VibeMotion>,
    },
    Card {
        card: CardSpec,
    },
    Terminal {
        renderer: TerminalRenderer,
    },
    Compare {
        before: CompiledCompareSide,
        after: CompiledCompareSide,
        mode: CompareMode,
        sweep_ms: Option<i64>,
    },
    Diagram {
        diagram: DiagramSpec,
        vibe: Option<VibeMotion>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct CompiledScene {
    pub story_start_ms: f64,
    pub story_end_ms: f64,
    pub transition_in: Option<TransitionSpec>,
    pub kind: CompiledSceneKind,
}

/// Centered equal-power audio overlap across a clip or scene boundary.
/// The outgoing clip's tail and the incoming clip's head are decoded over the
/// same `[center - duration/2, center + duration/2]` window and mixed with
/// `cos(theta)` / `sin(theta)` weights (`cos² + sin² = 1`). This is an actual
/// two-track overlap rather than a gain envelope on non-overlapping segments.
#[derive(Debug, Clone)]
pub struct AudioCrossfade {
    pub center_ms: f64,
    pub duration_ms: f64,
    pub outgoing_idx: usize,
    pub incoming_idx: usize,
    /// Source file for the outgoing tail (single-source v1 uses the same path).
    pub outgoing_path: std::path::PathBuf,
    pub outgoing_audio_track: usize,
    /// In source-time coordinates, the time corresponding to `center_ms` on the outgoing clip.
    pub outgoing_source_center_ms: i64,
    /// Selected source bounds for the outgoing clip, in source-time ms.
    pub outgoing_trim_ms: (i64, i64),
    pub outgoing_gain: f32,
    /// Source file and track for the incoming head.
    pub incoming_path: std::path::PathBuf,
    pub incoming_audio_track: usize,
    /// In source-time coordinates, the time corresponding to `center_ms` on the incoming clip.
    pub incoming_source_center_ms: i64,
    /// Selected source bounds for the incoming clip, in source-time ms.
    pub incoming_trim_ms: (i64, i64),
    pub incoming_gain: f32,
}

impl AudioCrossfade {
    /// Decode the overlapping outgoing tail and incoming head as stereo 48 kHz PCM,
    /// length `duration_ms`, scaled by each clip's audio gain. Only audio inside
    /// each clip's selected trim is audible; excluded handles stay silent. Mono sources
    /// are duplicated to both channels; a negative start time is padded with silence
    /// so the boundary stays aligned.
    pub(crate) fn overlapping_pcm(
        &self,
        sample_per_ms: f64,
        window: &crate::media::audio::AudioWindow,
    ) -> Option<(Vec<f32>, Vec<f32>)> {
        let len = (self.duration_ms * sample_per_ms).round().max(1.0) as i64;
        let half_samples = (self.duration_ms * 0.5 * sample_per_ms).round() as i64;
        let decode = |path: &Path,
                      track: usize,
                      center: i64,
                      trim: (i64, i64),
                      gain: f32,
                      bounds: (i64, i64)|
         -> Option<Vec<f32>> {
            let center_sample = (center as f64 * sample_per_ms).round() as i64;
            let window_start = center_sample - half_samples;
            let window_end = center_sample + half_samples;
            // Clip to both the story's selected audio range and the clip's own trims.
            let clip_low = (trim.0 as f64 * sample_per_ms).round() as i64;
            let clip_high = (trim.1 as f64 * sample_per_ms).round() as i64;
            let read_low = window_start.max(bounds.0).max(clip_low);
            let read_high = window_end.min(bounds.1).min(clip_high);
            let read_len = (read_high - read_low).max(0);
            let pad = (read_low - window_start).max(0);
            let (pcm, ch) = crate::media::audio::extract_filtered_audio_f32(
                path,
                track,
                (read_low as f64 / sample_per_ms).round() as i64,
                (read_high as f64 / sample_per_ms).round() as i64,
                read_len,
            )
            .ok()?;
            let ch = ch.max(1) as usize;
            let frames = (read_len as usize).min(pcm.len() / ch);
            let mut stereo = vec![0.0_f32; (len as usize) * 2];
            for f in 0..frames {
                let dst = (pad + f as i64) as usize;
                if dst >= len as usize {
                    break;
                }
                let l = pcm[f * ch] * gain;
                let r = if ch >= 2 { pcm[f * ch + 1] * gain } else { l };
                stereo[dst * 2] = l;
                stereo[dst * 2 + 1] = r;
            }
            Some(stereo)
        };
        let bounds = (window.audio_start_s, window.audio_end_s);
        let out = decode(
            &self.outgoing_path,
            self.outgoing_audio_track,
            self.outgoing_source_center_ms,
            self.outgoing_trim_ms,
            self.outgoing_gain,
            bounds,
        )?;
        let inc = decode(
            &self.incoming_path,
            self.incoming_audio_track,
            self.incoming_source_center_ms,
            self.incoming_trim_ms,
            self.incoming_gain,
            bounds,
        )?;
        Some((out, inc))
    }
}

#[derive(Debug, Clone)]
pub(crate) enum AudioSceneSource {
    Clip {
        source_path: PathBuf,
        audio_track: usize,
        source_start_ms: i64,
        source_end_ms: i64,
        audio_gain: f32,
        audio_streams: usize,
    },
    None,
}

impl CompiledScene {
    /// Resolve the audio source for this scene, if it is a normal-speed clip with audio.
    pub(crate) fn audio_source(&self) -> AudioSceneSource {
        match &self.kind {
            CompiledSceneKind::Clip {
                source_path,
                source_start_ms,
                source_end_ms,
                speed,
                speed_ramp,
                audio_gain,
                audio_streams,
                ..
            } if *audio_streams > 0
                && *audio_gain > 1e-4
                && speed_ramp.is_none()
                && (*speed - 1.0).abs() <= 1e-3 =>
            {
                AudioSceneSource::Clip {
                    source_path: source_path.clone(),
                    audio_track: 0,
                    source_start_ms: *source_start_ms,
                    source_end_ms: *source_end_ms,
                    audio_gain: *audio_gain,
                    audio_streams: *audio_streams,
                }
            }
            _ => AudioSceneSource::None,
        }
    }
}

/// Derive an overlapping audio crossfade for the boundary after `after_clip`.
pub(crate) fn build_audio_crossfade(
    after_clip: usize,
    center_ms: f64,
    duration_ms: f64,
    outgoing: AudioSceneSource,
    incoming: AudioSceneSource,
) -> Option<AudioCrossfade> {
    match (outgoing, incoming) {
        (
            AudioSceneSource::Clip {
                source_path: out_path,
                audio_track: out_track,
                source_start_ms: out_start,
                source_end_ms: out_end,
                audio_gain: out_gain,
                ..
            },
            AudioSceneSource::Clip {
                source_path: in_path,
                audio_track: in_track,
                source_start_ms: in_start,
                source_end_ms: in_end,
                audio_gain: in_gain,
                ..
            },
        ) => Some(AudioCrossfade {
            center_ms,
            duration_ms,
            outgoing_idx: after_clip,
            incoming_idx: after_clip + 1,
            outgoing_path: out_path,
            outgoing_audio_track: out_track,
            outgoing_source_center_ms: out_end,
            outgoing_trim_ms: (out_start, out_end),
            outgoing_gain: out_gain,
            incoming_path: in_path,
            incoming_audio_track: in_track,
            incoming_source_center_ms: in_start,
            incoming_trim_ms: (in_start, in_end),
            incoming_gain: in_gain,
        }),
        _ => None,
    }
}

/// Shift a crossfade's source-time decode centers by a bounded story-time offset.
///
/// When a crossfade window is clipped to the adjacent scenes/clips, its midpoint moves
/// from `boundary` to `cf.center_ms`. Both source centers must move by the same signed
/// story-time delta so the decoded tails/heads stay aligned with the audible window.
fn shift_crossfade_source_centers(cf: &mut AudioCrossfade, boundary: f64) {
    let shift = (cf.center_ms - boundary).round() as i64;
    cf.outgoing_source_center_ms += shift;
    cf.incoming_source_center_ms += shift;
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
    pub(crate) luts: crate::effects::lut::LutTrack,
    pub root: PathBuf,
    pub matting: Option<crate::screenplay::MattingConfig>,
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
    pub guidekit: Vec<crate::guidekit_layer::CompiledGuideKitCue>,
    pub redactions: Vec<Redaction>,
    pub spotlights: Vec<Spotlight>,
    pub magnifiers: Vec<Magnifier>,
    pub insets: Vec<Inset>,
    pub pointer_events: Vec<MappedPointerEvent>,
    pub input_events: Vec<MappedInputEvent>,
    pub fast_forward: Vec<FastForwardInterval>,
    pub accent_rgb: [u8; 3],
    pub cursor_size: f64,
    pub cursor_idle_ms: Option<u32>,
    pub cursor_style: CursorStyle,
    pub shortcut_style: ShortcutStyle,
    pub camera_response_ms: f64,
    pub reduced_motion: bool,
    pub redaction_style: RedactionStyle,
    pub chapter_bar_position: ChapterBarPosition,
    pub caption_position: CaptionPosition,
    pub caption_theme: CaptionTheme,
    pub caption_scale: f32,
    pub caption_style: CaptionStyle,
    pub caption_animation: CaptionAnimation,
    pub font_pairing: FontPairing,
    pub resolved_theme: Option<ResolvedThemeReceipt>,
    pub font_path: Option<PathBuf>,
    pub motion_blur: f32,
    pub fade_in_ms: Option<u32>,
    pub fade_out_ms: Option<u32>,
    pub clip_transitions: Vec<ClipTransition>,
    /// Equal-power audio crossfade windows derived from `edit.clip_transitions`.
    pub audio_crossfades: Vec<AudioCrossfade>,
    pub color: Option<ColorGrade>,
    /// Effective overlay blend mode from `edit.color.layer_blend` (defaults to `Over`).
    pub layer_blend: LayerBlendMode,
    pub stylize: Option<StylizeConfig>,
    pub cards: Vec<TimedCard>,
    pub sound: Option<SoundConfig>,
    pub audio_polish: Option<crate::media::audio_polish::AudioPolishConfig>,
    pub loop_crossfade_ms: Option<u32>,
    pub render_preset: Option<RenderPreset>,
    pub sources: BTreeMap<String, CompiledSource>,
    pub(crate) compiled_scenes: Vec<CompiledScene>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidateReport {
    pub fps: u32,
    pub story_frames: usize,
    pub scenes: Vec<SceneReport>,
    pub clips: usize,
    pub spotlights: usize,
    pub magnifiers: usize,
    pub backdrop: bool,
    pub cover: Cover,
    pub dimensions: [u32; 2],
    pub duration_ms: f64,
    pub events: Vec<MappedPointerEvent>,
    pub fast_forward: Vec<FastForwardInterval>,
    pub input_events: Vec<MappedInputEvent>,
    pub redactions: usize,
    pub matting: usize,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_theme: Option<ResolvedThemeReceipt>,
}

/// Half-open story-frame intervals. MP4 and WebM prepend one cover frame.
#[derive(Debug, Clone, Serialize)]
pub struct SceneReport {
    pub kind: &'static str,
    pub start_frame: usize,
    pub end_frame: usize,
    pub transition_in: Option<TransitionSpec>,
    pub source: Option<String>,
}

impl CompiledStory {
    /// The compiled track includes both authored and automatic camera moves.
    pub(crate) fn camera_moves(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        self.camera.windows(2).filter_map(|keys| {
            let (a, b) = (&keys[0], &keys[1]);
            (a.center_norm != b.center_norm
                || a.zoom != b.zoom
                || a.tilt_x != b.tilt_x
                || a.tilt_y != b.tilt_y
                || a.perspective != b.perspective)
                .then_some((a.at_ms, b.at_ms))
        })
    }

    /// Compile a screenplay automatically, supporting both single-source `recording + clips`
    /// and multi-scene `edit.scenes` (including terminal/card/image/compare timelines).
    pub fn compile_auto(screenplay: &Screenplay, screenplay_path: &Path) -> Result<Self> {
        let root = screenplay_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if screenplay.edit.scenes.is_empty() {
            if screenplay.recording.path.trim().is_empty() {
                bail!("Screenplay requires recording.path or edit.scenes");
            }
            let resolved = resolve_rel(root, Path::new(&screenplay.recording.path));
            let info = inspect_video(&resolved)?;
            Self::compile(screenplay, screenplay_path, &info)
        } else {
            Self::compile_scenes(screenplay, screenplay_path)
        }
    }

    pub fn compile(
        screenplay: &Screenplay,
        screenplay_path: &Path,
        video_info: &VideoInfo,
    ) -> Result<Self> {
        if !screenplay.edit.scenes.is_empty() {
            return Self::compile_scenes(screenplay, screenplay_path);
        }
        if screenplay.version != 1 {
            bail!("version: expected 1");
        }
        if screenplay.recording.path.trim().is_empty() {
            bail!("recording.path must not be empty");
        }

        let root = screenplay_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let resolved = resolve_rel(root, Path::new(&screenplay.recording.path));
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
                if !c.fits(src_w, src_h) {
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
        let root = screenplay_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let backdrop = screenplay
            .edit
            .backdrop
            .as_ref()
            .map(|spec| CompiledBackdrop::compile(spec, &root, output_width, output_height))
            .transpose()
            .context("edit.backdrop")?;
        let pad = backdrop.as_ref().map_or(0, |bg| bg.padding);
        let chrome_hdr = backdrop.as_ref().map_or(0, |bg| bg.chrome_header_height());
        if pad * 2 >= output_width.min(avail_h) || pad * 2 + chrome_hdr >= avail_h {
            bail!("edit.backdrop.padding leaves no room for the recording");
        }
        let mut output_region = if render.effective_fit() || has_chapters {
            fitted_region(crop, output_width - 2 * pad, avail_h - 2 * pad - chrome_hdr)
        } else {
            Crop {
                x: 0,
                y: 0,
                width: output_width,
                height: avail_h,
            }
        };
        output_region.x += pad;
        output_region.y += y_offset + pad + chrome_hdr;
        let fps = screenplay.render.fps;

        // Style validation
        let mut accent_rgb = parse_hex_color(&screenplay.edit.style.accent)?;
        let fallback_preset = backdrop
            .as_ref()
            .and_then(|b| b.desktop_preset())
            .unwrap_or_default();
        let resolved_theme = screenplay
            .edit
            .style
            .theme_policy
            .as_ref()
            .map(|p| p.resolve(fallback_preset));
        let mut backdrop = backdrop;
        if let Some(ref rt) = resolved_theme {
            if let Some(ref spec) = screenplay.edit.backdrop {
                if matches!(spec.source, crate::screenplay::BackdropSource::Desktop { .. }) {
                    let mut overridden = spec.clone();
                    overridden.source = crate::screenplay::BackdropSource::Desktop {
                        preset: rt.backdrop_preset,
                    };
                    overridden.chrome_theme = rt.chrome_theme;
                    backdrop = Some(
                        CompiledBackdrop::compile(&overridden, &root, output_width, output_height)
                            .context("edit.backdrop (theme_policy)")?,
                    );
                }
            }
            if screenplay.edit.style.accent == crate::screenplay::DEFAULT_ACCENT {
                accent_rgb = parse_hex_color(&rt.accent)?;
            }
        }
        let font_pairing = resolved_theme
            .as_ref()
            .map(|rt| rt.font_pairing)
            .unwrap_or(screenplay.edit.style.font_pairing);
        let cursor_size = screenplay.edit.style.cursor_size;
        if !cursor_size.is_finite() || cursor_size <= 0.0 {
            bail!("style.cursor_size must be a finite positive number");
        }
        let camera_response_ms = screenplay.edit.style.camera_response_ms;
        if !camera_response_ms.is_finite() || camera_response_ms <= 0.0 {
            bail!("Invalid camera response");
        }
        let caption_scale = screenplay.edit.style.caption_scale;
        if !caption_scale.is_finite() || !(0.6..=1.8).contains(&caption_scale) {
            bail!("style.caption_scale must be in 0.6..=1.8");
        }
        let motion_blur = screenplay.edit.style.motion_blur;
        if !motion_blur.is_finite() || !(0.0..=1.0).contains(&motion_blur) {
            bail!("style.motion_blur must be in 0.0..=1.0");
        }
        let font_path = screenplay
            .edit
            .style
            .font_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| resolve_rel(&root, Path::new(p)));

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
        if let Some(cfg) = &screenplay.edit.camera_auto {
            cfg.validate()?;
        }
        let camera = compile_camera(
            &screenplay.edit.camera,
            src_w,
            src_h,
            crop,
            story_duration_ms,
        )?;

        // Captions
        for cap in &screenplay.edit.captions {
            Self::validate_caption(cap, story_duration_ms)?;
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

        validate_overlays(screenplay, src_w, src_h, story_duration_ms)?;

        // Events validation & mapping
        let mut pointer_events = Vec::new();
        let mut input_events = Vec::new();
        let mut prev_event_ms: Option<i64> = None;

        for (ev, drag_start) in Event::with_drag_starts(&screenplay.recording.events) {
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

            let mut gestures = gestures::Projection {
                clips: &clips,
                events: &screenplay.recording.events,
                platform: screenplay.recording.platform,
                badges: screenplay.edit.style.mouse_badges,
                pointer: &mut pointer_events,
                input: &mut input_events,
            };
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
                    position,
                    button,
                    modifiers,
                    ..
                } => {
                    validate_point(*position, src_w, src_h)?;
                    gestures.click(ms, *position, *button, modifiers);
                }
                Event::DoubleClick {
                    position,
                    button,
                    modifiers,
                    interval_ms,
                    second_position,
                    ..
                } => {
                    validate_point(*position, src_w, src_h)?;
                    let second = if let Some(gap) = interval_ms {
                        let t = ms.saturating_add(i64::from(*gap));
                        if *gap == 0 || t as f64 > src_dur + 1.0 {
                            bail!("double_click.interval_ms must be positive and inside the recording");
                        }
                        let point = second_position.unwrap_or(*position);
                        validate_point(point, src_w, src_h)?;
                        Some((t, point))
                    } else {
                        if second_position.is_some() {
                            bail!("second_position requires interval_ms");
                        }
                        None
                    };
                    gestures.double(ms, *position, *button, modifiers, second);
                }
                Event::Hold {
                    position,
                    button,
                    duration_ms,
                    modifiers,
                    ..
                } => {
                    validate_point(*position, src_w, src_h)?;
                    let end = ms.saturating_add(i64::from(*duration_ms));
                    if *duration_ms == 0 || end as f64 > src_dur + 1.0 {
                        bail!("hold.duration_ms must be positive and inside the recording");
                    }
                    gestures.hold(ms, end, *position, *button, modifiers);
                }
                Event::Scroll {
                    position,
                    delta_x,
                    delta_y,
                    step_offsets_ms,
                    ..
                } => {
                    if (*delta_x != 0 && *delta_y != 0)
                        || delta_x.unsigned_abs() > 120
                        || delta_y.unsigned_abs() > 120
                    {
                        bail!("scroll requires at most 120 line steps on one axis");
                    }
                    validate_point(*position, src_w, src_h)?;
                    let count = delta_x.unsigned_abs() + delta_y.unsigned_abs();
                    if !step_offsets_ms.is_empty()
                        && (step_offsets_ms.len() != count as usize
                            || step_offsets_ms[0] != 0
                            || !step_offsets_ms.is_sorted()
                            || ms.saturating_add(i64::from(*step_offsets_ms.last().unwrap()))
                                as f64
                                > src_dur + 1.)
                    {
                        bail!("scroll.step_offsets_ms must start at zero and match the ordered detents inside the recording");
                    }
                    gestures.wheel(ms, *position, *delta_x, *delta_y, step_offsets_ms);
                }
                Event::Drag {
                    from,
                    to,
                    button,
                    press_ms,
                    modifiers,
                    ..
                } => {
                    validate_point(*from, src_w, src_h)?;
                    validate_point(*to, src_w, src_h)?;
                    if let Some(press) = press_ms {
                        if !(0..ms).contains(press) {
                            bail!("drag.press_ms must be non-negative and precede release");
                        }
                        gestures.drag(*press, ms, *from, *to, *button, modifiers);
                    } else if let Some(at_ms) = map_source_to_story(&clips, ms) {
                        let start = drag_start
                            .and_then(|t| map_source_to_story(&clips, t))
                            .unwrap_or((at_ms - 200.).max(0.));
                        gestures.badge(
                            drag_start.unwrap_or(ms),
                            start,
                            *button,
                            modifiers,
                            gestures::Cue::Drag(at_ms),
                        );
                        pointer_events.push(MappedPointerEvent::Drag {
                            at_ms,
                            source_ms: ms,
                            press_ms: drag_start.map(|start| {
                                let i = clips.partition_point(|c| c.source_end_ms <= start);
                                let clip = &clips[i.min(clips.len() - 1)];
                                clip.story_start_ms
                                    + (start - clip.source_start_ms).max(0) as f64 / clip.speed
                            }),
                            from: *from,
                            to: *to,
                            button: *button,
                        });
                    }
                }
                Event::Shortcut {
                    key,
                    modifiers,
                    duration_ms,
                    ..
                } => {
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
                            second_at_ms: None,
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
                            let end = ms
                                .saturating_add(i64::from(*duration))
                                .min(clip.source_end_ms);
                            if start < end {
                                let map = |t| {
                                    clip.story_start_ms
                                        + (t - clip.source_start_ms) as f64 / clip.speed
                                };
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
                            second_at_ms: None,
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

        pointer_events.sort_by(|a, b| a.at_ms().total_cmp(&b.at_ms()));
        input_events.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        if pointer_events.is_empty() && screenplay.edit.spotlights.iter().any(|s| s.follow_cursor) {
            bail!("edit.spotlights: follow_cursor requires a pointer event in the edited clips");
        }
        if pointer_events.is_empty()
            && screenplay
                .edit
                .magnifiers
                .iter()
                .any(|m| m.center.is_none())
        {
            bail!("edit.magnifiers: provide center or a pointer event in the edited clips");
        }
        let graphics = screenplay
            .edit
            .graphics
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                GraphicLayer::compile(spec, &root, output_width, output_height, story_duration_ms)
                    .with_context(|| format!("edit.graphics[{i}]"))
            })
            .collect::<Result<Vec<_>>>()?;

        let watermark = match &screenplay.edit.watermark {
            Some(wm) => Some(compile_watermark(wm, &root).context("edit.watermark")?),
            None => None,
        };

        // Optional auto-camera if explicit camera keyframes were omitted
        let camera = screenplay
            .edit
            .camera_auto
            .as_ref()
            .filter(|cfg| cfg.enabled && screenplay.edit.camera.is_empty())
            .map(|cfg| {
                crate::auto_camera::plan_camera(
                    &pointer_events,
                    &screenplay.edit.highlights,
                    &screenplay.edit.redactions,
                    crop,
                    story_duration_ms,
                    cfg,
                    camera_response_ms,
                )
                .keyframes
            })
            .filter(|track| !track.is_empty())
            .unwrap_or(camera);

        // Validate clip transitions, cards, fades, loop crossfade, sound
        validate_clip_transitions(screenplay, clips.len())?;
        // Clip boundaries are the cut times in the v1 single-source timeline.
        // Equal-power crossfades overlap the outgoing tail and incoming head of the
        // same source around each cut, so no -3 dB dip occurs at the boundary.
        let audio_crossfades = screenplay
            .edit
            .clip_transitions
            .iter()
            .filter_map(|tr| {
                let ms = tr.audio_crossfade_ms?;
                if ms == 0 {
                    return None;
                }
                let out_clip = clips.get(tr.after_clip)?;
                let in_clip = clips.get(tr.after_clip + 1)?;
                let center_ms = out_clip.story_end_ms as f64;
                let duration = ms.min(tr.duration_ms) as f64;
                let half = duration * 0.5;
                // Bound each crossfade to the adjacent clips' story intervals so
                // neighboring crossfades cannot overlap or suppress a middle clip twice.
                let start_ms = (center_ms - half).max(out_clip.story_start_ms);
                let end_ms = (center_ms + half).min(in_clip.story_end_ms);
                if end_ms - start_ms < 1.0 {
                    return None;
                }
                let actual_center = (start_ms + end_ms) * 0.5;
                let track = audio_source_track.unwrap_or(0);
                let source_start = audio_source_range_ms.unwrap_or((0, 0)).0;
                let source_end = audio_source_range_ms.unwrap_or((0, 0)).1;
                let out_source = AudioSceneSource::Clip {
                    source_path: source_path.clone(),
                    audio_track: track,
                    source_start_ms: source_start,
                    source_end_ms: source_end,
                    audio_gain: 1.0,
                    audio_streams: 1,
                };
                let in_source = out_source.clone();
                build_audio_crossfade(
                    tr.after_clip,
                    actual_center,
                    end_ms - start_ms,
                    out_source,
                    in_source,
                )
                .map(|mut cf| {
                    // Clips are contiguous at speed 1.0 in the v1 audio path, so the
                    // story center maps directly into the selected source interval.
                    let src_delta = (actual_center - out_clip.story_start_ms).round() as i64;
                    cf.outgoing_source_center_ms =
                        (out_clip.source_start_ms + src_delta).min(source_end);
                    cf.incoming_source_center_ms = (in_clip.source_start_ms
                        + (actual_center - in_clip.story_start_ms).round() as i64)
                        .min(source_end);
                    cf.outgoing_trim_ms = (out_clip.source_start_ms.max(source_start), source_end);
                    cf.incoming_trim_ms = (in_clip.source_start_ms.max(source_start), source_end);
                    cf
                })
            })
            .collect();
        validate_common_v2(screenplay, &root, story_duration_ms)?;

        let compiled_color =
            compile_color_grade(screenplay.edit.color.as_ref(), &root).context("edit.color")?;
        let guidekit = crate::guidekit_layer::compile_guidekit_cues(
            &screenplay.edit.guidekit,
            src_w,
            src_h,
            story_duration_ms,
        )?;

        Ok(Self {
            luts: crate::effects::lut::LutTrack::compile(
                &screenplay.edit.luts,
                &root,
                story_duration_ms,
            )?,
            root,
            matting: screenplay.matting.clone(),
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
            guidekit,
            redactions: screenplay.edit.redactions.clone(),
            spotlights: screenplay.edit.spotlights.clone(),
            magnifiers: screenplay.edit.magnifiers.clone(),
            insets: screenplay.edit.insets.clone(),
            pointer_events,
            input_events,
            fast_forward,
            accent_rgb,
            cursor_size,
            cursor_idle_ms: screenplay.edit.style.cursor_idle_ms,
            cursor_style: screenplay.edit.style.cursor_style,
            shortcut_style: screenplay.edit.style.shortcut_style,
            camera_response_ms,
            reduced_motion: screenplay.edit.style.reduced_motion,
            redaction_style: screenplay.edit.style.redaction_style,
            chapter_bar_position: screenplay.edit.style.chapter_bar_position,
            caption_position: screenplay.edit.style.caption_position,
            caption_theme: screenplay.edit.style.caption_theme,
            caption_scale,
            caption_style: screenplay.edit.style.caption_style,
            caption_animation: screenplay.edit.style.caption_animation,
            font_pairing,
            resolved_theme,
            font_path,
            motion_blur,
            fade_in_ms: screenplay.edit.fade_in_ms,
            fade_out_ms: screenplay.edit.fade_out_ms,
            clip_transitions: screenplay.edit.clip_transitions.clone(),
            audio_crossfades,
            color: compiled_color,
            layer_blend: screenplay
                .edit
                .color
                .as_ref()
                .and_then(|g| g.layer_blend)
                .unwrap_or_default(),
            stylize: screenplay.edit.stylize,
            cards: screenplay.edit.cards.clone(),
            sound: screenplay.edit.sound.clone(),
            audio_polish: screenplay.edit.audio_polish.clone(),
            loop_crossfade_ms: screenplay.render.loop_crossfade_ms,
            render_preset: screenplay.render.preset,
            sources: BTreeMap::new(),
            compiled_scenes: Vec::new(),
        })
    }

    fn compile_scenes(screenplay: &Screenplay, screenplay_path: &Path) -> Result<Self> {
        if screenplay.version != 1 {
            bail!("version: expected 1");
        }
        if screenplay.edit.scenes.is_empty() {
            bail!("edit.scenes must not be empty");
        }
        let root = screenplay_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let mut sources = BTreeMap::new();
        if !screenplay.recording.path.trim().is_empty() {
            let p = resolve_rel(&root, Path::new(&screenplay.recording.path));
            let info = inspect_video(&p)?;
            sources.insert("default".to_string(), CompiledSource { path: p, info });
        }
        for (name, rec) in &screenplay.edit.sources {
            if rec.path.trim().is_empty() {
                bail!("edit.sources['{name}'].path must not be empty");
            }
            let p = resolve_rel(&root, Path::new(&rec.path));
            let info = inspect_video(&p)?;
            sources.insert(name.clone(), CompiledSource { path: p, info });
        }

        let default_region_dims = sources
            .values()
            .next()
            .map(|s| (s.info.width, s.info.height))
            .unwrap_or((1280, 720));

        let mut render = screenplay.render;
        render.fit |= screenplay.edit.backdrop.is_some();
        let (output_width, output_height) =
            resolve_render_dimensions(default_region_dims.0, default_region_dims.1, &render)?;
        let fps = screenplay.render.fps;

        let has_chapters = !screenplay.edit.chapters.is_empty();
        let chapter_band_h = if has_chapters {
            chapter_bar_band_height(output_height)
        } else {
            0
        };
        let avail_h = output_height.saturating_sub(chapter_band_h).max(2);
        let y_offset = if has_chapters
            && screenplay.edit.style.chapter_bar_position == ChapterBarPosition::Top
        {
            chapter_band_h
        } else {
            0
        };

        let backdrop = screenplay
            .edit
            .backdrop
            .as_ref()
            .map(|spec| CompiledBackdrop::compile(spec, &root, output_width, output_height))
            .transpose()
            .context("edit.backdrop")?;

        let mut compiled_scenes = Vec::with_capacity(screenplay.edit.scenes.len());
        let mut cursor_ms = 0.0_f64;

        for (i, scene) in screenplay.edit.scenes.iter().enumerate() {
            let (dur, transition_in, kind) = match scene {
                Scene::Clip {
                    source,
                    crop,
                    camera,
                    start_ms,
                    end_ms,
                    speed,
                    speed_ramp,
                    fit_mode,
                    ken_burns,
                    color,
                    stylize,
                    audio_gain,
                    transition_in,
                    vibe,
                    ..
                } => {
                    let src = sources.get(source).ok_or_else(|| {
                        anyhow::anyhow!("edit.scenes[{i}]: unknown source '{source}'")
                    })?;
                    if *start_ms < 0
                        || *end_ms <= *start_ms
                        || !speed.is_finite()
                        || *speed <= 0.0
                        || (*end_ms as f64) > src.info.duration_ms + 1.0
                    {
                        bail!("edit.scenes[{i}]: invalid clip range or speed");
                    }
                    let eff_speed = if let Some(sr) = speed_ramp {
                        if !sr.start_speed.is_finite()
                            || !sr.mid_speed.is_finite()
                            || !sr.end_speed.is_finite()
                            || sr.start_speed <= 0.0
                            || sr.mid_speed <= 0.0
                            || sr.end_speed <= 0.0
                        {
                            bail!("edit.scenes[{i}]: invalid speed_ramp speeds");
                        }
                        sr.mean_speed()
                    } else {
                        *speed
                    };
                    let seg_dur = (*end_ms - *start_ms) as f64 / eff_speed;
                    let bounds = crop.unwrap_or(Crop {
                        x: 0,
                        y: 0,
                        width: src.info.width,
                        height: src.info.height,
                    });
                    if !bounds.fits(src.info.width, src.info.height) {
                        bail!("edit.scenes[{i}].crop must be inside '{source}'");
                    }
                    let track = if camera.is_empty() {
                        Vec::new()
                    } else {
                        if ken_burns.is_some()
                            || camera.iter().any(|k| k.tilt_x != 0.0 || k.tilt_y != 0.0)
                        {
                            bail!("edit.scenes[{i}].camera needs flat keyframes without ken_burns");
                        }
                        compile_camera(camera, src.info.width, src.info.height, bounds, seg_dur)
                            .with_context(|| format!("edit.scenes[{i}].camera"))?
                    };
                    (
                        seg_dur,
                        *transition_in,
                        CompiledSceneKind::Clip {
                            source_key: source.clone(),
                            source_path: src.path.clone(),
                            crop: *crop,
                            camera: track,
                            source_start_ms: *start_ms,
                            source_end_ms: *end_ms,
                            speed: *speed,
                            speed_ramp: *speed_ramp,
                            fit_mode: *fit_mode,
                            ken_burns: *ken_burns,
                            color: compile_color_grade(color.as_ref(), &root)
                                .with_context(|| format!("edit.scenes[{i}].color"))?,
                            stylize: *stylize,
                            audio_gain: *audio_gain,
                            audio_streams: src.info.audio_streams,
                            vibe: vibe.clone(),
                        },
                    )
                }
                Scene::Image {
                    path,
                    duration_ms,
                    fit_mode,
                    ken_burns,
                    color,
                    stylize,
                    transition_in,
                    vibe,
                    ..
                } => {
                    if *duration_ms < 100 {
                        bail!("edit.scenes[{i}]: image duration_ms must be >= 100");
                    }
                    let img_path = resolve_rel(&root, Path::new(path));
                    if !img_path.is_file() {
                        bail!("edit.scenes[{i}]: image not found: {}", img_path.display());
                    }
                    (
                        *duration_ms as f64,
                        *transition_in,
                        CompiledSceneKind::Image {
                            path: img_path,
                            fit_mode: *fit_mode,
                            ken_burns: *ken_burns,
                            color: compile_color_grade(color.as_ref(), &root)
                                .with_context(|| format!("edit.scenes[{i}].color"))?,
                            stylize: *stylize,
                            vibe: vibe.clone(),
                        },
                    )
                }
                Scene::Card {
                    duration_ms,
                    card,
                    transition_in,
                    ..
                } => {
                    if *duration_ms < 100 {
                        bail!("edit.scenes[{i}]: card duration_ms must be >= 100");
                    }
                    crate::cards::readout::validate(card)
                        .with_context(|| format!("edit.scenes[{i}].card"))?;
                    (
                        *duration_ms as f64,
                        *transition_in,
                        CompiledSceneKind::Card { card: card.clone() },
                    )
                }
                Scene::Terminal {
                    duration_ms,
                    terminal,
                    transition_in,
                    ..
                } => {
                    let renderer = TerminalRenderer::compile(terminal, &root)
                        .with_context(|| format!("edit.scenes[{i}].terminal"))?;
                    let dur = duration_ms
                        .map(|d| d.max(200) as f64)
                        .unwrap_or(renderer.duration_ms);
                    (
                        dur,
                        *transition_in,
                        CompiledSceneKind::Terminal { renderer },
                    )
                }
                Scene::Compare {
                    duration_ms,
                    before,
                    after,
                    mode,
                    sweep_ms,
                    transition_in,
                    ..
                } => {
                    if *duration_ms < 100 {
                        bail!("edit.scenes[{i}]: compare duration_ms must be >= 100");
                    }
                    let pane_width = if *mode == CompareMode::SideBySide {
                        output_width / 2
                    } else {
                        output_width
                    };
                    let compile_side = |side: &CompareSide,
                                        side_name: &str|
                     -> Result<CompiledCompareSide> {
                        match side {
                            CompareSide::Source {
                                source,
                                at_ms,
                                play,
                                crop,
                                fit_mode,
                                label,
                                backdrop,
                                color,
                            } => {
                                let src = sources.get(source).ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "edit.scenes[{i}].{side_name}: unknown source '{source}'"
                                    )
                                })?;
                                let duration = src.info.duration_ms;
                                if *at_ms < 0
                                    || *at_ms as f64 >= duration
                                    || (*play
                                        && *at_ms as f64 + *duration_ms as f64 > duration + 1.0)
                                {
                                    bail!("edit.scenes[{i}].{side_name}: comparison interval exceeds source '{source}'");
                                }
                                if crop.is_some_and(|c| !c.fits(src.info.width, src.info.height)) {
                                    bail!("edit.scenes[{i}].{side_name}.crop must be inside '{source}'");
                                }
                                let cb = backdrop
                                    .as_ref()
                                    .map(|b| {
                                        CompiledBackdrop::compile(
                                            b,
                                            &root,
                                            pane_width,
                                            output_height,
                                        )
                                    })
                                    .transpose()?;
                                if cb.as_ref().is_some_and(|bg| {
                                    2 * bg.padding >= pane_width
                                        || 2 * bg.padding + bg.chrome_header_height()
                                            >= output_height
                                }) {
                                    bail!("edit.scenes[{i}].{side_name}.backdrop leaves no room for the source");
                                }
                                Ok(CompiledCompareSide::Source {
                                    source_path: src.path.clone(),
                                    at_ms: *at_ms,
                                    play: *play,
                                    crop: *crop,
                                    fit_mode: *fit_mode,
                                    label: label.clone().unwrap_or_else(|| side_name.to_string()),
                                    backdrop: cb,
                                    color: compile_color_grade(color.as_ref(), &root)
                                        .with_context(|| {
                                            format!("edit.scenes[{i}].{side_name}.color")
                                        })?,
                                })
                            }
                            CompareSide::Image { path, label } => {
                                let img_path = resolve_rel(&root, Path::new(path));
                                if !img_path.is_file() {
                                    bail!(
                                        "edit.scenes[{i}].{side_name}: image not found: {}",
                                        img_path.display()
                                    );
                                }
                                Ok(CompiledCompareSide::Image {
                                    path: img_path,
                                    label: label.clone().unwrap_or_else(|| side_name.to_string()),
                                })
                            }
                        }
                    };
                    let b_side = compile_side(before, "Before")?;
                    let a_side = compile_side(after, "After")?;
                    (
                        *duration_ms as f64,
                        *transition_in,
                        CompiledSceneKind::Compare {
                            before: b_side,
                            after: a_side,
                            mode: *mode,
                            sweep_ms: *sweep_ms,
                        },
                    )
                }
                Scene::Diagram {
                    duration_ms,
                    diagram,
                    transition_in,
                    vibe,
                    ..
                } => {
                    if *duration_ms < 100 {
                        bail!("edit.scenes[{i}]: diagram duration_ms must be >= 100");
                    }
                    match diagram {
                        DiagramSpec::Flow { nodes, edges, .. } => {
                            if nodes.is_empty() {
                                bail!(
                                    "edit.scenes[{i}]: flow diagram must contain at least one node"
                                );
                            }
                            let ids: std::collections::HashSet<&str> =
                                nodes.iter().map(|n| n.id.as_str()).collect();
                            for edge in edges {
                                if !ids.contains(edge.from.as_str()) {
                                    bail!(
                                        "edit.scenes[{i}]: flow edge 'from' unknown node '{}'",
                                        edge.from
                                    );
                                }
                                if !ids.contains(edge.to.as_str()) {
                                    bail!(
                                        "edit.scenes[{i}]: flow edge 'to' unknown node '{}'",
                                        edge.to
                                    );
                                }
                            }
                        }
                        DiagramSpec::Sequence {
                            actors, messages, ..
                        } => {
                            if actors.is_empty() || messages.is_empty() {
                                bail!("edit.scenes[{i}]: sequence diagram requires non-empty actors and messages");
                            }
                            let ids: std::collections::HashSet<&str> =
                                actors.iter().map(|a| a.id.as_str()).collect();
                            for msg in messages {
                                if !ids.contains(msg.from.as_str()) {
                                    bail!("edit.scenes[{i}]: sequence message 'from' unknown actor '{}'", msg.from);
                                }
                                if !ids.contains(msg.to.as_str()) {
                                    bail!("edit.scenes[{i}]: sequence message 'to' unknown actor '{}'", msg.to);
                                }
                            }
                        }
                        DiagramSpec::Orbit { bodies, .. } => {
                            if bodies.is_empty() {
                                bail!("edit.scenes[{i}]: orbit diagram requires at least one body");
                            }
                        }
                        DiagramSpec::Stats { items, .. } => {
                            if items.is_empty() {
                                bail!("edit.scenes[{i}]: stats diagram requires at least one item");
                            }
                        }
                        DiagramSpec::Timeline { steps, .. } => {
                            if steps.is_empty() {
                                bail!(
                                    "edit.scenes[{i}]: timeline diagram requires at least one step"
                                );
                            }
                        }
                    }
                    (
                        *duration_ms as f64,
                        *transition_in,
                        CompiledSceneKind::Diagram {
                            diagram: diagram.clone(),
                            vibe: vibe.clone(),
                        },
                    )
                }
            };

            if !dur.is_finite() || dur <= 0.0 {
                bail!("edit.scenes[{i}]: invalid duration");
            }
            if let Some(tr) = transition_in {
                if !(50..=3000).contains(&tr.duration_ms) {
                    bail!("edit.scenes[{i}].transition_in.duration_ms must be in 50..=3000");
                }
                if tr
                    .softness
                    .is_some_and(|s| !s.is_finite() || !(0.0..=0.25).contains(&s))
                {
                    bail!("edit.scenes[{i}].transition_in.softness must be in 0.0..=0.25");
                }
                if tr
                    .motion_blur
                    .is_some_and(|s| !s.is_finite() || !(0.0..=1.0).contains(&s))
                {
                    bail!("edit.scenes[{i}].transition_in.motion_blur must be in 0.0..=1.0");
                }
            }
            if let CompiledSceneKind::Clip { audio_gain, .. } = &kind {
                if !(0.0..=2.0).contains(audio_gain) {
                    bail!("edit.scenes[{i}].audio_gain must be in 0..=2");
                }
            }
            if let CompiledSceneKind::Image { ken_burns, .. }
            | CompiledSceneKind::Clip { ken_burns, .. } = &kind
            {
                if let Some(KenBurnsSpec::Custom {
                    start_zoom,
                    end_zoom,
                    start_center,
                    end_center,
                }) = ken_burns
                {
                    if ![start_zoom, end_zoom]
                        .iter()
                        .all(|z| z.is_finite() && **z >= 1.0)
                        || !start_center
                            .iter()
                            .chain(end_center)
                            .all(|v| (0.0..=1.0).contains(v))
                    {
                        bail!(
                            "edit.scenes[{i}].ken_burns requires zoom >= 1 and normalized centers"
                        );
                    }
                }
            }
            let start_ms = cursor_ms;
            let end_ms = cursor_ms + dur;
            compiled_scenes.push(CompiledScene {
                story_start_ms: start_ms,
                story_end_ms: end_ms,
                transition_in,
                kind,
            });
            cursor_ms = end_ms;
        }

        let story_duration_ms = cursor_ms;
        if !story_duration_ms.is_finite() || story_duration_ms <= 0.0 {
            bail!("Invalid total scene duration");
        }
        let story_frames = ((story_duration_ms / 1000.0) * fps as f64).round().max(1.0) as usize;
        if (screenplay.edit.cover.at_ms as f64) > story_duration_ms {
            bail!("Thumbnail must stay within actual duration");
        }

        let mut accent_rgb = parse_hex_color(&screenplay.edit.style.accent)?;
        let fallback_preset = backdrop
            .as_ref()
            .and_then(|b| b.desktop_preset())
            .unwrap_or_default();
        let resolved_theme = screenplay
            .edit
            .style
            .theme_policy
            .as_ref()
            .map(|p| p.resolve(fallback_preset));
        let mut backdrop = backdrop;
        if let Some(ref rt) = resolved_theme {
            if let Some(ref spec) = screenplay.edit.backdrop {
                if matches!(spec.source, crate::screenplay::BackdropSource::Desktop { .. }) {
                    let mut overridden = spec.clone();
                    overridden.source = crate::screenplay::BackdropSource::Desktop {
                        preset: rt.backdrop_preset,
                    };
                    overridden.chrome_theme = rt.chrome_theme;
                    backdrop = Some(
                        CompiledBackdrop::compile(&overridden, &root, output_width, output_height)
                            .context("edit.backdrop (theme_policy)")?,
                    );
                }
            }
            if screenplay.edit.style.accent == crate::screenplay::DEFAULT_ACCENT {
                accent_rgb = parse_hex_color(&rt.accent)?;
            }
        }
        let font_pairing = resolved_theme
            .as_ref()
            .map(|rt| rt.font_pairing)
            .unwrap_or(screenplay.edit.style.font_pairing);
        let caption_scale = screenplay.edit.style.caption_scale;
        if !caption_scale.is_finite() || !(0.6..=1.8).contains(&caption_scale) {
            bail!("style.caption_scale must be in 0.6..=1.8");
        }
        let motion_blur = screenplay.edit.style.motion_blur;
        if !motion_blur.is_finite() || !(0.0..=1.0).contains(&motion_blur) {
            bail!("style.motion_blur must be in 0.0..=1.0");
        }
        let font_path = screenplay
            .edit
            .style
            .font_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| resolve_rel(&root, Path::new(p)));

        for cap in &screenplay.edit.captions {
            Self::validate_caption(cap, story_duration_ms + 1.0)?;
        }
        let mut prev_ch_end: Option<i64> = None;
        for ch in &screenplay.edit.chapters {
            if ch.title.trim().is_empty()
                || ch.start_ms < 0
                || ch.end_ms <= ch.start_ms
                || (ch.end_ms as f64) > story_duration_ms + 1.0
                || prev_ch_end.is_some_and(|p| ch.start_ms < p)
            {
                bail!("Chapters must be non-empty, ordered, and within story duration");
            }
            prev_ch_end = Some(ch.end_ms);
        }

        validate_overlays(screenplay, output_width, output_height, story_duration_ms)?;
        if screenplay
            .edit
            .spotlights
            .iter()
            .any(|spot| spot.follow_cursor)
        {
            bail!("Scene spotlights require fixed canvas rectangles. Use recording + clips to follow a recorded cursor");
        }
        if screenplay
            .edit
            .magnifiers
            .iter()
            .any(|m| m.center.is_none())
        {
            bail!("Scene magnifiers require a center in canvas pixels");
        }
        validate_clip_transitions(screenplay, compiled_scenes.len())?;
        validate_common_v2(screenplay, &root, story_duration_ms)?;

        let graphics = screenplay
            .edit
            .graphics
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                GraphicLayer::compile(spec, &root, output_width, output_height, story_duration_ms)
                    .with_context(|| format!("edit.graphics[{i}]"))
            })
            .collect::<Result<Vec<_>>>()?;

        let watermark = match &screenplay.edit.watermark {
            Some(wm) => Some(compile_watermark(wm, &root).context("edit.watermark")?),
            None => None,
        };

        let output_region = Crop {
            x: 0,
            y: y_offset,
            width: output_width,
            height: avail_h,
        };

        let primary_path = sources
            .values()
            .next()
            .map(|s| s.path.clone())
            .unwrap_or_else(|| screenplay_path.to_path_buf());

        let compiled_color =
            compile_color_grade(screenplay.edit.color.as_ref(), &root).context("edit.color")?;
        let guidekit_scenes = crate::guidekit_layer::compile_guidekit_cues(
            &screenplay.edit.guidekit,
            output_width,
            output_height,
            story_duration_ms,
        )?;

        Ok(Self {
            luts: crate::effects::lut::LutTrack::compile(
                &screenplay.edit.luts,
                &root,
                story_duration_ms,
            )?,
            root,
            matting: screenplay.matting.clone(),
            graphics,
            backdrop,
            watermark,
            source_path: primary_path,
            source_width: output_width,
            source_height: output_height,
            source_duration_ms: story_duration_ms,
            crop: Crop {
                x: 0,
                y: 0,
                width: output_width,
                height: output_height,
            },
            output_width,
            output_height,
            output_region,
            fps,
            clips: Vec::new(),
            story_duration_ms,
            story_frames,
            cover: screenplay.edit.cover,
            audio_source_track: None,
            audio_source_range_ms: None,
            camera: vec![CompiledCameraKeyframe {
                at_ms: 0,
                center_norm: [0.5, 0.5],
                zoom: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            }],
            captions: screenplay.edit.captions.clone(),
            chapters: screenplay.edit.chapters.clone(),
            highlights: screenplay.edit.highlights.clone(),
            guidekit: guidekit_scenes,
            redactions: screenplay.edit.redactions.clone(),
            spotlights: screenplay.edit.spotlights.clone(),
            magnifiers: screenplay.edit.magnifiers.clone(),
            insets: screenplay.edit.insets.clone(),
            pointer_events: Vec::new(),
            input_events: Vec::new(),
            fast_forward: Vec::new(),
            accent_rgb,
            cursor_size: screenplay.edit.style.cursor_size,
            cursor_idle_ms: screenplay.edit.style.cursor_idle_ms,
            cursor_style: screenplay.edit.style.cursor_style,
            shortcut_style: screenplay.edit.style.shortcut_style,
            camera_response_ms: screenplay.edit.style.camera_response_ms,
            reduced_motion: screenplay.edit.style.reduced_motion,
            redaction_style: screenplay.edit.style.redaction_style,
            chapter_bar_position: screenplay.edit.style.chapter_bar_position,
            caption_position: screenplay.edit.style.caption_position,
            caption_theme: screenplay.edit.style.caption_theme,
            caption_scale,
            caption_style: screenplay.edit.style.caption_style,
            caption_animation: screenplay.edit.style.caption_animation,
            font_pairing,
            resolved_theme,
            font_path,
            motion_blur,
            fade_in_ms: screenplay.edit.fade_in_ms,
            fade_out_ms: screenplay.edit.fade_out_ms,
            clip_transitions: Vec::new(),
            audio_crossfades: screenplay
                .edit
                .clip_transitions
                .iter()
                .filter_map(|tr| {
                    let ms = tr.audio_crossfade_ms?;
                    if ms == 0 {
                        return None;
                    }
                    let out_scene = compiled_scenes.get(tr.after_clip)?;
                    let in_scene = compiled_scenes.get(tr.after_clip + 1)?;
                    let boundary = out_scene.story_end_ms;
                    let half = ms.min(tr.duration_ms) as f64 * 0.5;
                    let start = (boundary - half).max(out_scene.story_start_ms);
                    let end = (boundary + half).min(in_scene.story_end_ms);
                    if end - start < 1.0 {
                        return None;
                    }
                    build_audio_crossfade(
                        tr.after_clip,
                        (start + end) * 0.5,
                        end - start,
                        out_scene.audio_source(),
                        in_scene.audio_source(),
                    )
                    .map(|mut cf| {
                        shift_crossfade_source_centers(&mut cf, boundary);
                        cf
                    })
                })
                .collect(),
            color: compiled_color,
            layer_blend: screenplay
                .edit
                .color
                .as_ref()
                .and_then(|g| g.layer_blend)
                .unwrap_or_default(),
            stylize: screenplay.edit.stylize,
            cards: screenplay.edit.cards.clone(),
            sound: screenplay.edit.sound.clone(),
            audio_polish: screenplay.edit.audio_polish.clone(),
            loop_crossfade_ms: screenplay.render.loop_crossfade_ms,
            render_preset: screenplay.render.preset,
            sources,
            compiled_scenes,
        })
    }

    pub fn validate_report(&self) -> ValidateReport {
        let boundary = |ms: f64| {
            let mut frame = (ms * self.fps as f64 / 1000.0).floor() as usize;
            if (frame as f64) * 1000.0 / (self.fps as f64) < ms {
                frame = frame.saturating_add(1);
            }
            frame.min(self.story_frames)
        };
        let scenes = self
            .compiled_scenes
            .iter()
            .map(|scene| {
                let (kind, source) = match &scene.kind {
                    CompiledSceneKind::Clip { source_key, .. } => {
                        ("clip", Some(source_key.clone()))
                    }
                    CompiledSceneKind::Image { .. } => ("image", None),
                    CompiledSceneKind::Card { .. } => ("card", None),
                    CompiledSceneKind::Terminal { .. } => ("terminal", None),
                    CompiledSceneKind::Compare { .. } => ("compare", None),
                    CompiledSceneKind::Diagram { .. } => ("diagram", None),
                };
                SceneReport {
                    kind,
                    source,
                    start_frame: boundary(scene.story_start_ms),
                    end_frame: boundary(scene.story_end_ms),
                    transition_in: scene.transition_in,
                }
            })
            .collect();
        ValidateReport {
            fps: self.fps,
            story_frames: self.story_frames,
            scenes,
            clips: self.clips.len(),
            spotlights: self.spotlights.len(),
            magnifiers: self.magnifiers.len(),
            backdrop: self.backdrop.is_some(),
            cover: self.cover,
            dimensions: [self.output_width, self.output_height],
            duration_ms: self.story_duration_ms,
            events: self.pointer_events.clone(),
            fast_forward: self.fast_forward.clone(),
            input_events: self.input_events.clone(),
            redactions: self.redactions.len(),
            matting: usize::from(self.matting.is_some()),
            source: self.source_path.to_string_lossy().into_owned(),
            resolved_theme: self.resolved_theme.clone(),
        }
    }

    fn validate_caption(cap: &Caption, max_duration_ms: f64) -> Result<()> {
    if cap.text.trim().is_empty() {
        bail!("Caption text is empty");
    }
    if cap.start_ms < 0
        || cap.end_ms <= cap.start_ms
        || (cap.end_ms as f64) > max_duration_ms
    {
        bail!("Captions must stay within actual duration");
    }
    let mut prev_end = cap.start_ms;
    for word in &cap.words {
        if word.text.trim().is_empty() {
            bail!("Caption word text is empty");
        }
        if word.start_ms < cap.start_ms
            || word.end_ms <= word.start_ms
            || word.end_ms > cap.end_ms
        {
            bail!(
                "Caption word '{}' timing [{}..{}] must fit inside caption [{}..{}]",
                word.text,
                word.start_ms,
                word.end_ms,
                cap.start_ms,
                cap.end_ms
            );
        }
        if word.start_ms < prev_end {
            bail!(
                "Caption word '{}' overlaps previous word (start {} < prev end {})",
                word.text,
                word.start_ms,
                prev_end
            );
        }
        prev_end = word.end_ms;
    }
    for kw in &cap.emphasis {
        if kw.trim().is_empty() {
            bail!("Caption emphasis keyword is empty");
        }
    }
    Ok(())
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
    if !p.x.is_finite()
        || !p.y.is_finite()
        || p.x < 0.0
        || p.y < 0.0
        || p.x > w as f64
        || p.y > h as f64
    {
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

pub(crate) fn compile_camera(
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
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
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
        if !kf.tilt_x.is_finite()
            || !(-15.0..=15.0).contains(&kf.tilt_x)
            || !kf.tilt_y.is_finite()
            || !(-15.0..=15.0).contains(&kf.tilt_y)
            || !kf.perspective.is_finite()
            || !(300.0..=10000.0).contains(&kf.perspective)
        {
            bail!("Camera tilt_x/tilt_y must be in -15..=15 and perspective in 300..=10000");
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
            tilt_x: kf.tilt_x,
            tilt_y: kf.tilt_y,
            perspective: kf.perspective,
        });
    }
    Ok(out)
}

fn validate_overlays(
    screenplay: &Screenplay,
    src_w: u32,
    src_h: u32,
    story_duration_ms: f64,
) -> Result<()> {
    let validate_region = |start: i64, end: i64, rect: Rect, label: Option<&str>, limit: f64| {
        if start < 0 || end <= start || end as f64 > limit {
            bail!("Invalid overlay range or region");
        }
        if label.is_some_and(|s| s.trim().is_empty()) {
            bail!("Overlay label must not be empty");
        }
        validate_rect(rect, src_w, src_h)
    };
    for hl in &screenplay.edit.highlights {
        validate_region(
            hl.start_ms,
            hl.end_ms,
            hl.rect,
            hl.label.as_deref(),
            story_duration_ms,
        )?;
    }
    for (i, red) in screenplay.edit.redactions.iter().enumerate() {
        // An exclusive mask endpoint must include the last fractional millisecond.
        validate_region(
            red.start_ms,
            red.end_ms,
            red.rect,
            red.label.as_deref(),
            story_duration_ms.ceil(),
        )
        .with_context(|| format!("edit.redactions[{i}]"))?;
        red.style
            .unwrap_or(screenplay.edit.style.redaction_style)
            .validate_strength(red.strength)
            .with_context(|| format!("edit.redactions[{i}]"))?;
    }
    for (i, spot) in screenplay.edit.spotlights.iter().enumerate() {
        validate_region(
            spot.start_ms,
            spot.end_ms,
            spot.rect,
            None,
            story_duration_ms,
        )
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

    for (i, lens) in screenplay.edit.magnifiers.iter().enumerate() {
        if lens.start_ms < 0
            || lens.end_ms <= lens.start_ms
            || lens.end_ms as f64 > story_duration_ms
            || !(24.0..=320.0).contains(&lens.radius)
            || !(1.05..=6.0).contains(&lens.zoom)
        {
            bail!("edit.magnifiers[{i}] needs a valid interval, radius in 24..=320 and zoom in 1.05..=6");
        }
        if let Some(center) = lens.center {
            validate_point(center, src_w, src_h)
                .with_context(|| format!("edit.magnifiers[{i}].center"))?;
        }
    }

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

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::audio_polish::{AudioPolishConfig, AudioPolishMode};
    use crate::screenplay::Screenplay;

    #[test]
    fn validate_common_rejects_invalid_audio_polish_config() {
        let mut sp: Screenplay =
            serde_json::from_value(crate::screenplay::checked_example_screenplay()).unwrap();
        sp.edit.audio_polish = Some(AudioPolishConfig {
            mode: AudioPolishMode::Gentle,
            true_peak_dbtp: 1.0,
            ..Default::default()
        });
        let err = validate_common_v2(&sp, Path::new("."), 1000.0).unwrap_err();
        assert!(err.to_string().contains("audio_polish"), "{err}");
    }

    fn audio_crossfade(
        after_clip: usize,
        center_ms: f64,
        out_end: i64,
        in_start: i64,
    ) -> AudioCrossfade {
        let clip = |start_ms, end_ms| AudioSceneSource::Clip {
            source_path: PathBuf::from("demo.mp4"),
            audio_track: 0,
            source_start_ms: start_ms,
            source_end_ms: end_ms,
            audio_gain: 1.0,
            audio_streams: 1,
        };
        build_audio_crossfade(
            after_clip,
            center_ms,
            300.0,
            clip(out_end - 1000, out_end),
            clip(in_start, in_start + 1000),
        )
        .unwrap()
    }

    #[test]
    fn bounded_crossfade_shifts_both_source_centers_by_the_clipped_midpoint() {
        // Symmetric clip: boundary 1000ms, window [850, 1150), midpoint stays 1000ms.
        let mut cf = audio_crossfade(0, 1000.0, 1000, 5000);
        shift_crossfade_source_centers(&mut cf, 1000.0);
        assert_eq!(cf.outgoing_source_center_ms, 1000);
        assert_eq!(cf.incoming_source_center_ms, 5000);

        // Asymmetric clip: boundary 1000ms, window [850, 1100), midpoint 975ms (-25ms).
        let mut cf = audio_crossfade(0, 975.0, 1000, 5000);
        shift_crossfade_source_centers(&mut cf, 1000.0);
        assert_eq!(cf.outgoing_source_center_ms, 975);
        assert_eq!(cf.incoming_source_center_ms, 4975);
    }
}

/// Validate `edit.clip_transitions` shared by the v1 single-source and v2 scene compilers.
fn validate_clip_transitions(screenplay: &Screenplay, boundary_count: usize) -> Result<()> {
    for (i, tr) in screenplay.edit.clip_transitions.iter().enumerate() {
        if tr.after_clip >= boundary_count.saturating_sub(1) {
            bail!("edit.clip_transitions[{i}].after_clip is out of range");
        }
        if tr.duration_ms < 50 || tr.duration_ms > 3000 {
            bail!("edit.clip_transitions[{i}].duration_ms must be in 50..=3000");
        }
        if tr
            .softness
            .is_some_and(|s| !s.is_finite() || !(0.0..=0.25).contains(&s))
        {
            bail!("edit.clip_transitions[{i}].softness must be in 0.0..=0.25");
        }
        if tr
            .motion_blur
            .is_some_and(|s| !s.is_finite() || !(0.0..=1.0).contains(&s))
        {
            bail!("edit.clip_transitions[{i}].motion_blur must be in 0.0..=1.0");
        }
        if tr.audio_crossfade_ms.is_some_and(|ms| ms > 3000) {
            bail!("edit.clip_transitions[{i}].audio_crossfade_ms must be in 0..=3000");
        }
    }
    Ok(())
}

fn validate_common_v2(screenplay: &Screenplay, root: &Path, story_dur: f64) -> Result<()> {
    if let Some(matting) = screenplay.matting.as_ref() {
        matting
            .validate(root, &screenplay.edit.sources, &screenplay.recording.path)
            .context("matting")?;
    }
    if let Some(delay) = screenplay.edit.style.cursor_idle_ms {
        if !(200..=60000).contains(&delay) {
            bail!("edit.style.cursor_idle_ms must be in 200..=60000");
        }
    }
    if let Some(f) = screenplay.edit.fade_in_ms {
        if f > 5000 {
            bail!("edit.fade_in_ms must be <= 5000");
        }
    }
    if let Some(f) = screenplay.edit.fade_out_ms {
        if f > 5000 {
            bail!("edit.fade_out_ms must be <= 5000");
        }
    }
    if let Some(xf) = screenplay.render.loop_crossfade_ms {
        if (xf as f64) * 2.0 >= story_dur {
            bail!("render.loop_crossfade_ms must be less than half of story duration");
        }
    }
    for (i, c) in screenplay.edit.cards.iter().enumerate() {
        crate::cards::readout::validate(&c.card).with_context(|| format!("edit.cards[{i}]"))?;
        if c.start_ms < 0 || c.end_ms <= c.start_ms || (c.end_ms as f64) > story_dur + 1.0 {
            bail!("edit.cards[{i}] must be non-empty and within story duration");
        }
    }
    if let Some(polish) = screenplay.edit.audio_polish.as_ref() {
        polish.validate().context("edit.audio_polish")?;
    }
    if let Some(sfx) = screenplay.edit.sound.as_ref().and_then(|s| s.sfx) {
        if !(0.0..=2.0).contains(&sfx.gain) {
            bail!("edit.sound.sfx.gain must be in 0..=2");
        }
    }
    if let Some(bgm) = screenplay.edit.sound.as_ref().and_then(|s| s.bgm.as_ref()) {
        if !(0.0..=2.0).contains(&bgm.gain) || !(-36.0..=0.0).contains(&bgm.duck_db) {
            bail!("edit.sound.bgm requires gain in 0..=2 and duck_db in -36..=0");
        }
        let p = resolve_rel(root, Path::new(&bgm.path));
        if !p.is_file() {
            bail!("edit.sound.bgm.path does not exist: {}", p.display());
        }
    }
    Ok(())
}

fn resolve_rel(root: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

fn compile_color_grade(grade: Option<&ColorGrade>, root: &Path) -> Result<Option<ColorGrade>> {
    let Some(g) = grade else {
        return Ok(None);
    };
    if !g.lut_intensity.is_finite() || !(0.0..=1.0).contains(&g.lut_intensity) {
        bail!("lut_intensity must be in 0.0..=1.0");
    }
    if !g.halation.is_finite() || !(0.0..=1.0).contains(&g.halation) {
        bail!("halation must be in 0.0..=1.0");
    }
    if g.white_balance
        .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
    {
        bail!("white_balance must be in 0.0..=1.0");
    }
    if g.highlight_rolloff
        .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
    {
        bail!("highlight_rolloff must be in 0.0..=1.0");
    }
    if let Some(cdl) = &g.cdl {
        for v in cdl.slope.iter().chain(&cdl.power) {
            if !v.is_finite() || *v < 0.0 {
                bail!("cdl slope/power must be finite and non-negative");
            }
        }
        if cdl.offset.iter().any(|v| !v.is_finite()) {
            bail!("cdl offset must be finite");
        }
        if cdl.power.iter().any(|v| *v <= 0.0) {
            bail!("cdl power must be positive");
        }
        if !cdl.saturation.is_finite() || !(0.0..=3.0).contains(&cdl.saturation) {
            bail!("cdl saturation must be in 0.0..=3.0");
        }
    }
    let declared_space = g
        .lut_input_space
        .unwrap_or(crate::effects::lut3d::LutInputSpace::Srgb);
    if matches!(
        declared_space,
        crate::effects::lut3d::LutInputSpace::PqRec2020
            | crate::effects::lut3d::LutInputSpace::HlgRec2020
    ) {
        bail!(
            "color.lut_input_space={} is HDR and unsupported by the SDR grading path",
            declared_space.as_str()
        );
    }
    let mut out = g.clone();
    if let Some(raw) = g
        .lut_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let resolved = resolve_rel(root, Path::new(raw));
        if !resolved.is_file() {
            bail!("3D LUT file not found: {}", resolved.display());
        }
        // Parse and cache upfront so invalid `.cube` files fail during `validate`.
        let lut = cached_file_lut(&resolved)?;
        if declared_space == crate::effects::lut3d::LutInputSpace::LinearRec709
            && lut.input_space != crate::effects::lut3d::LutInputSpace::LinearRec709
        {
            bail!(
                "color.lut_input_space=linear_rec709 requires a .cube LUT declaring linear input"
            );
        }
        if lut.input_space == crate::effects::lut3d::LutInputSpace::LinearRec709
            && declared_space != crate::effects::lut3d::LutInputSpace::LinearRec709
        {
            bail!(
                "3D LUT declares linear input; set color.lut_input_space=linear_rec709 explicitly to convert sRGB frames before lookup"
            );
        }
        out.lut_path = Some(resolved.to_string_lossy().into_owned());
    }
    Ok(Some(out))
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
                .with_context(|| {
                    format!("failed to load watermark image '{}'", resolved.display())
                })?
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

#[cfg(test)]
mod caption_validation_tests {
    use super::CompiledStory;
    use crate::screenplay::{Caption, CaptionWord};

    #[test]
    fn validate_caption_accepts_valid_and_rejects_bad_word_timings() {
        let valid = Caption {
            start_ms: 100,
            end_ms: 2000,
            text: "Hello 世界".to_string(),
            position: None,
            words: vec![
                CaptionWord {
                    text: "Hello".to_string(),
                    start_ms: 100,
                    end_ms: 900,
                    emphasize: true,
                },
                CaptionWord {
                    text: "世界".to_string(),
                    start_ms: 900,
                    end_ms: 1800,
                    emphasize: false,
                },
            ],
            emphasis: vec!["Hello".to_string()],
            animation: None,
        };
        assert!(CompiledStory::validate_caption(&valid, 5000.0).is_ok());

        // Overlapping words rejected
        let mut overlap = valid.clone();
        overlap.words[1].start_ms = 800;
        assert!(CompiledStory::validate_caption(&overlap, 5000.0).is_err());

        // Word outside caption bounds rejected
        let mut oob = valid.clone();
        oob.words[1].end_ms = 2100;
        assert!(CompiledStory::validate_caption(&oob, 5000.0).is_err());

        // Empty word text rejected
        let mut empty_word = valid.clone();
        empty_word.words[0].text = "   ".to_string();
        assert!(CompiledStory::validate_caption(&empty_word, 5000.0).is_err());

        // Empty emphasis keyword rejected
        let mut empty_kw = valid;
        empty_kw.emphasis = vec!["".to_string()];
        assert!(CompiledStory::validate_caption(&empty_kw, 5000.0).is_err());
    }
}

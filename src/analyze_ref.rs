//! Reference video deconstruction (`stagecut analyze-ref`).
//!
//! Study an inspiring launch film, tutorial, or social reel before authoring — whether from:
//! - Tier 1: A local reference video file (`./reference.mp4`)
//! - Tier 2: A public HTTPS direct media URL or platform link (YouTube, Bilibili, Vimeo)
//!   via public oEmbed metadata + optional user-installed `yt-dlp` bounded study fetch
//! - Tier 3: A real user-authenticated visible browser window recording
//!   (`stagecut record --window <HWND>` -> `stagecut analyze-ref --crop x,y,w,h --auto-crop-bars`)
//!
//! Extracts shot-boundary timestamps, hook duration, editing cadence, dominant color palette,
//! lighting mood, motion energy, beat-to-cut alignment, an optional shot-by-shot visual
//! storyboard contact sheet (`--out-sheet`), and an optional reusable `TemplateSpec` skeleton
//! (`--out-template`).

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use color_quant::NeuQuant;
use image::{imageops, RgbaImage};
use serde::Serialize;
use serde_json::Value;
use tempfile::TempDir;

use crate::audit::FrameSignature;
use crate::media::beats::detect_beats;
use crate::media::{inspect_video, VideoReader};
use crate::project::{EditCommand, TemplateSlot, TemplateSpec};
use crate::qa::render_custom_labeled_sheet;
use crate::scaling::Crop;
use crate::screenplay::{ColorPreset, TransitionKind};

const MAX_REMOTE_VIDEO_BYTES: u64 = 200 * 1024 * 1024;
const OEMBED_LIMIT_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Default)]
pub struct AnalyzeRefOptions {
    /// Local video file path OR public `https://` URL (direct media, YouTube, Bilibili, Vimeo).
    pub source: String,
    /// Optional path to export a reusable `stagecut.template.v1` JSON matching the reference rhythm.
    pub out_template: Option<PathBuf>,
    /// Optional path to export a shot-by-shot midpoint storyboard contact-sheet PNG.
    pub out_sheet: Option<PathBuf>,
    /// Optional crop rectangle (`x,y,width,height`) — isolates a browser video player from chrome/sidebars.
    pub crop: Option<Crop>,
    /// Automatically detect and crop dark letterbox/pillarbox bars from the active video frame.
    pub auto_crop_bars: bool,
    /// Optional analysis window start in milliseconds.
    pub start_ms: Option<i64>,
    /// Optional analysis window end in milliseconds.
    pub end_ms: Option<i64>,
    /// Optional explicit browser name (`chrome`, `edge`, `firefox`, `safari`, `brave`) for
    /// user-installed `yt-dlp --cookies-from-browser` on user-accessible platform URLs.
    pub cookies_from_browser: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferencePlatform {
    LocalFile,
    DirectMediaUrl,
    Youtube,
    Bilibili,
    Vimeo,
    WebVideo,
}

impl ReferencePlatform {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LocalFile => "local_file",
            Self::DirectMediaUrl => "direct_media_url",
            Self::Youtube => "youtube",
            Self::Bilibili => "bilibili",
            Self::Vimeo => "vimeo",
            Self::WebVideo => "web_video",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteRefMetadata {
    pub platform: ReferencePlatform,
    pub url: String,
    pub ingestion_method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefShot {
    pub index: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub duration_ms: i64,
    pub avg_motion_mad: f32,
    pub energy: &'static str,
    pub mean_luma: f32,
    pub contrast: f32,
    pub dominant_hex: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefPacing {
    pub shot_count: usize,
    pub cuts_ms: Vec<i64>,
    pub hook_shot_ms: i64,
    pub avg_shot_ms: i64,
    pub median_shot_ms: i64,
    pub cuts_per_minute: f64,
    pub pacing_style: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefVisualLook {
    pub palette_hex: Vec<String>,
    pub mean_luma: f32,
    pub mean_contrast: f32,
    pub mean_saturation: f32,
    pub temperature: &'static str,
    pub theme_mode: &'static str,
    pub suggested_accent: String,
    pub suggested_color_preset: ColorPreset,
    pub suggested_director_preset: &'static str,
    pub suggested_transition: TransitionKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefAudioRhythm {
    pub bpm: f64,
    pub beat_count: usize,
    pub beat_aligned_cut_ratio: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReferenceAnalysis {
    pub source: String,
    pub platform: ReferencePlatform,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_meta: Option<RemoteRefMetadata>,
    pub dimensions: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_crop: Option<Crop>,
    pub aspect_ratio: &'static str,
    pub duration_ms: f64,
    pub fps: f64,
    pub pacing: RefPacing,
    pub look: RefVisualLook,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_rhythm: Option<RefAudioRhythm>,
    pub shots: Vec<RefShot>,
    pub director_notes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_output: Option<String>,
}

/// Return a share-safe label for a reference source: a URL is reduced to its scheme,
/// host and path (query/fragment stripped), because signed URLs carry access tokens in
/// their query parameters. Local paths are returned unchanged.
pub fn redact_reference_source(source: &str) -> String {
    let trimmed = source.trim();
    if !trimmed.contains("://") {
        return trimmed.to_string();
    }
    let scheme_end = trimmed.find("://").map(|i| i + 3).unwrap_or(0);
    let after_scheme = &trimmed[scheme_end..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let mut out = trimmed[..scheme_end].to_string();
    out.push_str(&after_scheme[..authority_end]);
    if let Some(rest) = after_scheme[authority_end..].strip_prefix('/') {
        let path = rest.split(['?', '#']).next().unwrap_or("");
        if !path.is_empty() {
            out.push('/');
            out.push_str(path);
        }
    }
    out
}

/// Classify a reference input string into a local file path or platform URL.
pub fn classify_reference_source(source: &str) -> ReferencePlatform {
    let trimmed = source.trim();
    let lc = trimmed.to_ascii_lowercase();
    if !(lc.starts_with("https://") || lc.starts_with("http://")) {
        return ReferencePlatform::LocalFile;
    }
    let without_scheme = lc
        .strip_prefix("https://")
        .or_else(|| lc.strip_prefix("http://"))
        .unwrap_or(&lc);
    let host = without_scheme.split('/').next().unwrap_or("");
    let path_only = without_scheme
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");
    if path_only.ends_with(".mp4")
        || path_only.ends_with(".webm")
        || path_only.ends_with(".mov")
        || path_only.ends_with(".m4v")
        || path_only.ends_with(".mkv")
    {
        return ReferencePlatform::DirectMediaUrl;
    }
    if host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "youtu.be"
        || host == "youtube-nocookie.com"
    {
        return ReferencePlatform::Youtube;
    }
    if host == "bilibili.com"
        || host.ends_with(".bilibili.com")
        || host == "b23.tv"
    {
        return ReferencePlatform::Bilibili;
    }
    if host == "vimeo.com" || host.ends_with(".vimeo.com") {
        return ReferencePlatform::Vimeo;
    }
    ReferencePlatform::WebVideo
}

/// Parse `--crop x,y,w,h` into a validated `Crop` struct.
pub fn parse_crop_spec(spec: &str) -> Result<Crop> {
    let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        bail!("Invalid --crop '{spec}': expected `x,y,width,height` (4 non-negative integers)");
    }
    let x: u32 = parts[0].parse().context("Parse crop x")?;
    let y: u32 = parts[1].parse().context("Parse crop y")?;
    let width: u32 = parts[2].parse().context("Parse crop width")?;
    let height: u32 = parts[3].parse().context("Parse crop height")?;
    if width < 16 || height < 16 {
        bail!("Invalid --crop '{spec}': width and height must be >= 16 px");
    }
    Ok(Crop {
        x,
        y,
        width,
        height,
    })
}

/// Detect dark letterbox / pillarbox bars around an active video frame (capped at 30% per edge).
pub fn detect_letterbox_crop(img: &RgbaImage) -> Option<Crop> {
    let w = img.width();
    let h = img.height();
    if w < 64 || h < 64 {
        return None;
    }
    let raw = img.as_raw();
    let stride = (w as usize) * 4;
    let is_dark_pixel = |x: u32, y: u32| -> bool {
        let idx = (y as usize) * stride + (x as usize) * 4;
        let luma = 0.2126 * raw[idx] as f32
            + 0.7152 * raw[idx + 1] as f32
            + 0.0722 * raw[idx + 2] as f32;
        luma < 14.0
    };

    let row_is_bar = |y: u32| -> bool {
        let step = (w / 48).max(1);
        let mut total = 0u32;
        let mut dark = 0u32;
        let mut x = 0;
        while x < w {
            total += 1;
            if is_dark_pixel(x, y) {
                dark += 1;
            }
            x += step;
        }
        total > 0 && dark * 100 >= total * 96
    };

    let col_is_bar = |x: u32| -> bool {
        let step = (h / 36).max(1);
        let mut total = 0u32;
        let mut dark = 0u32;
        let mut y = 0;
        while y < h {
            total += 1;
            if is_dark_pixel(x, y) {
                dark += 1;
            }
            y += step;
        }
        total > 0 && dark * 100 >= total * 96
    };

    let max_v = (h * 3) / 10;
    let max_h = (w * 3) / 10;

    let mut top = 0u32;
    while top < max_v && row_is_bar(top) {
        top += 1;
    }
    let mut bottom = 0u32;
    while bottom < max_v && row_is_bar(h - 1 - bottom) {
        bottom += 1;
    }
    let mut left = 0u32;
    while left < max_h && col_is_bar(left) {
        left += 1;
    }
    let mut right = 0u32;
    while right < max_h && col_is_bar(w - 1 - right) {
        right += 1;
    }

    // Require meaningful symmetric-ish or clear bar thickness (>= 8px) and leave a valid region.
    if top < 8 {
        top = 0;
    }
    if bottom < 8 {
        bottom = 0;
    }
    if left < 8 {
        left = 0;
    }
    if right < 8 {
        right = 0;
    }
    if top == 0 && bottom == 0 && left == 0 && right == 0 {
        return None;
    }
    let cw = w.saturating_sub(left + right);
    let ch = h.saturating_sub(top + bottom);
    if cw < 32 || ch < 32 {
        return None;
    }
    Some(Crop {
        x: left,
        y: top,
        width: cw,
        height: ch,
    })
}

fn crop_frame(img: &RgbaImage, crop: Crop) -> RgbaImage {
    let w = img.width();
    let h = img.height();
    let x = crop.x.min(w.saturating_sub(1));
    let y = crop.y.min(h.saturating_sub(1));
    let cw = crop.width.min(w.saturating_sub(x)).max(1);
    let ch = crop.height.min(h.saturating_sub(y)).max(1);
    imageops::crop_imm(img, x, y, cw, ch).to_image()
}

struct ShotAccum {
    start_ms: f64,
    end_ms: f64,
    frame_count: usize,
    sum_mad: f64,
    sum_luma: f64,
    sum_contrast: f64,
    sum_rgb: [f64; 3],
}

impl ShotAccum {
    fn new(start_ms: f64) -> Self {
        Self {
            start_ms,
            end_ms: start_ms,
            frame_count: 0,
            sum_mad: 0.0,
            sum_luma: 0.0,
            sum_contrast: 0.0,
            sum_rgb: [0.0; 3],
        }
    }

    fn push(&mut self, sig: &FrameSignature, mad: f32) {
        self.end_ms = sig.pts_ms;
        self.frame_count += 1;
        self.sum_mad += mad as f64;
        self.sum_luma += sig.mean_luma as f64;
        self.sum_contrast += sig.contrast as f64;
        for c in 0..3 {
            self.sum_rgb[c] += sig.mean_rgb[c] as f64;
        }
    }

    fn into_shot(self, index: usize, end_ms: f64) -> RefShot {
        let n = self.frame_count.max(1) as f64;
        let avg_mad = (self.sum_mad / n) as f32;
        let energy = classify_motion_energy(avg_mad);
        let r = (self.sum_rgb[0] / n).round().clamp(0.0, 255.0) as u8;
        let g = (self.sum_rgb[1] / n).round().clamp(0.0, 255.0) as u8;
        let b = (self.sum_rgb[2] / n).round().clamp(0.0, 255.0) as u8;
        let start = self.start_ms.round() as i64;
        let end = end_ms.max(self.start_ms).round() as i64;
        RefShot {
            index,
            start_ms: start,
            end_ms: end,
            duration_ms: (end - start).max(1),
            avg_motion_mad: (avg_mad * 100.0).round() / 100.0,
            energy,
            mean_luma: ((self.sum_luma / n) as f32 * 10.0).round() / 10.0,
            contrast: ((self.sum_contrast / n) as f32 * 10.0).round() / 10.0,
            dominant_hex: format!("#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

/// Pure streaming reference analyzer (testable without FFmpeg).
pub struct ReferenceStreamAnalyzer {
    width: u32,
    height: u32,
    fps: f64,
    prev: Option<FrameSignature>,
    last_cut_ms: Option<f64>,
    cuts_ms: Vec<i64>,
    shots: Vec<RefShot>,
    current: Option<ShotAccum>,
    total_frames: usize,
    sum_luma: f64,
    sum_contrast: f64,
    sum_sat: f64,
    sum_rgb: [f64; 3],
    color_samples_rgba: Vec<u8>,
}

impl ReferenceStreamAnalyzer {
    pub fn new(width: u32, height: u32, fps: f64) -> Self {
        Self {
            width,
            height,
            fps: if fps > 0.1 { fps } else { 30.0 },
            prev: None,
            last_cut_ms: None,
            cuts_ms: Vec::new(),
            shots: Vec::new(),
            current: None,
            total_frames: 0,
            sum_luma: 0.0,
            sum_contrast: 0.0,
            sum_sat: 0.0,
            sum_rgb: [0.0; 3],
            color_samples_rgba: Vec::new(),
        }
    }

    pub fn push_frame(&mut self, pts_ms: f64, img: &RgbaImage) {
        let sig = FrameSignature::extract(pts_ms, img);
        self.total_frames += 1;
        self.sum_luma += sig.mean_luma as f64;
        self.sum_contrast += sig.contrast as f64;
        self.sum_sat += sig.mean_saturation as f64;
        for c in 0..3 {
            self.sum_rgb[c] += sig.mean_rgb[c] as f64;
        }

        if (self.total_frames == 1 || self.total_frames % 10 == 0)
            && self.color_samples_rgba.len() < 24_000 * 4
        {
            sample_grid_rgba(img, 16, 9, &mut self.color_samples_rgba);
        }

        let mad = if let Some(prev) = &self.prev {
            let mad = prev.luma_mad(&sig);
            let hl1 = prev.hist_l1(&sig);
            let is_cut = (mad > 20.0 && hl1 > 0.26) || mad > 34.0 || hl1 > 0.85;
            // Ignore frame-0->frame-1 cover-frame jumps (e.g. prepended thumbnail frame at PTS 0)
            // so opening hook duration measures the real first shot.
            if is_cut
                && self.total_frames > 2
                && pts_ms >= 150.0
                && self.last_cut_ms.is_none_or(|lc| pts_ms - lc >= 300.0)
            {
                self.cuts_ms.push(pts_ms.round() as i64);
                self.last_cut_ms = Some(pts_ms);
                if let Some(acc) = self.current.take() {
                    let idx = self.shots.len();
                    self.shots.push(acc.into_shot(idx, pts_ms));
                }
                self.current = Some(ShotAccum::new(pts_ms));
            }
            mad
        } else {
            self.current = Some(ShotAccum::new(pts_ms));
            0.0
        };

        if let Some(acc) = self.current.as_mut() {
            acc.push(&sig, mad);
        }
        self.prev = Some(sig);
    }

    pub fn finalize(
        mut self,
        source: String,
        duration_ms: f64,
        beats_ms: Option<(f64, Vec<i64>)>,
    ) -> ReferenceAnalysis {
        let end_ms = duration_ms.max(self.prev.as_ref().map(|p| p.pts_ms).unwrap_or(0.0));
        if let Some(acc) = self.current.take() {
            let idx = self.shots.len();
            self.shots.push(acc.into_shot(idx, end_ms));
        }

        let shot_count = self.shots.len();
        let hook_shot_ms = self.shots.first().map(|s| s.duration_ms).unwrap_or(0);
        let mut durs: Vec<i64> = self.shots.iter().map(|s| s.duration_ms).collect();
        let avg_shot_ms = if !durs.is_empty() {
            (durs.iter().sum::<i64>() as f64 / durs.len() as f64).round() as i64
        } else {
            0
        };
        durs.sort_unstable();
        let median_shot_ms = if !durs.is_empty() {
            durs[durs.len() / 2]
        } else {
            0
        };
        let dur_min = (end_ms / 60_000.0).max(1e-6);
        let cuts_per_minute = ((self.cuts_ms.len() as f64 / dur_min) * 10.0).round() / 10.0;
        let pacing_style = if median_shot_ms <= 2200 {
            "rapid_hook"
        } else if median_shot_ms <= 5000 {
            "editorial_medium"
        } else {
            "cinematic_slow"
        };

        let n = self.total_frames.max(1) as f64;
        let mean_luma = ((self.sum_luma / n) as f32 * 10.0).round() / 10.0;
        let mean_contrast = ((self.sum_contrast / n) as f32 * 10.0).round() / 10.0;
        let mean_sat = ((self.sum_sat / n) as f32 * 1000.0).round() / 1000.0;
        let mean_r = self.sum_rgb[0] / n;
        let mean_b = self.sum_rgb[2] / n;
        let temperature = if mean_r - mean_b > 12.0 {
            "warm"
        } else if mean_b - mean_r > 12.0 {
            "cool"
        } else {
            "neutral"
        };
        let theme_mode = if mean_luma < 85.0 {
            "dark"
        } else if mean_luma > 165.0 {
            "light"
        } else {
            "balanced"
        };

        let palette_hex = extract_dominant_palette(&self.color_samples_rgba, 5);
        let suggested_accent = pick_accent_hex(&palette_hex, theme_mode);
        let is_vertical = self.height > self.width;
        let aspect_ratio = classify_aspect_ratio(self.width, self.height);

        let (suggested_color_preset, suggested_director_preset, suggested_transition) =
            recommend_style(
                theme_mode,
                temperature,
                mean_sat,
                mean_contrast,
                pacing_style,
                is_vertical,
            );

        let audio_rhythm = beats_ms.map(|(bpm, beats)| {
            let aligned = if self.cuts_ms.is_empty() || beats.is_empty() {
                0.0
            } else {
                let hits = self
                    .cuts_ms
                    .iter()
                    .filter(|&&c| beats.iter().any(|&b| (b - c).abs() <= 130))
                    .count();
                ((hits as f64 / self.cuts_ms.len() as f64) * 1000.0).round() / 1000.0
            };
            RefAudioRhythm {
                bpm: (bpm * 10.0).round() / 10.0,
                beat_count: beats.len(),
                beat_aligned_cut_ratio: aligned,
            }
        });

        let mut director_notes = vec![
            format!(
                "Opening hook holds {:.2}s before the first cut; overall pacing is '{}' (median {:.2}s/shot, {:.1} cuts/min).",
                hook_shot_ms as f64 / 1000.0,
                pacing_style,
                median_shot_ms as f64 / 1000.0,
                cuts_per_minute
            ),
            format!(
                "Visual look is {} & {} (luma {:.0}, contrast {:.0}, sat {:.2}); closest StageCut baseline: preset '{}' + color '{:?}' + transition '{:?}'.",
                theme_mode,
                temperature,
                mean_luma,
                mean_contrast,
                mean_sat,
                suggested_director_preset,
                suggested_color_preset,
                suggested_transition
            ),
        ];
        if let Some(ar) = &audio_rhythm {
            director_notes.push(format!(
                "Audio tempo ~{:.1} BPM ({} beats); {:.0}% of cuts align within ±130ms of a beat.",
                ar.bpm,
                ar.beat_count,
                ar.beat_aligned_cut_ratio * 100.0
            ));
        }

        ReferenceAnalysis {
            source,
            platform: ReferencePlatform::LocalFile,
            remote_meta: None,
            dimensions: [self.width, self.height],
            applied_crop: None,
            aspect_ratio,
            duration_ms: (end_ms * 10.0).round() / 10.0,
            fps: (self.fps * 100.0).round() / 100.0,
            pacing: RefPacing {
                shot_count,
                cuts_ms: self.cuts_ms,
                hook_shot_ms,
                avg_shot_ms,
                median_shot_ms,
                cuts_per_minute,
                pacing_style,
            },
            look: RefVisualLook {
                palette_hex,
                mean_luma,
                mean_contrast,
                mean_saturation: mean_sat,
                temperature,
                theme_mode,
                suggested_accent,
                suggested_color_preset,
                suggested_director_preset,
                suggested_transition,
            },
            audio_rhythm,
            shots: self.shots,
            director_notes,
            sheet_output: None,
            template_output: None,
        }
    }
}

/// Build a reusable `stagecut.template.v1` `TemplateSpec` from a `ReferenceAnalysis` so
/// agents can immediately instantiate a matching `.otiod` timeline with swapped media slots.
pub fn build_reference_template(analysis: &ReferenceAnalysis, id: &str) -> TemplateSpec {
    let mut slots = Vec::new();
    let mut default_ops = Vec::new();

    for (idx, shot) in analysis.shots.iter().take(12).enumerate() {
        let slot_id = format!("shot_{:02}", idx + 1);
        let dur_s = (shot.duration_ms as f64 / 1000.0).clamp(0.4, 15.0);
        slots.push(TemplateSlot {
            slot_id: slot_id.clone(),
            kind: "video".into(),
            required: true,
            description: format!(
                "Shot {} ({:.2}s, {} energy, ref tone {})",
                idx + 1,
                dur_s,
                shot.energy,
                shot.dominant_hex
            ),
            default_value: None,
        });
        default_ops.push(EditCommand::InsertClip {
            track_role: "primary_video".into(),
            before_clip_id: None,
            clip_id: format!("clip_{:02}", idx + 1),
            name: format!("Shot {:02}", idx + 1),
            media_url: format!("{{{{{slot_id}}}}}"),
            start_s: 0.0,
            duration_s: (dur_s * 100.0).round() / 100.0,
            speed: 1.0,
            is_image: false,
        });
    }

    if analysis.shots.len() >= 2 {
        default_ops.push(EditCommand::SetAllTransitions {
            kinds: vec![analysis.look.suggested_transition],
            duration_ms: if analysis.pacing.pacing_style == "rapid_hook" {
                220
            } else {
                300
            },
        });
    }

    default_ops.push(EditCommand::SetColorGrade {
        effect_id: "eff_color_grade".into(),
        enabled: Some(true),
        preset: Some(analysis.look.suggested_color_preset),
        lut_path: None,
        lut_input_space: None,
        reset_lut_input_space: false,
        lut_intensity: Some(0.85),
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
    });

    TemplateSpec {
        schema_version: "stagecut.template.v1".into(),
        id: id.to_string(),
        name: format!("Reference Blueprint: {id}"),
        description: format!(
            "Extracted from {} ({} shots, {}, preset '{}')",
            analysis.source,
            analysis.pacing.shot_count,
            analysis.pacing.pacing_style,
            analysis.look.suggested_director_preset
        ),
        slots,
        default_ops,
    }
}

/// Analyze a local video file (convenience wrapper).
pub fn analyze_reference_video(
    path: &Path,
    out_template: Option<&Path>,
) -> Result<ReferenceAnalysis> {
    analyze_reference_with_options(&AnalyzeRefOptions {
        source: path.to_string_lossy().into_owned(),
        out_template: out_template.map(Path::to_path_buf),
        ..Default::default()
    })
}

/// Analyze a local file OR public HTTPS URL (direct media or YouTube/Bilibili/Vimeo via
/// compliant public metadata + optional user-installed `yt-dlp`) with optional crop,
/// letterbox trim, time slice, shot storyboard PNG (`--out-sheet`), and template export.
pub fn analyze_reference_with_options(opts: &AnalyzeRefOptions) -> Result<ReferenceAnalysis> {
    if let (Some(s), Some(e)) = (opts.start_ms, opts.end_ms) {
        if s < 0 || e <= s {
            bail!("Invalid analysis range: --start-ms ({s}) must be >= 0 and < --end-ms ({e})");
        }
    } else if opts.start_ms.is_some_and(|s| s < 0) || opts.end_ms.is_some_and(|e| e <= 0) {
        bail!("--start-ms must be >= 0 and --end-ms must be > 0");
    }

    let platform = classify_reference_source(&opts.source);
    let _temp_dir: Option<TempDir>;
    let local_video_path: PathBuf;
    let remote_meta: Option<RemoteRefMetadata>;
    // Platform fetches with `--download-sections` produce a file whose frames begin near
    // 0 ms; analyze from the file's own origin rather than the original source offset.
    let mut section_download = false;

    match platform {
        ReferencePlatform::LocalFile => {
            let p = PathBuf::from(&opts.source);
            if !p.exists() {
                bail!("Reference video not found: {}", p.display());
            }
            _temp_dir = None;
            local_video_path = p;
            remote_meta = None;
        }
        ReferencePlatform::DirectMediaUrl => {
            if !opts.source.trim().to_ascii_lowercase().starts_with("https://") {
                bail!("Remote reference URLs must use https://");
            }
            let dir = TempDir::new().context("Create temp dir for remote reference download")?;
            let ext = opts
                .source
                .split('?')
                .next()
                .and_then(|s| Path::new(s).extension())
                .and_then(|e| e.to_str())
                .unwrap_or("mp4");
            let dst = dir.path().join(format!("reference.{ext}"));
            download_direct_media(&opts.source, &dst)?;
            local_video_path = dst;
            remote_meta = Some(RemoteRefMetadata {
                platform,
                url: opts.source.clone(),
                ingestion_method: "https_direct_download",
                title: None,
                author: None,
                thumbnail_url: None,
            });
            _temp_dir = Some(dir);
        }
        ReferencePlatform::Youtube
        | ReferencePlatform::Bilibili
        | ReferencePlatform::Vimeo
        | ReferencePlatform::WebVideo => {
            if !opts.source.trim().to_ascii_lowercase().starts_with("https://") {
                bail!("Remote reference URLs must use https://");
            }
            let oembed = fetch_public_oembed(platform, &opts.source);
            let dir = TempDir::new().context("Create temp dir for reference study fetch")?;
            let fetched = fetch_via_user_ytdlp(
                &opts.source,
                platform,
                dir.path(),
                opts.start_ms,
                opts.end_ms,
                opts.cookies_from_browser.as_deref(),
                oembed.as_ref(),
            )?;
            local_video_path = fetched;
            section_download = opts.start_ms.is_some() || opts.end_ms.is_some();
            remote_meta = Some(RemoteRefMetadata {
                platform,
                url: opts.source.clone(),
                ingestion_method: if opts.cookies_from_browser.is_some() {
                    "yt_dlp_user_browser_session"
                } else {
                    "yt_dlp_public"
                },
                title: oembed.as_ref().and_then(|m| m.title.clone()),
                author: oembed.as_ref().and_then(|m| m.author.clone()),
                thumbnail_url: oembed.as_ref().and_then(|m| m.thumbnail_url.clone()),
            });
            _temp_dir = Some(dir);
        }
    }

    let info = inspect_video(&local_video_path)?;
    if let Some(c) = opts.crop {
        if c.x + c.width > info.width || c.y + c.height > info.height {
            bail!(
                "Requested --crop {},{},{},{} exceeds video dimensions {}x{}",
                c.x,
                c.y,
                c.width,
                c.height,
                info.width,
                info.height
            );
        }
    }

    let mut reader = VideoReader::open(&local_video_path)?;
    let mut resolved_crop: Option<Crop> = opts.crop;
    let mut auto_crop_checked = false;
    let mut analyzer: Option<ReferenceStreamAnalyzer> = None;

    let (slice_start, requested_span) = analysis_window(opts.start_ms, opts.end_ms, section_download);
    let slice_end = if let Some(span) = requested_span {
        slice_start + span
    } else {
        info.duration_ms.max(0.0)
    };
    let mut last_pts_ms = slice_start;

    while let Some((pts_ms, frame)) = reader.next_sequential()? {
        if pts_ms + 1.0 < slice_start {
            continue;
        }
        if requested_span.is_some() && pts_ms > slice_end + 1.0 {
            break;
        }
        if resolved_crop.is_none() && opts.auto_crop_bars && !auto_crop_checked {
            let sig_check = FrameSignature::extract(pts_ms, &frame);
            if sig_check.mean_luma >= 12.0 {
                resolved_crop = detect_letterbox_crop(&frame);
                auto_crop_checked = true;
            }
        }
        let cropped = resolved_crop.map(|c| crop_frame(&frame, c));
        let target_frame = cropped.as_ref().unwrap_or(&frame);
        let an = analyzer.get_or_insert_with(|| {
            ReferenceStreamAnalyzer::new(target_frame.width(), target_frame.height(), info.fps)
        });
        let rel_pts = (pts_ms - slice_start).max(0.0);
        an.push_frame(rel_pts, target_frame);
        last_pts_ms = pts_ms;
    }

    let analyzer = analyzer.ok_or_else(|| anyhow!("No video frames found in selected range"))?;
    let effective_dur = if section_download
        || requested_span.is_some()
        || opts.start_ms.is_some()
    {
        // A start-only window on a full-source file must report the selected tail
        // duration, not the whole source, so the generated template shot length is right.
        (last_pts_ms - slice_start).max(1.0)
    } else {
        info.duration_ms
    };

    let beats = if info.audio_streams > 0 {
        // Beats are detected on the (possibly section-downloaded) file, so they share
        // the same origin as the frames: `slice_start`.
        detect_beats(&local_video_path).ok().map(|b| {
            let shifted: Vec<i64> = b
                .beats_ms
                .into_iter()
                .filter(|&t| {
                    let tf = t as f64;
                    tf >= slice_start && (requested_span.is_none() || tf <= slice_end)
                })
                .map(|t| (t as f64 - slice_start).round() as i64)
                .collect();
            (b.bpm, shifted)
        })
    } else {
        None
    };

    // Reports and exported blueprints are shareable, so never persist the raw URL: signed
    // media URLs carry access tokens in the query string.
    let safe_source = redact_reference_source(&opts.source);
    let mut analysis = analyzer.finalize(safe_source, effective_dur, beats);
    analysis.platform = platform;
    analysis.remote_meta = remote_meta.map(|mut meta| {
        meta.url = redact_reference_source(&meta.url);
        meta.thumbnail_url = meta.thumbnail_url.map(|u| redact_reference_source(&u));
        meta
    });
    analysis.applied_crop = resolved_crop;

    if let Some(sheet_path) = opts.out_sheet.as_deref() {
        render_reference_storyboard_sheet(
            &local_video_path,
            &analysis.shots,
            slice_start,
            resolved_crop,
            sheet_path,
        )?;
        analysis.sheet_output = Some(sheet_path.to_string_lossy().into_owned());
    }

    if let Some(tpl_path) = opts.out_template.as_deref() {
        if tpl_path.exists() {
            bail!(
                "Refusing to overwrite existing template {}",
                tpl_path.display()
            );
        }
        let stem = template_id_stem(tpl_path, &opts.source);
        let tpl = build_reference_template(&analysis, &format!("ref_{stem}"));
        if let Some(parent) = tpl_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            tpl_path,
            format!("{}\n", serde_json::to_string_pretty(&tpl)?),
        )?;
        analysis.template_output = Some(tpl_path.to_string_lossy().into_owned());
    }

    Ok(analysis)
}

fn render_reference_storyboard_sheet(
    video_path: &Path,
    shots: &[RefShot],
    slice_start_ms: f64,
    crop: Option<Crop>,
    out_sheet: &Path,
) -> Result<()> {
    if shots.is_empty() {
        return Ok(());
    }
    // Select up to 12 evenly distributed shots (preserving first and last).
    let selected: Vec<&RefShot> = if shots.len() <= 12 {
        shots.iter().collect()
    } else {
        let mut out = Vec::with_capacity(12);
        for i in 0..12 {
            let idx = (i * (shots.len() - 1)) / 11;
            out.push(&shots[idx]);
        }
        out
    };

    let mut reader = VideoReader::open(video_path)?;
    let mut tiles: Vec<(String, RgbaImage)> = Vec::with_capacity(selected.len());
    for shot in selected {
        let mid_abs = slice_start_ms + (shot.start_ms as f64 + shot.end_ms as f64) * 0.5;
        let raw = reader.frame_at(mid_abs)?;
        let img = match crop {
            Some(c) => crop_frame(raw, c),
            None => raw.clone(),
        };
        let label = format!(
            "S{}  {:.1}s..{:.1}s  {}",
            shot.index + 1,
            shot.start_ms as f64 / 1000.0,
            shot.end_ms as f64 / 1000.0,
            shot.energy
        );
        tiles.push((label, img));
    }
    render_custom_labeled_sheet(&tiles, 480, out_sheet)?;
    Ok(())
}

struct PublicOembed {
    title: Option<String>,
    author: Option<String>,
    thumbnail_url: Option<String>,
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn fetch_public_oembed(platform: ReferencePlatform, url: &str) -> Option<PublicOembed> {
    let encoded = percent_encode_query(url);
    let endpoint = match platform {
        ReferencePlatform::Youtube => {
            format!("https://www.youtube.com/oembed?url={encoded}&format=json")
        }
        ReferencePlatform::Vimeo => {
            format!("https://vimeo.com/api/oembed.json?url={encoded}")
        }
        _ => return None,
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(3)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into();
    let mut resp = agent
        .get(&endpoint)
        .header("User-Agent", "StageCut")
        .call()
        .ok()?;
    let body = resp
        .body_mut()
        .with_config()
        .limit(OEMBED_LIMIT_BYTES)
        .read_to_string()
        .ok()?;
    let json: Value = serde_json::from_str(&body).ok()?;
    Some(PublicOembed {
        title: json.get("title").and_then(Value::as_str).map(String::from),
        author: json
            .get("author_name")
            .and_then(Value::as_str)
            .map(String::from),
        thumbnail_url: json
            .get("thumbnail_url")
            .and_then(Value::as_str)
            .map(String::from),
    })
}

fn download_direct_media(url: &str, dst: &Path) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("User-Agent", "StageCut")
        .call()
        .with_context(|| format!("Download direct reference media {}", redact_reference_source(url)))?;
    let mut reader = resp
        .body_mut()
        .with_config()
        .limit(MAX_REMOTE_VIDEO_BYTES)
        .reader();
    let mut out = File::create_new(dst)?;
    io::copy(&mut reader, &mut out)?;
    Ok(())
}

fn validate_browser_cookie_spec(spec: &str) -> Result<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        bail!("--cookies-from-browser cannot be empty");
    }
    let base = trimmed
        .split([':', '+'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let allowed = [
        "chrome", "edge", "firefox", "safari", "brave", "chromium", "opera", "vivaldi",
    ];
    if !allowed.contains(&base.as_str()) {
        bail!(
            "Unsupported browser '{}' for --cookies-from-browser (expected one of: {})",
            base,
            allowed.join(", ")
        );
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'+' | b'-' | b'_' | b'.' | b' '))
    {
        bail!("Invalid characters in --cookies-from-browser specification");
    }
    Ok(trimmed.to_string())
}

/// Bounded wall-clock limit for user-installed downloader subprocesses. A stalled
/// `--version` probe or fetch must not block analysis forever (or pin the temporary
/// directory that has to be cleaned up on return).
const YTDLP_PROCESS_TIMEOUT: Duration = Duration::from_secs(180);
const YTDLP_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// A Windows job object handle that terminates every member process when dropped. The
/// child is assigned at spawn time so all descendants it later creates inherit membership;
/// terminating the job on timeout therefore reaps the whole tree. Stored as `isize` so the
/// guard remains `Send` (the windows `HANDLE` wraps a raw pointer).
#[cfg(windows)]
struct KillOnCloseJob(isize);

#[cfg(windows)]
impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(self.0 as *mut core::ffi::c_void),
                );
            }
        }
    }
}

#[cfg(windows)]
fn new_kill_on_close_job() -> Option<KillOnCloseJob> {
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    unsafe {
        let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .ok()?;
        Some(KillOnCloseJob(job.0 as isize))
    }
}

#[cfg(windows)]
fn assign_to_job(job: &KillOnCloseJob, pid: u32) {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) else {
            return;
        };
        let _ = AssignProcessToJobObject(HANDLE(job.0 as *mut core::ffi::c_void), process);
        let _ = CloseHandle(process);
    }
}

/// State shared with the worker that reaps a child, so a timed-out process tree can be
/// terminated from the calling thread. On Windows `job` owns the kill-on-close job the
/// child was assigned to at spawn; on Unix `pgid` is the child's process-group id.
struct ChildGuard {
    active: bool,
    #[cfg(windows)]
    job: Option<KillOnCloseJob>,
    #[cfg(unix)]
    pgid: u32,
}

/// Run `cmd` to completion, or terminate its whole process tree and fail after `timeout`.
/// Waiting happens on a worker thread so the deadline also covers a downloader that
/// spawns children and never exits on its own.
fn run_with_timeout(mut cmd: Command, timeout: Duration, label: &str) -> Result<Output> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Isolate the child in a new process group so descendants can be signalled together.
        cmd.process_group(0);
    }
    // `Command::output()` pipes stdout/stderr; `spawn()` inherits them by default. Preserve
    // the piped behavior so callers can read status/stderr after completion.
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    #[cfg(windows)]
    let job = new_kill_on_close_job();

    // On Unix the child lives in its own process group, so a terminal Ctrl-C (which
    // targets the foreground group) would not reach it. Install a handler that forwards
    // cancellation to that group before this CLI exits, otherwise a stalled downloader
    // would be orphaned when the worker enforcing the deadline goes away. The pgid is
    // published only after spawn; before that the handler has nothing to signal.
    #[cfg(unix)]
    let child_pgid = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    #[cfg(unix)]
    let handler_installed = {
        let pgid = child_pgid.clone();
        ctrlc::set_handler(move || {
            let g = pgid.load(std::sync::atomic::Ordering::SeqCst);
            if g > 0 {
                // kill(2) is async-signal-safe; signal the whole isolated group.
                unsafe {
                    libc::kill(-(g as libc::pid_t), libc::SIGTERM);
                }
            }
        })
        .is_ok()
    };

    let child = cmd.spawn().with_context(|| format!("Invoke {label}"))?;
    let pid = child.id();

    #[cfg(windows)]
    if let Some(ref j) = job {
        assign_to_job(j, pid);
    }

    #[cfg(unix)]
    child_pgid.store(pid, std::sync::atomic::Ordering::SeqCst);

    let guard = std::sync::Arc::new(std::sync::Mutex::new(ChildGuard {
        active: true,
        #[cfg(windows)]
        job,
        #[cfg(unix)]
        pgid: pid,
    }));
    let guard_for_kill = guard.clone();

    let (out_tx, out_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Reap the child and collect its output; on success mark it inactive so a timeout
        // racing with completion cannot kill a recycled pid.
        let result = child.wait_with_output();
        if let Ok(mut g) = guard.lock() {
            g.active = false;
        }
        let _ = out_tx.send(result);
    });

    let outcome = match out_rx.recv_timeout(timeout) {
        Ok(result) => result.with_context(|| format!("Wait for {label}")),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            if let Ok(mut g) = guard_for_kill.lock() {
                if g.active {
                    g.active = false;
                    terminate_process_tree(&g, pid);
                }
            }
            bail!(
                "{label} exceeded the {}s deadline and was terminated",
                timeout.as_secs()
            )
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            bail!("{label} worker exited unexpectedly")
        }
    };
    // Disable the forwarded Ctrl-C handler now that the child is gone, so a later
    // signal in this process cannot target a recycled group id.
    #[cfg(unix)]
    if handler_installed {
        child_pgid.store(0, std::sync::atomic::Ordering::SeqCst);
    }
    outcome
}

/// Terminate a timed-out child and all of its descendants.
#[cfg(windows)]
fn terminate_process_tree(guard: &ChildGuard, pid: u32) {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::TerminateJobObject;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};

    if let Some(ref job) = guard.job {
        unsafe {
            let _ = TerminateJobObject(HANDLE(job.0 as *mut core::ffi::c_void), 1);
        }
    } else {
        // Fallback if the job could not be created: terminate the direct child.
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = windows::Win32::System::Threading::TerminateProcess(process, 1);
                let _ = CloseHandle(process);
            }
        }
    }
}

#[cfg(unix)]
fn terminate_process_tree(_guard: &ChildGuard, _pid: u32) {
    // The child is a process-group leader (process_group(0)), so its pid is the group id.
    // A negative pid makes kill(2) signal the whole group, reaping any helper children.
    unsafe {
        libc::kill(-(_pid as libc::pid_t), libc::SIGKILL);
    }
}

fn resolve_ytdlp_bin() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("STAGECUT_YTDLP_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    for name in ["yt-dlp", "yt-dlp.exe"] {
        let mut probe = Command::new(name);
        probe.arg("--version");
        if run_with_timeout(probe, YTDLP_PROBE_TIMEOUT, &format!("{name} --version"))
            .is_ok_and(|o| o.status.success())
        {
            return Some(PathBuf::from(name));
        }
    }
    None
}

fn format_ytdlp_hms(ms: i64) -> String {
    let total_s = (ms.max(0) as f64) / 1000.0;
    let h = (total_s / 3600.0).floor() as u64;
    let m = ((total_s % 3600.0) / 60.0).floor() as u64;
    let s = total_s % 60.0;
    format!("{h:02}:{m:02}:{s:05.2}")
}

/// Resolve the analysis window's time origin. Section-downloaded files begin near 0 ms,
/// so their frames and beats are analyzed from 0 with the requested duration as the span;
/// full-source files use the original source start offset.
fn analysis_window(
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    section_download: bool,
) -> (f64, Option<f64>) {
    let requested_start = start_ms.unwrap_or(0).max(0) as f64;
    let span = end_ms.map(|e| (e as f64 - requested_start).max(0.0));
    if section_download {
        (0.0, span)
    } else {
        (requested_start, span)
    }
}

/// Derive a safe, non-secret, distinct template id stem. The output file name is preferred:
/// different watch URLs share the same redacted path (`/watch`) and would otherwise collide
/// in the library. Fall back to the redacted source only when no output name is available.
fn template_id_stem(out_path: &Path, source: &str) -> String {
    let from_path = out_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let redacted = redact_reference_source(source);
    let id_source = from_path.as_deref().unwrap_or(redacted.as_str());
    id_source.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
}

fn fetch_via_user_ytdlp(
    url: &str,
    platform: ReferencePlatform,
    temp_dir: &Path,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    cookies_from_browser: Option<&str>,
    oembed: Option<&PublicOembed>,
) -> Result<PathBuf> {
    let meta_hint = oembed
        .and_then(|m| m.title.as_deref())
        .map(|t| format!(" (title: \"{t}\")"))
        .unwrap_or_default();

    let Some(ytdlp) = resolve_ytdlp_bin() else {
        let youtube_tip = if platform == ReferencePlatform::Youtube {
            " Or, for public YouTube links with GEMINI_API_KEY configured, pass the URL directly to Gemini's native video understanding API."
        } else {
            ""
        };
        bail!(
            "Platform URL ({}){} requires either user-installed `yt-dlp` on PATH or a visible browser capture. \
             Recommended compliant workflows: \
             (1) Open the video in your real signed-in Chrome/Edge window, capture 15-45s via `stagecut record --window <HWND> -o ref.mp4`, then run `stagecut analyze-ref ref.mp4 --auto-crop-bars --out-sheet shots.png`; \
             (2) Install `yt-dlp` locally (and optionally pass `--cookies-from-browser chrome|edge` for your own non-DRM session).{}",
            platform.as_str(),
            meta_hint,
            youtube_tip
        );
    };

    let out_tmpl = temp_dir.join("ref.%(ext)s");
    let mut cmd = Command::new(&ytdlp);
    cmd.arg("--no-playlist")
        .arg("--max-filesize")
        .arg("200M")
        .arg("-f")
        .arg("best[height<=720][ext=mp4]/best[height<=720]/best")
        .arg("--merge-output-format")
        .arg("mp4")
        .arg("-o")
        .arg(&out_tmpl);

    if start_ms.is_some() || end_ms.is_some() {
        let s = format_ytdlp_hms(start_ms.unwrap_or(0));
        let e = end_ms
            .map(format_ytdlp_hms)
            .unwrap_or_else(|| "inf".to_string());
        cmd.arg("--download-sections").arg(format!("*{s}-{e}"));
    }

    if let Some(browser) = cookies_from_browser {
        let clean = validate_browser_cookie_spec(browser)?;
        cmd.arg("--cookies-from-browser").arg(clean);
    }

    cmd.arg("--").arg(url);

    let output = run_with_timeout(
        cmd,
        YTDLP_PROCESS_TIMEOUT,
        &format!("user-installed {}", ytdlp.display()),
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet = stderr.lines().rev().take(3).collect::<Vec<_>>().join(" | ");
        bail!(
            "Could not fetch reference video from {} via yt-dlp{}: {}. \
             Do not attempt to bypass login/CAPTCHA/DRM; instead open the video in your own visible browser window, record the reference segment with `stagecut record --window <HWND>`, and run `stagecut analyze-ref <capture.mp4> --crop x,y,w,h`.",
            platform.as_str(),
            meta_hint,
            snippet.trim()
        );
    }

    for entry in std::fs::read_dir(temp_dir)? {
        let p = entry?.path();
        if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "m4v") {
                return Ok(p);
            }
        }
    }
    bail!("yt-dlp exited successfully but produced no readable video file in temp directory");
}

fn classify_motion_energy(avg_mad: f32) -> &'static str {
    if avg_mad < 0.6 {
        "static"
    } else if avg_mad < 3.0 {
        "gentle_drift"
    } else if avg_mad < 10.0 {
        "active"
    } else {
        "high_energy"
    }
}

fn classify_aspect_ratio(w: u32, h: u32) -> &'static str {
    if w == 0 || h == 0 {
        return "unknown";
    }
    let ratio = w as f64 / h as f64;
    if (ratio - 16.0 / 9.0).abs() < 0.08 {
        "16:9"
    } else if (ratio - 9.0 / 16.0).abs() < 0.08 {
        "9:16"
    } else if (ratio - 1.0).abs() < 0.08 {
        "1:1"
    } else if (ratio - 4.0 / 3.0).abs() < 0.08 {
        "4:3"
    } else if ratio > 2.0 {
        "ultrawide"
    } else if ratio > 1.0 {
        "landscape"
    } else {
        "portrait"
    }
}

fn recommend_style(
    theme_mode: &str,
    temperature: &str,
    mean_sat: f32,
    mean_contrast: f32,
    pacing_style: &str,
    is_vertical: bool,
) -> (ColorPreset, &'static str, TransitionKind) {
    let transition = match pacing_style {
        "rapid_hook" => TransitionKind::WhipPan,
        "editorial_medium" => TransitionKind::Crossfade,
        _ => TransitionKind::FilmBurnLeak,
    };
    if is_vertical && pacing_style == "rapid_hook" {
        return (ColorPreset::VividPop, "douyin_viral", transition);
    }
    if mean_sat < 0.08 {
        return (ColorPreset::BwFilm, "cinematic_vlog", TransitionKind::Crossfade);
    }
    if theme_mode == "light" {
        return (
            ColorPreset::MobileBrightFilm,
            "apple_clean",
            TransitionKind::SlideLeft,
        );
    }
    if theme_mode == "dark" && mean_contrast > 52.0 && mean_sat > 0.35 {
        return (
            ColorPreset::ValorantGraphic,
            "valorant_stylized",
            TransitionKind::DiagonalSlash,
        );
    }
    if temperature == "warm" {
        return (ColorPreset::CinematicTealOrange, "cinematic_vlog", transition);
    }
    if theme_mode == "dark" {
        return (ColorPreset::NaturalCinema, "tech_dark", transition);
    }
    (
        ColorPreset::NaturalCinema,
        "wechat_friends_vlog",
        transition,
    )
}

fn sample_grid_rgba(img: &RgbaImage, cols: usize, rows: usize, out: &mut Vec<u8>) {
    let w = img.width().max(1) as usize;
    let h = img.height().max(1) as usize;
    let raw = img.as_raw();
    for gy in 0..rows {
        let sy = (((gy * 2 + 1) * h) / (rows * 2)).min(h - 1);
        for gx in 0..cols {
            let sx = (((gx * 2 + 1) * w) / (cols * 2)).min(w - 1);
            let idx = (sy * w + sx) * 4;
            out.extend_from_slice(&raw[idx..idx + 4]);
        }
    }
}

fn extract_dominant_palette(rgba: &[u8], count: usize) -> Vec<String> {
    if rgba.len() < 16 {
        return vec!["#4a8fff".into()];
    }
    let nq = NeuQuant::new(10, count.clamp(2, 16), rgba);
    let cmap = nq.color_map_rgba();
    let mut colors = Vec::new();
    for chunk in cmap.chunks_exact(4) {
        let hex = format!("#{:02x}{:02x}{:02x}", chunk[0], chunk[1], chunk[2]);
        if !colors.contains(&hex) {
            colors.push(hex);
        }
    }
    colors.truncate(count);
    colors
}

fn pick_accent_hex(palette: &[String], theme_mode: &str) -> String {
    let fallback = if theme_mode == "light" {
        "#2563eb"
    } else {
        "#4a8fff"
    };
    let mut best: Option<String> = None;
    let mut best_score = 0.08_f32;
    for hex in palette {
        if let Ok([r, g, b]) = crate::screenplay::parse_hex_color(hex) {
            let max_c = r.max(g).max(b) as f32;
            let min_c = r.min(g).min(b) as f32;
            let sat = if max_c > 1.0 {
                (max_c - min_c) / max_c
            } else {
                0.0
            };
            let luma = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
            if sat < 0.16 || luma < 0.22 || luma > 0.90 {
                continue;
            }
            let score = sat * (1.0 - (luma - 0.55).abs());
            if score > best_score {
                best_score = score;
                best = Some(hex.clone());
            }
        }
    }
    best.unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn hanging_command_is_killed_at_the_deadline() {
        // A command that never exits on its own must be terminated so a stalled platform
        // fetch cannot pin the analysis (or its temporary directory) forever.
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            c
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30"]);
            c
        };

        let started = std::time::Instant::now();
        let result = run_with_timeout(cmd, Duration::from_millis(300), "hanging test command");
        let elapsed = started.elapsed();

        assert!(result.is_err(), "a hanging command must hit the deadline");
        assert!(
            elapsed < Duration::from_secs(5),
            "deadline should terminate the child promptly, took {elapsed:?}"
        );
    }

    #[test]
    fn fast_command_returns_its_output() {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo stagecut-ok"]);
            c
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", "echo stagecut-ok"]);
            c
        };

        let out = run_with_timeout(cmd, Duration::from_secs(5), "fast test command")
            .expect("a fast command must complete before the deadline");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("stagecut-ok"));
    }

    #[test]
    fn redacts_url_credentials_from_shareable_labels() {
        assert_eq!(
            redact_reference_source("https://cdn.example.com/media/hero.mp4?sig=secret123&x=1"),
            "https://cdn.example.com/media/hero.mp4"
        );
        assert_eq!(
            redact_reference_source("https://example.com/watch?v=abc#frag"),
            "https://example.com/watch"
        );
        assert_eq!(redact_reference_source("./local/ref.mp4"), "./local/ref.mp4");
    }

    #[test]
    fn section_download_uses_the_file_time_origin() {
        // A 30-40 s platform section is downloaded as a file starting near 0 ms.
        assert_eq!(
            analysis_window(Some(30_000), Some(40_000), true),
            (0.0, Some(10_000.0))
        );
        // A local full-source slice keeps the original start offset.
        assert_eq!(
            analysis_window(Some(30_000), Some(40_000), false),
            (30_000.0, Some(10_000.0))
        );
        assert_eq!(analysis_window(None, None, false), (0.0, None));
    }

    #[test]
    fn template_ids_stay_distinct_after_url_redaction() {
        // Two different watch URLs both redact to ".../watch"; the caller-chosen output
        // file name keeps their library ids distinct without restoring the token query.
        let url_a = "https://www.youtube.com/watch?v=secret-token-a";
        let url_b = "https://www.youtube.com/watch?v=secret-token-b";
        let a = template_id_stem(Path::new("out/hero_launch.json"), url_a);
        let b = template_id_stem(Path::new("out/villain_launch.json"), url_b);
        assert_ne!(a, b);
        assert_eq!(a, "hero_launch");
        assert_eq!(b, "villain_launch");
        assert!(!a.contains("secret"), "id must not leak query data");
    }

    #[test]
    fn classifies_reference_platforms_and_parses_crop_and_bars() {
        assert_eq!(
            classify_reference_source("./local/ref.mp4"),
            ReferencePlatform::LocalFile
        );
        assert_eq!(
            classify_reference_source("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ReferencePlatform::Youtube
        );
        assert_eq!(
            classify_reference_source("https://youtu.be/abc123"),
            ReferencePlatform::Youtube
        );
        assert_eq!(
            classify_reference_source("https://www.bilibili.com/video/BV1xx411c7mD"),
            ReferencePlatform::Bilibili
        );
        assert_eq!(
            classify_reference_source("https://vimeo.com/123456789"),
            ReferencePlatform::Vimeo
        );
        assert_eq!(
            classify_reference_source("https://cdn.example.com/demos/launch.mp4?token=1"),
            ReferencePlatform::DirectMediaUrl
        );

        let crop = parse_crop_spec("120,80,960,540").unwrap();
        assert_eq!(
            crop,
            Crop {
                x: 120,
                y: 80,
                width: 960,
                height: 540
            }
        );
        assert!(parse_crop_spec("10,20,30").is_err());

        // Letterboxed 320x180 frame with 24px black bars top & bottom
        let mut lb = RgbaImage::from_pixel(320, 180, Rgba([0, 0, 0, 255]));
        for y in 24..156 {
            for x in 0..320 {
                lb.put_pixel(x, y, Rgba([90, 140, 210, 255]));
            }
        }
        let detected = detect_letterbox_crop(&lb).expect("expected letterbox detection");
        assert_eq!(detected.y, 24);
        assert_eq!(detected.height, 132);
        assert_eq!(detected.width, 320);

        assert!(validate_browser_cookie_spec("chrome").is_ok());
        assert!(validate_browser_cookie_spec("edge:Profile 1").is_ok());
        assert!(validate_browser_cookie_spec("unknown").is_err());
        assert!(validate_browser_cookie_spec("chrome;rm -rf").is_err());
    }

    #[test]
    fn analyzes_shots_pacing_palette_and_builds_template() {
        let mut an = ReferenceStreamAnalyzer::new(1280, 720, 10.0);
        let shot1 = RgbaImage::from_pixel(160, 90, Rgba([18, 28, 52, 255]));
        let shot2 = RgbaImage::from_pixel(160, 90, Rgba([230, 140, 40, 255]));
        let shot3 = RgbaImage::from_pixel(160, 90, Rgba([30, 180, 160, 255]));

        for i in 0..15 {
            an.push_frame(i as f64 * 100.0, &shot1);
        }
        for i in 15..35 {
            an.push_frame(i as f64 * 100.0, &shot2);
        }
        for i in 35..50 {
            an.push_frame(i as f64 * 100.0, &shot3);
        }

        let report = an.finalize(
            "ref.mp4".into(),
            5000.0,
            Some((120.0, vec![500, 1000, 1500, 2000, 2500, 3000, 3500, 4000])),
        );
        assert_eq!(report.aspect_ratio, "16:9");
        assert_eq!(report.pacing.shot_count, 3);
        assert_eq!(report.pacing.cuts_ms.len(), 2);
        assert!(!report.look.palette_hex.is_empty());
        let ar = report.audio_rhythm.as_ref().unwrap();
        assert!((ar.beat_aligned_cut_ratio - 1.0).abs() < 1e-6);

        let tpl = build_reference_template(&report, "launch_ref");
        assert_eq!(tpl.schema_version, "stagecut.template.v1");
        assert_eq!(tpl.slots.len(), 3);
    }
}

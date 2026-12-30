//! Automatic beat-synced multi-clip vlog and social short screenplay assembler.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::media::{beats::detect_beats, inspect_video};
use crate::screenplay::{
    BgmConfig, CaptionStyle, CardSpec, ColorGrade, ColorPreset, Cover, Edit, FitMode, KenBurnsSpec,
    Recording, Render, RenderPreset, Scene, Screenplay, SfxConfig, SoundConfig, Style, TimedCard,
    TransitionKind, TransitionSpec, WatermarkPosition,
};

#[derive(Debug, Clone)]
pub struct VlogAssembleOptions {
    pub input_dir: Option<PathBuf>,
    pub inputs: Vec<PathBuf>,
    pub output: PathBuf,
    pub bgm: Option<PathBuf>,
    pub preset: RenderPreset,
    pub look: ColorPreset,
    pub title: Option<String>,
    pub location: Option<String>,
    pub target_duration_ms: Option<i64>,
    pub fps: u32,
}

#[derive(Debug, Serialize)]
pub struct VlogAssembleReport {
    pub output: String,
    pub preset: RenderPreset,
    pub look: ColorPreset,
    pub dimensions: [u32; 2],
    pub scenes: usize,
    pub total_duration_ms: i64,
    pub detected_bpm: Option<f64>,
    pub beats_used: usize,
}

pub fn assemble_vlog(opts: &VlogAssembleOptions) -> Result<VlogAssembleReport> {
    if opts.output.exists() {
        bail!(
            "Refusing to overwrite existing screenplay {}",
            opts.output.display()
        );
    }

    let mut media_files = opts.inputs.clone();
    if let Some(dir) = &opts.input_dir {
        if !dir.is_dir() {
            bail!("Input directory does not exist: {}", dir.display());
        }
        let mut discovered: Vec<PathBuf> = fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_file() && is_supported_media(p))
            .collect();
        discovered.sort();
        media_files.extend(discovered);
    }

    if media_files.is_empty() {
        bail!("No video or image files found for vlog assembly");
    }

    let out_dir = opts
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !out_dir.exists() {
        fs::create_dir_all(out_dir)?;
    }

    let beat_report = if let Some(bgm_path) = &opts.bgm {
        Some(detect_beats(bgm_path)?)
    } else {
        None
    };

    let (out_w, out_h) = opts.preset.dimensions();
    let is_vertical = opts.preset.is_vertical_social();
    let beat_ms = beat_report
        .as_ref()
        .map(|b| b.beat_interval_ms)
        .unwrap_or(500.0);

    // 4 beats per shot gives ~1.6-2.4s rhythmic vlog cuts (classic Douyin / TikTok pacing)
    let default_shot_ms = (beat_ms * 4.0).round().clamp(1200.0, 3200.0) as i64;
    let total_budget_ms = opts
        .target_duration_ms
        .unwrap_or((media_files.len() as i64 * default_shot_ms + 3000).min(45_000));

    let mut sources: BTreeMap<String, Recording> = BTreeMap::new();
    let mut scenes: Vec<Scene> = Vec::new();
    let mut cards: Vec<TimedCard> = Vec::new();
    let mut cur_story_ms = 0_i64;

    if let Some(title) = opts
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dur = (beat_ms * 4.0).round().clamp(1400.0, 2400.0) as i64;
        scenes.push(Scene::Card {
            duration_ms: dur,
            card: CardSpec::TitleCard {
                title: title.to_string(),
                subtitle: opts.location.clone(),
                eyebrow: Some(if is_vertical {
                    "TRAVEL VLOG".to_string()
                } else {
                    "HIGHLIGHTS".to_string()
                }),
                logo: None,
            },
            transition_in: None,
            voiceover: None,
        });
        cur_story_ms += dur;
    }

    let transition_cycle = [
        TransitionKind::Crossfade,
        TransitionKind::FilmBurnLeak,
        TransitionKind::WhipPan,
        TransitionKind::ZoomThrough,
    ];

    let kb_cycle = [
        KenBurnsSpec::ZoomIn,
        KenBurnsSpec::PanRight,
        KenBurnsSpec::ZoomOut,
        KenBurnsSpec::PanLeft,
    ];

    let remaining_after_outro = (total_budget_ms - cur_story_ms - 1800).max(1200);
    let per_item_ms = (remaining_after_outro / media_files.len() as i64).clamp(1100, 4000);
    // Snap per_item_ms to nearest beat multiple
    let snapped_shot_ms = snap_to_beat_interval(
        per_item_ms,
        beat_report.as_ref().map(|b| b.beat_interval_ms),
    );

    for (idx, path) in media_files.iter().enumerate() {
        let rel = make_relative(out_dir, path);
        let transition_in = if scenes.is_empty() {
            None
        } else {
            Some(TransitionSpec {
                kind: transition_cycle[idx % transition_cycle.len()],
                duration_ms: if idx % 2 == 1 { 260 } else { 320 },
                softness: None,
                motion_blur: None,
                cubic_zoom_easing: false,
            })
        };

        if is_image_file(path) {
            let (iw, ih) = image::image_dimensions(path)
                .with_context(|| format!("Read image dimensions {}", path.display()))?;
            let fit_mode = choose_fit_mode(iw, ih, out_w, out_h);
            scenes.push(Scene::Image {
                path: rel,
                duration_ms: snapped_shot_ms,
                fit_mode,
                ken_burns: Some(kb_cycle[idx % kb_cycle.len()]),
                color: None,
                stylize: None,
                transition_in,
                voiceover: None,
                vibe: None,
            });
            cur_story_ms += snapped_shot_ms;
        } else {
            let info = inspect_video(path)?;
            let key = format!("clip_{}", idx + 1);
            let fit_mode = choose_fit_mode(info.width, info.height, out_w, out_h);
            let dur_i = info.duration_ms.floor() as i64;
            let take_ms = snapped_shot_ms.min(dur_i).max(500);
            let start_ms = if dur_i > take_ms + 600 {
                // Skip initial 300ms stabilization frame
                300
            } else {
                0
            };
            let end_ms = (start_ms + take_ms).min(dur_i);
            sources.insert(
                key.clone(),
                Recording {
                    path: rel,
                    platform: None,
                    dimensions: None,
                    events: Vec::new(),
                },
            );
            scenes.push(Scene::Clip {
                source: key,
                crop: None,
                camera: Vec::new(),
                start_ms,
                end_ms,
                speed: 1.0,
                speed_ramp: None,
                fit_mode,
                ken_burns: None,
                color: None,
                stylize: None,
                audio_gain: if opts.bgm.is_some() { 0.35 } else { 1.0 },
                transition_in,
                voiceover: None,
                vibe: None,
            });
            cur_story_ms += end_ms - start_ms;
        }
    }

    if let Some(loc) = opts
        .location
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if cur_story_ms > 2400 {
            cards.push(TimedCard {
                start_ms: if opts.title.is_some() { 1800 } else { 300 },
                end_ms: (cur_story_ms - 600).min(if opts.title.is_some() { 5400 } else { 3800 }),
                card: CardSpec::VlogStamp {
                    location: loc.to_string(),
                    date: Some("2026".to_string()),
                    rec_badge: true,
                    position: WatermarkPosition::TopLeft,
                },
            });
        }
    }

    let bgm_cfg = opts.bgm.as_ref().map(|p| BgmConfig {
        path: make_relative(out_dir, p),
        gain: 0.55,
        duck_db: -14.0,
        loop_audio: true,
        fade_in_ms: 350,
        fade_out_ms: 600,
    });

    let color = if opts.look != ColorPreset::None {
        let (vig, grain) = match opts.look {
            ColorPreset::MobileBrightFilm | ColorPreset::NaturalCinema => (0.06, 0.04),
            _ => (0.14, 0.08),
        };
        Some(ColorGrade {
            preset: opts.look,
            vignette: vig,
            grain,
            ..ColorGrade::default()
        })
    } else {
        None
    };

    let screenplay = Screenplay {
        version: 1,
        recording: Recording::default(),
        matting: None,
        edit: Edit {
            crop: None,
            backdrop: None,
            clips: Vec::new(),
            audio: None,
            audio_polish: None,
            cover: Cover {
                at_ms: (cur_story_ms / 3).min(cur_story_ms.saturating_sub(1)),
            },
            camera: Vec::new(),
            captions: Vec::new(),
            chapters: Vec::new(),
            highlights: Vec::new(),
            guidekit: Vec::new(),
            spotlights: Vec::new(),
            magnifiers: Vec::new(),
            redactions: Vec::new(),
            graphics: Vec::new(),
            luts: Vec::new(),
            watermark: None,
            insets: Vec::new(),
            style: Style {
                caption_position: crate::screenplay::CaptionPosition::Auto,
                caption_theme: crate::screenplay::CaptionTheme::Auto,
                caption_style: if is_vertical {
                    CaptionStyle::BoldPop
                } else {
                    CaptionStyle::Pill
                },
                ..Style::default()
            },
            fade_in_ms: Some(280),
            fade_out_ms: Some(420),
            clip_transitions: Vec::new(),
            camera_auto: None,
            color,
            stylize: None,
            cards,
            sound: Some(SoundConfig {
                sfx: Some(SfxConfig {
                    clicks: false,
                    keystrokes: false,
                    transitions: true,
                    gain: 0.35,
                }),
                bgm: bgm_cfg,
            }),
            sources,
            scenes,
        },
        render: Render {
            preset: Some(opts.preset),
            width: None,
            height: None,
            fps: opts.fps.clamp(15, crate::screenplay::MAX_FPS),
            fit: true,
            loop_crossfade_ms: None,
        },
    };

    let mut tmp = tempfile::NamedTempFile::new_in(out_dir)?;
    serde_json::to_writer_pretty(&mut tmp, &screenplay)?;
    tmp.persist_noclobber(&opts.output).map_err(|e| {
        anyhow::anyhow!("Persist screenplay {}: {}", opts.output.display(), e.error)
    })?;

    Ok(VlogAssembleReport {
        output: opts.output.to_string_lossy().into_owned(),
        preset: opts.preset,
        look: opts.look,
        dimensions: [out_w, out_h],
        scenes: screenplay.edit.scenes.len(),
        total_duration_ms: cur_story_ms,
        detected_bpm: beat_report.as_ref().map(|b| b.bpm),
        beats_used: beat_report.map_or(0, |b| b.beats_ms.len()),
    })
}

fn snap_to_beat_interval(target_ms: i64, beat_interval_ms: Option<f64>) -> i64 {
    let Some(interval) = beat_interval_ms else {
        return target_ms;
    };
    if interval <= 50.0 {
        return target_ms;
    }
    let beats = (target_ms as f64 / interval).round().max(2.0);
    (beats * interval).round().clamp(900.0, 5000.0) as i64
}

fn choose_fit_mode(src_w: u32, src_h: u32, out_w: u32, out_h: u32) -> FitMode {
    let src_landscape = src_w >= src_h;
    let out_landscape = out_w >= out_h;
    if src_landscape == out_landscape {
        FitMode::Cover
    } else {
        // Mixed orientation (e.g. horizontal travel footage inside 9:16 Douyin/TikTok):
        // BlurFill avoids aggressive horizontal cropping while keeping full-bleed motion.
        FitMode::BlurFill
    }
}

fn is_supported_media(p: &Path) -> bool {
    is_image_file(p) || is_video_file(p)
}

fn is_image_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
    )
}

fn is_video_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("mp4" | "mov" | "webm" | "mkv")
    )
}

fn make_relative(base: &Path, target: &Path) -> String {
    let abs_base = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let abs_target = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if let Ok(rel) = abs_target.strip_prefix(&abs_base) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        abs_target.to_string_lossy().replace('\\', "/")
    }
}

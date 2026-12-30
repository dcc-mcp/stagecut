use std::fs;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use tempfile::Builder;

use crate::compositor::{append_screenshot_caption_with_fonts, apply_screenshot_highlights};
use crate::effects::{apply_masks, Mask};
use crate::fonts::FontChain;
use crate::screenplay::{parse_hex_color, Rect, RedactionStyle};

const MAX_CAPTION_CHARS: usize = 512;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotations {
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub highlights: Vec<Rect>,
    #[serde(default)]
    pub redactions: Vec<ScreenshotRedaction>,
    /// Optional GuideKit marks (hand-drawn Beer-Lambert wet ink, chisel highlights, 8-handle marquees, platters).
    #[serde(default)]
    pub marks: Vec<serde_json::Value>,
    #[serde(default)]
    pub ink_style: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub elapsed_s: Option<f64>,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub font_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ScreenshotRedaction {
    Legacy(Rect),
    Styled {
        rect: Rect,
        style: RedactionStyle,
        strength: Option<u32>,
    },
}

impl ScreenshotRedaction {
    fn mask(self) -> Mask {
        match self {
            Self::Legacy(rect) => Mask {
                rect,
                style: RedactionStyle::Frosted,
                strength: None,
            },
            Self::Styled {
                rect,
                style,
                strength,
            } => Mask {
                rect,
                style,
                strength,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AnnotateReport {
    pub dimensions: [u32; 2],
    pub mime_type: String,
    pub output: String,
}

pub fn annotate_screenshot(
    input_path: &Path,
    annotations_path: &Path,
    output_path: &Path,
) -> Result<AnnotateReport> {
    validate_png_output_path(output_path)?;

    let raw_ann = fs::read_to_string(annotations_path).context("Read screenshot annotations")?;
    let trimmed = raw_ann.strip_prefix('\u{feff}').unwrap_or(&raw_ann);
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let ann: Annotations =
        serde_path_to_error::deserialize(&mut de).context("Read screenshot annotations")?;
    de.end()
        .context("Trailing data after screenshot annotations")?;

    if let Some(ref accent) = ann.accent {
        let _ = parse_hex_color(accent)?;
    }

    let mut img = image::open(input_path)
        .context("Decode PNG screenshot")?
        .to_rgba8();
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        bail!("Invalid screenshot dimensions");
    }

    for (i, r) in ann.highlights.iter().enumerate() {
        validate_screenshot_rect("highlights", i, *r, w, h)?;
    }
    let masks = ann
        .redactions
        .iter()
        .copied()
        .map(ScreenshotRedaction::mask);
    for (i, mask) in masks.clone().enumerate() {
        validate_screenshot_rect("redactions", i, mask.rect, w, h)?;
        mask.style
            .validate_strength(mask.strength)
            .with_context(|| format!("redactions[{i}]"))?;
    }

    apply_screenshot_highlights(&mut img, &ann.highlights)?;
    apply_masks(&mut img, masks);

    let font_path_buf = ann
        .font_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| {
            let path = Path::new(p);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                annotations_path
                    .parent()
                    .filter(|d| !d.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .join(path)
            }
        });

    if !ann.marks.is_empty() {
        let fonts = FontChain::with_custom_font(font_path_buf.as_deref())?;
        crate::guidekit_layer::render_guidekit_marks_onto_image(
            &mut img,
            &ann.marks,
            ann.ink_style.as_deref(),
            ann.theme.as_deref(),
            ann.elapsed_s,
            &fonts,
        )?;
    }

    let final_img = if let Some(ref caption) = ann.caption {
        let trimmed_cap = caption.trim();
        if trimmed_cap.chars().count() > MAX_CAPTION_CHARS {
            bail!("Caption must be at most 512 characters");
        }
        if !trimmed_cap.is_empty() {
            let fonts = FontChain::with_custom_font(font_path_buf.as_deref())?;
            append_screenshot_caption_with_fonts(&img, trimmed_cap, &fonts)?
        } else {
            img
        }
    } else {
        img
    };

    save_png_no_overwrite(&final_img, output_path)?;

    Ok(AnnotateReport {
        dimensions: [final_img.width(), final_img.height()],
        mime_type: "image/png".to_string(),
        output: output_path.to_string_lossy().into_owned(),
    })
}

fn validate_screenshot_rect(field: &str, idx: usize, r: Rect, w: u32, h: u32) -> Result<()> {
    if !r.x.is_finite()
        || !r.y.is_finite()
        || !r.width.is_finite()
        || !r.height.is_finite()
        || r.x < 0.0
        || r.y < 0.0
        || r.width <= 0.0
        || r.height <= 0.0
        || r.x + r.width > w as f64
        || r.y + r.height > h as f64
    {
        bail!("{field}[{idx}] must be a pixel rectangle inside the screenshot");
    }
    Ok(())
}

fn resolve_png_parent(output: &Path) -> &Path {
    output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub fn validate_png_output_path(output: &Path) -> Result<()> {
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if ext.as_deref() != Some("png") {
        bail!("Output path must end in .png");
    }
    if output.exists() {
        bail!("Output already exists: {}", output.display());
    }
    let parent = resolve_png_parent(output);
    if !parent.is_dir() {
        bail!("Missing PNG output directory");
    }
    Ok(())
}

pub fn save_png_no_overwrite(img: &RgbaImage, output: &Path) -> Result<()> {
    let parent = resolve_png_parent(output);
    let tmp = Builder::new()
        .prefix(".stagecut-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    img.save_with_format(tmp.path(), ImageFormat::Png)?;
    tmp.persist_noclobber(output)
        .map_err(|e| anyhow!("Save PNG without overwriting: {}", e.error))?;
    Ok(())
}

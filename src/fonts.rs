//! Deterministic font chain with embedded DejaVu Sans, system CJK fallback,
//! monospace fallback, and custom font loading.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use fontdb::{Database, Query, Source};
use fontdue::{Font, FontSettings};
use image::RgbaImage;

static DEJAVU_BYTES: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
static EMBEDDED_FONT: OnceLock<Font> = OnceLock::new();
static DEFAULT_CHAIN: OnceLock<FontChain> = OnceLock::new();
static MONO_CHAIN: OnceLock<FontChain> = OnceLock::new();
static EDITORIAL_CHAIN: OnceLock<FontChain> = OnceLock::new();
static HUMANIST_CHAIN: OnceLock<FontChain> = OnceLock::new();

pub fn embedded_font() -> &'static Font {
    EMBEDDED_FONT.get_or_init(|| {
        Font::from_bytes(DEJAVU_BYTES, FontSettings::default())
            .expect("embedded DejaVuSans.ttf must parse cleanly")
    })
}

/// Ordered fallback chain of parsed `fontdue::Font` faces.
#[derive(Clone)]
pub struct FontChain {
    fonts: Arc<Vec<Font>>,
}

impl std::fmt::Debug for FontChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontChain")
            .field("count", &self.fonts.len())
            .finish()
    }
}

impl FontChain {
    pub fn default_ui() -> &'static Self {
        DEFAULT_CHAIN.get_or_init(Self::build_default_ui)
    }

    pub fn default_mono() -> &'static Self {
        MONO_CHAIN.get_or_init(Self::build_default_mono)
    }

    pub fn for_pairing(
        pairing: crate::screenplay::FontPairing,
        custom_path: Option<&Path>,
    ) -> Result<Self> {
        let base = match pairing {
            crate::screenplay::FontPairing::DefaultUi => Self::default_ui(),
            crate::screenplay::FontPairing::TechnicalMono => Self::default_mono(),
            crate::screenplay::FontPairing::EditorialSans => {
                EDITORIAL_CHAIN.get_or_init(Self::build_editorial_sans)
            }
            crate::screenplay::FontPairing::HumanistClean => {
                HUMANIST_CHAIN.get_or_init(Self::build_humanist_clean)
            }
        };
        let Some(p) = custom_path else {
            return Ok(base.clone());
        };
        let bytes =
            fs::read(p).with_context(|| format!("Failed to read custom font {}", p.display()))?;
        let custom = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("Failed to parse custom font {}: {e}", p.display()))?;
        let mut fonts = Vec::with_capacity(base.fonts.len() + 1);
        fonts.push(custom);
        fonts.extend(base.fonts.iter().cloned());
        Ok(Self {
            fonts: Arc::new(fonts),
        })
    }

    fn build_editorial_sans() -> Self {
        let mut fonts = Vec::new();
        let mut db = Database::new();
        db.load_system_fonts();
        let families = [
            "Inter",
            "Helvetica Neue",
            "Segoe UI",
            "SF Pro Display",
            "Liberation Sans",
            "Arial",
        ];
        load_families_into(&db, &families, &mut fonts);
        fonts.extend(Self::default_ui().fonts.iter().cloned());
        Self {
            fonts: Arc::new(fonts),
        }
    }

    fn build_humanist_clean() -> Self {
        let mut fonts = Vec::new();
        let mut db = Database::new();
        db.load_system_fonts();
        let families = [
            "Calibri",
            "Avenir Next",
            "Noto Sans",
            "Open Sans",
            "Segoe UI Variable Text",
            "Verdana",
        ];
        load_families_into(&db, &families, &mut fonts);
        fonts.extend(Self::default_ui().fonts.iter().cloned());
        Self {
            fonts: Arc::new(fonts),
        }
    }

    pub fn loaded_font_count(&self) -> usize {
        self.fonts.len()
    }

    pub fn with_custom_font(path: Option<&Path>) -> Result<Self> {
        let base = Self::default_ui();
        let Some(p) = path else {
            return Ok(base.clone());
        };
        let bytes =
            fs::read(p).with_context(|| format!("Failed to read custom font {}", p.display()))?;
        let custom = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| anyhow::anyhow!("Failed to parse custom font {}: {e}", p.display()))?;
        let mut fonts = Vec::with_capacity(base.fonts.len() + 1);
        fonts.push(custom);
        fonts.extend(base.fonts.iter().cloned());
        Ok(Self {
            fonts: Arc::new(fonts),
        })
    }

    fn build_default_ui() -> Self {
        let mut fonts = vec![embedded_font().clone()];
        let mut db = Database::new();
        db.load_system_fonts();
        let families = [
            "Microsoft YaHei",
            "Microsoft YaHei UI",
            "PingFang SC",
            "Hiragino Sans GB",
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "Source Han Sans SC",
            "WenQuanYi Micro Hei",
            "SimHei",
            "Yu Gothic",
            "Meiryo",
            "Malgun Gothic",
            "Segoe UI Symbol",
            "Apple Color Emoji",
        ];
        load_families_into(&db, &families, &mut fonts);
        Self {
            fonts: Arc::new(fonts),
        }
    }

    fn build_default_mono() -> Self {
        let mut fonts = Vec::new();
        let mut db = Database::new();
        db.load_system_fonts();
        let mono_families = [
            "JetBrains Mono",
            "Cascadia Mono",
            "Cascadia Code",
            "Consolas",
            "Menlo",
            "SF Mono",
            "DejaVu Sans Mono",
            "Ubuntu Mono",
            "Liberation Mono",
            "Courier New",
        ];
        load_families_into(&db, &mono_families, &mut fonts);
        // Append the UI chain (embedded DejaVu Sans + CJK fallback) so CJK inside
        // terminals and code cards still renders cleanly.
        fonts.extend(Self::default_ui().fonts.iter().cloned());
        Self {
            fonts: Arc::new(fonts),
        }
    }

    pub fn primary(&self) -> &Font {
        &self.fonts[0]
    }

    /// Select the first font in the chain that contains a glyph for `ch`.
    pub fn resolve_font(&self, ch: char) -> &Font {
        if ch.is_control() {
            return &self.fonts[0];
        }
        // Prefer primary (DejaVu Sans / custom / mono) when it has a glyph,
        // except for wide CJK ranges where system CJK fonts are sharper if DejaVu lacks them.
        for font in self.fonts.iter() {
            if font.lookup_glyph_index(ch) != 0 {
                return font;
            }
        }
        &self.fonts[0]
    }

    pub fn has_glyph(&self, ch: char) -> bool {
        self.fonts.iter().any(|f| f.lookup_glyph_index(ch) != 0)
    }

    pub fn measure_text_width(&self, text: &str, font_size: f32) -> f32 {
        let mut width = 0.0_f32;
        let mut prev: Option<(usize, char)> = None;
        for ch in text.chars() {
            let font_idx = self.resolve_font_index(ch);
            let font = &self.fonts[font_idx];
            if let Some((prev_idx, p)) = prev {
                if prev_idx == font_idx {
                    if let Some(k) = font.horizontal_kern(p, ch, font_size) {
                        width += k;
                    }
                }
            }
            width += font.metrics(ch, font_size).advance_width;
            prev = Some((font_idx, ch));
        }
        width
    }

    fn resolve_font_index(&self, ch: char) -> usize {
        if ch.is_control() {
            return 0;
        }
        for (idx, font) in self.fonts.iter().enumerate() {
            if font.lookup_glyph_index(ch) != 0 {
                return idx;
            }
        }
        0
    }

    pub fn fit_text_width<'a>(
        &self,
        text: &'a str,
        font_size: f32,
        max_width: f32,
    ) -> Cow<'a, str> {
        if max_width <= 0.0 || self.measure_text_width(text, font_size) <= max_width {
            return Cow::Borrowed(text);
        }
        let ellipsis = "…";
        let budget = (max_width - self.measure_text_width(ellipsis, font_size)).max(0.0);
        let mut fitted = String::new();
        let mut width = 0.0_f32;
        let mut prev: Option<(usize, char)> = None;
        for ch in text.chars() {
            let font_idx = self.resolve_font_index(ch);
            let font = &self.fonts[font_idx];
            let mut advance = 0.0_f32;
            if let Some((prev_idx, p)) = prev {
                if prev_idx == font_idx {
                    advance += font.horizontal_kern(p, ch, font_size).unwrap_or(0.0);
                }
            }
            advance += font.metrics(ch, font_size).advance_width;
            if width + advance > budget {
                break;
            }
            width += advance;
            fitted.push(ch);
            prev = Some((font_idx, ch));
        }
        fitted.push_str(ellipsis);
        Cow::Owned(fitted)
    }

    pub fn draw_text_centered_y(
        &self,
        img: &mut RgbaImage,
        text: &str,
        x: f32,
        center_y: f32,
        font_size: f32,
        rgb: [u8; 3],
        opacity: f64,
    ) {
        let line = self.fonts[0].horizontal_line_metrics(font_size);
        let (ascent, descent) = match line {
            Some(m) => (m.ascent, m.descent),
            None => (font_size * 0.8, -font_size * 0.2),
        };
        let baseline = center_y + (ascent + descent) * 0.5;
        self.draw_text_baseline(img, text, x, baseline, font_size, rgb, opacity);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_baseline(
        &self,
        img: &mut RgbaImage,
        text: &str,
        start_x: f32,
        baseline_y: f32,
        font_size: f32,
        rgb: [u8; 3],
        opacity: f64,
    ) {
        let w = img.width() as i32;
        let h = img.height() as i32;
        let mut pen_x = start_x;
        let mut prev: Option<(usize, char)> = None;

        for ch in text.chars() {
            let font_idx = self.resolve_font_index(ch);
            let font = &self.fonts[font_idx];
            if let Some((prev_idx, p)) = prev {
                if prev_idx == font_idx {
                    if let Some(k) = font.horizontal_kern(p, ch, font_size) {
                        pen_x += k;
                    }
                }
            }
            let (metrics, bitmap) = font.rasterize(ch, font_size);
            let gx0 = (pen_x + metrics.xmin as f32).round() as i32;
            let gy0 = (baseline_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;

            for row in 0..metrics.height {
                let py = gy0 + row as i32;
                if py < 0 || py >= h {
                    continue;
                }
                for col in 0..metrics.width {
                    let px = gx0 + col as i32;
                    if px < 0 || px >= w {
                        continue;
                    }
                    let cov = bitmap[row * metrics.width + col];
                    if cov > 0 {
                        let a = (cov as f64 / 255.0) * opacity;
                        blend_pixel(img, px as u32, py as u32, rgb[0], rgb[1], rgb[2], a);
                    }
                }
            }
            pen_x += metrics.advance_width;
            prev = Some((font_idx, ch));
        }
    }

    /// Draw bold outlined text for Douyin / TikTok / YouTube Shorts style captions.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_outlined_centered_y(
        &self,
        img: &mut RgbaImage,
        text: &str,
        x: f32,
        center_y: f32,
        font_size: f32,
        fill_rgb: [u8; 3],
        outline_rgb: [u8; 3],
        outline_px: i32,
        opacity: f64,
    ) {
        let radius = outline_px.clamp(1, 5);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx == 0 && dy == 0 {
                    continue;
                }
                if dx * dx + dy * dy <= radius * radius + 1 {
                    self.draw_text_centered_y(
                        img,
                        text,
                        x + dx as f32,
                        center_y + dy as f32,
                        font_size,
                        outline_rgb,
                        opacity * 0.92,
                    );
                }
            }
        }
        self.draw_text_centered_y(img, text, x, center_y, font_size, fill_rgb, opacity);
    }
}

fn load_families_into(db: &Database, families: &[&str], out: &mut Vec<Font>) {
    let mut seen_ids = HashSet::new();
    for &family in families {
        let query = Query {
            families: &[fontdb::Family::Name(family)],
            ..Query::default()
        };
        let Some(id) = db.query(&query) else {
            continue;
        };
        if !seen_ids.insert(id) {
            continue;
        }
        let Some(face) = db.face(id) else {
            continue;
        };
        let settings = FontSettings {
            collection_index: face.index,
            ..FontSettings::default()
        };
        let loaded = match &face.source {
            Source::Binary(data) => Font::from_bytes(data.as_ref().as_ref(), settings).ok(),
            Source::File(path) => fs::read(path)
                .ok()
                .and_then(|bytes| Font::from_bytes(bytes, settings).ok()),
            Source::SharedFile(path, _) => fs::read(path)
                .ok()
                .and_then(|bytes| Font::from_bytes(bytes, settings).ok()),
        };
        if let Some(font) = loaded {
            out.push(font);
        }
    }
}

#[inline]
fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: f64) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x, y);
    let inv = 1.0 - a;
    p.0[0] = (r as f64 * a + p.0[0] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[1] = (g as f64 * a + p.0[1] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[2] = (b as f64 * a + p.0[2] as f64 * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    p.0[3] = 255;
}

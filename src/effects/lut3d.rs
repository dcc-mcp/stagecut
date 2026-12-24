//! Pure-Rust Iridas `.cube` 3D LUT parser/writer, 6-tetrahedra interpolation,
//! ASC CDL (Slope / Offset / Power / Saturation), and calibrated film look presets.
//!
//! Tetrahedral interpolation matches OpenColorIO (OCIO v2) and DaVinci Resolve
//! geometry without requiring any C++ SDK or external runtime dependencies.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{bail, Context, Result};
use image::RgbaImage;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_one_triplet() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_one() -> f32 {
    1.0
}

/// ASC Color Decision List (Slope / Offset / Power / Saturation) applied before 3D LUT lookup.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AscCdl {
    #[serde(default = "default_one_triplet")]
    pub slope: [f32; 3],
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default = "default_one_triplet")]
    pub power: [f32; 3],
    #[serde(default = "default_one")]
    #[schemars(range(min = 0.0, max = 3.0))]
    pub saturation: f32,
}

impl Default for AscCdl {
    fn default() -> Self {
        Self {
            slope: [1.0, 1.0, 1.0],
            offset: [0.0, 0.0, 0.0],
            power: [1.0, 1.0, 1.0],
            saturation: 1.0,
        }
    }
}

impl AscCdl {
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mut out = [0.0_f32; 3];
        for i in 0..3 {
            let v = (rgb[i] * self.slope[i] + self.offset[i]).clamp(0.0, 1.0);
            out[i] = v.powf(self.power[i].max(0.05));
        }
        // Rec.709 luminance weights
        let luma = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
        for c in &mut out {
            *c = (luma + (*c - luma) * self.saturation).clamp(0.0, 1.0);
        }
        out
    }
}

/// Expected input color space / transfer function of an Iridas `.cube` 3D LUT.
///
/// StageCut grades 8-bit sRGB (display-encoded BT.709) frames. A LUT authored
/// for linear scene light must be decoded to sRGB before lookup; applying it
/// directly to display-encoded values produces an unpredictable color cast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum LutInputSpace {
    /// Display-encoded sRGB / Rec.709 (default when no metadata is declared).
    Srgb,
    /// Scene-linear Rec.709, requiring an explicit transfer-function opt-in.
    LinearRec709,
    /// Display-encoded Rec.2020 PQ (HDR), incompatible with the SDR render path.
    PqRec2020,
    /// Display-encoded Rec.2020 HLG (HDR), incompatible with the SDR render path.
    HlgRec2020,
}

impl LutInputSpace {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::LinearRec709 => "linear_rec709",
            Self::PqRec2020 => "pq_rec2020",
            Self::HlgRec2020 => "hlg_rec2020",
        }
    }

    /// Normalize color-space and transfer-function keys commonly found in `.cube` headers.
    fn from_metadata(value: &str) -> Option<Self> {
        let token = value.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
        let compact: String = token.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        match compact.as_str() {
            "srgb" | "srgbdisplay" | "bt709" | "rec709" | "displayrec709" | "srgb709" => {
                Some(Self::Srgb)
            }
            "linear" | "linearrec709" | "linearsrgb" | "linearbt709" | "scenelinear" => {
                Some(Self::LinearRec709)
            }
            "pq" | "pqrec2020" | "bt2020pq" | "rec2020pq" | "hdrpq" => Some(Self::PqRec2020),
            "hlg" | "hlgrec2020" | "bt2020hlg" | "rec2020hlg" => Some(Self::HlgRec2020),
            _ => None,
        }
    }

}

/// Metadata declaration found in a `.cube` header (or absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LutInputDeclaration {
    None,
    Declared(LutInputSpace),
    Unsupported(&'static str),
}

/// Classify an input color-space or transfer-function header key/value pair.
pub(crate) fn parse_lut_input_header(key: &str, value: &str) -> Option<LutInputDeclaration> {
    let key = key.trim().to_ascii_lowercase();
    let value = value.trim();
    let is_cs = key.starts_with("input_colorspace")
        || key == "colorspace"
        || key.starts_with("lut_input_color_space");
    let is_tf = key.starts_with("input_transfer_function")
        || key == "transfer_function"
        || key.starts_with("lut_input_transfer_function");
    if !is_cs && !is_tf {
        return None;
    }
    if value.is_empty() {
        return Some(LutInputDeclaration::None);
    }
    if let Some(space) = LutInputSpace::from_metadata(value) {
        return Some(LutInputDeclaration::Declared(space));
    }
    let lower = value.to_ascii_lowercase();
    let space = if lower.contains("pq") || lower.contains("2020") {
        Some(LutInputSpace::PqRec2020)
    } else if lower.contains("hlg") {
        Some(LutInputSpace::HlgRec2020)
    } else if lower.contains("linear") {
        Some(LutInputSpace::LinearRec709)
    } else if lower.contains("srgb") || lower.contains("709") {
        Some(LutInputSpace::Srgb)
    } else {
        None
    };
    match space {
        Some(space) => Some(LutInputDeclaration::Declared(space)),
        None => Some(LutInputDeclaration::Unsupported(if is_tf {
            "unsupported .cube input transfer function"
        } else {
            "unsupported .cube input color space"
        })),
    }
}

/// Standard Iridas `.cube` 3D Lookup Table (`R` varies fastest, then `G`, then `B`).
#[derive(Debug, Clone)]
pub struct CubeLut3D {
    pub title: String,
    pub size: usize,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    pub input_space: LutInputSpace,
    pub data: Vec<[f32; 3]>,
}

impl CubeLut3D {
    /// Load and parse an Iridas `.cube` 3D LUT file from disk.
    pub fn parse_file(path: impl AsRef<Path>) -> Result<Self> {
        let raw = fs::read_to_string(path.as_ref())
            .with_context(|| format!("Read .cube LUT {}", path.as_ref().display()))?;
        Self::parse_str(&raw)
    }

    /// Parse an Iridas `.cube` 3D LUT from UTF-8 text.
    ///
    /// Metadata keys `INPUT_COLORSPACE`, `INPUT_TRANSFER_FUNCTION`, `COLORSPACE`, and
    /// `TRANSFER_FUNCTION` are validated against the display-encoded sRGB render path:
    /// missing metadata defaults to sRGB, linear Rec.709 requires an explicit opt-in when
    /// used, and HDR PQ/HLG input is rejected outright.
    pub fn parse_str(input: &str) -> Result<Self> {
        let mut title = "Untitled LUT".to_string();
        let mut size = 0usize;
        let mut domain_min = [0.0_f32; 3];
        let mut domain_max = [1.0_f32; 3];
        let mut input_space = LutInputSpace::Srgb;
        let mut declared_space: Option<LutInputSpace> = None;
        let mut declared_tf: Option<LutInputSpace> = None;
        let mut data = Vec::new();

        for line in input.trim_start_matches('\u{feff}').lines() {
            let mut quoted = false;
            let trimmed = line.split(|ch| {
                if ch == '"' { quoted = !quoted; }
                ch == '#' && !quoted
            }).next().unwrap_or_default().trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = trimmed.split_once(|c: char| c.is_whitespace()) {
                if let Some(source) = parse_lut_input_header(key, value) {
                    match source {
                        LutInputDeclaration::None => {}
                        LutInputDeclaration::Unsupported(msg) => bail!("{msg}: '{value}'"),
                        LutInputDeclaration::Declared(space) => {
                            let is_tf = key.trim().to_ascii_lowercase().contains("transfer_function");
                            let slot = if is_tf { &mut declared_tf } else { &mut declared_space };
                            if let Some(previous) = *slot {
                                if previous != space {
                                    bail!(
                                        "Conflicting .cube input color space / transfer function declarations: {} vs {}",
                                        previous.as_str(),
                                        space.as_str()
                                    );
                                }
                            }
                            *slot = Some(space);
                        }
                    }
                    continue;
                }
            }
            if let Some(rest) = trimmed.strip_prefix("TITLE") {
                title = rest.trim().trim_matches('"').to_string();
            } else if let Some(rest) = trimmed.strip_prefix("LUT_3D_SIZE") {
                size = rest
                    .trim()
                    .parse::<usize>()
                    .context("Invalid LUT_3D_SIZE")?;
                if !(2..=65).contains(&size) {
                    bail!("LUT_3D_SIZE must be between 2 and 65 (got {size})");
                }
                data.reserve(size * size * size);
            } else if let Some(rest) = trimmed.strip_prefix("DOMAIN_MIN") {
                let parts: Vec<f32> = rest
                    .split_whitespace()
                    .map(str::parse::<f32>)
                    .collect::<std::result::Result<_, _>>()
                    .context("Invalid DOMAIN_MIN")?;
                if parts.len() == 3 {
                    domain_min = [parts[0], parts[1], parts[2]];
                }
            } else if let Some(rest) = trimmed.strip_prefix("DOMAIN_MAX") {
                let parts: Vec<f32> = rest
                    .split_whitespace()
                    .map(str::parse::<f32>)
                    .collect::<std::result::Result<_, _>>()
                    .context("Invalid DOMAIN_MAX")?;
                if parts.len() == 3 {
                    domain_max = [parts[0], parts[1], parts[2]];
                }
            } else {
                let mut iter = trimmed.split_whitespace();
                if let (Some(rs), Some(gs), Some(bs)) = (iter.next(), iter.next(), iter.next()) {
                    if let (Ok(r), Ok(g), Ok(b)) =
                        (rs.parse::<f32>(), gs.parse::<f32>(), bs.parse::<f32>())
                    {
                        data.push([r, g, b]);
                    }
                }
            }
        }

        if size < 2 {
            bail!("Invalid or missing LUT_3D_SIZE in .cube file");
        }
        if (0..3).any(|i| !domain_min[i].is_finite() || !domain_max[i].is_finite()
            || domain_max[i] - domain_min[i] < 1e-8)
            || data.iter().flatten().any(|v| !v.is_finite()) {
            bail!("Invalid 3D LUT domain or non-finite sample");
        }
        let expected = size * size * size;
        if data.len() != expected {
            bail!(
                "LUT entry count mismatch: expected {expected} ({size}^3), got {}",
                data.len()
            );
        }
        if let (Some(cs), Some(tf)) = (declared_space, declared_tf) {
            if cs != tf {
                bail!(
                    "Conflicting .cube input color space ({}) and transfer function ({})",
                    cs.as_str(),
                    tf.as_str()
                );
            }
        }
        if let Some(space) = declared_space.or(declared_tf) {
            match space {
                LutInputSpace::Srgb | LutInputSpace::LinearRec709 => input_space = space,
                LutInputSpace::PqRec2020 | LutInputSpace::HlgRec2020 => {
                    bail!(
                        "3D LUT declares HDR input ({}); StageCut SDR grading only accepts sRGB or linear_rec709 input",
                        space.as_str()
                    );
                }
            }
        }

        Ok(Self {
            title,
            size,
            domain_min,
            domain_max,
            input_space,
            data,
        })
    }

    /// Format this 3D LUT in standard Iridas `.cube` ASCII format.
    pub fn to_cube_string(&self) -> String {
        let mut out = String::with_capacity(self.data.len() * 28 + 256);
        out.push_str("# Generated by StageCut 3D LUT Engine (Pure Rust)\n");
        out.push_str(&format!("TITLE \"{}\"\n", self.title));
        out.push_str(&format!("INPUT_COLORSPACE {}\n", self.input_space.as_str()));
        out.push_str(&format!(
            "DOMAIN_MIN {:.6} {:.6} {:.6}\n",
            self.domain_min[0], self.domain_min[1], self.domain_min[2]
        ));
        out.push_str(&format!(
            "DOMAIN_MAX {:.6} {:.6} {:.6}\n",
            self.domain_max[0], self.domain_max[1], self.domain_max[2]
        ));
        out.push_str(&format!("LUT_3D_SIZE {}\n\n", self.size));
        for rgb in &self.data {
            out.push_str(&format!("{:.6} {:.6} {:.6}\n", rgb[0], rgb[1], rgb[2]));
        }
        out
    }

    /// Write this 3D LUT to an Iridas `.cube` file on disk.
    pub fn write_file(&self, path: impl AsRef<Path>) -> Result<()> {
        if let Some(parent) = path.as_ref().parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        fs::write(path.as_ref(), self.to_cube_string())
            .with_context(|| format!("Write .cube LUT {}", path.as_ref().display()))
    }

    #[inline]
    fn idx(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.data[r + g * self.size + b * self.size * self.size]
    }

    /// Exact 6-tetrahedra 3D LUT interpolation (matches OCIO v2 / DaVinci Resolve).
    #[inline]
    pub fn sample_tetrahedral(&self, rgb: [f32; 3]) -> [f32; 3] {
        let n = (self.size - 1) as f32;
        let span_r = (self.domain_max[0] - self.domain_min[0]).max(1e-6);
        let span_g = (self.domain_max[1] - self.domain_min[1]).max(1e-6);
        let span_b = (self.domain_max[2] - self.domain_min[2]).max(1e-6);

        let nr = ((rgb[0] - self.domain_min[0]) / span_r).clamp(0.0, 1.0) * n;
        let ng = ((rgb[1] - self.domain_min[1]) / span_g).clamp(0.0, 1.0) * n;
        let nb = ((rgb[2] - self.domain_min[2]) / span_b).clamp(0.0, 1.0) * n;

        let r0 = (nr.floor() as usize).min(self.size - 1);
        let g0 = (ng.floor() as usize).min(self.size - 1);
        let b0 = (nb.floor() as usize).min(self.size - 1);
        let r1 = (r0 + 1).min(self.size - 1);
        let g1 = (g0 + 1).min(self.size - 1);
        let b1 = (b0 + 1).min(self.size - 1);

        let dr = nr - r0 as f32;
        let dg = ng - g0 as f32;
        let db = nb - b0 as f32;

        let c000 = self.idx(r0, g0, b0);
        let c111 = self.idx(r1, g1, b1);

        let (c1, c2, w0, w1, w2, w3) = if dr >= dg {
            if dg >= db {
                (
                    self.idx(r1, g0, b0),
                    self.idx(r1, g1, b0),
                    1.0 - dr,
                    dr - dg,
                    dg - db,
                    db,
                )
            } else if dr >= db {
                (
                    self.idx(r1, g0, b0),
                    self.idx(r1, g0, b1),
                    1.0 - dr,
                    dr - db,
                    db - dg,
                    dg,
                )
            } else {
                (
                    self.idx(r0, g0, b1),
                    self.idx(r1, g0, b1),
                    1.0 - db,
                    db - dr,
                    dr - dg,
                    dg,
                )
            }
        } else if db >= dg {
            (
                self.idx(r0, g0, b1),
                self.idx(r0, g1, b1),
                1.0 - db,
                db - dg,
                dg - dr,
                dr,
            )
        } else if db >= dr {
            (
                self.idx(r0, g1, b0),
                self.idx(r0, g1, b1),
                1.0 - dg,
                dg - db,
                db - dr,
                dr,
            )
        } else {
            (
                self.idx(r0, g1, b0),
                self.idx(r1, g1, b0),
                1.0 - dg,
                dg - dr,
                dr - db,
                db,
            )
        };

        [
            (c000[0] * w0 + c1[0] * w1 + c2[0] * w2 + c111[0] * w3).clamp(0.0, 1.0),
            (c000[1] * w0 + c1[1] * w1 + c2[1] * w2 + c111[1] * w3).clamp(0.0, 1.0),
            (c000[2] * w0 + c1[2] * w1 + c2[2] * w2 + c111[2] * w3).clamp(0.0, 1.0),
        ]
    }

    #[inline]
    pub fn apply_with_intensity(&self, rgb: [f32; 3], intensity: f32, cdl: Option<&AscCdl>) -> [f32; 3] {
        let pre = match cdl {
            Some(c) => c.apply(rgb),
            None => rgb,
        };
        let t = intensity.clamp(0.0, 1.0);
        if t <= 1e-4 {
            return pre;
        }
        let graded = self.sample_tetrahedral(pre);
        [
            pre[0] * (1.0 - t) + graded[0] * t,
            pre[1] * (1.0 - t) + graded[1] * t,
            pre[2] * (1.0 - t) + graded[2] * t,
        ]
    }

    /// Apply this 3D LUT in-place across an RGBA image using Rayon row parallelism.
    /// Apply this 3D LUT in-place across an RGBA image using Rayon row parallelism.
    ///
    /// `linear_rec709` LUTs are fed linear scene-referred values and their output is
    /// encoded back to sRGB; sRGB LUTs operate directly on display-encoded values.
    /// Alpha is never modified.
    pub fn apply_to_image(
        &self,
        img: &mut RgbaImage,
        intensity: f32,
        cdl: Option<&AscCdl>,
        linear_input: bool,
    ) {
        let t = intensity.clamp(0.0, 1.0);
        if t <= 1e-4 && cdl.is_none() {
            return;
        }
        let stride = img.width() as usize * 4;
        if stride == 0 {
            return;
        }
        let linear_input = linear_input || self.input_space == LutInputSpace::LinearRec709;
        img.as_mut().par_chunks_exact_mut(stride).for_each(|row| {
            for px in row.chunks_exact_mut(4) {
                let rgb = if linear_input {
                    [
                        crate::effects::color::srgb_to_linear(px[0]),
                        crate::effects::color::srgb_to_linear(px[1]),
                        crate::effects::color::srgb_to_linear(px[2]),
                    ]
                } else {
                    [
                        px[0] as f32 / 255.0,
                        px[1] as f32 / 255.0,
                        px[2] as f32 / 255.0,
                    ]
                };
                let out = self.apply_with_intensity(rgb, t, cdl);
                if linear_input {
                    px[0] = crate::effects::color::linear_to_srgb(out[0]);
                    px[1] = crate::effects::color::linear_to_srgb(out[1]);
                    px[2] = crate::effects::color::linear_to_srgb(out[2]);
                } else {
                    px[0] = (out[0] * 255.0).round().clamp(0.0, 255.0) as u8;
                    px[1] = (out[1] * 255.0).round().clamp(0.0, 255.0) as u8;
                    px[2] = (out[2] * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        });
    }
}

/// Built-in calibrated 3D LUT presets exportable as `.cube` files and usable directly during render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LutPreset {
    /// Bright airy film curve (+0.4 EV midtone lift + highlight roll-off) calibrated for mobile OLED / WeChat / WeCom.
    MobileBrightFilm,
    /// Detail-preserving neutral film curve protecting whites and subtle skin/foliage tones.
    NaturalCinema,
    /// Classic Kodak 2383-inspired cool slate shadows and warm golden-amber mid-highlights.
    AlpineKodak2383,
    /// Warm documentary golden-hour amber curve with gentle matte shadows.
    GoldenAmber,
    /// High-contrast tactical graphic palette with obsidian-teal shadows and vivid coral/gold highlights.
    ValorantGraphic,
    /// Muted editorial cool slate matte grade.
    NordicSlate,
    /// Exact identity 3D LUT for testing and downstream color-pipeline authoring.
    Identity,
}

impl LutPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MobileBrightFilm => "mobile_bright_film",
            Self::NaturalCinema => "natural_cinema",
            Self::AlpineKodak2383 => "alpine_kodak_2383",
            Self::GoldenAmber => "golden_amber",
            Self::ValorantGraphic => "valorant_graphic",
            Self::NordicSlate => "nordic_slate",
            Self::Identity => "identity",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "mobile_bright_film" | "wechat_bright_film" | "wecom_bright_film" => {
                Some(Self::MobileBrightFilm)
            }
            "natural_cinema" => Some(Self::NaturalCinema),
            "alpine_kodak_2383" | "cinematic_alpine_film" => Some(Self::AlpineKodak2383),
            "golden_amber" | "golden_hour_warm" => Some(Self::GoldenAmber),
            "valorant_graphic" | "valorant_arcane_graphic" => Some(Self::ValorantGraphic),
            "nordic_slate" | "nordic_cool_slate" => Some(Self::NordicSlate),
            "identity" => Some(Self::Identity),
            _ => None,
        }
    }

    pub fn all_names() -> &'static [&'static str] {
        &[
            "mobile_bright_film",
            "natural_cinema",
            "alpine_kodak_2383",
            "golden_amber",
            "valorant_graphic",
            "nordic_slate",
            "identity",
        ]
    }
}

fn s_curve(x: f32, strength: f32, pivot: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let centered = x - pivot;
    let curved = pivot + centered * (1.0 + strength * (1.0 - 4.0 * centered * centered).max(0.0));
    curved.clamp(0.0, 1.0)
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-6 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if max < 1e-6 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0).rem_euclid(2.0)) - 1.0).abs());
    let m = v - c;
    let (rp, gp, bp) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        (rp + m).clamp(0.0, 1.0),
        (gp + m).clamp(0.0, 1.0),
        (bp + m).clamp(0.0, 1.0),
    ]
}

/// Generate a calibrated 3D LUT of cube size `size` (typically `33`) for a built-in preset.
pub fn build_preset_lut(preset: LutPreset, size: usize) -> Result<CubeLut3D> {
    if !(2..=65).contains(&size) {
        bail!("LUT size must be between 2 and 65 (got {size})");
    }
    let mut data = Vec::with_capacity(size * size * size);
    let denom = (size - 1) as f32;

    let title = match preset {
        LutPreset::MobileBrightFilm => "StageCut Mobile Bright Airy Film (BT.709 Calibrated)",
        LutPreset::NaturalCinema => "StageCut Natural Cinema (Detail-Preserving)",
        LutPreset::AlpineKodak2383 => "StageCut Alpine Kodak 2383 Film",
        LutPreset::GoldenAmber => "StageCut Golden Documentary Amber",
        LutPreset::ValorantGraphic => "StageCut Graphic Tactical High-Contrast",
        LutPreset::NordicSlate => "StageCut Nordic Editorial Slate Matte",
        LutPreset::Identity => "StageCut Identity 3D LUT",
    };

    for bi in 0..size {
        for gi in 0..size {
            for ri in 0..size {
                let r = ri as f32 / denom;
                let g = gi as f32 / denom;
                let b = bi as f32 / denom;

                let out = match preset {
                    LutPreset::Identity => [r, g, b],
                    LutPreset::MobileBrightFilm => {
                        let bright_curve = |x: f32| -> f32 {
                            let x = x.clamp(0.0, 1.0);
                            let lifted = (x * 1.18).powf(0.84).clamp(0.0, 1.0);
                            let contrasted = s_curve(lifted, 0.16, 0.56);
                            let shoulder = if contrasted > 0.90 {
                                0.90 + (contrasted - 0.90) * 0.72
                            } else {
                                contrasted
                            };
                            (shoulder * 0.976 + 0.024).clamp(0.0, 1.0)
                        };
                        let mut cr = bright_curve(r);
                        let mut cg = bright_curve(g);
                        let mut cb = bright_curve(b);

                        let luma = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
                        let mid_warm = (1.0 - ((luma - 0.62).abs() * 2.3)).clamp(0.0, 1.0);
                        let sh_clean = (1.0 - luma * 2.2).clamp(0.0, 1.0);
                        cr = (cr + 0.018 * mid_warm - 0.008 * sh_clean).clamp(0.0, 1.0);
                        cg = (cg + 0.010 * mid_warm + 0.004 * sh_clean).clamp(0.0, 1.0);
                        cb = (cb - 0.006 * mid_warm + 0.016 * sh_clean).clamp(0.0, 1.0);

                        let (mut h, mut s, v) = rgb_to_hsv(cr, cg, cb);
                        // Protect neutral grays and highlights from color cast.
                        let chroma_gate = ((s - 0.05) / 0.14).clamp(0.0, 1.0);
                        if chroma_gate > 0.0 {
                            if (10.0..=72.0).contains(&h) {
                                s = (s * (1.0 + 0.26 * chroma_gate)).clamp(0.0, 1.0);
                                h -= 2.5 * chroma_gate;
                            } else if (80.0..=168.0).contains(&h) {
                                h = (h + 8.0 * chroma_gate).min(172.0);
                                s = (s * (1.0 + 0.20 * chroma_gate)).clamp(0.0, 1.0);
                            } else if (190.0..=255.0).contains(&h) {
                                s = (s * (1.0 + 0.16 * chroma_gate)).clamp(0.0, 1.0);
                            } else {
                                s = (s * (1.0 + 0.22 * chroma_gate)).clamp(0.0, 1.0);
                            }
                        }
                        hsv_to_rgb(h, s, v)
                    }
                    LutPreset::NaturalCinema => {
                        let roll = |x: f32| -> f32 {
                            let c = s_curve(x, 0.14, 0.46);
                            if c > 0.85 {
                                0.85 + (c - 0.85) * 0.88
                            } else if c < 0.08 {
                                c * 0.90 + 0.008
                            } else {
                                c
                            }
                        };
                        let cr = roll(r);
                        let cg = roll(g);
                        let cb = roll(b);
                        let (mut h, mut s, v) = rgb_to_hsv(cr, cg, cb);
                        let chroma_gate = ((s - 0.06) / 0.14).clamp(0.0, 1.0);
                        if chroma_gate > 0.0 {
                            if (12.0..=72.0).contains(&h) {
                                s = (s * (1.0 + 0.18 * chroma_gate)).clamp(0.0, 1.0);
                                h -= 2.0 * chroma_gate;
                            } else if (80.0..=165.0).contains(&h) {
                                h = (h + 6.0 * chroma_gate).min(170.0);
                                s = (s * (1.0 + 0.14 * chroma_gate)).clamp(0.0, 1.0);
                            } else {
                                s = (s * (1.0 + 0.10 * chroma_gate)).clamp(0.0, 1.0);
                            }
                        }
                        hsv_to_rgb(h, s, v)
                    }
                    LutPreset::ValorantGraphic => {
                        let mut cr = s_curve(r, 0.42, 0.48);
                        let mut cg = s_curve(g, 0.42, 0.48);
                        let mut cb = s_curve(b, 0.42, 0.48);
                        let luma = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
                        let sh = (1.0 - luma * 1.75).clamp(0.0, 1.0).powf(1.3);
                        let hi = ((luma - 0.50) * 2.1).clamp(0.0, 1.0);

                        cr = (cr - 0.075 * sh + 0.030 * hi).clamp(0.0, 1.0);
                        cg = (cg + 0.015 * sh + 0.015 * hi).clamp(0.0, 1.0);
                        cb = (cb + 0.105 * sh + 0.025 * hi).clamp(0.0, 1.0);

                        let (mut h, mut s, mut v) = rgb_to_hsv(cr, cg, cb);
                        if (0.0..=28.0).contains(&h) || h >= 325.0 {
                            h = if h >= 325.0 { 354.0 } else { (h * 0.65).min(18.0) };
                            s = (s * 1.55).clamp(0.0, 1.0);
                            v = (v * 1.06).clamp(0.0, 1.0);
                        } else if (28.0..=78.0).contains(&h) {
                            h = (h - 6.0).max(24.0);
                            s = (s * 1.48).clamp(0.0, 1.0);
                            v = (v * 1.05).clamp(0.0, 1.0);
                        } else if (78.0..=180.0).contains(&h) {
                            h = (h + 26.0).min(192.0);
                            s = (s * 1.32).clamp(0.0, 1.0);
                        } else if (180.0..=265.0).contains(&h) {
                            h = (h - 10.0).max(188.0);
                            s = (s * 1.38).clamp(0.0, 1.0);
                        } else {
                            s = (s * 1.25).clamp(0.0, 1.0);
                        }
                        let mut rgb = hsv_to_rgb(h, s, v);
                        rgb[0] = (rgb[0] * 0.96 + 0.022).clamp(0.0, 1.0);
                        rgb[1] = (rgb[1] * 0.96 + 0.032).clamp(0.0, 1.0);
                        rgb[2] = (rgb[2] * 0.96 + 0.048).clamp(0.0, 1.0);
                        rgb
                    }
                    LutPreset::AlpineKodak2383 => {
                        let mut cr = s_curve(r, 0.28, 0.48);
                        let mut cg = s_curve(g, 0.28, 0.48);
                        let mut cb = s_curve(b, 0.28, 0.48);

                        let luma = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
                        let shadow_w = (1.0 - luma * 1.6).clamp(0.0, 1.0).powf(1.5);
                        let mid_w = (1.0 - ((luma - 0.55).abs() * 2.2)).clamp(0.0, 1.0);
                        let hi_w = ((luma - 0.52) * 2.0).clamp(0.0, 1.0);

                        cr = (cr - 0.045 * shadow_w + 0.032 * mid_w + 0.015 * hi_w).clamp(0.0, 1.0);
                        cg = (cg + 0.008 * shadow_w + 0.012 * mid_w + 0.006 * hi_w).clamp(0.0, 1.0);
                        cb = (cb + 0.068 * shadow_w - 0.022 * mid_w - 0.012 * hi_w).clamp(0.0, 1.0);

                        let (mut h, mut s, v) = rgb_to_hsv(cr, cg, cb);
                        if (10.0..=80.0).contains(&h) {
                            s = (s * 1.34).clamp(0.0, 1.0);
                            if h > 42.0 && h < 72.0 {
                                h -= 5.0;
                            }
                        } else if (80.0..=170.0).contains(&h) {
                            h = (h + 14.0).min(175.0);
                            s = (s * 1.18).clamp(0.0, 1.0);
                        } else if (185.0..=255.0).contains(&h) {
                            s = (s * 1.24).clamp(0.0, 1.0);
                        } else {
                            s = (s * 1.12).clamp(0.0, 1.0);
                        }
                        let mut rgb = hsv_to_rgb(h, s, v);
                        for c in &mut rgb {
                            *c = (*c * 0.982 + 0.014).clamp(0.0, 1.0);
                        }
                        rgb
                    }
                    LutPreset::NordicSlate => {
                        let cr = s_curve(r, 0.22, 0.50);
                        let cg = s_curve(g, 0.22, 0.50);
                        let cb = s_curve(b, 0.22, 0.50);
                        let luma = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
                        let sw = (1.0 - luma * 1.3).clamp(0.0, 1.0);
                        let mut rgb = [
                            (cr - 0.042 * sw).clamp(0.0, 1.0),
                            (cg + 0.005 * sw).clamp(0.0, 1.0),
                            (cb + 0.065 * sw + 0.018).clamp(0.0, 1.0),
                        ];
                        let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
                        rgb = hsv_to_rgb(h, (s * 0.88).clamp(0.0, 1.0), v);
                        for c in &mut rgb {
                            *c = (*c * 0.96 + 0.025).clamp(0.0, 1.0);
                        }
                        rgb
                    }
                    LutPreset::GoldenAmber => {
                        let cr = s_curve(r, 0.26, 0.46);
                        let cg = s_curve(g, 0.26, 0.46);
                        let cb = s_curve(b, 0.26, 0.46);
                        let luma = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
                        let warm_w = (0.35 + 0.65 * luma).clamp(0.0, 1.0);
                        let mut rgb = [
                            (cr + 0.062 * warm_w).clamp(0.0, 1.0),
                            (cg + 0.024 * warm_w).clamp(0.0, 1.0),
                            (cb - 0.052 * warm_w).clamp(0.0, 1.0),
                        ];
                        let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
                        rgb = hsv_to_rgb(h, (s * 1.24).clamp(0.0, 1.0), v);
                        for c in &mut rgb {
                            *c = (*c * 0.985 + 0.012).clamp(0.0, 1.0);
                        }
                        rgb
                    }
                };
                data.push(out);
            }
        }
    }

    Ok(CubeLut3D {
        title: title.to_string(),
        size,
        domain_min: [0.0, 0.0, 0.0],
        domain_max: [1.0, 1.0, 1.0],
        input_space: LutInputSpace::Srgb,
        data,
    })
}

/// Process-wide cache for built-in 33^3 presets and parsed external `.cube` files
/// so per-frame rendering avoids repeated table construction or disk I/O.
pub fn cached_preset_lut(preset: LutPreset) -> Arc<CubeLut3D> {
    static PRESET_CACHE: OnceLock<Mutex<HashMap<LutPreset, Arc<CubeLut3D>>>> = OnceLock::new();
    let cache = PRESET_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().expect("preset LUT cache lock");
    guard
        .entry(preset)
        .or_insert_with(|| {
            Arc::new(build_preset_lut(preset, 33).expect("built-in 33^3 LUT generation succeeds"))
        })
        .clone()
}

pub fn cached_file_lut(path: &Path) -> Result<Arc<CubeLut3D>> {
    static FILE_CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<CubeLut3D>>>> = OnceLock::new();
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cache = FILE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache.lock().expect("file LUT cache lock");
        if let Some(existing) = guard.get(&canonical) {
            return Ok(existing.clone());
        }
    }
    let parsed = Arc::new(CubeLut3D::parse_file(&canonical)?);
    let mut guard = cache.lock().expect("file LUT cache lock");
    guard.insert(canonical, parsed.clone());
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tetrahedral_identity_is_exact() {
        let lut = build_preset_lut(LutPreset::Identity, 17).unwrap();
        let samples = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.37, 0.61, 0.83],
            [0.82, 0.24, 0.11],
            [0.19, 0.77, 0.44],
        ];
        for s in samples {
            let out = lut.sample_tetrahedral(s);
            for i in 0..3 {
                assert!((out[i] - s[i]).abs() < 1e-5, "expected {s:?}, got {out:?}");
            }
        }
    }

    #[test]
    fn cube_roundtrip_and_mobile_bright_lift() {
        let dir = tempfile::tempdir().unwrap();
        let lut = build_preset_lut(LutPreset::MobileBrightFilm, 17).unwrap();
        let file = dir.path().join("mobile_bright.cube");
        lut.write_file(&file).unwrap();

        let parsed = CubeLut3D::parse_file(&file).unwrap();
        assert_eq!(parsed.size, 17);
        assert_eq!(parsed.data.len(), 17 * 17 * 17);

        // Overcast midtone gray (0.37) should brighten cleanly for mobile screens.
        let lifted = parsed.sample_tetrahedral([0.37, 0.37, 0.37]);
        let luma_in = 0.37;
        let luma_out = 0.2126 * lifted[0] + 0.7152 * lifted[1] + 0.0722 * lifted[2];
        assert!(
            luma_out > luma_in + 0.08,
            "expected MobileBrightFilm to lift midtone luma, got {luma_out:.3} from {luma_in:.3}"
        );
    }

    #[test]
    fn alpine_kodak_cools_shadows_and_warms_amber() {
        let lut = build_preset_lut(LutPreset::AlpineKodak2383, 17).unwrap();
        let shadow = lut.sample_tetrahedral([0.15, 0.15, 0.15]);
        assert!(shadow[2] > shadow[0], "shadows should cool toward slate blue: {shadow:?}");
        let warm = lut.sample_tetrahedral([0.78, 0.62, 0.18]);
        assert!(warm[0] > warm[2], "warm highlights should stay golden: {warm:?}");
    }
}

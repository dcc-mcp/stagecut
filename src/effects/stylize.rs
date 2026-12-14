//! Pure-Rust Rayon-parallel stylized shader pipeline:
//! - 4-sector Kuwahara painterly brushwork filter
//! - Soft cel-shading tone steps
//! - 3x3 Sobel obsidian ink contour outlines
//! - 45-degree rotated graphic halftone dots
//! - Radial chromatic aberration
//! - Warm film highlight halation bloom
//!
//! Pass boundaries align 1:1 with the planned WGSL/GPU compute render graph so
//! declarative parameters remain stable across CPU and GPU backends.

use image::RgbaImage;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_ink_threshold() -> f32 {
    0.22
}

/// Curated stylized visual shader presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StylizePreset {
    #[default]
    None,
    /// High-contrast tactical graphic look: crisp brushwork, Sobel obsidian ink lines, subtle halftones, radial RGB fringe.
    ValorantGraphic,
    /// Expressive hand-painted oil/gouache look: stronger Kuwahara brushwork, softer ink lines, gentle cel stepping.
    ArcanePainterly,
    /// Clean comic/ink blueprint stylization without chromatic aberration.
    GraphicInk,
}

/// Declarative per-scene or global stylization shader parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StylizeConfig {
    /// Named preset baseline. Individual numeric fields below override preset values when non-zero.
    #[serde(default)]
    pub preset: StylizePreset,
    /// Kuwahara painterly brush radius in pixels (0 = off, 2..=4 typical).
    #[serde(default)]
    #[schemars(range(min = 0, max = 6))]
    pub kuwahara_radius: u32,
    /// Blend between source pixels and Kuwahara brushwork (0.0..=1.0).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub painterly_mix: f32,
    /// Soft cel-shading tonal levels (0 = off, 8..=16 typical).
    #[serde(default)]
    #[schemars(range(min = 0, max = 32))]
    pub cel_levels: u32,
    /// 3x3 Sobel obsidian ink contour opacity (0.0..=1.0).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub ink_strength: f32,
    /// 3x3 Sobel edge detection luminance gradient threshold (0.05..=0.80).
    #[serde(default = "default_ink_threshold")]
    #[schemars(range(min = 0.05, max = 0.80))]
    pub ink_threshold: f32,
    /// 45-degree halftone dot pattern intensity in mid-shadows (0.0..=0.60).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 0.60))]
    pub halftone_strength: f32,
    /// Radial chromatic aberration shift in pixels at frame corners (0.0..=8.0).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 8.0))]
    pub chroma_aberration: f32,
    /// Warm Kodak 5219-style red-orange highlight halation glow strength (0.0..=1.0).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub halation: f32,
}

impl Default for StylizeConfig {
    fn default() -> Self {
        Self {
            preset: StylizePreset::None,
            kuwahara_radius: 0,
            painterly_mix: 0.0,
            cel_levels: 0,
            ink_strength: 0.0,
            ink_threshold: default_ink_threshold(),
            halftone_strength: 0.0,
            chroma_aberration: 0.0,
            halation: 0.0,
        }
    }
}

impl StylizeConfig {
    pub fn valorant_graphic() -> Self {
        Self {
            preset: StylizePreset::ValorantGraphic,
            kuwahara_radius: 3,
            painterly_mix: 0.82,
            cel_levels: 14,
            ink_strength: 0.62,
            ink_threshold: 0.20,
            halftone_strength: 0.16,
            chroma_aberration: 2.2,
            halation: 0.14,
        }
    }

    pub fn arcane_painterly() -> Self {
        Self {
            preset: StylizePreset::ArcanePainterly,
            kuwahara_radius: 4,
            painterly_mix: 0.90,
            cel_levels: 12,
            ink_strength: 0.48,
            ink_threshold: 0.23,
            halftone_strength: 0.08,
            chroma_aberration: 1.4,
            halation: 0.18,
        }
    }

    pub fn graphic_ink() -> Self {
        Self {
            preset: StylizePreset::GraphicInk,
            kuwahara_radius: 2,
            painterly_mix: 0.65,
            cel_levels: 10,
            ink_strength: 0.72,
            ink_threshold: 0.19,
            halftone_strength: 0.12,
            chroma_aberration: 0.0,
            halation: 0.0,
        }
    }

    fn resolve(&self) -> Self {
        let base = match self.preset {
            StylizePreset::None => Self::default(),
            StylizePreset::ValorantGraphic => Self::valorant_graphic(),
            StylizePreset::ArcanePainterly => Self::arcane_painterly(),
            StylizePreset::GraphicInk => Self::graphic_ink(),
        };
        Self {
            preset: self.preset,
            kuwahara_radius: if self.kuwahara_radius > 0 {
                self.kuwahara_radius.min(6)
            } else {
                base.kuwahara_radius
            },
            painterly_mix: if self.painterly_mix > 0.0 {
                self.painterly_mix.clamp(0.0, 1.0)
            } else {
                base.painterly_mix
            },
            cel_levels: if self.cel_levels > 0 {
                self.cel_levels.min(32)
            } else {
                base.cel_levels
            },
            ink_strength: if self.ink_strength > 0.0 {
                self.ink_strength.clamp(0.0, 1.0)
            } else {
                base.ink_strength
            },
            ink_threshold: if (self.ink_threshold - default_ink_threshold()).abs() > 1e-4 {
                self.ink_threshold.clamp(0.05, 0.80)
            } else {
                base.ink_threshold
            },
            halftone_strength: if self.halftone_strength > 0.0 {
                self.halftone_strength.clamp(0.0, 0.60)
            } else {
                base.halftone_strength
            },
            chroma_aberration: if self.chroma_aberration > 0.0 {
                self.chroma_aberration.clamp(0.0, 8.0)
            } else {
                base.chroma_aberration
            },
            halation: if self.halation > 0.0 {
                self.halation.clamp(0.0, 1.0)
            } else {
                base.halation
            },
        }
    }
}

pub fn is_stylize_active(cfg: &StylizeConfig) -> bool {
    let r = cfg.resolve();
    (r.kuwahara_radius > 0 && r.painterly_mix > 1e-4)
        || r.cel_levels >= 4
        || r.ink_strength > 1e-4
        || r.halftone_strength > 1e-4
        || r.chroma_aberration > 1e-4
        || r.halation > 1e-4
}

#[inline]
fn sample_bilinear_rgba(raw: &[u8], w: usize, h: usize, fx: f32, fy: f32) -> [f32; 3] {
    let x = fx.clamp(0.0, (w - 1) as f32);
    let y = fy.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let dx = x - x0 as f32;
    let dy = y - y0 as f32;

    let i00 = (y0 * w + x0) * 4;
    let i10 = (y0 * w + x1) * 4;
    let i01 = (y1 * w + x0) * 4;
    let i11 = (y1 * w + x1) * 4;

    let w00 = (1.0 - dx) * (1.0 - dy);
    let w10 = dx * (1.0 - dy);
    let w01 = (1.0 - dx) * dy;
    let w11 = dx * dy;

    [
        (raw[i00] as f32 * w00
            + raw[i10] as f32 * w10
            + raw[i01] as f32 * w01
            + raw[i11] as f32 * w11)
            / 255.0,
        (raw[i00 + 1] as f32 * w00
            + raw[i10 + 1] as f32 * w10
            + raw[i01 + 1] as f32 * w01
            + raw[i11 + 1] as f32 * w11)
            / 255.0,
        (raw[i00 + 2] as f32 * w00
            + raw[i10 + 2] as f32 * w10
            + raw[i01 + 2] as f32 * w01
            + raw[i11 + 2] as f32 * w11)
            / 255.0,
    ]
}

fn kuwahara_pass(src: &[u8], w: usize, h: usize, radius: usize, mix: f32) -> Vec<u8> {
    let stride = w * 4;
    let mut dst = vec![255_u8; src.len()];
    let r = radius as isize;
    let count = ((radius + 1) * (radius + 1)) as f32;
    let inv_count = 1.0 / count;
    let quads: [(isize, isize, isize, isize); 4] =
        [(-r, 0, -r, 0), (0, r, -r, 0), (-r, 0, 0, r), (0, r, 0, r)];

    dst.par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y_u, row)| {
            let y = y_u as isize;
            for x_u in 0..w {
                let x = x_u as isize;
                let mut best_var = f32::MAX;
                let mut best_rgb = [0.0_f32; 3];

                for &(x0, x1, y0, y1) in &quads {
                    let mut sr = 0.0_f32;
                    let mut sg = 0.0_f32;
                    let mut sb = 0.0_f32;
                    let mut sum_luma = 0.0_f32;
                    let mut sq_luma = 0.0_f32;

                    for dy in y0..=y1 {
                        let py = (y + dy).clamp(0, (h - 1) as isize) as usize;
                        let row_off = py * stride;
                        for dx in x0..=x1 {
                            let px = (x + dx).clamp(0, (w - 1) as isize) as usize;
                            let idx = row_off + px * 4;
                            let pr = src[idx] as f32;
                            let pg = src[idx + 1] as f32;
                            let pb = src[idx + 2] as f32;
                            sr += pr;
                            sg += pg;
                            sb += pb;
                            let lum = 0.299 * pr + 0.587 * pg + 0.114 * pb;
                            sum_luma += lum;
                            sq_luma += lum * lum;
                        }
                    }
                    let ml = sum_luma * inv_count;
                    let var = (sq_luma * inv_count - ml * ml).max(0.0);
                    if var < best_var {
                        best_var = var;
                        best_rgb = [sr * inv_count, sg * inv_count, sb * inv_count];
                    }
                }

                let off = x_u * 4;
                let src_i = y_u * stride + off;
                row[off] = (src[src_i] as f32 * (1.0 - mix) + best_rgb[0] * mix)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                row[off + 1] = (src[src_i + 1] as f32 * (1.0 - mix) + best_rgb[1] * mix)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                row[off + 2] = (src[src_i + 2] as f32 * (1.0 - mix) + best_rgb[2] * mix)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                row[off + 3] = src[src_i + 3];
            }
        });

    dst
}

/// Downsampled 1/4-res highlight mask blurred in two separable passes for warm film halation.
pub(crate) fn compute_halation_map_rgba(src: &[u8], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let dw = (w / 4).max(16);
    let dh = (h / 4).max(16);
    let mut hi = vec![0.0_f32; dw * dh];
    for y in 0..dh {
        let sy = (y * 4).min(h - 1);
        for x in 0..dw {
            let sx = (x * 4).min(w - 1);
            let i = (sy * w + sx) * 4;
            let lum = (0.2126 * src[i] as f32
                + 0.7152 * src[i + 1] as f32
                + 0.0722 * src[i + 2] as f32)
                / 255.0;
            hi[y * dw + x] = ((lum - 0.74) / 0.26).clamp(0.0, 1.0).powf(1.6);
        }
    }
    let mut tmp = vec![0.0_f32; dw * dh];
    let rad = 5_isize;
    let norm = (2 * rad + 1) as f32;
    for _pass in 0..2 {
        for y in 0..dh {
            for x in 0..dw {
                let mut sum = 0.0_f32;
                for d in -rad..=rad {
                    let nx = (x as isize + d).clamp(0, (dw - 1) as isize) as usize;
                    sum += hi[y * dw + nx];
                }
                tmp[y * dw + x] = sum / norm;
            }
        }
        for y in 0..dh {
            for x in 0..dw {
                let mut sum = 0.0_f32;
                for d in -rad..=rad {
                    let ny = (y as isize + d).clamp(0, (dh - 1) as isize) as usize;
                    sum += tmp[ny * dw + x];
                }
                hi[y * dw + x] = sum / norm;
            }
        }
    }
    (hi, dw, dh)
}

/// Apply warm Kodak 5219-style highlight halation bloom in-place on an RGBA image.
pub fn apply_halation(img: &mut RgbaImage, strength: f32) {
    let s = strength.clamp(0.0, 1.0);
    if s <= 1e-4 {
        return;
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let (hal_buf, dw, dh) = compute_halation_map_rgba(img.as_raw(), w, h);
    let stride = w * 4;
    img.as_mut()
        .par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let hy = (y / 4).min(dh - 1);
            let hrow = hy * dw;
            for x in 0..w {
                let hx = (x / 4).min(dw - 1);
                let hval = hal_buf[hrow + hx] * s;
                if hval > 0.001 {
                    let off = x * 4;
                    let r = row[off] as f32 / 255.0;
                    let g = row[off + 1] as f32 / 255.0;
                    let b = row[off + 2] as f32 / 255.0;
                    let hr = (hval * 1.00).min(0.65);
                    let hg = (hval * 0.36).min(0.40);
                    let hb = (hval * 0.14).min(0.20);
                    row[off] = ((1.0 - (1.0 - r) * (1.0 - hr)) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    row[off + 1] = ((1.0 - (1.0 - g) * (1.0 - hg)) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    row[off + 2] = ((1.0 - (1.0 - b) * (1.0 - hb)) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        });
}

/// Apply the complete pure-Rust stylization pass graph in-place on an RGBA image.
pub fn apply_stylize(img: &mut RgbaImage, cfg: &StylizeConfig) {
    let r = cfg.resolve();
    if !is_stylize_active(&r) {
        return;
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 {
        return;
    }

    let painted: Vec<u8> = if r.kuwahara_radius > 0 && r.painterly_mix > 1e-4 {
        kuwahara_pass(img.as_raw(), w, h, r.kuwahara_radius as usize, r.painterly_mix)
    } else {
        img.as_raw().to_vec()
    };

    let halation = if r.halation > 1e-4 {
        Some(compute_halation_map_rgba(&painted, w, h))
    } else {
        None
    };

    let stride = w * 4;
    let inv_w = 1.0 / w as f32;
    let inv_h = 1.0 / h as f32;
    let painted_ref: &[u8] = &painted;
    let hal_ref = halation.as_ref();

    img.as_mut()
        .par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let dy_c = y as f32 * inv_h - 0.5;
            for x in 0..w {
                let off = x * 4;
                let src_i = y * stride + off;
                let dx_c = x as f32 * inv_w - 0.5;

                // 1. Base color with optional radial chromatic aberration
                let mut rgb = if r.chroma_aberration > 0.05 {
                    let ca_x = dx_c * r.chroma_aberration * 2.4;
                    let ca_y = dy_c * r.chroma_aberration * 2.4;
                    let rs = sample_bilinear_rgba(painted_ref, w, h, x as f32 + ca_x, y as f32 + ca_y)[0];
                    let gs = painted_ref[src_i + 1] as f32 / 255.0;
                    let bs = sample_bilinear_rgba(painted_ref, w, h, x as f32 - ca_x, y as f32 - ca_y)[2];
                    [rs, gs, bs]
                } else {
                    [
                        painted_ref[src_i] as f32 / 255.0,
                        painted_ref[src_i + 1] as f32 / 255.0,
                        painted_ref[src_i + 2] as f32 / 255.0,
                    ]
                };

                // 2. Soft cel-shading tonal stepping
                if r.cel_levels >= 4 {
                    let lv = r.cel_levels as f32;
                    let cel_mix = 0.42;
                    for c in &mut rgb {
                        let q = (*c * lv).round() / lv;
                        *c = *c * (1.0 - cel_mix) + q * cel_mix;
                    }
                }

                // 3. 3x3 Sobel obsidian-navy ink contour outlines
                if r.ink_strength > 0.01 && x > 0 && x + 1 < w && y > 0 && y + 1 < h {
                    let lum_at = |px: usize, py: usize| -> f32 {
                        let idx = (py * w + px) * 4;
                        (0.299 * painted_ref[idx] as f32
                            + 0.587 * painted_ref[idx + 1] as f32
                            + 0.114 * painted_ref[idx + 2] as f32)
                            / 255.0
                    };
                    let tl = lum_at(x - 1, y - 1);
                    let t = lum_at(x, y - 1);
                    let tr = lum_at(x + 1, y - 1);
                    let l = lum_at(x - 1, y);
                    let rr = lum_at(x + 1, y);
                    let bl = lum_at(x - 1, y + 1);
                    let b = lum_at(x, y + 1);
                    let br = lum_at(x + 1, y + 1);
                    let gx = (tr + 2.0 * rr + br) - (tl + 2.0 * l + bl);
                    let gy = (bl + 2.0 * b + br) - (tl + 2.0 * t + tr);
                    let mag = (gx * gx + gy * gy).sqrt();
                    let lo = r.ink_threshold;
                    let hi = lo + 0.18;
                    let edge = ((mag - lo) / (hi - lo)).clamp(0.0, 1.0);
                    if edge > 0.0 {
                        let ink_w = edge * r.ink_strength;
                        rgb[0] = rgb[0] * (1.0 - ink_w) + 0.039 * ink_w;
                        rgb[1] = rgb[1] * (1.0 - ink_w) + 0.063 * ink_w;
                        rgb[2] = rgb[2] * (1.0 - ink_w) + 0.094 * ink_w;
                    }
                }

                // 4. Rotated 45-degree graphic halftone dots in mid-shadows
                if r.halftone_strength > 0.005 {
                    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                    if luma < 0.52 {
                        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
                        let u = (x as f32 * inv_sqrt2 + y as f32 * inv_sqrt2) / 5.8;
                        let v = (-(x as f32) * inv_sqrt2 + (y as f32) * inv_sqrt2) / 5.8;
                        let fu = u.fract().abs() - 0.5;
                        let fv = v.fract().abs() - 0.5;
                        let dist = (fu * fu + fv * fv).sqrt();
                        let dot_r = (1.0 - luma * 1.9).clamp(0.0, 1.0) * 0.36;
                        if dist < dot_r {
                            let dim = 1.0 - r.halftone_strength * (1.0 - dist / dot_r.max(0.01));
                            rgb[0] *= dim;
                            rgb[1] *= dim;
                            rgb[2] *= dim;
                        }
                    }
                }

                // 5. Warm film highlight halation bloom
                if let Some((hal_buf, dw, dh)) = hal_ref {
                    let hx = (x / 4).min(*dw - 1);
                    let hy = (y / 4).min(*dh - 1);
                    let hval = hal_buf[hy * *dw + hx] * r.halation;
                    if hval > 0.001 {
                        let hr = (hval * 1.00).min(0.65);
                        let hg = (hval * 0.36).min(0.40);
                        let hb = (hval * 0.14).min(0.20);
                        rgb[0] = 1.0 - (1.0 - rgb[0]) * (1.0 - hr);
                        rgb[1] = 1.0 - (1.0 - rgb[1]) * (1.0 - hg);
                        rgb[2] = 1.0 - (1.0 - rgb[2]) * (1.0 - hb);
                    }
                }

                row[off] = (rgb[0] * 255.0).round().clamp(0.0, 255.0) as u8;
                row[off + 1] = (rgb[1] * 255.0).round().clamp(0.0, 255.0) as u8;
                row[off + 2] = (rgb[2] * 255.0).round().clamp(0.0, 255.0) as u8;
                row[off + 3] = painted_ref[src_i + 3];
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn default_stylize_is_noop() {
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([120, 140, 160, 255]));
        let orig = img.clone();
        apply_stylize(&mut img, &StylizeConfig::default());
        assert_eq!(img, orig);
    }

    #[test]
    fn valorant_graphic_draws_ink_on_high_contrast_edge() {
        let mut img = RgbaImage::from_pixel(48, 48, Rgba([220, 220, 220, 255]));
        for y in 0..48 {
            for x in 0..24 {
                img.put_pixel(x, y, Rgba([40, 60, 90, 255]));
            }
        }
        let cfg = StylizeConfig {
            preset: StylizePreset::ValorantGraphic,
            ..Default::default()
        };
        apply_stylize(&mut img, &cfg);
        // Pixel right on the vertical boundary (x=24) should be darkened by Sobel ink.
        let edge_px = img[(24, 24)];
        assert!(
            edge_px[0] < 160,
            "expected obsidian ink darkening along contrast boundary, got {edge_px:?}"
        );
    }

    #[test]
    fn halation_adds_warm_glow_around_bright_spot() {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([30, 30, 35, 255]));
        for y in 24..40 {
            for x in 24..40 {
                img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        apply_halation(&mut img, 0.5);
        // Just outside the bright square, red channel should bloom noticeably more than blue.
        let halo = img[(42, 32)];
        let dr = halo[0].saturating_sub(30);
        let db = halo[2].saturating_sub(35);
        assert!(
            dr >= 8 && dr > db * 2,
            "expected warm red-orange halation bloom (dr={dr}, db={db}), got {halo:?}"
        );
    }
}

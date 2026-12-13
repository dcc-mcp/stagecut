//! Cinematic color grading presets, tone adjustments, vignette, and film grain.

use image::RgbaImage;
use rayon::prelude::*;

use crate::screenplay::{ColorGrade, ColorPreset};

pub(crate) fn is_color_grade_active(grade: &ColorGrade) -> bool {
    grade.preset != ColorPreset::None
        || grade.exposure.abs() > 1e-4
        || grade.contrast.abs() > 1e-4
        || grade.saturation.abs() > 1e-4
        || grade.temperature.abs() > 1e-4
        || grade.vignette > 1e-4
        || grade.grain > 1e-4
}

pub(crate) fn apply_color_grade(img: &mut RgbaImage, grade: &ColorGrade, frame_seed: u64) {
    if !is_color_grade_active(grade) {
        return;
    }
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    let (preset_exp, preset_con, preset_sat, preset_temp, preset_vig) = match grade.preset {
        ColorPreset::None => (0.0, 0.0, 0.0, 0.0, 0.0),
        ColorPreset::CinematicTealOrange => (0.02, 0.16, 0.08, 0.05, 0.22),
        ColorPreset::WarmSunset => (0.06, 0.08, 0.16, 0.36, 0.14),
        ColorPreset::FujiFilm => (0.03, 0.10, -0.06, -0.04, 0.12),
        ColorPreset::VividPop => (0.05, 0.18, 0.28, 0.04, 0.05),
        ColorPreset::MoodyDark => (-0.12, 0.22, -0.18, -0.12, 0.34),
        ColorPreset::BwFilm => (0.02, 0.24, -1.0, 0.0, 0.24),
    };

    let exposure = (grade.exposure + preset_exp).clamp(-1.0, 1.0);
    let exp_mult = 2.0_f32.powf(exposure * 1.15);
    let contrast = (1.0 + (grade.contrast + preset_con).clamp(-0.9, 1.0)).max(0.1);
    let saturation = (1.0 + (grade.saturation + preset_sat).clamp(-1.0, 1.0)).max(0.0);
    let temp = (grade.temperature + preset_temp).clamp(-1.0, 1.0);
    let vignette = (grade.vignette + preset_vig).clamp(0.0, 1.0);
    let grain = grade.grain.clamp(0.0, 1.0);
    let preset = grade.preset;

    let stride = w as usize * 4;
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;

    img.as_mut()
        .par_chunks_exact_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let v = (2.0 * (y as f32 + 0.5) * inv_h) - 1.0;
            for x in 0..w as usize {
                let off = x * 4;
                let mut r = row[off] as f32 / 255.0;
                let mut g = row[off + 1] as f32 / 255.0;
                let mut b = row[off + 2] as f32 / 255.0;

                // Exposure
                r *= exp_mult;
                g *= exp_mult;
                b *= exp_mult;

                // White balance / temperature shift
                if temp.abs() > 1e-4 {
                    r += temp * 0.08;
                    g += temp * 0.015;
                    b -= temp * 0.09;
                }

                // Split-tone / film curve presets
                match preset {
                    ColorPreset::CinematicTealOrange => {
                        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        let sh = (1.0 - lum).clamp(0.0, 1.0).powf(1.4);
                        let hi = lum.clamp(0.0, 1.0).powf(1.3);
                        // Teal shadows, warm skin/highlight tones
                        r += hi * 0.065 - sh * 0.055;
                        g += sh * 0.025 + hi * 0.015;
                        b += sh * 0.095 - hi * 0.060;
                    }
                    ColorPreset::FujiFilm => {
                        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        let sh = (1.0 - lum).clamp(0.0, 1.0);
                        // Slight lifted milky shadows + green/cyan classic film tint
                        r = r * 0.96 + 0.025;
                        g = g * 0.99 + 0.032 + sh * 0.018;
                        b = b * 0.98 + 0.035 + sh * 0.012;
                    }
                    ColorPreset::WarmSunset => {
                        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        r += 0.045 * lum + 0.02;
                        g += 0.015 * lum;
                        b -= 0.035 * (1.0 - lum);
                    }
                    ColorPreset::MoodyDark => {
                        // Subtle deep blue shadow crush
                        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        if lum < 0.35 {
                            b += (0.35 - lum) * 0.07;
                        }
                    }
                    ColorPreset::None | ColorPreset::VividPop | ColorPreset::BwFilm => {}
                }

                // Contrast around midpoint 0.5
                r = (r - 0.5) * contrast + 0.5;
                g = (g - 0.5) * contrast + 0.5;
                b = (b - 0.5) * contrast + 0.5;

                // Saturation
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = lum + (r - lum) * saturation;
                g = lum + (g - lum) * saturation;
                b = lum + (b - lum) * saturation;

                // Optical radial vignette
                if vignette > 1e-4 {
                    let u = (2.0 * (x as f32 + 0.5) * inv_w) - 1.0;
                    let r2 = (u * u + v * v) * 0.5;
                    let falloff = (1.0 - vignette * 0.65 * r2 * (1.8 - r2 * 0.8)).clamp(0.15, 1.0);
                    r *= falloff;
                    g *= falloff;
                    b *= falloff;
                }

                // Deterministic fine organic film grain
                if grain > 1e-4 {
                    let n = fast_noise(x as u64, y as u64, frame_seed);
                    let delta = (n - 0.5) * 0.14 * grain;
                    r += delta;
                    g += delta;
                    b += delta;
                }

                row[off] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
                row[off + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
                row[off + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        });
}

#[inline]
fn fast_noise(x: u64, y: u64, seed: u64) -> f32 {
    let mut h = x
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(y.wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add(seed.wrapping_mul(0x94D0_49BB_1331_11EB));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h & 0xFFFF) as f32) / 65535.0
}

//! Cinematic color grading presets, `.cube` 3D LUT tetrahedral lookup, tone adjustments,
//! highlight halation, vignette, and organic film grain.

use std::path::Path;

use image::RgbaImage;
use rayon::prelude::*;

use crate::effects::lut3d::{cached_file_lut, cached_preset_lut, AscCdl, LutInputSpace, LutPreset};
use crate::effects::stylize::apply_halation;
use crate::screenplay::{ColorGrade, ColorPreset};

fn preset_to_lut3d(preset: ColorPreset) -> Option<LutPreset> {
    match preset {
        ColorPreset::MobileBrightFilm => Some(LutPreset::MobileBrightFilm),
        ColorPreset::NaturalCinema => Some(LutPreset::NaturalCinema),
        ColorPreset::AlpineKodak2383 => Some(LutPreset::AlpineKodak2383),
        ColorPreset::GoldenAmber => Some(LutPreset::GoldenAmber),
        ColorPreset::ValorantGraphic => Some(LutPreset::ValorantGraphic),
        _ => None,
    }
}

fn bail_invalid_linear_lut() {
    // Render paths are infallible; compile validation guarantees this never triggers
    // for a validated screenplay. Surface the contract loudly if a caller bypasses it.
    unreachable!("linear 3D LUT requires explicit color.lut_input_space=linear_rec709");
}

pub(crate) fn is_color_grade_active(grade: &ColorGrade) -> bool {
    grade.preset != ColorPreset::None
        || grade.lut_path.as_deref().is_some_and(|p| !p.trim().is_empty())
        || grade.exposure.abs() > 1e-4
        || grade.contrast.abs() > 1e-4
        || grade.saturation.abs() > 1e-4
        || grade.temperature.abs() > 1e-4
        || grade.vignette > 1e-4
        || grade.grain > 1e-4
        || grade.halation > 1e-4
        || grade.white_balance.is_some_and(|v| (v - 0.5).abs() > 1e-4)
        || grade.highlight_rolloff.is_some_and(|v| v > 1e-4)
        || grade.cdl.is_some_and(|c| c != AscCdl::default())
}

pub(crate) fn apply_color_grade(img: &mut RgbaImage, grade: &ColorGrade, frame_seed: u64) {
    if !is_color_grade_active(grade) {
        return;
    }
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    // 1. Optional ASC CDL (Slope / Offset / Power / Saturation) in linear light,
    //    before the 3D LUT and analytic grading. Identity by default so UI colors stay exact.
    if let Some(cdl) = grade.cdl.as_ref() {
        if *cdl != AscCdl::default() {
            let stride = w as usize * 4;
            img.as_mut().par_chunks_exact_mut(stride).for_each(|row| {
                for px in row.chunks_exact_mut(4) {
                    let linear = [
                        srgb_to_linear(px[0]),
                        srgb_to_linear(px[1]),
                        srgb_to_linear(px[2]),
                    ];
                    let graded = cdl.apply(linear);
                    px[0] = linear_to_srgb(graded[0]);
                    px[1] = linear_to_srgb(graded[1]);
                    px[2] = linear_to_srgb(graded[2]);
                }
            });
        }
    }

    // 2. Apply external `.cube` 3D LUT or built-in tetrahedral 3D LUT preset.
    let intensity = grade.lut_intensity.clamp(0.0, 1.0);
    if intensity > 1e-4 {
        if let Some(raw_path) = grade.lut_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(lut) = cached_file_lut(Path::new(raw_path)) {
                if lut.input_space == LutInputSpace::LinearRec709
                    && grade.lut_input_space != Some(LutInputSpace::LinearRec709)
                {
                    bail_invalid_linear_lut();
                }
                let linear_input = grade.lut_input_space == Some(LutInputSpace::LinearRec709);
                lut.apply_to_image(img, intensity, None, linear_input);
            }
        } else if let Some(lut_preset) = preset_to_lut3d(grade.preset) {
            let lut = cached_preset_lut(lut_preset);
            lut.apply_to_image(img, intensity, None, false);
        }
    }

    // 3. Apply analytic preset curves + explicit tone, vignette, and film grain controls.
    let (preset_exp, preset_con, preset_sat, preset_temp, preset_vig) = match grade.preset {
        ColorPreset::None
        | ColorPreset::MobileBrightFilm
        | ColorPreset::NaturalCinema
        | ColorPreset::AlpineKodak2383
        | ColorPreset::GoldenAmber
        | ColorPreset::ValorantGraphic => (0.0, 0.0, 0.0, 0.0, 0.0),
        ColorPreset::CinematicTealOrange => (0.02, 0.16, 0.08, 0.05, 0.22),
        ColorPreset::WarmSunset => (0.06, 0.08, 0.16, 0.36, 0.14),
        ColorPreset::FujiFilm => (0.03, 0.10, -0.06, -0.04, 0.12),
        ColorPreset::VividPop => (0.05, 0.18, 0.28, 0.04, 0.05),
        ColorPreset::MoodyDark => (-0.12, 0.22, -0.18, -0.12, 0.34),
        ColorPreset::BwFilm => (0.02, 0.24, -1.0, 0.0, 0.24),
    };

    let exposure = (grade.exposure + preset_exp).clamp(-1.0, 1.0);
    let contrast_delta = (grade.contrast + preset_con).clamp(-0.9, 1.0);
    let saturation_delta = (grade.saturation + preset_sat).clamp(-1.0, 1.0);
    let temp = (grade.temperature + preset_temp).clamp(-1.0, 1.0);
    let vignette = (grade.vignette + preset_vig).clamp(0.0, 1.0);
    let grain = grade.grain.clamp(0.0, 1.0);
    let preset = grade.preset;

    let has_analytic_split = matches!(
        preset,
        ColorPreset::CinematicTealOrange
            | ColorPreset::FujiFilm
            | ColorPreset::WarmSunset
            | ColorPreset::MoodyDark
    );
    let needs_tone_pass = has_analytic_split
        || exposure.abs() > 1e-4
        || contrast_delta.abs() > 1e-4
        || saturation_delta.abs() > 1e-4
        || temp.abs() > 1e-4
        || vignette > 1e-4
        || grain > 1e-4
        || grade.white_balance.is_some_and(|v| (v - 0.5).abs() > 1e-4)
        || grade.highlight_rolloff.is_some_and(|v| v > 1e-4);

    if needs_tone_pass {
        let exp_mult = 2.0_f32.powf(exposure * 1.15);
        let contrast = (1.0 + contrast_delta).max(0.1);
        let saturation = (1.0 + saturation_delta).max(0.0);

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

                    r *= exp_mult;
                    g *= exp_mult;
                    b *= exp_mult;

                    if temp.abs() > 1e-4 {
                        r += temp * 0.08;
                        g += temp * 0.015;
                        b -= temp * 0.09;
                    }

                    // Optional neutral-preserving white balance: warm highlights,
                    // cool shadows, with Rec.709 gray left intact at 0.5.
                    // Weighting by (luma - 0.5) means all three channels cancel at mid gray.
                    if let Some(wb) = grade.white_balance {
                        let delta = (wb.clamp(0.0, 1.0) - 0.5) * 2.0;
                        if delta.abs() > 1e-4 {
                            let pre_luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
                            let split = pre_luma - 0.5;
                            let hi = split.max(0.0).powf(1.4);
                            let sh = (-split).max(0.0).powf(1.4);
                            r += delta * (0.16 * hi - 0.08 * sh);
                            g += delta * (0.028 * hi - 0.012 * sh);
                            b += delta * (-0.08 * hi + 0.16 * sh);
                        }
                    }

                    // Optional smooth highlight shoulder after exposure. Identity at 0,
                    // and monotonic / continuous through the knee to avoid hard clipping.
                    if let Some(roll) = grade.highlight_rolloff {
                        let k = roll.clamp(0.0, 1.0);
                        if k > 1e-4 {
                            // Smooth C1 shoulder: above the knee, compress the remaining
                            // headroom by `k` with a continuous slope at the join.
                            let knee = 0.65;
                            let shoulder = |c: f32| -> f32 {
                                if c <= knee {
                                    c
                                } else {
                                    let over = c - knee;
                                    let span = (1.0 - knee) * (1.0 - 0.75 * k);
                                    knee + span * (1.0 - (-over / span).exp())
                                }
                            };
                            r += k * (shoulder(r) - r);
                            g += k * (shoulder(g) - g);
                            b += k * (shoulder(b) - b);
                        }
                    }

                    match preset {
                        ColorPreset::CinematicTealOrange => {
                            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                            let sh = (1.0 - lum).clamp(0.0, 1.0).powf(1.4);
                            let hi = lum.clamp(0.0, 1.0).powf(1.3);
                            r += hi * 0.065 - sh * 0.055;
                            g += sh * 0.025 + hi * 0.015;
                            b += sh * 0.095 - hi * 0.060;
                        }
                        ColorPreset::FujiFilm => {
                            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                            let sh = (1.0 - lum).clamp(0.0, 1.0);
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
                            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                            if lum < 0.35 {
                                b += (0.35 - lum) * 0.07;
                            }
                        }
                        _ => {}
                    }

                    r = (r - 0.5) * contrast + 0.5;
                    g = (g - 0.5) * contrast + 0.5;
                    b = (b - 0.5) * contrast + 0.5;

                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    r = lum + (r - lum) * saturation;
                    g = lum + (g - lum) * saturation;
                    b = lum + (b - lum) * saturation;

                    if vignette > 1e-4 {
                        let u = (2.0 * (x as f32 + 0.5) * inv_w) - 1.0;
                        let r2 = (u * u + v * v) * 0.5;
                        let falloff =
                            (1.0 - vignette * 0.65 * r2 * (1.8 - r2 * 0.8)).clamp(0.15, 1.0);
                        r *= falloff;
                        g *= falloff;
                        b *= falloff;
                    }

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

    // 3. Optional warm film highlight halation bloom.
    if grade.halation > 1e-4 {
        apply_halation(img, grade.halation);
    }
}

#[inline]
pub(crate) fn srgb_to_linear(u8_value: u8) -> f32 {
    let v = u8_value as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub(crate) fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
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

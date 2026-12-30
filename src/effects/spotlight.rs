use image::RgbaImage;
use rayon::prelude::*;

use crate::compositor::{interval_fade, is_interval_active};
use crate::motion::CursorTrack;
use crate::scaling::View;
use crate::screenplay::{Spotlight, SpotlightShape};

use super::{round_rect_distance, soft_blur};

#[derive(PartialEq)]
struct Aperture {
    center: [f32; 2],
    half: [f32; 2],
    shape: SpotlightShape,
    radius: f32,
    feather: f32,
    has_rim: bool,
    opacity: f32,
}

impl Aperture {
    fn signed_distance(&self, x: f32, y: f32) -> f32 {
        let dx = (x - self.center[0]).abs();
        let dy = (y - self.center[1]).abs();
        let [w, h] = self.half;
        match self.shape {
            SpotlightShape::RoundedRect => {
                let outer = round_rect_distance(dx, dy, w, h, self.radius);
                if outer > 0.0 {
                    outer
                } else {
                    // Negative signed distance inside the aperture for crisp inner rim evaluation.
                    let qx = dx - (w - self.radius);
                    let qy = dy - (h - self.radius);
                    if qx > 0.0 && qy > 0.0 {
                        (qx * qx + qy * qy).sqrt() - self.radius
                    } else {
                        (dx - w).max(dy - h)
                    }
                }
            }
            SpotlightShape::Ellipse => {
                let u = dx / w;
                let v = dy / h;
                let length = (u * u + v * v).sqrt();
                if length <= 1e-6 {
                    return -w.min(h);
                }
                (length - 1.0) * length / ((u / w).powi(2) + (v / h).powi(2)).sqrt()
            }
        }
    }

    /// Returns `(coverage, rim_strength)`:
    /// - `coverage` in `[0, opacity]`: `opacity` inside the focus aperture, smoothstepped to `0` across `feather`.
    /// - `rim_strength` in `[0, opacity]`: delicate anti-aliased halo tightly hugging the aperture boundary (`0..2.2px`).
    fn sample(&self, x: f32, y: f32, rim_width: f32) -> (f32, f32) {
        let dx = (x - self.center[0]).abs();
        let dy = (y - self.center[1]).abs();
        let [w, h] = self.half;
        if dx >= w + self.feather && dy >= h + self.feather {
            return (0.0, 0.0);
        }
        let dist = self.signed_distance(x, y);
        let coverage = if dist <= 0.0 {
            self.opacity
        } else if dist >= self.feather {
            0.0
        } else {
            let t = (dist / self.feather).clamp(0.0, 1.0);
            // Quintic C2 smootherstep eliminates Mach-band shelf lines on pure white webpages!
            let s = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
            self.opacity * (1.0 - s)
        };
        let rim = if self.has_rim && rim_width > 0.0 && dist >= -0.4 && dist <= rim_width {
            let u = (dist - rim_width * 0.35).abs() / (rim_width * 0.65);
            let k = (1.0 - u).clamp(0.0, 1.0);
            self.opacity * k * k
        } else {
            0.0
        };
        (coverage, rim)
    }
}

/// Fast sampled mean luminance (`0.0..=1.0`) used to distinguish bright white editorial
/// webpages from dark studio UIs so spotlights apply a refined cool-slate veil on light
/// pages instead of multiplying pure white into flat dirty gray.
fn sample_mean_luma(content: &RgbaImage) -> f32 {
    let (w, h) = content.dimensions();
    if w == 0 || h == 0 {
        return 0.0;
    }
    // Odd strides avoid aliasing against periodic 2px stripe/grid patterns.
    let step_x = ((w / 48).max(1)) | 1;
    let step_y = ((h / 28).max(1)) | 1;
    let mut sum = 0.0_f64;
    let mut count = 0u64;
    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let p = content.get_pixel(x, y).0;
            sum += (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.0;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

/// A single background pass keeps simultaneous focus regions clear. The strongest
/// active dim and blur win, so overlapping cues never compound the darkening.
#[derive(PartialEq)]
pub(crate) struct SpotlightPass {
    apertures: Vec<Aperture>,
    dim: f32,
    vignette: f32,
    blur: f32,
    mix: f32,
    opacity: f32,
    scale: f32,
}

impl SpotlightPass {
    pub(crate) fn at(
        (width, height): (u32, u32),
        view: View,
        spots: &[Spotlight],
        track: &CursorTrack,
        now: f64,
        reduced_motion: bool,
    ) -> Self {
        let scale = width.min(height) as f32 / 720.0;
        let mut apertures = Vec::new();
        let mut vignette = 0.0f32;
        let (mut dim, mut blur, mut mix, mut opacity) = (0f32, 0f32, 0f32, 0f32);
        for spot in spots
            .iter()
            .filter(|s| is_interval_active(now, s.start_ms, s.end_ms))
        {
            let rect = spot.rect;
            let [x, y, w, h] = view.map_rect(rect.x, rect.y, rect.width, rect.height);
            let mut center = [x + w * 0.5, y + h * 0.5];
            if spot.follow_cursor {
                if let Some(cursor) = track.sample_at(now) {
                    center = view.map_point(cursor.position[0], cursor.position[1]);
                }
            }
            let [cx, cy] = center.map(|v| v as f32);
            let [hw, hh] = [w as f32 * 0.5, h as f32 * 0.5];
            if hw <= 0.0
                || hh <= 0.0
                || cx + hw <= 0.0
                || cy + hh <= 0.0
                || cx - hw >= width as f32
                || cy - hh >= height as f32
            {
                continue;
            }
            let alpha = if reduced_motion {
                1.0
            } else {
                interval_fade(now, spot.start_ms as f64, spot.end_ms as f64) as f32
            };
            if alpha == 0.0 {
                continue;
            }
            apertures.push(Aperture {
                center: [cx, cy],
                half: [hw, hh],
                shape: spot.shape,
                radius: (14.0 * scale).min(hw).min(hh),
                feather: (spot.feather * scale).max(1.0),
                has_rim: spot.feather > 0.0 && spot.dim < 0.75,
                opacity: alpha,
            });
            opacity = opacity.max(alpha);
            dim = dim.max(spot.dim * alpha);
            vignette = vignette.max(spot.vignette * alpha);
            if spot.blur > 0.0 {
                mix = mix.max(alpha);
                blur = blur.max(spot.blur * alpha);
            }
        }
        Self {
            apertures,
            dim,
            vignette,
            mix,
            opacity,
            blur: if mix > 0.0 { blur * scale / mix } else { 0.0 },
            scale,
        }
    }

    pub(crate) fn apply(&self, content: &mut RgbaImage) {
        let (width, height) = content.dimensions();
        let Self {
            ref apertures,
            dim,
            vignette,
            mix,
            opacity,
            blur,
            scale,
        } = *self;
        if apertures.is_empty() {
            return;
        }
        let mean_luma = sample_mean_luma(content);
        // Smooth transition into light-UI editorial veil mode (`0.0` dark UI -> `1.0` bright white page).
        // Taper editorial veil back to 0.0 for explicit heavy/blackout dimming (`dim >= 0.65`)
        // so `dim: 1.0` always honors pure black exterior shading.
        let light_mode = ((mean_luma - 0.56) / 0.24).clamp(0.0, 1.0);
        let editorial_blend = light_mode * ((0.65 - dim) / 0.25).clamp(0.0, 1.0);
        // Cool-slate editorial veil for light pages (`rgb(24, 38, 66)`) avoids muddy flat gray.
        let veil_rgb = [24.0_f32, 38.0_f32, 66.0_f32];
        let rim_width = (2.2 * scale).clamp(1.5, 4.5);
        let blurred = (mix > 0.0).then(|| soft_blur(content, blur));
        let stride = width as usize * 4;
        content
            .as_mut()
            .par_chunks_exact_mut(stride)
            .enumerate()
            .for_each(|(y, row)| {
                let v = (2.0 * y as f32 + 1.0) / height as f32 - 1.0;
                for x in 0..width as usize {
                    let mut coverage = 0.0_f32;
                    let mut rim = 0.0_f32;
                    for a in apertures {
                        let (c, r) = a.sample(x as f32 + 0.5, y as f32 + 0.5, rim_width);
                        coverage = coverage.max(c);
                        rim = rim.max(r);
                    }
                    let outside = (1.0 - coverage / opacity).clamp(0.0, 1.0);
                    let rim_norm = (rim / opacity).clamp(0.0, 1.0);
                    if outside <= 0.0 && rim_norm <= 0.0 {
                        continue;
                    }
                    let u = (2.0 * x as f32 + 1.0) / width as f32 - 1.0;
                    let r2 = (u * u + v * v) * 0.5;
                    let radial = r2 * (2.0 - r2);
                    // On bright light UIs, softly feather dim strength + add subtle radial depth
                    // and cool-slate veil tint instead of flat neutral darkening.
                    let dark_gain = (1.0 - dim * outside) * (1.0 - vignette * outside * radial);
                    let light_veil_alpha = (dim * (0.64 + 0.22 * radial) * outside
                        + vignette * 0.45 * outside * radial)
                        .clamp(0.0, 0.85);
                    let off = x * 4;
                    let other = blurred.as_ref().map(|img| img[(x as u32, y as u32)].0);
                    for c in 0..3 {
                        let src = row[off + c] as f32;
                        let defocused = match other {
                            Some(px) => src + (px[c] as f32 - src) * mix * outside,
                            None => src,
                        };
                        let dark_shaded = defocused * dark_gain;
                        let light_shaded =
                            defocused * (1.0 - light_veil_alpha) + veil_rgb[c] * light_veil_alpha;
                        let mut out = dark_shaded + (light_shaded - dark_shaded) * editorial_blend;
                        // Subtle editorial aperture rim glint (cool accent on light UIs, soft white lift on dark UIs)
                        if rim_norm > 0.0 {
                            let rim_strength = rim_norm * opacity * (dim * 0.42).clamp(0.05, 0.16);
                            let rim_target = if editorial_blend > 0.5 {
                                [59.0_f32, 130.0_f32, 246.0_f32][c]
                            } else {
                                245.0_f32
                            };
                            out = out + (rim_target - out) * rim_strength;
                        }
                        row[off + c] = out.round().clamp(0.0, 255.0) as u8;
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn make_single_spot(cx: f32, cy: f32, hw: f32, hh: f32, dim: f32) -> SpotlightPass {
        SpotlightPass {
            apertures: vec![Aperture {
                center: [cx, cy],
                half: [hw, hh],
                shape: SpotlightShape::RoundedRect,
                radius: 10.0,
                feather: 24.0,
                has_rim: true,
                opacity: 1.0,
            }],
            dim,
            vignette: 0.08,
            blur: 0.0,
            mix: 0.0,
            opacity: 1.0,
            scale: 1.0,
        }
    }

    #[test]
    fn spotlight_keeps_interior_pixels_untouched_and_applies_cool_veil_on_light_ui() {
        let mut img = RgbaImage::from_pixel(240, 160, Rgba([255, 255, 255, 255]));
        let pass = make_single_spot(120.0, 80.0, 40.0, 28.0, 0.24);
        pass.apply(&mut img);

        // Interior stays 100% pure white (zero text/detail degradation).
        assert_eq!(img.get_pixel(120, 80).0, [255, 255, 255, 255]);
        // Outside uses cool-slate veil (blue > red, never muddy gray) and stays gentler than raw dim.
        let out = img.get_pixel(8, 8).0;
        assert!(
            out[2] > out[0],
            "expected cool slate veil on light UI, got {out:?}"
        );
        assert!(
            out[0] > 185,
            "light-UI veil should stay airy and legible, got {out:?}"
        );
    }

    #[test]
    fn spotlight_dims_dark_ui_and_preserves_aperture_interior() {
        let mut img = RgbaImage::from_pixel(240, 160, Rgba([40, 44, 52, 255]));
        let pass = make_single_spot(120.0, 80.0, 40.0, 28.0, 0.32);
        pass.apply(&mut img);

        assert_eq!(img.get_pixel(120, 80).0, [40, 44, 52, 255]);
        let out = img.get_pixel(8, 8).0;
        assert!(out[0] < 32, "expected dimmed dark UI exterior, got {out:?}");
    }
}

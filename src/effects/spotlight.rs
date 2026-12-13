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
    opacity: f32,
}

impl Aperture {
    fn coverage(&self, x: f32, y: f32) -> f32 {
        let dx = (x - self.center[0]).abs();
        let dy = (y - self.center[1]).abs();
        let [w, h] = self.half;
        if dx >= w + self.feather || dy >= h + self.feather {
            return 0.0;
        }
        let distance = match self.shape {
            SpotlightShape::RoundedRect => round_rect_distance(dx, dy, w, h, self.radius),
            SpotlightShape::Ellipse => {
                // First-order distance along the ellipse normal, in screen pixels.
                let u = dx / w;
                let v = dy / h;
                let length = (u * u + v * v).sqrt();
                if length <= 1.0 {
                    return self.opacity;
                }
                (length - 1.0) * length / ((u / w).powi(2) + (v / h).powi(2)).sqrt()
            }
        };
        let t = (distance / self.feather).clamp(0.0, 1.0);
        self.opacity * (1.0 - t * t * (3.0 - 2.0 * t))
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
                radius: (12.0 * scale).min(hw).min(hh),
                feather: (spot.feather * scale).max(1.0),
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
        } = *self;
        if apertures.is_empty() {
            return;
        }
        let blurred = (mix > 0.0).then(|| soft_blur(content, blur));
        let stride = width as usize * 4;
        content
            .as_mut()
            .par_chunks_exact_mut(stride)
            .enumerate()
            .for_each(|(y, row)| {
                let v = (2.0 * y as f32 + 1.0) / height as f32 - 1.0;
                for x in 0..width as usize {
                    let coverage = apertures
                        .iter()
                        .map(|a| a.coverage(x as f32 + 0.5, y as f32 + 0.5))
                        .fold(0f32, f32::max);
                    let outside = 1.0 - coverage / opacity;
                    if outside <= 0.0 {
                        continue;
                    }
                    let u = (2.0 * x as f32 + 1.0) / width as f32 - 1.0;
                    let r2 = (u * u + v * v) * 0.5;
                    let gain = (1.0 - dim * outside) * (1.0 - vignette * outside * r2 * (2.0 - r2));
                    let off = x * 4;
                    let other = blurred
                        .as_ref()
                        .map(|img| img[(x as u32, y as u32)].0);
                    for c in 0..3 {
                        let src = row[off + c] as f32;
                        let defocused = match other {
                            Some(px) => src + (px[c] as f32 - src) * mix * outside,
                            None => src,
                        };
                        row[off + c] = (defocused * gain).round() as u8;
                    }
                }
            });
    }
}

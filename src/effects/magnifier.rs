//! Magnify a patch of the already masked and graded view. The original frame,
//! captions and pointer layers never enter this sampler.
use image::{imageops, RgbaImage};

use crate::compositor::{blend_pixel, interval_fade, is_interval_active, sample_bilinear};
use crate::motion::CursorTrack;
use crate::scaling::View;
use crate::screenplay::Magnifier;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Lens {
    center: [f64; 2],
    anchor: [f64; 2],
    radius: f64,
    scale: f64,
    zoom: f64,
    opacity: f64,
}

impl Lens {
    /// Later cues win during overlaps, so lenses never sample each other.
    pub(crate) fn at(
        dimensions: (u32, u32),
        view: View,
        cues: &[Magnifier],
        track: &CursorTrack,
        now: f64,
        reduced_motion: bool,
    ) -> Option<Self> {
        let cue = cues
            .iter()
            .rev()
            .find(|cue| is_interval_active(now, cue.start_ms, cue.end_ms))?;
        let [x, y] = match cue.center {
            Some(p) => [p.x, p.y],
            None => track.sample_at(now)?.position,
        };
        let [cx, cy] = view.map_point(x, y);
        let (w, h) = dimensions;
        if !(0.0..w as f64).contains(&cx) || !(0.0..h as f64).contains(&cy) {
            return None;
        }
        let opacity = if reduced_motion {
            1.0
        } else {
            interval_fade(now, cue.start_ms as f64, cue.end_ms as f64)
        };
        let scale = w.min(h) as f64 / 720.;
        // Keep the bezel inside the view, with the zoom origin pinned to the
        // control. The same source point stays under the cursor near an edge.
        let radius = cue.radius * scale;
        let inset = (radius + 6.0 * scale).min(w.min(h) as f64 * 0.5);
        let center = [
            cx.clamp(inset, w as f64 - inset),
            cy.clamp(inset, h as f64 - inset),
        ];
        (opacity > 0.0).then_some(Self {
            center,
            anchor: [cx, cy],
            radius,
            scale,
            zoom: cue.zoom.powf(opacity),
            opacity,
        })
    }

    pub(crate) fn bounds(self) -> [f32; 4] {
        let [x, y] = self.center;
        let r = self.radius;
        [
            (x - r) as f32,
            (y - r) as f32,
            (2. * r) as f32,
            (2. * r) as f32,
        ]
    }

    pub(crate) fn apply(self, image: &mut RgbaImage, accent: [u8; 3]) {
        let [cx, cy] = self.center;
        let r = self.radius;
        let rim = (2.5 * self.scale).max(1.);
        let margin = r + 4. * rim;
        let x0 = (cx - margin).floor().max(0.) as u32;
        let y0 = (cy - margin).floor().max(0.) as u32;
        let x1 = ((cx + margin).ceil() as u32).min(image.width());
        let y1 = ((cy + margin).ceil() as u32).min(image.height());
        let patch = imageops::crop_imm(image, x0, y0, x1 - x0, y1 - y0).to_image();
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f64 + 0.5 - cx;
                let dy = y as f64 + 0.5 - cy;
                let edge = (dx * dx + dy * dy).sqrt() - r;
                if edge >= 4. * rim {
                    continue;
                }
                if edge < 0. {
                    let [ax, ay] = self.anchor;
                    let sx = (ax + (x as f64 + 0.5 - ax) / self.zoom - 0.5 - x0 as f64)
                        .clamp(0., (patch.width() - 1) as f64);
                    let sy = (ay + (y as f64 + 0.5 - ay) / self.zoom - 0.5 - y0 as f64)
                        .clamp(0., (patch.height() - 1) as f64);
                    let rgb = sample_bilinear(&patch, sx, sy);
                    let (red, green, blue) = (
                        rgb[0].round() as u8,
                        rgb[1].round() as u8,
                        rgb[2].round() as u8,
                    );
                    blend_pixel(image, x, y, red, green, blue, self.opacity);
                } else {
                    let shade = 0.38 * (1. - edge / (4. * rim)).powi(2);
                    blend_pixel(image, x, y, 0, 0, 0, shade * self.opacity);
                }
                let coverage = (0.5 * rim + 0.5 - edge.abs()).clamp(0., 1.);
                if coverage > 0. {
                    blend_pixel(
                        image,
                        x,
                        y,
                        accent[0],
                        accent[1],
                        accent[2],
                        coverage * self.opacity,
                    );
                }
            }
        }
    }
}

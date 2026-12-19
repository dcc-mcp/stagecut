//! Classify wheel responses from the recording. A wheel direction alone is
//! insufficient: lists translate, while a 3D view changes scale.
use crate::media::VideoReader;
use crate::model::{CompiledStory, MappedPointerEvent};
use crate::scaling::Crop;
use crate::screenplay::Point;
use anyhow::Result;
use image::RgbaImage;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WheelEffect {
    Unknown,
    Scroll,
    ZoomIn,
    ZoomOut,
}

#[derive(Debug, Serialize)]
pub struct WheelDecision {
    pub start_ms: f64,
    pub end_ms: f64,
    pub delta_x: i64,
    pub delta_y: i64,
    pub position: Point,
    pub effect: WheelEffect,
    #[serde(skip)]
    first: i64,
    #[serde(skip)]
    last: i64,
    #[serde(skip)]
    clip: usize,
}

pub(super) fn analyze(
    story: &CompiledStory,
    visual: bool,
    warnings: &mut Vec<&'static str>,
) -> Vec<WheelDecision> {
    let mut groups: Vec<WheelDecision> = Vec::new();
    let crop = story.crop;
    let mut consecutive = false;
    for e in &story.pointer_events {
        let MappedPointerEvent::Scroll {
            at_ms,
            source_ms,
            position,
            delta_x,
            delta_y,
        } = *e
        else {
            if !matches!(e, MappedPointerEvent::Move { .. }) {
                consecutive = false
            }
            continue;
        };
        if (delta_x, delta_y) == (0, 0)
            || position.x < crop.x as f64
            || position.y < crop.y as f64
            || position.x >= (crop.x + crop.width) as f64
            || position.y >= (crop.y + crop.height) as f64
            || story.redactions.iter().any(|m| {
                let r = m.rect;
                (m.start_ms as f64..m.end_ms as f64).contains(&at_ms)
                    && (r.x..r.x + r.width).contains(&position.x)
                    && (r.y..r.y + r.height).contains(&position.y)
            })
        {
            consecutive = false;
            continue;
        }
        let clip = story
            .clips
            .partition_point(|c| c.source_end_ms <= source_ms);
        if clip == story.clips.len() {
            continue;
        }
        let dx = i64::from(delta_x);
        let dy = i64::from(delta_y);
        if let Some(prev) = groups.last_mut().filter(|g| {
            consecutive
                && g.clip == clip
                && source_ms - g.last <= 350
                && g.delta_x.signum() == dx.signum()
                && g.delta_y.signum() == dy.signum()
                && (position.x - g.position.x).hypot(position.y - g.position.y)
                    <= crop.width.min(crop.height) as f64 * 0.05
        }) {
            prev.last = source_ms;
            prev.end_ms = at_ms;
            prev.delta_x += dx;
            prev.delta_y += dy;
        } else {
            groups.push(WheelDecision {
                start_ms: at_ms,
                end_ms: at_ms,
                delta_x: dx,
                delta_y: dy,
                position,
                effect: WheelEffect::Unknown,
                first: source_ms,
                last: source_ms,
                clip,
            });
        }
        consecutive = true;
    }
    if visual && !groups.is_empty() && classify(story, &mut groups).is_err() {
        warnings
            .push("Wheel direction was recorded but video analysis could not confirm its effect.");
    }
    groups
}

fn classify(story: &CompiledStory, groups: &mut [WheelDecision]) -> Result<()> {
    let mut reader = VideoReader::open(&story.source_path)?;
    let c = story.crop;
    let snapshot = |frame: &RgbaImage| {
        let view = image::imageops::crop_imm(frame, c.x, c.y, c.width, c.height);
        image::imageops::thumbnail(&*view, 192.min(c.width), 108.min(c.height))
    };
    for g in groups {
        let clip = &story.clips[g.clip];
        let before = (g.first - 50).max(clip.source_start_ms);
        let mut after = (g.last + 850).min(clip.source_end_ms - 1);
        let following = story
            .pointer_events
            .partition_point(|e| e.at_ms() <= g.end_ms);
        if let Some(next) = story.pointer_events[following..].iter()
            .filter(|e| !matches!(e, MappedPointerEvent::Move { .. }))
            .flat_map(|e| { let mut ts = vec![e.at_ms()]; if let MappedPointerEvent::DoubleClick { second_at_ms, .. } = e { ts.push(*second_at_ms); } if let MappedPointerEvent::Drag { press_ms: Some(t), .. } = e { ts.push(*t); } ts })
            .filter(|t| *t > g.end_ms).min_by(f64::total_cmp) {
            after = after.min(g.last + ((next - g.end_ms) * clip.speed).round() as i64 - 50);
        }
        // Never match a privacy mask or compare across an edit.
        if before >= g.first
            || after <= g.last
            || story.redactions.iter().any(|m| {
                (m.start_ms as f64) <= g.end_ms + (after - g.last) as f64 / clip.speed
                    && (m.end_ms as f64) > g.start_ms - 50. / clip.speed
            })
        {
            continue;
        }
        let a = snapshot(reader.frame_at(before as f64)?);
        let probe = (g.last + 330).min(after);
        let b = snapshot(reader.frame_at(probe as f64)?);
        g.effect = estimate(&a, &b, g.position, c);
        // VFR recorders can still be holding the pre-event frame at 330 ms.
        // Allow a late update without crossing another interaction or a cut.
        if g.effect == WheelEffect::Unknown && probe < after {
            let settled = snapshot(reader.frame_at(after as f64)?);
            if settled != b {
                g.effect = estimate(&a, &settled, g.position, c);
            }
        }
    }
    Ok(())
}

// Compare translation with a scale about the pointer, viewport or changed
// area's center. Require an improvement over both the static view and the
// competing model. A uniform or ambiguous image must remain unclassified.
fn estimate(a: &RgbaImage, b: &RgbaImage, position: Point, crop: Crop) -> WheelEffect {
    let (w, h) = a.dimensions();
    if w < 32 || h < 24 {
        return WheelEffect::Unknown;
    }
    let luma = |img: &RgbaImage| {
        img.pixels()
            .map(|p| (p[0] as f32 + 2. * p[1] as f32 + p[2] as f32) * 0.25)
            .collect::<Vec<_>>()
    };
    let a = luma(a);
    let b = luma(b);
    let mut changed = Vec::new();
    for (i, (&x, &y)) in a.iter().zip(&b).enumerate() {
        if (x - y).abs() >= 10. {
            changed.push((
                (i % w as usize) as f32,
                (i / w as usize) as f32,
                x,
                (x - y).abs().min(64.),
            ))
        }
    }
    if changed.len() < 48 {
        return WheelEffect::Unknown;
    }
    let points: Vec<_> = changed
        .iter()
        .step_by(changed.len().div_ceil(900))
        .copied()
        .collect();
    let mut mean = [0., 0.];
    for &(x, y, _, _) in &points {
        mean[0] += x;
        mean[1] += y;
    }
    let n = points.len() as f32;
    let pointer = [
        (position.x - crop.x as f64) as f32 * w as f32 / crop.width as f32,
        (position.y - crop.y as f64) as f32 * h as f32 / crop.height as f32,
    ];
    let center = [w as f32 * 0.5, h as f32 * 0.5];
    // In a docked viewport the projection center may lie between the
    // cursor and the window center. A clipped object biases the centroid.
    let pivots = [
        pointer,
        center,
        [
            (pointer[0] + center[0]) * 0.5,
            (pointer[1] + center[1]) * 0.5,
        ],
        [mean[0] / n, mean[1] / n],
    ];
    let score = |scale: f32, tx: f32, ty: f32| {
        let mut error = 0.;
        let mut basis = 0.;
        let mut matched = 0;
        // Match both ways. In a flat viewport, shifting the silhouette
        // entirely into blank space can be a good one-way match.
        for &(x, y, value, base) in &points {
            let u = (x * scale + tx).round() as i32;
            let v = (y * scale + ty).round() as i32;
            if u >= 0 && u < w as i32 && v >= 0 && v < h as i32 {
                basis += base;
                matched += 1;
                error += (b[(v as u32 * w + u as u32) as usize] - value)
                    .abs()
                    .min(64.);
            }
            let u = ((x - tx) / scale).round() as i32;
            let v = ((y - ty) / scale).round() as i32;
            if u >= 0 && u < w as i32 && v >= 0 && v < h as i32 {
                basis += base;
                matched += 1;
                error += (a[(v as u32 * w + u as u32) as usize]
                    - b[(y as u32 * w + x as u32) as usize])
                    .abs()
                    .min(64.);
            }
        }
        // Zooming in legitimately crops the outside of the image. Compare
        // only the shared region, rejecting fits with too little evidence.
        if matched * 100 < points.len() * 2 * 45 {
            1.0
        } else {
            error / basis
        }
    };
    let mut scroll = 1.0f32;
    for d in -48..=48 {
        if d != 0 {
            scroll = scroll
                .min(score(1., d as f32, 0.))
                .min(score(1., 0., d as f32));
        }
    }
    let mut zoom = (1.0f32, 1.0f32);
    for i in 20..=110 {
        let scale = i as f32 / 50.;
        if (scale - 1.).abs() < 0.07 {
            continue;
        }
        for [x, y] in pivots {
            for dx in -2..=2 {
                for dy in -2..=2 {
                    let error = score(
                        scale,
                        x * (1. - scale) + dx as f32,
                        y * (1. - scale) + dy as f32,
                    );
                    if error < zoom.0 {
                        zoom = (error, scale);
                    }
                }
            }
        }
    }
    if zoom.0 < 0.74 && zoom.0 + 0.07 < scroll {
        if zoom.1 > 1. {
            WheelEffect::ZoomIn
        } else {
            WheelEffect::ZoomOut
        }
    } else if scroll < 0.74 && scroll + 0.07 < zoom.0 {
        WheelEffect::Scroll
    } else {
        WheelEffect::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn fixture(scale: f32, shift: f32) -> RgbaImage {
        RgbaImage::from_fn(192, 108, |x, y| {
            let u = ((x as f32 - 96.) / scale + 96.).round() as i32;
            let v = ((y as f32 - 54. - shift) / scale + 54.).round() as i32;
            let color =
                if (25..165).contains(&u) && (12..96).contains(&v) && (u % 19 < 9 || v % 14 < 4) {
                    64 + ((u + v) / 3) as u8
                } else {
                    14
                };
            Rgba([color, color, color, 255])
        })
    }

    #[test]
    fn scaling_a_flat_object_is_not_a_translation_into_empty_space() {
        let scene = |radius: i32| {
            RgbaImage::from_fn(192, 108, |x, y| {
                let c = if (x as i32 - 79).abs() < radius && (y as i32 - 52).abs() < radius {
                    165
                } else {
                    65
                };
                Rgba([c, c, c, 255])
            })
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width: 192,
            height: 108,
        };
        let pivot = Point { x: 79., y: 52. };
        assert_eq!(
            estimate(&scene(9), &scene(16), pivot, crop),
            WheelEffect::ZoomIn
        );
        assert_eq!(
            estimate(&scene(16), &scene(11), pivot, crop),
            WheelEffect::ZoomOut
        );
    }

    #[test]
    fn zooming_out_reveals_a_clipped_object_in_a_docked_viewport() {
        let scene = |scale: f32| {
            RgbaImage::from_fn(192, 108, |x, y| {
                let u = 79. + (x as f32 - 79.) / scale;
                let v = 54. + (y as f32 - 54.) / scale;
                let c = if (-38. ..19.).contains(&u) && (65. ..115.).contains(&v) {
                    if u > 11. {
                        90
                    } else {
                        171
                    }
                } else {
                    60
                };
                Rgba([c, c, c, 255])
            })
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width: 192,
            height: 108,
        };
        let hit = Point { x: 62., y: 60. };
        assert_eq!(
            estimate(&scene(1.), &scene(0.48), hit, crop),
            WheelEffect::ZoomOut
        );
    }

    #[test]
    fn distinguish_scale_from_scrolling_and_no_effect() {
        let a = fixture(1., 0.);
        let crop = Crop {
            x: 0,
            y: 0,
            width: 192,
            height: 108,
        };
        let classify = |b: &RgbaImage| estimate(&a, b, Point { x: 96., y: 54. }, crop);
        assert_eq!(classify(&a), WheelEffect::Unknown);
        assert_eq!(classify(&fixture(1., 17.)), WheelEffect::Scroll);
        assert_eq!(classify(&fixture(1.26, 0.)), WheelEffect::ZoomIn);
        assert_eq!(classify(&fixture(0.78, 0.)), WheelEffect::ZoomOut);
    }
}

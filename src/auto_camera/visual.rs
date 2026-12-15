//! Optional, offline focus suggestions from compact changes in a screen recording.
//! This pass proposes framing only. It never synthesizes input events.
use anyhow::Result;
use image::RgbaImage;

use super::Target;
use crate::media::VideoReader;
use crate::model::CompiledStory;
use crate::scaling::Crop;
use crate::screenplay::{Point, Rect};

const SAMPLE_MS: i64 = 250;
const SHOT_MS: i64 = 1250;
const MIN_REMAINING_MS: i64 = 500;
const COLUMNS: u32 = 96;
const ROWS: u32 = 54;

struct Grid {
    crop: Crop,
    width: usize,
    height: usize,
    excluded: Vec<bool>,
}

impl Grid {
    fn new(crop: Crop, masks: impl Iterator<Item = Rect>) -> Self {
        let width = crop.width.min(COLUMNS) as usize;
        let height = crop.height.min(ROWS) as usize;
        let mut excluded = vec![false; width * height];
        // Exclude masked cells for the whole scan, including mask starts and ends.
        // Extra cells avoid drawing attention to the boundary of a private area.
        let scale_x = width as f64 / crop.width as f64;
        let scale_y = height as f64 / crop.height as f64;
        for r in masks {
            let x = (r.x - crop.x as f64) * scale_x;
            let y = (r.y - crop.y as f64) * scale_y;
            let left = (x.floor() as usize).saturating_sub(1).min(width);
            let top = (y.floor() as usize).saturating_sub(1).min(height);
            let right = ((x + r.width * scale_x).ceil() + 1.0) as usize;
            let bottom = ((y + r.height * scale_y).ceil() + 1.0) as usize;
            for row in top..bottom.min(height) {
                excluded[row * width + left..row * width + right.min(width)].fill(true);
            }
        }
        Self {
            crop,
            width,
            height,
            excluded,
        }
    }

    fn sample(&self, frame: &RgbaImage) -> RgbaImage {
        let crop = self.crop;
        let view = image::imageops::crop_imm(frame, crop.x, crop.y, crop.width, crop.height);
        image::imageops::thumbnail(&*view, self.width as u32, self.height as u32)
    }

    fn point(&self, x: usize, y: usize) -> Point {
        Point {
            x: self.crop.x as f64 + x as f64 * self.crop.width as f64 / self.width as f64,
            y: self.crop.y as f64 + y as f64 * self.crop.height as f64 / self.height as f64,
        }
    }

    fn change(&self, a: &RgbaImage, b: &RgbaImage, at: i64) -> Option<Target> {
        let mut active: Vec<bool> = a
            .pixels()
            .zip(b.pixels())
            .zip(&self.excluded)
            .map(|((a, b), &masked)| !masked && (0..3).any(|c| a[c].abs_diff(b[c]) >= 28))
            .collect();
        let count = active.iter().filter(|&&v| v).count();
        // Reject tiny cursor specks and full-frame fades, cuts and scrolling.
        if count < 8 || count * 4 > active.len() {
            return None;
        }
        let mut largest = 0;
        let mut best = None;
        let mut stack = Vec::new();
        for seed in 0..active.len() {
            if !active[seed] {
                continue;
            }
            active[seed] = false;
            stack.push(seed);
            let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
            let mut size = 0;
            while let Some(i) = stack.pop() {
                let (x, y) = (i % self.width, i / self.width);
                size += 1;
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
                for row in y.saturating_sub(1)..=(y + 1).min(self.height - 1) {
                    for col in x.saturating_sub(1)..=(x + 1).min(self.width - 1) {
                        let j = row * self.width + col;
                        if active[j] {
                            active[j] = false;
                            stack.push(j);
                        }
                    }
                }
            }
            if size > largest {
                largest = size;
                best = Some((left, top, right, bottom));
            }
        }
        let (x, y, right, bottom) = best?;
        // Changes in wide, thin edge bands tend to be subtitles or progress bars.
        let edge_band = (y * 5 >= self.height * 4 || bottom * 8 <= self.height)
            && (right - x) * 4 >= self.width
            && (bottom - y) * 7 <= self.height;
        if largest < 8
            || largest * 3 < count
            || (right - x) * 4 > self.width * 3
            || (bottom - y) * 4 > self.height * 3
            || edge_band
        {
            return None;
        }
        Target::new(
            at,
            at,
            self.point(x, y),
            self.point(right, bottom),
            self.crop,
        )
    }
}

/// Pick one coherent region per short interval. A repeated change has priority
/// over a one-frame flash across the screen. Do not follow the last few frames.
fn stabilize(changes: &[Target], crop: Crop, end_ms: f64) -> Vec<Target> {
    let mut targets = Vec::new();
    let mut rest = changes;
    let radius = 0.24 * crop.width.min(crop.height) as f64;
    while let Some(first) = rest.first() {
        let count = rest.partition_point(|item| item.start < first.start + SHOT_MS);
        let (batch, tail) = rest.split_at(count);
        rest = tail;
        let mut regions: Vec<(Target, usize)> = Vec::new();
        for &change in batch {
            let c = change.center();
            if let Some((region, n)) = regions.iter_mut().find(|(group, _)| {
                let p = group.center();
                (c.x - p.x).hypot(c.y - p.y) <= radius
            }) {
                region.merge(change);
                *n += 1;
            } else {
                regions.push((change, 1));
            }
        }
        if let Some((target, _)) = regions.into_iter().max_by_key(|(t, n)| {
            let area = (t.max.x - t.min.x) * (t.max.y - t.min.y);
            (*n, area.round() as u64)
        }) {
            if target.start as f64 + MIN_REMAINING_MS as f64 <= end_ms {
                targets.push(target);
            }
        }
    }
    targets
}

/// Sample only within each selected interval. Never compare the two sides of an edit.
pub(super) fn detect(story: &CompiledStory) -> Result<Vec<Target>> {
    let grid = Grid::new(story.crop, story.redactions.iter().map(|m| m.rect));
    let mut reader = VideoReader::open(&story.source_path)?;
    let mut found = Vec::new();
    for clip in &story.clips {
        let mut changes = Vec::new();
        let mut prev = grid.sample(reader.frame_at(clip.source_start_ms as f64)?);
        let mut at = clip.source_start_ms + SAMPLE_MS;
        while at < clip.source_end_ms {
            let current = grid.sample(reader.frame_at(at as f64)?);
            let story_ms = clip.story_start_ms + (at - clip.source_start_ms) as f64 / clip.speed;
            if let Some(t) = grid.change(&prev, &current, story_ms.floor() as i64) {
                changes.push(t);
            }
            prev = current;
            at += SAMPLE_MS;
        }
        found.extend(stabilize(&changes, story.crop, clip.story_end_ms));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn repeated_change_keeps_its_own_arrival_time() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let changed = |at, x| {
            Target::new(
                at,
                at,
                Point { x, y: 50. },
                Point { x: x + 50., y: 90. },
                crop,
            )
            .unwrap()
        };
        let result = stabilize(
            &[changed(250, 10.), changed(1000, 500.), changed(1250, 520.)],
            crop,
            3000.,
        );
        assert_eq!(result.len(), 1);
        assert_eq!((result[0].start, result[0].end), (1000, 1250));
    }

    #[test]
    fn localized_change_is_mapped_back_to_crop_and_private_regions_are_ignored() {
        let crop = Crop {
            x: 96,
            y: 54,
            width: 192,
            height: 108,
        };
        let a = RgbaImage::from_pixel(384, 216, Rgba([15, 25, 55, 255]));
        let mut b = a.clone();
        for y in 74..106 {
            for x in 216..246 {
                b[(x, y)] = Rgba([15, 190, 192, 255]);
            }
        }
        let grid = Grid::new(crop, std::iter::empty());
        let detect = |g: &Grid, b: &RgbaImage| g.change(&g.sample(&a), &g.sample(b), 750);
        let focus = detect(&grid, &b).unwrap();
        assert_eq!(focus.min, Point { x: 216., y: 74. });
        assert_eq!(focus.max, Point { x: 246., y: 106. });
        assert!(detect(
            &Grid::new(
                crop,
                [Rect {
                    x: 216.,
                    y: 74.,
                    width: 30.,
                    height: 32.
                }]
                .into_iter()
            ),
            &b
        )
        .is_none());
        assert!(detect(&grid, &a).is_none());
        assert!(detect(&grid, &RgbaImage::from_pixel(384, 216, Rgba([210; 4]))).is_none());
        let mut speck = a.clone();
        speck[(199, 130)] = Rgba([250; 4]);
        assert!(detect(&grid, &speck).is_none());
    }
}

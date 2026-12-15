//! Local motion evidence from adjacent decoded frames. These measurements
//! deliberately do not infer the cause of a change or a physical displacement.
use std::collections::BTreeSet;
use std::str::FromStr;

use anyhow::{ensure, Context, Result};
use image::RgbaImage;
use serde::Serialize;

use crate::scaling::Crop;

#[derive(Debug, Clone)]
pub struct MotionRegion {
    pub name: String,
    pub rect: Crop,
}

impl FromStr for MotionRegion {
    type Err = anyhow::Error;
    fn from_str(spec: &str) -> Result<Self> {
        let (name, rect) = spec
            .split_once('=')
            .context("Expected NAME=x,y,width,height")?;
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.len() <= 96 && !name.chars().any(char::is_control),
            "Provide a short region name"
        );
        let values = rect
            .split(',')
            .map(|v| v.trim().parse::<u32>())
            .collect::<Result<Vec<_>, _>>()
            .context("Region coordinates must be unsigned integers")?;
        let [x, y, width, height]: [u32; 4] = values
            .try_into()
            .ok()
            .context("Expected NAME=x,y,width,height")?;
        ensure!(
            width > 0 && height > 0,
            "Region dimensions must be positive"
        );
        Ok(Self {
            name: name.to_owned(),
            rect: Crop {
                x,
                y,
                width,
                height,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RegionMotion {
    pub name: String,
    pub rect: Crop,
    pub pairs: usize,
    pub threshold: u8,
    pub first_ms: f64,
    pub last_ms: f64,
    pub median_changed_pct: f64,
    pub p95_changed_pct: f64,
    pub mean_changed_pct: f64,
}

pub(super) struct RegionSampler {
    tracks: Vec<(MotionRegion, Vec<u64>)>,
    threshold: u8,
    start_ms: i64,
    end_ms: i64,
    previous: Option<RgbaImage>,
    origin: Option<f64>,
    first: Option<f64>,
    last: f64,
}

impl RegionSampler {
    pub(super) fn new(
        regions: &[MotionRegion],
        threshold: u8,
        range: (i64, i64),
        width: u32,
        height: u32,
    ) -> Result<Self> {
        ensure!(threshold > 0, "Motion threshold must be in 1..=255");
        ensure!(
            range.0 >= 0 && range.1 > range.0,
            "Expected a non-empty motion audit interval"
        );
        let mut names = BTreeSet::new();
        let mut tracks = Vec::new();
        for region in regions {
            let c = region.rect;
            ensure!(
                names.insert(&region.name),
                "Duplicate motion region '{}'",
                region.name
            );
            ensure!(
                c.fits(width, height),
                "Motion region '{}' is outside the {}x{} video",
                region.name,
                width,
                height
            );
            tracks.push((region.clone(), Vec::new()));
        }
        Ok(Self {
            tracks,
            threshold,
            start_ms: range.0,
            end_ms: range.1,
            previous: None,
            origin: None,
            first: None,
            last: 0.,
        })
    }

    pub(super) fn push(&mut self, pts: f64, image: RgbaImage) -> Result<()> {
        let pts = pts - *self.origin.get_or_insert(pts);
        if self.tracks.is_empty() || pts < self.start_ms as f64 || pts >= self.end_ms as f64 {
            return Ok(());
        }
        self.first.get_or_insert(pts);
        self.last = pts;
        if let Some(prev) = &self.previous {
            ensure!(
                prev.dimensions() == image.dimensions(),
                "Video dimensions changed during motion audit"
            );
            for (region, counts) in &mut self.tracks {
                let r = region.rect;
                let mut changed = 0u64;
                for y in r.y..r.y + r.height {
                    let row = (y as usize * image.width() as usize + r.x as usize) * 4;
                    let end = row + r.width as usize * 4;
                    let current = image.as_raw()[row..end].as_chunks::<4>().0.iter();
                    let old = prev.as_raw()[row..end].as_chunks::<4>().0.iter();
                    changed += current
                        .zip(old)
                        .filter(|(a, b)| (0..3).any(|ch| a[ch].abs_diff(b[ch]) >= self.threshold))
                        .count() as u64;
                }
                counts.push(changed);
            }
        }
        self.previous = Some(image);
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Vec<RegionMotion>> {
        self.tracks
            .into_iter()
            .map(|(region, mut counts)| {
                let n = counts.len();
                ensure!(
                    n > 0,
                    "Motion audit needs at least two frames inside the selected interval"
                );
                counts.sort_unstable();
                let median = (counts[(n - 1) / 2] as f64 + counts[n / 2] as f64) * 0.5;
                let p95 = counts[(95 * n).div_ceil(100) - 1] as f64;
                let mean = counts.iter().map(|v| *v as f64).sum::<f64>() / n as f64;
                let rect = region.rect;
                let percent = |pixels: f64| {
                    (pixels * 1_000_000.0 / (rect.width as f64 * rect.height as f64)).round()
                        / 10_000.
                };
                Ok(RegionMotion {
                    name: region.name,
                    rect,
                    pairs: n,
                    threshold: self.threshold,
                    first_ms: (self.first.unwrap_or_default() * 1000.).round() / 1000.,
                    last_ms: (self.last * 1000.).round() / 1000.,
                    median_changed_pct: percent(median),
                    p95_changed_pct: percent(p95),
                    mean_changed_pct: percent(mean),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn regional_windows_are_relative_to_the_first_encoded_frame() {
        let regions = ["tree=0,0,2,2".parse().unwrap()];
        let mut meter = RegionSampler::new(&regions, 18, (0, 100), 2, 2).unwrap();
        for pts in [5000., 5050., 5100.] {
            meter.push(pts, RgbaImage::new(2, 2)).unwrap();
        }
        let result = meter.finish().unwrap();
        assert_eq!(result[0].pairs, 1);
        assert_eq!(result[0].last_ms, 50.);
    }

    #[test]
    fn temporal_window_threshold_and_background_are_independent() {
        let regions = [
            "crown=0,0,4,2".parse().unwrap(),
            "sky=4,0,4,2".parse().unwrap(),
        ];
        let mut meter = RegionSampler::new(&regions, 18, (100, 400), 8, 2).unwrap();
        let base = RgbaImage::from_pixel(8, 2, Rgba([0, 0, 0, 255]));
        meter
            .push(0., RgbaImage::from_pixel(8, 2, Rgba([255; 4])))
            .unwrap();
        meter.push(100., base.clone()).unwrap();
        let mut next = base.clone();
        next[(0, 0)] = Rgba([0, 0, 18, 255]);
        next[(1, 1)] = Rgba([17, 0, 0, 255]);
        meter.push(180., next.clone()).unwrap();
        meter.push(330., next).unwrap();
        meter.push(400., base).unwrap();
        let out = meter.finish().unwrap();
        assert_eq!(out[0].pairs, 2);
        assert_eq!(out[0].median_changed_pct, 6.25);
        assert_eq!(out[0].p95_changed_pct, 12.5);
        assert_eq!(out[0].last_ms, 330.);
        assert_eq!(out[1].mean_changed_pct, 0.);
    }
    #[test]
    fn invalid_bounds_names_and_missing_samples_fail() {
        for spec in ["=1,2,3,4", "r=0,0,0,4", "r=-1,1,2,3", "r=1,2,3"] {
            assert!(spec.parse::<MotionRegion>().is_err());
        }
        let region: MotionRegion = "a=0,0,16,16".parse().unwrap();
        let regions = [region.clone(), region];
        assert!(RegionSampler::new(&regions, 18, (0, 100), 16, 16).is_err());
        assert!(RegionSampler::new(&regions[..1], 18, (0, 100), 15, 16).is_err());
        assert!(RegionSampler::new(&regions[..1], 18, (0, 100), 16, 16)
            .unwrap()
            .finish()
            .is_err());
    }
}

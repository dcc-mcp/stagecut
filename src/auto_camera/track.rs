//! Data-only interchange for external trackers. Coordinates and times belong to the
//! original recording, so a track can be reused after a cut or speed change.
use std::path::Path;

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

use super::Target;
use crate::model::{validate_rect, CompiledStory};
use crate::screenplay::{Dimensions, Point, Rect};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FocusTrack {
    version: u32,
    /// Optional original window dimensions for resized DCC-CUA recordings.
    dimensions: Option<Dimensions>,
    targets: Vec<Region>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    start_ms: i64,
    end_ms: i64,
    rect: Rect,
}

pub(super) fn read(path: &Path, story: &CompiledStory) -> Result<FocusTrack> {
    let file = std::fs::File::open(path).context("Open focus track")?;
    let track: FocusTrack =
        serde_json::from_reader(std::io::BufReader::new(file)).context("Read focus track JSON")?;
    ensure!(
        track.version == 1 && !track.targets.is_empty(),
        "Expected a version 1 focus track with at least one target"
    );
    let dims = track.dimensions.unwrap_or(Dimensions {
        width: story.source_width,
        height: story.source_height,
    });
    ensure!(
        dims.width > 0 && dims.height > 0,
        "Invalid focus track dimensions"
    );
    for (idx, r) in track.targets.iter().enumerate() {
        ensure!(
            r.start_ms >= 0
                && r.end_ms > r.start_ms
                && r.end_ms as f64 <= story.source_duration_ms + 1.0,
            "focus track targets[{idx}] must be inside the recording"
        );
        validate_rect(r.rect, dims.width, dims.height)
            .with_context(|| format!("focus track targets[{idx}].rect"))?;
    }
    Ok(track)
}

impl FocusTrack {
    pub(super) fn intervals(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        self.targets.iter().map(|r| (r.start_ms, r.end_ms))
    }

    pub(super) fn map(&self, story: &CompiledStory) -> Vec<Target> {
        let sx = self
            .dimensions
            .map_or(1., |dims| story.source_width as f64 / dims.width as f64);
        let sy = self
            .dimensions
            .map_or(1., |dims| story.source_height as f64 / dims.height as f64);
        let mut targets = Vec::new();
        for r in &self.targets {
            let rect = r.rect;
            let first = story
                .clips
                .partition_point(|c| c.source_end_ms <= r.start_ms);
            for clip in &story.clips[first..] {
                if clip.source_start_ms >= r.end_ms {
                    break;
                }
                let map = |t: i64| {
                    (clip.story_start_ms + (t - clip.source_start_ms) as f64 / clip.speed).floor()
                        as i64
                };
                if let Some(target) = Target::new(
                    map(r.start_ms.max(clip.source_start_ms)),
                    map(r.end_ms.min(clip.source_end_ms)),
                    Point {
                        x: rect.x * sx,
                        y: rect.y * sy,
                    },
                    Point {
                        x: (rect.x + rect.width) * sx,
                        y: (rect.y + rect.height) * sy,
                    },
                    story.crop,
                )
                .filter(|t| t.min.x < t.max.x && t.min.y < t.max.y)
                {
                    targets.push(target);
                }
            }
        }
        targets
    }
}

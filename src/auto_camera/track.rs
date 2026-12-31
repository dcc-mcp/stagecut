//! Data-only interchange for external trackers. Coordinates and times belong to the
//! original recording, so a track can be reused after a cut or speed change.
use std::path::Path;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::Target;
use crate::model::{validate_rect, CompiledStory};
use crate::screenplay::{Dimensions, Point, Rect};

/// Semantic role for a tracked region in a version 2 focus track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetRole {
    #[default]
    Subject,
    Control,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FocusTrack {
    version: u32,
    /// Optional original window dimensions for resized DCC-CUA recordings.
    dimensions: Option<Dimensions>,
    targets: Vec<Region>,
    /// Optional persistent or timed screen-recording control areas (version 2).
    #[serde(default)]
    control_areas: Vec<ControlArea>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlArea {
    #[serde(default)]
    start_ms: Option<i64>,
    #[serde(default)]
    end_ms: Option<i64>,
    rect: Rect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    start_ms: i64,
    end_ms: i64,
    rect: Rect,
    #[serde(default)]
    role: TargetRole,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    valid: Option<bool>,
    #[serde(default)]
    reset: bool,
}

/// Story-time mapped observation for multi-aspect reframing.
#[derive(Debug, Clone)]
pub(super) struct TrackObservation {
    pub start_ms: i64,
    pub end_ms: i64,
    pub rect: Rect,
    pub role: TargetRole,
    pub confidence: Option<f64>,
    pub valid: Option<bool>,
    pub reset: bool,
}

/// Story-time mapped persistent or timed control area.
#[derive(Debug, Clone)]
pub(super) struct MappedControl {
    pub start_ms: i64,
    pub end_ms: i64,
    pub rect: Rect,
}

pub(super) fn read(path: &Path, story: &CompiledStory) -> Result<FocusTrack> {
    let file = std::fs::File::open(path).context("Open focus track")?;
    let track: FocusTrack =
        serde_json::from_reader(std::io::BufReader::new(file)).context("Read focus track JSON")?;
    validate(&track, story)?;
    Ok(track)
}

fn validate(track: &FocusTrack, story: &CompiledStory) -> Result<()> {
    ensure!(
        (track.version == 1 || track.version == 2) && !track.targets.is_empty(),
        "Expected a version 1 or 2 focus track with at least one target"
    );
    if track.version == 1 {
        ensure!(
            track.control_areas.is_empty(),
            "control_areas requires focus track version 2"
        );
    }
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
        if track.version == 1 {
            ensure!(
                r.role == TargetRole::Subject
                    && r.confidence.is_none()
                    && r.valid.is_none()
                    && !r.reset,
                "focus track targets[{idx}] uses version 2 fields; set version to 2"
            );
        }
        if let Some(conf) = r.confidence {
            ensure!(
                conf.is_finite() && (0.0..=1.0).contains(&conf),
                "focus track targets[{idx}].confidence must be in 0.0..=1.0"
            );
        }
        validate_rect(r.rect, dims.width, dims.height)
            .with_context(|| format!("focus track targets[{idx}].rect"))?;
    }
    for (idx, c) in track.control_areas.iter().enumerate() {
        if let (Some(start), Some(end)) = (c.start_ms, c.end_ms) {
            ensure!(
                start >= 0 && end > start && end as f64 <= story.source_duration_ms + 1.0,
                "focus track control_areas[{idx}] must be inside the recording"
            );
        } else {
            ensure!(
                c.start_ms.is_none() && c.end_ms.is_none(),
                "focus track control_areas[{idx}] must specify both start_ms and end_ms or neither"
            );
        }
        validate_rect(c.rect, dims.width, dims.height)
            .with_context(|| format!("focus track control_areas[{idx}].rect"))?;
    }
    Ok(())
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
            if r.role == TargetRole::Control || r.valid == Some(false) {
                continue;
            }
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

    pub(super) fn observations(&self, story: &CompiledStory) -> Vec<TrackObservation> {
        let sx = self
            .dimensions
            .map_or(1., |dims| story.source_width as f64 / dims.width as f64);
        let sy = self
            .dimensions
            .map_or(1., |dims| story.source_height as f64 / dims.height as f64);
        let mut out = Vec::new();
        for r in &self.targets {
            let scaled = Rect {
                x: r.rect.x * sx,
                y: r.rect.y * sy,
                width: r.rect.width * sx,
                height: r.rect.height * sy,
            };
            let first = story
                .clips
                .partition_point(|c| c.source_end_ms <= r.start_ms);
            let mut emitted_for_region = false;
            for clip in &story.clips[first..] {
                if clip.source_start_ms >= r.end_ms {
                    break;
                }
                let map = |t: i64| {
                    (clip.story_start_ms + (t - clip.source_start_ms) as f64 / clip.speed).floor()
                        as i64
                };
                let start_ms = map(r.start_ms.max(clip.source_start_ms));
                let end_ms = map(r.end_ms.min(clip.source_end_ms));
                if end_ms <= start_ms {
                    continue;
                }
                out.push(TrackObservation {
                    start_ms,
                    end_ms,
                    rect: scaled,
                    role: r.role,
                    confidence: r.confidence,
                    valid: r.valid,
                    reset: if emitted_for_region { true } else { r.reset },
                });
                emitted_for_region = true;
            }
        }
        out.sort_by_key(|o| o.start_ms);
        out
    }

    pub(super) fn mapped_controls(&self, story: &CompiledStory) -> Vec<MappedControl> {
        let sx = self
            .dimensions
            .map_or(1., |dims| story.source_width as f64 / dims.width as f64);
        let sy = self
            .dimensions
            .map_or(1., |dims| story.source_height as f64 / dims.height as f64);
        let story_end = story.story_duration_ms.floor() as i64;
        let mut out = Vec::new();
        for c in &self.control_areas {
            let scaled = Rect {
                x: c.rect.x * sx,
                y: c.rect.y * sy,
                width: c.rect.width * sx,
                height: c.rect.height * sy,
            };
            let (src_start, src_end) = match (c.start_ms, c.end_ms) {
                (Some(s), Some(e)) => (s, e),
                _ => {
                    out.push(MappedControl {
                        start_ms: 0,
                        end_ms: story_end,
                        rect: scaled,
                    });
                    continue;
                }
            };
            let first = story.clips.partition_point(|cl| cl.source_end_ms <= src_start);
            for clip in &story.clips[first..] {
                if clip.source_start_ms >= src_end {
                    break;
                }
                let map = |t: i64| {
                    (clip.story_start_ms + (t - clip.source_start_ms) as f64 / clip.speed).floor()
                        as i64
                };
                let start_ms = map(src_start.max(clip.source_start_ms));
                let end_ms = map(src_end.min(clip.source_end_ms));
                if end_ms > start_ms {
                    out.push(MappedControl {
                        start_ms,
                        end_ms,
                        rect: scaled,
                    });
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_story(width: u32, height: u32, duration_ms: f64) -> CompiledStory {
        let sp = crate::screenplay::Screenplay {
            version: 1,
            recording: crate::screenplay::Recording {
                path: "fixture.mp4".into(),
                ..Default::default()
            },
            matting: None,
            edit: crate::screenplay::Edit {
                clips: vec![crate::screenplay::Clip {
                    start_ms: 0,
                    end_ms: duration_ms as i64,
                    speed: 1.0,
                }],
                ..Default::default()
            },
            render: crate::screenplay::Render::for_recording(width, height, 30),
        };
        let info = crate::media::VideoInfo {
            width,
            height,
            duration_ms,
            fps: 30.0,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        };
        CompiledStory::compile(&sp, Path::new("fixture.json"), &info).unwrap()
    }

    #[test]
    fn v1_track_remains_valid_and_rejects_v2_fields() {
        let story = test_story(1280, 720, 5000.0);
        let v1: FocusTrack = serde_json::from_str(
            r#"{
                "version": 1,
                "targets": [{"start_ms": 0, "end_ms": 1000, "rect": {"x": 10, "y": 20, "width": 100, "height": 80}}]
            }"#,
        )
        .unwrap();
        assert!(validate(&v1, &story).is_ok());

        let v1_bad: FocusTrack = serde_json::from_str(
            r#"{
                "version": 1,
                "targets": [{"start_ms": 0, "end_ms": 1000, "rect": {"x": 10, "y": 20, "width": 100, "height": 80}, "confidence": 0.8}]
            }"#,
        )
        .unwrap();
        assert!(validate(&v1_bad, &story).is_err());
    }

    #[test]
    fn v2_track_accepts_confidence_validity_reset_and_control_areas() {
        let story = test_story(1280, 720, 5000.0);
        let v2: FocusTrack = serde_json::from_str(
            r#"{
                "version": 2,
                "control_areas": [{"rect": {"x": 0, "y": 640, "width": 300, "height": 80}}],
                "targets": [
                    {"start_ms": 0, "end_ms": 1000, "rect": {"x": 100, "y": 100, "width": 120, "height": 120}, "confidence": 0.9, "valid": true},
                    {"start_ms": 1000, "end_ms": 1500, "rect": {"x": 400, "y": 100, "width": 120, "height": 120}, "confidence": 0.2, "valid": false, "reset": true}
                ]
            }"#,
        )
        .unwrap();
        assert!(validate(&v2, &story).is_ok());
        assert_eq!(v2.map(&story).len(), 1);
        assert_eq!(v2.observations(&story).len(), 2);
        assert_eq!(v2.mapped_controls(&story).len(), 1);

        let bad_conf: FocusTrack = serde_json::from_str(
            r#"{
                "version": 2,
                "targets": [{"start_ms": 0, "end_ms": 1000, "rect": {"x": 10, "y": 20, "width": 100, "height": 80}, "confidence": 1.5}]
            }"#,
        )
        .unwrap();
        assert!(validate(&bad_conf, &story).is_err());
    }
}

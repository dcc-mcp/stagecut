//! Detect inactivity locally and accelerate only the approved source ranges.
use std::path::Path;

use anyhow::{ensure, Result};

use crate::media::{inspect_video, VideoReader};
use crate::model::CompiledStory;
use crate::screenplay::{Clip, Event, Screenplay};

const STEP: i64 = 250;
const MIN_IDLE: i64 = 2500;
const SPEED: i64 = 5;

/// A press, held key or native drag reserves its entire source-time interval.
fn activity(events: &[Event]) -> Vec<(i64, i64)> {
    let mut spans = Vec::new();
    for (i, event) in events.iter().enumerate() {
        let at = event.source_ms();
        let (start, end) = match event {
            Event::Shortcut {
                duration_ms: Some(ms),
                ..
            } => (at, at.saturating_add(*ms as i64)),
            Event::Drag { from, .. } => {
                let start = match i.checked_sub(1).map(|n| &events[n]) {
                    Some(Event::Move {
                        source_ms,
                        position,
                    }) if position == from => *source_ms,
                    _ => at.saturating_sub(200),
                };
                (start, at)
            }
            _ => (at, at),
        };
        spans.push((start.saturating_sub(400), end.saturating_add(600)));
    }
    spans
}

/// Existing captions, gestures and editorial effects keep their reading time. Privacy
/// masks can span the entire edit and are retimed outwards after speed decisions.
fn protected_times(sp: &Screenplay) -> Vec<(i64, i64)> {
    let e = &sp.edit;
    let mut times = Vec::new();
    macro_rules! reserve {
        ($($list:expr),*) => {$(
            times.extend($list.iter().map(|cue| (cue.start_ms, cue.end_ms)));
        )*};
    }
    reserve!(
        e.captions,
        e.cards,
        e.highlights,
        e.spotlights,
        e.magnifiers,
        e.insets,
        e.graphics,
        e.luts
    );
    for keys in e.camera.windows(2) {
        let [a, b] = [keys[0], keys[1]];
        if a.center != b.center
            || a.zoom != b.zoom
            || a.tilt_x != b.tilt_x
            || a.tilt_y != b.tilt_y
            || a.perspective != b.perspective
        {
            times.push((a.at_ms, b.at_ms));
        }
    }
    times
}

fn merge_spans(mut spans: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (a, b) in spans {
        if let Some(prev) = merged.last_mut() {
            if prev.1 >= a {
                prev.1 = prev.1.max(b);
                continue;
            }
        }
        merged.push((a, b));
    }
    merged
}

/// Return the uninterrupted low-change spans of a single selected source clip.
fn idle_ranges(
    reader: &mut VideoReader,
    start: i64,
    end: i64,
    protected: &[(i64, i64)],
    minimum: i64,
) -> Result<Vec<(i64, i64)>> {
    let mut prev = downsample_luma(reader.frame_at(start as f64)?);
    let mut idle = Vec::new();
    let mut run = start;
    let mut t = start;
    while t < end {
        let next = (t + STEP).min(end);
        let cur = downsample_luma(reader.frame_at((next.min(end - 1)) as f64)?);
        let index = protected.partition_point(|&(_, b)| b <= t);
        let busy = protected.get(index).is_some_and(|&(a, _)| a < next);
        let diff: u64 = prev
            .iter()
            .zip(&cur)
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        let changed = diff as f64 > 1.8 * cur.len() as f64;
        // Always leave context on either side of a cut and around visible changes.
        if busy || changed || t == start || next == end {
            if t - run >= minimum {
                idle.push((run, t));
            }
            run = next;
        }
        prev = cur;
        t = next;
    }
    Ok(idle)
}

fn split(clip: Clip, gaps: &[(i64, i64)], speed: f64, out: &mut Vec<Clip>) {
    let mut cursor = clip.start_ms;
    for &(start, end) in gaps {
        if start > cursor {
            out.push(Clip {
                start_ms: cursor,
                end_ms: start,
                ..clip
            });
        }
        out.push(Clip {
            start_ms: start,
            end_ms: end,
            speed,
        });
        cursor = end;
    }
    if cursor < clip.end_ms {
        out.push(Clip {
            start_ms: cursor,
            ..clip
        });
    }
}

/// Detect idle spans across an unedited recording for library callers.
pub fn detect_idle_clips(
    video_path: &Path,
    events: &[Event],
    min_idle_ms: i64,
    fast_speed: f64,
) -> Result<Vec<Clip>> {
    let end_ms = inspect_video(video_path)?.duration_ms.round() as i64;
    if end_ms <= 0 {
        return Ok(Vec::new());
    }
    ensure!(
        min_idle_ms > 0 && fast_speed.is_finite(),
        "Invalid idle detector settings"
    );
    let mut reader = VideoReader::open(video_path)?;
    let gaps = idle_ranges(
        &mut reader,
        0,
        end_ms,
        &merge_spans(activity(events)),
        min_idle_ms,
    )?;
    let mut clips = Vec::new();
    split(
        Clip {
            start_ms: 0,
            end_ms,
            speed: 1.0,
        },
        &gaps,
        fast_speed.clamp(1.5, 12.0),
        &mut clips,
    );
    Ok(clips)
}

struct Gap {
    start: f64,
    end: f64,
    saved_before: i64,
}

impl Gap {
    fn saved(&self) -> i64 {
        self.saved_before + (self.end - self.start).round() as i64 / SPEED * (SPEED - 1)
    }
}

/// Full gaps save integral milliseconds because STEP is divisible by SPEED.
/// Round privacy boundaries outwards, including masks that last for a single ms.
fn retime(sp: &mut Screenplay, gaps: &[Gap]) {
    let map = |ms: i64, ceil: bool| {
        let index = gaps.partition_point(|gap| gap.end <= ms as f64);
        if let Some(gap) = gaps.get(index).filter(|g| g.start < ms as f64) {
            let time = gap.start - gap.saved_before as f64 + (ms as f64 - gap.start) / SPEED as f64;
            if ceil {
                time.ceil() as i64
            } else {
                time.floor() as i64
            }
        } else {
            ms - index.checked_sub(1).map_or(0, |i| gaps[i].saved())
        }
    };
    let edit = &mut sp.edit;
    edit.cover.at_ms = map(edit.cover.at_ms, false);
    for key in &mut edit.camera {
        key.at_ms = map(key.at_ms, false);
    }
    for mask in &mut edit.redactions {
        mask.start_ms = map(mask.start_ms, false);
        mask.end_ms = map(mask.end_ms, true);
    }
    macro_rules! shift {
        ($($list:expr),*) => {$(
            for cue in &mut $list {
                cue.start_ms = map(cue.start_ms, false);
                cue.end_ms = map(cue.end_ms, false);
            }
        )*};
    }
    shift!(
        edit.captions,
        edit.chapters,
        edit.cards,
        edit.highlights,
        edit.spotlights,
        edit.magnifiers,
        edit.insets,
        edit.graphics,
        edit.luts
    );
}

/// Split normal-speed clips only. Never restore trimmed footage, retime pre-existing
/// speed ramps, or detach a transition from its authored clip boundary.
pub(super) fn accelerate(
    sp: &mut Screenplay,
    story: &CompiledStory,
    preserve: impl Iterator<Item = (i64, i64)>,
) -> Result<bool> {
    ensure!(sp.edit.audio.is_none(),
        "--trim-idle conflicts with continuous edit.audio. Keep source audio at normal speed or use the transcript rough cut for spoken footage.");
    let mut reader = VideoReader::open(&story.source_path)?;
    let mut spans = activity(&sp.recording.events);
    spans.extend(preserve);
    for (a, b) in protected_times(sp) {
        spans.push((
            story.story_to_source_ms(a as f64).floor() as i64,
            story.story_to_source_ms(b as f64).ceil() as i64,
        ));
    }
    let spans = merge_spans(spans);
    let mut clips = Vec::new();
    let mut ends = Vec::new();
    let mut gaps: Vec<Gap> = Vec::new();
    for (&clip, segment) in sp.edit.clips.iter().zip(&story.clips) {
        if clip.speed == 1.0 && clip.end_ms - clip.start_ms >= MIN_IDLE + STEP {
            let ranges = idle_ranges(&mut reader, clip.start_ms, clip.end_ms, &spans, MIN_IDLE)?;
            for &(a, b) in &ranges {
                let offset = segment.story_start_ms - clip.start_ms as f64;
                gaps.push(Gap {
                    start: offset + a as f64,
                    end: offset + b as f64,
                    saved_before: gaps.last().map_or(0, Gap::saved),
                });
            }
            split(clip, &ranges, SPEED as f64, &mut clips);
        } else {
            clips.push(clip);
        }
        ends.push(clips.len() - 1);
    }
    if gaps.is_empty() {
        return Ok(false);
    }
    retime(sp, &gaps);
    for tr in &mut sp.edit.clip_transitions {
        tr.after_clip = ends[tr.after_clip];
    }
    sp.edit.clips = clips;
    Ok(true)
}

fn downsample_luma(img: &image::RgbaImage) -> Vec<u8> {
    let small = image::imageops::thumbnail(img, 64, 36);
    small
        .pixels()
        .map(|p| ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8)
        .collect()
}

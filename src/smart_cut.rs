//! Evidence-aware smart cuts with deterministic continuous time remapping.
//!
//! A cut is built only from observable evidence in the screenplay: verified
//! input events, protected editorial cues, optional transcript cue ranges,
//! optional detected beat times, and optional low-change idle spans measured
//! from the source video. Every retained source sample keeps a monotonic,
//! invertible story-time mapping; removed intervals are contiguous gaps whose
//! boundaries are clamped away from event and transcript evidence.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::media::{inspect_video, VideoReader};
use crate::model::CompiledStory;
use crate::screenplay::{load_screenplay, Clip, Event, Screenplay};
use crate::template;

/// A contiguous source interval removed from the original recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    pub start_ms: i64,
    pub end_ms: i64,
    pub reason: String,
}

/// A retained source interval and how it maps onto story time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeMap {
    pub source_start_ms: i64,
    pub source_end_ms: i64,
    pub story_start_ms: f64,
    pub story_end_ms: f64,
    pub speed: f64,
    pub easing: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartCutPlan {
    pub version: u32,
    pub fps: u32,
    pub source_duration_ms: i64,
    pub story_duration_ms: f64,
    /// Source milliseconds removed by the cuts; differs from `source_duration_ms - story_duration_ms`
    /// when input clips use speed != 1.0.
    pub saved_ms: f64,
    pub cuts: Vec<Cut>,
    pub ranges: Vec<RangeMap>,
    pub preserved_event_source_ms: Vec<i64>,
    pub transcript_gap_boundaries_ms: Vec<i64>,
    pub beat_boundaries_ms: Vec<i64>,
    /// Single canonical output-to-source map shared by video, audio, captions and pointer events.
    pub output_to_source_ms: Vec<f64>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartCutReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<PathBuf>,
    pub source_duration_ms: i64,
    pub story_duration_ms: f64,
    /// Source milliseconds removed by the cuts.
    pub saved_ms: f64,
    pub cut_count: usize,
    pub range_count: usize,
    pub preserved_event_source_ms: Vec<i64>,
    pub evidence: SmartCutEvidence,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SmartCutEvidence {
    pub events: usize,
    pub input_events: usize,
    pub protected_cues: usize,
    pub transcript_cues: usize,
    pub beats: usize,
    pub idle_candidates: usize,
    pub beat_aligned_cuts: usize,
    pub clip_boundary_snaps: usize,
}

#[derive(Debug, Clone)]
pub struct SmartCutOptions {
    pub transcript_srt: Option<PathBuf>,
    pub beats_json: Option<PathBuf>,
    pub detect_idle: bool,
    /// Positive idle labels are required before any idle span can be shortened.
    pub idle_annotations: Option<PathBuf>,
    pub min_gap_ms: i64,
    pub keep_context_ms: i64,
    pub output: Option<PathBuf>,
}

impl Default for SmartCutOptions {
    fn default() -> Self {
        Self {
            transcript_srt: None,
            beats_json: None,
            detect_idle: false,
            idle_annotations: None,
            min_gap_ms: 1400,
            keep_context_ms: 320,
            output: None,
        }
    }
}

/// Inclusive-start, exclusive-end source interval.
#[derive(Debug, Clone, Copy)]
struct Span {
    source: (i64, i64),
}

/// Convert an SRT time stamp to milliseconds. Shared syntax with `rough_cut.py`.
fn srt_timestamp(raw: &str) -> Result<i64> {
    let parts: Vec<&str> = raw.trim().split([':', ',', '.']).collect();
    if parts.len() != 4 {
        bail!("Invalid SRT timestamp {raw:?}");
    }
    let nums: Vec<i64> = parts
        .iter()
        .map(|p| p.parse::<i64>().with_context(|| format!("Invalid SRT timestamp {raw:?}")))
        .collect::<Result<_>>()?;
    if nums[0] < 0
        || !(0..60).contains(&nums[1])
        || !(0..60).contains(&nums[2])
        || !(0..1000).contains(&nums[3])
    {
        bail!("Invalid SRT timestamp {raw:?}");
    }
    let hours = nums[0].checked_mul(3_600_000).context("SRT timestamp overflow")?;
    let minutes = nums[1].checked_mul(60_000).context("SRT timestamp overflow")?;
    let seconds = nums[2].checked_mul(1_000).context("SRT timestamp overflow")?;
    hours
        .checked_add(minutes)
        .and_then(|v| v.checked_add(seconds))
        .and_then(|v| v.checked_add(nums[3]))
        .context("SRT timestamp overflow")
}

/// Parse SRT cues into half-open `(start_ms, end_ms)` source intervals.
pub fn parse_srt_cues(raw: &str) -> Result<Vec<(i64, i64)>> {
    let mut cues = Vec::new();
    let mut last_end = 0;
    let normalized = raw
        .strip_prefix('\u{feff}')
        .unwrap_or(raw)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut blocks: Vec<String> = Vec::new();
    let mut pending: Vec<&str> = Vec::new();
    for line in normalized.lines() {
        if line.trim().is_empty() {
            if !pending.is_empty() {
                blocks.push(pending.join("\n"));
                pending.clear();
            }
        } else {
            pending.push(line);
        }
    }
    if !pending.is_empty() {
        blocks.push(pending.join("\n"));
    }
    for block in &blocks {
        let mut lines = block.lines().map(str::trim);
        if let Some(first) = lines.clone().next() {
            if first.chars().all(|c| c.is_ascii_digit()) {
                lines.next();
            }
        }
        let timing = lines.next().context("Invalid SRT cue")?;
        let (start_raw, end_raw) = timing.split_once("-->").context("Invalid SRT cue timing")?;
        let start = srt_timestamp(start_raw)?;
        let end = srt_timestamp(end_raw)?;
        ensure!(start >= last_end && end > start, "Invalid or overlapping SRT cue");
        last_end = end;
        cues.push((start, end));
    }
    ensure!(!cues.is_empty(), "SRT contains no cues");
    Ok(cues)
}

/// Parse beat times from `stagecut detect-beats --json` output.
pub fn parse_beats(raw: &str) -> Result<Vec<i64>> {
    let value: serde_json::Value = serde_json::from_str(raw).context("Invalid beats JSON")?;
    let list = value
        .get("beats_ms")
        .and_then(|v| v.as_array())
        .context("beats JSON requires a beats_ms array")?;
    let mut beats = Vec::with_capacity(list.len());
    for item in list {
        let ms = item.as_i64().context("beats_ms must contain integers")?;
        ensure!(ms >= 0, "beats_ms must be non-negative");
        if beats.last().is_some_and(|&prev| ms <= prev) {
            bail!("beats_ms must be strictly increasing");
        }
        beats.push(ms);
    }
    Ok(beats)
}

fn merge_spans(mut spans: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (a, b) in spans {
        if a >= b {
            continue;
        }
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

/// Source-time intervals that must stay intact at normal speed.
fn event_spans(events: &[Event], duration_ms: i64) -> Vec<(i64, i64)> {
    const RESULT_CONTEXT_MS: i64 = 1_000;
    let mut spans = Vec::new();
    for (event, drag_start) in Event::with_drag_starts(events) {
        let at = event.source_ms();
        let (start, end) = match event {
            Event::Scroll { step_offsets_ms, .. } => (
                at,
                at.saturating_add(i64::from(step_offsets_ms.last().copied().unwrap_or(0))),
            ),
            Event::Hold { duration_ms: ms, .. }
            | Event::DoubleClick { interval_ms: Some(ms), .. }
            | Event::Shortcut { duration_ms: Some(ms), .. } => {
                (at, at.saturating_add(i64::from(*ms)))
            }
            Event::Drag { .. } => (drag_start.unwrap_or(at.saturating_sub(200)), at),
            _ => (at, at),
        };
        // Keep one second of visible result after each gesture before cutting.
        spans.push((
            start.saturating_sub(200).max(0),
            end.saturating_add(RESULT_CONTEXT_MS).min(duration_ms),
        ));
    }
    merge_spans(spans)
}

/// Positive idle labels in `{ "idle_ms": [[start, end], ...] }` form.
/// Unchanged pixels, missing input, or transport gaps alone are not proof of idle.
pub fn parse_idle_annotations(raw: &str) -> Result<Vec<(i64, i64)>> {
    let value: serde_json::Value = serde_json::from_str(raw).context("Invalid idle annotations JSON")?;
    let list = value
        .get("idle_ms")
        .and_then(|v| v.as_array())
        .context("idle annotations JSON requires an idle_ms array")?;
    let mut spans = Vec::with_capacity(list.len());
    for item in list {
        let pair = item.as_array().context("idle_ms entries must be [start, end] pairs")?;
        ensure!(pair.len() == 2, "idle_ms entries must be [start, end] pairs");
        let start = pair[0].as_i64().context("idle_ms bounds must be integers")?;
        let end = pair[1].as_i64().context("idle_ms bounds must be integers")?;
        ensure!(start >= 0 && end > start, "idle_ms bounds must satisfy 0 <= start < end");
        spans.push((start, end));
    }
    Ok(merge_spans(spans))
}

fn downsample_luma(img: &image::RgbaImage) -> Vec<u8> {
    let small = image::imageops::thumbnail(img, 64, 36);
    small
        .pixels()
        .map(|p| ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8)
        .collect()
}

/// Intersect positively marked idle labels with locally decoded low-change spans.
/// A label without observable pixel stability, or stability without a label, is never cut.
fn detect_idle(
    video_path: &Path,
    labels: &[(i64, i64)],
    protected: &[(i64, i64)],
    duration_ms: i64,
    min_idle_ms: i64,
) -> Result<Vec<(i64, i64)>> {
    const STEP: i64 = 250;
    let mut reader = VideoReader::open(video_path)?;
    let mut idle = Vec::new();
    let mut run = 0;
    let mut prev = downsample_luma(reader.frame_at(0.0)?);
    let mut t = 0;
    while t < duration_ms {
        let next = (t + STEP).min(duration_ms);
        let cur = downsample_luma(reader.frame_at(next as f64)?);
        let index = protected.partition_point(|&(_, b)| b <= t);
        let busy = protected.get(index).is_some_and(|&(a, _)| a < next);
        let labeled = labels.iter().any(|&(a, b)| a <= t && next <= b);
        let diff: u64 = prev
            .iter()
            .zip(&cur)
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        let changed = diff as f64 > 1.8 * cur.len() as f64;
        if busy || changed || !labeled || t == 0 || next == duration_ms {
            if t - run >= min_idle_ms {
                idle.push((run, t));
            }
            run = next;
        }
        prev = cur;
        t = next;
    }
    Ok(merge_spans(idle))
}

/// Insert a suffix before the final extension: `<stem>.json` -> `<stem>.<suffix>.json`.
fn appended_path(path: &Path, suffix: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name.as_str(), String::new()),
    };
    path.with_file_name(format!("{stem}.{suffix}{ext}"))
}

/// Derive the sibling plan path `<stem>.smart-cut.json` from an output screenplay.
/// Outputs already ending in `.smart-cut.json` get an additional suffix so the
/// plan can never replace the screenplay itself.
fn plan_path_for(output: &Path) -> PathBuf {
    let name = output
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output.json".into());
    let stem = name
        .strip_suffix(".smart-cut.json")
        .or_else(|| name.strip_suffix(".json"))
        .unwrap_or(&name);
    let suffix = if name.ends_with(".smart-cut.json") {
        ".smart-cut.smart-cut.json"
    } else {
        ".smart-cut.json"
    };
    output.with_file_name(format!("{stem}{suffix}"))
}

/// Create a unique temporary sibling path for atomic replacement.
fn temp_path_for(path: &Path) -> PathBuf {
    let pid = std::process::id();
    let mut counter = 0u32;
    loop {
        let candidate = appended_path(path, &format!("tmp-{pid}-{counter}"));
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

fn beat_near(value: i64, beats: &[i64], tolerance: i64) -> Option<i64> {
    let index = beats.partition_point(|&b| b < value - tolerance);
    beats[index..]
        .iter()
        .take_while(|&&b| b <= value + tolerance)
        .min_by_key(|&&beat| (beat - value).abs())
        .copied()
}

/// Compute the story clock from piecewise linear constant-speed source ranges.
/// This is the exact inverse of `story_to_source_ms` and matches the engine's
/// `edit.clips` mapping, so captions, overlays, redactions, camera keys,
/// pointer events and decoded frames share one clock.
pub fn story_time(ranges: &[RangeMap], source_ms: f64) -> f64 {
    for (idx, range) in ranges.iter().enumerate() {
        let is_last = idx + 1 == ranges.len();
        if source_ms < range.source_end_ms as f64
            || (is_last && source_ms <= range.source_end_ms as f64 + 1e-6)
        {
            let span = (range.source_end_ms - range.source_start_ms) as f64;
            let u = ((source_ms - range.source_start_ms as f64) / span).clamp(0.0, 1.0);
            return range.story_start_ms + u * (range.story_end_ms - range.story_start_ms);
        }
    }
    ranges.last().map_or(0.0, |r| r.story_end_ms)
}

/// Build an evidence-aware plan from a compiled single-source screenplay.
pub fn plan_story(
    story: &CompiledStory,
    screenplay: &Screenplay,
    source_duration_ms: i64,
    options: &SmartCutOptions,
) -> Result<(SmartCutPlan, SmartCutEvidence)> {
    ensure!(story.compiled_scenes.is_empty(), "smart-cut requires a single-source recording");
    ensure!(screenplay.edit.audio.is_none(), "smart-cut does not support continuous edit.audio");
    ensure!(
        screenplay.edit.clip_transitions.is_empty(),
        "smart-cut does not support existing clip_transitions"
    );
    ensure!(options.min_gap_ms > 0 && options.keep_context_ms >= 0, "Invalid gap settings");
    ensure!(
        options.min_gap_ms >= 2 * options.keep_context_ms + 200,
        "min_gap_ms must leave a positive removable core after context padding"
    );

    let mut evidence = SmartCutEvidence {
        events: screenplay.recording.events.len(),
        input_events: story.input_events.len(),
        protected_cues: screenplay.edit.activity_intervals().len(),
        ..Default::default()
    };
    // All story-time cues are converted once to source time using the compiled
    // input story map, so protected spans and subsequent cue checks share one
    // clock even when the input starts at a non-zero offset or uses speed != 1.
    let story_to_source = |story_ms: f64| -> i64 {
        (story.story_to_source_ms(story_ms.max(0.0)).floor() as i64).min(source_duration_ms)
    };
    let mut protected = event_spans(&screenplay.recording.events, source_duration_ms);
    let mut cue_spans: Vec<Span> = Vec::new();
    for (a, b) in screenplay.edit.activity_intervals() {
        let sa = story_to_source(a as f64);
        let eb = (story.story_to_source_ms(b as f64).ceil() as i64).min(source_duration_ms);
        protected.push((sa, eb.max(sa + 1)));
        cue_spans.push(Span { source: (sa, eb) });
    }
    for chapter in &screenplay.edit.chapters {
        for boundary in [chapter.start_ms, chapter.end_ms] {
            let at = story.story_to_source_ms(boundary as f64).floor() as i64;
            protected.push((at.saturating_sub(1), at.saturating_add(1)));
        }
    }
    // Protect the explicit first and last clip endpoints as provenance anchors.
    if let (Some(first), Some(last)) = (screenplay.edit.clips.first(), screenplay.edit.clips.last()) {
        protected.push((first.start_ms.max(0), (first.start_ms + 400).min(source_duration_ms)));
        protected.push(((last.end_ms - 400).max(0), last.end_ms.min(source_duration_ms)));
    }

    let mut idle_labels: Vec<(i64, i64)> = Vec::new();
    if let Some(path) = &options.idle_annotations {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Read idle annotations {}", path.display()))?;
        idle_labels = parse_idle_annotations(&raw)
            .with_context(|| format!("Parse idle annotations {}", path.display()))?;
        ensure!(
            idle_labels.last().is_none_or(|&(_, b)| b <= source_duration_ms + 1),
            "Idle annotations extend beyond the source"
        );
    }

    let mut transcript_cues: Vec<(i64, i64)> = Vec::new();
    if let Some(path) = &options.transcript_srt {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Read transcript {}", path.display()))?;
        transcript_cues = parse_srt_cues(&raw)
            .with_context(|| format!("Parse transcript {}", path.display()))?;
        evidence.transcript_cues = transcript_cues.len();
        for &(start, end) in &transcript_cues {
            ensure!(end <= source_duration_ms + 1, "Transcript extends beyond the source");
            protected.push((start, end));
        }
    }

    let mut beats: Vec<i64> = Vec::new();
    if let Some(path) = &options.beats_json {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Read beats {}", path.display()))?;
        beats = parse_beats(&raw).with_context(|| format!("Parse beats {}", path.display()))?;
        ensure!(
            beats.last().is_none_or(|&b| b <= source_duration_ms + 1),
            "Beats extend beyond the source"
        );
        evidence.beats = beats.len();
    }

    let protected = merge_spans(protected);
    let mut candidates: Vec<(i64, i64, &'static str)> = Vec::new();
    let mut warnings = Vec::new();
    if options.detect_idle {
        if idle_labels.is_empty() {
            warnings.push(
                "No positively marked idle spans were supplied; low-change pixels alone are not proof of idle, so no idle cuts were made."
                    .to_string(),
            );
        } else {
            for (start, end) in detect_idle(
                &story.source_path,
                &idle_labels,
                &protected.clone(),
                source_duration_ms,
                options.min_gap_ms,
            )? {
                candidates.push((start, end, "idle"));
            }
        }
    }
    evidence.idle_candidates = candidates.len();

    // Transcript and beat boundaries are candidate cues, never forced cuts. Only
    // gaps that are genuinely long, low-change, positively marked idle and clear
    // of evidence are removed.
    if options.transcript_srt.is_some() && !options.detect_idle {
        warnings.push(
            "Transcript cues protect speech; pass --detect-idle with --idle-annotations to measure removable low-change gaps."
                .to_string(),
        );
    }
    if options.beats_json.is_some()
        && options.transcript_srt.is_none()
        && !options.detect_idle
    {
        warnings.push(
            "Beat times only align permitted cut boundaries; they never create a cut on their own."
                .to_string(),
        );
    }

    // Clip each candidate away from protected spans and story cues, then snap
    // accepted boundaries to the nearest beat when it stays clear of evidence.
    let mut cuts: Vec<Cut> = Vec::new();
    let mut transcript_gap_boundaries_ms = Vec::new();
    let mut beat_boundaries_ms = Vec::new();
    let mut clip_boundary_snaps = 0;
    const BEAT_TOLERANCE_MS: i64 = 120;
    for (start, end, reason) in candidates {
        let mut cursor = start;
        while cursor < end {
            let index = protected.partition_point(|&(_, b)| b <= cursor);
            let blocked = protected
                .get(index)
                .is_some_and(|&(a, _)| a < end);
            if blocked {
                cursor = protected[index].1.max(cursor + 1);
                continue;
            }
            let next_block = protected.get(index).map_or(end, |&(a, _)| a.min(end));
            let core_start = cursor + options.keep_context_ms;
            let core_end = next_block.saturating_sub(options.keep_context_ms);
            if core_end - core_start >= options.min_gap_ms {
                let mut cut_start = core_start;
                let mut cut_end = core_end;
                // Beat snapping only tightens the removable core inward; it never
                // erodes the protected context around evidence or shrinks below
                // the configured minimum gap.
                if !beats.is_empty() {
                    if let Some(beat) = beat_near(core_start, &beats, BEAT_TOLERANCE_MS)
                        .filter(|&b| b >= core_start && core_end - b >= options.min_gap_ms)
                    {
                        cut_start = beat;
                        clip_boundary_snaps += 1;
                    }
                    if let Some(beat) = beat_near(core_end, &beats, BEAT_TOLERANCE_MS)
                        .filter(|&b| b <= core_end && b - cut_start >= options.min_gap_ms)
                    {
                        cut_end = beat;
                        clip_boundary_snaps += 1;
                    }
                }
                let cut = Cut {
                    start_ms: cut_start,
                    end_ms: cut_end,
                    reason: reason.to_string(),
                };
                if cut.start_ms < cut.end_ms {
                    if reason == "idle" && !transcript_cues.is_empty() {
                        for &(ts, te) in &transcript_cues {
                            if te <= cut.start_ms {
                                transcript_gap_boundaries_ms.push(cut.start_ms);
                                break;
                            }
                            if ts >= cut.end_ms {
                                break;
                            }
                        }
                    }
                    if !beats.is_empty() {
                        if beat_near(cut.start_ms, &beats, BEAT_TOLERANCE_MS).is_some() {
                            beat_boundaries_ms.push(cut.start_ms);
                        }
                        if beat_near(cut.end_ms, &beats, BEAT_TOLERANCE_MS).is_some() {
                            beat_boundaries_ms.push(cut.end_ms);
                        }
                    }
                    cuts.push(cut);
                }
            }
            cursor = next_block.max(cursor + 1);
        }
    }
    cuts.sort_by_key(|c| c.start_ms);
    cuts.dedup();
    evidence.beat_aligned_cuts = cuts
        .iter()
        .filter(|c| {
            beat_near(c.start_ms, &beats, BEAT_TOLERANCE_MS).is_some()
                || beat_near(c.end_ms, &beats, BEAT_TOLERANCE_MS).is_some()
        })
        .count();
    evidence.clip_boundary_snaps = clip_boundary_snaps;

    // Keep the input clip window and per-clip speed intact; cuts only split
    // existing kept source ranges. Zero-cut plans reproduce the original clips
    // and story duration exactly.
    let mut kept: Vec<(i64, i64, f64)> = Vec::new();
    for clip in &screenplay.edit.clips {
        ensure!(clip.speed > 0.0 && clip.speed.is_finite(), "Invalid input clip speed");
        let clip_start = clip.start_ms.max(0);
        let clip_end = clip.end_ms.min(source_duration_ms);
        if clip_end <= clip_start {
            continue;
        }
        let overlapping: Vec<&Cut> = cuts
            .iter()
            .filter(|c| c.start_ms < clip_end && c.end_ms > clip_start)
            .collect();
        let mut cursor = clip_start;
        for cut in overlapping {
            let cut_start = cut.start_ms.max(clip_start);
            let cut_end = cut.end_ms.min(clip_end);
            if cut_start > cursor {
                kept.push((cursor, cut_start, clip.speed));
            }
            cursor = cursor.max(cut_end);
        }
        if cursor < clip_end {
            kept.push((cursor, clip_end, clip.speed));
        }
    }
    if kept.is_empty() && cuts.is_empty() && !screenplay.edit.clips.is_empty() {
        // Preserve a fully out-of-range input clip without rewriting it.
        kept = screenplay
            .edit
            .clips
            .iter()
            .map(|c| (c.start_ms.max(0), c.end_ms.max(c.start_ms), c.speed))
            .collect();
    }
    ensure!(!kept.is_empty(), "Smart cut would remove the entire recording");

    let input_source_span: i64 = screenplay
        .edit
        .clips
        .iter()
        .map(|c| c.end_ms.min(source_duration_ms) - c.start_ms.max(0))
        .filter(|&len| len > 0)
        .sum();
    let total_removed: i64 = (input_source_span - kept.iter().map(|&(s, e, _)| e - s).sum::<i64>()).max(0);
    let mut ranges = Vec::with_capacity(kept.len());
    let mut story_cursor = 0.0_f64;
    for (start, end, speed) in kept {
        // All retained material keeps its original speed, so captions,
        // overlays, redactions, pointer events and decoded frames share one
        // linear output-to-source clock matching the engine's `edit.clips`.
        let story_len = (end - start) as f64 / speed;
        ranges.push(RangeMap {
            source_start_ms: start,
            source_end_ms: end,
            story_start_ms: story_cursor,
            story_end_ms: story_cursor + story_len,
            speed,
            easing: "linear".to_string(),
        });
        story_cursor += story_len;
    }

    // Ensure no protected event or cue falls inside a removed interval.
    let preserved_event_source_ms = screenplay
        .recording
        .events
        .iter()
        .map(Event::source_ms)
        .filter(|&ms| !cuts.iter().any(|c| ms >= c.start_ms && ms < c.end_ms))
        .collect::<Vec<_>>();
    ensure!(
        preserved_event_source_ms.len() == screenplay.recording.events.len(),
        "Internal error: a recorded event fell inside a removed cut"
    );
    for span in &cue_spans {
        ensure!(
            !cuts.iter().any(|c| c.start_ms < span.source.1 && span.source.0 < c.end_ms),
            "Internal error: a protected cue fell inside a removed cut"
        );
    }

    let sample_step_ms = 1000.0 / f64::from(screenplay.render.fps.max(1));
    let mut output_to_source_ms = Vec::new();
    let mut story_t = 0.0;
    while story_t < story_cursor - 1e-6 {
        output_to_source_ms.push((story_to_source_from_ranges(&ranges, story_t) * 1000.0).round() / 1000.0);
        story_t += sample_step_ms;
    }

    let plan = SmartCutPlan {
        version: 1,
        fps: screenplay.render.fps,
        source_duration_ms,
        story_duration_ms: story_cursor,
        saved_ms: total_removed as f64,
        cuts,
        ranges,
        preserved_event_source_ms,
        transcript_gap_boundaries_ms,
        beat_boundaries_ms,
        output_to_source_ms,
        warnings,
    };
    Ok((plan, evidence))
}

/// Apply a computed plan to a copy of the source screenplay, remapping story-time
/// cues and filtering recorded events so no pointer or key event is fabricated.
pub fn apply_plan(
    screenplay: &Screenplay,
    story: &CompiledStory,
    plan: &SmartCutPlan,
    source_duration_ms: i64,
) -> Result<Screenplay> {
    let mut out = screenplay.clone();
    // Screenplay cues are story time. Convert them back to source time through
    // the input story map first, then forward through the plan's retained ranges.
    let map_story = |ms: i64| -> f64 {
        let story_ms = (ms as f64).clamp(0.0, story.story_duration_ms);
        let source_ms = story.story_to_source_ms(story_ms);
        story_time(&plan.ranges, source_ms).floor()
    };
    // Remap masks directly in source time so a mask crossing a cut keeps its
    // full outward coverage, instead of relying on retime_story's floor/ceil.
    let masks = std::mem::take(&mut out.edit.redactions);
    out.edit.retime_story(map_story);
    out.edit.clip_transitions.clear();
    out.recording.events.retain(|ev| {
        let ms = ev.source_ms();
        !plan.cuts.iter().any(|c| ms >= c.start_ms && ms < c.end_ms)
    });
    // A redaction is dropped only when none of its source frames survive a cut.
    // Any retained overlap stays covered, with floor/ceil outward rounding around
    // the cut boundary so no retained source frame loses its mask.
    out.edit.redactions = masks
        .into_iter()
        .filter_map(|mut mask| {
            let a = story.story_to_source_ms((mask.start_ms as f64).clamp(0.0, story.story_duration_ms));
            let b = story.story_to_source_ms((mask.end_ms as f64).clamp(0.0, story.story_duration_ms));
            let overlaps: Vec<&RangeMap> = plan
                .ranges
                .iter()
                .filter(|r| a < r.source_end_ms as f64 && (r.source_start_ms as f64) < b)
                .collect();
            let first = overlaps.first()?;
            let last = overlaps.last()?;
            let kept_start = a.max(first.source_start_ms as f64);
            let kept_end = b.min(last.source_end_ms as f64);
            mask.start_ms = story_time(&plan.ranges, kept_start).floor() as i64;
            mask.end_ms = story_time(&plan.ranges, kept_end).ceil() as i64;
            (mask.end_ms > mask.start_ms).then_some(mask)
        })
        .collect();
    out.edit.clips = plan
        .ranges
        .iter()
        .map(|r| Clip {
            start_ms: r.source_start_ms,
            end_ms: r.source_end_ms,
            speed: r.speed,
        })
        .collect();
    ensure!(
        out.edit.cover.at_ms as f64 <= plan.story_duration_ms,
        "Remapped cover falls outside story duration"
    );
    ensure!(
        out.edit.clips.last().map_or(0, |c| c.end_ms) <= source_duration_ms,
        "Remapped clip exceeds source duration"
    );
    Ok(out)
}

/// Load a screenplay, compute the plan, and optionally write the edited JSON + dry-run plan.
pub fn run(
    screenplay_path: &Path,
    options: &SmartCutOptions,
) -> Result<(SmartCutReport, SmartCutPlan)> {
    let sp = load_screenplay(screenplay_path)?;
    ensure!(
        sp.edit.scenes.is_empty() && !sp.recording.path.trim().is_empty(),
        "smart-cut requires a recording screenplay with recording.path"
    );
    let root = screenplay_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let video_path = root.join(&sp.recording.path);
    let info = inspect_video(&video_path)?;
    let story = CompiledStory::compile(&sp, screenplay_path, &info)?;
    let source_duration_ms = info.duration_ms.round() as i64;
    let (plan, evidence) = plan_story(&story, &sp, source_duration_ms, options)?;
    let report = SmartCutReport {
        output: options.output.clone(),
        source_duration_ms,
        story_duration_ms: plan.story_duration_ms,
        saved_ms: plan.saved_ms,
        cut_count: plan.cuts.len(),
        range_count: plan.ranges.len(),
        preserved_event_source_ms: plan.preserved_event_source_ms.clone(),
        evidence,
        warnings: plan.warnings.clone(),
    };
    if let Some(output) = &options.output {
        let edited = apply_plan(&sp, &story, &plan, source_duration_ms)?;
        // Bind relative assets to the input document before validating the output.
        let edited = template::resolve_project_assets(&edited, root)?;
        let json = serde_json::to_string_pretty(&edited)?;
        // Reject any plan that cannot be compiled by the existing engine before
        // touching the destination file.
        CompiledStory::compile_auto(&edited, output)
            .with_context(|| format!("Validate edited screenplay at {}", output.display()))?;
        let plan_path = plan_path_for(output);
        ensure!(plan_path != *output, "Plan path must differ from the output screenplay");
        let plan_json = serde_json::to_string_pretty(&plan)?;
        let temp_output = temp_path_for(output);
        let temp_plan = temp_path_for(&plan_path);
        let write_result = (|| -> Result<()> {
            fs::write(&temp_output, json).with_context(|| format!("Write {}", temp_output.display()))?;
            fs::write(&temp_plan, plan_json).with_context(|| format!("Write {}", temp_plan.display()))?;
            fs::rename(&temp_output, output)
                .with_context(|| format!("Replace {}", output.display()))?;
            fs::rename(&temp_plan, &plan_path)
                .with_context(|| format!("Replace {}", plan_path.display()))?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp_output);
            let _ = fs::remove_file(&temp_plan);
        }
        write_result?;
    }
    Ok((report, plan))
}

/// Return the effective source timestamp for a story timestamp under a plan.
/// This is the single canonical output-to-source clock used for rendering,
/// captions, pointer events and plan exports.
pub fn story_to_source_ms(plan: &SmartCutPlan, story_ms: f64) -> f64 {
    story_to_source_from_ranges(&plan.ranges, story_ms)
}

fn story_to_source_from_ranges(ranges: &[RangeMap], story_ms: f64) -> f64 {
    for (idx, range) in ranges.iter().enumerate() {
        let start = range.story_start_ms;
        let end = range.story_end_ms;
        let span = (range.source_end_ms - range.source_start_ms) as f64;
        // The half-open range ends at `end`; a boundary story timestamp
        // belongs to the following range, where source time resumes.
        if story_ms <= end + 1e-6 {
            if (story_ms - end).abs() < 1e-6 {
                return if idx + 1 == ranges.len() {
                    range.source_end_ms as f64
                } else {
                    ranges[idx + 1].source_start_ms as f64
                };
            }
            let v = ((story_ms - start) / (end - start)).clamp(0.0, 1.0);
            return range.source_start_ms as f64 + v * span;
        }
    }
    ranges.last().map_or(0.0, |r| r.source_end_ms as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenplay::{Clip, Edit, Event, Point, Recording, Render};

    fn base(events: Vec<Event>) -> Screenplay {
        Screenplay {
            version: 1,
            recording: Recording {
                path: "source.mp4".into(),
                events,
                ..Default::default()
            },
            edit: Edit {
                clips: vec![Clip { start_ms: 0, end_ms: 20_000, speed: 1.0 }],
                ..Default::default()
            },
            render: Render { fps: 30, ..Default::default() },
            matting: None,
        }
    }

    fn video_info(duration_ms: f64) -> crate::media::VideoInfo {
        crate::media::VideoInfo {
            width: 640,
            height: 360,
            duration_ms,
            fps: 30.0,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        }
    }

    fn compiled(sp: &Screenplay) -> CompiledStory {
        CompiledStory::compile(sp, Path::new("base.json"), &video_info(20_000.0)).unwrap()
    }

    #[test]
    fn srt_and_beats_parsers_reject_bad_input() {
        let cues = parse_srt_cues(
            "1\n00:00:00,500 --> 00:00:01,000\nHello\n\n2\n00:00:01,200 --> 00:00:01,700\nWorld\n",
        )
        .unwrap();
        assert_eq!(cues, vec![(500, 1000), (1200, 1700)]);
        assert!(parse_srt_cues("00:00:02,000 --> 00:00:01,000\nBad").is_err());
        let beats = parse_beats(r#"{"bpm":120,"beats_ms":[0,500,1000]}"#).unwrap();
        assert_eq!(beats, vec![0, 500, 1000]);
        assert!(parse_beats(r#"{"beats_ms":[500,500]}"#).is_err());
    }

    fn plan_with_cut(start_ms: i64, end_ms: i64, source_duration_ms: i64) -> SmartCutPlan {
        let saved = (end_ms - start_ms) as f64;
        SmartCutPlan {
            version: 1,
            fps: 30,
            source_duration_ms,
            story_duration_ms: source_duration_ms as f64 - saved,
            saved_ms: saved,
            cuts: vec![Cut { start_ms, end_ms, reason: "idle".into() }],
            ranges: vec![
                RangeMap { source_start_ms: 0, source_end_ms: start_ms, story_start_ms: 0.0, story_end_ms: start_ms as f64, speed: 1.0, easing: "linear".into() },
                RangeMap { source_start_ms: end_ms, source_end_ms: source_duration_ms, story_start_ms: start_ms as f64, story_end_ms: source_duration_ms as f64 - saved, speed: 1.0, easing: "linear".into() },
            ],
            preserved_event_source_ms: vec![],
            transcript_gap_boundaries_ms: vec![],
            beat_boundaries_ms: vec![],
            output_to_source_ms: vec![],
            warnings: vec![],
        }
    }

    #[test]
    fn plan_story_preserves_events_cues_and_shared_clock() {
        let mut sp = base(vec![
            Event::Click { source_ms: 1_000, position: Point { x: 10.0, y: 10.0 }, button: Default::default(), modifiers: vec![] },
            Event::Click { source_ms: 15_000, position: Point { x: 20.0, y: 20.0 }, button: Default::default(), modifiers: vec![] },
        ]);
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 1_000,
            end_ms: 2_000,
            text: "First".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        let story = compiled(&sp);
        let (plan, evidence) = plan_story(&story, &sp, 20_000, &SmartCutOptions::default()).unwrap();
        assert!(plan.cuts.is_empty(), "without positive idle labels no gap is removed");
        assert_eq!(evidence.events, 2);
        assert_eq!(plan.preserved_event_source_ms, vec![1_000, 15_000]);

        // Apply an explicit 1.4 s cut and verify all cues share the same clock.
        let plan = plan_with_cut(5_000, 6_400, 20_000);
        let edited = apply_plan(&sp, &story, &plan, 20_000).unwrap();
        assert_eq!(edited.recording.events.len(), 2);
        assert_eq!(edited.edit.captions[0].start_ms, 1_000);
        assert_eq!(edited.edit.captions[0].end_ms, 2_000);
        let check = compiled(&edited);
        assert!((check.story_duration_ms - 18_600.0).abs() < 1e-6);
        assert_eq!(check.pointer_events.len(), story.pointer_events.len());
        let mapped_events = check.input_events.iter().map(|e| e.at_ms).collect::<Vec<_>>();
        assert!(mapped_events.iter().all(|&m| m <= 1_000 || m >= 13_600));
        for t in (0..=18_600).step_by(100) {
            let src = story_to_source_ms(&plan, t as f64);
            assert!((story_time(&plan.ranges, src) - t as f64).abs() < 1e-6);
        }
    }

    #[test]
    fn time_mapping_is_linear_invertible_and_matches_clips() {
        let plan = plan_with_cut(4_000, 5_400, 10_000);
        let mut prev_story = -1.0;
        for source in (0..=10_000).step_by(25) {
            if (4_000..5_400).contains(&source) {
                continue;
            }
            let story = story_time(&plan.ranges, source as f64);
            assert!(story > prev_story, "story clock must increase at {source}");
            let back = story_to_source_ms(&plan, story);
            assert!((back - source as f64).abs() < 1e-6, "inverse mismatch at {source}: story={story} back={back}");
            prev_story = story;
        }
        // Captions, redactions and pointer events all follow the exact clip clock.
        let mut sp = base(vec![Event::Click { source_ms: 6_000, position: Point { x: 10.0, y: 10.0 }, button: Default::default(), modifiers: vec![] }]);
        sp.edit.clips = vec![Clip { start_ms: 0, end_ms: 10_000, speed: 1.0 }];
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 6_000,
            end_ms: 7_000,
            text: "After cut".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        let edited = apply_plan(&sp, &compiled(&sp), &plan, 10_000).unwrap();
        assert_eq!(edited.edit.captions[0].start_ms, 4_600);
        assert_eq!(edited.edit.captions[0].end_ms, 5_600);
        assert_eq!(edited.recording.events[0].source_ms(), 6_000);
        let check = CompiledStory::compile(&edited, Path::new("base.json"), &video_info(10_000.0)).unwrap();
        assert!((check.story_to_source_ms(4_600.0) - 6_000.0).abs() < 1e-6);
    }

    #[test]
    fn nonzero_clip_origin_cues_are_protected_in_source_time() {
        let mut sp = base(vec![]);
        sp.edit.clips = vec![Clip { start_ms: 6_000, end_ms: 18_000, speed: 1.0 }];
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 2_000,
            end_ms: 4_000,
            text: "Spoken near a proposed cut".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        let story = compiled(&sp);
        let (plan, _) = plan_story(&story, &sp, 20_000, &SmartCutOptions::default()).unwrap();
        assert!(plan.cuts.is_empty());
        let edited = apply_plan(&sp, &story, &plan, 20_000).unwrap();
        assert_eq!(edited.edit.captions[0].start_ms, 2_000);
        assert_eq!(edited.edit.captions[0].end_ms, 4_000);
        assert_eq!(edited.edit.clips, sp.edit.clips);
    }

    #[test]
    fn nonzero_origin_and_speed_clips_survive_zero_cut_plan() {
        let mut sp = base(vec![Event::Click {
            source_ms: 8_000,
            position: Point { x: 10.0, y: 10.0 },
            button: Default::default(),
            modifiers: vec![],
        }]);
        sp.edit.clips = vec![Clip { start_ms: 5_000, end_ms: 10_000, speed: 2.0 }];
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 1_000,
            end_ms: 2_000,
            text: "Spoken in the trimmed and sped-up window".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        let story = compiled(&sp);
        assert!((story.story_duration_ms - 2_500.0).abs() < 1e-6);
        let (plan, _) = plan_story(&story, &sp, 20_000, &SmartCutOptions::default()).unwrap();
        assert!(plan.cuts.is_empty());
        assert_eq!(plan.ranges.len(), 1);
        assert_eq!(plan.ranges[0].source_start_ms, 5_000);
        assert_eq!(plan.ranges[0].source_end_ms, 10_000);
        assert!((plan.ranges[0].speed - 2.0).abs() < 1e-6);
        assert!((plan.story_duration_ms - 2_500.0).abs() < 1e-6);
        let edited = apply_plan(&sp, &story, &plan, 20_000).unwrap();
        assert_eq!(edited.edit.clips, sp.edit.clips);
        assert_eq!(edited.edit.captions[0].start_ms, 1_000);
        assert_eq!(edited.edit.captions[0].end_ms, 2_000);
        assert_eq!(edited.recording.events[0].source_ms(), 8_000);
        let check = compiled(&edited);
        assert!((check.story_duration_ms - 2_500.0).abs() < 1e-6);
    }

    fn redaction(start_ms: i64, end_ms: i64) -> crate::screenplay::Redaction {
        crate::screenplay::Redaction {
            start_ms,
            end_ms,
            rect: crate::screenplay::Rect { x: 10.0, y: 10.0, width: 50.0, height: 50.0 },
            label: None,
            style: None,
            strength: None,
        }
    }

    #[test]
    fn redactions_inside_cuts_are_dropped_but_cross_cut_coverage_is_preserved() {
        let mut sp = base(vec![
            Event::Click { source_ms: 1_000, position: Point { x: 10.0, y: 10.0 }, button: Default::default(), modifiers: vec![] },
            Event::Click { source_ms: 15_000, position: Point { x: 20.0, y: 20.0 }, button: Default::default(), modifiers: vec![] },
        ]);
        // Entirely inside the removed [5_000, 6_400) interval: no retained frames.
        sp.edit.redactions.push(redaction(5_200, 6_000));
        // Partially overlaps the cut: [4_800, 5_000) survives and must stay masked.
        sp.edit.redactions.push(redaction(4_800, 5_500));
        // Spans the whole cut: both sides must stay continuously covered.
        sp.edit.redactions.push(redaction(3_000, 9_000));
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 7_000,
            end_ms: 9_000,
            text: "After the cut".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        let story = compiled(&sp);
        let plan = plan_with_cut(5_000, 6_400, 20_000);
        let edited = apply_plan(&sp, &story, &plan, 20_000).unwrap();
        assert_eq!(edited.edit.redactions.len(), 2);
        assert_eq!(edited.edit.redactions[0].start_ms, 4_800);
        assert_eq!(edited.edit.redactions[0].end_ms, 5_000);
        assert_eq!(edited.edit.redactions[1].start_ms, 3_000);
        assert_eq!(edited.edit.redactions[1].end_ms, 7_600);
        assert_eq!(edited.edit.captions[0].start_ms, 5_600);
        assert_eq!(edited.edit.captions[0].end_ms, 7_600);
        let check = compiled(&edited);
        assert!((check.story_to_source_ms(5_600.0) - 7_000.0).abs() < 1e-6);
        // Every retained source frame inside [3_000, 9_000) is covered by the long mask.
        for source in (3_000..9_000).step_by(100) {
            if (5_000..6_400).contains(&source) {
                continue;
            }
            let story_ms = story_time(&plan.ranges, source as f64).floor() as i64;
            assert!(story_ms >= 3_000 && story_ms < 7_600, "uncovered source {source}");
        }
    }

    #[test]
    fn plan_path_never_replaces_the_input() {
        assert_eq!(
            plan_path_for(Path::new("out.json")),
            Path::new("out.smart-cut.json")
        );
        assert_eq!(
            plan_path_for(Path::new("out.smart-cut.json")),
            Path::new("out.smart-cut.smart-cut.json")
        );
        assert_eq!(
            temp_path_for(Path::new("out.json")).extension().unwrap(),
            "json"
        );
    }

    #[test]
    fn idle_annotations_require_positive_labels_and_reject_bad_input() {
        assert_eq!(parse_idle_annotations(r#"{"idle_ms":[[4000,6000],[5000,7000]]}"#).unwrap(), vec![(4_000, 7_000)]);
        assert!(parse_idle_annotations(r#"{"idle_ms":[[6000,4000]]}"#).is_err());
        assert!(parse_idle_annotations(r#"{"idle_ms":[[4000]]}"#).is_err());
    }

    #[test]
    fn cue_spans_and_canonical_map_cover_all_cues() {
        let mut sp = base(vec![
            Event::Click { source_ms: 1_000, position: Point { x: 10.0, y: 10.0 }, button: Default::default(), modifiers: vec![] },
            Event::Click { source_ms: 15_000, position: Point { x: 20.0, y: 20.0 }, button: Default::default(), modifiers: vec![] },
        ]);
        sp.edit.captions.push(crate::screenplay::Caption {
            start_ms: 3_800,
            end_ms: 5_200,
            text: "A phrase crosses the proposed cut".into(),
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        sp.edit.chapters.push(crate::screenplay::Chapter {
            start_ms: 3_900,
            end_ms: 5_100,
            title: "Cross".into(),
        });
        let options = SmartCutOptions::default();
        let (plan, _) = plan_story(&compiled(&sp), &sp, 20_000, &options).unwrap();
        assert!(plan.cuts.is_empty(), "ambiguous unmarked gaps must stay uncut");
        assert_eq!(plan.output_to_source_ms.len(), 600);
        assert!((plan.output_to_source_ms[100] - 3_333.333).abs() < 0.01);

        let strict = SmartCutOptions { detect_idle: true, ..options };
        let (plan, evidence) = plan_story(&compiled(&sp), &sp, 20_000, &strict).unwrap();
        assert!(plan.cuts.is_empty(), "unchanged pixels without positive idle labels must stay uncut");
        assert_eq!(evidence.idle_candidates, 0);
        assert!(plan.warnings.iter().any(|w| w.contains("positively marked idle")));
    }
}

//! Safe multi-aspect reframing planner and coverage evaluator.
//!
//! Works purely on structured target/control observations (from DCC-CUA actions,
//! highlights, visual-change detection, or external trackers such as optional
//! landmark/pose/validity-mask providers) without bundling an inference runtime.
use anyhow::{bail, ensure, Result};
use serde::Serialize;

use super::track::{self, TrackObservation};
use super::{CameraPlan, FocusSource, Framing, Pose, Shot, SpotlightDecision, Target};
use crate::model::{CompiledCameraKeyframe, CompiledStory};
use crate::scaling::Crop;
use crate::screenplay::{AutoCameraConfig, Point, Rect, Redaction};

pub const DEFAULT_SAFE_MARGIN: f64 = 0.08;
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.35;
const MAX_ASPECT_RATIO: f64 = 4.0;
const MIN_ZOOM: f64 = 1.0;

/// Target delivery aspect ratio (width : height).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AspectRatio {
    pub width: u32,
    pub height: u32,
}

impl AspectRatio {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let (w_str, h_str) = trimmed
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Aspect ratio must be W:H (e.g. 16:9, 1:1, 9:16), got '{trimmed}'"))?;
        let width: u32 = w_str
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid aspect ratio width in '{trimmed}'"))?;
        let height: u32 = h_str
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid aspect ratio height in '{trimmed}'"))?;
        ensure!(width > 0 && height > 0, "Aspect ratio values must be positive");
        let ratio = width as f64 / height as f64;
        ensure!(
            (1.0 / MAX_ASPECT_RATIO..=MAX_ASPECT_RATIO).contains(&ratio),
            "Aspect ratio {width}:{height} is outside supported range (1:4 to 4:1)"
        );
        Ok(Self { width, height })
    }

    pub fn value(self) -> f64 {
        self.width as f64 / self.height as f64
    }

    pub fn label(self) -> String {
        format!("{}:{}", self.width, self.height)
    }

    /// Compute even output dimensions fitting cleanly with the source's long edge.
    /// Returns `(out_width, out_height, needs_fit)`.
    pub fn output_dimensions(self, source_w: u32, source_h: u32) -> (u32, u32, bool) {
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let src_ratio = source_w as f64 / source_h.max(1) as f64;
        let dst_ratio = self.value();
        let matches_source = ((dst_ratio - src_ratio) / src_ratio).abs() <= 0.01;
        if matches_source {
            return (even(source_w as f64), even(source_h as f64), false);
        }
        let long_edge = source_w.max(source_h) as f64;
        if self.width == self.height {
            let side = even(source_w.min(source_h) as f64);
            (side, side, true)
        } else if dst_ratio < 1.0 {
            let h = even(long_edge);
            let w = even(h as f64 * dst_ratio);
            (w, h, true)
        } else {
            let w = even(long_edge);
            let h = even(w as f64 / dst_ratio);
            (w, h, true)
        }
    }
}

/// Configuration for safe multi-aspect reframing.
#[derive(Debug, Clone, Copy)]
pub struct ReframeOptions {
    pub aspect: AspectRatio,
    pub safe_margin: f64,
    pub min_confidence: f64,
}

impl ReframeOptions {
    pub fn validate(&self) -> Result<()> {
        if !self.safe_margin.is_finite() || !(0.0..=0.25).contains(&self.safe_margin) {
            bail!("--safe-margin must be in 0.0..=0.25");
        }
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            bail!("--min-confidence must be in 0.0..=1.0");
        }
        Ok(())
    }
}

/// Quantitative comparison metrics for one camera plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanMetrics {
    pub subject_coverage_ratio: f64,
    pub control_coverage_ratio: f64,
    pub out_of_frame_events: usize,
    pub edge_margin_violations: usize,
    pub max_pan_speed_norm_per_s: f64,
    pub avg_motion_lag_ms: f64,
    pub full_view_fallbacks: usize,
}

/// Full reframing report emitted in `DirectorReport` when `--aspect` is specified.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReframeReport {
    pub aspect: String,
    pub source_dimensions: [u32; 2],
    pub output_dimensions: [u32; 2],
    pub render_fit: bool,
    pub safe_margin: f64,
    pub min_confidence: f64,
    pub dropped_events: usize,
    pub cut_resets: usize,
    pub protected_redactions: usize,
    pub protected_captions: usize,
    pub baseline: PlanMetrics,
    pub reframed: PlanMetrics,
}

/// A validated subject sample in story space with optional provenance flags.
#[derive(Debug, Clone)]
pub(super) struct SubjectSample {
    pub start_ms: i64,
    pub end_ms: i64,
    pub min: Point,
    pub max: Point,
    pub reset: bool,
}

impl SubjectSample {
    fn from_target(t: Target) -> Self {
        Self {
            start_ms: t.start,
            end_ms: t.end,
            min: t.min,
            max: t.max,
            reset: false,
        }
    }

    fn center(&self) -> Point {
        Point {
            x: (self.min.x + self.max.x) * 0.5,
            y: (self.min.y + self.max.y) * 0.5,
        }
    }

    fn as_rect(&self) -> Rect {
        Rect {
            x: self.min.x,
            y: self.min.y,
            width: (self.max.x - self.min.x).max(0.0),
            height: (self.max.y - self.min.y).max(0.0),
        }
    }
}

/// Active control area in story time.
#[derive(Debug, Clone)]
pub(super) struct TimedControl {
    pub start_ms: i64,
    pub end_ms: i64,
    pub rect: Rect,
}

impl TimedControl {
    fn active_during(&self, start_ms: i64, end_ms: i64) -> bool {
        self.start_ms < end_ms && self.end_ms > start_ms
    }
}

pub(super) struct PreparedReframeInput {
    pub subjects: Vec<SubjectSample>,
    pub controls: Vec<TimedControl>,
    pub dropped_events: usize,
    pub cut_resets: usize,
}

fn is_fully_masked(min: Point, max: Point, start_ms: i64, end_ms: i64, masks: &[Redaction]) -> bool {
    masks.iter().any(|m| {
        let r = m.rect;
        m.start_ms <= start_ms
            && m.end_ms >= end_ms
            && min.x >= r.x
            && max.x <= r.x + r.width
            && min.y >= r.y
            && max.y <= r.y + r.height
    })
}

fn clamp_rect_to_crop(r: Rect, crop: Crop) -> Option<(Point, Point)> {
    let min_x = r.x.max(crop.x as f64);
    let min_y = r.y.max(crop.y as f64);
    let max_x = (r.x + r.width).min((crop.x + crop.width) as f64);
    let max_y = (r.y + r.height).min((crop.y + crop.height) as f64);
    (min_x <= max_x && min_y <= max_y).then_some((Point { x: min_x, y: min_y }, Point { x: max_x, y: max_y }))
}

/// Filter external track observations into reliable subject samples and timed controls.
/// Observations with `valid == Some(false)` or `confidence < min_confidence` are counted
/// as `dropped_events` rather than corrupting camera trajectories.
pub(super) fn prepare_from_track(
    observations: &[TrackObservation],
    track_controls: &[track::MappedControl],
    story: &CompiledStory,
    min_confidence: f64,
) -> PreparedReframeInput {
    let mut subjects = Vec::new();
    let mut controls = Vec::new();
    let mut dropped_events = 0usize;
    let mut cut_resets = 0usize;
    let mut pending_reset = false;

    for obs in observations {
        if obs.reset {
            pending_reset = true;
            cut_resets += 1;
        }
        let conf = obs.confidence.unwrap_or(1.0);
        if obs.valid == Some(false) || conf < min_confidence {
            dropped_events += 1;
            continue;
        }
        let Some((min, max)) = clamp_rect_to_crop(obs.rect, story.crop) else {
            dropped_events += 1;
            continue;
        };
        if obs.role == track::TargetRole::Control {
            controls.push(TimedControl {
                start_ms: obs.start_ms,
                end_ms: obs.end_ms,
                rect: Rect {
                    x: min.x,
                    y: min.y,
                    width: max.x - min.x,
                    height: max.y - min.y,
                },
            });
            continue;
        }
        if is_fully_masked(min, max, obs.start_ms, obs.end_ms, &story.redactions) {
            dropped_events += 1;
            continue;
        }
        subjects.push(SubjectSample {
            start_ms: obs.start_ms,
            end_ms: obs.end_ms,
            min,
            max,
            reset: pending_reset,
        });
        pending_reset = false;
    }

    for c in track_controls {
        if let Some((min, max)) = clamp_rect_to_crop(c.rect, story.crop) {
            controls.push(TimedControl {
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                rect: Rect {
                    x: min.x,
                    y: min.y,
                    width: max.x - min.x,
                    height: max.y - min.y,
                },
            });
        }
    }

    // Mark clip-boundary transitions inside subjects as cut resets so smoothing
    // never blends across hard edits.
    if subjects.len() > 1 {
        let clip_index = |t_ms: i64| {
            story
                .clips
                .partition_point(|c| c.story_end_ms <= t_ms as f64)
        };
        for i in 1..subjects.len() {
            let prev_end = (subjects[i - 1].end_ms - 1).max(subjects[i - 1].start_ms);
            if !subjects[i].reset && clip_index(subjects[i].start_ms) != clip_index(prev_end) {
                subjects[i].reset = true;
                cut_resets += 1;
            }
        }
    }

    PreparedReframeInput {
        subjects,
        controls,
        dropped_events,
        cut_resets,
    }
}

pub(super) fn prepare_from_targets(
    targets: &[Target],
    story: &CompiledStory,
) -> PreparedReframeInput {
    let mut subjects: Vec<SubjectSample> = targets
        .iter()
        .copied()
        .filter(|t| !is_fully_masked(t.min, t.max, t.start, t.end, &story.redactions))
        .map(SubjectSample::from_target)
        .collect();
    subjects.sort_by_key(|s| s.start_ms);

    let mut cut_resets = 0usize;
    if subjects.len() > 1 {
        let clip_index = |t_ms: i64| {
            story
                .clips
                .partition_point(|c| c.story_end_ms <= t_ms as f64)
        };
        for i in 1..subjects.len() {
            let prev_end = (subjects[i - 1].end_ms - 1).max(subjects[i - 1].start_ms);
            if clip_index(subjects[i].start_ms) != clip_index(prev_end) {
                subjects[i].reset = true;
                cut_resets += 1;
            }
        }
    }

    let dropped_events = targets.len().saturating_sub(subjects.len());
    PreparedReframeInput {
        subjects,
        controls: Vec::new(),
        dropped_events,
        cut_resets,
    }
}

fn union_bounds(samples: &[SubjectSample], controls: &[&TimedControl]) -> (Point, Point) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for s in samples {
        min_x = min_x.min(s.min.x);
        min_y = min_y.min(s.min.y);
        max_x = max_x.max(s.max.x);
        max_y = max_y.max(s.max.y);
    }
    for c in controls {
        min_x = min_x.min(c.rect.x);
        min_y = min_y.min(c.rect.y);
        max_x = max_x.max(c.rect.x + c.rect.width);
        max_y = max_y.max(c.rect.y + c.rect.height);
    }
    (Point { x: min_x, y: min_y }, Point { x: max_x, y: max_y })
}

/// Choose the minimal safe zoom that keeps both the subject and any active
/// control areas inside the safe margin. Falls back to `Pose::HOME` (full view)
/// when the combined region spans too much of the frame.
fn safe_pose_for_group(
    min: Point,
    max: Point,
    crop: Crop,
    max_zoom: f64,
    safe_margin: f64,
    caption_active: bool,
) -> (Pose, bool) {
    let cw = crop.width as f64;
    let ch = crop.height as f64;
    let span_w = (max.x - min.x).max(1.0);
    let span_h = (max.y - min.y).max(1.0);
    let usable = (1.0 - 2.0 * safe_margin).clamp(0.4, 1.0);
    let max_fit_x = (usable * cw) / span_w;
    let max_fit_y = (usable * ch) / span_h;
    let zoom = max_zoom.min(max_fit_x).min(max_fit_y);
    if zoom < 1.06 {
        return (Pose::HOME, true);
    }
    let zoom = zoom.max(MIN_ZOOM);
    let half = 0.5 / zoom;
    let mut cx = (((min.x + max.x) * 0.5) - crop.x as f64) / cw;
    let mut cy = (((min.y + max.y) * 0.5) - crop.y as f64) / ch;
    // When captions occupy the lower band, shift the camera window slightly
    // downward so the subject sits higher in the viewport, without clipping its top.
    if caption_active && cy + 0.04 <= 1.0 - half {
        let top_norm = (min.y - crop.y as f64) / ch;
        let bottom_norm = (max.y - crop.y as f64) / ch;
        let max_safe_cy = bottom_norm + half - 0.14 / zoom;
        let top_limit_cy = (top_norm + half - 0.04).max(cy);
        cy = cy.max(max_safe_cy.min(cy + 0.06).min(top_limit_cy));
    }
    cx = cx.clamp(half, 1.0 - half);
    cy = cy.clamp(half, 1.0 - half);
    (Pose { center: [cx, cy], zoom }, false)
}

/// Interpolate a compiled keyframe list linearly at `t_ms` for evaluation.
fn sample_camera(keyframes: &[CompiledCameraKeyframe], t_ms: i64) -> ([f64; 2], f64) {
    if keyframes.is_empty() {
        return ([0.5, 0.5], 1.0);
    }
    if t_ms <= keyframes[0].at_ms {
        return (keyframes[0].center_norm, keyframes[0].zoom);
    }
    let last = keyframes.last().unwrap();
    if t_ms >= last.at_ms {
        return (last.center_norm, last.zoom);
    }
    let idx = keyframes.partition_point(|k| k.at_ms <= t_ms);
    let a = &keyframes[idx - 1];
    let b = &keyframes[idx];
    let span = (b.at_ms - a.at_ms) as f64;
    if span <= 0.0 {
        return (b.center_norm, b.zoom);
    }
    let alpha = ((t_ms - a.at_ms) as f64 / span).clamp(0.0, 1.0);
    let cx = a.center_norm[0] + (b.center_norm[0] - a.center_norm[0]) * alpha;
    let cy = a.center_norm[1] + (b.center_norm[1] - a.center_norm[1]) * alpha;
    let z = a.zoom + (b.zoom - a.zoom) * alpha;
    ([cx, cy], z)
}

fn aperture_bounds(center_norm: [f64; 2], zoom: f64, crop: Crop) -> (f64, f64, f64, f64) {
    let z = zoom.max(1.0);
    let vw = crop.width as f64 / z;
    let vh = crop.height as f64 / z;
    let cx = crop.x as f64 + center_norm[0] * crop.width as f64;
    let cy = crop.y as f64 + center_norm[1] * crop.height as f64;
    let left = (cx - vw * 0.5).clamp(crop.x as f64, crop.x as f64 + crop.width as f64 - vw);
    let top = (cy - vh * 0.5).clamp(crop.y as f64, crop.y as f64 + crop.height as f64 - vh);
    (left, top, left + vw, top + vh)
}

fn rect_inside(min: Point, max: Point, bounds: (f64, f64, f64, f64), pad_x: f64, pad_y: f64) -> bool {
    let (l, t, r, b) = bounds;
    min.x >= l + pad_x - 1e-6
        && min.y >= t + pad_y - 1e-6
        && max.x <= r - pad_x + 1e-6
        && max.y <= b - pad_y + 1e-6
}

fn compute_metrics(
    keyframes: &[CompiledCameraKeyframe],
    subjects: &[SubjectSample],
    controls: &[TimedControl],
    crop: Crop,
    safe_margin: f64,
    full_view_fallbacks: usize,
) -> PlanMetrics {
    let mut subject_covered = 0usize;
    let mut out_of_frame = 0usize;
    let mut edge_violations = 0usize;
    let mut control_total = 0usize;
    let mut control_covered = 0usize;
    let mut total_lag_ms = 0.0f64;

    for s in subjects {
        let mid_t = (s.start_ms + s.end_ms) / 2;
        let (center_norm, zoom) = sample_camera(keyframes, mid_t);
        let bounds = aperture_bounds(center_norm, zoom, crop);
        let vw = bounds.2 - bounds.0;
        let vh = bounds.3 - bounds.1;
        if rect_inside(s.min, s.max, bounds, 0.0, 0.0) {
            subject_covered += 1;
        } else {
            out_of_frame += 1;
        }
        if zoom > 1.01
            && !rect_inside(s.min, s.max, bounds, vw * safe_margin, vh * safe_margin)
        {
            edge_violations += 1;
        }

        // Measure motion lag: how long after `s.start_ms` the camera arrives near the target.
        let (start_center, _) = sample_camera(keyframes, s.start_ms);
        let target_cx = (s.center().x - crop.x as f64) / crop.width as f64;
        let target_cy = (s.center().y - crop.y as f64) / crop.height as f64;
        let err_norm = (start_center[0] - target_cx).hypot(start_center[1] - target_cy);
        if err_norm > 0.05 {
            let mut lag = (s.end_ms - s.start_ms).max(0) as f64;
            let step = 50i64;
            let mut t = s.start_ms;
            while t <= s.end_ms + 1000 {
                let (c, _) = sample_camera(keyframes, t);
                if (c[0] - target_cx).hypot(c[1] - target_cy) <= 0.05 {
                    lag = (t - s.start_ms) as f64;
                    break;
                }
                t += step;
            }
            total_lag_ms += lag;
        }

        for ctrl in controls {
            if ctrl.active_during(s.start_ms, s.end_ms) {
                control_total += 1;
                let cmin = Point {
                    x: ctrl.rect.x,
                    y: ctrl.rect.y,
                };
                let cmax = Point {
                    x: ctrl.rect.x + ctrl.rect.width,
                    y: ctrl.rect.y + ctrl.rect.height,
                };
                if rect_inside(cmin, cmax, bounds, 0.0, 0.0) {
                    control_covered += 1;
                }
            }
        }
    }

    let mut max_speed = 0.0f64;
    for pair in keyframes.windows(2) {
        let dt_s = (pair[1].at_ms - pair[0].at_ms) as f64 / 1000.0;
        if dt_s > 0.0 {
            let dist = (pair[1].center_norm[0] - pair[0].center_norm[0])
                .hypot(pair[1].center_norm[1] - pair[0].center_norm[1]);
            max_speed = max_speed.max(dist / dt_s);
        }
    }

    let round4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let subject_coverage_ratio = if subjects.is_empty() {
        1.0
    } else {
        round4(subject_covered as f64 / subjects.len() as f64)
    };
    let control_coverage_ratio = if control_total == 0 {
        1.0
    } else {
        round4(control_covered as f64 / control_total as f64)
    };
    let avg_motion_lag_ms = if subjects.is_empty() {
        0.0
    } else {
        (total_lag_ms / subjects.len() as f64 * 10.0).round() / 10.0
    };

    PlanMetrics {
        subject_coverage_ratio,
        control_coverage_ratio,
        out_of_frame_events: out_of_frame,
        edge_margin_violations: edge_violations,
        max_pan_speed_norm_per_s: round4(max_speed),
        avg_motion_lag_ms,
        full_view_fallbacks,
    }
}

/// Build a smooth, jitter-free, safe-framed camera plan and compare it against
/// the baseline `auto-camera` plan on the same targets.
pub(super) fn plan_reframe(
    prepared: &PreparedReframeInput,
    baseline: &CameraPlan,
    source: FocusSource,
    story: &CompiledStory,
    cfg: &AutoCameraConfig,
    options: &ReframeOptions,
) -> (CameraPlan, ReframeReport) {
    let crop = story.crop;
    let duration = story.story_duration_ms.floor() as i64;
    let approach = story.camera_response_ms.round().clamp(1.0, 5000.0) as i64;
    let deadzone = cfg
        .deadzone_px
        .min(0.15 * crop.width.min(crop.height) as f64);

    let (out_w, out_h, render_fit) = options
        .aspect
        .output_dimensions(story.source_width, story.source_height);

    // Group contiguous subjects without crossing explicit cut/seek resets or long gaps.
    let mut groups: Vec<Vec<SubjectSample>> = Vec::new();
    for sample in &prepared.subjects {
        let should_split = match groups.last().and_then(|g| g.last()) {
            None => true,
            Some(prev) => {
                if sample.reset {
                    true
                } else {
                    let gap = sample.start_ms - prev.end_ms;
                    let a = prev.center();
                    let b = sample.center();
                    let dist = (a.x - b.x).hypot(a.y - b.y);
                    !(gap <= cfg.cluster_ms && dist <= 2.2 * deadzone)
                        && gap >= approach.clamp(240, 550)
                }
            }
        };
        if should_split {
            groups.push(vec![sample.clone()]);
        } else if let Some(g) = groups.last_mut() {
            g.push(sample.clone());
        }
    }

    let mut plan = CameraPlan {
        source,
        keyframes: Vec::new(),
        shots: Vec::new(),
    };
    let mut fallbacks = 0usize;
    let mut protected_captions = 0usize;

    if let Some(first_group) = groups.first() {
        let first_start = first_group[0].start_ms;
        if first_start >= 150 {
            plan.keyframes.push(Pose::HOME.at(0));
            if first_start > approach {
                plan.keyframes.push(Pose::HOME.at(first_start - approach));
            }
        }
    }

    let mut last_pose: Option<Pose> = None;
    for (idx, group) in groups.iter().enumerate() {
        let g_start = group[0].start_ms;
        let g_end = group.last().unwrap().end_ms;
        let active_controls: Vec<&TimedControl> = prepared
            .controls
            .iter()
            .filter(|c| c.active_during(g_start, g_end))
            .collect();
        let caption_active = story
            .captions
            .iter()
            .any(|cap| cap.start_ms < g_end && cap.end_ms > g_start);
        if caption_active {
            protected_captions += 1;
        }
        let (min, max) = union_bounds(group, &active_controls);
        let (mut pose, fell_back) = safe_pose_for_group(
            min,
            max,
            crop,
            cfg.zoom.clamp(1.05, 6.0),
            options.safe_margin,
            caption_active,
        );
        if fell_back {
            fallbacks += 1;
        }
        // Hysteresis: reuse the prior pose when the new group fits inside it with
        // safe margin and no reset crossed between them, preventing jittery micro-pans.
        let has_reset = group[0].reset;
        if !has_reset {
            if let Some(prev_pose) = last_pose {
                let bounds = aperture_bounds(prev_pose.center, prev_pose.zoom, crop);
                let vw = bounds.2 - bounds.0;
                let vh = bounds.3 - bounds.1;
                if (prev_pose.zoom - pose.zoom).abs() <= 0.25
                    && rect_inside(min, max, bounds, vw * options.safe_margin, vh * options.safe_margin)
                {
                    pose = prev_pose;
                }
            }
        }

        let arrive = if idx == 0 && g_start < 150 {
            0
        } else {
            g_start
        };
        if has_reset && idx > 0 {
            // Hard snap on cut/seek reset without blending from the previous shot.
            if let Some(prev_key) = plan.keyframes.last() {
                if arrive > prev_key.at_ms {
                    plan.keyframes.push(Pose::HOME.at(arrive));
                }
            }
        }
        plan.keyframes.push(pose.at(arrive));
        last_pose = Some(pose);

        let dwell = g_end.saturating_add(cfg.dwell_ms).min(duration);
        let back = dwell.saturating_add(cfg.return_ms);
        let next = groups.get(idx + 1);
        let next_start = next.map(|n| n[0].start_ms);
        let home_until = next_start.map(|ns| ns - approach);
        let next_reset = next.is_some_and(|n| n[0].reset);
        let reset_home = !next_reset && home_until.map_or(back <= duration, |until| until - back >= 240);
        let hold = match next_start {
            Some(ns) if !reset_home => {
                let pan_budget = approach.min(((ns - g_end).max(0)) * 2 / 3);
                (ns - pan_budget).max(arrive)
            }
            None if !reset_home => duration,
            _ => dwell,
        };
        if hold > arrive {
            plan.keyframes.push(pose.at(hold));
        }
        if reset_home {
            plan.keyframes.push(Pose::HOME.at(back));
            if let Some(until) = home_until {
                if until > back {
                    plan.keyframes.push(Pose::HOME.at(until));
                }
            }
        }

        plan.shots.push(Shot {
            arrive_ms: arrive,
            hold_until_ms: hold,
            zoom: pose.zoom,
            center: Point {
                x: crop.x as f64 + pose.center[0] * crop.width as f64,
                y: crop.y as f64 + pose.center[1] * crop.height as f64,
            },
            target: Point {
                x: (min.x + max.x) * 0.5,
                y: (min.y + max.y) * 0.5,
            },
            focus: group[0].as_rect(),
            result_ms: None,
            framing: if pose.zoom <= 1.01 {
                Framing::Overview
            } else if source == FocusSource::Track {
                Framing::Track
            } else {
                Framing::Action
            },
            spotlight: SpotlightDecision::Off,
            spotlight_window_ms: None,
        });
    }

    let baseline_fallbacks = baseline
        .shots
        .iter()
        .filter(|s| s.zoom <= 1.01)
        .count();
    let baseline_metrics = compute_metrics(
        &baseline.keyframes,
        &prepared.subjects,
        &prepared.controls,
        crop,
        options.safe_margin,
        baseline_fallbacks,
    );
    let reframed_metrics = compute_metrics(
        &plan.keyframes,
        &prepared.subjects,
        &prepared.controls,
        crop,
        options.safe_margin,
        fallbacks,
    );

    let report = ReframeReport {
        aspect: options.aspect.label(),
        source_dimensions: [story.source_width, story.source_height],
        output_dimensions: [out_w, out_h],
        render_fit,
        safe_margin: options.safe_margin,
        min_confidence: options.min_confidence,
        dropped_events: prepared.dropped_events,
        cut_resets: prepared.cut_resets,
        protected_redactions: story.redactions.len(),
        protected_captions,
        baseline: baseline_metrics,
        reframed: reframed_metrics,
    };

    (plan, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_aspect_ratios_and_rejects_invalid() {
        let wide = AspectRatio::parse("16:9").unwrap();
        assert_eq!(wide.output_dimensions(1280, 720), (1280, 720, false));

        let square = AspectRatio::parse("1:1").unwrap();
        assert_eq!(square.output_dimensions(1280, 720), (720, 720, true));

        let portrait = AspectRatio::parse("9:16").unwrap();
        assert_eq!(portrait.output_dimensions(1280, 720), (720, 1280, true));

        for bad in ["", "16", "0:9", "9:0", "-1:1", "10:1", "abc:def"] {
            assert!(AspectRatio::parse(bad).is_err(), "expected error for {bad}");
        }
    }

    #[test]
    fn safe_pose_falls_back_to_full_view_when_subject_plus_control_exceed_window() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        // Small subject fits nicely with zoom > 1.
        let (zoomed, fell_back) = safe_pose_for_group(
            Point { x: 400.0, y: 200.0 },
            Point { x: 600.0, y: 360.0 },
            crop,
            1.8,
            0.08,
            false,
        );
        assert!(!fell_back);
        assert!(zoomed.zoom > 1.2);

        // Wide subject + distant control forces safe fallback to full view.
        let (home, fell_back) = safe_pose_for_group(
            Point { x: 40.0, y: 80.0 },
            Point { x: 1220.0, y: 660.0 },
            crop,
            1.8,
            0.08,
            false,
        );
        assert!(fell_back);
        assert_eq!(home.zoom, 1.0);
        assert_eq!(home.center, [0.5, 0.5]);
    }

    #[test]
    fn metrics_distinguish_dropped_out_of_frame_and_covered_targets() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        let subjects = vec![
            SubjectSample {
                start_ms: 500,
                end_ms: 1500,
                min: Point { x: 100.0, y: 200.0 },
                max: Point { x: 260.0, y: 340.0 },
                reset: false,
            },
            SubjectSample {
                start_ms: 2000,
                end_ms: 3000,
                min: Point { x: 960.0, y: 220.0 },
                max: Point { x: 1160.0, y: 380.0 },
                reset: true,
            },
        ];
        let controls = vec![TimedControl {
            start_ms: 0,
            end_ms: 4000,
            rect: Rect {
                x: 40.0,
                y: 620.0,
                width: 240.0,
                height: 60.0,
            },
        }];

        // Tight camera stuck on the left misses the right target and control bar.
        let bad_keys = vec![
            CompiledCameraKeyframe {
                at_ms: 0,
                center_norm: [0.18, 0.35],
                zoom: 2.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            },
            CompiledCameraKeyframe {
                at_ms: 4000,
                center_norm: [0.18, 0.35],
                zoom: 2.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            },
        ];
        let bad = compute_metrics(&bad_keys, &subjects, &controls, crop, 0.08, 0);
        assert_eq!(bad.out_of_frame_events, 1);
        assert_eq!(bad.subject_coverage_ratio, 0.5);
        assert_eq!(bad.control_coverage_ratio, 0.0);

        // Full view keeps both subjects and control bar 100% covered.
        let safe_keys = vec![
            CompiledCameraKeyframe {
                at_ms: 0,
                center_norm: [0.5, 0.5],
                zoom: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            },
            CompiledCameraKeyframe {
                at_ms: 4000,
                center_norm: [0.5, 0.5],
                zoom: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            },
        ];
        let safe = compute_metrics(&safe_keys, &subjects, &controls, crop, 0.08, 1);
        assert_eq!(safe.out_of_frame_events, 0);
        assert_eq!(safe.subject_coverage_ratio, 1.0);
        assert_eq!(safe.control_coverage_ratio, 1.0);
    }

    #[test]
    fn reframe_options_reject_out_of_range_values() {
        let aspect = AspectRatio::parse("9:16").unwrap();
        assert!(ReframeOptions {
            aspect,
            safe_margin: 0.08,
            min_confidence: 0.35,
        }
        .validate()
        .is_ok());
        assert!(ReframeOptions {
            aspect,
            safe_margin: 0.4,
            min_confidence: 0.35,
        }
        .validate()
        .is_err());
        assert!(ReframeOptions {
            aspect,
            safe_margin: 0.08,
            min_confidence: 1.2,
        }
        .validate()
        .is_err());
    }

    #[test]
    fn prepare_from_track_drops_invalid_low_conf_and_redacted_and_resets_at_cuts() {
        let sp = crate::screenplay::Screenplay {
            version: 1,
            recording: crate::screenplay::Recording {
                path: "fixture.mp4".into(),
                ..Default::default()
            },
            matting: None,
            edit: crate::screenplay::Edit {
                clips: vec![
                    crate::screenplay::Clip {
                        start_ms: 0,
                        end_ms: 1000,
                        speed: 1.0,
                    },
                    crate::screenplay::Clip {
                        start_ms: 1000,
                        end_ms: 2000,
                        speed: 1.0,
                    },
                ],
                redactions: vec![Redaction {
                    start_ms: 0,
                    end_ms: 2000,
                    rect: Rect {
                        x: 20.0,
                        y: 20.0,
                        width: 100.0,
                        height: 60.0,
                    },
                    style: Some(crate::screenplay::RedactionStyle::SolidBlack),
                    strength: None,
                    label: None,
                }],
                ..Default::default()
            },
            render: crate::screenplay::Render::for_recording(1280, 720, 30),
        };
        let info = crate::media::VideoInfo {
            width: 1280,
            height: 720,
            duration_ms: 2000.0,
            fps: 30.0,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        };
        let story = CompiledStory::compile(&sp, std::path::Path::new("fixture.json"), &info).unwrap();
        let obs = vec![
            // Valid in clip 0
            TrackObservation {
                start_ms: 0,
                end_ms: 1000,
                rect: Rect { x: 400.0, y: 200.0, width: 120.0, height: 100.0 },
                role: track::TargetRole::Subject,
                confidence: Some(0.9),
                valid: Some(true),
                reset: false,
            },
            // Invalid motion validity mask -> dropped
            TrackObservation {
                start_ms: 200,
                end_ms: 400,
                rect: Rect { x: 900.0, y: 200.0, width: 120.0, height: 100.0 },
                role: track::TargetRole::Subject,
                confidence: Some(0.9),
                valid: Some(false),
                reset: false,
            },
            // Low confidence -> dropped
            TrackObservation {
                start_ms: 400,
                end_ms: 600,
                rect: Rect { x: 900.0, y: 200.0, width: 120.0, height: 100.0 },
                role: track::TargetRole::Subject,
                confidence: Some(0.1),
                valid: Some(true),
                reset: false,
            },
            // Fully inside redaction -> dropped
            TrackObservation {
                start_ms: 500,
                end_ms: 700,
                rect: Rect { x: 30.0, y: 25.0, width: 50.0, height: 30.0 },
                role: track::TargetRole::Subject,
                confidence: Some(0.95),
                valid: Some(true),
                reset: false,
            },
            // Valid in clip 1 -> exact boundary triggers cut reset
            TrackObservation {
                start_ms: 1000,
                end_ms: 1800,
                rect: Rect { x: 600.0, y: 220.0, width: 140.0, height: 110.0 },
                role: track::TargetRole::Subject,
                confidence: Some(0.85),
                valid: Some(true),
                reset: false,
            },
        ];
        let prepared = prepare_from_track(&obs, &[], &story, DEFAULT_MIN_CONFIDENCE);
        assert_eq!(prepared.subjects.len(), 2);
        assert_eq!(prepared.dropped_events, 3);
        assert_eq!(prepared.cut_resets, 1);
        assert!(prepared.subjects[1].reset);
    }
}

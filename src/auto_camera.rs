//! Plan editable recording shots in story time, before cover-frame insertion.
mod idle;
mod track;
mod visual;
mod workflow;

use crate::model::{CompiledCameraKeyframe, MappedPointerEvent};
use crate::scaling::Crop;
use crate::screenplay::{
    AutoCameraConfig, Camera, Magnifier, Overlay, Point, Rect, Redaction, Spotlight,
    SpotlightShape, DEFAULT_CAMERA_RESPONSE_MS,
};
use serde::Serialize;

pub use idle::detect_idle_clips;
pub use workflow::{direct_recording, DirectorOptions, DirectorReport};

/// How pointer focus is chosen. `Hybrid` correlates a click with the visual
/// change it causes so a navigation trigger frames the panel it opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum FocusMode {
    #[default]
    Pointer,
    Hybrid,
}

/// A single-point click at a viewport corner or hard against an edge tends to
/// frame mostly empty space. Keep those shots near the overview instead of
/// zooming into an empty corner. Mid-edge targets still zoom normally.
const EDGE_ZOOM_CAP: f64 = 1.30;
/// Extremely close to a single edge (e.g. a top tab bar at y = 0.027h).
const EXTREME_EDGE: f64 = 0.06;
/// A corner band on both axes at once (e.g. a bottom-right button).
const CORNER_MIN: f64 = 0.18;
const CORNER_MAX: f64 = 0.82;

/// Bounds in source pixels. A click starts with zero area, a drag spans both endpoints.
#[derive(Debug, Clone, Copy)]
struct Target {
    start: i64,
    end: i64,
    min: Point,
    max: Point,
    /// Optional upper zoom bound set by hybrid causal framing.
    zoom_cap: Option<f64>,
}

impl Target {
    fn new(start: i64, end: i64, a: Point, b: Point, crop: Crop) -> Option<Self> {
        let min = Point {
            x: a.x.min(b.x).max(crop.x as f64),
            y: a.y.min(b.y).max(crop.y as f64),
        };
        let max = Point {
            x: a.x.max(b.x).min((crop.x + crop.width) as f64),
            y: a.y.max(b.y).min((crop.y + crop.height) as f64),
        };
        (min.x <= max.x
            && min.y <= max.y
            && min.x < (crop.x + crop.width) as f64
            && min.y < (crop.y + crop.height) as f64)
            .then_some(Self {
                start,
                end,
                min,
                max,
                zoom_cap: None,
            })
    }

    /// True for a zero-area pointer click (as opposed to a drag or highlight).
    fn is_point(&self) -> bool {
        (self.max.x - self.min.x) < 1.0 && (self.max.y - self.min.y) < 1.0
    }

    fn with_zoom_cap(mut self, cap: f64) -> Self {
        self.zoom_cap = Some(self.zoom_cap.map_or(cap, |v| v.min(cap)));
        self
    }

    fn center(&self) -> Point {
        Point {
            x: (self.min.x + self.max.x) * 0.5,
            y: (self.min.y + self.max.y) * 0.5,
        }
    }

    fn merge(&mut self, other: Self) {
        self.end = self.end.max(other.end);
        self.min.x = self.min.x.min(other.min.x);
        self.min.y = self.min.y.min(other.min.y);
        self.max.x = self.max.x.max(other.max.x);
        self.max.y = self.max.y.max(other.max.y);
        // A merged shot contains multiple gestures, so keep the strictest bound.
        self.zoom_cap = match (self.zoom_cap, other.zoom_cap) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    /// Reserve context around the entire gesture, including both ends of a slider.
    fn pose(&self, crop: Crop, max_zoom: f64) -> Pose {
        let w = crop.width as f64;
        let h = crop.height as f64;
        let center = self.center();
        // A lone click near a border often points into mostly empty space. Bias
        // it towards the overview instead of zooming into an empty corner.
        let cx_norm = (center.x - crop.x as f64) / w;
        let cy_norm = (center.y - crop.y as f64) / h;
        let near_edge = self.is_point()
            && ((cx_norm < EXTREME_EDGE
                || cx_norm > 1.0 - EXTREME_EDGE
                || cy_norm < EXTREME_EDGE
                || cy_norm > 1.0 - EXTREME_EDGE)
                || ((cx_norm < CORNER_MIN || cx_norm > CORNER_MAX)
                    && (cy_norm < CORNER_MIN || cy_norm > CORNER_MAX)));
        let limit = max_zoom
            .min(0.78 * w / (self.max.x - self.min.x).max(f64::MIN_POSITIVE))
            .min(0.78 * h / (self.max.y - self.min.y).max(f64::MIN_POSITIVE))
            .min(self.zoom_cap.unwrap_or(f64::INFINITY));
        let zoom = if near_edge {
            limit.min(EDGE_ZOOM_CAP)
        } else {
            limit
        }
        .max(1.0);
        let half = 0.5 / zoom;
        Pose {
            center: [
                ((center.x - crop.x as f64) / w).clamp(half, 1.0 - half),
                ((center.y - crop.y as f64) / h).clamp(half, 1.0 - half),
            ],
            zoom,
        }
    }

    fn aperture(&self, crop: Crop) -> Rect {
        // Round the outside edges to whole pixels to avoid overstepping a crop by a ULP.
        let pad = (crop.width.min(crop.height) as f64 * 0.12).ceil();
        let x = (self.min.x - pad * 1.35).floor().max(crop.x as f64);
        let y = (self.min.y - pad * 0.8).floor().max(crop.y as f64);
        let right = (self.max.x + pad * 1.35)
            .ceil()
            .min((crop.x + crop.width) as f64);
        let bottom = (self.max.y + pad * 0.8)
            .ceil()
            .min((crop.y + crop.height) as f64);
        Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    center: [f64; 2],
    zoom: f64,
}

impl Pose {
    const HOME: Self = Self {
        center: [0.5, 0.5],
        zoom: 1.0,
    };

    fn at(self, at_ms: i64) -> CompiledCameraKeyframe {
        CompiledCameraKeyframe {
            at_ms,
            center_norm: self.center,
            zoom: self.zoom,
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
        }
    }
}

/// Report the actual story-time holds and visible source region without recording keystrokes.
#[derive(Debug, Serialize)]
pub struct Shot {
    pub arrive_ms: i64,
    pub hold_until_ms: i64,
    pub zoom: f64,
    pub center: Point,
    pub target: Point,
    pub focus: Rect,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusSource {
    #[default]
    None,
    Pointer,
    Hybrid,
    Highlights,
    VisualChange,
    Track,
}

#[derive(Default)]
pub(crate) struct CameraPlan {
    pub source: FocusSource,
    pub keyframes: Vec<CompiledCameraKeyframe>,
    pub shots: Vec<Shot>,
}

impl CameraPlan {
    // Split a short pan halfway between holds. Both effects use half-open
    // intervals so the two apertures never stack on the same frame.
    fn effect_windows(&self, duration: i64) -> impl Iterator<Item = (&Shot, i64, i64)> {
        let mut previous_end = 0;
        self.shots.iter().enumerate().filter_map(move |(i, shot)| {
            let start = (shot.arrive_ms - 160).max(previous_end);
            let mut end = shot.hold_until_ms.saturating_add(140).min(duration);
            if let Some(next) = self.shots.get(i + 1) {
                if next.arrive_ms - 160 < end {
                    end = shot.hold_until_ms + (next.arrive_ms - shot.hold_until_ms) / 2;
                }
            }
            previous_end = end;
            (end > start).then_some((shot, start, end))
        })
    }

    fn magnifiers(&self, duration: i64, zoom: f64) -> impl Iterator<Item = Magnifier> + '_ {
        self.effect_windows(duration)
            .map(move |(s, start_ms, end_ms)| Magnifier {
                start_ms,
                end_ms,
                center: (self.source != FocusSource::Pointer).then_some(s.target),
                zoom,
                radius: 112.0,
            })
    }

    fn spotlights(&self, duration: i64) -> impl Iterator<Item = Spotlight> + '_ {
        self.effect_windows(duration)
            .map(|(s, start_ms, end_ms)| Spotlight {
                start_ms,
                end_ms,
                rect: s.focus,
                shape: SpotlightShape::RoundedRect,
                follow_cursor: false,
                dim: 0.34,
                blur: 0.0,
                feather: 56.0,
                vignette: 0.16,
            })
    }
}

fn targets(
    events: &[MappedPointerEvent],
    highlights: &[Overlay],
    masks: &[Redaction],
    crop: Crop,
    duration: i64,
) -> (Vec<Target>, FocusSource) {
    let masked = |point: Point, time: f64| {
        masks.iter().any(|mask| {
            let r = mask.rect;
            (mask.start_ms as f64..mask.end_ms as f64).contains(&time)
                && (r.x..r.x + r.width).contains(&point.x)
                && (r.y..r.y + r.height).contains(&point.y)
        })
    };
    let mut targets = Vec::new();
    for event in events {
        let at = (event.at_ms().round() as i64).clamp(0, duration);
        let target = match event {
            MappedPointerEvent::Click { position, .. }
            | MappedPointerEvent::DoubleClick { position, .. } => {
                if masked(*position, event.at_ms()) {
                    continue;
                }
                Target::new(at, at, *position, *position, crop)
            }
            MappedPointerEvent::Drag {
                from, to, press_ms, ..
            } => {
                let press = press_ms.unwrap_or(event.at_ms() - 200.).max(0.);
                let start = (press.round() as i64).min(at);
                match (masked(*from, press), masked(*to, event.at_ms())) {
                    (true, true) => None,
                    (true, false) => Target::new(at, at, *to, *to, crop),
                    (false, true) => Target::new(start, start, *from, *from, crop),
                    (false, false) => Target::new(start, at, *from, *to, crop),
                }
            }
            MappedPointerEvent::Move { .. } | MappedPointerEvent::Scroll { .. } => None,
        };
        if let Some(t) = target {
            targets.push(t);
        }
    }
    if !targets.is_empty() {
        return (targets, FocusSource::Pointer);
    }
    // Authored rectangles can direct a recording without inventing pointer events.
    for h in highlights {
        let r = h.rect;
        if let Some(t) = Target::new(
            h.start_ms,
            h.end_ms,
            Point { x: r.x, y: r.y },
            Point {
                x: r.x + r.width,
                y: r.y + r.height,
            },
            crop,
        ) {
            targets.push(t);
        }
    }
    (targets, FocusSource::Highlights)
}

/// Correlate each pointer click with the visual change it causes shortly after.
/// A navigation trigger (tab, sidebar, toolbar button) typically produces a
/// non-local change; when one is found, frame the union of click and result at a
/// moderate zoom instead of zooming fully onto the tiny trigger. When no
/// correlated change is found, keep the original click target unchanged.
fn correlate_hybrid(clicks: Vec<Target>, changes: &[Target]) -> Vec<Target> {
    const POST_CLICK_MS: i64 = 600;
    const NEAR_MS: i64 = 200;
    // Largest side of a change, used as a proxy for how much area it covers.
    fn effective(c: &Target) -> f64 {
        (c.max.x - c.min.x).max(c.max.y - c.min.y)
    }
    let mut result = Vec::with_capacity(clicks.len());
    for click in clicks {
        let c = click.center();
        // Prefer the largest change in the post-click window that is both
        // spatially distinct and has real area (not a cursor speck).
        let caused = changes
            .iter()
            .filter(|ch| {
                ch.start >= click.start - NEAR_MS && ch.start <= click.start + POST_CLICK_MS
            })
            .filter(|ch| effective(ch) > 24.0)
            .max_by(|a, b| {
                let sa = effective(a) as u64 + a.end.saturating_sub(a.start) as u64 / 100;
                let sb = effective(b) as u64 + b.end.saturating_sub(b.start) as u64 / 100;
                sa.cmp(&sb)
            });
        if let Some(ch) = caused {
            let cc = ch.center();
            let distance = (cc.x - c.x).hypot(cc.y - c.y);
            let click_span = effective(&click).max(1.0);
            // Non-local if the change is well away from the trigger, or is a
            // substantially larger region around it.
            let non_local = distance > 1.5 * click_span || effective(ch) > 3.0 * click_span;
            if non_local {
                let mut merged = click;
                merged.merge(*ch);
                // Generous union aperture, capped to a moderate zoom so the
                // opened panel stays in frame alongside the trigger.
                result.push(merged.with_zoom_cap(1.40));
                continue;
            }
        }
        result.push(click);
    }
    result
}

fn cluster(targets: Vec<Target>, cfg: &AutoCameraConfig, approach: i64) -> Vec<Target> {
    let reset_gap = cfg.dwell_ms + cfg.return_ms + approach + 240;
    let mut groups: Vec<Target> = Vec::new();
    for t in targets {
        if let Some(prev) = groups.last_mut() {
            let gap = t.start - prev.end;
            let a = t.center();
            let b = prev.center();
            let distance = (a.x - b.x).hypot(a.y - b.y);
            // Very short gaps cannot support a useful pan. Widen the shot instead.
            if gap < 240
                || (gap <= cfg.cluster_ms && distance <= 2.2 * cfg.deadzone_px)
                // Avoid a small corrective pan when there is no time to reset.
                || (gap < reset_gap && distance <= cfg.deadzone_px)
            {
                prev.merge(t);
                continue;
            }
        }
        groups.push(t);
    }
    groups
}

pub(crate) fn plan_camera(
    events: &[MappedPointerEvent],
    highlights: &[Overlay],
    masks: &[Redaction],
    crop: Crop,
    story_duration_ms: f64,
    cfg: &AutoCameraConfig,
    response_ms: f64,
) -> CameraPlan {
    if !cfg.enabled || story_duration_ms <= 0.0 || crop.width == 0 || crop.height == 0 {
        return CameraPlan::default();
    }
    let duration = story_duration_ms.floor() as i64;
    let (targets, source) = targets(events, highlights, masks, crop, duration);
    frame_targets(targets, source, crop, duration, cfg, response_ms)
}

fn frame_targets(
    mut targets: Vec<Target>,
    source: FocusSource,
    crop: Crop,
    duration: i64,
    cfg: &AutoCameraConfig,
    response_ms: f64,
) -> CameraPlan {
    let mut plan = CameraPlan::default();
    let approach = response_ms.round().clamp(1.0, 5000.0) as i64;
    targets.sort_by_key(|t| t.start);
    let groups = cluster(targets, cfg, approach);
    let Some(first) = groups.first() else {
        return plan;
    };
    plan.source = source;
    let keys = &mut plan.keyframes;
    // An early click opens already framed rather than flashing from full frame.
    if first.start >= 150 {
        keys.push(Pose::HOME.at(0));
        if first.start > approach {
            keys.push(Pose::HOME.at(first.start - approach));
        }
    }
    for (index, group) in groups.iter().enumerate() {
        let pose = group.pose(crop, cfg.zoom.clamp(1.05, 6.0));
        let arrive = if index == 0 && group.start < 150 {
            0
        } else {
            group.start
        };
        keys.push(pose.at(arrive));
        let dwell = group.end.saturating_add(cfg.dwell_ms).min(duration);
        let back = dwell.saturating_add(cfg.return_ms);
        let next = groups.get(index + 1);
        // Budget the next approach before emitting this hold. Between nearby actions
        // retain magnification and pan directly without a return to full frame.
        let home_until = next.map(|n| n.start - approach);
        let reset = home_until.map_or(back <= duration, |until| until - back >= 240);
        let hold = match next {
            Some(n) if !reset => n.start - approach.min((n.start - group.end) * 2 / 3),
            None if !reset => duration,
            _ => dwell,
        };
        if hold > arrive {
            keys.push(pose.at(hold));
        }
        if reset {
            keys.push(Pose::HOME.at(back));
            if let Some(until) = home_until {
                keys.push(Pose::HOME.at(until));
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
            target: group.center(),
            focus: group.aperture(crop),
        });
    }
    plan
}

/// Plan a pointer-only track with the default camera response.
pub fn generate_auto_camera(
    pointer_events: &[MappedPointerEvent],
    crop: Crop,
    story_duration_ms: f64,
    cfg: &AutoCameraConfig,
) -> Vec<CompiledCameraKeyframe> {
    plan_camera(
        pointer_events,
        &[],
        &[],
        crop,
        story_duration_ms,
        cfg,
        DEFAULT_CAMERA_RESPONSE_MS,
    )
    .keyframes
}

/// Convert compiled normalized keyframes back into screenplay `Camera` points inside `crop`.
pub fn keyframes_to_screenplay_camera(
    keyframes: &[CompiledCameraKeyframe],
    crop: Crop,
) -> Vec<Camera> {
    keyframes
        .iter()
        .map(|k| {
            Camera::flat(
                k.at_ms,
                Point {
                    x: crop.x as f64 + k.center_norm[0] * crop.width as f64,
                    y: crop.y as f64 + k.center_norm[1] * crop.height as f64,
                },
                k.zoom,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_pans_share_one_effect_boundary_and_nearby_repeats_hold() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1000,
            height: 600,
        };
        let click = |at, x| {
            let p = Point { x, y: 200. };
            Target::new(at, at, p, p, crop).unwrap()
        };
        let plan = frame_targets(
            vec![click(500, 100.), click(750, 800.), click(2350, 810.)],
            FocusSource::Pointer,
            crop,
            5000,
            &AutoCameraConfig::default(),
            500.,
        );
        let spots: Vec<_> = plan.spotlights(5000).collect();
        assert_eq!(spots.len(), 2);
        assert_eq!(spots[0].end_ms, spots[1].start_ms);
        assert!((501..750).contains(&spots[0].end_ms));
        assert!(spots[1].end_ms > 2350);
        let lenses: Vec<_> = plan.magnifiers(5000, 2.).collect();
        assert_eq!(lenses[0].end_ms, lenses[1].start_ms);
    }

    #[test]
    fn last_shot_reports_the_end_of_the_edit_if_the_return_wont_fit() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 640,
            height: 360,
        };
        let p = Point { x: 200., y: 120. };
        let plan = frame_targets(
            vec![Target::new(1500, 1500, p, p, crop).unwrap()],
            FocusSource::Pointer,
            crop,
            3000,
            &AutoCameraConfig::default(),
            500.,
        );
        assert_eq!(plan.shots[0].hold_until_ms, 3000);
        assert_eq!(plan.keyframes.last().unwrap().at_ms, 3000);
        assert!(plan.keyframes.last().unwrap().zoom > 1.);
    }

    #[test]
    fn edge_and_corner_clicks_are_capped_while_center_clicks_zoom_fully() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1440,
            height: 860,
        };
        let shot_zoom = |x, y| {
            let p = Point { x, y };
            frame_targets(
                vec![Target::new(1200, 1200, p, p, crop).unwrap()],
                FocusSource::Pointer,
                crop,
                4000,
                &AutoCameraConfig {
                    zoom: 1.65,
                    ..Default::default()
                },
                500.,
            )
            .shots[0]
                .zoom
        };
        // Corner click (from the report: 1415, 823) must not push to 1.65x.
        assert!(shot_zoom(1415., 823.) <= EDGE_ZOOM_CAP + 1e-9);
        assert!(shot_zoom(20., 23.) <= EDGE_ZOOM_CAP + 1e-9);
        // A centered click keeps the configured magnification.
        assert!((shot_zoom(720., 430.) - 1.65).abs() < 1e-9);
    }

    #[test]
    fn hybrid_links_a_navigation_click_to_the_panel_it_opens() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1440,
            height: 860,
        };
        // A tab click near the top followed by a large change in the detail pane.
        let click = Target::new(
            1200,
            1200,
            Point { x: 659., y: 23. },
            Point { x: 659., y: 23. },
            crop,
        )
        .unwrap();
        let opened = Target::new(
            1300,
            1300,
            Point { x: 900., y: 200. },
            Point { x: 1350., y: 760. },
            crop,
        )
        .unwrap();
        let result = correlate_hybrid(vec![click], &[opened]);
        assert_eq!(result.len(), 1);
        // The framing now covers both the trigger and the opened panel.
        assert!(result[0].max.x >= 1350.);
        assert!(result[0].max.y >= 760.);
        assert_eq!(result[0].zoom_cap, Some(1.40));

        // No correlated change: the click target is preserved unchanged.
        let alone = correlate_hybrid(vec![click], &[]);
        assert_eq!(alone[0].zoom_cap, None);
        assert_eq!(alone[0].min, click.min);
    }
}

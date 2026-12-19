//! Plan editable recording shots in story time, before cover-frame insertion.
mod emphasis;
mod idle;
mod track;
mod visual;
mod wheel;
mod workflow;
pub use wheel::{WheelDecision, WheelEffect};

use crate::model::{CompiledCameraKeyframe, MappedPointerEvent};
use crate::scaling::Crop;
use crate::screenplay::{
    AutoCameraConfig, Camera, Magnifier, Overlay, Point, Rect, Redaction,
    DEFAULT_CAMERA_RESPONSE_MS,
};
use serde::Serialize;

pub(crate) use emphasis::default_limit as default_spotlight_limit;
pub use emphasis::SpotlightDecision;
pub use idle::detect_idle_clips;
pub use workflow::{direct_recording, DirectorOptions, DirectorReport};

/// How pointer focus is chosen. `Hybrid` correlates a click with the visual
/// change it causes so a navigation trigger frames the panel it opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum FocusMode {
    Pointer,
    #[default]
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
/// A change this wide or tall needs the surrounding panel for context.
const PANEL_SPAN: f64 = 0.35;

#[derive(Debug, Clone, Copy)]
struct ResultRegion {
    center: Point,
    observed_ms: i64,
}

/// Require a sustained run of distinct, visible samples. A long hold, an
/// endpoint-only drag and a burst of queued events carry no such evidence.
#[derive(Default)]
struct ContinuousStroke {
    previous: Option<(f64, Point)>,
    start: f64,
    count: usize,
    sustained: bool,
}

impl ContinuousStroke {
    fn observe(&mut self, at: f64, point: Point) {
        if let Some((last, prev)) = self.previous {
            if at <= last || (point.x - prev.x).hypot(point.y - prev.y) < 1.0 {
                return;
            }
            if at - last > 100.0 {
                self.count = 0;
            }
        }
        if self.count == 0 {
            self.start = at;
        }
        self.previous = Some((at, point));
        self.count += 1;
        self.sustained |= self.count >= 9 && at - self.start >= 600.0;
    }
}

/// Bounds in source pixels. A click starts with zero area, a drag spans both endpoints.
#[derive(Debug, Clone, Copy)]
struct Target {
    start: i64,
    end: i64,
    min: Point,
    max: Point,
    result: Option<ResultRegion>,
    split: bool,
    panel: bool,
    overview: bool,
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
                overview: false,
                result: None,
                split: false,
                panel: false,
            })
    }

    /// True for a zero-area pointer click (as opposed to a drag or highlight).
    fn is_point(&self) -> bool {
        (self.max.x - self.min.x) < 1.0 && (self.max.y - self.min.y) < 1.0
    }

    fn center(&self) -> Point {
        Point {
            x: (self.min.x + self.max.x) * 0.5,
            y: (self.min.y + self.max.y) * 0.5,
        }
    }

    fn merge(&mut self, other: Self) {
        // Multiple actions no longer have a single unambiguous subject.
        self.result = None;
        self.split |= other.split;
        self.panel |= other.panel;
        self.end = self.end.max(other.end);
        self.min.x = self.min.x.min(other.min.x);
        self.min.y = self.min.y.min(other.min.y);
        self.max.x = self.max.x.max(other.max.x);
        self.max.y = self.max.y.max(other.max.y);
        self.overview |= other.overview;
    }

    /// Reserve context around the entire gesture, including both ends of a slider.
    fn pose(&self, crop: Crop, max_zoom: f64) -> Pose {
        if self.overview {
            return Pose::HOME;
        }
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
        let mut limit = max_zoom
            .min(0.78 * w / (self.max.x - self.min.x).max(f64::MIN_POSITIVE))
            .min(0.78 * h / (self.max.y - self.min.y).max(f64::MIN_POSITIVE));
        // A rapid handoff needs space for the labels around both pointer tips.
        // Use the padded composition even when no spotlight will be rendered.
        if self.panel {
            // A measured pane already includes its content. Padding it like
            // two isolated clicks would unnecessarily force an overview.
            limit = limit.min(1.40);
        } else if self.split {
            let context = self.aperture(crop);
            limit = limit
                .min(1.40)
                .min(0.78 * w / context.width)
                .min(0.78 * h / context.height);
        }
        let zoom = if near_edge {
            limit.min(EDGE_ZOOM_CAP)
        } else {
            limit
        }
        .max(1.0);
        let half = 0.5 / zoom;
        // Aim at the result, retaining the trigger and a margin on both sides.
        // The legal crop boundary wins when the action touches an edge.
        let aim = self.result.map_or(center, |r| r.center);
        let axis = |goal: f64, lo: f64, hi: f64, origin: u32, size: f64| {
            let norm = |v: f64| (v - origin as f64) / size;
            let margin = 0.80 * half;
            let center = norm(goal)
                .max(norm(hi) - margin)
                .min(norm(lo) + margin)
                .clamp(half, 1.0 - half);
            // Keep an adjacent panel title or border intact when only a
            // narrow strip of the workspace would otherwise be cropped.
            if self.panel && (center - half).min(1. - half - center) <= 0.025 {
                if center < 0.5 {
                    half
                } else {
                    1. - half
                }
            } else {
                center
            }
        };
        Pose {
            center: [
                axis(aim.x, self.min.x, self.max.x, crop.x, w),
                axis(aim.y, self.min.y, self.max.y, crop.y, h),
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

    /// Anchor to the previous hold to prevent incremental drift. Switching
    /// tabs in one pane should not cause a small zoom on every layout change.
    fn stabilize(
        &self,
        proposed: Pose,
        previous: &Self,
        last: &CompiledCameraKeyframe,
        crop: Crop,
    ) -> Pose {
        let same_panel = self.panel
            && previous.panel
            && self.result.zip(previous.result).is_some_and(|(a, b)| {
                (a.center.x - b.center.x).abs() < 0.10 * crop.width as f64
                    && (a.center.y - b.center.y).abs() < 0.10 * crop.height as f64
            });
        if last.zoom != proposed.zoom && !(same_panel && last.zoom < proposed.zoom) {
            return proposed;
        }

        let fits = |min: f64, max: f64, origin: u32, size: u32, center: f64| {
            let half = 0.5 / last.zoom;
            let margin = (if same_panel { 0.04 } else { 0.20 }) / last.zoom;
            let lo = center - half;
            let hi = center + half;
            // At a pinned crop edge there is no more context to reveal.
            let left = if same_panel && lo <= 1e-9 {
                0.
            } else {
                lo + margin
            };
            let right = if same_panel && hi >= 1. - 1e-9 {
                1.
            } else {
                hi - margin
            };
            min >= origin as f64 + left * size as f64 && max <= origin as f64 + right * size as f64
        };
        if fits(
            self.min.x,
            self.max.x,
            crop.x,
            crop.width,
            last.center_norm[0],
        ) && fits(
            self.min.y,
            self.max.y,
            crop.y,
            crop.height,
            last.center_norm[1],
        ) {
            Pose {
                center: last.center_norm,
                zoom: last.zoom,
            }
        } else {
            proposed
        }
    }

    fn separated_from(&self, other: &Self, crop: Crop) -> bool {
        let a = self.center();
        let b = other.center();
        (a.x - b.x).abs() > crop.width as f64 * 0.25
            || (a.y - b.y).abs() > crop.height as f64 * 0.25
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_ms: Option<i64>,
    pub framing: Framing,
    pub spotlight: SpotlightDecision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spotlight_window_ms: Option<[i64; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Framing {
    Action,
    LocalResult,
    Panel,
    SplitView,
    Overview,
    Track,
    Highlight,
    VisualChange,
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
    // Adjacent magnifiers share a half-open boundary during a short pan.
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
                center: (!matches!(self.source, FocusSource::Pointer) || s.result_ms.is_some())
                    .then_some(s.target),
                zoom,
                radius: 112.0,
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
            MappedPointerEvent::Click { position, .. } => {
                if masked(*position, event.at_ms()) {
                    continue;
                }
                Target::new(at, at, *position, *position, crop)
            }
            MappedPointerEvent::DoubleClick {
                position,
                second_at_ms,
                second_position,
                ..
            } => {
                if !masked(*second_position, *second_at_ms) {
                    let second = (second_at_ms.round() as i64).min(duration);
                    Target::new(second, second, *second_position, *second_position, crop).or_else(|| {
                        (!masked(*position, event.at_ms())).then(|| Target::new(at, at, *position, *position, crop)).flatten()
                    })
                } else if !masked(*position, event.at_ms()) {
                    Target::new(at, at, *position, *position, crop)
                } else {
                    None
                }
            }
            MappedPointerEvent::Hold {
                position,
                release_ms,
                button,
                ..
            } => {
                if masked(*position, event.at_ms()) {
                    continue;
                }
                Target::new(
                    at,
                    (release_ms.round() as i64).min(duration),
                    *position,
                    *position,
                    crop,
                )
                .map(|mut target| {
                    target.overview = *button != crate::screenplay::Button::Left;
                    target
                })
            }
            MappedPointerEvent::Drag {
                from,
                to,
                press_ms,
                button,
                ..
            } => {
                let press = press_ms.unwrap_or(event.at_ms() - 200.).max(0.);
                let start = (press.round() as i64).min(at);
                let mut bounds = match (masked(*from, press), masked(*to, event.at_ms())) {
                    (true, true) => None,
                    (true, false) => Target::new(at, at, *to, *to, crop),
                    (false, true) => Target::new(start, start, *from, *from, crop),
                    (false, false) => Target::new(start, at, *from, *to, crop),
                };
                if bounds.is_none() {
                    for sample in events.iter().filter_map(|e| match e {
                        MappedPointerEvent::Move { at_ms, position, .. } if *at_ms >= press && *at_ms < event.at_ms() && !masked(*position, *at_ms) => Some(*position),
                        _ => None,
                    }) {
                        bounds = Target::new(start, at, sample, sample, crop);
                        if bounds.is_some() { break; }
                    }
                }
                if let Some(target) = &mut bounds {
                    // A bent stroke may reach well beyond both endpoints.
                    let mut stroke = ContinuousStroke::default();
                    let first = events.partition_point(|e| e.at_ms() <= press);
                    for sample in events[first..]
                        .iter()
                        .take_while(|e| e.at_ms() < event.at_ms())
                    {
                        if let MappedPointerEvent::Move {
                            at_ms, position, ..
                        } = sample
                        {
                            if !masked(*position, *at_ms) {
                                if let Some(knot) =
                                    Target::new(start, at, *position, *position, crop)
                                {
                                    stroke.observe(*at_ms, *position);
                                    target.merge(knot);
                                }
                            }
                        }
                    }
                    // A pan handle or sculpt brush can use the left button. Keep
                    // context while the application is already moving continuously.
                    target.overview =
                        *button != crate::screenplay::Button::Left || stroke.sustained;
                }
                bounds
            }
            MappedPointerEvent::Scroll {
                position,
                delta_x,
                delta_y,
                ..
            } if (*delta_x != 0 || *delta_y != 0) && !masked(*position, event.at_ms()) => {
                Target::new(at, at, *position, *position, crop).map(|mut t| {
                    t.overview = true;
                    t
                })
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

/// Frame the response and keep its trigger visible. Distant panes must both
/// remain readable, even if the result is small enough for a tight crop.
fn frame_response(click: Target, change: Target, crop: Crop) -> Target {
    let mut framed = click;
    framed.merge(change);
    framed.end = click.end;
    framed.split = click.separated_from(&change, crop);
    framed.panel = (change.max.x - change.min.x) >= PANEL_SPAN * crop.width as f64
        || (change.max.y - change.min.y) >= PANEL_SPAN * crop.height as f64;
    framed.result = Some(ResultRegion {
        center: change.center(),
        observed_ms: change.start,
    });
    framed
}

fn cluster(targets: Vec<Target>, cfg: &AutoCameraConfig, approach: i64, crop: Crop) -> Vec<Target> {
    let reset_gap = cfg.dwell_ms + cfg.return_ms + approach + 240;
    // A pixel threshold chosen on a desktop must not swallow an entire
    // smaller recording. Scale the tolerance down for thumbnails.
    let deadzone = cfg
        .deadzone_px
        .min(0.15 * crop.width.min(crop.height) as f64);
    let mut groups: Vec<Target> = Vec::new();
    for t in targets {
        if let Some(prev) = groups.last_mut() {
            let gap = t.start - prev.end;
            let a = t.center();
            let b = prev.center();
            let distance = (a.x - b.x).hypot(a.y - b.y);
            // Very short gaps cannot support a useful pan. Widen the shot instead.
            if gap < approach.clamp(240, 550)
                || (gap <= cfg.cluster_ms && distance <= 2.2 * deadzone)
                // Avoid a small corrective pan when there is no time to reset.
                || (gap < reset_gap && distance <= deadzone)
            {
                prev.split |= prev.separated_from(&t, crop);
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
    let groups = cluster(targets, cfg, approach, crop);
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
        let mut pose = group.pose(crop, cfg.zoom.clamp(1.05, 6.0));
        if let (Some(previous), Some(last)) =
            (groups[..index].last(), keys.last().filter(|k| k.zoom > 1.))
        {
            pose = group.stabilize(pose, previous, last, crop);
        }
        let arrive = if index == 0 && group.start < 150 {
            0
        } else {
            group.start
        };
        keys.push(pose.at(arrive));
        let settled = group
            .result
            .map_or(group.end, |r| r.observed_ms.max(group.end));
        let dwell = settled.saturating_add(cfg.dwell_ms).min(duration);
        let back = dwell.saturating_add(cfg.return_ms);
        let next = groups.get(index + 1);
        // Budget the next approach before emitting this hold. Between nearby actions
        // retain magnification and pan directly without a return to full frame.
        let home_until = next.map(|n| n.start - approach);
        let reset = home_until.map_or(back <= duration, |until| until - back >= 240);
        let hold = match next {
            Some(n) if !reset => n.start - approach.min((n.start - settled) * 2 / 3),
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
            target: group.result.map_or_else(|| group.center(), |r| r.center),
            focus: group.aperture(crop),
            result_ms: group.result.map(|r| r.observed_ms),
            framing: match (source, group.result) {
                (_, _) if pose.zoom == 1.0 => Framing::Overview,
                (_, _) if group.split => Framing::SplitView,
                (_, _) if group.panel => Framing::Panel,
                (_, Some(_)) => Framing::LocalResult,
                (FocusSource::Track, _) => Framing::Track,
                (FocusSource::Highlights, _) => Framing::Highlight,
                (FocusSource::VisualChange, _) => Framing::VisualChange,
                _ => Framing::Action,
            },
            spotlight: SpotlightDecision::Off,
            spotlight_window_ms: None,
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
    fn fast_pans_share_one_lens_boundary_and_nearby_repeats_hold() {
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
            vec![click(500, 100.), click(900, 800.), click(2350, 810.)],
            FocusSource::Pointer,
            crop,
            5000,
            &AutoCameraConfig::default(),
            350.,
        );
        let lenses: Vec<_> = plan.magnifiers(5000, 2.).collect();
        assert_eq!(lenses.len(), 2);
        assert!((501..1000).contains(&lenses[0].end_ms));
        assert!(lenses[1].end_ms > 2350);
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
        let result = frame_response(click, opened, crop);
        assert!(result.max.x >= 1350.);
        assert!(result.max.y >= 760.);
        assert_eq!(result.pose(crop, 1.65).zoom, 1.0);
        assert!(result.split);
    }

    #[test]
    fn switching_between_preview_tabs_holds_the_wider_view_without_dimming() {
        let crop = Crop {
            x: 0,
            y: 82,
            width: 1364,
            height: 818,
        };
        let response = |at, point: Point, min, max| {
            let trigger = Target::new(at, at, point, point, crop).unwrap();
            let area = Target::new(at + 450, at + 450, min, max, crop).unwrap();
            frame_response(trigger, area, crop)
        };
        let compare = response(
            850,
            Point { x: 712., y: 357. },
            Point { x: 1023., y: 173. },
            Point { x: 1350., y: 703. },
        );
        let tree = response(
            3190,
            Point { x: 1071., y: 147. },
            Point { x: 1009., y: 173. },
            Point { x: 1350., y: 642. },
        );
        let mut plan = frame_targets(
            vec![compare, tree],
            FocusSource::Hybrid,
            crop,
            5500,
            &AutoCameraConfig::default(),
            520.,
        );
        assert_eq!(plan.shots.len(), 2);
        let first = &plan.shots[0];
        assert_eq!(first.center, plan.shots[1].center);
        assert_eq!(first.zoom, plan.shots[1].zoom);
        assert!(first.center.x + 682. / first.zoom >= 1350.);
        assert!(first.center.x - 682. / first.zoom <= 712.);
        assert!(first.center.y - 409. / first.zoom <= 147.);
        assert!(emphasis::select(
            &mut plan.shots,
            crop,
            &crate::screenplay::Edit::default(),
            2
        )
        .is_empty());
    }

    #[test]
    fn rapid_handoff_keeps_the_labels_around_both_clicks_inside_the_crop() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 640,
            height: 360,
        };
        let click = |at, x| {
            let p = Point { x, y: 184. };
            Target::new(at, at, p, p, crop).unwrap()
        };
        let plan = frame_targets(
            vec![click(750, 117.), click(1010, 408.)],
            FocusSource::Pointer,
            crop,
            5000,
            &AutoCameraConfig::default(),
            500.,
        );
        let shot = &plan.shots[0];
        assert_eq!(shot.framing, Framing::SplitView);
        assert!(shot.center.x - 320. / shot.zoom <= 35.);
        assert!(shot.center.x + 320. / shot.zoom >= 470.);
    }
}

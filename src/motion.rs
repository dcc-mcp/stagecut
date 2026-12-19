use serde::Serialize;

use crate::model::{CompiledCameraKeyframe, CompiledStory, MappedPointerEvent};
use crate::screenplay::Button;

const SHORT_MOVE_THRESHOLD_PX: f64 = 320.0;

#[derive(Debug, Clone, Copy)]
pub struct CameraState {
    pub center_norm: [f64; 2],
    pub zoom: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct CursorSample {
    pub position: [f64; 2],
    pub rotation: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MotionPoint {
    pub at_ms: i64,
    pub position: [f64; 2],
    pub rotation: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct ClickRipple {
    pub position: [f64; 2],
    pub progress: f64,
    pub button: Button,
    pub secondary: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct DragSegment {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub button: Button,
}

#[derive(Debug, Clone)]
struct Waypoint {
    at_ms: f64,
    pos: [f64; 2],
    is_click: bool,
    pressed: Option<usize>,
}

#[derive(Debug, Clone)]
struct PressSpan {
    start: f64,
    end: f64,
    origin: [f64; 2],
    button: Button,
    drag: bool,
    trail: Option<Vec<usize>>,
}

const MAX_TRAIL_POINTS: usize = 256;

impl PressSpan {
    fn prepare_trail(&mut self, points: &[Waypoint]) {
        if !self.drag {
            return;
        }
        let first = points.partition_point(|k| k.at_ms <= self.start);
        let end = points.partition_point(|k| k.at_ms < self.end);
        if end.saturating_sub(first) > MAX_TRAIL_POINTS {
            self.trail = Some(simplify_trail(points, first, end - 1));
        }
    }
}

// Simplify only the rendered stroke, once. Split the worst chord first so
// tight bends survive even when a straight section has thousands of samples.
fn simplify_trail(points: &[Waypoint], first: usize, last: usize) -> Vec<usize> {
    let mut splits = std::collections::BinaryHeap::new();
    let enqueue = |splits: &mut std::collections::BinaryHeap<_>, a: usize, b: usize| {
        let [x, y] = points[a].pos;
        let dx = points[b].pos[0] - x;
        let dy = points[b].pos[1] - y;
        let length_sq = dx * dx + dy * dy;
        let mut best = 0.0_f64;
        let mut pivot = a;
        for (i, p) in points[a + 1..b].iter().enumerate() {
            let u = p.pos[0] - x;
            let v = p.pos[1] - y;
            // Clamp to the segment to retain reversals and closed loops.
            let t = if length_sq > 0. {
                ((u * dx + v * dy) / length_sq).clamp(0., 1.)
            } else {
                0.
            };
            let error = (u - t * dx).powi(2) + (v - t * dy).powi(2);
            if error > best {
                best = error;
                pivot = a + 1 + i;
            }
        }
        if best > 1e-12 {
            // Nonnegative floats sort by bits. Indices break ties deterministically.
            splits.push((best.to_bits(), pivot, a, b));
        }
    };
    let mut kept = vec![first, last];
    enqueue(&mut splits, first, last);
    while kept.len() < MAX_TRAIL_POINTS {
        let Some((_, pivot, a, b)) = splits.pop() else {
            break;
        };
        kept.push(pivot);
        enqueue(&mut splits, a, pivot);
        enqueue(&mut splits, pivot, b);
    }
    kept.sort_unstable();
    kept
}

#[derive(Debug, Clone, Copy)]
struct Tap {
    at_ms: f64,
    position: [f64; 2],
    button: Button,
    paired: bool,
    secondary: bool,
}

#[derive(Debug, Clone)]
enum SegmentMotion {
    /// Linear travel between adjacent recorded samples of a held gesture.
    Drag,
    /// A bounded arc between sparse targets with zero end velocity.
    Travel {
        bow: [f64; 2],
        tilt: f64,
        travel_ms: f64,
    },
    /// Endpoint derivatives of a monotone Hermite segment in recording pixels.
    Continuous { start: [f64; 2], end: [f64; 2] },
}

#[derive(Debug, Clone)]
pub struct CursorTrack {
    waypoints: Vec<Waypoint>,
    segments: Vec<SegmentMotion>,
    taps: Vec<Tap>,
    presses: Vec<PressSpan>,
    reduced_motion: bool,
    idle_ms: Option<u32>,
}

impl CursorTrack {
    pub fn build(story: &CompiledStory) -> Self {
        let mut knots = Vec::new();
        let mut presses = Vec::new();
        let mut taps = Vec::new();
        let mut previous_time: f64 = 0.;
        for ev in &story.pointer_events {
            let time = ev.at_ms();
            let p = ev.position();
            let pos = [p.x, p.y];
            match ev {
                MappedPointerEvent::Move { .. } | MappedPointerEvent::Scroll { .. } => {}
                MappedPointerEvent::Click { button, .. } => {
                    taps.push(Tap {
                        at_ms: time,
                        position: pos,
                        button: *button,
                        paired: false,
                        secondary: false,
                    });
                }
                MappedPointerEvent::DoubleClick {
                    button,
                    second_at_ms,
                    second_position,
                    ..
                } => {
                    taps.push(Tap {
                        at_ms: time,
                        position: pos,
                        button: *button,
                        paired: true,
                        secondary: false,
                    });
                    taps.push(Tap {
                        at_ms: *second_at_ms,
                        position: [second_position.x, second_position.y],
                        button: *button,
                        paired: true,
                        secondary: true,
                    });
                }
                MappedPointerEvent::Hold {
                    button, release_ms, ..
                } => {
                    presses.push(PressSpan {
                        start: time,
                        end: *release_ms,
                        origin: pos,
                        button: *button,
                        drag: false,
                        trail: None,
                    });
                }
                MappedPointerEvent::Drag {
                    from,
                    button,
                    press_ms,
                    ..
                } => {
                    let start = press_ms
                        .unwrap_or_else(|| (time - 200.).max(previous_time))
                        .min(time);
                    let origin = [from.x, from.y];
                    presses.push(PressSpan {
                        start,
                        end: time,
                        origin,
                        button: *button,
                        drag: true,
                        trail: None,
                    });
                    knots.push(Waypoint {
                        at_ms: start,
                        pos: origin,
                        is_click: false,
                        pressed: None,
                    });
                }
            }
            previous_time = time;
            let is_click = matches!(
                ev,
                MappedPointerEvent::Click { .. } | MappedPointerEvent::DoubleClick { .. }
            );
            knots.push(Waypoint {
                at_ms: time,
                pos,
                is_click,
                pressed: None,
            });
        }
        taps.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        knots.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        presses.sort_by(|a, b| a.start.total_cmp(&b.start));
        // Index the held intervals once. All recorded moves, including pauses
        // and reversals, keep their own time and never get a synthetic approach.
        for (idx, press) in presses.iter().enumerate() {
            let first = knots.partition_point(|k| k.at_ms < press.start);
            for k in knots[first..]
                .iter_mut()
                .take_while(|k| k.at_ms < press.end)
            {
                k.pressed = Some(idx);
            }
        }
        let mut waypoints: Vec<Waypoint> = Vec::with_capacity(knots.len());
        for knot in knots {
            if waypoints
                .last()
                .is_some_and(|w| w.at_ms == knot.at_ms && w.pos == knot.pos)
            {
                waypoints.last_mut().unwrap().is_click |= knot.is_click;
                continue;
            }
            if (knot.is_click || story.cursor_idle_ms.is_some())
                && !story.reduced_motion
                && waypoints.last().is_none_or(|w| w.pressed.is_none())
            {
                insert_approach_waypoint(&mut waypoints, knot.at_ms, knot.pos);
            }
            waypoints.push(knot);
        }

        let mut segments = Vec::new();
        if !story.reduced_motion && waypoints.len() >= 2 {
            for i in 0..waypoints.len() - 1 {
                let w0 = &waypoints[i];
                let w1 = &waypoints[i + 1];
                let dist = hypot(w1.pos[0] - w0.pos[0], w1.pos[1] - w0.pos[1]);
                let dt_ms = w1.at_ms - w0.at_ms;
                if w0.pressed.is_some() {
                    segments.push(SegmentMotion::Drag);
                } else if !w0.is_click
                    && !w1.is_click
                    && dt_ms > 0.0
                    && dt_ms <= 110.0
                    && (0.5..=SHORT_MOVE_THRESHOLD_PX).contains(&dist)
                {
                    segments.push(continuous_segment(&waypoints, i));
                } else {
                    segments.push(travel_segment(w0.pos, w1.pos, story.crop));
                }
            }
        }

        if !story.reduced_motion {
            for press in &mut presses {
                press.prepare_trail(&waypoints);
            }
        }
        Self {
            waypoints,
            segments,
            taps,
            presses,
            reduced_motion: story.reduced_motion,
            idle_ms: story.cursor_idle_ms,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.waypoints.is_empty()
    }

    /// Visibility affects only the pointer sprite. Follow-cursor spotlights and
    /// gesture timing still have access to the complete position track.
    pub fn opacity_at(&self, at_ms: f64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        let Some(delay) = self.idle_ms else {
            return 1.0;
        };
        let index = self.waypoints.partition_point(|w| w.at_ms <= at_ms);
        let next = self.waypoints.get(index);
        let fade_in = next.map_or(0.0, |w| smootherstep(1.0 - (w.at_ms - at_ms) / 120.0));
        if index == 0 {
            return if self.reduced_motion { 0.0 } else { fade_in };
        }
        let last = &self.waypoints[index - 1];
        if last.pressed.is_some() {
            return 1.0;
        }
        let idle = at_ms - last.at_ms - f64::from(delay);
        if self.reduced_motion {
            return if idle <= 0.0 { 1.0 } else { 0.0 };
        }
        if next.is_some_and(|w| w.pos != last.pos) {
            return 1.0;
        }
        (1.0 - smootherstep(idle / 180.0)).max(fade_in)
    }

    pub fn sample_at(&self, at_ms: f64) -> Option<CursorSample> {
        if self.waypoints.is_empty() {
            return None;
        }
        let next = self.waypoints.partition_point(|wp| wp.at_ms <= at_ms);
        if self.reduced_motion || next == 0 || next == self.waypoints.len() {
            let chosen = &self.waypoints[next.saturating_sub(1)];
            return Some(CursorSample {
                position: chosen.pos,
                rotation: 0.0,
            });
        }

        let i = next - 1;
        let w0 = &self.waypoints[i];
        let w1 = &self.waypoints[next];
        let duration = w1.at_ms - w0.at_ms;
        let elapsed = at_ms - w0.at_ms;
        match &self.segments[i] {
            SegmentMotion::Drag => {
                let t = elapsed / duration;
                Some(CursorSample {
                    position: std::array::from_fn(|k| w0.pos[k] + t * (w1.pos[k] - w0.pos[k])),
                    rotation: 0.0,
                })
            }
            SegmentMotion::Continuous { start, end } => {
                let t = elapsed / duration;
                let u = 1. - t;
                Some(CursorSample {
                    position: std::array::from_fn(|k| {
                        w0.pos[k]
                            + t * t * (3. - 2. * t) * (w1.pos[k] - w0.pos[k])
                            + t * u * (u * start[k] - t * end[k])
                    }),
                    rotation: 0.,
                })
            }
            SegmentMotion::Travel {
                bow,
                tilt,
                travel_ms,
            } => {
                let t = 1. - (duration - elapsed) / duration.min(*travel_ms);
                let u = smootherstep(t);
                let arc = 4. * u * (1. - u);
                Some(CursorSample {
                    position: std::array::from_fn(|k| {
                        w0.pos[k] + u * (w1.pos[k] - w0.pos[k]) + arc * bow[k]
                    }),
                    rotation: arc * tilt,
                })
            }
        }
    }

    pub(crate) fn near_click(&self, at_ms: f64) -> bool {
        let i = self.taps.partition_point(|t| t.at_ms < at_ms - 460.);
        self.taps.get(i).is_some_and(|t| t.at_ms <= at_ms + 160.)
    }

    /// Estimate cursor velocity in recording pixels per second at `at_ms`.
    pub(crate) fn velocity_at(&self, at_ms: f64) -> [f64; 2] {
        let dt_ms = 16.0;
        let a = self.sample_at((at_ms - dt_ms).max(0.0));
        let b = self.sample_at(at_ms + dt_ms);
        match (a, b) {
            (Some(sa), Some(sb)) => {
                let scale = 1000.0 / (2.0 * dt_ms);
                [
                    (sb.position[0] - sa.position[0]) * scale,
                    (sb.position[1] - sa.position[1]) * scale,
                ]
            }
            _ => [0.0, 0.0],
        }
    }

    /// Compute click bounce / drag press scale multiplier at `at_ms`.
    pub fn click_scale_at(&self, at_ms: f64) -> f64 {
        if self.reduced_motion {
            return 1.0;
        }
        if self.pressed_at(at_ms).is_some() {
            return 0.86;
        }
        let end = self.taps.partition_point(|t| t.at_ms <= at_ms);
        if let Some(tap) = self.taps[..end].last() {
            let dt = at_ms - tap.at_ms;
            if tap.paired {
                let phase = dt / 65.;
                return 1.0 - 0.22 * smootherstep(phase.min(2. - phase).clamp(0., 1.));
            }
            if dt <= 91.0 {
                let s = smootherstep((dt / 91.0).clamp(0.0, 1.0));
                return 1.0 - 0.22 * s;
            } else if dt <= 182.0 {
                let s = smootherstep(((dt - 91.0) / 91.0).clamp(0.0, 1.0));
                return 0.78 + 0.30 * s;
            } else {
                let s = smootherstep(((dt - 182.0) / 78.0).clamp(0.0, 1.0));
                return 1.08 - 0.08 * s;
            }
        }
        1.0
    }

    /// Expanding visual ripple rings for clicks and double-clicks at `at_ms`.
    pub fn click_ripples_at(&self, at_ms: f64) -> Vec<ClickRipple> {
        const RIPPLE_MS: f64 = 420.0;
        if self.reduced_motion {
            return Vec::new();
        }
        let first = self.taps.partition_point(|t| t.at_ms <= at_ms - RIPPLE_MS);
        self.taps[first..]
            .iter()
            .take_while(|t| t.at_ms <= at_ms)
            .map(|tap| ClickRipple {
                position: tap.position,
                progress: (at_ms - tap.at_ms) / RIPPLE_MS,
                button: tap.button,
                secondary: tap.secondary,
            })
            .collect()
    }

    fn pressed_at(&self, at_ms: f64) -> Option<&PressSpan> {
        let next = self.waypoints.partition_point(|k| k.at_ms <= at_ms);
        let index = self.waypoints[..next].last()?.pressed?;
        self.presses.get(index)
    }

    pub fn active_drag_at(&self, at_ms: f64, current_pos: [f64; 2]) -> Option<DragSegment> {
        if self.reduced_motion {
            return None;
        }
        let press = self.presses.iter().find(|p| p.drag && p.start <= at_ms && at_ms < p.end)?;
        Some(DragSegment {
            from: press.origin,
            to: current_pos,
            button: press.button,
        })
    }

    pub(crate) fn held_button_at(&self, at_ms: f64) -> Option<Button> {
        self.pressed_at(at_ms).map(|p| p.button)
    }

    pub(crate) fn trail_at(&self, at_ms: f64) -> impl Iterator<Item = [f64; 2]> + '_ {
        let press = self
            .pressed_at(at_ms)
            .filter(|p| p.drag && !self.reduced_motion);
        let indices = press.and_then(|p| p.trail.as_deref());
        let start = press.map_or(at_ms, |p| p.start);
        let first = self.waypoints.partition_point(|k| k.at_ms <= start);
        let end = self.waypoints.partition_point(|k| k.at_ms < at_ms);
        let count = indices.map_or_else(
            || end.saturating_sub(first),
            |v| v.partition_point(|&i| i < end),
        );
        (0..count).map(move |i| self.waypoints[indices.map_or(first + i, |v| v[i])].pos)
    }
}

fn insert_approach_waypoint(waypoints: &mut Vec<Waypoint>, target_ms: f64, target_pos: [f64; 2]) {
    let Some(prev) = waypoints.last().cloned() else {
        return;
    };
    let dist = hypot(target_pos[0] - prev.pos[0], target_pos[1] - prev.pos[1]);
    let gap = target_ms - prev.at_ms;
    if dist < 0.5 || gap <= 0.0 {
        return;
    }
    let depart_ms = target_ms - travel_duration(dist);
    if depart_ms > prev.at_ms + 70.0 {
        waypoints.push(Waypoint {
            at_ms: depart_ms,
            pos: prev.pos,
            is_click: false,
            pressed: None,
        });
    }
}

/// Compute tangents using measured time deltas. The harmonic mean bounds each
/// slope, and direction changes or a pause force a zero tangent on that axis.
/// This avoids overshooting a small button when adjacent samples are uneven.
fn continuous_segment(knots: &[Waypoint], index: usize) -> SegmentMotion {
    let a = &knots[index];
    let b = &knots[index + 1];
    let duration = b.at_ms - a.at_ms;
    let tangent = |k: usize, center: &Waypoint, neighbor: Option<&Waypoint>| {
        let delta = b.pos[k] - a.pos[k];
        let Some(n) = neighbor.filter(|n| {
            !n.is_click
                && n.pressed.is_none()
                && (n.at_ms - center.at_ms).abs() <= 110.
                && n.at_ms != center.at_ms
        }) else {
            return delta;
        };
        let adjacent = (n.pos[k] - center.pos[k]) * duration / (n.at_ms - center.at_ms);
        if adjacent * delta <= 0. {
            0.
        } else {
            let small = delta.abs().min(adjacent.abs());
            let ratio = small / delta.abs().max(adjacent.abs());
            2. * small / (1. + ratio) * delta.signum()
        }
    };
    SegmentMotion::Continuous {
        start: std::array::from_fn(|k| tangent(k, a, knots[..index].last())),
        end: std::array::from_fn(|k| tangent(k, b, knots.get(index + 2))),
    }
}

fn travel_duration(distance: f64) -> f64 {
    (120.0 + distance * 1.15).clamp(120.0, 540.0)
}

/// Sparse click receipts have no measured trajectory. Use a small perpendicular
/// bow toward available space. Keeping the quadratic control point in the crop
/// bounds the entire curve, and projection along the travel direction is monotone.
fn travel_segment(start: [f64; 2], end: [f64; 2], crop: crate::scaling::Crop) -> SegmentMotion {
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let distance = dx.hypot(dy);
    let travel_ms = travel_duration(distance);
    if distance <= SHORT_MOVE_THRESHOLD_PX {
        return SegmentMotion::Travel {
            bow: [0.; 2],
            tilt: 0.,
            travel_ms,
        };
    }
    let middle = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
    let lo = [crop.x as f64, crop.y as f64];
    let hi = [lo[0] + crop.width as f64, lo[1] + crop.height as f64];
    let normal = [-dy / distance, dx / distance];
    let toward_center: f64 = (0..2)
        .map(|i| normal[i] * ((lo[i] + hi[i]) * 0.5 - middle[i]))
        .sum();
    let direction = if toward_center < 0. { -1. } else { 1. };
    let mut amplitude = ((distance - SHORT_MOVE_THRESHOLD_PX) * 0.055).min(36.);
    for k in 0..2 {
        let n = normal[k] * direction;
        if n.abs() > 1e-9 {
            let edge = if n < 0. { lo[k] } else { hi[k] };
            amplitude = amplitude.min(((edge - middle[k]) / (2. * n)).max(0.));
        }
    }
    SegmentMotion::Travel {
        bow: normal.map(|n| n * direction * amplitude),
        tilt: 10. * dx / distance,
        travel_ms,
    }
}

pub fn smootherstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

/// Crisp overshoot ease-out curve for card/node entrances.
pub fn ease_out_back(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.45;
    let c3 = c1 + 1.0;
    let u = t - 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}

/// Fast-launch, silky-landing exponential ease-out curve.
pub fn ease_out_expo(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f64.powf(-10.0 * t)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CameraPose {
    pub state: CameraState,
    pub tilt_x: f64,
    pub tilt_y: f64,
    pub perspective: f64,
}

/// Evaluate camera `(center_norm, zoom)` at `at_ms` using smooth S-curve easing
/// `cubic-bezier(0.32, 0.0, 0.16, 1.0)` and perceptually uniform geometric zoom interpolation.
pub fn evaluate_camera(
    keyframes: &[CompiledCameraKeyframe],
    at_ms: f64,
    reduced_motion: bool,
) -> CameraState {
    evaluate_camera_pose(keyframes, at_ms, reduced_motion).state
}

/// Evaluate camera state plus 2.5D tilt angles and focal perspective at `at_ms`.
pub fn evaluate_camera_pose(
    keyframes: &[CompiledCameraKeyframe],
    at_ms: f64,
    reduced_motion: bool,
) -> CameraPose {
    if reduced_motion || keyframes.is_empty() {
        return CameraPose {
            state: CameraState {
                center_norm: [0.5, 0.5],
                zoom: 1.0,
            },
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
        };
    }

    let mut prev = &keyframes[0];
    let mut next = keyframes.last().unwrap();
    for kf in keyframes {
        let kt = kf.at_ms as f64;
        if at_ms >= kt {
            prev = kf;
        }
        if kt >= at_ms {
            next = kf;
            break;
        }
    }

    let dt = next.at_ms - prev.at_ms;
    let eased = if dt == 0 {
        0.0
    } else {
        let u = ((at_ms - prev.at_ms as f64) / dt as f64).clamp(0.0, 1.0);
        cubic_bezier_ease_in_out(u)
    };

    // Interpolate the two legal view rectangles. Use the geometric zoom's
    // actual change in visible width as progress on BOTH axes. A shared edge
    // stays pinned, and even off-center details travel along straight lines.
    let zoom = prev.zoom * (next.zoom / prev.zoom).powf(eased);
    let from = prev.zoom.recip();
    let to = next.zoom.recip();
    let progress = if (to - from).abs() < 1e-9 {
        eased
    } else {
        ((zoom.recip() - from) / (to - from)).clamp(0.0, 1.0)
    };
    let center = |axis: usize| {
        let a = prev.center_norm[axis].clamp(0.5 * from, 1.0 - 0.5 * from);
        let b = next.center_norm[axis].clamp(0.5 * to, 1.0 - 0.5 * to);
        a + (b - a) * progress
    };
    let cx = center(0);
    let cy = center(1);
    let tilt_x = prev.tilt_x + (next.tilt_x - prev.tilt_x) * eased;
    let tilt_y = prev.tilt_y + (next.tilt_y - prev.tilt_y) * eased;
    let perspective = prev.perspective + (next.perspective - prev.perspective) * eased;

    CameraPose {
        state: CameraState {
            center_norm: [cx, cy],
            zoom,
        },
        tilt_x,
        tilt_y,
        perspective,
    }
}

/// Finite-difference camera pan/zoom delta over one frame step (for motion blur).
pub(crate) fn camera_velocity(
    keyframes: &[CompiledCameraKeyframe],
    at_ms: f64,
    fps: u32,
    reduced_motion: bool,
) -> ([f64; 2], f64) {
    if reduced_motion || keyframes.len() <= 1 {
        return ([0.0, 0.0], 0.0);
    }
    let dt = 1000.0 / fps.max(1) as f64;
    let a = evaluate_camera(keyframes, (at_ms - dt * 0.5).max(0.0), false);
    let b = evaluate_camera(keyframes, at_ms + dt * 0.5, false);
    let pan = [
        b.center_norm[0] - a.center_norm[0],
        b.center_norm[1] - a.center_norm[1],
    ];
    let zoom_delta = (b.zoom - a.zoom) / a.zoom.max(1.0);
    (pan, zoom_delta)
}

/// Solve `cubic-bezier(0.32, 0.0, 0.16, 1.0)` via 18-iteration binary search
/// for smooth camera departures and long silky settles.
pub fn cubic_bezier_ease_in_out(u: f64) -> f64 {
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..18 {
        let mid = 0.5 * (lo + hi);
        let mt = 1.0 - mid;
        let x = 3.0 * mt * mt * mid * 0.32 + 3.0 * mt * mid * mid * 0.16 + mid * mid * mid;
        if x < u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let s = 0.5 * (lo + hi);
    let mt = 1.0 - s;
    3.0 * mt * s * s + s * s * s
}

/// Solve `cubic-bezier(0.16, 1.0, 0.30, 1.0)` via 18-iteration binary search,
/// matching `motion.rs` exactly (`y(s) = 1 - (1 - s)^3`).
pub fn cubic_bezier_ease_out(u: f64) -> f64 {
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..18 {
        let mid = 0.5 * (lo + hi);
        let mt = 1.0 - mid;
        let x = 3.0 * mt * mt * mid * 0.16 + 3.0 * mt * mid * mid * 0.30 + mid * mid * mid;
        if x < u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let s = 0.5 * (lo + hi);
    let mt = 1.0 - s;
    1.0 - mt * mt * mt
}

pub fn sample_motion_curve(story: &CompiledStory, step_ms: i64) -> Vec<MotionPoint> {
    let track = CursorTrack::build(story);
    let mut out = Vec::new();
    let total = story.story_duration_ms.round() as i64;
    let mut t = 0_i64;
    while t <= total {
        let s = track.sample_at(t as f64).unwrap_or(CursorSample {
            position: [0.0, 0.0],
            rotation: 0.0,
        });
        let cam = evaluate_camera(&story.camera, t as f64, story.reduced_motion);
        let region = story.output_region;
        let view = crate::scaling::View::from_camera(story.crop, cam, region.width, region.height)
            .positioned_in(region);
        let pos = view.map_point(s.position[0], s.position[1]);
        out.push(MotionPoint {
            at_ms: t,
            position: pos,
            rotation: s.rotation,
        });
        t += step_ms;
    }
    out
}

fn hypot(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag_track(path: Vec<[f64; 2]>) -> CursorTrack {
        let end = path.len() - 1;
        let mut press = PressSpan {
            start: 0.,
            end: end as f64,
            origin: path[0],
            button: Button::Left,
            drag: true,
            trail: None,
        };
        let waypoints: Vec<_> = path
            .into_iter()
            .enumerate()
            .map(|(i, pos)| Waypoint {
                at_ms: i as f64,
                pos,
                is_click: false,
                pressed: (i < end).then_some(0),
            })
            .collect();
        press.prepare_trail(&waypoints);
        CursorTrack {
            waypoints,
            segments: vec![SegmentMotion::Drag; end],
            taps: vec![],
            presses: vec![press],
            reduced_motion: false,
            idle_ms: None,
        }
    }

    #[test]
    fn long_drag_bounds_frame_work_without_resampling_cursor_motion() {
        let path: Vec<_> = (0..=10_000).map(|i| [i as f64, (i % 2) as f64]).collect();
        let track = drag_track(path.clone());
        let second = drag_track(path.clone());
        assert_eq!(track.presses[0].trail, second.presses[0].trail);
        assert_eq!(
            track.presses[0].trail.as_ref().unwrap().len(),
            MAX_TRAIL_POINTS
        );
        for i in (0..10_000).step_by(37) {
            let t = i as f64 + 0.25;
            let trail: Vec<_> = track.trail_at(t).collect();
            assert!(trail.len() <= MAX_TRAIL_POINTS);
            assert!(trail.windows(2).all(|p| p[0][0] < p[1][0]));
            assert!(trail.iter().all(|p| p[0] < t));
            assert_eq!(track.sample_at(i as f64).unwrap().position, path[i]);
            let pos = track.sample_at(t).unwrap().position;
            assert_eq!(pos, [t, if i % 2 == 0 { 0.25 } else { 0.75 }]);
            let drag = track.active_drag_at(t, pos).unwrap();
            assert_eq!(drag.from, path[0]);
            assert_eq!(drag.to, pos);
        }
    }

    #[test]
    fn drag_trail_preserves_turns_and_excludes_both_frame_boundaries() {
        let mut path = vec![[0., 0.]; 1_000];
        path[100] = [80., 0.];
        path[101] = [20., 0.];
        path[102] = [20., 100.];
        let track = drag_track(path);
        let trail = |t| track.trail_at(t).collect::<Vec<_>>();
        assert!(trail(0.).is_empty());
        assert!(trail(1.).is_empty());
        assert_eq!(trail(100.), [[0., 0.]]);
        assert_eq!(trail(100.5), [[0., 0.], [80., 0.]]);
        assert!(trail(998.5)
            .windows(3)
            .any(|w| w == [[80., 0.], [20., 0.], [20., 100.]]));
        assert!(trail(999.).is_empty());
        assert!(trail(1000.).is_empty());

        let short = drag_track(vec![[1., 2.]; MAX_TRAIL_POINTS + 2]);
        assert!(short.presses[0].trail.is_none());
        assert_eq!(
            short.trail_at(MAX_TRAIL_POINTS as f64 + 0.5).count(),
            MAX_TRAIL_POINTS
        );
    }

    fn kf(at_ms: i64, cx: f64, cy: f64, zoom: f64) -> CompiledCameraKeyframe {
        CompiledCameraKeyframe {
            at_ms,
            center_norm: [cx, cy],
            zoom,
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
        }
    }

    #[test]
    fn pan_interpolates_in_a_clamp_free_coordinate_with_geometric_zoom() {
        // An edge-clamped zoomed pose returning to the overview. Zoom must stay
        // geometric (contract), and the visible-rect left edge must move
        // monotonically with no sideways kick at the clamp boundary.
        let keys = [kf(0, 0.9, 0.9, 2.5), kf(1000, 0.5, 0.5, 1.0)];
        let eased = cubic_bezier_ease_in_out(0.5);
        let mid = evaluate_camera(&keys, 500.0, false);
        assert!((mid.zoom - 2.5_f64.powf(1.0 - eased)).abs() < 1e-9);

        // Pan fraction p stays in [0, 1]; the rect's left edge p*(1-1/z)
        // therefore moves monotonically from 0.6 to 0 with no clamp wall.
        let z0 = 2.5_f64;
        let p0_raw = (0.9 * z0 - 0.5) / (z0 - 1.0);
        assert!(
            p0_raw > 1.0,
            "pan fraction should exceed the edge and be clamped"
        );
        let mut prev_left = f64::INFINITY;
        for t in (0..=1000).step_by(10) {
            let cam = evaluate_camera(&keys, t as f64, false);
            let half = 0.5 / cam.zoom;
            let left = cam.center_norm[0] - half;
            assert!(left >= -1e-9, "left went out of frame at {t}ms: {left}");
            assert!(left <= prev_left + 1e-9, "left kicked sideways at {t}ms");
            prev_left = left;
        }
    }

    #[test]
    fn zoom_holds_a_shared_edge_and_tracks_a_straight_diagonal_between_unequal_views() {
        let edge = [kf(0, 0.5, 0.5, 1.0), kf(1000, 0.8, 0.2, 2.5)];
        let pan = [kf(0, 0.2, 0.4, 2.5), kf(1000, 0.65, 0.65, 1.5)];
        for t in (0..=1000).step_by(5) {
            let cam = evaluate_camera(&edge, t as f64, false);
            assert!((cam.center_norm[0] + 0.5 / cam.zoom - 1.).abs() < 1e-9);
            assert!((cam.center_norm[1] - 0.5 / cam.zoom).abs() < 1e-9);
            let [x, y] = evaluate_camera(&pan, t as f64, false).center_norm;
            assert!(((x - 0.2) / 0.45 - (y - 0.4) / 0.25).abs() < 1e-9);
        }
    }

    #[test]
    fn pan_stays_monotonic_and_in_bounds_without_a_clamp_wall() {
        let keys = [kf(0, 0.94, 0.92, 3.0), kf(1000, 0.5, 0.5, 1.0)];
        let mut last = f64::INFINITY;
        for t in 0..=1000 {
            let cam = evaluate_camera(&keys, t as f64, false);
            let half = 0.5 / cam.zoom;
            // Visible rect never steps outside the frame.
            assert!(cam.center_norm[0] - half >= -1e-9);
            assert!(cam.center_norm[0] + half <= 1.0 + 1e-9);
            // Center travels toward the overview without a sideways kick.
            assert!(cam.center_norm[0] <= last + 1e-9);
            last = cam.center_norm[0];
        }
        assert!((last - 0.5).abs() < 1e-6);
    }
}

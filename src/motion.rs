use serde::Serialize;

use crate::model::{CompiledCameraKeyframe, CompiledStory, MappedPointerEvent};
use crate::screenplay::Button;

const REST_ANGLE_DEG: f64 = 134.0;
const REST_DIR: [f64; 2] = [-0.694_658_370_458_997_3, 0.719_339_800_338_651_2];
const SHORT_MOVE_THRESHOLD_PX: f64 = 320.0;
const SHORT_RESPONSE_S: f64 = 0.19;
const SIM_HZ: f64 = 60.0;
const MAX_SIM_STEPS: usize = 300;
const MARGIN_PX: f64 = 20.0;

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
    is_double_click: bool,
    is_drag: bool,
    button: Button,
}

#[derive(Debug, Clone, Copy)]
struct CubicSeg {
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
}

#[derive(Debug, Clone)]
struct BezierPath {
    start: [f64; 2],
    end: [f64; 2],
    segments: Vec<CubicSeg>,
    #[allow(dead_code)]
    curved: bool,
}

#[derive(Debug, Clone)]
enum SegmentMotion {
    /// A native press and release with no intermediate samples.
    Drag,
    /// Spring-eased jump between sparse waypoints.
    Spring(Vec<CursorSample>),
    /// 1:1 timestamp-synced Catmull-Rom track for dense continuous drags/swipes.
    Continuous(Vec<CursorSample>),
}

#[derive(Debug, Clone)]
pub struct CursorTrack {
    waypoints: Vec<Waypoint>,
    segments: Vec<SegmentMotion>,
    reduced_motion: bool,
    idle_ms: Option<u32>,
}

impl CursorTrack {
    pub fn build(story: &CompiledStory) -> Self {
        let mut waypoints = Vec::new();
        for ev in &story.pointer_events {
            match ev {
                MappedPointerEvent::Move {
                    at_ms, position, ..
                }
                | MappedPointerEvent::Scroll {
                    at_ms, position, ..
                } => {
                    // A sparse move after a long pause should wake the pointer as it
                    // travels to the new position, not at the start of the pause.
                    if story.cursor_idle_ms.is_some() && !story.reduced_motion {
                        insert_approach_waypoint(&mut waypoints, *at_ms, [position.x, position.y]);
                    }
                    waypoints.push(Waypoint {
                        at_ms: *at_ms,
                        pos: [position.x, position.y],
                        is_click: false,
                        is_double_click: false,
                        is_drag: false,
                        button: Button::Left,
                    });
                }
                MappedPointerEvent::Click {
                    at_ms,
                    position,
                    button,
                    ..
                } => {
                    // Add an approach dwell waypoint before clicks if there is a preceding pause.
                    insert_approach_waypoint(&mut waypoints, *at_ms, [position.x, position.y]);
                    waypoints.push(Waypoint {
                        at_ms: *at_ms,
                        pos: [position.x, position.y],
                        is_click: true,
                        is_double_click: false,
                        is_drag: false,
                        button: *button,
                    });
                }
                MappedPointerEvent::DoubleClick {
                    at_ms,
                    position,
                    button,
                    ..
                } => {
                    insert_approach_waypoint(&mut waypoints, *at_ms, [position.x, position.y]);
                    waypoints.push(Waypoint {
                        at_ms: *at_ms,
                        pos: [position.x, position.y],
                        is_click: true,
                        is_double_click: true,
                        is_drag: false,
                        button: *button,
                    });
                }
                MappedPointerEvent::Drag {
                    at_ms,
                    press_ms,
                    from,
                    to,
                    button,
                    ..
                } => {
                    if let Some(press) = press_ms {
                        if waypoints.last().is_none_or(|last| last.at_ms < *press) {
                            waypoints.push(Waypoint {
                                at_ms: *press,
                                pos: [from.x, from.y],
                                is_click: false,
                                is_double_click: false,
                                is_drag: true,
                                button: *button,
                            });
                        }
                    } else {
                        insert_approach_waypoint(&mut waypoints, *at_ms, [from.x, from.y]);
                    }
                    // If cursor isn't already at `from`, arrive at `from` slightly before drag.
                    if let Some(last) = waypoints.last() {
                        let d = hypot(from.x - last.pos[0], from.y - last.pos[1]);
                        if d >= 0.5 && *at_ms > last.at_ms {
                            let mid_t = (last.at_ms + (*at_ms - last.at_ms) * 0.5).min(*at_ms);
                            waypoints.push(Waypoint {
                                at_ms: mid_t,
                                pos: [from.x, from.y],
                                is_click: false,
                                is_double_click: false,
                                is_drag: true,
                                button: *button,
                            });
                        } else {
                            let last = waypoints.last().unwrap();
                            if last.is_click {
                                // The preceding click keeps its own button for the
                                // ripple tint. Starting the drag on a separate
                                // waypoint lets both annotations retain the button
                                // that was actually recorded for each.
                                let mid_t = (last.at_ms + (*at_ms - last.at_ms) * 0.5).min(*at_ms);
                                waypoints.push(Waypoint {
                                    at_ms: mid_t,
                                    pos: [from.x, from.y],
                                    is_click: false,
                                    is_double_click: false,
                                    is_drag: true,
                                    button: *button,
                                });
                            } else {
                                let last_mut = waypoints.last_mut().unwrap();
                                last_mut.is_drag = true;
                                last_mut.button = *button;
                            }
                        }
                    } else {
                        waypoints.push(Waypoint {
                            at_ms: (*at_ms - 200.0).max(0.0),
                            pos: [from.x, from.y],
                            is_click: false,
                            is_double_click: false,
                            is_drag: true,
                            button: *button,
                        });
                    }
                    waypoints.push(Waypoint {
                        at_ms: *at_ms,
                        pos: [to.x, to.y],
                        is_click: false,
                        is_double_click: false,
                        is_drag: false,
                        button: *button,
                    });
                }
            }
        }

        let mut segments = Vec::new();
        if !story.reduced_motion && waypoints.len() >= 2 {
            let w = story.source_width as f64;
            let h = story.source_height as f64;
            for i in 0..waypoints.len() - 1 {
                let w0 = &waypoints[i];
                let w1 = &waypoints[i + 1];
                let dist = hypot(w1.pos[0] - w0.pos[0], w1.pos[1] - w0.pos[1]);
                let dt_ms = w1.at_ms - w0.at_ms;
                if w0.is_drag {
                    segments.push(SegmentMotion::Drag);
                } else if !w0.is_click
                    && !w1.is_click
                    && dt_ms > 0.0
                    && dt_ms <= 110.0
                    && (0.5..=SHORT_MOVE_THRESHOLD_PX).contains(&dist)
                {
                    let p_prev = if i > 0
                        && !waypoints[i - 1].is_click
                        && (w0.at_ms - waypoints[i - 1].at_ms) <= 110.0
                    {
                        waypoints[i - 1].pos
                    } else {
                        w0.pos
                    };
                    let p_next = if i + 2 < waypoints.len()
                        && !waypoints[i + 2].is_click
                        && (waypoints[i + 2].at_ms - w1.at_ms) <= 110.0
                    {
                        waypoints[i + 2].pos
                    } else {
                        w1.pos
                    };
                    segments.push(SegmentMotion::Continuous(build_continuous_catmull_rom_samples(
                        p_prev, w0.pos, w1.pos, p_next,
                    )));
                } else {
                    segments.push(SegmentMotion::Spring(build_segment_samples(w0.pos, w1.pos, w, h)));
                }
            }
        }

        Self {
            waypoints,
            segments,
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
        let Some(delay) = self.idle_ms else { return 1.0; };
        let index = self.waypoints.partition_point(|w| w.at_ms <= at_ms);
        let next = self.waypoints.get(index);
        let fade_in = next.map_or(0.0, |w| smootherstep(1.0 - (w.at_ms - at_ms) / 120.0));
        if index == 0 {
            return if self.reduced_motion { 0.0 } else { fade_in };
        }
        let last = &self.waypoints[index - 1];
        if last.is_drag {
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
        let (samples, progress) = match &self.segments[i] {
            SegmentMotion::Drag => {
                let t = elapsed / duration;
                return Some(CursorSample {
                    position: std::array::from_fn(|k| w0.pos[k] + t * (w1.pos[k] - w0.pos[k])),
                    rotation: 0.0,
                });
            }
            SegmentMotion::Continuous(samples) => (samples, elapsed / duration),
            SegmentMotion::Spring(samples) => {
                if samples.len() == 1 {
                    return Some(samples[0]);
                }
                let spring_ms = (samples.len() - 1) as f64 * 1000.0 / SIM_HZ;
                (samples, (elapsed / duration.min(spring_ms)).min(1.0))
            }
        };
        let fidx = progress * (samples.len() - 1) as f64;
        let i0 = fidx.floor() as usize;
        let frac = fidx - i0 as f64;
        let a = samples[i0];
        let b = samples[(i0 + 1).min(samples.len() - 1)];
        Some(CursorSample {
            position: std::array::from_fn(|k| a.position[k] + (b.position[k] - a.position[k]) * frac),
            rotation: a.rotation + (b.rotation - a.rotation) * frac,
        })
    }

    pub(crate) fn near_click(&self, at_ms: f64) -> bool {
        self.waypoints.iter().any(|wp| {
            wp.is_click && (-160.0..=460.0).contains(&(at_ms - wp.at_ms))
        })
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
        // Check active drag interval -> holds at 0.86
        for pair in self.waypoints.windows(2) {
            if pair[0].is_drag && at_ms >= pair[0].at_ms && at_ms < pair[1].at_ms {
                return 0.86;
            }
        }
        // Check click / double_click bounce (260ms window)
        for wp in &self.waypoints {
            if !wp.is_click {
                continue;
            }
            let dt = at_ms - wp.at_ms;
            if !(0.0..=260.0).contains(&dt) {
                continue;
            }
            if wp.is_double_click {
                let phase = (dt % 130.0) / 65.0;
                let u = if phase <= 1.0 { phase } else { 2.0 - phase };
                return 1.0 - 0.22 * smootherstep(u.clamp(0.0, 1.0));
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
        const DOUBLE_OFFSET_MS: f64 = 120.0;
        if self.reduced_motion {
            return Vec::new();
        }
        let mut out = Vec::new();
        for wp in &self.waypoints {
            if !wp.is_click {
                continue;
            }
            let dt = at_ms - wp.at_ms;
            if (0.0..RIPPLE_MS).contains(&dt) {
                out.push(ClickRipple {
                    position: wp.pos,
                    progress: (dt / RIPPLE_MS).clamp(0.0, 1.0),
                    button: wp.button,
                    secondary: false,
                });
            }
            if wp.is_double_click {
                let dt2 = dt - DOUBLE_OFFSET_MS;
                if (0.0..RIPPLE_MS).contains(&dt2) {
                    out.push(ClickRipple {
                        position: wp.pos,
                        progress: (dt2 / RIPPLE_MS).clamp(0.0, 1.0),
                        button: wp.button,
                        secondary: true,
                    });
                }
            }
        }
        out
    }

    /// Active drag origin-to-cursor segment when a drag gesture is in progress.
    pub fn active_drag_at(&self, at_ms: f64, current_pos: [f64; 2]) -> Option<DragSegment> {
        if self.reduced_motion {
            return None;
        }
        for pair in self.waypoints.windows(2) {
            if pair[0].is_drag && at_ms >= pair[0].at_ms && at_ms < pair[1].at_ms {
                return Some(DragSegment {
                    from: pair[0].pos,
                    to: current_pos,
                    button: pair[0].button,
                });
            }
        }
        None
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
    // Estimated travel duration based on distance (~380ms for short moves, up to 540ms for long moves)
    let travel_ms = (120.0 + dist * 1.15).clamp(120.0, 540.0);
    let depart_ms = target_ms - travel_ms;
    if depart_ms > prev.at_ms + 70.0 {
        waypoints.push(Waypoint {
            at_ms: depart_ms,
            pos: prev.pos,
            is_click: false,
            is_double_click: false,
            is_drag: false,
            button: Button::Left,
        });
    }
}

fn catmull_rom_point(
    p_prev: [f64; 2],
    p0: [f64; 2],
    p1: [f64; 2],
    p_next: [f64; 2],
    t: f64,
) -> [f64; 2] {
    let t2 = t * t;
    let t3 = t2 * t;
    let interp = |a: f64, b: f64, c: f64, d: f64| {
        0.5 * ((2.0 * b)
            + (-a + c) * t
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
            + (-a + 3.0 * b - 3.0 * c + d) * t3)
    };
    [
        interp(p_prev[0], p0[0], p1[0], p_next[0]),
        interp(p_prev[1], p0[1], p1[1], p_next[1]),
    ]
}

fn build_continuous_catmull_rom_samples(
    p_prev: [f64; 2],
    p0: [f64; 2],
    p1: [f64; 2],
    p_next: [f64; 2],
) -> Vec<CursorSample> {
    const STEPS: usize = 16;
    let mut out = Vec::with_capacity(STEPS + 1);
    for step in 0..=STEPS {
        let t = step as f64 / STEPS as f64;
        out.push(CursorSample {
            position: catmull_rom_point(p_prev, p0, p1, p_next, t),
            rotation: 0.0,
        });
    }
    out
}

fn build_segment_samples(
    start: [f64; 2],
    end: [f64; 2],
    width: f64,
    height: f64,
) -> Vec<CursorSample> {
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let dist = hypot(dx, dy);
    if dist < 0.5 {
        return vec![CursorSample {
            position: end,
            rotation: 0.0,
        }];
    }

    if dist <= SHORT_MOVE_THRESHOLD_PX {
        let p1 = [start[0] + dx / 3.0, start[1] + dy / 3.0];
        let p2 = [start[0] + 2.0 * dx / 3.0, start[1] + 2.0 * dy / 3.0];
        let path = BezierPath {
            start,
            end,
            segments: vec![CubicSeg { p1, p2, p3: end }],
            curved: false,
        };
        let mut samples = simulate_spring_along_path(&path, SHORT_RESPONSE_S, false);
        for s in &mut samples {
            s.rotation = 0.0;
        }
        return samples;
    }

    // Long movement (> 320 px): generate candidate curved Bezier paths and pick the smoothest in-bounds path.
    let ux = if dist > 0.001 { dx / dist } else { 1.0 };
    let uy = if dist > 0.001 { dy / dist } else { 0.0 };
    let handle_start = (dist * 0.45).clamp(48.0, 640.0).min(dist * 0.9);
    let handle_end = (dist * 0.45).clamp(48.0, 640.0).min(dist * 0.9);

    let c1_base = [
        start[0] + REST_DIR[0] * handle_start,
        start[1] + REST_DIR[1] * handle_start,
    ];
    let c2_base = [
        end[0] - REST_DIR[0] * handle_end,
        end[1] - REST_DIR[1] * handle_end,
    ];

    let mut candidates = Vec::new();
    // Direct 1-segment curves using resting pointer tangent
    candidates.push(BezierPath {
        start,
        end,
        segments: vec![CubicSeg {
            p1: c1_base,
            p2: c2_base,
            p3: end,
        }],
        curved: true,
    });
    candidates.push(BezierPath {
        start,
        end,
        segments: vec![CubicSeg {
            p1: [
                start[0] + REST_DIR[0] * handle_start * 0.65,
                start[1] + REST_DIR[1] * handle_start * 0.65,
            ],
            p2: [
                end[0] - REST_DIR[0] * handle_end * 0.65,
                end[1] - REST_DIR[1] * handle_end * 0.65,
            ],
            p3: end,
        }],
        curved: true,
    });

    // Two-segment swoop arcs (left and right normals) at several bow amplitudes
    let mid = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
    let perp = [-uy, ux];
    let bow_amp = (dist * 0.28).clamp(50.0, 520.0);
    let tangent_len = (dist * 0.25).clamp(38.0, 440.0);

    for &scale in &[0.35_f64, 0.65, 1.0] {
        for &sign in &[1.0_f64, -1.0] {
            let apex = [
                mid[0] + perp[0] * bow_amp * scale * sign,
                mid[1] + perp[1] * bow_amp * scale * sign,
            ];
            let m_in = [
                apex[0] - ux * tangent_len * 0.65,
                apex[1] - uy * tangent_len * 0.65,
            ];
            let m_out = [
                apex[0] + ux * tangent_len * 0.65,
                apex[1] + uy * tangent_len * 0.65,
            ];
            candidates.push(BezierPath {
                start,
                end,
                segments: vec![
                    CubicSeg {
                        p1: c1_base,
                        p2: m_in,
                        p3: apex,
                    },
                    CubicSeg {
                        p1: m_out,
                        p2: c2_base,
                        p3: end,
                    },
                ],
                curved: true,
            });
        }
    }

    let best = candidates
        .into_iter()
        .min_by(|a, b| {
            let sa = score_path(a, width, height);
            let sb = score_path(b, width, height);
            sa.total_cmp(&sb)
        })
        .unwrap();

    let response_s = SHORT_RESPONSE_S + 0.22 * ((dist - 180.0) / 760.0).clamp(0.0, 1.0);
    simulate_spring_along_path(&best, response_s, true)
}

fn score_path(path: &BezierPath, width: f64, height: f64) -> f64 {
    let mut in_bounds = path.start[0] >= MARGIN_PX
        && path.start[0] <= width - MARGIN_PX
        && path.start[1] >= MARGIN_PX
        && path.start[1] <= height - MARGIN_PX;
    let mut prev_pt = path.start;
    let mut prev_angle: Option<f64> = None;
    let mut energy = 0.0_f64;
    let mut max_turn = 0.0_f64;
    let mut total_turn = 0.0_f64;
    let mut length = 0.0_f64;

    let mut seg_start = path.start;
    for seg in &path.segments {
        for step in 1..=24 {
            let t = step as f64 / 24.0;
            let pt = eval_cubic(seg_start, seg.p1, seg.p2, seg.p3, t);
            if pt[0] < MARGIN_PX
                || pt[0] > width - MARGIN_PX
                || pt[1] < MARGIN_PX
                || pt[1] > height - MARGIN_PX
            {
                in_bounds = false;
            }
            let d = hypot(pt[0] - prev_pt[0], pt[1] - prev_pt[1]);
            length += d;
            if d > 0.01 {
                let ang = (pt[1] - prev_pt[1]).atan2(pt[0] - prev_pt[0]);
                if let Some(pa) = prev_angle {
                    let mut delta = (pa - ang + std::f64::consts::PI)
                        .rem_euclid(std::f64::consts::TAU)
                        - std::f64::consts::PI;
                    if delta < -std::f64::consts::PI {
                        delta += std::f64::consts::TAU;
                    }
                    energy += delta * delta;
                    let ad = delta.abs();
                    max_turn = max_turn.max(ad);
                    total_turn += ad;
                }
                prev_angle = Some(ang);
            }
            prev_pt = pt;
        }
        seg_start = seg.p3;
    }

    let direct = hypot(path.end[0] - path.start[0], path.end[1] - path.start[1]).max(1.0);
    let detour = (length / direct - 1.0).max(0.0);
    let oob_penalty = if in_bounds { 0.0 } else { 100.0 };
    oob_penalty + energy * 2.2 + max_turn * 0.7 + total_turn * 0.12 + detour * 0.42
}

fn simulate_spring_along_path(
    path: &BezierPath,
    response_s: f64,
    #[allow(dead_code)]
    curved: bool,
) -> Vec<CursorSample> {
    let omega = std::f64::consts::TAU / response_s.max(0.01);
    let stiffness = omega * omega;
    let damping = 1.8 * omega;
    let settle_vel = if curved { 12.0 } else { 0.01 };

    let mut samples = Vec::with_capacity(64);
    samples.push(CursorSample {
        position: path.start,
        rotation: 0.0,
    });

    let mut pos = 0.0_f64;
    let mut vel = 0.0_f64;

    for step in 0..MAX_SIM_STEPS {
        let acc = (1.0 - pos) * stiffness - vel * damping;
        vel += acc / SIM_HZ;
        pos += vel / SIM_HZ;

        let settled = pos >= 0.999 && vel.abs() <= settle_vel;
        if settled {
            pos = 1.0;
            vel = 0.0;
        }

        let u = pos.clamp(0.0, 1.0);
        let (pt, tangent) = eval_path_with_tangent(path, u);
        let rot = if !curved || settled {
            0.0
        } else {
            compute_heading_rotation(tangent, u)
        };
        samples.push(CursorSample {
            position: pt,
            rotation: rot,
        });

        if settled || step + 1 >= MAX_SIM_STEPS {
            break;
        }
    }

    if let Some(last) = samples.last_mut() {
        last.position = path.end;
        last.rotation = 0.0;
    }
    samples
}

fn eval_path_with_tangent(path: &BezierPath, u: f64) -> ([f64; 2], [f64; 2]) {
    let n = path.segments.len();
    let scaled = u * n as f64;
    let idx = (scaled.floor() as usize).min(n - 1);
    let local_t = (scaled - idx as f64).clamp(0.0, 1.0);
    let p0 = if idx == 0 {
        path.start
    } else {
        path.segments[idx - 1].p3
    };
    let seg = path.segments[idx];
    let pt = eval_cubic(p0, seg.p1, seg.p2, seg.p3, local_t);
    let tan = eval_cubic_deriv(p0, seg.p1, seg.p2, seg.p3, local_t);
    (pt, tan)
}

fn compute_heading_rotation(tangent: [f64; 2], u: f64) -> f64 {
    let len = hypot(tangent[0], tangent[1]);
    let (tx, ty) = if len > 0.001 {
        (tangent[0] / len, tangent[1] / len)
    } else {
        (REST_DIR[0], REST_DIR[1])
    };
    // Smoothly blend heading back to resting orientation near arrival (u -> 1.0)
    let blend = if u > 0.99 {
        ((u - 0.99) / 0.01).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bx = tx * (1.0 - blend) + REST_DIR[0] * blend;
    let by = ty * (1.0 - blend) + REST_DIR[1] * blend;
    let blen = hypot(bx, by);
    if blen <= 0.001 {
        return 0.0;
    }
    let deg = by.atan2(bx) * (180.0 / std::f64::consts::PI) + REST_ANGLE_DEG;
    let mut wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped <= -180.0 {
        wrapped += 360.0;
    }
    wrapped
}

fn eval_cubic(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2], t: f64) -> [f64; 2] {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let t2 = t * t;
    let a = mt2 * mt;
    let b = 3.0 * mt2 * t;
    let c = 3.0 * mt * t2;
    let d = t2 * t;
    [
        a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
        a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
    ]
}

fn eval_cubic_deriv(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2], t: f64) -> [f64; 2] {
    let mt = 1.0 - t;
    let a = 3.0 * mt * mt;
    let b = 6.0 * mt * t;
    let c = 3.0 * t * t;
    [
        a * (p1[0] - p0[0]) + b * (p2[0] - p1[0]) + c * (p3[0] - p2[0]),
        a * (p1[1] - p0[1]) + b * (p2[1] - p1[1]) + c * (p3[1] - p2[1]),
    ]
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

    // Interpolate in a clamp-free normalized pan coordinate. For a zoomed pose
    // the visible rect's left edge is `p * (1 - 1/zoom)` where the pan fraction
    // `p = (center*zoom - 0.5)/(zoom-1)` is bounded to [0, 1] for any clamped
    // center. Lerping `p` while zoom follows its geometric curve makes an
    // edge-aligned target travel in a straight line with no moving clamp wall,
    // while preserving the geometric-zoom contract. At zoom == 1 the whole
    // frame is visible so the pan fraction (and center) is irrelevant.
    let pan_fraction = |kf: &CompiledCameraKeyframe, axis: usize| {
        let z = kf.zoom.max(1.0);
        if z <= 1.0 + 1e-9 {
            0.5
        } else {
            ((kf.center_norm[axis] * z - 0.5) / (z - 1.0)).clamp(0.0, 1.0)
        }
    };
    let zoom = prev.zoom * (next.zoom / prev.zoom).powf(eased);
    let center = |axis: usize| {
        let p = pan_fraction(prev, axis)
            + (pan_fraction(next, axis) - pan_fraction(prev, axis)) * eased;
        if zoom <= 1.0 + 1e-9 {
            // Whole frame is visible; keep the center continuous.
            prev.center_norm[axis] + (next.center_norm[axis] - prev.center_norm[axis]) * eased
        } else {
            (0.5 + p * (zoom - 1.0)) / zoom
        }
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

//! Automatic click-clustering zoom/pan camera generation and idle-span detection.

use std::path::Path;

use anyhow::Result;

use crate::media::{inspect_video, VideoReader};
use crate::model::{CompiledCameraKeyframe, MappedPointerEvent};
use crate::scaling::Crop;
use crate::screenplay::{AutoCameraConfig, Camera, Clip, Event, Point};

/// Cluster pointer clicks/drags in story time and generate smooth `[hold, arrive, dwell, return]`
/// camera keyframes clamped inside `crop`.
pub fn generate_auto_camera(
    pointer_events: &[MappedPointerEvent],
    crop: Crop,
    story_duration_ms: f64,
    cfg: &AutoCameraConfig,
) -> Vec<CompiledCameraKeyframe> {
    if !cfg.enabled || story_duration_ms <= 0.0 {
        return Vec::new();
    }

    let mut anchors: Vec<(f64, Point)> = Vec::new();
    for ev in pointer_events {
        match ev {
            MappedPointerEvent::Click {
                at_ms, position, ..
            }
            | MappedPointerEvent::DoubleClick {
                at_ms, position, ..
            } => anchors.push((*at_ms, *position)),
            MappedPointerEvent::Drag { at_ms, from, to, .. } => {
                anchors.push((
                    *at_ms,
                    Point {
                        x: (from.x + to.x) * 0.5,
                        y: (from.y + to.y) * 0.5,
                    },
                ));
            }
            MappedPointerEvent::Move { .. } | MappedPointerEvent::Scroll { .. } => {}
        }
    }

    if anchors.is_empty() {
        return Vec::new();
    }

    #[derive(Clone)]
    struct Cluster {
        start_ms: f64,
        end_ms: f64,
        sum_x: f64,
        sum_y: f64,
        count: usize,
    }

    impl Cluster {
        fn center(&self) -> Point {
            Point {
                x: self.sum_x / self.count as f64,
                y: self.sum_y / self.count as f64,
            }
        }
    }

    let mut clusters: Vec<Cluster> = Vec::new();
    for (t, pt) in anchors {
        if let Some(last) = clusters.last_mut() {
            let c = last.center();
            let dist = (pt.x - c.x).hypot(pt.y - c.y);
            if t - last.end_ms <= cfg.cluster_ms as f64 && dist <= cfg.deadzone_px * 2.2 {
                last.end_ms = t;
                last.sum_x += pt.x;
                last.sum_y += pt.y;
                last.count += 1;
                continue;
            }
        }
        clusters.push(Cluster {
            start_ms: t,
            end_ms: t,
            sum_x: pt.x,
            sum_y: pt.y,
            count: 1,
        });
    }

    let zoom = cfg.zoom.clamp(1.05, 6.0);
    let min_c = 0.5 / zoom;
    let max_c = 1.0 - min_c;
    let home = [0.5, 0.5];
    let dur_i64 = story_duration_ms.round() as i64;
    let approach_ms = 420_i64;
    let dwell_ms = cfg.dwell_ms.max(200);
    let return_ms = cfg.return_ms.max(150);

    let mut out = vec![CompiledCameraKeyframe {
        at_ms: 0,
        center_norm: home,
        zoom: 1.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        perspective: 1200.0,
    }];

    for cl in clusters {
        let c = cl.center();
        let cx = ((c.x - crop.x as f64) / crop.width as f64).clamp(min_c, max_c);
        let cy = ((c.y - crop.y as f64) / crop.height as f64).clamp(min_c, max_c);

        let arrive_t = (cl.start_ms.round() as i64).clamp(0, dur_i64);
        let hold_start_t = (arrive_t - approach_ms).max(out.last().unwrap().at_ms);
        let dwell_end_t = (cl.end_ms.round() as i64 + dwell_ms).min(dur_i64);
        let return_t = (dwell_end_t + return_ms).min(dur_i64);

        if hold_start_t > out.last().unwrap().at_ms {
            let last_state = out.last().unwrap().clone();
            out.push(CompiledCameraKeyframe {
                at_ms: hold_start_t,
                center_norm: last_state.center_norm,
                zoom: last_state.zoom,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            });
        }

        if arrive_t > out.last().unwrap().at_ms {
            out.push(CompiledCameraKeyframe {
                at_ms: arrive_t,
                center_norm: [cx, cy],
                zoom,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            });
        } else if let Some(last) = out.last_mut() {
            last.center_norm = [cx, cy];
            last.zoom = zoom;
        }

        if dwell_end_t > out.last().unwrap().at_ms {
            out.push(CompiledCameraKeyframe {
                at_ms: dwell_end_t,
                center_norm: [cx, cy],
                zoom,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            });
        }

        if return_t > out.last().unwrap().at_ms {
            out.push(CompiledCameraKeyframe {
                at_ms: return_t,
                center_norm: home,
                zoom: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                perspective: 1200.0,
            });
        }
    }

    out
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

/// Detect contiguous low-change + zero-event idle spans in a recording and emit accelerated `Clip`s.
pub fn detect_idle_clips(
    video_path: &Path,
    events: &[Event],
    min_idle_ms: i64,
    fast_speed: f64,
) -> Result<Vec<Clip>> {
    let info = inspect_video(video_path)?;
    let total_ms = info.duration_ms.round() as i64;
    if total_ms <= 0 {
        return Ok(Vec::new());
    }
    let step_ms = 250_i64;
    let mut reader = VideoReader::open(video_path)?;

    let mut prev_luma: Option<Vec<u8>> = None;
    let mut active_span_flags: Vec<(i64, i64, bool)> = Vec::new();
    let mut t = 0_i64;
    while t < total_ms {
        let next_t = (t + step_ms).min(total_ms);
        let frame = reader.frame_at(t as f64)?;
        let cur = downsample_luma(frame);
        let mut visual_change = true;
        if let Some(prev) = &prev_luma {
            let mut diff_sum = 0_u64;
            for (a, b) in prev.iter().zip(cur.iter()) {
                diff_sum += (*a as i32 - *b as i32).unsigned_abs() as u64;
            }
            let mean_diff = diff_sum as f64 / cur.len().max(1) as f64;
            visual_change = mean_diff > 1.8;
        }
        let has_event = events.iter().any(|e| {
            let es = e.source_ms();
            es >= t - 150 && es <= next_t + 150
        });
        active_span_flags.push((t, next_t, visual_change || has_event));
        prev_luma = Some(cur);
        t = next_t;
    }

    // Group into active vs idle runs
    let mut runs: Vec<(i64, i64, bool)> = Vec::new();
    for (s, e, active) in active_span_flags {
        if let Some(last) = runs.last_mut() {
            if last.2 == active {
                last.1 = e;
                continue;
            }
        }
        runs.push((s, e, active));
    }

    // Merge short idle runs back into active clips; accelerate long idle runs
    let mut clips: Vec<Clip> = Vec::new();
    for (s, e, active) in runs {
        let speed = if !active && (e - s) >= min_idle_ms {
            fast_speed.clamp(1.5, 12.0)
        } else {
            1.0
        };
        if let Some(last) = clips.last_mut() {
            if (last.speed - speed).abs() < 1e-6 && last.end_ms == s {
                last.end_ms = e;
                continue;
            }
        }
        clips.push(Clip {
            start_ms: s,
            end_ms: e,
            speed,
        });
    }

    Ok(clips)
}

fn downsample_luma(img: &image::RgbaImage) -> Vec<u8> {
    let small = image::imageops::thumbnail(img, 64, 36);
    small
        .pixels()
        .map(|p| ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8)
        .collect()
}

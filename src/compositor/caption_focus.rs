//! Reserve space once for a complete line of dialogue. Sampling the actual
//! overlap of the cue and caption makes random-access previews agree with playback.
use super::{rect_overlap_area, CaptionLayout};
use crate::effects::Lens;
use crate::model::{CompiledStory, MappedPointerEvent};
use crate::motion::{evaluate_camera, CursorTrack};
use crate::scaling::{Crop, View};
use crate::screenplay::{Caption, CaptionPosition, CardSpec, WatermarkPosition};

#[derive(Default)]
pub(super) struct CaptionFocus {
    bottom_reserved: bool,
    rects: Vec<[f32; 4]>,
}

impl CaptionFocus {
    pub(super) fn prefer_top(&self, top: &CaptionLayout, bottom: &CaptionLayout) -> bool {
        let overlap = |layout: &CaptionLayout| {
            let pill = [layout.x, layout.y, layout.pill_w, layout.pill_h];
            self.rects
                .iter()
                .map(|r| rect_overlap_area(pill, *r))
                .fold(0., f32::max)
        };
        self.bottom_reserved || overlap(bottom) > overlap(top)
    }
}

pub(super) fn plan(story: &CompiledStory, track: &CursorTrack) -> Vec<CaptionFocus> {
    story
        .captions
        .iter()
        .map(|cap| {
            if story.output_height > story.output_width
                || cap.position.unwrap_or(story.caption_position) != CaptionPosition::Auto
            {
                return CaptionFocus::default();
            }
            focus_for(story, track, cap)
        })
        .collect()
}

fn focus_for(story: &CompiledStory, track: &CursorTrack, cap: &Caption) -> CaptionFocus {
    let overlaps = |start, end| start < cap.end_ms && cap.start_ms < end;
    let bottom_reserved = story.insets.iter().any(|ins| {
        overlaps(ins.start_ms, ins.end_ms)
            && matches!(
                ins.position,
                WatermarkPosition::BottomLeft | WatermarkPosition::BottomRight
            )
    }) || story.cards.iter().any(|tc| {
        overlaps(tc.start_ms, tc.end_ms) && matches!(tc.card, CardSpec::LowerThird { .. })
    });
    let region = if story.compiled_scenes.is_empty() {
        story.output_region
    } else {
        Crop {
            x: 0,
            y: 0,
            width: story.output_width,
            height: story.output_height,
        }
    };
    let view_at = |ms| {
        let cam = evaluate_camera(&story.camera, ms, story.reduced_motion);
        View::from_camera(story.crop, cam, region.width, region.height)
    };
    let samples = |start: i64, end: i64| {
        let a = start.max(cap.start_ms) as f64;
        let b = end.min(cap.end_ms) as f64;
        [a, (a + b) * 0.5, b - 0.5]
            .into_iter()
            .filter(move |_| a < b)
    };
    let mut rects = Vec::new();
    let mut project = |r: crate::screenplay::Rect, ms| {
        let view = view_at(ms).positioned_in(region);
        rects.push(view.map_rect(r.x, r.y, r.width, r.height).map(|v| v as f32));
    };
    for spot in &story.spotlights {
        for ms in samples(spot.start_ms, spot.end_ms) {
            let mut r = spot.rect;
            if spot.follow_cursor {
                let Some(cursor) = track.sample_at(ms) else {
                    continue;
                };
                r.x = cursor.position[0] - r.width * 0.5;
                r.y = cursor.position[1] - r.height * 0.5;
            }
            project(r, ms);
        }
    }
    for hl in &story.highlights {
        for ms in samples(hl.start_ms, hl.end_ms) {
            project(hl.rect, ms);
        }
    }
    for lens in &story.magnifiers {
        for ms in samples(lens.start_ms, lens.end_ms) {
            let active: Vec<_> = story.magnifiers.iter().filter(|cue| cue.start_ms as f64 <= ms && ms < cue.end_ms as f64).copied().collect();
            if let Some(lens) = Lens::at(
                (region.width, region.height),
                view_at(ms),
                &active,
                track,
                ms,
                story.reduced_motion,
            ) {
                let [x, y, w, h] = lens.bounds();
                rects.push([x + region.x as f32, y + region.y as f32, w, h]);
            }
        }
    }
    // Protect genuine clicks even when the director chooses no spotlight.
    let events = &story.pointer_events;
    let first = events.partition_point(|ev| ev.at_ms() < cap.start_ms as f64);
    for event in events[first..]
        .iter()
        .take_while(|ev| ev.at_ms() < cap.end_ms as f64)
    {
        if matches!(
            event,
            MappedPointerEvent::Move { .. } | MappedPointerEvent::Scroll { .. }
        ) {
            continue;
        }
        let pad = region.width.min(region.height) as f32 * 0.045;
        let mut add = |at: f64, p: crate::screenplay::Point| {
            if at >= cap.start_ms as f64 && at < cap.end_ms as f64 {
                let [x, y] = view_at(at).positioned_in(region).map_point(p.x, p.y);
                rects.push([x as f32 - pad, y as f32 - pad, 2. * pad, 2. * pad]);
            }
        };
        add(event.at_ms(), event.position());
        if let MappedPointerEvent::DoubleClick { second_at_ms, second_position, .. } = event { add(*second_at_ms, *second_position); }
    }
    CaptionFocus {
        bottom_reserved,
        rects,
    }
}

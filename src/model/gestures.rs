//! Project input evidence from the recording clock into the edited timeline.
use super::{
    join_keys, map_source_to_story, normalize_modifier, Button, ClipSegment, Event,
    MappedInputEvent, MappedPointerEvent as Pointer, Platform, Point,
};
use crate::screenplay::PointerModifier;

pub(super) enum Cue {
    Click,
    Double(f64),
    Hold(f64),
    Drag(f64),
}

pub(super) struct Projection<'a> {
    pub clips: &'a [ClipSegment],
    pub events: &'a [Event],
    pub badges: bool,
    pub platform: Option<Platform>,
    pub pointer: &'a mut Vec<Pointer>,
    pub input: &'a mut Vec<MappedInputEvent>,
}

impl Projection<'_> {
    pub fn wheel(&mut self, ms: i64, position: Point, dx: i32, dy: i32, offsets: &[u32]) {
        // Retain individual native timestamps across edits. Each retained run
        // in a clip gets one label, even if it spans several detents.
        let (delta_x, delta_y) = if offsets.is_empty() {
            (dx, dy)
        } else {
            (dx.signum(), dy.signum())
        };
        let steps = delta_x.unsigned_abs() + delta_y.unsigned_abs();
        let direction = match (dx, dy) {
            (x, _) if x < 0 => "Left",
            (x, _) if x > 0 => "Right",
            (_, y) if y < 0 => "Up",
            _ => "Down",
        };
        let mut retained = Vec::new();
        for &offset in if offsets.is_empty() {
            &[0][..]
        } else {
            offsets
        } {
            let source_ms = ms + i64::from(offset);
            let Some(at_ms) = map_source_to_story(self.clips, source_ms) else {
                continue;
            };
            self.pointer.push(Pointer::Scroll {
                at_ms,
                source_ms,
                position,
                delta_x,
                delta_y,
            });
            if self.badges && steps > 0 {
                let clip = self.clips.partition_point(|c| c.source_end_ms <= source_ms);
                retained.push((clip, source_ms, at_ms));
            }
        }
        for burst in retained.chunk_by(|a, b| a.0 == b.0) {
            let (_, source_ms, start_ms) = burst[0];
            let label = format!("Wheel {direction} x{}", burst.len() * steps as usize);
            self.input.push(MappedInputEvent {
                start_ms,
                keys: vec![label.clone()],
                release_ms: None,
                second_at_ms: None,
                action: "mouse".into(),
                at_ms: start_ms.round() as i64,
                label,
                source_ms,
            });
        }
    }

    pub fn click(
        &mut self,
        ms: i64,
        position: Point,
        button: Button,
        modifiers: &[PointerModifier],
    ) {
        if let Some(at_ms) = map_source_to_story(self.clips, ms) {
            self.pointer.push(Pointer::Click {
                at_ms,
                source_ms: ms,
                position,
                button,
            });
            self.badge(ms, at_ms, button, modifiers, Cue::Click);
        }
    }

    pub fn double(
        &mut self,
        ms: i64,
        position: Point,
        button: Button,
        modifiers: &[PointerModifier],
        second: Option<(i64, Point)>,
    ) {
        let first = map_source_to_story(self.clips, ms);
        let next = second.and_then(|(t, _)| map_source_to_story(self.clips, t));
        // A cut removing either tap must never produce a phantom second click.
        if let Some((time, point)) = second {
            if first.is_none() || next.is_none() {
                self.click(ms, position, button, modifiers);
                self.click(time, point, button, modifiers);
                return;
            }
        }
        let Some(at_ms) = first else { return };
        let second_at_ms = next.unwrap_or(at_ms + 120.);
        let second_position = second.map_or(position, |(_, p)| p);
        self.pointer.push(Pointer::DoubleClick {
            at_ms,
            source_ms: ms,
            position,
            button,
            second_at_ms,
            second_position,
        });
        if let Some((source_ms, position)) = second {
            self.pointer.push(Pointer::Move {
                at_ms: second_at_ms,
                source_ms,
                position,
            });
        }
        self.badge(ms, at_ms, button, modifiers, Cue::Double(second_at_ms));
    }

    pub fn hold(
        &mut self,
        ms: i64,
        end: i64,
        position: Point,
        button: Button,
        modifiers: &[PointerModifier],
    ) {
        for clip in self.clips {
            let start = ms.max(clip.source_start_ms);
            let stop = end.min(clip.source_end_ms);
            if start >= stop {
                continue;
            }
            let at_ms = time(clip, start);
            let release_ms = time(clip, stop);
            self.pointer.push(Pointer::Hold {
                at_ms,
                source_ms: start,
                position,
                button,
                release_ms,
            });
            self.pointer.push(Pointer::Move {
                at_ms: release_ms,
                source_ms: stop,
                position,
            });
            self.badge(start, at_ms, button, modifiers, Cue::Hold(release_ms));
        }
    }

    pub fn drag(
        &mut self,
        press: i64,
        end: i64,
        from: Point,
        to: Point,
        button: Button,
        modifiers: &[PointerModifier],
    ) {
        let first = self.events.partition_point(|e| e.source_ms() <= press);
        let last = self.events.partition_point(|e| e.source_ms() < end);
        let path = &self.events[first..last];
        for clip in self.clips {
            let start = press.max(clip.source_start_ms);
            let stop = end.min(clip.source_end_ms);
            if start >= stop {
                continue;
            }
            let point_at = |t| boundary(path, t, (press, from), (end, to));
            let from = point_at(start);
            let to = point_at(stop);
            let press_ms = time(clip, start);
            let at_ms = time(clip, stop);
            self.pointer.push(Pointer::Move {
                at_ms: press_ms,
                source_ms: start,
                position: from,
            });
            self.pointer.push(Pointer::Drag {
                at_ms,
                source_ms: stop,
                from,
                to,
                button,
                press_ms: Some(press_ms),
            });
            self.badge(start, press_ms, button, modifiers, Cue::Drag(at_ms));
        }
    }

    pub fn badge(
        &mut self,
        source_ms: i64,
        start_ms: f64,
        button: Button,
        modifiers: &[PointerModifier],
        cue: Cue,
    ) {
        if !self.badges {
            return;
        }
        let (gesture, release_ms, second_at_ms) = match cue {
            Cue::Click => ("Click", None, None),
            Cue::Double(t) => ("Double", None, Some(t)),
            Cue::Hold(t) => ("Hold", Some(t), None),
            Cue::Drag(t) => ("Drag", Some(t), None),
        };
        let name = match button {
            Button::Left => "LMB",
            Button::Middle => "MMB",
            Button::Right => "RMB",
            Button::Back => "Back",
            Button::Forward => "Forward",
        };
        let platform = self.platform.unwrap_or(Platform::Windows);
        let mut keys: Vec<String> = modifiers
            .iter()
            .map(|m| {
                normalize_modifier(
                    platform,
                    match m {
                        PointerModifier::Ctrl => "Ctrl",
                        PointerModifier::Alt => "Alt",
                        PointerModifier::Shift => "Shift",
                        PointerModifier::Meta => "Meta",
                    },
                )
            })
            .collect();
        keys.push(format!("{name} {gesture}"));
        self.input.push(MappedInputEvent {
            second_at_ms,
            start_ms,
            release_ms,
            action: "mouse".into(),
            at_ms: start_ms.round() as i64,
            label: join_keys(platform, &keys),
            keys,
            source_ms,
        });
    }
}

fn time(clip: &ClipSegment, t: i64) -> f64 {
    clip.story_start_ms + (t - clip.source_start_ms) as f64 / clip.speed
}

// Sample the actual motion at a trim boundary instead of replaying a removed
// press or dragging all the way to a release outside the retained interval.
fn boundary(path: &[Event], t: i64, start: (i64, Point), end: (i64, Point)) -> Point {
    if t == start.0 {
        return start.1;
    }
    if t == end.0 {
        return end.1;
    }
    let knot = |e: &Event| match e {
        Event::Move {
            source_ms,
            position,
        } => Some((*source_ms, *position)),
        _ => None,
    };
    let i = path.partition_point(|e| e.source_ms() <= t);
    let (a, p) = path[..i].iter().rev().find_map(knot).unwrap_or(start);
    let (b, q) = path[i..].iter().find_map(knot).unwrap_or(end);
    let u = (t - a) as f64 / (b - a) as f64;
    Point {
        x: p.x + u * (q.x - p.x),
        y: p.y + u * (q.y - p.y),
    }
}

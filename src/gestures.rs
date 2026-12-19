//! Mouse gesture recognition shared by native samples and capture manifests.
//! All positions are encoded pixels and all times are source milliseconds.
use crate::screenplay::{Button, Event, Point, PointerModifier};

const HOLD_MS: i64 = 500;

#[derive(Clone, Copy)]
pub(crate) struct Thresholds {
    pub drag: [f64; 2],
    pub double_distance: [f64; 2],
    pub double_ms: i64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            drag: [5.; 2],
            double_distance: [5.; 2],
            double_ms: 350,
        }
    }
}

impl Thresholds {
    pub fn scaled(self, x: f64, y: f64) -> Self {
        let scale = |d: [f64; 2]| [(d[0] * x).max(1.), (d[1] * y).max(1.)];
        Self {
            drag: scale(self.drag),
            double_distance: scale(self.double_distance),
            ..self
        }
    }
}

struct Press {
    button: Button,
    at: i64,
    origin: Point,
    modifiers: Vec<PointerModifier>,
    dragging: bool,
}

pub(crate) struct Gestures {
    pub limits: Thresholds,
    presses: Vec<Press>,
    events: Vec<Event>,
    last_click: Option<usize>,
    last_sample: Option<(i64, Point)>,
}

impl Default for Gestures {
    fn default() -> Self {
        Self::new(Thresholds::default())
    }
}

fn within(a: Point, b: Point, limits: [f64; 2]) -> bool {
    (a.x - b.x).abs() < limits[0] && (a.y - b.y).abs() < limits[1]
}

impl Gestures {
    pub fn new(limits: Thresholds) -> Self {
        Self {
            limits,
            presses: Vec::new(),
            events: Vec::new(),
            last_click: None,
            last_sample: None,
        }
    }

    pub fn cancel(&mut self) {
        self.presses.clear();
        self.last_sample = None;
        self.last_click = None;
    }

    pub fn pressed(&self, button: Button) -> bool {
        self.presses.iter().any(|p| p.button == button)
    }

    pub fn is_down(&self) -> bool {
        !self.presses.is_empty()
    }

    pub fn down(&mut self, at: i64, pos: Point, button: Button, modifiers: Vec<PointerModifier>) {
        if self.pressed(button) {
            return;
        }
        if self.is_down() {
            self.last_click = None;
        }
        self.move_to(at, pos);
        self.presses.push(Press {
            button,
            at,
            origin: pos,
            modifiers,
            dragging: false,
        });
    }

    pub fn move_to(&mut self, at: i64, pos: Point) {
        for press in &mut self.presses {
            press.dragging |= !within(press.origin, pos, self.limits.drag);
        }
        if let Some((prev_ms, prev)) = self.last_sample {
            if prev == pos {
                self.last_sample = Some((at, pos));
                return;
            }
            // Keep the end of a stationary hold. Otherwise interpolation
            // spreads a short movement over the entire preceding pause.
            if self.is_down()
                && self
                    .events
                    .last()
                    .is_some_and(|e| prev_ms.saturating_sub(e.source_ms()) > 45)
            {
                self.events.push(Event::Move {
                    source_ms: prev_ms,
                    position: prev,
                });
            }
        }
        self.events.push(Event::Move {
            source_ms: at,
            position: pos,
        });
        self.last_sample = Some((at, pos));
    }

    pub fn up(&mut self, at: i64, pos: Point, button: Button, inside: bool) {
        let Some(index) = self.presses.iter().position(|p| p.button == button) else {
            self.last_click = None;
            return;
        };
        self.move_to(at, pos);
        let press = self.presses.remove(index);
        let elapsed = at - press.at;
        if press.dragging && elapsed > 0 {
            self.last_click = None;
            self.events.push(Event::Drag {
                source_ms: at,
                from: press.origin,
                to: pos,
                button,
                press_ms: Some(press.at),
                modifiers: press.modifiers,
            });
        } else if !inside {
            self.last_click = None;
        } else if elapsed >= HOLD_MS {
            self.last_click = None;
            self.events.push(Event::Hold {
                source_ms: press.at,
                duration_ms: elapsed as u32,
                position: press.origin,
                button,
                modifiers: press.modifiers,
            });
        } else {
            self.click(press.at, press.origin, button, press.modifiers);
        }
    }

    pub fn click(&mut self, at: i64, pos: Point, button: Button, modifiers: Vec<PointerModifier>) {
        if let Some(index) = self.last_click.take() {
            if let Event::Click {
                source_ms,
                position,
                button: prev,
                modifiers: keys,
            } = &self.events[index]
            {
                let interval = at - source_ms;
                if *prev == button
                    && *keys == modifiers
                    && (1..=self.limits.double_ms).contains(&interval)
                    && within(*position, pos, self.limits.double_distance)
                {
                    self.events[index] = Event::DoubleClick {
                        source_ms: *source_ms,
                        position: *position,
                        button,
                        modifiers,
                        interval_ms: Some(interval as u32),
                        second_position: Some(pos),
                    };
                    return;
                }
            }
        }
        self.last_click = Some(self.events.len());
        self.events.push(Event::Click {
            source_ms: at,
            position: pos,
            button,
            modifiers,
        });
    }

    pub fn finish(mut self, end: i64) -> Vec<serde_json::Value> {
        // A take can end mid-gesture. Retain the observed span without
        // fabricating a click from an incomplete tap.
        let cutoff = end.saturating_sub(1);
        if let Some((_, pos)) = self.last_sample {
            for press in std::mem::take(&mut self.presses) {
                if press.at >= cutoff {
                    continue;
                }
                if press.dragging {
                    self.events.push(Event::Drag {
                        source_ms: cutoff,
                        press_ms: Some(press.at),
                        from: press.origin,
                        to: pos,
                        button: press.button,
                        modifiers: press.modifiers,
                    });
                } else if end - press.at >= HOLD_MS {
                    self.events.push(Event::Hold {
                        source_ms: press.at,
                        duration_ms: (end - press.at) as u32,
                        position: press.origin,
                        button: press.button,
                        modifiers: press.modifiers,
                    });
                }
            }
        }
        self.events.retain(|e| e.source_ms() < end);
        for e in &mut self.events {
            match e {
                Event::DoubleClick {
                    source_ms,
                    position,
                    button,
                    modifiers,
                    interval_ms: Some(gap),
                    ..
                } if source_ms.saturating_add(i64::from(*gap)) >= end => {
                    *e = Event::Click {
                        source_ms: *source_ms,
                        position: *position,
                        button: *button,
                        modifiers: std::mem::take(modifiers),
                    };
                }
                Event::Hold {
                    source_ms,
                    duration_ms,
                    ..
                } => {
                    *duration_ms = (end - *source_ms).min(i64::from(*duration_ms)) as u32;
                }
                _ => {}
            }
        }
        self.events.sort_by_key(Event::source_ms);
        self.events
            .into_iter()
            .map(|e| serde_json::to_value(e).expect("finite sampled coordinates"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn point(x: f64) -> Point {
        Point { x, y: 70. }
    }

    #[test]
    fn matching_presses_preserve_order_timing_and_modifiers() {
        let mut g = Gestures::default();
        for (start, x, button, keys) in [
            (100, 20., Button::Right, vec![PointerModifier::Ctrl]),
            (412, 21., Button::Right, vec![PointerModifier::Ctrl]),
            (540, 22., Button::Right, vec![PointerModifier::Ctrl]),
            (640, 22., Button::Right, vec![]),
            (740, 22., Button::Middle, vec![]),
            (820, 22., Button::Back, vec![]),
            (920, 22., Button::Forward, vec![]),
        ] {
            g.down(start, point(x), button, keys);
            g.up(start + 40, point(x), button, true);
        }
        let events: Vec<_> = g
            .finish(1200)
            .into_iter()
            .filter(|e| e["type"] != "move")
            .collect();
        assert_eq!(events.len(), 6);
        assert_eq!(events[0]["type"], "double_click");
        assert_eq!(events[0]["interval_ms"], 312);
        assert_eq!(events[0]["second_position"]["x"], 21.);
        assert_eq!(events[0]["modifiers"], json!(["ctrl"]));
        assert!(events[1..].iter().all(|e| e["type"] == "click"));
    }

    #[test]
    fn a_held_secondary_button_is_independent_from_an_overlapping_click() {
        let mut g = Gestures::default();
        g.down(100, point(20.), Button::Middle, vec![PointerModifier::Alt]);
        g.down(710, point(20.), Button::Right, vec![]);
        g.up(765, point(20.), Button::Right, true);
        g.up(920, point(20.), Button::Middle, true);
        let events = g.finish(1000);
        assert_eq!(events[1]["type"], "hold");
        assert_eq!(events[1]["duration_ms"], 820);
        assert_eq!(events[2]["button"], "right");
        assert_eq!(events[2]["source_ms"], 710);
    }

    #[test]
    fn recording_end_keeps_held_evidence_and_drops_unfinished_taps() {
        let mut g = Gestures::default();
        g.down(50, point(5.), Button::Right, vec![]);
        g.down(600, point(5.), Button::Left, vec![]);
        let events = g.finish(650);
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["duration_ms"], 600);
        let mut g = Gestures::default();
        g.click(10, point(1.), Button::Left, vec![]);
        g.click(150, point(1.), Button::Left, vec![]);
        assert_eq!(g.finish(120)[0]["type"], "click");
    }
}

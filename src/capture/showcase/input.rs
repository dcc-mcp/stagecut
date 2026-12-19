//! Import only the bounded actions acknowledged by an exact-window DCC-CUA
//! recorder. A missing legacy sidecar never licenses inferred input.
use super::*;
use crate::screenplay::{Button, Event, Point, PointerModifier};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Metadata {
    schema: String,
    path: PathBuf,
    sha256: String,
    clock: String,
    records: usize,
    samples: usize,
    finalized: bool,
    truncated: bool,
}

#[derive(Deserialize)]
struct Binding {
    process_id: u32,
    window_handle: u64,
}

#[derive(Deserialize)]
struct Frame {
    captured_at_ms: u64,
    source_width: u32,
    source_height: u32,
    capture_provenance: Binding,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    unix_ms: u64,
    position: Option<[u32; 2]>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Click,
    DoubleClick,
    Drag,
    Scroll,
    Shortcut,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    kind: Kind,
    process_id: u32,
    window_handle: u64,
    source_size: [u32; 2],
    button: Option<Button>,
    modifiers: Vec<PointerModifier>,
    key: Option<String>,
    lines: Option<[i32; 2]>,
    samples: Vec<Sample>,
}

pub(super) struct Timeline {
    actions: std::collections::VecDeque<Action>,
    // Changes in absolute clock origin (including pause/resume) must never
    // silently attach an operation to an unrelated clip.
    previous_time: Option<u64>,
    first: Option<Frame>,
    pub records: usize,
    pub samples: usize,
}

impl Timeline {
    pub fn open(dir: &Path, meta: &Metadata) -> Result<Self> {
        ensure!(
            meta.schema == "dcc-cua-native-input-v1"
                && meta.clock == "unix_ms"
                && meta.finalized
                && !meta.truncated,
            "Unsupported or incomplete DCC-CUA input timeline"
        );
        ensure!(
            meta.samples <= 100_000 && meta.records <= meta.samples,
            "Invalid CUA input counts"
        );
        let path = sibling(dir, &meta.path, ".input.jsonl")?;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 16 * 1024 * 1024
                && format!("{:x}", Sha256::digest(&bytes)) == meta.sha256,
            "CUA input timeline checksum or length mismatch"
        );
        let mut actions = std::collections::VecDeque::new();
        let mut count = 0;
        let mut last = 0;
        for line in std::str::from_utf8(&bytes)?.lines() {
            let action: Action = serde_json::from_str(line).context("Invalid CUA native action")?;
            ensure!(
                !action.samples.is_empty() && action.samples.len() <= 204,
                "Invalid native action sample count"
            );
            for sample in &action.samples {
                ensure!(sample.unix_ms >= last, "Non-monotonic CUA input clock");
                last = sample.unix_ms;
            }
            count += action.samples.len();
            actions.push_back(action);
        }
        ensure!(
            count == meta.samples && actions.len() == meta.records,
            "CUA input count mismatch"
        );
        Ok(Self {
            actions,
            previous_time: None,
            first: None,
            records: meta.records,
            samples: count,
        })
    }

    pub fn segment(&mut self, segment: &Segment, raw_frame: &[u8]) -> Result<Vec<Event>> {
        let frame: Frame = serde_json::from_slice(raw_frame)
            .context("Missing native CUA frame clock or binding")?;
        ensure!(
            frame.source_width > 0
                && frame.source_height > 0
                && frame.capture_provenance.process_id > 0
                && frame.capture_provenance.window_handle > 0,
            "Invalid CUA input geometry"
        );
        let start = frame.captured_at_ms;
        ensure!(
            self.previous_time.is_none_or(|end| start >= end),
            "Overlapping CUA source clocks"
        );
        let end = start
            .checked_add(segment.duration_ms as u64)
            .context("CUA capture clock overflow")?;
        self.previous_time = Some(end);
        let mut events = Vec::new();
        while self
            .actions
            .front()
            .is_some_and(|a| a.samples[0].unix_ms < end)
        {
            let action = self.actions.pop_front().unwrap();
            ensure!(
                action.samples[0].unix_ms >= start && action.samples.last().unwrap().unix_ms < end,
                "CUA input outside capture or across pause"
            );
            action.append(&mut events, &frame, segment)?;
        }
        self.first = Some(frame);
        Ok(events)
    }

    pub fn verify_frame(&self, raw: &[u8], pts: f64) -> Result<()> {
        let first = self.first.as_ref().context("Missing native clock origin")?;
        let frame: Frame = serde_json::from_slice(raw)?;
        ensure!(
            frame.source_width == first.source_width
                && frame.source_height == first.source_height
                && frame.capture_provenance.process_id == first.capture_provenance.process_id
                && frame.capture_provenance.window_handle == first.capture_provenance.window_handle
                && (frame.captured_at_ms as f64 - first.captured_at_ms as f64 - pts).abs() <= 2.0,
            "Native input clock or window changed during segment"
        );
        Ok(())
    }

    pub fn finish(&self) -> Result<()> {
        ensure!(self.actions.is_empty(), "CUA input after finalized media");
        Ok(())
    }
}

impl Action {
    fn append(self, out: &mut Vec<Event>, frame: &Frame, seg: &Segment) -> Result<()> {
        ensure!(
            self.process_id == frame.capture_provenance.process_id
                && self.window_handle == frame.capture_provenance.window_handle
                && self.source_size == [frame.source_width, frame.source_height],
            "CUA input target or source geometry mismatch"
        );
        let time = |s: &Sample| (s.unix_ms - frame.captured_at_ms) as i64;
        let point = |s: &Sample| -> Result<Point> {
            let [x, y] = s.position.context("Missing CUA pointer position")?;
            ensure!(
                x < frame.source_width && y < frame.source_height,
                "CUA pointer outside exact window"
            );
            Ok(Point {
                x: x as f64 * seg.width as f64 / frame.source_width as f64,
                y: y as f64 * seg.height as f64 / frame.source_height as f64,
            })
        };
        let first = &self.samples[0];
        let last = self.samples.last().unwrap();
        let source_ms = time(first);
        let elapsed = u32::try_from(time(last) - source_ms)?;
        let modifiers = self.modifiers;
        ensure!(
            modifiers.len() <= 3
                && modifiers
                    .iter()
                    .enumerate()
                    .all(|(i, k)| !modifiers[..i].contains(k)),
            "Invalid CUA modifiers"
        );
        ensure!(
            (self.kind == Kind::Shortcut) == self.key.is_some()
                && (self.kind == Kind::Scroll) == self.lines.is_some()
                && matches!(self.kind, Kind::Click | Kind::DoubleClick | Kind::Drag)
                    == self.button.is_some(),
            "Inconsistent CUA input fields"
        );
        match self.kind {
            Kind::Click => {
                ensure!(self.samples.len() == 1, "Invalid click batch");
                out.push(Event::Click {
                    source_ms,
                    position: point(first)?,
                    button: self.button.unwrap(),
                    modifiers,
                });
            }
            Kind::DoubleClick => {
                ensure!(
                    self.samples.len() == 2 && elapsed > 0,
                    "Invalid double-click batch"
                );
                out.push(Event::DoubleClick {
                    source_ms,
                    position: point(first)?,
                    button: self.button.unwrap(),
                    modifiers,
                    interval_ms: Some(elapsed),
                    second_position: Some(point(last)?),
                });
            }
            Kind::Drag => {
                ensure!(self.samples.len() >= 3 && elapsed > 0, "Invalid drag batch");
                for s in &self.samples[..self.samples.len() - 1] {
                    out.push(Event::Move {
                        source_ms: time(s),
                        position: point(s)?,
                    });
                }
                out.push(Event::Drag {
                    source_ms: time(last),
                    press_ms: Some(source_ms),
                    from: point(first)?,
                    to: point(last)?,
                    button: self.button.unwrap(),
                    modifiers,
                });
            }
            Kind::Scroll => {
                let [x, y] = self.lines.unwrap();
                ensure!(
                    matches!((x,y),(n,0)|(0,n) if (1..=12).contains(&n.unsigned_abs()))
                        && self.samples.len() == (x.unsigned_abs() + y.unsigned_abs()) as usize
                        && self.samples.iter().all(|s| s.position == first.position)
                        && modifiers.is_empty(),
                    "Invalid CUA wheel batch"
                );
                out.push(Event::Scroll {
                    source_ms,
                    position: point(first)?,
                    delta_x: x,
                    delta_y: y,
                    step_offsets_ms: self
                        .samples
                        .iter()
                        .map(|s| (time(s) - source_ms) as u32)
                        .collect(),
                });
            }
            Kind::Shortcut => {
                let key = self.key.unwrap();
                ensure!(
                    self.samples.len() <= 2
                        && self.samples.iter().all(|s| s.position.is_none())
                        && (matches!(
                            key.as_str(),
                            "SPACE"
                                | "TAB"
                                | "ENTER"
                                | "ESC"
                                | "ESCAPE"
                                | "LEFT"
                                | "RIGHT"
                                | "UP"
                                | "DOWN"
                                | "HOME"
                                | "END"
                        ) || (modifiers
                            .iter()
                            .any(|m| matches!(m, PointerModifier::Ctrl | PointerModifier::Alt))
                            && key.len() == 1
                            && key.as_bytes()[0].is_ascii_uppercase())),
                    "Unsupported CUA shortcut"
                );
                let modifiers = modifiers.iter().map(|m| format!("{m:?}")).collect();
                out.push(Event::Shortcut {
                    source_ms,
                    key,
                    modifiers,
                    duration_ms: (elapsed > 0).then_some(elapsed),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn segment() -> Segment {
        serde_json::from_value(
            json!({"index":0,"path":"sample.mp4","start_ms":0,"duration_ms":1200,
            "frames":12,"width":960,"height":540,"fps":10,"finalized":true}),
        )
        .unwrap()
    }
    fn origin() -> Vec<u8> {
        serde_json::to_vec(
            &json!({"captured_at_ms":10000,"source_width":1920,"source_height":1080,
          "capture_provenance":{"process_id":42,"window_handle":56}}),
        )
        .unwrap()
    }
    fn make(kind: &str, times: &[u64]) -> serde_json::Value {
        json!({"kind":kind,"process_id":42,"window_handle":56,"source_size":[1920,1080],
        "modifiers":[],"button":"left","samples":times.iter().map(|t|json!({"unix_ms":10000+t,"position":[120,80]})).collect::<Vec<_>>()})
    }
    fn read(actions: &[serde_json::Value]) -> Result<Vec<Event>> {
        let dir = tempfile::tempdir()?;
        let mut bytes = Vec::new();
        let mut samples = 0;
        for a in actions {
            bytes.extend(serde_json::to_vec(a)?);
            bytes.push(b'\n');
            samples += a["samples"].as_array().unwrap().len();
        }
        let path = dir.path().join("sample.input.jsonl");
        fs::write(&path, &bytes)?;
        let meta = Metadata {
            schema: "dcc-cua-native-input-v1".into(),
            clock: "unix_ms".into(),
            path,
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            records: actions.len(),
            samples,
            finalized: true,
            truncated: false,
        };
        let mut timeline = Timeline::open(&dir.path().canonicalize()?, &meta)?;
        let result = timeline.segment(&segment(), &origin())?;
        timeline.verify_frame(&origin(), 0.)?;
        assert!(timeline.verify_frame(&origin(), 110.).is_err());
        timeline.finish()?;
        Ok(result)
    }
    #[test]
    fn native_clock_dpi_and_measured_batches() {
        let mut drag = make("drag", &[350, 420, 540, 545]);
        drag["button"] = json!("middle");
        drag["samples"][1]["position"] = json!([394, 240]);
        let mut wheel = make("scroll", &[600, 603, 607]);
        wheel["button"] = Value::Null;
        wheel["lines"] = json!([0, -3]);
        let mut chord = make("shortcut", &[710, 830]);
        chord["key"] = json!("A");
        chord["modifiers"] = json!(["alt"]);
        chord["button"] = Value::Null;
        chord["samples"][0]["position"] = Value::Null;
        chord["samples"][1]["position"] = Value::Null;
        let events = serde_json::to_value(
            read(&[
                make("click", &[10]),
                make("double_click", &[130, 217]),
                drag,
                wheel,
                chord,
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(events[0]["source_ms"], 10);
        assert_eq!(events[0]["position"]["x"], 60.);
        assert_eq!(events[1]["interval_ms"], 87);
        assert_eq!(events[3]["position"]["x"], 197.);
        assert_eq!(events[5]["press_ms"], 350);
        assert_eq!(events[5]["button"], "middle");
        assert_eq!(events[6]["delta_y"], -3);
        assert_eq!(events[6]["step_offsets_ms"], json!([0, 3, 7]));
        assert_eq!(events[7]["duration_ms"], 120);
    }
    #[test]
    fn rejects_unbound_truncated_or_unsafe_actions() {
        for (field, value) in [
            ("process_id", json!(7)),
            ("window_handle", json!(90)),
            ("source_size", json!([111, 55])),
            ("kind", json!("type")),
            ("text", json!("unrecognized")),
        ] {
            let mut a = make("click", &[34]);
            a[field] = value;
            assert!(read(&[a]).is_err());
        }
        assert!(read(&[make("click", &[1201])]).is_err());
        assert!(read(&[make("drag", &[50, 20, 90])]).is_err());
        assert!(read(&[make("double_click", &[500, 1500])]).is_err());
        let mut outside = make("click", &[300]);
        outside["samples"][0]["position"] = json!([1920, 100]);
        assert!(read(&[outside]).is_err());
    }
}

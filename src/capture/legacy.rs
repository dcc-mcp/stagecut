//! Compatibility for the original capture.mjs manifest with relative times.
use super::{Button, Frame, Manifest, Pointer, Viewport};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    version: u32,
    viewport: Viewport,
    frames: Vec<Sample>,
    pointer: Vec<Marker>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    file: String,
    time_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    time_ms: u64,
    kind: String,
    x: f64,
    y: f64,
    button: Option<Button>,
}

pub(super) fn parse(text: &str, fps: u32) -> Option<Manifest> {
    let mut capture: Capture = serde_json::from_str(text).ok()?;
    if capture.version != 1 {
        return None;
    }
    // The old writer appended each frame after its asynchronous ACK.
    capture.frames.sort_by_key(|f| f.time_ms);
    // No stop time was recorded. Keep the final observation for one output tick.
    let last = capture
        .frames
        .last()?
        .time_ms
        .max(capture.pointer.last().map_or(0, |e| e.time_ms));
    let frames = capture
        .frames
        .into_iter()
        .map(|f| Frame {
            file: f.file,
            epoch_seconds: f.time_ms as f64 / 1000.,
            metadata: None,
        })
        .collect();
    let events = capture
        .pointer
        .into_iter()
        .map(|e| Pointer {
            modifiers: Vec::new(),
            epoch_seconds: e.time_ms as f64 / 1000.,
            x: e.x,
            y: e.y,
            kind: if e.kind == "move" {
                "pointermove".into()
            } else {
                e.kind
            },
            button: e.button.map(|b| match b {
                Button::Left => 0,
                Button::Middle => 1,
                Button::Right => 2,
                Button::Back => 3,
                Button::Forward => 4,
            }),
        })
        .collect();
    Some(Manifest {
        source: Some("cdp-legacy-inferred-stop".into()),
        viewport: Some(capture.viewport),
        frames,
        events,
        stop_epoch_seconds: last as f64 / 1000. + 1. / fps as f64,
    })
}

#[test]
fn relative_manifest_keeps_button_scale_and_final_event() {
    let raw = r#"{
        "version":1, "viewport":{"width":100,"height":50,"deviceScaleFactor":2},
        "frames":[{"file":"b.png","timeMs":60},{"file":"a.png","timeMs":20}],
        "pointer":[{"kind":"move","timeMs":20,"x":10,"y":5},
                   {"kind":"click","button":"right","timeMs":100,"x":20,"y":10}]
    }"#;
    let capture = parse(raw, 25).unwrap();
    assert_eq!(capture.frames[0].file, "a.png");
    assert!((capture.stop_epoch_seconds - 0.14).abs() < 1e-9);
    let events = super::normalize_events(
        &capture.events,
        capture.frames[0].epoch_seconds,
        capture.stop_epoch_seconds,
        2.,
        2.,
        200,
        100,
    )
    .unwrap();
    assert_eq!(events[0]["type"], "move");
    assert_eq!(events[1]["source_ms"], 80);
    assert_eq!(events[1]["position"]["x"], 40.);
    assert_eq!(events[1]["button"], "right");
    assert!(parse(&raw.replace("\"version\":1", "\"version\":2"), 25).is_none());
}

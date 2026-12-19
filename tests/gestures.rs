use serde_json::{json, Value};
use stagecut::{media::VideoInfo, model::CompiledStory, motion::CursorTrack, screenplay::Button};
use std::path::Path;

fn story(events: Value, clips: Value) -> anyhow::Result<CompiledStory> {
    let doc = json!({
        "version":1, "recording":{"path":"gestures.mp4","platform":"windows","events":events},
        "edit":{"clips":clips, "style":{"mouse_badges":true,"shortcut_style":"keycaps","cursor_idle_ms":220},
            "camera_auto":{"zoom":2.0}},
        "render":{"width":1000,"height":600}
    });
    let sp = serde_json::from_value(doc)?;
    CompiledStory::compile(
        &sp,
        Path::new("test.json"),
        &VideoInfo {
            width: 1000,
            height: 600,
            duration_ms: 5000.,
            fps: 60.,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        },
    )
}

fn full() -> Value {
    json!([{"start_ms":0,"end_ms":5000}])
}

#[test]
fn timed_double_click_survives_speed_change_and_each_cut_without_phantom_taps() {
    let events = json!([{"type":"double_click","source_ms":500,"interval_ms":310,"button":"right",
     "position":{"x":100,"y":150},"second_position":{"x":103,"y":149},"modifiers":["ctrl"]}]);
    let s = story(
        events.clone(),
        json!([{"start_ms":100,"end_ms":2000,"speed":2}]),
    )
    .unwrap();
    let track = CursorTrack::build(&s);
    assert_eq!(s.input_events[0].keys, vec!["Ctrl", "RMB Double"]);
    assert_eq!(s.input_events[0].second_at_ms, Some(355.));
    assert_eq!(track.click_ripples_at(354.).len(), 1);
    let pulses = track.click_ripples_at(355.);
    assert_eq!(pulses.len(), 2);
    assert_eq!(pulses[1].position, [103., 149.]);
    assert!(pulses[1].secondary);
    assert_eq!(pulses[1].button, Button::Right);
    assert!(track.click_scale_at(420.) < 0.8);
    for (start, end, at, x) in [(0, 700, 500., 100.), (700, 1600, 110., 103.)] {
        let cut = story(events.clone(), json!([{"start_ms":start,"end_ms":end}])).unwrap();
        let pulses = CursorTrack::build(&cut).click_ripples_at(at + 200.);
        assert_eq!(pulses.len(), 1);
        assert_eq!(pulses[0].position[0], x);
        assert_eq!(cut.input_events[0].keys, vec!["Ctrl", "RMB Click"]);
    }
}

#[test]
fn stationary_hold_stays_down_and_visible_until_release_without_click_or_drag() {
    let s = story(
        json!([{"type":"hold","source_ms":500,"duration_ms":2400,
      "position":{"x":240,"y":180},"button":"right","modifiers":["shift"]}]),
        full(),
    )
    .unwrap();
    let track = CursorTrack::build(&s);
    assert_eq!(s.input_events[0].release_ms, Some(2900.));
    assert_eq!(s.input_events[0].keys, vec!["Shift", "RMB Hold"]);
    assert_eq!(track.opacity_at(2400.), 1.);
    assert!(track.click_ripples_at(520.).is_empty());
    assert!(track.active_drag_at(520., [240., 180.]).is_none());
    assert_eq!(track.click_scale_at(2899.), 0.86);
    assert_eq!(track.click_scale_at(2900.), 1.);
    assert_eq!(track.opacity_at(3500.), 0.);
    assert!(s.camera.iter().all(|k| k.zoom == 1.));
}

fn bent(button: &str) -> Value {
    json!([
  {"type":"move","source_ms":500,"position":{"x":100,"y":200}},
  {"type":"move","source_ms":1000,"position":{"x":100,"y":200}},
  {"type":"move","source_ms":1500,"position":{"x":900,"y":200}},
  {"type":"shortcut","source_ms":1600,"key":"W","modifiers":["ctrl"],"duration_ms":300},
  {"type":"move","source_ms":2000,"position":{"x":900,"y":500}},
  {"type":"drag","press_ms":500,"source_ms":2500,"from":{"x":100,"y":200},
    "to":{"x":100,"y":200},"button":button,"modifiers":["alt"]}])
}

#[test]
fn middle_and_right_drags_keep_turns_and_pauses_without_a_second_camera_move() {
    for (name, button) in [("middle", Button::Middle), ("right", Button::Right)] {
        let s = story(bent(name), full()).unwrap();
        let track = CursorTrack::build(&s);
        assert!(s.camera.iter().all(|k| k.zoom == 1.));
        for (t, p) in [
            (900., [100., 200.]),
            (1250., [500., 200.]),
            (1750., [900., 350.]),
            (2250., [500., 350.]),
        ] {
            assert_eq!(track.sample_at(t).unwrap().position, p);
            let active = track.active_drag_at(t, p).unwrap();
            assert_eq!(active.from, [100., 200.]);
            assert_eq!(active.button, button);
            assert_eq!(track.opacity_at(t), 1.);
        }
        assert!(track.active_drag_at(2500., [100., 200.]).is_none());
        assert!(track.click_ripples_at(2500.).is_empty());
        assert_eq!(s.input_events[0].start_ms, 500.);
        assert_eq!(s.input_events[0].release_ms, Some(2500.));
        assert_eq!(s.input_events[0].keys[0], "Alt");
    }
}

#[test]
fn framing_a_loop_includes_the_farthest_retained_sample() {
    let s = story(bent("left"), full()).unwrap();
    let cam = stagecut::motion::evaluate_camera(&s.camera, 1500., false);
    let v = stagecut::scaling::View::from_camera(s.crop, cam, 1000, 600);
    for (x, y) in [(100., 200.), (900., 200.), (900., 500.)] {
        let [a, b] = v.map_point(x, y);
        assert!((0.0..=1000.).contains(&a) && (0.0..=600.).contains(&b));
    }
}

#[test]
fn cuts_interpolate_boundary_positions_and_split_the_button_span() {
    let s = story(
        bent("middle"),
        json!([
           {"start_ms":1250,"end_ms":1500,"speed":2},{"start_ms":1750,"end_ms":2250}
        ]),
    )
    .unwrap();
    let track = CursorTrack::build(&s);
    assert_eq!(track.sample_at(0.).unwrap().position, [500., 200.]);
    assert_eq!(track.sample_at(125.).unwrap().position, [900., 350.]);
    assert_eq!(track.sample_at(625.).unwrap().position, [500., 350.]);
    let spans: Vec<_> = s
        .input_events
        .iter()
        .filter(|e| e.action == "mouse")
        .collect();
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].release_ms, Some(125.));
    assert_eq!(spans[1].start_ms, 125.);
    assert_eq!(spans[1].release_ms, Some(625.));
    let shortcut = s
        .input_events
        .iter()
        .find(|e| e.action == "press_key")
        .unwrap();
    assert_eq!((shortcut.start_ms, shortcut.release_ms), (125., Some(275.)));
}

#[test]
fn native_wheel_offsets_respect_cuts_and_reject_invented_steps() {
    let mut wheel = json!({"type":"scroll","source_ms":300,"position":{"x":120,"y":110},
        "delta_y":-3,"step_offsets_ms":[0,110,240]});
    let s = story(
        json!([wheel.clone()]),
        json!([
            {"start_ms":0,"end_ms":370},{"start_ms":500,"end_ms":800}
        ]),
    )
    .unwrap();
    assert_eq!(s.pointer_events.len(), 2);
    assert_eq!(s.pointer_events[1].at_ms(), 410.);
    assert_eq!(s.input_events.len(), 2);
    assert!(s.input_events.iter().all(|e| e.label == "Wheel Up x1"));
    for invalid in [
        json!([0, 100]),
        json!([0, 250, 110]),
        json!([10, 50, 100]),
        json!([0, 120, 6000]),
    ] {
        wheel["step_offsets_ms"] = invalid;
        assert!(story(json!([wheel.clone()]), full()).is_err());
    }
}

#[test]
fn synthetic_cross_panel_travel_never_goes_backwards_or_leaves_the_view() {
    let s = story(
        json!([
            {"type":"click","source_ms":200,"position":{"x":1,"y":2}},
            {"type":"click","source_ms":2000,"position":{"x":995,"y":6}},
            {"type":"click","source_ms":3500,"position":{"x":8,"y":593}}
        ]),
        full(),
    )
    .unwrap();
    let track = CursorTrack::build(&s);
    for (start, end) in [(200, 2000), (2000, 3500)] {
        let a = track.sample_at(start as f64).unwrap().position;
        let b = track.sample_at(end as f64).unwrap().position;
        let mut previous = 0.;
        for t in start..=end {
            let sample = track.sample_at(t as f64).unwrap();
            let [x, y] = sample.position;
            let projection = (x - a[0]) * (b[0] - a[0]) + (y - a[1]) * (b[1] - a[1]);
            assert!(projection + 1e-8 >= previous);
            assert!((0.0..=1000.).contains(&x) && (0.0..=600.).contains(&y));
            assert!(sample.rotation.abs() <= 10.);
            previous = projection;
        }
    }
}

#[test]
fn uneven_dense_samples_keep_their_timestamps_and_never_overshoot_the_corner() {
    let events = json!([
       {"type":"move","source_ms":100,"position":{"x":10,"y":5}},
       {"type":"move","source_ms":112,"position":{"x":110,"y":5}},
       {"type":"move","source_ms":194,"position":{"x":111,"y":6}},
       {"type":"move","source_ms":212,"position":{"x":94,"y":96}}
    ]);
    let s = story(events, full()).unwrap();
    let t = CursorTrack::build(&s);
    assert_eq!(t.sample_at(112.).unwrap().position, [110., 5.]);
    assert_eq!(t.sample_at(194.).unwrap().position, [111., 6.]);
    let mut prev = [110., 5.];
    for i in 112..=194 {
        let [x, y] = t.sample_at(i as f64).unwrap().position;
        assert!((prev[0]..=111.).contains(&x) && (prev[1]..=6.).contains(&y));
        prev = [x, y];
    }
}

#[test]
fn invalid_press_and_second_click_times_are_rejected() {
    for event in [
        json!({"type":"drag","press_ms":501,"source_ms":500,"from":{"x":20,"y":30},"to":{"x":30,"y":40}}),
        json!({"type":"double_click","interval_ms":0,"source_ms":100,"position":{"x":10,"y":20}}),
        json!({"type":"double_click","interval_ms":300,"source_ms":4900,"position":{"x":10,"y":20}}),
        json!({"type":"hold","duration_ms":0,"source_ms":500,"position":{"x":20,"y":30}}),
        json!({"type":"hold","duration_ms":800,"source_ms":500,"position":{"x":20,"y":30},"modifiers":["arbitrary"]}),
    ] {
        assert!(story(json!([event]), full()).is_err());
    }
}

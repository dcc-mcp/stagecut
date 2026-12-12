use std::fs;
use std::path::Path;

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::annotation::annotate_screenshot;
use stagecut::compositor::Compositor;
use stagecut::media::VideoInfo;
use stagecut::model::CompiledStory;
use stagecut::screenplay::Screenplay;
use tempfile::tempdir;

fn script() -> Value {
    json!({
        "version":1,
        "recording":{"path":"test.mp4"},
        "edit":{"clips":[{"start_ms":0,"end_ms":1000}],"cover":{"at_ms":0}},
        "render":{"width":320,"height":180}
    })
}

fn compile(data: Value, path: &Path) -> anyhow::Result<CompiledStory> {
    let sp: Screenplay = serde_json::from_value(data)?;
    let info = VideoInfo {
        width: 320,
        height: 180,
        duration_ms: 1000.0,
        fps: 30.0,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    CompiledStory::compile(&sp, path, &info)
}

fn story(data: Value) -> CompiledStory {
    compile(data, Path::new("story.json")).unwrap()
}

fn stripes() -> RgbaImage {
    RgbaImage::from_fn(320, 180, |x, _| {
        let v = if x % 2 == 0 { 240 } else { 0 };
        Rgba([v, v, v, 255])
    })
}

#[test]
fn spotlights_share_a_background_and_fade_only_outside() {
    let src = stripes();
    let mut data = script();
    data["edit"]["spotlights"] = json!([
        {"start_ms":100,"end_ms":900,"rect":{"x":40,"y":30,"width":80,"height":80},
         "shape":"ellipse","dim":0.5,"blur":12,"feather":0},
        {"start_ms":100,"end_ms":900,"rect":{"x":200,"y":30,"width":80,"height":80},
         "dim":0.5,"blur":12,"feather":0}
    ]);
    let s = story(data);
    let c = Compositor::new(&s);
    let frame = |t| c.compose_frame(&s, &src, t);
    assert_eq!(frame(100.0), src);
    assert_eq!(frame(900.0), src);
    let mid = frame(500.0);
    for x in [80, 240] {
        assert_eq!(mid[(x, 70)], src[(x, 70)]);
    }
    for (x, y) in [(42, 32), (160, 70), (161, 70)] {
        assert!((55..=65).contains(&mid[(x, y)][0]));
    }
    assert!((70..240).contains(&frame(170.0)[(160, 70)][0]));
}

#[test]
fn cursor_focus_uses_recorded_positions_and_reduced_motion() {
    let mut data = script();
    data["recording"]["events"] = json!([
        {"type":"move","source_ms":0,"position":{"x":60,"y":60}},
        {"type":"move","source_ms":500,"position":{"x":240,"y":60}}
    ]);
    data["edit"]["style"] = json!({"reduced_motion":true});
    data["edit"]["spotlights"] = json!([{
        "start_ms":0,"end_ms":1000,"follow_cursor":true,
        "rect":{"x":0,"y":0,"width":80,"height":80},"dim":1.0
    }]);
    let s = story(data);
    let c = Compositor::new(&s);
    let src = stripes();
    for (time, focus, dimmed) in [(0.0, 36, 216), (510.0, 216, 36)] {
        let out = c.compose_frame(&s, &src, time);
        assert_eq!(out[(focus, 60)], src[(focus, 60)]);
        assert_eq!(out[(dimmed, 60)], Rgba([0, 0, 0, 255]));
    }
}

#[test]
fn masks_are_source_aligned_hard_timed_and_clipped() {
    let src = stripes();
    let mut data = script();
    data["edit"]["style"] = json!({"redaction_style":"blur"});
    data["edit"]["redactions"] = json!([
        {"start_ms":100,"end_ms":700,"rect":{"x":0,"y":0,"width":50,"height":40},"strength":8},
        {"start_ms":100,"end_ms":700,"style":"pixelate","strength":8,
         "rect":{"x":100.5,"y":50.1,"width":15.1,"height":23.5}},
        {"start_ms":100,"end_ms":700,"style":"solid_black","label":"legacy",
         "rect":{"x":240,"y":80,"width":40,"height":40}}
    ]);
    let s = story(data);
    let c = Compositor::new(&s);
    assert_eq!(c.compose_frame(&s, &src, 99.0), src);
    assert_eq!(c.compose_frame(&s, &src, 700.0), src);
    let out = c.compose_frame(&s, &src, 100.0);
    assert!((100..140).contains(&out[(24, 10)][0]));
    assert_eq!(out[(0, 0)][3], 255);
    assert_ne!(out[(0, 0)], src[(0, 0)]);
    assert_eq!(out[(50, 20)], src[(50, 20)]);
    for x in 100..116 {
        for y in 50..74 {
            assert_eq!(out[(x, y)], Rgba([120, 120, 120, 255]));
        }
    }
    assert_eq!(out[(116, 56)], src[(116, 56)]);
    assert_eq!(out[(244, 100)], Rgba([0, 0, 0, 255]));
}

#[test]
fn opaque_masks_protect_every_copy_before_neighbour_sampling() {
    let mut data = script();
    data["edit"]["camera"] = json!([{"at_ms":0,"center":{"x":160,"y":90},"zoom":1.4}]);
    data["edit"]["backdrop"] = json!({"source":{"kind":"video"},"padding":96});
    data["edit"]["insets"] = json!([{"start_ms":0,"end_ms":1000,"source_rect":{"x":120,"y":50,"width":100,"height":70}}]);
    data["edit"]["spotlights"] = json!([{"start_ms":0,"end_ms":1000,"rect":{"x":10,"y":10,"width":100,"height":60},"blur":16}]);
    data["edit"]["redactions"] = json!([
        {"start_ms":0,"end_ms":1000,"rect":{"x":112,"y":52,"width":96,"height":68},"style":"blur"},
        {"start_ms":0,"end_ms":1000,"rect":{"x":129,"y":62,"width":80,"height":60},"style":"pixelate"},
        {"start_ms":0,"end_ms":1000,"rect":{"x":145,"y":78,"width":30,"height":24}}
    ]);
    let s = story(data);
    let c = Compositor::new(&s);
    let mut a = stripes();
    let mut b = a.clone();
    for x in 145..175 {
        for y in 78..102 {
            a[(x, y)] = Rgba([255, 0, 0, 255]);
            b[(x, y)] = Rgba([0, 255, 0, 255]);
        }
    }
    assert_eq!(
        c.compose_frame(&s, &a, 500.0),
        c.compose_frame(&s, &b, 500.0)
    );
}

#[test]
fn framing_preserves_aspect_and_maps_camera_coordinates() {
    let mut data = script();
    data["render"]["width"] = json!(180);
    data["edit"]["backdrop"] = json!({
        "source":{"kind":"solid","color":"#102544"},"padding":40,"radius":20,"shadow":0
    });
    data["edit"]["camera"] = json!([{"at_ms":0,"center":{"x":160,"y":90},"zoom":2}]);
    data["edit"]["spotlights"] = json!([{
        "start_ms":0,"end_ms":900,"rect":{"x":100,"y":65,"width":40,"height":30},"dim":1
    }]);
    data["edit"]["redactions"] = json!([
        {"start_ms":0,"end_ms":900,"rect":{"x":112,"y":74,"width":8,"height":10},"style":"solid_black"},
        {"start_ms":0,"end_ms":900,"rect":{"x":10,"y":15,"width":20,"height":30},"style":"solid_black"}
    ]);
    let s = story(data);
    let white = Rgba([255, 255, 255, 255]);
    let ink = Rgba([16, 37, 68, 255]);
    let src = RgbaImage::from_pixel(320, 180, white);
    let c = Compositor::new(&s);
    // Width 160, height 90, origin (10,45), visible source begins at (80,45).
    let out = c.compose_frame(&s, &src, 500.0);
    assert_eq!(out[(10, 45)], ink);
    assert_eq!(out[(36, 75)], white);
    assert_eq!(out[(45, 77)], Rgba([0, 0, 0, 255]));
    assert_eq!(out[(90, 90)], Rgba([0, 0, 0, 255]));
    let end = c.compose_frame(&s, &src, 900.0);
    assert_eq!(end[(90, 44)], ink);
    assert_eq!(end[(90, 45)], white);
    assert_eq!(end[(90, 135)], ink);
}

#[test]
fn still_and_live_wallpapers_render_without_stretching_the_recording() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sp.json");
    let img = RgbaImage::from_fn(24, 4, |x, _| {
        if (8..16).contains(&x) {
            Rgba([30, 40, 50, 255])
        } else {
            Rgba([255, 0, 0, 255])
        }
    });
    img.save(dir.path().join("wall.png")).unwrap();
    let mut data = script();
    data["edit"]["backdrop"] = json!({"source":{"kind":"image","path":"wall.png"},"shadow":0});
    let s = compile(data.clone(), &path).unwrap();
    let out = Compositor::new(&s).compose_frame(&s, &stripes(), 0.0);
    assert_eq!(out[(0, 0)], Rgba([30, 40, 50, 255]));
    data["edit"]["backdrop"]["source"] = json!({"kind":"video"});
    let s = story(data.clone());
    let c = Compositor::new(&s);
    for color in [Rgba([60, 180, 0, 255]), Rgba([20, 0, 250, 255])] {
        let src = RgbaImage::from_pixel(320, 180, color);
        assert_eq!(c.compose_frame(&s, &src, 0.0)[(0, 0)], color);
    }
    for source in [
        json!({"kind":"desktop","preset":"dusk"}),
        json!({"kind":"gradient","from":"#ffffff","to":"#000000"}),
    ] {
        data["edit"]["backdrop"]["source"] = source;
        let s = story(data.clone());
        let out = Compositor::new(&s).compose_frame(&s, &stripes(), 0.0);
        assert_ne!(out[(0, 0)], out[(319, 179)]);
    }
}

#[test]
fn screenshot_accepts_legacy_and_styled_masks() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("input.png");
    let spec = dir.path().join("ann.json");
    let output = dir.path().join("out.png");
    stripes().save(&input).unwrap();
    fs::write(
        &spec,
        json!({"redactions":[
            {"x":0,"y":0,"width":24,"height":24},
            {"style":"pixelate","strength":8,"rect":{"x":80,"y":10,"width":32,"height":20}},
            {"style":"blur","rect":{"x":120,"y":40,"width":200,"height":140}}
        ]})
        .to_string(),
    )
    .unwrap();
    annotate_screenshot(&input, &spec, &output).unwrap();
    let out = image::open(&output).unwrap().into_rgba8();
    assert!((140..200).contains(&out[(12, 12)][0]));
    assert_eq!(out[(82, 12)], Rgba([120, 120, 120, 255]));
    assert!((110..130).contains(&out[(220, 110)][0]));
}

#[test]
fn off_camera_spotlights_do_not_obscure_the_visible_crop() {
    let mut data = script();
    data["edit"]["crop"] = json!({"x":80,"y":45,"width":160,"height":90});
    data["edit"]["backdrop"] = json!({});
    let baseline = story(data.clone());
    data["edit"]["spotlights"] = json!([{
        "start_ms":0,"end_ms":900,"rect":{"x":0,"y":0,"width":40,"height":40},
        "dim":1,"blur":12
    }]);
    let s = story(data);
    let src = stripes();
    assert_eq!(
        Compositor::new(&s).compose_frame(&s, &src, 400.0),
        Compositor::new(&baseline).compose_frame(&baseline, &src, 400.0)
    );
}

#[test]
fn tiny_canvas_and_large_filter_support_stay_in_bounds() {
    let mut data = script();
    data["render"] = json!({"width":2,"height":2});
    data["edit"]["backdrop"] = json!({"source":{"kind":"video"},"blur":64,"radius":128});
    data["edit"]["redactions"] = json!([{
        "start_ms":0,"end_ms":700,"rect":{"x":319,"y":179,"width":1,"height":1},
        "style":"blur","strength":128
    }]);
    let s = story(data);
    let out = Compositor::new(&s).compose_frame(&s, &stripes(), 500.0);
    assert_eq!(out.dimensions(), (2, 2));
    assert!(out.pixels().all(|p| p[3] == 255));
}

#[test]
fn vignette_darkens_corners_but_keeps_the_center_clear() {
    let mut data = script();
    data["edit"]["spotlights"] = json!([{"start_ms":0,"end_ms":900,
        "rect":{"x":140,"y":70,"width":40,"height":40},"dim":0,"vignette":0.75,"feather":100}]);
    let story = story(data);
    let white = RgbaImage::from_pixel(320, 180, Rgba([255, 255, 255, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &white, 500.0);
    assert_eq!(frame[(160, 90)], white[(160, 90)]);
    assert!(frame[(0, 0)][0] < frame[(40, 90)][0]);
    assert!(frame[(40, 90)][0] < frame[(130, 90)][0]);
}

#[test]
fn hand_pulses_twice_and_key_holds_follow_the_edited_timeline() {
    let mut data = script();
    data["recording"]["platform"] = json!("windows");
    data["recording"]["events"] = json!([
        {"type":"shortcut","source_ms":40,"duration_ms":500,"key":"W"},
        {"type":"shortcut","source_ms":240,"key":"F","modifiers":["CTRL"]},
        {"type":"double_click","source_ms":300,"position":{"x":110,"y":72}}
    ]);
    data["edit"]["clips"] = json!([{"start_ms":100,"end_ms":1000,"speed":2}]);
    data["edit"]["style"] = json!({"cursor_style":"hand","shortcut_style":"keycaps"});
    let s = story(data);
    assert_eq!(s.input_events[0].at_ms, 0);
    assert_eq!(s.input_events[0].release_ms, Some(220.0));
    assert_eq!(s.input_events[1].keys, vec!["Ctrl", "F"]);
    let track = stagecut::motion::CursorTrack::build(&s);
    assert!(track.click_scale_at(165.0) < track.click_scale_at(230.0));
    assert!(track.click_scale_at(295.0) < track.click_scale_at(230.0));
    let src = RgbaImage::from_pixel(320, 180, Rgba([0, 0, 0, 255]));
    let frame = Compositor::new(&s).compose_frame(&s, &src, 165.0);
    assert!(frame[(110, 75)][0] > 100);
    assert!(
        frame
            .rows()
            .skip(120)
            .flatten()
            .filter(|p| p[0] > 200)
            .count()
            > 200
    );
}

#[test]
fn redaction_restoration_respects_the_rounded_window() {
    let mut data = script();
    data["edit"]["backdrop"] = json!({
        "source":{"kind":"solid","color":"#113355"},"padding":0,"radius":32,"shadow":0
    });
    data["edit"]["redactions"] = json!([{
        "start_ms":0,"end_ms":1000,"style":"solid_black",
        "rect":{"x":0,"y":0,"width":64,"height":64}
    }]);
    let s = story(data);
    let frame = Compositor::new(&s).compose_frame(&s, &stripes(), 300.0);
    assert_eq!(frame[(0, 0)], Rgba([17, 51, 85, 255]));
    assert_eq!(frame[(10, 10)], Rgba([0, 0, 0, 255]));
}

#[test]
fn cuts_take_the_incoming_frame_and_keep_precise_key_intervals() {
    let mut data = script();
    data["edit"]["clips"] = json!([
        {"start_ms":0,"end_ms":300,"speed":3},
        {"start_ms":600,"end_ms":900}
    ]);
    data["recording"]["platform"] = json!("windows");
    data["recording"]["events"] = json!([
        {"type":"shortcut","source_ms":2,"key":"W","duration_ms":1},
        {"type":"shortcut","source_ms":900,"key":"D"}
    ]);
    let s = story(data);
    assert_eq!(s.story_to_source_ms(100.0), 600.0);
    assert_eq!(s.story_to_source_ms(400.0), 900.0);
    assert_eq!(s.input_events[0].start_ms, 2.0 / 3.0);
    assert_eq!(s.input_events[0].release_ms, Some(1.0));
    assert_eq!(s.input_events[1].at_ms, 400);
}

#[test]
fn invalid_effects_fail_at_compile_time() {
    let rect = json!({"x":1,"y":1,"width":20,"height":20});
    for bad in [
        json!({"spotlights":[{"start_ms":0,"end_ms":1001,"rect":rect}]}),
        json!({"spotlights":[{"start_ms":0,"end_ms":100,"rect":rect,"follow_cursor":true}]}),
        json!({"spotlights":[{"start_ms":0,"end_ms":100,"rect":rect,"dim":1.2}]}),
        json!({"spotlights":[{"start_ms":0,"end_ms":100,"rect":rect,"dim":0,"blur":0}]}),
        json!({"redactions":[{"start_ms":0,"end_ms":100,"rect":rect,"style":"pixelate","strength":1}]}),
        json!({"redactions":[{"start_ms":0,"end_ms":100,"rect":rect,"strength":20}]}),
        json!({"backdrop":{"padding":-1}}),
        json!({"backdrop":{"source":{"kind":"image","path":"missing-wallpaper.png"}}}),
        json!({"backdrop":{"source":{"kind":"gradient","from":"#000000","to":"#zzz"}}}),
        json!({"backdrop":{"shadow":2}}),
        json!({"backdrop":{"blur":65}}),
        json!({"backdrop":{"source":{"kind":"desktop","preset":"typo"}}}),
    ] {
        let mut data = script();
        data["edit"]
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert!(compile(data, Path::new("sp.json")).is_err(), "{bad}");
    }
}

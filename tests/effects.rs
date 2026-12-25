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
    let root = if path == Path::new("story.json") {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests"))
    } else {
        path
    };
    CompiledStory::compile(&sp, root, &info)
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
    assert!((30..100).contains(&out[(12, 12)][0]));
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

#[test]
fn caption_auto_moves_to_top_when_spotlight_covers_bottom() {
    let mut data = script();
    data["render"] = json!({"width": 640, "height": 360});
    data["edit"]["captions"] = json!([
        {"start_ms": 0, "end_ms": 1000, "text": "Bottom focus panel stays clear"}
    ]);
    // Spotlight covers bottom center where a bottom caption would sit
    data["edit"]["spotlights"] = json!([
        {"start_ms": 0, "end_ms": 1000, "rect": {"x": 60, "y": 130, "width": 200, "height": 45}, "dim": 0.35}
    ]);
    let s = story(data);
    let src = RgbaImage::from_pixel(320, 180, Rgba([22, 26, 36, 255]));
    let frame = Compositor::new(&s).compose_frame(&s, &src, 500.0);

    // Top band should contain the bright caption pill pixels; bottom band stays dark/clear of caption pill
    let mut top_bright: usize = 0;
    for y in 6..50 {
        for x in 220..420 {
            if frame.get_pixel(x, y).0[0] > 180 {
                top_bright += 1;
            }
        }
    }
    let mut bottom_bright: usize = 0;
    for y in 305..354 {
        for x in 220..420 {
            if frame.get_pixel(x, y).0[0] > 180 {
                bottom_bright += 1;
            }
        }
    }
    assert!(top_bright > 150, "expected caption pill lifted to top band, got {top_bright}");
    assert!(bottom_bright < 30, "expected bottom band clear of caption, got {bottom_bright}");
}

#[test]
fn caption_placement_is_stable_across_short_focus_cues_and_unlit_clicks() {
    for spotlight in [true, false] {
        let mut data = script();
        data["render"] = json!({"width":640,"height":360});
        data["edit"]["captions"] = json!([{"start_ms":0,"end_ms":1000,"text":"Keep the button visible"}]);
        if spotlight {
            data["edit"]["spotlights"] = json!([{"start_ms":400,"end_ms":600,
                "rect":{"x":120,"y":145,"width":80,"height":32}}]);
        } else {
            data["recording"]["events"] = json!([{"type":"click","source_ms":500,"position":{"x":160,"y":162}}]);
        }
        let s = story(data);
        let src = RgbaImage::from_pixel(320,180,Rgba([22,26,36,255]));
        let compositor = Compositor::new(&s);
        for ms in [750., 250., 500.] {
            let frame = compositor.compose_frame(&s, &src, ms);
            let bright = image::imageops::crop_imm(&frame,220,6,200,44).to_image()
                .pixels().filter(|p| p[0] > 180).count();
            assert!(bright > 150, "caption moved at {ms} ms (spotlight={spotlight})");
        }
    }
}

#[test]
fn caption_theme_auto_adapts_contrast_for_dark_and_light_frames() {
    let mut data = script();
    data["render"] = json!({"width": 640, "height": 360});
    data["edit"]["captions"] = json!([
        {"start_ms": 0, "end_ms": 1000, "text": "Contrast check"}
    ]);
    let s = story(data);
    let c = Compositor::new(&s);

    // Dark UI -> Light frosted pill (very high luminance center pixel away from glyph ink, around pill top padding)
    let dark_src = RgbaImage::from_pixel(320, 180, Rgba([16, 20, 28, 255]));
    let dark_out = c.compose_frame(&s, &dark_src, 500.0);
    let dark_pill_luma = (318..354)
        .map(|y| dark_out.get_pixel(320, y).0[0] as u32)
        .max()
        .unwrap_or(0);
    assert!(dark_pill_luma > 210, "expected light caption pill on dark UI, max r={dark_pill_luma}");

    // Light UI -> Dark obsidian pill (low luminance fill surrounded by bright source)
    let light_src = RgbaImage::from_pixel(320, 180, Rgba([242, 240, 236, 255]));
    let light_out = c.compose_frame(&s, &light_src, 500.0);
    let light_pill_min = (318..354)
        .map(|y| light_out.get_pixel(320, y).0[0] as u32)
        .min()
        .unwrap_or(255);
    assert!(light_pill_min < 70, "expected dark obsidian caption pill on light UI, min r={light_pill_min}");
}

#[test]
fn caption_font_scales_proportionally_for_small_and_large_canvases() {
    let small = stagecut::compositor::layout_caption_lines("Compact Canvas Scale Check", 19.5 * 0.5, 240.0);
    let hd = stagecut::compositor::layout_caption_lines("Compact Canvas Scale Check", 19.5 * 1.0, 960.0);
    assert!(small.0 < hd.0, "expected small font {} < HD font {}", small.0, hd.0);

    // Style validation accepts valid caption_scale and rejects out-of-range
    let mut good = script();
    good["edit"]["style"] = json!({"caption_scale": 0.85, "caption_position": "top", "caption_theme": "light"});
    assert!(compile(good, Path::new("ok.json")).is_ok());

    let mut bad = script();
    bad["edit"]["style"] = json!({"caption_scale": 2.5});
    assert!(compile(bad, Path::new("bad.json")).is_err());
}

#[test]
fn camera_uses_smooth_ease_in_out_and_geometric_zoom() {
    use stagecut::motion::{cubic_bezier_ease_in_out, evaluate_camera};
    use stagecut::model::CompiledCameraKeyframe;

    assert_eq!(cubic_bezier_ease_in_out(0.0), 0.0);
    assert_eq!(cubic_bezier_ease_in_out(1.0), 1.0);
    let early = cubic_bezier_ease_in_out(0.08);
    let mid = cubic_bezier_ease_in_out(0.5);
    let late = cubic_bezier_ease_in_out(0.92);
    // Gentle ease-in at start, progressive midpoint, long silky settle at end
    assert!(early > 0.0 && early < 0.08, "expected gentle ease-in, got {early}");
    assert!(mid > 0.45 && mid < 0.85, "expected smooth mid curve, got {mid}");
    assert!(late > 0.94 && late < 1.0, "expected silky settle, got {late}");

    let kfs = vec![
        CompiledCameraKeyframe { at_ms: 0, center_norm: [0.5, 0.5], zoom: 1.0, tilt_x: 0.0, tilt_y: 0.0, perspective: 1200.0 },
        CompiledCameraKeyframe { at_ms: 1000, center_norm: [0.6, 0.7], zoom: 4.0, tilt_x: 0.0, tilt_y: 0.0, perspective: 1200.0 },
    ];
    let cam_t0 = evaluate_camera(&kfs, 0.0, false);
    assert!((cam_t0.zoom - 1.0).abs() < 1e-9);
    // At eased = u_eased, zoom should equal 4^eased (geometric interpolation)
    let cam_mid = evaluate_camera(&kfs, 500.0, false);
    let expected_zoom = 4.0_f64.powf(mid);
    assert!((cam_mid.zoom - expected_zoom).abs() < 1e-6);
}

#[test]
fn blur_and_frosted_redactions_keep_bounds_and_security_invariants() {
    let mut data = script();
    data["edit"]["redactions"] = json!([
        {"start_ms": 0, "end_ms": 1000, "rect": {"x": 20, "y": 20, "width": 80, "height": 50}, "style": "blur", "strength": 14},
        {"start_ms": 0, "end_ms": 1000, "rect": {"x": 160, "y": 20, "width": 80, "height": 50}, "style": "frosted"}
    ]);
    let s = story(data);
    let c = Compositor::new(&s);
    let src_a = stripes();
    let mut src_b = src_a.clone();
    for y in 20..70 {
        for x in 160..240 {
            src_b.put_pixel(x, y, Rgba([250, 10, 10, 255]));
        }
    }
    let out_a = c.compose_frame(&s, &src_a, 500.0);
    let out_b = c.compose_frame(&s, &src_b, 500.0);
    // Frosted region remains 100% source-independent
    for y in 22..68 {
        for x in 162..238 {
            assert_eq!(out_a.get_pixel(x, y), out_b.get_pixel(x, y));
        }
    }
    // Pixels outside blur box remain completely untouched
    assert_eq!(out_a.get_pixel(19, 20), src_a.get_pixel(19, 20));
    assert_eq!(out_a.get_pixel(100, 20), src_a.get_pixel(100, 20));
}

#[test]
fn dense_horizontal_drag_tracks_continuously_without_stop_start_stutter() {
    use stagecut::motion::CursorTrack;

    let mut data = script();
    data["recording"]["events"] = json!((0..10)
        .map(|i| {
            json!({
                "type": "move",
                "source_ms": i * 30,
                "position": {"x": 100 + i * 20, "y": 90}
            })
        })
        .collect::<Vec<_>>());
    let s = story(data);
    let track = CursorTrack::build(&s);

    let mut xs = Vec::new();
    for t_step in 0..=27 {
        let sample = track.sample_at((t_step * 10) as f64).unwrap();
        assert!((sample.position[1] - 90.0).abs() < 1e-6);
        xs.push(sample.position[0]);
    }
    let deltas: Vec<f64> = xs.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(deltas.iter().all(|&d| d > 0.0), "expected monotonic drag progress, deltas={deltas:?}");
    let max_d = deltas.iter().copied().fold(0.0_f64, f64::max);
    let min_d = deltas.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        max_d / min_d < 2.2,
        "expected smooth velocity without stop-start stalls, max={max_d} min={min_d} deltas={deltas:?}"
    );
}
#[test]
fn neutral_color_grade_preserves_ui_pixels_exactly() {
    let src = stripes();
    let mut data = script();
    data["edit"]["color"] = json!({
        "preset": "none",
        "white_balance": 0.5,
        "highlight_rolloff": 0.0,
        "layer_blend": "over"
    });
    let s = story(data);
    let c = Compositor::new(&s);
    assert_eq!(c.compose_frame(&s, &src, 100.0), src);
}
#[test]
fn white_balance_and_highlight_rolloff_are_bounded_and_monotonic() {
    let src = RgbaImage::from_fn(320, 180, |x, _| Rgba([x as u8, x as u8, x as u8, 255]));
    let grade = |wb: f32, roll: f32| {
        let mut data = script();
        data["edit"]["fade_in_ms"] = json!(0);
        data["edit"]["fade_out_ms"] = json!(0);
        data["edit"]["color"] = json!({ "white_balance": wb, "highlight_rolloff": roll });
        let s = story(data);
        let c = Compositor::new(&s);
        c.compose_frame(&s, &src, 100.0)
    };
    let neutral = grade(0.5, 0.0);
    assert_eq!(neutral, src);
    let warm = grade(0.85, 0.0);
    let rolled = grade(0.5, 1.0);
    assert_ne!(warm, src);
    assert_ne!(rolled, src);
    assert_eq!(rolled[(0, 0)], src[(0, 0)]);
    // Confirm rolloff compresses an above-knee highlight relative to an unrolled frame.
    let bright = RgbaImage::from_fn(320, 180, |_, _| Rgba([235, 235, 235, 255]));
    let rolled_bright = {
        let mut data = script();
        data["edit"]["color"] = json!({ "highlight_rolloff": 1.0 });
        let s = story(data);
        Compositor::new(&s).compose_frame(&s, &bright, 100.0)
    };
    assert!(rolled_bright[(10, 10)][0] < bright[(10, 10)][0]);
    let cool = grade(0.15, 0.0);
    assert_ne!(warm, cool);
    // Sample real in-bounds shadow (x=20) and highlight (x=250) pixels, avoiding u8 wraparound.
    let warm_rb = warm[(250, 0)][0] as i32 - warm[(250, 0)][2] as i32;
    let cool_rb = cool[(250, 0)][0] as i32 - cool[(250, 0)][2] as i32;
    assert!(warm_rb > cool_rb, "warm highlight R-B={warm_rb}, cool R-B={cool_rb}");
    let warm_shadow_rb = warm[(20, 0)][0] as i32 - warm[(20, 0)][2] as i32;
    let cool_shadow_rb = cool[(20, 0)][0] as i32 - cool[(20, 0)][2] as i32;
    assert!(
        warm_shadow_rb < cool_shadow_rb,
        "warm shadow R-B={warm_shadow_rb}, cool R-B={cool_shadow_rb}"
    );
    assert_eq!(warm[(128, 0)], Rgba([128, 128, 128, 255]));
}

#[test]
fn linear_light_overlay_blend_modes_are_distinct_and_seal_alpha() {
    use stagecut::graphics::Graphics;
    use stagecut::graphics::GraphicLayer;

    let dir = tempdir().unwrap();
    let overlay_path = dir.path().join("matte.png");
    RgbaImage::from_pixel(40, 40, Rgba([180, 180, 180, 255]))
        .save(&overlay_path)
        .unwrap();
    let overlay_rel = overlay_path.to_string_lossy().replace('\\', "/");
    let mut data = script();
    let graphic: stagecut::screenplay::Graphic = serde_json::from_value(json!({
        "start_ms": 0, "end_ms": 1000,
        "rect": {"x": 40, "y": 40, "width": 40, "height": 40},
        "source": {"kind": "image", "path": overlay_rel}
    })).unwrap();
    data["edit"]["graphics"] = json!([graphic]);
    let layer = GraphicLayer::compile(&graphic, Path::new("."), 320, 180, 1000.0).unwrap();
    let src = RgbaImage::from_pixel(320, 180, Rgba([100, 100, 100, 255]));

    for (mode, expected_relation) in [("over", None), ("linear_screen", Some(true)), ("linear_multiply", Some(false))] {
        data["edit"]["color"] = json!({ "layer_blend": mode });
        let s = story(data.clone());
        let layers = [layer.clone()];
        let mut g = Graphics::new(&layers);
        let mut out = src.clone();
        g.draw(&mut out, 100.0, s.layer_blend).unwrap();
        let px = out[(50, 50)];
        assert_eq!(px[3], 255);
        match expected_relation {
            None => assert_eq!(px, Rgba([180, 180, 180, 255])),
            Some(true) => assert!(px[0] > 180, "linear screen should brighten: {px:?}"),
            Some(false) => assert!(px[0] < 100, "linear multiply should darken: {px:?}"),
        }
    }
}

#[test]
fn transition_softness_and_motion_blur_change_midpoints_but_keep_endpoints() {
    use stagecut::transitions::{
        blend_transition, blend_transition_with_options, TransitionOptions,
    };
    use stagecut::screenplay::TransitionKind;
    let a = RgbaImage::from_pixel(101, 51, Rgba([0, 0, 0, 255]));
    let b = RgbaImage::from_pixel(101, 51, Rgba([255, 255, 255, 255]));
    for kind in [TransitionKind::WipeRight, TransitionKind::SlideLeft] {
        assert_eq!(
            blend_transition_with_options(&a, &b, kind, 0.0, TransitionOptions {
                softness: Some(0.1), motion_blur: Some(0.8), ..Default::default()
            }),
            a
        );
        assert_eq!(
            blend_transition_with_options(&a, &b, kind, 1.0, TransitionOptions {
                softness: Some(0.1), motion_blur: Some(0.8), ..Default::default()
            }),
            b
        );
    }
    let default_wipe = blend_transition(&a, &b, TransitionKind::WipeRight, 0.5);
    let soft_wipe = blend_transition_with_options(&a, &b, TransitionKind::WipeRight, 0.5,
        TransitionOptions { softness: Some(0.12), motion_blur: None, ..Default::default() });
    assert_ne!(default_wipe, soft_wipe);
    // Wider feather produces more intermediate gray values at the seam.
    let partial = |img: &RgbaImage| img.pixels().filter(|p| p[0] > 8 && p[0] < 247).count();
    assert!(partial(&soft_wipe) > partial(&default_wipe));
    let sharp_slide = blend_transition(&a, &b, TransitionKind::SlideLeft, 0.5);
    let blurred_slide = blend_transition_with_options(&a, &b, TransitionKind::SlideLeft, 0.5,
        TransitionOptions { softness: None, motion_blur: Some(0.9), ..Default::default() });
    assert_ne!(sharp_slide, blurred_slide);
    assert!(partial(&blurred_slide) > partial(&sharp_slide));
}
#[test]
fn transition_validation_rejects_out_of_range_polish_params() {
    let two_clips = |transition: Value| {
        let mut data = script();
        data["edit"]["clips"] = json!([
            {"start_ms": 0, "end_ms": 500},
            {"start_ms": 500, "end_ms": 1000}
        ]);
        data["edit"]["clip_transitions"] = json!([transition]);
        data
    };
    let err = compile(
        two_clips(json!({
            "after_clip": 0, "kind": "wipe_right", "duration_ms": 300, "softness": 0.5
        })),
        Path::new("story.json"),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("softness"), "expected softness error, got {err}");
    assert!(compile(
        two_clips(json!({
            "after_clip": 0, "kind": "wipe_right", "duration_ms": 300, "softness": 0.1
        })),
        Path::new("story.json"),
    )
    .is_ok());

    let err = compile(
        two_clips(json!({
            "after_clip": 0, "kind": "wipe_right", "duration_ms": 300, "audio_crossfade_ms": 5000
        })),
        Path::new("story.json"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("audio_crossfade_ms"),
        "expected audio_crossfade_ms error, got {err}"
    );
    assert!(compile(
        two_clips(json!({
            "after_clip": 0, "kind": "wipe_right", "duration_ms": 300, "audio_crossfade_ms": 300
        })),
        Path::new("story.json"),
    )
    .is_ok());

    let mut data = script();
    data["edit"]["color"] = json!({ "white_balance": 2.0 });
    assert!(compile(data, Path::new("story.json")).is_err());
}

#[test]
fn vertical_slides_keep_rows_distinct_and_draw_incoming_frames() {
    use stagecut::screenplay::TransitionKind;
    use stagecut::transitions::{blend_transition, blend_transition_with_options, TransitionOptions};
    let a = RgbaImage::from_fn(80, 60, |_, y| Rgba([y as u8, 0, 0, 255]));
    let b = RgbaImage::from_fn(80, 60, |_, y| Rgba([0, y as u8, 255, 255]));
    for kind in [TransitionKind::SlideUp, TransitionKind::SlideDown] {
        assert_eq!(blend_transition_with_options(&a, &b, kind, 0.0, TransitionOptions {
            softness: None, motion_blur: Some(0.9), ..Default::default()
        }), a);
        assert_eq!(blend_transition_with_options(&a, &b, kind, 1.0, TransitionOptions {
            softness: None, motion_blur: Some(0.9), ..Default::default()
        }), b);
        for (label, opts) in [
            ("sharp", TransitionOptions::default()),
            ("blurred", TransitionOptions { softness: None, motion_blur: Some(0.9), ..Default::default() }),
        ] {
            let mid = blend_transition_with_options(&a, &b, kind, 0.5, opts);
            // Every row must vary with y; the previous scalar accumulator collapsed rows.
            let distinct_rows = (0..60).map(|y| mid[(40, y)]).collect::<std::collections::HashSet<_>>().len();
            assert!(distinct_rows > 10, "{kind:?} {label} collapsed rows: {distinct_rows}");
            assert!(mid.pixels().any(|p| p[2] > 200), "{kind:?} {label} lost incoming frame");
            assert!(mid.pixels().all(|p| p[3] == 255));
        }
        assert_ne!(
            blend_transition(&a, &b, kind, 0.5),
            blend_transition_with_options(&a, &b, kind, 0.5, TransitionOptions {
                softness: None, motion_blur: Some(0.9), ..Default::default()
            })
        );
    }
}

#[test]
fn white_balance_cold_extreme_is_active_and_preserves_mid_gray() {
    let src = RgbaImage::from_fn(320, 180, |x, _| Rgba([x as u8, x as u8, x as u8, 255]));
    let grade = |wb: f32| {
        let mut data = script();
        data["edit"]["fade_in_ms"] = json!(0);
        data["edit"]["fade_out_ms"] = json!(0);
        data["edit"]["color"] = json!({ "white_balance": wb });
        let s = story(data);
        Compositor::new(&s).compose_frame(&s, &src, 100.0)
    };
    assert_eq!(grade(0.5), src);
    let cold = grade(0.0);
    let warm = grade(1.0);
    assert_ne!(cold, src, "white_balance=0.0 must apply the cold extreme");
    assert_ne!(cold, warm);
    // Rec.709 mid gray stays neutral; highlights warm and shadows cool with wb=1.0.
    assert_eq!(warm[(128, 0)], Rgba([128, 128, 128, 255]));
    assert!(warm[(250, 0)][0] > warm[(250, 0)][2]);
    assert!(warm[(20, 0)][0] < warm[(20, 0)][2]);
    assert!(cold[(250, 0)][0] < cold[(250, 0)][2]);
    assert!(cold[(20, 0)][0] > cold[(20, 0)][2]);
}

#[test]
fn compile_rejects_non_finite_cdl_and_out_of_range_saturation() {
    let mut data = script();
    data["edit"]["color"] = json!({ "cdl": { "saturation": 4.0 } });
    assert!(compile(data, Path::new("story.json")).is_err());
    let mut data = script();
    data["edit"]["color"] = json!({ "cdl": { "power": [0.0, 1.0, 1.0] } });
    assert!(compile(data, Path::new("story.json")).is_err());
    let mut data = script();
    let dir = tempdir().unwrap();
    let cast = dir.path().join("empty.cast");
    fs::write(&cast, "{\"version\": 2, \"width\": 80, \"height\": 24}\n").unwrap();
    let scene = |softness: f32| {
        json!({
            "kind": "terminal",
            "duration_ms": 1000,
            "terminal": {"input": {"mode": "cast", "path": cast.to_string_lossy()}},
            "transition_in": {
                "kind": "wipe_right", "duration_ms": 300, "softness": softness
            }
        })
    };
    data["edit"]["scenes"] = json!([scene(0.5)]);
    data["recording"]["path"] = json!("");
    let err = compile(data, Path::new("story.json")).unwrap_err().to_string();
    assert!(err.contains("softness"), "expected softness error, got {err}");
    let mut data = script();
    data["edit"]["scenes"] = json!([scene(0.1)]);
    data["recording"]["path"] = json!("");
    assert!(compile(data, Path::new("story.json")).is_ok());
}

#[test]
fn cdl_negative_offset_is_valid_while_non_finite_is_rejected() {
    let mut data = script();
    data["edit"]["color"] = json!({ "cdl": { "offset": [-0.05, 0.0, 0.0] } });
    assert!(compile(data, Path::new("story.json")).is_ok());
    let mut data = script();
    data["edit"]["color"] = json!({ "cdl": { "slope": [-1.0, 1.0, 1.0] } });
    assert!(compile(data, Path::new("story.json")).is_err());
}

#[test]
fn cube_lut_input_space_metadata_is_validated_and_explicitly_opted_in() {
    use stagecut::effects::lut3d::{build_preset_lut, CubeLut3D, LutInputSpace, LutPreset};
    use image::Rgba;

    let identity = build_preset_lut(LutPreset::Identity, 2).unwrap();
    let entries = identity
        .data
        .iter()
        .map(|c| format!("{:.6} {:.6} {:.6}", c[0], c[1], c[2]))
        .collect::<Vec<_>>()
        .join("\n");
    let cube = |header: &str| format!("{header}\nLUT_3D_SIZE 2\n{entries}\n");

    // Missing metadata defaults to display-encoded sRGB.
    assert_eq!(CubeLut3D::parse_str(&cube("")).unwrap().input_space, LutInputSpace::Srgb);
    assert_eq!(
        CubeLut3D::parse_str(&cube("INPUT_COLORSPACE \"sRGB\"\nINPUT_TRANSFER_FUNCTION srgb")).unwrap().input_space,
        LutInputSpace::Srgb
    );
    let linear = cube("INPUT_COLORSPACE \"Linear Rec.709\"\nINPUT_TRANSFER_FUNCTION linear");
    assert_eq!(CubeLut3D::parse_str(&linear).unwrap().input_space, LutInputSpace::LinearRec709);
    for hdr in [
        cube("INPUT_COLORSPACE Rec.2020 PQ\nINPUT_TRANSFER_FUNCTION PQ"),
        cube("INPUT_TRANSFER_FUNCTION HLG"),
    ] {
        let err = CubeLut3D::parse_str(&hdr).unwrap_err().to_string();
        assert!(err.contains("HDR"), "expected HDR rejection, got {err}");
    }
    assert!(CubeLut3D::parse_str(&cube("INPUT_COLORSPACE sRGB\nINPUT_TRANSFER_FUNCTION linear")).is_err());
    assert!(CubeLut3D::parse_str(&cube("INPUT_COLORSPACE ACEScg")).is_err());

    let dir = tempdir().unwrap();
    let src = RgbaImage::from_pixel(8, 8, Rgba([128, 128, 128, 255]));
    let mut srgb_img = src.clone();
    let mut linear_img = src.clone();
    let srgb_path = dir.path().join("srgb.cube");
    let linear_path = dir.path().join("linear.cube");
    fs::write(&srgb_path, cube("INPUT_COLORSPACE sRGB")).unwrap();
    fs::write(&linear_path, &linear).unwrap();
    let srgb_lut = CubeLut3D::parse_file(&srgb_path).unwrap();
    let linear_lut = CubeLut3D::parse_file(&linear_path).unwrap();
    srgb_lut.apply_to_image(&mut srgb_img, 1.0, None, false);
    linear_lut.apply_to_image(&mut linear_img, 1.0, None, false);
    assert_eq!(srgb_img, src, "sRGB identity LUT must be bit exact");
    assert_eq!(linear_img, src, "linear identity LUT must roundtrip sRGB transfer exactly");

    let mut data = script();
    data["edit"]["color"] = json!({ "lut_path": linear_path.to_string_lossy() });
    let err = format!("{:#}", compile(data.clone(), Path::new("story.json")).unwrap_err());
    assert!(err.contains("lut_input_space"), "expected opt-in error, got {err}");
    data["edit"]["color"]["lut_input_space"] = json!("linear_rec709");
    assert!(compile(data.clone(), Path::new("story.json")).is_ok());
    data["edit"]["color"]["lut_input_space"] = json!("srgb");
    assert!(compile(data, Path::new("story.json")).is_err());
}

#[test]
fn color_scopes_detect_cast_and_grading_changes() {
    use stagecut::color_scopes::ColorScopes;
    use stagecut::media::PreviewSession;

    let mut data = script();
    data["recording"]["path"] = json!(format!("{}/tests/golden/color_chart.mp4", env!("CARGO_MANIFEST_DIR")).replace("\\", "/"));
    data["edit"]["color"] = json!({"preset": "none"});
    let neutral = story(data.clone());
    let neutral_scopes = ColorScopes::from_image(&PreviewSession::new(&neutral).frame(100.0).unwrap());
    assert!(neutral_scopes.samples > 0);
    assert!(neutral_scopes.rgb_histogram.iter().all(|row| (row.iter().sum::<f32>() - 1.0).abs() < 1e-3));
    assert!((neutral_scopes.luma_waveform.iter().sum::<f32>() - 1.0).abs() < 1e-3);

    data["edit"]["color"] = json!({"preset": "mobile_bright_film", "lut_intensity": 0.9});
    let graded = story(data);
    let graded_scopes = ColorScopes::from_image(&PreviewSession::new(&graded).frame(100.0).unwrap());
    assert!(graded_scopes.mean_luma > neutral_scopes.mean_luma + 5.0);
    assert!(neutral_scopes.mean_rgb_delta(&graded_scopes) > 5.0);
}

#[test]
fn opaque_privacy_masks_survive_transitions_and_alpha_overlays() {
    use stagecut::media::PreviewSession;

    let mut data = script();
    data["recording"]["path"] = json!(format!("{}/tests/golden/color_chart.mp4", env!("CARGO_MANIFEST_DIR")).replace("\\", "/"));
    data["edit"]["graphics"] = json!([{
        "start_ms": 0, "end_ms": 1000,
        "rect": {"x": 120, "y": 60, "width": 48, "height": 48},
        "source": {"kind": "image", "path": format!("{}/tests/golden/alpha_overlay.png", env!("CARGO_MANIFEST_DIR")).replace("\\", "/")}
    }]);
    data["edit"]["color"] = json!({"preset": "none", "layer_blend": "linear_screen"});
    data["edit"]["redactions"] = json!([{
        "start_ms": 0, "end_ms": 1000,
        "rect": {"x": 120, "y": 60, "width": 48, "height": 48},
        "style": "solid_black"
    }]);
    data["edit"]["scenes"] = json!([
        {"kind": "clip", "source": "default", "start_ms": 0, "end_ms": 500, "color": {"preset": "none"}},
        {"kind": "clip", "source": "default", "start_ms": 0, "end_ms": 500, "color": {"preset": "none"},
         "transition_in": {"kind": "crossfade", "duration_ms": 200}}
    ]);
    let s = story(data);
    let mut session = PreviewSession::new(&s);
    // Transition start (400ms), midpoint (500ms), and end (600ms).
    for at_ms in [400.0, 500.0, 600.0] {
        let frame = session.frame(at_ms).unwrap();
        for y in 62..106 {
            for x in 122..166 {
                assert_eq!(frame[(x, y)], Rgba([0, 0, 0, 255]), "mask leaked at {at_ms}ms ({x},{y})");
            }
        }
        assert_ne!(frame[(10, 10)], Rgba([0, 0, 0, 255]), "unrelated pixels must remain visible");
    }
}

#[test]
fn frosted_mask_respects_story_fades_without_double_halo() {
    use stagecut::media::{PreviewSession, VideoReader};

    let chart_mp4 = format!(
        "{}/tests/golden/color_chart.mp4",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");

    let mut faded = script();
    faded["recording"]["path"] = json!(chart_mp4);
    faded["edit"]["fade_in_ms"] = json!(300);
    faded["edit"]["fade_out_ms"] = json!(300);
    faded["edit"]["redactions"] = json!([{
        "start_ms": 0,
        "end_ms": 1000,
        "rect": {"x": 80, "y": 40, "width": 160, "height": 100},
        "style": "frosted"
    }]);
    let faded_story = story(faded);
    let mut session = PreviewSession::new(&faded_story);
    for boundary_ms in [0.0, 999.0, 1000.0] {
        let frame = session.frame(boundary_ms).unwrap();
        for (x, y, px) in frame.enumerate_pixels() {
            assert_eq!(
                *px,
                Rgba([0, 0, 0, 255]),
                "frosted mask broke black fade at {boundary_ms}ms ({x},{y}): {px:?}"
            );
        }
    }

    let mut unfaded = script();
    unfaded["recording"]["path"] = json!(chart_mp4);
    unfaded["edit"]["fade_in_ms"] = json!(0);
    unfaded["edit"]["fade_out_ms"] = json!(0);
    unfaded["edit"]["redactions"] = json!([{
        "start_ms": 0,
        "end_ms": 1000,
        "rect": {"x": 80, "y": 40, "width": 160, "height": 100},
        "style": "frosted"
    }]);
    let unfaded_story = story(unfaded);
    let preview = PreviewSession::new(&unfaded_story).frame(500.0).unwrap();
    let mut reader = VideoReader::open(&unfaded_story.source_path).unwrap();
    let raw = reader
        .frame_at(unfaded_story.story_to_source_ms(500.0))
        .unwrap();
    let direct = Compositor::new(&unfaded_story).compose_frame(&unfaded_story, raw, 500.0);
    assert_eq!(
        preview, direct,
        "PreviewSession::frame must not apply Frosted twice on single-source frames"
    );
}

#[test]
fn single_source_clip_transitions_seal_opaque_masks_in_preview_and_export() {
    use stagecut::media::{PreviewSession, VideoReader, render_screenplay};

    let chart_mp4 = format!(
        "{}/tests/golden/color_chart.mp4",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");

    let build = |with_transition: bool| {
        let mut data = script();
        data["recording"]["path"] = json!(chart_mp4);
        data["render"] = json!({"width": 320, "height": 180, "fps": 20});
        data["edit"]["cover"] = json!({"at_ms": 450});
        data["edit"]["clips"] = json!([
            {"start_ms": 0, "end_ms": 500},
            {"start_ms": 500, "end_ms": 1000}
        ]);
        // End both opaque masks right at the clip cut (500ms) so the incoming clip head
        // sampled at 500ms is unmasked before transition blending.
        data["edit"]["redactions"] = json!([
            {"start_ms": 0, "end_ms": 500, "rect": {"x": 80, "y": 40, "width": 70, "height": 90}, "style": "solid_black"},
            {"start_ms": 0, "end_ms": 500, "rect": {"x": 160, "y": 40, "width": 70, "height": 90}, "style": "frosted"}
        ]);
        if with_transition {
            data["edit"]["clip_transitions"] = json!([
                {"after_clip": 0, "kind": "crossfade", "duration_ms": 200}
            ]);
        }
        story(data)
    };

    let with_tr = build(true);
    let without_tr = build(false);

    let steady_with_tr = PreviewSession::new(&with_tr).frame(100.0).unwrap();
    let steady_without_tr = PreviewSession::new(&without_tr).frame(100.0).unwrap();
    assert_eq!(
        steady_with_tr, steady_without_tr,
        "non-transition frames must not apply Frosted twice when clip_transitions exist"
    );

    let preview_mid = PreviewSession::new(&with_tr).frame(450.0).unwrap();
    for y in 42..128 {
        for x in 82..148 {
            assert_eq!(
                preview_mid[(x, y)],
                Rgba([0, 0, 0, 255]),
                "preview leaked unmasked incoming clip through solid_black at ({x},{y})"
            );
        }
        for x in 162..228 {
            let p = preview_mid[(x, y)].0;
            assert!(
                (35..=95).contains(&p[0])
                    && p[0].abs_diff(p[1]) <= 4
                    && p[0].abs_diff(p[2]) <= 8,
                "preview leaked bright color patch through frosted rect at ({x},{y}): {p:?}"
            );
        }
    }
    // Interior pixels beyond soft_blur boundary support match steady frosted core bit-for-bit.
    for y in 54..116 {
        for x in 174..216 {
            assert_eq!(
                preview_mid[(x, y)],
                steady_with_tr[(x, y)],
                "preview frosted interior diverged at ({x},{y})"
            );
        }
    }

    let dir = tempdir().unwrap();
    let out_webm = dir.path().join("clip_transition_mask.webm");
    render_screenplay(&with_tr, &out_webm).unwrap();
    let mut exported = VideoReader::open(&out_webm).unwrap();
    // PTS 0 (0.0ms) is cover at 450ms; PTS 10 (500.0ms at 20fps) is story frame idx 9 (450.0ms).
    for video_ms in [0.0, 500.0] {
        let frame = exported.frame_at(video_ms).unwrap();
        for y in 46..124 {
            for x in 86..144 {
                let p = frame[(x, y)].0;
                assert!(
                    p[0] <= 6 && p[1] <= 6 && p[2] <= 6,
                    "exported video leaked incoming clip through solid_black at {video_ms}ms ({x},{y}): {p:?}"
                );
            }
            for x in 168..222 {
                let p = frame[(x, y)].0;
                assert!(
                    (35..=95).contains(&p[0]) && p[0].abs_diff(p[2]) <= 12,
                    "exported video leaked bright color patch through frosted core at {video_ms}ms ({x},{y}): {p:?}"
                );
            }
        }
        // Unmasked white/gray patch outside the masks stays bright.
        assert!(frame[(95, 15)][0] > 180);
    }
}

#[test]
fn multi_scene_transitions_keep_frosted_mask_identical_and_inside_chapter_bounds() {
    use stagecut::media::PreviewSession;

    let dir = tempdir().unwrap();
    let img_path = dir.path().join("scene.png");
    RgbaImage::from_pixel(320, 180, Rgba([235, 180, 110, 255]))
        .save(&img_path)
        .unwrap();

    for bar_pos in ["top", "bottom"] {
        let make_story = |with_transition: bool, with_mask: bool| {
            let second_scene = if with_transition {
                json!({
                    "kind": "image",
                    "path": "scene.png",
                    "duration_ms": 500,
                    "transition_in": {"kind": "crossfade", "duration_ms": 200}
                })
            } else {
                json!({
                    "kind": "image",
                    "path": "scene.png",
                    "duration_ms": 500
                })
            };
            let redactions = if with_mask {
                json!([
                    {"start_ms": 0, "end_ms": 1000, "rect": {"x": 40, "y": 0, "width": 120, "height": 80}, "style": "frosted"},
                    {"start_ms": 0, "end_ms": 1000, "rect": {"x": 170, "y": 100, "width": 120, "height": 80}, "style": "frosted"}
                ])
            } else {
                json!([])
            };
            let sp_val = json!({
                "version": 1,
                "edit": {
                    "style": {"chapter_bar_position": bar_pos},
                    "chapters": [
                        {"start_ms": 0, "end_ms": 500, "title": "Intro"},
                        {"start_ms": 500, "end_ms": 1000, "title": "Detail"}
                    ],
                    "redactions": redactions,
                    "scenes": [
                        {"kind": "image", "path": "scene.png", "duration_ms": 500},
                        second_scene
                    ]
                },
                "render": {"width": 320, "height": 180, "fps": 20}
            });
            let sp_path = dir.path().join(format!("ms_{bar_pos}_{with_transition}_{with_mask}.json"));
            fs::write(&sp_path, serde_json::to_string(&sp_val).unwrap()).unwrap();
            let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
            CompiledStory::compile_auto(&sp, &sp_path).unwrap()
        };

        let tr_masked = make_story(true, true);
        let cut_masked = make_story(false, true);
        let tr_unmasked = make_story(true, false);

        // At 550ms (mid-transition across two identical scenes), the frosted mask must
        // match the non-transition story pixel-for-pixel (no double-frosted halo jump).
        let frame_tr = PreviewSession::new(&tr_masked).frame(550.0).unwrap();
        let frame_cut = PreviewSession::new(&cut_masked).frame(550.0).unwrap();
        assert_eq!(
            frame_tr, frame_cut,
            "multi-scene transition double-applied Frosted mask ({bar_pos} chapter bar)"
        );

        // Neither the mask nor its feather halo may bleed outside output_region into the chapter strip.
        let frame_clean = PreviewSession::new(&tr_unmasked).frame(550.0).unwrap();
        let band_h = stagecut::model::chapter_bar_band_height(180);
        assert!(band_h > 0);
        let band_rows = if bar_pos == "top" {
            0..band_h
        } else {
            (180 - band_h)..180
        };
        for y in band_rows {
            for x in 0..320 {
                assert_eq!(
                    frame_tr[(x, y)],
                    frame_clean[(x, y)],
                    "frosted mask bled into {bar_pos} chapter bar at ({x},{y})"
                );
            }
        }
    }
}

#[test]
fn backdrop_corner_redactions_do_not_expose_overlays_in_single_source_or_scenes() {
    use stagecut::media::PreviewSession;

    let dir = tempdir().unwrap();
    let magenta_path = dir.path().join("magenta_overlay.png");
    RgbaImage::from_pixel(96, 96, Rgba([255, 0, 200, 255]))
        .save(&magenta_path)
        .unwrap();
    let green_path = dir.path().join("green_badge.png");
    RgbaImage::from_pixel(40, 40, Rgba([20, 230, 80, 255]))
        .save(&green_path)
        .unwrap();
    let white_scene_path = dir.path().join("white_scene.png");
    RgbaImage::from_pixel(320, 180, Rgba([245, 245, 245, 255]))
        .save(&white_scene_path)
        .unwrap();
    let chart_mp4 = format!(
        "{}/tests/golden/color_chart.mp4",
        env!("CARGO_MANIFEST_DIR")
    )
    .replace('\\', "/");

    let backdrop_px = Rgba([0x11, 0x33, 0x55, 255]);

    // 1. Single-source path (with graphics, top-left watermark, cursor, and clip transition).
    let build_single = |with_overlays: bool| {
        let mut data = script();
        data["recording"]["path"] = json!(chart_mp4);
        data["render"] = json!({"width": 320, "height": 180, "fps": 20});
        data["edit"]["clips"] = json!([
            {"start_ms": 0, "end_ms": 500},
            {"start_ms": 500, "end_ms": 1000}
        ]);
        data["edit"]["clip_transitions"] = json!([
            {"after_clip": 0, "kind": "crossfade", "duration_ms": 200}
        ]);
        data["edit"]["backdrop"] = json!({
            "source": {"kind": "solid", "color": "#113355"},
            "padding": 0,
            "radius": 64,
            "shadow": 0.0
        });
        data["edit"]["redactions"] = json!([{
            "start_ms": 0,
            "end_ms": 500,
            "rect": {"x": 0, "y": 0, "width": 96, "height": 96},
            "style": "solid_black"
        }]);
        if with_overlays {
            data["recording"]["events"] = json!([
                {"type": "move", "source_ms": 0, "position": {"x": 6, "y": 6}},
                {"type": "click", "source_ms": 250, "position": {"x": 6, "y": 6}}
            ]);
            data["edit"]["graphics"] = json!([
                {
                    "start_ms": 0,
                    "end_ms": 1000,
                    "rect": {"x": 0, "y": 0, "width": 80, "height": 80},
                    "source": {"kind": "image", "path": "magenta_overlay.png"}
                },
                {
                    "start_ms": 0,
                    "end_ms": 1000,
                    "rect": {"x": 280, "y": 140, "width": 40, "height": 40},
                    "source": {"kind": "image", "path": "green_badge.png"}
                }
            ]);
            data["edit"]["watermark"] = json!({
                "image": "magenta_overlay.png",
                "text": "SECRET",
                "position": "top_left",
                "opacity": 1.0,
                "height": 64,
                "margin": 0
            });
            data["edit"]["captions"] = json!([{
                "start_ms": 0,
                "end_ms": 1000,
                "text": "Top overlay caption",
                "position": "top"
            }]);
        }
        let sp_path = dir.path().join(format!("single_corner_{with_overlays}.json"));
        compile(data, &sp_path).unwrap()
    };

    let single_overlay = build_single(true);
    let single_clean = build_single(false);
    for at_ms in [250.0, 450.0] {
        let actual = PreviewSession::new(&single_overlay).frame(at_ms).unwrap();
        let baseline = PreviewSession::new(&single_clean).frame(at_ms).unwrap();
        assert_eq!(actual[(0, 0)], backdrop_px, "single-source corner lost backdrop at {at_ms}ms");
        assert_eq!(actual[(24, 24)], Rgba([0, 0, 0, 255]), "single-source redaction interior leaked at {at_ms}ms");
        for y in 0..80 {
            for x in 0..80 {
                assert_eq!(
                    actual[(x, y)],
                    baseline[(x, y)],
                    "single-source corner redaction leaked overlay at {at_ms}ms ({x},{y})"
                );
            }
        }
        // Unredacted bottom-right corner graphic stays intact.
        assert_eq!(actual[(318, 178)], Rgba([20, 230, 80, 255]));
    }

    // 2. Multi-scene path (both zero-padding full-bleed rounded window and padded studio window).
    for padding in [0, 36] {
        let build_scene = |with_overlays: bool| {
            let mut edit = json!({
                "backdrop": {
                    "source": {"kind": "solid", "color": "#113355"},
                    "padding": padding,
                    "radius": 64,
                    "shadow": 0.0
                },
                "redactions": [{
                    "start_ms": 0,
                    "end_ms": 1000,
                    "rect": {"x": 0, "y": 0, "width": 96, "height": 96},
                    "style": "solid_black"
                }],
                "scenes": [
                    {"kind": "image", "path": "white_scene.png", "duration_ms": 500},
                    {
                        "kind": "image",
                        "path": "white_scene.png",
                        "duration_ms": 500,
                        "transition_in": {"kind": "crossfade", "duration_ms": 200}
                    }
                ]
            });
            if with_overlays {
                edit["graphics"] = json!([
                    {
                        "start_ms": 0,
                        "end_ms": 1000,
                        "rect": {"x": 0, "y": 0, "width": 80, "height": 80},
                        "source": {"kind": "image", "path": "magenta_overlay.png"}
                    },
                    {
                        "start_ms": 0,
                        "end_ms": 1000,
                        "rect": {"x": 280, "y": 140, "width": 40, "height": 40},
                        "source": {"kind": "image", "path": "green_badge.png"}
                    }
                ]);
                edit["watermark"] = json!({
                    "image": "magenta_overlay.png",
                    "text": "SECRET",
                    "position": "top_left",
                    "opacity": 1.0,
                    "height": 64,
                    "margin": 0
                });
                edit["captions"] = json!([{
                    "start_ms": 0,
                    "end_ms": 1000,
                    "text": "Top scene caption",
                    "position": "top"
                }]);
            }
            let sp_val = json!({
                "version": 1,
                "edit": edit,
                "render": {"width": 320, "height": 180, "fps": 20}
            });
            let sp_path = dir
                .path()
                .join(format!("scene_corner_{padding}_{with_overlays}.json"));
            fs::write(&sp_path, serde_json::to_string(&sp_val).unwrap()).unwrap();
            let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
            CompiledStory::compile_auto(&sp, &sp_path).unwrap()
        };

        let scene_overlay = build_scene(true);
        let scene_clean = build_scene(false);
        for at_ms in [250.0, 550.0] {
            let actual = PreviewSession::new(&scene_overlay).frame(at_ms).unwrap();
            let baseline = PreviewSession::new(&scene_clean).frame(at_ms).unwrap();
            assert_eq!(
                actual[(0, 0)],
                backdrop_px,
                "scene backdrop corner lost fidelity at padding={padding}, {at_ms}ms"
            );
            assert_eq!(
                actual[(48, 48)],
                Rgba([0, 0, 0, 255]),
                "scene redaction interior leaked at padding={padding}, {at_ms}ms"
            );
            for y in 0..80 {
                for x in 0..80 {
                    assert_eq!(
                        actual[(x, y)],
                        baseline[(x, y)],
                        "scene corner redaction leaked overlay at padding={padding}, {at_ms}ms ({x},{y})"
                    );
                }
            }
            assert_eq!(actual[(318, 178)], Rgba([20, 230, 80, 255]));
        }
    }
}

use std::path::Path;

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::compositor::Compositor;
use stagecut::media::{compose_frame_at_ms, EncodeProfile, VideoInfo, WebmEncoder};
use stagecut::model::CompiledStory;
use stagecut::otio::{otio_from_screenplay, otio_to_screenplay};
use stagecut::screenplay::Screenplay;

#[test]
fn readouts_are_literal_validated_and_linted() {
    let mut doc = source_story(json!({"start_ms":0,"end_ms":500,"center":{"x":110,"y":80}}));
    doc["edit"]["cards"] = json!([{"start_ms":500,"end_ms":1700,"card":{
        "kind":"readout","title":"Wind","rows":[{"label":"SharedBend","value":"0.15"}]}}]);
    let s = compile(doc.clone()).unwrap();
    let canvas = RgbaImage::from_pixel(320, 180, Rgba([100, 122, 146, 255]));
    let c = Compositor::new(&s);
    assert_ne!(c.compose_frame(&s, &canvas, 1100.), canvas);
    assert_eq!(c.compose_frame(&s, &canvas, 1700.), canvas);
    doc["edit"]["cards"][0]["card"]["rows"][0]["value"] = json!("name@example.com");
    let s = compile(doc.clone()).unwrap();
    let sp = serde_json::from_value(doc.clone()).unwrap();
    assert!(stagecut::qa::lint_screenplay(&s, &sp, None)
        .issues
        .iter()
        .any(|i| i.code == "potential_secret_or_local_path" && i.at_ms == 500));
    doc["edit"]["cards"][0]["card"]["rows"] = json!([]);
    assert!(compile(doc).is_err());
}

fn source_story(lens: Value) -> Value {
    json!({
        "version":1,"recording":{"path":"raw.mp4"},
        "edit":{"clips":[{"start_ms":0,"end_ms":2000}],"magnifiers":[lens]},
        "render":{"width":320,"height":180}
    })
}

fn compile(doc: Value) -> anyhow::Result<CompiledStory> {
    let sp = serde_json::from_value(doc)?;
    let info = VideoInfo {
        width: 320,
        height: 180,
        duration_ms: 2000.,
        fps: 30.,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    CompiledStory::compile(&sp, Path::new("demo.json"), &info)
}

#[test]
fn magnifiers_enlarge_detail_inside_the_lens_and_never_copy_private_pixels() {
    let mut doc = source_story(json!({"start_ms":100,"end_ms":1600,
        "center":{"x":160,"y":90},"radius":160,"zoom":2.0}));
    let s = compile(doc.clone()).unwrap();
    let canvas = RgbaImage::from_fn(320, 180, |x, _| Rgba([(x / 2) as u8, 10, 55, 255]));
    let compositor = Compositor::new(&s);
    assert_eq!(compositor.compose_frame(&s, &canvas, 0.0), canvas);
    assert_eq!(compositor.compose_frame(&s, &canvas, 1600.0), canvas);
    let frame = compositor.compose_frame(&s, &canvas, 500.0);
    assert_eq!(frame[(184, 90)][0], 86);
    assert_eq!(frame[(244, 90)], canvas[(244, 90)]);
    doc["edit"]["redactions"] = json!([{"start_ms":0,"end_ms":2000,"style":"solid_black",
           "rect":{"x":166,"y":80,"width":10,"height":24}}]);
    let story = compile(doc).unwrap();
    let comp = Compositor::new(&story);
    let mut different = canvas.clone();
    for y in 80..104 {
        for x in 166..176 {
            different[(x, y)] = Rgba([255; 4]);
        }
    }
    let protected = comp.compose_frame(&story, &canvas, 550.);
    assert_eq!(protected, comp.compose_frame(&story, &different, 550.));
    assert_eq!(protected[(184, 90)], Rgba([0, 0, 0, 255]));
}

#[test]
fn reject_invalid_lenses_and_follow_the_recorded_pointer() {
    for invalid in [
        json!({"start_ms":0,"end_ms":900}),
        json!({"start_ms":0,"end_ms":900,"center":{"x":400,"y":100}}),
        json!({"start_ms":50,"end_ms":20,"center":{"x":4,"y":1}}),
        json!({"start_ms":0,"end_ms":900,"center":{"x":4,"y":1},"radius":0}),
        json!({"start_ms":0,"end_ms":900,"center":{"x":4,"y":1},"zoom":42}),
    ] {
        assert!(compile(source_story(invalid)).is_err());
    }
    let mut doc = source_story(json!({"start_ms":0,"end_ms":1800,"radius":160}));
    doc["edit"]["style"] = json!({"reduced_motion":true,"cursor_idle_ms":200});
    doc["recording"]["events"] = json!([
        {"type":"move","source_ms":0,"position":{"x":80,"y":90}},
        {"type":"move","source_ms":800,"position":{"x":240,"y":90}}
    ]);
    let s = compile(doc).unwrap();
    let c = Compositor::new(&s);
    let source = RgbaImage::from_fn(320, 180, |x, _| Rgba([(x / 2) as u8, 10, 55, 255]));
    for (at, focus, other) in [(450., 80, 240), (1200., 240, 80)] {
        let frame = c.compose_frame(&s, &source, at);
        assert_ne!(frame[(focus - 20, 90)], source[(focus - 20, 90)]);
        assert_eq!(frame[(other - 20, 90)], source[(other - 20, 90)]);
    }
}

fn comparison() -> Value {
    json!({"version":1,"edit":{
        "sources":{"grove":{"path":"trees.webm"}},
        "scenes":[{"kind":"compare","duration_ms":800,"mode":"side_by_side",
            "before":{"kind":"source","source":"grove","at_ms":0,"play":true,
                "crop":{"x":0,"y":0,"width":80,"height":90},"label":"A"},
            "after":{"kind":"source","source":"grove","at_ms":1000,"play":true,
                "crop":{"x":80,"y":0,"width":80,"height":90},"label":"B"}
        }]}, "render":{"width":160,"height":90,"fps":10}})
}

#[test]
fn comparison_only_media_and_canvas_lenses_survive_otio() {
    let mut doc = comparison();
    doc["edit"]["magnifiers"] = json!([{"start_ms":100,"end_ms":700,"center":{"x":45,"y":45}}]);
    let sp: Screenplay = serde_json::from_value(doc).unwrap();
    let restored = otio_to_screenplay(&otio_from_screenplay(&sp, None)).unwrap();
    assert_eq!(restored.edit.sources["grove"].path, "trees.webm");
    assert_eq!(restored.edit.magnifiers, sp.edit.magnifiers);
    let restored = serde_json::to_value(restored).unwrap();
    assert_eq!(restored["edit"]["scenes"][0]["after"]["play"], true);
    assert_eq!(restored["edit"]["scenes"][0]["before"]["crop"]["width"], 80);
}

#[test]
fn clip_camera_and_crop_round_trip_and_use_scene_local_time() {
    let mut doc = comparison();
    let motion = json!({"kind":"clip","source":"grove","start_ms":0,"end_ms":1500,
        "crop":{"x":16,"y":9,"width":128,"height":72},
        "camera":[{"at_ms":0,"center":{"x":48,"y":45},"zoom":2.0},
                  {"at_ms":450,"center":{"x":112,"y":45},"zoom":2.0}]
    });
    doc["edit"]["scenes"]
        .as_array_mut()
        .unwrap()
        .push(motion.clone());
    let sp: Screenplay = serde_json::from_value(doc.clone()).unwrap();
    let restored = otio_to_screenplay(&otio_from_screenplay(&sp, None)).unwrap();
    assert_eq!(restored.edit.scenes[1], sp.edit.scenes[1]);
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut enc = WebmEncoder::create(
        &dir.path().join("trees.webm"),
        160,
        90,
        10,
        EncodeProfile::Offline,
        None,
    )
    .unwrap();
    let frame = RgbaImage::from_fn(160, 90, |x, _| {
        if x < 80 {
            Rgba([180, 0, 0, 255])
        } else {
            Rgba([0, 180, 0, 255])
        }
    });
    for i in 0..20 {
        enc.encode_rgba(&frame, i).unwrap();
    }
    enc.finish().unwrap();
    let path = dir.path().join("cut.json");
    let story = CompiledStory::compile_auto(&restored, &path).unwrap();
    let left = compose_frame_at_ms(&story, 800).unwrap();
    let right = compose_frame_at_ms(&story, 1310).unwrap();
    assert!(left[(80, 45)][0] > 140 && right[(80, 45)][1] > 140);
    doc["edit"]["scenes"][1]["ken_burns"] = json!({"kind":"zoom_in"});
    assert!(CompiledStory::compile_auto(&serde_json::from_value(doc).unwrap(), &path).is_err());
}

#[test]
fn each_pane_samples_its_own_clock_and_crop_without_frozen_tails() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("compare.json");
    let mut enc = WebmEncoder::create(
        &dir.path().join("trees.webm"),
        160,
        90,
        10,
        EncodeProfile::Offline,
        None,
    )
    .unwrap();
    for i in 0..20 {
        let frame = RgbaImage::from_fn(160, 90, |x, _| {
            let c = 20 + i * 10;
            if x < 80 {
                Rgba([c, 0, 0, 255])
            } else {
                Rgba([0, c, 0, 255])
            }
        });
        enc.encode_rgba(&frame, i as i64).unwrap();
    }
    enc.finish().unwrap();
    let compile =
        |doc: Value| CompiledStory::compile_auto(&serde_json::from_value(doc).unwrap(), &path);
    let mut doc = comparison();
    let s = compile(doc.clone()).unwrap();
    for t in [0, 300, 700] {
        let frame = compose_frame_at_ms(&s, t).unwrap();
        assert_eq!(frame.dimensions(), (160, 90));
        assert!(frame[(40, 74)][0].abs_diff((20 + t / 10) as u8) < 10);
        assert!(frame[(120, 74)][1].abs_diff((120 + t / 10) as u8) < 10);
    }
    doc["edit"]["scenes"][0]["before"]
        .as_object_mut()
        .unwrap()
        .remove("play");
    let hold = compile(doc.clone()).unwrap();
    assert_eq!(
        compose_frame_at_ms(&hold, 0).unwrap()[(40, 74)],
        compose_frame_at_ms(&hold, 600).unwrap()[(40, 74)]
    );
    for (key, val) in [
        ("at_ms", json!(1500)),
        ("at_ms", json!(-1)),
        ("crop", json!({"x":101,"y":0,"width":80,"height":90})),
    ] {
        let mut bad = doc.clone();
        bad["edit"]["scenes"][0]["after"][key] = val;
        assert!(compile(bad).is_err());
    }
}

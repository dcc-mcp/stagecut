use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::media::compose_frame_at_ms;
use stagecut::model::CompiledStory;
use stagecut::screenplay::Screenplay;

fn scene() -> Value {
    json!({
        "version":1,
        "render":{"width":128,"height":72,"fps":130},
        "edit":{
            "scenes":[
                {"kind":"image","path":"a.png","duration_ms":103},
                {"kind":"image","path":"a.png","duration_ms":397,
                 "transition_in":{"kind":"iris_open","duration_ms":220}}
            ],
            "graphics":[{"start_ms":0,"end_ms":500,
                "rect":{"x":0,"y":0,"width":128,"height":72},
                "source":{"kind":"image","path":"a.png"}}],
            "redactions":[{"start_ms":110,"end_ms":300,"style":"solid_black",
                "rect":{"x":10,"y":10,"width":44,"height":34}}]
        }
    })
}

#[test]
fn scenes_use_half_open_frames_and_mask_over_transitions_and_graphics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.json");
    RgbaImage::from_pixel(32, 18, Rgba([255; 4]))
        .save(dir.path().join("a.png"))
        .unwrap();
    let sp: Screenplay = serde_json::from_value(scene()).unwrap();
    let story = CompiledStory::compile_auto(&sp, &path).unwrap();
    let report = story.validate_report();
    assert_eq!(report.story_frames, 65);
    assert_eq!(report.scenes[0].end_frame, 14);
    assert_eq!(report.scenes[1].start_frame, 14);
    assert_eq!(report.scenes[1].end_frame, 65);
    for time in [109, 110, 220, 300] {
        let img = compose_frame_at_ms(&story, time).unwrap();
        let expected = if (110..300).contains(&time) { 0 } else { 255 };
        assert_eq!(img[(20, 20)][0], expected);
        assert_eq!(img[(80, 20)][0], 255);
    }
}

#[test]
fn reject_invalid_scene_parameters_before_encoding() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), []).unwrap();
    for (pointer, value, field) in [
        ("/edit/redactions/0/rect/x", json!(120), "redactions"),
        (
            "/edit/scenes/1/transition_in/duration_ms",
            json!(4),
            "transition_in",
        ),
        (
            "/edit/scenes/0/ken_burns",
            json!({"kind":"custom","start_zoom":0.0,
            "end_zoom":1.0,"start_center":[0.5,0.5],"end_center":[0.5,0.5]}),
            "ken_burns",
        ),
        ("/edit/sound", json!({"sfx":{"gain":5.0}}), "sfx.gain"),
    ] {
        let mut data = scene();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        data.pointer_mut(parent).unwrap()[key] = value;
        let sp = serde_json::from_value(data).unwrap();
        let err = CompiledStory::compile_auto(&sp, &dir.path().join("movie.json")).unwrap_err();
        assert!(err.to_string().contains(field), "{err:#}");
    }
}

#[test]
fn grade_wipe_and_scoped_graphics_match_canvas_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("story.json");
    RgbaImage::from_pixel(64, 36, Rgba([240, 40, 15, 255]))
        .save(dir.path().join("a.png"))
        .unwrap();
    std::fs::write(
        dir.path().join("test.cube"),
        "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1",
    )
    .unwrap();
    let mut data = scene();
    let edit = &mut data["edit"];
    edit["graphics"] = json!([]);
    edit["redactions"] = json!([]);
    edit["luts"] = json!([{"path":"test.cube","start_ms":100,"end_ms":400,"wipe_ms":200}]);
    let sp = serde_json::from_value(data.clone()).unwrap();
    let story = CompiledStory::compile_auto(&sp, &path).unwrap();
    let mid = compose_frame_at_ms(&story, 200).unwrap();
    assert_eq!(mid[(4, 4)].0, [15, 40, 240, 255]);
    assert_eq!(mid[(123, 4)].0, [240, 40, 15, 255]);
    assert_eq!(
        compose_frame_at_ms(&story, 400).unwrap()[(4, 4)].0,
        [240, 40, 15, 255]
    );
    data["edit"]["luts"][0]["mix"] = json!(1.01);
    let sp = serde_json::from_value(data).unwrap();
    assert!(CompiledStory::compile_auto(&sp, &path).is_err());
}

#[test]
fn project_roundtrip_keeps_scene_masks_and_luts() {
    let mut value = scene();
    value["edit"]["luts"] = json!([{"path":"alpine.cube","start_ms":0,"end_ms":400,"wipe_ms":200}]);
    let sp: Screenplay = serde_json::from_value(value).unwrap();
    let mut timeline = stagecut::otio::otio_from_screenplay(&sp, None);
    let loaded = stagecut::otio::otio_to_screenplay(&timeline).unwrap();
    assert_eq!(loaded.edit.redactions, sp.edit.redactions);
    assert_eq!(loaded.edit.luts[0].wipe_ms, 200);
    assert_eq!(loaded.edit.graphics.len(), 1);
    timeline.metadata.get_mut("stagecut").unwrap()["canvas_overlays"]["redactions"] =
        json!("broken");
    assert!(stagecut::otio::otio_to_screenplay(&timeline).is_err());
}

#[test]
fn recording_privacy_must_not_be_dropped_on_project_creation() {
    use stagecut::otio::{otio_from_screenplay, validate_otio, OtiodBundle};
    let mut data = scene();
    data["recording"] = json!({"path":"movie.mp4"});
    data["edit"]["scenes"] = json!([]);
    data["edit"]["clips"] = json!([{"start_ms":0,"end_ms":500}]);
    let sp = serde_json::from_value(data).unwrap();
    let tl = otio_from_screenplay(&sp, None);
    let report = validate_otio(&tl, None).unwrap();
    assert!(report.errors.iter().any(|msg| msg.contains("redactions")));
    assert!(report.warnings.iter().any(|msg| msg.contains("graphics")));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("unsafe.otiod");
    assert!(OtiodBundle::create(&dest, &tl).is_err());
    assert!(!dest.exists());
}

#[test]
fn preserve_subframe_times_and_project_asset_anchors() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), []).unwrap();
    let sp = serde_json::from_value(scene()).unwrap();
    let anchored = stagecut::template::resolve_project_assets(&sp, dir.path()).unwrap();
    let timeline = stagecut::otio::otio_from_screenplay(&anchored, None);
    let loaded = stagecut::otio::otio_to_screenplay(&timeline).unwrap();
    let doc = serde_json::to_value(loaded).unwrap();
    assert_eq!(doc["edit"]["scenes"][0]["duration_ms"], 103);
    for field in ["/edit/scenes/0/path", "/edit/graphics/0/source/path"] {
        assert!(std::path::Path::new(doc.pointer(field).unwrap().as_str().unwrap()).is_absolute());
    }
}

#[test]
fn supported_scene_overlays_are_not_ignored() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), []).unwrap();
    let mut data = scene();
    let rect = json!({"x":10,"y":10,"width":40,"height":30});
    data["edit"]["spotlights"] = json!([{"start_ms":0,"end_ms":200,"rect":rect}]);
    data["edit"]["highlights"] = data["edit"]["spotlights"].clone();
    data["edit"]["insets"] = json!([{"start_ms":0,"end_ms":200,"source_rect":rect}]);
    let sp = serde_json::from_value(data).unwrap();
    let story = CompiledStory::compile_auto(&sp, &dir.path().join("story.json")).unwrap();
    let lint = stagecut::qa::lint_screenplay(&story, &sp, None);
    assert!(!lint
        .issues
        .iter()
        .any(|issue| issue.code == "multi_scene_ignored_overlay"));
}

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::storyboard::process;
use std::fs;
use tempfile::tempdir;

fn board(mark: &RgbaImage, target: Value) -> anyhow::Result<Value> {
    let dir = tempdir()?;
    mark.save(dir.path().join("ref.png"))?;
    let spec = dir.path().join("board.json");
    fs::write(&spec,json!({"dimensions":{"width":320,"height":180},"shots":[
        {"image":"ref.png","target":target,"action":"Open the menu","start_ms":0,"end_ms":900,"zoom":1.5}
    ]}).to_string())?;
    process(&spec, None)
}

#[test]
fn reference_box_scales_to_recording_pixels_without_creating_events() {
    let mut img = RgbaImage::new(160, 90);
    for x in 32..96 {
        for y in 10..40 {
            if x == 32 || x == 95 || y == 10 || y == 39 {
                img[(x, y)] = Rgba([20, 200, 240, 255]);
            }
        }
    }
    let result = board(&img, json!({"kind":"box","color":"#14C8F0"})).unwrap();
    let shot = &result["shots"][0];
    assert_eq!(
        shot["target"],
        json!({"x":64.0,"y":20.0,"width":128.0,"height":60.0})
    );
    assert_eq!(shot["center"]["x"], 128.0);
    assert_eq!(shot["action"], "Open the menu");
    assert!(result.get("events").is_none());
    assert!(board(&img, json!({"kind":"arrow"})).is_err());
}

#[test]
fn arrowhead_not_tail_is_target_in_either_direction() {
    let mut img = RgbaImage::new(160, 90);
    let ink = Rgba([255, 0, 0, 255]);
    for x in 20..=120 {
        img[(x, 42)] = ink;
    }
    assert!(board(&img, json!({"kind":"arrow"})).is_err());
    for i in 0..=14 {
        img[(120 - i, 42 + i)] = ink;
        img[(120 - i, 42 - i)] = ink;
    }
    for (reference, x) in [
        (img.clone(), 120.),
        (image::imageops::flip_horizontal(&img), 39.),
    ] {
        let aim = board(&reference, json!({"kind":"arrow"})).unwrap();
        let px = aim["shots"][0]["center"]["x"].as_f64().unwrap();
        assert!((px - 2. * x).abs() < 2.);
    }
    for x in 20..=120 {
        img[(x, 70)] = ink;
    }
    for i in 0..=10 {
        img[(120 - i, 70 + i)] = ink;
        img[(120 - i, 70 - i)] = ink;
    }
    assert!(board(&img, json!({"kind":"arrow"})).is_err());
}

#[test]
fn arrow_at_the_edge_keeps_its_tip_centered() {
    let mut img = RgbaImage::new(160, 90);
    let red = Rgba([255, 0, 0, 255]);
    for x in 0..90 {
        img[(x, 40)] = red;
    }
    for offset in 0..12 {
        img[(offset, 40 + offset)] = red;
        img[(offset, 40 - offset)] = red;
    }
    let aim = board(&img, json!({"kind":"arrow"})).unwrap();
    assert_eq!(aim["shots"][0]["center"]["x"], 1.0);
}

#[test]
fn inconsistent_references_and_impossible_focus_fail_closed() {
    assert!(board(&RgbaImage::new(100, 100), json!({"kind":"arrow"})).is_err());
    let dir = tempdir().unwrap();
    let spec = dir.path().join("bad.json");
    fs::write(&spec,json!({"dimensions":{"width":320,"height":180},"shots":[
        {"start_ms":0,"end_ms":100,"target":{"kind":"rect","rect":{"x":20,"y":20,"width":20,"height":20}},
        "focus":{"x":100,"y":100,"width":100,"height":60}}
    ]}).to_string()).unwrap();
    assert!(process(&spec, None).is_err());
}

#[test]
fn apply_preserves_input_and_compiles_camera_without_overwriting() {
    if !stagecut::media::available_video_formats().is_ok_and(|formats| formats.contains(&"mp4")) {
        return;
    }
    let dir = tempdir().unwrap();
    let board = dir.path().join("board.json");
    let sp = dir.path().join("base.json");
    let output = dir.path().join("out.json");
    let recording = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/showcase/voxy-rig-capability-demo.mp4");
    fs::write(&sp,json!({
        "version":1,"recording":{"path":recording,"events":[{"type":"click","source_ms":220,"position":{"x":520,"y":360}}]},
        "edit":{"clips":[{"start_ms":0,"end_ms":2000}],"cover":{"at_ms":0}}
    }).to_string()).unwrap();
    fs::write(&board,json!({"dimensions":{"width":1280,"height":720},"shots":[
        {"start_ms":100,"end_ms":1800,"zoom":1.7,"target":{"kind":"rect","rect":{"x":400,"y":250,"width":240,"height":220}}}
    ]}).to_string()).unwrap();
    process(&board, Some((&sp, &output))).unwrap();
    let out = stagecut::screenplay::load_screenplay(&output).unwrap();
    assert_eq!(out.edit.camera[2].zoom, 1.7);
    assert_eq!(out.edit.camera[2].center.x, 520.0);
    assert!(out.edit.spotlights.is_empty());
    let mut explicit: Value = serde_json::from_slice(&fs::read(&board).unwrap()).unwrap();
    explicit["shots"][0]["spotlight"] = json!(true);
    fs::write(&board, explicit.to_string()).unwrap();
    let lit = dir.path().join("lit.json");
    process(&board, Some((&sp, &lit))).unwrap();
    assert_eq!(stagecut::screenplay::load_screenplay(&lit).unwrap().edit.spotlights.len(), 1);
    assert_eq!(out.edit.highlights.len(), 1);
    assert_eq!(out.recording.events.len(), 1);
    assert!(process(&board, Some((&sp, &output))).is_err());
    let mut cropped: Value = serde_json::from_slice(&fs::read(&sp).unwrap()).unwrap();
    cropped["edit"]["crop"] = json!({"x":0,"y":0,"width":160,"height":90});
    fs::write(&sp, cropped.to_string()).unwrap();
    let invalid = dir.path().join("outside.json");
    let err = process(&board, Some((&sp, &invalid))).unwrap_err();
    assert!(err.to_string().contains("outside edit.crop"));
    assert!(!invalid.exists());
}

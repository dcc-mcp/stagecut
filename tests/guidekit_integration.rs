use std::path::Path;
use std::process::Command;

use image::{Rgba, RgbaImage};
use serde_json::json;
use tempfile::tempdir;

use stagecut::annotation::annotate_screenshot;
use stagecut::compositor::Compositor;
use stagecut::media::VideoInfo;
use stagecut::model::CompiledStory;
use stagecut::screenplay::Screenplay;

#[test]
fn stagecut_annotate_renders_guidekit_wet_ink_chisel_and_marquee() {
    let dir = tempdir().unwrap();
    let in_png = dir.path().join("in.png");
    let ann_json = dir.path().join("ann.json");
    let out_png = dir.path().join("out.png");

    let base = RgbaImage::from_pixel(640, 360, Rgba([24, 28, 36, 255]));
    base.save(&in_png).unwrap();

    let payload = json!({
        "caption": "GuideKit native annotation inside StageCut",
        "ink_style": "hand",
        "theme": "dark",
        "marks": [
            {
                "kind": "brush",
                "id": "hi",
                "points": [{"x": 60, "y": 80}, {"x": 300, "y": 80}, {"x": 120, "y": 80}],
                "width": 22,
                "color": "yellow",
                "opacity": 0.44,
                "nib": "chisel_highlighter"
            },
            {
                "kind": "brush",
                "id": "ink",
                "points": [{"x": 80, "y": 170}, {"x": 180, "y": 130}, {"x": 290, "y": 195}],
                "width": 7,
                "color": "orange",
                "width_model": "physical_nib",
                "nib": "felt_pen"
            },
            {
                "kind": "marquee",
                "id": "roi",
                "bounds": {"x": 340, "y": 60, "width": 240, "height": 180},
                "dim_outside": 0.22,
                "label": "ROI"
            }
        ]
    });
    std::fs::write(&ann_json, serde_json::to_string_pretty(&payload).unwrap()).unwrap();

    let report = annotate_screenshot(&in_png, &ann_json, &out_png).unwrap();
    assert_eq!(report.dimensions[0], 640);
    assert!(report.dimensions[1] > 360);

    let out_img = image::open(&out_png).unwrap().to_rgba8();
    // Verify chisel highlighter painted warm yellow on the highlight bar (180, 80).
    let hi_px = out_img.get_pixel(180, 80);
    assert!(
        hi_px[0] > 80 && hi_px[1] > 65 && hi_px[0] > hi_px[2] + 55,
        "expected yellow highlight pixel, got {hi_px:?}"
    );

    // Verify outside marquee dim scrim darkened top-left corner (10, 10).
    let corner_px = out_img.get_pixel(10, 10);
    assert!(
        corner_px[0] < 24,
        "expected dimmed corner < 24, got {corner_px:?}"
    );
}

#[test]
fn stagecut_compositor_animates_edit_guidekit_cues_with_camera_tracking() {
    let sp_json = json!({
        "version": 1,
        "recording": { "path": "dummy.mp4" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 3000 }],
            "camera": [
                { "at_ms": 0, "center": [0.5, 0.5], "zoom": 1.0 },
                { "at_ms": 1500, "center": [0.6, 0.5], "zoom": 1.25 }
            ],
            "guidekit": [
                {
                    "start_ms": 200,
                    "end_ms": 2600,
                    "ink_style": "hand",
                    "theme": "dark",
                    "animate_pen": true,
                    "marks": [
                        {
                            "kind": "marquee",
                            "id": "sel",
                            "bounds": { "x": 200, "y": 90, "width": 240, "height": 160 },
                            "dim_outside": 0.2,
                            "label": "TRACKED"
                        },
                        {
                            "kind": "brush",
                            "id": "pen",
                            "points": [
                                { "x": 80, "y": 140 },
                                { "x": 160, "y": 110 },
                                { "x": 180, "y": 220 }
                            ],
                            "width": 7,
                            "color": "orange",
                            "width_model": "physical_nib",
                            "nib": "felt_pen"
                        }
                    ]
                }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 30 }
    });
    let sp: Screenplay = serde_json::from_value(sp_json).unwrap();
    let info = VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 3000.0,
        fps: 30.0,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    let story = CompiledStory::compile(&sp, Path::new("screenplay.json"), &info).unwrap();
    assert_eq!(story.guidekit.len(), 1);

    let comp = Compositor::new(&story);
    let src = RgbaImage::from_pixel(640, 360, Rgba([32, 36, 44, 255]));
    let f_before = comp.compose_frame(&story, &src, 50.0);
    let f_mid = comp.compose_frame(&story, &src, 800.0);
    let f_later = comp.compose_frame(&story, &src, 1400.0);

    assert_ne!(
        f_before.as_raw(),
        f_mid.as_raw(),
        "GuideKit cue should appear by 800ms"
    );
    assert_ne!(
        f_mid.as_raw(),
        f_later.as_raw(),
        "GuideKit marching ants + camera tracking should animate between 800ms and 1400ms"
    );
}

#[test]
fn stagecut_cli_exposes_guidekit_capabilities_schema_and_tools() {
    let bin = env!("CARGO_BIN_EXE_stagecut");
    for sub in ["capabilities", "schema", "tools"] {
        let out = Command::new(bin)
            .args(["guidekit", sub, "--json"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stagecut guidekit {sub} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(parsed.is_object());
    }
}

#[test]
fn stagecut_cli_exports_embedded_guidekit_web_sdk_and_recorder() {
    let bin = env!("CARGO_BIN_EXE_stagecut");
    let dir = tempdir().unwrap();
    let out_dir = dir.path().join("sdk-export");
    let out = Command::new(bin)
        .args([
            "guidekit",
            "web-sdk",
            "--out",
            out_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stagecut guidekit web-sdk failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["sdk"], "@guidekit/sdk");
    assert_eq!(parsed["mark_count"], 22);
    for rel in [
        "web_annotate.mjs",
        "guidekit-sdk/index.mjs",
        "guidekit-sdk/dom.mjs",
        "guidekit-sdk/canvas.mjs",
        "guidekit-sdk/index.d.ts",
        "guidekit-sdk/package.json",
    ] {
        let p = out_dir.join(rel);
        assert!(
            p.is_file(),
            "expected exported Web SDK file {}",
            p.display()
        );
        assert!(std::fs::metadata(&p).unwrap().len() > 200);
    }
}

#[test]
fn stagecut_otio_scene_round_trip_preserves_guidekit_cues() {
    let sp: Screenplay = serde_json::from_value(json!({
        "version": 1,
        "edit": {
            "sources": { "clip1": { "path": "demo.mp4" } },
            "scenes": [{
                "kind": "clip",
                "source": "clip1",
                "start_ms": 0,
                "end_ms": 2000
            }],
            "guidekit": [{
                "start_ms": 200,
                "end_ms": 1800,
                "marks": [{
                    "kind": "marquee",
                    "id": "sel",
                    "bounds": {"x": 100, "y": 80, "width": 320, "height": 180},
                    "label": "OTIO"
                }]
            }]
        },
        "render": {"width": 1280, "height": 720, "fps": 30}
    }))
    .unwrap();
    let tl = stagecut::otio::otio_from_screenplay(&sp, None);
    let round_tripped = stagecut::otio::otio_to_screenplay(&tl).unwrap();
    assert_eq!(round_tripped.edit.guidekit.len(), 1);
    assert_eq!(round_tripped.edit.guidekit[0].start_ms, 200);
    assert_eq!(round_tripped.edit.guidekit[0].end_ms, 1800);
}

#[test]
fn stagecut_guidekit_small_output_note_cards_never_panic() {
    let sp: Screenplay = serde_json::from_value(json!({
        "version": 1,
        "recording": {
            "path": "src.mp4"
        },
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 1000}],
            "guidekit": [{
                "start_ms": 100,
                "end_ms": 900,
                "targets": {
                    "t1": {"x": 200, "y": 140, "width": 120, "height": 40}
                },
                "marks": [
                    {
                        "kind": "note",
                        "id": "card-note",
                        "anchor": {"target_id": "t1"},
                        "heading": "Compact Card",
                        "body": "Must not panic on 320x180 output",
                        "placement": "right"
                    },
                    {
                        "kind": "note",
                        "id": "margin-note",
                        "appearance": "margin",
                        "badge_number": 1,
                        "anchor": {"target_id": "t1"},
                        "heading": "Margin",
                        "body": "Compact margin note",
                        "placement": "right"
                    }
                ]
            }]
        },
        "render": {"width": 320, "height": 180, "fps": 30}
    }))
    .unwrap();
    let info = VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 1000.0,
        fps: 30.0,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    let compiled = CompiledStory::compile(&sp, Path::new("story.json"), &info).unwrap();
    let comp = Compositor::new(&compiled);
    let src = RgbaImage::from_pixel(640, 360, Rgba([245, 247, 250, 255]));
    let frame = comp.compose_frame(&compiled, &src, 500.0);
    assert_eq!(frame.dimensions(), (320, 180));
}

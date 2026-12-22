use std::fs;
use std::path::Path;
use std::process::Command;

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::matting::{generate_matte, resolve_matte_source, MatteInput};
use stagecut::media::{EncodeProfile, WebmEncoder};
use stagecut::screenplay::{MattingConfig, Screenplay};
use tempfile::TempDir;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok()
}

fn make_source_video(path: &Path, w: u32, h: u32, fps: u32, frames: usize) {
    let mut enc = WebmEncoder::create(path, w, h, fps, EncodeProfile::Offline, None)
        .expect("create WebmEncoder");
    for i in 0..frames {
        let img = RgbaImage::from_pixel(w, h, Rgba([20, 40, 60, 255]));
        enc.encode_rgba(&img, i as i64).expect("encode frame");
    }
    enc.finish().expect("finish webm");
}

fn make_alpha_sequence(dir: &Path, w: u32, h: u32, count: usize, alpha: u8) {
    fs::create_dir_all(dir).unwrap();
    for i in 0..count {
        let img = RgbaImage::from_pixel(w, h, Rgba([220, 100, 50, alpha]));
        img.save(dir.join(format!("{}.png", i + 1))).unwrap();
    }
}

fn base_screenplay(root: &Path) -> Screenplay {
    let mut sp: Screenplay = serde_json::from_value(json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {},
        "render": { "width": 320, "height": 180, "fps": 10 }
    }))
    .expect("valid screenplay");
    sp.recording.path = "source.webm".into();
    sp.matting = Some(MattingConfig {
        source: String::new(),
        roi: stagecut::screenplay::Rect {
            x: 0.0,
            y: 0.0,
            width: 32.0,
            height: 32.0,
        },
        min_confidence: 0.45,
        feather: 0.0,
        max_fallback_ratio: 0.2,
    });
    sp.edit.clips = vec![stagecut::screenplay::Clip {
        start_ms: 0,
        end_ms: 300,
        speed: 1.0,
    }];
    sp.edit.graphics.clear();
    sp.edit.captions.clear();
    sp.edit.highlights.clear();
    sp.edit.redactions.clear();
    sp.edit.camera.clear();
    sp.edit.spotlights.clear();
    sp.edit.magnifiers.clear();
    sp.edit.insets.clear();
    sp.edit.chapters.clear();
    sp.edit.cover = Default::default();
    sp.edit.crop = None;
    sp.edit.backdrop = None;
    sp.edit.watermark = None;
    let _ = root;
    sp
}

fn write_screenplay(root: &Path, sp: &Screenplay) -> std::path::PathBuf {
    let path = root.join("screenplay.json");
    fs::write(&path, serde_json::to_string_pretty(sp).unwrap()).unwrap();
    path
}

#[test]
fn empty_source_resolves_to_primary_recording() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 10);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);

    let resolved = resolve_matte_source(&sp, &path, "").unwrap();
    assert_eq!(resolved, root.join("source.webm"));
}

#[test]
fn named_source_resolves_edit_sources_key() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 10);
    make_source_video(&root.join("named.webm"), 160, 90, 10, 10);
    let mut sp = base_screenplay(root);
    sp.edit.sources.insert(
        "presenter".into(),
        stagecut::screenplay::Recording {
            path: "named.webm".into(),
            ..Default::default()
        },
    );
    let path = write_screenplay(root, &sp);

    let resolved = resolve_matte_source(&sp, &path, "presenter").unwrap();
    assert_eq!(resolved, root.join("named.webm"));
    assert!(resolve_matte_source(&sp, &path, "missing").is_err());
}

#[test]
fn out_screenplay_binding_uses_canvas_coordinates_and_clamped_end_ms() {
    if !ffmpeg_available() {
        eprintln!("skipping matting output test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // 3 frames at 10 fps -> 300 ms, fractional rounding would otherwise emit 301 ms.
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");

    let report = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence {
            directory: root.join("alpha"),
        },
        &out_dir,
        300,
        10,
    )
    .unwrap();

    let graphic = report.graphic.clone().unwrap();
    assert!(graphic.end_ms <= 300);
    assert_eq!(graphic.rect.width, 64);
    assert_eq!(graphic.rect.height, 64);
    assert_eq!(graphic.rect.x, 0);
    assert_eq!(graphic.rect.y, 0);
    match &graphic.source {
        stagecut::screenplay::GraphicSource::Sequence { directory, fps } => {
            assert_eq!(directory, "matte-frames");
            assert_eq!(*fps, 10);
        }
        other => panic!("expected sequence source, got {other:?}"),
    }
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 3);

    // The emitted graphic must validate cleanly in the output screenplay.
    let mut edited = sp.clone();
    edited.matting = Some(config);
    edited.edit.graphics.push(graphic);
    let edited_path = write_screenplay(root, &edited);
    let compiled = stagecut::model::CompiledStory::compile_auto(&edited, &edited_path);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
}

#[test]
fn fallback_gate_preserves_existing_output() {
    if !ffmpeg_available() {
        eprintln!("skipping matting fallback test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 0);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let mut config = sp.matting.clone().unwrap();
    config.max_fallback_ratio = 0.1;
    let out_dir = root.join("matte-frames");
    fs::create_dir_all(&out_dir).unwrap();
    let sentinel = out_dir.join("1.png");
    fs::write(&sentinel, b"original").unwrap();

    let err = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence {
            directory: root.join("alpha"),
        },
        &out_dir,
        300,
        10,
    )
    .unwrap_err();
    assert!(err.to_string().contains("fallback ratio"), "{err}");
    assert_eq!(fs::read(&sentinel).unwrap(), b"original");
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 1);
    assert_eq!(
        fs::read_dir(root)
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("staging"))
            .count(),
        0
    );
}

#[test]
fn report_json_uses_correct_schema_name() {
    let report = json!({"schema": stagecut::matting::MATTE_SCHEMA});
    assert_eq!(report["schema"], "stagecut.matte.v1");
    let parsed: Value = report;
    assert_eq!(parsed["schema"].as_str(), Some("stagecut.matte.v1"));
}

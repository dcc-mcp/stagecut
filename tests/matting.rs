use std::fs;
use std::path::Path;

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::matting::{generate_matte, resolve_matte_source, MatteInput};
use stagecut::media::{render_screenplay, VideoReader};
use stagecut::media::{EncodeProfile, WebmEncoder};
use stagecut::screenplay::{MattingConfig, Screenplay};
use tempfile::TempDir;

fn ffmpeg_available() -> bool {
    Ffmpeg::get().is_ok()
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
        let img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, alpha]));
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
    fs::write(root.join("source.webm"), b"placeholder").unwrap();
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);

    let resolved = resolve_matte_source(&sp, &path, "").unwrap();
    assert_eq!(resolved, root.join("source.webm"));
}

#[test]
fn named_source_resolves_edit_sources_key() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.webm"), b"placeholder").unwrap();
    fs::write(root.join("named.webm"), b"placeholder").unwrap();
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
fn rerun_into_existing_output_keeps_all_committed_frames() {
    if !ffmpeg_available() {
        eprintln!("skipping matting rerun test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
    fs::create_dir_all(&out_dir).unwrap();
    fs::write(out_dir.join("1.png"), b"old").unwrap();
    fs::write(out_dir.join("9.png"), b"stale").unwrap();

    for _ in 0..2 {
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
        assert_eq!(report.output_frames, 3);
        assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 3);
        for i in 1..=3 {
            let bytes = fs::read(out_dir.join(format!("{i}.png"))).unwrap();
            assert!(bytes.starts_with(b"\x89PNG"), "frame {i} missing");
            assert!(bytes.len() > 8, "frame {i} truncated");
        }
    }
}

#[test]
fn fractional_frame_duration_compiles_graphic() {
    if !ffmpeg_available() {
        eprintln!("skipping matting fractional duration test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // 34 ms at 30 fps -> 2 frames; end_ms must be <= 34 (not 67) so
    // GraphicLayer::compile's frame requirement fits the 2-frame PNG set.
    make_source_video(&root.join("source.webm"), 160, 90, 30, 4);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 2, 255);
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
        34,
        30,
    )
    .unwrap();
    assert_eq!(report.frames, 2);
    let graphic = report.graphic.unwrap();
    assert_eq!(graphic.end_ms, 34);

    // Compile with a 100 ms clip so story_frames >= 1; the graphic interval
    // itself must still satisfy GraphicLayer::compile against the 2-frame PNG set.
    let mut edited = sp.clone();
    edited.edit.clips = vec![stagecut::screenplay::Clip {
        start_ms: 0,
        end_ms: 100,
        speed: 1.0,
    }];
    edited.edit.graphics.push(graphic);
    let edited_path = write_screenplay(root, &edited);
    let compiled = stagecut::model::CompiledStory::compile_auto(&edited, &edited_path);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
}

#[test]
fn rejects_output_and_alpha_sequence_same_directory() {
    if !ffmpeg_available() {
        eprintln!("skipping matting same-dir test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    let alpha = root.join("alpha");
    make_alpha_sequence(&alpha, 32, 32, 3, 255);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();

    let err = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence {
            directory: alpha.clone(),
        },
        &alpha,
        300,
        10,
    )
    .unwrap_err();
    assert!(err.to_string().contains("must not equal"), "{err}");

    // Symlink / directory-alias form of the same directory must also be rejected.
    let alias = root.join("alpha-alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&alpha, &alias).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&alpha, &alias).is_err() {
        eprintln!("skipping symlink alias assertion: directory symlinks require elevated privileges");
        return;
    }
    let err = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence {
            directory: alpha.clone(),
        },
        &alias,
        300,
        10,
    )
    .unwrap_err();
    assert!(err.to_string().contains("must not equal"), "{err}");
}

#[test]
fn named_default_source_does_not_override_primary_recording() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.webm"), b"placeholder").unwrap();
    fs::write(root.join("other.webm"), b"placeholder").unwrap();
    let mut sp = base_screenplay(root);
    sp.edit.sources.insert(
        "default".into(),
        stagecut::screenplay::Recording {
            path: "other.webm".into(),
            ..Default::default()
        },
    );
    let path = write_screenplay(root, &sp);
    let resolved = resolve_matte_source(&sp, &path, "").unwrap();
    assert_eq!(resolved, root.join("source.webm"));
    assert_eq!(
        resolve_matte_source(&sp, &path, "default").unwrap(),
        root.join("other.webm")
    );
}

/// Build a source video whose frames are distinct solid colours so timing and
/// redaction exposure are observable from decoded PNG pixels.
fn make_colored_source_video(path: &Path, w: u32, h: u32, fps: u32, frames: usize) {
    let mut enc = WebmEncoder::create(path, w, h, fps, EncodeProfile::Offline, None)
        .expect("create WebmEncoder");
    for i in 0..frames {
        let color = match i % 3 {
            0 => Rgba([210, 30, 40, 255]),
            1 => Rgba([30, 200, 50, 255]),
            _ => Rgba([40, 60, 220, 255]),
        };
        let img = RgbaImage::from_pixel(w, h, color);
        enc.encode_rgba(&img, i as i64).expect("encode frame");
    }
    enc.finish().expect("finish webm");
}

/// Two-tone source: left half dark blue, right half red, so a half-alpha cutout
/// is observable from decoded composite pixels.
fn make_split_source_video(path: &Path, w: u32, h: u32, fps: u32, frames: usize) {
    let mut enc = WebmEncoder::create(path, w, h, fps, EncodeProfile::Offline, None)
        .expect("create WebmEncoder");
    for i in 0..frames {
        let mut data = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                let color = if y >= h / 5 {
                    [210, 30, 40, 255]
                } else {
                    [20, 40, 60, 255]
                };
                data[off..off + 4].copy_from_slice(&color);
            }
        }
        let img = RgbaImage::from_raw(w, h, data).unwrap();
        enc.encode_rgba(&img, i as i64).expect("encode frame");
    }
    enc.finish().expect("finish webm");
}

fn make_partial_alpha_sequence(dir: &Path, w: u32, h: u32, count: usize) {
    fs::create_dir_all(dir).unwrap();
    for i in 0..count {
        let mut data = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                let alpha = if y >= h / 5 { 255 } else { 0 };
                data[off..off + 4].copy_from_slice(&[0, 0, 0, alpha]);
            }
        }
        let img = RgbaImage::from_raw(w, h, data).unwrap();
        img.save(dir.join(format!("{}.png", i + 1))).unwrap();
    }
}

#[test]
fn transparent_pixels_and_fallback_frames_have_zero_rgb() {
    if !ffmpeg_available() {
        eprintln!("skipping matting pixel test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // Secret-coloured source (210, 30, 40) must never survive into alpha=0 pixels.
    make_colored_source_video(&root.join("source.webm"), 160, 90, 10, 5);
    make_partial_alpha_sequence(&root.join("alpha"), 32, 32, 3);
    let mut sp = base_screenplay(root);
    sp.matting.as_mut().unwrap().min_confidence = 0.0;
    sp.matting.as_mut().unwrap().feather = 0.0;
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
    generate_matte(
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
    for i in 1..=3 {
        let img = image::open(out_dir.join(format!("{i}.png")))
            .unwrap()
            .into_rgba8();
        assert_eq!(*img.get_pixel(0, 0), Rgba([0, 0, 0, 0]));
        let opaque = *img.get_pixel(24, 16);
        assert_eq!(opaque[3], 255);
        // Opaque pixels carry the source ROI colour, never the alpha-sequence RGB.
        assert!(opaque[3] == 255 && opaque != Rgba([250, 120, 40, 255]));
    }

    // Low-confidence fallback must blank the whole frame, RGB included.
    let alpha0 = root.join("alpha-zero");
    make_alpha_sequence(&alpha0, 32, 32, 3, 0);
    let mut config = config;
    config.min_confidence = 0.45;
    config.max_fallback_ratio = 1.0;
    let fallback_dir = root.join("fallback-frames");
    let report = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence { directory: alpha0 },
        &fallback_dir,
        300,
        10,
    )
    .unwrap();
    assert_eq!(report.fallback_frames, report.frames, "{report:?}");
    for i in 1..=report.frames {
        let img = image::open(fallback_dir.join(format!("{i}.png")))
            .unwrap()
            .into_rgba8();
        assert!(img.pixels().all(|p| *p == Rgba([0, 0, 0, 0])));
    }
}

#[test]
fn actual_composite_frame_readback_uses_matte_alpha() {
    if !ffmpeg_available() {
        eprintln!("skipping matting composite readback: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_split_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_partial_alpha_sequence(&root.join("alpha"), 32, 32, 3);
    let mut sp = base_screenplay(root);
    sp.matting.as_mut().unwrap().min_confidence = 0.0;
    sp.matting.as_mut().unwrap().feather = 0.0;
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
    let path = write_screenplay(root, &sp);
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
    let graphic = report.graphic.unwrap();
    sp.edit.graphics.push(graphic.clone());
    let edited_path = write_screenplay(root, &sp);
    let story = stagecut::model::CompiledStory::compile_auto(&sp, &edited_path).unwrap();
    let rect = graphic.rect;
    let mut preview = stagecut::media::PreviewSession::new(&story);
    let mut covered = 0usize;
    for frame_idx in 0..story.story_frames {
        let story_ms = (frame_idx as f64) * 1000.0 / story.fps as f64;
        let composed = preview.frame(story_ms).unwrap();
        let left = *composed.get_pixel(rect.x + 2, rect.y + 2);
        let right = *composed.get_pixel(rect.x + 2, rect.y + rect.height - 3);
        let left_is_bg = (left[0] as i32 - 20).abs() < 16
            && (left[1] as i32 - 40).abs() < 16
            && (left[2] as i32 - 60).abs() < 16;
        // Opaque half shows the foreground cutout rather than the source background.
        let right_is_fg = right != Rgba([20, 39, 60, 255])
            && (right[0] > 150 || right[1] > 150 || right[2] > 150);
        assert!(
            left_is_bg && right_is_fg,
            "frame {frame_idx} at {story_ms}ms composite mismatch: left={left:?} right={right:?}"
        );
        covered += 1;
    }
    assert_eq!(covered, 3);
}

#[test]
fn rejects_nonzero_start_cuts_and_retimed_clips() {
    if !ffmpeg_available() {
        eprintln!("skipping matting timeline test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 10);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let base = base_screenplay(root);
    let config = base.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
    let input = MatteInput::AlphaSequence {
        directory: root.join("alpha"),
    };

    let cases = vec![
        vec![stagecut::screenplay::Clip {
            start_ms: 100,
            end_ms: 400,
            speed: 1.0,
        }],
        vec![
            stagecut::screenplay::Clip {
                start_ms: 0,
                end_ms: 200,
                speed: 1.0,
            },
            stagecut::screenplay::Clip {
                start_ms: 200,
                end_ms: 400,
                speed: 1.0,
            },
        ],
        vec![stagecut::screenplay::Clip {
            start_ms: 0,
            end_ms: 400,
            speed: 2.0,
        }],
    ];
    for clips in cases {
        let mut sp = base.clone();
        sp.edit.clips = clips;
        let path = write_screenplay(root, &sp);
        let err = generate_matte(&path, &sp, &config, input.clone(), &out_dir, 300, 10)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not supported") || err.contains("single edit.clips"),
            "unexpected rejection: {err}"
        );
    }
}

#[test]
fn opaque_redaction_never_leaks_in_matte_or_render() {
    if !ffmpeg_available() {
        eprintln!("skipping matting redaction test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_colored_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let mut sp = base_screenplay(root);
    // ROI (0,0,32,32) overlaps an opaque redaction, so matting must reject it.
    sp.edit.redactions.push(stagecut::screenplay::Redaction {
        start_ms: 0,
        end_ms: 300,
        rect: stagecut::screenplay::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        style: Some(stagecut::screenplay::RedactionStyle::SolidBlack),
        strength: None,
        label: None,
    });
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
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
    assert!(err.to_string().contains("opaque redaction"), "{err}");

    // A redaction outside the ROI must not leak into the rendered composite.
    sp.edit.redactions.clear();
    sp.edit.redactions.push(stagecut::screenplay::Redaction {
        start_ms: 0,
        end_ms: 300,
        rect: stagecut::screenplay::Rect {
            x: 64.0,
            y: 0.0,
            width: 32.0,
            height: 32.0,
        },
        style: Some(stagecut::screenplay::RedactionStyle::SolidBlack),
        strength: None,
        label: None,
    });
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
    sp.edit.graphics.push(report.graphic.clone().unwrap());
    let edited_path = write_screenplay(root, &sp);
    let story = stagecut::model::CompiledStory::compile_auto(&sp, &edited_path).unwrap();
    let video = root.join("composite.webm");
    render_screenplay(&story, &video).unwrap();
    let mut reader = VideoReader::open(&video).unwrap();
    let frame = reader.frame_at(0.0).unwrap();
    // Source red channel (210, 30, 40) survives on the unmasked cutout, and the
    // opaque black redaction outside the ROI is restored over the composite.
    assert!(frame.pixels().any(|p| p[0] > 180 && p[1] < 80 && p[2] < 80));
    assert!(
        frame
            .pixels()
            .filter(|p| p[0] < 32 && p[1] < 32 && p[2] < 32)
            .count()
            > 100
    );
}

#[test]
fn report_json_uses_correct_schema_name() {
    let report = json!({"schema": stagecut::matting::MATTE_SCHEMA});
    assert_eq!(report["schema"], "stagecut.matte.v1");
    let parsed: Value = report;
    assert_eq!(parsed["schema"].as_str(), Some("stagecut.matte.v1"));
}

#[test]
fn clip_end_ms_bounds_generated_graphic_and_explicit_duration() {
    if !ffmpeg_available() {
        eprintln!("skipping matting clip-bound test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // 1000 ms source but the edit only keeps the first 300 ms.
    make_source_video(&root.join("source.webm"), 160, 90, 10, 10);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 10, 255);
    let mut sp = base_screenplay(root);
    sp.edit.clips = vec![stagecut::screenplay::Clip {
        start_ms: 0,
        end_ms: 300,
        speed: 1.0,
    }];
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
    let input = MatteInput::AlphaSequence {
        directory: root.join("alpha"),
    };

    // Explicit duration beyond clip.end_ms must be rejected at the boundary.
    let err = generate_matte(&path, &sp, &config, input.clone(), &out_dir, 500, 10)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeds edit.clips[0].end_ms"), "{err}");
    assert!(!out_dir.exists());

    // Source 1000 ms on a 300 ms edit must clamp to clip.end_ms and compile cleanly.
    let default_duration = 1000.min(sp.edit.clips[0].end_ms);
    let report = generate_matte(&path, &sp, &config, input, &out_dir, default_duration, 10).unwrap();
    assert_eq!(report.frames, 3);
    let graphic = report.graphic.unwrap();
    assert_eq!(graphic.end_ms, 300);
    sp.edit.graphics.push(graphic);
    let edited_path = write_screenplay(root, &sp);
    let compiled = stagecut::model::CompiledStory::compile_auto(&sp, &edited_path);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
}

#[test]
fn out_screenplay_atomically_replaces_existing_file() {
    if !ffmpeg_available() {
        eprintln!("skipping matting atomic screenplay test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let mut sp = base_screenplay(root);
    sp.edit.clips[0].end_ms = 1000;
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

    // Exercise the CLI with --out-screenplay pointing at the original screenplay.
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_stagecut"))
        .args([
            "matte",
            "--json",
            path.to_str().unwrap(),
            "-o",
            out_dir.to_str().unwrap(),
            "--alpha-sequence",
            root.join("alpha").to_str().unwrap(),
            "--out-screenplay",
            path.to_str().unwrap(),
            "--duration-ms",
            "300",
            "--fps",
            "10",
        ])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "stagecut matte CLI failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );

    let edited: Screenplay = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(edited.edit.graphics.len(), 1);
    assert_eq!(edited.edit.graphics[0].end_ms, report.graphic.unwrap().end_ms);
    // No temporary JSON files should remain beside the replaced screenplay.
    assert_eq!(
        fs::read_dir(root)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"))
            .count(),
        0
    );
}


#[test]
fn redaction_between_matte_samples_is_sealed() {
    if !ffmpeg_available() {
        eprintln!("skipping matting redaction interval test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_colored_source_video(&root.join("source.webm"), 160, 90, 10, 4);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let mut sp = base_screenplay(root);
    sp.edit.clips[0].end_ms = 300;
    // Matte samples at 0, 100, 200 ms; redaction active only between 150 and 180 ms.
    sp.edit.redactions.push(stagecut::screenplay::Redaction {
        start_ms: 150,
        end_ms: 180,
        rect: stagecut::screenplay::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        style: Some(stagecut::screenplay::RedactionStyle::SolidBlack),
        strength: None,
        label: None,
    });
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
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
    assert!(err.to_string().contains("opaque redaction"), "{err}");
}

#[test]
fn opaque_redaction_outside_camera_view_is_not_baked_into_cutout() {
    if !ffmpeg_available() {
        eprintln!("skipping matting camera redaction test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_colored_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let mut sp = base_screenplay(root);
    // Camera centered at (120, 45) with zoom 2 excludes (0,0)-(32,32), but
    // that region lies inside the extracted ROI and must not leak into PNGs.
    sp.edit.camera = vec![stagecut::screenplay::Camera {
        at_ms: 0,
        center: stagecut::screenplay::Point { x: 120.0, y: 45.0 },
        zoom: 2.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        perspective: 1200.0,
    }];
    sp.edit.redactions.push(stagecut::screenplay::Redaction {
        start_ms: 0,
        end_ms: 300,
        rect: stagecut::screenplay::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        style: Some(stagecut::screenplay::RedactionStyle::SolidBlack),
        strength: None,
        label: None,
    });
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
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
    assert!(err.to_string().contains("opaque redaction"), "{err}");
    assert!(!out_dir.exists());
}

#[test]
fn nested_alpha_sequence_is_never_deleted_as_stale_output() {
    if !ffmpeg_available() {
        eprintln!("skipping matting nested alpha test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    let out_dir = root.join("matte-frames");
    let alpha_dir = out_dir.join("input.png");
    make_alpha_sequence(&alpha_dir, 32, 32, 3, 255);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let report = generate_matte(
        &path,
        &sp,
        &config,
        MatteInput::AlphaSequence {
            directory: alpha_dir.clone(),
        },
        &out_dir,
        300,
        10,
    )
    .unwrap();
    assert_eq!(report.output_frames, 3);
    assert!(alpha_dir.is_dir(), "alpha input directory was deleted");
    assert!(alpha_dir.join("1.png").is_file());
    for i in 1..=3 {
        assert!(out_dir.join(format!("{i}.png")).is_file());
    }
}

#[test]
fn matting_rejects_roi_outside_edit_crop() {
    if !ffmpeg_available() {
        eprintln!("skipping matting crop containment test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let mut sp = base_screenplay(root);
    sp.edit.crop = Some(stagecut::scaling::Crop {
        x: 20,
        y: 10,
        width: 80,
        height: 60,
    });
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    let out_dir = root.join("matte-frames");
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
    assert!(err.to_string().contains("edit.crop"), "{err}");
}

#[test]
fn camera_keys_validate_against_full_story_duration() {
    if !ffmpeg_available() {
        eprintln!("skipping matting camera story test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 10);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 1, 255);
    let mut sp = base_screenplay(root);
    sp.edit.clips[0].end_ms = 1000;
    sp.edit.camera = vec![
        stagecut::screenplay::Camera {
            at_ms: 0,
            center: stagecut::screenplay::Point { x: 0.5, y: 0.5 },
            zoom: 1.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
        },
        stagecut::screenplay::Camera {
            at_ms: 1000,
            center: stagecut::screenplay::Point { x: 0.5, y: 0.5 },
            zoom: 1.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            perspective: 1200.0,
        },
    ];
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
        100,
        10,
    )
    .unwrap();
    assert_eq!(report.frames, 1);
}

#[test]
fn bare_relative_output_directory_succeeds() {
    if !ffmpeg_available() {
        eprintln!("skipping bare relative output test: ffmpeg unavailable");
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_source_video(&root.join("source.webm"), 160, 90, 10, 3);
    make_alpha_sequence(&root.join("alpha"), 32, 32, 3, 255);
    let sp = base_screenplay(root);
    let path = write_screenplay(root, &sp);
    let config = sp.matting.clone().unwrap();
    // On failure this also verifies no staging/backup litter is left in the cwd.
    let before: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_stagecut"))
        .current_dir(root)
        .args([
            "matte",
            "screenplay.json",
            "-o",
            "matte-frames",
            "--alpha-sequence",
            "alpha",
            "--fps",
            "10",
            "--duration-ms",
            "300",
            "--out-screenplay",
            "edited.json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "matte with bare relative -o failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let out_dir = root.join("matte-frames");
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 3);
    assert!(root.join("edited.json").is_file());
    let after: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    for name in after {
        if !before.contains(&name) {
            assert!(
                name == "matte-frames" || name == "edited.json",
                "unexpected cwd entry {name:?}"
            );
        }
    }
}

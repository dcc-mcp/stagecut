use std::f32::consts::TAU;
use std::fs;
use std::path::Path;

use image::{Rgba, RgbaImage};
use stagecut::annotation::annotate_screenshot;
use stagecut::capture::encode_capture;
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::media::{
    inspect_video, render_screenplay, render_single_frame, EncodeProfile, WebmEncoder,
};
use stagecut::model::{format_shortcut, CompiledStory};
use stagecut::motion::{cubic_bezier_ease_out, sample_motion_curve, CursorTrack};
use stagecut::record::system_audio::{AudioChunk, SystemAudioQueue};
use stagecut::scaling::{catmull_rom, resample_bicubic, Crop, View};
use stagecut::screenplay::{
    checked_example_screenplay, parse_hex_color, proportional_even_height, screenplay_schema,
    Platform, Screenplay,
};
use tempfile::TempDir;

#[cfg(windows)]
#[test]
fn windows_skill_forwards_cli_exit_status() {
    use std::process::Command;

    let cli = env!("CARGO_BIN_EXE_stagecut");
    let resolver_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins/stagecut/skills/stagecut/scripts");
    for (argument, should_succeed) in [("--version", true), ("invalid-subcommand", false)] {
        let direct = Command::new(cli).arg(argument).output().unwrap();
        assert_eq!(direct.status.success(), should_succeed);
        let wrapped = Command::new("cmd.exe")
            .current_dir(&resolver_dir)
            .env("STAGECUT_BIN", cli)
            .args(["/d", "/c", "stagecut.cmd", argument])
            .output()
            .unwrap();
        assert_eq!(wrapped.status.code(), direct.status.code(), "{argument}");
    }
}

fn ffmpeg_available() -> bool {
    Ffmpeg::get().is_ok()
}

fn make_gradient_frame(w: u32, h: u32, shift: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let r = ((x + shift) % 256) as u8;
            let g = ((y * 2 + shift) % 256) as u8;
            let b = (((x ^ y) + shift) % 256) as u8;
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
    img
}

fn create_synthetic_webm(path: &Path, w: u32, h: u32, fps: u32, frames: usize, with_audio: bool) {
    let mut enc = WebmEncoder::create(
        path,
        w,
        h,
        fps,
        EncodeProfile::Offline,
        if with_audio { Some(2) } else { None },
    )
    .expect("create WebmEncoder");

    for i in 0..frames {
        let img = make_gradient_frame(w, h, (i as u32) * 5);
        enc.encode_rgba(&img, i as i64).expect("encode frame");
    }

    if with_audio {
        let total_samples = ((frames as f64) * 48_000.0 / (fps as f64)).round() as usize;
        let mut stereo = Vec::with_capacity(total_samples * 2);
        for s in 0..total_samples {
            let t = s as f32 / 48_000.0;
            let v = (TAU * 440.0 * t).sin() * 0.25;
            stereo.push(v);
            stereo.push(v);
        }
        enc.push_audio_samples(&stereo).expect("push audio");
    }

    enc.finish().expect("finish webm");
}

#[test]
fn schema_has_expected_defs_and_valid_example() {
    let schema = screenplay_schema();
    assert_eq!(schema["title"], "Screenplay");
    let render = &schema["properties"]["render"];
    let fps = stagecut::screenplay::Render::default().fps;
    assert_eq!(render["default"]["fps"], fps);
    assert!(render["description"]
        .as_str()
        .unwrap()
        .contains(&format!("{fps} fps")));
    let defs = schema["$defs"].as_object().expect("$defs object");
    for key in [
        "Recording",
        "Edit",
        "Render",
        "Clip",
        "Cover",
        "Audio",
        "Camera",
        "Caption",
        "Overlay",
        "Redaction",
        "Spotlight",
        "Backdrop",
        "BackdropSource",
        "Event",
        "Style",
        "Crop",
        "Rect",
        "Point",
        "Dimensions",
        "Platform",
        "Button",
        "TypingDisplay",
    ] {
        assert!(defs.contains_key(key), "missing $defs.{key}");
    }

    let example_val = checked_example_screenplay();
    let sp: Screenplay = serde_json::from_value(example_val).expect("example parses");
    assert_eq!(sp.version, 1);
    assert_eq!(sp.edit.clips.len(), 3);
}

#[test]
fn shortcut_formatting_matches_all_platforms() {
    assert_eq!(
        format_shortcut(Platform::Macos, &["CMD".into(), "SHIFT".into()], "K"),
        "⌘ ⇧ K"
    );
    assert_eq!(
        format_shortcut(Platform::Macos, &["CTRL".into(), "OPTION".into()], "Enter"),
        "⌃ ⌥ ↵"
    );
    assert_eq!(
        format_shortcut(Platform::Windows, &["CMD".into(), "CTRL".into()], "Escape"),
        "Super + Ctrl + Esc"
    );
    assert_eq!(
        format_shortcut(Platform::Linux, &["ALT".into(), "SHIFT".into()], "ArrowLeft"),
        "Alt + Shift + ←"
    );
}

#[test]
fn color_and_dimension_helpers() {
    assert_eq!(parse_hex_color("#4a8fff").unwrap(), [0x4a, 0x8f, 0xff]);
    assert!(parse_hex_color("4a8fff").is_err());
    assert!(parse_hex_color("#12345").is_err());
    assert_eq!(proportional_even_height(960, 1920, 1080), 540);
    assert_eq!(proportional_even_height(640, 640, 360), 360);
}

#[test]
fn cubic_bezier_and_catmull_rom_properties() {
    assert_eq!(cubic_bezier_ease_out(0.0), 0.0);
    assert_eq!(cubic_bezier_ease_out(1.0), 1.0);
    let mid = cubic_bezier_ease_out(0.5);
    assert!(mid > 0.8 && mid < 0.99, "ease-out midpoint was {mid}");

    assert!((catmull_rom(0.0) - 1.0).abs() < 1e-12);
    assert!(catmull_rom(1.0).abs() < 1e-12);
    assert!(catmull_rom(2.0).abs() < 1e-12);

    let src = make_gradient_frame(64, 36, 0);
    let crop = Crop {
        x: 0,
        y: 0,
        width: 64,
        height: 36,
    };
    let view = View::from_camera(
        crop,
        stagecut::motion::CameraState {
            center_norm: [0.5, 0.5],
            zoom: 1.0,
        },
        64,
        36,
    );
    let same = resample_bicubic(&src, view, 64, 36);
    assert_eq!(same.as_raw(), src.as_raw());

    let zoomed_view = View::from_camera(
        crop,
        stagecut::motion::CameraState {
            center_norm: [0.5, 0.5],
            zoom: 2.0,
        },
        64,
        36,
    );
    let zoomed = resample_bicubic(&src, zoomed_view, 64, 36);
    assert_eq!(zoomed.dimensions(), (64, 36));
}

#[test]
fn system_audio_queue_handles_gaps_and_overlaps() {
    let mut q = SystemAudioQueue::new(2);
    q.push(AudioChunk {
        pts_samples: 1000,
        samples: vec![0.5; 200],
    });
    assert_eq!(q.written_samples(), 100);

    q.push(AudioChunk {
        pts_samples: 2100,
        samples: vec![0.25; 200],
    });
    assert_eq!(q.written_samples(), 1200);
    let all = q.drain_all();
    assert_eq!(all.len(), 2400);
    assert_eq!(all[0], 0.5);
    assert_eq!(all[400], 0.0);
    assert_eq!(*all.last().unwrap(), 0.25);
}

#[test]
fn annotate_screenshot_works_without_ffmpeg() {
    let dir = TempDir::new().expect("tempdir");
    let raw_png = dir.path().join("raw.png");
    make_gradient_frame(320, 180, 12).save(&raw_png).unwrap();

    let ann_json = dir.path().join("ann.json");
    fs::write(
        &ann_json,
        r#"{"caption":"Standalone screenshot annotation","highlights":[{"x":40,"y":30,"width":120,"height":80}],"redactions":[{"x":5,"y":5,"width":30,"height":15}]}"#,
    )
    .unwrap();
    let ann_png = dir.path().join("annotated.png");
    let ann_rep = annotate_screenshot(&raw_png, &ann_json, &ann_png).expect("annotate");
    assert_eq!(ann_rep.dimensions[0], 320);
    assert!(ann_rep.dimensions[1] > 180);
    assert_eq!(ann_rep.mime_type, "image/png");
    // Non-overwriting check
    assert!(annotate_screenshot(&raw_png, &ann_json, &ann_png).is_err());
}

#[test]
fn e2e_render_with_audio_frame_and_encode_capture() {
    if !ffmpeg_available() {
        eprintln!("Skipping FFmpeg E2E test: set STAGECUT_FFMPEG_DIR to FFmpeg 8.1 shared libraries to enable");
        return;
    }

    let dir = TempDir::new().expect("tempdir");

    let src_audio_webm = dir.path().join("source_audio.webm");
    create_synthetic_webm(&src_audio_webm, 320, 180, 24, 72, true);
    let info = inspect_video(&src_audio_webm).expect("inspect source_audio.webm");
    assert_eq!(info.width, 320);
    assert_eq!(info.height, 180);
    assert_eq!(info.codec, "vp9");
    assert_eq!(info.pixel_format, "yuv420p");
    assert_eq!(info.audio_streams, 1);

    let sp_audio_path = dir.path().join("sp_audio.json");
    let sp_audio_json = serde_json::json!({
        "version": 1,
        "recording": {
            "path": "source_audio.webm",
            "platform": "windows",
            "events": [
                { "type": "move", "source_ms": 0, "position": { "x": 40, "y": 40 } },
                { "type": "shortcut", "source_ms": 500, "key": "S", "modifiers": ["CTRL"] },
                { "type": "click", "source_ms": 1000, "position": { "x": 260, "y": 120 } },
                { "type": "typing", "source_ms": 1500, "display": { "mode": "count", "characters": 6 } }
            ]
        },
        "edit": {
            "clips": [{ "start_ms": 500, "end_ms": 2500, "speed": 1.0 }],
            "cover": { "at_ms": 800 },
            "audio": { "source_track": 0 },
            "camera": [
                { "at_ms": 0, "center": { "x": 160, "y": 90 }, "zoom": 1.0 },
                { "at_ms": 600, "center": { "x": 220, "y": 110 }, "zoom": 1.4 }
            ],
            "captions": [{ "start_ms": 0, "end_ms": 1800, "text": "Audio preserved at 1x" }],
            "highlights": [{ "start_ms": 400, "end_ms": 1400, "rect": { "x": 180, "y": 70, "width": 100, "height": 80 } }],
            "redactions": [{ "start_ms": 0, "end_ms": 2000, "rect": { "x": 10, "y": 10, "width": 50, "height": 20 } }],
            "style": { "accent": "#4a8fff" }
        },
        "render": { "width": 320, "height": 180, "fps": 24 }
    });
    fs::write(&sp_audio_path, serde_json::to_string_pretty(&sp_audio_json).unwrap()).unwrap();

    let sp: Screenplay = serde_json::from_value(sp_audio_json).unwrap();
    let story = CompiledStory::compile(&sp, &sp_audio_path, &info).expect("compile audio story");
    assert_eq!(story.audio_source_track, Some(0));
    assert_eq!(story.story_frames, 48);

    let track = CursorTrack::build(&story);
    assert!(track.sample_at(500.0).is_some());
    assert!(!sample_motion_curve(&story, 100).is_empty());

    let out_audio_webm = dir.path().join("demo_audio.webm");
    let report = render_screenplay(&story, &out_audio_webm).expect("render with audio");
    assert_eq!(report.frames, 49);
    assert_eq!(report.story_frames, 48);
    assert_eq!(report.audio_streams, 1);
    assert_eq!(report.source_audio_track, Some(0));
    assert_eq!(report.codec, "vp9");
    assert_eq!(report.pixel_format, "yuv420p");

    assert!(render_screenplay(&story, &out_audio_webm).is_err());

    let frame_png = dir.path().join("frame800.png");
    render_single_frame(&story, 800, &frame_png).expect("render single frame");
    assert!(frame_png.is_file());

    let cap_dir = dir.path().join("cap");
    fs::create_dir_all(&cap_dir).unwrap();
    make_gradient_frame(320, 180, 0).save(cap_dir.join("f0.png")).unwrap();
    make_gradient_frame(320, 180, 50).save(cap_dir.join("f1.png")).unwrap();
    let manifest_path = cap_dir.join("manifest.json");
    fs::write(
        &manifest_path,
        serde_json::json!({
            "viewport": { "width": 320, "height": 180, "dpr": 1 },
            "source": "unit-test",
            "stopEpochSeconds": 1002.0,
            "events": [
                { "type": "pointermove", "epochSeconds": 1000.0, "x": 10, "y": 20, "button": 0 },
                { "type": "click", "epochSeconds": 1001.0, "x": 160, "y": 90, "button": 0 }
            ],
            "frames": [
                { "file": "f0.png", "epochSeconds": 1000.0, "metadata": { "offsetTop": 0, "pageScaleFactor": 1 } },
                { "file": "f1.png", "epochSeconds": 1001.0, "metadata": { "offsetTop": 0, "pageScaleFactor": 1 } }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let encoded_cap = dir.path().join("captured.webm");
    let cap_res = encode_capture(&manifest_path, &encoded_cap, 24).expect("encode-capture");
    assert_eq!(cap_res.capture.frames, 48);
    let sidecar: serde_json::Value =
        serde_json::from_slice(&fs::read(encoded_cap.with_extension("json")).unwrap()).unwrap();
    assert_eq!(sidecar["capture"]["runtime"]["current_version"], env!("STAGECUT_BUILD_VERSION"));
    assert_eq!(sidecar["capture"]["runtime"], serde_json::to_value(&cap_res.capture.runtime).unwrap());
    assert!(sidecar["recording"].get("runtime").is_none());
    assert_eq!(cap_res.recording.events.len(), 2);
    assert!(encoded_cap.with_extension("json").is_file());

    if stagecut::media::available_video_formats().unwrap().contains(&"mp4") {
        let encoded = std::process::Command::new(env!("CARGO_BIN_EXE_stagecut"))
            .arg("encode-capture")
            .arg(&manifest_path)
            .args(["--fps", "24", "--json"])
            .output()
            .unwrap();
        assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
        let default_mp4 = manifest_path.with_extension("capture.mp4");
        assert_eq!(inspect_video(&default_mp4).unwrap().codec, "h264");
        assert!(default_mp4.with_extension("json").is_file());
    }
}

#[test]
fn e2e_share_with_graphics_recorded_dialogue_and_subtitles() {
    use std::process::Command;

    if !ffmpeg_available() {
        assert!(std::env::var_os("STAGECUT_REQUIRE_MP4").is_none());
        return;
    }
    let formats = stagecut::media::available_video_formats().unwrap();
    let mp4 = formats.contains(&"mp4");
    if std::env::var_os("STAGECUT_REQUIRE_MP4").is_some() {
        assert!(mp4, "the packaged FFmpeg runtime must encode MP4");
    }

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    create_synthetic_webm(&root.join("source.webm"), 160, 90, 24, 36, true);
    let sequence = root.join("sequence");
    fs::create_dir(&sequence).unwrap();
    RgbaImage::from_pixel(4, 4, Rgba([250, 13, 10, 255]))
        .save(sequence.join("element-09.png")).unwrap();
    RgbaImage::from_pixel(4, 4, Rgba([10, 20, 245, 255]))
        .save(sequence.join("element-10.png")).unwrap();
    let mut badge = RgbaImage::from_pixel(4, 4, Rgba([10, 235, 20, 255]));
    badge.put_pixel(0, 0, Rgba([255, 255, 255, 0]));
    badge.save(root.join("badge.png")).unwrap();

    let screenplay = serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 1000 }],
            "cover": { "at_ms": 100 },
            "audio": { "source_track": 0 },
            "graphics": [
                { "start_ms": 0, "end_ms": 1000, "rect": { "x": 8, "y": 8, "width": 4, "height": 4 },
                  "source": { "kind": "image", "path": "badge.png" } },
                { "start_ms": 0, "end_ms": 1000, "rect": { "x": 20, "y": 8, "width": 4, "height": 4 },
                  "source": { "kind": "sequence", "directory": "sequence", "fps": 2 } }
            ]
        },
        "render": { "width": 160, "height": 90, "fps": 24 }
    });
    let story_file = root.join("demo.json");
    fs::write(&story_file, screenplay.to_string()).unwrap();
    let story = CompiledStory::compile(
        &serde_json::from_value(screenplay).unwrap(),
        &story_file,
        &inspect_video(&root.join("source.webm")).unwrap(),
    ).unwrap();

    for (time, expected) in [(100, [250, 13, 10, 255]), (600, [10, 20, 245, 255])] {
        let path = root.join(format!("frame-{time}.png"));
        render_single_frame(&story, time, &path).unwrap();
        let frame = image::open(path).unwrap().into_rgba8();
        assert_eq!(frame.get_pixel(21, 9).0, expected);
        assert_eq!(frame.get_pixel(9, 9).0, [10, 235, 20, 255]);
        assert_ne!(frame.get_pixel(8, 8).0, [255, 255, 255, 255]);
    }

    let narration = root.join("narration.json");
    fs::write(&narration, serde_json::json!({
        "version": 1,
        "source_audio_gain": 0.15,
        "cues": [
            { "start_ms": 100, "end_ms": 700,
              "audio": { "kind": "recorded", "path": "source.webm", "offset_ms": 100 },
              "subtitles": { "en": "Ready", "zh-CN": "\u{51c6}\u{5907}", "ar": "\u{062c}\u{0627}\u{0647}\u{0632}" } },
            { "start_ms": 740, "end_ms": 995, "subtitles": { "en": "Done" } }
        ]
    }).to_string()).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_stagecut"));
    command.current_dir(root).args(["render", "demo.json", "--narration", "narration.json", "--json"]);
    let (video, codec) = if mp4 { ("demo.mp4", "h264") } else {
        command.args(["-o", "demo.webm"]);
        ("demo.webm", "vp9")
    };
    let run = command.output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let report: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(report["codec"], codec);
    assert_eq!(report["audio_streams"], 1);
    assert_eq!(report["frames"], 25);
    assert_eq!(report["subtitles"].as_array().unwrap().len(), 3);
    assert!(root.join(video).is_file());
    let chinese_track = root.join(format!("{video}.zh-cn.srt"));
    let chinese = fs::read_to_string(&chinese_track).unwrap();
    assert_eq!(chinese, "1\n00:00:00,142 --> 00:00:00,742\n\u{51c6}\u{5907}\n\n");

    if mp4 {
        let second = root.join("demo.webm");
        let report = stagecut::media::render_screenplay_with_narration(&story, &second, Some(&narration)).unwrap();
        assert_eq!(report.codec, "vp9");
        assert_eq!(fs::read_to_string(&chinese_track).unwrap(), chinese);
        assert_eq!(fs::read_to_string(root.join("demo.webm.zh-cn.srt")).unwrap(), chinese);
    }

    // An existing subtitle must prevent a second render from replacing it or publishing a video.
    let retry = root.join("retry.webm");
    fs::write(root.join("retry.webm.en.srt"), "keep").unwrap();
    let result = stagecut::media::render_screenplay_with_narration(&story, &retry, Some(&narration));
    assert!(result.is_err());
    assert!(!retry.exists());
    assert!(!root.join("retry.webm.ar.srt").exists());
    assert_eq!(fs::read_to_string(root.join("retry.webm.en.srt")).unwrap(), "keep");
}

#[test]
fn omitted_render_uses_720p_30fps_and_preserves_source_aspect_ratio() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let settings: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 1000}],
            "cover": {"at_ms": 0}
        }
    })).unwrap();
    let info = VideoInfo {
        width: 240, height: 240, duration_ms: 1000.0, codec: "vp9".into(),
        pixel_format: "yuv420p".into(), fps: 30.0, audio_streams: 0,
    };
    let story = CompiledStory::compile(&settings, Path::new("screenplay.json"), &info).unwrap();
    assert_eq!(story.output_width, 1280);
    assert_eq!(story.output_height, 720);
    assert_eq!(story.fps, 30);

    let red = Rgba([255, 0, 0, 255]);
    let frame = Compositor::new(&story).compose_frame(&story, &RgbaImage::from_pixel(240, 240, red), 0.0);
    assert_eq!(*frame.get_pixel(279, 360), Rgba([0, 0, 0, 255]));
    assert_eq!(*frame.get_pixel(280, 360), red);
    assert_eq!(*frame.get_pixel(999, 360), red);
    assert_eq!(*frame.get_pixel(1000, 360), Rgba([0, 0, 0, 255]));
}

#[test]
fn click_ripples_drag_trail_and_labeled_highlight_render() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let info = VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 3000.0,
        codec: "vp9".into(),
        pixel_format: "yuv420p".into(),
        fps: 24.0,
        audio_streams: 0,
    };

    // Empty highlight label must be rejected
    let bad: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 2000 }],
            "cover": { "at_ms": 0 },
            "highlights": [
                { "start_ms": 100, "end_ms": 900, "rect": { "x": 40, "y": 40, "width": 80, "height": 40 }, "label": "   " }
            ]
        }
    }))
    .unwrap();
    assert!(CompiledStory::compile(&bad, Path::new("screenplay.json"), &info).is_err());

    let settings: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {
            "path": "source.webm",
            "events": [
                { "type": "click", "source_ms": 500, "position": { "x": 160, "y": 180 }, "button": "left" },
                { "type": "double_click", "source_ms": 1200, "position": { "x": 320, "y": 180 }, "button": "right" },
                { "type": "drag", "source_ms": 2200, "from": { "x": 200, "y": 120 }, "to": { "x": 440, "y": 240 }, "button": "left" }
            ]
        },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 2600 }],
            "cover": { "at_ms": 0 },
            "highlights": [
                {
                    "start_ms": 200,
                    "end_ms": 1000,
                    "rect": { "x": 420, "y": 140, "width": 140, "height": 60 },
                    "label": "Toggle CrownVis"
                }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 24 }
    }))
    .unwrap();

    let story = CompiledStory::compile(&settings, Path::new("screenplay.json"), &info).unwrap();
    let track = CursorTrack::build(&story);

    // Single click emits 1 ripple; double-click emits 2 staggered ripples
    assert_eq!(track.click_ripples_at(580.0).len(), 1);
    assert_eq!(track.click_ripples_at(1360.0).len(), 2);

    let bg = RgbaImage::from_pixel(640, 360, Rgba([0, 0, 0, 255]));
    let comp = Compositor::new(&story);

    // At 580ms: click ripple around (160, 180) and labeled highlight above (420, 140) must paint non-black pixels
    let f_click = comp.compose_frame(&story, &bg, 580.0);
    let ripple_lit = (130..190)
        .flat_map(|x| (150..210).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = f_click.get_pixel(x, y);
            p[0] > 10 || p[1] > 10 || p[2] > 10
        })
        .count();
    assert!(ripple_lit > 40, "expected visible click ripple pixels, got {ripple_lit}");

    // Label callout pill renders just above y=140 around x=420..560
    let label_lit = (420..560)
        .flat_map(|x| (105..138).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = f_click.get_pixel(x, y);
            p[0] > 20 || p[1] > 20 || p[2] > 20
        })
        .count();
    assert!(label_lit > 80, "expected visible highlight label badge pixels, got {label_lit}");

    // Mid-drag (~2120ms, after approach waypoint) must render active drag segment
    let sample = track.sample_at(2120.0).unwrap();
    assert!(track.active_drag_at(2120.0, sample.position).is_some());
    let f_drag = comp.compose_frame(&story, &bg, 2120.0);
    let drag_lit = (190..450)
        .flat_map(|x| (110..250).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = f_drag.get_pixel(x, y);
            p[0] > 10 || p[1] > 10 || p[2] > 10
        })
        .count();
    assert!(drag_lit > 30, "expected visible drag trail pixels, got {drag_lit}");
}

#[test]
fn frosted_and_solid_black_redaction_styles_work() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let info = VideoInfo {
        width: 320,
        height: 180,
        duration_ms: 1000.0,
        codec: "vp9".into(),
        pixel_format: "yuv420p".into(),
        fps: 24.0,
        audio_streams: 0,
    };

    // High-contrast striped text-like image
    let mut striped = RgbaImage::new(320, 180);
    for y in 0..180 {
        for x in 0..320 {
            let v = if (x / 2) % 2 == 0 { 20 } else { 230 };
            striped.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }

    // Default redaction_style is "frosted" (opaque gray core).
    let frosted_sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 1000 }],
            "cover": { "at_ms": 0 },
            "redactions": [{ "start_ms": 0, "end_ms": 1000, "rect": { "x": 40, "y": 40, "width": 120, "height": 40 } }]
        },
        "render": { "width": 320, "height": 180, "fps": 24 }
    }))
    .unwrap();
    let frosted_story = CompiledStory::compile(&frosted_sp, Path::new("sp.json"), &info).unwrap();
    let f_frosted = Compositor::new(&frosted_story).compose_frame(&frosted_story, &striped, 200.0);
    let p_mid = f_frosted.get_pixel(100, 60);
    // Subtle frosted blur must be brighter than black, smooth (no harsh stripes), and not blown-out white
    assert!((30..100).contains(&p_mid[0]) && p_mid[0].abs_diff(p_mid[2]) <= 8, "expected subtle frosted blur, got {p_mid:?}");
    let p_adj = f_frosted.get_pixel(102, 60);
    assert!((p_mid[0] as i32 - p_adj[0] as i32).abs() < 12, "expected blurred smoothness");

    // Privacy: the frosted output must not depend on the source pixels inside the
    // redacted region. The same geometry over a bright red vs. dark green region
    // must produce byte-identical pixels — no average color or shape leaks.
    let mut red_region = RgbaImage::from_pixel(320, 180, Rgba([0, 0, 0, 255]));
    let mut green_region = RgbaImage::from_pixel(320, 180, Rgba([0, 0, 0, 255]));
    for y in 0..180 {
        for x in 0..320 {
            let inside = (40..160).contains(&x) && (40..80).contains(&y);
            if inside {
                red_region.put_pixel(x, y, Rgba([240, 20, 20, 255]));
                green_region.put_pixel(x, y, Rgba([20, 200, 40, 255]));
            }
        }
    }
    let comp_frosted = Compositor::new(&frosted_story);
    let f_red = comp_frosted.compose_frame(&frosted_story, &red_region, 200.0);
    let f_green = comp_frosted.compose_frame(&frosted_story, &green_region, 200.0);
    for y in 40..80 {
        for x in 40..160 {
            assert_eq!(
                f_red.get_pixel(x, y),
                f_green.get_pixel(x, y),
                "frosted redaction leaked source color at ({x},{y})"
            );
        }
    }

    // Explicit solid_black remains pure opaque black
    let black_sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 1000 }],
            "cover": { "at_ms": 0 },
            "redactions": [{ "start_ms": 0, "end_ms": 1000, "rect": { "x": 40, "y": 40, "width": 120, "height": 40 } }],
            "style": { "redaction_style": "solid_black" }
        },
        "render": { "width": 320, "height": 180, "fps": 24 }
    }))
    .unwrap();
    let black_story = CompiledStory::compile(&black_sp, Path::new("sp.json"), &info).unwrap();
    let f_black = Compositor::new(&black_story).compose_frame(&black_story, &striped, 200.0);
    assert_eq!(*f_black.get_pixel(100, 60), Rgba([0, 0, 0, 255]));
}

#[test]
fn drag_start_does_not_overwrite_preceding_click_button() {
    use stagecut::model::CompiledStory;
    use stagecut::screenplay::{Button, Screenplay};

    let info = stagecut::media::VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 3000.0,
        codec: "vp9".into(),
        pixel_format: "yuv420p".into(),
        fps: 24.0,
        audio_streams: 0,
    };
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {
            "path": "source.webm",
            "events": [
                { "type": "click", "source_ms": 500, "position": { "x": 200, "y": 120 }, "button": "right" },
                { "type": "drag", "source_ms": 700, "from": { "x": 200, "y": 120 }, "to": { "x": 440, "y": 240 }, "button": "left" }
            ]
        },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 2600 }],
            "cover": { "at_ms": 0 }
        }
    }))
    .unwrap();
    let story = CompiledStory::compile(&sp, Path::new("screenplay.json"), &info).unwrap();
    let track = CursorTrack::build(&story);

    // The click ripple at 550ms must still be tinted Right even though a left
    // drag starts from the same position shortly afterward.
    let ripples = track.click_ripples_at(550.0);
    assert_eq!(ripples.len(), 1, "expected the preceding click's ripple");
    assert!(
        matches!(ripples[0].button, Button::Right),
        "drag must not overwrite the click's recorded button"
    );
}

#[test]
fn long_highlight_label_is_fit_to_badge() {
    use stagecut::compositor::{fit_text_width, measure_text_width};

    let long = "This is an extremely long highlight label that will not fit inside the badge";
    let fitted = fit_text_width(long, 17.0, 120.0);
    assert!(measure_text_width(&fitted, 17.0) <= 120.0, "fitted label must respect the badge width");
    assert!(fitted.ends_with('…'), "clipped label must end with an ellipsis");
    assert_eq!(fit_text_width("Short", 17.0, 120.0), "Short", "fitting labels stay unchanged");
}

#[test]
fn segmented_chapter_bar_and_caption_hud_render() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let info = VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 4000.0,
        codec: "vp9".into(),
        pixel_format: "yuv420p".into(),
        fps: 24.0,
        audio_streams: 0,
    };

    // Overlapping chapters must be rejected
    let bad: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 4000 }],
            "cover": { "at_ms": 0 },
            "chapters": [
                { "start_ms": 0, "end_ms": 2200, "title": "Intro" },
                { "start_ms": 2000, "end_ms": 4000, "title": "Demo" }
            ]
        }
    }))
    .unwrap();
    assert!(CompiledStory::compile(&bad, Path::new("sp.json"), &info).is_err());

    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 4000 }],
            "cover": { "at_ms": 0 },
            "captions": [{ "start_ms": 500, "end_ms": 3500, "text": "Checking segmented progress HUD" }],
            "chapters": [
                { "start_ms": 0, "end_ms": 1500, "title": "Model Gate" },
                { "start_ms": 1500, "end_ms": 3000, "title": "Skeleton & Skin" },
                { "start_ms": 3000, "end_ms": 4000, "title": "Control Rig" }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 24 }
    }))
    .unwrap();

    let story = CompiledStory::compile(&sp, Path::new("sp.json"), &info).unwrap();
    let band_h = stagecut::model::chapter_bar_band_height(story.output_height);
    let bg = RgbaImage::from_pixel(640, 360, Rgba([0, 0, 0, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 2250.0);

    // Default chapter bar placement is TOP inside a dedicated reserved header strip (zero overlap with footage)
    let top_lit = (16..624)
        .flat_map(|x| (0..band_h).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = frame.get_pixel(x, y);
            p[0] > 30 || p[1] > 30 || p[2] > 30
        })
        .count();
    assert!(top_lit > 140, "expected visible top chapter progress bar inside dedicated band, got {top_lit}");
}

#[test]
fn watermark_logo_and_text_render_with_chapter_clearance() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    let logo = RgbaImage::from_pixel(32, 32, Rgba([255, 80, 20, 255]));
    logo.save(&logo_path).unwrap();

    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 2000}],
            "cover": {"at_ms": 0},
            "chapters": [
                {"start_ms": 0, "end_ms": 1000, "title": "Intro"},
                {"start_ms": 1000, "end_ms": 2000, "title": "Demo"}
            ],
            "style": {
                "chapter_bar_position": "bottom"
            },
            "watermark": {
                "image": "logo.png",
                "text": "DCC-MCP",
                "position": "bottom_right",
                "opacity": 0.85,
                "height": 28,
                "margin": 16
            }
        }
    }))
    .unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 2000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &dir.path().join("screenplay.json"), &info).unwrap();
    assert_eq!(story.fps, 30);

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 500.0);

    // Logo pixels (bright orange) must appear in bottom-right region ABOVE the 36px chapter scrim
    let mut orange_hits = 0usize;
    for y in 610..678 {
        for x in 1050..1270 {
            let p = frame.get_pixel(x, y).0;
            if p[0] > 180 && p[1] < 120 && p[2] < 60 {
                orange_hits += 1;
            }
        }
    }
    assert!(orange_hits > 100, "expected watermark logo pixels above chapter bar, got {orange_hits}");
}

#[test]
fn text_only_watermark_renders_on_tiny_canvas() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 1000}],
            "cover": {"at_ms": 0},
            "watermark": {"text": "Brand"}
        },
        "render": {"width": 64, "height": 36, "fps": 24}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 64,
        height: 36,
        duration_ms: 1000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 24.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();

    // Previously clamp(12.0, 9.0) panicked here for a text-only watermark.
    let bg = RgbaImage::from_pixel(64, 36, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 500.0);
    assert_eq!(frame.dimensions(), (64, 36));
}

#[test]
fn watermark_uses_720p_reference_scale() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 1000}],
            "cover": {"at_ms": 0},
            "watermark": {
                "image": "logo.png",
                "position": "top_left",
                "opacity": 1.0
            }
        }
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 1000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 500.0);

    // Default height 28 and margin 18 are 720p reference pixels; at 720p the
    // logo must be 28px tall and inset 18px from the left/top edges.
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    for (x, y, p) in frame.enumerate_pixels() {
        if p[0] > 200 && p[1] < 60 && p[2] < 60 {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    assert_eq!(min_x, 18, "logo left inset must use 720p scale");
    assert_eq!(min_y, 18, "logo top inset must use 720p scale");
    assert_eq!(max_y - min_y + 1, 28, "logo height must use 720p scale");
}

#[test]
fn wide_watermark_logo_leaves_room_for_text() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    RgbaImage::from_pixel(1000, 100, Rgba([200, 60, 20, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 1000}],
            "cover": {"at_ms": 0},
            "watermark": {
                "image": "logo.png",
                "text": "BRAND",
                "position": "bottom_right",
                "opacity": 1.0,
                "height": 120
            }
        },
        "render": {"width": 320, "height": 180, "fps": 24}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 1000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();

    // compose_frame takes a source-resolution frame and resamples to render size.
    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 500.0);

    // Near-white pixels mean the label survived; an oversized logo used to
    // push it off-canvas entirely.
    let mut text_hits = 0usize;
    let mut logo_max_x = 0u32;
    for (x, y, p) in frame.enumerate_pixels() {
        if p[0] > 180 && p[1] > 180 && p[2] > 180 {
            text_hits += 1;
        }
        if p[0] > 150 && p[1] < 100 && p[2] < 80 && y > 100 {
            logo_max_x = logo_max_x.max(x);
        }
    }
    assert!(text_hits > 0, "watermark text must stay inside the canvas");
    assert!(logo_max_x < 320, "logo must not extend past the canvas");
}

#[test]
fn watermark_clears_fast_forward_indicator() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    RgbaImage::from_pixel(32, 32, Rgba([0, 255, 0, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 12000, "speed": 6.0}],
            "cover": {"at_ms": 0},
            "chapters": [{"start_ms": 0, "end_ms": 2000, "title": "Fast"}],
            "style": {"chapter_bar_position": "top"},
            "watermark": {
                "image": "logo.png",
                "position": "top_right",
                "opacity": 1.0
            }
        },
        "render": {"width": 320, "height": 180, "fps": 24}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 12000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();
    assert!(!story.fast_forward.is_empty(), "fast-forward interval expected");

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 1000.0);

    // The fast-forward pill bottom is 22 (margin) + 37 (pill) + chapter
    // clearance (~23) ~= 82. The watermark must start below it.
    let mut logo_min_y = u32::MAX;
    for (_x, y, p) in frame.enumerate_pixels() {
        if p[1] > 200 && p[0] < 60 && p[2] < 60 {
            logo_min_y = logo_min_y.min(y);
        }
    }
    assert!(logo_min_y < u32::MAX, "watermark logo must render");
    assert!(logo_min_y > 82, "watermark must not overlap the fast-forward pill");
}

#[test]
fn watermark_stays_visible_on_small_canvas_with_fast_forward() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    RgbaImage::from_pixel(32, 32, Rgba([0, 255, 0, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 12000, "speed": 6.0}],
            "cover": {"at_ms": 0},
            "chapters": [{"start_ms": 0, "end_ms": 2000, "title": "Fast"}],
            "style": {"chapter_bar_position": "top"},
            "watermark": {
                "image": "logo.png",
                "position": "top_right",
                "opacity": 1.0
            }
        },
        "render": {"width": 160, "height": 64, "fps": 24, "fit": true}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 12000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();
    assert!(!story.fast_forward.is_empty(), "fast-forward interval expected");

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 1000.0);

    // The fast-forward clearance alone would push the logo start below y=64,
    // clipping every row. The watermark must fall back to a visible position.
    let mut logo_hits = 0usize;
    for (_x, _y, p) in frame.enumerate_pixels() {
        if p[1] > 200 && p[0] < 60 && p[2] < 60 {
            logo_hits += 1;
        }
    }
    assert!(logo_hits > 0, "watermark logo must remain visible on a small canvas");
}

#[test]
fn top_right_watermark_clears_bottom_chapter_bar_on_small_canvas() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    RgbaImage::from_pixel(32, 32, Rgba([0, 255, 0, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 12000, "speed": 6.0}],
            "cover": {"at_ms": 0},
            "chapters": [{"start_ms": 0, "end_ms": 2000, "title": "Fast"}],
            "style": {"chapter_bar_position": "bottom"},
            "watermark": {
                "image": "logo.png",
                "position": "top_right",
                "opacity": 1.0,
                "margin": 60
            }
        },
        "render": {"width": 160, "height": 64, "fps": 24, "fit": true}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 12000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();
    assert!(
        !story.fast_forward.is_empty(),
        "fast-forward interval expected"
    );

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 1000.0);

    let band_h = stagecut::model::chapter_bar_band_height(frame.height());
    let chapter_bar_top = frame.height().saturating_sub(band_h);
    let mut logo_hits = 0usize;
    let mut logo_max_y = 0u32;
    for (_x, y, p) in frame.enumerate_pixels() {
        if p[1] > 200 && p[0] < 60 && p[2] < 60 {
            logo_hits += 1;
            logo_max_y = logo_max_y.max(y);
        }
    }
    assert!(
        logo_hits > 0,
        "watermark logo must remain visible on a small canvas"
    );
    assert!(
        logo_max_y < chapter_bar_top,
        "top-right watermark must clear the bottom chapter bar: logo bottom {logo_max_y}, chapter bar starts at {chapter_bar_top}"
    );
}

#[test]
fn top_right_watermark_clears_fast_forward_pill_with_bottom_chapters() {
    use stagecut::compositor::Compositor;
    use stagecut::media::VideoInfo;

    let dir = tempfile::tempdir().unwrap();
    let logo_path = dir.path().join("logo.png");
    // Opaque green logo so any overlap with the dark fast-forward pill is obvious.
    RgbaImage::from_pixel(32, 32, Rgba([0, 255, 0, 255]))
        .save(&logo_path)
        .unwrap();
    let sp_path = dir.path().join("screenplay.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": {"path": "source.webm"},
        "edit": {
            "clips": [{"start_ms": 0, "end_ms": 12000, "speed": 6.0}],
            "cover": {"at_ms": 0},
            "chapters": [{"start_ms": 0, "end_ms": 2000, "title": "Fast"}],
            "style": {"chapter_bar_position": "bottom"},
            "watermark": {
                "image": "logo.png",
                "position": "top_right",
                "opacity": 1.0,
                "margin": 60
            }
        },
        "render": {"width": 160, "height": 100, "fps": 24, "fit": true}
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let info = VideoInfo {
        width: 1280,
        height: 720,
        duration_ms: 12000.0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
        fps: 30.0,
        audio_streams: 0,
    };
    let story = CompiledStory::compile(&sp, &sp_path, &info).unwrap();
    assert!(!story.fast_forward.is_empty(), "fast-forward interval expected");

    let bg = RgbaImage::from_pixel(1280, 720, Rgba([20, 24, 30, 255]));
    let frame = Compositor::new(&story).compose_frame(&story, &bg, 1000.0);

    // A fast-forward pill is drawn near (120, 52). The watermark is opaque and
    // painted last, so a collision replaces the dark pill pixels with green.
    // Assert the pill's right half stays dark and that the logo remains visible.
    let mut logo_hits = 0usize;
    for (x, y, p) in frame.enumerate_pixels() {
        if p[1] > 200 && p[0] < 60 && p[2] < 60 {
            logo_hits += 1;
        }
        if (120..160).contains(&x) && (48..58).contains(&y) {
            assert!(
                !(p[1] > 200 && p[0] < 60 && p[2] < 60),
                "watermark logo must not cover the fast-forward pill at ({x}, {y})"
            );
        }
    }
    assert!(logo_hits > 0, "watermark logo must remain visible");
}

#[test]
fn mono_audio_polish_preserves_mono_channel_count_and_loudness_end_to_end() {
    if !ffmpeg_available() {
        eprintln!("Skipping FFmpeg E2E test: set STAGECUT_FFMPEG_DIR to FFmpeg 8.1 shared libraries to enable");
        return;
    }

    use stagecut::audit::audit_video;
    use stagecut::media::audio::verify_rendered_audio;
    use stagecut::media::audio_polish::{AudioPolishConfig, AudioPolishMode};

    let dir = TempDir::new().expect("tempdir");
    let src = dir.path().join("mono_source.webm");
    let fps = 24;
    let frames = 120;
    let total_samples = ((frames as f64) * 48_000.0 / (fps as f64)).round() as usize;
    let mut enc = WebmEncoder::create(&src, 160, 90, fps, EncodeProfile::Offline, Some(1))
        .expect("create mono WebmEncoder");
    for i in 0..frames {
        enc.encode_rgba(&make_gradient_frame(160, 90, (i as u32) * 3), i as i64)
            .expect("encode frame");
    }
    let mut mono = Vec::with_capacity(total_samples);
    for s in 0..total_samples {
        let t = s as f32 / 48_000.0;
        mono.push((TAU * 440.0 * t).sin() * 0.05);
    }
    enc.push_audio_samples(&mono).expect("push mono audio");
    enc.finish().expect("finish mono source");

    let info = inspect_video(&src).expect("inspect mono source");
    let sp_path = dir.path().join("mono_polish.json");
    let sp: Screenplay = serde_json::from_value(serde_json::json!({
        "version": 1,
        "recording": { "path": "mono_source.webm" },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 4000, "speed": 1.0 }],
            "audio": { "source_track": 0 },
            "audio_polish": {
                "mode": "gentle",
                "true_peak_dbtp": -3.0
            }
        },
        "render": { "width": 160, "height": 90, "fps": 24 }
    }))
    .unwrap();
    fs::write(&sp_path, serde_json::to_string_pretty(&sp).unwrap()).unwrap();
    let story = CompiledStory::compile(&sp, &sp_path, &info).expect("compile mono polish story");
    assert_eq!(story.audio_source_track, Some(0));
    assert_eq!(
        story.audio_polish,
        Some(AudioPolishConfig {
            mode: AudioPolishMode::Gentle,
            true_peak_dbtp: -3.0,
            ..Default::default()
        })
    );

    let out = dir.path().join("mono_polished.webm");
    render_screenplay(&story, &out).expect("render mono polish");
    verify_rendered_audio(&out, Some(1), None).expect("rendered audio must stay mono");

    let report = audit_video(&out).expect("audit mono polish render");
    let audio = report.audio.expect("audio audit metrics");
    assert_eq!(audio.channels, 1);
    let peak_db = audio.sample_peak_dbfs;
    assert!((peak_db + 3.0).abs() < 1.0, "expected ~-3 dBFS peak, got {peak_db}");
    assert_eq!(audio.clipped_samples, 0);
}

use std::path::Path;

use serde_json::{json, Value};
use stagecut::auto_camera::{direct_recording, DirectorOptions};
use stagecut::compositor::Compositor;
use stagecut::media::VideoInfo;
use stagecut::model::CompiledStory;
use stagecut::motion::evaluate_camera;
use stagecut::motion::CursorTrack;
use stagecut::scaling::View;
use stagecut::screenplay::Screenplay;

#[test]
fn duplicate_redactions_are_rejected_before_editing() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.json");
    let output = dir.path().join("out.json");
    std::fs::write(
        &input,
        r#"{"version":1,"recording":{"path":"raw.mp4"},"edit":{
        "redactions":[{"start_ms":0,"end_ms":900,"rect":{"x":1,"y":1,"width":10,"height":10}}],
        "redactions":[]}}"#,
    )
    .unwrap();
    let err = direct_recording(&input, Some(&output), &DirectorOptions::default()).unwrap_err();
    assert!(err.to_string().contains("duplicate field"), "{err}");
    assert!(!output.exists());
}

#[test]
fn relocating_an_edit_preserves_the_trimmed_font_path() {
    let dir = tempfile::tempdir().unwrap();
    let font = dir.path().join("ui.ttf");
    std::fs::write(&font, b"asset reference").unwrap();
    let mut doc = recording(json!([]));
    doc["edit"]["style"] = json!({"font_path":" ui.ttf "});
    let sp = serde_json::from_value(doc).unwrap();
    let relocated = stagecut::template::resolve_project_assets(&sp, dir.path()).unwrap();
    assert_eq!(
        Path::new(relocated.edit.style.font_path.as_ref().unwrap()),
        font
    );
}

#[test]
fn a_removed_press_does_not_attach_a_drag_to_an_earlier_move() {
    let mut data = recording(json!([
        {"type":"move","source_ms":100,"position":{"x":100,"y":200}},
        {"type":"move","source_ms":2300,"position":{"x":100,"y":200}},
        {"type":"drag","source_ms":5000,"from":{"x":100,"y":200},"to":{"x":420,"y":200}}
    ]));
    data["edit"]["clips"] = json!([{"start_ms":0,"end_ms":1200},{"start_ms":3000,"end_ms":6000}]);
    let story = compile(data).unwrap();
    let cursor = CursorTrack::build(&story);
    assert!(cursor.active_drag_at(500., [100., 200.]).is_none());
    assert!(cursor.active_drag_at(1400., [100., 200.]).is_some());
    assert_eq!(evaluate_camera(&story.camera, 1200., false).zoom, 2.4);
    assert_eq!(evaluate_camera(&story.camera, 100., false).zoom, 1.0);
}

#[test]
fn external_focus_scales_from_native_window_and_respects_the_cut() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let path = dir.path().join("take.json");
    let track = dir.path().join("focus.json");
    let output = dir.path().join("directed.json");
    let doc = json!({"version":1,"recording":{"path":"raw.webm"},
        "render":{"width":320,"height":180},
        "edit":{"clips":[{"start_ms":1000,"end_ms":8000,"speed":2}]}});
    std::fs::write(&path, doc.to_string()).unwrap();
    let mut regions = json!({"version":1,"dimensions":{"width":320,"height":180},"targets":[
        {"start_ms":0,"end_ms":800,"rect":{"x":40,"y":10,"width":50,"height":16}},
        {"start_ms":3000,"end_ms":4500,"rect":{"x":200,"y":90,"width":40,"height":20}}]});
    std::fs::write(&track, regions.to_string()).unwrap();
    let opts = DirectorOptions {
        focus_track: Some(track.clone()),
        magnifier: true,
        spotlight: true,
        ..Default::default()
    };
    let plan = direct_recording(&path, Some(&output), &opts).unwrap();
    assert_eq!(plan.focus_source, stagecut::auto_camera::FocusSource::Track);
    assert_eq!(plan.shots.len(), 1);
    assert_eq!(plan.shots[0].arrive_ms, 1000);
    let saved = stagecut::screenplay::load_screenplay(&output).unwrap();
    assert_eq!(
        (saved.render.width, saved.render.height),
        (Some(320), Some(180))
    );
    assert_eq!(
        saved.edit.magnifiers[0].center,
        Some(stagecut::screenplay::Point { x: 110., y: 50. })
    );
    assert!(saved.edit.camera.is_empty() && saved.recording.events.is_empty());
    let full = dir.path().join("raw.webm");
    let trimmed = dir.path().join("trimmed.json");
    let guarded = DirectorOptions {
        focus_track: Some(track.clone()),
        trim_idle: true,
        ..Default::default()
    };
    let retimed = direct_recording(&full, Some(&trimmed), &guarded).unwrap();
    assert!(retimed.saved_ms > 0.);
    let edit = stagecut::screenplay::load_screenplay(&trimmed).unwrap();
    assert_eq!(
        (edit.render.width, edit.render.height),
        (Some(160), Some(90))
    );
    for clip in edit.edit.clips.iter().filter(|c| c.speed > 1.) {
        assert!(clip.start_ms >= 4500 || clip.end_ms <= 3000);
    }
    let cropped = json!({"version":1,"recording":{"path":"raw.webm"},
        "edit":{"clips":[{"start_ms":0,"end_ms":6000}],
          "crop":{"x":50,"y":0,"width":110,"height":90}}});
    std::fs::write(&path, cropped.to_string()).unwrap();
    regions["targets"] = json!([{"start_ms":1500,"end_ms":2500,
        "rect":{"x":50,"y":20,"width":50,"height":38}}]);
    std::fs::write(&track, regions.to_string()).unwrap();
    assert!(direct_recording(&path, None, &opts)
        .unwrap()
        .shots
        .is_empty());
    regions["targets"][0]["rect"]["width"] = json!(51);
    std::fs::write(&track, regions.to_string()).unwrap();
    assert_eq!(direct_recording(&path, None, &opts).unwrap().shots.len(), 1);
    regions["targets"][0]["rect"]["width"] = json!(300);
    std::fs::write(&track, regions.to_string()).unwrap();
    assert!(direct_recording(&path, None, &opts).is_err());
}

#[test]
fn pacing_lint_respects_reading_time_and_reports_the_uncovered_tail() {
    let idle_starts = |data: Value| {
        let story = compile(data.clone()).unwrap();
        let sp = serde_json::from_value(data).unwrap();
        stagecut::qa::lint_screenplay(&story, &sp, None)
            .issues
            .into_iter()
            .filter(|issue| issue.code == "unaccelerated_idle_gap")
            .map(|issue| issue.at_ms)
            .collect::<Vec<_>>()
    };
    let mut doc = recording(json!([]));
    assert_eq!(idle_starts(doc.clone()), vec![0]);
    doc["edit"]["magnifiers"] = json!([{
        "start_ms":200,"end_ms":5600,"center":{"x":330,"y":280},"zoom":2
    }]);
    doc["edit"]["captions"] = json!([{"start_ms":300,"end_ms":1300,"text":"Wind"}]);
    assert!(idle_starts(doc.clone()).is_empty());
    doc["edit"]["magnifiers"][0]["end_ms"] = json!(1150);
    assert_eq!(idle_starts(doc), vec![1300]);

    let mut auto = recording(json!([click(5500, 320, 180)]));
    auto["edit"]["style"] = json!({"camera_response_ms":5000});
    assert!(idle_starts(auto.clone()).is_empty());
    auto["edit"]["style"]["reduced_motion"] = json!(true);
    assert_eq!(idle_starts(auto), vec![0]);
}

#[test]
fn pointer_fades_without_losing_its_position_or_a_held_drag() {
    let mut data = recording(json!([
        {"type":"move","source_ms":500,"position":{"x":120,"y":180}},
        {"type":"move","source_ms":2600,"position":{"x":360,"y":200}},
        {"type":"drag","source_ms":4200,"from":{"x":360,"y":200},"to":{"x":760,"y":400}},
        click(5200,760,400)
    ]));
    data["edit"]["style"] = json!({"cursor_idle_ms":400});
    data["edit"]["camera_auto"] = json!({"enabled":false});
    let story = compile(data.clone()).unwrap();
    let track = CursorTrack::build(&story);
    assert_eq!(track.opacity_at(0.0), 0.0);
    assert_eq!(track.opacity_at(500.0), 1.0);
    assert!((track.opacity_at(990.0) - 0.5).abs() < 0.001);
    assert_eq!(track.opacity_at(1350.0), 0.0);
    assert_eq!(track.sample_at(1350.0).unwrap().position, [120.0, 180.0]);
    assert_eq!(track.opacity_at(3400.0), 1.0);
    assert_eq!(track.sample_at(3400.0).unwrap().position, [560.0, 300.0]);
    assert_eq!(track.opacity_at(4900.0), 0.0);
    assert_eq!(track.opacity_at(5200.0), 1.0);
    let source = image::RgbaImage::from_pixel(1000, 600, image::Rgba([45, 55, 65, 255]));
    let compositor = Compositor::new(&story);
    assert_ne!(compositor.compose_frame(&story, &source, 500.0), source);
    assert_eq!(compositor.compose_frame(&story, &source, 1350.0), source);
    data["edit"]["style"] = json!({"cursor_idle_ms":199});
    assert!(compile(data.clone())
        .unwrap_err()
        .to_string()
        .contains("cursor_idle_ms"));
    data["edit"]["style"] = json!({"cursor_idle_ms":400,"reduced_motion":true});
    let reduced = CursorTrack::build(&compile(data.clone()).unwrap());
    assert_eq!(reduced.opacity_at(990.0), 0.0);
    assert_eq!(reduced.opacity_at(3400.0), 1.0);
    data["edit"]["style"] = json!({});
    assert_eq!(
        CursorTrack::build(&compile(data).unwrap()).opacity_at(1350.0),
        1.0
    );
}

#[test]
fn clustered_clicks_and_distant_actions_obey_response_and_dwell() {
    let mut data = recording(json!([
        click(1200, 180, 180),
        click(1600, 210, 180),
        click(5000, 880, 190)
    ]));
    data["edit"]["style"] = json!({"camera_response_ms":350});
    let s = compile(data).unwrap();
    assert_eq!(
        s.camera.iter().map(|k| k.at_ms).collect::<Vec<_>>(),
        vec![0, 850, 1200, 2800, 3300, 4650, 5000, 6000]
    );
    assert_eq!(evaluate_camera(&s.camera, 3700.0, false).zoom, 1.0);
    assert_eq!(evaluate_camera(&s.camera, 5800.0, false).zoom, 2.4);
}

fn static_video(dir: &Path) {
    use stagecut::media::{EncodeProfile, WebmEncoder};
    let mut writer = WebmEncoder::create(
        &dir.join("raw.webm"),
        160,
        90,
        10,
        EncodeProfile::Offline,
        None,
    )
    .unwrap();
    let image = image::RgbaImage::from_pixel(160, 90, image::Rgba([20, 40, 60, 255]));
    for i in 0..120 {
        writer.encode_rgba(&image, i).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn capture_report_to_editable_screenplay_supports_dry_run_and_relocation() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let input = dir.path().join("raw.json");
    let dest = dir.path().join("elsewhere").join("demo.json");
    let raw = json!({
        "capture":{"fps":10,"backend":"test","source":{"name":"private window title"}},
        "recording":{"path":"raw.webm","dimensions":{"width":160,"height":90},
            "events":[click(900,35,40),click(5000,112,42)]}
    });
    std::fs::write(&input, raw.to_string()).unwrap();
    let opts = DirectorOptions {
        spotlight: true,
        zoom: Some(2.),
        cursor_idle_ms: Some(750),
        ..Default::default()
    };
    let preview = direct_recording(&input, None, &opts).unwrap();
    assert!(preview.output.is_none() && !dest.exists());
    let report = direct_recording(&input, Some(&dest), &opts).unwrap();
    assert_eq!(report.shots.len(), 2);
    // Bare clicks have no isolated result to emphasize, even when requested.
    assert_eq!(report.added_spotlights, 0);
    assert!(report
        .shots
        .iter()
        .all(|s| s.spotlight == stagecut::auto_camera::SpotlightDecision::NoIsolatedDetail));
    assert_eq!(report.keyframes, preview.keyframes);
    assert!(direct_recording(&input, Some(&dest), &opts).is_err());
    let sp = stagecut::screenplay::load_screenplay(&dest).unwrap();
    assert_eq!(sp.render.fps, 10);
    assert_eq!((sp.render.width, sp.render.height), (Some(160), Some(90)));
    assert_eq!(sp.edit.style.cursor_idle_ms, Some(750));
    assert!(sp.edit.spotlights.is_empty());
    assert!(!std::fs::read_to_string(&dest)
        .unwrap()
        .contains("private window title"));
    let s = CompiledStory::compile_auto(&sp, &dest).unwrap();
    assert_eq!(s.camera.len(), report.keyframes);
    assert_eq!(s.story_frames, 120);
    let result = direct_recording(&dest, None, &opts).unwrap();
    assert_eq!(result.added_spotlights, 0);
    assert!(result
        .warnings
        .iter()
        .any(|s| s.contains("existing camera")));

    // A second pass can enlarge details without replacing the first pass's shots.
    let layered = dir.path().join("layered.json");
    let lenses = DirectorOptions {
        magnifier: true,
        zoom: Some(2.2),
        ..Default::default()
    };
    let report = direct_recording(&dest, Some(&layered), &lenses).unwrap();
    let layered = stagecut::screenplay::load_screenplay(&layered).unwrap();
    assert_eq!(report.added_magnifiers, 2);
    assert_eq!(layered.edit.camera, sp.edit.camera);
    assert_eq!(layered.edit.spotlights, sp.edit.spotlights);
}

#[test]
fn spotlight_budget_and_replacement_flag_limit_and_reset_existing_spotlights() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // A 30-second static video so four well-separated clicks form four shots.
    {
        use stagecut::media::{EncodeProfile, WebmEncoder};
        let mut writer = WebmEncoder::create(
            &dir.path().join("raw.webm"),
            160,
            90,
            10,
            EncodeProfile::Offline,
            None,
        )
        .unwrap();
        let image = image::RgbaImage::from_pixel(160, 90, image::Rgba([20, 40, 60, 255]));
        for i in 0..300 {
            writer.encode_rgba(&image, i).unwrap();
        }
        writer.finish().unwrap();
    }
    let input = dir.path().join("raw.json");
    let raw = json!({
        "capture":{"fps":10,"backend":"test"},
        "recording":{"path":"raw.webm","dimensions":{"width":160,"height":90},
            "events":[
                click(1000,35,40),click(8000,120,42),click(16000,40,50),click(24000,125,41)]}
    });
    std::fs::write(&input, raw.to_string()).unwrap();

    // Four confirmed, isolated controls. The duration allows at most two by default.
    let track = dir.path().join("track.json");
    let targets: Vec<_> = [1000, 9000, 17000, 25000]
        .iter()
        .map(|&at| {
            json!({
                "start_ms": at, "end_ms": at + 500,
                "rect": {"x":70,"y":40,"width":12,"height":8}
            })
        })
        .collect();
    std::fs::write(&track, json!({"version":1,"targets":targets}).to_string()).unwrap();
    let full = dir.path().join("full.json");
    let full_report = direct_recording(
        &input,
        Some(&full),
        &DirectorOptions {
            focus_track: Some(track.clone()),
            spotlight: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(full_report.added_spotlights, 2);
    let repeat = direct_recording(
        &full,
        None,
        &DirectorOptions {
            focus_track: Some(track.clone()),
            replace_camera: true,
            spotlight: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(repeat.added_spotlights, 0);
    assert_eq!(
        repeat.shots[0].spotlight,
        stagecut::auto_camera::SpotlightDecision::TooClose
    );
    let clear = dir.path().join("clear.json");
    let cleared = direct_recording(
        &full,
        Some(&clear),
        &DirectorOptions {
            spotlight: true,
            replace_spotlights: true,
            max_spotlights: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    let camera_only = stagecut::screenplay::load_screenplay(&clear).unwrap();
    assert_eq!(
        (cleared.added_spotlights, cleared.removed_spotlights),
        (0, 2)
    );
    assert!(camera_only.edit.spotlights.is_empty());
    assert_eq!(
        camera_only.edit.camera,
        stagecut::screenplay::load_screenplay(&full)
            .unwrap()
            .edit
            .camera
    );
    let limited = dir.path().join("limited.json");
    let opts = DirectorOptions {
        focus_track: Some(track.clone()),
        spotlight: true,
        max_spotlights: Some(1),
        ..Default::default()
    };
    let report = direct_recording(&input, Some(&limited), &opts).unwrap();
    assert_eq!(report.added_spotlights, 1);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("Spotlight budget")));
    let saved = stagecut::screenplay::load_screenplay(&limited).unwrap();
    assert_eq!(saved.edit.spotlights.len(), 1);

    // Replacement reports additions and removals separately, even on a net decrease.
    let with_existing = full.clone();
    let replaced = dir.path().join("replaced.json");
    let opts = DirectorOptions {
        focus_track: Some(track),
        replace_camera: true,
        spotlight: true,
        replace_spotlights: true,
        max_spotlights: Some(1),
        ..Default::default()
    };
    let before_count = stagecut::screenplay::load_screenplay(&with_existing)
        .unwrap()
        .edit
        .spotlights
        .len();
    assert!(before_count > 1);
    let report = direct_recording(&with_existing, Some(&replaced), &opts).unwrap();
    let saved = stagecut::screenplay::load_screenplay(&replaced).unwrap();
    assert_eq!(saved.edit.spotlights.len(), 1);
    assert_eq!(report.removed_spotlights, before_count);
    assert_eq!(report.added_spotlights, 1);
}

#[test]
fn hybrid_focus_mode_is_accepted_and_reports_hybrid_source() {
    use stagecut::auto_camera::FocusMode;
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let input = dir.path().join("raw.json");
    let raw = json!({
        "capture":{"fps":10,"backend":"test"},
        "recording":{"path":"raw.webm","dimensions":{"width":160,"height":90},
            "events":[click(900,35,40),click(5000,112,42)]}
    });
    std::fs::write(&input, raw.to_string()).unwrap();
    let opts = DirectorOptions {
        focus_mode: FocusMode::Hybrid,
        zoom: Some(1.6),
        ..Default::default()
    };
    let report = direct_recording(&input, None, &opts).unwrap();
    assert!(!report.shots.is_empty());
    assert_eq!(
        report.focus_source,
        stagecut::auto_camera::FocusSource::Hybrid
    );
}

#[test]
fn wheel_bursts_keep_direction_boundaries_and_never_drive_a_second_zoom() {
    use stagecut::auto_camera::WheelEffect;
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let input = dir.path().join("input.json");
    let output = dir.path().join("out.json");
    let wheel =
        |at, dy| json!({"type":"scroll","source_ms":at,"position":{"x":80,"y":45},"delta_y":dy});
    let sp = json!({"version":1,"recording":{"path":"raw.webm","events":[
        wheel(900,-1),wheel(965,-2),wheel(1090,1),wheel(1350,1),
        {"type":"scroll","source_ms":1600,"position":{"x":80,"y":45},"delta_y":2,"step_offsets_ms":[0,84]},
        {"type":"scroll","source_ms":1720,"position":{"x":80,"y":45},"delta_x":1},
        {"type":"scroll","source_ms":1950,"position":{"x":80,"y":45}}
    ]},"edit":{"clips":[{"start_ms":0,"end_ms":1450},{"start_ms":1500,"end_ms":4000,"speed":2}]}});
    std::fs::write(&input, sp.to_string()).unwrap();
    let report = direct_recording(
        &input,
        Some(&output),
        &DirectorOptions {
            spotlight: true,
            mouse_badges: true,
            ..Default::default()
        },
    )
    .unwrap();
    let axes: Vec<_> = report
        .wheel
        .iter()
        .map(|w| (w.delta_x, w.delta_y))
        .collect();
    assert_eq!(axes, [(0, -3), (0, 2), (0, 2), (1, 0)]);
    assert_eq!(report.wheel[2].start_ms, 1500.);
    assert_eq!(report.wheel[2].end_ms, 1542.);
    assert!(report
        .wheel
        .iter()
        .all(|w| w.effect == WheelEffect::Unknown));
    assert!(report.shots.iter().all(|s| s.zoom == 1.));
    assert_eq!(report.added_spotlights, 0);
    let saved = stagecut::screenplay::load_screenplay(&output).unwrap();
    let compiled = CompiledStory::compile_auto(&saved, &output).unwrap();
    assert_eq!(compiled.input_events[1].label, "Wheel Up x2");
    assert_eq!(
        compiled
            .input_events
            .iter()
            .filter(|e| e.label == "Wheel Down x2")
            .count(),
        1
    );
    assert_eq!(
        compiled.input_events.last().unwrap().label,
        "Wheel Right x1"
    );
}

#[test]
fn multi_pane_responses_direct_the_camera_without_dimming_navigation() {
    use stagecut::auto_camera::{FocusMode, Framing, SpotlightDecision};
    use stagecut::media::{EncodeProfile, WebmEncoder};
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut writer = WebmEncoder::create(
        &dir.path().join("panes.webm"),
        320,
        180,
        10,
        EncodeProfile::Offline,
        None,
    )
    .unwrap();
    let mut frame = image::RgbaImage::from_pixel(320, 180, image::Rgba([20, 35, 56, 255]));
    for i in 0..120 {
        // The first click opens a remote pane, the second is inert, the third
        // changes a value locally and the fourth replaces the whole page.
        match i {
            12 => image::imageops::replace(
                &mut frame,
                &image::RgbaImage::from_pixel(40, 60, image::Rgba([87, 212, 243, 255])),
                186,
                60,
            ),
            62 => image::imageops::replace(
                &mut frame,
                &image::RgbaImage::from_pixel(32, 20, image::Rgba([89, 221, 177, 255])),
                118,
                78,
            ),
            92 => frame.fill(240),
            _ => {}
        }
        writer.encode_rgba(&frame, i).unwrap();
    }
    writer.finish().unwrap();
    let path = dir.path().join("panes.json");
    let output = dir.path().join("out.json");
    let mut doc = json!({"version":1, "recording":{"path":"panes.webm","events":[
        click(1000,60,80),click(3500,100,120),click(6000,130,88),click(9000,145,90)
    ]},"edit":{"clips":[{"start_ms":0,"end_ms":12000}]}});
    std::fs::write(&path, doc.to_string()).unwrap();
    let opts = DirectorOptions {
        spotlight: true,
        ..Default::default()
    };
    let report = direct_recording(&path, Some(&output), &opts).unwrap();
    let shots = &report.shots;
    assert_eq!(shots.len(), 4);
    assert_eq!(shots[0].framing, Framing::SplitView);
    assert!(shots[0].target.x > 200. && shots[0].zoom <= 1.4);
    assert!(shots[0].center.x - 160. / shots[0].zoom <= 60.);
    assert!(shots[0].center.x + 160. / shots[0].zoom >= 226.);
    assert_eq!(shots[1].framing, Framing::Action);
    assert_eq!(shots[2].framing, Framing::LocalResult);
    assert_eq!(shots[2].spotlight, SpotlightDecision::Selected);
    assert_eq!(shots[3].framing, Framing::Overview);
    assert_eq!(shots[3].zoom, 1.);
    assert_eq!(report.added_spotlights, 1);
    let no_lights = direct_recording(&path, None, &DirectorOptions::default()).unwrap();
    assert_eq!(no_lights.added_spotlights, 0);
    assert!(no_lights
        .shots
        .iter()
        .all(|s| s.spotlight == SpotlightDecision::Off));
    let short = direct_recording(
        &path,
        None,
        &DirectorOptions {
            dwell_ms: Some(300),
            spotlight: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(short.shots[2].spotlight, SpotlightDecision::TooBrief);
    let saved = stagecut::screenplay::load_screenplay(&output).unwrap();
    let light = &saved.edit.spotlights[0];
    assert_eq!(
        shots[2].spotlight_window_ms,
        Some([light.start_ms, light.end_ms])
    );
    assert!(light.start_ms >= 6200 && light.end_ms <= shots[2].hold_until_ms);
    assert_eq!((light.blur, light.vignette), (0., 0.));

    let pointer = DirectorOptions {
        focus_mode: FocusMode::Pointer,
        ..opts
    };
    assert_eq!(
        direct_recording(&path, None, &pointer)
            .unwrap()
            .added_spotlights,
        0
    );
    // --visual must return the detected regions on an event-free input.
    let visual = direct_recording(
        &dir.path().join("panes.webm"),
        None,
        &DirectorOptions {
            visual: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        visual.focus_source,
        stagecut::auto_camera::FocusSource::VisualChange
    );
    assert!(!visual.shots.is_empty());
    // A cut immediately after the click cannot lend its new pixels to that click.
    doc["edit"]["clips"] = json!([{"start_ms":0,"end_ms":1100},{"start_ms":2000,"end_ms":12000}]);
    doc["edit"]["redactions"] = json!([{"start_ms":0,"end_ms":11000,
        "rect":{"x":115,"y":75,"width":42,"height":30}}]);
    std::fs::write(&path, doc.to_string()).unwrap();
    let protected = direct_recording(
        &path,
        None,
        &DirectorOptions {
            spotlight: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(protected.shots[0].framing, Framing::Action);
    assert_eq!(protected.added_spotlights, 0);
}

#[test]
fn stable_framing_keeps_nearby_clicks_in_place_and_moves_for_an_outlying_action() {
    let mut doc = recording(json!([
        click(800, 400, 300),
        click(2350, 560, 300),
        click(3940, 880, 300)
    ]));
    doc["edit"]["camera_auto"]["zoom"] = json!(1.6);
    let story = compile(doc).unwrap();
    let center = |t| evaluate_camera(&story.camera, t, false).center_norm;
    assert_eq!(center(800.), center(2350.));
    assert!(center(3940.)[0] > center(2350.)[0]);
    assert_visible(&story, 3940., 880., 300.);
}

#[test]
fn lint_flags_hand_authored_spotlight_runs_without_modifying_the_edit() {
    let mut doc = recording(json!([]));
    doc["edit"]["spotlights"] = json!([
        {"start_ms":0,"end_ms":1200,"rect":{"x":50,"y":80,"width":130,"height":100}},
        {"start_ms":1300,"end_ms":2600,"rect":{"x":650,"y":80,"width":130,"height":100}}
    ]);
    let story = compile(doc.clone()).unwrap();
    let sp = serde_json::from_value(doc).unwrap();
    let report = stagecut::qa::lint_screenplay(&story, &sp, None);
    assert!(report
        .issues
        .iter()
        .any(|i| i.code == "frequent_spotlights" && i.at_ms == 1300));
    assert_eq!(story.spotlights.len(), 2);
}

#[test]
fn idle_acceleration_preserves_cuts_overlays_masks_and_transitions() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let input = dir.path().join("source.json");
    let output = dir.path().join("edit.json");
    let doc = json!({
    "version":1,
    "recording":{"path":"raw.webm","events":[click(400,40,30),click(9000,100,40)]},
    "edit":{
        "clips":[{"start_ms":1000,"end_ms":7000},{"start_ms":8000,"end_ms":11000,"speed":2}],
        "clip_transitions":[{"after_clip":0,"kind":"crossfade","duration_ms":150}],
        "cover":{"at_ms":6500},
        "captions":[{"start_ms":6000,"end_ms":7200,"text":"Read this"}],
        "chapters":[{"start_ms":0,"end_ms":6000,"title":"Open"},{"start_ms":6000,"end_ms":7500,"title":"Finish"}],
        "redactions":[{"start_ms":302,"end_ms":303,"rect":{"x":12,"y":6,"width":58,"height":24}},
            {"start_ms":0,"end_ms":7500,"rect":{"x":0,"y":0,"width":10,"height":10}}]
    }});
    std::fs::write(&input, doc.to_string()).unwrap();
    let report = direct_recording(
        &input,
        Some(&output),
        &DirectorOptions {
            trim_idle: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.saved_ms, 4400.0);
    let sp = stagecut::screenplay::load_screenplay(&output).unwrap();
    assert_eq!(sp.edit.clips.len(), 4);
    assert_eq!(sp.edit.clips[0].start_ms, 1000);
    assert_eq!(sp.edit.clips[2].end_ms, 7000);
    assert_eq!(sp.edit.clips[3].start_ms, 8000);
    assert_eq!(sp.edit.clips[3].speed, 2.);
    assert_eq!(sp.edit.clip_transitions[0].after_clip, 2);
    assert_eq!(sp.edit.redactions[0].start_ms, 260);
    assert_eq!(sp.edit.redactions[0].end_ms, 261);
    assert_eq!(sp.edit.redactions[1].end_ms, 3100);
    assert_eq!(sp.edit.chapters[1].start_ms, 1600);
    assert_eq!(sp.edit.captions[0].start_ms, 1600);
    assert_eq!(sp.edit.cover.at_ms, 2100);
    let s = CompiledStory::compile_auto(&sp, &output).unwrap();
    assert_eq!(s.pointer_events.len(), 1);
    assert_eq!(s.pointer_events[0].at_ms(), 2100.);
    assert_eq!(s.story_to_source_ms(2100.), 9000.);
    assert_eq!(report.shots[0].arrive_ms, 2100);
}

#[test]
fn idle_trimming_keeps_native_drags_chapter_edges_and_both_blend_windows() {
    if stagecut::ffmpeg_ffi::Ffmpeg::get().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    static_video(dir.path());
    let events = serde_json::from_value::<Vec<stagecut::screenplay::Event>>(json!([
        {"type":"move","source_ms":300,"position":{"x":10,"y":8}},
        {"type":"shortcut","source_ms":2000,"key":"Shift","modifiers":[]},
        {"type":"drag","source_ms":11000,"from":{"x":10,"y":8},"to":{"x":120,"y":8}}
    ]))
    .unwrap();
    let clips =
        stagecut::auto_camera::detect_idle_clips(&dir.path().join("raw.webm"), &events, 2500, 5.)
            .unwrap();
    assert!(clips.iter().all(|c| c.speed == 1.));

    let input = dir.path().join("timeline.json");
    let output = dir.path().join("trimmed.json");
    let doc = json!({"version":1,"recording":{"path":"raw.webm"},"edit":{
        "clips":[{"start_ms":0,"end_ms":3000},{"start_ms":3000,"end_ms":9000},
                 {"start_ms":9000,"end_ms":12000}],
        "chapters":[{"start_ms":302,"end_ms":303,"title":"Cue"}],
        "clip_transitions":[{"after_clip":0,"kind":"crossfade","duration_ms":3000},
                            {"after_clip":1,"kind":"crossfade","duration_ms":3000}]
    }});
    std::fs::write(&input, doc.to_string()).unwrap();
    let opts = DirectorOptions {
        trim_idle: true,
        ..Default::default()
    };
    let report = direct_recording(&input, Some(&output), &opts).unwrap();
    assert!(report.saved_ms > 0.);
    let sp = stagecut::screenplay::load_screenplay(&output).unwrap();
    let chapter = &sp.edit.chapters[0];
    assert!(chapter.start_ms < chapter.end_ms);
    for fast in sp.edit.clips.iter().filter(|c| c.speed > 1.) {
        assert!(fast.start_ms >= 4500 && fast.end_ms <= 7500);
    }
}

fn recording(events: Value) -> Value {
    json!({
        "version":1,
        "recording":{"path":"fixture.mp4","events":events},
        "edit":{"clips":[{"start_ms":0,"end_ms":6000}],"camera_auto":{"zoom":2.4}},
        "render":{"width":1000,"height":600}
    })
}

fn compile(data: Value) -> anyhow::Result<CompiledStory> {
    let sp: Screenplay = serde_json::from_value(data)?;
    CompiledStory::compile(
        &sp,
        Path::new("test.json"),
        &VideoInfo {
            width: 1000,
            height: 600,
            duration_ms: 6000.0,
            fps: 30.0,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        },
    )
}

fn click(ms: i64, x: u32, y: u32) -> Value {
    json!({"type":"click","source_ms":ms,"position":{"x":x,"y":y}})
}

#[test]
fn masked_clicks_do_not_direct_camera_but_remain_in_pointer_track() {
    let mut data = recording(json!([click(500, 120, 120), click(700, 120, 120)]));
    data["edit"]["redactions"] = json!([{
        "start_ms":500,"end_ms":700,"rect":{"x":120,"y":120,"width":40,"height":40}
    }]);
    let story = compile(data).unwrap();
    assert_eq!(story.pointer_events.len(), 2);
    assert!(!story.camera.iter().any(|k| k.at_ms == 500 && k.zoom > 1.));
    assert!(story.camera.iter().any(|k| k.at_ms == 700 && k.zoom > 1.));
}

#[test]
fn masked_drag_endpoints_do_not_direct_the_camera() {
    let mut data = recording(json!([
        {"type":"move","source_ms":800,"position":{"x":100,"y":120}},
        {"type":"drag","source_ms":1800,"from":{"x":100,"y":120},"to":{"x":820,"y":420}}
    ]));
    data["edit"]["redactions"] = json!([
        {"start_ms":800,"end_ms":900,"rect":{"x":80,"y":100,"width":50,"height":50}},
        {"start_ms":1750,"end_ms":1801,"rect":{"x":800,"y":400,"width":50,"height":50}}
    ]);
    let hidden = compile(data.clone()).unwrap();
    assert_eq!(hidden.pointer_events.len(), 2);
    assert!(hidden.camera.iter().all(|k| k.zoom == 1.0));
    data["edit"]["redactions"][1]["end_ms"] = json!(1800);
    let visible = compile(data).unwrap();
    assert!(visible
        .camera
        .iter()
        .any(|k| k.at_ms == 1800 && k.zoom > 2.0));
    assert_visible(&visible, 1800., 820., 420.);
}

fn assert_visible(story: &CompiledStory, ms: f64, x: f64, y: f64) {
    let cam = evaluate_camera(&story.camera, ms, false);
    let view = View::from_camera(story.crop, cam, 1000, 600);
    let [px, py] = view.map_point(x, y);
    assert!(
        (-0.01..=1000.01).contains(&px) && (-0.01..=600.01).contains(&py),
        "({x},{y}) at {ms}ms projected to ({px},{py}) in {cam:?}"
    );
}

#[test]
fn pan_arrives_on_the_second_click_without_an_intermediate_reset() {
    let s = compile(recording(json!([
        click(1000, 110, 130),
        click(1780, 880, 490)
    ])))
    .unwrap();
    assert_visible(&s, 1000.0, 110.0, 130.0);
    assert_visible(&s, 1780.0, 880.0, 490.0);
    for ms in (1000..=1780).step_by(10) {
        assert!(evaluate_camera(&s.camera, ms as f64, false).zoom > 2.3);
    }
    assert_eq!(s.camera.first().unwrap().at_ms, 0);
    assert_eq!(s.camera.last().unwrap().zoom, 1.0);
    assert!(s.camera.windows(2).all(|p| p[0].at_ms < p[1].at_ms));
}

#[test]
fn rapid_far_apart_actions_share_a_wider_shot() {
    let s = compile(recording(json!([
        click(1000, 170, 200),
        click(1090, 840, 460)
    ])))
    .unwrap();
    for ms in [1000.0, 1045.0, 1090.0] {
        assert_visible(&s, ms, 170.0, 200.0);
        assert_visible(&s, ms, 840.0, 460.0);
    }
}

#[test]
fn continuous_viewport_strokes_hold_the_overview_but_idle_drags_still_frame() {
    for (step, expected_overview) in [(45, true), (20, false), (140, false)] {
        let mut events = vec![json!({"type":"move","source_ms":800,"position":{"x":200,"y":210}})];
        for i in 1..=18 {
            events.push(json!({"type":"move","source_ms":800 + i * step,
                "position":{"x":200 + i * 9, "y":210 + i * 3}}));
        }
        events.push(
            json!({"type":"drag","button":"left","press_ms":800,"source_ms":3400,
            "from":{"x":200,"y":210},"to":{"x":380,"y":270}}),
        );
        let story = compile(recording(Value::Array(events))).unwrap();
        for at in [800., 1200., 2900., 3400.] {
            assert_eq!(
                evaluate_camera(&story.camera, at, false).zoom == 1.,
                expected_overview
            );
        }
    }
}

#[test]
fn a_long_drag_is_framed_from_the_recorded_press_to_release() {
    let s = compile(recording(json!([
        {"type":"move","source_ms":800,"position":{"x":200,"y":210}},
        {"type":"drag","source_ms":2200,"from":{"x":200,"y":210},"to":{"x":810,"y":460}}
    ])))
    .unwrap();
    for ms in [800.0, 1400.0, 2200.0] {
        assert!(evaluate_camera(&s.camera, ms, false).zoom > 1.1);
        assert_visible(&s, ms, 200.0, 210.0);
        assert_visible(&s, ms, 810.0, 460.0);
    }
}

#[test]
fn crop_excludes_outside_clicks_and_move_only_input() {
    let mut data = recording(json!([click(350,40,120),
         {"type":"move","source_ms":800,"position":{"x":500,"y":310}}]));
    data["edit"]["crop"] = json!({"x":200,"y":120,"width":600,"height":360});
    let s = compile(data).unwrap();
    assert_eq!(s.camera.len(), 1);
    assert_eq!(s.camera[0].zoom, 1.0);
}

#[test]
fn authored_highlights_can_frame_a_recording_without_telemetry() {
    let mut data = recording(json!([]));
    data["edit"]["highlights"] = json!([{"start_ms":980,"end_ms":2400,
        "rect":{"x":120,"y":210,"width":550,"height":200}}]);
    let s = compile(data).unwrap();
    for ms in [980.0, 1800.0, 2400.0] {
        assert!(evaluate_camera(&s.camera, ms, false).zoom > 1.1);
        assert_visible(&s, ms, 120.0, 210.0);
        assert_visible(&s, ms, 670.0, 410.0);
    }
}

#[test]
fn only_privacy_masks_may_round_up_to_cover_a_fractional_tail() {
    let mut data = recording(json!([]));
    data["edit"]["clips"] = json!([
        {"start_ms":0,"end_ms":2001},
        {"start_ms":2001,"end_ms":4002,"speed":2.0}
    ]);
    let cue = json!({"start_ms":3001,"end_ms":3002,
                     "rect":{"x":10,"y":10,"width":20,"height":10}});
    data["edit"]["redactions"] = json!([cue.clone()]);
    let story = compile(data.clone()).unwrap();
    assert_eq!(story.story_duration_ms, 3001.5);
    assert_eq!(story.redactions[0].end_ms, 3002);
    data["edit"]["redactions"][0]["end_ms"] = json!(3003);
    assert!(compile(data.clone()).is_err());
    data["edit"]["redactions"] = json!([]);
    data["edit"]["highlights"] = json!([cue]);
    assert!(compile(data).is_err());
}

#[test]
fn timing_is_mapped_to_edited_story_and_fractional_end_never_rounds_up() {
    let mut data = recording(json!([click(200, 40, 50), click(5000, 830, 500)]));
    data["edit"]["clips"] = json!([{"start_ms":1000,"end_ms":6000,"speed":3.0}]);
    data["edit"]["camera_auto"]["dwell_ms"] = json!(200);
    let s = compile(data).unwrap();
    assert_eq!(s.pointer_events.len(), 1);
    assert_visible(&s, 4000.0 / 3.0, 830.0, 500.0);
    assert!(s.camera.last().unwrap().at_ms as f64 <= s.story_duration_ms);
}

#[test]
fn auto_camera_validates_contract_and_honors_manual_overrides() {
    for (key, bad) in [
        ("zoom", 0),
        ("cluster_ms", -1),
        ("dwell_ms", 0),
        ("return_ms", 7000),
        ("deadzone_px", 0),
    ] {
        let mut data = recording(json!([click(500, 420, 140)]));
        data["edit"]["camera_auto"][key] = json!(bad);
        assert!(compile(data).unwrap_err().to_string().contains(key));
    }
    let mut data = recording(json!([click(500, 420, 140)]));
    data["edit"]["camera"] = json!([{"at_ms":0,"center":{"x":480,"y":320},"zoom":1.25}]);
    let s = compile(data).unwrap();
    assert_eq!(s.camera.len(), 1);
    assert_eq!(s.camera[0].zoom, 1.25);
}

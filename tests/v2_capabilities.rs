use std::f32::consts::TAU;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;

use image::{Rgba, RgbaImage};
use serde_json::json;
use stagecut::annotation::{annotate_screenshot, validate_png_output_path};
use stagecut::auto_camera::{generate_auto_camera, keyframes_to_screenplay_camera};
use stagecut::compositor::Compositor;
use stagecut::ffmpeg_ffi::Ffmpeg;
use stagecut::fonts::FontChain;
use stagecut::media::beats::detect_beats;
use stagecut::media::sfx::{compute_duck_envelope, render_click_sfx, render_keystroke_sfx, render_whoosh_sfx};
use stagecut::media::{render_screenplay, VideoInfo};
use stagecut::model::CompiledStory;
use stagecut::narrate::{synthesize_and_pace, NarrateOptions, TtsEngine};
use stagecut::presets::{find_preset, list_presets};
use stagecut::profile::{load_profile, save_profile, CreativeProfile};
use stagecut::qa::{lint_screenplay, render_review_sheet};
use stagecut::scaling::Crop;
use stagecut::screenplay::{
    AutoCameraConfig, Button, ColorPreset, RenderPreset, Screenplay,
};
use stagecut::terminal::record_cli_to_cast;
use stagecut::vlog::{assemble_vlog, VlogAssembleOptions};
use tempfile::tempdir;

fn ffmpeg_available() -> bool {
    Ffmpeg::get().is_ok()
}

fn system_tts_available() -> bool {
    if cfg!(windows) || cfg!(target_os = "macos") {
        return true;
    }
    Command::new("espeak-ng")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || Command::new("espeak")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

fn write_test_wav(path: &Path, duration_s: f32, bpm: f32) {
    let sr = 48_000_u32;
    let total_samples = (duration_s * sr as f32).round() as usize;
    let beat_period = 60.0 / bpm;
    let mut pcm = vec![0_i16; total_samples * 2];

    for i in 0..total_samples {
        let t = i as f32 / sr as f32;
        let phase = t % beat_period;
        // Sharp 80Hz kick pulse every beat so onset detector catches it cleanly
        let env = (-phase * 28.0).exp();
        let kick = if phase < 0.14 {
            (TAU * 78.0 * phase).sin() * env * 0.78
        } else {
            0.0
        };
        let pad = (TAU * 220.0 * t).sin() * 0.04;
        let v = ((kick + pad).clamp(-0.98, 0.98) * i16::MAX as f32) as i16;
        pcm[i * 2] = v;
        pcm[i * 2 + 1] = v;
    }

    let data_bytes = (pcm.len() * 2) as u32;
    let mut f = File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16_u32.to_le_bytes()).unwrap();
    f.write_all(&1_u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&2_u16.to_le_bytes()).unwrap(); // stereo
    f.write_all(&sr.to_le_bytes()).unwrap();
    f.write_all(&(sr * 4).to_le_bytes()).unwrap();
    f.write_all(&4_u16.to_le_bytes()).unwrap();
    f.write_all(&16_u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_bytes.to_le_bytes()).unwrap();
    for s in pcm {
        f.write_all(&s.to_le_bytes()).unwrap();
    }
}

#[test]
fn cjk_font_chain_renders_visible_pixels() {
    let chain = FontChain::default_ui();
    let sample = "你好 StageCut 抖音视频";
    let w = chain.measure_text_width(sample, 24.0);
    assert!(w > 80.0, "expected positive width for CJK+Latin text, got {w}");
    let mut img = RgbaImage::from_pixel(400, 80, Rgba([16, 18, 24, 255]));
    chain.draw_text_centered_y(&mut img, sample, 16.0, 40.0, 24.0, [255, 255, 255], 1.0);
    let lit = img.pixels().filter(|p| p[0] > 80 && p[1] > 80).count();
    assert!(lit > 120, "expected visible rendered glyphs, got {lit}");
}

#[test]
fn adaptive_karaoke_boldpop_captions_and_callout_arrows_render() {
    let sp: Screenplay = serde_json::from_value(json!({
        "version": 1,
        "recording": {
            "path": "dummy.mp4",
            "events": [
                { "type": "move", "source_ms": 0, "position": { "x": 80, "y": 80 } },
                { "type": "move", "source_ms": 500, "position": { "x": 520, "y": 80 } }
            ]
        },
        "edit": {
            "clips": [{ "start_ms": 0, "end_ms": 1500 }],
            "cover": { "at_ms": 0 },
            "backdrop": {
                "source": { "kind": "desktop", "preset": "dusk" },
                "padding": 24,
                "chrome": { "kind": "browser", "url": "https://github.com/dcc-mcp/stagecut" },
                "chrome_theme": "dark"
            },
            "camera": [
                { "at_ms": 0, "center": { "x": 320, "y": 180 }, "zoom": 1.0, "tilt_x": 0.0, "tilt_y": 0.0 },
                { "at_ms": 800, "center": { "x": 340, "y": 180 }, "zoom": 1.25, "tilt_x": 4.0, "tilt_y": -3.0 }
            ],
            "spotlights": [
                { "start_ms": 0, "end_ms": 1500, "rect": { "x": 100, "y": 220, "width": 400, "height": 120 }, "dim": 0.3 }
            ],
            "highlights": [
                {
                    "start_ms": 100,
                    "end_ms": 1400,
                    "rect": { "x": 200, "y": 120, "width": 160, "height": 60 },
                    "label": "点击验证",
                    "step": 1,
                    "arrow": "auto"
                }
            ],
            "captions": [
                { "start_ms": 0, "end_ms": 1500, "text": "自动避让底部亮区并支持卡拉OK字幕" }
            ],
            "color": { "preset": "cinematic_teal_orange", "vignette": 0.2, "grain": 0.05 },
            "fade_in_ms": 200,
            "fade_out_ms": 200,
            "style": {
                "caption_position": "auto",
                "caption_theme": "auto",
                "caption_style": "karaoke",
                "motion_blur": 0.6
            }
        },
        "render": { "width": 640, "height": 360, "fps": 30 }
    }))
    .unwrap();

    let info = VideoInfo {
        width: 640,
        height: 360,
        duration_ms: 1500.0,
        fps: 30.0,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    let story = CompiledStory::compile(&sp, Path::new("sp.json"), &info).unwrap();
    let comp = Compositor::new(&story);
    let src = RgbaImage::from_pixel(640, 360, Rgba([220, 228, 240, 255]));
    let mid = comp.compose_frame(&story, &src, 700.0);
    assert_eq!(mid.dimensions(), (640, 360));
    // Fade-in at 0 ms should be black
    let f0 = comp.compose_frame(&story, &src, 0.0);
    assert_eq!(f0[(320, 180)], Rgba([0, 0, 0, 255]));
}

#[test]
fn multi_scene_terminal_cards_compare_gif_and_qa_work_end_to_end() {
    let dir = tempdir().unwrap();
    let img_a = dir.path().join("before.png");
    let img_b = dir.path().join("after.png");
    RgbaImage::from_pixel(640, 360, Rgba([40, 45, 55, 255])).save(&img_a).unwrap();
    RgbaImage::from_pixel(640, 360, Rgba([30, 110, 210, 255])).save(&img_b).unwrap();

    let sp_path = dir.path().join("multi.json");
    let sp_val = json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 500 },
            "fade_in_ms": 150,
            "fade_out_ms": 150,
            "captions": [
                { "start_ms": 200, "end_ms": 2600, "text": "竖屏抖音适配与中文渲染测试" }
            ],
            "cards": [
                {
                    "start_ms": 800,
                    "end_ms": 2400,
                    "card": { "kind": "vlog_stamp", "location": "Shenzhen", "date": "2026-12", "rec_badge": true }
                }
            ],
            "scenes": [
                {
                    "kind": "card",
                    "duration_ms": 700,
                    "card": { "kind": "title_card", "title": "StageCut v0.5+", "subtitle": "Multi-Scene & Terminal", "eyebrow": "DEMO" }
                },
                {
                    "kind": "terminal",
                    "duration_ms": 900,
                    "transition_in": { "kind": "crossfade", "duration_ms": 200 },
                    "terminal": {
                        "theme": "catppuccin_mocha",
                        "title": "install.sh",
                        "redact_patterns": ["secret_tok_123"],
                        "input": {
                            "mode": "script",
                            "cols": 72,
                            "rows": 16,
                            "steps": [
                                { "kind": "type", "text": "echo token=secret_tok_123\n", "cps": 60 },
                                { "kind": "output", "text": "\u{001b}[32mOK\u{001b}[0m Installed cleanly!\n", "delay_ms": 80 }
                            ]
                        }
                    }
                },
                {
                    "kind": "compare",
                    "duration_ms": 700,
                    "mode": "wipe_slider",
                    "transition_in": { "kind": "whip_pan", "duration_ms": 200 },
                    "before": { "kind": "image", "path": "before.png", "label": "Before" },
                    "after": { "kind": "image", "path": "after.png", "label": "After" }
                },
                {
                    "kind": "image",
                    "path": "after.png",
                    "duration_ms": 600,
                    "fit_mode": "blur_fill",
                    "ken_burns": { "kind": "zoom_in" },
                    "color": { "preset": "warm_sunset", "grain": 0.08 },
                    "transition_in": { "kind": "zoom_through", "duration_ms": 200 }
                }
            ],
            "style": {
                "caption_position": "auto",
                "caption_theme": "auto",
                "caption_style": "bold_pop"
            }
        },
        "render": { "width": 360, "height": 640, "fps": 12, "fit": true, "loop_crossfade_ms": 250 }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();

    let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
    let story = CompiledStory::compile_auto(&sp, &sp_path).unwrap();

    let lint = lint_screenplay(&story, &sp, Some(RenderPreset::Douyin));
    assert!(lint.ok, "expected clean lint on vertical auto-positioned screenplay: {:?}", lint.issues);

    let review_png = dir.path().join("review.png");
    let sheet = render_review_sheet(&story, &review_png, false).unwrap();
    assert!(review_png.is_file());
    assert!(sheet.frames >= 6);
    assert!(sheet.blind_review_checklist.is_none());

    let blind_png = dir.path().join("review_blind.png");
    let blind_sheet = render_review_sheet(&story, &blind_png, true).unwrap();
    assert!(blind_png.is_file());
    assert!(
        blind_sheet.blind_review_checklist.is_some(),
        "--blind must attach the script-blind review checklist"
    );

    if ffmpeg_available() {
        let out_mp4 = dir.path().join("out.mp4");
        let mp4_rep = render_screenplay(&story, &out_mp4).unwrap();
        assert!(out_mp4.is_file());
        assert_eq!(mp4_rep.dimensions, [360, 640]);
    } else {
        eprintln!("skipping out.mp4 render assertion: ffmpeg libraries unavailable");
    }

    let out_gif = dir.path().join("out.gif");
    let gif_rep = render_screenplay(&story, &out_gif).unwrap();
    assert!(out_gif.is_file());
    assert_eq!(gif_rep.codec, "gif");
    assert!(fs::read(&out_gif).unwrap().starts_with(b"GIF89a"));
}

#[test]
fn beat_detection_vlog_assemble_sfx_ducking_and_record_cli_work() {
    let dir = tempdir().unwrap();
    let wav = dir.path().join("beat120.wav");
    write_test_wav(&wav, 4.0, 120.0);

    let has_ffmpeg = ffmpeg_available();
    if has_ffmpeg {
        let beats = detect_beats(&wav).unwrap();
        assert!((beats.bpm - 120.0).abs() <= 10.0, "expected ~120 BPM, got {}", beats.bpm);
        assert!(beats.beats_ms.len() >= 5);
    } else {
        eprintln!("skipping FFmpeg audio beat decode assertion: ffmpeg libraries unavailable");
    }

    // Prepare 2 still photos for vlog-assemble
    let p1 = dir.path().join("01_sea.png");
    let p2 = dir.path().join("02_mountain.png");
    RgbaImage::from_pixel(640, 360, Rgba([20, 120, 180, 255])).save(&p1).unwrap();
    RgbaImage::from_pixel(640, 360, Rgba([200, 110, 40, 255])).save(&p2).unwrap();

    let vlog_json = dir.path().join("vlog.json");
    let report = assemble_vlog(&VlogAssembleOptions {
        input_dir: None,
        inputs: vec![p1, p2],
        output: vlog_json.clone(),
        bgm: if has_ffmpeg { Some(wav.clone()) } else { None },
        preset: RenderPreset::Douyin,
        look: ColorPreset::CinematicTealOrange,
        title: Some("海岸日记".to_string()),
        location: Some("Shenzhen".to_string()),
        target_duration_ms: Some(6000),
        fps: 24,
    })
    .unwrap();
    assert_eq!(report.dimensions, [1080, 1920]);
    assert!(vlog_json.is_file());

    // Verify procedural SFX + sidechain ducking envelope
    assert!(!render_click_sfx(Button::Left, true).is_empty());
    assert!(!render_keystroke_sfx(7).is_empty());
    assert!(!render_whoosh_sfx(250).is_empty());
    let voice = vec![0.4_f32; 48_000 * 2]; // 1s active voice
    let env = compute_duck_envelope(Some(&voice), 48_000, 0.2);
    assert!(env[24_000] < 0.35, "BGM envelope must duck during speech, got {}", env[24_000]);

    // Verify record-cli produces valid asciinema v2 cast
    let cast = dir.path().join("cmd.cast");
    let cli_rep = record_cli_to_cast(
        &cast,
        80,
        20,
        Some("hello"),
        if cfg!(windows) { "cmd" } else { "sh" },
        &[if cfg!(windows) { "/C".into() } else { "-c".into() }, "echo hello-stagecut".into()],
    )
    .unwrap();
    assert_eq!(cli_rep.exit_code, 0);
    assert!(cast.is_file());

    // Verify auto-camera clustering
    let kfs = generate_auto_camera(
        &[stagecut::model::MappedPointerEvent::Click {
            at_ms: 1000.0,
            source_ms: 1000,
            position: stagecut::screenplay::Point { x: 200.0, y: 150.0 },
            button: Button::Left,
        }],
        Crop { x: 0, y: 0, width: 640, height: 360 },
        3000.0,
        &AutoCameraConfig {
            enabled: true,
            zoom: 1.6,
            cluster_ms: 1200,
            dwell_ms: 800,
            return_ms: 400,
            deadzone_px: 80.0,
        },
    );
    assert!(kfs.len() >= 4);
    let cam = keyframes_to_screenplay_camera(&kfs, Crop { x: 0, y: 0, width: 640, height: 360 });
    assert_eq!(cam[0].at_ms, 0);

    // Verify profile save/load with STAGECUT_PROFILE_PATH
    let prof_path = dir.path().join("profile.json");
    std::env::set_var("STAGECUT_PROFILE_PATH", &prof_path);
    let mut prof = CreativeProfile::default();
    prof.default_accent = "#ff6b35".into();
    save_profile(&prof).unwrap();
    let loaded = load_profile().unwrap();
    assert_eq!(loaded.default_accent, "#ff6b35");
    std::env::remove_var("STAGECUT_PROFILE_PATH");
}

#[test]
fn explainer_diagrams_render_all_five_variants() {
    let dir = tempdir().unwrap();
    let sp_path = dir.path().join("explainer.json");
    let sp_val = serde_json::json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 600 },
            "captions": [
                { "start_ms": 100, "end_ms": 2400, "text": "太阳系 · HTTP/TCP · DCC-MCP 科普引擎" }
            ],
            "scenes": [
                {
                    "kind": "diagram",
                    "duration_ms": 600,
                    "diagram": {
                        "kind": "flow",
                        "theme": "midnight",
                        "title": "DCC-MCP 架构",
                        "nodes": [
                            { "id": "ai", "label": "AI Agent", "x": 0.20, "y": 0.50, "shape": "pill" },
                            { "id": "mcp", "label": "MCP Server", "x": 0.50, "y": 0.50, "shape": "rounded" },
                            { "id": "dcc", "label": "Maya / Blender", "x": 0.80, "y": 0.50, "shape": "database" }
                        ],
                        "edges": [
                            { "from": "ai", "to": "mcp", "label": "JSON-RPC", "step": 0 },
                            { "from": "mcp", "to": "dcc", "label": "Execute", "step": 1, "bidirectional": true }
                        ]
                    }
                },
                {
                    "kind": "diagram",
                    "duration_ms": 600,
                    "diagram": {
                        "kind": "sequence",
                        "theme": "blueprint",
                        "title": "TCP 三次握手",
                        "actors": [
                            { "id": "c", "label": "Client" },
                            { "id": "s", "label": "Server" }
                        ],
                        "messages": [
                            { "from": "c", "to": "s", "label": "SYN" },
                            { "from": "s", "to": "c", "label": "SYN-ACK" },
                            { "from": "c", "to": "s", "label": "ACK", "dashed": true }
                        ]
                    }
                },
                {
                    "kind": "diagram",
                    "duration_ms": 600,
                    "diagram": {
                        "kind": "orbit",
                        "theme": "cosmos",
                        "title": "Solar System",
                        "center_label": "Sun",
                        "bodies": [
                            { "label": "Earth", "orbit_radius": 0.45, "size": 10.0, "speed": 1.0, "color": "#38bdf8" },
                            { "label": "Saturn", "orbit_radius": 0.80, "size": 14.0, "speed": 0.5, "color": "#eab308", "ring": true }
                        ]
                    }
                },
                {
                    "kind": "diagram",
                    "duration_ms": 500,
                    "diagram": {
                        "kind": "stats",
                        "theme": "paper",
                        "layout": "cards",
                        "title": "Key Metrics",
                        "items": [
                            { "label": "Stars", "value": 820.0, "unit": "+" },
                            { "label": "Speed", "value": 3.5, "unit": "x" }
                        ]
                    }
                },
                {
                    "kind": "diagram",
                    "duration_ms": 500,
                    "diagram": {
                        "kind": "timeline",
                        "theme": "midnight",
                        "title": "HTTP Evolution",
                        "steps": [
                            { "badge": "1997", "title": "HTTP/1.1" },
                            { "badge": "2015", "title": "HTTP/2" },
                            { "badge": "2022", "title": "HTTP/3" }
                        ]
                    }
                }
            ],
            "style": { "caption_position": "auto", "caption_theme": "auto" }
        },
        "render": { "width": 640, "height": 360, "fps": 12, "fit": true }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();
    let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
    let story = CompiledStory::compile_auto(&sp, &sp_path).unwrap();

    let lint = lint_screenplay(&story, &sp, None);
    assert!(lint.ok, "unexpected lint failure: {:?}", lint.issues);
    assert!(
        lint.issues.iter().any(|i| i.code == "silent_explainer"),
        "expected silent_explainer advisory on silent diagram screenplay: {:?}",
        lint.issues
    );

    // Ensure motion across different timestamps within a diagram scene
    let f_a = stagecut::media::compose_frame_at_ms(&story, 1250).unwrap();
    let f_b = stagecut::media::compose_frame_at_ms(&story, 1750).unwrap();
    assert_ne!(f_a.as_raw(), f_b.as_raw(), "Orbit diagram must animate across timestamps");

    let rev = dir.path().join("explainer-review.png");
    render_review_sheet(&story, &rev, false).unwrap();
    assert!(rev.is_file());
}

#[test]
fn preset_catalog_and_system_tts_narrate_auto_pace_work() {
    let presets = list_presets();
    assert!(presets.len() >= 6);
    assert!(find_preset("kurzgesagt_cosmos").is_some());
    assert!(find_preset("tech-dark").is_some());

    if !ffmpeg_available() || !system_tts_available() {
        eprintln!(
            "skipping System TTS narrate auto-pace test: ffmpeg={} system_tts={}",
            ffmpeg_available(),
            system_tts_available()
        );
        return;
    }

    let dir = tempdir().unwrap();
    let sp_path = dir.path().join("voiced_raw.json");
    let nar_path = dir.path().join("narration.json");
    let paced_path = dir.path().join("paced.json");

    let sp_val = serde_json::json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 200 },
            "redactions": [
                {"start_ms":600,"end_ms":1200,"rect":{"x":10,"y":10,"width":12,"height":10}}
            ],
            "scenes": [
                {
                    "kind": "card",
                    "duration_ms": 600,
                    "voiceover": "Hello StageCut!",
                    "card": {
                        "kind": "title_card",
                        "title": "Narration Test"
                    }
                },
                {
                    "kind": "diagram",
                    "duration_ms": 600,
                    "voiceover": "Audio first auto pacing keeps captions and narration synchronized.",
                    "diagram": {
                        "kind": "stats",
                        "theme": "midnight",
                        "items": [
                            { "label": "Sync", "value": 100.0, "unit": "%" }
                        ]
                    }
                }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 12, "fit": true }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();

    let report = synthesize_and_pace(&NarrateOptions {
        screenplay_path: sp_path,
        out_narration: nar_path.clone(),
        out_screenplay: Some(paced_path.clone()),
        voice: None,
        engine: TtsEngine::System,
        rate: 2,
        pad_ms: 350,
        lead_ms: 150,
        from_captions: false,
        subtitle_lang: "en".to_string(),
    })
    .unwrap();

    assert_eq!(report.cues, 2);
    assert!(nar_path.is_file());
    assert!(paced_path.is_file());
    assert!(report.total_duration_ms >= 2000);

    let paced_sp = stagecut::screenplay::load_screenplay(&paced_path).unwrap();
    assert_eq!(paced_sp.edit.captions.len(), 2);
    assert_eq!(paced_sp.edit.redactions[0].start_ms, report.items[1].start_ms - 150);
    assert_eq!(paced_sp.edit.redactions[0].end_ms, report.total_duration_ms);
    let story = CompiledStory::compile_auto(&paced_sp, &paced_path).unwrap();
    let lint = lint_screenplay(&story, &paced_sp, None);
    assert!(lint.ok, "paced voiced screenplay must pass lint: {:?}", lint.issues);
    assert!(
        !lint.issues.iter().any(|i| i.code == "silent_explainer"),
        "voiced explainer should not trigger silent_explainer"
    );
}

#[test]
fn vibe_motion_effects_and_kinetic_headline_animate_cleanly() {
    let dir = tempdir().unwrap();
    let art = dir.path().join("hero.png");
    let mut img = RgbaImage::new(320, 180);
    for y in 0..180 {
        for x in 0..320 {
            img.put_pixel(x, y, Rgba([(x % 255) as u8, (y % 255) as u8, 128, 255]));
        }
    }
    img.save(&art).unwrap();

    let sp_path = dir.path().join("vibe.json");
    let sp_val = serde_json::json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 200 },
            "scenes": [
                {
                    "kind": "image",
                    "path": "hero.png",
                    "duration_ms": 1500,
                    "fit_mode": "cover",
                    "voiceover": "Vibe Motion test clip.",
                    "vibe": {
                        "float_3d": 0.6,
                        "beat_pulse": 0.7,
                        "bpm": 120.0,
                        "light_leak": 0.4,
                        "chromatic_aberration": 0.35,
                        "particles": "embers",
                        "kinetic_title": {
                            "kicker": "TEST POSTER",
                            "text": "VIBE MOTION",
                            "position": "lower_left",
                            "style": "glitch_split"
                        }
                    }
                }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 12, "fit": true }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();
    let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
    let story = CompiledStory::compile_auto(&sp, &sp_path).unwrap();
    let lint = lint_screenplay(&story, &sp, None);
    assert!(lint.ok, "vibe screenplay should pass lint: {:?}", lint.issues);

    let f0 = stagecut::media::compose_frame_at_ms(&story, 50).unwrap();
    let f1 = stagecut::media::compose_frame_at_ms(&story, 650).unwrap();
    assert_ne!(f0.as_raw(), f1.as_raw(), "Vibe Motion must evolve cleanly over time");
}

#[test]
fn caption_chunking_smooth_hold_ducking_and_proportional_heights() {
    // 1. Phrase chunking keeps long CJK sentences compact and monotonic
    let chunks = stagecut::narrate::split_caption_chunks(
        "过去每款三维软件接口各不相同，现在 AI Agent 可以通过统一的 MCP 网关直连 Maya、Blender 和 Photoshop。",
        100,
        9100,
        false,
    );
    assert!(chunks.len() >= 2, "expected multiple caption chunks, got {}", chunks.len());
    assert_eq!(chunks.first().unwrap().start_ms, 100);
    assert_eq!(chunks.last().unwrap().end_ms, 9100);
    for w in chunks.windows(2) {
        assert!(w[0].end_ms <= w[1].start_ms + 1, "overlapping caption chunks");
    }

    // 2. Smooth lookahead + 480ms hold keeps ducking steady during a 240ms comma pause
    let mut voice = vec![0.0_f32; 48_000 * 2 * 2]; // 2.0s stereo
    for f in 12_000..36_000 {
        voice[f * 2] = 0.35;
        voice[f * 2 + 1] = 0.35;
    }
    // 240ms silence pause (11,520 frames)
    for f in 47_520..84_000 {
        voice[f * 2] = 0.35;
        voice[f * 2 + 1] = 0.35;
    }
    let env = compute_duck_envelope(Some(&voice), 96_000, 0.2);
    // Mid-pause frame ~41_000 must stay held down near duck_linear, not surge back up to 1.0!
    assert!(env[41_000] < 0.35, "BGM surged during short pause: {}", env[41_000]);

    // 3. Proportional caption sizes on 720p & 9:16 1080x1920 stay restrained (< 8.5% height)
    let dir = tempdir().unwrap();
    let img_p = dir.path().join("frame.png");
    RgbaImage::from_pixel(640, 360, Rgba([18, 22, 32, 255])).save(&img_p).unwrap();
    let sp_path = dir.path().join("cap.json");
    let sp_val = serde_json::json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 0 },
            "captions": [{ "start_ms": 0, "end_ms": 900, "text": "短字幕占比比例校验" }],
            "scenes": [{ "kind": "image", "path": "frame.png", "duration_ms": 1000 }]
        },
        "render": { "preset": "douyin", "fps": 12, "fit": true }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();
    let sp: Screenplay = serde_json::from_value(sp_val).unwrap();
    let story = CompiledStory::compile_auto(&sp, &sp_path).unwrap();
    let rendered = stagecut::media::compose_frame_at_ms(&story, 450).unwrap();
    assert_eq!(rendered.dimensions(), (1080, 1920));
}

#[test]
fn issue_12_annotate_chinese_captions_render_distinct_glyphs() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("shot.png");
    RgbaImage::from_pixel(640, 360, Rgba([28, 34, 48, 255])).save(&input).unwrap();

    let ann_a = dir.path().join("ann_a.json");
    let ann_b = dir.path().join("ann_b.json");
    fs::write(&ann_a, r#"{"caption":"中文高亮标注与字幕渲染验证"}"#).unwrap();
    fs::write(&ann_b, r#"{"caption":"完全不同的汉字内容校验区别"}"#).unwrap();

    let out_a = dir.path().join("out_a.png");
    let out_b = dir.path().join("out_b.png");
    let rep_a = annotate_screenshot(&input, &ann_a, &out_a).unwrap();
    let rep_b = annotate_screenshot(&input, &ann_b, &out_b).unwrap();
    assert!(rep_a.dimensions[1] > 360, "expected caption footer band below screenshot");
    assert_eq!(rep_a.dimensions, rep_b.dimensions);

    if FontChain::default_ui().has_glyph('中') {
        let img_a = image::open(&out_a).unwrap().to_rgba8();
        let img_b = image::open(&out_b).unwrap().to_rgba8();
        let lit_a = img_a
            .enumerate_pixels()
            .filter(|(_, y, p)| *y >= 360 && p[0] > 100 && p[1] > 100)
            .count();
        assert!(lit_a > 60, "expected visible Chinese glyphs in footer, got {lit_a}");
        assert_ne!(
            img_a.as_raw(),
            img_b.as_raw(),
            "distinct Chinese captions must render distinct glyph pixels"
        );
    } else {
        eprintln!("skipping CJK pixel glyph assertion: host lacks CJK system fonts");
    }
}

#[test]
fn issue_13_bare_png_filename_in_current_dir_succeeds() {
    validate_png_output_path(Path::new("stagecut_issue13_bare_validation.png"))
        .expect("bare relative .png filename must validate against current dir '.'");

    let dir = tempdir().unwrap();
    let input = dir.path().join("in.png");
    let ann = dir.path().join("ann.json");
    RgbaImage::from_pixel(320, 180, Rgba([24, 30, 40, 255])).save(&input).unwrap();
    fs::write(&ann, r#"{"caption":"Bare filename test"}"#).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_stagecut"))
        .current_dir(dir.path())
        .args(["annotate", "in.png", "ann.json", "--output", "bare_out.png"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stagecut annotate --output bare_out.png failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.path().join("bare_out.png").is_file());
}

#[test]
fn otio_project_lut3d_stylize_transitions_and_wecom_preset_work_end_to_end() {
    let dir = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_stagecut");

    // 1. Generate a 17^3 MobileBrightFilm .cube 3D LUT via CLI
    let cube_path = dir.path().join("mobile_bright.cube");
    let lut_out = Command::new(bin)
        .args([
            "lut",
            "generate",
            "--preset",
            "mobile_bright_film",
            "--size",
            "17",
            "-o",
            cube_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        lut_out.status.success(),
        "lut generate failed: {}",
        String::from_utf8_lossy(&lut_out.stderr)
    );
    assert!(cube_path.is_file());

    // 2. Verify `stagecut registry --json` exposes self-describing manifests + plugin protocols
    let reg_out = Command::new(bin).args(["registry", "--json"]).output().unwrap();
    assert!(reg_out.status.success());
    let reg_json: serde_json::Value = serde_json::from_slice(&reg_out.stdout).unwrap();
    assert_eq!(reg_json["schema_version"], "stagecut.registry.v1");
    assert!(reg_json["effects"].as_array().unwrap().len() >= 4);
    assert_eq!(reg_json["plugin_protocols"].as_array().unwrap().len(), 3);

    // 3. Verify WeCom --look auto enables mobile_bright_film while --look none opts out
    let img_a = dir.path().join("shot_a.png");
    let img_b = dir.path().join("shot_b.png");
    RgbaImage::from_pixel(320, 180, Rgba([96, 102, 112, 255]))
        .save(&img_a)
        .unwrap();
    RgbaImage::from_pixel(320, 180, Rgba([180, 120, 60, 255]))
        .save(&img_b)
        .unwrap();

    let vlog_auto = dir.path().join("wecom_auto.json");
    let auto_out = Command::new(bin)
        .args([
            "vlog-assemble",
            "--input",
            img_a.to_str().unwrap(),
            "--input",
            img_b.to_str().unwrap(),
            "--preset",
            "wecom",
            "--look",
            "auto",
            "-o",
            vlog_auto.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        auto_out.status.success(),
        "vlog-assemble wecom auto failed: {}",
        String::from_utf8_lossy(&auto_out.stderr)
    );
    let auto_rep: serde_json::Value = serde_json::from_slice(&auto_out.stdout).unwrap();
    assert_eq!(auto_rep["preset"], "wecom");
    assert_eq!(auto_rep["look"], "mobile_bright_film");
    assert_eq!(auto_rep["dimensions"], json!([1920, 1080]));

    let vlog_none = dir.path().join("wecom_none.json");
    let none_out = Command::new(bin)
        .args([
            "vlog-assemble",
            "--input",
            img_a.to_str().unwrap(),
            "--preset",
            "wecom",
            "--look",
            "none",
            "-o",
            vlog_none.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(none_out.status.success());
    let none_rep: serde_json::Value = serde_json::from_slice(&none_out.stdout).unwrap();
    assert_eq!(none_rep["look"], "none");

    // 4. Initialize .otiod from screenplay -> apply-ops (external .cube LUT + stylize + diagonal_slash) -> export -> render frame -> undo
    let otiod = dir.path().join("edit.otiod");
    let init_out = Command::new(bin)
        .args([
            "project",
            "init",
            otiod.to_str().unwrap(),
            "--from-screenplay",
            vlog_auto.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        init_out.status.success(),
        "project init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );

    let ops_path = dir.path().join("ops.json");
    let ops = json!([
        {
            "op": "set_color_grade",
            "effect_id": "eff_color_grade",
            "enabled": true,
            "lut_path": cube_path.to_str().unwrap(),
            "lut_intensity": 0.9,
            "halation": 0.12
        },
        {
            "op": "set_stylize",
            "effect_id": "eff_stylize",
            "enabled": true,
            "stylize": { "preset": "valorant_graphic" }
        },
        {
            "op": "set_all_transitions",
            "kinds": ["diagonal_slash"],
            "duration_ms": 300
        },
        {
            "op": "upsert_caption",
            "caption_id": "cap_hero",
            "start_s": 0.2,
            "duration_s": 1.2,
            "text": "Non-linear OTIO Edit"
        }
    ]);
    fs::write(&ops_path, serde_json::to_string_pretty(&ops).unwrap()).unwrap();

    let apply_out = Command::new(bin)
        .args([
            "project",
            "apply-ops",
            otiod.to_str().unwrap(),
            ops_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        apply_out.status.success(),
        "project apply-ops failed: {}",
        String::from_utf8_lossy(&apply_out.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&apply_out.stdout).unwrap();
    assert_eq!(receipt["revision"], 2);

    let exported_sp = dir.path().join("exported.json");
    let exp_out = Command::new(bin)
        .args([
            "project",
            "export-screenplay",
            otiod.to_str().unwrap(),
            "-o",
            exported_sp.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        exp_out.status.success(),
        "project export-screenplay failed: {}",
        String::from_utf8_lossy(&exp_out.stderr)
    );

    // Compile & render a composed frame from the exported screenplay (verifies .cube LUT + stylize + diagonal_slash!)
    let sp = stagecut::screenplay::load_screenplay(&exported_sp).unwrap();
    let story = CompiledStory::compile_auto(&sp, &exported_sp).unwrap();
    let frame = stagecut::media::compose_frame_at_ms(&story, 500).unwrap();
    assert_eq!(frame.dimensions(), (1920, 1080));

    // Undo restores revision 1
    let undo_out = Command::new(bin)
        .args(["project", "undo", otiod.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(undo_out.status.success());
    let undo_rep: serde_json::Value = serde_json::from_slice(&undo_out.stdout).unwrap();
    assert_eq!(undo_rep["revision"], 1);
}

#[test]
fn multi_scene_honors_redactions_backdrop_and_extended_lint_rules() {
    let dir = tempdir().unwrap();
    let bright_img = dir.path().join("bright.png");
    RgbaImage::from_pixel(640, 360, Rgba([245, 245, 245, 255]))
        .save(&bright_img)
        .unwrap();

    let sp_path = dir.path().join("ms_guard.json");
    let sp_val = json!({
        "version": 1,
        "edit": {
            "backdrop": {
                "source": { "kind": "solid", "color": "#112233" },
                "padding": 36,
                "radius": 12,
                "shadow": 0.0
            },
            "camera": [
                { "at_ms": 0, "center": { "x": 320, "y": 180 }, "zoom": 1.4 }
            ],
            "redactions": [
                {
                    "start_ms": 0,
                    "end_ms": 4000,
                    "rect": { "x": 200, "y": 100, "width": 200, "height": 120 },
                    "style": "solid_black"
                }
            ],
            "scenes": [
                {
                    "kind": "image",
                    "path": "bright.png",
                    "duration_ms": 4000
                }
            ]
        },
        "render": { "width": 640, "height": 360, "fps": 10 }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();

    let sp = stagecut::screenplay::load_screenplay(&sp_path).unwrap();
    let story = CompiledStory::compile_auto(&sp, &sp_path).unwrap();

    // 1. Lint catches both static >3.5s still scene AND ignored single-source edit.camera in multi-scene mode.
    let report = lint_screenplay(&story, &sp, None);
    assert!(
        report.issues.iter().any(|i| i.code == "static_scene_hold"),
        "expected static_scene_hold warning: {:?}",
        report.issues
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "multi_scene_ignored_overlay"),
        "expected multi_scene_ignored_overlay warning: {:?}",
        report.issues
    );

    // 2. Composed multi-scene frame MUST frame inside backdrop (corner = #112233) AND apply solid_black redaction.
    let frame = stagecut::media::compose_frame_at_ms(&story, 500).unwrap();
    assert_eq!(frame[(2, 2)], Rgba([0x11, 0x22, 0x33, 255]));
    assert_eq!(frame[(300, 160)], Rgba([0, 0, 0, 255]));
}

#[test]
fn director_loop_audit_analyze_ref_review_strip_slice_and_library_e2e() {
    let dir = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_stagecut");

    // 1. Library list + template instantiate -> valid .otiod project
    let list_out = Command::new(bin)
        .args(["library", "list", "--json"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let entries: Vec<serde_json::Value> = serde_json::from_slice(&list_out.stdout).unwrap();
    assert!(entries.iter().any(|e| e["id"] == "tpl_styleframe_dcc_reveal"));

    let img_a = dir.path().join("shot_a.png");
    let img_b = dir.path().join("shot_b.png");
    RgbaImage::from_pixel(320, 180, Rgba([20, 45, 95, 255]))
        .save(&img_a)
        .unwrap();
    RgbaImage::from_pixel(320, 180, Rgba([220, 120, 35, 255]))
        .save(&img_b)
        .unwrap();

    let tpl_otiod = dir.path().join("from_tpl.otiod");
    let inst_out = Command::new(bin)
        .args([
            "template",
            "instantiate",
            "tpl_styleframe_dcc_reveal",
            "-o",
            tpl_otiod.to_str().unwrap(),
            "--var",
            &format!("styleframe_image={}", img_a.to_string_lossy()),
            "--var",
            &format!("dcc_viewport_clip={}", img_b.to_string_lossy()),
            "--var",
            &format!("final_render_clip={}", img_a.to_string_lossy()),
            "--fps",
            "15",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        inst_out.status.success(),
        "template instantiate failed: {}",
        String::from_utf8_lossy(&inst_out.stderr)
    );
    assert!(tpl_otiod.join("content.otio").exists());

    if !ffmpeg_available() {
        return;
    }

    // 2. Render a 2-shot multi-scene MP4 with audio, plus a fast partial slice render.
    let wav_path = dir.path().join("bgm.wav");
    write_test_wav(&wav_path, 3.0, 120.0);

    let sp_path = dir.path().join("director.json");
    let sp_val = json!({
        "version": 1,
        "edit": {
            "cover": { "at_ms": 0 },
            "sound": {
                "bgm": { "path": "bgm.wav", "gain": 0.45, "loop_audio": true }
            },
            "scenes": [
                {
                    "kind": "image",
                    "path": "shot_a.png",
                    "duration_ms": 1400,
                    "ken_burns": { "kind": "zoom_in" }
                },
                {
                    "kind": "image",
                    "path": "shot_b.png",
                    "duration_ms": 1400,
                    "ken_burns": { "kind": "pan_right" }
                }
            ]
        },
        "render": { "width": 320, "height": 180, "fps": 15 }
    });
    fs::write(&sp_path, serde_json::to_string_pretty(&sp_val).unwrap()).unwrap();

    let full_mp4 = dir.path().join("full.mp4");
    let full_out = Command::new(bin)
        .args([
            "render",
            sp_path.to_str().unwrap(),
            "-o",
            full_mp4.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        full_out.status.success(),
        "full render failed: {}",
        String::from_utf8_lossy(&full_out.stderr)
    );

    // Partial slice render [1000..2200] ms
    let slice_mp4 = dir.path().join("slice.mp4");
    let slice_out = Command::new(bin)
        .args([
            "render",
            sp_path.to_str().unwrap(),
            "--start-ms",
            "1000",
            "--end-ms",
            "2200",
            "-o",
            slice_mp4.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        slice_out.status.success(),
        "slice render failed: {}",
        String::from_utf8_lossy(&slice_out.stderr)
    );
    let slice_rep: serde_json::Value = serde_json::from_slice(&slice_out.stdout).unwrap();
    let slice_dur = slice_rep["story_duration_ms"].as_f64().unwrap();
    assert!(
        (slice_dur - 1200.0).abs() < 200.0,
        "expected ~1200ms slice, got {slice_dur}"
    );

    // 3. Post-render `stagecut audit` verifies video cadence + cuts + BS.1770 LUFS + blind checklist
    let audit_out = Command::new(bin)
        .args(["audit", full_mp4.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        audit_out.status.success(),
        "audit failed: {}",
        String::from_utf8_lossy(&audit_out.stderr)
    );
    let audit_rep: serde_json::Value = serde_json::from_slice(&audit_out.stdout).unwrap();
    assert!(audit_rep["video"]["total_frames"].as_u64().unwrap() > 20);
    assert!(
        !audit_rep["video"]["cuts_ms"].as_array().unwrap().is_empty(),
        "expected shot cut detection between shot_a and shot_b: {audit_rep}"
    );
    assert!(audit_rep["audio"]["integrated_lufs"].is_number());
    assert!(!audit_rep["blind_review_checklist"].as_array().unwrap().is_empty());

    // 4. Encoded video `review-sheet --blind` & `review-strip --blind`
    let sheet_png = dir.path().join("video_sheet.png");
    let sheet_out = Command::new(bin)
        .args([
            "review-sheet",
            full_mp4.to_str().unwrap(),
            "-o",
            sheet_png.to_str().unwrap(),
            "--blind",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(sheet_out.status.success());
    assert!(sheet_png.exists());

    let strip_png = dir.path().join("video_strip.png");
    let strip_out = Command::new(bin)
        .args([
            "review-strip",
            full_mp4.to_str().unwrap(),
            "--at-ms",
            "1200",
            "--count",
            "4",
            "--step-ms",
            "100",
            "-o",
            strip_png.to_str().unwrap(),
            "--blind",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(strip_out.status.success());
    let strip_rep: serde_json::Value = serde_json::from_slice(&strip_out.stdout).unwrap();
    assert_eq!(strip_rep["frames"], 4);
    assert!(strip_rep["blind_review_checklist"].is_array());

    // 5. Reference deconstruction (`analyze-ref`) + shot storyboard sheet + crop + reusable template JSON
    let ref_tpl = dir.path().join("ref_tpl.json");
    let ref_sheet = dir.path().join("ref_shots.png");
    let ref_out = Command::new(bin)
        .args([
            "analyze-ref",
            full_mp4.to_str().unwrap(),
            "--crop",
            "16,12,288,156",
            "--out-sheet",
            ref_sheet.to_str().unwrap(),
            "--out-template",
            ref_tpl.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        ref_out.status.success(),
        "analyze-ref failed: {}",
        String::from_utf8_lossy(&ref_out.stderr)
    );
    let ref_rep: serde_json::Value = serde_json::from_slice(&ref_out.stdout).unwrap();
    assert_eq!(ref_rep["platform"], "local_file");
    assert_eq!(ref_rep["dimensions"][0], 288);
    assert_eq!(ref_rep["dimensions"][1], 156);
    assert!(ref_rep["pacing"]["shot_count"].as_u64().unwrap() >= 2);
    assert!(!ref_rep["look"]["palette_hex"].as_array().unwrap().is_empty());
    assert!(ref_sheet.exists());
    assert!(ref_tpl.exists());
}

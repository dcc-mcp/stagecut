//! Golden-frame regression harness for StageCut color, typography, and alpha overlays.
//!
//! Baselines are committed PNGs under `tests/golden/`. Each case specifies a
//! pixel tolerance; the harness compares dimensions, alpha, and per-channel
//! maximum/mean absolute error, so opt-in effects can be verified against the
//! exact rendered pixels while neutral defaults stay bit-exact.

use std::fs;
use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use serde::Deserialize;
use serde_json::json;

const GOLDEN_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

#[derive(Debug, Clone, Deserialize)]
struct GoldenSpec {
    name: String,
    screenplay: serde_json::Value,
    at_ms: i64,
    tolerance: u8,
}

fn golden_path(name: &str) -> PathBuf {
    Path::new(GOLDEN_DIR).join(format!("{name}.png"))
}

fn render_case(spec: &GoldenSpec, dir: &Path) -> RgbaImage {
    let sp: stagecut::screenplay::Screenplay = serde_json::from_value(spec.screenplay.clone())
        .unwrap_or_else(|e| panic!("{}: invalid screenplay: {e}", spec.name));
    let info = stagecut::media::VideoInfo {
        width: 320,
        height: 180,
        duration_ms: 1000.0,
        fps: 30.0,
        audio_streams: 0,
        codec: "h264".into(),
        pixel_format: "yuv420p".into(),
    };
    let story = stagecut::model::CompiledStory::compile(&sp, dir, &info)
        .unwrap_or_else(|e| panic!("{}: compile failed: {e}", spec.name));
    let mut session = stagecut::media::PreviewSession::new(&story);
    session
        .frame(spec.at_ms as f64)
        .unwrap_or_else(|e| panic!("{}: frame failed: {e}", spec.name))
}

fn compare(spec: &GoldenSpec, actual: &RgbaImage, expected: &RgbaImage) {
    assert_eq!(
        actual.dimensions(),
        expected.dimensions(),
        "{}: dimension mismatch",
        spec.name
    );
    let mut max_diff = 0u8;
    let mut total_diff = 0u64;
    let mut count = 0u64;
    for (a, e) in actual.as_raw().iter().zip(expected.as_raw()) {
        let d = a.abs_diff(*e);
        max_diff = max_diff.max(d);
        total_diff += d as u64;
        count += 1;
    }
    let mean_diff = total_diff as f64 / count.max(1) as f64;
    assert!(
        max_diff <= spec.tolerance,
        "{}: max channel diff {max_diff} exceeds tolerance {} (mean {mean_diff:.3}); run with STAGECUT_UPDATE_GOLDEN=1 to review and refresh baselines",
        spec.name,
        spec.tolerance
    );
}

fn base_script() -> serde_json::Value {
    json!({
        "version": 1,
        "recording": {"path": "golden/color_chart.mp4"},
        "edit": {"clips": [{"start_ms": 0, "end_ms": 1000}], "cover": {"at_ms": 0}},
        "render": {"width": 320, "height": 180}
    })
}

/// Color checker style patches spanning neutral grays, saturated primaries, and skin tones.
fn color_chart() -> RgbaImage {
    let patches: [[u8; 3]; 8] = [
        [24, 24, 24],
        [128, 128, 128],
        [235, 235, 235],
        [220, 40, 40],
        [40, 200, 60],
        [50, 90, 230],
        [225, 180, 90],
        [190, 130, 110],
    ];
    RgbaImage::from_fn(320, 180, |x, _| {
        let p = patches[(x as usize / 40).min(patches.len() - 1)];
        Rgba([p[0], p[1], p[2], 255])
    })
}

fn cases(dir: &Path) -> Vec<GoldenSpec> {
    let mut specs: Vec<GoldenSpec> = serde_json::from_str(
        &fs::read_to_string(dir.join("cases.json")).expect("read tests/golden/cases.json"),
    )
    .expect("parse tests/golden/cases.json");
    for spec in &mut specs {
        let mut script = base_script();
        let edit = spec.screenplay.get("edit").cloned().unwrap_or(json!({}));
        script["edit"]
            .as_object_mut()
            .unwrap()
            .extend(edit.as_object().unwrap().clone());
        spec.screenplay = script;
    }
    specs
}

fn fixture_inputs(dir: &Path, update: bool) {
    let chart_path = dir.join("color_chart.png");
    if update || !chart_path.exists() {
        color_chart().save(chart_path).unwrap();
    }
    let alpha_path = dir.join("alpha_overlay.png");
    if update || !alpha_path.exists() {
        RgbaImage::from_fn(48, 48, |x, y| {
            let alpha = if x < 12 || y < 12 {
                0
            } else if x < 24 || y < 24 {
                128
            } else {
                255
            };
            Rgba([180, 180, 180, alpha])
        })
        .save(alpha_path)
        .unwrap();
    }
}

#[test]
fn golden_frames_match_within_tolerance() {
    let dir = Path::new(GOLDEN_DIR);
    let update = std::env::var("STAGECUT_UPDATE_GOLDEN").is_ok();
    fixture_inputs(dir, update);
    for spec in cases(dir) {
        let actual = render_case(&spec, dir);
        let path = golden_path(&spec.name);
        if update {
            actual.save(&path).unwrap();
            continue;
        }
        let expected = image::open(&path).unwrap().into_rgba8();
        compare(&spec, &actual, &expected);
    }
}

#[test]
fn neutral_defaults_are_bit_exact_and_opt_in_effects_change_pixels() {
    let dir = Path::new(GOLDEN_DIR);
    let by_name: std::collections::HashMap<_, _> = cases(dir)
        .into_iter()
        .map(|s| (s.name.clone(), s))
        .collect();
    for name in ["default_sdr", "default_text", "default_alpha"] {
        assert_eq!(by_name[name].tolerance, 0, "{name} must be bit-exact");
        assert_eq!(
            by_name[name].screenplay["edit"]["color"],
            json!({"preset": "none", "white_balance": 0.5, "highlight_rolloff": 0, "layer_blend": "over"})
        );
    }
    let neutral = render_case(&by_name["default_sdr"], dir);
    let graded = render_case(&by_name["opt_in_grade"], dir);
    let scopes = stagecut::color_scopes::ColorScopes::from_image(&neutral);
    let graded_scopes = stagecut::color_scopes::ColorScopes::from_image(&graded);
    assert_ne!(neutral, graded);
    assert!(scopes.mean_rgb_delta(&graded_scopes) > 2.0);
    assert!(by_name["opt_in_layer_blend"].tolerance == 0);
}

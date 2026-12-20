use super::*;
use image::Rgba;

#[test]
fn small_pointers_move_at_every_frame_across_resolutions() {
    for (w, h, rw, rh, step) in [
        (2560, 1440, 30, 36, 6),
        (1920, 1080, 16, 24, 4),
        (1920, 1080, 20, 24, 3),
        (2560, 1440, 20, 24, 2),
        (1920, 1080, 16, 24, 1),
        (2560, 1440, 16, 24, 1),
    ] {
        let mut frame = RgbaImage::from_pixel(w, h, Rgba([37, 39, 45, 255]));
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        for f in 0..72 {
            let x = 192 + f * step;
            for y in 506..506 + rh {
                for px in x..x + rw {
                    frame.put_pixel(px, y, Rgba([240, 240, 240, 255]));
                }
            }
            analyzer.push_frame(f as f64 * 1000.0 / 60.0, &frame);
            for y in 506..506 + rh {
                for px in x..x + rw {
                    frame.put_pixel(px, y, Rgba([37, 39, 45, 255]));
                }
            }
        }
        let (metrics, _) = analyzer.finalize(1200.0);
        assert_eq!(metrics.unique_frames, 72, "{w}x{h}, {rw}x{rh}, step {step}: {metrics:?}");
        assert!(!metrics.cadence_mismatch);
        assert!(metrics.freeze_segments.is_empty());
    }
}

#[test]
fn periodic_texture_translation_survives_coarse_grid_aliasing() {
    let mut analyzer = VideoFrameAnalyzer::new(60.0);
    let mut frame = RgbaImage::new(1920, 1080);
    for f in 0..6 {
        for (x, _, pixel) in frame.enumerate_pixels_mut() {
            let value = if (x + f) % 2 == 0 { 20 } else { 240 };
            *pixel = Rgba([value, value, value, 255]);
        }
        analyzer.push_frame(f as f64 * 1000.0 / 60.0, &frame);
    }
    let (metrics, _) = analyzer.finalize(100.0);
    assert_eq!(metrics.unique_frames, 6);
}

#[test]
fn weak_residuals_and_isolated_hot_pixels_are_not_motion() {
    let base = RgbaImage::from_pixel(320, 180, Rgba([100, 100, 100, 255]));
    let mut noisy = RgbaImage::from_pixel(320, 180, Rgba([120, 120, 120, 255]));
    for x in 0..LOCAL_CHANGED_PIXELS - 1 {
        noisy.put_pixel(x as u32, 0, Rgba([250, 250, 250, 255]));
    }
    assert!(!VideoFrameAnalyzer::has_local_motion(&base, &noisy));
}

#[test]
fn contrast_texture_keeps_histogram_and_cut_behavior() {
    let mut first = RgbaImage::new(1920, 1080);
    for (x, _, pixel) in first.enumerate_pixels_mut() {
        let value = if x % 2 == 0 { 0 } else { 254 };
        *pixel = Rgba([value, value, value, 255]);
    }
    let mut second = first.clone();
    for p in second.pixels_mut() {
        for channel in &mut p.0[..3] {
            *channel += 1;
        }
    }
    let a = FrameSignature::extract(0.0, &first);
    let b = FrameSignature::extract(16.0, &second);
    assert_eq!(a.hist_l1(&b), 0.0, "pixel samples must not collapse into averaged gray bins");
    let mut analyzer = VideoFrameAnalyzer::new(60.0);
    analyzer.push_frame(0.0, &first);
    analyzer.push_frame(16.0, &second);
    assert!(analyzer.finalize(33.0).0.cuts_ms.is_empty());
}

// Run explicitly with STAGECUT_TEST_FFMPEG pointing to a GPL FFmpeg build
// providing libx264 and libvpx-vp9. Decode through the same executable so this
// regression does not depend on the application's optional shared libraries.
#[test]
#[ignore = "requires STAGECUT_TEST_FFMPEG with libx264 and libvpx-vp9"]
fn lossy_codecs_preserve_cadence_and_static_holds() {
    use std::process::Command;
    let ffmpeg = std::env::var_os("STAGECUT_TEST_FFMPEG").expect("set STAGECUT_TEST_FFMPEG");
    let dir = tempfile::tempdir().unwrap();
    for (codec, crf, extension) in [
        ("libx264", "23", "mp4"),
        ("libx264", "28", "mp4"),
        ("libx264", "32", "mp4"),
        ("libx264", "35", "mp4"),
        ("libvpx-vp9", "34", "webm"),
    ] {
        for static_hold in [false, true] {
            let path = dir.path().join(format!("{codec}-{crf}-{static_hold}.{extension}"));
            let source = if static_hold {
                "testsrc2=size=320x180:rate=1:duration=1"
            } else {
                "testsrc2=size=320x180:rate=24:duration=3"
            };
            let filter = if static_hold {
                "tpad=stop_mode=clone:stop_duration=3,fps=60"
            } else {
                "fps=60"
            };
            let mut command = Command::new(&ffmpeg);
            command.args(["-v", "error", "-y", "-f", "lavfi", "-i", source, "-vf", filter,
                "-an", "-c:v", codec, "-crf", crf, "-pix_fmt", "yuv420p"]);
            if codec == "libx264" {
                command.args(["-preset", "medium"]);
            } else {
                command.args(["-b:v", "0", "-deadline", "good", "-cpu-used", "4"]);
            }
            let encoded = command.arg(&path).output().unwrap();
            assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
            let decoded = Command::new(&ffmpeg).args(["-v", "error", "-i"])
                .arg(&path).args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
                .output().unwrap();
            assert!(decoded.status.success(), "{}", String::from_utf8_lossy(&decoded.stderr));
            let mut analyzer = VideoFrameAnalyzer::new(60.0);
            let mut coarse = VideoFrameAnalyzer::new(60.0);
            let mut frame = RgbaImage::new(320, 180);
            let mut count = 0;
            for (index, bytes) in decoded.stdout.chunks_exact(320 * 180 * 4).enumerate() {
                frame.as_mut().copy_from_slice(bytes);
                coarse.push_signature(FrameSignature::extract(index as f64 * 1000.0 / 60.0, &frame));
                analyzer.push_frame(index as f64 * 1000.0 / 60.0, &frame);
                count += 1;
            }
            let (metrics, _) = analyzer.finalize(count as f64 * 1000.0 / 60.0);
            let (baseline, _) = coarse.finalize(count as f64 * 1000.0 / 60.0);
            eprintln!("{codec} CRF {crf}, static={static_hold}: {metrics:?}");
            assert_eq!(count, if static_hold { 240 } else { 180 });
            if static_hold {
                assert_eq!(metrics.unique_frames, 1, "{codec} CRF {crf}: {metrics:?}");
                assert_eq!(metrics.freeze_segments.len(), 1);
                assert!(!metrics.cadence_mismatch);
            } else {
                assert_eq!(metrics.unique_frames, baseline.unique_frames,
                    "local detection must preserve the coarse baseline under codec noise: {codec} CRF {crf}: {metrics:?}");
                assert!((72..=80).contains(&metrics.unique_frames), "{codec} CRF {crf}: {metrics:?}");
                assert!(metrics.cadence_mismatch);
            }
        }
    }
}

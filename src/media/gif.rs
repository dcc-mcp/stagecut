//! Animated GIF export using NeuQuant 256-color quantization and optional seamless loop crossfade.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{bail, Context, Result};
use color_quant::NeuQuant;
use gif::{Encoder, Frame, Repeat};
use image::RgbaImage;
use tempfile::NamedTempFile;

use super::RenderReport;
use crate::model::CompiledStory;
use crate::transitions::blend_transition;
use crate::screenplay::TransitionKind;

/// Maximum GIF frame rate whose rounded centisecond delay stays at least `2` cs
/// (20 ms). Major browsers normalize GIF delays `<= 1` cs (0 or 10 ms) to `100` ms.
const MAX_GIF_FPS: u32 = 50;

/// Returns the cumulative timestamp in centiseconds for `frame_index`,
/// rounded half-up to the nearest integer using exact integer arithmetic.
fn cumulative_timestamp_cs(frame_index: usize, fps: u32) -> u64 {
    let fps = fps.max(1) as u64;
    (frame_index as u64 * 100 + fps / 2) / fps
}

/// Computes the GIF89a centisecond delay for frame `frame_index` so cumulative
/// frame durations stay aligned with `fps` without drift.
///
/// Frame rates above [`MAX_GIF_FPS`] (50 fps) are clamped to `50` fps so every
/// emitted delay is at least `2` cs (20 ms) and avoids browser clamping to
/// `100` ms. Callers exporting `fps > 50` should resample frames with
/// [`resample_for_gif`] to keep total duration aligned.
///
/// Examples:
/// - `30 fps`: repeating `3, 4, 3` (10 cs per 3 frames)
/// - `15 fps`: repeating `7, 6, 7` (20 cs per 3 frames)
/// - `24 fps`: repeating `4, 4, 5, 4, 4, 4` (25 cs per 6 frames)
/// - Exact divisors of 100 (`10, 20, 25, 50`): uniform delays
fn frame_delay_cs(frame_index: usize, fps: u32) -> u16 {
    let fps = fps.clamp(1, MAX_GIF_FPS);
    let start_cs = cumulative_timestamp_cs(frame_index, fps);
    let end_cs = cumulative_timestamp_cs(frame_index + 1, fps);
    end_cs.saturating_sub(start_cs).max(2) as u16
}

/// Resamples frames to at most [`MAX_GIF_FPS`] (50 fps) using nearest-neighbor
/// timestamp selection so exported GIFs stay smooth in browsers while keeping
/// total playback duration aligned.
fn resample_for_gif(frames: Vec<RgbaImage>, fps: u32) -> (Vec<RgbaImage>, u32) {
    if fps <= MAX_GIF_FPS || frames.len() <= 1 {
        return (frames, fps.clamp(1, MAX_GIF_FPS));
    }

    let fps_u64 = fps as u64;
    let max_u64 = MAX_GIF_FPS as u64;
    let src_len = frames.len();
    let target_len = ((src_len as u64 * max_u64 + fps_u64 / 2) / fps_u64)
        .max(1)
        .min(src_len as u64) as usize;

    let mut kept = vec![false; src_len];
    for out_idx in 0..target_len {
        let src_idx = ((out_idx as u64 * fps_u64 + max_u64 / 2) / max_u64)
            .min((src_len - 1) as u64) as usize;
        kept[src_idx] = true;
    }

    let resampled = frames
        .into_iter()
        .enumerate()
        .filter_map(|(idx, img)| kept[idx].then_some(img))
        .collect();
    (resampled, MAX_GIF_FPS)
}

fn encode_gif_frames(
    path: &Path,
    width: u16,
    height: u16,
    fps: u32,
    frames: Vec<RgbaImage>,
) -> Result<()> {
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = Encoder::new(writer, width, height, &[])?;
    encoder.set_repeat(Repeat::Infinite)?;

    for (idx, img) in frames.into_iter().enumerate() {
        let raw = img.into_raw();
        let nq = NeuQuant::new(10, 256, &raw);
        let palette = nq.color_map_rgb();
        let indices: Vec<u8> = raw
            .chunks_exact(4)
            .map(|px| nq.index_of(px) as u8)
            .collect();
        let mut frame = Frame::from_indexed_pixels(width, height, indices, None);
        frame.palette = Some(palette);
        frame.delay = frame_delay_cs(idx, fps);
        encoder.write_frame(&frame)?;
    }

    let writer = encoder.into_inner()?;
    writer.into_inner().map_err(|e| e.into_error())?;
    Ok(())
}

pub(crate) fn render_gif_frames(
    story: &CompiledStory,
    frames: Vec<RgbaImage>,
    output_path: &Path,
) -> Result<RenderReport> {
    if frames.is_empty() {
        bail!("Cannot export GIF with zero frames");
    }
    if output_path.exists() {
        bail!("Refusing to overwrite existing output {}", output_path.display());
    }
    let width = story.output_width;
    let height = story.output_height;
    if width > u16::MAX as u32 || height > u16::MAX as u32 {
        bail!("GIF dimensions exceed 65535");
    }

    let (mut processed, effective_fps) = resample_for_gif(frames, story.fps);
    if let Some(xfade_ms) = story.loop_crossfade_ms {
        let xfade_frames = ((xfade_ms as f64 / 1000.0) * effective_fps as f64)
            .round()
            .max(1.0) as usize;
        if xfade_frames * 2 < processed.len() {
            let head: Vec<RgbaImage> = processed[..xfade_frames].to_vec();
            let tail_start = processed.len() - xfade_frames;
            for (i, head_img) in head.iter().enumerate() {
                let t = (i + 1) as f64 / xfade_frames as f64;
                processed[tail_start + i] = blend_transition(
                    &processed[tail_start + i],
                    head_img,
                    TransitionKind::Crossfade,
                    t,
                );
            }
        }
    }

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent)?;
    }

    let temp = NamedTempFile::new_in(parent).context("Stage GIF output")?;
    let total_written = processed.len();

    encode_gif_frames(temp.path(), width as u16, height as u16, effective_fps, processed)?;

    temp.persist_noclobber(output_path)
        .map_err(|e| anyhow::anyhow!("Publish GIF {}: {}", output_path.display(), e.error))?;
    let bytes = std::fs::metadata(output_path)?.len();

    Ok(RenderReport {
        audio_streams: 0,
        bytes,
        codec: "gif".to_string(),
        cover: story.cover,
        dimensions: [width, height],
        duration_ms: story.story_duration_ms,
        fps: effective_fps,
        frames: total_written,
        output: output_path.to_string_lossy().into_owned(),
        pixel_format: "pal8".to_string(),
        source: story.source_path.to_string_lossy().into_owned(),
        source_audio_track: None,
        story_duration_ms: story.story_duration_ms,
        story_frames: story.story_frames,
        subtitles: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::VideoInfo;
    use crate::screenplay::{Clip, Edit, Recording, Render, Screenplay};
    use gif::DecodeOptions;
    use image::Rgba;

    fn collect_delays(frame_count: usize, fps: u32) -> Vec<u16> {
        (0..frame_count).map(|i| frame_delay_cs(i, fps)).collect()
    }

    fn decode_gif_delays(path: &Path) -> Vec<u16> {
        let file = File::open(path).unwrap();
        let mut decoder = DecodeOptions::new().read_info(file).unwrap();
        let mut delays = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            delays.push(frame.delay);
        }
        delays
    }

    fn test_story(fps: u32, duration_ms: u64, loop_crossfade_ms: Option<u32>) -> CompiledStory {
        let sp = Screenplay {
            version: 1,
            recording: Recording {
                path: "source.mp4".into(),
                ..Default::default()
            },
            edit: Edit {
                clips: vec![Clip {
                    start_ms: 0,
                    end_ms: duration_ms as i64,
                    speed: 1.0,
                }],
                ..Default::default()
            },
            render: Render {
                fps,
                width: Some(4),
                height: Some(4),
                loop_crossfade_ms,
                ..Default::default()
            },
            matting: None,
        };
        let info = VideoInfo {
            width: 4,
            height: 4,
            duration_ms: duration_ms as f64,
            fps: fps as f64,
            audio_streams: 0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
        };
        CompiledStory::compile(&sp, Path::new("base.json"), &info).unwrap()
    }

    #[test]
    fn frame_delay_patterns_match_cumulative_rounding() {
        assert_eq!(collect_delays(6, 30), vec![3, 4, 3, 3, 4, 3]);
        assert_eq!(collect_delays(6, 15), vec![7, 6, 7, 7, 6, 7]);
        assert_eq!(collect_delays(6, 24), vec![4, 4, 5, 4, 4, 4]);
    }

    #[test]
    fn exact_divisors_emit_uniform_delays() {
        for (fps, expected) in [(10, 10), (20, 5), (25, 4), (50, 2)] {
            assert_eq!(collect_delays(25, fps), vec![expected; 25], "fps={fps}");
        }
    }

    #[test]
    fn total_delay_tracks_story_duration_without_drift() {
        for (fps, frames, expected_cs) in [
            (15, 105, 700),
            (20, 140, 700),
            (24, 168, 700),
            (30, 210, 700),
            (50, 350, 700),
        ] {
            let total: u64 = collect_delays(frames, fps).into_iter().map(u64::from).sum();
            assert_eq!(total, expected_cs, "fps={fps} frames={frames}");
        }

        for fps in [15, 20, 24, 30, 50] {
            let mut running = 0i64;
            for idx in 0..210 {
                running += frame_delay_cs(idx, fps) as i64;
                let ideal = ((idx + 1) as f64 * 100.0 / fps as f64).round() as i64;
                assert!(
                    (running - ideal).abs() <= 1,
                    "drift exceeded ±1 cs at fps={fps} frame={idx}: got {running}, expected {ideal}"
                );
            }
        }
    }

    #[test]
    fn high_fps_delays_stay_browser_safe_at_least_two_cs() {
        for fps in [51, 60, 120, 240] {
            let delays = collect_delays(20, fps);
            assert!(
                delays.iter().all(|&d| d >= 2),
                "fps={fps} emitted browser-clamped delay: {delays:?}"
            );
        }
    }

    #[test]
    fn resample_for_gif_caps_high_fps_and_preserves_duration() {
        for (fps, src_len, expected_len) in [
            (51, 51, 50),
            (60, 60, 50),
            (60, 1, 1),
            (120, 120, 50),
            (240, 240, 50),
            (30, 30, 30),
        ] {
            let frames = (0..src_len)
                .map(|i| RgbaImage::from_pixel(2, 2, Rgba([i as u8, 0, 0, 255])))
                .collect();
            let (resampled, effective_fps) = resample_for_gif(frames, fps);
            assert_eq!(effective_fps, fps.min(MAX_GIF_FPS), "fps={fps}");
            assert_eq!(resampled.len(), expected_len, "fps={fps} src_len={src_len}");
            assert_eq!(resampled[0].get_pixel(0, 0)[0], 0, "first frame preserved for fps={fps}");
            for (out_idx, img) in resampled.iter().enumerate() {
                let src_idx = img.get_pixel(0, 0)[0] as f64;
                let src_time = src_idx / fps as f64;
                let out_time = out_idx as f64 / effective_fps as f64;
                assert!(
                    (src_time - out_time).abs() <= 0.5 / fps as f64 + 1e-9,
                    "timestamp misaligned at fps={fps} out_idx={out_idx}: src_idx={src_idx}"
                );
            }
        }
    }

    #[test]
    fn render_gif_frames_resamples_60fps_with_browser_safe_delays() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("sixty.gif");
        let story = test_story(60, 1000, Some(200));
        let frames = (0..60)
            .map(|i| RgbaImage::from_pixel(4, 4, Rgba([(i * 4) as u8, 96, 160, 255])))
            .collect();

        let report = render_gif_frames(&story, frames, &out).unwrap();
        assert_eq!(report.fps, 50);
        assert_eq!(report.frames, 50);
        assert_eq!(report.story_frames, 60);

        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        assert_eq!(bytes.last().copied(), Some(0x3B), "GIF trailer missing");

        let delays = decode_gif_delays(&out);
        assert_eq!(delays, vec![2; 50]);
        let total_cs: u64 = delays.into_iter().map(u64::from).sum();
        assert_eq!(total_cs, 100, "1s clip at 60 fps should play in 1.00s");
    }

    #[test]
    fn encoded_gif_preserves_per_frame_delays_and_trailer() {
        let dir = tempfile::tempdir().unwrap();
        for (fps, frame_count, expected_prefix) in [
            (15, 15, vec![7, 6, 7, 7, 6, 7]),
            (20, 20, vec![5, 5, 5, 5, 5, 5]),
            (24, 24, vec![4, 4, 5, 4, 4, 4]),
            (30, 30, vec![3, 4, 3, 3, 4, 3]),
            (50, 50, vec![2, 2, 2, 2, 2, 2]),
        ] {
            let out = dir.path().join(format!("test_{fps}.gif"));
            let frames = vec![RgbaImage::from_pixel(4, 4, Rgba([32, 96, 160, 255])); frame_count];
            encode_gif_frames(&out, 4, 4, fps, frames).unwrap();

            let bytes = std::fs::read(&out).unwrap();
            assert_eq!(bytes.last().copied(), Some(0x3B), "GIF trailer missing for fps={fps}");

            let delays = decode_gif_delays(&out);
            assert_eq!(delays.len(), frame_count, "fps={fps}");
            assert_eq!(&delays[..expected_prefix.len()], expected_prefix.as_slice(), "fps={fps}");
            let total_cs: u64 = delays.into_iter().map(u64::from).sum();
            assert_eq!(total_cs, 100, "1s clip at fps={fps}");
        }
    }
}

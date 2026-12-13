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

    let mut processed = frames;
    if let Some(xfade_ms) = story.loop_crossfade_ms {
        let xfade_frames = ((xfade_ms as f64 / 1000.0) * story.fps as f64)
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
    let delay_cs = ((100.0 / story.fps as f64).round() as u16).max(1);
    let total_written = processed.len();

    {
        let file = File::create(temp.path())?;
        let writer = BufWriter::new(file);
        let mut encoder = Encoder::new(writer, width as u16, height as u16, &[])?;
        encoder.set_repeat(Repeat::Infinite)?;

        for img in processed {
            let raw = img.into_raw();
            let nq = NeuQuant::new(10, 256, &raw);
            let palette = nq.color_map_rgb();
            let indices: Vec<u8> = raw
                .chunks_exact(4)
                .map(|px| nq.index_of(px) as u8)
                .collect();
            let mut frame = Frame::from_indexed_pixels(
                width as u16,
                height as u16,
                indices,
                None,
            );
            frame.palette = Some(palette);
            frame.delay = delay_cs;
            encoder.write_frame(&frame)?;
        }
    }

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
        fps: story.fps,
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

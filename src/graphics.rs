//! A bounded, story-time image layer and frame-sequence compositor.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use image::imageops::{overlay, replace, resize, FilterType};
use image::{DynamicImage, RgbaImage};

use crate::scaling::Crop;
use crate::screenplay::{Graphic, GraphicSource, LayerBlendMode, MAX_FPS};

#[derive(Debug, Clone)]
pub struct GraphicLayer {
    start_ms: i64,
    end_ms: i64,
    rect: Crop,
    frames: Vec<PathBuf>,
    fps: u32,
}

impl GraphicLayer {
    pub fn compile(
        graphic: &Graphic,
        root: &Path,
        width: u32,
        height: u32,
        duration_ms: f64,
    ) -> Result<Self> {
        let Graphic {
            start_ms,
            end_ms,
            rect,
            source,
        } = graphic;
        if *start_ms < 0 || end_ms <= start_ms || *end_ms as f64 > duration_ms {
            bail!("Graphic needs a non-empty interval within the story");
        }
        if rect.width == 0
            || rect.height == 0
            || rect.x.saturating_add(rect.width) > width
            || rect.y.saturating_add(rect.height) > height
        {
            bail!("Graphic rectangle must fit inside the output canvas");
        }
        let (frames, fps) = match source {
            GraphicSource::Image { path } => {
                let image = root.join(path);
                if !image.is_file() {
                    bail!("Graphic image does not exist: {}", image.display());
                }
                (vec![image], 0)
            }
            GraphicSource::Sequence { directory, fps } => {
                if !(1..=MAX_FPS).contains(fps) {
                    bail!("Graphic sequence fps must be in 1..={MAX_FPS}");
                }
                let frames = sequence_frames(&root.join(directory))?;
                let required = ((*end_ms - *start_ms) as u128 * u128::from(*fps)).div_ceil(1000);
                if required > frames.len() as u128 {
                    bail!(
                        "Graphic sequence needs {required} frames for its interval, found {}",
                        frames.len()
                    );
                }
                (frames, *fps)
            }
        };
        Ok(Self {
            start_ms: *start_ms,
            end_ms: *end_ms,
            rect: *rect,
            frames,
            fps,
        })
    }
}

pub(crate) fn sequence_frames(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut numbered = Vec::new();
    for entry in
        fs::read_dir(dir).with_context(|| format!("Read PNG sequence {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let index = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|stem| {
                let suffix = stem
                    .rsplit_once(|c: char| !c.is_ascii_digit())
                    .map_or(stem, |(_, end)| end);
                suffix.parse::<u64>().ok()
            })
            .ok_or_else(|| {
                anyhow!(
                    "Sequence PNG filename must end in a frame number: {}",
                    path.display()
                )
            })?;
        numbered.push((index, path));
    }
    numbered.sort_unstable_by_key(|(index, _)| *index);
    if numbered.is_empty()
        || numbered
            .windows(2)
            .any(|pair| pair[0].0.checked_add(1) != Some(pair[1].0))
    {
        bail!(
            "PNG sequence must have consecutive frame numbers: {}",
            dir.display()
        );
    }
    Ok(numbered.into_iter().map(|(_, path)| path).collect())
}

pub struct Graphics<'a> {
    layers: &'a [GraphicLayer],
    cache: Vec<Option<(usize, RgbaImage, bool)>>,
}

impl<'a> Graphics<'a> {
    pub fn new(layers: &'a [GraphicLayer]) -> Self {
        Self {
            layers,
            cache: vec![None; layers.len()],
        }
    }

    pub fn draw(
        &mut self,
        out: &mut RgbaImage,
        story_ms: f64,
        blend: LayerBlendMode,
    ) -> Result<()> {
        for (layer, cached) in self.layers.iter().zip(&mut self.cache) {
            if story_ms < layer.start_ms as f64 || story_ms >= layer.end_ms as f64 {
                *cached = None;
                continue;
            }
            let index = (((story_ms - layer.start_ms as f64) * f64::from(layer.fps) / 1000.0)
                + 1e-9) as usize;
            let index = index.min(layer.frames.len() - 1);
            if !cached
                .as_ref()
                .is_some_and(|(current, _, _)| *current == index)
            {
                let path = &layer.frames[index];
                let pixels = image::open(path)
                    .with_context(|| format!("Decode graphic {}", path.display()))?
                    .into_rgba8();
                let pixels = resize_graphic(pixels, layer.rect.width, layer.rect.height);
                let opaque = pixels.pixels().all(|p| p[3] == 255);
                *cached = Some((index, pixels, opaque));
            }
            if let Some((_, pixels, opaque)) = cached {
                if *opaque && blend == LayerBlendMode::Over {
                    replace(out, pixels, layer.rect.x.into(), layer.rect.y.into());
                } else if blend == LayerBlendMode::Over {
                    overlay(out, pixels, layer.rect.x.into(), layer.rect.y.into());
                } else {
                    blend_linear_layer(out, pixels, layer.rect.x, layer.rect.y, blend);
                }
            }
        }
        Ok(())
    }
}

/// sRGB transfer functions used only for opt-in linear-light overlay blending.
#[inline]
fn srgb_to_linear(u8_value: u8) -> f32 {
    let v = u8_value as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn blend_linear_layer(
    out: &mut RgbaImage,
    pixels: &RgbaImage,
    left: u32,
    top: u32,
    blend: LayerBlendMode,
) {
    for (y, row) in pixels.rows().enumerate() {
        let oy = top + y as u32;
        if oy >= out.height() {
            break;
        }
        for (x, src) in row.enumerate() {
            let ox = left + x as u32;
            if ox >= out.width() || src[3] == 0 {
                continue;
            }
            let dst = out.get_pixel_mut(ox, oy);
            // Premultiplied linear-light "over": both source and destination alpha
            // weight the blend so hidden colors in a transparent destination cannot
            // leak into an opaque result.
            let sa = src[3] as f32 / 255.0;
            let da = dst[3] as f32 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            for c in 0..3 {
                let db = srgb_to_linear(dst[c]);
                let sb = srgb_to_linear(src[c]);
                let blended = match blend {
                    LayerBlendMode::Over => sb,
                    LayerBlendMode::LinearScreen => 1.0 - (1.0 - db) * (1.0 - sb),
                    LayerBlendMode::LinearMultiply => db * sb,
                };
                // W3C premultiplied compositing: destination RGB contributes only
                // where destination alpha is present, and the blended term is
                // weighted by the overlap of both alphas.
                let premul = sb * sa * (1.0 - da) + db * da * (1.0 - sa) + blended * sa * da;
                dst[c] = if out_a > 1e-6 {
                    linear_to_srgb((premul / out_a).clamp(0.0, 1.0))
                } else {
                    0
                };
            }
            dst[3] = 255;
        }
    }
}

fn resize_graphic(pixels: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if pixels.dimensions() == (width, height) {
        return pixels;
    }
    if pixels.pixels().all(|pixel| pixel[3] == 255) {
        return resize(&pixels, width, height, FilterType::Triangle);
    }

    // Filter premultiplied colors so transparent pixels cannot tint the edge.
    let mut premultiplied = DynamicImage::ImageRgba8(pixels).into_rgba32f();
    for pixel in premultiplied.pixels_mut() {
        let alpha = pixel[3];
        for color in &mut pixel.0[..3] {
            *color *= alpha;
        }
    }
    let mut resized = resize(&premultiplied, width, height, FilterType::Triangle);
    for pixel in resized.pixels_mut() {
        let alpha = pixel[3];
        if alpha > 0.0 {
            for color in &mut pixel.0[..3] {
                *color /= alpha;
            }
        }
    }
    DynamicImage::ImageRgba32F(resized).into_rgba8()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn resizing_transparency_keeps_the_color_of_the_opaque_edge() {
        let mut input = RgbaImage::new(2, 1);
        input.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let scaled = resize_graphic(input, 1, 1);
        assert_eq!(*scaled.get_pixel(0, 0), Rgba([255, 0, 0, 128]));
    }

    fn blend_one(dst: Rgba<u8>, src: Rgba<u8>, blend: LayerBlendMode) -> Rgba<u8> {
        let mut out = RgbaImage::from_pixel(1, 1, dst);
        blend_linear_layer(
            &mut out,
            &RgbaImage::from_pixel(1, 1, src),
            0,
            0,
            blend,
        );
        *out.get_pixel(0, 0)
    }

    #[test]
    fn linear_layer_blend_does_not_leak_hidden_destination_rgb() {
        let hidden_red = Rgba([255, 0, 0, 0]);
        let opaque_black = Rgba([0, 0, 0, 255]);
        for blend in [
            LayerBlendMode::Over,
            LayerBlendMode::LinearScreen,
            LayerBlendMode::LinearMultiply,
        ] {
            assert_eq!(
                blend_one(hidden_red, opaque_black, blend),
                opaque_black,
                "{blend:?} leaked hidden destination RGB"
            );
        }
        // Semi-transparent destination contributes only its weighted alpha.
        let out = blend_one(Rgba([255, 0, 0, 128]), opaque_black, LayerBlendMode::LinearScreen);
        assert_eq!(out[3], 255);
        // With 50% destination alpha, the hidden red contributes half of its linear value.
        assert_eq!(out[0], 188, "unexpected semi-transparent blend: {out:?}");
        // Opaque destination keeps the exact pre-existing blend result.
        assert_eq!(
            blend_one(Rgba([255, 0, 0, 255]), opaque_black, LayerBlendMode::LinearScreen),
            Rgba([255, 0, 0, 255])
        );
    }
}

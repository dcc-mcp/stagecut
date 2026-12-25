//! Story-time RGB 3D LUTs. The .cube convention stores red fastest.
use crate::screenplay::LutCue;
use anyhow::{bail, Context, Result};
use image::RgbaImage;
use rayon::prelude::*;
use std::{collections::HashMap, io::Read, path::Path, sync::Arc};

#[derive(Debug, Clone)]
pub(crate) struct LutTrack(Vec<(LutCue, Arc<Cube>)>);

use super::lut3d::CubeLut3D as Cube;

fn apply(cube: &Cube, image: &mut RgbaImage, mix: f32, cut: u32, divider: bool) {
    let stride = image.width() as usize * 4;
    image.as_mut().par_chunks_exact_mut(stride).for_each(|row| {
        for (x, pixel) in row.chunks_exact_mut(4).take(cut as usize).enumerate() {
            if divider && x + 2 >= cut as usize {
                pixel[..3].fill(255);
                continue;
            }
            let rgb = [pixel[0], pixel[1], pixel[2]].map(|c| c as f32 / 255.);
            let mapped = cube.apply_with_intensity(rgb, mix, None);
            for (channel, value) in pixel[..3].iter_mut().zip(mapped) {
                *channel = (value.clamp(0., 1.) * 255.).round() as u8;
            }
        }
    });
}

impl LutTrack {
    pub fn compile(cues: &[LutCue], root: &Path, duration: f64) -> Result<Self> {
        let mut cache = HashMap::new();
        let mut track = Vec::new();
        let mut last = 0;
        for (index, cue) in cues.iter().enumerate() {
            if cue.start_ms < last
                || cue.end_ms <= cue.start_ms
                || cue.end_ms as f64 > duration
                || !(0.0..=1.0).contains(&cue.mix)
                || cue.wipe_ms < 0
                || cue.wipe_ms > cue.end_ms - cue.start_ms
            {
                bail!("edit.luts[{index}] requires ordered disjoint intervals, mix in 0..=1 and wipe_ms within its span");
            }
            last = cue.end_ms;
            let path = root.join(&cue.path);
            let cube = match cache.entry(path) {
                std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let mut data = String::new();
                    let limit = 16 * 1024 * 1024;
                    std::fs::File::open(entry.key())
                        .with_context(|| format!("Open edit.luts[{index}]"))?
                        .take(limit + 1)
                        .read_to_string(&mut data)?;
                    if data.len() as u64 > limit {
                        bail!("LUT exceeds 16 MiB");
                    }
                    let cube = Cube::parse_str(&data)
                        .with_context(|| format!("Parse edit.luts[{index}]"))?;
                    if cube.input_space != super::lut3d::LutInputSpace::Srgb {
                        bail!(
                            "edit.luts[{index}] requires sRGB input; the LUT track grades display-encoded frames"
                        );
                    }
                    Arc::clone(entry.insert(Arc::new(cube)))
                }
            };
            track.push((cue.clone(), cube));
        }
        Ok(Self(track))
    }

    pub fn apply(&self, image: &mut RgbaImage, ms: f64) {
        let idx = self.0.partition_point(|(cue, _)| cue.end_ms as f64 <= ms);
        let Some((cue, cube)) = self.0.get(idx) else {
            return;
        };
        if ms < cue.start_ms as f64 || cue.mix == 0. {
            return;
        }
        let progress = if cue.wipe_ms == 0 {
            1.
        } else {
            crate::motion::smootherstep(
                ((ms - cue.start_ms as f64) / cue.wipe_ms as f64).clamp(0., 1.),
            )
        };
        let cut = (progress * image.width() as f64).round() as u32;
        apply(cube, image, cue.mix, cut, cut > 2 && cut < image.width());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    const SWAP:&str="TITLE \"RGB to BGR\"\nLUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1";
    #[test]
    fn interpolation_preserves_alpha_and_ungraded_side() {
        let cube = Cube::parse_str(&SWAP.replace("RGB to BGR", "Look #2")).unwrap();
        assert_eq!(cube.title, "Look #2");
        let mut img = RgbaImage::from_pixel(9, 2, Rgba([20, 100, 220, 70]));
        apply(&cube, &mut img, 0.5, 5, true);
        assert_eq!(img[(1, 0)].0, [120, 100, 120, 70]);
        assert_eq!(img[(4, 1)].0, [255, 255, 255, 70]);
        assert_eq!(img[(5, 0)].0, [20, 100, 220, 70]);
        apply(&cube, &mut img, 1., 9, false);
        assert_eq!(img[(8, 1)].0, [220, 100, 20, 70]);
    }
    #[test]
    fn rejects_invalid_tables() {
        for raw in [
            "",
            "LUT_3D_SIZE 66",
            "LUT_3D_SIZE 2\n0 0 0",
            "LUT_1D_SIZE 3",
        ] {
            assert!(Cube::parse_str(raw).is_err());
        }
        assert!(Cube::parse_str(&format!("{SWAP}\nDOMAIN_MIN 1 0 0")).is_err());
        assert!(Cube::parse_str(&SWAP.replace("1 1 1", "NaN 0 0")).is_err());
    }
}

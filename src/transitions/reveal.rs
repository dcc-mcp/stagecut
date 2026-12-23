use crate::screenplay::TransitionKind;
use rayon::prelude::*;

pub(super) fn draw(
    dst: &mut [u8],
    from: &[u8],
    to: &[u8],
    width: usize,
    height: usize,
    kind: TransitionKind,
    progress: f32,
    feather: f32,
) {
    let stride = width * 4;
    let feather = feather.clamp(0.0, 0.25);
    let edge = progress * (1.0 + feather);
    dst.par_chunks_mut(stride)
        .enumerate()
        .for_each(|(row, line)| {
            let y = (row as f32 + 0.5) / height as f32;
            for (col, pixel) in line.chunks_exact_mut(4).enumerate() {
                let x = (col as f32 + 0.5) / width as f32;
                let distance = match kind {
                    TransitionKind::WipeRight => x,
                    TransitionKind::WipeLeft => 1.0 - x,
                    TransitionKind::WipeDown => y,
                    TransitionKind::WipeUp => 1.0 - y,
                    TransitionKind::DiagonalWipe => (x + y) * 0.5,
                    TransitionKind::BarnDoors => (2.0 * x - 1.0).abs(),
                    TransitionKind::Blinds => (x * 12.0).fract(),
                    TransitionKind::IrisOpen | TransitionKind::IrisClose => {
                        let dx = (2.0 * x - 1.0) * width as f32;
                        let dy = (2.0 * y - 1.0) * height as f32;
                        let radius =
                            ((dx * dx + dy * dy) / (width * width + height * height) as f32).sqrt();
                        if kind == TransitionKind::IrisOpen {
                            radius
                        } else {
                            1.0 - radius
                        }
                    }
                    _ => unreachable!("only spatial reveals use a distance mask"),
                };
                let i = row * stride + col * 4;
                if feather <= 1e-6 {
                    if distance < edge {
                        pixel.copy_from_slice(&to[i..i + 4]);
                    } else {
                        pixel.copy_from_slice(&from[i..i + 4]);
                    }
                } else if distance >= edge {
                    pixel.copy_from_slice(&from[i..i + 4]);
                } else if distance <= edge - feather {
                    pixel.copy_from_slice(&to[i..i + 4]);
                } else {
                    let mix = (edge - distance) / feather;
                    pixel[0] = (from[i] as f32 * (1.0 - mix) + to[i] as f32 * mix).round() as u8;
                    pixel[1] =
                        (from[i + 1] as f32 * (1.0 - mix) + to[i + 1] as f32 * mix).round() as u8;
                    pixel[2] =
                        (from[i + 2] as f32 * (1.0 - mix) + to[i + 2] as f32 * mix).round() as u8;
                    pixel[3] = 255;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::super::blend_transition;
    use super::TransitionKind::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn reveal_direction_and_endpoints() {
        let black = RgbaImage::from_pixel(101, 51, Rgba([0, 0, 0, 255]));
        let white = RgbaImage::from_pixel(101, 51, Rgba([255; 4]));
        for kind in [
            WipeLeft,
            WipeRight,
            WipeUp,
            WipeDown,
            DiagonalWipe,
            IrisOpen,
            IrisClose,
            BarnDoors,
            Blinds,
            DipToWhite,
        ] {
            assert_eq!(blend_transition(&black, &white, kind, 0.), black);
            assert_eq!(blend_transition(&black, &white, kind, 1.), white);
            let mid = blend_transition(&black, &white, kind, 0.5);
            assert!(mid.pixels().all(|p| p[3] == 255));
            if kind != DipToWhite {
                assert!(mid.pixels().any(|p| p[0] == 0));
                assert!(mid.pixels().any(|p| p[0] == 255));
            }
        }
        let mid = blend_transition(&black, &white, WipeRight, 0.5);
        assert_eq!(mid[(0, 25)][0], 255);
        assert_eq!(mid[(100, 25)][0], 0);
        assert_eq!(blend_transition(&black, &black, DipToWhite, 0.5), white);
    }
}

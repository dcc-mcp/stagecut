//! Defocus only a padded patch. The privacy core is replaced before filtering.
use super::soft_blur;
use crate::screenplay::Rect;
use image::{imageops, Rgba, RgbaImage};

pub(crate) fn frost(img: &mut RgbaImage, rect: Rect) {
    let bounds = [0, 0, img.width(), img.height()];
    frost_inside(img, rect, bounds);
}

pub(crate) fn frost_inside(img: &mut RgbaImage, rect: Rect, bounds: [u32; 4]) {
    let (w, h) = img.dimensions();
    let [left_limit, top_limit, right_limit, bottom_limit] = bounds;
    let x0 = (rect.x.floor() as u32).min(w);
    let y0 = (rect.y.floor() as u32).min(h);
    let x1 = ((rect.x + rect.width).ceil() as u32).min(w);
    let y1 = ((rect.y + rect.height).ceil() as u32).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let scale = (w.min(h) as f32 / 720.).clamp(0.5, 4.);
    let feather = (12. * scale).round() as u32;
    let pad = feather * 3;
    let left = x0.saturating_sub(pad);
    let top = y0.saturating_sub(pad);
    let right = x1.saturating_add(pad).min(w);
    let bottom = y1.saturating_add(pad).min(h);
    let mut patch = imageops::crop_imm(img, left, top, right - left, bottom - top).to_image();
    // A neutral replacement hides both text and its original colour. Keep
    // a broad tonal variation so long horizontal masks have no visible seam.
    for y in y0..y1 {
        let v = (y - y0) as f32 / (y1 - y0) as f32;
        for x in x0..x1 {
            let u = (x - x0) as f32 / (x1 - x0) as f32;
            let gray = (58. + 15. * v + 24. * u * (1. - u)) as u8;
            patch[(x - left, y - top)] = Rgba([gray, gray, gray, 255]);
        }
    }
    let blurred = soft_blur(&patch, 7. * scale);
    for y in y0.saturating_sub(feather).max(top_limit)
        ..y1.saturating_add(feather).min(h).min(bottom_limit)
    {
        let dy = y.abs_diff(y.clamp(y0, y1 - 1)) as f32;
        for x in x0.saturating_sub(feather).max(left_limit)
            ..x1.saturating_add(feather).min(w).min(right_limit)
        {
            let dx = x.abs_diff(x.clamp(x0, x1 - 1)) as f32;
            let t = ((dx * dx + dy * dy).sqrt() / feather as f32).min(1.);
            let mix = 1. - t * t * (3. - 2. * t);
            if mix <= 0. {
                continue;
            }
            let [r, g, b, _] = blurred[(x - left, y - top)].0;
            let gray = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) * 0.68;
            let pixel = &mut img[(x, y)];
            for c in 0..3 {
                pixel[c] =
                    (pixel[c] as f32 * (1. - mix) + (gray + [0., 2., 5.][c]) * mix).round() as u8;
            }
            if t == 0. {
                pixel[3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{apply_masks, Mask};
    use crate::screenplay::RedactionStyle;
    #[test]
    fn no_private_pixels_escape_through_a_neighbouring_halo() {
        let mask = |x| Mask {
            rect: Rect {
                x,
                y: 7.1,
                width: 21.2,
                height: 20.3,
            },
            style: RedactionStyle::Frosted,
            strength: None,
        };
        let mut a = RgbaImage::from_pixel(80, 42, Rgba([205, 220, 244, 255]));
        let mut b = a.clone();
        for y in 7..28 {
            for x in 8..52 {
                b[(x, y)] = Rgba([0, 255, 15, 0]);
            }
        }
        for img in [&mut a, &mut b] {
            apply_masks(img, [mask(8.5), mask(30.6)].into_iter());
        }
        assert_eq!(a, b);
        assert_eq!(a[(79, 12)], Rgba([205, 220, 244, 255]));
        assert_eq!(a[(8, 7)][3], 255);
        assert!(a[(7, 15)][0] < a[(4, 15)][0]);
        assert!(a[(18, 18)][0].abs_diff(a[(18, 18)][2]) <= 6);
    }
    #[test]
    fn feather_respects_content_bounds() {
        let mut img = RgbaImage::from_pixel(100, 80, Rgba([220, 220, 220, 255]));
        let before = img.clone();
        frost_inside(
            &mut img,
            Rect {
                x: 15.,
                y: 15.,
                width: 25.,
                height: 30.,
            },
            [15, 15, 90, 70],
        );
        assert_eq!(img[(14, 26)], before[(14, 26)]);
        assert_eq!(img[(26, 14)], before[(26, 14)]);
        assert_ne!(img[(15, 15)], before[(15, 15)]);
        assert_ne!(img[(40, 22)], before[(40, 22)]);
    }
}

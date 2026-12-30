//! Composite only observed client pixels. Padding must never come from a
//! previous frame, the desktop, or another window.
use image::{imageops, Rgba, RgbaImage};

pub(super) fn fit_window(image: RgbaImage, canvas: (u32, u32)) -> RgbaImage {
    if image.dimensions() == canvas {
        return image;
    }
    let (w, h) = canvas;
    let (iw, ih) = image.dimensions();
    let image = if iw > w || ih > h {
        let scale = (w as f64 / iw as f64).min(h as f64 / ih as f64);
        let scaled = |n| ((n as f64 * scale).round() as u32).max(1);
        imageops::resize(&image, scaled(iw), scaled(ih), imageops::FilterType::Triangle)
    } else {
        image
    };
    let mut out = RgbaImage::from_pixel(w, h, Rgba([16, 24, 40, 255]));
    let x = (w - image.width()) / 2;
    let y = (h - image.height()) / 2;
    imageops::replace(&mut out, &image, x.into(), y.into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_display_and_pointer_recordings_before_opening_a_source() {
        use crate::record::{run_resizable_window_record, RecordRequest};
        let mut request = RecordRequest {
            list: false,
            request_permission: false,
            screen: Some("0".into()),
            window: None,
            system_audio: false,
            show_keys: false,
            show_pointer: false,
            output: None,
            fps: None,
            duration_ms: None,
            cursor: None,
            status_file: None,
        };
        assert!(run_resizable_window_record(&request).is_err());
        request.screen = None;
        request.window = Some("1".into());
        request.show_pointer = true;
        assert!(run_resizable_window_record(&request).is_err());
    }

    #[test]
    fn shrinking_centers_the_original_pixels_on_fresh_opaque_padding() {
        let client = RgbaImage::from_pixel(3, 2, Rgba([121, 12, 99, 255]));
        assert_eq!(fit_window(client.clone(), (3, 2)), client);
        let image = fit_window(client.clone(), (8, 6));
        for (x, y, p) in image.enumerate_pixels() {
            if (2..5).contains(&x) && (2..4).contains(&y) {
                assert_eq!(p, client.get_pixel(x - 2, y - 2));
            } else {
                assert_eq!(p.0, [16, 24, 40, 255]);
            }
        }
    }

    #[test]
    fn larger_and_thin_clients_fit_without_stretch_or_empty_dimensions() {
        for (w, h, area) in [(16, 4, 16), (4, 16, 16), (100, 1, 8), (16, 16, 64)] {
            let image = fit_window(RgbaImage::from_pixel(w, h, Rgba([255; 4])), (8, 8));
            assert_eq!(image.dimensions(), (8, 8));
            assert_eq!(image.pixels().filter(|p| p.0 == [255; 4]).count(), area);
        }
    }
}

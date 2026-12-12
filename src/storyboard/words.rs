use crate::screenplay::Rect;
use anyhow::{bail, ensure, Result};
use image::RgbaImage;

pub(super) fn find(
    frame: &RgbaImage,
    text: &str,
    occurrence: usize,
    region: Option<Rect>,
) -> Result<Rect> {
    let normalize = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let wanted = normalize(text);
    ensure!(
        !wanted.is_empty() && occurrence > 0,
        "provide a keyword and a positive occurrence"
    );
    if let Some(area) = region {
        crate::model::validate_rect(area, frame.width(), frame.height())?;
        let x = area.x.floor() as u32;
        let y = area.y.floor() as u32;
        let w = (area.x + area.width).ceil() as u32 - x;
        let h = (area.y + area.height).ceil() as u32 - y;
        ensure!(w > 0 && h > 0, "empty OCR region");
        let mut crop = image::imageops::crop_imm(frame, x, y, w, h).to_image();
        // Browser Find often paints black glyphs on orange or yellow. Retry
        // with the selection tint neutralized, without touching output pixels.
        for contrast in [false, true] {
            if contrast {
                for p in crop.pixels_mut() {
                    let v = if p[0].max(p[1]).max(p[2]) > 135 {
                        255
                    } else {
                        0
                    };
                    *p = image::Rgba([v, v, v, 255]);
                }
            }
            if let Some(r) = matching_word(recognize(&crop)?, &wanted, occurrence, &normalize) {
                return Ok(Rect {
                    x: r.x + x as f64,
                    y: r.y + y as f64,
                    ..r
                });
            }
        }
    } else if let Some(r) = matching_word(recognize(frame)?, &wanted, occurrence, &normalize) {
        return Ok(r);
    }
    bail!("keyword occurrence not found. Inspect the source frame or specify a target rect")
}

fn matching_word(
    lines: Lines,
    wanted: &str,
    occurrence: usize,
    normalize: &impl Fn(&str) -> String,
) -> Option<Rect> {
    let mut seen = 0;
    for line in lines {
        for i in 0..line.len() {
            let mut s = String::new();
            let mut r = line[i].1;
            for (word, b) in &line[i..] {
                let part = normalize(word);
                if part.is_empty() && s.is_empty() {
                    break;
                }
                s.push_str(&part);
                if !wanted.starts_with(&s) {
                    break;
                }
                let right = (r.x + r.width).max(b.x + b.width);
                let bottom = (r.y + r.height).max(b.y + b.height);
                r.x = r.x.min(b.x);
                r.y = r.y.min(b.y);
                r.width = right - r.x;
                r.height = bottom - r.y;
                if s == wanted {
                    seen += 1;
                    if seen == occurrence {
                        return Some(r);
                    }
                    break;
                }
            }
        }
    }
    None
}

type Lines = Vec<Vec<(String, Rect)>>;

#[cfg(windows)]
fn recognize(frame: &RgbaImage) -> Result<Lines> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(image::imageops::grayscale(frame).as_raw())?;
    let buf = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buf,
        BitmapPixelFormat::Gray8,
        frame.width() as i32,
        frame.height() as i32,
    )?;
    let result = engine.RecognizeAsync(&bitmap)?.get()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            words.push((
                word.Text()?.to_string(),
                Rect {
                    x: r.X.into(),
                    y: r.Y.into(),
                    width: r.Width.into(),
                    height: r.Height.into(),
                },
            ))
        }
        lines.push(words);
    }
    Ok(lines)
}

#[cfg(not(windows))]
fn recognize(_: &RgbaImage) -> Result<Lines> {
    bail!("keyword recognition requires Windows OCR. Use box, arrow or rect on this platform")
}

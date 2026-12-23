//! Scene/clip transitions, fades, smart vlog reframing, Ken Burns motion, and Before/After split-compare.

mod reveal;

use image::{imageops, Rgba, RgbaImage};
use rayon::prelude::*;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::compositor::rounded_rect_path;
use crate::effects::soft_blur;
use crate::fonts::FontChain;
use crate::motion::smootherstep;
use crate::screenplay::{CompareMode, FitMode, KenBurnsSpec, TransitionKind};

/// Apply global fade-from-black or fade-to-black multiplier to an RGB frame.
pub(crate) fn apply_fade(img: &mut RgbaImage, alpha: f64) {
    let a = alpha.clamp(0.0, 1.0) as f32;
    if a >= 0.999 {
        return;
    }
    let w = img.width() as usize;
    let stride = w * 4;
    img.as_mut()
        .par_chunks_exact_mut(stride)
        .for_each(|row| {
            for px in row.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * a).round() as u8;
                px[1] = (px[1] as f32 * a).round() as u8;
                px[2] = (px[2] as f32 * a).round() as u8;
            }
        });
}

/// Optional per-transition polish applied by the renderer. Both fields are opt-in
/// with defaults that preserve the existing look.
#[derive(Debug, Clone, Copy, Default)]
pub struct TransitionOptions {
    pub softness: Option<f32>,
    pub motion_blur: Option<f32>,
    /// Opt in to cubic in/out easing for `ZoomThrough` instead of the original smootherstep curve.
    pub cubic_zoom_easing: bool,
}

/// Blend between two identically-sized output frames using `kind` at normalized `t` in `[0, 1]`.
pub fn blend_transition(
    from: &RgbaImage,
    to: &RgbaImage,
    kind: TransitionKind,
    t: f64,
) -> RgbaImage {
    blend_transition_with_options(from, to, kind, t, TransitionOptions::default())
}

/// Blend with optional soft-edge width and motion-blur strength.
pub fn blend_transition_with_options(
    from: &RgbaImage,
    to: &RgbaImage,
    kind: TransitionKind,
    t: f64,
    opts: TransitionOptions,
) -> RgbaImage {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return from.clone();
    }
    if t >= 1.0 {
        return to.clone();
    }
    let (w, h) = from.dimensions();
    if to.dimensions() != (w, h) {
        return to.clone();
    }
    let e = smootherstep(t);
    let sw = w as usize;
    let sh = h as usize;
    let stride = sw * 4;
    let from_raw = from.as_raw();
    let to_raw = to.as_raw();
    let mut dst = vec![0u8; stride * sh];

    match kind {
        TransitionKind::DipToWhite => {
            let base = if e < 0.5 { from_raw } else { to_raw };
            let weight = ((2.0 * e - 1.0).abs() * 256.0).round() as u32;
            dst.par_iter_mut().zip(base).for_each(|(d, s)| {
                *d = (255 - (((255 - *s as u32) * weight + 128) >> 8)) as u8;
            });
        }
        TransitionKind::Crossfade => {
            let ea = e as f32;
            let inv = 1.0 - ea;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    for i in 0..stride {
                        if i % 4 == 3 {
                            row[i] = 255;
                        } else {
                            row[i] = (from_raw[base + i] as f32 * inv
                                + to_raw[base + i] as f32 * ea)
                                .round() as u8;
                        }
                    }
                });
        }
        TransitionKind::DipToBlack => {
            if t < 0.5 {
                let gain = (1.0 - smootherstep(t * 2.0)) as f32;
                dst.par_chunks_exact_mut(stride)
                    .enumerate()
                    .for_each(|(y, row)| {
                        let base = y * stride;
                        for x in 0..sw {
                            let o = x * 4;
                            row[o] = (from_raw[base + o] as f32 * gain).round() as u8;
                            row[o + 1] = (from_raw[base + o + 1] as f32 * gain).round() as u8;
                            row[o + 2] = (from_raw[base + o + 2] as f32 * gain).round() as u8;
                            row[o + 3] = 255;
                        }
                    });
            } else {
                let gain = smootherstep((t - 0.5) * 2.0) as f32;
                dst.par_chunks_exact_mut(stride)
                    .enumerate()
                    .for_each(|(y, row)| {
                        let base = y * stride;
                        for x in 0..sw {
                            let o = x * 4;
                            row[o] = (to_raw[base + o] as f32 * gain).round() as u8;
                            row[o + 1] = (to_raw[base + o + 1] as f32 * gain).round() as u8;
                            row[o + 2] = (to_raw[base + o + 2] as f32 * gain).round() as u8;
                            row[o + 3] = 255;
                        }
                    });
            }
        }
        TransitionKind::SlideLeft | TransitionKind::SlideRight => {
            let dir = if matches!(kind, TransitionKind::SlideLeft) {
                1_i32
            } else {
                -1_i32
            };
            let shift = (e * w as f64).round() as i32 * dir;
            let blur = opts.motion_blur.unwrap_or(0.0).clamp(0.0, 1.0) as f64;
            let blur_span = (blur * (1.0 - (2.0 * t - 1.0).abs()) * 0.03 * w as f64).round() as i32;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    for x in 0..sw as i32 {
                        let out_o = x as usize * 4;
                        if blur_span == 0 {
                            let from_x = x + shift;
                            let (src, in_o) = if from_x >= 0 && from_x < sw as i32 {
                                (from_raw, base + from_x as usize * 4)
                            } else {
                                let to_x =
                                    (from_x - dir * sw as i32).clamp(0, sw as i32 - 1) as usize;
                                (to_raw, base + to_x * 4)
                            };
                            row[out_o..out_o + 3].copy_from_slice(&src[in_o..in_o + 3]);
                            row[out_o + 3] = 255;
                            continue;
                        }
                        let mut acc = [0u32; 3];
                        let cnt = 3u32;
                        for dx in [-blur_span, 0, blur_span] {
                            let from_x = x + shift + dx;
                            let (src, in_o) = if from_x >= 0 && from_x < sw as i32 {
                                (from_raw, base + from_x as usize * 4)
                            } else {
                                let to_x =
                                    (from_x - dir * sw as i32).clamp(0, sw as i32 - 1) as usize;
                                (to_raw, base + to_x * 4)
                            };
                            acc[0] += src[in_o] as u32;
                            acc[1] += src[in_o + 1] as u32;
                            acc[2] += src[in_o + 2] as u32;
                        }
                        row[out_o] = (acc[0] / cnt) as u8;
                        row[out_o + 1] = (acc[1] / cnt) as u8;
                        row[out_o + 2] = (acc[2] / cnt) as u8;
                        row[out_o + 3] = 255;
                    }
                });
        }
        TransitionKind::SlideUp | TransitionKind::SlideDown => {
            let dir = if matches!(kind, TransitionKind::SlideUp) {
                1_i32
            } else {
                -1_i32
            };
            let shift = (e * h as f64).round() as i32 * dir;
            let blur = opts.motion_blur.unwrap_or(0.0).clamp(0.0, 1.0) as f64;
            let blur_span = (blur * (1.0 - (2.0 * t - 1.0).abs()) * 0.03 * h as f64).round() as i32;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    for x in 0..sw {
                        if blur_span == 0 {
                            let from_y = y as i32 + shift;
                            let (src, off) = if from_y >= 0 && from_y < sh as i32 {
                                (from_raw, from_y as usize * stride)
                            } else {
                                (
                                    to_raw,
                                    (from_y - dir * sh as i32).clamp(0, sh as i32 - 1) as usize
                                        * stride,
                                )
                            };
                            let o = off + x * 4;
                            row[x * 4..x * 4 + 3].copy_from_slice(&src[o..o + 3]);
                            row[x * 4 + 3] = 255;
                            continue;
                        }
                        let mut acc = [0u32; 3];
                        let cnt = 3u32;
                        for dy in [-blur_span, 0, blur_span] {
                            let from_y = y as i32 + shift + dy;
                            let (src, off) = if from_y >= 0 && from_y < sh as i32 {
                                (from_raw, from_y as usize * stride)
                            } else {
                                (
                                    to_raw,
                                    (from_y - dir * sh as i32).clamp(0, sh as i32 - 1) as usize
                                        * stride,
                                )
                            };
                            let o = off + x * 4;
                            acc[0] += src[o] as u32;
                            acc[1] += src[o + 1] as u32;
                            acc[2] += src[o + 2] as u32;
                        }
                        let o = x * 4;
                        row[o] = (acc[0] / cnt) as u8;
                        row[o + 1] = (acc[1] / cnt) as u8;
                        row[o + 2] = (acc[2] / cnt) as u8;
                        row[o + 3] = 255;
                    }
                });
        }
        TransitionKind::WhipPan => {
            // Fast horizontal slide combined with bell-shaped horizontal directional blur
            let shift = (e * w as f64).round() as i32;
            let blur = opts.motion_blur.unwrap_or(1.0).clamp(0.0, 1.0) as f64;
            let blur_span =
                ((1.0 - (2.0 * t - 1.0).abs()) * (w as f64 * 0.035 * blur)).round() as i32;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    for x in 0..sw as i32 {
                        let mut acc = [0u32; 3];
                        let mut cnt = 0u32;
                        for dx in [-blur_span, -blur_span / 2, 0, blur_span / 2, blur_span] {
                            let sx = x + shift + dx;
                            if sx >= 0 && sx < sw as i32 {
                                let off = base + sx as usize * 4;
                                acc[0] += from_raw[off] as u32;
                                acc[1] += from_raw[off + 1] as u32;
                                acc[2] += from_raw[off + 2] as u32;
                            } else {
                                let tx = (sx - sw as i32).clamp(0, sw as i32 - 1) as usize;
                                let off = base + tx * 4;
                                acc[0] += to_raw[off] as u32;
                                acc[1] += to_raw[off + 1] as u32;
                                acc[2] += to_raw[off + 2] as u32;
                            }
                            cnt += 1;
                        }
                        let o = x as usize * 4;
                        row[o] = (acc[0] / cnt) as u8;
                        row[o + 1] = (acc[1] / cnt) as u8;
                        row[o + 2] = (acc[2] / cnt) as u8;
                        row[o + 3] = 255;
                    }
                });
        }
        TransitionKind::WipeLeft | TransitionKind::WipeRight
        | TransitionKind::WipeUp | TransitionKind::WipeDown
        | TransitionKind::DiagonalWipe | TransitionKind::BarnDoors
        | TransitionKind::IrisOpen | TransitionKind::IrisClose | TransitionKind::Blinds => {
            reveal::draw(
                &mut dst, from_raw, to_raw, sw, sh, kind, e as f32,
                opts.softness.unwrap_or(0.012).clamp(0.0, 0.25),
            );
        }
        TransitionKind::ZoomThrough => {
            // Preserve smootherstep by default; opt in to cubic in/out easing.
            let ez = if opts.cubic_zoom_easing {
                crate::motion::cubic_bezier_ease_in_out(t)
            } else {
                e
            };
            let zoom_a = 1.0 + 0.35 * ez;
            let zoom_b = 1.18 - 0.18 * ez;
            let mix = e as f32;
            let inv = 1.0 - mix;
            let hw = w as f64 * 0.5;
            let hh = h as f64 * 0.5;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let dy = y as f64 - hh;
                    let sy_a = (hh + dy / zoom_a).round().clamp(0.0, (sh - 1) as f64) as usize;
                    let sy_b = (hh + dy / zoom_b).round().clamp(0.0, (sh - 1) as f64) as usize;
                    let base_a = sy_a * stride;
                    let base_b = sy_b * stride;
                    for x in 0..sw {
                        let dx = x as f64 - hw;
                        let sx_a = (hw + dx / zoom_a).round().clamp(0.0, (sw - 1) as f64) as usize;
                        let sx_b = (hw + dx / zoom_b).round().clamp(0.0, (sw - 1) as f64) as usize;
                        let oa = base_a + sx_a * 4;
                        let ob = base_b + sx_b * 4;
                        let o = x * 4;
                        row[o] = (from_raw[oa] as f32 * inv + to_raw[ob] as f32 * mix).round() as u8;
                        row[o + 1] =
                            (from_raw[oa + 1] as f32 * inv + to_raw[ob + 1] as f32 * mix).round()
                                as u8;
                        row[o + 2] =
                            (from_raw[oa + 2] as f32 * inv + to_raw[ob + 2] as f32 * mix).round()
                                as u8;
                        row[o + 3] = 255;
                    }
                });
        }
        TransitionKind::FilmBurnLeak => {
            let p = t as f32;
            let ea = e as f32;
            let inv = 1.0 - ea;
            let peak = (std::f32::consts::PI * p).sin().powf(1.5);
            let wf = w.max(1) as f32;
            let hf = h.max(1) as f32;
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    let v = y as f32 / hf;
                    for x in 0..sw {
                        let o = x * 4;
                        let u = x as f32 / wf;
                        let blob = (1.0
                            - ((u - (0.25 + 0.5 * p)).powi(2) * 1.6
                                + (v - 0.45).powi(2) * 1.2))
                            .clamp(0.0, 1.0)
                            * peak;
                        let burn = peak * 0.42 + blob * 0.62;
                        let ar = from_raw[base + o] as f32 / 255.0;
                        let ag = from_raw[base + o + 1] as f32 / 255.0;
                        let ab = from_raw[base + o + 2] as f32 / 255.0;
                        let br = to_raw[base + o] as f32 / 255.0;
                        let bg = to_raw[base + o + 1] as f32 / 255.0;
                        let bb = to_raw[base + o + 2] as f32 / 255.0;
                        row[o] = ((ar * inv + br * ea + burn * 1.00).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                        row[o + 1] = ((ag * inv + bg * ea + burn * 0.54).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                        row[o + 2] = ((ab * inv + bb * ea + burn * 0.16).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                        row[o + 3] = 255;
                    }
                });
        }
        TransitionKind::RgbGlitch => {
            let p = t as f32;
            let peak = (1.0 - (p - 0.5).abs() * 2.0).clamp(0.0, 1.0);
            let ca_px = (peak * (w as f32 * 0.016).clamp(6.0, 22.0)).round() as i32;
            let flash = peak.powf(3.0) * 0.34;
            let src_raw = if p < 0.5 { from_raw } else { to_raw };
            let seed = (t * 1000.0).round() as u32;
            let band_h = (sh / 22).max(8);
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    let band = (y / band_h) as u32;
                    let mut n = band
                        .wrapping_mul(374_761_393)
                        ^ 17_u32.wrapping_mul(668_265_263)
                        ^ seed.wrapping_mul(2_147_483_647);
                    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
                    n ^= n >> 16;
                    let noise = ((n & 0xFFFF) as f32 / 32767.5) - 1.0;
                    let slice_shift =
                        (noise * peak * (w as f32 * 0.045).clamp(12.0, 64.0)).round() as i32;
                    for x in 0..sw as i32 {
                        let o = x as usize * 4;
                        let rx = (x + slice_shift + ca_px).clamp(0, sw as i32 - 1) as usize;
                        let gx = (x + slice_shift).clamp(0, sw as i32 - 1) as usize;
                        let bx = (x + slice_shift - ca_px).clamp(0, sw as i32 - 1) as usize;
                        let r = src_raw[base + rx * 4] as f32 / 255.0;
                        let g = src_raw[base + gx * 4 + 1] as f32 / 255.0;
                        let b = src_raw[base + bx * 4 + 2] as f32 / 255.0;
                        row[o] = ((r + flash * 1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
                        row[o + 1] = ((g + flash * 0.32).clamp(0.0, 1.0) * 255.0).round() as u8;
                        row[o + 2] = ((b + flash * 0.38).clamp(0.0, 1.0) * 255.0).round() as u8;
                        row[o + 3] = 255;
                    }
                });
        }
        TransitionKind::DiagonalSlash => {
            let ea = e as f32;
            let slope = 0.34_f32;
            let wf = w.max(1) as f32;
            let hf = h.max(1) as f32;
            let beam_half = (wf * 0.005).clamp(3.0, 8.0);
            let feather = opts
                .softness
                .map_or(0.0, |s| (s.clamp(0.0, 0.25) * wf).max(1.0));
            dst.par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    let line_x = (ea * (1.0 + slope) - slope * (y as f32 / hf)) * wf;
                    for x in 0..sw {
                        let o = x * 4;
                        let dist = x as f32 - line_x;
                        if dist.abs() < beam_half {
                            let core = (1.0 - dist.abs() / beam_half).clamp(0.0, 1.0);
                            row[o] = ((1.0 * core + 0.95 * (1.0 - core)) * 255.0).round() as u8;
                            row[o + 1] = ((0.88 * core + 0.27 * (1.0 - core)) * 255.0).round() as u8;
                            row[o + 2] = ((0.90 * core + 0.33 * (1.0 - core)) * 255.0).round() as u8;
                            row[o + 3] = 255;
                        } else if dist < -feather {
                            row[o..o + 4].copy_from_slice(&to_raw[base + o..base + o + 4]);
                        } else if dist >= feather {
                            row[o..o + 4].copy_from_slice(&from_raw[base + o..base + o + 4]);
                        } else {
                            let mix = ((-dist + feather) / (2.0 * feather)).clamp(0.0, 1.0);
                            for c in 0..3 {
                                row[o + c] = (to_raw[base + o + c] as f32 * mix
                                    + from_raw[base + o + c] as f32 * (1.0 - mix))
                                    .round() as u8;
                            }
                            row[o + 3] = 255;
                        }
                    }
                });
        }
    }

    RgbaImage::from_raw(w, h, dst).expect("transition output buffer matches dimensions")
}

/// Reframe an arbitrary-aspect video frame or photo onto `(out_w, out_h)` using `FitMode`
/// and optional `KenBurnsSpec` motion at normalized progress `p` in `[0, 1]`.
pub(crate) fn reframe_to_canvas(
    src: &RgbaImage,
    out_w: u32,
    out_h: u32,
    fit_mode: FitMode,
    ken_burns: Option<&KenBurnsSpec>,
    progress: f64,
) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 || out_w == 0 || out_h == 0 {
        return RgbaImage::from_pixel(out_w.max(1), out_h.max(1), Rgba([0, 0, 0, 255]));
    }

    let p = smootherstep(progress.clamp(0.0, 1.0));
    let (zoom, cx_norm, cy_norm) = match ken_burns {
        None => (1.0, 0.5, 0.5),
        Some(KenBurnsSpec::ZoomIn) => (1.0 + 0.14 * p, 0.5, 0.5),
        Some(KenBurnsSpec::ZoomOut) => (1.14 - 0.14 * p, 0.5, 0.5),
        Some(KenBurnsSpec::PanLeft) => (1.14, 0.56 - 0.12 * p, 0.5),
        Some(KenBurnsSpec::PanRight) => (1.14, 0.44 + 0.12 * p, 0.5),
        Some(KenBurnsSpec::Custom {
            start_zoom,
            end_zoom,
            start_center,
            end_center,
        }) => (
            start_zoom + (end_zoom - start_zoom) * p,
            start_center[0] + (end_center[0] - start_center[0]) * p,
            start_center[1] + (end_center[1] - start_center[1]) * p,
        ),
    };

    match fit_mode {
        FitMode::Cover => {
            sample_cover_crop(src, out_w, out_h, zoom.max(1.0), cx_norm, cy_norm)
        }
        FitMode::Contain => {
            let fg = sample_contain_with_zoom(src, out_w, out_h, zoom.max(1.0), cx_norm, cy_norm);
            if fg.dimensions() == (out_w, out_h) { return fg; }
            let mut canvas = RgbaImage::from_pixel(out_w, out_h, Rgba([10, 12, 16, 255]));
            let ox = (out_w - fg.width()) / 2;
            let oy = (out_h - fg.height()) / 2;
            imageops::replace(&mut canvas, &fg, ox.into(), oy.into());
            canvas
        }
        FitMode::BlurFill => {
            // Signature Douyin/TikTok/Shorts full-bleed blurred background + sharp centered subject
            let small_w = (out_w / 6).max(32);
            let small_h = (out_h / 6).max(32);
            let bg_small = sample_cover_crop(src, small_w, small_h, 1.04, 0.5, 0.5);
            let blurred = soft_blur(&bg_small, 7.0);
            let mut canvas = imageops::resize(&blurred, out_w, out_h, imageops::FilterType::Triangle);
            // Slightly dim background so foreground subject pops
            for px in canvas.pixels_mut() {
                px.0[0] = (px.0[0] as f32 * 0.72) as u8;
                px.0[1] = (px.0[1] as f32 * 0.72) as u8;
                px.0[2] = (px.0[2] as f32 * 0.72) as u8;
            }
            let fg = sample_contain_with_zoom(src, out_w, out_h, zoom.max(1.0), cx_norm, cy_norm);
            let ox = (out_w - fg.width()) / 2;
            let oy = (out_h - fg.height()) / 2;
            imageops::replace(&mut canvas, &fg, ox.into(), oy.into());
            canvas
        }
    }
}

fn sample_cover_crop(
    src: &RgbaImage,
    out_w: u32,
    out_h: u32,
    zoom: f64,
    cx_norm: f64,
    cy_norm: f64,
) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    let src_ratio = sw as f64 / sh as f64;
    let dst_ratio = out_w as f64 / out_h as f64;
    let (base_cw, base_ch) = if src_ratio > dst_ratio {
        (sh as f64 * dst_ratio, sh as f64)
    } else {
        (sw as f64, sw as f64 / dst_ratio)
    };
    let cw = (base_cw / zoom).clamp(1.0, sw as f64);
    let ch = (base_ch / zoom).clamp(1.0, sh as f64);
    let cx = cx_norm.clamp(0.0, 1.0) * sw as f64;
    let cy = cy_norm.clamp(0.0, 1.0) * sh as f64;
    let x0 = (cx - cw * 0.5).clamp(0.0, sw as f64 - cw);
    let y0 = (cy - ch * 0.5).clamp(0.0, sh as f64 - ch);

    sample_window(src, out_w, out_h, [x0, y0, cw, ch])
}

fn sample_window(src: &RgbaImage, out_w: u32, out_h: u32, window: [f64; 4]) -> RgbaImage {
    let [x0, y0, cw, ch] = window;
    let (sw, sh) = src.dimensions();
    // Preserve subpixel camera motion on upscales. Keep the low-pass filter
    // for reductions, where a fixed four-tap kernel would alias fine text.
    if cw <= out_w as f64 && ch <= out_h as f64 {
        let view = crate::scaling::View {
            crop_x0: 0, crop_y0: 0, crop_x1: sw, crop_y1: sh,
            left: x0, top: y0, step_x: cw / out_w as f64, step_y: ch / out_h as f64,
        };
        return crate::scaling::resample_bicubic(src, view, out_w, out_h);
    }
    let cropped = imageops::crop_imm(
        src,
        x0.round() as u32,
        y0.round() as u32,
        (cw.round() as u32).max(1).min(sw),
        (ch.round() as u32).max(1).min(sh),
    );
    imageops::resize(&*cropped, out_w, out_h, imageops::FilterType::CatmullRom)
}

fn sample_contain_with_zoom(
    src: &RgbaImage,
    max_w: u32,
    max_h: u32,
    zoom: f64,
    cx_norm: f64,
    cy_norm: f64,
) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    let scale = (max_w as f64 / sw as f64).min(max_h as f64 / sh as f64);
    let tw = ((sw as f64 * scale).round() as u32).clamp(1, max_w);
    let th = ((sh as f64 * scale).round() as u32).clamp(1, max_h);

    let cw = (sw as f64 / zoom).clamp(1.0, sw as f64);
    let ch = (sh as f64 / zoom).clamp(1.0, sh as f64);
    let cx = cx_norm.clamp(0.0, 1.0) * sw as f64;
    let cy = cy_norm.clamp(0.0, 1.0) * sh as f64;
    let x0 = (cx - cw * 0.5).clamp(0.0, sw as f64 - cw);
    let y0 = (cy - ch * 0.5).clamp(0.0, sh as f64 - ch);
    sample_window(src, tw, th, [x0, y0, cw, ch])
}

/// Compose a Before / After split-screen or animated wipe slider frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_compare(
    before: &RgbaImage,
    after: &RgbaImage,
    mode: CompareMode,
    progress: f64,
    before_label: &str,
    after_label: &str,
    accent: [u8; 3],
    fonts: &FontChain,
) -> RgbaImage {
    debug_assert_eq!(before.dimensions(), after.dimensions());
    let (pane_w, h) = before.dimensions();
    let w = if mode == CompareMode::SideBySide { pane_w * 2 } else { pane_w };

    let scale_ui = (h as f32 / 540.0).clamp(0.6, 2.0);
    let mut out = RgbaImage::from_pixel(w, h, Rgba([10, 12, 16, 255]));

    match mode {
        CompareMode::SideBySide => {
            let half = w / 2;
            imageops::replace(&mut out, before, 0, 0);
            imageops::replace(&mut out, after, half.into(), 0);
            for y in 0..h {
                for dx in -1_i32..=1 {
                    let px = (half as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    out[(px, y)] = Rgba([255, 255, 255, 255]);
                }
            }
            draw_compare_badge(&mut out, before_label, 18.0 * scale_ui, 18.0 * scale_ui, [42, 48, 60], scale_ui, fonts);
            draw_compare_badge(
                &mut out,
                after_label,
                half as f32 + 18.0 * scale_ui,
                18.0 * scale_ui,
                accent,
                scale_ui,
                fonts,
            );
        }
        CompareMode::WipeSlider => {
            // Smooth back-and-forth wipe: starts 0.72 -> sweeps left to 0.18 -> returns right to 0.84
            let p = progress.clamp(0.0, 1.0);
            let split_frac = if p < 0.5 {
                let s = smootherstep(p * 2.0);
                0.76 - 0.58 * s
            } else {
                let s = smootherstep((p - 0.5) * 2.0);
                0.18 + 0.66 * s
            };
            let margin = 4.min(w / 2);
            let split_x = ((w as f64 * split_frac).round() as u32).clamp(margin, w - margin);

            let stride = w as usize * 4;
            let b_raw = before.as_raw();
            let a_raw = after.as_raw();
            let split_bytes = split_x as usize * 4;

            out.as_mut()
                .par_chunks_exact_mut(stride)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * stride;
                    row[..split_bytes].copy_from_slice(&b_raw[base..base + split_bytes]);
                    row[split_bytes..].copy_from_slice(&a_raw[base + split_bytes..base + stride]);
                });

            // Glowing vertical divider line + center circular slider handle
            let line_half = (1.5 * scale_ui).round().max(1.0) as i32;
            for y in 0..h {
                for dx in -line_half..=line_half {
                    let px = (split_x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    out[(px, y)] = Rgba([255, 255, 255, 245]);
                }
            }

            let cy = h as f32 * 0.5;
            let cx = split_x as f32;
            let r = (18.0 * scale_ui).clamp(12.0, 28.0);
            if let Some(mut pm) = Pixmap::new(w, h) {
                if let Some(shadow) = PathBuilder::from_circle(cx, cy + 2.0, r + 2.0) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(0, 0, 0, 120);
                    pm.fill_path(&shadow, &p, FillRule::Winding, Transform::identity(), None);
                }
                if let Some(knob) = PathBuilder::from_circle(cx, cy, r) {
                    let mut fill = Paint::default();
                    fill.anti_alias = true;
                    fill.set_color_rgba8(accent[0], accent[1], accent[2], 245);
                    let mut border = Paint::default();
                    border.anti_alias = true;
                    border.set_color_rgba8(255, 255, 255, 255);
                    let mut st = Stroke::default();
                    st.width = (2.4 * scale_ui).max(1.5);
                    pm.fill_path(&knob, &fill, FillRule::Winding, Transform::identity(), None);
                    pm.stroke_path(&knob, &border, &st, Transform::identity(), None);
                }
                // Left/right chevron arrows inside knob
                let mut chev = PathBuilder::new();
                let aw = r * 0.28;
                let ah = r * 0.30;
                chev.move_to(cx - r * 0.22, cy - ah);
                chev.line_to(cx - r * 0.22 - aw, cy);
                chev.line_to(cx - r * 0.22, cy + ah);
                chev.move_to(cx + r * 0.22, cy - ah);
                chev.line_to(cx + r * 0.22 + aw, cy);
                chev.line_to(cx + r * 0.22, cy + ah);
                if let Some(cp) = chev.finish() {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color_rgba8(255, 255, 255, 255);
                    let mut st = Stroke::default();
                    st.width = (2.0 * scale_ui).max(1.4);
                    pm.stroke_path(&cp, &p, &st, Transform::identity(), None);
                }
                composite_pixmap_onto(&mut out, &pm, 0, 0);
            }

            if split_x > 120 {
                draw_compare_badge(
                    &mut out,
                    before_label,
                    20.0 * scale_ui,
                    20.0 * scale_ui,
                    [42, 48, 60],
                    scale_ui,
                    fonts,
                );
            }
            if w - split_x > 120 {
                let fs = compare_font_size(scale_ui);
                let bw = fonts.measure_text_width(after_label, fs) + 26.0 * scale_ui;
                let bx = (w as f32 - 20.0 * scale_ui - bw).max(split_x as f32 + 12.0);
                draw_compare_badge(&mut out, after_label, bx, 20.0 * scale_ui, accent, scale_ui, fonts);
            }
        }
    }

    out
}

fn compare_font_size(scale_ui: f32) -> f32 {
    (14.0 * scale_ui).max(11.0)
}

fn draw_compare_badge(
    img: &mut RgbaImage,
    text: &str,
    x: f32,
    y: f32,
    tint: [u8; 3],
    scale_ui: f32,
    fonts: &FontChain,
) {
    let fs = compare_font_size(scale_ui);
    let pad_x = 13.0 * scale_ui;
    let h = 2.0 * fs;
    let tw = fonts.measure_text_width(text, fs);
    let w = tw + pad_x * 2.0;
    // Only rasterize the label and its antialiased border on each playback frame.
    let left = (x.floor() as u32).saturating_sub(1);
    let top = (y.floor() as u32).saturating_sub(1);
    let width = (w.ceil() as u32 + 3).min(img.width().saturating_sub(left));
    let height = (h.ceil() as u32 + 3).min(img.height().saturating_sub(top));
    if let Some(mut pm) = Pixmap::new(width, height) {
        if let Some(path) = rounded_rect_path(x - left as f32, y - top as f32, w, h, h * 0.5) {
            let mut fill = Paint::default();
            fill.anti_alias = true;
            fill.set_color_rgba8(tint[0], tint[1], tint[2], 225);
            let mut border = Paint::default();
            border.anti_alias = true;
            border.set_color_rgba8(255, 255, 255, 70);
            let mut st = Stroke::default();
            st.width = 1.0;
            pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);
            pm.stroke_path(&path, &border, &st, Transform::identity(), None);
        }
        composite_pixmap_onto(img, &pm, left, top);
    }
    fonts.draw_text_centered_y(img, text, x + pad_x, y + h * 0.5, fs, [255, 255, 255], 1.0);
}

fn composite_pixmap_onto(img: &mut RgbaImage, pm: &Pixmap, left: u32, top: u32) {
    let row_bytes = img.width() as usize * 4;
    let rows = img.as_mut().chunks_exact_mut(row_bytes).skip(top as usize);
    for (dst, src) in rows.zip(pm.data().chunks_exact(pm.width() as usize * 4)) {
        let dst = &mut dst[left as usize * 4..];
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let sa = s[3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
                d[3] = 255;
            } else {
                let inv = 255 - sa;
                d[0] = (s[0] as u32 + (d[0] as u32 * inv + 127) / 255).min(255) as u8;
                d[1] = (s[1] as u32 + (d[1] as u32 * inv + 127) / 255).min(255) as u8;
                d[2] = (s[2] as u32 + (d[2] as u32 * inv + 127) / 255).min(255) as u8;
                d[3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_label_blends_only_inside_its_tile() {
        let base = Rgba([20, 40, 80, 255]);
        let mut image = RgbaImage::from_pixel(12, 8, base);
        let mut tile = Pixmap::new(3, 2).unwrap();
        tile.fill(tiny_skia::Color::WHITE);
        composite_pixmap_onto(&mut image, &tile, 9, 6);
        for (x, y, pixel) in image.enumerate_pixels() {
            let expected = if x >= 9 && y >= 6 { Rgba([255; 4]) } else { base };
            assert_eq!(*pixel, expected);
        }
    }

    #[test]
    fn capcut_style_transitions_blend_cleanly() {
        let a = RgbaImage::from_pixel(128, 72, Rgba([20, 40, 80, 255]));
        let b = RgbaImage::from_pixel(128, 72, Rgba([200, 160, 60, 255]));
        for kind in [
            TransitionKind::FilmBurnLeak,
            TransitionKind::RgbGlitch,
            TransitionKind::DiagonalSlash,
        ] {
            let mid = blend_transition(&a, &b, kind, 0.5);
            assert_eq!(mid.dimensions(), (128, 72));
            assert_ne!(mid.as_raw(), a.as_raw());
            assert_ne!(mid.as_raw(), b.as_raw());
        }
    }
}

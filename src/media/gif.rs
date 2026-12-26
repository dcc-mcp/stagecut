//! Native pure-Rust GIF89a encoder with Oklab scene-aware shared palettes,
//! exact-palette fast path, inter-frame transparency with dirty-rectangle
//! cropping, LZW-aware rate-distortion optimization, and adaptive LZW clears.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::Path;

use anyhow::{bail, Context, Result};
use image::RgbaImage;
use tempfile::NamedTempFile;

use super::RenderReport;
use crate::effects::color::{linear_to_srgb, srgb_to_linear};
use crate::model::CompiledStory;
use crate::screenplay::TransitionKind;
use crate::transitions::blend_transition;

/// Maximum GIF frame rate whose rounded centisecond delay stays at least `2` cs
/// (20 ms). Major browsers normalize GIF delays `<= 1` cs (0 or 10 ms) to `100` ms.
const MAX_GIF_FPS: u32 = 50;

/// Maximum opaque colors per GIF palette; one slot is always reserved for
/// inter-frame delta transparency.
const MAX_OPAQUE_COLORS: usize = 255;

/// GIF89a LZW limits and adaptive dictionary clear parameters.
const LZW_MAX_BITS: u8 = 12;
const LZW_MAX_TABLE: usize = 1 << LZW_MAX_BITS;
const LZW_HASH_SIZE: usize = 8192;
const LZW_HASH_MASK: usize = LZW_HASH_SIZE - 1;
const LZW_EMPTY_KEY: u32 = u32::MAX;
const LZW_CHECK_INTERVAL: usize = 1024;
const LZW_CLEAR_RATIO_MARGIN: f64 = 1.15;

/// Maximum stratified pixel samples drawn when training a lossy shot palette.
const MAX_PALETTE_SAMPLES: usize = 32_768;
/// Maximum unique weighted RGB samples fed into median-cut + Lloyd refinement.
const MAX_QUANT_UNIQUE_COLORS: usize = 4_096;
/// Number of weighted Lloyd refinement passes in Oklab space.
const LLOYD_ITERATIONS: usize = 5;

/// Rate-distortion parameters in squared Oklab distance.
const RD_LAMBDA_BYTES_PER_ERR: f64 = 40_000.0;
const HOLD_RD_BUDGET_SQ: f32 = 0.00018;
const HOLD_LOOKAHEAD_NOISE_SQ: f32 = 0.0006;
const HOLD_LOOKAHEAD_MULT: f32 = 2.0;
const RUN_RD_BUDGET_SQ: f32 = 0.00008;
const DITHER_SMOOTH_MAX_GRAD_SQ: f32 = 0.004;

/// Scene-cut detection thresholds between consecutive unique frames.
const SCENE_HIST_DIFF_THRESHOLD: f32 = 0.35;
const SCENE_LAB_DIFF_THRESHOLD: f32 = 0.14;

/// GIF89a `NETSCAPE2.0` application extension for infinite looping.
const NETSCAPE_LOOP_EXT: [u8; 19] = [
    0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03, 0x01,
    0x00, 0x00, 0x00,
];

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
        let src_idx =
            ((out_idx as u64 * fps_u64 + max_u64 / 2) / max_u64).min((src_len - 1) as u64) as usize;
        kept[src_idx] = true;
    }

    let resampled = frames
        .into_iter()
        .enumerate()
        .filter_map(|(idx, img)| kept[idx].then_some(img))
        .collect();
    (resampled, MAX_GIF_FPS)
}

/// Flattens an RGBA image onto opaque black `[0, 0, 0]` using straight alpha.
///
/// GIF89a reserves its 1-bit transparency index strictly for inter-frame delta
/// holds, so input alpha values in `0..=255` are flattened explicitly before
/// crossfading, palette scanning, and quantization.
fn flatten_rgba_to_rgb(raw: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((raw.len() / 4) * 3);
    for px in raw.as_chunks::<4>().0 {
        let a = px[3];
        if a == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else if a == 0 {
            rgb.extend_from_slice(&[0, 0, 0]);
        } else {
            let a16 = u16::from(a);
            rgb.push(((u16::from(px[0]) * a16 + 127) / 255) as u8);
            rgb.push(((u16::from(px[1]) * a16 + 127) / 255) as u8);
            rgb.push(((u16::from(px[2]) * a16 + 127) / 255) as u8);
        }
    }
    rgb
}

/// Flattens an `RgbaImage` in place onto opaque black so subsequent transitions
/// (such as `loop_crossfade_ms`) never blend un-premultiplied RGB behind
/// transparent pixels.
fn flatten_rgba_image_in_place(img: &mut RgbaImage) {
    for px in img.as_mut().as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 255 {
            continue;
        } else if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            px[3] = 255;
        } else {
            let a16 = u16::from(a);
            px[0] = ((u16::from(px[0]) * a16 + 127) / 255) as u8;
            px[1] = ((u16::from(px[1]) * a16 + 127) / 255) as u8;
            px[2] = ((u16::from(px[2]) * a16 + 127) / 255) as u8;
            px[3] = 255;
        }
    }
}

#[inline]
fn pack_rgb(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

#[inline]
fn unpack_rgb(key: u32) -> [u8; 3] {
    [(key >> 16) as u8, (key >> 8) as u8, key as u8]
}

fn build_srgb_lut() -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = srgb_to_linear(i as u8);
    }
    lut
}

#[inline]
#[allow(clippy::excessive_precision)]
fn rgb_to_oklab(rgb: [u8; 3], srgb_lut: &[f32; 256]) -> [f32; 3] {
    let r = srgb_lut[rgb[0] as usize];
    let g = srgb_lut[rgb[1] as usize];
    let b = srgb_lut[rgb[2] as usize];

    let l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b;
    let m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969567 * b;
    let s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    [
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    ]
}

#[inline]
#[allow(clippy::excessive_precision)]
fn oklab_to_rgb(lab: [f32; 3]) -> [u8; 3] {
    let l_ = lab[0] + 0.3963377774 * lab[1] + 0.2158037573 * lab[2];
    let m_ = lab[0] - 0.1055613458 * lab[1] - 0.0638541728 * lab[2];
    let s_ = lab[0] - 0.0894841775 * lab[1] - 1.2914855480 * lab[2];

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
    let g = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
    let b = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;

    [linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b)]
}

#[inline]
fn oklab_dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}

/// Compact representation of flattened opaque RGB frames with consecutive
/// identical frames deduplicated so repeated holds consume almost no extra RAM.
struct FlattenedClip {
    width: u16,
    height: u16,
    unique_frames: Vec<Vec<u8>>,
    frame_refs: Vec<usize>,
}

impl FlattenedClip {
    fn from_rgba_frames(width: u16, height: u16, frames: Vec<RgbaImage>) -> Self {
        let mut unique_frames: Vec<Vec<u8>> = Vec::new();
        let mut frame_refs = Vec::with_capacity(frames.len());
        for img in frames {
            let rgb = flatten_rgba_to_rgb(&img.into_raw());
            if let Some(last) = unique_frames.last() {
                if *last == rgb {
                    frame_refs.push(unique_frames.len() - 1);
                    continue;
                }
            }
            frame_refs.push(unique_frames.len());
            unique_frames.push(rgb);
        }
        Self {
            width,
            height,
            unique_frames,
            frame_refs,
        }
    }

    fn frame_rgb(&self, frame_idx: usize) -> &[u8] {
        &self.unique_frames[self.frame_refs[frame_idx]]
    }

    fn unique_refs_in_range(&self, range: &Range<usize>) -> Vec<usize> {
        let mut refs = Vec::new();
        let mut prev = None;
        for &r in &self.frame_refs[range.clone()] {
            if prev != Some(r) {
                refs.push(r);
                prev = Some(r);
            }
        }
        refs
    }
}

/// Color table prepared for GIF89a serialization and fast perceptual lookup.
#[derive(Clone)]
struct GifPalette {
    colors_rgb: Vec<[u8; 3]>,
    colors_lab: Vec<[f32; 3]>,
    trans_idx: u8,
    table_size: usize,
    size_bits: u8,
    min_code_size: u8,
    exact: bool,
    exact_map: Option<HashMap<u32, u8>>,
    nearest_cache: HashMap<u32, (u8, f32)>,
}

impl GifPalette {
    fn from_colors(colors_rgb: Vec<[u8; 3]>, srgb_lut: &[f32; 256], exact: bool) -> Self {
        let mut colors_rgb = colors_rgb;
        if colors_rgb.is_empty() {
            colors_rgb.push([0, 0, 0]);
        }
        colors_rgb.truncate(MAX_OPAQUE_COLORS);
        let trans_idx = colors_rgb.len() as u8;
        let table_size = (colors_rgb.len() + 1).next_power_of_two().clamp(2, 256);
        let size_bits = (table_size.trailing_zeros() as u8).saturating_sub(1);
        let min_code_size = (size_bits + 1).max(2);
        let colors_lab: Vec<[f32; 3]> = colors_rgb
            .iter()
            .map(|&rgb| rgb_to_oklab(rgb, srgb_lut))
            .collect();
        let exact_map = exact.then(|| {
            colors_rgb
                .iter()
                .enumerate()
                .map(|(idx, &[r, g, b])| (pack_rgb(r, g, b), idx as u8))
                .collect()
        });
        Self {
            colors_rgb,
            colors_lab,
            trans_idx,
            table_size,
            size_bits,
            min_code_size,
            exact,
            exact_map,
            nearest_cache: HashMap::new(),
        }
    }

    fn write_table_bytes(&self, out: &mut impl Write) -> Result<()> {
        let mut buf = vec![0u8; self.table_size * 3];
        for (idx, &rgb) in self.colors_rgb.iter().enumerate() {
            let off = idx * 3;
            buf[off] = rgb[0];
            buf[off + 1] = rgb[1];
            buf[off + 2] = rgb[2];
        }
        out.write_all(&buf)?;
        Ok(())
    }

    #[inline]
    fn exact_index(&self, r: u8, g: u8, b: u8) -> Option<u8> {
        self.exact_map
            .as_ref()
            .and_then(|map| map.get(&pack_rgb(r, g, b)).copied())
    }

    #[inline]
    fn nearest(&mut self, rgb: [u8; 3], srgb_lut: &[f32; 256]) -> (u8, f32) {
        let key = pack_rgb(rgb[0], rgb[1], rgb[2]);
        if let Some(map) = &self.exact_map {
            if let Some(&idx) = map.get(&key) {
                return (idx, 0.0);
            }
        }
        if let Some(&cached) = self.nearest_cache.get(&key) {
            return cached;
        }
        let lab = rgb_to_oklab(rgb, srgb_lut);
        let res = self.nearest_lab(lab);
        if self.nearest_cache.len() < 16_384 {
            self.nearest_cache.insert(key, res);
        }
        res
    }

    #[inline]
    fn nearest_lab(&self, lab: [f32; 3]) -> (u8, f32) {
        let mut best_idx = 0u8;
        let mut best_dist = f32::INFINITY;
        for (idx, &entry_lab) in self.colors_lab.iter().enumerate() {
            let d = oklab_dist_sq(lab, entry_lab);
            if d < best_dist {
                best_dist = d;
                best_idx = idx as u8;
                if d == 0.0 {
                    break;
                }
            }
        }
        (best_idx, best_dist)
    }

    fn clear_cache(&mut self) {
        self.nearest_cache.clear();
    }
}

/// Scans unique frames in `range` for an exact palette with at most
/// [`MAX_OPAQUE_COLORS`] distinct opaque RGB colors.
fn scan_exact_palette(clip: &FlattenedClip, range: &Range<usize>) -> Option<Vec<[u8; 3]>> {
    let mut counts: HashMap<u32, u64> = HashMap::new();
    for unique_idx in clip.unique_refs_in_range(range) {
        for px in clip.unique_frames[unique_idx].as_chunks::<3>().0 {
            let key = pack_rgb(px[0], px[1], px[2]);
            if let Some(count) = counts.get_mut(&key) {
                *count += 1;
            } else {
                if counts.len() >= MAX_OPAQUE_COLORS {
                    return None;
                }
                counts.insert(key, 1);
            }
        }
    }
    let mut entries: Vec<(u32, u64)> = counts.into_iter().collect();
    entries.sort_by_key(|&(rgb, count)| (Reverse(count), rgb));
    Some(
        entries
            .into_iter()
            .map(|(rgb, _)| unpack_rgb(rgb))
            .collect(),
    )
}

/// Computes a compact 4×4×4 RGB histogram and mean Oklab color on a strided
/// grid for fast shot-boundary detection.
fn frame_signature(
    rgb: &[u8],
    width: usize,
    height: usize,
    srgb_lut: &[f32; 256],
) -> ([f32; 64], [f32; 3]) {
    let step_x = (width / 32).max(1);
    let step_y = (height / 32).max(1);
    let mut hist = [0.0f32; 64];
    let mut lab_sum = [0.0f32; 3];
    let mut samples = 0.0f32;

    for y in (0..height).step_by(step_y) {
        let row_off = y * width * 3;
        for x in (0..width).step_by(step_x) {
            let off = row_off + x * 3;
            let px = [rgb[off], rgb[off + 1], rgb[off + 2]];
            let bin =
                ((px[0] as usize >> 6) << 4) | ((px[1] as usize >> 6) << 2) | (px[2] as usize >> 6);
            hist[bin] += 1.0;
            let lab = rgb_to_oklab(px, srgb_lut);
            lab_sum[0] += lab[0];
            lab_sum[1] += lab[1];
            lab_sum[2] += lab[2];
            samples += 1.0;
        }
    }
    if samples > 0.0 {
        let inv = 1.0 / samples;
        for h in &mut hist {
            *h *= inv;
        }
        lab_sum[0] *= inv;
        lab_sum[1] *= inv;
        lab_sum[2] *= inv;
    }
    (hist, lab_sum)
}

/// Detects shot/scene boundaries across consecutive frames.
fn detect_shots(clip: &FlattenedClip, srgb_lut: &[f32; 256]) -> Vec<Range<usize>> {
    let n = clip.frame_refs.len();
    if n <= 1 {
        let mut single = Vec::with_capacity(1);
        single.push(0..n);
        return single;
    }
    let w = clip.width as usize;
    let h = clip.height as usize;

    let mut shots = Vec::new();
    let mut shot_start = 0usize;
    let mut prev_ref = clip.frame_refs[0];
    let mut prev_sig = frame_signature(&clip.unique_frames[prev_ref], w, h, srgb_lut);

    for (idx, &cur_ref) in clip.frame_refs.iter().enumerate().skip(1) {
        if cur_ref == prev_ref {
            continue;
        }
        let cur_sig = frame_signature(&clip.unique_frames[cur_ref], w, h, srgb_lut);
        let hist_l1: f32 = prev_sig
            .0
            .iter()
            .zip(&cur_sig.0)
            .map(|(a, b)| (a - b).abs())
            .sum::<f32>()
            * 0.5;
        let lab_dist = oklab_dist_sq(prev_sig.1, cur_sig.1).sqrt();
        if hist_l1 > SCENE_HIST_DIFF_THRESHOLD || lab_dist > SCENE_LAB_DIFF_THRESHOLD {
            shots.push(shot_start..idx);
            shot_start = idx;
        }
        prev_ref = cur_ref;
        prev_sig = cur_sig;
    }
    shots.push(shot_start..n);
    shots
}

#[derive(Clone)]
struct WeightedSample {
    rgb: [u8; 3],
    lab: [f32; 3],
    weight: f32,
}

/// Draws stratified RGB samples evenly across all unique frames in `range`,
/// deduplicated and weighted by `sqrt(count)` so large flat backgrounds do not
/// crowd out smaller UI accents or anti-aliased text.
fn sample_shot_colors(
    clip: &FlattenedClip,
    range: &Range<usize>,
    srgb_lut: &[f32; 256],
) -> Vec<WeightedSample> {
    let unique_refs = clip.unique_refs_in_range(range);
    let px_count = (clip.width as usize) * (clip.height as usize);
    let per_frame_budget = (MAX_PALETTE_SAMPLES / unique_refs.len().max(1)).max(64);
    let stride = (px_count / per_frame_budget).max(1);

    let mut counts: HashMap<u32, u64> = HashMap::new();
    for (frame_pos, unique_idx) in unique_refs.into_iter().enumerate() {
        let rgb = &clip.unique_frames[unique_idx];
        let phase = (frame_pos * 17) % stride;
        let mut p = phase;
        while p < px_count {
            let off = p * 3;
            let key = pack_rgb(rgb[off], rgb[off + 1], rgb[off + 2]);
            *counts.entry(key).or_insert(0) += 1;
            p += stride;
        }
    }

    let mut entries: Vec<(u32, u64)> = counts.into_iter().collect();
    if entries.len() > MAX_QUANT_UNIQUE_COLORS {
        // Preserve frequency priority first, then scatter equal-frequency ties
        // uniformly across RGB space instead of keeping only low-red values.
        entries.sort_by_key(|&(rgb, count)| {
            let mut h = rgb.wrapping_mul(0x9E37_79B1);
            h ^= h >> 13;
            h = h.wrapping_mul(0x85EB_CA6B);
            h ^= h >> 16;
            (Reverse(count), h, rgb)
        });
        entries.truncate(MAX_QUANT_UNIQUE_COLORS);
    } else {
        entries.sort_by_key(|&(rgb, _)| rgb);
    }

    entries
        .into_iter()
        .map(|(key, count)| {
            let rgb = unpack_rgb(key);
            WeightedSample {
                rgb,
                lab: rgb_to_oklab(rgb, srgb_lut),
                weight: (count as f32).sqrt(),
            }
        })
        .collect()
}

/// Computes weighted median-cut boxes in Oklab space followed by iterative
/// Lloyd centroid refinement to build a perceptual palette of up to
/// [`MAX_OPAQUE_COLORS`] entries.
fn build_oklab_palette(
    clip: &FlattenedClip,
    range: &Range<usize>,
    srgb_lut: &[f32; 256],
) -> GifPalette {
    if let Some(exact_colors) = scan_exact_palette(clip, range) {
        return GifPalette::from_colors(exact_colors, srgb_lut, true);
    }

    let mut samples = sample_shot_colors(clip, range, srgb_lut);
    if samples.len() <= MAX_OPAQUE_COLORS {
        let colors: Vec<[u8; 3]> = samples.into_iter().map(|s| s.rgb).collect();
        return GifPalette::from_colors(colors, srgb_lut, false);
    }

    // Weighted median-cut initialization in Oklab.
    let mut boxes: Vec<Range<usize>> = Vec::with_capacity(MAX_OPAQUE_COLORS);
    boxes.push(0..samples.len());
    while boxes.len() < MAX_OPAQUE_COLORS {
        let mut best_box_idx = None;
        let mut best_score = 0.0f32;
        let mut best_axis = 0usize;

        for (bi, r) in boxes.iter().enumerate() {
            if r.len() <= 1 {
                continue;
            }
            let mut min_c = [f32::INFINITY; 3];
            let mut max_c = [f32::NEG_INFINITY; 3];
            let mut wsum = 0.0f32;
            for s in &samples[r.clone()] {
                wsum += s.weight;
                for ax in 0..3 {
                    min_c[ax] = min_c[ax].min(s.lab[ax]);
                    max_c[ax] = max_c[ax].max(s.lab[ax]);
                }
            }
            let mut box_axis = 0usize;
            let mut box_span = 0.0f32;
            for ax in 0..3 {
                let span = max_c[ax] - min_c[ax];
                if span > box_span {
                    box_span = span;
                    box_axis = ax;
                }
            }
            let score = box_span * wsum.sqrt();
            if score > best_score {
                best_score = score;
                best_box_idx = Some(bi);
                best_axis = box_axis;
            }
        }

        let Some(bi) = best_box_idx else {
            break;
        };
        let r = boxes.swap_remove(bi);
        samples[r.clone()].sort_by(|a, b| a.lab[best_axis].total_cmp(&b.lab[best_axis]));

        let total_w: f32 = samples[r.clone()].iter().map(|s| s.weight).sum();
        let half_w = total_w * 0.5;
        let mut acc = 0.0f32;
        let mut split = r.start + 1;
        for (offset, s) in samples[r.clone()].iter().enumerate() {
            acc += s.weight;
            if acc >= half_w && offset > 0 {
                split = r.start + offset;
                break;
            }
        }
        split = split.clamp(r.start + 1, r.end - 1);
        boxes.push(r.start..split);
        boxes.push(split..r.end);
    }

    let mut centroids: Vec<[f32; 3]> = boxes
        .iter()
        .map(|r| {
            let mut sum = [0.0f32; 3];
            let mut wsum = 0.0f32;
            for s in &samples[r.clone()] {
                sum[0] += s.lab[0] * s.weight;
                sum[1] += s.lab[1] * s.weight;
                sum[2] += s.lab[2] * s.weight;
                wsum += s.weight;
            }
            let inv = if wsum > 0.0 { 1.0 / wsum } else { 1.0 };
            [sum[0] * inv, sum[1] * inv, sum[2] * inv]
        })
        .collect();

    // Weighted Lloyd refinement in Oklab.
    let k = centroids.len();
    let mut sums = vec![[0.0f32; 3]; k];
    let mut weights = vec![0.0f32; k];
    for _ in 0..LLOYD_ITERATIONS {
        sums.fill([0.0f32; 3]);
        weights.fill(0.0f32);
        for s in &samples {
            let mut best_i = 0usize;
            let mut best_d = f32::INFINITY;
            for (ci, &c) in centroids.iter().enumerate() {
                let d = oklab_dist_sq(s.lab, c);
                if d < best_d {
                    best_d = d;
                    best_i = ci;
                }
            }
            sums[best_i][0] += s.lab[0] * s.weight;
            sums[best_i][1] += s.lab[1] * s.weight;
            sums[best_i][2] += s.lab[2] * s.weight;
            weights[best_i] += s.weight;
        }
        for ci in 0..k {
            if weights[ci] > 0.0 {
                let inv = 1.0 / weights[ci];
                centroids[ci] = [sums[ci][0] * inv, sums[ci][1] * inv, sums[ci][2] * inv];
            }
        }
    }

    // Deduplicate any centroids that collapse onto the same sRGB triplet.
    let mut seen = HashMap::new();
    let mut colors_rgb = Vec::with_capacity(centroids.len());
    for lab in centroids {
        let rgb = oklab_to_rgb(lab);
        let key = pack_rgb(rgb[0], rgb[1], rgb[2]);
        if seen.insert(key, ()).is_none() {
            colors_rgb.push(rgb);
        }
    }
    GifPalette::from_colors(colors_rgb, srgb_lut, false)
}

/// Evaluates mean squared Oklab quantization error over the shot's samples.
fn palette_distortion_on_samples(palette: &GifPalette, samples: &[WeightedSample]) -> f64 {
    let mut err_sum = 0.0f64;
    let mut w_sum = 0.0f64;
    for s in samples {
        let (_, dist_sq) = palette.nearest_lab(s.lab);
        let w = f64::from(s.weight);
        err_sum += f64::from(dist_sq) * w;
        w_sum += w;
    }
    if w_sum > 0.0 {
        err_sum / w_sum
    } else {
        0.0
    }
}

/// LZW bit sink abstraction so encoding and exact byte-length measurement share
/// one implementation without heap allocation during rate-distortion scoring.
trait LzwByteSink {
    fn push_byte(&mut self, byte: u8);
    fn push_slice(&mut self, bytes: &[u8]);
}

impl LzwByteSink for Vec<u8> {
    #[inline]
    fn push_byte(&mut self, byte: u8) {
        self.push(byte);
    }

    #[inline]
    fn push_slice(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

struct CountingSink(usize);

impl LzwByteSink for CountingSink {
    #[inline]
    fn push_byte(&mut self, _byte: u8) {
        self.0 += 1;
    }

    #[inline]
    fn push_slice(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
}

struct GifBitWriter<'a, S: LzwByteSink> {
    sink: &'a mut S,
    sub_block: [u8; 255],
    sub_len: usize,
    acc: u32,
    acc_bits: u8,
    total_bits: u64,
}

impl<'a, S: LzwByteSink> GifBitWriter<'a, S> {
    fn new(sink: &'a mut S) -> Self {
        Self {
            sink,
            sub_block: [0u8; 255],
            sub_len: 0,
            acc: 0,
            acc_bits: 0,
            total_bits: 0,
        }
    }

    #[inline]
    fn write_code(&mut self, code: u16, code_size: u8) {
        self.acc |= u32::from(code) << self.acc_bits;
        self.acc_bits += code_size;
        self.total_bits += u64::from(code_size);
        while self.acc_bits >= 8 {
            self.sub_block[self.sub_len] = (self.acc & 0xFF) as u8;
            self.sub_len += 1;
            if self.sub_len == 255 {
                self.flush_sub_block();
            }
            self.acc >>= 8;
            self.acc_bits -= 8;
        }
    }

    #[inline]
    fn flush_sub_block(&mut self) {
        if self.sub_len > 0 {
            self.sink.push_byte(self.sub_len as u8);
            self.sink.push_slice(&self.sub_block[..self.sub_len]);
            self.sub_len = 0;
        }
    }

    fn finish(&mut self) {
        if self.acc_bits > 0 {
            self.sub_block[self.sub_len] = (self.acc & 0xFF) as u8;
            self.sub_len += 1;
            self.acc = 0;
            self.acc_bits = 0;
        }
        self.flush_sub_block();
        self.sink.push_byte(0x00);
    }
}

#[inline]
fn lzw_hash(key: u32) -> usize {
    (key.wrapping_mul(2_654_435_761) >> 19) as usize & LZW_HASH_MASK
}

/// Variable-width GIF89a LZW encoder with adaptive dictionary resets.
/// Returns the number of mid-stream adaptive `CLEAR` codes emitted.
fn lzw_encode_to_sink<S: LzwByteSink>(
    pixels: &[u8],
    min_code_size: u8,
    table: &mut [(u32, u16)],
    sink: &mut S,
) -> usize {
    let min_bits = min_code_size.max(2);
    let clear_code = 1u16 << min_bits;
    let eoi_code = clear_code + 1;
    let first_free = eoi_code + 1;

    sink.push_byte(min_bits);
    let mut bw = GifBitWriter::new(sink);

    let mut code_size = min_bits + 1;
    let mut next_code = first_free;
    table.fill((LZW_EMPTY_KEY, 0));

    bw.write_code(clear_code, code_size);

    if pixels.is_empty() {
        bw.write_code(eoi_code, code_size);
        bw.finish();
        return 0;
    }

    let mut prefix = u16::from(pixels[0]);
    let mut window_pixels = 0usize;
    let mut window_start_bits = bw.total_bits;
    let mut best_ratio = f64::INFINITY;
    let mut clear_count = 0usize;

    for &px in &pixels[1..] {
        let key = (u32::from(prefix) << 8) | u32::from(px);
        let mut slot = lzw_hash(key);
        let mut found = None;
        loop {
            let (entry_key, entry_code) = table[slot];
            if entry_key == key {
                found = Some(entry_code);
                break;
            }
            if entry_key == LZW_EMPTY_KEY {
                break;
            }
            slot = (slot + 1) & LZW_HASH_MASK;
        }

        if let Some(code) = found {
            prefix = code;
        } else {
            bw.write_code(prefix, code_size);
            if usize::from(next_code) < LZW_MAX_TABLE {
                table[slot] = (key, next_code);
                if usize::from(next_code) >= (1usize << code_size) && code_size < LZW_MAX_BITS {
                    code_size += 1;
                }
                next_code += 1;
                if usize::from(next_code) == LZW_MAX_TABLE {
                    window_pixels = 0;
                    window_start_bits = bw.total_bits;
                    best_ratio = f64::INFINITY;
                }
            } else if window_pixels >= LZW_CHECK_INTERVAL {
                let ratio = (bw.total_bits - window_start_bits) as f64 / window_pixels as f64;
                if ratio < best_ratio {
                    best_ratio = ratio;
                } else if ratio > best_ratio * LZW_CLEAR_RATIO_MARGIN
                    && ratio > f64::from(min_bits) * 0.85
                {
                    bw.write_code(clear_code, code_size);
                    code_size = min_bits + 1;
                    next_code = first_free;
                    table.fill((LZW_EMPTY_KEY, 0));
                    best_ratio = f64::INFINITY;
                    clear_count += 1;
                }
                window_pixels = 0;
                window_start_bits = bw.total_bits;
            }
            prefix = u16::from(px);
        }
        window_pixels += 1;
    }

    bw.write_code(prefix, code_size);
    if usize::from(next_code) >= (1usize << code_size) && code_size < LZW_MAX_BITS {
        code_size += 1;
    }
    bw.write_code(eoi_code, code_size);
    bw.finish();
    clear_count
}

fn lzw_encoded_len(pixels: &[u8], min_code_size: u8, table: &mut [(u32, u16)]) -> usize {
    let mut counter = CountingSink(0);
    lzw_encode_to_sink(pixels, min_code_size, table, &mut counter);
    counter.0
}

/// Prepared sub-rectangle for a single GIF89a image frame.
struct EncodedSubFrame {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    has_trans: bool,
    pixels: Vec<u8>,
}

/// Encodes a frame using the exact-palette fast path: skips unchanged scanlines,
/// maps colors directly without lossy quantization or dithering, and crops to
/// the tight changed bounding box.
fn encode_exact_frame(
    frame_rgb: &[u8],
    canvas_rgb: &mut [u8],
    width: usize,
    height: usize,
    palette: &GifPalette,
    is_first_frame: bool,
) -> EncodedSubFrame {
    let row_bytes = width * 3;
    if is_first_frame {
        let mut pixels = Vec::with_capacity(width * height);
        for px in frame_rgb.as_chunks::<3>().0 {
            let idx = palette.exact_index(px[0], px[1], px[2]).unwrap_or(0);
            pixels.push(idx);
        }
        canvas_rgb.copy_from_slice(frame_rgb);
        return EncodedSubFrame {
            left: 0,
            top: 0,
            width: width as u16,
            height: height as u16,
            has_trans: false,
            pixels,
        };
    }

    let mut min_x = width;
    let mut max_x = 0usize;
    let mut min_y = height;
    let mut max_y = 0usize;

    for y in 0..height {
        let off = y * row_bytes;
        let src_row = &frame_rgb[off..off + row_bytes];
        let dst_row = &canvas_rgb[off..off + row_bytes];
        // Fast scanline skip when the entire row is unchanged.
        if src_row == dst_row {
            continue;
        }
        let mut row_min = width;
        let mut row_max = 0usize;
        for x in 0..width {
            let p = x * 3;
            if src_row[p] != dst_row[p]
                || src_row[p + 1] != dst_row[p + 1]
                || src_row[p + 2] != dst_row[p + 2]
            {
                if row_min == width {
                    row_min = x;
                }
                row_max = x;
            }
        }
        if row_min < width {
            min_x = min_x.min(row_min);
            max_x = max_x.max(row_max);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }

    if min_x == width {
        return EncodedSubFrame {
            left: 0,
            top: 0,
            width: 1,
            height: 1,
            has_trans: true,
            pixels: vec![palette.trans_idx],
        };
    }

    let rect_w = max_x - min_x + 1;
    let rect_h = max_y - min_y + 1;
    let mut pixels = Vec::with_capacity(rect_w * rect_h);
    let mut has_trans = false;
    for y in min_y..=max_y {
        let row_off = y * row_bytes;
        for x in min_x..=max_x {
            let p = row_off + x * 3;
            let sr = frame_rgb[p];
            let sg = frame_rgb[p + 1];
            let sb = frame_rgb[p + 2];
            if sr == canvas_rgb[p] && sg == canvas_rgb[p + 1] && sb == canvas_rgb[p + 2] {
                pixels.push(palette.trans_idx);
                has_trans = true;
            } else {
                let idx = palette.exact_index(sr, sg, sb).unwrap_or(0);
                pixels.push(idx);
                canvas_rgb[p] = sr;
                canvas_rgb[p + 1] = sg;
                canvas_rgb[p + 2] = sb;
            }
        }
    }

    EncodedSubFrame {
        left: min_x as u16,
        top: min_y as u16,
        width: rect_w as u16,
        height: rect_h as u16,
        has_trans,
        pixels,
    }
}

/// Checks whether a pixel lies inside a smooth gradient region (where gentle
/// error diffusion reduces banding) rather than a sharp UI edge or flat area.
#[inline]
fn is_smooth_gradient_pixel(
    rgb: &[u8],
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    srgb_lut: &[f32; 256],
) -> bool {
    let p = (y * width + x) * 3;
    let cur = [rgb[p], rgb[p + 1], rgb[p + 2]];
    let right_diff = if x + 1 < width {
        let rp = p + 3;
        rgb[rp] != cur[0] || rgb[rp + 1] != cur[1] || rgb[rp + 2] != cur[2]
    } else {
        false
    };
    let down_diff = if y + 1 < height {
        let dp = p + width * 3;
        rgb[dp] != cur[0] || rgb[dp + 1] != cur[1] || rgb[dp + 2] != cur[2]
    } else {
        false
    };
    if !right_diff && !down_diff {
        return false;
    }
    let cur_lab = rgb_to_oklab(cur, srgb_lut);
    if right_diff {
        let rp = p + 3;
        let r_lab = rgb_to_oklab([rgb[rp], rgb[rp + 1], rgb[rp + 2]], srgb_lut);
        if oklab_dist_sq(cur_lab, r_lab) > DITHER_SMOOTH_MAX_GRAD_SQ {
            return false;
        }
    }
    if down_diff {
        let dp = p + width * 3;
        let d_lab = rgb_to_oklab([rgb[dp], rgb[dp + 1], rgb[dp + 2]], srgb_lut);
        if oklab_dist_sq(cur_lab, d_lab) > DITHER_SMOOTH_MAX_GRAD_SQ {
            return false;
        }
    }
    true
}

/// Encodes a frame against a quantized palette using LZW-aware hold/repaint
/// pricing, 1-frame lookahead to suppress transient shimmer, run-extending
/// index preference, selective gradient dithering, and dirty-rect cropping.
#[allow(clippy::too_many_arguments)]
fn encode_lossy_frame(
    frame_rgb: &[u8],
    next_frame_rgb: Option<&[u8]>,
    canvas_rgb: &mut [u8],
    width: usize,
    height: usize,
    palette: &mut GifPalette,
    srgb_lut: &[f32; 256],
    is_first_frame: bool,
    full_indices_buf: &mut Vec<u8>,
    err_cur: &mut Vec<[f32; 3]>,
    err_next: &mut Vec<[f32; 3]>,
) -> EncodedSubFrame {
    let total_px = width * height;
    let row_bytes = width * 3;
    full_indices_buf.clear();
    full_indices_buf.resize(total_px, palette.trans_idx);
    err_cur.clear();
    err_cur.resize(width + 2, [0.0f32; 3]);
    err_next.clear();
    err_next.resize(width + 2, [0.0f32; 3]);

    let mut min_x = width;
    let mut max_x = 0usize;
    let mut min_y = height;
    let mut max_y = 0usize;

    for y in 0..height {
        let row_off = y * row_bytes;
        let idx_row_off = y * width;
        err_next.fill([0.0f32; 3]);

        // Skip rows completely identical to the reconstructed canvas after frame 0.
        if !is_first_frame
            && frame_rgb[row_off..row_off + row_bytes] == canvas_rgb[row_off..row_off + row_bytes]
        {
            std::mem::swap(err_cur, err_next);
            continue;
        }

        let mut prev_emitted: Option<u8> = None;
        for x in 0..width {
            let p = row_off + x * 3;
            let src = [frame_rgb[p], frame_rgb[p + 1], frame_rgb[p + 2]];

            if !is_first_frame {
                let dst = [canvas_rgb[p], canvas_rgb[p + 1], canvas_rgb[p + 2]];
                if src == dst {
                    prev_emitted = None;
                    continue;
                }
            }

            let e = err_cur[x + 1];
            let has_err = e[0].abs() > 0.001 || e[1].abs() > 0.001 || e[2].abs() > 0.001;
            let (mut chosen_idx, best_dist) = if !has_err {
                palette.nearest(src, srgb_lut)
            } else {
                let base_lab = rgb_to_oklab(src, srgb_lut);
                let adj = [
                    (base_lab[0] + e[0]).clamp(0.0, 1.0),
                    (base_lab[1] + e[1]).clamp(-0.4, 0.4),
                    (base_lab[2] + e[2]).clamp(-0.4, 0.4),
                ];
                palette.nearest_lab(adj)
            };

            let src_lab = rgb_to_oklab(src, srgb_lut);

            // LZW-aware hold decision with optional 1-frame lookahead.
            if !is_first_frame {
                let dst = [canvas_rgb[p], canvas_rgb[p + 1], canvas_rgb[p + 2]];
                let dst_lab = rgb_to_oklab(dst, srgb_lut);
                let hold_err = oklab_dist_sq(src_lab, dst_lab);
                let paint_err = oklab_dist_sq(src_lab, palette.colors_lab[chosen_idx as usize]);
                let mut budget = HOLD_RD_BUDGET_SQ;
                if let Some(next_rgb) = next_frame_rgb {
                    let nxt = [next_rgb[p], next_rgb[p + 1], next_rgb[p + 2]];
                    let nxt_lab = rgb_to_oklab(nxt, srgb_lut);
                    if oklab_dist_sq(nxt_lab, dst_lab) <= HOLD_LOOKAHEAD_NOISE_SQ {
                        budget *= HOLD_LOOKAHEAD_MULT;
                    }
                }
                if hold_err <= paint_err + budget {
                    prev_emitted = None;
                    continue;
                }
            }

            // LZW-aware run preference: keep emitting the previous opaque index
            // when the perceptual distortion increase stays tiny.
            if let Some(prev_idx) = prev_emitted {
                if prev_idx != chosen_idx {
                    let prev_dist = oklab_dist_sq(src_lab, palette.colors_lab[prev_idx as usize]);
                    let chosen_dist =
                        oklab_dist_sq(src_lab, palette.colors_lab[chosen_idx as usize]);
                    if prev_dist <= chosen_dist + RUN_RD_BUDGET_SQ {
                        chosen_idx = prev_idx;
                    }
                }
            }

            // Restrained Sierra-lite error diffusion solely in smooth gradient regions.
            if best_dist > 0.00002
                && is_smooth_gradient_pixel(frame_rgb, x, y, width, height, srgb_lut)
            {
                let chosen_lab = palette.colors_lab[chosen_idx as usize];
                let qerr = [
                    (src_lab[0] - chosen_lab[0]).clamp(-0.04, 0.04) * 0.5,
                    (src_lab[1] - chosen_lab[1]).clamp(-0.04, 0.04) * 0.5,
                    (src_lab[2] - chosen_lab[2]).clamp(-0.04, 0.04) * 0.5,
                ];
                err_cur[x + 2][0] += qerr[0] * 0.5;
                err_cur[x + 2][1] += qerr[1] * 0.5;
                err_cur[x + 2][2] += qerr[2] * 0.5;
                err_next[x][0] += qerr[0] * 0.25;
                err_next[x][1] += qerr[1] * 0.25;
                err_next[x][2] += qerr[2] * 0.25;
                err_next[x + 1][0] += qerr[0] * 0.25;
                err_next[x + 1][1] += qerr[1] * 0.25;
                err_next[x + 1][2] += qerr[2] * 0.25;
            }

            let out_rgb = palette.colors_rgb[chosen_idx as usize];
            full_indices_buf[idx_row_off + x] = chosen_idx;
            canvas_rgb[p] = out_rgb[0];
            canvas_rgb[p + 1] = out_rgb[1];
            canvas_rgb[p + 2] = out_rgb[2];
            prev_emitted = Some(chosen_idx);

            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }

        std::mem::swap(err_cur, err_next);
    }

    if is_first_frame {
        return EncodedSubFrame {
            left: 0,
            top: 0,
            width: width as u16,
            height: height as u16,
            has_trans: false,
            pixels: std::mem::take(full_indices_buf),
        };
    }

    if min_x == width {
        return EncodedSubFrame {
            left: 0,
            top: 0,
            width: 1,
            height: 1,
            has_trans: true,
            pixels: vec![palette.trans_idx],
        };
    }

    let rect_w = max_x - min_x + 1;
    let rect_h = max_y - min_y + 1;
    let mut pixels = Vec::with_capacity(rect_w * rect_h);
    let mut has_trans = false;
    for y in min_y..=max_y {
        let start = y * width + min_x;
        let row = &full_indices_buf[start..start + rect_w];
        if !has_trans && row.contains(&palette.trans_idx) {
            has_trans = true;
        }
        pixels.extend_from_slice(row);
    }

    EncodedSubFrame {
        left: min_x as u16,
        top: min_y as u16,
        width: rect_w as u16,
        height: rect_h as u16,
        has_trans,
        pixels,
    }
}

/// Decides per-shot palettes: places the primary shot's palette in the Global
/// Color Table and assigns a Local Color Table to secondary shots only when
/// rate-distortion cost favors a dedicated table over reusing the GCT.
fn plan_palettes(
    clip: &FlattenedClip,
    srgb_lut: &[f32; 256],
) -> (
    GifPalette,
    usize,
    Vec<Range<usize>>,
    Vec<Option<GifPalette>>,
) {
    let total_frames = clip.frame_refs.len();
    let full_range = 0..total_frames;

    if let Some(exact_colors) = scan_exact_palette(clip, &full_range) {
        let gct = GifPalette::from_colors(exact_colors, srgb_lut, true);
        return (gct, 0, vec![full_range], vec![None]);
    }

    let shots = detect_shots(clip, srgb_lut);
    let mut shot_palettes: Vec<GifPalette> = shots
        .iter()
        .map(|r| build_oklab_palette(clip, r, srgb_lut))
        .collect();

    // Primary shot = shot covering the most output frames.
    let primary_idx = shots
        .iter()
        .enumerate()
        .max_by_key(|(_, r)| r.len())
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut gct = shot_palettes[primary_idx].clone();

    let mut local_palettes: Vec<Option<GifPalette>> = vec![None; shots.len()];
    let mut lzw_table = vec![(LZW_EMPTY_KEY, 0u16); LZW_HASH_SIZE];
    let w = clip.width as usize;
    let h = clip.height as usize;
    let mut temp_canvas = vec![0u8; w * h * 3];
    let mut full_buf = Vec::new();
    let mut err_cur = Vec::new();
    let mut err_next = Vec::new();

    for (si, shot) in shots.iter().enumerate() {
        if si == primary_idx {
            continue;
        }
        let unique_shot_frames = shot
            .clone()
            .filter(|&fi| fi == 0 || clip.frame_refs[fi] != clip.frame_refs[fi - 1])
            .count();
        if unique_shot_frames == 0 {
            continue;
        }

        let samples = sample_shot_colors(clip, shot, srgb_lut);
        let gct_err = palette_distortion_on_samples(&gct, &samples);
        let lct_err = palette_distortion_on_samples(&shot_palettes[si], &samples);

        // Estimate LZW bytes on the shot's representative first frame.
        // `gct.exact` only guarantees exactness for `primary_idx`, so secondary
        // shots evaluating the GCT must always use the lossy nearest-color path.
        let rep_rgb = clip.frame_rgb(shot.start);
        let gct_sub = encode_lossy_frame(
            rep_rgb,
            None,
            &mut temp_canvas,
            w,
            h,
            &mut gct,
            srgb_lut,
            true,
            &mut full_buf,
            &mut err_cur,
            &mut err_next,
        );
        let gct_lzw_bytes = lzw_encoded_len(&gct_sub.pixels, gct.min_code_size, &mut lzw_table);

        let lct_pal = &mut shot_palettes[si];
        let lct_sub = if lct_pal.exact {
            encode_exact_frame(rep_rgb, &mut temp_canvas, w, h, lct_pal, true)
        } else {
            encode_lossy_frame(
                rep_rgb,
                None,
                &mut temp_canvas,
                w,
                h,
                lct_pal,
                srgb_lut,
                true,
                &mut full_buf,
                &mut err_cur,
                &mut err_next,
            )
        };
        let lct_lzw_bytes = lzw_encoded_len(&lct_sub.pixels, lct_pal.min_code_size, &mut lzw_table);

        let shot_len = shot.len() as f64;
        // GIF89a embeds an LCT on every non-hold frame that uses it.
        let lct_table_bytes = (lct_pal.table_size * 3) as f64 * unique_shot_frames as f64;
        let err_weight = RD_LAMBDA_BYTES_PER_ERR * shot_len;
        let gct_cost = gct_lzw_bytes as f64 * shot_len.min(4.0) + gct_err * err_weight;
        let lct_cost =
            lct_table_bytes + lct_lzw_bytes as f64 * shot_len.min(4.0) + lct_err * err_weight;

        if lct_cost < gct_cost {
            lct_pal.clear_cache();
            local_palettes[si] = Some(lct_pal.clone());
        }
    }

    gct.clear_cache();
    (gct, primary_idx, shots, local_palettes)
}

fn write_gif_header(out: &mut impl Write, width: u16, height: u16, gct: &GifPalette) -> Result<()> {
    out.write_all(b"GIF89a")?;
    out.write_all(&width.to_le_bytes())?;
    out.write_all(&height.to_le_bytes())?;
    let packed = 0x80 | (7 << 4) | gct.size_bits;
    out.write_all(&[packed, 0x00, 0x00])?;
    gct.write_table_bytes(out)?;
    out.write_all(&NETSCAPE_LOOP_EXT)?;
    Ok(())
}

fn write_gif_frame(
    out: &mut impl Write,
    sub: &EncodedSubFrame,
    delay_cs: u16,
    palette: &GifPalette,
    use_local_palette: bool,
    lzw_table: &mut [(u32, u16)],
    lzw_buf: &mut Vec<u8>,
) -> Result<()> {
    // Graphic Control Extension: disposal = Keep (1), optional transparent index.
    let gce_packed = (1u8 << 2) | u8::from(sub.has_trans);
    let gce_trans = if sub.has_trans { palette.trans_idx } else { 0 };
    out.write_all(&[0x21, 0xF9, 0x04, gce_packed])?;
    out.write_all(&delay_cs.to_le_bytes())?;
    out.write_all(&[gce_trans, 0x00])?;

    // Image Descriptor.
    out.write_all(&[0x2C])?;
    out.write_all(&sub.left.to_le_bytes())?;
    out.write_all(&sub.top.to_le_bytes())?;
    out.write_all(&sub.width.to_le_bytes())?;
    out.write_all(&sub.height.to_le_bytes())?;
    if use_local_palette {
        out.write_all(&[0x80 | palette.size_bits])?;
        palette.write_table_bytes(out)?;
    } else {
        out.write_all(&[0x00])?;
    }

    lzw_buf.clear();
    lzw_encode_to_sink(&sub.pixels, palette.min_code_size, lzw_table, lzw_buf);
    out.write_all(lzw_buf)?;
    Ok(())
}

fn encode_gif_frames(
    path: &Path,
    width: u16,
    height: u16,
    fps: u32,
    frames: Vec<RgbaImage>,
) -> Result<()> {
    if width == 0 || height == 0 {
        bail!("GIF dimensions must be non-zero");
    }
    if frames.is_empty() {
        bail!("Cannot export GIF with zero frames");
    }

    let srgb_lut = build_srgb_lut();
    let clip = FlattenedClip::from_rgba_frames(width, height, frames);
    let (mut gct, primary_idx, shots, mut local_palettes) = plan_palettes(&clip, &srgb_lut);

    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    write_gif_header(&mut writer, width, height, &gct)?;

    let w = width as usize;
    let h = height as usize;
    let mut canvas_rgb = vec![0u8; w * h * 3];
    let mut lzw_table = vec![(LZW_EMPTY_KEY, 0u16); LZW_HASH_SIZE];
    let mut lzw_buf = Vec::with_capacity(4096);
    let mut full_indices_buf = Vec::new();
    let mut err_cur = Vec::new();
    let mut err_next = Vec::new();

    for (shot_idx, shot) in shots.iter().enumerate() {
        let use_local = local_palettes[shot_idx].is_some();
        for frame_idx in shot.clone() {
            let is_first = frame_idx == 0;
            let same_as_prev =
                !is_first && clip.frame_refs[frame_idx] == clip.frame_refs[frame_idx - 1];
            let delay = frame_delay_cs(frame_idx, fps);

            if same_as_prev {
                // Pure 1×1 transparent hold frames always reuse the GCT so we
                // never pay to re-embed a Local Color Table for a no-op frame.
                let sub = EncodedSubFrame {
                    left: 0,
                    top: 0,
                    width: 1,
                    height: 1,
                    has_trans: true,
                    pixels: vec![gct.trans_idx],
                };
                write_gif_frame(
                    &mut writer,
                    &sub,
                    delay,
                    &gct,
                    false,
                    &mut lzw_table,
                    &mut lzw_buf,
                )?;
                continue;
            }

            let frame_rgb = clip.frame_rgb(frame_idx);
            let next_rgb =
                (frame_idx + 1 < clip.frame_refs.len()).then(|| clip.frame_rgb(frame_idx + 1));
            let active_palette = if use_local {
                local_palettes[shot_idx].as_mut().unwrap()
            } else {
                &mut gct
            };
            // `gct.exact` only guarantees exactness for `primary_idx` (which
            // also covers the full-clip exact path where `shots.len() == 1`).
            let use_exact = active_palette.exact && (use_local || shot_idx == primary_idx);
            let mut sub = if use_exact {
                encode_exact_frame(frame_rgb, &mut canvas_rgb, w, h, active_palette, is_first)
            } else {
                encode_lossy_frame(
                    frame_rgb,
                    next_rgb,
                    &mut canvas_rgb,
                    w,
                    h,
                    active_palette,
                    &srgb_lut,
                    is_first,
                    &mut full_indices_buf,
                    &mut err_cur,
                    &mut err_next,
                )
            };

            let is_pure_hold = use_local
                && sub.has_trans
                && sub.width == 1
                && sub.height == 1
                && sub.pixels.len() == 1
                && sub.pixels[0] == active_palette.trans_idx;
            if is_pure_hold {
                sub.pixels[0] = gct.trans_idx;
                write_gif_frame(
                    &mut writer,
                    &sub,
                    delay,
                    &gct,
                    false,
                    &mut lzw_table,
                    &mut lzw_buf,
                )?;
            } else {
                write_gif_frame(
                    &mut writer,
                    &sub,
                    delay,
                    active_palette,
                    use_local,
                    &mut lzw_table,
                    &mut lzw_buf,
                )?;
            }
        }
    }

    writer.write_all(&[0x3B])?;
    writer.flush()?;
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
        bail!(
            "Refusing to overwrite existing output {}",
            output_path.display()
        );
    }
    let width = story.output_width;
    let height = story.output_height;
    if width == 0 || height == 0 {
        bail!("GIF dimensions must be non-zero");
    }
    if width > u16::MAX as u32 || height > u16::MAX as u32 {
        bail!("GIF dimensions exceed 65535");
    }

    let (mut processed, effective_fps) = resample_for_gif(frames, story.fps);
    // Flatten input RGBA onto opaque black before crossfading so transparent
    // background RGB values never leak into loop transitions.
    for img in &mut processed {
        flatten_rgba_image_in_place(img);
    }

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

    encode_gif_frames(
        temp.path(),
        width as u16,
        height as u16,
        effective_fps,
        processed,
    )?;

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
    use color_quant::NeuQuant;
    use gif::{ColorOutput, DecodeOptions, DisposalMethod, Encoder, Frame, Repeat};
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

    #[derive(Debug)]
    struct DecodedFrameMeta {
        left: u16,
        top: u16,
        width: u16,
        height: u16,
        delay: u16,
        dispose: DisposalMethod,
        transparent: Option<u8>,
        has_local_palette: bool,
    }

    fn decode_gif_meta(path: &Path) -> Vec<DecodedFrameMeta> {
        let file = File::open(path).unwrap();
        let mut decoder = DecodeOptions::new().read_info(file).unwrap();
        let mut metas = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            metas.push(DecodedFrameMeta {
                left: frame.left,
                top: frame.top,
                width: frame.width,
                height: frame.height,
                delay: frame.delay,
                dispose: frame.dispose,
                transparent: frame.transparent,
                has_local_palette: frame.palette.is_some(),
            });
        }
        metas
    }

    /// Reconstructs full-canvas RGB frames exactly as a GIF89a viewer does,
    /// honoring `DisposalMethod::Keep`, sub-rect offsets, and transparency.
    fn decode_gif_composited_rgb(path: &Path) -> Vec<Vec<[u8; 3]>> {
        let file = File::open(path).unwrap();
        let mut opts = DecodeOptions::new();
        opts.set_color_output(ColorOutput::RGBA);
        let mut decoder = opts.read_info(file).unwrap();
        let w = decoder.width() as usize;
        let h = decoder.height() as usize;
        let mut canvas = vec![[0u8; 3]; w * h];
        let mut out = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            let left = frame.left as usize;
            let top = frame.top as usize;
            let fw = frame.width as usize;
            let fh = frame.height as usize;
            for fy in 0..fh {
                for fx in 0..fw {
                    let s = (fy * fw + fx) * 4;
                    let a = frame.buffer[s + 3];
                    if a > 0 {
                        canvas[(top + fy) * w + (left + fx)] =
                            [frame.buffer[s], frame.buffer[s + 1], frame.buffer[s + 2]];
                    }
                }
            }
            out.push(canvas.clone());
        }
        out
    }

    fn encode_legacy_neuquant_gif(
        path: &Path,
        width: u16,
        height: u16,
        fps: u32,
        frames: &[RgbaImage],
    ) {
        let file = File::create(path).unwrap();
        let mut encoder = Encoder::new(BufWriter::new(file), width, height, &[]).unwrap();
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for (idx, img) in frames.iter().enumerate() {
            let raw = img.as_raw();
            let nq = NeuQuant::new(10, 256, raw);
            let palette = nq.color_map_rgb();
            let indices: Vec<u8> = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| nq.index_of(px) as u8)
                .collect();
            let mut frame = Frame::from_indexed_pixels(width, height, indices, None);
            frame.palette = Some(palette);
            frame.delay = frame_delay_cs(idx, fps);
            encoder.write_frame(&frame).unwrap();
        }
    }

    fn test_story(
        width: u32,
        height: u32,
        fps: u32,
        duration_ms: u64,
        loop_crossfade_ms: Option<u32>,
    ) -> CompiledStory {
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
                width: Some(width),
                height: Some(height),
                loop_crossfade_ms,
                ..Default::default()
            },
            matting: None,
        };
        let info = VideoInfo {
            width,
            height,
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
            assert_eq!(
                resampled[0].get_pixel(0, 0)[0],
                0,
                "first frame preserved for fps={fps}"
            );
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
        let story = test_story(4, 4, 60, 1000, Some(200));
        let frames = (0..60)
            .map(|i| RgbaImage::from_pixel(4, 4, Rgba([(i * 4) as u8, 96, 160, 255])))
            .collect();

        let report = render_gif_frames(&story, frames, &out).unwrap();
        assert_eq!(report.fps, 50);
        assert_eq!(report.frames, 50);
        assert_eq!(report.story_frames, 60);

        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        assert!(bytes
            .windows(NETSCAPE_LOOP_EXT.len())
            .any(|w| w == NETSCAPE_LOOP_EXT));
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
            assert_eq!(
                bytes.last().copied(),
                Some(0x3B),
                "GIF trailer missing for fps={fps}"
            );

            let delays = decode_gif_delays(&out);
            assert_eq!(delays.len(), frame_count, "fps={fps}");
            assert_eq!(
                &delays[..expected_prefix.len()],
                expected_prefix.as_slice(),
                "fps={fps}"
            );
            let total_cs: u64 = delays.into_iter().map(u64::from).sum();
            assert_eq!(total_cs, 100, "1s clip at fps={fps}");
        }
    }

    #[test]
    fn exact_palette_clip_is_lossless_and_uses_single_global_table() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("ui_exact.gif");
        let palette = [
            Rgba([24, 28, 36, 255]),
            Rgba([220, 230, 240, 255]),
            Rgba([88, 166, 255, 255]),
            Rgba([63, 185, 80, 255]),
            Rgba([248, 81, 73, 255]),
        ];

        let mut frames = Vec::new();
        for f in 0..4 {
            let mut img = RgbaImage::from_pixel(32, 16, palette[0]);
            for y in 2..6 {
                for x in 2..20 {
                    img.put_pixel(x, y, palette[1]);
                }
            }
            for y in 8..12 {
                let start = 2 + f * 4;
                for x in start..start + 6 {
                    img.put_pixel(x, y, palette[2 + (f as usize % 3)]);
                }
            }
            frames.push(img);
        }

        encode_gif_frames(&out, 32, 16, 10, frames.clone()).unwrap();

        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 4);
        assert!(
            metas.iter().all(|m| !m.has_local_palette),
            "exact clip should share GCT"
        );
        assert!(metas.iter().all(|m| m.dispose == DisposalMethod::Keep));

        let decoded = decode_gif_composited_rgb(&out);
        for (fi, (src, dec)) in frames.iter().zip(&decoded).enumerate() {
            for y in 0..16u32 {
                for x in 0..32u32 {
                    let p = src.get_pixel(x, y);
                    assert_eq!(
                        dec[(y * 32 + x) as usize],
                        [p[0], p[1], p[2]],
                        "mismatch at frame={fi} ({x},{y})"
                    );
                }
            }
        }
    }

    #[test]
    fn dirty_rect_cropping_and_interframe_transparency_shrink_updates() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("delta.gif");

        let mut f0 = RgbaImage::from_pixel(64, 48, Rgba([20, 24, 30, 255]));
        for y in 0..48 {
            f0.put_pixel(0, y, Rgba([40, 44, 52, 255]));
        }
        let mut f1 = f0.clone();
        for y in 20..24 {
            for x in 30..36 {
                f1.put_pixel(x, y, Rgba([255, 180, 40, 255]));
            }
        }
        let mut f2 = f1.clone();
        f2.put_pixel(32, 22, Rgba([80, 220, 120, 255]));

        encode_gif_frames(&out, 64, 48, 10, vec![f0.clone(), f1.clone(), f2.clone()]).unwrap();
        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 3);
        assert_eq!((metas[0].width, metas[0].height), (64, 48));
        assert_eq!(metas[0].transparent, None);

        assert_eq!(metas[1].dispose, DisposalMethod::Keep);
        assert_eq!(
            (metas[1].left, metas[1].top, metas[1].width, metas[1].height),
            (30, 20, 6, 4)
        );

        assert_eq!(metas[2].dispose, DisposalMethod::Keep);
        assert_eq!(
            (metas[2].left, metas[2].top, metas[2].width, metas[2].height),
            (32, 22, 1, 1)
        );

        let decoded = decode_gif_composited_rgb(&out);
        for (src, dec) in [&f0, &f1, &f2].into_iter().zip(&decoded) {
            for y in 0..48u32 {
                for x in 0..64u32 {
                    let p = src.get_pixel(x, y);
                    assert_eq!(dec[(y * 64 + x) as usize], [p[0], p[1], p[2]]);
                }
            }
        }
    }

    #[test]
    fn repeated_frames_emit_minimal_transparent_holds() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("holds.gif");
        let base = RgbaImage::from_pixel(40, 30, Rgba([18, 52, 86, 255]));
        encode_gif_frames(&out, 40, 30, 20, vec![base; 10]).unwrap();

        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 10);
        assert_eq!((metas[0].width, metas[0].height), (40, 30));
        for m in &metas[1..] {
            assert_eq!(m.dispose, DisposalMethod::Keep);
            assert!(m.transparent.is_some());
            assert_eq!((m.width, m.height), (1, 1));
            assert_eq!(m.delay, 5);
        }
    }

    #[test]
    fn scene_change_selects_local_color_table_when_rd_favors_it() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("scenes.gif");

        let make_gradient = |r_base: u8, g_base: u8, b_base: u8, shift: u8| {
            let mut img = RgbaImage::new(32, 32);
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let r = r_base.saturating_add(((x * 6) as u8).wrapping_add(shift));
                    let g = g_base.saturating_add((y * 4) as u8);
                    let b = b_base.saturating_add(((x + y) * 3) as u8);
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            img
        };

        // Shot 0 (primary, 6 frames): cool blue gradients.
        let mut frames = Vec::new();
        for i in 0..6u8 {
            frames.push(make_gradient(0, 20, 120, i * 4));
        }
        // Shot 1 (secondary, 3 frames): warm red/yellow gradients (>255 total colors).
        for i in 0..3u8 {
            frames.push(make_gradient(120, 20, 0, i * 4));
        }

        encode_gif_frames(&out, 32, 32, 10, frames.clone()).unwrap();
        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 9);
        assert!(
            metas[..6].iter().all(|m| !m.has_local_palette),
            "primary shot uses GCT"
        );
        assert!(
            metas[6..].iter().any(|m| m.has_local_palette),
            "contrasting secondary shot should emit an LCT"
        );

        let decoded = decode_gif_composited_rgb(&out);
        // Verify secondary shot stayed warm red rather than collapsing into blue GCT.
        let last_px = decoded[8][16 * 32 + 16];
        assert!(
            last_px[0] > last_px[2] + 60,
            "secondary shot lost warm hue: {last_px:?}"
        );
    }

    #[test]
    fn rgba_transparency_flattens_over_opaque_black_before_crossfade() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("rgba_alpha.gif");
        let story = test_story(4, 4, 10, 1000, Some(200));

        let mut frames = Vec::new();
        for i in 0..10 {
            let mut img = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 0])); // fully transparent with red RGB
            img.put_pixel(1, 0, Rgba([200, 100, 50, 128])); // semi-transparent
            img.put_pixel(2, 0, Rgba([40, 180, 240, 255])); // opaque
            if i >= 5 {
                img.put_pixel(0, 0, Rgba([0, 200, 0, 255]));
            }
            frames.push(img);
        }

        render_gif_frames(&story, frames, &out).unwrap();
        let decoded = decode_gif_composited_rgb(&out);
        assert_eq!(decoded.len(), 10);

        // Frame 0: alpha=0 flattened to black (no red leak), alpha=128 blended over black, alpha=255 preserved.
        assert_eq!(decoded[0][0], [0, 0, 0]);
        assert_eq!(decoded[0][1], [100, 50, 25]);
        assert_eq!(decoded[0][2], [40, 180, 240]);

        // Crossfaded tail frame (index 9) blends green (0,200,0) toward black (0,0,0), never red.
        let tail_px = decoded[9][0];
        assert_eq!(
            tail_px[0], 0,
            "hidden RGB behind alpha=0 leaked into crossfade: {tail_px:?}"
        );
        assert!(
            tail_px[1] < 20,
            "tail frame should fade to head black: {tail_px:?}"
        );
    }

    #[test]
    fn loop_crossfade_blends_tail_toward_head_and_emits_netscape_loop() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("xfade.gif");
        let story = test_story(8, 8, 10, 1000, Some(300));

        let mut frames = Vec::new();
        for i in 0..10 {
            let color = if i < 5 {
                Rgba([20, 40, 220, 255])
            } else {
                Rgba([220, 40, 20, 255])
            };
            frames.push(RgbaImage::from_pixel(8, 8, color));
        }

        render_gif_frames(&story, frames, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(
            bytes
                .windows(NETSCAPE_LOOP_EXT.len())
                .any(|w| w == NETSCAPE_LOOP_EXT),
            "NETSCAPE2.0 infinite loop extension missing"
        );

        let decoded = decode_gif_composited_rgb(&out);
        assert_eq!(decoded.len(), 10);
        let head = decoded[0][0];
        let mid_tail = decoded[7][0];
        let last_tail = decoded[9][0];
        assert!(
            head[2] > 180 && head[0] < 60,
            "unexpected head color: {head:?}"
        );
        assert!(
            mid_tail[0] > 60 && mid_tail[2] > 60,
            "mid crossfade should blend red and blue: {mid_tail:?}"
        );
        assert!(
            last_tail[2] > 180 && last_tail[0] < 60,
            "end of crossfade should reach head: {last_tail:?}"
        );
    }

    #[test]
    fn adaptive_lzw_roundtrips_and_clears_when_dictionary_stagnates() {
        // Verify exact roundtrip across all valid GIF min_code_size values.
        let mut table = vec![(LZW_EMPTY_KEY, 0u16); LZW_HASH_SIZE];
        for min_bits in 2u8..=8 {
            let max_sym = 1usize << min_bits;
            let mut input = Vec::with_capacity(30_000);
            // Regime 1: long structured pattern that fills the dictionary with low bit rate.
            for i in 0..18_000usize {
                let block = (i / 96) % 16;
                let sym = ((i * 5 + block * 13 + (i % 7)) % max_sym) as u8;
                input.push(sym);
            }
            // Regime 2: pseudo-random noise to trigger adaptive dictionary clears.
            let mut state = 0x1234_5678_9ABC_DEF0u64;
            for _ in 0..12_000 {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                input.push(((state >> 33) as usize % max_sym) as u8);
            }

            let mut encoded = Vec::new();
            let clears = lzw_encode_to_sink(&input, min_bits, &mut table, &mut encoded);
            if min_bits == 8 {
                assert!(
                    clears > 0,
                    "expected adaptive LZW clear on regime change for min_bits=8 (clears={clears})"
                );
            }

            // Wrap in minimal valid GIF89a and decode with `gif` crate.
            let dir = tempfile::tempdir().unwrap();
            let gif_path = dir.path().join(format!("lzw_{min_bits}.gif"));
            let w = 100u16;
            let h = 300u16;
            assert_eq!((w as usize) * (h as usize), input.len());

            let mut g = Vec::new();
            g.extend_from_slice(b"GIF89a");
            g.extend_from_slice(&w.to_le_bytes());
            g.extend_from_slice(&h.to_le_bytes());
            let size_bits = min_bits - 1;
            g.extend_from_slice(&[0x80 | (7 << 4) | size_bits, 0, 0]);
            for i in 0..max_sym {
                g.extend_from_slice(&[i as u8, i as u8, i as u8]);
            }
            g.extend_from_slice(&[0x2C, 0, 0, 0, 0]);
            g.extend_from_slice(&w.to_le_bytes());
            g.extend_from_slice(&h.to_le_bytes());
            g.push(0x00);
            g.extend_from_slice(&encoded);
            g.push(0x3B);
            std::fs::write(&gif_path, &g).unwrap();

            let file = File::open(&gif_path).unwrap();
            let mut decoder = DecodeOptions::new().read_info(file).unwrap();
            let frame = decoder.read_next_frame().unwrap().unwrap();
            assert_eq!(
                &*frame.buffer,
                input.as_slice(),
                "LZW roundtrip failed for min_bits={min_bits}"
            );
        }
    }

    #[test]
    fn optimized_encoder_drastically_reduces_ui_recording_size() {
        let dir = tempfile::tempdir().unwrap();
        let opt_path = dir.path().join("opt.gif");
        let legacy_path = dir.path().join("legacy.gif");

        let (w, h) = (320u32, 180u32);
        let mut base = RgbaImage::from_pixel(w, h, Rgba([22, 27, 34, 255]));
        // Draw sidebar, header, and static UI chrome.
        for y in 0..24 {
            for x in 0..w {
                base.put_pixel(x, y, Rgba([33, 38, 45, 255]));
            }
        }
        for y in 24..h {
            for x in 0..72 {
                base.put_pixel(x, y, Rgba([28, 33, 40, 255]));
            }
        }
        for y in 40..150 {
            for x in 96..296 {
                let shade = ((x + y) % 16) as u8;
                base.put_pixel(x, y, Rgba([36 + shade, 42 + shade, 52 + shade, 255]));
            }
        }

        let mut frames = Vec::with_capacity(40);
        for i in 0..40u32 {
            let mut img = base.clone();
            // Simulate a small cursor/button update across frames with static holds.
            let cx = 100 + (i / 3) * 10;
            let cy = 60 + (i / 6) * 8;
            for y in cy..(cy + 10).min(h) {
                for x in cx..(cx + 12).min(w) {
                    img.put_pixel(x, y, Rgba([88, 166, 255, 255]));
                }
            }
            frames.push(img);
        }

        encode_gif_frames(&opt_path, w as u16, h as u16, 20, frames.clone()).unwrap();
        encode_legacy_neuquant_gif(&legacy_path, w as u16, h as u16, 20, &frames);

        let opt_bytes = std::fs::metadata(&opt_path).unwrap().len();
        let legacy_bytes = std::fs::metadata(&legacy_path).unwrap().len();
        eprintln!(
            "UI recording benchmark (320x180, 40 frames): opt={opt_bytes}B legacy={legacy_bytes}B ({:.1}x smaller)",
            legacy_bytes as f64 / opt_bytes.max(1) as f64
        );
        assert!(
            opt_bytes * 4 < legacy_bytes,
            "expected >4x size reduction on UI recording: opt={opt_bytes}B legacy={legacy_bytes}B"
        );
    }

    #[test]
    fn high_color_ui_demo_achieves_large_reduction_over_legacy_neuquant() {
        let dir = tempfile::tempdir().unwrap();
        let opt_path = dir.path().join("opt_hc.gif");
        let legacy_path = dir.path().join("legacy_hc.gif");

        let (w, h) = (320u32, 180u32);
        // Build a rich >255-color backdrop simulating a desktop studio recording.
        let mut base = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let r = (24 + (x * 48) / w) as u8;
                let g = (28 + (y * 56) / h) as u8;
                let b = (42 + ((x + y) * 64) / (w + h)) as u8;
                base.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        // Static UI panel inside backdrop.
        for y in 24..156 {
            for x in 32..288 {
                let r = (20 + (y % 20)) as u8;
                let g = (24 + (x % 16)) as u8;
                base.put_pixel(x, y, Rgba([r, g, 36, 255]));
            }
        }

        let mut frames = Vec::with_capacity(40);
        for i in 0..40u32 {
            let mut img = base.clone();
            let bx = 48 + (i / 2) * 8;
            let by = 48 + (i / 5) * 6;
            for y in by..(by + 14).min(150) {
                for x in bx..(bx + 28).min(280) {
                    img.put_pixel(x, y, Rgba([88, 166, 255, 255]));
                }
            }
            frames.push(img);
        }

        encode_gif_frames(&opt_path, w as u16, h as u16, 20, frames.clone()).unwrap();
        encode_legacy_neuquant_gif(&legacy_path, w as u16, h as u16, 20, &frames);

        let opt_bytes = std::fs::metadata(&opt_path).unwrap().len();
        let legacy_bytes = std::fs::metadata(&legacy_path).unwrap().len();
        eprintln!(
            "High-color UI benchmark (320x180, 40 frames): opt={opt_bytes}B legacy={legacy_bytes}B ({:.1}x smaller)",
            legacy_bytes as f64 / opt_bytes.max(1) as f64
        );
        assert!(
            opt_bytes * 4 < legacy_bytes,
            "expected >4x size reduction on high-color UI demo: opt={opt_bytes}B legacy={legacy_bytes}B"
        );
    }

    #[test]
    fn secondary_shot_sharing_colors_reuses_global_table() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shared_gct.gif");
        let make_theme = |accent: [u8; 3], shift: u32| {
            let mut img = RgbaImage::new(32, 32);
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let r = (20 + (x * 4 + shift) % 100) as u8;
                    let g = (24 + (y * 4) % 100) as u8;
                    let b = (36 + ((x + y) * 3) % 100) as u8;
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            for y in 12..20 {
                for x in 12..20 {
                    img.put_pixel(x, y, Rgba([accent[0], accent[1], accent[2], 255]));
                }
            }
            img
        };

        let mut frames = Vec::new();
        for i in 0..6u32 {
            frames.push(make_theme([88, 166, 255], i * 2));
        }
        // Subtle variation using essentially the same color distribution.
        for i in 0..3u32 {
            frames.push(make_theme([90, 168, 252], i * 2));
        }

        encode_gif_frames(&out, 32, 32, 10, frames).unwrap();
        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 9);
        assert!(
            metas.iter().all(|m| !m.has_local_palette),
            "similar secondary shot should reuse the GCT"
        );
    }

    #[test]
    fn single_color_and_single_frame_clips_encode_valid_gif() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("single.gif");
        let frame = RgbaImage::from_pixel(5, 7, Rgba([12, 34, 56, 255]));
        encode_gif_frames(&out, 5, 7, 15, vec![frame]).unwrap();

        let decoded = decode_gif_composited_rgb(&out);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].len(), 35);
        assert!(decoded[0].iter().all(|&p| p == [12, 34, 56]));
    }

    /// Strict GIF89a LZW decoder that enforces exact `code_size` increments and
    /// fails immediately if `eoi_code` is truncated or read at the wrong width.
    fn strict_lzw_decode(encoded: &[u8], expected_min_bits: u8) -> Vec<u8> {
        let min_bits = encoded[0];
        assert_eq!(min_bits, expected_min_bits.max(2));
        let mut bitstream = Vec::new();
        let mut pos = 1usize;
        while pos < encoded.len() {
            let block_len = encoded[pos] as usize;
            pos += 1;
            if block_len == 0 {
                break;
            }
            bitstream.extend_from_slice(&encoded[pos..pos + block_len]);
            pos += block_len;
        }
        assert_eq!(pos, encoded.len(), "trailing bytes after block terminator");

        let total_bits = bitstream.len() * 8;
        let mut bit_pos = 0usize;
        let read_code = |pos: &mut usize, width: u8| -> u16 {
            assert!(
                *pos + width as usize <= total_bits,
                "EOF reading {width}-bit code at bitpos {pos}, only {} bits left",
                total_bits.saturating_sub(*pos)
            );
            let mut val = 0u16;
            for b in 0..width as usize {
                let idx = *pos + b;
                let bit = (bitstream[idx / 8] >> (idx % 8)) & 1;
                val |= u16::from(bit) << b;
            }
            *pos += width as usize;
            val
        };

        let clear_code = 1u16 << min_bits;
        let eoi_code = clear_code + 1;
        let mut code_size = min_bits + 1;
        let mut dict: Vec<Vec<u8>> = (0..clear_code).map(|i| vec![i as u8]).collect();
        dict.push(Vec::new()); // clear
        dict.push(Vec::new()); // eoi

        let mut out = Vec::new();
        let mut prev: Option<Vec<u8>> = None;
        let mut saw_eoi = false;

        while bit_pos + code_size as usize <= total_bits {
            let code = read_code(&mut bit_pos, code_size);
            if code == clear_code {
                code_size = min_bits + 1;
                dict.truncate(eoi_code as usize + 1);
                prev = None;
                continue;
            }
            if code == eoi_code {
                saw_eoi = true;
                break;
            }

            let entry = if (code as usize) < dict.len() {
                dict[code as usize].clone()
            } else if code as usize == dict.len() {
                let p = prev.as_ref().expect("kwkwk without prev");
                let mut e = p.clone();
                e.push(p[0]);
                e
            } else {
                panic!("invalid LZW code {code} (dict len {})", dict.len());
            };
            out.extend_from_slice(&entry);

            if let Some(p) = prev.take() {
                if dict.len() < LZW_MAX_TABLE {
                    let mut new_entry = p;
                    new_entry.push(entry[0]);
                    dict.push(new_entry);
                    if dict.len() >= (1usize << code_size) && code_size < LZW_MAX_BITS {
                        code_size += 1;
                    }
                }
            }
            prev = Some(entry);
        }

        assert!(saw_eoi, "strict LZW stream missing EOI code");
        // Verify remaining padding bits are zero.
        assert!(
            total_bits - bit_pos < 8,
            "unexpected extra bytes remaining after EOI: {} bits",
            total_bits - bit_pos
        );
        out
    }

    #[test]
    fn lzw_increments_code_size_before_eoi_at_exact_power_of_two_boundary() {
        let mut table = vec![(LZW_EMPTY_KEY, 0u16); LZW_HASH_SIZE];
        let mut hits = 0usize;

        for (min_bits, len) in [(2u8, 14usize), (4, 319), (5, 245), (7, 127)] {
            let max_sym = 1usize << min_bits;
            let input: Vec<u8> = (0..len).map(|i| (i % max_sym) as u8).collect();
            let mut encoded = Vec::new();
            lzw_encode_to_sink(&input, min_bits, &mut table, &mut encoded);
            let decoded = strict_lzw_decode(&encoded, min_bits);
            assert_eq!(decoded, input, "min_bits={min_bits} len={len}");
            hits += 1;
        }
        assert_eq!(hits, 4);

        // Sweep lengths for min_bits=2..=5 with distinct repeating runs that
        // regularly land on `next_code == (1 << code_size)` on the final pixel.
        for min_bits in 2u8..=5 {
            let max_sym = 1usize << min_bits;
            for len in 1..=260 {
                let input: Vec<u8> = (0..len)
                    .map(|i| ((i * 3 + i / max_sym) % max_sym) as u8)
                    .collect();
                let mut encoded = Vec::new();
                lzw_encode_to_sink(&input, min_bits, &mut table, &mut encoded);
                let decoded = strict_lzw_decode(&encoded, min_bits);
                assert_eq!(decoded, input, "sweep min_bits={min_bits} len={len}");
            }
        }
    }

    #[test]
    fn secondary_shot_with_exact_primary_gct_preserves_colors_and_canvas_sync() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("exact_gct_secondary.gif");

        // Primary shot (8 frames): exact 2-color palette (dark blue index 0, bright white index 1).
        let dark_blue = Rgba([10, 20, 80, 255]);
        let bright_white = Rgba([248, 250, 252, 255]);
        let mut primary = RgbaImage::from_pixel(32, 32, dark_blue);
        for y in 0..32u32 {
            for x in 0..15u32 {
                primary.put_pixel(x, y, bright_white);
            }
        }

        // Secondary shot (2 frames): >255 bright near-white gradient colors
        // absent from the primary exact map.
        let make_bright_gradient = |shift: u8| {
            let mut img = RgbaImage::new(32, 32);
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let r = 224 + ((x + u32::from(shift)) % 32) as u8;
                    let g = 224 + ((y + u32::from(shift)) % 32) as u8;
                    let b = 224 + ((x + y) % 32) as u8;
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            img
        };

        let mut frames = Vec::new();
        for _ in 0..8 {
            frames.push(primary.clone());
        }
        let sec0 = make_bright_gradient(0);
        let sec1 = make_bright_gradient(1);
        frames.push(sec0.clone());
        frames.push(sec1.clone());
        // Return to exact primary frame to ensure `canvas_rgb` stayed synced.
        frames.push(primary.clone());

        // Also assert directly that `plan_palettes` assigns `gct.exact == true`
        // for the primary shot and reuses that GCT for the near-white secondary shot.
        let srgb_lut = build_srgb_lut();
        let clip = FlattenedClip::from_rgba_frames(32, 32, frames.clone());
        let (gct, primary_idx, shots, local) = plan_palettes(&clip, &srgb_lut);
        assert!(gct.exact, "primary shot should produce an exact GCT");
        assert_eq!(primary_idx, 0);
        assert!(shots.len() >= 2, "expected distinct secondary shot");
        assert!(
            local[1].is_none(),
            "near-white secondary shot should reuse the exact primary GCT"
        );

        encode_gif_frames(&out, 32, 32, 10, frames.clone()).unwrap();
        let decoded = decode_gif_composited_rgb(&out);
        assert_eq!(decoded.len(), 11);

        // Secondary shot must remain bright white/light grey, never index-0 dark blue.
        for fi in [8usize, 9usize] {
            let dark_pixels = decoded[fi]
                .iter()
                .filter(|&&p| p[0] < 100 && p[1] < 100 && p[2] < 120)
                .count();
            assert_eq!(
                dark_pixels, 0,
                "secondary shot frame {fi} collapsed {dark_pixels} pixels to dark blue"
            );
        }

        // Returning to primary shot must reproduce the exact primary frame.
        for y in 0..32u32 {
            for x in 0..32u32 {
                let p = primary.get_pixel(x, y);
                assert_eq!(
                    decoded[10][(y * 32 + x) as usize],
                    [p[0], p[1], p[2]],
                    "canvas_rgb desynced at ({x},{y}) after secondary shot"
                );
            }
        }
    }

    #[test]
    fn lct_shot_hold_frames_reuse_gct_instead_of_repeating_local_table() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("lct_holds.gif");

        let make_gradient = |r_base: u8, g_base: u8, b_base: u8, shift: u8| {
            let mut img = RgbaImage::new(32, 32);
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let r = r_base.saturating_add(((x * 6) as u8).wrapping_add(shift));
                    let g = g_base.saturating_add((y * 4) as u8);
                    let b = b_base.saturating_add(((x + y) * 3) as u8);
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            img
        };

        // Primary shot (6 frames): cool blue gradients.
        let mut frames = Vec::new();
        for i in 0..6u8 {
            frames.push(make_gradient(0, 20, 120, i * 4));
        }
        // Secondary shot (5 frames): 2 unique warm red frames with repeated holds.
        let red0 = make_gradient(120, 20, 0, 0);
        let red1 = make_gradient(120, 20, 0, 8);
        frames.push(red0.clone());
        frames.push(red0.clone());
        frames.push(red0);
        frames.push(red1.clone());
        frames.push(red1);

        encode_gif_frames(&out, 32, 32, 10, frames).unwrap();
        let metas = decode_gif_meta(&out);
        assert_eq!(metas.len(), 11);
        assert!(
            metas[6].has_local_palette,
            "first unique warm frame uses LCT"
        );
        assert!(
            !metas[7].has_local_palette && !metas[8].has_local_palette,
            "hold frames must reuse GCT instead of re-embedding LCT"
        );
        assert_eq!((metas[7].width, metas[7].height), (1, 1));
        assert!(
            metas[9].has_local_palette,
            "second unique warm frame uses LCT"
        );
        assert!(
            !metas[10].has_local_palette,
            "trailing hold frame must reuse GCT instead of re-embedding LCT"
        );
        assert_eq!((metas[10].width, metas[10].height), (1, 1));
    }

    #[test]
    fn sample_shot_colors_preserves_coverage_for_equal_frequency_colors() {
        let mut img = RgbaImage::new(256, 128);
        for y in 0..128u32 {
            for x in 0..256u32 {
                img.put_pixel(x, y, Rgba([x as u8, (y * 2) as u8, 0, 255]));
            }
        }
        let srgb_lut = build_srgb_lut();
        let clip = FlattenedClip::from_rgba_frames(256, 128, vec![img]);
        let samples = sample_shot_colors(&clip, &(0..1), &srgb_lut);
        assert_eq!(samples.len(), MAX_QUANT_UNIQUE_COLORS);
        let min_r = samples.iter().map(|s| s.rgb[0]).min().unwrap();
        let max_r = samples.iter().map(|s| s.rgb[0]).max().unwrap();
        assert!(
            min_r < 16 && max_r > 240,
            "equal-frequency truncation biased red range: [{min_r}, {max_r}]"
        );
    }
}

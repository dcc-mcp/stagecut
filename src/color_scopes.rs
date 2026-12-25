//! Objective color scopes for grading verification and blind review.
//!
//! Computes compact, deterministic statistics from displayed RGB pixels so
//! reviewers can quantify unexpected color casts without relying on subjective
//! eyeballing: per-channel histograms, Rec.709 luma waveform, chroma/hue
//! distribution, neutral-axis bias, and luminance percentile spread.
//!
//! Sampling is uniformly strided to a bounded budget (`SCOPE_SAMPLES`), which
//! keeps the cost O(1) per frame for streaming video audits.

use anyhow::{Result, bail};
use image::RgbaImage;
use serde::Serialize;

const SCOPE_SAMPLES: usize = 24_576; // 128 x 192 deterministic grid
const LUMA_BINS: usize = 16;
const HIST_BINS: usize = 16;
const HUE_BINS: usize = 12;

/// Bounded running sums used to aggregate color scopes across a frame stream.
#[derive(Debug, Clone, Default)]
pub struct ColorScopeAccumulator {
    frames: usize,
    samples: usize,
    mean_rgb: [f64; 3],
    mean_luma: f64,
    luma_stddev: f64,
    luma_percentiles: [f64; 5],
    rgb_histogram: [[f64; HIST_BINS]; 3],
    luma_waveform: [f64; LUMA_BINS],
    /// Unnormalized saturation-weighted hue mass per bin (normalized on `finish`).
    hue_mass: [f64; HUE_BINS],
    mean_saturation: f64,
    neutral_fraction: f64,
    mean_rb_bias: f64,
    clipped_white_fraction: f64,
    crushed_black_fraction: f64,
}

impl ColorScopeAccumulator {
    pub fn add(&mut self, frame: &ColorScopes) {
        self.frames += 1;
        self.samples += frame.samples;
        for c in 0..3 {
            self.mean_rgb[c] += frame.mean_rgb[c] as f64;
            for b in 0..HIST_BINS {
                self.rgb_histogram[c][b] += frame.rgb_histogram[c][b] as f64;
            }
        }
        self.mean_luma += frame.mean_luma as f64;
        self.luma_stddev += frame.luma_stddev as f64;
        for b in 0..5 {
            self.luma_percentiles[b] += frame.luma_percentiles[b] as f64;
        }
        for b in 0..LUMA_BINS {
            self.luma_waveform[b] += frame.luma_waveform[b] as f64;
        }
        for b in 0..HUE_BINS {
            self.hue_mass[b] += frame.hue_distribution[b] as f64 * frame.hue_mass;
        }
        self.mean_saturation += frame.mean_saturation as f64;
        self.neutral_fraction += frame.neutral_fraction as f64;
        self.mean_rb_bias += frame.mean_rb_bias as f64;
        self.clipped_white_fraction += frame.clipped_white_fraction as f64;
        self.crushed_black_fraction += frame.crushed_black_fraction as f64;
    }

    pub fn finish(&self) -> Result<ColorScopes> {
        if self.frames == 0 {
            bail!("cannot average an empty scope series");
        }
        let n = self.frames as f64;
        let mut hue_distribution = [0.0_f32; HUE_BINS];
        let mut hue_sum = 0.0_f64;
        for b in 0..HUE_BINS {
            hue_sum += self.hue_mass[b];
        }
        if hue_sum > 0.0 {
            for b in 0..HUE_BINS {
                hue_distribution[b] = (self.hue_mass[b] / hue_sum) as f32;
            }
        }
        Ok(ColorScopes {
            samples: self.samples,
            mean_rgb: self.mean_rgb.map(|v| (v / n) as f32),
            mean_luma: (self.mean_luma / n) as f32,
            luma_stddev: (self.luma_stddev / n) as f32,
            luma_percentiles: self.luma_percentiles.map(|v| (v / n) as f32),
            rgb_histogram: self.rgb_histogram.map(|row| row.map(|v| (v / n) as f32)),
            luma_waveform: self.luma_waveform.map(|v| (v / n) as f32),
            hue_distribution,
            hue_mass: hue_sum,
            mean_saturation: (self.mean_saturation / n) as f32,
            neutral_fraction: (self.neutral_fraction / n) as f32,
            mean_rb_bias: (self.mean_rb_bias / n) as f32,
            clipped_white_fraction: (self.clipped_white_fraction / n) as f32,
            crushed_black_fraction: (self.crushed_black_fraction / n) as f32,
        })
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ColorScopes {
    /// Number of pixels sampled (bounded by `SCOPE_SAMPLES`).
    pub samples: usize,
    /// Mean displayed R, G, B in `0..=255`.
    pub mean_rgb: [f32; 3],
    /// Mean Rec.709 luma in `0..=255`.
    pub mean_luma: f32,
    /// Standard deviation of Rec.709 luma in `0..=255`.
    pub luma_stddev: f32,
    /// Luma percentiles in `0..=255`: `[p01, p05, p50, p95, p99]`.
    pub luma_percentiles: [f32; 5],
    /// Per-channel normalized histograms (R, G, B), `HIST_BINS` entries each.
    pub rgb_histogram: [[f32; HIST_BINS]; 3],
    /// Normalized Rec.709 luma waveform (16 display-referred bands).
    pub luma_waveform: [f32; LUMA_BINS],
    /// Normalized saturation-weighted hue distribution (12 bins of 30 degrees).
    pub hue_distribution: [f32; HUE_BINS],
    /// Eligible saturation mass before per-frame normalization, retained for multi-frame aggregation.
    #[serde(skip)]
    hue_mass: f64,
    /// Mean HSV saturation in `0..=1`.
    pub mean_saturation: f32,
    /// Fraction of near-neutral pixels (saturation <= 0.08 and luma in `16..=239`).
    pub neutral_fraction: f32,
    /// Mean `R - B` across all sampled pixels; detects an unwanted warm/cool cast.
    pub mean_rb_bias: f32,
    /// Fraction of fully or nearly clipped white pixels (all channels >= 250).
    pub clipped_white_fraction: f32,
    /// Fraction of crushed black pixels (all channels <= 5).
    pub crushed_black_fraction: f32,
}

impl ColorScopes {
    /// Measure objective color statistics from an RGBA frame. Alpha is ignored.
    pub fn from_image(img: &RgbaImage) -> Self {
        let w = img.width().max(1) as usize;
        let h = img.height().max(1) as usize;
        let total = w.saturating_mul(h);
        let stride = total.div_ceil(SCOPE_SAMPLES).max(1);
        let raw = img.as_raw();

        let mut rgb_histogram = [[0.0_f32; HIST_BINS]; 3];
        let mut luma_waveform = [0.0_f32; LUMA_BINS];
        let mut hue_bins = [0.0_f64; HUE_BINS];
        let mut hue_distribution = [0.0_f32; HUE_BINS];
        let mut luma_values = Vec::with_capacity(SCOPE_SAMPLES);
        let mut sum_r = 0.0_f64;
        let mut sum_g = 0.0_f64;
        let mut sum_b = 0.0_f64;
        let mut sum_sat = 0.0_f64;
        let mut sum_rb = 0.0_f64;
        let mut neutral_count = 0usize;
        let mut clipped_white = 0usize;
        let mut crushed_black = 0usize;

        for idx in (0..total).step_by(stride) {
            let off = idx * 4;
            if off + 2 >= raw.len() {
                break;
            }
            let r = raw[off] as f32;
            let g = raw[off + 1] as f32;
            let b = raw[off + 2] as f32;
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            luma_values.push(y);
            sum_r += r as f64;
            sum_g += g as f64;
            sum_b += b as f64;
            sum_rb += (r - b) as f64;

            for (c, value) in [r, g, b].iter().enumerate() {
                let bin = ((*value as usize) * HIST_BINS / 256).min(HIST_BINS - 1);
                rgb_histogram[c][bin] += 1.0;
            }
            let ybin = ((y as usize) * LUMA_BINS / 256).min(LUMA_BINS - 1);
            luma_waveform[ybin] += 1.0;

            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let chroma = max_c - min_c;
            let sat = if max_c > 1.0 { chroma / max_c } else { 0.0 };
            sum_sat += sat as f64;
            if sat > 0.02 && chroma > 2.0 {
                let hue = hue_degrees(r, g, b, chroma);
                let hbin = ((hue / 30.0) as usize).min(HUE_BINS - 1);
                hue_bins[hbin] += sat as f64;
            }
            if sat <= 0.08 && y >= 16.0 && y <= 239.0 {
                neutral_count += 1;
            }
            if r >= 250.0 && g >= 250.0 && b >= 250.0 {
                clipped_white += 1;
            }
            if r <= 5.0 && g <= 5.0 && b <= 5.0 {
                crushed_black += 1;
            }
        }

        if luma_values.is_empty() {
            return Self {
                samples: 0,
                mean_rgb: [0.0; 3],
                mean_luma: 0.0,
                luma_stddev: 0.0,
                luma_percentiles: [0.0; 5],
                rgb_histogram,
                luma_waveform,
                hue_distribution,
                hue_mass: 0.0,
                mean_saturation: 0.0,
                neutral_fraction: 0.0,
                mean_rb_bias: 0.0,
                clipped_white_fraction: 0.0,
                crushed_black_fraction: 0.0,
            };
        }

        let samples = luma_values.len();
        let inv = 1.0 / samples as f32;
        for row in &mut rgb_histogram {
            for v in row {
                *v *= inv;
            }
        }
        for v in &mut luma_waveform {
            *v *= inv;
        }
        let mut hue_mass = 0.0_f64;
        for &v in &hue_bins {
            hue_mass += v;
        }
        // Achromatic pixels carry no hue weight; leave the distribution at zero.
        if hue_mass > 0.0 {
            for (dst, &mass) in hue_distribution.iter_mut().zip(&hue_bins) {
                *dst = (mass / hue_mass) as f32;
            }
        }

        let mean_y = sum_r * 0.2126 / samples as f64
            + sum_g * 0.7152 / samples as f64
            + sum_b * 0.0722 / samples as f64;
        let mut var = 0.0_f64;
        for &y in &luma_values {
            let d = y as f64 - mean_y;
            var += d * d;
        }
        var /= samples as f64;

        luma_values.sort_by(|a, b| a.total_cmp(b));
        let percentile = |q: f64| -> f32 {
            if luma_values.is_empty() {
                return 0.0;
            }
            let pos = (q * (luma_values.len() - 1) as f64).round() as usize;
            luma_values[pos.min(luma_values.len() - 1)]
        };

        Self {
            samples,
            mean_rgb: [
                (sum_r / samples as f64) as f32,
                (sum_g / samples as f64) as f32,
                (sum_b / samples as f64) as f32,
            ],
            mean_luma: mean_y as f32,
            luma_stddev: var.sqrt() as f32,
            luma_percentiles: [
                percentile(0.01),
                percentile(0.05),
                percentile(0.50),
                percentile(0.95),
                percentile(0.99),
            ],
            rgb_histogram,
            luma_waveform,
            hue_distribution,
            hue_mass,
            mean_saturation: (sum_sat / samples as f64) as f32,
            neutral_fraction: neutral_count as f32 * inv,
            mean_rb_bias: (sum_rb / samples as f64) as f32,
            clipped_white_fraction: clipped_white as f32 * inv,
            crushed_black_fraction: crushed_black as f32 * inv,
        }
    }

    /// Aggregate scopes measured across multiple frames (e.g. an entire video audit).
    pub fn average(frames: &[Self]) -> Result<Self> {
        if frames.is_empty() {
            bail!("cannot average an empty scope series");
        }
        let mut acc = ColorScopeAccumulator::default();
        for f in frames {
            acc.add(f);
        }
        acc.finish()
    }

    /// Maximum absolute difference of the mean RGB channels against another frame.
    pub fn mean_rgb_delta(&self, other: &Self) -> f32 {
        (0..3)
            .map(|c| (self.mean_rgb[c] - other.mean_rgb[c]).abs())
            .fold(0.0_f32, f32::max)
    }
}

fn hue_degrees(r: f32, g: f32, b: f32, chroma: f32) -> f32 {
    let h = if (r.max(g).max(b) - r).abs() < 1e-4 {
        60.0 * (((g - b) / chroma).rem_euclid(6.0))
    } else if (r.max(g).max(b) - g).abs() < 1e-4 {
        60.0 * (((b - r) / chroma) + 2.0)
    } else {
        60.0 * (((r - g) / chroma) + 4.0)
    };
    h.rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn neutral_gray_has_zero_chroma_cast_and_flat_channel_histograms() {
        let img = RgbaImage::from_pixel(32, 32, Rgba([128, 128, 128, 255]));
        let s = ColorScopes::from_image(&img);
        assert_eq!(s.samples, 1024);
        assert_eq!(s.mean_rgb, [128.0, 128.0, 128.0]);
        assert!((s.mean_luma - 128.0).abs() < 1e-3);
        assert!(s.luma_stddev < 1e-3);
        assert!(s.mean_rb_bias.abs() < 1e-3);
        assert_eq!(s.rgb_histogram[0], s.rgb_histogram[1]);
        assert_eq!(s.rgb_histogram[1], s.rgb_histogram[2]);
        assert!(s.hue_distribution.iter().all(|v| *v == 0.0));
        assert!(s.mean_saturation < 1e-4);

        let cyan = ColorScopes::from_image(&RgbaImage::from_pixel(16, 16, Rgba([0, 200, 200, 255])));
        let avg = ColorScopes::average(&[s, cyan]).unwrap();
        assert!(avg.hue_distribution[6] > 0.99, "averaged hue must be cyan, not red: {:?}", avg.hue_distribution);
    }

    #[test]
    fn warm_cast_and_color_patches_are_quantified() {
        let img = RgbaImage::from_fn(64, 32, |x, _| {
            if x < 32 {
                Rgba([200, 130, 90, 255])
            } else {
                Rgba([40, 40, 40, 255])
            }
        });
        let warm = ColorScopes::from_image(&img);
        assert!(warm.mean_rgb[0] > warm.mean_rgb[1] && warm.mean_rgb[1] > warm.mean_rgb[2]);
        assert!((55.0..=65.0).contains(&warm.mean_rb_bias));
        assert!(warm.mean_saturation > 0.1);
        assert!(warm.luma_stddev > 20.0);
        assert!(warm.rgb_histogram[0][12] > warm.rgb_histogram[2][12]);
        assert!(warm.luma_percentiles[0] <= warm.luma_percentiles[2]);
        assert!(warm.luma_percentiles[2] <= warm.luma_percentiles[4]);

        let cool = ColorScopes::from_image(&RgbaImage::from_fn(64, 32, |x, _| {
            if x < 32 {
                Rgba([90, 130, 200, 255])
            } else {
                Rgba([40, 40, 40, 255])
            }
        }));
        assert!((-65.0..=-55.0).contains(&cool.mean_rb_bias));
        assert!(warm.mean_rgb_delta(&cool) > 50.0);
    }

    #[test]
    fn averaging_scopes_preserves_channel_balance_and_bounds() {
        let a = ColorScopes::from_image(&RgbaImage::from_pixel(16, 16, Rgba([60, 60, 60, 255])));
        let b = ColorScopes::from_image(&RgbaImage::from_pixel(16, 16, Rgba([180, 180, 180, 255])));
        let avg = ColorScopes::average(&[a, b]).unwrap();
        assert!((avg.mean_luma - 120.0).abs() < 1.0);
        assert!(avg.mean_rb_bias.abs() < 1e-3);
        assert!(ColorScopes::average(&[]).is_err());

        let empty = ColorScopes::from_image(&RgbaImage::new(0, 0));
        assert_eq!(empty.samples, 0);
        assert_eq!(empty.luma_percentiles, [0.0; 5]);
    }

    #[test]
    fn hue_aggregation_preserves_saturation_mass_across_frames() {
        let sparse_red = RgbaImage::from_fn(32, 32, |x, y| {
            if x == 0 && y == 0 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([128, 128, 128, 255])
            }
        });
        let dense_cyan = RgbaImage::from_pixel(32, 32, Rgba([0, 200, 200, 255]));

        let f1 = ColorScopes::from_image(&sparse_red);
        let f2 = ColorScopes::from_image(&dense_cyan);
        assert!((f1.hue_distribution[0] - 1.0).abs() < 1e-6);
        assert!((f2.hue_distribution[6] - 1.0).abs() < 1e-6);

        let avg = ColorScopes::average(&[f1.clone(), f2.clone()]).unwrap();
        let expected_red = 1.0_f32 / 1025.0_f32;
        let expected_cyan = 1024.0_f32 / 1025.0_f32;
        assert!(
            (avg.hue_distribution[0] - expected_red).abs() < 1e-5,
            "expected red hue share {expected_red}, got {:?}",
            avg.hue_distribution
        );
        assert!(
            (avg.hue_distribution[6] - expected_cyan).abs() < 1e-5,
            "expected cyan hue share {expected_cyan}, got {:?}",
            avg.hue_distribution
        );
        for (bin, &val) in avg.hue_distribution.iter().enumerate() {
            if bin != 0 && bin != 6 {
                assert_eq!(val, 0.0);
            }
        }

        // Re-aggregating an already-finished summary retains total saturation mass,
        // and pure achromatic inputs contribute zero hue weight.
        let gray = ColorScopes::from_image(&RgbaImage::from_pixel(32, 32, Rgba([96, 96, 96, 255])));
        let chained = ColorScopes::average(&[avg, gray.clone()]).unwrap();
        assert!((chained.hue_distribution[0] - expected_red).abs() < 1e-5);
        assert!((chained.hue_distribution[6] - expected_cyan).abs() < 1e-5);
        let all_gray = ColorScopes::average(&[gray.clone(), gray]).unwrap();
        assert_eq!(all_gray.hue_distribution, [0.0; HUE_BINS]);
    }
}

//! Post-render automated video & audio quality audit (`stagecut audit`).
//!
//! Inspects actual encoded video files (`.mp4` / `.webm` / `.mov`) to catch defects that
//! static pre-encode contact sheets cannot see:
//! - Temporal cadence mismatches & stutter (e.g., 24fps animation inside a 60fps container,
//!   15fps capture inside 30fps output, irregular duplicate-frame judder)
//! - Unintended static dead-frame holds (>3.5 s with zero motion)
//! - Single-frame flash glitches and mid-video black gaps
//! - Shot cut boundaries & pacing metrics
//! - ITU-R BS.1770-4 / EBU R128 integrated loudness (LUFS), sample peak, clipping, and silence gaps

mod regions;
#[cfg(test)]
mod motion_tests;
pub use regions::{MotionRegion, RegionMotion};

use std::path::Path;

use anyhow::{bail, Result};
use image::RgbaImage;
use serde::Serialize;

use crate::color_scopes::{ColorScopeAccumulator, ColorScopes};
use crate::media::audio::{extract_filtered_audio_f32, AUDIO_SAMPLE_RATE};
use crate::media::{inspect_video, VideoReader};
use crate::qa::LintSeverity;

const GRID_W: usize = 64;
const GRID_H: usize = 36;
const HIST_BINS_PER_CH: usize = 8;
const DUP_MAD_THRESHOLD: f32 = 0.45;
// Ignore weak codec residuals and isolated hot pixels. A one-pixel translation
// of a 16x24 pointer changes at least 32 pixels along its opposing edges.
const LOCAL_PIXEL_DELTA: u8 = 64;
const LOCAL_CHANGED_PIXELS: usize = 16;
const FREEZE_MIN_MS: f64 = 3500.0;
const ACTIVE_FREEZE_SPLIT_MS: f64 = 1500.0;
// Deliberate CLI/terminal waits can be shorter than the global active-cadence
// split yet still sit unchanged for many frames. Per-scene cadence separates
// duplicate runs at least this long so they are not mistaken for stutter.
const SCENE_HOLD_SPLIT_MS: f64 = 250.0;

#[derive(Debug, Clone, Serialize)]
pub struct TimeSpanMs {
    pub start_ms: i64,
    pub end_ms: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditIssue {
    pub code: &'static str,
    pub severity: LintSeverity,
    pub at_ms: i64,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoAuditMetrics {
    pub total_frames: usize,
    pub unique_frames: usize,
    pub duplicate_frames: usize,
    pub effective_motion_fps: f64,
    pub active_dup_ratio: f64,
    pub cadence_mismatch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cadence_note: Option<String>,
    pub scene_cadence: Vec<SceneCadence>,
    pub cuts_ms: Vec<i64>,
    pub freeze_segments: Vec<TimeSpanMs>,
    pub flash_frames_ms: Vec<i64>,
    pub black_segments: Vec<TimeSpanMs>,
}

/// Cadence measured within one contiguous scene between detected shot cuts,
/// excluding deliberate static holds. Useful for distinguishing intentional
/// CLI/terminal waits from true motion-cadence loss in a mixed-scene recording.
#[derive(Debug, Clone, Serialize)]
pub struct SceneCadence {
    pub start_ms: i64,
    pub end_ms: i64,
    pub duration_ms: i64,
    pub active_frames: usize,
    pub active_duplicates: usize,
    pub effective_motion_fps: f64,
    pub cadence_mismatch: bool,
    /// True when >= 90% of the scene's frames belong to deliberate static holds.
    pub static_hold: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioAuditMetrics {
    pub channels: i32,
    pub sample_rate: i32,
    pub integrated_lufs: Option<f64>,
    pub sample_peak_dbfs: f64,
    pub clipped_samples: usize,
    pub loudness_range_lu: Option<f64>,
    pub silence_segments: Vec<TimeSpanMs>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditReport {
    pub ok: bool,
    pub score: u8,
    pub warnings: usize,
    pub infos: usize,
    pub path: String,
    pub dimensions: [u32; 2],
    pub duration_ms: f64,
    pub container_fps: f64,
    pub codec: String,
    pub pixel_format: String,
    pub video: VideoAuditMetrics,
    /// Objective color statistics averaged over the audited frames.
    pub color_scopes: ColorScopes,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub motion_regions: Vec<RegionMotion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioAuditMetrics>,
    pub issues: Vec<AuditIssue>,
    pub blind_review_checklist: Vec<String>,
}

/// Compact per-frame visual signature for O(1)-memory streaming video analysis.
#[derive(Debug, Clone)]
pub(crate) struct FrameSignature {
    pub pts_ms: f64,
    pub luma: Vec<f32>,
    pub hist: [f32; HIST_BINS_PER_CH * 3],
    pub mean_luma: f32,
    pub contrast: f32,
    pub mean_rgb: [f32; 3],
    pub mean_saturation: f32,
}

impl FrameSignature {
    pub(crate) fn extract(pts_ms: f64, img: &RgbaImage) -> Self {
        let w = img.width().max(1) as usize;
        let h = img.height().max(1) as usize;
        let raw = img.as_raw();

        let mut luma = vec![0.0_f32; GRID_W * GRID_H];
        let mut hist = [0.0_f32; HIST_BINS_PER_CH * 3];
        let mut sum_y = 0.0_f64;
        let mut sum_y2 = 0.0_f64;
        let mut sum_r = 0.0_f64;
        let mut sum_g = 0.0_f64;
        let mut sum_b = 0.0_f64;
        let mut sum_sat = 0.0_f64;

        let total = (GRID_W * GRID_H) as f64;
        for gy in 0..GRID_H {
            let sy = ((gy * 2 + 1) * h) / (GRID_H * 2);
            let sy = sy.min(h - 1);
            let row_off = sy * w * 4;
            for gx in 0..GRID_W {
                let sx = ((gx * 2 + 1) * w) / (GRID_W * 2);
                let sx = sx.min(w - 1);
                let idx = row_off + sx * 4;
                let r = raw[idx] as f32;
                let g = raw[idx + 1] as f32;
                let b = raw[idx + 2] as f32;
                let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                luma[gy * GRID_W + gx] = y;

                sum_y += y as f64;
                sum_y2 += (y as f64) * (y as f64);
                sum_r += r as f64;
                sum_g += g as f64;
                sum_b += b as f64;

                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let sat = if max_c > 1.0 {
                    (max_c - min_c) / max_c
                } else {
                    0.0
                };
                sum_sat += sat as f64;

                let rb = ((r as usize) * HIST_BINS_PER_CH / 256).min(HIST_BINS_PER_CH - 1);
                let gb = ((g as usize) * HIST_BINS_PER_CH / 256).min(HIST_BINS_PER_CH - 1);
                let bb = ((b as usize) * HIST_BINS_PER_CH / 256).min(HIST_BINS_PER_CH - 1);
                hist[rb] += 1.0;
                hist[HIST_BINS_PER_CH + gb] += 1.0;
                hist[HIST_BINS_PER_CH * 2 + bb] += 1.0;
            }
        }

        let inv_n = 1.0 / (GRID_W * GRID_H) as f32;
        for bin in &mut hist {
            *bin *= inv_n;
        }
        let mean_y = sum_y / total;
        let var_y = (sum_y2 / total - mean_y * mean_y).max(0.0);

        Self {
            pts_ms,
            luma,
            hist,
            mean_luma: mean_y as f32,
            contrast: var_y.sqrt() as f32,
            mean_rgb: [
                (sum_r / total) as f32,
                (sum_g / total) as f32,
                (sum_b / total) as f32,
            ],
            mean_saturation: (sum_sat / total) as f32,
        }
    }

    pub(crate) fn luma_mad(&self, other: &Self) -> f32 {
        let mut acc = 0.0_f32;
        for (a, b) in self.luma.iter().zip(other.luma.iter()) {
            acc += (a - b).abs();
        }
        acc / (GRID_W * GRID_H) as f32
    }

    pub(crate) fn hist_l1(&self, other: &Self) -> f32 {
        let mut acc = 0.0_f32;
        for (a, b) in self.hist.iter().zip(other.hist.iter()) {
            acc += (a - b).abs();
        }
        acc / 3.0
    }
}

/// Streaming frame-stream analyzer usable both from FFmpeg decoding and pure unit tests.
pub struct VideoFrameAnalyzer {
    container_fps: f64,
    total_frames: usize,
    prev2: Option<FrameSignature>,
    prev1: Option<FrameSignature>,
    previous_frame: Option<RgbaImage>,
    pts_list: Vec<f64>,
    is_dup: Vec<bool>,
    mads: Vec<f32>,
    cuts_ms: Vec<i64>,
    last_cut_ms: Option<f64>,
    flash_frames_ms: Vec<i64>,
    is_black: Vec<bool>,
    frame_scopes: ColorScopeAccumulator,
}

impl VideoFrameAnalyzer {
    pub fn new(container_fps: f64) -> Self {
        Self {
            container_fps: if container_fps > 0.1 { container_fps } else { 30.0 },
            total_frames: 0,
            prev2: None,
            prev1: None,
            previous_frame: None,
            pts_list: Vec::new(),
            is_dup: Vec::new(),
            mads: Vec::new(),
            cuts_ms: Vec::new(),
            last_cut_ms: None,
            flash_frames_ms: Vec::new(),
            is_black: Vec::new(),
            frame_scopes: ColorScopeAccumulator::default(),
        }
    }

    /// Objective color statistics for every frame pushed so far.
    pub fn color_scopes(&self) -> Result<ColorScopes> {
        self.frame_scopes.finish()
    }

    pub fn push_frame(&mut self, pts_ms: f64, img: &RgbaImage) {
        self.frame_scopes.add(&ColorScopes::from_image(img));
        let sig = FrameSignature::extract(pts_ms, img);
        self.push_signature(sig);
        // Only inspect pixels when the compact signature would call this a
        // duplicate. Keep this audit-only evidence out of shared shot signatures.
        if self.is_dup.last() == Some(&true) {
            if let Some(previous) = &self.previous_frame {
                if Self::has_local_motion(previous, img) {
                    *self.is_dup.last_mut().unwrap() = false;
                }
            }
        }
        match &mut self.previous_frame {
            Some(previous) if previous.dimensions() == img.dimensions() => {
                previous.as_mut().copy_from_slice(img.as_raw());
            }
            Some(previous) => *previous = img.clone(),
            None => self.previous_frame = Some(img.clone()),
        }
    }

    fn has_local_motion(previous: &RgbaImage, current: &RgbaImage) -> bool {
        if previous.dimensions() != current.dimensions() {
            return true;
        }
        let mut changed = 0;
        for (a, b) in previous.as_raw().chunks_exact(4).zip(current.as_raw().chunks_exact(4)) {
            // Integer Rec. 601 luma avoids a second full-resolution allocation.
            let luma = |p: &[u8]| {
                ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8
            };
            if luma(a).abs_diff(luma(b)) >= LOCAL_PIXEL_DELTA {
                changed += 1;
                if changed >= LOCAL_CHANGED_PIXELS {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn push_signature(&mut self, sig: FrameSignature) {
        let pts_ms = sig.pts_ms;
        let black = sig.mean_luma < 8.0 && sig.contrast < 6.0;
        self.pts_list.push(pts_ms);
        self.is_black.push(black);

        if let Some(p1) = &self.prev1 {
            let mad = p1.luma_mad(&sig);
            let hl1 = p1.hist_l1(&sig);
            let dup = mad < DUP_MAD_THRESHOLD;
            self.is_dup.push(dup);
            self.mads.push(mad);

            let is_cut = (mad > 22.0 && hl1 > 0.28) || mad > 36.0 || hl1 > 0.85;
            if is_cut && self.last_cut_ms.is_none_or(|lc| pts_ms - lc >= 250.0) {
                self.cuts_ms.push(pts_ms.round() as i64);
                self.last_cut_ms = Some(pts_ms);
            }

            if let Some(p2) = &self.prev2 {
                // Single-frame flash glitch: p2->p1 jumps sharply, p1->sig jumps back, p2->sig stays close.
                let mad_21 = p2.luma_mad(p1);
                let mad_20 = p2.luma_mad(&sig);
                if mad_21 > 28.0 && mad > 28.0 && mad_20 < 10.0 {
                    let flash_ms = p1.pts_ms.round() as i64;
                    self.flash_frames_ms.push(flash_ms);
                    // Remove false cut triggered by the transient flash frame.
                    self.cuts_ms.retain(|&c| (c - flash_ms).abs() > 80);
                }
            }
        } else {
            self.is_dup.push(false);
            self.mads.push(0.0);
        }

        self.prev2 = self.prev1.take();
        self.prev1 = Some(sig);
        self.total_frames += 1;
    }

    pub fn finalize(self, duration_ms: f64) -> (VideoAuditMetrics, Vec<AuditIssue>) {
        let frame_step_ms = 1000.0 / self.container_fps.max(1.0);
        let duplicate_frames = self.is_dup.iter().filter(|&&d| d).count();
        let unique_frames = self.total_frames.saturating_sub(duplicate_frames);

        // 1. Identify contiguous duplicate runs -> freeze holds (>= 3500ms) and exclude >= 1500ms holds from active cadence
        let mut freeze_segments = Vec::new();
        let mut in_long_hold = vec![false; self.total_frames];
        let mut i = 1usize;
        while i < self.total_frames {
            if self.is_dup[i] {
                let run_start = i - 1;
                while i < self.total_frames && self.is_dup[i] {
                    i += 1;
                }
                let run_end = i - 1;
                let t0 = self.pts_list[run_start];
                let t1 = self.pts_list[run_end] + frame_step_ms;
                let span = (t1 - t0).max(0.0);
                if span >= ACTIVE_FREEZE_SPLIT_MS {
                    for slot in &mut in_long_hold[run_start..=run_end] {
                        *slot = true;
                    }
                }
                if span >= FREEZE_MIN_MS {
                    freeze_segments.push(TimeSpanMs {
                        start_ms: t0.round() as i64,
                        end_ms: t1.round() as i64,
                        duration_ms: span.round() as i64,
                    });
                }
            } else {
                i += 1;
            }
        }

        // 2. Measure effective motion cadence only across active motion frames (excluding deliberate static holds)
        let mut active_total = 0usize;
        let mut active_dup = 0usize;
        let mut update_gaps: Vec<usize> = Vec::new();
        let mut gap = 1usize;
        for (idx, &held) in in_long_hold.iter().enumerate().skip(1) {
            if held {
                gap = 1;
                continue;
            }
            active_total += 1;
            if self.is_dup[idx] {
                active_dup += 1;
                gap += 1;
            } else {
                update_gaps.push(gap);
                gap = 1;
            }
        }

        let active_dup_ratio = if active_total > 0 {
            active_dup as f64 / active_total as f64
        } else {
            0.0
        };
        let active_unique = active_total.saturating_sub(active_dup);
        let effective_motion_fps = if active_total >= 4 {
            self.container_fps * (active_unique as f64 / active_total as f64)
        } else {
            self.container_fps
        };

        let cadence_mismatch = active_total >= 15
            && active_dup_ratio >= 0.22
            && effective_motion_fps < self.container_fps * 0.80;

        let cadence_note = if cadence_mismatch {
            let mut gap_counts = [0usize; 6];
            for &g in &update_gaps {
                if g < gap_counts.len() {
                    gap_counts[g] += 1;
                }
            }
            let two_three = gap_counts[2] + gap_counts[3];
            let hint = if update_gaps.len() >= 6 && two_three * 10 >= update_gaps.len() * 6 && gap_counts[2] > 0 && gap_counts[3] > 0 {
                format!(
                    "2:3 / alternating cadence stutter (~{:.1} fps effective motion inside {:.1} fps container)",
                    effective_motion_fps, self.container_fps
                )
            } else {
                format!(
                    "repeated-frame stutter (~{:.1} fps effective motion inside {:.1} fps container; {:.0}% duplicate active frames)",
                    effective_motion_fps,
                    self.container_fps,
                    active_dup_ratio * 100.0
                )
            };
            Some(hint)
        } else {
            None
        };

        // Per-scene cadence: split on detected shot cuts and deliberate static
        // holds (>= SCENE_HOLD_SPLIT_MS), then exclude held frames within each
        // scene. A global summary pools short CLI-wait duplicate frames with
        // motion frames and can flag cadence_mismatch on footage whose moving
        // scenes are all at full container cadence.
        let mut cut_points = vec![0usize];
        for &cut_ms in &self.cuts_ms {
            let idx = self.pts_list.partition_point(|&pts| pts < cut_ms as f64);
            if idx > 0 && idx < self.total_frames {
                cut_points.push(idx);
            }
        }
        let mut idx = 1usize;
        while idx < self.total_frames {
            if self.is_dup[idx] {
                let start = idx - 1;
                while idx < self.total_frames && self.is_dup[idx] {
                    idx += 1;
                }
                let span = self.pts_list[idx - 1] + frame_step_ms - self.pts_list[start];
                if span >= SCENE_HOLD_SPLIT_MS {
                    cut_points.push(start);
                    cut_points.push(idx);
                }
            } else {
                idx += 1;
            }
        }
        cut_points.push(self.total_frames);
        cut_points.sort_unstable();
        cut_points.dedup();
        let mut scene_cadence = Vec::with_capacity(cut_points.len().saturating_sub(1));
        for pair in cut_points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let mut active = 0usize;
            let mut dup = 0usize;
            for (&held, &is_dup) in in_long_hold[a..b].iter().zip(&self.is_dup[a..b]) {
                if !held {
                    active += 1;
                    if is_dup {
                        dup += 1;
                    }
                }
            }
            let unique = active.saturating_sub(dup);
            let fps = if active >= 4 {
                self.container_fps * (unique as f64 / active as f64)
            } else {
                self.container_fps
            };
            let start_ms = self.pts_list[a].round() as i64;
            let end_ms = if b < self.total_frames {
                self.pts_list[b].round() as i64
            } else {
                (self.pts_list[b - 1] + frame_step_ms).round() as i64
            };
            // Static holds are intentional waits, not dropped motion frames;
            // suppress per-scene cadence_mismatch for them while keeping the
            // global metric unchanged.
            let static_hold = b > a && (active == 0 || dup * 10 >= active * 9);
            scene_cadence.push(SceneCadence {
                start_ms,
                end_ms,
                duration_ms: end_ms - start_ms,
                active_frames: active,
                active_duplicates: dup,
                effective_motion_fps: (fps * 100.0).round() / 100.0,
                cadence_mismatch: !static_hold
                    && active >= 15
                    && dup as f64 / active as f64 >= 0.22
                    && fps < self.container_fps * 0.80,
                static_hold,
            });
        }

        // 3. Mid-video unintended black segments (ignore first 600ms opening fade & last 800ms closing fade)
        let mut black_segments = Vec::new();
        let mut bi = 0usize;
        while bi < self.total_frames {
            if self.is_black[bi] {
                let s = bi;
                while bi < self.total_frames && self.is_black[bi] {
                    bi += 1;
                }
                let e = bi - 1;
                let t0 = self.pts_list[s];
                let t1 = self.pts_list[e] + frame_step_ms;
                let span = (t1 - t0).max(0.0);
                if t0 > 600.0 && t1 < (duration_ms - 800.0).max(600.0) && span >= 200.0 {
                    black_segments.push(TimeSpanMs {
                        start_ms: t0.round() as i64,
                        end_ms: t1.round() as i64,
                        duration_ms: span.round() as i64,
                    });
                }
            } else {
                bi += 1;
            }
        }

        let mut issues = Vec::new();
        if let Some(note) = &cadence_note {
            issues.push(AuditIssue {
                code: "cadence_mismatch",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: note.clone(),
                fix: "Match source animation/capture FPS to render.fps (e.g. render at 30 fps for 30 fps captures, or re-render 3D/code animations at native container FPS)".into(),
            });
        }
        for seg in &freeze_segments {
            issues.push(AuditIssue {
                code: "static_dead_frame",
                severity: LintSeverity::Info,
                at_ms: seg.start_ms,
                message: format!(
                    "Visual frame stays static for {:.1}s ({:.2}s..{:.2}s, >3.5s dead-frame budget)",
                    seg.duration_ms as f64 / 1000.0,
                    seg.start_ms as f64 / 1000.0,
                    seg.end_ms as f64 / 1000.0
                ),
                fix: "Trim idle gaps with edit.clips / auto-camera --trim-idle, or add subtle camera zoom/Ken Burns/Vibe motion".into(),
            });
        }
        for &flash_ms in &self.flash_frames_ms {
            issues.push(AuditIssue {
                code: "flash_frame",
                severity: LintSeverity::Warning,
                at_ms: flash_ms,
                message: format!("Single-frame visual flash/glitch detected at {:.2}s", flash_ms as f64 / 1000.0),
                fix: "Inspect with `stagecut review-strip` around this timestamp; check edit.cover.at_ms and transition seams".into(),
            });
        }
        for seg in &black_segments {
            issues.push(AuditIssue {
                code: "mid_video_black_gap",
                severity: LintSeverity::Warning,
                at_ms: seg.start_ms,
                message: format!(
                    "Unintended black frame gap ({:.2}s..{:.2}s, {} ms)",
                    seg.start_ms as f64 / 1000.0,
                    seg.end_ms as f64 / 1000.0,
                    seg.duration_ms
                ),
                fix: "Verify scene transitions and source clip bounds around this timestamp".into(),
            });
        }

        let metrics = VideoAuditMetrics {
            total_frames: self.total_frames,
            unique_frames,
            duplicate_frames,
            effective_motion_fps: (effective_motion_fps * 100.0).round() / 100.0,
            active_dup_ratio: (active_dup_ratio * 1000.0).round() / 1000.0,
            cadence_mismatch,
            cadence_note,
            scene_cadence,
            cuts_ms: self.cuts_ms,
            freeze_segments,
            flash_frames_ms: self.flash_frames_ms,
            black_segments,
        };
        (metrics, issues)
    }
}

/// Direct Form II Transposed Biquad Filter for ITU-R BS.1770-4 K-weighting at 48 kHz.
#[derive(Clone, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Biquad {
    const fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            s1: 0.0,
            s2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Clone, Debug)]
struct KWeighting48k {
    stage1: Biquad,
    stage2: Biquad,
}

impl KWeighting48k {
    fn new() -> Self {
        // ITU-R BS.1770-4 Table 1 coefficients for 48 kHz sampling rate.
        Self {
            stage1: Biquad::new(
                1.535_124_859_586_97,
                -2.691_696_189_406_38,
                1.198_392_810_852_85,
                -1.690_659_293_182_41,
                0.732_480_774_215_85,
            ),
            stage2: Biquad::new(
                1.0,
                -2.0,
                1.0,
                -1.990_047_454_833_98,
                0.990_072_250_366_21,
            ),
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let v = self.stage1.process(x);
        self.stage2.process(v)
    }
}

/// Analyze interleaved 48 kHz float PCM using ITU-R BS.1770-4 / EBU R128 loudness metering,
/// peak/clipping detection, and mid-stream silence detection.
pub fn analyze_audio_pcm_48k(pcm: &[f32], channels: i32) -> (AudioAuditMetrics, Vec<AuditIssue>) {
    let ch = (channels.max(1)) as usize;
    let total_frames = pcm.len() / ch;
    let duration_ms = (total_frames as f64) * 1000.0 / AUDIO_SAMPLE_RATE as f64;

    let mut max_abs = 0.0_f64;
    let mut clipped_samples = 0usize;
    let mut filters: Vec<KWeighting48k> = (0..ch).map(|_| KWeighting48k::new()).collect();
    let mut filtered_ch: Vec<Vec<f64>> = (0..ch).map(|_| Vec::with_capacity(total_frames)).collect();

    for frame in pcm.chunks_exact(ch) {
        for (c, &s) in frame.iter().enumerate() {
            let abs = (s as f64).abs();
            if abs > max_abs {
                max_abs = abs;
            }
            if abs >= 0.995 {
                clipped_samples += 1;
            }
            filtered_ch[c].push(filters[c].process(s as f64));
        }
    }

    let sample_peak_dbfs = if max_abs > 1e-12 {
        20.0 * max_abs.log10()
    } else {
        -120.0
    };

    // 400 ms block (19,200 samples), 100 ms hop (4,800 samples) -> 75% overlap per BS.1770-4.
    let block_len = (AUDIO_SAMPLE_RATE as usize * 400) / 1000;
    let hop_len = (AUDIO_SAMPLE_RATE as usize * 100) / 1000;
    let mut block_z = Vec::new();
    let mut hop_rms_db = Vec::new();

    if total_frames >= block_len {
        let mut start = 0usize;
        while start + block_len <= total_frames {
            let mut z = 0.0_f64;
            for channel_buf in &filtered_ch {
                let sum_sq: f64 = channel_buf[start..start + block_len]
                    .iter()
                    .map(|&v| v * v)
                    .sum();
                z += sum_sq / block_len as f64;
            }
            block_z.push(z);
            start += hop_len;
        }
    } else if total_frames > 0 {
        let mut z = 0.0_f64;
        for channel_buf in &filtered_ch {
            let sum_sq: f64 = channel_buf.iter().map(|&v| v * v).sum();
            z += sum_sq / total_frames as f64;
        }
        block_z.push(z);
    }

    // Raw 100ms RMS hops for silence detection.
    let mut hstart = 0usize;
    while hstart + hop_len <= total_frames {
        let mut sum_sq = 0.0_f64;
        let sample_start = hstart * ch;
        let sample_end = (hstart + hop_len) * ch;
        for &s in &pcm[sample_start..sample_end] {
            sum_sq += (s as f64) * (s as f64);
        }
        let rms = (sum_sq / (hop_len * ch) as f64).sqrt();
        let db = if rms > 1e-12 { 20.0 * rms.log10() } else { -120.0 };
        hop_rms_db.push((hstart as f64 * 1000.0 / AUDIO_SAMPLE_RATE as f64, db));
        hstart += hop_len;
    }

    // BS.1770-4 two-stage gating: absolute (-70 LUFS), then relative (mean - 10 LU).
    let abs_gated: Vec<f64> = block_z
        .iter()
        .copied()
        .filter(|&z| z > 0.0 && (-0.691 + 10.0 * z.log10()) > -70.0)
        .collect();

    let (integrated_lufs, loudness_range_lu) = if abs_gated.is_empty() {
        (None, None)
    } else {
        let mean_abs = abs_gated.iter().sum::<f64>() / abs_gated.len() as f64;
        let rel_gate = -0.691 + 10.0 * mean_abs.log10() - 10.0;
        let rel_gated: Vec<f64> = abs_gated
            .into_iter()
            .filter(|&z| (-0.691 + 10.0 * z.log10()) > rel_gate)
            .collect();
        if rel_gated.is_empty() {
            (None, None)
        } else {
            let final_mean = rel_gated.iter().sum::<f64>() / rel_gated.len() as f64;
            let lufs = -0.691 + 10.0 * final_mean.log10();
            let mut block_lufs: Vec<f64> = rel_gated
                .iter()
                .map(|&z| -0.691 + 10.0 * z.log10())
                .collect();
            block_lufs.sort_by(|a, b| a.total_cmp(b));
            let lra = if block_lufs.len() >= 4 {
                let p10 = block_lufs[(block_lufs.len() - 1) / 10];
                let p95 = block_lufs[((block_lufs.len() - 1) * 95) / 100];
                Some(((p95 - p10).max(0.0) * 10.0).round() / 10.0)
            } else {
                None
            };
            (Some((lufs * 10.0).round() / 10.0), lra)
        }
    };

    // Detect mid-stream silence segments (< -50 dBFS for >= 1500 ms, ignoring first/last 500 ms).
    let mut silence_segments = Vec::new();
    let mut si = 0usize;
    while si < hop_rms_db.len() {
        if hop_rms_db[si].1 < -50.0 {
            let start_t = hop_rms_db[si].0;
            while si < hop_rms_db.len() && hop_rms_db[si].1 < -50.0 {
                si += 1;
            }
            let end_t = if si < hop_rms_db.len() {
                hop_rms_db[si].0
            } else {
                duration_ms
            };
            let span = (end_t - start_t).max(0.0);
            if span >= 1500.0 && start_t >= 500.0 && end_t <= (duration_ms - 500.0).max(500.0) {
                silence_segments.push(TimeSpanMs {
                    start_ms: start_t.round() as i64,
                    end_ms: end_t.round() as i64,
                    duration_ms: span.round() as i64,
                });
            }
        } else {
            si += 1;
        }
    }

    let mut issues = Vec::new();
    if clipped_samples > 0 || sample_peak_dbfs >= -0.2 {
        issues.push(AuditIssue {
            code: "audio_clipping",
            severity: LintSeverity::Warning,
            at_ms: 0,
            message: format!(
                "Audio peak reaches {:.1} dBFS ({clipped_samples} clipped samples >= -0.04 dBFS)",
                sample_peak_dbfs
            ),
            fix: "Lower edit.sound.bgm.gain / sfx.gain or narration gain to keep peaks <= -1.0 dBFS".into(),
        });
    }
    if let Some(lufs) = integrated_lufs {
        if lufs < -26.0 {
            issues.push(AuditIssue {
                code: "audio_too_quiet",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: format!("Integrated loudness is {:.1} LUFS (very quiet for web/mobile playback; target -18 to -13 LUFS)", lufs),
                fix: "Raise narration or BGM gain, or re-run `stagecut narrate` with broadcast loudness mastering".into(),
            });
        } else if lufs > -10.0 {
            issues.push(AuditIssue {
                code: "audio_too_loud",
                severity: LintSeverity::Warning,
                at_ms: 0,
                message: format!("Integrated loudness is {:.1} LUFS (over-compressed/hot; target -18 to -13 LUFS)", lufs),
                fix: "Reduce master/BGM gain by 3-5 dB to avoid platform limiter pumping".into(),
            });
        }
    }
    for seg in &silence_segments {
        if seg.duration_ms >= 2500 {
            issues.push(AuditIssue {
                code: "audio_silence_gap",
                severity: LintSeverity::Info,
                at_ms: seg.start_ms,
                message: format!(
                    "Extended audio silence ({:.1}s at {:.2}s..{:.2}s)",
                    seg.duration_ms as f64 / 1000.0,
                    seg.start_ms as f64 / 1000.0,
                    seg.end_ms as f64 / 1000.0
                ),
                fix: "Verify narration timing or enable looping BGM with smooth fade/ducking".into(),
            });
        }
    }

    let metrics = AudioAuditMetrics {
        channels,
        sample_rate: AUDIO_SAMPLE_RATE,
        integrated_lufs,
        sample_peak_dbfs: (sample_peak_dbfs * 10.0).round() / 10.0,
        clipped_samples,
        loudness_range_lu,
        silence_segments,
    };
    (metrics, issues)
}

/// Default script-blind, muted visual review prompt checklist (prevents confirmation bias
/// when the authoring agent reviews its own screenplay output).
pub fn default_blind_review_checklist() -> Vec<String> {
    vec![
        "PASS A (MUTE + NO SCRIPT): Watch or inspect the rendered frames WITHOUT reading screenplay.json and WITH AUDIO MUTED.".into(),
        "1. Motion inventory: List every element that actually moved (pointer, camera pan/zoom, transitions, diagram packets, kinetic titles) and note any stutter or stepped cadence.".into(),
        "2. Cut & transition seams: Verify where every hard cut or dissolve occurs and confirm zero flash frames, clipped animations, or unintended black gaps.".into(),
        "3. Typography & layout: Read every visible caption, card, and callout literally; flag any clipping, low contrast, collision with spotlights/PiP, or 9:16 safe-zone overlap.".into(),
        "4. Privacy & evidence hygiene: Confirm all personal paths, emails, tokens, and sidebars stay covered across every frame including opening cover and fade transitions.".into(),
        "PASS B (AUDIO ON + DIFF AGAINST BRIEF): Re-watch with audio enabled; verify voiceover intelligibility, BGM ducking, beat-cut alignment, and diff Pass A observations against the Director Brief.".into(),
    ]
}

/// Run a complete post-render video & audio audit on an encoded `.mp4` / `.webm` / `.mov` file.
pub fn audit_video(path: &Path) -> Result<AuditReport> {
    audit_with_regions(path, &[], 18, None, None)
}

/// Run the regular full-video audit and optional region measurements in one decode pass.
pub fn audit_with_regions(
    path: &Path, regions: &[MotionRegion], threshold: u8, start_ms: Option<i64>, end_ms: Option<i64>,
) -> Result<AuditReport> {
    if !path.exists() {
        bail!("Video file not found: {}", path.display());
    }
    let info = inspect_video(path)?;
    let interval = (start_ms.unwrap_or(0), end_ms.unwrap_or(info.duration_ms.ceil() as i64));
    if interval.1 > info.duration_ms.ceil() as i64 {
        bail!("Motion audit interval exceeds video duration");
    }
    let mut sampler = regions::RegionSampler::new(regions, threshold, interval, info.width, info.height)?;
    let mut reader = VideoReader::open(path)?;
    let mut analyzer = VideoFrameAnalyzer::new(info.fps);

    while let Some((pts_ms, frame)) = reader.next_sequential()? {
        analyzer.push_frame(pts_ms, &frame);
        sampler.push(pts_ms, frame)?;
    }
    let motion_regions = sampler.finish()?;
    let color_scopes = analyzer.color_scopes()?;
    let (video, mut issues) = analyzer.finalize(info.duration_ms);

    let audio = if info.audio_streams > 0 && info.duration_ms > 0.0 {
        let dur_ms_i64 = info.duration_ms.ceil() as i64;
        let target_samples =
            ((info.duration_ms / 1000.0) * AUDIO_SAMPLE_RATE as f64).round().max(1.0) as i64;
        match extract_filtered_audio_f32(path, 0, 0, dur_ms_i64.max(1), target_samples) {
            Ok((pcm, channels)) => {
                let (am, a_issues) = analyze_audio_pcm_48k(&pcm, channels);
                issues.extend(a_issues);
                Some(am)
            }
            Err(err) => {
                // A present primary audio track that cannot be measured must not yield a
                // passing audit (e.g. 5.1 audio rejected by the mono/stereo extractor).
                // Videos with no audio stream remain eligible for a video-only pass above.
                issues.push(AuditIssue {
                    code: "audio_decode_warning",
                    severity: LintSeverity::Warning,
                    at_ms: 0,
                    message: format!(
                        "Primary audio stream is present but could not be measured for loudness/clipping: {err}"
                    ),
                    fix: "Provide a mono or stereo primary audio track (or mix down 5.1 to stereo) and re-encode; verify codec support via `stagecut inspect`".into(),
                });
                None
            }
        }
    } else {
        None
    };

    let (ok, score, warnings, infos) = score_audit(&issues);

    Ok(AuditReport {
        ok,
        score,
        warnings,
        infos,
        path: path.to_string_lossy().into_owned(),
        dimensions: [info.width, info.height],
        duration_ms: (info.duration_ms * 10.0).round() / 10.0,
        container_fps: (info.fps * 100.0).round() / 100.0,
        codec: info.codec,
        pixel_format: info.pixel_format,
        video,
        color_scopes,
        motion_regions,
        audio,
        issues,
        blind_review_checklist: default_blind_review_checklist(),
    })
}

/// Derive the pass verdict and score from the collected issues. Only warnings fail the
/// audit; an unmeasurable present audio track is emitted as a warning so it cannot pass.
fn score_audit(issues: &[AuditIssue]) -> (bool, u8, usize, usize) {
    let warnings = issues
        .iter()
        .filter(|i| i.severity == LintSeverity::Warning)
        .count();
    let infos = issues.len().saturating_sub(warnings);
    let penalty = (warnings * 18 + infos * 5).min(100) as u8;
    let score = 100_u8.saturating_sub(penalty);
    (warnings == 0, score, warnings, infos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn unmeasurable_present_audio_track_fails_the_audit() {
        let issues = vec![AuditIssue {
            code: "audio_decode_warning",
            severity: LintSeverity::Warning,
            at_ms: 0,
            message: "5.1 audio could not be measured".into(),
            fix: "mix down to stereo".into(),
        }];
        let (ok, score, warnings, infos) = score_audit(&issues);
        assert!(!ok, "a present but unmeasurable audio track must not pass");
        assert_eq!(warnings, 1);
        assert_eq!(infos, 0);
        assert!(score <= 82, "a warning must lower the score meaningfully, got {score}");

        // A clean video-only audit (no issues) still passes.
        assert_eq!(score_audit(&[]), (true, 100, 0, 0));
    }

    fn solid_moving_box(w: u32, h: u32, x_pos: u32, bg: [u8; 3]) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(w, h, Rgba([bg[0], bg[1], bg[2], 255]));
        for y in 20..(h.min(80)) {
            for x in x_pos..(x_pos + 60).min(w) {
                img.put_pixel(x, y, Rgba([240, 220, 40, 255]));
            }
        }
        img
    }

    fn paint_rect(img: &mut RgbaImage, x_pos: u32, rect_w: u32, rect_h: u32, color: Rgba<u8>) {
        let y0 = (img.height() - rect_h) / 2;
        for y in y0..(y0 + rect_h).min(img.height()) {
            for x in x_pos..(x_pos + rect_w).min(img.width()) {
                img.put_pixel(x, y, color);
            }
        }
    }

    fn assert_continuous_motion_is_not_a_duplicate(rect_w: u32, rect_h: u32) {
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        let mut frame = RgbaImage::from_pixel(1920, 1080, Rgba([37, 39, 45, 255]));
        for f in 0..240u32 {
            let pts_ms = f as f64 * (1000.0 / 60.0);
            paint_rect(&mut frame, 192 + f * 6, rect_w, rect_h, Rgba([240, 240, 240, 255]));
            analyzer.push_frame(pts_ms, &frame);
            paint_rect(&mut frame, 192 + f * 6, rect_w, rect_h, Rgba([37, 39, 45, 255]));
        }
        let (metrics, issues) = analyzer.finalize(4000.0);
        assert_eq!(metrics.unique_frames, 240, "every moving frame must be unique: {metrics:?}");
        assert!(metrics.freeze_segments.is_empty(), "continuous motion must not look frozen: {metrics:?}");
        assert!(!metrics.cadence_mismatch, "continuous motion must not look like 2:3 cadence: {metrics:?}");
        assert!(!issues.iter().any(|issue| issue.code == "cadence_mismatch"));
    }

    #[test]
    fn issue_50_small_continuous_motion_is_not_a_freeze() {
        assert_continuous_motion_is_not_a_duplicate(30, 36);
    }

    #[test]
    fn issue_50_medium_continuous_motion_is_not_a_cadence_mismatch() {
        assert_continuous_motion_is_not_a_duplicate(290, 390);
    }

    #[test]
    fn sub_grid_images_preserve_static_and_local_motion_signatures() {
        let base = RgbaImage::from_pixel(2, 1, Rgba([40, 40, 40, 255]));
        let mut changed = base.clone();
        changed.put_pixel(1, 0, Rgba([240, 240, 240, 255]));
        let first = FrameSignature::extract(0.0, &base);
        let repeated = FrameSignature::extract(1.0, &base);
        let moved = FrameSignature::extract(2.0, &changed);
        assert_eq!(first.luma_mad(&repeated), 0.0);
        assert!(first.luma_mad(&moved) > DUP_MAD_THRESHOLD);
    }

    #[test]
    fn detects_24fps_in_60fps_cadence_mismatch_stutter() {
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        // Simulate 24fps motion held inside 60fps container (2:3 pulldown pattern: 2,3,2,3...)
        let mut src_idx = 0u32;
        let mut held = 0u32;
        let mut next_hold = 2u32;
        for f in 0..90 {
            let pts_ms = f as f64 * (1000.0 / 60.0);
            let x = (src_idx * 8) % 240;
            let frame = solid_moving_box(320, 180, x, [22, 30, 46]);
            analyzer.push_frame(pts_ms, &frame);
            held += 1;
            if held >= next_hold {
                src_idx += 1;
                held = 0;
                next_hold = if next_hold == 2 { 3 } else { 2 };
            }
        }
        let (metrics, issues) = analyzer.finalize(1500.0);
        assert!(metrics.cadence_mismatch, "expected cadence mismatch: {metrics:?}");
        assert!(
            metrics.effective_motion_fps < 30.0 && metrics.effective_motion_fps > 18.0,
            "expected ~24fps effective motion, got {}",
            metrics.effective_motion_fps
        );
        assert!(issues.iter().any(|i| i.code == "cadence_mismatch"));
    }

    #[test]
    fn scene_cadence_separates_intentional_cli_holds_from_motion_loss() {
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        let mut f = 0usize;
        // Three 240-frame perfect-motion scenes separated by 1s intentional
        // CLI holds whose duplicate frames inflate the global cadence summary.
        for scene in 0..3u32 {
            for i in 0..240u32 {
                let pts_ms = f as f64 * (1000.0 / 60.0);
                let frame = solid_moving_box(640, 360, 20 + scene * 80 + (i % 60) * 10, [37, 39, 45]);
                analyzer.push_frame(pts_ms, &frame);
                f += 1;
            }
            if scene < 2 {
                let hold = solid_moving_box(640, 360, 20 + scene * 80 + 59 * 10, [37, 39, 45]);
                for _ in 0..60 {
                    let pts_ms = f as f64 * (1000.0 / 60.0);
                    analyzer.push_frame(pts_ms, &hold);
                    f += 1;
                }
            }
        }
        let (metrics, _) = analyzer.finalize(f as f64 * (1000.0 / 60.0));
        assert!(metrics.cadence_mismatch, "global summary must still report honestly: {metrics:?}");
        assert_eq!(metrics.scene_cadence.len(), 5, "{metrics:?}");
        assert!(metrics.scene_cadence.iter().any(|s| s.static_hold));
        for scene in &metrics.scene_cadence {
            if !scene.static_hold && scene.duration_ms >= 1000 {
                assert!(!scene.cadence_mismatch, "motion scene must not be flagged: {scene:?}");
            }
        }
    }

    #[test]
    fn scene_cadence_trailing_static_hold_is_not_flagged_or_split_into_one_frame() {
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        let motion = solid_moving_box(320, 180, 20, [22, 30, 46]);
        for f in 0..60 {
            let pts_ms = f as f64 * (1000.0 / 60.0);
            let frame = solid_moving_box(320, 180, 20 + (f as u32) * 4, [22, 30, 46]);
            analyzer.push_frame(pts_ms, &frame);
        }
        // 1s deliberate hold at the end of the clip.
        for f in 60..120 {
            analyzer.push_frame(f as f64 * (1000.0 / 60.0), &motion);
        }
        let (metrics, _) = analyzer.finalize(2000.0);
        assert_eq!(metrics.scene_cadence.len(), 2, "{metrics:?}");
        assert!(!metrics.scene_cadence[0].static_hold);
        assert!(!metrics.scene_cadence[0].cadence_mismatch);
        assert!(metrics.scene_cadence[1].static_hold);
        assert!(!metrics.scene_cadence[1].cadence_mismatch);
        assert!(metrics.scene_cadence[1].duration_ms >= 950);
    }

    #[test]
    fn scene_cadence_still_detects_true_stutter_inside_motion_scene() {
        let mut analyzer = VideoFrameAnalyzer::new(60.0);
        let mut src_idx = 0u32;
        let mut held = 0u32;
        let mut next_hold = 2u32;
        for f in 0..90 {
            let pts_ms = f as f64 * (1000.0 / 60.0);
            let x = (src_idx * 8) % 240;
            let frame = solid_moving_box(320, 180, x, [22, 30, 46]);
            analyzer.push_frame(pts_ms, &frame);
            held += 1;
            if held >= next_hold {
                src_idx += 1;
                held = 0;
                next_hold = if next_hold == 2 { 3 } else { 2 };
            }
        }
        let (metrics, _) = analyzer.finalize(1500.0);
        assert_eq!(metrics.scene_cadence.len(), 1);
        assert!(metrics.scene_cadence[0].cadence_mismatch);
    }

    #[test]
    fn detects_flash_frame_and_freeze_hold() {
        let mut analyzer = VideoFrameAnalyzer::new(10.0);
        let base = solid_moving_box(160, 90, 40, [30, 40, 60]);
        let white = RgbaImage::from_pixel(160, 90, Rgba([250, 250, 250, 255]));
        for f in 0..45 {
            let pts = f as f64 * 100.0;
            if f == 2 {
                analyzer.push_frame(pts, &white);
            } else {
                analyzer.push_frame(pts, &base);
            }
        }
        let (metrics, issues) = analyzer.finalize(4500.0);
        assert!(!metrics.flash_frames_ms.is_empty(), "expected flash frame detection");
        assert!(!metrics.freeze_segments.is_empty(), "expected >3.5s freeze segment");
        assert!(issues.iter().any(|i| i.code == "flash_frame"));
        assert!(issues.iter().any(|i| i.code == "static_dead_frame"));
    }

    #[test]
    fn measures_bs1770_lufs_and_clipping() {
        // 1 kHz sine at -14 dBFS RMS (~0.282 peak) should measure around -14 LUFS with 0 clipping.
        let sr = AUDIO_SAMPLE_RATE as usize;
        let mut pcm = Vec::with_capacity(sr * 2 * 2);
        for i in 0..(sr * 2) {
            let t = i as f32 / sr as f32;
            let s = (std::f32::consts::TAU * 1000.0 * t).sin() * 0.25;
            pcm.push(s);
            pcm.push(s);
        }
        let (metrics, issues) = analyze_audio_pcm_48k(&pcm, 2);
        let lufs = metrics.integrated_lufs.expect("expected finite LUFS");
        assert!(
            (-16.0..=-10.0).contains(&lufs),
            "expected ~-12..-14 LUFS for stereo 0.25-amp 1kHz sine, got {lufs}"
        );
        assert_eq!(metrics.clipped_samples, 0);
        assert!(!issues.iter().any(|i| i.code == "audio_clipping"));

        // Clipped square-ish burst triggers warning.
        let loud = vec![1.0_f32; sr * 2];
        let (loud_m, loud_issues) = analyze_audio_pcm_48k(&loud, 2);
        assert!(loud_m.clipped_samples > 0);
        assert!(loud_issues.iter().any(|i| i.code == "audio_clipping"));
    }

    #[test]
    fn video_frame_analyzer_reports_objective_color_scopes() {
        let mut analyzer = VideoFrameAnalyzer::new(30.0);
        let gray = RgbaImage::from_pixel(32, 32, Rgba([128, 128, 128, 255]));
        let warm = RgbaImage::from_pixel(32, 32, Rgba([210, 120, 70, 255]));
        analyzer.push_frame(0.0, &gray);
        let neutral = analyzer.color_scopes().unwrap();
        assert_eq!(neutral.samples, 1024);
        assert!(neutral.mean_rb_bias.abs() < 1e-3);
        assert_eq!(neutral.mean_rgb, [128.0, 128.0, 128.0]);
        analyzer.push_frame(33.0, &warm);
        let mixed = analyzer.color_scopes().unwrap();
        assert_eq!(mixed.samples, 2048);
        assert!(mixed.mean_rgb[0] > neutral.mean_rgb[0]);
        assert!(mixed.mean_rb_bias > 0.0);
        assert!(ColorScopes::average(&[]).is_err());
    }
}

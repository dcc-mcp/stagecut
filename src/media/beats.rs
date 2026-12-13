//! Pure-Rust audio onset and beat/BPM detector for rhythmic vlog assembly.

use std::path::Path;

use anyhow::{bail, Result};
use serde::Serialize;

use super::audio::{audio_duration_ms, extract_filtered_audio_f32, AUDIO_SAMPLE_RATE};

#[derive(Debug, Clone, Serialize)]
pub struct BeatReport {
    pub path: String,
    pub duration_ms: f64,
    pub bpm: f64,
    pub beat_interval_ms: f64,
    pub beats_ms: Vec<i64>,
}

/// Detect dominant beat timestamps and BPM from an audio or video file.
pub fn detect_beats(path: &Path) -> Result<BeatReport> {
    let duration_ms = audio_duration_ms(path)?;
    if duration_ms <= 0.0 || !duration_ms.is_finite() {
        bail!("Invalid audio duration for beat detection");
    }
    // Cap analysis window at 180 seconds for fast bounded memory
    let analyze_ms = duration_ms.min(180_000.0);
    let target_samples = ((analyze_ms / 1000.0) * AUDIO_SAMPLE_RATE as f64).round() as i64;
    let (pcm, channels) =
        extract_filtered_audio_f32(path, 0, 0, analyze_ms.round() as i64, target_samples)?;
    let ch = channels.max(1) as usize;

    // Convert to mono and apply a 1-pole low-pass filter (~160 Hz) to emphasize kick/bass transients
    let dt = 1.0 / AUDIO_SAMPLE_RATE as f32;
    let rc = 1.0 / (std::f32::consts::TAU * 160.0);
    let alpha = dt / (rc + dt);
    let mut lp = 0.0_f32;

    let hop_samples = (AUDIO_SAMPLE_RATE as usize) / 100; // 10 ms frames
    let total_samples = pcm.len() / ch;
    let num_frames = total_samples / hop_samples;
    if num_frames < 10 {
        return Ok(BeatReport {
            path: path.to_string_lossy().into_owned(),
            duration_ms,
            bpm: 120.0,
            beat_interval_ms: 500.0,
            beats_ms: vec![0],
        });
    }

    let mut energies = Vec::with_capacity(num_frames);
    for f in 0..num_frames {
        let base = f * hop_samples;
        let mut sum_sq = 0.0_f32;
        for s in 0..hop_samples {
            let idx = (base + s) * ch;
            let mono = if ch == 2 {
                0.5 * (pcm[idx] + pcm[idx + 1])
            } else {
                pcm[idx]
            };
            lp += alpha * (mono - lp);
            // Blend low-pass kick energy with transient full-band energy
            let combined = lp * 0.75 + mono * 0.25;
            sum_sq += combined * combined;
        }
        energies.push((sum_sq / hop_samples as f32).sqrt());
    }

    // Positive spectral/energy flux
    let mut flux = vec![0.0_f32; num_frames];
    for i in 1..num_frames {
        flux[i] = (energies[i] - energies[i - 1]).max(0.0);
    }

    // Adaptive moving average threshold (window = +-15 frames = +-150ms) + local peak pick
    let mut beats_ms = Vec::new();
    let min_gap_frames = 30_usize; // 300ms minimum inter-beat interval (<= 200 BPM)
    let mut last_beat_frame: Option<usize> = None;
    let global_mean = flux.iter().sum::<f32>() / num_frames as f32;

    for i in 1..num_frames.saturating_sub(1) {
        let win_lo = i.saturating_sub(15);
        let win_hi = (i + 16).min(num_frames);
        let local_mean = flux[win_lo..win_hi].iter().sum::<f32>() / (win_hi - win_lo) as f32;
        let threshold = (local_mean * 1.45).max(global_mean * 1.2).max(1e-4);

        if flux[i] > threshold && flux[i] >= flux[i - 1] && flux[i] >= flux[i + 1] {
            if last_beat_frame.is_none_or(|prev| i - prev >= min_gap_frames) {
                beats_ms.push((i as i64) * 10);
                last_beat_frame = Some(i);
            }
        }
    }

    // Estimate dominant BPM from inter-beat intervals via simple histogram in 60..=180 BPM
    let bpm = estimate_bpm(&beats_ms);
    let beat_interval_ms = 60_000.0 / bpm;

    Ok(BeatReport {
        path: path.to_string_lossy().into_owned(),
        duration_ms,
        bpm,
        beat_interval_ms,
        beats_ms,
    })
}

fn estimate_bpm(beats_ms: &[i64]) -> f64 {
    if beats_ms.len() < 2 {
        return 120.0;
    }
    let mut bins = vec![0_u32; 121]; // 60..=180 BPM
    for w in beats_ms.windows(2) {
        let dt = (w[1] - w[0]) as f64;
        if dt <= 0.0 {
            continue;
        }
        let mut bpm = 60_000.0 / dt;
        while bpm < 60.0 {
            bpm *= 2.0;
        }
        while bpm > 180.0 {
            bpm *= 0.5;
        }
        let idx = (bpm.round() as i32 - 60).clamp(0, 120) as usize;
        bins[idx] += 1;
        if idx > 0 {
            bins[idx - 1] += 1;
        }
        if idx < 120 {
            bins[idx + 1] += 1;
        }
    }
    let best_idx = bins
        .iter()
        .enumerate()
        .max_by_key(|(_, &c)| c)
        .map(|(i, _)| i)
        .unwrap_or(60);
    (best_idx + 60) as f64
}

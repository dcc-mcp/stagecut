//! Optional, deterministic audio polish for promotional copies.
//!
//! Evidence mode is untouched: every filter in this module is off unless a
//! screenplay explicitly opts in with `edit.audio_polish`. No network service,
//! external binary, or learned model is required; the implementation uses
//! first-order IIR EQ, raised-cosine continuous fades, and an oversampled
//! true-peak limiter calibrated with BS.1770-4 integrated loudness.

use std::f64::consts::TAU;

use anyhow::{bail, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::audit::analyze_audio_pcm_48k;
use super::audio::AUDIO_SAMPLE_RATE;

const SR: f64 = AUDIO_SAMPLE_RATE as f64;
const OVERSAMPLE: usize = 4;

fn default_target_lufs() -> f64 {
    -16.0
}

fn default_true_peak_dbtp() -> f64 {
    -1.5
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AudioPolishMode {
    /// Keep the mixed audio sample-for-sample unchanged (deterministic default).
    #[default]
    Off,
    /// Continuous fades plus true-peak normalization, preserving spectral balance.
    Gentle,
    /// Adds high-pass rumble cleanup, gentle de-harsh warmth, active loudness
    /// leveling, soft-knee compression, continuous fades and true-peak limiting.
    Balanced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioPolishConfig {
    #[serde(default)]
    pub mode: AudioPolishMode,
    /// Target integrated loudness in LUFS for `balanced` mode (-30..-9).
    #[serde(default = "default_target_lufs")]
    #[schemars(range(min = -30.0, max = -9.0))]
    pub target_lufs: f64,
    /// Ceiling for 4x oversampled true peak in dBTP (-6..-0.1).
    #[serde(default = "default_true_peak_dbtp")]
    #[schemars(range(min = -6.0, max = -0.1))]
    pub true_peak_dbtp: f64,
    /// Continuous raised-cosine fade-in at story start, in milliseconds.
    #[serde(default)]
    #[schemars(range(min = 0, max = 5000))]
    pub fade_in_ms: u32,
    /// Continuous raised-cosine fade-out at story end, in milliseconds.
    #[serde(default)]
    #[schemars(range(min = 0, max = 5000))]
    pub fade_out_ms: u32,
}

impl Default for AudioPolishConfig {
    fn default() -> Self {
        Self {
            mode: AudioPolishMode::Off,
            target_lufs: default_target_lufs(),
            true_peak_dbtp: default_true_peak_dbtp(),
            fade_in_ms: 0,
            fade_out_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AudioPolishMetrics {
    pub mode: AudioPolishMode,
    pub input_lufs: Option<f64>,
    pub output_lufs: Option<f64>,
    pub input_true_peak_dbfs: f64,
    pub output_true_peak_dbfs: f64,
    pub gain_db: f64,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
}

/// Apply the configured polish in place on interleaved 48 kHz stereo PCM.
/// Returns measured before/after metrics only when a non-`off` mode ran.
pub fn polish_mixed_pcm(pcm: &mut [f32], config: Option<&AudioPolishConfig>) -> Result<Option<AudioPolishMetrics>> {
    let Some(cfg) = config else {
        return Ok(None);
    };
    if cfg.mode == AudioPolishMode::Off {
        return Ok(None);
    }
    if pcm.is_empty() {
        return Ok(None);
    }
    if !pcm.len().is_multiple_of(2) {
        bail!("Audio polish expects interleaved stereo PCM");
    }
    let ceiling = 10.0_f64.powf(cfg.true_peak_dbtp / 20.0) as f32;
    let input_lufs = analyze_audio_pcm_48k(pcm, 2).0.integrated_lufs;
    let input_true_peak = true_peak_dbfs(pcm);

    if cfg.mode == AudioPolishMode::Balanced {
        eq_and_level(pcm, cfg.target_lufs);
    }

    // Measure loudness again after EQ/leveling, then apply a single bounded makeup
    // gain that never pushes the oversampled true peak past the ceiling.
    let pre_master_lufs = analyze_audio_pcm_48k(pcm, 2).0.integrated_lufs;
    let makeup_lufs = match (pre_master_lufs, cfg.mode) {
        (Some(lufs), AudioPolishMode::Balanced) if lufs > -60.0 => {
            10.0_f64.powf((cfg.target_lufs - lufs) / 20.0)
        }
        _ => 1.0,
    };
    // Makeup gain may raise quiet mixes. The oversampled true-peak limiter below
    // enforces the ceiling on transients without sacrificing overall loudness.
    let gain = makeup_lufs.clamp(0.05, 16.0) as f32;
    for s in pcm.iter_mut() {
        *s *= gain;
    }

    apply_continuous_fades(pcm, cfg.fade_in_ms, cfg.fade_out_ms);
    limit_true_peak(pcm, ceiling);

    let output = analyze_audio_pcm_48k(pcm, 2).0;
    Ok(Some(AudioPolishMetrics {
        mode: cfg.mode,
        input_lufs,
        output_lufs: output.integrated_lufs,
        input_true_peak_dbfs: input_true_peak,
        output_true_peak_dbfs: true_peak_dbfs(pcm),
        gain_db: 20.0 * (gain as f64).log10(),
        fade_in_ms: cfg.fade_in_ms,
        fade_out_ms: cfg.fade_out_ms,
    }))
}

/// First-order high-pass + de-harsh low-pass + active-speech RMS leveling and
/// soft-knee compression, all deterministic and sample-rate fixed at 48 kHz.
fn eq_and_level(pcm: &mut [f32], target_lufs: f64) {
    let frames = pcm.len() / 2;
    let rc_hp = 1.0 / (TAU * 85.0);
    let dt = 1.0 / SR;
    let a_hp = (rc_hp / (rc_hp + dt)) as f32;
    let a_lp = ((TAU * 7500.0 * dt) / (TAU * 7500.0 * dt + 1.0)) as f32;

    let mut prev_in = [0.0_f32; 2];
    let mut hp_state = [0.0_f32; 2];
    let mut lp_state = [0.0_f32; 2];
    let mut active_sq = 0.0_f64;
    let mut active_n = 0_usize;

    for f in 0..frames {
        for ch in 0..2 {
            let idx = f * 2 + ch;
            let x = pcm[idx];
            let hp = a_hp * (hp_state[ch] + x - prev_in[ch]);
            prev_in[ch] = x;
            hp_state[ch] = hp;
            let warm = lp_state[ch] + a_lp * (hp - lp_state[ch]);
            lp_state[ch] = warm;
            let blended = hp * 0.35 + warm * 0.65;
            pcm[idx] = blended;
            if blended.abs() > 0.012 {
                active_sq += (blended as f64) * (blended as f64);
                active_n += 1;
            }
        }
    }

    let target_rms = 10.0_f64.powf(target_lufs / 20.0).clamp(0.08, 0.22) as f32;
    let gain = if active_n > 240 {
        let rms = (active_sq / active_n as f64).sqrt() as f32;
        if rms > 0.008 {
            (target_rms / rms).clamp(0.75, 3.0)
        } else {
            1.0
        }
    } else {
        1.0
    };
    let thresh = 0.42_f32;
    for s in pcm.iter_mut() {
        let x = *s * gain;
        let ax = x.abs();
        *s = if ax > thresh {
            x.signum() * (thresh + (ax - thresh) / 2.5)
        } else {
            x
        };
    }
}

/// Raised-cosine fade-in and fade-out over the whole rendered story window.
fn apply_continuous_fades(pcm: &mut [f32], fade_in_ms: u32, fade_out_ms: u32) {
    let frames = pcm.len() / 2;
    let fin = ((fade_in_ms as f64 / 1000.0) * SR).round().min(frames as f64) as usize;
    let fout = ((fade_out_ms as f64 / 1000.0) * SR).round().min(frames as f64) as usize;
    for f in 0..frames {
        let mut env = 1.0_f32;
        if fin > 0 && f < fin {
            env *= 0.5 - 0.5 * (std::f32::consts::PI * f as f32 / fin as f32).cos();
        }
        if fout > 0 && frames - f <= fout {
            let t = (frames - f) as f32 / fout as f32;
            env *= 0.5 - 0.5 * (std::f32::consts::PI * t).cos();
        }
        if env < 1.0 {
            let idx = f * 2;
            pcm[idx] *= env;
            pcm[idx + 1] *= env;
        }
    }
}

/// Cubic Hermite 4x oversampled inter-sample peak in linear amplitude.
fn true_peak(pcm: &[f32]) -> f32 {
    let frames = pcm.len() / 2;
    if frames == 0 {
        return 0.0;
    }
    let mut peak = 0.0_f32;
    for ch in 0..2 {
        let sample = |i: isize| -> f32 {
            if i < 0 {
                pcm[ch].abs()
            } else if i >= frames as isize {
                pcm[(frames - 1) * 2 + ch].abs()
            } else {
                pcm[i as usize * 2 + ch].abs()
            }
        };
        for f in 0..frames {
            let x0 = sample(f as isize - 1);
            let x1 = sample(f as isize);
            let x2 = sample(f as isize + 1);
            let x3 = sample(f as isize + 2);
            // Estimate peak of the cubic segment through x0..x3 by dense evaluation.
            for k in 0..OVERSAMPLE {
                let t = k as f32 / OVERSAMPLE as f32;
                let t2 = t * t;
                let t3 = t2 * t;
                let v = 0.5 * ((2.0 * x1)
                    + (-x0 + x2) * t
                    + (2.0 * x0 - 5.0 * x1 + 4.0 * x2 - x3) * t2
                    + (-x0 + 3.0 * x1 - 3.0 * x2 + x3) * t3);
                peak = peak.max(v);
            }
        }
    }
    peak
}

fn true_peak_dbfs(pcm: &[f32]) -> f64 {
    let peak = true_peak(pcm) as f64;
    if peak > 1e-12 { 20.0 * peak.log10() } else { -120.0 }
}

/// Soft-knee true-peak limiter: only samples above 80% of the ceiling are
/// compressed, and the output is hard-bounded at the ceiling.
fn limit_true_peak(pcm: &mut [f32], ceiling: f32) {
    let knee = ceiling * 0.80;
    if true_peak(pcm) <= ceiling {
        return;
    }
    // Iterative bounded soft-knee pass; two rounds converge for typical peaks.
    for _ in 0..2 {
        if true_peak(pcm) <= ceiling {
            break;
        }
        for s in pcm.iter_mut() {
            let ax = s.abs();
            if ax > knee {
                let over = ax - knee;
                let headroom = ceiling - knee;
                *s = s.signum() * (knee + headroom * (over / (over + headroom)).tanh());
            }
        }
    }
    for s in pcm.iter_mut() {
        *s = s.clamp(-ceiling, ceiling);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f32, freq: f64, frames: usize) -> Vec<f32> {
        let mut pcm = Vec::with_capacity(frames * 2);
        for f in 0..frames {
            let s = (amp as f64 * (TAU * freq * f as f64 / SR).sin()) as f32;
            pcm.extend_from_slice(&[s, s]);
        }
        pcm
    }

    #[test]
    fn off_mode_keeps_pcm_identical() {
        let mut pcm = sine(0.2, 440.0, 480);
        let original = pcm.clone();
        let out = polish_mixed_pcm(&mut pcm, Some(&AudioPolishConfig::default())).unwrap();
        assert!(out.is_none());
        assert_eq!(pcm, original);
    }

    #[test]
    fn gentle_mode_normalizes_true_peak_and_fades_continuously() {
        let cfg = AudioPolishConfig {
            mode: AudioPolishMode::Gentle,
            true_peak_dbtp: -3.0,
            fade_in_ms: 100,
            fade_out_ms: 100,
            ..Default::default()
        };
        let mut pcm = sine(0.9, 1000.0, 4800);
        let metrics = polish_mixed_pcm(&mut pcm, Some(&cfg)).unwrap().unwrap();
        assert!(metrics.output_true_peak_dbfs <= -2.9, "{metrics:?}");
        assert!(pcm[0].abs() < 1e-6);
        assert!(pcm[pcm.len() - 2].abs() < 1e-6);
    }

    #[test]
    fn balanced_mode_lifts_quiet_mix_toward_target_lufs() {
        let cfg = AudioPolishConfig {
            mode: AudioPolishMode::Balanced,
            target_lufs: -16.0,
            true_peak_dbtp: -1.5,
            ..Default::default()
        };
        let mut pcm = sine(0.02, 440.0, 48_000);
        let input_lufs = analyze_audio_pcm_48k(&pcm, 2).0.integrated_lufs.unwrap();
        let metrics = polish_mixed_pcm(&mut pcm, Some(&cfg)).unwrap().unwrap();
        let output_lufs = metrics.output_lufs.unwrap();
        assert!(output_lufs > input_lufs + 10.0, "{input_lufs} -> {output_lufs}");
        assert!(metrics.output_true_peak_dbfs <= -1.4, "{metrics:?}");
    }
}

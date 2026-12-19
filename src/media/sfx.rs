//! Procedural 48 kHz UI/transition SFX synthesis, BGM mixing, and dynamic voiceover sidechain ducking.

use std::f32::consts::TAU;
use std::path::Path;

use anyhow::Result;

use super::audio::{
    audio_duration_ms, extract_filtered_audio_f32, pcm_buffer, AudioWindow, AUDIO_SAMPLE_RATE,
};
use crate::model::{CompiledStory, MappedPointerEvent};
use crate::screenplay::{Button, SoundConfig};

const SR: f32 = AUDIO_SAMPLE_RATE as f32;

/// Mix source/scene audio, procedural SFX, and BGM (with RMS voiceover ducking) into 48 kHz stereo PCM.
pub(crate) fn mix_soundscape(
    story: &CompiledStory,
    sound: Option<&SoundConfig>,
    base_audio: Option<(Vec<f32>, i32)>,
    narration_pcm: Option<&[f32]>,
    window: AudioWindow,
    source_gain: f32,
) -> Result<(Vec<f32>, i32)> {
    let (mut mix, _) = pcm_buffer(window.len, 2)?;
    mix.resize(window.len as usize * 2, 0.0);
    let story_samples = window.len;
    // Procedural SFX events are authored in story time; the window buffer starts at
    // `window.start`, so subtract that offset before placing each effect.
    let window_start_ms = window.start_ms();

    // 1. Base recording / scene audio
    if let Some((src_pcm, src_ch)) = base_audio {
        add_scaled(&mut mix, &src_pcm, src_ch.max(1) as usize, source_gain);
    }

    // 2. Narration / dialogue track (mastered for broadcast clarity, also drives smooth BGM ducking)
    let polished_nar = narration_pcm.map(polish_voice_pcm);
    if let Some(ref nar) = polished_nar {
        for (dst, &s) in mix.iter_mut().zip(nar.iter()) {
            *dst += s;
        }
    }

    // 3. Procedural SFX (clicks, keystrokes, zoom/transition whooshes)
    if let Some(sfx) = sound.and_then(|s| s.sfx) {
        let g = sfx.gain.clamp(0.0, 2.0);
        if g > 1e-4 {
            if sfx.clicks {
                for ev in &story.pointer_events {
                    match ev {
                        MappedPointerEvent::Click { at_ms, button, .. } => {
                            let fx = render_click_sfx(*button, false);
                            mix_at_ms(&mut mix, &fx, *at_ms as f64 - window_start_ms, g);
                        }
                        MappedPointerEvent::DoubleClick { at_ms, second_at_ms, button, .. } => {
                            let fx = render_click_sfx(*button, false);
                            for t in [at_ms, second_at_ms] {
                                mix_at_ms(&mut mix, &fx, *t - window_start_ms, g);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if sfx.keystrokes {
                for (idx, ev) in story.input_events.iter().filter(|e| e.action != "mouse").enumerate() {
                    let fx = render_keystroke_sfx(idx as u64 + 1);
                    mix_at_ms(&mut mix, &fx, ev.start_ms as f64 - window_start_ms, g * 0.72);
                }
            }
            if sfx.transitions {
                // Whoosh on significant camera zoom transitions
                for w in story.camera.windows(2) {
                    if (w[1].zoom - w[0].zoom).abs() >= 0.18 {
                        let dur = (w[1].at_ms - w[0].at_ms).clamp(180, 460) as u32;
                        let fx = render_whoosh_sfx(dur);
                        mix_at_ms(&mut mix, &fx, w[0].at_ms as f64 - window_start_ms, g * 0.58);
                    }
                }
                // Whoosh on scene transitions
                for sc in &story.compiled_scenes {
                    if let Some(tr) = sc.transition_in {
                        let fx = render_whoosh_sfx(tr.duration_ms.clamp(160, 480));
                        mix_at_ms(&mut mix, &fx, sc.story_start_ms - window_start_ms, g * 0.55);
                    }
                }
            }
        }
    }

    // 4. BGM soundtrack with looping, fade-in/out, and voiceover sidechain ducking
    if let Some(bgm) = sound.and_then(|s| s.bgm.as_ref()) {
        let bgm_path = resolve_path(&story.root, Path::new(&bgm.path));
        let bgm_dur_ms = audio_duration_ms(&bgm_path)?;
        let read_ms = if bgm.loop_audio {
            bgm_dur_ms.min(story.story_duration_ms).round() as i64
        } else {
            story.story_duration_ms.min(bgm_dur_ms).round() as i64
        };
        let target_bgm_samples = ((read_ms as f64 / 1000.0) * SR as f64).round().max(1.0) as i64;
        let (bgm_pcm, bgm_ch) =
            extract_filtered_audio_f32(&bgm_path, 0, 0, read_ms, target_bgm_samples)?;

        // Compute silky lookahead + hold voice activity ducking curve from mastered narration
        let duck_linear = 10.0_f32.powf(bgm.duck_db.clamp(-36.0, 0.0) / 20.0);
        let duck_env = compute_duck_envelope(polished_nar.as_deref(), story_samples as usize, duck_linear);

        let bgm_frames = (bgm_pcm.len() / bgm_ch.max(1) as usize).max(1);
        let total_frames = story_samples as usize;
        let fade_in_frames = ((bgm.fade_in_ms as f64 / 1000.0) * SR as f64).round() as usize;
        let fade_out_frames = ((bgm.fade_out_ms as f64 / 1000.0) * SR as f64).round() as usize;
        let ch = bgm_ch.max(1) as usize;
        let xfade_frames = ((0.30 * SR).round() as usize).min(bgm_frames / 4);

        let sample_bgm = |frame_idx: usize| -> (f32, f32) {
            let f = frame_idx % bgm_frames;
            let l = bgm_pcm[f * ch];
            let r = if ch >= 2 { bgm_pcm[f * ch + 1] } else { l };
            (l, r)
        };

        // Story-time frame index this window begins at, so BGM phase and fade envelopes
        // stay aligned when only a slice is rendered.
        let window_start_frames = window.start.max(0) as usize;
        for f in 0..total_frames {
            let story_f = window_start_frames + f;
            // A non-looping track stops at its end in story time, not at the local frame
            // index: a slice starting past the track end must render no BGM.
            if !bgm.loop_audio && story_f >= bgm_frames {
                break;
            }
            let (mut l, mut r) = sample_bgm(story_f);
            // Equal-power 300ms crossfade at loop boundaries so BGM loops without clicks.
            if bgm.loop_audio && xfade_frames > 32 && story_f >= bgm_frames {
                let pos_in_loop = story_f % bgm_frames;
                if pos_in_loop < xfade_frames {
                    let t = pos_in_loop as f32 / xfade_frames as f32;
                    let w_in = (t * std::f32::consts::FRAC_PI_2).sin();
                    let w_out = (t * std::f32::consts::FRAC_PI_2).cos();
                    let tail_idx = bgm_frames - xfade_frames + pos_in_loop;
                    let (tl, tr) = sample_bgm(tail_idx);
                    l = l * w_in + tl * w_out;
                    r = r * w_in + tr * w_out;
                }
            }

            let mut env = bgm.gain * duck_env[f];
            if fade_in_frames > 0 && story_f < fade_in_frames {
                env *= story_f as f32 / fade_in_frames as f32;
            }
            let story_total = window_start_frames + total_frames;
            if fade_out_frames > 0 && story_total.saturating_sub(story_f) < fade_out_frames {
                env *= story_total.saturating_sub(story_f) as f32 / fade_out_frames as f32;
            }
            mix[f * 2] += l * env;
            mix[f * 2 + 1] += r * env;
        }
    }

    // 5. Soft peak limiter to guarantee zero clipping
    for sample in &mut mix {
        if sample.abs() > 0.85 {
            let sign = sample.signum();
            let over = (sample.abs() - 0.85) / 0.15;
            *sample = sign * (0.85 + 0.14 * over.tanh());
        }
    }

    Ok((mix, 2))
}

/// Broadcast vocal polish for narration PCM:
/// 1) 85 Hz 1st-order HPF to clean low rumble,
/// 2) 7.5 kHz gentle de-harsh LPF warmth (softens 24 kHz metallic TTS sibilance),
/// 3) Active-speech RMS leveling to -16 dBFS (0.16 RMS) + gentle soft-knee compressor.
pub fn polish_voice_pcm(raw: &[f32]) -> Vec<f32> {
    let frames = raw.len() / 2;
    if frames == 0 {
        return raw.to_vec();
    }
    let mut out = raw.to_vec();

    // 1. 85 Hz high-pass + 7.5 kHz gentle de-harsh low-pass
    let rc_hp = 1.0 / (TAU * 85.0);
    let dt = 1.0 / SR;
    let a_hp = rc_hp / (rc_hp + dt);
    let a_lp = (TAU * 7500.0 * dt) / (TAU * 7500.0 * dt + 1.0);

    let mut prev_in = [0.0_f32; 2];
    let mut hp_state = [0.0_f32; 2];
    let mut lp_state = [0.0_f32; 2];
    let mut active_sq = 0.0_f64;
    let mut active_n = 0_usize;

    for f in 0..frames {
        for ch in 0..2 {
            let x = out[f * 2 + ch];
            let hp = a_hp * (hp_state[ch] + x - prev_in[ch]);
            prev_in[ch] = x;
            hp_state[ch] = hp;
            let warm = lp_state[ch] + a_lp * (hp - lp_state[ch]);
            lp_state[ch] = warm;
            let blended = hp * 0.35 + warm * 0.65;
            out[f * 2 + ch] = blended;
            if blended.abs() > 0.012 {
                active_sq += (blended as f64) * (blended as f64);
                active_n += 1;
            }
        }
    }

    // 2. Smooth loudness leveling toward target active RMS 0.16 (~-16 dBFS)
    let gain = if active_n > 240 {
        let rms = (active_sq / active_n as f64).sqrt() as f32;
        if rms > 0.008 {
            (0.16 / rms).clamp(0.75, 2.15)
        } else {
            1.0
        }
    } else {
        1.0
    };

    // 3. Soft-knee vocal compressor (threshold 0.42, 2.5:1)
    let thresh = 0.42_f32;
    for s in &mut out {
        let x = *s * gain;
        let ax = x.abs();
        *s = if ax > thresh {
            let excess = ax - thresh;
            x.signum() * (thresh + excess / 2.5)
        } else {
            x
        }
        .clamp(-0.92, 0.92);
    }
    out
}

/// Compute silky per-sample BGM gain multiplier (1.0 when silent, `duck_linear` during speech)
/// using 120ms lookahead, 480ms intra-sentence hold, 110ms attack, and 680ms release.
pub fn compute_duck_envelope(
    narration_pcm: Option<&[f32]>,
    total_frames: usize,
    duck_linear: f32,
) -> Vec<f32> {
    let mut env = vec![1.0_f32; total_frames];
    let Some(nar) = narration_pcm else {
        return env;
    };
    let hop = (AUDIO_SAMPLE_RATE as usize) / 100; // 10ms hops
    let lookahead_hops = 12_usize; // 120ms lookahead before voice onset
    let hold_hops = 48_usize; // 480ms hold through short breaths/commas
    let attack_coeff = 1.0 - (-1.0 / (0.110 * SR)).exp();
    let release_coeff = 1.0 - (-1.0 / (0.680 * SR)).exp();

    let total_hops = (total_frames + hop - 1) / hop.max(1);
    let mut hop_rms = vec![0.0_f32; total_hops];
    for (hi, slot) in hop_rms.iter_mut().enumerate() {
        let cs = hi * hop;
        let ce = (cs + hop).min(total_frames);
        let mut sum_sq = 0.0_f32;
        let mut cnt = 0_usize;
        for f in cs..ce {
            let idx = f * 2;
            if idx + 1 < nar.len() {
                let m = 0.5 * (nar[idx] + nar[idx + 1]);
                sum_sq += m * m;
                cnt += 1;
            }
        }
        *slot = if cnt > 0 { (sum_sq / cnt as f32).sqrt() } else { 0.0 };
    }

    let mut hold_left = 0_usize;
    let mut cur_gain = 1.0_f32;
    for hi in 0..total_hops {
        let la_end = (hi + lookahead_hops + 1).min(total_hops);
        let active_now_or_soon = hop_rms[hi..la_end].iter().any(|&r| r > 0.010);
        if active_now_or_soon {
            hold_left = hold_hops;
        } else if hold_left > 0 {
            hold_left -= 1;
        }
        let target = if hold_left > 0 { duck_linear } else { 1.0 };
        let cs = hi * hop;
        let ce = (cs + hop).min(total_frames);
        for f in cs..ce {
            let c = if target < cur_gain {
                attack_coeff
            } else {
                release_coeff
            };
            cur_gain += c * (target - cur_gain);
            env[f] = cur_gain;
        }
    }
    env
}

/// Crisp tactile mouse click transient (stereo interleaved f32).
pub fn render_click_sfx(button: Button, double: bool) -> Vec<f32> {
    let single_samples = (0.032 * SR) as usize;
    let gap_samples = (0.095 * SR) as usize;
    let total = if double {
        single_samples + gap_samples
    } else {
        single_samples
    };
    let mut out = vec![0.0_f32; total * 2];
    let base_freq = match button {
        Button::Left => 1450.0_f32,
        Button::Right => 1050.0_f32,
        _ => 1250.0_f32,
    };
    let write_tap = |buf: &mut [f32], offset: usize, freq: f32| {
        for i in 0..single_samples {
            if offset + i >= total {
                break;
            }
            let t = i as f32 / SR;
            let env = (-t * 240.0).exp();
            let s = ((TAU * freq * t).sin() * 0.65 + (TAU * freq * 2.1 * t).sin() * 0.35) * env * 0.42;
            buf[(offset + i) * 2] += s;
            buf[(offset + i) * 2 + 1] += s;
        }
    };
    write_tap(&mut out, 0, base_freq);
    if double {
        write_tap(&mut out, gap_samples, base_freq * 1.12);
    }
    out
}

/// Soft mechanical keycap tap with subtle deterministic pitch variation.
pub fn render_keystroke_sfx(seed: u64) -> Vec<f32> {
    let len = (0.028 * SR) as usize;
    let mut out = vec![0.0_f32; len * 2];
    let jitter = ((seed.wrapping_mul(2654435761) % 21) as f32 - 10.0) * 14.0;
    let freq = 640.0 + jitter;
    for i in 0..len {
        let t = i as f32 / SR;
        let env = (-t * 260.0).exp();
        let thump = (TAU * freq * t).sin() * 0.7 + (TAU * (freq * 3.1) * t).sin() * 0.3;
        let s = thump * env * 0.30;
        out[i * 2] = s;
        out[i * 2 + 1] = s;
    }
    out
}

/// Smooth bandpass noise sweep for camera pans and transitions.
pub fn render_whoosh_sfx(duration_ms: u32) -> Vec<f32> {
    let dur_s = (duration_ms as f32 / 1000.0).clamp(0.10, 0.80);
    let len = (dur_s * SR) as usize;
    let mut out = vec![0.0_f32; len * 2];
    let mut rng = 0x1234_5678_9ABC_DEF0_u64;
    let mut lp1 = 0.0_f32;
    let mut lp2 = 0.0_f32;
    for i in 0..len {
        let u = i as f32 / len.max(1) as f32;
        let bell = (std::f32::consts::PI * u).sin().powf(1.6);
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let noise = ((rng & 0xFFFF) as f32 / 32768.0) - 1.0;
        let cutoff = 220.0 + 760.0 * bell;
        let a = (TAU * cutoff / SR).clamp(0.01, 0.5);
        lp1 += a * (noise - lp1);
        lp2 += (a * 0.5) * (lp1 - lp2);
        let s = (lp1 - lp2) * bell * 0.26;
        out[i * 2] = s;
        out[i * 2 + 1] = s;
    }
    out
}

fn mix_at_ms(dst: &mut [f32], fx: &[f32], at_ms: f64, gain: f32) {
    // `at_ms` is relative to the rendered window and may be negative for an effect that
    // started before the slice. Intersect the effect's signed interval with the window:
    // skip effects that ended before it, and skip the already-elapsed samples for a
    // partially overlapping effect instead of clamping the offset to zero.
    let start_frame = ((at_ms / 1000.0) * SR as f64).round() as i64;
    let total_frames = dst.len() / 2;
    let fx_frames = fx.len() / 2;
    let skip = start_frame.max(0);
    let begin = (-start_frame).max(0) as usize; // elapsed fx frames before the window
    for i in begin..fx_frames {
        let f = skip as usize + (i - begin);
        if f >= total_frames {
            break;
        }
        dst[f * 2] += fx[i * 2] * gain;
        dst[f * 2 + 1] += fx[i * 2 + 1] * gain;
    }
}

fn add_scaled(dst: &mut [f32], src: &[f32], channels: usize, gain: f32) {
    let total_frames = (dst.len() / 2).min(src.len() / channels);
    for f in 0..total_frames {
        let l = src[f * channels];
        let r = if channels >= 2 {
            src[f * channels + 1]
        } else {
            l
        };
        dst[f * 2] += l * gain;
        dst[f * 2 + 1] += r * gain;
    }
}

fn resolve_path(root: &Path, p: &Path) -> std::path::PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::mix_at_ms;

    #[test]
    fn expired_effect_is_not_placed_at_slice_start() {
        // A click authored at 1000 ms in a slice starting at 10000 ms lands at
        // -9000 ms: it ended before the slice and must not play at frame zero.
        let mut dst = vec![0.0f32; 480 * 2]; // 10 ms window
        let fx = vec![1.0f32; 480 * 2]; // 10 ms effect
        mix_at_ms(&mut dst, &fx, -9000.0, 1.0);
        assert!(dst.iter().all(|&s| s == 0.0), "expired effect must be skipped");
    }

    #[test]
    fn partially_overlapping_effect_skips_elapsed_samples() {
        // A 5 ms effect starting 2.5 ms before a 10 ms window contributes only its
        // trailing 2.5 ms; the elapsed half must not be re-played at frame zero.
        let mut dst = vec![0.0f32; 480 * 2]; // 10 ms window (480 frames)
        let fx = vec![1.0f32; 240 * 2]; // 5 ms effect (240 frames)
        mix_at_ms(&mut dst, &fx, -2.5, 1.0);
        // Only the first 120 frames (effect frames 120..240) should be audible.
        for f in 0..120 {
            assert_eq!(dst[f * 2], 1.0, "overlapping effect tail missing at frame {f}");
        }
        for f in 120..480 {
            assert_eq!(dst[f * 2], 0.0, "elapsed samples leaked at frame {f}");
        }
    }
}

//! Story-time dialogue and UTF-8 subtitle sidecars.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tempfile::NamedTempFile;

use super::audio::{extract_filtered_audio_f32, pcm_buffer, AudioWindow, AUDIO_SAMPLE_RATE};

const SAMPLES_PER_MS: i64 = AUDIO_SAMPLE_RATE as i64 / 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Narration {
    version: u32,
    #[serde(default = "unity")]
    source_audio_gain: f32,
    cues: Vec<Cue>,
    #[serde(skip)]
    root: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cue {
    start_ms: i64,
    end_ms: i64,
    #[serde(default)]
    audio: Option<Voice>,
    #[serde(default = "unity")]
    gain: f32,
    #[serde(default)]
    subtitles: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Voice {
    Recorded {
        path: PathBuf,
        #[serde(default)]
        offset_ms: i64,
    },
    Piper {
        model: PathBuf,
        text: String,
        speaker: Option<u32>,
    },
    EdgeTts {
        voice: String,
        text: String,
        #[serde(default)]
        rate: i32,
    },
    SystemTts {
        #[serde(default)]
        voice: Option<String>,
        text: String,
        #[serde(default)]
        rate: i32,
    },
    GeminiTts {
        #[serde(default)]
        voice: Option<String>,
        text: String,
        #[serde(default)]
        model: Option<String>,
    },
    OpenAiTts {
        #[serde(default)]
        voice: Option<String>,
        text: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        instructions: Option<String>,
    },
    ElevenLabs {
        voice_id: String,
        text: String,
        #[serde(default)]
        model_id: Option<String>,
    },
}

fn unity() -> f32 {
    1.0
}

fn valid_language(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(primary) = parts.next() else {
        return false;
    };
    (2..=8).contains(&primary.len())
        && primary.bytes().all(|c| c.is_ascii_alphabetic())
        && parts.all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_alphanumeric())
        })
        && tag.len() <= 63
}

impl Narration {
    pub(crate) fn load(path: &Path, story_duration_ms: f64) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Read narration {}", path.display()))?;
        let mut plan: Self = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .context("Parse narration manifest")?;
        plan.root = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        if plan.version != 1 || plan.cues.is_empty() {
            bail!("Narration requires version 1 and one or more cues");
        }
        if !(0.0..=2.0).contains(&plan.source_audio_gain) {
            bail!("Narration source_audio_gain must be in 0..=2");
        }
        for (i, cue) in plan.cues.iter_mut().enumerate() {
            if cue.start_ms < 0
                || cue.end_ms <= cue.start_ms
                || cue.end_ms as f64 > story_duration_ms
            {
                bail!(
                    "Narration cue {} must have a non-empty interval within the story",
                    i + 1
                );
            }
            if !(0.0..=2.0).contains(&cue.gain) || (cue.audio.is_none() && cue.subtitles.is_empty())
            {
                bail!(
                    "Narration cue {} needs audio or subtitles and a gain in 0..=2",
                    i + 1
                );
            }
            if let Some(voice) = &cue.audio {
                voice
                    .validate()
                    .with_context(|| format!("Narration cue {}", i + 1))?;
            }
            let mut normalized = BTreeMap::new();
            for (lang, caption) in std::mem::take(&mut cue.subtitles) {
                if !valid_language(&lang) || caption.trim().is_empty() || caption.contains('\0') {
                    bail!(
                        "Narration cue {} has an invalid subtitle language or text",
                        i + 1
                    );
                }
                if normalized
                    .insert(lang.to_ascii_lowercase(), caption)
                    .is_some()
                {
                    bail!("Narration cue {} repeats subtitle language {lang}", i + 1);
                }
            }
            cue.subtitles = normalized;
        }
        plan.cues.sort_by_key(|cue| (cue.start_ms, cue.end_ms));
        Ok(plan)
    }

    pub(crate) fn source_audio_gain(&self) -> f32 {
        self.source_audio_gain
    }

    /// True when at least one cue carries audible narration audio.
    pub(crate) fn has_audio_cues(&self) -> bool {
        self.cues.iter().any(|cue| cue.audio.is_some())
    }

    pub(crate) fn extract_voice_only_pcm(&self, window: AudioWindow) -> Result<Option<Vec<f32>>> {
        if !self.has_audio_cues() {
            return Ok(None);
        }
        let (mut voice_pcm, len) = pcm_buffer(window.len, 2)?;
        voice_pcm.resize(len, 0.0);
        let scratch = tempfile::tempdir().context("Create narration staging directory")?;
        for (index, cue) in self.cues.iter().enumerate() {
            let Some(voice) = &cue.audio else { continue };
            // Intersect the cue's story interval with the rendered window so a slice only
            // decodes and stores the frames it actually writes.
            let cue_start = cue.start_ms.saturating_mul(SAMPLES_PER_MS);
            let cue_end = cue.end_ms.saturating_mul(SAMPLES_PER_MS);
            let start = cue_start.max(window.start);
            let end = cue_end.min(window.end());
            let count = end - start;
            if count <= 0 {
                continue;
            }
            let skip = start - cue_start; // frames into the cue to start reading
            let (file, offset_ms) = voice
                .prepare(&self.root, scratch.path(), index)
                .with_context(|| format!("Prepare narration at {} ms", cue.start_ms))?;
            let read_start = offset_ms + (skip + SAMPLES_PER_MS - 1) / SAMPLES_PER_MS;
            let read_end = read_start + (count + SAMPLES_PER_MS - 1) / SAMPLES_PER_MS;
            let (pcm, channels) = extract_filtered_audio_f32(&file, 0, read_start, read_end, count)
                .with_context(|| format!("Decode narration at {} ms", cue.start_ms))?;
            let local = window.local(start).max(0) as usize;
            add_stereo(
                &mut voice_pcm[(local * 2)..((local + count as usize) * 2)],
                &pcm,
                channels,
                cue.gain,
            );
        }
        Ok(Some(voice_pcm))
    }

    pub(crate) fn mix_audio(
        &self,
        source: Option<(Vec<f32>, i32)>,
        window: AudioWindow,
    ) -> Result<Option<(Vec<f32>, i32)>> {
        if !self.has_audio_cues() {
            return Ok(source.map(|(mut pcm, ch)| {
                for sample in &mut pcm {
                    *sample = (*sample * self.source_audio_gain).clamp(-1.0, 1.0);
                }
                (pcm, ch)
            }));
        }

        let (mut mixed, len) = pcm_buffer(window.len, 2)?;
        mixed.resize(len, 0.0);
        let scratch = tempfile::tempdir().context("Create narration staging directory")?;
        if let Some((pcm, channels)) = source {
            add_stereo(&mut mixed, &pcm, channels, self.source_audio_gain);
        }
        for (index, cue) in self.cues.iter().enumerate() {
            let Some(voice) = &cue.audio else { continue };
            let cue_start = cue.start_ms.saturating_mul(SAMPLES_PER_MS);
            let cue_end = cue.end_ms.saturating_mul(SAMPLES_PER_MS);
            let start = cue_start.max(window.start);
            let end = cue_end.min(window.end());
            let count = end - start;
            if count <= 0 {
                continue;
            }
            let skip = start - cue_start;
            let (file, offset_ms) = voice
                .prepare(&self.root, scratch.path(), index)
                .with_context(|| format!("Prepare narration at {} ms", cue.start_ms))?;
            let read_start = offset_ms + (skip + SAMPLES_PER_MS - 1) / SAMPLES_PER_MS;
            let read_end = read_start + (count + SAMPLES_PER_MS - 1) / SAMPLES_PER_MS;
            let (pcm, channels) = extract_filtered_audio_f32(&file, 0, read_start, read_end, count)
                .with_context(|| format!("Decode narration at {} ms", cue.start_ms))?;
            let local = window.local(start).max(0) as usize;
            add_stereo(
                &mut mixed[(local * 2)..((local + count as usize) * 2)],
                &pcm,
                channels,
                cue.gain,
            );
        }
        let peak = mixed
            .iter()
            .fold(1.0_f32, |peak, sample| peak.max(sample.abs()));
        if peak > 0.0 {
            for sample in &mut mixed {
                *sample /= peak;
            }
        }
        Ok(Some((mixed, 2)))
    }

    pub(crate) fn stage_subtitles(
        &self,
        output: &Path,
        parent: &Path,
        cover_ms: i64,
        story_end_ms: i64,
    ) -> Result<Vec<(NamedTempFile, PathBuf)>> {
        let mut tracks = BTreeMap::<&str, (usize, String)>::new();
        for cue in &self.cues {
            let end = cue.end_ms.min(story_end_ms);
            if cue.start_ms >= end {
                continue;
            }
            for (lang, text) in &cue.subtitles {
                let (count, body) = tracks.entry(lang).or_default();
                *count += 1;
                body.push_str(&format!(
                    "{count}\n{} --> {}\n",
                    srt_time(cue.start_ms.saturating_add(cover_ms)),
                    srt_time(end.saturating_add(cover_ms))
                ));
                for line in text.trim().lines().filter(|line| !line.trim().is_empty()) {
                    body.push_str(line);
                    body.push('\n');
                }
                body.push('\n');
            }
        }
        tracks
            .into_iter()
            .map(|(lang, (_, body))| {
                let mut path = output.as_os_str().to_os_string();
                path.push(format!(".{lang}.srt"));
                let path = PathBuf::from(path);
                if path.exists() {
                    bail!("Subtitle output already exists: {}", path.display());
                }
                let mut file = NamedTempFile::new_in(parent).context("Stage subtitle track")?;
                file.write_all(body.as_bytes())?;
                Ok((file, path))
            })
            .collect()
    }
}

fn add_stereo(dst: &mut [f32], src: &[f32], channels: i32, gain: f32) {
    let total_frames = (dst.len() / 2).min(src.len() / channels.max(1) as usize);
    let fade_in = ((AUDIO_SAMPLE_RATE as f32 * 0.015).round() as usize).min(total_frames / 3);
    let fade_out = ((AUDIO_SAMPLE_RATE as f32 * 0.025).round() as usize).min(total_frames / 3);
    let ch = channels.max(1) as usize;

    for f in 0..total_frames {
        let mut env = 1.0_f32;
        if fade_in > 0 && f < fade_in {
            let t = f as f32 / fade_in as f32;
            env *= 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
        }
        let rem = total_frames.saturating_sub(f + 1);
        if fade_out > 0 && rem < fade_out {
            let t = rem as f32 / fade_out as f32;
            env *= 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
        }
        let l = src[f * ch];
        let r = if ch >= 2 { src[f * ch + 1] } else { l };
        dst[f * 2] += l * gain * env;
        dst[f * 2 + 1] += r * gain * env;
    }
}

fn srt_time(ms: i64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

impl Voice {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Recorded { path, offset_ms }
                if path.as_os_str().is_empty() || !(0..=i64::MAX / 48_000).contains(offset_ms) =>
            {
                bail!("Recorded audio needs a path and a valid offset_ms")
            }
            Self::Piper { model, text, .. }
                if model.as_os_str().is_empty() || text.trim().is_empty() =>
            {
                bail!("Piper narration needs a local model and non-empty text")
            }
            Self::EdgeTts { voice, text, rate }
                if voice.trim().is_empty()
                    || text.trim().is_empty()
                    || !(-75..=100).contains(rate) =>
            {
                bail!("Edge TTS needs a voice, non-empty text and a rate in -75..=100 percent")
            }
            Self::SystemTts { text, rate, .. }
                if text.trim().is_empty() || !(-10..=10).contains(rate) =>
            {
                bail!("System TTS needs non-empty text and a rate in -10..=10")
            }
            Self::GeminiTts { text, .. } if text.trim().is_empty() => {
                bail!("Gemini TTS needs non-empty text")
            }
            Self::OpenAiTts { text, .. } if text.trim().is_empty() => {
                bail!("OpenAI TTS needs non-empty text")
            }
            Self::ElevenLabs { voice_id, text, .. }
                if voice_id.trim().is_empty() || text.trim().is_empty() =>
            {
                bail!("ElevenLabs TTS needs a voice_id and non-empty text")
            }
            _ => Ok(()),
        }
    }

    fn prepare(&self, root: &Path, scratch: &Path, i: usize) -> Result<(PathBuf, i64)> {
        match self {
            Self::Recorded { path, offset_ms } => Ok((root.join(path), *offset_ms)),
            Self::Piper {
                model,
                text,
                speaker,
            } => {
                let input = scratch.join(format!("{i}.txt"));
                let audio = scratch.join(format!("{i}.wav"));
                fs::write(&input, text)?;
                let model = root.join(model);
                if !model.is_file() {
                    bail!("Piper model file is missing: {}", model.display());
                }
                let mut command = Command::new("piper");
                command
                    .arg("--model")
                    .arg(model)
                    .arg("--input-file")
                    .arg(input)
                    .arg("-f")
                    .arg(&audio);
                if let Some(speaker) = speaker {
                    command.arg("--speaker").arg(speaker.to_string());
                }
                synthesize(command, "Piper", &audio)?;
                Ok((audio, 0))
            }
            Self::EdgeTts { voice, text, rate } => {
                let input = scratch.join(format!("{i}.txt"));
                let audio = scratch.join(format!("{i}.mp3"));
                synthesize_edge_tts_to_file(voice, text, *rate, &input, &audio)?;
                Ok((audio, 0))
            }
            Self::SystemTts { voice, text, rate } => {
                let audio = scratch.join(format!("{i}.wav"));
                synthesize_system_tts_to_file(voice.as_deref(), text, *rate, &audio)?;
                Ok((audio, 0))
            }
            Self::GeminiTts { voice, text, model } => {
                let audio = scratch.join(format!("{i}.wav"));
                synthesize_gemini_tts_to_file(voice.as_deref(), text, model.as_deref(), &audio)?;
                Ok((audio, 0))
            }
            Self::OpenAiTts {
                voice,
                text,
                model,
                instructions,
            } => {
                let audio = scratch.join(format!("{i}.mp3"));
                synthesize_openai_tts_to_file(
                    voice.as_deref(),
                    text,
                    model.as_deref(),
                    instructions.as_deref(),
                    &audio,
                )?;
                Ok((audio, 0))
            }
            Self::ElevenLabs {
                voice_id,
                text,
                model_id,
            } => {
                let audio = scratch.join(format!("{i}.mp3"));
                synthesize_elevenlabs_tts_to_file(voice_id, text, model_id.as_deref(), &audio)?;
                Ok((audio, 0))
            }
        }
    }
}

fn tts_http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into()
}

fn decode_base64(input: &str) -> Result<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        bail!("Invalid base64 length");
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0]).ok_or_else(|| anyhow::anyhow!("Invalid base64 char"))?;
        let b = val(chunk[1]).ok_or_else(|| anyhow::anyhow!("Invalid base64 char"))?;
        let pad_c = chunk[2] == b'=';
        let pad_d = chunk[3] == b'=';
        let c = if pad_c { 0 } else { val(chunk[2]).ok_or_else(|| anyhow::anyhow!("Invalid base64 char"))? };
        let d = if pad_d { 0 } else { val(chunk[3]).ok_or_else(|| anyhow::anyhow!("Invalid base64 char"))? };
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xff) as u8);
        if !pad_c {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if !pad_d {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

fn write_wav_pcm16_mono(path: &Path, sample_rate: u32, pcm_le_bytes: &[u8]) -> Result<()> {
    let data_len = pcm_le_bytes.len() as u32;
    let riff_len = 36_u32.saturating_add(data_len);
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + pcm_le_bytes.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm_le_bytes);
    fs::write(path, out)?;
    Ok(())
}

pub(crate) fn synthesize_gemini_tts_to_file(
    voice: Option<&str>,
    text: &str,
    model: Option<&str>,
    audio_out: &Path,
) -> Result<()> {
    let key = std::env::var("GEMINI_API_KEY")
        .or_else(|_| std::env::var("GOOGLE_API_KEY"))
        .context("GEMINI_API_KEY / GOOGLE_API_KEY not set")?;
    let model_name = model.unwrap_or("gemini-2.5-flash-preview-tts");
    let voice_name = voice.unwrap_or("Kore");
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model_name}:generateContent"
    );
    let body = serde_json::json!({
        "contents": [{ "parts": [{ "text": text }] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice_name } }
            }
        }
    })
    .to_string();
    let mut resp = tts_http_agent()
        .post(&url)
        .header("x-goog-api-key", &key)
        .header("Content-Type", "application/json")
        .send(body.as_bytes())
        .context("Call Gemini TTS API")?;
    let mut raw = Vec::new();
    resp.body_mut().with_config().limit(20 * 1024 * 1024).reader().read_to_end(&mut raw)?;
    let parsed: serde_json::Value = serde_json::from_slice(&raw)?;
    let part = &parsed["candidates"][0]["content"]["parts"][0]["inlineData"];
    let b64 = part["data"].as_str().context("Gemini TTS missing audio inlineData.data")?;
    let pcm_or_wav = decode_base64(b64)?;
    if pcm_or_wav.starts_with(b"RIFF") {
        fs::write(audio_out, pcm_or_wav)?;
    } else {
        write_wav_pcm16_mono(audio_out, 24_000, &pcm_or_wav)?;
    }
    Ok(())
}

pub(crate) fn synthesize_openai_tts_to_file(
    voice: Option<&str>,
    text: &str,
    model: Option<&str>,
    instructions: Option<&str>,
    audio_out: &Path,
) -> Result<()> {
    let key = std::env::var("OPENAI_API_KEY").context("OPENAI_API_KEY not set")?;
    let base = std::env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".to_string());
    let url = format!("{}/audio/speech", base.trim_end_matches('/'));
    let mut payload = serde_json::json!({
        "model": model.unwrap_or("gpt-4o-mini-tts"),
        "voice": voice.unwrap_or("marin"),
        "input": text,
        "response_format": "mp3"
    });
    if let Some(inst) = instructions {
        payload["instructions"] = serde_json::json!(inst);
    }
    let body = payload.to_string();
    let mut resp = tts_http_agent()
        .post(&url)
        .header("Authorization", &format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send(body.as_bytes())
        .context("Call OpenAI TTS API")?;
    let mut bytes = Vec::new();
    resp.body_mut().with_config().limit(20 * 1024 * 1024).reader().read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        bail!("OpenAI TTS returned empty audio");
    }
    fs::write(audio_out, bytes)?;
    Ok(())
}

pub(crate) fn synthesize_elevenlabs_tts_to_file(
    voice_id: &str,
    text: &str,
    model_id: Option<&str>,
    audio_out: &Path,
) -> Result<()> {
    let key = std::env::var("ELEVENLABS_API_KEY").context("ELEVENLABS_API_KEY not set")?;
    let vid = if voice_id.trim().is_empty() { "JBFqnCBsd6RMkjVDRZzb" } else { voice_id.trim() };
    let url = format!("https://api.elevenlabs.io/v1/text-to-speech/{vid}?output_format=mp3_44100_128");
    let body = serde_json::json!({
        "text": text,
        "model_id": model_id.unwrap_or("eleven_multilingual_v2")
    })
    .to_string();
    let mut resp = tts_http_agent()
        .post(&url)
        .header("xi-api-key", &key)
        .header("Content-Type", "application/json")
        .send(body.as_bytes())
        .context("Call ElevenLabs TTS API")?;
    let mut bytes = Vec::new();
    resp.body_mut().with_config().limit(20 * 1024 * 1024).reader().read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        bail!("ElevenLabs returned empty audio");
    }
    fs::write(audio_out, bytes)?;
    Ok(())
}

pub(crate) fn synthesize_edge_tts_to_file(
    voice: &str,
    text: &str,
    rate: i32,
    txt_scratch: &Path,
    audio_out: &Path,
) -> Result<()> {
    fs::write(txt_scratch, text)?;
    let mut direct = Command::new("edge-tts");
    direct
        .arg(format!("--voice={voice}"))
        .arg(format!("--rate={rate:+}%"))
        .arg("--file")
        .arg(txt_scratch)
        .arg("--write-media")
        .arg(audio_out);
    match direct.output() {
        Ok(res) if res.status.success() && fs::metadata(audio_out).map_or(false, |m| m.len() > 0) => {
            return Ok(());
        }
        _ => {}
    }

    let mut uvx = Command::new("uvx");
    uvx.arg("edge-tts")
        .arg(format!("--voice={voice}"))
        .arg(format!("--rate={rate:+}%"))
        .arg("--file")
        .arg(txt_scratch)
        .arg("--write-media")
        .arg(audio_out);
    synthesize(uvx, "Edge TTS (uvx)", audio_out)
}

pub(crate) fn synthesize_system_tts_to_file(
    voice: Option<&str>,
    text: &str,
    rate: i32,
    audio_out: &Path,
) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let txt_path = audio_out.with_extension("txt");
        fs::write(&txt_path, text)?;
        let out_escaped = audio_out.to_string_lossy().replace('\'', "''");
        let txt_escaped = txt_path.to_string_lossy().replace('\'', "''");
        let prefer_zh = text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
        let voice_selector = if let Some(v) = voice.map(str::trim).filter(|s| !s.is_empty()) {
            let v_esc = v.replace('\'', "''");
            format!("try {{ $s.SelectVoice('{v_esc}') }} catch {{}}")
        } else if prefer_zh {
            "$v = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'zh*' } | Select-Object -First 1; if ($v) { $s.SelectVoice($v.VoiceInfo.Name) }".to_string()
        } else {
            String::new()
        };
        let ps_rate = rate.clamp(-10, 10);
        let script = format!(
            "Add-Type -AssemblyName System.Speech; \
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             {voice_selector}; \
             $s.Rate = {ps_rate}; \
             $s.SetOutputToWaveFile('{out_escaped}'); \
             $txt = [System.IO.File]::ReadAllText('{txt_escaped}', [System.Text.Encoding]::UTF8); \
             $s.Speak($txt); \
             $s.Dispose()"
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        let res = synthesize(cmd, "Windows System.Speech TTS", audio_out);
        let _ = fs::remove_file(&txt_path);
        return res;
    }

    #[cfg(target_os = "macos")]
    {
        let txt_path = audio_out.with_extension("txt");
        fs::write(&txt_path, text)?;
        let mut cmd = Command::new("say");
        if let Some(v) = voice.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-v").arg(v);
        }
        cmd.arg("-f")
            .arg(&txt_path)
            .arg("-o")
            .arg(audio_out)
            .arg("--data-format=LEI16@48000");
        let res = synthesize(cmd, "macOS say TTS", audio_out);
        let _ = fs::remove_file(&txt_path);
        return res;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let txt_path = audio_out.with_extension("txt");
        fs::write(&txt_path, text)?;
        let mut cmd = Command::new("espeak-ng");
        if let Some(v) = voice.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-v").arg(v);
        }
        cmd.arg("-f").arg(&txt_path).arg("-w").arg(audio_out);
        let res = synthesize(cmd, "espeak-ng TTS", audio_out);
        let _ = fs::remove_file(&txt_path);
        return res;
    }
}

fn synthesize(mut command: Command, engine: &str, audio: &Path) -> Result<()> {
    let result = command
        .output()
        .with_context(|| format!("Launch {engine} from PATH"))?;
    if !result.status.success() {
        bail!(
            "{engine} failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    if fs::metadata(audio).map_or(true, |metadata| metadata.len() == 0) {
        bail!("{engine} produced no audio");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_narration_is_rejected_before_loading_voice_assets() {
        let plan = Narration {
            version: 1,
            source_audio_gain: 1.0,
            root: PathBuf::new(),
            cues: vec![Cue {
                start_ms: 0,
                end_ms: 1000,
                audio: Some(Voice::Recorded {
                    path: PathBuf::from("unused.wav"),
                    offset_ms: 0,
                }),
                gain: 1.0,
                subtitles: BTreeMap::new(),
            }],
        };
        let error = plan.mix_audio(None, AudioWindow::new(0, i64::MAX)).unwrap_err();
        assert!(error.to_string().contains("PCM buffer limit"));
    }
}

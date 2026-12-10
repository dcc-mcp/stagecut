//! Story-time dialogue and UTF-8 subtitle sidecars.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tempfile::NamedTempFile;

use super::audio::{extract_filtered_audio_f32, pcm_buffer, AUDIO_SAMPLE_RATE};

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

    pub(crate) fn mix_audio(
        &self,
        source: Option<(Vec<f32>, i32)>,
        story_samples: i64,
    ) -> Result<Option<(Vec<f32>, i32)>> {
        if !self.cues.iter().any(|cue| cue.audio.is_some()) {
            return Ok(source.map(|(mut pcm, ch)| {
                for sample in &mut pcm {
                    *sample = (*sample * self.source_audio_gain).clamp(-1.0, 1.0);
                }
                (pcm, ch)
            }));
        }

        let (mut mixed, len) = pcm_buffer(story_samples, 2)?;
        mixed.resize(len, 0.0);
        let scratch = tempfile::tempdir().context("Create narration staging directory")?;
        if let Some((pcm, channels)) = source {
            add_stereo(&mut mixed, &pcm, channels, self.source_audio_gain);
        }
        for (index, cue) in self.cues.iter().enumerate() {
            let Some(voice) = &cue.audio else { continue };
            let start = cue
                .start_ms
                .saturating_mul(SAMPLES_PER_MS)
                .min(story_samples);
            let end = cue.end_ms.saturating_mul(SAMPLES_PER_MS).min(story_samples);
            let count = end - start;
            if count == 0 {
                continue;
            }
            let (file, offset_ms) = voice
                .prepare(&self.root, scratch.path(), index)
                .with_context(|| format!("Prepare narration at {} ms", cue.start_ms))?;
            let (pcm, channels) = extract_filtered_audio_f32(
                &file,
                0,
                offset_ms,
                offset_ms + (count + SAMPLES_PER_MS - 1) / SAMPLES_PER_MS,
                count,
            )
            .with_context(|| format!("Decode narration at {} ms", cue.start_ms))?;
            add_stereo(
                &mut mixed[(start as usize * 2)..(end as usize * 2)],
                &pcm,
                channels,
                cue.gain,
            );
        }
        let peak = mixed
            .iter()
            .fold(1.0_f32, |peak, sample| peak.max(sample.abs()));
        for sample in &mut mixed {
            *sample /= peak;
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
    for (to, from) in dst
        .chunks_exact_mut(2)
        .zip(src.chunks_exact(channels as usize))
    {
        to[0] += from[0] * gain;
        to[1] += from[from.len() - 1] * gain;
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
                fs::write(&input, text)?;
                let mut command = Command::new("edge-tts");
                command
                    .arg(format!("--voice={voice}"))
                    .arg(format!("--rate={rate:+}%"))
                    .arg("--file")
                    .arg(input)
                    .arg("--write-media")
                    .arg(&audio);
                synthesize(command, "Edge TTS", &audio)?;
                Ok((audio, 0))
            }
        }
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
        let error = plan.mix_audio(None, i64::MAX).unwrap_err();
        assert!(error.to_string().contains("PCM buffer limit"));
    }
}

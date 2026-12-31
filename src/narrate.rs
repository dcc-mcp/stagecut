//! Audio-First multi-provider TTS narration synthesis, phrase caption chunking, and automatic screenplay pacing (`stagecut narrate`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde::Serialize;

use crate::media::audio::audio_duration_ms;
use crate::media::narration::{
    synthesize_edge_tts_to_file, synthesize_elevenlabs_tts_to_file, synthesize_gemini_tts_to_file,
    synthesize_openai_tts_to_file, synthesize_system_tts_to_file,
};
use crate::model::CompiledStory;
use crate::screenplay::{load_screenplay, Caption, Scene};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ValueEnum, Default)]
#[serde(rename_all = "snake_case")]
pub enum TtsEngine {
    #[default]
    Auto,
    Elevenlabs,
    Openai,
    Gemini,
    EdgeTts,
    System,
}

#[derive(Debug, Clone)]
pub struct NarrateOptions {
    pub screenplay_path: PathBuf,
    pub out_narration: PathBuf,
    pub out_screenplay: Option<PathBuf>,
    pub voice: Option<String>,
    pub engine: TtsEngine,
    pub rate: i32,
    pub pad_ms: i64,
    pub lead_ms: i64,
    pub from_captions: bool,
    pub subtitle_lang: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NarratedCueSummary {
    pub index: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub speech_ms: i64,
    pub audio_file: String,
    pub engine: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NarrateReport {
    pub engine_used: String,
    pub voice: String,
    pub cues: usize,
    pub total_duration_ms: i64,
    pub out_narration: String,
    pub out_screenplay: Option<String>,
    pub audio_dir: String,
    pub items: Vec<NarratedCueSummary>,
}

#[derive(Serialize)]
struct OutNarration {
    version: u32,
    source_audio_gain: f32,
    cues: Vec<OutCue>,
}

#[derive(Serialize)]
struct OutCue {
    start_ms: i64,
    end_ms: i64,
    audio: OutVoice,
    gain: f32,
    subtitles: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum OutVoice {
    Recorded { path: String, offset_ms: i64 },
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

fn default_edge_voice(text: &str) -> &'static str {
    if contains_cjk(text) {
        "zh-CN-YunyangNeural"
    } else {
        "en-US-AndrewNeural"
    }
}

fn has_env(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

fn char_weight(s: &str) -> usize {
    s.chars()
        .filter(|c| !c.is_whitespace() && !"，。；：！？、,.!?;:".contains(*c))
        .count()
        .max(1)
}

/// Split a spoken sentence at natural punctuation into short 1-line broadcast caption chunks
/// and distribute `[start_ms, end_ms]` proportionally by spoken weight.
pub fn split_caption_chunks(
    text: &str,
    start_ms: i64,
    end_ms: i64,
    is_portrait: bool,
) -> Vec<Caption> {
    let trimmed = text.trim();
    if trimmed.is_empty() || end_ms <= start_ms {
        return Vec::new();
    }
    let max_units = if is_portrait { 15_usize } else { 22_usize };

    let mut raw_clauses = Vec::new();
    let mut buf = String::new();
    for ch in trimmed.chars() {
        buf.push(ch);
        if matches!(ch, '，' | '。' | '；' | '：' | '！' | '？' | ',' | ';' | ':') {
            let clean = buf
                .trim()
                .trim_end_matches(['，', '。', '；', ',', ';'])
                .trim()
                .to_string();
            if !clean.is_empty() {
                raw_clauses.push(clean);
            }
            buf.clear();
        }
    }
    let rem = buf
        .trim()
        .trim_end_matches(['，', '。', '；', ',', ';'])
        .trim()
        .to_string();
    if !rem.is_empty() {
        raw_clauses.push(rem);
    }

    // Merge tiny adjacent clauses if combined length still fits comfortably on 1 line
    let mut merged: Vec<String> = Vec::new();
    for c in raw_clauses {
        let cu = if contains_cjk(&c) {
            c.chars().count()
        } else {
            (c.chars().count() + 1) / 2
        };
        if let Some(prev) = merged.last_mut() {
            let pu = if contains_cjk(prev) {
                prev.chars().count()
            } else {
                (prev.chars().count() + 1) / 2
            };
            if pu + 1 + cu <= max_units {
                if !contains_cjk(prev) || !contains_cjk(&c) {
                    prev.push(' ');
                } else {
                    prev.push('，');
                }
                prev.push_str(&c);
                continue;
            }
        }
        merged.push(c);
    }
    if merged.is_empty() {
        merged.push(trimmed.to_string());
    }

    let weights: Vec<usize> = merged.iter().map(|s| char_weight(s)).collect();
    let total_w: usize = weights.iter().sum::<usize>().max(1);
    let total_span = (end_ms - start_ms) as f64;
    let mut cursor = start_ms as f64;
    let mut out = Vec::with_capacity(merged.len());

    for (i, (chunk, w)) in merged.into_iter().zip(weights).enumerate() {
        let s_ms = cursor.round() as i64;
        let next = if i + 1 == out.capacity() {
            end_ms as f64
        } else {
            cursor + total_span * (w as f64 / total_w as f64)
        };
        let e_ms = (next.round() as i64).min(end_ms).max(s_ms + 120);
        out.push(Caption {
            start_ms: s_ms,
            end_ms: e_ms,
            text: chunk,
            position: None,
            words: Vec::new(),
            emphasis: Vec::new(),
            animation: None,
        });
        cursor = next;
    }
    out
}

fn existing_scene_duration_ms(sc: &Scene, root: &Path) -> Result<f64> {
    let duration = match sc {
        Scene::Clip {
            start_ms,
            end_ms,
            speed,
            speed_ramp,
            ..
        } => (*end_ms as f64 - *start_ms as f64)
            / speed_ramp.as_ref().map_or(*speed, |ramp| ramp.mean_speed()),
        Scene::Image { duration_ms, .. }
        | Scene::Card { duration_ms, .. }
        | Scene::Compare { duration_ms, .. }
        | Scene::Diagram { duration_ms, .. } => *duration_ms as f64,
        Scene::Terminal {
            duration_ms,
            terminal,
            ..
        } => {
            if let Some(d) = duration_ms {
                (*d).max(200) as f64
            } else {
                crate::terminal::TerminalRenderer::compile(terminal, root)?.duration_ms
            }
        }
    };
    if !duration.is_finite() || duration <= 0.0 {
        bail!("Invalid scene duration for narration");
    }
    Ok(duration)
}

/// Preserve the shape of a speed ramp and the source position of camera keys.
fn extend_scene(scene: &mut Scene, duration: f64, target: i64) -> f64 {
    if target as f64 <= duration {
        return duration;
    }
    if let Scene::Clip { speed, speed_ramp, camera, .. } = scene {
        let ratio = duration / target as f64;
        if let Some(ramp) = speed_ramp {
            ramp.start_speed *= ratio;
            ramp.mid_speed *= ratio;
            ramp.end_speed *= ratio;
        } else {
            *speed *= ratio;
        }
        for key in camera {
            key.at_ms = (key.at_ms as f64 / ratio).round() as i64;
        }
    } else {
        scene.set_duration_ms(target);
    }
    target as f64
}

struct PacedScene {
    start: f64,
    end: f64,
    paced_start: f64,
    scale: f64,
}

#[derive(Default)]
struct Pacing {
    spans: Vec<PacedScene>,
    before: f64,
    after: f64,
}

impl Pacing {
    fn append(&mut self, scene: &Scene, before: f64, after: f64) {
        // Terminal events and live comparisons play in local milliseconds.
        let realtime = matches!(scene, Scene::Terminal { .. } | Scene::Compare { .. });
        self.spans.push(PacedScene {
            start: self.before,
            end: self.before + before,
            paced_start: self.after,
            scale: if realtime { 1.0 } else { after / before },
        });
        self.before += before;
        self.after += after;
    }

    fn map(&self, ms: i64) -> f64 {
        let ms = ms as f64;
        let i = self.spans.partition_point(|span| span.end <= ms);
        match self.spans.get(i) {
            Some(span) => span.paced_start + (ms - span.start) * span.scale,
            // A previously rounded mask endpoint still means the end of
            // the story. Do not accumulate padding on subsequent edits.
            None if ms == self.before.ceil() => self.after,
            None => self.after + (ms - self.before),
        }
    }
}

fn synthesize_clip(
    engine: TtsEngine,
    voice: Option<&str>,
    text: &str,
    rate: i32,
    audio_dir: &Path,
    idx: usize,
) -> Result<(PathBuf, String)> {
    let mp3_path = audio_dir.join(format!("cue_{idx:02}.mp3"));
    let wav_path = audio_dir.join(format!("cue_{idx:02}.wav"));
    let edge_voice = voice.unwrap_or_else(|| default_edge_voice(text));
    // Natural crisp documentary pacing when user leaves rate at default 0
    let eff_edge_rate = if rate == 0 { 4 } else { rate.clamp(-75, 100) };

    match engine {
        TtsEngine::Elevenlabs => {
            let vid = voice.unwrap_or("JBFqnCBsd6RMkjVDRZzb");
            synthesize_elevenlabs_tts_to_file(vid, text, None, &mp3_path)?;
            Ok((mp3_path, format!("elevenlabs ({vid})")))
        }
        TtsEngine::Openai => {
            let v = voice.unwrap_or("marin");
            synthesize_openai_tts_to_file(
                Some(v),
                text,
                None,
                Some("Warm, clear documentary narrator"),
                &mp3_path,
            )?;
            Ok((mp3_path, format!("openai ({v})")))
        }
        TtsEngine::Gemini => {
            let v = voice.unwrap_or("Kore");
            synthesize_gemini_tts_to_file(Some(v), text, None, &wav_path)?;
            Ok((wav_path, format!("gemini-tts ({v})")))
        }
        TtsEngine::EdgeTts => {
            let tmp_txt = audio_dir.join(format!("cue_{idx:02}.txt"));
            let res = synthesize_edge_tts_to_file(edge_voice, text, eff_edge_rate, &tmp_txt, &mp3_path);
            let _ = fs::remove_file(&tmp_txt);
            res?;
            Ok((mp3_path, format!("edge-tts ({edge_voice})")))
        }
        TtsEngine::System => {
            synthesize_system_tts_to_file(voice, text, rate.clamp(-10, 10), &wav_path)?;
            Ok((wav_path, "system-tts".to_string()))
        }
        TtsEngine::Auto => {
            if has_env("ELEVENLABS_API_KEY") {
                let vid = voice.filter(|v| !v.ends_with("Neural")).unwrap_or("JBFqnCBsd6RMkjVDRZzb");
                if synthesize_elevenlabs_tts_to_file(vid, text, None, &mp3_path).is_ok() {
                    return Ok((mp3_path, format!("elevenlabs ({vid})")));
                }
            }
            if has_env("OPENAI_API_KEY") {
                let v = voice.filter(|v| !v.ends_with("Neural")).unwrap_or("marin");
                if synthesize_openai_tts_to_file(Some(v), text, None, Some("Warm clear documentary narrator"), &mp3_path).is_ok() {
                    return Ok((mp3_path, format!("openai ({v})")));
                }
            }
            if has_env("GEMINI_API_KEY") || has_env("GOOGLE_API_KEY") {
                let v = voice.filter(|v| !v.ends_with("Neural")).unwrap_or("Kore");
                if synthesize_gemini_tts_to_file(Some(v), text, None, &wav_path).is_ok() {
                    return Ok((wav_path, format!("gemini-tts ({v})")));
                }
            }
            let tmp_txt = audio_dir.join(format!("cue_{idx:02}.txt"));
            let edge_res = synthesize_edge_tts_to_file(edge_voice, text, eff_edge_rate, &tmp_txt, &mp3_path);
            let _ = fs::remove_file(&tmp_txt);
            if edge_res.is_ok() {
                Ok((mp3_path, format!("edge-tts ({edge_voice})")))
            } else {
                let sys_voice = voice.filter(|v| !v.ends_with("Neural"));
                synthesize_system_tts_to_file(sys_voice, text, rate.clamp(-10, 10), &wav_path)?;
                Ok((wav_path, "system-tts (fallback)".to_string()))
            }
        }
    }
}

/// Synthesize spoken TTS audio from per-scene `voiceover` (or `edit.captions`) and emit
/// a `Narration` v1 JSON + optionally an auto-paced `Screenplay` JSON with phrase-chunked subtitles.
pub fn synthesize_and_pace(opts: &NarrateOptions) -> Result<NarrateReport> {
    if opts.out_narration.exists() {
        bail!("Refusing to overwrite existing output {}", opts.out_narration.display());
    }
    if let Some(out_sp) = &opts.out_screenplay {
        if out_sp.exists() {
            bail!("Refusing to overwrite existing screenplay {}", out_sp.display());
        }
    }

    let mut sp = load_screenplay(&opts.screenplay_path)?;
    let sp_root = opts
        .screenplay_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let nar_dir = opts
        .out_narration
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    fs::create_dir_all(&nar_dir)?;

    let stem = opts
        .out_narration
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("narration");
    let audio_dir_name = format!("{stem}_audio");
    let audio_dir = nar_dir.join(&audio_dir_name);
    fs::create_dir_all(&audio_dir)?;

    let is_portrait = sp.render.preset.is_some_and(|p| p.is_vertical_social())
        || sp.render.height.is_some_and(|h| h > sp.render.effective_width());

    let mut out_cues = Vec::new();
    let mut items = Vec::new();
    let mut engines_seen = Vec::new();
    let mut synced_captions = Vec::new();
    let total_duration_ms: i64;

    let has_scene_vo = !sp.edit.scenes.is_empty()
        && sp.edit.scenes.iter().any(|s| s.voiceover().is_some());

    if has_scene_vo && !opts.from_captions {
        let mut pacing = Pacing::default();
        for (idx, sc) in sp.edit.scenes.iter_mut().enumerate() {
            let base_dur = existing_scene_duration_ms(sc, &sp_root)?;
            let cursor_ms = pacing.after.round() as i64;
            if let Some(vo_text) = sc.voiceover().map(str::to_string) {
                let (audio_path, eng_used) = synthesize_clip(
                    opts.engine,
                    opts.voice.as_deref(),
                    &vo_text,
                    opts.rate,
                    &audio_dir,
                    idx + 1,
                )
                .with_context(|| format!("Synthesize scene[{idx}] voiceover"))?;
                engines_seen.push(eng_used.clone());
                let speech_ms = audio_duration_ms(&audio_path)?.ceil() as i64;
                let target_dur = (speech_ms + opts.lead_ms + opts.pad_ms).max(400);
                let final_dur = extend_scene(sc, base_dur, target_dur);
                pacing.append(sc, base_dur, final_dur);

                let start_ms = cursor_ms + opts.lead_ms;
                let end_ms = (start_ms + speech_ms + 80).min(pacing.after.round() as i64);
                let file_name = audio_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("cue.wav");
                let rel_path = format!("{audio_dir_name}/{file_name}");

                let mut subtitles = BTreeMap::new();
                subtitles.insert(opts.subtitle_lang.to_ascii_lowercase(), vo_text.clone());

                out_cues.push(OutCue {
                    start_ms,
                    end_ms,
                    audio: OutVoice::Recorded {
                        path: rel_path.clone(),
                        offset_ms: 0,
                    },
                    gain: 1.0,
                    subtitles,
                });
                let chunk_end = (end_ms - 40).max(start_ms + 200);
                synced_captions.extend(split_caption_chunks(
                    &vo_text,
                    start_ms,
                    chunk_end,
                    is_portrait,
                ));
                items.push(NarratedCueSummary {
                    index: idx,
                    start_ms,
                    end_ms,
                    speech_ms,
                    audio_file: rel_path,
                    engine: eng_used,
                    text: vo_text,
                });
            } else {
                pacing.append(sc, base_dur, base_dur);
            }
        }
        sp.edit.retime_story(|ms| pacing.map(ms));
        sp.edit.captions = synced_captions;
        total_duration_ms = pacing.after.round() as i64;
        if sp.edit.cover.at_ms > total_duration_ms - 100 {
            sp.edit.cover.at_ms = (total_duration_ms / 4).max(0);
        }
    } else if !sp.edit.captions.is_empty() {
        let story = CompiledStory::compile_auto(&sp, &opts.screenplay_path)?;
        let story_dur = story.story_duration_ms.floor() as i64;
        for (idx, cap) in sp.edit.captions.iter().enumerate() {
            let text = cap.text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            let (audio_path, eng_used) = synthesize_clip(
                opts.engine,
                opts.voice.as_deref(),
                &text,
                opts.rate,
                &audio_dir,
                idx + 1,
            )?;
            engines_seen.push(eng_used.clone());
            let speech_ms = audio_duration_ms(&audio_path)?.ceil() as i64;
            let start_ms = cap.start_ms.clamp(0, (story_dur - 150).max(0));
            let end_ms = (start_ms + speech_ms).min(story_dur).max(start_ms + 100);
            let file_name = audio_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("cue.wav");
            let rel_path = format!("{audio_dir_name}/{file_name}");
            let mut subtitles = BTreeMap::new();
            subtitles.insert(opts.subtitle_lang.to_ascii_lowercase(), text.clone());

            out_cues.push(OutCue {
                start_ms,
                end_ms,
                audio: OutVoice::Recorded {
                    path: rel_path.clone(),
                    offset_ms: 0,
                },
                gain: 1.0,
                subtitles,
            });
            items.push(NarratedCueSummary {
                index: idx,
                start_ms,
                end_ms,
                speech_ms,
                audio_file: rel_path,
                engine: eng_used,
                text,
            });
        }
        total_duration_ms = story_dur;
    } else {
        bail!("No scene `voiceover` or `edit.captions` found to narrate");
    }

    let manifest = OutNarration {
        version: 1,
        source_audio_gain: 1.0,
        cues: out_cues,
    };
    let mut tmp = tempfile::NamedTempFile::new_in(&nar_dir)?;
    serde_json::to_writer_pretty(&mut tmp, &manifest)?;
    tmp.persist_noclobber(&opts.out_narration)?;

    let out_sp_str = if let Some(out_sp) = &opts.out_screenplay {
        let out_sp_dir = out_sp
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        fs::create_dir_all(&out_sp_dir)?;
        if out_sp_dir.canonicalize()? != sp_root.canonicalize()? {
            sp = crate::template::resolve_project_assets(&sp, &sp_root)?;
        }
        let mut tmp_sp = tempfile::NamedTempFile::new_in(&out_sp_dir)?;
        serde_json::to_writer_pretty(&mut tmp_sp, &sp)?;
        tmp_sp.persist_noclobber(out_sp)?;
        Some(out_sp.to_string_lossy().into_owned())
    } else {
        None
    };

    let primary_engine = engines_seen
        .first()
        .cloned()
        .unwrap_or_else(|| "none".to_string());
    let used_voice = opts
        .voice
        .clone()
        .unwrap_or_else(|| "auto".to_string());

    Ok(NarrateReport {
        engine_used: primary_engine,
        voice: used_voice,
        cues: items.len(),
        total_duration_ms,
        out_narration: opts.out_narration.to_string_lossy().into_owned(),
        out_screenplay: out_sp_str,
        audio_dir: audio_dir.to_string_lossy().into_owned(),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fractional_mask_tail_does_not_gain_extra_padding_when_paced_again() {
        let clip: Scene = serde_json::from_value(json!({
            "kind":"clip","source":"sample","start_ms":0,"end_ms":2001,"speed":2.0
        })).unwrap();
        let mut first = Pacing::default();
        first.append(&clip, 1000.5, 2001.);
        first.append(&clip, 1000.5, 1000.5);
        let end = first.map(2001).ceil() as i64;
        assert_eq!(end, 3002);

        let mut second = Pacing::default();
        second.append(&clip, 2001., 2001.);
        second.append(&clip, 1000.5, 2001.);
        assert_eq!(second.map(end), 4002.);
    }

    #[test]
    fn pacing_keeps_masks_and_camera_aligned_with_a_ramp_and_a_terminal() {
        let mut edit: crate::screenplay::Edit = serde_json::from_value(json!({
            "scenes":[
                {"kind":"clip","source":"demo","start_ms":0,"end_ms":2000,
                    "speed_ramp":{"start_speed":1.0,"mid_speed":2.0,"end_speed":3.0},
                    "camera":[{"at_ms":500,"zoom":1.5,"center":{"x":100,"y":100}}]},
                {"kind":"terminal","duration_ms":800,
                    "terminal":{"input":{"mode":"script","steps":[]}}}
            ],
            "redactions":[
                {"start_ms":101,"end_ms":102,"rect":{"x":0,"y":0,"width":10,"height":10}},
                {"start_ms":1100,"end_ms":1800,"rect":{"x":0,"y":0,"width":10,"height":10}}
            ],
            "spotlights":[{"start_ms":1000,"end_ms":1300,
                "rect":{"x":0,"y":0,"width":80,"height":80}}]
        })).unwrap();
        let mut pacing = Pacing::default();
        for (scene, target) in edit.scenes.iter_mut().zip([1500, 1200]) {
            let original = existing_scene_duration_ms(scene, Path::new(".")).unwrap();
            let final_duration = extend_scene(scene, original, target);
            pacing.append(scene, original, final_duration);
        }
        edit.retime_story(|ms| pacing.map(ms));
        assert_eq!(pacing.before, 1800.);
        assert_eq!(pacing.after, 2700.);
        assert_eq!(edit.redactions[0].start_ms, 151);
        assert_eq!(edit.redactions[0].end_ms, 153);
        assert_eq!(edit.redactions[1].start_ms, 1600);
        assert_eq!(edit.redactions[1].end_ms, 2700);
        assert_eq!(edit.spotlights[0].start_ms, 1500);
        assert_eq!(edit.spotlights[0].end_ms, 1800);
        let Scene::Clip { speed_ramp, camera, .. } = &edit.scenes[0] else { unreachable!() };
        assert!(speed_ramp.is_some());
        assert_eq!(camera[0].at_ms, 750);
        assert!((existing_scene_duration_ms(&edit.scenes[0], Path::new(".")).unwrap() - 1500.).abs() < 1e-6);
    }
}

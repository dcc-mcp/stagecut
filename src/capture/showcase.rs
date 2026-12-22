//! Import finalized DCC-CUA recordings offline. No live capture, window lookup
//! or application authorization is performed by this reader.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::media::{inspect_video, VideoReader};
use crate::model::CompiledStory;
use crate::screenplay::{
    Audio, Clip, Edit, FitMode, Recording, Render, Scene, Screenplay, MAX_FPS,
};

mod input;

const SCHEMA: &str = "dcc-cua-recorded-frame-v1";

#[derive(Deserialize)]
struct Manifest {
    finalized: bool,
    active: bool,
    current_partial: Option<PathBuf>,
    width: u32,
    height: u32,
    fps: u32,
    duration_ms: i64,
    frames: u64,
    segments: Vec<Segment>,
    capture_provenance: Option<Mapping>,
}

#[derive(Deserialize)]
struct Mapping {
    input_timeline: Option<input::Metadata>,
    schema: String,
    path: PathBuf,
    sha256: String,
    records: u64,
    frames: u64,
    finalized: bool,
}

#[derive(Deserialize)]
struct Segment {
    index: usize,
    path: PathBuf,
    start_ms: i64,
    duration_ms: i64,
    frames: u64,
    width: u32,
    height: u32,
    fps: u32,
    finalized: bool,
}

#[derive(Deserialize)]
struct Line {
    schema: String,
    #[serde(flatten)]
    sample: Sample,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Sample {
    Pause {
        media_end_ms: i64,
        next_media_sample_index: u64,
    },
    Frame {
        media_sample_index: u64,
        segment_index: usize,
        media_start_ms: i64,
        encoded_width: u32,
        encoded_height: u32,
    },
}

#[derive(Debug, Serialize)]
pub struct ImportReport {
    pub output: Option<PathBuf>,
    pub segments: usize,
    pub frames: u64,
    pub duration_ms: i64,
    pub render_fps: u32,
    pub mapping_verified: bool,
    pub input_verified: bool,
    pub input_actions: usize,
    pub input_samples: usize,
    pub media_sha256: Vec<String>,
    pub warnings: Vec<&'static str>,
}

/// Use only siblings of the selected manifest. This also makes a relocated
/// recording portable even if CUA wrote absolute paths on the capture host.
fn sibling(dir: &Path, original: &Path, suffix: &str) -> Result<PathBuf> {
    let filename = original
        .file_name()
        .and_then(|s| s.to_str())
        .context("Missing capture filename")?;
    ensure!(
        filename.ends_with(suffix)
            && !filename.contains(".partial.")
            && !filename.contains([':', '/', '\\']),
        "Invalid finalized capture file name"
    );
    let path = dir.join(filename);
    ensure!(
        path.is_file() && path.canonicalize()?.parent() == Some(dir),
        "Missing or non-local capture file {filename}"
    );
    Ok(path)
}

fn verify_layout(manifest: &Manifest) -> Result<()> {
    ensure!(
        manifest.finalized
            && !manifest.active
            && manifest.current_partial.is_none()
            && !manifest.segments.is_empty(),
        "Choose a finalized DCC-CUA recording manifest"
    );
    ensure!(
        manifest.width > 0 && manifest.height > 0 && (1..=MAX_FPS).contains(&manifest.fps),
        "Invalid DCC-CUA video dimensions or fps"
    );
    let (mut elapsed, mut count) = (0i64, 0u64);
    for (i, s) in manifest.segments.iter().enumerate() {
        ensure!(
            s.finalized
                && s.index == i
                && s.start_ms == elapsed
                && s.duration_ms > 0
                && s.frames > 0
                && (s.width, s.height, s.fps) == (manifest.width, manifest.height, manifest.fps),
            "DCC-CUA segment {i} must be finalized, contiguous and match the recording format"
        );
        elapsed = elapsed
            .checked_add(s.duration_ms)
            .context("Segment timeline overflow")?;
        count = count
            .checked_add(s.frames)
            .context("Segment frame count overflow")?;
    }
    ensure!(
        elapsed == manifest.duration_ms && count == manifest.frames,
        "DCC-CUA segment totals differ from the manifest"
    );
    Ok(())
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

struct FrameMap {
    input: BufReader<File>,
    hash: Sha256,
    records: u64,
    buffer: Vec<u8>,
}

impl FrameMap {
    fn open(dir: &Path, mapping: &Mapping) -> Result<Self> {
        ensure!(
            mapping.schema == SCHEMA && mapping.finalized,
            "Unsupported or unfinished CUA frame mapping"
        );
        let input = BufReader::new(File::open(sibling(dir, &mapping.path, ".jsonl")?)?);
        Ok(Self {
            input,
            hash: Sha256::new(),
            records: 0,
            buffer: Vec::new(),
        })
    }

    fn next(&mut self) -> Result<Option<Sample>> {
        self.buffer.clear();
        let len = self
            .input
            .by_ref()
            .take(1024 * 1024)
            .read_until(b'\n', &mut self.buffer)?;
        if len == 0 {
            return Ok(None);
        }
        ensure!(len < 1024 * 1024, "Oversize CUA frame record");
        self.hash.update(&self.buffer);
        self.records += 1;
        let line: Line = serde_json::from_slice(&self.buffer)
            .with_context(|| format!("Read CUA capture record {}", self.records))?;
        ensure!(line.schema == SCHEMA, "Invalid CUA frame schema");
        Ok(Some(line.sample))
    }

    fn check(&mut self, index: u64, seg: &Segment, local_index: u64, pts: f64) -> Result<()> {
        let mut sample = self.next()?;
        if let Some(Sample::Pause {
            media_end_ms,
            next_media_sample_index,
        }) = sample
        {
            ensure!(
                media_end_ms == seg.start_ms
                    && next_media_sample_index == index
                    && local_index == 0
                    && pts.abs() <= 0.5
                    && seg.index > 0,
                "CUA pause does not match a segment boundary"
            );
            sample = self.next()?;
        }
        let Some(Sample::Frame {
            media_sample_index,
            segment_index,
            media_start_ms,
            encoded_width,
            encoded_height,
        }) = sample
        else {
            anyhow::bail!("Missing CUA frame mapping at sample {index}")
        };
        ensure!(
            index == media_sample_index
                && segment_index == seg.index
                && (encoded_width, encoded_height) == (seg.width, seg.height)
                && (media_start_ms as f64 - seg.start_ms as f64 - pts).abs() <= 0.5,
            "CUA frame mapping differs from media at sample {index}"
        );
        Ok(())
    }

    fn finish(mut self, m: &Manifest, expected: &Mapping) -> Result<()> {
        match self.next()? {
            None => {}
            Some(Sample::Pause {
                media_end_ms,
                next_media_sample_index,
            }) if media_end_ms == m.duration_ms
                && next_media_sample_index == m.frames
                && self.next()?.is_none() => {}
            _ => anyhow::bail!("Unexpected records after the last CUA video frame"),
        }
        ensure!(
            self.records == expected.records
                && expected.frames == m.frames
                && expected
                    .sha256
                    .eq_ignore_ascii_case(&format!("{:x}", self.hash.finalize())),
            "CUA frame mapping checksum or count mismatch"
        );
        Ok(())
    }
}

/// Validate and optionally create a StageCut screenplay without transcoding.
/// A single segment keeps the recording contract for auto-camera. Resumed or
/// long recordings become ordered clip scenes with independent local clocks.
pub fn import_showcase(path: &Path, output: Option<&Path>) -> Result<ImportReport> {
    ensure!(output.is_none_or(|p| !p.exists()), "Output already exists");
    let input = path.canonicalize()?;
    let dir = input.parent().context("Missing manifest directory")?;
    let manifest: Manifest = serde_json::from_reader(BufReader::new(File::open(&input)?))
        .context("Expected a DCC-CUA showcase.manifest.json")?;
    verify_layout(&manifest)?;
    let mut mapping = manifest
        .capture_provenance
        .as_ref()
        .map(|meta| FrameMap::open(dir, meta))
        .transpose()?;
    let mut timeline = manifest
        .capture_provenance
        .as_ref()
        .and_then(|m| m.input_timeline.as_ref())
        .map(|meta| input::Timeline::open(dir, meta))
        .transpose()?;
    let mut paths = BTreeSet::new();
    let mut hashes = Vec::new();
    let mut edit = Edit::default();
    let mut recording = Recording::default();
    let mut index = 0;
    let out_dir = output
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let beside = output.is_none() || out_dir.canonicalize().ok().as_deref() == Some(dir);
    for s in &manifest.segments {
        let file = sibling(dir, &s.path, ".mp4")?;
        ensure!(paths.insert(file.canonicalize()?), "Duplicate CUA segment");
        hashes.push(digest(&file)?);
        let info = inspect_video(&file)?;
        ensure!(
            (info.width, info.height) == (s.width, s.height)
                && (info.duration_ms - s.duration_ms as f64).abs() <= 1.0,
            "CUA segment {} differs from its reported dimensions or duration",
            s.index
        );
        let mut reader = VideoReader::open(&file)?;
        let mut last = None;
        let mut events = Vec::new();
        for local_index in 0..s.frames {
            let (pts, frame) = reader
                .next_sequential()?
                .context("Missing decoded CUA sample")?;
            ensure!(
                frame.dimensions() == (s.width, s.height)
                    && pts >= 0.0
                    && pts < s.duration_ms as f64
                    && last.map_or(pts.abs() <= 0.5, |t| pts > t),
                "Invalid CUA video sample {index}"
            );
            if let Some(map) = &mut mapping {
                map.check(index, s, local_index, pts)?;
                if let Some(inputs) = &mut timeline {
                    if local_index == 0 {
                        events = inputs.segment(s, &map.buffer)?;
                    } else {
                        inputs.verify_frame(&map.buffer, pts)?;
                    }
                }
            }
            last = Some(pts);
            index += 1;
        }
        ensure!(
            reader.next_sequential()?.is_none(),
            "Extra video samples in CUA segment {}",
            s.index
        );
        let name = if beside {
            Path::new(file.file_name().unwrap())
        } else {
            &file
        };
        let source = Recording {
            platform: timeline
                .as_ref()
                .map(|_| crate::screenplay::Platform::Windows),
            events,
            path: name.to_str().context("Non-UTF-8 segment path")?.to_owned(),
            ..Default::default()
        };
        if manifest.segments.len() == 1 {
            recording = source;
            edit.clips.push(Clip {
                start_ms: 0,
                end_ms: s.duration_ms,
                speed: 1.0,
            });
            edit.audio = (info.audio_streams > 0).then_some(Audio { source_track: 0 });
        } else {
            let key = format!("segment_{}", s.index);
            edit.sources.insert(key.clone(), source);
            edit.scenes.push(Scene::Clip {
                source: key,
                crop: None,
                camera: Vec::new(),
                start_ms: 0,
                end_ms: s.duration_ms,
                speed: 1.0,
                speed_ramp: None,
                fit_mode: FitMode::Contain,
                ken_burns: None,
                color: None,
                stylize: None,
                audio_gain: if info.audio_streams > 0 { 1.0 } else { 0.0 },
                transition_in: None,
                voiceover: None,
                vibe: None,
            });
        }
    }
    let mut warnings = Vec::new();
    if let Some(inputs) = &timeline {
        inputs.finish()?;
        if manifest.segments.len() > 1 {
            warnings.push("Native input is retained per source. Direct each recording separately to render its gestures.");
        }
    }
    if let (Some(map), Some(meta)) = (mapping, manifest.capture_provenance.as_ref()) {
        map.finish(&manifest, meta)?;
    } else {
        warnings.push("No frame mapping supplied. Decoded segment timing and totals were checked without a provenance checksum.");
    }
    let sp = Screenplay {
        version: 1,
        recording,
        matting: None,
        edit,
        render: Render::for_recording(manifest.width, manifest.height, manifest.fps),
    };
    CompiledStory::compile_auto(&sp, output.unwrap_or(&input))?;
    // Inspectors and decoders open paths independently. Recheck every segment
    // after compilation so a replacement cannot silently change the receipt.
    for (segment, expected) in manifest.segments.iter().zip(&hashes) {
        let file = sibling(dir, &segment.path, ".mp4")?;
        ensure!(
            digest(&file)? == *expected,
            "CUA segment {} changed during import",
            segment.index
        );
    }
    if let Some(dest) = output {
        fs::create_dir_all(out_dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(out_dir)?;
        serde_json::to_writer_pretty(&mut tmp, &sp)?;
        tmp.persist_noclobber(dest)?;
    }
    Ok(ImportReport {
        output: output.map(Path::to_owned),
        segments: manifest.segments.len(),
        input_verified: timeline.is_some(),
        input_actions: timeline.as_ref().map_or(0, |t| t.records),
        input_samples: timeline.as_ref().map_or(0, |t| t.samples),
        frames: index,
        duration_ms: manifest.duration_ms,
        render_fps: manifest.fps,
        mapping_verified: manifest.capture_provenance.is_some(),
        media_sha256: hashes,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submillisecond_second_frame_is_not_a_pause_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.jsonl");
        let pause = serde_json::json!({"schema":SCHEMA, "kind":"pause",
            "media_end_ms":500,"next_media_sample_index":6});
        let frame = serde_json::json!({"schema":SCHEMA,"kind":"frame",
            "media_sample_index":6,"segment_index":1,"media_start_ms":500,
            "encoded_width":160,"encoded_height":90});
        fs::write(&path, format!("{pause}\n{frame}\n")).unwrap();
        let segment: Segment = serde_json::from_value(serde_json::json!({
            "index":1,"path":"part.mp4","start_ms":500,"duration_ms":500,
            "frames":5,"width":160,"height":90,"fps":10,"finalized":true
        }))
        .unwrap();
        let mut map = FrameMap {
            input: BufReader::new(File::open(path).unwrap()),
            hash: Sha256::new(),
            records: 0,
            buffer: Vec::new(),
        };
        assert!(map
            .check(6, &segment, 1, 0.25)
            .unwrap_err()
            .to_string()
            .contains("pause"));
    }
}

//! System audio capture queue & timestamp discontinuity alignment helper.
//!
//! Portable ring/queue logic used by the macOS ScreenCaptureKit system audio
//! backend (and unit-tested on all platforms).

use std::collections::VecDeque;

/// Default 48 kHz stereo PCM format matching Opus encoding.
pub const SYSTEM_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const SYSTEM_AUDIO_CHANNELS: usize = 2;
/// Maximum allowed timestamp gap before silence insertion (10 ms = 480 samples).
pub const DISCONTINUITY_TOLERANCE_SAMPLES: i64 = 480;

#[derive(Debug, Clone)]
pub struct AudioChunk {
    /// Presentation timestamp in sample units at 48 kHz.
    pub pts_samples: i64,
    /// Interleaved `f32` samples (`frames * channels`).
    pub samples: Vec<f32>,
}

/// Aligns incoming system audio callbacks onto a continuous 48 kHz timeline,
/// filling gaps with silence and trimming overlapped samples.
#[derive(Debug)]
pub struct SystemAudioQueue {
    channels: usize,
    base_pts: Option<i64>,
    written_samples: i64,
    buffer: VecDeque<f32>,
}

impl SystemAudioQueue {
    pub fn new(channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            base_pts: None,
            written_samples: 0,
            buffer: VecDeque::new(),
        }
    }

    pub fn push(&mut self, chunk: AudioChunk) {
        if chunk.samples.is_empty() {
            return;
        }
        let chunk_frames = (chunk.samples.len() / self.channels) as i64;
        if chunk_frames == 0 {
            return;
        }

        let base = *self.base_pts.get_or_insert(chunk.pts_samples);
        let rel_pts = chunk.pts_samples - base;
        let gap = rel_pts - self.written_samples;

        if gap > DISCONTINUITY_TOLERANCE_SAMPLES {
            // Insert silence to bridge capture discontinuity.
            let pad_floats = (gap as usize) * self.channels;
            self.buffer.extend(std::iter::repeat(0.0f32).take(pad_floats));
            self.written_samples += gap;
        } else if gap < -DISCONTINUITY_TOLERANCE_SAMPLES {
            // Skip overlapping leading samples.
            let skip_frames = (-gap).min(chunk_frames) as usize;
            let skip_floats = skip_frames * self.channels;
            if skip_floats < chunk.samples.len() {
                self.buffer.extend(&chunk.samples[skip_floats..]);
                self.written_samples += chunk_frames - skip_frames as i64;
            }
            return;
        }

        self.buffer.extend(&chunk.samples);
        self.written_samples += chunk_frames;
    }

    pub fn pop_frames(&mut self, max_frames: usize) -> Vec<f32> {
        let want = max_frames * self.channels;
        let take = want.min(self.buffer.len());
        self.buffer.drain(..take).collect()
    }

    pub fn drain_all(&mut self) -> Vec<f32> {
        self.buffer.drain(..).collect()
    }

    pub fn written_samples(&self) -> i64 {
        self.written_samples
    }
}

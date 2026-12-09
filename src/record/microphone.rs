//! WASAPI capture through CPAL. Timestamp each device buffer at its first
//! sample; the video thread downmixes/resamples and writes on the video clock.
use crate::media::WebmEncoder;
use anyhow::{anyhow, bail, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, Sample, SampleFormat, SizedSample,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, Receiver, SyncSender},
    Arc,
};
use std::time::{Duration, Instant};

const RATE: u64 = 48_000;

struct Packet {
    start: Instant,
    samples: Vec<f32>,
}

pub(super) struct Microphone {
    _stream: cpal::Stream,
    timeline: AudioTimeline,
}

struct AudioTimeline {
    packets: Receiver<Packet>,
    failed: Arc<AtomicBool>,
    rate: u32,
    pending: Option<(i64, Vec<f32>)>,
    written: u64,
    captured: u64,
}

pub(super) fn list() -> Result<serde_json::Value> {
    let host = cpal::default_host();
    let default = host
        .default_input_device()
        .and_then(|device| device.name().ok());
    let mut names: Vec<_> = host
        .input_devices()?
        .map(|d| d.name())
        .collect::<Result<_, _>>()?;
    names.sort();
    Ok(serde_json::json!({"default": default, "microphones": names}))
}

fn device(name: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        return host.default_input_device().ok_or_else(|| anyhow!(
            "No default Windows microphone. Use record --list-microphones to inspect available inputs"
        ));
    }
    let mut matches = host
        .input_devices()?
        .filter(|device| device.name().ok().as_deref() == Some(name));
    let device = matches
        .next()
        .context("Selected Windows microphone is unavailable")?;
    anyhow::ensure!(matches.next().is_none(), "Microphone name is ambiguous");
    Ok(device)
}

impl Microphone {
    pub fn open(name: &str) -> Result<Self> {
        let device = device(name)?;
        let supported = device
            .default_input_config()
            .context("Read microphone format")?;
        let format = supported.sample_format();
        let mut config = supported.config();
        // Keep several engine periods available when a busy DCC host delays a callback.
        let desired = config.sample_rate.0;
        let frames = match supported.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => desired.clamp(*min, *max),
            cpal::SupportedBufferSize::Unknown => desired,
        };
        config.buffer_size = cpal::BufferSize::Fixed(frames);
        let (send, packets) = sync_channel(256);
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, &config, send, &failed)?,
            SampleFormat::I16 => stream::<i16>(&device, &config, send, &failed)?,
            SampleFormat::I32 => stream::<i32>(&device, &config, send, &failed)?,
            SampleFormat::U16 => stream::<u16>(&device, &config, send, &failed)?,
            other => bail!("Unsupported microphone format: {other:?}"),
        };
        stream.play().context("Start Windows microphone")?;
        // WASAPI can take several callbacks to start delivering a remote endpoint.
        // Establish availability before assigning the first video timestamp.
        packets
            .recv_timeout(Duration::from_secs(5))
            .context("Microphone started but supplied no initial buffer within five seconds")?;
        Ok(Self {
            _stream: stream,
            timeline: AudioTimeline::new(packets, failed, config.sample_rate.0),
        })
    }

    pub fn timing(&self) -> super::MicrophoneTiming {
        super::MicrophoneTiming {
            sample_rate: RATE as u32,
            device_samples: self.timeline.captured,
            padded_samples: self.timeline.written - self.timeline.captured,
        }
    }

    pub fn write_until(
        &mut self,
        encoder: &mut WebmEncoder,
        epoch: Instant,
        limit: u64,
        final_block: bool,
    ) -> Result<()> {
        self.timeline
            .write_until(encoder, epoch, limit, final_block)
    }
}

impl AudioTimeline {
    fn new(packets: Receiver<Packet>, failed: Arc<AtomicBool>, rate: u32) -> Self {
        Self {
            packets,
            failed,
            rate,
            pending: None,
            written: 0,
            captured: 0,
        }
    }
    fn write_until(
        &mut self,
        encoder: &mut WebmEncoder,
        epoch: Instant,
        limit: u64,
        final_block: bool,
    ) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(1500);
        while self.written < limit {
            if self.failed.load(Ordering::Acquire) {
                bail!("Microphone disconnected or its capture queue overflowed");
            }
            if self.pending.is_none() {
                let packet = if final_block {
                    self.packets
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .ok()
                } else {
                    self.packets.try_recv().ok()
                };
                let Some(packet) = packet else { break };
                let offset = if packet.start >= epoch {
                    (packet.start - epoch).as_secs_f64()
                } else {
                    -(epoch - packet.start).as_secs_f64()
                };
                let start = (offset * RATE as f64).round() as i64;
                let samples = resample(&packet.samples, self.rate);
                self.pending = Some((start, samples));
            }
            let (start, samples) = self.pending.as_ref().unwrap();
            if *start > self.written as i64 {
                let gap = (*start as u64).min(limit) - self.written;
                encoder.push_audio_silence(gap as usize)?;
                self.written += gap;
                continue;
            }
            let skip = (self.written as i64 - *start) as usize;
            let n = samples
                .len()
                .saturating_sub(skip)
                .min((limit - self.written) as usize);
            if n > 0 {
                encoder.push_audio_samples(&samples[skip..skip + n])?;
                self.captured += n as u64;
                self.written += n as u64;
            }
            if skip + n >= samples.len() {
                self.pending = None;
            }
        }
        if final_block {
            if self.captured == 0 {
                bail!("Microphone supplied no samples during recording");
            }
            encoder.push_audio_silence((limit - self.written) as usize)?;
            self.written = limit;
        }
        Ok(())
    }
}

fn stream<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    send: SyncSender<Packet>,
    failed: &Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let overflow = failed.clone();
    let error = failed.clone();
    let mut clock_origin = None;
    Ok(device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            // WASAPI timestamps each buffer on one hardware clock. Anchor it once:
            // scheduling delays between callbacks must not shift contiguous samples.
            let time = info.timestamp();
            let (device_origin, local_origin) = *clock_origin.get_or_insert_with(|| {
                let now = Instant::now();
                let latency = time
                    .callback
                    .duration_since(&time.capture)
                    .unwrap_or_default();
                (time.capture, now.checked_sub(latency).unwrap_or(now))
            });
            let start = if let Some(delta) = time.capture.duration_since(&device_origin) {
                local_origin.checked_add(delta)
            } else {
                device_origin
                    .duration_since(&time.capture)
                    .and_then(|delta| local_origin.checked_sub(delta))
            };
            let Some(start) = start else {
                overflow.store(true, Ordering::Release);
                return;
            };
            let samples = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame.iter().map(|v| f32::from_sample(*v)).sum::<f32>() / channels as f32
                })
                .collect();
            if send.try_send(Packet { start, samples }).is_err() {
                overflow.store(true, Ordering::Release);
            }
        },
        move |_| error.store(true, Ordering::Release),
        None,
    )?)
}

fn resample(input: &[f32], rate: u32) -> Vec<f32> {
    let count = (input.len() as u64 * RATE + u64::from(rate) / 2) / u64::from(rate);
    (0..count)
        .map(|i| {
            let pos = i * u64::from(rate);
            let index = (pos / RATE) as usize;
            let a = input[index];
            let b = input.get(index + 1).copied().unwrap_or(a);
            a + (b - a) * ((pos % RATE) as f32 / RATE as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_buffers_preserve_length_on_the_opus_clock() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let input = vec![0.25; rate as usize / 100];
            let output = resample(&input, rate);
            assert_eq!(output.len(), 480);
            assert!(output.iter().all(|value| *value == 0.25));
        }
        assert!(resample(&[], 48_000).is_empty());
    }

    #[test]
    fn decoded_pulse_lines_up_with_the_source_frame() -> Result<()> {
        if crate::ffmpeg_ffi::Ffmpeg::get().is_err() {
            return Ok(());
        }
        use crate::media::{
            audio::extract_filtered_audio_f32, verify_rendered_webm, EncodeProfile,
        };

        let temp = tempfile::tempdir()?;
        let path = temp.path().join("sync.webm");
        let mut encoder = WebmEncoder::create(&path, 32, 32, 20, EncodeProfile::Realtime, Some(1))?;
        let epoch = Instant::now();
        let (tx, rx) = sync_channel(2);
        // The second callback overlaps the first by ten milliseconds.
        for (start_ms, duration_ms) in [(200, 50), (240, 60)] {
            let waveform = (0..duration_ms * 48)
                .map(|i| 0.6 * (i as f32 * std::f32::consts::TAU / 48.0).sin())
                .collect();
            tx.send(Packet {
                start: epoch + Duration::from_millis(start_ms),
                samples: waveform,
            })
            .unwrap();
        }
        drop(tx);
        let mut timeline = AudioTimeline::new(rx, Arc::new(AtomicBool::new(false)), 48_000);
        for frame in 0..10 {
            let value = if (4..6).contains(&frame) { 255 } else { 0 };
            let image =
                image::RgbaImage::from_pixel(32, 32, image::Rgba([value, value, value, 255]));
            encoder.encode_rgba(&image, frame)?;
            timeline.write_until(
                &mut encoder,
                epoch,
                (frame as u64 + 1) * RATE / 20,
                frame == 9,
            )?;
        }
        assert_eq!(timeline.captured, 4_800);
        encoder.finish()?;
        verify_rendered_webm(&path, 32, 32, 20, 10, Some(1))?;
        let mut reader = crate::media::VideoReader::open(&path)?;
        for (ms, lit) in [(150.0, false), (200.0, true), (250.0, true), (300.0, false)] {
            assert_eq!(reader.frame_at(ms)?.get_pixel(16, 16)[0] > 128, lit);
        }
        let (samples, channels) = extract_filtered_audio_f32(&path, 0, 0, 500, 24_000)?;
        assert_eq!(channels, 1);
        let first = samples
            .iter()
            .position(|s| s.abs() > 0.15)
            .context("Decoded pulse missing")?;
        let last = samples.iter().rposition(|s| s.abs() > 0.15).unwrap();
        eprintln!(
            "Decoded pulse: {:.2} to {:.2} ms; frame markers: 200 to 300 ms",
            first as f64 / 48.0,
            last as f64 / 48.0
        );
        assert!(first.abs_diff(9_600) < 480 && last.abs_diff(14_400) < 480);
        Ok(())
    }

    #[test]
    #[ignore = "opens the default Windows microphone for one second"]
    fn real_microphone_muxes_one_second_of_aligned_audio() -> Result<()> {
        use crate::media::{verify_rendered_webm, EncodeProfile};
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("mic-check.webm");
        let mut encoder = WebmEncoder::create(&path, 32, 32, 10, EncodeProfile::Realtime, Some(1))?;
        let name = std::env::var("STAGECUT_TEST_MICROPHONE").unwrap_or_default();
        let mut mic = Microphone::open(&name)?;
        let first = Instant::now();
        let frame = image::RgbaImage::new(32, 32);
        for tick in 0..10 {
            encoder.encode_rgba(&frame, tick)?;
            let next = first + Duration::from_millis((tick as u64 + 1) * 100);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            mic.write_until(&mut encoder, first, (tick as u64 + 1) * RATE / 10, false)?;
        }
        mic.write_until(&mut encoder, first, RATE, true)?;
        assert!(
            mic.timeline.captured >= RATE * 8 / 10,
            "only {} device samples in one second",
            mic.timeline.captured
        );
        eprintln!(
            "Device supplied {} of {} timeline samples",
            mic.timeline.captured, RATE
        );
        drop(mic);
        encoder.finish()?;
        let report = verify_rendered_webm(&path, 32, 32, 10, 10, Some(1))?;
        assert_eq!(report.audio_streams, 1);
        Ok(())
    }
}

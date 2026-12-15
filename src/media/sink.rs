//! Optional external hardware sink. StageCut still composites, mixes and verifies.
use super::{EncodeProfile, VideoEncoder, VideoFormat, AUDIO_SAMPLE_RATE};
use crate::model::CompiledStory;
use anyhow::{bail, Context, Result};
use image::RgbaImage;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use tempfile::NamedTempFile;

pub(super) enum Sink {
    Native {
        encoder: VideoEncoder,
        audio: Option<(Vec<f32>, i32)>,
        silence: usize,
    },
    Nvenc(Hardware),
}

pub(super) struct Hardware {
    child: Child,
    _audio: Option<NamedTempFile>,
}

impl Drop for Hardware {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Sink {
    pub fn open(
        story: &CompiledStory,
        output: &Path,
        format: VideoFormat,
        ffmpeg: Option<&Path>,
        audio: Option<(Vec<f32>, i32)>,
        silence: usize,
    ) -> Result<Self> {
        let (w, h, fps) = (story.output_width, story.output_height, story.fps);
        let Some(executable) = ffmpeg else {
            let encoder = VideoEncoder::for_format(
                output,
                w,
                h,
                fps,
                EncodeProfile::Offline,
                audio.as_ref().map(|(_, ch)| *ch),
                format,
            )?;
            return Ok(Self::Native {
                encoder,
                audio,
                silence,
            });
        };
        if format != VideoFormat::Mp4 {
            bail!("NVENC requires an MP4 destination");
        }
        let mut command = Command::new(executable);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{w}x{h}"),
            "-r",
            &fps.to_string(),
            "-i",
            "pipe:0",
        ]);
        let staged = if let Some((pcm, ch)) = audio.as_ref() {
            let file = NamedTempFile::new().context("Stage NVENC audio")?;
            let mut writer = BufWriter::new(file.as_file());
            for sample in
                std::iter::repeat_n(0.0_f32, silence * *ch as usize).chain(pcm.iter().copied())
            {
                writer.write_all(&sample.to_le_bytes())?;
            }
            writer.flush()?;
            drop(writer);
            command
                .args([
                    "-f",
                    "f32le",
                    "-ar",
                    &AUDIO_SAMPLE_RATE.to_string(),
                    "-ac",
                    &ch.to_string(),
                    "-i",
                ])
                .arg(file.path())
                .args(["-c:a", "aac", "-b:a", "192k"]);
            Some(file)
        } else {
            None
        };
        command.args([
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p5",
            "-rc",
            "vbr",
            "-cq",
            "17",
            "-b:v",
            "0",
            "-vf",
            "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
            "-colorspace",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_range",
            "tv",
            // Some NVENC drivers omit primaries and transfer from the SPS
            // even when FFmpeg receives explicit color options.
            "-bsf:v",
            "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0",
            "-movflags",
            "+faststart",
        ]);
        if super::macroblocks_per_second(w, h, fps) > 2_073_600 {
            command.args(["-level:v", "6.1"]);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let child = command
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .context("Launch the requested NVENC FFmpeg executable")?;
        Ok(Self::Nvenc(Hardware {
            child,
            _audio: staged,
        }))
    }

    pub fn encode_rgba(&mut self, image: &RgbaImage, pts: i64) -> Result<()> {
        match self {
            Self::Native { encoder, .. } => encoder.encode_rgba(image, pts),
            Self::Nvenc(hw) => hw
                .child
                .stdin
                .as_mut()
                .context("NVENC input closed")?
                .write_all(image.as_raw())
                .context("Stream frame to NVENC"),
        }
    }

    pub fn finish(self) -> Result<()> {
        match self {
            Self::Native {
                mut encoder,
                audio,
                silence,
            } => {
                if let Some((pcm, _)) = audio {
                    encoder.push_audio_silence(silence)?;
                    encoder.push_audio_samples(&pcm)?;
                }
                encoder.finish()
            }
            Self::Nvenc(mut hw) => {
                drop(hw.child.stdin.take());
                let status = hw.child.wait()?;
                if !status.success() {
                    bail!("NVENC encoding failed with {status}");
                }
                Ok(())
            }
        }
    }
}

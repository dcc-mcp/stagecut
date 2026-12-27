//! Video inspection, sequential RGBA decoding, MP4 and WebM encoding,
//! screenplay rendering, single-frame extraction, and post-render verification.

pub mod audio;
pub mod audio_polish;
pub mod beats;
pub mod gif;
pub(crate) mod narration;
pub mod sfx;
mod sink;

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::os::raw::{c_int, c_void};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use serde::Serialize;
use tempfile::{Builder, NamedTempFile};

use self::narration::Narration;
use crate::annotation::{save_png_no_overwrite, validate_png_output_path};
use crate::compositor::Compositor;
use crate::ffmpeg_ffi::{
    codec_ctx_codec_id, codec_ctx_flags, codec_ctx_height, codec_ctx_pix_fmt,
    codec_ctx_set_bit_rate, codec_ctx_set_codec_type, codec_ctx_set_dimensions,
    codec_ctx_set_flags, codec_ctx_set_framerate, codec_ctx_set_pix_fmt, codec_ctx_set_time_base,
    codec_ctx_time_base, codec_ctx_width, codecpar_codec_id, codecpar_codec_type, fmt_duration,
    fmt_nb_streams, fmt_oformat, fmt_pb_ptr, fmt_stream, frame_best_effort_timestamp, frame_data,
    frame_height, frame_linesize, frame_pts, frame_set_dimensions, frame_set_format, frame_set_pts,
    frame_width, oformat_flags, stream_avg_frame_rate, stream_codecpar, stream_duration,
    stream_set_time_base, stream_time_base, AVPacketBuf, AVRational, Ffmpeg, AVERROR_EAGAIN,
    AVERROR_EOF, AVFMT_GLOBALHEADER, AVIO_FLAG_WRITE, AVMEDIA_TYPE_AUDIO, AVMEDIA_TYPE_VIDEO,
    AV_CODEC_FLAG_GLOBAL_HEADER, AV_NOPTS_VALUE, AV_PIX_FMT_RGBA, AV_PIX_FMT_YUV420P, SWS_BICUBIC,
    SWS_BILINEAR,
};
use crate::graphics::Graphics;
use crate::media::audio::{
    extract_filtered_audio_f32, pcm_buffer, verify_rendered_audio_for_codec, AudioStreamEncoder,
    AudioWindow, AUDIO_SAMPLE_RATE,
};
use crate::model::{CompiledCompareSide, CompiledScene, CompiledSceneKind, CompiledStory};
use crate::screenplay::{Cover, DesktopPreset, FitMode, KenBurnsSpec, SpeedRamp};
use crate::transitions::{blend_transition_with_options, compose_compare, reframe_to_canvas};

pub const MAX_RENDER_BYTES: u64 = 100 * 1024 * 1024;

/// File types routed directly to the local decoder by review and auto-camera.
pub fn is_video_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp4" | "webm" | "mov" | "mkv" | "m4v" | "avi"
        )
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ms: f64,
    pub codec: String,
    pub pixel_format: String,
    pub fps: f64,
    pub audio_streams: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderReport {
    pub audio_streams: usize,
    pub bytes: u64,
    pub codec: String,
    pub cover: Cover,
    pub dimensions: [u32; 2],
    pub duration_ms: f64,
    pub fps: u32,
    pub frames: usize,
    pub output: String,
    pub pixel_format: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_audio_track: Option<usize>,
    pub story_duration_ms: f64,
    pub story_frames: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct VerifiedVideo {
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub duration_ms: f64,
    pub codec: String,
    pub pixel_format: String,
    pub audio_streams: usize,
}

/// Inspect a video file and return its stream metadata (`stagecut inspect`).
pub fn inspect_video(path: &Path) -> Result<VideoInfo> {
    let ff = Ffmpeg::get()?;
    let cpath = Ffmpeg::path_to_cstring(path)?;
    let mut fmt_ctx: *mut c_void = std::ptr::null_mut();

    unsafe {
        let r = (ff.avformat_open_input)(
            &mut fmt_ctx,
            cpath.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
        );
        ff.check(r, "Open video")?;
        let _fmt_guard = InputFormatGuard(&mut fmt_ctx);

        let r = (ff.avformat_find_stream_info)(fmt_ctx, std::ptr::null_mut());
        ff.check(r, "Inspect video streams")?;

        let nb_streams = fmt_nb_streams(fmt_ctx) as usize;
        let mut audio_streams = 0usize;
        for i in 0..nb_streams {
            let st = fmt_stream(fmt_ctx, i);
            let par = stream_codecpar(st);
            if codecpar_codec_type(par) == AVMEDIA_TYPE_AUDIO {
                audio_streams += 1;
            }
        }

        let v_idx =
            (ff.av_find_best_stream)(fmt_ctx, AVMEDIA_TYPE_VIDEO, -1, -1, std::ptr::null_mut(), 0);
        if v_idx < 0 {
            bail!("Source has no video stream");
        }

        let st = fmt_stream(fmt_ctx, v_idx as usize);
        let par = stream_codecpar(st);
        let codec_id = codecpar_codec_id(par);
        let decoder = (ff.avcodec_find_decoder)(codec_id);
        if decoder.is_null() {
            bail!("Unsupported video codec: {}", ff.codec_name(codec_id));
        }

        let mut codec_ctx = (ff.avcodec_alloc_context3)(decoder);
        if codec_ctx.is_null() {
            bail!("Allocate video decoder context");
        }
        let _codec_guard = CodecContextGuard(&mut codec_ctx);

        let r = (ff.avcodec_parameters_to_context)(codec_ctx, par);
        ff.check(r, "Copy video decoder parameters")?;

        let r = (ff.avcodec_open2)(codec_ctx, decoder, std::ptr::null_mut());
        ff.check(r, "Open video decoder")?;

        let width = codec_ctx_width(codec_ctx);
        let height = codec_ctx_height(codec_ctx);
        if width <= 0 || height <= 0 {
            bail!("Source video has invalid dimensions");
        }
        let pix_fmt = codec_ctx_pix_fmt(codec_ctx);
        let codec = ff.codec_name(codec_ctx_codec_id(codec_ctx));
        let pixel_format = ff.pix_fmt_name(pix_fmt);

        let avg_fr = stream_avg_frame_rate(st);
        let fps = if avg_fr.num > 0 && avg_fr.den > 0 {
            avg_fr.to_f64()
        } else {
            0.0
        };

        let st_tb = stream_time_base(st);
        let st_dur = stream_duration(st);
        let container_dur = fmt_duration(fmt_ctx);

        let mut duration_ms = if st_dur > 0 && st_dur != AV_NOPTS_VALUE && st_tb.den > 0 {
            (st_dur as f64) * st_tb.to_f64() * 1000.0
        } else if container_dur > 0 && container_dur != AV_NOPTS_VALUE {
            (container_dur as f64) / 1000.0
        } else {
            0.0
        };

        // WebM files occasionally omit stream/container duration headers; fall back to
        // scanning packet timestamps so `inspect` and `validate` always succeed.
        if duration_ms <= 0.0 || !duration_ms.is_finite() {
            let mut pkt = AVPacketBuf::new_zeroed();
            (ff.av_init_packet)(pkt.as_mut_ptr());
            let mut frame_count = 0usize;
            let mut max_pts_ms = 0.0f64;
            let mut prev_pts_ms: Option<f64> = None;
            let mut last_step_ms = if fps > 0.0 { 1000.0 / fps } else { 0.0 };

            while (ff.av_read_frame)(fmt_ctx, pkt.as_mut_ptr()) >= 0 {
                if pkt.stream_index() == v_idx {
                    frame_count += 1;
                    let pts = pkt.pts();
                    if pts != AV_NOPTS_VALUE && st_tb.den > 0 {
                        let ms = (pts as f64) * st_tb.to_f64() * 1000.0;
                        if let Some(prev) = prev_pts_ms {
                            if ms > prev {
                                last_step_ms = ms - prev;
                            }
                        }
                        prev_pts_ms = Some(ms);
                        if ms > max_pts_ms {
                            max_pts_ms = ms;
                        }
                    }
                }
                (ff.av_packet_unref)(pkt.as_mut_ptr());
            }
            if frame_count > 0 {
                duration_ms = if last_step_ms > 0.0 {
                    max_pts_ms + last_step_ms
                } else if fps > 0.0 {
                    (frame_count as f64) * 1000.0 / fps
                } else {
                    max_pts_ms
                };
            }
        }

        if duration_ms <= 0.0 || !duration_ms.is_finite() {
            bail!("Source recording duration unavailable");
        }

        Ok(VideoInfo {
            width: width as u32,
            height: height as u32,
            duration_ms,
            codec,
            pixel_format,
            fps,
            audio_streams,
        })
    }
}

/// Sequential RGBA frame decoder with timestamp tracking.
pub struct VideoReader {
    fmt_ctx: *mut c_void,
    codec_ctx: *mut c_void,
    sws_ctx: *mut c_void,
    rgba_frame: *mut c_void,
    dec_frame: *mut c_void,
    stream_index: c_int,
    stream_time_base: AVRational,
    width: u32,
    height: u32,
    fps_fallback: f64,
    frame_index: usize,
    flushed: bool,
    eof: bool,
    current: Option<(f64, RgbaImage)>,
    next: Option<(f64, RgbaImage)>,
}

impl Drop for VideoReader {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !self.sws_ctx.is_null() {
                    (ff.sws_freeContext)(self.sws_ctx);
                }
                if !self.rgba_frame.is_null() {
                    (ff.av_frame_free)(&mut self.rgba_frame);
                }
                if !self.dec_frame.is_null() {
                    (ff.av_frame_free)(&mut self.dec_frame);
                }
                if !self.codec_ctx.is_null() {
                    (ff.avcodec_free_context)(&mut self.codec_ctx);
                }
                if !self.fmt_ctx.is_null() {
                    (ff.avformat_close_input)(&mut self.fmt_ctx);
                }
            }
        }
    }
}

impl VideoReader {
    pub fn open(path: &Path) -> Result<Self> {
        let ff = Ffmpeg::get()?;
        let cpath = Ffmpeg::path_to_cstring(path)?;
        let mut fmt_ctx: *mut c_void = std::ptr::null_mut();

        unsafe {
            let r = (ff.avformat_open_input)(
                &mut fmt_ctx,
                cpath.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
            );
            ff.check(r, "Open source video")?;

            let r = (ff.avformat_find_stream_info)(fmt_ctx, std::ptr::null_mut());
            if r < 0 {
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Inspect source video")?;
            }

            let v_idx = (ff.av_find_best_stream)(
                fmt_ctx,
                AVMEDIA_TYPE_VIDEO,
                -1,
                -1,
                std::ptr::null_mut(),
                0,
            );
            if v_idx < 0 {
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Source has no video stream");
            }

            let st = fmt_stream(fmt_ctx, v_idx as usize);
            let par = stream_codecpar(st);
            let codec_id = codecpar_codec_id(par);
            let decoder = (ff.avcodec_find_decoder)(codec_id);
            if decoder.is_null() {
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Unsupported video codec: {}", ff.codec_name(codec_id));
            }

            let mut codec_ctx = (ff.avcodec_alloc_context3)(decoder);
            if codec_ctx.is_null() {
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Allocate video decoder context");
            }

            let r = (ff.avcodec_parameters_to_context)(codec_ctx, par);
            if r < 0 {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Copy video decoder parameters")?;
            }

            let r = (ff.avcodec_open2)(codec_ctx, decoder, std::ptr::null_mut());
            if r < 0 {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Open video decoder")?;
            }

            let width = codec_ctx_width(codec_ctx);
            let height = codec_ctx_height(codec_ctx);
            if width <= 0 || height <= 0 {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Invalid source video dimensions");
            }

            let dec_frame = (ff.av_frame_alloc)();
            if dec_frame.is_null() {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Allocate decode frame");
            }

            let avg_fr = stream_avg_frame_rate(st);
            let fps_fallback = if avg_fr.num > 0 && avg_fr.den > 0 {
                avg_fr.to_f64()
            } else {
                30.0
            };

            let mut reader = Self {
                fmt_ctx,
                codec_ctx,
                sws_ctx: std::ptr::null_mut(),
                rgba_frame: std::ptr::null_mut(),
                dec_frame,
                stream_index: v_idx,
                stream_time_base: stream_time_base(st),
                width: width as u32,
                height: height as u32,
                fps_fallback,
                frame_index: 0,
                flushed: false,
                eof: false,
                current: None,
                next: None,
            };

            // Prime the first frame immediately.
            reader.current = reader.decode_next()?;
            if reader.current.is_none() {
                bail!("Video is empty");
            }
            reader.next = reader.decode_next()?;

            Ok(reader)
        }
    }

    /// Return the frame active at `target_ms` (holds the last decoded frame whose
    /// timestamp is `<= target_ms`, advancing monotonically).
    pub fn frame_at(&mut self, target_ms: f64) -> Result<&RgbaImage> {
        self.advance_to(target_ms)?;
        self.current_image()
    }

    /// Consume and yield decoded `(pts_ms, RgbaImage)` frames sequentially in O(1) memory.
    pub fn next_sequential(&mut self) -> Result<Option<(f64, RgbaImage)>> {
        let out = self.current.take();
        if out.is_some() {
            self.current = self.next.take();
            if self.current.is_some() {
                self.next = self.decode_next()?;
            }
        }
        Ok(out)
    }

    fn holds_until(&self, target_ms: f64) -> bool {
        self.next.as_ref().is_none_or(|(next_ms, _)| *next_ms > target_ms + 1e-3)
    }

    fn advance_to(&mut self, target_ms: f64) -> Result<()> {
        while !self.holds_until(target_ms) {
            self.current = self.next.take();
            self.next = self.decode_next()?;
        }
        Ok(())
    }

    fn current_image(&self) -> Result<&RgbaImage> {
        self.current
            .as_ref()
            .map(|(_, img)| img)
            .ok_or_else(|| anyhow!("Reader primed its first frame"))
    }

    fn decode_next(&mut self) -> Result<Option<(f64, RgbaImage)>> {
        if self.eof {
            return Ok(None);
        }
        let ff = Ffmpeg::get()?;
        let mut pkt = AVPacketBuf::new_zeroed();
        unsafe {
            (ff.av_init_packet)(pkt.as_mut_ptr());

            loop {
                let r = (ff.avcodec_receive_frame)(self.codec_ctx, self.dec_frame);
                if r >= 0 {
                    let img = self.convert_current_frame(ff)?;
                    let ts = frame_best_effort_timestamp(self.dec_frame);
                    let pts = if ts != AV_NOPTS_VALUE {
                        ts
                    } else {
                        frame_pts(self.dec_frame)
                    };
                    let ms = if pts != AV_NOPTS_VALUE && self.stream_time_base.den > 0 {
                        (pts as f64) * self.stream_time_base.to_f64() * 1000.0
                    } else {
                        (self.frame_index as f64) * 1000.0 / self.fps_fallback
                    };
                    self.frame_index += 1;
                    return Ok(Some((ms, img)));
                }
                if r == AVERROR_EOF {
                    self.eof = true;
                    return Ok(None);
                }
                if r != AVERROR_EAGAIN {
                    ff.check(r, "Decode source video frame")?;
                }

                if self.flushed {
                    self.eof = true;
                    return Ok(None);
                }

                loop {
                    let rr = (ff.av_read_frame)(self.fmt_ctx, pkt.as_mut_ptr());
                    if rr == AVERROR_EOF {
                        self.flushed = true;
                        let sr = (ff.avcodec_send_packet)(self.codec_ctx, std::ptr::null());
                        if sr < 0 && sr != AVERROR_EOF {
                            ff.check(sr, "Flush source video decoder")?;
                        }
                        break;
                    }
                    ff.check(rr, "Read source video packet")?;
                    if pkt.stream_index() == self.stream_index {
                        let sr = (ff.avcodec_send_packet)(self.codec_ctx, pkt.as_mut_ptr());
                        (ff.av_packet_unref)(pkt.as_mut_ptr());
                        ff.check(sr, "Send source video packet")?;
                        break;
                    }
                    (ff.av_packet_unref)(pkt.as_mut_ptr());
                }
            }
        }
    }

    unsafe fn convert_current_frame(&mut self, ff: &Ffmpeg) -> Result<RgbaImage> {
        let fw = frame_width(self.dec_frame) as u32;
        let fh = frame_height(self.dec_frame) as u32;
        if fw != self.width || fh != self.height {
            bail!("Frame dimensions differ");
        }
        let src_fmt = crate::ffmpeg_ffi::frame_format(self.dec_frame);

        if self.sws_ctx.is_null() {
            self.sws_ctx = (ff.sws_getContext)(
                self.width as c_int,
                self.height as c_int,
                src_fmt,
                self.width as c_int,
                self.height as c_int,
                AV_PIX_FMT_RGBA,
                SWS_BILINEAR,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if self.sws_ctx.is_null() {
                bail!("Allocate frame scaler");
            }
        }

        let src_ptrs: [*const u8; 4] = [
            frame_data(self.dec_frame, 0),
            frame_data(self.dec_frame, 1),
            frame_data(self.dec_frame, 2),
            frame_data(self.dec_frame, 3),
        ];
        let src_strides: [c_int; 4] = [
            frame_linesize(self.dec_frame, 0),
            frame_linesize(self.dec_frame, 1),
            frame_linesize(self.dec_frame, 2),
            frame_linesize(self.dec_frame, 3),
        ];
        if self.rgba_frame.is_null() {
            let mut frame = (ff.av_frame_alloc)();
            if frame.is_null() {
                bail!("Allocate RGBA decode frame");
            }
            frame_set_dimensions(frame, self.width as c_int, self.height as c_int);
            frame_set_format(frame, AV_PIX_FMT_RGBA);
            // Align destination rows to 64 bytes so libswscale SIMD kernels (which can
            // write up to the next 16-pixel / 64-byte boundary for non-aligned widths
            // such as 570 or 360) always land inside allocated row padding.
            let r = (ff.av_frame_get_buffer)(frame, 64);
            if r < 0 {
                (ff.av_frame_free)(&mut frame);
                ff.check(r, "Allocate RGBA frame buffer")?;
            }
            self.rgba_frame = frame;
        }

        let dst_ptr = frame_data(self.rgba_frame, 0);
        let dst_stride = frame_linesize(self.rgba_frame, 0);
        let row_bytes = (self.width as usize)
            .checked_mul(4)
            .ok_or_else(|| anyhow!("RGBA row size overflow"))?;
        if dst_ptr.is_null() || dst_stride <= 0 || (dst_stride as usize) < row_bytes {
            bail!("Invalid RGBA decode frame buffer");
        }
        let dst_ptrs: [*mut u8; 4] = [
            dst_ptr,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ];
        let dst_strides: [c_int; 4] = [dst_stride, 0, 0, 0];

        let r = (ff.sws_scale)(
            self.sws_ctx,
            src_ptrs.as_ptr(),
            src_strides.as_ptr(),
            0,
            self.height as c_int,
            dst_ptrs.as_ptr(),
            dst_strides.as_ptr(),
        );
        if r <= 0 {
            bail!("Convert decoded frame to RGBA");
        }

        let height = self.height as usize;
        let total_bytes = row_bytes
            .checked_mul(height)
            .ok_or_else(|| anyhow!("RGBA frame size overflow"))?;
        let mut rgba = vec![0u8; total_bytes];
        let dst_stride_usize = dst_stride as usize;
        if dst_stride_usize == row_bytes {
            std::ptr::copy_nonoverlapping(dst_ptr, rgba.as_mut_ptr(), total_bytes);
        } else {
            for y in 0..height {
                std::ptr::copy_nonoverlapping(
                    dst_ptr.add(y * dst_stride_usize),
                    rgba.as_mut_ptr().add(y * row_bytes),
                    row_bytes,
                );
            }
        }

        RgbaImage::from_raw(self.width, self.height, rgba)
            .ok_or_else(|| anyhow!("Construct RGBA image buffer"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeProfile {
    Offline,
    Realtime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoFormat {
    Mp4,
    Webm,
}

impl VideoFormat {
    pub(crate) fn from_output(path: &Path) -> Result<Self> {
        let ext = path.extension().and_then(|ext| ext.to_str());
        match ext {
            Some(ext) if ext.eq_ignore_ascii_case("mp4") => Ok(Self::Mp4),
            Some(ext) if ext.eq_ignore_ascii_case("webm") => Ok(Self::Webm),
            _ => bail!("Output path must end in .mp4 or .webm."),
        }
    }

    pub(crate) fn suffix(self) -> &'static str {
        match self {
            Self::Mp4 => ".mp4",
            Self::Webm => ".webm",
        }
    }

    fn muxer(self) -> &'static std::ffi::CStr {
        match self {
            Self::Mp4 => c"mp4",
            Self::Webm => c"webm",
        }
    }

    fn encoder(self) -> &'static std::ffi::CStr {
        match self {
            Self::Mp4 => c"libopenh264",
            Self::Webm => c"libvpx-vp9",
        }
    }

    fn video_codec(self) -> &'static str {
        match self {
            Self::Mp4 => "h264",
            Self::Webm => "vp9",
        }
    }

    fn audio_encoder(self) -> &'static std::ffi::CStr {
        match self {
            Self::Mp4 => c"aac",
            Self::Webm => c"libopus",
        }
    }

    fn audio_codec(self) -> &'static str {
        match self {
            Self::Mp4 => "aac",
            Self::Webm => "opus",
        }
    }

    unsafe fn set_video_options(
        self,
        ff: &Ffmpeg,
        video_ctx: *mut c_void,
        opts: &mut *mut c_void,
        pixels_per_second: i64,
        fps: u32,
        threads: usize,
        profile: EncodeProfile,
    ) -> Result<()> {
        ff.dict_set(opts, "threads", &threads.to_string())?;
        match self {
            Self::Mp4 => {
                // High-clarity offline bitrate (~4.6 Mbps at 720p/30, ~10.4 Mbps at 1080p/30, 41 Mbps at 4K/30)
                // while keeping realtime capture responsive.
                let bitrate = match profile {
                    EncodeProfile::Offline => (pixels_per_second / 6).clamp(240_000, 60_000_000),
                    EncodeProfile::Realtime => (pixels_per_second / 14).clamp(180_000, 8_000_000),
                };
                unsafe { codec_ctx_set_bit_rate(video_ctx, bitrate) };
                // Explicitly tag standard Rec.709 (1-1-1) + MPEG TV range so iOS, Android,
                // WeChat, and WeCom players decode sRGB/BT.709 consistently without dark shifts.
                unsafe {
                    let _ = (ff.av_opt_set_int)(video_ctx, c"color_primaries".as_ptr(), 1, 0);
                    let _ = (ff.av_opt_set_int)(video_ctx, c"color_trc".as_ptr(), 1, 0);
                    let _ = (ff.av_opt_set_int)(video_ctx, c"colorspace".as_ptr(), 1, 0);
                    let _ = (ff.av_opt_set_int)(video_ctx, c"color_range".as_ptr(), 1, 0);
                }
                ff.dict_set(opts, "g", &(i64::from(fps) * 2).to_string())?;
                ff.dict_set(opts, "profile", "main")?;
            }
            Self::Webm => {
                ff.dict_set(opts, "crf", "24")?;
                ff.dict_set(opts, "b", "0")?;
                let (deadline, cpu_used) = match profile {
                    EncodeProfile::Offline => ("good", "4"),
                    EncodeProfile::Realtime => {
                        ff.dict_set(opts, "lag-in-frames", "0")?;
                        ("realtime", "8")
                    }
                };
                ff.dict_set(opts, "deadline", deadline)?;
                ff.dict_set(opts, "cpu-used", cpu_used)?;
                ff.dict_set(opts, "row-mt", "1")?;
            }
        }
        Ok(())
    }
}

/// Output formats supported by the loaded FFmpeg libraries.
pub fn available_video_formats() -> Result<Vec<&'static str>> {
    let ff = Ffmpeg::get()?;
    let mut formats = Vec::new();
    for format in [VideoFormat::Mp4, VideoFormat::Webm] {
        unsafe {
            let has_encoders = !(ff.avcodec_find_encoder_by_name)(format.encoder().as_ptr())
                .is_null()
                && !(ff.avcodec_find_encoder_by_name)(format.audio_encoder().as_ptr()).is_null();
            if !has_encoders {
                continue;
            }
            let mut context = std::ptr::null_mut();
            let result = (ff.avformat_alloc_output_context2)(
                &mut context,
                std::ptr::null(),
                format.muxer().as_ptr(),
                std::ptr::null(),
            );
            if !context.is_null() {
                (ff.avformat_free_context)(context);
            }
            if result >= 0 {
                formats.push(format.suffix().trim_start_matches('.'));
            }
        }
    }
    Ok(formats)
}

fn macroblocks_per_second(width: u32, height: u32, fps: u32) -> u64 {
    (u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16))).saturating_mul(fps.into())
}

fn encoded_pixel_rate(format: VideoFormat, width: u32, height: u32, fps: u32) -> Result<i64> {
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 || fps == 0 {
        bail!("Encoded video dimensions must be positive and even and fps must be positive");
    }
    if width > c_int::MAX as u32 / 4 || height > c_int::MAX as u32 || fps > c_int::MAX as u32 {
        bail!("Encoded video dimensions or frame rate exceed the encoder range");
    }
    // OpenH264 supports H.264 Level 5.2, which allows at most 36,864 macroblocks.
    if format == VideoFormat::Mp4
        && u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16)) > 36_864
    {
        bail!("MP4 dimensions {width}x{height} exceed the H.264 Level 5.2 frame size limit. Reduce the dimensions or export WebM");
    }
    i64::from(width)
        .checked_mul(i64::from(height))
        .and_then(|pixels| pixels.checked_mul(i64::from(fps)))
        .context("Encoded video pixel rate exceeds the encoder range")
}

/// Video encoder for MP4 (H.264/AAC) or WebM (VP9/Opus).
pub struct VideoEncoder {
    fmt_ctx: *mut c_void,
    video_ctx: *mut c_void,
    video_stream: *mut c_void,
    sws_ctx: *mut c_void,
    audio: Option<AudioStreamEncoder>,
    width: u32,
    height: u32,
    fps: u32,
}

/// Compatibility entry point for callers that explicitly encode WebM.
pub type WebmEncoder = VideoEncoder;

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                self.audio.take();
                if !self.sws_ctx.is_null() {
                    (ff.sws_freeContext)(self.sws_ctx);
                }
                if !self.video_ctx.is_null() {
                    (ff.avcodec_free_context)(&mut self.video_ctx);
                }
                if !self.fmt_ctx.is_null() {
                    let pb = *fmt_pb_ptr(self.fmt_ctx);
                    if !pb.is_null() {
                        (ff.avio_close)(pb);
                    }
                    (ff.avformat_free_context)(self.fmt_ctx);
                }
            }
        }
    }
}

impl VideoEncoder {
    pub fn create(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        profile: EncodeProfile,
        audio_channels: Option<i32>,
    ) -> Result<Self> {
        Self::for_format(
            path,
            width,
            height,
            fps,
            profile,
            audio_channels,
            VideoFormat::Webm,
        )
    }

    pub(crate) fn for_format(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        profile: EncodeProfile,
        audio_channels: Option<i32>,
        format: VideoFormat,
    ) -> Result<Self> {
        let pixel_rate = encoded_pixel_rate(format, width, height, fps)?;
        let ff = Ffmpeg::get()?;
        let cpath = Ffmpeg::path_to_cstring(path)?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 8))
            .unwrap_or(4);
        let mut encoder = Self {
            fmt_ctx: std::ptr::null_mut(),
            video_ctx: std::ptr::null_mut(),
            video_stream: std::ptr::null_mut(),
            sws_ctx: std::ptr::null_mut(),
            audio: None,
            width,
            height,
            fps,
        };

        unsafe {
            let codec = (ff.avcodec_find_encoder_by_name)(format.encoder().as_ptr());
            if codec.is_null() {
                bail!(
                    "FFmpeg lacks {}. Install the current StageCut FFmpeg bundle or rebuild it with scripts/build-ffmpeg.sh.",
                    format.encoder().to_string_lossy()
                );
            }
            let r = (ff.avformat_alloc_output_context2)(
                &mut encoder.fmt_ctx,
                std::ptr::null(),
                format.muxer().as_ptr(),
                cpath.as_ptr(),
            );
            ff.check(r, "Allocate video muxer")?;

            let video_ctx = (ff.avcodec_alloc_context3)(codec);
            encoder.video_ctx = video_ctx;
            if video_ctx.is_null() {
                bail!("Allocate video encoder context");
            }
            let frame_time_base = AVRational::new(1, fps as c_int);
            codec_ctx_set_codec_type(video_ctx, AVMEDIA_TYPE_VIDEO);
            codec_ctx_set_dimensions(video_ctx, width as c_int, height as c_int);
            codec_ctx_set_pix_fmt(video_ctx, AV_PIX_FMT_YUV420P);
            codec_ctx_set_time_base(video_ctx, frame_time_base);
            codec_ctx_set_framerate(video_ctx, AVRational::new(fps as c_int, 1));

            let ofmt = fmt_oformat(encoder.fmt_ctx);
            if (oformat_flags(ofmt) & AVFMT_GLOBALHEADER) != 0 {
                let flags = codec_ctx_flags(video_ctx);
                codec_ctx_set_flags(video_ctx, flags | AV_CODEC_FLAG_GLOBAL_HEADER);
            }

            let mut opts = std::ptr::null_mut();
            let open = format
                .set_video_options(ff, video_ctx, &mut opts, pixel_rate, fps, threads, profile)
                .and_then(|()| {
                    ff.check(
                        (ff.avcodec_open2)(video_ctx, codec, &mut opts),
                        "Open video encoder",
                    )
                });
            (ff.av_dict_free)(&mut opts);
            open?;

            let video_stream = (ff.avformat_new_stream)(encoder.fmt_ctx, std::ptr::null());
            if video_stream.is_null() {
                bail!("Create video stream");
            }
            encoder.video_stream = video_stream;
            stream_set_time_base(video_stream, frame_time_base);
            let r = (ff.avcodec_parameters_from_context)(stream_codecpar(video_stream), video_ctx);
            ff.check(r, "Copy video encoder parameters")?;

            if let Some(ch) = audio_channels {
                encoder.audio = Some(AudioStreamEncoder::for_format(
                    ff,
                    encoder.fmt_ctx,
                    1,
                    ch,
                    format,
                )?);
            }

            let r = (ff.avio_open)(fmt_pb_ptr(encoder.fmt_ctx), cpath.as_ptr(), AVIO_FLAG_WRITE);
            ff.check(r, "Open video output file")?;

            let mut mux_opts = std::ptr::null_mut();
            let (key, value) = match format {
                VideoFormat::Mp4 => ("movflags", "+faststart"),
                VideoFormat::Webm => ("avoid_negative_ts", "disabled"),
            };
            let header = ff.dict_set(&mut mux_opts, key, value).and_then(|()| {
                ff.check(
                    (ff.avformat_write_header)(encoder.fmt_ctx, &mut mux_opts),
                    "Write video header",
                )
            });
            (ff.av_dict_free)(&mut mux_opts);
            header?;

            encoder.sws_ctx = create_rgba_to_yuv420p_scaler(ff, width, height, threads as i64)?;
            Ok(encoder)
        }
    }

    pub fn encode_rgba(&mut self, img: &RgbaImage, pts: i64) -> Result<()> {
        if img.width() != self.width || img.height() != self.height {
            bail!("Frame dimensions differ");
        }
        let ff = Ffmpeg::get()?;
        unsafe {
            // Allocate a fresh AVFrame per submission so the encoder's lookahead queue
            // never aliases mutable pixel memory.
            let mut yuv = (ff.av_frame_alloc)();
            if yuv.is_null() {
                bail!("Allocate YUV420P encode frame");
            }
            let _guard = FrameGuard(&mut yuv);

            frame_set_dimensions(yuv, self.width as c_int, self.height as c_int);
            frame_set_format(yuv, AV_PIX_FMT_YUV420P);
            let r = (ff.av_frame_get_buffer)(yuv, 0);
            ff.check(r, "Allocate YUV420P frame buffer")?;

            let src_ptrs: [*const u8; 4] = [
                img.as_raw().as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            ];
            let src_strides: [c_int; 4] = [(self.width * 4) as c_int, 0, 0, 0];
            let dst_ptrs: [*mut u8; 4] = [
                frame_data(yuv, 0),
                frame_data(yuv, 1),
                frame_data(yuv, 2),
                frame_data(yuv, 3),
            ];
            let dst_strides: [c_int; 4] = [
                frame_linesize(yuv, 0),
                frame_linesize(yuv, 1),
                frame_linesize(yuv, 2),
                frame_linesize(yuv, 3),
            ];

            let h = (ff.sws_scale)(
                self.sws_ctx,
                src_ptrs.as_ptr(),
                src_strides.as_ptr(),
                0,
                self.height as c_int,
                dst_ptrs.as_ptr(),
                dst_strides.as_ptr(),
            );
            if h <= 0 {
                bail!("Convert RGBA frame to YUV420P");
            }

            frame_set_pts(yuv, pts);
            let r = (ff.avcodec_send_frame)(self.video_ctx, yuv);
            ff.check(r, "Send frame to video encoder")?;

            self.drain_video_packets(ff)
        }
    }

    pub fn push_audio_samples(&mut self, interleaved_f32: &[f32]) -> Result<()> {
        let ff = Ffmpeg::get()?;
        let audio = self
            .audio
            .as_mut()
            .ok_or_else(|| anyhow!("No live audio track"))?;
        unsafe { audio.push_samples(ff, self.fmt_ctx, interleaved_f32) }
    }

    pub fn push_audio_silence(&mut self, num_samples: usize) -> Result<()> {
        let ff = Ffmpeg::get()?;
        let audio = self
            .audio
            .as_mut()
            .ok_or_else(|| anyhow!("No live audio track"))?;
        unsafe { audio.push_silence(ff, self.fmt_ctx, num_samples) }
    }

    pub fn finish(mut self) -> Result<()> {
        let ff = Ffmpeg::get()?;
        unsafe {
            let r = (ff.avcodec_send_frame)(self.video_ctx, std::ptr::null());
            if r < 0 && r != AVERROR_EOF {
                ff.check(r, "Flush video encoder")?;
            }
            self.drain_video_packets(ff)?;

            if let Some(ref mut audio) = self.audio {
                audio.finish(ff, self.fmt_ctx)?;
            }

            let r = (ff.av_write_trailer)(self.fmt_ctx);
            ff.check(r, "Write video trailer")?;

            let pb = *fmt_pb_ptr(self.fmt_ctx);
            if !pb.is_null() {
                let close = (ff.avio_close)(pb);
                *fmt_pb_ptr(self.fmt_ctx) = std::ptr::null_mut();
                ff.check(close, "Close video output")?;
            }
            Ok(())
        }
    }

    unsafe fn drain_video_packets(&mut self, ff: &Ffmpeg) -> Result<()> {
        let mut pkt = AVPacketBuf::new_zeroed();
        (ff.av_init_packet)(pkt.as_mut_ptr());
        let enc_tb = codec_ctx_time_base(self.video_ctx);
        let st_tb = stream_time_base(self.video_stream);

        loop {
            let r = (ff.avcodec_receive_packet)(self.video_ctx, pkt.as_mut_ptr());
            if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                break;
            }
            ff.check(r, "Receive encoded video packet")?;

            pkt.set_stream_index(0);
            pkt.set_duration(1);
            (ff.av_packet_rescale_ts)(pkt.as_mut_ptr(), enc_tb, st_tb);
            let wr = (ff.av_interleaved_write_frame)(self.fmt_ctx, pkt.as_mut_ptr());
            (ff.av_packet_unref)(pkt.as_mut_ptr());
            ff.check(wr, "Write encoded video packet")?;
        }
        Ok(())
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }
}

unsafe fn create_rgba_to_yuv420p_scaler(
    ff: &Ffmpeg,
    width: u32,
    height: u32,
    threads: i64,
) -> Result<*mut c_void> {
    let ctx = (ff.sws_alloc_context)();
    if ctx.is_null() {
        bail!("Allocate frame scaler");
    }
    let set = |name: &std::ffi::CStr, val: i64| -> Result<()> {
        let r = (ff.av_opt_set_int)(ctx, name.as_ptr(), val, 0);
        ff.check(r, name.to_str().unwrap_or("sws opt"))
    };
    let res = (|| {
        set(c"srcw", i64::from(width))?;
        set(c"srch", i64::from(height))?;
        set(c"dstw", i64::from(width))?;
        set(c"dsth", i64::from(height))?;
        set(c"src_format", i64::from(AV_PIX_FMT_RGBA))?;
        set(c"dst_format", i64::from(AV_PIX_FMT_YUV420P))?;
        set(c"sws_flags", i64::from(SWS_BICUBIC))?;
        set(c"threads", threads)?;
        let r = (ff.sws_init_context)(ctx, std::ptr::null_mut(), std::ptr::null_mut());
        ff.check(r, "Initialize frame scaler")
    })();
    if let Err(e) = res {
        (ff.sws_freeContext)(ctx);
        return Err(e);
    }
    Ok(ctx)
}

pub type VerifiedWebm = VerifiedVideo;

/// Verify a VP9 WebM file by decoding its video and optional audio.
pub fn verify_rendered_webm(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
    expected_fps: u32,
    expected_frames: usize,
    expected_audio_channels: Option<i32>,
) -> Result<VerifiedWebm> {
    verify_video(
        path,
        expected_width,
        expected_height,
        expected_fps,
        expected_frames,
        expected_audio_channels,
        VideoFormat::Webm,
    )
}

pub(crate) fn verify_video(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
    expected_fps: u32,
    expected_frames: usize,
    expected_audio_channels: Option<i32>,
    format: VideoFormat,
) -> Result<VerifiedVideo> {
    verify_timeline(path, expected_width, expected_height, expected_fps,
        VideoTimeline::Constant(expected_frames), expected_audio_channels, format)
}

/// Offline renders are constant-rate. Live capture can miss ticks, so validate
/// every decoded PTS against the submitted timeline instead of compressing gaps.
pub(crate) enum VideoTimeline<'a> {
    Constant(usize),
    Capture(&'a [i64]),
}

pub(crate) fn verify_timeline(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
    expected_fps: u32,
    timeline: VideoTimeline<'_>,
    expected_audio_channels: Option<i32>,
    format: VideoFormat,
) -> Result<VerifiedVideo> {
    let (expected_frames, ticks) = match timeline {
        VideoTimeline::Constant(n) => (n, n),
        VideoTimeline::Capture(pts) => {
            if pts.first() != Some(&0) || pts.windows(2).any(|p| p[1] <= p[0]) {
                bail!("Capture timestamps must increase from zero");
            }
            (pts.len(), pts[pts.len() - 1] as usize + 1)
        }
    };
    let meta = fs::metadata(path).context("Stat rendered video")?;
    let bytes = meta.len();
    // Keep the sharing budget for PR WebM. Local MP4 masters are streamed.
    if bytes == 0 || (format == VideoFormat::Webm && bytes > MAX_RENDER_BYTES) {
        bail!("Video must be nonempty and WebM must not exceed 100 MiB");
    }

    let info = inspect_video(path)?;
    if info.codec != format.video_codec() {
        bail!(
            "Rendered media does not match screenplay: expected {} codec, got {}",
            format.video_codec(),
            info.codec
        );
    }
    if info.pixel_format != "yuv420p" {
        bail!(
            "Rendered media does not match screenplay: expected yuv420p pixel format, got {}",
            info.pixel_format
        );
    }
    if info.width != expected_width || info.height != expected_height {
        bail!(
            "Rendered media does not match screenplay: expected {}x{}, got {}x{}",
            expected_width,
            expected_height,
            info.width,
            info.height
        );
    }

    let expected_audio_streams = if expected_audio_channels.is_some() {
        1
    } else {
        0
    };
    if info.audio_streams != expected_audio_streams {
        bail!(
            "Rendered media does not match screenplay: expected {} audio stream(s), got {}",
            expected_audio_streams,
            info.audio_streams
        );
    }

    // Decode all video frames and verify exact frame count and monotonic timestamps.
    let ff = Ffmpeg::get()?;
    let cpath = Ffmpeg::path_to_cstring(path)?;
    let mut fmt_ctx: *mut c_void = std::ptr::null_mut();

    let (decoded_frames, last_pts_ms) = unsafe {
        let r = (ff.avformat_open_input)(
            &mut fmt_ctx,
            cpath.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
        );
        ff.check(r, "Open rendered video for verification")?;
        let _fmt_guard = InputFormatGuard(&mut fmt_ctx);

        let r = (ff.avformat_find_stream_info)(fmt_ctx, std::ptr::null_mut());
        ff.check(r, "Inspect rendered video for verification")?;

        let v_idx =
            (ff.av_find_best_stream)(fmt_ctx, AVMEDIA_TYPE_VIDEO, -1, -1, std::ptr::null_mut(), 0);
        if v_idx < 0 {
            bail!("Source has no video stream");
        }
        let st = fmt_stream(fmt_ctx, v_idx as usize);
        let st_tb = stream_time_base(st);
        let par = stream_codecpar(st);
        let decoder = (ff.avcodec_find_decoder)(codecpar_codec_id(par));
        if decoder.is_null() {
            bail!("No decoder available for the rendered video");
        }

        let mut codec_ctx = (ff.avcodec_alloc_context3)(decoder);
        let _codec_guard = CodecContextGuard(&mut codec_ctx);
        ff.check(
            (ff.avcodec_parameters_to_context)(codec_ctx, par),
            "Copy verify decoder params",
        )?;
        let mut options = std::ptr::null_mut();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        ff.dict_set(&mut options, "threads", &threads.to_string())?;
        let status = (ff.avcodec_open2)(codec_ctx, decoder, &mut options);
        (ff.av_dict_free)(&mut options);
        ff.check(status, "Open verify decoder")?;

        let mut frame = (ff.av_frame_alloc)();
        let _frame_guard = FrameGuard(&mut frame);
        let mut pkt = AVPacketBuf::new_zeroed();
        (ff.av_init_packet)(pkt.as_mut_ptr());

        let mut count = 0usize;
        let mut last_ms = 0.0f64;
        let frame_step_ms = 1000.0 / expected_fps as f64;

        let mut drain = |ctx: *mut c_void| -> Result<()> {
            loop {
                let rr = (ff.avcodec_receive_frame)(ctx, frame);
                if rr == AVERROR_EAGAIN || rr == AVERROR_EOF {
                    break;
                }
                ff.check(rr, "Verify decode frame")?;
                let raw_ts = frame_best_effort_timestamp(frame);
                let pts = if raw_ts != AV_NOPTS_VALUE {
                    raw_ts
                } else {
                    frame_pts(frame)
                };
                if pts != AV_NOPTS_VALUE && st_tb.den > 0 {
                    let ms = (pts as f64) * st_tb.to_f64() * 1000.0;
                    let (tick, tolerance) = match timeline {
                        VideoTimeline::Constant(_) => (count as i64, frame_step_ms * 1.01 + 1.0),
                        VideoTimeline::Capture(pts) => (
                            *pts.get(count).context("Unexpected extra capture frame")?, 1.1
                        ),
                    };
                    let expected_ms = tick as f64 * frame_step_ms;
                    if (ms - expected_ms).abs() > tolerance {
                        bail!("Rendered frame timestamp mismatch");
                    }
                    last_ms = ms;
                } else if matches!(timeline, VideoTimeline::Capture(_)) {
                    bail!("Missing capture frame timestamp");
                }
                count += 1;
            }
            Ok(())
        };

        loop {
            let rr = (ff.av_read_frame)(fmt_ctx, pkt.as_mut_ptr());
            if rr == AVERROR_EOF {
                break;
            }
            ff.check(rr, "Verify read packet")?;
            if pkt.stream_index() == v_idx {
                let sr = (ff.avcodec_send_packet)(codec_ctx, pkt.as_mut_ptr());
                (ff.av_packet_unref)(pkt.as_mut_ptr());
                ff.check(sr, "Verify send packet")?;
                drain(codec_ctx)?;
            } else {
                (ff.av_packet_unref)(pkt.as_mut_ptr());
            }
        }
        let _ = (ff.avcodec_send_packet)(codec_ctx, std::ptr::null());
        drain(codec_ctx)?;

        (count, last_ms)
    };

    if decoded_frames != expected_frames {
        bail!(
            "Rendered media does not match screenplay: expected {expected_frames} frames, decoded {decoded_frames}"
        );
    }

    let expected_duration_ms = (ticks as f64) * 1000.0 / expected_fps as f64;
    let frame_ms = 1000.0 / expected_fps as f64;
    let actual_duration_ms = if info.duration_ms > 0.0 {
        info.duration_ms
    } else {
        last_pts_ms + frame_ms
    };
    if (actual_duration_ms - expected_duration_ms).abs() > frame_ms * 1.01 + 2.0 {
        bail!(
            "Rendered media does not match screenplay: expected duration ~{expected_duration_ms:.1}ms, got {actual_duration_ms:.1}ms"
        );
    }

    if let Some(ch) = expected_audio_channels {
        let expected_audio_samples = unsafe {
            (ff.av_rescale_q)(
                expected_frames as i64,
                AVRational::new(1, expected_fps as c_int),
                AVRational::new(1, AUDIO_SAMPLE_RATE),
            )
        };
        verify_rendered_audio_for_codec(
            path,
            Some(ch),
            Some(expected_audio_samples),
            format.audio_codec(),
        )?;
    }

    Ok(VerifiedVideo {
        bytes,
        width: info.width,
        height: info.height,
        frames: decoded_frames,
        duration_ms: actual_duration_ms,
        codec: info.codec,
        pixel_format: info.pixel_format,
        audio_streams: info.audio_streams,
    })
}

pub fn validate_webm_output_path(output: &Path) -> Result<()> {
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if ext.as_deref() != Some("webm") {
        bail!("Output path must end in .webm.");
    }
    Ok(())
}

/// Render a compiled screenplay to a verified video without overwriting an
/// existing output file.
pub fn render_screenplay(story: &CompiledStory, output_path: &Path) -> Result<RenderReport> {
    render_screenplay_with_narration(story, output_path, None)
}

pub fn render_screenplay_with_narration(
    story: &CompiledStory,
    output_path: &Path,
    narration: Option<&Path>,
) -> Result<RenderReport> {
    render_screenplay_range(story, output_path, narration, None)
}

/// Render either the full compiled screenplay (`range_ms == None`) or a fast partial time
/// slice `[start_ms, end_ms]` (for rapid iterative polish and `.otiod` dirty-range previews).
pub fn render_screenplay_range(
    story: &CompiledStory,
    output_path: &Path,
    narration: Option<&Path>,
    range_ms: Option<(i64, i64)>,
) -> Result<RenderReport> {
    render_with_encoder(story, output_path, narration, range_ms, None)
}

fn render_video_format(path: &Path) -> Result<VideoFormat> {
    VideoFormat::from_output(path)
        .map_err(|_| anyhow::anyhow!("Output path must end in .mp4, .webm, or .gif."))
}

/// An explicit executable opts into an external FFmpeg NVENC sink.
pub fn render_with_encoder(
    story: &CompiledStory,
    output_path: &Path,
    narration: Option<&Path>,
    range_ms: Option<(i64, i64)>,
    nvenc_ffmpeg: Option<&Path>,
) -> Result<RenderReport> {
    if nvenc_ffmpeg.is_some() && !output_path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
        bail!("NVENC requires an MP4 destination");
    }
    let (start_frame, end_frame, is_slice) = if let Some((s_ms, e_ms)) = range_ms {
        if s_ms < 0 || e_ms <= s_ms {
            bail!("Invalid render range: --start-ms ({s_ms}) must be >= 0 and < --end-ms ({e_ms})");
        }
        let max_start = story.story_frames.saturating_sub(1);
        let sf = (((s_ms as f64) * story.fps as f64 / 1000.0).floor() as usize).min(max_start);
        let ef = (((e_ms as f64) * story.fps as f64 / 1000.0).ceil() as usize)
            .clamp(sf + 1, story.story_frames.max(1));
        (sf, ef, true)
    } else {
        (0, story.story_frames, false)
    };
    let slice_frames = end_frame.saturating_sub(start_frame).max(1);

    if output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
    {
        return render_story_to_gif_range(story, output_path, start_frame, end_frame);
    }

    let format = render_video_format(output_path)?;
    if format == VideoFormat::Mp4 && nvenc_ffmpeg.is_none()
        && macroblocks_per_second(story.output_width, story.output_height, story.fps) > 2_073_600
    {
        bail!("Output exceeds OpenH264 Level 5.2 throughput. Use --nvenc-ffmpeg for compatible hardware, lower fps or export WebM");
    }
    if output_path.exists() {
        bail!("Output file already exists: {}", output_path.display());
    }

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).context("Create output directory")?;

    let tmp = Builder::new()
        .prefix(".stagecut-")
        .suffix(format.suffix())
        .tempfile_in(parent)
        .context("Create temporary render file")?;
    let tmp_path = tmp.path().to_path_buf();

    let full_total_frames = story
        .story_frames
        .checked_add(1)
        .context("Too many output frames")?;
    let full_total_frames_i64 = i64::try_from(full_total_frames).context("Too many output frames")?;
    let total_frames = slice_frames
        .checked_add(1)
        .context("Too many output frames")?;
    let ff = Ffmpeg::get()?;

    // Prepare optional audio upfront so errors fail fast.
    let narration = narration
        .map(|path| Narration::load(path, story.story_duration_ms))
        .transpose()?;
    let subtitle_files = if is_slice {
        Vec::new()
    } else {
        match &narration {
            Some(plan) => plan.stage_subtitles(
                output_path,
                parent,
                (1000.0 / story.fps as f64).round() as i64,
                (story.story_frames as f64 * 1000.0 / story.fps as f64).round() as i64,
            )?,
            None => Vec::new(),
        }
    };

    let audio_samples = |frames: i64| unsafe {
        (ff.av_rescale_q)(
            frames,
            AVRational::new(1, story.fps as c_int),
            AVRational::new(1, AUDIO_SAMPLE_RATE),
        )
    };
    let cover_silence_samples = audio_samples(1);
    let story_audio_samples = audio_samples(full_total_frames_i64)
        .checked_sub(cover_silence_samples)
        .context("Audio duration exceeds the supported range")?
        .max(1);

    // A short slice of a silent story must not allocate full-story PCM (e.g. a one-second
    // preview of a 12-minute image-only story). Detect whether any source can contribute
    // audio and skip all PCM work entirely when none can.
    let scene_has_audio = story.compiled_scenes.iter().any(|sc| {
        matches!(
            &sc.kind,
            CompiledSceneKind::Clip { audio_streams, audio_gain, speed_ramp, speed, .. }
                if *audio_streams > 0 && *audio_gain > 1e-4 && speed_ramp.is_none()
                    && (*speed - 1.0).abs() <= 1e-3
        )
    });
    let source_audio_present = story.compiled_scenes.is_empty()
        && story.audio_source_track.is_some()
        && story.audio_source_range_ms.is_some();
    let narration_has_audio = narration
        .as_ref()
        .is_some_and(|plan| plan.has_audio_cues());
    let soundscape_present = story.sound.as_ref().is_some_and(|s| {
        s.bgm.is_some()
            || s.sfx.is_some_and(|fx| fx.gain > 1e-4 && (fx.clicks || fx.keystrokes || fx.transitions))
    });

    let polish_enabled = story
        .audio_polish
        .as_ref()
        .is_some_and(|cfg| cfg.mode != crate::media::audio_polish::AudioPolishMode::Off);
    let mut prepared_audio = if !scene_has_audio
        && !source_audio_present
        && !narration_has_audio
        && !soundscape_present
        && !polish_enabled
    {
        None
    } else {
        // Bound every PCM allocation to the rendered window. For a full render this is the
        // whole story; for a slice it is only the requested sample range, preserving
        // story-time offsets via `AudioWindow::local`.
        let window = if is_slice {
            let ws = audio_samples(start_frame as i64).max(0);
            let we = audio_samples(end_frame as i64).max(ws + 1);
            AudioWindow::new(ws, we - ws)
        } else {
            AudioWindow::new(0, story_audio_samples)
        }
        .with_audio_bounds(
            story
                .audio_source_range_ms
                .map(|(start, _)| (start.max(0) as f64 * AUDIO_SAMPLE_RATE as f64 / 1000.0).round() as i64)
                .unwrap_or(0),
            story
                .audio_source_range_ms
                .map(|(_, end)| (end.max(0) as f64 * AUDIO_SAMPLE_RATE as f64 / 1000.0).round() as i64)
                .unwrap_or(i64::MAX),
        );

        let base_audio = if !story.compiled_scenes.is_empty() {
            extract_scene_audio(story, window)?
        } else if let (Some(track), Some((start, end))) =
            (story.audio_source_track, story.audio_source_range_ms)
        {
            // Read only the window's source-time slice rather than the entire source.
            let src_start = start + window.start_ms() as i64;
            let src_end = end.min(src_start + (window.len as f64 * 1000.0
                / AUDIO_SAMPLE_RATE as f64).ceil() as i64);
            let (pcm, ch) = extract_filtered_audio_f32(
                &story.source_path,
                track,
                src_start,
                src_end,
                window.len,
            )?;
            if story.audio_crossfades.is_empty() {
                Some((pcm, ch))
            } else {
                let ch = ch.max(1) as usize;
                let frames = (window.len as usize).min(pcm.len() / ch);
                let (mut mixed, len) = pcm_buffer(window.len, 2)?;
                mixed.resize(len, 0.0);
                let mut crossfade_ranges = Vec::new();
                mix_audio_crossfades(story, window, &mut mixed, &mut crossfade_ranges);
                let base_start_s = window.audio_start_s + window.start;
                for f in 0..frames {
                    let sample_s = base_start_s + f as i64;
                    if sample_s < window.audio_start_s || sample_s >= window.audio_end_s {
                        continue;
                    }
                    if in_crossfade(&crossfade_ranges, window.start + f as i64) {
                        continue;
                    }
                    let l = pcm[f * ch];
                    let r = if ch >= 2 { pcm[f * ch + 1] } else { l };
                    mixed[f * 2] = l;
                    mixed[f * 2 + 1] = r;
                }
                Some((mixed, 2))
            }
        } else {
            None
        };

        if let Some(sound) = &story.sound {
            let voice_pcm = match &narration {
                Some(plan) => plan.extract_voice_only_pcm(window)?,
                None => None,
            };
            let src_gain = narration.as_ref().map_or(1.0, |n| n.source_audio_gain());
            Some(sfx::mix_soundscape(
                story,
                Some(sound),
                base_audio,
                voice_pcm.as_deref(),
                window,
                src_gain,
            )?)
        } else {
            match narration {
                Some(plan) => plan.mix_audio(base_audio, window)?,
                None => base_audio,
            }
        }
    };
    if polish_enabled {
        if let Some((pcm, ch)) = prepared_audio.as_mut() {
            let result = match *ch {
                1 => crate::media::audio_polish::polish_mono_pcm(
                    pcm,
                    story.audio_polish.as_ref(),
                ),
                2 => crate::media::audio_polish::polish_mixed_pcm(
                    pcm,
                    story.audio_polish.as_ref(),
                ),
                other => Err(anyhow::anyhow!(
                    "unsupported channel count {other} for audio polish"
                )),
            };
            if let Err(err) = result {
                eprintln!("Warning: audio polish skipped: {err}");
            }
        } else {
            eprintln!("Warning: audio polish skipped because no audio track was prepared");
        }
    }
    let audio_channels = prepared_audio.as_ref().map(|(_, ch)| *ch);
    let compositor = Compositor::new(story);
    let mut graphics = Graphics::new(&story.graphics);

    // 1. Compose cover frame (encoded as frame 0 at PTS 0).
    let cover_story_ms = if is_slice {
        (start_frame as f64) * 1000.0 / story.fps as f64
    } else {
        story.cover.at_ms as f64
    };
    let mut tail_inputs = SceneInputs::default();
    let cover_img = if !story.compiled_scenes.is_empty() {
        let mut ctx = SceneRenderContext::default();
        render_multi_scene_frame(story, &compositor, &mut graphics, &mut ctx, cover_story_ms)?
    } else {
        let cover_source_ms = story.story_to_source_ms(cover_story_ms);
        let mut cover_reader = VideoReader::open(&story.source_path)?;
        let src_frame = cover_reader.frame_at(cover_source_ms)?;
        compose_single_source_frame(
            story,
            &compositor,
            &mut graphics,
            src_frame,
            cover_story_ms,
            None,
            (!story.clip_transitions.is_empty()).then_some(&mut tail_inputs),
        )?
    };

    // 2. Encode cover frame + all story frames sequentially.
    let mut encoder = sink::Sink::open(
        story, &tmp_path, format, nvenc_ffmpeg, prepared_audio, cover_silence_samples as usize,
    )?;
    encoder.encode_rgba(&cover_img, 0)?;
    drop(cover_img);

    if !story.compiled_scenes.is_empty() {
        let mut ctx = SceneRenderContext::default();
        for (out_idx, idx) in (start_frame..end_frame).enumerate() {
            let story_ms = (idx as f64) * 1000.0 / story.fps as f64;
            let composed = render_multi_scene_frame(
                story,
                &compositor,
                &mut graphics,
                &mut ctx,
                story_ms,
            )?;
            encoder.encode_rgba(&composed, (out_idx + 1) as i64)?;
        }
    } else {
        let mut reader = VideoReader::open(&story.source_path)?;
        let mut base = None;
        for (out_idx, idx) in (start_frame..end_frame).enumerate() {
            let story_ms = (idx as f64) * 1000.0 / story.fps as f64;
            let source_ms = story.story_to_source_ms(story_ms);
            if !reader.holds_until(source_ms) {
                base = None;
                reader.advance_to(source_ms)?;
            }
            let next_ms = (idx + 1) as f64 * 1000.0 / story.fps as f64;
            let reuse = base.is_some()
                || (idx + 1 < end_frame
                    && reader.holds_until(story.story_to_source_ms(next_ms)));
            let composed = compose_single_source_frame(
                story,
                &compositor,
                &mut graphics,
                reader.current_image()?,
                story_ms,
                reuse.then_some(&mut base),
                (!story.clip_transitions.is_empty()).then_some(&mut tail_inputs),
            )?;

            encoder.encode_rgba(&composed, (out_idx + 1) as i64)?;
        }
    }

    encoder.finish()?;

    // 3. Verify the rendered video before publishing to the final output path.
    let verified = verify_video(
        &tmp_path,
        story.output_width,
        story.output_height,
        story.fps,
        total_frames,
        audio_channels,
        format,
    )?;

    let published_subtitles = publish_video_with_sidecars(tmp, output_path, subtitle_files)?;
    let out_story_dur = if is_slice {
        (slice_frames as f64) * 1000.0 / story.fps as f64
    } else {
        story.story_duration_ms
    };

    Ok(RenderReport {
        audio_streams: verified.audio_streams,
        bytes: verified.bytes,
        codec: verified.codec,
        cover: story.cover,
        dimensions: [verified.width, verified.height],
        duration_ms: verified.duration_ms,
        fps: story.fps,
        frames: verified.frames,
        output: output_path.to_string_lossy().into_owned(),
        pixel_format: verified.pixel_format,
        source: story.source_path.to_string_lossy().into_owned(),
        source_audio_track: story.audio_source_track,
        story_duration_ms: out_story_dur,
        story_frames: slice_frames,
        subtitles: published_subtitles
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
    })
}

fn render_story_to_gif_range(
    story: &CompiledStory,
    output_path: &Path,
    start_frame: usize,
    end_frame: usize,
) -> Result<RenderReport> {
    let compositor = Compositor::new(story);
    let mut graphics = Graphics::new(&story.graphics);
    let slice_frames = end_frame.saturating_sub(start_frame).max(1);
    let mut frames = Vec::with_capacity(slice_frames);

    if !story.compiled_scenes.is_empty() {
        let mut ctx = SceneRenderContext::default();
        for idx in start_frame..end_frame {
            let story_ms = (idx as f64) * 1000.0 / story.fps as f64;
            frames.push(render_multi_scene_frame(
                story,
                &compositor,
                &mut graphics,
                &mut ctx,
                story_ms,
            )?);
        }
    } else {
        let mut reader = VideoReader::open(&story.source_path)?;
        let mut tail_inputs = SceneInputs::default();
        let mut base = None;
        for idx in start_frame..end_frame {
            let story_ms = (idx as f64) * 1000.0 / story.fps as f64;
            let source_ms = story.story_to_source_ms(story_ms);
            if !reader.holds_until(source_ms) {
                base = None;
                reader.advance_to(source_ms)?;
            }
            let next_ms = (idx + 1) as f64 * 1000.0 / story.fps as f64;
            let reuse = base.is_some()
                || (idx + 1 < end_frame
                    && reader.holds_until(story.story_to_source_ms(next_ms)));
            frames.push(compose_single_source_frame(
                story,
                &compositor,
                &mut graphics,
                reader.current_image()?,
                story_ms,
                reuse.then_some(&mut base),
                (!story.clip_transitions.is_empty()).then_some(&mut tail_inputs),
            )?);
        }
    }

    gif::render_gif_frames(story, frames, output_path)
}

pub(crate) fn publish_capture(
    video: NamedTempFile,
    output: &Path,
    metadata_path: PathBuf,
    metadata: &impl Serialize,
) -> Result<()> {
    let mut sidecar = Builder::new()
        .prefix(".stagecut-")
        .tempfile_in(
            video
                .path()
                .parent()
                .context("Find capture staging directory")?,
        )
        .context("Stage capture metadata")?;
    serde_json::to_writer_pretty(&mut sidecar, metadata).context("Write capture metadata")?;
    sidecar
        .write_all(b"\n")
        .context("Finish capture metadata")?;
    publish_video_with_sidecars(video, output, [(sidecar, metadata_path)])?;
    Ok(())
}

// Publish the video last. If another writer wins either path, keep its output
// and remove only sidecars already published by this invocation.
fn publish_video_with_sidecars(
    video: NamedTempFile,
    output: &Path,
    sidecars: impl IntoIterator<Item = (NamedTempFile, PathBuf)>,
) -> Result<Vec<PathBuf>> {
    let mut published = Vec::new();
    let result = (|| -> Result<()> {
        for (file, path) in sidecars {
            file.persist_noclobber(&path)
                .map_err(|e| anyhow!("Publish sidecar {}: {}", path.display(), e.error))?;
            published.push(path);
        }
        video
            .persist_noclobber(output)
            .map_err(|e| anyhow!("Publish verified output {}: {}", output.display(), e.error))?;
        Ok(())
    })();
    if let Err(error) = result {
        for path in published {
            if let Err(cleanup) = fs::remove_file(&path) {
                return Err(
                    error.context(format!("Could not roll back {}: {cleanup}", path.display()))
                );
            }
        }
        return Err(error);
    }
    Ok(published)
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn encoder_rejects_oversized_inputs_before_ffmpeg() {
        let too_large = encoded_pixel_rate(VideoFormat::Mp4, 5120, 2880, 30).unwrap_err();
        assert!(too_large.to_string().contains("5120x2880"));
        assert!(encoded_pixel_rate(VideoFormat::Mp4, 3840, 2160, 30).is_ok());
        assert!(encoded_pixel_rate(VideoFormat::Webm, 5120, 2880, 30).is_ok());
        assert!(encoded_pixel_rate(VideoFormat::Webm, 536_870_910, 2_147_483_646, 30).is_err());
    }

    #[test]
    fn capture_sidecars_do_not_leave_partial_outputs_on_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("capture.mp4");
        let meta = dir.path().join("capture.json");
        fs::write(&meta, "keep metadata").unwrap();
        let video = NamedTempFile::new_in(dir.path()).unwrap();
        assert!(publish_capture(video, &output, meta.clone(), &42).is_err());
        assert!(!output.exists());
        assert_eq!(fs::read_to_string(&meta).unwrap(), "keep metadata");

        fs::remove_file(&meta).unwrap();
        fs::write(&output, "keep video").unwrap();
        let video = NamedTempFile::new_in(dir.path()).unwrap();
        assert!(publish_capture(video, &output, meta.clone(), &42).is_err());
        assert!(!meta.exists());
        assert_eq!(fs::read_to_string(&output).unwrap(), "keep video");
    }

    #[test]
    fn output_format_errors_distinguish_render_from_capture() {
        assert_eq!(
            VideoFormat::from_output(Path::new("out.avi"))
                .unwrap_err()
                .to_string(),
            "Output path must end in .mp4 or .webm."
        );
        assert_eq!(
            VideoFormat::from_output(Path::new("out.gif"))
                .unwrap_err()
                .to_string(),
            "Output path must end in .mp4 or .webm."
        );
        assert_eq!(
            render_video_format(Path::new("out.avi"))
                .unwrap_err()
                .to_string(),
            "Output path must end in .mp4, .webm, or .gif."
        );
    }
}

/// Render a single composed PNG frame at `at_ms` (`stagecut frame`).
pub fn render_single_frame(story: &CompiledStory, at_ms: i64, output_path: &Path) -> Result<()> {
    validate_png_output_path(output_path)?;
    let img = compose_frame_at_ms(story, at_ms)?;
    save_png_no_overwrite(&img, output_path)
}

/// Compose a single output frame at `at_ms` in memory (used by `frame` and `review-sheet`).
pub fn compose_frame_at_ms(story: &CompiledStory, at_ms: i64) -> Result<RgbaImage> {
    PreviewSession::new(story).frame(at_ms as f64)
}

/// Shared bounded decode state for a sequence of review frames. Backward
/// seeks reopen only the affected video. Never retain a sheet of full canvases.
pub struct PreviewSession<'a> {
    story: &'a CompiledStory,
    compositor: Compositor,
    graphics: Graphics<'a>,
    context: SceneRenderContext,
    tail_inputs: SceneInputs,
}

impl<'a> PreviewSession<'a> {
    pub fn new(story: &'a CompiledStory) -> Self {
        Self {
            story,
            compositor: Compositor::new(story),
            graphics: Graphics::new(&story.graphics),
            context: SceneRenderContext::default(),
            tail_inputs: SceneInputs::default(),
        }
    }

    pub fn frame(&mut self, ms: f64) -> Result<RgbaImage> {
        let story = self.story;
        if !(0.0..=story.story_duration_ms).contains(&ms) {
            bail!("Frame timestamp is outside story");
        }
        if !story.compiled_scenes.is_empty() {
            return render_multi_scene_frame(
                story, &self.compositor, &mut self.graphics, &mut self.context, ms,
            );
        }
        let source = self
            .context
            .inputs
            .video_frame_at(&story.source_path, story.story_to_source_ms(ms))?;
        compose_single_source_frame(
            story,
            &self.compositor,
            &mut self.graphics,
            source,
            ms,
            None,
            (!story.clip_transitions.is_empty()).then_some(&mut self.tail_inputs),
        )
    }
}

#[derive(Default)]
struct SceneRenderContext {
    // The outgoing sample is frozen for the entire incoming transition.
    outgoing: Option<(usize, RgbaImage, Option<crate::backdrop::BackdropFrame>)>,
    prepared_backdrops: std::collections::HashMap<(u32, u32, u32, u32), Option<RgbaImage>>,
    inputs: SceneInputs,
}

#[derive(Default)]
struct SceneInputs {
    readers: VecDeque<(PathBuf, f64, VideoReader)>,
    images: VecDeque<(PathBuf, RgbaImage)>,
}

impl SceneRenderContext {
    #[allow(clippy::too_many_arguments)]
    fn frame_in_backdrop(
        prepared: &mut std::collections::HashMap<(u32, u32, u32, u32), Option<RgbaImage>>,
        bg: &crate::backdrop::CompiledBackdrop,
        src: &RgbaImage,
        w: u32,
        h: u32,
        fit_mode: FitMode,
        ken_burns: Option<&KenBurnsSpec>,
        progress: f64,
        capture_backdrop: bool,
    ) -> (RgbaImage, Option<crate::backdrop::BackdropFrame>) {
        let avail_w = w.saturating_sub(2 * bg.padding).max(2);
        let avail_h = h
            .saturating_sub(2 * bg.padding + bg.chrome_header_height())
            .max(2);
        let fitted_inner = crate::scaling::fitted_region(
            crate::scaling::Crop {
                x: 0,
                y: 0,
                width: src.width().max(1),
                height: src.height().max(1),
            },
            avail_w,
            avail_h,
        );
        let region = crate::scaling::Crop {
            x: fitted_inner.x + bg.padding,
            y: fitted_inner.y + bg.padding + bg.chrome_header_height(),
            width: fitted_inner.width.max(2),
            height: fitted_inner.height.max(2),
        };
        let content = reframe_to_canvas(src, region.width, region.height, fit_mode, ken_burns, progress);
        let key = (region.x, region.y, region.width, region.height);
        let cached = prepared
            .entry(key)
            .or_insert_with(|| bg.prepare(region));
        bg.composite_with_backdrop(cached.as_ref(), region, content, capture_backdrop)
    }
}

impl SceneInputs {
    // Most edits use one active source, two for a compare. Keep the most
    // recent inputs hot without retaining every 4K title and decoder.
    fn video_frame_at(&mut self, path: &Path, source_ms: f64) -> Result<&RgbaImage> {
        // A comparison can sample two positions from one path repeatedly.
        // Preserve the later decoder when seeking backwards on the other side.
        let hit = self.readers.iter().enumerate()
            .filter(|(_, (key, last, _))| key == path && *last <= source_ms)
            .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
            .map(|(index, _)| index);
        let mut entry = match hit.and_then(|i| self.readers.remove(i)) {
            Some(entry) => entry,
            None => (path.to_owned(), 0.0, VideoReader::open(path)?),
        };
        entry.1 = source_ms;
        self.readers.push_front(entry);
        self.readers.truncate(3);
        self.readers[0].2.frame_at(source_ms)
    }

    fn load_image(&mut self, path: &Path) -> Result<&RgbaImage> {
        let hit = self.images.iter().position(|(key, _)| key == path);
        let entry = match hit.and_then(|i| self.images.remove(i)) {
            Some(entry) => entry,
            None => {
                let img = image::open(path)
                    .with_context(|| format!("Decode image {}", path.display()))?
                    .into_rgba8();
                (path.to_owned(), img)
            }
        };
        self.images.push_front(entry);
        self.images.truncate(2);
        Ok(&self.images[0].1)
    }
}

fn map_scene_source_ms(
    start_ms: i64,
    end_ms: i64,
    speed: f64,
    speed_ramp: Option<SpeedRamp>,
    local_ms: f64,
    scene_dur_ms: f64,
) -> f64 {
    let frac = (local_ms / scene_dur_ms.max(1.0)).clamp(0.0, 1.0);
    if let Some(sr) = speed_ramp {
        // Approximate smooth speed integral across [0, frac]
        let s = if frac < 0.5 {
            let u = frac * 2.0;
            u * (sr.start_speed + (sr.mid_speed - sr.start_speed) * u * 0.5)
                / (sr.start_speed + 2.0 * sr.mid_speed + sr.end_speed)
                * 2.0
        } else {
            let first = (sr.start_speed + sr.mid_speed)
                / (sr.start_speed + 2.0 * sr.mid_speed + sr.end_speed);
            let u = (frac - 0.5) * 2.0;
            first
                + u * (sr.mid_speed + (sr.end_speed - sr.mid_speed) * u * 0.5)
                    / (sr.start_speed + 2.0 * sr.mid_speed + sr.end_speed)
                    * 2.0
        };
        (start_ms as f64 + (end_ms - start_ms) as f64 * s.clamp(0.0, 1.0)).min(end_ms as f64)
    } else {
        (start_ms as f64 + local_ms * speed).min(end_ms as f64)
    }
}

fn render_single_scene_canvas(
    story: &CompiledStory,
    compositor: &Compositor,
    ctx: &mut SceneRenderContext,
    scene: &CompiledScene,
    local_ms: f64,
) -> Result<(RgbaImage, Option<crate::backdrop::BackdropFrame>)> {
    let w = story.output_width;
    let h = story.output_height;
    let scene_dur = (scene.story_end_ms - scene.story_start_ms).max(1.0);
    let progress = (local_ms / scene_dur).clamp(0.0, 1.0);
    let story_ms = scene.story_start_ms + local_ms;
    let capture_backdrop = crate::compositor::story_has_opaque_masks(story);

    match &scene.kind {
        CompiledSceneKind::Clip {
            source_path,
            source_start_ms,
            source_end_ms,
            crop,
            camera,
            speed,
            speed_ramp,
            fit_mode,
            ken_burns,
            color,
            stylize,
            vibe,
            ..
        } => {
            let src_ms = map_scene_source_ms(
                *source_start_ms,
                *source_end_ms,
                *speed,
                *speed_ramp,
                local_ms,
                scene_dur,
            );
            let src = ctx.inputs.video_frame_at(source_path, src_ms)?;
            let patch = crop.map(|r| image::imageops::crop_imm(src, r.x, r.y, r.width, r.height).to_image());
            let src = patch.as_ref().unwrap_or(src);
            // Reuse the same camera easing as single recordings. Feed the evaluated
            // pose into the existing fit pass to avoid resampling the source twice.
            let pose = (!camera.is_empty()).then(|| {
                let state = crate::motion::evaluate_camera(camera, local_ms, story.reduced_motion);
                KenBurnsSpec::Custom {
                    start_center: state.center_norm, end_center: state.center_norm,
                    start_zoom: state.zoom, end_zoom: state.zoom,
                }
            });
            let motion = pose.as_ref().or(ken_burns.as_ref());
            let (mut canvas, mut backdrop_frame) = if let Some(bg) = story.backdrop.as_ref() {
                SceneRenderContext::frame_in_backdrop(
                    &mut ctx.prepared_backdrops,
                    bg,
                    src,
                    w,
                    h,
                    *fit_mode,
                    motion,
                    progress,
                    capture_backdrop,
                )
            } else {
                (reframe_to_canvas(src, w, h, *fit_mode, motion, progress), None)
            };
            if let Some(grade) = color.as_ref().or(story.color.as_ref()) {
                let seed = ((scene.story_start_ms + local_ms) * story.fps as f64 / 1000.0).round() as u64;
                crate::effects::color::apply_color_grade(&mut canvas, grade, seed);
                if let Some(bf) = &mut backdrop_frame {
                    crate::effects::color::apply_color_grade(&mut bf.pure_backdrop, grade, seed);
                }
            }
            if let Some(st) = stylize.as_ref().or(story.stylize.as_ref()) {
                crate::effects::stylize::apply_stylize(&mut canvas, st);
                if let Some(bf) = &mut backdrop_frame {
                    crate::effects::stylize::apply_stylize(&mut bf.pure_backdrop, st);
                }
            }
            if let Some(vb) = vibe {
                if vb.float_3d > 0.005 || vb.beat_pulse > 0.005 {
                    backdrop_frame = None;
                }
                canvas = crate::vibe::apply_vibe_motion(
                    canvas,
                    vb,
                    local_ms,
                    scene_dur,
                    story_ms,
                    story.accent_rgb,
                    &compositor.fonts,
                );
            }
            Ok((canvas, backdrop_frame))
        }
        CompiledSceneKind::Image {
            path,
            fit_mode,
            ken_burns,
            color,
            stylize,
            vibe,
        } => {
            let src = ctx.inputs.load_image(path)?;
            let (mut canvas, mut backdrop_frame) = if let Some(bg) = story.backdrop.as_ref() {
                SceneRenderContext::frame_in_backdrop(
                    &mut ctx.prepared_backdrops,
                    bg,
                    src,
                    w,
                    h,
                    *fit_mode,
                    ken_burns.as_ref(),
                    progress,
                    capture_backdrop,
                )
            } else {
                (reframe_to_canvas(src, w, h, *fit_mode, ken_burns.as_ref(), progress), None)
            };
            if let Some(grade) = color.as_ref().or(story.color.as_ref()) {
                let seed = ((scene.story_start_ms + local_ms) * story.fps as f64 / 1000.0).round() as u64;
                crate::effects::color::apply_color_grade(&mut canvas, grade, seed);
                if let Some(bf) = &mut backdrop_frame {
                    crate::effects::color::apply_color_grade(&mut bf.pure_backdrop, grade, seed);
                }
            }
            if let Some(st) = stylize.as_ref().or(story.stylize.as_ref()) {
                crate::effects::stylize::apply_stylize(&mut canvas, st);
                if let Some(bf) = &mut backdrop_frame {
                    crate::effects::stylize::apply_stylize(&mut bf.pure_backdrop, st);
                }
            }
            if let Some(vb) = vibe {
                if vb.float_3d > 0.005 || vb.beat_pulse > 0.005 {
                    backdrop_frame = None;
                }
                canvas = crate::vibe::apply_vibe_motion(
                    canvas,
                    vb,
                    local_ms,
                    scene_dur,
                    story_ms,
                    story.accent_rgb,
                    &compositor.fonts,
                );
            }
            Ok((canvas, backdrop_frame))
        }
        CompiledSceneKind::Card { card } => {
            let card_preset = story
                .backdrop
                .as_ref()
                .and_then(|bg| bg.desktop_preset())
                .unwrap_or(DesktopPreset::Dusk);
            Ok((
                crate::cards::render_card_scene(
                    card,
                    w,
                    h,
                    local_ms,
                    scene_dur,
                    story.accent_rgb,
                    card_preset,
                    &story.root,
                    &compositor.fonts,
                ),
                None,
            ))
        }
        CompiledSceneKind::Terminal { renderer } => Ok((renderer.render_at(local_ms, w, h), None)),
        CompiledSceneKind::Diagram { diagram, vibe } => {
            let mut canvas = crate::diagrams::render_diagram_scene(
                diagram,
                w,
                h,
                local_ms,
                scene_dur,
                story.accent_rgb,
                &compositor.fonts,
            );
            if let Some(vb) = vibe {
                canvas = crate::vibe::apply_vibe_motion(
                    canvas,
                    vb,
                    local_ms,
                    scene_dur,
                    story_ms,
                    story.accent_rgb,
                    &compositor.fonts,
                );
            }
            Ok((canvas, None))
        }
        CompiledSceneKind::Compare {
            before,
            after,
            mode,
            sweep_ms,
        } => {
            // Fit once at the actual pane size. A portrait tree crop can use
            // the full height of a landscape split without double letterboxing.
            let w = if *mode == crate::screenplay::CompareMode::SideBySide { w / 2 } else { w };
            let render_side = |side: &CompiledCompareSide, ctx: &mut SceneRenderContext| -> Result<(RgbaImage, String)> {
                match side {
                    CompiledCompareSide::Image { path, label } => {
                        let img = ctx.inputs.load_image(path)?;
                        Ok((reframe_to_canvas(img, w, h, FitMode::Contain, None, 0.0), label.clone()))
                    }
                    CompiledCompareSide::Source {
                        source_path,
                        at_ms,
                        play,
                        crop,
                        fit_mode,
                        label,
                        backdrop,
                        color,
                    } => {
                        let elapsed = if *play { local_ms.min((scene_dur - 0.01).max(0.0)) } else { 0.0 };
                        let raw = ctx.inputs.video_frame_at(source_path, *at_ms as f64 + elapsed)?;
                        let patch = crop.map(|r| image::imageops::crop_imm(raw, r.x, r.y, r.width, r.height).to_image());
                        let raw = patch.as_ref().unwrap_or(raw);
                        let mut framed = if let Some(bg) = backdrop {
                            let region = crate::scaling::fitted_region(
                                crate::scaling::Crop { x: 0, y: 0, width: raw.width(), height: raw.height() },
                                w.saturating_sub(2 * bg.padding).max(2),
                                h.saturating_sub(2 * bg.padding + bg.chrome_header_height()).max(2),
                            );
                            let region = crate::scaling::Crop {
                                x: region.x + bg.padding,
                                y: region.y + bg.padding + bg.chrome_header_height(),
                                width: region.width,
                                height: region.height,
                            };
                            let fitted = reframe_to_canvas(raw, region.width, region.height, *fit_mode, None, 0.0);
                            let prepared = bg.prepare(region);
                            bg.composite(prepared.as_ref(), region, fitted)
                        } else {
                            reframe_to_canvas(raw, w, h, *fit_mode, None, 0.0)
                        };
                        if let Some(grade) = color {
                            crate::effects::color::apply_color_grade(&mut framed, grade, 1);
                        }
                        Ok((framed, label.clone()))
                    }
                }
            };
            let (b_img, b_lbl) = render_side(before, ctx)?;
            let (a_img, a_lbl) = render_side(after, ctx)?;
            let sweep_dur = sweep_ms.map(|s| s.max(100) as f64).unwrap_or(scene_dur);
            let p = ((local_ms % sweep_dur) / sweep_dur).clamp(0.0, 1.0);
            Ok((
                compose_compare(
                    &b_img,
                    &a_img,
                    *mode,
                    p,
                    &b_lbl,
                    &a_lbl,
                    story.accent_rgb,
                    &compositor.fonts,
                ),
                None,
            ))
        }
    }
}

fn blend_backdrop_frames(
    from: Option<&crate::backdrop::BackdropFrame>,
    to: Option<&crate::backdrop::BackdropFrame>,
    kind: crate::screenplay::TransitionKind,
    t: f64,
    opts: crate::transitions::TransitionOptions,
) -> Option<crate::backdrop::BackdropFrame> {
    use crate::screenplay::TransitionKind;
    let t_clamped = t.clamp(0.0, 1.0);
    match (from, to) {
        (Some(a), Some(b)) => {
            let win_region = if a.win_region == b.win_region || t_clamped < 0.5 {
                a.win_region
            } else {
                b.win_region
            };
            let pure_backdrop = blend_transition_with_options(
                &a.pure_backdrop,
                &b.pure_backdrop,
                kind,
                t_clamped,
                opts,
            );
            Some(crate::backdrop::BackdropFrame {
                win_region,
                pure_backdrop,
                backdrop_weight: 1.0,
            })
        }
        (Some(a), None) => match kind {
            TransitionKind::Crossfade => {
                let ea = crate::motion::smootherstep(t_clamped) as f32;
                let w = (1.0 - ea) * a.backdrop_weight;
                (w > 1e-4).then(|| crate::backdrop::BackdropFrame {
                    win_region: a.win_region,
                    pure_backdrop: a.pure_backdrop.clone(),
                    backdrop_weight: w,
                })
            }
            TransitionKind::DipToBlack if t_clamped < 0.5 => Some(crate::backdrop::BackdropFrame {
                win_region: a.win_region,
                pure_backdrop: blend_transition_with_options(
                    &a.pure_backdrop,
                    &a.pure_backdrop,
                    kind,
                    t_clamped,
                    opts,
                ),
                backdrop_weight: a.backdrop_weight,
            }),
            TransitionKind::DipToWhite if crate::motion::smootherstep(t_clamped) < 0.5 => {
                Some(crate::backdrop::BackdropFrame {
                    win_region: a.win_region,
                    pure_backdrop: blend_transition_with_options(
                        &a.pure_backdrop,
                        &a.pure_backdrop,
                        kind,
                        t_clamped,
                        opts,
                    ),
                    backdrop_weight: a.backdrop_weight,
                })
            }
            _ => (t_clamped < 0.5).then(|| a.clone()),
        },
        (None, Some(b)) => match kind {
            TransitionKind::Crossfade => {
                let ea = crate::motion::smootherstep(t_clamped) as f32;
                let w = ea * b.backdrop_weight;
                (w > 1e-4).then(|| crate::backdrop::BackdropFrame {
                    win_region: b.win_region,
                    pure_backdrop: b.pure_backdrop.clone(),
                    backdrop_weight: w,
                })
            }
            TransitionKind::DipToBlack if t_clamped >= 0.5 => {
                Some(crate::backdrop::BackdropFrame {
                    win_region: b.win_region,
                    pure_backdrop: blend_transition_with_options(
                        &b.pure_backdrop,
                        &b.pure_backdrop,
                        kind,
                        t_clamped,
                        opts,
                    ),
                    backdrop_weight: b.backdrop_weight,
                })
            }
            TransitionKind::DipToWhite if crate::motion::smootherstep(t_clamped) >= 0.5 => {
                Some(crate::backdrop::BackdropFrame {
                    win_region: b.win_region,
                    pure_backdrop: blend_transition_with_options(
                        &b.pure_backdrop,
                        &b.pure_backdrop,
                        kind,
                        t_clamped,
                        opts,
                    ),
                    backdrop_weight: b.backdrop_weight,
                })
            }
            _ => (t_clamped >= 0.5).then(|| b.clone()),
        },
        (None, None) => None,
    }
}

fn render_multi_scene_frame(
    story: &CompiledStory,
    compositor: &Compositor,
    graphics: &mut Graphics<'_>,
    ctx: &mut SceneRenderContext,
    story_ms: f64,
) -> Result<RgbaImage> {
    let t = story_ms.clamp(0.0, story.story_duration_ms);
    let idx = story
        .compiled_scenes
        .partition_point(|s| s.story_end_ms <= t)
        .min(story.compiled_scenes.len() - 1);
    if ctx.outgoing.as_ref().is_some_and(|(i, _, _)| *i != idx) {
        ctx.outgoing = None;
    }
    let scene = &story.compiled_scenes[idx];
    let local_ms = (t - scene.story_start_ms).max(0.0);
    let (mut canvas, mut backdrop_frame) =
        render_single_scene_canvas(story, compositor, ctx, scene, local_ms)?;

    if idx > 0 {
        if let Some(tr) = scene.transition_in {
            let tr_dur = (tr.duration_ms as f64).min(scene.story_end_ms - scene.story_start_ms);
            if local_ms < tr_dur && tr_dur > 1.0 {
                let prev = &story.compiled_scenes[idx - 1];
                let prev_local = (prev.story_end_ms - prev.story_start_ms - 1.0).max(0.0);
                if ctx.outgoing.is_none() {
                    let (frame, prev_bf) =
                        render_single_scene_canvas(story, compositor, ctx, prev, prev_local)?;
                    ctx.outgoing = Some((idx, frame, prev_bf));
                }
                if let Some((_, frame, prev_bf)) = &ctx.outgoing {
                    let opts = crate::transitions::TransitionOptions {
                        softness: tr.softness,
                        motion_blur: tr.motion_blur,
                        cubic_zoom_easing: tr.cubic_zoom_easing,
                    };
                    let progress = local_ms / tr_dur;
                    canvas = blend_transition_with_options(frame, &canvas, tr.kind, progress, opts);
                    backdrop_frame = blend_backdrop_frames(
                        prev_bf.as_ref(),
                        backdrop_frame.as_ref(),
                        tr.kind,
                        progress,
                        opts,
                    );
                }
            } else {
                ctx.outgoing = None;
            }
        }
    }

    compositor.compose_scene_hud(canvas, backdrop_frame, story, t, graphics)
}

fn compose_single_source_frame(
    story: &CompiledStory,
    compositor: &Compositor,
    graphics: &mut Graphics<'_>,
    source_frame: &RgbaImage,
    story_ms: f64,
    cache: Option<&mut Option<crate::compositor::CachedBase>>,
    tail_inputs: Option<&mut SceneInputs>,
) -> Result<RgbaImage> {
    let (mut composed, view, mut backdrop_frame) = compositor.compose_with_graphics_unfaded(
        story,
        source_frame,
        story_ms,
        graphics,
        cache,
    )?;
    if let Some(inputs) = tail_inputs {
        let (blended, transitioned, blended_backdrop) = apply_clip_transition_if_active(
            story,
            compositor,
            graphics,
            inputs,
            story_ms,
            composed,
            backdrop_frame,
        )?;
        composed = blended;
        backdrop_frame = blended_backdrop;
        if transitioned {
            crate::compositor::seal_opaque_masks(
                &mut composed,
                view,
                backdrop_frame.as_ref(),
                story,
                story_ms,
            );
        }
    }
    crate::compositor::apply_story_fades(&mut composed, story, story_ms);
    Ok(composed)
}

fn apply_clip_transition_if_active(
    story: &CompiledStory,
    compositor: &Compositor,
    graphics: &mut Graphics<'_>,
    tail_inputs: &mut SceneInputs,
    story_ms: f64,
    current_frame: RgbaImage,
    current_backdrop: Option<crate::backdrop::BackdropFrame>,
) -> Result<(RgbaImage, bool, Option<crate::backdrop::BackdropFrame>)> {
    for tr in &story.clip_transitions {
        if let (Some(prev_clip), Some(next_clip)) = (
            story.clips.get(tr.after_clip),
            story.clips.get(tr.after_clip + 1),
        ) {
            let cut_ms = prev_clip.story_end_ms;
            let dur = tr.duration_ms as f64;
            if dur <= 0.0 {
                continue;
            }
            let start = cut_ms - dur * 0.5;
            let end = cut_ms + dur * 0.5;
            if story_ms >= start && story_ms < end {
                let t = ((story_ms - start) / dur).clamp(0.0, 1.0);
                let opts = crate::transitions::TransitionOptions {
                    softness: tr.softness,
                    motion_blur: tr.motion_blur,
                    cubic_zoom_easing: tr.cubic_zoom_easing,
                };
                if story_ms < cut_ms {
                    // Blend current outgoing clip toward incoming clip head
                    let in_src = next_clip.source_start_ms as f64;
                    let in_raw = tail_inputs.video_frame_at(&story.source_path, in_src)?;
                    let (in_frame, _, in_backdrop) = compositor.compose_with_graphics_unfaded(
                        story,
                        in_raw,
                        next_clip.story_start_ms,
                        graphics,
                        None,
                    )?;
                    let blended_bf = blend_backdrop_frames(
                        current_backdrop.as_ref(),
                        in_backdrop.as_ref(),
                        tr.kind,
                        t,
                        opts,
                    );
                    return Ok((
                        blend_transition_with_options(&current_frame, &in_frame, tr.kind, t, opts),
                        true,
                        blended_bf,
                    ));
                } else {
                    let out_src = (prev_clip.source_end_ms - 1).max(prev_clip.source_start_ms) as f64;
                    let out_raw = tail_inputs.video_frame_at(&story.source_path, out_src)?;
                    let (out_frame, _, out_backdrop) = compositor.compose_with_graphics_unfaded(
                        story,
                        out_raw,
                        (cut_ms - 1.0).max(0.0),
                        graphics,
                        None,
                    )?;
                    let blended_bf = blend_backdrop_frames(
                        out_backdrop.as_ref(),
                        current_backdrop.as_ref(),
                        tr.kind,
                        t,
                        opts,
                    );
                    return Ok((
                        blend_transition_with_options(&out_frame, &current_frame, tr.kind, t, opts),
                        true,
                        blended_bf,
                    ));
                }
            }
        }
    }
    Ok((current_frame, false, current_backdrop))
}

/// Mix a decoded overlapping audio pair with equal-power `cos`/`sin` gains.
/// `out` and `inc` are stereo 48 kHz interleaved PCM of equal frame count.
fn mix_overlapping_pcm(
    mixed: &mut [f32],
    start_sample: i64,
    window_start: i64,
    out: &[f32],
    inc: &[f32],
) {
    let frames = (out.len() / 2).min(inc.len() / 2);
    let skip = (window_start - start_sample).max(0) as usize;
    let local = (start_sample - window_start).max(0) as usize;
    for f in skip..frames {
        let dst = local + (f - skip);
        if dst * 2 + 1 >= mixed.len() {
            break;
        }
        let p = f as f32 / frames.max(1) as f32;
        let theta = p * std::f32::consts::FRAC_PI_2;
        let g_out = theta.cos();
        let g_in = theta.sin();
        for c in 0..2 {
            mixed[dst * 2 + c] += out[f * 2 + c] * g_out + inc[f * 2 + c] * g_in;
        }
    }
}

/// Add overlapping equal-power audio crossfades for `clip_transitions[].audio_crossfade_ms`
/// into `mixed`, while suppressing the same windows in the non-overlapping per-scene loop.
fn mix_audio_crossfades(
    story: &CompiledStory,
    window: AudioWindow,
    mixed: &mut [f32],
    crossfade_ranges: &mut Vec<(i64, i64)>,
) {
    let sample_per_ms = AUDIO_SAMPLE_RATE as f64 / 1000.0;
    for cf in &story.audio_crossfades {
        if cf.duration_ms < 1.0 {
            continue;
        }
        let center = (cf.center_ms * sample_per_ms).round() as i64;
        let half = (cf.duration_ms * 0.5 * sample_per_ms).round() as i64;
        let start = center - half;
        let end = center + half;
        let suppress_start = start.max(0);
        if end <= window.start || suppress_start >= window.end() {
            continue;
        }
        let Some((out, inc)) = cf.overlapping_pcm(sample_per_ms, &window) else {
            continue;
        };
        crossfade_ranges.push((suppress_start, end));
        mix_overlapping_pcm(mixed, start, window.start, &out, &inc);
    }
}

/// True when `sample` lies inside any overlapping crossfade window.
fn in_crossfade(crossfade_ranges: &[(i64, i64)], sample: i64) -> bool {
    crossfade_ranges
        .iter()
        .any(|&(start, end)| sample >= start && sample < end)
}

fn extract_scene_audio(story: &CompiledStory, window: AudioWindow) -> Result<Option<(Vec<f32>, i32)>> {
    let mut has_any = false;
    let (mut mixed, len) = pcm_buffer(window.len, 2)?;
    mixed.resize(len, 0.0);
    let sample_per_ms = AUDIO_SAMPLE_RATE as f64 / 1000.0;
    let mut crossfade_ranges = Vec::new();
    mix_audio_crossfades(story, window, &mut mixed, &mut crossfade_ranges);

    for sc in &story.compiled_scenes {
        if let CompiledSceneKind::Clip {
            source_path,
            source_start_ms,
            source_end_ms,
            speed,
            speed_ramp,
            audio_gain,
            audio_streams,
            ..
        } = &sc.kind
        {
            if *audio_streams == 0
                || *audio_gain <= 1e-4
                || speed_ramp.is_some()
                || (*speed - 1.0).abs() > 1e-3
            {
                continue;
            }
            // Intersect the scene's story interval with the rendered window so a short
            // slice never decodes the full story's audio or indexes past the small buffer.
            let scene_start = (sc.story_start_ms as f64 * sample_per_ms).round().max(0.0) as i64;
            let scene_end = (sc.story_end_ms as f64 * sample_per_ms).round() as i64;
            let start_sample = scene_start.max(window.start);
            let end_sample = scene_end.min(window.end());
            let count = end_sample - start_sample;
            if count <= 0 {
                continue;
            }
            let skip_ms = ((start_sample - scene_start) as f64 / sample_per_ms).round() as i64;
            let read_start = *source_start_ms + skip_ms;
            let read_end =
                (*source_end_ms).min(read_start + (count as f64 / sample_per_ms).ceil() as i64);
            if let Ok((pcm, ch)) =
                extract_filtered_audio_f32(source_path, 0, read_start, read_end, count)
            {
                let ch = ch.max(1) as usize;
                let frames = (count as usize).min(pcm.len() / ch);
                let local = window.local(start_sample).max(0) as usize;
                let mut wrote = false;
                for f in 0..frames {
                    let sample = start_sample + f as i64;
                    if in_crossfade(&crossfade_ranges, sample) {
                        continue;
                    }
                    let dst_f = local + f;
                    if dst_f * 2 + 1 >= mixed.len() {
                        break;
                    }
                    let l = pcm[f * ch] * *audio_gain;
                    let r = if ch >= 2 {
                        pcm[f * ch + 1] * *audio_gain
                    } else {
                        l
                    };
                    mixed[dst_f * 2] += l;
                    mixed[dst_f * 2 + 1] += r;
                    wrote = true;
                }
                has_any |= wrote;
            }
        }
    }

    if has_any || !crossfade_ranges.is_empty() {
        Ok(Some((mixed, 2)))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod crossfade_tests {
    use super::mix_overlapping_pcm;

    #[test]
    fn overlapping_equal_power_crossfade_has_no_boundary_dip() {
        let mut mixed = vec![0.0_f32; 4 * 2];
        // Constant 1.0 amplitude on both outgoing and incoming tracks.
        let out = vec![1.0_f32; 4 * 2];
        let inc = vec![1.0_f32; 4 * 2];
        mix_overlapping_pcm(&mut mixed, 0, 0, &out, &inc);
        // Equal-power gains: coherent sum at midpoint is sqrt(2), endpoints are 1.0.
        assert!((mixed[0] - 1.0).abs() < 1e-5, "start={}", mixed[0]);
        assert!((mixed[4] - std::f32::consts::SQRT_2).abs() < 0.02, "mid={}", mixed[4]);
        // Last sample of the overlap uses p = (frames - 1) / frames.
        let last_theta = (3.0_f32 / 4.0) * std::f32::consts::FRAC_PI_2;
        assert!(
            (mixed[6] - (last_theta.cos() + last_theta.sin())).abs() < 1e-5,
            "end={}",
            mixed[6]
        );
        for f in 0..4 {
            let theta = (f as f32 / 4.0) * std::f32::consts::FRAC_PI_2;
            assert!((mixed[f * 2] - (theta.cos() + theta.sin())).abs() < 1e-5);
        }
    }

    #[test]
    fn overlapping_crossfade_respects_window_offset() {
        let mut mixed = vec![0.0_f32; 8 * 2];
        let out = vec![0.5_f32; 4 * 2];
        let inc = vec![0.5_f32; 4 * 2];
        mix_overlapping_pcm(&mut mixed, 10, 8, &out, &inc);
        assert_eq!(mixed[0], 0.0);
        assert_eq!(mixed[2], 0.0);
        assert!((mixed[4] - 0.5).abs() < 1e-5);
        assert_eq!(mixed[14], 0.0);
    }

    #[test]
    fn overlapping_crossfade_mid_window_keeps_gain_phase() {
        let mut mixed = vec![0.0_f32; 4 * 2];
        let out = vec![1.0_f32; 4 * 2];
        let inc = vec![1.0_f32; 4 * 2];
        // Window begins 2 frames into the 4-frame crossfade: only f=2,3 are rendered.
        mix_overlapping_pcm(&mut mixed, 10, 12, &out, &inc);
        for f in 2..4 {
            let theta = (f as f32 / 4.0) * std::f32::consts::FRAC_PI_2;
            let expected = theta.cos() + theta.sin();
            assert!(
                (mixed[(f - 2) * 2] - expected).abs() < 1e-5,
                "f={f}: got {}, expected {expected}",
                mixed[(f - 2) * 2]
            );
        }
    }
}

#[cfg(test)]
mod non_aligned_dimension_tests {
    use super::*;
    use crate::screenplay::Screenplay;

    #[test]
    fn renders_and_decodes_non_aligned_and_control_h264_sources() {
        if Ffmpeg::get().is_err() {
            eprintln!("Skipping non-aligned H.264 test: FFmpeg 8.1 shared libraries unavailable");
            return;
        }

        // Cover both non-16-aligned even dimensions (570x570, 360x640) and
        // 16-aligned control dimensions (576x576, 640x360).
        let cases = [(570u32, 570u32), (360, 640), (576, 576), (640, 360)];
        let fps = 15u32;
        let src_frames = 15usize;
        let out_w = 1440u32;
        let out_h = 810u32;

        for (w, h) in cases {
            let dir = tempfile::tempdir().expect("tempdir");
            let src = dir.path().join(format!("src_{w}x{h}.mp4"));
            let mut enc = VideoEncoder::for_format(
                &src,
                w,
                h,
                fps,
                EncodeProfile::Offline,
                None,
                VideoFormat::Mp4,
            )
            .unwrap_or_else(|e| panic!("create encoder for {w}x{h}: {e}"));

            for i in 0..src_frames {
                let shift = (i as u32) * 12;
                let frame = RgbaImage::from_fn(w, h, |x, y| {
                    let r = ((x + shift) % 256) as u8;
                    let g = ((y + shift) % 256) as u8;
                    let b = (((x ^ y) + shift) % 256) as u8;
                    image::Rgba([r, g, b, 255])
                });
                enc.encode_rgba(&frame, i as i64)
                    .unwrap_or_else(|e| panic!("encode {w}x{h} frame {i}: {e}"));
            }
            enc.finish()
                .unwrap_or_else(|e| panic!("finish {w}x{h} source: {e}"));

            let info = inspect_video(&src).unwrap_or_else(|e| panic!("inspect {w}x{h}: {e}"));
            assert_eq!((info.width, info.height), (w, h));
            assert_eq!(info.codec, "h264");
            assert_eq!(info.pixel_format, "yuv420p");

            // Decode every source frame directly to verify stride-aligned conversion.
            let mut src_reader =
                VideoReader::open(&src).unwrap_or_else(|e| panic!("open {w}x{h} reader: {e}"));
            let mut decoded_src = 0usize;
            while let Some((_ms, img)) = src_reader
                .next_sequential()
                .unwrap_or_else(|e| panic!("decode {w}x{h} frame {decoded_src}: {e}"))
            {
                assert_eq!(img.dimensions(), (w, h));
                decoded_src += 1;
            }
            assert_eq!(decoded_src, src_frames, "{w}x{h} source frame count");

            let sp_path = dir.path().join("screenplay.json");
            let sp: Screenplay = serde_json::from_value(serde_json::json!({
                "version": 1,
                "recording": { "path": src.file_name().unwrap().to_str().unwrap() },
                "edit": {
                    "clips": [{ "start_ms": 0, "end_ms": 400 }],
                    "cover": { "at_ms": 0 }
                },
                "render": { "width": out_w, "height": out_h, "fps": fps, "fit": true }
            }))
            .expect("parse screenplay");
            let story = CompiledStory::compile(&sp, &sp_path, &info)
                .unwrap_or_else(|e| panic!("compile {w}x{h}: {e}"));

            let out_mp4 = dir.path().join(format!("out_{w}x{h}.mp4"));
            let report = render_screenplay(&story, &out_mp4)
                .unwrap_or_else(|e| panic!("render {w}x{h}: {e}"));
            assert_eq!(report.dimensions, [out_w, out_h]);
            assert_eq!(report.codec, "h264");
            assert_eq!(report.pixel_format, "yuv420p");
            assert_eq!(report.frames, story.story_frames + 1);

            let mut out_reader = VideoReader::open(&out_mp4)
                .unwrap_or_else(|e| panic!("open rendered {w}x{h}: {e}"));
            let mut decoded_out = 0usize;
            while let Some((_ms, img)) = out_reader
                .next_sequential()
                .unwrap_or_else(|e| panic!("decode rendered {w}x{h} frame {decoded_out}: {e}"))
            {
                assert_eq!(img.dimensions(), (out_w, out_h));
                decoded_out += 1;
            }
            assert_eq!(decoded_out, report.frames, "{w}x{h} rendered frame count");

            let out_png = dir.path().join(format!("frame_{w}x{h}.png"));
            render_single_frame(&story, 0, &out_png)
                .unwrap_or_else(|e| panic!("render single frame {w}x{h}: {e}"));
            let png = image::open(&out_png).expect("open rendered png");
            assert_eq!((png.width(), png.height()), (out_w, out_h));
        }
    }
}

struct InputFormatGuard(*mut *mut c_void);
impl Drop for InputFormatGuard {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !(*self.0).is_null() {
                    (ff.avformat_close_input)(self.0);
                }
            }
        }
    }
}

struct CodecContextGuard(*mut *mut c_void);
impl Drop for CodecContextGuard {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !(*self.0).is_null() {
                    (ff.avcodec_free_context)(self.0);
                }
            }
        }
    }
}

struct FrameGuard(*mut *mut c_void);
impl Drop for FrameGuard {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !(*self.0).is_null() {
                    (ff.av_frame_free)(self.0);
                }
            }
        }
    }
}

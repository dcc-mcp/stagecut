//! Audio extraction, filter-graph trimming/resampling, AAC/Opus encoding, and
//! verification for single-clip speed-1x audio paths and live macOS
//! system audio capture.

use std::ffi::CString;
use std::os::raw::{c_int, c_void};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};

use crate::ffmpeg_ffi::{
    codec_ctx_ch_layout, codec_ctx_flags, codec_ctx_frame_size, codec_ctx_sample_fmt,
    codec_ctx_sample_rate, codec_ctx_set_bit_rate, codec_ctx_set_ch_layout,
    codec_ctx_set_codec_type, codec_ctx_set_flags, codec_ctx_set_pkt_timebase,
    codec_ctx_set_sample_fmt, codec_ctx_set_sample_rate, codec_ctx_set_time_base,
    codec_ctx_time_base, codecpar_codec_id, codecpar_codec_type,
    codecpar_initial_padding, fmt_duration, fmt_nb_streams, fmt_oformat, fmt_stream,
    frame_best_effort_timestamp, frame_data, frame_nb_samples, frame_pts, frame_sample_rate,
    frame_set_ch_layout, frame_set_format, frame_set_nb_samples, frame_set_pts,
    frame_set_sample_rate, oformat_flags, stream_codecpar, stream_duration, stream_set_time_base,
    stream_time_base, AVChannelLayout, AVPacketBuf, AVRational, Ffmpeg, AVERROR_EAGAIN,
    AVERROR_EOF, AVFMT_GLOBALHEADER, AVMEDIA_TYPE_AUDIO, AV_CODEC_FLAG_GLOBAL_HEADER,
    AV_NOPTS_VALUE, AV_SAMPLE_FMT_FLT, AV_SAMPLE_FMT_FLTP, AV_SAMPLE_FMT_NONE, AVSEEK_FLAG_BACKWARD,
};

use super::VideoFormat;

pub const AUDIO_SAMPLE_RATE: i32 = 48_000;
pub const OPUS_SAMPLE_RATE: i32 = AUDIO_SAMPLE_RATE;
const AUDIO_TIMESTAMP_TOLERANCE_SAMPLES: i64 = 48;

const MAX_PCM_BUFFER_BYTES: usize = 256 * 1024 * 1024;

/// A window of story-time audio to render, measured in 48 kHz frames.
///
/// For a full render this is `[0, story_samples)`. For a slice it is only the requested
/// story-sample range, so a short preview never allocates full-story PCM. `start` stays in
/// story time so per-clip / per-cue offsets remain correct; mixing functions subtract
/// `start` when indexing the smaller window buffer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AudioWindow {
    pub start: i64,
    pub len: i64,
    /// Selected source range for the single-source v1 path, in 48 kHz frames.
    pub audio_start_s: i64,
    pub audio_end_s: i64,
}

impl AudioWindow {
    pub fn new(start: i64, len: i64) -> Self {
        Self {
            start: start.max(0),
            len: len.max(1),
            audio_start_s: 0,
            audio_end_s: i64::MAX,
        }
    }

    pub fn with_audio_bounds(mut self, start_s: i64, end_s: i64) -> Self {
        self.audio_start_s = start_s;
        self.audio_end_s = end_s;
        self
    }

    #[inline]
    pub fn end(&self) -> i64 {
        self.start + self.len
    }

    /// Map a story-time frame to a buffer index. Callers must check the result is in `0..len`.
    #[inline]
    pub fn local(self, story_frame: i64) -> i64 {
        story_frame - self.start
    }

    #[inline]
    pub fn start_ms(self) -> f64 {
        self.start as f64 * 1000.0 / AUDIO_SAMPLE_RATE as f64
    }
}

pub(super) fn pcm_buffer(samples: i64, channels: i32) -> Result<(Vec<f32>, usize)> {
    let len = usize::try_from(samples)
        .ok()
        .and_then(|samples| samples.checked_mul(channels as usize))
        .filter(|&len| len <= MAX_PCM_BUFFER_BYTES / std::mem::size_of::<f32>())
        .context("Audio exceeds the 256 MiB PCM buffer limit. Shorten or split the audio edit")?;
    let mut pcm = Vec::new();
    pcm.try_reserve_exact(len)
        .context("Reserve PCM audio buffer")?;
    Ok((pcm, len))
}

pub struct SourceAudioDecoder {
    fmt_ctx: *mut c_void,
    codec_ctx: *mut c_void,
    stream_index: c_int,
    stream_time_base: AVRational,
    sample_rate: c_int,
    sample_fmt: c_int,
    ch_layout: AVChannelLayout,
    initial_padding: c_int,
}

impl Drop for SourceAudioDecoder {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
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

impl SourceAudioDecoder {
    pub fn open(path: &Path, audio_track_index: usize) -> Result<Self> {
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
            ff.check(r, "Open source audio")?;

            let r = (ff.avformat_find_stream_info)(fmt_ctx, std::ptr::null_mut());
            if r < 0 {
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Inspect source audio streams")?;
            }

            let nb_streams = fmt_nb_streams(fmt_ctx) as usize;
            let mut found_idx: Option<c_int> = None;
            let mut seen_audio = 0usize;
            for i in 0..nb_streams {
                let st = fmt_stream(fmt_ctx, i);
                let par = stream_codecpar(st);
                if codecpar_codec_type(par) == AVMEDIA_TYPE_AUDIO {
                    if seen_audio == audio_track_index {
                        found_idx = Some(i as c_int);
                        break;
                    }
                    seen_audio += 1;
                }
            }

            let stream_index = match found_idx {
                Some(idx) => idx,
                None => {
                    (ff.avformat_close_input)(&mut fmt_ctx);
                    bail!("Recording has no audio track {audio_track_index}");
                }
            };

            let st = fmt_stream(fmt_ctx, stream_index as usize);
            let par = stream_codecpar(st);
            let codec_id = codecpar_codec_id(par);
            let decoder = (ff.avcodec_find_decoder)(codec_id);
            if decoder.is_null() {
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Unsupported audio codec: {}", ff.codec_name(codec_id));
            }

            let mut codec_ctx = (ff.avcodec_alloc_context3)(decoder);
            if codec_ctx.is_null() {
                (ff.avformat_close_input)(&mut fmt_ctx);
                bail!("Allocate audio decoder context");
            }

            let r = (ff.avcodec_parameters_to_context)(codec_ctx, par);
            if r < 0 {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Copy audio decoder parameters")?;
            }

            let stream_time_base = stream_time_base(st);
            codec_ctx_set_pkt_timebase(codec_ctx, stream_time_base);

            let r = (ff.avcodec_open2)(codec_ctx, decoder, std::ptr::null_mut());
            if r < 0 {
                (ff.avcodec_free_context)(&mut codec_ctx);
                (ff.avformat_close_input)(&mut fmt_ctx);
                ff.check(r, "Open audio decoder")?;
            }

            let sample_rate = codec_ctx_sample_rate(codec_ctx);
            let sample_fmt = codec_ctx_sample_fmt(codec_ctx);
            let ch_layout = codec_ctx_ch_layout(codec_ctx);
            let initial_padding = codecpar_initial_padding(par);

            Ok(Self {
                fmt_ctx,
                codec_ctx,
                stream_index,
                stream_time_base,
                sample_rate,
                sample_fmt,
                ch_layout,
                initial_padding,
            })
        }
    }

    pub fn channels(&self) -> i32 {
        self.ch_layout.nb_channels
    }

    pub fn sample_rate(&self) -> i32 {
        self.sample_rate
    }
}

/// Extract interleaved `f32` PCM at 48 kHz covering `[source_start_ms, source_end_ms)`
/// for exactly `target_samples` samples using FFmpeg's `avfilter` pipeline:
/// `abuffer -> atrim -> aresample=48000:async=1:first_pts=0:min_hard_comp=0.002 -> aformat=sample_fmts=flt -> apad -> atrim=end_sample=N -> abuffersink`.
pub fn extract_filtered_audio_f32(
    path: &Path,
    audio_track_index: usize,
    source_start_ms: i64,
    source_end_ms: i64,
    target_samples: i64,
) -> Result<(Vec<f32>, i32)> {
    let ff = Ffmpeg::get()?;
    let dec = SourceAudioDecoder::open(path, audio_track_index)?;

    let channels = dec.channels();
    if channels != 1 && channels != 2 {
        bail!("Audio track must be mono or stereo, found {channels} channels");
    }
    if dec.sample_rate <= 0 {
        bail!("Audio track has no sample rate");
    }
    if dec.sample_fmt == AV_SAMPLE_FMT_NONE {
        bail!("Audio track has no sample format");
    }

    let sample_fmt_name = ff
        .sample_fmt_name(dec.sample_fmt)
        .ok_or_else(|| anyhow!("Audio track has no sample format"))?;

    let mut ch_layout = dec.ch_layout;
    if ch_layout.mask == 0 {
        unsafe {
            (ff.av_channel_layout_default)(&mut ch_layout, channels);
        }
    }
    let ch_mask = if ch_layout.mask != 0 {
        ch_layout.mask
    } else if channels == 1 {
        0x4u64
    } else {
        0x3u64
    };

    let src_sr = dec.sample_rate;
    let sr_tb = AVRational::new(1, src_sr);
    let ms_tb = AVRational::new(1, 1000);
    let start_pts = unsafe { (ff.av_rescale_q)(source_start_ms, ms_tb, sr_tb) };
    let end_pts = unsafe { (ff.av_rescale_q)(source_end_ms, ms_tb, sr_tb) };

    unsafe {
        let mut graph = (ff.avfilter_graph_alloc)();
        if graph.is_null() {
            bail!("Allocate audio filter graph");
        }
        let _graph_guard = FilterGraphGuard(&mut graph);

        let abuffer_flt = (ff.avfilter_get_by_name)(c"abuffer".as_ptr());
        if abuffer_flt.is_null() {
            bail!("Missing abuffer");
        }
        let abuffersink_flt = (ff.avfilter_get_by_name)(c"abuffersink".as_ptr());
        if abuffersink_flt.is_null() {
            bail!("Missing abuffersink");
        }

        let abuffer_args = CString::new(format!(
            "time_base=1/{src_sr}:sample_rate={src_sr}:sample_fmt={sample_fmt_name}:channel_layout=0x{ch_mask:x}"
        ))?;

        let mut src_ctx: *mut c_void = std::ptr::null_mut();
        let r = (ff.avfilter_graph_create_filter)(
            &mut src_ctx,
            abuffer_flt,
            c"in".as_ptr(),
            abuffer_args.as_ptr(),
            std::ptr::null_mut(),
            graph,
        );
        ff.check(r, "Create abuffer filter")?;

        let mut sink_ctx: *mut c_void = std::ptr::null_mut();
        let r = (ff.avfilter_graph_create_filter)(
            &mut sink_ctx,
            abuffersink_flt,
            c"out".as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            graph,
        );
        ff.check(r, "Create abuffersink filter")?;

        let filter_desc = CString::new(format!(
            "atrim=start_pts=0:end_pts={},\
             aresample={AUDIO_SAMPLE_RATE}:async=1:first_pts=0:min_hard_comp=0.100,\
             aformat=sample_fmts=flt,\
             apad,\
             atrim=end_sample={target_samples}",
            end_pts - start_pts
        ))?;

        let mut outputs = (ff.avfilter_inout_alloc)();
        let mut inputs = (ff.avfilter_inout_alloc)();
        if outputs.is_null() || inputs.is_null() {
            if !outputs.is_null() {
                (ff.avfilter_inout_free)(&mut outputs);
            }
            if !inputs.is_null() {
                (ff.avfilter_inout_free)(&mut inputs);
            }
            bail!("Allocate audio filter endpoints");
        }

        (*outputs).name = (ff.av_strdup)(c"in".as_ptr());
        (*outputs).filter_ctx = src_ctx;
        (*outputs).pad_idx = 0;
        (*outputs).next = std::ptr::null_mut();

        (*inputs).name = (ff.av_strdup)(c"out".as_ptr());
        (*inputs).filter_ctx = sink_ctx;
        (*inputs).pad_idx = 0;
        (*inputs).next = std::ptr::null_mut();

        let r = (ff.avfilter_graph_parse_ptr)(
            graph,
            filter_desc.as_ptr(),
            &mut inputs,
            &mut outputs,
            std::ptr::null_mut(),
        );
        (ff.avfilter_inout_free)(&mut inputs);
        (ff.avfilter_inout_free)(&mut outputs);
        ff.check(r, "Parse audio filter graph")?;

        let r = (ff.avfilter_graph_config)(graph, std::ptr::null_mut());
        ff.check(r, "Configure audio filter graph")?;

        let mut dec_frame = (ff.av_frame_alloc)();
        let mut filt_frame = (ff.av_frame_alloc)();
        if dec_frame.is_null() || filt_frame.is_null() {
            if !dec_frame.is_null() {
                (ff.av_frame_free)(&mut dec_frame);
            }
            if !filt_frame.is_null() {
                (ff.av_frame_free)(&mut filt_frame);
            }
            bail!("Allocate audio frames");
        }
        let _dec_guard = FrameGuard(&mut dec_frame);
        let _filt_guard = FrameGuard(&mut filt_frame);

        let mut pkt = AVPacketBuf::new_zeroed();
        (ff.av_init_packet)(pkt.as_mut_ptr());

        let mut decoded_frames = 0usize;
        let mut has_overlap = false;
        let (mut pcm, expected_len) = pcm_buffer(target_samples, channels)?;
        if target_samples <= 0 {
            return Ok((pcm, channels));
        }

        // Seek near the requested interval and stop once the filter graph is full,
        // so short crossfade windows do not scan the entire source recording.
        let seek_ts = (ff.av_rescale_q)(
            (source_start_ms - 500).max(0),
            ms_tb,
            dec.stream_time_base,
        );
        if (ff.av_seek_frame)(
            dec.fmt_ctx,
            dec.stream_index as c_int,
            seek_ts,
            AVSEEK_FLAG_BACKWARD,
        ) >= 0
        {
            (ff.avcodec_flush_buffers)(dec.codec_ctx as *mut c_void);
        }

        // Decode packets and feed frames into filter graph.
        loop {
            if pcm.len() >= expected_len as usize {
                break;
            }
            let r = (ff.av_read_frame)(dec.fmt_ctx, pkt.as_mut_ptr());
            if r == AVERROR_EOF {
                break;
            }
            ff.check(r, "Read source audio packet")?;

            let is_audio = pkt.stream_index() == dec.stream_index;
            if is_audio {
                let pkt_pts = pkt.pts();
                let sr = (ff.avcodec_send_packet)(dec.codec_ctx, pkt.as_mut_ptr());
                (ff.av_packet_unref)(pkt.as_mut_ptr());
                ff.check(sr, "Send audio packet to decoder")?;

                drain_decoded_into_filter(
                    ff,
                    &dec,
                    dec_frame,
                    filt_frame,
                    src_ctx,
                    sink_ctx,
                    sr_tb,
                    start_pts,
                    end_pts,
                    channels,
                    &mut decoded_frames,
                    &mut has_overlap,
                    &mut pcm,
                )?;
                // Stop once packets start past the requested window, leaving room
                // for decoder/filter reordering.
                if pkt_pts != AV_NOPTS_VALUE && has_overlap {
                    let pkt_in_sr = (ff.av_rescale_q)(pkt_pts, dec.stream_time_base, sr_tb);
                    if pkt_in_sr > end_pts + (src_sr as i64) / 2 {
                        break;
                    }
                }
            } else {
                (ff.av_packet_unref)(pkt.as_mut_ptr());
            }
        }

        // Flush audio decoder.
        let sr = (ff.avcodec_send_packet)(dec.codec_ctx, std::ptr::null());
        if sr < 0 && sr != AVERROR_EOF {
            ff.check(sr, "Flush audio decoder")?;
        }
        drain_decoded_into_filter(
            ff,
            &dec,
            dec_frame,
            filt_frame,
            src_ctx,
            sink_ctx,
            sr_tb,
            start_pts,
            end_pts,
            channels,
            &mut decoded_frames,
            &mut has_overlap,
            &mut pcm,
        )?;

        if decoded_frames == 0 {
            bail!("Audio track contains no decoded frames");
        }
        if !has_overlap {
            // The asset decoded frames but none overlap the selected window: a valid
            // silent tail (e.g. a short slice after the narration/clip ended). Render the
            // window as silence. Missing/corrupt assets still fail above or in open().
            let silent = vec![0.0f32; expected_len as usize];
            return Ok((silent, channels));
        }

        // Signal EOF to filter graph and drain remaining filtered samples.
        let r = (ff.av_buffersrc_add_frame)(src_ctx, std::ptr::null_mut());
        if r != AVERROR_EOF {
            ff.check(r, "Flush audio filter graph")?;
        }

        drain_filter_sink(ff, sink_ctx, filt_frame, channels, &mut pcm)?;

        if pcm.len() < expected_len {
            pcm.resize(expected_len, 0.0);
        } else if pcm.len() > expected_len {
            pcm.truncate(expected_len);
        }

        Ok((pcm, channels))
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn drain_decoded_into_filter(
    ff: &Ffmpeg,
    dec: &SourceAudioDecoder,
    dec_frame: *mut c_void,
    filt_frame: *mut c_void,
    src_ctx: *mut c_void,
    sink_ctx: *mut c_void,
    sr_tb: AVRational,
    start_pts: i64,
    end_pts: i64,
    channels: i32,
    decoded_frames: &mut usize,
    has_overlap: &mut bool,
    pcm: &mut Vec<f32>,
) -> Result<()> {
    loop {
        let r = (ff.avcodec_receive_frame)(dec.codec_ctx, dec_frame);
        if r == AVERROR_EAGAIN || r == AVERROR_EOF {
            break;
        }
        ff.check(r, "Decode source audio frame")?;
        *decoded_frames += 1;

        let sr = frame_sample_rate(dec_frame);
        if sr != dec.sample_rate {
            bail!("Audio sample rate changed during edit");
        }

        let raw_ts = frame_best_effort_timestamp(dec_frame);
        let ts = if raw_ts != AV_NOPTS_VALUE {
            raw_ts
        } else {
            frame_pts(dec_frame)
        };
        if ts == AV_NOPTS_VALUE {
            bail!("Source audio frame has no timestamp");
        }

        let pts_in_sr = (ff.av_rescale_q)(ts, dec.stream_time_base, sr_tb);
        let nb = frame_nb_samples(dec_frame) as i64;
        if pts_in_sr + nb <= start_pts || pts_in_sr >= end_pts {
            continue;
        }
        *has_overlap = true;

        // Rebase before resampling so a source trim starts at story time zero.
        frame_set_pts(dec_frame, pts_in_sr - start_pts);
        let added = (ff.av_buffersrc_add_frame)(src_ctx, dec_frame);
        if added != AVERROR_EOF {
            ff.check(added, "Push source audio frame to filter")?;
            drain_filter_sink(ff, sink_ctx, filt_frame, channels, pcm)?;
        }
    }
    Ok(())
}

unsafe fn drain_filter_sink(
    ff: &Ffmpeg,
    sink_ctx: *mut c_void,
    filt_frame: *mut c_void,
    channels: i32,
    pcm: &mut Vec<f32>,
) -> Result<()> {
    loop {
        let r = (ff.av_buffersink_get_samples)(sink_ctx, filt_frame, 960);
        if r == AVERROR_EAGAIN || r == AVERROR_EOF {
            break;
        }
        ff.check(r, "Read filtered audio samples")?;
        let nb = frame_nb_samples(filt_frame) as usize;
        if nb > 0 {
            let ptr = frame_data(filt_frame, 0) as *const f32;
            let count = nb * (channels as usize);
            let slice = std::slice::from_raw_parts(ptr, count);
            pcm.extend_from_slice(slice);
        }
    }
    Ok(())
}

/// Audio encoder stream attached to an output `AVFormatContext`.
pub struct AudioStreamEncoder {
    pub codec_ctx: *mut c_void,
    pub stream: *mut c_void,
    pub stream_index: c_int,
    pub channels: i32,
    pub frame_size: usize,
    pub next_pts: i64,
    pending: Vec<f32>,
    sample_format: c_int,
}

pub type OpusStreamEncoder = AudioStreamEncoder;

impl Drop for AudioStreamEncoder {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !self.codec_ctx.is_null() {
                    (ff.avcodec_free_context)(&mut self.codec_ctx);
                }
            }
        }
    }
}

impl AudioStreamEncoder {
    pub unsafe fn new(
        ff: &Ffmpeg,
        fmt_ctx: *mut c_void,
        stream_index: c_int,
        channels: i32,
    ) -> Result<Self> {
        Self::for_format(ff, fmt_ctx, stream_index, channels, VideoFormat::Webm)
    }

    pub(crate) unsafe fn for_format(
        ff: &Ffmpeg,
        fmt_ctx: *mut c_void,
        stream_index: c_int,
        channels: i32,
        format: VideoFormat,
    ) -> Result<Self> {
        if channels != 1 && channels != 2 {
            bail!("Audio track must be mono or stereo, found {channels} channels");
        }
        let name = format.audio_encoder();
        let (sample_format, bitrate_per_channel) = match format {
            VideoFormat::Mp4 => (AV_SAMPLE_FMT_FLTP, 48_000),
            VideoFormat::Webm => (AV_SAMPLE_FMT_FLT, 64_000),
        };
        let codec = (ff.avcodec_find_encoder_by_name)(name.as_ptr());
        if codec.is_null() {
            bail!("FFmpeg lacks the {} audio encoder", name.to_string_lossy());
        }

        let mut codec_ctx = (ff.avcodec_alloc_context3)(codec);
        if codec_ctx.is_null() {
            bail!("Allocate audio encoder context");
        }

        codec_ctx_set_codec_type(codec_ctx, AVMEDIA_TYPE_AUDIO);
        codec_ctx_set_sample_rate(codec_ctx, AUDIO_SAMPLE_RATE);
        codec_ctx_set_sample_fmt(codec_ctx, sample_format);
        codec_ctx_set_bit_rate(codec_ctx, i64::from(channels) * bitrate_per_channel);
        codec_ctx_set_time_base(codec_ctx, AVRational::new(1, AUDIO_SAMPLE_RATE));

        let mut layout = AVChannelLayout::default();
        (ff.av_channel_layout_default)(&mut layout, channels);
        codec_ctx_set_ch_layout(codec_ctx, layout);

        let ofmt = fmt_oformat(fmt_ctx);
        if (oformat_flags(ofmt) & AVFMT_GLOBALHEADER) != 0 {
            let flags = codec_ctx_flags(codec_ctx);
            codec_ctx_set_flags(codec_ctx, flags | AV_CODEC_FLAG_GLOBAL_HEADER);
        }

        let r = (ff.avcodec_open2)(codec_ctx, codec, std::ptr::null_mut());
        if r < 0 {
            (ff.avcodec_free_context)(&mut codec_ctx);
            ff.check(r, "Open audio encoder")?;
        }

        let stream = (ff.avformat_new_stream)(fmt_ctx, std::ptr::null());
        if stream.is_null() {
            (ff.avcodec_free_context)(&mut codec_ctx);
            bail!("Create audio stream");
        }
        stream_set_time_base(stream, AVRational::new(1, AUDIO_SAMPLE_RATE));

        let r = (ff.avcodec_parameters_from_context)(stream_codecpar(stream), codec_ctx);
        if r < 0 {
            (ff.avcodec_free_context)(&mut codec_ctx);
            ff.check(r, "Copy audio encoder parameters")?;
        }

        let frame_size = codec_ctx_frame_size(codec_ctx).max(1) as usize;

        Ok(Self {
            codec_ctx,
            stream,
            stream_index,
            channels,
            frame_size,
            next_pts: 0,
            pending: Vec::new(),
            sample_format,
        })
    }

    pub unsafe fn push_samples(
        &mut self,
        ff: &Ffmpeg,
        fmt_ctx: *mut c_void,
        interleaved: &[f32],
    ) -> Result<()> {
        let channels = self.channels as usize;
        if interleaved.len() % channels != 0 {
            bail!("Interleaved audio must have complete samples for every channel");
        }
        let chunk_floats = self.frame_size * channels;
        let fill = (chunk_floats - self.pending.len()).min(interleaved.len());
        let (first, rest) = interleaved.split_at(fill);
        self.pending.extend_from_slice(first);
        if self.pending.len() == chunk_floats {
            let mut chunk = std::mem::take(&mut self.pending);
            self.encode_chunk(ff, fmt_ctx, &chunk, self.frame_size)?;
            chunk.clear();
            self.pending = chunk;
        }
        let mut chunks = rest.chunks_exact(chunk_floats);
        for chunk in &mut chunks {
            self.encode_chunk(ff, fmt_ctx, chunk, self.frame_size)?;
        }
        self.pending.extend_from_slice(chunks.remainder());
        Ok(())
    }

    pub unsafe fn push_silence(
        &mut self,
        ff: &Ffmpeg,
        fmt_ctx: *mut c_void,
        num_samples: usize,
    ) -> Result<()> {
        if num_samples == 0 {
            return Ok(());
        }
        let zeros = vec![0.0f32; num_samples * (self.channels as usize)];
        self.push_samples(ff, fmt_ctx, &zeros)
    }

    pub unsafe fn finish(&mut self, ff: &Ffmpeg, fmt_ctx: *mut c_void) -> Result<()> {
        if !self.pending.is_empty() {
            let rem_samples = self.pending.len() / (self.channels as usize);
            if rem_samples > 0 {
                let chunk: Vec<f32> = std::mem::take(&mut self.pending);
                self.encode_chunk(ff, fmt_ctx, &chunk, rem_samples)?;
            }
        }
        let r = (ff.avcodec_send_frame)(self.codec_ctx, std::ptr::null());
        if r < 0 && r != AVERROR_EOF {
            ff.check(r, "Flush audio encoder")?;
        }
        self.drain_packets(ff, fmt_ctx)
    }

    unsafe fn encode_chunk(
        &mut self,
        ff: &Ffmpeg,
        fmt_ctx: *mut c_void,
        interleaved: &[f32],
        nb_samples: usize,
    ) -> Result<()> {
        let mut frame = (ff.av_frame_alloc)();
        if frame.is_null() {
            bail!("Allocate audio encode frame");
        }
        let _guard = FrameGuard(&mut frame);

        frame_set_nb_samples(frame, nb_samples as c_int);
        frame_set_format(frame, self.sample_format);
        frame_set_sample_rate(frame, AUDIO_SAMPLE_RATE);

        let mut layout = AVChannelLayout::default();
        (ff.av_channel_layout_default)(&mut layout, self.channels);
        frame_set_ch_layout(frame, layout);

        let r = (ff.av_frame_get_buffer)(frame, 0);
        ff.check(r, "Allocate audio encode buffer")?;

        if self.sample_format == AV_SAMPLE_FMT_FLTP {
            let channels = self.channels as usize;
            for channel in 0..channels {
                let plane = frame_data(frame, channel) as *mut f32;
                for (i, sample) in interleaved[channel..].iter().step_by(channels).enumerate() {
                    *plane.add(i) = *sample;
                }
            }
        } else {
            let dst = frame_data(frame, 0) as *mut f32;
            std::ptr::copy_nonoverlapping(interleaved.as_ptr(), dst, interleaved.len());
        }

        frame_set_pts(frame, self.next_pts);
        self.next_pts += nb_samples as i64;

        let r = (ff.avcodec_send_frame)(self.codec_ctx, frame);
        ff.check(r, "Send audio frame to audio encoder")?;

        self.drain_packets(ff, fmt_ctx)
    }

    unsafe fn drain_packets(&mut self, ff: &Ffmpeg, fmt_ctx: *mut c_void) -> Result<()> {
        let mut pkt = AVPacketBuf::new_zeroed();
        (ff.av_init_packet)(pkt.as_mut_ptr());
        let enc_tb = codec_ctx_time_base(self.codec_ctx);
        let st_tb = stream_time_base(self.stream);

        loop {
            let r = (ff.avcodec_receive_packet)(self.codec_ctx, pkt.as_mut_ptr());
            if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                break;
            }
            ff.check(r, "Receive encoded audio packet")?;

            pkt.set_stream_index(self.stream_index);
            (ff.av_packet_rescale_ts)(pkt.as_mut_ptr(), enc_tb, st_tb);
            let wr = (ff.av_interleaved_write_frame)(fmt_ctx, pkt.as_mut_ptr());
            (ff.av_packet_unref)(pkt.as_mut_ptr());
            ff.check(wr, "Write encoded audio packet")?;
        }
        Ok(())
    }
}

/// Verify that a rendered WebM file's Opus audio track decodes cleanly at 48 kHz,
/// starts near 0, and has monotonic sample timestamps matching `expected_samples`.
pub fn verify_rendered_audio(
    path: &Path,
    expected_channels: Option<i32>,
    expected_samples: Option<i64>,
) -> Result<i64> {
    verify_rendered_audio_for_codec(path, expected_channels, expected_samples, "opus")
}

pub(crate) fn verify_rendered_audio_for_codec(
    path: &Path,
    expected_channels: Option<i32>,
    expected_samples: Option<i64>,
    expected_codec: &str,
) -> Result<i64> {
    let ff = Ffmpeg::get()?;
    let dec = SourceAudioDecoder::open(path, 0)?;

    let st = unsafe { fmt_stream(dec.fmt_ctx, dec.stream_index as usize) };
    let par = unsafe { stream_codecpar(st) };
    let codec_name = ff.codec_name(unsafe { codecpar_codec_id(par) });
    if codec_name != expected_codec || dec.sample_rate != AUDIO_SAMPLE_RATE {
        bail!("Expected a 48 kHz {expected_codec} track");
    }
    if let Some(ch) = expected_channels {
        if dec.channels() != ch {
            bail!(
                "Rendered audio channels {} do not match expected {}",
                dec.channels(),
                ch
            );
        }
    }

    let sr_tb = AVRational::new(1, AUDIO_SAMPLE_RATE);
    unsafe {
        let mut frame = (ff.av_frame_alloc)();
        if frame.is_null() {
            bail!("Allocate audio verify frame");
        }
        let _guard = FrameGuard(&mut frame);

        let mut pkt = AVPacketBuf::new_zeroed();
        (ff.av_init_packet)(pkt.as_mut_ptr());

        let mut total_samples: i64 = 0;

        let mut process_frames = |dec_ctx: *mut c_void| -> Result<()> {
            loop {
                let r = (ff.avcodec_receive_frame)(dec_ctx, frame);
                if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                    break;
                }
                ff.check(r, "Verify decode audio frame")?;
                let raw_ts = frame_best_effort_timestamp(frame);
                let ts = if raw_ts != AV_NOPTS_VALUE {
                    raw_ts
                } else {
                    frame_pts(frame)
                };
                if ts == AV_NOPTS_VALUE {
                    bail!("Rendered audio has no timestamp");
                }
                let sample_ts = (ff.av_rescale_q)(ts, dec.stream_time_base, sr_tb);
                if (sample_ts - total_samples).abs() > AUDIO_TIMESTAMP_TOLERANCE_SAMPLES {
                    bail!(
                        "Rendered audio timestamp drift: expected ~{total_samples}, got {sample_ts}"
                    );
                }
                total_samples += frame_nb_samples(frame) as i64;
            }
            Ok(())
        };

        loop {
            let r = (ff.av_read_frame)(dec.fmt_ctx, pkt.as_mut_ptr());
            if r == AVERROR_EOF {
                break;
            }
            ff.check(r, "Verify read audio packet")?;
            if pkt.stream_index() == dec.stream_index {
                let sr = (ff.avcodec_send_packet)(dec.codec_ctx, pkt.as_mut_ptr());
                (ff.av_packet_unref)(pkt.as_mut_ptr());
                ff.check(sr, "Verify send audio packet")?;
                process_frames(dec.codec_ctx)?;
            } else {
                (ff.av_packet_unref)(pkt.as_mut_ptr());
            }
        }

        let _ = (ff.avcodec_send_packet)(dec.codec_ctx, std::ptr::null());
        process_frames(dec.codec_ctx)?;

        let effective = (total_samples - i64::from(dec.initial_padding)).max(0);
        if total_samples == 0 {
            bail!("Audio track contains no decoded frames");
        }
        if let Some(exp) = expected_samples {
            // Audio encoders can pad the last packet to their frame size.
            let tolerance = if expected_codec == "aac" { 1024 } else { 1920 };
            let diff_raw = (total_samples - exp).abs();
            let diff_eff = (effective - exp).abs();
            if diff_raw.min(diff_eff) > tolerance {
                bail!(
                    "Rendered audio sample count mismatch: expected {exp}, got {total_samples} (effective {effective})"
                );
            }
        }
        Ok(total_samples)
    }
}

/// Return the duration in milliseconds of the primary audio stream in `path`.
pub fn audio_duration_ms(path: &Path) -> Result<f64> {
    let dec = SourceAudioDecoder::open(path, 0)?;
    unsafe {
        let st = fmt_stream(dec.fmt_ctx, dec.stream_index as usize);
        let st_dur = stream_duration(st);
        if st_dur > 0 && st_dur != AV_NOPTS_VALUE && dec.stream_time_base.den > 0 {
            return Ok(st_dur as f64 * dec.stream_time_base.to_f64() * 1000.0);
        }
        let container_dur = fmt_duration(dec.fmt_ctx);
        if container_dur > 0 && container_dur != AV_NOPTS_VALUE {
            return Ok(container_dur as f64 / 1000.0);
        }
    }
    bail!("Audio duration unavailable for {}", path.display())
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

struct FilterGraphGuard(*mut *mut c_void);
impl Drop for FilterGraphGuard {
    fn drop(&mut self) {
        if let Ok(ff) = Ffmpeg::get() {
            unsafe {
                if !(*self.0).is_null() {
                    (ff.avfilter_graph_free)(self.0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_window_maps_story_frames_and_respects_slice_bounds() {
        let window = AudioWindow::new(480_000, 48_000); // story second 10, length 1 s
        assert_eq!(window.end(), 528_000);
        assert_eq!(window.local(480_000), 0);
        assert_eq!(window.local(528_000), window.len);
        assert_eq!(window.start_ms(), 10_000.0);
    }

    #[test]
    fn pcm_buffer_caps_allocation_and_accepts_short_slices() {
        assert!(pcm_buffer(48_000, 2).is_ok());
        assert!(
            pcm_buffer(i64::MAX, 2).is_err(),
            "full-story PCM beyond the limit must be rejected"
        );
    }
}

//! Dynamic FFmpeg 8.1.x (libavcodec 62 / libavformat 62 / libavutil 60 /
//! libavfilter 11 / libavdevice 62 / libswscale 9) FFI loader.
//!
//! Uses `libloading` against replaceable LGPL shared libraries so the crate
//! compiles without C headers, `bindgen`, or `libclang` on Windows, Linux, and
//! macOS while maintaining exact ABI compatibility with FFmpeg 8.1.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

#[cfg(not(target_pointer_width = "64"))]
compile_error!("StageCut FFmpeg 8.1 FFI struct offsets require a 64-bit target");

const EXPECTED_AVUTIL_MAJOR: u32 = 60;
const EXPECTED_AVCODEC_MAJOR: u32 = 62;
const EXPECTED_AVFORMAT_MAJOR: u32 = 62;
const EXPECTED_AVFILTER_MAJOR: u32 = 11;
const EXPECTED_SWSCALE_MAJOR: u32 = 9;

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{anyhow, bail, Result};
use libloading::Library;

pub const AV_NOPTS_VALUE: i64 = i64::MIN;
pub const AV_LOG_QUIET: c_int = -8;
pub const AV_LOG_ERROR: c_int = 16;

pub const AVMEDIA_TYPE_VIDEO: c_int = 0;
pub const AVMEDIA_TYPE_AUDIO: c_int = 1;

pub const AV_PIX_FMT_NONE: c_int = -1;
pub const AV_PIX_FMT_YUV420P: c_int = 0;
pub const AV_PIX_FMT_RGB24: c_int = 2;
pub const AV_PIX_FMT_BGR24: c_int = 3;
pub const AV_PIX_FMT_RGBA: c_int = 26;
pub const AV_PIX_FMT_BGRA: c_int = 28;

pub const AV_SAMPLE_FMT_NONE: c_int = -1;
pub const AV_SAMPLE_FMT_FLT: c_int = 3;
pub const AV_SAMPLE_FMT_FLTP: c_int = 8;

pub const AV_CODEC_FLAG_GLOBAL_HEADER: c_int = 1 << 22;
pub const AVFMT_GLOBALHEADER: c_int = 0x0040;
pub const AVIO_FLAG_WRITE: c_int = 2;

pub const SWS_BILINEAR: c_int = 2;
pub const SWS_BICUBIC: c_int = 4;

pub const AVERROR_EOF: c_int = -0x2046_4f45; // -MKTAG('E','O','F',' ')
pub const AVSEEK_FLAG_BACKWARD: c_int = 1;

#[cfg(target_os = "macos")]
pub const AVERROR_EAGAIN: c_int = -35;
#[cfg(not(target_os = "macos"))]
pub const AVERROR_EAGAIN: c_int = -11;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AVRational {
    pub num: c_int,
    pub den: c_int,
}

impl AVRational {
    pub const fn new(num: c_int, den: c_int) -> Self {
        Self { num, den }
    }

    pub fn to_f64(self) -> f64 {
        if self.den == 0 {
            0.0
        } else {
            self.num as f64 / self.den as f64
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AVChannelLayout {
    pub order: c_int,
    pub nb_channels: c_int,
    pub mask: u64,
    pub opaque: *mut c_void,
}

impl Default for AVChannelLayout {
    fn default() -> Self {
        Self {
            order: 0,
            nb_channels: 0,
            mask: 0,
            opaque: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
pub struct AVFilterInOut {
    pub name: *mut c_char,
    pub filter_ctx: *mut c_void,
    pub pad_idx: c_int,
    pub next: *mut AVFilterInOut,
}

/// Stack-allocated AVPacket buffer (FFmpeg 8.1 sizeof(AVPacket) == 104 bytes;
/// we reserve 128 bytes with 8-byte alignment for safety).
#[repr(C, align(8))]
pub struct AVPacketBuf {
    pub raw: [u8; 128],
}

impl AVPacketBuf {
    pub fn new_zeroed() -> Self {
        Self { raw: [0u8; 128] }
    }

    pub fn as_mut_ptr(&mut self) -> *mut c_void {
        self.raw.as_mut_ptr() as *mut c_void
    }

    pub fn stream_index(&self) -> c_int {
        unsafe { *(self.raw.as_ptr().add(0x24) as *const c_int) }
    }

    pub fn set_stream_index(&mut self, idx: c_int) {
        unsafe {
            *(self.raw.as_mut_ptr().add(0x24) as *mut c_int) = idx;
        }
    }

    pub fn size(&self) -> c_int {
        unsafe { *(self.raw.as_ptr().add(0x20) as *const c_int) }
    }

    pub fn pts(&self) -> i64 {
        unsafe { *(self.raw.as_ptr().add(0x08) as *const i64) }
    }

    pub fn set_duration(&mut self, dur: i64) {
        unsafe {
            *(self.raw.as_mut_ptr().add(0x40) as *mut i64) = dur;
        }
    }
}

// Verified FFmpeg 8.1 (avcodec 62 / avformat 62 / avutil 60 / avfilter 11) field accessors.

pub unsafe fn fmt_oformat(ctx: *mut c_void) -> *const c_void {
    *(ctx.cast::<u8>().add(0x10) as *const *const c_void)
}

pub unsafe fn oformat_flags(ofmt: *const c_void) -> c_int {
    if ofmt.is_null() {
        return 0;
    }
    *(ofmt.cast::<u8>().add(0x2c) as *const c_int)
}

pub unsafe fn fmt_pb_ptr(ctx: *mut c_void) -> *mut *mut c_void {
    ctx.cast::<u8>().add(0x20) as *mut *mut c_void
}

pub unsafe fn fmt_nb_streams(ctx: *mut c_void) -> u32 {
    *(ctx.cast::<u8>().add(0x2c) as *const u32)
}

pub unsafe fn fmt_stream(ctx: *mut c_void, idx: usize) -> *mut c_void {
    let streams = *(ctx.cast::<u8>().add(0x30) as *const *mut *mut c_void);
    *streams.add(idx)
}

pub unsafe fn fmt_duration(ctx: *mut c_void) -> i64 {
    *(ctx.cast::<u8>().add(0x68) as *const i64)
}

pub unsafe fn stream_codecpar(stream: *mut c_void) -> *mut c_void {
    *(stream.cast::<u8>().add(0x10) as *const *mut c_void)
}

pub unsafe fn stream_time_base(stream: *mut c_void) -> AVRational {
    *(stream.cast::<u8>().add(0x20) as *const AVRational)
}

pub unsafe fn stream_set_time_base(stream: *mut c_void, tb: AVRational) {
    *(stream.cast::<u8>().add(0x20) as *mut AVRational) = tb;
}

pub unsafe fn stream_duration(stream: *mut c_void) -> i64 {
    *(stream.cast::<u8>().add(0x30) as *const i64)
}

pub unsafe fn stream_avg_frame_rate(stream: *mut c_void) -> AVRational {
    *(stream.cast::<u8>().add(0x58) as *const AVRational)
}

pub unsafe fn codecpar_codec_type(par: *const c_void) -> c_int {
    *(par.cast::<u8>() as *const c_int)
}

pub unsafe fn codecpar_codec_id(par: *const c_void) -> u32 {
    *(par.cast::<u8>().add(0x04) as *const u32)
}

pub unsafe fn codecpar_initial_padding(par: *const c_void) -> c_int {
    *(par.cast::<u8>().add(0xa4) as *const c_int)
}

pub unsafe fn codec_ctx_set_codec_type(ctx: *mut c_void, ct: c_int) {
    *(ctx.cast::<u8>().add(0x0c) as *mut c_int) = ct;
}

pub unsafe fn codec_ctx_codec_id(ctx: *const c_void) -> u32 {
    *(ctx.cast::<u8>().add(0x18) as *const u32)
}

pub unsafe fn codec_ctx_set_bit_rate(ctx: *mut c_void, br: i64) {
    *(ctx.cast::<u8>().add(0x38) as *mut i64) = br;
}

pub unsafe fn codec_ctx_flags(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x40) as *const c_int)
}

pub unsafe fn codec_ctx_set_flags(ctx: *mut c_void, flags: c_int) {
    *(ctx.cast::<u8>().add(0x40) as *mut c_int) = flags;
}

pub unsafe fn codec_ctx_time_base(ctx: *const c_void) -> AVRational {
    *(ctx.cast::<u8>().add(0x54) as *const AVRational)
}

pub unsafe fn codec_ctx_set_time_base(ctx: *mut c_void, tb: AVRational) {
    *(ctx.cast::<u8>().add(0x54) as *mut AVRational) = tb;
}

pub unsafe fn codec_ctx_set_pkt_timebase(ctx: *mut c_void, tb: AVRational) {
    *(ctx.cast::<u8>().add(0x5c) as *mut AVRational) = tb;
}

pub unsafe fn codec_ctx_set_framerate(ctx: *mut c_void, fr: AVRational) {
    *(ctx.cast::<u8>().add(0x64) as *mut AVRational) = fr;
}

pub unsafe fn codec_ctx_width(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x70) as *const c_int)
}

pub unsafe fn codec_ctx_height(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x74) as *const c_int)
}

pub unsafe fn codec_ctx_set_dimensions(ctx: *mut c_void, w: c_int, h: c_int) {
    *(ctx.cast::<u8>().add(0x70) as *mut c_int) = w;
    *(ctx.cast::<u8>().add(0x74) as *mut c_int) = h;
}

pub unsafe fn codec_ctx_pix_fmt(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x88) as *const c_int)
}

pub unsafe fn codec_ctx_set_pix_fmt(ctx: *mut c_void, fmt: c_int) {
    *(ctx.cast::<u8>().add(0x88) as *mut c_int) = fmt;
}

pub unsafe fn codec_ctx_sample_rate(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x158) as *const c_int)
}

pub unsafe fn codec_ctx_set_sample_rate(ctx: *mut c_void, sr: c_int) {
    *(ctx.cast::<u8>().add(0x158) as *mut c_int) = sr;
}

pub unsafe fn codec_ctx_sample_fmt(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x15c) as *const c_int)
}

pub unsafe fn codec_ctx_set_sample_fmt(ctx: *mut c_void, fmt: c_int) {
    *(ctx.cast::<u8>().add(0x15c) as *mut c_int) = fmt;
}

pub unsafe fn codec_ctx_ch_layout(ctx: *const c_void) -> AVChannelLayout {
    *(ctx.cast::<u8>().add(0x160) as *const AVChannelLayout)
}

pub unsafe fn codec_ctx_set_ch_layout(ctx: *mut c_void, layout: AVChannelLayout) {
    *(ctx.cast::<u8>().add(0x160) as *mut AVChannelLayout) = layout;
}

pub unsafe fn codec_ctx_frame_size(ctx: *const c_void) -> c_int {
    *(ctx.cast::<u8>().add(0x178) as *const c_int)
}

pub unsafe fn frame_data(frame: *const c_void, plane: usize) -> *mut u8 {
    *((frame.cast::<u8>() as *const *mut u8).add(plane))
}

pub unsafe fn frame_linesize(frame: *const c_void, plane: usize) -> c_int {
    *((frame.cast::<u8>().add(0x40) as *const c_int).add(plane))
}

pub unsafe fn frame_width(frame: *const c_void) -> c_int {
    *(frame.cast::<u8>().add(0x68) as *const c_int)
}

pub unsafe fn frame_height(frame: *const c_void) -> c_int {
    *(frame.cast::<u8>().add(0x6c) as *const c_int)
}

pub unsafe fn frame_set_dimensions(frame: *mut c_void, w: c_int, h: c_int) {
    *(frame.cast::<u8>().add(0x68) as *mut c_int) = w;
    *(frame.cast::<u8>().add(0x6c) as *mut c_int) = h;
}

pub unsafe fn frame_nb_samples(frame: *const c_void) -> c_int {
    *(frame.cast::<u8>().add(0x70) as *const c_int)
}

pub unsafe fn frame_set_nb_samples(frame: *mut c_void, n: c_int) {
    *(frame.cast::<u8>().add(0x70) as *mut c_int) = n;
}

pub unsafe fn frame_format(frame: *const c_void) -> c_int {
    *(frame.cast::<u8>().add(0x74) as *const c_int)
}

pub unsafe fn frame_set_format(frame: *mut c_void, fmt: c_int) {
    *(frame.cast::<u8>().add(0x74) as *mut c_int) = fmt;
}

pub unsafe fn frame_pts(frame: *const c_void) -> i64 {
    *(frame.cast::<u8>().add(0x88) as *const i64)
}

pub unsafe fn frame_set_pts(frame: *mut c_void, pts: i64) {
    *(frame.cast::<u8>().add(0x88) as *mut i64) = pts;
}

pub unsafe fn frame_sample_rate(frame: *const c_void) -> c_int {
    *(frame.cast::<u8>().add(0xb4) as *const c_int)
}

pub unsafe fn frame_set_sample_rate(frame: *mut c_void, sr: c_int) {
    *(frame.cast::<u8>().add(0xb4) as *mut c_int) = sr;
}

pub unsafe fn frame_best_effort_timestamp(frame: *const c_void) -> i64 {
    *(frame.cast::<u8>().add(0x130) as *const i64)
}

pub unsafe fn frame_ch_layout(frame: *const c_void) -> AVChannelLayout {
    *(frame.cast::<u8>().add(0x180) as *const AVChannelLayout)
}

pub unsafe fn frame_set_ch_layout(frame: *mut c_void, layout: AVChannelLayout) {
    *(frame.cast::<u8>().add(0x180) as *mut AVChannelLayout) = layout;
}

pub struct Ffmpeg {
    _libs: Vec<Library>,
    // avutil
    pub av_log_set_level: unsafe extern "C" fn(c_int),
    pub av_frame_alloc: unsafe extern "C" fn() -> *mut c_void,
    pub av_frame_free: unsafe extern "C" fn(*mut *mut c_void),
    pub av_frame_get_buffer: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    pub av_rescale_q: unsafe extern "C" fn(i64, AVRational, AVRational) -> i64,
    pub av_opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    pub av_dict_set:
        unsafe extern "C" fn(*mut *mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    pub av_dict_free: unsafe extern "C" fn(*mut *mut c_void),
    pub av_channel_layout_default: unsafe extern "C" fn(*mut AVChannelLayout, c_int),
    pub av_get_sample_fmt_name: unsafe extern "C" fn(c_int) -> *const c_char,
    pub av_sample_fmt_is_planar: unsafe extern "C" fn(c_int) -> c_int,
    pub av_pix_fmt_desc_get: unsafe extern "C" fn(c_int) -> *const c_void,
    pub av_strdup: unsafe extern "C" fn(*const c_char) -> *mut c_char,
    pub av_strerror: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,
    // avcodec
    pub avcodec_configuration: unsafe extern "C" fn() -> *const c_char,
    pub avcodec_license: unsafe extern "C" fn() -> *const c_char,
    pub avcodec_get_name: unsafe extern "C" fn(u32) -> *const c_char,
    pub avcodec_find_decoder: unsafe extern "C" fn(u32) -> *const c_void,
    pub avcodec_find_encoder_by_name: unsafe extern "C" fn(*const c_char) -> *const c_void,
    pub av_codec_is_encoder: unsafe extern "C" fn(*const c_void) -> c_int,
    pub av_codec_is_decoder: unsafe extern "C" fn(*const c_void) -> c_int,
    pub avcodec_alloc_context3: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub avcodec_free_context: unsafe extern "C" fn(*mut *mut c_void),
    pub avcodec_parameters_alloc: unsafe extern "C" fn() -> *mut c_void,
    pub avcodec_parameters_free: unsafe extern "C" fn(*mut *mut c_void),
    pub avcodec_parameters_to_context: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    pub avcodec_parameters_from_context: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    pub avcodec_parameters_copy: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    pub avcodec_open2:
        unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    pub avcodec_send_packet: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    pub avcodec_receive_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub avcodec_flush_buffers: unsafe extern "C" fn(*mut c_void),
    pub avcodec_send_frame: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    pub avcodec_receive_packet: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub av_init_packet: unsafe extern "C" fn(*mut c_void),
    pub av_packet_unref: unsafe extern "C" fn(*mut c_void),
    pub av_packet_rescale_ts: unsafe extern "C" fn(*mut c_void, AVRational, AVRational),
    // avformat
    pub avformat_open_input: unsafe extern "C" fn(
        *mut *mut c_void,
        *const c_char,
        *const c_void,
        *mut *mut c_void,
    ) -> c_int,
    pub avformat_find_stream_info: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    pub avformat_close_input: unsafe extern "C" fn(*mut *mut c_void),
    pub av_find_best_stream: unsafe extern "C" fn(
        *mut c_void,
        c_int,
        c_int,
        c_int,
        *mut *const c_void,
        c_int,
    ) -> c_int,
    pub av_read_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub av_seek_frame:
        unsafe extern "C" fn(*mut c_void, c_int, i64, c_int) -> c_int,
    pub avformat_alloc_output_context2: unsafe extern "C" fn(
        *mut *mut c_void,
        *const c_void,
        *const c_char,
        *const c_char,
    ) -> c_int,
    pub avformat_free_context: unsafe extern "C" fn(*mut c_void),
    pub avformat_new_stream: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void,
    pub avio_open: unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int) -> c_int,
    pub avio_close: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub avformat_write_header: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    pub av_interleaved_write_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub av_write_trailer: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub av_find_input_format: unsafe extern "C" fn(*const c_char) -> *const c_void,
    // avfilter
    pub avfilter_graph_alloc: unsafe extern "C" fn() -> *mut c_void,
    pub avfilter_graph_free: unsafe extern "C" fn(*mut *mut c_void),
    pub avfilter_get_by_name: unsafe extern "C" fn(*const c_char) -> *const c_void,
    pub avfilter_graph_create_filter: unsafe extern "C" fn(
        *mut *mut c_void,
        *const c_void,
        *const c_char,
        *const c_char,
        *mut c_void,
        *mut c_void,
    ) -> c_int,
    pub avfilter_graph_parse_ptr: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *mut *mut AVFilterInOut,
        *mut *mut AVFilterInOut,
        *mut c_void,
    ) -> c_int,
    pub avfilter_graph_config: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub avfilter_graph_get_filter: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    pub avfilter_inout_alloc: unsafe extern "C" fn() -> *mut AVFilterInOut,
    pub avfilter_inout_free: unsafe extern "C" fn(*mut *mut AVFilterInOut),
    pub av_buffersrc_add_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub av_buffersink_get_samples: unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int,
    // avdevice (optional on macOS where ScreenCaptureKit is used directly)
    pub avdevice_register_all: Option<unsafe extern "C" fn()>,
    // swscale
    pub sws_alloc_context: unsafe extern "C" fn() -> *mut c_void,
    pub sws_init_context:
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int,
    pub sws_getContext: unsafe extern "C" fn(
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        *mut c_void,
        *mut c_void,
        *const f64,
    ) -> *mut c_void,
    pub sws_scale: unsafe extern "C" fn(
        *mut c_void,
        *const *const u8,
        *const c_int,
        c_int,
        c_int,
        *const *mut u8,
        *const c_int,
    ) -> c_int,
    pub sws_scale_frame: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> c_int,
    pub sws_freeContext: unsafe extern "C" fn(*mut c_void),
}

// Safety: FFmpeg function pointers and Library handles are immutable once loaded.
unsafe impl Send for Ffmpeg {}
unsafe impl Sync for Ffmpeg {}

static FFMPEG_INSTANCE: OnceLock<Result<Ffmpeg, String>> = OnceLock::new();

impl Ffmpeg {
    pub fn get() -> Result<&'static Ffmpeg> {
        let res = FFMPEG_INSTANCE.get_or_init(|| Self::load().map_err(|e| e.to_string()));
        match res {
            Ok(ff) => Ok(ff),
            Err(msg) => Err(anyhow!("{msg}")),
        }
    }

    fn candidate_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Ok(env_dir) = std::env::var("STAGECUT_FFMPEG_DIR") {
            let p = PathBuf::from(env_dir);
            if p.is_dir() {
                dirs.push(p);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                dirs.push(dir.to_path_buf());
                dirs.push(dir.join("lib"));
                if let Some(parent) = dir.parent() {
                    dirs.push(parent.join("lib"));
                    let platform_dir = runtime_platform_dir_name();
                    if let Some(root) = parent.parent() {
                        dirs.push(root.join("runtime").join(platform_dir));
                        dirs.push(root.join("runtime").join(platform_dir).join("lib"));
                    }
                    dirs.push(parent.join("runtime").join(platform_dir));
                    dirs.push(parent.join("runtime").join(platform_dir).join("lib"));
                }
            }
        }
        dirs
    }

    fn load_lib(name: &str, dirs: &[PathBuf]) -> Result<Library> {
        for d in dirs {
            let p = d.join(name);
            if p.is_file() {
                unsafe {
                    if let Ok(lib) = Library::new(&p) {
                        return Ok(lib);
                    }
                }
            }
        }
        unsafe {
            Library::new(name).map_err(|e| {
                anyhow!(
                    "Failed to load FFmpeg shared library '{name}': {e}. \
                     Place replaceable FFmpeg 8.1 shared libraries next to stagecut or set STAGECUT_FFMPEG_DIR."
                )
            })
        }
    }

    fn try_load_optional(name: &str, dirs: &[PathBuf]) -> Option<Library> {
        for d in dirs {
            let p = d.join(name);
            if p.is_file() {
                unsafe {
                    if let Ok(lib) = Library::new(&p) {
                        return Some(lib);
                    }
                }
            }
        }
        unsafe { Library::new(name).ok() }
    }

    fn load() -> Result<Self> {
        let dirs = Self::candidate_dirs();

        // Pre-load transitive runtime libraries on Windows so DLL resolution succeeds
        // even when STAGECUT_FFMPEG_DIR or a sibling runtime folder is used.
        let mut libs: Vec<Library> = Vec::new();
        #[cfg(windows)]
        {
            for dep in ["libwinpthread-1.dll", "libopus-0.dll"] {
                if let Some(l) = Self::try_load_optional(dep, &dirs) {
                    libs.push(l);
                }
            }
        }

        let (util_name, swr_name, sws_name, codec_name, fmt_name, filt_name, dev_name) =
            platform_lib_names();

        let avutil = Self::load_lib(util_name, &dirs)?;
        if let Some(swr) = Self::try_load_optional(swr_name, &dirs) {
            libs.push(swr);
        }
        let swscale = Self::load_lib(sws_name, &dirs)?;
        let avcodec = Self::load_lib(codec_name, &dirs)?;
        let avformat = Self::load_lib(fmt_name, &dirs)?;
        let avfilter = Self::load_lib(filt_name, &dirs)?;
        let avdevice = Self::try_load_optional(dev_name, &dirs);

        // Verify FFmpeg 8.1.x ABI major versions before dereferencing any C struct layout.
        verify_lib_major(&avutil, b"avutil_version\0", "libavutil", EXPECTED_AVUTIL_MAJOR)?;
        verify_lib_major(&swscale, b"swscale_version\0", "libswscale", EXPECTED_SWSCALE_MAJOR)?;
        verify_lib_major(&avcodec, b"avcodec_version\0", "libavcodec", EXPECTED_AVCODEC_MAJOR)?;
        verify_lib_major(&avformat, b"avformat_version\0", "libavformat", EXPECTED_AVFORMAT_MAJOR)?;
        verify_lib_major(&avfilter, b"avfilter_version\0", "libavfilter", EXPECTED_AVFILTER_MAJOR)?;

        macro_rules! sym {
            ($lib:expr, $name:literal, $ty:ty) => {{
                let s: libloading::Symbol<$ty> = unsafe {
                    $lib.get($name)
                        .map_err(|e| anyhow!("Missing FFmpeg symbol {}: {e}", std::str::from_utf8($name).unwrap_or("?")))?
                };
                *s
            }};
        }

        let avdevice_register_all = avdevice.as_ref().and_then(|lib| unsafe {
            lib.get::<unsafe extern "C" fn()>(b"avdevice_register_all\0")
                .ok()
                .map(|s| *s)
        });

        let ff = Self {
            av_log_set_level: sym!(avutil, b"av_log_set_level\0", unsafe extern "C" fn(c_int)),
            av_frame_alloc: sym!(avutil, b"av_frame_alloc\0", unsafe extern "C" fn() -> *mut c_void),
            av_frame_free: sym!(avutil, b"av_frame_free\0", unsafe extern "C" fn(*mut *mut c_void)),
            av_frame_get_buffer: sym!(avutil, b"av_frame_get_buffer\0", unsafe extern "C" fn(*mut c_void, c_int) -> c_int),
            av_rescale_q: sym!(avutil, b"av_rescale_q\0", unsafe extern "C" fn(i64, AVRational, AVRational) -> i64),
            av_opt_set_int: sym!(avutil, b"av_opt_set_int\0", unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int),
            av_dict_set: sym!(avutil, b"av_dict_set\0", unsafe extern "C" fn(*mut *mut c_void, *const c_char, *const c_char, c_int) -> c_int),
            av_dict_free: sym!(avutil, b"av_dict_free\0", unsafe extern "C" fn(*mut *mut c_void)),
            av_channel_layout_default: sym!(avutil, b"av_channel_layout_default\0", unsafe extern "C" fn(*mut AVChannelLayout, c_int)),
            av_get_sample_fmt_name: sym!(avutil, b"av_get_sample_fmt_name\0", unsafe extern "C" fn(c_int) -> *const c_char),
            av_sample_fmt_is_planar: sym!(avutil, b"av_sample_fmt_is_planar\0", unsafe extern "C" fn(c_int) -> c_int),
            av_pix_fmt_desc_get: sym!(avutil, b"av_pix_fmt_desc_get\0", unsafe extern "C" fn(c_int) -> *const c_void),
            av_strdup: sym!(avutil, b"av_strdup\0", unsafe extern "C" fn(*const c_char) -> *mut c_char),
            av_strerror: sym!(avutil, b"av_strerror\0", unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int),

            avcodec_configuration: sym!(avcodec, b"avcodec_configuration\0", unsafe extern "C" fn() -> *const c_char),
            avcodec_license: sym!(avcodec, b"avcodec_license\0", unsafe extern "C" fn() -> *const c_char),
            avcodec_get_name: sym!(avcodec, b"avcodec_get_name\0", unsafe extern "C" fn(u32) -> *const c_char),
            avcodec_find_decoder: sym!(avcodec, b"avcodec_find_decoder\0", unsafe extern "C" fn(u32) -> *const c_void),
            avcodec_find_encoder_by_name: sym!(avcodec, b"avcodec_find_encoder_by_name\0", unsafe extern "C" fn(*const c_char) -> *const c_void),
            av_codec_is_encoder: sym!(avcodec, b"av_codec_is_encoder\0", unsafe extern "C" fn(*const c_void) -> c_int),
            av_codec_is_decoder: sym!(avcodec, b"av_codec_is_decoder\0", unsafe extern "C" fn(*const c_void) -> c_int),
            avcodec_alloc_context3: sym!(avcodec, b"avcodec_alloc_context3\0", unsafe extern "C" fn(*const c_void) -> *mut c_void),
            avcodec_free_context: sym!(avcodec, b"avcodec_free_context\0", unsafe extern "C" fn(*mut *mut c_void)),
            avcodec_parameters_alloc: sym!(avcodec, b"avcodec_parameters_alloc\0", unsafe extern "C" fn() -> *mut c_void),
            avcodec_parameters_free: sym!(avcodec, b"avcodec_parameters_free\0", unsafe extern "C" fn(*mut *mut c_void)),
            avcodec_parameters_to_context: sym!(avcodec, b"avcodec_parameters_to_context\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int),
            avcodec_parameters_from_context: sym!(avcodec, b"avcodec_parameters_from_context\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int),
            avcodec_parameters_copy: sym!(avcodec, b"avcodec_parameters_copy\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int),
            avcodec_open2: sym!(avcodec, b"avcodec_open2\0", unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int),
            avcodec_send_packet: sym!(avcodec, b"avcodec_send_packet\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int),
            avcodec_receive_frame: sym!(avcodec, b"avcodec_receive_frame\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            avcodec_flush_buffers: sym!(avcodec, b"avcodec_flush_buffers\0", unsafe extern "C" fn(*mut c_void)),
            avcodec_send_frame: sym!(avcodec, b"avcodec_send_frame\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int),
            avcodec_receive_packet: sym!(avcodec, b"avcodec_receive_packet\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            av_init_packet: sym!(avcodec, b"av_init_packet\0", unsafe extern "C" fn(*mut c_void)),
            av_packet_unref: sym!(avcodec, b"av_packet_unref\0", unsafe extern "C" fn(*mut c_void)),
            av_packet_rescale_ts: sym!(avcodec, b"av_packet_rescale_ts\0", unsafe extern "C" fn(*mut c_void, AVRational, AVRational)),

            avformat_open_input: sym!(avformat, b"avformat_open_input\0", unsafe extern "C" fn(*mut *mut c_void, *const c_char, *const c_void, *mut *mut c_void) -> c_int),
            avformat_find_stream_info: sym!(avformat, b"avformat_find_stream_info\0", unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int),
            avformat_close_input: sym!(avformat, b"avformat_close_input\0", unsafe extern "C" fn(*mut *mut c_void)),
            av_find_best_stream: sym!(avformat, b"av_find_best_stream\0", unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, *mut *const c_void, c_int) -> c_int),
            av_read_frame: sym!(avformat, b"av_read_frame\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            av_seek_frame: sym!(avformat, b"av_seek_frame\0", unsafe extern "C" fn(*mut c_void, c_int, i64, c_int) -> c_int),
            avformat_alloc_output_context2: sym!(avformat, b"avformat_alloc_output_context2\0", unsafe extern "C" fn(*mut *mut c_void, *const c_void, *const c_char, *const c_char) -> c_int),
            avformat_free_context: sym!(avformat, b"avformat_free_context\0", unsafe extern "C" fn(*mut c_void)),
            avformat_new_stream: sym!(avformat, b"avformat_new_stream\0", unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void),
            avio_open: sym!(avformat, b"avio_open\0", unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int) -> c_int),
            avio_close: sym!(avformat, b"avio_close\0", unsafe extern "C" fn(*mut c_void) -> c_int),
            avformat_write_header: sym!(avformat, b"avformat_write_header\0", unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int),
            av_interleaved_write_frame: sym!(avformat, b"av_interleaved_write_frame\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            av_write_trailer: sym!(avformat, b"av_write_trailer\0", unsafe extern "C" fn(*mut c_void) -> c_int),
            av_find_input_format: sym!(avformat, b"av_find_input_format\0", unsafe extern "C" fn(*const c_char) -> *const c_void),

            avfilter_graph_alloc: sym!(avfilter, b"avfilter_graph_alloc\0", unsafe extern "C" fn() -> *mut c_void),
            avfilter_graph_free: sym!(avfilter, b"avfilter_graph_free\0", unsafe extern "C" fn(*mut *mut c_void)),
            avfilter_get_by_name: sym!(avfilter, b"avfilter_get_by_name\0", unsafe extern "C" fn(*const c_char) -> *const c_void),
            avfilter_graph_create_filter: sym!(avfilter, b"avfilter_graph_create_filter\0", unsafe extern "C" fn(*mut *mut c_void, *const c_void, *const c_char, *const c_char, *mut c_void, *mut c_void) -> c_int),
            avfilter_graph_parse_ptr: sym!(avfilter, b"avfilter_graph_parse_ptr\0", unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut AVFilterInOut, *mut *mut AVFilterInOut, *mut c_void) -> c_int),
            avfilter_graph_config: sym!(avfilter, b"avfilter_graph_config\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            avfilter_graph_get_filter: sym!(avfilter, b"avfilter_graph_get_filter\0", unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void),
            avfilter_inout_alloc: sym!(avfilter, b"avfilter_inout_alloc\0", unsafe extern "C" fn() -> *mut AVFilterInOut),
            avfilter_inout_free: sym!(avfilter, b"avfilter_inout_free\0", unsafe extern "C" fn(*mut *mut AVFilterInOut)),
            av_buffersrc_add_frame: sym!(avfilter, b"av_buffersrc_add_frame\0", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
            av_buffersink_get_samples: sym!(avfilter, b"av_buffersink_get_samples\0", unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int),

            avdevice_register_all,

            sws_alloc_context: sym!(swscale, b"sws_alloc_context\0", unsafe extern "C" fn() -> *mut c_void),
            sws_init_context: sym!(swscale, b"sws_init_context\0", unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int),
            sws_getContext: sym!(swscale, b"sws_getContext\0", unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_int, c_int, c_int, *mut c_void, *mut c_void, *const f64) -> *mut c_void),
            sws_scale: sym!(swscale, b"sws_scale\0", unsafe extern "C" fn(*mut c_void, *const *const u8, *const c_int, c_int, c_int, *const *mut u8, *const c_int) -> c_int),
            sws_scale_frame: sym!(swscale, b"sws_scale_frame\0", unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> c_int),
            sws_freeContext: sym!(swscale, b"sws_freeContext\0", unsafe extern "C" fn(*mut c_void)),

            _libs: {
                libs.push(avutil);
                libs.push(swscale);
                libs.push(avcodec);
                libs.push(avformat);
                libs.push(avfilter);
                if let Some(d) = avdevice {
                    libs.push(d);
                }
                libs
            },
        };

        unsafe {
            (ff.av_log_set_level)(AV_LOG_QUIET);
            if let Some(reg) = ff.avdevice_register_all {
                reg();
            }
        }
        Ok(ff)
    }

    pub fn configuration(&self) -> String {
        unsafe {
            let p = (self.avcodec_configuration)();
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn license(&self) -> String {
        unsafe {
            let p = (self.avcodec_license)();
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn codec_name(&self, codec_id: u32) -> String {
        unsafe {
            let p = (self.avcodec_get_name)(codec_id);
            if p.is_null() {
                "unknown".to_string()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn pix_fmt_name(&self, pix_fmt: c_int) -> String {
        unsafe {
            let desc = (self.av_pix_fmt_desc_get)(pix_fmt);
            if desc.is_null() {
                return String::new();
            }
            let name_ptr = *(desc as *const *const c_char);
            if name_ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn sample_fmt_name(&self, fmt: c_int) -> Option<String> {
        unsafe {
            let p = (self.av_get_sample_fmt_name)(fmt);
            if p.is_null() {
                None
            } else {
                Some(CStr::from_ptr(p).to_string_lossy().into_owned())
            }
        }
    }

    pub fn err_string(&self, code: c_int) -> String {
        let mut buf = [0u8; 256];
        unsafe {
            (self.av_strerror)(code, buf.as_mut_ptr() as *mut c_char, buf.len());
            CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned()
        }
    }

    pub fn check(&self, code: c_int, context: &str) -> Result<()> {
        if code < 0 {
            bail!("{context}: {}", self.err_string(code));
        }
        Ok(())
    }

    pub unsafe fn dict_set(&self, dict: &mut *mut c_void, key: &str, val: &str) -> Result<()> {
        let k = CString::new(key)?;
        let v = CString::new(val)?;
        let r = (self.av_dict_set)(dict, k.as_ptr(), v.as_ptr(), 0);
        self.check(r, key)
    }

    pub fn path_to_cstring(path: &Path) -> Result<CString> {
        let s = path
            .to_str()
            .ok_or_else(|| anyhow!("path contains invalid UTF-8 characters"))?;
        CString::new(clean_ffmpeg_path(s)).map_err(|e| anyhow!("path contains NUL byte: {e}"))
    }
}

/// Normalize a Windows path for FFmpeg's file protocol: strip the verbatim `\\?\`
/// prefix, and convert an extended UNC share (`\\?\UNC\server\share\...`) to a
/// standard `\\server\share\...` path so it is not mistaken for a relative path.
pub fn clean_ffmpeg_path(s: &str) -> String {
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(s);
    match stripped.strip_prefix("UNC\\") {
        Some(rest) => {
            let mut unc = String::with_capacity(rest.len() + 2);
            unc.push_str(r"\\");
            unc.push_str(rest);
            unc
        }
        None => stripped.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::clean_ffmpeg_path;

    #[test]
    fn normalizes_extended_windows_paths() {
        assert_eq!(
            clean_ffmpeg_path(r"\\?\C:\media\hero.mp4"),
            r"C:\media\hero.mp4"
        );
        assert_eq!(
            clean_ffmpeg_path(r"\\?\UNC\server\share\ref.mp4"),
            r"\\server\share\ref.mp4"
        );
        assert_eq!(clean_ffmpeg_path("/tmp/ref.mp4"), "/tmp/ref.mp4");
    }
}

fn platform_lib_names() -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    #[cfg(windows)]
    {
        (
            "avutil-60.dll",
            "swresample-6.dll",
            "swscale-9.dll",
            "avcodec-62.dll",
            "avformat-62.dll",
            "avfilter-11.dll",
            "avdevice-62.dll",
        )
    }
    #[cfg(target_os = "macos")]
    {
        (
            "libavutil.60.dylib",
            "libswresample.6.dylib",
            "libswscale.9.dylib",
            "libavcodec.62.dylib",
            "libavformat.62.dylib",
            "libavfilter.11.dylib",
            "libavdevice.62.dylib",
        )
    }
    #[cfg(target_os = "linux")]
    {
        (
            "libavutil.so.60",
            "libswresample.so.6",
            "libswscale.so.9",
            "libavcodec.so.62",
            "libavformat.so.62",
            "libavfilter.so.11",
            "libavdevice.so.62",
        )
    }
}

fn verify_lib_major(
    lib: &Library,
    version_symbol: &[u8],
    lib_label: &str,
    expected_major: u32,
) -> Result<()> {
    let ver_fn: libloading::Symbol<unsafe extern "C" fn() -> u32> = unsafe {
        lib.get(version_symbol)
            .map_err(|e| anyhow!("Missing {lib_label} version symbol: {e}"))?
    };
    let packed = unsafe { ver_fn() };
    let major = packed >> 16;
    let minor = (packed >> 8) & 0xff;
    let micro = packed & 0xff;
    if major != expected_major {
        bail!(
            "Incompatible {lib_label} ABI version {major}.{minor}.{micro} \
             (expected major {expected_major} from FFmpeg 8.1.x)"
        );
    }
    Ok(())
}

fn runtime_platform_dir_name() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "stagecut-windows-x64"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "stagecut-windows-arm64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "stagecut-linux-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "stagecut-linux-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "stagecut-macos-x64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "stagecut-macos-arm64"
    }
}

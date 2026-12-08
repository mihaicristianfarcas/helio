//! Encoding on Linux: FFmpeg's encoders -- NVENC (NVIDIA), VA-API (Intel,
//! AMD), else x264 in software, else OpenH264 -- configured for
//! streaming the way Sunshine configures them: no B-frames, an endless GOP,
//! a VBV of about one frame, SPS/PPS with every IDR.
//!
//! OpenH264 is the last resort, which Sunshine has not: Fedora's FFmpeg
//! (`ffmpeg-free`) leaves x264 out for its patents and carries Cisco's
//! OpenH264 instead, and Fedora's Mesa encodes no H.264 through VA-API
//! either, so on a stock Fedora it is the one H.264 encoder there is. It
//! is held to the bitrate on a picture of ordinary detail (20.0 Mbps at
//! 20, 5.0 at 5, 1080p60 on a six-core Arm VM) and not on noise over most
//! of the frame (164 Mbps at 20, whatever the highest QP asked for), and it
//! adds IDRs of its own at scene changes, which FFmpeg has no option to
//! turn off.
//!
//! Images come in as BGRX or RGBX at the screen's size; swscale turns them into the
//! encoder's 4:2:0 (BT.709, limited range) at the stream's size, scaled to
//! fit and letterboxed ([`fit`]); or 4:4:4 (YUV444P) for a client that asks,
//! where NVENC or x264 encodes (VA-API encoders take 4:2:0 only). Encoding is synchronous: a frame is out by
//! the time `submit` returns, so nothing is ever in flight, and there is no
//! reference invalidation (a loss costs an IDR).

use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use ffmpeg_sys_next as ff;

use crate::{Codec, EncodeError, EncodedFrame, EncoderConfig, FrameKind};

/// Maximum parallel bands for 1:1 RGB→YUV conversion. Measured at 3024×1890
/// BGR0→NV12 on an 8-thread Ryzen 3 5300U, single-threaded `sws_scale` took
/// 16.0 ms/frame (capping VA-API HEVC to ~25–29 fps); splitting into even-row
/// bands removes that CPU bottleneck, and the bands give the picture one
/// pass would (see [`SWS_AREA`]).
const MAX_SWS_BANDS: usize = 6;
/// Minimum height before splitting conversion across worker threads.
const MIN_PARALLEL_HEIGHT: u32 = 480;

/// The fewest slices OpenH264 gets: it threads by slice, so one slice is one
/// core however many threads it is given. Four take 1080p60 at 20 Mbps from
/// 94 to 212 fps on a six-core Arm VM, at the same bitrate (19.8 Mbps). As
/// Sunshine gives a software encoder at least `min_threads` slices
/// (`video.cpp`).
const OPENH264_SLICES: i32 = 4;

/// An image to encode: 4 bytes a pixel, `stride` bytes a row.
pub struct Image<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    /// Red first (RGBX) rather than blue (BGRX).
    pub rgb: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Vaapi,
    Nvenc,
    /// x264.
    Software,
    /// Cisco's OpenH264, H.264 at 4:2:0 only.
    OpenH264,
}

impl Backend {
    fn encoder_name(self, codec: Codec) -> &'static CStr {
        match (self, codec) {
            (Backend::Vaapi, Codec::H264) => c"h264_vaapi",
            (Backend::Vaapi, Codec::Hevc) => c"hevc_vaapi",
            (Backend::Vaapi, Codec::Av1) => c"av1_vaapi",
            (Backend::Nvenc, Codec::H264) => c"h264_nvenc",
            (Backend::Nvenc, Codec::Hevc) => c"hevc_nvenc",
            (Backend::Nvenc, Codec::Av1) => c"av1_nvenc",
            (Backend::Software, Codec::H264) => c"libx264",
            (Backend::Software, Codec::Hevc) => c"libx265",
            (Backend::Software, Codec::Av1) => c"libsvtav1",
            (Backend::OpenH264, _) => c"libopenh264",
        }
    }
}

/// Where the picture goes in a `dw`x`dh` frame: `sw`x`sh` scaled to fit,
/// centred, on even pixels (4:2:0). (x, y, w, h).
pub fn fit(sw: u32, sh: u32, dw: u32, dh: u32) -> (u32, u32, u32, u32) {
    if sw == 0 || sh == 0 {
        return (0, 0, dw, dh);
    }
    let (w, h) = if sw as u64 * dh as u64 > sh as u64 * dw as u64 {
        (dw, (sh as u64 * dw as u64 / sw as u64) as u32)
    } else {
        ((sw as u64 * dh as u64 / sh as u64) as u32, dh)
    };
    let (w, h) = ((w & !1).max(2), (h & !1).max(2));
    (((dw - w) / 2) & !1, ((dh - h) / 2) & !1, w, h)
}

fn err(what: &str, status: i32) -> EncodeError {
    let mut buf = [0 as std::ffi::c_char; 128];
    unsafe {
        ff::av_strerror(status, buf.as_mut_ptr(), buf.len());
    }
    let msg = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    EncodeError::Unsupported(format!("{what}: {msg} ({status})"))
}

/// AVERROR(EAGAIN) with Linux's EAGAIN.
const EAGAIN: i32 = -11;

/// swscale's `SWS_BILINEAR`: a `#define` up to FFmpeg 7, a member of `enum
/// SwsFlags` from FFmpeg 8 (Ubuntu 26.04's), so the bindings name it
/// differently; it is 2 in both. For a picture swscale also scales.
const SWS_BILINEAR: i32 = 2;

/// swscale's `SWS_AREA` and `SWS_BITEXACT` (named as [`SWS_BILINEAR`] is),
/// together for a picture kept at its size: each 4:2:0 chroma sample is the
/// mean of the 2x2 pixels it covers, so a band needs no row of the next one,
/// and every row is rounded alike, so the bands give byte for byte what one
/// pass gives (the test
/// `a_picture_converted_in_bands_is_the_one_converted_whole`). Each looks
/// removable, is not. `SWS_BILINEAR` widens its filter as it halves the
/// chroma and reads a row across each seam. Without `SWS_BITEXACT`, x86's
/// swscale works the last rows of a context out in its C code, which rounds
/// otherwise than its SIMD does. Measured with Ubuntu 24.04's FFmpeg 6.1
/// (libswscale 7.5.100) on a Ryzen 3 5300U: in four bands of a 640x480
/// picture of fine diagonal detail, bilinear left the two chroma rows
/// beside each seam up to 14 levels off, area alone a band's last chroma
/// row 1 level off in places, both together nothing; one 3024x1890 BGR0 to
/// YUV420P conversion on one core (median of 40) took 15.49 ms with
/// bilinear, 15.29 ms with area, 15.33 ms with both, and 19.23 ms with
/// `SWS_ACCURATE_RND` (which evens the rounding too) in place of
/// `SWS_BITEXACT`.
const SWS_AREA: i32 = 1 << 5;

/// swscale's `SWS_BITEXACT`: see [`SWS_AREA`].
const SWS_BITEXACT: i32 = 1 << 19;

/// Divide an even height `h` into up to `max_bands` horizontal strips whose
/// top and height are even (so 4:2:0 chroma rows never split across strips).
fn band_ranges(h: u32, max_bands: usize) -> Vec<(usize, usize)> {
    let pairs = (h as usize) / 2;
    let bands = max_bands.max(1).min(pairs.max(1));
    let mut out = Vec::with_capacity(bands);
    for i in 0..bands {
        let p0 = (pairs * i) / bands;
        let p1 = (pairs * (i + 1)) / bands;
        if p1 > p0 {
            out.push((p0 * 2, (p1 - p0) * 2));
        }
    }
    out
}

/// One horizontal strip's `SwsContext` and row range for 1:1 parallel
/// RGB→YUV conversion.
struct SwsBand {
    ctx: *mut ff::SwsContext,
    y0: usize,
    height: usize,
}

/// Raw pointers passed to `SwsPool` workers for a single frame's bands.
#[derive(Clone, Copy)]
struct BandTask {
    sws: usize,
    src: usize,
    src_stride: i32,
    dst: [usize; 4],
    dst_strides: [i32; 4],
    height: i32,
}

struct PoolState {
    generation: u64,
    stop: bool,
    tasks: Vec<BandTask>,
    remaining: usize,
}

/// Persistent named worker pool for parallel `sws_scale` strips. Spawned
/// lazily on the first multi-band frame so `FfmpegEncoder::probe()` creates
/// no threads.
struct SwsPool {
    shared: Arc<(Mutex<PoolState>, Condvar, Condvar)>,
    workers: Vec<JoinHandle<()>>,
}

impl SwsPool {
    fn new(worker_count: usize) -> SwsPool {
        let shared = Arc::new((
            Mutex::new(PoolState {
                generation: 0,
                stop: false,
                tasks: Vec::new(),
                remaining: 0,
            }),
            Condvar::new(),
            Condvar::new(),
        ));
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            // A worker's task is the one at its place among the workers that
            // started: with the loop's count, a thread that failed to start
            // would leave its band to nobody, and `run` hands out only as
            // many tasks as there are workers.
            let idx = workers.len();
            let shared = shared.clone();
            let handle = std::thread::Builder::new()
                .name(format!("sws-{}", idx + 1))
                .spawn(move || {
                    let mut seen = 0u64;
                    loop {
                        let task = {
                            let mut guard = shared.0.lock().unwrap();
                            while !guard.stop && guard.generation == seen {
                                guard = shared.1.wait(guard).unwrap();
                            }
                            if guard.stop {
                                return;
                            }
                            seen = guard.generation;
                            guard.tasks.get(idx).copied()
                        };
                        if let Some(t) = task {
                            // SAFETY: The encoder thread blocks on `done` below
                            // until every worker finishes, so the SwsContext and
                            // source/destination buffers stay valid and disjoint
                            // across strips for the duration of `sws_scale`.
                            unsafe {
                                run_band(t);
                            }
                        }
                        let mut guard = shared.0.lock().unwrap();
                        guard.remaining -= 1;
                        if guard.remaining == 0 {
                            shared.2.notify_one();
                        }
                    }
                });
            if let Ok(h) = handle {
                workers.push(h);
            }
        }
        SwsPool { shared, workers }
    }

    /// Run `tasks[0]` on the calling thread and `tasks[1..]` on the workers,
    /// waiting until every strip completes.
    ///
    /// # Safety
    /// Every `BandTask`'s `sws`, `src`, and `dst` pointers must remain valid
    /// and write to disjoint row ranges until this call returns.
    unsafe fn run(&self, tasks: &[BandTask]) {
        if tasks.is_empty() {
            return;
        }
        let worker_tasks = &tasks[1..];
        let dispatched = worker_tasks.len().min(self.workers.len());
        if dispatched > 0 {
            let mut guard = self.shared.0.lock().unwrap();
            guard.tasks.clear();
            guard.tasks.extend_from_slice(&worker_tasks[..dispatched]);
            guard.remaining = self.workers.len();
            guard.generation += 1;
            self.shared.1.notify_all();
        }
        // SAFETY: caller guarantees pointer validity and disjoint strips.
        unsafe {
            run_band(tasks[0]);
            for &extra in &worker_tasks[dispatched..] {
                run_band(extra);
            }
        }
        if dispatched > 0 {
            let mut guard = self.shared.0.lock().unwrap();
            while guard.remaining > 0 {
                guard = self.shared.2.wait(guard).unwrap();
            }
        }
    }
}

impl Drop for SwsPool {
    fn drop(&mut self) {
        {
            let mut guard = self.shared.0.lock().unwrap();
            guard.stop = true;
            self.shared.1.notify_all();
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

unsafe fn run_band(t: BandTask) {
    let src = [
        t.src as *const u8,
        std::ptr::null(),
        std::ptr::null(),
        std::ptr::null(),
    ];
    let src_strides = [t.src_stride, 0, 0, 0];
    let dst = [
        t.dst[0] as *mut u8,
        t.dst[1] as *mut u8,
        t.dst[2] as *mut u8,
        t.dst[3] as *mut u8,
    ];
    // SAFETY: Caller ensures `sws`, `src`, and `dst` are valid for `t.height` rows.
    unsafe {
        ff::sws_scale(
            t.sws as *mut ff::SwsContext,
            src.as_ptr(),
            src_strides.as_ptr(),
            0,
            t.height,
            dst.as_ptr(),
            t.dst_strides.as_ptr(),
        );
    }
}

pub struct FfmpegEncoder {
    ctx: *mut ff::AVCodecContext,
    backend: Backend,
    config: EncoderConfig,
    /// The encoder's input in system memory (NV12 or YUV420P), letterboxed.
    frame: *mut ff::AVFrame,
    sw_format: ff::AVPixelFormat,
    /// VA-API: the surface it is uploaded to.
    hw_frame: *mut ff::AVFrame,
    /// Lightweight ref wrapper passed to `avcodec_send_frame`, so repeat
    /// frames can reuse `hw_frame`/`frame` with fresh `pts` and `pict_type`.
    send_frame: *mut ff::AVFrame,
    /// Whether `frame` (and `hw_frame` for VA-API) holds a valid picture.
    has_frame: bool,
    packet: *mut ff::AVPacket,
    sws: *mut ff::SwsContext,
    /// Per-strip contexts for 1:1 parallel conversion (empty when scaled).
    sws_bands: Vec<SwsBand>,
    sws_pool: Option<SwsPool>,
    /// The source size and order `sws`/`sws_bands` were made for.
    sws_for: (u32, u32, bool),
    out: VecDeque<EncodedFrame>,
    /// A bitrate change this backend cannot make while encoding, told once.
    told_fixed_rate: bool,
}

// SAFETY: used by one thread at a time; FFmpeg keeps no thread affinity.
unsafe impl Send for FfmpegEncoder {}

impl FfmpegEncoder {
    /// The first of NVENC, VA-API and software that opens for `config`.
    pub fn new(config: EncoderConfig) -> Result<FfmpegEncoder, EncodeError> {
        // FFmpeg's own messages: none while backends are tried (the ones
        // missing say so on stderr), then warnings and errors only (not
        // x264's statistics at the end of each session).
        unsafe { ff::av_log_set_level(ff::AV_LOG_QUIET) };
        let found = FfmpegEncoder::first(config);
        unsafe { ff::av_log_set_level(ff::AV_LOG_WARNING) };
        found
    }

    fn first(config: EncoderConfig) -> Result<FfmpegEncoder, EncodeError> {
        let mut last = EncodeError::Unsupported(format!("no {} encoder", config.codec.name()));
        // Try NVENC before VA-API: on NVIDIA Linux, HEVC and H.264 sessions
        // open NVENC directly without probing VA-API (which cannot encode
        // through nvidia-vaapi-driver) on every session start. On Intel and
        // AMD machines, NVENC fails immediately and falls through to VA-API.
        for backend in [
            Backend::Nvenc,
            Backend::Vaapi,
            Backend::Software,
            Backend::OpenH264,
        ] {
            let software = matches!(backend, Backend::Software | Backend::OpenH264);
            if software && config.codec != Codec::H264 {
                // x265 and SVT-AV1 cannot keep up in real time on most
                // machines; H.264 is offered instead.
                continue;
            }
            match FfmpegEncoder::with(backend, config) {
                Ok(e) => return Ok(e),
                Err(e) => {
                    tracing::debug!(?backend, codec = config.codec.name(), error = %e, "encoder not available");
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// Whether something here encodes `codec` at 4:4:4.
    pub fn probe_yuv444(codec: Codec) -> bool {
        let config = EncoderConfig {
            codec,
            width: 1280,
            height: 720,
            fps_mhz: 60_000,
            bitrate_bps: 10_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: true,
        };
        FfmpegEncoder::new(config).is_ok()
    }

    /// The codecs something here can encode, fastest backend first found.
    pub fn probe() -> Vec<(Codec, Backend)> {
        let mut found = Vec::new();
        for codec in [Codec::Hevc, Codec::H264, Codec::Av1] {
            let config = EncoderConfig {
                codec,
                width: 1280,
                height: 720,
                fps_mhz: 60_000,
                bitrate_bps: 10_000_000,
                preset: 1,
                two_pass: false,
                slices: 1,
                hdr: false,
                yuv444: false,
            };
            if let Ok(e) = FfmpegEncoder::new(config) {
                found.push((codec, e.backend));
            }
        }
        found
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn with(backend: Backend, config: EncoderConfig) -> Result<FfmpegEncoder, EncodeError> {
        unsafe {
            let codec =
                ff::avcodec_find_encoder_by_name(backend.encoder_name(config.codec).as_ptr());
            if codec.is_null() {
                return Err(EncodeError::Unsupported(format!(
                    "FFmpeg has no {:?}",
                    backend.encoder_name(config.codec)
                )));
            }
            let mut e = FfmpegEncoder {
                ctx: ff::avcodec_alloc_context3(codec),
                backend,
                config,
                frame: ff::av_frame_alloc(),
                sw_format: ff::AVPixelFormat::AV_PIX_FMT_NV12,
                hw_frame: ff::av_frame_alloc(),
                send_frame: ff::av_frame_alloc(),
                has_frame: false,
                packet: ff::av_packet_alloc(),
                sws: std::ptr::null_mut(),
                sws_bands: Vec::new(),
                sws_pool: None,
                sws_for: (0, 0, false),
                out: VecDeque::new(),
                told_fixed_rate: false,
            };
            if e.ctx.is_null()
                || e.frame.is_null()
                || e.hw_frame.is_null()
                || e.send_frame.is_null()
                || e.packet.is_null()
            {
                return Err(EncodeError::Unsupported("out of memory".into()));
            }
            let c = &mut *e.ctx;
            c.width = config.width as i32;
            c.height = config.height as i32;
            c.time_base = ff::AVRational {
                num: 1000,
                den: config.fps_mhz.max(1) as i32,
            };
            c.framerate = ff::AVRational {
                num: config.fps_mhz.max(1) as i32,
                den: 1000,
            };
            // Keyframes only when asked for (a loss, a new client).
            c.gop_size = i32::MAX;
            c.max_b_frames = 0;
            c.flags |= ff::AV_CODEC_FLAG_LOW_DELAY as i32;
            c.color_primaries = ff::AVColorPrimaries::AVCOL_PRI_BT709;
            c.color_trc = ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            c.colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
            c.color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
            if config.slices > 1 {
                c.slices = config.slices as i32;
            }
            e.apply_rate(config.bitrate_bps);
            e.sw_format = match (backend, config.yuv444) {
                (Backend::Vaapi, true) => {
                    return Err(EncodeError::Unsupported("4:4:4 through VA-API".into()));
                }
                (Backend::Vaapi, false) => {
                    e.attach_vaapi()?;
                    ff::AVPixelFormat::AV_PIX_FMT_NV12
                }
                (Backend::Nvenc, true) => {
                    (*e.ctx).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_YUV444P;
                    ff::AVPixelFormat::AV_PIX_FMT_YUV444P
                }
                (Backend::Nvenc, false) => {
                    (*e.ctx).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_NV12;
                    ff::AVPixelFormat::AV_PIX_FMT_NV12
                }
                (Backend::Software, yuv444) => {
                    let format = if yuv444 {
                        ff::AVPixelFormat::AV_PIX_FMT_YUV444P
                    } else {
                        ff::AVPixelFormat::AV_PIX_FMT_YUV420P
                    };
                    (*e.ctx).pix_fmt = format;
                    (*e.ctx).thread_count = 0;
                    format
                }
                (Backend::OpenH264, true) => {
                    return Err(EncodeError::Unsupported("4:4:4 through OpenH264".into()));
                }
                (Backend::OpenH264, false) => {
                    (*e.ctx).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_YUV420P;
                    (*e.ctx).slices = (config.slices as i32).max(OPENH264_SLICES);
                    (*e.ctx).thread_count = 0;
                    ff::AVPixelFormat::AV_PIX_FMT_YUV420P
                }
            };
            e.set_options();
            let status = ff::avcodec_open2(e.ctx, codec, std::ptr::null_mut());
            if status < 0 {
                return Err(err("avcodec_open2", status));
            }
            let f = &mut *e.frame;
            f.format = e.sw_format as i32;
            f.width = config.width as i32;
            f.height = config.height as i32;
            let status = ff::av_frame_get_buffer(e.frame, 0);
            if status < 0 {
                return Err(err("av_frame_get_buffer", status));
            }
            e.fill_black();
            tracing::info!(
                ?backend,
                codec = config.codec.name(),
                width = config.width,
                height = config.height,
                fps = config.fps_mhz as f64 / 1000.0,
                mbps = config.bitrate_bps / 1_000_000,
                yuv444 = config.yuv444,
                "encoder ready"
            );
            Ok(e)
        }
    }

    /// Bitrate and a VBV of a frame and a half.
    unsafe fn apply_rate(&mut self, bps: u32) {
        let c = unsafe { &mut *self.ctx };
        c.bit_rate = bps as i64;
        c.rc_max_rate = bps as i64;
        c.rc_buffer_size = (self.config.frame_bits(bps) as u64 * 3 / 2) as i32;
    }

    unsafe fn opt(&self, name: &CStr, value: &str) {
        let value = CString::new(value).unwrap();
        let status =
            unsafe { ff::av_opt_set((*self.ctx).priv_data, name.as_ptr(), value.as_ptr(), 0) };
        if status < 0 {
            tracing::debug!(option = ?name, value = ?value, status, "encoder option not taken");
        }
    }

    unsafe fn set_options(&self) {
        unsafe {
            match self.backend {
                Backend::Vaapi => {
                    self.opt(c"rc_mode", "CBR");
                    self.opt(c"async_depth", "1");
                    self.opt(c"idr_interval", "0");
                }
                Backend::Nvenc => {
                    let preset = format!("p{}", self.config.preset.clamp(1, 7));
                    self.opt(c"preset", &preset);
                    self.opt(c"tune", "ull");
                    self.opt(c"rc", "cbr");
                    self.opt(c"zerolatency", "1");
                    self.opt(c"delay", "0");
                    self.opt(c"forced-idr", "1");
                }
                Backend::Software => {
                    self.opt(c"preset", "superfast");
                    self.opt(c"tune", "zerolatency");
                    self.opt(c"forced-idr", "1");
                }
                // Never skipping a frame to stay under the bitrate: on noise
                // over most of the frame, skipping holds the rate (23 Mbps
                // of 20) by keeping 1 picture in 8. OpenH264's warning that
                // the rate needs skipping is true only of such pictures. An
                // IDR when a frame is marked I (`libopenh264enc.c`).
                Backend::OpenH264 => {
                    self.opt(c"rc_mode", "bitrate");
                    self.opt(c"allow_skip_frames", "0");
                }
            }
        }
    }

    /// VA-API: the device, and a pool of surfaces at the stream's size.
    unsafe fn attach_vaapi(&mut self) -> Result<(), EncodeError> {
        unsafe {
            let mut device: *mut ff::AVBufferRef = std::ptr::null_mut();
            let status = ff::av_hwdevice_ctx_create(
                &mut device,
                ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
            );
            if status < 0 {
                return Err(err("no VA-API device", status));
            }
            let mut frames = ff::av_hwframe_ctx_alloc(device);
            ff::av_buffer_unref(&mut device);
            if frames.is_null() {
                return Err(EncodeError::Unsupported("av_hwframe_ctx_alloc".into()));
            }
            let fc = &mut *((*frames).data as *mut ff::AVHWFramesContext);
            fc.format = ff::AVPixelFormat::AV_PIX_FMT_VAAPI;
            fc.sw_format = ff::AVPixelFormat::AV_PIX_FMT_NV12;
            fc.width = self.config.width as i32;
            fc.height = self.config.height as i32;
            fc.initial_pool_size = 4;
            let status = ff::av_hwframe_ctx_init(frames);
            if status < 0 {
                ff::av_buffer_unref(&mut frames);
                return Err(err("VA-API surfaces", status));
            }
            (*self.ctx).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_VAAPI;
            (*self.ctx).hw_frames_ctx = frames;
            Ok(())
        }
    }

    /// The letterbox bars: black (16, 128, 128).
    unsafe fn fill_black(&mut self) {
        unsafe {
            let f = &*self.frame;
            let h = f.height as usize;
            std::ptr::write_bytes(f.data[0], 16, f.linesize[0] as usize * h);
            let planes = if self.sw_format == ff::AVPixelFormat::AV_PIX_FMT_NV12 {
                1
            } else {
                2
            };
            let chroma_rows = if self.config.yuv444 { h } else { h.div_ceil(2) };
            for p in 1..=planes {
                std::ptr::write_bytes(f.data[p], 128, f.linesize[p] as usize * chroma_rows);
            }
        }
    }

    /// Create a BT.709 limited-range `SwsContext` for `sw`×`sh` → `dw`×`dh`.
    unsafe fn make_sws(
        &self,
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        rgb: bool,
    ) -> Result<*mut ff::SwsContext, EncodeError> {
        // SAFETY: Valid FFmpeg pixel formats and non-zero dimensions.
        unsafe {
            let ctx = ff::sws_getContext(
                sw as i32,
                sh as i32,
                if rgb {
                    ff::AVPixelFormat::AV_PIX_FMT_RGB0
                } else {
                    ff::AVPixelFormat::AV_PIX_FMT_BGR0
                },
                dw as i32,
                dh as i32,
                self.sw_format,
                if (sw, sh) == (dw, dh) {
                    SWS_AREA | SWS_BITEXACT
                } else {
                    SWS_BILINEAR
                },
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if ctx.is_null() {
                return Err(EncodeError::Unsupported(
                    "swscale cannot convert this".into(),
                ));
            }
            // Full-range RGB in, BT.709 limited range out.
            let bt709 = ff::sws_getCoefficients(ff::SWS_CS_ITU709);
            ff::sws_setColorspaceDetails(ctx, bt709, 1, bt709, 0, 0, 1 << 16, 1 << 16);
            Ok(ctx)
        }
    }

    unsafe fn free_sws(&mut self) {
        // SAFETY: Each context was allocated by `sws_getContext` or is null.
        unsafe {
            ff::sws_freeContext(self.sws);
            self.sws = std::ptr::null_mut();
            for band in self.sws_bands.drain(..) {
                ff::sws_freeContext(band.ctx);
            }
        }
    }

    /// Scale and convert `image` into the encoder's frame.
    unsafe fn convert(&mut self, image: &Image) -> Result<(), EncodeError> {
        unsafe {
            let (dw, dh) = (self.config.width, self.config.height);
            let (x, y, w, h) = fit(image.width, image.height, dw, dh);
            let unscaled = (x, y, w, h) == (0, 0, dw, dh)
                && image.width == dw
                && image.height == dh
                && dh >= MIN_PARALLEL_HEIGHT
                && dh % 2 == 0;
            let need_init = self.sws_for != (image.width, image.height, image.rgb)
                || (self.sws.is_null() && self.sws_bands.is_empty());
            if need_init {
                self.free_sws();
                let threads = if unscaled {
                    std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(1)
                        .clamp(1, MAX_SWS_BANDS)
                } else {
                    1
                };
                if unscaled && threads > 1 {
                    for (y0, bh) in band_ranges(dh, threads) {
                        let ctx = self.make_sws(dw, bh as u32, dw, bh as u32, image.rgb)?;
                        self.sws_bands.push(SwsBand {
                            ctx,
                            y0,
                            height: bh,
                        });
                    }
                    if self.sws_pool.is_none() && self.sws_bands.len() > 1 {
                        self.sws_pool = Some(SwsPool::new(self.sws_bands.len() - 1));
                    }
                } else {
                    self.sws = self.make_sws(image.width, image.height, w, h, image.rgb)?;
                }
                self.sws_for = (image.width, image.height, image.rgb);
                if (x, y, w, h) != (0, 0, dw, dh) {
                    tracing::info!(from = ?(image.width, image.height), to = ?(w, h), at = ?(x, y), "picture letterboxed");
                }
            }
            // The encoder may still hold the last one: a fresh buffer then
            // (with the bars copied along).
            let status = ff::av_frame_make_writable(self.frame);
            if status < 0 {
                return Err(err("av_frame_make_writable", status));
            }
            let f = &*self.frame;
            let nv12 = self.sw_format == ff::AVPixelFormat::AV_PIX_FMT_NV12;
            if !self.sws_bands.is_empty() {
                let mut tasks = Vec::with_capacity(self.sws_bands.len());
                for band in &self.sws_bands {
                    let y0 = band.y0;
                    let mut dst = [0usize; 4];
                    let mut dst_strides = [0i32; 4];
                    dst[0] = f.data[0].add(y0 * f.linesize[0] as usize) as usize;
                    dst_strides[0] = f.linesize[0];
                    if nv12 {
                        dst[1] = f.data[1].add((y0 / 2) * f.linesize[1] as usize) as usize;
                        dst_strides[1] = f.linesize[1];
                    } else if self.config.yuv444 {
                        for p in 1..3 {
                            dst[p] = f.data[p].add(y0 * f.linesize[p] as usize) as usize;
                            dst_strides[p] = f.linesize[p];
                        }
                    } else {
                        for p in 1..3 {
                            dst[p] = f.data[p].add((y0 / 2) * f.linesize[p] as usize) as usize;
                            dst_strides[p] = f.linesize[p];
                        }
                    }
                    tasks.push(BandTask {
                        sws: band.ctx as usize,
                        src: image.data.as_ptr().add(y0 * image.stride) as usize,
                        src_stride: image.stride as i32,
                        dst,
                        dst_strides,
                        height: band.height as i32,
                    });
                }
                if let Some(pool) = &self.sws_pool {
                    pool.run(&tasks);
                } else {
                    for t in tasks {
                        run_band(t);
                    }
                }
                return Ok(());
            }
            let mut dst: [*mut u8; 4] = [std::ptr::null_mut(); 4];
            let mut strides = [0i32; 4];
            dst[0] = f.data[0].add(y as usize * f.linesize[0] as usize + x as usize);
            strides[0] = f.linesize[0];
            if nv12 {
                dst[1] = f.data[1].add((y / 2) as usize * f.linesize[1] as usize + x as usize);
                strides[1] = f.linesize[1];
            } else if self.config.yuv444 {
                for p in 1..3 {
                    dst[p] = f.data[p].add(y as usize * f.linesize[p] as usize + x as usize);
                    strides[p] = f.linesize[p];
                }
            } else {
                for p in 1..3 {
                    dst[p] =
                        f.data[p].add((y / 2) as usize * f.linesize[p] as usize + (x / 2) as usize);
                    strides[p] = f.linesize[p];
                }
            }
            let src = [
                image.data.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            ];
            let src_strides = [image.stride as i32, 0, 0, 0];
            ff::sws_scale(
                self.sws,
                src.as_ptr(),
                src_strides.as_ptr(),
                0,
                image.height as i32,
                dst.as_ptr(),
                strides.as_ptr(),
            );
            Ok(())
        }
    }

    /// Encode `image` as frame `index`; what comes out waits in `next`.
    pub fn submit(
        &mut self,
        image: &Image,
        index: u64,
        force_idr: bool,
    ) -> Result<(), EncodeError> {
        unsafe {
            self.convert(image)?;
            if self.backend == Backend::Vaapi {
                ff::av_frame_unref(self.hw_frame);
                let status = ff::av_hwframe_get_buffer((*self.ctx).hw_frames_ctx, self.hw_frame, 0);
                if status < 0 {
                    return Err(err("VA-API surface", status));
                }
                let status = ff::av_hwframe_transfer_data(self.hw_frame, self.frame, 0);
                if status < 0 {
                    return Err(err("VA-API upload", status));
                }
            }
            self.has_frame = true;
            self.encode_cached(index, force_idr)
        }
    }

    /// Re-encode the last submitted frame without re-running `sws_scale` or
    /// re-uploading to VA-API.
    pub fn submit_repeat(&mut self, index: u64, force_idr: bool) -> Result<(), EncodeError> {
        if !self.has_frame {
            return Err(EncodeError::Unsupported("no frame to repeat".into()));
        }
        // SAFETY: `has_frame` guarantees `frame` (and `hw_frame` for VA-API) is populated.
        unsafe { self.encode_cached(index, force_idr) }
    }

    unsafe fn encode_cached(&mut self, index: u64, force_idr: bool) -> Result<(), EncodeError> {
        // SAFETY: `send_frame` and `cached` are valid allocated `AVFrame`s;
        // `av_frame_ref` shares the underlying buffer/VA surface without copy.
        unsafe {
            let cached = if self.backend == Backend::Vaapi {
                self.hw_frame
            } else {
                self.frame
            };
            ff::av_frame_unref(self.send_frame);
            let status = ff::av_frame_ref(self.send_frame, cached);
            if status < 0 {
                return Err(err("av_frame_ref", status));
            }
            (*self.send_frame).pts = index as i64;
            (*self.send_frame).pict_type = if force_idr {
                ff::AVPictureType::AV_PICTURE_TYPE_I
            } else {
                ff::AVPictureType::AV_PICTURE_TYPE_NONE
            };
            let status = ff::avcodec_send_frame(self.ctx, self.send_frame);
            ff::av_frame_unref(self.send_frame);
            if status < 0 {
                return Err(err("avcodec_send_frame", status));
            }
            loop {
                let status = ff::avcodec_receive_packet(self.ctx, self.packet);
                if status == EAGAIN || status == ff::AVERROR_EOF {
                    break;
                }
                if status < 0 {
                    return Err(err("avcodec_receive_packet", status));
                }
                let p = &*self.packet;
                let data = std::slice::from_raw_parts(p.data, p.size as usize).to_vec();
                let kind = if p.flags & ff::AV_PKT_FLAG_KEY != 0 {
                    FrameKind::Idr
                } else {
                    FrameKind::P
                };
                self.out.push_back(EncodedFrame {
                    data,
                    kind,
                    index: p.pts as u64,
                });
                ff::av_packet_unref(self.packet);
            }
            Ok(())
        }
    }

    /// The next frame encoded. Never waits: `submit` has done the work.
    pub fn next(&mut self, _timeout: Duration) -> Option<Result<EncodedFrame, EncodeError>> {
        self.out.pop_front().map(Ok)
    }

    pub fn in_flight(&self) -> usize {
        0
    }

    /// No long-term references here: nothing to do.
    pub fn acknowledge_through(&mut self, _index: u64) {}

    /// No reference invalidation: the caller sends an IDR.
    pub fn invalidate(&mut self, _first: u64, _last: u64) -> bool {
        false
    }

    /// x264 and NVENC take a new rate between frames; VA-API keeps the one
    /// it opened with, and so does OpenH264 (`libopenh264enc.c` reads it
    /// only then: asked for 5 Mbps at 20, it stays at 20).
    pub fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncodeError> {
        if matches!(self.backend, Backend::Vaapi | Backend::OpenH264) {
            if !self.told_fixed_rate {
                tracing::info!(
                    backend = ?self.backend,
                    mbps = bitrate_bps / 1_000_000,
                    "the encoder keeps its bitrate for the session"
                );
                self.told_fixed_rate = true;
            }
            return Ok(());
        }
        unsafe {
            self.apply_rate(bitrate_bps);
        }
        Ok(())
    }
}

impl Drop for FfmpegEncoder {
    fn drop(&mut self) {
        // Drop the worker pool first so no worker can still use a SwsContext.
        self.sws_pool = None;
        unsafe {
            self.free_sws();
            ff::av_packet_free(&mut self.packet);
            ff::av_frame_free(&mut self.send_frame);
            ff::av_frame_free(&mut self.hw_frame);
            ff::av_frame_free(&mut self.frame);
            ff::avcodec_free_context(&mut self.ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox() {
        assert_eq!(fit(1920, 1080, 1280, 720), (0, 0, 1280, 720));
        assert_eq!(fit(1920, 1080, 1280, 800), (0, 40, 1280, 720));
        assert_eq!(fit(1280, 1024, 1920, 1080), (284, 0, 1350, 1080));
        assert_eq!(fit(2560, 1600, 1920, 1080), (96, 0, 1728, 1080));
    }

    #[test]
    fn parallel_sws_bands_cover_height_on_even_rows() {
        for height in [480u32, 1080, 1890, 2160] {
            let bands = band_ranges(height, MAX_SWS_BANDS);
            assert_eq!(bands.first().unwrap().0, 0);
            let mut cursor = 0;
            for (y0, bh) in bands {
                assert_eq!(y0, cursor);
                assert_eq!(y0 % 2, 0);
                assert_eq!(bh % 2, 0);
                assert!(bh > 0);
                cursor += bh;
            }
            assert_eq!(cursor, height as usize);
        }
    }

    #[test]
    fn repeat_frame_encodes_without_reconverting() {
        let config = EncoderConfig {
            codec: Codec::H264,
            width: 640,
            height: 480,
            fps_mhz: 60_000,
            bitrate_bps: 4_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: false,
        };
        let Ok(mut e) = FfmpegEncoder::with(Backend::Software, config) else {
            eprintln!("no libx264 here; skipped");
            return;
        };
        assert!(e.submit_repeat(0, true).is_err());
        let px: Vec<u8> = (0..640 * 480)
            .flat_map(|p| [(p % 256) as u8, ((p / 640) % 256) as u8, 96, 0])
            .collect();
        e.submit(
            &Image {
                data: &px,
                width: 640,
                height: 480,
                stride: 640 * 4,
                rgb: false,
            },
            0,
            true,
        )
        .unwrap();
        let first = e.next(Duration::ZERO).unwrap().unwrap();
        assert_eq!(first.kind, FrameKind::Idr);
        e.submit_repeat(1, false).unwrap();
        let rep = e.next(Duration::ZERO).unwrap().unwrap();
        assert_eq!(rep.index, 1);
        assert_eq!(rep.kind, FrameKind::P);
    }

    /// The frame's planes, row by row, without the padding at each row's end.
    ///
    /// # Safety
    /// `e.frame` holds a picture of `w`×`h` in `e.sw_format`.
    unsafe fn planes(e: &FfmpegEncoder, w: u32, h: u32) -> Vec<Vec<u8>> {
        let (w, h) = (w as usize, h as usize);
        // SAFETY: the caller's; each row read is within the plane's lines.
        unsafe {
            let f = &*e.frame;
            let nv12 = e.sw_format == ff::AVPixelFormat::AV_PIX_FMT_NV12;
            let full = e.sw_format == ff::AVPixelFormat::AV_PIX_FMT_YUV444P;
            let mut out = Vec::new();
            for p in 0..if nv12 { 2 } else { 3 } {
                let (rows, bytes) = match p {
                    0 => (h, w),
                    _ if full => (h, w),
                    _ if nv12 => (h / 2, w),
                    _ => (h / 2, w / 2),
                };
                let mut plane = Vec::with_capacity(rows * bytes);
                for y in 0..rows {
                    let row = f.data[p].add(y * f.linesize[p] as usize);
                    plane.extend_from_slice(std::slice::from_raw_parts(row, bytes));
                }
                out.push(plane);
            }
            out
        }
    }

    /// Converted in bands, the picture is byte for byte what one pass over
    /// the whole of it gives: chroma rows go in pairs, no pair is split
    /// between two bands, and [`SWS_AREA`] with `SWS_BITEXACT` reads no row
    /// outside its pair and rounds every row alike.
    #[test]
    fn a_picture_converted_in_bands_is_the_one_converted_whole() {
        let (w, h) = (640u32, 480u32);
        let config = EncoderConfig {
            codec: Codec::H264,
            width: w,
            height: h,
            fps_mhz: 60_000,
            bitrate_bps: 4_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: false,
        };
        let Ok(mut e) = FfmpegEncoder::with(Backend::Software, config) else {
            eprintln!("no libx264 here; skipped");
            return;
        };
        // Detail in every direction, so a seam that changed a row would show.
        let px: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|p| {
                let (x, y) = (p % w as usize, p / w as usize);
                [(x * 3 + y * 5) as u8, (x ^ y) as u8, (y * 7) as u8, 0]
            })
            .collect();
        let image = Image {
            data: &px,
            width: w,
            height: h,
            stride: w as usize * 4,
            rgb: false,
        };
        // SAFETY: the frame was allocated for w×h; `px` outlives every call.
        unsafe {
            e.convert(&image).unwrap();
            if e.sws_bands.len() < 2 {
                eprintln!("one core: nothing converted in bands; skipped");
                return;
            }
            let banded = planes(&e, w, h);
            let whole = e.make_sws(w, h, w, h, false).unwrap();
            let f = &*e.frame;
            run_band(BandTask {
                sws: whole as usize,
                src: px.as_ptr() as usize,
                src_stride: (w * 4) as i32,
                dst: [
                    f.data[0] as usize,
                    f.data[1] as usize,
                    f.data[2] as usize,
                    f.data[3] as usize,
                ],
                dst_strides: [f.linesize[0], f.linesize[1], f.linesize[2], f.linesize[3]],
                height: h as i32,
            });
            ff::sws_freeContext(whole);
            assert!(
                planes(&e, w, h) == banded,
                "a band's seam changed the picture"
            );
        }
    }

    /// x264 encodes 4:4:4 for a client that asks (High 4:4:4 Predictive).
    #[test]
    fn software_h264_at_4_4_4() {
        let config = EncoderConfig {
            codec: Codec::H264,
            width: 640,
            height: 360,
            fps_mhz: 60_000,
            bitrate_bps: 4_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: true,
        };
        let Ok(mut e) = FfmpegEncoder::with(Backend::Software, config) else {
            eprintln!("no libx264 here; skipped");
            return;
        };
        let pixels = vec![0x80u8; 800 * 450 * 4];
        let image = Image {
            data: &pixels,
            width: 800,
            height: 450,
            stride: 800 * 4,
            rgb: false,
        };
        e.submit(&image, 0, true).unwrap();
        let frame = e.next(Duration::from_secs(1)).unwrap().unwrap();
        // The SPS (NAL type 7) says profile_idc 244: High 4:4:4 Predictive.
        let profile = frame
            .data
            .windows(5)
            .find(|w| w[..3] == [0, 0, 1] && w[3] & 0x1F == 7)
            .map(|w| w[4]);
        assert_eq!(profile, Some(244));
    }

    /// OpenH264 too, where FFmpeg has it and Cisco's library is installed
    /// (Fedora: `dnf install openh264`); 4:2:0 only.
    #[test]
    fn openh264_idr_on_demand_and_no_4_4_4() {
        let mut config = EncoderConfig {
            codec: Codec::H264,
            width: 640,
            height: 360,
            fps_mhz: 60_000,
            bitrate_bps: 4_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: true,
        };
        assert!(FfmpegEncoder::with(Backend::OpenH264, config).is_err());
        config.yuv444 = false;
        let Ok(mut e) = FfmpegEncoder::with(Backend::OpenH264, config) else {
            eprintln!("no libopenh264 here; skipped");
            return;
        };
        let (w, h) = (800u32, 600u32);
        let mut kinds = Vec::new();
        for i in 0..6u64 {
            let px: Vec<u8> = (0..w * h)
                .flat_map(|p| [(p % 256) as u8, (i * 40) as u8, 128, 0])
                .collect();
            e.submit(
                &Image {
                    data: &px,
                    width: w,
                    height: h,
                    stride: w as usize * 4,
                    rgb: false,
                },
                i,
                i == 0 || i == 4,
            )
            .unwrap();
            let f = e
                .next(Duration::ZERO)
                .expect("a frame for each picture")
                .unwrap();
            // SPS and PPS with every IDR, each picture cut into slices.
            let nals: Vec<u8> = f
                .data
                .windows(4)
                .filter(|w| w[..3] == [0, 0, 1])
                .map(|w| w[3] & 31)
                .collect();
            if f.kind == FrameKind::Idr {
                assert_eq!(nals[..3], [7, 8, 5]);
            }
            assert!(nals.len() >= OPENH264_SLICES as usize);
            kinds.push(f.kind);
        }
        use FrameKind::*;
        assert_eq!(kinds, [Idr, P, P, P, Idr, P]);
    }

    /// x264 turns a picture into an IDR, then P-frames, then an IDR on demand.
    #[test]
    fn software_h264_idr_on_demand() {
        let config = EncoderConfig {
            codec: Codec::H264,
            width: 640,
            height: 360,
            fps_mhz: 60_000,
            bitrate_bps: 4_000_000,
            preset: 1,
            two_pass: false,
            slices: 1,
            hdr: false,
            yuv444: false,
        };
        let Ok(mut e) = FfmpegEncoder::with(Backend::Software, config) else {
            eprintln!("no libx264 here; skipped");
            return;
        };
        let (w, h) = (800u32, 600u32);
        let mut kinds = Vec::new();
        for i in 0..6u64 {
            let px: Vec<u8> = (0..w * h)
                .flat_map(|p| [(p % 256) as u8, (i * 40) as u8, 128, 0])
                .collect();
            e.submit(
                &Image {
                    data: &px,
                    width: w,
                    height: h,
                    stride: w as usize * 4,
                    rgb: false,
                },
                i,
                i == 0 || i == 4,
            )
            .unwrap();
            let f = e
                .next(Duration::ZERO)
                .expect("a frame for each picture")
                .unwrap();
            assert_eq!(f.index, i);
            assert!(
                f.data.starts_with(&[0, 0, 0, 1]) || f.data.starts_with(&[0, 0, 1]),
                "Annex B"
            );
            kinds.push(f.kind);
        }
        use FrameKind::*;
        assert_eq!(kinds, [Idr, P, P, P, Idr, P]);
    }
}

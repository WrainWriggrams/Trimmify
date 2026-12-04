//! Decoding inside the app with ffmpeg's libraries, so playing and seeking start no process.
//! The libraries come with the "shared" ffmpeg builds. Without them the app runs ffmpeg.exe instead.
//! Offsets are those of the headers of exactly the versions named in `DLLS`.
use crate::{ffmpeg, setup};
use image::Frame;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, sync_channel},
    },
    time::{Duration, Instant},
};

type P = *mut c_void;
type Text = *const c_char;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
struct Ratio {
    num: c_int,
    den: c_int,
}

impl Ratio {
    fn f64(self) -> f64 {
        self.num as f64 / self.den.max(1) as f64
    }
}

/// In loading order: each needs the ones before it.
const DLLS: [&str; 6] =
    ["avutil-61.dll", "swresample-7.dll", "swscale-10.dll", "avcodec-63.dll", "avformat-63.dll", "avfilter-12.dll"];

macro_rules! api {
    ($($dll:literal { $(fn $name:ident($($t:ty),*) $(-> $r:ty)?;)* })*) => {
        struct Api { $($($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)*)* }
        impl Api {
            /// `find` gives the address of a function.
            unsafe fn new(find: impl Fn(&str, &CStr) -> Option<P>) -> Option<Self> {
                unsafe {
                    Some(Self { $($($name: std::mem::transmute::<P, unsafe extern "C" fn($($t),*) $(-> $r)?>(
                        find($dll, CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()).ok()?)?
                    ),)*)* })
                }
            }
        }
    };
}

api! {
    "avutil-61.dll" {
        fn av_log_set_level(c_int);
        fn av_frame_alloc() -> P;
        fn av_frame_free(*mut P);
        fn av_frame_unref(P);
        fn av_opt_set(P, Text, Text, c_int) -> c_int;
        fn av_opt_set_q(P, Text, Ratio, c_int) -> c_int;
        fn av_buffer_ref(P) -> P;
        fn av_hwdevice_find_type_by_name(Text) -> c_int;
        fn av_hwdevice_ctx_create(*mut P, c_int, Text, P, c_int) -> c_int;
        fn av_opt_find(P, Text, Text, c_int, c_int) -> P;
        fn av_get_pix_fmt_name(c_int) -> Text;
        fn av_free(P);
        fn av_channel_layout_default(P, c_int);
        fn av_channel_layout_describe(P, *mut c_char, usize) -> c_int;
    }
    "avcodec-63.dll" {
        fn av_packet_alloc() -> P;
        fn av_packet_free(*mut P);
        fn av_packet_unref(P);
        fn avcodec_find_decoder(c_int) -> P;
        fn avcodec_alloc_context3(P) -> P;
        fn avcodec_free_context(*mut P);
        fn avcodec_parameters_to_context(P, P) -> c_int;
        fn avcodec_open2(P, P, *mut P) -> c_int;
        fn avcodec_send_packet(P, P) -> c_int;
        fn avcodec_receive_frame(P, P) -> c_int;
        fn avcodec_flush_buffers(P);
    }
    "avformat-63.dll" {
        fn avformat_open_input(*mut P, Text, P, *mut P) -> c_int;
        fn avformat_find_stream_info(P, *mut P) -> c_int;
        fn avformat_close_input(*mut P);
        fn avformat_seek_file(P, c_int, i64, i64, i64, c_int) -> c_int;
        fn av_read_frame(P, P) -> c_int;
    }
    "avfilter-12.dll" {
        fn avfilter_get_by_name(Text) -> P;
        fn avfilter_graph_alloc() -> P;
        fn avfilter_graph_free(*mut P);
        fn avfilter_graph_alloc_filter(P, P, Text) -> P;
        fn avfilter_init_str(P, Text) -> c_int;
        fn av_buffersrc_parameters_alloc() -> P;
        fn av_buffersrc_parameters_set(P, P) -> c_int;
        fn avfilter_graph_segment_parse(P, Text, c_int, *mut P) -> c_int;
        fn avfilter_graph_segment_create_filters(P, c_int) -> c_int;
        fn avfilter_graph_segment_apply(P, c_int, *mut P, *mut P) -> c_int;
        fn avfilter_graph_segment_free(*mut P);
        fn avfilter_link(P, c_uint, P, c_uint) -> c_int;
        fn avfilter_graph_config(P, P) -> c_int;
        fn avfilter_inout_free(*mut P);
        fn av_buffersrc_add_frame_flags(P, P, c_int) -> c_int;
        fn av_buffersrc_close(P, i64, c_uint) -> c_int;
        fn av_buffersink_get_frame(P, P) -> c_int;
        fn av_buffersink_get_time_base(P) -> Ratio;
    }
}

unsafe fn get<T: Copy>(p: P, at: usize) -> T {
    unsafe { p.byte_add(at).cast::<T>().read() }
}

unsafe fn put<T>(p: P, at: usize, v: T) {
    unsafe { p.byte_add(at).cast::<T>().write(v) }
}

mod format_context {
    pub const NB_STREAMS: usize = 44;
    pub const STREAMS: usize = 48;
    pub const START_TIME: usize = 96;
}
mod stream {
    pub const CODECPAR: usize = 16;
    pub const TIME_BASE: usize = 32;
    pub const DISPOSITION: usize = 64;
    pub const DISCARD: usize = 68;
    pub const FRAME_RATE: usize = 88;
}
mod codecpar {
    pub const KIND: usize = 0;
    pub const ID: usize = 4;
    pub const SIDE_DATA: usize = 32;
    pub const NB_SIDE_DATA: usize = 40;
    pub const WIDTH: usize = 72;
    pub const HEIGHT: usize = 76;
}
mod side_data {
    pub const SIZE: usize = 24;
    pub const KIND: usize = 16;
}
mod packet {
    pub const PTS: usize = 8;
    pub const STREAM: usize = 36;
    pub const FLAGS: usize = 40;
}
mod frame {
    pub const DATA: usize = 0;
    pub const LINESIZE: usize = 64;
    pub const WIDTH: usize = 104;
    pub const HEIGHT: usize = 108;
    pub const SAMPLES: usize = 112;
    pub const FORMAT: usize = 116;
    pub const ASPECT: usize = 124;
    pub const PTS: usize = 136;
    pub const RATE: usize = 180;
    pub const RANGE: usize = 280;
    pub const SPACE: usize = 292;
    pub const BEST_PTS: usize = 304;
    pub const HW_FRAMES: usize = 328;
    pub const LAYOUT: usize = 384;
    pub const DURATION: usize = 408;
}
mod buffer_ref {
    pub const DATA: usize = 8;
}
mod hw_frames {
    pub const SW_FORMAT: usize = 64;
}
mod source_parameters {
    pub const HW_FRAMES: usize = 40;
}
mod option {
    pub const OFFSET: usize = 16;
}
mod layout {
    pub const SIZE: usize = 24;
    pub const CHANNELS: usize = 4;
}
mod graph {
    pub const FILTERS: usize = 8;
    pub const NB_FILTERS: usize = 16;
}
mod filter {
    pub const DEVICE: usize = 112;
}
mod inout {
    pub const FILTER: usize = 8;
    pub const PAD: usize = 16;
    pub const NEXT: usize = 24;
}

const NO_PTS: i64 = i64::MIN;
const AGAIN: c_int = -11;
const END: c_int = -0x2046_4f45;
const DISPLAY_MATRIX: c_int = 5;
const ATTACHED_PICTURE: c_int = 1 << 10;
const SECOND: f64 = 1e6;

#[cfg(windows)]
fn load() -> Option<Api> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
        core::{PCSTR, PCWSTR},
    };
    let mut handles = vec![];
    let dir = folder()?;
    for name in DLLS {
        let path: Vec<u16> = dir.join(name).as_os_str().encode_wide().chain([0]).collect();
        // A full path: only this folder and Windows' own are searched for what it needs.
        let h = unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) };
        handles.push((name, h.ok()?));
    }
    unsafe {
        let api = Api::new(|dll, name| {
            let (_, h) = handles.iter().find(|h| h.0 == dll)?;
            GetProcAddress(*h, PCSTR(name.as_ptr().cast())).map(|f| f as P)
        })?;
        (api.av_log_set_level)(if std::env::var_os("TRIMMIFY_LOG").is_some() { 48 } else { -8 });
        Some(api)
    }
}

#[cfg(not(windows))]
fn load() -> Option<Api> {
    None
}

/// The folder of the ffmpeg this app uses, if the libraries are in it.
fn folder() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path).filter(|d| d.is_absolute());
    [beside, setup::folder()]
        .into_iter()
        .flatten()
        .chain(on_path)
        .find(|d| DLLS.iter().all(|n| d.join(n).is_file()))
}

static API: Mutex<(Option<&'static Api>, Option<Instant>)> = Mutex::new((None, None));

fn api() -> Option<&'static Api> {
    // For trying the way without them.
    if std::env::var_os("TRIMMIFY_NO_LIBRARIES").is_some() {
        return None;
    }
    let mut known = API.lock().ok()?;
    // Looked for again until they are there: they may be downloaded while the app runs.
    if known.0.is_none() && known.1.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
        *known = (load().map(|a| &*Box::leak(Box::new(a))), Some(Instant::now()));
    }
    known.0
}

pub fn available() -> bool {
    api().is_some()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Video,
    /// Only the frames that stand alone, which is much faster.
    Keyframes,
    /// The n-th sound stream.
    Audio(usize),
}

/// An open file with a decoder for one of its streams.
pub struct Input {
    api: &'static Api,
    path: PathBuf,
    kind: Kind,
    fmt: P,
    dec: P,
    pkt: P,
    frame: P,
    stream: c_int,
    tb: Ratio,
    /// Of the file, in its own clock.
    start: f64,
    /// Filters that turn the picture the way the camera was held.
    upright: String,
    /// The newest frame's time. `None` after seeking.
    at: Option<f64>,
    card: Option<Card>,
    /// How many packets may be dropped while waiting for a keyframe.
    skip: u32,
    /// Pictures nobody sees, and no other picture needs, are not decoded.
    hurry: bool,
    /// Nothing was read yet.
    fresh: bool,
    ended: bool,
}

// Used by one thread at a time.
unsafe impl Send for Input {}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            (self.api.av_frame_free)(&mut self.frame);
            (self.api.av_packet_free)(&mut self.pkt);
            (self.api.avcodec_free_context)(&mut self.dec);
            (self.api.avformat_close_input)(&mut self.fmt);
        }
    }
}

impl Input {
    /// On the graphics card if the video is heavy and the card can do it.
    fn open(path: &Path, kind: Kind) -> Option<Self> {
        let refused = || REFUSED.lock().is_ok_and(|r| r.iter().any(|p| p == path));
        if kind == Kind::Video && !refused() {
            let mut tried = false;
            for card in [Card::Cuda, Card::Direct3d] {
                let Some(mut s) = Self::open_on(path, kind, Some(card)) else { continue };
                if s.card.is_none() {
                    return Some(s); // not heavy
                }
                tried = true;
                // Only a decoded picture shows whether it works.
                if s.next(0.).is_some() && unsafe { !get::<P>(s.frame, frame::HW_FRAMES).is_null() } {
                    s.at = None;
                    return Some(s);
                }
            }
            if tried && let Ok(mut r) = REFUSED.lock() {
                r.push(path.into());
            }
        }
        Self::open_on(path, kind, None)
    }

    fn open_on(path: &Path, kind: Kind, card: Option<Card>) -> Option<Self> {
        let api = api()?;
        let name = CString::new(path.to_str()?).ok()?;
        unsafe {
            let mut s = Self {
                api,
                path: path.into(),
                kind,
                fmt: null_mut(),
                dec: null_mut(),
                pkt: null_mut(),
                frame: null_mut(),
                stream: -1,
                tb: Ratio { num: 0, den: 1 },
                start: 0.,
                upright: String::new(),
                at: None,
                card: None,
                skip: 0,
                hurry: false,
                fresh: true,
                ended: false,
            };
            if (api.avformat_open_input)(&mut s.fmt, name.as_ptr(), null_mut(), null_mut()) < 0
                || (api.avformat_find_stream_info)(s.fmt, null_mut()) < 0
            {
                return None;
            }
            let (wanted, mut skip): (c_int, usize) = if let Kind::Audio(n) = kind { (1, n) } else { (0, 0) };
            let streams: *const P = get(s.fmt, format_context::STREAMS);
            for i in 0..get::<u32>(s.fmt, format_context::NB_STREAMS) {
                let st = *streams.add(i as usize);
                let par: P = get(st, stream::CODECPAR);
                let cover = get::<c_int>(st, stream::DISPOSITION) & ATTACHED_PICTURE != 0;
                let fits = s.stream < 0 && get::<c_int>(par, codecpar::KIND) == wanted && !cover;
                // The ones before the wanted sound stream.
                let fits = fits && match skip {
                    0 => true,
                    _ => {
                        skip -= 1;
                        false
                    }
                };
                if fits {
                    s.stream = i as c_int;
                    s.tb = get(st, stream::TIME_BASE);
                    s.upright = upright(par);
                    let rate = get::<Ratio>(st, stream::FRAME_RATE);
                    let rate = if rate.den > 0 { rate.f64() } else { 30. };
                    let pixels = get::<c_int>(par, codecpar::WIDTH) as f64 * get::<c_int>(par, codecpar::HEIGHT) as f64;
                    s.card = card.filter(|_| pixels * rate > HEAVY);
                    let codec = (api.avcodec_find_decoder)(get(par, codecpar::ID));
                    s.dec = (api.avcodec_alloc_context3)(codec);
                    if codec.is_null() || (api.avcodec_parameters_to_context)(s.dec, par) < 0 {
                        return None;
                    }
                } else {
                    put::<c_int>(st, stream::DISCARD, 48);
                }
            }
            if s.stream < 0 || s.tb.num == 0 {
                return None;
            }
            let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
            let threads = match kind {
                Kind::Video if s.card.is_none() => cores.clamp(2, 12),
                Kind::Video => 1,
                _ => 2,
            };
            s.option(c"threads", &threads.to_string());
            if let Some(card) = s.card {
                let d = card.device(api)?;
                // The decoder takes the card it is given.
                put(s.dec, hw_device_offset(api, s.dec)?, (api.av_buffer_ref)(d));
                s.option(c"extra_hw_frames", "6");
            }
            if kind == Kind::Keyframes {
                s.option(c"skip_frame", "nokey");
            }
            (api.av_opt_set_q)(s.dec, c"pkt_timebase".as_ptr(), s.tb, 0);
            if (api.avcodec_open2)(s.dec, null_mut(), null_mut()) < 0 {
                return None;
            }
            let start: i64 = get(s.fmt, format_context::START_TIME);
            s.start = if start == NO_PTS { 0. } else { start as f64 / SECOND };
            s.pkt = (api.av_packet_alloc)();
            s.frame = (api.av_frame_alloc)();
            Some(s)
        }
    }

    unsafe fn option(&self, name: &CStr, value: &str) {
        let value = CString::new(value).unwrap_or_default();
        unsafe { (self.api.av_opt_set)(self.dec, name.as_ptr(), value.as_ptr(), 0) };
    }

    /// The next frames come from a keyframe at or before `t`, seconds from the start.
    fn seek(&mut self, t: f64) {
        // A little ahead is faster to read through.
        if !self.ended
            && let Some(at) = self.at
            && at < t
            && t - at < 0.7
        {
            return;
        }
        if self.fresh && t <= 0. {
            return;
        }
        self.jump(t);
    }

    fn jump(&mut self, t: f64) {
        // Timestamps in the index can be those of decoding, which are earlier (as ffmpeg.exe does).
        let to = ((t + self.start - 3. / 23.) * SECOND) as i64;
        unsafe {
            if (self.api.avformat_seek_file)(self.fmt, -1, i64::MIN, to, to, 0) < 0 {
                (self.api.avformat_seek_file)(self.fmt, -1, i64::MIN, to, i64::MAX, 0);
            }
            (self.api.avcodec_flush_buffers)(self.dec);
        }
        (self.at, self.ended) = (None, false);
        self.skip = if matches!(self.kind, Kind::Audio(_)) { 0 } else { 1000 };
    }

    /// Decode one frame into `self.frame`; its time from the start of the file. Only those from
    /// `wanted` on are needed.
    fn next(&mut self, wanted: f64) -> Option<f64> {
        self.fresh = false;
        let mut damaged = 0;
        unsafe {
            loop {
                let r = (self.api.avcodec_receive_frame)(self.dec, self.frame);
                if r == 0 {
                    let pts: i64 = get(self.frame, frame::BEST_PTS);
                    let t = match pts == NO_PTS {
                        true => self.at.unwrap_or(0.),
                        false => pts as f64 * self.tb.f64() - self.start,
                    };
                    self.at = Some(t);
                    return Some(t);
                }
                damaged += (r != AGAIN) as u32;
                if r == END || damaged > 200 {
                    self.ended = true;
                    return None;
                }
                if self.ended {
                    continue;
                }
                if (self.api.av_read_frame)(self.fmt, self.pkt) < 0 {
                    self.ended = true;
                    (self.api.avcodec_send_packet)(self.dec, null_mut());
                    continue;
                }
                let mut ours = get::<c_int>(self.pkt, packet::STREAM) == self.stream;
                if ours && self.skip > 0 {
                    // What comes before a keyframe would be a broken picture.
                    ours = get::<c_int>(self.pkt, packet::FLAGS) & 1 != 0;
                    self.skip = if ours { 0 } else { self.skip - 1 };
                }
                if ours {
                    let pts: i64 = get(self.pkt, packet::PTS);
                    let t = pts as f64 * self.tb.f64() - self.start;
                    let hurry = self.kind == Kind::Video && pts != NO_PTS && t < wanted - 0.1;
                    if hurry != self.hurry {
                        self.hurry = hurry;
                        self.option(c"skip_frame", if hurry { "noref" } else { "default" });
                    }
                    // A damaged packet is skipped, like ffmpeg.exe does.
                    (self.api.avcodec_send_packet)(self.dec, self.pkt);
                }
                (self.api.av_packet_unref)(self.pkt);
            }
        }
    }
}

/// More pixels a second than this are worth the graphics card: a bit over 1080p at 60. Below, the
/// processor seeks faster.
const HEAVY: f64 = 1920. * 1080. * 65.;

/// Files the graphics card cannot decode.
static REFUSED: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// Files stay open between seeks. At most this many of each kind wait to be used again.
const WAITING: usize = 2;
static POOL: Mutex<Vec<Input>> = Mutex::new(vec![]);

/// Gives the input back when it goes out of use.
struct Lent(Option<Input>);

impl Lent {
    fn take(path: &Path, kind: Kind) -> Option<Self> {
        if let Ok(mut all) = POOL.lock()
            && let Some(i) = all.iter().position(|x| x.kind == kind && x.path == path)
        {
            return Some(Self(Some(all.swap_remove(i))));
        }
        Input::open(path, kind).map(|i| Self(Some(i)))
    }

    fn get(&mut self) -> &mut Input {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        let Some(input) = self.0.take() else { return };
        let Ok(k) = KEEP.lock() else { return };
        let Ok(mut all) = POOL.lock() else { return };
        // Only the file that is open in the editor is kept.
        if k.contains(&input.path)
            && all.iter().filter(|x| x.kind == input.kind && x.path == input.path).count() < if input.card.is_some() { 1 } else { WAITING }
        {
            all.push(input);
        }
    }
}

static KEEP: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// Decoders of this file stay open until `release`.
pub fn keep(path: &Path) {
    if let Ok(mut k) = KEEP.lock() {
        k.push(path.into());
    }
}

/// Closes the file, so it can be renamed or deleted.
pub fn release(path: &Path) {
    let Ok(mut k) = KEEP.lock() else { return };
    if let Some(i) = k.iter().position(|p| p == path) {
        k.swap_remove(i);
    }
    let gone: Vec<Input> = match POOL.lock() {
        Ok(mut all) if !k.iter().any(|p| p == path) => all.extract_if(.., |i| i.path == path).collect(),
        _ => vec![],
    };
    drop(k);
    drop(gone);
}

/// Shape of the frames a filter graph was made for.
#[derive(Clone, PartialEq)]
struct Made {
    args: String,
    /// Frames on the graphics card belong to a set.
    set: usize,
}

/// Filters between a decoder and the app.
struct Graph {
    api: &'static Api,
    graph: P,
    source: P,
    sink: P,
    frame: P,
    made: Made,
}

impl Drop for Graph {
    fn drop(&mut self) {
        unsafe {
            (self.api.av_frame_free)(&mut self.frame);
            (self.api.avfilter_graph_free)(&mut self.graph);
        }
    }
}

/// Ways to the graphics card. The first is NVIDIA's own.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Card {
    Cuda,
    Direct3d,
    /// For filters, not for decoding.
    Vulkan,
}

impl Card {
    /// Opened once.
    fn device(self, api: &Api) -> Option<P> {
        static DEVICES: [OnceLock<usize>; 3] = [const { OnceLock::new() }; 3];
        // For trying the way without it.
        if self != Card::Vulkan && std::env::var_os("TRIMMIFY_NO_CARD").is_some() {
            return None;
        }
        let d = *DEVICES[self as usize].get_or_init(|| unsafe {
            let name = [c"cuda", c"d3d11va", c"vulkan"][self as usize];
            let mut d = null_mut();
            let kind = (api.av_hwdevice_find_type_by_name)(name.as_ptr());
            match (api.av_hwdevice_ctx_create)(&mut d, kind, null(), null_mut(), 0) {
                0.. => d as usize,
                _ => 0,
            }
        });
        (d != 0).then_some(d as P)
    }
}

/// Where a decoder keeps its card: `hw_device_ctx` is right before `hwaccel_flags`, which has an option.
fn hw_device_offset(api: &Api, dec: P) -> Option<usize> {
    unsafe {
        let o = (api.av_opt_find)(dec, c"hwaccel_flags".as_ptr(), null(), 0, 0);
        (!o.is_null()).then(|| get::<c_int>(o, option::OFFSET) as usize - 8)
    }
}

/// The filters for frames that are on the card, in `format`. They leave it as early as possible but
/// after dropping frames, and after scaling down where the card does that well.
fn from_card(filters: &str, card: Card, format: &str) -> String {
    let mut rest = filters;
    let mut pace = String::new();
    while rest.starts_with("setpts=") || rest.starts_with("fps=") {
        let Some((one, more)) = rest.split_once(',') else { break };
        pace += one;
        pace.push(',');
        rest = more;
    }
    if card == Card::Cuda
        && let Some((first, more)) = rest.split_once(',')
        && let Some(size) = first.strip_prefix("scale=").and_then(|f| f.strip_suffix(":flags=lanczos"))
        && let Some((Ok(w), Ok(h))) = size.split_once(':').map(|(w, h)| (w.parse::<u32>(), h.parse::<u32>()))
    {
        // Half-size colours need even sizes.
        let (to, out) = match w % 2 + h % 2 {
            0 => (String::new(), format),
            _ => (":format=yuv444p".to_string(), "yuv444p"),
        };
        return format!("{pace}scale_cuda={w}:{h}:interp_algo=lanczos{to},hwdownload,format={out},{more}");
    }
    format!("{pace}hwdownload,format={format},{rest}")
}

/// The format of frames on the card, once they leave it.
unsafe fn card_format(api: &Api, f: P) -> Option<String> {
    unsafe {
        let frames: P = get(get::<P>(f, frame::HW_FRAMES), buffer_ref::DATA);
        let name = (api.av_get_pix_fmt_name)(get(frames, hw_frames::SW_FORMAT));
        (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().to_string())
    }
}

/// What the first filter must be told about a decoded frame.
unsafe fn made(api: &Api, f: P, tb: Ratio, audio: bool) -> Made {
    let args = unsafe {
        if audio {
            let mut name = [0 as c_char; 128];
            let mut own = [0u8; layout::SIZE];
            let mut l = f.byte_add(frame::LAYOUT);
            // Channels without known places.
            if get::<c_int>(l, 0) == 0 {
                (api.av_channel_layout_default)(own.as_mut_ptr().cast(), get(l, layout::CHANNELS));
                l = own.as_mut_ptr().cast();
                f.byte_add(frame::LAYOUT).cast::<[u8; layout::SIZE]>().write(own);
            }
            (api.av_channel_layout_describe)(l, name.as_mut_ptr(), name.len());
            format!(
                "time_base={}/{}:sample_rate={}:sample_fmt={}:channel_layout={}",
                tb.num,
                tb.den,
                get::<c_int>(f, frame::RATE),
                get::<c_int>(f, frame::FORMAT),
                CStr::from_ptr(name.as_ptr()).to_string_lossy()
            )
        } else {
            let a: Ratio = get(f, frame::ASPECT);
            format!(
                "video_size={}x{}:pix_fmt={}:time_base={}/{}:pixel_aspect={}/{}:colorspace={}:range={}",
                get::<c_int>(f, frame::WIDTH),
                get::<c_int>(f, frame::HEIGHT),
                get::<c_int>(f, frame::FORMAT),
                tb.num,
                tb.den,
                a.num,
                a.den.max(1),
                get::<c_int>(f, frame::SPACE),
                get::<c_int>(f, frame::RANGE)
            )
        }
    };
    let set = match unsafe { get::<P>(f, frame::HW_FRAMES) } {
        r if r.is_null() => 0,
        r => unsafe { get::<usize>(r, buffer_ref::DATA) },
    };
    Made { args, set }
}

impl Graph {
    unsafe fn new(api: &'static Api, made: Made, f: P, audio: bool, filters: &str) -> Option<Self> {
        let (source, sink) = if audio { (c"abuffer", c"abuffersink") } else { (c"buffer", c"buffersink") };
        let text = CString::new(filters).ok()?;
        let args = CString::new(made.args.as_str()).ok()?;
        unsafe {
            let mut g = Self {
                api,
                graph: (api.avfilter_graph_alloc)(),
                source: null_mut(),
                sink: null_mut(),
                frame: (api.av_frame_alloc)(),
                made,
            };
            let make = |kind: &CStr, name: &CStr| {
                (api.avfilter_graph_alloc_filter)(g.graph, (api.avfilter_get_by_name)(kind.as_ptr()), name.as_ptr())
            };
            let (a, b) = (make(source, c"in"), make(sink, c"out"));
            if a.is_null() || b.is_null() {
                return None;
            }
            if g.made.set != 0 {
                let p = (api.av_buffersrc_parameters_alloc)();
                put(p, source_parameters::HW_FRAMES, get::<P>(f, frame::HW_FRAMES));
                let r = (api.av_buffersrc_parameters_set)(a, p);
                (api.av_free)(p);
                if r < 0 {
                    return None;
                }
            }
            if (api.avfilter_init_str)(a, args.as_ptr()) < 0 || (api.avfilter_init_str)(b, null()) < 0 {
                return None;
            }
            (g.source, g.sink) = (a, b);
            let mut seg = null_mut();
            if (api.avfilter_graph_segment_parse)(g.graph, text.as_ptr(), 0, &mut seg) < 0 {
                return None;
            }
            let (mut first, mut last) = (null_mut(), null_mut());
            let mut ok = (api.avfilter_graph_segment_create_filters)(seg, 0) >= 0;
            // They ask for the graphics card as soon as they start.
            if ok && filters.contains("hwupload") {
                ok = Card::Vulkan.device(api).is_some_and(|d| {
                    let all: *const P = get(g.graph, graph::FILTERS);
                    for i in 0..get::<u32>(g.graph, graph::NB_FILTERS) {
                        put(*all.add(i as usize), filter::DEVICE, (api.av_buffer_ref)(d));
                    }
                    true
                });
            }
            ok = ok && (api.avfilter_graph_segment_apply)(seg, 0, &mut first, &mut last) >= 0;
            (api.avfilter_graph_segment_free)(&mut seg);
            // One way in, one way out.
            let single = |e: P| !e.is_null() && get::<P>(e, inout::NEXT).is_null();
            ok = ok
                && single(first)
                && single(last)
                && (api.avfilter_link)(a, 0, get(first, inout::FILTER), get(first, inout::PAD)) >= 0
                && (api.avfilter_link)(get(last, inout::FILTER), get(last, inout::PAD), b, 0) >= 0;
            (api.avfilter_inout_free)(&mut first);
            (api.avfilter_inout_free)(&mut last);
            if !ok {
                return None;
            }
            ((api.avfilter_graph_config)(g.graph, null_mut()) >= 0).then_some(g)
        }
    }

    unsafe fn push(&self, f: P) -> bool {
        unsafe { (self.api.av_buffersrc_add_frame_flags)(self.source, f, 0) >= 0 }
    }

    /// No more come; the last one ends at `end`.
    unsafe fn close(&self, end: i64) -> bool {
        unsafe { (self.api.av_buffersrc_close)(self.source, end, 0) >= 0 }
    }

    /// Hand on every finished frame with its time in seconds. `false`: not wanted any more.
    unsafe fn pull(&self, mut each: impl FnMut(P, f64) -> bool) -> bool {
        unsafe {
            while (self.api.av_buffersink_get_frame)(self.sink, self.frame) >= 0 {
                let t = get::<i64>(self.frame, frame::PTS) as f64 * (self.api.av_buffersink_get_time_base)(self.sink).f64();
                let go_on = each(self.frame, t);
                (self.api.av_frame_unref)(self.frame);
                if !go_on {
                    return false;
                }
            }
            true
        }
    }
}

/// The turning ffmpeg.exe adds in front of the other filters.
unsafe fn upright(par: P) -> String {
    unsafe {
        let all: P = get(par, codecpar::SIDE_DATA);
        for i in 0..get::<c_int>(par, codecpar::NB_SIDE_DATA).max(0) as usize {
            let one = all.byte_add(i * side_data::SIZE);
            if get::<c_int>(one, side_data::KIND) == DISPLAY_MATRIX {
                return turn(get::<*const [c_int; 9]>(one, 0).read());
            }
        }
    }
    String::new()
}

fn turn(m: [c_int; 9]) -> String {
    let f = |i: usize| m[i] as f64 / 65536.;
    let (a, b) = (f(0).hypot(f(3)), f(1).hypot(f(4)));
    if a == 0. || b == 0. {
        return String::new();
    }
    let theta = (f(1) / b).atan2(f(0) / a).to_degrees().round() as i32;
    let name = match theta.rem_euclid(360) {
        90 if m[3] > 0 => "transpose=cclock_flip,",
        90 => "transpose=clock,",
        180 => match (m[0] < 0, m[4] < 0) {
            (true, true) => "hflip,vflip,",
            (true, false) => "hflip,",
            (false, true) => "vflip,",
            _ => "",
        },
        270 if m[3] < 0 => "transpose=clock_flip,",
        270 => "transpose=cclock,",
        0 if m[4] < 0 => "vflip,",
        0 => "",
        other => return format!("rotate={other}*PI/180,"),
    };
    name.into()
}

/// What to read and how it should come out.
pub struct Read {
    pub path: PathBuf,
    pub kind: Kind,
    pub from: f64,
    /// `None`: to the end of the file.
    pub to: Option<f64>,
    /// `from` may be missed by the distance to a keyframe.
    pub near: bool,
    pub filters: String,
    pub stop: Arc<AtomicBool>,
}

impl Read {
    /// Send what is read through the filters, to `each`. `false`: it could not be read.
    fn run(&self, mut each: impl FnMut(P, f64) -> bool) -> bool {
        let Some(mut lent) = Lent::take(&self.path, self.kind) else { return false };
        let input = lent.get();
        let (api, audio) = (input.api, matches!(self.kind, Kind::Audio(_)));
        input.seek(self.from);
        let offset = ((self.from + input.start) / input.tb.f64()).round() as i64;
        let mut graph: Option<Graph> = None;
        let mut end = 0;
        // Some files are not searched by keyframes: then look further back for one.
        let mut further = [2., 6., 15.].iter().filter(|_| self.kind == Kind::Video && !self.near && self.from > 0.);
        unsafe {
            loop {
                let next = input.next(if self.near { 0. } else { self.from });
                if self.stop.load(Relaxed) {
                    return true;
                }
                if graph.is_none()
                    && next.is_none_or(|t| t > self.from + 0.1)
                    && let Some(back) = further.next()
                {
                    input.jump(self.from - back);
                    continue;
                }
                let Some(t) = next else { break };
                // Sound is cut to the sample by the filters.
                let early = if audio { self.from - 0.2 } else { self.from - 5e-4 };
                if t < early && !self.near {
                    continue;
                }
                if self.to.is_some_and(|to| t >= to - 5e-4) {
                    break;
                }
                let f = input.frame;
                let shift = if self.near { 0 } else { offset };
                let pts = get::<i64>(f, frame::BEST_PTS).saturating_sub(shift);
                put::<i64>(f, frame::PTS, pts);
                end = pts.saturating_add(get::<i64>(f, frame::DURATION).max(0));
                let made = made(api, f, input.tb, audio);
                // The picture or sound changed its shape.
                if let Some(old) = graph.take_if(|g| g.made != made)
                    && old.close(end)
                    && !old.pull(&mut each)
                {
                    return true;
                }
                if graph.is_none() {
                    let filters = format!("{}{}", input.upright, self.filters);
                    let make = |filters: &str| Graph::new(api, made.clone(), f, audio, filters);
                    graph = match input.card.filter(|_| made.set != 0) {
                        Some(card) => {
                            let Some(format) = card_format(api, f) else { return false };
                            // Not every format can be scaled on the card.
                            make(&from_card(&filters, card, &format))
                                .or_else(|| make(&from_card(&filters, Card::Direct3d, &format)))
                        }
                        None => make(&filters),
                    };
                }
                let Some(g) = &graph else { return false };
                if !g.push(f) {
                    return false;
                }
                if !g.pull(&mut each) {
                    return true;
                }
            }
            if let Some(g) = graph {
                g.close(end);
                g.pull(&mut each);
            }
        }
        true
    }

    /// Frames with their time after `from`, in the filters' clock. They must end at `size`.
    pub fn frames(self, (w, h): (u32, u32), ahead: usize) -> Receiver<(f64, Frame)> {
        let (tx, rx) = sync_channel(ahead);
        std::thread::spawn(move || {
            self.run(|f, t| unsafe { picture(f, w, h) }.is_some_and(|p| tx.send((t, p)).is_ok()));
        });
        rx
    }

    /// Interleaved samples. The filters must end in `flt`.
    pub fn sound(self, channels: usize, ahead: usize) -> Receiver<Vec<f32>> {
        let (tx, rx) = sync_channel(ahead);
        std::thread::spawn(move || self.run(|f, _| tx.send(unsafe { samples(f, channels) }).is_ok()));
        rx
    }
}

unsafe fn picture(f: P, w: u32, h: u32) -> Option<Frame> {
    unsafe {
        if (get::<c_int>(f, frame::WIDTH), get::<c_int>(f, frame::HEIGHT)) != (w as c_int, h as c_int) {
            return None;
        }
        let (data, line): (*const u8, c_int) = (get(f, frame::DATA), get(f, frame::LINESIZE));
        let row = w as usize * 4;
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as isize {
            out.extend_from_slice(std::slice::from_raw_parts(data.offset(y * line as isize), row));
        }
        ffmpeg::to_frame(out, w, h)
    }
}

unsafe fn samples(f: P, channels: usize) -> Vec<f32> {
    unsafe {
        let n = get::<c_int>(f, frame::SAMPLES).max(0) as usize * channels;
        std::slice::from_raw_parts(get::<*const f32>(f, frame::DATA), n).to_vec()
    }
}

/// Ends a chain of sound filters: starts exactly at the wanted moment, as the device plays it.
pub fn sound_filters(filters: &str, channels: usize, rate: u32) -> Option<String> {
    let api = api()?;
    let mut l = [0u8; layout::SIZE];
    let mut name = [0 as c_char; 128];
    let name = unsafe {
        (api.av_channel_layout_default)(l.as_mut_ptr().cast(), channels as c_int);
        (api.av_channel_layout_describe)(l.as_mut_ptr().cast(), name.as_mut_ptr(), name.len());
        CStr::from_ptr(name.as_ptr()).to_str().ok()?.to_string()
    };
    let more = if filters.is_empty() { String::new() } else { format!("{filters},") };
    Some(format!(
        "atrim=start=0,aresample=async=1:first_pts=0,{more}aresample={rate},aformat=sample_fmts=flt:sample_rates={rate}:channel_layouts={name}"
    ))
}

/// One frame. `Err`: not possible this way, ask ffmpeg.exe.
pub fn still(path: &Path, t: f64, (w, h): (u32, u32), filters: &str, near: bool) -> Result<Option<Frame>, ()> {
    if !available() {
        return Err(());
    }
    let read = Read {
        path: path.into(),
        kind: if near { Kind::Keyframes } else { Kind::Video },
        from: t,
        to: None,
        near,
        filters: format!("{filters},format=bgra"),
        stop: Default::default(),
    };
    let mut got = None;
    let ok = read.run(|f, _| {
        got = unsafe { picture(f, w, h) };
        false
    });
    match got {
        Some(f) => Ok(Some(f)),
        None if ok => Ok(None),
        None => Err(()),
    }
}

/// All of the sound as mono samples, `rate` a second. `false`: not possible this way.
pub fn whole_sound(path: &Path, stream: usize, rate: u32, mut each: impl FnMut(&[f32])) -> bool {
    let Some(filters) = sound_filters("", 1, rate) else { return false };
    let read = Read {
        path: path.into(),
        kind: Kind::Audio(stream),
        from: 0.,
        to: None,
        near: false,
        filters,
        stop: Default::default(),
    };
    read.run(|f, _| {
        each(&unsafe { samples(f, 1) });
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `TRIMMIFY_TRACK_CLIP=<clip> cargo test -- --ignored each_track`: loudness of each sound stream.
    #[test]
    #[ignore]
    fn each_track() {
        let clip = PathBuf::from(std::env::var_os("TRIMMIFY_TRACK_CLIP").unwrap());
        for n in 0..7 {
            let read = Read {
                path: clip.clone(),
                kind: Kind::Audio(n),
                from: 1.,
                to: Some(4.),
                near: false,
                filters: sound_filters("", 2, 48000).unwrap(),
                stop: Default::default(),
            };
            let all: Vec<f32> = read.sound(2, 16).into_iter().flatten().collect();
            let rms = (all.iter().map(|v| v * v).sum::<f32>() / all.len().max(1) as f32).sqrt();
            println!("a:{n} samples={} dB={:.1}", all.len(), 20. * rms.max(1e-9).log10());
        }
    }
    use crate::{ffmpeg, presets::preview_audio};

    fn make(name: &str, args: &[&str]) -> PathBuf {
        let file = std::env::temp_dir().join(format!("trimmify-lib-{}-{name}", std::process::id()));
        let ok = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(&file).status().unwrap();
        assert!(ok.success());
        file
    }

    const PICTURE: [&str; 4] = ["-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=6"];
    const SOUND: [&str; 4] = ["-f", "lavfi", "-i", "aevalsrc='0.5*sin(2*PI*(300+200*t)*t)':s=44100:d=6"];
    const X264: [&str; 6] = ["-c:v", "libx264", "-g", "90", "-bf", "3"];

    fn clips() -> Vec<PathBuf> {
        let base = [&PICTURE[..], &SOUND, &X264, &["-pix_fmt", "yuv420p", "-c:a", "aac"]].concat();
        let plain = make("plain.mp4", &base);
        let name = plain.to_str().unwrap();
        vec![
            make("turned.mp4", &["-display_rotation", "90", "-i", name, "-c", "copy"]),
            make("half.mp4", &["-display_rotation", "180", "-i", name, "-c", "copy"]),
            make("late.mkv", &["-itsoffset", "0.7", "-i", name, "-c", "copy"]),
            make("cut.ts", &["-ss", "1.1", "-i", name, "-c", "copy"]),
            make("ten.mkv", &["-i", name, "-c:v", "libx265", "-x265-params", "log-level=none", "-pix_fmt", "yuv420p10le", "-c:a", "libopus"]),
            make("vp9.webm", &["-i", name, "-c:v", "libvpx-vp9", "-cpu-used", "8", "-deadline", "realtime", "-c:a", "libopus"]),
            make("tagged.mp4", &[&base[..], &["-colorspace", "bt709", "-color_range", "tv"]].concat()),
            plain,
        ]
    }

    #[test]
    fn same_pictures_and_sound_as_ffmpeg_exe() {
        assert!(available(), "the libraries are missing on this computer");
        let files = clips();
        for file in &files {
            keep(file);
            let name = file.file_name().unwrap().to_string_lossy().to_string();
            let chain = "scale=320:180:flags=lanczos,eq=contrast=1.15,unsharp=5:5:0.8,split[a][b];[b]gblur=sigma=4[c];[c][a]overlay=x=40:y=20";
            for t in [0., 0.5, 0.51, 2.999, 3., 1.2, 4.3] {
                let a = still(file, t, (320, 180), chain, false).unwrap().unwrap().into_buffer();
                // After seeking in this one ffmpeg.exe misses pictures, so it reads all of it. Without the sound
                // its clock starts with the picture, which comes 0.0232 s later.
                let b = if name.ends_with("ts") {
                    let chain = format!("trim=start={},{chain}", (t - 0.0232f64).max(0.));
                    ffmpeg::grab_on(&[], file, 0., 320, 180, &chain).unwrap().into_buffer()
                } else {
                    ffmpeg::grab_on(&[], file, t, 320, 180, chain).unwrap().into_buffer()
                };
                assert!(a == b, "{name} at {t}");
            }
            if name.ends_with("ts") {
                release(file);
                continue;
            }
            for (speed, from, to) in [(1., 1.3, 2.4), (2., 0., 3.), (0.5, 2.013, 3.)] {
                // Every frame of a piece.
                let filters = format!("setpts=PTS/{speed},fps=24,scale=160:90");
                let read = |kind, filters: String| Read {
                    path: file.clone(),
                    kind,
                    from,
                    to: Some(to),
                    near: false,
                    filters,
                    stop: Default::default(),
                };
                let mine: Vec<_> = read(Kind::Video, format!("{filters},format=bgra")).frames((160, 90), 4).into_iter().collect();
                let (f, l) = (format!("{from}"), format!("{}", to - from));
                let cut = |args: &[&str]| {
                    let mut c = ffmpeg::command("ffmpeg");
                    c.args(["-v", "error", "-ss", &f, "-t", &l, "-i"]).arg(file).args(args);
                    c.output().unwrap().stdout
                };
                let theirs = cut(&["-map", "0:v:0", "-vf", &filters, "-pix_fmt", "bgra", "-f", "rawvideo", "-"]);
                let theirs: Vec<_> = theirs.chunks_exact(160 * 90 * 4).collect();
                // ffmpeg.exe counts the length from the first frame, so it can take one more of the source.
                let more = (24. / 30. / speed as f64).ceil() as usize + 1;
                assert!(theirs.len().abs_diff(mine.len()) <= more, "{name} {speed}: {} {}", mine.len(), theirs.len());
                // It also fills the time before the first frame with a copy: compare by time.
                let same = mine
                    .iter()
                    .filter(|(t, f)| theirs.get((t * 24.).round() as usize).is_some_and(|b| &f.buffer().as_raw()[..] == *b))
                    .count();
                assert!(same + 2 >= mine.len(), "{name} {speed}: {same} of {}", theirs.len());
                assert!(mine.windows(2).all(|w| (w[1].0 - w[0].0 - 1. / 24.).abs() < 0.002), "{name} {speed}");
                // The sound, shifted by no more than a sample or two.
                let af = preview_audio(&["bass".into()], "", speed);
                let blocks = read(Kind::Audio(0), sound_filters(&af, 2, 48000).unwrap()).sound(2, 16);
                let mine: Vec<f32> = blocks.into_iter().flatten().collect();
                let theirs: Vec<f32> = cut(&["-map", "0:a:0", "-af", &af, "-ac", "2", "-ar", "48000", "-f", "f32le", "-"])
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect();
                let n = mine.len().min(theirs.len()) / 2;
                println!("{name} x{speed}: {} and {} samples", mine.len() / 2, theirs.len() / 2);
                assert!(n as f64 > ((to - from) / speed - 0.1) * 48000., "{name} {speed}: {n}");
                let (a, b) = (n / 4, n / 4 + 8000);
                let off = |shift: isize| {
                    (a..b).map(|i| (mine[i * 2] - theirs[(i as isize + shift) as usize * 2]).abs()).sum::<f32>() / 8000.
                };
                let best = (-2400..=2400).min_by(|x, y| off(*x).total_cmp(&off(*y))).unwrap();
                println!("   shift {best} difference {:.4}", off(best));
                assert!(best.abs() < 1200, "{name} {speed}: {best}");
            }
            assert!(still(file, 3., (4, 4), "nonsense", false).is_err());
            release(file);
            // Closed: Windows lets it be deleted.
            std::thread::sleep(std::time::Duration::from_millis(200));
            std::fs::remove_file(file).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn turns_like_ffmpeg() {
        assert_eq!(turn([0, 65536, 0, -65536, 0, 0, 0, 0, 1 << 30]), "transpose=clock,");
        assert_eq!(turn([0, -65536, 0, 65536, 0, 0, 0, 0, 1 << 30]), "transpose=cclock,");
        assert_eq!(turn([-65536, 0, 0, 0, -65536, 0, 0, 0, 1 << 30]), "hflip,vflip,");
        assert_eq!(turn([65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]), "");
        assert_eq!(turn([0; 9]), "");
    }

    /// Heavy videos on the graphics card look the same. Skipped where it cannot decode.
    #[test]
    fn same_pictures_from_the_card() {
        let big = ["-f", "lavfi", "-i", "testsrc2=s=2560x1440:r=120:d=2", "-g", "60", "-bf", "2"];
        for (name, more) in [
            ("c8.mp4", &["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"][..]),
            ("c10.mkv", &["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=none", "-pix_fmt", "yuv420p10le"]),
        ] {
            let file = make(name, &[&big[..], more].concat());
            for card in [Card::Cuda, Card::Direct3d] {
                let Some(mut input) = Input::open_on(&file, Kind::Video, Some(card)) else { continue };
                if input.next(0.).is_none() || unsafe { get::<P>(input.frame, frame::HW_FRAMES).is_null() } {
                    println!("{card:?} cannot decode {name}");
                    continue;
                }
                input.at = None;
                keep(&file);
                for (size, chain) in [
                    ((800, 450), "scale=800:450:flags=lanczos,eq=contrast=1.15"),
                    ((801, 451), "scale=801:451:flags=lanczos"),
                    ((800, 450), "setpts=PTS/2,fps=60,scale=800:450:flags=lanczos"),
                    ((640, 360), "crop=1280:720:100:200,scale=640:360:flags=lanczos,unsharp=5:5:0.8"),
                ] {
                    for t in [0., 0.5, 1.303, 1.95] {
                        POOL.lock().unwrap().push(std::mem::replace(&mut input, Input::open_on(&file, Kind::Video, Some(card)).unwrap()));
                        let a = still(&file, t, size, chain, false).unwrap().unwrap().into_buffer();
                        let mut lent = Lent::take(&file, Kind::Video).unwrap();
                        assert!(lent.get().card == Some(card), "{name} was not read on the card");
                        drop(lent.0.take());
                        let b = ffmpeg::grab_on(&[], &file, t, size.0, size.1, chain).unwrap().into_buffer();
                        let sum: f64 = a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| (a.abs_diff(*b) as f64).powi(2)).sum();
                        let db = 10. * (255. * 255. / (sum / a.as_raw().len() as f64).max(1e-6)).log10();
                        println!("{card:?} {name} {chain} at {t}: {db:.1} dB");
                        assert!(db > 30.);
                    }
                }
                release(&file);
            }
            std::fs::remove_file(&file).unwrap();
        }
    }

    /// Needs an NVIDIA card: skipped without one.
    #[test]
    fn graphics_card() {
        if !crate::motion::natural() {
            return;
        }
        let file = make("gpu.mp4", &[&PICTURE[..], &X264, &["-pix_fmt", "yuv420p"]].concat());
        let look = crate::player::Preview {
            size: (320, 180),
            video: "scale=320:180:flags=lanczos".into(),
            blur: crate::motion::Blur::Light,
            ..Default::default()
        };
        // Both start reading at a whole millisecond.
        for at in [0., 1. + 4. / 30., 3.2 + 4. / 30.] {
            let (from, chain) = look.still(30., at);
            let a = still(&file, from, (320, 180), &chain, false).unwrap().unwrap().into_buffer();
            let b = ffmpeg::grab_on(&crate::motion::DEVICE, &file, from, 320, 180, &chain).unwrap().into_buffer();
            let c = ffmpeg::grab_on(&crate::motion::DEVICE, &file, from, 320, 180, &chain).unwrap().into_buffer();
            let off = |a: &image::RgbaImage, b: &image::RgbaImage| {
                let sum: u64 = a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| a.abs_diff(*b) as u64).sum();
                sum as f64 / a.as_raw().len() as f64
            };
            println!("at {at}: difference {:.3}, ffmpeg.exe from itself {:.3}", off(&a, &b), off(&b, &c));
            // Colour edges differ by less than half a pixel. A wrong frame would be 3 and more.
            assert!(off(&a, &b) < 2. + off(&b, &c));
        }
        std::fs::remove_file(file).ok();
    }

    /// How long one seek takes, both ways. `cargo test --release seeks -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn seeks() {
        let file = match std::env::var_os("TRIMMIFY_CLIP") {
            Some(f) => PathBuf::from(f),
            None => make("seek.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=60:d=20", "-c:v", "libx264", "-g", "120", "-pix_fmt", "yuv420p"]),
        };
        let d = ffmpeg::probe(&file).unwrap().duration;
        keep(&file);
        let times: Vec<f64> = (0..30).map(|i| (i as f64 * 0.377 % 1.) * (d - 0.5)).collect();
        let scale = "scale=1280:720:flags=lanczos";
        for (what, inside) in [("libraries", true), ("ffmpeg.exe", false)] {
            let mut took: Vec<f64> = times
                .iter()
                .map(|t| {
                    let t0 = Instant::now();
                    match inside {
                        true => still(&file, *t, (1280, 720), scale, false).unwrap(),
                        false => ffmpeg::grab_on(&[], &file, *t, 1280, 720, scale),
                    }
                    .unwrap();
                    t0.elapsed().as_secs_f64() * 1000.
                })
                .collect();
            took.sort_by(f64::total_cmp);
            println!("{what}: median {:.0} ms, slowest {:.0} ms", took[took.len() / 2], took.last().unwrap());
        }
        release(&file);
    }
}

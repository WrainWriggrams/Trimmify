//! Preview playback: frames and samples come from ffmpeg's libraries (`libav`), or through a pipe from
//! ffmpeg.exe where those are missing. cpal plays the sound and is the clock.
use crate::{
    ffmpeg::{self, MediaInfo},
    libav,
    motion::{self, Blur},
    presets::Fades,
    segments,
    sound::{Fit, Gains, Source},
};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use image::Frame;
use std::{
    collections::VecDeque,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

/// The samples of one track, waiting for the device.
#[derive(Default)]
struct Lane {
    queue: VecDeque<f32>,
    eof: bool,
    /// Its volume in `Gains`.
    slot: usize,
}

#[derive(Default)]
struct AudioState {
    lanes: Vec<Lane>,
    /// Set once the first video frame is ready, so both start together.
    go: bool,
    /// Audio frames handed to the device, how many of them last time, and when.
    played: u64,
    block: u64,
    at: Option<Instant>,
}

struct AudioOut {
    _stream: cpal::Stream,
    state: Arc<Mutex<AudioState>>,
    rate: u32,
}

/// Mixes the tracks as they play. Volumes are read each time, so moving a slider is heard at once.
/// The fades are those of the whole result, which starts `out0` seconds before this playback.
fn open_audio(volume: Arc<AtomicU32>, gains: Arc<Gains>, slots: Vec<usize>, fades: Fades, out0: f64) -> Option<(AudioOut, u16)> {
    let device = cpal::default_host().default_output_device()?;
    let supported = device.default_output_config().ok()?;
    if supported.sample_format() != SampleFormat::F32 {
        return None;
    }
    let config: cpal::StreamConfig = supported.into();
    let (rate, channels) = (config.sample_rate, config.channels);
    let lanes = slots.into_iter().map(|slot| Lane { slot, ..Default::default() }).collect();
    let state = Arc::new(Mutex::new(AudioState { lanes, ..Default::default() }));
    let shared = state.clone();
    let ch = channels as usize;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                data.fill(0.);
                let Ok(mut s) = shared.lock() else { return };
                if !s.go {
                    return;
                }
                let vol = f32::from_bits(volume.load(Relaxed));
                // As far as every track that is still coming has samples. After the sound ends the
                // clock keeps running in silence.
                let ended = s.lanes.iter().all(|l| l.eof);
                let ready = s.lanes.iter().filter(|l| !l.eof).map(|l| l.queue.len()).min().unwrap_or(0);
                let n = if ended { data.len() } else { ready.min(data.len()) / ch * ch };
                for lane in s.lanes.iter_mut() {
                    let g = vol * gains.get(lane.slot);
                    let k = n.min(lane.queue.len());
                    for (out, v) in data.iter_mut().zip(lane.queue.drain(..k)) {
                        *out += v * g;
                    }
                }
                if !fades.keep.is_empty() {
                    for (i, frame) in data[..n].chunks_mut(ch).enumerate() {
                        let g = fades.level_out(out0 + (s.played + i as u64) as f64 / rate as f64);
                        frame.iter_mut().for_each(|v| *v *= g);
                    }
                }
                s.block = (n / ch) as u64;
                s.played += s.block;
                s.at = Some(Instant::now());
            },
            |_| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some((AudioOut { _stream: stream, state, rate }, channels))
}

/// A track that is heard, and where its volume is.
#[derive(Clone, PartialEq, Debug)]
pub struct Sound {
    pub source: Source,
    pub fit: Fit,
    pub slot: usize,
    /// See `Track::offset`.
    pub offset: f64,
    /// The part of its own time that is heard.
    pub window: (f64, f64),
}

impl Sound {
    pub fn over(&self) -> bool {
        matches!(self.source, Source::File(_)) && self.fit == Fit::Result
    }
}

/// How the preview is decoded.
#[derive(Clone, PartialEq, Debug)]
pub struct Preview {
    pub size: (u32, u32),
    /// ffmpeg filters; the video ones end at `size`.
    pub video: String,
    pub audio: String,
    /// For tracks that play at their own pace: the same without the speed.
    pub audio_over: String,
    pub audio_fades: Fades,
    pub sounds: Vec<Sound>,
    /// Ranges to play; the rest is jumped over. Empty: everything.
    pub keep: Vec<(f64, f64)>,
    pub speed: f64,
    /// Frames per second chosen for the export.
    pub fps: Option<u32>,
    pub blur: Blur,
    /// Show one frame out of this many.
    pub divide: u32,
}

impl Default for Preview {
    fn default() -> Self {
        let (video, audio, audio_over, audio_fades) = Default::default();
        Self {
            size: (2, 2),
            video,
            audio,
            audio_over,
            audio_fades,
            sounds: vec![],
            keep: vec![],
            speed: 1.,
            fps: None,
            blur: Blur::Off,
            divide: 1,
        }
    }
}

impl Preview {
    /// Frames a second on screen: what the export has, unless this computer could not keep up.
    fn rate(&self, source: f64) -> f64 {
        let source = source.max(1.);
        let out = match self.fps {
            Some(f) => (f as f64).min(source * self.speed),
            None => source * self.speed.min(1.),
        };
        out / self.divide.max(1) as f64
    }

    /// All filters, for a source of `source` frames a second.
    fn filters(&self, source: f64) -> String {
        let fps = self.rate(source);
        let pace = if self.speed == 1. { String::new() } else { format!("setpts=PTS/{},", self.speed) };
        let from = source.max(1.) * self.speed;
        let video = &self.video;
        match if self.keyframes() { Blur::Off } else { self.blur } {
            Blur::Off => format!("{pace}fps={fps},{video}"),
            Blur::Blend => format!("{pace}{},{video}", motion::filter(Blur::Blend, from, fps)),
            // Last, on as few pixels as possible. More than two frames for each one would not show.
            b => {
                let from = from.min(fps * 2.);
                let blur = motion::filter(b, from, fps);
                let (w, h) = self.size;
                // It drops the last line of an odd size: give it one more to drop.
                let (more, back) = if w % 2 + h % 2 == 0 {
                    Default::default()
                } else {
                    let (x, y) = (w % 2, h % 2);
                    let (w2, h2) = (w + x, h + y);
                    let more = format!(",format=yuv444p,pad={w2}:{h2},fillborders=0:{x}:0:{y}:smear");
                    (more, format!(",format=bgr0,crop={w}:{h}:0:0"))
                };
                format!("{pace}fps={from},{video}{more},{blur}{back}")
            }
        }
    }

    /// ffmpeg needs the graphics card.
    pub fn on_gpu(&self) -> bool {
        motion::on_gpu(self.blur) && !self.keyframes()
    }

    /// Where to start reading, and the filters, for the one frame at source time `at`.
    pub fn still(&self, source: f64, at: f64) -> (f64, String) {
        if self.blur == Blur::Off {
            return (at, self.video.clone());
        }
        // The blur needs the frames before it.
        let one = Self { divide: 1, ..self.clone() };
        let fps = one.rate(source);
        let from = (at - 4. / fps * self.speed).max(0.);
        let n = ((at - from) / self.speed * fps).round();
        (from, format!("{},trim=start_frame={n}", one.filters(source)))
    }

    /// Decoding is what is too slow: show keyframes only.
    fn keyframes(&self) -> bool {
        self.divide > 8 || self.divide > 1 && self.speed >= 4.
    }
}

/// Processes that belong to one player. Stopping it kills them all.
#[derive(Clone, Default)]
struct Processes {
    stop: Arc<AtomicBool>,
    children: Arc<Mutex<Vec<Child>>>,
}

impl Processes {
    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    fn spawn(&self, mut command: Command) -> Option<ChildStdout> {
        let mut all = self.children.lock().ok()?;
        if self.stopped() {
            return None;
        }
        all.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let out = child.stdout.take();
        all.push(child);
        out
    }

    fn kill(&self) {
        self.stop.store(true, Relaxed);
        if let Ok(mut all) = self.children.lock() {
            for c in all.iter_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
            all.clear();
        }
    }
}

/// One source per piece, one after the other. The next is started early, so there is no gap.
fn lane_of<T>(
    pieces: &[(f64, f64)],
    speed: f64,
    processes: &Processes,
    start: impl Fn(usize) -> Option<T>,
    mut each: impl FnMut(usize, T) -> bool,
) {
    let mut ready = VecDeque::new();
    let mut next = 0;
    for i in 0..pieces.len() {
        // A short piece is over before the one behind it could start.
        let short = |j: usize| (pieces[j].1 - pieces[j].0) / speed < 0.6;
        while next < pieces.len() && (next <= i + 1 || next <= i + 3 && short(next - 1)) {
            ready.push_back(start(next));
            next += 1;
        }
        let Some(Some(one)) = ready.pop_front() else { return };
        if processes.stopped() || !each(i, one) {
            return;
        }
    }
}

/// What one track plays, in order.
struct Feed {
    lane: usize,
    path: PathBuf,
    /// Among the sound streams of the file.
    stream: usize,
    /// Of the file, in its own time. What lies outside `window` is silence.
    pieces: Vec<(f64, f64)>,
    window: (f64, f64),
    speed: f64,
    /// The last piece goes on to the end of the file.
    open_end: bool,
    filters: String,
}

impl Feed {
    /// Fills its lane until the pieces are over or the player stops.
    fn run(self, inside: bool, procs: &Processes, state: &Mutex<AudioState>, rate: u32, channels: u16) {
        let Feed { lane, path, stream, pieces: all, window: (lo, hi), speed, open_end, filters } = self;
        let per_second = rate as usize * channels as usize;
        let limit = per_second; // one second
        let want = |i: usize| ((all[i].1 - all[i].0) / speed * rate as f64).round() as usize * channels as usize;
        // Put samples of piece `i` in the queue. `count`: how many it already had.
        let queue = |i: usize, count: &mut usize, samples: &mut dyn Iterator<Item = f32>| {
            let (last, want) = (i + 1 == all.len(), want(i));
            if let Ok(mut s) = state.lock() {
                let q = &mut s.lanes[lane].queue;
                for v in samples {
                    // Exactly as long as its pictures: the sound is the clock.
                    if last || *count < want {
                        q.push_back(v);
                        *count += 1;
                    }
                }
            }
            while !procs.stopped() && state.lock().is_ok_and(|s| s.lanes[lane].queue.len() > limit) {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let wanted = |i: usize, count: usize| !procs.stopped() && (i + 1 == all.len() || count < want(i));
        let fill = |i: usize, count: usize| {
            if i + 1 < all.len() && count < want(i) && !procs.stopped()
                && let Ok(mut s) = state.lock()
            {
                s.lanes[lane].queue.extend(std::iter::repeat_n(0., want(i) - count));
            }
        };
        let from = |i: usize| all[i].0.max(lo);
        let to = |i: usize| match open_end && i + 1 == all.len() && hi == f64::INFINITY {
            true => None,
            false => Some(all[i].1.min(hi).max(from(i))),
        };
        // Nothing of the track plays in this piece.
        let empty = |i: usize| to(i).is_some_and(|b| b - from(i) < 0.001);
        // Silence for the part of a piece before the track starts.
        let lead = |i: usize, count: &mut usize| {
            let n = ((lo - all[i].0).max(0.) / speed * rate as f64).round() as usize * channels as usize;
            let n = n.min(want(i));
            if n > 0 {
                queue(i, count, &mut std::iter::repeat_n(0., n));
            }
        };
        let chain = if inside { libav::sound_filters(&filters, channels as usize, rate) } else { None };
        if let Some(chain) = chain {
            let start = |i: usize| {
                if empty(i) {
                    return Some(None);
                }
                let read = libav::Read {
                    path: path.clone(),
                    kind: libav::Kind::Audio(stream),
                    from: from(i),
                    to: to(i),
                    near: false,
                    filters: chain.clone(),
                    stop: procs.stop.clone(),
                };
                Some(Some(read.sound(channels as usize, 16)))
            };
            lane_of(&all, speed, procs, start, |i, blocks| {
                let mut count = 0;
                lead(i, &mut count);
                while wanted(i, count)
                    && let Some(Ok(block)) = blocks.as_ref().map(|b| b.recv())
                {
                    queue(i, &mut count, &mut block.into_iter());
                }
                fill(i, count);
                true
            });
        } else {
            let command = |i: usize| {
                let a = from(i);
                let mut c = ffmpeg::command("ffmpeg");
                c.args(["-v", "error", "-ss", &format!("{a:.3}")]);
                if let Some(b) = to(i) {
                    c.args(["-t", &format!("{:.3}", (b - a).max(0.001))]);
                }
                c.arg("-i").arg(&path);
                c.args(["-map", &format!("0:a:{stream}"), "-vn"]);
                if !filters.is_empty() {
                    c.args(["-af", &filters]);
                }
                c.args(["-ac", &channels.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "-"]);
                c
            };
            let start = |i: usize| if empty(i) { Some(None) } else { procs.spawn(command(i)).map(Some) };
            lane_of(&all, speed, procs, start, |i, mut pipe| {
                let mut buf = [0u8; 16384];
                let mut rest: Vec<u8> = vec![];
                let mut count = 0;
                lead(i, &mut count);
                while let Some(pipe) = pipe.as_mut().filter(|_| wanted(i, count)) {
                    match pipe.read(&mut buf) {
                        Ok(n) if n > 0 => rest.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                    let whole = rest.len() / 4 * 4;
                    let mut samples = rest[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                    queue(i, &mut count, &mut samples);
                    rest.drain(..whole);
                }
                fill(i, count);
                true
            });
        }
        if let Ok(mut s) = state.lock() {
            s.lanes[lane].eof = true;
        }
    }
}

pub struct Playback {
    /// Where it started, in source time.
    pub start: f64,
    pub divide: u32,
    pub speed: f64,
    pub keyframes: bool,
    fps: f64,
    /// Played in order. Positions count through them, as if the rest of the file did not exist.
    pieces: Vec<(f64, f64)>,
    total: f64,
    frames: Receiver<(f64, Frame)>,
    next: Option<(f64, Frame)>,
    done: bool,
    audio: Option<AudioOut>,
    began: Option<Instant>,
    /// Position of the newest frame taken from ffmpeg.
    last: f64,
    drawn: Instant,
    processes: Processes,
}

pub struct Tick {
    pub time: f64,
    pub frame: Option<Frame>,
    pub ended: bool,
}

impl Playback {
    pub fn start(
        path: &Path,
        info: &MediaInfo,
        at: f64,
        look: &Preview,
        volume: Arc<AtomicU32>,
        gains: Arc<Gains>,
    ) -> Result<Self, String> {
        let (w, h) = look.size;
        let whole = [(0., info.duration)];
        let pieces = segments::ahead(if look.keep.is_empty() { &whole } else { &look.keep }, at);
        let (Some(&(start, _)), Some(&(_, end))) = (pieces.first(), pieces.last()) else {
            return Err("Nothing is left to play.".into());
        };
        let (fps, speed, divide, keyframes) = (look.rate(info.fps), look.speed, look.divide, look.keyframes());
        let processes = Processes::default();
        let open_end = end > info.duration - 0.01;
        // Reads one piece of the file.
        let read = {
            let (path, pieces) = (path.to_path_buf(), pieces.clone());
            move |i: usize, before: &[&str]| {
                let (a, b) = pieces[i];
                let mut c = ffmpeg::command("ffmpeg");
                c.args(["-v", "error"]).args(before).args(["-ss", &format!("{a:.3}")]);
                // The last frames of a file can lie past its stated length.
                if !(open_end && i + 1 == pieces.len()) {
                    c.args(["-t", &format!("{:.3}", b - a)]);
                }
                c.arg("-i").arg(&path);
                c
            }
        };

        let inside = libav::available();
        // The same, inside the app.
        let part = {
            let (path, pieces, stop) = (path.to_path_buf(), pieces.clone(), processes.stop.clone());
            move |i: usize, kind: libav::Kind, filters: String| {
                let (a, b) = pieces[i];
                let to = (!(open_end && i + 1 == pieces.len())).then_some(b);
                libav::Read { path: path.clone(), kind, from: a, to, near: false, filters, stop: stop.clone() }
            }
        };

        let filters = look.filters(info.fps);
        let gpu = look.on_gpu();
        let (tx, frames) = sync_channel(4);
        let (all, procs, get, take) = (pieces.clone(), processes.clone(), read.clone(), part.clone());
        std::thread::spawn(move || {
            if inside {
                let kind = if keyframes { libav::Kind::Keyframes } else { libav::Kind::Video };
                let filters = format!("{filters},format=bgra");
                let start = |i: usize| Some(take(i, kind, filters.clone()).frames((w, h), 4));
                let mut base = 0.;
                lane_of(&all, speed, &procs, start, |i, frames| {
                    let len = all[i].1 - all[i].0;
                    for (t, frame) in frames {
                        let into = (t * speed).max(0.);
                        if into >= len && i + 1 < all.len() {
                            break;
                        }
                        if tx.send((base + into, frame)).is_err() {
                            return false;
                        }
                    }
                    base += len;
                    true
                });
                return;
            }
            let command = |i: usize| {
                let first: &[&str] = if keyframes { &["-skip_frame", "nokey"] } else { &[] };
                let mut c = get(i, if gpu { &motion::DEVICE } else { first });
                c.args(["-map", "0:v:0", "-an", "-vf", &filters]).args(["-pix_fmt", "bgra", "-f", "rawvideo", "-"]);
                c
            };
            let mut base = 0.;
            lane_of(&all, speed, &procs, |i| procs.spawn(command(i)), |i, mut pipe| {
                let len = all[i].1 - all[i].0;
                for n in 0u64.. {
                    let into = n as f64 / fps * speed;
                    // Rounding can give a piece one frame more than fits.
                    if into >= len && i + 1 < all.len() {
                        break;
                    }
                    let mut buf = vec![0u8; w as usize * h as usize * 4];
                    if pipe.read_exact(&mut buf).is_err() {
                        break;
                    }
                    let Some(frame) = ffmpeg::to_frame(buf, w, h) else { return false };
                    if tx.send((base + into, frame)).is_err() {
                        return false;
                    }
                }
                base += len;
                true
            });
        });

        let mut audio = None;
        let slots = look.sounds.iter().map(|s| s.slot).collect();
        // Where this playback is in the result, for the fades and for tracks laid over it.
        let kept: f64 = if look.keep.is_empty() { info.duration } else { look.keep.iter().map(|(a, b)| b - a).sum() };
        let ahead: f64 = pieces.iter().map(|(a, b)| b - a).sum();
        let out0 = (kept - ahead).max(0.) / speed;
        if !look.sounds.is_empty()
            && let Some((out, channels)) = open_audio(volume, gains, slots, look.audio_fades.clone(), out0)
        {
            for (lane, sound) in look.sounds.iter().enumerate() {
                let (file, stream) = match &sound.source {
                    Source::Inside(n) => (path.to_path_buf(), *n),
                    Source::File(p) => (p.clone(), 0),
                };
                // In the track's own time; outside its window there is silence.
                let (off, window) = (sound.offset, sound.window);
                let job = match sound.over() {
                    true => Feed {
                        lane,
                        path: file,
                        stream,
                        pieces: vec![(out0 - off, out0 - off + ahead / speed)],
                        window,
                        speed: 1.,
                        open_end: false,
                        filters: look.audio_over.clone(),
                    },
                    false => Feed {
                        lane,
                        path: file,
                        stream,
                        pieces: pieces.iter().map(|(a, b)| (a - off, b - off)).collect(),
                        window,
                        speed,
                        open_end,
                        filters: look.audio.clone(),
                    },
                };
                let (procs, state, rate) = (processes.clone(), out.state.clone(), out.rate);
                std::thread::spawn(move || job.run(inside, &procs, &state, rate, channels));
            }
            audio = Some(out);
        }
        Ok(Self {
            start,
            divide,
            speed,
            keyframes,
            fps,
            total: pieces.iter().map(|(a, b)| b - a).sum(),
            pieces,
            frames,
            next: None,
            done: false,
            audio,
            began: None,
            last: 0.,
            drawn: Instant::now(),
            processes,
        })
    }

    /// Position in the pieces, in source seconds.
    fn position(&self) -> f64 {
        let elapsed = match (&self.audio, self.began) {
            (_, None) => 0.,
            // The device takes blocks of about 10 ms: glide through each, or no more than
            // a hundred frames a second could ever be shown.
            (Some(a), _) => a.state.lock().map_or(0., |s| {
                let block = s.block as f64 / a.rate as f64;
                let into = s.at.map_or(0., |t| t.elapsed().as_secs_f64().min(block));
                (s.played - s.block) as f64 / a.rate as f64 + into
            }),
            (None, Some(t)) => t.elapsed().as_secs_f64(),
        };
        (elapsed * self.speed).min(self.total)
    }

    /// Source time at a position.
    fn source(&self, position: f64) -> f64 {
        let mut left = position;
        for &(a, b) in &self.pieces {
            if left < b - a {
                return a + left;
            }
            left -= b - a;
        }
        self.pieces.last().map_or(0., |p| p.1)
    }

    /// Wait for the first frame without starting the clock. `Some(false)`: there will be none.
    pub fn ready(&mut self) -> Option<bool> {
        if self.next.is_none() && !self.done {
            match self.frames.try_recv() {
                Ok(f) => self.next = Some(f),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.done = true,
            }
        }
        if self.next.is_some() { Some(true) } else { self.done.then_some(false) }
    }

    /// The window was not drawn for a while (minimised), so frames piled up.
    pub fn slept(&self) -> bool {
        self.began.is_some() && self.drawn.elapsed() > Duration::from_millis(700)
    }

    /// Frames come later than the clock needs them.
    pub fn behind(&self) -> bool {
        let Some(began) = self.began else { return false };
        // The first moments are still filling the pipe.
        let late = (self.position() - self.last) / self.speed;
        began.elapsed().as_secs_f64() > 1. && late > 0.25 && self.position() < self.total && !self.done
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// Call once per drawn frame.
    pub fn tick(&mut self) -> Tick {
        self.drawn = Instant::now();
        let mut time = self.position();
        let mut shown = None;
        loop {
            if self.next.is_none() && !self.done {
                match self.frames.try_recv() {
                    Ok(f) => self.next = Some(f),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => self.done = true,
                }
            }
            if self.began.is_none() && self.next.is_some() {
                self.began = Some(Instant::now());
                if let Some(a) = &self.audio
                    && let Ok(mut s) = a.state.lock()
                {
                    s.go = true;
                }
            }
            match &self.next {
                Some((pts, _)) if *pts <= time + 0.004 * self.speed => shown = self.next.take().map(|(at, f)| {
                    self.last = at;
                    f
                }),
                _ => break,
            }
        }
        // Video is over: do not wait for a longer or stalled audio track.
        let ended = self.done && self.next.is_none() && shown.is_none();
        if ended {
            // Nothing ever came out (a refused filter): stay where it started.
            time = if self.began.is_some() { self.total } else { 0. };
        }
        Tick { time: self.source(time), frame: shown, ended }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.processes.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_to_the_end_in_real_time() {
        let file = std::env::temp_dir().join(format!("trimmify-play-{}.mp4", std::process::id()));
        let ok = ffmpeg::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=3"])
            .args(["-f", "lavfi", "-i", "sine=440:d=3", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(ok.success());
        let info = ffmpeg::probe(&file).unwrap();
        let volume = Arc::new(AtomicU32::new(0f32.to_bits()));
        let gains = Arc::new(Gains::default());
        let first = vec![Sound { source: Source::Inside(0), fit: Fit::Video, slot: 0, offset: 0., window: (0., f64::INFINITY) }];
        for (speed, fps, seconds, frames) in [(1., None, 2., 45), (2., None, 1., 22), (0.5, None, 4., 45), (1., Some(10), 2., 15)] {
            let look = Preview {
                size: (320, 180),
                video: crate::presets::preview_video(&["gray".into()], "", crate::presets::View { size: (320, 180), ..Default::default() }),
                audio: crate::presets::preview_audio(&["half".into()], "", speed),
                audio_over: String::new(),
                audio_fades: Fades::new(&["fade-in".into()], Default::default(), vec![(0., 3.)], speed),
                sounds: first.clone(),
                keep: vec![],
                speed,
                fps,
                blur: Blur::Off,
                divide: 1,
            };
            let mut p = Playback::start(&file, &info, 1., &look, volume.clone(), gains.clone()).unwrap();
            let t0 = Instant::now();
            let mut shown = 0;
            let mut before = 0.;
            loop {
                let t = p.tick();
                shown += t.frame.is_some() as u32;
                assert!(t.time >= before, "back from {before} to {}", t.time);
                before = t.time;
                if t.ended {
                    break;
                }
                assert!(t0.elapsed().as_secs() < 12, "stuck at {}", t.time);
                std::thread::sleep(Duration::from_millis(8));
            }
            let took = t0.elapsed().as_secs_f64();
            println!("audio={} speed={speed} shown={shown} took={took:.2}s", p.audio.is_some());
            assert!((seconds - 0.2..seconds + 1.5).contains(&took), "{speed}: {took}");
            assert!((frames..=62).contains(&shown), "{speed}: {shown}");
        }
        // Three pieces with gaps: 0.5 + 0.2 + 0.6 s. Never shows a time in between.
        for speed in [1., 2.] {
            let look = Preview {
                size: (320, 180),
                video: "scale=320:180".into(),
                audio: crate::presets::preview_audio(&[], "", speed),
                sounds: first.clone(),
                keep: vec![(0.2, 0.7), (1.1, 1.3), (2.4, 3.)],
                speed,
                ..Default::default()
            };
            let mut p = Playback::start(&file, &info, 0., &look, volume.clone(), gains.clone()).unwrap();
            assert_eq!(p.start, 0.2);
            let t0 = Instant::now();
            let (mut shown, mut seen) = (0, vec![]);
            loop {
                let t = p.tick();
                shown += t.frame.is_some() as u32;
                assert!(segments::inside(&look.keep, t.time), "{}", t.time);
                seen.push(t.time);
                if t.ended {
                    break;
                }
                assert!(t0.elapsed().as_secs() < 8, "stuck at {}", t.time);
                std::thread::sleep(Duration::from_millis(5));
            }
            let took = t0.elapsed().as_secs_f64();
            println!("pieces speed={speed} shown={shown} took={took:.2}s");
            assert!(seen.is_sorted() && *seen.last().unwrap() > 2.95);
            assert!((1.3 / speed - 0.1..1.3 / speed + 1.2).contains(&took), "{took}");
            assert!(shown as f64 > 1.3 * 30. / speed * 0.75, "{shown}");
            drop(p);
        }
        // The file's sound and music laid over it, mixed, through two pieces.
        let music = std::env::temp_dir().join(format!("trimmify-play-{}.mp3", std::process::id()));
        let ok = ffmpeg::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=300:d=10:sample_rate=44100", "-c:a", "libmp3lame"])
            .arg(&music)
            .status()
            .unwrap();
        assert!(ok.success());
        let both = vec![
            Sound { source: Source::Inside(0), fit: Fit::Video, slot: 0, offset: 0., window: (0., f64::INFINITY) },
            // Starts half a second after the playback.
            Sound { source: Source::File(music.clone()), fit: Fit::Result, slot: 1, offset: 0.5 + 0.3, window: (0., f64::INFINITY) },
        ];
        for speed in [1., 2.] {
            let look = Preview {
                size: (320, 180),
                video: "scale=320:180".into(),
                audio: crate::presets::preview_audio(&[], "", speed),
                audio_fades: Fades::new(&["fade-out".into()], Default::default(), vec![(0.2, 1.2), (1.6, 2.6)], speed),
                sounds: both.clone(),
                keep: vec![(0.2, 1.2), (1.6, 2.6)],
                speed,
                ..Default::default()
            };
            let mut p = Playback::start(&file, &info, 0.5, &look, volume.clone(), gains.clone()).unwrap();
            assert!(p.audio.is_some());
            let t0 = Instant::now();
            while !p.tick().ended {
                assert!(t0.elapsed().as_secs() < 8, "stuck");
                std::thread::sleep(Duration::from_millis(5));
            }
            let took = t0.elapsed().as_secs_f64();
            println!("mixed speed={speed} took={took:.2}s");
            assert!((1.7 / speed - 0.1..1.7 / speed + 1.2).contains(&took), "{took}");
        }
        std::fs::remove_file(music).ok();
        let empty = Preview { keep: vec![(0.2, 0.7)], ..Default::default() };
        assert!(Playback::start(&file, &info, 2., &empty, volume.clone(), gains.clone()).is_err());
        let blurred = Preview { size: (866, 487), blur: Blur::Strong, video: "null".into(), ..Default::default() };
        assert!(blurred.filters(60.).contains("pad=866:488") && blurred.on_gpu());
        assert!(!Preview { size: (866, 488), ..blurred.clone() }.filters(60.).contains("pad"));
        let (from, f) = blurred.still(60., 1.);
        assert!((from - 56. / 60.).abs() < 1e-6 && f.ends_with("trim=start_frame=4"), "{from} {f}");
        assert_eq!(blurred.still(60., 0.).0, 0.);
        let slow = |divide, speed| Preview { divide, speed, ..Default::default() }.keyframes();
        assert!(!slow(8, 1.) && slow(16, 1.) && slow(2, 10.) && !slow(1, 100.));
        std::fs::remove_file(file).ok();
    }
}

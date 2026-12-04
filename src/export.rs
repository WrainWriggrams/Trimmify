//! Builds the ffmpeg command line. Pure functions, no processes here.
use crate::{
    compose,
    crop::CropPx,
    ffmpeg::MediaInfo,
    motion,
    presets::{self, Quality},
    settings::Options,
    sound::{self, Source, Track},
    text::{self, Spans, Text},
    upscale::Upscale,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub const ENCODERS: [&str; 6] = ["h264_nvenc", "hevc_nvenc", "av1_nvenc", "libx264", "libx265", "copy"];
pub const RESOLUTIONS: [(u32, u32); 8] = [
    (640, 480),
    (1280, 720),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (720, 1280),
    (1080, 1920),
    (2160, 3840),
];
pub const FPS: [u32; 10] = [10, 20, 24, 30, 60, 90, 120, 144, 180, 240];
pub const INPUT_EXTS: [&str; 7] = ["mp4", "avi", "mov", "dvr", "webm", "mkv", "m4v"];
pub const OUTPUT_EXTS: [&str; 9] = ["mp4", "mkv", "mov", "avi", "webm", "png", "jpg", "webp", "avif"];
const AUDIO_KBPS: f64 = 160.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Video,
    Image,
    Animated,
}

pub fn kind(ext: &str) -> Kind {
    match ext {
        "png" | "jpg" => Kind::Image,
        "webp" | "avif" => Kind::Animated,
        _ => Kind::Video,
    }
}

pub struct Job<'a> {
    pub input: &'a Path,
    pub info: &'a MediaInfo,
    pub keep: &'a [(f64, f64)],
    pub crop: Option<CropPx>,
    pub playhead: f64,
    pub texts: &'a [Text],
    /// Empty: the first sound stream of the file, as it is.
    pub sound: &'a [Track],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub key: String,
    pub tokens: Vec<String>,
    /// Required groups cannot be switched off.
    pub required: bool,
}

/// Encoder that is really used: webm and avif containers only take AV1 here.
pub fn effective_encoder(o: &Options) -> &str {
    match (o.output_ext.as_str(), o.encoder.as_str()) {
        ("avif", e) if e != "av1_nvenc" => "libsvtav1",
        ("webm", e) if e != "av1_nvenc" && e != "copy" => "libsvtav1",
        (_, e) => e,
    }
}

pub fn out_duration(o: &Options, keep: &[(f64, f64)]) -> f64 {
    let d: f64 = keep.iter().map(|(a, b)| b - a).sum();
    (d / o.speed.max(0.01)).max(0.01)
}

pub fn has_audio(o: &Options, info: &MediaInfo, tracks: &[Track]) -> bool {
    sound::any(info, tracks) && !o.no_audio && kind(&o.output_ext) == Kind::Video
}

/// Video bitrate (kbit/s) that keeps the file under the size limit. May be <= 0 when impossible.
pub fn target_kbps(o: &Options, info: &MediaInfo, keep: &[(f64, f64)], tracks: &[Track]) -> f64 {
    let total = o.size_mb * 8192. / out_duration(o, keep);
    let audio = if has_audio(o, info, tracks) { AUDIO_KBPS } else { 0. };
    (total - audio) * 0.9
}

/// Split like a shell would: spaces separate, quotes group.
pub fn tokenize(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                has = true;
            }
            None if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            None => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// When each text is on screen, in the export.
pub fn spans(o: &Options, job: &Job) -> Spans {
    match kind(&o.output_ext) {
        Kind::Image => Spans::Still(job.playhead),
        _ => Spans::new(job.keep, o.speed),
    }
}

/// What runs before the main ffmpeg when an AI enlarges the frames in between.
#[derive(Clone, Debug)]
pub struct Front {
    /// Writes the cut, cropped and paced frames to its output.
    pub args: Vec<String>,
    /// Of those frames. The main ffmpeg gets them twice as big.
    pub size: (u32, u32),
    pub upscale: Upscale,
}

/// Crop, speed and frame rate: before the AI, so it has less to do.
fn early(o: &Options, job: &Job) -> Vec<String> {
    let mut vf: Vec<String> = job.crop.map(|c| c.filter()).into_iter().collect();
    vf.extend(pace(o, job));
    vf
}

fn out_fps(o: &Options, info: &MediaInfo) -> f64 {
    o.fps.map_or(info.fps * o.speed.min(1.), |f| f as f64)
}

fn pace(o: &Options, job: &Job) -> Vec<String> {
    let mut vf = vec![];
    if kind(&o.output_ext) == Kind::Image {
        return vf;
    }
    if (o.speed - 1.).abs() > 1e-6 {
        vf.push(format!("setpts=PTS/{}", num(o.speed)));
    }
    let blur = motion::filter(o.blur, job.info.fps * o.speed, out_fps(o, job.info));
    if !blur.is_empty() {
        vf.push(blur);
    } else if let Some(fps) = o.fps {
        vf.push(format!("fps={fps}"));
    }
    vf
}

fn full_range(info: &MediaInfo) -> &'static str {
    if info.color[0] == "pc" { "pc" } else { "tv" }
}

/// What the colors are made with, as players see it.
fn matrix(info: &MediaInfo) -> &'static str {
    match info.color[1].as_str() {
        "smpte170m" | "bt470bg" => "bt601",
        "bt2020nc" | "bt2020c" => "bt2020",
        "" | "unknown" if info.height.min(info.width) < 720 => "bt601",
        _ => "bt709",
    }
}

pub fn front(o: &Options, job: &Job) -> Option<Front> {
    if !o.upscale.on() {
        return None;
    }
    let (first, last) = (job.keep.first()?.0, job.keep.last()?.1);
    let image = kind(&o.output_ext) == Kind::Image;
    let mut vf = early(o, job);
    if !image {
        // Raw frames carry no times.
        vf.push(format!("fps={}", num(out_fps(o, job.info))));
    }
    let size = compose::shape(o, (job.info.width, job.info.height), job.crop).part;
    let (matrix, range) = (matrix(job.info), full_range(job.info));
    vf.push(format!("scale=in_color_matrix={matrix}:in_range={range}:out_range=pc,format=gbrp,setsar=1"));
    let mut args = strs(&["-v", "error"]);
    if motion::on_gpu(o.blur) && !image {
        args.extend(strs(&motion::DEVICE));
    }
    let start = if image { job.playhead } else { first };
    args.extend(["-ss".into(), num(start)]);
    if !image && job.keep.len() == 1 {
        args.extend(["-t".into(), num(last - first)]);
    }
    args.extend(["-i".into(), job.input.to_string_lossy().to_string()]);
    if image || job.keep.len() == 1 {
        args.extend(["-map".into(), "0:v:0".into(), "-vf".into(), vf.join(",")]);
        if image {
            args.extend(strs(&["-frames:v", "1"]));
        }
    } else {
        let mut fc = String::new();
        for (i, (a, b)) in job.keep.iter().enumerate() {
            let (a, b) = (num(a - first), num(b - first));
            fc += &format!("[0:v:0]trim=start={a}:end={b},setpts=PTS-STARTPTS[v{i}];");
        }
        fc.extend((0..job.keep.len()).map(|i| format!("[v{i}]")));
        fc += &format!("concat=n={}:v=1:a=0,{}[outv]", job.keep.len(), vf.join(","));
        args.extend(["-filter_complex".into(), fc, "-map".into(), "[outv]".into()]);
    }
    args.extend(strs(&["-an", "-f", "rawvideo", "-pix_fmt", "gbrp", "pipe:1"]));
    Some(Front { args, size, upscale: o.upscale })
}

/// The enlarged frames back in the colors of the source.
fn back(o: &Options, info: &MediaInfo) -> Option<String> {
    let range = full_range(info);
    let tag = |v: &str| match v {
        "" | "gbr" | "reserved" => "unknown".to_string(),
        v => v.to_string(),
    };
    o.upscale.on().then(|| {
        let [r, space, primaries, transfer] = &info.color;
        let matrix = matrix(info);
        format!(
            "scale=out_color_matrix={matrix}:out_range={range},format=yuv420p,\
             setparams=range={}:colorspace={}:color_primaries={}:color_trc={}",
            tag(r),
            tag(space),
            tag(primaries),
            tag(transfer)
        )
    })
}

/// A piece of a track that comes in as an input of its own: added files, and streams of the video
/// that were cut, trimmed or moved.
struct Placed<'a> {
    track: &'a Track,
    /// Among the sound streams of its input.
    stream: usize,
    args: Vec<String>,
    /// How long to wait for it, in seconds of its own pace.
    wait: f64,
}

fn placed<'a>(o: &Options, job: &Job<'a>) -> Vec<Placed<'a>> {
    let (first, last) = (job.keep.first().map_or(0., |k| k.0), job.keep.last().map_or(0., |k| k.1));
    let total = out_duration(o, job.keep);
    let mut out = vec![];
    for t in job.sound.iter().filter(|t| t.on && !t.whole()) {
        let (path, stream) = match &t.source {
            Source::File(p) => (p.as_path(), 0),
            Source::Inside(n) => (job.input, *n),
        };
        for c in &t.clips {
            let at = t.offset(c, job.keep, o.speed) + c.from;
            // From where the video's piece starts, or from the start of the result.
            let (skip, wait, room) = match t.over() {
                true => (0., at, total - at),
                false => ((first - at).max(0.), (at - first).max(0.), last - first - (at - first).max(0.)),
            };
            let room = room.min(c.len - skip);
            if room <= 0.01 {
                continue;
            }
            let mut args = vec![];
            if c.from + skip > 0. {
                args.extend(["-ss".into(), num(c.from + skip)]);
            }
            args.extend(["-t".into(), num(room), "-i".into(), path.to_string_lossy().to_string()]);
            out.push(Placed { track: t, stream, args, wait });
        }
    }
    out
}

fn sound_inputs(o: &Options, job: &Job) -> Vec<String> {
    placed(o, job).into_iter().flat_map(|p| p.args).collect()
}

/// The chosen tracks mixed into `[outa]`. Untouched streams of the video come from input `file`, which
/// starts at the first piece; the other pieces from input `next` on. What follows the video is cut
/// and sped up with it, then what is laid over the result joins, then `post` runs on all of it.
fn sound_graph(o: &Options, job: &Job, file: usize, next: usize, post: &[String]) -> String {
    let (first, last) = (job.keep.first().map_or(0., |k| k.0), job.keep.last().map_or(0., |k| k.1));
    let mut g: Vec<String> = vec![];
    let (mut follow, mut over) = (vec![], vec![]);
    let whole = job.sound.iter().filter(|t| t.on && t.whole()).map(|t| match t.source {
        Source::Inside(n) => (t, format!("[{file}:a:{n}]"), 0.),
        Source::File(_) => unreachable!(),
    });
    let pieces = placed(o, job).into_iter().enumerate().map(|(k, p)| (p.track, format!("[{}:a:{}]", next + k, p.stream), p.wait));
    let mut gaps = false;
    for (k, (t, spec, wait)) in whole.chain(pieces).enumerate() {
        // Silence in front of a late one. adelay would be shorter, but ffmpeg 9.1 waits forever when
        // it is the only sound and the audio bitrate is set.
        let spec = match wait > 0. {
            false => spec,
            true => {
                g.push(format!("{spec}aresample=48000,aformat=channel_layouts=stereo[w{k}]"));
                g.push(format!("anullsrc=r=48000:cl=stereo:d={}[z{k}]", num(wait)));
                g.push(format!("[z{k}][w{k}]concat=n=2:v=0:a=1[l{k}]"));
                format!("[l{k}]")
            }
        };
        let label = match t.volume == 1. {
            true => spec,
            false => {
                g.push(format!("{spec}volume={}[t{k}]", num(t.volume as f64)));
                format!("[t{k}]")
            }
        };
        gaps |= !t.over() && !t.whole();
        if t.over() { over.push(label) } else { follow.push(label) }
    }
    // Pieces can end before the video: silence under them keeps every cut in its place.
    if gaps {
        g.push(format!("anullsrc=r=48000:cl=stereo:d={}[fz]", num(last - first)));
        follow.push("[fz]".into());
    }
    let mut parts = vec![];
    if !follow.is_empty() {
        let mut now = follow[0].clone();
        if follow.len() > 1 {
            g.push(format!("{}amix=inputs={}:normalize=0[fm]", follow.concat(), follow.len()));
            now = "[fm]".into();
        }
        let n = job.keep.len();
        if n > 1 {
            g.push(format!("{now}asplit={n}{}", (0..n).map(|i| format!("[s{i}]")).collect::<String>()));
            for (i, (a, b)) in job.keep.iter().enumerate() {
                let (a, b) = (num(a - first), num(b - first));
                g.push(format!("[s{i}]atrim=start={a}:end={b},asetpts=PTS-STARTPTS[p{i}]"));
            }
            g.push(format!("{}concat=n={n}:v=0:a=1[fc]", (0..n).map(|i| format!("[p{i}]")).collect::<String>()));
            now = "[fc]".into();
        } else if follow.len() > 1 {
            // A file that starts late would make it longer than the video.
            g.push(format!("{now}atrim=end={}[fe]", num(last - first)));
            now = "[fe]".into();
        }
        if (o.speed - 1.).abs() > 1e-6 {
            g.push(format!("{now}atempo={}[ft]", num(o.speed)));
            now = "[ft]".into();
        }
        parts.push(now);
    }
    parts.extend(over);
    let post = if post.is_empty() { "anull".to_string() } else { post.join(",") };
    match parts.len() {
        // Only files that start after the end.
        0 => g.push(format!("anullsrc=r=48000:cl=stereo:d={},{post}[outa]", num(out_duration(o, job.keep)))),
        1 => g.push(format!("{}{post}[outa]", parts[0])),
        n => g.push(format!("{}amix=inputs={n}:normalize=0:duration=longest,{post}[outa]", parts.concat())),
    }
    g.join(";")
}

pub fn build(o: &Options, job: &Job) -> Result<Vec<Group>, String> {
    let kind = kind(&o.output_ext);
    let enc = effective_encoder(o);
    let audio = has_audio(o, job.info, job.sound);
    // More than the first track as it is: mixed in a graph of its own.
    let mixed = audio && !sound::plain(job.sound);
    let old = audio && !mixed;
    let speed_changed = (o.speed - 1.).abs() > 1e-6;
    if !(0.5..=100.).contains(&o.speed) {
        return Err("Speed must be between 0.5 and 100.".into());
    }
    let (first, last) = match (job.keep.first(), job.keep.last()) {
        (Some(f), Some(l)) => (f.0, l.1),
        _ => return Err("Nothing is kept on the timeline.".into()),
    };
    let untouched = job.keep.len() == 1 && first <= 1e-6 && last >= job.info.duration - 1e-3;

    let mut g: Vec<Group> = vec![];
    let mut add = |key: &str, required: bool, tokens: Vec<String>| {
        g.push(Group { key: key.into(), tokens, required })
    };
    let input = job.input.to_string_lossy().to_string();

    // Shared video filters, after trimming.
    let shape = compose::shape(o, (job.info.width, job.info.height), job.crop);
    let ai = o.upscale.on();
    let mut vf: Vec<String> = vec![];
    match back(o, job.info) {
        Some(b) => vf.push(b),
        None => vf.extend(job.crop.map(|c| c.filter())),
    }
    // With blurred edges the canvas is made after the effects.
    if let Some((w, h)) = o.resolution.filter(|_| shape.frame.is_none()) {
        vf.push(match presets::fitted(shape.full, (w, h)) == (w, h) {
            true => format!("scale={w}:{h},setsar=1"),
            false => format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2"),
        });
    }
    if !ai {
        vf.extend(pace(o, job));
    }
    vf.extend(presets::filters(&presets::VIDEO, &o.video_fx));
    if !o.extra_video.trim().is_empty() {
        vf.push(o.extra_video.trim().trim_matches(',').to_string());
    }
    vf.extend(shape.frame.map(|f| f.filter(shape.canvas)));
    vf.extend(text::filters(job.texts, &spans(o, job), shape.canvas));
    let mut af: Vec<String> = vec![];
    if speed_changed && !mixed {
        af.push(format!("atempo={}", num(o.speed)));
    }
    af.extend(presets::filters(&presets::AUDIO, &o.audio_fx));
    if kind != Kind::Image {
        let length = out_duration(o, job.keep);
        vf.extend(presets::fades(&o.video_fx, &o.video_fades, "fade", length));
        af.extend(presets::fades(&o.audio_fx, &o.audio_fades, "afade", length));
    }
    if !o.extra_audio.trim().is_empty() {
        af.push(o.extra_audio.trim().trim_matches(',').to_string());
    }

    if ai && enc != "copy" {
        let frames = format!("{}x{}", shape.full.0, shape.full.1);
        let mut t = strs(&["-f", "rawvideo", "-pixel_format", "gbrp", "-video_size", &frames]);
        t.extend(["-framerate".into(), num(out_fps(o, job.info)), "-i".into(), "pipe:0".into()]);
        add("frames in", true, t);
        let (w, h) = shape.canvas;
        if enc == "h264_nvenc" && kind == Kind::Video && w.max(h) > 4096 {
            return Err(format!("{w} × {h} is too big for h264_nvenc. Pick a resolution up to 4096, or libx264."));
        }
    }
    if kind == Kind::Image {
        if !ai {
            add("ss", false, vec!["-ss".into(), num(job.playhead)]);
            add("i", true, vec!["-i".into(), input]);
        }
        if !vf.is_empty() {
            add("vf", false, vec!["-vf".into(), vf.join(",")]);
        }
        add("frames", true, strs(&["-frames:v", "1", "-update", "1"]));
        if o.output_ext == "jpg" {
            add("q:v", false, strs(&["-q:v", &o.quality.jpg(&o.custom)]));
        }
    } else if enc == "copy" {
        if kind != Kind::Video {
            return Err("copy only works with video containers.".into());
        }
        if job.keep.len() > 1 {
            return Err("copy cannot join several pieces. Keep one range or pick an encoder.".into());
        }
        if !vf.is_empty() || (audio && !af.is_empty()) {
            return Err("copy cannot crop, scale, change speed/FPS, filter, blur, upscale or add text. Pick an encoder.".into());
        }
        let track = match mixed {
            true => sound::single(job.sound).ok_or(
                "copy keeps one track as it is: it cannot mix tracks, change their volume or add sound files. Pick an encoder.",
            )?,
            false => 0,
        };
        if !untouched {
            add("ss/to", false, vec!["-ss".into(), num(first), "-to".into(), num(last)]);
        }
        add("i", true, vec!["-i".into(), input]);
        add("map", false, strs(&["-map", "0:v:0"]));
        if audio {
            add("map audio", false, vec!["-map".into(), format!("0:a:{track}")]);
        }
        add("c", true, strs(&["-c", "copy"]));
        add("ts", false, strs(&["-avoid_negative_ts", "make_zero"]));
    } else {
        if motion::on_gpu(o.blur) && !ai {
            add("device", true, strs(&motion::DEVICE));
        }
        let mut tail = vf.clone();
        if o.output_ext != "webp" {
            // Crops and odd sources can leave odd sizes, which yuv420p encoders reject.
            tail.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
            tail.push("format=yuv420p".into());
        }

        if ai {
            // Only the sound is still needed from the file.
            if audio {
                let (start, length) = (num(first), num(last - first));
                add("sound in", true, vec!["-ss".into(), start, "-t".into(), length, "-i".into(), input]);
            }
            if mixed {
                add("sound files", true, sound_inputs(o, job));
            }
            add("map", true, strs(&["-map", "0:v:0"]));
            add("vf", true, vec!["-vf".into(), tail.join(",")]);
            if mixed {
                let graph = sound_graph(o, job, 1, 2, &af);
                add("filter_complex", true, vec!["-filter_complex".into(), graph, "-map".into(), "[outa]".into()]);
            } else if audio && job.keep.len() == 1 {
                add("map audio", false, strs(&["-map", "1:a:0"]));
                if !af.is_empty() {
                    add("af", false, vec!["-af".into(), af.join(",")]);
                }
            } else if audio {
                let mut fc = String::new();
                for (i, (a, b)) in job.keep.iter().enumerate() {
                    let (a, b) = (num(a - first), num(b - first));
                    fc += &format!("[1:a:0]atrim=start={a}:end={b},asetpts=PTS-STARTPTS[a{i}];");
                }
                fc.extend((0..job.keep.len()).map(|i| format!("[a{i}]")));
                let achain = if af.is_empty() { "anull".into() } else { af.join(",") };
                fc += &format!("concat=n={}:v=0:a=1,{achain}[outa]", job.keep.len());
                add("filter_complex", true, vec!["-filter_complex".into(), fc, "-map".into(), "[outa]".into()]);
            }
        } else if job.keep.len() == 1 {
            if !untouched {
                // Input-side seek: exact because we re-encode, and fast on long files.
                add("ss/t", false, vec!["-ss".into(), num(first), "-t".into(), num(last - first)]);
            }
            add("i", true, vec!["-i".into(), input]);
            if mixed {
                add("sound files", true, sound_inputs(o, job));
            }
            add("map", true, strs(&["-map", "0:v:0"]));
            if old {
                add("map audio", false, strs(&["-map", "0:a:0"]));
            }
            if !tail.is_empty() {
                add("vf", false, vec!["-vf".into(), tail.join(",")]);
            }
            if old && !af.is_empty() {
                add("af", false, vec!["-af".into(), af.join(",")]);
            }
            if mixed {
                let graph = sound_graph(o, job, 0, 1, &af);
                add("filter_complex", true, vec!["-filter_complex".into(), graph, "-map".into(), "[outa]".into()]);
            }
        } else {
            add("ss", true, vec!["-ss".into(), num(first)]);
            add("i", true, vec!["-i".into(), input]);
            if mixed {
                add("sound files", true, sound_inputs(o, job));
            }
            let mut fc = String::new();
            let mut joined = String::new();
            for (i, (a, b)) in job.keep.iter().enumerate() {
                let (a, b) = (num(a - first), num(b - first));
                fc += &format!("[0:v:0]trim=start={a}:end={b},setpts=PTS-STARTPTS[v{i}];");
                joined += &format!("[v{i}]");
                if old {
                    fc += &format!("[0:a:0]atrim=start={a}:end={b},asetpts=PTS-STARTPTS[a{i}];");
                    joined += &format!("[a{i}]");
                }
            }
            let n = job.keep.len();
            let vchain = if tail.is_empty() { "null".into() } else { tail.join(",") };
            if old {
                let achain = if af.is_empty() { "anull".into() } else { af.join(",") };
                fc += &format!(
                    "{joined}concat=n={n}:v=1:a=1[cv][ca];[cv]{vchain}[outv];[ca]{achain}[outa]"
                );
            } else {
                fc += &format!("{joined}concat=n={n}:v=1:a=0[cv];[cv]{vchain}[outv]");
            }
            let mut t = vec!["-filter_complex".into(), fc, "-map".into(), "[outv]".into()];
            if old {
                t.extend(strs(&["-map", "[outa]"]));
            }
            if mixed {
                t.extend(["-filter_complex".into(), sound_graph(o, job, 0, 1, &af), "-map".into(), "[outa]".into()]);
            }
            add("filter_complex", true, t);
        }

        if o.output_ext == "webp" {
            add("c:v", true, strs(&["-c:v", "libwebp_anim"]));
            add("loop", false, strs(&["-loop", "0"]));
            add("quality", false, vec![
                "-quality".into(),
                o.quality.webp(&o.custom).unwrap_or(o.webp_quality).min(100).to_string(),
            ]);
            add("compression_level", false, vec![
                "-compression_level".into(),
                o.webp_level.min(6).to_string(),
            ]);
        } else {
            add("c:v", true, strs(&["-c:v", enc]));
            add("quality", false, o.quality.video(enc, &o.custom));
            // Constant quality, capped so the file stays under the limit.
            if o.quality == Quality::SizeLimit {
                let kbps = target_kbps(o, job.info, job.keep, job.sound);
                if kbps < 20. {
                    return Err(format!(
                        "{} MB is too small for this length. Raise the size, trim more or pick another quality.",
                        num(o.size_mb)
                    ));
                }
                let rate = format!("{}k", kbps.round() as i64);
                add("maxrate", false, vec!["-maxrate".into(), rate.clone()]);
                add("bufsize", false, vec!["-bufsize".into(), rate]);
            }
            if o.output_ext == "avif" {
                add("loop", false, strs(&["-loop", "0"]));
            }
        }
        if audio {
            let codec = match o.output_ext.as_str() {
                "webm" => "libopus",
                "avi" => "libmp3lame",
                _ => "aac",
            };
            add("c:a", false, vec![
                "-c:a".into(),
                codec.into(),
                "-b:a".into(),
                format!("{}k", o.quality.audio_kbps(&o.custom)),
            ]);
        }
    }
    if kind != Kind::Image && !audio {
        add("an", false, strs(&["-an"]));
    }
    if matches!(o.output_ext.as_str(), "mp4" | "mov") {
        add("movflags", false, strs(&["-movflags", "+faststart"]));
        // Apple and phones only play h265 in mp4 with this tag.
        if enc == "libx265" || enc == "hevc_nvenc" {
            add("tag", false, strs(&["-tag:v", "hvc1"]));
        }
    }
    let extra = tokenize(&o.extra_args);
    if !extra.is_empty() {
        add("extra", false, extra);
    }
    Ok(g)
}

pub fn flatten(groups: &[Group], disabled: &HashSet<String>) -> Vec<String> {
    groups
        .iter()
        .filter(|g| g.required || !disabled.contains(&g.key))
        .flat_map(|g| g.tokens.iter().cloned())
        .collect()
}

/// `clip.mp4` -> `clip (1).mp4` when taken.
pub fn free_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    (1..)
        .map(|i| path.with_file_name(format!("{stem} ({i}).{ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use motion::Blur;
    use crate::ffmpeg;

    fn info(audio: bool) -> MediaInfo {
        MediaInfo {
            duration: 10.,
            width: 640,
            height: 360,
            fps: 30.,
            has_audio: audio,
            ..Default::default()
        }
    }

    fn args(
        o: &Options,
        i: &MediaInfo,
        keep: &[(f64, f64)],
        crop: Option<CropPx>,
    ) -> Result<String, String> {
        let job = Job { input: Path::new("in.mp4"), info: i, keep, crop, playhead: 1., texts: &[], sound: &[] };
        build(o, &job).map(|g| flatten(&g, &HashSet::new()).join(" "))
    }

    #[test]
    fn tokens() {
        assert_eq!(
            tokenize("-preset p4  -metadata title=\"a b\" ''"),
            ["-preset", "p4", "-metadata", "title=a b", ""]
        );
    }

    #[test]
    fn untouched_still_applies_filters() {
        let o = Options { speed: 2., fps: Some(24), ..Default::default() };
        let crop = Some(CropPx { x: 0, y: 0, w: 100, h: 100 });
        let a = args(&o, &info(true), &[(0., 10.)], crop).unwrap();
        for part in ["crop=100:100:0:0", "setpts=PTS/2", "fps=24", "atempo=2"] {
            assert!(a.contains(part), "{part} missing in {a}");
        }
        assert!(!a.contains("-ss"), "{a}");
    }

    #[test]
    fn silent_source_never_maps_audio() {
        let a = args(&Options::default(), &info(false), &[(0., 2.), (4., 5.)], None).unwrap();
        assert!(!a.contains("0:a") && a.contains("a=0") && a.contains("-an"), "{a}");
    }

    #[test]
    fn copy_limits() {
        let o = Options { encoder: "copy".into(), ..Default::default() };
        assert!(args(&o, &info(true), &[(1.25, 5.)], None).is_ok());
        assert!(args(&o, &info(true), &[(0., 1.), (2., 3.)], None).is_err());
        assert!(args(&Options { speed: 2., ..o }, &info(true), &[(0., 10.)], None).is_err());
    }

    #[test]
    fn too_small_is_an_error() {
        let o = Options { size_mb: 0.01, quality: Quality::SizeLimit, ..Default::default() };
        assert!(args(&o, &info(true), &[(0., 10.)], None).is_err());
    }

    #[test]
    fn quality_drops_the_cap() {
        let o = Options { size_mb: 0.01, quality: Quality::Best, ..Default::default() };
        let a = args(&o, &info(true), &[(0., 10.)], None).unwrap();
        assert!(!a.contains("maxrate") && a.contains("-cq 16") && a.contains("-b:a 256k"), "{a}");
    }

    #[test]
    fn custom_quality() {
        let custom = presets::Custom { picture: 100, speed: 4, sound: 320, most_mbps: Some(20) };
        let o = Options { encoder: "h264_nvenc".into(), quality: Quality::Custom, custom, ..Default::default() };
        let a = args(&o, &info(true), &[(0., 10.)], None).unwrap();
        assert!(a.contains("-cq 14 -b:v 0 -preset p7 -maxrate 20M -bufsize 40M") && a.contains("-b:a 320k"), "{a}");
        let low = presets::Custom { picture: 0, speed: 0, sound: 96, most_mbps: None };
        let a = args(&Options { encoder: "libx264".into(), custom: low, ..o.clone() }, &info(true), &[(0., 10.)], None).unwrap();
        assert!(a.contains("-crf 34 -preset veryfast") && !a.contains("maxrate") && a.contains("-b:a 96k"), "{a}");
        // Only while picked.
        let a = args(&Options { quality: Quality::High, ..o }, &info(true), &[(0., 10.)], None).unwrap();
        assert!(a.contains("-cq 20") && !a.contains("maxrate"), "{a}");
    }

    #[test]
    fn no_size_limit_unless_asked() {
        let a = args(&Options::default(), &info(true), &[(0., 10.)], None).unwrap();
        assert!(!a.contains("maxrate"), "{a}");
        let old: Options = serde_json::from_str(r#"{"quality":"Fit","size_mb":10}"#).unwrap();
        assert_eq!(old.quality, Quality::High);
    }

    #[test]
    fn effects_exclude_and_keep_order() {
        let mut on = vec![];
        let at = |id: &str| presets::VIDEO.iter().position(|f| f.id == id).unwrap();
        for id in ["fade-out", "rotate-right", "sharp", "rotate-left"] {
            presets::toggle(&presets::VIDEO, &mut on, at(id));
        }
        assert_eq!(presets::filters(&presets::VIDEO, &on), ["transpose=2", "unsharp=5:5:0.8"]);
        assert_eq!(presets::fades(&on, &Default::default(), "fade", 4.), ["fade=t=out:st=3.500:d=0.500"]);
        presets::toggle(&presets::VIDEO, &mut on, at("sharp"));
        assert_eq!(presets::filters(&presets::VIDEO, &on), ["transpose=2"]);
    }

    /// Tracks of a Medal-like file and a sound file, mixed by the real ffmpeg.
    #[test]
    fn real_ffmpeg_tracks() {
        use crate::sound::{Fit, Track};
        let dir = std::env::temp_dir().join(format!("trimmify-tracks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |a: &[String]| {
            let out = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).output().unwrap();
            assert!(out.status.success(), "{a:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let (src, music) = (dir.join("src.mp4"), dir.join("music.mp3"));
        let mut a = tokenize(
            "-f lavfi -i testsrc2=s=320x180:r=30:d=6 -f lavfi -i anullsrc=r=48000:cl=stereo              -f lavfi -i sine=440:d=6 -f lavfi -i sine=1000:d=6 -map 0 -map 1 -map 2 -map 3 -t 6              -c:v libx264 -pix_fmt yuv420p -c:a aac",
        );
        a.push(src.to_string_lossy().to_string());
        run(&a);
        let mut a = tokenize("-f lavfi -i sine=300:d=10:sample_rate=44100 -c:a libmp3lame");
        a.push(music.to_string_lossy().to_string());
        run(&a);
        let info = ffmpeg::probe(&src).unwrap();
        assert_eq!(info.sounds.len(), 3);
        let loudest = |f: &Path| {
            let out = ffmpeg::command("ffmpeg").arg("-i").arg(f).args(["-af", "volumedetect", "-f", "null", "-"]).output().unwrap();
            let log = String::from_utf8_lossy(&out.stderr).to_string();
            let v = log.split("max_volume:").nth(1).and_then(|r| r.trim().split(' ').next()?.parse::<f64>().ok());
            v.unwrap_or(f64::NEG_INFINITY)
        };
        let tracks = |on: &[(usize, f32)], file: Option<(Fit, f32)>| {
            let mut t = crate::sound::inside(&info, &[]);
            for x in t.iter_mut() {
                x.on = false;
            }
            for &(i, v) in on {
                (t[i].on, t[i].volume) = (true, v);
            }
            if let Some((fit, v)) = file {
                t.push(Track { fit, volume: v, ..Track::file(music.clone(), 10.) });
            }
            t
        };
        let base = Options { encoder: "libx264".into(), ..Default::default() };
        let cases: [(Options, &[(f64, f64)], Vec<Track>, bool); 8] = [
            // One program alone.
            (base.clone(), &[(0., 6.)], tracks(&[(1, 1.)], None), true),
            // The silent mix turned down: still silent.
            (base.clone(), &[(1., 4.)], tracks(&[(0, 0.5)], None), false),
            // Two pieces, faster, with music over it.
            (Options { speed: 1.5, ..base.clone() }, &[(0.5, 2.), (3., 5.5)], tracks(&[(2, 0.5)], Some((Fit::Result, 1.))), true),
            // Music only.
            (base.clone(), &[(1., 4.)], tracks(&[], Some((Fit::Result, 0.8))), true),
            // A file in step with the video, cut with it, with fades and an effect.
            (
                Options { audio_fx: vec!["fade-in".into(), "bass".into()], ..base.clone() },
                &[(0.5, 2.), (3., 5.)],
                tracks(&[(1, 2.)], Some((Fit::Video, 1.))),
                true,
            ),
            // Music from the middle of the result, a voice that starts after the first piece.
            (base.clone(), &[(0., 2.), (3., 6.)], {
                let mut t = tracks(&[(1, 1.)], Some((Fit::Result, 1.)));
                t[3].clips[0].at = 4.;
                t.push(Track { fit: Fit::Video, ..Track::file_at(music.clone(), 10., 2.5) });
                t
            }, true),
            // Music placed after the end: silence of the right length.
            (base.clone(), &[(1., 3.)], {
                let mut t = tracks(&[], Some((Fit::Result, 1.)));
                t[3].clips[0].at = 5.;
                t
            }, false),
            // Everything at once, slower.
            (Options { speed: 0.75, ..base.clone() }, &[(0., 6.)], tracks(&[(0, 1.), (1, 1.), (2, 1.)], Some((Fit::Result, 1.))), true),
        ];
        for (n, (o, keep, sound, loud)) in cases.iter().enumerate() {
            let job = Job { input: &src, info: &info, keep, crop: None, playhead: 0., texts: &[], sound };
            let out = dir.join(format!("{n}.mp4"));
            let mut a = flatten(&build(o, &job).unwrap(), &HashSet::new());
            a.push(out.to_string_lossy().to_string());
            run(&a);
            let got = ffmpeg::probe(&out).unwrap();
            let want = out_duration(o, keep);
            assert!(got.has_audio && (got.duration - want).abs() < 0.2, "{n}: {} vs {want}", got.duration);
            let level = loudest(&out);
            assert!(if *loud { level > -30. } else { level < -60. }, "{n}: {level} dB");
        }
        // Silent until where the file was put, in both ways of laying it.
        let part = |f: &Path, from: f64, to: f64| {
            let cut = dir.join("part.wav");
            run(&["-ss".into(), num(from), "-to".into(), num(to), "-i".into(), f.to_string_lossy().to_string(), cut.to_string_lossy().to_string()]);
            loudest(&cut)
        };
        for (fit, keep) in [(Fit::Result, &[(1., 5.)][..]), (Fit::Video, &[(0., 1.), (2., 6.)][..])] {
            let mut t = tracks(&[], Some((fit, 1.)));
            t[3].clips[0].at = 3.;
            let job = Job { input: &src, info: &info, keep, crop: None, playhead: 0., texts: &[], sound: &t };
            let out = dir.join("placed.mp4");
            let mut a = flatten(&build(&base, &job).unwrap(), &HashSet::new());
            a.push(out.to_string_lossy().to_string());
            run(&a);
            // Source 3 s is 2 s into the result either way.
            let (before, after) = (part(&out, 0., 1.8), part(&out, 2.2, 3.8));
            assert!(before < -60. && after > -30., "{fit:?}: {before} {after}");
        }
        // A song cut at 2 s with its second piece moved to 4 s, and a stream of the video trimmed to
        // start at 3 s: silence where nothing is left.
        let cases: [(Vec<Track>, &[(f64, f64)], [(f64, f64, bool); 3]); 2] = [
            ({
                let mut t = tracks(&[], Some((Fit::Result, 1.)));
                assert!(t[3].split(&[(0., 6.)], 1., 2.));
                t[3].clips[1].at = 4.;
                t
            }, &[(0., 6.)], [(0.2, 1.8, true), (2.2, 3.8, false), (4.2, 5.8, true)]),
            ({
                let mut t = tracks(&[(1, 1.)], None);
                t[1].trim_start(0, &[(1., 6.)], 1., 3.);
                t
            }, &[(1., 6.)], [(0.2, 1.8, false), (2.2, 3.8, true), (4.2, 4.8, true)]),
        ];
        for (n, (t, keep, parts)) in cases.iter().enumerate() {
            let job = Job { input: &src, info: &info, keep, crop: None, playhead: 0., texts: &[], sound: t };
            let out = dir.join(format!("pieces{n}.mp4"));
            let mut a = flatten(&build(&base, &job).unwrap(), &HashSet::new());
            a.push(out.to_string_lossy().to_string());
            run(&a);
            let got = ffmpeg::probe(&out).unwrap();
            assert!((got.duration - out_duration(&base, keep)).abs() < 0.2, "pieces {n}: {}", got.duration);
            for (from, to, loud) in parts {
                let level = part(&out, *from, *to);
                assert!(if *loud { level > -30. } else { level < -60. }, "pieces {n} {from}-{to}: {level} dB");
            }
        }
        // A sound fade that starts 2 s in and lasts 1 s: silent before it, full after it.
        let late = Options {
            audio_fx: vec!["fade-in".into()],
            audio_fades: [presets::Fade { len: 1., gap: 2. }, Default::default()],
            ..base.clone()
        };
        let music = tracks(&[], Some((Fit::Result, 1.)));
        let job = Job { input: &src, info: &info, keep: &[(0., 6.)], crop: None, playhead: 0., texts: &[], sound: &music };
        let out = dir.join("fade.mp4");
        let mut a = flatten(&build(&late, &job).unwrap(), &HashSet::new());
        a.push(out.to_string_lossy().to_string());
        run(&a);
        let (before, after) = (part(&out, 0., 1.9), part(&out, 3.1, 5.));
        assert!(before < -60. && after > -30., "fade: {before} {after}");
        // copy keeps one track as it is.
        let copy = Options { encoder: "copy".into(), ..base.clone() };
        let one = tracks(&[(2, 1.)], None);
        let job = Job { input: &src, info: &info, keep: &[(1., 4.)], crop: None, playhead: 0., texts: &[], sound: &one };
        assert!(flatten(&build(&copy, &job).unwrap(), &HashSet::new()).join(" ").contains("-map 0:a:2"));
        let two = tracks(&[(1, 1.), (2, 1.)], None);
        assert!(build(&copy, &Job { sound: &two, ..job }).is_err());
        let none = tracks(&[], None);
        let silent = flatten(&build(&base, &Job { sound: &none, ..job }).unwrap(), &HashSet::new()).join(" ");
        assert!(silent.contains("-an") && !silent.contains("0:a"), "{silent}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Every quality on every encoder, and every effect, through the real ffmpeg.
    #[test]
    fn real_ffmpeg_presets() {
        let dir = std::env::temp_dir().join(format!("trimmify-presets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |a: &[String]| {
            let out = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).output().unwrap();
            assert!(out.status.success(), "{a:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let src = dir.join("src.mp4");
        let mut a = tokenize(
            "-f lavfi -i testsrc2=s=640x360:r=30:d=4,noise=alls=12:allf=t -f lavfi -i sine=440:d=4 \
             -c:v libx264 -crf 12 -pix_fmt yuv420p -c:a aac",
        );
        a.push(src.to_string_lossy().to_string());
        run(&a);
        let info = ffmpeg::probe(&src).unwrap();
        let mut n = 0;
        let mut export = |o: &Options, keep: &[(f64, f64)]| {
            let job = Job { input: &src, info: &info, keep, crop: None, playhead: 1., texts: &[], sound: &[] };
            let out = dir.join(format!("{n}.{}", o.output_ext));
            n += 1;
            let mut a = flatten(&build(o, &job).unwrap(), &HashSet::new());
            a.push(out.to_string_lossy().to_string());
            run(&a);
            (std::fs::metadata(&out).unwrap().len(), out)
        };
        let full: &[(f64, f64)] = &[(0., 4.)];
        let two: &[(f64, f64)] = &[(0.5, 1.5), (2., 3.)];
        for (ext, enc) in [
            ("mp4", "h264_nvenc"), ("mp4", "hevc_nvenc"), ("mp4", "av1_nvenc"), ("mp4", "libx264"), ("mp4", "libx265"),
            ("webm", "libx264"), ("webp", "libx264"), ("jpg", "libx264"),
        ] {
            let sizes: Vec<u64> = presets::QUALITIES
                .iter()
                .map(|(q, _)| {
                    let o = Options { encoder: enc.into(), output_ext: ext.into(), quality: *q, ..Default::default() };
                    export(&o, full).0
                })
                .collect();
            println!("{ext} {enc} best/high/medium/low/fast/limit: {sizes:?}");
            assert!(sizes[..4].is_sorted_by(|a, b| a > b), "{ext} {enc} {sizes:?}");
        }
        let o = Options { encoder: "libx264".into(), ..Default::default() };
        for keep in [full, two] {
            for f in &presets::VIDEO {
                let o = Options { video_fx: vec![f.id.into()], ..o.clone() };
                let got = ffmpeg::probe(&export(&o, keep).1).unwrap();
                let want = if presets::turned(&o.video_fx) { (360, 640) } else { (640, 360) };
                assert_eq!((got.width, got.height), want, "{}", f.id);
            }
            for f in &presets::AUDIO {
                let o = Options { audio_fx: vec![f.id.into()], speed: 1.5, ..o.clone() };
                let got = ffmpeg::probe(&export(&o, keep).1).unwrap();
                assert!(got.has_audio && (got.duration - out_duration(&o, keep)).abs() < 0.25, "{} {}", f.id, got.duration);
            }
        }
        for ext in ["png", "webp"] {
            let all = presets::VIDEO.iter().map(|f| f.id.to_string()).collect();
            export(&Options { video_fx: all, output_ext: ext.into(), ..o.clone() }, full);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Shapes and texts through the real ffmpeg: size, times, and no files left behind.
    #[test]
    fn real_ffmpeg_shapes_and_texts() {
        use crate::runner::Run;
        let dir = std::env::temp_dir().join(format!("trimmify shapes {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("grey it's.mp4");
        let make = tokenize("-v error -y -f lavfi -i color=0x303030:s=640x360:r=30:d=6 -f lavfi -i sine=440:d=6 -pix_fmt yuv420p -c:a aac");
        assert!(ffmpeg::command("ffmpeg").args(make).arg(&src).status().unwrap().success());
        let info = ffmpeg::probe(&src).unwrap();
        let texts: Vec<Text> = (0..text::MOTIONS.len())
            .map(|motion| Text {
                y: 0.15 + 0.15 * motion as f32,
                motion,
                style: motion % text::STYLES.len(),
                font: motion,
                content: r"It's 100%: a, [b]; c\d".into(),
                ..Text::new(motion as u64, 1., 4.)
            })
            .collect();
        let mut n = 0;
        let mut export = |o: &Options, keep: &[(f64, f64)], crop, texts: &[Text]| {
            let job = Job { input: &src, info: &info, keep, crop, playhead: 2., texts, sound: &[] };
            let canvas = compose::shape(o, (info.width, info.height), crop).canvas;
            let out = dir.join(format!("{n}.{}", o.output_ext));
            n += 1;
            let args = flatten(&build(o, &job).unwrap(), &HashSet::new());
            let work = text::write(texts, canvas).unwrap();
            let run = Run::spawn_in(work.clone(), args.clone(), Some(out.clone()), 1., front(o, &job)).unwrap();
            while run.running() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let log: Vec<_> = run.status.lock().unwrap().lines.iter().cloned().collect();
            assert_eq!(run.status.lock().unwrap().finished, Some(Ok(())), "{args:?} {log:#?}");
            assert!(work.is_none_or(|w| !w.exists()));
            let got = ffmpeg::probe(&out).unwrap();
            assert_eq!((got.width, got.height), canvas, "{:?} {:?}", o.backdrop, o.resolution);
            // Text must not turn the picture into RGB on the way.
            let tags = ffmpeg::command("ffprobe")
                .args(["-v", "error", "-select_streams", "v", "-show_entries", "stream=pix_fmt,color_space", "-of", "csv=p=0"])
                .arg(&out)
                .output()
                .unwrap();
            let tags = String::from_utf8_lossy(&tags.stdout).to_string();
            assert!(tags.contains("yuv420p") && !tags.contains("gbr"), "{tags} {args:?}");
            (out, got)
        };
        let light = |file: &Path, t: f64| {
            let f = ffmpeg::grab(file, t, 64, 64, "scale=64:64:flags=area").unwrap_or_else(|| panic!("{} {t}", file.display())).into_buffer().into_raw();
            f.iter().map(|v| *v as f64).sum::<f64>() / f.len() as f64
        };
        let o = Options { encoder: "libx264".into(), ..Default::default() };
        let full: &[(f64, f64)] = &[(0., 6.)];
        let part: &[(f64, f64)] = &[(0.5, 5.5)];
        let two: &[(f64, f64)] = &[(0., 2.), (3., 6.)];
        let crop = Some(CropPx { x: 20, y: 10, w: 300, h: 302 });
        for (keep, speed, on, off) in [(full, 1., 2.5, 5.), (part, 2., 1.2, 2.2), (two, 1., 2., 3.5)] {
            for backdrop in [None, Some((9, 16)), Some((1, 1)), Some((16, 9))] {
                for resolution in [None, Some((1280, 720))] {
                    for crop in [None, crop] {
                        let o = Options { backdrop, resolution, speed, ..o.clone() };
                        let (file, got) = export(&o, keep, crop, &texts);
                        assert!((got.duration - out_duration(&o, keep)).abs() < 0.25, "{}", got.duration);
                        let (a, b, c) = (light(&file, 0.1), light(&file, on), light(&file, off));
                        assert!(b > a + 1.5 && (a - c).abs() < 1., "{keep:?} {speed} {backdrop:?}: {a} {b} {c}");
                    }
                }
            }
        }
        for ext in ["png", "jpg", "webp", "webm", "avif"] {
            let o = Options { backdrop: Some((9, 16)), output_ext: ext.into(), ..o.clone() };
            if ext == "webp" || ext == "avif" {
                // ffprobe cannot tell the length of these.
                let canvas = compose::shape(&o, (640, 360), None).canvas;
                let job = Job { input: &src, info: &info, keep: full, crop: None, playhead: 2., texts: &texts, sound: &[] };
                let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
                a.push(dir.join(format!("x.{ext}")).to_string_lossy().to_string());
                let work = text::write(&texts, canvas).unwrap().unwrap();
                let done = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).current_dir(&work).output().unwrap();
                assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
                std::fs::remove_dir_all(work).unwrap();
            } else if kind(ext) == Kind::Image {
                let job = Job { input: &src, info: &info, keep: full, crop: None, playhead: 2., texts: &texts, sound: &[] };
                let a = flatten(&build(&o, &job).unwrap(), &HashSet::new()).join(" ");
                assert!(a.contains("movie=trimmify-text-0.png") && !a.contains("fade"), "{a}");
                let work = text::write(&texts, (360, 640)).unwrap().unwrap();
                let out = dir.join(format!("x.{ext}"));
                let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
                a.push(out.to_string_lossy().to_string());
                let done = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).current_dir(&work).output().unwrap();
                assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
                std::fs::remove_dir_all(work).unwrap();
                assert!(ext == "jpg" || light(&out, 0.) > 60.);
            } else {
                export(&o, full, None, &texts);
            }
        }
        // Wholly in a dropped part, or empty: not there.
        let gone = [Text::new(1, 2.2, 2.8), Text { content: " ".into(), ..Text::new(2, 0., 6.) }];
        let job = Job { input: &src, info: &info, keep: two, crop: None, playhead: 2., texts: &gone, sound: &[] };
        assert!(!flatten(&build(&o, &job).unwrap(), &HashSet::new()).join(" ").contains("movie"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Every motion blur, from more frames and from as many: right rate and length, and a trail.
    #[test]
    fn real_ffmpeg_motion_blur() {
        let dir = std::env::temp_dir().join(format!("trimmify-blur-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |a: &[String]| {
            let out = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).output().unwrap();
            assert!(out.status.success(), "{a:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let o = Options { encoder: "libx264".into(), ..Default::default() };
        for source in [30, 60, 142] {
            let src = dir.join(format!("{source}.mp4"));
            // A white bar runs over a grey, grainy picture.
            let mut a = tokenize(&format!(
                "-f lavfi -i color=0x404040:s=641x361:r={source}:d=2,noise=alls=20 -f lavfi -i color=white:s=24x360:r={source}:d=2 \
                 -f lavfi -i sine=440:d=2 -filter_complex [0][1]overlay=x=mod(t*600\\,600):shortest=1 -pix_fmt yuv444p -c:v libx264 -crf 10 -c:a aac"
            ));
            a.push(src.to_string_lossy().to_string());
            run(&a);
            let info = ffmpeg::probe(&src).unwrap();
            for blur in [Blur::Light, Blur::Strong, Blur::Blend] {
                let blur = blur.possible();
                for (fps, speed, keep) in [(Some(60), 1., &[(0., 2.)][..]), (None, 0.5, &[(0., 0.6), (1., 2.)][..]), (Some(30), 2., &[(0.2, 1.9)][..])] {
                    let o = Options { blur, fps, speed, ..o.clone() };
                    let job = Job { input: &src, info: &info, keep, crop: None, playhead: 0., texts: &[], sound: &[] };
                    let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
                    let out = dir.join("out.mp4");
                    a.push(out.to_string_lossy().to_string());
                    run(&a);
                    let got = ffmpeg::probe(&out).unwrap();
                    let rate = fps.map_or(info.fps * speed.min(1.), |f| f as f64);
                    assert!((got.fps - rate).abs() < 0.6, "{source} {blur:?} {} {rate}", got.fps);
                    assert!((got.duration - out_duration(&o, keep)).abs() < 0.2, "{source} {blur:?} {}", got.duration);
                }
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The whole AI chain: size, length, rate, sound and colors come out right.
    #[test]
    fn real_ffmpeg_upscale() {
        use crate::runner::Run;
        if !Upscale::Natural.possible().on() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("trimmify-ai-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let o = Options { encoder: "libx264".into(), upscale: Upscale::Natural, ..Default::default() };
        let tagged = "-color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709";
        for (n, tags) in [tagged, "", "-color_range pc -colorspace smpte170m"].into_iter().enumerate() {
            let src = dir.join(format!("{n}.mp4"));
            let (range, matrix) = if tags.contains("pc") { ("pc", "bt601") } else { ("tv", "bt709") };
            let mut a = tokenize(&format!(
                "-v error -y -f lavfi -i smptebars=s=322x180:r=30:d=3 -f lavfi -i sine=440:d=3 \
                 -vf scale=out_color_matrix={matrix}:out_range={range},format=yuv420p -c:v libx264 -crf 8 {tags} -c:a aac"
            ));
            a.push(src.to_string_lossy().to_string());
            assert!(ffmpeg::command("ffmpeg").args(a).status().unwrap().success());
            let info = ffmpeg::probe(&src).unwrap();
            let crop = Some(CropPx { w: 101, h: 180, x: 60, y: 0 });
            let cases = [
                (o.clone(), &[(0., 3.)][..], None),
                (Options { fps: Some(24), speed: 2., ..o.clone() }, &[(0., 1.), (1.5, 3.)][..], crop),
                (Options { resolution: Some((1080, 1920)), no_audio: true, ..o.clone() }, &[(0.5, 1.5)][..], crop),
                (Options { output_ext: "png".into(), upscale: Upscale::Sharp, ..o.clone() }, &[(0., 3.)][..], None),
                (Options { backdrop: Some((9, 16)), blur: Blur::Blend, ..o.clone() }, &[(0., 1.), (2., 3.)][..], None),
                (Options { output_ext: "webp".into(), fps: Some(5), ..o.clone() }, &[(0., 1.)][..], None),
            ];
            for (i, (o, keep, crop)) in cases.iter().enumerate() {
                let job = Job { input: &src, info: &info, keep, crop: *crop, playhead: 1., texts: &[], sound: &[] };
                let out = dir.join(format!("out{n}-{i}.{}", o.output_ext));
                let args = flatten(&build(o, &job).unwrap(), &HashSet::new());
                let run = Run::spawn_in(None, args.clone(), Some(out.clone()), 1., front(o, &job)).unwrap();
                while run.running() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let log: Vec<_> = run.status.lock().unwrap().lines.iter().cloned().collect();
                assert_eq!(run.status.lock().unwrap().finished, Some(Ok(())), "{args:?} {log:#?}");
                if o.output_ext == "webp" {
                    continue; // ffprobe cannot read these
                }
                let got = ffmpeg::probe(&out);
                if kind(&o.output_ext) == Kind::Video {
                    let got = got.unwrap();
                    let canvas = compose::shape(o, (info.width, info.height), *crop).canvas;
                    assert_eq!((got.width, got.height), (canvas.0 & !1, canvas.1 & !1), "{i}");
                    assert!((got.duration - out_duration(o, keep)).abs() < 0.15, "{i} {}", got.duration);
                    assert_eq!((got.fps.round(), got.has_audio), (o.fps.unwrap_or(30) as f64, !o.no_audio), "{i}");
                    assert_eq!(&got.color[..2], &info.color[..2], "{i} {n}");
                }
                if i == 0 || i == 3 {
                    // Seven bars, the middle of each.
                    let bars = |f: &Path| {
                        let p = ffmpeg::grab(f, 0., 322, 180, "scale=322:180:flags=area").unwrap().into_buffer();
                        (0..7).flat_map(|x| p.get_pixel(23 + 46 * x, 60).0).collect::<Vec<u8>>()
                    };
                    let (a, b) = (bars(&src), bars(&out));
                    // A still is RGB already: ffmpeg read the source by its own tags.
                    if i == 0 || n == 0 {
                        let off = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                        assert!(off <= 8, "{i} {n} {off} {a:?} {b:?}");
                    }
                }
            }
            // Stopped half way: nothing is left, and the reason is right.
            let slow = Options { speed: 0.5, fps: Some(240), upscale: Upscale::Sharp, ..o.clone() };
            let job = Job { input: &src, info: &info, keep: &[(0., 3.)], crop: None, playhead: 0., texts: &[], sound: &[] };
            let out = dir.join("stop.mp4");
            let args = flatten(&build(&slow, &job).unwrap(), &HashSet::new());
            let run = Run::spawn_in(None, args, Some(out.clone()), 6., front(&slow, &job)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            run.stop();
            while run.running() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(run.status.lock().unwrap().finished, Some(Err("Stopped.".into())));
            assert!(!out.exists() && !dir.join(".stop.part.mp4").exists());
            // A file that is gone: an error, not a short video.
            let lost = dir.join("gone.mp4");
            let job = Job { input: &lost, ..job };
            let silent = Options { no_audio: true, ..o.clone() };
            let args = flatten(&build(&silent, &job).unwrap(), &HashSet::new());
            let run = Run::spawn_in(None, args, Some(out.clone()), 6., front(&silent, &job)).unwrap();
            while run.running() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let end = run.status.lock().unwrap().finished.clone();
            assert!(matches!(&end, Some(Err(e)) if e.contains("Reading the video failed")), "{end:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Runs the real ffmpeg over generated clips: every container, trims, speed, crop, silent input.
    #[test]
    fn real_ffmpeg_matrix() {
        let dir = std::env::temp_dir().join(format!("trimmify-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |a: &[String]| {
            let out = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(a).output().unwrap();
            assert!(out.status.success(), "{a:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let loud = dir.join("a b.mp4");
        let silent = dir.join("silent.mp4");
        // Noise makes the size limit bite.
        let mut a = tokenize(
            "-f lavfi -i nullsrc=s=640x360:r=30:d=6,geq=random(1)*255:128:128 -f lavfi -i sine=440:d=6 \
             -c:v libx264 -crf 20 -pix_fmt yuv420p -c:a aac",
        );
        a.push(loud.to_string_lossy().to_string());
        run(&a);
        let mut a = tokenize("-f lavfi -i testsrc2=s=640x360:r=30:d=6 -pix_fmt yuv420p");
        a.push(silent.to_string_lossy().to_string());
        run(&a);

        let one: &[(f64, f64)] = &[(1.25, 3.75)];
        let two: &[(f64, f64)] = &[(0.5, 1.5), (3., 4.)];
        let full: &[(f64, f64)] = &[(0., 6.)];
        let crop = Some(CropPx { x: 10, y: 10, w: 200, h: 300 });
        let formats = [
            ("mp4", "h264_nvenc"),
            ("mp4", "libx264"),
            ("mp4", "libx265"),
            ("mov", "libx264"),
            ("mkv", "av1_nvenc"),
            ("avi", "libx264"),
            ("webm", "libx264"),
            ("webp", "libx264"),
            ("avif", "libx264"),
            ("png", "libx264"),
            ("jpg", "libx264"),
        ];
        let mut n = 0;
        for input in [&loud, &silent] {
            let info = ffmpeg::probe(input).unwrap();
            assert_eq!(info.has_audio, input == &loud);
            for (ext, enc) in formats {
                for (keep, speed, crop) in [(full, 1., None), (one, 2., crop), (two, 1.5, None)] {
                    let o = Options {
                        encoder: enc.into(),
                        output_ext: ext.into(),
                        speed,
                        size_mb: 0.5,
                        quality: Quality::SizeLimit,
                        resolution: Some((320, 240)),
                        fps: Some(20),
                        ..Default::default()
                    };
                    let job = Job { input, info: &info, keep, crop, playhead: 1., texts: &[], sound: &[] };
                    let out = dir.join(format!("{n}.{ext}"));
                    n += 1;
                    let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
                    a.push(out.to_string_lossy().to_string());
                    run(&a);
                    if super::kind(ext) == Kind::Video {
                        let got = ffmpeg::probe(&out).unwrap();
                        let want = out_duration(&o, keep);
                        assert!(
                            (got.duration - want).abs() < 0.25,
                            "{ext} {enc} {keep:?}: {} vs {want}",
                            got.duration
                        );
                        assert_eq!(got.has_audio, info.has_audio);
                        let mb = std::fs::metadata(&out).unwrap().len() as f64 / 1048576.;
                        println!(
                            "{ext} {enc} pieces={} speed={speed} -> {mb:.3} MB / 0.5, {:.2}s",
                            keep.len(),
                            got.duration
                        );
                    }
                }
            }
            let o = Options { encoder: "copy".into(), ..Default::default() };
            let job = Job { input, info: &info, keep: one, crop: None, playhead: 0., texts: &[], sound: &[] };
            let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
            a.push(dir.join(format!("copy{n}.mp4")).to_string_lossy().to_string());
            run(&a);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A real clip through the Shorts (cropped) pick, which is also for TikTok: `TRIMMIFY_REAL=clip.mp4 cargo test real_tiktok -- --ignored`.
    #[test]
    #[ignore]
    fn real_tiktok() {
        let input = PathBuf::from(std::env::var("TRIMMIFY_REAL").expect("TRIMMIFY_REAL"));
        let info = ffmpeg::probe(&input).unwrap();
        let keep = [(0., info.duration)];
        let mut o = Options::default();
        let clip = crate::targets::Clip { size: (info.width, info.height), fps: info.fps, seconds: info.duration, has_audio: info.has_audio };
        crate::targets::Target::Vertical.apply(&mut o, &clip);
        let job = Job { input: &input, info: &info, keep: &keep, crop: None, playhead: 0., texts: &[], sound: &[] };
        let out = std::env::temp_dir().join("trimmify_real_tiktok.mp4");
        let mut a = flatten(&build(&o, &job).unwrap(), &HashSet::new());
        a.push(out.to_string_lossy().to_string());
        println!("{}", a.join(" "));
        let done = ffmpeg::command("ffmpeg").args(["-v", "error", "-y"]).args(&a).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        let got = ffmpeg::probe(&out).unwrap();
        let mbps = std::fs::metadata(&out).unwrap().len() as f64 * 8. / got.duration / 1e6;
        println!("{} x {} at {} fps, {:.1} s, {mbps:.1} Mb/s", got.width, got.height, got.fps, got.duration);
        assert!(got.fps <= 60.5 && (got.duration - info.duration).abs() < 0.2);
    }
}

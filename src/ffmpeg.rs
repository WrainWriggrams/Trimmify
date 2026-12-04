//! Talking to ffmpeg/ffprobe: probing, single frames, waveform, processes without console windows.
use crate::{libav, motion, setup};
use image::{Frame, RgbaImage};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub duration: f64,
    /// As displayed (rotation applied).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec: String,
    pub audio_codec: String,
    pub bitrate_kbps: u64,
    pub has_audio: bool,
    /// Range, matrix, primaries and transfer as ffmpeg names them. Empty: not stated.
    pub color: [String; 4],
    /// Every sound stream, in order.
    pub sounds: Vec<Stream>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    /// Among all streams of the file.
    pub index: usize,
    /// What the file calls it, if anything useful.
    pub title: String,
}

/// The name a stream was given. Programs that write files put their own name in `handler_name`.
fn title(s: &serde_json::Value) -> String {
    let tags = &s["tags"];
    let t = tags["title"].as_str().or(tags["handler_name"].as_str()).unwrap_or_default().trim();
    let generic = ["SoundHandler", "Core Media Audio", "Sound Media Handler", "ISO Media file produced by Google Inc."];
    if generic.iter().any(|g| t.eq_ignore_ascii_case(g)) { String::new() } else { t.to_string() }
}

fn run_probe(path: &Path) -> Result<serde_json::Value, String> {
    let out = command("ffprobe")
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("Could not run ffprobe: {e}"))?;
    if !out.status.success() {
        // The last line is the verdict; drop the path ffprobe puts in front of it.
        let log = String::from_utf8_lossy(&out.stderr);
        let last = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffprobe failed.");
        let why = last.strip_prefix(&*path.to_string_lossy()).unwrap_or(last);
        return Err(format!("This file could not be opened. {}", why.trim_start_matches([':', ' ']).trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

/// A file to add as a track: its length, if it has sound at all.
pub fn probe_sound(path: &Path) -> Result<f64, String> {
    let j = run_probe(path)?;
    let streams = j["streams"].as_array().cloned().unwrap_or_default();
    let Some(a) = streams.iter().find(|s| s["codec_type"] == "audio") else {
        return Err("This file has no sound.".into());
    };
    let float = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
    float(&j["format"]["duration"]).or_else(|| float(&a["duration"])).filter(|d| *d > 0.).ok_or("Could not read the length of this file.".into())
}

impl MediaInfo {
    pub fn aspect(&self) -> f32 {
        self.width.max(1) as f32 / self.height.max(1) as f32
    }
}

/// A copy next to our exe, then the downloaded one, then PATH.
pub fn command(tool: &str) -> Command {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf()));
    let local = [beside, setup::folder()]
        .into_iter()
        .flatten()
        .map(|d| d.join(format!("{tool}.exe")))
        .find(|p| p.is_file());
    let mut c = Command::new(local.unwrap_or_else(|| PathBuf::from(tool)));
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Tools that cannot be run on this computer.
pub fn missing() -> Vec<&'static str> {
    let runs = |t: &str| {
        let status = command(t).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status();
        status.is_ok_and(|s| s.success())
    };
    setup::TOOLS.into_iter().filter(|t| !runs(t)).collect()
}

fn ratio(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/')?;
    let v = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (v.is_finite() && v > 0.).then_some(v)
}

pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    let j = run_probe(path)?;
    let streams = j["streams"].as_array().cloned().unwrap_or_default();
    let v = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .ok_or("This file has no video stream.")?;
    let a = streams.iter().find(|s| s["codec_type"] == "audio");
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let float = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok());

    let mut width = v["width"].as_u64().unwrap_or(0) as u32;
    let mut height = v["height"].as_u64().unwrap_or(0) as u32;
    let rotation = v["side_data_list"]
        .as_array()
        .and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64()))
        .unwrap_or(0.);
    if (rotation.abs() as i64) % 180 == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    let duration = float(&j["format"]["duration"]).or_else(|| float(&v["duration"])).unwrap_or(0.);
    if duration <= 0. || width == 0 || height == 0 {
        return Err("Could not read the length or size of this video.".into());
    }
    let fps = ratio(&text(&v["avg_frame_rate"]))
        .or_else(|| ratio(&text(&v["r_frame_rate"])))
        .unwrap_or(30.);
    Ok(MediaInfo {
        duration,
        width,
        height,
        fps: (fps * 1000.).round() / 1000.,
        codec: text(&v["codec_name"]),
        audio_codec: a.map(|a| text(&a["codec_name"])).unwrap_or_default(),
        bitrate_kbps: float(&j["format"]["bit_rate"]).unwrap_or(0.) as u64 / 1000,
        has_audio: a.is_some(),
        color: ["color_range", "color_space", "color_primaries", "color_transfer"].map(|k| text(&v[k])),
        sounds: streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .map(|s| Stream { index: s["index"].as_u64().unwrap_or(0) as usize, title: title(s) })
            .collect(),
    })
}

/// Preview size: fits in the box, never upscaled, even.
pub fn fit(info: &MediaInfo, max_w: u32, max_h: u32) -> (u32, u32) {
    let k = (max_w as f64 / info.width as f64).min(max_h as f64 / info.height as f64).min(1.);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    (even(info.width as f64 * k), even(info.height as f64 * k))
}

/// GPUI wants BGRA bytes; the Rgba type is only the container.
pub fn to_frame(bytes: Vec<u8>, w: u32, h: u32) -> Option<Frame> {
    RgbaImage::from_raw(w, h, bytes).map(Frame::new)
}

/// One frame through `filters`, which must end at `w` x `h`.
pub fn grab(path: &Path, t: f64, w: u32, h: u32, filters: &str) -> Option<Frame> {
    if let Ok(f) = libav::still(path, t, (w, h), filters, false) {
        return f;
    }
    // Filters that run on the graphics card need it.
    let first: &[&str] = if filters.contains("hwupload") { &motion::DEVICE } else { &[] };
    grab_on(first, path, t, w, h, filters)
}

/// The same from ffmpeg.exe, with arguments in front.
pub fn grab_on(first: &[&str], path: &Path, t: f64, w: u32, h: u32, filters: &str) -> Option<Frame> {
    let out = command("ffmpeg")
        .args(["-v", "error"])
        .args(first)
        .args(["-ss", &format!("{t:.3}"), "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", filters])
        .args(["-pix_fmt", "bgra", "-f", "rawvideo", "-"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    to_frame(out.stdout, w, h)
}

/// A picture of the video and its length.
pub fn thumbnail(path: &Path) -> Option<(Frame, f64)> {
    let info = probe(path).ok()?;
    let (w, h) = fit(&info, 480, 270);
    let f = grab(path, (info.duration * 0.1).min(5.), w, h, &format!("scale={w}:{h}:flags=lanczos"))?;
    Some((f, info.duration))
}

/// A small picture for the timeline. `near`: the closest keyframe will do, which is much faster.
pub fn small(path: &Path, t: f64, w: u32, h: u32, near: bool) -> Option<Frame> {
    let filters = format!("scale={w}:{h}:flags=area");
    if let Ok(f) = libav::still(path, t, (w, h), &filters, near) {
        return f;
    }
    let first: &[&str] = match near {
        true => &["-threads", "2", "-skip_frame", "nokey", "-noaccurate_seek"],
        false => &["-threads", "2"],
    };
    grab_on(first, path, t, w, h, &filters)
}

/// Minutes and seconds, for places with little room.
pub fn short_clock(t: f64) -> String {
    let s = t.max(0.) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// Peak (0..1) per bucket over the whole clip. Streams, so long files stay cheap on memory.
pub fn waveform(path: &Path, stream: usize, duration: f64, buckets: usize) -> Vec<f32> {
    use std::io::Read;
    const RATE: f64 = 4000.;
    let mut peaks = vec![0f32; buckets];
    let mut n = 0usize;
    let all = libav::whole_sound(path, stream, RATE as u32, |samples| {
        for v in samples {
            let i = (n as f64 / (duration * RATE).max(1.) * buckets as f64) as usize;
            if let Some(p) = peaks.get_mut(i) {
                *p = p.max(v.abs());
            }
            n += 1;
        }
    });
    if all || n > 0 {
        return peaks;
    }
    let Ok(mut child) = command("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{stream}"), "-ac", "1", "-ar", "4000", "-f", "s16le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return peaks;
    };
    let mut out = child.stdout.take().unwrap();
    let total = (duration * RATE).max(1.);
    let mut buf = [0u8; 32768];
    let mut carry: Option<u8> = None;
    let mut n = 0f64;
    while let Ok(len) = out.read(&mut buf) {
        if len == 0 {
            break;
        }
        for &b in &buf[..len] {
            let Some(lo) = carry.take() else {
                carry = Some(b);
                continue;
            };
            let v = (i16::from_le_bytes([lo, b]) as f32 / 32768.).abs();
            let i = ((n / total) * buckets as f64) as usize;
            if let Some(p) = peaks.get_mut(i) {
                *p = p.max(v);
            }
            n += 1.;
        }
    }
    let _ = child.wait();
    peaks
}

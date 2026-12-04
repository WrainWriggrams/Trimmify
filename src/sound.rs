//! Sound tracks: those inside the video (Medal keeps one per program) and added sound files.
use crate::ffmpeg::MediaInfo;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

/// Tracks at most, inside and added together.
pub const MOST: usize = 16;
/// The loudest a track can be made.
pub const LOUDEST: f32 = 2.;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The n-th sound stream of the video (`0:a:n`).
    Inside(usize),
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Lines up with the video: cut and sped up with it.
    Video,
    /// Starts with the result and plays at its own pace, like music laid over it.
    Result,
}

/// The shortest piece a track can be cut or trimmed to, in seconds.
pub const SHORTEST: f64 = 0.1;

/// A piece of a track on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// Where it starts on the timeline, in seconds of the video.
    pub at: f64,
    /// Where it starts in the track's own time.
    pub from: f64,
    /// How long it plays, in the track's own time.
    pub len: f64,
}

impl Clip {
    pub fn to(&self) -> f64 {
        self.from + self.len
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub source: Source,
    pub name: String,
    pub on: bool,
    /// 1 is as recorded.
    pub volume: f32,
    pub fit: Fit,
    /// Medal's "All Audio": every other track of the video, already mixed.
    pub mix: bool,
    /// What is heard of it and where. A stream of the video starts as one piece, the whole of it.
    pub clips: Vec<Clip>,
    /// Of the file or the video, in seconds.
    pub length: f64,
}

impl Track {
    pub fn file(path: PathBuf, length: f64) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let clips = vec![Clip { at: 0., from: 0., len: length }];
        Self { source: Source::File(path), name, on: true, volume: 1., fit: Fit::Result, mix: false, clips, length }
    }

    /// The same, starting at `at` on the timeline.
    pub fn file_at(path: PathBuf, length: f64, at: f64) -> Self {
        let mut t = Self::file(path, length);
        t.clips[0].at = at;
        t
    }

    pub fn is_file(&self) -> bool {
        matches!(self.source, Source::File(_))
    }

    pub fn over(&self) -> bool {
        self.is_file() && self.fit == Fit::Result
    }

    /// A stream of the video, untouched: played straight from the video, as before there were pieces.
    pub fn whole(&self) -> bool {
        !self.is_file() && matches!(self.clips[..], [c] if c.at == 0. && c.from == 0. && c.len >= self.length - 1e-6)
    }

    /// Where the clip's own time 0 lies: in seconds of the video for a track in step with it, in
    /// seconds of the result for one laid over it.
    pub fn offset(&self, c: &Clip, keep: &[(f64, f64)], speed: f64) -> f64 {
        match self.over() {
            true => out_at(keep, speed, c.at) - c.from,
            false => c.at - c.from,
        }
    }

    /// The position a source time stands for: itself, or seconds of the result for a track laid over
    /// it, where the result has it.
    fn position(&self, keep: &[(f64, f64)], speed: f64, s: f64) -> Option<f64> {
        match self.over() {
            false => Some(s),
            true => keep.iter().any(|(a, b)| s >= *a && s < *b).then(|| out_at(keep, speed, s)),
        }
    }

    /// Its own time at source time `s`, where a piece of it plays there.
    pub fn own_time(&self, keep: &[(f64, f64)], speed: f64, s: f64) -> Option<f64> {
        let p = self.position(keep, speed, s)?;
        self.clips.iter().find_map(|c| {
            let f = p - self.offset(c, keep, speed);
            (c.from..c.to()).contains(&f).then_some(f)
        })
    }

    /// The part of the timeline a piece covers.
    pub fn span(&self, c: &Clip, keep: &[(f64, f64)], speed: f64, duration: f64) -> (f64, f64) {
        let end = match self.over() {
            true => source_at(keep, speed, out_at(keep, speed, c.at) + c.len),
            false => c.at + c.len,
        };
        (c.at, end.min(duration).max(c.at))
    }

    /// Cuts the piece that plays at source time `s` in two there.
    pub fn split(&mut self, keep: &[(f64, f64)], speed: f64, s: f64) -> bool {
        let Some(p) = self.position(keep, speed, s) else { return false };
        let found = self.clips.iter().enumerate().find_map(|(i, c)| {
            let f = p - self.offset(c, keep, speed);
            (f > c.from + SHORTEST / 2. && f < c.to() - SHORTEST / 2.).then_some((i, f))
        });
        let Some((i, f)) = found else { return false };
        let c = self.clips[i];
        self.clips[i].len = f - c.from;
        self.clips.insert(i + 1, Clip { at: s, from: f, len: c.to() - f });
        true
    }

    /// Moves where piece `i` begins to source time `t`; what plays after that stays in place.
    pub fn trim_start(&mut self, i: usize, keep: &[(f64, f64)], speed: f64, t: f64) {
        let Some(c) = self.clips.get(i).copied() else { return };
        let off = self.offset(&c, keep, speed);
        let p = if self.over() { out_at(keep, speed, t) } else { t };
        // Not before the start of the file, nor before the start of the timeline.
        let from = (p - off).min(c.to() - SHORTEST).max(0.).max(-off);
        let at = if self.over() { source_at(keep, speed, off + from) } else { off + from };
        self.clips[i] = Clip { at, from, len: c.to() - from };
    }

    /// Moves where piece `i` ends to source time `t`.
    pub fn trim_end(&mut self, i: usize, keep: &[(f64, f64)], speed: f64, t: f64) {
        let Some(c) = self.clips.get(i).copied() else { return };
        let p = if self.over() { out_at(keep, speed, t) } else { t };
        let to = (p - self.offset(&c, keep, speed)).min(self.length).max(c.from + SHORTEST);
        self.clips[i].len = to - c.from;
    }
}

/// Seconds of the result before source time `s`.
pub fn out_at(keep: &[(f64, f64)], speed: f64, s: f64) -> f64 {
    keep.iter().map(|&(a, b)| (b.min(s) - a).max(0.)).sum::<f64>() / speed.max(0.01)
}

/// Source time `out` seconds into the result: the end of the last piece once past it.
pub fn source_at(keep: &[(f64, f64)], speed: f64, out: f64) -> f64 {
    let mut left = out * speed;
    for &(a, b) in keep {
        if left <= b - a {
            return a + left;
        }
        left -= b - a;
    }
    keep.last().map_or(0., |k| k.1)
}

/// Switching one on: Medal's mix and the single programs would each bring the same sound twice.
pub fn turn_on(tracks: &mut [Track], i: usize) {
    let Some(mix) = tracks.get(i).map(|t| t.mix) else { return };
    tracks[i].on = true;
    for (k, t) in tracks.iter_mut().enumerate() {
        if k != i && !t.is_file() && t.mix != mix {
            t.on = false;
        }
    }
}

/// One per sound stream of the video. Only the first is on, as players do: Medal's first one has
/// everything mixed, the others one program each.
pub fn inside(info: &MediaInfo, medal: &[(usize, String)]) -> Vec<Track> {
    let count = info.sounds.len();
    info.sounds
        .iter()
        .enumerate()
        .take(MOST)
        .map(|(n, s)| {
            let known = medal.iter().find(|(i, _)| *i == s.index).map(|(_, t)| t.clone());
            let name = known.or_else(|| (!s.title.is_empty()).then(|| s.title.clone())).unwrap_or_else(|| match count {
                1 => "Video sound".into(),
                _ => format!("Track {}", n + 1),
            });
            let mix = medal.iter().any(|(i, t)| *i == s.index && t == "All Audio");
            let clips = vec![Clip { at: 0., from: 0., len: info.duration }];
            Track { source: Source::Inside(n), name, on: n == 0, volume: 1., fit: Fit::Video, mix, clips, length: info.duration }
        })
        .collect()
}

/// Nothing chosen: the first stream of the video as it is, like before there were tracks.
pub fn plain(tracks: &[Track]) -> bool {
    tracks.is_empty() || single(tracks) == Some(0)
}

/// Only one stream of the video is heard, unchanged: which.
pub fn single(tracks: &[Track]) -> Option<usize> {
    let mut on = tracks.iter().filter(|t| t.on);
    match (on.next(), on.next()) {
        (Some(t @ Track { source: Source::Inside(n), volume, .. }), None) if *volume == 1. && t.whole() => Some(*n),
        _ => None,
    }
}

/// Something will be heard.
pub fn any(info: &MediaInfo, tracks: &[Track]) -> bool {
    if tracks.is_empty() { info.has_audio } else { tracks.iter().any(|t| t.on) }
}

/// Volumes the preview reads while it plays, by track.
pub struct Gains([AtomicU32; MOST]);

impl Default for Gains {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU32::new(1f32.to_bits())))
    }
}

impl Gains {
    pub fn get(&self, i: usize) -> f32 {
        self.0.get(i).map_or(1., |g| f32::from_bits(g.load(Relaxed)))
    }

    pub fn set(&self, i: usize, v: f32) {
        if let Some(g) = self.0.get(i) {
            g.store(v.to_bits(), Relaxed);
        }
    }
}

/// Names Medal gave the tracks of one of its clips, by stream index. Empty when it is not one.
pub fn medal_names(video: &Path) -> Vec<(usize, String)> {
    let Some(name) = video.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return vec![] };
    let Some(dir) = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Medal")) else { return vec![] };
    let Ok(all) = std::fs::read_dir(dir) else { return vec![] };
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    for db in all.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "db")) {
        let Ok(c) = rusqlite::Connection::open_with_flags(&db, flags) else { continue };
        let _ = c.busy_timeout(std::time::Duration::from_millis(300));
        let Ok(mut q) = c.prepare("SELECT video_path, metadata FROM contents WHERE video_path LIKE ?1") else { continue };
        let rows = q.query_map([format!("%{name}")], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)));
        let Ok(rows) = rows else { continue };
        for (path, blob) in rows.flatten() {
            // `_` matches any letter in LIKE.
            if path.to_lowercase().ends_with(&name) {
                let titles = titles(&blob);
                if !titles.is_empty() {
                    return titles;
                }
            }
        }
    }
    vec![]
}

/// A text in Medal's metadata: the low half of the first byte says what it is (3 a number, 7 a
/// string), the high half its length, or 12 when the length follows in a byte.
fn text_at(b: &[u8], at: usize) -> Option<(String, usize)> {
    let tag = *b.get(at)?;
    if !matches!(tag & 15, 3 | 7) {
        return None;
    }
    let (len, from) = match tag >> 4 {
        12 => (*b.get(at + 1)? as usize, at + 2),
        n if n < 12 => (n as usize, at + 1),
        _ => return None,
    };
    Some((String::from_utf8(b.get(from..from + len)?.to_vec()).ok()?, from + len))
}

fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> {
    b.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| i + from)
}

/// The value right after a key.
fn value(b: &[u8], key: &str, from: usize) -> Option<(String, usize)> {
    let tag = ((key.len() as u8) << 4) | 7;
    let mut k = vec![tag];
    k.extend_from_slice(key.as_bytes());
    let at = find(b, &k, from)?;
    text_at(b, at + k.len())
}

/// The `audioStreams` list: an index and a title each. The game's own sound is named after its
/// program; Medal shows it as "Game".
fn titles(b: &[u8]) -> Vec<(usize, String)> {
    let game = value(b, "processName", 0).map(|v| v.0);
    let Some(mut at) = find(b, b"audioStreams", 0) else { return vec![] };
    let mut out = vec![];
    while let Some((index, after)) = value(b, "index", at)
        && after - at < 400
        && let Ok(index) = index.parse::<usize>()
        && let Some((title, next)) = value(b, "title", after)
    {
        let title = if game.as_deref() == Some(title.as_str()) { "Game".into() } else { title };
        out.push((index, title));
        at = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::Stream;

    fn s(key: &str) -> Vec<u8> {
        let mut v = if key.len() < 12 { vec![((key.len() as u8) << 4) | 7] } else { vec![0xc7, key.len() as u8] };
        v.extend_from_slice(key.as_bytes());
        v
    }

    #[test]
    fn reads_medal_titles() {
        let mut b = vec![0xdc, 0x18];
        for part in [s("processName"), s("wwm"), s("audioStreams"), vec![0xdb, 1, 0xf3, 0xcc, 0x46]] {
            b.extend(part);
        }
        for (i, title) in [("1", "All Audio"), ("2", "wwm"), ("3", "MedalEncoder"), ("5", "YouTube Music.exe")] {
            b.extend(s("index"));
            b.extend([0x13]);
            b.extend(i.as_bytes());
            b.extend(s("title"));
            b.extend(s(title));
            b.extend(s("codecName"));
            b.extend(s("aac"));
        }
        let got = titles(&b);
        let names: Vec<&str> = got.iter().map(|x| x.1.as_str()).collect();
        assert_eq!(names, ["All Audio", "Game", "MedalEncoder", "YouTube Music.exe"]);
        assert_eq!(got[3].0, 5);
        assert!(titles(b"nothing here").is_empty());
    }

    /// `TRIMMIFY_MEDAL_CLIP=<clip> cargo test -- --ignored medal`
    #[test]
    #[ignore]
    fn real_medal_clip() {
        let clip = PathBuf::from(std::env::var_os("TRIMMIFY_MEDAL_CLIP").unwrap());
        let names = medal_names(&clip);
        println!("{names:?}");
        assert!(!names.is_empty());
    }

    #[test]
    fn places_on_the_timeline() {
        let keep = [(1., 3.), (5., 9.)];
        assert_eq!(out_at(&keep, 2., 6.), 1.5);
        assert_eq!(source_at(&keep, 2., 1.5), 6.);
        assert_eq!(source_at(&keep, 1., 99.), 9.);
        let song = Track::file_at("a.mp3".into(), 3., 2.);
        let c = song.clips[0];
        // Starts half a second into the result, plays 3 s over the cut.
        assert_eq!(song.offset(&c, &keep, 2.), 0.5);
        assert_eq!(song.span(&c, &keep, 1., 10.), (2., 7.));
        assert_eq!(song.own_time(&keep, 1., 6.), Some(2.));
        assert_eq!(song.own_time(&keep, 1., 4.), None);
        let voice = Track { fit: Fit::Video, ..song.clone() };
        assert_eq!((voice.offset(&c, &keep, 2.), voice.span(&c, &keep, 1., 4.)), (2., (2., 4.)));
        assert_eq!(voice.own_time(&keep, 1., 4.), Some(2.));
    }

    #[test]
    fn cuts_trims_and_moves_pieces() {
        let keep = [(0., 10.)];
        let mut v = Track { fit: Fit::Video, ..Track::file_at("a.mp3".into(), 6., 2.) };
        // Cut at 5 s: 3 s into the file.
        assert!(v.split(&keep, 1., 5.) && !v.split(&keep, 1., 9.));
        assert_eq!(v.clips, [Clip { at: 2., from: 0., len: 3. }, Clip { at: 5., from: 3., len: 3. }]);
        // Too close to where it was cut.
        assert!(!v.split(&keep, 1., 5.02));
        // The second piece taken away to 8 s: a gap, then the rest of the song.
        v.clips[1].at = 8.;
        assert_eq!((v.own_time(&keep, 1., 6.), v.own_time(&keep, 1., 9.)), (None, Some(4.)));
        // Its start trimmed by a second: the song plays on from 4 s at the same place.
        v.trim_start(1, &keep, 1., 9.);
        assert_eq!(v.clips[1], Clip { at: 9., from: 4., len: 2. });
        // Never before the start of the file, never shorter than the shortest.
        v.trim_start(0, &keep, 1., 0.);
        assert_eq!(v.clips[0], Clip { at: 2., from: 0., len: 3. });
        v.trim_end(0, &keep, 1., 1.);
        assert!((v.clips[0].len - SHORTEST).abs() < 1e-9);
        v.trim_end(0, &keep, 1., 30.);
        assert_eq!(v.clips[0].len, 6.);
        // Laid over a cut result, at double speed: trimmed in seconds of the result.
        let cut = [(0., 2.), (4., 10.)];
        let mut m = Track::file_at("b.mp3".into(), 10., 1.);
        assert!(m.split(&cut, 2., 5.));
        // 5 s of the video is 1.5 s into the result: 1 s into the song.
        assert_eq!(m.clips[1], Clip { at: 5., from: 1., len: 9. });
        m.trim_start(1, &cut, 2., 6.);
        assert_eq!(m.clips[1], Clip { at: 6., from: 1.5, len: 8.5 });
        assert_eq!(m.own_time(&cut, 2., 7.), Some(2.));
        // A stream of the video stays in place: trimming it leaves a gap.
        let info = MediaInfo { duration: 10., has_audio: true, sounds: vec![Stream { index: 1, title: String::new() }], ..Default::default() };
        let mut g = inside(&info, &[]);
        assert!(g[0].whole() && single(&g) == Some(0));
        g[0].trim_start(0, &keep, 1., 3.);
        assert_eq!(g[0].clips[0], Clip { at: 3., from: 3., len: 7. });
        assert!(!g[0].whole() && single(&g).is_none() && !plain(&g));
        assert_eq!((g[0].own_time(&keep, 1., 2.), g[0].own_time(&keep, 1., 4.)), (None, Some(4.)));
    }

    #[test]
    fn names_and_plain() {
        let info = MediaInfo {
            has_audio: true,
            sounds: (1..=3).map(|index| Stream { index, title: String::new() }).collect(),
            ..Default::default()
        };
        let t = inside(&info, &[(2, "Discord".into())]);
        let mut m = inside(&info, &[(1, "All Audio".into()), (2, "Game".into())]);
        m.push(Track::file("song.mp3".into(), 3.));
        turn_on(&mut m, 1);
        assert!(!m[0].on && m[1].on && !m[2].on && m[3].on);
        turn_on(&mut m, 2);
        turn_on(&mut m, 0);
        assert!(m[0].on && !m[1].on && !m[2].on && m[3].on);
        assert_eq!(t.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Track 1", "Discord", "Track 3"]);
        assert!(plain(&t) && plain(&[]) && t[0].on && !t[1].on);
        let mut u = t.clone();
        u[1].on = true;
        assert!(!plain(&u) && single(&u).is_none());
        u[0].on = false;
        assert_eq!(single(&u), Some(1));
        u[1].volume = 0.5;
        assert!(single(&u).is_none() && any(&info, &u));
        u[1].on = false;
        assert!(!any(&info, &u) && any(&info, &[]));
    }
}

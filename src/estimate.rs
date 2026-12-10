//! How big the export will be, before it is made: a few short pieces spread over what is kept are
//! exported with the very same settings into the temp folder, and their size is scaled to the
//! whole length. Constant quality depends on the picture, so measuring beats any formula.
use crate::{
    editor::Editor,
    export::{self, Job, Kind},
    presets::Quality,
    runner::Run,
    settings::Settings,
    text,
};
use gpui::{App, Context};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Results this short are measured whole.
const WHOLE: f64 = 12.;
/// Pieces measured of a longer result, and their length in seconds of the source.
const PIECES: usize = 4;
const PIECE: f64 = 2.5;
/// Settings must stay put this long before measuring starts.
const SETTLE: Duration = Duration::from_millis(700);

/// Pieces of `keep` to measure: `PIECES` of `piece` seconds, spread evenly over it.
pub fn sample(keep: &[(f64, f64)], pieces: usize, piece: f64) -> Vec<(f64, f64)> {
    let total: f64 = keep.iter().map(|(a, b)| b - a).sum();
    if total <= WHOLE {
        return keep.to_vec();
    }
    let mut out: Vec<(f64, f64)> = vec![];
    for i in 0..pieces {
        // The middle of the i-th share of what is kept, in source time.
        let mut left = total * (i as f64 + 0.5) / pieces as f64;
        let Some(&(a, b)) = keep.iter().find(|(a, b)| {
            let inside = left <= b - a;
            if !inside {
                left -= b - a;
            }
            inside
        }) else {
            continue;
        };
        let mid = a + left;
        let (from, to) = ((mid - piece / 2.).max(a), (mid + piece / 2.).min(b));
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// Megabytes as shown: "860 KB", "4.2 MB", "37 MB".
pub fn label(mb: f64) -> String {
    match mb {
        m if m < 1. => format!("{:.0} KB", (m * 1024.).max(1.)),
        m if m < 10. => format!("{m:.1} MB"),
        m => format!("{m:.0} MB"),
    }
}

#[derive(Default)]
pub struct State {
    /// What the settings were when last looked at, and since when.
    seen: String,
    since: Option<Instant>,
    /// Measuring: for which settings, the run, its file and how many times longer the whole is.
    run: Option<(String, Run, PathBuf, f64)>,
    /// For which settings, and the megabytes (None: it could not be measured).
    pub result: Option<(String, Option<f64>)>,
}

impl State {
    pub fn measuring(&self) -> bool {
        self.run.is_some()
    }
}

impl Editor {
    /// The settings of the export as one string, and the sample to measure them with.
    fn sample_args(&self, cx: &App) -> Option<(String, Vec<String>, Option<export::Front>, f64, (Vec<text::Text>, (u32, u32)))> {
        let info = self.info.as_ref()?;
        let keep = self.timeline.kept();
        let mut o = cx.global::<Settings>().options.clone();
        o.blur = o.blur.possible();
        o.upscale = o.upscale.possible();
        let full = Job {
            input: &self.path,
            info,
            keep: &keep,
            crop: self.crop_px(),
            playhead: self.playhead,
            texts: &self.texts,
            sound: &self.tracks,
        };
        let all = export::flatten(&export::build(&o, &full).ok()?, &self.disabled);
        let kind = export::kind(&o.output_ext);
        let key = format!("{all:?}{:?}{}", self.texts, if kind == Kind::Image { self.playhead } else { 0. });
        // Fades would darken a short piece more than the whole.
        o.video_fx.retain(|f| !f.starts_with("fade"));
        o.audio_fx.retain(|f| !f.starts_with("fade"));
        // The AI is slow: two short pieces are enough to see its size.
        let (pieces, piece) = if o.upscale.on() { (2, 0.8) } else { (PIECES, PIECE) };
        let part = match kind {
            Kind::Image => keep.clone(),
            _ => sample(&keep, pieces, piece),
        };
        let job = Job { keep: &part, ..full };
        let args = export::flatten(&export::build(&o, &job).ok()?, &self.disabled);
        let scale = match kind {
            Kind::Image => 1.,
            _ => export::out_duration(&o, &keep) / export::out_duration(&o, &part),
        };
        let texts = (self.texts.clone(), self.canvas(cx).unwrap_or((2, 2)));
        Some((key, args, export::front(&o, &job), scale, texts))
    }

    /// Called a few times a second: measures again once the settings have settled.
    pub fn estimate_tick(&mut self, cx: &mut Context<Self>) {
        if self.exporting() || self.info.is_none() {
            self.estimate.run = None;
            return;
        }
        let o = &cx.global::<Settings>().options;
        // Stream copy keeps the source's own bit rate.
        if o.encoder == "copy" && export::kind(&o.output_ext) == Kind::Video {
            let info = self.info.as_ref().unwrap();
            let length: f64 = self.timeline.kept().iter().map(|(a, b)| b - a).sum();
            let mb = info.bitrate_kbps as f64 * length / 8. / 1024.;
            self.estimate.result = Some(("copy".into(), Some(mb)));
            self.estimate.run = None;
            return;
        }
        if self.estimate.result.as_ref().is_some_and(|r| r.0 == "copy") {
            self.estimate.result = None;
        }
        let Some((key, args, front, scale, texts)) = self.sample_args(cx) else {
            self.estimate.run = None;
            self.estimate.result = None;
            return;
        };
        let e = &mut self.estimate;
        if let Some((k, run, out, scale)) = &e.run {
            if *k != key {
                e.run = None;
            } else if !run.running() {
                let done = run.status.lock().unwrap().finished.clone();
                let mb = std::fs::metadata(out).ok().filter(|_| matches!(done, Some(Ok(())))).map(|m| m.len() as f64 / 1048576. * scale);
                let _ = std::fs::remove_file(out);
                e.result = Some((key.clone(), mb));
                e.run = None;
                cx.notify();
            }
            return;
        }
        if e.result.as_ref().is_some_and(|r| r.0 == key) {
            return;
        }
        if e.seen != key {
            (e.seen, e.since) = (key, Some(Instant::now()));
            return;
        }
        if e.since.is_none_or(|t| t.elapsed() < SETTLE) {
            return;
        }
        let ext = &cx.global::<Settings>().options.output_ext;
        let out = std::env::temp_dir().join(format!("trimmify-size-{}.{ext}", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let started = text::write(&texts.0, texts.1).and_then(|work| Run::spawn_in(work, args, Some(out.clone()), 1., front));
        match started {
            Ok(run) => self.estimate.run = Some((key, run, out, scale)),
            Err(_) => self.estimate.result = Some((key, None)),
        }
        cx.notify();
    }

    /// "about 12 MB", "measuring…", or nothing when it is not known.
    pub fn size_label(&self, cx: &App) -> Option<String> {
        let o = &cx.global::<Settings>().options;
        let e = &self.estimate;
        let mb = match &e.result {
            Some((k, mb)) if *k == e.seen || k == "copy" => (*mb)?,
            _ if e.measuring() || e.since.is_some() => return Some("measuring…".into()),
            _ => return None,
        };
        let capped = o.quality == Quality::SizeLimit && export::kind(&o.output_ext) == Kind::Video;
        Some(format!("about {}", label(if capped { mb.min(o.size_mb) } else { mb })))
    }

    /// Starts looking every so often, for as long as the editor lives.
    pub fn watch_size(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |this, cx| this.estimate_tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_results_are_measured_whole() {
        assert_eq!(sample(&[(1., 5.), (8., 12.)], 4, 2.5), vec![(1., 5.), (8., 12.)]);
    }

    #[test]
    fn pieces_spread_over_what_is_kept() {
        let s = sample(&[(0., 40.)], 4, 2.);
        assert_eq!(s, vec![(4., 6.), (14., 16.), (24., 26.), (34., 36.)]);
        // A piece never leaves the part it is in.
        let s = sample(&[(0., 20.), (100., 101.)], 4, 2.);
        assert!(s.iter().all(|(a, b)| (*a >= 0. && *b <= 20.) || (*a >= 100. && *b <= 101.)), "{s:?}");
    }

    #[test]
    fn labels() {
        assert_eq!((label(0.5), label(4.24), label(37.4)), ("512 KB".into(), "4.2 MB".into(), "37 MB".into()));
    }

    /// The same with the default settings on a real clip: TRIMMIFY_ESTIMATE_VIDEO=<file> cargo test real_clip -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_clip() {
        let src = PathBuf::from(std::env::var("TRIMMIFY_ESTIMATE_VIDEO").unwrap());
        compare(&src, crate::settings::Options::default(), 0.25);
    }

    fn compare(src: &std::path::Path, o: crate::settings::Options, within: f64) {
        let info = crate::ffmpeg::probe(src).unwrap();
        let dir = std::env::temp_dir().join(format!("trimmify-compare-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let size = |keep: &[(f64, f64)], name: &str| {
            let job = Job { input: src, info: &info, keep, crop: None, playhead: 0., texts: &[], sound: &[] };
            let args = export::flatten(&export::build(&o, &job).unwrap(), &Default::default());
            let out = dir.join(name);
            let r = Run::spawn(args, Some(out.clone()), 1.).unwrap();
            while r.running() {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(r.status.lock().unwrap().finished.clone().unwrap(), Ok(()));
            std::fs::metadata(out).unwrap().len() as f64
        };
        let keep = [(0., info.duration)];
        let part = sample(&keep, PIECES, PIECE);
        let guess = size(&part, "part.mp4") * info.duration / part.iter().map(|(a, b)| b - a).sum::<f64>();
        let real = size(&keep, "whole.mp4");
        println!("guess {:.1} MB, real {:.1} MB", guess / 1048576., real / 1048576.);
        std::fs::remove_dir_all(dir).ok();
        assert!((guess / real - 1.).abs() < within, "guess {guess}, real {real}");
    }

    /// The measured size is near the real one: a noisy 40 s video, exported whole and estimated.
    #[test]
    fn near_the_real_size() {
        use crate::{ffmpeg, settings::Options};
        let dir = std::env::temp_dir().join(format!("trimmify-estimate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        let made = ffmpeg::command("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=40,noise=alls=30:allf=t", "-f", "lavfi"])
            .args(["-i", "sine=f=440:d=40", "-c:v", "libx264", "-crf", "18", "-c:a", "aac", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        compare(&src, Options { encoder: "libx264".into(), quality: Quality::Medium, ..Default::default() }, 0.25);
        std::fs::remove_dir_all(dir).ok();
    }
}

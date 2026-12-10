//! Captions from what is said in the video: ffmpeg's `whisper` filter (whisper.cpp) writes an srt,
//! which becomes texts on the picture. The speech model is not part of the app: it is downloaded
//! only when the owner asks for it, into a folder of its own next to ffmpeg.
use crate::{ffmpeg, setup::Package, sound};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

pub struct Model {
    pub label: &'static str,
    pub note: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

const HOME: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// From the quickest to the most accurate. Sizes and hashes as Hugging Face lists them.
pub const MODELS: [Model; 3] = [
    Model {
        label: "Fast",
        note: "148 MB · clear English speech",
        file: "ggml-base.bin",
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        size: 147_951_465,
    },
    Model {
        label: "Better",
        note: "488 MB · most languages",
        file: "ggml-small.bin",
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        size: 487_601_967,
    },
    Model {
        label: "Best",
        note: "574 MB · most accurate, noisy game clips",
        file: "ggml-large-v3-turbo-q5_0.bin",
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        size: 574_041_195,
    },
];

/// Tells speech from game noise and music, so nothing is "heard" where nobody talks.
const VAD: Model = Model {
    label: "Voice finder",
    note: "",
    file: "ggml-silero-v5.1.2.bin",
    sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
    size: 885_098,
};
const VAD_URL: &str = "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin";

/// whisper's code and the name in the list. "translate" writes English whatever is spoken.
pub const LANGUAGES: [(&str, &str); 12] = [
    ("auto", "Find out by itself"),
    ("en", "English"),
    ("tr", "Turkish"),
    ("translate", "Any, written in English"),
    ("de", "German"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("ar", "Arabic"),
    ("ja", "Japanese"),
];

/// Longest caption on screen at once, in letters; longer sentences are shown in parts.
const LONGEST: usize = 42;

pub fn folder() -> Option<PathBuf> {
    Some(crate::setup::folder()?.parent()?.join("whisper"))
}

fn have(m: &Model) -> bool {
    folder().is_some_and(|d| std::fs::metadata(d.join(m.file)).is_ok_and(|f| f.len() == m.size))
}

/// The model and the voice finder are both here.
pub fn ready(model: usize) -> bool {
    have(&MODELS[model]) && have(&VAD)
}

/// What still has to come for `model`.
pub fn downloads(model: usize) -> Vec<(Package, PathBuf)> {
    let Some(dir) = folder() else { return vec![] };
    let m = &MODELS[model];
    let wanted = [(m, format!("{HOME}{}", m.file)), (&VAD, VAD_URL.to_string())];
    wanted
        .into_iter()
        .filter(|(m, _)| !have(m))
        .map(|(m, url)| (Package { url, sha256: m.sha256.into(), size: m.size }, dir.join(m.file)))
        .collect()
}

/// Bytes still to download for `model`.
pub fn missing_size(model: usize) -> u64 {
    downloads(model).iter().map(|d| d.0.size).sum()
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1e6)
}

/// Removes a downloaded model.
pub fn remove(model: usize) {
    if let Some(d) = folder() {
        let _ = std::fs::remove_file(d.join(MODELS[model].file));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Source time.
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// When each word starts.
    pub words: Vec<f64>,
}

fn srt_time(s: &str) -> Option<f64> {
    let (hms, ms) = s.trim().split_once([',', '.'])?;
    let mut parts = hms.split(':').map(|p| p.trim().parse::<f64>());
    let (h, m, sec) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    Some(h * 3600. + m * 60. + sec + ms.trim().parse::<f64>().ok()? / 10f64.powi(ms.trim().len() as i32))
}

pub fn parse_srt(s: &str) -> Vec<Line> {
    let mut out = vec![];
    for block in s.replace('\r', "").split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(mut first) = lines.next() else { continue };
        if !first.contains("-->") {
            first = match lines.next() {
                Some(l) => l,
                None => continue,
            };
        }
        let Some((a, b)) = first.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (srt_time(a), srt_time(b)) else { continue };
        let text = lines.collect::<Vec<_>>().join(" ");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        // whisper marks sounds it does not take for words like this: [music], (laughs).
        let noise = text.starts_with(['[', '(']) && text.ends_with([']', ')']);
        if !text.is_empty() && !noise && end > start {
            out.push(Line { start, end, text, words: vec![start] });
        }
    }
    out
}

/// whisper gives one word at a time (`max_len=1`): they are put together into captions of at most
/// `LONGEST` letters, a new one after a sentence ends or a pause. Sounds in brackets are left out.
pub fn group(words: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let mut sound = false;
    let mut ended = true;
    for w in words {
        let text = w.text.trim_matches('"').trim().to_string();
        if text.starts_with(['[', '(']) {
            sound = true;
        }
        if sound {
            sound = !text.ends_with([']', ')']);
            continue;
        }
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(l) if !ended && w.start - l.end < 0.7 && l.text.chars().count() + 1 + text.chars().count() <= LONGEST => {
                l.text.push(' ');
                l.text.push_str(&text);
                l.end = w.end;
                l.words.push(w.start);
            }
            _ => out.push(Line { start: w.start, end: w.end, words: vec![w.start], text: text.clone() }),
        }
        ended = text.ends_with(['.', '?', '!']);
    }
    out
}

/// Only what is kept on the timeline, cut to it.
pub fn kept(lines: Vec<Line>, keep: &[(f64, f64)]) -> Vec<Line> {
    lines
        .into_iter()
        .filter_map(|l| {
            let (a, b) = keep.iter().find(|(a, b)| l.start < *b && l.end > *a)?;
            let (start, end) = (l.start.max(*a), l.end.min(*b));
            let mut words: Vec<f64> = l.words.iter().filter(|w| **w < end).map(|w| w.max(start)).collect();
            if words.is_empty() {
                words.push(start);
            }
            Some(Line { start, end, words, ..l })
        })
        .filter(|l| l.end - l.start > 0.05)
        .collect()
}

fn clock(t: f64) -> String {
    let ms = (t.max(0.) * 1000.).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// An srt of the result: times as they are after the cuts and the speed change.
pub fn to_srt(lines: &[(f64, f64, String)], keep: &[(f64, f64)], speed: f64) -> String {
    let mut s = String::new();
    for (i, (a, b, text)) in lines.iter().enumerate() {
        let (a, b) = (sound::out_at(keep, speed, *a), sound::out_at(keep, speed, *b));
        s += &format!("{}\n{} --> {}\n{}\n\n", i + 1, clock(a), clock(b), text);
    }
    s
}

/// The ffmpeg arguments: the streams heard, from `from` to `to`, into whisper.
fn args(input: &Path, streams: &[usize], (from, to): (f64, f64), language: &str, out: &str, model: &str) -> Vec<String> {
    let num = crate::export::num;
    let mut a: Vec<String> = ["-hide_banner", "-nostats", "-progress", "pipe:1", "-ss"].map(String::from).into();
    a.extend([num(from), "-to".into(), num(to), "-i".into(), input.to_string_lossy().into()]);
    let into = match streams.len() {
        0 | 1 => format!("[0:a:{}]", streams.first().copied().unwrap_or(0)),
        n => format!("{}amix=inputs={n}:normalize=0,", streams.iter().map(|s| format!("[0:a:{s}]")).collect::<String>()),
    };
    let (lang, translate) = if language == "translate" { ("auto", 1) } else { (language, 0) };
    // Paths are names in the model folder, where ffmpeg runs: no colons to escape.
    let whisper = format!(
        "whisper=model={model}:language={lang}:translate={translate}:queue=10:vad_model={}:destination={out}:format=srt:max_len=1",
        VAD.file
    );
    a.extend(["-filter_complex".into(), format!("{into}aresample=16000,{whisper}"), "-f".into(), "null".into(), "-".into()]);
    a
}

#[derive(Default)]
struct Status {
    done: f64,
    log: Vec<String>,
    result: Option<Result<Vec<Line>, String>>,
}

/// whisper at work. Dropping it stops it.
pub struct Job {
    status: Arc<Mutex<Status>>,
    child: Arc<Mutex<Child>>,
    length: f64,
}

impl Job {
    /// Captions for `input` from `from` to `to` (source time), from the video's sound `streams`.
    pub fn start(input: &Path, streams: &[usize], range: (f64, f64), model: usize, language: &str) -> Result<Self, String> {
        let dir = folder().ok_or("No folder for the speech model.")?;
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let out = format!("captions-{}-{}.srt", std::process::id(), COUNT.fetch_add(1, Relaxed));
        let _ = std::fs::remove_file(dir.join(&out));
        let mut child = ffmpeg::command("ffmpeg")
            .args(args(input, streams, range, language, &out, MODELS[model].file))
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start ffmpeg: {e}"))?;
        let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let status = Arc::new(Mutex::new(Status::default()));
        let child = Arc::new(Mutex::new(child));
        let s = status.clone();
        let err = std::thread::spawn(move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut s = s.lock().unwrap();
                s.log.push(l);
                if s.log.len() > 60 {
                    s.log.remove(0);
                }
            }
        });
        let (s, c) = (status.clone(), child.clone());
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(v) = l.strip_prefix("out_time_us=") {
                    s.lock().unwrap().done = v.trim().parse::<f64>().unwrap_or(0.) / 1e6;
                }
            }
            let _ = err.join();
            let code = loop {
                if let Ok(Some(code)) = c.lock().unwrap().try_wait() {
                    break Some(code);
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            };
            let file = dir.join(&out);
            let srt = std::fs::read_to_string(&file);
            let _ = std::fs::remove_file(&file);
            let mut s = s.lock().unwrap();
            s.result = Some(match code {
                Some(c) if c.success() => {
                    let lines = parse_srt(&srt.unwrap_or_default());
                    Ok(lines.into_iter().map(|l| Line { start: l.start + range.0, end: l.end + range.0, ..l }).collect())
                }
                _ => {
                    let last = s.log.iter().rev().find(|l| l.to_lowercase().contains("error")).or(s.log.last());
                    Err(last.cloned().unwrap_or("Making captions failed.".into()))
                }
            });
        });
        Ok(Self { status, child, length: (range.1 - range.0).max(0.01) })
    }

    /// 0 to 1.
    pub fn progress(&self) -> f32 {
        (self.status.lock().unwrap().done / self.length).clamp(0., 1.) as f32
    }

    pub fn finished(&self) -> Option<Result<Vec<Line>, String>> {
        self.status.lock().unwrap().result.take()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.child.lock().unwrap().kill();
    }
}

// ---- in the editor ----

use crate::{
    editor::Editor,
    naming,
    settings::Settings,
    setup::Setup,
    sound::Source,
    text::Text,
};
use gpui::{App, Context};

#[derive(Default)]
pub struct State {
    pub job: Option<Job>,
    pub download: Option<Setup>,
    /// The model being downloaded, so the captions follow once it is here.
    then: Option<usize>,
}

impl State {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.download.is_some()
    }

    /// 0 to 1, of the download or of the listening.
    pub fn progress(&self) -> f32 {
        match (&self.download, &self.job) {
            (Some(d), _) => d.got.load(Relaxed) as f32 / d.size.max(1) as f32,
            (_, Some(j)) => j.progress(),
            _ => 0.,
        }
    }
}

/// How a new caption looks unless the old ones were changed: bold, thick outline, low on the picture.
fn caption(id: u64, l: &Line, look: Option<&Text>, mark: Option<usize>) -> Text {
    let base = Text { y: 0.84, style: 3, motion: 1, length: 0, ..Text::new(id, l.start, l.end) };
    let t = look.cloned().unwrap_or(base);
    let (content, words) = (l.text.clone(), l.words.clone());
    Text { id, content, start: l.start, end: l.end, caption: true, words, mark, lit: None, ..t }
}

/// Colours the spoken word can take (indexes into `text::COLORS`), after "Plain".
pub const MARKS: [usize; 6] = [1, 4, 2, 3, 5, 0];

impl Editor {
    pub fn caption_model(&self, cx: &App) -> usize {
        cx.global::<Settings>().caption_model.min(MODELS.len() - 1)
    }

    pub fn has_captions(&self) -> bool {
        self.texts.iter().any(|t| t.caption)
    }

    /// Downloads the model first when it is not here.
    pub fn make_captions(&mut self, cx: &mut Context<Self>) {
        if self.captions.busy() || self.info.is_none() {
            return;
        }
        let model = self.caption_model(cx);
        if !ready(model) {
            self.captions.download = Some(Setup::start_files(downloads(model)));
            self.captions.then = Some(model);
            self.watch_captions(cx);
            return;
        }
        let info = self.info.as_ref().unwrap();
        if info.sounds.is_empty() {
            self.notice = Some((true, "This video has no sound to make captions from.".into()));
            return;
        }
        // What is heard of the video itself; added music would only get in the way.
        let mut streams: Vec<usize> = self
            .tracks
            .iter()
            .filter(|t| t.on && t.volume > 0.)
            .filter_map(|t| match t.source {
                Source::Inside(n) => Some(n),
                Source::File(_) => None,
            })
            .collect();
        if streams.is_empty() {
            streams.push(0);
        }
        let keep = self.timeline.kept();
        let (Some(first), Some(last)) = (keep.first(), keep.last()) else { return };
        let language = LANGUAGES[cx.global::<Settings>().caption_language.min(LANGUAGES.len() - 1)].0;
        match Job::start(&self.path, &streams, (first.0, last.1), model, language) {
            Ok(j) => {
                self.captions.job = Some(j);
                self.notice = None;
                self.watch_captions(cx);
            }
            Err(e) => self.notice = Some((true, e)),
        }
        cx.notify();
    }

    pub fn stop_captions(&mut self, cx: &mut Context<Self>) {
        (self.captions.job, self.captions.download, self.captions.then) = (None, None, None);
        cx.notify();
    }

    fn watch_captions(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                let go_on = this.update(cx, |this, cx| this.caption_tick(cx));
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// False once nothing is running.
    fn caption_tick(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if let Some(d) = &mut self.captions.download {
            let Some(done) = d.finished() else { return true };
            self.captions.download = None;
            match done {
                // Still the model picked: go on to the captions.
                Ok(()) if self.captions.then.take() == Some(self.caption_model(cx)) => self.make_captions(cx),
                Ok(()) => {}
                Err(e) => self.notice = Some((true, e)),
            }
            return false;
        }
        let Some(job) = &self.captions.job else { return false };
        let Some(done) = job.finished() else { return true };
        self.captions.job = None;
        match done {
            Ok(lines) => {
                let lines = group(lines);
                let lines = kept(lines, &self.timeline.kept());
                let mark = cx.global::<Settings>().caption_mark;
                let look = self.texts.iter().find(|t| t.caption).cloned();
                self.texts.retain(|t| !t.caption);
                if self.picked.is_some_and(|p| !self.texts.iter().any(|t| t.id == p)) {
                    self.picked = None;
                }
                for l in &lines {
                    self.text_count += 1;
                    self.texts.push(caption(self.text_count, l, look.as_ref(), mark));
                }
                self.notice = Some(match lines.len() {
                    0 => (true, "No speech was found. If the voice is on its own track, switch that track on in Sound.".into()),
                    n => (false, format!("{n} captions added. Click one to change it; \"Same look for all\" copies its look.")),
                });
            }
            Err(e) => {
                self.notice = Some((true, e));
                self.show_logs = false;
            }
        }
        false
    }

    /// Plain captions (`None`) or the spoken word in a colour, for all of them and the next ones.
    pub fn mark_captions(&mut self, mark: Option<usize>, cx: &mut Context<Self>) {
        for t in self.texts.iter_mut().filter(|t| t.caption) {
            t.mark = mark;
        }
        self.options(cx, |s| s.caption_mark = mark);
    }

    pub fn remove_captions(&mut self, cx: &mut Context<Self>) {
        self.texts.retain(|t| !t.caption);
        if self.picked.is_some_and(|p| !self.texts.iter().any(|t| t.id == p)) {
            self.picked = None;
        }
        cx.notify();
    }

    /// Every caption takes the look and place of the picked one.
    pub fn caption_look_for_all(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.picked_text().cloned() else { return };
        for t in self.texts.iter_mut().filter(|t| t.caption) {
            let (content, words) = (std::mem::take(&mut t.content), std::mem::take(&mut t.words));
            *t = Text { id: t.id, content, start: t.start, end: t.end, caption: true, words, lit: None, ..from.clone() };
        }
        self.notice = Some((false, "Every caption now looks like this one.".into()));
        cx.notify();
    }

    /// The captions as an srt next to the exports, timed like the result (for YouTube and players).
    pub fn save_srt(&mut self, cx: &mut Context<Self>) {
        let mut lines: Vec<(f64, f64, String)> =
            self.texts.iter().filter(|t| t.caption).map(|t| (t.start, t.end, t.content.clone())).collect();
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let speed = cx.global::<Settings>().options.speed;
        let srt = to_srt(&lines, &self.timeline.kept(), speed);
        let source = self.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let out = naming::path(&self.save_dir(cx), &format!("{source}_captions"), "srt");
        self.notice = Some(match std::fs::write(&out, srt) {
            Ok(()) => (false, format!("Saved {}", out.file_name().unwrap_or_default().to_string_lossy())),
            Err(e) => (true, format!("Could not save the captions: {e}")),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_srt() {
        let s = "1\r\n00:00:01,500 --> 00:00:03,000\r\n Hello there\r\n\r\n2\n00:00:04,000 --> 00:00:05,250\n[MUSIC]\n\n3\n00:01:02,000 --> 00:01:03,500\nİki satır\nbir yazı\n";
        let l = parse_srt(s);
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].start, l[0].end, l[0].text.as_str()), (1.5, 3., "Hello there"));
        assert_eq!((l[1].start, l[1].text.as_str()), (62., "İki satır bir yazı"));
    }

    #[test]
    fn words_into_captions() {
        let w = |a: f64, t: &str| Line { start: a, end: a + 0.3, text: t.into(), words: vec![a] };
        let said = vec![w(0., "I"), w(0.3, "don't"), w(0.6, "play"), w(0.9, "that."), w(1.2, "\"Come"), w(1.5, "[Music"), w(1.8, "plays]"), w(3., "here")];
        let got = group(said);
        let texts: Vec<_> = got.iter().map(|l| (l.text.as_str(), l.words.clone())).collect();
        assert_eq!(texts, vec![("I don't play that.", vec![0., 0.3, 0.6, 0.9]), ("Come", vec![1.2]), ("here", vec![3.])]);
        let long = (0..20).map(|i| w(i as f64 * 0.3, "word")).collect();
        assert!(group(long).iter().all(|l| l.text.chars().count() <= LONGEST && l.words.len() == l.text.split(' ').count()));
    }

    #[test]
    fn only_what_is_kept() {
        let l = |a, b| Line { start: a, end: b, text: "x".into(), words: vec![a] };
        let got = kept(vec![l(0., 2.), l(3., 4.), l(5., 9.)], &[(1., 2.5), (6., 8.)]);
        assert_eq!(got, vec![l(1., 2.), l(6., 8.)]);
        let two = Line { words: vec![5., 6.5, 8.5], ..l(5., 9.) };
        assert_eq!(kept(vec![two], &[(6., 8.)])[0].words, vec![6., 6.5]);
    }

    #[test]
    fn srt_of_the_result() {
        let s = to_srt(&[(4., 5., "hi".into())], &[(0., 1.), (3., 10.)], 2.);
        assert_eq!(s, "1\n00:00:01,000 --> 00:00:01,500\nhi\n\n");
    }

    #[test]
    fn arguments() {
        let a = args(Path::new("C:/v.mp4"), &[1, 2], (2., 9.), "translate", "o.srt", "m.bin").join(" ");
        assert!(a.contains("-ss 2 -to 9 -i C:/v.mp4"));
        assert!(a.contains("[0:a:1][0:a:2]amix=inputs=2:normalize=0,aresample=16000,whisper=model=m.bin:language=auto:translate=1"));
        assert!(a.ends_with("format=srt:max_len=1 -f null -"));
    }

    /// The whole way with the spoken word marked: speech, captions, export, two frames as png in
    /// TRIMMIFY_FRAMES. cargo test highlight_export -- --ignored
    #[test]
    #[ignore]
    fn highlight_export() {
        use crate::{export, runner::Run, settings::Options};
        let model = (0..MODELS.len()).rev().find(|m| ready(*m)).expect("no model downloaded");
        let frames = PathBuf::from(std::env::var("TRIMMIFY_FRAMES").unwrap());
        let dir = std::env::temp_dir().join(format!("trimmify-mark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("say.wav");
        let ps = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.Rate = -2; $s.SetOutputToWaveFile('{}'); $s.Speak('I dont play like that.'); $s.Dispose()",
            wav.display()
        );
        assert!(std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).status().unwrap().success());
        let src = dir.join("src.mp4");
        let made = ffmpeg::command("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=c=0x334455:s=720x1280:r=30:d=4", "-i"])
            .arg(&wav)
            .args(["-c:v", "libx264", "-c:a", "aac", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        let job = Job::start(&src, &[0], (0., 4.), model, "en").unwrap();
        let words = loop {
            if let Some(r) = job.finished() {
                break r.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let lines = kept(group(words), &[(0., 4.)]);
        println!("{lines:?}");
        let texts: Vec<Text> = lines.iter().enumerate().map(|(i, l)| caption(i as u64, l, None, Some(1))).collect();
        let info = ffmpeg::probe(&src).unwrap();
        let o = Options { encoder: "libx264".into(), ..Default::default() };
        let keep = [(0., info.duration)];
        let j = export::Job { input: &src, info: &info, keep: &keep, crop: None, playhead: 0., texts: &texts, sound: &[] };
        let args = export::flatten(&export::build(&o, &j).unwrap(), &Default::default());
        let out = dir.join("out.mp4");
        let r = Run::spawn_in(crate::text::write(&texts, (720, 1280)).unwrap(), args, Some(out.clone()), 1., None).unwrap();
        while r.running() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(r.status.lock().unwrap().finished.clone().unwrap(), Ok(()));
        let w = &texts[0].words;
        for (n, at) in [w[0] + 0.05, w[w.len() - 1] + 0.05].into_iter().enumerate() {
            let png = frames.join(format!("mark-{n}.png"));
            let mut c = ffmpeg::command("ffmpeg");
            c.args(["-y", "-v", "error", "-ss", &format!("{at:.2}"), "-i"]).arg(&out).args(["-frames:v", "1"]).arg(&png);
            assert!(c.status().unwrap().success());
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// Needs a downloaded model: TRIMMIFY_WHISPER_TEST=1 cargo test captions -- --ignored
    #[test]
    #[ignore]
    fn real_whisper() {
        let model = (0..MODELS.len()).rev().find(|m| ready(*m)).expect("no model downloaded");
        let dir = std::env::temp_dir().join(format!("trimmify-captions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("say.wav");
        // Windows' own voice says a sentence.
        let ps = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.SetOutputToWaveFile('{}'); $s.Speak('Hello, this is a test of the captions.'); $s.Dispose()",
            wav.display()
        );
        assert!(std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).status().unwrap().success());
        let job = Job::start(&wav, &[0], (0., 10.), model, "en").unwrap();
        let lines = loop {
            if let Some(r) = job.finished() {
                break r.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let all = lines.iter().map(|l| l.text.to_lowercase()).collect::<String>();
        assert!(all.contains("test") && all.contains("caption"), "{lines:?}");
        std::fs::remove_dir_all(dir).ok();
    }
}

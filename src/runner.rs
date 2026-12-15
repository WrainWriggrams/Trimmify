//! Runs ffmpeg in the background and collects log lines and progress.
use crate::{export::Front, ffmpeg, upscale::Engine};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, mpsc::sync_channel},
};

const MAX_LINES: usize = 400;

#[derive(Default)]
pub struct Status {
    pub lines: VecDeque<String>,
    pub percent: f64,
    pub eta: Option<f64>,
    pub finished: Option<Result<(), String>>,
}

impl Status {
    fn push(&mut self, line: String) {
        self.lines.push_back(line);
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
    }
}

pub struct Run {
    pub status: Arc<Mutex<Status>>,
    child: Arc<Mutex<Child>>,
    /// The ffmpeg in front of it, when frames are enlarged.
    front: Option<Arc<Mutex<Child>>>,
    stopped: Arc<Mutex<bool>>,
    cleanup: Option<std::thread::JoinHandle<()>>,
    pub output: Option<PathBuf>,
}

/// `clip.mp4` -> `.clip.part.mp4`: a failed export never touches an existing file.
fn part_path(out: &Path) -> PathBuf {
    let stem = out.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = out.extension().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    out.with_file_name(format!(".{stem}.part.{ext}"))
}

/// Frames from `front` through the AI into `main`. The error it stopped with, if any.
fn enlarge(f: &Front, front: &Mutex<Child>, mut to: impl Write + Send) -> Result<(), String> {
    let (mut from, log) = {
        let mut c = front.lock().unwrap();
        (c.stdout.take().unwrap(), c.stderr.take().unwrap())
    };
    let log = std::thread::spawn(move || {
        let mut last = String::new();
        read_lines(log, |l| last = l);
        last
    });
    let (w, h) = (f.size.0 as usize, f.size.1 as usize);
    let engine = Engine::new(f.upscale, w, h);
    let engine = engine.inspect_err(|_| _ = front.lock().unwrap().kill())?;
    let (small, frames) = sync_channel::<Vec<u8>>(2);
    let (big, results) = sync_channel::<Vec<u8>>(2);
    std::thread::scope(|s| {
        // Reading and writing beside the AI, so it never waits for them.
        s.spawn(move || {
            loop {
                let mut frame = vec![0; w * h * 3];
                if from.read_exact(&mut frame).is_err() || small.send(frame).is_err() {
                    break;
                }
            }
        });
        s.spawn(move || results.into_iter().all(|frame| to.write_all(&frame).is_ok()));
        for frame in frames {
            let mut out = vec![0; w * h * 12];
            engine.run(&frame, &mut out)?;
            if big.send(out).is_err() {
                return Err(String::new());
            }
        }
        drop(big);
        Ok(())
    })?;
    match front.lock().unwrap().wait() {
        Ok(s) if s.success() => Ok(()),
        _ => Err(format!("Reading the video failed. {}", log.join().unwrap_or_default())),
    }
}

fn read_lines(pipe: impl Read, mut each: impl FnMut(String)) {
    // ffmpeg separates status lines with \r, so split on both.
    let mut reader = BufReader::new(pipe);
    let mut buf = vec![];
    while reader.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
        for line in String::from_utf8_lossy(&buf).split(['\r', '\n']) {
            if !line.trim().is_empty() {
                each(line.trim_end().to_string());
            }
        }
        buf.clear();
    }
}

impl Run {
    /// `output` is appended to the arguments; `None` just runs the command and logs everything.
    pub fn spawn(args: Vec<String>, output: Option<PathBuf>, duration: f64) -> Result<Self, String> {
        Self::spawn_in(None, args, output, duration, None)
    }

    /// `work` is the folder ffmpeg runs in. It is removed when done.
    pub fn spawn_in(
        work: Option<PathBuf>,
        args: Vec<String>,
        output: Option<PathBuf>,
        duration: f64,
        front: Option<Front>,
    ) -> Result<Self, String> {
        Self::spawn_then(work, args, output, duration, front, None)
    }

    /// As `spawn_in`; `after` changes the finished file before it gets its name.
    pub fn spawn_then(
        work: Option<PathBuf>,
        args: Vec<String>,
        output: Option<PathBuf>,
        duration: f64,
        front: Option<Front>,
        after: Option<fn(&Path) -> Result<(), String>>,
    ) -> Result<Self, String> {
        let part = output.as_deref().map(part_path);
        let mut cmd = ffmpeg::command("ffmpeg");
        cmd.arg("-hide_banner");
        if part.is_some() {
            cmd.args(["-y", "-nostats", "-progress", "pipe:1"]);
        }
        cmd.args(&args);
        if let Some(p) = &part {
            cmd.arg(p);
        }
        if let Some(dir) = &work {
            cmd.current_dir(dir);
        }
        if front.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                let _ = work.as_ref().map(std::fs::remove_dir_all);
                format!("Could not start ffmpeg: {e}")
            })?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let status = Arc::new(Mutex::new(Status::default()));
        let stopped = Arc::new(Mutex::new(false));
        let stdin = child.stdin.take();
        let child = Arc::new(Mutex::new(child));

        let failure = Arc::new(Mutex::new(None));
        let (mut first, mut enlarging) = (None, None);
        if let (Some(f), Some(stdin)) = (front, stdin) {
            let spawned = ffmpeg::command("ffmpeg").args(&f.args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
            let source = spawned.map_err(|e| {
                let _ = child.lock().unwrap().kill();
                let _ = work.as_ref().map(std::fs::remove_dir_all);
                format!("Could not start ffmpeg: {e}")
            })?;
            let source = Arc::new(Mutex::new(source));
            first = Some(source.clone());
            let (main, failure) = (child.clone(), failure.clone());
            enlarging = Some(std::thread::spawn(move || {
                if let Err(e) = enlarge(&f, &source, stdin) {
                    // Otherwise the half that arrived would count as the whole.
                    failure.lock().unwrap().get_or_insert(e);
                    let _ = source.lock().unwrap().kill();
                    let _ = main.lock().unwrap().kill();
                }
            }));
        }

        let s = status.clone();
        let err = std::thread::spawn(move || {
            read_lines(stderr, |l| s.lock().unwrap().push(l));
        });
        let s = status.clone();
        let exporting = part.is_some();
        let out = std::thread::spawn(move || {
            let mut speed = 0f64;
            let mut done = 0f64;
            read_lines(stdout, |l| {
                let mut s = s.lock().unwrap();
                if !exporting {
                    s.push(l);
                    return;
                }
                let Some((k, v)) = l.split_once('=') else { return };
                match k.trim() {
                    "out_time_us" => done = v.trim().parse().unwrap_or(done * 1e6) / 1e6,
                    "speed" => speed = v.trim().trim_end_matches('x').parse().unwrap_or(speed),
                    "progress" => {
                        s.percent = (done / duration * 100.).clamp(0., 100.);
                        s.eta = (speed > 0.).then(|| ((duration - done) / speed).max(0.));
                    }
                    _ => {}
                }
            });
        });
        let source = first.clone();
        let (s, c, stop, target) = (status.clone(), child.clone(), stopped.clone(), output.clone());
        let cleanup = std::thread::spawn(move || {
            let _ = out.join();
            let _ = err.join();
            // Both pipes are closed, so the process is ending: this wait is short.
            let code = c.lock().unwrap().wait();
            if let Some(t) = enlarging {
                if !code.as_ref().is_ok_and(|s| s.success()) {
                    let _ = source.unwrap().lock().unwrap().kill();
                }
                let _ = t.join();
            }
            // Empty: this ffmpeg ended first, and its own log says why.
            let failed = failure.lock().unwrap().take().filter(|f: &String| !f.is_empty());
            let mut result = match code {
                _ if failed.is_some() && !*stop.lock().unwrap() => Err(failed.unwrap()),
                Ok(st) if st.success() && !*stop.lock().unwrap() => Ok(()),
                _ if *stop.lock().unwrap() => Err("Stopped.".to_string()),
                _ => {
                    let s = s.lock().unwrap();
                    let last = s.lines.iter().rev().find(|l| l.to_lowercase().contains("error"));
                    Err(last.or(s.lines.back()).cloned().unwrap_or("ffmpeg failed.".into()))
                }
            };
            if let (Some(p), Some(t)) = (&part, &target) {
                if let (Ok(()), Some(f)) = (&result, after) {
                    result = f(p);
                }
                if result.is_ok() {
                    result = std::fs::rename(p, t).map_err(|e| format!("Could not save the file: {e}"));
                }
                if result.is_err() {
                    let _ = std::fs::remove_file(p);
                }
            }
            if let Some(dir) = work {
                let _ = std::fs::remove_dir_all(dir);
            }
            s.lock().unwrap().finished = Some(result);
        });
        Ok(Self { status, child, front: first, stopped, cleanup: Some(cleanup), output })
    }

    pub fn running(&self) -> bool {
        self.status.lock().unwrap().finished.is_none()
    }

    pub fn stop(&self) {
        *self.stopped.lock().unwrap() = true;
        let _ = self.child.lock().unwrap().kill();
        if let Some(f) = &self.front {
            let _ = f.lock().unwrap().kill();
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.running() {
            self.stop();
            // The app may be quitting: wait until the half-written file is gone.
            if let Some(t) = self.cleanup.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(r: &Run) -> Result<(), String> {
        let t = Instant::now();
        while r.running() {
            assert!(t.elapsed().as_secs() < 20);
            std::thread::sleep(Duration::from_millis(20));
        }
        r.status.lock().unwrap().finished.clone().unwrap()
    }

    fn args(s: &str) -> Vec<String> {
        crate::export::tokenize(s)
    }

    #[test]
    fn success_failure_and_stop() {
        let dir = std::env::temp_dir().join(format!("trimmify-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("x.mp4");
        let ok = "-f lavfi -i testsrc2=s=320x180:r=30:d=2 -pix_fmt yuv420p";
        let r = Run::spawn(args(ok), Some(out.clone()), 2.).unwrap();
        assert_eq!(wait(&r), Ok(()));
        assert!(out.exists() && r.status.lock().unwrap().percent > 90.);

        // A failed export keeps the old file and leaves no partial file behind.
        let before = std::fs::read(&out).unwrap();
        let r = Run::spawn(args("-i does-not-exist.mp4"), Some(out.clone()), 2.).unwrap();
        assert!(wait(&r).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), before);

        let slow = "-re -f lavfi -i testsrc2=s=320x180:r=30:d=60 -pix_fmt yuv420p";
        let r = Run::spawn(args(slow), Some(dir.join("y.mp4")), 60.).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        r.stop();
        assert_eq!(wait(&r), Err("Stopped.".into()));

        // Dropped mid-export (window closed): the partial file is gone before drop returns.
        let r = Run::spawn(args(slow), Some(dir.join("z.mp4")), 60.).unwrap();
        // ffmpeg makes the file once it has started, later when the computer is busy.
        let begun = Instant::now();
        while std::fs::read_dir(&dir).unwrap().count() < 2 && begun.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        drop(r);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).ok();
    }
}

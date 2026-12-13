//! Fetches ffmpeg and ffprobe for this app alone: one pinned package, checked by its SHA-256,
//! unpacked into our own folder. Uses the curl, tar and certutil that come with Windows.
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};

pub const TOOLS: [&str; 2] = ["ffmpeg", "ffprobe"];

#[derive(Clone)]
pub struct Package {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// The build this app is tested with, as published by the packager of the winget one.
pub fn package() -> Package {
    // A local copy, to try the download without the internet. Not in release builds.
    #[cfg(debug_assertions)]
    if let (Ok(url), Ok(sha256), Ok(Ok(size))) = (
        std::env::var("TRIMMIFY_PACKAGE_URL"),
        std::env::var("TRIMMIFY_PACKAGE_SHA256"),
        std::env::var("TRIMMIFY_PACKAGE_SIZE").map(|s| s.parse()),
    ) {
        return Package { url, sha256, size };
    }
    Package {
        url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build-shared.zip".into(),
        sha256: "d010a19b78d5eae62dca8d4c7f195acd56dae8ed6fb85f72821edd9437da2898".into(),
        size: 104_990_867,
    }
}

/// Where the tools are put.
pub fn folder() -> Option<PathBuf> {
    let base = match std::env::var_os("TRIMMIFY_CONFIG") {
        Some(d) => PathBuf::from(d),
        None => {
            let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
            // Tools downloaded before the new name stay where they are.
            let (new, old) = (local.join("trimmify"), local.join("fftrim-gpui"));
            if !new.exists() && old.join("ffmpeg").exists() { old } else { new }
        }
    };
    Some(base.join("ffmpeg"))
}

/// A download under way. Dropping it stops it and removes what it left.
pub struct Setup {
    pub got: Arc<AtomicU64>,
    pub size: u64,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl Setup {
    pub fn start(package: Package, to: PathBuf) -> Self {
        Self::spawn(package.size, move |g, s| {
            let work = to.with_extension("download");
            let r = install(&package, &work, &to, g, s);
            let _ = std::fs::remove_dir_all(&work);
            r
        })
    }

    /// Single files, one after the other, each checked by its SHA-256 and put at its path.
    pub fn start_files(files: Vec<(Package, PathBuf)>) -> Self {
        let size = files.iter().map(|f| f.0.size).sum();
        Self::spawn(size, move |g, s| {
            let mut before = 0;
            for (p, to) in &files {
                fetch(p, to, before, g, s)?;
                before += p.size;
            }
            Ok(())
        })
    }

    fn spawn(size: u64, job: impl FnOnce(&AtomicU64, &AtomicBool) -> Result<(), String> + Send + 'static) -> Self {
        let (got, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (g, s) = (got.clone(), stop.clone());
        let thread = std::thread::spawn(move || job(&g, &s));
        Self { got, size, stop, thread: Some(thread) }
    }

    /// Everything is here, it is being checked and unpacked.
    pub fn unpacking(&self) -> bool {
        self.got.load(Relaxed) >= self.size
    }

    pub fn finished(&mut self) -> Option<Result<(), String>> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(self.thread.take()?.join().unwrap_or_else(|_| Err("The download failed.".into())))
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub(crate) fn quiet(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub(crate) fn windows_tool(name: &str) -> Command {
    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()));
    quiet(&root.join("System32").join(name))
}

/// Run to the end, or kill it when asked to stop. Its output is short.
pub(crate) fn run(mut c: Command, what: &str, stop: &AtomicBool, mut each: impl FnMut()) -> Result<String, String> {
    let mut child = c.spawn().map_err(|e| format!("{what}: {e}"))?;
    loop {
        if stop.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Stopped.".into());
        }
        each();
        if child.try_wait().map_err(|e| format!("{what}: {e}"))?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let out = child.wait_with_output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).to_string());
    }
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    let last = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
    Err(format!("{what}. {}", last.trim()).trim().to_string())
}

/// The file's SHA-256, as certutil gives it.
fn same_hash(file: &Path, sha256: &str, stop: &AtomicBool) -> Result<bool, String> {
    let mut c = windows_tool("certutil.exe");
    c.arg("-hashfile").arg(file).arg("SHA256");
    let out = run(c, "The download could not be checked", stop, || ())?;
    Ok(out.lines().any(|l| l.replace(' ', "").trim().eq_ignore_ascii_case(sha256)))
}

/// One file to `to`; `before` bytes of the whole were fetched earlier. Nothing is left on failure.
pub(crate) fn fetch(p: &Package, to: &Path, before: u64, got: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    if std::fs::metadata(to).is_ok_and(|m| m.len() == p.size) {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let part = to.with_extension("download");
    let r = (|| {
        let mut c = windows_tool("curl.exe");
        c.args(["-sSfL", "--retry", "3", "--connect-timeout", "20", "-o"]).arg(&part).arg(&p.url);
        let seen = || before + std::fs::metadata(&part).map_or(0, |m| m.len()).min(p.size.saturating_sub(1));
        run(c, "The download failed", stop, || got.store(seen(), Relaxed))?;
        if !same_hash(&part, &p.sha256, stop)? {
            return Err("The download is damaged or not the expected file. Nothing was kept.".to_string());
        }
        std::fs::rename(&part, to).map_err(|e| format!("Could not write {}: {e}", to.display()))?;
        got.store(before + p.size, Relaxed);
        Ok(())
    })();
    let _ = std::fs::remove_file(&part);
    r
}

fn install(p: &Package, work: &Path, to: &Path, got: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(work);
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| format!("Could not create {}: {e}", unpacked.display()))?;

    let zip = work.join("ffmpeg.zip");
    let mut c = windows_tool("curl.exe");
    c.args(["-sSfL", "--retry", "3", "--connect-timeout", "20", "-o"]).arg(&zip).arg(&p.url);
    // The whole size is kept back until curl is done: it means "unpacking".
    let seen = || std::fs::metadata(&zip).map_or(0, |m| m.len()).min(p.size.saturating_sub(1));
    run(c, "The download failed", stop, || got.store(seen(), Relaxed))?;
    got.store(p.size, Relaxed);

    if !same_hash(&zip, &p.sha256, stop)? {
        return Err("The download is damaged or not the expected file. Nothing was installed.".into());
    }

    let mut c = windows_tool("tar.exe");
    c.arg("-xf").arg(&zip).arg("-C").arg(&unpacked);
    run(c, "The download could not be unpacked", stop, || ())?;

    let bin = find(&unpacked, 3).ok_or("The download does not contain ffmpeg and ffprobe.")?;
    for tool in TOOLS {
        if !works(&bin.join(format!("{tool}.exe"))) {
            return Err(format!("The downloaded {tool} does not run on this computer."));
        }
    }
    let _ = std::fs::remove_dir_all(to);
    std::fs::rename(&bin, to).map_err(|e| format!("Could not write {}: {e}", to.display()))
}

/// The folder that holds both tools.
fn find(dir: &Path, depth: usize) -> Option<PathBuf> {
    if TOOLS.iter().all(|t| dir.join(format!("{t}.exe")).is_file()) {
        return Some(dir.into());
    }
    let inside = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
    if depth == 0 { None } else { inside.into_iter().find_map(|d| find(&d, depth - 1)) }
}

fn works(exe: &Path) -> bool {
    quiet(exe).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(mut s: Setup) -> Result<(), String> {
        loop {
            if let Some(r) = s.finished() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Uses a small stand-in for both tools: any program that returns 0 for `-version`.
    #[test]
    fn installs_both_or_nothing() {
        let root = std::env::temp_dir().join(format!("trimmify setup {}", std::process::id()));
        let bin = root.join("made").join("ffmpeg-9.1").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = |t: &str| PathBuf::from("C:\\Windows\\System32").join(t);
        for t in TOOLS {
            std::fs::copy(real("doskey.exe"), bin.join(format!("{t}.exe"))).unwrap();
        }
        let zip = root.join("made.zip");
        let pack = |what: &str| {
            let ok = windows_tool("tar.exe").args(["-a", "-cf"]).arg(&zip).arg("-C").arg(root.join("made")).arg(what).status();
            assert!(ok.unwrap().success());
        };
        let hash = || {
            let out = windows_tool("certutil.exe").arg("-hashfile").arg(&zip).arg("SHA256").output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            text.lines().map(|l| l.replace(' ', "")).find(|l| l.trim().len() == 64).unwrap().trim().to_string()
        };
        let url = format!("file:///{}", zip.display().to_string().replace('\\', "/").replace(' ', "%20"));
        let to = root.join("home").join("ffmpeg");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        let size = |z: &Path| std::fs::metadata(z).unwrap().len();

        pack("ffmpeg-9.1");
        let bad = Package { url: url.clone(), sha256: "0".repeat(64), size: size(&zip) };
        assert!(wait(Setup::start(bad, to.clone())).unwrap_err().contains("damaged"));
        assert!(!to.exists() && !to.with_extension("download").exists());

        let good = Package { url: url.clone(), sha256: hash(), size: size(&zip) };
        wait(Setup::start(good, to.clone())).unwrap();
        assert!(TOOLS.iter().all(|t| to.join(format!("{t}.exe")).is_file()));
        assert!(!to.with_extension("download").exists());

        // Without ffprobe nothing replaces what is there.
        std::fs::remove_file(bin.join("ffprobe.exe")).unwrap();
        std::fs::remove_file(&zip).unwrap();
        pack("ffmpeg-9.1");
        let half = Package { url: url.clone(), sha256: hash(), size: size(&zip) };
        assert!(wait(Setup::start(half, to.clone())).unwrap_err().contains("ffprobe"));
        assert!(to.join("ffprobe.exe").is_file());

        let gone = Package { url: format!("{url}.missing"), sha256: "0".repeat(64), size: 5 };
        assert!(wait(Setup::start(gone, to.clone())).unwrap_err().starts_with("The download failed"));

        // Single files: checked, put in place, a bad one leaves nothing behind.
        let one = root.join("models").join("a.bin");
        let good = Package { url: url.clone(), sha256: hash(), size: size(&zip) };
        let bad = Package { url: url.clone(), sha256: "0".repeat(64), size: size(&zip) };
        let two = root.join("models").join("b.bin");
        assert!(wait(Setup::start_files(vec![(good, one.clone()), (bad, two.clone())])).unwrap_err().contains("damaged"));
        assert!(one.is_file() && !two.exists() && !two.with_extension("download").exists());
        std::fs::remove_dir_all(&root).ok();
    }
}

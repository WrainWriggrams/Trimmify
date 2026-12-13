//! Keeps the app up to date from its GitHub releases. Some seconds after the start the newest
//! release is looked up; when it is newer, the app asks whether to update. On yes its zip is
//! fetched, checked by the SHA-256 GitHub gives for it, tried, and put in place of the running exe
//! (Windows lets a running exe be renamed). The new version opens from the next start; the title
//! bar offers to restart now.
//!
//! A release must be tagged `vX.Y.Z` and carry `Trimmify.zip`, with `Trimmify.exe` in it, and
//! that exe must answer `--version`: it is how a download is tried before it replaces anything.
use crate::setup::{self, Package};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64},
    time::{Duration, Instant},
};

#[cfg_attr(debug_assertions, allow(dead_code))]
const LATEST: &str = "https://api.github.com/repos/WrainWriggrams/Trimmify/releases/latest";
const ASSET: &str = "Trimmify.zip";
const EXE: &str = "Trimmify.exe";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct Release {
    pub version: String,
    pub package: Package,
}

/// Where the newest release is asked for. Development builds never replace themselves,
/// unless pointed at a local stand-in.
fn latest_url() -> Option<String> {
    #[cfg(debug_assertions)]
    return std::env::var("TRIMMIFY_UPDATE_URL").ok();
    #[cfg(not(debug_assertions))]
    Some(LATEST.into())
}

/// "1.2.3" or "v1.2.3" as numbers; anything else (a "-beta" too) is not a version.
fn numbers(v: &str) -> Option<[u64; 3]> {
    let mut parts = v.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let n = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(n)
}

pub fn newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// The release in GitHub's answer, if it carries our zip and its SHA-256.
pub fn parse(json: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let [a, b, c] = numbers(v["tag_name"].as_str()?)?;
    let asset = v["assets"].as_array()?.iter().find(|a| a["name"] == ASSET)?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    Some(Release {
        version: format!("{a}.{b}.{c}"),
        package: Package {
            url: asset["browser_download_url"].as_str()?.into(),
            sha256: sha256.into(),
            size: asset["size"].as_u64()?,
        },
    })
}

fn work() -> Result<PathBuf, String> {
    let work = setup::folder().ok_or("No folder for the update.")?.with_file_name("update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("Could not create {}: {e}", work.display()))?;
    Ok(work)
}

/// The newer release, if there is one; `None` when this one is the newest or updates are not
/// looked for. Nothing is downloaded but GitHub's short answer.
pub fn check(stop: &AtomicBool) -> Result<Option<Release>, String> {
    if let Ok(exe) = std::env::current_exe() {
        // What the last update left: the exe it replaced, which ran until then.
        let _ = std::fs::remove_file(exe.with_extension("exe.old"));
    }
    let Some(url) = latest_url() else { return Ok(None) };
    let work = work()?;
    let r = (|| {
        let answer = work.join("latest.json");
        let mut c = setup::windows_tool("curl.exe");
        c.args(["-sSfL", "--max-time", "30", "-A", "Trimmify", "-H", "Accept: application/vnd.github+json", "-o"])
            .arg(&answer)
            .arg(&url);
        setup::run(c, "Could not look for updates", stop, || ())?;
        let json = std::fs::read_to_string(&answer).map_err(|e| e.to_string())?;
        let release = parse(&json).ok_or("The newest release has no Trimmify.zip.")?;
        Ok(newer(&release.version, VERSION).then_some(release))
    })();
    let _ = std::fs::remove_dir_all(&work);
    r
}

/// Downloads the release the owner said yes to and puts it in place of the running exe.
/// Gives the exe that now holds it.
pub fn apply(release: &Release, stop: &AtomicBool) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let work = work()?;
    let r = install(release, &exe, &work, |new| reports(new, &release.version), stop);
    let _ = std::fs::remove_dir_all(&work);
    r.map(|_| exe)
}

/// Puts the release in place of `exe`. `works` tries the new exe before anything is replaced;
/// when something fails, `exe` is left as it was.
fn install(r: &Release, exe: &Path, work: &Path, works: impl Fn(&Path) -> bool, stop: &AtomicBool) -> Result<(), String> {
    let zip = work.join(ASSET);
    setup::fetch(&r.package, &zip, 0, &AtomicU64::new(0), stop)?;
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| format!("Could not create {}: {e}", unpacked.display()))?;
    let mut c = setup::windows_tool("tar.exe");
    c.arg("-xf").arg(&zip).arg("-C").arg(&unpacked);
    setup::run(c, "The update could not be unpacked", stop, || ())?;
    let from = find(&unpacked, 2).ok_or("The update does not contain Trimmify.exe.")?;
    let new = from.join(EXE);
    if !works(&new) {
        return Err(format!("The downloaded Trimmify {} does not run on this computer.", r.version));
    }

    let home = exe.parent().ok_or("The app has no folder.")?;
    let (next, old) = (exe.with_extension("exe.new"), exe.with_extension("exe.old"));
    let write = |e: std::io::Error| format!("Could not update {}: {e}", home.display());
    std::fs::copy(&new, &next).map_err(write)?;
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&next);
        return Err(write(e));
    }
    if let Err(e) = std::fs::rename(&next, exe) {
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&next);
        return Err(write(e));
    }
    // The read-me and licences beside it.
    for f in std::fs::read_dir(&from).into_iter().flatten().flatten() {
        if f.path().is_file() && f.file_name() != EXE {
            let _ = std::fs::copy(f.path(), home.join(f.file_name()));
        }
    }
    Ok(())
}

/// The folder that holds Trimmify.exe.
fn find(dir: &Path, depth: usize) -> Option<PathBuf> {
    if dir.join(EXE).is_file() {
        return Some(dir.into());
    }
    let inside = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
    if depth == 0 { None } else { inside.into_iter().find_map(|d| find(&d, depth - 1)) }
}

/// The exe runs here and says it is `version`. One that opens a window instead is stopped.
fn reports(exe: &Path, version: &str) -> bool {
    let Ok(mut child) = setup::quiet(exe).arg("--version").stderr(Stdio::null()).spawn() else { return false };
    let start = Instant::now();
    while child.try_wait().is_ok_and(|s| s.is_none()) {
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == version)
}

/// Opens the new version; the caller quits.
pub fn restart(exe: &Path) -> std::io::Result<()> {
    Command::new(exe).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("0.3.0", "0.2.0"));
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.1.9", "0.2.0"));
        assert!(!newer("0.3.0-beta", "0.2.0"));
        assert!(!newer("0.3", "0.2.0"));
    }

    #[test]
    fn reads_githubs_answer() {
        let json = r#"{"tag_name":"v0.3.0","assets":[
            {"name":"notes.txt","size":1,"browser_download_url":"x","digest":"sha256:00"},
            {"name":"Trimmify.zip","size":8420489,"digest":"sha256:39384f90",
             "browser_download_url":"https://github.com/WrainWriggrams/Trimmify/releases/download/v0.3.0/Trimmify.zip"}]}"#;
        let r = parse(json).unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!((r.package.size, r.package.sha256.as_str()), (8420489, "39384f90"));
        assert!(r.package.url.ends_with("v0.3.0/Trimmify.zip"));
        // Without the zip's SHA-256 nothing is trusted.
        assert!(parse(&json.replace(r#""digest":"sha256:39384f90","#, "")).is_none());
        assert!(parse(&json.replace("v0.3.0", "nightly")).is_none());
    }

    /// Asks GitHub itself: the live answer must still carry the zip and its SHA-256.
    #[test]
    #[ignore]
    fn real_github() {
        let out = setup::windows_tool("curl.exe").args(["-sSfL", "-A", "Trimmify", LATEST]).output().unwrap();
        let r = parse(&String::from_utf8_lossy(&out.stdout)).expect("no Trimmify.zip with a digest");
        assert!(numbers(&r.version).is_some() && r.package.sha256.len() == 64 && r.package.size > 1_000_000);
    }

    /// Stand-ins: the running exe is one Windows program, the update another.
    #[test]
    fn replaces_the_exe_or_nothing() {
        let root = std::env::temp_dir().join(format!("trimmify update {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sys = |t: &str| PathBuf::from("C:\\Windows\\System32").join(t);
        let made = root.join("made").join("Trimmify");
        std::fs::create_dir_all(&made).unwrap();
        std::fs::copy(sys("where.exe"), made.join(EXE)).unwrap();
        std::fs::write(made.join("OKU.txt"), "new").unwrap();
        let zip = root.join("made.zip");
        let ok = setup::windows_tool("tar.exe").args(["-a", "-cf"]).arg(&zip).arg("-C").arg(root.join("made")).arg("Trimmify").status();
        assert!(ok.unwrap().success());
        let out = setup::windows_tool("certutil.exe").arg("-hashfile").arg(&zip).arg("SHA256").output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let hash = text.lines().map(|l| l.replace(' ', "")).find(|l| l.trim().len() == 64).unwrap().trim().to_string();
        let release = |sha256: &str| Release {
            version: "9.9.9".into(),
            package: Package {
                url: format!("file:///{}", zip.display().to_string().replace('\\', "/").replace(' ', "%20")),
                sha256: sha256.into(),
                size: std::fs::metadata(&zip).unwrap().len(),
            },
        };
        let app = root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let exe = app.join(EXE);
        std::fs::copy(sys("doskey.exe"), &exe).unwrap();
        let read = |p: &Path| std::fs::read(p).unwrap();
        let fresh = |name: &str| {
            let w = root.join(name);
            std::fs::create_dir_all(&w).unwrap();
            w
        };
        let stop = AtomicBool::new(false);

        let e = install(&release(&"0".repeat(64)), &exe, &fresh("w1"), |_| true, &stop).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        let e = install(&release(&hash), &exe, &fresh("w2"), |_| false, &stop).unwrap_err();
        assert!(e.contains("does not run"), "{e}");
        assert_eq!(read(&exe), read(&sys("doskey.exe")));
        assert!(!app.join("OKU.txt").exists());

        install(&release(&hash), &exe, &fresh("w3"), |p| p.ends_with(EXE), &stop).unwrap();
        assert_eq!(read(&exe), read(&sys("where.exe")));
        assert_eq!(read(&exe.with_extension("exe.old")), read(&sys("doskey.exe")));
        assert!(!exe.with_extension("exe.new").exists());
        assert_eq!(std::fs::read_to_string(app.join("OKU.txt")).unwrap(), "new");

        // A real exe that does not know `--version` is not taken for the update.
        assert!(!reports(&sys("where.exe"), "9.9.9"));
        std::fs::remove_dir_all(&root).ok();
    }
}

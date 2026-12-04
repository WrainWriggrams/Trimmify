//! Finds where to cut by listening and looking: silent stretches and scene changes, with ffmpeg.
use crate::ffmpeg;
use std::path::Path;

/// Quieter than this for this long counts as silence.
const QUIET_DB: i32 = -35;
const QUIET_SECONDS: f64 = 0.6;
/// A little sound is kept on each side, so words are not clipped.
const PAD: f64 = 0.15;
/// How different two frames must be (0 to 1) to count as a new scene.
const SCENE: f64 = 0.35;

fn run(args: &[&str]) -> Result<String, String> {
    let out = ffmpeg::command("ffmpeg").args(args).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(text.lines().last().unwrap_or("ffmpeg failed").to_string());
    }
    Ok(text)
}

fn number_after(line: &str, key: &str) -> Option<f64> {
    let rest = &line[line.find(key)? + key.len()..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// Silent stretches of the first sound stream, already narrowed by `PAD`.
pub fn silences(path: &Path, duration: f64) -> Result<Vec<(f64, f64)>, String> {
    let filter = format!("silencedetect=noise={QUIET_DB}dB:d={QUIET_SECONDS}");
    let file = path.to_string_lossy();
    let log = run(&["-hide_banner", "-nostats", "-i", &file, "-map", "0:a:0", "-af", &filter, "-f", "null", "-"])?;
    Ok(parse_silences(&log, duration))
}

pub fn parse_silences(log: &str, duration: f64) -> Vec<(f64, f64)> {
    let mut out = vec![];
    let mut start = None;
    for line in log.lines() {
        if let Some(s) = number_after(line, "silence_start: ") {
            start = Some(s.max(0.));
        } else if let (Some(e), Some(s)) = (number_after(line, "silence_end: "), start.take()) {
            out.push((s, e.min(duration)));
        }
    }
    // Still silent at the end.
    if let Some(s) = start {
        out.push((s, duration));
    }
    out.into_iter()
        .map(|(a, b)| (if a <= 0.01 { 0. } else { a + PAD }, if b >= duration - 0.01 { duration } else { b - PAD }))
        .filter(|(a, b)| b - a >= 0.2)
        .collect()
}

/// Times where the picture changes to another scene.
pub fn scenes(path: &Path) -> Result<Vec<f64>, String> {
    // Small frames are enough to see a change, and much faster.
    let filter = format!("scale=320:-2,select='gt(scene\\,{SCENE})',showinfo");
    let file = path.to_string_lossy();
    let log = run(&["-hide_banner", "-nostats", "-i", &file, "-map", "0:v:0", "-an", "-vf", &filter, "-f", "null", "-"])?;
    Ok(parse_scenes(&log))
}

pub fn parse_scenes(log: &str) -> Vec<f64> {
    log.lines()
        .filter(|l| l.contains("Parsed_showinfo"))
        .filter_map(|l| number_after(l, "pts_time:"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_silences() {
        let log = "[silencedetect @ 0x1] silence_start: 0\n\
                   [silencedetect @ 0x1] silence_end: 1.5 | silence_duration: 1.5\n\
                   [silencedetect @ 0x1] silence_start: 4.2\n\
                   [silencedetect @ 0x1] silence_end: 4.5 | silence_duration: 0.3\n\
                   [silencedetect @ 0x1] silence_start: 8\n";
        assert_eq!(parse_silences(log, 10.), [(0., 1.35), (8.15, 10.)]);
    }

    #[test]
    fn reads_scenes() {
        let log = "[Parsed_showinfo_2 @ 0x1] n:   0 pts:  12345 pts_time:2.4 duration:1\n\
                   [Parsed_showinfo_2 @ 0x1] n:   1 pts:  22345 pts_time:7.25 duration:1\n";
        assert_eq!(parse_scenes(log), [2.4, 7.25]);
    }

    #[test]
    fn finds_them_in_a_real_file() {
        let dir = std::env::temp_dir().join(format!("trimmify-auto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.mp4");
        // Red with a tone for 2 s, then blue and silent for 2 s, then green with a tone.
        let made = ffmpeg::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=320x180:d=2,format=yuv420p", "-f", "lavfi", "-i", "color=blue:s=320x180:d=2,format=yuv420p"])
            .args(["-f", "lavfi", "-i", "color=green:s=320x180:d=2,format=yuv420p", "-f", "lavfi", "-i", "sine=440:d=2", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=mono:d=2"])
            .args(["-f", "lavfi", "-i", "sine=440:d=2", "-filter_complex", "[0][1][2]concat=n=3:v=1:a=0[v];[3][4][5]concat=n=3:v=0:a=1[a]"])
            .args(["-map", "[v]", "-map", "[a]", "-c:v", "libx264", "-c:a", "aac"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(made.success());
        let quiet = silences(&file, 6.).unwrap();
        assert_eq!(quiet.len(), 1, "{quiet:?}");
        assert!((quiet[0].0 - 2.15).abs() < 0.1 && (quiet[0].1 - 3.85).abs() < 0.1, "{quiet:?}");
        let cuts = scenes(&file).unwrap();
        assert_eq!(cuts.len(), 2, "{cuts:?}");
        assert!((cuts[0] - 2.).abs() < 0.1 && (cuts[1] - 4.).abs() < 0.1, "{cuts:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

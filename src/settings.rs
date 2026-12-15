use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub encoder: String,
    pub quality: crate::presets::Quality,
    pub size_mb: f64,
    /// Used when `quality` is `Custom`.
    pub custom: crate::presets::Custom,
    pub speed: f64,
    pub fps: Option<u32>,
    pub resolution: Option<(u32, u32)>,
    /// Shape of the result; the picture stays whole over its blurred copy.
    pub backdrop: Option<(u32, u32)>,
    pub no_audio: bool,
    pub blur: crate::motion::Blur,
    pub upscale: crate::upscale::Upscale,
    /// `None`: never chosen, see `Naming::of`.
    pub naming: Option<crate::naming::Naming>,
    /// The typed one.
    pub output_name: String,
    pub output_ext: String,
    /// Ids from `presets::VIDEO` and `presets::AUDIO`.
    pub video_fx: Vec<String>,
    pub audio_fx: Vec<String>,
    /// Where the fades in and out lie, picture and sound (`presets::Fade`).
    pub video_fades: [crate::presets::Fade; 2],
    pub audio_fades: [crate::presets::Fade; 2],
    pub extra_args: String,
    pub extra_video: String,
    pub extra_audio: String,
    pub webp_quality: u32,
    pub webp_level: u32,
    /// mp4 only: the compressbase.com patch, see `tiktok`.
    pub tiktok_patch: bool,
}

/// The NVIDIA driver brings this file; without it the nvenc encoders cannot run.
fn has_nvidia() -> bool {
    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()));
    root.join("System32").join("nvcuda.dll").is_file()
}

impl Default for Options {
    fn default() -> Self {
        Self {
            encoder: if has_nvidia() { "h264_nvenc" } else { "libx264" }.into(),
            quality: Default::default(),
            size_mb: 10.,
            custom: Default::default(),
            speed: 1.,
            fps: None,
            resolution: None,
            backdrop: None,
            no_audio: false,
            blur: Default::default(),
            upscale: Default::default(),
            naming: None,
            output_name: "output".into(),
            output_ext: "mp4".into(),
            video_fx: vec![],
            audio_fx: vec![],
            video_fades: Default::default(),
            audio_fades: Default::default(),
            extra_args: String::new(),
            extra_video: String::new(),
            extra_audio: String::new(),
            webp_quality: 50,
            webp_level: 4,
            tiktok_patch: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub options: Options,
    pub save_dir: Option<PathBuf>,
    pub remember_save_dir: bool,
    /// Put the exported file on the clipboard.
    pub copy_after: bool,
    pub export_count: u32,
    /// Newest first.
    pub recent_folders: Vec<PathBuf>,
    pub volume: f32,
    /// Older versions only knew light or dark; `palette` wins once picked.
    pub light: bool,
    pub palette: Option<crate::theme::Palette>,
    /// "Make it for" is unfolded in the Quick tab.
    pub targets_open: bool,
    /// The Sound tab's "Tracks" and "Effects" groups are unfolded.
    pub sound_open: [bool; 2],
    /// "Quality" is unfolded in the Video tab.
    pub quality_open: bool,
    /// "ffmpeg arguments" is unfolded in the Video tab.
    pub args_open: bool,
    /// Index into `captions::MODELS` and `captions::LANGUAGES`.
    pub caption_model: usize,
    pub caption_language: usize,
    /// Colour of the spoken word in captions (`text::COLORS`); `None`: plain.
    pub caption_mark: Option<usize>,
    /// x, y, width, height
    pub window: Option<[f32; 4]>,
    /// Cards the owner saved under "Make it for".
    pub mine: Vec<crate::targets::Saved>,
    /// What the last finished export used.
    pub last_export: Option<crate::targets::Saved>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            options: Options::default(),
            save_dir: None,
            remember_save_dir: false,
            copy_after: true,
            export_count: 0,
            recent_folders: vec![],
            volume: 1.,
            light: false,
            palette: None,
            targets_open: true,
            sound_open: [true, true],
            quality_open: true,
            args_open: false,
            caption_model: 2,
            caption_language: 0,
            caption_mark: None,
            window: None,
            mine: vec![],
            last_export: None,
        }
    }
}

fn file() -> Option<PathBuf> {
    // TRIMMIFY_CONFIG keeps test runs away from the real settings.
    if let Some(dir) = std::env::var_os("TRIMMIFY_CONFIG") {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("trimmify").join("settings.json"))
}

/// Settings of the app from before its new name, read until it saves its own.
fn old_file() -> Option<PathBuf> {
    if std::env::var_os("TRIMMIFY_CONFIG").is_some() {
        return None;
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("fftrim-gpui").join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Self = file()
            .and_then(|f| std::fs::read(f).ok())
            .or_else(|| std::fs::read(old_file()?).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Versions before this check always started with h264_nvenc.
        if s.options.encoder.ends_with("_nvenc") && !has_nvidia() {
            s.options.encoder = "libx264".into();
        }
        s
    }

    pub fn palette(&self) -> crate::theme::Palette {
        use crate::theme::Palette;
        self.palette.unwrap_or(if self.light { Palette::Paper } else { Palette::Amber })
    }

    pub fn save(&self) {
        let Some(f) = file() else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let tmp = f.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, f);
            }
        }
    }

    pub fn push_recent(&mut self, video: &Path) {
        let Some(dir) = video.parent().filter(|d| !d.as_os_str().is_empty()) else { return };
        self.recent_folders.retain(|p| p != dir);
        self.recent_folders.insert(0, dir.to_path_buf());
        self.recent_folders.truncate(3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    #[test]
    fn palette_from_old_settings() {
        let old: Settings = serde_json::from_str(r#"{"light":true}"#).unwrap();
        assert_eq!((old.palette(), old.targets_open), (Palette::Paper, true));
        assert_eq!((old.sound_open, old.args_open), ([true, true], false));
        let dark: Settings = serde_json::from_str(r#"{"light":false}"#).unwrap();
        assert_eq!(dark.palette(), Palette::Amber);
        let picked: Settings = serde_json::from_str(r#"{"light":true,"palette":"BlackIce"}"#).unwrap();
        assert_eq!(picked.palette(), Palette::BlackIce);
    }

    #[test]
    fn folds_survive_a_restart() {
        let mut s = Settings::default();
        (s.targets_open, s.sound_open, s.args_open) = (false, [false, true], true);
        let back: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!((back.targets_open, back.sound_open, back.args_open), (false, [false, true], true));
    }
}

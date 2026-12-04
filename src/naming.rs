//! How exported files are called. Nothing that exists is ever written over.
use crate::{compose, crop::CropPx, export, ffmpeg::MediaInfo, settings::Options};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Naming {
    Edited,
    Same,
    Number,
    Moment,
    Cut,
    Details,
    Date,
    Own,
}

pub const NAMINGS: [Naming; 8] = [
    Naming::Edited,
    Naming::Same,
    Naming::Number,
    Naming::Moment,
    Naming::Cut,
    Naming::Details,
    Naming::Date,
    Naming::Own,
];

impl Naming {
    /// The choice of these options. Before there was one, a name was typed.
    pub fn of(o: &Options) -> Self {
        let typed = !matches!(o.output_name.trim(), "" | "output");
        o.naming.unwrap_or(if typed { Naming::Own } else { Naming::Edited })
    }

    pub fn label(self) -> &'static str {
        match self {
            Naming::Edited => "Edited copy",
            Naming::Same => "Same name",
            Naming::Number => "Numbered",
            Naming::Moment => "Date and time",
            Naming::Cut => "Cut times",
            Naming::Details => "Size and fps",
            Naming::Date => "Only date and time",
            Naming::Own => "My own name…",
        }
    }

    fn pattern(self, o: &Options) -> String {
        let own = o.output_name.trim();
        match self {
            Naming::Edited => "{name}_edited",
            Naming::Same => "{name}",
            Naming::Number => "{name}_{number}",
            Naming::Moment => "{name}_{date}_{time}",
            Naming::Cut => "{name}_{start}-{end}",
            Naming::Details => "{name}_{resolution}_{fps}fps",
            Naming::Date => "{date}_{time}",
            Naming::Own if own.is_empty() => "output",
            Naming::Own => own,
        }
        .into()
    }
}

/// Local year, month, day, hour, minute.
pub type Moment = [u16; 5];

pub fn now() -> Moment {
    #[cfg(windows)]
    {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute]
    }
    #[cfg(not(windows))]
    Default::default()
}

/// What the name is made of.
pub struct Clip<'a> {
    pub input: &'a Path,
    pub info: &'a MediaInfo,
    pub crop: Option<CropPx>,
    pub kept: &'a [(f64, f64)],
    pub count: u32,
    pub now: Moment,
}

/// `0m05s`
fn at(t: f64) -> String {
    let s = t.max(0.).round() as u64;
    match s / 3600 {
        0 => format!("{}m{:02}s", s / 60, s % 60),
        h => format!("{h}h{:02}m{:02}s", s / 60 % 60, s % 60),
    }
}

impl Clip<'_> {
    /// Name without the number and the extension. Characters Windows refuses are replaced.
    pub fn stem(&self, o: &Options, naming: Naming) -> String {
        let fps = o.fps.map(|f| f as f64).unwrap_or(self.info.fps).round();
        let (w, h) = compose::shape(o, (self.info.width, self.info.height), self.crop).canvas;
        let name = self.input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let [year, month, day, hour, minute] = self.now;
        let start = self.kept.first().map_or(0., |k| k.0);
        let end = self.kept.last().map_or(self.info.duration, |k| k.1);
        let full = naming
            .pattern(o)
            .replace("{encoder}", export::effective_encoder(o))
            .replace("{fps}", &export::num(fps))
            .replace("{resolution}", &format!("{w}x{h}"))
            .replace("{exportCount}", &self.count.to_string())
            .replace("{date}", &format!("{year:04}-{month:02}-{day:02}"))
            .replace("{time}", &format!("{hour:02}-{minute:02}"))
            .replace("{start}", &at(start))
            .replace("{end}", &at(end))
            // Last: the video's own name may hold braces.
            .replace("{name}", &name);
        full.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect()
    }
}

/// The file an export goes to: one that is not there yet.
pub fn path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let file = |stem: &str| dir.join(format!("{}.{ext}", stem.trim_end_matches(['.', ' '])));
    if stem.contains("{number}") {
        return (1..).map(|i| file(&stem.replace("{number}", &format!("{i:03}")))).find(|p| !p.exists()).unwrap();
    }
    export::free_path(file(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let info = MediaInfo { duration: 100., width: 1920, height: 1080, fps: 30., ..Default::default() };
        let clip = Clip {
            input: Path::new("C:/v/a b.mov"),
            info: &info,
            crop: None,
            kept: &[(5.2, 10.), (70., 3725.)],
            count: 7,
            now: [2026, 12, 3, 9, 5],
        };
        let o = Options { output_name: "{name}:{fps}-{exportCount}".into(), ..Default::default() };
        assert_eq!(Naming::of(&o), Naming::Own);
        assert_eq!(Naming::of(&Options::default()), Naming::Edited);
        let stem = |n| clip.stem(&o, n);
        assert_eq!(stem(Naming::Own), "a b_30-7");
        assert_eq!(stem(Naming::Edited), "a b_edited");
        assert_eq!(stem(Naming::Same), "a b");
        assert_eq!(stem(Naming::Moment), "a b_2026-12-03_09-05");
        assert_eq!(stem(Naming::Cut), "a b_0m05s-1h02m05s");
        assert_eq!(stem(Naming::Details), "a b_1920x1080_30fps");
        assert_eq!(stem(Naming::Date), "2026-12-03_09-05");
        let crop = Some(CropPx { x: 0, y: 0, w: 608, h: 1080 });
        assert_eq!(Clip { crop, ..clip }.stem(&o, Naming::Details), "a b_608x1080_30fps");

        let dir = std::env::temp_dir().join(format!("trimmify-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut made = vec![];
        for n in [Naming::Number, Naming::Number, Naming::Edited, Naming::Edited, Naming::Same, Naming::Same] {
            let p = path(&dir, &Clip { input: Path::new("a.mp4"), info: &info, crop: None, kept: &[], count: 0, now: now() }.stem(&o, n), "mp4");
            std::fs::write(&p, "x").unwrap();
            made.push(p.file_name().unwrap().to_string_lossy().to_string());
        }
        assert_eq!(made, ["a_001.mp4", "a_002.mp4", "a_edited.mp4", "a_edited (1).mp4", "a.mp4", "a (1).mp4"]);
        assert_eq!(path(&dir, "end. ", "mp4").file_name().unwrap(), "end.mp4");
        std::fs::remove_dir_all(&dir).ok();
        assert!(now()[0] >= 2026);
    }
}

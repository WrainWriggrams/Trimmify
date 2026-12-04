//! Ready-made choices behind the Quality and filter lists, so nobody has to know ffmpeg flags.
use crate::{compose::Frame, crop::CropPx};

/// What the export aims for. Only `SizeLimit` looks at the size limit.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    Best,
    /// Settings from before the limit became optional say `Fit`.
    #[default]
    #[serde(alias = "Fit")]
    High,
    Medium,
    Low,
    Fast,
    SizeLimit,
    /// The owner's own mix, in `Options::custom`.
    Custom,
}

/// "Custom" quality: each part picked from a list or a slider, never typed.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Custom {
    /// 0 smallest file to 100 best picture.
    pub picture: u32,
    /// Index into `SPEEDS`.
    pub speed: usize,
    /// Sound, kb/s.
    pub sound: u32,
    /// Highest video bit rate, Mb/s; busy scenes stay under it.
    pub most_mbps: Option<u32>,
}

impl Default for Custom {
    fn default() -> Self {
        Self { picture: 75, speed: 2, sound: 192, most_mbps: None }
    }
}

pub const SPEEDS: [&str; 5] = [
    "Fastest, larger file",
    "Fast",
    "Balanced",
    "Slow, smaller file",
    "Slowest, smallest file",
];
pub const SOUNDS: [(u32, &str); 6] = [
    (96, "Small (96 kb/s)"),
    (128, "Good (128 kb/s)"),
    (160, "Very good (160 kb/s)"),
    (192, "High (192 kb/s)"),
    (256, "Very high (256 kb/s)"),
    (320, "Best (320 kb/s)"),
];
pub const MOST_MBPS: [Option<u32>; 6] = [None, Some(8), Some(12), Some(20), Some(40), Some(80)];

pub fn most_label(m: Option<u32>) -> String {
    m.map_or("No limit".into(), |m| format!("{m} Mb/s"))
}

impl Custom {
    pub fn sound_label(&self) -> String {
        SOUNDS.iter().find(|s| s.0 == self.sound).map_or(format!("{} kb/s", self.sound), |s| s.1.into())
    }

    fn video(&self, encoder: &str) -> Vec<String> {
        // (worst, best) cq/crf: the slider moves evenly between them.
        let (worst, best) = match encoder {
            "av1_nvenc" => (48., 18.),
            "hevc_nvenc" => (38., 16.),
            "libsvtav1" => (50., 18.),
            "libx265" => (35., 15.),
            "h264_nvenc" => (36., 14.),
            _ => (34., 14.),
        };
        let level = (worst - (worst - best) * self.picture.min(100) as f64 / 100.).round();
        let presets: [&str; 5] = match encoder {
            e if e.ends_with("_nvenc") => ["p1", "p3", "p5", "p6", "p7"],
            "libsvtav1" => ["12", "10", "8", "6", "4"],
            _ => ["veryfast", "faster", "medium", "slow", "slower"],
        };
        let mut v: Vec<String> = if encoder.ends_with("_nvenc") {
            vec!["-rc".into(), "vbr".into(), "-cq".into(), level.to_string(), "-b:v".into(), "0".into()]
        } else {
            vec!["-crf".into(), level.to_string()]
        };
        v.extend(["-preset".into(), presets[self.speed.min(4)].into()]);
        if let Some(m) = self.most_mbps {
            v.extend(["-maxrate".into(), format!("{m}M"), "-bufsize".into(), format!("{}M", m * 2)]);
        }
        v
    }
}

pub const QUALITIES: [(Quality, &str); 7] = [
    (Quality::Best, "Best quality, very large file"),
    (Quality::High, "High quality, large file"),
    (Quality::Medium, "Medium quality, medium file"),
    (Quality::Low, "Low quality, small file"),
    (Quality::Fast, "Fast export, medium quality"),
    (Quality::SizeLimit, "Limit the file size"),
    (Quality::Custom, "My own settings"),
];

impl Quality {
    pub fn label(self) -> &'static str {
        QUALITIES.iter().find(|q| q.0 == self).unwrap().1
    }

    /// Encoder flags. Lower cq/crf means better and bigger.
    pub fn video(self, encoder: &str, custom: &Custom) -> Vec<String> {
        let i = match self {
            Quality::Custom => return custom.video(encoder),
            Quality::SizeLimit => None,
            Quality::Best => Some(0),
            Quality::High => Some(1),
            Quality::Medium => Some(2),
            Quality::Low => Some(3),
            Quality::Fast => Some(4),
        };
        // (cq/crf, preset) for best, high, medium, low, fast; the number in front is for SizeLimit.
        let (fit, table): (&str, [(&str, &str); 5]) = match encoder {
            "h264_nvenc" => ("23", [("16", "p7"), ("20", "p6"), ("25", "p5"), ("30", "p5"), ("25", "p1")]),
            "hevc_nvenc" => ("25", [("18", "p7"), ("23", "p6"), ("28", "p5"), ("33", "p5"), ("28", "p1")]),
            "av1_nvenc" => ("30", [("20", "p7"), ("26", "p6"), ("32", "p5"), ("40", "p5"), ("32", "p1")]),
            "libsvtav1" => ("32", [("20", "5"), ("27", "6"), ("35", "8"), ("45", "8"), ("35", "11")]),
            "libx265" => ("23", [("17", "slow"), ("21", "medium"), ("26", "medium"), ("31", "medium"), ("26", "veryfast")]),
            _ => ("23", [("16", "slow"), ("19", "medium"), ("24", "medium"), ("30", "medium"), ("24", "veryfast")]),
        };
        let level = i.map_or(fit, |i| table[i].0);
        let mut v: Vec<&str> = if encoder.ends_with("_nvenc") {
            vec!["-rc", "vbr", "-cq", level, "-b:v", "0"]
        } else {
            vec!["-crf", level]
        };
        if let Some(i) = i {
            v.extend(["-preset", table[i].1]);
        }
        v.into_iter().map(String::from).collect()
    }

    pub fn audio_kbps(self, custom: &Custom) -> u32 {
        match self {
            Quality::Custom => custom.sound,
            Quality::Best => 256,
            Quality::High => 192,
            Quality::Low => 128,
            _ => 160,
        }
    }

    /// webp quality, 0 to 100. `None`: use the webp control.
    pub fn webp(self, custom: &Custom) -> Option<u32> {
        match self {
            Quality::Custom => Some(custom.picture.min(100)),
            Quality::SizeLimit => None,
            Quality::Best => Some(95),
            Quality::High => Some(85),
            Quality::Medium | Quality::Fast => Some(65),
            Quality::Low => Some(35),
        }
    }

    /// jpg quantizer, 2 is best.
    pub fn jpg(self, custom: &Custom) -> String {
        let q = match self {
            // 2 best to 31 worst.
            Quality::Custom => return (31 - custom.picture.min(100) * 29 / 100).to_string(),
            Quality::SizeLimit | Quality::Best => "2",
            Quality::High => "4",
            Quality::Medium | Quality::Fast => "8",
            Quality::Low => "16",
        };
        q.into()
    }
}

pub struct Fx {
    pub id: &'static str,
    pub label: &'static str,
    filter: &'static str,
    /// Only one of the same group can be on. Empty: no group.
    group: &'static str,
}

const fn fx(id: &'static str, label: &'static str, filter: &'static str, group: &'static str) -> Fx {
    Fx { id, label, filter, group }
}

pub const VIDEO: [Fx; 16] = [
    fx("rotate-right", "Rotate right 90°", "transpose=1", "rotate"),
    fx("rotate-left", "Rotate left 90°", "transpose=2", "rotate"),
    fx("rotate-180", "Upside down 180°", "hflip,vflip", "rotate"),
    fx("mirror", "Mirror left-right", "hflip", ""),
    fx("flip", "Flip top-bottom", "vflip", ""),
    fx("bright", "Brighter", "eq=brightness=0.06", "light"),
    fx("dark", "Darker", "eq=brightness=-0.06", "light"),
    fx("contrast", "More contrast", "eq=contrast=1.15", ""),
    fx("vivid", "Vivid colors", "eq=saturation=1.35", "color"),
    fx("gray", "Black and white", "hue=s=0", "color"),
    fx("sharp", "Sharper", "unsharp=5:5:0.8", "focus"),
    fx("blur", "Blurred", "gblur=sigma=6", "focus"),
    fx("denoise", "Remove grain (slower)", "hqdn3d", ""),
    fx("deinterlace", "Fix interlaced lines", "bwdif=mode=send_frame", ""),
    fx("fade-in", "Fade in", "", ""),
    fx("fade-out", "Fade out", "", ""),
];

pub const AUDIO: [Fx; 10] = [
    fx("half", "Quieter (50%)", "volume=0.5", "volume"),
    fx("loud", "Louder (150%)", "volume=1.5,alimiter=limit=0.95:level=false", "volume"),
    fx("louder", "Much louder (200%)", "volume=2,alimiter=limit=0.95:level=false", "volume"),
    fx("even", "Even loudness", "loudnorm=I=-16:TP=-1.5:LRA=11,aresample=48000", "volume"),
    fx("denoise", "Reduce background noise", "afftdn", ""),
    fx("voice", "Clearer voice", "highpass=f=90,equalizer=f=3000:t=q:w=1:g=4", ""),
    fx("bass", "More bass", "bass=g=6", ""),
    fx("mono", "Mono", "aformat=channel_layouts=mono", ""),
    fx("fade-in", "Fade in", "", ""),
    fx("fade-out", "Fade out", "", ""),
];

/// Switch one effect, turning off the one it excludes.
pub fn toggle(all: &[Fx], on: &mut Vec<String>, i: usize) {
    let f = &all[i];
    if let Some(at) = on.iter().position(|x| x == f.id) {
        on.remove(at);
        return;
    }
    if !f.group.is_empty() {
        on.retain(|x| !all.iter().any(|o| o.id == x && o.group == f.group));
    }
    on.push(f.id.into());
}

/// Filters in list order, whatever order they were picked in. Without the fades.
pub fn filters(all: &[Fx], on: &[String]) -> Vec<String> {
    let picked = all.iter().filter(|f| on.iter().any(|x| x == f.id));
    picked.filter(|f| !f.filter.is_empty()).map(|f| f.filter.to_string()).collect()
}

/// The shortest fade, in seconds.
pub const SHORTEST_FADE: f64 = 0.1;

/// Where a fade lies, kept from the end it belongs to: the start of the result for a fade in, its end
/// for a fade out. So it stays in place when the cuts change.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Fade {
    /// How long it lasts, in seconds of the result.
    pub len: f64,
    /// How far it is from its end: before a fade in the result is black (silent), after a fade out too.
    pub gap: f64,
}

impl Default for Fade {
    fn default() -> Self {
        Self { len: 0.5, gap: 0. }
    }
}

impl Fade {
    /// Start and end in a result `total` seconds long. `out`: the fade at the end.
    pub fn span(&self, out: bool, total: f64) -> (f64, f64) {
        let total = total.max(0.);
        match out {
            false => {
                let a = self.gap.clamp(0., total);
                (a, (a + self.len).min(total))
            }
            true => {
                let z = (total - self.gap).clamp(0., total);
                ((z - self.len).max(0.), z)
            }
        }
    }

    /// The fade going from `a` to `z` in a result `total` seconds long.
    pub fn between(out: bool, a: f64, z: f64, total: f64) -> Self {
        let (a, z) = (a.clamp(0., total), z.clamp(0., total));
        let len = (z - a).max(SHORTEST_FADE);
        Self { len, gap: if out { total - z } else { a } }
    }

    /// How loud or bright it leaves the result `at` seconds in: 0 to 1.
    pub fn level(&self, out: bool, total: f64, at: f64) -> f64 {
        let (a, z) = self.span(out, total);
        let into = if z > a { (at - a) / (z - a) } else if at > a { 1. } else { 0. };
        (if out { 1. - into } else { into }).clamp(0., 1.)
    }
}

/// `name` is `fade` or `afade`.
pub fn fades(on: &[String], times: &[Fade; 2], name: &str, length: f64) -> Vec<String> {
    let has = |id: &str| on.iter().any(|x| x == id);
    let mut out = vec![];
    for (k, (id, kind)) in [("fade-in", "in"), ("fade-out", "out")].into_iter().enumerate() {
        if has(id) {
            let (a, z) = times[k].span(k == 1, length);
            out.push(format!("{name}=t={kind}:st={a:.3}:d={:.3}", (z - a).max(0.001)));
        }
    }
    out
}

pub fn turned(on: &[String]) -> bool {
    on.iter().any(|x| x == "rotate-right" || x == "rotate-left")
}

const GEOMETRY: [&str; 5] = ["rotate-right", "rotate-left", "rotate-180", "mirror", "flip"];
/// Their look depends on the pixel size, so the preview runs them before it is scaled down.
const SPATIAL: [&str; 4] = ["sharp", "blur", "denoise", "deinterlace"];

pub fn has_geometry(on: &[String]) -> bool {
    on.iter().any(|x| GEOMETRY.contains(&x.as_str()))
}

/// Size of `part` fitted into `to`. A crop is rounded to even pixels, so a 9:16 one can miss
/// the box by a pixel or two: that close, it fills it.
pub fn fitted(part: (u32, u32), to: (u32, u32)) -> (u32, u32) {
    let (w, h) = scaled(part, part, Some(to)).unwrap_or(part);
    if w.abs_diff(to.0) <= 4 && h.abs_diff(to.1) <= 4 { to } else { (w, h) }
}

/// Size of the whole picture after the export's scaling. `part` is the crop, which is what gets fitted.
pub fn scaled(source: (u32, u32), part: (u32, u32), to: Option<(u32, u32)>) -> Option<(u32, u32)> {
    let (w, h) = to?;
    let k = (w as f64 / part.0.max(1) as f64).min(h as f64 / part.1.max(1) as f64);
    let even = |v: u32| ((v as f64 * k / 2.).round() as u32 * 2).max(2);
    ((k - 1.).abs() > 1e-3).then(|| (even(source.0), even(source.1)))
}

/// What the preview shows and how big.
#[derive(Clone, Copy, Default)]
pub struct View {
    pub size: (u32, u32),
    pub crop: Option<CropPx>,
    /// What the export scales this picture to before the effects (`scaled`): a smaller one is shown enlarged.
    pub output: Option<(u32, u32)>,
    /// Off leaves out turning and mirroring, for cropping on the original picture.
    pub geometry: bool,
    /// The canvas around the picture, and the picture's size on it.
    pub frame: Option<(Frame, (u32, u32))>,
}

/// Filters for a preview. Fades are drawn by the app (`Fades`).
pub fn preview_video(on: &[String], custom: &str, view: View) -> String {
    let pick = |keep: &dyn Fn(&str) -> bool| {
        VIDEO
            .iter()
            .filter(|f| !f.filter.is_empty() && on.iter().any(|x| x == f.id) && keep(f.id))
            .map(|f| f.filter.to_string())
            .collect::<Vec<_>>()
    };
    let (w, h) = view.frame.map_or(view.size, |f| f.1);
    let mut chain = pick(&|id| SPATIAL.contains(&id));
    let (sw, sh) = if view.geometry && turned(on) { (h, w) } else { (w, h) };
    let small = view.output.is_some_and(|(w, h)| w < sw || h < sh);
    if let Some((w, h)) = view.output.filter(|_| small || !chain.is_empty()) {
        chain.insert(0, format!("scale={w}:{h}"));
    }
    if let Some(c) = view.crop {
        chain.insert(0, c.filter());
    }
    chain.push(format!("scale={sw}:{sh}:flags={}", if small { "bicubic" } else { "lanczos" }));
    chain.extend(pick(&|id| !SPATIAL.contains(&id) && (view.geometry || !GEOMETRY.contains(&id))));
    let custom = custom.trim().trim_matches(',');
    if !custom.is_empty() {
        chain.push(custom.into());
        if view.frame.is_none() {
            chain.push(format!("scale={w}:{h}"));
        }
    }
    chain.extend(view.frame.map(|(f, _)| f.filter(view.size)));
    chain.join(",")
}

pub fn preview_audio(on: &[String], custom: &str, speed: f64) -> String {
    let mut chain = filters(&AUDIO, on);
    if speed != 1. {
        chain.insert(0, format!("atempo={speed}"));
    }
    let custom = custom.trim().trim_matches(',');
    if !custom.is_empty() {
        chain.push(custom.into());
    }
    chain.join(",")
}

/// Fade in and out over the exported length, seen from source time. 1 is untouched.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Fades {
    pub fade_in: bool,
    pub fade_out: bool,
    pub times: [Fade; 2],
    pub keep: Vec<(f64, f64)>,
    pub speed: f64,
}

impl Fades {
    pub fn new(on: &[String], times: [Fade; 2], keep: Vec<(f64, f64)>, speed: f64) -> Self {
        let has = |id: &str| on.iter().any(|x| x == id);
        let (fade_in, fade_out) = (has("fade-in"), has("fade-out"));
        let keep = if fade_in || fade_out { keep } else { vec![] };
        Self { fade_in, fade_out, times, keep, speed: speed.max(0.01) }
    }

    /// Length of the result.
    pub fn total(&self) -> f64 {
        self.keep.iter().map(|(a, b)| b - a).sum::<f64>() / self.speed
    }

    /// The same at `out` seconds into the result.
    pub fn level_out(&self, out: f64) -> f32 {
        let total = self.total();
        if total <= 0. {
            return 1.;
        }
        let up = if self.fade_in { self.times[0].level(false, total, out) } else { 1. };
        let down = if self.fade_out { self.times[1].level(true, total, out) } else { 1. };
        up.min(down) as f32
    }

    pub fn level(&self, t: f64) -> f32 {
        let mut before = 0.;
        for &(a, b) in &self.keep {
            if t >= a && t <= b {
                return self.level_out((before + t - a) / self.speed);
            }
            before += b - a;
        }
        1.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg;

    #[test]
    fn fades_follow_the_export() {
        let on = vec!["fade-in".to_string(), "fade-out".to_string()];
        let f = Fades::new(&on, Default::default(), vec![(2., 4.), (6., 8.)], 2.);
        // 4 s kept at double speed: 2 s long, half a second each way, so one source second.
        let near = |t: f64, v: f32| assert!((f.level(t) - v).abs() < 1e-4, "{t}: {}", f.level(t));
        near(2., 0.);
        near(2.5, 0.5);
        near(3.5, 1.);
        near(5., 1.); // dropped part
        near(7.5, 0.5);
        near(8., 0.);
        assert_eq!(Fades::new(&[], Default::default(), vec![(0., 1.)], 1.).level(0.), 1.);
    }

    #[test]
    fn fades_can_move_and_last() {
        let on = vec!["fade-in".to_string(), "fade-out".to_string()];
        // A 10 s result: black for the first second, then 2 s in; out over 3 s ending 1 s early.
        let times = [Fade { len: 2., gap: 1. }, Fade { len: 3., gap: 1. }];
        assert_eq!((times[0].span(false, 10.), times[1].span(true, 10.)), ((1., 3.), (6., 9.)));
        let f = Fades::new(&on, times, vec![(0., 10.)], 1.);
        for (at, want) in [(0.5, 0.), (2., 0.5), (4., 1.), (7.5, 0.5), (9.5, 0.)] {
            assert!((f.level_out(at) - want).abs() < 1e-6, "{at}: {}", f.level_out(at));
        }
        assert_eq!(fades(&on, &times, "afade", 10.), ["afade=t=in:st=1.000:d=2.000", "afade=t=out:st=6.000:d=3.000"]);
        // Made from its ends, and kept inside the result.
        assert_eq!(Fade::between(true, 6., 9., 10.), times[1]);
        assert_eq!(Fade::between(false, 1., 3., 10.), times[0]);
        assert_eq!(Fade { len: 4., gap: 8. }.span(false, 10.), (8., 10.));
        assert_eq!(Fade::default().span(true, 0.3), (0., 0.3));
    }

    /// Every effect gives a frame of exactly the size the preview asked for, and changes it.
    #[test]
    fn scaled_sizes() {
        let hd = (1920, 1080);
        assert_eq!(scaled(hd, hd, Some((640, 480))), Some((640, 360)));
        assert_eq!(scaled(hd, hd, Some(hd)), None);
        assert_eq!(scaled(hd, hd, None), None);
        assert_eq!(fitted((608, 1080), (1080, 1920)), (1080, 1920));
        assert_eq!(fitted(hd, (640, 480)), (640, 360));
        // A 960x960 crop fits 480 high: the whole picture is halved.
        assert_eq!(scaled(hd, (960, 960), Some((640, 480))), Some((960, 540)));
        assert_eq!(scaled(hd, hd, Some((2560, 1440))), Some((2560, 1440)));
        let v = |output| preview_video(&[], "", View { size: (800, 450), output, geometry: true, ..Default::default() });
        assert_eq!(v(Some((640, 360))), "scale=640:360,scale=800:450:flags=bicubic");
        assert_eq!(v(Some((1280, 720))), "scale=800:450:flags=lanczos");
        assert_eq!(preview_audio(&["half".into()], "", 1.5), "atempo=1.5,volume=0.5");
    }

    #[test]
    fn preview_frames() {
        let file = std::env::temp_dir().join(format!("trimmify-look-{}.mp4", std::process::id()));
        let ok = ffmpeg::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=1", "-pix_fmt", "yuv420p"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(ok.success());
        let grab = |on: &[String], size: (u32, u32), geometry: bool, custom: &str| {
            let v = preview_video(on, custom, View { size, output: Some((320, 180)), geometry, ..Default::default() });
            let f = ffmpeg::grab(&file, 0.5, size.0, size.1, &v);
            f.unwrap_or_else(|| panic!("{v}")).into_buffer().into_raw()
        };
        let plain = grab(&[], (401, 225), true, "");
        for f in &VIDEO {
            let on = vec![f.id.to_string()];
            let size = if turned(&on) { (225, 401) } else { (401, 225) };
            let got = grab(&on, size, true, "");
            let same = got == plain;
            // Fades are drawn by the app; these clips have no interlacing to remove.
            let untouched = f.filter.is_empty() || f.id == "deinterlace";
            assert!(same == untouched || f.id == "deinterlace", "{}", f.id);
            let flat = grab(&on, (401, 225), false, "");
            assert_eq!(flat == plain, untouched && f.id != "deinterlace" || GEOMETRY.contains(&f.id), "{}", f.id);
        }
        grab(&[], (401, 225), true, "crop=100:100:0:0,negate");
        assert!(ffmpeg::grab(&file, 0.5, 4, 4, &preview_video(&[], "nonsense", View { size: (4, 4), ..Default::default() })).is_none());
        std::fs::remove_file(file).ok();
    }
}

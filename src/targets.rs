//! "Make it for": one pick sets format, quality, size, frame rate and crop together.
use crate::settings::Options;
use crate::{export, presets, presets::Quality, upscale::Upscale};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Original,
    Discord,
    WhatsApp,
    Vertical,
    Blurred,
    TikTok,
}

pub const TARGETS: [(Target, &str); 6] = [
    (Target::Original, "Original size, high quality"),
    (Target::Discord, "Discord (under 20 MB)"),
    (Target::WhatsApp, "WhatsApp (under 64 MB)"),
    (Target::Vertical, "Shorts / TikTok (cropped 9:16, 60 fps at most)"),
    (Target::Blurred, "Shorts / TikTok (blurred edges)"),
    (Target::TikTok, "TikTok: keeps your HD and fps, TikTok does not re-compress it"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CropChange {
    Keep,
    Off,
    Ratio(u32, u32),
}

/// The clip as it will be exported, before scaling and turning.
pub struct Clip {
    pub size: (u32, u32),
    pub fps: f64,
    pub seconds: f64,
    pub has_audio: bool,
}

impl Target {
    pub fn apply(self, o: &mut Options, clip: &Clip) -> CropChange {
        o.output_ext = "mp4".into();
        // The one everything plays.
        if !["h264_nvenc", "libx264"].contains(&o.encoder.as_str()) {
            o.encoder = "libx264".into();
        }
        let smooth = (clip.fps > 60.5).then_some(60);
        o.upscale = Upscale::Off;
        // The compressbase.com patch belongs to this target only.
        o.tiktok_patch = self == Target::TikTok;
        match self {
            Target::Original => {
                (o.quality, o.resolution, o.backdrop, o.fps) = (Quality::High, None, None, None);
                CropChange::Off
            }
            Target::Discord | Target::WhatsApp => {
                // A little below the limit: sites count 1 MB as 1 000 000 bytes or as 1 048 576.
                // WhatsApp shows 720p at most.
                let (mb, most) = if self == Target::Discord { (19., 1920) } else { (61., 1280) };
                o.quality = Quality::SizeLimit;
                o.size_mb = mb;
                let audio = if clip.has_audio && !o.no_audio { 160. } else { 0. };
                let kbps = (mb * 8192. / clip.seconds.max(0.1) - audio) * 0.9;
                // Few bits look better on fewer pixels.
                let long = match kbps {
                    k if k >= 4000. => 1920,
                    k if k >= 1500. => 1280,
                    _ => 854,
                };
                let long = long.min(most);
                let short = long * 9 / 16 / 2 * 2;
                let (w, h) = clip.size;
                let fit = if h > w { (short, long) } else { (long, short) };
                o.resolution = (w > fit.0 || h > fit.1).then_some(fit);
                o.fps = if kbps < 1500. && clip.fps > 30.5 { Some(30) } else { smooth };
                CropChange::Keep
            }
            Target::Vertical => {
                // Fills a phone screen. TikTok refuses more than 60 fps (a 144 fps clip came back
                // "unsupported"). The crop is made before turning.
                let turned = presets::turned(&o.video_fx);
                o.quality = Quality::High;
                o.backdrop = None;
                o.resolution = Some(if turned { (1920, 1080) } else { (1080, 1920) });
                o.fps = smooth;
                // Less than the 1080 pixels it is shown with: let the AI make them.
                let (w, h) = if turned { (clip.size.1, clip.size.0) } else { clip.size };
                if w.min(h * 9 / 16) < 1080 {
                    o.upscale = Upscale::Natural;
                }
                if turned { CropChange::Ratio(16, 9) } else { CropChange::Ratio(9, 16) }
            }
            Target::TikTok => {
                // TikTok serves the file as it is: 1080p at most, the clip's own frame rate.
                // 144 fps came back "unsupported" before; 120 is the most kept.
                let (w, h) = clip.size;
                o.quality = Quality::High;
                o.backdrop = None;
                o.resolution = (w.min(h) > 1080).then_some(if h > w { (1080, 1920) } else { (1920, 1080) });
                o.fps = (clip.fps > 120.5).then_some(120);
                CropChange::Keep
            }
            Target::Blurred => {
                o.quality = Quality::High;
                o.backdrop = Some((9, 16));
                o.resolution = Some((1080, 1920));
                o.fps = smooth;
                CropChange::Off
            }
        }
    }
}

/// The export settings a saved card and "Same as last export" bring back. Cuts, crop, speed,
/// effects and texts belong to one video and stay out.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Saved {
    pub encoder: String,
    pub quality: Quality,
    pub custom: presets::Custom,
    pub size_mb: f64,
    pub fps: Option<u32>,
    pub resolution: Option<(u32, u32)>,
    pub backdrop: Option<(u32, u32)>,
    pub upscale: Upscale,
    pub output_ext: String,
}

impl Default for Saved {
    fn default() -> Self {
        Self::of(&Options::default())
    }
}

impl Saved {
    pub fn of(o: &Options) -> Self {
        Self {
            encoder: o.encoder.clone(),
            quality: o.quality,
            custom: o.custom,
            size_mb: o.size_mb,
            fps: o.fps,
            resolution: o.resolution,
            backdrop: o.backdrop,
            upscale: o.upscale,
            output_ext: o.output_ext.clone(),
        }
    }

    pub fn put(&self, o: &mut Options) {
        o.encoder = self.encoder.clone();
        o.quality = self.quality;
        o.custom = self.custom;
        o.size_mb = self.size_mb;
        o.fps = self.fps;
        o.resolution = self.resolution;
        o.backdrop = self.backdrop;
        o.upscale = self.upscale;
        o.output_ext = self.output_ext.clone();
    }

    /// Short name for a card: format and quality.
    pub fn name(&self) -> String {
        let q = match self.quality {
            Quality::Best => "Best".to_string(),
            Quality::High => "High".into(),
            Quality::Medium => "Medium".into(),
            Quality::Low => "Low".into(),
            Quality::Fast => "Fast".into(),
            Quality::SizeLimit => format!("{} MB", export::num(self.size_mb)),
            Quality::Custom => format!("Custom {}%", self.custom.picture),
        };
        format!("{} {q}", self.output_ext.to_uppercase())
    }

    /// Size and frame rate, under the name.
    pub fn note(&self) -> String {
        let size = self.resolution.map_or("Source size".into(), |(w, h)| format!("{w}×{h}"));
        let fps = self.fps.map_or(String::new(), |f| format!(", {f} fps"));
        let shape = if self.backdrop.is_some() { ", blurred edges" } else { "" };
        format!("{size}{fps}{shape}")
    }

    /// Everything, for the tooltip.
    pub fn details(&self) -> String {
        format!("{}, {}: {}, {}", self.name(), self.note(), self.encoder, Quality::label(self.quality))
    }
}

/// Nothing the target set was changed since.
pub fn same(a: &Options, b: &Options) -> bool {
    let key = |o: &Options| (o.encoder.clone(), o.quality, export::num(o.size_mb), o.resolution, o.backdrop, o.fps, o.upscale, o.output_ext.clone());
    key(a) == key(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(w: u32, h: u32, fps: f64, seconds: f64) -> Clip {
        Clip { size: (w, h), fps, seconds, has_audio: true }
    }

    #[test]
    fn targets_fit_the_clip() {
        let set = |t: Target, c: &Clip| {
            let mut o = Options { encoder: "av1_nvenc".into(), output_ext: "webm".into(), ..Default::default() };
            let crop = t.apply(&mut o, c);
            assert_eq!((o.output_ext.as_str(), o.encoder.as_str()), ("mp4", "libx264"));
            (o.quality, o.size_mb, o.resolution, o.fps, crop)
        };
        let big = |s| clip(2560, 1440, 142., s);
        let limit = Quality::SizeLimit;
        assert_eq!(set(Target::Discord, &big(15.)), (limit, 19., Some((1920, 1080)), Some(60), CropChange::Keep));
        assert_eq!(set(Target::Discord, &big(60.)).2, Some((1280, 720)));
        let long = set(Target::Discord, &big(300.));
        assert_eq!((long.2, long.3), (Some((854, 480)), Some(30)));
        assert_eq!(set(Target::Discord, &clip(1080, 1920, 60., 60.)).2, Some((720, 1280)));
        // Small already: left alone.
        let small = set(Target::WhatsApp, &clip(1280, 720, 30., 20.));
        assert_eq!((small.1, small.2, small.3), (61., None, None));
        let tall = set(Target::Vertical, &big(20.));
        assert_eq!((tall.2, tall.3, tall.4), (Some((1080, 1920)), Some(60), CropChange::Ratio(9, 16)));
        // A 144 fps 1080 × 1920 game clip: already a phone screen, 60 fps (TikTok refuses more).
        let game = clip(1080, 1920, 144., 54.);
        assert_eq!(set(Target::Vertical, &game), (Quality::High, 10., Some((1080, 1920)), Some(60), CropChange::Ratio(9, 16)));
        let tiktok = set(Target::TikTok, &big(20.));
        assert_eq!((tiktok.2, tiktok.3, tiktok.4), (Some((1920, 1080)), Some(120), CropChange::Keep));
        assert_eq!(set(Target::TikTok, &clip(1080, 1920, 120., 20.)).2, None);
        let mut o = Options::default();
        Target::TikTok.apply(&mut o, &big(20.));
        assert!(o.tiktok_patch);
        Target::Original.apply(&mut o, &big(20.));
        assert!(!o.tiktok_patch);
        let blurred = set(Target::Blurred, &big(20.));
        assert_eq!((blurred.2, blurred.4), (Some((1080, 1920)), CropChange::Off));
        let mut o = Options { video_fx: vec!["rotate-left".into()], ..Default::default() };
        assert_eq!(Target::Vertical.apply(&mut o, &big(20.)), CropChange::Ratio(16, 9));
        assert_eq!(o.resolution, Some((1920, 1080)));
        // Turned, the whole 1440 lines are its width.
        assert_eq!(o.upscale, Upscale::Off);
        o.video_fx.clear();
        for (w, h, ai) in [(2560, 1440, Upscale::Natural), (3840, 2160, Upscale::Off)] {
            Target::Vertical.apply(&mut o, &clip(w, h, 60., 20.));
            assert_eq!(o.upscale, ai);
        }
        Target::Vertical.apply(&mut o, &big(20.));
        assert!(same(&o, &o.clone()) && !same(&o, &Options { fps: Some(24), ..o.clone() }));
    }

    #[test]
    fn saved_cards() {
        let mut o = Options { fps: Some(60), resolution: Some((1080, 1920)), quality: Quality::SizeLimit, size_mb: 19., speed: 2., ..Default::default() };
        let card = Saved::of(&o);
        assert_eq!((card.name().as_str(), card.note().as_str()), ("MP4 19 MB", "1080×1920, 60 fps"));
        let mut other = Options { output_ext: "webm".into(), speed: 1., ..Default::default() };
        card.put(&mut other);
        assert_eq!(Saved::of(&other), card);
        // The video's own speed stays.
        assert_eq!(other.speed, 1.);
        o.custom.picture = 40;
        o.quality = Quality::Custom;
        assert_eq!(Saved::of(&o).name(), "MP4 Custom 40%");
        let back: Saved = serde_json::from_str(&serde_json::to_string(&Saved::of(&o)).unwrap()).unwrap();
        assert_eq!(back, Saved::of(&o));
    }
}

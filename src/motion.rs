//! Motion blur: several moments of the movement mixed into every frame.
use crate::ffmpeg;
use std::{process::Stdio, sync::OnceLock};

#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Blur {
    #[default]
    Off,
    /// Moments between the frames are computed, so moving things leave a smooth trail.
    Light,
    Strong,
    /// Neighbouring frames laid over each other: what most edits on TikTok do.
    Blend,
}

pub const BLURS: [(Blur, &str); 4] = [
    (Blur::Off, "Off"),
    (Blur::Light, "Light"),
    (Blur::Strong, "Strong"),
    (Blur::Blend, "Blended"),
];

impl Blur {
    /// What this computer can do.
    pub fn possible(self) -> Blur {
        match self {
            Blur::Light | Blur::Strong if !natural() => Blur::Blend,
            b => b,
        }
    }
}

/// ffmpeg needs these in front when a filter runs on the graphics card.
pub const DEVICE: [&str; 4] = ["-init_hw_device", "vulkan=trimmify", "-filter_hw_device", "trimmify"];

/// NVIDIA's optical flow works here. Asks ffmpeg once, which takes half a second.
pub fn natural() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    if let Some(works) = WORKS.get() {
        return *works;
    }
    let done = ffmpeg::command("ffmpeg")
        .args(["-v", "quiet"])
        .args(DEVICE)
        .args(["-f", "lavfi", "-i", "testsrc=s=256x144:r=30:d=0.2"])
        .args(["-vf", "format=nv12,hwupload,fruc_vulkan=fps=60,hwdownload,format=nv12", "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    // Without ffmpeg: ask again when it is there.
    let Ok(done) = done else { return false };
    *WORKS.get_or_init(|| done.success())
}

/// `blur` as a filter from `from` to `out` frames a second. Empty: none.
pub fn filter(blur: Blur, from: f64, out: f64) -> String {
    let out = out.max(1.);
    if blur == Blur::Off {
        return String::new();
    }
    if blur == Blur::Blend {
        let frames = ((from / out).round() as u32).clamp(2, 16);
        return format!("tmix=frames={frames},fps={}", rate(out));
    }
    // Eight moments a frame at 60.
    let moments = ((480. / out).round() as u32).clamp(4, 16);
    let open = if blur == Blur::Light { moments / 2 } else { moments };
    format!(
        // Odd sizes are ten times slower on the graphics card.
        "crop=trunc(iw/2)*2:trunc(ih/2)*2,format=nv12,hwupload,fruc_vulkan=fps={}:perf=fast:grid=4,hwdownload,format=nv12,tmix=frames={open},fps={}",
        rate(out * moments as f64),
        rate(out)
    )
}

fn rate(v: f64) -> String {
    crate::export::num(v)
}

pub fn on_gpu(blur: Blur) -> bool {
    matches!(blur, Blur::Light | Blur::Strong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters() {
        assert_eq!(filter(Blur::Off, 60., 60.), "");
        assert_eq!(filter(Blur::Blend, 60., 60.), "tmix=frames=2,fps=60");
        assert_eq!(filter(Blur::Blend, 240., 60.), "tmix=frames=4,fps=60");
        let light = filter(Blur::Light, 60., 59.94);
        assert!(light.contains("fps=479.52:") && light.ends_with("tmix=frames=4,fps=59.94"), "{light}");
        assert!(filter(Blur::Strong, 30., 30.).contains("fps=480:") && filter(Blur::Strong, 30., 30.).contains("frames=16"));
    }
}

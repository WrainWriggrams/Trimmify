//! The shape of the result: what is left of the picture and the canvas it sits on.
use crate::{
    crop::CropPx,
    presets,
    settings::Options,
};

/// Shapes with blurred edges, in list order after "Original".
pub const SHAPES: [((u32, u32), &str); 4] = [
    ((9, 16), "Vertical 9:16, blurred edges"),
    ((4, 5), "Portrait 4:5, blurred edges"),
    ((1, 1), "Square 1:1, blurred edges"),
    ((16, 9), "Wide 16:9, blurred edges"),
];

pub fn shape_label(ratio: Option<(u32, u32)>) -> &'static str {
    ratio.and_then(|r| SHAPES.iter().find(|s| s.0 == r)).map_or("Original", |s| s.1)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    /// Cropped, not scaled, not turned.
    pub part: (u32, u32),
    /// `part` after AI upscaling.
    pub full: (u32, u32),
    /// `part` after turning.
    pub picture: (u32, u32),
    /// The exported size.
    pub canvas: (u32, u32),
    /// The canvas is made after the effects, with this filter.
    pub frame: Option<Frame>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    /// The picture leaves room, which its blurred copy fills.
    pub blurred: bool,
}

fn even(v: f64) -> u32 {
    ((v / 2.).round() as u32 * 2).max(2)
}

pub fn shape(o: &Options, source: (u32, u32), crop: Option<CropPx>) -> Shape {
    let part = crop.map_or(source, |c| (c.w, c.h));
    let turn = |(w, h): (u32, u32)| if presets::turned(&o.video_fx) { (h, w) } else { (w, h) };
    let picture = turn(part);
    let k = if o.upscale.possible().on() { 2 } else { 1 };
    let full = (part.0 * k, part.1 * k);
    let whole = turn(full);
    let Some((rw, rh)) = o.backdrop else {
        let canvas = turn(o.resolution.map_or(full, |to| presets::fitted(full, to)));
        return Shape { part, full, picture, canvas, frame: None };
    };
    let ratio = rw as f64 / rh as f64;
    let own = picture.0 as f64 / picture.1.max(1) as f64;
    let same = (own / ratio - 1.).abs() < 0.01;
    let canvas = match o.resolution {
        Some((a, b)) => {
            // The box stands the way the shape does.
            let (long, short) = (a.max(b) as f64, a.min(b) as f64);
            let (bw, bh) = if ratio < 1. { (short, long) } else { (long, short) };
            let w = bw.min(bh * ratio);
            (even(w), even(w / ratio))
        }
        None if same => (whole.0 & !1, whole.1 & !1),
        None => {
            let short = whole.0.min(whole.1) as f64;
            if ratio < 1. { (even(short), even(short / ratio)) } else { (even(short * ratio), even(short)) }
        }
    };
    Shape { part, full, picture, canvas, frame: Some(Frame { blurred: !same }) }
}

impl Frame {
    /// Puts any picture on a canvas of exactly this size.
    pub fn filter(self, (w, h): (u32, u32)) -> String {
        if !self.blurred {
            return format!("scale={w}:{h}:flags=lanczos,setsar=1");
        }
        // Blurred small and enlarged: smooth, quick, and the same look at every size.
        let k = 160. / w.max(h) as f64;
        let (sw, sh) = (even(w as f64 * k), even(h as f64 * k));
        // A preview can be odd: an even picture would leave a line of it uncovered.
        let step = if w % 2 == 0 && h % 2 == 0 { 2 } else { 1 };
        format!(
            "split=2[edges][whole];\
             [edges]scale={sw}:{sh}:force_original_aspect_ratio=increase,crop={sw}:{sh},gblur=sigma=5,\
             eq=brightness=-0.08,scale={w}:{h}:flags=bicubic,setsar=1[blurred];\
             [whole]scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by={step},setsar=1[sharp];\
             [blurred][sharp]overlay=(W-w)/2:(H-h)/2"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvases() {
        let hd = (1920, 1080);
        let get = |backdrop, resolution, source| {
            let o = Options { backdrop, resolution, ..Default::default() };
            let s = shape(&o, source, None);
            (s.canvas, s.frame.map(|f| f.blurred))
        };
        let tall = Some((9, 16));
        assert_eq!(get(None, None, hd), (hd, None));
        assert_eq!(get(None, Some((640, 480)), hd), ((640, 360), None));
        assert_eq!(get(tall, None, hd), ((1080, 1920), Some(true)));
        assert_eq!(get(tall, Some((1080, 1920)), (2560, 1440)), ((1080, 1920), Some(true)));
        // A wide box stands up for a tall shape.
        assert_eq!(get(tall, Some((1280, 720)), hd), ((720, 1280), Some(true)));
        assert_eq!(get(Some((1, 1)), Some((1280, 720)), hd), ((720, 720), Some(true)));
        assert_eq!(get(Some((4, 5)), None, hd), ((1080, 1350), Some(true)));
        assert_eq!(get(Some((16, 9)), None, (1080, 1920)), ((1920, 1080), Some(true)));
        // Already that shape: no edges to fill.
        assert_eq!(get(tall, None, (608, 1080)), ((608, 1080), Some(false)));
        assert_eq!(get(Some((16, 9)), None, hd), (hd, Some(false)));
        // Turned first.
        let o = Options { backdrop: tall, video_fx: vec!["rotate-left".into()], ..Default::default() };
        let s = shape(&o, hd, None);
        assert_eq!((s.picture, s.canvas, s.frame), ((1080, 1920), (1080, 1920), Some(Frame { blurred: false })));
        let crop = CropPx { x: 0, y: 0, w: 1080, h: 1080 };
        assert_eq!(shape(&Options { video_fx: vec![], ..o }, hd, Some(crop)).canvas, (1080, 1920));
    }
}

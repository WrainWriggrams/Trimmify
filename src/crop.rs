//! Crop rectangle in normalized (0..1) video coordinates.
const MIN: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grip {
    Move,
    Edge { left: bool, right: bool, top: bool, bottom: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropPx {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl CropPx {
    pub fn filter(self) -> String {
        format!("crop={}:{}:{}:{}", self.w, self.h, self.x, self.y)
    }
}

impl Default for Crop {
    fn default() -> Self {
        Self { x: 0., y: 0., w: 1., h: 1. }
    }
}

impl Crop {
    /// Largest centred rectangle with aspect `ratio` inside a video of aspect `video`.
    pub fn centered(ratio: f32, video: f32) -> Self {
        let rel = ratio / video; // width/height in normalized units
        let (w, h) = if rel >= 1. { (1., 1. / rel) } else { (rel, 1.) };
        Self { x: (1. - w) / 2., y: (1. - h) / 2., w, h }
    }

    /// `rel` locks the normalized width/height ratio.
    pub fn drag(start: Crop, grip: Grip, dx: f32, dy: f32, rel: Option<f32>) -> Crop {
        let mut c = start;
        let Grip::Edge { left, right, top, bottom } = grip else {
            c.x = (start.x + dx).clamp(0., (1. - start.w).max(0.));
            c.y = (start.y + dy).clamp(0., (1. - start.h).max(0.));
            return c;
        };
        let (mut x0, mut y0) = (start.x, start.y);
        let (mut x1, mut y1) = (start.x + start.w, start.y + start.h);
        if left {
            x0 = (x0 + dx).min(x1 - MIN).max(0.);
        }
        if right {
            x1 = (x1 + dx).max(x0 + MIN).min(1.);
        }
        if top {
            y0 = (y0 + dy).min(y1 - MIN).max(0.);
        }
        if bottom {
            y1 = (y1 + dy).max(y0 + MIN).min(1.);
        }
        if let Some(rel) = rel {
            // Keep the opposite corner/edge fixed and shrink until it fits.
            let room_w = if left { x1 } else { 1. - x0 };
            let room_h = if top { y1 } else { 1. - y0 };
            let mut w = if left || right { x1 - x0 } else { (y1 - y0) * rel };
            w = w.min(room_w).min(room_h * rel);
            let h = w / rel;
            if left {
                x0 = x1 - w;
            } else {
                x1 = x0 + w;
            }
            if top {
                y0 = y1 - h;
            } else {
                y1 = y0 + h;
            }
        }
        Crop { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    /// Even pixel rectangle (yuv420p needs even sizes), or None when it is the full frame.
    pub fn to_px(self, vw: u32, vh: u32) -> Option<CropPx> {
        let even = |v: f32| (v.round().max(0.) as u32) & !1;
        let w = even(self.w * vw as f32).clamp(2, vw.max(2));
        let h = even(self.h * vh as f32).clamp(2, vh.max(2));
        if w >= (vw & !1) && h >= (vh & !1) {
            return None;
        }
        let x = even(self.x * vw as f32).min(vw.saturating_sub(w));
        let y = even(self.y * vh as f32).min(vh.saturating_sub(h));
        Some(CropPx { x, y, w, h })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(left: bool, right: bool, top: bool, bottom: bool) -> Grip {
        Grip::Edge { left, right, top, bottom }
    }

    #[test]
    fn centered_vertical_from_16_9() {
        let px = Crop::centered(9. / 16., 16. / 9.).to_px(1920, 1080).unwrap();
        assert_eq!((px.w, px.h), (608, 1080));
        assert!(px.x + px.w <= 1920);
    }

    #[test]
    fn full_frame_is_no_crop() {
        assert_eq!(Crop::default().to_px(1920, 1080), None);
    }

    #[test]
    fn stays_inside_and_keeps_ratio() {
        let rel = 0.5;
        let start = Crop { x: 0.2, y: 0.2, w: 0.2, h: 0.4 };
        for grip in [
            edge(true, false, true, false),
            edge(false, true, false, true),
            edge(false, true, false, false),
            edge(false, false, true, false),
        ] {
            for d in [-2.0f32, -0.1, 0.1, 2.0] {
                let c = Crop::drag(start, grip, d, d, Some(rel));
                assert!(
                    c.x >= -1e-4 && c.y >= -1e-4 && c.x + c.w <= 1.0001 && c.y + c.h <= 1.0001,
                    "{grip:?} {d} {c:?}"
                );
                assert!((c.w / c.h - rel).abs() < 1e-3, "{grip:?} {d} {c:?}");
            }
        }
    }

    #[test]
    fn move_is_clamped() {
        let c = Crop::drag(Crop { x: 0.1, y: 0.1, w: 0.5, h: 0.5 }, Grip::Move, 9., -9., None);
        assert_eq!((c.x, c.y), (0.5, 0.));
    }
}

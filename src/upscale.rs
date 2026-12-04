//! Enlarges frames to twice the size with a neural network, on any DirectX 12 graphics card.
//! Windows' own engine (Windows ML) runs it, so nothing has to be installed.
use std::sync::OnceLock;
use windows::{
    AI::MachineLearning::{
        LearningModel, LearningModelBinding, LearningModelDevice, LearningModelDeviceKind, LearningModelSession,
        LearningModelSessionOptions, TensorFloat16Bit,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
    Win32::System::WinRT::{ML::ITensorNative, RO_INIT_MULTITHREADED, RoInitialize},
    core::{HSTRING, Interface, Result, h},
};
use windows_collections::IIterable;

#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Upscale {
    #[default]
    Off,
    /// Stays close to the picture.
    Natural,
    /// Draws harder edges, and can make textures look painted.
    Sharp,
}

pub const UPSCALES: [(Upscale, &str); 3] =
    [(Upscale::Off, "Off"), (Upscale::Natural, "Natural 2x"), (Upscale::Sharp, "Sharp 2x")];

impl Upscale {
    pub fn on(self) -> bool {
        self != Upscale::Off
    }

    /// What this computer can do. Asked once, which takes a moment.
    pub fn possible(self) -> Upscale {
        static WORKS: OnceLock<bool> = OnceLock::new();
        let works = || *WORKS.get_or_init(|| Engine::new(Upscale::Natural, 64, 64).is_ok());
        if self.on() && works() { self } else { Upscale::Off }
    }

    fn model(self) -> &'static [u8] {
        match self {
            Upscale::Sharp => include_bytes!("../assets/models/sharp.onnx"),
            _ => include_bytes!("../assets/models/natural.onnx"),
        }
    }

    /// How far a pixel sees: one per 3 x 3 layer, rounded up.
    fn reach(self) -> usize {
        if self == Upscale::Sharp { 36 } else { 20 }
    }
}

/// Most pixels at once. More only takes more graphics memory.
const TILE: usize = 1_400_000;

/// Pieces along one side, all of the returned length.
/// `(start, from, to)`: the piece starts at `start`; `from..to` of the side is taken from it.
fn pieces(side: usize, count: usize, reach: usize) -> (usize, Vec<(usize, usize, usize)>) {
    if count <= 1 {
        return (side, vec![(0, 0, side)]);
    }
    let step = side.div_ceil(count);
    let len = (step + 2 * reach).min(side);
    let all = (0..count).filter_map(|i| {
        let (from, to) = (i * step, ((i + 1) * step).min(side));
        (from < to).then(|| (from.saturating_sub(reach).min(side - len), from, to))
    });
    (len, all.collect())
}

/// The nearest half precision number, for 0 to 1.
fn half(v: f32) -> u16 {
    (0..=0x3c00).min_by(|a, b| (whole(*a) - v).abs().total_cmp(&(whole(*b) - v).abs())).unwrap()
}

/// The value of a half precision number.
fn whole(v: u16) -> f32 {
    let (exponent, fraction) = ((v >> 10 & 31) as i32, (v & 1023) as f32);
    let size = match exponent {
        0 => fraction * 2f32.powi(-24),
        31 => return 0.,
        e => (1. + fraction / 1024.) * 2f32.powi(e - 15),
    };
    if v >> 15 == 1 { -size } else { size }
}

pub struct Engine {
    session: LearningModelSession,
    binding: LearningModelBinding,
    input: TensorFloat16Bit,
    output: TensorFloat16Bit,
    size: (usize, usize),
    tile: (usize, usize),
    xs: Vec<(usize, usize, usize)>,
    ys: Vec<(usize, usize, usize)>,
    /// 8 bit to half precision, and back.
    up: Vec<u16>,
    down: Vec<u8>,
}

fn tensor(w: usize, h: usize) -> Result<TensorFloat16Bit> {
    TensorFloat16Bit::Create2(&IIterable::from(vec![1i64, 3, h as i64, w as i64]))
}

/// The memory behind a tensor, only touched between evaluations.
fn halves(t: &TensorFloat16Bit) -> Result<&mut [u16]> {
    let native: ITensorNative = t.cast()?;
    let (mut data, mut len) = (std::ptr::null_mut(), 0);
    unsafe {
        native.GetBuffer(&mut data, &mut len)?;
        Ok(std::slice::from_raw_parts_mut(data as *mut u16, len as usize / 2))
    }
}

impl Engine {
    /// For frames of `w` x `h`. Belongs to the thread that made it.
    pub fn new(which: Upscale, w: usize, h: usize) -> std::result::Result<Self, String> {
        Self::make(which, w, h).map_err(|e| format!("AI upscaling needs a DirectX 12 graphics card. {}", e.message()))
    }

    fn make(which: Upscale, w: usize, h: usize) -> Result<Self> {
        unsafe {
            // Fails when the thread has one already, which is as good.
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(which.model())?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        let model = LearningModel::LoadFromStream(&RandomAccessStreamReference::CreateFromStream(&stream)?)?;
        let device = LearningModelDevice::Create(LearningModelDeviceKind::DirectXHighPerformance)?;

        let reach = which.reach();
        let (mut nx, mut ny) = (1, 1);
        let (mut tw, mut xs) = pieces(w, nx, reach);
        let (mut th, mut ys) = pieces(h, ny, reach);
        while tw * th > TILE && nx * ny < 64 {
            if tw > th { nx += 1 } else { ny += 1 }
            (tw, xs) = pieces(w, nx, reach);
            (th, ys) = pieces(h, ny, reach);
        }
        // Known sizes make it faster.
        let options = LearningModelSessionOptions::new()?;
        options.OverrideNamedDimension(h!("w"), tw as u32)?;
        options.OverrideNamedDimension(h!("h"), th as u32)?;
        let session = LearningModelSession::CreateFromModelOnDeviceWithSessionOptions(&model, &device, &options)?;
        let binding = LearningModelBinding::CreateFromSession(&session)?;
        let (input, output) = (tensor(tw, th)?, tensor(tw * 2, th * 2)?);
        let up = (0..=255).map(|v| half(v as f32 / 255.)).collect();
        let down = (0..=u16::MAX).map(|v| (whole(v) * 255. + 0.5).clamp(0., 255.) as u8).collect();
        Ok(Self { session, binding, input, output, size: (w, h), tile: (tw, th), xs, ys, up, down })
    }

    /// Three planes in, three planes of twice the size out.
    pub fn run(&self, frame: &[u8], out: &mut [u8]) -> std::result::Result<(), String> {
        self.evaluate(frame, out).map_err(|e| format!("AI upscaling failed. {}", e.message()))
    }

    fn evaluate(&self, frame: &[u8], out: &mut [u8]) -> Result<()> {
        let ((w, h), (tw, th)) = (self.size, self.tile);
        for &(y0, from_y, to_y) in &self.ys {
            for &(x0, from_x, to_x) in &self.xs {
                let input = halves(&self.input)?;
                for p in 0..3 {
                    for y in 0..th {
                        let a = (p * h + y0 + y) * w + x0;
                        for (to, from) in input[(p * th + y) * tw..][..tw].iter_mut().zip(&frame[a..a + tw]) {
                            *to = self.up[*from as usize];
                        }
                    }
                }
                // Binding again is what copies the new bytes to the graphics card.
                self.binding.Bind(h!("input"), &self.input)?;
                self.binding.Bind(h!("output"), &self.output)?;
                self.session.Evaluate(&self.binding, &HSTRING::new())?;
                let output = halves(&self.output)?;
                let len = (to_x - from_x) * 2;
                for p in 0..3 {
                    for y in from_y * 2..to_y * 2 {
                        let a = (p * th * 2 + y - y0 * 2) * tw * 2 + (from_x - x0) * 2;
                        let to = &mut out[(p * h * 2 + y) * w * 2 + from_x * 2..][..len];
                        for (to, from) in to.iter_mut().zip(&output[a..a + len]) {
                            *to = self.down[*from as usize];
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_cover_once() {
        for (side, count, reach) in [(810, 1, 20), (1440, 3, 20), (100, 7, 36), (2560, 2, 36), (5, 4, 20)] {
            let (len, all) = pieces(side, count, reach);
            let mut at = 0;
            for (start, from, to) in all {
                assert_eq!(from, at);
                assert!(start <= from && to <= start + len && start + len <= side);
                // Enough around it, except at the edge of the picture.
                assert!(from - start >= reach || start == 0);
                assert!(start + len - to >= reach || start + len == side);
                at = to;
            }
            assert_eq!(at, side);
        }
    }

    /// Tiles or not, flat colors stay and every tile is where it belongs.
    #[test]
    fn colors_stay() {
        if !Upscale::Natural.possible().on() {
            return;
        }
        for (which, w, h) in [(Upscale::Natural, 100, 70), (Upscale::Sharp, 2000, 900)] {
            let engine = Engine::new(which, w, h).unwrap();
            // Each frame different: nothing is left from the one before.
            for k in [0, 60] {
                let at = |p: usize, x: usize, y: usize, w: usize, h: usize| (40 + k + p * 30 + x * 50 / w + y * 40 / h) as u8;
                let mut frame = vec![];
                for p in 0..3 {
                    frame.extend((0..h).flat_map(|y| (0..w).map(move |x| at(p, x, y, w, h))));
                }
                let mut out = vec![0; w * h * 12];
                engine.run(&frame, &mut out).unwrap();
                for p in 0..3 {
                    for y in (0..h * 2).step_by(7) {
                        for x in (0..w * 2).step_by(7) {
                            let got = out[(p * h * 2 + y) * w * 2 + x];
                            let want = at(p, x, y, w * 2, h * 2);
                            assert!(got.abs_diff(want) <= 8, "{which:?} {p} {x},{y}: {got} {want}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "a measurement"]
    fn speed() {
        for (w, h) in [(810, 1440), (1920, 1080), (2560, 1440)] {
            for which in [Upscale::Natural, Upscale::Sharp] {
                let t = std::time::Instant::now();
                let e = Engine::new(which, w, h).unwrap();
                let frame: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
                let mut out = vec![0; w * h * 12];
                e.run(&frame, &mut out).unwrap();
                let first = t.elapsed();
                let t = std::time::Instant::now();
                for _ in 0..20 {
                    e.run(&frame, &mut out).unwrap();
                }
                println!("{w}x{h} {which:?}: first {first:?}, then {:.1} fps ({}x{} tiles)", 20. / t.elapsed().as_secs_f64(), e.xs.len(), e.ys.len());
            }
        }
    }
}

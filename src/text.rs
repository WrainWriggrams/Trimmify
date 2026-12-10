//! Text on the picture. The app draws it, the preview and the export use the same bitmap.
use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use image::{ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

/// Share of the canvas's short side.
pub const SIZES: [(f32, &str); 4] = [(0.05, "Small"), (0.07, "Medium"), (0.1, "Large"), (0.14, "Very large")];
pub const COLORS: [([u8; 3], &str); 7] = [
    ([255, 255, 255], "White"),
    ([255, 221, 51], "Yellow"),
    ([255, 140, 40], "Orange"),
    ([255, 70, 70], "Red"),
    ([80, 220, 110], "Green"),
    ([80, 180, 255], "Blue"),
    ([15, 15, 15], "Black"),
];
/// Windows fonts, so the app does not have to carry any: file, name in the list, family (to show
/// the name in its own letters). The first five keep their places; the Office ones show only where
/// Office put them (`shown_fonts`).
pub const FONTS: [(&str, &str, &str); 28] = [
    ("segoeuib.ttf", "Clean (Segoe UI)", "Segoe UI"),
    ("impact.ttf", "Meme (Impact)", "Impact"),
    ("georgiab.ttf", "Elegant (Georgia)", "Georgia"),
    ("courbd.ttf", "Typewriter (Courier)", "Courier New"),
    ("comicbd.ttf", "Comic (Comic Sans)", "Comic Sans MS"),
    ("seguibl.ttf", "Heavy (Segoe UI Black)", "Segoe UI Black"),
    ("ariblk.ttf", "Poster (Arial Black)", "Arial Black"),
    ("bahnschrift.ttf", "Sport (Bahnschrift)", "Bahnschrift"),
    ("framd.ttf", "News (Franklin Gothic)", "Franklin Gothic Medium"),
    ("trebucbd.ttf", "Friendly (Trebuchet)", "Trebuchet MS"),
    ("verdanab.ttf", "Wide (Verdana)", "Verdana"),
    ("timesbd.ttf", "Classic (Times New Roman)", "Times New Roman"),
    ("palab.ttf", "Book (Palatino)", "Palatino Linotype"),
    ("cambriab.ttf", "Formal (Cambria)", "Cambria"),
    ("consolab.ttf", "Code (Consolas)", "Consolas"),
    ("segoeprb.ttf", "Handwritten (Segoe Print)", "Segoe Print"),
    ("segoescb.ttf", "Script (Segoe Script)", "Segoe Script"),
    ("Inkfree.ttf", "Marker (Ink Free)", "Ink Free"),
    ("Gabriola.ttf", "Fancy (Gabriola)", "Gabriola"),
    ("mvboli.ttf", "Playful (MV Boli)", "MV Boli"),
    ("STENCIL.TTF", "Army (Stencil)", "Stencil"),
    ("SHOWG.TTF", "Show (Showcard Gothic)", "Showcard Gothic"),
    ("BAUHS93.TTF", "Retro (Bauhaus 93)", "Bauhaus 93"),
    ("BROADW.TTF", "Art deco (Broadway)", "Broadway"),
    ("JOKERMAN.TTF", "Party (Jokerman)", "Jokerman"),
    ("CHILLER.TTF", "Horror (Chiller)", "Chiller"),
    ("BRUSHSCI.TTF", "Brush (Brush Script)", "Brush Script MT"),
    ("FORTE.TTF", "Bold script (Forte)", "Forte"),
];
pub const STYLES: [&str; 7] = ["Outline", "On a box", "Plain", "Thick outline", "Shadow", "Glow", "Color box"];
const OUTLINE: usize = 0;
const BOX: usize = 1;
const THICK: usize = 3;
const SHADOW: usize = 4;
const GLOW: usize = 5;
const LABEL: usize = 6;
pub const MOTIONS: [&str; 5] = ["None", "Fade", "Slide up", "Slide in from the left", "Slide in from the right"];
const STILL: usize = 0;
const UP: usize = 2;
const LEFT: usize = 3;
const RIGHT: usize = 4;
/// How long the entry takes; the exit takes 70 % of it. Never more than a third of the text's time.
pub const LENGTHS: [(f64, &str); 5] =
    [(0.2, "Quick (0.2 s)"), (0.35, "Normal (0.35 s)"), (0.7, "Slow (0.7 s)"), (1.2, "Slower (1.2 s)"), (2., "Very slow (2 s)")];

fn fonts_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("Fonts")
}

/// The fonts of `FONTS` this computer has, as indexes.
pub fn shown_fonts() -> &'static [usize] {
    static SHOWN: OnceLock<Vec<usize>> = OnceLock::new();
    SHOWN.get_or_init(|| {
        let dir = fonts_dir();
        (0..FONTS.len()).filter(|&i| dir.join(FONTS[i].0).exists()).collect()
    })
}

#[derive(Clone, PartialEq, Debug)]
pub struct Text {
    pub id: u64,
    pub content: String,
    /// Its centre, 0 to 1 on the canvas.
    pub x: f32,
    pub y: f32,
    /// Indexes into the lists above.
    pub size: usize,
    pub color: usize,
    pub font: usize,
    pub style: usize,
    pub motion: usize,
    /// Index into `LENGTHS`.
    pub length: usize,
    /// Source time.
    pub start: f64,
    pub end: f64,
    /// Made from the speech; "Remove captions" takes these away.
    pub caption: bool,
    /// When each spoken word starts, source time (captions only).
    pub words: Vec<f64>,
    /// The spoken word is drawn in this colour (index into `COLORS`); `None`: plain.
    pub mark: Option<usize>,
    /// Which word of `content` is drawn in the `mark` colour.
    pub lit: Option<usize>,
}

impl Text {
    pub fn new(id: u64, start: f64, end: f64) -> Self {
        let content = "Your text".into();
        Self { id, content, x: 0.5, y: 0.8, size: 1, color: 0, font: 0, style: OUTLINE, motion: 1, length: 1, start, end, caption: false, words: vec![], mark: None, lit: None }
    }

    /// Everything the bitmap depends on is the same.
    pub fn looks_like(&self, o: &Text) -> bool {
        (&self.content, self.size, self.color, self.font, self.style, self.mark, self.lit)
            == (&o.content, o.size, o.color, o.font, o.style, o.mark, o.lit)
    }

    /// The spoken word is marked: it stands still and changes word by word.
    pub fn marked(&self) -> bool {
        self.mark.is_some() && !self.words.is_empty()
    }

    /// The word of `content` being said at source time `at`. When the text was changed and has
    /// another number of words, the place is kept in proportion.
    pub fn lit_at(&self, at: f64) -> Option<usize> {
        if !self.marked() {
            return None;
        }
        let i = self.words.iter().rposition(|w| *w <= at + 1e-6).unwrap_or(0);
        let n = self.content.split_whitespace().count();
        (n > 0).then(|| if n == self.words.len() { i } else { i * n / self.words.len() })
    }

    /// As it looks at source time `at`.
    pub fn at(&self, at: f64) -> Text {
        Text { lit: self.lit_at(at), ..self.clone() }
    }
}

/// Marked captions as one text per word said, each with its word lit: the export shows them one
/// after the other.
pub fn expand(texts: &[Text]) -> Vec<Text> {
    let mut out = vec![];
    for t in texts {
        if !t.marked() {
            out.push(t.clone());
            continue;
        }
        for (i, w) in t.words.iter().enumerate() {
            let a = if i == 0 { t.start } else { w.max(t.start) };
            let b = t.words.get(i + 1).map_or(t.end, |n| n.min(t.end));
            if b - a > 1e-3 {
                out.push(Text { start: a, end: b, motion: STILL, lit: t.lit_at(*w), ..t.clone() });
            }
        }
    }
    out
}

impl Text {

    pub fn empty(&self) -> bool {
        self.content.trim().is_empty()
    }
}

/// Maps source time to the export.
pub enum Spans {
    /// One frame, taken here.
    Still(f64),
    Moving { keep: Vec<(f64, f64)>, speed: f64 },
}

impl Spans {
    pub fn new(keep: &[(f64, f64)], speed: f64) -> Self {
        Spans::Moving { keep: keep.to_vec(), speed: speed.max(0.01) }
    }

    /// When the text is on screen, in export time. `None`: never.
    pub fn of(&self, t: &Text) -> Option<(f64, f64)> {
        match self {
            Spans::Still(at) => (t.start <= *at && *at <= t.end).then_some((0., f64::INFINITY)),
            Spans::Moving { .. } => {
                let (a, b) = (self.at(t.start), self.at(t.end));
                (b - a > 0.01).then_some((a, b))
            }
        }
    }

    fn at(&self, t: f64) -> f64 {
        match self {
            Spans::Still(_) => 0.,
            Spans::Moving { keep, speed } => {
                keep.iter().map(|&(a, b)| (t.min(b) - a).max(0.)).sum::<f64>() / speed
            }
        }
    }
}

/// Length of the entry and exit.
fn moves(t: &Text, a: f64, b: f64) -> (f64, f64) {
    let enter = LENGTHS.get(t.length).map_or(0.35, |l| l.0);
    (enter.min((b - a) / 3.), (enter * 0.7).min((b - a) / 3.))
}

/// Where the entry starts from, in short sides.
fn offset(motion: usize) -> (f64, f64) {
    match motion {
        UP => (0., 0.09),
        LEFT => (-0.2, 0.),
        RIGHT => (0.2, 0.),
        _ => (0., 0.),
    }
}

/// How a text looks at a moment: opacity and shift in short sides.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub opacity: f32,
    pub dx: f32,
    pub dy: f32,
}

pub const STANDING: Pose = Pose { opacity: 1., dx: 0., dy: 0. };

/// `None` when it is not on screen at source time `t`.
pub fn pose(text: &Text, spans: &Spans, t: f64) -> Option<Pose> {
    let (a, b) = spans.of(text)?;
    if matches!(spans, Spans::Still(_)) {
        return Some(STANDING);
    }
    if t < text.start || t > text.end {
        return None;
    }
    if text.motion == STILL || text.marked() {
        return Some(STANDING);
    }
    let now = spans.at(t);
    let (enter, leave) = moves(text, a, b);
    let p = ((now - a) / enter).clamp(0., 1.);
    let q = ((b - now) / leave).clamp(0., 1.);
    let (dx, dy) = offset(text.motion);
    let left = (1. - p).powi(3);
    Some(Pose { opacity: p.min(q) as f32, dx: (dx * left) as f32, dy: (dy * left) as f32 })
}

fn file_name(i: usize) -> String {
    format!("trimmify-text-{i}.png")
}

/// ffmpeg filters that put the texts on a canvas. They read the files of `write` from the
/// working directory, so no path has to be escaped.
pub fn filters(texts: &[Text], spans: &Spans, canvas: (u32, u32)) -> Vec<String> {
    let texts = &expand(texts);
    let short = canvas.0.min(canvas.1) as f64;
    let shown = texts.iter().enumerate().filter(|(_, t)| !t.empty());
    shown
        .filter_map(|(i, t)| {
            let (a, b) = spans.of(t)?;
            let (x, y) = (format!("main_w*{:.5}-overlay_w/2", t.x), format!("main_h*{:.5}-overlay_h/2", t.y));
            // A range of its own would be taken over by a picture that does not tell its own.
            let movie = format!("null[under{i}];movie={},format=rgba,setparams=range=unknown", file_name(i));
            let over = format!("[text{i}];[under{i}][text{i}]overlay=format=yuv420");
            if matches!(spans, Spans::Still(_)) {
                return Some(format!("{movie}{over}:x='{x}':y='{y}'"));
            }
            let when = format!("enable='gte(t,{a:.3})*lt(t,{b:.3})'");
            if t.motion == STILL {
                return Some(format!("{movie}{over}:x='{x}':y='{y}':{when}"));
            }
            // A stream of its own only while it is on screen.
            let frames = ((b - a) * 60.).ceil() as u64 + 1;
            let (enter, leave) = moves(t, a, b);
            let (dx, dy) = offset(t.motion);
            let slide = |v: f64| match v {
                0. => String::new(),
                v => format!("+({:.2})*pow(1-clip((t-{a:.3})/{enter:.3},0,1),3)", v * short),
            };
            Some(format!(
                "{movie},loop=loop={frames}:size=1:start=0,settb=1/6000,setpts='({a:.3}+N/60)/TB',\
                 fade=t=in:st={a:.3}:d={enter:.3}:alpha=1,fade=t=out:st={:.3}:d={leave:.3}:alpha=1\
                 {over}:x='{x}{}':y='{y}{}':{when}",
                b - leave,
                slide(dx),
                slide(dy),
            ))
        })
        .collect()
}

/// Draws the texts the filters above read, into a new folder.
pub fn write(texts: &[Text], canvas: (u32, u32)) -> Result<Option<PathBuf>, String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    if texts.iter().all(Text::empty) {
        return Ok(None);
    }
    let n = COUNT.fetch_add(1, Relaxed);
    let dir = std::env::temp_dir().join(format!("trimmify-{}-{n}", std::process::id()));
    write_into(texts, canvas, &dir).inspect_err(|_| _ = std::fs::remove_dir_all(&dir))?;
    Ok(Some(dir))
}

fn write_into(texts: &[Text], canvas: (u32, u32), dir: &Path) -> Result<(), String> {
    let texts = &expand(texts);
    let failed = |e: String| format!("Could not prepare the text: {e}");
    std::fs::create_dir_all(dir).map_err(|e| failed(e.to_string()))?;
    for (i, t) in texts.iter().enumerate().filter(|(_, t)| !t.empty()) {
        let image = draw(t, canvas).ok_or(failed("no font was found".into()))?;
        let file = std::fs::File::create(dir.join(file_name(i))).map_err(|e| failed(e.to_string()))?;
        // `save` would bring every other image format into the exe.
        let png = PngEncoder::new(std::io::BufWriter::new(file));
        let (w, h) = image.dimensions();
        png.write_image(&image, w, h, ExtendedColorType::Rgba8).map_err(|e| failed(e.to_string()))?;
    }
    Ok(())
}

fn load(name: &str) -> Option<FontVec> {
    FontVec::try_from_vec(std::fs::read(fonts_dir().join(name)).ok()?).ok()
}

/// The chosen font, then the ones that have what it lacks. Each is read the first time it is used.
fn faces(i: usize) -> impl Iterator<Item = &'static FontVec> {
    const SPARE: [&str; 2] = ["arialbd.ttf", "seguisym.ttf"];
    static ALL: [OnceLock<Option<FontVec>>; FONTS.len() + SPARE.len()] = [const { OnceLock::new() }; FONTS.len() + SPARE.len()];
    let get = |i: usize| {
        let name = FONTS.get(i).map(|f| f.0).or_else(|| SPARE.get(i - FONTS.len()).copied())?;
        ALL.get(i)?.get_or_init(|| load(name)).as_ref()
    };
    let spare = [0, FONTS.len(), FONTS.len() + 1];
    [i].into_iter().chain(spare).filter_map(get)
}

struct Glyph {
    face: &'static FontVec,
    id: GlyphId,
    scale: PxScale,
    x: f32,
}

struct Line {
    glyphs: Vec<Glyph>,
    width: f32,
}

/// Same em for every font; ab_glyph counts from the lowest to the highest point instead.
fn scale(face: &FontVec, em: f32) -> PxScale {
    PxScale::from(em * face.height_unscaled() / face.units_per_em().unwrap_or(1000.))
}

fn set(text: &str, font: usize, em: f32) -> Option<Line> {
    let mut line = Line { glyphs: vec![], width: 0. };
    let first = faces(font).next()?;
    for c in text.chars().filter(|c| !c.is_control()) {
        let face = faces(font).find(|f| f.glyph_id(c).0 != 0).unwrap_or(first);
        let (id, scale) = (face.glyph_id(c), scale(face, em));
        let f = face.as_scaled(scale);
        if let Some(last) = line.glyphs.last().filter(|l| std::ptr::eq(l.face, face)) {
            line.width += f.kern(last.id, id);
        }
        line.glyphs.push(Glyph { face, id, scale, x: line.width });
        line.width += f.h_advance(id);
    }
    Some(line)
}

/// Words onto lines no wider than `room`; a longer word is broken.
fn wrap(text: &str, font: usize, em: f32, room: f32) -> Option<Vec<String>> {
    let mut lines: Vec<String> = vec![];
    let fits = |s: &str| set(s, font, em).map(|l| l.width <= room);
    for word in text.split_whitespace() {
        if let Some(last) = lines.last_mut() {
            let joined = format!("{last} {word}");
            if fits(&joined)? {
                *last = joined;
                continue;
            }
        }
        lines.push(String::new());
        for c in word.chars() {
            let last = lines.last_mut().unwrap();
            last.push(c);
            if last.chars().count() > 1 && !fits(last)? {
                last.pop();
                lines.push(c.into());
            }
        }
    }
    Some(lines)
}

/// The text alone, for a canvas of this size. Straight alpha.
pub fn draw(t: &Text, canvas: (u32, u32)) -> Option<RgbaImage> {
    let short = canvas.0.min(canvas.1).max(1) as f32;
    let share = SIZES.get(t.size).map_or(0.07, |s| s.0);
    // Lines break at the same words at every size.
    let said = wrap(&t.content, t.font, share * 1000., canvas.0 as f32 / short * 900.)?;
    let em = share * short;
    let lines = said.iter().map(|l| set(l, t.font, em)).collect::<Option<Vec<_>>>()?;
    // For every letter that is not a space, whether it belongs to the lit word. Wrapping keeps
    // the letters in order, so they are counted through the lines.
    let lit: Vec<bool> = t
        .content
        .split_whitespace()
        .enumerate()
        .flat_map(|(i, w)| std::iter::repeat_n(Some(i) == t.lit, w.chars().filter(|c| !c.is_control()).count()))
        .collect();
    let main = faces(t.font).next()?;
    let main = main.as_scaled(scale(main, em));
    let (ascent, step) = (main.ascent(), main.height() * 1.02);

    let edge = match t.style {
        OUTLINE => em * 0.075,
        THICK => em * 0.15,
        _ => 0.,
    };
    // Shadow: down and right, soft. Glow: soft all round.
    let (drop, soft) = match t.style {
        SHADOW => (em * 0.06, em * 0.05),
        GLOW => (0., em * 0.16),
        _ => (0., 0.),
    };
    let (pad_x, pad_y) = match t.style {
        BOX | LABEL => (em * 0.35, em * 0.12),
        _ => {
            let p = edge.max(drop + 2. * soft) + 2.;
            (p, p)
        }
    };
    let widest = lines.iter().map(|l| l.width).fold(0., f32::max);
    let (w, h) = ((widest + 2. * pad_x).ceil() as usize, (step * lines.len() as f32 + 2. * pad_y).ceil() as usize);
    let (w, h) = (w.clamp(1, 8192), h.clamp(1, 8192));

    let mut ink = vec![0f32; w * h];
    // The ink of the lit word alone.
    let mut hot = vec![0f32; if t.lit.is_some() { w * h } else { 0 }];
    let mut letter = 0;
    for (n, (line, text)) in lines.iter().zip(&said).enumerate() {
        let x0 = (w as f32 - line.width) / 2.;
        let y0 = pad_y + ascent + step * n as f32;
        for (g, c) in line.glyphs.iter().zip(text.chars().filter(|c| !c.is_control())) {
            let is_lit = !c.is_whitespace() && lit.get(letter).copied().unwrap_or(false);
            letter += !c.is_whitespace() as usize;
            let placed = g.id.with_scale_and_position(g.scale, point(x0 + g.x, y0));
            let Some(shape) = g.face.outline_glyph(placed) else { continue };
            let b = shape.px_bounds();
            shape.draw(|x, y, c| {
                let (x, y) = (b.min.x as i64 + x as i64, b.min.y as i64 + y as i64);
                if x >= 0 && y >= 0 && x < w as i64 && y < h as i64 {
                    let i = y as usize * w + x as usize;
                    ink[i] = ink[i].max(c);
                    if is_lit {
                        hot[i] = hot[i].max(c);
                    }
                }
            });
        }
    }
    let around = match t.style {
        _ if edge > 0. => grown(&ink, w, h, edge),
        SHADOW => blur(&shifted(&ink, w, h, drop.round() as usize), w, h, soft).into_iter().map(|v| (v * 0.85).min(1.)).collect(),
        GLOW => blur(&ink, w, h, soft).into_iter().map(|v| (v * 1.4).min(0.85)).collect(),
        _ => vec![],
    };

    let color = COLORS.get(t.color).map_or([255; 3], |c| c.0).map(|v| v as f32);
    let light = color.iter().sum::<f32>() > 200.;
    let contrast = if light { [0f32; 3] } else { [255f32; 3] };
    // A glow takes the text's colour around a lighter middle, like neon; a colour box swaps text
    // and box.
    let (color, back) = match t.style {
        GLOW if light => (color.map(|c| c + (255. - c) * 0.6), color),
        GLOW => (color, [255f32; 3]),
        LABEL => (contrast, color),
        _ => (color, contrast),
    };
    // The lit word: the marked colour, or yellow when that is the text's own.
    let marked = match t.mark {
        Some(m) if m != t.color => COLORS.get(m).map_or([255, 221, 51], |c| c.0),
        _ => if t.color == 1 { COLORS[4].0 } else { COLORS[1].0 },
    }
    .map(|v| v as f32);
    let radius = em * 0.18;
    let mut out = RgbaImage::new(w as u32, h as u32);
    for (i, p) in out.pixels_mut().enumerate() {
        let behind = match t.style {
            OUTLINE | THICK | SHADOW | GLOW => around[i],
            BOX | LABEL => {
                // Distance from a rounded rectangle.
                let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let (hw, hh) = (w as f32 / 2., h as f32 / 2.);
                let (qx, qy) = ((x - hw).abs() - hw + radius, (y - hh).abs() - hh + radius);
                let d = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius;
                let full = if t.style == LABEL { 1. } else { 0.7 };
                full * (0.5 - d).clamp(0., 1.)
            }
            _ => 0.,
        };
        let front = ink[i].min(1.);
        let alpha = front + behind * (1. - front);
        if alpha <= 0. {
            continue;
        }
        // How much of the letter here is the lit word.
        let k = if hot.is_empty() || ink[i] <= 0. { 0. } else { (hot[i] / ink[i]).min(1.) };
        let face = |c: usize| color[c] + (marked[c] - color[c]) * k;
        let mix = |f: f32, b: f32| ((f * front + b * behind * (1. - front)) / alpha).round() as u8;
        *p = image::Rgba([mix(face(0), back[0]), mix(face(1), back[1]), mix(face(2), back[2]), (alpha * 255.).round() as u8]);
    }
    Some(out)
}

/// The ink moved down and right by `by` pixels.
fn shifted(ink: &[f32], w: usize, h: usize, by: usize) -> Vec<f32> {
    let mut out = vec![0f32; w * h];
    for y in by..h {
        for x in by..w {
            out[y * w + x] = ink[(y - by) * w + x - by];
        }
    }
    out
}

/// Soft edges: three box blurs of radius about `r / 2` make nearly a gaussian.
fn blur(ink: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let k = ((r / 2.).round() as usize).max(1);
    let mut a = ink.to_vec();
    let mut b = vec![0f32; w * h];
    for _ in 0..3 {
        for (len, stride, lines, step) in [(w, 1, h, w), (h, w, w, 1)] {
            for line in 0..lines {
                let at = |i: usize| line * step + i * stride;
                let mut sum = 0f32;
                // Running sum over [i - k, i + k], with nothing past the edges.
                for i in 0..k.min(len) {
                    sum += a[at(i)];
                }
                for i in 0..len {
                    if i + k < len {
                        sum += a[at(i + k)];
                    }
                    if i > k {
                        sum -= a[at(i - k - 1)];
                    }
                    b[at(i)] = sum / (2 * k + 1) as f32;
                }
            }
            std::mem::swap(&mut a, &mut b);
        }
    }
    a
}

/// The ink, thicker by `r` on every side.
fn grown(ink: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let mut steps: Vec<(i64, i64)> = vec![(0, 0)];
    for ring in [r, r * 0.5] {
        for i in 0..32 {
            let (sin, cos) = (i as f32 / 32. * std::f32::consts::TAU).sin_cos();
            steps.push(((cos * ring).round() as i64, (sin * ring).round() as i64));
        }
    }
    steps.sort();
    steps.dedup();
    let mut out = vec![0f32; w * h];
    for (dx, dy) in steps {
        for y in 0..h as i64 {
            let from = y - dy;
            if from < 0 || from >= h as i64 {
                continue;
            }
            let (x0, x1) = (dx.max(0), (w as i64 + dx).min(w as i64));
            if x1 <= x0 {
                continue;
            }
            let n = (x1 - x0) as usize;
            let a = (from * w as i64 + x0 - dx) as usize;
            let b = (y * w as i64 + x0) as usize;
            for (o, v) in out[b..b + n].iter_mut().zip(&ink[a..a + n]) {
                *o = o.max(*v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said() -> Text {
        let t = Text::new(1, 1., 3.);
        Text { content: "I don't play".into(), words: vec![1.1, 1.5, 2.2], mark: Some(1), ..t }
    }

    #[test]
    fn the_spoken_word() {
        let t = said();
        assert_eq!([0.5, 1.2, 1.5, 2.9].map(|at| t.lit_at(at)), [Some(0), Some(0), Some(1), Some(2)]);
        assert_eq!(Text { mark: None, ..said() }.lit_at(2.), None);
        // Changed by hand to two words: the place goes along.
        assert_eq!(Text { content: "No way".into(), ..said() }.lit_at(2.5), Some(1));
        let parts = expand(&[t.clone(), Text::new(2, 0., 1.)]);
        let spans: Vec<_> = parts.iter().map(|p| (p.start, p.end, p.lit)).collect();
        assert_eq!(spans, vec![(1., 1.5, Some(0)), (1.5, 2.2, Some(1)), (2.2, 3., Some(2)), (0., 1., None)]);
        assert!(parts[..3].iter().all(|p| p.motion == STILL));
        assert_eq!(pose(&t, &Spans::new(&[(0., 9.)], 1.), 1.05), Some(STANDING));
    }

    #[test]
    fn lit_word_in_its_colour() {
        let plain = draw(&said(), (1080, 1920)).unwrap();
        let lit = draw(&said().at(1.6), (1080, 1920)).unwrap();
        assert_eq!(plain.dimensions(), lit.dimensions());
        let yellow = |i: &RgbaImage| i.pixels().filter(|p| p[3] == 255 && p[0] > 230 && p[1] > 200 && p[2] < 90).count();
        assert_eq!(yellow(&plain), 0);
        assert!(yellow(&lit) > 200, "{}", yellow(&lit));
    }

    #[test]
    fn times_follow_the_cuts() {
        let keep = [(2., 4.), (6., 8.)];
        let s = Spans::new(&keep, 2.);
        let at = |a, b| s.of(&Text::new(1, a, b));
        assert_eq!(at(0., 10.), Some((0., 2.)));
        assert_eq!(at(3., 7.), Some((0.5, 1.5)));
        assert_eq!(at(4.5, 5.5), None);
        assert_eq!(at(5., 7.), Some((1., 1.5)));
        assert!(Spans::Still(3.).of(&Text::new(1, 2., 4.)).is_some());
        assert!(Spans::Still(5.).of(&Text::new(1, 2., 4.)).is_none());
    }

    #[test]
    fn poses() {
        let s = Spans::new(&[(0., 10.)], 1.);
        let t = Text { motion: UP, ..Text::new(1, 2., 5.) };
        assert_eq!(pose(&t, &s, 1.9), None);
        assert_eq!(pose(&t, &s, 2.), Some(Pose { opacity: 0., dx: 0., dy: 0.09 }));
        assert_eq!(pose(&t, &s, 3.5), Some(STANDING));
        assert_eq!(pose(&t, &s, 5.).unwrap().opacity, 0.);
        assert_eq!(pose(&Text { motion: STILL, ..t.clone() }, &s, 2.), Some(STANDING));
        // A slower entry: half way in after half its 1.2 s (on screen long enough not to be cut short).
        let slow = Text { length: 3, end: 8., ..t };
        let half = pose(&slow, &s, 2.6).unwrap().opacity;
        assert!((half - 0.5).abs() < 0.01, "{half}");
    }

    #[test]
    fn drawings() {
        let mut t = Text::new(1, 0., 1.);
        t.content = "Şğüİı çok uzun bir yazı, birkaç satıra bölünmesi gerekiyor ☺".into();
        for font in 0..FONTS.len() {
            for style in 0..STYLES.len() {
                let t = Text { font, style, ..t.clone() };
                let big = draw(&t, (1080, 1920)).unwrap();
                let small = draw(&t, (270, 480)).unwrap();
                assert!(big.width() <= 1080 && big.height() > 120, "{font} {style} {:?}", big.dimensions());
                // The same lines at a quarter of the size.
                let k = big.height() as f32 / small.height() as f32;
                assert!((3.5..4.5).contains(&k), "{font} {style} {k}");
                assert!(big.pixels().any(|p| p.0[3] == 255), "{font} {style}");
            }
        }
        assert!(Text { content: "  ".into(), ..t.clone() }.empty());
        t.content = "x".repeat(400);
        assert!(draw(&t, (320, 180)).unwrap().width() <= 320);
    }
}

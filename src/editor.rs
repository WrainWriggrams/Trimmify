//! Preview, timeline and playback. The export side lives in `panel.rs`.
use crate::{
    anim, auto, clipboard,
    compose::{self, Shape},
    crop::{Crop, CropPx, Grip},
    export::{self, Front, Job},
    ffmpeg::{self, MediaInfo},
    input::{InputEvent, TextInput},
    libav,
    motion::{self, Blur},
    naming::{self, Naming},
    panel::{STEPS, speed_of},
    player::{Playback, Preview, Sound},
    presets::{self, Fade, Fades, Quality, View},
    runner::Run,
    segments::{self, Timeline},
    settings::Settings,
    sound::{self, Fit, Gains, Source, Track},
    targets::{Clip, CropChange, Saved, Target},
    taskbar,
    text::{self, Pose, STANDING, Text},
    theme::{Look, Theme, button, card, glow, icon, icon_button, tip},
    upscale::Upscale,
    widgets::Slot,
};
use gpui::{prelude::FluentBuilder, *};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const REFUSED: &str = "ffmpeg refused the typed video filter: the preview leaves it out.";
/// Seconds a text is on screen at least.
const SHORTEST: f64 = 0.2;
const PEAKS: usize = 900;
const RATIOS: [(u32, u32); 3] = [(16, 9), (9, 16), (1, 1)];
/// Small pictures along the timeline.
const STRIP: usize = 32;
const RULER: f32 = 20.;
const FILM: f32 = 50.;
const WAVE: f32 = 34.;
/// Height of each sound track under the pictures, when there are several.
const LANE: f32 = 24.;
/// Width of the handles at both ends of what is kept.
const HANDLE: f32 = 10.;
/// How far below the top of its row a fade's dots are.
const DOT: f32 = 9.;

#[derive(Clone, Copy, PartialEq)]
pub enum Slide {
    Volume,
    Speed,
    Quality,
    /// Picture slider of "Custom" quality.
    Picture,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Quick,
    Video,
    Look,
    Sound,
    Text,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Scrub,
    Border(usize),
    /// The start (or end) of what is kept, and its border once there is one.
    Trim { head: bool, border: Option<usize> },
    Move { index: usize, grab: f64 },
    Crop { grip: Grip, start: Crop, from: Point<Pixels> },
    Slide(Slide),
    /// The volume of a sound track.
    Track(usize),
    /// A piece of an added sound file along the timeline, held `grab` seconds after its start.
    Sound { index: usize, clip: usize, grab: f64 },
    /// The start (or end) of a piece of a sound track.
    Edge { index: usize, clip: usize, start: bool },
    /// An end of a fade: of the sound or the picture, the fade in or out, its left end or its right.
    Fade { audio: bool, out: bool, left: bool },
    /// A text on the picture.
    Text { id: u64, start: (f32, f32), from: Point<Pixels> },
    /// A text's bar: an end of it, or all of it.
    Span { id: u64, end: Option<bool>, start: (f64, f64), from: f64 },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Encoder,
    Fps,
    Resolution,
    Extension,
    Naming,
    TextFont,
    TextMotion,
    TextStyle,
    TextLength,
    CustomSpeed,
    CustomSound,
    CustomMost,
    CaptionModel,
    CaptionLanguage,
    CaptionMark,
}

pub struct Inputs {
    pub name: Entity<TextInput>,
    pub size: Entity<TextInput>,
    pub speed: Entity<TextInput>,
    pub args: Entity<TextInput>,
    pub video: Entity<TextInput>,
    pub audio: Entity<TextInput>,
    pub terminal: Entity<TextInput>,
    pub text: Entity<TextInput>,
    /// Highest bit rate of Custom quality, own value in Mb/s.
    pub most: Entity<TextInput>,
}

pub enum EditorEvent {
    Close,
}

pub struct Editor {
    pub focus: FocusHandle,
    pub path: PathBuf,
    pub info: Option<MediaInfo>,
    pub load_error: Option<String>,
    pub timeline: Timeline,
    pub playhead: f64,
    playing: Option<Playback>,
    resume: bool,
    frame: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    scrub_busy: bool,
    scrub_next: Option<f64>,
    /// Loudness along each track, and those still being read.
    waves: HashMap<Source, Arc<Vec<f32>>>,
    waving: HashSet<Source>,
    /// Pictures at even distances, as they come in.
    strip: Vec<Option<Arc<RenderImage>>>,
    crop_on: bool,
    /// The frame is being drawn on the whole picture. Otherwise what it keeps is shown.
    crop_edit: bool,
    crop: Crop,
    ratio: Option<(u32, u32)>,
    pub drag: Option<Drag>,
    timeline_box: Rc<Cell<Bounds<Pixels>>>,
    video_box: Rc<Cell<Bounds<Pixels>>>,
    /// The area the video is centred in.
    stage: Rc<Cell<Bounds<Pixels>>>,
    /// The crop corner under the mouse.
    corner: Option<Grip>,
    pub texts: Vec<Text>,
    pub picked: Option<u64>,
    /// The last picked one, for the panel to close with.
    pub last_picked: Option<Text>,
    /// Their bitmaps, for this size of picture.
    art: HashMap<u64, (Text, (u32, u32), Arc<RenderImage>)>,
    pub(crate) text_count: u64,
    /// Size of the video on screen in real pixels, set while drawing.
    screen: Rc<Cell<(u32, u32)>>,
    /// What the preview shows now: size and effects.
    look: Preview,
    refit: Option<Task<()>>,
    /// Replaces `playing` as soon as its first frame is there.
    upcoming: Option<Playback>,
    /// The last typed video filter ffmpeg refused.
    bad_filter: String,
    divide: u32,
    /// Held: the picture and sound without effects.
    before: bool,
    /// The picture with them, to come back at once.
    after: Option<(f64, Arc<RenderImage>)>,
    /// The last "Make it for" pick and the options right after it.
    pub target: Option<(Target, crate::settings::Options)>,
    /// Where the sliders are, by `Slide`.
    pub slots: [Slot; 4],
    hover: Option<f64>,
    volume: Arc<AtomicU32>,
    /// What it was before the sound was turned off.
    loud: f32,
    /// The video's own sound tracks, then added sound files.
    pub tracks: Vec<Track>,
    /// Their volumes, read by the preview while it plays (0 when off).
    gains: Arc<Gains>,
    /// Where their volume sliders are.
    pub track_slots: Vec<Slot>,
    /// The Tracks and Audio effects groups are open.
    /// The piece of a sound track picked on the timeline: track and piece.
    pub picked_clip: Option<(usize, usize)>,
    /// The sound row under the mouse.
    hover_row: Option<usize>,
    /// The tracks before each change, with how many timeline changes could be undone then.
    sound_undo: Vec<(usize, Vec<Track>)>,
    sound_redo: Vec<(usize, Vec<Track>)>,
    /// Counts plays and pauses, for the sign over the picture.
    flips: usize,
    pub tab: Tab,
    pub last_tab: Tab,
    panel_open: bool,
    pub keys_open: bool,
    /// The TikTok reminder, shown on Export while the patch is on.
    pub tiktok_ask: bool,
    pub keys_closed: Option<Instant>,
    /// What `saves_as` was asked for, its answer, and when.
    next_name: RefCell<(String, String, Instant)>,

    pub menu: Option<Menu>,
    /// A press outside just closed this menu; the same press must not reopen it.
    pub menu_closed: Option<(Menu, Instant)>,
    pub disabled: HashSet<String>,
    pub show_logs: bool,
    pub inputs: Inputs,
    /// "Type my own" fields shown: ffmpeg arguments, video filters, audio filters.
    pub custom: [bool; 3],
    pub run: Option<Run>,
    /// (is_error, text)
    pub notice: Option<(bool, String)>,
    /// The last one, to go away with.
    pub last_notice: Option<(bool, String)>,
    pub log_scroll: ScrollHandle,
    pub panel_scroll: ScrollHandle,
    /// Number of cuts made and where the last one is, for its flash.
    cuts: usize,
    cut_at: f64,
    pub terminal: Option<Run>,
    pub terminal_open: bool,
    pub terminal_scroll: ScrollHandle,
    /// J: playing backwards, by showing frames further and further back.
    reverse: bool,
    /// The running export is "Save frame", not a video.
    frame_run: bool,
    /// Other videos still to export with these settings, how many were picked, and how many failed.
    batch: Vec<PathBuf>,
    pub batch_total: usize,
    batch_failed: usize,
    /// Listening for silence or looking for scene changes.
    pub finding: bool,
    pub estimate: crate::estimate::State,
    /// "My own" is picked for the highest bit rate.
    pub most_own: bool,
    pub captions: crate::captions::State,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Drop for Editor {
    fn drop(&mut self) {
        libav::release(&self.path);
    }
}

impl Editor {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Exports with text run in another folder.
        let path = std::path::absolute(&path).unwrap_or(path);
        libav::keep(&path);
        let o = cx.global::<Settings>().options.clone();
        let volume = cx.global::<Settings>().volume.clamp(0., 1.);
        let mut field = |text: String, hint: &'static str| cx.new(|cx| TextInput::new(text, hint, cx));
        let inputs = Inputs {
            name: field(o.output_name.clone(), "output"),
            size: field(export::num(o.size_mb), "10"),
            speed: field(export::num(o.speed), "1"),
            args: field(o.extra_args.clone(), "-preset p4"),
            video: field(o.extra_video.clone(), "transpose=1,hflip"),
            audio: field(o.extra_audio.clone(), "volume=2.0"),
            terminal: field(String::new(), "-h encoder=libx264"),
            text: field(String::new(), "Your text"),
            most: field(o.custom.most_mbps.map_or("30".into(), |m| m.to_string()), "30"),
        };
        let mut subs = vec![];
        for i in [&inputs.name, &inputs.size, &inputs.speed, &inputs.args, &inputs.video, &inputs.audio, &inputs.most] {
            subs.push(cx.subscribe(i, |this, _, e: &InputEvent, cx| {
                if let InputEvent::Changed = e {
                    this.read_inputs(cx);
                }
            }));
        }
        subs.push(cx.subscribe(&inputs.terminal, |this, _, e: &InputEvent, cx| {
            if let InputEvent::Submitted = e {
                this.run_terminal(cx);
            }
        }));
        subs.push(cx.subscribe_in(&inputs.text, window, |this, input, e: &InputEvent, window, cx| match e {
            InputEvent::Changed => {
                let content = input.read(cx).text().to_string();
                this.change_text(cx, |t| t.content = content);
            }
            InputEvent::Submitted => window.focus(&this.focus),
        }));
        // A key held while the window loses focus never comes up.
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.compare(false, cx);
            }
        }));
        // Known by the time it is asked for.
        std::thread::spawn(motion::natural);
        std::thread::spawn(|| Upscale::Natural.possible());
        let focus = cx.focus_handle();
        window.focus(&focus);
        cx.on_release(|this, cx| {
            let art = this.art.drain().map(|(_, a)| a.2);
            let strip = this.strip.drain(..).flatten();
            for image in this.frame.take().into_iter().chain(this.retired.drain(..)).chain(art).chain(strip) {
                cx.drop_image(image, None);
            }
        })
        .detach();

        Self::watch_size(cx);
        let file = path.clone();
        cx.spawn(async move |this, cx| {
            let probed = cx
                .background_executor()
                .spawn(async move {
                    let info = ffmpeg::probe(&file)?;
                    // Medal keeps the names of the tracks in its own database.
                    let names = if info.sounds.len() > 1 { sound::medal_names(&file) } else { vec![] };
                    Ok::<_, String>((info, names))
                })
                .await;
            this.update(cx, |this, cx| {
                match probed {
                    Ok((info, names)) => {
                        this.tracks = sound::inside(&info, &names);
                        this.loaded(info, cx);
                    }
                    Err(e) => this.load_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();

        Self {
            focus,
            path,
            info: None,
            load_error: None,
            timeline: Timeline::new(0.),
            playhead: 0.,
            playing: None,
            resume: false,
            frame: None,
            retired: vec![],
            scrub_busy: false,
            scrub_next: None,
            waves: HashMap::new(),
            waving: HashSet::new(),
            strip: vec![None; STRIP],
            crop_on: false,
            crop_edit: false,
            crop: Crop::default(),
            ratio: None,
            drag: None,
            timeline_box: Default::default(),
            video_box: Default::default(),
            stage: Default::default(),
            corner: None,
            texts: vec![],
            picked: None,
            last_picked: None,
            art: HashMap::new(),
            text_count: 0,
            screen: Default::default(),
            look: Preview::default(),
            refit: None,
            upcoming: None,
            bad_filter: String::new(),
            divide: 1,
            before: false,
            after: None,
            target: None,
            slots: Default::default(),
            hover: None,
            volume: Arc::new(AtomicU32::new(volume.to_bits())),
            loud: if volume > 0. { volume } else { 1. },
            tracks: vec![],
            gains: Arc::new(Gains::default()),
            track_slots: (0..sound::MOST).map(|_| Slot::default()).collect(),
            picked_clip: None,
            hover_row: None,
            sound_undo: vec![],
            sound_redo: vec![],
            flips: 0,
            tab: Tab::Quick,
            last_tab: Tab::Quick,
            panel_open: true,
            keys_open: false,
            tiktok_ask: false,
            keys_closed: None,
            next_name: RefCell::new((String::new(), String::new(), Instant::now())),
            menu: None,
            menu_closed: None,
            disabled: HashSet::new(),
            show_logs: false,
            inputs,
            custom: [&o.extra_args, &o.extra_video, &o.extra_audio].map(|t| !t.trim().is_empty()),
            run: None,
            notice: None,
            last_notice: None,
            log_scroll: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            cuts: 0,
            cut_at: 0.,
            terminal: None,
            terminal_open: false,
            terminal_scroll: ScrollHandle::new(),
            reverse: false,
            frame_run: false,
            batch: vec![],
            batch_total: 0,
            batch_failed: 0,
            finding: false,
            estimate: Default::default(),
            most_own: o.custom.most_mbps.is_some_and(|m| !crate::presets::MOST_MBPS.contains(&Some(m))),
            captions: Default::default(),
            _subs: subs,
        }
    }

    fn loaded(&mut self, info: MediaInfo, cx: &mut Context<Self>) {
        self.timeline = Timeline::new(info.duration);
        self.load_strip(&info, cx);
        self.info = Some(info);
        self.scrub(0., cx);
        self.load_waves(cx);
    }

    /// Reads the loudness of the tracks that are shown and not read yet.
    fn load_waves(&mut self, cx: &mut Context<Self>) {
        for t in self.tracks.iter().filter(|t| t.on || t.is_file()) {
            if self.waves.contains_key(&t.source) || !self.waving.insert(t.source.clone()) {
                continue;
            }
            let (path, stream) = match &t.source {
                Source::Inside(n) => (self.path.clone(), *n),
                Source::File(p) => (p.clone(), 0),
            };
            let (source, length) = (t.source.clone(), t.length);
            // About twenty a second, so a short song is as sharp as the video's own sound.
            let buckets = ((length * 20.) as usize).clamp(PEAKS, 8000);
            cx.spawn(async move |this, cx| {
                let peaks = cx
                    .background_executor()
                    .spawn(async move { ffmpeg::waveform(&path, stream, length, buckets) })
                    .await;
                this.update(cx, |this, cx| {
                    this.waving.remove(&source);
                    this.waves.insert(source, Arc::new(peaks));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Tracks shown along the timeline: those heard, and every added file.
    fn lanes(&self) -> Vec<usize> {
        self.tracks.iter().enumerate().filter(|(_, t)| t.on || t.is_file()).map(|(i, _)| i).collect()
    }

    fn lane_height(&self) -> f32 {
        match self.lanes().len() {
            0 | 1 => WAVE,
            n if n > 5 => 18.,
            _ => LANE,
        }
    }

    /// Room under the pictures.
    fn wave_height(&self) -> f32 {
        (self.lane_height() * self.lanes().len() as f32).max(WAVE)
    }

    /// One after the other, coarse first, so the whole length shows something early on.
    fn load_strip(&self, info: &MediaInfo, cx: &mut Context<Self>) {
        let h = 100u32;
        let w = ((h as f32 * info.aspect()).round() as u32 & !1).clamp(2, 400);
        // Exact pictures of long videos would keep the processor busy for minutes.
        let (d, near) = (info.duration, info.duration > 30.);
        let mut order: Vec<usize> = (0..STRIP).collect();
        order.sort_by_key(|i| (*i as u32).reverse_bits());
        let file = self.path.clone();
        cx.spawn(async move |this, cx| {
            for i in order {
                let at = d * (i as f64 + 0.5) / STRIP as f64;
                let file = file.clone();
                let got = cx.background_executor().spawn(async move { ffmpeg::small(&file, at, w, h, near) }).await;
                let image = got.map(|f| Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(f, 1))));
                let go_on = this.update(cx, |this, cx| {
                    this.strip[i] = image;
                    cx.notify();
                });
                if go_on.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.last_tab = std::mem::replace(&mut self.tab, tab);
            self.menu = None;
            self.panel_scroll = ScrollHandle::new();
        }
        cx.notify();
    }

    pub fn set_speed(&mut self, speed: f64, save: bool, cx: &mut Context<Self>) {
        self.inputs.speed.clone().update(cx, |i, cx| i.set_text(export::num(speed), cx));
        cx.global_mut::<Settings>().options.speed = speed;
        if save {
            cx.global::<Settings>().save();
        }
        cx.notify();
    }

    /// The mouse is at `x` on this slider.
    pub fn slide(&mut self, which: Slide, x: Pixels, cx: &mut Context<Self>) {
        let b = self.slots[which as usize].get();
        let at = ((x - b.left()) / b.size.width.max(px(1.))).clamp(0., 1.);
        match which {
            Slide::Volume => self.volume.store(at.to_bits(), Relaxed),
            Slide::Speed => self.set_speed(speed_of(at), false, cx),
            Slide::Quality => {
                let step = (at * (STEPS.len() - 1) as f32).round() as usize;
                cx.global_mut::<Settings>().options.quality = STEPS[step];
            }
            Slide::Picture => cx.global_mut::<Settings>().options.custom.picture = (at * 100.).round() as u32,
        }
        cx.notify();
    }

    fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.volume.store(v.to_bits(), Relaxed);
        self.options(cx, |s| s.volume = v);
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let v = f32::from_bits(self.volume.load(Relaxed));
        if v > 0. {
            self.loud = v;
        }
        self.set_volume(if v > 0. { 0. } else { self.loud }, cx);
    }

    /// The mouse is at `x` on the volume slider of track `i`.
    pub fn slide_track(&mut self, i: usize, x: Pixels) {
        let Some(b) = self.track_slots.get(i).map(|s| s.get()) else { return };
        let at = ((x - b.left()) / b.size.width.max(px(1.))).clamp(0., 1.);
        // Sticks to 100%.
        let v = if (at - 0.5).abs() < 0.025 { 1. } else { (at * sound::LOUDEST * 100.).round() / 100. };
        if let Some(t) = self.tracks.get_mut(i) {
            t.volume = v;
            self.gains.set(i, v);
        }
    }

    pub fn toggle_track(&mut self, i: usize, cx: &mut Context<Self>) {
        self.sound_checkpoint();
        match self.tracks.get(i).map(|t| t.on) {
            Some(true) => self.tracks[i].on = false,
            Some(false) => sound::turn_on(&mut self.tracks, i),
            None => {}
        }
        self.load_waves(cx);
        cx.notify();
    }

    pub fn set_fit(&mut self, i: usize, fit: Fit, cx: &mut Context<Self>) {
        self.sound_checkpoint();
        if let Some(t) = self.tracks.get_mut(i) {
            t.fit = fit;
        }
        cx.notify();
    }

    pub fn remove_track(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.tracks.len() {
            self.sound_checkpoint();
            self.tracks.remove(i);
        }
        self.tracks_changed(cx);
    }

    /// Call before the tracks change, so it can be undone.
    pub fn sound_checkpoint(&mut self) {
        self.sound_undo.push((self.timeline.depth(), self.tracks.clone()));
        self.sound_redo.clear();
    }

    /// A drag that changed nothing leaves nothing to undo.
    fn discard_sound_noop(&mut self) {
        if self.sound_undo.last().is_some_and(|(_, t)| *t == self.tracks) {
            self.sound_undo.pop();
        }
    }

    /// Volumes follow their tracks to new places; a picked piece that is gone is let go.
    fn tracks_changed(&mut self, cx: &mut Context<Self>) {
        for (k, t) in self.tracks.iter().enumerate() {
            self.gains.set(k, t.volume);
        }
        if let Some((i, c)) = self.picked_clip
            && self.tracks.get(i).is_none_or(|t| c >= t.clips.len())
        {
            self.picked_clip = None;
        }
        self.load_waves(cx);
        cx.notify();
    }

    /// The newest change, of the timeline or of the tracks, goes first.
    fn undo(&mut self, cx: &mut Context<Self>) {
        let depth = self.timeline.depth();
        match self.sound_undo.pop_if(|(at, _)| *at >= depth) {
            Some((at, before)) => {
                self.sound_redo.push((at, std::mem::replace(&mut self.tracks, before)));
                self.tracks_changed(cx);
            }
            None => _ = self.timeline.undo(),
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        let depth = self.timeline.depth();
        match self.sound_redo.pop_if(|(at, _)| *at == depth) {
            Some((at, after)) => {
                self.sound_undo.push((at, std::mem::replace(&mut self.tracks, after)));
                self.tracks_changed(cx);
            }
            None => _ = self.timeline.redo(),
        }
    }

    fn can_undo(&self) -> bool {
        self.timeline.can_undo() || !self.sound_undo.is_empty()
    }

    fn can_redo(&self) -> bool {
        self.timeline.can_redo() || self.sound_redo.last().is_some_and(|(at, _)| *at == self.timeline.depth())
    }

    fn keep_speed(&self, cx: &App) -> (Vec<(f64, f64)>, f64) {
        (self.timeline.kept(), preview_speed(&cx.global::<Settings>().options))
    }

    /// Cuts the piece of track `i` that plays at source time `t` in two.
    fn split_clip(&mut self, i: usize, t: f64, cx: &mut Context<Self>) -> bool {
        let (keep, speed) = self.keep_speed(cx);
        let Some(mut next) = self.tracks.get(i).cloned() else { return false };
        let before = next.clips.len();
        if !next.split(&keep, speed, t) {
            return false;
        }
        // The new piece comes right after the one that was cut.
        let cut = next.clips.iter().position(|c| c.at == t).unwrap_or(before);
        self.sound_checkpoint();
        self.tracks[i] = next;
        if let Some((k, c)) = self.picked_clip
            && k == i
            && c >= cut
        {
            self.picked_clip = Some((k, c + 1));
        }
        (self.cuts, self.cut_at) = (self.cuts + 1, t);
        self.tracks_changed(cx);
        true
    }

    /// Takes a piece away. A file with nothing left goes too.
    pub fn delete_clip(&mut self, i: usize, c: usize, cx: &mut Context<Self>) {
        if self.tracks.get(i).is_none_or(|t| c >= t.clips.len()) {
            return;
        }
        self.sound_checkpoint();
        self.tracks[i].clips.remove(c);
        if self.tracks[i].is_file() && self.tracks[i].clips.is_empty() {
            self.tracks.remove(i);
        }
        self.picked_clip = None;
        self.tracks_changed(cx);
    }

    /// Track and piece at a point of the sound rows, and which end of it is under the point, if one.
    fn clip_hit(&self, p: Point<Pixels>, cx: &App) -> Option<(usize, usize, Option<bool>)> {
        let b = self.timeline_box.get();
        let row = ((p.y - b.top() - px(RULER + FILM)) / px(self.lane_height())).floor();
        let i = *self.lanes().get((row >= 0.).then_some(row as usize)?)?;
        let (keep, speed) = self.keep_speed(cx);
        let d = self.duration().max(0.001);
        let x_of = |s: f64| b.left() + b.size.width * (s / d) as f32;
        let t = &self.tracks[i];
        // The last one is drawn on top.
        t.clips.iter().enumerate().rev().find_map(|(c, clip)| {
            let (a, z) = t.span(clip, &keep, speed, d);
            let (xa, xz) = (x_of(a), x_of(z));
            if p.x < xa - px(3.) || p.x > xz + px(3.) {
                return None;
            }
            let grip = px(7.).min((xz - xa) / 3.);
            let end = match () {
                _ if p.x <= xa + grip => Some(true),
                _ if p.x >= xz - grip => Some(false),
                _ => None,
            };
            Some((i, c, end))
        })
    }

    /// Times a moved or trimmed piece sticks to: the playhead, the ends of what is kept, and the
    /// other pieces of its track.
    fn sticks(&self, i: usize, skip: usize, cx: &App) -> Vec<f64> {
        let (keep, speed) = self.keep_speed(cx);
        let mut all = vec![self.playhead];
        all.extend(self.ends());
        if let Some(t) = self.tracks.get(i) {
            for (_, clip) in t.clips.iter().enumerate().filter(|(c, _)| *c != skip) {
                let (a, z) = t.span(clip, &keep, speed, self.duration());
                all.extend([a, z]);
            }
        }
        all
    }

    /// How close in seconds is close enough to stick.
    fn near(&self) -> f64 {
        8. / f32::from(self.timeline_box.get().size.width).max(1.) as f64 * self.duration()
    }

    /// Seconds of the result.
    pub fn result_length(&self, cx: &App) -> f64 {
        let (keep, speed) = self.keep_speed(cx);
        sound::out_at(&keep, speed, f64::INFINITY)
    }

    /// Where a point of the result is on the timeline.
    pub fn timeline_at(&self, out: f64, cx: &App) -> f64 {
        let (keep, speed) = self.keep_speed(cx);
        sound::source_at(&keep, speed, out)
    }

    /// The ends of the fades that are on: of the sound or the picture, in or out, the left end or the
    /// right, and where on the timeline.
    fn fade_dots(&self, cx: &App) -> Vec<(bool, bool, bool, f64)> {
        let o = &cx.global::<Settings>().options;
        if export::kind(&o.output_ext) == export::Kind::Image || self.info.is_none() {
            return vec![];
        }
        let total = self.result_length(cx);
        let mut dots = vec![];
        for (audio, on, times) in [(false, &o.video_fx, o.video_fades), (true, &o.audio_fx, o.audio_fades)] {
            for (k, id) in ["fade-in", "fade-out"].into_iter().enumerate() {
                if on.iter().any(|x| x == id) {
                    let (a, z) = times[k].span(k == 1, total);
                    dots.push((audio, k == 1, true, self.timeline_at(a, cx)));
                    dots.push((audio, k == 1, false, self.timeline_at(z, cx)));
                }
            }
        }
        dots
    }

    /// The fade end under a point, the nearest one.
    fn fade_hit(&self, p: Point<Pixels>, cx: &App) -> Option<(bool, bool, bool)> {
        let b = self.timeline_box.get();
        let d = self.duration().max(0.001);
        let away = |(audio, _, _, s): &(bool, bool, bool, f64)| {
            let x = b.left() + b.size.width * (s / d) as f32;
            let y = b.top() + px(RULER + DOT + if *audio { FILM } else { 0. });
            ((p.x - x).abs() < px(8.) && (p.y - y).abs() < px(9.)).then(|| f32::from((p.x - x).abs()))
        };
        let dots = self.fade_dots(cx);
        let near = dots.iter().filter_map(|x| away(x).map(|v| (v, *x)));
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, (audio, out, left, _))| (audio, out, left))
    }

    /// The fades of the sound or the picture.
    fn fade_times(o: &mut crate::settings::Options, audio: bool) -> &mut [Fade; 2] {
        if audio { &mut o.audio_fades } else { &mut o.video_fades }
    }

    /// Fade `k` (0 in, 1 out) lasts `len` seconds; the end it belongs to stays.
    pub fn set_fade_len(&mut self, audio: bool, k: usize, len: f64, cx: &mut Context<Self>) {
        self.options(cx, |s| Self::fade_times(&mut s.options, audio)[k].len = len);
    }

    /// A fade in starts at the playhead, a fade out ends there.
    pub fn fade_to_playhead(&mut self, audio: bool, k: usize, cx: &mut Context<Self>) {
        let (keep, speed) = self.keep_speed(cx);
        let (at, total) = (sound::out_at(&keep, speed, self.playhead), self.result_length(cx));
        self.options(cx, |s| {
            let f = &mut Self::fade_times(&mut s.options, audio)[k];
            f.gap = if k == 0 { at } else { (total - at).max(0.) };
        });
    }

    pub fn reset_fade(&mut self, audio: bool, k: usize, cx: &mut Context<Self>) {
        self.options(cx, |s| Self::fade_times(&mut s.options, audio)[k] = Fade::default());
    }

    /// Ask for sound files to lay over the video.
    pub fn browse_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.add_sounds(paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Adds the files that have sound, as tracks that start with the result.
    pub fn add_sounds(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for path in paths {
                let p = path.clone();
                let probed = cx.background_executor().spawn(async move { ffmpeg::probe_sound(&p) }).await;
                let go_on = this.update(cx, |this, cx| {
                    match probed {
                        Err(e) => this.notice = Some((true, format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy()))),
                        Ok(_) if this.tracks.len() >= sound::MOST => {
                            this.notice = Some((true, format!("{} tracks at most.", sound::MOST)))
                        }
                        Ok(length) => {
                            this.gains.set(this.tracks.len(), 1.);
                            // Where the kept part starts, so it is heard from the first moment.
                            let at = this.timeline.kept().first().map_or(0., |k| k.0);
                            this.sound_checkpoint();
                            this.tracks.push(Track::file_at(path, length, at));
                            this.options(cx, |s| s.sound_open[0] = true);
                            this.show_tab(Tab::Sound, cx);
                            this.load_waves(cx);
                        }
                    }
                    cx.notify();
                });
                if go_on.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Pick a text from the list and show it.
    pub fn go_to_text(&mut self, id: u64, cx: &mut Context<Self>) {
        self.finish_crop();
        self.pick(Some(id), cx);
        if let Some((a, b)) = self.picked_text().map(|t| (t.start, t.end))
            && !(a..b).contains(&self.playhead)
        {
            self.pause();
            self.scrub((a + 0.5).min((a + b) / 2.), cx);
        }
    }

    pub fn options<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings) -> R) -> R {
        let r = f(cx.global_mut::<Settings>());
        cx.global::<Settings>().save();
        cx.notify();
        r
    }

    /// Show or hide one "Type my own" field. Hiding it also clears it, so nothing hidden is exported.
    pub fn toggle_custom(&mut self, which: usize, cx: &mut Context<Self>) {
        self.custom[which] = !self.custom[which];
        if !self.custom[which] {
            let input = [&self.inputs.args, &self.inputs.video, &self.inputs.audio][which].clone();
            input.update(cx, |i, cx| i.set_text("", cx));
            self.read_inputs(cx);
        }
        cx.notify();
    }

    fn read_inputs(&mut self, cx: &mut Context<Self>) {
        let text = |i: &Entity<TextInput>, cx: &App| i.read(cx).text().to_string();
        let number = |s: String| s.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v > 0.);
        let name = text(&self.inputs.name, cx);
        let size = number(text(&self.inputs.size, cx));
        let speed = number(text(&self.inputs.speed, cx));
        let args = text(&self.inputs.args, cx);
        let video = text(&self.inputs.video, cx);
        let audio = text(&self.inputs.audio, cx);
        let most = self.typed_most(cx).filter(|_| self.most_own);
        self.options(cx, |s| {
            let o = &mut s.options;
            o.output_name = name;
            o.extra_args = args;
            o.extra_video = video;
            o.extra_audio = audio;
            o.size_mb = size.unwrap_or(o.size_mb);
            o.speed = speed.unwrap_or(o.speed);
            if most.is_some() {
                o.custom.most_mbps = most;
            }
        });
    }

    /// The typed highest bit rate, in whole Mb/s.
    pub fn typed_most(&self, cx: &App) -> Option<u32> {
        let v = self.inputs.most.read(cx).text().trim().replace(',', ".").parse::<f64>().ok()?;
        (v >= 1.).then(|| v.round().min(2000.) as u32)
    }

    // ---- frames ----

    fn show(&mut self, frame: image::Frame) {
        let img = Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(frame, 1)));
        if let Some(old) = self.frame.replace(img) {
            self.retired.push(old);
        }
    }

    /// Show the frame at `t`. While one is being decoded only the newest request is kept.
    fn scrub(&mut self, t: f64, cx: &mut Context<Self>) {
        let Some(info) = &self.info else { return };
        let t = t.clamp(0., info.duration);
        self.playhead = t;
        cx.notify();
        if self.scrub_busy {
            self.scrub_next = Some(t);
            return;
        }
        self.scrub_busy = true;
        let look = self.wanted_look(cx);
        let Some(info) = &self.info else { return };
        // The very last instant has no frame of its own.
        let at = t.min(info.duration - 1.5 / info.fps).max(0.);
        let file = self.path.clone();
        let custom = cx.global::<Settings>().options.extra_video.trim().to_string();
        // Too slow to follow the mouse: it comes when the mouse lets go.
        let moving = matches!(self.drag, Some(Drag::Scrub));
        let blurred = (look.blur != Blur::Off && !moving).then(|| look.still(info.fps, at));
        cx.spawn(async move |this, cx| {
            let ((w, h), filters) = (look.size, look.video.clone());
            let frame = cx
                .background_executor()
                .spawn(async move {
                    let blurred = blurred.and_then(|(from, f)| ffmpeg::grab(&file, from, w, h, &f));
                    blurred.or_else(|| ffmpeg::grab(&file, at, w, h, &filters))
                })
                .await;
            this.update(cx, |this, cx| {
                this.scrub_busy = false;
                match frame {
                    Some(f) if this.playing.is_none() => this.show(f),
                    None if !custom.is_empty() && this.bad_filter != custom => {
                        // Show the picture without it, and say why.
                        this.bad_filter = custom;
                        this.notice = Some((true, REFUSED.into()));
                        this.scrub_next.get_or_insert(t);
                    }
                    _ => {}
                }
                if let Some(t) = this.scrub_next.take()
                    && this.playing.is_none()
                {
                    this.scrub(t, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turning and mirroring are left out while cropping: the crop is made on the original picture.
    fn shows_geometry(&self) -> bool {
        !self.crop_edit
    }

    fn shape(&self, cx: &App) -> Option<Shape> {
        let i = self.info.as_ref()?;
        Some(compose::shape(&cx.global::<Settings>().options, (i.width, i.height), self.crop_px()))
    }

    pub fn canvas(&self, cx: &App) -> Option<(u32, u32)> {
        self.shape(cx).map(|s| s.canvas)
    }

    /// Width and height as shown: the whole picture while cropping, the result otherwise.
    fn shown_size(&self, cx: &App) -> Option<(u32, u32)> {
        let i = self.info.as_ref()?;
        let s = self.shape(cx)?;
        Some(match s.frame {
            _ if self.crop_edit => (i.width, i.height),
            Some(_) => s.canvas,
            None => s.picture,
        })
    }

    /// One decoded pixel per screen pixel, so nothing is stretched. Never above the source.
    fn preview_size(&self, cx: &App) -> (u32, u32) {
        let Some((sw, sh)) = self.shown_size(cx) else { return (2, 2) };
        let (w, h) = self.screen.get();
        if w == 0 || h == 0 {
            let k = (960. / sw as f64).min(540. / sh as f64).min(1.);
            return (((sw as f64 * k) as u32).max(2), ((sh as f64 * k) as u32).max(2));
        }
        if w >= sw || h >= sh { (sw, sh) } else { (w, h) }
    }

    /// What the export scales the shown picture to, before turning. `None`: not scaled.
    fn output_size(&self, cx: &App) -> Option<(u32, u32)> {
        let i = self.info.as_ref()?;
        let s = self.shape(cx).filter(|s| s.frame.is_none())?;
        let shown = if self.crop_edit { (i.width, i.height) } else { s.part };
        presets::scaled(shown, s.part, cx.global::<Settings>().options.resolution)
    }

    /// Length and size of the export, when a setting changes them.
    fn result_note(&self, cx: &App) -> Option<String> {
        let o = &cx.global::<Settings>().options;
        let mut parts = vec![];
        let speed = preview_speed(o);
        if speed != 1. {
            let length = clock_at(export::out_duration(o, &self.timeline.kept()));
            parts.push(format!("{}x speed, {length} long", export::num(speed)));
        }
        if let Some(s) = self.shape(cx).filter(|s| s.canvas != s.picture) {
            parts.push(format!("{} × {}", s.canvas.0, s.canvas.1));
        }
        (!parts.is_empty()).then(|| format!("Result: {}", parts.join(", ")))
    }

    fn wanted_look(&self, cx: &App) -> Preview {
        let mut plain;
        let mut o = &cx.global::<Settings>().options;
        if self.before {
            // Turned as before, so the picture stays in place.
            plain = o.clone();
            plain.video_fx.retain(|x| presets::has_geometry(std::slice::from_ref(x)));
            plain.audio_fx.clear();
            plain.extra_video.clear();
            plain.extra_audio.clear();
            o = &plain;
        }
        let size = self.preview_size(cx);
        let custom = if o.extra_video.trim() == self.bad_filter { "" } else { o.extra_video.as_str() };
        let output = self.output_size(cx).filter(|_| !self.before);
        let image = export::kind(&o.output_ext) == export::Kind::Image;
        let speed = preview_speed(o);
        let frame = self.shape(cx).filter(|_| !self.crop_edit).and_then(|s| Some((s.frame?, inside(s.picture, size))));
        let crop = self.crop_px().filter(|_| !self.crop_edit);
        let view = View { size, crop, output, geometry: self.shows_geometry(), frame };
        Preview {
            size,
            video: presets::preview_video(&o.video_fx, custom, view),
            audio: presets::preview_audio(&o.audio_fx, &o.extra_audio, speed),
            audio_over: presets::preview_audio(&o.audio_fx, &o.extra_audio, 1.),
            audio_fades: Fades::new(&o.audio_fx, o.audio_fades, self.timeline.kept(), speed),
            sounds: self
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.on)
                .flat_map(|(slot, t)| {
                    let keep = self.timeline.kept();
                    let sound = |offset, window| Sound { source: t.source.clone(), fit: t.fit, slot, offset, window };
                    match t.whole() {
                        true => vec![sound(0., (0., f64::INFINITY))],
                        false => t.clips.iter().map(|c| sound(t.offset(c, &keep, speed), (c.from, c.to()))).collect(),
                    }
                })
                .collect(),
            keep: if image { vec![] } else { self.timeline.kept() },
            speed,
            fps: o.fps.filter(|_| !image),
            blur: if image || self.before { Blur::Off } else { o.blur.possible() },
            divide: self.divide,
        }
    }

    /// Size or effects changed: decode again once things have settled.
    fn follow_look(&mut self, cx: &mut Context<Self>) {
        if self.info.is_none() || self.screen.get().0 == 0 {
            return;
        }
        let mut want = self.wanted_look(cx);
        if want == self.look {
            return;
        }
        let work = |l: &Preview| (l.video.clone(), l.size, l.speed, l.blur);
        if work(&want) != work(&self.look) {
            // Different work: judge the full frame rate again.
            self.divide = 1;
            want.divide = 1;
        }
        let typed = !cx.global::<Settings>().options.extra_video.trim().is_empty();
        let typed = typed || want.speed != self.look.speed;
        let wait = if typed { 350 } else if want.size != self.look.size { 180 } else { 60 };
        let still = want.video != self.look.video || want.blur != self.look.blur;
        self.look = want;
        self.refit = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            this.update(cx, |this, cx| {
                if this.playing.is_some() {
                    this.restart(cx);
                } else if still {
                    this.scrub(this.playhead, cx);
                }
            })
            .ok();
        }));
    }

    /// Something the preview can be compared without.
    fn has_effects(&self, cx: &App) -> bool {
        let o = &cx.global::<Settings>().options;
        let turns = |x: &String| presets::has_geometry(std::slice::from_ref(x));
        !o.video_fx.iter().all(turns)
            || !o.audio_fx.is_empty()
            || !o.extra_video.trim().is_empty()
            || !o.extra_audio.trim().is_empty()
            || self.output_size(cx).is_some()
            || self.texts.iter().any(|t| !t.empty())
            || o.blur != Blur::Off
    }

    /// Show the original while held, the result again after.
    fn compare(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.before == on || on && !self.has_effects(cx) {
            return;
        }
        self.before = on;
        if on {
            self.after = self.frame.clone().map(|f| (self.playhead, f));
        }
        let back = self.after.take_if(|_| !on);
        self.look = self.wanted_look(cx);
        self.refit = None;
        if self.playing.is_some() {
            self.restart(cx);
        } else {
            if let Some((at, f)) = back
                && at == self.playhead
                && let Some(old) = self.frame.replace(f)
            {
                self.retired.push(old);
            }
            self.scrub(self.playhead, cx);
        }
        cx.notify();
    }

    pub fn aim(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else { return };
        let keep = self.timeline.kept();
        let o = &cx.global::<Settings>().options;
        let seconds = export::out_duration(o, &keep);
        let free = crate::settings::Options { resolution: None, upscale: Upscale::Off, ..o.clone() };
        let s = compose::shape(&free, (info.width, info.height), self.crop_px());
        let size = if s.frame.is_some() { s.canvas } else { s.part };
        let clip = Clip { size, fps: info.fps, seconds, has_audio: sound::any(&info, &self.tracks) };
        let change = self.options(cx, |s| target.apply(&mut s.options, &clip));
        match change {
            CropChange::Keep => {}
            CropChange::Off => self.remove_crop(),
            CropChange::Ratio(w, h) => {
                self.ratio = Some((w, h));
                self.crop = Crop::centered(w as f32 / h as f32, info.aspect());
                self.crop_on = self.crop.to_px(info.width, info.height).is_some();
                // Where to cut is a choice: show the frame.
                self.crop_edit = self.crop_on;
            }
        }
        let size = export::num(cx.global::<Settings>().options.size_mb);
        self.inputs.size.clone().update(cx, |i, cx| i.set_text(size, cx));
        self.target = Some((target, cx.global::<Settings>().options.clone()));
        cx.notify();
    }

    /// Start a second player a moment ahead; `tick` switches to it without a gap.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let look = self.wanted_look(cx);
        let Some(info) = &self.info else { return };
        let left = self.left_to_play(self.playhead);
        // The graphics card takes a moment to get ready.
        let lead = if look.on_gpu() { 1. } else { 0.3 };
        let lead = lead * self.playing.as_ref().map_or(1., |p| p.speed);
        let next = segments::skip(&left, lead).first().copied();
        if let Some((at, _)) = next {
            self.upcoming = Playback::start(&self.path, info, at, &look, self.volume.clone(), self.gains.clone()).ok();
        } else if left.is_empty() {
            self.pause();
        }
        cx.notify();
    }

    fn look_keep(&self) -> Vec<(f64, f64)> {
        if self.look.keep.is_empty() { vec![(0., self.duration())] } else { self.look.keep.clone() }
    }

    fn left_to_play(&self, t: f64) -> Vec<(f64, f64)> {
        segments::ahead(&self.look_keep(), t)
    }

    /// Plays what the export keeps, from the playhead or from the start when nothing is left.
    fn play(&mut self, cx: &mut Context<Self>) {
        let look = self.wanted_look(cx);
        let Some(info) = &self.info else { return };
        let all = [(0., info.duration)];
        let keep = if look.keep.is_empty() { &all[..] } else { &look.keep };
        let end = keep.last().map_or(0., |k| k.1);
        let at = if self.playhead >= end - 0.05 { 0. } else { self.playhead };
        match Playback::start(&self.path, info, at, &look, self.volume.clone(), self.gains.clone()) {
            Ok(p) => {
                self.playhead = p.start;
                self.playing = Some(p);
            }
            Err(e) => self.notice = Some((true, e)),
        }
        cx.notify();
    }

    fn pause(&mut self) -> bool {
        self.upcoming = None;
        self.playing.take().is_some()
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.reverse = false;
        self.flips += 1;
        if !self.pause() {
            self.play(cx);
        }
        cx.notify();
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The scene that used these is gone by now.
        for old in std::mem::take(&mut self.retired) {
            cx.drop_image(old, Some(window));
        }
        self.follow_look(cx);
        match self.upcoming.as_mut().map(|n| (n.ready(), n.start)) {
            // Already past it, or in a part that was dropped just now.
            Some((Some(true), start))
                if self.playhead >= start || !segments::inside(&self.look_keep(), self.playhead) =>
            {
                self.playing = self.upcoming.take()
            }
            Some((Some(false), _)) => {
                self.upcoming = None;
                let custom = cx.global::<Settings>().options.extra_video.trim().to_string();
                if !custom.is_empty() && self.bad_filter != custom {
                    self.bad_filter = custom;
                    self.notice = Some((true, REFUSED.into()));
                }
            }
            _ => {}
        }
        if let Some(p) = &self.playing
            && self.upcoming.is_none()
        {
            if p.slept() {
                self.restart(cx);
            } else if p.behind() && p.divide == self.divide && !p.keyframes {
                // One step per player; the next one is judged on its own.
                self.divide *= 2;
            }
        }
        let Some(p) = &mut self.playing else { return };
        let t = p.tick();
        self.playhead = t.time;
        if let Some(f) = t.frame {
            self.show(f);
        }
        if t.ended {
            self.pause();
        } else {
            window.request_animation_frame();
        }
    }

    // ---- crop ----

    fn remove_crop(&mut self) {
        (self.crop_on, self.crop_edit) = (false, false);
    }

    fn finish_crop(&mut self) {
        self.crop_edit = false;
        self.crop_on = self.crop_px().is_some();
    }

    /// Open the frame, or close it keeping what it holds.
    fn toggle_crop(&mut self) {
        if self.crop_edit {
            self.finish_crop();
        } else {
            (self.crop_on, self.crop_edit) = (true, true);
            self.picked = None;
        }
    }

    // ---- text ----

    pub fn add_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.info.is_none() {
            return;
        }
        self.finish_crop();
        let d = self.duration();
        let start = if d - self.playhead < 1. { (d - 3.).max(0.) } else { self.playhead };
        self.text_count += 1;
        let id = self.text_count;
        // Above the others, so a new one does not hide the last.
        let y = 0.8 - 0.15 * (self.texts.len() % 5) as f32;
        self.texts.push(Text { y, ..Text::new(id, start, (start + 3.).min(d)) });
        self.pick(Some(id), cx);
        let input = self.inputs.text.clone();
        window.focus(&input.focus_handle(cx));
        input.update(cx, |i, cx| i.select_everything(cx));
    }

    fn pick(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        self.picked = id;
        if let Some(content) = self.picked_text().map(|t| t.content.clone()) {
            self.show_tab(Tab::Text, cx);
            self.panel_open = true;
            self.inputs.text.clone().update(cx, |i, cx| i.set_text(content, cx));
        }
        cx.notify();
    }

    pub fn picked_text(&self) -> Option<&Text> {
        self.texts.iter().find(|t| Some(t.id) == self.picked)
    }

    pub fn change_text(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Text)) {
        let id = self.picked;
        if let Some(t) = self.texts.iter_mut().find(|t| Some(t.id) == id) {
            f(t);
        }
        cx.notify();
    }

    pub fn delete_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.picked.take() {
            self.texts.retain(|t| t.id != id);
            window.focus(&self.focus);
            cx.notify();
        }
    }

    pub fn done_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// The picked text starts or ends at the playhead; `None`: on screen all the time.
    pub fn time_text(&mut self, end: Option<bool>, cx: &mut Context<Self>) {
        let (now, d) = (self.playhead, self.duration());
        self.change_text(cx, |t| match end {
            None => (t.start, t.end) = (0., d),
            Some(false) => {
                t.start = now.min(d - SHORTEST).max(0.);
                if t.end < t.start + SHORTEST {
                    t.end = (t.start + 3.).min(d);
                }
            }
            Some(true) => {
                t.end = now.max(SHORTEST).min(d);
                if t.start > t.end - SHORTEST {
                    t.start = (t.end - 3.).max(0.);
                }
            }
        });
    }

    fn spans(&self, cx: &App) -> text::Spans {
        let o = &cx.global::<Settings>().options;
        match export::kind(&o.output_ext) {
            export::Kind::Image => text::Spans::Still(self.playhead),
            _ => text::Spans::new(&self.timeline.kept(), preview_speed(o)),
        }
    }

    /// What is on screen now. While paused the picked one stands still, faint outside its time.
    fn posed(&self, cx: &App) -> Vec<(&Text, Pose)> {
        if self.crop_edit || self.before || self.frame.is_none() {
            return vec![];
        }
        let spans = self.spans(cx);
        let held = |t: &Text| self.playing.is_none() && Some(t.id) == self.picked;
        self.texts
            .iter()
            .filter_map(|t| match text::pose(t, &spans, self.playhead) {
                Some(_) if held(t) => Some((t, STANDING)),
                None if held(t) => Some((t, Pose { opacity: 0.35, ..STANDING })),
                p => p.map(|p| (t, p)),
            })
            .collect()
    }

    /// Where a text is on screen.
    fn text_box(&self, t: &Text, p: Pose) -> Option<Bounds<Pixels>> {
        let (_, canvas, image) = self.art.get(&t.id)?;
        let b = self.video_box.get();
        let k = b.size.width / canvas.0.max(1) as f32;
        let s = image.size(0);
        let size = size(k * s.width.0 as f32, k * s.height.0 as f32);
        let short = b.size.width.min(b.size.height);
        let center = b.origin + point(b.size.width * t.x + short * p.dx, b.size.height * t.y + short * p.dy);
        Some(Bounds::new(center - point(size.width / 2., size.height / 2.), size))
    }

    fn text_at(&self, at: Point<Pixels>, cx: &App) -> Option<u64> {
        if !self.video_box.get().contains(&at) {
            return None;
        }
        let all = self.posed(cx);
        all.iter().rev().find(|(t, p)| self.text_box(t, *p).is_some_and(|b| b.contains(&at))).map(|(t, _)| t.id)
    }

    /// Draw the texts that changed, at the size of the picture on screen.
    fn draw_texts(&mut self) {
        let canvas = self.screen.get();
        if canvas.0 == 0 || self.crop_edit {
            return;
        }
        let texts = &self.texts;
        let gone: Vec<u64> = self.art.keys().filter(|id| !texts.iter().any(|t| t.id == **id)).copied().collect();
        self.retired.extend(gone.iter().filter_map(|id| self.art.remove(id)).map(|a| a.2));
        let now = self.playhead;
        for t in &self.texts {
            // A marked caption is drawn again when the next word is said.
            let t = &t.at(now);
            if self.art.get(&t.id).is_some_and(|(then, c, _)| *c == canvas && then.looks_like(t)) {
                continue;
            }
            let image = if t.empty() { None } else { text::draw(t, canvas) };
            let image = image.map(|mut i| {
                // GPUI wants BGRA.
                i.pixels_mut().for_each(|p| p.0.swap(0, 2));
                Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(image::Frame::new(i), 1)))
            });
            let old = match image {
                Some(i) => self.art.insert(t.id, (t.clone(), canvas, i)),
                None => self.art.remove(&t.id),
            };
            self.retired.extend(old.map(|a| a.2));
        }
    }

    // ---- timeline ----

    fn duration(&self) -> f64 {
        self.info.as_ref().map(|i| i.duration).unwrap_or(0.)
    }

    fn time_at(&self, x: Pixels) -> f64 {
        let b = self.timeline_box.get();
        let k = ((x - b.left()) / b.size.width.max(px(1.))).clamp(0., 1.);
        k as f64 * self.duration()
    }

    /// Keyboard edits act under the mouse, or at the playhead when the mouse is elsewhere.
    fn edit_time(&self) -> f64 {
        self.hover.unwrap_or(self.playhead)
    }

    fn timeline_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.info.is_none() {
            return;
        }
        let b = self.timeline_box.get();
        let t = self.time_at(e.position.x);
        let n = self.timeline.segments.len();
        let border = (0..n.saturating_sub(1)).find(|&i| {
            let x = b.left() + b.size.width * (self.timeline.segments[i].end / self.duration()) as f32;
            (x - e.position.x).abs() < px(6.)
        });
        let ends = self.ends().map(|s| b.left() + b.size.width * (s / self.duration()) as f32);
        // The handles sit inside what is kept.
        let grip = |from: Pixels, to: Pixels| e.position.x >= from - px(3.) && e.position.x <= to + px(3.);
        let low = e.position.y > b.top() + px(RULER);
        if let Some((audio, out, left)) = self.fade_hit(e.position, cx) {
            self.drag = Some(Drag::Fade { audio, out, left });
            cx.notify();
            return;
        }
        // A piece of a sound track: picked, and taken by an end to trim it or by the middle to move it.
        // Streams of the video stay in step with it.
        if let Some((index, clip, end)) = self.clip_hit(e.position, cx) {
            self.picked_clip = Some((index, clip));
            let file = self.tracks[index].is_file();
            if end.is_some() || file {
                self.sound_checkpoint();
                self.drag = Some(match end {
                    Some(start) => Drag::Edge { index, clip, start },
                    None => Drag::Sound { index, clip, grab: t - self.tracks[index].clips[clip].at },
                });
            }
            cx.notify();
            return;
        }
        self.picked_clip = None;
        let head = match () {
            _ if !low => None,
            _ if grip(ends[0], ends[0] + px(HANDLE)) => Some(true),
            _ if grip(ends[1] - px(HANDLE), ends[1]) => Some(false),
            _ => None,
        };
        if let Some(head) = head {
            self.pause();
            self.timeline.checkpoint();
            self.drag = Some(Drag::Trim { head, border: None });
        } else if let Some(i) = border {
            self.timeline.checkpoint();
            self.drag = Some(Drag::Border(i));
        } else if e.modifiers.control
            && let Some(i) = self.timeline.index_at(t).filter(|&i| i > 0 && i + 1 < n)
        {
            self.timeline.checkpoint();
            self.drag = Some(Drag::Move { index: i, grab: t - self.timeline.segments[i].start });
        } else {
            self.resume = self.pause();
            self.drag = Some(Drag::Scrub);
            self.scrub(t, cx);
        }
        cx.notify();
    }

    fn video_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let b = self.video_box.get();
        if !self.crop_edit {
            if let Some(id) = self.text_at(e.position, cx) {
                self.pick(Some(id), cx);
                let start = self.picked_text().map_or((0.5, 0.5), |t| (t.x, t.y));
                self.drag = Some(Drag::Text { id, start, from: e.position });
            } else if self.picked.take().is_some() {
                cx.notify();
            } else if b.contains(&e.position) {
                self.toggle_play(cx);
            }
            return;
        }
        let (w, h) = (b.size.width, b.size.height);
        let (x0, y0) = (b.left() + w * self.crop.x, b.top() + h * self.crop.y);
        let (x1, y1) = (x0 + w * self.crop.w, y0 + h * self.crop.h);
        let p = e.position;
        let near = |a: Pixels, b: Pixels| (a - b).abs() < px(10.);
        if p.x < x0 - px(10.) || p.x > x1 + px(10.) || p.y < y0 - px(10.) || p.y > y1 + px(10.) {
            return;
        }
        let (left, right) = (near(p.x, x0), near(p.x, x1));
        let (top, bottom) = (near(p.y, y0), near(p.y, y1));
        let grip = if left || right || top || bottom {
            Grip::Edge { left, right: right && !left, top, bottom: bottom && !top }
        } else {
            Grip::Move
        };
        self.drag = Some(Drag::Crop { grip, start: self.crop, from: p });
        cx.notify();
    }

    /// Start and end of what is kept.
    fn ends(&self) -> [f64; 2] {
        let keep = self.timeline.kept();
        [keep.first().map_or(0., |k| k.0), keep.last().map_or(self.duration(), |k| k.1)]
    }

    /// The sound track a keyboard edit acts on: the row under the mouse, or the picked piece's when the
    /// mouse is away from the timeline.
    fn sound_target(&self) -> Option<usize> {
        match self.hover {
            Some(_) => self.hover_row.and_then(|r| self.lanes().get(r).copied()),
            None => self.picked_clip.map(|p| p.0),
        }
    }

    /// Undo and redo change the newest edit; the rest acts where the mouse or the playhead is: on a
    /// sound track over its row, on the video elsewhere.
    fn edit(&mut self, what: &str, cx: &mut Context<Self>) {
        let t = self.edit_time();
        if let ("q" | "d", Some(i)) = (what, self.sound_target()) {
            if what == "q" {
                self.split_clip(i, t, cx);
            } else if let Some(c) = self.clip_under(i, t, cx) {
                self.delete_clip(i, c, cx);
            }
            cx.notify();
            return;
        }
        match what {
            "q" => {
                if self.timeline.cut(t) {
                    self.cuts += 1;
                    self.cut_at = t;
                }
            }
            "d" => {
                if let Some(i) = self.timeline.index_at(t) {
                    self.timeline.delete(i);
                }
            }
            "t" => {
                if let Some(i) = self.timeline.index_at(t) {
                    self.timeline.toggle(i);
                }
            }
            "undo" => self.undo(cx),
            _ => self.redo(cx),
        }
        cx.notify();
    }

    /// The piece of track `i` at source time `t`, or the picked one when the mouse is elsewhere.
    fn clip_under(&self, i: usize, t: f64, cx: &App) -> Option<usize> {
        if self.hover.is_none() {
            return self.picked_clip.filter(|p| p.0 == i).map(|p| p.1);
        }
        let (keep, speed) = self.keep_speed(cx);
        let x = self.tracks.get(i)?;
        x.clips.iter().rposition(|c| {
            let (a, z) = x.span(c, &keep, speed, self.duration());
            t >= a && t <= z
        })
    }

    fn step(&mut self, by: f64, cx: &mut Context<Self>) {
        self.reverse = false;
        self.pause();
        self.scrub(self.playhead + by, cx);
    }

    /// One frame back or on.
    fn frame_step(&mut self, back: bool, cx: &mut Context<Self>) {
        let fps = self.info.as_ref().map_or(30., |i| i.fps.max(1.));
        self.step(if back { -1. / fps } else { 1. / fps }, cx);
    }

    /// J: backwards at the preview's pace, as fast as frames can be shown.
    fn shuttle_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pause();
        if std::mem::replace(&mut self.reverse, true) {
            return;
        }
        let mut last = Instant::now();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let go_on = this.update(cx, |this, cx| {
                    if !this.reverse || this.playing.is_some() {
                        this.reverse = false;
                        return false;
                    }
                    let pace = preview_speed(&cx.global::<Settings>().options);
                    let t = this.playhead - last.elapsed().as_secs_f64() * pace;
                    last = Instant::now();
                    this.scrub(t, cx);
                    if t <= 0. {
                        this.reverse = false;
                    }
                    this.reverse
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// L: play on (K pauses, Space toggles).
    fn shuttle_on(&mut self, cx: &mut Context<Self>) {
        self.reverse = false;
        if self.playing.is_none() {
            self.play(cx);
        }
    }

    // ---- automatic cuts ----

    /// Drops the silent parts, or cuts where the scene changes. One Ctrl+Z takes it all back.
    pub fn auto_cut(&mut self, silence: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else { return };
        if self.finding {
            return;
        }
        if silence && !info.has_audio {
            self.notice = Some((true, "This video has no sound to listen to.".into()));
            cx.notify();
            return;
        }
        self.finding = true;
        let doing = if silence { "Listening for silent parts…" } else { "Looking for scene changes…" };
        self.notice = Some((false, doing.into()));
        let path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    match silence {
                        true => auto::silences(&path, info.duration),
                        false => auto::scenes(&path).map(|t| t.into_iter().map(|t| (t, t)).collect()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.finding = false;
                this.notice = Some(match found {
                    Err(e) => (true, format!("Could not read the video: {e}")),
                    Ok(f) if f.is_empty() && silence => (false, "No silent parts found.".into()),
                    Ok(f) if f.is_empty() => (false, "No scene changes found.".into()),
                    Ok(f) if silence => match this.timeline.drop_all(&f) {
                        0 => (false, "Nothing left to drop.".into()),
                        n => (false, format!("Dropped {n} silent part{}. Ctrl+Z brings them back.", plural(n))),
                    },
                    Ok(f) => {
                        let times: Vec<f64> = f.iter().map(|p| p.0).collect();
                        match this.timeline.cut_all(&times) {
                            0 => (false, "The scene changes are already cut.".into()),
                            n => (false, format!("Cut at {n} scene change{}. Ctrl+Z takes them back.", plural(n))),
                        }
                    }
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- saved settings ----

    pub fn save_card(&mut self, cx: &mut Context<Self>) {
        let now = Saved::of(&cx.global::<Settings>().options);
        self.notice = Some(match cx.global::<Settings>().mine.contains(&now) {
            true => (false, "These settings are already a card.".into()),
            false => {
                let name = now.name();
                self.options(cx, |s| s.mine.push(now));
                (false, format!("Saved \"{name}\" under Make it for."))
            }
        });
        cx.notify();
    }

    pub fn use_card(&mut self, card: Saved, cx: &mut Context<Self>) {
        self.options(cx, |s| card.put(&mut s.options));
        let size = export::num(cx.global::<Settings>().options.size_mb);
        self.inputs.size.clone().update(cx, |i, cx| i.set_text(size, cx));
        self.target = None;
        cx.notify();
    }

    pub fn remove_card(&mut self, i: usize, cx: &mut Context<Self>) {
        self.options(cx, |s| {
            if i < s.mine.len() {
                s.mine.remove(i);
            }
        });
    }

    // ---- picture of one frame ----

    /// The frame under the playhead as a png, with crop, effects and texts, next to the exports.
    pub fn save_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else { return };
        if self.exporting() {
            return;
        }
        self.pause();
        self.reverse = false;
        let keep = self.timeline.kept();
        let job = Job {
            input: &self.path,
            info: &info,
            keep: &keep,
            crop: self.crop_px(),
            playhead: self.playhead,
            texts: &self.texts,
            sound: &self.tracks,
        };
        let mut o = cx.global::<Settings>().options.clone();
        o.output_ext = "png".into();
        o.blur = Blur::Off;
        o.upscale = o.upscale.possible();
        let groups = match export::build(&o, &job) {
            Ok(g) => g,
            Err(e) => {
                self.notice = Some((true, e));
                cx.notify();
                return;
            }
        };
        let front = export::front(&o, &job);
        let args = export::flatten(&groups, &self.disabled);
        let source = self.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let at = clock_at(self.playhead).replace([':', '.'], "-");
        let out = naming::path(&self.save_dir(cx), &format!("{source}_frame_{at}"), "png");
        let texts = (self.texts.clone(), self.canvas(cx).unwrap_or((2, 2)));
        self.frame_run = true;
        self.launch(args, front, texts, out, 1., window, cx);
    }

    // ---- other videos with the same settings ----

    pub fn browse_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting() {
            return;
        }
        if export::kind(&cx.global::<Settings>().options.output_ext) != export::Kind::Video {
            self.notice = Some((true, "Pick a video format (mp4, mkv…) to export several videos.".into()));
            cx.notify();
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, window, cx| {
                    (this.batch_total, this.batch_failed) = (paths.len(), 0);
                    this.batch = paths;
                    this.next_batch(window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Starts the next waiting video, or says how it all went.
    fn next_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch.is_empty() {
            if self.batch_total > 0 {
                let (total, failed) = (self.batch_total, self.batch_failed);
                let dir = self.save_dir(cx).display().to_string();
                self.notice = Some(match failed {
                    0 => (false, format!("Saved {total} video{} in {dir}", plural(total))),
                    _ => (true, format!("Saved {} of {total} videos in {dir}; {failed} failed (see the logs)", total - failed)),
                });
                self.batch_total = 0;
            }
            cx.notify();
            return;
        }
        let path = self.batch.remove(0);
        cx.spawn_in(window, async move |this, cx| {
            let file = path.clone();
            let info = cx.background_executor().spawn(async move { ffmpeg::probe(&file) }).await;
            this.update_in(cx, |this, window, cx| match info.and_then(|info| this.batch_job(&path, &info, cx)) {
                Ok((args, front, out, duration)) => {
                    this.frame_run = false;
                    this.launch(args, front, (vec![], (2, 2)), out, duration, window, cx);
                }
                Err(e) => {
                    this.batch_failed += 1;
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    this.notice = Some((true, format!("{name}: {e}")));
                    this.next_batch(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The whole of another video with today's settings. The crop comes along when the size matches;
    /// cuts, texts and sound changes belong to this video and stay.
    fn batch_job(&self, path: &Path, info: &MediaInfo, cx: &App) -> Result<(Vec<String>, Option<Front>, PathBuf, f64), String> {
        let keep = [(0., info.duration)];
        let same_size = self.info.as_ref().is_some_and(|i| (i.width, i.height) == (info.width, info.height));
        let crop = if same_size { self.crop_px() } else { None };
        let job = Job { input: path, info, keep: &keep, crop, playhead: 0., texts: &[], sound: &[] };
        let s = cx.global::<Settings>();
        let mut o = s.options.clone();
        o.blur = o.blur.possible();
        o.upscale = o.upscale.possible();
        let args = export::flatten(&export::build(&o, &job)?, &self.disabled);
        let clip = naming::Clip { input: path, info, crop, kept: &keep, count: s.export_count, now: naming::now() };
        let out = naming::path(&self.save_dir(cx), &clip.stem(&o, Naming::of(&o)), &o.output_ext);
        Ok((args, export::front(&o, &job), out, export::out_duration(&o, &keep)))
    }

    /// "2/5" while several videos are exported.
    pub fn batch_place(&self) -> Option<String> {
        (self.batch_total > 0).then(|| format!("{}/{}", self.batch_total - self.batch.len(), self.batch_total))
    }

    fn drag_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let t = self.time_at(p.x);
        match self.drag {
            Some(Drag::Scrub) => self.scrub(t, cx),
            Some(Drag::Border(i)) => self.timeline.move_border(i, t),
            Some(Drag::Trim { head, border }) => {
                let border = border.or_else(|| self.timeline.trim(head, t));
                self.drag = Some(Drag::Trim { head, border });
                if let Some(i) = border {
                    self.timeline.move_border(i, t);
                    // The first or last picture that stays.
                    let end = self.ends()[!head as usize];
                    self.scrub(end, cx);
                }
            }
            Some(Drag::Move { index, grab }) => self.timeline.move_segment(index, t - grab),
            Some(Drag::Crop { grip, start, from }) => {
                let b = self.video_box.get();
                let dx = (p.x - from.x) / b.size.width.max(px(1.));
                let dy = (p.y - from.y) / b.size.height.max(px(1.));
                let rel = self.ratio_rel();
                self.crop = Crop::drag(start, grip, dx, dy, rel);
            }
            Some(Drag::Slide(which)) => self.slide(which, p.x, cx),
            Some(Drag::Track(i)) => self.slide_track(i, p.x),
            Some(Drag::Sound { index, clip, grab }) => {
                let d = self.duration();
                let mut at = (t - grab).clamp(0., (d - 0.05).max(0.));
                let (keep, speed) = self.keep_speed(cx);
                let (sticks, near) = (self.sticks(index, clip, cx), self.near());
                if let Some(x) = self.tracks.get_mut(index)
                    && let Some(c) = x.clips.get(clip).copied()
                {
                    // Its start or its end sticks.
                    let (a, z) = x.span(&c, &keep, speed, d);
                    let shift = sticks.iter().flat_map(|s| [s - at, s - (at + z - a)]).filter(|v| v.abs() < near);
                    at += shift.min_by(|p, q| p.abs().total_cmp(&q.abs())).unwrap_or(0.);
                    x.clips[clip].at = at.max(0.);
                }
            }
            Some(Drag::Fade { audio, out, left }) => {
                let (keep, speed) = self.keep_speed(cx);
                let total = self.result_length(cx);
                let mut at = sound::out_at(&keep, speed, t).clamp(0., total);
                // Sticks to the playhead and to both ends.
                let head = sound::out_at(&keep, speed, self.playhead);
                let near = self.near() / speed;
                if let Some(s) = [head, 0., total].into_iter().find(|s| (s - at).abs() < near) {
                    at = s;
                }
                let f = &mut Self::fade_times(&mut cx.global_mut::<Settings>().options, audio)[out as usize];
                let (a, z) = f.span(out, total);
                let (a, z) = if left { (at.min(z - presets::SHORTEST_FADE), z) } else { (a, at.max(a + presets::SHORTEST_FADE)) };
                *f = Fade::between(out, a, z, total);
            }
            Some(Drag::Edge { index, clip, start }) => {
                let (keep, speed) = self.keep_speed(cx);
                let near = self.near();
                let t = self.sticks(index, clip, cx).into_iter().find(|s| (s - t).abs() < near).unwrap_or(t);
                if let Some(x) = self.tracks.get_mut(index) {
                    if start { x.trim_start(clip, &keep, speed, t) } else { x.trim_end(clip, &keep, speed, t) }
                }
            }
            Some(Drag::Text { id, start, from }) => {
                let b = self.video_box.get();
                let x = start.0 + (p.x - from.x) / b.size.width.max(px(1.));
                let y = start.1 + (p.y - from.y) / b.size.height.max(px(1.));
                // Sticks to the middle.
                let snap = |v: f32| if (v - 0.5).abs() < 0.012 { 0.5 } else { v.clamp(0., 1.) };
                if let Some(t) = self.texts.iter_mut().find(|t| t.id == id) {
                    (t.x, t.y) = (snap(x), snap(y));
                }
            }
            Some(Drag::Span { id, end, start: (a, b), from }) => {
                let (by, d) = (t - from, self.duration());
                if let Some(t) = self.texts.iter_mut().find(|t| t.id == id) {
                    (t.start, t.end) = match end {
                        Some(false) => ((a + by).clamp(0., (b - SHORTEST).max(0.)), b),
                        Some(true) => (a, (b + by).min(d).max(a + SHORTEST)),
                        None => {
                            let by = by.clamp(-a, (d - b).max(-a));
                            (a + by, b + by)
                        }
                    };
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn drag_end(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Scrub) if std::mem::take(&mut self.resume) => self.play(cx),
            Some(Drag::Scrub) if self.look.blur != Blur::Off => self.scrub(self.playhead, cx),
            Some(Drag::Border(_) | Drag::Move { .. }) => self.timeline.discard_noop_checkpoint(),
            Some(Drag::Trim { .. }) => {
                self.timeline.close_ends();
                self.timeline.discard_noop_checkpoint();
            }
            Some(Drag::Slide(_)) => {
                let v = f32::from_bits(self.volume.load(Relaxed));
                self.options(cx, |s| s.volume = v);
            }
            Some(Drag::Sound { .. } | Drag::Edge { .. } | Drag::Track(_)) => self.discard_sound_noop(),
            Some(Drag::Fade { .. }) => cx.global::<Settings>().save(),
            _ => {}
        }
        cx.notify();
    }

    fn ratio_rel(&self) -> Option<f32> {
        let (w, h) = self.ratio?;
        Some(w as f32 / h as f32 / self.info.as_ref()?.aspect())
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let on_root = self.focus.is_focused(window);
        if k.key == "escape" {
            if std::mem::take(&mut self.tiktok_ask) || self.menu.take().is_some() || std::mem::take(&mut self.keys_open) {
            } else if self.terminal_open {
                self.close_terminal();
                window.focus(&self.focus);
            } else if !on_root {
                window.focus(&self.focus);
            } else if self.crop_edit {
                self.finish_crop();
            } else if self.picked.take().is_some() || self.picked_clip.take().is_some() {
            } else {
                cx.emit(EditorEvent::Close);
            }
            cx.notify();
            return;
        }
        // Letters belong to the text field while one is focused.
        let repeats = matches!(k.key.as_str(), "z" | "," | "." | "comma" | "period");
        if !on_root || self.terminal_open || self.info.is_none() || e.is_held && !repeats {
            return;
        }
        let m = k.modifiers;
        if m.control && k.key == "z" {
            if m.shift { self.redo(cx) } else { self.undo(cx) };
        } else if m.modified() {
            return;
        } else {
            match k.key.as_str() {
                key @ ("q" | "d" | "t") => self.edit(key, cx),
                "p" => self.panel_open = !self.panel_open,
                "c" => self.toggle_crop(),
                "delete" | "backspace" => match (self.picked, self.picked_clip) {
                    (None, Some((i, c))) => self.delete_clip(i, c, cx),
                    _ => self.delete_text(window, cx),
                },
                "b" => self.compare(true, cx),
                "space" => self.toggle_play(cx),
                "left" | "right" => {
                    self.step(if k.key == "left" { -1. } else { 1. }, cx);
                }
                "," | "comma" => self.frame_step(true, cx),
                "." | "period" => self.frame_step(false, cx),
                "j" => self.shuttle_back(window, cx),
                "k" => {
                    self.reverse = false;
                    self.pause();
                }
                "l" => self.shuttle_on(cx),
                "s" => self.save_frame(window, cx),
                "enter" if self.tiktok_ask => self.export_now(window, cx),
                "enter" => self.start_export(window, cx),
                _ => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- export ----

    pub(crate) fn crop_px(&self) -> Option<CropPx> {
        let info = self.info.as_ref().filter(|_| self.crop_on)?;
        self.crop.to_px(info.width, info.height)
    }

    pub fn job_groups(&self, cx: &App) -> Result<(Vec<export::Group>, Option<Front>), String> {
        let info = self.info.as_ref().ok_or("Loading…")?;
        let keep = self.timeline.kept();
        let job = Job {
            input: &self.path,
            info,
            keep: &keep,
            crop: self.crop_px(),
            playhead: self.playhead,
            texts: &self.texts,
            sound: &self.tracks,
        };
        let mut o = cx.global::<Settings>().options.clone();
        o.blur = o.blur.possible();
        o.upscale = o.upscale.possible();
        Ok((export::build(&o, &job)?, export::front(&o, &job)))
    }

    pub fn exporting(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.running())
    }

    /// Where exports go unless another folder is picked.
    pub(crate) fn save_dir(&self, cx: &App) -> PathBuf {
        let last = cx.global::<Settings>().save_dir.clone().filter(|d| d.is_dir());
        last.or_else(|| self.path.parent().map(|p| p.to_path_buf())).unwrap_or_default()
    }

    fn next_stem(&self, cx: &App) -> String {
        self.stem(Naming::of(&cx.global::<Settings>().options), &self.path, cx)
    }

    pub fn stem(&self, naming: Naming, input: &Path, cx: &App) -> String {
        let s = cx.global::<Settings>();
        let Some(info) = &self.info else { return String::new() };
        let clip = naming::Clip {
            input,
            info,
            crop: self.crop_px(),
            kept: &self.timeline.kept(),
            count: s.export_count,
            now: naming::now(),
        };
        clip.stem(&s.options, naming)
    }

    /// Name of the next export. Looked up once a second: it asks the disk.
    pub fn saves_as(&self, cx: &App) -> String {
        let (dir, stem) = (self.save_dir(cx), self.next_stem(cx));
        let ext = &cx.global::<Settings>().options.output_ext;
        let key = format!("{}|{stem}|{ext}", dir.display());
        let mut known = self.next_name.borrow_mut();
        if known.0 != key || known.2.elapsed() > Duration::from_secs(1) {
            let p = naming::path(&dir, &stem, ext);
            *known = (key, p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), Instant::now());
        }
        known.1.clone()
    }

    pub fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting() {
            return;
        }
        let o = &cx.global::<Settings>().options;
        if o.tiktok_patch && o.output_ext == "mp4" && !o.no_audio {
            self.tiktok_ask = true;
            cx.notify();
            return;
        }
        self.export_now(window, cx);
    }

    /// Export without asking anything first.
    pub fn export_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tiktok_ask = false;
        if self.exporting() {
            return;
        }
        self.notice = None;
        self.frame_run = false;
        (self.batch, self.batch_total) = (vec![], 0);
        let (groups, front) = match self.job_groups(cx) {
            Ok(g) => g,
            Err(e) => {
                self.notice = Some((true, e));
                cx.notify();
                return;
            }
        };
        self.pause();
        let args = export::flatten(&groups, &self.disabled);
        let s = cx.global::<Settings>().clone();
        let dir = self.save_dir(cx);
        let target = naming::path(&dir, &self.next_stem(cx), &s.options.output_ext);
        let texts = (self.texts.clone(), self.canvas(cx).unwrap_or((2, 2)));
        let duration = match export::kind(&s.options.output_ext) {
            export::Kind::Image => 1.,
            _ => export::out_duration(&s.options, &self.timeline.kept()),
        };
        if s.remember_save_dir && s.save_dir.as_ref().is_some_and(|d| d.is_dir()) {
            self.launch(args, front, texts, target, duration, window, cx);
            return;
        }
        let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&dir, Some(&name));
        let ext = s.options.output_ext.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            // The container follows the extension picker, whatever was typed in the dialog.
            let same = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(&ext));
            let path = if same { path } else { PathBuf::from(format!("{}.{ext}", path.display())) };
            this.update_in(cx, |this, window, cx| this.launch(args, front, texts, path, duration, window, cx)).ok();
        })
        .detach();
    }

    fn launch(
        &mut self,
        args: Vec<String>,
        front: Option<Front>,
        (texts, canvas): (Vec<Text>, (u32, u32)),
        out: PathBuf,
        duration: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = matches!((out.canonicalize(), self.path.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if same {
            self.notice = Some((true, "That is the source video. Choose another name.".into()));
            cx.notify();
            return;
        }
        let dir = out.parent().map(|p| p.to_path_buf());
        self.options(cx, |s| s.save_dir = dir);
        let o = &cx.global::<Settings>().options;
        let mp4 = out.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        let after = (o.tiktok_patch && mp4 && !o.no_audio).then_some(crate::tiktok::patch as fn(&Path) -> Result<(), String>);
        match text::write(&texts, canvas).and_then(|work| Run::spawn_then(work, args, Some(out), duration, front, after)) {
            Ok(r) => self.run = Some(r),
            Err(e) => {
                self.notice = Some((true, e));
                return;
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let go_on = this.update_in(cx, |this, window, cx| this.poll_export(window, cx));
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn poll_export(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(run) = &self.run else { return false };
        let (finished, percent) = {
            let s = run.status.lock().unwrap();
            (s.finished.clone(), s.percent)
        };
        cx.notify();
        let Some(result) = finished else {
            taskbar::set(window, Some(percent));
            self.log_scroll.scroll_to_bottom();
            return true;
        };
        taskbar::set(window, None);
        match result {
            Ok(()) => {
                let out = run.output.clone().unwrap_or_default();
                let mb = std::fs::metadata(&out).map(|m| m.len() as f64 / 1048576.).unwrap_or(0.);
                let limit = cx.global::<Settings>().options.size_mb;
                let capped = cx.global::<Settings>().options.quality == Quality::SizeLimit;
                let ext = out.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let video = export::kind(&ext) == export::Kind::Video;
                let copied = cx.global::<Settings>().options.encoder == "copy";
                let over = capped && video && !copied && mb > limit;
                let name = out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let tail = if over { format!(", over the {} MB limit", export::num(limit)) } else { String::new() };
                let copied = cx.global::<Settings>().copy_after && clipboard::copy_file(&out);
                let paste = if copied { ". Copied: paste it with Ctrl+V" } else { "" };
                let place = self.batch_place().map_or(String::new(), |p| format!("{p}: "));
                self.notice = Some((over, format!("{place}Saved {name} ({mb:.2} MB{tail}){paste}")));
                if !std::mem::take(&mut self.frame_run) {
                    self.options(cx, |s| {
                        s.export_count += 1;
                        s.last_export = Some(Saved::of(&s.options));
                    });
                }
            }
            Err(e) => {
                if e == "Stopped." {
                    (self.batch, self.batch_total) = (vec![], 0);
                }
                self.frame_run = false;
                self.batch_failed += 1;
                self.show_logs = e != "Stopped.";
                self.notice = Some((true, e));
                self.log_scroll.scroll_to_bottom();
            }
        }
        if self.batch_total > 0 {
            self.next_batch(window, cx);
        }
        false
    }

    // ---- terminal ----

    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let enc = export::effective_encoder(&cx.global::<Settings>().options).to_string();
        self.terminal_open = true;
        let args = if enc == "copy" {
            vec!["-encoders".to_string()]
        } else {
            vec!["-h".to_string(), format!("encoder={enc}")]
        };
        self.spawn_terminal(args, cx);
    }

    pub fn close_terminal(&mut self) {
        self.terminal_open = false;
        self.terminal = None;
    }

    fn run_terminal(&mut self, cx: &mut Context<Self>) {
        let mut args = export::tokenize(self.inputs.terminal.read(cx).text());
        if args.first().is_some_and(|a| a == "ffmpeg") {
            args.remove(0);
        }
        if !args.is_empty() {
            self.spawn_terminal(args, cx);
        }
    }

    fn spawn_terminal(&mut self, args: Vec<String>, cx: &mut Context<Self>) {
        match Run::spawn(args, None, 1.) {
            Ok(r) => self.terminal = Some(r),
            Err(e) => self.notice = Some((true, e)),
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let go_on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.terminal.as_ref().is_some_and(|r| r.running())
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- drawing ----

    fn render_video(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let aspect = self.shown_size(cx).map(|(w, h)| w as f32 / h as f32).unwrap_or(16. / 9.);
        let o = &cx.global::<Settings>().options;
        let dark = if self.before { 0. } else { 1. } * (1. - Fades::new(&o.video_fx, o.video_fades, self.timeline.kept(), preview_speed(o)).level(self.playhead));
        let (slot, screen, frame) = (self.video_box.clone(), self.screen.clone(), self.frame.clone());
        let id = cx.entity_id();
        let appear = if self.frame.is_some() { anim::enter(("frame", id), anim::SLOW) } else { 0. };
        // Ratio buttons glide the frame; dragging follows the mouse exactly.
        let glide = |name: &'static str, v: f32| match self.drag {
            Some(Drag::Crop { .. }) => anim::jump((name, id), v),
            _ => anim::value((name, id), v, anim::NORMAL),
        };
        let c = self.crop;
        let c = Crop { x: glide("crop-x", c.x), y: glide("crop-y", c.y), w: glide("crop-w", c.w), h: glide("crop-h", c.h) };
        let crop = anim::presence(("crop-on", id), self.crop_edit, anim::NORMAL).map(|v| (c, v));
        let stage = self.stage.clone();
        let status = match (&self.load_error, &self.frame) {
            (Some(e), _) => Some(e.clone()),
            (None, None) => Some("Loading…".into()),
            _ => None,
        };
        div()
            .id("video")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!self.crop_edit, |d| d.cursor_pointer())
            .when_some(self.grip_held().map(grip_cursor), |d, c| d.cursor(c))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, _, cx| this.video_down(e, cx)))
            .child(
                canvas(
                    move |b, window, _| {
                        stage.set(b);
                        // Whole screen pixels: a half-pixel offset would blur every line.
                        let k = window.scale_factor();
                        let (bw, bh) = (f32::from(b.size.width) * k, f32::from(b.size.height) * k);
                        let w = bw.min(bh * aspect).floor().max(1.);
                        let h = (w / aspect).round().clamp(1., bh.floor().max(1.));
                        let x = (f32::from(b.left()) * k + (bw - w) / 2.).round();
                        let y = (f32::from(b.top()) * k + (bh - h) / 2.).round();
                        // GPUI floors the origin and rounds the size up; keep clear of both edges.
                        let e = 0.01;
                        let fitted = Bounds::new(
                            point(px((x + e) / k), px((y + e) / k)),
                            size(px((w - 2. * e) / k), px((h - 2. * e) / k)),
                        );
                        slot.set(fitted);
                        if screen.replace((w as u32, h as u32)) != (w as u32, h as u32) {
                            window.request_animation_frame();
                        }
                        fitted
                    },
                    move |_, b, window, _| {
                        match frame {
                            Some(f) => {
                                // A frame from before a turn keeps its own shape until the new one is there.
                                let s = f.size(0);
                                let own = s.width.0 as f32 / s.height.0.max(1) as f32;
                                let at = if (own / aspect - 1.).abs() > 0.05 {
                                    let w = b.size.width.min(b.size.height * own);
                                    let h = w / own;
                                    Bounds::new(b.center() - point(w / 2., h / 2.), size(w, h))
                                } else {
                                    b
                                };
                                let _ = window.paint_image(at, Corners::all(px(8.)), f, 0, false);
                            }
                            None => window.paint_quad(fill(b, t.raised).corner_radii(px(8.))),
                        }
                        if appear < 1. {
                            window.paint_quad(fill(b, t.bg.opacity(1. - appear)));
                        }
                        let Some((c, v)) = crop else { return };
                        let (w, h) = (b.size.width, b.size.height);
                        let r = Bounds::new(
                            point(b.left() + w * c.x, b.top() + h * c.y),
                            size(w * c.w, h * c.h),
                        );
                        let shade = hsla(0., 0., 0., 0.6 * v);
                        for (a, z) in [
                            (b.origin - point(px(0.), px(1.)), point(b.right(), r.top())),
                            (point(b.left(), r.bottom()), b.bottom_right()),
                            (point(b.left(), r.top()), point(r.left(), r.bottom())),
                            (point(r.right(), r.top()), point(b.right(), r.bottom())),
                        ] {
                            window.paint_quad(fill(Bounds::from_corners(a, z), shade));
                        }
                        window.paint_quad(outline(r, t.accent.opacity(v), BorderStyle::Solid).border_widths(px(2.)));
                        for (x, y) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.), (0.5, 0.), (0.5, 1.), (0., 0.5), (1., 0.5)] {
                            let c = point(r.left() + r.size.width * x, r.top() + r.size.height * y);
                            window.paint_quad(fill(
                                Bounds::new(c - point(px(4.), px(4.)), size(px(8.), px(8.))),
                                t.accent.opacity(v),
                            ));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(self.render_texts(t, dark, cx))
            .children(crop.filter(|_| self.crop_edit).map(|(c, _)| self.render_grips(c, cx)))
            .when_some(status, |d, s| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_8()
                        .text_color(if self.load_error.is_some() { t.danger } else { t.dim })
                        .child(div().min_w_0().max_w(px(520.)).text_center().child(s)),
                )
            })
            .children(self.render_flip(t))
            .children(self.render_toast(t, cx))
    }

    /// The crop frame's handle being dragged.
    fn grip_held(&self) -> Option<Grip> {
        match self.drag {
            Some(Drag::Crop { grip, .. }) => Some(grip),
            _ => None,
        }
    }

    /// Places to grab the crop frame: each corner and side has its own arrow, the inside moves it.
    fn render_grips(&self, c: Crop, cx: &mut Context<Self>) -> impl IntoElement {
        // Both measured while drawing the last frame.
        let (b, s) = (self.video_box.get(), self.stage.get());
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let left = f32::from(b.left() - s.left()) + w * c.x;
        let top = f32::from(b.top() - s.top()) + h * c.y;
        let (right, bottom) = (left + w * c.w, top + h * c.h);
        const CORNER: f32 = 24.;
        const SIDE: f32 = 14.;
        let edge = |l: bool, r: bool, t: bool, b: bool| Grip::Edge { left: l, right: r, top: t, bottom: b };
        let spots = [
            ("crop-in", Grip::Move, left, top, right - left, bottom - top),
            ("crop-top", edge(false, false, true, false), left + CORNER / 2., top - SIDE / 2., right - left - CORNER, SIDE),
            ("crop-bottom", edge(false, false, false, true), left + CORNER / 2., bottom - SIDE / 2., right - left - CORNER, SIDE),
            ("crop-left", edge(true, false, false, false), left - SIDE / 2., top + CORNER / 2., SIDE, bottom - top - CORNER),
            ("crop-right", edge(false, true, false, false), right - SIDE / 2., top + CORNER / 2., SIDE, bottom - top - CORNER),
            ("crop-tl", edge(true, false, true, false), left - CORNER / 2., top - CORNER / 2., CORNER, CORNER),
            ("crop-tr", edge(false, true, true, false), right - CORNER / 2., top - CORNER / 2., CORNER, CORNER),
            ("crop-bl", edge(true, false, false, true), left - CORNER / 2., bottom - CORNER / 2., CORNER, CORNER),
            ("crop-br", edge(false, true, false, true), right - CORNER / 2., bottom - CORNER / 2., CORNER, CORNER),
        ];
        // While one is held, its arrow stays wherever the mouse goes.
        let held = self.grip_held();
        div().absolute().size_full().top_0().left_0().children(spots.map(|(id, grip, x, y, w, h)| {
            let look = match (held, grip) {
                (Some(g), _) => grip_cursor(g),
                (None, Grip::Move) => CursorStyle::OpenHand,
                (None, g) => grip_cursor(g),
            };
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .cursor(look)
                .when(crate::cursor::of(grip) != 0, |d| {
                    d.on_hover(cx.listener(move |this, inside: &bool, window, cx| {
                        if *inside {
                            this.corner = Some(grip);
                        } else if this.corner == Some(grip) {
                            this.corner = None;
                        }
                        let held = this.grip_held().or(this.corner);
                        crate::cursor::diagonal(window, held.map_or(0, crate::cursor::of));
                        cx.notify();
                    }))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(Drag::Crop { grip, start: this.crop, from: e.position });
                        cx.notify();
                    }),
                )
        }))
    }

    /// Play or pause, for a moment, where it was pressed.
    fn render_flip(&self, t: Theme) -> Option<impl IntoElement> {
        let v = (self.flips > 0).then(|| anim::enter(("flip", self.flips), 480)).filter(|v| *v < 1.)?;
        let side = 56. + 26. * v;
        let name = if self.playing.is_some() { "play" } else { "pause" };
        Some(
            div().absolute().size_full().flex().items_center().justify_center().child(
                div()
                    .size(px(side))
                    .rounded_full()
                    .bg(hsla(0., 0., 0., 0.5))
                    .opacity((1. - v).sqrt())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(name, t.accent, side * 0.45)),
            ),
        )
    }

    /// Everything over the picture: texts, then the fade to black.
    fn render_texts(&self, t: Theme, dark: f32, cx: &App) -> impl IntoElement {
        let (b, o) = (self.video_box.get(), self.stage.get().origin);
        let k = self.screen.get().0 as f32 / f32::from(b.size.width).max(1.);
        // The same whole screen pixels as the picture.
        let snap = |v: Pixels| px(((f32::from(v) * k).round() + 0.01) / k);
        let place = |r: Bounds<Pixels>| div().absolute().left(r.left()).top(r.top()).w(r.size.width).h(r.size.height);
        let here = |r: Bounds<Pixels>| Bounds::new(r.origin - b.origin, r.size);
        let moved = match self.drag {
            Some(Drag::Text { id, .. }) => self.texts.iter().find(|t| t.id == id),
            _ => None,
        };
        let posed = self.posed(cx);
        place(Bounds::new(b.origin - o, b.size))
            .overflow_hidden()
            .rounded(px(8.))
            .children(posed.iter().filter_map(|(text, p)| {
                let r = here(self.text_box(text, *p)?);
                let r = Bounds::new(point(snap(r.left()), snap(r.top())), r.size);
                let image = self.art.get(&text.id)?.2.clone();
                let image = img(image).w(r.size.width).h(r.size.height).object_fit(ObjectFit::Fill);
                Some(place(r).opacity(p.opacity).child(image))
            }))
            .when(dark > 0., |d| d.child(div().absolute().size_full().bg(hsla(0., 0., 0., dark))))
            .children(posed.iter().filter(|(text, _)| Some(text.id) == self.picked).filter_map(|(text, p)| {
                let r = here(self.text_box(text, *p)?);
                Some(place(r).cursor_move().border_1().border_color(t.accent).rounded_sm())
            }))
            .when(moved.is_some_and(|t| t.x == 0.5), |d| {
                d.child(div().absolute().left(relative(0.5)).top_0().h_full().w(px(1.)).bg(t.accent))
            })
            .when(moved.is_some_and(|t| t.y == 0.5), |d| {
                d.child(div().absolute().top(relative(0.5)).left_0().w_full().h(px(1.)).bg(t.accent))
            })
    }

    /// One bar per text, above the timeline. Those that overlap take separate rows.
    fn render_bars(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let duration = self.duration().max(0.001);
        let mut order: Vec<&Text> = self.texts.iter().collect();
        order.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut rows: Vec<f64> = vec![];
        let mut bars = vec![];
        for text in order {
            let row = rows.iter().position(|end| *end <= text.start).unwrap_or(rows.len());
            if row == rows.len() {
                rows.push(0.);
            }
            rows[row] = text.end;
            let on = Some(text.id) == self.picked;
            let lit = anim::value(("bar", text.id), on as u32 as f32, anim::QUICK);
            let (id, span) = (text.id, (text.start, text.end));
            bars.push(
                div()
                    .absolute()
                    .top(px(20. * row as f32))
                    .h(px(18.))
                    .left(relative((text.start / duration) as f32))
                    .w(relative(((text.end - text.start) / duration) as f32))
                    .min_w(px(14.))
                    .rounded_md()
                    .overflow_hidden()
                    .px_2()
                    .text_xs()
                    .cursor_pointer()
                    .bg(anim::mix(t.accent.opacity(0.25), t.accent.opacity(0.8), lit))
                    .text_color(anim::mix(t.text, t.on_accent, lit))
                    .child(div().whitespace_nowrap().child(text.content.clone()))
                    .child(div().absolute().left_0().top_0().w(px(6.)).h_full().cursor_ew_resize())
                    .child(div().absolute().right_0().top_0().w(px(6.)).h_full().cursor_ew_resize())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            let b = this.timeline_box.get();
                            let x = |s: f64| b.left() + b.size.width * (s / this.duration().max(0.001)) as f32;
                            let near = |s: f64| (e.position.x - x(s)).abs() < px(7.);
                            let end = match (near(span.0), near(span.1)) {
                                (_, true) => Some(true),
                                (true, _) => Some(false),
                                _ => None,
                            };
                            let from = this.time_at(e.position.x);
                            this.finish_crop();
                            this.pick(Some(id), cx);
                            window.focus(&this.focus);
                            this.drag = Some(Drag::Span { id, end, start: span, from });
                        }),
                    ),
            );
        }
        let height = px((20. * rows.len() as f32 - 2.).max(18.));
        div().relative().w_full().h(height).mb_2().children(bars)
    }

    fn render_timeline(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let duration = self.duration().max(0.001);
        let slot = self.timeline_box.clone();
        let id = cx.entity_id();
        // One row per track: its loudness along the video, a file as a bar that can be moved.
        let keep = self.timeline.kept();
        let speed = preview_speed(&cx.global::<Settings>().options);
        let (lane_h, wave_h) = (self.lane_height(), self.wave_height());
        // The fades, drawn as darker parts, and the dots at their ends.
        let (vfade, afade, image) = {
            let o = &cx.global::<Settings>().options;
            let image = export::kind(&o.output_ext) == export::Kind::Image;
            (Fades::new(&o.video_fx, o.video_fades, keep.clone(), speed), Fades::new(&o.audio_fx, o.audio_fades, keep.clone(), speed), image)
        };
        let dots = self.fade_dots(cx);
        let fade_label = match self.drag {
            Some(Drag::Fade { audio, out, .. }) => {
                let o = &cx.global::<Settings>().options;
                let f = if audio { o.audio_fades } else { o.video_fades }[out as usize];
                let (a, z) = f.span(out, self.result_length(cx));
                let name = if out { "Fade out" } else { "Fade in" };
                Some((audio, self.timeline_at((a + z) / 2., cx), format!("{name} · {:.1} s", z - a)))
            }
            _ => None,
        };
        let rows: Vec<(Track, Option<Arc<Vec<f32>>>, f32)> = self
            .lanes()
            .into_iter()
            .map(|i| {
                let x = self.tracks[i].clone();
                let wave = self.waves.get(&x.source).cloned();
                let shown = if wave.is_some() { anim::enter(("wave", i), 500) } else { 0. };
                (x, wave, shown)
            })
            .collect();
        // Each piece: its row, where it is, whether it can be moved, and whether it is picked.
        let picked = self.picked_clip;
        let lane_of: Vec<usize> = self.lanes();
        let boxes: Vec<(usize, f64, f64, bool, bool)> = rows
            .iter()
            .enumerate()
            .flat_map(|(k, (x, ..))| {
                let (keep, i) = (&keep, lane_of[k]);
                x.clips.iter().enumerate().map(move |(c, clip)| {
                    let (a, z) = x.span(clip, keep, speed, duration);
                    (k, a, z, x.is_file(), picked == Some((i, c)))
                })
            })
            .collect();
        // Names of the rows, at the first piece of a file.
        let labels: Vec<(String, Option<f64>, bool)> = rows
            .iter()
            .map(|(x, ..)| {
                let first = x.clips.first().filter(|_| x.is_file()).map(|c| x.span(c, &keep, speed, duration).0);
                (x.name.clone(), first, x.on)
            })
            .collect();
        let head = (self.playhead / duration) as f32;
        let head = if self.playing.is_some() || self.drag.is_some() {
            anim::jump(("head", id), head)
        } else {
            anim::value(("head", id), head, anim::NORMAL)
        };
        let flash = if self.cuts > 0 { anim::enter(("cut", self.cuts), 450) } else { 1. };
        let cut_x = (self.cut_at / duration) as f32;
        let n = self.timeline.segments.len();
        let width = f32::from(self.timeline_box.get().size.width);
        let at = |s: f64| relative((s / duration) as f32);
        let strip = self.strip.clone();
        let shown: Vec<f32> = (0..STRIP)
            .map(|i| if self.strip[i].is_some() { anim::enter(("strip", i), anim::SLOW) } else { 0. })
            .collect();
        let aspect = self.info.as_ref().map_or(1.8, |i| i.aspect());
        let ends = self.ends();
        let busy = self.drag.is_some();
        let grabbed = |head: bool| matches!(self.drag, Some(Drag::Trim { head: h, .. }) if h == head);
        let handle = |head: bool| {
            let lit = anim::value(("handle", head as usize), grabbed(head) as u32 as f32, anim::QUICK);
            let key = ElementId::from(("grip", head as usize));
            let over = anim::hover(&key).max(lit);
            div()
                .id(key.clone())
                .absolute()
                .top(px(RULER))
                .bottom_0()
                .left(at(ends[!head as usize]))
                .when(!head, |d| d.ml(px(-HANDLE)))
                .w(px(HANDLE))
                .bg(glow(&t, over))
                .map(|d| if head { d.rounded_l_md() } else { d.rounded_r_md() })
                .cursor_ew_resize()
                .on_hover(anim::track_hover(key))
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(2.)).h(px(18. + 10. * over)).rounded_full().bg(t.on_accent.opacity(0.75)))
        };
        let edge = |top: bool| {
            div()
                .absolute()
                .map(|d| if top { d.top(px(RULER)) } else { d.bottom_0() })
                .left(at(ends[0]))
                .w(at(ends[1] - ends[0]))
                .h(px(2.))
                .bg(t.accent.opacity(0.8))
        };
        div()
            .id("timeline")
            .relative()
            .w_full()
            .h(px(RULER + FILM + wave_h))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, _, cx| this.timeline_down(e, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.hover = Some(this.time_at(e.position.x));
                let b = this.timeline_box.get();
                let row = ((e.position.y - b.top() - px(RULER + FILM)) / px(this.lane_height())).floor();
                this.hover_row = (row >= 0.).then_some(row as usize).filter(|r| *r < this.lanes().len());
                cx.notify();
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    (this.hover, this.hover_row) = (None, None);
                    cx.notify();
                }
            }))
            .children(ruler(duration, width).into_iter().map(|(s, name)| {
                div()
                    .absolute()
                    .top_0()
                    .left(at(s))
                    .h(px(RULER - 4.))
                    .border_l_1()
                    .border_color(t.dim.opacity(0.35))
                    .pl_1()
                    .text_size(px(10.5))
                    .text_color(t.dim)
                    .whitespace_nowrap()
                    .child(name)
            }))
            .child(
                div().absolute().top(px(RULER)).bottom_0().left_0().w_full().rounded_lg().overflow_hidden().bg(t.raised).child(
                    canvas(
                        move |b, _, _| slot.set(Bounds::new(b.origin - point(px(0.), px(RULER)), b.size + size(px(0.), px(RULER)))),
                        move |b, _, window, _| {
                            window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                                let tile = px((FILM * aspect).max(12.));
                                let tiles = (b.size.width / tile).ceil() as usize;
                                for i in 0..tiles {
                                    let x = tile * i as f32;
                                    let mid = ((x + tile / 2.) / b.size.width).clamp(0., 0.999);
                                    // The nearest one that is there already.
                                    let want = (mid * STRIP as f32) as usize;
                                    let near = (0..STRIP).filter(|k| strip[*k].is_some()).min_by_key(|k| k.abs_diff(want));
                                    let Some(k) = near else { break };
                                    let place = Bounds::new(point(b.left() + x, b.top()), size(tile, px(FILM)));
                                    let image = strip[k].clone().unwrap();
                                    let _ = window.paint_image(place, Corners::default(), image, 0, false);
                                    if shown[k] < 1. {
                                        window.paint_quad(fill(place, t.raised.opacity(1. - shown[k])));
                                    }
                                }
                                // Bars with air between them, each the loudest of what it stands for.
                                let room = px(lane_h);
                                let bars = (b.size.width / px(3.)).floor().max(1.) as usize;
                                let step = b.size.width / bars as f32;
                                for (k, (x, wave, shown)) in rows.iter().enumerate() {
                                    let y = b.top() + px(FILM + lane_h * k as f32);
                                    if k > 0 {
                                        let line = Bounds::new(point(b.left(), y), size(b.size.width, px(1.)));
                                        window.paint_quad(fill(line, t.border.opacity(0.7)));
                                    }
                                    // Every piece as a bar; what lies between them is not heard.
                                    let whole = x.whole();
                                    for clip in x.clips.iter().filter(|_| !whole) {
                                        let (a, z) = x.span(clip, &keep, speed, duration);
                                        let x0 = b.size.width * (a / duration) as f32;
                                        let x1 = b.size.width * (z / duration) as f32;
                                        let r = Bounds::new(point(b.left() + x0, y + px(2.)), size((x1 - x0).max(px(4.)), room - px(4.)));
                                        let c = if x.on { t.accent } else { t.dim };
                                        let q = fill(r, c.opacity(0.18)).corner_radii(px(4.)).border_widths(px(1.)).border_color(c.opacity(0.6));
                                        window.paint_quad(q);
                                    }
                                    let Some(wave) = wave.as_ref().filter(|w| !w.is_empty()) else { continue };
                                    let color = if x.on { t.accent.opacity(0.55) } else { t.dim.opacity(0.5) };
                                    let len = x.length.max(0.001);
                                    // Each row fills its height: a quiet track would be a flat line.
                                    let scale = 1. / wave.iter().fold(0.02f32, |a, b| a.max(*b));
                                    for i in 0..bars {
                                        let (sa, sz) = (duration * i as f64 / bars as f64, duration * (i + 1) as f64 / bars as f64);
                                        let (fa, fz) = (x.own_time(&keep, speed, sa), x.own_time(&keep, speed, sz));
                                        let (Some(fa), Some(fz)) = (fa.or(fz), fz.or(fa)) else { continue };
                                        let from = (fa.min(fz) / len * wave.len() as f64) as usize;
                                        if from >= wave.len() {
                                            continue;
                                        }
                                        let to = ((fa.max(fz) / len * wave.len() as f64) as usize).clamp(from + 1, wave.len());
                                        let p = wave[from..to].iter().fold(0f32, |a, b| a.max(*b)) * scale;
                                        let h = ((room - px(8.)) * p * *shown).max(px(2.));
                                        let o = point(b.left() + step * i as f32, y + (room - h) / 2.);
                                        window.paint_quad(fill(Bounds::new(o, size(px(2.), h)), color).corner_radii(px(1.)));
                                    }
                                }
                                // Darker where the picture, or the sound, is faded.
                                let cols = (b.size.width / px(2.)).floor().max(1.) as usize;
                                let cw = b.size.width / cols as f32;
                                for (f, top, h, k) in [(&vfade, 0., FILM, 0.85), (&afade, FILM, wave_h, 0.7)] {
                                    if image || !(f.fade_in || f.fade_out) {
                                        continue;
                                    }
                                    for i in 0..cols {
                                        let dark = 1. - f.level(duration * (i as f64 + 0.5) / cols as f64);
                                        if dark > 0.01 {
                                            let r = Bounds::new(point(b.left() + cw * i as f32, b.top() + px(top)), size(cw + px(0.5), px(h)));
                                            window.paint_quad(fill(r, hsla(0., 0., 0., dark * k)));
                                        }
                                    }
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .children(self.timeline.segments.iter().enumerate().map(|(i, s)| {
                    let hovered = n > 1 && self.hover.is_some_and(|h| h >= s.start && h < s.end);
                    let lit = anim::value(("seg-hover", i), hovered as u32 as f32, anim::QUICK);
                    let off = anim::value(("seg-off", i), !s.enabled as u32 as f32, anim::NORMAL);
                    let wide = width * ((s.end - s.start) / duration) as f32;
                    let tools = (hovered && !busy && wide > 84.).then(|| self.render_tools(t, i, s.enabled, s.end, cx));
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .left(at(s.start))
                        .w(at(s.end - s.start))
                        .overflow_hidden()
                        .bg(anim::mix(t.accent.opacity(0.10 * lit), t.bg.opacity(0.72), off))
                        .when(off > 0., |d| {
                            d.child(div().absolute().size_full().bg(pattern_slash(t.dim.opacity(0.35 * off), 2., 7.)))
                        })
                        .when(n > 1 && wide > 60., |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left(px(HANDLE + 4.))
                                    .bottom(px(wave_h + 4.))
                                    .px_1()
                                    .rounded_sm()
                                    .bg(hsla(0., 0., 0., 0.55))
                                    .text_size(px(10.5))
                                    .text_color(hsla(0., 0., 1., 0.95 - 0.3 * off))
                                    .whitespace_nowrap()
                                    .child(match s.enabled {
                                        true => format!("{:.1} s", s.end - s.start),
                                        false => "Dropped".into(),
                                    }),
                            )
                        })
                        .children(tools)
                }))
                // The pieces: a file's can be taken and moved, any can be trimmed by its ends.
                .children(boxes.into_iter().map(|(k, a, z, file, picked)| {
                    let grip = |left: bool| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .w(px(7.))
                            .map(|d| if left { d.left_0() } else { d.right_0() })
                            .cursor_ew_resize()
                            .when(picked, |d| {
                                d.flex().items_center().justify_center().child(div().w(px(2.)).h(px((lane_h - 10.).max(6.))).rounded_full().bg(t.text))
                            })
                    };
                    div()
                        .absolute()
                        .top(px(FILM + lane_h * k as f32 + 1.))
                        .h(px(lane_h - 2.))
                        .left(at(a))
                        .w(at((z - a).max(0.)))
                        .when(file, |d| d.cursor_grab())
                        .when(picked, |d| d.rounded(px(4.)).border_2().border_color(t.text).bg(t.text.opacity(0.08)))
                        .child(grip(true))
                        .child(grip(false))
                }))
                // Names of the rows.
                .children(labels.into_iter().enumerate().map(|(k, (name, first, on))| {
                    let top = FILM + lane_h * k as f32;
                    div()
                        .absolute()
                        .top(px(top))
                        .h(px(lane_h))
                        .left(first.map_or(px(0.).into(), at))
                        .pl(px(if first.is_some() { 9. } else { HANDLE + 4. }))
                        .flex()
                        .items_center()
                        .when(lane_h >= 18., |d| {
                            d.child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(hsla(0., 0., 0., 0.55))
                                    .text_size(px(10.))
                                    .text_color(hsla(0., 0., 1., if on { 0.92 } else { 0.5 }))
                                    .whitespace_nowrap()
                                    .child(name),
                            )
                        })
                })),
            )
            .children((0..n.saturating_sub(1)).map(|i| {
                let key = ElementId::from(("border", i));
                let over = anim::hover(&key);
                div()
                    .id(key.clone())
                    .absolute()
                    .top(px(RULER))
                    .bottom_0()
                    .left(at(self.timeline.segments[i].end))
                    .ml(px(-6.))
                    .w(px(12.))
                    .cursor_ew_resize()
                    .on_hover(anim::track_hover(key))
                    .child(
                        div()
                            .absolute()
                            .left(px(5. - over))
                            .w(px(2. + 2. * over))
                            .h_full()
                            .bg(anim::mix(t.text.opacity(0.7), t.accent, over)),
                    )
            }))
            .child(edge(true))
            .child(edge(false))
            .child(handle(true))
            .child(handle(false))
            .children(dots.into_iter().enumerate().map(|(k, (audio, out, left, s))| {
                let held = self.drag == Some(Drag::Fade { audio, out, left });
                let key = ElementId::from(("fade-dot", k));
                let over = anim::hover(&key).max(held as u32 as f32);
                let what = match (out, left) {
                    (false, true) => "where the fade in starts",
                    (false, false) => "where the fade in ends",
                    (true, true) => "where the fade out starts",
                    (true, false) => "where the fade out ends",
                };
                let what = format!("{}: drag to move {what}", if audio { "Sound" } else { "Picture" });
                div()
                    .id(key.clone())
                    .absolute()
                    .top(px(RULER + DOT + if audio { FILM } else { 0. } - 6.))
                    .left(at(s))
                    .ml(px(-6.))
                    .size(px(12.))
                    .rounded_full()
                    .bg(anim::mix(t.text, t.accent, over))
                    .border_2()
                    .border_color(anim::mix(t.accent, t.text, over))
                    .shadow_md()
                    .cursor_ew_resize()
                    .on_hover(anim::track_hover(key))
                    .tooltip(tip(what, None))
            }))
            .children(fade_label.map(|(audio, s, text)| {
                div()
                    .absolute()
                    .top(px(RULER + DOT + if audio { FILM } else { 0. } + 9.))
                    .left(at(s))
                    .ml(px(-40.))
                    .w(px(80.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(hsla(0., 0., 0., 0.75))
                            .text_size(px(10.5))
                            .text_color(hsla(0., 0., 1., 0.95))
                            .whitespace_nowrap()
                            .child(text),
                    )
            }))
            .when_some(self.hover.filter(|_| !busy), |d, h| {
                d.child(
                    div().absolute().top(px(RULER)).bottom_0().w(px(1.)).left(at(h)).bg(t.text.opacity(0.6)),
                )
            })
            .when(flash < 1., |d| {
                let w = 4. + 26. * flash;
                d.child(
                    div()
                        .absolute()
                        .top(px(RULER))
                        .bottom_0()
                        .w(px(w))
                        .ml(px(-w / 2.))
                        .left(relative(cut_x))
                        .bg(t.accent.opacity(0.6 * (1. - flash))),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(RULER - 6.))
                    .bottom(px(-3.))
                    .left(relative(head))
                    .ml(px(-1.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(t.text)
                    .shadow_md(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(RULER - 12.))
                    .left(relative(head))
                    .ml(px(-6.))
                    .w(px(12.))
                    .h(px(12.))
                    .rounded_full()
                    .bg(t.text)
                    .border_2()
                    .border_color(t.accent),
            )
            .children(self.render_hover(t, width, duration))
    }

    /// Small buttons of the part under the mouse.
    fn render_tools(&self, t: Theme, i: usize, on: bool, end: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let tool = |id: &'static str, name: &'static str, text: &'static str, key: &'static str| {
            let key_id = ElementId::from((id, i));
            let over = anim::hover(&key_id);
            div()
                .id(key_id.clone())
                .size(px(24.))
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(anim::mix(hsla(0., 0., 0., 0.6), t.accent, over))
                .on_hover(anim::track_hover(key_id))
                .tooltip(tip(text, Some(key)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, anim::mix(hsla(0., 0., 1., 0.95), t.on_accent, over), 14.))
        };
        // Clear of the handle where the kept part ends.
        let room = if end >= self.ends()[1] - 1e-6 { HANDLE } else { 0. };
        // A changed id also takes away an open hint, whose words no longer fit.
        let (id, name, text) =
            if on { ("part-drop", "eye-off", "Drop this part") } else { ("part-keep", "eye", "Keep this part") };
        div()
            .absolute()
            .top_1()
            .right(px(6. + room))
            .flex()
            .gap_1()
            .child(tool(id, name, text, "T").on_click(cx.listener(move |this, _, _, cx| {
                this.timeline.toggle(i);
                cx.notify();
            })))
            .child(tool("part-join", "join", "Join to its neighbour", "D").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.timeline.delete(i);
                    cx.notify();
                },
            )))
    }

    /// The picture and the time under the mouse, above the timeline.
    fn render_hover(&self, t: Theme, width: f32, duration: f64) -> Option<impl IntoElement> {
        let v = anim::presence("hover-card", self.hover.is_some() && self.drag.is_none(), anim::QUICK)?;
        let h = self.hover?;
        let i = ((h / duration * STRIP as f64) as usize).min(STRIP - 1);
        let image = self.strip[i].clone();
        let aspect = self.info.as_ref().map_or(1.8, |i| i.aspect());
        let (w, tall) = (84. * aspect.clamp(0.4, 2.2), 84.);
        let x = (width * (h / duration) as f32 - w / 2.).clamp(0., (width - w).max(0.));
        Some(
            deferred(
                div()
                    .absolute()
                    .bottom(px(RULER + FILM + self.wave_height() - 8. - 4. * (1. - v)))
                    .left(px(x))
                    .w(px(w))
                    .opacity(v)
                    .flex()
                    .flex_col()
                    .items_center()
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.hover)
                    .shadow_lg()
                    .when_some(image, |d, image| {
                        d.child(img(image).w(px(w)).h(px(tall)).object_fit(ObjectFit::Cover))
                    })
                    .child(div().py(px(2.)).text_xs().text_color(t.text).child(clock_at(h))),
            )
            .with_priority(1),
        )
    }

    /// Buttons and timeline, below the picture.
    fn render_deck(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let on = self.playing.is_some();
        let swap = anim::enter(("play-icon", on as usize), anim::NORMAL);
        let over = anim::hover(&"play".into());
        let tool = |id: &'static str, name: &'static str, text: &'static str, key: &'static str, live: bool| {
            let v = anim::value((id, 1usize), if live { 1. } else { 0.35 }, anim::NORMAL);
            icon_button(id, name, Look::Ghost, &t)
                .opacity(v)
                .when(!live, |d| d.cursor_default())
                .tooltip(tip(text, Some(key)))
        };
        let segments = &self.timeline.segments;
        let many = segments.len() > 1;
        let kept = self.timeline.index_at(self.playhead).is_none_or(|i| segments[i].enabled);
        let keys = anim::presence("keys", self.keys_open, anim::NORMAL);
        let line = || div().w(px(1.)).h(px(18.)).mx_1().bg(t.border);
        let left = div()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .whitespace_nowrap()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.accent).child(clock_at(self.playhead)))
                    .child(div().text_color(t.dim).child(format!("/ {}", clock_at(self.duration())))),
            )
            .child(div().min_w_0().truncate().text_xs().text_color(t.dim).children(self.result_note(cx)));
        let middle = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(
                tool("undo", "undo", "Undo", "Ctrl+Z", self.can_undo())
                    .on_click(cx.listener(|this, _, _, cx| this.edit("undo", cx))),
            )
            .child(
                tool("redo", "redo", "Redo", "Ctrl+Shift+Z", self.can_redo())
                    .on_click(cx.listener(|this, _, _, cx| this.edit("redo", cx))),
            )
            .child(line())
            .child(
                tool("back-1", "skip-back", "One second back", "←", true)
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1., cx))),
            )
            .child(
                div()
                    .id(("play", on as usize))
                    .size(px(42.))
                    .mx_1()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(glow(&t, over))
                    .shadow(vec![BoxShadow {
                        color: t.accent.opacity(0.35 * over),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(14.),
                        spread_radius: px(1.),
                    }])
                    .active(|s| s.opacity(0.8))
                    .on_hover(anim::track_hover("play".into()))
                    .tooltip(tip(if on { "Pause" } else { "Play" }, Some("Space")))
                    .child(icon(if on { "pause" } else { "play" }, t.on_accent, 12. + 8. * swap).opacity(swap))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                tool("on-1", "skip-on", "One second on", "→", true)
                    .on_click(cx.listener(|this, _, _, cx| this.step(1., cx))),
            )
            .child(line())
            .child(
                tool("cut", "split", "Cut at the playhead", "Q", true)
                    .on_click(cx.listener(|this, _, _, cx| this.edit("q", cx))),
            )
            .child(
                tool(
                    if kept { "drop" } else { "keep" },
                    if kept { "eye-off" } else { "eye" },
                    if kept { "Drop this part" } else { "Keep this part" },
                    "T",
                    many,
                )
                .on_click(cx.listener(|this, _, _, cx| this.edit("t", cx))),
            )
            .child(
                tool("join", "join", "Join to its neighbour", "D", many)
                    .on_click(cx.listener(|this, _, _, cx| this.edit("d", cx))),
            )
            .child(line())
            .child(
                icon_button("auto-quiet", "silence", Look::Ghost, &t)
                    .opacity(if self.finding { 0.35 } else { 1. })
                    .tooltip(tip("Drop the silent parts", None))
                    .on_click(cx.listener(|this, _, window, cx| this.auto_cut(true, window, cx))),
            )
            .child(
                icon_button("auto-scenes", "scenes", Look::Ghost, &t)
                    .opacity(if self.finding { 0.35 } else { 1. })
                    .tooltip(tip("Cut where the scene changes", None))
                    .on_click(cx.listener(|this, _, window, cx| this.auto_cut(false, window, cx))),
            );
        let right = div()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .child(
                icon_button(if volume == 0. { "loud" } else { "mute" }, if volume == 0. { "mute" } else { "volume" }, Look::Ghost, &t)
                    .tooltip(tip(if volume == 0. { "Sound on" } else { "Sound off" }, None))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            )
            .child(div().w(px(120.)).child(self.drag_slider("volume", Slide::Volume, volume, &[], false, &t, cx)))
            .child(
                div()
                    .relative()
                    .when_some(keys, |d, v| {
                        d.child(div().absolute().top_0().right_0().child(self.render_keys(t, v, cx)))
                    })
                    .child(
                        icon_button("keys", "keys", if self.keys_open { Look::Soft } else { Look::Ghost }, &t)
                            .tooltip(tip("Keyboard shortcuts", None))
                            .on_click(cx.listener(|this, _, _, cx| {
                                // The press outside the list has just closed it.
                                let closed = this.keys_closed.take();
                                let same = closed.is_some_and(|at| at.elapsed() < Duration::from_millis(400));
                                this.keys_open = !this.keys_open && !same;
                                cx.notify();
                            })),
                    ),
            );
        card(&t)
            .flex_none()
            .mt_3()
            .px_4()
            .pt_2()
            .pb_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(div().flex().items_center().gap_3().child(left).child(middle).child(right))
            .children(anim::collapse("text-bars", !self.texts.is_empty(), 8., || self.render_bars(t, cx)))
            .child(self.render_timeline(t, cx))
    }

    /// Above the picture: back, crop, text, compare.
    fn render_bar(&self, t: Theme, panel: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = anim::presence(("crop-bar", cx.entity_id()), self.crop_edit, anim::NORMAL);
        let px_size = self
            .info
            .as_ref()
            .filter(|_| self.crop_on)
            .map(|i| match self.crop.to_px(i.width, i.height) {
                Some(c) => format!("{} × {}", c.w, c.h),
                None => "Full frame".to_string(),
            })
            .map(|s| match self.crop_edit && presets::has_geometry(&cx.global::<Settings>().options.video_fx) {
                true => format!("{s}. Turning and mirroring come after the crop"),
                false => s,
            });
        let slow = self.playing.as_ref().filter(|_| self.divide > 1).map(|p| match p.keyframes {
            true => "Preview shows keyframes only: this is as fast as it goes here".to_string(),
            false => format!("Preview at {:.0} fps: this is as fast as it goes here", p.fps()),
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                icon_button("back", "back", Look::Ghost, &t)
                    .tooltip(tip("Back", Some("Esc")))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Close))),
            )
            .child(
                button("crop", if self.crop_on { Look::Solid } else { Look::Soft }, &t)
                    .child(icon("crop", if self.crop_on { t.on_accent } else { t.text }, 16.))
                    .child("Crop")
                    .tooltip(tip("Cut the edges off", Some("C")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_crop();
                        cx.notify();
                    })),
            )
            .when(!self.crop_edit, |d| {
                d.child(
                    button("add-text", Look::Soft, &t)
                        .child(icon("text", t.text, 16.))
                        .child("Add text")
                        .on_click(cx.listener(|this, _, window, cx| this.add_text(window, cx))),
                )
                .child(
                    button("save-frame", Look::Soft, &t)
                        .child(icon("camera", t.text, 16.))
                        .child("Save frame")
                        .tooltip(tip("Save this frame as a picture", Some("S")))
                        .on_click(cx.listener(|this, _, window, cx| this.save_frame(window, cx))),
                )
            })
            .when_some(bar, |d, v| {
                let free = self.ratio.is_none();
                // The picked shape in the theme's colour, softer than the Done button.
                let pick = |id: ElementId, on: bool| {
                    let v = anim::value(ElementId::from((id.clone(), "on")), on as u32 as f32, anim::NORMAL);
                    let over = anim::hover(&id);
                    let rest = anim::mix(t.raised.opacity(0.), t.hover, over);
                    button(id, Look::Ghost, &t)
                        .px_2()
                        .bg(anim::mix(rest, t.accent.opacity(0.2 + 0.08 * over), v))
                        .text_color(anim::mix(t.text, t.accent, v))
                };
                let ratios = RATIOS.iter().map(|&(w, h)| {
                    let on = self.ratio == Some((w, h));
                    pick(ElementId::from(("ratio", (w * 100 + h) as usize)), on).child(format!("{w}:{h}")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.ratio = Some((w, h));
                            if let Some(i) = &this.info {
                                this.crop = Crop::centered(w as f32 / h as f32, i.aspect());
                            }
                            cx.notify();
                        },
                    ))
                });
                let ratios = ratios.collect::<Vec<_>>();
                d.child(
                    div()
                        .flex()
                        .gap_1()
                        .relative()
                        .left(px(-12. * (1. - v)))
                        .opacity(v)
                        .child(
                            pick("free".into(), free).child("Free").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.ratio = None;
                                    cx.notify();
                                }),
                            ),
                        )
                        .children(ratios)
                        .child(button("crop-done", Look::Solid, &t).child("Done").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.finish_crop();
                                cx.notify();
                            },
                        )))
                        .child(button("crop-off", Look::Ghost, &t).px_2().child("Remove").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.remove_crop();
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .truncate()
                    .text_xs()
                    .text_color(if slow.is_some() { t.warn } else { t.dim })
                    .children(slow.or(px_size)),
            )
            .when(self.has_effects(cx), |d| {
                let on = self.before;
                let v = anim::enter("before-in", anim::SLOW);
                d.child(
                    button("before", if on { Look::Solid } else { Look::Soft }, &t)
                        .opacity(v)
                        .child(icon("compare", if on { t.on_accent } else { t.text }, 16.))
                        .child(if on { "Without effects" } else { "Hold to compare" })
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.compare(true, cx)))
                        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.compare(false, cx)))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.compare(false, cx))),
                )
            })
            .when(panel < 1., |d| {
                // The panel's own button, while the panel is away.
                let wide = anim::value("export-top-wide", if self.exporting() { 250. } else { 150. }, anim::SLOW);
                let button = self.export_button("export-top", 32., t, cx);
                d.child(button.w(px(wide * (1. - panel))).opacity(1. - panel).overflow_hidden())
            })
            .child(
                icon_button(if self.panel_open { "panel-hide" } else { "panel-show" }, "panel", if self.panel_open { Look::Ghost } else { Look::Soft }, &t)
                    .tooltip(tip(if self.panel_open { "Hide the panel" } else { "Show the panel" }, Some("P")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panel_open = !this.panel_open;
                        this.menu = None;
                        cx.notify();
                    })),
            )
    }
}

/// Minutes, seconds and tenths.
pub fn clock_at(t: f64) -> String {
    let t = (t.max(0.) * 10.).floor() / 10.;
    format!("{}.{}", ffmpeg::short_clock(t), ((t - t.floor()) * 10.).round() as u64)
}

/// Where the ruler has marks, and what they say.
fn ruler(duration: f64, width: f32) -> Vec<(f64, String)> {
    const STEPS: [f64; 14] = [0.1, 0.2, 0.5, 1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 1800.];
    let fits = |s: &&f64| width as f64 * **s / duration >= 64.;
    let Some(step) = STEPS.iter().find(fits).copied().or((width > 0.).then_some(3600.)) else { return vec![] };
    // The last mark keeps clear of the end.
    let last = duration - 40. * duration / width.max(1.) as f64;
    (0..)
        .map(|i| i as f64 * step)
        .take_while(|s| *s <= last)
        .map(|s| (s, if step < 1. { clock_at(s + 1e-6) } else { ffmpeg::short_clock(s) }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{clock_at, ruler};

    #[test]
    fn times() {
        assert_eq!((clock_at(63.25), clock_at(0.), clock_at(3600.)), ("1:03.2".into(), "0:00.0".into(), "1:00:00.0".into()));
        let marks = |d, w| ruler(d, w).into_iter().map(|m| m.1).collect::<Vec<_>>();
        assert_eq!(marks(10., 1000.), ["0:00", "0:01", "0:02", "0:03", "0:04", "0:05", "0:06", "0:07", "0:08", "0:09"]);
        assert_eq!(marks(0.6, 300.), ["0:00.0", "0:00.2", "0:00.4"]);
        assert!(ruler(36000., 1100.).len() > 5 && ruler(36000., 1100.).len() < 25 && ruler(10., 0.).is_empty());
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tick(window, cx);
        self.draw_texts();
        let corner = self.grip_held().or(self.corner.filter(|_| self.crop_edit));
        crate::cursor::diagonal(window, corner.map_or(0, crate::cursor::of));
        if let Some(t) = self.picked_text().cloned() {
            self.last_picked = Some(t);
        }
        let t = *cx.global::<Theme>();
        if self.notice.is_some() {
            self.last_notice = self.notice.clone();
        }
        let dragging = self.drag.is_some();
        let panel = anim::presence("panel-open", self.panel_open, anim::SLOW);
        let terminal = anim::presence("terminal-open", self.terminal_open, anim::NORMAL);
        let this = cx.entity();
        div()
            .id("editor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|this, e: &KeyUpEvent, _, cx| {
                if e.keystroke.key == "b" {
                    this.compare(false, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .px_3()
            .pb_3()
            .pt_1()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.render_bar(t, panel.unwrap_or(0.), cx))
                            .child(
                                card(&t)
                                    .flex_1()
                                    .min_h_0()
                                    .p_2()
                                    .flex()
                                    .flex_col()
                                    .child(self.render_video(t, cx)),
                            ),
                    )
                    .when_some(panel, |d, v| d.child(self.render_panel(t, v, cx))),
            )
            .child(self.render_deck(t, cx))
            .children(self.render_logs(t))
            .when(self.tiktok_ask, |d| d.child(self.render_tiktok_ask(t, cx)))
            .when_some(terminal, |d, v| d.child(self.render_terminal(t, v, cx)))
            .when(dragging, |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let a = this.clone();
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    a.update(cx, |this, cx| {
                                        if e.pressed_button == Some(MouseButton::Left) {
                                            this.drag_to(e.position, cx)
                                        } else {
                                            this.drag_end(cx)
                                        }
                                    });
                                }
                            });
                            let a = this.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    a.update(cx, |this, cx| this.drag_end(cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
    }
}

/// The arrow that shows which way a crop handle pulls.
fn grip_cursor(grip: Grip) -> CursorStyle {
    match grip {
        Grip::Move => CursorStyle::ClosedHand,
        Grip::Edge { left, right, top, bottom } => match (left || right, top || bottom) {
            (true, true) if left == top => CursorStyle::ResizeUpLeftDownRight,
            (true, true) => CursorStyle::ResizeUpRightDownLeft,
            (true, false) => CursorStyle::ResizeLeftRight,
            _ => CursorStyle::ResizeUpDown,
        },
    }
}

/// Speed the export will have; half-typed values outside its range play normally.
fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn preview_speed(o: &crate::settings::Options) -> f64 {
    let image = export::kind(&o.output_ext) == export::Kind::Image;
    if image || !(0.5..=100.).contains(&o.speed) { 1. } else { o.speed }
}

/// Size of `picture` as large as fits in `canvas`.
fn inside(picture: (u32, u32), canvas: (u32, u32)) -> (u32, u32) {
    let k = (canvas.0 as f64 / picture.0.max(1) as f64).min(canvas.1 as f64 / picture.1.max(1) as f64);
    let side = |v: u32| ((v as f64 * k).round() as u32).max(2);
    (side(picture.0), side(picture.1))
}

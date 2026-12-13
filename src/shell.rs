//! Window frame, home screen and folder browser.
use crate::{
    anim,
    editor::{Editor, EditorEvent},
    export, ffmpeg, libav,
    settings::Settings,
    setup::{self, Setup},
    theme::{Look, PALETTES, Palette, Theme, button, card, glow, icon, icon_button, tip},
    update,
};
use gpui::{prelude::FluentBuilder, *};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    modified: Option<SystemTime>,
}

/// A newer version: asked about, on its way, or in place while this one still runs.
enum Update {
    None,
    Offer(update::Release),
    Downloading(String),
    Ready(String, PathBuf),
}

enum Screen {
    Home,
    Folder { path: PathBuf, entries: Vec<Entry> },
    Editor(Entity<Editor>),
}

pub struct Shell {
    screen: Screen,
    /// Counts screen changes, so each one slides in.
    visits: usize,
    /// Where the editor's close button goes back to.
    back: Option<PathBuf>,
    /// With their lengths.
    thumbs: HashMap<PathBuf, Option<(Arc<RenderImage>, f64)>>,
    /// Newest videos of the recent folders.
    latest: Vec<Entry>,
    thumb_queue: Vec<PathBuf>,
    thumb_busy: usize,
    error: Option<String>,
    /// Of ffmpeg and ffprobe. Nothing can be opened until this is empty.
    missing: Vec<&'static str>,
    setup: Option<Setup>,
    /// Opened as soon as the tools are there.
    waiting: Option<PathBuf>,
    /// Cards side by side.
    columns: u16,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The colours on screen, where a change of palette fades from, and how many changes there were.
    shown: Option<Theme>,
    theme_from: Option<Theme>,
    theme_flips: usize,
    /// The palette list under the title bar button, and when a press outside closed it.
    themes_open: bool,
    themes_closed: Option<std::time::Instant>,
    /// The palette under the mouse in that list: shown until the mouse leaves it.
    peek: Option<Palette>,
    /// The palette the screen is going to.
    on_screen: Option<Palette>,
    update: Update,
    _sub: Option<Subscription>,
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| export::INPUT_EXTS.contains(&e.as_str()))
}

fn read_folder(path: &Path) -> std::io::Result<Vec<Entry>> {
    let mut out: Vec<Entry> = std::fs::read_dir(path)?
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let hidden = name.starts_with('.') || name.starts_with('$');
            (!hidden && (meta.is_dir() || is_video(&path))).then(|| Entry {
                path,
                name,
                is_dir: meta.is_dir(),
                modified: meta.modified().ok(),
            })
        })
        .collect();
    // Folders first, then newest videos first.
    out.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            if a.is_dir {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            } else {
                b.modified.cmp(&a.modified)
            }
        })
    });
    Ok(out)
}

fn ago(t: SystemTime) -> String {
    let s = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}

impl Shell {
    pub fn new(opened: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            screen: Screen::Home,
            visits: 0,
            back: None,
            thumbs: HashMap::new(),
            latest: vec![],
            thumb_queue: vec![],
            thumb_busy: 0,
            error: None,
            missing: ffmpeg::missing(),
            setup: None,
            waiting: None,
            columns: 5,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            shown: None,
            theme_from: None,
            theme_flips: 0,
            themes_open: false,
            themes_closed: None,
            peek: None,
            on_screen: None,
            update: Update::None,
            _sub: None,
        };
        shell.look_for_update(cx);
        if let Some(p) = opened {
            shell.open_video(p, window, cx);
        }
        if matches!(shell.screen, Screen::Home) {
            shell.load_latest(cx);
        }
        shell
    }

    /// Once, a little after the start, so it never slows the opening. Being offline is no error.
    fn look_for_update(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let stop = std::sync::atomic::AtomicBool::new(false);
            let found = cx.background_executor().spawn(async move { update::check(&stop) }).await;
            match found {
                Ok(Some(r)) => {
                    this.update(cx, |this, cx| {
                        this.update = Update::Offer(r);
                        cx.notify();
                    })
                    .ok();
                }
                Ok(None) => {}
                Err(e) => eprintln!("update: {e}"),
            }
        })
        .detach();
    }

    /// The owner said yes: fetched and put in place in the background, the app keeps working.
    fn start_update(&mut self, cx: &mut Context<Self>) {
        let Update::Offer(release) = std::mem::replace(&mut self.update, Update::None) else { return };
        self.update = Update::Downloading(release.version.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let stop = std::sync::atomic::AtomicBool::new(false);
            let r = release.clone();
            let done = cx.background_executor().spawn(async move { update::apply(&r, &stop) }).await;
            this.update(cx, |this, cx| {
                match done {
                    Ok(exe) => this.update = Update::Ready(release.version, exe),
                    Err(e) => {
                        this.update = Update::None;
                        this.error = Some(format!("Could not update: {e}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asked once per start, under the title bar; "Not now" asks again next time.
    fn update_offer(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let Update::Offer(r) = &self.update else { return None };
        let mb = (r.package.size as f64 / 1e6).round().max(1.);
        Some(
            div()
                .mx_4()
                .mb_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(t.panel)
                .border_1()
                .border_color(t.accent.opacity(0.5))
                .flex()
                .items_center()
                .gap_3()
                .child(icon("download", t.accent, 18.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(format!("Trimmify {} is out. Update now?", r.version)))
                        .child(div().text_xs().text_color(t.dim).child(format!(
                            "About {mb} MB, downloaded while you keep working. You are on {}.",
                            update::VERSION
                        ))),
                )
                .child(
                    button("update-yes", Look::Solid, &t)
                        .h(px(28.))
                        .child("Update")
                        .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                )
                .child(
                    button("update-no", Look::Ghost, &t).h(px(28.)).child("Not now").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.update = Update::None;
                            cx.notify();
                        },
                    )),
                ),
        )
    }

    fn open_video(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !is_video(&path) {
            self.error = Some("This file type is not supported.".into());
            cx.notify();
            return;
        }
        self.error = None;
        if !self.missing.is_empty() {
            // Perhaps installed by hand in the meantime.
            self.missing = ffmpeg::missing();
        }
        if !self.missing.is_empty() {
            self.waiting = Some(path);
            self.go_home(window, cx);
            return;
        }
        let s = cx.global_mut::<Settings>();
        s.push_recent(&path);
        s.save();
        let editor = cx.new(|cx| Editor::new(path, window, cx));
        self._sub = Some(cx.subscribe_in(&editor, window, |this, _, _: &EditorEvent, window, cx| {
            match this.back.clone() {
                Some(p) => this.open_folder(p, window, cx),
                None => this.go_home(window, cx),
            }
        }));
        self.screen = Screen::Editor(editor);
        self.visits += 1;
        cx.notify();
    }

    fn open_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match read_folder(&path) {
            Ok(entries) => {
                self.thumb_queue = entries
                    .iter()
                    .rev()
                    .filter(|e| !e.is_dir && !self.thumbs.contains_key(&e.path))
                    .map(|e| e.path.clone())
                    .collect();
                self.back = Some(path.clone());
                self.scroll = ScrollHandle::new();
                self.screen = Screen::Folder { path, entries };
                self.visits += 1;
                self.error = None;
                self.pump_thumbs(cx);
            }
            Err(e) => {
                self.error = Some(format!("Could not open the folder: {e}"));
                self.back = None;
                self.screen = Screen::Home;
                self.visits += 1;
            }
        }
        window.focus(&self.focus);
        cx.notify();
    }

    fn load_latest(&mut self, cx: &mut Context<Self>) {
        let dirs = cx.global::<Settings>().recent_folders.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move {
                let all = dirs.iter().filter_map(|d| read_folder(d).ok()).flatten();
                let mut all: Vec<Entry> = all.filter(|e| !e.is_dir).collect();
                all.sort_by_key(|e| std::cmp::Reverse(e.modified));
                all.truncate(10);
                all
            });
            let found = found.await;
            this.update(cx, |this, cx| {
                this.latest = found;
                if matches!(this.screen, Screen::Home) && this.missing.is_empty() {
                    let new = this.latest.iter().rev().map(|e| e.path.clone());
                    this.thumb_queue = new.filter(|p| !this.thumbs.contains_key(p)).collect();
                    this.pump_thumbs(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A few ffmpeg processes at a time, never one per file.
    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while self.thumb_busy < 3 {
            let Some(path) = self.thumb_queue.pop() else { return };
            self.thumb_busy += 1;
            cx.spawn(async move |this, cx| {
                let p = path.clone();
                let frame = cx.background_executor().spawn(async move { ffmpeg::thumbnail(&p) }).await;
                this.update(cx, |this, cx| {
                    this.thumb_busy -= 1;
                    let img = frame.map(|(f, s)| (Arc::new(RenderImage::new(smallvec::SmallVec::from_elem(f, 1))), s));
                    this.thumbs.insert(path, img);
                    this.pump_thumbs(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = setup::folder() else { return };
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        self.error = None;
        self.setup = Some(Setup::start(setup::package(), to));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let more = this.update_in(cx, |this, window, cx| {
                    cx.notify();
                    let done = match &mut this.setup {
                        Some(s) => s.finished(),
                        None => return false, // stopped
                    };
                    let Some(result) = done else { return true };
                    this.setup = None;
                    this.error = result.err();
                    this.missing = ffmpeg::missing();
                    if this.missing.is_empty() {
                        this.thumbs.clear(); // made without ffmpeg
                        match this.waiting.take() {
                            Some(p) => this.open_video(p, window, cx),
                            None => this.load_latest(cx),
                        }
                    } else if this.error.is_none() {
                        this.error = Some(format!("{} still cannot be run.", this.missing.join(" and ")));
                    }
                    false
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Shown instead of the drop zone while ffmpeg or ffprobe is missing.
    fn tools(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mb = |b: u64| (b as f64 / 1e6).round();
        let (busy, part, state) = match &self.setup {
            Some(s) => {
                let got = s.got.load(std::sync::atomic::Ordering::Relaxed);
                let text = match s.unpacking() {
                    true => "Checking and unpacking…".to_string(),
                    false => format!("{} of {} MB", mb(got), mb(s.size)),
                };
                (true, got as f32 / s.size.max(1) as f32, text)
            }
            None => (false, 0., String::new()),
        };
        let bar = anim::value("setup-bar", part, 200);
        let name = self.waiting.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
        div()
            .flex_1()
            .min_h(px(280.))
            .rounded_xl()
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .flex()
            .flex_col()
            .gap_3()
            .items_center()
            .justify_center()
            .child(icon("download", t.accent, 34.))
            .child(format!("{} {} missing", self.missing.join(" and "), if self.missing.len() > 1 { "are" } else { "is" }))
            .child(div().text_sm().text_color(t.dim).max_w(px(440.)).text_center().child(match name {
                Some(n) => format!("Trimmify needs both to open videos. {n} opens when the download is done."),
                None => "Trimmify needs both to open videos.".to_string(),
            }))
            .map(|d| match busy {
                true => d
                    .child(
                        div().relative().w(px(320.)).h(px(6.)).rounded_full().bg(t.raised).child(
                            div().h_full().w(px(320. * bar.clamp(0., 1.))).rounded_full().bg(t.accent),
                        ),
                    )
                    .child(div().text_xs().text_color(t.dim).child(state))
                    .child(button("setup-stop", Look::Soft, &t).child("Stop").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.setup = None;
                            cx.notify();
                        },
                    ))),
                false => d
                    .child(
                        button("setup", Look::Solid, &t)
                            .child(icon("download", t.on_accent, 16.))
                            .child(format!("Download ffmpeg and ffprobe ({} MB)", mb(setup::package().size)))
                            .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.dim)
                            .child("ffmpeg 9.1 by gyan.dev, from GitHub. Only this app uses it; no restart needed."),
                    ),
            })
    }

    /// ffmpeg is here without its libraries: the preview works, but starts ffmpeg.exe for every seek.
    fn smoother(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mb = |b: u64| (b as f64 / 1e6).round();
        let text = match &self.setup {
            Some(s) if s.unpacking() => "Checking and unpacking…".to_string(),
            Some(s) => format!("{} of {} MB", mb(s.got.load(std::sync::atomic::Ordering::Relaxed)), mb(s.size)),
            None => "The preview can react faster with ffmpeg's libraries. Only this app uses them.".to_string(),
        };
        let b = match self.setup {
            Some(_) => button("smoother-stop", Look::Soft, &t).child("Stop").on_click(cx.listener(|this, _, _, cx| {
                this.setup = None;
                cx.notify();
            })),
            None => button("smoother", Look::Soft, &t)
                .child(icon("download", t.accent, 15.))
                .child(format!("Download ({} MB)", mb(setup::package().size)))
                .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_xl()
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .child(icon("bolt", t.accent, 16.))
            .child(div().flex_1().min_w_0().text_sm().text_color(t.dim).child(text))
            .child(b)
    }

    fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Home;
        self.visits += 1;
        self.back = None;
        self.scroll = ScrollHandle::new();
        self.thumb_queue.clear();
        self.load_latest(cx);
        window.focus(&self.focus);
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(p) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| this.open_video(p, window, cx)).ok();
            }
        })
        .detach();
    }

    /// The palettes, each with a sample of its colours.
    fn palettes(&self, t: Theme, now: Palette, v: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = PALETTES.iter().enumerate().map(|(i, &(p, name))| {
            let c = Theme::of(p);
            let id = ElementId::from(("palette", i));
            let over = anim::hover(&id);
            div()
                .id(id.clone())
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py(px(6.))
                .rounded_md()
                .cursor_pointer()
                .bg(t.hover.opacity(over))
                .on_hover({
                    let track = anim::track_hover(id);
                    cx.listener(move |this, on: &bool, window, cx| {
                        track(on, window, cx);
                        if *on {
                            this.peek = Some(p);
                        } else if this.peek == Some(p) {
                            this.peek = None;
                        }
                        cx.notify();
                    })
                })
                .child(
                    div()
                        .size(px(22.))
                        .flex_none()
                        .rounded_full()
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.hover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(10.)).rounded_full().bg(c.accent)),
                )
                .child(div().flex_1().text_sm().text_color(t.text).child(name))
                .when(p == now, |d| d.child(icon("check", t.accent, 14.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if cx.global::<Settings>().palette() != p {
                        let s = cx.global_mut::<Settings>();
                        s.palette = Some(p);
                        s.light = p == Palette::Paper;
                        s.save();
                    }
                    (this.themes_open, this.peek) = (false, None);
                    cx.refresh_windows();
                }))
        });
        div()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                (this.themes_open, this.peek) = (false, None);
                this.themes_closed = Some(std::time::Instant::now());
                cx.notify();
            }))
            .absolute()
            .top(px(30. - 6. * (1. - v)))
            .left_0()
            .opacity(v)
            .w(px(190.))
            .p_1()
            .rounded_xl()
            .bg(t.raised)
            .border_1()
            .border_color(t.hover)
            .shadow_lg()
            .flex()
            .flex_col()
            .child(div().px_2().pt_1().pb(px(4.)).text_xs().text_color(t.dim).child("Colors"))
            .children(rows)
    }

    fn titlebar(&self, t: Theme, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.screen {
            Screen::Home => "Trimmify".to_string(),
            Screen::Folder { path, .. } => path.display().to_string(),
            Screen::Editor(e) => {
                e.read(cx).path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
            }
        };
        let palette = cx.global::<Settings>().palette();
        // `ink` is the icon colour while hovered.
        let control = |id: &'static str, name: &'static str, area: WindowControlArea, hover: Hsla, ink: Hsla| {
            let key = ElementId::from(id);
            let over = anim::hover(&key);
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .bg(hover.opacity(over))
                .on_hover(anim::track_hover(key))
                .child(icon(name, anim::mix(t.text, ink, over), 13.))
        };
        div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .text_xs()
            .text_color(t.dim)
            .child(
                div().pl_3().pr_2().child(
                    div()
                        .size(px(20.))
                        .rounded_md()
                        .bg(glow(&t, 0.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("split", t.on_accent, 13.)),
                ),
            )
            .child(
                div()
                    .relative()
                    .child(
                        button("palettes", if self.themes_open { Look::Soft } else { Look::Ghost }, &t)
                            .px(px(7.))
                            .h(px(26.))
                            .tooltip(tip(format!("Colors: {}", palette.name()), None))
                            .child(icon("palette", t.text, 15.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                // The press outside the list has just closed it.
                                let same = this.themes_closed.take().is_some_and(|at| at.elapsed().as_millis() < 400);
                                this.themes_open = !this.themes_open && !same;
                                cx.notify();
                            })),
                    )
                    .children(anim::presence("palettes-list", self.themes_open, anim::NORMAL).map(|v| {
                        deferred(self.palettes(t, palette, v, cx)).with_priority(3)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // Uncovered strip: the top edge resizes the window.
                    .when(!maximized, |d| d.h(px(28.)).mt(px(6.)).pb(px(6.)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(div().truncate().child(title))
                    .when(matches!(self.screen, Screen::Home), |d| {
                        d.child(div().flex_none().ml_1p5().text_color(t.dim.opacity(0.6)).child(format!("v{}", update::VERSION)))
                    }),
            )
            .when_some(match &self.update {
                Update::Downloading(v) => Some(v.clone()),
                _ => None,
            }, |d, version| {
                d.child(div().mr_3().text_color(t.dim).child(format!("Updating to {version}…")))
            })
            // Not over an open video: restarting would lose its cuts.
            .when_some(match &self.update {
                Update::Ready(v, exe) if !matches!(self.screen, Screen::Editor(_)) => Some((v.clone(), exe.clone())),
                _ => None,
            }, |d, (version, exe)| {
                d.child(
                    button("restart", Look::Solid, &t)
                        .h(px(26.))
                        .px_2p5()
                        .mr_2()
                        .text_xs()
                        .child(icon("refresh", t.on_accent, 13.))
                        .child(format!("Restart for {version}"))
                        .tooltip(tip(format!("Trimmify {version} is installed. It opens next time anyway."), None))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.global::<Settings>().save();
                            match update::restart(&exe) {
                                Ok(()) => cx.quit(),
                                Err(e) => {
                                    this.error = Some(format!("Could not restart: {e}"));
                                    cx.notify();
                                }
                            }
                        })),
                )
            })
            .child(control("min", "minus", WindowControlArea::Min, t.accent, t.on_accent))
            .child(control("max", "max", WindowControlArea::Max, t.accent, t.on_accent))
            .child(control("quit", "x", WindowControlArea::Close, t.accent, t.on_accent))
    }

    fn home(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let recent = cx.global::<Settings>().recent_folders.clone();
        let over = anim::hover(&"drop".into());
        let kinds = export::INPUT_EXTS.map(|e| {
            div().px_2().py(px(2.)).rounded_full().bg(t.raised).text_xs().text_color(t.dim).child(e)
        });
        let hero = if !self.missing.is_empty() {
            self.tools(t, cx).into_any_element()
        } else {
            div()
                .id("drop")
                .relative()
                .flex_1()
                .min_h(px(280.))
                .rounded_xl()
                .overflow_hidden()
                .bg(t.panel)
                .border_1()
                .border_color(anim::mix(t.border, t.accent, over))
                .flex()
                .flex_col()
                .gap_4()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_hover(anim::track_hover("drop".into()))
                .child(div().absolute().size_full().bg(linear_gradient(
                    180.,
                    linear_color_stop(t.accent.opacity(0.05 + 0.10 * over), 0.),
                    linear_color_stop(t.accent.opacity(0.), 0.75),
                )))
                .child(
                    div()
                        .relative()
                        .top(px(-6. * over))
                        .size(px(76.))
                        .rounded_2xl()
                        .bg(glow(&t, over))
                        .shadow(vec![BoxShadow {
                            color: t.accent.opacity(0.15 + 0.25 * over),
                            offset: point(px(0.), px(6. + 4. * over)),
                            blur_radius: px(24. + 16. * over),
                            spread_radius: px(0.),
                        }])
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("upload", t.on_accent, 34.)),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Drop a video here"))
                        .child(div().text_sm().text_color(t.dim).child("or click anywhere to choose one")),
                )
                .child(div().relative().flex().flex_wrap().justify_center().gap_2().children(kinds))
                .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx)))
                .into_any_element()
        };
        let visit = self.visits;
        let cards: Vec<_> =
            self.latest.iter().enumerate().map(|(i, e)| self.entry_card("latest", visit, i, e, t, cx)).collect();
        let title = |s: &'static str| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(s);
        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap_4()
            .px_4()
            .pb_4()
            .pt_1()
            .child(hero)
            .children((self.missing.is_empty() && !libav::available()).then(|| self.smoother(t, cx)))
            .when(!recent.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(title("Latest videos"))
                        .child(div().flex_1())
                        .children(recent.into_iter().enumerate().map(|(i, p)| {
                            let name = p.file_name().map(|n| n.to_string_lossy().to_string());
                            button(("recent", i), Look::Soft, &t)
                                .tooltip(tip(p.display().to_string(), None))
                                .child(icon("folder", t.accent, 15.))
                                .child(name.unwrap_or_else(|| p.display().to_string()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_folder(p.clone(), window, cx)
                                }))
                        })),
                )
            })
            .when(!cards.is_empty(), |d| {
                d.child(div().grid().flex_none().grid_cols(self.columns).gap_3().children(cards))
            })
    }

    /// A video or folder to click on.
    fn entry_card(
        &self,
        group: &'static str,
        visit: usize,
        i: usize,
        e: &Entry,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = ElementId::from((group, i));
        let over = anim::hover(&key);
        // Cards follow each other in, quickly: the last one starts after 0.2 s.
        let v = anim::enter_after(("card", visit * 10_000 + i), (i as u64 * 12).min(200), anim::SLOW);
        let (target, is_dir) = (e.path.clone(), e.is_dir);
        let thumb = self.thumbs.get(&e.path).cloned();
        let badge = || div().absolute().px_1().rounded_sm().bg(hsla(0., 0., 0., 0.65)).text_color(white()).text_xs();
        let cover = div()
            .relative()
            .h(px(116.))
            .rounded_lg()
            .overflow_hidden()
            .bg(t.raised)
            .flex()
            .items_center()
            .justify_center()
            .map(|d| match (is_dir, thumb) {
                (true, _) => d.child(icon("folder", t.accent, 36. + 4. * over)),
                (_, Some(Some((image, seconds)))) => {
                    let v = anim::enter(("thumb", visit * 10_000 + i), anim::SLOW);
                    // Comes a little closer under the mouse.
                    let grow = 4. + 5. * over;
                    d.child(
                        div().absolute().top(px(-grow)).bottom(px(-grow)).left(px(-grow)).right(px(-grow)).child(
                            img(image).size_full().object_fit(ObjectFit::Cover).opacity(v),
                        ),
                    )
                    .child(div().absolute().size_full().bg(hsla(0., 0., 0., 0.3 * over)))
                    .child(
                        div()
                            .size(px(34. + 6. * over))
                            .rounded_full()
                            .bg(glow(&t, 0.))
                            .opacity(over)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("play", t.on_accent, 18.)),
                    )
                    .child(badge().right(px(6.)).bottom(px(6.)).child(ffmpeg::short_clock(seconds)))
                }
                (_, Some(None)) => d.child(icon("x", t.dim, 22.)),
                (_, None) => d.child(div().text_xs().text_color(t.dim).child("Loading…")),
            });
        card(&t)
            .id(key.clone())
            .relative()
            .top(px(10. * (1. - v) - 3. * over))
            .opacity(v)
            .w_full()
            .min_w_0()
            .p_1p5()
            .border_color(anim::mix(t.border, t.accent, over))
            .cursor_pointer()
            .on_hover(anim::track_hover(key))
            .child(cover)
            .child(
                div()
                    .px_1()
                    .pt(px(6.))
                    .pb(px(2.))
                    .child(div().text_sm().truncate().child(e.name.clone()))
                    .when_some(e.modified, |d, m| d.child(div().text_xs().text_color(t.dim).child(ago(m)))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if is_dir {
                    this.open_folder(target.clone(), window, cx)
                } else {
                    this.open_video(target.clone(), window, cx)
                }
            }))
    }

    fn folder(&self, path: &Path, entries: &[Entry], t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut crumbs: Vec<PathBuf> = path.ancestors().map(|p| p.to_path_buf()).collect();
        crumbs.reverse();
        let here = path.to_path_buf();
        let crumbs = crumbs.into_iter().enumerate().map(|(i, p)| {
            let label = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
            button(("crumb", i), Look::Ghost, &t)
                .px_1p5()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.open_folder(p.clone(), window, cx)))
        });
        let crumbs = div().flex().flex_1().min_w_0().overflow_hidden().children(crumbs.collect::<Vec<_>>());
        let visit = self.visits;
        let cards = entries.iter().enumerate().map(|(i, e)| self.entry_card("entry", visit, i, e, t, cx));
        let cards = div().grid().grid_cols(self.columns).gap_3().children(cards.collect::<Vec<_>>());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_4()
                    .pb_2()
                    .child(
                        icon_button("home", "home", Look::Soft, &t)
                            .tooltip(tip("Home", None))
                            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx))),
                    )
                    .child(crumbs)
                    .child(
                        icon_button("refresh", "refresh", Look::Soft, &t).tooltip(tip("Look again", None)).on_click(
                            cx.listener(move |this, _, window, cx| this.open_folder(here.clone(), window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .id("entries")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_4()
                    .pt_1()
                    .pb_4()
                    .when(entries.is_empty(), |d| {
                        d.child(div().p_8().text_center().text_color(t.dim).child("No videos here"))
                    })
                    .child(cards),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        anim::begin_frame();
        self.columns = ((f32::from(window.viewport_size().width) - 20.) / 216.).max(1.) as u16;
        // A palette under the mouse in the list is tried on; leaving it brings the saved one back.
        let want = self.peek.filter(|_| self.themes_open).unwrap_or(cx.global::<Settings>().palette());
        if self.on_screen.is_some_and(|p| p != want) {
            self.theme_from = self.shown;
            self.theme_flips += 1;
        }
        self.on_screen = Some(want);
        let now = Theme::of(want);
        let t = match self.theme_from {
            Some(from) => Theme::mix(from, now, anim::enter(("theme-in", self.theme_flips), anim::NORMAL)),
            None => now,
        };
        self.shown = Some(t);
        cx.set_global(t);
        let v = anim::enter(("screen", self.visits), anim::SLOW);
        anim::smooth_scroll(("entries", self.visits), &self.scroll);
        let error = self.error.clone();
        let offer = self.update_offer(t, cx);
        let drop = anim::presence("drop-veil", cx.has_active_drag(), anim::NORMAL);
        let bar = self.titlebar(t, window.is_maximized(), cx).into_any_element();
        let body = match &self.screen {
            Screen::Home => self.home(t, cx).into_any_element(),
            Screen::Folder { path, entries } => self.folder(path, entries, t, cx).into_any_element(),
            Screen::Editor(e) => e.clone().into_any_element(),
        };
        div()
            .id("shell")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .font_family("Segoe UI")
            .line_height(relative(1.35))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let Some(p) = paths.paths().first().cloned() else { return };
                let busy = matches!(&this.screen, Screen::Editor(e) if e.read(cx).exporting());
                if busy {
                    return;
                }
                // Sound files dropped on an open video become its tracks.
                let sound = |p: &PathBuf| {
                    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    ["mp3", "wav", "m4a", "aac", "ogg", "opus", "flac", "wma"].contains(&ext.as_str())
                };
                if let Screen::Editor(e) = &this.screen
                    && sound(&p)
                {
                    let files: Vec<PathBuf> = paths.paths().iter().filter(|p| sound(p)).cloned().collect();
                    e.update(cx, |e, cx| e.add_sounds(files, cx));
                    return;
                }
                if p.is_dir() {
                    this.open_folder(p, window, cx)
                } else {
                    this.open_video(p, window, cx)
                }
            }))
            .child(bar)
            .children(anim::collapse("error", error.is_some(), 0., || {
                div()
                    .mx_4()
                    .p_2()
                    .rounded_md()
                    .bg(t.danger.opacity(0.15))
                    .text_color(t.danger)
                    .text_sm()
                    .child(error.unwrap_or_default())
            }))
            .children(offer)
            // Focus stays off the titlebar: a focusable ancestor marks the press as handled,
            // and GPUI then never drags the window or runs the window buttons.
            .child(
                div()
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .top(px(8. * (1. - v)))
                    .opacity(v)
                    .child(body),
            )
            // While a file is held over the window.
            .when_some(drop, |d, v| {
                d.child(deferred(
                    div().absolute().size_full().p_3().child(
                        div()
                            .size_full()
                            .rounded_xl()
                            .border_2()
                            .border_dashed()
                            .border_color(t.accent)
                            .bg(t.bg.opacity(0.85))
                            .opacity(v)
                            .flex()
                            .flex_col()
                            .gap_3()
                            .items_center()
                            .justify_center()
                            .child(icon("download", t.accent, 40. + 8. * v))
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Let go to open it")),
                    ),
                ).with_priority(2))
            })
            .child(anim::driver())
    }
}

//! Export options, dock and terminal of the editor.
use crate::{
    anim, clipboard, compose,
    editor::{Drag, Editor, Menu, Slide, Tab},
    export::{self, Kind},
    input::TextInput,
    motion::{BLURS, Blur, natural},
    naming::{NAMINGS, Naming},
    presets::{self, Fx, Quality},
    settings::{Options, Settings},
    sound::{self, Fit, Source},
    targets::{self, Saved, TARGETS, Target},
    text,
    theme::{Look, Theme, arrow, button, card, glow, icon, icon_button, key, tip},
    upscale::{UPSCALES, Upscale},
    widgets::{chip, pick_card, segmented, shape_tile, slider, switch},
};
use gpui::{prelude::FluentBuilder, *};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

type Pick = fn(&mut Options, usize);

const OWN: &str = "Type my own…";
const OWN_RATE: &str = "My own";

/// Four steps from a small file to the best picture.
pub const STEPS: [Quality; 4] = [Quality::Low, Quality::Medium, Quality::High, Quality::Best];
/// Speeds the slider sticks to; the field next to it takes any other.
const SPEEDS: [f64; 8] = [0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.];
const WIDTH: f32 = 336.;
/// Slider and switch names of the sound tracks, by place.
const TRACK_IDS: [&str; sound::MOST] = [
    "track-0", "track-1", "track-2", "track-3", "track-4", "track-5", "track-6", "track-7", "track-8", "track-9",
    "track-10", "track-11", "track-12", "track-13", "track-14", "track-15",
];
const FIT_IDS: [&str; sound::MOST] = [
    "fit-0", "fit-1", "fit-2", "fit-3", "fit-4", "fit-5", "fit-6", "fit-7", "fit-8", "fit-9", "fit-10", "fit-11",
    "fit-12", "fit-13", "fit-14", "fit-15",
];
const FITS: [(Fit, &str); 2] = [(Fit::Result, "From the start"), (Fit::Video, "With the video")];

/// Where a speed is on the slider: every doubling is a third of it.
fn speed_at(speed: f64) -> f32 {
    ((speed / 0.5).log2() / 3.).clamp(0., 1.) as f32
}

/// And back.
pub fn speed_of(at: f32) -> f64 {
    let near = SPEEDS.into_iter().find(|s| (speed_at(*s) - at).abs() < 0.03);
    near.unwrap_or_else(|| (0.5 * 8f64.powf(at as f64) * 20.).round() / 20.)
}

fn field(t: &Theme, label: &'static str, hint: Option<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(label))
        .when_some(hint, |d, h| d.child(div().mt(px(-4.)).text_xs().text_color(t.dim).child(h)))
}

/// Small heading over a group of chips.
fn heading(t: &Theme, label: &'static str) -> Div {
    div().text_xs().text_color(t.dim).child(label)
}

fn look_of(target: Target) -> (&'static str, &'static str, &'static str) {
    match target {
        Target::Original => ("film", "Original", "Full quality"),
        Target::Discord => ("chat", "Discord", "Under 20 MB"),
        Target::WhatsApp => ("chat", "WhatsApp", "Under 64 MB"),
        Target::Vertical => ("phone", "Shorts", "Cropped 9:16"),
        Target::Blurred => ("layers", "Shorts", "Blurred edges"),
        Target::TikTok => ("phone", "TikTok", "HD and fps kept"),
    }
}

impl Editor {
    /// Dropdown: `items` are labels, `pick` applies the chosen index.
    #[allow(clippy::too_many_arguments)]
    fn select(
        &self,
        t: Theme,
        which: Menu,
        id: &'static str,
        current: String,
        items: Vec<String>,
        up: bool,
        pick: Pick,
        cx: &mut Context<Self>,
    ) -> Div {
        let items = items.into_iter().map(|i| (i, None)).collect();
        self.list(t, which, id, current, items, up, cx, move |this, i, cx| {
            this.menu = None;
            this.options(cx, |s| pick(&mut s.options, i));
        })
    }

    /// Like `select`, but items can carry a check mark and `pick` decides whether the menu closes.
    #[allow(clippy::too_many_arguments)]
    fn list(
        &self,
        t: Theme,
        which: Menu,
        id: &'static str,
        current: String,
        items: Vec<(String, Option<bool>)>,
        up: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Copy + 'static,
    ) -> Div {
        self.list_in(t, which, id, current, items, vec![], up, cx, pick)
    }

    /// Like `list`; each item and the button are written in the font family of `faces`, when given.
    #[allow(clippy::too_many_arguments)]
    fn list_in(
        &self,
        t: Theme,
        which: Menu,
        id: &'static str,
        current: String,
        items: Vec<(String, Option<bool>)>,
        faces: Vec<&'static str>,
        up: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Copy + 'static,
    ) -> Div {
        let current_face = items.iter().position(|i| i.1 == Some(true)).and_then(|i| faces.get(i).copied());
        let open = self.menu == Some(which);
        let shown = anim::presence(("menu", which as usize), open, if open { anim::SLOW } else { anim::NORMAL });
        let list = move |v: f32, cx: &mut Context<Self>| {
            let size_key = ElementId::from(("menu-size", which as usize));
            let count = items.len();
            let full = anim::unrolled(&size_key, (count as f32 * 27. + 8.).min(340.));
            let content = div()
                .id("menu")
                .relative()
                .flex_none()
                .p_1()
                .max_h(px(340.))
                .overflow_y_scroll()
                .children(items.into_iter().enumerate().map(|(i, (label, on))| {
                    let key = ElementId::from((id, i));
                    // One after the other, the nearest first.
                    let turn = if up { count - 1 - i } else { i } as f32 / count.max(1) as f32;
                    let mine = ((v - 0.45 * turn) / 0.55).clamp(0., 1.);
                    let from = if up { 10. } else { -10. };
                    div()
                        .id(key.clone())
                        .relative()
                        .top(px(from * (1. - mine)))
                        .opacity(mine)
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(t.hover.opacity(anim::hover(&key)))
                        .when_some(on, |d, on| {
                            let c = anim::value(key.clone(), on as u32 as f32, anim::QUICK);
                            d.child(div().size(px(14.)).flex_none().child(icon("check", t.accent, 14.).opacity(c)))
                        })
                        .on_hover(anim::track_hover(key))
                        .child(match faces.get(i) {
                            Some(f) => div().font_family(*f).child(label),
                            None => div().child(label),
                        })
                        .when(open, |d| d.on_click(cx.listener(move |this, _, _, cx| pick(this, i, cx))))
                }));
            let menu = div()
                .when(open, |d| d.occlude())
                .my_1()
                .min_w(px(match which {
                    Menu::Extension => 84.,
                    Menu::TextFont | Menu::TextMotion | Menu::TextStyle | Menu::TextLength => WIDTH - 60.,
                    _ => WIDTH - 34.,
                }))
                .flex()
                .flex_col()
                .when(up, |d| d.justify_end())
                .when(v < 1., |d| d.h(px(full * v + 2.)))
                .overflow_hidden()
                .opacity((v * 2.5).min(1.))
                .rounded_lg()
                .bg(t.raised)
                .border_1()
                .border_color(t.hover)
                .shadow_lg()
                .text_sm()
                .when(open, |d| {
                    d.on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.menu_closed = Some((which, Instant::now()));
                        cx.notify();
                    }))
                })
                .child(div().relative().flex_none().flex().flex_col().child(content).child(anim::measure(size_key)));
            let corner = if up { Corner::BottomLeft } else { Corner::TopLeft };
            deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(1)
        };
        let trigger = button(id, Look::Soft, &t)
            .w_full()
            .justify_between()
            .child(div().min_w_0().truncate().when_some(current_face, |d, f| d.font_family(f)).child(current))
            .child(arrow(ElementId::from(("arrow", which as usize)), open != up, t.dim))
            .on_click(cx.listener(move |this, _, _, cx| {
                let just_closed = this
                    .menu_closed
                    .take()
                    .is_some_and(|(m, at)| m == which && at.elapsed() < Duration::from_millis(400));
                this.menu = (!just_closed && this.menu != Some(which)).then_some(which);
                cx.notify();
            }));
        let d = div().relative().flex().flex_col().min_w_0();
        match (shown, up) {
            (None, _) => d.child(trigger),
            (Some(v), true) => d.child(list(v, cx)).child(trigger),
            (Some(v), false) => d.child(trigger).child(div().absolute().top_full().left_0().child(list(v, cx))),
        }
    }

    /// One group of effects. Several can be on.
    fn effects(
        &self,
        t: Theme,
        id: &'static str,
        all: &'static [Fx],
        range: Range<usize>,
        on: &[String],
        chosen: fn(&mut Options) -> &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        div().flex().flex_wrap().gap(px(6.)).children(range.map(|i| {
            let f = &all[i];
            chip((id, i), f.label, on.iter().any(|x| x == f.id), &t).on_click(cx.listener(move |this, _, _, cx| {
                this.options(cx, |s| presets::toggle(all, chosen(&mut s.options), i))
            }))
        }))
    }

    /// Chip that opens one of the "Type my own" fields, and the field.
    fn own(&self, t: Theme, which: usize, input: &Entity<TextInput>, cx: &mut Context<Self>) -> Div {
        const FIELDS: [&str; 3] = ["own-args", "own-video", "own-audio"];
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().child(chip(("own", which), OWN, self.custom[which], &t).on_click(
                cx.listener(move |this, _, _, cx| this.toggle_custom(which, cx)),
            )))
            .children(anim::collapse(FIELDS[which], self.custom[which], 6., || div().flex().child(input.clone())))
    }

    /// For controls that report an index.
    fn act(
        cx: &Context<Self>,
        f: impl Fn(&mut Self, usize, &mut Context<Self>) + Copy + 'static,
    ) -> impl Fn(usize, &mut App) + Clone + 'static {
        let this = cx.weak_entity();
        move |i, cx| {
            this.update(cx, |this, cx| f(this, i, cx)).ok();
        }
    }

    pub fn drag_slider(
        &self,
        id: &'static str,
        which: Slide,
        at: f32,
        marks: &[f32],
        dimmed: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let held = self.drag == Some(Drag::Slide(which)) && which != Slide::Quality;
        slider(id, at, marks, self.slots[which as usize].clone(), held, dimmed, t).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.drag = Some(Drag::Slide(which));
                this.slide(which, e.position.x, cx);
            }),
        )
    }

    fn stepper(
        &self,
        t: Theme,
        id: &'static str,
        input: &Entity<TextInput>,
        step: f64,
        min: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let bump = |name: &'static str, sign: f64, cx: &mut Context<Self>| {
            let input = input.clone();
            icon_button(SharedString::from(format!("{id}-{name}")), name, Look::Soft, &t).on_click(cx.listener(
                move |this, _, _, cx| {
                    let now: f64 = input.read(cx).text().replace(',', ".").parse().unwrap_or(min);
                    let next = ((now + sign * step).max(min) * 100.).round() / 100.;
                    input.update(cx, |i, cx| i.set_text(export::num(next), cx));
                    this.options(cx, |s| match id {
                        "speed" => s.options.speed = next,
                        "most" => s.options.custom.most_mbps = Some(next.round().max(1.) as u32),
                        _ => s.options.size_mb = next,
                    });
                },
            ))
        };
        div().flex().gap_1().child(bump("minus", -1., cx)).child(input.clone()).child(bump("plus", 1., cx))
    }

    fn check(
        &self,
        t: Theme,
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: fn(&mut Settings),
    ) -> impl IntoElement {
        switch(id, label, on, &t).on_click(cx.listener(move |this, _, _, cx| this.options(cx, flip)))
    }

    fn fold(&self, t: Theme, id: &'static str, label: String, open: bool) -> Stateful<Div> {
        button(id, Look::Soft, &t)
            .w_full()
            .justify_between()
            .child(div().truncate().child(label))
            .child(arrow(ElementId::from((id, 0usize)), open, t.dim))
    }

    /// The right side: tabs, the settings of one, and the export.
    pub fn render_panel(&self, t: Theme, shown: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let o = cx.global::<Settings>().options.clone();
        anim::smooth_scroll(("panel", cx.entity_id()), &self.panel_scroll);
        let content = match self.tab {
            Tab::Quick => self.tab_quick(t, &o, cx),
            Tab::Video => self.tab_video(t, &o, cx),
            Tab::Look => self.tab_look(t, &o, cx),
            Tab::Sound => self.tab_sound(t, &o, cx),
            Tab::Text => self.tab_text(t, cx),
        };
        // Comes from the side its tab is on.
        let v = anim::enter(("tab-in", self.tab as usize), anim::SLOW);
        let from = if self.tab as usize >= self.last_tab as usize { 24. } else { -24. };
        div().flex_none().h_full().w(px((WIDTH + 12.) * shown)).overflow_hidden().child(
            card(&t)
                .ml_3()
                .w(px(WIDTH))
                .h_full()
                .opacity(shown)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.render_tabs(t, &o, cx))
                .child(
                    div()
                        .id("panel")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.panel_scroll)
                        .child(
                            content
                                .relative()
                                .left(px(from * (1. - v)))
                                .opacity(v)
                                .flex()
                                .flex_col()
                                .gap(px(18.))
                                .w_full()
                                .p_4(),
                        ),
                )
                .child(self.render_export(t, &o, cx)),
        )
    }

    fn render_tabs(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> impl IntoElement {
        let at = anim::value("tab-at", self.tab as usize as f32 / 5., anim::SLOW);
        let count = |n: &[bool]| n.iter().filter(|x| **x).count();
        let changed = [
            0,
            count(&[o.backdrop.is_some(), o.resolution.is_some(), o.fps.is_some()]),
            count(&[o.upscale.on(), o.blur != Blur::Off, self.custom[1]]) + o.video_fx.len(),
            count(&[o.no_audio, self.custom[2], !sound::plain(&self.tracks)]) + o.audio_fx.len(),
            self.texts.len(),
        ];
        let tabs = [
            (Tab::Quick, "bolt", "Quick"),
            (Tab::Video, "sliders", "Video"),
            (Tab::Look, "wand", "Look"),
            (Tab::Sound, "volume", "Sound"),
            (Tab::Text, "text", "Text"),
        ];
        div().flex_none().p_2().border_b_1().border_color(t.border).child(
            div()
                .relative()
                .flex()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(relative(at))
                        .w(relative(0.2))
                        .h_full()
                        .px(px(2.))
                        .child(div().size_full().rounded_lg().bg(t.accent.opacity(0.15))),
                )
                .children(tabs.into_iter().zip(changed).enumerate().map(|(i, ((tab, pic, name), n))| {
                    let id = ElementId::from(("tab", i));
                    let on = anim::value(id.clone(), (self.tab == tab) as u32 as f32, anim::NORMAL);
                    let over = anim::hover(&id);
                    let color = anim::mix(anim::mix(t.dim, t.text, over), t.accent, on);
                    let mark = anim::presence(("tab-mark", i), n > 0, anim::NORMAL);
                    div()
                        .id(id.clone())
                        .relative()
                        .flex_1()
                        .flex_basis(px(0.))
                        .h(px(50.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(3.))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(color)
                        .on_hover(anim::track_hover(id))
                        .child(div().relative().top(px(-1.5 * over * (1. - on))).child(icon(pic, color, 18.)))
                        .child(name)
                        .when_some(mark, |d, v| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(3.))
                                    .left(relative(0.5))
                                    .ml(px(7.))
                                    .min_w(px(15.))
                                    .h(px(15.))
                                    .px(px(3.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(t.accent)
                                    .opacity(v)
                                    .text_color(t.on_accent)
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::BOLD)
                                    .when(n > 0, |d| d.child(n.to_string())),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
                })),
        )
    }

    fn tab_quick(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let keep = self.timeline.kept();
        let kind = export::kind(&o.output_ext);
        let s = cx.global::<Settings>().clone();
        let target = self.target.as_ref().filter(|(_, then)| targets::same(then, o)).map(|(t, _)| *t);
        let target_hint = match target {
            None => "Sets size, quality and format in one go".to_string(),
            Some(Target::Vertical | Target::Blurred) if export::out_duration(o, &keep) > 180. => {
                "Over 3 minutes: too long for Shorts".to_string()
            }
            Some(_) => {
                let size = match o.resolution.and(self.canvas(cx)) {
                    Some((w, h)) => format!("{w} × {h}"),
                    None => "source size".into(),
                };
                let fps = o.fps.map_or("source fps".into(), |f| format!("{f} fps"));
                format!("mp4, {size}, {fps}")
            }
        };
        let tile = |i: usize, cx: &mut Context<Self>| {
            let which = TARGETS[i].0;
            let (pic, name, note) = look_of(which);
            pick_card(("target", i), pic, name, note, target == Some(which), &t)
                .tooltip(tip(TARGETS[i].1, None))
                .on_click(cx.listener(move |this, _, _, cx| this.aim(which, cx)))
        };
        let pair = |a: usize, cx: &mut Context<Self>| {
            let (l, r) = (tile(a, cx), tile(a + 1, cx));
            div().flex().gap_2().child(l.flex_1().flex_basis(px(0.))).child(r.flex_1().flex_basis(px(0.)))
        };
        let (mine, last, now) = (s.mine.clone(), s.last_export.clone(), Saved::of(o));
        let saved = mine.contains(&now);
        let card = |i: usize, cx: &mut Context<Self>| {
            let c = mine[i].clone();
            let x = ElementId::from(("mine-x", i));
            let over = anim::hover(&x);
            pick_card(("mine", i), "bookmark", c.name(), c.note(), c == now, &t)
                .tooltip(tip(c.details(), None))
                .child(
                    div()
                        .id(x.clone())
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(18.))
                        .rounded_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(t.hover.opacity(over))
                        .on_hover(anim::track_hover(x))
                        .tooltip(tip("Remove this card", None))
                        // On the press: a click here would also reach the card under it.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_card(i, cx);
                            }),
                        )
                        .child(icon("x", anim::mix(t.dim, t.text, over), 11.)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.use_card(c.clone(), cx)))
        };
        let mine_rows = (0..mine.len()).step_by(2).map(|i| {
            let row = div().flex().gap_2().child(card(i, cx).flex_1().flex_basis(px(0.)));
            match i + 1 < mine.len() {
                true => row.child(card(i + 1, cx).flex_1().flex_basis(px(0.))),
                false => row.child(div().flex_1().flex_basis(px(0.))),
            }
        });
        let mine_rows = mine_rows.collect::<Vec<_>>();
        let same_last = last.as_ref().is_some_and(|l| *l == now);
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child({
                let c = chip("same-last", "Same as last export", same_last, &t).child(icon("history", t.dim, 13.));
                match last {
                    Some(l) => c.tooltip(tip(l.details(), None)).on_click(cx.listener(move |this, _, _, cx| this.use_card(l.clone(), cx))),
                    None => c.opacity(0.4).tooltip(tip("Nothing exported yet", None)),
                }
            })
            .child(
                chip("save-card", if saved { "Saved as a card" } else { "Save as my card" }, saved, &t)
                    .child(icon("bookmark", t.dim, 13.))
                    .tooltip(tip("Keep these export settings as a card here", None))
                    .on_click(cx.listener(|this, _, _, cx| this.save_card(cx))),
            );
        // Folds like the groups of the Sound tab; the heading says what is picked.
        let open = s.targets_open;
        let picked = match target {
            Some(x) => Some(look_of(x).1.to_string()),
            None => mine.iter().find(|c| **c == now).map(|c| c.name()),
        };
        let label = picked.map_or("Make it for".to_string(), |p| format!("Make it for  ·  {p}"));
        let heading = self.fold(t, "fold-targets", label, open).w(px(WIDTH - 32.)).on_click(cx.listener(|this, _, _, cx| {
            this.options(cx, |s| s.targets_open = !s.targets_open);
        }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_xs().text_color(t.dim).child(target_hint))
            .child(div().flex().gap_2().child(tile(0, cx).flex_1().flex_basis(px(0.))).child(tile(5, cx).flex_1().flex_basis(px(0.))))
            .child(pair(1, cx))
            .child(pair(3, cx))
            .children(mine_rows)
            .child(actions);
        let targets = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(heading)
            .children(anim::collapse("targets-body", open, 8., || body));

        let marks = [0., 1. / 3., 2. / 3., 1.];
        let speed = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Speed"))
                    .child(div().w(px(150.)).child(self.stepper(t, "speed", &self.inputs.speed, 0.05, 0.5, cx))),
            )
            .child(self.drag_slider("speed-slider", Slide::Speed, speed_at(o.speed), &marks, false, &t, cx))
            .child(div().relative().h(px(16.)).mx(px(9.)).text_xs().children([0.5, 1., 2., 4.].map(|s: f64| {
                let on = o.speed == s;
                let id = ElementId::from(("speed-mark", (s * 10.) as usize));
                let over = anim::hover(&id);
                div()
                    .id(id.clone())
                    .absolute()
                    .left(relative(speed_at(s)))
                    .ml(px(-16.))
                    .w(px(32.))
                    .text_center()
                    .cursor_pointer()
                    .text_color(if on { t.accent } else { anim::mix(t.dim, t.text, over) })
                    .on_hover(anim::track_hover(id))
                    .child(format!("{}x", export::num(s)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_speed(s, true, cx)))
            })));

        let info = self.info.clone().unwrap_or_default();
        let tiktok_hint = match self.canvas(cx) {
            _ if !export::has_audio(o, &info, &self.tracks) => "Needs sound: this export has none",
            Some((w, h)) if w.min(h) > 1080 => "Over 1080p: TikTok makes its own copy anyway",
            _ if o.tiktok_patch => "TikTok shows this file as it is, at its own fps",
            _ => "Off: TikTok makes its own 540p 30 fps copy",
        };
        let tiktok = field(&t, "TikTok", None)
            .child(self.check(t, "tiktok-patch", "Stop TikTok re-compressing it", o.tiktok_patch, cx, |s| {
                s.options.tiktok_patch = !s.options.tiktok_patch
            }))
            .child(div().text_xs().text_color(t.dim).child(tiktok_hint));

        div()
            .child(targets)
            .child(speed)
            .when(o.output_ext == "mp4" && (target == Some(Target::TikTok) || o.tiktok_patch), |d| d.child(tiktok))
            .child(
                field(&t, "When exporting", None)
                    .child(self.check(t, "copy-after", "Copy the file when done", s.copy_after, cx, |s| {
                        s.copy_after = !s.copy_after
                    }))
                    .child(self.check(t, "remember", "Save to the same folder, don't ask", s.remember_save_dir, cx, |s| {
                        s.remember_save_dir = !s.remember_save_dir
                    })),
            )
            .when(kind == Kind::Image, |d| {
                d.child(div().text_xs().text_color(t.dim).child("Images save the frame at the playhead."))
            })
    }

    /// Quality: the slider, the special picks and what each of them asks for. Folds in the Video tab.
    fn quality_box(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let info = self.info.clone().unwrap_or_default();
        let keep = self.timeline.kept();
        let kind = export::kind(&o.output_ext);
        let enc = export::effective_encoder(o);
        let quality_hint = match (kind, enc) {
            (Kind::Image, _) if o.output_ext == "png" => "png is always lossless".to_string(),
            (Kind::Image, _) => o.quality.label().to_string(),
            (_, "copy") => "Not used with copy".to_string(),
            _ => o.quality.label().to_string(),
        };
        let size_hint = match (kind, enc) {
            (Kind::Image, _) => "Not used for images".to_string(),
            _ if o.output_ext == "webp" => "Not used for webp".to_string(),
            (_, "copy") => "Not used with copy".to_string(),
            _ => {
                let kbps = export::target_kbps(o, &info, &keep, &self.tracks).max(0.);
                format!("Video capped at {kbps:.0} kb/s, {:.1} s", export::out_duration(o, &keep))
            }
        };
        let step = STEPS.iter().position(|q| *q == o.quality);
        let marks = [0., 1. / 3., 2. / 3., 1.];
        let place = step.unwrap_or(1) as f32 / 3.;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_xs().text_color(t.dim).child(quality_hint))
            .child(self.drag_slider("quality", Slide::Quality, place, &marks, step.is_none(), &t, cx))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mt(px(-6.))
                    .text_xs()
                    .text_color(t.dim)
                    .child("Small file")
                    .child("Best picture"),
            )
            .child({
                let chip = |id: &'static str, q: Quality, label: &'static str, cx: &mut Context<Self>| {
                    chip(id, label, o.quality == q, &t).on_click(cx.listener(move |this, _, _, cx| {
                        // Again: back to the slider.
                        this.options(cx, |s| s.options.quality = if s.options.quality == q { Quality::High } else { q })
                    }))
                };
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(chip("fast", Quality::Fast, "Fast export", cx))
                    .child(chip("limit", Quality::SizeLimit, "Limit the file size", cx))
                    .child(chip("custom", Quality::Custom, "Custom", cx))
            })
            .children(anim::collapse("custom-body", o.quality == Quality::Custom, 6., || {
                let c = o.custom;
                let speed_items = presets::SPEEDS.iter().map(|s| s.to_string()).collect();
                let sound_items = presets::SOUNDS.iter().map(|s| s.1.to_string()).collect();
                let most_items = presets::MOST_MBPS
                    .iter()
                    .map(|m| (presets::most_label(*m), Some(!self.most_own && c.most_mbps == *m)))
                    .chain(std::iter::once((OWN_RATE.to_string(), Some(self.most_own))))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        field(&t, "Picture", Some(format!("{}%", c.picture)))
                            .child(self.drag_slider("picture", Slide::Picture, c.picture as f32 / 100., &[0., 0.25, 0.5, 0.75, 1.], false, &t, cx))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .mt(px(-6.))
                                    .text_xs()
                                    .text_color(t.dim)
                                    .child("Small file")
                                    .child("Best picture"),
                            ),
                    )
                    .child(field(&t, "Export speed", Some("Slower makes the same picture smaller".into())).child(self.select(
                        t,
                        Menu::CustomSpeed,
                        "custom-speed",
                        presets::SPEEDS[c.speed.min(4)].into(),
                        speed_items,
                        false,
                        |o, i| o.custom.speed = i,
                        cx,
                    )))
                    .child(field(&t, "Sound", None).child(self.select(
                        t,
                        Menu::CustomSound,
                        "custom-sound",
                        c.sound_label(),
                        sound_items,
                        false,
                        |o, i| o.custom.sound = presets::SOUNDS[i].0,
                        cx,
                    )))
                    .child(
                        field(&t, "Highest bit rate", Some("Busy scenes stay under it; the rest looks the same".into()))
                            .child(self.list(
                                t,
                                Menu::CustomMost,
                                "custom-most",
                                if self.most_own { format!("{OWN_RATE} ({})", presets::most_label(c.most_mbps)) } else { presets::most_label(c.most_mbps) },
                                most_items,
                                true,
                                cx,
                                |this, i, cx| {
                                    this.menu = None;
                                    this.most_own = i == presets::MOST_MBPS.len();
                                    let rate = match presets::MOST_MBPS.get(i) {
                                        Some(r) => *r,
                                        None => this.typed_most(cx).or(Some(30)),
                                    };
                                    if this.most_own {
                                        let shown = export::num(rate.unwrap_or(30) as f64);
                                        this.inputs.most.update(cx, |i, cx| i.set_text(shown, cx));
                                    }
                                    this.options(cx, |s| s.options.custom.most_mbps = rate);
                                },
                            ))
                            .children(anim::collapse("most-own", self.most_own, 6., || {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().child(self.stepper(t, "most", &self.inputs.most, 5., 1., cx)))
                                    .child(div().flex_none().text_sm().text_color(t.dim).child("Mb/s"))
                            })),
                    )
            }))
            .children(anim::collapse("limit-body", o.quality == Quality::SizeLimit, 6., || {
                field(&t, "Max file size (MB)", Some(size_hint))
                    .child(self.stepper(t, "size", &self.inputs.size, 1., 0.5, cx))
            }));
        let open = cx.global::<Settings>().quality_open;
        let heading = self.fold(t, "fold-quality", match o.quality {
            Quality::SizeLimit => format!("Quality  ·  up to {} MB", export::num(o.size_mb)),
            Quality::Custom => "Quality  ·  my own".to_string(),
            q => format!("Quality  ·  {}", q.label().split(',').next().unwrap_or_default().to_lowercase()),
        }, open)
            .w(px(WIDTH - 32.))
            .on_click(cx.listener(|this, _, _, cx| this.options(cx, |s| s.quality_open = !s.quality_open)));
        div().flex().flex_col().gap(px(8.)).mb(px(18.)).child(heading).children(anim::collapse("quality-body", open, 8., || body))
    }

    fn tab_video(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let args_open = cx.global::<Settings>().args_open;
        let info = self.info.clone().unwrap_or_default();
        let enc = export::effective_encoder(o);
        let name = self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let enc_hint = if enc != o.encoder {
            format!("{} needs AV1: {enc} is used", o.output_ext)
        } else if enc == "copy" {
            "No re-encode: cuts land on keyframes".to_string()
        } else if enc.contains("265") || enc.contains("hevc") {
            "h265: same picture in a smaller file".to_string()
        } else {
            "h264 plays everywhere".to_string()
        };
        // Always one line: a hint that comes and goes would move the open list under the mouse.
        let fps_hint = match o.fps.filter(|f| info.fps > 0. && *f as f64 > info.fps + 0.5) {
            Some(f) => format!("{f} is above the source ({}): no extra detail", export::num(info.fps)),
            None => "More is smoother and makes a bigger file".to_string(),
        };
        let fps_items = std::iter::once("Source".to_string()).chain(export::FPS.iter().map(|f| f.to_string())).collect();
        let res_items = std::iter::once("Source".to_string())
            .chain(export::RESOLUTIONS.iter().map(|(w, h)| format!("{w} × {h}")))
            .collect();
        let mut shapes = vec![(None, "Original".to_string())];
        shapes.extend(compose::SHAPES.iter().map(|((w, h), _)| (Some((*w, *h)), format!("{w}:{h}"))));
        let shapes: Vec<_> = shapes
            .into_iter()
            .enumerate()
            .map(|(i, (ratio, label))| {
                shape_tile(("shape", i), ratio, label, o.backdrop == ratio, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.options(cx, |s| s.options.backdrop = ratio)))
            })
            .collect();
        let shape_hint = match o.backdrop {
            None => "As it is, or whole over blurred edges",
            r => compose::shape_label(r),
        };
        let row = |k: &'static str, v: String| {
            div().flex().gap_2().text_xs().child(div().w(px(70.)).flex_none().text_color(t.dim).child(k)).child(v)
        };
        div()
            .child(self.quality_box(t, o, cx))
            .child(field(&t, "Shape", Some(shape_hint.into())).child(div().flex().gap(px(6.)).children(shapes)))
            .child(field(&t, "Resolution", Some("Fits inside, keeps the shape".into())).child(self.select(
                t,
                Menu::Resolution,
                "resolution",
                match o.resolution {
                    Some((w, h)) => format!("{w} × {h}"),
                    None if info.width == 0 => "Source".into(),
                    None => format!("Source ({} × {})", info.width, info.height),
                },
                res_items,
                false,
                |o, i| o.resolution = i.checked_sub(1).map(|i| export::RESOLUTIONS[i]),
                cx,
            )))
            .child(field(&t, "Frames per second", Some(fps_hint)).child(self.select(
                t,
                Menu::Fps,
                "fps",
                match o.fps {
                    Some(f) => f.to_string(),
                    None if info.fps <= 0. => "Source".into(),
                    None => format!("Source ({})", export::num(info.fps)),
                },
                fps_items,
                false,
                |o, i| o.fps = i.checked_sub(1).map(|i| export::FPS[i]),
                cx,
            )))
            .child(field(&t, "Encoder", Some(enc_hint)).child(self.select(
                t,
                Menu::Encoder,
                "encoder",
                o.encoder.clone(),
                export::ENCODERS.iter().map(|e| e.to_string()).collect(),
                false,
                |o, i| o.encoder = export::ENCODERS[i].into(),
                cx,
            )))
            .when(o.output_ext == "webp" && o.quality == Quality::SizeLimit, |d| {
                d.child(self.small_number(t, "webp-quality", "webp quality (0–100)", o.webp_quality, cx, |o, up| {
                    o.webp_quality = if up { (o.webp_quality + 5).min(100) } else { o.webp_quality.saturating_sub(5) }
                }))
            })
            .when(o.output_ext == "webp", |d| {
                d.child(self.small_number(t, "level", "webp compression (0–6)", o.webp_level, cx, |o, up| {
                    o.webp_level = if up { (o.webp_level + 1).min(6) } else { o.webp_level.saturating_sub(1) }
                }))
            })
            .child(field(&t, "Source", Some(name)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .bg(t.raised)
                    .child(row("Video", info.codec.clone()))
                    .child(row("Size", format!("{} × {}", info.width, info.height)))
                    .child(row("FPS", export::num(info.fps)))
                    .child(row("Audio", if info.has_audio { info.audio_codec.clone() } else { "none".into() }))
                    .child(row("Bitrate", format!("{} kb/s", info.bitrate_kbps)))
                    .child(row("Length", format!("{} s", export::num(info.duration)))),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.fold(t, "args", "ffmpeg arguments".into(), args_open).on_click(cx.listener(
                        |this, _, _, cx| this.options(cx, |s| s.args_open = !s.args_open),
                    )))
                    .children(anim::collapse("args-body", args_open, 8., || self.render_args(t, cx)))
                    .child(
                        button("terminal", Look::Soft, &t)
                            .w_full()
                            .child(icon("terminal", t.text, 16.))
                            .child("Terminal / encoder help")
                            .on_click(cx.listener(|this, _, _, cx| this.open_terminal(cx))),
                    ),
            )
    }

    /// The whole command, part by part; each can be left out.
    fn render_args(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let own = self.own(t, 0, &self.inputs.args, cx);
        let groups = match self.job_groups(cx) {
            Err(e) => return div().text_xs().text_color(t.warn).child(e),
            Ok((groups, _)) => groups,
        };
        let rows = groups.into_iter().enumerate().map(|(i, g)| {
            let off = self.disabled.contains(&g.key);
            let key = g.key.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_1p5()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(off, |d| d.text_color(t.dim).line_through())
                        .child(g.tokens.join(" ")),
                )
                .when(!g.required, |d| {
                    d.child(
                        button(("arg", i), Look::Ghost, &t)
                            .h(px(22.))
                            .px_2()
                            .text_xs()
                            .child(if off { "On" } else { "Off" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.disabled.remove(&key) {
                                    this.disabled.insert(key.clone());
                                }
                                cx.notify();
                            })),
                    )
                })
        });
        let rows = div().rounded_lg().bg(t.raised).text_xs().p_1().children(rows.collect::<Vec<_>>());
        div().flex().flex_col().gap_2().child(rows).child(own)
    }

    /// copy passes the picture and sound through untouched.
    fn no_fx(o: &Options) -> bool {
        export::effective_encoder(o) == "copy" && export::kind(&o.output_ext) != Kind::Image
    }

    fn tab_look(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let no_fx = Self::no_fx(o);
        let ai_hint = match o.upscale {
            Upscale::Off => "Doubles the size, clearer than plain scaling",
            _ if no_fx => "copy cannot use this: pick an encoder",
            u if !u.possible().on() => "Needs a DirectX 12 graphics card: off here",
            Upscale::Sharp => "Export only and slowest. Can look painted",
            _ => "In the export only, which takes much longer",
        };
        let blur_hint = match o.blur {
            Blur::Off => "Makes fast movement look smoother",
            _ if no_fx => "copy cannot use effects: pick an encoder",
            Blur::Blend => "Lays neighbouring frames over each other",
            _ if natural() => "Shown live. Exports take longer",
            _ => "Needs an NVIDIA RTX card: blends frames here",
        };
        let fx_hint = if no_fx { "copy cannot use effects: pick an encoder" } else { "Pick any number. Shown live" };
        let group = |label: &'static str, range: Range<usize>, cx: &mut Context<Self>| {
            div().flex().flex_col().gap(px(6.)).child(heading(&t, label)).child(self.effects(
                t,
                "video-fx",
                &presets::VIDEO,
                range,
                &o.video_fx,
                |o| &mut o.video_fx,
                cx,
            ))
        };
        let some = !o.video_fx.is_empty();
        div()
            .child(field(&t, "AI upscale", Some(ai_hint.into())).child(segmented(
                "upscale",
                &UPSCALES.map(|u| u.1),
                UPSCALES.iter().position(|u| u.0 == o.upscale),
                &t,
                Self::act(cx, |this, i, cx| this.options(cx, |s| s.options.upscale = UPSCALES[i].0)),
            )))
            .child(field(&t, "Motion blur", Some(blur_hint.into())).child(segmented(
                "blur",
                &BLURS.map(|b| b.1),
                BLURS.iter().position(|b| b.0 == o.blur),
                &t,
                Self::act(cx, |this, i, cx| {
                    let fast = this.info.as_ref().is_some_and(|i| i.fps > 60.5);
                    this.options(cx, |s| {
                        s.options.blur = BLURS[i].0;
                        // The frames above 60 become the blur.
                        if fast && s.options.blur != Blur::Off && s.options.fps.is_none() {
                            s.options.fps = Some(60);
                        }
                    });
                }),
            )))
            .child(
                field(&t, "Video effects", Some(fx_hint.into()))
                    .relative()
                    .child(self.clear(t, "clear-video", some, cx, |o| o.video_fx.clear()))
                    .gap(px(10.))
                    .child(group("Light and color", 5..10, cx))
                    .child(group("Detail", 10..14, cx))
                    .child(group("Turn", 0..5, cx))
                    .child(group("Fade", 14..16, cx))
                    .child(self.fade_field(t, false, o, cx))
                    .child(self.own(t, 1, &self.inputs.video, cx)),
            )
    }

    /// How long the fades that are on last and where they lie: of the sound or of the picture.
    fn fade_field(&self, t: Theme, audio: bool, o: &Options, cx: &mut Context<Self>) -> Div {
        const LENS: [(f64, &str); 4] = [(0.5, "0.5 s"), (1., "1 s"), (2., "2 s"), (3., "3 s")];
        const IDS: [[&str; 2]; 2] = [["fade-len-v0", "fade-len-v1"], ["fade-len-a0", "fade-len-a1"]];
        const PLACE: [[&str; 2]; 2] = [["fade-at-v0", "fade-at-v1"], ["fade-at-a0", "fade-at-a1"]];
        const RESET: [[&str; 2]; 2] = [["fade-re-v0", "fade-re-v1"], ["fade-re-a0", "fade-re-a1"]];
        let (on, times) = if audio { (&o.audio_fx, o.audio_fades) } else { (&o.video_fx, o.video_fades) };
        let total = self.result_length(cx);
        let labels = LENS.map(|l| l.1);
        let small = |id: &'static str, text: &'static str, hint: &'static str| {
            button(id, Look::Ghost, &t).h(px(22.)).px_2().text_xs().text_color(t.accent).child(text).tooltip(tip(hint, None))
        };
        let rows: Vec<Div> = (0..2)
            .filter(|&k| on.iter().any(|x| x == ["fade-in", "fade-out"][k]))
            .map(|k| {
                let f = times[k];
                let (a, z) = f.span(k == 1, total);
                let (a, z) = (self.timeline_at(a, cx), self.timeline_at(z, cx));
                let name = if k == 0 { "In" } else { "Out" };
                let place = small(
                    PLACE[audio as usize][k],
                    if k == 0 { "Start at playhead" } else { "End at playhead" },
                    if k == 0 { "The fade in starts where the playhead is" } else { "The fade out ends where the playhead is" },
                )
                .on_click(cx.listener(move |this, _, _, cx| this.fade_to_playhead(audio, k, cx)));
                let reset = (f != Default::default()).then(|| {
                    small(RESET[audio as usize][k], "Reset", "Half a second, at the very start or end")
                        .on_click(cx.listener(move |this, _, _, cx| this.reset_fade(audio, k, cx)))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(t.dim).child(format!(
                                "{name}: {} to {}",
                                crate::editor::clock_at(a),
                                crate::editor::clock_at(z)
                            )))
                            .child(place)
                            .children(reset),
                    )
                    .child(segmented(
                        IDS[audio as usize][k],
                        &labels,
                        LENS.iter().position(|l| (l.0 - f.len).abs() < 0.01),
                        &t,
                        Self::act(cx, move |this, i, cx| this.set_fade_len(audio, k, LENS[i].0, cx)),
                    ))
            })
            .collect();
        let some = !rows.is_empty();
        div().flex().flex_col().gap(px(8.)).children(rows).when(some, |d| {
            d.child(div().text_xs().text_color(t.dim).child("Or drag the dots at its ends on the timeline"))
        })
    }

    /// "Clear" in the corner of a field, there while something is on.
    fn clear(&self, t: Theme, id: &'static str, some: bool, cx: &mut Context<Self>, f: fn(&mut Options)) -> Div {
        let v = anim::presence(id, some, anim::NORMAL);
        div().absolute().top(px(-4.)).right_0().when_some(v, |d, v| {
            d.child(
                button(id, Look::Ghost, &t)
                    .h(px(24.))
                    .px_2()
                    .opacity(v)
                    .text_xs()
                    .text_color(t.accent)
                    .child("Clear")
                    .on_click(cx.listener(move |this, _, _, cx| this.options(cx, |s| f(&mut s.options)))),
            )
        })
    }

    fn tab_sound(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let info = self.info.clone().unwrap_or_default();
        let hint = if !export::has_audio(o, &info, &self.tracks) {
            "Not used: the export has no sound"
        } else if Self::no_fx(o) {
            "copy cannot use effects: pick an encoder"
        } else {
            "Pick any number. Heard live"
        };
        let group = |label: &'static str, range: Range<usize>, cx: &mut Context<Self>| {
            div().flex().flex_col().gap(px(6.)).child(heading(&t, label)).child(self.effects(
                t,
                "audio-fx",
                &presets::AUDIO,
                range,
                &o.audio_fx,
                |o| &mut o.audio_fx,
                cx,
            ))
        };
        let some = !o.audio_fx.is_empty();
        let heard = self.tracks.iter().filter(|x| x.on).count();
        let tracks = match self.tracks.len() {
            0 => "Tracks".to_string(),
            n => format!("Tracks  ·  {heard} of {n} on"),
        };
        let effects = match o.audio_fx.len() {
            0 => "Audio effects".to_string(),
            n => format!("Audio effects  ·  {n} on"),
        };
        let fx = div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_xs().text_color(t.dim).child(hint))
                .child(self.clear(t, "clear-audio", some, cx, |o| o.audio_fx.clear()))
                .child(group("Loudness", 0..4, cx))
                .child(group("Clean up and tone", 4..8, cx))
                .child(group("Fade", 8..10, cx))
                .child(self.fade_field(t, true, o, cx))
                .child(self.own(t, 2, &self.inputs.audio, cx));
        let list = self.tracks_field(t, o, cx);
        let remove = self.check(t, "no-audio", "Remove audio", o.no_audio, cx, |s| s.options.no_audio = !s.options.no_audio).into_any_element();
        let (fold_tracks, fold_fx) = (self.sound_fold(t, 0, tracks, cx), self.sound_fold(t, 1, effects, cx));
        let open = cx.global::<Settings>().sound_open;
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(remove)
            .child(fold_tracks)
            .children(anim::collapse("tracks-body", open[0], 8., || list))
            .child(fold_fx)
            .children(anim::collapse("fx-body", open[1], 8., || fx))
    }

    /// The heading of a group in the Sound tab; it opens and closes the group.
    fn sound_fold(&self, t: Theme, which: usize, label: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = ["fold-tracks", "fold-fx"][which];
        // The panel's width less its padding: a percentage does not reach through the scroll area.
        let open = cx.global::<Settings>().sound_open[which];
        self.fold(t, id, label, open).w(px(WIDTH - 32.)).on_click(cx.listener(move |this, _, _, cx| {
            this.options(cx, |s| s.sound_open[which] = !s.sound_open[which])
        }))
    }

    /// The video's own tracks and added sound files, each with its volume.
    fn tracks_field(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> Div {
        let inside = self.tracks.iter().filter(|x| !matches!(x.source, Source::File(_))).count();
        let hint = if o.no_audio {
            "Not used: the export has no sound"
        } else if Self::no_fx(o) && !sound::plain(&self.tracks) && sound::single(&self.tracks).is_none() {
            "copy keeps one track as it is: pick an encoder"
        } else if self.tracks.iter().any(|x| x.mix) {
            "All Audio has the others mixed in: it turns them off, and they turn it off. Heard live"
        } else if inside > 1 {
            "One track per program. Heard live"
        } else {
            "Add music or a voice. Heard live"
        };
        let hint = match self.tracks.iter().any(|x| x.is_file()) {
            true => format!("{hint}. On the timeline: click a piece, drag its ends to trim it, drag a file's piece to move it"),
            false => format!("{hint}. On the timeline: click a piece, drag its ends to trim it"),
        };
        let files = self.tracks.iter().any(|x| matches!(x.source, Source::File(_)));
        let rows = self.tracks.iter().enumerate().map(|(i, x)| {
            let file = matches!(x.source, Source::File(_));
            let held = self.drag == Some(Drag::Track(i));
            let percent = format!("{:.0}%", x.volume * 100.);
            let row = div()
                .flex()
                .items_center()
                .gap_1()
                .h(px(32.))
                .child(
                    icon_button(("track-on", i), if x.on { "volume" } else { "mute" }, Look::Ghost, &t)
                        .tooltip(tip(if x.on { "Leave this track out" } else { "Use this track" }, None))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_track(i, cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(if x.on { t.text } else { t.dim })
                        .child(x.name.clone()),
                )
                .child(
                    div().w(px(92.)).flex_none().child(
                        slider(TRACK_IDS[i], x.volume / sound::LOUDEST, &[0.5], self.track_slots[i].clone(), held, !x.on, &t)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    this.sound_checkpoint();
                                    this.drag = Some(Drag::Track(i));
                                    this.slide_track(i, e.position.x);
                                    cx.notify();
                                }),
                            ),
                    ),
                )
                .child(div().w(px(38.)).flex_none().text_xs().text_right().text_color(t.dim).child(percent))
                .when(file, |d| {
                    d.child(
                        icon_button(("track-x", i), "x", Look::Ghost, &t)
                            .tooltip(tip("Remove this file", None))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_track(i, cx))),
                    )
                })
                // Sliders line up with those of the files.
                .when(files && !file, |d| d.child(div().w(px(32.)).flex_none()));
            let fit = FITS.iter().position(|f| f.0 == x.fit);
            let labels = FITS.map(|f| f.1);
            div().flex().flex_col().gap_1().child(row).when(file, |d| {
                d.child(div().pl(px(36.)).child(segmented(
                    FIT_IDS[i],
                    &labels,
                    fit,
                    &t,
                    Self::act(cx, move |this, k, cx| this.set_fit(i, FITS[k].0, cx)),
                )))
            })
        });
        let full = self.tracks.len() >= sound::MOST;
        div().flex().flex_col().gap(px(6.)).child(div().text_xs().text_color(t.dim).child(hint)).children(rows).child(
            div().flex().child(
                button("add-sound", Look::Soft, &t)
                    .px_3()
                    .gap_2()
                    .text_sm()
                    .when(full, |d| d.opacity(0.5))
                    .child(icon("plus", t.text, 14.))
                    .child("Add sound file…")
                    .tooltip(tip("Music or a recorded voice. Dropping a file here works too", None))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !full {
                            this.browse_sounds(window, cx)
                        }
                    })),
            ),
        )
    }

    fn tab_text(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let rows = self.texts.iter().map(|x| {
            let key = ElementId::from(("text-row", x.id as usize));
            let on = anim::value(key.clone(), (Some(x.id) == self.picked) as u32 as f32, anim::NORMAL);
            let over = anim::hover(&key);
            let id = x.id;
            let label = if x.empty() { "Empty".to_string() } else { x.content.clone() };
            div()
                .id(key.clone())
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(36.))
                .rounded_lg()
                .border_1()
                .border_color(anim::mix(t.raised, t.accent, on))
                .bg(anim::mix(t.raised, t.hover, over * 0.6))
                .text_sm()
                .cursor_pointer()
                .on_hover(anim::track_hover(key))
                .child(icon("text", anim::mix(t.dim, t.accent, on.max(over)), 14.))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(label))
                .child(
                    div().flex_none().text_xs().text_color(t.dim).child(format!("{:.1} – {:.1} s", x.start, x.end)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_text(id, cx)))
        });
        let rows = rows.collect::<Vec<_>>();
        div()
            .child(
                div().flex().child(
                    button("panel-add-text", Look::Soft, &t)
                        .flex_1()
                        .h(px(38.))
                        .child(icon("plus", t.accent, 16.))
                        .child("Add text")
                        .on_click(cx.listener(|this, _, window, cx| this.add_text(window, cx))),
                ),
            )
            .children(anim::collapse("text-panel", self.picked.is_some(), 18., || self.render_text(t, cx)))
            .child(div().mt(px(18.)).child(self.captions_box(t, cx)))
            .map(|d| match rows.is_empty() {
                true => d.child(
                    div()
                        .p_4()
                        .text_sm()
                        .text_center()
                        .text_color(t.dim)
                        .child("Titles and captions over the video. A new one starts where the playhead is."),
                ),
                false => d.child(field(&t, "On this video", None).children(rows)),
            })
    }

    /// Captions from what is said: model, language, and what to do with them.
    fn captions_box(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        use crate::captions::{self as cap, LANGUAGES, MODELS};
        let model = self.caption_model(cx);
        let lang = cx.global::<Settings>().caption_language.min(LANGUAGES.len() - 1);
        let ready = cap::ready(model);
        let busy = self.captions.busy();
        let percent = (self.captions.progress() * 100.).floor() as u32;
        let label = match (&self.captions.download, &self.captions.job) {
            (Some(_), _) => format!("Downloading the speech model · {percent} %"),
            (_, Some(_)) => format!("Listening · {percent} %"),
            _ if !ready => format!("Download ({}) and make captions", cap::megabytes(cap::missing_size(model))),
            _ if self.has_captions() => "Make captions again".into(),
            _ => "Make captions".into(),
        };
        let hint = match ready {
            true => "Writes what is said as texts. Only the video's own tracks that are on are heard.",
            false => "Writes what is said as texts. Needs a speech model, downloaded once and kept outside the app. Nothing is downloaded until you press the button.",
        };
        let models = MODELS
            .iter()
            .enumerate()
            .map(|(i, m)| (format!("{} · {}{}", m.label, m.note, if cap::ready(i) { "  (downloaded)" } else { "" }), Some(i == model)))
            .collect();
        let languages = LANGUAGES.iter().enumerate().map(|(i, l)| (l.1.to_string(), Some(i == lang))).collect();
        let picked_caption = self.picked_text().is_some_and(|x| x.caption);
        let mark = cx.global::<Settings>().caption_mark;
        let mark_label = |m: Option<usize>| m.map_or("Plain".to_string(), |m| format!("{} highlight", text::COLORS[m].1));
        let small = |id: &'static str, label: &'static str, on: bool| {
            button(id, Look::Soft, &t).flex_1().px_0().h(px(32.)).text_xs().child(label).opacity(if on { 1. } else { 0.4 })
        };
        let bar = self.captions.progress();
        field(&t, "Captions from speech", Some(hint.into()))
            .child(
                field(&t, "Accuracy", None).min_w_0().child(self.list(
                    t,
                    Menu::CaptionModel,
                    "caption-model",
                    format!("{} · {}", MODELS[model].label, cap::megabytes(MODELS[model].size)),
                    models,
                    false,
                    cx,
                    |this, i, cx| {
                        this.menu = None;
                        this.options(cx, |s| s.caption_model = i);
                    },
                )),
            )
            .child(field(&t, "Spoken in", None).min_w_0().child(self.list(
                t,
                Menu::CaptionLanguage,
                "caption-language",
                LANGUAGES[lang].1.into(),
                languages,
                false,
                cx,
                |this, i, cx| {
                    this.menu = None;
                    this.options(cx, |s| s.caption_language = i);
                },
            )))
            .child(field(&t, "Spoken word", Some("Plain, or the word being said lights up".into())).min_w_0().child(self.list(
                t,
                Menu::CaptionMark,
                "caption-mark",
                mark_label(mark),
                std::iter::once(("Plain".to_string(), Some(mark.is_none())))
                    .chain(cap::MARKS.iter().map(|m| (text::COLORS[*m].1.to_string(), Some(mark == Some(*m)))))
                    .collect(),
                false,
                cx,
                |this, i, cx| {
                    this.menu = None;
                    this.mark_captions(i.checked_sub(1).map(|i| crate::captions::MARKS[i]), cx);
                },
            )))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("make-captions", Look::Soft, &t)
                            .relative()
                            .overflow_hidden()
                            .flex_1()
                            .h(px(38.))
                            .when(busy, |d| {
                                d.child(div().absolute().top_0().left_0().h_full().w(relative(bar)).bg(t.accent.opacity(0.3)))
                            })
                            .child(div().relative().flex().items_center().gap_2().child(icon("chat", t.accent, 15.)).child(label))
                            .on_click(cx.listener(|this, _, _, cx| this.make_captions(cx))),
                    )
                    .when(busy, |d| {
                        d.child(
                            icon_button("stop-captions", "stop", Look::Soft, &t)
                                .h(px(38.))
                                .w(px(38.))
                                .tooltip(tip("Stop", None))
                                .on_click(cx.listener(|this, _, _, cx| this.stop_captions(cx))),
                        )
                    }),
            )
            .when(self.has_captions() && !busy, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            small("caption-look", "Same look for all", picked_caption)
                                .tooltip(tip("Every caption takes the look of the picked one", None))
                                .on_click(cx.listener(|this, _, _, cx| this.caption_look_for_all(cx))),
                        )
                        .child(
                            small("caption-srt", "Save .srt", true)
                                .tooltip(tip("A subtitle file timed like the export, for YouTube and players", None))
                                .on_click(cx.listener(|this, _, _, cx| this.save_srt(cx))),
                        )
                        .child(
                            small("caption-remove", "Remove all", true)
                                .on_click(cx.listener(|this, _, _, cx| this.remove_captions(cx))),
                        ),
                )
            })
            .when(ready && !busy, |d| {
                d.child(
                    div()
                        .id("caption-delete-model")
                        .text_xs()
                        .text_color(t.dim)
                        .cursor_pointer()
                        .hover(|s| s.text_color(t.text))
                        .child(format!("Delete this model from the computer ({})", cap::megabytes(MODELS[model].size)))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cap::remove(model);
                            cx.notify();
                        })),
                )
            })
    }

    /// "Edited copy: video_edited"
    fn naming_item(&self, n: Naming, cx: &App) -> String {
        match n {
            Naming::Own => n.label().into(),
            _ => format!("{}:  {}", n.label(), self.stem(n, std::path::Path::new("video"), cx).replace("{number}", "001")),
        }
    }

    /// Name, format and the export button.
    fn render_export(&self, t: Theme, o: &Options, cx: &mut Context<Self>) -> impl IntoElement {
        let reveal = self.exported();
        let naming = Naming::of(o);
        let logs = icon_button("show-logs", "logs", if self.show_logs { Look::Solid } else { Look::Soft }, &t)
            .tooltip(tip("Export logs", None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.show_logs = !this.show_logs;
                this.log_scroll.scroll_to_bottom();
                cx.notify();
            }));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        self.select(
                            t,
                            Menu::Naming,
                            "naming",
                            naming.label().into(),
                            NAMINGS.iter().map(|n| self.naming_item(*n, cx)).collect(),
                            true,
                            |o, i| o.naming = Some(NAMINGS[i]),
                            cx,
                        )
                        .flex_1(),
                    )
                    .child(
                        self.select(
                            t,
                            Menu::Extension,
                            "extension",
                            o.output_ext.clone(),
                            export::OUTPUT_EXTS.iter().map(|e| e.to_string()).collect(),
                            true,
                            |o, i| o.output_ext = export::OUTPUT_EXTS[i].into(),
                            cx,
                        )
                        .w(px(84.))
                        .flex_none(),
                    )
                    .when_some(reveal, |d, p| {
                        d.child(
                            icon_button("reveal-small", "folder", Look::Soft, &t)
                                .opacity(anim::enter("reveal-small-in", anim::SLOW))
                                .tooltip(tip("Show the last export", None))
                                .on_click(move |_, _, cx| cx.reveal_path(&p)),
                        )
                    })
                    .child(logs),
            )
            .children(anim::collapse("own-name", naming == Naming::Own, 8., || div().flex().child(self.inputs.name.clone())))
            .when(self.info.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap_1()
                        .text_xs()
                        .text_color(t.dim)
                        .child(div().flex_none().child("Saves as"))
                        .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(self.saves_as(cx)))
                        .when_some(self.size_label(cx), |d, size| {
                            d.child(
                                div()
                                    .id("size-estimate")
                                    .flex_none()
                                    .text_color(t.text)
                                    .tooltip(tip("Measured from a few seconds exported with these settings", None))
                                    .child(size),
                            )
                        }),
                )
            })
            .child(
                div().flex().gap_2().child(self.export_button("export", 46., t, cx).flex_1()).child(
                    button("batch", Look::Soft, &t)
                        .h(px(46.))
                        .w(px(46.))
                        .px_0()
                        .opacity(if self.exporting() { 0.4 } else { 1. })
                        .tooltip(tip("Export other videos with these settings", None))
                        .child(icon("files", t.text, 17.))
                        .on_click(cx.listener(|this, _, window, cx| this.browse_batch(window, cx))),
                ),
            )
    }

    /// Fills while it works.
    pub fn export_button(&self, id: &'static str, height: f32, t: Theme, cx: &mut Context<Self>) -> Div {
        let running = self.exporting();
        let (percent, eta) = match &self.run {
            Some(r) => {
                let s = r.status.lock().unwrap();
                (s.percent, s.eta)
            }
            None => (0., None),
        };
        let busy = anim::value((id, 1usize), running as u32 as f32, anim::SLOW);
        let bar = match running {
            true => anim::value((id, 2usize), percent as f32 / 100., 250),
            false => anim::value((id, 2usize), if busy > 0.01 { 1. } else { 0. }, anim::QUICK),
        };
        let place = self.batch_place().map_or(String::new(), |p| format!("{p}  ·  "));
        let label = match (running, eta) {
            (true, Some(e)) => format!("{place}{percent:.0}%  ·  {} s left", e.ceil()),
            (true, None) => format!("{place}{percent:.0}%"),
            _ => "Export".into(),
        };
        let over = anim::hover(&id.into());
        let stop = anim::presence((id, 3usize), running, anim::NORMAL);
        let color = anim::mix(t.on_accent, t.text, busy);
        div()
            .flex()
            .flex_none()
            .child(
                div()
                    .id(id)
                    .relative()
                    .flex_1()
                    .h(px(height))
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(t.raised)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!running, |d| d.cursor_pointer().active(|s| s.opacity(0.85)))
                    .on_hover(anim::track_hover(id.into()))
                    .tooltip(tip("Export", Some("Enter")))
                    .child(div().absolute().size_full().rounded_lg().bg(glow(&t, over)).opacity(1. - busy))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(relative(bar))
                            .rounded_lg()
                            .bg(t.accent.opacity(0.32 * busy)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .whitespace_nowrap()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(color)
                            .child(
                                div().relative().top(px(2. * over * (1. - busy))).child(icon("download", color, 17.)),
                            )
                            .child(label),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.start_export(window, cx))),
            )
            .when_some(stop, |d, v| {
                d.child(
                    div().w(px(54. * v)).overflow_hidden().pl_2().child(
                        button((id, 4usize), Look::Soft, &t)
                            .opacity(v)
                            .h(px(height))
                            .w(px(46.))
                            .px_0()
                            .tooltip(tip("Stop", None))
                            .child(icon("stop", t.danger, 15.))
                            .on_click(cx.listener(|this, _, _, _| {
                                if let Some(r) = &this.run {
                                    r.stop();
                                }
                            })),
                    ),
                )
            })
    }

    /// The last export, if it is still there.
    fn exported(&self) -> Option<std::path::PathBuf> {
        let done = self.run.as_ref().filter(|r| !r.running())?;
        done.output.clone().filter(|p| p.exists())
    }

    /// What just happened, over the bottom of the picture.
    pub fn render_toast(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let v = anim::presence("toast", self.notice.is_some(), anim::SLOW)?;
        let (bad, said) = self.notice.as_ref().or(self.last_notice.as_ref())?.clone();
        let live = self.notice.is_some();
        let reveal = self.exported().filter(|_| said.starts_with("Saved") || said.starts_with("Copied"));
        let color = if bad { t.danger } else { t.accent };
        let toast = div()
            .when(live, |d| d.occlude())
            .max_w(px(640.))
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .p_2()
            .pl_3()
            .rounded_xl()
            .bg(t.raised)
            .border_1()
            .border_color(color.opacity(0.5))
            .shadow_lg()
            .text_sm()
            .cursor_default()
            .child(
                div()
                    .size(px(26.))
                    .flex_none()
                    .rounded_full()
                    .bg(color.opacity(0.18))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(if bad { "alert" } else { "check" }, color, 8. + 8. * v)),
            )
            // A width of its own, or long text would be measured with none.
            .child(match said.chars().count() {
                ..60 => div().whitespace_nowrap(),
                _ => div().w(px(380.)).line_clamp(5),
            }.child(said))
            .when_some(reveal, |d, p| {
                let file = p.clone();
                let copy = button("copy-file", Look::Soft, &t)
                    .bg(t.hover)
                    .child(icon("copy", t.text, 15.))
                    .child("Copy file")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notice = Some(match clipboard::copy_file(&file) {
                            true => (false, "Copied: paste it with Ctrl+V".into()),
                            false => (true, "The clipboard is in use. Try again.".into()),
                        });
                        cx.notify();
                    }));
                d.child(copy).child(
                    button("reveal", Look::Solid, &t)
                        .child(icon("folder", t.on_accent, 15.))
                        .child("Show file")
                        .on_click(move |_, _, cx| cx.reveal_path(&p)),
                )
            })
            .child(icon_button("toast-close", "x", Look::Ghost, &t).on_click(cx.listener(|this, _, _, cx| {
                this.notice = None;
                cx.notify();
            })));
        Some(
            div()
                .absolute()
                .left_0()
                .bottom(px(16. - 30. * (1. - v)))
                .w_full()
                .px_4()
                .flex()
                .justify_center()
                .opacity(v)
                .child(toast),
        )
    }

    /// All keys, over the timeline's buttons.
    pub fn render_keys(&self, t: Theme, v: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |k: &'static str, what: &'static str| {
            div().flex().items_center().justify_between().gap_6().text_sm().child(what).child(key(k, &t))
        };
        let menu = div()
            .when(self.keys_open, |d| {
                d.occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.keys_open = false;
                    this.keys_closed = Some(Instant::now());
                    cx.notify();
                }))
            })
            .mb_2()
            .relative()
            .top(px(8. * (1. - v)))
            .opacity(v)
            .w(px(270.))
            .p_3()
            .rounded_xl()
            .bg(t.raised)
            .border_1()
            .border_color(t.hover)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row("Space", "Play, pause"))
            .child(row("← →", "One second back, on"))
            .child(row(", .", "One frame back, on"))
            .child(row("J K L", "Backwards, pause, play"))
            .child(row("S", "Save this frame as a picture"))
            .child(row("Q", "Cut"))
            .child(row("T", "Drop or keep a part"))
            .child(row("D", "Join a part to its neighbour"))
            .child(row("Ctrl+drag", "Move a part"))
            .child(row("C", "Crop"))
            .child(row("B", "Hold to compare"))
            .child(row("P", "Hide the panel"))
            .child(row("Ctrl+Z", "Undo"))
            .child(row("Ctrl+Shift+Z", "Redo"))
            .child(row("Enter", "Export"))
            .child(row("Esc", "Back"))
            .child(row("Del", "Remove the picked text or sound piece"))
            .child(div().pt_1().text_xs().text_color(t.dim).child("Over the timeline Q, T and D act under the mouse. Over a sound row Q cuts its piece there and D removes it."));
        deferred(anchored().anchor(Corner::BottomRight).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(1)
    }

    /// Asked on Export while the TikTok patch is on.
    pub fn render_tiktok_ask(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |what: &'static str| {
            // min_w_0: without it the text keeps its full width and runs out of the dialog.
            let words = div().flex_1().min_w_0().child(what);
            div().w_full().flex().gap_2().text_sm().child(icon("check", t.accent, 15.).mt(px(2.))).child(words)
        };
        let dialog = div()
            .occlude()
            .w(px(380.))
            .p_4()
            .rounded_xl()
            .bg(t.raised)
            .border_1()
            .border_color(t.hover)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("phone", t.accent, 18.))
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Before you upload to TikTok")),
            )
            .child(row("Upload it on TikTok web, with desktop mode on."))
            .child(row("Don't edit, crop or add music on TikTok: it would compress the video again."))
            .child(div().text_xs().text_color(t.dim).child(
                "The last split second of sound is broken on purpose: that is what keeps TikTok's own copy away. \
                 TikTok may stop this working at any time.",
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("tiktok-cancel", Look::Ghost, &t).px_3().child("Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.tiktok_ask = false;
                        cx.notify();
                    })))
                    .child(
                        button("tiktok-go", Look::Solid, &t)
                            .px_3()
                            .text_color(t.on_accent)
                            .child("Export")
                            .on_click(cx.listener(|this, _, window, cx| this.export_now(window, cx))),
                    ),
            );
        deferred(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.45))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.tiktok_ask = false;
                    cx.notify();
                }))
                .child(dialog),
        )
        .with_priority(2)
    }

    /// Settings of the picked text.
    fn render_text(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let Some(x) = self.picked_text().or(self.last_picked.as_ref()).cloned() else { return div() };
        let names = |all: &[&str], now: usize| -> Vec<(String, Option<bool>)> {
            all.iter().enumerate().map(|(i, l)| (l.to_string(), Some(i == now))).collect()
        };
        let sizes = text::SIZES.map(|s| s.1);
        let lengths = text::LENGTHS.map(|l| l.1);
        macro_rules! pick {
            ($label:expr, $menu:ident, $id:expr, $all:expr, $field:ident) => {
                field(&t, $label, None).min_w_0().child(self.list(
                    t,
                    Menu::$menu,
                    $id,
                    $all[x.$field].into(),
                    names(&$all, x.$field),
                    false,
                    cx,
                    |this, i, cx| {
                        this.menu = None;
                        this.change_text(cx, |t| t.$field = i);
                    },
                ))
            };
        }
        let time = |id: &'static str, label: &'static str, end: Option<bool>, cx: &mut Context<Self>| {
            button(id, Look::Soft, &t)
                .flex_1()
                .px_0()
                .text_xs()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.time_text(end, cx)))
        };
        let size = field(&t, "Size", None).child(segmented("text-size", &sizes, Some(x.size), &t, Self::act(cx, |this, i, cx| {
            this.change_text(cx, |t| t.size = i)
        })));
        // Only the fonts this computer has; each is named in its own letters.
        let shown = text::shown_fonts();
        let font = field(&t, "Font", None).min_w_0().child(self.list_in(
            t,
            Menu::TextFont,
            "text-font",
            text::FONTS.get(x.font).map_or("", |f| f.1).into(),
            shown.iter().map(|&i| (text::FONTS[i].1.to_string(), Some(i == x.font))).collect(),
            shown.iter().map(|&i| text::FONTS[i].2).collect(),
            false,
            cx,
            |this, i, cx| {
                this.menu = None;
                let font = text::shown_fonts()[i];
                this.change_text(cx, |t| t.font = font);
            },
        ));
        let dots = div().flex().justify_between().children(text::COLORS.iter().enumerate().map(|(i, ([r, g, b], name))| {
            let id = ElementId::from(("text-color", i));
            let v = anim::value(id.clone(), (x.color == i) as u32 as f32, anim::NORMAL);
            let over = anim::hover(&id);
            let color = rgb(u32::from_be_bytes([0, *r, *g, *b]));
            div()
                .id(id.clone())
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(t.accent.opacity(v.max(0.4 * over)))
                .cursor_pointer()
                .on_hover(anim::track_hover(id))
                .tooltip(tip(*name, None))
                .child(div().size(px(20. + 3. * over.max(v))).rounded_full().bg(color).border_1().border_color(t.dim.opacity(0.5)))
                .on_click(cx.listener(move |this, _, _, cx| this.change_text(cx, |t| t.color = i)))
        }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(t.accent.opacity(0.5))
            .child(
                field(&t, "Text", Some("Drag it on the picture to move it".into()))
                    .child(div().flex().child(self.inputs.text.clone())),
            )
            .child(size)
            .child(field(&t, "Color", None).child(dots))
            .child(pick!("Style", TextStyle, "text-style", text::STYLES, style))
            .child(font)
            .child(pick!("Animation", TextMotion, "text-motion", text::MOTIONS, motion))
            .when(x.motion != 0, |d| d.child(pick!("Animation length", TextLength, "text-length", lengths, length)))
            .child(
                field(&t, "Time", Some(format!("{:.1} to {:.1} s. Drag its bar to change it", x.start, x.end))).child(
                    div()
                        .flex()
                        .gap_1()
                        .child(time("text-from", "Start here", Some(false), cx))
                        .child(time("text-until", "End here", Some(true), cx))
                        .child(time("text-all", "Always", None, cx)),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("text-done", Look::Solid, &t)
                            .flex_1()
                            .child("Done")
                            .on_click(cx.listener(|this, _, window, cx| this.done_text(window, cx))),
                    )
                    .child(
                        button("text-delete", Look::Soft, &t)
                            .child(icon("trash", t.danger, 15.))
                            .child("Delete")
                            .on_click(cx.listener(|this, _, window, cx| this.delete_text(window, cx))),
                    ),
            )
    }

    fn small_number(
        &self,
        t: Theme,
        id: &'static str,
        label: &'static str,
        value: u32,
        cx: &mut Context<Self>,
        change: fn(&mut Options, bool),
    ) -> Div {
        let b = |name: &'static str, up: bool, cx: &mut Context<Self>| {
            icon_button(SharedString::from(format!("{id}-{name}")), name, Look::Soft, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.options(cx, |s| change(&mut s.options, up))))
        };
        field(&t, label, None).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(b("minus", false, cx))
                .child(div().w(px(40.)).text_center().text_sm().child(value.to_string()))
                .child(b("plus", true, cx)),
        )
    }

    fn log_lines(&self, id: &'static str, lines: Vec<String>, scroll: &ScrollHandle, t: Theme) -> Stateful<Div> {
        div()
            .id(id)
            .overflow_y_scroll()
            .track_scroll(scroll)
            .font_family("Consolas")
            .text_xs()
            .text_color(t.dim)
            .p_2()
            .children(lines.into_iter().map(|l| div().child(l)))
    }

    /// What ffmpeg says, below the timeline.
    pub fn render_logs(&self, t: Theme) -> Option<impl IntoElement> {
        let v = anim::presence("logs", self.show_logs, anim::NORMAL)?;
        let lines: Vec<String> = match &self.run {
            Some(r) => r.status.lock().unwrap().lines.iter().cloned().collect(),
            None => vec![],
        };
        let lines = if lines.is_empty() { vec!["Export logs will show up here.".into()] } else { lines };
        Some(
            card(&t)
                .flex_none()
                .overflow_hidden()
                .mt(px(12. * v))
                .opacity(v)
                .child(self.log_lines("logs", lines, &self.log_scroll, t).h(px(150. * v))),
        )
    }

    pub fn render_terminal(&self, t: Theme, v: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = match &self.terminal {
            Some(r) => r.status.lock().unwrap().lines.iter().cloned().collect(),
            None => vec![],
        };
        deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .when(self.terminal_open, |d| d.occlude())
                .bg(hsla(0., 0., 0., 0.6 * v))
                .opacity(v)
                .p_6()
                .child(
                    div()
                        .relative()
                        .top(px(14. * (1. - v)))
                        .size_full()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(t.bg)
                        .border_1()
                        .border_color(t.border)
                        .child(
                            self.log_lines("terminal-lines", lines, &self.terminal_scroll, t).flex_1().min_h_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_sm().text_color(t.dim).child("ffmpeg"))
                                .child(self.inputs.terminal.clone())
                                .child(icon_button("terminal-close", "x", Look::Soft, &t).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.close_terminal();
                                        window.focus(&this.focus);
                                        cx.notify();
                                    },
                                ))),
                        ),
                ),
        )
    }
}

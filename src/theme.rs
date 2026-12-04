use crate::anim;
use gpui::*;
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub warn: Hsla,
}

impl Global for Theme {}

/// The colour sets the title bar offers.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Palette {
    #[default]
    Amber,
    Paper,
    Crimson,
    BlackIce,
    Emerald,
    Amethyst,
    Mono,
}

pub const PALETTES: [(Palette, &str); 7] = [
    (Palette::Amber, "Amber"),
    (Palette::Paper, "Paper"),
    (Palette::Crimson, "Crimson"),
    (Palette::BlackIce, "Black Ice"),
    (Palette::Emerald, "Emerald"),
    (Palette::Amethyst, "Amethyst"),
    (Palette::Mono, "Mono"),
];

impl Palette {
    pub fn name(self) -> &'static str {
        PALETTES.iter().find(|p| p.0 == self).unwrap().1
    }
}

impl Theme {
    /// From hex colours: bg, panel, raised, hover, border, text, dim, accent, on_accent, danger, warn.
    fn hex(v: [u32; 11]) -> Self {
        let c = |i: usize| Hsla::from(rgb(v[i]));
        Self {
            bg: c(0),
            panel: c(1),
            raised: c(2),
            hover: c(3),
            border: c(4),
            text: c(5),
            dim: c(6),
            accent: c(7),
            on_accent: c(8),
            danger: c(9),
            warn: c(10),
        }
    }

    pub fn of(p: Palette) -> Self {
        Self::hex(match p {
            // Warm black and sand gold: the first look.
            Palette::Amber => [0x100f0e, 0x191816, 0x252320, 0x34312c, 0x2b2925, 0xf0ebe2, 0x9b9488, 0xd9bb8d, 0x1f1a11, 0xe5735f, 0xe0a94a],
            Palette::Paper => [0xefebe4, 0xfbf9f6, 0xece7de, 0xdfd8cb, 0xe0d9cd, 0x26221b, 0x6a6256, 0x8a6436, 0xfffaf2, 0xb83a25, 0x9a6508],
            // Pure black and white with a deep red.
            Palette::Crimson => [0x0a0a0a, 0x141414, 0x1f1f1f, 0x2c2c2c, 0x262626, 0xf5f5f5, 0x9a9a9a, 0xe0314b, 0xffffff, 0xff6b5a, 0xf0b44c],
            // Blue black with a cold, light blue.
            Palette::BlackIce => [0x080b10, 0x0f141b, 0x18202a, 0x233041, 0x1c2633, 0xe6f0fa, 0x8696a8, 0x8fd3ff, 0x06121e, 0xf07178, 0xf2c46d],
            Palette::Emerald => [0x090c0a, 0x111613, 0x1a211c, 0x26302a, 0x202822, 0xe9f3ec, 0x8c9b90, 0x4fd18b, 0x05170d, 0xf0745f, 0xe8b64c],
            Palette::Amethyst => [0x0c0a10, 0x15121b, 0x1f1b28, 0x2c2638, 0x252030, 0xefeaf8, 0x9890a8, 0xb79cff, 0x150c2a, 0xf0738a, 0xe9b65a],
            // Only greys: white is the accent.
            Palette::Mono => [0x0b0b0b, 0x151515, 0x202020, 0x2e2e2e, 0x272727, 0xf2f2f2, 0x8f8f8f, 0xe8e8e8, 0x0b0b0b, 0xf07a6a, 0xe2b65a],
        })
    }

    /// From `a` (0) to `b` (1), for the fade when the colours change.
    pub fn mix(a: Self, b: Self, v: f32) -> Self {
        let m = |x, y| anim::mix(x, y, v);
        Self {
            bg: m(a.bg, b.bg),
            panel: m(a.panel, b.panel),
            raised: m(a.raised, b.raised),
            hover: m(a.hover, b.hover),
            border: m(a.border, b.border),
            text: m(a.text, b.text),
            dim: m(a.dim, b.dim),
            accent: m(a.accent, b.accent),
            on_accent: m(a.on_accent, b.on_accent),
            danger: m(a.danger, b.danger),
            warn: m(a.warn, b.warn),
        }
    }
}

/// Icons drawn for this app; GPUI tints them with the text colour.
pub struct Assets;

fn icon_body(name: &str) -> Option<&'static str> {
    Some(match name {
        "play" => r#"<path d="M7 4.5v15l12-7.5z" fill="black"/>"#,
        "palette" => r#"<path d="M12 3a9 9 0 1 0 0 18c1.5 0 2-1 2-2s-1-1.5-1-2.5S14 15 15 15h2a4 4 0 0 0 4-4c0-4.4-4-8-9-8z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="14.5" cy="7" r="1"/>"#,
        "camera" => r#"<path d="M4 8h4l2-3h4l2 3h4v11H4z"/><circle cx="12" cy="13" r="3.5"/>"#,
        "bookmark" => r#"<path d="M7 3h10v18l-5-4-5 4z"/>"#,
        "history" => r#"<path d="M4 12a8 8 0 1 0 2.4-5.7M4 4v4h4M12 8v4l3 2"/>"#,
        "files" => r#"<path d="M9 3h8l3 3v11H9z"/><path d="M5 7v14h11"/>"#,
        "silence" => r#"<path d="M3 12h2M7 8v8M10 10v4M13 12h1.5M17 12h1.5M21 12h.5"/>"#,
        "scenes" => r#"<path d="M3 6h7v12H3zM14 6h7v12h-7z"/>"#,
        "pause" => r#"<path d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" fill="black"/>"#,
        "crop" => r#"<path d="M7 2v15h15M2 7h15v15"/>"#,
        "text" => r#"<path d="M5 7V5h14v2M12 5v14M9 19h6"/>"#,
        "x" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        "folder" => r#"<path d="M3 6h6l2 3h10v10H3z"/>"#,
        "home" => r#"<path d="M3 11l9-7 9 7M6 9v11h12V9"/>"#,
        "refresh" => r#"<path d="M20 11a8 8 0 1 0-2.5 6.5M20 5v6h-6"/>"#,
        "upload" => r#"<path d="M12 16V4M7 9l5-5 5 5M4 20h16"/>"#,
        "download" => r#"<path d="M12 4v12M7 11l5 5 5-5M4 20h16"/>"#,
        "volume" => r#"<path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/>"#,
        "mute" => r#"<path d="M4 9v6h4l5 4V5L8 9zM16 10l5 5M21 10l-5 5"/>"#,
        "logs" => r#"<path d="M4 6h16M4 12h16M4 18h10"/>"#,
        "stop" => r#"<path d="M6 6h12v12H6z" fill="black"/>"#,
        "terminal" => r#"<path d="M4 6l6 6-6 6M12 18h8"/>"#,
        "sun" => r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M5 19l2-2M17 7l2-2"/>"#,
        "down" => r#"<path d="M6 9l6 6 6-6"/>"#,
        "up" => r#"<path d="M6 15l6-6 6 6"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "plus" => r#"<path d="M5 12h14M12 5v14"/>"#,
        "max" => r#"<path d="M5 5h14v14H5z"/>"#,
        "check" => r#"<path d="M5 12l5 5 9-10"/>"#,
        "back" => r#"<path d="M19 12H5M11 6l-6 6 6 6"/>"#,
        "bolt" => r#"<path d="M13 3L5 14h6l-1 7 8-11h-6z"/>"#,
        "sliders" => r#"<path d="M4 7h9M19 7h1M4 17h1M11 17h9"/><circle cx="16" cy="7" r="2.5"/><circle cx="8" cy="17" r="2.5"/>"#,
        "wand" => r#"<path d="M4 20L14 10M18 3v4M16 5h4M8 4v2M7 5h2M19 13v4M17 15h4"/>"#,
        "film" => r#"<path d="M4 5h16v14H4zM8 5v14M16 5v14M4 12h4M16 12h4"/>"#,
        "chat" => r#"<path d="M4 5h16v11H11l-5 4v-4H4z"/>"#,
        "phone" => r#"<path d="M7 3h10v18H7zM11 18h2"/>"#,
        "layers" => r#"<path d="M9 8h6v8H9z"/><path d="M5 3h14v18H5z"/>"#,
        "split" => r#"<path d="M12 3v18M8 8l-4 4 4 4M16 8l4 4-4 4"/>"#,
        "join" => r#"<path d="M3 12h6M6 9l3 3-3 3M21 12h-6M18 9l-3 3 3 3M12 4v16"/>"#,
        "trash" => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>"#,
        "eye" => r#"<path d="M2 12c3-5 6-7 10-7s7 2 10 7c-3 5-6 7-10 7s-7-2-10-7z"/><circle cx="12" cy="12" r="3"/>"#,
        "eye-off" => r#"<path d="M2 12c3-5 6-7 10-7s7 2 10 7c-3 5-6 7-10 7s-7-2-10-7zM4 20L20 4"/>"#,
        "undo" => r#"<path d="M9 7L4 12l5 5M4 12h10a6 6 0 0 1 6 6"/>"#,
        "redo" => r#"<path d="M15 7l5 5-5 5M20 12H10a6 6 0 0 0-6 6"/>"#,
        "keys" => r#"<path d="M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M8 14h8"/>"#,
        "panel" => r#"<path d="M3 5h18v14H3zM15 5v14"/>"#,
        "compare" => r#"<path d="M12 3v18M4 6h16v12H4z"/><path d="M4 6h8v12H4z" fill="black"/>"#,
        "copy" => r#"<path d="M9 9h11v11H9z"/><path d="M15 9V4H4v11h5"/>"#,
        "skip-back" => r#"<path d="M18 6l-8 6 8 6z" fill="black"/><path d="M6 6v12"/>"#,
        "skip-on" => r#"<path d="M6 6l8 6-8 6z" fill="black"/><path d="M18 6v12"/>"#,
        "clock" => r#"<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>"#,
        "alert" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16.5v.01"/>"#,
        "moon" => r#"<path d="M20 14a8 8 0 1 1-9-11 7 7 0 0 0 9 11z"/>"#,
        _ => return None,
    })
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(icon_body(path).map(|body| {
            Cow::Owned(
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
                )
                .into_bytes(),
            )
        }))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn icon(name: &'static str, color: Hsla, size: f32) -> Svg {
    svg().path(name).size(px(size)).flex_none().text_color(color)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Solid,
    Soft,
    Ghost,
}

/// An icon turned by part of a full turn.
pub fn icon_turned(name: &'static str, color: Hsla, size: f32, turn: f32) -> Svg {
    icon(name, color, size).with_transformation(Transformation::rotate(radians(turn * std::f32::consts::TAU)))
}

/// Arrow of a list or a folded section: turns over while it opens.
pub fn arrow(id: ElementId, open: bool, color: Hsla) -> Svg {
    let v = anim::value(id, open as u32 as f32, anim::NORMAL);
    icon_turned("down", color, 14., v * 0.5)
}

/// Button shell; the caller adds `.on_click`. Colours glide between states.
pub fn button(id: impl Into<ElementId>, look: Look, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let solid = anim::value(id.clone(), (look == Look::Solid) as u32 as f32, anim::NORMAL);
    let clear = t.raised.opacity(0.);
    let rest = if look == Look::Ghost { clear } else { t.raised };
    let over = anim::hover(&id);
    let bg = anim::mix(anim::mix(rest, t.hover, over), anim::mix(t.accent, lighter(t.accent, 0.06), over), solid);
    div()
        .id(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .px_3()
        .h(px(32.))
        .rounded_lg()
        .bg(bg)
        .text_color(anim::mix(t.text, t.on_accent, solid))
        .text_sm()
        .cursor_pointer()
        .active(|s| s.opacity(0.75))
        .relative()
        .on_hover(anim::track_hover(id))
}

pub fn icon_button(id: impl Into<ElementId>, name: &'static str, look: Look, t: &Theme) -> Stateful<Div> {
    let fg = if look == Look::Solid { t.on_accent } else { t.text };
    button(id, look, t).px_0().w(px(32.)).child(icon(name, fg, 16.))
}

pub fn lighter(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l + by).clamp(0., 1.), ..c }
}

/// Accent from its light to its full tone.
pub fn glow(t: &Theme, over: f32) -> Background {
    let c = lighter(t.accent, 0.05 * over);
    linear_gradient(135., linear_color_stop(lighter(c, 0.07), 0.), linear_color_stop(lighter(c, -0.04), 1.))
}

/// The panels everything sits on.
pub fn card(t: &Theme) -> Div {
    div().rounded_xl().bg(t.panel).border_1().border_color(t.border)
}

/// What a control does and its key, shown after resting on it.
pub struct Tip(SharedString, Option<&'static str>);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        let v = anim::enter(("tip", cx.entity_id()), anim::NORMAL);
        div().pt_2().pl_1().child(
            div()
                .relative()
                .top(px(4. * (1. - v)))
                .opacity(v)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(t.raised)
                .border_1()
                .border_color(t.hover)
                .shadow_md()
                .font_family("Segoe UI")
                .text_xs()
                .text_color(t.text)
                .child(self.0.clone())
                .children(self.1.map(|k| key(k, &t))),
        )
    }
}

pub fn tip(
    text: impl Into<SharedString>,
    key: Option<&'static str>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone(), key)).into()
}

/// A key cap.
pub fn key(name: &'static str, t: &Theme) -> Div {
    div()
        .px_1p5()
        .rounded_sm()
        .bg(t.hover)
        .text_xs()
        .text_color(t.text)
        .child(name)
}

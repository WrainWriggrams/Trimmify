//! Controls shared by the editor's panel and timeline.
use crate::{
    anim,
    theme::{Theme, glow, icon, lighter},
};
use gpui::{prelude::FluentBuilder, *};
use std::{cell::Cell, rc::Rc};

pub type Slot = Rc<Cell<Bounds<Pixels>>>;

/// A few choices side by side. The thumb slides to the picked one.
pub fn segmented(
    id: &'static str,
    items: &[&'static str],
    now: Option<usize>,
    t: &Theme,
    pick: impl Fn(usize, &mut App) + Clone + 'static,
) -> Div {
    let n = items.len().max(1) as f32;
    let lit = anim::value((id, 0usize), now.is_some() as u32 as f32, anim::NORMAL);
    let at = anim::value((id, 1usize), now.unwrap_or(0) as f32 / n, anim::NORMAL);
    div().p(px(3.)).rounded_lg().bg(t.raised).child(
        div()
            .relative()
            .flex()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(at))
                    .w(relative(1. / n))
                    .h_full()
                    .rounded_md()
                    .bg(glow(t, 0.))
                    .opacity(lit)
                    .shadow_sm(),
            )
            .children(items.iter().enumerate().map(|(i, label)| {
                let key = ElementId::from((id, 10 + i));
                let on = anim::value((id, 100 + i), (now == Some(i)) as u32 as f32, anim::NORMAL);
                let over = anim::hover(&key) * (1. - on);
                let pick = pick.clone();
                div()
                    .id(key.clone())
                    .relative()
                    .flex_1()
                    .flex_basis(px(0.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_xs()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .bg(t.hover.opacity(over))
                    .text_color(anim::mix(anim::mix(t.dim, t.text, over), t.on_accent, on))
                    .when(now == Some(i), |d| d.font_weight(FontWeight::SEMIBOLD))
                    .on_hover(anim::track_hover(key))
                    .on_click(move |_, _, cx| pick(i, cx))
                    .child(*label)
            })),
    )
}

/// Something that can be on or off among others. The caller adds `.on_click`.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let v = anim::value(id.clone(), on as u32 as f32, anim::NORMAL);
    let over = anim::hover(&id);
    let line = anim::mix(anim::mix(t.raised, t.hover, over), t.accent, v);
    div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded_full()
        .border_1()
        .border_color(line)
        .bg(anim::mix(anim::mix(t.raised, t.hover, over), t.accent.opacity(0.16 + 0.06 * over), v))
        .text_xs()
        .whitespace_nowrap()
        .text_color(anim::mix(t.text, lighter(t.accent, if t.bg.l < 0.5 { 0.08 } else { -0.06 }), v))
        .cursor_pointer()
        .active(|s| s.opacity(0.75))
        .on_hover(anim::track_hover(id))
        // Its place is there from the start, so nothing moves when it fills.
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .bg(anim::mix(t.dim.opacity(0.45), t.accent, v)),
        )
        .child(label.into())
}

/// The caller adds `.on_click`.
pub fn switch(id: &'static str, label: &'static str, on: bool, t: &Theme) -> Stateful<Div> {
    let v = anim::value(id, on as u32 as f32, anim::NORMAL);
    let over = anim::hover(&id.into());
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .min_h(px(28.))
        .text_sm()
        .cursor_pointer()
        .on_hover(anim::track_hover(id.into()))
        .child(div().min_w_0().child(label))
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(38.))
                .h(px(22.))
                .rounded_full()
                .bg(anim::mix(anim::mix(t.raised, t.hover, 0.4 + 0.6 * over), t.accent, v))
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left(px(3. + 16. * v))
                        .size(px(16.))
                        .rounded_full()
                        .bg(anim::mix(t.dim, t.on_accent, v))
                        .shadow_sm(),
                ),
        )
}

/// `at` is where the thumb is, 0 to 1. The caller adds `.on_mouse_down`; `slot` gets the track.
pub fn slider(id: &'static str, at: f32, marks: &[f32], slot: Slot, held: bool, dimmed: bool, t: &Theme) -> Stateful<Div> {
    let at = at.clamp(0., 1.);
    // Follows the mouse exactly while held, glides when something else moved it.
    let at = if held { anim::jump(id, at) } else { anim::value(id, at, anim::NORMAL) };
    let key = ElementId::from(id);
    let over = anim::hover(&key).max(anim::value((id, 1usize), held as u32 as f32, anim::QUICK));
    let faint = anim::value((id, 2usize), if dimmed { 0.45 } else { 1. }, anim::NORMAL);
    div()
        .id(id)
        .px(px(9.))
        .h(px(26.))
        .cursor_pointer()
        .opacity(faint)
        .on_hover(anim::track_hover(key))
        .child(
            div()
                .relative()
                .size_full()
                .child(canvas(move |b, _, _| slot.set(b), |_, _, _, _| ()).absolute().size_full())
                .child(div().absolute().top(px(10.)).left(px(-4.)).right(px(-4.)).h(px(6.)).rounded_full().bg(t.hover))
                .children(marks.iter().map(|m| {
                    let passed = *m <= at + 0.001;
                    div()
                        .absolute()
                        .top(px(11.))
                        .left(relative(*m))
                        .ml(px(-2.))
                        .size(px(4.))
                        .rounded_full()
                        .bg(if passed { t.on_accent.opacity(0.5) } else { t.dim.opacity(0.6) })
                }))
                .child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left(px(-4.))
                        .right_0()
                        .h(px(6.))
                        .child(div().h_full().w(relative(at)).min_w(px(6.)).rounded_full().bg(glow(t, over))),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(13. - 8. - 6. * over))
                        .left(relative(at))
                        .ml(px(-8. - 6. * over))
                        .size(px(16. + 12. * over))
                        .rounded_full()
                        .bg(t.accent.opacity(0.22 * over)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(5.))
                        .left(relative(at))
                        .ml(px(-8.))
                        .size(px(16.))
                        .rounded_full()
                        .bg(t.panel)
                        .border_2()
                        .border_color(lighter(t.accent, 0.06 * over))
                        .shadow_md(),
                ),
        )
}

/// A picture of a shape, with its name below.
pub fn shape_tile(id: (&'static str, usize), ratio: Option<(u32, u32)>, label: String, on: bool, t: &Theme) -> Stateful<Div> {
    let key = ElementId::from(id);
    let v = anim::value(key.clone(), on as u32 as f32, anim::NORMAL);
    let over = anim::hover(&key);
    let (w, h) = match ratio {
        None => (24., 18.),
        Some((a, b)) if a >= b => (26., 26. * b as f32 / a as f32),
        Some((a, b)) => (26. * a as f32 / b as f32, 26.),
    };
    let line = anim::mix(anim::mix(t.dim, t.text, over), t.accent, v);
    div()
        .id(key.clone())
        .relative()
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(anim::mix(t.raised, t.accent, v))
        .bg(anim::mix(anim::mix(t.raised, t.hover, over), t.accent.opacity(0.14), v))
        .cursor_pointer()
        .active(|s| s.opacity(0.85))
        .on_hover(anim::track_hover(key))
        .child(
            div().h(px(28.)).flex().items_center().justify_center().child(
                div()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(3.))
                    .border_2()
                    .when(ratio.is_none(), |d| d.border_dashed())
                    .border_color(line)
                    .bg(t.accent.opacity(0.35 * v)),
            ),
        )
        .child(div().text_xs().text_color(anim::mix(t.dim, t.text, v.max(over))).child(label))
}

/// A ready-made pick: picture, name, what it means.
pub fn pick_card(
    id: (&'static str, usize),
    pic: &'static str,
    name: impl Into<SharedString>,
    note: impl Into<SharedString>,
    on: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (name, note) = (name.into(), note.into());
    let key = ElementId::from(id);
    let v = anim::value(key.clone(), on as u32 as f32, anim::NORMAL);
    let over = anim::hover(&key);
    div()
        .id(key.clone())
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .p_2()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(anim::mix(anim::mix(t.raised, t.accent.opacity(0.5), over), t.accent, v))
        .bg(anim::mix(anim::mix(t.raised, t.hover, 0.5 * over), t.accent.opacity(0.14), v))
        .cursor_pointer()
        .active(|s| s.opacity(0.85))
        .on_hover(anim::track_hover(key))
        .child(
            div()
                .size(px(32.))
                .flex_none()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .bg(anim::mix(anim::mix(t.hover, t.accent.opacity(0.25), over), t.accent, v))
                .child(icon(pic, anim::mix(anim::mix(t.text, t.accent, over), t.on_accent, v), 17.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                .child(div().text_xs().text_color(t.dim).truncate().child(note)),
        )
}

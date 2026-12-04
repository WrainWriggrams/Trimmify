//! Small retargetable animations, kept per element id.
//!
//! Views ask for a value while rendering (`value`, `from`, `presence`). An element that was not
//! drawn in the previous frame starts over. The root view calls `begin_frame` and draws `driver`,
//! which keeps frames coming while anything moves.
use gpui::{prelude::FluentBuilder, *};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// Usual lengths in milliseconds.
pub const QUICK: u64 = 120;
pub const NORMAL: u64 = 180;
pub const SLOW: u64 = 260;

struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    length: Duration,
    seen: u64,
}

impl Tween {
    fn at(&self, now: Instant) -> f32 {
        if self.length.is_zero() {
            return self.to;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() / self.length.as_secs_f32().max(0.001);
        let t = t.min(1.);
        self.from + (self.to - self.from) * (1. - (1. - t).powi(3))
    }

    fn running(&self, now: Instant) -> bool {
        now < self.start + self.length
    }
}

#[derive(Default)]
struct Anims {
    frame: u64,
    busy: bool,
    still: bool,
    tweens: HashMap<(ElementId, &'static str), Tween>,
    hovered: HashSet<ElementId>,
    heights: HashMap<ElementId, Pixels>,
    scrolls: HashMap<ElementId, (f32, f32)>,
}

thread_local! {
    static ANIMS: RefCell<Anims> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Anims) -> R) -> R {
    ANIMS.with_borrow_mut(f)
}

/// Windows' "Animation effects" setting.
#[cfg(windows)]
fn animations_off() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut on = 1i32;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut i32 as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && on == 0
}

#[cfg(not(windows))]
fn animations_off() -> bool {
    false
}

pub fn begin_frame() {
    with(|a| {
        if a.frame == 0 {
            a.still = animations_off();
        }
        a.frame += 1;
        a.busy = false;
        let now = a.frame;
        // Forget what has not been drawn for a while.
        if now.is_multiple_of(512) {
            a.tweens.retain(|_, t| t.seen + 512 > now);
        }
    })
}

/// Draw this last, in the root view.
pub fn driver() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            if with(|a| a.busy) {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .size_0()
}

fn run(key: (ElementId, &'static str), initial: f32, target: f32, ms: u64, delay: u64) -> f32 {
    with(|a| {
        let now = Instant::now();
        let length = Duration::from_millis(if a.still { 0 } else { ms });
        let delay = Duration::from_millis(if a.still { 0 } else { delay });
        let frame = a.frame;
        let t = a.tweens.entry(key).or_insert(Tween { from: 0., to: 0., start: now, length, seen: 0 });
        if t.seen == 0 || t.seen + 1 < frame {
            *t = Tween { from: initial, to: target, start: now + delay, length, seen: frame };
        } else if t.to != target {
            *t = Tween { from: t.at(now), to: target, start: now, length, seen: frame };
        }
        t.seen = frame;
        let (v, running) = (t.at(now), t.from != t.to && t.running(now));
        a.busy |= running;
        v
    })
}

/// Glides to `target`; starts there the first time.
pub fn value(key: impl Into<ElementId>, target: f32, ms: u64) -> f32 {
    run((key.into(), "value"), target, target, ms, 0)
}

/// Jumps to `target`, so that a later `value` glides from here.
pub fn jump(key: impl Into<ElementId>, target: f32) -> f32 {
    run((key.into(), "value"), target, target, 0, 0)
}

/// 0 to 1 from the moment the element appears.
pub fn enter(key: impl Into<ElementId>, ms: u64) -> f32 {
    run((key.into(), "enter"), 0., 1., ms, 0)
}

pub fn enter_after(key: impl Into<ElementId>, delay: u64, ms: u64) -> f32 {
    run((key.into(), "enter"), 0., 1., ms, delay)
}

/// For things that open and close. `None` once it is fully closed. Call it every frame.
pub fn presence(key: impl Into<ElementId>, open: bool, ms: u64) -> Option<f32> {
    let v = run((key.into(), "presence"), 0., open as u32 as f32, ms, 0);
    (open || v > 0.001).then_some(v)
}

/// 0 to 1 while the mouse is over an element that has `track_hover`.
pub fn hover(id: &ElementId) -> f32 {
    let key = (id.clone(), "hover");
    let on = with(|a| {
        let gone = a.tweens.get(&key).is_none_or(|t| t.seen + 1 < a.frame);
        if gone {
            a.hovered.remove(id);
        }
        a.hovered.contains(id)
    });
    run(key, 0., on as u32 as f32, QUICK, 0)
}

pub fn track_hover(id: ElementId) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |inside, window, _| {
        with(|a| if *inside { a.hovered.insert(id.clone()) } else { a.hovered.remove(&id) });
        window.refresh();
    }
}

pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0. {
        return a;
    }
    if t >= 1. {
        return b;
    }
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }.into()
}

/// Opens and closes with its natural height. `gap` is the parent's gap, which it opens too.
pub fn collapse<E: IntoElement>(
    key: impl Into<ElementId>,
    open: bool,
    gap: f32,
    content: impl FnOnce() -> E,
) -> Option<AnyElement> {
    let key = key.into();
    let v = presence(key.clone(), open, NORMAL)?;
    let height = with(|a| a.heights.get(&key).copied());
    let moving = v < 1.;
    let inner = div().relative().w_full().flex().flex_col().child(content()).child(
        canvas(move |b, _, _| with(|a| _ = a.heights.insert(key, b.size.height)), |_, _, _, _| ())
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
    );
    // Never measured: lay it out unseen for one frame (only the gap shows), so the opening has a height to grow to.
    let Some(height) = height.filter(|_| moving).or((!moving).then_some(px(0.))) else {
        return Some(
            div()
                .relative()
                .w_full()
                .flex_none()
                .h(px(0.))
                .overflow_hidden()
                .child(inner.absolute().top_0().left_0().opacity(0.))
                .into_any_element(),
        );
    };
    // The negative margin sits inside a plain wrapper: on a flex item it made taffy size the parent as 0 tall.
    let moved = div()
        .w_full()
        .when(moving, |d| d.overflow_hidden().h(height * v).mt(px(-gap * (1. - v))).opacity(v))
        .child(inner);
    Some(
        div()
            .w_full()
            .flex_none()
            .child(moved)
            .into_any_element(),
    )
}

/// Height of something that unrolls: measured the last time it was drawn, guessed the first.
pub fn unrolled(key: &ElementId, guess: f32) -> f32 {
    with(|a| a.heights.get(key).map_or(guess, |h| f32::from(*h)))
}

/// Measures its parent for `unrolled`.
pub fn measure(key: ElementId) -> impl IntoElement {
    canvas(move |b, _, _| with(|a| _ = a.heights.insert(key, b.size.height)), |_, _, _, _| ())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// Wheel steps glide instead of jumping. Call while rendering, before the scrolled element.
pub fn smooth_scroll(key: impl Into<ElementId>, handle: &ScrollHandle) {
    let key = key.into();
    let now = f32::from(handle.offset().y);
    let low = -f32::from(handle.max_offset().height);
    let Some((shown, target)) = with(|a| a.scrolls.get(&key).copied()) else {
        with(|a| a.scrolls.insert(key, (now, now)));
        return;
    };
    // Content that got shorter pulls the view back in range; what we remember follows, or the
    // difference reads as a new step every frame and the glide restarts where it was, stuck.
    let shown = shown.clamp(low.min(0.), 0.);
    // Anything that moved the view since our last write is a new step.
    let step = now - shown;
    let target = if step.abs() > 0.01 { (target + step).clamp(low.min(0.), 0.) } else { target.clamp(low.min(0.), 0.) };
    if step.abs() > 0.01 {
        // Start the glide from where the view was before the step.
        jump(key.clone(), shown);
    }
    let y = value(key.clone(), target, NORMAL).clamp(low.min(0.), 0.);
    let y = if (y - target).abs() < 0.5 { target } else { y };
    if (y - now).abs() > 0.001 {
        handle.set_offset(point(handle.offset().x, px(y)));
    }
    with(|a| a.scrolls.insert(key, (y, target)));
}

#[cfg(test)]
mod tests {
    use super::{begin_frame, presence, value, with};
    use std::time::Duration;

    #[test]
    fn tweens_retarget_and_restart() {
        begin_frame();
        with(|a| a.still = false);
        assert_eq!(value("x", 0., 40), 0.);
        begin_frame();
        assert!(value("x", 1., 40) < 0.2 && with(|a| a.busy));
        std::thread::sleep(Duration::from_millis(60));
        begin_frame();
        assert_eq!(value("x", 1., 40), 1.);
        assert!(!with(|a| a.busy));
        // Not drawn for a frame: starts over at the target.
        begin_frame();
        begin_frame();
        assert_eq!(value("x", 5., 40), 5.);
        // Open, then closed: gone only after the closing animation.
        assert!(presence("p", true, 40).is_some());
        std::thread::sleep(Duration::from_millis(60));
        begin_frame();
        assert_eq!(presence("p", true, 40), Some(1.));
        begin_frame();
        assert!(presence("p", false, 40).is_some());
        std::thread::sleep(Duration::from_millis(60));
        begin_frame();
        assert_eq!(presence("p", false, 40), None);
    }
}

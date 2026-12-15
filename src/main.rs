#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anim;
mod auto;
mod captions;
mod clipboard;
mod compose;
mod crop;
mod cursor;
mod editor;
mod estimate;
mod export;
mod ffmpeg;
mod input;
mod libav;
mod motion;
mod naming;
mod panel;
mod player;
mod presets;
mod runner;
mod segments;
mod settings;
mod setup;
mod shell;
mod sound;
mod targets;
mod taskbar;
mod text;
mod theme;
mod tiktok;
mod update;
mod upscale;
mod widgets;

use gpui::*;
use settings::Settings;
use shell::Shell;
use std::path::PathBuf;
use theme::{Assets, Theme};

impl Global for Settings {}

fn main() {
    // How an update is tried before it replaces this exe: keep it.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", update::VERSION);
        return;
    }
    let opened = std::env::args_os()
        .skip(1)
        .find(|a| !a.to_string_lossy().starts_with('-'))
        .map(PathBuf::from);
    Application::new().with_assets(Assets).run(move |cx: &mut App| {
        let settings = Settings::load();
        cx.set_global(Theme::of(settings.palette()));
        input::bind_keys(cx);
        let bounds = match settings.window {
            Some([x, y, w, h]) if w >= 400. && h >= 300. => {
                Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
            }
            _ => Bounds::centered(None, size(px(1180.), px(760.)), cx),
        };
        cx.set_global(settings);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Trimmify".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                cx.observe_window_bounds(window, |_: &mut Shell, window, cx| {
                    if let WindowBounds::Windowed(b) = window.window_bounds() {
                        cx.global_mut::<Settings>().window = Some([
                            b.left().into(),
                            b.top().into(),
                            b.size.width.into(),
                            b.size.height.into(),
                        ]);
                    }
                })
                .detach();
                cx.on_app_quit(|_, cx| {
                    cx.global::<Settings>().save();
                    async {}
                })
                .detach();
                Shell::new(opened, window, cx)
            })
        })
        .unwrap();
        cx.activate(true);
    });
}

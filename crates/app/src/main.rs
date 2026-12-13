//! LoinDaw spike: a GPUI timeline, a real-time engine and VST3 plugins.

mod args;
mod bench;
mod catalog;
mod document;
mod frame_stats;
#[cfg(feature = "offscreen")]
mod offscreen;
mod peaks;
mod plugin_panel;
mod rack;
mod shell;
mod theme;
mod timeline;
mod timeline_paint;
mod ui;
#[cfg(test)]
mod ui_tests;
mod viewport;

use std::process::ExitCode;

use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, QuitMode, TitlebarOptions, WindowBounds,
    WindowOptions, actions, prelude::*, px, size,
};
use loindaw_engine::Engine;

use crate::args::Args;
use crate::bench::Bench;
use crate::document::Document;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::shell::Shell;
use crate::timeline::Timeline;

/// Reports allocations made on the audio thread. Debug builds only.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: loindaw_engine::CheckedAllocator = loindaw_engine::CheckedAllocator;

actions!(daw, [Rewind, ToggleLoop, DeleteClip, Undo, Redo, Quit]);

const DEMO_SEED: u64 = 7;

fn main() -> ExitCode {
    // Scanning starts this same executable as a child process.
    loindaw_host::run_scan_child_if_requested();

    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let project = loindaw_model::demo::project(args.clips, DEMO_SEED);
    #[cfg(feature = "offscreen")]
    if args.bench_offscreen {
        return match offscreen::run(Document::new(project)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let engine = Engine::start(&project, args.buffer_frames, args.mute)
        .inspect(|engine| println!("audio: {}", engine.output()))
        .inspect_err(|error| eprintln!("running without audio: {error}"))
        .ok();
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| open(args, Document::new(project), engine, cx));
    ExitCode::SUCCESS
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Rewind, Some("Daw")),
        KeyBinding::new("cmd-l", ToggleLoop, Some("Daw")),
        KeyBinding::new("backspace", DeleteClip, Some("Daw")),
        KeyBinding::new("cmd-z", Undo, Some("Daw")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Daw")),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

fn open(args: Args, document: Document, engine: Option<Engine>, cx: &mut App) {
    bind_keys(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    // Also makes Cmd-Q work while a plugin window is in front.
    cx.set_menus([
        Menu::new("LoinDaw").items([MenuItem::action("Quit LoinDaw", Quit)]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
        ]),
    ]);

    let rack = Rack::new(engine);
    cx.on_app_quit({
        let rack = rack.clone();
        move |_| {
            // Quitting ends in `exit`, which runs no Rust destructors, and
            // plugins crash there unless they were closed properly. GPUI offers
            // no hook without its state borrowed; see `Rack::is_closing`.
            rack.close();
            #[cfg(debug_assertions)]
            println!(
                "allocations on the audio thread: {}",
                loindaw_engine::allocation_violations()
            );
            async {}
        }
    })
    .detach();

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1440.0), px(800.0)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("LoinDaw".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(900.0), px(480.0))),
        // GPUI otherwise slows a window without focus to 30 fps, and this one
        // loses focus whenever a plugin editor is used.
        inactive_frame_interval: None,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let document = cx.new(|_| document);
        let bench = args.bench.then(|| Bench::new(None));
        let timeline = cx.new(|cx| Timeline::new(document.clone(), rack.clone(), bench, cx));
        let plugins = cx.new(|cx| {
            let paths = loindaw_host::find_bundles(loindaw_host::default_plugin_dir());
            PluginPanel::new(rack.clone(), paths, cx)
        });
        if let Some(path) = args.plugin.clone() {
            plugins.update(cx, |plugins, cx| plugins.load_bundle(path, cx));
        }
        #[cfg(feature = "capture")]
        if let Some((path, after)) = args.capture.clone() {
            capture(path, after, window, cx);
        }
        cx.new(|cx| {
            let mut shell = Shell::new(document, rack, timeline, plugins, args.mute, window, cx);
            if args.play {
                shell.toggle_play(cx);
            }
            shell
        })
    })
    .detach_and_log_err(cx);
    cx.activate(true);
}

/// Saves a picture of the window after a delay, then quits.
#[cfg(feature = "capture")]
fn capture(
    path: std::path::PathBuf,
    after: std::time::Duration,
    window: &gpui::Window,
    cx: &mut App,
) {
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        let image = window.update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.render_to_image()
        });
        match image.and_then(|image| image) {
            Ok(image) => image.save(&path).expect("the path is writable"),
            Err(error) => eprintln!("capture failed: {error}"),
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

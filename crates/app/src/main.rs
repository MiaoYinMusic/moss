//! Moss spike: a GPUI timeline, a real-time engine and VST3 plugins.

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
use moss_engine::Engine;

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
static ALLOCATOR: moss_engine::CheckedAllocator = moss_engine::CheckedAllocator;

actions!(
    daw,
    [GoToBeginning, ZoomIn, ZoomOut, DeleteClip, Undo, Redo, Quit]
);

const DEMO_SEED: u64 = 7;

fn main() -> ExitCode {
    // Scanning and loading plugins start this same executable as a child process.
    moss_host::run_child_if_requested();

    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let project = moss_model::demo::project(args.clips, DEMO_SEED);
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

/// The default key commands of Logic Pro. Plain characters (space, C) are in
/// `Shell::key_down`.
fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", GoToBeginning, Some("Daw")),
        KeyBinding::new("cmd-right", ZoomIn, Some("Daw")),
        KeyBinding::new("cmd-left", ZoomOut, Some("Daw")),
        KeyBinding::new("backspace", DeleteClip, Some("Daw")),
        KeyBinding::new("cmd-z", Undo, Some("Daw")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Daw")),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

fn open(args: Args, document: Document, engine: Option<Engine>, cx: &mut App) {
    bind_keys(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus([
        Menu::new("Moss").items([MenuItem::action("Quit Moss", Quit)]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Delete", DeleteClip),
        ]),
    ]);

    let rack = Rack::new(engine);
    cx.on_app_quit({
        let rack = rack.clone();
        move |_| {
            // Quitting ends in `exit`, which runs no Rust destructors.
            rack.close();
            #[cfg(debug_assertions)]
            println!(
                "allocations on the audio thread: {}",
                moss_engine::allocation_violations()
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
            title: Some("Moss".into()),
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
            let paths = moss_host::find_bundles(moss_host::default_plugin_dir());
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

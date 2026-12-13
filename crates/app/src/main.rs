//! Moss spike: a GPUI timeline, a real-time engine and VST3 plugins.

mod args;
mod bench;
pub mod bridge;
mod catalog;
pub mod channel_strip;
mod commands;
mod control_bar;
#[cfg(feature = "drive")]
mod drive;
pub mod workspace;
// The LCD, settings preview and offscreen runner still use the old import.
mod document {
    pub use crate::workspace::Command;
    #[cfg(any(test, feature = "offscreen"))]
    pub use crate::workspace::Workspace as Document;
}
mod entry;
mod frame_stats;
mod grid;
pub mod history_panel;
pub mod inspector;
mod menus;
pub mod mixer;
mod musical_time;
pub mod musical_typing;
#[cfg(feature = "offscreen")]
mod offscreen;
mod peaks;
pub mod people_panel;
pub mod piano_roll;
mod plan;
pub mod plugin_menu;
mod plugin_panel;
mod plugins_tab;
mod rack;
mod region_clipboard;
mod region_editor;
mod regions;
mod ruler;
mod settings;
mod settings_window;
pub mod share_dialog;
mod shell;
pub mod start_window;
mod text_field;
mod theme;
pub mod timeline;
mod timeline_paint;
mod track_dialogs;
mod track_header;
#[cfg(feature = "capture")]
mod tracks_capture;
mod ui;
#[cfg(test)]
mod ui_tests;
mod viewport;

use std::process::ExitCode;

use gpui::{
    App, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use moss_engine::{Engine, EngineOptions};

use crate::args::Args;
use crate::bench::Bench;
use crate::commands::Quit;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::shell::Shell;
use crate::timeline::Timeline;
use crate::workspace::Workspace;

/// Reports allocations made on the audio thread. Debug builds only.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: moss_engine::CheckedAllocator = moss_engine::CheckedAllocator;

const DEMO_SEED: u64 = 7;

fn main() -> ExitCode {
    // Scanning and loading plugins start this same executable as a child process.
    moss_host::run_child_if_requested();

    let args = std::env::args_os().skip(1);
    #[cfg(feature = "drive")]
    let (args, drive) = match drive::options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let args = match Args::parse(args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(feature = "drive")]
    if let Some(script) = drive {
        return drive::run(script, args);
    }
    #[cfg(feature = "capture")]
    if let Ok(tab) = std::env::var("MOSS_CAPTURE_SETTINGS") {
        return settings_window::capture(&args, &tab);
    }
    #[cfg(feature = "capture")]
    if let Some(show) = args.show.clone() {
        if matches!(
            show.as_str(),
            "library" | "library-empty" | "library-narrow"
        ) {
            return settings_window::capture(&args, &show);
        }
        if show == "controls" {
            return ui::capture_controls(&args);
        }
        if show.starts_with("tracks") {
            return match tracks_capture::capture(&show, &args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("Capture failed. {error}");
                    ExitCode::FAILURE
                }
            };
        }
        if !["mixer", "inspector", "plugins", "narrow", "empty"].contains(&show.as_str()) {
            return start_window::preview::capture(&show, &args);
        }
        return match mixer::capture(&show, args.mute, args.capture) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Capture failed. {error}");
                ExitCode::FAILURE
            }
        };
    }
    let demo = || Workspace::demo(moss_model::demo::editor(args.clips, DEMO_SEED));
    #[cfg(feature = "offscreen")]
    if args.bench_offscreen {
        return match offscreen::run(demo()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let document = if args.bench {
        demo()
    } else {
        Workspace::new(moss_model::Editor::in_memory(moss_model::Person {
            id: moss_model::PersonId::generate(),
            name: "You".into(),
            colour: None,
        }))
    };
    let engine = start_engine(&args, document.project());
    if engine.problem().is_none() {
        println!("audio: {}", engine.output());
    }
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| open(args, document, Some(engine), cx));
    ExitCode::SUCCESS
}

fn start_engine(args: &Args, project: &moss_model::Project) -> Engine {
    let options = EngineOptions {
        sample_rate: plan::SAMPLE_RATE,
        buffer_frames: args.buffer_frames,
        muted: args.mute,
        ..EngineOptions::default()
    };
    let engine = Engine::start(plan::of_project(project), options);
    if let Some(problem) = engine.problem() {
        eprintln!("running without audio: {problem}");
    }
    engine
}

fn open(args: Args, document: Workspace, engine: Option<Engine>, cx: &mut App) {
    commands::bind_keys(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus(commands::app_menus());

    plugins_tab::install(&args, cx);
    let rack = Rack::new(engine);
    cx.on_app_quit({
        let rack = rack.clone();
        move |_| {
            // Quitting ends in `exit`, which runs no Rust destructors.
            rack.close();
            #[cfg(debug_assertions)]
            {
                let count = moss_engine::allocation_violations();
                if cfg!(feature = "drive") {
                    eprintln!("allocations on the audio thread: {count}");
                } else {
                    println!("allocations on the audio thread: {count}");
                }
            }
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
        window_min_size: Some(size(px(1140.0), px(480.0))),
        // GPUI otherwise slows a window without focus to 30 fps, and this one
        // loses focus whenever a plugin editor is used.
        inactive_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        let document = cx.new(|_| document);
        let bench = args.bench.then(|| Bench::new(None));
        let timeline = cx.new(|cx| Timeline::new(document.clone(), rack.clone(), bench, cx));
        let plugins = cx.new(|cx| {
            let paths = plugins_tab::browser_paths(cx);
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
                shell.play_or_stop(cx);
            }
            shell
        })
    });
    #[cfg(feature = "drive")]
    if cx.has_global::<drive::Script>() {
        drive::register_state(cx, drive::project);
        drive::start(opening, cx);
        return;
    }
    opening.detach_and_log_err(cx);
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

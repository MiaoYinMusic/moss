//! Moss, a digital audio workstation for macOS on which people work together.

mod args;
mod audio_commands;
pub mod audio_editor;
mod automation_lanes;
mod automation_paint;
mod bench;
mod bounce_dialog;
pub mod bridge;
mod busy;
mod carry_out;
pub mod channel_strip;
mod commands;
mod control_bar;
#[cfg(feature = "drive")]
mod drive;
#[cfg(feature = "drive")]
mod drive_plugins;
#[cfg(feature = "drive")]
mod drive_state;
mod editor_paint;
pub mod effect_panel;
mod entry;
mod frame_stats;
mod globals;
mod grid;
pub mod history_panel;
mod icons;
pub mod inspector;
mod layout;
mod macos;
mod menus;
pub mod mixer;
mod musical_time;
pub mod musical_typing;
mod notices;
#[cfg(any(feature = "capture", feature = "offscreen"))]
mod offline;
#[cfg(feature = "offscreen")]
mod offscreen;
mod panels;
mod peaks;
pub mod people_panel;
pub mod piano_roll;
pub mod plugin_menu;
mod plugins_tab;
mod program;
mod region_clipboard;
mod regions;
mod report;
mod ruler;
mod settings;
mod settings_window;
pub mod share_dialog;
mod shell;
mod side_panel;
pub mod start_window;
mod takes;
mod takes_paint;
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
mod updates;
mod viewport;
pub mod workspace;

use std::process::ExitCode;

use gpui::QuitMode;

use crate::args::Args;
use crate::program::{OpenRequests, Parts};

/// Reports allocations made on the audio thread. Debug builds only.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: moss_engine::CheckedAllocator = moss_engine::CheckedAllocator;

fn main() -> ExitCode {
    // Scanning and loading plugins start this same executable as a child process.
    moss_host::run_child_if_requested();

    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        return bridge::agents::mcp::run();
    }

    // An update is asked this before it takes the place of this program.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version")
    {
        println!("{}", report::about());
        return ExitCode::SUCCESS;
    }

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
        if show.starts_with("effect-") {
            return effect_panel::capture(&show, &args);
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
    #[cfg(feature = "offscreen")]
    if args.bench_offscreen {
        return match offscreen::run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let parts = args
        .profile_folder()
        .and_then(|folder| Parts::open(&args, &folder));
    let (parts, notice) = match parts {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("{error}");
            program::explain(error);
            return ExitCode::FAILURE;
        }
    };
    let requests = OpenRequests::default();
    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    app.on_open_urls({
        let requests = requests.clone();
        move |urls| requests.add(urls)
    });
    app.run(move |cx| {
        let profile = parts.store.profile.clone();
        program::install(args, parts, cx);
        updates::install(&profile, cx);
        program::start(requests, notice, cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}

/// Saves a picture of the window after a delay, then quits.
#[cfg(feature = "capture")]
fn capture(
    path: std::path::PathBuf,
    after: std::time::Duration,
    window: &gpui::Window,
    cx: &mut gpui::App,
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

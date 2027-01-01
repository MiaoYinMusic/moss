//! Choose between the desktop app, the MCP helper and scripted runs.
//!
//! Moss, a digital audio workstation for macOS on which people work together.

#[macro_use(computer)]
extern crate moss_project_session;
#[macro_use(n, t)]
extern crate moss_ui_kit;

pub(crate) mod agents;
#[cfg(not(target_os = "macos"))]
#[path = "menus/app_menu.rs"]
mod app_menu;

mod application;
mod args;
pub mod audio_editor;
mod benchmark;
mod commands;
#[cfg(feature = "drive")]
mod drive;
pub mod effect_panel;
mod favorites;
mod file_dialogs;
mod interface_size;
mod issue_report;
#[cfg(test)]
#[path = "../../test-support/links.rs"]
mod links;
#[cfg_attr(target_os = "linux", path = "macos_linux.rs")]
#[cfg_attr(windows, path = "macos_windows.rs")]
mod macos;
mod menus;
pub mod mixer;
mod musical_time;
pub mod musical_typing;
#[cfg(any(feature = "capture", feature = "offscreen"))]
mod offline_session;
pub mod piano_roll;
pub mod presenters;
mod project_window;
mod settings;
// Keep the private fields of Settings out of the window.
#[path = "settings/window.rs"]
mod settings_window;
mod song_picture;
pub mod start_window;
pub mod timeline;
#[cfg(test)]
mod ui_tests;
mod updates;
mod widgets;

use std::process::ExitCode;

use gpui::QuitMode;

use crate::application::{OpenRequests, Parts};
use crate::args::Args;
use crate::interface_size::InterfaceSize;

/// Reports allocations made on the audio thread. Debug builds only.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: moss_audio_engine::CheckedAllocator = moss_audio_engine::CheckedAllocator;

fn main() -> ExitCode {
    // Scanning and loading plugins start this same executable as a child process.
    moss_plugin_host::run_child_if_requested();

    // The Wave Synth is not finished. Who tries it with a song must keep to this version.
    if std::env::var_os("MOSS_WAVE_SYNTH").is_some_and(|value| value == "1") {
        moss_project_session::offer_wave_synth();
    }

    // Regions on a main track are not finished either, and the same holds for them.
    if std::env::var_os("MOSS_STACK_MIDI").is_some_and(|value| value == "1") {
        moss_project_model::offer_stack_regions();
    }

    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        return agents::mcp::run();
    }

    // An update is asked this before it takes the place of this program.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version")
    {
        println!("{}", issue_report::about());
        return ExitCode::SUCCESS;
    }

    moss_plugin_host::raise_file_limit();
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
    if let Some(code) = &args.language
        && code != drive::AS_SET
    {
        use moss_ui_kit::words;
        words::follow(vec![code.clone()]);
        if !words::start(code) {
            eprintln!("There is no language {code}.");
            return ExitCode::FAILURE;
        }
    }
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
        #[cfg(feature = "offscreen")]
        if show == "wave-synth" {
            return effect_panel::measure_wave_synth();
        }
        #[cfg(feature = "offscreen")]
        if let Some(result) = effect_panel::measure(&show) {
            return result;
        }
        #[cfg(feature = "offscreen")]
        if show == "sampler" {
            return effect_panel::measure_sampler();
        }
        if show == "controls" {
            return widgets::capture_controls(&args);
        }
        let pictures = match &show {
            show if show.starts_with("tracks") => Some(timeline::capture::capture(show, &args)),
            show if show.starts_with("audio") => {
                Some(project_window::audio_panel::example::capture(show, &args))
            }
            _ => None,
        };
        if let Some(result) = pictures {
            return match result {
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
        return match benchmark::offscreen::run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(target_os = "linux")]
    if let Some(problem) = macos::display_problem() {
        eprintln!("{problem}");
        return ExitCode::FAILURE;
    }
    let folder = args.profile_folder();
    #[cfg(feature = "drive")]
    let is_told = args
        .language
        .as_deref()
        .is_some_and(|code| code != drive::AS_SET);
    #[cfg(not(feature = "drive"))]
    let is_told = false;
    // Whatever ends before this line speaks English, and so does a driven Moss: no story may depend
    // on the computer.
    if !is_told {
        settings::start_language(settings::of_computer(), folder.as_deref().ok());
    }
    let size = folder.as_deref().ok().and_then(settings::interface_size);
    let parts = folder.and_then(|folder| Parts::open(&args, &folder));
    let (parts, notice) = match parts {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("{error}");
            application::explain(error, size.unwrap_or(interface_size::USUAL));
            return ExitCode::FAILURE;
        }
    };
    let requests = OpenRequests::default();
    let size = InterfaceSize::default();
    let app = interface_size::application(&size).with_quit_mode(QuitMode::Explicit);
    app.on_open_urls({
        let requests = requests.clone();
        move |urls| requests.add(urls)
    });
    app.run(move |cx| {
        cx.set_global(size);
        let profile = parts.store.profile.clone();
        file_dialogs::install(cx);
        application::follow_reduce_motion(macos::reduces_motion, cx);
        macos::hear_keys_that_come_up_under_command();
        application::install(args, parts, cx);
        updates::install(&profile, cx);
        application::start(requests, notice, cx);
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

//! The file panels and questions of macOS. A script has none, so it says what is
//! chosen in the next one, before or while Moss waits for it.

use std::path::{Path, PathBuf};

use gpui::{App, PathPromptOptions, PromptLevel, Task, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Project,
    Folder,
    /// One or more files.
    Audio,
    Midi,
}

/// Empty if the user has cancelled.
pub fn open(wanted: Wanted, cx: &App) -> Task<Result<Vec<PathBuf>, String>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        return cx.spawn(async move |_| Ok(vec![answer.await.into()]));
    }
    let media = matches!(wanted, Wanted::Audio | Wanted::Midi);
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: media,
        directories: !media,
        multiple: media,
        prompt: Some(
            match wanted {
                Wanted::Project => "Open",
                Wanted::Folder => "Choose",
                Wanted::Audio => "Import",
                Wanted::Midi => "Import MIDI",
            }
            .into(),
        ),
    });
    cx.spawn(async move |_| match paths.await {
        Ok(Ok(paths)) => Ok(paths.unwrap_or_default()),
        Ok(Err(error)) => Err(panel_failed(error)),
        Err(_) => Err("The file panel was closed. Try again.".into()),
    })
}

/// Where to put something new. `None` if the user has cancelled.
pub fn save(folder: &Path, name: &str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        // Like the macOS panel, give Bounce a path with a parent folder.
        return cx.spawn(async move |_| {
            std::path::absolute(answer.await)
                .map(Some)
                .map_err(|error| format!("Choose a full path for the new file. {error}"))
        });
    }
    let path = cx.prompt_for_new_path(folder, Some(name));
    cx.spawn(async move |_| match path.await {
        Ok(Ok(path)) => Ok(path),
        Ok(Err(error)) => Err(panel_failed(error)),
        Err(_) => Err("The file panel was closed. Try again.".into()),
    })
}

/// Returns the index of the button, or `None` if nobody can answer any more.
pub fn ask(
    message: &str,
    detail: Option<&str>,
    buttons: &'static [&'static str],
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<usize>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        return cx.spawn(async move |_| {
            let answer = answer.await;
            buttons.iter().position(|button| *button == answer)
        });
    }
    let answer = window.prompt(PromptLevel::Warning, message, detail, buttons, cx);
    cx.spawn(async move |_| answer.await.ok())
}

#[cfg(target_os = "macos")]
fn panel_failed(error: impl std::fmt::Display) -> String {
    format!("macOS could not open its file panel. {error}")
}

#[cfg(target_os = "linux")]
fn panel_failed(error: impl std::fmt::Display) -> String {
    format!("The desktop could not open its file chooser. {error}")
}

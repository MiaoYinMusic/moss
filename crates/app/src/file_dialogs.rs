//! The file panels and questions of macOS. A script has none, so it says what is
//! chosen in the next one, before or while Moss waits for it.

use std::path::{Path, PathBuf};

use gpui::{App, PathPromptOptions, PromptButton, PromptLevel, Task, Window};
use moss_ui_kit::words::Text;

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
                Wanted::Project => t!("Open"),
                Wanted::Folder => t!("Choose"),
                Wanted::Audio => t!("Import"),
                Wanted::Midi => t!("Import MIDI"),
            }
            .into(),
        ),
    });
    cx.spawn(async move |_| match paths.await {
        Ok(Ok(paths)) => Ok(paths.unwrap_or_default()),
        Ok(Err(error)) => Err(panel_failed(error)),
        Err(_) => Err(t!("The file panel was closed. Try again.").into()),
    })
}

/// Where to put something new. `None` if the user has cancelled.
pub fn save(folder: &Path, name: &str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        crate::drive::marks::keep_out("The name for a new file", name);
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
        Err(_) => Err(t!("The file panel was closed. Try again.").into()),
    })
}

/// Returns the index of the button, or `None` if nobody can answer any more. A script answers
/// with the English of a button.
pub fn ask(
    message: &str,
    detail: Option<&str>,
    buttons: &'static [Text],
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<usize>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        let labels = buttons.iter().map(|it| it.look_up());
        for text in labels.chain(detail).chain([message]) {
            crate::drive::marks::shown(text);
        }
        let question = format!("Asked: {message}\n{}", detail.unwrap_or_default());
        eprintln!("{}", crate::drive::marks::clean(&question));
        return cx.spawn(async move |_| {
            let answer = answer.await;
            buttons.iter().position(|button| button.0 == answer)
        });
    }
    let labels = buttons.iter().map(|it| button(it.0, it.look_up()));
    let labels: Vec<_> = labels.collect();
    let answer = window.prompt(PromptLevel::Warning, message, detail, &labels, cx);
    cx.spawn(async move |_| answer.await.ok())
}

#[cfg(not(target_os = "linux"))]
fn panel_failed(error: impl std::fmt::Display) -> String {
    t!("macOS could not open its file panel. {error}", error)
}

#[cfg(target_os = "linux")]
fn panel_failed(error: impl std::fmt::Display) -> String {
    t!(
        "The desktop could not open its file chooser. {error}",
        error
    )
}

/// GPUI gives Escape only to a button that says “Cancel”, if nobody tells it which one it is.
fn button(english: &str, label: &'static str) -> PromptButton {
    match english {
        "OK" => PromptButton::ok(label),
        "Cancel" => PromptButton::cancel(label),
        _ => PromptButton::new(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_cancels_in_every_language() {
        assert!(button("Cancel", "取消").is_cancel());
        assert!(!button("Discard", "放弃").is_cancel());
        for english in ["OK", "Cancel", "Discard"] {
            assert_eq!(button(english, english), english.into());
        }
    }
}

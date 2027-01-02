//! The file panels and questions of macOS. A script has none, so it says what is
//! chosen in the next one, before or while Moss waits for it.

use std::path::{Path, PathBuf};

use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, Div, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, PathPromptOptions, PromptButton, PromptHandle, PromptLevel, PromptResponse,
    RenderablePromptHandle, SharedString, Stateful, Task, Window, div, prelude::*,
};
use moss_ui_kit::words::Text;

use crate::project_window::ProjectWindow;
use crate::widgets::{self, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Project,
    Folder,
    /// One or more files.
    Audio,
    /// One file that comes in the place of another one.
    Sample,
    Midi,
}

/// Empty if the user has cancelled.
pub fn open(wanted: Wanted, cx: &App) -> Task<Result<Vec<PathBuf>, String>> {
    #[cfg(feature = "drive")]
    if let Some(answer) = crate::drive::panel_answer(cx) {
        return cx.spawn(async move |_| Ok(vec![answer.await.into()]));
    }
    let media = matches!(wanted, Wanted::Audio | Wanted::Sample | Wanted::Midi);
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: media,
        directories: !media,
        multiple: media && wanted != Wanted::Sample,
        prompt: Some(
            match wanted {
                Wanted::Project => t!("Open"),
                Wanted::Folder => t!("Choose"),
                Wanted::Audio | Wanted::Sample => t!("Import"),
                Wanted::Midi => t!("Import MIDI"),
            }
            .into(),
        ),
    });
    cx.spawn(async move |cx| Ok(answer(paths, cx).await?.unwrap_or_default()))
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
    cx.spawn(async move |cx| answer(path, cx).await)
}

/// What somebody has chosen in a panel, or `None` if they have cancelled.
#[cfg_attr(not(target_os = "linux"), expect(unused_variables))]
async fn answer<T, E>(
    panel: impl Future<Output = Result<gpui::Result<Option<T>>, E>>,
    cx: &mut AsyncApp,
) -> Result<Option<T>, String> {
    match panel.await {
        Ok(Ok(chosen)) => {
            // Somebody may have done it with a key that is still down.
            #[cfg(target_os = "linux")]
            cx.update(|cx| {
                let key = if chosen.is_some() { "enter" } else { "escape" };
                crate::app_menu::key_is_down(key, cx);
            });
            Ok(chosen)
        }
        Ok(Err(error)) => Err(panel_failed(error)),
        Err(_) => Err(t!("The file panel was closed. Try again.").into()),
    }
}

#[derive(Default)]
struct Questions(Vec<AnyWindowHandle>);

impl Global for Questions {}

/// Whether a question waits in this window. macOS leaves the menus in reach above it, and what has
/// the keys keeps them, so the song behind it has to refuse its commands itself.
pub fn is_asking(window: &Window, cx: &App) -> bool {
    let questions = cx.try_global::<Questions>();
    questions.is_some_and(|questions| questions.0.contains(&window.window_handle()))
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
    let owner = window.window_handle();
    cx.default_global::<Questions>().0.push(owner);
    window.refresh();
    // It also ends if nobody waits for the answer any more.
    let pending = cx.new(|cx| {
        cx.on_release(|owner: &mut AnyWindowHandle, cx| {
            let questions = &mut cx.global_mut::<Questions>().0;
            if let Some(index) = questions.iter().position(|window| window == owner) {
                questions.swap_remove(index);
            }
            let _ = owner.update(cx, |_, window, _| window.refresh());
        })
        .detach();
        owner
    });
    let answer = prompt(message, detail, buttons, window, cx);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|_| drop(pending));
        answer
    })
}

fn prompt(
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

fn panel_failed(error: impl std::fmt::Display) -> String {
    if cfg!(target_os = "macos") {
        t!("macOS could not open its file panel. {error}", error)
    } else if cfg!(windows) {
        t!("Windows could not open its file dialog. {error}", error)
    } else {
        t!(
            "The desktop could not open its file chooser. {error}",
            error
        )
    }
}

/// GPUI gives Escape only to a button that says “Cancel”, if nobody tells it which one it is.
fn button(english: &str, label: &'static str) -> PromptButton {
    match english {
        "OK" => PromptButton::ok(label),
        "Cancel" => PromptButton::cancel(label),
        _ => PromptButton::new(label),
    }
}

/// Linux has no questions of its own. GPUI would draw one there that knows no keys and lets a click
/// through to the song.
pub fn install(cx: &mut App) {
    if cfg!(target_os = "linux") {
        cx.set_prompt_builder(question);
    }
}

pub(crate) fn question(
    _: PromptLevel,
    message: &str,
    detail: Option<&str>,
    buttons: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    // The key that is down may have opened this, and X11 does not say that it repeats.
    #[cfg(target_os = "linux")]
    crate::app_menu::use_up_key(cx);
    // The song does not always hear then that the key of a note comes up, whichever window asks.
    let windows = cx.windows().into_iter();
    for window in windows.filter_map(|window| window.downcast::<ProjectWindow>()) {
        // The song may be busy with asking this.
        cx.defer(move |cx| {
            let _ = window.update(cx, |song, _, cx| song.release_notes(cx));
        });
    }
    let question = cx.new(|cx| Question {
        message: message.to_owned().into(),
        detail: detail.map(|detail| detail.to_owned().into()),
        buttons: buttons.to_vec(),
        focus: cx.focus_handle(),
    });
    handle.with_view(question, window, cx)
}

struct Question {
    message: SharedString,
    detail: Option<SharedString>,
    buttons: Vec<PromptButton>,
    focus: FocusHandle,
}

impl Question {
    /// As on a Mac, Return is for the first button and Escape for Cancel.
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        widgets::keep_key(&event.keystroke, cx);
        let answer = match event.keystroke.key.as_str() {
            "enter" if !widgets::is_held(event, cx) => Some(0),
            "escape" if !widgets::is_held(event, cx) => {
                self.buttons.iter().position(PromptButton::is_cancel)
            }
            _ => None,
        };
        if let Some(answer) = answer {
            #[cfg(target_os = "linux")]
            crate::app_menu::use_up_key(cx);
            cx.emit(PromptResponse(answer));
        }
    }
}

impl EventEmitter<PromptResponse> for Question {}

impl Focusable for Question {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = self.buttons.iter().enumerate().map(|(i, button)| {
            let draw: fn(String, SharedString) -> Stateful<Div> = match i {
                0 => widgets::primary,
                _ => widgets::button,
            };
            draw(format!("answer-{i}"), button.label().clone())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(i))))
        });
        let dialog = widgets::dialog("question", self.message.clone())
            .children(
                self.detail
                    .clone()
                    .map(|detail| div().text_color(theme::text_dim()).child(detail)),
            )
            // The first one is at the right, where the other dialogs have it.
            .child(div().flex().flex_row_reverse().gap_2().children(buttons))
            .track_focus(&self.focus)
            .map(widgets::without_menu_key)
            .on_key_down(cx.listener(Self::key_down));
        div()
            .size_full()
            .font(widgets::font())
            .child(widgets::over_window(dialog))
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

    #[test]
    fn the_file_dialog_error_names_the_platform() {
        let expected = if cfg!(target_os = "macos") {
            "macOS could not open its file panel. No display."
        } else if cfg!(windows) {
            "Windows could not open its file dialog. No display."
        } else {
            "The desktop could not open its file chooser. No display."
        };
        assert_eq!(panel_failed("No display."), expected);
    }
}

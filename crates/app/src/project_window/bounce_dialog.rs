//! File > Bounce: what to write into a file, and how.

use std::path::{Path, PathBuf};

use gpui::{
    Context, DismissEvent, Div, Entity, EventEmitter, Focusable, MouseButton, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use moss_project_model::{Bars, TICKS_PER_WHOLE, TempoMap, Ticks};
use moss_project_session::{BounceRange, Format};
use moss_ui_kit::words;

use crate::musical_time::{Position, parse_position};
use crate::project_window::workspace::Workspace;
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{file_dialogs, widgets, widgets::theme};

const DIVISION: Ticks = TICKS_PER_WHOLE / 16;

pub struct BounceDialog {
    document: Entity<Workspace>,
    /// The fields show it only to the next tick of the display.
    proposed: (Ticks, Ticks),
    start: Entity<TextField>,
    end: Entity<TextField>,
    format: Format,
    problem: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for BounceDialog {}

impl BounceDialog {
    /// Proposes the cycle if it is on, or else the whole song.
    pub fn new(document: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let w = document.read(cx);
        let project = w.project();
        let cycle = w.session().transport().active_cycle();
        let proposed = cycle.unwrap_or((0, project.end()));
        let [start, end] = [proposed.0, proposed.1].map(|tick| text_of(tick, project.bars()));
        let start = cx.new(|cx| TextField::with_value(start, cx));
        let end = cx.new(|cx| TextField::with_value(end, cx));
        start.focus_handle(cx).focus(window, cx);
        let subscriptions = [&start, &end].map(|field| {
            cx.subscribe_in(field, window, |this, _, event, _, cx| match event {
                TextFieldEvent::Changed => this.check(cx),
                TextFieldEvent::Confirmed => this.choose_file(cx),
                TextFieldEvent::Cancelled => cx.emit(DismissEvent),
            })
        });
        Self {
            document,
            proposed,
            start,
            end,
            format: Format::Pcm24,
            problem: None,
            _subscriptions: subscriptions,
        }
    }

    fn range(&self, cx: &Context<Self>) -> Result<(Ticks, Ticks), SharedString> {
        let project = self.document.read(cx).project();
        let read = |field: &Entity<TextField>, proposed| {
            read(
                field.read(cx).text(),
                proposed,
                project.bars(),
                project.tempo(),
            )
        };
        let (start, end) = self.proposed;
        match (read(&self.start, start), read(&self.end, end)) {
            (Some(start), Some(end)) if start < end => Ok((start, end)),
            (Some(_), Some(_)) => Err(t!("The end must come after the start.").into()),
            _ => Err(t!("Enter a bar, or bar, beat, division and tick: 9 1 1 1").into()),
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.problem = self.range(cx).err();
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let (start, end) = match self.range(cx) {
            Ok(range) => range,
            Err(problem) => {
                self.problem = Some(problem);
                return cx.notify();
            }
        };
        let session = self.document.read(cx).session();
        let folder = (session.path())
            .and_then(|path| path.parent().map(Path::to_owned))
            .or_else(|| std::env::home_dir().map(|home| home.join("Music")))
            .unwrap_or_default();
        let name = format!("{}.wav", session.project().name());
        let file = file_dialogs::save(&folder, &name, cx);
        let format = self.format;
        cx.spawn(async move |this, cx| {
            let result = file.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(chosen)) => {
                    let path = with_extension(&chosen, "wav", &[]);
                    // The panel has only asked about the name that was typed. A link to a disk
                    // that is not there now would be replaced, too.
                    if path != chosen && path.symlink_metadata().is_ok() {
                        let text =
                            t!("That WAV file already exists. Choose its full name to replace it.");
                        this.problem = Some(text.into());
                        return cx.notify();
                    }
                    let range = BounceRange::Ticks(start, end);
                    this.bounce(&path, range, format, cx);
                }
                Ok(None) => {}
                Err(problem) => {
                    this.problem = Some(words::say(&problem).into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn bounce(&mut self, path: &Path, range: BounceRange, format: Format, cx: &mut Context<Self>) {
        let result = self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.bounce(path, range, format))
        });
        match result {
            // The control bar shows how far it is.
            Ok(_) => cx.emit(DismissEvent),
            Err(error) => {
                self.problem = Some(words::say(&error.to_string()).into());
                cx.notify();
            }
        }
    }
}

pub(crate) fn with_extension(path: &Path, extension: &str, aliases: &[&str]) -> PathBuf {
    if path.extension().is_some_and(|e| {
        e.eq_ignore_ascii_case(extension)
            || aliases.iter().any(|alias| e.eq_ignore_ascii_case(alias))
    }) {
        return path.to_owned();
    }
    // Keep the whole name, including a version such as "Song 1.2".
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    name.into()
}

fn row(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .w(px(84.0))
                .flex_none()
                .text_color(theme::text_dim())
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(content))
}

impl Render for BounceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let formats = [
            (Format::Pcm24, "bounce-24", t!("24-bit")),
            (Format::Float32, "bounce-32", t!("32-bit float")),
        ]
        .map(|(format, id, label)| {
            let is_chosen = self.format == format;
            widgets::toggle(id, label, is_chosen)
                .px_3()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.format = format;
                    cx.notify();
                }))
        });
        let dialog = div()
            .debug_selector(|| "bounce".into())
            .occlude()
            .w(px(400.0))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .floating()
            .key_context("TextField")
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t!("Bounce")),
            )
            .child(row(t!("Start"), self.start.clone()))
            .child(row(t!("End"), self.end.clone()))
            .child(row(t!("WAV file"), div().flex().gap_1().children(formats)))
            .child(
                div()
                    .text_xs()
                    .text_color(match self.problem {
                        Some(_) => theme::alarm(),
                        None => theme::text_dim(),
                    })
                    .child(self.problem.clone().unwrap_or_else(|| {
                        t!(
                            "48 kHz, stereo. The level stays as it is, and the tail after the end \
                             is kept."
                        )
                        .into()
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        widgets::button("bounce-cancel", t!("Cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    )
                    .child(
                        widgets::primary("bounce-ok", t!("Bounce…"))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(dialog)
    }
}

fn text_of(tick: Ticks, bars: &Bars) -> String {
    Position::of(tick, bars, DIVISION).to_string()
}

/// What a field says. A recording ends between two shown ticks. If nobody has typed
/// anything else, its end is meant, or what rings on behind it would be cut.
fn read(text: &str, proposed: Ticks, bars: &Bars, bpm: &TempoMap) -> Option<Ticks> {
    if text == text_of(proposed, bars) {
        return Some(proposed);
    }
    parse_position(text, bars, DIVISION, bpm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_recording_is_not_rounded_down() {
        let (bars, bpm) = (Bars::default(), &TempoMap::default());
        let end = 2 * TICKS_PER_WHOLE + 7_331;
        let text = text_of(end, &bars);
        assert_ne!(parse_position(&text, &bars, DIVISION, bpm), Some(end));
        assert_eq!(read(&text, end, &bars, bpm), Some(end));
        assert_eq!(read("2", end, &bars, bpm), Some(TICKS_PER_WHOLE));
        assert_eq!(read("2 x", end, &bars, bpm), None);
    }

    #[test]
    fn names_with_a_dot_still_become_wav_files() {
        let name = |path: &str| with_extension(Path::new(path), "wav", &[]);
        assert_eq!(name("/a/Song.WAV"), PathBuf::from("/a/Song.WAV"));
        assert_eq!(name("/a/Song 1.2"), PathBuf::from("/a/Song 1.2.wav"));
        assert_eq!(name("/a/青苔"), PathBuf::from("/a/青苔.wav"));
    }
}

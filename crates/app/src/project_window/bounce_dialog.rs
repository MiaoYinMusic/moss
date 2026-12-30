//! File > Bounce: what to write into a file, and how.

use std::path::{Path, PathBuf};

use gpui::{
    Context, DismissEvent, Div, Entity, EventEmitter, Focusable, MouseButton, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use moss_project_model::{Bars, TICKS_PER_WHOLE, TempoMap, Ticks};
use moss_project_session::{
    BounceRange, ExportOptions, FileFormat, FileKind, FileRate, Format, Normalize, RenderOptions,
    WRITES_M4A,
};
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
    format: FileFormat,
    /// What a WAV file gets, also while M4A is chosen.
    resolution: Format,
    normalize: Normalize,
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
            format: Format::Pcm24.into(),
            resolution: Format::Pcm24,
            normalize: Normalize::Off,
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

    fn set_wav(&mut self, is_wav: bool) {
        self.format.kind = match is_wav {
            true => FileKind::Wav(self.resolution),
            false => FileKind::M4a,
        };
    }

    fn set_resolution(&mut self, resolution: Format) {
        self.resolution = resolution;
        self.set_wav(true);
    }

    #[cfg(test)]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.problem = self.range(cx).err();
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let range = match self.range(cx) {
            Ok((start, end)) => BounceRange::Ticks(start, end),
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
        let options = ExportOptions {
            range,
            format: self.format,
            render: RenderOptions {
                normalize: self.normalize,
                ..Default::default()
            },
            include_tempo: false,
        };
        let extension = options.format.extension();
        let name = format!("{}.{extension}", session.project().name());
        let file = file_dialogs::save(&folder, &name, cx);
        cx.spawn(async move |this, cx| {
            let result = file.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(path)) => this.bounce(&path, options, cx),
                Ok(None) => {}
                Err(problem) => {
                    this.problem = Some(words::say(&problem).into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn bounce(&mut self, typed: &Path, options: ExportOptions, cx: &mut Context<Self>) {
        let path = with_ending_of(options.format, typed);
        // The panel has asked before replacing a file, but only about the name that was typed.
        // A link to a disk that is not there now would be replaced, too.
        if path != typed && path.symlink_metadata().is_ok() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.problem = Some(
                t!(
                    "There is already a file named “{name}”. Choose another name.",
                    name
                )
                .into(),
            );
            return cx.notify();
        }
        let result = self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.bounce_as(&path, options))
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

/// “Song.wav” becomes “Song.m4a” if that is what gets written.
fn with_ending_of(format: FileFormat, path: &Path) -> PathBuf {
    let extension = format.extension();
    let is_other = |ending: &std::ffi::OsStr| {
        let is = |other| ending.eq_ignore_ascii_case(other);
        !is(extension) && (is("wav") || is("m4a"))
    };
    match path.extension() {
        Some(ending) if is_other(ending) => path.with_extension(extension),
        _ => with_extension(path, extension, &[]),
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

impl BounceDialog {
    /// Buttons of which one is lit.
    fn choices<T: Copy + PartialEq + 'static>(
        &self,
        choices: impl IntoIterator<Item = (T, &'static str, &'static str)>,
        chosen: T,
        choose: fn(&mut Self, T),
        cx: &Context<Self>,
    ) -> Div {
        let buttons = choices.into_iter().map(|(choice, id, label)| {
            widgets::toggle(id, label, choice == chosen)
                .px_3()
                .on_click(cx.listener(move |this, _, _, cx| {
                    choose(this, choice);
                    this.check(cx);
                }))
        });
        div().flex().flex_wrap().gap_1().children(buttons)
    }

    /// What will be in the file, in lines.
    fn description(&self) -> Div {
        let peak = format!("{:.0}", self.format.highest_dbtp());
        div()
            .child(match self.format.kind {
                FileKind::Wav(_) => t!("Stereo, not compressed. The tail after the end is kept."),
                FileKind::M4a => t!("Stereo AAC, 256 kbit/s. The tail after the end is kept."),
            })
            .child(match self.normalize {
                Normalize::Off => t!("The level stays as it is.").to_owned(),
                Normalize::OverloadProtection => t!(
                    "A true peak above {peak} dBTP is turned down to {peak} dBTP.",
                    peak
                ),
                Normalize::On => t!("The true peak becomes {peak} dBTP.", peak),
            })
            .when(!WRITES_M4A, |it| {
                it.child(t!("M4A files can only be written on a Mac."))
            })
    }
}

impl Render for BounceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_wav = self.format.kind != FileKind::M4a;
        let kinds = [(true, "bounce-wav", "WAV"), (false, "bounce-m4a", "M4A")];
        let kinds = kinds.into_iter().filter(|it| it.0 || WRITES_M4A);
        let kinds = self.choices(kinds, is_wav, Self::set_wav, cx);
        let resolutions = [
            (Format::Pcm16, "bounce-16", t!("16-bit")),
            (Format::Pcm24, "bounce-24", t!("24-bit")),
            (Format::Float32, "bounce-32", t!("32-bit float")),
        ];
        let resolutions = self.choices(resolutions, self.resolution, Self::set_resolution, cx);
        let rates = [
            (FileRate::Hz44100, "bounce-44", "44.1 kHz"),
            (FileRate::Hz48000, "bounce-48", "48 kHz"),
        ];
        let rates = self.choices(
            rates,
            self.format.rate,
            |this, rate| this.format.rate = rate,
            cx,
        );
        let normalize = [
            (Normalize::Off, "bounce-off", t!("Off")),
            (
                Normalize::OverloadProtection,
                "bounce-overload",
                t!("Overload Protection Only"),
            ),
            (Normalize::On, "bounce-on", t!("On")),
        ];
        let set = |this: &mut Self, normalize| this.normalize = normalize;
        let normalize = self.choices(normalize, self.normalize, set, cx);
        let dialog = div()
            .debug_selector(|| "bounce".into())
            .occlude()
            .w(px(480.0))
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
            .child(row(t!("File Type"), kinds))
            .when(is_wav, |it| it.child(row(t!("Resolution"), resolutions)))
            .child(row(t!("Sample Rate"), rates))
            .child(row(t!("Normalize"), normalize))
            .child(
                div()
                    .text_xs()
                    .text_color(match self.problem {
                        Some(_) => theme::alarm(),
                        None => theme::text_dim(),
                    })
                    .child(match &self.problem {
                        Some(problem) => div().child(problem.clone()),
                        None => self.description(),
                    }),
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
pub(super) mod tests {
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

    #[test]
    fn a_bounce_gets_the_ending_of_its_kind() {
        let name = |kind, path: &str| {
            let rate = FileRate::Hz44100;
            with_ending_of(FileFormat { kind, rate }, Path::new(path))
        };
        let wav = FileKind::Wav(Format::Pcm16);
        for (kind, typed, expected) in [
            (FileKind::M4a, "/a/Song.wav", "/a/Song.m4a"),
            (FileKind::M4a, "/a/Song 1.2.WAV", "/a/Song 1.2.m4a"),
            (FileKind::M4a, "/a/Song 1.2", "/a/Song 1.2.m4a"),
            (FileKind::M4a, "/a/Song.M4A", "/a/Song.M4A"),
            (wav, "/a/Song.m4a", "/a/Song.wav"),
            (wav, "/a/Song.wav", "/a/Song.wav"),
            (wav, "/a/Song.mp3", "/a/Song.mp3.wav"),
        ] {
            assert_eq!(name(kind, typed), PathBuf::from(expected), "{typed}");
        }
    }

    use crate::presenters::support;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    fn open(
        cx: &mut TestAppContext,
    ) -> (
        support::Rig,
        Entity<Workspace>,
        Entity<BounceDialog>,
        &mut VisualTestContext,
    ) {
        let parts = support::Rig::without_project("bounce");
        let editor = moss_project_model::demo::editor(1, 7);
        let mut session =
            moss_project_session::Session::with_editor(editor, parts.setup()).unwrap();
        let track = session.project().clips().next().unwrap().track;
        let synth = moss_project_session::Instrument::Synth;
        session.insert_instrument(track, synth).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        let (dialog, cx) =
            cx.add_window_view(|window, cx| BounceDialog::new(document.clone(), window, cx));
        (parts, document, dialog, cx)
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let button = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
        cx.simulate_click(button.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn jobs(document: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
        cx.read(|cx| document.read(cx).session().bounce_jobs().count())
    }

    /// Until all files are there.
    pub fn finish_jobs(document: &Entity<Workspace>, cx: &mut VisualTestContext) {
        for () in support::attempts() {
            document.update(cx, |w, cx| {
                w.with_session(cx, |session| drop(session.tick()))
            });
            if jobs(document, cx) == 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("waited for too long: the files");
    }

    #[gpui::test]
    fn the_bounce_window_orders_what_it_shows(cx: &mut TestAppContext) {
        let (parts, document, dialog, cx) = open(cx);
        for id in ["bounce-16", "bounce-44", "bounce-on"] {
            click(cx, id);
        }
        assert_eq!(cx.debug_bounds("bounce-m4a").is_some(), WRITES_M4A);
        if WRITES_M4A {
            click(cx, "bounce-m4a");
            assert!(cx.debug_bounds("bounce-16").is_none());
            let format = cx.read(|cx| dialog.read(cx).format);
            assert_eq!(
                (format.kind, format.rate),
                (FileKind::M4a, FileRate::Hz44100)
            );
            click(cx, "bounce-wav");
        }
        click(cx, "bounce-ok");
        let path = parts.folder().join("Song.wav");
        cx.simulate_new_path_selection(|_| Some(path.with_extension("")));
        cx.run_until_parked();
        finish_jobs(&document, cx);
        // The rate and the bits of a sample.
        let file = std::fs::read(&path).unwrap();
        assert_eq!(file[24..28], 44_100_u32.to_le_bytes());
        assert_eq!(file[34..36], 16_u16.to_le_bytes());
        // The synthesizer is much quieter by itself.
        let samples = file[44..].as_chunks().0.iter();
        let highest = samples.map(|&sample| i16::from_le_bytes(sample).unsigned_abs());
        assert!(highest.max().unwrap() > 29_000);
    }

    /// The lowest one that a Mac allows, as in the test of the export window.
    #[gpui::test]
    fn the_bounce_window_fits_into_the_lowest_window(cx: &mut TestAppContext) {
        let (_parts, _document, _dialog, cx) = open(cx);
        let lowest = px(480.0 + crate::project_window::layout::TITLE_ROW_HEIGHT);
        cx.simulate_resize(gpui::size(px(1120.0), lowest));
        for id in ["bounce-24", "bounce-overload"] {
            click(cx, id);
            let panel = cx.debug_bounds("bounce").unwrap();
            assert!(
                panel.top() >= px(0.0) && panel.bottom() <= lowest,
                "{panel:?}"
            );
        }
    }

    /// The panel has asked about “Song”, and nobody about “Song.wav”.
    #[gpui::test]
    fn a_changed_ending_never_replaces_a_file(cx: &mut TestAppContext) {
        let (parts, document, dialog, cx) = open(cx);
        let old = parts.folder().join("Song.wav");
        std::fs::write(&old, "old").unwrap();
        for typed in ["Song", "Song.m4a"] {
            click(cx, "bounce-ok");
            cx.simulate_new_path_selection(|_| Some(parts.folder().join(typed)));
            cx.run_until_parked();
            assert_eq!(jobs(&document, cx), 0, "{typed}");
            let problem = cx.read(|cx| dialog.read(cx).problem.clone()).unwrap();
            assert!(problem.contains("“Song.wav”"), "{problem}");
        }
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        // Here the panel has asked.
        click(cx, "bounce-ok");
        cx.simulate_new_path_selection(|_| Some(old.clone()));
        cx.run_until_parked();
        assert_eq!(jobs(&document, cx), 1);
    }
}

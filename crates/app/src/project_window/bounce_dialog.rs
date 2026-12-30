//! File > Bounce: what to write into a file, and how.

use std::path::{Path, PathBuf};

use gpui::{
    App, Context, DismissEvent, Div, Entity, EventEmitter, Focusable, MouseButton, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use moss_project_model::{ClipId, SAMPLE_RATE, Ticks};
use moss_project_session::{
    BounceRange, ExportOptions, FileFormat, FileKind, FileRate, Format, NamedRange, NamedRanges,
    Normalize, RenderOptions, WRITES_M4A,
};
use moss_ui_kit::words;

use crate::project_window::bounce_range::{
    Edge, NAMES, Range, UNKNOWN, length_text, read, size_text, text_of,
};
use crate::project_window::workspace::Workspace;
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{file_dialogs, widgets, widgets::theme};

pub struct BounceDialog {
    document: Entity<Workspace>,
    range: Range,
    /// Where the names were last.
    named: NamedRanges,
    /// The last range with a name that the fields have shown. They show it only to the next tick
    /// of the display, and its texts still mean it after something else was typed.
    offered: (Ticks, Ticks),
    /// When the window opened. A recording that ends later selects its regions by itself.
    selected: Vec<ClipId>,
    start: Entity<TextField>,
    end: Entity<TextField>,
    /// The fields say no range, and `range` is the one before.
    is_unread: bool,
    format: FileFormat,
    /// What a WAV file gets, also while M4A is chosen.
    resolution: Format,
    normalize: Normalize,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for BounceDialog {}

impl BounceDialog {
    /// Proposes the cycle if it is on, or else the whole song.
    pub fn new(document: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let w = document.read(cx);
        let selected = w.selection().regions.clone();
        let transport = w.session().transport();
        let named = NamedRanges::of(w.project(), transport.cycle, &selected);
        let range = Range::Named(match transport.cycle_is_on {
            true => NamedRange::Cycle,
            false => NamedRange::Song,
        });
        let offered = range.place(&named).unwrap_or_default();
        let [start, end] = Edge::BOTH.map(|edge| text_of(edge.of(offered), w.project().bars()));
        let start = cx.new(|cx| TextField::with_value(start, cx));
        let end = cx.new(|cx| TextField::with_value(end, cx));
        start.focus_handle(cx).focus(window, cx);
        let mut subscriptions = vec![cx.observe(&document, |this, _, cx| this.follow(cx))];
        for (edge, field) in Edge::BOTH.into_iter().zip([&start, &end]) {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, _, event, _, cx| match event {
                    TextFieldEvent::Changed => this.read_fields(cx),
                    TextFieldEvent::Confirmed => this.choose_file(cx),
                    TextFieldEvent::Cancelled => cx.emit(DismissEvent),
                },
            ));
            let focus = field.focus_handle(cx);
            // Also when another program comes to the front.
            let left = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.write_field(edge, true, cx);
            };
            subscriptions.push(cx.on_blur(&focus, window, left));
        }
        Self {
            document,
            range,
            named,
            offered,
            selected,
            start,
            end,
            is_unread: false,
            format: Format::Pcm24.into(),
            resolution: Format::Pcm24,
            normalize: Normalize::Off,
            problem: None,
            _subscriptions: subscriptions,
        }
    }

    // ---- the range ---------------------------------------------------------

    fn place(&self) -> Option<(Ticks, Ticks)> {
        self.range.place(&self.named)
    }

    fn field(&self, edge: Edge) -> &Entity<TextField> {
        match edge {
            Edge::Start => &self.start,
            Edge::End => &self.end,
        }
    }

    /// What the field says.
    fn typed(&self, edge: Edge, cx: &App) -> Option<Ticks> {
        let project = self.document.read(cx).project();
        let exact = [self.place().unwrap_or_default(), self.offered].map(|range| edge.of(range));
        let text = self.field(edge).read(cx).text();
        read(text, &exact, project.bars(), project.tempo())
    }

    /// After somebody has typed, or the window has filled them in, which changes nothing.
    fn read_fields(&mut self, cx: &mut Context<Self>) {
        let shown = self.place().unwrap_or_default();
        let typed = Edge::BOTH.map(|edge| self.typed(edge, cx));
        let problem = match typed {
            [Some(start), Some(end)] if (start, end) == shown => None,
            [Some(start), Some(end)] if start < end => {
                self.range = Range::Ticks(start, end);
                None
            }
            [Some(_), Some(_)] => Some(t!("The end must come after the start.")),
            _ => Some(t!("Enter a bar, or bar, beat, division and tick: 9 1 1 1")),
        };
        self.is_unread = problem.is_some();
        if self.is_unread {
            // It is no longer the range of that name.
            self.range = Range::Ticks(shown.0, shown.1);
        }
        self.problem = problem.map(Into::into);
        cx.notify();
    }

    /// `in_full` turns “17” into “17 1 1 1”. A text that is wrong stays, or somebody who types
    /// a later start before a later end would lose it.
    fn write_field(&mut self, edge: Edge, in_full: bool, cx: &mut Context<Self>) {
        let tick = edge.of(self.place().unwrap_or_default());
        if self.is_unread || (!in_full && self.typed(edge, cx) == Some(tick)) {
            return;
        }
        let text = text_of(tick, self.document.read(cx).project().bars());
        let field = self.field(edge).clone();
        if field.read(cx).text() != text {
            field.update(cx, |field, cx| field.set_value(text, true, cx));
        }
    }

    fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        if let (Range::Named(_), Some(place)) = (range, self.place()) {
            self.offered = place;
        }
        for edge in Edge::BOTH {
            self.write_field(edge, false, cx);
        }
        cx.notify();
    }

    fn choose(&mut self, name: NamedRange, cx: &mut Context<Self>) {
        (self.is_unread, self.problem) = (false, None);
        self.set_range(Range::Named(name), cx);
    }

    /// Somebody may have changed the song, the cycle, its bars or its tempo.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        if w.is_closed() {
            return;
        }
        let cycle = w.session().transport().cycle;
        let named = NamedRanges::of(w.project(), cycle, &self.selected);
        let range = self.range.followed(&self.named, &named);
        self.named = named;
        self.set_range(range, cx);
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

    /// What gets into the file now.
    fn ready(&self) -> Option<(Ticks, Ticks)> {
        self.place().filter(|_| !self.is_unread)
    }

    /// How long the range is and how large its file gets, without the tail.
    fn length_and_size(&self, cx: &App) -> [String; 2] {
        let Some((start, end)) = self.ready() else {
            return [UNKNOWN; 2].map(Into::into);
        };
        let tempo = self.document.read(cx).project().tempo();
        let seconds = tempo.frames_between(start, end) / SAMPLE_RATE;
        [
            length_text(seconds),
            size_text(self.format.expected_bytes(seconds)),
        ]
    }

    /// The one thing that somebody has to know before anything else.
    fn refusal(&self) -> Option<SharedString> {
        let nothing = || t!("There is nothing to bounce. Add a region, or choose a valid range.");
        (self.problem.clone()).or_else(|| self.place().is_none().then(|| nothing().into()))
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let Some((start, end)) = self.ready() else {
            return;
        };
        let range = BounceRange::Ticks(start, end);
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
                    if !this.is_unread {
                        this.problem = None;
                    }
                    cx.notify();
                }))
        });
        div().flex().flex_wrap().gap_1().children(buttons)
    }

    /// The range that is chosen, if it has a name.
    fn lit(&self) -> Option<NamedRange> {
        self.range.lit(&self.named).filter(|_| !self.is_unread)
    }

    fn ranges(&self, cx: &Context<Self>) -> Div {
        let lit = self.lit();
        let buttons = NAMES.map(|name| {
            let (id, label) = match name {
                NamedRange::Song => ("bounce-song", t!("Whole Song")),
                NamedRange::Cycle => ("bounce-cycle", t!("Cycle Range")),
                NamedRange::Regions => ("bounce-selected", t!("Selected Regions")),
            };
            if self.named.get(name).is_none() {
                return widgets::placeholder(id, label).px_3();
            }
            widgets::toggle(id, label, lit == Some(name))
                .px_3()
                .on_click(cx.listener(move |this, _, _, cx| this.choose(name, cx)))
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
        let [length, size] = self.length_and_size(cx);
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
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t!("Bounce")),
                    )
                    .child(widgets::text("bounce-length", length))
                    .child(widgets::text("bounce-size", size).text_color(theme::text_dim())),
            )
            .child(row(t!("Range"), self.ranges(cx)))
            .child(row(t!("Start"), self.start.clone()))
            .child(row(t!("End"), self.end.clone()))
            .child(row(t!("File Type"), kinds))
            .when(is_wav, |it| it.child(row(t!("Resolution"), resolutions)))
            .child(row(t!("Sample Rate"), rates))
            .child(row(t!("Normalize"), normalize))
            .child(
                div()
                    .text_xs()
                    .text_color(match self.refusal() {
                        Some(_) => theme::alarm(),
                        None => theme::text_dim(),
                    })
                    .child(match self.refusal() {
                        Some(problem) => div().child(problem),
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
                    .child(match self.ready() {
                        None => widgets::placeholder("bounce-ok", t!("Bounce…")),
                        Some(_) => widgets::primary("bounce-ok", t!("Bounce…"))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                    }),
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::project_window::cards;
    use moss_project_model::{Bpm, TICKS_PER_WHOLE as BAR, TrackKind};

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
    // ---- the range ---------------------------------------------------------

    /// Bars 1 to 9 of a song with a region from 3 to 5 and one from 8 to 9. The cycle from 5 to 7
    /// is off. `prepare` gets both regions before the window opens.
    fn open_song(
        cx: &mut TestAppContext,
        prepare: impl FnOnce(&mut Workspace, [ClipId; 2], &mut Context<Workspace>),
    ) -> (
        support::Rig,
        Entity<Workspace>,
        Entity<BounceDialog>,
        &mut VisualTestContext,
    ) {
        let parts = support::Rig::without_project("bounce-range");
        let editor = moss_project_model::demo::editor(0, 7);
        let session = moss_project_session::Session::with_editor(editor, parts.setup()).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        document.update(cx, |w, cx| {
            let regions = w.edit(cx, |e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                Ok([
                    e.add_midi_clip(track, 2 * BAR, 2 * BAR, "")?,
                    e.add_midi_clip(track, 7 * BAR, BAR, "")?,
                ])
            });
            w.with_session(cx, |s| s.set_cycle(Some((4 * BAR, 6 * BAR)), false));
            prepare(w, regions.unwrap(), cx);
        });
        let (dialog, cx) =
            cx.add_window_view(|window, cx| BounceDialog::new(document.clone(), window, cx));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        (parts, document, dialog, cx)
    }

    fn select_first(w: &mut Workspace, [first, _]: [ClipId; 2], cx: &mut Context<Workspace>) {
        w.select(None, vec![first], cx);
    }

    fn texts(dialog: &Entity<BounceDialog>, cx: &mut VisualTestContext) -> [String; 2] {
        let text = |edge, cx: &App| dialog.read(cx).field(edge).read(cx).text().to_owned();
        cx.read(|cx| Edge::BOTH.map(|edge| text(edge, cx)))
    }

    /// In bars from 0.
    fn place(dialog: &Entity<BounceDialog>, cx: &mut VisualTestContext) -> Option<[f64; 2]> {
        let place = cx.read(|cx| dialog.read(cx).place())?;
        Some([place.0, place.1].map(|tick| tick as f64 / BAR as f64))
    }

    fn lit(dialog: &Entity<BounceDialog>, cx: &mut VisualTestContext) -> Option<NamedRange> {
        cx.read(|cx| dialog.read(cx).lit())
    }

    /// As somebody who goes there with the keys, and types.
    fn enter(dialog: &Entity<BounceDialog>, edge: Edge, text: &str, cx: &mut VisualTestContext) {
        dialog.update_in(cx, |this, window, cx| {
            cards::enter_field(this.field(edge), window, cx);
        });
        cx.run_until_parked();
        cx.simulate_input(text);
        cx.run_until_parked();
    }

    fn asks_for_a_file(cx: &mut VisualTestContext) -> bool {
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.did_prompt_for_new_path()
    }

    #[gpui::test]
    fn one_click_fills_in_both_fields(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, select_first);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "9 1 1 1"]);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
        for (id, name, expected) in [
            ("bounce-cycle", NamedRange::Cycle, ["5 1 1 1", "7 1 1 1"]),
            (
                "bounce-selected",
                NamedRange::Regions,
                ["3 1 1 1", "5 1 1 1"],
            ),
            ("bounce-song", NamedRange::Song, ["1 1 1 1", "9 1 1 1"]),
        ] {
            click(cx, id);
            assert_eq!(texts(&dialog, cx), expected, "{id}");
            assert_eq!(lit(&dialog, cx), Some(name));
            // Filling in the fields is no typing.
            let range = cx.read(|cx| dialog.read(cx).range);
            assert_eq!(range, Range::Named(name));
        }
    }

    #[gpui::test]
    fn selected_regions_are_never_proposed(cx: &mut TestAppContext) {
        for (is_on, name) in [(false, NamedRange::Song), (true, NamedRange::Cycle)] {
            let (_parts, _document, dialog, cx) = open_song(cx, |w, regions, cx| {
                select_first(w, regions, cx);
                w.with_session(cx, |s| s.set_cycle(Some((4 * BAR, 6 * BAR)), is_on));
            });
            assert_eq!(lit(&dialog, cx), Some(name));
        }
        // Nothing is selected, so there is nothing to click.
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        click(cx, "bounce-selected");
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
    }

    #[gpui::test]
    fn typing_clears_the_choice_and_a_fit_lights_it_again(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::End, "7", cx);
        assert_eq!(place(&dialog, cx), Some([0., 6.]));
        assert_eq!(lit(&dialog, cx), None);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "7"], "not while one types");
        enter(&dialog, Edge::Start, "5", cx);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Cycle));
        // A field that nobody types in says it in full.
        assert_eq!(texts(&dialog, cx), ["5", "7 1 1 1"]);
    }

    #[gpui::test]
    fn a_range_behind_the_old_one_can_be_typed_from_its_start(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::Start, "30", cx);
        assert_eq!(lit(&dialog, cx), None, "nothing is chosen for now");
        assert!(!asks_for_a_file(cx));
        enter(&dialog, Edge::End, "40", cx);
        assert_eq!(texts(&dialog, cx)[0], "30");
        assert_eq!(place(&dialog, cx), Some([29., 39.]));
        assert!(asks_for_a_file(cx));
    }

    #[gpui::test]
    fn the_window_follows_the_song_and_the_cycle(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, select_first);
        let edit = |cx: &mut VisualTestContext, start| {
            document.update(cx, |w, cx| {
                let track = w.project().clips().next().unwrap().track;
                w.edit(cx, |e| e.add_midi_clip(track, start * BAR, BAR, ""));
            });
            cx.run_until_parked();
        };
        edit(cx, 11);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "13 1 1 1"]);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));

        click(cx, "bounce-cycle");
        document.update(cx, |w, cx| {
            w.with_session(cx, |s| s.set_cycle(Some((BAR, 5 * BAR)), false))
        });
        cx.run_until_parked();
        assert_eq!(texts(&dialog, cx), ["2 1 1 1", "6 1 1 1"]);
        edit(cx, 19);
        assert_eq!(place(&dialog, cx), Some([1., 5.]));

        // Somebody deletes the regions: it stays where it was, and nothing is chosen.
        click(cx, "bounce-selected");
        document.update(cx, |w, cx| {
            let gone = w.selection().regions.clone();
            w.edit(cx, |e| e.delete_clips(&gone));
        });
        cx.run_until_parked();
        assert_eq!(place(&dialog, cx), Some([2., 4.]));
        assert_eq!(lit(&dialog, cx), None);
    }

    #[gpui::test]
    fn typed_positions_that_fit_the_cycle_do_not_follow_it(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::Start, "5", cx);
        enter(&dialog, Edge::End, "7", cx);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Cycle));
        document.update(cx, |w, cx| {
            w.with_session(cx, |s| s.set_cycle(Some((BAR, 5 * BAR)), true))
        });
        cx.run_until_parked();
        assert_eq!(place(&dialog, cx), Some([4., 6.]));
        assert_eq!(texts(&dialog, cx), ["5 1 1 1", "7"]);
        assert_eq!(lit(&dialog, cx), None);
    }

    /// Between two shown ticks, so that no text says it.
    #[gpui::test]
    fn the_end_of_a_recording_survives_every_way_in(cx: &mut TestAppContext) {
        const END: Ticks = 10 * BAR + 7_331;
        let (_parts, document, dialog, cx) = open_song(cx, |w, _, cx| {
            let track = w.project().clips().next().unwrap().track;
            let clip = w.edit(cx, |e| e.add_midi_clip(track, 9 * BAR, END - 9 * BAR, ""));
            w.select(None, vec![clip.unwrap()], cx);
        });
        let end = |cx: &mut VisualTestContext| cx.read(|cx| dialog.read(cx).place()).unwrap().1;
        let shown = texts(&dialog, cx)[1].clone();
        assert_eq!(end(cx), END, "the proposal");
        for id in [
            "bounce-cycle",
            "bounce-selected",
            "bounce-cycle",
            "bounce-song",
        ] {
            click(cx, id);
            assert!(id == "bounce-cycle" || end(cx) == END, "{id}");
        }
        for edge in [Edge::End, Edge::Start, Edge::End] {
            dialog.update_in(cx, |this, window, cx| {
                cards::enter_field(this.field(edge), window, cx);
            });
            cx.run_until_parked();
            assert_eq!(end(cx), END, "through the fields");
        }
        enter(&dialog, Edge::End, "4", cx);
        enter(&dialog, Edge::Start, "2", cx);
        assert_eq!(end(cx), 3 * BAR);
        enter(&dialog, Edge::End, &shown, cx);
        assert_eq!(end(cx), END, "typed again");
        document.update(cx, |w, cx| {
            w.edit(cx, |e| e.set_bpm(Bpm::new(90.).unwrap()));
        });
        cx.run_until_parked();
        assert_eq!(end(cx), END, "another tempo");
    }

    #[gpui::test]
    fn a_wrong_text_stays_and_bounces_nothing(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let problem = |cx: &mut VisualTestContext| cx.read(|cx| dialog.read(cx).problem.clone());
        enter(&dialog, Edge::End, "x", cx);
        assert!(problem(cx).unwrap().contains("9 1 1 1"));
        // Another program comes to the front, and Moss again.
        cx.deactivate_window();
        cx.run_until_parked();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "x"]);
        assert!(!asks_for_a_file(cx));
        click(cx, "bounce-ok");
        assert!(!cx.did_prompt_for_new_path());
        assert_eq!(lit(&dialog, cx), None);
        click(cx, "bounce-16");
        assert!(problem(cx).is_some(), "it is still wrong");

        click(cx, "bounce-song");
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "9 1 1 1"]);
        assert_eq!(problem(cx), None);
        assert!(asks_for_a_file(cx));
    }

    #[gpui::test]
    fn length_and_size_are_those_of_the_file(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        let shown = |cx: &mut VisualTestContext| cx.read(|cx| dialog.read(cx).length_and_size(cx));
        // Eight bars of two seconds, with 48,000 times 6 bytes.
        assert_eq!(shown(cx), ["0:16", "about 4.6 MB"]);
        click(cx, "bounce-16");
        click(cx, "bounce-44");
        assert_eq!(shown(cx), ["0:16", "about 2.8 MB"]);
        click(cx, "bounce-32");
        click(cx, "bounce-48");
        assert_eq!(shown(cx), ["0:16", "about 6.1 MB"]);
        click(cx, "bounce-cycle");
        assert_eq!(shown(cx), ["0:04", "about 1.5 MB"]);
        // Half as fast from bar 6 on, which is in the middle of the range.
        document.update(cx, |w, cx| {
            w.edit(cx, |e| e.add_tempo_point(5 * BAR, Bpm::new(60.)));
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), ["0:06", "about 2.3 MB"]);
        enter(&dialog, Edge::End, "x", cx);
        assert_eq!(shown(cx), ["—", "—"]);
        if WRITES_M4A {
            click(cx, "bounce-song");
            click(cx, "bounce-m4a");
            assert!(shown(cx)[1].ends_with("KB"));
        }
    }

    #[gpui::test]
    fn an_empty_song_says_why_it_cannot_be_bounced(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |w, regions, cx| {
            w.edit(cx, |e| e.delete_clips(&regions));
        });
        let refusal = |cx: &mut VisualTestContext| cx.read(|cx| dialog.read(cx).refusal());
        assert!(
            refusal(cx)
                .unwrap()
                .starts_with("There is nothing to bounce")
        );
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "1 1 1 1"]);
        assert!(!asks_for_a_file(cx));
        // The range has been the whole song all along.
        document.update(cx, |w, cx| {
            let track = w.project().tracks_in_order()[0].id;
            w.edit(cx, |e| e.add_midi_clip(track, BAR, BAR, ""));
        });
        cx.run_until_parked();
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "3 1 1 1"]);
        assert_eq!(refusal(cx), None);
        assert!(asks_for_a_file(cx));
    }

    /// Moss selects what was just recorded, by itself.
    #[gpui::test]
    fn a_new_take_does_not_move_the_selected_regions(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, select_first);
        document.update(cx, |w, cx| {
            let last = w.project().clips().find(|clip| clip.start == 7 * BAR);
            let last = last.unwrap().id;
            w.select(None, vec![last], cx);
        });
        cx.run_until_parked();
        click(cx, "bounce-selected");
        assert_eq!(place(&dialog, cx), Some([2., 4.]));
    }
}

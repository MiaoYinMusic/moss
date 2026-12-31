//! File > Bounce: what to write into a file, and how.

mod input;
mod look;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window, prelude::*,
};
use moss_project_model::{ClipId, SAMPLE_RATE, Ticks};
use moss_project_session::{
    BounceRange, ExportOptions, FileFormat, Format, NamedRange, NamedRanges, Normalize,
    RenderOptions,
};
use moss_ui_kit::words;

use self::input::{Drag, Stop};
use crate::file_dialogs;
use crate::project_window::bounce_picture::{self, Lines};
use crate::project_window::bounce_range::{
    Edge, NAMES, Range, UNKNOWN, length_text, read, size_text, text_of,
};
use crate::project_window::workspace::Workspace;
use crate::widgets::text_field::{TextField, TextFieldEvent};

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
    /// What they said when the window last read or wrote them. Anything else was typed.
    texts: [String; 2],
    /// The fields say no range, and `range` is the one before.
    is_unread: bool,
    format: FileFormat,
    /// What a WAV file gets, also while M4A is chosen.
    resolution: Format,
    normalize: Normalize,
    problem: Option<SharedString>,
    /// Until the document says something. While it plays it says nothing.
    lines: Option<Rc<Lines>>,
    drag: Option<Drag>,
    /// The ticks where the edges were drawn last. They can be on their way.
    drawn: Option<[f32; 2]>,
    /// Has the keys while nothing in the window has them.
    focus: FocusHandle,
    /// In the order of [`Stop::ALL`].
    handles: [FocusHandle; Stop::ALL.len()],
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
        let texts = Edge::BOTH.map(|edge| text_of(edge.of(offered), w.project().bars()));
        let [start, end] = texts
            .clone()
            .map(|text| cx.new(|cx| TextField::with_value(text, cx).bare().centered()));
        start.focus_handle(cx).focus(window, cx);
        let handles = Stop::ALL.map(|stop| match stop {
            Stop::Field(Edge::Start) => start.focus_handle(cx),
            Stop::Field(Edge::End) => end.focus_handle(cx),
            _ => cx.focus_handle(),
        });
        let mut subscriptions = vec![cx.observe(&document, |this, _, cx| this.follow(cx))];
        for field in [&start, &end] {
            // Return and Escape never get there.
            subscriptions.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, TextFieldEvent::Changed) {
                    this.read_fields(cx);
                }
            }));
            let focus = field.focus_handle(cx);
            // The other field may have waited for this, too.
            let left = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                // When another program comes to the front, somebody may go on typing afterwards.
                // And the window can stay for a question after its project is closed.
                if !window.is_window_active() || this.document.read(cx).is_closed() {
                    return;
                }
                for edge in Edge::BOTH {
                    this.write_field(edge, true, cx);
                }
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
            texts,
            is_unread: false,
            format: Format::Pcm24.into(),
            resolution: Format::Pcm24,
            normalize: Normalize::Off,
            problem: None,
            lines: None,
            drag: None,
            drawn: None,
            focus: cx.focus_handle(),
            handles,
            _subscriptions: subscriptions,
        }
    }

    // ---- the picture -------------------------------------------------------

    /// All that can be chosen is in it.
    fn shown_width(&self, cx: &App) -> Ticks {
        if let Some(drag) = &self.drag {
            return drag.width;
        }
        let project = self.document.read(cx).project();
        let ranges = NAMES.map(|name| self.named.get(name));
        let ranges = ranges.into_iter().chain([self.place()]).flatten();
        bounce_picture::width_for(project.bars(), ranges.map(|(_, end)| end))
    }

    fn lines(&mut self, cx: &App) -> Rc<Lines> {
        let w = self.document.read(cx);
        let draw = || {
            Rc::new(Lines::of(w.project(), |track| {
                w.session().track_state(track).silenced_by_solo
            }))
        };
        self.lines.get_or_insert_with(draw).clone()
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

    /// After somebody has typed, or the window has filled them in or selected them, which changes
    /// nothing.
    fn read_fields(&mut self, cx: &mut Context<Self>) {
        let texts = Edge::BOTH.map(|edge| self.field(edge).read(cx).text().to_owned());
        if texts == self.texts {
            return;
        }
        self.texts = texts;
        let shown = self.place().unwrap_or_default();
        let typed = Edge::BOTH.map(|edge| self.typed(edge, cx));
        let problem = match typed {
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
            self.texts[edge as usize].clone_from(&text);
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

    /// Somebody may have changed the song, the cycle, its bars or its tempo. While somebody holds
    /// the range nothing may move under the pointer, so it follows when the button is up.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        if w.is_closed() || self.drag.is_some() {
            return;
        }
        let cycle = w.session().transport().cycle;
        let named = NamedRanges::of(w.project(), cycle, &self.selected);
        self.lines = None;
        let range = self.range.followed(&self.named, &named);
        self.named = named;
        self.set_range(range, cx);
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

    /// The range that is chosen, if it has a name.
    fn lit(&self) -> Option<NamedRange> {
        self.range.lit(&self.named).filter(|_| !self.is_unread)
    }

    /// Whether this field is a reason that there is no range.
    fn is_wrong(&self, edge: Edge, cx: &App) -> bool {
        self.is_unread && (self.typed(edge, cx).is_none() || self.typed(edge.other(), cx).is_some())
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

    #[cfg(test)]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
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

#[cfg(test)]
pub(super) mod tests {
    use super::input::Choice;
    use super::*;
    use crate::project_window::cards;
    use crate::widgets::theme;
    use gpui::px;
    use moss_project_model::{Bpm, Loop, TICKS_PER_WHOLE as BAR, TrackKind};
    use moss_project_session::{FileKind, FileRate, WRITES_M4A};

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
    use gpui::{
        AccessibleAction, EntityInputHandler, Modifiers, TestAppContext, VisualTestContext,
    };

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
            assert_eq!(panel.size.height, px(look::HEIGHT));
            assert!(
                panel.top() >= px(4.0) && panel.bottom() <= lowest - px(4.0),
                "{panel:?}"
            );
        }
    }

    #[gpui::test]
    fn the_bounce_window_is_at_most_620_wide(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open(cx);
        cx.simulate_resize(gpui::size(px(1000.0), px(640.0)));
        let panel = cx.debug_bounds("bounce").unwrap();
        assert!(
            (px(592.0)..=px(620.0)).contains(&panel.size.width),
            "{panel:?}"
        );
        // Nothing gets out of it, nothing covers anything else.
        for row in [
            &[
                "bounce-song",
                "bounce-cycle",
                "bounce-selected",
                "bounce-start",
                "bounce-end",
            ][..],
            &["bounce-16", "bounce-24", "bounce-32"],
            &["bounce-off", "bounce-overload", "bounce-on"],
            &["bounce-level", "bounce-cancel", "bounce-ok"],
        ] {
            let mut left = panel.left() + px(20.0);
            for id in row {
                let place = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
                assert!(place.left() >= left - px(0.5), "{id}: {place:?}, {left}");
                left = place.right();
            }
            assert!(left <= panel.right() - px(19.5), "{row:?}: {left}");
        }
        drop(dialog);
    }

    #[gpui::test]
    fn file_type_stays_under_the_pointer(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open(cx);
        let places = |cx: &mut VisualTestContext| {
            ["bounce-picture", "bounce-wav"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let before = places(cx);
        dialog.update(cx, |this, cx| {
            this.choose(Choice::M4a, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("bounce-16").is_none());
        assert_eq!(places(cx), before);
    }

    #[gpui::test]
    fn a_choice_moves_no_other_button(cx: &mut TestAppContext) {
        const CHOICES: [&str; 11] = [
            "bounce-song",
            "bounce-cycle",
            "bounce-selected",
            "bounce-16",
            "bounce-24",
            "bounce-32",
            "bounce-44",
            "bounce-48",
            "bounce-off",
            "bounce-overload",
            "bounce-on",
        ];
        let (_parts, _document, dialog, cx) = open_song(cx, select_first);
        let places = |cx: &mut VisualTestContext| {
            let others = [
                "bounce-start",
                "bounce-length",
                "bounce-cancel",
                "bounce-ok",
            ];
            let all = CHOICES.into_iter().chain(others);
            all.map(|id| (id, cx.debug_bounds(id).unwrap().left()))
                .collect::<Vec<_>>()
        };
        let before = places(cx);
        for id in CHOICES {
            click(cx, id);
            assert_eq!(places(cx), before, "{id}");
        }
        // Only a length below a second, “< 0:01”, needs more room.
        for text in ["9", "90", "4 2", "x"] {
            enter(&dialog, Edge::End, text, cx);
            assert_eq!(places(cx), before, "{text}");
        }
    }

    /// Off, Overload Protection Only and On, in English and with words that are longer.
    #[test]
    fn long_names_of_a_setting_stay_in_the_window() {
        let taken = |inside: f32, names: [f32; 3]| {
            let beside = look::beside_choice(inside, &names);
            names.map(|name| name + beside).iter().sum::<f32>() + 6.0
        };
        let short = [21.0, 154.0, 20.0];
        assert_eq!(taken(486.0, short), 387.0);
        let long = [36.0, 224.0, 26.0];
        assert!(taken(451.0, long) <= 451.0, "{}", taken(451.0, long));
        // The names themselves are never cut.
        assert_eq!(taken(300.0, long), 442.0);
    }

    #[gpui::test]
    fn a_long_name_leaves_length_and_size_alone(cx: &mut TestAppContext) {
        let (_parts, document, _dialog, cx) = open(cx);
        let places = |cx: &mut VisualTestContext| {
            ["bounce-length", "bounce-size"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let before = places(cx);
        document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.rename_project(&"A song without any end ".repeat(8))
            });
        });
        cx.run_until_parked();
        assert_eq!(places(cx), before);
        let name = cx.debug_bounds("bounce-song-name").unwrap();
        assert!(name.right() < before[0].left(), "{name:?}");
    }

    #[gpui::test]
    fn a_solo_from_elsewhere_makes_lines_gray(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |w, _, cx| {
            w.edit(cx, |e| {
                let track = e.add_track(TrackKind::Instrument, "Bass", None)?;
                e.add_midi_clip(track, 0, BAR, "")
            });
        });
        let grays = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let lines = cx.read(|cx| dialog.read(cx).lines.clone()).unwrap();
            let gray = theme::text_dim().opacity(0.45);
            let color = |lane: &Vec<bounce_picture::Line>| lane[0].color == gray;
            lines.0.iter().map(color).collect::<Vec<_>>()
        };
        assert_eq!(grays(cx), [false, false]);
        document.update(cx, |w, cx| {
            let track = w.project().clips().find(|clip| clip.start == 0);
            let track = track.unwrap().track;
            w.with_session(cx, |s| s.solo_tracks(&[track], true));
        });
        assert_eq!(grays(cx), [true, false]);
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
            click(cx, "bounce-24");
            assert_eq!(cx.read(|cx| dialog.read(cx).problem.clone()), None);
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
        // Start could not be written out as long as it was behind End.
        enter_stop(&dialog, Stop::Rate, cx);
        assert_eq!(texts(&dialog, cx), ["30 1 1 1", "40 1 1 1"]);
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

    /// A friend adds one bar behind bar `start`, counted from 0.
    fn add_bar(document: &Entity<Workspace>, start: Ticks, cx: &mut VisualTestContext) {
        document.update(cx, |w, cx| {
            let track = w.project().tracks_in_order()[0].id;
            w.edit(cx, |e| e.add_midi_clip(track, start * BAR, BAR, ""));
        });
        cx.run_until_parked();
    }

    /// Whoever types 9 gets no more than that, also if the whole song ends there now.
    #[gpui::test]
    fn a_typed_position_stays_also_if_it_says_what_was_chosen(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        // Going through the fields is no typing.
        for edge in [Edge::End, Edge::Start, Edge::End] {
            enter_stop(&dialog, Stop::Field(edge), cx);
        }
        assert_eq!(
            cx.read(|cx| dialog.read(cx).range),
            Range::Named(NamedRange::Song)
        );
        enter(&dialog, Edge::End, "9", cx);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
        add_bar(&document, 11, cx);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "9"]);
        assert_eq!(place(&dialog, cx), Some([0., 8.]));
        assert_eq!(lit(&dialog, cx), None);
    }

    #[gpui::test]
    fn a_wrong_text_takes_the_name_from_the_range(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::End, "x", cx);
        add_bar(&document, 11, cx);
        assert_eq!(place(&dialog, cx), Some([0., 8.]));
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "x"]);
    }

    #[gpui::test]
    fn typing_goes_on_after_another_program_was_in_front(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::End, "7", cx);
        cx.deactivate_window();
        cx.run_until_parked();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_input(" 3");
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "7 3"]);
        assert_eq!(place(&dialog, cx), Some([0., 6.5]));
        // Here somebody has left it.
        enter_stop(&dialog, Stop::Rate, cx);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "7 3 1 1"]);
    }

    /// The second half of a region that is split has another ID.
    #[gpui::test]
    fn a_range_of_regions_gets_longer_and_never_shorter(cx: &mut TestAppContext) {
        for is_split in [false, true] {
            let (_parts, document, dialog, cx) = open_song(cx, select_first);
            click(cx, "bounce-selected");
            document.update(cx, |w, cx| {
                let regions = w.selection().regions.clone();
                w.edit(cx, |e| match is_split {
                    true => e.split_clips(&regions, 3 * BAR).map(drop),
                    false => e.loop_clips(&regions, Loop::Until(6 * BAR)).map(drop),
                });
            });
            cx.run_until_parked();
            let (range, name) = match is_split {
                true => ([2., 4.], None),
                false => ([2., 6.], Some(NamedRange::Regions)),
            };
            assert_eq!(place(&dialog, cx), Some(range));
            assert_eq!(lit(&dialog, cx), name);
        }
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
    // ---- taking hold of it -------------------------------------------------

    /// In the picture, `bars` from the start of the song, which is shown until bar 9.
    fn spot(cx: &mut VisualTestContext, bars: f32) -> gpui::Point<gpui::Pixels> {
        let picture = cx.debug_bounds("bounce-picture").unwrap();
        let song = picture.size.width - px(40.0);
        picture.origin + gpui::point(px(20.0) + song * (bars / 8.0), px(110.0))
    }

    fn press(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::default());
    }

    fn move_to(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        cx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    fn release(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    fn enter_stop(dialog: &Entity<BounceDialog>, stop: Stop, cx: &mut VisualTestContext) {
        dialog.update_in(cx, |this, window, cx| this.enter(stop, window, cx));
        cx.run_until_parked();
    }

    fn focused(dialog: &Entity<BounceDialog>, cx: &mut VisualTestContext) -> Option<Stop> {
        dialog.update_in(cx, |this, window, _| this.focused(window))
    }

    /// How often it wants to be closed.
    fn closes(
        dialog: &Entity<BounceDialog>,
        cx: &mut VisualTestContext,
    ) -> std::rc::Rc<std::cell::Cell<usize>> {
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = count.clone();
        cx.update(|_, cx| {
            cx.subscribe(dialog, move |_, _: &DismissEvent, _| {
                counted.set(counted.get() + 1)
            })
            .detach();
        });
        count
    }

    fn key_event(key: &'static str, is_held: bool) -> gpui::KeyDownEvent {
        gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held,
            prefer_character_input: false,
        }
    }

    #[gpui::test]
    fn edges_snap_to_bar_lines(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        let near = |x, cx: &mut VisualTestContext| spot(cx, x) + gpui::point(px(5.0), px(0.0));
        // A press alone moves nothing, also not to the next line.
        let grip = near(8.0, cx);
        press(cx, grip);
        assert_eq!(focused(&dialog, cx), Some(Stop::Grip(Edge::End)));
        move_to(cx, grip + gpui::point(px(1.0), px(0.0)));
        release(cx, grip);
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));

        press(cx, grip);
        let target = near(5.7, cx);
        move_to(cx, target);
        assert_eq!(
            texts(&dialog, cx),
            ["1 1 1 1", "7 1 1 1"],
            "while it is held"
        );
        let target = near(5.2, cx);
        move_to(cx, target);
        release(cx, target);
        assert_eq!(place(&dialog, cx), Some([0., 5.]));
        assert_eq!(lit(&dialog, cx), None);
        // Nobody holds it any more.
        let far = near(2.0, cx);
        cx.simulate_mouse_move(far, None, Modifiers::default());
        assert_eq!(place(&dialog, cx), Some([0., 5.]));

        // Behind the first bar come one of 7/8 and then those of 3/4.
        document.update(cx, |w, cx| {
            let of = |beats, unit| moss_project_model::TimeSignature::new(beats, unit);
            w.edit(cx, |e| {
                e.set_signature(BAR, of(7, 8))?;
                e.set_signature(BAR + BAR * 7 / 8, of(3, 4))
            });
        });
        cx.run_until_parked();
        enter_stop(&dialog, Stop::Grip(Edge::Start), cx);
        for expected in [1.0, 1.875, 2.625] {
            cx.simulate_keystrokes("right");
            assert_eq!(place(&dialog, cx).unwrap()[0], expected);
        }
        cx.simulate_keystrokes("left");
        assert_eq!(texts(&dialog, cx)[0], "3 1 1 1");
        cx.simulate_keystrokes("home");
        assert_eq!(place(&dialog, cx).unwrap()[0], 0.0);
        enter_stop(&dialog, Stop::Grip(Edge::End), cx);
        cx.simulate_keystrokes("end");
        // The first bar line behind the end of the song.
        let end = place(&dialog, cx).unwrap()[1];
        assert!((8.0..8.75).contains(&end), "{end}");
    }

    #[gpui::test]
    fn the_range_moves_as_a_whole(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::Start, "2", cx);
        enter(&dialog, Edge::End, "4 3", cx);
        assert_eq!(place(&dialog, cx), Some([1., 3.5]));
        later(cx, 1000);
        let from = spot(cx, 2.0);
        press(cx, from);
        let to = spot(cx, 4.2);
        move_to(cx, to);
        assert_eq!(place(&dialog, cx), Some([3., 5.5]));
        // As far as the picture goes, and never before the song.
        let to = spot(cx, 30.0);
        move_to(cx, to);
        assert_eq!(place(&dialog, cx), Some([5., 7.5]));
        let to = spot(cx, -9.0);
        move_to(cx, to);
        release(cx, to);
        assert_eq!(place(&dialog, cx), Some([0., 2.5]));
        // The keys go to the window, and the field says what it is.
        assert_eq!(focused(&dialog, cx), None);
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "3 3 1 1"]);
    }

    /// The region that is selected is shorter than a bar and touches no bar line.
    fn open_short(
        cx: &mut TestAppContext,
    ) -> (
        support::Rig,
        Entity<Workspace>,
        Entity<BounceDialog>,
        &mut VisualTestContext,
    ) {
        let (parts, document, dialog, cx) = open_song(cx, |w, _, cx| {
            let track = w.project().tracks_in_order()[0].id;
            let clip = w.edit(cx, |e| e.add_midi_clip(track, BAR * 21 / 4, BAR / 2, ""));
            w.select(None, vec![clip.unwrap()], cx);
        });
        click(cx, "bounce-selected");
        later(cx, 1000);
        assert_eq!(place(&dialog, cx), Some([5.25, 5.75]));
        (parts, document, dialog, cx)
    }

    /// Left is earlier and right is later, also if there is no bar line on that side.
    #[gpui::test]
    fn an_edge_never_goes_against_the_hand(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_short(cx);
        for (edge, key) in [(Edge::Start, "right"), (Edge::End, "left")] {
            enter_stop(&dialog, Stop::Grip(edge), cx);
            cx.simulate_keystrokes(key);
            assert_eq!(place(&dialog, cx), Some([5.25, 5.75]), "{key}");
        }
        // Nothing has changed, and so it goes on following the regions.
        let range = cx.read(|cx| dialog.read(cx).range);
        assert_eq!(range, Range::Named(NamedRange::Regions));

        for (id, bars, expected) in [
            ("bounce-out", -0.1, [5.25, 5.75]),
            ("bounce-in", 0.1, [5.25, 5.75]),
            ("bounce-out", 0.1, [5.25, 6.0]),
            ("bounce-in", -0.1, [5.0, 6.0]),
        ] {
            let grip = cx.debug_bounds(id).unwrap().center();
            press(cx, grip);
            let to = grip + spot(cx, bars) - spot(cx, 0.0);
            move_to(cx, to);
            assert_eq!(place(&dialog, cx), Some(expected), "{id} {bars}");
            release(cx, to);
        }
    }

    #[gpui::test]
    fn the_range_as_a_whole_never_goes_against_the_hand(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_short(cx);
        let from = spot(cx, 5.5);
        press(cx, from);
        for (bars, expected) in [
            // The nearest bar line lies on the other side.
            (0.1, [5.25, 5.75]),
            (0.4, [6.0, 6.5]),
            (0.0, [5.25, 5.75]),
            (-0.1, [5.0, 5.5]),
        ] {
            let to = spot(cx, 5.5 + bars);
            move_to(cx, to);
            assert_eq!(place(&dialog, cx), Some(expected), "{bars}");
        }
        release(cx, from);
    }

    /// The song ends between two bar lines, and a hand shakes a little at each click.
    #[gpui::test]
    fn a_click_that_shakes_moves_no_edge(cx: &mut TestAppContext) {
        const END: Ticks = 9 * BAR + BAR * 5 / 8;
        let (_parts, _document, dialog, cx) = open_song(cx, |w, _, cx| {
            let track = w.project().tracks_in_order()[0].id;
            w.edit(cx, |e| e.add_midi_clip(track, 9 * BAR, END - 9 * BAR, ""));
        });
        let grip = cx.debug_bounds("bounce-out").unwrap().center();
        press(cx, grip);
        move_to(cx, spot_of(grip, 1.0));
        release(cx, spot_of(grip, 1.0));
        let range = cx.read(|cx| dialog.read(cx).range);
        assert_eq!(range, Range::Named(NamedRange::Song));
        assert_eq!(place(&dialog, cx), Some([0., END as f64 / BAR as f64]));
    }

    /// How much of the song the picture shows, in bars.
    fn shown_bars(dialog: &Entity<BounceDialog>, cx: &mut VisualTestContext) -> f64 {
        cx.read(|cx| dialog.read(cx).shown_width(cx)) as f64 / BAR as f64
    }

    #[gpui::test]
    fn the_picture_stays_as_wide_as_it_was_while_an_edge_is_held(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter(&dialog, Edge::End, "33", cx);
        later(cx, 1000);
        assert_eq!(shown_bars(&dialog, cx), 32.0);
        let grip = cx.debug_bounds("bounce-out").unwrap().center();
        press(cx, grip);
        // Half of the way to the start of the song.
        let to = grip + spot(cx, 4.0) - spot(cx, 8.0);
        move_to(cx, to);
        assert_eq!(place(&dialog, cx), Some([0., 16.]));
        assert_eq!(shown_bars(&dialog, cx), 32.0);
        release(cx, to);
        assert_eq!(shown_bars(&dialog, cx), 16.0);
    }

    #[gpui::test]
    fn a_friend_moves_nothing_under_a_held_edge(cx: &mut TestAppContext) {
        for is_moved in [false, true] {
            let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
            let grip = cx.debug_bounds("bounce-out").unwrap().center();
            press(cx, grip);
            let to = grip + spot(cx, if is_moved { 6.0 } else { 8.0 }) - spot(cx, 8.0);
            move_to(cx, to);
            let before = (edges(cx), texts(&dialog, cx));
            add_bar(&document, 12, cx);
            later(cx, 100);
            assert_eq!((edges(cx), texts(&dialog, cx)), before);
            let lines = cx.read(|cx| dialog.read(cx).lines.clone()).unwrap();
            let last = lines.0.iter().flatten().map(|line| line.to).max();
            assert_eq!(last, Some(8 * BAR), "nothing is drawn beside the picture");
            assert_eq!(shown_bars(&dialog, cx), 8.0);
            release(cx, to);
            assert_eq!(shown_bars(&dialog, cx), 13.0);
            let expected = if is_moved { "7 1 1 1" } else { "14 1 1 1" };
            assert_eq!(texts(&dialog, cx), ["1 1 1 1", expected]);
        }
    }

    #[gpui::test]
    fn a_drag_draws_only_what_has_changed(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = count.clone();
        cx.update(|_, cx| {
            cx.observe(&dialog, move |_, _| counted.set(counted.get() + 1))
                .detach();
        });
        let grip = cx.debug_bounds("bounce-out").unwrap().center();
        press(cx, grip);
        let near = grip + spot(cx, 6.0) - spot(cx, 8.0);
        move_to(cx, near);
        assert_eq!(place(&dialog, cx), Some([0., 6.]));
        count.set(0);
        // So little that the pointer does not leave the handle, which is less bright then.
        for step in 0..30 {
            move_to(cx, spot_of(near, step as f32 / 10.0));
        }
        assert_eq!(count.get(), 0);
        release(cx, near);
        assert!(count.get() > 0, "nobody holds it any more");
    }

    #[gpui::test]
    fn the_pointer_keeps_its_shape_during_a_drag(cx: &mut TestAppContext) {
        let shape = |cx: &mut VisualTestContext| {
            let shape = crate::ui_tests::zoom::cursor_style(cx);
            shape.as_str().unwrap_or("none").to_owned()
        };
        let (_parts, _document, _dialog, cx) = open_song(cx, |_, _, _| ());
        let hover = |cx: &mut VisualTestContext, at| {
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.run_until_parked();
        };
        // The whole song cannot move.
        let middle = spot(cx, 5.0);
        hover(cx, middle);
        assert_eq!(shape(cx), "none");
        click(cx, "bounce-cycle");
        later(cx, 1000);
        hover(cx, middle);
        assert_eq!(shape(cx), "OpenHand");
        let grip = cx.debug_bounds("bounce-out").unwrap().center();
        hover(cx, grip);
        assert_eq!(shape(cx), "ResizeLeftRight");
        let below = cx.debug_bounds("bounce-16").unwrap().center();
        for (from, held) in [(grip, "ResizeLeftRight"), (middle, "ClosedHand")] {
            press(cx, from);
            for to in [spot_of(from, -10.0), spot_of(from, -40.0), below] {
                move_to(cx, to);
                assert_eq!(shape(cx), held, "{to:?}");
            }
            release(cx, below);
            assert_eq!(shape(cx), "PointingHand");
            click(cx, "bounce-cycle");
            later(cx, 1000);
        }
    }

    #[gpui::test]
    fn hints_say_what_can_be_dragged_and_typed(cx: &mut TestAppContext) {
        let (_parts, _document, _dialog, cx) = open_song(cx, |_, _, _| ());
        let wait = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        };
        click(cx, "bounce-cycle");
        later(cx, 1000);
        for (id, hint) in [
            ("bounce-in", "Drag to move the start"),
            ("bounce-out", "Drag to move the end"),
            ("bounce-range", "Drag to move the range"),
            ("bounce-start", "Bar, beat, division and tick"),
            ("bounce-end", "Bar, beat, division and tick"),
        ] {
            let at = cx.debug_bounds(id).unwrap().center();
            cx.simulate_mouse_move(at, None, Modifiers::default());
            wait(cx);
            assert!(cx.debug_bounds(hint).is_some(), "{id}");
        }
        // It would lie over the picture while somebody drags.
        let grip = cx.debug_bounds("bounce-out").unwrap().center();
        press(cx, grip);
        move_to(cx, spot_of(grip, 1.0));
        wait(cx);
        assert!(cx.debug_bounds("Drag to move the end").is_none());
    }

    #[gpui::test]
    fn tab_goes_round_in_the_window(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        assert_eq!(focused(&dialog, cx), Some(Stop::Field(Edge::Start)));
        for choice in [Choice::Wav, Choice::M4a] {
            dialog.update(cx, |this, cx| this.choose(choice, cx));
            enter_stop(&dialog, Stop::Field(Edge::Start), cx);
            let mut stops = Stop::ALL.to_vec();
            stops.retain(|&stop| choice == Choice::Wav || stop != Stop::Resolution);
            stops.rotate_left(4);
            for &stop in &stops {
                cx.simulate_keystrokes("tab");
                assert_eq!(focused(&dialog, cx), Some(stop));
            }
            for &stop in stops.iter().rev().skip(1) {
                cx.simulate_keystrokes("shift-tab");
                assert_eq!(focused(&dialog, cx), Some(stop));
            }
        }
        // What is typed after a Tab replaces the field.
        enter_stop(&dialog, Stop::Field(Edge::Start), cx);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("5");
        assert_eq!(texts(&dialog, cx), ["1 1 1 1", "5"]);
    }

    #[gpui::test]
    fn arrows_choose_in_a_group(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        enter_stop(&dialog, Stop::Ranges, cx);
        cx.simulate_keystrokes("right");
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Cycle));
        // Nothing is selected, so it goes on to the first one.
        cx.simulate_keystrokes("right");
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
        enter(&dialog, Edge::End, "3", cx);
        enter_stop(&dialog, Stop::Ranges, cx);
        cx.simulate_keystrokes("space");
        assert_eq!(lit(&dialog, cx), Some(NamedRange::Song));
        enter_stop(&dialog, Stop::Resolution, cx);
        cx.simulate_keystrokes("left left");
        let kind = cx.read(|cx| dialog.read(cx).format.kind);
        assert_eq!(kind, FileKind::Wav(Format::Float32));
    }

    #[gpui::test]
    fn the_keys_stay_when_a_choice_goes(cx: &mut TestAppContext) {
        let (_parts, document, dialog, cx) = open_song(cx, |_, _, _| ());
        let closes = closes(&dialog, cx);
        enter_stop(&dialog, Stop::Resolution, cx);
        dialog.update(cx, |this, cx| this.choose(Choice::M4a, cx));
        cx.run_until_parked();
        assert_eq!(focused(&dialog, cx), Some(Stop::Kind));
        cx.simulate_keystrokes("escape");
        assert_eq!(closes.get(), 1);
        // A friend deletes everything while somebody holds an edge.
        enter_stop(&dialog, Stop::Grip(Edge::End), cx);
        document.update(cx, |w, cx| {
            let all: Vec<_> = w.project().clips().map(|clip| clip.id).collect();
            w.edit(cx, |e| e.delete_clips(&all));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        assert_eq!(closes.get(), 2);
    }

    #[gpui::test]
    fn releasing_a_held_return_does_not_click_a_bounce_button(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let closes = closes(&dialog, cx);
        for stop in [Stop::Cancel, Stop::Bounce] {
            enter_stop(&dialog, stop, cx);
            for is_held in [true, false] {
                cx.update(|_, cx| cx.set_global(crate::widgets::Repeats(!is_held)));
                cx.simulate_event(key_event("enter", is_held));
                cx.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").unwrap(),
                });
                assert_eq!(closes.get(), 0, "{stop:?}");
                assert!(!cx.did_prompt_for_new_path(), "{stop:?}");
            }
        }
    }

    #[gpui::test]
    fn return_bounces_wherever_the_keys_are_and_only_once(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let closes = closes(&dialog, cx);
        for stop in Stop::ALL.into_iter().filter(|&stop| stop != Stop::Cancel) {
            enter_stop(&dialog, stop, cx);
            cx.simulate_event(key_event("enter", true));
            assert!(!cx.did_prompt_for_new_path(), "{stop:?}, held");
            cx.simulate_event(key_event("enter", false));
            assert!(cx.did_prompt_for_new_path(), "{stop:?}");
            cx.simulate_new_path_selection(|_| None);
            cx.run_until_parked();
        }
        assert_eq!(closes.get(), 0);
        enter_stop(&dialog, Stop::Cancel, cx);
        cx.simulate_event(key_event("enter", false));
        assert_eq!(closes.get(), 1);
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert!(!cx.did_prompt_for_new_path());
        assert_eq!(closes.get(), 1);
        cx.simulate_event(key_event("escape", true));
        assert_eq!(closes.get(), 1, "a held key that has closed something else");
        cx.simulate_event(key_event("escape", false));
        assert_eq!(closes.get(), 2);
    }

    /// The key that has answered the file panel can still be down. The panel is another program, so
    /// Moss has not seen it go down, and on X11 each repeat looks like a new press.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn the_key_of_the_file_panel_does_nothing_more_on_x11(cx: &mut TestAppContext) {
        use std::time::Duration;
        let (parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let closes = closes(&dialog, cx);
        let taken = parts.folder().join("Song.wav");
        std::fs::write(&taken, "old").unwrap();
        cx.update(|_, cx| crate::app_menu::pretend_x11(cx));
        // Enter chooses a name that is taken, so this window stays. Escape cancels the panel.
        for (key, chosen) in [("enter", Some(taken.with_extension(""))), ("escape", None)] {
            cx.simulate_keystrokes("enter");
            cx.simulate_new_path_selection(|_| chosen);
            cx.run_until_parked();
            for wait in [660, 40, 40] {
                cx.executor().advance_clock(Duration::from_millis(wait));
                cx.simulate_keystrokes(key);
                assert!(!cx.did_prompt_for_new_path(), "{key}");
                assert_eq!(closes.get(), 0, "{key}");
            }
            // Long enough for a new press.
            cx.executor().advance_clock(Duration::from_secs(2));
        }
        cx.simulate_keystrokes("escape");
        assert_eq!(closes.get(), 1);
    }

    /// ⌘Return is not for this window, and an input method needs these keys to end or choose.
    #[gpui::test]
    fn only_plain_keys_outside_of_an_input_method_are_for_the_window(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        let closes = closes(&dialog, cx);
        for key in ["cmd-enter", "alt-enter", "ctrl-enter", "cmd-escape"] {
            cx.simulate_keystrokes(key);
            assert!(!cx.did_prompt_for_new_path(), "{key}");
        }
        enter_stop(&dialog, Stop::Field(Edge::End), cx);
        dialog.update_in(cx, |this, window, cx| {
            this.field(Edge::End).clone().update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, "jiu", None, window, cx)
            });
        });
        cx.simulate_keystrokes("enter escape tab");
        assert!(!cx.did_prompt_for_new_path());
        assert_eq!(closes.get(), 0);
        assert_eq!(focused(&dialog, cx), Some(Stop::Field(Edge::End)));
    }

    /// The tree that VoiceOver reads.
    fn spoken(cx: &mut VisualTestContext) -> serde_json::Value {
        let tree = cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.debug_a11y_tree_json().unwrap()
        });
        serde_json::from_str(&tree).unwrap()
    }

    #[gpui::test]
    fn voiceover_hears_where_the_keys_are(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        cx.simulate_accessibility_activation();
        for (stop, focus, choice) in [
            (Stop::Grip(Edge::Start), "Slider Start", ""),
            (Stop::Grip(Edge::End), "Slider End", ""),
            (
                Stop::Ranges,
                "RadioGroup Range",
                "RadioButton Whole Song True",
            ),
            (Stop::Field(Edge::Start), "TextInput Start", ""),
            (Stop::Field(Edge::End), "TextInput End", ""),
            (Stop::Kind, "RadioGroup File Type", "RadioButton WAV True"),
            (
                Stop::Resolution,
                "RadioGroup Resolution",
                "RadioButton 24-bit True",
            ),
            (
                Stop::Rate,
                "RadioGroup Sample Rate",
                "RadioButton 48 kHz True",
            ),
            (
                Stop::Normalize,
                "RadioGroup Normalize",
                "RadioButton Off True",
            ),
            (Stop::Cancel, "Button Cancel", ""),
            (Stop::Bounce, "Button Bounce…", ""),
        ] {
            enter_stop(&dialog, stop, cx);
            let tree = spoken(cx);
            let said = |which: &str| {
                let node = &tree["nodes"][tree[which].as_str().unwrap_or_default()]["aria"];
                let words = ["role", "label", "toggled"].map(|key| node[key].as_str());
                words.into_iter().flatten().collect::<Vec<_>>().join(" ")
            };
            assert_eq!(said("gpui_focus"), focus);
            assert_eq!(said("active_descendant_focus"), choice, "{stop:?}");
        }
        // Every button says what it is.
        let tree = spoken(cx);
        for node in tree["nodes"].as_object().unwrap().values() {
            let aria = &node["aria"];
            let is_button = aria["role"]
                .as_str()
                .is_some_and(|it| it.ends_with("Button"));
            assert!(!is_button || aria["label"].is_string(), "{node}");
        }
        enter(&dialog, Edge::End, "x", cx);
        let tree = spoken(cx);
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        let alert = nodes.find(|node| node["aria"]["role"] == "Alert").unwrap();
        let said = alert["aria"]["label"].as_str().unwrap();
        assert!(said.starts_with("Enter a bar"), "{said}");
    }

    #[gpui::test]
    fn voiceover_moves_an_edge(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        cx.simulate_accessibility_activation();
        let sliders = |cx: &mut VisualTestContext| {
            let tree = spoken(cx);
            let nodes = tree["nodes"].as_object().unwrap().values();
            let sliders = nodes.filter(|node| node["aria"]["role"] == "Slider");
            let said = |node: &serde_json::Value| {
                let actions = node["aria"]["on_action"].as_array().unwrap();
                for action in ["Increment", "Decrement"] {
                    assert!(actions.iter().any(|it| it == action), "{node}");
                }
                let said = |what| node["aria"][what].as_str().unwrap_or_default().to_owned();
                (said("label"), said("value"))
            };
            let mut sliders: Vec<_> = sliders.map(said).collect();
            sliders.sort();
            sliders
        };
        let pair = |label: &str, value: &str| (label.to_owned(), value.to_owned());
        let shown = sliders(cx);
        assert_eq!(shown, [pair("End", "9 1 1 1"), pair("Start", "1 1 1 1")]);
        dialog.update(cx, |this, cx| {
            this.nudge(Edge::Start, AccessibleAction::Increment, cx);
            this.nudge(Edge::End, AccessibleAction::Decrement, cx);
        });
        cx.run_until_parked();
        let shown = sliders(cx);
        assert_eq!(shown, [pair("End", "8 1 1 1"), pair("Start", "2 1 1 1")]);
    }

    // ---- motion ------------------------------------------------------------

    /// Draws the window as it is so many milliseconds later. Says how often it has asked for that.
    fn later(cx: &mut VisualTestContext, millis: u64) -> usize {
        (cx.executor()).advance_clock(std::time::Duration::from_millis(millis));
        let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        asked
    }

    /// Where they are drawn, in bars from 0.
    fn edges(cx: &mut VisualTestContext) -> [f32; 2] {
        let picture = cx.debug_bounds("bounce-picture").unwrap();
        let song = picture.size.width - px(40.0);
        [("bounce-in", 14.0), ("bounce-out", 4.0)].map(|(id, inside)| {
            let grip = cx.debug_bounds(id).unwrap();
            (grip.left() + px(inside) - picture.left() - px(20.0)) / song * 8.0
        })
    }

    #[gpui::test]
    fn edges_glide_after_a_click_and_stay_under_the_pointer(cx: &mut TestAppContext) {
        let is_near = |a: [f32; 2], b: [f32; 2]| (0..2).all(|i| (a[i] - b[i]).abs() < 0.02);
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        assert!(is_near(edges(cx), [0.0, 8.0]), "at once when it opens");
        click(cx, "bounce-cycle");
        assert_eq!(texts(&dialog, cx), ["5 1 1 1", "7 1 1 1"], "at once");
        later(cx, 60);
        let middle = edges(cx);
        assert!(middle[0] > 0.5 && middle[0] < 3.5, "{middle:?}");
        assert!(middle[1] < 7.9 && middle[1] > 7.05, "{middle:?}");
        // It turns round where it is.
        click(cx, "bounce-song");
        let turned = edges(cx);
        assert!(is_near(turned, middle), "{turned:?} {middle:?}");
        later(cx, 16);
        assert!(edges(cx)[0] > 0.0);

        // A hand takes the edge where it is, and then it goes with the hand.
        click(cx, "bounce-cycle");
        later(cx, 90);
        let from = edges(cx)[0];
        let at = spot(cx, from) - gpui::point(px(6.0), px(0.0));
        press(cx, at);
        let line = at + spot(cx, 2.0) - spot(cx, from);
        move_to(cx, line);
        assert!(is_near(edges(cx), [2.0, 6.0]), "{:?}", edges(cx));
        assert_eq!(place(&dialog, cx), Some([2., 6.]));
        release(cx, line);
        later(cx, 16);
        assert!(is_near(edges(cx), [2.0, 6.0]));
    }

    /// They come from behind the song, and the picture ends with the song at once.
    #[gpui::test]
    fn the_frame_never_leaves_the_picture(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        for is_typed in [false, true] {
            enter(&dialog, Edge::End, if is_typed { "250" } else { "40" }, cx);
            if !is_typed {
                enter(&dialog, Edge::Start, "30", cx);
            }
            later(cx, 1000);
            match is_typed {
                true => enter(&dialog, Edge::End, "5", cx),
                false => click(cx, "bounce-song"),
            }
            let mut ways = vec![edges(cx)];
            for _ in 0..30 {
                later(cx, 16);
                ways.push(edges(cx));
            }
            for [start, end] in &ways {
                assert!((-0.01..8.01).contains(start), "{ways:?}");
                assert!((-0.01..8.01).contains(end), "{ways:?}");
            }
            let last = if is_typed { 4.0 } else { 8.0 };
            assert!((ways[30][1] - last).abs() < 0.02, "{ways:?}");
        }
    }

    #[gpui::test]
    fn the_middle_is_taken_where_it_is_drawn(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        click(cx, "bounce-cycle");
        later(cx, 90);
        let from = edges(cx)[0];
        assert!(from > 2.1 && from < 3.9, "{from}");
        let at = spot(cx, 5.0);
        press(cx, at);
        let to = at + spot(cx, 2.0) - spot(cx, from);
        move_to(cx, to);
        assert_eq!(place(&dialog, cx), Some([2., 4.]));
    }

    /// It has no place of its own there, and so it cannot stay.
    #[gpui::test]
    fn an_edge_that_is_taken_on_its_way_goes_to_a_bar_line(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        click(cx, "bounce-cycle");
        later(cx, 90);
        let from = edges(cx)[0];
        assert!((2.6..3.0).contains(&from), "{from}");
        let grip = cx.debug_bounds("bounce-in").unwrap().center();
        press(cx, grip);
        let to = spot_of(grip, -5.0);
        move_to(cx, to);
        assert_eq!(place(&dialog, cx), Some([3., 6.]));
    }

    #[gpui::test]
    fn reduce_motion_places_the_edges_at_once(cx: &mut TestAppContext) {
        let (_parts, _document, _dialog, cx) = open_song(cx, |_, _, _| ());
        cx.update(|_, cx| cx.set_reduce_motion(true));
        click(cx, "bounce-cycle");
        let [start, end] = edges(cx);
        assert!((start - 4.0).abs() < 0.02 && (end - 6.0).abs() < 0.02);
        assert_eq!(later(cx, 16), 0);
    }

    #[gpui::test]
    fn no_frames_at_rest(cx: &mut TestAppContext) {
        let (_parts, _document, dialog, cx) = open_song(cx, |_, _, _| ());
        // The caret blinks in a field.
        enter_stop(&dialog, Stop::Cancel, cx);
        assert_eq!(later(cx, 16), 0);
        click(cx, "bounce-cycle");
        assert!(later(cx, 16) > 0);
        later(cx, 600);
        assert_eq!(later(cx, 16), 0);
        // Dragging needs none of its own either.
        let grip = spot(cx, 6.0) + gpui::point(px(5.0), px(0.0));
        press(cx, grip);
        move_to(cx, spot_of(grip, -60.0));
        assert_eq!(later(cx, 16), 0);
    }

    fn spot_of(at: gpui::Point<gpui::Pixels>, right: f32) -> gpui::Point<gpui::Pixels> {
        at + gpui::point(px(right), px(0.0))
    }
}

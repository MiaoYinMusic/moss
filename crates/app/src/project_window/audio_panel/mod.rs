//! Project Audio. Selection here is independent of the selection in the song.

mod draw;
#[cfg(any(test, feature = "capture"))]
pub(crate) mod example;
mod wave;
mod window;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy,
    UniformListScrollHandle, Window, prelude::*,
};
use moss_project_model::{AudioFile, Choice, ClipId, FileHash, Project, TrackId};
use moss_project_session::{Changed, Listening, Session};

use super::workspace::Workspace;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::widgets::{MenuKey, MenuKeys};

#[derive(Clone, Copy)]
pub(super) enum Request {
    Import,
    Fetch(Option<FileHash>),
    Play(FileHash, Option<u64>),
    Add(FileHash),
    Reveal(TrackId, Option<ClipId>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Newest,
    Name,
    Length,
}

impl Order {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Newest, "Newest First"),
        (Self::Name, "Name"),
        (Self::Length, "Length"),
    ];
}

struct Row {
    audio: AudioFile,
    who: String,
    search: String,
}

enum Part {
    Region(ClipId),
    Sampler(TrackId),
    Heading(String),
    Take(String, Range<u64>),
}

pub struct AudioPanel {
    document: Entity<Workspace>,
    focus: FocusHandle,
    search: Entity<TextField>,
    order: Order,
    menu: Option<MenuKeys>,
    unused: bool,
    counts: [usize; 2],
    rows: Vec<Row>,
    filtered: Vec<usize>,
    selected: Option<FileHash>,
    regions: Vec<ClipId>,
    expanded: HashSet<FileHash>,
    parts: HashMap<FileHash, Vec<Part>>,
    // One 52-point line holds either a file or two 26-point details.
    lines: Vec<(usize, Option<usize>)>,
    scroll: UniformListScrollHandle,
    visible: Option<Range<usize>>,
    shown: Vec<FileHash>,
    listening: Option<Listening>,
    hint: String,
    hint_at: Option<(moss_project_model::Ticks, Option<TrackId>)>,
    waves: wave::Waves,
}

impl EventEmitter<Request> for AudioPanel {}

impl Focusable for AudioPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AudioPanel {
    pub(super) fn new(
        document: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextField::new("Search", cx));
        cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            TextFieldEvent::Changed => {
                this.filter(cx);
                if this.search.focus_handle(cx).is_focused(window) || this.selected.is_none() {
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                } else {
                    this.reveal(false);
                }
            }
            TextFieldEvent::Confirmed | TextFieldEvent::Cancelled => {
                this.focus.focus(window, cx);
                if matches!(event, TextFieldEvent::Confirmed) && this.selected.is_none() {
                    this.choose(0, cx);
                }
            }
        })
        .detach();
        Self {
            document,
            focus: cx.focus_handle(),
            search,
            order: Order::Newest,
            menu: None,
            unused: false,
            counts: [0; 2],
            rows: Vec::new(),
            filtered: Vec::new(),
            selected: None,
            regions: Vec::new(),
            expanded: HashSet::new(),
            parts: HashMap::new(),
            lines: Vec::new(),
            scroll: UniformListScrollHandle::default(),
            visible: None,
            shown: Vec::new(),
            listening: None,
            hint: String::new(),
            hint_at: None,
            waves: wave::Waves::default(),
        }
    }

    fn search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |field, cx| {
            field.set_value(field.text().to_owned(), true, cx);
            field.focus_handle(cx).focus(window, cx);
        });
    }

    pub(super) fn close(&mut self, session: &mut Session) {
        session.show_files(&[]);
        session.fetch_file(None);
        session.stop_file();
        self.rows.clear();
        self.filtered.clear();
        self.lines.clear();
        self.parts.clear();
        self.expanded.clear();
        self.regions.clear();
        self.selected = None;
        self.shown.clear();
        self.visible = None;
        self.listening = None;
        self.menu = None;
        self.waves.clear();
    }

    /// None means the panel has just opened.
    pub(crate) fn sync(&mut self, changed: Option<&Changed>, cx: &mut Context<Self>) {
        let document = self.document.clone();
        let w = document.read(cx);
        let session = w.session();
        let project_changed = changed.is_none_or(|c| !c.project.is_empty());
        if project_changed {
            self.load_files(session);
        }
        let files_changed = changed.is_some_and(|c| !c.files.is_empty());
        let target = self.selected_region(w);
        let listening = session.listening();
        // The progress of a transfer is news about the jobs.
        let redraw = files_changed
            || self.listening != listening
            || changed.is_some_and(|c| c.sharing || c.jobs);
        self.listening = listening;
        if project_changed || files_changed && self.order == Order::Length {
            self.filter(cx);
        }
        if let Some(file) = target
            && let Some(index) = self.index_of(file)
        {
            self.choose(index, cx);
        }
        if project_changed || files_changed || changed.is_some_and(|c| c.transport || c.sharing) {
            self.hint_at = None;
        }
        if !document.read(cx).session().transport().playing {
            self.update_hint(cx);
        }
        if redraw {
            cx.notify();
        }
        if let Some(range) = self.visible.take() {
            self.show(range, cx);
        }
    }

    fn load_files(&mut self, session: &Session) {
        let editor = session.editor();
        self.rows = editor
            .audio_files()
            .into_iter()
            .map(|audio| {
                let who = editor.name_of(audio.author);
                let search = format!("{} {who}", audio.name).to_lowercase();
                Row { audio, who, search }
            })
            .collect();
        self.parts.clear();
        for row in &self.rows {
            if self.expanded.contains(&row.audio.file) {
                self.parts
                    .insert(row.audio.file, parts(session.project(), &row.audio));
            }
        }
        self.waves.clear();
    }

    fn selected_region(&mut self, w: &Workspace) -> Option<FileHash> {
        if self.regions == w.selection().regions {
            return None;
        }
        self.regions.clone_from(&w.selection().regions);
        w.selection().regions.iter().find_map(|&id| {
            let project = w.project();
            let clip = project.clip(id)?;
            let first = project
                .sections(clip)
                .first()
                .map(|s| s.source)
                .unwrap_or(clip.source);
            project
                .recording(first)
                .map(|r| r.file)
                .or_else(|| project.files_of(clip).into_iter().next())
        })
    }

    pub(super) fn update_hint(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.selected else { return };
        let w = self.document.read(cx);
        let session = w.session();
        let at = (
            session.playhead().max(0.) as moss_project_model::Ticks,
            session.selected_track(),
        );
        if self.hint_at == Some(at) {
            return;
        }
        self.hint_at = Some(at);
        let hint = window::destination(w, file);
        if self.hint != hint {
            self.hint = hint;
            cx.notify();
        }
    }

    fn show(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let mut shown = Vec::new();
        for &(index, _) in &self.lines[range] {
            let file = self.row(index).audio.file;
            if shown.last() != Some(&file) {
                shown.push(file);
            }
        }
        if let Some(file) = self.selected
            && !shown.contains(&file)
        {
            shown.push(file);
        }
        if shown != self.shown {
            self.document
                .update(cx, |w, _| w.session_mut().show_files(&shown));
            self.shown = shown;
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().to_lowercase();
        self.counts = [0; 2];
        self.filtered.clear();
        for (index, row) in self.rows.iter().enumerate() {
            if query
                .split_whitespace()
                .all(|word| row.search.contains(word))
            {
                let unused = row.audio.uses() == 0;
                self.counts[0] += 1;
                self.counts[1] += usize::from(unused);
                if unused || !self.unused {
                    self.filtered.push(index);
                }
            }
        }
        let session = self.document.read(cx).session();
        match self.order {
            Order::Newest => {}
            Order::Name => self
                .filtered
                .sort_by_cached_key(|&i| self.rows[i].audio.name.to_lowercase()),
            Order::Length => self.filtered.sort_by_cached_key(|&i| {
                let audio = &self.rows[i].audio;
                Reverse(session.file_frames(audio.file).unwrap_or(audio.frames))
            }),
        }
        if self.selected.is_some() && self.index().is_none() {
            self.select(None, cx);
        }
        self.layout(cx);
    }

    fn layout(&mut self, cx: &mut Context<Self>) {
        self.lines.clear();
        self.visible = self.filtered.is_empty().then_some(0..0);
        for (index, &i) in self.filtered.iter().enumerate() {
            self.lines.push((index, None));
            if let Some(parts) = self.parts.get(&self.rows[i].audio.file) {
                self.lines
                    .extend((0..parts.len()).step_by(2).map(|j| (index, Some(j))));
            }
        }
        cx.notify();
    }

    fn row(&self, index: usize) -> &Row {
        &self.rows[self.filtered[index]]
    }

    fn index(&self) -> Option<usize> {
        self.index_of(self.selected?)
    }

    fn index_of(&self, file: FileHash) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&i| self.rows[i].audio.file == file)
    }

    #[cfg(test)]
    pub(crate) fn counts_and_selection(&self) -> (usize, usize, Option<usize>) {
        (self.counts[0], self.counts[1], self.index())
    }

    #[cfg(test)]
    pub(crate) fn destination(&self) -> &str {
        &self.hint
    }

    fn select(&mut self, file: Option<FileHash>, cx: &mut Context<Self>) {
        if self.selected != file {
            self.selected = file;
            self.hint_at = None;
            self.update_hint(cx);
            cx.emit(Request::Fetch(file));
            cx.notify();
        }
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.filtered.len() {
            self.select(Some(self.row(index).audio.file), cx);
            self.reveal(false);
        }
    }

    fn reveal(&self, expanded: bool) {
        if let Some(i) = self.index() {
            let first = self.lines.partition_point(|&(index, _)| index < i);
            let last = self.lines.partition_point(|&(index, _)| index <= i) - 1;
            // As much of the uses as fits below the file itself.
            let height = self.scroll.0.borrow().base_handle.bounds().size.height;
            let fits = (f32::from(height) / draw::LINE) as usize;
            let line = match expanded {
                true => last.min(first + fits.saturating_sub(1)),
                false => first,
            };
            self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        }
    }

    fn fold(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(i) = self.index() else { return };
        let audio = &self.row(i).audio;
        let file = audio.file;
        if open {
            if audio.uses() == 0 {
                return;
            }
            let parts = parts(self.document.read(cx).project(), audio);
            self.parts.insert(file, parts);
            self.expanded.insert(file);
        } else {
            self.parts.remove(&file);
            self.expanded.remove(&file);
        }
        self.layout(cx);
        self.reveal(open);
    }

    fn sort_by(&mut self, order: Order, cx: &mut Context<Self>) {
        self.order = order;
        self.menu = None;
        self.filter(cx);
        self.reveal(false);
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.menu {
            match menu.press(event, &[true; Order::ALL.len()]) {
                Some(MenuKey::Choose(i)) => self.sort_by(Order::ALL[i].0, cx),
                Some(MenuKey::Close) => self.menu = None,
                None => {}
            }
            cx.notify();
            return cx.stop_propagation();
        }
        if event.keystroke.modifiers != gpui::Modifiers::default() {
            return;
        }
        let index = self.index();
        match event.keystroke.key.as_str() {
            "up" => self.choose(index.unwrap_or(1).saturating_sub(1), cx),
            "down" => self.choose(index.map_or(0, |i| i + 1), cx),
            "left" => self.fold(false, cx),
            "right" => self.fold(true, cx),
            "enter" => {
                if !event.is_held
                    && let Some(file) = self.selected
                {
                    cx.emit(Request::Add(file));
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn parts(project: &Project, audio: &AudioFile) -> Vec<Part> {
    let mut parts: Vec<_> = audio.regions.iter().copied().map(Part::Region).collect();
    for &id in &audio.zones {
        if let Some((slot, _)) = project.zone(id)
            && let Some(slot) = project.slot(slot)
        {
            parts.push(Part::Sampler(slot.track));
        }
    }
    let mut folders = HashSet::new();
    for &id in &audio.regions {
        let Some(clip) = project.clip(id) else {
            continue;
        };
        let Some(chosen) = clip.chosen else { continue };
        let Some(folder) = project.takes_of(clip) else {
            continue;
        };
        if !folders.insert(folder.id) {
            continue;
        }
        let mut used = vec![];
        let mut others = vec![];
        let active = folder.parts(chosen.choice);
        for take in &folder.takes {
            let Some(r) = project
                .recording(take.source)
                .filter(|r| r.file == audio.file)
            else {
                continue;
            };
            let frame = |tick| (r.frame_of(tick).round() as u64).min(r.frames);
            let part = Part::Take(take.name.clone(), frame(take.start)..frame(take.end));
            if active.iter().any(|p| p.take == take.id) {
                used.push(part);
            } else {
                others.push(part);
            }
        }
        // Another comp can play one of the others.
        let name = folder.name_of(chosen.choice);
        let labels = match chosen.choice {
            Choice::Comp(_) => [format!("In {name}"), format!("Not in {name}")],
            Choice::Take(_) => ["Selected take".into(), "Other takes".into()],
        };
        for (label, takes) in labels.into_iter().zip([used, others]) {
            if !takes.is_empty() {
                parts.push(Part::Heading(label));
                parts.extend(takes);
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_takes_are_listed_by_what_the_song_plays() {
        let (mut editor, _) = example::song().unwrap();
        let files = editor.audio_files();
        let chorus = files
            .iter()
            .find(|a| a.name == "Lead Vocal Chorus")
            .unwrap();
        let region = chorus.regions[0];
        let list = |project: &Project| {
            let labels = parts(project, chorus).into_iter().filter_map(|p| match p {
                Part::Heading(text) | Part::Take(text, _) => Some(text),
                _ => None,
            });
            labels.collect::<Vec<_>>().join(", ")
        };
        assert_eq!(
            list(editor.project()),
            "In Comp A, Take 2, Take 4, Not in Comp A, Take 1, Take 3, Take 5"
        );
        let clip = editor.project().clip(region).unwrap();
        let first = editor.project().takes_of(clip).unwrap().takes[0].id;
        editor.choose_take(region, Choice::Take(first)).unwrap();
        assert_eq!(
            list(editor.project()),
            "Selected take, Take 1, Other takes, Take 2, Take 3, Take 4, Take 5"
        );
    }
}

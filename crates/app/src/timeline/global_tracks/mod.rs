//! The tracks above the others that belong to the whole song. They are painted
//! in [`paint`].

use std::collections::BTreeSet;

use gpui::{
    Bounds, Context, CursorStyle, Modifiers, MouseDownEvent, Pixels, Point, point, px, size,
};
use moss_project_model::{
    Automated, Bpm, Chord, ChordId, MarkerId, PointId, Project, SongSectionId, Ticks,
};
use moss_ui_kit::words::Text;
use serde::{Deserialize, Serialize};

use crate::menus::{OpenMenu, Popup};
use crate::musical_time::Position;
use crate::timeline::Timeline;

mod chords;
pub mod paint;
mod sections_and_markers;
mod tempo;

pub use chords::ChordDrag;
pub use sections_and_markers::{BoxDrag, RenameGlobal, USUAL_NAMES};
pub use tempo::{EditTempo, TempoDrag};

type Pt = Point<Pixels>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalTrack {
    /// The sections of the song.
    Arrangement,
    Marker,
    Tempo,
    Signature,
    Chord,
}

impl GlobalTrack {
    /// From top to bottom.
    pub const ALL: [Self; 5] = [
        Self::Arrangement,
        Self::Marker,
        Self::Tempo,
        Self::Signature,
        Self::Chord,
    ];

    pub fn name(self) -> Text {
        match self {
            Self::Arrangement => n!("Arrangement"),
            Self::Marker => n!("Marker"),
            Self::Signature => n!("Signature"),
            Self::Tempo => n!("Tempo"),
            Self::Chord => n!("Chord"),
        }
    }

    fn height(self) -> f32 {
        match self {
            Self::Arrangement | Self::Marker => 22.0,
            Self::Signature => 40.0,
            Self::Chord => 24.0,
            // Room for a curve.
            Self::Tempo => 66.0,
        }
    }
}

/// Which of them one sees while the global tracks are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visible {
    arrangement: bool,
    marker: bool,
    signature: bool,
    tempo: bool,
    // Stored after the stacks so earlier versions can still read them.
    #[serde(skip, default = "shown")]
    pub(crate) chord: bool,
}

fn shown() -> bool {
    true
}

impl Default for Visible {
    fn default() -> Self {
        Self {
            arrangement: true,
            marker: true,
            signature: true,
            tempo: true,
            chord: true,
        }
    }
}

impl Visible {
    fn of(&mut self, track: GlobalTrack) -> &mut bool {
        match track {
            GlobalTrack::Arrangement => &mut self.arrangement,
            GlobalTrack::Marker => &mut self.marker,
            GlobalTrack::Signature => &mut self.signature,
            GlobalTrack::Tempo => &mut self.tempo,
            GlobalTrack::Chord => &mut self.chord,
        }
    }

    pub fn has(mut self, track: GlobalTrack) -> bool {
        *self.of(track)
    }
}

/// What is selected in them.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Selected {
    #[default]
    Nothing,
    Sections(BTreeSet<SongSectionId>),
    Markers(BTreeSet<MarkerId>),
    /// The time signature that starts here.
    Signature(Ticks),
    Key(Ticks),
    Chords(BTreeSet<ChordId>),
    /// Points of the tempo. `None` is the one at the start of the song.
    Tempo(BTreeSet<Option<PointId>>),
}

/// How the global tracks are looked at and worked with in this window.
#[derive(Default)]
pub struct Globals {
    pub is_shown: bool,
    /// Wait for the first shared content only in a new window.
    waiting_since: Option<u64>,
    pub visible: Visible,
    /// No regions and no points of automation are selected at the same time.
    pub selected: Selected,
    /// The tempo point that the last click made.
    made: Option<PointId>,
    /// Tempo changes, from the time of the first one.
    pub copied: Vec<(Ticks, Bpm, Option<f64>)>,
    pub copied_chords: Vec<(Ticks, Ticks, Chord)>,
}

impl Globals {
    /// From top to bottom, with the distance from the top of the first one.
    fn rows(&self) -> impl Iterator<Item = (GlobalTrack, f32)> + use<> {
        let (is_shown, visible) = (self.is_shown, self.visible);
        let shown = GlobalTrack::ALL.into_iter();
        let shown = shown.filter(move |track| is_shown && visible.has(*track));
        shown.scan(0.0, |top, track| {
            let row = (track, *top);
            *top += track.height();
            Some(row)
        })
    }

    pub fn height(&self) -> f32 {
        let last = self.rows().last();
        last.map_or(0.0, |(track, top)| top + track.height())
    }

    pub fn shows(&self, track: GlobalTrack) -> bool {
        self.is_shown && self.visible.has(track)
    }

    pub fn can_copy(&self) -> bool {
        match &self.selected {
            Selected::Tempo(points) => !points.is_empty(),
            _ => self.has_chords_selected(),
        }
    }

    pub fn has_chords_selected(&self) -> bool {
        matches!(&self.selected, Selected::Chords(ids) if !ids.is_empty())
    }

    pub fn clear_clipboard(&mut self) {
        self.copied.clear();
        self.copied_chords.clear();
    }

    pub fn has_any_selected(&self) -> bool {
        self.selected != Selected::Nothing
    }

    pub fn has_boxes_selected(&self) -> bool {
        match &self.selected {
            Selected::Sections(ids) => !ids.is_empty(),
            Selected::Markers(ids) => !ids.is_empty(),
            Selected::Chords(ids) => !ids.is_empty(),
            _ => false,
        }
    }

    /// Whether there is something that one could delete.
    pub fn has_selection(&self) -> bool {
        match &self.selected {
            Selected::Nothing => false,
            Selected::Sections(ids) => !ids.is_empty(),
            Selected::Markers(ids) => !ids.is_empty(),
            Selected::Chords(ids) => !ids.is_empty(),
            // What is at the start of the song can only be changed.
            Selected::Signature(start) | Selected::Key(start) => *start > 0,
            Selected::Tempo(points) => points.iter().any(Option::is_some),
        }
    }
}

impl Timeline {
    /// The global tracks that one sees, without their headers.
    pub fn global_rows(&self) -> impl Iterator<Item = (GlobalTrack, Bounds<Pixels>)> + use<> {
        let area = self.areas.globals;
        self.globals.rows().map(move |(track, top)| {
            let origin = area.origin + point(px(0.0), px(top));
            let size = size(area.size.width, px(track.height()));
            (track, Bounds::new(origin, size))
        })
    }

    fn global_under(&self, p: Pt) -> Option<(GlobalTrack, Bounds<Pixels>)> {
        self.global_rows().find(|(_, bounds)| bounds.contains(&p))
    }

    /// Only a first window follows the initial download. Local edits must not
    /// open rows over the tracks the user is working on.
    pub fn show_initial_globals(&mut self, first: bool, cx: &Context<Self>) {
        if !first && self.globals.waiting_since.is_none() {
            return;
        }
        let editor = self.document.read(cx).session().editor();
        let seen = editor.seen();
        let project = editor.project();
        let keys = project.keys();
        let has_content = !project.song_sections().is_empty()
            || !project.markers().is_empty()
            || !project.chords().is_empty()
            || keys.iter().len() > 1
            || keys.at(0) != Default::default();
        if has_content {
            if first || self.globals.waiting_since.is_some_and(|n| seen > n) {
                self.globals.is_shown = true;
            }
            self.globals.waiting_since = None;
        } else {
            self.globals.waiting_since = Some(seen);
        }
    }

    pub fn toggle_globals(&mut self, cx: &mut Context<Self>) {
        self.globals.waiting_since = None;
        self.globals.is_shown = !self.globals.is_shown;
        self.globals.selected = Selected::Nothing;
        cx.notify();
    }

    pub fn toggle_global_track(&mut self, track: GlobalTrack, cx: &mut Context<Self>) {
        self.globals.waiting_since = None;
        let is_seen = self.globals.shows(track);
        *self.globals.visible.of(track) = !is_seen;
        self.globals.is_shown = self.globals.visible != NOTHING;
        if !self.globals.is_shown {
            // Showing them again must show something.
            self.globals.visible = Visible::default();
        }
        self.globals.selected = Selected::Nothing;
        cx.notify();
    }

    /// The menu in which one chooses them, next to their headers.
    pub fn configure_globals(&mut self, cx: &mut Context<Self>) {
        let at = self.areas.globals.origin;
        cx.emit(OpenMenu {
            popup: Popup::GlobalTracks,
            at,
        });
    }

    /// Selects something here, and nothing anywhere else.
    pub fn select_global(&mut self, selected: Selected, cx: &mut Context<Self>) {
        self.select(self.document.read(cx).selection().track, vec![], cx);
        self.automation.deselect();
        self.globals.selected = selected;
        self.forget_empty_selection();
        cx.notify();
    }

    pub fn press_global(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        match self.global_under(event.position) {
            Some((track @ (GlobalTrack::Arrangement | GlobalTrack::Marker), _)) => {
                self.press_box(track, event, cx);
            }
            Some((GlobalTrack::Signature, _)) => self.press_signature(event, cx),
            Some((GlobalTrack::Chord, _)) => self.press_chord(event, cx),
            Some((GlobalTrack::Tempo, _)) => self.press_tempo(event, cx),
            None => {}
        }
    }

    /// The button that adds something to a track, at the right end of its header.
    pub fn add_button(&self, track: GlobalTrack, row: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
        let has_one = track != GlobalTrack::Tempo;
        has_one.then(|| {
            let width = px(18.0);
            let origin = point(row.left() - width - px(10.0), row.center().y - px(9.5));
            Bounds::new(origin, size(width, width))
        })
    }

    /// Returns false if `p` is not in the header of a global track.
    pub fn press_global_header(&mut self, p: Pt, cx: &mut Context<Self>) -> bool {
        let globals = self.areas.globals;
        let pressed = self.global_rows().find(|(track, row)| {
            let button = self.add_button(*track, *row);
            button.is_some_and(|button| button.contains(&p))
        });
        if let Some((track, _)) = pressed {
            self.add_to_global(track, cx);
        }
        p.x < globals.left() && (globals.top()..globals.bottom()).contains(&p.y)
    }

    pub fn global_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        match self.global_under(p)?.0 {
            track @ (GlobalTrack::Arrangement | GlobalTrack::Marker) => {
                self.box_cursor(track, p, cx)
            }
            GlobalTrack::Signature => self.signature_cursor(p, cx),
            GlobalTrack::Chord => self.chord_cursor(p, cx),
            GlobalTrack::Tempo => self.tempo_cursor(p, cx),
        }
    }

    /// The menu of what is under the pointer, which becomes selected.
    pub fn global_popup(&mut self, p: Pt, cx: &mut Context<Self>) -> Option<Popup> {
        let is_header = p.x < self.areas.globals.left()
            && (self.areas.globals.top()..self.areas.globals.bottom()).contains(&p.y);
        if is_header {
            return Some(Popup::GlobalTracks);
        }
        match self.global_under(p)?.0 {
            track @ (GlobalTrack::Arrangement | GlobalTrack::Marker) => {
                Some(self.box_popup(track, p, cx))
            }
            GlobalTrack::Signature => Some(self.signature_popup(p, cx)),
            GlobalTrack::Chord => Some(self.chord_popup(p, cx)),
            GlobalTrack::Tempo => Some(self.tempo_popup(p, cx)),
        }
    }

    /// Returns false if nothing is selected in the global tracks.
    pub fn delete_selected_global(&mut self, cx: &mut Context<Self>) -> bool {
        match std::mem::take(&mut self.globals.selected) {
            Selected::Nothing => return false,
            Selected::Sections(ids) => self.delete_sections(&ids, cx),
            Selected::Markers(ids) => self.delete_markers(&ids, cx),
            Selected::Signature(start) => self.delete_signature(start, cx),
            Selected::Key(start) => self.delete_key(start, cx),
            Selected::Chords(ids) => self.delete_chords(ids, cx),
            Selected::Tempo(points) => self.delete_tempo(&points, cx),
        }
        true
    }

    /// What somebody else has deleted in the meantime is not selected anymore.
    pub fn check_selected_global(&mut self, cx: &Context<Self>) {
        let project = self.document.read(cx).project();
        match &mut self.globals.selected {
            Selected::Nothing => {}
            Selected::Sections(ids) => {
                let sections = project.song_sections().iter();
                let there: BTreeSet<_> = sections.map(|section| section.id).collect();
                ids.retain(|id| there.contains(id));
            }
            Selected::Markers(ids) => {
                let there: BTreeSet<_> = project.markers().iter().map(|it| it.id).collect();
                ids.retain(|id| there.contains(id));
            }
            Selected::Chords(ids) => {
                let there: BTreeSet<_> = project
                    .chords()
                    .iter()
                    .filter(|c| ids.contains(&c.id))
                    .map(|c| c.id)
                    .collect();
                *ids = there;
            }
            Selected::Key(start) => {
                if project.keys().starting_at(*start).is_none() {
                    self.globals.selected = Selected::Nothing;
                }
            }
            Selected::Signature(selected) => {
                let mut signatures = project.bars().signatures();
                if !signatures.any(|(start, _)| start == *selected) {
                    self.globals.selected = Selected::Nothing;
                }
            }
            Selected::Tempo(points) => {
                let there: BTreeSet<_> = project.tempo_points().map(|point| point.id).collect();
                points.retain(|id| there.contains(id));
            }
        }
        self.forget_empty_selection();
    }

    fn forget_empty_selection(&mut self) {
        let is_empty = match &self.globals.selected {
            Selected::Sections(ids) => ids.is_empty(),
            Selected::Markers(ids) => ids.is_empty(),
            Selected::Chords(ids) => ids.is_empty(),
            Selected::Tempo(points) => points.is_empty(),
            Selected::Nothing | Selected::Signature(_) | Selected::Key(_) => false,
        };
        if is_empty {
            self.globals.selected = Selected::Nothing;
        }
    }

    /// One must be able to see what lies behind the last region.
    pub fn end_of_globals(&self, project: &Project) -> Ticks {
        let sections = project.song_sections().last();
        let signature = project.bars().signatures().last();
        let ends = [
            sections.map(|it| it.start + it.length),
            project.markers().last().map(|it| it.tick),
            project.points(Automated::Tempo).last().map(|it| it.tick),
            signature.map(|(start, _)| start),
            project.keys().iter().last().map(|(start, _)| start),
            project.chords().last().map(|c| c.end()),
        ];
        ends.into_iter().flatten().max().unwrap_or(0)
    }

    fn position_text(&self, tick: Ticks, cx: &Context<Self>) -> String {
        let bars = self.document.read(cx).project().bars();
        Position::of(tick, bars, self.grid.division_length()).to_string()
    }

    /// The point of the grid that a click at `p` means.
    fn place_under(&self, p: Pt, cx: &Context<Self>) -> Ticks {
        self.snapped_tick_under(p, Modifiers::default(), cx)
    }
}

const NOTHING: Visible = Visible {
    arrangement: false,
    marker: false,
    signature: false,
    tempo: false,
    chord: false,
};

//! The tracks above the others that belong to the whole song. They are painted
//! in [`paint`].

use std::collections::BTreeSet;

use gpui::{
    Bounds, Context, CursorStyle, Modifiers, MouseDownEvent, Pixels, Point, point, px, size,
};
use moss_model::{Bpm, PointId, Ticks};
use serde::{Deserialize, Serialize};

use crate::menus::{OpenMenu, Popup};
use crate::musical_time::Position;
use crate::timeline::Timeline;

pub mod paint;
mod tempo;

pub use tempo::{EditTempo, TempoDrag};

type Pt = Point<Pixels>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalTrack {
    Signature,
    Tempo,
}

impl GlobalTrack {
    /// From top to bottom.
    pub const ALL: [Self; 2] = [Self::Signature, Self::Tempo];

    pub fn name(self) -> &'static str {
        match self {
            Self::Signature => "Signature",
            Self::Tempo => "Tempo",
        }
    }

    fn height(self) -> f32 {
        match self {
            Self::Signature => 22.0,
            // Room for a curve.
            Self::Tempo => 66.0,
        }
    }
}

/// Which of them one sees while the global tracks are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visible {
    signature: bool,
    tempo: bool,
}

impl Default for Visible {
    fn default() -> Self {
        Self {
            signature: true,
            tempo: true,
        }
    }
}

impl Visible {
    fn of(&mut self, track: GlobalTrack) -> &mut bool {
        match track {
            GlobalTrack::Signature => &mut self.signature,
            GlobalTrack::Tempo => &mut self.tempo,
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
    /// The time signature that starts here.
    Signature(Ticks),
    /// Points of the tempo. `None` is the one at the start of the song.
    Tempo(BTreeSet<Option<PointId>>),
}

/// How the global tracks are looked at and worked with in this window.
#[derive(Default)]
pub struct Globals {
    pub is_shown: bool,
    pub visible: Visible,
    /// No regions and no points of automation are selected at the same time.
    pub selected: Selected,
    /// The tempo point that the last click made.
    made: Option<PointId>,
    /// Tempo changes, from the time of the first one.
    pub copied: Vec<(Ticks, Bpm, Option<f64>)>,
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

    pub fn has_tempo_selected(&self) -> bool {
        matches!(&self.selected, Selected::Tempo(points) if !points.is_empty())
    }

    /// Whether there is something that one could delete.
    pub fn has_selection(&self) -> bool {
        match &self.selected {
            Selected::Nothing => false,
            // What is at the start of the song can only be changed.
            Selected::Signature(start) => *start > 0,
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

    pub fn toggle_globals(&mut self, cx: &mut Context<Self>) {
        self.globals.is_shown = !self.globals.is_shown;
        self.globals.selected = Selected::Nothing;
        cx.notify();
    }

    pub fn toggle_global_track(&mut self, track: GlobalTrack, cx: &mut Context<Self>) {
        let is_seen = self.globals.is_shown && self.globals.visible.has(track);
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
        cx.notify();
    }

    pub fn press_global(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        match self.global_under(event.position) {
            Some((GlobalTrack::Signature, _)) => self.press_signature(event, cx),
            Some((GlobalTrack::Tempo, _)) => self.press_tempo(event, cx),
            None => {}
        }
    }

    pub fn global_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        match self.global_under(p)?.0 {
            GlobalTrack::Signature => self.signature_cursor(p, cx),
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
            GlobalTrack::Signature => None,
            GlobalTrack::Tempo => Some(self.tempo_popup(p, cx)),
        }
    }

    /// Returns false if nothing is selected in the global tracks.
    pub fn delete_selected_global(&mut self, cx: &mut Context<Self>) -> bool {
        match std::mem::take(&mut self.globals.selected) {
            Selected::Nothing => return false,
            Selected::Signature(start) => self.delete_signature(start, cx),
            Selected::Tempo(points) => self.delete_tempo(&points, cx),
        }
        true
    }

    /// What somebody else has deleted in the meantime is not selected anymore.
    pub fn check_selected_global(&mut self, cx: &Context<Self>) {
        let project = self.document.read(cx).project();
        match &mut self.globals.selected {
            Selected::Nothing => {}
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
    signature: false,
    tempo: false,
};

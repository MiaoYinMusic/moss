//! Input in the ruler: cycle, Autopunch and the playhead. Also the time signatures
//! among the global tracks.

use crate::menus::{OpenMenu, Popup};
use crate::project_window::control_bar_input::Subject;
use gpui::{Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Point};
use moss_project_model::{
    KeySignature, MAX_TIME, Project, TICKS_PER_SHOWN_TICK, Ticks, TimeSignature,
};

use crate::project_window::workspace::Command;
use crate::timeline::global_tracks::{GlobalTrack, Selected};
use crate::timeline::grid::{Grid, Snap};
use crate::timeline::{Gesture, Timeline, Tool, passed_threshold};

/// How close to an end of a range one can grab it.
const EDGE_WIDTH: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strip {
    Cycle,
    Punch,
}

/// A range stays in place while switched off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locators {
    pub start: Ticks,
    pub end: Ticks,
    pub is_on: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RangeDrag {
    pub strip: Strip,
    part: RangePart,
    pressed: Point<Pixels>,
    pub moving: bool,
    /// The range as it would be after a release. If it is empty, the old one
    /// stays.
    pub shown: Locators,
}

#[derive(Clone, Copy, Debug)]
enum RangePart {
    /// A new range, which starts or ends here.
    New { fixed: Ticks },
    /// One end, grabbed this far from it. The other one stays. With Shift the end comes to the
    /// pointer.
    End { fixed: Ticks, grab: Option<f64> },
    /// All of it, grabbed this far from its start.
    Middle { grab: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signature {
    Time(TimeSignature),
    Key(KeySignature),
}

impl Signature {
    pub fn text(self) -> String {
        match self {
            Self::Time(time) => time.to_string(),
            Self::Key(key) => key.to_string().replace('#', "♯").replace('b', "♭"),
        }
    }

    pub fn width(self) -> f32 {
        match self {
            Self::Time(time) => marker_width(time),
            Self::Key(key) => {
                26.0 + 8.0 * f32::from(key.tonic().accidental != 0)
                    + 10.0 * f32::from(key.is_minor())
            }
        }
    }

    pub fn selected(self, start: Ticks) -> Selected {
        match self {
            Self::Time(_) => Selected::Signature(start),
            Self::Key(_) => Selected::Key(start),
        }
    }
}

/// A signature being moved to another bar line.
#[derive(Clone, Copy, Debug)]
pub struct SignatureDrag {
    /// Where it was.
    pub start: Ticks,
    signature: Signature,
    pressed: Point<Pixels>,
    moving: bool,
    grab: f64,
    pub shown: Ticks,
}

impl SignatureDrag {
    pub fn is_in(&self, project: &Project) -> bool {
        match self.signature {
            Signature::Time(time) => project.bars().signature_at(self.start) == Some(time),
            Signature::Key(key) => project.keys().starting_at(self.start) == Some(key),
        }
    }
}

impl RangeDrag {
    pub fn cursor(&self) -> CursorStyle {
        match self.part {
            RangePart::Middle { .. } => CursorStyle::ClosedHand,
            _ => CursorStyle::ResizeLeftRight,
        }
    }
}

/// How wide the box of a signature is drawn.
pub fn marker_width(signature: TimeSignature) -> f32 {
    12.0 + 7.0 * signature.to_string().len() as f32
}

fn signature_span(x: f32, width: f32, previous_end: f32, next: f32) -> std::ops::Range<f32> {
    // Use free space just before a short bar, keeping the change inside
    // its own box. Never extend over the next change.
    let left = (next - width - 1.).max(previous_end + 1.).max(0.).min(x);
    left..(left + width).min(next)
}

#[test]
fn a_single_short_bar_leaves_room_for_both_signatures() {
    let width = marker_width(TimeSignature::new(3, 4).unwrap());
    let short = signature_span(800., width, 33., 811.);
    assert_eq!(short.end - short.start, width);
    assert!(short.contains(&800.) && short.end <= 811.);
    let crowded = signature_span(800., width, 798., 811.);
    assert!(crowded.start >= 798. && crowded.end <= 811.);
    assert_eq!(signature_span(0., width, f32::NEG_INFINITY, 11.), 0.0..11.);
}

impl Timeline {
    // ---- cycle -----------------------------------------------------------

    pub fn set_cycle(&mut self, cycle: Locators, cx: &mut Context<Self>) {
        if cycle.start >= cycle.end {
            return;
        }
        self.cycle = cycle;
        let range = Some((cycle.start, cycle.end));
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.set_cycle(range, cycle.is_on))
        });
        cx.notify();
    }

    pub fn toggle_cycle(&mut self, cx: &mut Context<Self>) {
        let is_on = !self.cycle.is_on;
        self.set_cycle(
            Locators {
                is_on,
                ..self.cycle
            },
            cx,
        );
    }

    /// Cycles over what is selected, or over the nearest whole bars.
    pub fn set_locators(&mut self, rounded: bool, cx: &mut Context<Self>) {
        let bars = self.document.read(cx).project().bars();
        let range = self.selected_boxes_range(cx);
        let Some((mut start, mut end)) = range.or_else(|| self.selection_range(cx)) else {
            return;
        };

        if rounded {
            [start, end] = [start, end].map(|tick| nearest_bar_line(tick as f64, bars));
            if start == end {
                end = bars.at(start).end;
            }
        }
        let is_on = true;
        self.set_cycle(Locators { start, end, is_on }, cx);
    }

    // ---- Autopunch -------------------------------------------------------

    fn set_punch(&self, range: (Ticks, Ticks), on: bool, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.change(cx, |s| s.set_punch(Some(range), on));
        });
    }

    pub fn toggle_autopunch(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let transport = w.session().transport();
        let range = transport.punch.unwrap_or_else(|| {
            let bars = w.project().bars();
            let here = bars.at(w.playhead() as Ticks);
            let next = bars.get(here.index + 1);
            (next.start, next.end)
        });
        self.set_punch(range, !transport.punch_is_on, cx);
    }

    pub fn set_punch_locator(&mut self, punch_in: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let tick = TICKS_PER_SHOWN_TICK;
        let at = (w.playhead() / tick as f64).round() as Ticks * tick;
        let range = w.session().transport().punch;
        let length = range.map_or_else(
            || w.project().bars().at(at).signature.bar_length(),
            |(start, end)| end - start,
        );
        let range = match (punch_in, range) {
            (true, Some((_, end))) if at < end => (at, end),
            (false, Some((start, _))) if at > start => (start, at),
            (false, _) if at > 0 => ((at - length).max(0), at),
            _ => {
                let start = at.min(MAX_TIME - length);
                (start, start + length)
            }
        };
        self.set_punch(range, true, cx);
    }

    // ---- dragging either range -------------------------------------------

    pub fn locators(&self, strip: Strip) -> Locators {
        match strip {
            Strip::Cycle => self.cycle,
            Strip::Punch => self.punch,
        }
    }

    fn part_under(&self, strip: Strip, position: Point<Pixels>) -> Option<RangePart> {
        let Locators { start, end, .. } = self.locators(strip);
        let x = f32::from(self.lane_position(position).x);
        let [left, right] = [start, end].map(|tick| self.viewport.x_of(tick as f64));
        // A short range keeps a middle.
        let edge = EDGE_WIDTH.min((right - left) / 3.0);
        let from = |end: Ticks| self.tick_under(position) - end as f64;
        if x < left || x >= right {
            None
        } else if x < left + edge {
            let grab = Some(from(start));
            Some(RangePart::End { fixed: end, grab })
        } else if x >= right - edge {
            let grab = Some(from(end));
            Some(RangePart::End { fixed: start, grab })
        } else {
            Some(RangePart::Middle { grab: from(start) })
        }
    }

    pub fn range_cursor(&self, strip: Strip, position: Point<Pixels>) -> Option<CursorStyle> {
        self.part_under(strip, position).map(|part| match part {
            RangePart::Middle { .. } => CursorStyle::OpenHand,
            _ => CursorStyle::ResizeLeftRight,
        })
    }

    pub fn press_range(&mut self, strip: Strip, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let tick = self.snapped_tick_under(event.position, event.modifiers, cx);
        let Locators { start, end, .. } = self.locators(strip);
        let extends = event.modifiers.shift;
        let part = if extends {
            let is_nearer_to_start = (tick - start).abs() < (tick - end).abs();
            RangePart::End {
                fixed: if is_nearer_to_start { end } else { start },
                grab: None,
            }
        } else {
            self.part_under(strip, event.position)
                .unwrap_or(RangePart::New { fixed: tick })
        };
        let mut drag = RangeDrag {
            strip,
            part,
            pressed: event.position,
            moving: extends,
            shown: match part {
                RangePart::New { fixed } if strip == Strip::Cycle => Locators {
                    start: fixed,
                    end: fixed,
                    is_on: true,
                },
                _ => self.locators(strip),
            },
        };
        if extends {
            drag.resize(tick);
        }
        self.preview_range(drag, cx);
    }

    pub fn move_range(
        &mut self,
        mut drag: RangeDrag,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let now = self.locators(drag.strip);
        let grab = match drag.part {
            RangePart::New { .. } => None,
            RangePart::End { grab, .. } => grab,
            RangePart::Middle { grab } => Some(grab),
        };
        let is_aside = if grab.is_some() {
            let way = f32::from(event.position.x - drag.pressed.x);
            self.grid.goes_aside(way, event.modifiers, &mut drag.moving)
        } else {
            drag.moving |= passed_threshold(drag.pressed, event.position);
            drag.moving
        };
        if !drag.moving {
            return;
        }
        let tick = self.tick_under(event.position) - grab.unwrap_or(0.0);
        let tick = self.snapped(tick, event.modifiers, cx);
        if !is_aside {
            // It has come back.
            drag.shown = now;
        } else if let RangePart::Middle { .. } = drag.part {
            drag.shown.start = tick;
            drag.shown.end = tick + (now.end - now.start);
        } else {
            drag.resize(tick);
        }
        self.preview_range(drag, cx);
    }

    fn preview_range(&mut self, drag: RangeDrag, cx: &mut Context<Self>) {
        if drag.moving
            && drag.strip == Strip::Punch
            && self.document.read(cx).session().transport().recording
        {
            // Let the session explain once, then ignore the rest of the drag.
            self.gesture = None;
            self.set_punch((drag.shown.start, drag.shown.end), true, cx);
        } else {
            self.gesture = Some(Gesture::Range(drag));
        }
        cx.notify();
    }

    pub fn release_range(&mut self, drag: RangeDrag, cx: &mut Context<Self>) {
        if !drag.moving {
            if drag.strip == Strip::Cycle && !matches!(drag.part, RangePart::New { .. }) {
                self.toggle_cycle(cx);
            }
        } else if drag.shown.start < drag.shown.end {
            match drag.strip {
                Strip::Cycle => self.set_cycle(drag.shown, cx),
                Strip::Punch => self.set_punch((drag.shown.start, drag.shown.end), true, cx),
            }
        }
    }

    // ---- signatures -------------------------------------------------

    /// Drawing and hit testing must agree even at song-wide zoom.
    pub fn signature_boxes(
        &self,
        keys: bool,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = (Ticks, Signature, std::ops::Range<f32>)> {
        let project = self.document.read(cx).project();
        let times = project
            .bars()
            .signatures()
            .map(|(t, s)| (t, Signature::Time(s)));
        let changes = project.keys().iter().map(|(t, k)| (t, Signature::Key(k)));
        let drag = match self.gesture {
            Some(Gesture::Signature(d))
                if d.moving && matches!(d.signature, Signature::Key(_)) == keys =>
            {
                Some(d)
            }
            _ => None,
        };
        let mut markers = times
            .take_while(move |_| !keys)
            .chain(changes.take_while(move |_| keys))
            .map(move |(start, signature)| {
                let tick = match drag {
                    Some(drag) if drag.start == start => drag.shown,
                    _ => start,
                };
                (start, signature, self.viewport.x_of(tick as f64))
            })
            .peekable();
        let mut right = f32::NEG_INFINITY;
        std::iter::from_fn(move || {
            let (start, signature, x) = markers.next()?;
            let next = markers.peek().map_or(f32::INFINITY, |m| m.2);
            // A dragged marker may cross neighbours in either direction.
            let width = signature.width();
            let span = if drag.is_some() {
                x..x + width
            } else {
                signature_span(x, width, right, next)
            };
            right = span.end;
            Some((start, signature, span))
        })
    }

    fn key_lane(&self, p: Point<Pixels>) -> bool {
        self.global_rows()
            .any(|(r, b)| r == GlobalTrack::Signature && p.y >= b.center().y)
    }

    fn signature_under(
        &self,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<(Ticks, Signature)> {
        let x = f32::from(position.x - self.areas.globals.left());
        self.signature_boxes(self.key_lane(position), cx)
            .filter(|(_, _, span)| span.contains(&x))
            .map(|(start, signature, _)| (start, signature))
            .last()
    }

    pub fn signature_cursor(
        &self,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<CursorStyle> {
        self.signature_under(position, cx)
            .map(|_| CursorStyle::PointingHand)
    }

    pub fn press_signature(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let found = self.select_signature(event.position, cx);
        let tick = self.tick_under(event.position);
        if event.click_count == 2 || self.tool == Tool::Pencil {
            let bars = self.document.read(cx).project().bars();
            let start = found.map_or_else(|| bars.at(tick as Ticks).start, |(t, _)| t);
            if self.key_lane(event.position) {
                cx.emit(Subject::Key { start });
            } else {
                cx.emit(Subject::Signature { start });
            }
        } else if let Some((start, signature)) = found
            && start > 0
        {
            self.gesture = Some(Gesture::Signature(SignatureDrag {
                start,
                signature,
                pressed: event.position,
                moving: false,
                grab: tick - start as f64,
                shown: start,
            }));
        }
    }

    fn select_signature(
        &mut self,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<(Ticks, Signature)> {
        let found = self.signature_under(at, cx);
        self.select_global(found.map_or(Selected::Nothing, |(t, s)| s.selected(t)), cx);
        found
    }

    pub fn signature_popup(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> Popup {
        let found = self.select_signature(p, cx);
        let bars = self.document.read(cx).project().bars();
        let start = found.map_or_else(|| bars.at(self.tick_under(p) as Ticks).start, |(t, _)| t);
        Popup::Signatures(Some(start))
    }

    pub fn add_signature(&self, cx: &mut Context<Self>) {
        if let Some((track, row)) = self
            .global_rows()
            .find(|(r, _)| *r == GlobalTrack::Signature)
            && let Some(button) = self.add_button(track, row)
        {
            cx.emit(OpenMenu {
                popup: Popup::Signatures(None),
                at: button.bottom_left(),
            });
        }
    }

    pub fn move_signature(
        &self,
        mut drag: SignatureDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> SignatureDrag {
        drag.moving |= passed_threshold(drag.pressed, event.position);
        if drag.moving {
            // Bar lines as they are without it.
            let mut bars = self.document.read(cx).project().bars().clone();
            if matches!(drag.signature, Signature::Time(_)) {
                bars.set(drag.start, None);
            }
            let tick = self.tick_under(event.position) - drag.grab;
            // The first bar has a signature already, which can only be edited.
            drag.shown = nearest_bar_line(tick, &bars).max(bars.get(1).start);
        }
        drag
    }

    pub fn release_signature(&mut self, drag: SignatureDrag, cx: &mut Context<Self>) {
        if drag.shown == drag.start {
            return;
        }
        self.select_global(drag.signature.selected(drag.shown), cx);
        let (from, to) = (drag.start, drag.shown);
        match drag.signature {
            Signature::Time(_) => self.perform(Command::MoveSignature { from, to }, cx),
            Signature::Key(_) => {
                self.document
                    .update(cx, |w, cx| w.edit(cx, |e| e.move_key(from, to)));
            }
        }
    }

    pub fn delete_key(&mut self, start: Ticks, cx: &mut Context<Self>) {
        if start > 0 {
            self.document
                .update(cx, |w, cx| w.edit(cx, |e| e.set_key(start, None, false)));
        }
    }

    pub fn delete_signature(&mut self, start: Ticks, cx: &mut Context<Self>) {
        // The one at the start can only be replaced.
        if start > 0 {
            let signature = None;
            self.perform(Command::SetSignature { start, signature }, cx);
        }
    }
}

impl RangeDrag {
    /// Moves the end that is not fixed to `tick`.
    fn resize(&mut self, tick: Ticks) {
        if let RangePart::New { fixed } | RangePart::End { fixed, .. } = self.part {
            self.shown.start = tick.min(fixed);
            self.shown.end = tick.max(fixed);
        }
    }
}

pub(crate) fn nearest_bar_line(tick: f64, bars: &moss_project_model::Bars) -> Ticks {
    let grid = Grid {
        snap: Snap::Bar,
        ..Grid::default()
    };
    grid.snap(tick, bars, 1.0, gpui::Modifiers::default())
}

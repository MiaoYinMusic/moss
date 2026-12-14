//! Input in the ruler: the cycle range and the playhead. Also the time signatures
//! among the global tracks.

use gpui::{Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Point};
use moss_model::{Ticks, TimeSignature};

use crate::globals::Selected;
use crate::grid::{Grid, Snap};
use crate::timeline::{EditSignature, Gesture, Timeline, passed_threshold};
use crate::workspace::Command;

/// How close to an end of the cycle range one can grab it.
const EDGE_WIDTH: f32 = 6.0;

/// The range that repeats. It is kept while the cycle is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cycle {
    pub start: Ticks,
    pub end: Ticks,
    pub is_on: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CycleDrag {
    part: CyclePart,
    pressed: Point<Pixels>,
    moving: bool,
    /// The range as it would be after a release. If it is empty, the old one
    /// stays.
    pub shown: Cycle,
}

#[derive(Clone, Copy, Debug)]
enum CyclePart {
    /// A new range, which starts or ends here.
    New { fixed: Ticks },
    /// One end. The other one stays.
    End { fixed: Ticks },
    /// All of it, grabbed this far from its start.
    Middle { grab: f64 },
}

/// A time signature being moved to another bar line.
#[derive(Clone, Copy, Debug)]
pub struct SignatureDrag {
    /// Where it was.
    pub start: Ticks,
    pressed: Point<Pixels>,
    moving: bool,
    grab: f64,
    pub shown: Ticks,
}

impl CycleDrag {
    pub fn cursor(&self) -> CursorStyle {
        match self.part {
            CyclePart::Middle { .. } => CursorStyle::ClosedHand,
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

    pub fn set_cycle(&mut self, cycle: Cycle, cx: &mut Context<Self>) {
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
            Cycle {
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
        self.set_cycle(Cycle { start, end, is_on }, cx);
    }

    fn cycle_part_under(&self, position: Point<Pixels>) -> Option<CyclePart> {
        let Cycle { start, end, .. } = self.cycle;
        let x = f32::from(position.x - self.areas.cycle.left());
        let [left, right] = [start, end].map(|tick| self.viewport.x_of(tick as f64));
        // A short range keeps a middle.
        let edge = EDGE_WIDTH.min((right - left) / 3.0);
        if x < left || x >= right {
            None
        } else if x < left + edge {
            Some(CyclePart::End { fixed: end })
        } else if x >= right - edge {
            Some(CyclePart::End { fixed: start })
        } else {
            let grab = self.tick_under(position) - start as f64;
            Some(CyclePart::Middle { grab })
        }
    }

    pub fn cycle_cursor(&self, position: Point<Pixels>) -> Option<CursorStyle> {
        self.cycle_part_under(position).map(|part| match part {
            CyclePart::Middle { .. } => CursorStyle::OpenHand,
            _ => CursorStyle::ResizeLeftRight,
        })
    }

    pub fn press_cycle(&mut self, event: &MouseDownEvent, cx: &Context<Self>) {
        let tick = self.snapped_tick_under(event.position, event.modifiers, cx);
        let Cycle { start, end, .. } = self.cycle;
        let extends = event.modifiers.shift;
        let part = if extends {
            let is_nearer_to_start = (tick - start).abs() < (tick - end).abs();
            CyclePart::End {
                fixed: if is_nearer_to_start { end } else { start },
            }
        } else {
            self.cycle_part_under(event.position)
                .unwrap_or(CyclePart::New { fixed: tick })
        };
        let mut drag = CycleDrag {
            part,
            pressed: event.position,
            moving: extends,
            shown: match part {
                CyclePart::New { fixed } => Cycle {
                    start: fixed,
                    end: fixed,
                    is_on: true,
                },
                _ => self.cycle,
            },
        };
        if extends {
            drag.resize(tick);
        }
        self.gesture = Some(Gesture::Cycle(drag));
    }

    pub fn move_cycle(
        &self,
        mut drag: CycleDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> CycleDrag {
        drag.moving |= passed_threshold(drag.pressed, event.position);
        if !drag.moving {
            return drag;
        }
        if let CyclePart::Middle { grab } = drag.part {
            let length = self.cycle.end - self.cycle.start;
            let tick = self.tick_under(event.position) - grab;
            drag.shown.start = self.snapped(tick, event.modifiers, cx);
            drag.shown.end = drag.shown.start + length;
        } else {
            drag.resize(self.snapped_tick_under(event.position, event.modifiers, cx));
        }
        drag
    }

    pub fn release_cycle(&mut self, drag: CycleDrag, cx: &mut Context<Self>) {
        match drag.part {
            CyclePart::New { .. } if !drag.moving => {}
            _ if !drag.moving => self.toggle_cycle(cx),
            _ if drag.shown.start < drag.shown.end => self.set_cycle(drag.shown, cx),
            _ => {}
        }
    }

    // ---- time signatures -------------------------------------------------

    /// Drawing and hit testing must agree even at song-wide zoom.
    pub fn signature_boxes(
        &self,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = (Ticks, TimeSignature, std::ops::Range<f32>)> {
        let bars = self.document.read(cx).project().bars();
        let mut markers = bars
            .signatures()
            .map(|(start, signature)| {
                let tick = match self.gesture {
                    Some(Gesture::Signature(drag)) if drag.start == start => drag.shown,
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
            let width = marker_width(signature);
            let span = if matches!(self.gesture, Some(Gesture::Signature(d)) if d.moving) {
                x..x + width
            } else {
                signature_span(x, width, right, next)
            };
            right = span.end;
            Some((start, signature, span))
        })
    }

    /// The start of the signature whose box is under the pointer.
    fn signature_under(&self, position: Point<Pixels>, cx: &Context<Self>) -> Option<Ticks> {
        let x = f32::from(position.x - self.areas.globals.left());
        self.signature_boxes(cx)
            .filter(|(_, _, span)| span.contains(&x))
            .map(|(start, _, _)| start)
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
        let found = self.signature_under(event.position, cx);
        self.select_global(found.map_or(Selected::Nothing, Selected::Signature), cx);
        let tick = self.tick_under(event.position);
        if event.click_count == 2 {
            let bars = self.document.read(cx).project().bars();
            let start = found.unwrap_or_else(|| bars.at(tick as Ticks).start);
            cx.emit(EditSignature(start));
        } else if let Some(start) = found
            && start > 0
        {
            self.gesture = Some(Gesture::Signature(SignatureDrag {
                start,
                pressed: event.position,
                moving: false,
                grab: tick - start as f64,
                shown: start,
            }));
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
            bars.set(drag.start, None);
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
        self.globals.selected = Selected::Signature(drag.shown);
        let (from, to) = (drag.start, drag.shown);
        self.perform(Command::MoveSignature { from, to }, cx);
    }

    pub fn delete_signature(&mut self, start: Ticks, cx: &mut Context<Self>) {
        // The one at the start can only be replaced.
        if start > 0 {
            let signature = None;
            self.perform(Command::SetSignature { start, signature }, cx);
        }
    }
}

impl CycleDrag {
    /// Moves the end that is not fixed to `tick`.
    fn resize(&mut self, tick: Ticks) {
        if let CyclePart::New { fixed } | CyclePart::End { fixed } = self.part {
            self.shown.start = tick.min(fixed);
            self.shown.end = tick.max(fixed);
        }
    }
}

fn nearest_bar_line(tick: f64, bars: &moss_model::Bars) -> Ticks {
    let grid = Grid {
        snap: Snap::Bar,
        ..Grid::default()
    };
    grid.snap(tick, bars, 1.0, gpui::Modifiers::default())
}

//! Taking hold of the range in the picture, and the whole window without a mouse.

use gpui::{
    AccessibleAction, App, Context, CursorStyle, DismissEvent, FocusHandle, KeyDownEvent, Pixels,
    Point, Window,
};
use moss_project_model::Ticks;
use moss_project_session::{FileKind, FileRate, Format, NamedRange, Normalize, WRITES_M4A};

use super::BounceDialog;
use crate::project_window::bounce_range::{Edge, NAMES, Range};
use crate::project_window::cards;
use crate::timeline::passed_threshold;
use crate::timeline::ruler::nearest_bar_line;
use crate::widgets;

/// What can have the keys. A group of buttons is one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Grip(Edge),
    Ranges,
    Field(Edge),
    Kind,
    Resolution,
    Rate,
    Normalize,
    Cancel,
    Bounce,
}

impl Stop {
    /// In the order of Tab.
    pub const ALL: [Self; 11] = [
        Self::Grip(Edge::Start),
        Self::Grip(Edge::End),
        Self::Ranges,
        Self::Field(Edge::Start),
        Self::Field(Edge::End),
        Self::Kind,
        Self::Resolution,
        Self::Rate,
        Self::Normalize,
        Self::Cancel,
        Self::Bounce,
    ];
}

/// One button of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Range(NamedRange),
    Wav,
    M4a,
    Resolution(Format),
    Rate(FileRate),
    Normalize(Normalize),
}

#[derive(Clone, Copy)]
pub enum Part {
    Edge(Edge),
    Whole,
}

pub struct Drag {
    part: Part,
    pressed: Point<Pixels>,
    /// Where the edges were at the press.
    from: (Ticks, Ticks),
    /// Nothing was on its way then, and so `from` is a place where it can stay.
    was_at_rest: bool,
    /// Of the picture, which must not change under the pointer.
    pub width: Ticks,
    /// How much of the song one point is.
    ticks_per_px: f64,
    /// A press alone changes nothing.
    is_moving: bool,
}

impl Drag {
    pub fn is_moving(&self) -> bool {
        self.is_moving
    }

    pub fn holds(&self, edge: Edge) -> bool {
        matches!(self.part, Part::Edge(held) if held == edge)
    }

    /// Of the pointer, also where it has left what it holds.
    pub fn cursor(&self) -> CursorStyle {
        match self.part {
            Part::Edge(_) => CursorStyle::ResizeLeftRight,
            Part::Whole => CursorStyle::ClosedHand,
        }
    }
}

impl BounceDialog {
    // ---- choices -----------------------------------------------------------

    /// The buttons of a group. Nothing else has any.
    pub fn choices(&self, group: Stop) -> Vec<Choice> {
        match group {
            Stop::Ranges => NAMES.map(Choice::Range).into(),
            Stop::Kind if WRITES_M4A => vec![Choice::Wav, Choice::M4a],
            Stop::Kind => vec![Choice::Wav],
            Stop::Resolution => [Format::Pcm16, Format::Pcm24, Format::Float32]
                .map(Choice::Resolution)
                .into(),
            Stop::Rate => [FileRate::Hz44100, FileRate::Hz48000]
                .map(Choice::Rate)
                .into(),
            Stop::Normalize => [Normalize::Off, Normalize::OverloadProtection, Normalize::On]
                .map(Choice::Normalize)
                .into(),
            _ => Vec::new(),
        }
    }

    pub fn is_lit(&self, choice: Choice) -> bool {
        let is_wav = self.format.kind != FileKind::M4a;
        match choice {
            Choice::Range(name) => self.lit() == Some(name),
            Choice::Wav => is_wav,
            Choice::M4a => !is_wav,
            Choice::Resolution(resolution) => self.resolution == resolution,
            Choice::Rate(rate) => self.format.rate == rate,
            Choice::Normalize(normalize) => self.normalize == normalize,
        }
    }

    /// Whether it can be chosen now.
    pub fn is_there(&self, choice: Choice) -> bool {
        match choice {
            Choice::Range(name) => self.named.get(name).is_some(),
            _ => true,
        }
    }

    pub fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if !self.is_unread {
            self.problem = None;
        }
        match choice {
            Choice::Range(name) => self.take_range(Range::Named(name), cx),
            Choice::Wav => self.format.kind = FileKind::Wav(self.resolution),
            Choice::M4a => self.format.kind = FileKind::M4a,
            Choice::Resolution(resolution) => {
                self.resolution = resolution;
                self.format.kind = FileKind::Wav(resolution);
            }
            Choice::Rate(rate) => self.format.rate = rate,
            Choice::Normalize(normalize) => self.normalize = normalize,
        }
        cx.notify();
    }

    // ---- where the keys are ------------------------------------------------

    pub fn handle(&self, stop: Stop) -> &FocusHandle {
        let index = Stop::ALL.iter().position(|&it| it == stop);
        &self.handles[index.unwrap_or_default()]
    }

    pub fn is_shown(&self, stop: Stop) -> bool {
        match stop {
            Stop::Grip(_) => self.place().is_some(),
            Stop::Resolution => self.format.kind != FileKind::M4a,
            Stop::Bounce => self.ready().is_some(),
            _ => true,
        }
    }

    pub fn focused(&self, window: &Window) -> Option<Stop> {
        (Stop::ALL.into_iter()).find(|&stop| self.handle(stop).is_focused(window))
    }

    /// The button of a group that the arrow keys start from.
    pub fn at_hand(&self, group: Stop) -> Option<Choice> {
        let choices = self.choices(group);
        let lit = choices.iter().find(|&&choice| self.is_lit(choice));
        let first = || choices.iter().find(|&&choice| self.is_there(choice));
        lit.or_else(first).copied()
    }

    pub fn enter(&self, stop: Stop, window: &mut Window, cx: &mut Context<Self>) {
        match stop {
            Stop::Field(edge) => cards::enter_field(self.field(edge), window, cx),
            _ => self.handle(stop).focus(window, cx),
        }
        cx.notify();
    }

    fn next_stop(&self, is_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut stops = Stop::ALL.to_vec();
        stops.retain(|&stop| self.is_shown(stop));
        let now = self.focused(window);
        let now = now.and_then(|now| stops.iter().position(|&stop| stop == now));
        let next = match (now, is_back) {
            (None, false) => 0,
            (None, true) => stops.len() - 1,
            (Some(now), false) => (now + 1) % stops.len(),
            (Some(now), true) => (now + stops.len() - 1) % stops.len(),
        };
        self.enter(stops[next], window, cx);
    }

    /// What is not drawn any more gets no keys, and with it nothing in this window would, not
    /// even Escape.
    pub fn keep_the_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.focused(window) {
            Some(stop) if self.is_shown(stop) => return,
            Some(Stop::Resolution) => self.handle(Stop::Kind).clone(),
            // This one is still drawn.
            Some(Stop::Bounce) | None => return,
            Some(_) => self.focus.clone(),
        };
        window.defer(cx, move |window, cx| next.focus(window, cx));
    }

    // ---- keys --------------------------------------------------------------

    /// Those that are for the window, wherever the keys are. An input method keeps its own.
    pub fn capture_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_composing = |edge| self.field(edge).read(cx).is_composing();
        let modifiers = event.keystroke.modifiers;
        if Edge::BOTH.into_iter().any(is_composing)
            || modifiers.platform
            || modifiers.alt
            || modifiers.control
        {
            return;
        }
        let now = self.focused(window);
        match event.keystroke.key.as_str() {
            "tab" => self.next_stop(modifiers.shift, window, cx),
            // GPUI makes a click of it when the key comes up.
            "enter" if now == Some(Stop::Cancel) => return,
            // A held key would open one panel after another.
            "enter" | "escape" if widgets::is_held(event, cx) => {}
            "enter" => self.choose_file(cx),
            "escape" => cx.emit(DismissEvent),
            key => {
                if !now.is_some_and(|now| self.stop_key(now, key, cx)) {
                    return;
                }
            }
        }
        cx.stop_propagation();
    }

    /// Whether it means something there.
    fn stop_key(&mut self, stop: Stop, key: &str, cx: &mut Context<Self>) -> bool {
        match stop {
            Stop::Field(_) | Stop::Cancel | Stop::Bounce => return false,
            Stop::Grip(edge) => {
                let Some(range) = self.place() else {
                    return false;
                };
                let (tick, bars) = (edge.of(range), self.document.read(cx).project().bars());
                let to = match key {
                    "right" | "up" => bars.at(tick).end,
                    "left" | "down" => bars.at(tick - 1).start,
                    "home" => 0,
                    "end" => self.shown_width(cx),
                    _ => return false,
                };
                self.move_edge(edge, range, to, cx);
            }
            group => {
                let step = match key {
                    "right" | "down" => 1,
                    "left" | "up" => -1,
                    "space" => 0,
                    _ => return false,
                };
                let mut choices = self.choices(group);
                choices.retain(|&choice| self.is_there(choice));
                let now = self.at_hand(group);
                let now = choices.iter().position(|&choice| Some(choice) == now);
                if let Some(now) = now {
                    let next = (now as isize + step).rem_euclid(choices.len() as isize);
                    self.choose(choices[next as usize], cx);
                }
            }
        }
        true
    }

    /// VoiceOver asks for more or less. That is one bar line.
    pub fn nudge(&mut self, edge: Edge, action: AccessibleAction, cx: &mut Context<Self>) {
        let key = match action {
            AccessibleAction::Increment => "right",
            _ => "left",
        };
        self.stop_key(Stop::Grip(edge), key, cx);
    }

    // ---- moving the range --------------------------------------------------

    fn take_range(&mut self, range: Range, cx: &mut Context<Self>) {
        (self.is_unread, self.problem) = (false, None);
        self.set_range(range, cx);
    }

    fn move_edge(&mut self, edge: Edge, range: (Ticks, Ticks), to: Ticks, cx: &mut Context<Self>) {
        let bars = self.document.read(cx).project().bars();
        let (start, end) = edge.moved(range, to, bars);
        if (start, end) != range {
            self.take_range(Range::Ticks(start, end), cx);
        }
    }

    /// The tick where this edge is drawn, also in the middle of its way.
    fn drawn_at(&self, edge: Edge, place: (Ticks, Ticks)) -> Ticks {
        let goal = edge.of(place);
        let drawn = self.drawn.map(|[start, end]| match edge {
            Edge::Start => start,
            Edge::End => end,
        });
        match drawn {
            Some(tick) if tick != goal as f32 => tick as Ticks,
            _ => goal,
        }
    }

    /// Where a range of this length begins if it is moved to the end of the picture.
    fn latest_start(&self, (start, end): (Ticks, Ticks), cx: &App) -> Ticks {
        let bars = self.document.read(cx).project().bars();
        let width = self.shown_width(cx);
        bars.at((width - (end - start)).max(0)).start
    }

    /// Whether the picture has room for it as a whole somewhere else.
    pub fn can_move(&self, cx: &App) -> bool {
        self.place()
            .is_some_and(|range| range.0 > 0 || self.latest_start(range, cx) > 0)
    }

    pub fn press(
        &mut self,
        part: Part,
        pressed: Point<Pixels>,
        points: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.place() else {
            return;
        };
        let start = self.drawn_at(Edge::Start, place);
        let from = match part {
            Part::Edge(Edge::Start) => (start, place.1),
            Part::Edge(Edge::End) => (place.0, self.drawn_at(Edge::End, place)),
            Part::Whole => (start, start + place.1 - place.0),
        };
        let width = self.shown_width(cx);
        self.drag = Some(Drag {
            part,
            pressed,
            from,
            was_at_rest: from == place,
            width,
            ticks_per_px: width as f64 / f64::from(points),
            is_moving: false,
        });
        cx.notify();
    }

    /// `None` once the button is up.
    pub fn drag_to(&mut self, now: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(now) = now else {
            self.drag = None;
            self.follow(cx);
            return;
        };
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.is_moving |= passed_threshold(drag.pressed, now);
        if !drag.is_moving {
            return;
        }
        let way = f64::from(f32::from(now.x - drag.pressed.x)) * drag.ticks_per_px;
        let (from, was_at_rest, width) = (drag.from, drag.was_at_rest, drag.width);
        let part = drag.part;
        let bars = self.document.read(cx).project().bars();
        let go = |tick: Ticks, latest: Ticks| {
            let to = (tick as f64 + way).clamp(0.0, width as f64);
            let to = nearest_bar_line(to, bars).min(latest);
            // If it was between two bar lines, the nearest one can lie against the hand.
            match was_at_rest && (to - tick) as f64 * way <= 0.0 {
                true => tick,
                false => to,
            }
        };
        let (start, end) = match part {
            Part::Edge(edge) => edge.moved(from, go(edge.of(from), width), bars),
            // It keeps its length, as the cycle does in the ruler.
            Part::Whole => {
                let start = go(from.0, self.latest_start(from, cx));
                (start, start + from.1 - from.0)
            }
        };
        if self.place() != Some((start, end)) {
            self.take_range(Range::Ticks(start, end), cx);
        }
    }
}

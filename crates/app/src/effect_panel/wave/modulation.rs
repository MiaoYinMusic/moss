//! Sources on their way to knobs. Each has a grip of six dots. While somebody pulls it, the knobs
//! that it can move have a ring in its colour, and over one of them the pointer already turns the
//! amount up and down before it lets go.

use super::*;
use crate::presenters::wave_synth::{FIRST_AMOUNT, amount_text};
use gpui::{MouseMoveEvent, Task};
use moss_project_session::wave_synth::{Part, is_centred, pair};
use parts::arcs::{place, reach};
use std::sync::OnceLock;
use std::time::Duration;

/// So long the pointer rests on a tile before it opens.
const REST: Duration = Duration::from_millis(500);

/// The amounts of all pairs. They turn as knobs do.
pub(in crate::effect_panel) fn amounts() -> &'static [Parameter] {
    static ALL: OnceLock<Vec<Parameter>> = OnceLock::new();
    ALL.get_or_init(|| {
        let pairs = (0..SOURCES.len()).flat_map(|s| (0..TARGETS.len()).map(move |t| (s, t)));
        pairs.map(|(s, t)| *parameter(amount_id(s, t))).collect()
    })
}

/// Those of the pairs that somebody has made.
pub(in crate::effect_panel) fn amounts_of(wave: &WaveView) -> BTreeMap<u16, f64> {
    let of = |m: &Modulation| (amount_id(m.source, m.target), m.amount);
    wave.modulations.iter().map(of).collect()
}

pub(super) fn amount_id(source: usize, target: usize) -> u16 {
    pair(source, target, Part::Amount)
}

/// A source in the hand of somebody.
pub(super) struct Carry {
    source: usize,
    /// Where its grip was.
    from: Pos,
    at: Pos,
    /// The target below the pointer, and how far the source will move it.
    over: Option<(usize, f64)>,
    /// What opens if the pointer rests there.
    door: Option<(Open, Task<()>)>,
}

/// What comes of it.
pub(in crate::effect_panel) enum Carried {
    Drop {
        source: usize,
        target: usize,
        amount: f64,
    },
    Open(Open),
}

impl EventEmitter<Carried> for Rings {}

/// More room around something, to the sides and above and below.
fn wider(b: Rect, across: f32, up: f32) -> Rect {
    let more = point(px(across), px(up));
    Rect::from_corners(b.origin - more, b.bottom_right() + more)
}

/// A knob with its name and its value.
fn cell(b: Rect) -> Rect {
    if b.size.width == b.size.height {
        wider(b, 24., 26.)
    } else {
        wider(b, 6., 8.)
    }
}

impl Rings {
    /// Somebody has pressed a grip.
    pub fn lift(&mut self, source: usize, at: Pos, cx: &mut Context<Self>) {
        self.carry = Some(Carry {
            source,
            from: at,
            at,
            over: None,
            door: None,
        });
        cx.notify();
    }

    pub(in crate::effect_panel) fn has_source_in_hand(&self) -> bool {
        self.carry.is_some()
    }

    /// Nothing comes of it. Returns false if nobody holds a source.
    pub fn put_back(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        self.carry.take().is_some()
    }

    /// Another page opens. The source stays in the hand, until the pointer reaches something there.
    pub(super) fn leave(&mut self) {
        if let Some(carry) = &mut self.carry {
            (carry.over, carry.door) = (None, None);
        }
    }

    /// The target at this place. The one that the pointer has reached stays longer, because the
    /// pointer goes up and down there, but not over another knob.
    fn target_at(&self, at: Pos, now: Option<usize>) -> Option<usize> {
        let places = self.places.borrow();
        let find = |holds: &dyn Fn(usize, Rect) -> bool| {
            let mut found = places.iter().filter_map(|(id, drawn)| {
                let target = TARGETS.iter().position(|target| target == id)?;
                holds(target, drawn.bounds).then_some(target)
            });
            found.next()
        };
        let is_near = |target, b| Some(target) == now && wider(b, 60., 140.).contains(&at);
        find(&|_, b| b.contains(&at))
            .or_else(|| find(&is_near))
            .or_else(|| find(&|_, b| cell(b).contains(&at)))
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut carry) = self.carry.take() else {
            return;
        };
        let up = f32::from(carry.at.y - event.position.y);
        carry.at = event.position;
        let now = carry.over.map(|over| over.0);
        carry.over = self
            .target_at(carry.at, now)
            .map(|target| match carry.over {
                // A point is a percent.
                Some((before, amount)) if before == target => {
                    let fine = if event.modifiers.shift { 0.1 } else { 1. };
                    (target, (amount + f64::from(up) * fine).clamp(-100., 100.))
                }
                _ => {
                    let there = self.live.read(cx).modulation(carry.source, target);
                    (target, there.map_or(FIRST_AMOUNT, |m| m.amount))
                }
            });
        let doors = self.marks.doors.borrow();
        let door = doors.iter().rev().find(|(b, _)| b.contains(&carry.at));
        match door.map(|door| door.1).filter(|_| carry.over.is_none()) {
            Some(open) if carry.door.as_ref().is_some_and(|door| door.0 == open) => {}
            Some(open) if open != self.live.read(cx).open => {
                let opens = cx.spawn(async move |rings, cx| {
                    cx.background_executor().timer(REST).await;
                    let open = |rings: &mut Self, cx: &mut Context<Self>| {
                        if rings.carry.is_some() {
                            cx.emit(Carried::Open(open));
                        }
                    };
                    rings.update(cx, open).ok();
                });
                carry.door = Some((open, opens));
            }
            _ => carry.door = None,
        }
        drop(doors);
        self.carry = Some(carry);
        cx.notify();
    }

    fn dropped(&mut self, cx: &mut Context<Self>) {
        let Some(carry) = self.carry.take() else {
            return;
        };
        if let Some((target, amount)) = carry.over {
            let source = carry.source;
            cx.emit(Carried::Drop {
                source,
                target,
                amount,
            });
        }
        cx.notify();
    }

    pub(super) fn tracker(&self, cx: &Context<Self>) -> Option<gpui::Canvas<()>> {
        self.carry.as_ref()?;
        let rings = cx.weak_entity();
        let follow = move |_: Rect, (), w: &mut Window, _: &mut App| {
            widgets::follow_drag(w, move |event, _, cx| {
                let moved = |rings: &mut Self, cx: &mut Context<Self>| match event {
                    Some(event) => rings.moved(event, cx),
                    None => rings.dropped(cx),
                };
                rings.update(cx, moved).ok();
            });
        };
        Some(canvas(|_, _, _| (), follow).absolute())
    }

    /// What is in the hand and how far it goes, beside the pointer.
    pub(super) fn chip(&self, w: &Window, cx: &App) -> Option<Div> {
        let (at, source, amount) = match &self.carry {
            Some(carry) => (carry.at, carry.source, carry.over.map(|over| over.1)),
            None => {
                let (source, target, _) = unpair(self.turned?)?;
                let there = self.live.read(cx).modulation(source, target)?;
                (w.mouse_position(), source, Some(there.amount))
            }
        };
        let color = source_color(source);
        let at = at - self.origin.get();
        let x = f32::from(at.x).min(SIZE.0 - 170.);
        let text = div().flex().gap(px(6.)).child(self.names[source].clone());
        let chip = area(x + 16., f32::from(at.y) + 12., 0., 22.)
            .w_auto()
            .px(px(8.));
        let chip = chip.rounded(px(5.)).bg(color).text_color(theme::on(color));
        let chip = chip.flex().items_center().whitespace_nowrap();
        let chip = chip.font_weight(FontWeight::SEMIBOLD);
        Some(chip.child(text.children(amount.map(amount_text))))
    }

    /// The targets that are on this page.
    fn targets(&self) -> Vec<(usize, u16, Rect)> {
        let places = self.places.borrow();
        let targets = places.iter().filter_map(|(id, drawn)| {
            let target = TARGETS.iter().position(|target| target == id)?;
            Some((target, *id, drawn.bounds))
        });
        targets.collect()
    }

    /// While a source is in the hand, all but the knobs that it can move is paler.
    pub(super) fn pale(&self, whole: Rect, w: &mut Window, cx: &App) {
        let Some(carry) = &self.carry else { return };
        let open = self.live.read(cx).open;
        let home = match carry.source < sources::TILES && open.has_modulators() {
            true => {
                let (x, y, width, height) = open.modulator(carry.source);
                Rect::new(
                    whole.origin + point(px(x), px(y)),
                    size(px(width), px(height)),
                )
            }
            false => wider(
                Rect::centered_at(self.home(carry), size(px(7.), px(12.))),
                4.,
                4.,
            ),
        };
        let bright = self.targets().into_iter().map(|(.., b)| cell(b));
        let bright: Vec<_> = bright.chain([home]).collect();
        for pale in between(whole, &bright) {
            w.paint_quad(gpui::fill(pale, theme::panel().opacity(0.42)));
        }
    }

    /// The middle of the grip, also if another page has opened since.
    fn home(&self, carry: &Carry) -> Pos {
        let grips = self.marks.grips.borrow();
        grips.get(&carry.source).map_or(carry.from, |b| b.center())
    }

    /// Rings around what a source can move, how far it would move the one below the pointer, and a
    /// thread from its grip to the hand.
    pub(super) fn aim(&self, w: &mut Window, cx: &App) {
        let Some(carry) = &self.carry else { return };
        let color = source_color(carry.source);
        w.set_window_cursor_style(CursorStyle::ClosedHand);
        for (target, id, b) in self.targets() {
            let line = |[from, to]: [f32; 2]| -> Vec<Pos> {
                let at = |i: usize| from + (to - from) * i as f32 / 32.;
                (0..=32).map(|i| place(b, at(i), 2)).collect()
            };
            let ring = match carry.over.filter(|over| over.0 == target) {
                None => curve(&line([0., 1.]), 1.2, color.opacity(0.6)),
                Some((_, amount)) => {
                    let lit = gpui::fill(cell(b), color.opacity(0.13));
                    w.paint_quad(lit.corner_radii(px(6.)));
                    let modulation = self.live.read(cx).modulation(carry.source, target);
                    let both = modulation.map_or(is_centred(carry.source), |m| m.both);
                    let unit = parameter(id).to_unit(self.live.read(cx).set(id)) as f32;
                    curve(&line(reach(unit, amount, both)), 4., color)
                }
            };
            if let Some((path, color)) = ring {
                w.paint_path(path, color);
            }
        }
        let mut thread = gpui::PathBuilder::stroke(px(1.4));
        let (from, to) = (self.home(carry), carry.at);
        let half = point(px(0.), (to.y - from.y) * 0.5);
        thread.move_to(from);
        thread.cubic_bezier_to(to, from + half, to - half);
        if let Ok(path) = thread.build() {
            w.paint_path(path, color);
        }
    }
}

/// All of a surface but what these lie on, in as few pieces as their lines make.
fn between(whole: Rect, holes: &[Rect]) -> Vec<Rect> {
    let lines = holes.iter().flat_map(|b| [b.top(), b.bottom()]);
    let inside = lines.filter(|y| *y > whole.top() && *y < whole.bottom());
    let mut lines: Vec<_> = inside.chain([whole.top(), whole.bottom()]).collect();
    lines.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    lines.dedup();
    let mut all = Vec::new();
    for pair in lines.windows(2) {
        let (top, bottom) = (pair[0], pair[1]);
        let mut here: Vec<_> = holes
            .iter()
            .filter(|b| b.top() <= top && b.bottom() >= bottom)
            .map(|b| (b.left(), b.right()))
            .collect();
        here.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut x = whole.left();
        for (left, right) in here.into_iter().chain([(whole.right(), whole.right())]) {
            if left > x {
                let left = left.min(whole.right());
                all.push(Rect::from_corners(point(x, top), point(left, bottom)));
            }
            x = x.max(right);
        }
    }
    all
}

/// What this source does to this target.
pub(super) fn find(all: &[Modulation], source: usize, target: usize) -> Option<Modulation> {
    let is_it = |m: &&Modulation| (m.source, m.target) == (source, target);
    all.iter().find(is_it).copied()
}

/// Six dots, as on everything that one can carry somewhere else.
pub(super) fn dots(color: Hsla) -> Div {
    let dots = canvas(
        |_, _, _| (),
        move |b: Rect, (), w, _| {
            for n in 0..6 {
                let at = b.origin + point(px(4.5 * (n % 2) as f32), px(4.5 * (n / 2) as f32));
                let dot = Rect::new(at, size(px(2.5), px(2.5)));
                w.paint_quad(gpui::fill(dot, color).corner_radii(px(1.25)));
            }
        },
    );
    div()
        .flex_none()
        .relative()
        .w(px(7.))
        .h(px(12.))
        .child(dots.size_full())
}

impl Panel {
    /// Something that takes this source with it.
    fn lifts(&self, element: Div, id: &str, source: usize, cx: &Context<Self>) -> Stateful<Div> {
        let rings = self.rings.clone();
        let text = t!("Modulate with {source}", source = self.source_name(source));
        named(element, format!("grip-{id}"), &text)
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    p.menu = None;
                    if let Some(rings) = &rings {
                        rings.update(cx, |rings, cx| rings.lift(source, e.position, cx));
                    }
                }),
            )
    }

    /// The grip of a source, which stands before its name.
    pub(super) fn grip(&self, id: &str, source: usize, cx: &Context<Self>) -> Div {
        let room = area(-7., -6., 20., 24.).child(self.lifts(div(), id, source, cx));
        dots(source_color(source)).child(room)
    }

    /// The same where a thread begins.
    pub(super) fn own_grip(&self, source: usize, cx: &Context<Self>) -> Div {
        let marks = self
            .rings
            .as_ref()
            .map(|rings| rings.read(cx).marks.clone());
        let note = marks.map(|marks| {
            let note = move |b: Rect, (), _: &mut Window, _: &mut App| {
                marks.grips.borrow_mut().insert(source, b);
            };
            canvas(|_, _, _| (), note).absolute().inset_0()
        });
        self.grip(&source.to_string(), source, cx).children(note)
    }

    /// The sources that have no tile of their own.
    pub(super) fn other_sources(&self, cx: &Context<Self>) -> Div {
        let others = (0..SOURCES.len()).skip(11).map(|source| {
            let color = source_color(source);
            let face = div().flex().items_center().gap(px(7.)).px(px(9.));
            let face = face.rounded(px(5.)).child(dots(color.opacity(0.7)));
            let face = face.child(self.source_name(source));
            let id = SOURCES[source].replace(' ', "-");
            let face = self.lifts(face, &id, source, cx).hover(lit_softly);
            div().h_full().child(face)
        });
        area(118., 7., 800., 24.)
            .flex()
            .gap(px(6.))
            .children(others)
    }

    /// What somebody has let go of over a knob, or the page on whose tile the pointer rests.
    pub(in crate::effect_panel) fn carried(&mut self, carried: &Carried, cx: &mut Context<Self>) {
        match *carried {
            Carried::Open(open) => self.go(open, cx),
            Carried::Drop {
                source,
                target,
                amount,
            } => {
                let (both, via) = self
                    .modulation(source, target)
                    .map_or((is_centred(source), None), |m| (m.both, m.via));
                self.assign(
                    Modulation {
                        source,
                        target,
                        amount,
                        both,
                        via,
                    },
                    cx,
                );
            }
        }
    }

    pub(super) fn assign(&mut self, modulation: Modulation, cx: &mut Context<Self>) {
        cx.emit(PanelEvent::Assign {
            slot: self.data.slot,
            modulation,
        });
    }

    pub(super) fn modulation(&self, source: usize, target: usize) -> Option<Modulation> {
        find(&self.data.wave.modulations, source, target)
    }

    /// A press on an arc turns its amount. Returns false if none is there.
    pub(in crate::effect_panel) fn press_arc(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(rings), Some(amounts)) = (&self.rings, &self.amounts) else {
            return false;
        };
        let has_menu = self.menu.is_some() || self.parameters.read(cx).has_menu();
        if e.button != MouseButton::Left || has_menu {
            return false;
        }
        let Some((source, target)) = rings.read(cx).arc_at(e.position) else {
            return false;
        };
        // There is no field for its number here, so a second click is another drag.
        let mut once = e.clone();
        once.click_count = 1;
        let id = amount_id(source, target);
        let pull = Pull::new(format!("arc-{id}"), None, Some((id, 160.)));
        amounts.update(cx, |p, cx| p.grab(pull, &once, w, cx));
        true
    }

    /// Hands have turned amounts. The arcs and the pictures show it at once.
    pub(in crate::effect_panel) fn turned(&mut self, edit: &Edit, cx: &mut Context<Self>) {
        self.take_amounts(cx);
        self.changed(cx);
        let edit = match edit {
            // Without an amount the pair would be gone.
            Edit::Reset(pairs) => Edit::Turn {
                values: pairs.iter().map(|id| (*id, 0.)).collect(),
                finished: true,
            },
            edit => edit.clone(),
        };
        cx.emit(PanelEvent::edit(self.data.slot, edit));
    }

    fn take_amounts(&mut self, cx: &App) {
        if let Some(amounts) = &self.amounts {
            let amounts = amounts.read(cx);
            for m in &mut self.data.wave.modulations {
                m.amount = amounts.value(amount_id(m.source, m.target));
            }
        }
    }

    /// The project has other modulations. An amount in the hand of somebody stays, but not one that
    /// somebody else has taken off.
    pub(in crate::effect_panel) fn sync_amounts(
        &mut self,
        data: &mut PanelData,
        cx: &mut Context<Self>,
    ) {
        let Some(amounts) = self.amounts.clone() else {
            return;
        };
        let values = amounts_of(&data.wave);
        let gone = (amounts.read(cx).in_hand()).filter(|held| !values.contains_key(held));
        amounts.update(cx, |p, cx| {
            if gone.is_some() {
                p.let_go(cx);
            }
            p.sync(&values, &data.automated);
            for m in &mut data.wave.modulations {
                m.amount = p.value(amount_id(m.source, m.target));
            }
        });
        if let Some(knob) = gone {
            let slot = data.slot;
            cx.emit(PanelEvent::LetGo {
                slot,
                knobs: vec![knob],
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_but_the_holes_is_covered_once() {
        let at = |x: f32, y: f32, w, h| Rect::new(point(px(x), px(y)), size(px(w), px(h)));
        let whole = at(10., 10., 100., 80.);
        let holes = [
            at(20., 20., 20., 20.),
            at(30., 30., 30., 20.),
            at(90., 0., 40., 30.),
        ];
        let pieces = between(whole, &holes);
        for x in (11..130).step_by(3) {
            for y in (1..100).step_by(3) {
                let there = point(px(x as f32), px(y as f32));
                let covers = pieces.iter().filter(|b| b.contains(&there)).count();
                let is_hole = holes.iter().any(|b| b.contains(&there));
                let wanted = usize::from(whole.contains(&there) && !is_hole);
                assert_eq!(covers, wanted, "{x} {y}");
            }
        }
    }
}

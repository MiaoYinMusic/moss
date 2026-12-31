//! What lies on the knobs that sources move: an arc for each of the three that move it furthest,
//! and a dot where the newest note hears it. A view of its own above the controls, so that a dot
//! that moves draws no knob again.

use super::modulation::Carry;
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use widgets::parameters::{Place, Places, around};

/// So many arcs have room around a knob.
const MOST: usize = 3;

/// Where a knob goes while a source goes from nothing to all, in its travel from 0 to 1.
/// `both` is for one that moves around the knob.
pub(super) fn reach(unit: f32, amount: f64, both: bool) -> [f32; 2] {
    let amount = amount as f32 * 0.01;
    let from = if both { unit - 0.5 * amount } else { unit };
    [from, from + amount].map(|at| at.clamp(0., 1.))
}

/// Those that move a knob furthest. They stand in the order of their sources, so that an arc stays
/// in its place while a hand turns its amount.
pub(super) fn furthest(all: &[Modulation], id: u16) -> Vec<Modulation> {
    let mut found: Vec<_> = all.iter().filter(|m| TARGETS[m.target] == id).collect();
    found.sort_by(|a, b| b.amount.abs().total_cmp(&a.amount.abs()));
    found.truncate(MOST);
    found.sort_by_key(|m| m.source);
    found.into_iter().copied().collect()
}

/// A field of a number is wider than it is high.
fn is_ring(b: Rect) -> bool {
    b.size.width == b.size.height
}

/// A place in the travel of a knob, on the arc with this number. A field has lines below it.
pub(super) fn place(b: Rect, unit: f32, n: usize) -> Pos {
    let away = 2. + 3. * n as f32;
    match is_ring(b) {
        true => around(b, unit, f32::from(b.size.width) * 0.5 + away),
        false => point(b.left() + b.size.width * unit, b.bottom() + px(away)),
    }
}

/// The points of an arc from one end to the other.
fn line(b: Rect, [from, to]: [f32; 2], n: usize) -> Vec<Pos> {
    let steps = if is_ring(b) { 24 } else { 1 };
    let at = |i: usize| from + (to - from) * i as f32 / steps as f32;
    (0..=steps).map(|i| place(b, at(i), n)).collect()
}

/// An arc in the picture: the knob, its number there, how far it goes, its source and its target.
type Arc = (Rect, usize, [f32; 2], usize, usize);

/// What the controls say of themselves while they are drawn.
#[derive(Default)]
pub(in crate::effect_panel) struct Marks {
    /// What opens a page, and which one.
    pub(super) doors: RefCell<Vec<(Rect, Open)>>,
    /// The grips of the sources.
    pub(super) grips: RefCell<BTreeMap<usize, Rect>>,
}

pub(in crate::effect_panel) struct Rings {
    pub(super) live: Entity<Live>,
    pub(super) places: Places,
    pub(super) marks: Rc<Marks>,
    pub(super) carry: Option<Carry>,
    /// The amount that a hand turns on its arc.
    pub(super) turned: Option<u16>,
    /// Of the sources, as they are called now.
    pub(super) names: Vec<String>,
    /// Where the window was when it was drawn last.
    pub(in crate::effect_panel) origin: Cell<Pos>,
    /// The arcs of the last picture.
    kept: (Vec<Arc>, Vec<Shape>),
}

impl Rings {
    pub fn new(live: Entity<Live>, places: Places, cx: &mut Context<Self>) -> Self {
        cx.observe(&live, |_, _, cx| cx.notify()).detach();
        Self {
            live,
            places,
            marks: Rc::default(),
            carry: None,
            turned: None,
            names: Vec::new(),
            origin: Cell::default(),
            kept: Default::default(),
        }
    }

    /// The controls are drawn again, and all that lies on them is new.
    pub fn forget(&self) {
        self.places.borrow_mut().clear();
        self.marks.doors.borrow_mut().clear();
        self.marks.grips.borrow_mut().clear();
    }

    /// The source and the target of the arc at this place.
    pub(super) fn arc_at(&self, at: Pos) -> Option<(usize, usize)> {
        let near = |(b, n, reach, source, target): &Arc| {
            let away = |on: &Pos| (*on - at).magnitude() as f32;
            let nearest = line(*b, *reach, *n)
                .iter()
                .map(away)
                .fold(f32::MAX, f32::min);
            (nearest, (*source, *target))
        };
        let nearest = self.kept.0.iter().map(near);
        let nearest = nearest.min_by(|a, b| a.0.total_cmp(&b.0));
        nearest.filter(|(away, _)| *away < 3.).map(|(_, pair)| pair)
    }

    /// Those that were drawn last.
    #[cfg(test)]
    pub(super) fn arcs(&self) -> &[Arc] {
        &self.kept.0
    }

    #[cfg(test)]
    pub fn on_arc(&self, pair: (usize, usize)) -> Pos {
        let is_it = |arc: &&Arc| (arc.3, arc.4) == pair;
        let (b, n, reach, ..) = self.kept.0.iter().find(is_it).unwrap();
        line(*b, *reach, *n)[12]
    }

    /// Where the newest note hears each knob that something moves.
    pub(super) fn dots(&self, cx: &App) -> Vec<(u16, Pos)> {
        let live = self.live.read(cx);
        if live.view.is_none() {
            return Vec::new();
        }
        let places = self.places.borrow();
        let moved = |(id, drawn): (&u16, &Place)| {
            let is_moved = live.modulations.iter().any(|m| TARGETS[m.target] == *id);
            let unit = parameter(*id).to_unit(live.heard(*id)) as f32;
            is_moved.then(|| (*id, place(drawn.bounds, unit, 0)))
        };
        places.iter().filter_map(moved).collect()
    }

    fn paint(&mut self, whole: Rect, w: &mut Window, cx: &mut App) {
        self.origin.set(whole.origin);
        self.pale(whole, w, cx);
        let live = self.live.read(cx);
        let mut arcs = Vec::new();
        for (id, drawn) in self.places.borrow().iter() {
            let unit = parameter(*id).to_unit(live.set(*id)) as f32;
            let of = furthest(&live.modulations, *id).into_iter().enumerate();
            arcs.extend(of.map(|(n, m)| {
                let reach = reach(unit, m.amount, m.both);
                (drawn.bounds, n, reach, m.source, m.target)
            }));
        }
        if self.kept.0 != arcs {
            let shape = |(b, n, reach, source, _): &Arc| {
                let line = line(*b, *reach, *n);
                let color = source_color(*source);
                match is_ring(*b) {
                    true => curve(&line, 2., color),
                    false => straight(&line, 2., color),
                }
            };
            self.kept = (arcs.clone(), arcs.iter().filter_map(shape).collect());
        }
        for (path, color) in &self.kept.1 {
            w.paint_path(path.clone(), *color);
        }
        for (_, at) in self.dots(cx) {
            dot(w, at, 3., theme::text());
        }
        self.aim(w, cx);
    }
}

impl Render for Rings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rings = cx.entity();
        let picture = canvas(
            |_, _, _| (),
            move |b, (), w, cx| rings.update(cx, |rings, cx| rings.paint(b, w, cx)),
        );
        div()
            .size_full()
            .relative()
            .text_size(px(12.))
            .line_height(px(16.))
            .child(picture.size_full())
            .children(self.tracker(cx))
            .children(self.chip(w, cx))
    }
}

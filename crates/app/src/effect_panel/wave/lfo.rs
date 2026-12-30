//! An LFO: its shape over one cycle, and the points of a drawn one. A double-click makes a point,
//! a drag moves it, a right-click removes it, and a drag with Shift bends a line.

use super::envelope::surface_and_line;
use super::sources::{ENVELOPES, TILES, first_id};
use super::stage::dot;
use super::*;
use moss_project_session::wave_synth::{LFO_POINTS, LfoPoint, Points, lfo_value};
use widgets::parameters::Movement;

/// The place of Drawn in the menu Shape, and of the one that is new in each cycle.
const DRAWN: usize = 6;
pub(super) const RANDOM: usize = 5;
/// Around the curve in a large picture and in a small one.
const PADS: [f32; 2] = [16., 5.];
/// A line that is bent so far holds its level and then jumps.
const HOLDS: f64 = 100.;
/// How near a point has to be to a line of the grid to jump on it, in points of the screen.
const NEAR: f32 = 6.;
/// The first half of Steps 16.
const LEVELS: [f64; 8] = [62., 18., 88., 40., 100., 8., 72., 30.];

/// Where Random stands as long as no note has drawn a level.
const UNKNOWN: f64 = 50.;

/// Drawings to begin with.
pub(super) const DRAWINGS: [Text; 7] = [
    n!("Steps 4" as drawing),
    n!("Steps 8" as drawing),
    n!("Steps 16" as drawing),
    n!("Rise" as drawing),
    n!("Fall" as drawing),
    n!("Gate" as drawing),
    n!("Swing" as drawing),
];

/// New points at these times, with their levels and curves.
fn new_points(points: impl IntoIterator<Item = (f64, f64, f64)>) -> Vec<LfoPoint> {
    let point = |(time, level, curve)| LfoPoint {
        number: None,
        time,
        level,
        curve,
    };
    points.into_iter().map(point).collect()
}

fn steps(levels: impl ExactSizeIterator<Item = f64>) -> Vec<LfoPoint> {
    let step = 100. / levels.len() as f64;
    let points = levels.enumerate();
    new_points(points.map(|(n, level)| (n as f64 * step, level, HOLDS)))
}

pub(super) fn drawing(n: usize) -> Vec<LfoPoint> {
    match n {
        0 => steps([100., 50., 75., 25.].into_iter()),
        1 => steps([100., 40., 70., 20., 90., 50., 60., 10.].into_iter()),
        2 => steps((0..16).map(|n| LEVELS[n % 8] * if n < 8 { 1. } else { 0.6 })),
        3 => new_points([(0., 0., -50.), (100., 100., 0.)]),
        4 => new_points([(0., 100., 50.), (100., 0., 0.)]),
        5 => steps((0..8).map(|n| if n % 2 == 0 { 100. } else { 0. })),
        // Pairs of a long and a short one, each of which falls. No two points have one time.
        _ => new_points([0., 50.].into_iter().flat_map(|half| {
            let short = half + 100. / 3.;
            [
                (half, 100., 40.),
                (short - 0.1, 0., 0.),
                (short, 70., 40.),
                (half + 49.9, 0., 0.),
            ]
        })),
    }
}

/// A shape from the menu as points, so that a hand can change it.
fn from_menu(shape: usize) -> Vec<LfoPoint> {
    // This comes nearest to a quarter of a sine: within 3 % of the height.
    const ROUND: f64 = 43.;
    match shape {
        0 => new_points([
            (0., 50., ROUND),
            (25., 100., -ROUND),
            (50., 50., ROUND),
            (75., 0., -ROUND),
        ]),
        1 => new_points([(0., 0., 0.), (50., 100., 0.)]),
        2 => new_points([(0., 0., 0.), (100., 100., 0.)]),
        3 => new_points([(0., 100., 0.), (100., 0., 0.)]),
        4 => new_points([(0., 100., HOLDS), (50., 0., HOLDS)]),
        RANDOM => steps([UNKNOWN].into_iter()),
        _ => Vec::new(),
    }
}

/// The points of the drawing, or those of the shape from the menu.
fn points_of(first: u16, set: impl Fn(u16) -> f64) -> Vec<LfoPoint> {
    match set(first) as usize {
        DRAWN => drawn_points(first, set),
        shape => from_menu(shape),
    }
}

/// The points that are on, from left to right, also if the menu has another shape now.
fn drawn_points(first: u16, set: impl Fn(u16) -> f64) -> Vec<LfoPoint> {
    let point = |number| {
        let [on, time, level, curve] = [0, 1, 2, 3].map(|part| set(point_id(first, number) + part));
        (on != 0.).then_some(LfoPoint {
            number: Some(number),
            time,
            level,
            curve,
        })
    };
    let mut points: Vec<_> = (0..LFO_POINTS).filter_map(point).collect();
    points.sort_by(|a, b| a.time.total_cmp(&b.time));
    points
}

/// The first knob of an LFO.
fn lfo_id(lfo: usize) -> u16 {
    first_id(ENVELOPES + lfo)
}

/// The switch of a point. Behind it are its time, its level and its curve.
fn point_id(first: u16, number: usize) -> u16 {
    first + 10 + 4 * number as u16
}

/// Into how many parts the grid divides a cycle, by the place in the menu Note: sixteenths, if
/// there are at least 4 and not more than 16 of them. Without Sync there are 8.
fn cells(note: Option<usize>) -> usize {
    let Some(note) = note else { return 8 };
    let cells = match note / 3 {
        0..5 => 4,
        5 | 7 if note <= 21 => 8,
        _ => 16,
    };
    match (note < 21 && note % 3 == 2, cells) {
        // A dotted note has half as many more.
        (true, 16) => 12,
        (true, cells) => cells * 3 / 2,
        (false, cells) => cells,
    }
}

fn cells_of(first: u16, set: impl Fn(u16) -> f64) -> usize {
    cells((set(first + 2) != 0.).then(|| set(first + 3) as usize))
}

/// The part of a picture where the curve is.
fn field_of(b: Rect) -> Rect {
    let pad = PADS[usize::from(b.size.height < px(60.))];
    let extent = b.size - size(px(2. * pad), px(2. * pad));
    Rect::new(b.origin + point(px(pad), px(pad)), extent)
}

/// Where a point is, whose time and level are in percent.
fn place(b: Rect, time: f64, level: f64) -> Pos {
    let up = 1. - level as f32 * 0.01;
    b.origin + point(b.size.width * (time as f32 * 0.01), b.size.height * up)
}

/// The time in percent, on a line of the grid if one is near.
fn snapped(time: f64, cells: usize, width: Pixels) -> f64 {
    let cell = 100. / cells as f64;
    let line = (time / cell).round() * cell;
    let is_near = (time - line).abs() < f64::from(px(NEAR) / width) * 100.;
    (if is_near { line } else { time }).clamp(0., 100.)
}

/// Moves a point.
struct Grip {
    ids: [u16; 2],
    field: Size<Pixels>,
    cells: usize,
}

impl widgets::parameters::Handle for Grip {
    fn key(&self) -> String {
        format!("point-{}", self.ids[0] - 1)
    }
    fn ids(&self) -> &[u16] {
        &self.ids
    }
    fn takes(&self, e: &MouseDownEvent) -> bool {
        // A second press at once would open a text field that nobody sees.
        e.button == MouseButton::Left
            && e.click_count == 1
            && !e.modifiers.alt
            && !widgets::wants_menu(e)
    }
    fn drag(&self) -> Box<Movement> {
        let Self { ids, field, cells } = *self;
        let mut start = None;
        Box::new(move |params, _, way, _| {
            let [time, level] = *start.get_or_insert_with(|| ids.map(|id| params.value(id)));
            let time = time + f64::from(way.x / field.width) * 100.;
            let level = level - f64::from(way.y / field.height) * 100.;
            let time = snapped(time, cells, field.width);
            vec![(ids[0], time), (ids[1], level.clamp(0., 100.))]
        })
    }
}

/// Bends the line behind a point.
struct Bend {
    id: [u16; 1],
    curve: f64,
    is_rising: bool,
    /// What makes a drawing of a shape from the menu, so that all of it turns with the first move.
    first: BTreeMap<u16, f64>,
}

impl widgets::parameters::Handle for Bend {
    fn key(&self) -> String {
        format!("line-{}", self.id[0] - 3)
    }
    fn ids(&self) -> &[u16] {
        &self.id
    }
    fn takes(&self, e: &MouseDownEvent) -> bool {
        e.button == MouseButton::Left && e.click_count != 2 && e.modifiers.shift
    }
    fn drag(&self) -> Box<Movement> {
        let (id, start, is_rising) = (self.id[0], self.curve, self.is_rising);
        let mut turns = self.first.clone();
        Box::new(move |_, _, way, _| {
            // The middle of the line goes with the hand. With Shift a drag is ten times finer.
            let up = -10. * f64::from(way.y / px(1.));
            let more = if is_rising { up } else { -up };
            turns.insert(id, (start + more).clamp(-100., 100.));
            turns.iter().map(|(id, value)| (*id, *value)).collect()
        })
    }
}

/// The knobs that make a drawing of these points.
fn knobs_of(first: u16, points: &[LfoPoint]) -> BTreeMap<u16, f64> {
    let mut knobs = BTreeMap::from([(first, DRAWN as f64)]);
    for number in 0..LFO_POINTS {
        let id = point_id(first, number);
        knobs.insert(id, 0.);
        if let Some(point) = points.get(number) {
            knobs.extend((id..).zip([1., point.time, point.level, point.curve]));
        }
    }
    knobs
}

/// A wheel over the picture must not make a step for Cmd-Z with each of its notches.
fn quiet() -> Div {
    div().child(
        div()
            .absolute()
            .inset_0()
            .on_scroll(|_, _, cx| cx.stop_propagation()),
    )
}

impl Panel {
    pub(super) fn lfo(
        &self,
        params: &Parameters,
        width: f32,
        source: usize,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        let first = first_id(source);
        let set = |id| params.value(id);
        let is_synced = set(first + 2) != 0.;
        let speed = first + if is_synced { 3 } else { 1 };
        let whole = Rect::new(Pos::default(), size(px(width), px(SOURCE_HEIGHT)));
        let field = field_of(whole);
        let press = || cx.listener(move |p, e, _, cx| p.press_lfo(source, e, cx));
        let mut picture = area(12., 46., width, SOURCE_HEIGHT)
            .cursor(CursorStyle::Crosshair)
            .debug_selector(|| "lfo-picture".into())
            .capture_any_mouse_down(press());
        let shape = set(first) as usize;
        let points = points_of(first, set);
        // Those of a shape from the menu get the first numbers when it becomes a drawing.
        let id = |n: usize| point_id(first, points[n].number.unwrap_or(n));
        // In Random nothing leads from one level to the next.
        if shape != RANDOM {
            for (n, from) in points.iter().enumerate() {
                let x = |point: &LfoPoint| place(field, point.time, point.level).x;
                let to = &points[(n + 1) % points.len()];
                let (mut left, mut right) = (x(from), x(to));
                // The last line goes on at the left side. The longer half is enough for a hand.
                if n + 1 == points.len() {
                    (left, right) = match field.right() - left > right - field.left() {
                        true => (left, field.right()),
                        false => (field.left(), right),
                    };
                }
                let bend = Bend {
                    id: [id(n) + 3],
                    curve: from.curve,
                    is_rising: to.level >= from.level,
                    first: match shape {
                        DRAWN => BTreeMap::new(),
                        _ => knobs_of(first, &points),
                    },
                };
                let line = quiet()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(left)
                    .w(right - left);
                // From the left, because the numbers of the knobs are drawn.
                let line = params.handle(line, bend);
                let line = line.aria_label(t!("Line after Point {n}", n = n + 1));
                let curve = value_of(parameter(id(n) + 3), from.curve);
                picture = picture.child(line.aria_value(curve).aria_numeric_value(from.curve));
            }
        }
        if shape == DRAWN {
            for (n, point) in points.iter().enumerate() {
                let at = place(field, point.time, point.level);
                let grip = Grip {
                    ids: [id(n) + 1, id(n) + 2],
                    field: field.size,
                    cells: cells_of(first, set),
                };
                let ring = |radius: f32| {
                    let ring = area(8. - radius, 8. - radius, 2. * radius, 2. * radius);
                    ring.rounded_full()
                };
                let face = quiet()
                    .absolute()
                    .left(at.x - px(8.))
                    .top(at.y - px(8.))
                    .size(px(16.))
                    .cursor(CursorStyle::OpenHand)
                    // Without this the line behind it moves too.
                    .occlude()
                    .capture_any_mouse_down(press())
                    .group("lfo-point")
                    .child(ring(4.5).bg(source_color(source)))
                    .child(
                        ring(7.5)
                            .border_1()
                            .border_color(source_color(source))
                            .opacity(0.)
                            .group_hover("lfo-point", |s| s.opacity(1.)),
                    );
                let [time, level] = [1, 2].map(|part| said(params, id(n) + part));
                let point = params.handle(face, grip);
                let point = point.aria_label(t!("Point {n}", n = n + 1));
                picture =
                    picture.child(point.aria_value(t!("Time {time}, Level {level}", time, level)));
            }
        }
        let drawings = button("", false)
            .gap(px(5.))
            .child(t!("Drawings"))
            .child(icon(Icon::TriangleDown, 12., theme::text_dim()));
        let drawings = named(drawings, "lfo-drawings".into(), t!("Drawings")).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |p, _, _, cx| p.open_menu(menus::Of::Drawing(first), None, cx)),
        );
        let ids = [first, speed, first + 2, first + 4, first + 5];
        vec![
            area(width - 90., 10., 102., 24.).child(drawings),
            picture,
            row(params, area(12., 234., width, 90.), &ids),
        ]
    }

    /// A press in the large picture. A drag belongs to the points and lines.
    fn press_lfo(&mut self, source: usize, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let bounds = |live: &Entity<Live>| live.read(cx).bounds(Picture::Large(source));
        let Some(field) = self.live.as_ref().and_then(bounds).map(field_of) else {
            return;
        };
        let first = first_id(source);
        let params = self.parameters.read(cx);
        let set = |id| params.value(id);
        let (mut points, cells) = (points_of(first, set), cells_of(first, set));
        let is_drawn = set(first) as usize == DRAWN;
        let is_near = |point: &LfoPoint| {
            let away = place(field, point.time, point.level) - e.position;
            is_drawn && away.x.abs() <= px(8.) && away.y.abs() <= px(8.)
        };
        // The last one lies on the others.
        let under = points.iter().rposition(is_near);
        self.refused = None;
        match (e.button, under) {
            _ if widgets::wants_menu(e) => match under {
                Some(_) if points.len() == 1 => {
                    self.refused = Some(t!("A drawn LFO needs at least one point."));
                }
                Some(under) => {
                    points.remove(under);
                    self.draw_lfo(source, points, cx);
                }
                None => {}
            },
            (MouseButton::Left, None) if e.click_count == 2 => {
                let at = e.position - field.origin;
                let time = f64::from(at.x / field.size.width) * 100.;
                let level = 100. - f64::from(at.y / field.size.height) * 100.;
                points.push(LfoPoint {
                    number: None,
                    time: snapped(time, cells, field.size.width),
                    level: level.clamp(0., 100.),
                    curve: 0.,
                });
                match points.len() > LFO_POINTS {
                    true => {
                        self.refused = Some(t!(
                            "An LFO can have 16 points. Remove one with a right-click first."
                        ));
                    }
                    false => self.draw_lfo(source, points, cx),
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The end of a gesture on points is a drawing, which Cmd-Z takes back, and not a turn of
    /// knobs, which it leaves alone.
    pub(in crate::effect_panel) fn drawing_done(
        &self,
        edit: &Edit,
        cx: &App,
    ) -> Option<PanelEvent> {
        let Edit::Turn {
            values,
            finished: true,
        } = edit
        else {
            return None;
        };
        self.live.as_ref()?;
        let is_point = |lfo: usize, id| {
            (point_id(lfo_id(lfo), 0)..point_id(lfo_id(lfo), LFO_POINTS)).contains(&id)
        };
        let has_point = |lfo: &usize| values.iter().any(|(id, _)| is_point(*lfo, *id));
        let lfo = (0..TILES - ENVELOPES).find(has_point)?;
        let params = self.parameters.read(cx);
        // Somebody else may have chosen a shape meanwhile, or taken the points away.
        let points = drawn_points(lfo_id(lfo), |id| params.value(id));
        (!points.is_empty()).then_some(PanelEvent::DrawLfo {
            slot: self.data.slot,
            lfo,
            points,
            // Only then the shape itself turns, too.
            from_menu: values.iter().any(|(id, _)| *id == lfo_id(lfo)),
        })
    }

    pub(super) fn draw_lfo(&self, source: usize, points: Vec<LfoPoint>, cx: &mut Context<Self>) {
        cx.emit(PanelEvent::DrawLfo {
            slot: self.data.slot,
            lfo: source - ENVELOPES,
            points,
            from_menu: false,
        });
    }
}

impl Live {
    /// The height of an LFO at a phase from 0 to 1, in percent.
    fn lfo_level(&self, source: usize, points: &Points, phase: f64) -> f64 {
        let shape = self.set(first_id(source)) as usize;
        100. * lfo_value(shape, points, phase, self.random(source))
    }

    /// What Random has drawn for the cycle in which the newest note is, from 0 to 1.
    fn random(&self, source: usize) -> f64 {
        let drawn = |view: View| view.random[source - ENVELOPES].into();
        self.view.map_or(UNKNOWN * 0.01, drawn)
    }

    pub(super) fn lfo_line(&self, source: usize, b: Rect) -> Vec<Pos> {
        const STEPS: usize = 256;
        let field = field_of(b);
        let points = Points::new(source - ENVELOPES, |id| self.set(id));
        // On both sides of a jump there is a point, so that it stands upright.
        const SIDE: f64 = 1e-6;
        let first = first_id(source);
        let jumps = points_of(first, |id| self.set(id)).into_iter();
        let jumps = jumps.flat_map(|point| [point.time * 0.01 - SIDE, point.time * 0.01]);
        let mut times: Vec<_> = (0..STEPS).map(|n| n as f64 / STEPS as f64).collect();
        // At its end a cycle would begin again.
        times.push(1. - SIDE);
        times.extend(jumps.filter(|time| (0. ..1.).contains(time)));
        times.sort_by(f64::total_cmp);
        let at = |time| place(field, 100. * time, self.lfo_level(source, &points, time));
        times.into_iter().map(at).collect()
    }

    pub(super) fn lfo(&mut self, picture: Picture, source: usize, b: Rect, w: &mut Window) {
        let first = first_id(source);
        let field = field_of(b);
        if matches!(picture, Picture::Large(_)) {
            let cells = cells_of(first, |id| self.set(id));
            for n in 0..=cells {
                let x = field.left() + field.size.width * (n as f32 / cells as f32);
                let strong = if n % 4 == 0 { 0.9 } else { 0.45 };
                let color = theme::divider().opacity(strong);
                widgets::editor_paint::vertical(w, x, field.top(), field.bottom(), color);
            }
        }
        let mut set = vec![self.set(first)];
        match set[0] as usize {
            DRAWN => set.extend((first + 10..first + 74).map(|id| self.set(id))),
            RANDOM => set.push(self.random(source)),
            _ => {}
        }
        self.keep((picture, false), b, set, w, |live| {
            surface_and_line(&live.lfo_line(source, b), b, source_color(source))
        });
        if let Some(at) = self.lfo_dot(source, b) {
            dot(
                w,
                at,
                if b.size.height < px(60.) { 2.5 } else { 4. },
                theme::text(),
            );
        }
    }

    /// Where the newest note is.
    pub(super) fn lfo_dot(&self, source: usize, b: Rect) -> Option<Pos> {
        let phase = f64::from(self.view?.lfos[source - ENVELOPES]);
        let points = Points::new(source - ENVELOPES, |id| self.set(id));
        let level = self.lfo_level(source, &points, phase);
        Some(place(field_of(b), 100. * phase, level))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(points: &[LfoPoint], phase: f64) -> f64 {
        let knob = |id: u16| {
            let (point, part) = ((id - 4410) / 4, (id - 4410) % 4);
            let point = points.get(point as usize);
            point.map_or(0., |p| [1., p.time, p.level, p.curve][part as usize])
        };
        lfo_value(DRAWN, &Points::new(0, knob), phase, 0.)
    }

    #[test]
    fn a_shape_from_the_menu_stays_the_same_as_points() {
        for shape in 0..=RANDOM {
            let points = from_menu(shape);
            for n in 0..200 {
                let phase = (n as f64 + 0.5) / 200.;
                let ready = lfo_value(shape, &Points::default(), phase, UNKNOWN * 0.01);
                let drawn = value(&points, phase);
                assert!((ready - drawn).abs() < 0.03, "{shape} {phase}");
            }
        }
    }

    #[test]
    fn each_drawing_has_its_points() {
        let counts = [4, 8, 16, 2, 2, 8, 8];
        for (n, count) in counts.into_iter().enumerate() {
            let points = drawing(n);
            assert_eq!(points.len(), count);
            // Two at one time could change places, because their numbers are drawn.
            assert!(points.is_sorted_by(|a, b| a.time < b.time), "{n}");
            assert!(points.iter().all(|p| (0. ..=100.).contains(&p.time)));
        }
        assert_eq!(value(&drawing(0), 0.3), 0.5);
        assert!(value(&drawing(3), 0.5) < 0.4 && value(&drawing(4), 0.5) < 0.4);
    }

    #[test]
    fn the_grid_follows_the_note() {
        let notes = parameter(4403).items().unwrap();
        let cells = |note: &str| cells(Some(notes.iter().position(|it| *it == note).unwrap()));
        let all = ["1/16", "1/4", "1/4 D", "1/2", "1/1", "2 Bars", "4 Bars"];
        assert_eq!(all.map(cells), [4, 4, 6, 8, 16, 8, 16], "{notes:?}");
    }
}

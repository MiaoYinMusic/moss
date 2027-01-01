//! What a hand pulls in the landscape. What is under it at the press stays under it, because each
//! grip finds the numbers that put the picture there.

use super::room::{DRY_X, EDGE, End, RIDGES, Room, early_ms, early_x};
use super::space::{CutAxis, FLOOR, beyond};
use super::*;
use look::{Way, grip_at};
use parts::tags::{Name, Side, names};
use pull::Pull;
use std::cell::OnceCell;

/// The number that lets this frequency ring so long, or the nearer end of its range. The time only
/// rises or only falls with each of Decay, Damping and Low Decay, whatever the others do to it.
pub(super) fn solve(numbers: &Numbers, id: u16, hertz: f64, seconds: f64) -> f64 {
    let mut trial = numbers.clone();
    let mut time = |value| {
        trial.values.insert(id, value);
        trial.seconds(hertz)
    };
    let (mut short, mut long) = ends(id);
    if seconds <= time(short) {
        return short;
    }
    if seconds >= time(long) {
        return long;
    }
    for _ in 0..34 {
        let middle = (short + long) / 2.;
        if time(middle) < seconds {
            short = middle;
        } else {
            long = middle;
        }
    }
    (short + long) / 2.
}

/// The ends of the range of a number: the one with the shortest and the one with the longest tail.
fn ends(id: u16) -> (f64, f64) {
    let p = &Effect::Reverb.parameters()[usize::from(id)];
    let (least, most) = (p.from_unit(0.), p.from_unit(1.));
    if id == DAMPING {
        (most, least)
    } else {
        (least, most)
    }
}

/// Whether with this value no frequency rings beyond the edge, with the scale of the press.
fn fits(room: &Room, numbers: &Numbers, id: u16, value: f64, speed: f64) -> bool {
    let mut numbers = numbers.clone();
    numbers.values.insert(id, value);
    let depths = (0..RIDGES).map(|n| n as f64 / (RIDGES - 1) as f64);
    let mut all = depths.map(space::hertz).chain(numbers.corners());
    all.all(|hertz| room.x(space::depth(hertz), numbers.seconds(hertz), speed) <= EDGE)
}

/// Where the grip of this number is when the first frequency rings up to the edge.
fn limit(room: &Room, numbers: &Numbers, id: u16, hertz: f64, speed: f64) -> f64 {
    let (mut near, mut far) = ends(id);
    for _ in 0..22 {
        let middle = (near + far) / 2.;
        if fits(room, numbers, id, middle, speed) {
            near = middle;
        } else {
            far = middle;
        }
    }
    let mut numbers = numbers.clone();
    numbers.values.insert(id, near);
    room.x(space::depth(hertz), numbers.seconds(hertz), speed)
}

/// The numbers for a grip on the rim that a hand has pulled to a place in the stage: the one that
/// says how long, and with it the frequency, if the grip goes up and down, too.
pub(super) fn end_of_tail(
    room: Rc<Room>,
    speed: f64,
    id: u16,
    end: End,
    moves: Option<u16>,
) -> impl Fn(Pos) -> Vec<(u16, f64)> {
    let at_press = OnceCell::new();
    move |at: Pos| {
        let mut numbers = room.numbers.clone();
        let mut hertz = space::hertz(end.depth);
        // Where the picture is full, once for each pull.
        let mut edge = *at_press.get_or_init(|| limit(&room, &numbers, id, hertz, speed));
        let x = f64::from(f32::from(at.x));
        if let Some(frequency) = moves {
            let p = &Effect::Reverb.parameters()[usize::from(frequency)];
            hertz = p.clamp(CutAxis::hz(f64::from(f32::from(at.y))));
            numbers.values.insert(frequency, hertz);
            if x > edge {
                // There can be more room at this frequency.
                edge = edge.max(limit(&room, &numbers, id, hertz, speed));
            }
        }
        let start = room.x(space::depth(hertz), 0., speed);
        let seconds = (beyond(x, edge, start) - start) / speed;
        let long = (id, solve(&numbers, id, hertz, seconds.max(0.)));
        let moved = moves.map(|frequency| (frequency, hertz));
        [long].into_iter().chain(moved).collect()
    }
}

/// The milliseconds, or with Sync the nearest note.
fn before_the_tail(room: Rc<Room>, id: u16) -> impl Fn(Pos) -> Vec<(u16, f64)> {
    let notes = OnceCell::new();
    move |at: Pos| {
        let x = f64::from(f32::from(at.x));
        if id == PRE_DELAY {
            return vec![(id, early_ms(x.max(DRY_X)))];
        }
        let place = |note: usize| {
            let mut numbers = room.numbers.clone();
            numbers.values.insert(NOTE, note as f64);
            early_x(numbers.echoes().pre_ms)
        };
        let count = || {
            Effect::Reverb.parameters()[usize::from(NOTE)]
                .items()
                .map_or(0, <[_]>::len)
        };
        let notes = notes.get_or_init(|| (0..count()).map(place).collect::<Vec<_>>());
        let way = |note: &f64| (note - x).abs();
        let nearest = (0..)
            .zip(notes)
            .min_by(|(_, a), (_, b)| way(a).total_cmp(&way(b)));
        nearest
            .into_iter()
            .map(|(note, _): (u8, _)| (id, f64::from(note)))
            .collect()
    }
}

/// The landscape in strips of ten points, for the names to stand clear of.
fn strips(room: &Room, speed: f64) -> Vec<Rect> {
    let strip = |n: u8| {
        let top = 40. + 10. * f32::from(n);
        let right = room.right_end([top, top + 10.], speed);
        let left = DRY_X as f32;
        live::bounds((left, top, right - left, 10.))
    };
    (0..15).map(strip).collect()
}

/// `stage` is that of the layout.
pub(super) fn grips(panel: &Panel, stage: Frame, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (_, live) = panel.family.as_ref().expect("a family window");
    let shown = live.read(cx).shown();
    let own: &Reverb = panel.own(cx);
    let Scene {
        heard, set, speed, ..
    } = own.scene(&shown);

    // A sound that Freeze holds has no end.
    let is_held = own.sounding.held.is_some();
    let corners = [
        ("low-decay", LOW_DECAY, Some(LOW_DECAY_HZ)),
        ("decay", DECAY, None),
        ("high-decay", DAMPING, Some(DAMPING_HZ)),
    ];
    let taken = strips(&heard, speed);
    let mut rim_names = Vec::new();
    let mut rim = Vec::new();
    let corners = corners.into_iter().zip(set.corners);
    for ((key, id, moves), end) in corners.filter(|_| !is_held) {
        let (x, y) = set.end(end, speed);
        let at = point(px(x), px(y));
        let ids: Vec<_> = [id].into_iter().chain(moves).collect();
        rim_names.push(beside(params, at, &ids, &taken));
        let way = if moves.is_some() {
            Way::Both
        } else {
            Way::Across
        };
        let value = end_of_tail(set.clone(), speed, id, end, moves);
        rim.push(grip_at(
            params,
            at,
            way,
            Pull::to(key.into(), ids, at, value),
        ));
    }

    let is_synced = params.value(SYNC) != 0.;
    let id = if is_synced { NOTE } else { PRE_DELAY };
    let at = point(px(early_x(set.echoes.pre_ms) as f32), px(FLOOR));
    let mut name = look::name(params, at, &[id]);
    if is_synced {
        name.says.push((ms(set.echoes.pre_ms), String::new()));
    }
    // Before the 0 of the ruler, as far to the right as there is room.
    let right = heard.start.min(set.start) as f32 - 16.;
    let name = area(6., 189., right - 6., 16.)
        .flex()
        .items_center()
        .justify_end()
        .gap(px(5.))
        .children(name.texts());
    let pull = Pull::to("pre-delay".into(), vec![id], at, before_the_tail(set, id));

    parts::placed(stage)
        .child(names(rim_names, taken).absolute().inset_0().size_full())
        .child(name)
        .child(CUTS.grips(params))
        .child(grip_at(params, at, Way::Across, pull))
        .children(rim)
}

/// The name of a grip on the rim, at its height behind the landscape.
fn beside(params: &Parameters, at: Pos, ids: &[u16], taken: &[Rect]) -> Name {
    let mut name = look::name(params, at, ids);
    // The frequency only while one moves it: it stands on a card, too.
    let hertz: Vec<_> = name.says.drain(1..).collect();
    if name.is_held {
        name.says
            .extend(hertz.into_iter().map(|(_, value)| (value, String::new())));
    }
    let half = px(8.);
    let is_level = |strip: &&Rect| strip.top() < at.y + half && strip.bottom() > at.y - half;
    let right = taken.iter().filter(is_level).map(Rect::right);
    let x = right.fold(at.x + px(9.), Pixels::max) + px(5.);
    let room = live::bounds((DRY_X as f32, 60., 791. - DRY_X as f32, 122.));
    // A curve can make the tail as long as the whole picture.
    name.side(Side::At(point(x, at.y))).within(room).needed()
}

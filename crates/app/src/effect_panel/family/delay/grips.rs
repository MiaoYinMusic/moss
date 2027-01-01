//! What a hand pulls between the walls. What is under it at the press stays under it, because each
//! grip finds the number that puts the picture there.

use super::space::beyond;
use super::walls::{EDGE, Outline, Own, REST, START, View, Walls};
use super::*;
use look::{Way, grip_at};
use parts::tags::{Name, Side, names};
use pull::Pull;

/// How near two grips can be to each other.
const APART: f32 = 24.;

/// A number that says how loud an echo is, and that a hand pulls at the top of its wall.
#[derive(Clone)]
pub(super) struct Loudness {
    outline: Outline,
    floor: f64,
    /// The number with which the echo is at −60 dB, and so on the floor. It is infinite if the
    /// echo is silent with every number.
    least: f64,
    /// The level grows with this power of the number.
    passes: f64,
    /// From the floor down to 0, in points.
    below: f64,
}

impl Loudness {
    /// Where the number puts the top of the wall, also below the floor and above full level, where
    /// the wall does not go.
    pub fn y(&self, value: f64) -> f64 {
        if value < self.least {
            return self.floor + self.below * (1. - value / self.least);
        }
        let gain_db = 20. * self.passes * (value / self.least).log10() - 60.;
        self.floor - self.outline.rise(gain_db)
    }

    /// The number that puts it there. `None` if nothing is to be heard of any.
    pub fn value(&self, y: f64) -> Option<f64> {
        if self.least.is_infinite() {
            return None;
        }
        let rise = self.floor - y;
        if rise <= 0. {
            return Some(self.least * (1. + rise / self.below).max(0.));
        }
        let gain_db = self.outline.level_at(rise);
        Some(self.least * 10_f64.powf((gain_db + 60.) / (20. * self.passes)))
    }
}

/// The echo whose top turns Feedback, as its side and how often it has come through: a late one of
/// the left side that one sees, with room below it. Without Feedback it is the place where the
/// first echo comes back. It is chosen `at_press`, so that it does not change under the hand.
pub(super) fn carrier(at_press: &Walls, now: &Walls, view: View) -> (usize, usize) {
    let is_silent = at_press.value(FEEDBACK) == 0.;
    if is_silent && now.is_ping_pong() {
        return (1, 1);
    }
    let (_, each) = now.round(0);
    let seen = at_press.own[0].iter().filter(|own| view.x(own.ms) <= EDGE);
    let wanted = match is_silent {
        true => 1,
        false => (0.65 * seen.count().saturating_sub(1) as f64).round() as usize,
    };
    // While a hand pulls a time, the echo can leave the stage.
    let most = EDGE - 7. - view.lean(now) / 2.;
    let has_room = |rounds: &usize| view.x(now.after(0, rounds * each).ms) <= most;
    (0, each * (1..=wanted).rev().find(has_room).unwrap_or(1))
}

/// An echo after so many passes, and how loud a number that it grows with lets it be.
fn loudness(walls: &Walls, view: View, side: usize, own: &Own, least: f64, below: f64) -> Loudness {
    Loudness {
        outline: view.outline(view.lean(walls), [own.low_hz, own.high_hz]),
        floor: view.floor(side),
        least,
        passes: own.passes.max(1) as f64,
        below,
    }
}

pub(super) fn wet(walls: &Walls, view: View) -> Loudness {
    let least = 10. / (walls.value(INPUT) * walls.share());
    loudness(walls, view, 0, &walls.after(0, 0), least, 12.)
}

pub(super) fn feedback(walls: &Walls, view: View, (side, passes): (usize, usize)) -> Loudness {
    let first_db = walls.first_db();
    let least = match first_db > -60. {
        true => 100. * 10_f64.powf((-60. - first_db) / (20. * passes as f64)),
        false => f64::INFINITY,
    };
    loudness(walls, view, side, &walls.after(side, passes), least, 24.)
}

/// The time of a side for a place on the ruler of the press, and with Sync the nearest note.
fn time(walls: Rc<Walls>, view: View, side: usize, id: u16) -> impl Fn(Pos) -> Vec<(u16, f64)> {
    let start = walls.first()[side] - walls.times[side];
    let zero = view.x(start);
    move |at: Pos| {
        let x = beyond(f64::from(f32::from(at.x)), REST, zero);
        let wanted = ((x - zero) / view.speed).max(0.);
        let p = &Effect::Delay.parameters()[usize::from(id)];
        let value = match p.items() {
            Some(items) => {
                let away =
                    |note: &u8| (walls.times_with(id, f64::from(*note))[side] - wanted).abs();
                let notes = 0..items.len() as u8;
                let nearest = notes.min_by(|a, b| away(a).total_cmp(&away(b)));
                nearest.map_or(p.default, f64::from)
            }
            // L/R Offset takes a part of it away.
            None => {
                let longest = p.from_unit(1.);
                let time = wanted * longest / walls.times_with(id, longest)[side];
                // Less than a tenth of a point away, so that two sides can get the same time again.
                let parts = 10_f64.powf((10. * view.speed).log10().ceil());
                (time * parts).round() / parts
            }
        };
        vec![(id, value)]
    }
}

fn loud(loudness: Loudness, id: u16, now: f64) -> impl Fn(Pos) -> Vec<(u16, f64)> {
    move |at: Pos| {
        let value = loudness.value(f64::from(f32::from(at.y)));
        vec![(id, value.unwrap_or(now))]
    }
}

/// Clear of each of the others if it lies on one. It gives way across its own pull, so that it
/// still is where its number puts it.
fn clear_of(mut at: Pos, way: Way, others: &[Place]) -> Pos {
    for Place { at: other, .. } in others {
        let (x, y) = ((at.x - other.x).abs(), (at.y - other.y).abs());
        match way {
            _ if x + y >= px(APART) => {}
            Way::Across => at.y = other.y + x - px(APART),
            _ => at.x = other.x - y + px(APART),
        }
    }
    at
}

/// A grip, from the corner of the stage.
pub(super) struct Place {
    pub key: &'static str,
    pub id: u16,
    pub at: Pos,
    /// Where its number puts it. It is drawn beside that if another grip is there, and on the stage
    /// if the wall cannot be so high or so low.
    home: Pos,
    /// A time has none.
    loudness: Option<Loudness>,
}

/// The ends of the times on the floor, and the tops of the two echoes. A loop that Freeze holds is
/// made already, so only Wet has a grip there.
pub(super) fn places(scene: &Scene) -> Vec<Place> {
    let Scene { set, view, .. } = scene;
    let mut all = Vec::<Place>::new();
    let times = match (set.is_held, set.value(DUAL) != 0.) {
        (true, _) => 0,
        (_, false) => 1,
        (_, true) => 2,
    };
    for side in 0..times {
        let x = view.x(set.first()[side]) as f32;
        let home = point(px(x), px(view.floor(side) as f32));
        all.push(Place {
            key: ["time", "right-time"][side],
            id: TIMES[side][usize::from(!set.is_synced())],
            at: clear_of(home, Way::Across, &all),
            home,
            loudness: None,
        });
    }
    let at_press = scene.before.as_ref().unwrap_or(set);
    let late = carrier(at_press, set, *view);
    for (key, id, (side, passes), loudness) in [
        ("wet", WET, (0, 0), wet(set, *view)),
        ("feedback", FEEDBACK, late, feedback(set, *view, late)),
    ] {
        if id == FEEDBACK && set.is_held {
            continue;
        }
        let own = set.after(side, passes);
        let ((x, y), _) = pictures::crest(&own, side, set, *view);
        let x = px(x.min(EDGE as f32 - 7.));
        let home = loudness.y(set.value(id)).clamp(-1e4, 1e4) as f32;
        all.push(Place {
            key,
            id,
            at: clear_of(point(x, px(y)), Way::Up, &all),
            home: point(x, px(home)),
            loudness: Some(loudness),
        });
    }
    all
}

/// About as wide as this is drawn beside a grip.
fn about_wide(name: &Name) -> f32 {
    let wide = |letter: char| if letter.is_ascii() { 5.9 } else { 11. };
    let texts = name.says.iter().flat_map(|(name, value)| [name, value]);
    texts.flat_map(|text| text.chars()).map(wide).sum::<f32>() + 14.
}

/// The numbers for a place of the hand.
type Value = Box<dyn Fn(Pos) -> Vec<(u16, f64)>>;

/// `stage` is that of the layout.
pub(super) fn grips(panel: &Panel, stage: Frame, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (_, live) = panel.family.as_ref().expect("a family window");
    let shown = live.read(cx).shown();
    let own: &Delay = panel.own(cx);
    let scene = own.scene(&shown);
    let (set, view) = (&scene.set, scene.view);
    let start = START as f32;

    let mut tags = Vec::new();
    let mut all = Vec::new();
    for place in places(&scene) {
        let Place { key, id, at, .. } = place;
        let name = look::name(params, at, &[id]);
        let (side, left, way, value): (_, _, _, Value) = match place.loudness {
            Some(loudness) => {
                let beside = Side::At(at + point(px(12.), px(-16.)));
                let value = loud(loudness, id, set.value(id));
                (beside, start + 6., Way::Up, Box::new(value))
            }
            // The names of the times stand where no echo is: between the dry sound and the grip,
            // or before the dry sound.
            None => {
                let has_room = at.x - px(start) > px(about_wide(&name) + 11.);
                let end = match has_room {
                    true => at - point(px(9.), px(12.)),
                    false => point(px(start - 6.), at.y),
                };
                let side = usize::from(TIMES[1].contains(&id));
                let value = time(set.clone(), view, side, id);
                (Side::EndsAt(end), CUT_WORDS, Way::Across, Box::new(value))
            }
        };
        let room = live::bounds((left, 39., 790. - left, 151.));
        tags.push(name.side(side).within(room).needed());
        let pull = Pull::to(key.into(), vec![id], place.home, value);
        all.push(grip_at(params, at, way, pull));
    }

    let taken = taken(&scene.heard, view, shown.heard[&DRY]);
    parts::placed(stage)
        .child(names(tags, taken).absolute().inset_0().size_full())
        .child(CUTS.grips(params))
        .children(all)
}

/// Behind it stand the words of the axis of the cuts.
const CUT_WORDS: f32 = 78.;

/// What no name covers: the walls, the lines over them, the dry sound and the words beside it.
fn taken(walls: &Walls, view: View, dry: f64) -> Vec<Rect> {
    let mut all = Vec::new();
    for &side in view.sides(walls) {
        let floor = view.floor(side) as f32;
        let echoes = walls.echoes.iter().filter(|echo| echo.side == side);
        let echoes = echoes.filter(|echo| view.x(echo.ms) <= EDGE);
        all.extend(echoes.map(|echo| {
            let lean = view.lean(walls);
            let outline = view.outline(lean, [echo.low_hz, echo.high_hz]);
            let (_, high) = outline.top(echo.gain_db);
            let wide = lean + echo.blur_ms * view.speed;
            live::bounds((
                view.x(echo.ms) as f32,
                floor - high as f32,
                wide as f32,
                high as f32,
            ))
        }));
        let tops = pictures::tops(side, walls, view);
        all.extend(tops.windows(2).map(|ends| {
            let [(x, y), (end, other)] = [ends[0], ends[1]];
            live::bounds((x, y.min(other) - 1., end - x, (y - other).abs() + 2.))
        }));
        let high = pictures::dry_height(dry, view) as f32;
        if high > 0. {
            all.push(live::bounds((START as f32 - 2., floor - high, 4., high)));
        }
    }
    if walls.is_held {
        // The word that says so.
        all.push(live::bounds((711., 41., 72., 24.)));
    }
    let words = words(walls, view, dry).into_iter();
    all.extend(words.map(|(frame, _)| live::bounds(frame)));
    all
}

/// The names of the lanes and of the dry sound, from the corner of the stage.
pub(super) fn words(walls: &Walls, view: View, dry: f64) -> Vec<(Frame, Div)> {
    // Clear of an echo that comes at once.
    let x = (START.min(view.x(walls.times[0]) - 24.)) as f32;
    let ink = |color| gpui::rgb(color);
    let high = view.floor(0) as f32 - pictures::dry_height(dry, view) as f32 - 9.;
    let name = space::word(t!("Dry").into()).text_center();
    let name = (
        (x - 30., high - 8., 60., 16.),
        name.text_color(ink(look::INK)),
    );
    let split = view.split as f32;
    let left = x - 30. + 6. * split;
    let away = 6. * (1.5 - 2. * split).clamp(0., 1.);
    let side = |side: usize, says: &str, x: f32| {
        let y = (view.floor(side) - view.height()) as f32 - 1. + 2. * split;
        let name = space::word(says.to_owned()).text_center();
        ((x - 12., y - 8., 24., 16.), name.text_color(ink(look::DIM)))
    };
    let sides = [side(0, "L", left - away), side(1, "R", left + away)];
    sides
        .into_iter()
        .chain((dry > 0.).then_some(name))
        .collect()
}

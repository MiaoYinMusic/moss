//! The window of the Delay. Each echo is a wall that stands at its time, and one pulls the time and
//! the line that falls over them.

use super::*;
use crate::widgets::icons::Icon;
use crate::widgets::parameters::{Lines, ms, name_of, value_of};
use live::{Picture, Wants};
use look::{Ring::*, Share, Slot};
use moss_effects::{delay_echoes, delay_times};
use moss_project_model::{TICKS_PER_QUARTER, Ticks};
use parts::Frame;
use parts::says::{say_off, say_short};
use sketch::{Ink, Sketch};
use sounding::{QUIET_WHILE_HELD, Sounding};
use std::cell::RefCell;
use std::rc::Rc;
use walls::{View, Walls};

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
mod grips;
mod pictures;
mod sounding;
#[cfg(test)]
mod sounding_tests;
#[cfg(test)]
mod tests;
mod walls;

#[cfg(any(test, all(feature = "offscreen", feature = "capture")))]
pub(super) const DENSE_PRESET: &str = "Dub Echo";

const SYNC: u16 = 0;
const NOTE: u16 = 1;
const TIME: u16 = 2;
const FEEDBACK: u16 = 3;
const PING_PONG: u16 = 4;
/// Above 0 the left side comes earlier, and below it the right one.
const OFFSET: u16 = 5;
const LOW_CUT: u16 = 6;
const HIGH_CUT: u16 = 7;
const MODULATION: u16 = 8;
const TIME_CHANGE: u16 = 9;
const DRY: u16 = 10;
const WET: u16 = 11;
const CHARACTER: u16 = 12;
const DRIVE: u16 = 13;
const RATE: u16 = 14;
const DIFFUSION: u16 = 15;
const DUAL: u16 = 16;
const RIGHT_NOTE: u16 = 17;
const RIGHT_TIME: u16 = 18;
const WIDTH: u16 = 20;
const INPUT: u16 = 21;
const FREEZE: u16 = 22;
const DUCKING: u16 = 23;
const DUCKING_RELEASE: u16 = 24;

/// What says the time of each side, with Sync and without.
const TIMES: [[u16; 2]; 2] = [[NOTE, TIME], [RIGHT_NOTE, RIGHT_TIME]];

/// In the list of `CHARACTER`, behind Digital.
const TAPE: f64 = 1.;
const ANALOG: f64 = 2.;

/// The scales of the stage: how many milliseconds are on the ruler, and one lane or two.
const SPAN: &str = "span";
const LANES: &str = "lanes";

const CUTS: space::CutAxis = space::CutAxis {
    ids: [LOW_CUT, HIGH_CUT],
};

/// A name such as "Guitar Ambient" gets all the room up to the level.
const LAYOUT: Layout = Layout::EFFECT.with_preset_width(330.);

pub(in crate::effect_panel) const DELAY: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |panel| space::is_on_a_bus(&panel.data, DRY).then(space::from_the_track),
    stage,
    cards,
    notes,
    live: || Box::new(Delay::default()),
    sketch,
    own: None,
};

/// Before the first news nobody has said how fast the song is.
fn tempo(song: Song) -> f64 {
    if song.bpm > 0. { song.bpm } else { 120. }
}

/// The echoes, those of the left side up and those of the right one down. As far to the right as
/// the root of their time, so that a slap and a cloud have a place in one list.
fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let middle = height / 2.;
    let echoes = delay_echoes(&|id| values[&id], tempo(Song::default()));
    echoes.iter().fold(Sketch::default(), |sketch, echo| {
        let x = 1. + (width - 2.) * (echo.ms / 20_000.).sqrt().min(1.) as f32;
        let up = (middle - 1.) * (1. + echo.gain_db / 60.).clamp(0., 1.) as f32;
        let end = if echo.side == 0 {
            middle - up
        } else {
            middle + up
        };
        sketch.line(vec![(x, middle), (x, end)], 1.25, Ink::Front)
    })
}

/// The numbers of the cards whose field has no room for all digits beside the name.
const SHORT: [u16; 4] = [LOW_CUT, HIGH_CUT, MODULATION, WIDTH];

/// The side that comes earlier, and by how much.
fn say_offset(note: &mut Note, value: f64) {
    let p = &Effect::Delay.parameters()[usize::from(OFFSET)];
    let side = match value {
        0. => "",
        value if value > 0. => "L ",
        _ => "R ",
    };
    let size = value.abs();
    say_short(note, p, size);
    let says = note.says.take().unwrap_or_else(|| value_of(p, size));
    note.says = Some(format!("{side}{says}"));
    if let Some(tip) = &mut note.tip {
        *tip = format!("{} {side}{}", name_of(p), value_of(p, size));
    }
    note.typed = Some(Rc::new(|text| {
        let text = text.trim();
        let side = text.chars().next()?.to_ascii_uppercase();
        let way = match side {
            'L' => 1.,
            'R' => -1.,
            _ => return None,
        };
        Some(way * p.parse_unclamped(&text[1..])?)
    }));
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let mut notes = BTreeMap::<u16, Note>::new();
    let p = |id| Effect::Delay.parameter(id).expect("a number of the Delay");

    for (side, ids) in TIMES.into_iter().enumerate() {
        let [note, _] = ids;
        // Also while Dual is off: one can set it before.
        let value = |id| {
            if id == DUAL {
                side as f64
            } else {
                shown.values[&id]
            }
        };
        let time = delay_times(&value, tempo(shown.song))[side];
        let says = notes.entry(note).or_default();
        says.whole_name = Some([t!("Time"), t!("Right Time")][side]);
        says.also = Some(ms(time));
        // T, plain and D below each other.
        says.lines = Lines::Grid(3);
    }
    // From 10 dB on this one has no room either.
    let ducking = (shown.values[&DUCKING] >= 10.).then_some(DUCKING);
    for id in SHORT.into_iter().chain(ducking) {
        say_short(notes.entry(id).or_default(), p(id), shown.values[&id]);
    }
    say_offset(notes.entry(OFFSET).or_default(), shown.values[&OFFSET]);
    for (id, off) in [
        (LOW_CUT, 20.),
        (HIGH_CUT, 20_000.),
        (DUCKING, 0.),
        (DRIVE, 0.),
    ] {
        // Tape and Analog bend the sound a little without Drive, too.
        if id != DRIVE || shown.values[&CHARACTER] == 0. {
            say_off(notes.entry(id).or_default(), off, shown.values[&id]);
        }
    }
    notes.entry(RATE).or_default().whole_name = Some(t!("Modulation Rate"));
    notes.entry(DUCKING_RELEASE).or_default().name = Some(t!("Release"));

    let is_zero = |id| shown.heard.get(&id) == Some(&0.);
    let machine = shown.heard[&CHARACTER];
    let mut quiet = |id, why| notes.entry(id).or_default().quiet = Some(why);
    if is_zero(DUAL) {
        for id in TIMES[1] {
            quiet(id, t!("Works with Dual"));
        }
    }
    if machine == TAPE || machine == ANALOG {
        quiet(TIME_CHANGE, t!("Tape and Analog always glide"));
    }
    // A tape always sways a little.
    if is_zero(MODULATION) && machine != TAPE {
        quiet(RATE, t!("Works with Modulation"));
    }
    if is_zero(DRY) && space::is_on_a_bus(shown.data, DRY) {
        quiet(DRY, space::from_the_track());
    }
    if is_zero(DUCKING) {
        quiet(DUCKING_RELEASE, t!("Works with Ducking"));
    }
    if shown.meters.held {
        let held = t!("No effect while the sound is held");
        for id in QUIET_WHILE_HELD {
            quiet(id, held);
        }
    }
    notes
}

/// Ping-Pong and Freeze, as wide as their longest words.
const CHOICES: [f32; 2] = [89., 80.];

/// The line before them.
fn before_the_choices(layout: Layout) -> f32 {
    let (x, _, w, _) = layout.stage_end();
    x + w - CHOICES.iter().sum::<f32>() - 25.
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (_, y, ..) = layout.stage_end();
    let x = before_the_choices(layout);
    let [sides, hold] = CHOICES;
    let ping_pong = look::switch(params, PING_PONG, n!("Ping-Pong"));
    let freeze = look::switch_with(params, FREEZE, Some(Icon::Freeze), n!("Freeze"));
    div()
        .child(area(x, y + 7., 1., 16.).child(look::divider().size_full()))
        .child(area(x + 13., y + 3., sides, 24.).child(ping_pong.w_full()))
        .child(area(x + 25. + sides, y + 3., hold, 24.).child(freeze.w_full()))
        .child(grips::grips(panel, layout.stage(), cx))
}

/// Character, the one without a name, and Ducking.
fn card_frames(layout: Layout) -> [Frame; 3] {
    Layout::split(layout.cards(), Some([184., 431., 165.]))
}

/// The small picture on the first of them.
fn small_picture(layout: Layout) -> Frame {
    let [(x, y, w, _), ..] = card_frames(layout);
    (x + w - 104., y + 9., 95., 26.)
}

/// How deep the echoes step back, in the last seconds.
fn strip(layout: Layout) -> Frame {
    let [_, _, (x, y, w, _)] = card_frames(layout);
    (x + 9., y + 26., w - 18., 11.)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let free = usize::from(params.value(SYNC) == 0.);
    let [left, right] = TIMES.map(|ids| ids[free]);
    // So wide that the ring keeps its distance with each word.
    let beside = |id, name| look::switch(params, id, name).w(px(44.)).px_0();
    let dials = [
        Slot::new(left, Large)
            .wide(148.)
            .ring_left(25.)
            .beside(beside(SYNC, n!("Sync"))),
        Slot::new(right, Middle)
            .wide(126.)
            .ring_left(24.)
            .beside(beside(DUAL, n!("Dual"))),
        Slot::new(FEEDBACK, Large).wide(112.),
        Slot::new(DRIVE, Small).wide(77.),
        Slot::new(DIFFUSION, Small).wide(85.),
        Slot::new(INPUT, Small).wide(78.),
        Slot::new(DRY, Middle).wide(85.),
        Slot::new(WET, Middle).wide(85.),
    ];
    let share = |id, width, has_name| Share {
        id,
        width,
        has_name,
    };
    let number = |id, x, y, w| {
        let whole = [share(id, w, true)];
        area(x, y, w, 24.).child(look::shares(params, whole, 5.))
    };
    let pair = |[first, second]: [Share; 2], x, y| {
        let w = first.width + second.width;
        area(x, y, w, 24.).child(look::shares(params, [first, second], 5.))
    };
    let [character, details, ducking] = card_frames(layout);
    let machine = area(9., 39., 166., 24.).child(look::tabs(params, CHARACTER));
    let heading = |says| {
        let heading = area(9., 9., 80., 24.).flex().items_center();
        heading.child(parts::heading(says))
    };
    let sway = [share(MODULATION, 118., true), share(RATE, 54., false)];
    let duck = [
        share(DUCKING, 44., false),
        share(DUCKING_RELEASE, 103., true),
    ];
    div()
        .child(look::knob_row(
            layout.knobs(),
            n!("Delay"),
            params,
            on,
            dials,
        ))
        .child(
            look::open_card(character, n!("Character"))
                .child(heading(t!("Character")))
                .child(machine),
        )
        .child(
            look::lit_card(details, n!("Details"))
                .child(pair(sway, 9., 9.))
                .child(number(OFFSET, 185., 9., 115.))
                .child(number(LOW_CUT, 304., 9., 118.))
                .child(number(TIME_CHANGE, 9., 39., 172.))
                .child(number(WIDTH, 185., 39., 115.))
                .child(number(HIGH_CUT, 304., 39., 118.)),
        )
        .child(
            look::open_card(ducking, n!("Ducking"))
                .child(
                    area(9., 5., 90., 20.)
                        .flex()
                        .items_center()
                        .child(parts::heading(t!("Ducking"))),
                )
                .child(pair(duck, 9., 39.)),
        )
}

/// Keeps the walls of the last numbers, because the controls and the pictures ask for the same
/// ones.
struct Delay {
    walls: RefCell<Vec<Rc<Walls>>>,
    /// How many quarters a bar of the song has where it stands.
    bar: f64,
    sounding: Sounding,
}

impl Default for Delay {
    fn default() -> Self {
        Self {
            walls: RefCell::default(),
            bar: 4.,
            sounding: Sounding::default(),
        }
    }
}

/// The echoes as one sees them.
struct Scene {
    /// With the curves of the song.
    heard: Rc<Walls>,
    /// Where the knobs are set, and so the grips.
    set: Rc<Walls>,
    /// The ones at the press, while a hand is on a grip.
    before: Option<Rc<Walls>>,
    /// What the falling line is compared with: those, or the ones that are set while a curve is
    /// heard.
    other: Option<Rc<Walls>>,
    view: View,
}

impl Delay {
    fn walls(&self, values: &BTreeMap<u16, f64>, song: Song) -> Rc<Walls> {
        let held = self.sounding.held.as_ref();
        let of_loop = held.map(|held| held.with(values));
        let values = of_loop.as_ref().unwrap_or(values);
        let (make, bpm): (fn(&_, _) -> _, _) = match held {
            Some(held) => (Walls::held, held.bpm),
            None => (Walls::new, tempo(song)),
        };
        let of = Walls::of(values, bpm);
        let mut kept = self.walls.borrow_mut();
        let is_it = |walls: &Rc<Walls>| walls.of == of && walls.is_held == held.is_some();
        let walls = match kept.iter().position(is_it) {
            Some(n) => kept.remove(n),
            None => Rc::new(make(values, bpm)),
        };
        kept.insert(0, walls.clone());
        kept.truncate(4);
        walls
    }

    /// Two sides that get a time each under the hand need a lane each at once. They do not become
    /// one again before it lets go.
    fn splits(&self, shown: &Shown) -> bool {
        let Some(before) = shown.before.map(|values| self.walls(values, shown.song)) else {
            return false;
        };
        let set = self.walls(shown.values, shown.song);
        let is_apart = set.lanes == 2 && set.times != before.times;
        before.lanes == 1 && (is_apart || shown.scale(LANES) > 1.)
    }

    fn scene(&self, shown: &Shown) -> Scene {
        let [heard, set] = [shown.heard, shown.values].map(|it| self.walls(it, shown.song));
        let before = shown.before.map(|values| self.walls(values, shown.song));
        let is_moved = heard.of != set.of;
        let other = before.clone().or_else(|| is_moved.then(|| set.clone()));
        // While a hand pulls a time, the ruler stays until its grip comes to the end.
        let is_left = before.is_some() && shown.held.is_some_and(|id| TIMES[0].contains(&id));
        let reach = |walls: &Walls| {
            let [left, right] = walls.first();
            if is_left { left } else { left.max(right) }
        };
        let span = f64::from(shown.scale(SPAN));
        let span = span.max(reach(&heard)).max(reach(&set));
        Scene {
            view: View::new(span, f64::from(shown.scale(LANES))),
            heard,
            set,
            before,
            other,
        }
    }
}

impl Alive for Delay {
    fn forget(&mut self) {
        self.sounding = Sounding::default();
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let at = news.song.beat * TICKS_PER_QUARTER as f64;
        let bar = news.ask.bars().at(at as Ticks).signature.bar_length();
        let bar = bar as f64 / TICKS_PER_QUARTER as f64;
        let is_other = std::mem::replace(&mut self.bar, bar) != bar;
        // News can leave out what nobody has turned.
        let all = Effect::Delay.parameters().iter();
        let mut heard: BTreeMap<_, _> = all.map(|p| (p.id, p.default)).collect();
        heard.extend(news.heard);
        let news = News {
            heard: &heard,
            ..*news
        };
        let is_caught = self.sounding.catch(&news);
        let walls = self.walls(&heard, news.song);
        Wants {
            pictures: self.sounding.hear(&news, &walls) || is_other || is_caught,
            // A loop has no grips for what it is made of.
            controls: is_caught,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let [heard, set] = [shown.heard, shown.values].map(|it| self.walls(it, shown.song));
        let span = heard.span_ms.max(set.span_ms);
        let lanes = if self.splits(shown) { 2 } else { heard.lanes };
        vec![(SPAN, span as f32), (LANES, lanes.into())]
    }

    fn waits(&self, scale: &'static str, shown: &Shown) -> bool {
        scale != LANES || !self.splits(shown)
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let (stage, on, bar) = (layout.stage(), shown.is_on, self.bar);
        let Scene {
            heard, other, view, ..
        } = self.scene(shown);
        let dry = shown.heard[&DRY];
        let machine = [CHARACTER, DRIVE, MODULATION].map(|id| shown.heard[&id]);
        let is_ducking = shown.heard[&DUCKING] != 0.;
        let seen = [view.speed, view.split];
        let is_held = f64::from(u8::from(heard.is_held));
        let whole = [&heard.of[..], &seen, &[bar, is_held]].concat();
        let old = other.as_ref().map_or(Vec::new(), |it| it.of.clone());
        let ground = heard.clone();
        let echoes = heard.clone();
        let (strip, picture) = (strip(layout), small_picture(layout));
        // What sounds is seen only while the device is on.
        let sounding = on.then_some(&self.sounding);
        let high = pictures::dry_height(dry, view);
        let now = sounding.and_then(|it| it.dry.db());
        let now = now.map_or(0., |db| {
            pictures::dry_height(dry * 10_f64.powf(f64::from(db) / 20.), view)
        });
        let lights = sounding.map_or(Vec::new(), |it| it.lights(&heard));
        let is_lit = lights.iter().any(|light| *light > 0.);
        let lit = is_lit.then(|| (heard.clone(), lights));
        let light = lit.iter().flat_map(|(_, lights)| lights);
        let light = light.map(|light| f64::from(*light));
        let light = light
            .chain(whole.iter().copied().filter(|_| is_lit))
            .collect();
        let sway = shown.heard[&MODULATION];
        let way = sounding.and_then(|it| it.way(shown.heard));
        let way = way.map(|way| if shown.is_still { 0. } else { way });
        let ducked = match sounding.filter(|_| is_ducking) {
            Some(sounding) => sounding.ducked.line(strip.2, strip.3),
            None => Vec::new(),
        };
        vec![
            space::CutAxis::picture(stage, on),
            Picture {
                at: stage,
                of: [
                    &seen[..],
                    &[bar, view.lean(&heard), heard.value(SYNC), tempo(shown.song)],
                ]
                .concat(),
                draw: Box::new(move |b| pictures::drawn(b, &pictures::ground(&ground, view, bar))),
            },
            Picture {
                at: stage,
                of: vec![dry, view.split],
                draw: Box::new(move |b| {
                    let silver = look::signal(on, look::SILVER);
                    pictures::drawn(b, &pictures::dry(high, view, silver))
                }),
            },
            Picture {
                at: stage,
                of: if now > 0. {
                    vec![now, view.split]
                } else {
                    Vec::new()
                },
                draw: Box::new(move |b| {
                    pictures::drawn(b, &pictures::dry(now, view, gpui::rgb(look::INK)))
                }),
            },
            Picture {
                at: stage,
                of: whole.clone(),
                draw: Box::new(move |b| {
                    let taken = pictures::beside(&echoes, view, bar);
                    let walls = pictures::walls(&echoes, view, taken);
                    pictures::drawn(b, &pictures::at_rest(&echoes, view, &walls, on))
                }),
            },
            Picture {
                at: stage,
                of: light,
                draw: Box::new(move |b| {
                    let Some((walls, lights)) = &lit else {
                        return Vec::new();
                    };
                    let all = pictures::walls(walls, view, pictures::beside(walls, view, bar));
                    pictures::drawn(b, &pictures::light(walls, view, &all, lights))
                }),
            },
            Picture {
                at: stage,
                of: [whole, old].concat(),
                draw: Box::new(move |b| {
                    let other = other.as_deref();
                    pictures::drawn(b, &pictures::falling(&heard, other, view, on))
                }),
            },
            Picture {
                at: picture,
                of: machine.into(),
                draw: Box::new(move |b| pictures::character(b, machine, on)),
            },
            Picture {
                at: picture,
                of: way.map_or(Vec::new(), |way| vec![sway, way.into()]),
                draw: Box::new(move |b| {
                    way.map_or(Vec::new(), |way| pictures::sways(b, sway, way))
                }),
            },
            Picture {
                at: strip,
                of: [f64::from(u8::from(is_ducking))]
                    .into_iter()
                    .chain(ducked.iter().flat_map(|&(x, y)| [x, y].map(f64::from)))
                    .collect(),
                draw: Box::new(move |b| {
                    let ground = is_ducking.then(|| look::ground(b)).flatten();
                    let line: Vec<_> = ducked.iter().copied().map(space::place(b)).collect();
                    let line = parts::reduction::strip(&line, b.top(), on, true);
                    ground.into_iter().chain(line).collect()
                }),
            },
        ]
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        let [character, _, ducking] = card_frames(layout);
        vec![character, ducking]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let stage = layout.stage();
        let (x, y, ..) = stage;
        let Scene { heard, view, .. } = self.scene(shown);
        let marks = walls::ruler(&heard, view, self.bar).into_iter();
        let marks = marks.filter(|mark| !mark.says.is_empty()).map(|mark| {
            let word = space::word(mark.says).text_center();
            let word = word.when(mark.is_main, |word| word.text_color(gpui::rgb(look::DIM)));
            let at = view.x(mark.ms) as f32;
            ((x + at - 30., y + 189., 60., 16.), word)
        });
        let words = grips::words(&heard, view, shown.heard[&DRY]).into_iter();
        let words = words.map(|((left, top, w, h), word)| ((x + left, y + top, w, h), word));
        let sounding = shown.is_on.then_some(&self.sounding);
        let level = sounding.and_then(|it| it.level.db()).map(|db| {
            let (left, top, _, high) = layout.stage_end();
            let right = before_the_choices(layout) - 12.;
            let level = space::level(t!("Delay Level"), db, true);
            ((left, top, right - left, high), level.size_full())
        });
        let held = heard.is_held.then(|| space::held(stage, shown.is_on));
        let [.., ducking] = card_frames(layout);
        let reduction = sounding.and_then(|it| space::reduction(ducking, it.reduction));
        space::CutAxis::words(stage)
            .chain(marks)
            .chain(words)
            .chain([level, held, reduction].into_iter().flatten())
            .collect()
    }
}

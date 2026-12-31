//! The window of the Reverb. Its tail is a landscape, and one pulls the end of it.

use super::*;
use crate::widgets::icons::Icon;
use crate::widgets::parameters::{Lines, ms};
use drawing::Shape;
use live::Picture;
use look::{GREEN, Ring::*, Share, Slot, signal};
use moss_effects::{Echoes, Kind, Unit, reverb_echoes};
use parts::Frame;
use room::{Numbers, Room};
use sketch::{Ink, Sketch};
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod grips;
mod pictures;
mod room;
#[cfg(test)]
mod tests;

const TYPE: u16 = 0;
const SIZE: u16 = 1;
const DECAY: u16 = 2;
const PRE_DELAY: u16 = 3;
/// How much shorter the highs ring, in per cent. The window calls it High Decay and says the
/// seconds that come of it.
const DAMPING: u16 = 4;
const LOW_CUT: u16 = 5;
const HIGH_CUT: u16 = 6;
const MODULATION: u16 = 7;
const DIFFUSION: u16 = 8;
const WIDTH: u16 = 9;
const DRY: u16 = 10;
const WET: u16 = 11;
const DISTANCE: u16 = 12;
const LOW_DECAY: u16 = 13;
const LOW_DECAY_HZ: u16 = 14;
const DAMPING_HZ: u16 = 15;
const SYNC: u16 = 16;
const NOTE: u16 = 17;
const DUCKING: u16 = 18;
const DUCKING_RELEASE: u16 = 19;
const FREEZE: u16 = 20;
const SHIMMER: u16 = 21;

/// The space that rises before it falls, in the list of `TYPE`.
const BLOOM: f64 = 4.;

/// The name of the scale of the landscape: points for a second.
const ROOM: &str = "room";

const CUTS: space::CutAxis = space::CutAxis {
    ids: [LOW_CUT, HIGH_CUT],
};

pub(in crate::effect_panel) const REVERB: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |_, _, _| Vec::new(),
    aside: |panel| is_on_a_bus(&panel.data).then(from_the_track),
    stage,
    cards,
    notes,
    live: || Box::new(Reverb::default()),
    sketch,
    own: None,
};

/// A bus that only gets sends plays no dry sound, because the tracks are heard already.
fn is_on_a_bus(data: &PanelData) -> bool {
    data.fitted.contains(&(DRY, Some(0.)))
}

fn from_the_track() -> &'static str {
    t!("Dry comes from the track")
}

/// The fall of four frequencies, from 50 Hz in front to 16 kHz behind. As long as the root of
/// their time, so that a room and a cathedral have a place in one list.
fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let numbers = Numbers::of(values, Song::default());
    let wet = room::decibels(numbers.value()(WET) / 100.);
    (0..4_u8).rev().fold(Sketch::default(), |sketch, n| {
        let hz = space::hertz(f64::from(n) / 3.);
        let long = (numbers.seconds(hz) / 12.).sqrt().min(1.) as f32;
        let tall = (1. + (numbers.cuts(hz) + wet) / 60.).clamp(0., 1.) as f32;
        let n = f32::from(n);
        let ground = height - 1. - 2.7 * n;
        let line = vec![
            (2. + n, ground),
            (3. + n, ground - (height - 10.) * tall),
            (3. + n + (width - 8.) * long, ground),
        ];
        sketch.line(line, 1.2, Ink::Front)
    })
}

/// Tenths of a second, and hundredths of a very short time.
fn seconds(time: f64) -> String {
    let steps = if time < 0.1 { 100. } else { 10. };
    let length = (time * steps).round() / steps;
    t!("{length} s", length)
}

/// The numbers of the cards whose field has no room for all digits beside the name.
const SHORT: [u16; 9] = [
    LOW_DECAY_HZ,
    DAMPING_HZ,
    LOW_CUT,
    HIGH_CUT,
    DIFFUSION,
    MODULATION,
    WIDTH,
    SHIMMER,
    DUCKING_RELEASE,
];

/// Three digits of a frequency, and no part of a per cent or a millisecond.
fn short(value: f64, unit: Unit) -> f64 {
    let step = match unit {
        Unit::Hertz => 10_f64.powi(value.max(1.).log10().floor() as i32 - 2),
        _ => 1.,
    };
    (value / step).round() * step
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let numbers = Numbers::of(shown.values, shown.song);
    let mut notes = BTreeMap::<u16, Note>::new();

    let [low, _, high] = numbers.corners();
    let all = Effect::Reverb.parameters();
    for (id, hertz) in [(LOW_DECAY, low), (DAMPING, high)] {
        let p = &all[usize::from(id)];
        let name = crate::widgets::parameters::name_of(p);
        // What the song and its curves say.
        let per_cent = crate::widgets::parameters::value_of(p, shown.values[&id]);
        let now = numbers.clone();
        let read = move |text: &str| {
            if text.trim_end().ends_with('%') {
                return None;
            }
            let time = all[usize::from(DECAY)].parse_unclamped(text)?;
            Some(grips::solve(&now, id, hertz, time))
        };
        let note = notes.entry(id).or_default();
        note.says = Some(seconds(numbers.seconds(hertz)));
        note.tip = Some(format!("{name} {per_cent}"));
        note.typed = Some(Rc::new(read));
    }
    for id in SHORT {
        let p = &all[usize::from(id)];
        let Kind::Range { unit, .. } = p.kind else {
            continue;
        };
        let exact = crate::widgets::parameters::value_of(p, shown.values[&id]);
        let says = crate::widgets::parameters::value_of(p, short(shown.values[&id], unit));
        if says != exact {
            let name = crate::widgets::parameters::name_of(p);
            let note = notes.entry(id).or_default();
            note.tip = Some(format!("{name} {exact}"));
            note.says = Some(says);
        }
    }
    let damping = notes.entry(DAMPING).or_default();
    damping.whole_name = Some(t!("High Decay"));
    damping.turned = true;

    // T, plain and D below each other.
    let note = notes.entry(NOTE).or_default();
    note.lines = Lines::Grid(3);
    note.name = Some(t!("Pre-Delay"));
    note.also = Some(ms(numbers.echoes().pre_ms));

    let color = signal(shown.is_on, GREEN);
    let sign = move |item| first_sound(item, color);
    notes.entry(TYPE).or_default().lines = Lines::Signs(Rc::new(sign));

    for id in [DUCKING, SHIMMER] {
        let note = notes.entry(id).or_default();
        let is_off = |text: &str| text.eq_ignore_ascii_case("off") || text == t!("Off");
        if shown.values[&id] == 0. {
            note.says = Some(t!("Off").into());
        }
        note.typed = Some(Rc::new(move |text| is_off(text.trim()).then_some(0.)));
    }
    notes.entry(DUCKING_RELEASE).or_default().name = Some(t!("Release"));

    let is_zero = |id| shown.heard.get(&id) == Some(&0.);
    if is_zero(DRY) && is_on_a_bus(shown.data) {
        notes.entry(DRY).or_default().quiet = Some(from_the_track());
    }
    if is_zero(DUCKING) {
        let release = notes.entry(DUCKING_RELEASE).or_default();
        release.quiet = Some(t!("Works with Ducking"));
    }
    notes
}

/// How fast a type of space rises, and how it fades.
fn first_sound(space: usize, color: Hsla) -> Div {
    let value = |id| match id {
        TYPE => space as f64,
        _ => Effect::Reverb.parameters()[usize::from(id)].default,
    };
    let echoes = reverb_echoes(&value, 120.);
    let arrives = (echoes.arrives_ms - echoes.pre_ms) as f32;
    let bars = (0..11_u8).map(|i| {
        let t = f32::from(i) / 10.;
        let h = 13. * (-2. * t).exp() * ((t + 0.04) * 330. / arrives).min(1.);
        area(1.25 + 2.2 * f32::from(i), 15. - h, 1.5, h).bg(color)
    });
    div().relative().w(px(26.)).h(px(16.)).children(bars)
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (x, y, w, _) = layout.stage_end();
    let space = div().flex_none().child(look::choice(params, TYPE));
    let hold = look::switch_with(params, FREEZE, Some(Icon::Freeze), n!("Freeze"));
    let choices = area(x, y + 3., w, 24.)
        .flex()
        .items_center()
        .justify_end()
        .gap(px(12.))
        .child(look::divider().h(px(16.)))
        .child(space)
        .child(hold);
    div()
        .child(choices)
        .child(grips::grips(panel, layout.stage(), cx))
}

/// Tone, Texture and Ducking.
fn card_frames(layout: Layout) -> [Frame; 3] {
    Layout::split(layout.cards(), Some([333., 283., 164.]))
}

/// The small pictures on the first two of them.
fn small_pictures(layout: Layout) -> [Frame; 2] {
    let [tone, texture, _] = card_frames(layout);
    [(tone, 31.), (texture, 48.)].map(|((x, y, ..), width)| (x + 9., y + 27., width, 36.))
}

/// How deep the space steps back, in the last seconds.
fn strip(layout: Layout) -> Frame {
    let [_, _, (x, y, w, _)] = card_frames(layout);
    (x + 9., y + 26., w - 18., 11.)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let is_synced = params.value(SYNC) != 0.;
    let sync = look::switch(params, SYNC, n!("Sync"));
    let before = if is_synced { NOTE } else { PRE_DELAY };
    let dials = [
        Slot::new(DECAY, Large),
        Slot::new(before, Middle).beside(sync),
        Slot::new(SIZE, Middle),
        Slot::new(DISTANCE, Middle),
        Slot::new(DRY, Middle),
        Slot::new(WET, Large),
    ];
    // The names of the first two stand low, right above their pictures.
    let card = |frame, name, says: &'static str, height| {
        let heading = area(9., 5., 90., height).flex().items_center();
        let card = look::open_card(frame, name).aria_label(says);
        card.child(heading.child(parts::heading(says)))
    };
    let share = |id, width, has_name| Share {
        id,
        width,
        has_name,
    };
    let fields = |x, y, w, field| area(x, y, w, 24.).child(field);
    let number = |id, x, y, w| {
        let whole = [share(id, w, true)];
        fields(x, y, w, look::shares(params, whole, 5.))
    };
    let pair = |[first, second]: [Share; 2], x, y| {
        let w = first.width + second.width;
        fields(x, y, w, look::shares(params, [first, second], 5.))
    };
    let corner = |amount, hertz, y| {
        let both = [share(amount, 111., true), share(hertz, 54., false)];
        pair(both, 43., y)
    };
    let duck = [
        share(DUCKING, 46., false),
        share(DUCKING_RELEASE, 100., true),
    ];
    let [tone, texture, ducking] = card_frames(layout);
    div()
        .child(look::knob_row(
            layout.knobs(),
            n!("Reverb"),
            params,
            on,
            dials,
        ))
        .child(
            card(tone, n!("Tone"), t!("Tone"), 24.)
                .child(corner(LOW_DECAY, LOW_DECAY_HZ, 9.))
                .child(number(LOW_CUT, 211., 9., 113.))
                .child(corner(DAMPING, DAMPING_HZ, 39.))
                .child(number(HIGH_CUT, 211., 39., 113.)),
        )
        .child(
            card(texture, n!("Texture"), t!("Texture" as space), 24.)
                .child(number(DIFFUSION, 59., 9., 100.))
                .child(number(MODULATION, 162., 9., 112.))
                .child(number(WIDTH, 59., 39., 100.))
                .child(number(SHIMMER, 162., 39., 112.)),
        )
        .child(card(ducking, n!("Ducking"), t!("Ducking"), 20.).child(pair(duck, 9., 39.)))
}

/// Keeps the landscapes of the last numbers, because the controls and the pictures ask for the
/// same ones, and what only sounds asks again with each picture.
#[derive(Default)]
struct Reverb {
    rooms: RefCell<Vec<Rc<Room>>>,
}

/// The landscape as one sees it.
struct Scene {
    /// With the curves of the song.
    heard: Rc<Room>,
    /// Where the knobs are set, and so the grips.
    set: Rc<Room>,
    /// The end of the tail at the press, or where it is set while a curve is heard.
    other: Option<Rc<Room>>,
    /// Points for a second.
    speed: f64,
}

/// What the pictures need besides the landscape that one hears.
#[derive(Clone)]
struct With {
    other: Option<Rc<Room>>,
    speed: f64,
    dry: f64,
    is_ducking: bool,
    on: bool,
}

impl Reverb {
    fn room(&self, values: &BTreeMap<u16, f64>, song: Song) -> Rc<Room> {
        let numbers = Numbers::of(values, song);
        let mut rooms = self.rooms.borrow_mut();
        let room = match rooms.iter().position(|room| room.numbers == numbers) {
            Some(n) => rooms.remove(n),
            None => Rc::new(Room::new(numbers)),
        };
        rooms.insert(0, room.clone());
        rooms.truncate(4);
        room
    }

    fn scene(&self, shown: &Shown) -> Scene {
        let [heard, set] = [shown.heard, shown.values].map(|it| self.room(it, shown.song));
        let before = shown.before.map(|values| self.room(values, shown.song));
        let is_moved = heard.numbers != set.numbers;
        let other = before.or_else(|| is_moved.then(|| set.clone()));
        // While a hand pulls, the scale stays until the tail comes to the edge.
        let most = heard.speed(room::EDGE).min(set.speed(room::EDGE));
        Scene {
            speed: f64::from(shown.scale(ROOM)).min(most),
            heard,
            set,
            other,
        }
    }
}

impl Alive for Reverb {
    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let rooms = [shown.heard, shown.values].map(|it| self.room(it, shown.song));
        let speed = |room: Rc<Room>| room.speed(room::REST);
        let [heard, set] = rooms.map(speed);
        vec![(ROOM, heard.min(set) as f32)]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let stage = layout.stage();
        let Scene {
            heard: room,
            other,
            speed,
            ..
        } = self.scene(shown);
        let with = With {
            other,
            speed,
            dry: shown.heard[&DRY],
            is_ducking: shown.heard[&DUCKING] != 0.,
            on: shown.is_on,
        };
        let picture = |at, of: Vec<&[f64]>, draw: fn(Rect, &Room, &With) -> Vec<Shape>| {
            let (room, with) = (room.clone(), with.clone());
            Picture {
                at,
                of: of.concat(),
                draw: Box::new(move |b| draw(b, &room, &with)),
            }
        };
        let Echoes {
            pre_ms,
            tail_from_ms,
            early_db,
            late_db,
            ..
        } = room.echoes;
        let values = room.numbers.value();
        let some = |ids: &[u16]| ids.iter().map(|&id| values(id)).collect::<Vec<_>>();
        let first = room.echoes.first.iter().flatten();
        let first: Vec<_> = first.flat_map(|&(ms, gain)| [ms, gain]).collect();
        let early = [&first[..], &[pre_ms, early_db]].concat();
        // The gains of what is too dense for single lines, and the length of the tail behind it.
        let dense = some(&[TYPE, SIZE, DIFFUSION]);
        let late = [tail_from_ms, late_db, room.corners[1].seconds];
        let rim = room.rim.iter();
        let rim: Vec<_> = rim.flat_map(|end| [end.depth, end.seconds]).collect();
        let whole = [&room.numbers.all()[..], &[with.speed]].concat();
        let other = with
            .other
            .as_ref()
            .map_or(Vec::new(), |it| it.numbers.all());
        let [tone, texture] = small_pictures(layout);
        vec![
            space::CutAxis::picture(stage, with.on),
            picture(stage, vec![&[room.start, with.speed]], pictures::ground),
            picture(
                stage,
                vec![&early, &some(&[DISTANCE, WET]), &[with.dry]],
                pictures::first,
            ),
            picture(stage, vec![&whole], pictures::tail),
            picture(stage, vec![&whole, &other], pictures::rim),
            picture(
                tone,
                vec![&rim, &some(&[LOW_CUT, HIGH_CUT]), &[room.numbers.rate]],
                pictures::tone,
            ),
            picture(texture, vec![&early, &dense, &late], pictures::texture),
            picture(
                strip(layout),
                vec![&[f64::from(u8::from(with.is_ducking))]],
                pictures::strip,
            ),
        ]
    }

    fn grounds(&self, layout: Layout) -> Vec<Frame> {
        card_frames(layout).into()
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let stage = layout.stage();
        let (x, y, ..) = stage;
        let scene = self.scene(shown);
        let ruler = pictures::ruler(scene.heard.start, scene.speed);
        let ruler = ruler.map(|(at, says)| {
            let frame = (x + at - 30., y + 189., 60., 16.);
            (frame, space::word(says).text_center())
        });
        let dry = (shown.heard[&DRY] > 0.).then(|| {
            let name = space::word(t!("Dry").into()).text_center();
            let frame = (x + room::DRY_X as f32 - 29., y + 103., 60., 16.);
            (frame, name.text_color(gpui::rgb(look::INK)))
        });
        space::CutAxis::words(stage)
            .chain(ruler)
            .chain(dry)
            .collect()
    }
}

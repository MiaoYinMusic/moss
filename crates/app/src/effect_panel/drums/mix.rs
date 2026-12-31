//! The page Mix: Level, Pan and Room of all pads at once.

use super::live::{Beat, PALE};
use super::pads::{DARK_SHAPE, ink};
use super::*;
use drawing::{Shape, rounded, spot, straight};
use gpui::{Background, linear_color_stop, linear_gradient};
use moss_project_session::Instrument;
use moss_ui_kit::parameters::value_of;
use parts::look::{HELD_TEXT, INK, signal};
use pull::Pull;

const TRACK: u32 = 0x101413; // Behind a bar.
const LIGHT_TRACK: u32 = 0xd3f0b4; // Behind that of Room on a pad that is lit.
const LEVEL: [u32; 2] = [0x57b98a, 0xa3dc76]; // From the left end of a bar to its right end.
const ROOM: u32 = 0x5cc7ab;
const LINE: u32 = 0xa9b0b1; // Of Pan, with its middle.

/// The middle of a bar and how wide it is, from the left upper corner of its pad.
type Bar = (f32, f32, f32);

/// Level, Pan and Room. Level and Pan begin at the same place, Level and Room end at the same.
pub(super) fn bars(layout: Layout) -> [Bar; 3] {
    let (left, (level, long), (small, short)) = match is_low(layout) {
        true => (101., (12., 102.), (36.5, 47.)),
        false => (6., (45., 89.), (62.5, 40.)),
    };
    [
        (left, level, long),
        (left, small, short),
        (left + long - short, small, short),
    ]
}

/// The numbers of a pad that one sees here.
pub(super) fn ids(pad: usize) -> [u16; 3] {
    [Of::Level, Of::Pan, Of::Room].map(|of| knobs_of_pad(pad)[of as usize])
}

fn unit(id: u16, value: f64) -> f32 {
    let knob = Instrument::Drums.parameter(id);
    knob.map_or(0., |knob| knob.to_unit(value) as f32)
}

/// What a hand pulls on a pad in the mixer. The knob of the chosen pad stands below as well, so a
/// bar has a key of its own and is no stop for Tab.
pub(super) fn handles(params: &Parameters, pad: usize, layout: Layout) -> Div {
    let all = ["level", "pan", "room"].into_iter().zip(ids(pad));
    let handles = all.zip(bars(layout)).map(|((key, id), bar)| {
        let (left, middle, wide) = bar;
        let tip = format!("{} {}", params.name(id), params.says(id));
        let pull = Pull::new(format!("mix-{key}-{pad}"), Some((id, wide)), None).says(tip);
        let face = div().size_full().cursor(CursorStyle::ResizeLeftRight);
        let others = look::hand_tag(params, id).map(|who| {
            let who = who.absolute().bottom(px(12.)).right(px(2.));
            div()
                .absolute()
                .inset(px(1.))
                .rounded(px(4.))
                .border_1()
                .border_color(look::VIOLET)
                .child(who)
        });
        let face = params.handle(face.children(others), pull).occlude();
        parts::placed((left - 4., middle - 8., wide + 8., 16.)).child(face)
    });
    div().size_full().children(handles)
}

/// The name of a pad and the number in the hand, or else that of Level.
pub(super) fn words(pad: usize, shown: &Shown, layout: Layout, light: f32) -> Div {
    let held = shown.held.filter(|id| ids(pad).contains(id));
    let id = held.unwrap_or(ids(pad)[0]);
    let value = shown.values[&id];
    let says = match Instrument::Drums.parameter(id) {
        _ if id == ids(pad)[0] && value <= shapes::OFF => t!("Off").into(),
        Some(knob) => value_of(knob, value),
        None => String::new(),
    };
    let color = if held.is_some() { HELD_TEXT } else { INK };
    let [name_at, value_at] = match is_low(layout) {
        true => [(7., 8., 92., 16.), (7., 27., 92., 16.)],
        false => [(6., 5., 89., 16.), (6., 25., 89., 16.)],
    };
    let name = parts::placed(name_at).truncate();
    let value = parts::placed(value_at)
        .text_color(rgb(ink(light, color, DARK_SHAPE)))
        .when(!is_low(layout), |value| value.text_right())
        .child(says);
    div()
        .child(name.child(Text(PADS[pad].1).look_up()))
        .child(value)
}

/// How far each bar goes, from 0 to 1.
pub(super) struct Bars {
    at: [Bar; 3],
    units: [f32; 3],
    /// How loud the pad is now, on the scale of Level.
    heard: f32,
}

impl Bars {
    pub fn of(beat: &Beat, pad: usize, shown: &Shown, layout: Layout) -> Self {
        let levels = beat.heard.levels.filter(|_| shown.is_on);
        Self {
            at: bars(layout),
            units: ids(pad).map(|id| unit(id, shown.values[&id])),
            heard: levels.map_or(0., |levels| unit(ids(pad)[0], levels[pad].into())),
        }
    }

    /// All that the picture depends on.
    pub fn values(&self) -> impl Iterator<Item = f64> {
        let (left, ..) = self.at[0];
        let units = self.units.into_iter();
        units.chain([self.heard, left]).map(f64::from)
    }

    pub fn shapes(&self, b: Rect, light: f32, on: bool) -> Vec<Shape> {
        let [level, pan, room] = self.at;
        let [loud, side, sent] = self.units;
        let bar = |(left, middle, wide): Bar, high: f32, unit: f32, color: Background| {
            let wide = wide * unit;
            let at = b.origin + point(px(left), px(middle - high * 0.5));
            let radius = high.min(wide) * 0.5;
            (wide > 0.).then(|| rounded(Rect::new(at, size(px(wide), px(high))), px(radius), color))
        };
        let ends = LEVEL.map(|color| signal(on, ink(light, color, DARK_SHAPE)));
        let ends = [0, 1].map(|n| linear_color_stop(ends[n], n as f32));
        let to = |(left, middle, wide): Bar, unit: f32, up: f32| {
            b.origin + point(px(left + wide * unit), px(middle + up))
        };
        let mark = [-4., 4.].map(|up| to(level, loud, up));
        let line = rgb(ink(light, LINE, DARK_SHAPE));
        let dot = rgb(ink(light, INK, DARK_SHAPE));
        let track = rgb(TRACK).into();
        let room_track = rgb(ink(light, TRACK, LIGHT_TRACK)).into();
        let sent_to = signal(on, ink(light, ROOM, DARK_SHAPE)).into();
        // What sounds stands just above the level that is set.
        let heard = (self.heard > 0.).then(|| {
            let line = [0., self.heard].map(|unit| to(level, unit, -5.5));
            straight(&line, 1.5, signal(on, ink(light, PALE, DARK_SHAPE)))
        });
        [
            heard.flatten(),
            bar(level, 6., 1., track).flatten(),
            bar(level, 6., loud, linear_gradient(90., ends[0], ends[1])).flatten(),
            straight(&mark, 3., rgb(0xffffff)),
            straight(&[to(pan, 0., 0.), to(pan, 1., 0.)], 1., line.opacity(0.6)),
            straight(&[-3., 3.].map(|up| to(pan, 0.5, up)), 1., line),
            spot(to(pan, side, 0.), 2.5, dot),
            bar(room, 3., 1., room_track).flatten(),
            bar(room, 3., sent, sent_to).flatten(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

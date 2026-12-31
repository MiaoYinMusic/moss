//! The page Mix: Level, Pan and Room of all pads at once.

use super::*;
use gpui::{linear_color_stop, linear_gradient};
use parts::look::{INK, signal};
use pull::Pull;

const TRACK: u32 = 0x101413; // Behind a bar.
const LEVEL: [u32; 2] = [0x57b98a, 0xa3dc76]; // From the left end of a bar to its right end.
const ROOM: u32 = 0x5cc7ab;
const LINE: u32 = 0xa9b0b1; // Of Pan, with its middle.

/// Where the bars are on a pad. Level and Pan begin at the same place, Level and Room end at the
/// same.
struct Bars {
    left: f32,
    level: (f32, f32),
    small: (f32, f32),
}

/// What stands on a pad in the mixer. A bar has a key of its own, because the knob of the chosen
/// pad stands below as well, and is no stop for Tab.
pub(super) fn face(params: &Parameters, pad: usize, layout: Layout, on: bool) -> Div {
    let ids = knobs_of_pad(pad);
    let [level, pan, room] = [Of::Level, Of::Pan, Of::Room].map(|of| ids[of as usize]);
    let low = is_low(layout);
    // From the top to the middle of Level and of the other two, and how wide they are.
    let bars = match low {
        true => Bars {
            left: 101.,
            level: (12., 102.),
            small: (36.5, 47.),
        },
        false => Bars {
            left: 6.,
            level: (45., 89.),
            small: (62.5, 40.),
        },
    };
    // The number under the hand, and else that of the level.
    let said = [pan, room].into_iter().find(|&id| params.holds(id));
    let said = said.unwrap_or(level);
    let name = Text(PADS[pad].1).look_up();
    let text = |at: Frame| {
        parts::placed(at)
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
    };
    let [name_at, value_at] = match low {
        true => [(7., 8., 92., 16.), (7., 27., 92., 16.)],
        false => [(6., 5., 89., 16.), (6., 25., 89., 16.)],
    };
    let ink = if params.holds(said) {
        look::HELD_TEXT
    } else {
        INK
    };
    let value = text(value_at).text_color(rgb(ink)).child(params.says(said));
    let bar = |key: &str, id: u16, left: f32, (middle, wide): (f32, f32), face: Div| {
        let tip = format!("{} {}", params.name(id), params.says(id));
        let pull = Pull::new(format!("mix-{key}-{pad}"), Some((id, wide)), None).says(tip);
        let face = div().size_full().relative().cursor_pointer().child(face);
        let face = params.handle(face, pull).occlude();
        parts::placed((left - 4., middle - 8., wide + 8., 16.)).child(face)
    };
    let unit = |id| params.unit(id);
    let (_, long) = bars.level;
    let (_, short) = bars.small;
    let right = bars.left + long - short;
    div()
        .size_full()
        .child(text(name_at).truncate().child(name))
        .child(value.when(!low, |value| value.text_right()))
        .child(bar(
            "level",
            level,
            bars.left,
            bars.level,
            level_bar(unit(level), long, on),
        ))
        .child(bar(
            "pan",
            pan,
            bars.left,
            bars.small,
            pan_bar(unit(pan), short),
        ))
        .child(bar(
            "room",
            room,
            right,
            bars.small,
            room_bar(unit(room), short, on),
        ))
}

/// What is inside of a handle, whose middle is 8 below its top and whose left end is 4 before.
fn track(wide: f32, high: f32) -> Div {
    let at = (4., 8. - high * 0.5, wide, high);
    parts::placed(at).rounded_full().bg(rgb(TRACK))
}

fn level_bar(unit: f32, wide: f32, on: bool) -> Div {
    let [from, to] = LEVEL.map(|color| signal(on, color));
    let color = linear_gradient(90., linear_color_stop(from, 0.), linear_color_stop(to, 1.));
    let mark = parts::placed((wide * unit - 1.5, -1., 3., 8.));
    track(wide, 6.)
        .child(
            parts::placed((0., 0., wide * unit, 6.))
                .rounded_full()
                .bg(color),
        )
        .child(mark.rounded(px(1.)).bg(rgb(0xffffff)))
}

fn room_bar(unit: f32, wide: f32, on: bool) -> Div {
    let bar = parts::placed((0., 0., wide * unit, 3.)).rounded_full();
    track(wide, 3.).child(bar.bg(signal(on, ROOM)))
}

/// Pan goes both ways from its middle.
fn pan_bar(unit: f32, wide: f32) -> Div {
    let line = parts::placed((4., 7.5, wide, 1.)).bg(rgb(LINE).opacity(0.6));
    let middle = parts::placed((4. + wide * 0.5 - 0.5, 5., 1., 6.)).bg(rgb(LINE));
    let dot = parts::placed((4. + wide * unit - 2.5, 5.5, 5., 5.)).rounded_full();
    div()
        .size_full()
        .child(line)
        .child(middle)
        .child(dot.bg(rgb(INK)))
}

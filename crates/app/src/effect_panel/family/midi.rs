//! What the windows of the MIDI effects stand on: the paper of their pictures, their greens, and
//! the word with the keys that are played.

use super::*;
use crate::effect_panel::instrument::named;
use crate::widgets::parameters::Press;
use drawing::{Shape, on_edges, rounded, straight, whole};
use gpui::{
    Background, FocusHandle, FontWeight, KeyDownEvent, RenderOnce, linear_color_stop,
    linear_gradient, rgb,
};
use look::INK;
use parts::notes::{Keys, Touch};
use parts::placed;
use parts::strikes::State;
use std::rc::Rc;

#[cfg(any(test, feature = "capture"))]
pub(super) mod bench;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
#[cfg(test)]
pub(super) mod desk;

pub(super) const TEAL: u32 = 0x49ab79;
pub(super) const PALE: u32 = 0xc1f49a;
/// A line of a scale, and each that counts more.
pub(super) const GRID: u32 = 0xffffff13;
pub(super) const STRONG: u32 = 0xffffff29;

/// From soft to loud, or from the first step to the last.
pub(super) fn between_greens(part: f32, on: bool) -> Hsla {
    let mixed = crate::widgets::mix(rgb(TEAL), rgb(PALE), part.clamp(0., 1.));
    look::signal(on, u32::from(mixed) >> 8)
}

/// The points of the window in a picture at `at`, up to the right edge of what it may cover.
#[derive(Clone, Copy)]
pub(super) struct Sheet {
    origin: Pos,
    right: f32,
}

impl Sheet {
    pub fn new(b: Rect, at: Frame, right: f32) -> Self {
        let origin = b.origin - point(px(at.0), px(at.1));
        Self { origin, right }
    }

    pub fn at(self, x: f32, y: f32) -> Pos {
        self.origin + point(px(x), px(y))
    }

    pub fn rect(self, (x, y, w, h): Frame) -> Rect {
        Rect::new(self.at(x, y), size(px(w), px(h)))
    }

    /// Only what of a block lies in front of the right edge, and never less than one pixel of a
    /// display that has one for a point.
    pub fn in_sight(self, (x, y, w, h): Frame) -> Option<Frame> {
        let w = w.min(self.right - x);
        (w > 0. && h > 0.).then(|| (x.min(self.right - 1.), y, w.max(1.), h.max(1.)))
    }

    pub fn block(self, frame: Frame, radius: f32, color: impl Into<Background>) -> Option<Shape> {
        let b = on_edges(self.rect(self.in_sight(frame)?));
        let radius = px(radius).min(b.size.width * 0.5).min(b.size.height * 0.5);
        rounded(b, radius, color)
    }

    /// A block that has to be as thick as others at another height, such as a note.
    pub fn bar(self, frame: Frame, radius: f32, color: impl Into<Background>) -> Option<Shape> {
        let frame = self.in_sight(frame)?;
        let mut b = on_edges(self.rect(frame));
        b.size.height = whole(px(frame.3));
        rounded(b, px(radius).min(b.size.height * 0.5), color)
    }

    /// From one height to another, in the middle of a pixel also where a point has only one.
    pub fn upright(
        self,
        x: f32,
        [top, bottom]: [f32; 2],
        color: impl Into<Background>,
    ) -> Option<Shape> {
        let x = x.round() + 0.5;
        self.line(&[(x, top), (x, bottom)], 1., color)
    }

    pub fn line(
        self,
        points: &[(f32, f32)],
        width: f32,
        color: impl Into<Background>,
    ) -> Option<Shape> {
        if points.iter().any(|(x, _)| *x > self.right + 1.) {
            return None;
        }
        let points: Vec<_> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        straight(&points, width, color)
    }

    /// What a note does, as high as it is loud: bright at its head and fading to its foot.
    pub fn column(self, at: Frame, color: Hsla) -> impl Iterator<Item = Shape> {
        let fade = linear_gradient(
            180.,
            linear_color_stop(color.opacity(0.8), 0.),
            linear_color_stop(color.opacity(0.19), 1.),
        );
        let (x, y, w, h) = at;
        self.bar(at, 1., fade)
            .into_iter()
            .chain(self.bar((x, y, w, h.min(2.)), 1., color))
    }

    /// The same of a note that does not sound, or that passes through.
    pub fn outline(self, (x, y, w, h): Frame, color: Hsla) -> impl Iterator<Item = Shape> {
        let right = x + w;
        let foot = y + h;
        [
            ((x, y), (right, y)),
            ((x, y), (x, foot)),
            ((right, y), (right, foot)),
            ((x, foot), (right, foot)),
        ]
        .into_iter()
        .filter_map(move |(a, b)| self.line(&[a, b], 1., color))
    }
}

/// A whole number of this effect, or its usual value.
pub(super) fn number(effect: MidiEffect, values: &BTreeMap<u16, f64>, id: u16) -> i32 {
    let knob = effect.knobs().iter().find(|knob| knob.id == id);
    let knob = knob.expect("a number of this effect");
    let value = values.get(&id).copied().unwrap_or(f64::from(knob.default));
    (value.round() as i32).clamp(knob.min, knob.max)
}

/// "+12", "0" and "−12", with the long sign.
pub(super) fn signed(value: i32) -> String {
    match value {
        0 => "0".into(),
        _ => format!("{value:+}").replace('-', "−"),
    }
}

/// What has become of one of sixteen notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Sounds,
    /// By chance, or because no key has its pitch.
    LeftOut,
    Empty,
}

/// The small picture of a card: sixteen notes in two rows.
pub(super) fn cells(b: Rect, cells: &[Cell; 16], on: bool) -> Vec<Shape> {
    const STEP: f32 = 54. / 8.;
    let sheet = Sheet::new(b, (0., 0., 60., 36.), 60.);
    let mut shapes: Vec<_> = look::ground(b).into_iter().collect();
    for (n, cell) in cells.iter().enumerate() {
        let (column, row) = ((n % 8) as f32, (n / 8) as f32);
        let at = (3. + column * STEP, 5. + row * 15., STEP - 2., 10.);
        let color = between_greens(n as f32 / 15., on);
        match cell {
            Cell::Sounds => shapes.extend(sheet.bar(at, 1., color)),
            Cell::LeftOut => {
                let b = on_edges(sheet.rect(at));
                shapes.extend(drawing::rounded_line(b, 1., 1., color));
            }
            Cell::Empty => shapes.extend(sheet.bar(at, 1., rgb(0x242627))),
        }
    }
    shapes
}

/// The numbers of a scale of velocities, which end at `right`. `y` says where each stands.
pub(super) fn velocity_words(marks: &[u8], right: f32, y: impl Fn(u8) -> f32) -> Vec<(Frame, Div)> {
    marks
        .iter()
        .map(|&velocity| {
            let at = (right - 24., y(velocity) - 8., 24., 16.);
            let label = div()
                .text_right()
                .text_size(px(11.))
                .line_height(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(look::DIM))
                .child(velocity.to_string());
            (at, label)
        })
        .collect()
}

/// Which bars are what comes in, and which are what goes out.
pub(super) fn legends(y: f32, on: bool) -> [(Frame, Div); 2] {
    let legend = |x, width, name, color: Hsla, ink: Hsla| {
        let sign = div()
            .w(px(width))
            .h(px(10.))
            .rounded(px(1.))
            .flex_none()
            .bg(color);
        let word = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(sign)
            .child(name);
        ((x, y - 9., 62., 18.), word)
    };
    let (green, pale) = (look::signal(on, look::GREEN), look::signal(on, PALE));
    [
        legend(
            46.,
            2.,
            t!("Input"),
            rgb(look::SILVER).into(),
            rgb(INK).into(),
        ),
        legend(110., 8., t!("Output"), green, pale),
    ]
}

/// The middle of a key in the window, also of one that has no room there.
pub(super) fn far_middle(keys: Keys, at: Frame, key: i16) -> f32 {
    let middle = |key| {
        let place = keys.place(live::bounds(at), key);
        place.map_or(0., |place| f32::from(place.center().x))
    };
    let octave = middle(keys.from + 12) - middle(keys.from);
    let from = i16::from(keys.from);
    let end = (from + i16::from(keys.count)).min(128);
    let (mut near, mut away) = (key, 0.);
    while near < from {
        near += 12;
        away -= octave;
    }
    while near >= end {
        near -= 12;
        away += octave;
    }
    middle(near as u8) + away
}

/// The same, but not beyond the edge of the keyboard.
pub(super) fn middle(keys: Keys, at: Frame, key: u8) -> f32 {
    far_middle(keys, at, i16::from(key)).clamp(at.0, at.0 + at.2)
}

/// A line from a key above to one of its notes below. It ends at the edge of the keyboards if one
/// does not see that note.
pub(super) fn bow(between: Frame, [from, to]: [f32; 2]) -> Vec<(f32, f32)> {
    const STEPS: u8 = 12;
    let (left, top, wide, high) = between;
    if from == to {
        return vec![(from, top), (to, top + high)];
    }
    let places = (0..=STEPS).map(|n| {
        let t = f32::from(n) / f32::from(STEPS);
        let bent = t * t * (3. - 2. * t);
        (from + (to - from) * bent, top + high * t)
    });
    let edge = if to < from { left } else { left + wide };
    let mut line = Vec::<(f32, f32)>::new();
    for (x, y) in places {
        if (x - edge) * (from - edge) >= 0. {
            line.push((x, y));
            continue;
        }
        if let Some(&(before, high)) = line.last() {
            let part = (edge - before) / (x - before);
            line.push((edge, high + part * (y - high)));
        }
        break;
    }
    line
}

/// A keyboard. One sees the key at which the arrows are only while they are there.
#[derive(IntoElement)]
struct Board {
    focus: FocusHandle,
    touch: Touch,
}

impl RenderOnce for Board {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        let Self { focus, mut touch } = self;
        let is_seen = focus.is_focused(w) && w.last_input_was_keyboard();
        touch.cursor = touch.cursor.filter(|_| is_seen);
        touch
    }
}

pub(super) fn board(
    panel: &Panel,
    at: Frame,
    (stop, name): (&'static str, String),
    ids: &[u16],
    touch: Touch,
    typed: fn(&mut Panel, &KeyDownEvent, &mut Context<Panel>),
    cx: &Context<Panel>,
) -> Div {
    let params = panel.parameters.read(cx);
    let focus = params.stop_focus(stop, cx);
    let face = named(div(), stop.into(), name);
    let face = params
        .stop_for(face, stop, ids, cx)
        // The edge of a key says it better than one around all of them.
        .focus_visible(|s| s)
        .on_key_down(cx.listener(move |panel, e, _, cx| typed(panel, e, cx)))
        .capture_any_mouse_down(cx.listener({
            let focus = focus.clone();
            // Also from a number of `Family::own`, which has stops of its own.
            move |panel, _, w, cx| {
                if panel.sets().any(|set| set.read(cx).has_focus(w)) {
                    focus.focus(w, cx);
                }
            }
        }))
        .child(Board { focus, touch });
    placed(at).child(face)
}

/// Says the key that a hand presses, and nothing of when it lets go.
pub(super) fn touched(
    press: fn(&mut Panel, u8, &mut Context<Panel>),
    cx: &Context<Panel>,
) -> Rc<parts::notes::Play> {
    let view = cx.weak_entity();
    Rc::new(move |key, velocity, cx| {
        if velocity.is_some() {
            view.update(cx, |panel, cx| press(panel, key, cx)).ok();
        }
    })
}

/// Where a key of the computer brings one from here, an octave with Up and Down.
pub(super) fn next_key(press: Press, from: u8) -> Option<u8> {
    let by = match press {
        Press::Step { across: 0, up, .. } => 12 * i32::from(up),
        Press::Step { across, .. } => i32::from(across),
        Press::Ten(by) => 12 * i32::from(by),
        Press::End(to) => 127 * i32::from(to),
        _ => return None,
    };
    Some((i32::from(from) + by).clamp(0, 127) as u8)
}

/// "Playing C3 E3 G3 +2": what the keys are, and as many of them as `width` and `most` let.
pub(super) fn says_keys(state: State, keys: &[u8], width: f32, most: usize) -> Div {
    // A letter of 11 points, and the gap behind a name.
    const LETTER: f32 = 7.5;
    const GAP: f32 = 5.;
    let word = state.word();
    let of_word = |letter: char| if letter.is_ascii() { 6.2 } else { 11.5 };
    let mut room = width - word.chars().map(of_word).sum::<f32>() - 8.;
    let names: Vec<_> = (keys.iter())
        .map(|key| parts::notes::key_name(*key))
        .collect();
    let wide = |name: &String| name.chars().count() as f32 * LETTER + GAP;
    let all: f32 = names.iter().map(wide).sum();
    if all > room || names.len() > most {
        room -= 3. * LETTER;
    }
    let fits = names.iter().take(most).take_while(|name| {
        room -= wide(name);
        room >= -GAP
    });
    let mut said: Vec<_> = fits.cloned().collect();
    if said.len() < names.len() {
        said.push(format!("+{}", names.len() - said.len()));
    }
    let keys = said.into_iter().map(|name| div().flex_none().child(name));
    let keys = div()
        .flex()
        .gap(px(GAP))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .debug_selector(|| "keys-in".into())
        .children(keys);
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
        .whitespace_nowrap()
        .text_size(px(11.))
        .child(look::word(word).flex_none())
        .child(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use drawing::{made_for, places};

    /// From where to where it goes across, and from where to where down, in pixels.
    fn edges(shape: &Shape, scale: f32) -> [[f32; 2]; 2] {
        let corners = places(shape);
        let ends = |axis: fn(&Pos) -> Pixels| {
            let all = corners.iter().map(|at| f32::from(axis(at)) * scale);
            [
                all.clone().fold(f32::MAX, f32::min),
                all.fold(f32::MIN, f32::max),
            ]
        };
        [ends(|at| at.x), ends(|at| at.y)]
    }

    /// How often a picture is made does not show that a window asks to be drawn for nothing.
    #[test]
    fn a_window_asks_for_nothing_while_the_song_stands() {
        use bench::{Bench, held};
        for effect in [
            MidiEffect::Arpeggiator,
            MidiEffect::Chord,
            MidiEffect::Transposer,
            MidiEffect::Velocity,
        ] {
            let family = Family::of(Face::Midi(effect)).unwrap();
            let mut own = (family.live)();
            let mut bench = Bench::new(effect, &[]);
            bench.notes = vec![held(60, 0., 4.)];
            let mut hear = |bench: &Bench| own.hear(&bench.news(), Open::default());
            hear(&bench);
            bench.play_to(0.5);
            assert!(hear(&bench).pictures, "{effect:?}");
            bench.stop();
            hear(&bench);
            for _ in 0..10 {
                let wants = hear(&bench);
                assert!(!wants.pictures && !wants.controls, "{effect:?}");
            }
        }
    }

    #[test]
    fn blocks_still_meet_on_whole_pixels_and_bars_are_equally_thick() {
        for scale in [1., 1.25, 1.5, 1.75] {
            for n in 0..200_u16 {
                // Places that a number holds without rounding.
                let n = f32::from(n) / 64.;
                let b = Rect::new(point(px(n * 7.), px(n * 13.)), size(px(90.), px(60.)));
                let sheet = Sheet::new(b, (0., 0., 90., 60.), 90.);
                let (x, y, w) = (5.25 + n * 11., 6.25 + n * 6., 1. + n * 8.);
                for h in [0.25, 1., 1.25, 3.5] {
                    let white = rgb(0xffffff);
                    let seen = |make: &dyn Fn() -> Option<Shape>| {
                        edges(&made_for(scale, make).unwrap(), scale)
                    };
                    let this = seen(&|| sheet.block((x, y, w, h), 0., white));
                    let beside = seen(&|| sheet.block((x + w, y, 1., h), 0., white));
                    let below = seen(&|| sheet.block((x, y + h.max(1.), w, 9.), 0., white));
                    let bar = seen(&|| sheet.bar((x, y, w, h), 0., white));
                    for [from, to] in [this, beside, below, bar].as_flattened() {
                        let off = (from - from.round()).abs().max((to - to.round()).abs());
                        assert!(off < 0.01 && to - from > 0.99, "{from} to {to} at {scale}");
                    }
                    assert!(
                        (this[0][1] - beside[0][0]).abs() < 0.01,
                        "{this:?}, {beside:?}"
                    );
                    assert!(
                        (this[1][1] - below[1][0]).abs() < 0.01,
                        "{this:?}, {below:?}"
                    );
                    let thick = (h.max(1.) * scale).round();
                    assert!((bar[1][1] - bar[1][0] - thick).abs() < 0.01, "{bar:?}");
                }
            }
        }
    }
}

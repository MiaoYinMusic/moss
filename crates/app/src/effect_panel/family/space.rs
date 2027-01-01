//! What the windows of the two spaces, Reverb and Delay, stand on: the axis of the cuts, how loud
//! the space is, the last seconds of its Ducking, and the way beyond the right end of its picture.
//!
//! Places are in points from the corner of the stage.

use super::live::Picture;
use super::*;
use crate::widgets::parameters::{name_of, value_of};
use drawing::{Shape, straight};
use gpui::{Background, FontWeight};
use look::{GREEN, SILVER, Way, signal};
use moss_effects::{Kind, Unit};
use parts::Frame;
use pull::Pull;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The floor of a landscape, where 50 Hz is.
pub(super) const FLOOR: f32 = 171.;
/// From there up to 16 kHz.
const RISE: f64 = 86.;
/// How far below full a sound is not seen any more, in decibels.
const SILENCE: f32 = 60.;

/// How deep in the landscape a frequency is: 0 is 50 Hz, in front, and 1 is 16 kHz, behind.
pub(super) fn depth(hertz: f64) -> f64 {
    (hertz / 50.).ln() / 320_f64.ln()
}

pub(super) fn hertz(depth: f64) -> f64 {
    50. * 320_f64.powf(depth)
}

/// The floor of the landscape at this depth.
pub(super) fn floor(depth: f64) -> f32 {
    FLOOR - (RISE * depth) as f32
}

pub(super) const PALE: u32 = 0xc1f49a; // The edge of what is in front, and the line that one pulls.
pub(super) const TEAL: u32 = 0x49ab79; // What is behind.
pub(super) const OLD: u32 = 0xd6dcde; // That line as it was at the press.

/// From the corner of a picture to a place in the window.
pub(super) fn place(b: Rect) -> impl Fn((f32, f32)) -> Pos {
    move |(x, y)| b.origin + point(px(x), px(y))
}

pub(super) fn line(
    b: Rect,
    places: &[(f32, f32)],
    width: f32,
    color: impl Into<Background>,
) -> Option<Shape> {
    let points: Vec<_> = places.iter().copied().map(place(b)).collect();
    straight(&points, width, color)
}

/// A bus that only gets sends plays no dry sound, because the tracks are heard already. `dry` is
/// the number that stands at 0 there.
pub(super) fn is_on_a_bus(data: &PanelData, dry: u16) -> bool {
    data.fitted.contains(&(dry, Some(0.)))
}

pub(super) fn from_the_track() -> &'static str {
    t!("Dry comes from the track")
}

/// Three digits of a frequency, and no part of a per cent.
fn short(p: &Parameter, value: f64) -> String {
    let is_hertz = matches!(p.kind, Kind::Range { unit, .. } if unit == Unit::Hertz);
    let step = match is_hertz {
        true => 10_f64.powi(value.max(1.).log10().floor() as i32 - 2),
        false => 1.,
    };
    value_of(p, (value / step).round() * step)
}

/// For a number of a card whose field has no room for all digits beside the name. The tip has them.
pub(super) fn say_short(note: &mut Note, p: &Parameter, value: f64) {
    let (exact, says) = (value_of(p, value), short(p, value));
    if says != exact {
        note.tip = Some(format!("{} {exact}", name_of(p)));
        note.says = Some(says);
    }
}

/// At `off` the number takes no part in the sound. One can type the word, too.
pub(super) fn say_off(note: &mut Note, off: f64, value: f64) {
    let is_off = |text: &str| text.eq_ignore_ascii_case("off") || text == t!("Off");
    if value == off {
        note.says = Some(t!("Off").into());
    }
    note.typed = Some(Rc::new(move |text| is_off(text.trim()).then_some(off)));
}

/// A small dim word on the stage.
pub(super) fn word(says: String) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(theme::text_dim())
        .child(says)
}

/// The numbers Low Cut and High Cut of a device, on an axis from 20 Hz to 20 kHz. Its frequencies
/// lie as high as those of the landscape beside it.
pub(super) struct CutAxis {
    pub ids: [u16; 2],
}

impl CutAxis {
    const X: f32 = 78.;

    pub(super) fn y(hz: f64) -> f64 {
        f64::from(FLOOR) - RISE * depth(hz)
    }

    pub(super) fn hz(y: f64) -> f64 {
        hertz((f64::from(FLOOR) - y) / RISE)
    }

    /// `stage` is that of the layout.
    pub(super) fn picture(stage: Frame, on: bool) -> Picture {
        let line = move |b: Rect, from: (f32, f64), to: (f32, f64), width, color| {
            let place = |(x, hz)| b.origin + point(px(x), px(Self::y(hz) as f32));
            straight(&[place(from), place(to)], width, color)
        };
        Picture {
            at: stage,
            of: Vec::new(),
            draw: Box::new(move |b| {
                let silver = signal(on, SILVER);
                let ends = ((Self::X, 20.), (Self::X, 20_000.));
                let axis = line(b, ends.0, ends.1, 1.3, silver.opacity(0.85));
                let tick = |(hz, _)| line(b, (Self::X, hz), (Self::X + 5., hz), 1., silver);
                axis.into_iter()
                    .chain(TICKS.into_iter().filter_map(tick))
                    .collect()
            }),
        }
    }

    /// The names of its ticks.
    pub(super) fn words((x, y, ..): Frame) -> impl Iterator<Item = (Frame, Div)> {
        TICKS.into_iter().map(move |(hz, says)| {
            let up = Self::y(hz) as f32 - 8.;
            ((x + Self::X + 13., y + up, 44., 16.), word(says.into()))
        })
    }

    /// Both grips with their names, for an element at the corner of the stage.
    pub(super) fn grips(&self, params: &Parameters) -> Div {
        let grips = self.ids.map(|id| {
            let y = Self::y(params.value(id)) as f32;
            (id, y, point(px(Self::X), px(y)))
        });
        let middles = apart(grips.map(|(_, y, _)| y));
        let names = grips.iter().zip(middles).map(|(&(id, _, at), middle)| {
            let mut texts: Vec<_> = look::name(params, at, &[id]).texts().collect();
            let mut top = middle - 14.;
            // The name of a person goes away from the other cut.
            if texts.len() > 2 && middles.iter().all(|other| middle <= *other) {
                texts.rotate_right(1);
                top -= 14.;
            }
            // Below each other, with their right ends 3 points before the grip.
            area(0., top, Self::X - 11., 28.)
                .debug_selector(move || format!("cut-name-{id}"))
                .flex()
                .flex_col()
                .items_end()
                .children(texts)
        });
        let names: Vec<_> = names.collect();
        let pulls = grips.map(|(id, _, at)| {
            let value = move |at: Pos| vec![(id, Self::hz(f64::from(f32::from(at.y))))];
            let pull = Pull::to(format!("cut-{id}"), vec![id], at, value);
            look::grip_at(params, at, Way::Up, pull)
        });
        div().children(names).children(pulls)
    }
}

const TICKS: [(f64, &str); 3] = [(100., "100 Hz"), (1000., "1 kHz"), (10_000., "10 kHz")];

/// The middles of the two names, at their grips or as far from each other as they are high.
fn apart([low, high]: [f32; 2]) -> [f32; 2] {
    const HEIGHT: f32 = 30.;
    if (low - high).abs() >= HEIGHT {
        return [low, high];
    }
    let middle = (low + high) * 0.5;
    // A Low Cut above the High Cut stays there.
    let half = if low < high { -HEIGHT } else { HEIGHT } * 0.5;
    [middle + half, middle - half]
}

/// How loud the space is, such as "Reverb Level −15.9 dB", at the right end of its place.
pub(super) fn level(name: &'static str, db: f32, on: bool) -> Div {
    const BARS: u8 = 13;
    let lit = (f32::from(BARS) * (1. + db / SILENCE)).ceil();
    let bars = (0..BARS).map(|n| {
        let bar = div().w(px(2.6)).h(px(10.)).rounded(px(1.));
        bar.bg(match f32::from(n) < lit {
            true => signal(on, GREEN),
            false => signal(on, SILVER).opacity(0.38),
        })
    });
    let color = match db > 0. {
        true => gpui::rgb(TOO_LOUD).into(),
        false => signal(on, GREEN),
    };
    let number = div()
        .w(px(62.))
        .text_right()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(widgets::even_digits())
        .text_color(color)
        .child(t!("{db} dB", db = format!("{db:.1}").replace('-', "−")));
    div()
        .flex()
        .items_center()
        .justify_end()
        .child(word(name.into()))
        .child(div().flex().ml(px(8.)).gap(px(1.4)).children(bars))
        .child(number)
}

/// Above 0 dB.
const TOO_LOUD: u32 = 0xff8680;

/// Says that Freeze holds a sound, at the right end of the stage.
pub(super) fn held((x, y, w, _): Frame, on: bool) -> (Frame, Div) {
    let word = div()
        .text_right()
        .text_size(px(13.))
        .line_height(px(16.))
        .font_weight(FontWeight::BOLD)
        .text_color(signal(on, look::HELD_TEXT))
        .child(t!("Held"));
    ((x + w - 100., y + 43., 80., 16.), word)
}

/// How far the space steps back now, in the corner of the card of Ducking. Nothing below 0.05 dB.
pub(super) fn reduction((x, y, w, _): Frame, db: f32) -> Option<(Frame, Div)> {
    let says = parts::reduction::text(Some(db), true);
    let number = word(says)
        .text_right()
        .text_color(signal(true, look::GOLD))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(widgets::even_digits());
    (db >= 0.05).then_some(((x + w - 79., y + 7., 70., 16.), number))
}

/// The highest peak that one still sees: it falls 24 dB in a second, and 60 dB below full it is
/// gone.
#[derive(Default)]
pub(super) struct Peak(Option<(Instant, f32)>);

impl Peak {
    /// `peak` is that of the sound since the last time, 1 at 0 dB. Returns true if one sees another
    /// number now.
    pub(super) fn hear(&mut self, peak: f32, now: Instant) -> bool {
        let before = self.db();
        let fallen = self.0.map_or(f32::NEG_INFINITY, |(then, db)| {
            db - 24. * now.saturating_duration_since(then).as_secs_f32()
        });
        let db = fallen.max(20. * peak.log10());
        self.0 = (db > -SILENCE).then_some((now, db));
        before != self.db()
    }

    pub(super) fn db(&self) -> Option<f32> {
        self.0.map(|(_, db)| db)
    }
}

/// The reduction of the last 4 seconds, for a yellow strip from now, at the right, back.
#[derive(Default)]
pub(super) struct Last4s(VecDeque<(Instant, f32)>);

impl Last4s {
    const LONG: Duration = Duration::from_secs(4);
    /// Decibels from the top to the foot of the strip.
    const DEEP: f32 = 24.;

    /// Returns true while there is something to see, and once more when that has gone.
    pub(super) fn hear(&mut self, reduction: f32, now: Instant) -> bool {
        let was_seen = self.0.len() > 1;
        self.0.push_back((now, reduction));
        // The line begins at the left end, so the last one before it stays.
        while (self.0.get(1)).is_some_and(|(then, _)| now.duration_since(*then) >= Self::LONG) {
            self.0.pop_front();
        }
        let is_flat = self.0.iter().all(|(_, reduction)| *reduction < 0.05);
        if is_flat {
            self.0.drain(..self.0.len() - 1);
        }
        !is_flat || was_seen
    }

    /// From the left top corner of a strip of this size. Empty if nothing was reduced.
    pub(super) fn line(&self, width: f32, height: f32) -> Vec<(f32, f32)> {
        let Some(&(now, _)) = self.0.back().filter(|_| self.0.len() > 1) else {
            return Vec::new();
        };
        let long = Self::LONG.as_secs_f32();
        let place = |&(then, reduction): &(Instant, f32)| {
            let x = 1. - now.duration_since(then).as_secs_f32() / long;
            (width * x, height * (reduction / Self::DEEP).clamp(0., 1.))
        };
        let mut line: Vec<_> = self.0.iter().map(place).collect();
        if let [(x, y), (next_x, next_y), ..] = &mut line[..]
            && *x < 0.
        {
            *y += (*next_y - *y) * -*x / (*next_x - *x);
            *x = 0.;
        }
        line
    }
}

/// Where a hand that pulls to `x` is on the ruler of the picture. Up to `limit` that is under the
/// hand. Behind it a time doubles with each 90 points, counted from `start`, where it is 0.
pub(super) fn beyond(x: f64, limit: f64, start: f64) -> f64 {
    let far = (x - limit).max(0.);
    start + (x.min(limit) - start) * 2_f64.powf(far / 90.)
}

/// All of these that could be made.
pub(super) fn shapes(all: impl IntoIterator<Item = Option<Shape>>) -> Vec<Shape> {
    all.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axis_of_the_cuts_gives_back_each_frequency() {
        for n in 0..=200 {
            let hz = 20. * 1000_f64.powf(f64::from(n) / 200.);
            let back = CutAxis::hz(CutAxis::y(hz));
            assert!(
                (back / hz - 1.).abs() < 0.0001,
                "{hz} Hz comes back as {back}"
            );
        }
        // As high as in the landscape: 50 Hz at its floor and 16 kHz 86 points above.
        assert_eq!([50., 16_000.].map(|hz| CutAxis::y(hz).round()), [171., 85.]);
    }

    #[test]
    fn the_names_of_two_cuts_never_cover_each_other() {
        assert_eq!(apart([150., 90.]), [150., 90.]);
        assert_eq!(apart([110., 100.]), [120., 90.]);
        assert_eq!(apart([100., 110.]), [90., 120.]);
    }

    #[test]
    fn a_level_falls_24_db_a_second_and_goes_away() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut peak = Peak::default();
        assert!(!peak.hear(0., start) && peak.db().is_none());
        assert!(peak.hear(0.5, start));
        let first = peak.db().unwrap();
        assert!((first + 6.02).abs() < 0.01);
        // However often somebody asks.
        for ms in [10, 500, 1000] {
            assert!(peak.hear(0., after(ms)));
        }
        assert!((peak.db().unwrap() - first + 24.).abs() < 0.01);
        assert!(
            peak.hear(0.9, after(1010)),
            "a louder sound is there at once"
        );
        assert!((peak.db().unwrap() + 0.92).abs() < 0.01);
        assert!(peak.hear(0., after(4000)) && peak.db().is_none());
        assert!(!peak.hear(0., after(4010)), "nothing more to draw");
    }

    #[test]
    fn the_strip_forgets_what_is_older_than_4_seconds() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut strip = Last4s::default();
        assert!(!strip.hear(0., start) && strip.line(100., 24.).is_empty());
        assert!(strip.hear(12., after(1000)));
        assert!(strip.hear(0., after(2000)));
        assert_eq!(strip.line(100., 24.), [(50., 0.), (75., 12.), (100., 0.)]);
        // Half of the way down to the 12 dB has gone out at the left end.
        assert!(strip.hear(0., after(4500)));
        let line = strip.line(100., 24.);
        assert_eq!((line[0], line.len()), ((0., 6.), 4));
        assert!(strip.hear(0., after(6000)), "it is drawn once without them");
        assert!(strip.line(100., 24.).is_empty());
        assert!(!strip.hear(0., after(6100)));
    }

    #[test]
    fn a_time_behind_the_edge_doubles_with_each_90_points() {
        assert_eq!(beyond(500., 700., 200.), 500.);
        assert_eq!(beyond(790., 700., 200.), 1200.);
        assert_eq!(beyond(880., 700., 200.), 2200.);
    }
}

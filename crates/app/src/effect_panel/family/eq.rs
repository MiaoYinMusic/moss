//! The EQ window and what its numbers mean.

use super::*;
use crate::widgets::icons::Icon;
use crate::widgets::parameters::{Lines, name_of, value_of};
use gpui::rgb;
pub(in crate::effect_panel) use live::alone;
#[cfg(test)]
pub(in crate::effect_panel) use live::cannot_listen;
use live::{Analyzer, Eq};
use moss_effects::{EqBand, EqType};
use std::rc::Rc;

mod caption;
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod controls;
#[cfg(any(test, all(feature = "offscreen", feature = "capture")))]
pub(super) mod cost;
mod grips;
#[cfg(test)]
mod grips_tests;
mod live;
mod pictures;
mod plot;
#[cfg(test)]
mod plot_tests;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod tests;

const OUTPUT_GAIN: u16 = 0;
const AUTO_GAIN: u16 = 1;
const AMOUNT: u16 = 2;

const BANDS: [EqBand; 8] = [
    EqBand::of(1),
    EqBand::of(2),
    EqBand::of(3),
    EqBand::of(4),
    EqBand::of(5),
    EqBand::of(6),
    EqBand::of(7),
    EqBand::of(8),
];

const HUES: [f32; 8] = [212., 152., 32., 300., 190., 340., 92., 10.];

const TYPES: [Icon; 7] = [
    Icon::EqBell,
    Icon::EqLowShelf,
    Icon::EqHighShelf,
    Icon::EqLowCut,
    Icon::EqHighCut,
    Icon::EqNotch,
    Icon::EqTilt,
];

const CHANNELS: [Icon; 5] = [
    Icon::EqStereo,
    Icon::EqLeft,
    Icon::EqRight,
    Icon::EqMid,
    Icon::EqSide,
];

const LAYOUT: Layout = Layout::PLAIN.with_preset_width(330.);

pub(in crate::effect_panel) const EQ: Family = Family {
    sizes: |_| &[LAYOUT],
    title: controls::title,
    aside: |_| None,
    stage: controls::stage,
    cards: controls::cards,
    notes,
    live: || Box::new(Eq::default()),
    sketch: pictures::sketch,
    own: None,
};

pub(in crate::effect_panel) fn chosen(open: Open) -> EqBand {
    match open.chosen {
        Some(n @ 1..=8) => EqBand::of(n as u16),
        _ => BANDS[4],
    }
}

/// From 1 to 8, as one sees it.
fn number(band: EqBand) -> u16 {
    band.on / 100
}

fn index(band: EqBand) -> usize {
    usize::from(number(band) - 1)
}

fn color(band: usize, on: bool) -> Hsla {
    if on {
        gpui::hsla(HUES[band] / 360., 0.7, 0.72, 1.)
    } else {
        look::signal(false, look::SILVER)
    }
}

fn sign(shape: Icon, ink: Hsla) -> Div {
    div().relative().w(px(26.)).h(px(16.)).child(
        widgets::icons::icon(shape, 26., ink)
            .absolute()
            .top(px(-5.))
            .left_0(),
    )
}

fn parameter(id: u16) -> &'static Parameter {
    Effect::Eq.parameter(id).expect("a number of the EQ")
}

/// A band of this type does not follow the sound.
fn is_still(kind: f64) -> bool {
    !EqType::of(kind).can_move()
}

/// To a tenth, and never "−0".
fn decibels(value: f64) -> String {
    let tenths = (value * 10.).round() / 10. + 0.;
    t!("{db} dB", db = tenths.to_string().replace('-', "−"))
}

/// As many digits as have room everywhere.
fn short(p: &Parameter, value: f64) -> String {
    let size = value.abs().max(1.).log10().floor() as i32;
    let step = 10_f64.powi(size - 2);
    value_of(p, (value / step).round() * step)
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let mut notes = BTreeMap::<u16, Note>::new();
    let band = chosen(shown.open);
    let set = |id| shown.values[&id];
    let heard = |id| shown.heard[&id];
    let kind = EqType::of(heard(band.kind));
    let ink = color(index(band), shown.is_on && set(band.on) != 0.);

    for id in BANDS.map(|band| band.on).into_iter().chain(band.ids()) {
        notes.entry(id).or_default().grouped = true;
    }
    for (id, signs) in [(band.kind, &TYPES[..]), (band.channels, &CHANNELS[..])] {
        let note = notes.entry(id).or_default();
        note.lines = Lines::Signs(Rc::new(move |item| sign(signs[item], ink)));
    }
    let [frequency, q] = [band.frequency, band.q];
    let moving = [band.range, band.threshold, band.attack, band.release];
    let long = [frequency, band.gain, q, OUTPUT_GAIN, AMOUNT];
    for id in long.into_iter().chain(moving) {
        let p = parameter(id);
        let (exact, says) = (value_of(p, set(id)), short(p, set(id)));
        if says != exact {
            let note = notes.entry(id).or_default();
            note.tip = Some(format!("{} {exact}", name_of(p)));
            note.says = Some(says);
        }
    }
    if kind == EqType::Notch {
        notes.entry(band.gain).or_default().quiet = Some(t!("A notch has no Gain"));
    }
    notes.entry(q).or_default().quiet = match kind {
        EqType::Tilt => Some(t!("A tilt has no Q")),
        kind if kind.is_cut() && parameter(band.slope).item(heard(band.slope)) == 0 => {
            Some(t!("A 6 dB/oct cut has no Q"))
        }
        _ => None,
    };
    if !kind.can_move() {
        for id in moving {
            notes.entry(id).or_default().quiet = Some(t!("Dynamics work with bells and shelves"));
        }
    }
    if heard(AUTO_GAIN) != 0. {
        let gain = plot::curve(shown.heard, shown.song.rate).auto_gain();
        notes.entry(AUTO_GAIN).or_default().also = Some(decibels(gain));
    }
    notes
}

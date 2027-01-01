//! Sounds, windows and measurements for the tests of dynamics.

use super::bench::Bench;
use super::*;
use crate::effect_panel::family::{Open, example::tests::open_example};
use gpui::{TestAppContext, VisualTestContext};
use std::cell::Cell;

const DEVICES: [(Effect, &Family); 4] = [
    (Effect::Compressor, &compressor::COMPRESSOR),
    (Effect::Limiter, &limiter::LIMITER),
    (Effect::Gate, &gate::GATE),
    (Effect::Gain, &gain::GAIN),
];

pub(super) fn values(device: Face, changes: &[(u16, f64)]) -> BTreeMap<u16, f64> {
    let usual = device.parameters().iter().map(|p| (p.id, p.default));
    usual.chain(changes.iter().copied()).collect()
}

/// The sides are a quarter of a wave apart, so the peak of a slice is always that of the tone.
pub(super) fn tone(db: f64) -> impl Fn(i64) -> [f32; 2] {
    tone_at(db, 1000.)
}

pub(super) fn tone_at(db: f64, hertz: f64) -> impl Fn(i64) -> [f32; 2] {
    let gain = 10_f64.powf(db / 20.);
    move |frame| {
        let turn = std::f64::consts::TAU * hertz * frame as f64 / bench::RATE;
        [turn.sin(), turn.cos()].map(|x| (x * gain) as f32)
    }
}

pub(super) fn silence(_: i64) -> [f32; 2] {
    [0.; 2]
}

pub(super) fn peak(sound: &[[f32; 2]]) -> f64 {
    let peak = sound
        .iter()
        .flatten()
        .fold(0_f32, |most, x| most.max(x.abs()));
    20. * f64::from(peak).log10()
}

pub(super) fn open<'a>(
    cx: &'a mut TestAppContext,
    device: Face,
    family: &'static Family,
    changes: &[(u16, f64)],
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    let (panels, cx) = open_example(cx, device, family);
    set(&panels, device, changes, cx);
    (panels, cx)
}

pub(super) fn set(
    panels: &Entity<Panels>,
    device: Face,
    changes: &[(u16, f64)],
    cx: &mut VisualTestContext,
) {
    panels.update(cx, |panels, cx| {
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut data = family::preview::data(device, 7, sound);
        data.automated.clear();
        data.values = values(device, changes);
        panels.set_data(vec![data], cx);
    });
    paint(cx);
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

pub(super) fn parameters(
    panels: &Entity<Panels>,
    cx: &mut VisualTestContext,
) -> Entity<Parameters> {
    cx.read(|cx| {
        let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
        panel.parameters.clone()
    })
}

/// A test window has no font. Allow all of the size for a Chinese letter and 0.6 for others.
pub(super) fn width(text: &str, size: f32) -> f32 {
    let letters = text.chars();
    let wide = letters.map(|letter| if letter < '\u{2e80}' { 0.6 } else { 1. });
    wide.sum::<f32>() * size
}

pub(super) fn room(id: &str, cx: &mut VisualTestContext) -> f32 {
    let place = cx.debug_bounds(id.to_owned().leak());
    f32::from(
        place
            .unwrap_or_else(|| panic!("{id} is not drawn"))
            .size
            .width,
    )
}

/// The other tests count the pictures that are made. This one is about drawing the window at all.
#[test]
fn a_window_asks_for_nothing_in_silence_while_the_song_stands() {
    for (effect, family) in DEVICES {
        let mut own = (family.live)();
        let mut bench = Bench::new(effect, &values(Face::Fx(effect), &[]));
        let mut hear = |bench: &Bench| bench.tell(|news| own.hear(news, Open::default()));
        hear(&bench);
        bench.play(4096, &tone(-6.), None);
        assert!(hear(&bench).pictures, "{effect:?}");
        bench.stand(9_600, &silence);
        hear(&bench);
        for _ in 0..10 {
            bench.stand(1_600, &silence);
            let wants = hear(&bench);
            assert!(!wants.pictures && !wants.controls, "{effect:?}");
        }
    }
}

/// Noise as a room or a cable has it, once below what counts as a sound and once above it. Then the
/// levels of the track move as well, and with them the window is drawn in any case.
#[test]
fn a_quiet_input_that_is_open_asks_for_no_picture() {
    const FRAMES: usize = 1_440; // The program reads every 30 ms.
    const READINGS: usize = 333;
    for (effect, family) in DEVICES {
        for (level, has_peaks) in [(-76., "below -60"), (-62., "near -50")] {
            let mut own = (family.live)();
            let mut bench = Bench::new(effect, &values(Face::Fx(effect), &[]));
            let mut hear = |bench: &Bench| bench.tell(|news| own.hear(news, Open::default()));
            hear(&bench);
            let gain = 10_f64.powf(level / 20.);
            // The song's frame stands still, but the input has a fresh sample at every frame.
            let frame = Cell::new(0);
            let noise = move |_| {
                let n = 12 * frame.replace(frame.get() + 1);
                let side = |side| (n..n + 12).map(|n| bench::noise(n, side)).sum::<f64>();
                [0, 1].map(|n| (0.5 * gain * side(n)) as f32)
            };
            let mut asked = 0;
            for _ in 0..READINGS {
                bench.stand(FRAMES, &noise);
                let wants = hear(&bench);
                asked += usize::from(wants.pictures || wants.controls);
            }
            println!("{effect:?}, peaks {has_peaks} dB: {asked} pictures in {READINGS} readings");
            // The song comes to rest in the first one.
            assert!(asked <= 1 || level > -70., "{effect:?}");
        }
    }
}

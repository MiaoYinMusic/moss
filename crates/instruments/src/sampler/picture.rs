//! A picture of Drive, Sample Rate and Bits: what they make of a sine.

use super::{tone::driven, wear::Wear};
use moss_sound_kit::sine;

/// So many frames of a file are in the picture.
const SHOWN: f64 = 96.;
/// So many of them are one turn of the sine, which has 800 Hz and is as loud as it can be.
const TURN: usize = 60;

/// The sine as it is in the file, and as a voice plays it at its root: 1.6 turns, each in so many
/// columns. Drive is in decibels and `rate` in Hertz. A voice rounds the corners of the steps off,
/// within a frame or two.
pub fn worn(drive: f64, rate: f64, bits: f64, columns: usize) -> [Vec<f32>; 2] {
    let wave = |frame: f64| sine(frame / TURN as f64) as f32;
    let turn: Vec<_> = (0..TURN).flat_map(|i| [wave(i as f64); 2]).collect();
    let drive = driven(drive, &turn);
    let wear = Wear::at(rate, bits);
    let share = wear.share(1.);
    let frames = (0..columns).map(|column| SHOWN * column as f64 / columns as f64);
    let (before, after) = frames
        .map(|frame| {
            let begun = (frame / wear.length()).floor();
            let held = wave((begun + 0.5) * wear.length());
            let [plain, held] = wear.round([wave(frame), held]);
            (wave(frame), drive(plain + (held - plain) * share))
        })
        .unzip();
    [before, after]
}

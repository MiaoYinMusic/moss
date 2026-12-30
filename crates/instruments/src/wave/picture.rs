//! Pictures of what sounds, for the window. They come out of the same code, and may build a
//! table, so not on the audio thread.

use super::{
    osc::{Aim, Oscillator, Room, UNISON, Warp},
    step::STEP,
    tables::{self, FRAMES, Table},
};
use moss_sound_kit::octaves;

/// What an oscillator reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    /// The place in the menu Table.
    pub table: usize,
    /// In percent, as the knob.
    pub position: f64,
    /// In semitones. Only the way from one oscillator to the other counts.
    pub pitch: f64,
}

/// One that only a newer Moss has sounds like the first.
fn table(number: usize) -> &'static Table {
    let table = tables::build(number).or_else(|| tables::build(0));
    table.expect("the first table is always there")
}

/// One cycle of an oscillator from Phase 0, in so many points. `warp` is the place in the
/// menu, `amount` in percent. Only FM hears the other oscillator.
pub fn cycle(wave: Wave, warp: usize, amount: f64, other: Wave, points: usize) -> Vec<f32> {
    let position = |wave: Wave| (wave.position * 0.01 * (FRAMES - 1) as f64) as f32;
    let ratio = octaves((other.pitch - wave.pitch) / 12.);
    let increment = 4294967296. / points.max(1) as f64;
    let aim = Aim {
        table: table(wave.table),
        warp: *Warp::ALL.get(warp).unwrap_or(&Warp::Off),
        position: position(wave),
        amount: amount as f32 * 0.01,
        increment: [increment as u32; UNISON],
        left: [1.; UNISON],
        right: [1.; UNISON],
        other_table: table(other.table),
        other_position: position(other),
        other_increment: [(increment * ratio) as u32; UNISON],
    };
    let mut oscillator = Oscillator::new(&[0], aim);
    let mut room = Room::default();
    let mut all = Vec::with_capacity(points);
    while all.len() < points {
        let [mut left, mut right] = [[0.; STEP]; 2];
        oscillator.render(0, STEP, &mut room, &mut left, &mut right);
        oscillator.next(aim);
        all.extend(left);
    }
    all.truncate(points);
    // A note needs a moment before nothing of its constant part is left.
    let mean = all.iter().sum::<f32>() / points as f32;
    all.iter_mut().for_each(|x| *x -= mean);
    all
}

/// So many waves of a table from Position 0 to 100 %, each in so many points.
pub fn table_picture(table: usize, frames: usize, points: usize) -> Vec<Vec<f32>> {
    let last = frames.saturating_sub(1).max(1) as f64;
    let wave = |frame| Wave {
        table,
        position: 100. * frame as f64 / last,
        pitch: 0.,
    };
    let picture = |frame| cycle(wave(frame), 0, 0., wave(frame), points);
    (0..frames).map(picture).collect()
}

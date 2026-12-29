//! Pictures of what sounds, for the window. They come out of the same code, and may build a
//! table, so not on the audio thread.

use super::{
    filter::filter_response,
    noise::Noise,
    osc::{Aim, Oscillator, Room, UNISON, Warp},
    step::STEP,
    tables::{self, FRAMES, Table},
    transform::transform,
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

/// A wave of a table at a position in percent, for a list of all: it is not built for that. Its
/// loudest point is 1, and the number of points has to be a power of two.
pub fn table_sketch(table: usize, position: f64, points: usize) -> Vec<f32> {
    tables::sketch(table, position * 0.01, points)
}

/// The noise of a voice in so many points. `color` is the place in the menu.
pub fn noise(color: usize, points: usize) -> Vec<f32> {
    let mut noise = Noise::new(5);
    (0..points).map(|_| noise.sample(color)).collect()
}

/// What the filter makes of a cycle that comes so many times in a second. The number of its
/// points has to be a power of two. The other numbers are those of [`filter_response`].
pub fn filtered(cycle: &[f32], kind: usize, cutoff: f64, resonance: f64, hertz: f64) -> Vec<f32> {
    let points = cycle.len();
    let mut wave: Vec<_> = cycle.iter().map(|x| [f64::from(*x), 0.]).collect();
    transform(&mut wave, -1.);
    for k in 0..=points / 2 {
        let loud = filter_response(kind, cutoff, resonance, hertz * k as f64);
        let gain = octaves(loud / (20. * std::f64::consts::LOG10_2)) / points as f64;
        wave[k] = wave[k].map(|x| x * gain);
        if k > 0 && k < points / 2 {
            wave[points - k] = wave[points - k].map(|x| x * gain);
        }
    }
    transform(&mut wave, 1.);
    wave.iter().map(|[x, _]| *x as f32).collect()
}

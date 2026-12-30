//! Metal: one period of a spectrum with very many lines, in six bands.
//!
//! A cymbal has more modes than anybody can count, and each hit wakes them in another way. Here
//! each hit begins at another place of the period, and each band dies away in its own time.

use super::{
    body::LONGEST,
    chance::Chance,
    noise::{Grains, Rise},
    step::{FRAMES, Fall, Lane, Line, Slope},
};
use crate::wave::{scatter, transform};
use moss_sound_kit::{log2, octaves, sine};
use std::sync::OnceLock;

pub const BANDS: usize = 6;
/// A period, at 96 kHz. 1.37 seconds.
const PERIOD: usize = 1 << 17;
const TABLE_RATE: f64 = 96000.;
/// Where one band goes over into the next, within half an octave.
const CUTS: [f64; BANDS - 1] = [1200., 3200., 7500., 10600., 13600.];
/// Nothing of a band is higher.
const TOPS: [f64; BANDS] = [1500., 4000., 9000., 12600., 16000., 17600.];
/// The right side reads so many frames later. With half of a period, half of the lines would be
/// the same on both sides, and the others would vanish in mono.
const APART: u64 = 50_066;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metal {
    /// Lines everywhere, as of a plate.
    Plate,
    /// The harmonics of six squares, as in the drum machines of the eighties.
    Squares,
}

pub struct Table {
    /// The bands of a frame beside each other. The last two are empty.
    frames: Box<[[f32; 8]; PERIOD + 3]>,
    /// How strong each band is.
    powers: [f64; BANDS],
}

static TABLES: [OnceLock<Table>; 2] = [const { OnceLock::new() }; 2];

/// For the audio thread. `None` until somebody has built it.
pub fn ready(metal: Metal) -> Option<&'static Table> {
    TABLES[metal as usize].get()
}

/// Takes some ten milliseconds the first time, so never on the audio thread. It stays until Moss
/// quits.
pub fn build(metal: Metal) -> &'static Table {
    TABLES[metal as usize].get_or_init(|| make(metal))
}

/// A line of the spectrum: its place among the harmonics of the period, its frequency, its level
/// and where in its cycle it begins.
type Partial = (usize, f64, f64, f64);

const HIGHEST: f64 = 17500.;

fn partials(metal: Metal) -> Vec<Partial> {
    let place = |hertz: f64| (hertz * PERIOD as f64 / TABLE_RATE + 0.5) as usize;
    let draw = |n: u32| f64::from(scatter(n)) / 4_294_967_296.;
    let mut all = Vec::new();
    match metal {
        Metal::Plate => {
            for m in 0.. {
                let hertz = 260. + 15.2 * f64::from(m) + 30. * (draw(1000 + m) - 0.5);
                if hertz > HIGHEST {
                    break;
                }
                let level = octaves(-0.1 * log2(hertz / 1000.)) * (0.3 + 0.7 * draw(10_000 + m));
                all.push((place(hertz), hertz, 0.03 * level, draw(20_000 + m)));
            }
        }
        Metal::Squares => {
            for (n, hertz) in (0..).zip([205.3, 304.4, 369.6, 522.7, 540., 800.]) {
                for harmonic in 1..=(HIGHEST / hertz) as usize {
                    let number = harmonic as f64;
                    // A pulse that is up for 48 % of its cycle.
                    let level = sine(0.5 * number * 0.4798) / number;
                    let phase = draw(500 + n) * number;
                    let place = place(hertz) * harmonic;
                    all.push((place, hertz * number, 0.12 * level, phase));
                }
            }
        }
    }
    all
}

/// How much of a line belongs to a band. All bands together have the whole line.
fn share(band: usize, hertz: f64) -> f64 {
    let above = |cut: &f64| {
        let way = (2. * log2(hertz / cut) + 0.5).clamp(0., 1.);
        0.5 - 0.5 * sine(0.5 * way + 0.25)
    };
    let from: f64 = CUTS[..band].iter().map(above).product();
    from * (1. - CUTS.get(band).map_or(0., above))
}

fn make(metal: Metal) -> Table {
    let partials = partials(metal);
    let mut table = vec![[0_f32; 8]; PERIOD + 3];
    for pair in 0..BANDS / 2 {
        // Two bands in one transform: the real part of the wave, and the imaginary one.
        let mut wave = vec![[0.; 2]; PERIOD];
        for (place, hertz, level, phase) in &partials {
            let [a, b] = [0, 1].map(|n| 0.5 * level * share(2 * pair + n, *hertz));
            let [x, y] = [sine(phase + 0.25), sine(*phase)];
            let first = &mut wave[*place];
            *first = [first[0] + a * x - b * y, first[1] + a * y + b * x];
            let last = &mut wave[PERIOD - place];
            *last = [last[0] + a * x + b * y, last[1] - a * y + b * x];
        }
        transform(&mut wave, 1.);
        for (i, row) in table.iter_mut().enumerate() {
            let [a, b] = wave[(i + PERIOD - 1) % PERIOD];
            (row[2 * pair], row[2 * pair + 1]) = (a as f32, b as f32);
        }
    }
    let power = |band| {
        let lines = partials
            .iter()
            .map(|(_, hertz, level, _)| level * share(band, *hertz));
        lines.map(|level| 0.5 * level * level).sum()
    };
    Table {
        frames: table.try_into().expect("it has this length"),
        powers: std::array::from_fn(power),
    }
}

#[derive(Debug)]
pub struct Cymbal {
    pub metal: Metal,
    /// How much higher it is than the table.
    pub pitch: f64,
    pub gains: [f64; BANDS],
    /// To -60 dB.
    pub seconds: [f64; BANDS],
    /// The time constant with which the upper four come. A cymbal needs a moment for them.
    pub rises: f64,
    /// The time constant of the energy of grains that shake it, or 0.
    pub shaken: f64,
}

/// What knobs and the hit make of it in this step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinesAim {
    pub pitch: f64,
    /// Times the seconds.
    pub decay: f64,
    /// How much louder the highest band gets and how much softer the lowest, in decibels.
    pub tilt: f64,
}

pub struct Lines {
    cymbal: &'static Cymbal,
    table: &'static Table,
    /// Of both sides, in frames of the table. The lower half is what lies between two.
    places: [u64; 2],
    speed: u64,
    gains: [Line; BANDS],
    falls: [Fall; BANDS],
    slopes: [Slope; BANDS],
    rise: Rise,
    grains: Option<Grains>,
    is_new: bool,
    most: f32,
}

/// Beside the grains, the plate itself is so loud.
const PLATE_IN_GRAINS: f32 = 0.4;

impl Lines {
    /// `None` if nobody has built its table.
    pub fn new(cymbal: &'static Cymbal, chance: &Chance, waits: u32, rate: f64) -> Option<Self> {
        let start = u64::from(chance.stream(4)) % PERIOD as u64;
        let grains = [0.0005, cymbal.shaken];
        Some(Self {
            cymbal,
            table: ready(cymbal.metal)?,
            places: [start << 32, (start + APART) << 32],
            speed: 0,
            gains: Default::default(),
            falls: [Fall::new(waits); BANDS],
            slopes: Default::default(),
            rise: Rise::new(0.25, cymbal.rises, rate),
            grains: (cymbal.shaken > 0.)
                .then(|| Grains::new(grains, waits, chance.stream(3), rate)),
            is_new: true,
            most: 1.,
        })
    }

    pub fn aim(&mut self, aim: &LinesAim, rate: f64) {
        let cymbal = self.cymbal;
        let pitch = cymbal.pitch * aim.pitch;
        self.speed = (pitch * TABLE_RATE / rate * 4_294_967_296.) as u64;
        let mut gains = cymbal.gains;
        for (band, gain) in gains.iter_mut().enumerate() {
            *gain *= crate::db(aim.tilt * (2. * band as f64 / (BANDS - 1) as f64 - 1.));
        }
        for (gain, top) in gains.iter_mut().zip(TOPS) {
            // It goes away before its highest line comes to the half of the rate.
            let room = 1. - top * pitch / (0.5 * rate);
            *gain *= (room / 0.12).clamp(0., 1.);
        }
        // What is brighter must not be louder, and what has lost a band not much softer.
        let energy = |gains: &[f64; BANDS]| -> f64 {
            let bands = gains.iter().zip(&cymbal.seconds).zip(&self.table.powers);
            bands
                .map(|((gain, seconds), power)| gain * gain * seconds * power)
                .sum()
        };
        let keep = energy(&cymbal.gains) / energy(&gains).max(1e-30);
        let keep = keep.sqrt().min(4.);
        for band in 0..BANDS {
            let gain = (gains[band] * keep) as f32;
            self.gains[band] = if self.is_new {
                Line::still(gain)
            } else {
                self.gains[band].then(gain)
            };
            let seconds = (cymbal.seconds[band] * aim.decay).min(LONGEST);
            self.slopes[band] = Slope::new(seconds, rate);
        }
        if let Some(grains) = &mut self.grains {
            grains.aim(cymbal.shaken, aim.decay, rate);
        }
        self.is_new = false;
    }

    /// Adds the middle and the side.
    pub fn render(&mut self, gain: Line, middle: &mut Lane, side: &mut Lane) {
        let rise = self.rise.next();
        // The level of each band at the first frame, and how much it moves.
        let (mut levels, mut moves, mut open) = ([0_f32; 8], [0_f32; 8], [0_f32; 8]);
        self.most = 0.;
        for band in 0..BANDS {
            let fall = self.falls[band].next(self.slopes[band]);
            let rise = if band < 2 { Line::still(1.) } else { rise };
            let plate = if self.grains.is_some() {
                PLATE_IN_GRAINS
            } else {
                1.
            };
            let gains = self.gains[band];
            let from = gains.at(0) * fall.at(0) * rise.at(0) * plate;
            let to = gains.end() * fall.end() * rise.end() * plate;
            levels[band] = from;
            moves[band] = (to - from) * (1. / FRAMES as f32);
            open[band] = gains.end();
            self.gains[band] = Line::still(gains.end());
            self.most = self.most.max(gains.end() * fall.end());
        }
        let grains = self.grains.as_mut().map(Grains::render);
        if let Some(grains) = &self.grains {
            self.most = self.most.max(grains.most());
        }
        for i in 0..FRAMES {
            let mut weights = [0.; 8];
            for b in 0..8 {
                weights[b] = levels[b] + moves[b] * i as f32;
            }
            if let Some(grains) = &grains {
                for b in 0..8 {
                    weights[b] += open[b] * grains[i];
                }
            }
            // Both sides are whole frames apart, so they have the same way between two frames.
            let c = cubic((self.places[0] as u32 >> 8) as i32 as f32 * (1. / 16_777_216.));
            let [a, b] = self.places.map(|place| {
                let frame = (place >> 32) as usize & (PERIOD - 1);
                read(&self.table.frames[frame..], &c, &weights)
            });
            let gain = gain.at(i);
            middle[i] += 0.5 * (a + b) * gain;
            side[i] += 0.2 * (a - b) * gain;
            self.places = self.places.map(|place| place.wrapping_add(self.speed));
        }
    }

    /// The loudest that is still to come, about.
    pub fn most(&self) -> f32 {
        self.most
    }
}

/// How much a cubic curve has of each of four frames, `t` behind the second.
#[inline(always)]
fn cubic(t: f32) -> [f32; 4] {
    [
        ((2. - t) * t - 1.) * t * 0.5,
        ((3. * t - 5.) * t * t + 2.) * 0.5,
        ((4. - 3. * t) * t + 1.) * t * 0.5,
        (t - 1.) * t * t * 0.5,
    ]
}

#[inline(always)]
fn read(frames: &[[f32; 8]], c: &[f32; 4], weights: &[f32; 8]) -> f32 {
    let Some([p, q, r, s]) = frames.first_chunk() else {
        return 0.;
    };
    let mut each = [0.; 8];
    for b in 0..8 {
        each[b] = (p[b] * c[0] + q[b] * c[1] + r[b] * c[2] + s[b] * c[3]) * weights[b];
    }
    let [a, b, c, d] = [0, 1, 2, 3].map(|n| each[n] + each[n + 4]);
    (a + c) + (b + d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_together_are_all_lines() {
        for metal in [Metal::Plate, Metal::Squares] {
            let partials = partials(metal);
            let table = &build(metal).frames;
            for frame in [0, 1, 777, 50_000, PERIOD - 1] {
                let wanted: f64 = (partials.iter())
                    .map(|(place, _, level, phase)| {
                        let cycles = (place * frame % PERIOD) as f64 / PERIOD as f64;
                        level * sine(cycles + phase + 0.25)
                    })
                    .sum();
                let sum: f32 = table[frame + 1].iter().sum();
                assert!((f64::from(sum) - wanted).abs() < 1e-5, "{sum} {wanted}");
            }
            // A cubic at the end of the period never has to go around.
            assert_eq!(table[0], table[PERIOD]);
            assert_eq!(table[1..3], table[PERIOD + 1..]);
        }
    }

    #[test]
    fn nothing_of_a_band_is_over_its_top() {
        for (band, top) in TOPS.into_iter().enumerate().take(BANDS - 1) {
            assert!(share(band, top) < 0.003, "{band}");
            let sum: f64 = (0..BANDS).map(|band| share(band, top)).sum();
            assert!((sum - 1.).abs() < 1e-9, "{band}");
        }
    }

    /// Against the lines themselves, as far as this rate can hold them.
    #[test]
    fn metal_has_few_wrong_tones() {
        static ALL: Cymbal = Cymbal {
            metal: Metal::Plate,
            pitch: 1.,
            gains: [1.; BANDS],
            seconds: [10.; BANDS],
            rises: 0.,
            shaken: 0.,
        };
        build(Metal::Plate);
        let partials = partials(Metal::Plate);
        for rate in [44100., 48000.] {
            for tune in [0., 5., 12.] {
                // It does not fall while one looks.
                let chance = Chance::new(0, 0, 0.);
                let mut lines = Lines::new(&ALL, &chance, u32::MAX, rate).unwrap();
                let aim = LinesAim {
                    pitch: octaves(tune / 12.),
                    decay: 1.,
                    tilt: 0.,
                };
                lines.aim(&aim, rate);
                let gains = lines.gains.map(|gain| f64::from(gain.end()));
                let speed = lines.speed as f64 / 4_294_967_296. / PERIOD as f64;
                let start = (lines.places[0] >> 32) as f64 / PERIOD as f64;
                let heard = partials
                    .iter()
                    .filter(|(place, ..)| *place as f64 * speed < 0.5);
                let heard: Vec<_> = heard
                    .map(|(place, hertz, level, phase)| {
                        let gain = |band: usize| gains[band] * share(band, *hertz);
                        let level = level * (0..BANDS).map(gain).sum::<f64>();
                        (*place as f64, level, phase + 0.25)
                    })
                    .collect();
                let (mut wrong, mut all) = (0., 0.);
                for step in 0..16 {
                    let [mut middle, mut side] = [[0.; FRAMES]; 2];
                    lines.render(Line::still(1.), &mut middle, &mut side);
                    for i in 0..FRAMES {
                        let cycles = start + (step * FRAMES + i) as f64 * speed;
                        let wanted: f64 = (heard.iter())
                            .map(|(place, level, phase)| {
                                let turned = (place * cycles + phase).rem_euclid(1.);
                                level * sine(turned)
                            })
                            .sum();
                        let left = f64::from(middle[i] + side[i] / 0.4);
                        wrong += (left - wanted).powi(2);
                        all += wanted * wanted;
                    }
                }
                let wrong = 10. * f64::log10(wrong / all);
                assert!(wrong < -38., "{rate} Hz, Tune {tune}: {wrong:.1} dB");
            }
        }
    }

    /// Two computers have to read the same numbers.
    #[test]
    fn each_computer_makes_the_same_tables() {
        let hash = |metal| {
            let numbers = build(metal).frames.iter().flatten();
            let bytes = numbers.flat_map(|x| x.to_bits().to_le_bytes());
            bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
        };
        let hashes = [Metal::Plate, Metal::Squares].map(hash);
        assert_eq!(
            hashes,
            [0x1764c9581006cfbb, 0x87eede66d593d1e6],
            "{hashes:#x?}"
        );
    }
}

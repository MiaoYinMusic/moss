//! Two bars of music for the presets and for listening, played by a few lines of arithmetic. All
//! parts fit together and go round without a seam. Each has its peak at -6 dBFS.

pub mod clips;
mod ensembles;
pub mod takes;

use super::RATE;
pub use ensembles::{choir, lead_guitar, percussion, strings};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

pub type Sound = Vec<[f64; 2]>;

/// At 120 BPM.
pub const FRAMES: usize = 192_000;
const BEAT: f64 = 0.5;

struct Noise(u32);
impl Noise {
    /// From -1 to 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.0 as i32) / 2147483648.
    }
}

/// A state variable filter. It gives the low, the middle and the high part.
struct Filter {
    g: f64,
    k: f64,
    states: [f64; 2],
}
impl Filter {
    fn new(hz: f64, q: f64) -> Self {
        Self {
            g: (PI * hz / RATE).tan(),
            k: 1. / q,
            states: [0.; 2],
        }
    }
    fn tick(&mut self, x: f64) -> [f64; 3] {
        let [a, b] = &mut self.states;
        let middle = (*a + self.g * (x - *b)) / (1. + self.g * (self.g + self.k));
        let low = *b + self.g * middle;
        (*a, *b) = (2. * middle - *a, 2. * low - *b);
        [low, self.k * middle, x - self.k * middle - low]
    }
}

/// What is below this frequency.
pub fn low(hz: f64) -> impl FnMut(f64) -> f64 {
    let mut filter = Filter::new(hz, FRAC_1_SQRT_2);
    move |x| filter.tick(x)[0]
}

/// Takes the edge from a jump of the height 2 at phase 0, so that it has few aliases.
fn soften(phase: f64, step: f64) -> f64 {
    if phase < step {
        let x = phase / step;
        2. * x - x * x - 1.
    } else if phase > 1. - step {
        let x = (phase - 1.) / step;
        x * x + 2. * x + 1.
    } else {
        0.
    }
}

struct Oscillator(f64);
impl Oscillator {
    fn saw(&mut self, hz: f64) -> f64 {
        self.0 = (self.0 + hz / RATE).fract();
        2. * self.0 - 1. - soften(self.0, hz / RATE)
    }
    /// The flow of air through a throat that opens and shuts, as a change (Rosenberg 1971).
    fn throat(&mut self, hz: f64) -> f64 {
        const OPENS: f64 = 0.4;
        const SHUTS: f64 = 0.16;
        self.0 = (self.0 + hz / RATE).fract();
        let p = self.0;
        let flow = if p < OPENS {
            0.4 * (PI * p / OPENS).sin()
        } else if p < OPENS + SHUTS {
            -(PI * 0.5 * (p - OPENS) / SHUTS).sin()
        } else {
            0.
        };
        flow + 0.5 * soften((p - OPENS - SHUTS).rem_euclid(1.), hz / RATE)
    }
}

fn hz(key: i32) -> f64 {
    440. * (f64::from(key - 69) / 12.).exp2()
}

fn silence() -> Sound {
    vec![[0.; 2]; FRAMES]
}

/// Adds a sound that begins on a beat. `pan` goes from -1 to 1. `play` gets the time in seconds.
fn add(to: &mut Sound, beat: f64, seconds: f64, pan: f64, mut play: impl FnMut(f64) -> f64) {
    let first = (beat * BEAT * RATE) as usize;
    let sides = [1. - pan.max(0.), 1. + pan.min(0.)];
    for i in 0..(seconds * RATE) as usize {
        let t = i as f64 / RATE;
        // No sound ends with a click.
        let x = play(t) * ((seconds - t) / 0.01).min(1.);
        let frame = &mut to[(first + i) % FRAMES];
        for (sample, side) in frame.iter_mut().zip(sides) {
            *sample += x * side;
        }
    }
}

fn even(mut sound: Sound) -> Sound {
    let peak = sound.iter().flatten().fold(0_f64, |a, x| a.max(x.abs()));
    sound.iter_mut().flatten().for_each(|x| *x *= 0.5 / peak);
    sound
}

fn together(parts: &[(&Sound, f64)]) -> Sound {
    let mut all = silence();
    for (part, volume) in parts {
        for (to, from) in all.iter_mut().zip(*part) {
            to[0] += volume * from[0];
            to[1] += volume * from[1];
        }
    }
    even(all)
}

/// The lowest frequencies at which a mouth rings, for five vowels (Peterson and Barney 1952).
const HIGH_VOICE: [[f64; 3]; 5] = [
    [850., 1220., 2810.],
    [610., 2330., 2990.],
    [310., 2790., 3310.],
    [590., 920., 2710.],
    [370., 950., 2670.],
];
const LOW_VOICE: [[f64; 3]; 5] = [
    [730., 1090., 2440.],
    [530., 1840., 2480.],
    [270., 2290., 3010.],
    [570., 840., 2410.],
    [300., 870., 2240.],
];

/// How loud an S sound is against the vowels in recorded speech.
const S: f64 = 0.14;

/// One syllable. The louder it is, the sharper. If `s` is above 0, it begins with an S sound as
/// loud as that.
fn syllable(to: &mut Sound, beat: f64, beats: f64, key: f64, mouth: [f64; 3], loud: f64, s: f64) {
    let mut noise = Noise(beat.to_bits() as u32 ^ 77);
    if s > 0. {
        let mut hiss = [Filter::new(7000., 2.), Filter::new(8200., 1.)];
        add(to, beat, 0.12, 0., |t| {
            let x = noise.next();
            let x = hiss[0].tick(x)[1] + 0.6 * hiss[1].tick(x)[2];
            s * x * (PI * t / 0.12).sin()
        });
    }
    let begin = if s > 0. { 0.18 } else { 0. };
    let seconds = (beats - begin) * BEAT;
    let mut throat = Oscillator(0.);
    let [a, b, c] = mouth;
    let mut rings = [
        (a, 9., 1.),
        (b, 12., 0.55),
        (c, 14., 0.5 * loud),
        (3300., 6., 0.7 * loud * loud),
    ]
    .map(|(hz, q, gain)| (Filter::new(hz, q), gain));
    let mut breath = Filter::new(5000., 0.7);
    add(to, beat + begin, seconds, 0., |t| {
        let trembles = 0.12 * ((t - 0.15) / 0.3).clamp(0., 1.) * (TAU * 5.5 * t).sin();
        let slides = -1.2 * (-t / 0.03).exp();
        let pitch = 440. * ((key - 69. + trembles + slides) / 12.).exp2();
        let x = throat.throat(pitch);
        let voice: f64 = rings
            .iter_mut()
            .map(|(it, gain)| *gain * it.tick(x)[1])
            .sum();
        let breath = 0.015 * breath.tick(noise.next())[2];
        let swell = (t / 0.04).min(1.) * ((seconds - t) / 0.08).clamp(0., 1.);
        loud * swell * (voice + 0.15 * x + breath)
    });
}

pub fn voice() -> Sound {
    singing(S)
}

/// The same with S sounds that somebody wants to have quieter.
pub fn sharp_voice() -> Sound {
    singing(0.35)
}

fn singing(s: f64) -> Sound {
    let mut to = silence();
    for (beat, beats, key, vowel, loud, has_s) in [
        (0., 1.4, 64., 0, 0.7, true),
        (1.5, 0.5, 62., 1, 0.55, false),
        (2., 1.4, 60., 3, 0.6, false),
        (3.5, 0.5, 62., 2, 0.6, true),
        (4., 1.4, 67., 0, 1., false),
        (5.5, 0.5, 69., 1, 1., true),
        (6., 1.6, 67., 0, 0.9, false),
    ] {
        let s = if has_s { s } else { 0. };
        syllable(&mut to, beat, beats, key, HIGH_VOICE[vowel], loud, s);
    }
    even(to)
}

pub fn speech() -> Sound {
    let mut to = silence();
    let vowels = [0, 1, 4, 2, 0, 3, 1, 2, 0, 1, 3, 0, 2, 1];
    for (i, vowel) in vowels.into_iter().enumerate() {
        let i = i as f64;
        let beat = i * 0.5 + if i > 6. { 0.75 } else { 0. };
        let key = 47. - 0.6 * (i % 7.) + if vowel == 0 { 2. } else { 0. };
        let loud = if vowel == 0 { 1. } else { 0.65 };
        syllable(
            &mut to,
            beat,
            0.46,
            key,
            LOW_VOICE[vowel],
            loud,
            if i % 3. == 1. { S } else { 0. },
        );
    }
    even(to)
}

/// A tone that falls in pitch and dies away.
fn drum(from: f64, to: f64, falls: f64, decay: f64) -> impl Fn(f64) -> f64 {
    move |t| {
        let phase = to * t + (from - to) * falls * (1. - (-t / falls).exp());
        (TAU * phase).sin() * (-t / decay).exp()
    }
}

pub fn kick() -> Sound {
    let mut to = silence();
    let (body, box_) = (drum(190., 52., 0.022, 0.16), drum(360., 340., 0.02, 0.05));
    for beat in [0., 2., 2.75, 4., 6., 6.75] {
        let (mut noise, mut click) = (Noise(5), Filter::new(3500., 1.));
        add(&mut to, beat, 0.45, 0., |t| {
            let click = click.tick(noise.next())[1] * (-t / 0.004).exp();
            body(t) + 0.3 * box_(t) + 0.5 * click
        });
    }
    even(to)
}

pub fn snare() -> Sound {
    let mut to = silence();
    let (body, ring) = (drum(260., 190., 0.01, 0.06), drum(810., 800., 0.02, 0.09));
    for (n, beat) in [1., 3., 5., 7., 7.5].into_iter().enumerate() {
        let (mut noise, mut wires) = (Noise(9 + n as u32), Filter::new(3200., 0.6));
        add(&mut to, beat, 0.4, 0., |t| {
            let wires = wires.tick(noise.next())[1] * (-t / 0.08).exp();
            0.7 * body(t) + 0.12 * ring(t) + 0.8 * wires
        });
    }
    even(to)
}

fn cymbals() -> Sound {
    let mut to = silence();
    for i in 0..16 {
        let is_open = i % 8 == 5;
        let decay = if is_open { 0.09 } else { 0.022 };
        let loud = if i % 2 == 0 { 0.5 } else { 0.3 };
        let (mut noise, mut high) = (Noise(30 + i), Filter::new(7500., 0.8));
        add(&mut to, f64::from(i) * 0.5, 0.24, 0.35, |t| {
            loud * high.tick(noise.next())[2] * (-t / decay).exp()
        });
    }
    let (mut noise, mut high) = (Noise(3), Filter::new(4000., 0.6));
    let rings = [2.03, 2.71, 3.47, 4.19, 5.33, 6.61, 8.17].map(|k| k * 1000.);
    add(&mut to, 0., 3.5, -0.4, |t| {
        let rings: f64 = rings.iter().map(|hz| (TAU * hz * t).sin()).sum();
        (0.6 * high.tick(noise.next())[2] + 0.05 * rings) * (-t / 0.7).exp()
    });
    even(to)
}

/// The microphones above the drums hear all of them.
pub fn overheads() -> Sound {
    together(&[(&cymbals(), 1.), (&snare(), 0.35), (&kick(), 0.3)])
}
pub fn drums() -> Sound {
    together(&[(&kick(), 1.), (&snare(), 0.8), (&cymbals(), 0.35)])
}

/// A chord for each second: A minor, F, C and G.
const CHORDS: [[i32; 3]; 4] = [[57, 60, 64], [53, 57, 60], [55, 60, 64], [55, 59, 62]];
const ROOTS: [i32; 4] = [33, 29, 36, 31];

/// The C booms, as in many rooms and on many instruments.
pub fn bass() -> Sound {
    let mut to = silence();
    for i in 0..16 {
        let up = if i % 4 == 3 { 12 } else { 0 };
        let pitch = hz(ROOTS[i / 4] + up);
        let (mut saw, mut dark) = (Oscillator(0.5), Filter::new(900., 0.8));
        let mut booms = Filter::new(65.4, 5.);
        add(&mut to, i as f64 * 0.5, 0.24, 0., |t| {
            let x = dark.tick(saw.saw(pitch) * (0.3 + 0.7 * (-t / 0.06).exp()))[0];
            let x = 0.45 * x + 0.6 * (TAU * pitch * t).sin();
            let x = x + 2.2 * booms.tick(x)[1];
            x * (t / 0.004).min(1.)
        });
    }
    even(to)
}

/// A plucked string (Karplus and Strong 1983), for one note.
fn string(pitch: f64, seed: u32, bright: f64) -> impl FnMut(f64) -> f64 {
    let mut noise = Noise(seed);
    let mut last = 0.;
    let length = RATE / pitch - 0.5;
    let whole = length as usize;
    let part = length - whole as f64;
    let mut line: Vec<f64> = (0..whole + 1)
        .map(|_| {
            last += bright * (noise.next() - last);
            last
        })
        .collect();
    let (mut at, mut before) = (0, 0.);
    move |_| {
        let next = (at + 1) % line.len();
        let x = line[next] * (1. - part) + line[at] * part;
        line[at] = 0.998 * 0.5 * (x + before);
        before = x;
        at = next;
        x
    }
}

pub fn acoustic_guitar() -> Sound {
    let mut to = silence();
    for i in 0..16 {
        let chord = CHORDS[i / 4];
        let keys = [chord[0] - 12, chord[0], chord[1], chord[2], chord[0] + 12];
        let loud = if i % 4 == 0 { 1. } else { 0.55 };
        for (n, key) in keys.into_iter().enumerate() {
            let mut string = string(hz(key), 100 + (i * 8 + n) as u32, 0.55);
            let mut body = [Filter::new(108., 4.), Filter::new(196., 4.)];
            let beat = i as f64 * 0.5 + 0.02 * n as f64;
            add(&mut to, beat, 0.6, 0.15 * (n as f64 - 2.), |t| {
                let x = string(t);
                let body = 2.5 * body[0].tick(x)[1] + 2. * body[1].tick(x)[1];
                loud * (x + body)
            });
        }
    }
    even(to)
}

pub fn electric_guitar() -> Sound {
    let mut to = silence();
    for (side, seed) in [(-0.8, 400), (0.8, 800)] {
        for (i, chord) in CHORDS.into_iter().enumerate() {
            let root = chord[0] - 12;
            let mut strings = [root, root + 7, root + 12]
                .map(|key| string(hz(key), seed + 4 * i as u32 + key as u32, 0.7));
            let mut speaker = [Filter::new(4500., 0.7), Filter::new(100., 0.7)];
            let mut honk = Filter::new(420., 1.5);
            add(&mut to, 2. * i as f64, 0.98, side, |t| {
                let x: f64 = strings.iter_mut().map(|string| string(t)).sum();
                let x = (9. * x).tanh();
                let x = speaker[0].tick(x)[0];
                let x = speaker[1].tick(x)[2];
                x + 0.8 * honk.tick(x)[1]
            });
        }
    }
    even(to)
}

pub fn piano() -> Sound {
    let mut to = silence();
    for i in 0..16 {
        let chord = CHORDS[i / 4];
        let key = [chord[0] - 12, chord[0], chord[1], chord[2]][i % 4] + if i > 8 { 12 } else { 0 };
        let pitch = hz(key);
        add(
            &mut to,
            i as f64 * 0.5,
            1.2,
            0.2 * (i % 4) as f64 - 0.3,
            |t| {
                let tone = |n: usize| {
                    let n = n as f64;
                    let hz = pitch * n * (1. + 0.0004 * n * n).sqrt();
                    (TAU * hz * t).sin() * n.powf(-1.3) * (-t * (1.6 + 0.5 * n)).exp()
                };
                (t / 0.002).min(1.) * (1..=12).map(tone).sum::<f64>()
            },
        );
    }
    even(to)
}

pub fn pad() -> Sound {
    let mut to = silence();
    for (i, chord) in CHORDS.into_iter().enumerate() {
        for (n, key) in chord.into_iter().enumerate() {
            for (cents, pan) in [(-7., -0.8), (0., 0.), (6., 0.8)] {
                let pitch = hz(key) * f64::exp2(cents / 1200.);
                let mut saw = Oscillator(0.13 * (n + 3 * i) as f64);
                let mut dark = Filter::new(3200., 0.7);
                add(&mut to, 2. * i as f64, 1.3, pan, |t| {
                    let swell = (t / 0.25).min(1.) * ((1.3 - t) / 0.3).min(1.);
                    swell * dark.tick(saw.saw(pitch))[0]
                });
            }
        }
    }
    even(to)
}

pub fn song() -> Sound {
    together(&[
        (&drums(), 1.),
        (&bass(), 0.55),
        (&voice(), 0.8),
        (&pad(), 0.3),
        (&electric_guitar(), 0.35),
        (&piano(), 0.3),
    ])
}

/// A bad cable alone. `mains` is the tone of the socket. Each of its ten overtones is 3 dB quieter
/// than the one before.
pub fn hum(mains: f64) -> Sound {
    let tones = (1..=11).map(f64::from);
    let tones: Vec<_> = tones.map(|k| (k, 0.02 * 0.708_f64.powf(k - 1.))).collect();
    let at = |i: usize| {
        let t = i as f64 / RATE;
        let tones = tones.iter();
        tones
            .map(|(k, loud)| loud * (TAU * mains * k * t + k).sin())
            .sum()
    };
    (0..FRAMES).map(|i| [at(i); 2]).collect()
}

/// A guitar into it.
pub fn guitar_and_hum(mains: f64) -> Sound {
    let pairs = electric_guitar().into_iter().zip(hum(mains));
    pairs.map(|(a, b)| [a[0] + b[0], a[1] + b[1]]).collect()
}

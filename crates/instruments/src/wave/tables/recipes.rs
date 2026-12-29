//! How the forty tables are made. A recipe gets a position from 0 to 1 and gives the harmonics
//! of that frame. Songs depend on every number here, so a table never changes once it is out.
//!
//! Each table moves one way: mostly from dark to bright, or something in it rises. From one
//! frame to the next a harmonic turns little or not at all, because Moss fades between the two.

use super::{Spectrum, Table, harmonics};
use crate::wave::transform::transform;
use moss_sound_kit::{octaves, sine};
use std::{
    array,
    f64::consts::{LN_2, LOG2_E},
};

pub fn make(name: &str) -> Table {
    Table::new(recipe(name))
}

/// The harmonics of a table at a position.
pub fn recipe(name: &str) -> fn(f64) -> Spectrum {
    match name {
        // Analog
        // Sine, triangle, saw and square, at 0, 21, 42 and 63.
        "Basic Shapes" => |m| {
            sines(|k| {
                let odd = k % 2.;
                let shape = |number| match number {
                    0 => f64::from(k == 1.),
                    1 => odd * 0.81 / (k * k) * (2. - k % 4.),
                    2 => 0.64 / k,
                    _ => odd * 1.27 / k,
                };
                let number = ((m * 3.) as usize).min(2);
                mix(shape(number), shape(number + 1), m * 3. - number as f64)
            })
        },
        // From 50 to 3 percent.
        "Pulse Width" => |m| cosines(|k| sine(k * octaves(mix(-2., -6., m))) / k),
        "Soft Saw" => |m| sines(|k| exp((1. - k) * octaves(mix(1.5, -8., m))) / k),
        // A square whose middle is missing at first and too loud at last.
        "Hollow" => |m| sines(|k| k % 2. / k * (1. + mix(-1., 2., m) * bump((log2(k) - 2.6) / 2.))),
        // One octave comes in, then the next.
        "Octave Saw" => |m| {
            sines(|k| {
                let second = every(k, 2.) * (2. * m).min(1.);
                let fourth = every(k, 4.) * (2. * m - 1.).max(0.);
                (1. + 2. * second + 4. * fourth) / k
            })
        },
        // The fifth above the octave, because the cycle has no place for the one below.
        "Fifth Saw" => |m| sines(|k| (mix(1., 0.7, m) + 3. * m * every(k, 3.)) / k),
        "Round Pulse" => |m| cosines(|k| bump(k * octaves(mix(0.5, -4., m)))),
        // The two move apart.
        "Double Pulse" => |m| cosines(|k| sine(k * 0.04) * sine(k * mix(0.04, 0.21, m) + 0.25) / k),
        "Warm Clip" => |m| {
            wave(|p| {
                let x = octaves(mix(-1., 5., m)) * (sine(p) + 0.35);
                x / (1. + x * x).sqrt()
            })
        },
        // Digital
        "Sync Saw" => |m| synced(m, |x| 2. * (x - x.round())),
        "Sync Square" => |m| synced(m, |x| if x.fract() < 0.5 { 1. } else { -1. }),
        "Sync Sine" => |m| synced(m, sine),
        "Sync Pulse" => |m| synced(m, |x| if x.fract() < 0.15 { 0.85 } else { -0.15 }),
        "FM 1:1" => |m| fm(1., 1., 1.3 * m * m.sqrt()),
        "FM 1:2" => |m| fm(1., 2., 1.2 * m * m.sqrt()),
        "FM 1:3" => |m| fm(1., 3., 1.1 * m * m.sqrt()),
        "FM 1:4" => |m| fm(1., 4., m * m.sqrt()),
        "FM 2:1" => |m| fm(2., 1., 0.08 + 1.2 * m * m.sqrt()),
        "FM Feedback" => |m| feedback(0.13 * m),
        // The way down gets shorter, the way up longer.
        "Phase Saw" => |m| {
            let down = octaves(mix(-1., -6., m));
            wave(|p| {
                let x = if p < down {
                    p / down
                } else {
                    1. + (p - down) / (1. - down)
                };
                sine(0.5 * x + 0.25)
            })
        },
        // A cosine that runs through its cycle sooner and then rests.
        "Phase Pulse" => |m| {
            let length = octaves(-3.3 * m);
            wave(|p| sine((p / length).min(1.) + 0.25))
        },
        // A faster wave under a falling line, as if a filter were whistling.
        "Phase Peak" => |m| {
            let speed = octaves(3.6 * m);
            wave(|p| (1. - p) * (1. - sine(p * speed + 0.25)))
        },
        // Vocal
        // From oo over oh, ah and eh to ee.
        "Vowels" => |m| sines(|k| throat(k * 110., vowel(4. * m), 1.) / k),
        // Low and high singers open their mouths.
        "Choir" => |m| {
            harmonic(|k| {
                let formants = vowel(2. * m);
                let high = formants.map(|hz| hz * 1.18);
                let low = throat(k * 110., formants, 2.);
                let both = low + 1.4 * every(k, 2.) * throat(k * 110., high, 2.);
                turned(both / k * exp(-k / 40.), seeded(k as u32))
            })
        },
        "Low Voice" => |m| sines(|k| throat(k * 55., vowel(1. + 2. * m), 0.8) / k),
        // All formants of a tube that gets shorter.
        "Mouth" => |m| {
            sines(|k| {
                let hz = octaves(mix(7.8, 9.8, m));
                throat(k * 110., [hz, 3. * hz, 5. * hz], 1.) / k
            })
        },
        // Metal
        "Glass" => |m| {
            let places = [1., 4., 7., 11., 16., 23.];
            let fall = mix(1.6, 0.3, m);
            partials((0..6).map(|i| (places[i], exp(-(i as f64) * fall))))
        },
        // A fundamental, and three neighbours at a time that rise over it.
        "Bell Groups" => |m| {
            let groups = [2., 5., 9., 14., 21., 31., 45.];
            let tones = (0..7).flat_map(|i| {
                let (k, loud) = (groups[i], bump((i as f64 - 6. * m) / 1.2));
                [(k - 1., 0.5 * loud), (k, loud), (k + 1., 0.6 * loud)]
            });
            partials(tones.chain([(1., 0.6)]))
        },
        // The tones of a free bar, struck in the middle first and then nearer to its end.
        "Bars" => |m| {
            let places = [1., 3., 5., 9., 13., 19., 25., 32., 40.];
            let place = mix(0.25, 0.03, m);
            partials((0..9).map(|i| {
                let number = i as f64 + 1.;
                (places[i], sine(number * place) * exp(-0.25 * number))
            }))
        },
        // The teeth of a comb move apart.
        "Comb Rise" => |m| {
            sines(|k| {
                let root = mix(0.42, 0.13, m);
                let tooth = 0.5 + 0.5 * sine(k * root * root + 0.25);
                (0.02 + tooth * tooth) / k.sqrt() * exp(-k / 120.)
            })
        },
        // A saw whose harmonics spread like those of a stiff string.
        "Stretched" => |m| {
            let stretch = 0.12 * m;
            partials((1..=512).map(|n| {
                let n = f64::from(n);
                (n * (1. + stretch * (n - 1.)), 1. / n)
            }))
        },
        // The noise of the metal rises.
        "Gong" => |m| {
            harmonic(|k| {
                let band = bump((log2(k) - mix(0.5, 5., m)) / 1.3) + 1. / (k * k);
                let loud = seeded(k as u32 + 1000);
                turned(band * (0.1 + loud * loud), seeded(k as u32 + 2000))
            })
        },
        // Texture
        // From the fingerboard to the bridge, with the body of a violin.
        "Bow" => |m| {
            sines(|k| {
                let hz = k * 220.;
                let body = [
                    (290., 60.),
                    (460., 90.),
                    (700., 150.),
                    (1200., 300.),
                    (2600., 700.),
                ];
                let body: f64 = body.iter().map(|(at, width)| peak((hz - at) / width)).sum();
                let number = k as u32;
                let turns = (seeded(number + 3000) * 3.).floor() + 1.;
                let wander = 1. + 0.35 * sine(m * turns * 0.5 + seeded(number + 4000));
                (0.35 + body) * wander / k * exp((1. - k) * octaves(mix(-1.5, -7., m)))
            })
        },
        "Growl" => |m| {
            sines(|k| {
                let comb = 0.5 + 0.5 * sine(k * mix(0.31, 0.08, m));
                throat(k * 70., vowel(4. * m), 1.6) * (0.2 + comb * comb) / k.sqrt()
                    * exp(-k / 120.)
            })
        },
        // One is pulled after the other.
        "Drawbars" => |m| {
            let places = [1., 2., 3., 4., 5., 6., 8., 10., 12., 16.];
            partials((0..10).map(|i| (places[i], (9. * m - i as f64 + 1.).clamp(0., 1.))))
        },
        // First only odd harmonics, in the middle all, at last the even ones over the first.
        "Odd and Even" => |m| {
            let [odd, even] = [2. - 2. * m, 2. * m].map(|loud| loud.min(1.));
            sines(|k| match k {
                1. => 1.,
                _ => mix(odd, even, every(k, 2.)) / k,
            })
        },
        "Moving Harmonic" => |m| sines(|k| 0.7 / (k * k) + bump((k - mix(2., 24., m)) / 1.1)),
        // From -18 to -5 decibels per octave.
        "Tilt" => |m| sines(|k| octaves(-mix(3., 0.8, m) * log2(k))),
        "Folded Sine" => |m| wave(|p| sine(mix(0.1, 1.6, m) * sine(p) + 0.07)),
        // A noise that changes on its way and gets coarser.
        "Grain" => |m| {
            harmonic(|k| {
                let number = k as u32 + 5000;
                let at = 6. * m;
                let part = (at as u32).min(5);
                let loud = |part| seeded(number + 600 * part);
                let loud = mix(loud(part), loud(part + 1), at - f64::from(part));
                let tilt = octaves(-mix(1.8, 0.5, m) * log2(k));
                turned(loud * loud * tilt + 0.15 / (k * k), seeded(number + 6000))
            })
        },
        _ => unreachable!("{name} has no recipe"),
    }
}

fn mix(from: f64, to: f64, part: f64) -> f64 {
    from + (to - from) * part
}

fn exp(x: f64) -> f64 {
    octaves(x * LOG2_E)
}

/// The one of the system differs between computers.
fn log2(x: f64) -> f64 {
    let bits = x.to_bits();
    let whole = (bits >> 52) as f64 - 1023.;
    let rest = f64::from_bits(bits & ((1 << 52) - 1) | 1023 << 52);
    let y = (rest - 1.) / (rest + 1.);
    let sum = (0..14)
        .rev()
        .fold(0., |sum, i| sum * y * y + 1. / f64::from(2 * i + 1));
    whole + 2. * y * sum / LN_2
}

/// 1 at 0, and falls smoothly to both sides.
fn bump(x: f64) -> f64 {
    exp(-x * x)
}

/// Like `bump`, but falls more slowly far away, as a resonance does.
fn peak(x: f64) -> f64 {
    1. / (1. + x * x)
}

/// 1 for each `step`th harmonic.
fn every(k: f64, step: f64) -> f64 {
    f64::from(k % step == 0.)
}

/// A number from 0 to 1 that looks like chance and is always the same.
fn seeded(number: u32) -> f64 {
    let mut x = number.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    for _ in 0..3 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
    }
    f64::from(x) / 4294967296.
}

fn harmonic(part: impl Fn(f64) -> [f64; 2]) -> Spectrum {
    array::from_fn(|k| if k == 0 { [0.; 2] } else { part(k as f64) })
}

fn sines(loud: impl Fn(f64) -> f64) -> Spectrum {
    harmonic(|k| [0., loud(k)])
}

fn cosines(loud: impl Fn(f64) -> f64) -> Spectrum {
    harmonic(|k| [loud(k), 0.])
}

fn turned(loud: f64, phase: f64) -> [f64; 2] {
    [loud * sine(phase + 0.25), loud * sine(phase)]
}

/// Tones at these places, each with its loudness. One between two harmonics is shared by them,
/// so it can move.
fn partials(tones: impl Iterator<Item = (f64, f64)>) -> Spectrum {
    let mut spectrum = [[0.; 2]; harmonics(0) + 1];
    for (place, loud) in tones {
        let (k, part) = (place as usize, 0.25 * place.fract());
        for (k, share) in [(k, sine(part + 0.25)), (k + 1, sine(part))] {
            if (1..spectrum.len()).contains(&k) {
                spectrum[k][1] += loud * share;
            }
        }
    }
    spectrum
}

const POINTS: usize = 8192;

/// The harmonics of a cycle that is given as a formula.
fn wave(mut sample: impl FnMut(f64) -> f64) -> Spectrum {
    let mut values: Vec<_> = (0..POINTS)
        .map(|i| [sample(i as f64 / POINTS as f64), 0.])
        .collect();
    transform(&mut values, -1.);
    harmonic(|k| [values[k as usize][0], -values[k as usize][1]])
}

/// A wave up to five times as fast as the cycle, which begins it again. It fades out before
/// that, so no edge comes in from one frame to the next.
fn synced(m: f64, shape: impl Fn(f64) -> f64) -> Spectrum {
    let speed = octaves(2.3 * m);
    wave(|p| {
        let square = p * p;
        shape(speed * p) * (1. - square * square * square)
    })
}

fn fm(carrier: f64, modulator: f64, index: f64) -> Spectrum {
    wave(|p| sine(carrier * p + index * sine(modulator * p)))
}

/// A sine that bends its own phase, as the mean of its last two samples.
fn feedback(index: f64) -> Spectrum {
    let mut last = [0.; 2];
    let mut next = |p| {
        last = [last[1], sine(p + index * (last[0] + last[1]))];
        last[1]
    };
    // It takes a cycle until each one is like the one before.
    for i in 0..POINTS {
        next(i as f64 / POINTS as f64);
    }
    wave(next)
}

/// The first three formants of oo, oh, ah, eh and ee, as means of many speakers.
fn vowel(at: f64) -> [f64; 3] {
    const VOWELS: [[f64; 3]; 5] = [
        [300., 870., 2240.],
        [570., 840., 2410.],
        [730., 1090., 2440.],
        [530., 1840., 2480.],
        [270., 2290., 3010.],
    ];
    let i = (at as usize).min(3);
    array::from_fn(|j| mix(VOWELS[i][j], VOWELS[i + 1][j], at - i as f64))
}

/// How loud a throat with these formants lets a tone through.
fn throat(hz: f64, formants: [f64; 3], width: f64) -> f64 {
    let peaks = formants.map(|at| peak((hz - at) / (width * (50. + 0.05 * at))));
    0.05 + peaks.iter().sum::<f64>()
}

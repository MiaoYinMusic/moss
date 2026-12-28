use super::*;
use crate::wave::{half::Half, tables::Spectrum, transform::transform};
use moss_sound_kit::{octaves, sine};
use std::sync::LazyLock;

fn spectrum(harmonic: impl Fn(f64) -> f64) -> Spectrum {
    std::array::from_fn(|k| [0., if k == 0 { 0. } else { harmonic(k as f64) }])
}

/// Sine, triangle, saw and square, each a third of the way from the one before.
static SHAPES: LazyLock<Table> = LazyLock::new(|| {
    let odd = |k: f64| k % 2.;
    let shape = move |number: usize, k: f64| match number {
        0 => f64::from(k == 1.),
        1 => odd(k) * 0.81 / (k * k) * if k % 4. == 1. { 1. } else { -1. },
        2 => 0.64 / k,
        _ => odd(k) * 1.27 / k,
    };
    Table::new(move |position| {
        let at = position * 3.;
        let first = (at as usize).min(2);
        let way = at - first as f64;
        spectrum(|k| shape(first, k) * (1. - way) + shape(first + 1, k) * way)
    })
});
/// A few partials far apart.
static GLASS: LazyLock<Table> = LazyLock::new(|| {
    Table::new(|position| {
        let place = |k: f64| [1., 4., 7., 11., 16., 23.].iter().position(|x| *x == k);
        spectrum(|k| {
            place(k).map_or(0., |i| {
                let i = i as f64;
                (0.55 + 0.45 * sine(position * 0.5 + i * 0.21))
                    * octaves(-i * (1.59 - 1.08 * position))
            })
        })
    })
});
const SINE: f32 = 0.;
const SAW: f32 = 42.;
const SQUARE: f32 = 63.;

fn aim(increment: u32) -> Aim {
    Aim {
        table: &SHAPES,
        warp: Warp::Off,
        position: SAW,
        amount: 0.,
        increment: [increment; UNISON],
        left: [1.; UNISON],
        right: [0.5; UNISON],
        other_table: &SHAPES,
        other_position: SAW,
        other_increment: [increment; UNISON],
    }
}

/// Lets it play for as many steps as there are aims, in pieces of these lengths.
fn play(osc: &mut Oscillator, aims: impl Iterator<Item = Aim>, pieces: &[usize]) -> [Vec<f32>; 2] {
    let mut room = Box::<Room>::default();
    let [mut left, mut right] = [vec![], vec![]];
    for aim in aims {
        osc.next(aim);
        let mut done = 0;
        for &n in pieces {
            let [mut l, mut r] = [[0.; STEP]; 2];
            osc.render(done, n, &mut room, &mut l, &mut r);
            left.extend_from_slice(&l[..n]);
            right.extend_from_slice(&r[..n]);
            done += n;
        }
        assert_eq!(done, STEP);
    }
    [left, right]
}

const FRAMES: usize = 1 << 15;

/// The spectrum of a second in the song, with exactly `periods` in its 32768 frames.
fn spectrum_of(aim: Aim, periods: usize) -> Vec<[f64; 2]> {
    let aim = Aim {
        increment: [(periods as u32) << 16; UNISON],
        other_increment: [(periods as u32) << 16; UNISON],
        ..aim
    };
    let mut osc = Oscillator::new(&[0], aim);
    let steps = 4 * FRAMES / STEP;
    let [twice, _] = play(&mut osc, std::iter::repeat_n(aim, steps), &[STEP]);
    let mut half = Half::default();
    let song = twice.chunks(2).map(|pair| half.down(pair[0], pair[1]));
    // The filter has settled after the first half.
    let mut wave: Vec<_> = song.skip(FRAMES).map(|x| [f64::from(x), 0.]).collect();
    assert_eq!(wave.len(), FRAMES);
    transform(&mut wave, -1.);
    wave
}

/// The strongest wrong tone under 20 kHz against the strongest right one, in decibels.
fn wrong_tone(aim: Aim, periods: usize) -> f64 {
    let wave = spectrum_of(aim, periods);
    let [mut right, mut wrong] = [0f64, 1e-30];
    for (i, [a, b]) in wave.iter().enumerate().take(FRAMES * 20 / 48).skip(1) {
        let strongest = if i % periods == 0 {
            &mut right
        } else {
            &mut wrong
        };
        *strongest = strongest.max(a * a + b * b);
    }
    assert!(right > 1.);
    10. * (wrong / right).log10()
}

fn waves() -> [(&'static str, &'static Table, f32); 4] {
    [
        ("saw", &SHAPES, SAW),
        ("square", &SHAPES, SQUARE),
        ("sine", &SHAPES, SINE),
        ("glass", &GLASS, 63.),
    ]
}

#[test]
fn no_wrong_tones() {
    // How many periods, how many Hertz at 48 kHz, and the limit.
    let notes = [(179, 262, -65.), (713, 1044, -65.), (1429, 2093, -58.)];
    let mut wrong = vec![];
    for (name, table, position) in waves() {
        for warp in Warp::ALL {
            let amounts: &[f32] = match warp {
                Warp::Off => &[0.],
                _ => &[0.1, 0.25, 0.5, 1., -1.],
            };
            // Only FM hears the other oscillator.
            let others = if warp == Warp::Fm { 4 } else { 1 };
            for (other, other_table, other_position) in &waves()[..others] {
                for &amount in amounts {
                    let name = format!("{name} {warp:?} {:.0} % {other}", amount * 100.);
                    let aim = Aim {
                        table,
                        warp,
                        position,
                        amount,
                        other_table,
                        other_position: *other_position,
                        ..aim(0)
                    };
                    let mut line = format!("{name:30}");
                    for (periods, hz, limit) in notes {
                        let there = wrong_tone(aim, periods);
                        line += &format!(" {hz} Hz: {there:.0}");
                        if there > limit {
                            wrong.push(format!("{name} at {hz} Hz: {there:.1}"));
                        }
                    }
                    eprintln!("{line}");
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A warp that has hardly begun must not take the high harmonics away.
#[test]
fn a_little_of_a_warp_is_nearly_none() {
    let mut wrong = vec![];
    for (other, other_table, other_position) in waves() {
        let plain = Aim {
            other_table,
            other_position,
            ..aim(0)
        };
        for periods in [89, 179, 713, 1429] {
            let before = spectrum_of(plain, periods);
            for warp in &Warp::ALL[1..] {
                let little = Aim {
                    warp: *warp,
                    amount: 0.001,
                    ..plain
                };
                let after = spectrum_of(little, periods);
                // Up to 10 kHz.
                let lost = (periods..FRAMES * 10 / 48).step_by(periods).map(|i| {
                    let [before, after] = [before[i], after[i]].map(|[a, b]| a * a + b * b);
                    10. * (before / after).log10()
                });
                let lost = lost.fold(0., f64::max);
                if lost > 1. {
                    let hz = periods * 48000 / FRAMES;
                    wrong.push(format!("{warp:?} with {other} at {hz} Hz: {lost:.1} dB"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn amount_zero_changes_nothing() {
    let sound = |warp| {
        let steps = (0..40).map(|i| Aim {
            warp,
            position: i as f32 * 0.7,
            ..aim(44739243 + 100000 * i)
        });
        let mut osc = Oscillator::new(&[0, 1 << 30, 77], steps.clone().next().unwrap());
        play(&mut osc, steps, &[STEP])
    };
    let plain = sound(Warp::Off);
    for warp in Warp::ALL {
        assert!(sound(warp) == plain, "{warp:?}");
    }
    let moved = Aim {
        amount: 0.5,
        ..aim(44739243)
    };
    let sound = |warp| {
        let aim = Aim { warp, ..moved };
        play(
            &mut Oscillator::new(&[0], aim),
            [aim; 4].into_iter(),
            &[STEP],
        )
    };
    for warp in &Warp::ALL[1..] {
        assert!(sound(*warp) != sound(Warp::Off), "{warp:?}");
    }
}

/// Everything moves, and the table, the warp and the levels change on the way.
fn restless(warp: Warp) -> impl Iterator<Item = Aim> + Clone {
    (0..60).map(move |i| {
        let x = i as f32 / 60.;
        let mut aim = Aim {
            table: if i < 30 { &SHAPES } else { &GLASS },
            warp: if i < 45 { warp } else { Warp::Off },
            position: (63. * x * 7.) % 63.,
            amount: 1. - 2. * x,
            other_position: 63. * x,
            ..aim(20000000 + 3000000 * i)
        };
        aim.left[1] = x;
        aim.right[0] = 1. - x;
        aim
    })
}

#[test]
fn a_step_in_pieces_has_the_same_samples() {
    for warp in Warp::ALL {
        let sound = |pieces: &[usize]| {
            let mut osc = Oscillator::new(&[0, 1 << 30, 12345], aim(20000000));
            play(&mut osc, restless(warp), pieces)
        };
        let whole = sound(&[STEP]);
        assert!(whole[0].iter().any(|x| x.abs() > 0.5));
        assert!(whole.concat().iter().all(|x| x.abs() < 6.));
        for pieces in [&[2; STEP / 2][..], &[2, 40, 22], &[62, 2]] {
            assert!(whole == sound(pieces), "{warp:?}");
        }
    }
}

/// The largest move from one sample to the next.
fn largest_step(samples: &[f32]) -> f32 {
    let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    steps.fold(0., f32::max)
}

#[test]
fn nothing_that_changes_clicks() {
    // Triangles, because they have neither jumps nor a level at which they sound the same.
    let quiet = Aim {
        position: 21.,
        ..aim(1 << 24)
    };
    let mut hard_left = quiet;
    hard_left.right = [0.; UNISON];
    let warped = |warp, amount| Aim {
        warp,
        amount,
        ..quiet
    };
    let glass = Aim {
        table: &GLASS,
        ..quiet
    };
    let mut changes = vec![(quiet, hard_left), (quiet, glass)];
    for warp in &Warp::ALL[1..] {
        changes.push((quiet, warped(*warp, 0.4)));
        changes.push((warped(*warp, 0.4), warped(Warp::Off, 0.4)));
    }
    for (before, after) in changes {
        let sound = |aims: Vec<Aim>| {
            let mut osc = Oscillator::new(&[0], aims[0]);
            let [left, right] = play(&mut osc, aims.into_iter(), &[STEP]);
            largest_step(&left).max(largest_step(&right))
        };
        let alone = sound(vec![before; 40]).max(sound(vec![after; 40]));
        // At each of 20 places in a cycle of four steps.
        for wait in 1..20 {
            let change = sound([vec![before; wait], vec![after; 20]].concat());
            // A line of one step from one to the other may add its own slope.
            let limit = alone + 2. / STEP as f32;
            assert!(change < limit, "{:?} {change} {limit}", after.warp);
        }
    }
}

/// A frame that Position stands on is read alone, and nobody hears when that begins.
#[test]
fn position_may_stand_on_a_frame() {
    let stands = Aim {
        position: 21.,
        ..aim(44739243)
    };
    let nearly = Aim {
        position: 21.00001,
        ..stands
    };
    let sound = |aim| {
        play(
            &mut Oscillator::new(&[0], aim),
            [aim; 9].into_iter(),
            &[STEP],
        )
    };
    let [on, beside] = [stands, nearly].map(sound);
    let pairs = on[0].iter().zip(&beside[0]);
    assert!(on != beside && pairs.clone().all(|(a, b)| (a - b).abs() < 1e-4));
}

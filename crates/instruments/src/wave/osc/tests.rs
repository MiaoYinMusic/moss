//! Check that the warps add no wrong tones, constant parts or thumps.

use super::*;
use crate::wave::{tables::build, transform::transform};
use moss_sound_kit::Half;

/// Sine, triangle, saw and square, each a third of the way from the one before.
fn shapes() -> &'static Table {
    build(0).unwrap()
}
/// A few partials far apart.
fn glass() -> &'static Table {
    build(26).unwrap()
}
const SINE: f32 = 0.;
const SAW: f32 = 42.;
const SQUARE: f32 = 63.;

fn aim(increment: u32) -> Aim {
    Aim {
        table: shapes(),
        warp: Warp::Off,
        position: SAW,
        amount: 0.,
        increment: [increment; UNISON],
        left: [1.; UNISON],
        right: [0.5; UNISON],
        other_table: shapes(),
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

const FRAMES: usize = 1 << 13;

/// The spectrum of a piece of the song, with exactly `periods` in its 8192 frames. The other
/// oscillator has `times` as many.
fn spectrum_of(aim: Aim, periods: usize, times: usize) -> Vec<[f64; 2]> {
    let aim = Aim {
        increment: [(periods as u32) << 18; UNISON],
        other_increment: [((periods * times) as u32) << 18; UNISON],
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

fn hertz(periods: usize) -> usize {
    periods * 48000 / FRAMES
}

/// The strongest wrong tone under 20 kHz against the strongest right one, in decibels. A sound
/// that is nearly silent counts as one with the peak 0.06.
fn wrong_tone(aim: Aim, periods: usize, times: usize) -> f64 {
    let wave = spectrum_of(aim, periods, times);
    let [mut right, mut wrong] = [(0.03 * FRAMES as f64).powi(2), 0.];
    for (i, [a, b]) in wave.iter().enumerate().take(FRAMES * 20 / 48).skip(1) {
        let strongest = if i % periods == 0 {
            &mut right
        } else {
            &mut wrong
        };
        *strongest = strongest.max(a * a + b * b);
    }
    10. * (wrong / right).log10()
}

fn waves() -> [(&'static str, &'static Table, f32); 4] {
    [
        ("saw", shapes(), SAW),
        ("square", shapes(), SQUARE),
        ("sine", shapes(), SINE),
        ("glass", glass(), 63.),
    ]
}

/// At 264, 521, 1049, 2092 and 4189 Hz.
const NOTES: [usize; 5] = [45, 89, 179, 357, 715];

/// Every 5 % of each warp, on both sides where they differ.
#[test]
fn no_wrong_tones() {
    let check = |warp: Warp, times: usize| {
        let mut wrong = vec![];
        let amounts = match warp {
            Warp::Off => 0..1,
            Warp::Bend | Warp::PulseWidth | Warp::Fm => -20..21,
            Warp::Sync | Warp::Mirror | Warp::Fold => 1..21,
        };
        // Only FM hears the other oscillator.
        let others = if warp == Warp::Fm { 4 } else { 1 };
        for (name, table, position) in waves() {
            for (other, other_table, other_position) in &waves()[..others] {
                for amount in amounts.clone() {
                    let aim = Aim {
                        table,
                        warp,
                        position,
                        amount: amount as f32 * 0.05,
                        other_table,
                        other_position: *other_position,
                        ..aim(0)
                    };
                    for periods in NOTES {
                        let there = wrong_tone(aim, periods, times);
                        if there > -64. {
                            let (amount, hz) = (amount * 5, hertz(periods));
                            wrong.push(format!(
                                "{warp:?} {amount} % on {name} at {hz} Hz, {other} at {times} x: {there:.1}"
                            ));
                        }
                    }
                }
            }
        }
        wrong
    };
    let wrong: Vec<_> = std::thread::scope(|scope| {
        let jobs = Warp::ALL.map(|warp| (warp, 1));
        let jobs = jobs.into_iter().chain([2, 4, 8].map(|n| (Warp::Fm, n)));
        let check = &check;
        let jobs: Vec<_> = jobs
            .map(|(warp, times)| scope.spawn(move || check(warp, times)))
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().unwrap())
            .collect()
    });
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

/// How far apart two sounds are, against the first, in decibels.
fn apart(a: &[f32], b: &[f32]) -> f64 {
    let power = |x: &mut dyn Iterator<Item = f32>| x.map(|x| f64::from(x).powi(2)).sum::<f64>();
    let between = power(&mut a.iter().zip(b).map(|(a, b)| a - b));
    10. * (between / power(&mut a.iter().copied())).log10()
}

/// While a knob or the pitch turns slowly, an oscillator changes the level that it reads.
#[test]
fn a_new_level_is_not_heard() {
    let sound = |aim: Aim| {
        let mut osc = Oscillator::new(&[0], aim);
        let aims = std::iter::repeat_n(aim, 2 * FRAMES / STEP);
        let [twice, _] = play(&mut osc, aims, &[STEP]);
        let mut half = Half::default();
        let song = twice.chunks(2).map(|pair| half.down(pair[0], pair[1]));
        (osc.look, song.collect::<Vec<_>>())
    };
    let mut wrong = vec![];
    let mut check = |name: String, aim: &dyn Fn(f64) -> Aim| {
        let look = |x| Oscillator::new(&[0], aim(x)).look;
        for i in 0..50 {
            let [mut from, mut to] = [i, i + 1].map(|i| f64::from(i) / 50.);
            if look(from) == look(to) {
                continue;
            }
            for _ in 0..16 {
                let middle = (from + to) * 0.5;
                if look(middle) == look(from) {
                    from = middle;
                } else {
                    to = middle;
                }
            }
            let [(_, before), (_, after)] = [from, to].map(|x| sound(aim(x)));
            let there = apart(&before, &after);
            if there > -40. {
                wrong.push(format!("{name} at {from:.3}: {there:.1}"));
            }
        }
    };
    for (name, table, position) in waves() {
        for warp in Warp::ALL {
            let plain = Aim {
                table,
                warp,
                position,
                ..aim(0)
            };
            let turned = |amount: f32, increment: f64| Aim {
                amount,
                increment: [increment as u32; UNISON],
                other_increment: [increment as u32; UNISON],
                ..plain
            };
            for key in [36, 48, 60, 72] {
                let increment = 4294967296. / 96000. * 440. * 2f64.powf((key - 69) as f64 / 12.);
                // Not from 0 on, where the warp begins.
                check(format!("{warp:?} on {name}, key {key}, amount"), &|x| {
                    turned(0.01 + 0.99 * x as f32, increment)
                });
                check(format!("{warp:?} on {name}, key {key}, pitch"), &|x| {
                    turned(0.6, increment * (1. + x))
                });
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

/// Also at 100 %, FM leaves the wave more than its fundamental. With that alone, the table and
/// its Position would only change how loud it is.
#[test]
fn a_loud_fm_does_not_take_the_wave_away() {
    for (other, other_table, other_position) in waves() {
        for amount in [-1., 0.7, 1.] {
            // At 4189 Hz there is no room for more.
            for &periods in &NOTES[..4] {
                let sound = |position| {
                    let aim = Aim {
                        warp: Warp::Fm,
                        amount,
                        position,
                        other_table,
                        other_position,
                        increment: [(periods as u32) << 18; UNISON],
                        other_increment: [(periods as u32) << 18; UNISON],
                        ..aim(0)
                    };
                    let aims = std::iter::repeat_n(aim, FRAMES / STEP);
                    let [left, _] = play(&mut Oscillator::new(&[0], aim), aims, &[STEP]);
                    left
                };
                let [sine, saw] = [SINE, SAW].map(sound);
                // As loud as it comes closest.
                let of = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
                let loud = of(&sine, &saw) / of(&sine, &sine);
                let sine: Vec<_> = sine.iter().map(|x| x * loud).collect();
                let there = apart(&saw, &sine);
                let hz = hertz(periods);
                assert!(there > -20., "{amount} {other} at {hz} Hz: {there:.1}");
            }
        }
    }
}

/// Tables that are not odd, so nearly each warp gives them a constant part.
fn pulses() -> [(&'static str, &'static Table, f32); 2] {
    [
        ("pulse", build(6).unwrap(), 63.),
        ("double pulse", build(7).unwrap(), 40.),
    ]
}

/// Cycles of notes at 94, 375 and 1500 Hz, and how strong a constant part may be there. What is
/// under 5 Hz goes with a filter, and that needs a moment on a low note.
const CYCLES: [(usize, f32); 3] = [(1024, 0.12), (256, 0.05), (64, 0.05)];

/// The strongest constant part in a cycle of the note, or in more of them, from the first on.
fn constant(sound: &[f32], cycle: usize) -> f32 {
    let mean = |cycle: &[f32]| (cycle.iter().sum::<f32>() / cycle.len() as f32).abs();
    sound.chunks_exact(cycle).map(mean).fold(0., f32::max)
}

/// It would take room, move with Amount and Position, and thump when a note ends.
#[test]
fn no_warp_leaves_a_constant_part() {
    let mut wrong = vec![];
    for (name, table, position) in waves().into_iter().chain(pulses()) {
        for warp in Warp::ALL {
            for amount in [-1., -0.5, 0.5, 1.] {
                for (cycle, limit) in CYCLES {
                    for start in [0, 1 << 30, 3 << 30] {
                        let aim = Aim {
                            table,
                            warp,
                            position,
                            amount,
                            ..aim((4294967296 / cycle as u64) as u32)
                        };
                        let aims = std::iter::repeat_n(aim, 2 * FRAMES / STEP);
                        let [left, _] = play(&mut Oscillator::new(&[start], aim), aims, &[STEP]);
                        let there = constant(&left, cycle);
                        if there > limit {
                            let hz = 96000 / cycle;
                            wrong.push(format!(
                                "{warp:?} {amount} {name} {hz} Hz {start}: {there:.3}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

/// A note that is held gets a warp, all at once or by a knob that turns quickly. A constant
/// part that comes with it, and goes slowly, would thump.
#[test]
fn a_warp_that_comes_does_not_thump() {
    let mut wrong = vec![];
    for (name, table, position) in pulses() {
        for warp in &Warp::ALL[1..] {
            for amount in [-1., -0.5, 0.5, 1.] {
                for (cycle, limit) in CYCLES {
                    let there = Aim {
                        table,
                        warp: *warp,
                        position,
                        amount,
                        // Three unison voices with one sound.
                        left: [1. / 3.; UNISON],
                        ..aim((4294967296 / cycle as u64) as u32)
                    };
                    let none = Aim {
                        warp: Warp::Off,
                        ..there
                    };
                    let turned = |way: f32| Aim {
                        amount: amount * way,
                        ..there
                    };
                    let slowly: Vec<_> = (0..32).map(|i| turned(i as f32 / 32.)).collect();
                    for (how, before, change) in [
                        ("comes", none, vec![]),
                        ("goes", there, vec![]),
                        ("jumps", turned(0.), vec![]),
                        ("turns", turned(0.), slowly),
                    ] {
                        let after = if how == "goes" { none } else { there };
                        // The change, and the 5 ms in which a new warp fades in.
                        let begins = 64 + change.len() + FADE;
                        let aims = [vec![before; 64], change, vec![after; 128]].concat();
                        let mut osc = Oscillator::new(&[0; 3], before);
                        let [left, _] = play(&mut osc, aims.into_iter(), &[STEP]);
                        let begins = (begins * STEP).next_multiple_of(cycle);
                        let there = constant(&left[begins..], cycle);
                        if there > limit {
                            let hz = 96000 / cycle;
                            wrong.push(format!(
                                "{warp:?} {amount} {how}, {name} {hz} Hz: {there:.3}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

/// The two waves repeat together only after some cycles of the note, or never.
#[test]
fn fm_from_another_pitch_does_not_begin_with_a_push() {
    let mut wrong = vec![];
    let phases: Vec<_> = (1..8u32).map(|u| u.wrapping_mul(0x9e37_79b9)).collect();
    for (name, table, position) in waves().into_iter().chain(pulses()) {
        for (times, cycles) in [(0.25, 4), (0.5, 2), (1.5, 2), (2., 1), (3., 1), (1.26, 4)] {
            for amount in [-0.3, 0.7, 1.] {
                for count in [1, 7] {
                    // As loud with any number of voices, and up to 10 cents apart.
                    let loud = [1. / (count as f32).sqrt(); UNISON];
                    let apart = |hz: f64| {
                        std::array::from_fn(|u| (hz * (1. + 0.002 * (u as f64 - 3.))) as u32)
                    };
                    let aim = Aim {
                        table,
                        warp: Warp::Fm,
                        position,
                        amount,
                        other_table: table,
                        other_position: position,
                        increment: apart(16777216.),
                        other_increment: apart(16777216. * times),
                        left: loud,
                        right: loud,
                    };
                    let mut osc = Oscillator::new(&phases[..count], aim);
                    let [left, _] = play(&mut osc, std::iter::repeat_n(aim, 64), &[STEP]);
                    let there = constant(&left, 256 * cycles);
                    if there > 0.15 {
                        wrong.push(format!(
                            "{name}, {count} voices from {times} x at {amount}: {there:.3}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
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
        for periods in [23, 45, 179, 357] {
            let before = spectrum_of(plain, periods, 1);
            for warp in &Warp::ALL[1..] {
                let little = Aim {
                    warp: *warp,
                    amount: 0.001,
                    ..plain
                };
                let after = spectrum_of(little, periods, 1);
                // Up to 10 kHz.
                let lost = (periods..FRAMES * 10 / 48).step_by(periods).map(|i| {
                    let [before, after] = [before[i], after[i]].map(|[a, b]| a * a + b * b);
                    10. * (before / after).log10()
                });
                let lost = lost.fold(0., f64::max);
                if lost > 1. {
                    let hz = hertz(periods);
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
            table: if i < 30 { shapes() } else { glass() },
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
    let glassy = Aim {
        table: glass(),
        ..quiet
    };
    let mut changes = vec![(quiet, hard_left), (quiet, glassy)];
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

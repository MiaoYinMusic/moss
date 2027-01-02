//! Check the numbers of Compressor, Limiter and Gate with sounds, not with constants: a detector
//! that follows a wave shows its faults only there.

mod answer;
mod presets;

use super::music;
use super::*;
use Effect::{Compressor, Gate, Limiter};

const SECOND: usize = 48000;
/// Numbers of a Compressor.
const DIGITAL: f64 = 0.;
const OPTO: f64 = 1.;
const VCA: f64 = 2.;
const CHARACTERS: [f64; 3] = [DIGITAL, OPTO, VCA];

type Knobs<'a> = &'a [(u16, f64)];

fn tone(n: usize, hz: f64, level: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (db(level) * (TAU * hz * i as f64 / RATE).sin()) as f32)
        .collect()
}

/// A wave with two partials whose highest crest comes once in a period.
fn bass(n: usize, hz: f64, level: f64) -> Vec<f32> {
    let wave = |i: usize| {
        let p = TAU * hz * i as f64 / RATE;
        p.sin() + 0.5 * (2. * p).sin() + 0.25 * (3. * p).sin()
    };
    let top = (0..SECOND).map(|i| wave(i).abs()).fold(0., f64::max);
    (0..n).map(|i| (db(level) * wave(i) / top) as f32).collect()
}

/// A tone that is loud between two frames and nearly silent elsewhere.
fn burst(n: usize, loud: std::ops::Range<usize>, level: f64, rest: f64) -> Vec<f32> {
    let mut x = tone(n, 1000., 0.);
    for (i, x) in x.iter_mut().enumerate() {
        *x *= db(if loud.contains(&i) { level } else { rest }) as f32;
    }
    x
}

/// Kick, snare and hats at 120 beats a minute.
fn drums(n: usize) -> Vec<f32> {
    let hiss = noise(n);
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE;
            let beat = t % 0.5;
            let kick = 0.6
                * (TAU * (50. * beat + 2.4 * (1. - (-65. * beat).exp()))).sin()
                * (-12. * beat).exp();
            let w = f64::from(hiss[i]);
            let snare = if t % 1. >= 0.5 {
                (0.23 * w + 0.17 * (TAU * 187. * beat).sin()) * (-20. * beat).exp()
            } else {
                0.
            };
            (kick + snare + 0.08 * w * (-65. * (beat % 0.25)).exp()) as f32
        })
        .collect()
}

/// The sound and the reduction in dB after each frame.
fn follow(effect: Effect, knobs: Knobs, x: &[f32]) -> (Vec<f32>, Vec<f64>) {
    let (mut p, c) = create(effect, RATE, knobs);
    let mut y = x.to_vec();
    let mut found = Vec::with_capacity(x.len());
    for x in y.chunks_mut(1) {
        let mut right = [x[0]];
        p.process(&TRANSPORT, &[], Instant::now(), x, &mut right);
        found.push(f64::from(c.meters().reduction));
    }
    (y, found)
}

fn play(effect: Effect, knobs: Knobs, x: &[f32]) -> Vec<f32> {
    let (mut p, _) = create(effect, RATE, knobs);
    render(&mut *p, x).0
}

/// The best constant gain from x to y in dB, and what it leaves, in dB below y.
fn gain_and_rest(x: &[f32], y: &[f32]) -> (f64, f64) {
    let dot = |a: &[f32], b: &[f32]| -> f64 {
        (a.iter().zip(b).map(|(a, b)| f64::from(*a) * f64::from(*b))).sum()
    };
    let gain = dot(x, y) / dot(x, x);
    let rest = x
        .iter()
        .zip(y)
        .map(|(x, y)| f64::from(*y) - gain * f64::from(*x));
    let rest: f64 = rest.map(|v| v * v).sum();
    let below = rest / (gain * gain * dot(x, x));
    (20. * gain.log10(), 10. * below.max(1e-20).log10())
}

/// Energy above 3 kHz in 8192 frames around a frame, in dB against all.
fn above(y: &[f32], at: usize) -> f64 {
    const N: usize = 8192;
    let window = |i: usize| 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos();
    let mut x: Vec<Frame> = (0..N)
        .map(|i| [window(i) * f64::from(y[at - N / 2 + i]), 0.])
        .collect();
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - N.trailing_zeros());
        if j > i {
            x.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= N {
        for k in 0..size / 2 {
            let (s, c) = (-TAU * k as f64 / size as f64).sin_cos();
            for i in (k..N).step_by(size) {
                let [a, b] = x[i + size / 2];
                let (a, b) = (a * c - b * s, a * s + b * c);
                x[i + size / 2] = [x[i][0] - a, x[i][1] - b];
                x[i] = [x[i][0] + a, x[i][1] + b];
            }
        }
        size *= 2;
    }
    let sum = |x: &[Frame]| -> f64 { x.iter().map(|[a, b]| a * a + b * b).sum() };
    10. * (sum(&x[512..N / 2]) / sum(&x[..N / 2])).log10()
}

/// When a reduction first gets to a level, in ms.
fn when(found: &[f64], gets: impl Fn(f64) -> bool) -> f64 {
    let at = found.iter().position(|v| gets(*v));
    at.map_or(f64::NAN, |i| i as f64 * 1000. / RATE)
}

fn near(found: f64, wanted: f64, off: f64, what: &str) {
    assert!(
        (found - wanted).abs() <= off,
        "{what}: {found}, not {wanted}"
    );
}

#[test]
fn a_compressor_reduces_a_sine_by_what_its_curve_says() {
    let mut wrong = vec![];
    let times = [(10., 150.), (1., 50.), (0.1, 5.), (50., 50.), (30., 100.)];
    for (attack, release) in times {
        for hz in [30., 50., 100., 1000., 10000.] {
            for level in [-15., 0.] {
                let x = tone(2 * SECOND, hz, level);
                let (mut p, c) = create(Compressor, RATE, &[(3, attack), (4, release)]);
                let y = render(&mut *p, &x).0;
                let (gain, rest) = gain_and_rest(&x[SECOND..], &y[SECOND..]);
                let wanted = compressor_curve(&|id| c.get(id), level) - level;
                let what = format!("{hz} Hz, {level} dB, {attack}/{release}");
                near(gain, wanted, 0.1, &what);
                // Release 5 hears what little ripple the envelope has.
                let most = if release < 50. { -50. } else { -75. };
                if rest > most {
                    wrong.push(format!("{what}: {rest} dB of new sound"));
                }
                near((-c.meters().reduction).into(), wanted, 0.15, &what);
                near(
                    20. * f64::from(c.meters().level).log10(),
                    level,
                    0.15,
                    &what,
                );
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The curve with a Range.
    let knobs = [(0, -40.), (1, 8.), (24, 8.), (8, 60.), (6, 3.)];
    let x = tone(SECOND, 1000., -3.);
    let (mut p, c) = create(Compressor, RATE, &knobs);
    let y = render(&mut *p, &x).0;
    let gain = gain_and_rest(&x[SECOND / 2..], &y[SECOND / 2..]).0;
    near(
        gain - 3.,
        compressor_curve(&|id| c.get(id), -3.),
        0.1,
        "Range",
    );
}

#[test]
fn a_loud_bass_keeps_its_wave() {
    for hz in [42., 56., 82.] {
        let x = bass(3 * SECOND, hz, 0.);
        let rest = |knobs: Knobs| {
            let y = play(Compressor, knobs, &x);
            gain_and_rest(&x[2 * SECOND..], &y[2 * SECOND..]).1
        };
        for character in [DIGITAL, VCA] {
            for (attack, release) in [(1., 50.), (10., 150.)] {
                let found = rest(&[(20, character), (3, attack), (4, release)]);
                assert!(found < -100., "{character}, {hz} Hz: {found}");
            }
        }
        let found = rest(&[(20, OPTO)]);
        assert!(found < -70., "Opto, {hz} Hz: {found}");
    }
}

#[test]
fn a_fast_compressor_adds_no_partials() {
    let x = [tone(3 * SECOND, 50., 0.), tone(3 * SECOND, 5000., 0.)];
    for character in CHARACTERS {
        let y = play(Compressor, &[(20, character), (3, 1.), (4, 50.)], &x[0]);
        let low = gain_and_rest(&x[0][2 * SECOND..], &y[2 * SECOND..]).1;
        assert!(low < -80., "{character}: {low} dB at 50 Hz");
        let knobs = [(20, character), (3, 0.1), (4, 5.), (1, 12.), (2, 0.)];
        let y = play(Compressor, &knobs, &x[1]);
        let high = gain_and_rest(&x[1][2 * SECOND..], &y[2 * SECOND..]).1;
        assert!(high < -90., "{character}: {high} dB at 5 kHz");
    }
}

/// Threshold -30 dB without a knee.
const HARD: [(u16, f64); 2] = [(0, -30.), (2, 0.)];

#[test]
fn attack_and_release_take_the_time_of_their_knobs() {
    for (character, wanted) in [
        (DIGITAL, [10., 10., 10.]),
        (OPTO, [13.6, 11.6, 11.]),
        (VCA, [10.3, 3.8, 1.7]),
    ] {
        for (over, wanted) in [10., 20., 30.].into_iter().zip(wanted) {
            let x = burst(2 * SECOND, SECOND / 2..2 * SECOND, over - 30., -90.);
            let (_, found) = follow(Compressor, &[&HARD[..], &[(20, character)]].concat(), &x);
            let end = 0.632 * found[2 * SECOND - 1];
            let found = when(&found[SECOND / 2..], |v| v >= end);
            let off = if character == DIGITAL {
                0.5
            } else {
                0.15 * wanted
            };
            near(
                found,
                wanted,
                off,
                &format!("attack of {character} at {over} dB"),
            );
        }
    }
    let x = burst(6 * SECOND, 0..SECOND, -10., -90.);
    for release in [5., 50., 150., 500., 1500.] {
        let (_, found) = follow(Compressor, &[&HARD[..], &[(4, release)]].concat(), &x);
        let end = 0.368 * found[SECOND - 1];
        let found = when(&found[SECOND..], |v| v <= end);
        near(found, release, f64::max(1.2, 0.03 * release), "release");
    }
    // A VCA lets go on a straight line in dB: 10 dB of the level in the time of Release, of which
    // three quarters are heard at this Ratio. It does not slow down in front of what comes next.
    for floor in [-90., -27.] {
        let x = burst(2 * SECOND, 0..SECOND, -10., floor);
        let (_, found) = follow(Compressor, &[&HARD[..], &[(20, VCA)]].concat(), &x);
        let at = |ms: usize| found[SECOND + 48 * ms];
        near(at(0) - at(150), 7.5, 0.3, "10 dB of a VCA");
        near(at(50) - at(100), at(100) - at(150), 0.1, "line");
        near(at(150) - at(200), at(100) - at(150), 0.1, "end of the line");
    }
}

/// Two characters that do the same within 0.2 dB would be one too many.
#[test]
fn the_gain_of_a_vca_is_half_a_decibel_from_that_of_a_digital_one() {
    for (name, part) in [
        ("drums", music::drums()),
        ("voice", music::voice()),
        ("bass", music::bass()),
    ] {
        let x: Vec<f32> = part.iter().map(|[l, r]| (0.5 * (l + r)) as f32).collect();
        let [digital, vca] = [0., VCA].map(|character| {
            let knobs = [(0, -20.), (1, 4.), (3, 10.), (4, 150.), (20, character)];
            follow(Compressor, &knobs, &x).1
        });
        let apart = digital.iter().zip(&vca).map(|(a, b)| (a - b).abs());
        let apart = apart.sum::<f64>() / digital.len() as f64;
        println!("{name}: {apart:.2} dB on average");
        assert!(apart >= 0.5, "{name}: {apart:.2} dB");
    }
}

#[test]
fn an_opto_remembers_a_long_loud_part() {
    let times = |ms: usize| {
        let end = 48 * ms;
        let x = burst(end + 6 * SECOND, 0..end, -10., -90.);
        let (_, found) = follow(Compressor, &[&HARD[..], &[(20, OPTO)]].concat(), &x);
        let start = found[end - 1];
        [0.5, 0.1].map(|part| when(&found[end..], |v| v <= part * start))
    };
    let [half, tenth] = times(20);
    assert!((60. ..=100.).contains(&half) && (150. ..=300.).contains(&tenth));
    let [half, tenth] = times(1000);
    assert!((60. ..=100.).contains(&half), "{half}");
    assert!((1500. ..=2600.).contains(&tenth), "{tenth}");
}

#[test]
fn hold_and_lookahead_stop_only_the_release() {
    let most = |hold: f64, character| {
        let x = burst(SECOND, 4800..4848, -10., -200.);
        let knobs = [&HARD[..], &[(25, hold), (20, character)]].concat();
        let (_, found) = follow(Compressor, &knobs, &x);
        found.into_iter().fold(0., f64::max)
    };
    for character in CHARACTERS {
        let plain = most(0., character);
        assert!(plain > 0.5 && plain < 12., "{plain}");
        for hold in [20., 50., 500.] {
            near(most(hold, character), plain, 0.1, "a hit of 1 ms");
        }
    }
    // Hold begins when the loud part ends.
    let x = burst(2 * SECOND, 0..SECOND, -10., -60.);
    for character in CHARACTERS {
        let knobs = [&HARD[..], &[(25, 200.), (4, 50.), (20, character)]].concat();
        let (_, found) = follow(Compressor, &knobs, &x);
        let end = 0.98 * found[SECOND - 1];
        let left = when(&found[SECOND..], |v| v < end);
        assert!((195. ..260.).contains(&left), "{character}: {left} ms");
    }
    // What Lookahead has begun lasts until the hit is heard.
    let x = burst(SECOND, 4800..4896, -10., -200.);
    let mean = |release| {
        let knobs = [&HARD[..], &[(3, 1.), (4, release), (26, 2.)]].concat();
        let (_, found) = follow(Compressor, &knobs, &x);
        found[4800 + 240..4896 + 240].iter().sum::<f64>() / 96.
    };
    let [short, long] = [5., 150.].map(mean);
    near(short, long, 0.2, "a hit of 2 ms");
    assert!(short > 14.5, "{short}");
}

#[test]
fn a_curve_that_hardly_moves_does_not_change_the_attack() {
    let x = burst(SECOND, 4800..6720, -10., -200.);
    let (mut p, _) = create(Compressor, RATE, &[(0, -30.)]);
    let plain = render(&mut *p, &x).0;
    let (mut p, c) = create(Compressor, RATE, &[(0, -30.)]);
    let mut y = x.clone();
    for (i, x) in y.chunks_mut(16).enumerate() {
        c.set(0, -30. + 1e-6 * (i % 2) as f64);
        let mut right = [0.; 16];
        right[..x.len()].copy_from_slice(x);
        let n = x.len();
        p.process(&TRANSPORT, &[], Instant::now(), x, &mut right[..n]);
    }
    for (a, b) in y.iter().zip(plain).filter(|(_, b)| b.abs() > 1e-3) {
        near(20. * f64::from(a / b).log10(), 0., 0.01, "the gain");
    }
}

/// Plays a tone and turns one knob in the middle of it.
fn turned(p: &mut dyn AudioProcessor, c: &Controls, x: &[f32], id: u16, to: f64) -> Vec<f32> {
    let half = x.len() / 2;
    let mut y = render(p, &x[..half]).0;
    c.set(id, to);
    y.extend(render(p, &x[half..]).0);
    y
}

#[test]
fn a_jump_of_any_number_makes_no_click() {
    let x = tone(2 * SECOND, 1000., -6.);
    let mut wrong = vec![];
    let jumps = |effect, id: u16| match (effect, id) {
        (_, 0) if effect != Limiter => (-6., -60.),
        (Compressor, 6) | (Limiter, 0) => (0., 24.),
        (Limiter, 1) => (0., -12.),
        // At -96 dB a Gate is as good as silent, and at 0 it does nothing.
        (Gate, 5) => (0., 96.),
        (_, 12) => (0., 1000.),
        (_, 22) => (20., 2000.),
        _ => (f64::NAN, f64::NAN),
    };
    for (effect, base, most) in [
        (Compressor, vec![(0, -30.), (3, 10.), (4, 150.)], -75.),
        (Compressor, vec![(0, -30.), (3, 0.1), (4, 5.)], -68.),
        (Gate, vec![(0, -20.)], -68.),
        // 24 dB more within 20 ms.
        (Limiter, vec![(0, 6.)], -65.),
    ] {
        for p in effect.parameters() {
            // Listen and Delta play another sound.
            if matches!(p.id, 23 | 28) {
                continue;
            }
            let (low, high) = match jumps(effect, p.id) {
                (low, _) if low.is_nan() => [f64::MIN, f64::MAX].map(|end| p.clamp(end)).into(),
                pair => pair,
            };
            let choices = match p.kind {
                Kind::Choice(names) => names.len(),
                _ => 2,
            };
            for (from, to) in (0..choices).flat_map(|a| (0..choices).map(move |b| (a, b))) {
                if from == to {
                    continue;
                }
                let value = |i: usize| match p.kind {
                    Kind::Choice(_) => i as f64,
                    _ => [low, high][i],
                };
                let mut knobs = base.clone();
                if p.id == 22 {
                    knobs.push((21, 1.));
                }
                knobs.push((p.id, value(from)));
                let (mut device, c) = create(effect, RATE, &knobs);
                let y = turned(&mut *device, &c, &x, p.id, value(to));
                let found = above(&y, SECOND + 480);
                // A tone that comes into the detector through a filter is an attack. At 0.1 ms
                // the gain follows its crests, as it does with every tone that begins.
                let most = match p.id {
                    21 if base.contains(&(3, 0.1)) => -45.,
                    22 if base.contains(&(3, 0.1)) => -60.,
                    _ => most,
                };
                if found > most {
                    let (from, to) = (value(from), value(to));
                    wrong.push(format!(
                        "{effect:?} {:?}, {} from {from} to {to}: {found} dB",
                        base[1..].first(),
                        p.name
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_lower_range_caps_held_reduction_without_a_click() {
    let x = tone(2 * SECOND, 1000., 0.);
    let changed = SECOND + 60 * SECOND / 1000;
    for character in CHARACTERS {
        for auto in [0., 1.] {
            let knobs = [
                (0, -50.),
                (1, 10.),
                (4, 1000.),
                (5, auto),
                (20, character),
                (24, 60.),
                (25, 500.),
            ];
            let (mut p, c) = create(Compressor, RATE, &knobs);
            let mut y = render(&mut *p, &x[..SECOND]).0;
            assert!(c.meters().reduction > 30., "{knobs:?}");
            c.set(24, 6.);
            y.extend(render(&mut *p, &x[SECOND..changed]).0);
            let reduction = c.meters().reduction;
            assert!(reduction < 6.1, "{knobs:?}: {reduction}");
            y.extend(render(&mut *p, &x[changed..]).0);
            let found = above(&y, SECOND + 480);
            assert!(found < -68., "{knobs:?}: {found} dB");
        }
    }
}

/// Under the threshold after a loud second, the laws differ most.
#[test]
fn a_switch_while_a_compressor_lets_go_glides() {
    let x = burst(SECOND + 9600, 0..SECOND, -6., -50.);
    for (id, from, to) in [
        (5, 1., 0.),
        (5, 0., 1.),
        (20, DIGITAL, VCA),
        (20, VCA, DIGITAL),
        (20, OPTO, DIGITAL),
        (20, DIGITAL, OPTO),
        (20, OPTO, VCA),
        (20, VCA, OPTO),
    ] {
        let (mut p, c) = create(Compressor, RATE, &[(0, -30.), (id, from)]);
        render(&mut *p, &x);
        c.set(id, to);
        let mut before = None;
        for x in tone(4800, 1000., -50.).chunks_mut(1) {
            let mut right = [x[0]];
            p.process(&TRANSPORT, &[], Instant::now(), x, &mut right);
            let now = c.meters().reduction;
            let step = now - before.replace(now).unwrap_or(now);
            assert!(step.abs() < 0.05, "{id} from {from} to {to}: {step} dB");
        }
    }
}

#[test]
fn what_is_switched_off_is_forgotten() {
    let silence = [0.; SECOND];
    let x = tone(SECOND, 1000., -10.);
    // Auto Release after a loud second, and every rich part while nothing plays.
    let (mut p, c) = create(Compressor, RATE, &[(0, -30.), (5, 1.)]);
    render(&mut *p, &x);
    c.set(5, 0.);
    render(&mut *p, &tone(2 * SECOND, 1000., -40.));
    assert!(c.meters().reduction < 0.01, "{}", c.meters().reduction);
    for (id, on) in [
        (5, 1.),
        (10, 1.),
        (11, 0.),
        (20, OPTO),
        (20, VCA),
        (26, 2.),
        (21, 1.),
        (12, 200.),
    ] {
        let (mut p, c) = create(Compressor, RATE, &[(0, -30.), (id, on)]);
        let off = Compressor.parameter(id).unwrap().default;
        render(&mut *p, &x);
        c.set(id, off);
        render(&mut *p, &silence);
        c.set(id, on);
        let y = render(&mut *p, &tone(SECOND, 1000., -60.));
        assert!(
            c.meters().reduction < 0.01,
            "{id}: {}",
            c.meters().reduction
        );
        assert!(y.0.iter().any(|v| *v != 0.));
    }
}

#[test]
fn delta_and_the_output_add_up_to_the_input() {
    let x = drums(SECOND);
    for mix in [35., 100.] {
        for ahead in [0., 2.] {
            let knobs = |delta| [(0, -40.), (8, mix), (26, ahead), (28, delta)];
            let [y, delta] = [0., 1.].map(|delta| play(Compressor, &knobs(delta), &x));
            assert!(delta.iter().any(|v| v.abs() > 0.05));
            let late = (ahead * 120.) as usize;
            for i in late..SECOND {
                assert!((y[i] + delta[i] - x[i - late]).abs() < 1e-7);
            }
        }
    }
    for ahead in [0., 1.] {
        let [y, delta] = [0., 1.].map(|d| play(Limiter, &[(0, 12.), (26, ahead), (28, d)], &x));
        let late = [96, 288][ahead as usize];
        for i in late..SECOND {
            // It is never louder than the output, so the ceiling holds for it, too.
            let taken = db(12.) as f32 * x[i - late] - y[i];
            let wanted = if taken.abs() > y[i].abs() {
                y[i]
            } else {
                taken
            };
            assert!((delta[i] - wanted).abs() < 1e-6, "{i}");
        }
    }
}

#[test]
fn a_compressor_with_nothing_to_do_changes_no_bit() {
    let x: Vec<f32> = drums(SECOND).iter().map(|v| v * 0.01).collect();
    for character in CHARACTERS {
        for auto in [0., 1.] {
            assert_eq!(play(Compressor, &[(20, character), (5, auto)], &x), x);
        }
    }
    // Auto Gain gives back half of what can be taken, and Range limits that.
    let knobs = [(0, -30.), (1, 8.), (7, 1.), (24, 8.)];
    let y = play(Compressor, &knobs, &x);
    near(gain_and_rest(&x, &y).0, 4., 0.01, "Auto Gain");
}

#[test]
fn the_filters_of_the_detectors_do_what_their_curve_says() {
    for effect in [Compressor, Gate] {
        for (low_cut, mode) in [(0., 1.), (0., 2.), (200., 0.), (200., 2.)] {
            let knobs = [(12, low_cut), (21, mode), (22, 1000.), (23, 1.)];
            for hz in [50., 100., 500., 1000., 2000., 8000.] {
                let (mut p, c) = create(effect, RATE, &knobs);
                let x = tone(SECOND, hz, -6.);
                let y = render(&mut *p, &x).0;
                let level = |x: &[f32]| {
                    let x = x[SECOND / 2..].iter().map(|v| f64::from(*v).powi(2));
                    10. * x.sum::<f64>().log10()
                };
                let wanted = side_filter_response(&|id| c.get(id), RATE, hz);
                near(
                    level(&y) - level(&x),
                    wanted,
                    0.05,
                    &format!("{hz} Hz, {knobs:?}"),
                );
            }
        }
        let knobs =
            |id| [0., 1., 1000.][[21, 22].iter().position(|v| *v == id).map_or(0, |i| i + 1)];
        near(
            side_filter_response(&knobs, RATE, 500.),
            -12.3,
            0.1,
            "an octave below",
        );
    }
}

#[test]
fn a_detector_low_cut_near_zero_lets_the_compressor_rest() {
    let mut device = crate::dynamics::Compressor::new(RATE, Default::default());
    let table = Compressor.parameters();
    let mut values: Vec<_> = table.iter().map(|p| p.default).collect();
    let low_cut = table.iter().position(|p| p.id == 12).unwrap();
    values[0] = -60.;
    values[4] = 5.;
    values[low_cut] = 100.;
    let mut settings = settings(0);
    device.configure(&values, settings);
    let x = tone(SECOND, 31.5, 0.);
    for &x in &x[..SECOND / 2] {
        device.tick([f64::from(x); 2]);
    }
    values[low_cut] = 0.0001;
    settings.glide = 960;
    device.configure(&values, settings);
    for &x in &x[SECOND / 2..] {
        device.tick([f64::from(x); 2]);
    }
    assert!(device.seen().reduction > 0.);
    for _ in 0..2 * SECOND {
        device.tick([0.; 2]);
    }
    device.seen();
    assert_eq!(device.tick([0.; 2]), [0.; 2]);
    assert_eq!(device.seen().reduction, 0.);
    assert!(device.at_rest());
}

#[test]
fn a_reader_gets_every_slice_once_also_in_silence() {
    for effect in [Compressor, Gate, Limiter] {
        let (mut p, c) = create(effect, RATE, &[]);
        let mut x: Vec<f32> = (0..256 * 40).map(|i| 1e-3 * (i / 256 + 1) as f32).collect();
        x.extend(vec![0.; 256 * 300]);
        let (mut seen, mut all) = (0, Vec::<Slice>::new());
        for (i, x) in x.chunks_mut(300).enumerate() {
            let mut right = vec![0.; x.len()];
            p.process(&at(i * 300), &[], Instant::now(), x, &mut right);
            let mut into = [Slice::default(); 7];
            let end = c.since(seen, &mut into);
            all.extend(&into[..(end - seen) as usize]);
            seen = end;
        }
        assert_eq!((seen, all.len()), (340, 340), "{effect:?}");
        for (i, slice) in all.iter().enumerate() {
            let wanted = if i < 40 { 1e-3 * (i + 1) as f32 } else { 0. };
            assert_eq!(slice.input, wanted);
        }
        // Who comes late gets the newest ones that are kept, and who has less room the newest.
        for (i, x) in vec![1f32; 256 * 1100].chunks_mut(512).enumerate() {
            let mut right = vec![0.; x.len()];
            let song = at(256 * 340 + i * 512);
            p.process(&song, &[], Instant::now(), x, &mut right);
        }
        let mut into = vec![Slice::default(); 2000];
        assert_eq!(c.since(seen, &mut into), 1440);
        assert_eq!([into[1022].input, into[1023].input], [1., 0.]);
        let mut into = [Slice::default(); 3];
        assert_eq!(c.since(1439, &mut into), 1440);
        assert_eq!(into.map(|s| s.input), [1., 0., 0.]);
        assert_eq!(c.since(1440, &mut into), 1440);
    }
    let (mut p, c) = create(Effect::Eq, RATE, &[]);
    render(&mut *p, &[1.; 512]);
    assert_eq!(c.since(0, &mut [Slice::default(); 3]), 0);
}

#[test]
fn a_meter_shows_the_same_with_every_block_size() {
    let x = drums(256 * 64);
    for effect in [Compressor, Gate, Limiter] {
        let run = |block| {
            let (mut p, c) = create(
                effect,
                RATE,
                &[(0, if effect == Limiter { 9. } else { -20. })],
            );
            for (i, x) in x.clone().chunks_mut(block).enumerate() {
                let mut right = x.to_vec();
                p.process(&at(i * block), &[], Instant::now(), x, &mut right);
            }
            let mut slices = [Slice::default(); 64];
            assert_eq!(c.since(0, &mut slices), 64);
            slices
        };
        let wanted = run(256);
        assert!(wanted.iter().any(|s| s.reduction > 1.) && wanted[3].level > 0.);
        for block in [1, 100, 512] {
            assert_eq!(run(block), wanted, "{effect:?}");
        }
    }
}

#[test]
fn a_slice_says_where_in_the_song_it_was_heard() {
    for effect in [Effect::Gain, Compressor, Effect::Delay] {
        let (mut p, c) = create(effect, RATE, &[]);
        let mut play = |song: Transport, level: f32| {
            let (mut left, mut right) = ([level; 500], [level; 500]);
            p.process(&song, &[], Instant::now(), &mut left, &mut right);
        };
        for i in 0..10 {
            // The engine rounds the place of each block to a frame.
            play(at(48_000 + i * 500 + [0, 1][i % 2]), 0.6);
        }
        play(at(0), 0.5);
        let stopped = Transport {
            playing: false,
            ..at(500)
        };
        play(stopped, 0.4);
        play(stopped, 0.4);
        play(at(500), 0.3);

        let mut slices = [Slice::default(); 40];
        let count = c.since(0, &mut slices) as usize;
        let heard: Vec<_> = slices[..count].iter().map(|it| (it.at, it.input)).collect();
        // Each jump ends the slice that is not full yet, and nothing of one is in the other.
        let mut wanted: Vec<_> = (0..20).map(|i| (Some(48_000 + i * 256), 0.6)).collect();
        wanted.extend([(Some(0), 0.5), (Some(256), 0.5)]);
        wanted.extend([(None, 0.4); 4]);
        wanted.push((Some(500), 0.3));
        assert_eq!(heard, wanted, "{effect:?}");
    }
}

/// The engine calls it when an effect is off, and then there is no next block.
#[test]
fn what_was_heard_before_a_silence_is_not_lost() {
    for effect in [Effect::Gain, Effect::Delay] {
        let (mut p, c) = create(effect, RATE, &[]);
        let mut slices = [Slice::default(); 3];
        process(&mut *p, &at(0), &mut [0.5; 100], &mut [0.5; 100]);
        p.silence();
        assert_eq!(c.since(0, &mut slices), 1);
        assert_eq!((slices[0].at, slices[0].input), (Some(0), 0.5));
        process(&mut *p, &at(100), &mut [0.1; 256], &mut [0.1; 256]);
        assert_eq!(c.since(1, &mut slices), 2);
        assert_eq!((slices[0].at, slices[0].input), (Some(100), 0.1));
    }
}

/// Behind a track that is late, the sound belongs to an earlier place.
#[test]
fn a_slice_knows_that_its_sound_is_late() {
    for effect in [Effect::Gain, Effect::Delay] {
        let (mut p, c) = create(effect, RATE, &[]);
        p.sound_is_late(300);
        process(&mut *p, &at(0), &mut [0.; 512], &mut [0.; 512]);
        let mut slices = [Slice::default(); 2];
        assert_eq!(c.since(0, &mut slices), 2);
        assert_eq!(slices.map(|slice| slice.at), [Some(-300), Some(-44)]);
    }
}

#[test]
fn a_gain_keeps_slices() {
    let (mut p, c) = create(Effect::Gain, RATE, &[]);
    let mut x = vec![0.01; 512 * 4];
    x[900] = 0.7;
    // No meter reads between the blocks, so all of them but the last are gone there.
    render(&mut *p, &x);
    assert_eq!(c.meters().input, [0.01; 2]);
    let mut slices = [Slice::default(); 9];
    assert_eq!(c.since(0, &mut slices), 8);
    for (i, slice) in slices[..8].iter().enumerate() {
        let loudest = if i == 3 { 0.7 } else { 0.01 };
        assert_eq!([slice.input, slice.output], [loudest; 2], "{i}");
        assert_eq!([slice.level, slice.reduction], [0.; 2]);
    }
}

#[test]
fn a_delay_keeps_slices_across_its_cells() {
    // It is asleep until the noise comes in the middle of a slice and of a cell, and the song
    // does not begin with one of its cells.
    let mut x = noise(256 * 40);
    x[..2000].fill(0.);
    x[256 * 20..].fill(0.);
    let knobs = [(0, 0.), (1, 20.), (3, 0.)];
    let run = |block: usize| {
        let (mut p, c) = create(Effect::Delay, RATE, &knobs);
        let (mut left, mut right) = (x.clone(), x.clone());
        let blocks = left.chunks_mut(block).zip(right.chunks_mut(block));
        for (i, (l, r)) in blocks.enumerate() {
            p.process(&at(48_010 + i * block), &[], Instant::now(), l, r);
        }
        let mut slices = [Slice::default(); 41];
        assert_eq!(c.since(0, &mut slices), 40, "{block}");
        for (i, slice) in slices[..40].iter().enumerate() {
            let most = |x: &[f32]| x[i * 256..][..256].iter().fold(0f32, |m, x| m.max(x.abs()));
            assert_eq!(slice.input, most(&x), "{block}: {i}");
            let output = most(&left).max(most(&right));
            assert_eq!(slice.output, output, "{block}: {i}");
        }
        (slices, left, right)
    };
    let wanted = run(512);
    for block in [64, 100] {
        assert!(run(block) == wanted, "{block}");
    }
}

#[test]
fn unlinked_channels_come_together_again() {
    let (mut p, c) = create(Compressor, RATE, &[(0, -30.)]);
    let x = tone(SECOND, 1000., -6.);
    let mut run = |quiet: f32| {
        let mut l = x.clone();
        let mut r: Vec<f32> = x.iter().map(|v| v * quiet).collect();
        process(&mut *p, &TRANSPORT, &mut l, &mut r);
        let gain = |y: &[f32], g: f32| 20. * f64::from(y[SECOND - 12] / x[SECOND - 12] / g).log10();
        (gain(&l, 1.), gain(&r, quiet), (l, r))
    };
    let (l, r, _) = run(0.01);
    near(l, r, 1e-3, "linked");
    c.set(11, 0.);
    let (l, r, _) = run(0.01);
    assert!(l < -15. && r.abs() < 0.01, "{l} {r}");
    c.set(11, 100.);
    let (l, r, _) = run(0.01);
    near(l, r, 1e-3, "linked again");
    // One follower again, so both sides are the same to the last bit.
    let (.., (l, r)) = run(1.);
    assert_eq!(l[SECOND / 2..], r[SECOND / 2..]);
}

#[test]
fn lookahead_is_the_latency_and_needs_no_first_block() {
    for rate in [44100., 48000., 96000., 192000.] {
        for (effect, ms) in [
            (Compressor, &[0., 1., 5.][..]),
            (Gate, &[0., 1., 5.]),
            (Limiter, &[2., 6.]),
        ] {
            let choices = ms;
            for (choice, ms) in ms.iter().enumerate() {
                let (mut p, c) = create(effect, rate, &[(26, choice as f64), (0, 0.)]);
                let late = (ms * 0.001 * rate).round() as usize;
                assert_eq!((p.latency() as usize, c.latency() as usize), (late, late));
                let mut x = vec![0.; late + 9];
                (x[0], x[1]) = (1., 0.5);
                if effect == Limiter {
                    x.iter_mut().for_each(|v| *v *= 0.5);
                }
                let y = render(&mut *p, &x).0;
                let first = y.iter().position(|v| *v != 0.).unwrap();
                assert_eq!(first, late, "{effect:?} {ms} ms");
                // A curve cannot move it, and a hand can.
                let last = (choices.len() - 1) as f64;
                let to = event(0, 26, if choice == 0 { 1. } else { 0. });
                p.process(&TRANSPORT, &[to], Instant::now(), &mut [0.], &mut [0.]);
                assert_eq!(p.latency() as usize, late);
                assert_eq!(c.heard(26), choice as f64);
                c.set(26, last);
                assert!(p.latency() as usize >= late);
            }
        }
    }
}

/// The engine asks for the latency before the first frame, and a bounce cuts it off at its end.
/// If a device knew its Lookahead only later, all tracks without it would begin late.
#[test]
fn a_bounce_with_lookahead_begins_at_the_same_frame() {
    use moss_audio_engine::{Plan, PlanClip, PlanTrack, render_offline};
    let clip = PlanClip {
        reversed: false,
        start: 0,
        end: 100,
        first_frame: 0,
        gain: 1.,
        samples: noise(5000).into(),
        fade_in: Default::default(),
        fade_out: Default::default(),
    };
    let plan = Plan {
        tracks: vec![
            PlanTrack {
                key: 1,
                clips: [clip].into(),
                ..Default::default()
            },
            PlanTrack {
                key: 2,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let dry = render_offline(&plan, vec![], 0..100, RATE, |_| true).samples;
    assert!(dry[..200].iter().any(|v| *v != 0.));
    for effect in [Compressor, Gate, Limiter] {
        let last = effect.parameter(26).unwrap().clamp(f64::MAX);
        let (device, _) = create(effect, RATE, &[(26, last)]);
        let wet = render_offline(&plan, vec![(2, 1, device)], 0..100, RATE, |_| true);
        assert!(wet.samples == dry, "{effect:?}");
    }
}

#[test]
fn the_ceiling_holds_while_everything_changes() {
    let sounds = [
        noise(3 * SECOND),
        [1., 1., -1., -1.].repeat(3 * SECOND / 4),
        drums(3 * SECOND),
        bass(3 * SECOND, 55., 0.),
        burst(3 * SECOND, SECOND..SECOND + 3, 0., -30.),
    ];
    for (i, x) in sounds.iter().enumerate() {
        for drive in [6., 24.] {
            for ahead in [0., 1.] {
                let (mut p, c) = create(Limiter, RATE, &[(0, drive), (1, -1.), (26, ahead)]);
                let y = render(&mut *p, &x[..SECOND]).0;
                let peak = 20. * reconstructed_peak(&y[SECOND / 2..]).log10();
                assert!(peak <= -1., "{i} +{drive}: {peak}");
                let mut y = vec![];
                for (j, x) in x.chunks(1440).enumerate() {
                    c.set(26, (j % 2) as f64);
                    c.set(2, [10., 1000., 40.][j % 3]);
                    c.set(3, (j / 2 % 2) as f64);
                    y.extend(render(&mut *p, x).0);
                }
                let peak = 20. * reconstructed_peak(&y[..SECOND]).log10();
                assert!(peak <= -1., "{i} +{drive}, changing: {peak}");
            }
        }
    }
}

#[test]
fn delta_of_a_limiter_is_not_cut_off_at_the_ceiling() {
    for drive in [6., 9., 12., 18.] {
        let knobs = [(0, drive), (1, -1.), (28, 1.)];
        let x = tone(2 * SECOND, 220., 0.);
        let y = play(Limiter, &knobs, &x);
        let rest = gain_and_rest(&x[SECOND - 96..2 * SECOND - 96], &y[SECOND..]).1;
        assert!(rest < -100., "+{drive}: {rest}");
        let y = play(Limiter, &knobs, &drums(2 * SECOND));
        let peak = 20. * reconstructed_peak(&y).log10();
        assert!(peak <= -1., "+{drive}: {peak}");
    }
}

#[test]
fn a_limiter_keeps_the_wave_of_a_bass() {
    for ahead in [0, 1] {
        for (hz, most) in [(42., -75.), (62., -100.), (82., -100.)] {
            // Release at its default. The peaks of the partials lie between the samples too.
            let x = bass(3 * SECOND, hz, 5.);
            let y = play(Limiter, &[(1, -1.), (3, 0.), (26, ahead.into())], &x);
            let late = [96, 288][ahead as usize];
            let end = 3 * SECOND;
            let rest = gain_and_rest(&x[2 * SECOND - late..end - late], &y[2 * SECOND..]).1;
            assert!(rest < most, "{hz} Hz: {rest}");
        }
    }
}

#[test]
fn a_limiter_forgets_a_peak_sooner_than_a_loud_part() {
    let time = |ms: usize| {
        let end = SECOND / 2 + 48 * ms;
        let x = burst(end + 3 * SECOND, SECOND / 2..end, 11., -49.);
        let (_, found) = follow(Limiter, &[(1, -1.), (3, 1.)], &x);
        assert!(found[end] > 11.5, "{}", found[end]);
        when(&found[end + 300..], |v| v <= 1.) + 300. / 48.
    };
    let [short, long] = [10, 2000].map(time);
    assert!(short < 150., "{short}");
    assert!((400. ..700.).contains(&long), "{long}");
}

/// LUFS of a whole sound, as the export counts it.
fn loudness(x: &[f32]) -> f64 {
    let (mut p, c) = create(Limiter, RATE, &[(1, 0.)]);
    let y = render(&mut *p, x).0;
    assert_eq!(y.len(), x.len());
    c.loudness().unwrap().integrated
}

#[test]
fn a_fast_limiter_is_louder() {
    let x = drums(5 * SECOND);
    let [fast, slow] = [10., 200.]
        .map(|release| loudness(&play(Limiter, &[(0, 12.), (1, -1.), (2, release)], &x)));
    assert!(fast > slow + 1., "{fast} {slow}");
}

#[test]
fn a_limiter_tells_how_loud_the_song_is() {
    let parts = |parts: &[(f64, f64)]| {
        let mut x = vec![];
        for (seconds, level) in parts {
            x.extend(tone((seconds * RATE) as usize, 1000., *level));
        }
        x
    };
    for (x, wanted) in [
        (parts(&[(20., -23.)]), -23.),
        (parts(&[(20., -33.)]), -33.),
        (parts(&[(10., -36.), (60., -23.), (10., -36.)]), -23.),
        (parts(&[(20., -26.), (20.1, -20.), (20., -26.)]), -23.),
    ] {
        near(loudness(&x), wanted, 0.1, "integrated");
    }
    let (mut p, c) = create(Limiter, RATE, &[(1, -1.)]);
    let none = c.loudness().unwrap();
    assert_eq!(none.momentary, f64::NEG_INFINITY);
    assert_eq!((none.true_peak, none.reduction), (0., 0.));
    assert!(none.integrated.is_nan() || none.integrated == f64::NEG_INFINITY);
    render(&mut *p, &parts(&[(4., -20.), (0.5, -10.)]));
    let found = c.loudness().unwrap();
    near(found.momentary, -10., 0.1, "momentary");
    let short = 10. * ((0.5 * 10f64.powf(-1.) + 2.5 * 10f64.powf(-2.)) / 3.).log10();
    near(found.short_term, short, 0.1, "short-term");
    assert_eq!(found.reduction, 0.);
    // A tone at a quarter of the rate, halfway between its samples.
    let quarter = |level: f64| -> Vec<f32> {
        let x = db(level) as f32 * std::f32::consts::FRAC_1_SQRT_2;
        [x, x, -x, -x].repeat(SECOND / 4)
    };
    render(&mut *p, &quarter(-6.));
    let found = 20. * f64::from(c.loudness().unwrap().true_peak).log10();
    assert!((-6.0..=-5.6).contains(&found), "{found}");
    render(&mut *p, &quarter(3.));
    let found = c.loudness().unwrap();
    let shown = 20. * f64::from(found.true_peak).log10();
    near(shown, -1., 0.001, "true peak at the ceiling");
    near(found.reduction.into(), 4.2, 0.4, "reduction");
    // What is heard now goes on.
    render(&mut *p, &parts(&[(2., -30.)]));
    c.restart_loudness();
    render(&mut *p, &parts(&[(0.5, -30.)]));
    let found = c.loudness().unwrap();
    assert!(found.true_peak < 0.1 && found.reduction < 0.1, "{found:?}");
    render(&mut *p, &parts(&[(4., -30.)]));
    near(
        c.loudness().unwrap().integrated,
        -30.,
        0.1,
        "after the restart",
    );
    render(&mut *p, &vec![0.; 4 * SECOND]);
    let found = c.loudness().unwrap();
    assert_eq!([found.momentary, found.short_term], [f64::NEG_INFINITY; 2]);
    near(found.integrated, -30., 0.1, "after silence");
}

#[test]
fn matching_loudness_leaves_out_pieces_below_the_absolute_gate() {
    let power = |level| 10f64.powf((level + 0.691) / 10.) as f32;
    let piece = |level, gain| {
        let dry = power(level);
        Piece {
            dry,
            both: dry * gain,
            wet: dry * gain * gain,
        }
    };
    let mut pieces = vec![piece(-69., 1.); 10];
    pieces.extend([piece(-75., db(-12.) as f32); 40]);
    near(matching_makeup(&pieces, 1.).unwrap(), 0., 0.1, "makeup");
}

#[test]
fn a_restarted_limiter_counts_the_first_burst_after_it_wakes() {
    let (mut p, c) = create(Limiter, RATE, &[(2, 5.), (3, 0.)]);
    render(&mut *p, &vec![0.; SECOND]);
    c.restart_loudness();
    let mut x = tone(SECOND / 20, 1000., 6.);
    x.resize(SECOND / 5, 0.);
    render(&mut *p, &x);
    let heard = c.loudness().unwrap();
    assert!(heard.true_peak > 0.5 && heard.reduction > 5., "{heard:?}");
}

#[test]
fn stop_and_play_do_not_end_what_a_limiter_counts() {
    let (mut p, c) = create(Limiter, RATE, &[]);
    render(&mut *p, &tone(6 * SECOND, 1000., -10.));
    let before = c.loudness().unwrap();
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    process(&mut *p, &stopped, &mut [0.; 512], &mut [0.; 512]);
    render(&mut *p, &tone(SECOND, 1000., -30.));
    // The same after a jump, where the engine forgets what rings.
    p.silence();
    render(&mut *p, &tone(SECOND, 1000., -30.));
    let after = c.loudness().unwrap();
    near(after.integrated, before.integrated, 0.2, "integrated");
    assert_eq!(after.true_peak, before.true_peak);
}

#[test]
fn what_sounds_while_the_song_stands_is_not_measured() {
    const BAR: usize = 2 * SECOND;
    let (mut p, c) = create(Limiter, RATE, &[]);
    let mut play = |playing, bars: usize, level: f64| {
        let song = Transport {
            playing,
            ..TRANSPORT
        };
        let x = tone(bars * BAR, 1000., level);
        process(&mut *p, &song, &mut x.clone(), &mut x.clone());
        c.loudness().unwrap()
    };
    let of_song = |x: Loudness| (x.integrated, x.true_peak, x.reduction);
    let bar = play(true, 1, -20.);
    near(bar.integrated, -20., 0.1, "a bar of the song");
    // Somebody tries a sound that is much louder.
    let standing = play(false, 2, 6.);
    assert_eq!(of_song(standing), of_song(bar));
    // It is what one hears now.
    assert!(
        standing.momentary > -2. && standing.short_term > -2.,
        "{standing:?}"
    );
    assert_eq!(play(false, 2, -20.).integrated, bar.integrated);
    // Play goes on from there.
    let both = play(true, 1, -14.);
    let mean = 10. * ((10f64.powf(-2.) + 10f64.powf(-1.4)) / 2.).log10();
    near(both.integrated, mean, 0.2, "two bars of the song");
    // Only this begins anew, also while the song stands.
    play(false, 1, 0.);
    c.restart_loudness();
    let nothing = play(false, 1, -30.);
    assert_eq!(of_song(nothing), (f64::NEG_INFINITY, 0., 0.));
    near(play(true, 1, -30.).integrated, -30., 0.1, "a new bar");
}

/// It counts in blocks of 0.4 seconds.
#[test]
fn a_loud_sound_just_before_play_is_not_in_the_song() {
    let (mut p, c) = create(Limiter, RATE, &[]);
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    let mut tried = tone(SECOND, 1000., 0.);
    tried.extend(vec![0.; SECOND / 20]);
    process(&mut *p, &stopped, &mut tried.clone(), &mut tried);
    render(&mut *p, &tone(2 * SECOND, 1000., -30.));
    near(c.loudness().unwrap().integrated, -30., 0.1, "the song");
}

/// It is shorter than the pieces in which a Limiter counts.
#[test]
fn a_peak_just_before_stop_is_there_at_once() {
    let stopped = Transport {
        playing: false,
        ..TRANSPORT
    };
    for is_switched_off in [false, true] {
        let (mut p, c) = create(Limiter, RATE, &[]);
        render(&mut *p, &tone(SECOND / 20, 1000., 6.));
        if is_switched_off {
            p.silence();
        } else {
            process(&mut *p, &stopped, &mut [0.; 64], &mut [0.; 64]);
        }
        let at_stop = c.loudness().unwrap();
        assert!(
            at_stop.true_peak > 0.5 && at_stop.reduction > 5.,
            "{at_stop:?}"
        );
        process(&mut *p, &stopped, &mut [0.; SECOND], &mut [0.; SECOND]);
        let later = c.loudness().unwrap();
        assert_eq!(
            (at_stop.true_peak, at_stop.reduction),
            (later.true_peak, later.reduction)
        );
    }
}

#[test]
fn a_limiter_meters_the_quiet_output_of_delta() {
    let (mut p, c) = create(Limiter, RATE, &[(28, 1.)]);
    let (l, r) = render(&mut *p, &tone(SECOND, 1000., -20.));
    assert!(l.iter().chain(&r).all(|&x| x == 0.));
    assert_eq!(c.loudness().unwrap().true_peak, 0.);
}

/// How often the reduction of a Gate gets less than half of its Range.
fn openings(knobs: Knobs, x: &[f32]) -> usize {
    let (_, found) = follow(Gate, knobs, x);
    found
        .windows(2)
        .filter(|v| v[0] > 40. && v[1] <= 40.)
        .count()
}

#[test]
fn a_gate_opens_once_for_a_dying_note() {
    for hz in [41., 55., 110.] {
        let hiss = noise(2 * SECOND);
        let x: Vec<f32> = (0..2 * SECOND)
            .map(|i| {
                let Some(i) = i.checked_sub(SECOND / 10) else {
                    return 0.001 * hiss[i];
                };
                let t = i as f64 / RATE;
                let p = TAU * hz * t;
                let wave = p.cos() + 0.5 * (2. * p).cos() + 0.25 * (3. * p).cos();
                let note = 0.5 * wave / 1.75 * (-2.5 * t).exp();
                note as f32 + 0.001 * hiss[i]
            })
            .collect();
        let knobs = [(0, -30.), (1, 3.), (2, 0.1), (3, 0.), (4, 5.), (5, 80.)];
        assert_eq!(openings(&knobs, &x), 1, "{hz} Hz");
    }
}

#[test]
fn a_gate_with_lookahead_keeps_the_first_hit_and_the_last_note() {
    let x: Vec<f32> = (0..SECOND)
        .map(|i| {
            let t = i as f64 / RATE - 0.1;
            if (0. ..0.3).contains(&t) {
                (0.7 * (TAU * 60. * t + 1.).sin()) as f32
            } else {
                0.
            }
        })
        .collect();
    for ahead in [0., 1., 2.] {
        let y = play(
            Gate,
            &[(0, -20.), (2, 1.), (3, 0.), (4, 5.), (26, ahead)],
            &x,
        );
        let late = [0, 48, 240][ahead as usize];
        let level = |x: &[f32]| 10. * x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().log10();
        let lost = |at: usize| level(&x[at..at + 96]) - level(&y[at + late..at + late + 96]);
        let [first, last] = [lost(4800), lost(4800 + 14400 - 97)];
        near(last, 0., 0.5, "the last 2 ms");
        assert!(
            if ahead == 2. {
                first < 0.5
            } else {
                first > 0.5
            },
            "{ahead}: {first}"
        );
    }
}

#[test]
fn a_duck_is_quiet_while_the_key_is_loud() {
    let (mut p, c) = create(
        Gate,
        RATE,
        &[(0, -20.), (2, 0.1), (3, 0.), (4, 20.), (5, 12.), (24, 1.)],
    );
    let mut run = |key: f32| {
        let mut l = [0.5; 512];
        for _ in 0..20 {
            l = [0.5; 512];
            p.side_chain(&[key; 512], &[0.; 512]);
            p.process(&TRANSPORT, &[], Instant::now(), &mut l, &mut [0.; 512]);
        }
        (20. * f64::from(l[511] / 0.5).log10(), c.meters().reduction)
    };
    assert!(run(0.).0.abs() < 1e-3);
    let (gain, meter) = run(1.);
    near(gain, -12., 0.01, "ducked");
    near(meter.into(), 12., 0.01, "its meter");
    assert!(run(0.).0.abs() < 1e-3);
}

/// Asleep, a device costs nothing, and a print from the middle of a song is that of the song.
#[test]
fn closed_gates_and_quiet_compressors_sleep() {
    fn rests(mut device: impl Dsp, effect: Effect, turned: usize, x: &[f32]) {
        let table = effect.parameters();
        let values: Vec<_> = (table.iter().enumerate())
            .map(|(i, p)| {
                let value = if i == turned { f64::MAX } else { p.default };
                p.clamp(value)
            })
            .collect();
        device.configure(&values, settings(0));
        for x in x {
            device.tick([f64::from(*x); 2]);
        }
        let name = table[turned].name;
        // At its highest threshold a Gate stays closed.
        assert!(turned == 0 || !device.at_rest(), "{effect:?}, {name}");
        let seconds = (0..100).position(|_| {
            for _ in 0..SECOND {
                device.tick([0.; 2]);
            }
            device.at_rest()
        });
        assert!(seconds.is_some(), "{effect:?}, {name}");
    }
    let x = drums(SECOND);
    for turned in 0..Compressor.parameters().len() {
        rests(
            crate::dynamics::Compressor::new(RATE, Default::default()),
            Compressor,
            turned,
            &x,
        );
    }
    for turned in 0..Gate.parameters().len() {
        rests(crate::dynamics::Gate::new(RATE), Gate, turned, &x);
    }
    for turned in 0..Limiter.parameters().len() {
        let device = crate::dynamics::Limiter::new(RATE, Default::default());
        rests(device, Limiter, turned, &x);
    }
}

#[test]
fn a_curve_begins_to_bend_where_its_knee_begins() {
    for (character, knee, wanted) in [(DIGITAL, 6., 6.), (OPTO, 6., 10.), (OPTO, 20., 20.)] {
        let (_, c) = create(Compressor, RATE, &[(0, -30.), (2, knee), (20, character)]);
        let value = |id| c.get(id);
        let bend = compressor_knee(&value);
        assert_eq!(bend, wanted);
        let taken = |level| level - compressor_curve(&value, level);
        near(taken(-30. - bend * 0.5), 0., 1e-9, "before the knee");
        assert!(taken(-30. - bend * 0.5 + 1.) > 0.01, "in the knee");
    }
}

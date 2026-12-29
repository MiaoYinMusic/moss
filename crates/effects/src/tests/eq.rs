//! The EQ against the analogue filters, against the one before it, and while its knobs move.

use super::old_eq;
use super::*;
use crate::eq::Eq;

const LOW_CUT: u16 = 100;
const LOW_SHELF: u16 = 200;
const BELL: u16 = 400;
const HIGH_CUT: u16 = 800;

fn decibels(x: f64) -> f64 {
    20. * x.max(1e-30).log10()
}

/// A device in a song that plays, in blocks of 64 frames.
struct Playing {
    processor: Box<dyn AudioProcessor>,
    controls: Controls,
    frame: usize,
}

impl Playing {
    fn new(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let (processor, controls) = create(Effect::Eq, rate, knobs);
        Self {
            processor,
            controls,
            frame: 0,
        }
    }
    fn set(&self, knobs: &[(u16, f64)]) {
        for &(id, value) in knobs {
            self.controls.set(id, value);
        }
    }
    /// What it makes of `input` in the next frames.
    fn play(&mut self, frames: usize, input: impl Fn(usize) -> [f64; 2]) -> Vec<[f64; 2]> {
        let mut played = Vec::new();
        while played.len() < frames {
            let n = (frames - played.len()).min(64);
            let sound: Vec<_> = (0..n).map(|i| input(self.frame + i)).collect();
            let [mut l, mut r] =
                [0, 1].map(|c| -> Vec<f32> { sound.iter().map(|x| x[c] as f32).collect() });
            let transport = Transport {
                position_samples: self.frame as i64,
                ..TRANSPORT
            };
            self.processor
                .process(&transport, &[], Instant::now(), &mut l, &mut r);
            played.extend(
                l.iter()
                    .zip(&r)
                    .map(|(l, r)| [f64::from(*l), f64::from(*r)]),
            );
            self.frame += n;
        }
        played
    }
}

/// The level of a tone at each frame, against its own: two devices hear it 90° apart. The knobs
/// change after a second, and the second after it is returned.
fn level_of_a_tone(hz: f64, before: &[(u16, f64)], after: &[(u16, f64)]) -> Vec<f64> {
    let play = |phase: f64| {
        let mut device = Playing::new(RATE, before);
        let tone = |i: usize| [0.1 * (TAU * hz * i as f64 / RATE + phase).sin(); 2];
        device.play(48000, tone);
        device.set(after);
        device.play(48000, tone)
    };
    let (sine, cosine) = (play(0.), play(PI / 2.));
    let pairs = sine.iter().zip(&cosine);
    pairs
        .map(|(a, b)| decibels(a[0].hypot(b[0]) / 0.1))
        .collect()
}
fn ends(levels: &[f64]) -> [f64; 2] {
    let least = levels.iter().copied().fold(f64::MAX, f64::min);
    let most = levels.iter().copied().fold(f64::MIN, f64::max);
    [least, most]
}

/// The loudest frame above `hz`, behind a steep cut of its own.
fn loudest_above(hz: f64, sound: &[[f64; 2]]) -> f64 {
    let steep = [(100, 1.), (101, hz), (102, 2.)];
    let mut cut = Playing::new(RATE, &steep);
    let once = cut.play(sound.len(), |i| sound[i]);
    let mut cut = Playing::new(RATE, &steep);
    let twice = cut.play(sound.len(), |i| once[i]);
    let peak = twice.iter().flatten().fold(0_f64, |a, x| a.max(x.abs()));
    decibels(peak)
}

fn settings(glide: usize) -> Settings {
    Settings {
        rate: RATE,
        bpm: 120.,
        glide,
    }
}

/// The 33 numbers of an EQ up to 0.2.13, in its order.
fn old_numbers(knobs: &[(u16, f64)]) -> Vec<f64> {
    let hertz = [30., 100., 250., 600., 1500., 3500., 8000., 18000.];
    let mut numbers = vec![0.; 33];
    for (i, hz) in hertz.into_iter().enumerate() {
        let is_cut = i == 0 || i == 7;
        let q = if (2..=5).contains(&i) {
            1.
        } else {
            FRAC_1_SQRT_2
        };
        let on = if is_cut { 0. } else { 1. };
        numbers[4 * i..4 * i + 4].copy_from_slice(&[on, hz, 0., q]);
    }
    for &(id, value) in knobs {
        let place = match id {
            0 => 32,
            _ => (id / 100 - 1) * 4 + id % 100,
        };
        numbers[usize::from(place)] = value;
    }
    numbers
}
fn new_numbers(knobs: &[(u16, f64)]) -> Vec<f64> {
    let value = |p: &Parameter| knobs.iter().rfind(|k| k.0 == p.id).map(|k| k.1);
    let parameters = Effect::Eq.parameters().iter();
    parameters.map(|p| value(p).unwrap_or(p.default)).collect()
}

/// How far the new EQ is from the old one, against the loudest sound. `moves` are knobs that
/// change every 64 frames, by their place in time.
fn distance_to_the_old(knobs: &[(u16, f64)], moves: &dyn Fn(f64) -> Vec<(u16, f64)>) -> f64 {
    let (mut old, mut new) = (old_eq::Eq::default(), Eq::new(RATE));
    let mut knobs = knobs.to_vec();
    let (mut most, mut difference) = (0_f64, 0_f64);
    let noise = noise(48000);
    for (i, x) in noise.iter().enumerate() {
        if i % 64 == 0 {
            let glide = if i == 0 { 0 } else { 960 };
            knobs.extend(moves(i as f64 / RATE));
            old.configure(&old_numbers(&knobs), settings(glide));
            new.configure(&new_numbers(&knobs), settings(glide));
        }
        let x = [f64::from(*x), f64::from(noise[noise.len() - 1 - i])];
        let (a, b) = (old.tick(x), new.tick(x));
        for lane in 0..2 {
            most = most.max(a[lane].abs());
            difference = difference.max((a[lane] - b[lane]).abs());
        }
    }
    decibels(difference / most)
}

/// The usual one of a mix, one with all bands, and one at its ends.
const STILL: [&[(u16, f64)]; 4] = [
    &[
        (100, 1.),
        (101, 80.),
        (102, 1.),
        (202, 3.),
        (302, -4.),
        (502, 2.),
        (702, 3.),
    ],
    &[
        (100, 1.),
        (102, 2.),
        (202, 3.),
        (302, -4.),
        (402, 6.),
        (502, 2.),
        (602, -5.),
        (702, 4.),
        (800, 1.),
        (802, 2.),
        (0, -3.),
    ],
    &[
        (201, 20.),
        (202, 24.),
        (301, 20000.),
        (302, -24.),
        (303, 100.),
    ],
    &[
        (100, 1.),
        (103, 12.),
        (401, 14000.),
        (402, 24.),
        (403, 0.1),
        (800, 1.),
        (801, 300.),
    ],
];

#[test]
fn old_settings_sound_as_before() {
    for knobs in STILL {
        let distance = distance_to_the_old(knobs, &|_| vec![]);
        assert!(distance < -200., "{knobs:?}: {distance} dB");
    }
    let bells = [(202, 6.), (302, -4.), (402, 12.), (403, 4.), (702, -9.)];
    let distance = distance_to_the_old(&bells, &|time| {
        let wave = (TAU * time).sin();
        vec![
            (401, 1000. * (2. * wave).exp2()),
            (202, 6. + 5. * wave),
            (303, 2. + wave),
            (701, 9000. + 3000. * wave),
            (0, 3. * wave),
        ]
    });
    assert!(distance < -200., "moving: {distance} dB");
}

/// Shelves with a high Q had no correction near the top and were up to 10 dB off.
#[test]
fn every_shape_follows_the_analogue_one() {
    use crate::eq::testing::{analogue, digital};
    let gains = [-30., -12., -3., 0.5, 6., 18., 30.];
    let grid = |from: f64, to: f64, n: usize| {
        (0..n).map(move |i| from * (to / from).powf(i as f64 / (n - 1) as f64))
    };
    for rate in [44100., 48000., 88200., 96000., 192000.] {
        for (name, kind, poles, gains, qs, corner, limit) in [
            (
                "bell",
                EqType::Bell,
                0,
                &gains[..],
                &[0.1, 0.71, 2., 10., 100.][..],
                20000.,
                0.15,
            ),
            (
                "notch",
                EqType::Notch,
                0,
                &[0.],
                &[0.1, 0.71, 2., 10., 100.],
                20000.,
                0.15,
            ),
            (
                "tilt",
                EqType::Tilt,
                0,
                &[-12., -2., 5., 12.],
                &[1.],
                20000.,
                0.15,
            ),
            ("6 dB", EqType::LowCut, 1, &[0.], &[1.], 20000., 0.15),
            ("6 dB", EqType::HighCut, 1, &[0.], &[1.], 20000., 0.15),
            (
                "12 dB",
                EqType::LowCut,
                2,
                &[0.],
                &[0.1, 0.71, 10., 100.],
                20000.,
                0.15,
            ),
            (
                "12 dB",
                EqType::HighCut,
                2,
                &[0.],
                &[0.1, 0.71, 10., 100.],
                20000.,
                0.15,
            ),
            ("steep", EqType::LowCut, 3, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::LowCut, 4, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::LowCut, 6, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::LowCut, 8, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::HighCut, 3, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::HighCut, 4, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::HighCut, 6, &[0.], &[0.71, 4.], 18000., 0.3),
            ("steep", EqType::HighCut, 8, &[0.], &[0.71, 4.], 18000., 0.3),
            (
                "low shelf",
                EqType::LowShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.7071, 1., 2., 100.],
                5000.,
                0.06,
            ),
            (
                "high shelf",
                EqType::HighShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.7071, 1., 2., 100.],
                5000.,
                0.06,
            ),
            (
                "low shelf",
                EqType::LowShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.7071],
                20000.,
                0.15,
            ),
            (
                "high shelf",
                EqType::HighShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.7071],
                20000.,
                0.15,
            ),
            (
                "low shelf",
                EqType::LowShelf,
                0,
                &gains,
                &[1., 2., 100.],
                20000.,
                1.8,
            ),
            (
                "high shelf",
                EqType::HighShelf,
                0,
                &gains,
                &[1., 2., 100.],
                20000.,
                1.8,
            ),
        ] {
            let mut worst = (0., String::new());
            for own in grid(20., corner, 25) {
                for (&gain, &q) in gains
                    .iter()
                    .flat_map(|gain| qs.iter().map(move |q| (gain, q)))
                {
                    for hz in grid(20., 20000., 60) {
                        let wanted = analogue(kind, poles, own, q, gain, hz);
                        let error = (digital(rate, kind, poles, own, q, gain, hz) - wanted).abs();
                        if wanted > -60. && error > worst.0 {
                            let text = format!("{own:.0} Hz, {gain} dB, Q {q}, at {hz:.0} Hz");
                            worst = (error, text);
                        }
                    }
                }
            }
            let (error, at) = worst;
            eprintln!("{rate} {name} {poles}: {error:.3} dB with {at}");
            assert!(
                error <= limit,
                "{rate} {name} {poles}: {error} dB with {at}"
            );
        }
    }
}

#[test]
fn an_eq_that_does_nothing_gives_back_each_bit_and_rests() {
    let sound = noise(48000);
    let input = |i: usize| [f64::from(sound[i % 48000]); 2];
    let mut device = Playing::new(RATE, &[]);
    assert!(
        device
            .play(9000, input)
            .iter()
            .enumerate()
            .all(|(i, y)| *y == input(i))
    );
    // Also after a gain that has gone back to 0, and a band that has gone off.
    device.set(&[(202, 9.), (402, -7.), (800, 1.), (802, 2.)]);
    device.play(9000, input);
    device.set(&[(202, 0.), (402, 0.), (800, 0.)]);
    device.play(3000, input);
    let from = device.frame;
    let played = device.play(9000, input);
    assert!(
        played
            .iter()
            .enumerate()
            .all(|(i, y)| *y == input(from + i))
    );
}

/// A filter that begins to play first has to hear the sound for a while. Before, a tone of
/// 1 kHz swelled by 9.5 dB when a low shelf at 100 Hz was switched on.
#[test]
fn a_band_that_begins_leaves_the_other_tones_alone() {
    for gain in [12., -12.] {
        let on = [(LOW_SHELF + 1, 100.), (LOW_SHELF + 2, gain)];
        let off = [(LOW_SHELF, 0.), on[0], on[1]];
        for (what, before, after) in [
            ("On", &off[..], &[(LOW_SHELF, 1.)][..]),
            ("Off", &on, &[(LOW_SHELF, 0.)]),
            ("Gain from 0", &on[..1], &on[1..]),
            ("Gain to 0", &on, &[(LOW_SHELF + 2, 0.)]),
        ] {
            let [least, most] = ends(&level_of_a_tone(1000., before, after));
            assert!(
                least > -0.5 && most < 0.5,
                "{what} {gain}: {least} to {most} dB"
            );
        }
    }
}

#[test]
fn a_change_of_shape_leaves_no_hole_and_no_thump() {
    // The hole had 26 dB.
    let steep = [(LOW_CUT + 1, 100.), (LOW_CUT + 2, 2.)];
    let on = [(LOW_CUT, 1.), steep[0], steep[1]];
    for (before, after) in [(&steep[..], &on[..1]), (&on[..], &[(LOW_CUT, 0.)])] {
        let [least, most] = ends(&level_of_a_tone(1000., before, after));
        assert!(least > -1. && most < 0.5, "{least} to {most} dB");
    }
    // Rumble under a cut that gets steeper: it came through with 26 dB more.
    let cut = [(LOW_CUT, 1.), (LOW_CUT + 1, 120.), (LOW_CUT + 2, 1.)];
    let levels = level_of_a_tone(50., &cut, &[(LOW_CUT + 2, 2.)]);
    let [_, most] = ends(&levels);
    assert!(most < levels[0] + 3., "{} dB, then {most} dB", levels[0]);
}

/// A tone of 200 Hz at -6 dBFS that begins softly. Then the knobs change every 512 frames.
/// The loudest frame above 4 kHz tells the click.
fn click(before: &[(u16, f64)], changes: &[Vec<(u16, f64)>]) -> f64 {
    let tone = |i: usize| {
        let volume = 0.5 * (i as f64 / 24000.).min(1.);
        [volume * (TAU * 200. * i as f64 / RATE).sin(); 2]
    };
    let mut device = Playing::new(RATE, before);
    let mut sound = device.play(48011, tone);
    for knobs in changes {
        device.set(knobs);
        sound.extend(device.play(512, tone));
    }
    sound.extend(device.play(12000, tone));
    loudest_above(4000., &sound)
}

/// The band goes from the front of the row to its middle, or the other way.
#[test]
fn a_cut_begins_and_ends_without_a_click_beside_loud_bands() {
    let bells = [(202, 12.), (402, -12.), (102, 2.), (802, 2.)];
    for (id, hz) in [(LOW_CUT, 60.), (HIGH_CUT, 9000.)] {
        for on in [0., 1.] {
            let mut knobs = bells.to_vec();
            knobs.extend([(id, on), (id + 1, hz)]);
            let click = click(&knobs, &[vec![(id, 1. - on)]]);
            assert!(click < -50., "{id} from {on}: {click} dB");
        }
    }
}

#[test]
fn knobs_move_without_clicks() {
    let bell = [(BELL + 1, 200.), (BELL + 3, 1.)];
    let jump = click(&bell, &[vec![(BELL + 2, 12.)]]);
    assert!(jump < -70., "a jump of 12 dB: {jump} dB");
    let drag = (0..38).map(|i| vec![(BELL + 2, 12. * f64::from(i) / 37.)]);
    let drag = click(&bell, &drag.collect::<Vec<_>>());
    assert!(drag < -90., "dragged: {drag} dB");
}

/// The newest one counts, but each fade ends before the next begins.
#[test]
fn the_last_of_many_changes_is_heard() {
    let sound = noise(96000);
    let input = |i: usize| [f64::from(sound[i % 96000]) * 0.3; 2];
    let mut device = Playing::new(RATE, &[(LOW_CUT, 1.), (LOW_CUT + 1, 300.)]);
    for i in 0..750 {
        device.set(&[
            (LOW_CUT, f64::from(i % 3).min(1.)),
            (LOW_CUT + 2, f64::from(i % 5 % 3)),
        ]);
        for y in device.play(64, input) {
            assert!(y[0].abs() < 1.5);
        }
    }
    let last = [(LOW_CUT, 1.), (LOW_CUT + 1, 300.), (LOW_CUT + 2, 2.)];
    device.set(&last);
    let from = device.frame;
    let played = device.play(24000, input);
    let mut other = Playing::new(RATE, &last);
    let wanted = other.play(from + 24000, input);
    // 45 ms, and the time in which the new filter forgets how it began.
    for (y, wanted) in played.iter().zip(&wanted[from..]).skip(2160 + 4800) {
        assert!((y[0] - wanted[0]).abs() < 1e-5);
    }
}

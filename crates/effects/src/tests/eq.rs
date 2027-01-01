//! The EQ against the analogue filters, against the one before it, and while its knobs move.

mod presets;

use super::music::clips::loudness;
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

/// A device in a song that plays.
struct Playing {
    processor: Box<dyn AudioProcessor>,
    controls: Controls,
    frame: usize,
    /// What another track plays into its side chain.
    key: Option<Box<dyn Fn(usize) -> f64>>,
}

impl Playing {
    fn new(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let (processor, controls) = create(Effect::Eq, rate, knobs);
        Self {
            processor,
            controls,
            frame: 0,
            key: None,
        }
    }
    fn set(&self, knobs: &[(u16, f64)]) {
        for &(id, value) in knobs {
            self.controls.set(id, value);
        }
    }
    /// What it makes of `input` in the next frames.
    fn play(&mut self, frames: usize, input: impl Fn(usize) -> [f64; 2]) -> Vec<[f64; 2]> {
        self.play_in_blocks(frames, 64, input, None)
    }

    /// The event, if any, is at a frame of the song.
    fn play_in_blocks(
        &mut self,
        frames: usize,
        block: usize,
        input: impl Fn(usize) -> [f64; 2],
        note: Option<NoteEvent>,
    ) -> Vec<[f64; 2]> {
        let mut played = Vec::new();
        while played.len() < frames {
            let n = (frames - played.len()).min(block);
            let sound: Vec<_> = (0..n).map(|i| input(self.frame + i)).collect();
            let [mut l, mut r] =
                [0, 1].map(|c| -> Vec<f32> { sound.iter().map(|x| x[c] as f32).collect() });
            if let Some(key) = &self.key {
                let key: Vec<_> = (0..n).map(|i| key(self.frame + i) as f32).collect();
                self.processor.side_chain(&key, &key);
            }
            let event = note
                .filter(|note| (self.frame..self.frame + n).contains(&(note.offset as usize)))
                .map(|mut note| {
                    note.offset -= self.frame as u32;
                    note
                });
            self.processor.process(
                &at(self.frame),
                event.as_slice(),
                Instant::now(),
                &mut l,
                &mut r,
            );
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
    let (mut old, mut new) = (old_eq::Eq::default(), Eq::new(RATE, Arc::default()));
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

#[test]
fn a_high_cut_changes_the_sound_of_a_moving_bell_across_versions() {
    let distance = |cut| {
        let knobs = [
            (BELL + 1, 1000.),
            (BELL + 2, 12.),
            (BELL + 3, 4.),
            (cut, 1.),
            (cut + 1, 1000.),
            (cut + 2, 2.),
        ];
        distance_to_the_old(&knobs, &|time| {
            if time >= 0.1 {
                vec![(BELL + 1, 250.)]
            } else {
                vec![]
            }
        })
    };
    let high = distance(HIGH_CUT);
    let low = distance(LOW_CUT);
    assert!(high > -100., "{high} dB");
    assert!(low < -200., "{low} dB");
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
                &[0.1, 0.5, 0.707, 1., 2., 100.],
                5000.,
                0.06,
            ),
            (
                "high shelf",
                EqType::HighShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.707, 1., 2., 100.],
                5000.,
                0.06,
            ),
            (
                "low shelf",
                EqType::LowShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.707],
                20000.,
                0.15,
            ),
            (
                "high shelf",
                EqType::HighShelf,
                0,
                &gains,
                &[0.1, 0.5, 0.707],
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
    // Rumble under a cut that gets steeper: it came through with 26 dB more. A new filter runs
    // for a while before anybody hears it, but such a low one needs longer.
    for (hz, from, to) in [(50., 1., 2.), (40., 1., 2.), (40., 2., 1.)] {
        let cut = [(LOW_CUT, 1.), (LOW_CUT + 1, 120.), (LOW_CUT + 2, from)];
        let levels = level_of_a_tone(hz, &cut, &[(LOW_CUT + 2, to)]);
        let (louder, [_, most]) = (levels[0].max(levels[47999]), ends(&levels));
        assert!(
            most < louder + 9.,
            "{hz} Hz, {from} to {to}: {louder} dB, then {most} dB"
        );
    }
}

/// A cut of the whole sound stands in front of the bands, one of a single channel among them.
#[test]
fn a_cut_that_changes_its_channels_does_not_open() {
    for (from, to) in [(0., 1.), (0., 3.), (1., 0.), (3., 0.)] {
        let cut = [
            (LOW_CUT, 1.),
            (LOW_CUT + 1, 120.),
            (LOW_CUT + 2, 2.),
            (LOW_CUT + 7, from),
        ];
        let [_, most] = ends(&level_of_a_tone(40., &cut, &[(LOW_CUT + 7, to)]));
        assert!(most < -25., "{from} to {to}: {most} dB");
    }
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

/// With the beginning of its new filters, it clicked at -50 dBFS, louder than up to 0.2.13.
#[test]
fn a_high_cut_that_changes_does_not_click() {
    for q in [FRAC_1_SQRT_2, 5.] {
        for (from, to) in [(0., 1.), (1., 0.), (1., 2.), (2., 1.)] {
            let cut = [
                (HIGH_CUT, 1.),
                (HIGH_CUT + 1, 5000.),
                (HIGH_CUT + 2, from),
                (HIGH_CUT + 3, q),
            ];
            let click = click(&cut, &[vec![(HIGH_CUT + 2, to)]]);
            assert!(click < -78., "Q {q}, {from} to {to}: {click} dB");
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
    // 65 ms, and the time in which the new filter forgets how it began.
    for (y, wanted) in played.iter().zip(&wanted[from..]).skip(3120 + 4800) {
        assert!((y[0] - wanted[0]).abs() < 1e-5);
    }
}

// ---- bands that follow the sound --------------------------------------------------------------

/// A bell at 1 kHz that goes down as far as the sound is loud.
const DYNAMIC: [(u16, f64); 6] = [
    (BELL + 1, 1000.),
    (BELL + 3, 1.),
    (BELL + 8, -12.),
    (BELL + 9, -24.),
    (BELL + 10, 10.),
    (BELL + 11, 120.),
];

fn tone(hz: f64, rate: f64, level: f64) -> impl Fn(usize) -> [f64; 2] {
    move |i| [db(level) * (TAU * hz * i as f64 / rate).sin(); 2]
}
fn peak(sound: &[[f64; 2]]) -> f64 {
    decibels(sound.iter().flatten().fold(0_f64, |a, x| a.max(x.abs())))
}

/// 12 dB over the Threshold at 3:1 are 8 dB less, at once and without ripple.
#[test]
fn a_band_moves_by_the_level_of_its_tone() {
    for rate in [44100., 48000., 96000., 192000.] {
        let mut device = Playing::new(rate, &DYNAMIC);
        let sound = device.play(rate as usize, tone(1000., rate, -12.));
        let level = peak(&sound[rate as usize / 2..]) + 12.;
        assert!((level + 8.).abs() < 0.2, "{rate}: {level} dB");
        let (heard, moved) = device.controls.bands()[3];
        assert!((heard + 12.).abs() < 0.1, "{rate}: {heard} dB");
        assert!((moved + 8.).abs() < 0.2, "{rate}: {moved} dB");
        // It comes back when the tone has gone.
        device.play(rate as usize, |_| [0.; 2]);
        assert_eq!(device.controls.bands()[3].1, 0.);
    }
    // Beside the band, and under the Threshold.
    for (hz, level) in [(60., -12.), (12000., -12.), (1000., -32.)] {
        let mut device = Playing::new(RATE, &DYNAMIC);
        let sound = device.play(48000, tone(hz, RATE, level));
        let change = peak(&sound[24000..]) - level;
        assert!(change.abs() < 0.3, "{hz} Hz: {change} dB");
    }
}

#[test]
fn a_band_moves_in_the_time_of_attack_and_release() {
    let play = |phase: f64| {
        let mut device = Playing::new(RATE, &DYNAMIC);
        device.play(96000, |i| {
            let level = if (48000..72000).contains(&i) {
                -12.
            } else {
                -40.
            };
            [db(level) * (TAU * 1000. * i as f64 / RATE + phase).sin(); 2]
        })
    };
    let (sine, cosine) = (play(0.), play(PI / 2.));
    let level = |i: usize| decibels(sine[i][0].hypot(cosine[i][0]));
    let attack = (48050..72000).find(|i| level(*i) + 12. < -8. * 0.632);
    let attack = (attack.unwrap() - 48000) as f64 / 48.;
    assert!((attack - 10.).abs() < 1.5, "{attack} ms");
    let release = (72050..96000).find(|i| level(*i) + 40. > -8. * 0.368);
    let release = (release.unwrap() - 72000) as f64 / 48.;
    assert!((release - 120.).abs() < 18., "{release} ms");
}

#[test]
fn a_moved_tone_gets_no_harmonics() {
    for (hz, limit) in [(100., -85.), (1000., -85.)] {
        let mut knobs = DYNAMIC;
        knobs[0].1 = hz;
        let mut device = Playing::new(RATE, &knobs);
        let sound = device.play(96000, tone(hz, RATE, -12.));
        let end: Vec<f32> = sound[48000..].iter().map(|y| y[0] as f32).collect();
        let own = response(&end, hz, RATE);
        for k in 2..=5 {
            let harmonic = response(&end, hz * f64::from(k), RATE) - own;
            assert!(harmonic < limit, "{hz} Hz, {k}: {harmonic} dB");
        }
    }
}

/// Without a key, both lanes of a mono sound move as much as its middle.
#[test]
fn a_mono_sound_moves_mid_as_stereo() {
    let sound = noise(48000);
    let play = |channels: f64| {
        let mut knobs = DYNAMIC.to_vec();
        knobs.push((BELL + 7, channels));
        let mut device = Playing::new(RATE, &knobs);
        device.play(48000, |i| [f64::from(sound[i]); 2])
    };
    let (stereo, mid) = (play(0.), play(3.));
    for (a, b) in stereo.iter().zip(&mid) {
        assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);
    }
}

#[test]
fn a_band_leaves_the_other_channels_alone() {
    let sound = noise(48000);
    let left = |i: usize| f64::from(sound[i]);
    let right = |i: usize| f64::from(sound[47999 - i]);
    let play = |channels: f64, input: &dyn Fn(usize) -> [f64; 2]| {
        let band = [(BELL + 1, 900.), (BELL + 2, 9.), (BELL + 7, channels)];
        // The same as a cut, and moving.
        let cut = [(BELL + 5, 3.), (BELL + 6, 2.)];
        let mut device = Playing::new(RATE, &band);
        let mut played = device.play(12000, input);
        device.set(&[(BELL + 8, -20.), (BELL + 9, -40.)]);
        played.extend(device.play(12000, input));
        device.set(&cut);
        played.extend(device.play(24000, input));
        played
    };
    let stereo = |i: usize| [left(i), right(i)];
    let other = |i: usize| left(i) - right(i);
    for (i, y) in play(1., &stereo).iter().enumerate() {
        assert_eq!(y[1], right(i));
    }
    for (i, y) in play(2., &stereo).iter().enumerate() {
        assert_eq!(y[0], left(i));
    }
    for (i, y) in play(3., &stereo).iter().enumerate() {
        assert!((y[0] - y[1] - other(i)).abs() < 1e-6);
    }
    for (i, y) in play(4., &stereo).iter().enumerate() {
        assert!((y[0] + y[1] - left(i) - right(i)).abs() < 1e-6);
    }
    let mono = |i: usize| [left(i); 2];
    for (i, y) in play(4., &mono).iter().enumerate() {
        assert_eq!(*y, mono(i));
    }
}

/// The steps lie on the song.
#[test]
fn a_render_from_the_middle_plays_as_the_live_sound() {
    let sound = noise(48000);
    let input = |i: usize| [f64::from(sound[i % 48000]) * 0.5; 2];
    let mut live = Playing::new(RATE, &DYNAMIC);
    let live = live.play(384_000, input);
    let mut late = Playing::new(RATE, &DYNAMIC);
    late.frame = 96_007;
    let late = late.play(384_000 - 96_007, input);
    for (a, b) in live[192_007..].iter().zip(&late[96_000..]) {
        assert!((a[0] - b[0]).abs() < 1e-5);
    }
    // Also after a silence in which the device has slept.
    let pause = |i: usize| if i < 200_003 { [0.; 2] } else { input(i) };
    let mut slept = Playing::new(RATE, &DYNAMIC);
    let slept = slept.play(384_000, pause);
    for (a, b) in live[300_000..].iter().zip(&slept[300_000..]) {
        assert!((a[0] - b[0]).abs() < 1e-5);
    }
}

/// Late by some frames, as a plug-in that looks ahead.
struct Late(std::collections::VecDeque<[f32; 2]>, u32);
impl Late {
    fn new(frames: u32) -> Self {
        let mut line = std::collections::VecDeque::with_capacity(frames as usize + 1);
        line.extend(std::iter::repeat_n([0.; 2], frames as usize));
        Self(line, frames)
    }
}
impl AudioProcessor for Late {
    fn latency(&self) -> u32 {
        self.1
    }
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        for (l, r) in l.iter_mut().zip(r) {
            self.0.push_back([*l, *r]);
            [*l, *r] = self.0.pop_front().unwrap();
        }
    }
}

/// Somebody without that plug-in hears a file in its place, and the file is not late. The steps
/// of the two renders were some frames beside each other, and the sounds 41 dB apart.
#[test]
fn an_eq_behind_a_plug_in_with_latency_plays_as_behind_its_file() {
    use moss_audio_engine::{Plan, PlanClip, PlanTrack, render_offline};
    let noise = noise(48000);
    let sound: Arc<[f32]> = (0..96_000 * 2).map(|i| noise[i % 47_999] * 0.5).collect();
    let end = 4 * 15_360;
    let render = |late: Option<u32>| {
        let clip = PlanClip {
            reversed: false,
            start: 0,
            end,
            samples: sound.clone(),
            first_frame: 0,
            gain: 1.,
            fade_in: Default::default(),
            fade_out: Default::default(),
        };
        let track = PlanTrack {
            key: 1,
            clips: [clip].into(),
            ..Default::default()
        };
        let plan = Plan {
            tracks: vec![track],
            ..Default::default()
        };
        let mut processors = vec![(1, 2, create(Effect::Eq, RATE, &DYNAMIC).0)];
        if let Some(frames) = late {
            processors.push((1, 1, Box::new(Late::new(frames))));
        }
        render_offline(&plan, processors, 0..end, RATE, |_| true).samples
    };
    let file = render(None);
    assert!(file.iter().any(|x| x.abs() > 0.1));
    for frames in [5, 16, 44] {
        assert!(render(Some(frames)) == file, "{frames} frames late");
    }
}

/// On Linux and Windows, states that never quite end would cost ten times as much.
#[test]
fn an_eq_that_moves_sleeps_after_the_sound() {
    let mut device = Eq::new(RATE, Arc::default());
    let mut knobs = DYNAMIC.to_vec();
    knobs.extend([(LOW_CUT, 1.), (LOW_SHELF + 8, 9.)]);
    device.configure(&new_numbers(&knobs), settings(0));
    for x in noise(48000) {
        device.tick([f64::from(x); 2]);
    }
    assert!(!device.at_rest());
    let end = (0..48000 * 20).find(|_| {
        device.tick([0.; 2]);
        device.at_rest()
    });
    assert!(end.is_some_and(|frames| frames < 48000 * 3), "{end:?}");
}

/// What the last band has heard stayed in the device, and it never slept again.
#[test]
fn an_eq_rests_after_a_band_has_stopped_to_listen() {
    for way in ["Range goes to 0", "the band goes off", "Set from Sound"] {
        let shown = Arc::<crate::eq::Shown>::default();
        let mut device = Eq::new(RATE, shown.clone());
        let mut knobs = DYNAMIC.to_vec();
        if way == "Set from Sound" {
            knobs[2].1 = 0.;
        }
        device.configure(&new_numbers(&knobs), settings(0));
        let sound = noise(48000);
        let play = |device: &mut Eq, seconds: usize, volume: f64| {
            for i in 0..seconds * 750 {
                device.show(64);
                for k in 0..64 {
                    device.tick([f64::from(sound[(i * 64 + k) % 48000]) * volume; 2]);
                }
            }
        };
        play(&mut device, 1, 0.5);
        match way {
            "Range goes to 0" => knobs[2].1 = 0.,
            "the band goes off" => knobs.push((BELL, 0.)),
            _ => {
                shown.loudest(3);
            }
        }
        device.configure(&new_numbers(&knobs), settings(960));
        play(&mut device, 4, 0.5);
        play(&mut device, 10, 0.);
        assert!(device.at_rest(), "{way}");
    }
}

/// A frozen file begins with a new device, and the live one has slept before.
#[test]
fn an_eq_that_wakes_plays_as_a_new_one() {
    let noise = noise(48000);
    let sound = |i: usize| match i {
        24000..150_005 => [0.; 2],
        _ => [f64::from(noise[i % 48000]), f64::from(noise[i * 7 % 48000])],
    };
    let mut live = Playing::new(RATE, &DYNAMIC);
    live.play(140_000, sound);
    let mut new = Playing::new(RATE, &DYNAMIC);
    new.frame = 140_000;
    let (live, new) = (live.play(48000, sound), new.play(48000, sound));
    assert!(peak(&live) > -12.);
    assert_eq!(live, new);
}

#[test]
fn an_eq_wakes_on_the_same_step_in_every_block_size() {
    let mut knobs = DYNAMIC;
    knobs[4].1 = 1.;
    let sine = tone(1000., RATE, -12.);
    let kind = Effect::Eq.parameter(BELL + 5).unwrap();
    let shelf = kind.to_unit(f64::from(EqType::LowShelf as u8)) as f32;
    for wake in 6400..=6403 {
        for with_event in [false, true] {
            let note = with_event.then(|| event(wake as u32, (BELL + 5).into(), shelf));
            let onset = wake + usize::from(with_event);
            let input = |i| if i < onset { [0.; 2] } else { sine(i) };
            let play = |block| Playing::new(RATE, &knobs).play_in_blocks(8192, block, input, note);
            let reference = play(64);
            for block in [7, 512] {
                for (i, (actual, expected)) in play(block).into_iter().zip(&reference).enumerate() {
                    assert_eq!(
                        actual.map(f64::to_bits),
                        expected.map(f64::to_bits),
                        "frame {i}, wake at {wake}, block of {block}, event {with_event}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_moved_band_changes_and_ends_without_a_click() {
    let mut knobs = DYNAMIC;
    (knobs[0].1, knobs[2].1, knobs[3].1) = (200., -24., -36.);
    for change in [(BELL + 8, 0.), (BELL, 0.), (BELL + 2, 6.), (BELL + 1, 300.)] {
        let click = click(&knobs, &[vec![change]]);
        assert!(click < -78., "{change:?}: {click} dB");
    }
}

/// Its new filters begin where the sound has put the old ones. They began at 0 dB, and the tone
/// was up to 6 dB louder until the band had followed it again.
#[test]
fn a_band_stays_down_while_its_channels_change() {
    let mut knobs = DYNAMIC;
    knobs[4].1 = 100.;
    let mut device = Playing::new(RATE, &knobs);
    let sound = tone(1000., RATE, -12.);
    device.play(96000, &sound);
    // The same on both sides, so all of it is in the middle.
    for channels in [3., 0.] {
        device.set(&[(BELL + 7, channels)]);
        let level = peak(&device.play(24000, &sound));
        assert!((level + 20.).abs() < 0.5, "to {channels}: {level} dB");
    }
    // One that goes off and on again begins anew.
    device.set(&[(BELL, 0.)]);
    device.play(9600, &sound);
    device.set(&[(BELL, 1.)]);
    let level = peak(&device.play(4800, &sound));
    assert!((level + 12.).abs() < 0.5, "{level} dB");
}

/// A kick of 60 Hz makes room in a bass that is not loud enough to move its band itself.
#[test]
fn a_side_chain_moves_a_band_instead_of_the_sound() {
    let knobs = [(BELL + 1, 60.), (BELL + 8, -8.), (BELL + 9, -30.)];
    let bass = tone(60., RATE, -20.);
    let mut device = Playing::new(RATE, &knobs);
    device.key = Some(Box::new(|_| 0.));
    assert_eq!(peak(&device.play(48000, &bass)[24000..]).round(), -20.);
    device.key = Some(Box::new(|i| db(-6.) * (TAU * 60. * i as f64 / RATE).sin()));
    assert_eq!(peak(&device.play(48000, &bass)[24000..]).round(), -28.);
    // The key itself is never heard, and without one the band hears its own sound again.
    let silent = device.play(48000, |_| [0.; 2]);
    assert!(silent[24000..].iter().all(|y| y[0].abs() < 1e-9));
    device.key = None;
    let level = peak(&device.play(48000, &bass)[24000..]);
    assert!((-27.5..-26.).contains(&level), "{level} dB");
}

#[test]
fn a_band_at_a_low_sample_rate_returns_after_a_key_impulse() {
    let mut knobs = DYNAMIC;
    (knobs[3].1, knobs[4].1, knobs[5].1) = (-42., 1., 40.);
    for rate in [8000., 11025.] {
        let mut device = Playing::new(rate, &knobs);
        device.key = Some(Box::new(|i| if i == 0 { 1. } else { 0. }));
        device.play(128, |_| [0.; 2]);
        let moved = device.controls.bands()[3].1;
        assert!(moved < -0.1, "{rate} Hz: {moved} dB");
        device.play(rate as usize - 128, |_| [0.; 2]);
        assert_eq!(device.controls.bands()[3].1, 0., "{rate} Hz");
    }
}

// ---- all bands together -----------------------------------------------------------------------

/// Pink noise, 85 % of its power in the middle.
fn pink(frames: usize) -> Vec<[f64; 2]> {
    let white = noise(2 * frames);
    let make = |white: &[f32]| -> Vec<f64> {
        // Six poles, each a third as high and three times as fast as the one before it.
        let mut states = [0_f64; 7];
        let mut hz = 0.0002 * RATE;
        let poles: [f64; 7] = std::array::from_fn(|_| {
            let pole = (-TAU * hz / RATE).exp();
            hz *= 3.2;
            pole
        });
        let sample = |x: &f32| {
            let mut sum = 0.;
            for (i, (state, pole)) in states.iter_mut().zip(poles).enumerate() {
                *state = pole * *state + (1. - pole) * f64::from(*x);
                sum += *state * 3.2_f64.powf(-0.5 * i as f64);
            }
            sum
        };
        let pink: Vec<f64> = white.iter().map(sample).collect();
        let power = pink.iter().map(|x| x * x).sum::<f64>() / pink.len() as f64;
        pink.iter().map(|x| x * 0.1 / power.sqrt()).collect()
    };
    let (mid, side) = (make(&white[..frames]), make(&white[frames..]));
    let (m, s) = (0.85_f64.sqrt(), 0.15_f64.sqrt());
    let frames = mid.iter().zip(&side);
    frames
        .map(|(a, b)| [m * a + s * b, m * a - s * b])
        .collect()
}

#[test]
fn auto_gain_keeps_the_loudness() {
    let sound = pink(480_000);
    let input = |i: usize| sound[i];
    let before = loudness(&sound[48000..]);
    for knobs in [
        &[(100, 1.), (101, 90.), (302, -3.), (402, 2.), (702, 4.)][..],
        &[(202, 12.), (702, -9.)],
        &[(402, 24.), (403, 8.)],
        &[(407, 4.), (402, 12.), (301, 400.), (302, -9.), (307, 3.)],
        &[(407, 1.), (402, 9.)],
        &[(405, 6.), (402, 6.), (401, 900.)],
        &[(405, 5.), (403, 30.), (401, 1000.)],
        &[(202, 18.), (2, 50.)],
    ] {
        let mut knobs = knobs.to_vec();
        let mut plain = Playing::new(RATE, &knobs);
        let changed = loudness(&plain.play(480_000, input)[48000..]) - before;
        knobs.push((1, 1.));
        let mut device = Playing::new(RATE, &knobs);
        let change = loudness(&device.play(480_000, input)[48000..]) - before;
        assert!(
            change.abs() < 0.3,
            "{knobs:?}: {changed} dB, then {change} dB"
        );
        // The window shows the same number.
        let curve = EqCurve::new(|id| device.controls.get(id), RATE);
        assert!((curve.auto_gain() - (change - changed)).abs() < 0.01);
    }
    // A telephone stays quieter than the whole song.
    let telephone = [
        (1, 1.),
        (100, 1.),
        (101, 900.),
        (102, 2.),
        (800, 1.),
        (801, 1100.),
        (802, 2.),
    ];
    let curve = EqCurve::new(
        |id| {
            let knob = telephone.iter().find(|knob| knob.0 == id);
            knob.map_or(Effect::Eq.parameter(id).unwrap().default, |knob| knob.1)
        },
        RATE,
    );
    assert_eq!(curve.auto_gain(), 12.);
}

#[test]
fn auto_gain_follows_a_change_without_a_step() {
    let mut device = Playing::new(RATE, &[(1, 1.), (BELL + 1, 200.)]);
    let sine = tone(200., RATE, -20.);
    device.play(48000, &sine);
    device.set(&[(BELL + 2, 12.)]);
    let level = peak(&device.play(48000, &sine)[24000..]) + 20.;
    let (_, mut plain) = create(Effect::Eq, RATE, &[(BELL + 1, 200.), (BELL + 2, 12.)]);
    let curve = EqCurve::new(|id| plain.get(id), RATE);
    let wanted = 12. + curve.auto_gain();
    assert!((level - wanted).abs() < 0.05, "{level} dB, not {wanted}");
    plain = device.controls.clone();
    plain.set(1, 0.);
    let level = peak(&device.play(48000, &sine)[24000..]) + 20.;
    assert!((level - 12.).abs() < 0.05);
}

#[test]
fn auto_gain_waits_until_a_new_shelf_can_be_heard() {
    let mut device = Playing::new(RATE, &[(1, 1.), (700, 0.)]);
    let sine = tone(1000., RATE, -20.);
    device.play(4800, &sine);
    device.set(&[(700, 1.), (701, 100.), (702, 24.)]);
    let sound = device.play(5280, &sine);
    for (i, frame) in sound[..400].iter().enumerate() {
        let dry = sine(4800 + i);
        for (played, dry) in frame.iter().zip(dry) {
            assert!((played - dry).abs() < 1e-6, "frame {i}: {played}");
        }
    }
    let curve = EqCurve::new(|id| device.controls.get(id), RATE);
    let wanted = curve.band(6, 1000.) + curve.auto_gain();
    let settled: Vec<_> = sound[4800..].iter().map(|frame| frame[0] as f32).collect();
    let heard = response(&settled, 1000., RATE) - decibels(settled.len() as f64 / 2.) + 20.;
    assert!(
        (heard - wanted).abs() < 0.01,
        "{heard} dB, wanted {wanted} dB"
    );
}

#[test]
fn amount_multiplies_what_the_bands_do() {
    let curve = |amount: f64, knobs: &[(u16, f64)]| {
        let mut knobs = knobs.to_vec();
        knobs.push((2, amount));
        let (_, controls) = create(Effect::Eq, RATE, &knobs);
        EqCurve::new(|id| controls.get(id), RATE)
    };
    let bands = [
        (BELL + 1, 1000.),
        (BELL + 2, 9.),
        (LOW_CUT, 1.),
        (LOW_CUT + 1, 100.),
    ];
    for (amount, gain) in [(0., 0.), (50., 4.5), (100., 9.), (200., 18.)] {
        let curve = curve(amount, &bands);
        assert!((curve.band(3, 1000.) - gain).abs() < 0.003, "{amount} %");
        assert!((curve.band(0, 100.) + 3.01).abs() < 0.01, "a cut stays");
    }
    // Not without an end.
    let loud = curve(200., &[(BELL + 1, 1000.), (BELL + 2, 24.)]);
    assert!((loud.band(3, 1000.) - 30.).abs() < 0.003);
    let mut knobs = DYNAMIC.to_vec();
    knobs.push((2, 0.));
    let mut device = Playing::new(RATE, &knobs);
    let level = peak(&device.play(48000, tone(1000., RATE, -12.)));
    assert!(
        (level + 12.).abs() < 1e-3,
        "nothing moves either: {level} dB"
    );
}

/// As an impulse goes through, for all types, slopes and channels.
#[test]
fn the_curve_in_the_window_is_the_one_that_is_heard() {
    for kind in 0..7 {
        for (slope, channels) in [
            (0.2, 0.),
            (0., 1.),
            (0.4, 2.),
            (1., 3.),
            (1.4, 4.),
            (2., 0.),
        ] {
            let knobs = [
                (BELL + 5, f64::from(kind)),
                (BELL + 6, slope),
                (BELL + 7, channels),
                (BELL + 1, 2500.),
                (BELL + 2, -7.),
                (302, 5.),
                (0, 1.),
            ];
            let mut device = Playing::new(RATE, &knobs);
            let controls = device.controls.clone();
            let curve = EqCurve::new(|id| controls.get(id), RATE);
            let channels = EqChannels::of(channels);
            let sides = match channels {
                EqChannels::Right => [0., 1.],
                EqChannels::Side => [1., -1.],
                EqChannels::Left => [1., 0.],
                _ => [1.; 2],
            };
            let hit = |i: usize| if i == 0 { sides } else { [0.; 2] };
            let lane = usize::from(channels == EqChannels::Right);
            let played = device.play(8192, hit);
            let heard: Vec<f32> = played.iter().map(|y| y[lane] as f32).collect();
            for hz in [90., 700., 2500., 6000., 15000., 21000.] {
                let (shown, heard) = (curve.sum(channels, hz), response(&heard, hz, RATE));
                let is_near = (shown - heard).abs() < 0.01 || shown.max(heard) < -80.;
                assert!(is_near, "{knobs:?} at {hz} Hz: {shown} dB, heard {heard}");
            }
        }
    }
}

// ---- what a window asks for -------------------------------------------------------------------

#[test]
fn a_band_alone_is_heard_as_long_as_somebody_asks() {
    let two = |i: usize| {
        let [bass, voice] = [100., 4000.].map(|hz| tone(hz, RATE, -20.)(i)[0]);
        [bass + voice; 2]
    };
    let level = |sound: &[[f64; 2]], hz: f64| {
        let mono: Vec<f32> = sound.iter().map(|y| y[0] as f32).collect();
        response(&mono, hz, RATE) - decibels(mono.len() as f64 / 2.)
    };
    let mut device = Playing::new(RATE, &[(BELL + 1, 4000.), (BELL + 3, 4.), (BELL + 2, -9.)]);
    device.play(48000, two);
    device.controls.listen(Some(3));
    let alone = device.play(24000, two);
    let alone = &alone[12000..];
    // As it comes in, not as it goes out.
    assert!(
        (level(alone, 4000.) + 20.).abs() < 0.1,
        "{}",
        level(alone, 4000.)
    );
    assert!(level(alone, 100.) < -70., "{}", level(alone, 100.));
    // Nobody asks any more, because the window has gone.
    let back = device.play(48000, two);
    assert!((level(&back[36000..], 100.) + 20.).abs() < 0.1);
    assert!((level(&back[36000..], 4000.) + 29.).abs() < 0.1);
    // And somebody who ends it does not have to wait.
    device.controls.listen(Some(3));
    device.play(9600, two);
    device.controls.listen(None);
    let back = device.play(14400, two);
    assert!((level(&back[2400..], 100.) + 20.).abs() < 0.1);
}

#[test]
fn listening_to_a_band_begins_and_ends_without_a_click() {
    let low = |i: usize| tone(200., RATE, -6.)(i).map(|x| x * (i as f64 / 24000.).min(1.));
    let bands = [(LOW_SHELF + 1, 150.), (BELL + 1, 300.), (507, 3.)];
    let mut device = Playing::new(RATE, &bands);
    let mut sound = device.play(48011, low);
    for band in [Some(3), Some(1), Some(4), None] {
        device.controls.listen(band);
        sound.extend(device.play(12000, low));
    }
    let click = loudest_above(4000., &sound);
    assert!(click < -50., "{click} dB");
}

/// Every number of the EQ jumps to anywhere in its range, again and again. Then all go back, and
/// nothing of that is left.
#[test]
fn random_knobs_over_noise_stay_finite() {
    let parameters = Effect::Eq.parameters();
    let mut seed = 7_u32;
    let mut random = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    for rate in [44100., 192000.] {
        let (mut device, controls) = create(Effect::Eq, rate, &[]);
        let noise = noise(1 << 18);
        let mut play = |events: &[NoteEvent], block: &[f32]| {
            let (mut l, mut r) = (block.to_vec(), block.to_vec());
            device.process(&TRANSPORT, events, Instant::now(), &mut l, &mut r);
            [l, r]
        };
        let mut peak = 0_f32;
        for block in noise.chunks(512) {
            let mut events = vec![];
            let mut offset = 0;
            while offset < 512 {
                let id = parameters[random() as usize % parameters.len()].id;
                let value = match random() % 4 {
                    0 => 0.,
                    1 => 1.,
                    _ => random() as f32 / (1 << 24) as f32,
                };
                events.push(event(offset, id.into(), value));
                offset += random() % 24;
            }
            for x in play(&events, block).into_iter().flatten() {
                assert!(x.is_finite());
                peak = peak.max(x.abs());
            }
        }
        // Three bands on top of each other and the Output Gain, with 24 dB each.
        assert!(f64::from(peak) < db(96.), "{rate} Hz: {peak}");
        for p in parameters {
            controls.set(p.id, p.default);
        }
        let mut same = false;
        for block in noise.chunks(512) {
            same = play(&[], block).iter().all(|side| side == block);
        }
        assert!(same, "{rate} Hz: it does not give back its input");
    }
}

/// "Set from Sound": the loudest moment moves the band by the whole Range.
#[test]
fn a_threshold_from_the_loudest_level_reaches_the_whole_range() {
    let bursts = |i: usize| {
        let level = if i % 48000 < 16000 { -15. } else { -40. };
        tone(1000., RATE, level)(i)
    };
    for range in [-12., -3.] {
        let mut device = Playing::new(RATE, &[(BELL + 1, 1000.)]);
        assert_eq!(device.controls.loudest(3), None);
        device.play(4800, |_| [0.; 2]);
        assert_eq!(device.controls.loudest(3), None, "silence is no level");
        device.play(48000, bursts);
        let loudest = device.controls.loudest(3).unwrap();
        assert!((loudest + 15.).abs() < 1., "{loudest} dB");
        let threshold = f64::from(loudest) - 6_f64.max(1.5 * f64::abs(range));
        device.set(&[(BELL + 8, range), (BELL + 9, threshold)]);
        let mut most = 0_f32;
        for _ in 0..100 {
            device.play(960, bursts);
            most = most.min(device.controls.bands()[3].1);
        }
        assert!(
            (f64::from(most) - range).abs() < 0.5,
            "{most} dB of {range}"
        );
    }
}

#[test]
fn a_window_reads_the_sound_before_and_after() {
    let sound = noise(48000);
    let input = |i: usize| [f64::from(sound[i]), f64::from(sound[47999 - i])];
    let mut device = Playing::new(RATE, &[(0, -6.)]);
    let (mut before, mut after) = ([0.; 256], [0.; 256]);
    assert_eq!(device.controls.recent_input(&mut before), 0);
    let played = device.play(6400, input);
    assert_eq!(device.controls.recent_input(&mut before), 256);
    assert_eq!(device.controls.recent(&mut after), 256);
    for i in 0..256 {
        let mono = |x: [f64; 2]| (x[0] * 0.5 + x[1] * 0.5) as f32;
        assert!((before[i] - mono(input(6144 + i))).abs() < 1e-7);
        assert!((after[i] - mono(played[6144 + i])).abs() < 1e-7);
    }
    let (_, controls) = create(Effect::Gain, RATE, &[]);
    assert_eq!(controls.recent_input(&mut before), 0);
}

/// The old arithmetic with the numbers of the new table.
#[derive(Default)]
struct Before(old_eq::Eq);

impl Dsp for Before {
    fn configure(&mut self, v: &[f64], s: Settings) {
        let (bands, all) = v.as_chunks::<11>();
        let mut numbers = Vec::with_capacity(33);
        for (i, band) in bands.iter().enumerate() {
            let is_cut = i == 0 || i == 7;
            numbers.extend([band[0], band[2], band[if is_cut { 5 } else { 3 }], band[4]]);
        }
        numbers.push(all[0]);
        self.0.configure(&numbers, s);
    }
    fn tick(&mut self, x: Frame) -> Frame {
        self.0.tick(x)
    }
    fn at_rest(&self) -> bool {
        self.0.at_rest()
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

/// Nanoseconds for a stereo frame, the best of many seconds. `curved` get a new value every 64
/// frames.
fn cost(mut p: Box<dyn AudioProcessor>, curved: &[u16], block: usize) -> f64 {
    let sound: Vec<f32> = noise(48000).iter().map(|x| x * 0.25).collect();
    let mut best = f64::MAX;
    let mut value = 0_f32;
    // The song goes on. A jump in each block would cost more.
    let mut song = 0;
    for _ in 0..40 {
        let (mut l, mut r) = (sound.clone(), sound.clone());
        r.reverse();
        let start = Instant::now();
        for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            let mut notes = Vec::with_capacity(64);
            for offset in (0..l.len() as u32).step_by(64) {
                value = (value + 0.013) % 0.2;
                let turn = |id: &u16| event(offset, (*id).into(), 0.4 + value);
                notes.extend(curved.iter().map(turn));
            }
            p.process(&at(song), &notes, start, l, r);
            song += l.len();
        }
        best = best.min(start.elapsed().as_secs_f64() * 1e9 / 48000.);
        std::hint::black_box((&l, &r));
    }
    best
}

/// Its name, its knobs, those that a curve moves, and what it may cost in blocks of 512 frames.
type Case<'a> = (&'a str, Vec<(u16, f64)>, &'a [u16], f64);

#[test]
#[ignore = "run with --release -- --ignored --nocapture"]
fn cost_of_an_eq() {
    let mix = [
        (100, 1.),
        (101, 80.),
        (202, 3.),
        (302, -4.),
        (502, 2.),
        (702, 3.),
    ];
    let bands = [
        (202, 3.),
        (302, -4.),
        (402, 6.),
        (502, 2.),
        (602, -5.),
        (702, 4.),
    ];
    let cuts = [(100, 1.), (102, 2.), (800, 1.), (802, 2.)];
    let all = [&bands[..], &cuts].concat();
    let with = |more: &[(u16, f64)]| [&all[..], more].concat();
    let steep = |band: u16| {
        let band = crate::EqBand::of(band);
        [(band.on, 1.), (band.kind, 3.), (band.slope, 2.)]
    };
    let eight_cuts: Vec<_> = (1..=8).flat_map(steep).collect();
    let on_mid = (1..=8).map(|band| (crate::EqBand::of(band).channels, 3.));
    let on_mid = eight_cuts.iter().copied().chain(on_mid);
    let on_mid = on_mid.chain([(1, 1.)]).collect();
    let types = [105, 205, 305, 405, 505, 605, 705, 805];
    // Its noise keeps such a band between 0 and its Range, so it is made anew at each step.
    let dynamic = |bands: std::ops::RangeInclusive<u16>| -> Vec<(u16, f64)> {
        let one = |band: u16| {
            let base = band * 100;
            [
                (base, 1.),
                (base + 5, 0.),
                (base + 8, -12.),
                (base + 9, -30.),
            ]
        };
        bands.flat_map(one).collect()
    };
    let places = [101, 201, 301, 401, 501, 601, 701, 801];
    let two_dynamic = [&mix[..], &dynamic(4..=4), &dynamic(6..=6)].concat();
    let cases: [Case; 13] = [
        ("flat", vec![], &[], 12.),
        ("low cut and 4 bands", mix.to_vec(), &[], 40.),
        ("all, cuts 48 dB/oct", all.clone(), &[], 90.),
        ("the same, 8 curves", all.clone(), &places, 170.),
        ("and Auto Gain", with(&[(1, 1.)]), &places, 180.),
        ("8 cuts of 48 dB/oct", eight_cuts.clone(), &[], 200.),
        ("on Mid, 8 curves, Auto Gain", on_mid, &places, 300.),
        ("8 cuts, curves on the Types", eight_cuts, &types, 350.),
        ("1 dynamic", dynamic(3..=3), &[], 55.),
        ("4 dynamic", dynamic(3..=6), &[], 160.),
        ("8 dynamic", dynamic(1..=8), &[], 300.),
        ("cut, 4 bands, 2 dynamic", two_dynamic, &[], 120.),
        ("a band on Side", vec![(402, 6.), (407, 4.)], &[], 40.),
    ];
    for (name, knobs, curved, limit) in cases {
        let mut line = format!("{name}, limit {limit}, in blocks of");
        for block in [512, 128, 32] {
            let (new, controls) = create(Effect::Eq, RATE, &knobs);
            let old = processor(&controls.0, RATE, Before(old_eq::Eq::default()));
            let (old, new) = (cost(old, curved, block), cost(new, curved, block));
            line += &format!(" {block}: {old:.1} ns before, {new:.1} ns now;");
        }
        eprintln!("{line}");
    }
}

#[test]
fn a_curve_says_the_gain_that_a_tilt_can_reach() {
    let band = EqBand::of(5);
    for (kind, gain) in [(EqType::Tilt, 12.), (EqType::HighShelf, 24.)] {
        let own = [(band.kind, kind as u8 as f64), (band.gain, 24.)];
        let value = |id| own.iter().find(|own| own.0 == id).map(|own| own.1);
        let usual = |id| Effect::Eq.parameter(id).unwrap().default;
        let curve = EqCurve::new(|id| value(id).unwrap_or_else(|| usual(id)), 96_000.);
        assert_eq!(curve.gain(4), gain);
        assert!((curve.band(4, 40_000.) - gain).abs() < 0.2, "{kind:?}");
    }
}

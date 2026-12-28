//! Bends the wave, which makes harmonics out of any sound. What would come back as wrong tones
//! is filtered out at four times the rate, and the curves are smoothed over each sample.

use super::{Effect, Moment};
use crate::{
    db,
    wave::{half::Half, step::Ramp},
};
use moss_audio_engine::Transport;
use moss_sound_kit::{octaves, sine};
use std::f64::consts::{LOG2_E, PI, TAU};

/// The crest of a sine at -12 dB, which is a single voice at the default Level. It comes out as
/// high as it was, whatever the Amount.
const KEPT: f64 = 0.35;

pub struct Drive {
    /// The place in the menu Type.
    kind: usize,
    gain: Ramp,
    /// What makes the bent wave as loud as before, under and over 1 kHz.
    low: Ramp,
    high: Ramp,
    /// How far the lower part goes to the wave in a sample at four times the rate.
    split: Ramp,
    mix: Ramp,
    /// The same as `split` for the constant part, at the rate of the song.
    still: f32,
    /// Where the low pass in front of all turns, as a tangent.
    top: f32,
    rate: f64,
    sides: [Side; 2],
}

#[derive(Default, PartialEq)]
struct Side {
    /// The low pass.
    top: [[f32; 2]; 2],
    up: [Half; 2],
    down: [Half; 2],
    /// The sample before, at four times the rate.
    last: f32,
    low: f32,
    /// A wave that is not the same above and below gets a constant part, which goes here.
    constant: f32,
}

/// One of the two low passes in a row that are flat until they turn.
#[inline(always)]
fn low_pass([band, low]: &mut [f32; 2], x: f32, top: f32, damping: f32) -> f32 {
    let through = (*band + top * (x - *low)) / (1. + top * (top + damping));
    let y = *low + top * through;
    *band = 2. * through - *band;
    *low = 2. * y - *low;
    y
}

/// How far a filter goes to its input in a sample.
fn pole(hz: f64, rate: f64) -> f64 {
    1. - octaves(-TAU * hz / rate * LOG2_E)
}

/// Each of these is the mean of a curve between two samples. That takes away much of what is
/// too high even for four times the rate. All of them begin with a slope of 1.
///
/// x / √(1 + x²)
#[inline(always)]
fn soft(a: f32, b: f32) -> f32 {
    (a + b) / ((1. + a * a).sqrt() + (1. + b * b).sqrt())
}

/// Straight up to 1, and flat from there.
#[inline(always)]
fn hard(a: f32, b: f32) -> f32 {
    let way = b - a;
    if way.abs() < 1e-3 {
        return ((a + b) * 0.5).clamp(-1., 1.);
    }
    let area = |x: f32| {
        if x.abs() < 1. {
            0.5 * x * x
        } else {
            x.abs() - 0.5
        }
    };
    (area(b) - area(a)) / way
}

/// A sine, so that a loud wave turns back at 1, and again at -1.
#[inline(always)]
fn fold(a: f32, b: f32) -> f32 {
    let (a, b) = (f64::from(a), f64::from(b));
    let half = (b - a) * PI / 4.;
    let narrow = if half.abs() < 1e-3 {
        1.
    } else {
        sine((b - a) / 8.) / half
    };
    (2. / PI * sine((a + b) / 8.) * narrow) as f32
}

impl Drive {
    pub fn new(rate: f64) -> Self {
        let half = 0.5 * (18000. / rate).min(0.45);
        Self {
            kind: 0,
            gain: Ramp::default(),
            low: Ramp::default(),
            high: Ramp::default(),
            split: Ramp::default(),
            mix: Ramp::default(),
            still: pole(5., rate) as f32,
            top: (sine(half) / sine(half + 0.25)) as f32,
            rate,
            sides: Default::default(),
        }
    }

    fn bend(&mut self, curve: impl Fn(f32, f32) -> f32, done: usize, sides: [&mut [f32]; 2]) {
        for (side, out) in self.sides.iter_mut().zip(sides) {
            for (i, x) in out.iter_mut().enumerate() {
                let at = |ramp: Ramp| ramp.at(2 * (done + i));
                let (gain, mix) = (at(self.gain), at(self.mix));
                let (low, high, split) = (at(self.low), at(self.high), at(self.split));
                let mut bend = |x: f32| {
                    let last = std::mem::replace(&mut side.last, x);
                    let bent = curve(last * gain, x * gain);
                    side.low += split * (bent - side.low);
                    let wet = bent * high + side.low * (low - high);
                    let dry = (last + x) * 0.5;
                    dry + (wet - dry) * mix
                };
                // The oscillators have tones over 20 kHz, and the way up would mirror them at
                // 24 kHz. Nobody hears either, but bent together they make others that one hears.
                for (state, damping) in side.top.iter_mut().zip([1.848, 0.765]) {
                    *x = low_pass(state, *x, self.top, damping);
                }
                let [first, second] = side.up[0].up(*x).map(|x| {
                    let [first, second] = side.up[1].up(x);
                    let (first, second) = (bend(first), bend(second));
                    side.down[1].down(first, second)
                });
                let y = side.down[0].down(first, second);
                side.constant += self.still * (y - side.constant);
                *x = y - side.constant;
            }
        }
    }
}

impl Effect for Drive {
    /// Another curve would be a jump in the wave.
    fn waits(&mut self, now: &Moment) -> bool {
        self.kind != now.knobs.of(6002) as usize
    }

    fn next(&mut self, now: &Moment, is_heard: bool) {
        let knobs = now.knobs;
        if !is_heard {
            self.kind = knobs.of(6002) as usize;
        }
        let amount = knobs.of(6003);
        // A fold needs less for as many harmonics.
        let gain = db(if self.kind == 2 { 0.5 * amount } else { amount });
        let kept = (KEPT * gain) as f32;
        let bent = match self.kind {
            0 => soft(kept, kept),
            1 => hard(kept, kept),
            _ => fold(kept, kept),
        };
        let back = KEPT / f64::from(bent);
        // From -6 to 6 dB. The filter moves along, so that 1 kHz stays as loud.
        let tilt = db((knobs.of(6004) - 50.) * 0.12);
        let mix = knobs.of(6005) * 0.01;
        for (ramp, value) in [
            (&mut self.gain, gain),
            (&mut self.low, back / tilt),
            (&mut self.high, back * tilt),
            (&mut self.split, pole(1000. * tilt, 4. * self.rate)),
            (&mut self.mix, mix),
        ] {
            let value = value as f32;
            *ramp = if is_heard {
                ramp.to(value)
            } else {
                Ramp::still(value)
            };
        }
        for side in &mut self.sides {
            side.up
                .iter_mut()
                .chain(&mut side.down)
                .for_each(Half::settle);
            let rest = [&mut side.low, &mut side.constant];
            for x in side.top.iter_mut().flatten().chain(rest) {
                if x.abs() < 1e-20 {
                    *x = 0.;
                }
            }
        }
    }

    fn run(&mut self, _: &Transport, done: usize, left: &mut [f32], right: &mut [f32]) {
        match self.kind {
            0 => self.bend(soft, done, [left, right]),
            1 => self.bend(hard, done, [left, right]),
            _ => self.bend(fold, done, [left, right]),
        }
    }

    fn silence(&mut self) {
        self.sides = Default::default();
    }

    fn is_empty(&self) -> bool {
        self.sides == <[Side; 2]>::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::{
        create, effects::tests::TRANSPORT, parameters::Values, step::FRAMES, transform::transform,
    };
    use moss_audio_engine::{NoteEvent, NoteKind};
    use std::time::Instant;

    const N: usize = 8192;
    /// The places in the menu Type.
    const KINDS: [f64; 3] = [0., 1., 2.];

    /// What comes out of a wave, after it has settled.
    fn bent(knobs: &[(u16, f64)], wave: impl Fn(usize) -> f64) -> Vec<f64> {
        let mut drive = Drive::new(48000.);
        let now = Moment {
            knobs: &Values::with(knobs),
            song: None,
        };
        let mut sound = vec![];
        for step in 0..(8 * N).div_ceil(FRAMES) {
            let mut left: [_; FRAMES] = std::array::from_fn(|i| wave(step * FRAMES + i) as f32);
            let mut right = [0.; FRAMES];
            drive.next(&now, step > 0);
            drive.run(&TRANSPORT, 0, &mut left, &mut right);
            assert_eq!(right, [0.; FRAMES]);
            sound.extend(left.map(f64::from));
        }
        sound.split_off(7 * N)
    }

    /// A sine with so many periods in `N` frames, and an RMS of 1.
    fn tone(periods: usize, i: usize) -> f64 {
        2_f64.sqrt() * sine((i * periods % N) as f64 / N as f64)
    }

    /// Nothing over 20 kHz, and as loud as one voice.
    fn saw(periods: usize) -> Vec<f64> {
        let partials = 1..=(N * 20 / 48 / periods);
        let one = |i: usize| {
            let partial = |h: usize| sine((i * h * periods % N) as f64 / N as f64) / h as f64;
            partials.clone().map(partial).sum::<f64>()
        };
        let wave: Vec<_> = (0..N).map(one).collect();
        let loud = 0.25 / rms(&wave);
        wave.iter().map(|x| x * loud).collect()
    }

    fn decibels(ratio: f64) -> f64 {
        20. * ratio.log10()
    }

    fn rms(wave: &[f64]) -> f64 {
        (wave.iter().map(|x| x * x).sum::<f64>() / wave.len() as f64).sqrt()
    }

    /// The strongest wrong tone under 20 kHz against the strongest right one, in decibels.
    fn wrong_tone(wave: &[f64], periods: usize) -> f64 {
        let mut wave: Vec<_> = wave.iter().map(|x| [*x, 0.]).collect();
        transform(&mut wave, -1.);
        let [mut right, mut wrong] = [0_f64; 2];
        for (i, [a, b]) in wave.iter().enumerate().take(N * 20 / 48).skip(1) {
            let is_right = i % periods == 0;
            let strongest = if is_right { &mut right } else { &mut wrong };
            *strongest = strongest.max(a * a + b * b);
        }
        10. * (wrong / right).log10()
    }

    #[test]
    fn drive_has_no_wrong_tones() {
        // At 264, 1049 and 2092 Hz.
        for periods in [45, 179, 357] {
            let saw = saw(periods);
            for kind in KINDS {
                for amount in [12., 24.] {
                    let knobs = [(6002, kind), (6003, amount)];
                    let there = wrong_tone(&bent(&knobs, |i| saw[i % N]), periods);
                    assert!(there < -75., "{kind} {amount} dB {periods}: {there:.1}");
                }
            }
        }
    }

    /// They have some tones over 20 kHz, which must not come back as others.
    #[test]
    fn drive_has_few_wrong_tones_behind_the_oscillators() {
        // From C6 to C8.
        for periods in [179, 201, 253, 301, 357, 401, 450, 505, 601, 715] {
            let hz = periods as f64 * 48000. / N as f64;
            let above = 12. * (hz / 440.).log2();
            let (key, rest) = (69. + above.round(), above - above.round());
            for kind in KINDS {
                let saw = [(4102, 200. / 3.), (4006, rest)];
                let knobs = [&saw[..], &[(6000, 1.), (6002, kind), (6003, 24.)]].concat();
                let on = NoteEvent {
                    offset: 0,
                    key: key as u8,
                    kind: NoteKind::On { velocity: 1. },
                };
                let (mut synth, _) = create(48000., &knobs);
                let mut sound = vec![];
                for block in 0..4 {
                    let events = if block == 0 { &[on][..] } else { &[] };
                    let [mut left, mut right] = [[0.; N]; 2];
                    let now = Instant::now();
                    synth.process(&TRANSPORT, events, now, &mut left, &mut right);
                    sound = left.map(f64::from).to_vec();
                }
                let there = wrong_tone(&sound, periods);
                assert!(there < -65., "{kind} {hz:.0} Hz: {there:.1}");
            }
        }
    }

    #[test]
    fn drive_keeps_its_level() {
        let sine: Vec<_> = (0..N).map(|i| tone(45, i) * 0.25).collect();
        for (name, wave) in [("sine", sine), ("saw", saw(45))] {
            for kind in KINDS {
                for amount in 0..=24 {
                    let knobs = [(6002, kind), (6003, f64::from(amount))];
                    let there = decibels(rms(&bent(&knobs, |i| wave[i % N])) / 0.25);
                    let is_kept = (-0.5..3.).contains(&there);
                    assert!(is_kept, "{name} {kind} {amount} dB: {there:.2}");
                }
            }
        }
    }

    /// The filters shift the wave, so a Mix outside of them would take tones away.
    #[test]
    fn mix_and_tone_do_what_they_say() {
        let without = |amount| bent(&[(6003, amount), (6005, 0.)], |i| tone(45, i));
        assert!(without(24.) == without(0.));
        // At 47 Hz, 996 Hz and 11.7 kHz, where Hard is still straight.
        for (periods, tilt) in [(8, 6.), (170, 0.), (2000, -6.)] {
            let there = |knobs: &[_]| {
                let knobs = [knobs, &[(6002, 1.), (6003, 0.)]].concat();
                decibels(rms(&bent(&knobs, |i| 0.1 * tone(periods, i))) / 0.1)
            };
            for mix in [0., 50., 100.] {
                let there = there(&[(6005, mix)]);
                assert!(there.abs() < 0.2, "{periods} {mix} %: {there:.2}");
            }
            for (tone, wanted) in [(0., tilt), (100., -tilt)] {
                let there = there(&[(6004, tone)]);
                assert!((there - wanted).abs() < 0.5, "{periods}: {there:.2}");
            }
        }
    }

    #[test]
    fn a_lopsided_wave_gets_no_constant_part() {
        let pulse = |i: usize| if i * 64 % N < N / 10 { 0.45 } else { -0.05 };
        for kind in KINDS {
            let wave = bent(&[(6002, kind), (6003, 24.)], pulse);
            let constant = wave.iter().sum::<f64>() / N as f64;
            assert!(
                rms(&wave) > 0.1 && constant.abs() < 0.001,
                "{kind}: {constant}"
            );
        }
    }
}

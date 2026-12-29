//! Six filters that only shift the wave. Mixed with the sound from before, they take away three
//! tones, which move.

use super::{super::step::Ramp, Effect, Moment, swing::Swing};
use moss_audio_engine::Transport;
use moss_sound_kit::{log2, octaves, sine};

pub struct Phaser {
    rate: f64,
    swing: Swing,
    /// In Hertz.
    center: f64,
    /// What a filter lets through at once, which says where it turns. One for each side.
    through: [Ramp; 2],
    feedback: Ramp,
    level: Ramp,
    filters: [[f32; 6]; 2],
}

impl Phaser {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            swing: Swing::new(rate),
            center: 0.,
            through: Default::default(),
            feedback: Ramp::default(),
            level: Ramp::default(),
            filters: Default::default(),
        }
    }
}

impl Effect for Phaser {
    fn next(&mut self, now: &Moment, is_heard: bool) {
        for x in self.filters.iter_mut().flatten() {
            if x.abs() < 1e-15 {
                *x = 0.;
            }
        }
        let is_silent = !is_heard || self.is_empty();
        self.swing.next(now, now.knobs.of(6202), is_silent);
        // 100 % are two octaves up and down.
        let depth = now.knobs.of(6203) * 0.02;
        let center = now.knobs.of(6204);
        // It glides as the other knobs do, but in octaves. A jump would be loud.
        self.center = if is_silent {
            center
        } else {
            self.center * octaves(0.125 * log2(center / self.center))
        };
        let through = self.swing.at(0).map(|swing| {
            let hz = (self.center * octaves(depth * swing)).min(0.45 * self.rate);
            let half = 0.5 * hz / self.rate;
            let tangent = sine(half) / sine(half + 0.25);
            ((tangent - 1.) / (tangent + 1.)) as f32
        });
        let feedback = now.knobs.of(6205) * 0.009;
        // It makes some tones louder. This keeps a sound with something in each octave as loud
        // as it is.
        let level = (1. - feedback * feedback).sqrt() as f32;
        let to = |ramp: Ramp, value: f32| {
            if is_silent {
                Ramp::still(value)
            } else {
                ramp.to(value)
            }
        };
        self.through = std::array::from_fn(|side| to(self.through[side], through[side]));
        self.feedback = to(self.feedback, feedback as f32);
        self.level = to(self.level, level);
    }

    fn run(&mut self, _: &Transport, done: usize, left: &mut [f32], right: &mut [f32]) {
        for (side, out) in [left, right].into_iter().enumerate() {
            let filters = &mut self.filters[side];
            for (i, x) in out.iter_mut().enumerate() {
                let at = 2 * (done + i);
                let (r, feedback) = (self.through[side].at(at), self.feedback.at(at));
                let filter = |x: f32, kept: f32| r * x + (1. - r) * kept;
                // The end goes back to the beginning without waiting for the next frame, or the
                // tones would not be where they should be. So first: what comes out at the end
                // of nothing, and how much more of what goes in.
                let rest = filters.iter().fold(0., |x, kept| filter(x, *kept));
                let all = r * r * r * r * r * r;
                let end = (all * *x + rest) / (1. - feedback * all);
                let mut y = *x + feedback * end;
                for kept in filters.iter_mut() {
                    let next = filter(y, *kept);
                    *kept += (1. + r) * (y - *kept);
                    y = next;
                }
                *x = y * self.level.at(at);
            }
        }
    }

    fn silence(&mut self) {
        self.filters = Default::default();
    }

    fn is_empty(&self) -> bool {
        self.filters == [[0.; 6]; 2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::transform::transform;
    use crate::wave::{effects::tests::TRANSPORT, parameters::Values, step::FRAMES};

    const N: usize = 1 << 14;

    /// What both sides make of a single frame. The left one is in the middle of its swing, and
    /// the right one at the end.
    fn answer(center: f64, depth: f64, feedback: f64) -> [Vec<[f64; 2]>; 2] {
        let mut phaser = Phaser::new(48000.);
        let knobs = [(6202, 0.), (6203, depth), (6204, center), (6205, feedback)];
        let now = Moment {
            knobs: &Values::with(&knobs),
            song: Some(0),
        };
        let mut answer = [vec![], vec![]];
        for step in 0..N / FRAMES {
            let mut sides = [[0.; FRAMES]; 2];
            if step == 0 {
                (sides[0][0], sides[1][0]) = (1., 1.);
            }
            let [left, right] = &mut sides;
            phaser.next(&now, step > 0);
            phaser.run(&TRANSPORT, 0, left, right);
            for (all, side) in answer.iter_mut().zip(sides) {
                all.extend(side.map(|x| [f64::from(x), 0.]));
            }
        }
        answer
    }

    fn check_notches(wet: &[[f64; 2]], center: f64) {
        let mut both: Vec<_> = wet.iter().map(|[x, _]| [0.5 * x, 0.]).collect();
        both[0][0] += 0.5;
        transform(&mut both, -1.);
        let level: Vec<_> = both[..N / 2].iter().map(|[a, b]| a.hypot(*b)).collect();
        let notches: Vec<_> = (1..N / 2 - 1)
            .filter(|i| level[*i] < level[i - 1] && level[*i] < level[i + 1])
            .map(|i| i as f64 * 48000. / N as f64)
            .collect();
        // Each filter turns by 180° in all, and by 90° at the center. Six of them turn a tone
        // upside down where one turns it by 30, 90 and 150°.
        let turn = std::f64::consts::PI / 48000.;
        let wanted = [15_f64, 45., 75.]
            .map(|half| ((turn * center).tan() * half.to_radians().tan()).atan() / turn);
        assert_eq!(notches.len(), 3);
        for (there, wanted) in notches.iter().zip(wanted) {
            let near = 0.01 * wanted + 48000. / N as f64;
            assert!((there - wanted).abs() < near, "{there} is not {wanted}");
        }
    }

    #[test]
    fn phaser_notches_are_where_they_should_be() {
        for center in [200., 800., 3000.] {
            for feedback in [0., 30., 100.] {
                // Half of the Depth is an octave.
                let [left, right] = answer(center, 50., feedback);
                check_notches(&left, center);
                check_notches(&right, 2. * center);
            }
        }
    }

    /// On average over all tones that it turns.
    #[test]
    fn feedback_leaves_the_sound_as_loud() {
        for center in [200., 800., 3000.] {
            for feedback in [0., 30., 100.] {
                let [mut wet, _] = answer(center, 0., feedback);
                transform(&mut wet, -1.);
                // Two octaves up and down, each tone as important as the one an octave higher.
                let bin = |i: i32| center * 2_f64.powf(f64::from(i) / 500.) * N as f64 / 48000.;
                let power = |i| wet[bin(i) as usize].iter().map(|x| x * x).sum::<f64>();
                let mean = (-1000..1000).map(power).sum::<f64>() / 2000.;
                let there = 10. * mean.log10();
                assert!(there.abs() < 1., "{center} Hz, {feedback} %: {there:.1} dB");
            }
        }
    }
}

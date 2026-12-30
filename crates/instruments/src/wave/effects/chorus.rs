//! Two echoes on each side, so short and unsteady that they sound like more voices.
//!
//! The sides differ, and what differs in the lows gets lost in many rooms. So these pass as they
//! are. The filter that keeps them out of the echoes is flat, 12 dB in an octave: with a steeper
//! one the lows and the rest are out of step, and too loud where they meet.

use super::{super::step::Ramp, Effect, Moment, closer, swing::Swing};
use moss_audio_engine::Transport;
use moss_sound_kit::sine;

pub struct Chorus {
    rate: f64,
    /// Frames in 5 ms, which is how far the echoes swing. One is 5 to 15 ms late, and the other
    /// 15 to 25 ms.
    way: f64,
    swing: Swing,
    /// From 0 to 1.
    depth: Ramp,
    feedback: Ramp,
    level: Ramp,
    /// In Hertz.
    low_cut: f64,
    /// How far the lows follow the sound in a frame.
    follows: Ramp,
    /// For each side the two filters in a row that find them.
    lows: [[f32; 2]; 2],
    /// Both sides, in a ring whose length is a power of two.
    line: Box<[[f32; 2]]>,
    /// Where the next frame goes.
    at: usize,
    /// How many frames of silence have gone into the line.
    quiet: usize,
}

impl Chorus {
    pub fn new(rate: f64) -> Self {
        let way = 0.005 * rate;
        let length = (5. * way) as usize + 4;
        Self {
            rate,
            way,
            swing: Swing::new(rate),
            depth: Ramp::default(),
            feedback: Ramp::default(),
            level: Ramp::default(),
            low_cut: 0.,
            follows: Ramp::default(),
            lows: Default::default(),
            line: vec![[0.; 2]; length.next_power_of_two()].into(),
            at: 0,
            quiet: usize::MAX,
        }
    }
}

/// So long ago, with a cubic through the four frames around it.
#[inline(always)]
fn read(line: &[[f32; 2]], at: usize, side: usize, time: f64) -> f32 {
    let whole = time as usize;
    let t = (time - whole as f64) as f32;
    let [a, b, c, d] = [0, 1, 2, 3]
        .map(|i| line[at.wrapping_sub(whole + i).wrapping_add(1) & (line.len() - 1)][side]);
    b + 0.5 * t * (c - a + t * (2. * a - 5. * b + 4. * c - d + t * (3. * (b - c) + d - a)))
}

impl Effect for Chorus {
    fn next(&mut self, now: &Moment, is_heard: bool) {
        let is_silent = !is_heard || self.is_empty();
        self.swing.next(now, now.knobs.of(6102), is_silent);
        let depth = now.knobs.of(6103) as f32 * 0.01;
        let feedback = now.knobs.of(6104) * 0.009;
        // As loud in mono as the sound from before. The echoes of echoes make noise louder.
        let level = (1. - 0.5 * feedback * feedback).sqrt();
        // Upside down, or the lowest tones would pile up and others would go.
        let (feedback, level) = (-0.5 * feedback as f32, level as f32);
        for x in self.lows.iter_mut().flatten() {
            if x.abs() < 1e-15 {
                *x = 0.;
            }
        }
        let low_cut = now.knobs.of(6106);
        self.low_cut = if is_silent {
            low_cut
        } else {
            closer(self.low_cut, low_cut)
        };
        let half = 0.5 * self.low_cut / self.rate;
        let [sine, cosine] = [half, half + 0.25].map(sine);
        let follows = (sine / (sine + cosine)) as f32;
        if is_silent {
            [self.depth, self.feedback, self.level] = [depth, feedback, level].map(Ramp::still);
            self.follows = Ramp::still(follows);
        } else {
            self.follows = self.follows.to(follows);
            // A quick turn would be heard as a squeak, so the echoes take 10 ms.
            let before = self.depth.at(super::super::step::STEP);
            self.depth = self.depth.to(before + 0.07 * (depth - before));
            self.feedback = self.feedback.to(feedback);
            self.level = self.level.to(level);
        }
    }

    fn run(&mut self, _: &Transport, done: usize, left: &mut [f32], right: &mut [f32]) {
        for (i, (left, right)) in left.iter_mut().zip(right).enumerate() {
            let frame = [*left, *right];
            let at = 2 * (done + i);
            let far = self.way * f64::from(self.depth.at(at));
            let (feedback, level) = (self.feedback.at(at), self.level.at(at));
            let follows = self.follows.at(at);
            let highs: [f32; 2] = std::array::from_fn(|side| {
                self.lows[side].iter_mut().fold(frame[side], |x, kept| {
                    let way = follows * (x - *kept);
                    let low = *kept + way;
                    *kept = low + way;
                    x - low
                })
            });
            let mut echoes = [0.; 2];
            for ((side, echo), swing) in echoes.iter_mut().enumerate().zip(self.swing.at(done + i))
            {
                // One comes closer while the other goes away, so the pitch stays in the middle.
                let times = [2. * self.way + far * swing, 4. * self.way - far * swing];
                let [first, second] = times.map(|time| read(&self.line, self.at, side, time));
                *echo = first + second;
            }
            let next: [f32; 2] = std::array::from_fn(|side| {
                let x = highs[side] + feedback * echoes[side];
                if x.abs() < 1e-15 { 0. } else { x }
            });
            self.quiet = if next == [0.; 2] {
                self.quiet.saturating_add(1)
            } else {
                0
            };
            self.line[self.at] = next;
            self.at = (self.at + 1) & (self.line.len() - 1);
            [*left, *right] =
                std::array::from_fn(|side| frame[side] - highs[side] + echoes[side] * level);
        }
    }

    fn silence(&mut self) {
        if !self.is_empty() {
            self.line.fill([0.; 2]);
            self.lows = Default::default();
            self.quiet = usize::MAX;
        }
    }

    fn is_empty(&self) -> bool {
        self.quiet >= self.line.len() && self.lows == [[0.; 2]; 2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::{effects::tests::TRANSPORT, parameters::Values, step::FRAMES};

    /// What both sides make of a single frame. The left one is in the middle of its swing, and
    /// the right one at the end.
    fn answer(depth: f64, feedback: f64) -> [Vec<f32>; 2] {
        let mut chorus = Chorus::new(48000.);
        let now = Moment {
            knobs: &Values::with(&[(6102, 0.), (6103, depth), (6104, feedback), (6106, 20.)]),
            song: Some(0),
        };
        let mut answer = [vec![], vec![]];
        for step in 0..50 {
            let mut sides = [[0.; FRAMES]; 2];
            if step == 0 {
                sides = sides.map(|mut side| {
                    side[0] = 1.;
                    side
                });
            }
            let [left, right] = &mut sides;
            chorus.next(&now, step > 0);
            chorus.run(&TRANSPORT, 0, left, right);
            for (all, side) in answer.iter_mut().zip(sides) {
                all.extend(side);
            }
        }
        answer
    }

    #[test]
    fn echoes_come_when_and_as_loud_as_they_should() {
        // At 10 and 20 ms, each up to 5 ms nearer to the other or further away.
        // The Low Cut takes a little from each frame, also where it is lowest.
        let near = |a: f32, b: f64| (f64::from(a) - b).abs() < 0.01;
        for (depth, first, second) in [(0., 480, 960), (40., 576, 864), (100., 720, 720)] {
            let [left, right] = answer(depth, 0.);
            let both = if first == second { 2. } else { 1. };
            assert!(near(left[480], 1.) && near(left[960], 1.), "{depth}");
            assert!(
                near(right[first], both) && near(right[second], both),
                "{depth}"
            );
        }
        // 45 % of both go around again, upside down.
        let level = (1_f64 - 0.5 * 0.9 * 0.9).sqrt();
        let [left, _] = answer(0., 100.);
        for (frame, wanted) in [(480, 1.), (960, 1. - 0.45), (1440, -0.45 - 0.45 * 0.55)] {
            let there = left[frame];
            assert!(near(there, level * wanted), "{frame}: {there}");
        }
    }
}

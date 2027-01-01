//! Small parts of the mixer: faders, delays and fades.

use std::f32::consts::{FRAC_PI_4, SQRT_2};

use crate::processor::MAX_BLOCK;

/// How long a fader takes to a new place. Shorter is heard as zipper noise while
/// the mouse drags it.
const FADER_SECONDS: f64 = 0.015;

/// The factors for the left and right channel.
///
/// This is the law "-3 dB compensated" that new projects have in Logic Pro: the
/// middle leaves the signal as it is, and to the sides the power stays the same,
/// so that a signal entirely on one side is 3 dB louder there.
pub(crate) fn pan_gains(pan: f32) -> [f32; 2] {
    let pan = if pan.is_finite() { pan } else { 0.0 };
    if pan == 0.0 {
        return [1.0, 1.0];
    }
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * FRAC_PI_4;
    // The cosine of a right angle is not quite zero.
    [SQRT_2 * angle.cos().max(0.0), SQRT_2 * angle.sin()]
}

/// A pair of gains that glide to new values in a straight line.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Fader {
    now: [f32; 2],
    target: [f32; 2],
    step: [f32; 2],
    remaining: u32,
    frames: u32,
}

impl Fader {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            now: [0.0; 2],
            target: [0.0; 2],
            step: [0.0; 2],
            remaining: 0,
            frames: ((FADER_SECONDS * sample_rate) as u32).max(1),
        }
    }

    pub fn jump(&mut self, target: [f32; 2]) {
        (self.now, self.target, self.remaining) = (target, target, 0);
    }

    pub fn glide(&mut self, target: [f32; 2]) {
        if target != self.target {
            self.target = target;
            self.remaining = self.frames;
            self.step = [0, 1].map(|c| (target[c] - self.now[c]) / self.frames as f32);
        }
    }

    pub fn apply(&mut self, left: &mut [f32], right: &mut [f32]) {
        let gliding = left.len().min(self.remaining as usize);
        for (l, r) in left.iter_mut().zip(right.iter_mut()).take(gliding) {
            self.now = [self.now[0] + self.step[0], self.now[1] + self.step[1]];
            *l *= self.now[0];
            *r *= self.now[1];
        }
        self.remaining -= gliding as u32;
        if self.remaining == 0 {
            // Without the sum of many rounding errors.
            self.now = self.target;
        }
        if self.now != [1.0; 2] {
            left[gliding..].iter_mut().for_each(|l| *l *= self.now[0]);
            right[gliding..].iter_mut().for_each(|r| *r *= self.now[1]);
        }
    }

    /// Follow a moving target. An edit crossfades from the gain we
    /// actually reached, even if the new curve moves during the fade.
    pub fn automate(&mut self, target: [f32; 2], edited: bool) -> [f32; 2] {
        if edited {
            self.remaining = self.frames;
        }
        self.target = target;
        if self.remaining == 0 {
            self.now = target;
        } else {
            for ((gain, step), to) in self.now.iter_mut().zip(&mut self.step).zip(target) {
                // A fixed fader may take over at exactly this target.
                *step = (to - *gain) / self.remaining as f32;
                *gain += *step;
            }
            self.remaining -= 1;
        }
        self.now
    }

    /// A route which can no longer read its source fades its last
    /// sample instead. It needs no scratch space on the source track.
    pub fn add_to(&mut self, last: [f32; 2], left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            if self.remaining == 0 {
                break;
            }
            self.remaining -= 1;
            self.now = if self.remaining == 0 {
                self.target
            } else {
                [0, 1].map(|i| self.now[i] + self.step[i])
            };
            *l += last[0] * self.now[0];
            *r += last[1] * self.now[1];
        }
    }

    pub fn value(&self) -> [f32; 2] {
        self.now
    }

    pub fn is_silent(&self) -> bool {
        self.remaining == 0 && self.now == [0.0; 2]
    }
}

/// Delays a stereo signal by a number of frames that can change.
pub(crate) struct DelayLine {
    /// A power of two, so that positions wrap with a mask. The memory is only
    /// touched, and therefore only there, once there is something to delay.
    frames: Box<[[f32; 2]]>,
    write: usize,
    /// `None` before the first block, which gets its delay without a fade.
    delay: Option<usize>,
    /// How many frames before `write` are real. The rest is old or never written.
    filled: usize,
}

impl DelayLine {
    const LENGTH: usize = 1 << 16;
    pub const MAX: usize = Self::LENGTH - MAX_BLOCK;

    pub fn new() -> Self {
        Self {
            frames: vec![[0.0; 2]; Self::LENGTH].into(),
            write: 0,
            delay: None,
            filled: 0,
        }
    }

    fn read(&self, back: usize) -> [f32; 2] {
        if back > self.filled {
            return [0.0; 2];
        }
        self.frames[self.write.wrapping_sub(back) % Self::LENGTH]
    }

    /// Store a block once even when several sends read at different delays.
    pub fn store(&mut self, needed: bool, left: &[f32], right: &[f32]) {
        if !needed {
            self.filled = 0;
            return;
        }
        for (i, (&l, &r)) in left.iter().zip(right).enumerate() {
            self.frames[(self.write + i) % Self::LENGTH] = [l, r];
        }
        self.write = (self.write + left.len()) % Self::LENGTH;
        self.filled = (self.filled + left.len()).min(Self::LENGTH);
    }

    /// Without a delay, what is in `left` and `right` is the sound: it can be more
    /// than what was stored.
    ///
    /// A newer history may hold the full signal for detectors. Older samples
    /// still come from this line.
    pub fn tap(
        &self,
        delay: usize,
        old_delay: usize,
        left: &mut [f32],
        right: &mut [f32],
        recent: Option<&Self>,
    ) {
        let frames = left.len();
        let per_frame = 1.0 / frames as f32;
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            let now = [*l, *r];
            let read = |delay| match delay {
                0 => now,
                _ => {
                    let back = frames - i + delay;
                    recent
                        .filter(|line| back <= line.filled)
                        .unwrap_or(self)
                        .read(back)
                }
            };
            let new = read(delay);
            (*l, *r) = (new[0], new[1]);
            if delay != old_delay {
                let old = read(old_delay);
                let mix = (i + 1) as f32 * per_frame;
                *l = old[0] + (new[0] - old[0]) * mix;
                *r = old[1] + (new[1] - old[1]) * mix;
            }
        }
    }

    /// When the delay has changed, the old one fades into the new one during this
    /// block.
    pub fn process(&mut self, delay: usize, left: &mut [f32], right: &mut [f32]) {
        let delay = delay.min(Self::MAX);
        let old = self.delay.replace(delay).unwrap_or(delay);
        let needed = delay != 0 || old != 0;
        self.store(needed, left, right);
        if needed {
            self.tap(delay, old, left, right, None);
        }
    }
}

/// What still sounds for a moment after a cut, rendered in advance.
pub(crate) struct Tail {
    frames: Box<[[f32; 2]]>,
    /// The next frame to play. All later ones count, up to the end.
    next: usize,
}

impl Tail {
    pub fn new(length: usize) -> Self {
        Self {
            frames: vec![[0.0; 2]; length].into(),
            next: length,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.next == self.frames.len()
    }

    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    /// Makes room for a new tail that starts now. The rest of an older one stays.
    pub fn restart(&mut self) {
        let rest = self.frames.len() - self.next;
        self.frames.copy_within(self.next.., 0);
        self.frames[rest..].fill([0.0; 2]);
        self.next = 0;
    }

    /// Adds a part of the tail, which starts at `from`, with some factor and
    /// fading out. Added to the [`ramp`] by which something new fades in, the fade
    /// is one.
    pub fn add(&mut self, from: usize, factor: f32, left: &[f32], right: &[f32]) {
        let length = self.frames.len() as i64;
        let frames = self.frames[from..].iter_mut().zip(left.iter().zip(right));
        for (i, (tail, (l, r))) in frames.enumerate() {
            let gain = factor * (1.0 - ramp((from + i) as i64, length));
            tail[0] += l * gain;
            tail[1] += r * gain;
        }
    }

    pub fn add_to(&mut self, left: &mut [f32], right: &mut [f32]) {
        let rest = &self.frames[self.next..];
        for ((l, r), tail) in left.iter_mut().zip(right).zip(rest) {
            *l += tail[0];
            *r += tail[1];
        }
        self.next += left.len().min(rest.len());
    }
}

/// Rises from near zero to one within `length` frames.
pub(crate) fn ramp(frame: i64, length: i64) -> f32 {
    ((frame + 1) as f32 / (length + 1) as f32).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_is_unchanged_and_the_power_stays_the_same() {
        assert_eq!(pan_gains(0.0), [1.0, 1.0]);
        for pan in [-1.0f32, -0.7, 0.001, 0.5, 1.0] {
            let [l, r] = pan_gains(pan);
            assert!((l * l + r * r - 2.0).abs() < 1e-5, "{pan}: {l} {r}");
            assert_eq!(l < r, pan > 0.0);
        }
        assert!(pan_gains(1.0)[0] < 1e-6);
        assert_eq!(pan_gains(-9.0), pan_gains(-1.0));
        assert_eq!(pan_gains(f32::NAN), [1.0, 1.0]);
    }

    #[test]
    fn a_fader_glides_the_same_way_for_any_block_size() {
        let run = |block: usize| {
            let mut fader = Fader::new(48_000.0);
            fader.jump([1.0, 1.0]);
            fader.glide([0.0, 0.5]);
            let (mut left, mut right) = ([1.0; 1_024], [1.0; 1_024]);
            for (l, r) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
                fader.apply(l, r);
            }
            (left, right)
        };
        let (left, right) = run(1_024);
        assert_eq!((left, right), run(7));
        assert!(
            left.windows(2)
                .all(|w| (-1e-4..0.002).contains(&(w[0] - w[1])))
        );
        assert_eq!((left[1_023], right[1_023]), (0.0, 0.5));
    }

    /// Puts a ramp of 1, 2, 3... through a delay line.
    fn delayed(delays: &[(usize, usize)]) -> Vec<f32> {
        let mut line = DelayLine::new();
        let mut next = 0.0;
        let mut out = Vec::new();
        for (delay, frames) in delays {
            let mut left: Vec<f32> = (0..*frames).map(|i| next + 1.0 + i as f32).collect();
            let mut right = left.clone();
            next += *frames as f32;
            line.process(*delay, &mut left, &mut right);
            assert_eq!(left, right);
            out.append(&mut left);
        }
        out
    }

    #[test]
    fn a_delay_is_exact_and_starts_with_silence() {
        let out = delayed(&[(10, 64), (10, 1), (10, 64)]);
        assert!(out[..10].iter().all(|s| *s == 0.0));
        assert!(
            out[10..]
                .iter()
                .enumerate()
                .all(|(i, s)| *s == (i + 1) as f32)
        );
        // Right up to the longest one.
        let blocks = [(DelayLine::MAX, MAX_BLOCK); 130];
        let out = delayed(&blocks);
        assert_eq!(out[DelayLine::MAX - 1..][..2], [0.0, 1.0]);
        assert_eq!(out.last(), Some(&((out.len() - DelayLine::MAX) as f32)));
    }

    #[test]
    fn a_new_delay_fades_in_and_never_repeats_old_sound() {
        let out = delayed(&[(10, 100), (20, 100), (20, 1), (0, 100), (0, 100), (5, 50)]);
        assert_eq!(out[100], 91.0 - 0.1);
        assert_eq!(out[199], 180.0);
        assert_eq!(out[200], 181.0);
        assert_eq!(out[300], 301.0);
        // Nothing was written while there was no delay.
        assert!(
            out[401..406].windows(2).all(|w| w[1] < w[0]),
            "{:?}",
            &out[401..]
        );
    }

    #[test]
    fn tails_add_up() {
        let mut tail = Tail::new(4);
        assert!(tail.is_empty());
        tail.restart();
        // Fades by 0.8, 0.6, 0.4, 0.2.
        tail.add(0, 1.0, &[1.0; 2], &[2.0; 2]);
        tail.add(2, 1.0, &[1.0; 2], &[2.0; 2]);
        let (mut l, mut r) = ([0.0; 3], [0.0; 3]);
        tail.add_to(&mut l, &mut r);
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(close(&l, &[0.8, 0.6, 0.4]) && close(&r, &[1.6, 1.2, 0.8]));
        tail.restart();
        tail.add(0, -1.0, &[1.0; 4], &[0.0; 4]);
        let (mut l, mut r) = ([0.0; 5], [0.0; 5]);
        tail.add_to(&mut l, &mut r);
        assert!(close(&l, &[-0.6, -0.6, -0.4, -0.2, 0.0]));
        assert!(close(&r, &[0.4, 0.0, 0.0, 0.0, 0.0]));
        assert!(tail.is_empty());
    }
}

//! Parts for devices that work out their controls once in 64 frames.

use std::array::from_fn;

/// The controls of a device move on a grid of this many frames, and the sound is worked out in
/// parts of any length between two of its lines. Nothing that feeds back may be shorter.
pub(super) const CELL: usize = 64;

/// The index of each frame in its cell. A gliding control is a straight line over the whole
/// cell, worked out from this. So no bit depends on where the callback cuts.
pub(super) static STEPS: [f32; CELL] = {
    let mut steps = [0.; CELL];
    let mut i = 0;
    while i < CELL {
        steps[i] = i as f32;
        i += 1;
    }
    steps
};

/// A straight line over one cell.
#[derive(Clone, Copy, Default)]
pub(super) struct Slope {
    pub from: f32,
    pub step: f32,
}

impl Slope {
    pub fn new(from: f64, to: f64) -> Self {
        Self {
            from: from as f32,
            step: ((to - from) / CELL as f64) as f32,
        }
    }

    #[inline(always)]
    pub fn at(&self, step: f32) -> f32 {
        self.from + self.step * step
    }
}

/// Controls that go to a new value in a straight line.
pub(super) struct Glide<const N: usize> {
    /// Where they are at the beginning of the cell, and how far they go in each frame of it.
    pub now: [f32; N],
    pub step: [f32; N],
    pub is_moving: bool,
    start: [f32; N],
    end: [f32; N],
    /// Cells so far, and all of them.
    done: usize,
    cells: usize,
}

impl<const N: usize> Default for Glide<N> {
    fn default() -> Self {
        Self {
            now: [0.; N],
            step: [0.; N],
            is_moving: false,
            start: [0.; N],
            end: [0.; N],
            done: 0,
            cells: 0,
        }
    }
}

impl<const N: usize> Glide<N> {
    /// Before the cell from which it counts.
    pub fn set(&mut self, end: [f32; N], cells: usize) {
        if cells != 0 && end == self.end {
            return;
        }
        self.start = self.next();
        (self.end, self.done, self.cells) = (end, 0, cells);
    }

    pub fn finish(&mut self) {
        (self.done, self.cells) = (0, 0);
    }

    pub fn is_done(&self) -> bool {
        self.done >= self.cells
    }

    /// Where the next cell begins.
    fn next(&self) -> [f32; N] {
        if self.is_done() {
            return self.end;
        }
        let share = self.done as f32 / self.cells as f32;
        from_fn(|i| self.start[i] + (self.end[i] - self.start[i]) * share)
    }

    pub fn begin_cell(&mut self) {
        self.is_moving = !self.is_done();
        if self.is_moving {
            self.now = self.next();
            self.done += 1;
            let next = self.next();
            self.step = from_fn(|i| (next[i] - self.now[i]) / CELL as f32);
        } else {
            self.now = self.end;
            self.step = [0.; N];
        }
    }

    #[inline(always)]
    pub fn at(&self, i: usize, step: f32) -> f32 {
        self.now[i] + self.step[i] * step
    }
}

/// The last samples of one line.
pub(super) struct Ring(Box<[f32]>);

impl Ring {
    /// Readings may be `longest` samples old.
    pub fn new(longest: f64) -> Self {
        let len = longest.ceil() as usize + CELL + 4;
        let mut ring = vec![0.; len.next_power_of_two()];
        // Linux gives out memory when it is first written, and that takes its time. It shall not
        // happen on the audio thread.
        std::hint::black_box(&mut ring).fill(0.);
        Self(ring.into_boxed_slice())
    }

    #[inline(always)]
    pub fn put(&mut self, clock: usize, from: &[f32]) {
        let at = clock & (self.0.len() - 1);
        let first = (self.0.len() - at).min(from.len());
        self.0[at..at + first].copy_from_slice(&from[..first]);
        self.0[..from.len() - first].copy_from_slice(&from[first..]);
    }

    /// What was put `time` samples before `clock`, and what followed. `age` says how many
    /// samples before `clock` are there. Older ones are out of date and count as silence, so
    /// to forget them all costs nothing.
    #[inline(always)]
    pub fn get(&self, clock: usize, time: usize, age: usize, to: &mut [f32]) {
        let at = clock.wrapping_sub(time) & (self.0.len() - 1);
        let first = (self.0.len() - at).min(to.len());
        let (a, b) = to.split_at_mut(first);
        a.copy_from_slice(&self.0[at..at + a.len()]);
        b.copy_from_slice(&self.0[..b.len()]);
        if time > age {
            let old = (time - age).min(to.len());
            to[..old].fill(0.);
        }
    }

    /// Adds what `get` reads.
    #[inline(always)]
    pub fn add(&self, clock: usize, time: usize, age: usize, gain: f32, to: &mut [f32]) {
        let old = time.saturating_sub(age).min(to.len());
        let to = &mut to[old..];
        let at = (clock + old).wrapping_sub(time) & (self.0.len() - 1);
        let first = (self.0.len() - at).min(to.len());
        let (a, b) = to.split_at_mut(first);
        for (y, x) in a.iter_mut().zip(&self.0[at..]) {
            *y += gain * x;
        }
        for (y, x) in b.iter_mut().zip(&self.0[..]) {
            *y += gain * x;
        }
    }

    /// Every second sample from frame `start` on. Those before frame `since` count as silence.
    #[inline(always)]
    pub fn octave(&self, start: isize, since: usize, to: &mut [f32]) {
        for (t, y) in to.iter_mut().enumerate() {
            let at = start + 2 * t as isize;
            *y = match at >= since as isize {
                true => self.0[at as usize & (self.0.len() - 1)],
                false => 0.,
            };
        }
    }
}

//! Straight lines within a cell. They are asked by the index of a frame, so no bit depends on
//! where the callback cuts a cell.

/// The settings of the device move on a grid of this many frames.
pub(super) const CELL: usize = 64;

/// One of them in the song.
#[derive(Clone, Copy)]
pub(super) struct Cell {
    /// Less than the others have, if the song jumped into it.
    pub frames: usize,
    /// Its place in the song in seconds. While the song stands, the time goes on.
    pub from: f64,
    pub to: f64,
    /// The song starts here, or it was somewhere else before.
    pub is_elsewhere: bool,
}

/// What one number does within a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Slope {
    pub from: f64,
    pub step: f64,
}

impl Slope {
    pub fn new(from: f64, to: f64, frames: usize) -> Self {
        Self {
            from,
            step: (to - from) / frames as f64,
        }
    }

    pub fn still(at: f64) -> Self {
        Self { from: at, step: 0. }
    }

    #[inline(always)]
    pub fn at(self, frame: f64) -> f64 {
        self.from + self.step * frame
    }
}

/// From 0 to 1 without a corner at the ends. Under a deep tone, the corners of a straight line
/// are heard as two clicks.
#[inline(always)]
pub(super) fn smooth(t: f64) -> f64 {
    t * t * (3. - 2. * t)
}

/// Knobs that go to a new value together and arrive at the end of a cell.
pub(super) struct Glide<const N: usize> {
    /// The frames that they take, whole cells.
    way: usize,
    pub slopes: [Slope; N],
    pub is_moving: bool,
    now: [f64; N],
    goal: [f64; N],
    /// Frames until the goal, from the next cell on.
    left: usize,
}

impl<const N: usize> Glide<N> {
    pub fn new(way: usize) -> Self {
        Self {
            way,
            slopes: [Slope::default(); N],
            is_moving: false,
            now: [0.; N],
            goal: [0.; N],
            left: 0,
        }
    }

    /// Counts from the next cell. With `at_once`, that begins there.
    pub fn set(&mut self, goal: [f64; N], at_once: bool) {
        if at_once {
            (self.goal, self.now, self.left) = (goal, goal, 0);
        } else if goal != self.goal {
            (self.goal, self.left) = (goal, self.way);
        }
    }

    /// At the end of this cell.
    pub fn now(&self) -> [f64; N] {
        self.now
    }

    pub fn is_still(&self) -> bool {
        self.left == 0
    }

    pub fn begin_cell(&mut self, frames: usize) {
        self.is_moving = self.left != 0;
        let from = self.now;
        if self.left <= frames {
            self.now = self.goal;
        } else {
            let share = frames as f64 / self.left as f64;
            self.now = std::array::from_fn(|i| from[i] + (self.goal[i] - from[i]) * share);
        }
        self.left = self.left.saturating_sub(frames);
        self.slopes = std::array::from_fn(|i| Slope::new(from[i], self.now[i], frames));
    }
}

//! What was played, both sides of it, and the ways to read it again.

/// Below this, −300 dB, there is no useful tail left to go around again. Smaller numbers would
/// make a processor slow.
const SILENCE: f64 = 1e-15;

pub(super) struct Line {
    frames: Box<[[f32; 2]]>,
    next: usize,
    /// So many of the last frames count. To forget the others costs nothing, and 18 seconds
    /// would be much too much to clear on the audio thread.
    valid: usize,
    /// So many of the last frames are silent.
    silent: usize,
}

impl Line {
    pub fn new(frames: f64) -> Self {
        let frames = frames.ceil() as usize;
        Self {
            frames: vec![[0.; 2]; frames].into_boxed_slice(),
            next: 0,
            valid: 0,
            silent: frames,
        }
    }

    pub fn forget(&mut self) {
        self.valid = 0;
        self.silent = self.frames.len();
    }

    pub fn is_empty(&self) -> bool {
        self.silent == self.frames.len()
    }

    /// Whether the last so many frames hold a sound.
    pub fn sounds_within(&self, frames: f64) -> bool {
        (self.silent as f64) < frames.min(self.frames.len() as f64)
    }

    #[inline(always)]
    pub fn put(&mut self, x: [f64; 2]) {
        let x = x.map(|x| if x.abs() > SILENCE { x as f32 } else { 0. });
        self.frames[self.next] = x;
        self.next += 1;
        if self.next == self.frames.len() {
            self.next = 0;
        }
        self.valid = (self.valid + 1).min(self.frames.len());
        self.silent = if x == [0.; 2] {
            (self.silent + 1).min(self.frames.len())
        } else {
            0
        };
    }

    /// The last frame is 1 old.
    #[inline(always)]
    pub fn at(&self, age: usize, side: usize) -> f64 {
        if age > self.valid {
            return 0.;
        }
        let index = if self.next >= age {
            self.next - age
        } else {
            self.next + self.frames.len() - age
        };
        self.frames[index][side].into()
    }

    /// Between two frames, through four points (Lagrange). `age` is at least 2.
    #[inline(always)]
    pub fn between(&self, age: f64, side: usize) -> f64 {
        let whole = age as usize;
        let t = age - whole as f64;
        if t == 0. {
            return self.at(whole, side);
        }
        let oldest = whole + 2;
        // Nearly always all four lie side by side.
        let first = (self.next.checked_sub(oldest)).filter(|_| oldest <= self.valid);
        let near = first.and_then(|first| self.frames[first..].first_chunk::<4>());
        let [d, c, b, a] = match near {
            Some(near) => near.map(|frame| f64::from(frame[side])),
            None => [oldest, whole + 1, whole, whole - 1].map(|age| self.at(age, side)),
        };
        let curved = (2. - t) * (a - 2. * b + c) + (1. + t) * (b - 2. * c + d);
        b + t * (c - b) + t * (t - 1.) * (1. / 6.) * curved
    }
}

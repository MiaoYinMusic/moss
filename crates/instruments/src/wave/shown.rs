//! What a window can see of a player: atomics that are written once in a block, but only while
//! somebody looks.

pub use super::envelope::Stage;
use super::parameters::TARGETS;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

/// The newest note that sounds, or what its sources do after the last one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Where each of [`TARGETS`] stands with everything that moves it, from 0 to 1 in the
    /// travel of its knob.
    pub moved: [f32; TARGETS.len()],
    pub envelopes: [Passing; 3],
    /// How much of its cycle each LFO has behind it, from 0 to 1.
    pub lfos: [f32; 4],
    /// The level that the shape Random has in this cycle of each LFO, from 0 to 1.
    pub random: [f32; 4],
    /// How many semitones it is above C3 while it glides and bends. The filter follows it.
    pub up: f32,
    /// How many notes sound.
    pub voices: usize,
    /// A bit for the key of each of them.
    pub keys: u128,
}

/// Where an envelope is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passing {
    pub stage: Stage,
    /// How much of the stage is over, from 0 to 1.
    pub way: f32,
    pub level: f32,
}

#[derive(Default)]
pub struct Shown {
    is_asked: AtomicBool,
    /// Whether the rest is new.
    is_there: AtomicBool,
    moved: Numbers<{ TARGETS.len() }>,
    stages: [AtomicU32; 3],
    ways: Numbers<3>,
    levels: Numbers<3>,
    lfos: Numbers<4>,
    random: Numbers<4>,
    up: Numbers<1>,
    voices: AtomicU32,
    keys: [AtomicU64; 2],
}

impl Shown {
    /// Asks for one more second. The first time nothing is there yet.
    pub fn read(&self) -> Option<View> {
        self.is_asked.store(true, Relaxed);
        // What is read before this may be older.
        if !self.is_there.load(Acquire) {
            return None;
        }
        let [ways, levels] = [&self.ways, &self.levels].map(Numbers::read);
        Some(View {
            moved: self.moved.read(),
            envelopes: std::array::from_fn(|i| Passing {
                stage: Stage::ALL[self.stages[i].load(Relaxed) as usize],
                way: ways[i],
                level: levels[i],
            }),
            lfos: self.lfos.read(),
            random: self.random.read(),
            up: self.up.read()[0],
            voices: self.voices.load(Relaxed) as usize,
            keys: (self.keys.iter())
                .fold(0, |all, half| all << 64 | u128::from(half.load(Relaxed))),
        })
    }

    /// Whether somebody has asked since the last time.
    pub fn is_asked(&self) -> bool {
        self.is_asked.swap(false, Relaxed)
    }

    pub fn write(&self, view: &View) {
        self.moved.write(&view.moved);
        for (cell, envelope) in self.stages.iter().zip(&view.envelopes) {
            cell.store(envelope.stage as u32, Relaxed);
        }
        self.ways
            .write(&view.envelopes.map(|envelope| envelope.way));
        (self.levels).write(&view.envelopes.map(|envelope| envelope.level));
        self.lfos.write(&view.lfos);
        self.random.write(&view.random);
        self.up.write(&[view.up]);
        self.voices.store(view.voices as u32, Relaxed);
        for (half, shift) in self.keys.iter().zip([64, 0]) {
            half.store((view.keys >> shift) as u64, Relaxed);
        }
        self.is_there.store(true, Release);
    }

    /// The next one who looks shall not see what is old: nobody has looked for a while, or nothing
    /// is written for some time.
    pub fn end(&self) {
        self.is_there.store(false, Relaxed);
    }
}

pub(crate) struct Numbers<const N: usize>([AtomicU32; N]);

impl<const N: usize> Default for Numbers<N> {
    fn default() -> Self {
        Self([const { AtomicU32::new(0) }; N])
    }
}

impl<const N: usize> Numbers<N> {
    pub(crate) fn read(&self) -> [f32; N] {
        self.0.each_ref().map(|x| f32::from_bits(x.load(Relaxed)))
    }
    pub(crate) fn write(&self, numbers: &[f32; N]) {
        for (cell, x) in self.0.iter().zip(numbers) {
            cell.store(x.to_bits(), Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// The numbers and the word that they are there come from another thread.
    #[test]
    fn the_first_answer_is_whole() {
        let passing = Passing {
            stage: Stage::Over,
            way: 1.,
            level: 1.,
        };
        let view = View {
            moved: [1.; _],
            envelopes: [passing; 3],
            lfos: [1.; 4],
            random: [1.; 4],
            up: 1.,
            voices: 1,
            keys: !0,
        };
        for _ in 0..3000 {
            let shown = Shown::default();
            let first = thread::scope(|scope| {
                scope.spawn(|| shown.write(&view));
                loop {
                    if let Some(first) = shown.read() {
                        break first;
                    }
                }
            });
            assert_eq!(first, view);
        }
    }
}

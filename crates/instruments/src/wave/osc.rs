//! One oscillator of one voice: up to 16 unison voices that read a wave table at twice the
//! rate of the song.

use super::{
    step::{Lane, STEP},
    tables::{Table, size},
};

pub const UNISON: usize = 16;

/// How the way through a cycle is bent before the table is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warp {
    Off,
    Bend,
    Sync,
    Mirror,
    Fold,
    PulseWidth,
    Fm,
}

impl Warp {
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Bend,
        Self::Sync,
        Self::Mirror,
        Self::Fold,
        Self::PulseWidth,
        Self::Fm,
    ];
    /// Songs hold the places in this list, so it only grows at its end.
    pub const NAMES: [&str; 7] = ["Off", "Bend", "Sync", "Mirror", "Fold", "Pulse Width", "FM"];
}

/// What an oscillator does in a step. `position`, `amount` and `other_position` are where it
/// arrives at the end, in a straight line. The rest counts from the start of the step, and a
/// new `table` or `warp` fades in.
///
/// A phase has 2^32 parts, and an increment is how many of them pass in a sample at twice the
/// rate.
#[derive(Clone, Copy)]
pub struct Aim {
    pub table: &'static Table,
    pub warp: Warp,
    /// In frames, from 0 to 63.
    pub position: f32,
    /// From -1 to 1.
    pub amount: f32,
    /// For each unison voice.
    pub increment: [u32; UNISON],
    /// How much of each unison voice goes to a side. Level and Pan are not in it: they need a
    /// ramp, and the voice has it.
    pub left: [f32; UNISON],
    pub right: [f32; UNISON],
    /// The other oscillator, which FM hears before its warp and also when it is off. It begins
    /// in the same phases.
    pub other_table: &'static Table,
    pub other_position: f32,
    pub other_increment: [u32; UNISON],
}

/// Room to work in. One is enough for all voices, because they take turns.
#[derive(Default)]
pub struct Room;

pub struct Oscillator {
    count: usize,
    phase: [u32; UNISON],
    aim: Aim,
}

impl Oscillator {
    /// A new note with a unison voice for each of these phases. It stands still at `aim` until
    /// the next step, also when it begins in the middle of one.
    pub fn new(phases: &[u32], aim: Aim) -> Self {
        let mut phase = [0; UNISON];
        phase[..phases.len()].copy_from_slice(phases);
        Self {
            count: phases.len(),
            phase,
            aim,
        }
    }

    /// Before each further step.
    pub fn next(&mut self, aim: Aim) {
        self.aim = aim;
    }

    /// Writes the next `n` samples of a step, of which `done` are over. A step may come in
    /// any number of pieces.
    // Step 4 brings levels, warps, ramps and fades. Until then the first frame is read, with a
    // straight line between two samples.
    pub fn render(
        &mut self,
        done: usize,
        n: usize,
        _room: &mut Room,
        left: &mut Lane,
        right: &mut Lane,
    ) {
        debug_assert!(done + n <= STEP);
        let cycle = self.aim.table.cycle(0, 0);
        let shift = 32 - size(0).trailing_zeros();
        for (left, right) in left.iter_mut().zip(right).take(n) {
            (*left, *right) = (0., 0.);
            for u in 0..self.count {
                let phase = self.phase[u];
                let at = (phase >> shift) as usize + 1;
                let between = (phase << (32 - shift)) as f32 / 4294967296.;
                let wave = cycle[at] + (cycle[at + 1] - cycle[at]) * between;
                *left += wave * self.aim.left[u];
                *right += wave * self.aim.right[u];
                self.phase[u] = phase.wrapping_add(self.aim.increment[u]);
            }
        }
    }
}

#[cfg(test)]
mod tests;

//! The processor may finish an entire render between two main-thread ticks.
//! A ring could lose the very last value when it fills, so keep one mailbox
//! for every parameter that has played.

use std::collections::HashMap;
use std::sync::atomic::{
    AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use crate::MAX_PARAMETERS;

const EMPTY: u64 = f32::NAN.to_bits() as u64;

pub struct Playback {
    used: AtomicUsize,
    slots: Box<[(AtomicU32, AtomicU64)]>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            used: AtomicUsize::default(),
            slots: (0..MAX_PARAMETERS)
                .map(|_| (AtomicU32::default(), AtomicU64::new(EMPTY)))
                .collect(),
        }
    }
}

impl Playback {
    /// Single writer. The processor reserves the map before processing and
    /// never removes entries, so insertion cannot grow or rehash it.
    pub fn played(&self, indices: &mut HashMap<u32, usize>, id: u32, value: f64, state: u32) {
        let index = if let Some(&index) = indices.get(&id) {
            index
        } else {
            let index = indices.len();
            if index >= MAX_PARAMETERS {
                return;
            }
            indices.insert(id, index);
            self.slots[index].0.store(id, Relaxed);
            self.used.store(index + 1, Release);
            index
        };
        // Engine events have f32 precision. Pack the state number with the
        // value so a preset load cannot give an older value a new generation.
        let word = (u64::from(state) << 32) | u64::from((value as f32).to_bits());
        self.slots[index].1.store(word, Release);
    }

    pub fn collect(&self, state: u32, pending: &mut HashMap<u32, f64>) {
        for (id, value) in &self.slots[..self.used.load(Acquire)] {
            if value.load(Relaxed) == EMPTY {
                continue;
            }
            let word = value.swap(EMPTY, Acquire);
            if (word >> 32) as u32 == state {
                pending.insert(id.load(Relaxed), f64::from(f32::from_bits(word as u32)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_render_can_fill_every_slot_and_keep_updating_them() {
        let playback = Playback::default();
        let mut indices = HashMap::with_capacity(MAX_PARAMETERS);
        for value in [0.0, 0.25, 0.5] {
            for id in 0..MAX_PARAMETERS as u32 {
                playback.played(&mut indices, id, value, 3);
            }
        }
        let mut pending = HashMap::new();
        playback.collect(3, &mut pending);
        assert_eq!(pending.len(), MAX_PARAMETERS);
        assert!(pending.values().all(|&value| value == 0.5));
        pending.clear();
        playback.played(&mut indices, 2, 0.75, 3);
        playback.played(&mut indices, 1, 1.0, 4);
        playback.collect(4, &mut pending);
        assert_eq!(pending, HashMap::from([(1, 1.0)]));
    }
}

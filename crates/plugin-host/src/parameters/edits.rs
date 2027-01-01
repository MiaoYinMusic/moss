//! Parameter edits on their way from the plugin's editor to the audio thread.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rtrb::Producer;
use vst3::Steinberg::Vst::{ParamID, ParamValue};

/// A parameter edit in the ring to the audio thread.
#[derive(Clone, Copy, Debug)]
pub struct Edit {
    pub id: ParamID,
    pub value: ParamValue,
    generation: u32,
    pub from_app: bool,
}

/// Edits that are not in the ring yet, at most one per parameter.
///
/// Keeping only the newest value bounds the memory when nothing drains the
/// ring, for example because there is no audio device.
#[derive(Default)]
pub struct PendingEdits {
    /// Only the main thread accesses the map. The processor reads the generation.
    newest: Mutex<BTreeMap<ParamID, ParamValue>>,
    generation: AtomicU32,
    /// The server handles one app request at a time.
    app: AtomicU32,
}

const WAITING: u32 = 1;
const REFUSED: u32 = 2;

impl PendingEdits {
    pub fn waiting(&self) -> bool {
        self.app.load(Ordering::Acquire) == WAITING
    }

    pub fn finish(&self, accepted: bool) {
        self.app
            .store(if accepted { 0 } else { REFUSED }, Ordering::Release);
    }

    pub fn take_refusal(&self) -> bool {
        self.app
            .compare_exchange(REFUSED, 0, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    pub fn app_edit(&self, id: u32, value: f64) -> Edit {
        self.newest().remove(&id);
        self.app.store(WAITING, Ordering::Release);
        Edit {
            id,
            value,
            generation: self.generation.load(Ordering::Relaxed),
            from_app: true,
        }
    }

    pub fn record(&self, id: ParamID, value: ParamValue) {
        self.newest().insert(id, value);
    }

    /// Main thread. Moves edits into the ring until it is full. The others stay
    /// and can still be replaced by newer values.
    pub fn send(&self, ring: &mut Producer<Edit>) {
        let generation = self.generation.load(Ordering::Relaxed);
        let mut newest = self.newest();
        while !ring.is_full()
            && let Some((id, value)) = newest.pop_first()
        {
            let edit = Edit {
                id,
                value,
                generation,
                from_app: false,
            };
            // Cannot fail, only this function pushes.
            let _ = ring.push(edit);
        }
    }

    /// Main thread. Forgets all edits made so far, including those in the ring.
    /// Otherwise they would be applied on top of a newly loaded state.
    pub fn discard(&self) {
        let mut newest = self.newest();
        newest.clear();
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Audio thread. Whether `edit` was made after the last
    /// [`discard`](Self::discard).
    pub fn is_current(&self, edit: &Edit) -> bool {
        edit.generation == self.generation.load(Ordering::Relaxed)
    }

    fn newest(&self) -> MutexGuard<'_, BTreeMap<ParamID, ParamValue>> {
        self.newest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::{Consumer, RingBuffer};

    fn drain(ring: &mut Consumer<Edit>) -> Vec<(ParamID, ParamValue)> {
        std::iter::from_fn(|| ring.pop().ok())
            .map(|edit| (edit.id, edit.value))
            .collect()
    }

    #[test]
    fn only_the_newest_value_is_sent() {
        let (mut producer, mut consumer) = RingBuffer::new(8);
        let edits = PendingEdits::default();
        for (id, value) in [(1, 0.1), (2, 0.2), (1, 0.3)] {
            edits.record(id, value);
        }
        edits.send(&mut producer);
        assert_eq!(drain(&mut consumer), [(1, 0.3), (2, 0.2)]);
        edits.send(&mut producer);
        assert_eq!(drain(&mut consumer), []);
    }

    #[test]
    fn a_full_ring_loses_no_parameter() {
        let (mut producer, mut consumer) = RingBuffer::new(2);
        let edits = PendingEdits::default();
        for round in 0..100 {
            for id in 0..4 {
                edits.record(id, f64::from(round));
            }
            edits.send(&mut producer);
        }
        assert_eq!(edits.newest().len(), 4, "bounded by the parameter count");

        let mut applied = BTreeMap::new();
        for _ in 0..3 {
            applied.extend(drain(&mut consumer));
            edits.send(&mut producer);
        }
        assert!(applied.into_iter().eq((0..4).map(|id| (id, 99.0))));
    }

    #[test]
    fn discarding_reaches_into_the_ring() {
        let (mut producer, mut consumer) = RingBuffer::new(8);
        let edits = PendingEdits::default();
        edits.record(1, 0.1);
        edits.send(&mut producer);
        edits.record(2, 0.2);
        edits.discard();
        edits.record(3, 0.3);
        edits.send(&mut producer);

        assert!(!edits.is_current(&consumer.pop().unwrap()));
        let edit = consumer.pop().unwrap();
        assert!(edits.is_current(&edit));
        assert_eq!(edit.id, 3);
        assert!(consumer.is_empty());
    }
}

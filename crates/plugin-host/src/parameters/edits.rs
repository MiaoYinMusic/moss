//! Parameter edits on their way from the plugin's editor to the audio thread.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rtrb::Producer;
use vst3::Steinberg::Vst::{ParamID, ParamValue};

/// New edits applied per block. The rest waits for the next block.
pub(crate) const MAX_EDITS: usize = 256;
/// Keep room for a second batch without losing the first if a call refuses it.
pub(crate) const MAX_PENDING_EDITS: usize = 2 * MAX_EDITS;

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
    native_revision: AtomicU32,
    /// Native edits of the current generation in the ring or at the processor.
    submitted: AtomicU32,
    /// State loads and calls that deliver queued edits take turns.
    state_or_edits: AtomicBool,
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
        self.native_revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Notices a new turn even when there is no room to send it to the processor.
    pub fn native_revision(&self) -> u32 {
        self.native_revision.load(Ordering::Relaxed)
    }

    pub fn has_pending_native(&self) -> bool {
        self.submitted.load(Ordering::Acquire) != 0 || !self.newest().is_empty()
    }

    pub fn finish_native(&self, count: usize) {
        if count != 0 {
            self.submitted.fetch_sub(count as u32, Ordering::Release);
        }
    }

    pub fn try_begin_state_or_edits(&self) -> bool {
        self.state_or_edits
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    pub fn end_state_or_edits(&self) {
        self.state_or_edits.store(false, Ordering::Release);
    }

    /// Main thread. Sends only as many native edits as the processor can retain.
    /// Unsent values can still be replaced by newer ones.
    pub fn send(&self, ring: &mut Producer<Edit>) {
        let generation = self.generation.load(Ordering::Relaxed);
        let room = MAX_PENDING_EDITS - self.submitted.load(Ordering::Relaxed) as usize;
        let mut newest = self.newest();
        for _ in 0..room {
            if ring.is_full() {
                break;
            }
            let Some((id, value)) = newest.pop_first() else {
                break;
            };
            let edit = Edit {
                id,
                value,
                generation,
                from_app: false,
            };
            // Count it before publishing it to the processor.
            self.submitted.fetch_add(1, Ordering::Relaxed);
            let _ = ring.push(edit);
        }
    }

    /// Main thread, while no edits are being applied. Forgets edits in the ring too.
    /// Otherwise they would be applied on top of a newly loaded state.
    pub fn discard(&self) {
        let mut newest = self.newest();
        newest.clear();
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.submitted.store(0, Ordering::Relaxed);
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

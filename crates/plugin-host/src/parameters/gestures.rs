//! Callbacks can come from any thread, including inside process(). A second
//! instance in shared memory takes the events from the child to the app.

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

use crate::parameters::normalized;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParameterEdit {
    Touched(u32),
    Moved(u32, f64),
    Released(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedEdit {
    /// Nanoseconds on the same clock as moss_audio_engine::host_time().
    pub host_nanos: u64,
    pub edit: ParameterEdit,
}

fn now() -> u64 {
    nanos_of(moss_audio_engine::host_time())
}

/// Of the unit of `mach_absolute_time`.
#[cfg(target_os = "macos")]
#[expect(
    deprecated,
    reason = "same timebase as the engine's private nanos_from_host"
)]
pub(crate) fn nanos_of(ticks: u64) -> u64 {
    let mut base = libc::mach_timebase_info { numer: 1, denom: 1 };
    // SAFETY: the pointer is to a local.
    unsafe { libc::mach_timebase_info(&mut base) };
    (u128::from(ticks) * u128::from(base.numer) / u128::from(base.denom.max(1))) as u64
}

/// On Linux and Windows, host time is in nanoseconds already.
#[cfg(not(target_os = "macos"))]
pub(crate) fn nanos_of(ticks: u64) -> u64 {
    ticks
}

/// Enough for a plugin that sets more than a thousand knobs at once.
const CAPACITY: usize = 4096;
const INTERVAL: u64 = 10_000_000;

#[derive(Default)]
#[repr(C)]
struct Slot {
    ready: AtomicU32,
    kind: AtomicU32,
    id: AtomicU32,
    value: AtomicU64,
    time: AtomicU64,
}

#[repr(C)]
pub struct EditQueue {
    read: AtomicU32,
    written: AtomicU32,
    slots: [Slot; CAPACITY],
}

impl Default for EditQueue {
    fn default() -> Self {
        Self {
            read: AtomicU32::default(),
            written: AtomicU32::default(),
            slots: std::array::from_fn(|_| Slot::default()),
        }
    }
}

impl EditQueue {
    pub fn record(&self, edit: ParameterEdit) {
        self.push(TimedEdit {
            host_nanos: now(),
            edit,
        });
    }

    /// Reserve before writing. A slow writer holds up the reader, never the
    /// audio thread. Give up on a full queue or sustained contention.
    pub fn push(&self, event: TimedEdit) -> bool {
        for _ in 0..CAPACITY {
            let end = self.written.load(Acquire);
            let count = end.wrapping_sub(self.read.load(Acquire));
            if count != 0
                && let ParameterEdit::Moved(id, value) = event.edit
            {
                let last = &self.slots[end.wrapping_sub(1) as usize % CAPACITY];
                // Claim the slot just as the reader would. Never merge over
                // another parameter or a gesture boundary.
                if last.ready.swap(0, Acquire) == 1 {
                    let merge = self.written.load(Acquire) == end
                        && last.kind.load(Relaxed) == 2
                        && last.id.load(Relaxed) == id
                        // Comparing only neighbours would collapse a whole fast turn.
                        && event.host_nanos / INTERVAL == last.time.load(Relaxed) / INTERVAL;
                    if merge {
                        last.value.store(value.to_bits(), Relaxed);
                        last.time.store(event.host_nanos, Relaxed);
                    }
                    last.ready.store(1, Release);
                    if merge {
                        return true;
                    }
                }
            }
            if count >= CAPACITY as u32 {
                return false;
            }
            if self
                .written
                .compare_exchange(end, end.wrapping_add(1), Relaxed, Relaxed)
                .is_err()
            {
                continue;
            }
            let slot = &self.slots[end as usize % CAPACITY];
            let (kind, id, value) = match event.edit {
                ParameterEdit::Touched(id) => (1, id, 0.0),
                ParameterEdit::Moved(id, value) => (2, id, value),
                ParameterEdit::Released(id) => (3, id, 0.0),
            };
            slot.kind.store(kind, Relaxed);
            slot.id.store(id, Relaxed);
            slot.value.store(value.to_bits(), Relaxed);
            slot.time.store(event.host_nanos, Relaxed);
            slot.ready.store(1, Release);
            return true;
        }
        false
    }

    /// Single consumer. No lengths, tags or values in the mapping are trusted.
    pub fn take(&self) -> Vec<TimedEdit> {
        let mut read = self.read.load(Relaxed);
        let end = self.written.load(Acquire);
        let count = end.wrapping_sub(read);
        let mut events = Vec::new();
        if count > CAPACITY as u32 {
            self.read.store(end, Release);
            return events;
        }
        for _ in 0..count {
            let slot = &self.slots[read as usize % CAPACITY];
            if slot.ready.swap(0, Acquire) != 1 {
                break;
            }
            let host_nanos = slot.time.load(Relaxed);
            let id = slot.id.load(Relaxed);
            let edit = match slot.kind.load(Relaxed) {
                1 => Some(ParameterEdit::Touched(id)),
                2 => normalized(f64::from_bits(slot.value.load(Relaxed)))
                    .map(|v| ParameterEdit::Moved(id, v)),
                3 => Some(ParameterEdit::Released(id)),
                _ => None,
            };
            if let Some(edit) = edit {
                events.push(TimedEdit { host_nanos, edit });
            }
            read = read.wrapping_add(1);
            self.read.store(read, Release);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ParameterEdit::*;

    #[test]
    fn merges_without_crossing_gesture_boundaries_at_wraparound() {
        let queue = EditQueue::default();
        queue.read.store(u32::MAX - 1, Relaxed);
        queue.written.store(u32::MAX - 1, Relaxed);
        let push = |host_nanos, edit| assert!(queue.push(TimedEdit { host_nanos, edit }));
        push(0, Touched(2));
        for time in 1..=5000 {
            push(time, Moved(2, time as f64 / 5000.0));
        }
        push(5001, Released(2));
        push(5002, Moved(2, 0.5));
        push(5003, Moved(3, 0.75));
        push(5004, Moved(2, 0.25));
        let events = queue.take();
        assert_eq!(events[1].host_nanos, 5000);
        assert!(events.iter().map(|event| event.edit).eq([
            Touched(2),
            Moved(2, 1.0),
            Released(2),
            Moved(2, 0.5),
            Moved(3, 0.75),
            Moved(2, 0.25)
        ]));
    }

    #[test]
    fn a_fast_continuous_turn_keeps_moves_across_intervals() {
        let queue = EditQueue::default();
        for i in 0..=20 {
            assert!(queue.push(TimedEdit {
                host_nanos: i * INTERVAL / 2,
                edit: Moved(7, i as f64 / 20.0),
            }));
        }
        let edits = queue.take();
        assert_eq!(edits.len(), 11);
        assert_eq!(edits.last().unwrap().edit, Moved(7, 1.0));
        assert!(edits[0].host_nanos < INTERVAL);
    }

    #[test]
    fn concurrent_sources_keep_their_order() {
        let queue = EditQueue::default();
        std::thread::scope(|scope| {
            for id in 0..4 {
                let queue = &queue;
                scope.spawn(move || {
                    for _ in 0..32 {
                        queue.record(Touched(id));
                        queue.record(Moved(id, 0.5));
                        queue.record(Released(id));
                    }
                });
            }
        });
        let edits = queue.take();
        for id in 0..4 {
            let wanted = [Touched(id), Moved(id, 0.5), Released(id)];
            assert!(
                edits
                    .iter()
                    .map(|e| e.edit)
                    .filter(|e| wanted.contains(e))
                    .eq(wanted.into_iter().cycle().take(3 * 32))
            );
        }
    }

    #[test]
    fn rejects_damaged_messages_and_limits_work() {
        let queue = EditQueue::default();
        queue.written.store(u32::MAX, Relaxed);
        assert!(queue.take().is_empty());
        queue.record(Moved(1, f64::NAN));
        queue.record(Touched(2));
        queue.slots[0].kind.store(99, Relaxed);
        assert!(queue.take().is_empty());
        for _ in 0..CAPACITY {
            queue.record(Touched(1));
        }
        queue.record(Touched(2));
        assert_eq!(queue.take().len(), CAPACITY);
    }
}

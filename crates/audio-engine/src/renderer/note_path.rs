//! The notes of a strip on their way from device to device.
//!
//! The sound comes to an effect as late as the devices in front of it are. So the
//! notes wait as long here, and an effect hears them with the sound that belongs to
//! them. A change of the latency neither loses nor repeats any.

use crate::processor::{MAX_EVENTS, NoteEvent, NoteKind};

/// How many notes and controllers can wait on a strip. The memory is only touched
/// once an effect listens.
const LENGTH: usize = 1 << 13;
// A block adds those of the track and of every device.
const _: () = assert!(LENGTH > MAX_EVENTS * (super::track::MAX_SLOTS + 1));

/// Who has sent the notes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Source {
    /// `None` is the track itself.
    pub slot: Option<u8>,
    /// Changes when somebody else takes over, who knows nothing of the keys that are
    /// down.
    pub generation: u32,
}

#[derive(Clone, Copy)]
struct Waiting {
    /// On the clock that never jumps.
    at: i64,
    slot: Option<u8>,
    event: NoteEvent,
}

/// What the next effect on the strip hears.
struct Current {
    source: Source,
    /// Its first event in this block.
    first: u64,
    /// By how much the sound that belongs to its notes is late.
    time: usize,
}

pub(crate) struct NotePath {
    /// A ring. Number `n` is at `n % LENGTH`.
    events: Vec<Waiting>,
    written: u64,
    block: i64,
    current: Option<Current>,
}

/// How far an effect has heard.
#[derive(Default)]
pub(crate) struct Listener {
    source: Option<Source>,
    next: u64,
}

impl NotePath {
    pub fn new() -> Self {
        Self {
            events: Vec::with_capacity(LENGTH),
            written: 0,
            block: 0,
            current: None,
        }
    }

    /// Before the block that starts at this frame. Nobody has sent anything.
    pub fn begin(&mut self, block: i64) {
        self.block = block;
        self.current = None;
    }

    /// From here on, the effects hear these notes and no others.
    pub fn send(&mut self, source: Source, time: usize, notes: &[NoteEvent]) {
        self.current = Some(Current {
            source,
            first: self.written,
            time,
        });
        for &event in notes.iter().take(MAX_EVENTS) {
            if matches!(event.kind, NoteKind::Parameter { .. }) {
                continue;
            }
            let waiting = Waiting {
                at: self.block + i64::from(event.offset),
                slot: source.slot,
                event,
            };
            if self.events.len() < LENGTH {
                self.events.push(waiting);
            } else {
                self.events[self.written as usize % LENGTH] = waiting;
            }
            self.written += 1;
        }
    }

    /// Adds what `listener` hears in this block to `heard`. The sound comes to it
    /// `time` frames late. Returns whether it has to let go of its keys first,
    /// because their ends will not come.
    #[must_use]
    pub fn hear(
        &self,
        listener: &mut Listener,
        time: usize,
        frames: usize,
        heard: &mut Vec<NoteEvent>,
    ) -> bool {
        let Some(current) = &self.current else {
            return listener.source.take().is_some();
        };
        let mut lost = false;
        if listener.source != Some(current.source) {
            lost = listener.source.replace(current.source).is_some();
            listener.next = current.first;
        } else if self.written - listener.next > LENGTH as u64 {
            lost = true;
            listener.next = current.first;
        }
        let late = time.saturating_sub(current.time) as i64;
        while listener.next < self.written {
            let waiting = &self.events[listener.next as usize % LENGTH];
            if waiting.slot == current.source.slot {
                let offset = waiting.at + late - self.block;
                if offset >= frames as i64 || heard.len() == MAX_EVENTS {
                    break;
                }
                heard.push(NoteEvent {
                    // Too late after the latency has become shorter.
                    offset: offset.max(0) as u32,
                    ..waiting.event
                });
            }
            listener.next += 1;
        }
        lost
    }
}

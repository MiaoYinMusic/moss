//! Playing a track live: from the MIDI thread to the audio thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::*};

use crate::devices::host_clock::nanos_from_host;
use crate::engine::playback_plan::TrackKey;
use crate::engine::playhead::{Heard, Playhead};
use crate::processor::{NoteEvent, NoteKind};
use crate::renderer::midi_performance::MAX_LIVE;

/// Events that can wait for the next callback. A power of two.
const CAPACITY: usize = 1024;

/// Plays the live tracks. Make as many as needed with [`Clone`], for example one
/// for CoreMIDI's thread and one for a keyboard on the screen.
///
/// Nothing here locks, allocates or waits.
#[derive(Clone)]
pub struct LiveInput {
    queue: Arc<LiveQueue>,
    playhead: Arc<Playhead>,
}

impl LiveInput {
    pub(crate) fn new(queue: Arc<LiveQueue>, playhead: Arc<Playhead>) -> Self {
        Self { queue, playhead }
    }

    /// Plays an event on the tracks chosen with
    /// [`Engine::set_live_tracks`](crate::Engine::set_live_tracks), also while
    /// playback is stopped.
    ///
    /// `host_time` is when it happened, as CoreMIDI says it and
    /// [`host_time`](crate::host_time) returns it. It is heard a fixed time
    /// later, so that the rhythm stays as it was played. `key` is 0 for
    /// controllers. Returns `false` if audio has stopped taking events and the
    /// queue is full.
    pub fn push(&self, host_time: u64, kind: NoteKind, key: u8) -> bool {
        self.queue.push(nanos_from_host(host_time), kind, key)
    }

    /// The musical position that was heard at `host_time`, in ticks, also right
    /// after the cycle has jumped back. Before anything was heard, it is zero.
    pub fn tick_at(&self, host_time: u64) -> f64 {
        self.heard_at(host_time).map_or(0.0, |heard| heard.tick)
    }

    /// The same, with the lap of the cycle and whether anything was playing.
    /// `None` for times before audio has started, or more than a few seconds ago.
    pub fn heard_at(&self, host_time: u64) -> Option<Heard> {
        self.playhead.at(nanos_from_host(host_time))
    }
}

/// Route changes can overtake a key waiting for its sample. Keep the old
/// destinations until all such keys have played. Only the main thread builds
/// and drops these lists. Several changes between two events cost one entry.
#[derive(Clone, Default)]
pub(crate) struct Destinations(Vec<(u64, Arc<[TrackKey]>)>);

impl Destinations {
    pub fn change(&mut self, queue: &LiveQueue, tracks: &[TrackKey]) {
        let first = queue.next();
        let oldest = queue.oldest.load(Acquire);
        let expired = self
            .0
            .partition_point(|(at, _)| *at <= oldest)
            .saturating_sub(1);
        self.0.drain(..expired);
        if self.0.last().is_some_and(|(at, _)| *at == first) {
            self.0.pop();
        }
        let mut tracks = tracks.to_vec();
        tracks.sort_unstable();
        tracks.dedup();
        self.0.push((first, tracks.into()));
    }

    pub fn current(&self, key: TrackKey) -> bool {
        self.0
            .last()
            .is_some_and(|(_, tracks)| tracks.binary_search(&key).is_ok())
    }

    pub fn since(&self) -> u64 {
        self.0.last().map_or(0, |(at, _)| *at)
    }

    pub fn received(&self, key: TrackKey, number: u64) -> bool {
        let end = self.0.partition_point(|(at, _)| *at <= number);
        self.0[..end]
            .last()
            .is_some_and(|(_, tracks)| tracks.binary_search(&key).is_ok())
    }
}

/// A bounded queue for many writers and one reader, after Dmitry Vyukov. Each slot
/// has a number that says whose turn it is.
pub(crate) struct LiveQueue {
    slots: [Slot; CAPACITY],
    tail: AtomicU64,
    head: AtomicU64,
    /// Includes events already waiting in the reader for their sample.
    oldest: AtomicU64,
    /// If a release was lost, silence everything preceding that release.
    overflow: AtomicU64,
}

#[derive(Default)]
struct Slot {
    /// `n` when the slot waits for event `n`, `n + 1` when that is there.
    turn: AtomicU64,
    nanos: AtomicU64,
    event: AtomicU64,
}

impl Default for LiveQueue {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|n| Slot {
                turn: AtomicU64::new(n as u64),
                ..Slot::default()
            }),
            tail: AtomicU64::new(0),
            head: AtomicU64::new(0),
            oldest: AtomicU64::new(0),
            overflow: AtomicU64::new(0),
        }
    }
}

impl LiveQueue {
    pub fn next(&self) -> u64 {
        self.tail.load(Acquire)
    }

    pub fn push(&self, nanos: u64, kind: NoteKind, key: u8) -> bool {
        if let NoteKind::Parameter { .. } = kind {
            return false;
        }
        let mut n = self.tail.load(Relaxed);
        let slot = loop {
            let slot = &self.slots[n as usize % CAPACITY];
            let turn = slot.turn.load(Acquire);
            if turn < n {
                if !matches!(kind, NoteKind::On { .. }) {
                    self.overflow.fetch_max(n, Release);
                }
                return false;
            }
            if turn == n {
                match self.tail.compare_exchange_weak(n, n + 1, Relaxed, Relaxed) {
                    Ok(_) => break slot,
                    Err(tail) => n = tail,
                }
            } else {
                // Another writer was faster.
                n = self.tail.load(Relaxed);
            }
        };
        slot.nanos.store(nanos, Relaxed);
        slot.event.store(pack(kind, key), Relaxed);
        slot.turn.store(n + 1, Release);
        true
    }

    /// Only the audio thread may call this.
    fn pop(&self) -> Option<(u64, NoteKind, u8)> {
        let n = self.head.load(Relaxed);
        let slot = &self.slots[n as usize % CAPACITY];
        if slot.turn.load(Acquire) != n + 1 {
            return None;
        }
        let nanos = slot.nanos.load(Relaxed);
        let (kind, key) = unpack(slot.event.load(Relaxed));
        slot.turn.store(n + CAPACITY as u64, Release);
        self.head.store(n + 1, Relaxed);
        Some((nanos, kind, key))
    }
}

/// Puts an event into one word: the value, a tag, the controller and the key.
fn pack(kind: NoteKind, key: u8) -> u64 {
    let (tag, controller, value) = match kind {
        // Nobody plays a parameter: `push` has kept it out.
        NoteKind::Off | NoteKind::Parameter { .. } => (0, 0, 0.0),
        NoteKind::On { velocity } => (1, 0, velocity),
        NoteKind::Control { controller, value } => (2, controller, value),
        NoteKind::PitchBend(value) => (3, 0, value),
        NoteKind::Pressure(value) => (4, 0, value),
    };
    u64::from(value.to_bits()) << 32 | tag << 16 | u64::from(controller) << 8 | u64::from(key & 127)
}

fn unpack(event: u64) -> (NoteKind, u8) {
    let value = f32::from_bits((event >> 32) as u32);
    let kind = match event >> 16 & 0xff {
        1 => NoteKind::On { velocity: value },
        2 => NoteKind::Control {
            controller: (event >> 8) as u8,
            value,
        },
        3 => NoteKind::PitchBend(value),
        4 => NoteKind::Pressure(value),
        _ => NoteKind::Off,
    };
    (kind, event as u8)
}

/// Extra time, for events that are stamped just before a callback but arrive just
/// after it, and for callbacks that start a bit early.
const MARGIN: u64 = 1_000_000;
/// How long the delay must have been longer than necessary before it shrinks.
const REVIEW: u64 = 5_000_000_000;
/// A timestamp can be nonsense, right after the device has changed for example.
const LONGEST: u64 = 500_000_000;
/// A key that was pressed longer ago, while there was no audio, is not struck any
/// more when audio comes back.
const FORGOTTEN: u64 = 500_000_000;

/// The time from playing a key until it is heard.
///
/// An event that just misses a callback is heard with the next one, at its
/// beginning at the earliest. So the shortest delay that all events can have is
/// the length of a callback, plus the time from the start of a callback until its
/// first frame is heard.
#[derive(Default)]
struct SteadyDelay {
    nanos: u64,
    /// The longest one that was needed since `since`.
    needed: u64,
    since: u64,
}

impl SteadyDelay {
    fn update(&mut self, now: u64, needed: u64) {
        let needed = needed.min(LONGEST);
        self.needed = self.needed.max(needed);
        if needed > self.nanos {
            self.nanos = needed + MARGIN;
        } else if now.saturating_sub(self.since) > REVIEW {
            if self.needed + 3 * MARGIN < self.nanos {
                self.nanos = self.needed + MARGIN;
            }
            (self.needed, self.since) = (0, now);
        }
    }
}

#[derive(Clone, Copy)]
struct Pending {
    number: u64,
    nanos: u64,
    kind: NoteKind,
    key: u8,
}

/// The audio thread's end: finds the frame for each event.
pub(crate) struct LiveReader {
    queue: Arc<LiveQueue>,
    delay: SteadyDelay,
    /// In the order of arrival. The capacity never changes.
    pending: Vec<Pending>,
    block: [NoteEvent; MAX_LIVE],
    numbers: [u64; MAX_LIVE],
    next: u64,
}

impl LiveReader {
    pub fn new(queue: Arc<LiveQueue>) -> Self {
        Self {
            queue,
            delay: SteadyDelay::default(),
            pending: Vec::with_capacity(CAPACITY),
            numbers: [0; MAX_LIVE],
            next: 0,
            block: [NoteEvent {
                offset: 0,
                key: 0,
                kind: NoteKind::Off,
            }; MAX_LIVE],
        }
    }

    pub fn next(&self) -> u64 {
        self.queue.next()
    }

    pub fn overflow(&self) -> u64 {
        self.queue.overflow.load(Acquire)
    }

    /// At the start of a callback at `now`, whose first frame is heard at
    /// `heard_at` and which lasts `length`. All in nanoseconds.
    pub fn receive(&mut self, now: u64, heard_at: u64, length: u64, until: u64) {
        let until_heard = heard_at.saturating_sub(now);
        self.delay.update(now, until_heard + length);
        while self.next < until
            && self.pending.len() < CAPACITY
            && let Some((nanos, kind, key)) = self.queue.pop()
        {
            let number = self.next;
            self.next += 1;
            if matches!(kind, NoteKind::On { .. }) && now.saturating_sub(nanos) > FORGOTTEN {
                continue;
            }
            // Nothing can have happened in the future.
            let nanos = nanos.min(now);
            self.pending.push(Pending {
                number,
                nanos,
                kind,
                key,
            });
        }
    }

    /// The output may be another one from now on, so its delay is found out again.
    pub fn forget_delay(&mut self) {
        self.delay = SteadyDelay::default();
    }

    /// The events for a block of `frames` frames, which begins `from` frames after
    /// `heard_at`.
    pub fn take(
        &mut self,
        heard_at: u64,
        sample_rate: f64,
        from: usize,
        frames: usize,
    ) -> (&[NoteEvent], &[u64]) {
        let mut count = 0;
        let (block, delay) = (&mut self.block, self.delay.nanos);
        self.pending.retain(|event| {
            let heard = (event.nanos + delay) as i64 - heard_at as i64;
            let frame = (heard as f64 * 1e-9 * sample_rate).round() - from as f64;
            if frame >= frames as f64 || count == MAX_LIVE {
                return true;
            }
            self.numbers[count] = event.number;
            block[count] = NoteEvent {
                // Negative numbers become zero: better late than never.
                offset: frame as u32,
                key: event.key,
                kind: event.kind,
            };
            count += 1;
            false
        });
        if count > 0 {
            let oldest = self.pending.first().map_or(self.next, |p| p.number);
            self.queue.oldest.store(oldest, Release);
        }
        (&self.block[..count], &self.numbers[..count])
    }

    pub fn delay_nanos(&self) -> u64 {
        self.delay.nanos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: NoteKind = NoteKind::On { velocity: 0.5 };
    const MS: u64 = 1_000_000;

    #[test]
    fn events_survive_the_queue() {
        let queue = LiveQueue::default();
        let events = [
            (ON, 127),
            (NoteKind::Off, 0),
            (
                NoteKind::Control {
                    controller: 64,
                    value: 1.0,
                },
                0,
            ),
            (NoteKind::PitchBend(-0.25), 0),
            (NoteKind::Pressure(0.1), 0),
        ];
        for round in 0..1_000 {
            for (kind, key) in events {
                assert!(queue.push(round, kind, key));
            }
            for (kind, key) in events {
                assert_eq!(queue.pop(), Some((round, kind, key)));
            }
            assert_eq!(queue.pop(), None);
        }
        let pushed = (0..2 * CAPACITY).filter(|_| queue.push(0, ON, 0)).count();
        assert_eq!(pushed, CAPACITY);
        assert!(queue.pop().is_some() && queue.push(0, ON, 0) && !queue.push(0, ON, 0));
    }

    #[test]
    fn several_threads_can_write() {
        let queue = LiveQueue::default();
        const EACH: u64 = 20_000;
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        std::thread::scope(|scope| {
            for key in 0..4 {
                let queue = &queue;
                scope.spawn(move || {
                    for n in 0..EACH {
                        while !queue.push(n, ON, key) {
                            assert!(std::time::Instant::now() < end, "queue stayed full");
                            std::thread::yield_now();
                        }
                    }
                });
            }
            // Each thread's events stay in order, and none gets lost.
            let mut next = [0; 4];
            while next != [EACH; 4] {
                assert!(
                    std::time::Instant::now() < end,
                    "missing events after {next:?}"
                );
                if let Some((nanos, _, key)) = queue.pop() {
                    assert_eq!(nanos, next[usize::from(key)]);
                    next[usize::from(key)] += 1;
                }
            }
        });
    }

    #[test]
    fn a_rhythm_survives_callbacks_that_come_at_odd_times() {
        let queue = Arc::new(LiveQueue::default());
        let mut reader = LiveReader::new(queue.clone());
        // Blocks of 10 ms at 1 kHz, heard 15 ms after the callback should start.
        // The callback starts up to 4 ms late, but never on time after the first.
        let mut heard = Vec::new();
        let mut played = Vec::new();
        for n in 0..200u64 {
            let start = 1_000 * MS + n * 10 * MS;
            let late = if n == 0 { 0 } else { (n * 7) % 5 * MS };
            let now = start + late;
            // One key between this callback and the one before.
            let key_at = now - 3 * MS;
            played.push(key_at);
            queue.push(key_at, ON, 60);
            reader.receive(now, start + 15 * MS, 10 * MS, queue.next());
            for event in reader.take(start + 15 * MS, 1_000.0, 0, 10).0 {
                heard.push(start + 15 * MS + u64::from(event.offset) * MS);
            }
        }
        let delays: Vec<_> = heard.iter().zip(&played).map(|(h, p)| h - p).collect();
        assert!(heard.len() >= 197);
        // The shortest possible, 25 ms, and the margin.
        assert!(delays.iter().all(|delay| *delay == 26 * MS), "{delays:?}");
        assert_eq!(reader.delay_nanos(), 26 * MS);
    }

    #[test]
    fn the_delay_shrinks_after_a_smaller_buffer_was_chosen() {
        let mut delay = SteadyDelay::default();
        delay.update(0, 40 * MS);
        for n in 0..700 {
            delay.update(n * 10 * MS, 10 * MS);
        }
        assert_eq!(delay.nanos, 41 * MS);
        for n in 700..1_200 {
            delay.update(n * 10 * MS, 10 * MS);
        }
        assert_eq!(delay.nanos, 11 * MS);
    }
}

//! What a plugin sends from its note output, on the way to the devices behind it.

use moss_audio_engine::{MAX_EVENTS, NoteEvent, NoteKind};

/// The events of one block, as the plugin sends them. Allocates only in
/// [`new`](Self::new).
pub(crate) struct SentNotes {
    events: Vec<NoteEvent>,
    /// See [`keep`](Self::keep).
    kept: Vec<NoteEvent>,
}

impl SentNotes {
    pub fn new() -> Self {
        // The one that does not fit any more says that there were too many.
        Self {
            events: Vec::with_capacity(MAX_EVENTS + 1),
            kept: Vec::with_capacity(MAX_EVENTS + 1),
        }
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// What is there now stays, even if the plugin has to make the rest once more.
    pub fn keep(&mut self) {
        self.kept.clone_from(&self.events);
    }

    /// Forgets what came after [`keep`](Self::keep).
    pub fn back_to_kept(&mut self) {
        self.events.clone_from(&self.kept);
    }

    /// Returns `false` if there are too many.
    pub fn push(&mut self, event: NoteEvent) -> bool {
        if self.events.len() > MAX_EVENTS {
            return false;
        }
        // Not every plugin keeps the order of time.
        let place = self.events.partition_point(|e| e.offset <= event.offset);
        self.events.insert(place, event);
        self.events.len() <= MAX_EVENTS
    }

    pub fn as_slice(&self) -> &[NoteEvent] {
        &self.events
    }
}

/// Keys that can be down, the pedal and the pitch wheel.
const RELEASES: usize = 128 + 2;

/// What the devices behind the plugin were told, on the app's side. A key that is
/// down there gets its end in any case.
pub(crate) struct NoteOutput {
    events: Vec<NoteEvent>,
    down: u128,
    pedal: bool,
    bend: bool,
    has_lost: bool,
}

impl Default for NoteOutput {
    fn default() -> Self {
        Self {
            events: Vec::with_capacity(MAX_EVENTS),
            down: 0,
            pedal: false,
            bend: false,
            has_lost: false,
        }
    }
}

impl NoteOutput {
    pub fn events(&self) -> &[NoteEvent] {
        &self.events
    }

    /// Before the next block.
    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// Nobody hears it any more, and whoever does later starts anew.
    pub fn forget(&mut self) {
        self.clear();
        (self.down, self.pedal, self.bend) = (0, false, false);
    }

    /// Adds the events of a block. `is_complete` says whether the plugin has sent no
    /// others.
    pub fn add(&mut self, events: impl Iterator<Item = NoteEvent>, is_complete: bool) {
        self.has_lost = !is_complete;
        for event in events {
            // A broken plugin could have sent them in any order.
            let last = self.events.last().map_or(0, |event| event.offset);
            let offset = event.offset.max(last);
            self.add_one(NoteEvent { offset, ..event });
        }
        if self.has_lost {
            // Perhaps the end of a note was among them.
            self.release();
        }
    }

    fn add_one(&mut self, event: NoteEvent) {
        let bit = 1u128 << (event.key & 127);
        let is_down = self.down & bit != 0;
        match event.kind {
            NoteKind::Off => {
                if is_down {
                    self.down &= !bit;
                    self.events.push(event);
                }
                return;
            }
            NoteKind::Control {
                controller: 120 | 123,
                ..
            } => self.end_notes(event.offset),
            NoteKind::Parameter { .. } => return,
            _ => {}
        }
        // Two, because the key may have to come up first.
        if self.events.len() + 2 > MAX_EVENTS - RELEASES {
            self.has_lost = true;
            return;
        }
        match event.kind {
            NoteKind::On { .. } => {
                if is_down {
                    let kind = NoteKind::Off;
                    self.events.push(NoteEvent { kind, ..event });
                }
                self.down |= bit;
            }
            NoteKind::Control {
                controller: 64,
                value,
            } => self.pedal = value > 0.0,
            NoteKind::PitchBend(value) => self.bend = value != 0.0,
            _ => {}
        }
        self.events.push(event);
    }

    /// Ends everything that still sounds, because the plugin will not.
    pub fn release(&mut self) {
        let offset = self.events.last().map_or(0, |event| event.offset);
        self.end_notes(offset);
        let ends = [
            (&mut self.pedal, {
                let (controller, value) = (64, 0.0);
                NoteKind::Control { controller, value }
            }),
            (&mut self.bend, NoteKind::PitchBend(0.0)),
        ];
        for (is_on, kind) in ends {
            if std::mem::take(is_on) {
                self.events.push(NoteEvent {
                    offset,
                    key: 0,
                    kind,
                });
            }
        }
    }

    fn end_notes(&mut self, offset: u32) {
        let down = std::mem::take(&mut self.down);
        for key in (0..128).filter(|key| down & (1 << key) != 0) {
            self.events.push(NoteEvent {
                offset,
                key,
                kind: NoteKind::Off,
            });
        }
    }
}

/// A number for an event, because the app must not believe that what comes from the
/// plugin process is a valid [`NoteEvent`].
pub(crate) fn encode(event: &NoteEvent) -> u64 {
    let (status, key, value) = match event.kind {
        NoteKind::On { velocity } => (0x90u8, event.key, velocity),
        NoteKind::Off => (0x80, event.key, 0.0),
        NoteKind::Control { controller, value } => (0xb0, controller, value),
        NoteKind::Pressure(value) => (0xd0, 0, value),
        NoteKind::PitchBend(value) => (0xe0, 0, value),
        NoteKind::Parameter { .. } => (0, 0, 0.0),
    };
    (u64::from(event.offset as u16) << 48)
        | (u64::from(status) << 40)
        | (u64::from(key) << 32)
        | u64::from(value.to_bits())
}

/// `None` if it is no event that a plugin may send in a block of so many frames.
pub(crate) fn decode(word: u64, frames: usize) -> Option<NoteEvent> {
    let offset = (word >> 48) as u32;
    let (status, key) = ((word >> 40) as u8, (word >> 32) as u8);
    let value = f32::from_bits(word as u32);
    if offset as usize >= frames || key > 127 || !value.is_finite() {
        return None;
    }
    let positive = value.clamp(0.0, 1.0);
    let (key, kind) = match status {
        0x90 => (key, NoteKind::On { velocity: positive }),
        0x80 => (key, NoteKind::Off),
        0xb0 => {
            let (controller, value) = (key, positive);
            (0, NoteKind::Control { controller, value })
        }
        0xd0 => (0, NoteKind::Pressure(positive)),
        0xe0 => (0, NoteKind::PitchBend(value.clamp(-1.0, 1.0))),
        _ => return None,
    };
    Some(NoteEvent { offset, key, kind })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: NoteKind = NoteKind::On { velocity: 0.5 };

    fn event(offset: u32, key: u8, kind: NoteKind) -> NoteEvent {
        NoteEvent { offset, key, kind }
    }

    fn control(offset: u32, controller: u8, value: f32) -> NoteEvent {
        event(offset, 0, NoteKind::Control { controller, value })
    }

    #[test]
    fn events_come_through_as_numbers_and_nonsense_does_not() {
        for event in [
            event(511, 127, ON),
            event(0, 0, NoteKind::Off),
            control(3, 127, 1.0),
            event(7, 0, NoteKind::Pressure(0.25)),
            event(8, 0, NoteKind::PitchBend(-1.0)),
        ] {
            assert_eq!(decode(encode(&event), 512), Some(event));
            assert_eq!(decode(encode(&event), event.offset as usize), None);
        }
        assert_eq!(
            decode(
                encode(&event(0, 0, NoteKind::Parameter { id: 1, value: 1.0 })),
                1
            ),
            None
        );
        assert_eq!(decode(encode(&event(0, 200, ON)), 1), None);
        let bad = NoteKind::On { velocity: f32::NAN };
        assert_eq!(decode(encode(&event(0, 1, bad)), 1), None);
        assert_eq!(decode(u64::MAX >> 16, 512), None);
    }

    #[test]
    fn a_plugin_may_send_its_events_in_any_order_but_not_too_many() {
        let mut sent = SentNotes::new();
        for offset in [5, 2, 5, 0] {
            assert!(sent.push(event(offset, offset as u8, ON)));
        }
        let offsets: Vec<_> = sent.as_slice().iter().map(|e| e.offset).collect();
        assert_eq!(offsets, [0, 2, 5, 5]);
        let pushed = (0..2 * MAX_EVENTS).filter(|_| sent.push(event(9, 1, ON)));
        assert_eq!(pushed.count(), MAX_EVENTS - 4);
        assert_eq!(sent.as_slice().len(), MAX_EVENTS + 1);
    }

    #[test]
    fn a_retry_forgets_only_what_the_failed_one_sent() {
        use crate::vst3::processor::tests::ALLOCATIONS;

        let mut sent = SentNotes::new();
        let before = ALLOCATIONS.get();
        let first = event(7, 60, ON);
        let scheduled = event(20, 61, ON);
        sent.push(first);
        sent.push(scheduled);
        sent.keep();
        for _ in 0..2 {
            sent.push(event(10, 60, NoteKind::Off));
            sent.push(event(30, 62, ON));
            sent.back_to_kept();
            assert_eq!(sent.as_slice(), [first, scheduled]);
        }
        assert_eq!(ALLOCATIONS.get(), before);
    }

    #[test]
    fn every_key_that_was_pressed_ends_once() {
        let mut output = NoteOutput::default();
        let sent = [
            event(1, 60, NoteKind::Off),
            event(2, 60, ON),
            event(3, 60, ON),
            event(1, 61, ON),
        ];
        output.add(sent.into_iter(), true);
        assert_eq!(
            output.events(),
            [
                event(2, 60, ON),
                event(3, 60, NoteKind::Off),
                event(3, 60, ON),
                event(3, 61, ON)
            ]
        );
        output.clear();
        output.add([control(4, 123, 0.0)].into_iter(), true);
        assert_eq!(
            output.events(),
            [
                event(4, 60, NoteKind::Off),
                event(4, 61, NoteKind::Off),
                control(4, 123, 0.0)
            ]
        );
        output.clear();
        output.release();
        assert!(output.events().is_empty());

        let wheel = event(0, 0, NoteKind::PitchBend(0.5));
        output.add(
            [wheel, control(0, 64, 1.0), event(6, 9, ON)].into_iter(),
            true,
        );
        output.clear();
        output.release();
        output.release();
        let centre = event(0, 0, NoteKind::PitchBend(0.0));
        let ends = [event(0, 9, NoteKind::Off), control(0, 64, 0.0), centre];
        assert_eq!(output.events(), ends);
    }

    #[test]
    fn a_flood_ends_all_notes_and_fits_into_a_block() {
        let mut output = NoteOutput::default();
        let chord = (0..128).map(|key| event(0, key, ON));
        output.add(chord.chain([control(0, 64, 1.0)]), true);
        output.clear();
        // Each strike needs a release first.
        let flood = (0..MAX_EVENTS).map(|i| event(1, (i % 128) as u8, ON));
        output.add(flood, true);
        assert!(output.events().len() <= MAX_EVENTS);
        assert_eq!((output.down, output.pedal), (0, false));
        // The same if the plugin itself had no room.
        output.clear();
        output.add([event(5, 3, ON)].into_iter(), false);
        assert_eq!(
            output.events(),
            [event(5, 3, ON), event(5, 3, NoteKind::Off)]
        );
    }
}

//! The way of a plugin's processor into the engine and out again.
//!
//! An effect that moves keeps its plugin, its window and its settings. So the
//! engine only borrows the processors.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use moss_audio_engine::{
    AudioProcessor, Engine, MAX_EVENTS, NoteEvent, NoteKind, TrackKey, Transport,
};
use moss_project_model::{Device, TrackId};

use crate::state::key_of;

/// A bypass fades within 5 ms. Taking an effect out is abrupt, so it is bypassed
/// for this long before.
const FADE: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::sounds) struct ProcessorSlot {
    pub track: TrackId,
    /// 0 is the instrument.
    pub index: usize,
}

/// Where the processor is.
pub(in crate::sounds) enum ProcessorConnection {
    /// Not loaded yet, or closed.
    Nowhere,
    /// It waits here for its place.
    Waiting(Box<dyn AudioProcessor>),
    Playing {
        place: ProcessorSlot,
        back: Return,
        bypassed: bool,
    },
    /// Bypassed, and taken out soon.
    Fading(ProcessorSlot, Return, Instant),
    /// The audio thread sends it back.
    Returning(Return),
}

type Return = mpsc::Receiver<Box<dyn AudioProcessor>>;

impl ProcessorConnection {
    pub fn place(&self) -> Option<ProcessorSlot> {
        match self {
            Self::Playing { place, .. } | Self::Fading(place, ..) => Some(*place),
            _ => None,
        }
    }

    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Playing { .. })
    }

    /// Keep the processor in its place or take a step towards its return.
    pub fn leave_if_needed(
        &mut self,
        wanted: Option<ProcessorSlot>,
        engine: &mut Engine,
        now: Instant,
    ) {
        *self = match std::mem::replace(self, Self::Nowhere) {
            Self::Playing { place, back, .. } if wanted != Some(place) => {
                engine.set_bypass(key_of(place.track), place.index, true);
                Self::Fading(place, back, now)
            }
            // A quick undo put it back before we detached it. The bypass
            // pass later in this tick will restore the user's setting.
            Self::Fading(place, back, _) if wanted == Some(place) => Self::Playing {
                place,
                back,
                bypassed: true,
            },
            Self::Fading(place, back, since) if now >= since + FADE => {
                engine.set_processor(key_of(place.track), place.index, None);
                Self::Returning(back)
            }
            Self::Returning(back) => match back.try_recv() {
                Ok(processor) => Self::Waiting(processor),
                Err(mpsc::TryRecvError::Empty) => Self::Returning(back),
                Err(mpsc::TryRecvError::Disconnected) => Self::Nowhere,
            },
            other => other,
        };
    }

    /// Lends the processor to the engine, if it is here. The place must be free.
    pub fn take(&mut self, place: ProcessorSlot, engine: &mut Engine, midi: Midi) {
        *self = match std::mem::replace(self, Self::Nowhere) {
            Self::Waiting(processor) => {
                let (owner, back) = mpsc::channel();
                let lent = Lent {
                    processor: Some(processor),
                    owner: Some(owner),
                    midi,
                };
                // The bypass belongs to the place. The one before has left it on.
                engine.set_bypass(key_of(place.track), place.index, false);
                engine.set_processor(key_of(place.track), place.index, Some(Box::new(lent)));
                Self::Playing {
                    place,
                    back,
                    bypassed: false,
                }
            }
            other => other,
        };
    }

    pub fn bypass(&mut self, on: bool, engine: &mut Engine) {
        if let Self::Playing {
            place, bypassed, ..
        } = self
            && *bypassed != on
        {
            *bypassed = on;
            engine.set_bypass(key_of(place.track), place.index, on);
        }
    }
}

// Engine slots after the instrument receive only their own parameter
// events. Music effects also need the notes sent to the instrument, on
// the same strip and in the same block. Each offline ensemble is separate.
#[derive(Default)]
pub(in crate::sounds) struct MidiTracks(BTreeMap<TrackKey, Weak<Notes>>);

impl MidiTracks {
    pub fn connect(&mut self, track: TrackKey, device: &Device) -> Midi {
        let instrument = device.is_instrument();
        let hears_notes = matches!(device.plugin_key(),
            Some(moss_project_model::PluginKey::AudioUnit(class)) if &class[..4] == b"aumf");
        if !instrument && !hears_notes {
            return Midi::None;
        }
        self.0.retain(|_, bus| bus.strong_count() != 0);
        let weak = self.0.entry(track).or_default();
        let bus = weak.upgrade().unwrap_or_else(|| {
            let bus = Arc::new(Notes {
                sample: AtomicI64::new(-1),
                count: AtomicUsize::default(),
                events: (0..MAX_EVENTS).map(|_| AtomicU64::default()).collect(),
            });
            *weak = Arc::downgrade(&bus);
            bus
        });
        if instrument {
            Midi::Send(bus)
        } else {
            Midi::Receive(bus, Vec::with_capacity(MAX_EVENTS))
        }
    }
}

pub(in crate::sounds) struct Notes {
    sample: AtomicI64,
    count: AtomicUsize,
    events: Box<[AtomicU64]>,
}

pub(in crate::sounds) enum Midi {
    None,
    Send(Arc<Notes>),
    Receive(Arc<Notes>, Vec<NoteEvent>),
}

impl Midi {
    pub fn offline(self, processor: Box<dyn AudioProcessor>) -> Box<dyn AudioProcessor> {
        if matches!(self, Self::None) {
            return processor;
        }
        Box::new(Lent {
            processor: Some(processor),
            owner: None,
            midi: self,
        })
    }

    fn events<'a>(&'a mut self, t: &Transport, notes: &'a [NoteEvent]) -> &'a [NoteEvent] {
        // The engine calls these slots serially on one thread. Atomics let
        // the handles move independently without sharing mutable references.
        match self {
            Self::None => notes,
            Self::Send(bus) => {
                if Arc::strong_count(bus) > 1 {
                    let mut n = 0;
                    for note in notes.iter().take(MAX_EVENTS) {
                        let (status, key, value) = match note.kind {
                            NoteKind::On { velocity } => (0x90u8, note.key, velocity),
                            NoteKind::Off => (0x80, note.key, 0.),
                            NoteKind::Pressure(v) => (0xd0, 0, v),
                            NoteKind::PitchBend(v) => (0xe0, 0, v),
                            NoteKind::Control { controller, value } => (0xb0, controller, value),
                            NoteKind::Parameter { .. } => continue,
                        };
                        let word = (u64::from(note.offset) << 48)
                            | (u64::from(status) << 40)
                            | (u64::from(key) << 32)
                            | u64::from(value.to_bits());
                        bus.events[n].store(word, Relaxed);
                        n += 1;
                    }
                    bus.count.store(n, Relaxed);
                    bus.sample.store(t.continuous_samples, Relaxed);
                }
                notes
            }
            Self::Receive(bus, merged) => {
                if bus.sample.load(Relaxed) != t.continuous_samples {
                    return notes;
                }
                merged.clear();
                // Keep releases even when automation fills this block. Both
                // sources are sorted. Preserve the order of notes at the same sample.
                let count = bus.count.load(Relaxed);
                let mut points = notes.iter().take(MAX_EVENTS - count).peekable();
                for event in &bus.events[..count] {
                    let word = event.load(Relaxed);
                    let value = f32::from_bits(word as u32);
                    let key = (word >> 32) as u8;
                    let kind = match (word >> 40) as u8 {
                        0x90 => NoteKind::On { velocity: value },
                        0x80 => NoteKind::Off,
                        0xd0 => NoteKind::Pressure(value),
                        0xe0 => NoteKind::PitchBend(value),
                        _ => NoteKind::Control {
                            controller: key,
                            value,
                        },
                    };
                    let offset = (word >> 48) as u32;
                    while let Some(point) = points.next_if(|p| p.offset <= offset) {
                        merged.push(*point);
                    }
                    merged.push(NoteEvent {
                        offset,
                        key: if matches!(kind, NoteKind::Control { .. }) {
                            0
                        } else {
                            key
                        },
                        kind,
                    });
                }
                merged.extend(points.copied());
                merged
            }
        }
    }
}

/// Sends the processor back to its owner when the engine's user drops it, which
/// happens on the main thread. Without an owner, it is dropped there.
struct Lent {
    /// Until it is dropped.
    processor: Option<Box<dyn AudioProcessor>>,
    owner: Option<mpsc::Sender<Box<dyn AudioProcessor>>>,
    midi: Midi,
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(owner) = &self.owner
            && let Some(processor) = self.processor.take()
        {
            let _ = owner.send(processor);
        }
    }
}

/// Passes on everything, also what has a default.
impl AudioProcessor for Lent {
    fn lead_in(&self) -> Duration {
        let processor = self.processor.as_ref();
        processor.map_or(Duration::ZERO, |processor| processor.lead_in())
    }

    fn begin_callback(&mut self, frames: usize) {
        if let Some(processor) = &mut self.processor {
            processor.begin_callback(frames);
        }
    }

    fn reset(&mut self) {
        if let Some(processor) = &mut self.processor {
            processor.reset();
        }
    }

    fn silence(&mut self) {
        if let Some(processor) = &mut self.processor {
            processor.silence();
        }
    }

    fn has_pending_echo(&self) -> bool {
        let processor = self.processor.as_ref();
        processor.is_some_and(|processor| processor.has_pending_echo())
    }

    fn side_chain(&mut self, left: &[f32], right: &[f32]) {
        if let Some(processor) = &mut self.processor {
            processor.side_chain(left, right);
        }
    }

    fn output_pair(&self, pair: u8, left: &mut [f32], right: &mut [f32]) {
        if let Some(processor) = &self.processor {
            processor.output_pair(pair, left, right);
        }
    }

    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        if let Some(processor) = &mut self.processor {
            let notes = self.midi.events(transport, notes);
            processor.process(transport, notes, deadline, left, right);
        }
    }

    fn begin(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &[f32],
        right: &[f32],
    ) -> bool {
        let notes = self.midi.events(transport, notes);
        let processor = self.processor.as_mut();
        processor.is_some_and(|processor| processor.begin(transport, notes, deadline, left, right))
    }

    fn finish(&mut self, until: Instant, left: &mut [f32], right: &mut [f32]) -> bool {
        let processor = self.processor.as_mut();
        processor.is_none_or(|processor| processor.finish(until, left, right))
    }

    fn latency(&self) -> u32 {
        let processor = self.processor.as_ref();
        processor.map_or(0, |processor| processor.latency())
    }
}

/// Gives every effect of a track a place from 1 to `last`, in their order, and moves
/// as few as possible. `now` is where they are. Those at the end get none if there
/// are too many.
pub(in crate::sounds) fn places(now: &[Option<usize>], last: usize) -> Vec<Option<usize>> {
    let mut before = 0;
    let mut places = Vec::with_capacity(now.len());
    for place in now {
        before = place.filter(|place| *place > before).unwrap_or(before + 1);
        places.push(Some(before));
    }
    if before > last {
        // Close the gaps.
        return (1..=now.len())
            .map(|place| (place <= last).then_some(place))
            .collect();
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_effects_hear_only_this_strips_midi_and_their_own_automation() {
        let mut tracks = MidiTracks::default();
        let mut plugin = moss_project_model::Plugin {
            format: moss_project_model::PluginFormat::Vst3,
            id: String::new(),
            class_id: *b"aumftestMssT\0\0\0\0",
            name: "Test".into(),
            vendor: "Moss".into(),
            version: "1".into(),
            is_instrument: false,
        };
        let effect = Device::Plugin(moss_project_model::Plugin {
            format: moss_project_model::PluginFormat::AudioUnit,
            ..plugin.clone()
        });
        let mut receive = tracks.connect(1, &effect);
        let mut other = tracks.connect(2, &effect);
        plugin.is_instrument = true;
        let mut send = tracks.connect(1, &Device::Plugin(plugin));
        let mut t = Transport {
            playing: true,
            bpm: 120.,
            position_beats: 0.,
            time_signature: (4, 4),
            bar_start_beats: 0.,
            bar: 0,
            position_samples: 0,
            continuous_samples: 0,
            loop_beats: None,
        };
        let off = NoteEvent {
            offset: 41,
            key: 61,
            kind: NoteKind::Off,
        };
        let on = NoteEvent {
            kind: NoteKind::On { velocity: 0.82 },
            ..off
        };
        let point = NoteEvent {
            offset: 23,
            key: 0,
            kind: NoteKind::Parameter { id: 3, value: 0.1 },
        };
        let control = NoteEvent {
            offset: 3,
            key: 0,
            kind: NoteKind::Control {
                controller: 64,
                value: 1.,
            },
        };
        send.events(&t, &[control, point, off, on]);
        assert_eq!(receive.events(&t, &[point]), [control, point, off, on]);
        assert!(other.events(&t, &[]).is_empty());
        t.continuous_samples += 128;
        assert!(receive.events(&t, &[]).is_empty());
    }

    struct Echo(bool);

    impl AudioProcessor for Echo {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
        }

        fn silence(&mut self) {
            self.0 = false;
        }

        fn has_pending_echo(&self) -> bool {
            self.0
        }
    }

    #[test]
    fn an_effect_that_is_switched_off_forgets_its_echo() {
        let (owner, _back) = mpsc::channel();
        let processor: Option<Box<dyn AudioProcessor>> = Some(Box::new(Echo(true)));
        let mut lent = Lent {
            processor,
            owner: Some(owner),
            midi: Midi::None,
        };
        assert!(lent.has_pending_echo());
        lent.silence();
        assert!(!lent.has_pending_echo());
    }

    #[test]
    fn effects_move_only_if_they_must() {
        let places = |now: &[usize]| -> Vec<usize> {
            let now: Vec<_> = now
                .iter()
                .map(|place| (*place > 0).then_some(*place))
                .collect();
            let places = places(&now, 8);
            places.into_iter().map(Option::unwrap_or_default).collect()
        };
        // 0 is one that has no place yet.
        assert_eq!(places(&[0, 0]), [1, 2]);
        assert_eq!(places(&[1, 3]), [1, 3], "one was removed");
        assert_eq!(places(&[1, 0, 3]), [1, 2, 3], "its place is used again");
        assert_eq!(places(&[1, 0, 2, 4]), [1, 2, 3, 4]);
        assert_eq!(places(&[2, 1]), [2, 3], "only one of two moves");
        assert_eq!(places(&[3, 8, 0]), [1, 2, 3]);
        assert_eq!(places(&[0; 10]), [1, 2, 3, 4, 5, 6, 7, 8, 0, 0]);
    }
}

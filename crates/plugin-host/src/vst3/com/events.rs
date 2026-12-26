//! Translate notes into VST3 event lists.

use std::cell::{Cell, RefCell};

use moss_audio_engine::{NoteEvent, NoteKind};
use vst3::Steinberg::Vst::ControllerNumbers_::{kAfterTouch, kPitchBend};
use vst3::Steinberg::Vst::Event_::EventTypes_::{
    kLegacyMIDICCOutEvent, kNoteOffEvent, kNoteOnEvent,
};
use vst3::Steinberg::Vst::{
    Event, Event__type0, IEventList, IEventListTrait, NoteOffEvent, NoteOnEvent,
};
use vst3::Steinberg::{int32, kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{Class, ComWrapper};

use crate::sent_notes::SentNotes;

/// The notes of one block. Used by one thread at a time; allocates only in
/// [`new`](Self::new).
pub struct EventList {
    /// Never grows beyond its initial capacity.
    events: RefCell<Vec<Event>>,
}

impl EventList {
    pub fn new(capacity: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            events: RefCell::new(Vec::with_capacity(capacity)),
        })
    }

    pub fn clear(&self) {
        self.events.borrow_mut().clear();
    }

    /// Returns `false` for controllers or if the list is full.
    pub fn push_note(&self, note: &NoteEvent) -> bool {
        to_vst3(note).is_some_and(|event| self.push(event))
    }

    fn push(&self, event: Event) -> bool {
        let mut events = self.events.borrow_mut();
        let has_room = events.len() < events.capacity();
        if has_room {
            events.push(event);
        }
        has_room
    }
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.events.borrow().len() as int32
    }

    unsafe fn getEvent(&self, index: int32, event: *mut Event) -> tresult {
        let events = self.events.borrow();
        match usize::try_from(index).ok().and_then(|i| events.get(i)) {
            Some(found) if !event.is_null() => {
                // SAFETY: the caller provides a valid pointer.
                unsafe { *event = *found };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addEvent(&self, event: *mut Event) -> tresult {
        if event.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the caller provides a valid event.
        if self.push(unsafe { *event }) {
            kResultOk
        } else {
            kResultFalse
        }
    }
}

/// Takes what a plugin sends. Used by one thread at a time; allocates only in
/// [`new`](Self::new).
pub struct SentEvents {
    notes: RefCell<SentNotes>,
    frames: Cell<u32>,
}

impl SentEvents {
    pub fn new() -> ComWrapper<Self> {
        ComWrapper::new(Self {
            notes: RefCell::new(SentNotes::new()),
            frames: Cell::new(0),
        })
    }

    /// Before a block. Outside of blocks, so with no frames, nothing is taken.
    pub fn begin(&self, frames: usize) {
        self.notes.borrow_mut().clear();
        self.frames.set(frames as u32);
    }

    /// After a block. Hands over the notes in exchange for an empty list.
    pub fn finish(&self, notes: &mut SentNotes) {
        std::mem::swap(&mut *self.notes.borrow_mut(), notes);
    }
}

impl Class for SentEvents {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for SentEvents {
    unsafe fn getEventCount(&self) -> int32 {
        self.notes.borrow().as_slice().len() as int32
    }

    unsafe fn getEvent(&self, index: int32, event: *mut Event) -> tresult {
        let notes = self.notes.borrow();
        let found = usize::try_from(index).ok();
        let found = found.and_then(|i| to_vst3(notes.as_slice().get(i)?));
        match found {
            Some(found) if !event.is_null() => {
                // SAFETY: the caller provides a valid pointer.
                unsafe { *event = found };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addEvent(&self, event: *mut Event) -> tresult {
        // SAFETY: the caller provides a valid event.
        let Some(event) = (unsafe { event.as_ref() }) else {
            return kInvalidArgument;
        };
        let Some(note) = from_vst3(event, self.frames.get()) else {
            // It is fine, but no device behind this one gets it.
            return kResultOk;
        };
        match self.notes.borrow_mut().push(note) {
            true => kResultOk,
            false => kResultFalse,
        }
    }
}

/// `None` for what the engine does not pass on, such as another output, a pressure or
/// expression of one note, and system exclusive data.
#[allow(non_upper_case_globals, reason = "match the names of the SDK")]
fn from_vst3(event: &Event, frames: u32) -> Option<NoteEvent> {
    if event.busIndex != 0 || frames == 0 {
        return None;
    }
    let key = |pitch: i16| u8::try_from(pitch).ok().filter(|key| *key < 128);
    // SAFETY: the type says which field of the union is set. Each is made of numbers.
    let (key, kind) = unsafe {
        match event.r#type.into() {
            kNoteOnEvent => {
                let note = event.__field0.noteOn;
                let velocity = note.velocity.min(1.0);
                // As in MIDI. Not a number is no strike either.
                let is_struck = velocity > 0.0;
                let on = NoteKind::On { velocity };
                (key(note.pitch)?, if is_struck { on } else { NoteKind::Off })
            }
            kNoteOffEvent => (key(event.__field0.noteOff.pitch)?, NoteKind::Off),
            kLegacyMIDICCOutEvent => {
                let sent = event.__field0.midiCCOut;
                let (value, more) = (sent.value as u8, sent.value2 as u8);
                let bytes = match sent.controlNumber.into() {
                    kAfterTouch => [0xd0, value, 0],
                    kPitchBend => [0xe0, value, more],
                    0..128 => [0xb0, sent.controlNumber, value],
                    _ => return None,
                };
                let sent = crate::midi::event(0, bytes)?;
                (sent.key, sent.kind)
            }
            _ => return None,
        }
    };
    Some(NoteEvent {
        // Rather at the edge of the block than lost, because it can be a release.
        offset: event.sampleOffset.clamp(0, frames as i32 - 1) as u32,
        key,
        kind,
    })
}

fn to_vst3(note: &NoteEvent) -> Option<Event> {
    let pitch = i16::from(note.key);
    // The engine has one voice per key, so the key alone identifies the note.
    let note_id = -1;
    let (kind, data) = match note.kind {
        NoteKind::On { velocity } => (
            kNoteOnEvent,
            Event__type0 {
                noteOn: NoteOnEvent {
                    channel: 0,
                    pitch,
                    tuning: 0.0,
                    velocity,
                    length: 0,
                    noteId: note_id,
                },
            },
        ),
        NoteKind::Off => (
            kNoteOffEvent,
            Event__type0 {
                noteOff: NoteOffEvent {
                    channel: 0,
                    pitch,
                    velocity: 0.0,
                    noteId: note_id,
                    tuning: 0.0,
                },
            },
        ),
        NoteKind::Control { .. }
        | NoteKind::Pressure(_)
        | NoteKind::PitchBend(_)
        | NoteKind::Parameter { .. } => return None,
    };
    Some(Event {
        busIndex: 0,
        sampleOffset: note.offset as int32,
        ppqPosition: 0.0,
        flags: 0,
        r#type: kind as u16,
        __field0: data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem;
    use vst3::Steinberg::Vst::Event_::EventTypes;

    const ON: NoteEvent = NoteEvent {
        offset: 7,
        key: 60,
        kind: NoteKind::On { velocity: 0.5 },
    };
    const OFF: NoteEvent = NoteEvent {
        offset: 9,
        key: 61,
        kind: NoteKind::Off,
    };

    fn get(list: &EventList, index: i32) -> Option<Event> {
        // SAFETY: all-zero is a valid event, and the pointer is to a local.
        unsafe {
            let mut event = mem::zeroed();
            (list.getEvent(index, &mut event) == kResultOk).then_some(event)
        }
    }

    #[test]
    fn converts_notes() {
        let list = EventList::new(2);
        assert!(list.push_note(&ON) && list.push_note(&OFF));

        let on = get(&list, 0).unwrap();
        assert_eq!((on.r#type, on.sampleOffset), (kNoteOnEvent as u16, 7));
        // SAFETY: the type says which field of the union is set.
        let note = unsafe { on.__field0.noteOn };
        assert_eq!((note.pitch, note.velocity), (60, 0.5));

        let off = get(&list, 1).unwrap();
        assert_eq!((off.r#type, off.sampleOffset), (kNoteOffEvent as u16, 9));
        // SAFETY: as above.
        assert_eq!(unsafe { off.__field0.noteOff }.pitch, 61);
    }

    #[test]
    fn rejects_bad_indices_and_events_beyond_the_capacity() {
        let list = EventList::new(1);
        assert!(list.push_note(&ON));
        assert!(!list.push_note(&OFF));
        assert!(get(&list, -1).is_none());
        assert!(get(&list, 1).is_none());
        list.clear();
        // SAFETY: no arguments.
        assert_eq!(unsafe { list.getEventCount() }, 0);
        assert!(list.push_note(&OFF));
    }

    fn sent(kind: EventTypes, offset: i32, data: Event__type0) -> Event {
        Event {
            busIndex: 0,
            sampleOffset: offset,
            ppqPosition: 0.0,
            flags: 0,
            r#type: kind as u16,
            __field0: data,
        }
    }

    fn controller(number: u8, value: i8, value2: i8) -> Event {
        let data = Event__type0 {
            midiCCOut: vst3::Steinberg::Vst::LegacyMIDICCOutEvent {
                controlNumber: number,
                channel: 9,
                value,
                value2,
            },
        };
        sent(kLegacyMIDICCOutEvent, 3, data)
    }

    #[test]
    fn takes_notes_and_controllers_from_a_plugin() {
        let list = SentEvents::new();
        list.begin(64);
        let mut events = [
            to_vst3(&NoteEvent { offset: 70, ..OFF }).unwrap(),
            to_vst3(&ON).unwrap(),
            controller(1, 127, 0),
            controller(128, 127, 0),
            controller(129, 0, 0),
            // A program change, another output, a bad key and an unknown type.
            controller(130, 5, 0),
            to_vst3(&ON).map(|on| Event { busIndex: 1, ..on }).unwrap(),
            to_vst3(&NoteEvent { key: 200, ..ON }).unwrap(),
            sent(99, 0, to_vst3(&ON).unwrap().__field0),
            // Before the block, and without a velocity.
            to_vst3(&NoteEvent {
                kind: NoteKind::On { velocity: 0.0 },
                ..ON
            })
            .map(|on| Event {
                sampleOffset: -5,
                ..on
            })
            .unwrap(),
        ];
        for event in &mut events {
            // SAFETY: a valid event.
            assert_eq!(unsafe { list.addEvent(event) }, kResultOk);
        }
        // SAFETY: null is refused.
        assert_eq!(
            unsafe { list.addEvent(std::ptr::null_mut()) },
            kInvalidArgument
        );
        let mut notes = SentNotes::new();
        list.finish(&mut notes);
        let at = |offset, key, kind| NoteEvent { offset, key, kind };
        let wheel = NoteKind::Control {
            controller: 1,
            value: 1.0,
        };
        assert_eq!(
            notes.as_slice(),
            [
                at(0, 60, NoteKind::Off),
                at(3, 0, wheel),
                at(3, 0, NoteKind::Pressure(1.0)),
                at(3, 0, NoteKind::PitchBend(-1.0)),
                ON,
                at(63, 61, NoteKind::Off),
            ]
        );
        // SAFETY: no arguments.
        assert_eq!(unsafe { list.getEventCount() }, 0);
    }
}

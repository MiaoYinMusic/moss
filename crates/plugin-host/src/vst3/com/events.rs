//! Translate notes into VST3 event lists.

use std::cell::RefCell;

use moss_audio_engine::{NoteEvent, NoteKind};
use vst3::Steinberg::Vst::Event_::EventTypes_::{kNoteOffEvent, kNoteOnEvent};
use vst3::Steinberg::Vst::{
    Event, Event__type0, IEventList, IEventListTrait, NoteOffEvent, NoteOnEvent,
};
use vst3::Steinberg::{int32, kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{Class, ComWrapper};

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
}

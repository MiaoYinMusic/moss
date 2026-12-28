//! Translate CLAP notes, transport and parameter events.

use super::{abi::*, host::Requests, parameters::Ranges};
use crate::{
    ParameterEdit, TimedEdit, midi, parameters::gestures::nanos_of, sent_notes::SentNotes,
    vst3::processor::BLOCK_EVENTS,
};
use moss_audio_engine::NoteKind;
use std::cell::RefCell;
use std::ptr;
use std::sync::atomic::Ordering::Relaxed;

/// A block and what was missed before it.
const LIMIT: usize = 2 * BLOCK_EVENTS;

pub fn header<T>(kind: u16, time: u32) -> EventHeader {
    EventHeader {
        size: size_of::<T>() as u32,
        time,
        space_id: CORE_EVENTS,
        kind,
        flags: 0,
    }
}

enum Event {
    Note(NoteEvent),
    Midi(MidiEvent),
    Expression(NoteExpressionEvent),
    Value(ParamValueEvent),
}

impl Event {
    fn header(&self) -> &EventHeader {
        match self {
            Self::Note(e) => &e.header,
            Self::Midi(e) => &e.header,
            Self::Expression(e) => &e.header,
            Self::Value(e) => &e.header,
        }
    }
}

pub struct Events {
    events: Vec<(usize, Event)>,
    // A plugin may report a flushed edit in its next process call.
    values: Vec<(u32, u64)>,
    previous: Vec<(u32, u64)>,
}

impl Events {
    pub fn new() -> Self {
        Self {
            events: Vec::with_capacity(LIMIT + 1),
            values: Vec::with_capacity(LIMIT + 1),
            previous: Vec::with_capacity(LIMIT + 1),
        }
    }
    pub fn clear(&mut self) {
        self.events.clear();
        std::mem::swap(&mut self.values, &mut self.previous);
        self.values.clear()
    }
    fn push(&mut self, event: Event) {
        self.events.push((self.events.len(), event))
    }

    pub fn value(&mut self, ranges: &Ranges, id: u32, n: f64, time: u32) -> bool {
        let Some(range) = ranges.get(&id) else {
            return false;
        };
        let Some(value) = range.plain(n) else {
            return false;
        };
        if range.readonly {
            return false;
        }
        self.values.push((id, value.to_bits()));
        self.push(Event::Value(ParamValueEvent {
            header: header::<ParamValueEvent>(EVENT_PARAM_VALUE, time),
            param_id: id,
            cookie: range.cookie,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value,
        }));
        true
    }

    pub fn prepare(
        &mut self,
        notes: impl Iterator<Item = moss_audio_engine::NoteEvent>,
        frames: u32,
        dialects: u32,
        ranges: &Ranges,
    ) {
        let clap = dialects & DIALECT_CLAP != 0;
        let midi = dialects & DIALECT_MIDI != 0;
        for note in notes.take(LIMIT) {
            let time = note.offset;
            if time >= frames {
                continue;
            }
            match note.kind {
                NoteKind::Parameter { id, value } => {
                    self.value(ranges, id, value.into(), time);
                }
                NoteKind::On { .. } | NoteKind::Off if note.key > 127 => continue,
                NoteKind::On { velocity } if !velocity.is_finite() => continue,
                NoteKind::Control { value, .. }
                | NoteKind::Pressure(value)
                | NoteKind::PitchBend(value)
                    if !value.is_finite() =>
                {
                    continue;
                }
                NoteKind::On { .. } | NoteKind::Off if clap => {
                    let (kind, velocity) = match note.kind {
                        NoteKind::On { velocity } => (EVENT_NOTE_ON, velocity.clamp(0., 1.)),
                        _ => (EVENT_NOTE_OFF, 0.),
                    };
                    self.push(Event::Note(NoteEvent {
                        header: header::<NoteEvent>(kind, time),
                        note_id: -1,
                        port_index: 0,
                        channel: 0,
                        key: note.key.into(),
                        velocity: velocity.into(),
                    }));
                }
                _ if midi => {
                    if let Some((a, b, c)) = midi::message(&note) {
                        self.push(Event::Midi(MidiEvent {
                            header: header::<MidiEvent>(EVENT_MIDI, time),
                            port_index: 0,
                            data: [a as u8, b as u8, c as u8],
                        }))
                    }
                }
                _ if clap => {
                    let (expression, value) = match note.kind {
                        NoteKind::Pressure(v) => (EXPRESSION_PRESSURE, v.clamp(0., 1.)),
                        NoteKind::PitchBend(v) => (EXPRESSION_TUNING, v.clamp(-1., 1.) * 2.),
                        _ => continue,
                    };
                    self.push(Event::Expression(NoteExpressionEvent {
                        header: header::<NoteExpressionEvent>(EVENT_NOTE_EXPRESSION, time),
                        expression,
                        note_id: -1,
                        port_index: 0,
                        channel: 0,
                        key: -1,
                        value: value.into(),
                    }))
                }
                _ => {}
            }
        }
        self.values.sort_unstable();
        // The ordinal breaks ties without the scratch allocation of a stable sort.
        self.events
            .sort_unstable_by_key(|(i, e)| (e.header().time, *i));
    }

    pub fn input(&self) -> InputEvents {
        InputEvents {
            context: ptr::from_ref(self).cast_mut().cast(),
            size: Some(count),
            get: Some(get),
        }
    }

    fn echo(&self, id: u32, value: f64) -> bool {
        let key = (id, value.to_bits());
        self.values.binary_search(&key).is_ok() || self.previous.binary_search(&key).is_ok()
    }
}

extern "C" fn count(list: *const InputEvents) -> u32 {
    // SAFETY: the list borrows Events for the duration of process or flush.
    unsafe {
        list.as_ref()
            .and_then(|l| l.context.cast::<Events>().as_ref())
            .map_or(0, |events| events.events.len() as u32)
    }
}
extern "C" fn get(list: *const InputEvents, i: u32) -> *const EventHeader {
    // SAFETY: the list and events remain fixed through process or flush.
    let events = unsafe {
        list.as_ref()
            .and_then(|l| l.context.cast::<Events>().as_ref())
    };
    events
        .and_then(|e| e.events.get(i as usize))
        .map_or(ptr::null(), |(_, e)| match e {
            Event::Note(e) => ptr::from_ref(e).cast(),
            Event::Midi(e) => ptr::from_ref(e).cast(),
            Event::Expression(e) => ptr::from_ref(e).cast(),
            Event::Value(e) => ptr::from_ref(e).cast(),
        })
}

pub struct Output<'a> {
    requests: &'a Requests,
    ranges: &'a Ranges,
    input: &'a Events,
    frames: u32,
    muted: bool,
    start: u64,
    rate: f64,
    /// `None` outside of a block, or without a port for them.
    notes: Option<RefCell<Notes<'a>>>,
}

type Notes<'a> = (&'a mut SentNotes, &'a mut Voices);

/// The number that the plugin has given to the newest note of each key, or -1. It can
/// end a note by this number alone.
pub struct Voices([i32; 128]);

impl Default for Voices {
    fn default() -> Self {
        Self([-1; 128])
    }
}

impl Voices {
    fn start(&mut self, key: u8, id: i32) {
        // A number can be used again.
        for voice in &mut self.0 {
            if *voice == id {
                *voice = -1;
            }
        }
        self.0[usize::from(key)] = id;
    }

    fn key_of(&self, id: i32) -> Option<u8> {
        let key = self.0.iter().position(|voice| *voice == id)?;
        Some(key as u8)
    }
}

impl<'a> Output<'a> {
    pub fn new(
        requests: &'a Requests,
        ranges: &'a Ranges,
        input: &'a Events,
        frames: u32,
        muted: bool,
        rate: f64,
        notes: Option<Notes<'a>>,
    ) -> Self {
        Self {
            requests,
            ranges,
            input,
            frames,
            muted,
            start: nanos_of(moss_audio_engine::host_time()),
            rate,
            notes: notes.map(RefCell::new),
        }
    }
    pub fn list(&self) -> OutputEvents {
        OutputEvents {
            context: ptr::from_ref(self).cast_mut().cast(),
            try_push: Some(push),
        }
    }

    /// Returns `false` if there is no room for it.
    fn send(&self, note: Sent) -> bool {
        let Some(notes) = &self.notes else {
            return true;
        };
        let (sent, voices) = &mut *notes.borrow_mut();
        let note = match note {
            // It is fine, but no device behind this one gets it.
            Sent::Nothing => None,
            Sent::Event(event) => Some(event),
            Sent::Voice(id, event) => {
                voices.start(event.key, id);
                Some(event)
            }
            // Without its key it has ended before.
            Sent::EndOf(id, event) => voices
                .key_of(id)
                .map(|key| moss_audio_engine::NoteEvent { key, ..event }),
        };
        note.is_none_or(|note| sent.push(note))
    }
}

/// What an event says to the devices behind the plugin.
enum Sent {
    /// The engine does not pass it on, such as another port, or an expression of one
    /// note.
    Nothing,
    Event(moss_audio_engine::NoteEvent),
    /// A note starts that has this number.
    Voice(i32, moss_audio_engine::NoteEvent),
    /// The end of the note with this number, whose key the plugin does not say.
    EndOf(i32, moss_audio_engine::NoteEvent),
}

impl From<Option<moss_audio_engine::NoteEvent>> for Sent {
    fn from(event: Option<moss_audio_engine::NoteEvent>) -> Self {
        event.map_or(Self::Nothing, Self::Event)
    }
}

fn note_of(e: &NoteEvent, frames: u32) -> Sent {
    let key = u8::try_from(e.key).ok().filter(|key| *key < 128);
    let kind = match e.header.kind {
        EVENT_NOTE_ON if e.velocity > 0. => NoteKind::On {
            velocity: e.velocity.min(1.) as f32,
        },
        EVENT_NOTE_ON | EVENT_NOTE_OFF | EVENT_NOTE_CHOKE => NoteKind::Off,
        // The voice of a note has ended, but perhaps not its key.
        _ => return Sent::Nothing,
    };
    if !is_first_port(e.port_index) {
        return Sent::Nothing;
    }
    let offset = at(e.header.time, frames);
    let event = |key, kind| moss_audio_engine::NoteEvent { offset, key, kind };
    match (key, kind) {
        (Some(key), NoteKind::Off) => Sent::Event(event(key, kind)),
        (Some(key), _) => Sent::Voice(e.note_id, event(key, kind)),
        (None, NoteKind::Off) if e.key == -1 && e.note_id >= 0 => {
            Sent::EndOf(e.note_id, event(0, kind))
        }
        (None, NoteKind::Off) if e.key == -1 => {
            let (controller, value) = (123, 0.);
            Sent::Event(event(0, NoteKind::Control { controller, value }))
        }
        _ => Sent::Nothing,
    }
}

fn expression_of(e: &NoteExpressionEvent, frames: u32) -> Option<moss_audio_engine::NoteEvent> {
    if e.key != -1 || e.note_id != -1 || !e.value.is_finite() || !is_first_port(e.port_index) {
        return None;
    }
    Some(moss_audio_engine::NoteEvent {
        offset: at(e.header.time, frames),
        key: 0,
        kind: match e.expression {
            EXPRESSION_PRESSURE => NoteKind::Pressure(e.value.clamp(0., 1.) as f32),
            // The usual range of a pitch wheel, as in `prepare`.
            EXPRESSION_TUNING => NoteKind::PitchBend((e.value / 2.).clamp(-1., 1.) as f32),
            _ => return None,
        },
    })
}

fn is_first_port(index: i16) -> bool {
    matches!(index, -1 | 0)
}

/// Rather at the edge of the block than lost, because it can be a release.
fn at(time: u32, frames: u32) -> u32 {
    time.min(frames - 1)
}

extern "C" fn push(list: *const OutputEvents, event: *const EventHeader) -> bool {
    // SAFETY: the list borrows Output and the plugin supplies a header.
    let Some(out) = (unsafe {
        list.as_ref()
            .and_then(|l| l.context.cast::<Output>().as_ref())
    }) else {
        return false;
    };
    if event.is_null() {
        return false;
    }
    // SAFETY: size is the first field even in a truncated event.
    if unsafe { event.cast::<u32>().read_unaligned() } < size_of::<EventHeader>() as u32 {
        return false;
    }
    // SAFETY: the payload may be unaligned. Check its exact size before reading it.
    let h = unsafe { event.read_unaligned() };
    if h.space_id != CORE_EVENTS {
        return false;
    }
    let size = h.size as usize;
    // SAFETY: each checks the kind of the event and its size before reading it.
    let sent = unsafe {
        match h.kind {
            EVENT_NOTE_ON..=EVENT_NOTE_END if size == size_of::<NoteEvent>() => {
                let e = event.cast::<NoteEvent>().read_unaligned();
                Some(note_of(&e, out.frames))
            }
            EVENT_NOTE_EXPRESSION if size == size_of::<NoteExpressionEvent>() => {
                let e = event.cast::<NoteExpressionEvent>().read_unaligned();
                Some(expression_of(&e, out.frames).into())
            }
            EVENT_MIDI if size == size_of::<MidiEvent>() => {
                let e = event.cast::<MidiEvent>().read_unaligned();
                let note = midi::event(at(h.time, out.frames), e.data);
                Some(note.filter(|_| e.port_index == 0).into())
            }
            _ => None,
        }
    };
    if let Some(note) = sent {
        return out.send(note);
    }
    if h.time >= out.frames {
        return false;
    }
    let muted = out.muted || out.requests.loaded.load(Relaxed);
    let edit = match h.kind {
        EVENT_PARAM_VALUE if h.size as usize == size_of::<ParamValueEvent>() => {
            // SAFETY: checked the core event kind and size.
            let e = unsafe { event.cast::<ParamValueEvent>().read_unaligned() };
            if e.note_id < -1
                || !(-1..=15).contains(&e.channel)
                || !(-1..=127).contains(&e.key)
                || e.port_index < -1
            {
                return false;
            }
            let id = e.param_id;
            let Some(range) = out.ranges.get(&id) else {
                return false;
            };
            // A meter, or settings that were just loaded.
            if range.readonly || muted {
                return true;
            }
            let Some(value) = range.normalized(e.value) else {
                return false;
            };
            out.requests.changes.fetch_add(1, Relaxed);
            if h.flags & EVENT_DONT_RECORD != 0 || out.input.echo(id, e.value) {
                return true;
            }
            ParameterEdit::Moved(id, value)
        }
        EVENT_PARAM_GESTURE_BEGIN | EVENT_PARAM_GESTURE_END
            if h.size as usize == size_of::<ParamGestureEvent>() =>
        {
            // SAFETY: checked the core event kind and size.
            let id = unsafe { event.cast::<ParamGestureEvent>().read_unaligned() }.param_id;
            let Some(range) = out.ranges.get(&id) else {
                return false;
            };
            // The end passes, or a knob in the hand would stay there for good.
            if range.readonly || (muted && h.kind == EVENT_PARAM_GESTURE_BEGIN) {
                return true;
            }
            if h.kind == EVENT_PARAM_GESTURE_BEGIN {
                ParameterEdit::Touched(id)
            } else {
                ParameterEdit::Released(id)
            }
        }
        _ => return false,
    };
    let host_nanos = out
        .start
        .saturating_add((f64::from(h.time) * 1e9 / out.rate).round() as u64);
    out.requests.edits.push(TimedEdit { host_nanos, edit })
}

pub fn transport(t: &moss_audio_engine::Transport, rate: f64) -> Transport {
    let fixed = |x: f64| (x * TIME_FACTOR).round() as i64;
    let mut flags = TRANSPORT_HAS_BEATS
        | TRANSPORT_HAS_SECONDS
        | TRANSPORT_HAS_TEMPO
        | TRANSPORT_HAS_TIME_SIGNATURE;
    if t.playing {
        flags |= TRANSPORT_IS_PLAYING
    }
    if t.loop_beats.is_some() {
        flags |= TRANSPORT_IS_LOOP_ACTIVE
    }
    let (start, end) = t.loop_beats.unwrap_or_default();
    let (num, den) = t.time_signature;
    let seconds = |beats: f64| {
        if t.bpm > 0. {
            fixed(beats * 60. / t.bpm)
        } else {
            0
        }
    };
    Transport {
        header: header::<Transport>(EVENT_TRANSPORT, 0),
        flags,
        position_beats: fixed(t.position_beats),
        position_seconds: fixed(t.position_samples as f64 / rate),
        tempo: t.bpm,
        tempo_increment: 0.,
        loop_start_beats: fixed(start),
        loop_end_beats: fixed(end),
        loop_start_seconds: seconds(start),
        loop_end_seconds: seconds(end),
        bar_start: fixed(t.bar_start_beats),
        bar_number: t.bar,
        time_signature_numerator: num.into(),
        time_signature_denominator: den.into(),
    }
}

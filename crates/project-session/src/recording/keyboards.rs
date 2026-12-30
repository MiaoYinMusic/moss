//! MIDI keyboards. They stay connected while projects come and go.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use moss_audio_engine::{Heard, LiveInput, NoteKind};
use moss_midi_input::{InputId, InputInfo, Message, MidiEvent, MidiInput};

use crate::transposed;

/// All MIDI inputs of this computer.
///
/// Make it when Moss starts, before any plugin runs: the first one in a process to
/// use CoreMIDI decides who hears of new devices.
pub struct Keyboards {
    /// `None` without a MIDI server, and in tests.
    input: Option<MidiInput>,
    problem: Option<String>,
    router: Arc<Router>,
}

/// Where events go. CoreMIDI's threads use it, so it is locked only for a moment.
#[derive(Default)]
struct Router {
    transposer: Mutex<Transposer>,
    target: Mutex<Option<Target>>,
    has_changed: AtomicBool,
    /// How many have come, also those that no instrument gets.
    messages: AtomicU64,
}

/// See [`Preferences::keyboard_transpose`](crate::Preferences::keyboard_transpose).
#[derive(Default)]
struct Transposer {
    semitones: i8,
    /// What was played with each key that is down, so that its release goes there too.
    /// `None` if there is no such note.
    down: BTreeMap<(InputId, u8, u8), Option<u8>>,
}

struct Target {
    live: LiveInput,
    /// For the recording.
    events: mpsc::Sender<Played>,
}

/// Something that was played on the live track, as an instrument gets it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Played {
    pub kind: NoteKind,
    /// 0 for controllers.
    pub key: u8,
    /// The MIDI input and its channel. `None` for the keys of the window.
    pub from: Option<(InputId, u8)>,
    /// What was heard at that moment. It is looked up when the event arrives,
    /// because the engine remembers only a few seconds, and the main thread can be
    /// busy for longer.
    pub heard: Option<Heard>,
}

impl Played {
    /// Plays it, and says what to record.
    pub fn now(live: &LiveInput, host_time: u64, kind: NoteKind, key: u8) -> Self {
        // `false` means that audio has stopped. Then nobody would hear it.
        let _ = live.push(host_time, kind, key);
        let heard = live.heard_at(host_time);
        Self {
            kind,
            key,
            from: None,
            heard,
        }
    }
}

impl Router {
    fn send(&self, event: MidiEvent) {
        self.messages.fetch_add(1, Relaxed);
        let Some((kind, key)) = translate(event.message) else {
            return;
        };
        let id = (event.source, event.channel, key);
        let mut transposer = (self.transposer.lock()).unwrap_or_else(PoisonError::into_inner);
        let new = transposed(key, transposer.semitones);
        let key = match kind {
            NoteKind::On { .. } => {
                let old = transposer.down.insert(id, new).flatten();
                if let Some(old) = old.filter(|_| old != new) {
                    // Its release never came.
                    self.pass(event, NoteKind::Off, old);
                }
                new
            }
            NoteKind::Off => transposer.down.remove(&id).unwrap_or(new),
            // All notes off, in its different forms. No release has to follow.
            NoteKind::Control {
                controller: 120 | 123..=127,
                ..
            } => {
                let from = (event.source, event.channel);
                transposer.down.retain(|id, _| (id.0, id.1) != from);
                Some(key)
            }
            _ => Some(key),
        };
        if let Some(key) = key {
            self.pass(event, kind, key);
        }
    }

    fn pass(&self, event: MidiEvent, kind: NoteKind, key: u8) {
        let mut target = self.target.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(Target { live, events }) = &*target else {
            return;
        };
        let played = Played {
            from: Some((event.source, event.channel)),
            ..Played::now(live, event.host_time, kind, key)
        };
        if events.send(played).is_err() {
            // The session is gone.
            *target = None;
        }
    }
}

/// `None` for what neither the engine nor the project has a place for.
fn translate(message: Message) -> Option<(NoteKind, u8)> {
    let part = |value: u8| f32::from(value.min(127)) / 127.0;
    let kind = match message {
        // Some keyboards release keys like this.
        Message::NoteOn { key, velocity: 0 } | Message::NoteOff { key, .. } => {
            return Some((NoteKind::Off, key));
        }
        Message::NoteOn { key, velocity } => {
            let velocity = part(velocity);
            return Some((NoteKind::On { velocity }, key));
        }
        Message::Control { controller, value } => NoteKind::Control {
            controller,
            value: part(value),
        },
        Message::ChannelPressure(value) => NoteKind::Pressure(part(value)),
        // The wheel has one step more below the centre than above.
        Message::PitchBend(value) if value > 0 => {
            NoteKind::PitchBend((f32::from(value) / 8191.0).min(1.0))
        }
        Message::PitchBend(value) => NoteKind::PitchBend((f32::from(value) / 8192.0).max(-1.0)),
        Message::PolyPressure { .. } | Message::ProgramChange(_) => return None,
    };
    Some((kind, 0))
}

impl Keyboards {
    /// Connects to all inputs. Without a MIDI server there are none, and
    /// [`problem`](Self::problem) says why.
    pub fn open() -> Self {
        let mut keyboards = Self::none();
        let (events, changes) = (keyboards.router.clone(), keyboards.router.clone());
        let opened = MidiInput::open(
            move |event| events.send(event),
            move || changes.has_changed.store(true, Relaxed),
        );
        match opened {
            Ok(input) => keyboards.input = Some(input),
            Err(error) => keyboards.problem = Some(error.to_string()),
        }
        keyboards
    }

    /// No inputs, for tests. Events come from [`inject`](Self::inject).
    pub fn none() -> Self {
        Self {
            input: None,
            problem: None,
            router: Arc::default(),
        }
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn inputs(&self) -> Vec<InputInfo> {
        (self.input.as_ref()).map_or_else(Vec::new, MidiInput::inputs)
    }

    /// Replaces the list of inputs that are not used, also of those that are not
    /// connected now.
    pub fn set_disabled(&self, ids: &[InputId]) {
        if let Some(input) = &self.input {
            input.set_disabled(ids);
        }
    }

    /// For keys that go down from now on.
    pub(crate) fn set_transpose(&self, semitones: i8) {
        let transposer = self.router.transposer.lock();
        transposer.unwrap_or_else(PoisonError::into_inner).semitones = semitones;
    }

    /// Whether an input has come or gone since the last call.
    pub fn take_changed(&self) -> bool {
        self.router.has_changed.swap(false, Relaxed)
    }

    /// How many messages have come from the inputs that are used, since Moss started. No clock
    /// and no active sensing, which many keyboards send all the time. If an input goes away while
    /// a key or a pedal is down, its release counts too.
    pub fn messages(&self) -> u64 {
        self.router.messages.load(Relaxed)
    }

    /// Acts as if a keyboard had sent this.
    pub fn inject(&self, event: MidiEvent) {
        self.router.send(event);
    }

    /// Events go to `live` at once, and to the receiver for the recording, until
    /// the receiver is dropped or another session connects.
    pub(crate) fn connect(&self, live: LiveInput) -> mpsc::Receiver<Played> {
        let (events, receiver) = mpsc::channel();
        let target = Target { live, events };
        *(self.router.target.lock()).unwrap_or_else(PoisonError::into_inner) = Some(target);
        receiver
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use moss_audio_engine::{Engine, Plan};

    use super::*;

    fn event(message: Message) -> MidiEvent {
        MidiEvent {
            source: 1,
            host_time: 1,
            channel: 3,
            message,
        }
    }

    #[test]
    fn messages_become_what_an_instrument_gets() {
        let on = Message::NoteOn {
            key: 60,
            velocity: 127,
        };
        let full = NoteKind::On { velocity: 1.0 };
        assert_eq!(translate(on), Some((full, 60)));
        let silent = Message::NoteOn {
            key: 60,
            velocity: 0,
        };
        assert_eq!(translate(silent), Some((NoteKind::Off, 60)));
        for (value, expected) in [(-8192, -1.0), (0, 0.0), (8191, 1.0), (-4096, -0.5)] {
            let bend = translate(Message::PitchBend(value));
            assert_eq!(bend, Some((NoteKind::PitchBend(expected), 0)), "{value}");
        }
        let pedal = Message::Control {
            controller: 64,
            value: 127,
        };
        let down = NoteKind::Control {
            controller: 64,
            value: 1.0,
        };
        assert_eq!(translate(pedal), Some((down, 0)));
        assert_eq!(translate(Message::ProgramChange(1)), None);
    }

    #[test]
    fn the_newest_session_gets_the_events() {
        let mut engine = Engine::offline(Plan::default(), 48_000.0);
        engine.advance(Duration::from_millis(10));
        let keyboards = Keyboards::none();
        let off = event(Message::NoteOff {
            key: 60,
            velocity: 0,
        });
        keyboards.inject(off);
        let old = keyboards.connect(engine.live_input());
        keyboards.inject(off);
        let new = keyboards.connect(engine.live_input());
        // The old one closes after the new one has been opened.
        assert_eq!(old.iter().count(), 1);
        drop(old);
        keyboards.inject(off);
        let played = new.try_recv().unwrap();
        assert_eq!((played.kind, played.key), (NoteKind::Off, 60));
        assert!(played.heard.is_some());
        drop(new);
        keyboards.inject(off);
        assert!(keyboards.router.target.lock().unwrap().is_none());
    }

    #[test]
    fn every_message_of_a_keyboard_is_counted_also_without_an_instrument() {
        let keyboards = Keyboards::none();
        assert_eq!(keyboards.messages(), 0);
        let (key, velocity) = (60, 100);
        let messages = [
            Message::NoteOn { key, velocity },
            Message::Control {
                controller: 64,
                value: 127,
            },
            // No instrument gets this one.
            Message::ProgramChange(1),
            Message::NoteOff { key, velocity },
        ];
        for (message, count) in messages.into_iter().zip(1..) {
            keyboards.inject(event(message));
            assert_eq!(keyboards.messages(), count);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn without_a_midi_server_there_are_no_inputs_and_the_reason() {
        let keyboards = Keyboards::open();
        assert!(keyboards.inputs().is_empty());
        assert_eq!(
            keyboards.problem(),
            Some(moss_midi_input::MidiError::Unavailable.to_string().as_str())
        );
        let system = if cfg!(windows) { "Windows" } else { "Linux" };
        let expected = format!("MIDI keyboards are not available on {system} yet.");
        assert_eq!(keyboards.problem(), Some(expected.as_str()));
    }
}

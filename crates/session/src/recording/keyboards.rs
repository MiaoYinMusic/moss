//! MIDI keyboards. They stay connected while projects come and go.

use std::sync::{Arc, Mutex, PoisonError, mpsc};

use moss_engine::LiveInput;
use moss_midi::{InputId, InputInfo, MidiEvent};

/// All MIDI inputs of this computer.
///
/// Make it when Moss starts, before any plugin runs: the first one in a process to
/// use CoreMIDI decides who hears of new devices.
pub struct Keyboards {
    router: Arc<Router>,
}

/// Where events go. CoreMIDI's threads use it, so it is locked only for a moment.
#[derive(Default)]
struct Router {
    target: Mutex<Option<Target>>,
}

struct Target {
    live: LiveInput,
    /// For the recording.
    events: mpsc::Sender<MidiEvent>,
}

impl Router {
    fn send(&self, event: MidiEvent) {
        let target = self.target.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(target) = &*target else { return };
        // TODO(part B): `target.live.push(event.host_time, ..)`.
        let _ = &target.live;
        // The session may be closing.
        let _ = target.events.send(event);
    }
}

impl Keyboards {
    /// Connects to all inputs. Without a MIDI server there are none, and
    /// [`problem`](Self::problem) says why.
    pub fn open() -> Self {
        Self::none()
    }

    /// No inputs, for tests. Events come from [`inject`](Self::inject).
    pub fn none() -> Self {
        Self {
            router: Arc::default(),
        }
    }

    pub fn problem(&self) -> Option<&str> {
        None
    }

    pub fn inputs(&self) -> Vec<InputInfo> {
        Vec::new()
    }

    /// Replaces the list of inputs that are not used, also of those that are not
    /// connected now.
    pub fn set_disabled(&self, _ids: &[InputId]) {}

    /// Whether an input has come or gone since the last call.
    pub fn take_changed(&self) -> bool {
        false
    }

    /// Acts as if a keyboard had sent this.
    pub fn inject(&self, event: MidiEvent) {
        self.router.send(event);
    }

    /// Events go to `live` at once, and to the receiver for the recording, until
    /// the next call or [`disconnect`](Self::disconnect).
    pub(crate) fn connect(&self, live: LiveInput) -> mpsc::Receiver<MidiEvent> {
        let (events, receiver) = mpsc::channel();
        self.set_target(Some(Target { live, events }));
        receiver
    }

    pub(crate) fn disconnect(&self) {
        self.set_target(None);
    }

    fn set_target(&self, target: Option<Target>) {
        *(self.router.target.lock()).unwrap_or_else(PoisonError::into_inner) = target;
    }
}

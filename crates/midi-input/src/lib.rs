//! MIDI 1.0 input through CoreMIDI on macOS.
//!
//! Open early, before plugins create MIDI clients. The first client determines
//! which run loop receives setup notifications for the entire process. Moss
//! creates it on a dedicated thread with a CFRunLoop that lives for the
//! process. If another client got there first, its run loop must stay active.
//! Input ports and callbacks belong to the handle and are released on drop.

#[cfg_attr(not(target_os = "macos"), path = "core_midi_linux.rs")]
mod core_midi;
mod message;
#[cfg_attr(not(target_os = "macos"), path = "receive_linux.rs")]
mod receive;
#[cfg(all(test, target_os = "macos"))]
mod tests;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry::{Occupied, Vacant};
use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(not(target_os = "macos"))]
use core_midi::MIDIClientRef;
use core_midi::Source;
#[cfg(target_os = "macos")]
use objc2_core_midi::MIDIClientRef;
use receive::{Callback, Connection};

pub use message::{Message, MidiEvent};

/// CoreMIDI's signed kMIDIPropertyUniqueID, stable across reconnects.
pub type InputId = i32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputInfo {
    pub id: InputId,
    pub name: String,
    /// Empty if the driver supplies no manufacturer.
    pub manufacturer: String,
    pub online: bool,
    /// The user's preference, independent of connectivity.
    pub enabled: bool,
    /// Arrival in mach_absolute_time ticks, or None until the first packet.
    pub last_activity: Option<u64>,
    /// What came last, except that a key was released. Says whether a pedal arrives.
    pub last_message: Option<Message>,
    /// A failed connection leaves other inputs working. Call refresh to retry.
    pub error: Option<MidiError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiError {
    Thread,
    Server(i32),
    Connect {
        id: InputId,
        status: i32,
    },
    #[cfg(not(target_os = "macos"))]
    Unavailable,
}

impl fmt::Display for MidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Thread => write!(f, "Couldn't start MIDI notifications. Restart Moss."),
            Self::Server(status) => write!(
                f,
                "Couldn't reach the MIDI server (OSStatus {status}). Check Audio MIDI Setup and reopen MIDI input."
            ),
            Self::Connect { id, status } => write!(
                f,
                "Couldn't connect to MIDI input {id} (OSStatus {status}). Reconnect the keyboard and refresh MIDI inputs."
            ),
            #[cfg(not(target_os = "macos"))]
            Self::Unavailable if cfg!(windows) => {
                write!(f, "MIDI keyboards are not available on Windows yet.")
            }
            #[cfg(not(target_os = "macos"))]
            Self::Unavailable => write!(f, "MIDI keyboards are not available on Linux yet."),
        }
    }
}

impl std::error::Error for MidiError {}

/// Keeps the input ports connected until dropped.
pub struct MidiInput(Arc<Inner>);

struct Inner {
    client: MIDIClientRef,
    on_event: Callback,
    on_change: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    disabled: Vec<InputId>,
    entries: BTreeMap<InputId, Entry>,
    closed: bool,
}

struct Entry {
    source: Source,
    enabled: bool,
    activity: Arc<Activity>,
    connection: Option<Connection>,
    error: Option<MidiError>,
}

/// What the settings show of an input. Its receive thread writes it.
#[derive(Default)]
struct Activity {
    at: AtomicU64,
    /// Zero until there is one, as `message::voice` reads it.
    word: AtomicU32,
}

impl Entry {
    fn info(&self) -> InputInfo {
        let activity = self.activity.at.load(Ordering::Relaxed);
        let word = self.activity.word.load(Ordering::Relaxed);
        InputInfo {
            id: self.source.id,
            name: self.source.name.clone(),
            manufacturer: self.source.manufacturer.clone(),
            online: self.source.online,
            enabled: self.enabled,
            last_activity: (activity != 0).then_some(activity),
            last_message: message::voice(word).map(|(_, message)| message),
            error: self.error,
        }
    }
}

impl MidiInput {
    /// Opens all online sources. Inspect [InputInfo::error] for individual failures.
    ///
    /// Real events arrive directly on CoreMIDI's receive thread. Synthetic
    /// releases run on the setup thread or the caller disabling/dropping an
    /// input. Keep on_event short, nonblocking and independent of this handle.
    /// Multiple sources can call it concurrently. Neither callback may panic.
    ///
    /// on_change runs after setup or preference changes, outside the settings
    /// lock. Dispatch UI work to the main thread. Activity alone doesn't call it.
    pub fn open(
        on_event: impl Fn(MidiEvent) + Send + Sync + 'static,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, MidiError> {
        let inner = Arc::new(Inner {
            client: core_midi::client()?,
            on_event: Arc::new(on_event),
            on_change: Box::new(on_change),
            state: Mutex::new(State::default()),
        });
        {
            // Subscribe before scanning so a plug during open can't be missed.
            let mut state = inner.state.lock().expect("MIDI settings poisoned");
            core_midi::subscribe(Arc::downgrade(&inner));
            inner.scan(&mut state);
        }
        Ok(Self(inner))
    }

    /// A snapshot with the latest activity of each input, ordered by ID.
    pub fn inputs(&self) -> Vec<InputInfo> {
        let state = self.0.state.lock().expect("MIDI settings poisoned");
        state.entries.values().map(Entry::info).collect()
    }

    /// Replace the whole disabled list, including IDs of unplugged keyboards.
    pub fn set_disabled(&self, ids: &[InputId]) {
        self.0.refresh(Some(ids));
    }

    /// Rescan and retry failed connections. Hot plugging triggers this automatically.
    pub fn refresh(&self) {
        self.0.refresh(None);
    }
}

impl Drop for MidiInput {
    fn drop(&mut self) {
        // A setup notification may temporarily hold a second Arc.
        let mut state = self.0.state.lock().expect("MIDI settings poisoned");
        state.closed = true;
        state.entries.clear();
    }
}

impl Inner {
    fn refresh(&self, disabled: Option<&[InputId]>) {
        let mut state = self.state.lock().expect("MIDI settings poisoned");
        if state.closed {
            return;
        }
        if let Some(ids) = disabled {
            state.disabled = ids.to_vec();
        }
        let changed = self.scan(&mut state);
        drop(state);
        if changed {
            (self.on_change)();
        }
    }

    fn scan(&self, state: &mut State) -> bool {
        state.update(core_midi::sources(), |source, activity| {
            Connection::connect(
                self.client,
                source.endpoint,
                source.id,
                self.on_event.clone(),
                activity,
            )
        })
    }
}

impl State {
    fn update(
        &mut self,
        sources: BTreeMap<InputId, Source>,
        connect: impl Fn(&Source, Arc<Activity>) -> Result<Connection, i32>,
    ) -> bool {
        let mut changed = self.entries.len() != sources.len();
        // Close missing sources before connecting replacements. CoreMIDI can
        // reuse an endpoint handle or change it while keeping the same ID.
        self.entries.retain(|id, _| sources.contains_key(id));
        for (id, source) in sources {
            let enabled = !self.disabled.contains(&id);
            let entry = match self.entries.entry(id) {
                Occupied(slot) => {
                    let entry = slot.into_mut();
                    changed |= entry.source != source || entry.enabled != enabled;
                    if entry.source.endpoint != source.endpoint {
                        entry.connection = None;
                    }
                    entry.source = source;
                    entry.enabled = enabled;
                    entry
                }
                Vacant(slot) => {
                    changed = true;
                    slot.insert(Entry {
                        source,
                        enabled,
                        activity: Arc::default(),
                        connection: None,
                        error: None,
                    })
                }
            };
            let previous_error = entry.error.take();
            if !enabled || !entry.source.online {
                entry.connection = None;
            } else if entry.connection.is_none() {
                match connect(&entry.source, entry.activity.clone()) {
                    Ok(connection) => entry.connection = Some(connection),
                    Err(status) => entry.error = Some(MidiError::Connect { id, status }),
                }
            }
            changed |= previous_error != entry.error;
        }
        changed
    }
}

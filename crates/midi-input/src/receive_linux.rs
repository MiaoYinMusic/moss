//! No MIDI server on Linux and Windows yet: no source can be connected.

use std::sync::Arc;

use super::core_midi::MIDIClientRef;
use super::{Activity, InputId, MidiEvent};

pub(super) type Callback = Arc<dyn Fn(MidiEvent) + Send + Sync>;

pub(super) enum Connection {}

impl Connection {
    pub fn connect(
        _client: MIDIClientRef,
        _endpoint: u32,
        _id: InputId,
        _callback: Callback,
        _activity: Arc<Activity>,
    ) -> Result<Self, i32> {
        Err(0)
    }
}

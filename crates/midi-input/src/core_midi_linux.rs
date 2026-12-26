//! No MIDI server on Linux and Windows yet: opening a client fails and there are no sources.

use std::collections::BTreeMap;
use std::sync::Weak;

use super::{Inner, InputId, MidiError};

pub(super) type MIDIClientRef = u32;

pub(super) fn subscribe(_input: Weak<Inner>) {}

pub(super) fn client() -> Result<MIDIClientRef, MidiError> {
    Err(MidiError::Unavailable)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub id: InputId,
    pub endpoint: u32,
    pub name: String,
    pub manufacturer: String,
    pub online: bool,
}

pub(super) fn sources() -> BTreeMap<InputId, Source> {
    BTreeMap::new()
}

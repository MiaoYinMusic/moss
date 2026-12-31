//! What the pictures in the window of a MIDI effect ask. The player itself answers, with the
//! preset that somebody here tries, the numbers that somebody holds or draws just now, and also
//! if the effect is off.

use moss_project_model::{MidiChain, SlotId};

use crate::Session;

impl Session {
    /// One MIDI effect alone, as it is heard now: [`MidiChain::plays`] says what it makes of notes,
    /// [`MidiChain::lines_from`] where the steps of an arpeggiator begin in the song, and
    /// [`MidiChain::scale`] which tones a Transposer has there. `None` for every other device.
    pub fn midi_chain_of(&self, slot: SlotId) -> Option<MidiChain> {
        let (project, mix) = (self.project(), &self.core.mix);
        let held = |of| mix.held.get(&of).copied();
        project.midi_chain_of(self.slot_heard(slot)?, held, mix.drawn.as_ref())
    }
}

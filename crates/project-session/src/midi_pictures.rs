//! What the pictures in the window of a MIDI effect ask. The player itself answers, with the
//! preset that somebody here tries, the numbers that somebody holds or draws just now, and also
//! if the effect is off.

use moss_project_model::{MidiChain, MidiLines, PlayNote, SlotId, Ticks};

use crate::Session;

impl Session {
    /// What one MIDI effect makes of these notes until this time.
    pub fn midi_preview(&self, slot: SlotId, notes: &[PlayNote], until: Ticks) -> Vec<PlayNote> {
        let chain = self.midi_chain_of(slot);
        chain.map_or_else(Vec::new, |chain| chain.plays(notes, until))
    }

    /// The same as if Chance left nothing out. See [`MidiChain::letting_all`].
    pub fn midi_preview_all(
        &self,
        slot: SlotId,
        notes: &[PlayNote],
        until: Ticks,
    ) -> Vec<PlayNote> {
        let chain = self.midi_chain_of(slot).map(MidiChain::letting_all);
        chain.map_or_else(Vec::new, |chain| chain.plays(notes, until))
    }

    /// Where the steps of an arpeggiator begin in the song, from the last one at or before
    /// `from` on. See [`MidiChain::lines_from`].
    pub fn midi_lines(&self, slot: SlotId, from: Ticks, count: usize) -> Option<MidiLines> {
        self.midi_chain_of(slot)?.lines_from(from, count)
    }

    /// The root and the tones of the scale that a Transposer has at `at`, with the key of the
    /// song there. See [`MidiChain::scale`].
    pub fn midi_scale(&self, slot: SlotId, at: Ticks) -> Option<(u8, u16)> {
        self.midi_chain_of(slot)?.scale(at)
    }

    fn midi_chain_of(&self, slot: SlotId) -> Option<MidiChain> {
        let (project, mix) = (self.project(), &self.core.mix);
        let held = |of| mix.held.get(&of).copied();
        project.midi_chain_of(self.slot_heard(slot)?, held, mix.drawn.as_ref())
    }
}

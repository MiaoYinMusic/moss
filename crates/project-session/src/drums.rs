//! What people and agents do to the Drums in one step: load a kit, give one pad another sound.

pub use moss_instruments::drums::{kit_purpose, knobs_of_pad};
use moss_project_model::{EditError, Editor, Slot, SlotId};

use crate::effects::instrument_of;
use crate::{Instrument, PADS};

/// Whose sound a pad gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadSource {
    /// That of a pad of a kit. The kits are the presets of the Drums, and the first has all pads as
    /// they are in new Drums.
    Kit { kit: usize, pad: usize },
    /// That of another pad here.
    Pad(usize),
}

fn drums(editor: &Editor, slot: SlotId) -> Result<&Slot, EditError> {
    let there = editor.project().slot(slot);
    let there = there.ok_or(EditError::NoSuchSlot(slot))?;
    match instrument_of(&there.device) {
        Some(Instrument::Drums) => Ok(there),
        _ => Err(EditError::WrongKind("choose Drums")),
    }
}

/// Writes knobs as a whole. A value that is there already is written, too: of two people who load
/// two kits at the same time, all hear one of the two and nobody a mixture. A knob that is where
/// new Drums have it goes from the song. What already is as it shall be is no step for Cmd-Z.
fn write(editor: &mut Editor, slot: SlotId, knobs: &[(u16, f64)]) -> Result<(), EditError> {
    let is_usual = |id, value| {
        let knob = Instrument::Drums.parameter(id);
        knob.is_some_and(|knob| knob.default == value)
    };
    let stored = |&(id, value): &(u16, f64)| (id, (!is_usual(id, value)).then_some(value));
    let knobs: Vec<_> = knobs.iter().map(stored).collect();
    let there = &drums(editor, slot)?.knobs;
    if (knobs.iter()).all(|(id, value)| there.get(id) == value.as_ref()) {
        return Ok(());
    }
    editor.set_knobs(slot, &knobs)
}

pub(crate) fn load_kit(editor: &mut Editor, slot: SlotId, index: usize) -> Result<(), EditError> {
    drums(editor, slot)?;
    let kit = kit(index)?;
    editor.group("Load Instrument Preset", |e| write(e, slot, &kit))
}

fn kit(index: usize) -> Result<Vec<(u16, f64)>, EditError> {
    let kit = Instrument::Drums.preset(index);
    kit.ok_or(EditError::OutOfRange("choose a kit in the list"))
}

/// Gives a pad all knobs of another one, from Sound to Choke. The other pads and the knobs of the
/// kit stay, and so do curves. Cmd-Z takes it back.
pub fn set_pad(
    editor: &mut Editor,
    slot: SlotId,
    pad: usize,
    from: PadSource,
) -> Result<(), EditError> {
    let there = drums(editor, slot)?;
    let (PadSource::Kit { pad: other, .. } | PadSource::Pad(other)) = from;
    if pad.max(other) >= PADS.len() {
        return Err(EditError::OutOfRange("choose one of the 16 pads"));
    }
    let stands = |id: u16| {
        let usual = || Instrument::Drums.parameter(id).map(|knob| knob.default);
        there.knobs.get(&id).copied().or_else(usual)
    };
    let kit = match from {
        PadSource::Kit { kit: index, .. } => Some(kit(index)?),
        PadSource::Pad(_) => None,
    };
    let value = |id: u16| match &kit {
        Some(kit) => kit.iter().find(|knob| knob.0 == id).map(|knob| knob.1),
        None => stands(id),
    };
    let ids = knobs_of_pad(pad).into_iter().zip(knobs_of_pad(other));
    let knobs: Vec<_> = ids
        .filter_map(|(id, from)| Some((id, value(from)?)))
        .collect();
    editor.group("Change Pad", |e| write(e, slot, &knobs))
}

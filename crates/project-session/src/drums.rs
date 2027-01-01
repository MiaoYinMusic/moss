//! What people and agents do to the Drums in one step: give one pad another sound. A kit is a
//! preset like that of any other device. A window also finds here what its pictures ask.

pub use moss_instruments::drums::{
    NAMES, Of, PadWave, View, front, knobs_of_pad, pad_corner, pad_filter, pad_wave, pitch, uses,
    velocity_gain, velocity_tone,
};
use moss_project_model::{EditError, Editor, Slot, SlotId};

use crate::effects::{instrument_of, write_as_a_whole};
use crate::{Instrument, PADS};

const LABEL: &str = "Change Pad";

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
        .filter_map(|(id, from)| Some((id, Some(value(from)?))))
        .collect();
    write_as_a_whole(editor, LABEL, slot, &knobs, None, None)
}

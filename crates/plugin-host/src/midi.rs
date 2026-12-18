//! MIDI messages for Audio Units and CLAP, and controller mappings for VST3.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use moss_audio_engine::{NoteEvent, NoteKind};
use vst3::ComPtr;
use vst3::Steinberg::Vst::ControllerNumbers_::{kAfterTouch, kCountCtrlNumber, kPitchBend};
use vst3::Steinberg::Vst::{IEditController, IMidiMapping, IMidiMappingTrait, ParamID, kNoParamId};
use vst3::Steinberg::kResultOk;

pub const CONTROLLERS: usize = kCountCtrlNumber as usize;

/// The VST controller number and its normalised value.
pub fn controller(kind: NoteKind) -> Option<(usize, f64)> {
    let (number, value) = match kind {
        NoteKind::Control { controller, value } if controller < 128 => {
            (usize::from(controller), f64::from(value))
        }
        NoteKind::Pressure(value) => (kAfterTouch as usize, f64::from(value)),
        NoteKind::PitchBend(value) => (kPitchBend as usize, (f64::from(value) + 1.0) * 0.5),
        NoteKind::Control { .. }
        | NoteKind::On { .. }
        | NoteKind::Off
        | NoteKind::Parameter { .. } => return None,
    };
    value.is_finite().then_some((number, value.clamp(0.0, 1.0)))
}

pub struct MidiMapping([AtomicU32; CONTROLLERS]);

impl Default for MidiMapping {
    fn default() -> Self {
        Self([const { AtomicU32::new(kNoParamId) }; CONTROLLERS])
    }
}

impl MidiMapping {
    /// Main thread. Finish every plugin call before publishing any changes.
    pub fn refresh(&self, controller: Option<&ComPtr<IEditController>>) {
        let mut ids = [kNoParamId; CONTROLLERS];
        if let Some(mapping) = controller.and_then(|c| c.cast::<IMidiMapping>()) {
            for (number, slot) in ids.iter_mut().enumerate() {
                let mut id = kNoParamId;
                // SAFETY: main thread, and the result goes into a local.
                let result =
                    unsafe { mapping.getMidiControllerAssignment(0, 0, number as i16, &mut id) };
                if result == kResultOk {
                    *slot = id;
                }
            }
        }
        for (slot, id) in self.0.iter().zip(ids) {
            slot.store(id, Relaxed);
        }
    }

    /// Audio thread. Each assignment is independent.
    pub fn parameter(&self, number: usize) -> Option<ParamID> {
        let id = self.0[number].load(Relaxed);
        (id != kNoParamId).then_some(id)
    }
}

pub(crate) fn message(note: &NoteEvent) -> Option<(u32, u32, u32)> {
    let key = u32::from(note.key & 127);
    let seven = |v: f32| (v.clamp(0., 1.) * 127.).round() as u32;
    Some(match note.kind {
        NoteKind::On { velocity } => (0x90, key, seven(velocity).max(1)),
        NoteKind::Off => (0x80, key, 0),
        NoteKind::Control { controller, value } if controller < 128 => {
            (0xb0, controller.into(), seven(value))
        }
        NoteKind::Pressure(v) => (0xd0, seven(v), 0),
        NoteKind::PitchBend(v) => {
            let bend = ((v.clamp(-1., 1.) + 1.) * 8192.).round().min(16383.) as u32;
            (0xe0, bend & 127, bend >> 7)
        }
        _ => return None,
    })
}

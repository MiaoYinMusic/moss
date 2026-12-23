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

/// The opposite of [`message`], from any channel. `None` for what no device gets.
pub(crate) fn event(offset: u32, [status, a, b]: [u8; 3]) -> Option<NoteEvent> {
    let (a, b) = (a & 127, b & 127);
    let part = |v: u8| f32::from(v) / 127.;
    let (key, kind) = match status & 0xf0 {
        0x90 if b != 0 => (a, NoteKind::On { velocity: part(b) }),
        0x80 | 0x90 => (a, NoteKind::Off),
        0xb0 => {
            let (controller, value) = (a, part(b));
            (0, NoteKind::Control { controller, value })
        }
        0xd0 => (0, NoteKind::Pressure(part(a))),
        0xe0 => {
            let bend = u16::from(b) << 7 | u16::from(a);
            // The same number of steps on each side, so that both ends are reached.
            let half = if bend < 8192 { 8192. } else { 8191. };
            (0, NoteKind::PitchBend((f32::from(bend) - 8192.) / half))
        }
        _ => return None,
    };
    Some(NoteEvent { offset, key, kind })
}

#[test]
fn a_message_becomes_the_same_event_again() {
    let kinds = [
        (60, NoteKind::On { velocity: 1. }),
        (127, NoteKind::Off),
        (0, NoteKind::Pressure(1.)),
        (0, NoteKind::PitchBend(-1.)),
        (0, NoteKind::PitchBend(0.)),
        (0, NoteKind::PitchBend(1.)),
        (
            0,
            NoteKind::Control {
                controller: 64,
                value: 0.,
            },
        ),
    ];
    for (key, kind) in kinds {
        let original = NoteEvent {
            offset: 5,
            key,
            kind,
        };
        let (status, a, b) = message(&original).unwrap();
        // On channel 4.
        let bytes = [status as u8 + 3, a as u8, b as u8];
        assert_eq!(event(5, bytes), Some(original));
    }
    // A strike without velocity is a release.
    assert_eq!(event(0, [0x90, 60, 0]).unwrap().kind, NoteKind::Off);
    assert_eq!(event(0, [0xc0, 1, 0]), None);
}

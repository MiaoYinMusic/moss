//! A song with a Wave Synth in a Moss that does not offer it. This has a file of its own,
//! because the switch is for the whole process.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use freezing::*;
use moss_project_model::TrackKind;
use moss_project_session::{FactoryDevice, Instrument, SlotStatus, offer_wave_synth};
use support::{Rig, peak};

/// As with a device that only a newer Moss has: silent, with its name and a reason, and nothing
/// of it is lost.
#[test]
fn a_song_keeps_a_wave_synth_that_is_not_offered() {
    const UPDATE: &str = "Update Moss to use “Wave Synth”.";
    let wave = FactoryDevice::Instrument(Instrument::WaveSynth);
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    rig.edit(|e| {
        e.turn_knobs(slot, &[(4101, Some(3.0))])?;
        e.set_preset_name(slot, "Rubber Floor")
    })
    .unwrap();
    play_notes(&mut rig, track, 0, BAR);
    rig.tick();

    assert!(!FactoryDevice::known().any(|device| device == wave));
    assert_eq!(FactoryDevice::named("Wave Synth"), None);
    let there = rig.project().slot(slot).unwrap().clone();
    assert_eq!(there.device.name(), "Wave Synth");
    assert_eq!(FactoryDevice::of(&there.device), None);
    let status = SlotStatus::Crashed(UPDATE.into());
    assert_eq!(rig.slot_state(slot).status, status);
    assert_eq!(peak(&listen(&mut rig, 1)), 0.0);
    assert_eq!(rig.freeze_track(track).unwrap_err().to_string(), UPDATE);

    offer_wave_synth();
    rig.open();
    assert_eq!(rig.project().slot(slot).unwrap(), &there);
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 1)) > 0.02);
}

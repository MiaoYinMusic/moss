//! The Wave Synth in a song. It has a file of its own because its switch is for the whole
//! process, and all other tests see Moss without it.

mod support;

use moss_project_model::{Automated, TrackKind};
use moss_project_session::{Instrument, built_in_parameters, modulations, offer_wave_synth};
use support::Rig;

#[test]
fn a_modulation_on_a_curve_has_a_name() {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let device = rig.project().slot(slot).unwrap().device.clone();
    let named = |name| {
        let all = built_in_parameters(&device).unwrap().iter();
        let found = all.chain(modulations(&device)).find(|p| p.name == name);
        Automated::Knob(slot, found.unwrap().id)
    };
    for (of, wanted) in [
        (named("Table"), "1 Wave Synth Osc A Table"),
        (
            named("LFO 1 to Filter Cutoff"),
            "1 Wave Synth LFO 1 to Filter Cutoff",
        ),
    ] {
        rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
        assert_eq!(rig.name_of(of).as_deref(), Some(wanted));
    }
    // Only a newer Moss has it.
    assert_eq!(rig.name_of(Automated::Knob(slot, 65000)), None);
}

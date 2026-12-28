//! The Wave Synth in a song. It has a file of its own because its switch is for the whole
//! process, and all other tests see Moss without it.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use freezing::{bounce, file_of, freeze, read};
use moss_project_model::{Automated, NewNote, TICKS_PER_QUARTER, TrackKind};
use moss_project_session::{Instrument, built_in_parameters, modulations, offer_wave_synth};
use support::{Rig, peak};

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

/// How a song with a note of half a second sounds in a file, and how its track does when it
/// is frozen.
fn files(knobs: &[(u16, Option<f64>)]) -> [Vec<f32>; 2] {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: TICKS_PER_QUARTER,
        key: 60,
        velocity: 100,
    };
    rig.edit(|e| {
        e.turn_knobs(slot, knobs)?;
        let clip = e.add_midi_clip(track, 0, TICKS_PER_QUARTER, "Note")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note])
    })
    .unwrap();
    let song = bounce(&mut rig);
    freeze(&mut rig, track).unwrap();
    [song, read(&file_of(&rig, track))]
}

/// Between these seconds.
fn part(file: &[f32], from: f64, to: f64) -> &[f32] {
    let [from, to] = [from, to].map(|time| 2 * (time * 48000.) as usize);
    &file[from.min(file.len())..to.min(file.len())]
}

#[test]
fn the_reverb_inside_is_not_cut_off() {
    let dry = files(&[]);
    let wet = files(&[(6400, Some(1.)), (6404, Some(5.)), (6408, Some(50.))]);
    for (dry, wet) in dry.iter().zip(&wet) {
        assert_eq!(peak(part(dry, 1.5, 60.)), 0.);
        // It loses 60 dB in 5 seconds, and the file ends where it is at -90 dB.
        assert!(peak(part(wet, 4.5, 5.5)) > 1e-4);
        let end = &wet[wet.len() - 9600..];
        assert!(peak(end) > 0. && peak(end) < 1e-4, "{}", peak(end));
    }
}

#[test]
fn a_late_echo_inside_is_not_cut_off() {
    // A whole note with a dot, which is three seconds, and nothing of the note itself.
    let echo = [(6300, 1.), (6303, 20.), (6305, 0.), (6309, 100.)];
    for file in files(&echo.map(|(id, value)| (id, Some(value)))) {
        // That is longer than a file waits for more.
        assert_eq!(peak(part(&file, 0., 2.9)), 0.);
        assert!(peak(part(&file, 3.1, 3.4)) > 0.01);
        assert_eq!(peak(part(&file, 4.5, 60.)), 0.);
    }
}

/// There the song stands still, and the engine says that it is somewhere else.
#[test]
fn the_end_of_a_bounce_leaves_no_hole() {
    for effect in [6100, 6200] {
        let [song, frozen] = files(&[(4304, Some(1000.)), (effect, Some(1.))]);
        assert!(peak(part(&song, 0.5, 0.6)) > 0.01);
        assert!(song == frozen, "{effect}");
    }
}

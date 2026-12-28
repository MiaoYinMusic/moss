//! Check the knobs and modulations of the Wave Synth.

use moss_instruments::Instrument::{self, WaveSynth};
use moss_instruments::offer_wave_synth;
use moss_instruments::wave::{Part, SOURCES, TARGETS, pair, pair_parameters, unpair};
use moss_sound_kit::{Kind, Parameter};
use std::collections::BTreeSet;

fn title(p: &Parameter) -> String {
    format!("{} {}", p.group, p.name).trim().into()
}

/// The only test here that turns the switch, because all of them share it.
#[test]
fn number_3_answers_only_after_somebody_has_asked_for_it() {
    assert_eq!(Instrument::known().len(), 3);
    assert_eq!(Instrument::from_number(3), None);
    offer_wave_synth();
    assert_eq!(Instrument::known(), Instrument::ALL);
    assert_eq!(Instrument::from_number(3), Some(WaveSynth));
    for (number, instrument) in Instrument::ALL.into_iter().enumerate() {
        assert_eq!(usize::from(instrument.number()), number);
    }
    assert_eq!(WaveSynth.name(), "Wave Synth");
}

#[test]
fn every_id_is_free_and_named_once() {
    let knobs = WaveSynth.parameters();
    let pairs = pair_parameters();
    assert_eq!([knobs.len(), pairs.len()], [410, 17 * 80 * 3]);
    let all = || knobs.iter().chain(pairs);
    assert!(all().map(|p| p.id).is_sorted_by(|a, b| a < b));
    assert_eq!(all().map(title).collect::<BTreeSet<_>>().len(), 410 + 4080);
    for p in all() {
        // A song keeps a knob in the field 1000 + id, which ends at 65535. The other
        // instruments and the MIDI effects have the ids from 2000 to 3999.
        assert!((4000..64536).contains(&p.id), "{}", p.id);
        assert_eq!(WaveSynth.parameter(p.id), Some(p));
        // The default can be reached, and is what comes back.
        assert_eq!(p.clamp(p.default), p.default, "{}", title(p));
        assert!((p.from_unit(p.to_unit(p.default)) - p.default).abs() < 1e-9);
    }
    for id in [0, 2000, 3999, 4007, 4116, 4999, 16383, 16387, 33087, 65535] {
        assert_eq!(WaveSynth.parameter(id), None, "{id}");
    }
}

/// Some of the table, so that nobody moves a knob by accident.
#[test]
fn knobs_stand_where_the_design_puts_them() {
    for (id, name, default) in [
        (4000, "Level", "−12 dB"),
        (4013, "Macro 4", "0 %"),
        (4100, "Osc A On", "On"),
        (4101, "Osc A Table", "Basic Shapes"),
        (4115, "Osc A Level", "70 %"),
        (4130, "Osc B On", "Off"),
        (4137, "Osc B Fine", "0 ct"),
        (4162, "Sub Octave", "−1"),
        (4171, "Noise Color", "White"),
        (4202, "Filter Cutoff", "20.08 kHz"),
        (4210, "Filter Noise", "On"),
        (4303, "Env 1 Sustain", "100 %"),
        (4323, "Env 2 Sustain", "0 %"),
        (4344, "Env 3 Release", "30 ms"),
        (4403, "LFO 1 Note", "1/4"),
        (4504, "LFO 2 Mode", "Retrigger"),
        (4610, "LFO 3 Point 1 On", "Off"),
        (4773, "LFO 4 Point 16 Curve", "0 %"),
        (6003, "Drive Amount", "12 dB"),
        (6102, "Chorus Rate", "0.5 Hz"),
        (6204, "Phaser Center", "800 Hz"),
        (6303, "Delay Note", "1/8"),
        (6401, "Reverb Place", "70"),
        (6506, "EQ High Frequency", "8 kHz"),
        (6607, "Compressor Mix", "100 %"),
    ] {
        let p = WaveSynth.parameter(id).unwrap();
        assert_eq!(
            (title(p).as_str(), p.text(p.default).as_str()),
            (name, default)
        );
    }
}

/// The audio thread knows the way from a position to a value only for these. Effects of the
/// mixer get the position and find the value themselves.
#[test]
fn curved_ranges_have_a_ratio_of_a_power_of_two() {
    let of_the_mixer = ["Delay", "Reverb", "EQ", "Compressor"];
    let mut curved = 0;
    for p in WaveSynth.parameters().iter().chain(pair_parameters()) {
        let Kind::Range { min, mid, max, .. } = p.kind else {
            continue;
        };
        let ratio = (max - mid) / (mid - min);
        if ratio != 1. && !of_the_mixer.contains(&p.group) {
            curved += 1;
            assert!(ratio.log2().fract() == 0., "{} has {ratio}", title(p));
        }
    }
    // Glide, Cutoff, Center, four times three envelopes, four LFOs, Chorus and Phaser.
    assert_eq!(curved, 3 + 12 + 4 + 2);
}

#[test]
fn pairs_go_there_and_back() {
    let mut ids = pair_parameters().iter().map(|p| p.id);
    for source in 0..SOURCES.len() {
        for target in 0..TARGETS.len() {
            for part in Part::ALL {
                let id = pair(source, target, part);
                assert_eq!(unpair(id), Some((source, target, part)));
                assert_eq!(ids.next(), Some(id));
            }
        }
    }
    assert_eq!(ids.next(), None);
    let cutoff = TARGETS.iter().position(|id| *id == 4202).unwrap();
    let names = |source: &str| {
        let source = SOURCES.iter().position(|name| *name == source).unwrap();
        Part::ALL.map(|part| {
            let p = WaveSynth.parameter(pair(source, cutoff, part)).unwrap();
            (title(p), p.text(p.default))
        })
    };
    let wanted = |names: [(&str, &str); 3]| names.map(|(name, value)| (name.into(), value.into()));
    assert_eq!(
        names("LFO 1"),
        wanted([
            ("LFO 1 to Filter Cutoff", "0 %"),
            ("LFO 1 to Filter Cutoff Both Directions", "On"),
            ("LFO 1 to Filter Cutoff Via", "Off"),
        ])
    );
    assert_eq!(names("Env 2")[1].1, "Off");
    // The first source is 1, because 0 is none.
    let via = WaveSynth.parameter(pair(0, 0, Part::Via)).unwrap();
    assert_eq!(via.parse("Env 1"), Some(1.));
    assert_eq!(via.parse("Random"), Some(17.));
    // What comes later has its place.
    for (source, target) in [(17, 0), (31, 255), (0, 80)] {
        assert_eq!(unpair(pair(source, target, Part::Amount)), None);
    }
    assert!(pair(31, 255, Part::Via) < 64536);
}

#[test]
fn every_range_is_a_target_or_on_the_list_of_exceptions() {
    // They have whole steps, belong to the start of a note, or are where a person sorts,
    // draws and moves by hand.
    let never = [
        "Voices",
        "Bend Range",
        "Velocity",
        "Octave",
        "Semitone",
        "Unison",
        "Phase",
        "Random Phase",
        "Place",
    ];
    let targets: Vec<_> = (WaveSynth.parameters().iter())
        .filter(|p| matches!(p.kind, Kind::Range { .. }))
        .filter(|p| !never.contains(&p.name))
        .filter(|p| !p.name.starts_with("Macro ") && !p.name.starts_with("Point "))
        .map(|p| p.id)
        .collect();
    // While there is no newer version, they have the order of the knobs.
    assert_eq!(targets, TARGETS);
}

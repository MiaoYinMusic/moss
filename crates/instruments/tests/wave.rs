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
    assert_eq!([knobs.len(), pairs.len()], [411, 17 * 85 * 3]);
    let all = || knobs.iter().chain(pairs);
    assert!(all().map(|p| p.id).is_sorted_by(|a, b| a < b));
    assert_eq!(all().map(title).collect::<BTreeSet<_>>().len(), 411 + 4335);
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

/// Songs store these numbers, names and orders. A line may be added, but none may change.
/// `catalog.txt` has the knobs of what everybody can see.
#[test]
fn songs_find_everything_where_they_left_it() {
    let line = |p: &Parameter| {
        let kind = match p.kind {
            Kind::Range {
                min,
                mid,
                max,
                unit,
            } => format!("range {min} {mid} {max} {unit:?}"),
            Kind::Switch => "switch".into(),
            Kind::Choice(items) => format!("choice {items:?}"),
            Kind::List { items, room } => format!("list {room} {items:?}"),
        };
        format!("{}|{}|{}|{kind}|{}", p.id, p.name, p.group, p.default)
    };
    let knob = |id| WaveSynth.parameter(id).unwrap();
    let mut table: Vec<_> = WaveSynth.parameters().iter().map(line).collect();
    table.push("[Targets]".into());
    table.extend(
        (TARGETS.iter().enumerate()).map(|(i, id)| format!("{i}|{id}|{}", title(knob(*id)))),
    );
    table.push("[Sources, each with its way to the first target]".into());
    for (i, source) in SOURCES.iter().enumerate() {
        table.push(format!("{i}|{source}"));
        table.extend(Part::ALL.map(|part| line(knob(pair(i, 0, part)))));
    }
    let expected: Vec<_> = include_str!("wave.txt").lines().collect();
    if table != expected {
        println!("{}", table.join("\n"));
    }
    for (line, expected) in table.iter().zip(&expected) {
        assert_eq!(line, expected);
    }
    assert_eq!(table.len(), expected.len());
}

/// A point of a curve counts the places of a menu. If a menu had only as many as it has items,
/// one more would move every point to another item.
#[test]
fn every_menu_has_room_for_more_items() {
    let mut menus = 0;
    for p in WaveSynth.parameters().iter().chain(pair_parameters()) {
        let Some(items) = p.items() else {
            continue;
        };
        let Kind::List { room, .. } = p.kind else {
            panic!("{} can never get another item", title(p));
        };
        // Via has one place for each of the 32 sources that a song can hold, and one for none.
        let is_via = p.name.ends_with(" Via");
        assert!(if is_via {
            room == 33
        } else {
            room.is_power_of_two()
        });
        assert!(items.len() < room.into(), "{} is full", title(p));
        menus += usize::from(!is_via);
    }
    // Play Mode, two each of the oscillators, Sub, Noise, Filter, three each of the LFOs, Drive,
    // Delay and Reverb.
    assert_eq!(menus, 1 + 2 * 2 + 3 + 3 * 4 + 3);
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
    // Glide, Cutoff, Center, four times three envelopes, four LFOs, two of the Chorus, and Phaser.
    assert_eq!(curved, 3 + 12 + 4 + 3);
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
    for (source, target) in [(17, 0), (31, 255), (0, 85)] {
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
    // Where an LFO begins and the Low Cut of the Chorus came later, so they are behind the others.
    let later = [4405, 4505, 4605, 4705, 6106];
    let targets: Vec<_> = (WaveSynth.parameters().iter())
        .filter(|p| matches!(p.kind, Kind::Range { .. }))
        .filter(|p| !never.contains(&p.name))
        .filter(|p| !p.name.starts_with("Macro ") && !p.name.starts_with("Point "))
        .map(|p| p.id)
        .filter(|id| !later.contains(id))
        .chain(later)
        .collect();
    assert_eq!(targets, TARGETS);
}

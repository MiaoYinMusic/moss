//! Preset files, loading and concurrent edits without a window or a sound card.

mod support;

use std::fs;
use std::path::Path;

use moss_project_model::{
    Automated, BuiltIn, Clock, Device, DrawnSteps, Editor, MIDI_STEPS, Person, PersonId, SlotId,
    StepLane, TrackKind, UndoScope,
};
use moss_project_session::instrument_presets::{
    InstrumentPreset, PresetsOfSlots, Sound, checked, load, load_with,
};
use moss_project_session::wave_synth::{Part, pair, unpair};
use moss_project_session::{Effect, FactoryDevice, Instrument, MidiEffect, Session};
use support::{Rig, insert_preset_device as insert};

const DELAY: FactoryDevice = FactoryDevice::Fx(Effect::Delay);
const EQ: FactoryDevice = FactoryDevice::Fx(Effect::Eq);
const REVERB: FactoryDevice = FactoryDevice::Fx(Effect::Reverb);
const CHORD: FactoryDevice = FactoryDevice::Midi(MidiEffect::Chord);
const WAVE: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);

fn editor(name: &str, session: u64) -> Editor {
    let person = Person {
        id: PersonId::from_raw(session.into()),
        name: name.into(),
        colour: None,
    };
    Editor::with_session(person, session << 40, Clock::fixed(1000))
}

fn sound(editor: &Editor, slot: SlotId) -> Sound {
    Sound::of(editor.project(), editor.project().slot(slot).unwrap())
}

fn remove(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|error| error.to_string())
}

#[test]
fn a_factory_group_is_refused_when_saving_a_preset_of_your_own() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, EQ);
    let before = sound(rig.editor(), slot);
    let failed = rig.save_instrument_preset(slot, "Clear", "Vocals", None, false);
    assert!(failed.is_err());
    assert_eq!(sound(rig.editor(), slot), before);
    let presets = rig.instrument_presets();
    assert!(presets.named(EQ, "Clear").is_err());
}

#[test]
fn a_preset_loads_in_another_song_and_one_undo_restores_the_slot() {
    let mut rig = Rig::new("Anna");
    let devices = [(DELAY, 3, 60.), (EQ, 0, 3.), (CHORD, 3012, 3.)];
    for (device, knob, value) in devices {
        let slot = insert(&mut rig, device);
        rig.turn_knobs(slot, &[(knob, Some(value))]).unwrap();
        rig.save_instrument_preset(slot, "Evening", "", None, false)
            .unwrap();
    }

    let other = rig.folder().join("Other.moss");
    Session::create(&other, rig.setup())
        .unwrap()
        .close()
        .unwrap();
    rig.open_song(&other);
    let presets = rig.instrument_presets();
    let read = PresetsOfSlots::new(presets.clone());
    for (device, knob, value) in devices {
        let slot = insert(&mut rig, device);
        let before = sound(rig.editor(), slot);
        let preset = presets.named(device, "Evening").unwrap();
        rig.load_instrument_preset(slot, &preset).unwrap();
        let loaded = rig.project().slot(slot).unwrap();
        assert_eq!(loaded.knobs[&knob], value);
        assert_eq!(loaded.preset, "Evening");
        assert_eq!(read.of(rig.project(), loaded), Some((&preset, false)));
        assert_eq!(
            rig.editor().undo_label(UndoScope::Edits),
            Some("Load Preset")
        );
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(sound(rig.editor(), slot), before);
    }
}

#[test]
fn a_per_key_chord_preset_plays_the_same_pitches_in_another_slot() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, CHORD);
    rig.set_midi_chord(slot, 60, &[60, 64, 67]).unwrap();
    rig.save_instrument_preset(slot, "Open", "", None, false)
        .unwrap();
    let preset = rig.instrument_presets().named(CHORD, "Open").unwrap();
    let pitches = |rig: &Rig, slot| -> Vec<_> {
        let knobs = &rig.project().slot(slot).unwrap().knobs;
        let pitches = knobs.range(3100..3868);
        pitches.map(|(&id, &value)| (id, value)).collect()
    };
    let wanted = pitches(&rig, slot);
    assert_eq!(wanted.len(), 3);

    let fresh = insert(&mut rig, CHORD);
    rig.load_instrument_preset(fresh, &preset).unwrap();
    assert_eq!(pitches(&rig, fresh), wanted);

    // Another chord goes, also on keys that the preset does not have.
    rig.set_midi_chord(slot, 60, &[60, 67]).unwrap();
    rig.set_midi_chord(slot, 62, &[62, 65]).unwrap();
    let edited = |rig: &Rig| preset.differs_from(&sound(rig.editor(), slot));
    assert!(edited(&rig));
    let before = sound(rig.editor(), slot);
    rig.try_preset(slot, Some(&preset)).unwrap();
    let heard = Sound::of(rig.project(), rig.slot_heard(slot).unwrap());
    assert!(!preset.differs_from(&heard));
    assert_eq!(sound(rig.editor(), slot), before);
    rig.keep_tried().unwrap();
    assert_eq!(pitches(&rig, slot), wanted);
    assert!(!edited(&rig));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(sound(rig.editor(), slot), before);
}

#[test]
fn a_pitch_that_is_no_note_makes_a_file_damaged() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, CHORD);
    rig.set_midi_chord(slot, 60, &[60, 64, 67]).unwrap();
    rig.save_instrument_preset(slot, "Open", "", None, false)
        .unwrap();
    let presets = rig.instrument_presets();
    let file = presets.files(CHORD).join("Open.mosspreset");
    let text = fs::read_to_string(&file).unwrap();
    for wrong in ["-1", "128"] {
        let changed = text.replace("\n3460 60\n", &format!("\n3460 {wrong}\n"));
        assert_ne!(changed, text);
        fs::write(&file, changed).unwrap();
        let preset = presets.named(CHORD, "Open").unwrap();
        let why = preset.sound().unwrap_err().to_string();
        assert!(why.contains("is damaged"), "{why}");
    }
}

#[test]
fn a_transposing_chord_preset_leaves_the_pitches_of_the_keys() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, CHORD);
    rig.set_midi_chord(slot, 60, &[60, 64, 67]).unwrap();
    rig.load_preset(slot, 0).unwrap();
    let loaded = rig.project().slot(slot).unwrap();
    assert_eq!(loaded.knobs.range(3100..3868).count(), 3);
    rig.save_instrument_preset(slot, "Close", "", None, false)
        .unwrap();
    let preset = rig.instrument_presets().named(CHORD, "Close").unwrap();
    assert!(preset.sound().unwrap().values.keys().all(|id| *id < 3100));
}

#[test]
fn the_reverb_preset_uses_the_strip_routing_and_ignores_automation() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, REVERB);
    let track = rig.project().slot(slot).unwrap().track;
    rig.turn_knobs(slot, &[(11, Some(40.))]).unwrap();
    rig.save_instrument_preset(slot, "Space", "", None, false)
        .unwrap();
    let preset = rig.instrument_presets().named(REVERB, "Space").unwrap();
    let bus = rig
        .edit(|e| {
            let bus = e.add_track(TrackKind::Bus, "Return", None)?;
            e.add_send(track, bus)?;
            e.move_slot(slot, bus, 0)?;
            Ok(bus)
        })
        .unwrap();
    let edited = |rig: &Rig| preset.differs_from(&sound(rig.editor(), slot));
    let levels = |rig: &Rig| {
        let slot = rig.project().slot(slot).unwrap();
        [10, 11].map(|id| Session::standing_knob(slot, id).unwrap())
    };
    assert!(!edited(&rig), "nobody has turned a knob");
    rig.load_instrument_preset(slot, &preset).unwrap();
    assert_eq!(levels(&rig), [0., 100.]);
    assert!(!edited(&rig));

    let dry = Automated::Knob(slot, 10);
    rig.edit(|e| e.add_points(dry, &[(0, 1.)])).unwrap();
    assert!(!edited(&rig));
    rig.edit(|e| e.set_output(&[track], bus)).unwrap();
    assert!(
        !edited(&rig),
        "a track that plays into the bus turns no knob"
    );
    rig.undo(UndoScope::Edits).unwrap();
    assert!(!edited(&rig));

    rig.edit(|e| e.move_slot(slot, track, 0)).unwrap();
    assert!(edited(&rig));
    rig.load_instrument_preset(slot, &preset).unwrap();
    assert_eq!(levels(&rig), [100., 40.]);
    assert!(!edited(&rig));
    assert!(rig.project().curve(dry).is_some());
}

#[test]
fn a_preset_saved_on_a_bus_of_sends_keeps_its_wet_level() {
    let mut rig = Rig::new("Anna");
    let bus = rig
        .edit(|e| e.add_track(TrackKind::Bus, "Return", None))
        .unwrap();
    let slot = rig.insert_effect(bus, Effect::Reverb, None).unwrap();
    rig.turn_knobs(slot, &[(11, Some(40.))]).unwrap();
    rig.save_instrument_preset(slot, "Far", "", None, false)
        .unwrap();
    let preset = rig.instrument_presets().named(REVERB, "Far").unwrap();
    let there = rig.project().slot(slot).unwrap();
    let fitted = InstrumentPreset::fitted(rig.project(), there);
    assert!(!fitted.is_empty());
    assert!(!preset.differs_from(&sound(rig.editor(), slot)));
    rig.turn_knobs(slot, &[(11, Some(70.))]).unwrap();
    rig.load_instrument_preset(slot, &preset).unwrap();
    let loaded = sound(rig.editor(), slot);
    assert_eq!((loaded.knobs[&10], loaded.knobs[&11]), (0., 40.));
    // The levels that others get here are an edit of this one.
    rig.turn_knobs(slot, &[(11, Some(100.))]).unwrap();
    assert!(preset.differs_from(&sound(rig.editor(), slot)));
}

#[test]
fn a_second_load_writes_nothing() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, DELAY);
    rig.turn_knobs(slot, &[(3, Some(60.))]).unwrap();
    rig.save_instrument_preset(slot, "Evening", "", None, false)
        .unwrap();
    rig.turn_knobs(slot, &[(3, Some(40.))]).unwrap();
    let preset = rig.instrument_presets().named(DELAY, "Evening").unwrap();
    rig.load_instrument_preset(slot, &preset).unwrap();
    let document = rig.editor().document().clone();
    let steps = rig.editor().history().len();
    rig.load_instrument_preset(slot, &preset).unwrap();
    assert_eq!(rig.editor().document(), &document);
    assert_eq!(rig.editor().history().len(), steps);
}

#[test]
fn both_people_get_the_whole_preset_that_wins_a_concurrent_load() {
    let rig = Rig::new("Mei");
    let presets = rig.instrument_presets();
    let mut anna = editor("Anna", 8);
    let mut ben = editor("Ben", 7);
    let track = anna.add_track(TrackKind::Audio, "Lead", None).unwrap();
    let effect = Effect::Reverb;
    let device = Device::BuiltIn(BuiltIn {
        effect: effect.number(),
        name: effect.name().into(),
    });
    let slot = anna.add_slot(track, device, None, None).unwrap();
    anna.turn_knobs(slot, &[(2, Some(4.)), (10, Some(55.)), (11, Some(90.))])
        .unwrap();
    presets
        .save(&mut anna, slot, "Long", "", None, false)
        .unwrap();
    anna.turn_knobs(slot, &[(2, Some(3.)), (10, Some(80.)), (11, None)])
        .unwrap();
    presets
        .save(&mut anna, slot, "Room", "", None, false)
        .unwrap();
    // Room already has the same name and Dry as the slot. Wet is unset.
    anna.turn_knobs(slot, &[(2, Some(6.))]).unwrap();
    let base: Vec<_> = (1..)
        .zip(anna.take_outgoing().into_iter().chain(ben.take_outgoing()))
        .collect();
    anna.receive(base.clone()).unwrap();
    ben.receive(base.clone()).unwrap();

    let room = presets.named(REVERB, "Room").unwrap();
    let long = presets.named(REVERB, "Long").unwrap();
    load(&mut anna, slot, &room).unwrap();
    load(&mut ben, slot, &long).unwrap();
    let wanted = sound(&anna, slot);
    assert_eq!(wanted.name, "Room");
    assert_eq!(wanted.knobs.get(&10), Some(&80.));
    assert_eq!(wanted.knobs.get(&11), None);
    assert_ne!(wanted, sound(&ben, slot));
    let annas = anna.take_outgoing();
    let bens = ben.take_outgoing();
    assert_eq!((annas.len(), bens.len()), (1, 1));
    assert!(annas[0].id > bens[0].id);
    let loads: Vec<_> = (base.len() as u64 + 1..)
        .zip(bens.into_iter().chain(annas))
        .collect();
    anna.receive(loads.clone()).unwrap();
    ben.receive(loads).unwrap();
    assert_eq!(sound(&anna, slot), wanted);
    assert_eq!(sound(&ben, slot), wanted);
}

/// The song between the first two loads would come back without the load of the other person.
#[test]
fn an_older_load_in_the_history_never_takes_a_load_of_somebody_else_along() {
    let rig = Rig::new("Mei");
    let presets = rig.instrument_presets();
    let mut people = [editor("Anna", 8), editor("Ben", 7)];
    let mut number = 0;
    let mut sync = |people: &mut [Editor; 2]| {
        let changes = people.iter_mut().flat_map(|it| it.take_outgoing());
        let changes: Vec<_> = (number + 1..).zip(changes).collect();
        number += changes.len() as u64;
        for editor in people {
            editor.receive(changes.clone()).unwrap();
        }
    };
    let anna = &mut people[0];
    let track = anna.add_track(TrackKind::Audio, "Lead", None).unwrap();
    let device = Device::BuiltIn(BuiltIn {
        effect: Effect::Delay.number(),
        name: Effect::Delay.name().into(),
    });
    let slot = anna.add_slot(track, device, None, None).unwrap();
    let [first, second, third] =
        [("One", 30.), ("Two", 40.), ("Three", 60.)].map(|(name, value)| {
            anna.turn_knobs(slot, &[(3, Some(value))]).unwrap();
            presets.save(anna, slot, name, "", None, false).unwrap();
            presets.named(DELAY, name).unwrap()
        });
    anna.turn_knobs(slot, &[(3, None)]).unwrap();
    sync(&mut people);
    let mut steps = Vec::new();
    for (person, preset) in [(0, &first), (1, &second), (0, &third)] {
        load(&mut people[person], slot, preset).unwrap();
        steps.push(people[person].history().last().unwrap().id);
        sync(&mut people);
    }
    let before = sound(&people[0], slot);
    assert_eq!(before.name, "Three");

    let refused = people[0].undo_changes(&[steps[0]]).unwrap_err();
    assert!(refused.to_string().contains("Ben"), "{refused}");
    assert_eq!(sound(&people[0], slot), before);
    people[0].undo_changes(&[steps[2]]).unwrap();
    sync(&mut people);
    for editor in &people {
        let now = sound(editor, slot);
        assert_eq!((now.name.as_str(), now.knobs[&3]), ("Two", 40.));
    }
}

/// Neither preset says anything about the key that only the other one has.
#[test]
fn both_people_get_the_pitches_of_the_per_key_preset_that_wins() {
    let rig = Rig::new("Mei");
    let presets = rig.instrument_presets();
    let mut anna = editor("Anna", 8);
    let mut ben = editor("Ben", 7);
    let track = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    for (name, key) in [("Low", 60), ("High", 62)] {
        let slot = anna
            .insert_midi_effect(track, MidiEffect::Chord, None)
            .unwrap();
        anna.set_midi_chord(slot, key, &[key, key + 4, key + 7])
            .unwrap();
        presets
            .save(&mut anna, slot, name, "", None, false)
            .unwrap();
    }
    let slot = anna
        .insert_midi_effect(track, MidiEffect::Chord, None)
        .unwrap();
    let base: Vec<_> = (1..)
        .zip(anna.take_outgoing().into_iter().chain(ben.take_outgoing()))
        .collect();
    anna.receive(base.clone()).unwrap();
    ben.receive(base.clone()).unwrap();

    load(&mut anna, slot, &presets.named(CHORD, "High").unwrap()).unwrap();
    load(&mut ben, slot, &presets.named(CHORD, "Low").unwrap()).unwrap();
    let wanted = sound(&anna, slot);
    let loads: Vec<_> = (base.len() as u64 + 1..)
        .zip(ben.take_outgoing().into_iter().chain(anna.take_outgoing()))
        .collect();
    anna.receive(loads.clone()).unwrap();
    ben.receive(loads).unwrap();
    assert_eq!(sound(&anna, slot), wanted);
    assert_eq!(sound(&ben, slot), wanted);
}

/// Only one of the two says which source turns the amount up.
#[test]
fn both_people_get_a_modulation_as_the_preset_that_wins_has_it() {
    moss_project_session::offer_wave_synth();
    let rig = Rig::new("Mei");
    let presets = rig.instrument_presets();
    let ours = presets.named(WAVE, "Rubber Floor").unwrap();
    let is_amount = |id: u16| unpair(id).is_some_and(|(.., part)| part == Part::Amount);
    let (amount, _) = ours.knobs().into_iter().find(|it| is_amount(it.0)).unwrap();
    let (source, target, _) = unpair(amount).unwrap();
    let via = pair(source, target, Part::Via);
    for (annas, bens) in [(8, 7), (7, 8)] {
        let (mut anna, mut ben) = (editor("Anna", annas), editor("Ben", bens));
        let mut add = || {
            let track = anna.add_track(TrackKind::Instrument, "Bass", None).unwrap();
            let device = Device::Instrument {
                number: Instrument::WaveSynth.number(),
                name: Instrument::WaveSynth.name().into(),
            };
            anna.add_slot(track, device, None, None).unwrap()
        };
        let (slot, other) = (add(), add());
        anna.turn_knobs(other, &[(amount, Some(30.)), (via, Some(9.))])
            .unwrap();
        presets
            .save(&mut anna, other, "Turned Up", "Bass", None, true)
            .unwrap();
        let base: Vec<_> = (1..)
            .zip(anna.take_outgoing().into_iter().chain(ben.take_outgoing()))
            .collect();
        anna.receive(base.clone()).unwrap();
        ben.receive(base.clone()).unwrap();

        load(&mut anna, slot, &ours).unwrap();
        load(&mut ben, slot, &presets.named(WAVE, "Turned Up").unwrap()).unwrap();
        let wanted = match annas > bens {
            true => sound(&anna, slot),
            false => sound(&ben, slot),
        };
        assert_eq!(wanted.knobs.get(&via), (annas < bens).then_some(&9.));
        let mut loads = [anna.take_outgoing(), ben.take_outgoing()].concat();
        loads.sort_by_key(|change| change.id);
        let loads: Vec<_> = (base.len() as u64 + 1..).zip(loads).collect();
        anna.receive(loads.clone()).unwrap();
        ben.receive(loads).unwrap();
        assert_eq!(sound(&anna, slot), wanted);
        assert_eq!(sound(&ben, slot), wanted);
    }
}

/// Alone, Scale switches off More Scales. The preset has that on.
#[test]
fn a_scale_that_is_given_with_a_preset_is_the_one_that_counts() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, FactoryDevice::Midi(MidiEffect::Transposer));
    let device = FactoryDevice::Midi(MidiEffect::Transposer);
    let preset = rig
        .instrument_presets()
        .named(device, "Harmonic Minor")
        .unwrap();
    let (scale, more) = MidiEffect::SCALES;
    let stands = |rig: &Rig| {
        let slot = rig.project().slot(slot).unwrap();
        [scale, more].map(|id| Session::standing_knob(slot, id).unwrap())
    };
    rig.load_instrument_preset(slot, &preset).unwrap();
    assert_ne!(stands(&rig)[1], 0.);
    for (given, wanted) in [
        (vec![(scale, Some(1.))], [1., 0.]),
        (vec![(scale, Some(1.)), (more, Some(5.))], [1., 5.]),
    ] {
        rig.edit(|e| {
            load_with(e, slot, &preset, &given).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(stands(&rig), wanted);
    }
}

#[test]
fn the_other_devices_file_is_refused_and_extra_text_survives_a_save() {
    let mut rig = Rig::new("Anna");
    let delay = insert(&mut rig, DELAY);
    let reverb = insert(&mut rig, REVERB);
    rig.save_instrument_preset(delay, "Air", "", Some("Short echoes"), false)
        .unwrap();
    let presets = rig.instrument_presets();
    let preset = presets.named(DELAY, "Air").unwrap();
    let file = preset.file().unwrap();
    let text = fs::read_to_string(file)
        .unwrap()
        .replace("\nend\n", "\ncolour 5\n  pale\nend\n");
    fs::write(file, text).unwrap();
    rig.save_instrument_preset(delay, "Air", "", None, true)
        .unwrap();
    let read = presets.named(DELAY, "Air").unwrap();
    assert_eq!(read.good_for(), "Short echoes");
    assert_eq!(read.sound().unwrap().unknown, ["colour 5", "  pale"]);
    assert!(
        fs::read_to_string(file)
            .unwrap()
            .contains("\ncategory \ngood_for Short echoes\n")
    );

    let folder = presets.files(REVERB);
    fs::create_dir_all(&folder).unwrap();
    let wrong = folder.join("Air.mosspreset");
    fs::copy(file, &wrong).unwrap();
    let before = sound(rig.editor(), reverb);
    let other = presets.named(REVERB, "Air").unwrap();
    let error = rig
        .load_instrument_preset(reverb, &other)
        .unwrap_err()
        .to_string();
    assert!(error.contains("belongs to another device"), "{error}");
    assert!(rig.load_instrument_preset(reverb, &read).is_err());
    assert_eq!(sound(rig.editor(), reverb), before);
    assert!(
        rig.save_instrument_preset(reverb, "Air", "", None, true)
            .is_err()
    );
    assert_eq!(fs::read(&wrong).unwrap(), fs::read(file).unwrap());

    let newer = fs::read_to_string(file)
        .unwrap()
        .replace("device Delay", "device Future Delay");
    fs::write(&wrong, newer).unwrap();
    let other = presets.named(REVERB, "Air").unwrap();
    assert!(
        other
            .sound()
            .unwrap_err()
            .to_string()
            .contains("newer version")
    );
}

#[test]
fn a_star_rename_and_delete_stay_with_their_device() {
    let mut rig = Rig::new("Anna");
    for device in [DELAY, REVERB] {
        let slot = insert(&mut rig, device);
        rig.save_instrument_preset(slot, "Air", "", None, false)
            .unwrap();
    }
    let presets = rig.instrument_presets();
    for name in [
        " Air.mosspreset.mosspreset ",
        "Air.mosspreset .mosspreset",
        "Air.MossPreset",
    ] {
        assert_eq!(checked(name).unwrap(), "Air", "{name}");
    }
    presets.star(DELAY, "Air", true).unwrap();
    assert!(!presets.named(REVERB, "Air").unwrap().is_starred);
    presets.rename(DELAY, "Air", "Room").unwrap();
    assert!(presets.named(DELAY, "Air").is_err());
    assert!(presets.named(DELAY, "Room").unwrap().is_starred);
    presets.delete(DELAY, "Room", remove).unwrap();
    assert!(presets.named(DELAY, "Room").is_err());
    assert_eq!(presets.named(REVERB, "Air").unwrap().name, "Air");
}

/// Somebody has copied a file, and the copy has the ending twice.
#[test]
fn save_writes_into_the_preset_that_the_slot_has() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, DELAY);
    rig.save_instrument_preset(slot, "Air", "", None, false)
        .unwrap();
    let presets = rig.instrument_presets();
    let first = presets.named(DELAY, "Air").unwrap();
    let copy = presets.files(DELAY).join("Air.mosspreset.mosspreset");
    fs::copy(first.file().unwrap(), &copy).unwrap();
    let other = presets.named(DELAY, "Air.mosspreset").unwrap();
    assert_eq!(other.file(), Some(copy.as_path()));

    rig.load_instrument_preset(slot, &other).unwrap();
    rig.turn_knobs(slot, &[(3, Some(60.))]).unwrap();
    let saved = rig.save_instrument_preset(slot, &other.name, "", None, true);
    assert_eq!(saved.unwrap(), other.name);
    assert_eq!(presets.named(DELAY, "Air").unwrap(), first);
    let other = presets.named(DELAY, &other.name).unwrap();
    assert_eq!(other.sound().unwrap().values[&3], 60.);
}

#[test]
fn a_duplicate_track_and_a_template_keep_the_preset_name_without_the_file() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, EQ);
    let track = rig.project().slot(slot).unwrap().track;
    rig.turn_knobs(slot, &[(0, Some(3.))]).unwrap();
    rig.save_instrument_preset(slot, "Air", "", None, false)
        .unwrap();
    let wanted = sound(rig.editor(), slot);
    rig.instrument_presets().delete(EQ, "Air", remove).unwrap();
    let copy = rig.duplicate_tracks(&[track]).unwrap()[0];
    assert_eq!(sound(rig.editor(), rig.project().slots(copy)[0].id), wanted);

    let template = rig.template("Two EQs").unwrap();
    let copy = rig.copy_for(&template).unwrap();
    let template = copy.write(false).unwrap().unwrap();
    let path = rig.folder().join("From template.moss");
    let song = template.begin(&path, rig.profile.me().clone()).unwrap();
    let tracks = song.project().tracks_in_order();
    assert_eq!(tracks.len(), 2);
    for track in tracks {
        let slot = song.project().slots(track.id)[0].id;
        assert_eq!(sound(&song, slot), wanted);
    }
}

#[test]
fn the_midi_factory_presets_load_in_index_order() {
    let mut rig = Rig::new("Anna");
    for effect in [MidiEffect::Arpeggiator, MidiEffect::Chord] {
        let device = FactoryDevice::Midi(effect);
        let slot = insert(&mut rig, device);
        let presets = effect.presets();
        for (index, preset) in presets.iter().enumerate() {
            rig.load_preset(slot, index).unwrap();
            let loaded = sound(rig.editor(), slot);
            assert_eq!(loaded.name, preset.name);
            for (id, value) in effect.preset(index).unwrap() {
                let stands = loaded.knobs.get(&id).copied();
                assert_eq!(stands.or(effect.usual(id).map(f64::from)), Some(value));
            }
        }
        assert!(rig.load_preset(slot, presets.len()).is_err());
    }
}

#[test]
fn a_frozen_slot_refuses_load_and_save_before_anything_is_written() {
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, REVERB);
    let track = rig.project().slot(slot).unwrap().track;
    rig.save_instrument_preset(slot, "Room", "", None, false)
        .unwrap();
    let presets = rig.instrument_presets();
    let preset = presets.named(REVERB, "Room").unwrap();
    rig.turn_knobs(slot, &[(2, Some(4.))]).unwrap();
    rig.edit(|e| {
        e.set_frozen([track].into());
        Ok(())
    })
    .unwrap();

    let before = rig.editor().document().clone();
    let refused = rig.load_instrument_preset(slot, &preset).unwrap_err();
    assert!(refused.to_string().contains("frozen"));
    let refused = rig
        .save_instrument_preset(slot, "Hall", "", None, false)
        .unwrap_err();
    assert!(refused.to_string().contains("frozen"));
    assert!(presets.named(REVERB, "Hall").is_err());
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn a_new_reverb_is_no_edit_with_the_levels_of_a_track_or_of_a_bus() {
    let preset = InstrumentPreset::default_of(REVERB);
    let mut sound = Sound {
        device: Some(REVERB),
        name: "Evening".into(),
        ..Sound::default()
    };
    assert!(!preset.differs_from(&sound));
    sound.is_on_a_bus = true;
    assert!(!preset.differs_from(&sound));
    sound.knobs.insert(11, 100.);
    assert!(preset.differs_from(&sound), "one of the two alone");
    sound.knobs.insert(10, 0.);
    assert!(!preset.differs_from(&sound));
    sound.is_on_a_bus = false;
    assert!(preset.differs_from(&sound));
}

/// A file holds the drawn steps of a pattern, too.
#[test]
fn all_presets_of_the_arpeggiator_keep_their_lanes() {
    const ARPEGGIATOR: FactoryDevice = FactoryDevice::Midi(MidiEffect::Arpeggiator);
    let is_step = |id: &u16| StepLane::of(*id).is_some();
    let presets = ARPEGGIATOR.presets();
    assert_eq!(presets.len(), 20);
    let mut rig = Rig::new("Anna");
    let slot = insert(&mut rig, ARPEGGIATOR);
    let mut drawn = 0;
    for (n, preset) in presets.iter().enumerate() {
        rig.load_instrument_preset(slot, preset).unwrap();
        let loaded = sound(rig.editor(), slot);
        let steps: Vec<_> = loaded.knobs.keys().copied().filter(is_step).collect();
        drawn += usize::from(!steps.is_empty());
        let name = format!("Mine {n}");
        rig.save_instrument_preset(slot, &name, "", None, false)
            .unwrap();
        let mine = rig.instrument_presets().named(ARPEGGIATOR, &name).unwrap();

        // One with every lane full lies there before.
        for lane in StepLane::ALL {
            let ends = [*lane.range().start(), *lane.range().end()];
            let full = ends.into_iter().find(|end| *end != lane.neutral()).unwrap();
            let values = (0..MIDI_STEPS).map(|step| (step, full)).collect();
            rig.draw_midi_steps(DrawnSteps { slot, lane, values }, true)
                .unwrap();
        }
        assert_ne!(sound(rig.editor(), slot).knobs, loaded.knobs);
        rig.load_instrument_preset(slot, &mine).unwrap();
        let again = sound(rig.editor(), slot);
        assert_eq!(again.knobs, loaded.knobs, "{}", preset.name);
        assert!(!mine.differs_from(&again), "{}", preset.name);
    }
    assert!(drawn > 5, "{drawn} have a lane of their own");
}

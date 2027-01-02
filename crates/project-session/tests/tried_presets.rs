//! Preset trials as heard by an offline session, without a window or a sound card.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::Duration;

use freezing::{BAR, bass, bounce, freeze, listen, play_notes, sing, until_all_play};
use moss_project_model::{
    Agent, Automated, ChangeId, Editor, Person, PersonId, PlayNote, SlotId, StepLane,
    TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::instrument_presets::InstrumentPreset;
use moss_project_session::wave_synth::{self, Part, SOURCES, TARGETS, pair};
use moss_project_session::{
    AutomationMode, Effect, FactoryDevice, FreezeState, Instrument, MidiEffect,
};
use support::{Rig, difference, insert_preset_device, peak};

const GAIN: FactoryDevice = FactoryDevice::Fx(Effect::Gain);
const WAVE: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);
const TRANSPOSE: FactoryDevice = FactoryDevice::Midi(MidiEffect::Transposer);

fn save(rig: &mut Rig, slot: SlotId, device: FactoryDevice, name: &str) -> InstrumentPreset {
    let category = device.categories().first().copied().unwrap_or_default();
    rig.save_instrument_preset(slot, name, category, None, false)
        .unwrap();
    rig.instrument_presets().named(device, name).unwrap()
}

fn gain_preset(rig: &mut Rig, slot: SlotId) -> InstrumentPreset {
    rig.turn_knobs(slot, &[(0, Some(-24.))]).unwrap();
    let preset = save(rig, slot, GAIN, "Quiet");
    rig.turn_knobs(slot, &[(0, None)]).unwrap();
    preset
}

fn gain_song(rig: &mut Rig) -> (TrackId, SlotId, InstrumentPreset) {
    let (track, _) = bass(rig);
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let preset = gain_preset(rig, slot);
    until_all_play(rig, track);
    (track, slot, preset)
}

#[test]
fn a_trial_is_heard_here_without_a_change_and_giving_it_up_restores_the_sound() {
    let mut rig = Rig::new("Anna");
    let (_, slot, preset) = gain_song(&mut rig);
    let before = listen(&mut rig, 1);
    let song = rig.project().slot(slot).unwrap().clone();
    let history = rig.editor().history_len();
    let unsent = rig.editor().unsent().count();
    let mut ben = Editor::in_memory(Person {
        id: PersonId::from_raw(2),
        name: "Ben".into(),
        colour: None,
    });
    let changes: Vec<_> = rig.editor().unsent().cloned().collect();
    ben.receive((1..).zip(changes)).unwrap();

    rig.try_preset(slot, Some(&preset)).unwrap();
    assert!(rig.tick().project.is_empty());
    assert_eq!(rig.knob(slot, 0), Some(-24.));
    assert_eq!(rig.setting(slot, 0), Some(-24.));
    assert_eq!(rig.knob_of_song(slot, 0), Some(0.));
    let tried = listen(&mut rig, 1);
    assert!(peak(&before) > 0.02);
    assert!(peak(&tried) < peak(&before) / 10.);
    assert_eq!(rig.project().slot(slot), Some(&song));
    assert_eq!(rig.editor().history_len(), history);
    assert_eq!(rig.editor().unsent().count(), unsent);
    assert!(rig.editor().outgoing().is_empty());
    assert_eq!(ben.project().slot(slot), Some(&song));

    rig.try_preset(slot, None).unwrap();
    assert_eq!(rig.slot_heard(slot), Some(&song));
    assert!(difference(&before, &listen(&mut rig, 1)) < 1e-4);
    assert_eq!(rig.editor().history_len(), history);
    assert_eq!(rig.editor().unsent().count(), unsent);
}

#[test]
fn keeping_a_trial_sounds_the_same_and_one_undo_restores_the_slot() {
    let mut rig = Rig::new("Anna");
    let (_, slot, preset) = gain_song(&mut rig);
    let before = rig.project().slot(slot).unwrap().clone();
    let steps = rig.editor().history_len();
    let knobs = |rig: &Rig| -> Vec<_> {
        GAIN.parameters()
            .iter()
            .map(|p| rig.knob(slot, p.id))
            .collect()
    };
    rig.try_preset(slot, Some(&preset)).unwrap();
    let values = knobs(&rig);
    let heard = listen(&mut rig, 1);
    rig.keep_tried().unwrap();
    assert_eq!(rig.editor().history_len(), steps + 1);
    assert_eq!(
        rig.editor().undo_label(UndoScope::Edits),
        Some("Load Preset")
    );
    assert_eq!(knobs(&rig), values);
    assert!(peak(&heard) > 0.001);
    assert!(difference(&heard, &listen(&mut rig, 1)) < 1e-4);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.slot_heard(slot), Some(&before));
}

#[test]
fn a_tried_transposer_changes_the_notes_of_an_existing_plan() {
    let mut rig = Rig::new("Anna");
    let synth = insert_preset_device(&mut rig, WAVE);
    let track = rig.project().slot(synth).unwrap().track;
    play_notes(&mut rig, track, 0, BAR);
    let slot = rig
        .insert_midi_effect(track, MidiEffect::Transposer, None)
        .unwrap();
    rig.turn_knobs(slot, &[(3020, Some(12.))]).unwrap();
    let preset = save(&mut rig, slot, TRANSPOSE, "Octave");
    rig.turn_knobs(slot, &[(3020, None)]).unwrap();
    until_all_play(&mut rig, track);
    let keys = |rig: &mut Rig| {
        rig.play_from(0);
        let _ = rig.instrument_shown(synth);
        rig.play_for(Duration::from_millis(200));
        let keys = rig.instrument_shown(synth).unwrap().keys;
        rig.stop();
        rig.play_for(Duration::from_secs(1));
        keys
    };
    assert_eq!(keys(&mut rig), 1 << 57);
    rig.try_preset(slot, Some(&preset)).unwrap();
    assert_eq!(keys(&mut rig), 1 << 69);
    rig.try_preset(slot, None).unwrap();
    assert_eq!(keys(&mut rig), 1 << 57);
}

#[test]
fn every_device_gives_its_presets() {
    for device in FactoryDevice::all() {
        let table: Vec<&str> = match device {
            FactoryDevice::Fx(effect) => effect.presets().iter().map(|it| it.name).collect(),
            FactoryDevice::Midi(effect) => effect.presets().iter().map(|it| it.name).collect(),
            WAVE => {
                let table = moss_instruments::wave::preset::factory().iter();
                table.map(|it| it.name.as_str()).collect()
            }
            FactoryDevice::Instrument(instrument) => instrument.presets(),
        };
        let name = device.name();
        assert!(!table.is_empty(), "{name}");
        let presets = device.presets();
        assert!(presets.iter().map(|it| &it.name).eq(&table), "{name}");

        let mut rig = Rig::new("Anna");
        let slot = insert_preset_device(&mut rig, device);
        let before = rig.project().slot(slot).unwrap().clone();
        let steps = rig.editor().history_len();
        for preset in presets {
            rig.try_preset(slot, Some(preset)).unwrap();
            assert_eq!(rig.slot_tried(), Some(slot));
            let heard = rig.slot_heard(slot).unwrap();
            assert_eq!(heard.preset, preset.name, "{name}");
            for (id, value) in preset.knobs_in(rig.project(), &before) {
                let there = heard.knobs.get(&id).copied();
                let usual = || device.parameter(id).map_or(value, |knob| knob.default);
                assert_eq!(there.unwrap_or_else(usual), value, "{name}: {id}");
            }
        }
        rig.try_preset(slot, None).unwrap();
        assert_eq!(rig.slot_heard(slot), Some(&before), "{name}");
        assert_eq!(rig.editor().history_len(), steps);
    }
}

/// The window of the Arpeggiator shows what is heard.
#[test]
fn the_window_gets_the_drawn_steps_of_a_tried_preset() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let is_step = |(id, value): (u16, f64)| {
        value != 0. && StepLane::of(id).is_some_and(|(lane, _)| lane == StepLane::Pitch)
    };
    let presets = FactoryDevice::Midi(MidiEffect::Arpeggiator).presets();
    let drawn = { presets.iter() }.find(|it| it.knobs().into_iter().any(is_step));
    let drawn = drawn.expect("a preset with drawn pitches");
    let keys = [60, 64, 67].map(|key| PlayNote {
        hold: Default::default(),
        start: 0,
        end: BAR,
        key,
        velocity: 100,
    });
    let shown = |rig: &Rig| {
        let chain = rig.midi_chain_of(slot).unwrap();
        (rig.midi_fields(slot), chain.plays(&keys, BAR))
    };
    let before = shown(&rig);
    assert!(before.0.is_empty());

    rig.try_preset(slot, Some(drawn)).unwrap();
    let tried = shown(&rig);
    assert!(tried.0.clone().into_iter().any(is_step));
    assert_ne!(tried.1, before.1);

    rig.try_preset(slot, None).unwrap();
    assert_eq!(shown(&rig), before);
    rig.load_instrument_preset(slot, drawn).unwrap();
    assert_eq!(shown(&rig), tried);
}

#[test]
fn a_preview_knows_a_preset_that_is_only_tried() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let keys = [60, 64, 67].map(|key| PlayNote {
        hold: Default::default(),
        start: 0,
        end: BAR,
        key,
        velocity: 100,
    });
    for effect in MidiEffect::ALL {
        let slot = rig.insert_midi_effect(track, effect, None).unwrap();
        let shown = |rig: &Rig| {
            let chain = rig.midi_chain_of(slot).unwrap();
            let all = chain.clone().letting_all().plays(&keys, BAR);
            let (lines, scale) = (chain.lines_from(0, 17), chain.scale(0));
            (chain.plays(&keys, BAR), all, lines, scale)
        };
        // Each one is tried over the one before.
        for preset in FactoryDevice::Midi(effect).presets() {
            let name = &preset.name;
            let (before, history) = (shown(&rig), rig.editor().history_len());
            rig.try_preset(slot, Some(preset)).unwrap();
            let tried = shown(&rig);
            if name == "Canter" {
                let starts = tried.0.iter().map(|note| note.start * 4 / BEAT);
                assert_eq!(starts.take(6).collect::<Vec<_>>(), [0, 2, 3, 4, 6, 7]);
            }
            rig.try_preset(slot, None).unwrap();
            assert_eq!(shown(&rig), before, "{name}");
            assert_eq!(rig.editor().history_len(), history, "{name}");
            rig.load_instrument_preset(slot, preset).unwrap();
            assert_eq!(shown(&rig), tried, "{name}");
        }
    }
}

#[test]
fn a_tried_one_shot_is_not_started_when_playing_from_inside_its_note() {
    let mut rig = Rig::new("Anna");
    let (voice, file) = sing(&mut rig);
    let source = rig.project().clips_on(voice).next().unwrap().source;
    rig.edit(|e| e.mute_tracks(&[voice], true)).unwrap();
    let device = FactoryDevice::Instrument(Instrument::Sampler);
    let slot = insert_preset_device(&mut rig, device);
    let track = rig.project().slot(slot).unwrap().track;
    rig.add_zone_from_recording(slot, source).unwrap();
    rig.map_zones(slot, 57).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    rig.turn_knobs(slot, &[(2040, Some(1.))]).unwrap();
    let preset = save(&mut rig, slot, device, "Strike");
    rig.turn_knobs(slot, &[(2040, None)]).unwrap();
    until_all_play(&mut rig, track);
    rig.until("the sample has frames", |rig| rig.frames(file).is_some());
    let heard = |rig: &mut Rig, at: Ticks| {
        rig.play_from(at);
        let peak = peak(&rig.play_for(Duration::from_millis(150)));
        rig.stop();
        // Until the last note has died away.
        rig.play_for(Duration::from_secs(2));
        peak
    };
    assert!(heard(&mut rig, BEAT / 2) > 0.01);
    rig.try_preset(slot, Some(&preset)).unwrap();
    assert!(heard(&mut rig, BEAT / 2) < 1e-6);
    assert!(heard(&mut rig, 0) > 0.01);
}

#[test]
fn a_tried_wave_sound_brings_its_modulation_table_and_macro_name() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, WAVE);
    let track = rig.project().slot(slot).unwrap().track;
    play_notes(&mut rig, track, 0, BAR);
    let source = SOURCES
        .iter()
        .position(|source| *source == "Macro 1")
        .unwrap();
    let target = TARGETS.iter().position(|id| *id == 4115).unwrap();
    let amount = pair(source, target, Part::Amount);
    let table = 36.;
    rig.turn_knobs(
        slot,
        &[(4113, Some(0.)), (4010, Some(100.)), (amount, Some(-35.))],
    )
    .unwrap();
    rig.edit(|e| e.name_macro(slot, 0, "Colour")).unwrap();
    let without_table = save(&mut rig, slot, WAVE, "Plain");
    rig.turn_knobs(slot, &[(4101, Some(table))]).unwrap();
    let with_table = save(&mut rig, slot, WAVE, "Bright");
    rig.turn_knobs(slot, &[(4101, None), (4010, None), (amount, None)])
        .unwrap();
    rig.edit(|e| e.name_macro(slot, 0, "")).unwrap();
    until_all_play(&mut rig, track);
    let before = listen(&mut rig, 1);
    rig.try_preset(slot, Some(&without_table)).unwrap();
    let plain = listen(&mut rig, 1);
    rig.try_preset(slot, Some(&with_table)).unwrap();
    assert_eq!(rig.slot_heard(slot).unwrap().macro_names[0], "Colour");
    let mods = wave_synth::modulations_of(rig.project(), rig.slot_heard(slot).unwrap());
    assert_eq!(mods.len(), 1);
    assert_eq!(
        (mods[0].source, mods[0].target, mods[0].amount),
        (source, target, -35.)
    );
    assert!(wave_synth::modulations(rig.project(), slot).is_empty());
    let bright = listen(&mut rig, 1);
    assert!(wave_synth::is_prepared(4101, table));
    assert!(difference(&plain, &before) > 0.01);
    assert!(difference(&bright, &plain) > 0.001);
}

#[test]
fn an_agents_knob_edit_survives_the_trial_and_refreshes_a_kept_knob() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, TRANSPOSE);
    rig.turn_knobs(slot, &[(3020, Some(12.))]).unwrap();
    let preset = save(&mut rig, slot, TRANSPOSE, "Octave");
    rig.turn_knobs(slot, &[(3020, None)]).unwrap();
    rig.try_preset(slot, Some(&preset)).unwrap();
    rig.edit(|e| {
        e.set_agent(Some(Agent {
            task: 1,
            name: "Ben".into(),
        }));
        let result = e.turn_knobs(slot, &[(3020, Some(-4.)), (3022, Some(3.))]);
        e.set_agent(None);
        result
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.knob(slot, 3020), Some(12.));
    assert_eq!(rig.knob(slot, 3022), Some(3.));
    assert_eq!(rig.project().slot(slot).unwrap().knobs[&3020], -4.);
    rig.try_preset(slot, None).unwrap();
    assert_eq!(rig.knob(slot, 3020), Some(-4.));
}

#[test]
fn a_hand_and_an_automation_curve_take_precedence_over_a_trial() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, slot);
    let of = Automated::Knob(slot, 0);
    let gain = GAIN.parameter(0).unwrap();
    rig.edit(|e| e.add_points(of, &[(0, gain.to_unit(-12.))]))
        .unwrap();
    rig.try_preset(slot, Some(&preset)).unwrap();
    let steps = rig.editor().history_len();
    assert!((rig.knob(slot, 0).unwrap() + 12.).abs() < 1e-9);
    rig.hold(of, gain.to_unit(-6.));
    assert!((rig.knob(slot, 0).unwrap() + 6.).abs() < 1e-9);
    rig.cancel_hold(of);
    assert!((rig.knob(slot, 0).unwrap() + 12.).abs() < 1e-9);
    assert_eq!(rig.editor().history_len(), steps);
}

/// A click in Touch is written until playback stops, so it would hide the preset.
#[test]
fn keeping_a_trial_ends_the_rides_of_its_own_knobs_and_giving_it_up_ends_none() {
    const ROOT: u16 = 3022;
    const SEMITONES: u16 = 3020;
    for (mode, is_kept) in [
        (AutomationMode::Touch, false),
        (AutomationMode::Touch, true),
        (AutomationMode::Latch, true),
    ] {
        let mut rig = Rig::new("Anna");
        let slot = insert_preset_device(&mut rig, TRANSPOSE);
        let track = rig.project().slot(slot).unwrap().track;
        rig.turn_knobs(slot, &[(SEMITONES, Some(12.))]).unwrap();
        let preset = save(&mut rig, slot, TRANSPOSE, "Octave");
        rig.turn_knobs(slot, &[(SEMITONES, None)]).unwrap();
        rig.set_automation_mode(&[track], mode);
        rig.play_from(0);
        rig.play_for(Duration::from_secs(1));
        let by_hand = [(ROOT, 7.), (SEMITONES, -5.)];
        rig.turn_by_hand(slot, &by_hand, true).unwrap();
        rig.play_for(Duration::from_secs(1));
        let numbers = |rig: &Rig| [ROOT, SEMITONES].map(|id| rig.knob(slot, id).unwrap());
        assert_eq!(numbers(&rig), [7., -5.]);

        let steps = rig.editor().history_len();
        rig.try_preset(slot, Some(&preset)).unwrap();
        rig.play_for(Duration::from_secs(1));
        assert_eq!(numbers(&rig), [7., -5.], "a hand comes before a trial");
        assert_eq!(rig.editor().history_len(), steps);
        if is_kept {
            rig.keep_tried().unwrap();
            assert_eq!(rig.editor().history_len(), steps + 1);
        } else {
            rig.try_preset(slot, None).unwrap();
        }
        rig.play_for(Duration::from_secs(1));
        let after = [7., if is_kept { 12. } else { -5. }];
        assert_eq!(numbers(&rig), after, "{mode:?}");
        rig.stop();
        rig.tick();
        let written = |id, tick| {
            let curve = rig.project().curve(Automated::Knob(slot, id)).unwrap();
            let knob = TRANSPOSE.parameter(id).unwrap();
            knob.from_unit(curve.at(tick as f64)).round()
        };
        for (tick, numbers) in [(BAR * 5 / 4, [7., -5.]), (BAR * 7 / 4, after)] {
            let there = [ROOT, SEMITONES].map(|id| written(id, tick));
            assert_eq!(there, numbers, "{mode:?}, {tick}");
        }
    }
}

#[test]
fn trying_three_presets_in_write_and_giving_them_up_changes_nothing() {
    const SEMITONES: u16 = 3020;
    let knob = TRANSPOSE.parameter(SEMITONES).unwrap();
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, TRANSPOSE);
    let track = rig.project().slot(slot).unwrap().track;
    let of = Automated::Knob(slot, SEMITONES);
    let presets = [12., 7., -12.].map(|semitones| {
        rig.turn_knobs(slot, &[(SEMITONES, Some(semitones))])
            .unwrap();
        save(&mut rig, slot, TRANSPOSE, &format!("By {semitones}"))
    });
    rig.edit(|e| e.add_points(of, &[(0, knob.to_unit(-5.))]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    let steps = rig.editor().history_len();
    rig.play_from(0);
    rig.play_for(Duration::from_secs(1));
    for preset in &presets {
        rig.try_preset(slot, Some(preset)).unwrap();
        rig.play_for(Duration::from_secs(1));
        assert!(rig.is_writing(of));
        assert_eq!(rig.knob(slot, SEMITONES), Some(-5.));
    }
    rig.try_preset(slot, None).unwrap();
    rig.play_for(Duration::from_secs(1));
    assert_eq!(rig.editor().history_len(), steps);
    assert!(rig.is_writing(of));
    rig.stop();
    rig.tick();
    let curve = rig.project().curve(of).unwrap();
    for eighth in 0..24 {
        let there = knob.from_unit(curve.at(f64::from(eighth) * BAR as f64 / 8.));
        assert!((there + 5.).abs() < 1e-6, "{eighth}: {there}");
    }
}

#[test]
fn a_tried_reverb_fits_the_bus_again_when_its_routing_changes() {
    let mut rig = Rig::new("Anna");
    let device = FactoryDevice::Fx(Effect::Reverb);
    let slot = insert_preset_device(&mut rig, device);
    let track = rig.project().slot(slot).unwrap().track;
    rig.turn_knobs(slot, &[(11, Some(40.))]).unwrap();
    let preset = save(&mut rig, slot, device, "Space");
    let bus = rig
        .edit(|e| {
            let bus = e.add_track(TrackKind::Bus, "Return", None)?;
            e.add_send(track, bus)?;
            e.move_slot(slot, bus, 0)?;
            Ok(bus)
        })
        .unwrap();
    rig.try_preset(slot, Some(&preset)).unwrap();
    assert_eq!(rig.knob(slot, 11), Some(100.));
    rig.edit(|e| e.set_output(&[track], bus)).unwrap();
    rig.tick();
    assert_eq!(rig.knob(slot, 11), Some(40.));
    assert_eq!(rig.knob(slot, 10), Some(100.));
    rig.keep_tried().unwrap();
    assert_eq!(rig.knob(slot, 11), Some(40.));
}

#[test]
fn removing_a_slot_ends_its_trial() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, slot);
    rig.try_preset(slot, Some(&preset)).unwrap();
    rig.remove_plugin(slot).unwrap();
    assert!(rig.tick().notices.is_empty());
    assert!(rig.slot_heard(slot).is_none());
    rig.keep_tried().unwrap();
}

#[test]
fn freezing_a_track_ends_its_trial() {
    let mut rig = Rig::new("Anna");
    let (track, slot, preset) = gain_song(&mut rig);
    rig.try_preset(slot, Some(&preset)).unwrap();
    freeze(&mut rig, track).unwrap();
    rig.until("the track is frozen", |rig| {
        rig.freeze_state(track) == FreezeState::Frozen
    });
    assert_eq!(rig.knob(slot, 0), Some(0.));
    rig.keep_tried().unwrap();
    let expected = rig.load_instrument_preset(slot, &preset).unwrap_err();
    let error = rig.try_preset(slot, Some(&preset)).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
}

#[test]
fn giving_away_an_instrument_ends_the_trial_of_its_midi_effect() {
    let mut rig = Rig::new("Anna");
    let (track, instrument) = bass(&mut rig);
    let slot = rig
        .insert_midi_effect(track, MidiEffect::Transposer, None)
        .unwrap();
    rig.turn_knobs(slot, &[(3020, Some(12.))]).unwrap();
    let preset = save(&mut rig, slot, TRANSPOSE, "Octave");
    rig.turn_knobs(slot, &[(3020, None)]).unwrap();
    rig.try_preset(slot, Some(&preset)).unwrap();
    let ben = Person {
        id: PersonId::from_raw(2),
        name: "Ben".into(),
        colour: None,
    };
    rig.edit(|e| {
        e.introduce(&ben)?;
        e.hand_over_slot(instrument, ben.id)
    })
    .unwrap();
    assert!(rig.tick().notices.is_empty());
    assert_eq!(rig.editor().slot_locked_by(slot), Some(ben.id));
    assert_eq!(rig.knob(slot, 3020), Some(0.));
    rig.keep_tried().unwrap();
    let expected = rig.load_instrument_preset(slot, &preset).unwrap_err();
    let error = rig.try_preset(slot, Some(&preset)).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
}

#[test]
fn a_refused_preset_leaves_the_trial_and_trying_another_slot_keeps_it() {
    let mut rig = Rig::new("Anna");
    let first = insert_preset_device(&mut rig, GAIN);
    let second = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, first);
    let steps = rig.editor().history_len();
    rig.try_preset(first, Some(&preset)).unwrap();
    rig.try_preset(second, None).unwrap();
    let wrong = InstrumentPreset::default_of(WAVE);
    let expected = rig.load_instrument_preset(second, &wrong).unwrap_err();
    let error = rig.try_preset(second, Some(&wrong)).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
    std::fs::write(preset.file().unwrap(), "damaged").unwrap();
    let damaged = rig.instrument_presets().named(GAIN, &preset.name).unwrap();
    let expected = rig.load_instrument_preset(first, &damaged).unwrap_err();
    let error = rig.try_preset(first, Some(&damaged)).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
    assert_eq!(rig.knob(first, 0), Some(-24.));
    assert_eq!(rig.editor().history_len(), steps);

    rig.try_preset(second, Some(&preset)).unwrap();
    assert_eq!(rig.editor().history_len(), steps + 1);
    assert_eq!(rig.project().slot(first).unwrap().knobs[&0], -24.);
    assert_eq!(rig.knob(second, 0), Some(-24.));
    assert_eq!(rig.knob_of_song(second, 0), Some(0.));
}

#[test]
fn a_failed_keep_gives_up_the_trial() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, slot);
    rig.try_preset(slot, Some(&preset)).unwrap();
    rig.remove_plugin(slot).unwrap();
    let expected = rig.load_instrument_preset(slot, &preset).unwrap_err();
    assert_eq!(
        rig.keep_tried().unwrap_err().to_string(),
        expected.to_string()
    );
    assert!(rig.slot_heard(slot).is_none());
    rig.keep_tried().unwrap();
}

#[test]
fn closing_the_song_keeps_the_tried_preset() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, slot);
    rig.try_preset(slot, Some(&preset)).unwrap();
    rig.close();
    rig.open();
    assert_eq!(rig.project().slot(slot).unwrap().knobs[&0], -24.);
    assert_eq!(
        rig.editor().undo_label(UndoScope::Edits),
        Some("Load Preset")
    );
}

#[test]
fn switching_alternatives_keeps_the_trial_in_the_song_being_left() {
    let mut rig = Rig::new("Anna");
    let slot = insert_preset_device(&mut rig, GAIN);
    let preset = gain_preset(&mut rig, slot);
    let other = rig.new_alternative("Sketch").unwrap();
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.try_preset(slot, Some(&preset)).unwrap();
    rig.open_alternative(other).unwrap();
    assert_eq!(rig.knob(slot, 0), Some(0.));
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(rig.project().slot(slot).unwrap().knobs[&0], -24.);
}

#[test]
fn a_bounce_uses_the_song_while_the_preset_is_tried() {
    let mut rig = Rig::new("Anna");
    let (_, slot, preset) = gain_song(&mut rig);
    let before = bounce(&mut rig);
    assert!(peak(&before) > 0.02);
    rig.try_preset(slot, Some(&preset)).unwrap();
    assert!(peak(&listen(&mut rig, 1)) < peak(&before) / 10.);
    assert!(bounce(&mut rig) == before);
    assert_eq!(rig.knob(slot, 0), Some(-24.));
}

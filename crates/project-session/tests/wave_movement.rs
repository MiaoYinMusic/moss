//! What moves in a Wave Synth, in a song. The switch of this instrument is for the whole
//! process, so these tests have a file of their own.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::Duration;

use freezing::*;
use moss_instruments::wave::{Part, SOURCES, Stage, TARGETS, pair};
use moss_project_model::{Automated, NewNote, SlotId, TICKS_PER_QUARTER as BEAT, TrackKind};
use moss_project_session::{
    BounceRange, Effect, FactoryDevice, Format, Instrument, SlotStatus, offer_wave_synth,
};
use support::{Rig, difference, peak};

const LEVEL: u16 = 4115;

fn target(id: u16) -> usize {
    TARGETS.iter().position(|target| *target == id).unwrap()
}

/// The id of what this source does to a knob.
fn amount(from: &str, to: u16) -> u16 {
    let source = SOURCES.iter().position(|source| *source == from);
    pair(source.unwrap(), target(to), Part::Amount)
}

/// Four notes in the first bar.
fn wave_synth(rig: &mut Rig) -> SlotId {
    offer_wave_synth();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    play_notes(rig, track, 0, BAR);
    slot
}

fn file(rig: &mut Rig, name: &str) -> Vec<f32> {
    let path = rig.folder().join(name);
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    finish(rig, job.unwrap()).unwrap();
    samples(&path)
}

#[test]
fn an_lfo_moves_in_time_and_two_bounces_are_equal() {
    let mut rig = Rig::new("Anna");
    let slot = wave_synth(&mut rig);
    // A free square in the time of the beats. In its second half nothing is heard.
    let knobs = [
        (LEVEL, 50.),
        (4400, 4.),
        (4402, 1.),
        (4403, 13.),
        (4404, 0.),
        (amount("LFO 1", LEVEL), 100.),
    ];
    rig.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))
        .unwrap();
    let sound = file(&mut rig, "first.wav");
    // Without ten milliseconds at each end, for the notes and for the way up and down.
    for (i, beat) in sound.chunks(BAR_SAMPLES / 4).take(4).enumerate() {
        let (loud, quiet) = beat.split_at(beat.len() / 2);
        let [loud, quiet] = [loud, quiet].map(|half| peak(&half[960..half.len() - 960]));
        assert!(
            loud > 0.05 && quiet < 0.01 * loud,
            "{i}: {loud} and {quiet}"
        );
    }
    assert!(sound == file(&mut rig, "second.wav"));
}

#[test]
fn the_window_sees_the_newest_note() {
    let mut rig = Rig::new("Anna");
    let slot = wave_synth(&mut rig);
    let track = rig.project().slot(slot).unwrap().track;
    let gain = rig.insert_effect(track, Effect::Gain, None).unwrap();
    rig.turn_knobs(slot, &[(LEVEL, Some(30.))]).unwrap();
    rig.until("the synth plays", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    rig.play_from(0);
    assert_eq!(rig.instrument_shown(slot), None);
    rig.play_for(Duration::from_millis(400));
    let view = rig.instrument_shown(slot).unwrap();
    assert_eq!((view.voices, view.envelopes[0].stage), (1, Stage::Decay));
    assert!((view.moved[target(LEVEL)] - 0.3).abs() < 1e-3);
    // It is the instrument that has something to show.
    assert_eq!(rig.instrument_shown(gain), None);
}

/// The engine leaves out what is off, so the player itself cannot say that its notes are over.
#[test]
fn the_window_sees_no_note_of_a_synth_that_is_off() {
    let mut rig = Rig::new("Anna");
    let slot = wave_synth(&mut rig);
    rig.until("the synth plays", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    let voices = |rig: &Rig| rig.instrument_shown(slot).map_or(0, |view| view.voices);
    rig.play_from(0);
    voices(&rig);
    rig.play_for(Duration::from_millis(400));
    assert_eq!(voices(&rig), 1);
    rig.bypass_plugin(slot, true).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(voices(&rig), 0);
    rig.stop();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(voices(&rig), 0);
    // And it is back with the next note.
    rig.bypass_plugin(slot, false).unwrap();
    rig.play_from(0);
    rig.play_for(Duration::from_millis(400));
    assert_eq!(voices(&rig), 1);
}

// ---- the effects inside, moved -------------------------------------------------------

fn turn(rig: &mut Rig, slot: SlotId, knobs: &[(u16, f64)]) {
    let knobs: Vec<_> = knobs
        .iter()
        .map(|(id, value)| (*id, Some(*value)))
        .collect();
    rig.turn_knobs(slot, &knobs).unwrap();
}

/// Two bars, after all that rang before is over.
fn played(rig: &mut Rig, slot: SlotId) -> Vec<f32> {
    let track = rig.project().slot(slot).unwrap().track;
    until_all_play(rig, track);
    let heard = listen(rig, 2);
    rig.play_for(Duration::from_secs(12));
    heard
}

fn frozen(rig: &mut Rig, slot: SlotId) -> Vec<f32> {
    let track = rig.project().slot(slot).unwrap().track;
    freeze(rig, track).unwrap();
    let sound = samples(&file_of(rig, track));
    unfreeze(rig, track);
    sound
}

#[track_caller]
fn assert_equal(what: &str, a: &[f32], b: &[f32]) {
    let both = a.len().min(b.len());
    assert!(both > BAR_SAMPLES && peak(&a[..both]) > 0.01, "{what}");
    let first = (0..both).find(|&i| a[i] != b[i]);
    assert_eq!(first, None, "{what}: {} and {}", a.len(), b.len());
}

/// A free LFO on each effect, and each effect with a tail behind the song.
#[test]
fn moved_effects_are_the_same_played_bounced_and_frozen() {
    for sync in [0., 1.] {
        let mut rig = Rig::new("Anna");
        let slot = wave_synth(&mut rig);
        let mut knobs = vec![(4000, -18.), (4200, 1.), (4304, 400.), (4401, 0.7)];
        knobs.extend([(4402, sync), (4404, 0.), (6404, 0.8), (6305, 40.)]);
        knobs.extend((6000..7000).step_by(100).take(7).map(|effect| (effect, 1.)));
        for (i, to) in [6003, 6105, 6204, 6304, 6309, 6403, 6503, 6602, 4202]
            .into_iter()
            .enumerate()
        {
            knobs.push((amount("LFO 1", to), [35., -20.][i % 2]));
        }
        turn(&mut rig, slot, &knobs);
        let bounced = file(&mut rig, "first.wav");
        assert_equal("frozen", &bounced, &frozen(&mut rig, slot));
        assert_equal("played", &bounced, &played(&mut rig, slot));
        assert_equal("played again", &bounced, &played(&mut rig, slot));
        assert_equal("bounced again", &bounced, &file(&mut rig, "second.wav"));
    }
}

/// The first of four notes, half a second long, sounds while the source gets its amount.
#[test]
fn a_modulation_arrives_in_a_note_that_sounds() {
    let (id, half) = (amount("Macro 1", 6003), 50.);
    let start = |knobs: &[(u16, f64)]| {
        let mut rig = Rig::new("Anna");
        let slot = wave_synth(&mut rig);
        turn(&mut rig, slot, &[(4000, -18.), (4010, 100.), (6000, 1.)]);
        turn(&mut rig, slot, knobs);
        let track = rig.project().slot(slot).unwrap().track;
        until_all_play(&mut rig, track);
        (rig, slot)
    };
    let note = |rig: &mut Rig, middle: &dyn Fn(&mut Rig)| {
        rig.play_for(Duration::from_millis(200));
        rig.play_from(0);
        let mut heard = rig.play_for(Duration::from_millis(240));
        middle(rig);
        heard.extend(rig.play_for(Duration::from_millis(260)));
        rig.stop();
        heard.truncate(BAR_SAMPLES / 4);
        heard
    };
    let without = note(&mut start(&[]).0, &|_| {});
    let with = note(&mut start(&[(id, half)]).0, &|_| {});
    let (before, after) = (..2 * 48 * 240, 2 * 48 * 400..2 * 48 * 480);
    let far = difference(&without[after.clone()], &with[after.clone()]);
    assert!(far > 0.01, "{far}");
    let check = |what: &str, heard: &[f32]| {
        assert_eq!(heard[before], without[before], "{what}");
        let off = difference(&heard[after.clone()], &with[after.clone()]);
        assert!(off < 1e-3, "{what}: {off} of {far}");
    };

    let (mut rig, slot) = start(&[]);
    check(
        "an agent",
        &note(&mut rig, &|rig| turn(rig, slot, &[(id, half)])),
    );

    let (mut rig, slot) = start(&[]);
    let hold = |rig: &mut Rig| rig.turn_by_hand(slot, &[(id, half)], false).unwrap();
    check("a hand", &note(&mut rig, &hold));
    rig.turn_by_hand(slot, &[(id, half)], true).unwrap();
    assert_eq!(
        rig.project().slot(slot).unwrap().knobs.get(&id),
        Some(&half)
    );

    let (mut rig, slot) = start(&[]);
    let of = Automated::Knob(slot, id);
    // Half of the way up is 0 %, and the sound is late by nothing.
    let points = [(0, 0.5), (BEAT / 2 - 1, 0.5), (BEAT / 2, 0.75)];
    rig.edit(|e| e.add_points(of, &points)).unwrap();
    let played = note(&mut rig, &|_| {});
    check("a curve", &played);
    let bounced = file(&mut rig, "curve.wav");
    assert_eq!(played, bounced[..played.len()]);
    assert_equal("the curve", &bounced, &frozen(&mut rig, slot));
}

/// Each of ours while the song plays, in the middle of a chord.
#[test]
fn a_new_sound_comes_without_a_gap() {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let chord = |start| {
        [45, 57, 64].map(|key| NewNote {
            hold: Default::default(),
            start,
            length: BEAT / 2,
            key,
            velocity: 100,
        })
    };
    let notes: Vec<_> = (0..64).flat_map(|i| chord(i * BEAT / 2)).collect();
    rig.edit(|editor| {
        editor.group("New Region", |editor| {
            let clip = editor.add_midi_clip(track, 0, 32 * BEAT, "Chords")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes).map(drop)
        })
    })
    .unwrap();
    until_all_play(&mut rig, track);
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(620));
    for preset in rig
        .instrument_presets()
        .all(FactoryDevice::Instrument(Instrument::WaveSynth))
    {
        rig.load_instrument_preset(slot, &preset).unwrap();
        let next = rig.play_for(Duration::from_millis(750));
        let loud = peak(&next);
        assert!((0.03..1.).contains(&loud), "{}: {loud}", preset.name);
        heard.extend(next);
        // The longest time in which it is 40 dB under the sound.
        let mut frames = heard[heard.len() - 2 * 48 * 1000..].chunks(2);
        let mut gap = 0;
        while frames.len() > 0 {
            let quiet = frames
                .by_ref()
                .take_while(|frame| peak(frame) < 0.01 * loud);
            gap = gap.max(quiet.count());
        }
        assert!(gap < 48 * 20, "{}: {gap} frames", preset.name);
    }
}

/// A table that is not there yet sounds like the one before it. No other test here has these.
#[test]
fn a_file_waits_for_the_tables_of_its_curves() {
    let bounced = |rig: &mut Rig, _| file(rig, "table.wav");
    for (table, sound) in [
        (32., &bounced as &dyn Fn(&mut Rig, SlotId) -> Vec<f32>),
        (33., &frozen),
    ] {
        let mut rig = Rig::new("Anna");
        let slot = wave_synth(&mut rig);
        let of = Automated::Knob(slot, 4101);
        rig.edit(|e| e.add_points(of, &[(0, table / 127.)]))
            .unwrap();
        let on_curve = sound(&mut rig, slot);
        rig.edit(|e| e.delete_automation(&[of])).unwrap();
        let first = sound(&mut rig, slot);
        turn(&mut rig, slot, &[(4101, table)]);
        assert_equal("the table", &on_curve, &sound(&mut rig, slot));
        let [on_curve, first] = [on_curve, first].map(|sound| sound[..BAR_SAMPLES].to_vec());
        assert!(difference(&on_curve, &first) > 0.01);
    }
}

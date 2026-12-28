//! What moves in a Wave Synth, in a song. The switch of this instrument is for the whole
//! process, so these tests have a file of their own.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::{fs, time::Duration};

use freezing::*;
use moss_instruments::wave::{Part, SOURCES, Stage, TARGETS, pair};
use moss_project_model::{SlotId, TrackKind};
use moss_project_session::{BounceRange, Effect, Format, Instrument, SlotStatus, offer_wave_synth};
use support::{Rig, peak};

const LEVEL: u16 = 4115;

fn target(id: u16) -> usize {
    TARGETS.iter().position(|target| *target == id).unwrap()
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

#[test]
fn an_lfo_moves_in_time_and_two_bounces_are_equal() {
    let mut rig = Rig::new("Anna");
    let slot = wave_synth(&mut rig);
    let lfo = SOURCES
        .iter()
        .position(|source| *source == "LFO 1")
        .unwrap();
    // A free square in the time of the beats. In its second half nothing is heard.
    let knobs = [
        (LEVEL, 50.),
        (4400, 4.),
        (4402, 1.),
        (4403, 13.),
        (4404, 0.),
        (pair(lfo, target(LEVEL), Part::Amount), 100.),
    ];
    rig.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))
        .unwrap();
    let file = |rig: &mut Rig, name| {
        let path = rig.folder().join(name);
        let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
        finish(rig, job.unwrap()).unwrap();
        fs::read(path).unwrap()
    };
    let first = file(&mut rig, "first.wav");
    // The name of this part of the file is followed by its length.
    let start = first.windows(4).position(|name| name == b"data").unwrap() + 8;
    let (samples, _) = first[start..].as_chunks();
    let sound: Vec<_> = samples.iter().map(|x| f32::from_le_bytes(*x)).collect();
    // Without ten milliseconds at each end, for the notes and for the way up and down.
    for (i, beat) in sound.chunks(BAR_SAMPLES / 4).take(4).enumerate() {
        let (loud, quiet) = beat.split_at(beat.len() / 2);
        let [loud, quiet] = [loud, quiet].map(|half| peak(&half[960..half.len() - 960]));
        assert!(
            loud > 0.05 && quiet < 0.01 * loud,
            "{i}: {loud} and {quiet}"
        );
    }
    assert!(first == file(&mut rig, "second.wav"));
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

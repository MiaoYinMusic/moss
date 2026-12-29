//! The Drums in a song.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::Duration;

use freezing::{BAR, finish, samples};
use moss_instruments::drums::{NAMES, sound_knobs};
use moss_project_model::{Automated, NewNote, SlotId, TICKS_PER_QUARTER as BEAT, TrackKind};
use moss_project_session::{BounceRange, Effect, Format, Instrument, SlotStatus};
use support::{Rig, peak};

const KICK: u8 = 36;
const SNARE: u8 = 38;

/// A bar with these keys on its beats.
fn drums(rig: &mut Rig, keys: [u8; 4]) -> SlotId {
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Beat", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Drums).unwrap();
    let note = |(key, beat)| NewNote {
        hold: Default::default(),
        start: beat * BEAT,
        length: BEAT / 4,
        key,
        velocity: 127,
    };
    let notes: Vec<_> = keys.into_iter().zip(0..).map(note).collect();
    rig.edit(|editor| {
        editor.group("New Region", |editor| {
            let clip = editor.add_midi_clip(track, 0, BAR, "Beat")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes).map(drop)
        })
    })
    .unwrap();
    slot
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("beat.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    finish(rig, job.unwrap()).unwrap();
    samples(&path)
}

/// The tables of metal are built before the first hit, also of what only a curve chooses.
#[test]
fn a_curve_goes_from_a_kick_to_a_cymbal() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK; 4]);
    let id = sound_knobs().next().unwrap();
    let cymbal = NAMES
        .iter()
        .position(|name| *name == "Thin Cymbal")
        .unwrap();
    let place = |sound: usize| {
        let knob = Instrument::Drums.parameter(id).unwrap();
        knob.to_unit(sound as f64)
    };
    let of = Automated::Knob(slot, id);
    let points = [
        (0, place(0)),
        (2 * BEAT, place(0)),
        (2 * BEAT + 1, place(cymbal)),
    ];
    rig.edit(|e| e.add_points(of, &points)).unwrap();
    let sound = bounce(&mut rig);
    let beats: Vec<_> = sound.chunks(2 * 24000).take(4).collect();
    // How much goes on from one frame to the next, against how loud it is, after the first tenth
    // of a second, in which a kick clicks.
    let bright = |beat: &[f32]| {
        let x = &beat[9600..];
        let steps: Vec<_> = x.windows(3).map(|w| w[2] - w[0]).collect();
        peak(&steps) / peak(x)
    };
    assert!(bright(beats[1]) < 0.3, "{}", bright(beats[1]));
    assert!(bright(beats[3]) > 0.5, "{}", bright(beats[3]));
    assert!(bounce(&mut rig) == sound);
}

#[test]
fn a_window_sees_which_pads_are_hit() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK, SNARE, KICK, SNARE]);
    let track = rig.project().slot(slot).unwrap().track;
    let gain = rig.insert_effect(track, Effect::Gain, None).unwrap();
    rig.until("the drums play", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    rig.play_from(0);
    assert_eq!(rig.drums_shown(slot), None);
    rig.play_for(Duration::from_millis(400));
    let view = rig.drums_shown(slot).unwrap();
    assert_eq!((view.hits[0], view.hits[1]), (1, 0));
    assert!((0.2..0.6).contains(&view.ages[0]), "{}", view.ages[0]);
    assert!(view.levels[0] > view.levels[1]);
    // Only the Drums have pads.
    assert_eq!(rig.drums_shown(gain), None);
}

//! The Drums in a song.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::fs;
use std::time::Duration;

use freezing::{BAR, finish, samples};
use moss_instruments::drums::{NAMES, sound_knobs};
use moss_project_model::{
    Automated, EditError, Editor, NewNote, SlotId, TICKS_PER_QUARTER as BEAT, TrackKind, UndoScope,
};
use moss_project_session::drums::{Of, PadSource, knobs_of_pad, set_pad};
use moss_project_session::instrument_presets::load;
use moss_project_session::{
    BounceRange, Effect, FactoryDevice, Format, Instrument, PADS, SharingStatus, SlotStatus,
};
use support::{Rig, peak, until};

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
    assert_eq!((view.velocities[0], view.velocities[1]), (127, 0));
    assert!((0.2..0.6).contains(&view.ages[0]), "{}", view.ages[0]);
    assert!(view.levels[0] > view.levels[1]);
    // Only the Drums have pads.
    assert_eq!(rig.drums_shown(gain), None);
}

/// A hand on a pad in a window. The old panel of the Drums does not say how hard.
#[test]
fn a_pad_sounds_as_loud_as_it_is_struck() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK; 4]);
    rig.until("the drums play", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    // From the first question on, the device says what it does.
    rig.drums_shown(slot);
    for (velocity, heard) in [(Some(1), 1), (Some(64), 64), (Some(127), 127), (None, 110)] {
        rig.play_pad(slot, SNARE, velocity).unwrap();
        rig.play_for(Duration::from_millis(100));
        assert_eq!(rig.drums_shown(slot).unwrap().velocities[1], heard);
        rig.release_pad(slot, SNARE);
        rig.play_for(Duration::from_millis(100));
        assert!(rig.held_keys().next().is_none());
    }
}

/// Where every knob stands, also those that the song does not name.
fn stands(rig: &Rig, slot: SlotId) -> Vec<(u16, f64)> {
    let knobs = Instrument::Drums.parameters().iter();
    knobs
        .map(|knob| (knob.id, rig.knob(slot, knob.id).unwrap()))
        .collect()
}

fn pad(name: &str) -> usize {
    PADS.iter().position(|it| it.1 == name).unwrap()
}

fn of_pad(all: &[(u16, f64)], pad: usize) -> [f64; 20] {
    knobs_of_pad(pad).map(|id| all.iter().find(|knob| knob.0 == id).unwrap().1)
}

/// Song and Drums stay as they were, and only what differs from new Drums is in the song.
#[test]
fn cmd_z_takes_back_a_kit_and_a_pad() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK, SNARE, KICK, SNARE]);
    let first = Instrument::Drums.preset(0).unwrap();
    assert_eq!(stands(&rig, slot), first);
    let snare = knobs_of_pad(pad("Snare"));
    rig.turn_knobs(slot, &[(snare[0], Some(3.))]).unwrap();
    let mine = stands(&rig, slot);

    for index in 0..Instrument::Drums.presets().len() {
        rig.load_preset(slot, index).unwrap();
        let kit = Instrument::Drums.preset(index).unwrap();
        assert_eq!(stands(&rig, slot), kit);
        let usual = |id| first.iter().find(|knob| knob.0 == id).unwrap().1;
        let knobs = &rig.project().slot(slot).unwrap().knobs;
        assert!(knobs.iter().all(|(id, value)| usual(*id) != *value));
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(stands(&rig, slot), mine);
    }

    // The snare of kit 5, and then the same sound also under the tight snare.
    let kit = Instrument::Drums.preset(5).unwrap();
    let [snare, tight] = ["Snare", "Tight Snare"].map(pad);
    let from = PadSource::Kit { kit: 5, pad: snare };
    rig.edit(|e| set_pad(e, slot, snare, from)).unwrap();
    let new = stands(&rig, slot);
    for (n, (_, name)) in PADS.iter().enumerate() {
        let wanted = if n == snare { &kit } else { &first };
        assert_eq!(of_pad(&new, n), of_pad(wanted, n), "{name}");
    }
    rig.edit(|e| set_pad(e, slot, tight, PadSource::Pad(snare)))
        .unwrap();
    assert_eq!(of_pad(&stands(&rig, slot), tight), of_pad(&kit, snare));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(stands(&rig, slot), new);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(stands(&rig, slot), mine);
}

#[test]
fn the_same_kit_again_is_no_step() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK; 4]);
    let steps = |rig: &Rig| rig.editor().history().len();
    let count = steps(&rig);
    // New Drums are Studio, and the song gets only the name.
    let new = stands(&rig, slot);
    for _ in 0..2 {
        rig.load_preset(slot, 0).unwrap();
        assert_eq!(stands(&rig, slot), new);
        assert_eq!(steps(&rig), count + 1);
    }
    let count = count + 1;
    rig.load_preset(slot, 5).unwrap();
    assert_eq!(steps(&rig), count + 1);
    rig.load_preset(slot, 5).unwrap();
    let snare = PadSource::Kit { kit: 5, pad: 1 };
    rig.edit(|e| set_pad(e, slot, 1, snare)).unwrap();
    assert_eq!(steps(&rig), count + 1);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(stands(&rig, slot), Instrument::Drums.preset(0).unwrap());
}

/// A window tries a sound with a held knob before it keeps it.
#[test]
fn a_sound_that_was_tried_is_one_step_when_it_is_kept() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK; 4]);
    let all = knobs_of_pad(pad("Snare"));
    let [tune, sound] = [Of::Tune, Of::Sound].map(|of| all[of as usize]);
    rig.turn_knobs(slot, &[(tune, Some(5.))]).unwrap();
    let (new, steps) = (stands(&rig, slot), rig.editor().history().len());
    for n in [7., 8.] {
        rig.turn_by_hand(slot, &[(sound, n)], false).unwrap();
    }
    assert_eq!(rig.editor().history().len(), steps);
    rig.change_knobs("Change Pad", slot, &[(sound, 8.)])
        .unwrap();
    assert_eq!(rig.held_knobs().count(), 0);
    let knobs = |rig: &Rig| rig.project().slot(slot).unwrap().knobs.clone();
    assert_eq!(knobs(&rig).get(&sound), Some(&8.));
    assert_eq!(rig.editor().history().len(), steps + 1);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(stands(&rig, slot), new);
    assert!(rig.change_knobs("Change Pad", slot, &[(9999, 1.)]).is_err());
}

#[test]
fn a_pad_that_is_not_there_is_refused_whole() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK; 4]);
    let kit = |kit, pad| PadSource::Kit { kit, pad };
    for (to, from) in [
        (16, PadSource::Pad(0)),
        (0, PadSource::Pad(16)),
        (0, kit(0, 16)),
        (0, kit(99, 0)),
    ] {
        let count = rig.editor().history().len();
        assert!(rig.edit(|e| set_pad(e, slot, to, from)).is_err());
        assert_eq!(rig.editor().history().len(), count);
    }
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Bass", None))
        .unwrap();
    let synth = rig.insert_instrument(track, Instrument::Synth).unwrap();
    let refused = rig.edit(|e| set_pad(e, synth, 0, kit(1, 0)));
    assert!(refused.unwrap_err().to_string().contains("choose Drums"));
}

/// Waits until both have the same project.
fn agree(a: &mut Rig, b: &mut Rig) {
    until([a, b], "both have the same project", |[a, b]| {
        let is_done = |rig: &Rig| {
            rig.sharing().status == SharingStatus::Connected && rig.sharing().unsent == 0
        };
        is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
    });
}

/// A mixture of two kits is a kit that nobody has chosen.
#[test]
fn of_two_kits_at_once_one_is_there_whole() {
    let [mut a, mut b] = [Rig::new("Anna"), Rig::without_project("Ben")];
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    b.join(&a.sharing().invite.clone().unwrap());
    agree(&mut a, &mut b);
    let slot = drums(&mut a, [KICK, SNARE, KICK, SNARE]);
    agree(&mut a, &mut b);
    let count = Instrument::Drums.presets().len();
    // Also from a kit to new Drums, whose knobs all go from the song.
    for (n, m) in (0..count).map(|n| (n, (n + 1) % count)).chain([(0, 0)]) {
        a.load_preset(slot, n).unwrap();
        b.load_preset(slot, m).unwrap();
        agree(&mut a, &mut b);
        let there = stands(&a, slot);
        let kits = [n, m].map(|n| Instrument::Drums.preset(n).unwrap());
        assert!(kits.contains(&there), "{n} and {m}");
        assert_eq!(stands(&b, slot), there);
    }
    // One pad, and the kit around it.
    let snare = pad("Snare");
    let from = |kit| PadSource::Kit { kit, pad: snare };
    a.edit(|e| set_pad(e, slot, snare, from(5))).unwrap();
    b.edit(|e| set_pad(e, slot, snare, from(9))).unwrap();
    agree(&mut a, &mut b);
    let now = of_pad(&stands(&a, slot), snare);
    let kits = [5, 9].map(|n| of_pad(&Instrument::Drums.preset(n).unwrap(), snare));
    assert!(kits.contains(&now));
}

#[test]
fn a_kit_loaded_in_a_group_wins_every_knob() {
    let [mut a, mut b] = [Rig::new("Anna"), Rig::without_project("Ben")];
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    b.join(&a.sharing().invite.clone().unwrap());
    agree(&mut a, &mut b);
    let slot = drums(&mut a, [KICK; 4]);
    agree(&mut a, &mut b);

    let kick = sound_knobs().next().unwrap();
    a.close();
    b.until("Ben is offline", |b| {
        matches!(b.sharing().status, SharingStatus::Offline(_))
    });
    b.edit(|e| e.turn_knobs(slot, &[(kick, Some(2.))])).unwrap();
    let ben = b.editor().history().last().unwrap().id;
    b.close();

    let kit = Instrument::Drums
        .presets()
        .iter()
        .position(|name| *name == "Gated Hall")
        .unwrap();
    a.open();
    assert_eq!(a.project().slot(slot).unwrap().knobs.get(&kick), None);
    a.edit(|e| {
        e.set_clock_correction(1000);
        e.group("Change Sound and Kit", |e| {
            e.turn_knobs(slot, &[(kick, Some(1.))])?;
            let kits = FactoryDevice::Instrument(Instrument::Drums).presets();
            load(e, slot, &kits[kit]).unwrap();
            Ok(())
        })
    })
    .unwrap();
    assert!(a.editor().history().last().unwrap().id > ben);
    a.until("the server has Anna's kit", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });

    b.open();
    agree(&mut a, &mut b);
    let wanted = Instrument::Drums.preset(kit).unwrap();
    for rig in [&a, &b] {
        assert_eq!(rig.knob(slot, kick), Some(0.));
        assert_eq!(stands(rig, slot), wanted);
    }
}

/// A wrong sound that nobody tells of is worse than none.
#[test]
fn a_sound_of_a_newer_moss_is_told() {
    let sound = sound_knobs().next().unwrap();
    type Edit = fn(&mut Editor, SlotId, u16) -> Result<(), EditError>;
    let edits: [(&str, Edit); 4] = [
        ("a sound", |e, slot, sound| {
            e.turn_knobs(slot, &[(sound, Some(100.))])
        }),
        ("a curve to a sound", |e, slot, sound| {
            let of = Automated::Knob(slot, sound);
            e.set_knob_end(|_, _| 1.);
            e.add_points(of, &[(0, 0.), (BAR, 100. / 127.)]).map(drop)
        }),
        ("a knob", |e, slot, _| {
            e.turn_knobs(slot, &[(2999, Some(1.))])
        }),
        ("a curve", |e, slot, _| {
            let of = Automated::Knob(slot, 2188);
            e.add_points(of, &[(0, 0.5)]).map(drop)
        }),
    ];
    for (what, edit) in edits {
        let mut rig = Rig::new("Anna");
        let slot = drums(&mut rig, [KICK; 4]);
        assert!(peak(&bounce(&mut rig)) > 0.1);
        rig.edit(|e| edit(e, slot, sound)).unwrap();
        rig.tick();
        let update = "Update Moss to use “Drums”.";
        assert_eq!(
            rig.slot_state(slot).status,
            SlotStatus::Crashed(update.into()),
            "{what}"
        );
        let path = rig.folder().join("refused.wav");
        let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
        let refused = finish(&mut rig, job.unwrap()).unwrap_err();
        assert!(refused.ends_with(update), "{what}: {refused}");
        rig.undo(UndoScope::Everything).unwrap();
        rig.tick();
        assert!(peak(&bounce(&mut rig)) > 0.1, "{what}");
    }
}

/// Songs can have such numbers from long ago, and Drums have never minded them.
#[test]
fn other_unknown_numbers_change_nothing() {
    let mut rig = Rig::new("Anna");
    let slot = drums(&mut rig, [KICK, SNARE, KICK, SNARE]);
    let before = bounce(&mut rig);
    rig.edit(|e| {
        e.turn_knobs(slot, &[(302, Some(5.)), (2099, Some(1.)), (3000, Some(1.))])?;
        e.add_points(Automated::Knob(slot, 305), &[(0, 0.5)])
            .map(drop)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
    assert!(before == bounce(&mut rig));
}

/// Written with the libraries at v0.2.13: four tracks, each with Drums and all keys that these play.
/// On Untouched nothing is turned, on Deep Room this kit of then is loaded, on Turned each of the 80
/// knobs stands elsewhere, and on Moved curves go through four of them.
#[test]
fn drums_of_0_2_13_keep_every_knob_and_curve() {
    let mut rig = Rig::without_project("Ben");
    let old = fs::read("tests/fixtures/0.2.13/drums.log").unwrap();
    let log = rig.song().join("changes.log");
    fs::create_dir_all(rig.song()).unwrap();
    fs::write(&log, &old).unwrap();
    rig.open();
    rig.tick();
    assert!(rig.notices().is_empty(), "{:?}", rig.notices());
    rig.until("all four have started", |rig| {
        let tracks = rig.project().tracks_in_order();
        tracks.iter().all(|track| {
            let slot = rig.project().instrument(track.id).unwrap().id;
            rig.slot_state(slot).status == SlotStatus::Ready
        })
    });
    let slot = |name: &str| {
        let tracks = rig.project().tracks_in_order();
        let track = tracks.iter().find(|t| t.name == name).unwrap().id;
        rig.project().instrument(track).unwrap()
    };
    let old_knobs = &Instrument::Drums.parameters()[..80];
    assert!(old_knobs.iter().map(|knob| knob.id).eq(2100..2180));

    assert!(slot("Untouched").knobs.is_empty());
    let kit = &slot("Deep Room").knobs;
    assert_eq!(kit.len(), 80);
    for (n, pad) in kit.values().collect::<Vec<_>>().chunks(5).enumerate() {
        let pan = old_knobs[5 * n + 4].default;
        let tune = if n == 0 { -4. * 0.6 } else { -4. };
        assert_eq!(pad, [&tune, &154., &37., &0., &pan], "{}", PADS[n].1);
    }
    let turned = &slot("Turned").knobs;
    assert_eq!(turned.len(), 80);
    for (n, knob) in old_knobs.iter().enumerate() {
        let wanted = knob.from_unit(((n * 37) % 80 + 1) as f64 / 82.);
        assert_eq!(turned[&knob.id], wanted, "{} {}", knob.group, knob.name);
    }
    let moved = slot("Moved").id;
    assert!(slot("Moved").knobs.is_empty());
    let line = |of: Automated| -> Vec<_> {
        let points = rig.project().points(of);
        points
            .iter()
            .map(|point| (point.tick, point.value))
            .collect()
    };
    for (id, wanted) in [
        (2100, vec![(0, 0.), (12 * BEAT, 1.)]),
        (2108, vec![(0, 1.), (4 * BEAT, 0.5), (8 * BEAT, 0.)]),
        (2141, vec![(0, 0.25), (6 * BEAT, 0.75)]),
        (2179, vec![(BEAT, 0.1), (5 * BEAT, 0.9)]),
    ] {
        assert_eq!(line(Automated::Knob(moved, id)), wanted, "{id}");
    }
    // The new knobs are where they are in new Drums, and all four play.
    let new = &Instrument::Drums.parameters()[80..];
    for name in ["Untouched", "Deep Room", "Turned", "Moved"] {
        let id = slot(name).id;
        assert_eq!(rig.slot_state(id).status, SlotStatus::Ready);
        for knob in new {
            assert_eq!(rig.knob(id, knob.id), Some(knob.default));
        }
    }
    let sound = bounce(&mut rig);
    assert!(peak(&sound) > 0.1 && sound.iter().all(|x| x.is_finite()));
    // Opening and playing it writes nothing over what 0.2.13 has written.
    assert!(fs::read(&log).unwrap().starts_with(&old));
}

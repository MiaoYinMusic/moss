//! The Wave Synth in a song. It has a file of its own because its switch is for the whole
//! process, and all other tests see Moss without it.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::Duration;

use freezing::*;
use moss_project_model::{Automated, EditError, Editor, SlotId, TrackId, TrackKind, UndoScope};
use moss_project_session::{
    BounceRange, Format, FreezeState, Instrument, SharingStatus, SlotStatus, built_in_parameters,
    modulations, offer_wave_synth,
};
use support::{Rig, peak, until};

const TABLE: u16 = 4101;
/// What to say about something that only a newer Moss has.
const UPDATE: &str = "Update Moss to use “Wave Synth”.";

/// A bar of notes on a Wave Synth.
fn lead(rig: &mut Rig) -> (TrackId, SlotId) {
    offer_wave_synth();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    play_notes(rig, track, 0, BAR);
    until_all_play(rig, track);
    (track, slot)
}

/// The id of a knob, or of an amount.
fn id(rig: &Rig, slot: SlotId, name: &str) -> u16 {
    let device = &rig.project().slot(slot).unwrap().device;
    let all = built_in_parameters(device).unwrap().iter();
    let mut all = all.chain(modulations(device));
    let found = all.find(|p| format!("{} {}", p.group, p.name).trim() == name);
    found.unwrap_or_else(|| panic!("no {name}")).id
}

// ---- what only a newer Moss has ---------------------------------------------------

fn told() -> SlotStatus {
    SlotStatus::Crashed(UPDATE.into())
}

type Edit = fn(&mut Editor, SlotId) -> Result<(), EditError>;

/// The slot falls silent and says why, and no file is made of that. Without the edit it plays
/// again.
#[track_caller]
fn assert_told(what: &str, edit: Edit) {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    assert!(peak(&listen(&mut rig, 1)) > 0.02);
    rig.edit(|e| edit(e, slot)).unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, told(), "{what}");
    assert_eq!(peak(&listen(&mut rig, 1)), 0.0, "{what}");
    let refused = rig.freeze_track(track).unwrap_err().to_string();
    assert_eq!(refused, UPDATE, "{what}");
    let path = rig.folder().join("Song.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    let refused = finish(&mut rig, job.unwrap()).unwrap_err();
    assert!(refused.ends_with(UPDATE), "{what}: {refused}");
    assert!(!path.exists(), "{what}");

    rig.undo(UndoScope::Everything).unwrap();
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 1)) > 0.02, "{what}");
    freeze(&mut rig, track).unwrap();
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
}

#[test]
fn an_unknown_table_is_told_and_not_frozen() {
    assert_told("a knob", |e, slot| {
        e.turn_knobs(slot, &[(TABLE, Some(100.0))])
    });
    assert_told("a point", |e, slot| {
        let of = Automated::Knob(slot, TABLE);
        e.add_points(of, &[(0, 0.0), (BAR, 100.0 / 127.0)])
            .map(drop)
    });
}

#[test]
fn an_unknown_id_is_told() {
    assert_told("a knob", |e, slot| e.turn_knobs(slot, &[(4999, Some(1.0))]));
    // Source 30 of 32.
    assert_told("a modulation", |e, slot| {
        e.turn_knobs(slot, &[(16384 + 30 * 1024, Some(1.0))])
    });
    assert_told("a curve", |e, slot| {
        let of = Automated::Knob(slot, 4999);
        e.add_points(of, &[(0, 0.5)]).map(drop)
    });
}

#[test]
fn a_curve_that_is_switched_off_is_not_told() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    rig.edit(|e| {
        e.add_points(Automated::Knob(slot, 4999), &[(0, 0.5)])?;
        e.ignore_automation(&[track], true)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
}

/// Anna shares her song, and Ben joins it.
fn together() -> (Rig, Rig) {
    offer_wave_synth();
    let [mut a, mut b] = [Rig::new("Anna"), Rig::without_project("Ben")];
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    let invite = a.sharing().invite.clone().unwrap();
    b.join(&invite);
    agree(&mut a, &mut b);
    (a, b)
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

#[test]
fn it_is_told_while_playing() {
    let (mut a, mut b) = together();
    let (track, slot) = lead(&mut a);
    play_notes(&mut a, track, BAR, 8 * BAR);
    agree(&mut a, &mut b);
    a.play_from(0);
    assert!(peak(&a.play_for(Duration::from_millis(500))) > 0.02);

    // Ben has a newer Moss.
    b.edit(|e| e.turn_knobs(slot, &[(TABLE, Some(100.0))]))
        .unwrap();
    agree(&mut a, &mut b);
    a.tick();
    assert_eq!(a.slot_state(slot).status, told());
    a.play_for(Duration::from_millis(100));
    assert_eq!(peak(&a.play_for(Duration::from_millis(500))), 0.0);

    b.edit(|e| e.turn_knobs(slot, &[(TABLE, None)])).unwrap();
    agree(&mut a, &mut b);
    until_all_play(&mut a, track);
    assert!(peak(&a.play_for(Duration::from_millis(1000))) > 0.02);
}

// ---- names --------------------------------------------------------------------------

#[test]
fn a_modulation_on_a_curve_has_a_name() {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let named = |name| Automated::Knob(slot, id(&rig, slot, name));
    for (of, wanted) in [
        (named("Osc A Table"), "1 Wave Synth Osc A Table"),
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

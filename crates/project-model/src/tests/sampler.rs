//! What a Sampler knows of its zones, besides their settings.

use crate::tests::*;
use crate::{Sound, Zone, ZoneId};

fn sampler(e: &mut Editor) -> (TrackId, SlotId) {
    let track = e.synth_track("Loops");
    let old = e.project().instrument(track).unwrap().id;
    let device = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    (track, e.replace_slot(old, device, None).unwrap())
}

fn looped() -> Zone {
    Zone {
        sustain: Some((100, 9100)),
        crossfade: 700,
        ..Zone::new(hash(77), 48000)
    }
}

/// As 0.2.13 makes it.
fn old_zone(e: &mut Editor, slot: SlotId, zone: Zone) -> ZoneId {
    e.edit(crate::ChangeKind::Edit, "Add Sample", |e| {
        Ok(e.create_zone(slot, zone))
    })
    .unwrap()
}

fn sounds(e: &Editor, slot: SlotId) -> Vec<Sound> {
    e.project().sounds(slot).collect()
}

/// Without the zone itself.
fn loops(sound: Sound) -> (bool, Option<bool>) {
    (sound.bounce, sound.release)
}

#[test]
fn only_a_new_zone_says_how_it_loops() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (_, slot) = sampler(e);
    let old = old_zone(e, slot, looped());
    let new = e.add_zone(slot, looped()).unwrap();
    let of = |e: &Editor, id| loops(e.project().sound(id).unwrap());
    assert_eq!(of(e, old), (false, None));
    assert_eq!(of(e, new), (false, Some(true)));
    // Its other settings leave it as it is.
    let louder = Zone {
        gain_db: 3.,
        ..looped()
    };
    e.change_zone(old, louder).unwrap();
    assert_eq!(of(e, old), (false, None));
    e.set_loop_release(old, false).unwrap();
    e.set_loop_bounce(old, true).unwrap();
    assert_eq!(of(e, old), (true, Some(false)));
    e.undo(crate::UndoScope::Edits).unwrap();
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(of(e, old), (false, None));
    check(e);
}

#[test]
fn a_copy_of_a_track_loops_like_the_original() {
    let mut band = Band::new(1);
    let e = &mut band.editors[0];
    let (track, slot) = sampler(e);
    old_zone(e, slot, looped());
    let named = e.add_named_zone(slot, looped(), "pad.wav").unwrap();
    e.set_loop_bounce(named, true).unwrap();
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let copy = e.project().instrument(copy).unwrap().id;
    let all = |slot| -> Vec<_> {
        let sounds = sounds(e, slot).into_iter();
        let mut all: Vec<_> = sounds
            .map(|it| (loops(it), e.zone_name(it.id).map(str::to_owned), it.zone))
            .collect();
        all.sort_by_key(|(loops, ..)| *loops);
        all
    };
    assert_eq!(all(copy), all(slot));
    assert_eq!(all(copy).len(), 2);
    let ids = |slot| sounds(e, slot).iter().map(|it| it.id).collect::<Vec<_>>();
    assert!(ids(copy).iter().all(|id| !ids(slot).contains(id)));
    check(e);
}

#[test]
fn two_people_can_change_a_loop_and_how_it_runs() {
    let mut band = Band::new(2);
    let (_, slot) = sampler(&mut band.editors[0]);
    let zone = band.editors[0].add_zone(slot, looped()).unwrap();
    band.sync_all();
    let shorter = Zone {
        sustain: Some((100, 5100)),
        ..looped()
    };
    band.editors[0].change_zone(zone, shorter).unwrap();
    band.editors[1].set_loop_bounce(zone, true).unwrap();
    band.editors[1].set_loop_release(zone, false).unwrap();
    band.sync_all();
    let sound = Sound {
        id: zone,
        zone: shorter,
        bounce: true,
        release: Some(false),
    };
    assert_eq!(sounds(&band.editors[1], slot), [sound]);
}

//! EQs in a song that an older version has saved.

use std::path::Path;

use super::project_folder::Scratch;
use super::*;
use crate::{Automated, BuiltIn, Slot};

/// 0.2.13 has saved the song in `fixtures/0.2.13`, so do not make this file again. Its tracks:
/// an EQ that nobody has touched, one with every knob away from its default, one as in a usual
/// mix, and one with curves.
fn song_of_0_2_13(scratch: &Scratch) -> Editor {
    std::fs::create_dir(scratch.project()).unwrap();
    let old = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures/0.2.13");
    let old = Path::new(old).join("eq.log");
    std::fs::copy(old, scratch.project().join("changes.log")).unwrap();
    let (e, repaired) = Editor::open(&scratch.project(), person(0)).unwrap();
    assert_eq!(repaired, None);
    check(&e);
    e
}

fn eq_of<'a>(e: &'a Editor, name: &str) -> (TrackId, &'a Slot) {
    let project = e.project();
    let mut tracks = project.tracks_in_order().into_iter();
    let track = tracks.find(|t| t.name == name).unwrap().id;
    let mut slots = project.slots(track).iter();
    let eq = slots.find(|slot| slot.device.built_in().is_some());
    (track, eq.unwrap())
}

#[test]
fn an_eq_of_0_2_13_keeps_every_knob_and_curve() {
    let scratch = Scratch::new("eq-0.2.13");
    let e = song_of_0_2_13(&scratch);
    assert!(eq_of(&e, "Plain").1.knobs.is_empty());
    let mut knobs = vec![(0, -3.5)];
    for band in 1..=8_u16 {
        let n = f64::from(band);
        let (on, number) = match band {
            1 => (1., 1.),
            8 => (1., 2.),
            _ => (f64::from(band % 2), 4.5 - 1.5 * n),
        };
        let hz = 40. * 2_f64.powi(i32::from(band) - 1) + 7.25;
        let base = band * 100;
        let numbers = [on, hz, number, 0.5 + 0.25 * n];
        knobs.extend((base..).zip(numbers));
    }
    let stored = &eq_of(&e, "Every Knob").1.knobs;
    let stored: Vec<_> = stored.iter().map(|(id, value)| (*id, *value)).collect();
    assert_eq!(stored, knobs);

    let slot = eq_of(&e, "Curves").1.id;
    for (id, points) in [
        (301, &[(0, 0.1), (4 * BAR, 0.9)][..]),
        (302, &[(0, 0.5), (2 * BAR, 0.75), (4 * BAR, 0.25)]),
        (400, &[(0, 1.), (BAR, 0.), (2 * BAR, 1.)]),
        (102, &[(0, 0.), (BAR, 0.5), (3 * BAR, 1.)]),
        (0, &[(0, 0.5), (4 * BAR, 0.6)]),
    ] {
        let curve = e.project().heard_curve(Automated::Knob(slot, id)).unwrap();
        let stored = curve.points().iter().map(|point| (point.0, point.1));
        assert_eq!(stored.collect::<Vec<_>>(), points, "{id}");
    }
}

/// Frozen tracks and the prints of others would be lost.
#[test]
fn an_eq_that_sounds_as_before_keeps_its_recipe() {
    let scratch = Scratch::new("eq-recipe-0.2.13");
    let e = song_of_0_2_13(&scratch);
    for (name, key) in [
        (
            "Plain",
            "d4963189725b1d8b2962d979f470483cb700adab9e605c80d2016de65e488969",
        ),
        (
            "Every Knob",
            "eded56e85aa3a780b51a992eb0be6d7dde0aa451a2ff6b947aeed13f608aea4f",
        ),
        (
            "Still",
            "956cc8c9f5ba21017f1375b922db599c43dd2a769e29aaa88ab36a0489418402",
        ),
        (
            "Curves",
            "3bf0360aad534d299cf2dd9a058e435ba3e93469138c1f758f984b2f9b826228",
        ),
    ] {
        let now = e.project().freeze_key(eq_of(&e, name).0).unwrap();
        // The shelves of "Every Knob" have a high Q, and those were wrong near the top. A curve
        // can switch a band on, which was a thump.
        let is_same = FileHash(now.own).to_string() == key;
        assert_eq!(is_same, ["Plain", "Still"].contains(&name), "{name}");
    }
}

#[test]
fn an_eq_that_0_2_13_would_play_otherwise_gets_another_recipe() {
    let mut e = editor(0);
    let track = e.audio_track();
    let device = Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "EQ".to_owned(),
    });
    let eq = e.add_slot(track, device.clone(), None, None).unwrap();
    let is_new = |e: &Editor| {
        e.project()
            .algorithm(e.project().slot(eq).unwrap())
            .is_some()
    };
    // Values that it had, and new knobs that nobody hears without others.
    let old = [
        (0, 3.),
        (2, 100.),
        (100, 1.),
        (102, 2.),
        (104, 6.),
        (105, 3.),
        (203, 0.707),
        (303, 9.),
        (306, 2.),
        (309, -40.),
        (310, 5.),
        (311, 9.),
        (705, 2.),
        (707, 0.),
    ];
    for (id, value) in old {
        e.turn_knobs(eq, &[(id, Some(value))]).unwrap();
        assert!(!is_new(&e), "{id}");
    }
    for (id, value) in [
        (1, 1.),
        (2, 50.),
        (102, 0.2),
        (802, 1.4),
        (105, 4.),
        (305, 5.),
        (507, 3.),
        (608, -6.),
    ] {
        let before = e.project().slot(eq).unwrap().knobs.get(&id).copied();
        e.turn_knobs(eq, &[(id, Some(value))]).unwrap();
        assert!(is_new(&e), "{id}");
        e.turn_knobs(eq, &[(id, before)]).unwrap();
        assert!(!is_new(&e), "{id}");
    }
    e.add_points(Automated::Knob(eq, 0), &[(0, 0.2), (BAR, 0.6)])
        .unwrap();
    assert!(!is_new(&e), "the Output Gain glides as before");
    for id in [301, 201, 603] {
        e.add_points(Automated::Knob(eq, id), &[(0, 0.2), (BAR, 0.6)])
            .unwrap();
        assert!(!is_new(&e), "a curve on {id}");
    }
    for id in [101, 302, 400, 508] {
        let mut e = editor(0);
        let track = e.audio_track();
        let slot = e.add_slot(track, device.clone(), None, None).unwrap();
        e.add_points(Automated::Knob(slot, id), &[(0, 0.2), (BAR, 0.6)])
            .unwrap();
        let slot = e.project().slot(slot).unwrap();
        assert!(e.project().algorithm(slot).is_some(), "a curve on {id}");
    }
}

#[test]
fn a_high_cut_before_a_moving_band_changes_the_recipe() {
    let frequencies = (2..=7).map(|band| band * 100 + 1);
    let bell_qs = (3..=6).map(|band| band * 100 + 3);
    for knob in frequencies.chain(bell_qs) {
        let base = knob / 100 * 100;
        let mut e = editor(0);
        let track = e.audio_track();
        let device = Device::BuiltIn(BuiltIn {
            effect: 1,
            name: "EQ".to_owned(),
        });
        let eq = e.add_slot(track, device, None, None).unwrap();
        e.add_points(Automated::Knob(eq, knob), &[(0, 0.2), (BAR, 0.6)])
            .unwrap();
        for (knobs, algorithm) in [
            ([(100, 1.), (800, 0.), (base, 1.), (base + 2, 6.)], None),
            ([(100, 0.), (800, 1.), (base, 0.), (base + 2, 6.)], None),
            ([(100, 0.), (800, 1.), (base, 1.), (base + 2, 0.)], None),
            ([(100, 0.), (800, 1.), (base, 1.), (base + 2, 6.)], Some(2)),
        ] {
            let knobs = knobs.map(|(id, value)| (id, Some(value)));
            e.turn_knobs(eq, &knobs).unwrap();
            let actual = e.project().algorithm(e.project().slot(eq).unwrap());
            assert_eq!(actual, algorithm, "{knob}: {knobs:?}");
        }
    }
}

#[test]
fn a_shelfs_q_changes_the_recipe_only_when_it_is_heard() {
    for base in [200, 700] {
        let mut e = editor(0);
        let track = e.audio_track();
        let device = Device::BuiltIn(BuiltIn {
            effect: 1,
            name: "EQ".to_owned(),
        });
        let eq = e.add_slot(track, device, None, None).unwrap();
        e.turn_knobs(eq, &[(base + 3, Some(2.))]).unwrap();
        let algorithm = |e: &Editor| e.project().algorithm(e.project().slot(eq).unwrap());
        assert_eq!(algorithm(&e), None);
        e.turn_knobs(eq, &[(base + 2, Some(6.))]).unwrap();
        assert_eq!(algorithm(&e), Some(2));
        e.turn_knobs(eq, &[(base, Some(0.))]).unwrap();
        assert_eq!(algorithm(&e), None);
        e.turn_knobs(eq, &[(base + 3, None)]).unwrap();
        e.add_points(Automated::Knob(eq, base + 3), &[(0, 0.2), (BAR, 0.6)])
            .unwrap();
        assert_eq!(algorithm(&e), None);
        e.turn_knobs(eq, &[(base, None)]).unwrap();
        assert_eq!(algorithm(&e), Some(2));
        e.turn_knobs(eq, &[(base + 2, None)]).unwrap();
        assert_eq!(algorithm(&e), None);
    }
}

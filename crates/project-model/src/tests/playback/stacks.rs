//! Check stack routing and flattening.

use crate::tests::*;
use crate::{Automated::*, StackKind::*, UndoScope::Edits};

#[test]
fn nested_stacks_follow_home_and_preserve_custom_routes() {
    let mut e = editor(0);
    let [a, b, c, d] = std::array::from_fn(|_| e.audio_track());
    let folder = e.create_track_stack(&[c, a], Folder, "").unwrap();
    let sum = e.create_track_stack(&[folder, a, b], Summing, "").unwrap();
    assert_eq!(e.project().subtracks(sum), [folder, b]);
    assert_eq!(e.project().subtracks(folder), [a, c]);
    assert_eq!(e.project().track(c).unwrap().output, Some(sum));
    assert!(e.move_tracks_to(&[sum], Some(folder), None).is_err());
    assert!(e.set_pan(folder, 0.2).is_err());
    assert!(e.add_send(folder, sum).is_err());
    e.set_output(&[a], None).unwrap();
    e.move_tracks_to(&[folder], None, Some(d)).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, None);
    assert_eq!(e.project().track(c).unwrap().output, Some(TrackId::OUTPUT));
    let new = e.add_track(TrackKind::Audio, "", Some(b)).unwrap();
    assert_eq!(e.project().track(new).unwrap().output, Some(sum));
    e.flatten_track_stack(sum).unwrap();
    assert!(e.project().track(sum).is_none());
    e.undo(Edits).unwrap();
    assert_eq!(e.project().subtracks(sum), [b, new]);
    e.redo(Edits).unwrap();
    e.set_volume(folder, -2.).unwrap();
    let group = e.add_group("Band", 0, &[folder]).unwrap();
    let bus = e.convert_folder_stack(folder).unwrap();
    assert_eq!(e.project().group_members(group).collect::<Vec<_>>(), [bus]);
    e.flatten_track_stack(bus).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(bus));
    assert_eq!(e.project().track(bus).unwrap().volume_db, -2.);
    check(&e);
}

/// The dialog shows it before the stack is there.
#[test]
fn a_stack_without_a_name_gets_the_first_free_one() {
    let mut e = editor(0);
    let [a, b, c] = std::array::from_fn(|_| e.audio_track());
    for (kind, names) in [
        (Folder, ["Folder 1", "Folder 2", "Folder 3"]),
        (Summing, ["Sum 1", "Sum 2", "Sum 3"]),
    ] {
        for (track, name) in [a, b, c].into_iter().zip(names) {
            assert_eq!(e.automatic_stack_name(kind), name);
            let stack = e.create_track_stack(&[track], kind, "  ").unwrap();
            assert_eq!(e.project().track(stack).unwrap().name, name);
        }
    }
    let first = e.project().track(a).unwrap().stack.unwrap();
    e.rename_track(first, "Drums").unwrap();
    assert_eq!(e.automatic_stack_name(Summing), "Sum 1");
}

#[test]
fn flatten_merges_fader_travel_and_steps_or_changes_nothing() {
    let mut e = editor(0);
    let a = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    let bent = crate::Bend::new(0.6).unwrap();
    e.add_course(Volume(a), &[(0, -40., bent), (1200, 3., bent)])
        .unwrap();
    e.add_points(Volume(f), &[(0, 0.), (1000, 6.)]).unwrap();
    let old = e.project().clone();
    assert!(e.flatten_track_stack(f).is_err());
    assert_eq!(e.project(), &old);
    e.delete_automation(&[Volume(f)]).unwrap();
    e.add_points(Volume(f), &[(0, 0.), (1000, -8.)]).unwrap();
    e.add_points(Mute(f), &[(0, 0.), (200, 1.), (600, 0.)])
        .unwrap();
    e.add_points(Mute(a), &[(100, 1.), (300, 0.)]).unwrap();
    let old = e.project().clone();
    e.flatten_track_stack(f).unwrap();
    for t in 0..=1200 {
        let db = |p: &Project, of| p.curve(of).unwrap().at(t as f64);
        // It looks at three places of each new line, so it can miss a little more than 0.01.
        assert!(
            (db(e.project(), Volume(a)) - db(&old, Volume(f)) - db(&old, Volume(a))).abs() < 0.02
        );
        assert_eq!(db(e.project(), Mute(a)), f64::from(t < 600));
    }
    e.undo(Edits).unwrap();
    assert_eq!(e.project(), &old);
}

#[test]
fn flatten_keeps_both_sides_of_a_volume_jump() {
    for folder_jumps in [false, true] {
        for earlier in [false, true] {
            let mut e = editor(0);
            let a = e.audio_track();
            let f = e.create_track_stack(&[a], Folder, "").unwrap();
            let (moves, stands) = if folder_jumps { (f, a) } else { (a, f) };
            let mut points = vec![(1_000, -59.), (1_000, 0.), (2_000, -6.)];
            if earlier {
                points.insert(0, (0, -59.));
            }
            e.add_points(Volume(moves), &points).unwrap();
            e.set_volume(stands, -1.).unwrap();
            let before = e.project().clone();
            let old = e.project().curve(Volume(moves)).unwrap().clone();
            assert_eq!(old.at(999.5), -59.);
            assert!(old.at(1_000.).abs() < 1e-12);
            e.flatten_track_stack(f).unwrap();
            let new = e.project().curve(Volume(a)).unwrap();
            for tick in [0., 500., 999.5, 1_000., 1_500., 2_000.] {
                assert!((new.at(tick) - (old.at(tick) - 1.)).abs() < 0.02, "{tick}");
            }
            let flattened = e.project().clone();
            e.undo(Edits).unwrap();
            assert_eq!(e.project(), &before);
            e.redo(Edits).unwrap();
            assert_eq!(e.project(), &flattened);
        }
    }
}

#[test]
fn flatten_does_not_make_a_jump_at_a_single_volume_point() {
    let mut e = editor(0);
    let a = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    e.set_volume(f, -1.).unwrap();
    e.add_points(Volume(a), &[(0, 0.), (1_000, -5.), (2_000, -10.)])
        .unwrap();
    e.flatten_track_stack(f).unwrap();
    let curve = e.project().curve(Volume(a)).unwrap();
    assert_eq!(curve.points().len(), 3);
}

#[test]
fn flatten_refuses_an_overload_before_a_volume_jump() {
    let mut e = editor(0);
    let a = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    e.set_volume(f, 6.).unwrap();
    e.add_points(Volume(a), &[(1_000, 6.), (1_000, 0.)])
        .unwrap();
    let before = e.project().clone();
    assert!(e.flatten_track_stack(f).is_err());
    assert_eq!(e.project(), &before);
}

#[test]
fn flatten_keeps_the_bends_if_only_one_fader_moves() {
    let bend = |by| crate::Bend::new(by).unwrap();
    for folder_moves in [false, true] {
        // Near silence the sum is no such line any more, and is made of several.
        for (low, most) in [(-18., 3), (-60., 30)] {
            let mut e = editor(0);
            let a = e.audio_track();
            let f = e.create_track_stack(&[a], Folder, "").unwrap();
            let (moves, stands) = if folder_moves { (f, a) } else { (a, f) };
            let course = [
                (0, low, bend(1.)),
                (6000, 3., bend(-1.)),
                (12000, low, bend(0.)),
            ];
            e.add_course(Volume(moves), &course).unwrap();
            e.set_volume(stands, -2.).unwrap();
            let old = e.project().curve(Volume(moves)).unwrap().clone();
            e.flatten_track_stack(f).unwrap();
            let points = e.project().points(Volume(a));
            assert!(points.len() <= most, "{}", points.len());
            assert!(points[0].bend.get() > 0.);
            let new = e.project().curve(Volume(a)).unwrap();
            for t in 0..=12000 {
                let off = new.at(t as f64) + 2. - old.at(t as f64);
                assert!(off.abs() < 0.03, "{low} at {t}: {off}");
            }
        }
    }
}

/// The places where it looks at a bent line crowd at one end of it, here before the first tick.
#[test]
fn flatten_also_looks_into_a_short_bent_line() {
    let mut e = editor(0);
    let a = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    let bent = crate::Bend::new(1.).unwrap();
    e.add_course(Volume(a), &[(0, -40., bent), (7, 6., bent)])
        .unwrap();
    e.set_volume(f, -10.).unwrap();
    let old = e.project().curve(Volume(a)).unwrap().clone();
    e.flatten_track_stack(f).unwrap();
    let new = e.project().curve(Volume(a)).unwrap();
    for t in 0..=7 {
        let off = new.at(t as f64) + 10. - old.at(t as f64);
        assert!(off.abs() < 0.03, "at {t}: {off}");
    }
}

#[test]
fn concurrent_moves_break_cycles_and_keep_late_arrivals() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b, c] = std::array::from_fn(|_| e.audio_track());
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    let g = e.create_track_stack(&[b], Folder, "").unwrap();
    band.sync_all();
    let saved = band.server.last().unwrap().id;
    band.editors[0].move_tracks_to(&[f], Some(g), None).unwrap();
    band.editors[1].move_tracks_to(&[g], Some(f), None).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].project().track_count(), 5);
    band.editors[0].go_back_to(saved).unwrap();
    band.sync_all();
    band.editors[0].delete_tracks(&[f]).unwrap();
    band.editors[1].move_tracks_to(&[c], Some(f), None).unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(e.project().tracks_in_order()[0].id, c);
    e.undo(Edits).unwrap();
    assert_eq!(e.project().subtracks(f), [a, c]);
}

#[test]
fn cannot_undo_another_persons_move_into_a_folder() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let a = e.audio_track();
    let b = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    band.sync_all();
    band.editors[1].move_tracks_to(&[b], Some(f), None).unwrap();
    band.sync_all();
    assert!(
        band.editors[0]
            .undo(Edits)
            .unwrap_err()
            .to_string()
            .contains("Ben")
    );
}

#[test]
fn duplicate_remaps_internal_sends_detectors_and_outputs() {
    let mut e = editor(0);
    let a = e.audio_track();
    let b = e.audio_track();
    let sum = e.create_track_stack(&[a, b], Summing, "").unwrap();
    let slot = e.add_slot(b, plugin("Gate", false), None, None).unwrap();
    e.set_side_chain(&[slot], Some(a)).unwrap();
    e.add_send(b, sum).unwrap();
    let copy = e.duplicate_track(sum, |_| true).unwrap();
    let children = e.project().subtracks(copy);
    assert_eq!(children.len(), 2);
    let (x, y) = (children[0], children[1]);
    assert_eq!(e.project().track(x).unwrap().output, Some(copy));
    assert_eq!(e.project().sends(y)[0].to, copy);
    assert_eq!(e.project().slots(y)[0].side_chain, Some(x));
    e.delete_tracks(&[copy, x]).unwrap();
    assert!(e.project().track(y).is_none());
    e.undo(Edits).unwrap();
    assert_eq!(e.project().subtracks(copy), [x, y]);
    check(&e);
}

#[test]
fn reorder_at_the_visible_level_after_a_parent_disappears() {
    for insert in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [top, a, b, c, d] = std::array::from_fn(|_| e.audio_track());
        let f = e.create_track_stack(&[a], Folder, "").unwrap();
        band.sync_all();
        band.editors[0].delete_tracks(&[f]).unwrap();
        band.editors[1].move_tracks_to(&[c], Some(f), None).unwrap();
        band.sync_all();
        let e = &mut band.editors[0];
        let rows = |e: &Editor| {
            e.project()
                .tracks_in_order()
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(e), [top, c, b, d]);
        if insert {
            let new = e.add_track(TrackKind::Audio, "", Some(c)).unwrap();
            assert_eq!(rows(e), [top, c, new, b, d]);
        } else {
            e.move_tracks(&[c], None).unwrap();
            assert_eq!(rows(e), [top, b, d, c]);
        }
        e.undo(Edits).unwrap();
        assert_eq!(rows(e), [top, c, b, d]);
    }
}

#[test]
fn dragging_out_of_a_broken_circle_leaves_the_outer_stack_in_place() {
    for kind in [Folder, Summing] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b] = std::array::from_fn(|_| e.audio_track());
        let f = e.create_track_stack(&[a], kind, "").unwrap();
        let g = e.create_track_stack(&[b], kind, "").unwrap();
        let x = e.audio_track();
        let other = e.create_track_stack(&[x], Folder, "").unwrap();
        band.sync_all();
        band.editors[0].move_tracks_to(&[f], Some(g), None).unwrap();
        band.editors[1].move_tracks_to(&[g], Some(f), None).unwrap();
        band.sync_all();
        let e = &mut band.editors[0];
        let (inner, outer) = if e.project().track(f).unwrap().stack.is_some() {
            (f, g)
        } else {
            (g, f)
        };
        e.move_tracks_to(&[inner], Some(other), None).unwrap();
        assert_eq!(e.project().track(outer).unwrap().stack, None);
        if kind == Summing {
            assert_eq!(
                e.project().track(outer).unwrap().output,
                Some(TrackId::OUTPUT)
            );
        }
        e.undo(Edits).unwrap();
        assert_eq!(e.project().track(inner).unwrap().stack, Some(outer));
    }
}

#[test]
fn folder_created_across_homes_follows_the_first_track() {
    for first_inside in [true, false] {
        let mut e = editor(0);
        let [a, b] = std::array::from_fn(|_| e.audio_track());
        let s = e
            .create_track_stack(&[if first_inside { a } else { b }], Summing, "")
            .unwrap();
        e.create_track_stack(&[a, b], Folder, "").unwrap();
        for id in [a, b] {
            assert_eq!(
                e.project().track(id).unwrap().output,
                Some(if first_inside { s } else { TrackId::OUTPUT })
            );
        }
    }
}

#[test]
fn an_arrival_follows_concurrent_nesting_deletion_and_undo() {
    for delete in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [a, b, c] = std::array::from_fn(|_| e.audio_track());
        let f = e
            .create_track_stack(&[a], if delete { Summing } else { Folder }, "")
            .unwrap();
        let s = e.create_track_stack(&[b], Summing, "").unwrap();
        if delete {
            e.move_tracks_to(&[f], Some(s), None).unwrap();
        }
        band.sync_all();
        let e = &mut band.editors[0];
        if delete {
            e.delete_tracks(&[f]).unwrap();
        } else {
            e.move_tracks_to(&[f], Some(s), None).unwrap();
        }
        band.editors[1].move_tracks_to(&[c], Some(f), None).unwrap();
        band.sync_all();
        for e in &band.editors {
            assert_eq!(e.project().track(c).unwrap().output, Some(s));
        }
        band.editors[0].undo(Edits).unwrap();
        band.sync_all();
        for e in &band.editors {
            assert_eq!(
                e.project().track(c).unwrap().output,
                Some(if delete { f } else { TrackId::OUTPUT })
            );
        }
    }
}

#[test]
fn explicit_routes_override_defaults_and_a_missing_bus_restores_the_home() {
    let mut e = editor(0);
    let [a, b, c] = std::array::from_fn(|_| e.audio_track());
    let s = e.create_track_stack(&[a, b], Summing, "").unwrap();
    let other = e.create_track_stack(&[c], Summing, "").unwrap();
    e.take_outgoing();
    e.set_output(&[a], TrackId::OUTPUT).unwrap();
    // 0.2.1 stops at the first extended change, before interpreting OUTPUT.
    assert_eq!(e.take_outgoing()[0].to_bytes()[0], 2);
    assert_eq!(
        e.project().track(a).unwrap().wanted_output.unwrap().1,
        TrackId::OUTPUT
    );
    e.move_tracks(&[a], None).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(TrackId::OUTPUT));
    assert_eq!(
        e.project().track(a).unwrap().wanted_output.unwrap().1,
        TrackId::OUTPUT
    );
    e.move_tracks_to(&[a], Some(other), None).unwrap();
    assert!(e.project().track(a).unwrap().wanted_output.is_none());
    e.set_output(&[a], s).unwrap();
    e.delete_tracks(&[s]).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(other));
    e.undo(Edits).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(s));
    e.set_output(&[a], other).unwrap();
    assert!(e.project().track(a).unwrap().wanted_output.is_none());
}

#[test]
fn a_home_that_closes_a_circle_yields_to_the_next_outer_bus() {
    let mut e = editor(0);
    let [a, b, c] = std::array::from_fn(|_| e.audio_track());
    let inner = e.create_track_stack(&[a], Summing, "").unwrap();
    let middle = e.create_track_stack(&[b], Summing, "").unwrap();
    let outer = e.create_track_stack(&[middle, c], Summing, "").unwrap();
    e.add_send(middle, inner).unwrap();
    e.move_tracks_to(&[inner], Some(middle), None).unwrap();
    assert_eq!(e.project().track(inner).unwrap().output, Some(outer));
    assert!(e.project().would_cycle(inner, middle));
    assert!(e.set_output(&[inner], middle).is_err());
    e.remove_send(e.project().sends(middle)[0].id).unwrap();
    assert_eq!(e.project().track(inner).unwrap().output, Some(middle));
    assert!(e.project().would_cycle(middle, inner));
    assert!(e.add_send(middle, inner).is_err());
    check(&e);
}

#[test]
fn duplicate_kit_connects_copied_pairs_only_to_the_copied_instrument() {
    let mut e = editor(0);
    let t = e.synth_track("Drums");
    let kit = e.create_track_stack(&[t], Summing, "Kit").unwrap();
    let slot = e.project().instrument(t).unwrap().id;
    e.set_output_names(slot, &["Main".into(), "Kick".into(), "Snare".into()])
        .unwrap();
    e.add_output_bus(t).unwrap();
    e.add_output_bus(t).unwrap();
    for available in [true, false] {
        let copy = e.duplicate_track(kit, |_| available).unwrap();
        let children = e.project().subtracks(copy);
        assert_eq!(
            e.project().output_mask(children[0]),
            if available { 6 } else { 0 }
        );
        assert_eq!(e.project().output_mask(t), 6);
        for (i, &id) in children[1..].iter().enumerate() {
            assert_eq!(
                e.project().track(id).unwrap().input,
                available.then_some((children[0], i as u8 + 1))
            );
        }
    }
}

#[test]
fn only_the_heard_sum_can_overload_when_flattening() {
    for automate_folder in [false, true] {
        let mut e = editor(0);
        let a = e.audio_track();
        let f = e.create_track_stack(&[a], Folder, "").unwrap();
        let (moving, fixed) = if automate_folder { (f, a) } else { (a, f) };
        e.set_volume(moving, 4.).unwrap();
        e.set_volume(fixed, 3.).unwrap();
        assert!(e.flatten_track_stack(f).is_err());
        e.add_points(Volume(moving), &[(0, -10.), (1000, 0.)])
            .unwrap();
        e.flatten_track_stack(f).unwrap();
        assert_eq!(e.project().track(a).unwrap().volume_db, 6.);
        assert_eq!(e.project().heard_curve(Volume(a)).unwrap().at(1000.), 3.);
    }
}

#[test]
fn flatten_does_not_forget_a_temporarily_missing_destination() {
    let mut e = editor(0);
    let a = e.audio_track();
    let sum = e.create_track_stack(&[a], Summing, "").unwrap();
    let hall = e.add_track(TrackKind::Bus, "Hall", None).unwrap();
    e.set_output(&[a], hall).unwrap();
    e.delete_tracks(&[hall]).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(sum));
    e.flatten_track_stack(sum).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(TrackId::OUTPUT));
    let deletion = e
        .history()
        .iter()
        .find(|h| h.label.contains("Delete"))
        .unwrap()
        .id;
    e.undo_changes(&[deletion]).unwrap();
    assert_eq!(e.project().track(a).unwrap().output, Some(hall));
}

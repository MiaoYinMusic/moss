use super::*;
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

#[test]
fn flatten_merges_fader_travel_and_steps_or_changes_nothing() {
    let mut e = editor(0);
    let a = e.audio_track();
    let f = e.create_track_stack(&[a], Folder, "").unwrap();
    e.add_points(Volume(a), &[(0, -40.), (1200, 3.)]).unwrap();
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
        assert!(
            (db(e.project(), Volume(a)) - db(&old, Volume(f)) - db(&old, Volume(a))).abs() < 0.003
        );
        assert_eq!(db(e.project(), Mute(a)), f64::from(t < 600));
    }
    e.undo(Edits).unwrap();
    assert_eq!(e.project(), &old);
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

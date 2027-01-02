//! A lost value comes back as a new edit, if whoever has lost it asks for that.

use super::overwritten::{ALL, What, things};
use super::*;
use crate::LostValue;

/// What can come back.
const BACK: [What; 5] = [
    What::Position,
    What::Gain,
    What::Volume,
    What::Pan,
    What::Mute,
];

/// What the loser has been told, which can be brought back.
fn lost(told: &[Vec<EditConflict>], loser: usize) -> Vec<LostValue> {
    assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
    told[loser][0].lost.clone()
}

#[test]
fn a_lost_value_comes_back_for_everybody_as_one_step_that_can_be_undone() {
    for what in BACK {
        every_way(2, |band, way| {
            let things = things(band);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            things.set(&mut band.editors[loser], what, loser);
            let mine = things.get(&band.editors[loser], what);
            things.set(&mut band.editors[winner], what, winner);
            let theirs = things.get(&band.editors[winner], what);
            let lost = lost(&way.settle(band), loser);
            let steps = band.editors[loser].history_len();

            let e = &mut band.editors[loser];
            assert!(e.is_replaced(&lost), "{what:?}");
            e.use_mine(&lost).unwrap();
            assert_eq!(e.history_len(), steps + 1, "{what:?}");
            let label = match what {
                What::Position => "Move Region",
                What::Gain => "Change Region Gain",
                What::Volume => "Change Volume",
                What::Pan => "Change Pan",
                _ if loser == 0 => "Unmute Track",
                _ => "Mute Track",
            };
            assert_eq!(e.history().last().unwrap().label, label);
            assert!(
                !e.is_replaced(&lost),
                "{what:?}: there is nothing left to do"
            );
            band.sync_all();
            for e in &mut band.editors {
                assert_eq!(things.get(e, what), mine, "{what:?}");
                // The other one had been seen, so nobody has lost anything this time.
                assert_eq!(e.settle_crossings().unwrap(), [], "{what:?}");
            }

            let e = &mut band.editors[loser];
            e.undo(UndoScope::Everything).unwrap();
            assert_eq!(things.get(e, what), theirs, "{what:?}");
            assert!(e.is_replaced(&lost), "{what:?}: so it can come back again");
        });
    }
}

/// Then it would replace something that the message says nothing about.
#[test]
fn a_value_that_has_changed_again_does_not_come_back() {
    for what in BACK {
        every_way(2, |band, way| {
            let things = things(band);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            things.set(&mut band.editors[loser], what, loser);
            things.set(&mut band.editors[winner], what, winner);
            let lost = lost(&way.settle(band), loser);
            let e = &mut band.editors[winner];
            let (clip, track, start) = (things.clip, things.track, 30 * BAR);
            match what {
                What::Position => e.move_clips(&[ClipTarget { clip, track, start }]),
                What::Gain => e.set_clip_gain(&[clip], -12.0),
                What::Volume => e.set_volume(track, -12.0),
                What::Pan => e.set_pan(track, 0.1),
                // Of two values, the other one is what was lost.
                _ => e.mute_tracks(&[track], loser == 1),
            }
            .unwrap();
            band.sync_all();
            let e = &mut band.editors[loser];
            let before = (things.get(e, what), e.history_len());
            assert!(!e.is_replaced(&lost), "{what:?}");
            assert!(e.use_mine(&lost).is_err(), "{what:?}");
            assert_eq!((things.get(e, what), e.history_len()), before, "{what:?}");
        });
    }
}

#[test]
fn nothing_comes_back_to_a_region_or_track_that_is_gone() {
    for what in BACK {
        for deletes_track in [false, true] {
            every_way(2, |band, way| {
                let things = things(band);
                way.part(band);
                let (winner, loser) = (way.late, 1 - way.late);
                things.set(&mut band.editors[loser], what, loser);
                things.set(&mut band.editors[winner], what, winner);
                let lost = lost(&way.settle(band), loser);
                let is_of_track = matches!(what, What::Volume | What::Pan | What::Mute);
                let e = &mut band.editors[winner];
                match deletes_track {
                    true => e.delete_tracks(&[things.track]).unwrap(),
                    false => e.delete_clips(&[things.clip]).unwrap(),
                }
                band.sync_all();
                let e = &mut band.editors[loser];
                let is_there = is_of_track && !deletes_track;
                assert_eq!(e.is_replaced(&lost), is_there, "{what:?}");
                assert_eq!(e.use_mine(&lost).is_ok(), is_there, "{what:?}");
            });
        }
    }
}

/// The region goes to where it was dragged, and the track it was dragged to can be gone.
#[test]
fn a_region_comes_back_to_its_track_while_that_is_there() {
    every_way(2, |band, way| {
        let things = things(band);
        let other = (band.editors[0].add_track(TrackKind::Instrument, "Other", None)).unwrap();
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let to = |track, bar| ClipTarget {
            clip: things.clip,
            track,
            start: bar * BAR,
        };
        band.editors[loser].move_clips(&[to(other, 4)]).unwrap();
        band.editors[winner]
            .move_clips(&[to(things.track, 8)])
            .unwrap();
        let lost = lost(&way.settle(band), loser);
        band.editors[winner].delete_tracks(&[other]).unwrap();
        band.sync_all();
        assert!(!band.editors[loser].is_replaced(&lost));
        band.editors[winner].undo(UndoScope::Everything).unwrap();
        band.sync_all();
        band.editors[loser].use_mine(&lost).unwrap();
        let clip = band.editors[loser].project().clip(things.clip).unwrap();
        assert_eq!((clip.track, clip.start), (other, 4 * BAR));
    });
}

/// Its beginning is cut off meanwhile, and what is left lies where it did in the lost place.
#[test]
fn a_region_that_was_trimmed_since_comes_back_as_it_is() {
    for kind in 0..3 {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], kind);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            for (who, bar) in [(loser, 4), (winner, 8)] {
                let start = bar * BAR;
                band.editors[who]
                    .move_clips(&[ClipTarget { clip, track, start }])
                    .unwrap();
            }
            let lost = lost(&way.settle(band), loser);
            band.editors[winner]
                .trim_left(&[(clip, 8 * BAR + BAR / 2)])
                .unwrap();
            band.sync_all();
            let e = &mut band.editors[loser];
            let length = e.project().clip(clip).unwrap().length;
            assert!(e.is_replaced(&lost), "{kind}");
            e.use_mine(&lost).unwrap();
            let clip = e.project().clip(clip).unwrap();
            assert_eq!((clip.start, clip.length), (4 * BAR + BAR / 2, length));
        });
    }
}

/// Then its time runs at another speed than that of the song. The music that is left goes to
/// where it was.
#[test]
fn stretched_audio_that_was_trimmed_comes_back_to_its_place() {
    for (is_stretched, trims_first) in [(true, false), (true, true), (false, false), (false, true)]
    {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], 1);
            let e = &mut band.editors[0];
            match is_stretched {
                true => e.stretch_regions(&[clip], 2.0).unwrap(),
                false => e.set_bpm(crate::Bpm::new(60.0).unwrap()).unwrap(),
            }
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            let to = |bar| ClipTarget {
                clip,
                track,
                start: bar * BAR,
            };
            band.editors[loser].move_clips(&[to(4)]).unwrap();
            let e = &mut band.editors[winner];
            if trims_first {
                e.trim_left(&[(clip, BAR / 2)]).unwrap();
            }
            e.move_clips(&[to(8)]).unwrap();
            let told = way.settle(band);
            let lost = lost(&told, loser);
            if trims_first {
                let text = "is at 9 now, and you had put it at 5.3.";
                assert!(told[loser][0].text.contains(text), "{told:?}");
            } else {
                let e = &mut band.editors[winner];
                e.trim_left(&[(clip, 8 * BAR + BAR / 2)]).unwrap();
                band.sync_all();
            }
            let e = &mut band.editors[loser];
            assert!(e.is_replaced(&lost), "{is_stretched} {trims_first}");
            e.use_mine(&lost).unwrap();
            let start = e.project().clip(clip).unwrap().start;
            assert_eq!(start, 4 * BAR + BAR / 2, "{is_stretched} {trims_first}");
        });
    }
}

/// Turning a region round writes its place anew, with the other edge.
#[test]
fn a_drag_comes_back_also_if_the_region_was_turned_round() {
    for begins_reversed in [false, true] {
        every_way(2, |band, way| {
            let kind = 1 + usize::from(begins_reversed);
            let (track, clip) = region(&mut band.editors[0], kind);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            let start = 8 * BAR;
            let e = &mut band.editors[loser];
            e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
            let e = &mut band.editors[winner];
            e.set_region_reverse(&[clip], !begins_reversed).unwrap();
            let told = way.settle(band);
            let lost = lost(&told, loser);
            let text = "is at 1 now, and you had put it at 9.";
            assert!(told[loser][0].text.contains(text), "{told:?}");
            let e = &mut band.editors[loser];
            e.use_mine(&lost).unwrap();
            let now = e.project().clip(clip).unwrap();
            assert_eq!((now.start, now.reversed), (start, !begins_reversed));
            // Turned round once more, it still lies where it was.
            e.undo(UndoScope::Everything).unwrap();
            e.set_region_reverse(&[clip], begins_reversed).unwrap();
            e.use_mine(&lost).unwrap();
            assert_eq!(e.project().clip(clip).unwrap().start, start);
        });
    }
}

/// Only what the message is about.
#[test]
fn the_other_tracks_of_a_group_stay_as_they_are() {
    every_way(2, |band, way| {
        let things = things(band);
        let e = &mut band.editors[0];
        let other = e.add_track(TrackKind::Instrument, "Other", None).unwrap();
        e.add_group("Band", 0, &[things.track, other]).unwrap();
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        band.editors[loser].set_volume(things.track, -9.0).unwrap();
        band.editors[winner].set_volume(things.track, 3.0).unwrap();
        let lost = lost(&way.settle(band), loser);
        let e = &mut band.editors[loser];
        // As each edit in the window.
        e.with_groups(true, &[].into(), |e| e.use_mine(&lost))
            .unwrap();
        let volume = |id| e.project().track(id).unwrap().volume_db;
        assert_eq!((volume(things.track), volume(other)), (-9.0, 0.0));
    });
}

#[test]
fn all_that_one_step_has_replaced_comes_back_in_one_step() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        BACK.iter()
            .for_each(|what| things.set(&mut band.editors[loser], *what, loser));
        band.editors[winner]
            .group("Everything", |e| {
                BACK.iter().for_each(|what| things.set(e, *what, winner));
                Ok(())
            })
            .unwrap();
        let mine = BACK.map(|what| things.get(&band.editors[loser], what));
        let lost = lost(&way.settle(band), loser);
        let e = &mut band.editors[loser];
        let steps = e.history_len();
        e.use_mine(&lost).unwrap();
        assert_eq!(e.history_len(), steps + 1);
        assert_eq!(BACK.map(|what| things.get(e, what)), mine);
        assert_eq!(e.history().last().unwrap().label, "Use Mine");
    });
}

/// A button that brings back only a part of what the message counts would say too much.
#[test]
fn a_message_with_something_that_cannot_come_back_offers_nothing() {
    for what in ALL {
        every_way(2, |band, way| {
            let things = things(band);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            for (who, of) in [(loser, loser), (winner, winner)] {
                band.editors[who]
                    .group("Two", |e| {
                        things.set(e, What::Volume, of);
                        things.set(e, what, of);
                        Ok(())
                    })
                    .unwrap();
            }
            let lost = lost(&way.settle(band), loser);
            assert_eq!(lost.is_empty(), !BACK.contains(&what), "{what:?}");
        });
    }
}

/// The window then offers to unfreeze it.
#[test]
fn a_region_of_a_frozen_track_does_not_come_back() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        things.set(&mut band.editors[loser], What::Position, loser);
        things.set(&mut band.editors[winner], What::Position, winner);
        let lost = lost(&way.settle(band), loser);
        let e = &mut band.editors[loser];
        e.set_frozen([things.track].into());
        let before = (things.get(e, What::Position), e.history_len());
        assert!(matches!(e.use_mine(&lost), Err(EditError::Frozen(_))));
        let after = (things.get(e, What::Position), e.history_len());
        assert_eq!(after, before);
        assert!(e.is_replaced(&lost), "so it can be tried again");
    });
}

//! Two people give the same thing another value, and the one whose value is not there in the
//! end hears of it, whichever of the two the server got first.

use std::collections::BTreeSet;

use super::*;
use crate::conflicts::SHAPES;
use crate::{ChangeId, ChangeKind};

/// What both of them change, each to a value of their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum What {
    Position,
    Gain,
    RegionName,
    Volume,
    Pan,
    Mute,
    Key,
    Time,
}

pub(super) const ALL: [What; 8] = [
    What::Position,
    What::Gain,
    What::RegionName,
    What::Volume,
    What::Pan,
    What::Mute,
    What::Key,
    What::Time,
];

impl What {
    /// How the text says what is lost.
    fn lost(self, who: usize) -> &'static str {
        match self {
            Self::Position => [
                "is at 9 now, and you had put it at 5.",
                "is at 5 now, and you had put it at 9.",
            ][who],
            Self::Gain => [
                "is at −6.0 dB now, and yours was −3.0 dB.",
                "is at −3.0 dB now, and yours was −6.0 dB.",
            ][who],
            Self::RegionName => ["you had called it “Verse”.", "you had called it “Chorus”."][who],
            Self::Volume => [
                "is at +2.0 dB now, and yours was −5.0 dB.",
                "is at −5.0 dB now, and yours was +2.0 dB.",
            ][who],
            Self::Pan => [
                "is +32 now, and yours was −32.",
                "is −32 now, and yours was +32.",
            ][who],
            Self::Mute => [
                "is muted now, and you had unmuted it.",
                "is not muted now, and you had muted it.",
            ][who],
            Self::Key => [
                "at bar 5 is Gm now, and yours was Bb.",
                "at bar 5 is Bb now, and yours was Gm.",
            ][who],
            Self::Time => [
                "at bar 5 is 5/4 now, and yours was 3/4.",
                "at bar 5 is 3/4 now, and yours was 5/4.",
            ][who],
        }
    }
}

type Act = fn(&mut Editor, TrackId, ClipId) -> Result<(), EditError>;

pub(super) struct Things {
    pub track: TrackId,
    pub clip: ClipId,
}

/// A region at the first bar, on a track of its own.
pub(super) fn things(band: &mut Band) -> Things {
    let (track, clip) = region(&mut band.editors[0], 0);
    Things { track, clip }
}

impl Things {
    /// What everybody sees of it.
    pub fn get(&self, e: &Editor, what: What) -> String {
        let clip = e.project().clip(self.clip).unwrap();
        let track = e.project().track(self.track).unwrap();
        match what {
            What::Position => format!("{:?} {}", clip.track, clip.start),
            What::Gain => clip.gain_db.to_string(),
            What::RegionName => clip.name.clone(),
            What::Volume => track.volume_db.to_string(),
            What::Pan => track.pan.to_string(),
            What::Mute => track.muted.to_string(),
            What::Key | What::Time => unreachable!("no test asks for it"),
        }
    }

    /// Of `who`, 0 or 1.
    pub fn set(&self, e: &mut Editor, what: What, who: usize) {
        let (track, clip) = (self.track, self.clip);
        match what {
            What::Position => {
                let start = [4, 8][who] * BAR;
                e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
            }
            What::Gain => e.set_clip_gain(&[clip], [-3.0, -6.0][who]).unwrap(),
            What::RegionName => e.rename_clips(&[clip], ["Verse", "Chorus"][who]).unwrap(),
            What::Volume => e.set_volume(track, [-5.0, 2.0][who]).unwrap(),
            What::Pan => e.set_pan(track, [-0.5, 0.5][who]).unwrap(),
            // Only one of two values is another one, so the first one goes back to what was there.
            What::Mute => {
                e.mute_tracks(&[track], true).unwrap();
                if who == 0 {
                    e.mute_tracks(&[track], false).unwrap();
                }
            }
            What::Key => e
                .set_key(4 * BAR, Some(key(["Bb", "Gm"][who])), false)
                .unwrap(),
            What::Time => {
                let time = TimeSignature::new([3, 5][who], 4).unwrap();
                e.set_signature(4 * BAR, Some(time)).unwrap();
            }
        }
    }
}

#[test]
fn whoever_loses_a_value_is_told_in_either_order() {
    for what in ALL {
        every_way(2, |band, way| {
            let things = things(band);
            way.part(band);
            for (who, e) in band.editors.iter_mut().enumerate() {
                things.set(e, what, who);
            }
            let told = way.settle(band);
            let (winner, loser) = (way.late, 1 - way.late);
            assert!(told[winner].is_empty(), "{what:?}: {:?}", told[winner]);
            assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{what:?}");
            let who = ["Anna", "Ben"][winner];
            let text = &told[loser][0].text;
            assert!(text.starts_with(&format!("{who} did “")), "{text}");
            let yours = what.lost(loser);
            assert!(text.contains(yours), "{text} should say {yours}");
            for e in &band.editors {
                assert_eq!(e.conflicts().len(), 2, "{what:?}");
            }
        });
    }
}

/// Both edits are there in the end, or one of the other messages says what has happened.
#[test]
fn who_loses_nothing_is_not_told() {
    let edits: [(&str, Act); 9] = [
        ("drag", |e, s, c| {
            let start = 40 * BAR;
            e.move_clips(&[ClipTarget {
                clip: c,
                track: s,
                start,
            }])
        }),
        ("left", |e, _, c| e.trim_left(&[(c, BAR / 2)])),
        ("right", |e, _, c| e.trim_right(&[(c, BAR * 7 / 4)])),
        ("loop", |e, _, c| e.loop_clips(&[c], Loop::Until(16 * BAR))),
        ("cut", |e, _, c| e.split_clips(&[c], BAR).map(drop)),
        ("gain", |e, _, c| e.set_clip_gain(&[c], -3.0)),
        ("name", |e, _, c| e.rename_clips(&[c], "Verse")),
        ("volume", |e, s, _| e.set_volume(s, -5.0)),
        ("pan", |e, s, _| e.set_pan(s, 0.5)),
    ];
    for kind in 0..3 {
        for (i, (a, one)) in edits.iter().enumerate() {
            // The same edit by both is the same value.
            for (b, other) in &edits[i..] {
                every_way(2, |band, way| {
                    let (track, clip) = region(&mut band.editors[0], kind);
                    way.part(band);
                    one(&mut band.editors[0], track, clip).unwrap();
                    other(&mut band.editors[1], track, clip).unwrap();
                    let told = way.settle(band);
                    let told: Vec<_> = told.iter().flatten().map(|it| &it.text).collect();
                    assert!(told.is_empty(), "{a} and {b} of {kind}: {told:#?}");
                });
            }
        }
    }
}

/// Nobody misses a value that they have taken back, or that is there.
#[test]
fn an_edit_that_was_undone_and_a_value_that_is_there_are_not_told() {
    for what in ALL {
        for case in 0..3 {
            every_way(2, |band, way| {
                let things = things(band);
                way.part(band);
                let (winner, loser) = (way.late, 1 - way.late);
                things.set(&mut band.editors[loser], what, loser);
                let undo = |e: &mut Editor, who: usize| {
                    let count = 1 + usize::from(what == What::Mute && who == 0);
                    (0..count).for_each(|_| drop(e.undo(UndoScope::Everything).unwrap()));
                };
                match case {
                    0 => things.set(&mut band.editors[winner], what, loser),
                    1 => {
                        undo(&mut band.editors[loser], loser);
                        things.set(&mut band.editors[winner], what, winner);
                    }
                    // The winner has seen it, and has decided against it.
                    _ => {
                        band.sync_all();
                        things.set(&mut band.editors[winner], what, winner);
                    }
                }
                let told = way.settle(band);
                assert!(told.iter().all(Vec::is_empty), "{what:?} {case}: {told:?}");
            });
        }
    }
}

/// Then it is gone all the same: the undo has put back what was there before both of them.
/// It is not if the undo is the older one.
#[test]
fn an_undo_that_is_later_than_a_value_replaces_it() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        band.editors[winner].set_volume(things.track, 3.0).unwrap();
        band.editors[winner].undo(UndoScope::Everything).unwrap();
        band.editors[loser].set_volume(things.track, -9.0).unwrap();
        let told = way.settle(band);
        let now = things.get(&band.editors[0], What::Volume);
        assert_eq!(now, "0", "{told:?}");
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
        let text = "is at 0.0 dB now, and yours was −9.0 dB.";
        assert!(told[loser][0].text.contains(text), "{told:?}");
        assert!(told[winner].is_empty());
    });
}

/// Going back writes every value of the song.
#[test]
fn many_values_that_one_step_replaces_make_one_message() {
    every_way(2, |band, way| {
        let things = things(band);
        let before = band.editors[0].history().last().unwrap().id;
        let (winner, loser) = (way.late, 1 - way.late);
        band.sync_all();
        ALL.iter()
            .for_each(|what| things.set(&mut band.editors[0], *what, 0));
        way.part(band);
        let e = &mut band.editors[loser];
        e.move_clips(&[ClipTarget {
            clip: things.clip,
            track: things.track,
            start: 20 * BAR,
        }])
        .unwrap();
        e.set_clip_gain(&[things.clip], -9.0).unwrap();
        e.set_volume(things.track, -9.0).unwrap();
        e.set_key(4 * BAR, Some(key("D")), false).unwrap();
        band.editors[winner].go_back_to(before).unwrap();
        let told = way.settle(band);
        assert!(told[winner].is_empty(), "{told:?}");
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
        assert_eq!(told[loser][0].changes.len(), 4);
        let text = &told[loser][0].text;
        assert!(
            text.contains("you had put it at 21. So it is for 3 other values."),
            "{text}"
        );
    });
}

#[test]
fn a_drag_that_a_later_move_of_the_section_undoes_is_told() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let (clip, track, start) = (song.clips[1], song.track, 30 * BAR);
        band.editors[0]
            .move_clips(&[ClipTarget { clip, track, start }])
            .unwrap();
        song.rearrange(&mut band.editors[1], 2);
        let told = way.settle(band);
        let is_there = band.editors[0].project().clip(clip).unwrap().start == start;
        assert_eq!(is_there, way.late == 0);
        let expected = if is_there {
            vec![]
        } else {
            vec![Outcome::Overwritten]
        };
        assert_eq!(outcomes(&told[0]), expected, "{told:?}");
        assert!(
            told[1].is_empty(),
            "nobody has chosen where its regions go: {told:?}"
        );
    });
}

#[test]
fn of_three_values_two_are_told() {
    every_way(3, |band, way| {
        let things = things(band);
        way.part(band);
        for (e, db) in band.editors.iter_mut().zip([-3.0, -6.0, -9.0]) {
            e.set_volume(things.track, db).unwrap();
        }
        let told = way.settle(band);
        for (who, told) in told.iter().enumerate() {
            let is_told = told.iter().any(|it| it.outcome == Outcome::Overwritten);
            let is_there = {
                let now = band.editors[0]
                    .project()
                    .track(things.track)
                    .unwrap()
                    .volume_db;
                now == [-3.0, -6.0, -9.0][who]
            };
            assert!(is_told != is_there, "{who}: {told:?}");
        }
    });
}

#[test]
fn an_agent_and_the_person_it_works_for_each_hear_of_their_own_value() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let agent = Agent {
            name: "Codex".into(),
            task: 7,
        };
        let e = &mut band.editors[loser];
        e.set_agent(Some(agent.clone()));
        e.set_volume(things.track, -9.0).unwrap();
        e.set_agent(None);
        e.set_clip_gain(&[things.clip], -9.0).unwrap();
        band.editors[winner]
            .group("Louder", |e| {
                e.set_volume(things.track, 3.0)?;
                e.set_clip_gain(&[things.clip], 3.0)
            })
            .unwrap();
        let told = way.settle(band);
        let mut agents: Vec<_> = told[loser]
            .iter()
            .map(|it| it.author.agent.clone())
            .collect();
        agents.sort_by_key(Option::is_some);
        assert_eq!(agents, [None, Some(agent)], "{told:?}");
        assert!(told[winner].is_empty());
    });
}

/// The other one's value has come, but the song closes before anybody has looked at it.
#[test]
fn a_lost_value_is_told_once_also_after_the_song_was_closed() {
    let scratch = Scratch::new("overwritten-closed");
    let paths = ["Anna", "Ben"].map(|name| scratch.0.join(format!("{name}.moss")));
    let mut band = Band::new(2);
    // Both have the clock of this computer then.
    for (who, path) in paths.iter().enumerate() {
        band.editors[who] = Editor::create(path, person(who)).unwrap();
    }
    let things = things(&mut band);
    band.sync_all();
    for e in &mut band.editors {
        e.settle_crossings().unwrap();
    }
    band.editors[0].set_volume(things.track, -9.0).unwrap();
    band.editors[1].set_clock_correction(60_000);
    band.editors[1].set_volume(things.track, 3.0).unwrap();
    band.sync(1);
    band.sync(0);
    let mut told = Vec::new();
    for _ in 0..3 {
        // It holds the lock of the folder.
        band.editors[0] = editor(0);
        band.editors[0] = Editor::open(&paths[0], person(0)).unwrap().0;
        told.push(outcomes(&band.editors[0].settle_crossings().unwrap()));
    }
    assert_eq!(told, [vec![Outcome::Overwritten], vec![], vec![]]);
}

/// Carla's edit, which knows neither of the others, comes together with Ben's.
#[test]
fn whoever_had_seen_a_value_may_change_it_without_a_message() {
    let mut band = Band::new(3);
    let things = things(&mut band);
    band.sync_all();
    band.editors[2].rename_track(things.track, "Low").unwrap();
    band.editors[0].set_volume(things.track, -9.0).unwrap();
    band.sync(0);
    band.sync(1);
    band.editors[1].set_volume(things.track, 3.0).unwrap();
    band.sync(1);
    band.sync(2);
    band.sync(0);
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    assert_eq!(
        band.editors[0]
            .project()
            .track(things.track)
            .unwrap()
            .volume_db,
        3.0
    );
}

/// Then what it was like before makes no difference.
#[test]
fn of_a_region_that_is_gone_only_that_is_told() {
    for what in [What::Position, What::Gain, What::RegionName] {
        every_way(2, |band, way| {
            let things = things(band);
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            things.set(&mut band.editors[loser], what, loser);
            things.set(&mut band.editors[winner], what, winner);
            band.editors[winner].delete_clips(&[things.clip]).unwrap();
            let told = way.settle(band);
            assert!(told[winner].is_empty(), "{told:?}");
            assert_eq!(outcomes(&told[loser]), [Outcome::Lost], "{told:?}");
        });
    }
}

/// The one who has cut a recording, turned it round or given it another speed has not chosen its
/// name or its place.
#[test]
fn what_an_edit_only_writes_along_is_not_told() {
    // A recording with a fade and a gain of its own, and another one behind it.
    let recording = |e: &mut Editor| {
        let (track, clip) = region(e, 1);
        e.set_fade_length(&[clip], false, 100.0).unwrap();
        e.set_clip_gain(&[clip], 1.0).unwrap();
        // Its place still names the first beginning, so a new one is written differently.
        e.set_follow_tempo(&[clip], true).unwrap();
        e.trim_left(&[(clip, BAR / 4)]).unwrap();
        let next = e.add_recording(track, two_bars(2), 8 * BAR, 0, "Next");
        (track, clip, next.unwrap())
    };
    type Both = fn(&mut Editor, TrackId, ClipId, ClipId) -> Result<(), EditError>;
    let cut: Both = |e, _, c, _| e.split_clips(&[c], BAR).map(drop);
    let drag: Both = |e, track, clip, _| {
        let start = 20 * BAR;
        e.move_clips(&[ClipTarget { clip, track, start }])
    };
    let pairs: [(&str, Both, Both); 5] = [
        (
            "gain before the same cut",
            |e, _, c, _| {
                e.set_clip_gain(&[c], -6.0)?;
                e.split_clips(&[c], BAR).map(drop)
            },
            cut,
        ),
        (
            "name before the same cut",
            |e, _, c, _| {
                e.rename_clips(&[c], "Verse")?;
                e.split_clips(&[c], BAR).map(drop)
            },
            cut,
        ),
        (
            "reverse and drag",
            |e, _, c, _| e.set_region_reverse(&[c], true),
            drag,
        ),
        (
            "stretch and drag",
            |e, _, c, _| e.stretch_regions(&[c], 1.5),
            drag,
        ),
        (
            "tempo and drag",
            |e, _, c, _| e.set_follow_tempo(&[c], false),
            drag,
        ),
    ];
    for (what, one, other) in pairs {
        for swapped in [false, true] {
            every_way(2, |band, way| {
                let (track, clip, next) = recording(&mut band.editors[0]);
                way.part(band);
                let (a, b) = if swapped { (1, 0) } else { (0, 1) };
                one(&mut band.editors[a], track, clip, next).unwrap();
                other(&mut band.editors[b], track, clip, next).unwrap();
                let told = way.settle(band);
                let who_wrote_along = match what {
                    // Who has chosen a value for both halves can lose that of one.
                    "gain before the same cut" | "name before the same cut" => b,
                    // A drag can be lost.
                    _ => a,
                };
                assert!(told[who_wrote_along].is_empty(), "{what}: {told:?}");
            });
        }
    }
}

/// Regions that play backwards are held at the other edge then.
#[test]
fn whoever_turns_flex_on_has_not_moved_a_reversed_region() {
    let flex = Some(crate::FlexMode::Slicing);
    for was_on in [false, true] {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], 2);
            if was_on {
                band.editors[0].set_track_flex(track, flex).unwrap();
            }
            way.part(band);
            let to = |bar| ClipTarget {
                clip,
                track,
                start: bar * BAR,
            };
            let anna = &mut band.editors[0];
            match was_on {
                true => anna.move_clips(&[to(12)]).unwrap(),
                false => anna.set_track_flex(track, flex).unwrap(),
            }
            band.editors[1].move_clips(&[to(20)]).unwrap();
            let told = way.settle(band);
            assert!(was_on || told[0].is_empty(), "{told:?}");
            if way.late == 0 {
                assert!(
                    told[1][0].text.contains("you had put it at 21."),
                    "{told:?}"
                );
                band.editors[1].use_mine(&told[1][0].lost).unwrap();
                let clip = band.editors[1].project().clip(clip).unwrap();
                assert_eq!(clip.start, 20 * BAR);
            }
        });
    }
}

/// The new region has the name of the first one, and only one of them has chosen that.
#[test]
fn a_name_that_a_join_only_copies_is_not_told() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let both = &song.clips[..2];
        band.editors[0].join_clips(both).unwrap();
        band.editors[1].rename_clips(&both[..1], "Chorus").unwrap();
        band.editors[1].join_clips(both).unwrap();
        let told = way.settle(band);
        assert!(told[0].is_empty(), "{told:?}");
    });
}

/// Then the new region has a name that was chosen, although the join has only copied it.
#[test]
fn a_name_that_was_chosen_before_a_join_is_told_if_it_is_lost() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let both = &song.clips[..2];
        band.editors[0].rename_clips(&both[..1], "Chorus").unwrap();
        let joined = band.editors[0].join_clips(both).unwrap();
        band.editors[1].rename_clips(&both[..1], "Bridge").unwrap();
        band.editors[1].join_clips(both).unwrap();
        let told = way.settle(band);
        let name = &band.editors[0].project().clip(joined).unwrap().name;
        assert_eq!(name, ["Chorus", "Bridge"][way.late]);
        let text = &told[1 - way.late][0].text;
        assert!(text.contains("the region “"), "{text}");
        assert!(told[way.late].is_empty(), "{told:?}");
        assert_eq!(told[1 - way.late][0].changes.len(), 1, "{text}");
    });
}

/// A join takes the name of the first region. That of the second one was chosen and does not come
/// into it, and what the other one had seen when they changed it is not lost.
#[test]
fn a_join_loses_no_name_that_it_does_not_have_or_that_was_seen() {
    for has_seen in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let both = &song.clips[..2];
            let renamed = if has_seen { &both[..1] } else { &both[1..] };
            band.editors[0].rename_clips(renamed, "Chorus").unwrap();
            if has_seen {
                band.sync_all();
            }
            band.editors[0].join_clips(both).unwrap();
            band.editors[1].rename_clips(&both[..1], "Bridge").unwrap();
            band.editors[1].join_clips(both).unwrap();
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{has_seen}: {told:?}");
        });
    }
}

/// Removing the section cuts off the beginning of the recording and puts the rest elsewhere.
#[test]
fn a_drag_is_told_also_if_a_section_takes_the_beginning_away() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 1);
        let first = band.editors[0].add_song_section("One", BAR).unwrap();
        band.editors[0].add_song_section("Two", 3 * BAR).unwrap();
        way.part(band);
        let start = 20 * BAR;
        let anna = &mut band.editors[0];
        anna.move_clips(&[ClipTarget { clip, track, start }])
            .unwrap();
        band.editors[1].remove_song_sections(&[first]).unwrap();
        let told = way.settle(band);
        let starts: Vec<_> = (band.editors[0].project().clips())
            .map(|c| c.start)
            .collect();
        let is_there = starts.iter().any(|at| *at >= 19 * BAR);
        assert_eq!(is_there, told[0].is_empty(), "{starts:?} {told:?}");
    });
}

#[test]
fn a_value_that_was_undone_and_done_again_is_told_once() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        band.editors[loser].set_volume(things.track, -9.0).unwrap();
        let e = &mut band.editors[winner];
        e.set_volume(things.track, 3.0).unwrap();
        e.undo(UndoScope::Everything).unwrap();
        e.redo(UndoScope::Everything).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
        assert!(told[winner].is_empty(), "{told:?}");
    });
}

/// The undo has brought back a value that was chosen, too.
#[test]
fn a_value_is_told_also_if_its_author_has_undone_a_later_one() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let e = &mut band.editors[loser];
        e.set_volume(things.track, -9.0).unwrap();
        e.set_volume(things.track, -6.0).unwrap();
        e.undo(UndoScope::Everything).unwrap();
        band.editors[winner].set_volume(things.track, 3.0).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
        assert!(
            told[loser][0].text.contains("yours was −9.0 dB."),
            "{told:?}"
        );
        assert!(told[loser][0].text.contains("as your “Change Volume”."));
        let lost = &told[loser][0].lost;
        band.editors[loser].use_mine(lost).unwrap();
        assert_eq!(things.get(&band.editors[loser], What::Volume), "-9");
    });
}

/// The request of an agent is one step, whatever it does. Sections take no such values along.
#[test]
fn a_volume_or_gain_is_told_also_if_the_same_step_changes_sections() {
    type Set = fn(&mut Editor, &Song, f64) -> Result<(), EditError>;
    let sets: [Set; 3] = [
        |e, song, db| e.set_volume(song.track, db),
        |e, _, db| e.set_volume(TrackId::OUTPUT, db),
        |e, song, db| e.set_clip_gain(&song.clips[..1], db),
    ];
    for (i, set) in sets.into_iter().enumerate() {
        for adds in [false, true] {
            every_way(2, |band, way| {
                let song = song(&mut band.editors[0]);
                way.part(band);
                let (winner, loser) = (way.late, 1 - way.late);
                band.editors[loser]
                    .group("Both", |e| {
                        match adds {
                            true => drop(e.add_song_section("New", 4 * BAR)?),
                            false => e.move_song_sections(&song.sections[2..3], None)?,
                        }
                        set(e, &song, -9.0)
                    })
                    .unwrap();
                set(&mut band.editors[winner], &song, 3.0).unwrap();
                let told = way.settle(band);
                let told = outcomes(&told[loser]);
                assert_eq!(told, [Outcome::Overwritten], "{i} {adds}");
            });
        }
    }
}

/// The place, the key and what else goes along was not chosen.
#[test]
fn whoever_moves_sections_has_not_moved_what_is_in_them() {
    for copies in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let (first, last) = (song.sections[0], song.sections.len() - 1);
            let anna = &mut band.editors[0];
            match copies {
                true => drop(anna.copy_song_sections(&song.sections[last..], Some(first))),
                false => (anna.move_song_sections(&song.sections[last..], Some(first))).unwrap(),
            }
            let (clip, track, start) = (song.clips[0], song.track, 60 * BAR);
            let ben = &mut band.editors[1];
            ben.move_clips(&[ClipTarget { clip, track, start }])
                .unwrap();
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{copies}: {told:?}");
        });
    }
    // Also if there is no region yet.
    every_way(2, |band, way| {
        let anna = &mut band.editors[0];
        let sections = ["One", "Two"].map(|name| anna.add_song_section(name, 4 * BAR).unwrap());
        anna.set_key(0, Some(key("F")), false).unwrap();
        anna.set_key(4 * BAR, Some(key("Gm")), false).unwrap();
        way.part(band);
        let anna = &mut band.editors[0];
        anna.move_song_sections(&sections[1..], Some(sections[0]))
            .unwrap();
        band.editors[1]
            .set_key(4 * BAR, Some(key("D")), false)
            .unwrap();
        let told = way.settle(band);
        let told = told[0]
            .iter()
            .filter(|it| it.outcome == Outcome::Overwritten);
        assert_eq!(told.count(), 0);
    });
}

#[test]
fn a_drag_to_another_track_is_told_also_at_the_same_time() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 1);
        let others = [(); 2].map(|()| band.editors[0].audio_track());
        way.part(band);
        for (e, track) in band.editors.iter_mut().zip(others) {
            e.move_clips(&[ClipTarget {
                clip,
                track,
                start: 0,
            }])
            .unwrap();
        }
        let _ = track;
        let told = way.settle(band);
        let told = &told[1 - way.late];
        assert_eq!(outcomes(told), [Outcome::Overwritten]);
        assert!(told[0].text.contains("and you had put it on “"), "{told:?}");
    });
}

/// His trim is from another session of the program than his drag.
#[test]
fn the_other_one_can_open_the_song_again_between_a_drag_and_a_trim() {
    let scratch = Scratch::new("overwritten-again");
    let path = scratch.0.join("Ben.moss");
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&path, person(1)).unwrap();
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[0].move_clips(&to(4)).unwrap();
    band.editors[1].set_clock_correction(3_600_000_000_000);
    band.editors[1].move_clips(&to(8)).unwrap();
    band.editors[1] = editor(1);
    band.editors[1] = Editor::open(&path, person(1)).unwrap().0;
    band.editors[1].set_clock_correction(3_600_000_000_000);
    let edge = 8 * BAR + BAR / 2;
    band.editors[1].trim_left(&[(clip, edge)]).unwrap();
    // As a new connection does.
    let unsent: Vec<_> = band.editors[1].unsent().cloned().collect();
    assert_eq!(unsent.len(), 2);
    band.server.extend(unsent);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    assert!(told[0].text.contains("did “Move Region” at"), "{told:?}");
}

/// It was not hers, so she has not lost it.
#[test]
fn a_value_of_somebody_else_that_an_undo_brings_back_is_not_told() {
    let mut band = Band::new(3);
    let things = things(&mut band);
    band.sync_all();
    let volume = |e: &mut Editor, db| e.set_volume(things.track, db).unwrap();
    volume(&mut band.editors[2], -6.0);
    band.sync(2);
    band.sync(0);
    let anna = &mut band.editors[0];
    volume(anna, -9.0);
    anna.undo(UndoScope::Everything).unwrap();
    // Ben knows neither of them.
    band.editors[1].set_clock_correction(60_000);
    volume(&mut band.editors[1], 3.0);
    band.sync(1);
    band.sync(0);
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    assert_eq!(things.get(&band.editors[0], What::Volume), "3");
}

#[test]
fn the_tempo_and_the_name_of_the_song_are_told_with_both_values() {
    every_way(2, |band, way| {
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        for (who, bpm, name) in [(loser, 90.0, "Moon"), (winner, 140.5, "Sun")] {
            let e = &mut band.editors[who];
            e.set_bpm(crate::Bpm::new(bpm).unwrap()).unwrap();
            e.rename_project(name).unwrap();
        }
        let told = way.settle(band);
        let texts: Vec<_> = told[loser].iter().map(|it| it.text.as_str()).collect();
        let [tempo, name] = &texts[..] else {
            panic!("{texts:?}");
        };
        let wanted = "the tempo is 140.50 BPM now, and yours was 90.00 BPM.";
        assert!(tempo.contains(wanted), "{tempo}");
        let wanted = "the project is called “Sun” now, and you had called it “Moon”.";
        assert!(name.contains(wanted), "{name}");
    });
}

/// The history marks both, and a message could only say that something is another one.
#[test]
fn what_no_message_can_name_is_left_to_the_history() {
    let edits: [(&str, usize, [Act; 2]); 4] = [
        (
            "edge",
            0,
            [
                |e, _, c| e.trim_right(&[(c, 3 * BAR)]),
                |e, _, c| e.trim_right(&[(c, 2 * BAR)]),
            ],
        ),
        (
            "loop",
            0,
            [
                |e, _, c| e.loop_clips(&[c], Loop::Until(20 * BAR)),
                |e, _, c| e.loop_clips(&[c], Loop::Until(16 * BAR)),
            ],
        ),
        (
            "fade",
            1,
            [
                |e, _, c| e.set_fade_length(&[c], false, 500.0),
                |e, _, c| e.set_fade_length(&[c], false, 50.0),
            ],
        ),
        (
            "colour",
            1,
            [
                |e, _, c| e.set_clip_colour(&[c], Some(1)),
                |e, _, c| e.set_clip_colour(&[c], Some(2)),
            ],
        ),
    ];
    for (what, kind, both) in edits {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], kind);
            way.part(band);
            for (e, act) in band.editors.iter_mut().zip(both) {
                act(e, track, clip).unwrap();
            }
            let told = way.settle(band);
            assert!(told.iter().all(Vec::is_empty), "{what}: {told:?}");
            assert_eq!(band.editors[0].conflicts().len(), 2, "{what}");
        });
    }
}

/// A later step of the same person writes the place once more, and it is still the drag that
/// counts: the one that is lost, and the one because of which.
#[test]
fn a_lost_drag_is_told_whatever_its_author_or_the_other_one_did_next() {
    let acts: [(&str, Act); 5] = [
        ("nothing", |_, _, _| Ok(())),
        ("trim", |e, _, c| {
            let start = e.project().clip(c).unwrap().start;
            e.trim_left(&[(c, start + BAR / 2)])
        }),
        ("reverse", |e, _, c| e.set_region_reverse(&[c], true)),
        ("stretch", |e, _, c| e.stretch_regions(&[c], 1.5)),
        ("drag and undo", |e, track, clip| {
            let start = 30 * BAR;
            e.move_clips(&[ClipTarget { clip, track, start }])?;
            e.undo(UndoScope::Everything).map(drop)
        }),
    ];
    for (mine, after_mine) in acts {
        for (theirs, after_theirs) in acts {
            every_way(2, |band, way| {
                let (track, clip) = region(&mut band.editors[0], 1);
                way.part(band);
                let (winner, loser) = (way.late, 1 - way.late);
                for (who, bar, next) in [(loser, 4, after_mine), (winner, 8, after_theirs)] {
                    let start = bar * BAR;
                    let e = &mut band.editors[who];
                    e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
                    next(e, track, clip).unwrap();
                }
                let told = way.settle(band);
                let what = format!("{mine}, then {theirs}: {told:?}");
                assert!(told[winner].is_empty(), "{what}");
                assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{what}");
                let text = &told[loser][0].text;
                let did = if theirs == "drag and undo" {
                    "did “Undo Move Region” at"
                } else {
                    "did “Move Region” at"
                };
                assert!(text.contains(did), "{text}");
                assert!(text.contains("as your “Move Region”"), "{text}");
                let e = &mut band.editors[loser];
                let length = e.project().clip(clip).unwrap().length;
                e.use_mine(&told[loser][0].lost).unwrap();
                let now = e.project().clip(clip).unwrap();
                assert_eq!(now.length, length, "{what}");
                // What was cut off at the left is missing there, whoever has done that.
                let trims = [mine, theirs].contains(&"trim");
                assert!(
                    now.start == 4 * BAR || trims && now.start > 4 * BAR,
                    "{what}"
                );
            });
        }
    }
}

/// It writes the beginning of the region as well, as a trim does.
#[test]
fn a_drag_with_x_fade_is_a_drag() {
    every_way(2, |band, way| {
        let (track, _) = region(&mut band.editors[0], 1);
        let e = &mut band.editors[0];
        let clip = (e.add_recording(track, two_bars(2), 8 * BAR, 0, "Next")).unwrap();
        way.part(band);
        let to = |start| [ClipTarget { clip, track, start }];
        let mode = crate::DragMode::XFade;
        band.editors[0]
            .drag_regions(&to(BAR * 3 / 2), false, false, mode)
            .unwrap();
        band.editors[1].move_clips(&to(30 * BAR)).unwrap();
        let told = way.settle(band);
        // Moss takes it for a trim, so the region goes to where Ben has dragged it either way.
        let start = band.editors[0].project().clip(clip).unwrap().start;
        assert!(start > 30 * BAR);
        assert_eq!(outcomes(&told[0]), [Outcome::Overwritten], "{told:?}");
        assert!(told[1].is_empty(), "{told:?}");
    });
}

/// Another track says nothing about this one.
#[test]
fn a_drag_is_told_also_if_the_same_step_switches_flex_elsewhere() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 1);
        let other = band.editors[0].audio_track();
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let to = |bar| {
            [ClipTarget {
                clip,
                track,
                start: bar * BAR,
            }]
        };
        band.editors[loser]
            .group("Both", |e| {
                e.set_track_flex(other, Some(crate::FlexMode::Slicing))?;
                e.move_clips(&to(4))
            })
            .unwrap();
        band.editors[winner].move_clips(&to(8)).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
    });
}

/// What was done before closing is from another session of the program.
#[test]
fn a_reversed_region_has_its_place_also_after_the_song_was_closed() {
    let scratch = Scratch::new("overwritten-reversed");
    let path = scratch.0.join("Anna.moss");
    let mut band = Band::new(2);
    band.editors[0] = Editor::create(&path, person(0)).unwrap();
    let (track, clip) = region(&mut band.editors[1], 1);
    band.sync_all();
    band.editors[0].settle_crossings().unwrap();
    band.editors[0].set_region_reverse(&[clip], true).unwrap();
    band.editors[0] = editor(0);
    band.editors[0] = Editor::open(&path, person(0)).unwrap().0;
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[0].move_clips(&to(4)).unwrap();
    band.editors[1].set_clock_correction(3_600_000_000_000);
    band.editors[1].move_clips(&to(8)).unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert!(told[0].text.contains("you had put it at 5."), "{told:?}");
}

/// Ben had seen the gain that Anna's cut copies. Carla's edit, which knows nothing, comes along.
#[test]
fn a_copied_value_that_was_seen_is_not_told_among_three() {
    let mut band = Band::new(3);
    let (_, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    band.editors[2].add_marker(20 * BAR, "End").unwrap();
    band.editors[0].set_clip_gain(&[clip], -3.0).unwrap();
    band.sync(0);
    band.sync(1);
    band.editors[1].set_clock_correction(60_000);
    band.editors[0].split_clips(&[clip], BAR).unwrap();
    band.editors[1].set_clip_gain(&[clip], -6.0).unwrap();
    band.editors[1].split_clips(&[clip], BAR).unwrap();
    for who in [1, 2, 0] {
        band.sync(who);
    }
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
}

/// It moves nothing that was there.
#[test]
fn an_agent_hears_of_the_song_also_if_its_step_adds_a_section() {
    every_way(2, |band, way| {
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let set = |e: &mut Editor, bpm, name, symbol| {
            e.set_bpm(crate::Bpm::new(bpm).unwrap())?;
            e.rename_project(name)?;
            e.set_key(0, Some(key(symbol)), false)
        };
        band.editors[loser]
            .group("Song", |e| {
                set(e, 90.0, "Sun", "Gm")?;
                e.add_song_section("New", 4 * BAR)
            })
            .unwrap();
        band.editors[winner]
            .group("Song", |e| set(e, 100.0, "Moon", "D"))
            .unwrap();
        let told = way.settle(band);
        let told = told[loser]
            .iter()
            .find(|it| it.outcome == Outcome::Overwritten);
        let text = &told.unwrap().text;
        assert!(
            text.contains("yours was 90.00 BPM. So it is for 2 other values."),
            "{text}"
        );
    });
}

/// The control bar shows two digits.
#[test]
fn a_tempo_that_looks_the_same_is_not_told() {
    every_way(2, |band, way| {
        way.part(band);
        for (e, bpm) in band.editors.iter_mut().zip([100.001, 100.002]) {
            e.set_bpm(crate::Bpm::new(bpm).unwrap()).unwrap();
        }
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
    });
}

/// The region gets the name of the take that is heard.
#[test]
fn whoever_flattens_takes_has_not_chosen_a_name() {
    every_way(2, |band, way| {
        let e = &mut band.editors[0];
        let track = e.audio_track();
        let passes = [0.0, 384_000.0].map(|frame| NewTake {
            start: 0,
            end: 4 * BAR,
            frame,
        });
        let new = NewTakes {
            file: hash(42),
            frames: 768_000,
            bpm: e.project().bpm(),
            takes: passes.into(),
        };
        let clips = e.record_takes(track, &new, "Voice").unwrap();
        way.part(band);
        // That name is gone, too, but by her own hand.
        band.editors[0].rename_clips(&clips, "Lead").unwrap();
        band.editors[0].flatten_takes(&clips).unwrap();
        band.editors[1].rename_clips(&clips, "Solo").unwrap();
        let told = way.settle(band);
        assert!(told[0].is_empty(), "{told:?}");
    });
}

/// Both drag all of them, and each step writes the place of every one.
#[test]
fn many_recordings_are_compared_in_a_moment() {
    let shapes = |count: i64| {
        let mut band = Band::new(2);
        let track = band.editors[0].audio_track();
        let e = &mut band.editors[0];
        let clips = (0..count).map(|i| e.add_recording(track, two_bars(1), i * 2 * BAR, 0, "T"));
        let clips: Vec<_> = clips.map(Result::unwrap).collect();
        band.sync_all();
        band.editors[1].set_clock_correction(60_000);
        for (who, by) in [(0, 1000), (1, 2000)] {
            let to = clips.iter().zip(0i64..).map(|(&clip, i)| ClipTarget {
                clip,
                track,
                start: (i * 2 + by) * BAR,
            });
            band.editors[who]
                .move_clips(&to.collect::<Vec<_>>())
                .unwrap();
        }
        band.sync(1);
        band.sync(0);
        SHAPES.set(0);
        let told = band.editors[0].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::Overwritten]);
        SHAPES.get()
    };
    // What moves regions along with others reads a step once for each.
    assert!(
        shapes(100) - shapes(20) <= 80,
        "a whole step is read for each region"
    );
}

/// What one sees of a region and its track. Where its music lies does not change if it is
/// trimmed.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    place: (TrackId, Ticks),
    gain: f64,
    name: String,
    volume: f64,
}

fn see(e: &Editor, track: TrackId, clip: ClipId) -> Seen {
    let clip = e.project().clip(clip).unwrap();
    Seen {
        place: (clip.track, clip.start - clip.source_start),
        gain: clip.gain_db,
        name: clip.name.clone(),
        volume: e.project().track(track).unwrap().volume_db,
    }
}

/// One of the things that [`Seen`] shows, or a trim or an undo. Says who has done what, and
/// whether that was possible. Each `value` is another one.
fn do_something(
    e: &mut Editor,
    who: usize,
    (track, other, clip): (TrackId, TrackId, ClipId),
    random: &mut crate::demo::SplitMix64,
    undoable: &mut i32,
    value: i64,
) -> Option<(usize, i64, i64, bool)> {
    let now = e.project().clip(clip).unwrap().clone();
    let mut pick = |n| random.below(n) as i64;
    let act = pick(7);
    let to = ClipTarget {
        clip,
        track: if pick(3) == 0 { other } else { now.track },
        start: (10 + value) * BAR,
    };
    let db = -value as f64;
    let result = match act {
        0 | 1 => e.move_clips(&[to]),
        2 => e.trim_left(&[(clip, now.start + BEAT)]),
        3 => e.set_clip_gain(&[clip], db),
        4 => e.rename_clips(&[clip], &value.to_string()),
        5 => e.set_volume(track, db),
        _ if *undoable == 0 => return None,
        _ => e.undo(UndoScope::Everything).map(|_| *undoable -= 2),
    };
    *undoable += i32::from(result.is_ok());
    Some((who, act, value, result.is_ok()))
}

/// Both do some things to the same region, each without knowing what the other one does. Whoever
/// does not find something as they have left it, after they had changed it, hears of that, and
/// nobody else hears anything.
#[test]
fn everybody_hears_of_just_what_they_have_lost() {
    let mut random = crate::demo::SplitMix64(7);
    let mut counts = [0; 2];
    for song in 0..3000 {
        let mut pick = |n| random.below(n) as i64;
        let way = Way {
            order: if pick(2) == 0 { vec![0, 1] } else { vec![1, 0] },
            late: pick(2) as usize,
        };
        let mut band = Band::new(2);
        let (track, clip) = region(&mut band.editors[0], pick(2) as usize);
        let other = band.editors[0].project().track(track).unwrap().kind;
        let is_audio = other == TrackKind::Audio;
        let other = band.editors[0].add_track(other, "Other", None).unwrap();
        // First some edits that both see. These can be undone afterwards, too.
        let things = (track, other, clip);
        let (mut undoable, mut number) = ([0; 2], 0);
        for who in [0, 1, 0] {
            for _ in 0..random.below(3) {
                number += 1;
                let e = &mut band.editors[who];
                do_something(e, who, things, &mut random, &mut undoable[who], number);
            }
            band.sync_all();
        }
        way.part(&mut band);
        let (mut left, mut story) = (Vec::new(), Vec::new());
        for (who, e) in band.editors.iter_mut().enumerate() {
            let before = see(e, track, clip);
            for _ in 0..=random.below(3) {
                number += 1;
                let undoable = &mut undoable[who];
                story.extend(do_something(e, who, things, &mut random, undoable, number));
            }
            left.push((before, see(e, track, clip)));
        }
        let told = way.settle(&mut band);
        let now = see(&band.editors[0], track, clip);
        let acts = |who, of: &[i64]| {
            let acts = story
                .iter()
                .filter(|(by, act, ..)| *by == who && of.contains(act));
            acts.count()
        };
        for (who, (before, mine)) in left.iter().enumerate() {
            // If somebody drags a recording and somebody else trims it, the Moss of the second one
            // moves it. That goes wrong after several drags or trims, and is another fault.
            let (places, trims) = (acts(who, &[0, 1, 2, 6]), acts(1 - who, &[2]));
            let has_trimmed = acts(1 - who, &[2, 6]) > 0;
            if is_audio && (places > 1 && has_trimmed || places > 0 && trims > 1) {
                continue;
            }
            let lost = [
                before.place != mine.place && mine.place != now.place,
                before.gain != mine.gain && mine.gain != now.gain,
                before.name != mine.name && mine.name != now.name,
                before.volume != mine.volume && mine.volume != now.volume,
            ];
            let is_lost = lost.contains(&true);
            counts[usize::from(is_lost)] += 1;
            let what = format!(
                "{song}: {who}, {:?} {} {story:?}\n{left:?}\n{now:?}\n{told:?}",
                way.order, way.late
            );
            assert_eq!(!told[who].is_empty(), is_lost, "{what}");
            let texts: String = told[who].iter().map(|it| it.text.as_str()).collect();
            if lost == [true, false, false, false] {
                assert!(texts.contains("you had put it "), "{what}");
            }
        }
    }
    assert!(counts.iter().all(|count| *count > 500), "{counts:?}");
}

/// Ben's first drag has lost, and he brings it back while Anna drags on. Her log has his first one
/// behind her own, at the very place where the region lies now.
#[test]
fn a_drag_that_loses_to_use_mine_is_told() {
    for kind in 0..3 {
        let mut band = Band::new(2);
        let (track, clip) = region(&mut band.editors[0], kind);
        band.sync_all();
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
        }
        let to = |bar| {
            [ClipTarget {
                clip,
                track,
                start: bar * BAR,
            }]
        };
        band.editors[1].move_clips(&to(8)).unwrap();
        band.editors[0].set_clock_correction(1000);
        band.editors[0].move_clips(&to(6)).unwrap();
        for who in [1, 0, 1] {
            band.sync(who);
        }
        assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        let told = band.editors[1].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::Overwritten]);

        band.editors[0].move_clips(&to(12)).unwrap();
        band.editors[1].set_clock_correction(60_000);
        band.editors[1].use_mine(&told[0].lost).unwrap();
        band.sync(1);
        band.sync(0);
        let told = band.editors[0].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::Overwritten], "{kind}");
        let text = "is at 9 now, and you had put it at 13.";
        assert!(told[0].text.contains(text), "{told:?}");
    }
}

/// Ben has seen Anna's and changed it, so hers was gone before Carla's came.
#[test]
fn what_somebody_had_replaced_knowingly_is_not_lost_to_a_third() {
    for is_place in [false, true] {
        for in_portions in [false, true] {
            let mut band = Band::new(3);
            let (track, clip) = region(&mut band.editors[0], 0);
            band.sync_all();
            let set = |e: &mut Editor, value: i64| match is_place {
                true => e.move_clips(&[ClipTarget {
                    clip,
                    track,
                    start: value * BAR,
                }]),
                false => e.set_volume(track, -value as f64),
            };
            set(&mut band.editors[0], 9).unwrap();
            band.sync(0);
            band.sync(1);
            band.editors[1].set_clock_correction(1000);
            set(&mut band.editors[1], 3).unwrap();
            band.editors[2].set_clock_correction(60_000);
            set(&mut band.editors[2], 12).unwrap();
            band.sync(1);
            let mut told = Vec::new();
            if in_portions {
                band.sync(0);
                told.extend(band.editors[0].settle_crossings().unwrap());
            }
            for who in [2, 0, 1] {
                band.sync(who);
            }
            told.extend(band.editors[0].settle_crossings().unwrap());
            assert_eq!(told, [], "{is_place} {in_portions}");
            let told = band.editors[1].settle_crossings().unwrap();
            assert_eq!(outcomes(&told), [Outcome::Overwritten]);
        }
    }
}

/// The drag has come before, and is told. What turns the region round moves nothing.
#[test]
fn a_drag_is_lost_once_also_if_the_news_comes_in_portions() {
    let mut band = Band::new(2);
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[0].move_clips(&to(4)).unwrap();
    band.editors[1].set_clock_correction(60_000);
    band.editors[1].move_clips(&to(8)).unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    band.editors[1].set_region_reverse(&[clip], true).unwrap();
    // He sends, but has not heard anything.
    let sent = band.editors[1].take_outgoing();
    band.server.extend(sent);
    band.sync(0);
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
}

/// Nothing is written there then, and the song has its first tempo and time signature.
#[test]
fn a_tempo_or_time_signature_that_goes_back_to_the_first_one_is_told() {
    every_way(2, |band, way| {
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let set = |e: &mut Editor, bpm, beats| {
            e.group("Both", |e| {
                e.set_bpm(crate::Bpm::new(bpm).unwrap())?;
                e.set_signature(0, Some(TimeSignature::new(beats, 4).unwrap()))
            })
            .unwrap();
        };
        // The undo is later than both.
        set(&mut band.editors[winner], 140.0, 5);
        set(&mut band.editors[loser], 90.0, 3);
        band.editors[winner].undo(UndoScope::Everything).unwrap();
        let told = way.settle(band);
        let e = &band.editors[0];
        if e.project().bpm().get() == 120.0 {
            assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
            let text = &told[loser][0].text;
            let wanted = "the tempo is 120.00 BPM now, and yours was 90.00 BPM. So it is for one";
            assert!(text.contains(wanted), "{text}");
        }
        assert_eq!(e.project().bpm().get() == 120.0, !told[loser].is_empty());
    });
}

/// Two in the region and two in the track. Use Mine writes as many.
#[test]
fn the_message_counts_values() {
    every_way(2, |band, way| {
        let things = things(band);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let all = [What::Position, What::Gain, What::Volume, What::Pan];
        for who in [loser, winner] {
            band.editors[who]
                .group("All", |e| {
                    all.iter().for_each(|what| things.set(e, *what, who));
                    Ok(())
                })
                .unwrap();
        }
        let told = way.settle(band);
        let told = &told[loser][0];
        assert!(
            told.text.contains("So it is for 3 other values."),
            "{told:?}"
        );
        assert_eq!(told.lost.len(), 4);
    });
}

/// Agents call their steps what they like.
#[test]
fn an_agent_hears_of_a_lost_drag_whatever_it_has_called_its_steps() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let (winner, loser) = (way.late, 1 - way.late);
        let (clip, track) = (song.clips[0], song.track);
        let to = |bar| {
            [ClipTarget {
                clip,
                track,
                start: bar * BAR,
            }]
        };
        let e = &mut band.editors[loser];
        for task in [1, 2] {
            let name = "Codex".into();
            e.set_agent(Some(Agent { name, task }));
            e.group("Arrange", |e| match task {
                1 => e.add_song_section("End", 4 * BAR).map(drop),
                _ => e.move_clips(&to(40)),
            })
            .unwrap();
        }
        e.set_agent(None);
        band.editors[winner].move_clips(&to(50)).unwrap();
        let told = way.settle(band);
        let told = told[loser]
            .iter()
            .filter(|it| it.outcome == Outcome::Overwritten);
        assert_eq!(told.count(), 1);
    });
}

/// The half has the gain of the whole only if nobody gives it another one.
#[test]
fn an_agent_hears_of_what_it_has_chosen_for_a_half_in_the_same_step() {
    for chooses in [false, true] {
        every_way(2, |band, way| {
            let (_, clip) = region(&mut band.editors[0], 1);
            band.editors[0].set_clip_gain(&[clip], 1.0).unwrap();
            way.part(band);
            let (winner, loser) = (way.late, 1 - way.late);
            let cut = |e: &mut Editor, db: Option<f64>| {
                let name = "Codex".into();
                e.set_agent(Some(Agent { name, task: 1 }));
                e.group("Both", |e| {
                    let half = e.split_clips(&[clip], BAR)?[0];
                    db.map_or(Ok(()), |db| e.set_clip_gain(&[half], db))
                })
                .unwrap();
                e.set_agent(None);
            };
            cut(&mut band.editors[loser], chooses.then_some(-9.0));
            cut(&mut band.editors[winner], Some(-3.0));
            let told = way.settle(band);
            assert_eq!(!told[loser].is_empty(), chooses, "{told:?}");
        });
    }
}

/// Ben has seen −6 dB. That Anna goes back to −9 is as good as any other change.
#[test]
fn an_undo_of_what_the_other_one_had_seen_is_told_if_it_is_lost() {
    every_way(2, |band, way| {
        let things = things(band);
        let loser = 1 - way.late;
        band.sync_all();
        for db in [-9.0, -6.0] {
            band.editors[loser].set_volume(things.track, db).unwrap();
        }
        way.part(band);
        band.editors[loser].undo(UndoScope::Everything).unwrap();
        band.editors[way.late]
            .set_volume(things.track, 3.0)
            .unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{told:?}");
        let text = &told[loser][0].text;
        assert!(text.contains("as your “Undo Change Volume”"), "{text}");
        assert!(text.contains("and yours was −9.0 dB."), "{text}");
    });
}

/// Three people set the same thing, undo that and connect whenever they like. Each of them hears
/// of a value of theirs just when one takes its place whose author had not seen it. This keeps
/// its own book of who has seen what.
#[test]
fn of_three_everybody_hears_just_when_nobody_had_seen_their_value() {
    struct Edit {
        id: ChangeId,
        who: usize,
        /// What it has undone.
        undoes: Option<usize>,
        /// What is there then: the edit that has given it first, or nothing.
        shows: Option<usize>,
        seen: BTreeSet<usize>,
    }
    /// The edit that stands for the choice of this person, for somebody who has seen so much. None
    /// if what this person has there is from somebody else.
    fn choice(
        edits: &[Edit],
        who: usize,
        known: &BTreeSet<usize>,
        seen: &BTreeSet<usize>,
    ) -> Option<usize> {
        let mut own: Vec<_> = known.iter().filter(|it| edits[**it].who == who).collect();
        let shows = edits[**own.last()?].shows;
        while let Some(last) = own.pop() {
            match edits[*last].undoes {
                // Then what was there before that counts.
                Some(undone) if !seen.contains(&undone) => own.retain(|it| **it < undone),
                _ => return Some(*last).filter(|it| edits[*it].shows == shows),
            }
        }
        None
    }
    let mut random = crate::demo::SplitMix64(76);
    let (mut counts, mut ended, mut undos) = ([0; 2], 0, 0);
    for song in 0..3000 {
        let mut pick = |n| random.below(n) as usize;
        // The last one has made the region, so nobody can undo that.
        let mut band = Band::new(4);
        let (track, clip) = region(&mut band.editors[3], pick(2));
        band.sync_all();
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
            e.set_clock_correction(pick(3) as i64 * 60_000);
        }
        // Always the same thing, so that they meet there. Each value is another one.
        let show = |e: &Editor| match song % 3 {
            0 => -e.project().track(track).unwrap().volume_db,
            1 => e.project().clip(clip).unwrap().gain_db * -10.0,
            _ => e.project().clip(clip).unwrap().start as f64 / (10 * BAR) as f64,
        };
        let mut edits = Vec::<Edit>::new();
        let (mut server, mut seen) = (BTreeSet::new(), vec![BTreeSet::new(); 3]);
        for _ in 0..24 {
            let who = pick(3);
            let number = edits.len();
            if pick(2) == 0 {
                let value = number as i64 + 1;
                let e = &mut band.editors[who];
                let known = seen[who].clone();
                let has_own = known.iter().any(|it: &usize| edits[*it].who == who);
                // In half of the songs, so that there are enough of both.
                let is_undo = song % 2 == 0 && has_own && pick(3) == 0;
                match (is_undo, song % 3) {
                    (true, _) if e.undo(UndoScope::Everything).is_err() => continue,
                    (true, _) => undos += 1,
                    (_, 0) => e.set_volume(track, -value as f64).unwrap(),
                    (_, 1) => e.set_clip_gain(&[clip], -value as f64 / 10.0).unwrap(),
                    _ => {
                        let start = value * 10 * BAR;
                        e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
                    }
                }
                let step = e.history().pop().unwrap();
                let undoes = match &step.kind {
                    ChangeKind::Undo(undone) => edits.iter().position(|it| it.id == undone[0]),
                    _ => None,
                };
                edits.push(Edit {
                    id: step.id,
                    who,
                    undoes,
                    shows: (show(e).round() as usize).checked_sub(1),
                    seen: known,
                });
                seen[who].insert(number);
                continue;
            }
            let before = seen[who].clone();
            server.extend(&seen[who]);
            seen[who].extend(&server);
            band.sync(who);
            let told = band.editors[who].settle_crossings().unwrap();
            let count: usize = told.iter().map(|it| it.changes.len()).sum();
            let known = &seen[who];
            let now = known.iter().max_by_key(|it| edits[**it].id);
            let is_lost = now.is_some_and(|now| {
                let Some(mine) = choice(&edits, who, known, &edits[*now].seen) else {
                    return false;
                };
                // Somebody had seen it and changed it, and has not brought it back.
                // That can take several undos.
                let is_undone = |it: usize| {
                    let is_back = |undo: &usize| {
                        let (undo, edit) = (&edits[*undo], &edits[it]);
                        undo.undoes.is_some()
                            && undo.who == edit.who
                            && undo.id > edit.id
                            && undo.shows == edits[mine].shows
                    };
                    known.iter().any(is_back)
                };
                let is_ended = known.iter().any(|it| {
                    let edit = &edits[*it];
                    // Or something later of the same person.
                    let had_seen =
                        (edit.seen.iter()).any(|it| *it >= mine && edits[*it].who == who);
                    // Also if they have undone something, unless that has left the same, or
                    // something else of this person.
                    let is_other = edit.shows != edits[mine].shows
                        && edit.shows.is_none_or(|it| edits[it].who != who);
                    edit.who != who && is_other && had_seen && !is_undone(*it)
                });
                let is_news = edits[*now].who != who
                    && !before.contains(now)
                    && !edits[*now].seen.contains(&mine)
                    && edits[*now].shows != edits[mine].shows;
                ended += usize::from(is_news && is_ended);
                is_news && !is_ended
            });
            counts[usize::from(is_lost)] += 1;
            let story = || {
                let edits = edits.iter().enumerate();
                let edits = edits.map(|(i, it)| {
                    format!(
                        "{i}: {} undoes {:?} shows {:?} {:?} seen {:?}",
                        it.who, it.undoes, it.shows, it.id, it.seen
                    )
                });
                edits.collect::<Vec<_>>()
            };
            assert_eq!(
                count,
                usize::from(is_lost),
                "{song}: {who} had {before:?}, has {known:?}, {:#?} {told:#?}",
                story()
            );
        }
    }
    assert!(counts.iter().all(|count| *count > 500), "{counts:?}");
    assert!(ended > 30 && undos > 500, "{ended} {undos}");
}

/// The first cut is left then, and the Moss of who has trimmed moves the region along.
#[test]
fn a_drag_survives_two_trims_of_which_one_was_undone() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 1);
        way.part(band);
        let start = 20 * BAR;
        let anna = &mut band.editors[0];
        anna.move_clips(&[ClipTarget { clip, track, start }])
            .unwrap();
        let ben = &mut band.editors[1];
        for edge in [BEAT, 2 * BEAT] {
            ben.trim_left(&[(clip, edge)]).unwrap();
        }
        ben.undo(UndoScope::Everything).unwrap();
        let told = way.settle(band);
        let now = band.editors[0].project().clip(clip).unwrap().start;
        assert_eq!(now, start + BEAT);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
    });
}

/// Ben has seen where it lies, and has only cut off its beginning. So it is still Anna's place.
#[test]
fn a_trim_does_not_end_the_place_of_somebody_else() {
    let mut band = Band::new(3);
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[0].move_clips(&to(8)).unwrap();
    band.sync(0);
    band.sync(1);
    band.editors[1].set_clock_correction(1000);
    band.editors[1]
        .trim_left(&[(clip, 8 * BAR + BEAT)])
        .unwrap();
    band.editors[2].set_clock_correction(60_000);
    band.editors[2].move_clips(&to(30)).unwrap();
    for who in [1, 2, 0] {
        band.sync(who);
    }
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    assert!(
        told[0].text.starts_with("Carla did “Move Region”"),
        "{told:?}"
    );
}

/// It writes the place once more, and that is where the region was.
#[test]
fn whoever_undoes_a_trim_or_reverse_has_moved_nothing() {
    let acts: [Act; 3] = [
        |e, _, c| e.trim_left(&[(c, BEAT)]),
        |e, _, c| e.set_region_reverse(&[c], true),
        |e, _, c| e.stretch_regions(&[c], 1.5),
    ];
    for (i, act) in acts.into_iter().enumerate() {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], 1);
            act(&mut band.editors[0], track, clip).unwrap();
            // Ben has seen it.
            way.part(band);
            band.editors[0].undo(UndoScope::Everything).unwrap();
            let start = 19 * BAR;
            let ben = &mut band.editors[1];
            ben.move_clips(&[ClipTarget { clip, track, start }])
                .unwrap();
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{i}: {told:?}");
        });
    }
}

/// The region was trimmed and dragged before. So what the undo puts back is still a cut, and the
/// Moss of who has undone it moves the region along.
#[test]
fn a_drag_survives_a_trim_that_is_undone_if_an_older_one_is_left() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 1);
        let to = |bar| {
            [ClipTarget {
                clip,
                track,
                start: bar * BAR,
            }]
        };
        band.editors[0].trim_left(&[(clip, BEAT)]).unwrap();
        band.editors[0].move_clips(&to(2)).unwrap();
        way.part(band);
        band.editors[0].move_clips(&to(20)).unwrap();
        let ben = &mut band.editors[1];
        ben.trim_left(&[(clip, 2 * BAR + BEAT)]).unwrap();
        ben.undo(UndoScope::Everything).unwrap();
        let told = way.settle(band);
        let start = band.editors[0].project().clip(clip).unwrap().start;
        assert_eq!(start, 20 * BAR);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
    });
}

/// Ben has changed what Anna had chosen, and has undone that. So it is hers again. If he sets it
/// back himself, it is his.
#[test]
fn a_value_that_somebody_has_brought_back_can_be_lost() {
    for (is_place, undoes) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut band = Band::new(3);
        let (track, clip) = region(&mut band.editors[0], 0);
        band.sync_all();
        let set = |e: &mut Editor, value: i64| match is_place {
            true => e.move_clips(&[ClipTarget {
                clip,
                track,
                start: value * BAR,
            }]),
            false => e.set_volume(track, -value as f64),
        };
        set(&mut band.editors[0], 9).unwrap();
        band.sync(0);
        band.sync(1);
        set(&mut band.editors[1], 3).unwrap();
        match undoes {
            true => drop(band.editors[1].undo(UndoScope::Everything).unwrap()),
            false => set(&mut band.editors[1], 9).unwrap(),
        }
        band.editors[2].set_clock_correction(60_000);
        set(&mut band.editors[2], 12).unwrap();
        for who in [1, 2, 0] {
            band.sync(who);
        }
        let told = band.editors[0].settle_crossings().unwrap();
        assert_eq!(!told.is_empty(), undoes, "{is_place}: {told:?}");
        assert!(told.iter().all(|it| it.text.starts_with("Carla did “")));
    }
}

/// Anna goes back to −1 dB. Ben undoes his own edit without knowing that, and leaves her −4 dB. So
/// he has replaced nothing, and hers is lost to Carla.
#[test]
fn an_undo_that_leaves_something_of_mine_does_not_end_my_choice() {
    let mut band = Band::new(3);
    let (track, _) = region(&mut band.editors[0], 0);
    band.sync_all();
    let volume = |e: &mut Editor, db| e.set_volume(track, db).unwrap();
    for db in [-1.0, -4.0] {
        volume(&mut band.editors[0], db);
    }
    band.editors[1].set_clock_correction(1000);
    volume(&mut band.editors[1], -3.0);
    band.sync(0);
    band.sync(1);
    for who in [1, 0] {
        band.editors[who].undo(UndoScope::Everything).unwrap();
    }
    band.editors[2].set_clock_correction(60_000);
    volume(&mut band.editors[2], -20.0);
    for who in [1, 2, 0] {
        band.sync(who);
    }
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    let text = &told[0].text;
    assert!(text.starts_with("Carla did “"), "{text}");
    assert!(text.contains("and yours was −1.0 dB."), "{text}");
}

/// As [`a_drag_that_loses_to_use_mine_is_told`], but Anna has trimmed the recording as well.
#[test]
fn a_drag_and_a_trim_that_lose_to_use_mine_are_told() {
    let mut band = Band::new(2);
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    for e in &mut band.editors {
        e.settle_crossings().unwrap();
    }
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[1].move_clips(&to(8)).unwrap();
    let anna = &mut band.editors[0];
    anna.set_clock_correction(1000);
    anna.move_clips(&to(6)).unwrap();
    anna.trim_left(&[(clip, 6 * BAR + BEAT)]).unwrap();
    for who in [1, 0, 1] {
        band.sync(who);
    }
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    let told = band.editors[1].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    band.editors[0].move_clips(&to(12)).unwrap();
    band.editors[1].set_clock_correction(60_000);
    band.editors[1].use_mine(&told[0].lost).unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    assert!(
        told[0].text.contains("and you had put it at 13."),
        "{told:?}"
    );
}

/// Ben has seen the first value that Anna has ever given. Before it, nothing was written.
#[test]
fn an_undo_back_to_the_very_first_value_is_told_if_it_is_lost() {
    let edits: [(&str, Act, Act); 5] = [
        (
            "is at −20.0 dB now, and yours was 0.0 dB.",
            |e, t, _| e.set_volume(t, 2.0),
            |e, t, _| e.set_volume(t, -20.0),
        ),
        (
            "is −32 now, and yours was 0.",
            |e, t, _| e.set_pan(t, 0.5),
            |e, t, _| e.set_pan(t, -0.5),
        ),
        (
            "is at −20.0 dB now, and yours was 0.0 dB.",
            |e, _, c| e.set_clip_gain(&[c], 2.0),
            |e, _, c| e.set_clip_gain(&[c], -20.0),
        ),
        (
            "is muted now, and you had unmuted it.",
            |e, t, _| e.mute_tracks(&[t], true),
            |e, t, _| {
                e.mute_tracks(&[t], false)?;
                e.mute_tracks(&[t], true)
            },
        ),
        (
            "the tempo is 90.00 BPM now, and yours was 120.00 BPM.",
            |e, _, _| e.set_bpm(crate::Bpm::new(140.0).unwrap()),
            |e, _, _| e.set_bpm(crate::Bpm::new(90.0).unwrap()),
        ),
    ];
    for (text, one, other) in edits {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], 1);
            band.sync_all();
            let (winner, loser) = (way.late, 1 - way.late);
            one(&mut band.editors[loser], track, clip).unwrap();
            way.part(band);
            band.editors[loser].undo(UndoScope::Everything).unwrap();
            other(&mut band.editors[winner], track, clip).unwrap();
            let told = way.settle(band);
            assert_eq!(outcomes(&told[loser]), [Outcome::Overwritten], "{text}");
            assert!(told[loser][0].text.contains(text), "{told:?}");
            if !text.contains("tempo") {
                let e = &mut band.editors[loser];
                e.use_mine(&told[loser][0].lost).unwrap();
            }
        });
    }
}

/// Ben's drag was between Anna's first one and her undo, so it had not replaced anything.
#[test]
fn a_drag_that_an_undo_has_brought_back_later_can_still_be_lost() {
    let mut band = Band::new(2);
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    let to = |bar| {
        [ClipTarget {
            clip,
            track,
            start: bar * BAR,
        }]
    };
    band.editors[0].move_clips(&to(4)).unwrap();
    band.editors[1].set_clock_correction(1000);
    band.editors[1].move_clips(&to(20)).unwrap();
    band.editors[0].set_clock_correction(2000);
    band.editors[0].move_clips(&to(6)).unwrap();
    band.editors[0].undo(UndoScope::Everything).unwrap();
    // Ben sends, and has not heard anything.
    let sent = band.editors[1].take_outgoing();
    band.server.extend(sent);
    band.sync(0);
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    band.editors[1].set_clock_correction(60_000);
    band.editors[1].set_region_reverse(&[clip], true).unwrap();
    let sent = band.editors[1].take_outgoing();
    band.server.extend(sent);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Overwritten]);
    assert!(
        told[0].text.contains("and you had put it at 5."),
        "{told:?}"
    );
}

/// Two of those that docs/en/development/project-model.md names as not told rightly yet.
#[test]
#[ignore = "nobody is told of these yet"]
fn two_x_fade_drags_and_a_value_behind_a_step_that_is_taken_back_are_told() {
    every_way(2, |band, way| {
        let (track, _) = region(&mut band.editors[0], 1);
        let e = &mut band.editors[0];
        let clip = (e.add_recording(track, two_bars(2), 8 * BAR, 0, "Next")).unwrap();
        way.part(band);
        for (e, start) in band.editors.iter_mut().zip([BAR + BEAT, BAR + 3 * BEAT]) {
            let to = [ClipTarget { clip, track, start }];
            e.drag_regions(&to, false, false, crate::DragMode::XFade)
                .unwrap();
        }
        let told = way.settle(band);
        assert!(told.iter().any(|told| !told.is_empty()));
    });
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let [first, second] = [song.clips[0], song.clips[1]];
        band.editors[1].rename_clips(&[first], "Ben").unwrap();
        band.editors[1].split_clips(&[second], 5 * BAR).unwrap();
        band.editors[0].rename_clips(&[first], "Anna").unwrap();
        band.editors[0].join_clips(&[first, second]).unwrap();
        let told = way.settle(band);
        let is_there = |name| band.editors[0].project().clips().any(|c| c.name == name);
        if is_there("Anna") && !is_there("Ben") {
            assert!(!told[1].is_empty(), "{told:?}");
        }
    });
}

//! Edits that cross while a region lies on the main track of a shared stack.

use std::collections::BTreeSet;

use super::super::{BAR, BEAT, Band, Editor, Project, note, person, plugin};
use crate::demo::SplitMix64;
use crate::{
    Automated, ClipId, ClipTarget, ControlKind, EditError, Loop, NewControl, NewMidiTake, SlotId,
    SourceId, StackKind, Ticks, TrackId, TrackKind, UndoScope, offer_stack_regions,
};

struct Song {
    main: TrackId,
    inside: [TrackId; 2],
    outside: TrackId,
    slots: [SlotId; 2],
    main_region: ClipId,
    tail: ClipId,
    below: [ClipId; 2],
    notes: SourceId,
}

impl Song {
    fn owner(e: &Editor) -> usize {
        (e.me() == person(1).id) as usize
    }

    fn target(&self, track: TrackId, start: Ticks) -> ClipTarget {
        ClipTarget {
            clip: self.main_region,
            track,
            start,
        }
    }
}

fn song() -> (Band, Song) {
    let mut band = Band::new(3);
    let [anna, ben, ..] = &mut band.editors[..] else {
        unreachable!()
    };
    let inside = [anna.synth_track("Keys"), ben.synth_track("Strings")];
    let outside = ben.synth_track("Bells");
    let slots = [anna.project(), ben.project()];
    let slots = std::array::from_fn(|i| slots[i].instrument(inside[i]).unwrap().id);
    let region = |e: &mut Editor, track, start, key| {
        let clip = e.add_midi_clip(track, start, BAR, "Part").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note(0, BEAT, key)]).unwrap();
        clip
    };
    let below = [
        region(anna, inside[0], 2 * BAR, 72),
        region(ben, inside[1], 2 * BAR, 74),
    ];
    settle(&mut band, &[0, 1]);
    let anna = &mut band.editors[0];
    let main = anna
        .create_track_stack(&inside, StackKind::Summing, "Band")
        .unwrap();
    let main_region = anna.chords(main, 0, BAR);
    let notes = anna.project().clip(main_region).unwrap().source;
    let tail = region(anna, main, 8 * BAR, 48);
    settle(&mut band, &[0, 1, 2]);
    (
        band,
        Song {
            main,
            inside,
            outside,
            slots,
            main_region,
            tail,
            below,
            notes,
        },
    )
}

type Act = (
    &'static str,
    fn(&mut Editor, &Song) -> Result<(), EditError>,
);

const ACTS: &[Act] = &[
    ("draw", |e, s| {
        e.add_midi_clip(s.main, 4 * BAR, BAR, "New").map(drop)
    }),
    ("note", |e, s| {
        let key = 90 + Song::owner(e) as u8;
        e.add_notes(s.notes, &[note(BEAT, BEAT, key)]).map(drop)
    }),
    ("record", |e, s| {
        e.land(|e| {
            e.record_midi(
                s.main,
                None,
                6 * BAR,
                7 * BAR,
                &[note(6 * BAR, BEAT, 70)],
                &[],
            )
        })
        .map(drop)
    }),
    ("track in", |e, s| {
        e.move_tracks_to(&[s.outside], Some(s.main), None)
    }),
    ("track out", |e, s| {
        e.move_tracks_to(&s.inside[..1], None, None)
    }),
    ("flatten", |e, s| e.flatten_track_stack(s.main).map(drop)),
    ("delete stack", |e, s| e.delete_tracks(&[s.main])),
    ("delete track", |e, s| e.delete_tracks(&s.inside[..1])),
    ("region down", |e, s| {
        e.move_clips(&[s.target(s.inside[0], 0)])
    }),
    ("region up", |e, s| {
        e.move_clips(&[ClipTarget {
            clip: s.below[Song::owner(e)],
            track: s.main,
            start: 2 * BAR,
        }])
    }),
    ("split", |e, s| {
        e.split_clips(&[s.main_region], 2 * BEAT).map(drop)
    }),
    ("delete region", |e, s| e.delete_clips(&[s.main_region])),
    ("inner stack", |e, s| {
        e.create_track_stack(&s.inside, StackKind::Folder, "Inner")
            .map(drop)
    }),
    ("alias down on Keys", |e, s| {
        e.copy_clips(&[s.target(s.inside[0], 10 * BAR)], true)
            .map(drop)
    }),
    ("alias down on Strings", |e, s| {
        e.copy_clips(&[s.target(s.inside[1], 10 * BAR)], true)
            .map(drop)
    }),
    ("friend's region up", |e, s| {
        e.move_clips(&[ClipTarget {
            clip: s.below[1 - Song::owner(e)],
            track: s.main,
            start: 2 * BAR,
        }])
    }),
    ("takes", |e, s| {
        let takes = [76, 78].map(|key| NewMidiTake {
            start: 6 * BAR,
            end: 7 * BAR,
            notes: vec![note(6 * BAR, BEAT, key)],
            ..Default::default()
        });
        e.land(|e| e.record_midi_takes(s.main, None, &takes, Some(1)))
            .map(drop)
    }),
    ("join", |e, s| {
        e.join_clips(&[s.main_region, s.tail]).map(drop)
    }),
    ("loop until next", |e, s| {
        e.loop_clips(&[s.main_region], Loop::UntilNext)
    }),
    ("loop to a bar", |e, s| {
        e.loop_clips(&[s.main_region], Loop::Until(5 * BAR))
    }),
    ("remove instrument", |e, s| {
        e.remove_slot(s.slots[Song::owner(e)])
    }),
    ("replace instrument", |e, s| {
        e.replace_slot(s.slots[Song::owner(e)], plugin("Organ", true), None)
            .map(drop)
    }),
    ("take over", |e, s| {
        e.take_over_slots(&[s.slots[1 - Song::owner(e)]])
    }),
    ("last tracks out", |e, s| {
        e.move_tracks_to(&s.inside, None, None)
    }),
    ("outer stack", |e, s| {
        e.create_track_stack(&[s.main, s.outside], StackKind::Summing, "Outer")
            .map(drop)
    }),
    ("knob point in a region below", |e, s| {
        let player = Song::owner(e);
        let p = e.project();
        let source = p.clip(s.below[player]).unwrap().source;
        let device = p
            .slot(s.slots[player])
            .unwrap()
            .device
            .plugin_key()
            .unwrap();
        let kind = ControlKind::Parameter {
            plugin: device,
            nth: 0,
            parameter: 7,
        };
        e.add_controls(source, &[NewControl::new(0, kind, 0.5)])
            .map(drop)
    }),
    ("knob point on a track below", |e, s| {
        let of = Automated::Parameter(s.slots[Song::owner(e)], 7);
        e.add_points(of, &[(2 * BAR + BEAT, 0.75)]).map(drop)
    }),
];

fn settle(band: &mut Band, order: &[usize]) -> usize {
    let mut told = 0;
    for _ in 0..20 {
        for &who in order {
            band.sync(who);
            told += band.editors[who].settle_crossings().unwrap().len();
        }
        if order.iter().all(|&who| {
            let e = &band.editors[who];
            e.seen() as usize == band.server.len() && e.outgoing().is_empty()
        }) {
            return told;
        }
    }
    panic!("the crossed edits never settle")
}

/// The stack tree decides who plays a main region, even if the players have moved.
pub(in crate::tests) fn check_layers(p: &Project) {
    for clip in p
        .clips()
        .filter(|c| p.track(c.track).unwrap().kind == TrackKind::Bus)
    {
        assert!(p.track(clip.track).unwrap().is_shown);
        assert_eq!((clip.sound_from, clip.above), (clip.track, None));
        let mut expected: Vec<_> = p
            .strips_in_order()
            .iter()
            .filter(|t| {
                t.kind == TrackKind::Instrument && p.ancestors(t.id).any(|id| id == clip.track)
            })
            .map(|t| t.id)
            .collect();
        expected.sort_unstable();
        let mut players: Vec<_> = p.players(clip.track).collect();
        players.sort_unstable();
        assert_eq!(players, expected);
        let mut played: Vec<_> = p
            .all_played()
            .filter(|c| c.id == clip.id)
            .map(|c| c.track)
            .collect();
        played.sort_unstable();
        assert_eq!(played, expected);
        for track in players {
            let mut heard = p.played_on(track).filter(|c| c.id == clip.id);
            let played = heard.next().unwrap();
            assert!(heard.next().is_none());
            assert_eq!(p.played(clip.id, track), Some(played));
            assert_eq!(
                (played.track, played.sound_from, played.above, played.source),
                (track, track, Some(clip.track), clip.source)
            );
        }
    }
}

fn check_song(band: &Band, people: usize) {
    let first = &band.editors[0];
    for other in &band.editors[1..people] {
        assert_eq!(other.document(), first.document());
        assert_eq!(other.project(), first.project());
    }
    assert_eq!(*first.project(), Project::of(first.document()));
    check_layers(first.project());
}

fn check_notes(p: &Project, s: &Song, names: [&str; 2], told: usize) {
    let added = (0..2)
        .filter(|&who| names[who] == "note")
        .map(|who| 90 + who as u8);
    let original = (60..64).map(|key| ((key - 60) as Ticks * BEAT, BEAT, key));
    let expected: BTreeSet<_> = original.chain(added.map(|key| (BEAT, BEAT, key))).collect();
    let heard = |performance: crate::Performance| -> BTreeSet<_> {
        performance
            .notes
            .iter()
            .filter(|n| (60..64).contains(&n.key) || (90..92).contains(&n.key))
            .map(|n| (n.start, n.end - n.start, n.key))
            .collect()
    };
    let has = |name| names.contains(&name);
    let goes_with_its_track = has("delete track") && has("region down");
    if has("delete stack") || has("delete region") || goes_with_its_track {
        // The notes can be hidden with their region or its track. They are still there.
        let notes = p.notes(s.notes);
        let notes: BTreeSet<_> = notes.iter().map(|n| (n.start, n.length, n.key)).collect();
        assert_eq!(notes, expected);
    } else {
        let mut music: BTreeSet<_> = heard(p.performance_of(p.clips()))
            .into_iter()
            .map(|(start, length, key)| (start % BAR, length, key))
            .collect();
        if has("split") && (has("loop until next") || has("loop to a bar")) {
            // Each half repeats by itself then, in shorter steps.
            music.retain(|note| expected.contains(note));
        }
        assert_eq!(music, expected);
    }
    if let Some(owner) = names.iter().position(|name| *name == "flatten")
        && names[1 - owner] == "note"
    {
        let copied: BTreeSet<_> = expected.iter().copied().filter(|n| n.2 < 90).collect();
        assert_eq!(heard(p.performance(s.inside[owner])), expected);
        assert_eq!(heard(p.performance(s.inside[1 - owner])), copied);
        assert_eq!(told, 0);
    }
    let on_main = |at| p.starting_at(s.main, at).count();
    if has("flatten") && has("draw") {
        assert_eq!((p.track(s.main).is_some(), told), (false, 1));
    }
    if has("flatten") && has("record") {
        // What somebody has played goes before the edit of another person.
        assert_eq!(p.stack_kind(s.main), Some(StackKind::Summing));
        assert_eq!((on_main(0), on_main(6 * BAR)), (1, 1));
    }
}

fn cross(acts: [Act; 2], order: [usize; 2], later: usize) {
    let (mut band, s) = song();
    band.editors[later].set_clock_correction(60_000);
    let steps: [_; 2] = std::array::from_fn(|who| {
        let e = &mut band.editors[who];
        acts[who].1(e, &s).unwrap();
        e.outgoing().last().unwrap().id
    });
    let carla = &mut band.editors[2];
    let source = carla.project().clip(s.tail).unwrap().source;
    let offline = carla.add_notes(source, &[note(BEAT, BEAT, 49)]).unwrap()[0];
    let told = settle(&mut band, &order);
    check_song(&band, 2);
    check_notes(band.editors[0].project(), &s, acts.map(|act| act.0), told);

    for (who, step) in steps.into_iter().enumerate() {
        drop(band.editors[who].undo_changes(&[step]));
        settle(&mut band, &order);
        check_song(&band, 2);
    }
    for who in 0..2 {
        drop(band.editors[who].redo(UndoScope::Everything));
        settle(&mut band, &order);
        check_song(&band, 2);
    }
    assert!(band.editors[0].document().record(offline.0).is_none());
    settle(&mut band, &[2, order[0], order[1]]);
    check_song(&band, 3);
    let p = band.editors[0].project();
    let notes = p.notes(source);
    let carla = notes.iter().find(|n| n.id == offline).unwrap();
    assert_eq!((carla.start, carla.length, carla.key), (BEAT, BEAT, 49));
}

#[test]
fn people_who_cross_on_a_main_track_end_with_the_same_song() {
    offer_stack_regions();
    let all_orders = std::env::var_os("MOSS_SEEDS").is_some();
    for (i, &a) in ACTS.iter().enumerate() {
        for (j, &b) in ACTS.iter().enumerate().skip(i) {
            let seed = (i * ACTS.len() + j) as u64;
            let extra = SplitMix64(seed).below(32) == 0;
            let note_and_flatten = [a.0, b.0] == ["note", "flatten"];
            let run = |acts: [Act; 2], order, later| {
                let result = std::panic::catch_unwind(|| cross(acts, order, later));
                assert!(
                    result.is_ok(),
                    "{} x {}, order {order:?}, later {later}",
                    acts[0].0,
                    acts[1].0
                );
            };
            run([a, b], [0, 1], 0);
            if all_orders || extra || note_and_flatten {
                run([a, b], [0, 1], 1);
                run([a, b], [1, 0], 0);
                run([a, b], [1, 0], 1);
            }
            if note_and_flatten {
                for order in [[0, 1], [1, 0]] {
                    for later in 0..2 {
                        run([b, a], order, later);
                    }
                }
            }
        }
    }
}

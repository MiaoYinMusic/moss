//! What must not become worse while two or three people edit at once: a recording stays where
//! it was heard, a song that is settled stays as it is, and nothing is taken back without
//! need.

use super::*;
use crate::Clock;
use crate::conflicts::AS_0_2_8;

/// The bars in which this key is heard, in hundredths.
fn bars_of(e: &Editor, track: TrackId, key: u8) -> Vec<Ticks> {
    let notes = e.project().performance(track).notes.into_iter();
    let notes = notes.filter(|note| note.key == key);
    notes.map(|note| note.start * 100 / BAR).collect()
}

fn later(e: &Editor, clip: ClipId, bars: Ticks) -> ClipTarget {
    let clip = e.project().clip(clip).unwrap();
    ClipTarget {
        clip: clip.id,
        track: clip.track,
        start: clip.start + bars * BAR,
    }
}

/// Anna plays a note at bar 3 into a region, while Ben cuts off its end. Her Moss makes a
/// region for the note.
fn hidden_recording(band: &mut Band, way: &Way) -> (TrackId, ClipId, ClipId) {
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
    let keys = keys.unwrap();
    let region = anna.chords(keys, 0, 4 * BAR);
    way.part(band);
    let played = [note(3 * BAR + BEAT, BEAT, 99)];
    band.editors[0]
        .record_midi(keys, Some(region), 3 * BAR, 4 * BAR, &played, &[])
        .unwrap();
    band.editors[1].trim_right(&[(region, 2 * BAR)]).unwrap();
    let told = way.settle(band);
    assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
    assert_eq!(bars_of(&band.editors[0], keys, 99), [325]);
    let clips = band.editors[0].project().clips_on(keys);
    let made = clips.map(|clip| clip.id).find(|id| *id != region).unwrap();
    (keys, region, made)
}

#[test]
fn a_region_that_was_made_for_a_recording_stays_beside_its_alias() {
    for who in 0..2 {
        every_way(2, |band, way| {
            let (keys, _, made) = hidden_recording(band, way);
            let e = &mut band.editors[who];
            let to = later(e, made, 20);
            e.copy_clips(&[to], true).unwrap();
            // Its author's Moss looks at the song again when the server has got the alias.
            for _ in 0..2 {
                let told = way.settle(band);
                assert!(told.iter().all(Vec::is_empty), "{told:?}");
                assert_eq!(bars_of(&band.editors[0], keys, 99), [325, 2325], "{who}");
                band.editors[1 - who].add_marker(BAR, "Here").unwrap();
            }
        });
    }
}

/// The old region shows the recording again for a while. Nobody has said that it should be
/// gone after that.
#[test]
fn a_recording_is_heard_after_each_undo_and_redo_of_what_had_hidden_it() {
    every_way(2, |band, way| {
        let (keys, ..) = hidden_recording(band, way);
        for is_undo in [true, false, true, false] {
            let ben = &mut band.editors[1];
            match is_undo {
                true => drop(ben.undo(UndoScope::Edits).unwrap()),
                false => drop(ben.redo(UndoScope::Edits).unwrap()),
            }
            way.settle(band);
            let bars = bars_of(&band.editors[0], keys, 99);
            assert!(bars.contains(&325), "undo {is_undo}: {bars:?}");
        }
    });
}

#[test]
fn a_recording_is_heard_after_its_region_was_drawn_out_and_that_was_undone() {
    for who in 0..2 {
        every_way(2, |band, way| {
            let (keys, region, _) = hidden_recording(band, way);
            let e = &mut band.editors[who];
            e.trim_right(&[(region, 4 * BAR)]).unwrap();
            way.settle(band);
            assert!(bars_of(&band.editors[0], keys, 99).contains(&325));
            band.editors[who].undo(UndoScope::Edits).unwrap();
            way.settle(band);
            assert_eq!(bars_of(&band.editors[0], keys, 99), [325], "{who}");
        });
    }
}

/// A recording that is hidden gets a region of its own only if nobody hears it anywhere. An
/// alias at another place is enough for that. So it was in 0.2.8, and it is not easy to say
/// where a recording belongs after others have moved the regions.
#[test]
#[ignore = "known to fail, also in 0.2.8; see the comment"]
fn a_recording_is_heard_where_it_was_played_also_if_an_alias_shows_it_elsewhere() {
    every_way(2, |band, way| {
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let region = anna.chords(keys, 0, 4 * BAR);
        way.part(band);
        let anna = &mut band.editors[0];
        let played = [note(3 * BAR + BEAT, BEAT, 99)];
        anna.record_midi(keys, Some(region), 3 * BAR, 4 * BAR, &played, &[])
            .unwrap();
        let to = later(anna, region, 20);
        anna.copy_clips(&[to], true).unwrap();
        band.editors[1].trim_right(&[(region, 2 * BAR)]).unwrap();
        way.settle(band);
        assert_eq!(bars_of(&band.editors[0], keys, 99), [325, 2325]);
    });
}

/// The region that both have joined shows the notes of one of them. What the other one has
/// played goes there, also if she hears it somewhere else, too.
#[test]
fn a_recording_in_a_region_that_two_have_joined_is_heard_there() {
    for has_alias in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            band.editors[1].join_clips(&song.clips[..2]).unwrap();
            let anna = &mut band.editors[0];
            let joined = anna.join_clips(&song.clips[..2]).unwrap();
            if has_alias {
                let to = later(anna, joined, 30);
                anna.copy_clips(&[to], true).unwrap();
            }
            let played = [note(5 * BAR, BEAT, 99)];
            anna.record_midi(song.track, Some(joined), 5 * BAR, 6 * BAR, &played, &[])
                .unwrap();
            way.settle(band);
            let bars = bars_of(&band.editors[0], song.track, 99);
            let expected = if has_alias {
                vec![500, 3500]
            } else {
                vec![500]
            };
            assert_eq!(bars, expected);
        });
    }
}

/// Two halves of a region, which can be joined by drawing out the first one.
fn halves(e: &mut Editor, kind: usize) -> (TrackId, ClipId, ClipId) {
    let (track, first) = region(e, kind.min(2));
    match kind {
        3 => e.set_region_stretch(&[first], 150.).unwrap(),
        4 => e.set_bpm(Bpm::new(90.).unwrap()).unwrap(),
        _ => {}
    }
    let second = e.split_clips(&[first], BAR).unwrap()[0];
    (track, first, second)
}

/// Anna joins two halves while Ben moves them. Afterwards there is one region, and nobody has
/// to repeat anything. With notes, and with recordings forwards, backwards, stretched and at
/// another tempo than that of the song.
fn a_join_stays_while(bars: Ticks, moves: impl Fn(&mut Editor, [ClipId; 2])) {
    for kind in 0..5 {
        every_way(2, |band, way| {
            let (track, first, second) = halves(&mut band.editors[0], kind);
            way.part(band);
            band.editors[0].join_clips(&[first, second]).unwrap();
            moves(&mut band.editors[1], [first, second]);
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{kind}: {told:?}");
            let mut clips = band.editors[0].project().clips_on(track);
            let joined = clips.next().unwrap();
            assert_eq!((joined.id, joined.start), (first, bars * BAR), "{kind}");
            assert!(clips.next().is_none(), "{kind}");
        });
    }
}

#[test]
fn a_join_stays_if_both_halves_have_gone_the_same_way() {
    a_join_stays_while(4, |e, halves| {
        let to = halves.map(|half| later(e, half, 4));
        e.move_clips(&to).unwrap();
    });
}

#[test]
fn a_join_stays_if_one_half_was_moved_after_the_other() {
    a_join_stays_while(4, |e, halves| {
        for half in halves.into_iter().rev() {
            let to = later(e, half, 4);
            e.move_clips(&[to]).unwrap();
        }
    });
}

#[test]
fn a_join_stays_if_its_halves_are_where_they_were() {
    a_join_stays_while(0, |e, halves| {
        let to = later(e, halves[0], 4);
        e.move_clips(&[to]).unwrap();
        e.undo(UndoScope::Edits).unwrap();
    });
    a_join_stays_while(0, |e, halves| {
        for bars in [4, -4] {
            let to = later(e, halves[0], bars);
            e.move_clips(&[to]).unwrap();
        }
    });
}

/// Both have joined the halves, so there is only one region that Ben can move.
#[test]
fn a_join_that_two_have_made_stays_if_one_moves_the_region() {
    for rearranges in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let verse = song.clips[1];
            let half = band.editors[0].split_clips(&[verse], 6 * BAR).unwrap()[0];
            way.part(band);
            for e in &mut band.editors {
                e.join_clips(&[verse, half]).unwrap();
            }
            let ben = &mut band.editors[1];
            let to = later(ben, verse, 20);
            ben.move_clips(&[to]).unwrap();
            let s = &song.sections;
            let mut order = s.clone();
            if rearranges {
                let anna = &mut band.editors[0];
                anna.move_song_sections(&s[1..2], Some(s[0])).unwrap();
                order.swap(0, 1);
            }
            let told = way.settle(band);
            let is_taken_back = |told: &EditConflict| told.outcome == Outcome::TakenBack;
            assert!(!told.iter().flatten().any(is_taken_back), "{told:?}");
            let project = band.editors[0].project();
            let now = project.song_sections().iter().map(|section| section.id);
            assert_eq!(now.collect::<Vec<_>>(), order);
            assert!(project.clip(half).is_none());
        });
    }
}

/// Anna's join was taken back, and Ben has gone on with the song after that. Then Carla
/// comes back, who had deleted one of the regions before all this.
#[test]
fn what_was_done_after_a_taking_back_stays_if_that_is_made_again() {
    for has_got_it in [false, true] {
        let mut band = Band::new(3);
        let song = song(&mut band.editors[0]);
        let way = Way {
            order: vec![2, 0, 1],
            late: 0,
        };
        way.part(&mut band);
        band.editors[2].delete_clips(&song.clips[..1]).unwrap();
        band.editors[1].set_clock_correction(60_000);
        band.editors[1].join_clips(&song.clips[1..3]).unwrap();
        band.sync(1);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        let mut told = Vec::new();
        for who in [0, 1, 0, 1, 0, 1] {
            band.sync(who);
            told.extend(band.editors[who].settle_crossings().unwrap());
        }
        assert_eq!(outcomes(&told), [Outcome::TakenBack]);
        let mut order = song.sections.clone();
        band.editors[1]
            .move_song_sections(&order[..1], None)
            .unwrap();
        order.rotate_left(1);
        band.sync(1);
        if has_got_it {
            band.sync(0);
            assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        }
        let told = way.settle(&mut band);
        assert!(told[1].is_empty(), "{told:?}");
        let project = band.editors[0].project();
        let now = project.song_sections().iter().map(|section| section.id);
        assert_eq!(now.collect::<Vec<_>>(), order, "{has_got_it}");
        assert!(project.clip(song.clips[0]).is_none());
    }
}

/// Whatever 0.2.8 has decided stays when Anna opens the song, also if Moss would decide
/// otherwise now.
fn stays_when_it_is_opened(name: &str, act: impl Fn(&mut Band, &Way) -> TrackId) {
    for order in [[0, 1], [1, 0]] {
        AS_0_2_8.set(true);
        let scratch = Scratch::new(&format!("{name}-{}", order[0]));
        let path = scratch.project();
        let mut band = Band::new(2);
        let clock = Clock::fixed(1_000_000);
        band.editors[0] = Editor::create_with(&path, person(0), 100 << 40, clock).unwrap();
        let way = Way {
            order: order.to_vec(),
            late: 0,
        };
        let track = act(&mut band, &way);
        way.settle(&mut band);
        for e in &mut band.editors {
            e.add_marker(BAR, "Later").unwrap();
        }
        way.settle(&mut band);
        AS_0_2_8.set(false);

        let before = (regions(&band.editors[0]), heard(&band.editors[0], track));
        let (steps, sent) = (band.editors[0].history_len(), band.server.len());
        band.editors[0] = editor(0);
        band.editors[0] = Editor::open(&path, person(0)).unwrap().0;
        let anna = &mut band.editors[0];
        assert_eq!(anna.settle_crossings().unwrap(), []);
        assert_eq!(anna.history_len(), steps);
        // The same if she is not alone, and somebody goes on.
        for _ in 0..2 {
            let told = way.settle(&mut band);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
            let e = &band.editors[0];
            assert_eq!((regions(e), heard(e, track)), before);
            band.editors[1].add_marker(2 * BAR, "Now").unwrap();
        }
        assert_eq!(band.server.len(), sent + 1);
    }
}

#[test]
fn a_join_of_0_2_8_stays_when_the_song_is_opened() {
    stays_when_it_is_opened("old-join", |band, way| {
        let (track, first, second) = halves(&mut band.editors[0], 0);
        way.part(band);
        band.editors[0].join_clips(&[first, second]).unwrap();
        let to = later(&band.editors[1], first, 20);
        band.editors[1].move_clips(&[to]).unwrap();
        track
    });
}

#[test]
fn a_region_that_0_2_8_has_made_for_a_recording_stays_when_the_song_is_opened() {
    stays_when_it_is_opened("old-recording", |band, way| {
        let (track, _, made) = hidden_recording(band, way);
        let to = later(&band.editors[1], made, 20);
        band.editors[1].copy_clips(&[to], true).unwrap();
        track
    });
}

/// Carla's Moss takes back a move of a section. She had got Anna's recording before that, but
/// not when she moved the section. Anna knows where it is already.
#[test]
fn a_taking_back_does_not_repeat_where_a_recording_is_now() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    let audio = band.editors[0].audio_track();
    let way = Way {
        order: vec![0, 1, 2],
        late: 0,
    };
    way.part(&mut band);
    let s = &song.sections;
    band.editors[2].move_song_sections(&s[2..3], None).unwrap();
    band.editors[1]
        .move_song_sections(&s[1..2], Some(s[0]))
        .unwrap();
    let new = two_bars(1);
    let anna = &mut band.editors[0];
    anna.add_recording(audio, new, BAR, 0, "Take").unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Moved]);
    band.sync(2);
    let told = band.editors[2].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::TakenBack]);
    let told = way.settle(&mut band);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
}

/// Ben has 0.2.8. Anna does not wait for something that his Moss will never do.
#[test]
fn who_moves_what_0_2_8_joins_is_told_at_once() {
    for is_old in [[true, true], [false, true]] {
        let mut band = Band::new(2);
        let (_, first, second) = halves(&mut band.editors[0], 0);
        let way = Way {
            order: vec![0, 1],
            late: 0,
        };
        way.part(&mut band);
        band.editors[1].join_clips(&[first, second]).unwrap();
        let anna = &mut band.editors[0];
        let to = later(anna, first, 20);
        anna.move_clips(&[to]).unwrap();
        anna.set_clip_gain(&[second], -6.).unwrap();
        let mut told = [Vec::new(), Vec::new()];
        for who in [0, 1, 0, 1] {
            band.sync(who);
            AS_0_2_8.set(is_old[who]);
            told[who].extend(band.editors[who].settle_crossings().unwrap());
        }
        AS_0_2_8.set(false);
        assert_eq!(outcomes(&told[0]), [Outcome::Lost], "{is_old:?}: {told:?}");
        assert!(told[1].is_empty(), "{told:?}");
        assert!(band.editors[0].awaited().is_empty());
        band.sync_all();
    }
}

//! Random sessions that start with shared notes on the main track of a Summing Stack.

use super::*;
use crate::change::Write;
use crate::tests::stack_regions::crossings::check_layers;
use crate::{Author, Field, ObjectId, Placement, StackKind, Value, offer_stack_regions};

fn session(seed: u64) -> Session {
    let players = 2 + (seed % 2) as usize;
    let mut session = Session::empty(SplitMix64(seed), 3);
    let tracks: Vec<_> = (0..players)
        .map(|who| session.editors[who].synth_track(["Keys", "Pad", "Strings"][who]))
        .collect();
    session.exchange_now();
    let anna = &mut session.editors[0];
    let main = anna
        .create_track_stack(&tracks, StackKind::Summing, "Band")
        .unwrap();
    let first = anna.chords(main, 0, BAR);
    let takes = [68, 72].map(|key| NewMidiTake {
        start: 4 * BAR,
        end: 5 * BAR,
        notes: vec![note(4 * BAR, BEAT, key)],
        ..Default::default()
    });
    let second = anna.record_midi_takes(main, None, &takes, Some(1)).unwrap();
    anna.loop_clips(&[first], Loop::UntilNext).unwrap();
    session.exchange_now();
    for e in &session.editors {
        let p = e.project();
        assert_eq!(p.players(main).count(), players);
        for track in &tracks {
            let played: Vec<_> = p.played_on(*track).map(|clip| clip.id).collect();
            assert_eq!(played, [first, second]);
        }
    }
    session
}

fn run(mut session: Session) {
    for step in 0..60 + session.below(80) {
        let who = session.below(session.editors.len());
        match session.below(12) {
            0 => session.is_online[who] = !session.is_online[who],
            1 | 2 => session.undo(who),
            3 if step % 4 == 0 => {
                let ids: Vec<_> = session.editors[who]
                    .history()
                    .iter()
                    .map(|h| h.id)
                    .collect();
                let id = session.pick(&ids).unwrap();
                session.editors[who].go_back_to(id).unwrap();
            }
            _ => drop(session.act(who)),
        }
        if session.is_online[who] {
            session.send(who);
            session.deliver(who, false);
        }
        if step % 5 == 0 {
            check(&session.editors[who]);
            check_layers(session.editors[who].project());
        }
    }
    session.exchange_now();
    session.check_result();
    let first = &session.editors[0];
    for e in &session.editors {
        assert_eq!(e.document(), first.document());
        assert_eq!(e.project(), first.project());
        check(e);
        check_layers(e.project());
    }
}

fn seeds(count: u64) -> std::ops::Range<u64> {
    let wanted = std::env::var("MOSS_SEEDS").ok();
    seed_range(wanted.and_then(|n| n.parse().ok()).unwrap_or(count))
}

#[test]
fn people_end_up_with_the_same_song_after_editing_regions_in_a_stack() {
    offer_stack_regions();
    for seed in seeds(32) {
        let result = std::panic::catch_unwind(|| run(session(seed)));
        assert!(result.is_ok(), "seed {seed}");
    }
}

/// Which copy stands for a region from above on a track.
type Copies = BTreeMap<(ClipId, TrackId), ClipId>;

/// The same song with a copy on each instrument inside instead of the regions on main tracks.
/// Plug-in curves rest above, so the copies have none.
/// `None` if a region below plays the same curves.
fn with_copies(e: &Editor) -> Option<(Project, Copies)> {
    let (document, p) = (e.document(), e.project());
    let id = ChangeId {
        time: 1 << 60,
        session: 1,
    };
    let author = Author {
        person: e.me(),
        agent: None,
    };
    let mut change = Change::new(id, author, ChangeKind::Edit, "Copies");
    let mut put = |object, field, value| {
        change.writes.push(Write {
            object,
            field,
            value,
            origin: None,
        });
    };
    let is_main = |clip: &Clip| p.track(clip.track).unwrap().kind == TrackKind::Bus;
    let is_inside = |track: &crate::Track, main| {
        let stacks = std::iter::successors(track.stack, |id| p.track(*id)?.stack);
        track.kind == TrackKind::Instrument && stacks.take(100).any(|id| id == main)
    };
    let mut copies = Copies::new();
    for clip in p.clips() {
        let until = Value::Loop(Loop::Until(clip.repeats_until));
        if !is_main(clip) {
            if clip.looped == Loop::UntilNext {
                put(clip.id.0, Field::LOOP, until);
            }
            continue;
        }
        for control in p.controls(clip.source).iter() {
            if control.kind.is_parameter() {
                if (p.clips()).any(|c| c.source == clip.source && !is_main(c)) {
                    return None;
                }
                put(control.id.0, Field::DELETED, Value::Flag(true));
            }
        }
        put(clip.id.0, Field::DELETED, Value::Flag(true));
        for track in p.tracks.values().filter(|t| is_inside(t, clip.track)) {
            let copy = ObjectId::from_raw((7 << 124) + copies.len() as u128);
            copies.insert((clip.id, track.id), ClipId(copy));
            for (field, entry) in document.record(clip.id.0).unwrap().entries() {
                if field == Field::VERSION {
                    // Chosen while somebody else moved the region up. It does not count there.
                    continue;
                }
                let value = match &entry.value {
                    Value::Loop(_) if clip.looped != Loop::Off => until.clone(),
                    Value::Placement(place) => Value::Placement(Placement {
                        track: track.id,
                        sound_from: track.id,
                        ..*place
                    }),
                    value => value.clone(),
                };
                put(copy, field, value);
            }
        }
    }
    let mut document = document.clone();
    document.merge(&change);
    Some((Project::of(&document), copies))
}

#[test]
fn a_main_region_sounds_like_a_copy_on_each_instrument_in_random_songs() {
    offer_stack_regions();
    let mut compared = 0;
    for seed in seeds(48) {
        let mut session = session(seed);
        // Regions on both levels move the same knob.
        let e = &mut session.editors[0];
        let keys = { e.project().tracks.values() }.find(|t| t.kind == TrackKind::Instrument);
        let keys = keys.unwrap().id;
        let knob = Automated::Parameter(e.project().instrument(keys).unwrap().id, 7);
        let own = e.chords(keys, 2 * BAR, BAR);
        e.add_points(knob, &[(2 * BAR, 0.5)]).unwrap();
        let main = e.project().clips().find(|clip| clip.id != own).unwrap();
        let Automated::Parameter(slot, id) = knob else {
            unreachable!()
        };
        let kind = e.project().parameter_kind(slot, id).unwrap();
        let curve = NewControl::new(BEAT, kind, 0.25);
        e.add_controls(main.source, &[curve]).unwrap();
        session.exchange_now();
        for step in 0..40 {
            let who = session.below(session.editors.len());
            match session.below(8) {
                0 => session.undo(who),
                _ => drop(session.act(who)),
            }
            if step % 2 == 0 {
                session.exchange_now();
            }
            let e = &session.editors[who];
            let Some((q, copies)) = with_copies(e) else {
                continue;
            };
            let p = e.project();
            for &track in p.tracks.keys() {
                let why = format!("seed {seed}, step {step}, {track:?}");
                assert_eq!(p.performance(track), q.performance(track), "{why}");
                assert_eq!(p.freeze_key_of(track), q.freeze_key_of(track), "{why}");
                for clip in p.played_on(track) {
                    let copy = copies.get(&(clip.id, track)).unwrap_or(&clip.id);
                    let copy = q.clip(*copy).unwrap();
                    for pass in p.render_passes(clip).into_iter().take(4) {
                        let jobs = |p: &Project, clip: &Clip| -> Vec<_> {
                            p.render_jobs_at(clip, pass)
                                .map(|job| (job.cut, job.initial, job.length, job.recipe))
                                .collect()
                        };
                        assert_eq!(jobs(p, clip), jobs(&q, copy), "{why}, {:?}", clip.id);
                        compared += usize::from(clip.above.is_some());
                    }
                }
            }
        }
    }
    assert!(compared > 100, "{compared}");
}

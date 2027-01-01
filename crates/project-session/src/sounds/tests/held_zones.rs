//! A zone that a hand pulls is heard here and is nowhere else.

use moss_media_files::Sound;
use moss_project_model::{SliceEdit, UndoScope, Zone, ZoneId};

use super::*;
use crate::{Instrument, LiveEvent};

const SECOND: u64 = SAMPLE_RATE as u64;

/// A tone of three seconds, quiet in the first, loud in the second, in between in the third.
fn three_levels() -> Sound {
    let level = |i: u64| [0.05, 0.5, 0.2][(i / SECOND) as usize];
    let tone = |i: u64| (i as f32 * 200. * std::f32::consts::TAU / SAMPLE_RATE as f32).sin();
    let frames = (0..3 * SECOND).flat_map(|i| [level(i) * tone(i); 2]);
    Sound {
        samples: frames.collect(),
        sample_rate: SAMPLE_RATE,
        peaks: Arc::default(),
    }
}

fn second(file: FileHash, which: u64) -> Zone {
    Zone {
        start: which * SECOND,
        end: (which + 1) * SECOND,
        ..Zone::new(file, 3 * SECOND)
    }
}

/// A Sampler that plays these zones of the file, without a file on the disk.
fn sampler(rig: &mut Rig, zones: &[Zone]) -> (TrackId, SlotId, Vec<ZoneId>) {
    for zone in zones {
        rig.sounds.files.insert(zone.file, three_levels());
    }
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Pad", None));
    let track = track.unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    let add = |zone| rig.add_zone(slot, zone).unwrap();
    let ids = zones.iter().copied().map(add).collect();
    rig.until("the Sampler plays", |s| {
        s.slot_state(slot).status == SlotStatus::Ready && playing(s, slot).len() == zones.len()
    });
    rig.let_pass(Duration::from_millis(50));
    (track, slot, ids)
}

const FILE: FileHash = FileHash([1; 32]);

/// One zone that plays the quiet second over and over.
fn quiet_loop(rig: &mut Rig) -> (TrackId, SlotId, ZoneId, Zone) {
    let zone = Zone {
        sustain: Some((0, SECOND / 2)),
        ..Zone::new(FILE, 3 * SECOND)
    };
    let (track, slot, ids) = sampler(rig, &[zone]);
    (track, slot, ids[0], zone)
}

fn loud_loop(zone: Zone) -> Zone {
    Zone {
        sustain: Some((SECOND, SECOND * 3 / 2)),
        ..zone
    }
}

/// What the Sampler that runs here plays.
fn playing(session: &Session, slot: SlotId) -> Vec<(ZoneId, Zone)> {
    let live = session.sounds.slots.live.iter().find(|l| l.slot == slot);
    let samples = live.iter().flat_map(|live| &live.samples);
    samples.map(|(sound, _)| (sound.id, sound.zone)).collect()
}

fn in_song(session: &Session, slot: SlotId) -> Vec<(ZoneId, Zone)> {
    let sounds = session.project().sounds(slot);
    sounds.map(|sound| (sound.id, sound.zone)).collect()
}

/// The step that Undo would take back.
fn next_undo(session: &Session) -> Option<ChangeId> {
    session.core.editor.next_undo(UndoScope::Edits)
}

fn hold_key(rig: &mut Rig, track: TrackId) {
    rig.select_track(Some(track));
    rig.tick();
    let on = LiveEvent::NoteOn {
        key: 60,
        velocity: 127,
    };
    rig.play_live(on);
}

#[test]
fn a_loop_in_the_hand_is_heard_and_not_written() {
    let mut rig = Rig::new("Anna");
    let (track, slot, id, zone) = quiet_loop(&mut rig);
    hold_key(&mut rig, track);
    let quiet = peak(&rig.play_for(Duration::from_millis(400)));
    assert!(quiet > 0.01);

    let step = next_undo(&rig);
    rig.hold_zone(id, loud_loop(zone)).unwrap();
    let pulled = rig.play_for(Duration::from_millis(1_600));
    let loud = peak(&pulled[pulled.len() / 2..]);
    assert!(loud > 5. * quiet, "{loud} after {quiet}");
    let gap = pulled.chunks(960).find(|part| peak(part) < 0.3 * quiet);
    assert!(gap.is_none(), "the note goes on without silence");

    assert_eq!(in_song(&rig, slot), [(id, zone)]);
    assert_eq!(next_undo(&rig), step);

    // The hand lets go, and the song has what one has heard.
    rig.change_zone(id, loud_loop(zone)).unwrap();
    rig.tick();
    assert_eq!(in_song(&rig, slot), [(id, loud_loop(zone))]);
    assert_eq!(playing(&rig, slot), in_song(&rig, slot));
}

#[test]
fn the_last_of_many_steps_arrives() {
    let mut rig = Rig::new("Anna");
    let (_, slot, id, zone) = quiet_loop(&mut rig);
    for end in 1..200 {
        let sustain = Some((0, SECOND / 2 + end * 100));
        rig.hold_zone(id, Zone { sustain, ..zone }).unwrap();
        if end % 3 == 0 {
            rig.tick();
        }
    }
    rig.tick();
    let last = Some((0, SECOND / 2 + 19_900));
    assert_eq!(playing(&rig, slot)[0].1.sustain, last);
}

#[test]
fn a_border_in_the_hand_moves_both_slices() {
    let mut rig = Rig::new("Anna");
    let zones = [0, 1, 2].map(|i| second(FILE, i));
    let (_, slot, ids) = sampler(&mut rig, &zones);
    rig.edit(|e| e.set_knobs(slot, &[(2040, Some(2.))]))
        .unwrap();
    rig.tick();
    let step = next_undo(&rig);

    // By its border, by its end in the trim, and all of them at once.
    let at = SECOND + 4_000;
    let after = [
        Zone {
            end: at,
            ..zones[0]
        },
        Zone {
            start: at,
            ..zones[1]
        },
        zones[2],
    ];
    let heard = |rig: &Rig| {
        let zones = playing(rig, slot).into_iter().map(|(_, zone)| zone);
        zones.collect::<Vec<_>>()
    };
    rig.hold_slices(ids[1], &SliceEdit::Move(at)).unwrap();
    rig.tick();
    assert_eq!(heard(&rig), after);
    rig.let_go_of_zones();
    rig.tick();
    assert_eq!(heard(&rig), zones);
    rig.hold_zone(ids[0], after[0]).unwrap();
    rig.tick();
    assert_eq!(heard(&rig), after);
    assert_eq!(next_undo(&rig), step);

    // What is written is what was heard.
    rig.edit_slices(ids[1], SliceEdit::Move(at)).unwrap();
    rig.tick();
    assert_eq!(heard(&rig), after);
    assert_eq!(playing(&rig, slot), in_song(&rig, slot));
    rig.undo(UndoScope::Edits).unwrap();
    rig.change_zone(ids[0], after[0]).unwrap();
    rig.tick();
    assert_eq!(heard(&rig), after);
    rig.hold_slices(ids[0], &SliceEdit::Shift(480)).unwrap();
    rig.tick();
    let shifted = heard(&rig);
    let moved =
        |(new, old): (&Zone, &Zone)| (new.start, new.end) == (old.start + 480, old.end + 480);
    assert!(shifted.iter().zip(&after).all(moved));
}

#[test]
fn a_round_robin_follows_the_hand_on_its_first_recording() {
    let mut rig = Rig::new("Anna");
    let (_, slot, ids) = sampler(&mut rig, &[second(FILE, 0)]);
    let (first, zone) = (ids[0], second(FILE, 0));
    let turn = rig.edit(|e| e.add_round_robin(first, second(FILE, 1), "Second"));
    let turn = turn.unwrap();
    rig.tick();
    let held = Zone {
        root: 48,
        keys: (40, 50),
        gain_db: -6.,
        ..zone
    };
    rig.hold_zone(first, held).unwrap();
    rig.tick();
    let other = Zone {
        root: 48,
        keys: (40, 50),
        ..second(FILE, 1)
    };
    assert_eq!(playing(&rig, slot), [(first, held), (turn, other)]);
    // And one can pull the other recording alone.
    let held = Zone {
        pan: -0.5,
        ..second(FILE, 1)
    };
    rig.hold_zone(turn, held).unwrap();
    rig.tick();
    assert_eq!(playing(&rig, slot), [(first, zone), (turn, held)]);
}

#[test]
fn play_hears_the_zone_in_the_hand() {
    let mut rig = Rig::new("Anna");
    let (_, _, id, zone) = quiet_loop(&mut rig);
    rig.preview_zone(id, true);
    let quiet = peak(&rig.play_for(Duration::from_millis(300)));
    assert!(quiet > 0.01);
    // It starts in the loud second now, so a player that begins anew is loud at once.
    let held = Zone {
        start: SECOND,
        ..loud_loop(zone)
    };
    let begun = |rig: &Rig| match &rig.core.preview {
        crate::sounds::Preview::Zone { since, .. } => *since,
        _ => panic!("nobody listens"),
    };
    let before = begun(&rig);
    rig.hold_zone(id, held).unwrap();
    rig.until("it begins anew", |s| match &s.core.preview {
        crate::sounds::Preview::Zone { since, .. } => *since != before,
        _ => panic!("nobody listens"),
    });
    assert!(begun(&rig) - before >= Duration::from_millis(100));
    let loud = peak(&rig.play_for(Duration::from_millis(300)));
    assert!(loud > 5. * quiet, "{loud} after {quiet}");
    // The hand gives up, and it is the zone of the song again.
    rig.let_go_of_zones();
    thread::sleep(Duration::from_millis(110));
    rig.tick();
    rig.play_for(Duration::from_millis(50));
    let after = peak(&rig.play_for(Duration::from_millis(200)));
    assert!(after < 2. * quiet, "{after} after {loud}");
    // Nothing begins again after Play has ended.
    rig.preview_zone(id, false);
    rig.hold_zone(id, held).unwrap();
    thread::sleep(Duration::from_millis(110));
    rig.tick();
    assert!(matches!(rig.core.preview, crate::sounds::Preview::None));
}

/// What can end a pull other than the hand, each in a song of its own.
#[test]
fn each_end_gives_the_old_zone_back() {
    type End = fn(&mut Rig, TrackId, SlotId, ZoneId, Zone);
    let ends: [(&str, End); 7] = [
        ("Escape, or the window is gone", |rig, _, _, _, _| {
            rig.let_go_of_zones();
        }),
        ("the end cannot be written", |rig, _, _, id, zone| {
            let wrong = Zone { end: 0, ..zone };
            rig.change_zone(id, wrong).unwrap_err();
        }),
        ("the end is the beginning", |rig, _, _, id, zone| {
            rig.change_zone(id, zone).unwrap();
        }),
        ("somebody changes the zone", |rig, _, _, id, zone| {
            let other = Zone { pan: 0.5, ..zone };
            rig.edit(|e| e.change_zone(id, other)).unwrap();
        }),
        ("undo changes the zone", |rig, _, _, _, _| {
            rig.undo(UndoScope::Edits).unwrap();
        }),
        ("the device goes off", |rig, _, slot, _, _| {
            rig.edit(|e| e.bypass_slot(slot, true)).unwrap();
        }),
        ("another alternative opens", |rig, _, _, _, _| {
            let id = rig.new_alternative("Calm").unwrap();
            rig.open_alternative(id).unwrap();
        }),
    ];
    for (name, end) in ends {
        let mut rig = Rig::new("Anna");
        let (track, slot, id, zone) = quiet_loop(&mut rig);
        let zone = Zone {
            gain_db: 1.,
            ..zone
        };
        rig.change_zone(id, zone).unwrap();
        rig.hold_zone(id, loud_loop(zone)).unwrap();
        rig.tick();
        assert_eq!(playing(&rig, slot), [(id, loud_loop(zone))], "{name}");
        end(&mut rig, track, slot, id, zone);
        rig.tick();
        rig.tick();
        assert_eq!(playing(&rig, slot), in_song(&rig, slot), "{name}");
        // And it does not come back.
        rig.play_for(Duration::from_millis(50));
        assert_eq!(playing(&rig, slot), in_song(&rig, slot), "{name}");
    }
}

#[test]
fn a_friend_removes_the_zone_in_my_hand() {
    let mut rig = Rig::new("Anna");
    let zones = [second(FILE, 0), second(FILE, 1)];
    let (_, slot, ids) = sampler(&mut rig, &zones);
    let held = Zone {
        pan: -1.,
        ..zones[0]
    };
    rig.hold_zone(ids[0], held).unwrap();
    rig.tick();
    rig.edit(|e| e.remove_zone(ids[0])).unwrap();
    rig.tick();
    assert_eq!(playing(&rig, slot), [(ids[1], zones[1])]);
    rig.hold_zone(ids[0], held).unwrap_err();
    rig.change_zone(ids[0], held).unwrap_err();
    // It comes back with undo, as it was.
    rig.undo(UndoScope::Edits).unwrap();
    rig.tick();
    assert_eq!(playing(&rig, slot), in_song(&rig, slot));
}

#[test]
fn nothing_is_held_where_nobody_hears_it() {
    let mut rig = Rig::new("Anna");
    let (_, slot, id, zone) = quiet_loop(&mut rig);
    rig.edit(|e| e.bypass_slot(slot, true)).unwrap();
    rig.tick();
    rig.hold_zone(id, loud_loop(zone)).unwrap();
    assert!(rig.sounds.slots.held_zones.of(slot).is_empty());
}

/// Run it with `--ignored --nocapture`. The times are for the thread of the window.
#[test]
#[ignore = "a measurement"]
fn what_a_step_of_the_hand_costs() {
    let minute = 60 * SECOND;
    let samples: Arc<[f32]> = (0..2 * minute).map(|i| (i as f32 * 0.01).sin()).collect();
    let sound = Sound {
        samples,
        sample_rate: SAMPLE_RATE,
        peaks: Arc::default(),
    };
    for count in [1, 128] {
        let mut rig = Rig::new("Anna");
        let zone = |i: u8| Zone {
            keys: (i, i),
            sustain: Some((SECOND, minute - SECOND)),
            crossfade: SECOND / 2,
            ..Zone::new(FILE, minute)
        };
        rig.sounds.files.insert(FILE, sound.clone());
        let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Pad", None));
        let slot = rig.insert_instrument(track.unwrap(), Instrument::Sampler);
        let slot = slot.unwrap();
        let ids: Vec<_> = (0..count)
            .map(|i| rig.add_zone(slot, zone(i)).unwrap())
            .collect();
        rig.until("the Sampler plays", |s| playing(s, slot).len() == ids.len());
        let mut times = Vec::new();
        let mut rest = Vec::new();
        for step in 0..200 {
            let sustain = Some((SECOND, minute - SECOND - step * 480));
            let held = Zone { sustain, ..zone(0) };
            let start = Instant::now();
            rig.hold_zone(ids[0], held).unwrap();
            rig.tick();
            times.push(start.elapsed());
            let start = Instant::now();
            rig.tick();
            rest.push(start.elapsed());
            rig.let_pass(TICK);
        }
        times.sort();
        rest.sort();
        println!(
            "{count} zones: a step {:?}, the slowest {:?}, a tick without one {:?}",
            times[100], times[199], rest[100]
        );
    }
}

/// A mouse lets go of Play, and a key does not. So a second press is an end, too.
#[test]
fn a_second_press_of_play_ends_the_sample_in_each_mode() {
    let mut rig = Rig::new("Anna");
    let (_, slot, id, _) = quiet_loop(&mut rig);
    let plays = |rig: &Rig| matches!(rig.core.preview, crate::sounds::Preview::Zone { .. });
    for mode in [0., 1.] {
        rig.turn_knobs(slot, &[(2040, Some(mode))]).unwrap();
        rig.tick();
        rig.preview_zone(id, true);
        assert!(plays(&rig), "{mode}");
        rig.preview_zone(id, true);
        assert!(!plays(&rig), "{mode}");
        rig.preview_zone(id, true);
        rig.preview_zone(id, false);
        assert_eq!(plays(&rig), mode == 1., "only Classic ends with the hand");
        rig.stop_sample(None);
    }
}

/// Before the thread listens to them, the window waits.
#[test]
fn many_samples_take_no_more_time_for_each_to_map_than_few() {
    let quickest = |count: u64| {
        let mut rig = Rig::new("Anna");
        let (_, slot, _) = sampler(&mut rig, &[second(FILE, 0)]);
        rig.edit(|e| {
            (0..count).try_for_each(|n| {
                let whole = Zone::new(FILE, 3 * SECOND);
                let zone = Zone {
                    start: n,
                    end: n + 300,
                    ..whole
                };
                e.add_zone(slot, zone).map(drop)
            })
        })
        .unwrap();
        let time = |_| {
            let begin = Instant::now();
            let search = rig.map_by_pitch(slot, None).unwrap();
            let time = begin.elapsed();
            drop(search);
            time
        };
        (0..8).map(time).min().unwrap()
    };
    // Sixteen times as many. Somebody else can need the computer meanwhile, so there is room.
    let [few, many] = [500, 8_000].map(quickest);
    assert!(many < 100 * few, "{few:?} and {many:?}");
}

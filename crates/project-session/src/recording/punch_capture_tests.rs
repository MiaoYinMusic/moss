//! Capture as Recording around Autopunch: a punch takes what is played in its range, and a
//! capture afterwards gets the rest.

use moss_midi_input::Message;
use moss_project_model::{Bpm, ControlKind, OverlappingMidi, TICKS_PER_QUARTER as BEAT};

use super::capture_tests::{
    BAR, arm_with_aliases, clip, events, four_bars, keys, nothing, off, on, send, sync,
    undo_and_redo, wait,
};
use super::*;
use crate::support::Rig;

const PEDAL: ControlKind = ControlKind::Controller(64);

fn tap(rig: &mut Rig, key: u8) {
    on(rig, key);
    wait(rig, 160);
    off(rig, key);
}

fn sing(rig: &mut Rig, mic: &mut OfflineInput, ms: u64) {
    let at = rig.host_time();
    let frames = rig.let_pass(Duration::from_millis(ms)).len() / 2;
    mic.feed(&vec![0.2; frames], at);
    rig.tick();
}

fn punched(range: (Ticks, Ticks), mode: OverlappingMidi) -> (Rig, TrackId) {
    let (mut rig, track) = keys();
    rig.set_overlapping_midi(mode);
    rig.set_punch(Some(range), true).unwrap();
    (rig, track)
}

/// The start, the end and the key of all that is heard.
fn music(rig: &Rig, track: TrackId) -> Vec<(Ticks, Ticks, u8)> {
    let notes = rig.project().performance(track).notes;
    notes.iter().map(|n| (n.start, n.end, n.key)).collect()
}

fn heard(rig: &Rig, track: TrackId) -> Vec<u8> {
    music(rig, track).into_iter().map(|n| n.2).collect()
}

fn here(rig: &Rig) -> Ticks {
    rig.playhead().round() as Ticks
}

/// The value of a controller for an attack at `tick`.
fn value_at(rig: &Rig, track: TrackId, kind: ControlKind, tick: Ticks) -> f32 {
    let controls = rig.project().performance(track).controls;
    let mut before = controls.iter().filter(|c| c.kind == kind && c.tick <= tick);
    before.next_back().map_or(0., |c| c.amount)
}

#[test]
fn without_record_the_punch_range_does_not_limit_a_capture() {
    let (mut rig, track) = punched((BAR, 2 * BAR), OverlappingMidi::Merge);
    rig.play();
    for key in [60, 61, 62] {
        wait(&mut rig, 1_840);
        tap(&mut rig, key);
    }
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 61, 62]);
    assert_eq!(clip(&rig, track).start, 0);
}

#[test]
fn a_punch_that_playback_never_reached_leaves_everything_to_a_capture() {
    for (is_playing, count_in) in [(true, 0), (false, 0), (false, 1)] {
        let (mut rig, track) = punched((2 * BAR, 3 * BAR), OverlappingMidi::Merge);
        rig.core.preferences.count_in_bars = count_in;
        if is_playing {
            rig.play();
            wait(&mut rig, 160);
            // R forgets what came before it, with Autopunch as without.
            tap(&mut rig, 60);
        }
        rig.record().unwrap();
        wait(&mut rig, u64::from(count_in) * 2_000 + 160);
        tap(&mut rig, 61);
        let refused = rig.capture_midi().unwrap_err().to_string();
        assert_eq!(refused, "Recording is on. Press R to end it.");
        rig.record().unwrap();
        assert!(heard(&rig, track).is_empty());
        rig.capture_midi().unwrap();
        assert_eq!(heard(&rig, track), [61]);
        nothing(&mut rig);
    }
}

#[test]
fn a_capture_gets_what_was_played_on_both_sides_of_a_punch() {
    for mode in OverlappingMidi::ALL {
        for has_old in [false, true] {
            let (mut rig, track) = match has_old {
                true => {
                    let (rig, track, ..) = four_bars();
                    (rig, track)
                }
                false => keys(),
            };
            rig.set_overlapping_midi(mode);
            rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
            rig.record().unwrap();
            wait(&mut rig, 800);
            tap(&mut rig, 60);
            wait(&mut rig, 1_840);
            tap(&mut rig, 61);
            wait(&mut rig, 1_840);
            tap(&mut rig, 62);
            assert!(rig.capture_midi().is_err());
            rig.record().unwrap();
            let punch = music(&rig, track);
            let new = |notes: &[(Ticks, Ticks, u8)]| -> Vec<_> {
                notes.iter().copied().filter(|n| n.2 >= 60).collect()
            };
            assert_eq!(new(&punch).len(), 1);

            let before = rig.project().clone();
            rig.capture_midi().unwrap();
            let all = music(&rig, track);
            let keys: Vec<_> = new(&all).iter().map(|n| n.2).collect();
            assert_eq!(keys, [60, 61, 62], "{mode:?}, {has_old}");
            assert!(all.contains(&new(&punch)[0]));
            for old in [40, 43].into_iter().filter(|_| has_old) {
                assert!(all.iter().any(|n| n.2 == old), "{mode:?}: {all:?}");
            }
            undo_and_redo(&mut rig, &before);
            nothing(&mut rig);
        }
    }
}

#[test]
fn a_key_held_over_an_edge_is_shared_between_the_punch_and_the_capture() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = punched((BAR, 2 * BAR), mode);
        rig.record().unwrap();
        wait(&mut rig, 1_000);
        let from = here(&rig);
        on(&mut rig, 60);
        wait(&mut rig, 2_000);
        off(&mut rig, 60);
        let to = here(&rig);
        wait(&mut rig, 500);
        on(&mut rig, 62);
        wait(&mut rig, 1_000);
        off(&mut rig, 62);
        rig.record().unwrap();
        rig.capture_midi().unwrap();
        let notes = rig.project().performance(track).notes;
        let of = |key| notes.iter().filter(move |n| n.key == key);
        assert_eq!(of(60).map(|n| n.start).min(), Some(from));
        assert_eq!(of(60).map(|n| n.end).max(), Some(to));
        assert_eq!(of(60).map(|n| n.end - n.start).sum::<Ticks>(), to - from);
        // The rest after the punch-out has no attack of its own.
        assert_eq!(of(62).count(), 1, "{mode:?}");
        assert_eq!(of(62).next().unwrap().end, 2 * BAR);
    }
}

#[test]
fn an_attack_a_little_before_the_range_is_only_in_the_punch() {
    for short in [false, true] {
        let (mut rig, track) = punched((BAR, 2 * BAR), OverlappingMidi::Merge);
        rig.record().unwrap();
        wait(&mut rig, 160);
        tap(&mut rig, 60);
        wait(&mut rig, 1_600);
        on(&mut rig, 61);
        wait(&mut rig, if short { 16 } else { 320 });
        off(&mut rig, 61);
        wait(&mut rig, 320);
        rig.record().unwrap();
        let punch = music(&rig, track);
        assert_eq!((punch.len(), punch[0].0), (1, BAR));
        rig.capture_midi().unwrap();
        assert_eq!(heard(&rig, track), [60, 61]);
        assert_eq!(music(&rig, track)[1], punch[0]);
    }
}

#[test]
fn a_pedal_held_through_a_punch_still_holds_what_is_captured_and_what_was_recorded() {
    for mode in OverlappingMidi::ALL {
        for has_old in [false, true] {
            let (mut rig, track) = keys();
            rig.set_overlapping_midi(mode);
            if has_old {
                rig.edit(|e| e.add_midi_clip(track, 0, 4 * BAR, "Old"))
                    .unwrap();
            }
            rig.set_punch(Some((BAR, 2 * BAR)), true).unwrap();
            rig.record().unwrap();
            wait(&mut rig, 800);
            rig.play_live(LiveEvent::Sustain(true));
            tap(&mut rig, 60);
            wait(&mut rig, 1_840);
            tap(&mut rig, 61);
            wait(&mut rig, 1_840);
            tap(&mut rig, 62);
            rig.play_live(LiveEvent::Sustain(false));
            wait(&mut rig, 160);
            tap(&mut rig, 63);
            rig.record().unwrap();
            rig.capture_midi().unwrap();
            let notes = music(&rig, track);
            assert_eq!(heard(&rig, track), [60, 61, 62, 63]);
            for (start, _, key) in notes {
                let expected = if key < 63 { 1. } else { 0. };
                let value = value_at(&rig, track, PEDAL, start);
                assert_eq!(value, expected, "{mode:?}, {has_old}, {key}");
            }
        }
    }
}

/// Of what is shorter than a tick that people see, the punch keeps nothing.
#[test]
fn a_movement_just_inside_the_range_is_kept_once() {
    // It ends between two blocks of 256 frames, of which 25 last 16 ticks. An end between two ticks
    // is rounded.
    let block = 256. * 16. / 25.;
    for blocks in [225, 222, 228] {
        for inside in [8, 15, 16, 17] {
            for mode in OverlappingMidi::ALL {
                for stops in [false, true] {
                    let end = f64::from(blocks) * block;
                    let left = end.floor() as Ticks - inside;
                    let (mut rig, track) = punched((left, left + BAR), mode);
                    rig.record().unwrap();
                    wait(&mut rig, 160);
                    tap(&mut rig, 60);
                    let passed = (rig.playhead() / block).round() as u32;
                    rig.advance(Duration::from_secs_f64(256. / 48_000.) * (blocks - passed));
                    assert!((rig.playhead() - end).abs() < 0.01, "{}", rig.playhead());
                    // One tick after the entry.
                    let ago = (end - (left + 1) as f64) / BEAT as f64 / 2.;
                    let ago = host_time_from_nanos((ago * 1e9) as u64);
                    let down = Message::Control {
                        controller: 64,
                        value: 127,
                    };
                    send(&rig, 1, rig.host_time() - ago, down);
                    match stops {
                        true => rig.stop(),
                        false => rig.record().unwrap(),
                    }
                    let about = format!("{} ticks, {mode:?}, {stops}", end - left as f64);
                    let is_kept = rig.project().clips_on(track).count() == 1;
                    rig.capture_midi().unwrap();
                    assert_eq!(heard(&rig, track), [60], "{about}");
                    let controls = rig.project().performance(track).controls;
                    let downs = controls.iter().filter(|c| c.kind == PEDAL && c.amount > 0.);
                    let downs: Vec<_> = downs.map(|c| c.tick).collect();
                    assert_eq!(downs, [left + 1], "{about}");
                    assert_eq!(is_kept, end.round() as Ticks - left >= 16, "{about}");
                }
            }
        }
    }
}

/// The log of a capture begins with what is played first, which can be long after R.
#[test]
fn a_movement_just_before_the_end_is_not_captured_again() {
    for (left, cycle) in [
        (BEAT / 2, None),
        // R in the range, and a pass in which nothing was played.
        (0, None),
        (0, Some((0, BEAT))),
    ] {
        for ago in [8, 15, 17] {
            for mode in OverlappingMidi::ALL {
                let (mut rig, track) = punched((left, 2 * BAR), mode);
                rig.set_cycle(cycle, cycle.is_some());
                rig.play();
                wait(&mut rig, 100);
                rig.record().unwrap();
                wait(&mut rig, 800);
                let ago = host_time_from_nanos(ago * 500_000_000 / BEAT as u64);
                let down = Message::Control {
                    controller: 64,
                    value: 127,
                };
                send(&rig, 1, rig.host_time() - ago, down);
                rig.record().unwrap();
                assert_eq!(rig.project().clips_on(track).count(), 1);
                nothing(&mut rig);
            }
        }
    }
}

/// The pass began where the cycle began then.
#[test]
fn a_cycle_that_moves_before_anything_is_played_leaves_the_punch_what_it_has() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = punched((0, 2 * BAR), mode);
        rig.set_cycle(Some((0, 2 * BEAT)), true);
        rig.record().unwrap();
        wait(&mut rig, 1_200);
        rig.set_cycle(Some((BEAT, 4 * BEAT)), true);
        wait(&mut rig, 80);
        tap(&mut rig, 60);
        assert!(here(&rig) < BEAT);
        rig.record().unwrap();
        assert_eq!(heard(&rig, track), [60], "{mode:?}");
        nothing(&mut rig);
    }
}

#[test]
fn the_grid_keeps_a_captured_note_out_of_what_the_punch_has_recorded() {
    for mode in OverlappingMidi::ALL {
        let left = BAR;
        let (mut rig, track) = punched((left, 2 * BAR + BEAT / 2), mode);
        rig.core.preferences.input_quantize = Some(BEAT);
        rig.record().unwrap();
        wait(&mut rig, 960);
        tap(&mut rig, 60);
        // An attack that the grid would put on the edge of the range, and one that it would
        // make longer than the time until there.
        wait(&mut rig, 704);
        let at = here(&rig);
        assert!((left - BEAT / 2..left - BEAT / 4).contains(&at));
        on(&mut rig, 61);
        wait(&mut rig, 48);
        off(&mut rig, 61);
        wait(&mut rig, 1_128);
        tap(&mut rig, 62);
        wait(&mut rig, 1_304);
        let behind = here(&rig);
        assert!((2 * BAR + BEAT / 2..2 * BAR + BEAT).contains(&behind));
        tap(&mut rig, 63);
        rig.record().unwrap();
        let punch = music(&rig, track);
        assert_eq!(punch.len(), 1);
        rig.capture_midi().unwrap();
        let all = music(&rig, track);
        assert_eq!(all.len(), 4, "{mode:?}: {all:?}");
        assert_eq!((all[0].0, all[0].2), (2 * BEAT, 60));
        assert_eq!((all[1].0, all[1].2), (at, 61));
        assert_eq!(all[2], punch[0]);
        assert_eq!((all[3].0, all[3].2), (2 * BAR + BEAT, 63));
        // The new regions fill their bars, but not the time that the punch has recorded.
        let regions = rig.project().clips_on(track);
        let mut regions: Vec<_> = regions.map(|c| (c.start, c.end())).collect();
        regions.sort_unstable();
        let right = 2 * BAR + BEAT / 2;
        assert_eq!(regions, [(0, left), (left, right), (right, 3 * BAR)]);
    }
}

#[test]
fn a_pedal_set_before_comes_with_the_first_note_on_the_grid() {
    for mode in OverlappingMidi::ALL {
        for captured in [false, true] {
            let (mut rig, track) = punched((BAR, 2 * BAR), mode);
            rig.core.preferences.input_quantize = Some(BEAT);
            rig.play_live(LiveEvent::Sustain(true));
            match captured {
                true => rig.play(),
                false => rig.record().unwrap(),
            }
            wait(&mut rig, 2_032);
            tap(&mut rig, 61);
            rig.play_live(LiveEvent::Sustain(false));
            wait(&mut rig, 320);
            rig.stop();
            if captured {
                rig.capture_midi().unwrap();
            }
            assert_eq!(music(&rig, track)[0].0, BAR);
            let value = value_at(&rig, track, PEDAL, BAR);
            assert_eq!(value, 1., "{mode:?}, {captured}");
        }
    }
}

#[test]
fn each_pass_of_the_cycle_is_shared_between_the_punch_and_the_capture() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = punched((BEAT, 2 * BEAT), mode);
        rig.set_cycle(Some((0, BAR)), true);
        rig.record().unwrap();
        for pass in 0..3 {
            wait(&mut rig, 160);
            tap(&mut rig, 60 + pass);
            wait(&mut rig, 340);
            tap(&mut rig, 70 + pass);
            wait(&mut rig, 500);
            tap(&mut rig, 80 + pass);
            wait(&mut rig, 520);
        }
        rig.stop();
        let expected: &[u8] = match mode {
            OverlappingMidi::Merge => &[70, 71, 72],
            OverlappingMidi::TakeFolder => &[72],
        };
        assert_eq!(heard(&rig, track), expected);
        rig.capture_midi().unwrap();
        let mut all = heard(&rig, track);
        all.sort_unstable();
        match mode {
            OverlappingMidi::Merge => {
                assert_eq!(all, [60, 61, 62, 70, 71, 72, 80, 81, 82]);
            }
            OverlappingMidi::TakeFolder => assert_eq!(all, [62, 72, 82]),
        }
        nothing(&mut rig);
    }
}

#[test]
fn a_punch_that_begins_with_the_cycle_takes_the_attack_before_the_jump() {
    let (mut rig, track) = punched((0, BEAT), OverlappingMidi::Merge);
    rig.set_cycle(Some((0, BAR)), true);
    rig.record().unwrap();
    wait(&mut rig, 1_000);
    tap(&mut rig, 60);
    wait(&mut rig, 780);
    on(&mut rig, 61);
    wait(&mut rig, 320);
    off(&mut rig, 61);
    wait(&mut rig, 1_000);
    tap(&mut rig, 62);
    rig.stop();
    assert_eq!(heard(&rig, track), [61]);
    let punch = music(&rig, track);
    assert_eq!(punch[0].0, 0);
    rig.capture_midi().unwrap();
    let all = music(&rig, track);
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(all[0], punch[0]);
}

#[test]
fn the_tempo_of_somebody_else_during_a_punch_moves_neither_part() {
    let (mut rig, track) = punched((BAR, 2 * BAR), OverlappingMidi::Merge);
    let mut other = Rig::new("Other");
    sync(&mut rig, &mut other);
    rig.record().unwrap();
    wait(&mut rig, 1_000);
    let mut at = vec![here(&rig)];
    tap(&mut rig, 60);
    wait(&mut rig, 1_240);
    let slow = Bpm::new(60.).unwrap();
    other.edit(|e| e.set_bpm(slow)).unwrap();
    sync(&mut rig, &mut other);
    assert_eq!(rig.project().bpm(), slow);
    wait(&mut rig, 160);
    at.push(here(&rig));
    tap(&mut rig, 61);
    while here(&rig) < 2 * BAR + BEAT {
        wait(&mut rig, 160);
    }
    at.push(here(&rig));
    tap(&mut rig, 62);
    rig.record().unwrap();
    rig.capture_midi().unwrap();
    let starts: Vec<_> = music(&rig, track).iter().map(|n| n.0).collect();
    assert_eq!(starts, at);
    assert_eq!(heard(&rig, track), [60, 61, 62]);
}

#[test]
fn a_punch_that_was_thrown_away_is_not_captured_either() {
    let (mut rig, track) = punched((BAR, 2 * BAR), OverlappingMidi::Merge);
    rig.record().unwrap();
    wait(&mut rig, 1_000);
    tap(&mut rig, 60);
    wait(&mut rig, 1_240);
    tap(&mut rig, 61);
    rig.cancel_recording();
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
}

#[test]
fn a_new_region_ends_at_the_range_also_if_the_punch_was_thrown_away() {
    for mode in OverlappingMidi::ALL {
        let (mut rig, track) = punched((2 * BEAT, 3 * BEAT), mode);
        rig.record().unwrap();
        wait(&mut rig, 160);
        tap(&mut rig, 60);
        wait(&mut rig, 800);
        tap(&mut rig, 61);
        rig.cancel_recording();
        rig.capture_midi().unwrap();
        assert_eq!(heard(&rig, track), [60]);
        assert_eq!(clip(&rig, track).end(), 2 * BEAT, "{mode:?}");
    }
}

#[test]
fn a_microphone_in_the_same_punch_leaves_the_rest_of_the_keys_to_a_capture() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let mut mic = rig.use_offline_input(1);
    rig.arm_track(voice, true);
    rig.arm_track(track, true);
    rig.record().unwrap();
    sing(&mut rig, &mut mic, 160);
    for key in [60, 61, 62] {
        on(&mut rig, key);
        sing(&mut rig, &mut mic, 160);
        off(&mut rig, key);
        sing(&mut rig, &mut mic, 340);
    }
    rig.record().unwrap();
    let error = rig.capture_midi().unwrap_err().to_string();
    assert!(error.contains("still being written"), "{error}");
    sing(&mut rig, &mut mic, 160);
    rig.until("the punch lands", |s| !s.has_pending_recording());
    assert_eq!(heard(&rig, track), [61]);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 61, 62]);
    assert_eq!(rig.project().clips_on(voice).count(), 1);
}

#[test]
fn what_is_played_while_only_a_microphone_punches_in_is_left_to_a_capture() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let mut mic = rig.use_offline_input(1);
    rig.arm_track(voice, true);
    rig.select_track(Some(voice));
    rig.record().unwrap();
    sing(&mut rig, &mut mic, 160);
    rig.select_track(Some(track));
    for key in [60, 61, 62] {
        on(&mut rig, key);
        sing(&mut rig, &mut mic, 160);
        off(&mut rig, key);
        sing(&mut rig, &mut mic, 340);
    }
    rig.record().unwrap();
    sing(&mut rig, &mut mic, 160);
    rig.until("the punch lands", |s| !s.has_pending_recording());
    assert!(heard(&rig, track).is_empty());
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 61, 62]);
}

#[test]
fn a_recording_that_never_left_the_range_leaves_nothing_to_capture() {
    for stops in [false, true] {
        let (mut rig, track) = punched((0, BAR), OverlappingMidi::TakeFolder);
        rig.record().unwrap();
        wait(&mut rig, 160);
        tap(&mut rig, 60);
        wait(&mut rig, 160);
        match stops {
            true => rig.stop(),
            false => rig.record().unwrap(),
        }
        assert_eq!(heard(&rig, track), [60]);
        nothing(&mut rig);
        assert!(clip(&rig, track).chosen.is_none());
    }
}

#[test]
fn every_part_of_a_capture_gives_an_alias_notes_of_its_own() {
    let (mut rig, first) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    rig.edit(|e| e.add_midi_clip(first, BAR, BAR, "")).unwrap();
    let other = arm_with_aliases(&mut rig, first);
    rig.record().unwrap();
    wait(&mut rig, 160);
    tap(&mut rig, 60);
    wait(&mut rig, 1_000);
    rig.record().unwrap();
    wait(&mut rig, 1_000);
    tap(&mut rig, 61);
    rig.capture_midi().unwrap();
    let sources = [first, other].map(|track| {
        assert_eq!(heard(&rig, track), [60, 61]);
        let mut clips = rig.project().clips_on(track);
        clips.find(|c| c.start == BAR).unwrap().source
    });
    assert_ne!(sources[0], sources[1]);
}

#[test]
fn all_parts_of_a_capture_go_to_one_new_track_if_the_old_one_is_gone() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    rig.record().unwrap();
    wait(&mut rig, 160);
    tap(&mut rig, 60);
    wait(&mut rig, 1_000);
    tap(&mut rig, 62);
    rig.record().unwrap();
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    rig.tick();
    rig.capture_midi().unwrap();
    let tracks = rig.project().tracks_in_order();
    let [new] = tracks.as_slice() else {
        panic!("{tracks:?}")
    };
    assert_eq!(heard(&rig, new.id), [60, 62]);
}

#[test]
fn a_key_still_in_the_queue_when_the_punch_is_thrown_away_is_captured() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    let key = 60;
    rig.record().unwrap();
    wait(&mut rig, 160);
    send(
        &rig,
        1,
        rig.host_time(),
        Message::NoteOn { key, velocity: 90 },
    );
    rig.let_pass(Duration::from_millis(160));
    send(
        &rig,
        1,
        rig.host_time(),
        Message::NoteOff { key, velocity: 0 },
    );
    rig.let_pass(Duration::from_millis(16));
    rig.cancel_recording();
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60]);
}

#[test]
fn what_is_played_in_the_range_after_the_room_has_stepped_back_is_captured() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    rig.record().unwrap();
    wait(&mut rig, 160);
    tap(&mut rig, 60);
    wait(&mut rig, 560);
    rig.record().unwrap();
    rig.core.correct_playback(BEAT);
    wait(&mut rig, 160);
    let at = here(&rig);
    tap(&mut rig, 61);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 61]);
    assert_eq!(music(&rig, track)[1].0, at);
}

#[test]
fn a_step_back_of_the_room_does_not_bring_the_punch_into_a_capture() {
    for plays in [false, true] {
        let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
        rig.core.preferences.input_quantize = Some(BEAT);
        rig.play_live(LiveEvent::Sustain(true));
        rig.record().unwrap();
        wait(&mut rig, 640);
        tap(&mut rig, 60);
        wait(&mut rig, 400);
        rig.record().unwrap();
        let punch = music(&rig, track);
        rig.core.correct_playback(0);
        wait(&mut rig, 160);
        if plays {
            tap(&mut rig, 61);
            rig.capture_midi().unwrap();
            let all = music(&rig, track);
            assert_eq!((all[0].0, all[0].2), (0, 61));
            assert_eq!(all[1..], punch);
            assert_eq!(value_at(&rig, track, PEDAL, 0), 1.);
        } else {
            nothing(&mut rig);
            assert_eq!(music(&rig, track), punch);
        }
    }
}

#[test]
fn another_cycle_after_the_recording_does_not_change_what_the_punch_has_taken() {
    let (mut rig, track) = punched((BEAT, 4 * BEAT), OverlappingMidi::Merge);
    rig.set_cycle(Some((0, 8 * BEAT)), true);
    rig.record().unwrap();
    wait(&mut rig, 1_500);
    tap(&mut rig, 60);
    wait(&mut rig, 600);
    rig.record().unwrap();
    let punch = music(&rig, track);
    assert_eq!(punch.len(), 1);
    rig.set_cycle(Some((0, 2 * BEAT)), true);
    wait(&mut rig, 160);
    rig.core.correct_playback(BEAT / 2);
    wait(&mut rig, 160);
    nothing(&mut rig);
    assert_eq!(music(&rig, track), punch);
}

#[test]
fn a_capture_has_what_came_before_the_entry_that_was_planned_at_r() {
    let (mut rig, track) = punched((BEAT, 3 * BEAT), OverlappingMidi::Merge);
    rig.set_cycle(Some((2 * BEAT, 6 * BEAT)), true);
    rig.play();
    wait(&mut rig, 1_600);
    assert!((5 * BEAT..6 * BEAT).contains(&here(&rig)));
    rig.record().unwrap();
    // It was to begin with the cycle, and now playback gets there earlier.
    rig.set_cycle(Some((0, 6 * BEAT)), true);
    wait(&mut rig, 400 + 640);
    tap(&mut rig, 60);
    wait(&mut rig, 340);
    tap(&mut rig, 61);
    wait(&mut rig, 500);
    rig.record().unwrap();
    assert_eq!(heard(&rig, track), [61]);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [60, 61]);
}

#[test]
fn the_next_punch_forgets_what_the_last_one_has_left() {
    let (mut rig, track) = punched((BEAT, 2 * BEAT), OverlappingMidi::Merge);
    rig.play();
    for (key, step) in (60..).zip([0, 1, 0, 1, 0]) {
        // Two ranges, one after the other.
        if key == 62 {
            rig.set_punch(Some((3 * BEAT, BAR)), true).unwrap();
        }
        if step == 1 {
            wait(&mut rig, 80);
            rig.record().unwrap();
            wait(&mut rig, 80);
        } else {
            wait(&mut rig, 160);
        }
        tap(&mut rig, key);
        wait(&mut rig, 180);
        if step == 1 {
            rig.record().unwrap();
        }
    }
    assert_eq!(heard(&rig, track), [61, 63]);
    rig.capture_midi().unwrap();
    assert_eq!(heard(&rig, track), [61, 63, 64]);
}

#[test]
fn a_reset_message_lets_go_of_the_keys_in_the_punch_and_in_the_capture() {
    let (mut rig, track) = punched((BAR, 2 * BAR), OverlappingMidi::Merge);
    let message = |key| Message::NoteOn { key, velocity: 90 };
    let all_off = Message::Control {
        controller: 123,
        value: 0,
    };
    rig.record().unwrap();
    let mut ends = Vec::new();
    for key in [60, 61] {
        wait(&mut rig, 1_000);
        send(&rig, 1, rig.host_time(), message(key));
        wait(&mut rig, 160);
        send(&rig, 1, rig.host_time(), all_off);
        ends.push(here(&rig));
        wait(&mut rig, 1_000);
    }
    rig.record().unwrap();
    rig.capture_midi().unwrap();
    let notes = music(&rig, track);
    assert_eq!(notes.iter().map(|n| n.1).collect::<Vec<_>>(), ends);
    let mut regions = rig.project().clips_on(track);
    assert!(regions.all(|c| events(rig.project(), c.source).1.is_empty()));
}

/// What must be heard of a key that was down from `a` to `b`, in ticks since Play as if the cycle
/// went straight on. `taken` is what the punch has recorded of that time.
fn parts(
    a: Ticks,
    b: Ticks,
    recorded_from: Ticks,
    taken: &[(Ticks, Ticks)],
) -> Vec<(Ticks, Ticks)> {
    let mut parts = Vec::new();
    let mut captured = (a >= recorded_from).then_some((a, b));
    for &(left, right) in taken {
        let early = left - BEAT / 4;
        // At the end of the cycle an attack can also be early for the next part.
        if captured.is_some() && a >= early && a < right {
            let from = a.max(left);
            parts.push((from, b.max(from + (b - a).min(BEAT / 4)).min(right)));
            captured = None;
        } else if a < left && left < b {
            parts.push((left, b.min(right)));
            captured = captured.map(|(from, to)| (from, to.min(left)));
        }
    }
    parts.extend(captured);
    parts
}

fn one_per_key(mut notes: Vec<(Ticks, Ticks, u8)>) -> Vec<(Ticks, Ticks, u8)> {
    notes.sort_unstable();
    let mut heard: Vec<(Ticks, Ticks, u8)> = Vec::new();
    for note in notes {
        match heard.iter_mut().rfind(|n| n.2 == note.2) {
            Some(last) if last.0 == note.0 => last.1 = note.1,
            Some(last) => {
                last.1 = last.1.min(note.0);
                heard.push(note);
            }
            None => heard.push(note),
        }
    }
    heard.sort_unstable();
    heard
}

fn random(seed: u64) {
    let mut state = seed;
    let mut draw = |n: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 32) % n
    };
    let half = BEAT / 2;
    let beats = 2 + draw(4) as Ticks;
    let cycle = (draw(2) == 0).then_some((0, beats * BEAT));
    let left = draw(2 * beats as u64) as Ticks * half;
    let range = (left, left + (1 + draw(6) as Ticks) * half);
    let mode = match cycle {
        None => OverlappingMidi::ALL[draw(2) as usize],
        Some(_) => OverlappingMidi::Merge,
    };
    let (mut rig, track) = punched(range, mode);
    rig.set_cycle(cycle, cycle.is_some());
    let end = cycle.map_or(Ticks::MAX / 2, |c| c.1);
    let here = |rig: &Rig| {
        let (tick, pass) = rig.core.engine.playhead_and_pass();
        Ticks::from(pass) * end * Ticks::from(cycle.is_some()) + tick.round() as Ticks
    };
    let count = 10 + draw(20);
    let (begin, stop) = (draw(count / 2), draw(count));
    let mut recorded = None;
    let mut keys: Vec<(Ticks, Option<Ticks>)> = Vec::new();
    let mut pedal = vec![(0, 0.)];
    if begin > 0 {
        rig.play();
    }
    for step in 0..count {
        if step == begin {
            // R begins in the tick that is heard, the rest is rounded.
            let here = rig.playhead().floor() - rig.playhead().round() + here(&rig) as f64;
            let from = if step == 0 { 0 } else { here as Ticks };
            if rig.record().is_ok() {
                recorded = Some((from, Ticks::MAX));
            } else if step == 0 {
                rig.play();
            }
        } else if step == stop && rig.transport().recording {
            recorded.as_mut().unwrap().1 = here(&rig);
            rig.record().unwrap();
        }
        wait(&mut rig, 16 * (1 + draw(30)));
        // An early downbeat is a matter of its own, and so is the very moment of the jump.
        while (here(&rig) % end + BEAT / 4) / BAR > here(&rig) % end / BAR || here(&rig) % end == 0
        {
            wait(&mut rig, 16);
        }
        let at = here(&rig);
        let down = keys.iter().enumerate().filter(|(_, k)| k.1.is_none());
        let down: Vec<_> = down.map(|(i, _)| i).collect();
        match draw(8) {
            0..=3 => {
                on(&mut rig, 30 + keys.len() as u8);
                keys.push((at, None));
            }
            4..=6 if !down.is_empty() => {
                let i = down[draw(down.len() as u64) as usize];
                off(&mut rig, 30 + i as u8);
                keys[i].1 = Some(at);
            }
            _ => {
                let is_down = draw(2) == 0;
                rig.play_live(LiveEvent::Sustain(is_down));
                pedal.push((at, f32::from(u8::from(is_down))));
            }
        }
        wait(&mut rig, 16);
    }
    let now = here(&rig);
    rig.stop();
    let (from, to) = recorded.unwrap_or((0, 0));
    let to = to.min(now);
    let passes = cycle.map_or(0, |_| now / end);
    let taken = (0..=passes).map(|pass| {
        let start = pass * end;
        (from.max(start + range.0), to.min(start + range.1.min(end)))
    });
    let taken: Vec<_> = taken.filter(|(left, right)| left < right).collect();
    let mut expected = Vec::new();
    for (key, &(a, b)) in (30..).zip(&keys) {
        let b = b.unwrap_or(now);
        for (start, stop) in parts(a, b, from, &taken) {
            let zero = start / end * end;
            expected.push((start - zero, (stop - zero).min(end), key));
        }
    }
    let expected = one_per_key(expected);
    let punch = music(&rig, track);
    let _ = rig.capture_midi();
    let mut all = music(&rig, track);
    all.sort_unstable();
    let about = format!("{mode:?} {range:?} {cycle:?} {recorded:?} {pedal:?} {punch:?}");
    assert_eq!(all, expected, "{about}");
    for (start, _, key) in all.into_iter().filter(|_| cycle.is_none()) {
        let last = pedal.iter().rfind(|(tick, _)| *tick <= start).unwrap();
        let held = value_at(&rig, track, PEDAL, start);
        assert_eq!(held, last.1, "at {start} for {key}: {about}");
    }
}

#[test]
fn random_punches_and_captures_share_all_that_was_played() {
    let number = |name, default: u64| std::env::var(name).map_or(default, |s| s.parse().unwrap());
    let first = number("MOSS_SEEDS_FROM", 1);
    let seeds = first..first + number("MOSS_CAPTURE_SEEDS", 48);
    let failed: Vec<_> = seeds
        .filter(|&seed| std::panic::catch_unwind(|| random(seed)).is_err())
        .collect();
    assert!(failed.is_empty(), "seeds {failed:?}");
}

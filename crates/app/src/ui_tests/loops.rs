//! Looping a region at its edge, and pasting regions one after the other.

use gpui::{App, Window};
use moss_project_model::{Bpm, Clip, FileHash, Loop, MAX_TIME, NewRecording};

use super::*;
use crate::macos::LOOP_POINTER;
use crate::timeline::Gesture;

/// The first row.
const TRACK: TrackId = TrackId::from_raw(1);

/// A region of one bar at the second bar, with nothing else on its track.
fn beat(r: &mut Rig, length: Ticks) -> ClipId {
    let others = r.project(|p| p.clips_on(TRACK).map(|c| c.id).collect::<Vec<_>>());
    let beat = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.delete_clips(&others)?;
            e.add_midi_clip(TRACK, BAR, length, "Beat")
        })
        .unwrap()
    });
    r.cx.run_until_parked();
    beat
}

/// Just left of a time on the first track, at a part of its height.
fn edge(r: &mut Rig, tick: Ticks, part: f32) -> Point<Pixels> {
    let height = r.timeline(|t| t.viewport.track_height());
    r.at(tick, 0) + point(px(-3.), px(height * part - 40.))
}

/// The pointer says what a drag from here does.
fn hover(r: &mut Rig, at: Point<Pixels>) -> Option<gpui::CursorStyle> {
    r.cx.simulate_mouse_move(at, None, Modifiers::default());
    r.timeline(|t| t.cursor)
}

fn starts(r: &mut Rig) -> Vec<Ticks> {
    let mut starts: Vec<_> = r.project(|p| p.clips_on(TRACK).map(|c| c.start).collect());
    starts.sort_unstable();
    starts
}

fn looped(r: &mut Rig, id: ClipId) -> (Loop, Ticks) {
    r.project(|p| p.clip(id).map(|c| (c.looped, c.repeats_until)).unwrap())
}

/// How the menu of these regions names what ⌘J does.
fn join_entry(r: &mut Rig, ids: &[ClipId]) -> String {
    r.document
        .update(r.cx, |w, cx| w.select(None, ids.to_vec(), cx));
    let labels = r.labels(Popup::Region);
    let mut joins = labels.into_iter().filter(|label| label.starts_with("Join"));
    let label = joins.next().unwrap();
    assert_eq!(joins.next(), None);
    label
}

fn can_join(r: &mut Rig) -> bool {
    r.frames();
    r.cx.update(|window, cx| window.is_action_available(&crate::commands::Join, cx))
}

fn set_loop(r: &mut Rig, id: ClipId, looped: Loop) {
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.loop_clips(&[id], looped)).unwrap();
    });
}

const LOOPS: &str = "Join Loops into One Region";

#[gpui::test]
fn the_menu_joins_the_loops_of_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let next = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_midi_clip(TRACK, 5 * BAR, BAR, "Next"))
            .unwrap()
    });
    assert_eq!(join_entry(&mut r, &[id]), "Join Regions");
    set_loop(&mut r, id, Loop::UntilNext);
    assert_eq!(join_entry(&mut r, &[id]), LOOPS);
    // Loop is on, but ends before anything repeats.
    set_loop(&mut r, next, Loop::Until(6 * BAR));
    assert_eq!(join_entry(&mut r, &[next]), "Join Regions");
    set_loop(&mut r, next, Loop::Until(7 * BAR));
    assert_eq!(join_entry(&mut r, &[id, next]), "Join Regions", "one track");
    let elsewhere = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let track = e.add_track(TrackKind::Instrument, "Other", None)?;
            e.add_midi_clip(track, 0, BAR, "Elsewhere")
        })
        .unwrap()
    });
    assert_eq!(join_entry(&mut r, &[id, elsewhere]), "Join Regions");
    set_loop(&mut r, elsewhere, Loop::Until(2 * BAR));
    assert_eq!(join_entry(&mut r, &[id, elsewhere]), "Join Regions");
    assert!(r.labels(Popup::Edit).iter().any(|l| l == "Join Regions"));

    let at = r.at(BAR * 3 / 2, 0);
    r.right_click(at);
    r.click_widget("Join Regions");
    let [joined, _] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_eq!(looped(&mut r, joined), (Loop::Off, 5 * BAR));
    assert_eq!(starts(&mut r), [BAR, 5 * BAR]);
    r.press("cmd-z", false);
    assert_eq!(looped(&mut r, id), (Loop::UntilNext, 5 * BAR));

    // The key does the same, and nothing for a region that stands alone.
    join_entry(&mut r, &[id]);
    r.frames();
    r.press("cmd-j", false);
    let joined = r.selected()[0];
    assert_eq!(looped(&mut r, joined), (Loop::Off, 5 * BAR));
    assert!(!can_join(&mut r));
}

#[gpui::test]
fn the_menu_joins_the_loops_of_a_recording(cx: &mut TestAppContext) {
    let (mut r, drums) = audio::drums(cx);
    let (track, start) = r.clip(drums);
    assert_eq!(join_entry(&mut r, &[drums]), "Join Regions");
    let end = r.project(|p| p.clip(drums).unwrap().end()) + BAR;
    set_loop(&mut r, drums, Loop::Until(end));
    assert_eq!(join_entry(&mut r, &[drums]), LOOPS);
    assert!(can_join(&mut r));
    let packs = |window: &mut Window, cx: &mut App| {
        window.is_action_available(&crate::commands::PackTakes, cx)
    };
    assert!(!r.cx.update(packs), "a take folder needs two");
    let at = r.at(start + BAR / 4, 0);
    r.right_click(at);
    r.click_widget(LOOPS);
    takes::finish_join(&mut r);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_ne!(joined, drums);
    assert_eq!(r.clip(joined), (track, start));
    assert_eq!(looped(&mut r, joined), (Loop::Off, end));
}

#[gpui::test]
fn the_upper_half_of_the_right_edge_loops_and_the_lower_half_trims(cx: &mut TestAppContext) {
    use gpui::CursorStyle::{OpenHand, ResizeLeftRight};
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    for (part, cursor) in [
        (0.1, LOOP_POINTER),
        (0.45, LOOP_POINTER),
        (0.55, ResizeLeftRight),
        (0.9, ResizeLeftRight),
    ] {
        let at = edge(&mut r, 2 * BAR, part);
        assert_eq!(hover(&mut r, at), Some(cursor), "{part}");
    }
    let middle = edge(&mut r, BAR * 3 / 2, 0.45);
    assert_eq!(hover(&mut r, middle), Some(OpenHand));

    let (from, to) = (edge(&mut r, 2 * BAR, 0.45), edge(&mut r, 5 * BAR, 0.45));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Until(5 * BAR), 5 * BAR));
    assert_eq!(starts(&mut r), [BAR], "one region that repeats");
    // The whole edge of the last repeat changes how often it repeats.
    for part in [0.1, 0.45, 0.9] {
        let at = edge(&mut r, 5 * BAR, part);
        assert_eq!(hover(&mut r, at), Some(LOOP_POINTER), "{part}");
    }
    let (from, to) = (edge(&mut r, 5 * BAR, 0.45), edge(&mut r, BAR * 3 / 2, 0.45));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Off, 2 * BAR));
    r.press("cmd-z", false);
    r.press("cmd-z", false);
    assert_eq!(looped(&mut r, id), (Loop::Off, 2 * BAR));
    assert!(
        r.project(|p| p.clip(id).is_some()),
        "one step for each drag"
    );
}

#[gpui::test]
fn a_loop_stops_at_the_next_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_midi_clip(TRACK, 4 * BAR, BAR, "Fill"));
    });
    r.cx.run_until_parked();
    let (from, to) = (edge(&mut r, 2 * BAR, 0.3), edge(&mut r, 6 * BAR, 0.3));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Until(4 * BAR), 4 * BAR));
    // There is no room behind a region that another one covers in part.
    r.press("cmd-z", false);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_midi_clip(TRACK, 3 * BAR / 2, BAR / 4, "Fill"));
    });
    r.cx.run_until_parked();
    let (from, to) = (edge(&mut r, 2 * BAR, 0.3), edge(&mut r, 3 * BAR, 0.3));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Off, 2 * BAR));
}

#[gpui::test]
fn a_loop_snaps_to_whole_passes_that_are_not_on_the_grid(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let length = BAR - 100 * T;
    let id = beat(&mut r, length);
    let (from, to) = (
        edge(&mut r, BAR + length, 0.3),
        edge(&mut r, BAR + 3 * length, 0.3),
    );
    r.drag(from, to);
    let end = BAR + 3 * length;
    assert_eq!(looped(&mut r, id), (Loop::Until(end), end));
    // Only from the end of the last pass.
    let first = edge(&mut r, BAR + length, 0.1);
    assert_ne!(hover(&mut r, first), Some(LOOP_POINTER));
    // Away from them, it snaps to the grid.
    let (from, to) = (edge(&mut r, end, 0.3), edge(&mut r, 5 * BAR / 2, 0.3));
    r.drag(from, to);
    let until = looped(&mut r, id).1;
    assert_eq!(until % (BAR / 4), 0, "{until}");
}

#[gpui::test]
fn the_selected_regions_loop_together(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let other = r.document.update(r.cx, |w, cx| {
        let other = w.edit(cx, |e| {
            let track = e.add_track(TrackKind::Instrument, "Shaker", Some(TRACK))?;
            e.add_midi_clip(track, BAR, 3 * BAR / 2, "Shaker")
        });
        w.select(Some(TRACK), vec![id, other.unwrap()], cx);
        other.unwrap()
    });
    r.cx.run_until_parked();
    let (from, to) = (edge(&mut r, 2 * BAR, 0.3), edge(&mut r, 4 * BAR, 0.3));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Until(4 * BAR), 4 * BAR));
    assert_eq!(looped(&mut r, other), (Loop::Until(4 * BAR), 4 * BAR));
    r.press("cmd-z", false);
    let after = [id, other].map(|id| looped(&mut r, id).0);
    assert_eq!(after, [Loop::Off; 2], "one step for both");

    // One that loops to another time keeps doing so.
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.loop_clips(&[other], Loop::Until(6 * BAR)));
    });
    r.cx.run_until_parked();
    let (from, to) = (edge(&mut r, 2 * BAR, 0.3), edge(&mut r, 4 * BAR, 0.3));
    r.drag(from, to);
    assert_eq!(looped(&mut r, id), (Loop::Until(4 * BAR), 4 * BAR));
    assert_eq!(looped(&mut r, other), (Loop::Until(6 * BAR), 6 * BAR));
}

#[gpui::test]
fn pasting_again_continues_after_what_was_pasted(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let at = edge(&mut r, BAR * 3 / 2, 0.5);
    r.click(at);
    assert_eq!(r.selected(), [id]);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(3 * BAR);
    r.click(strip);
    for _ in 0..3 {
        r.press("cmd-v", false);
    }
    assert_eq!(starts(&mut r), [BAR, 3 * BAR, 4 * BAR, 5 * BAR]);
    assert_eq!(r.playhead(), (6 * BAR) as f64, "it waits for the next one");
    // The playhead goes back and forward with them.
    r.press("cmd-z", false);
    assert_eq!(r.playhead(), (5 * BAR) as f64);
    r.press("cmd-z", false);
    assert_eq!(r.playhead(), (4 * BAR) as f64);
    r.press("cmd-shift-z", false);
    assert_eq!(r.playhead(), (5 * BAR) as f64);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 3 * BAR, 4 * BAR, 5 * BAR]);
    // Not if the user has moved it.
    let strip = r.in_seek_strip(2 * BAR);
    r.click(strip);
    r.press("cmd-z", false);
    assert_eq!(r.playhead(), (2 * BAR) as f64);
    r.press("cmd-shift-z", false);
    // Inside of a copy, the next one goes behind it.
    let strip = r.in_seek_strip(11 * BAR / 2);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r).last(), Some(&(6 * BAR)));
    r.press("cmd-z", false);
    // Elsewhere, the playhead still says where.
    let strip = r.in_seek_strip(8 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r).last(), Some(&(8 * BAR)));
}

#[gpui::test]
fn undo_and_redo_of_a_deletion_leave_the_playhead_after_the_paste(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let at = edge(&mut r, 3 * BAR / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(4 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 4 * BAR]);
    assert_eq!(r.playhead(), (5 * BAR) as f64);

    r.press("backspace", false);
    assert_eq!(starts(&mut r), [BAR]);
    r.press("cmd-z", false);
    assert_eq!(starts(&mut r), [BAR, 4 * BAR]);
    assert_eq!(r.playhead(), (5 * BAR) as f64);
    r.press("cmd-shift-z", false);
    assert_eq!(starts(&mut r), [BAR]);
    assert_eq!(r.playhead(), (5 * BAR) as f64);

    r.press("cmd-z", false);
    r.press("cmd-z", false);
    assert_eq!(starts(&mut r), [BAR]);
    assert_eq!(r.playhead(), (4 * BAR) as f64);
}

#[gpui::test]
fn undo_and_redo_follow_a_paste_after_another_copy(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let at = edge(&mut r, 3 * BAR / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(4 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 4 * BAR]);
    assert_eq!(r.playhead(), (5 * BAR) as f64);

    r.press("cmd-c", false);
    r.press("cmd-z", false);
    assert_eq!(starts(&mut r), [BAR]);
    assert_eq!(r.playhead(), (4 * BAR) as f64);
    r.press("cmd-shift-z", false);
    assert_eq!(starts(&mut r), [BAR, 4 * BAR]);
    assert_eq!(r.playhead(), (5 * BAR) as f64);
}

#[gpui::test]
fn pasting_during_playback_overlaps_nothing_and_playback_goes_on(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let at = edge(&mut r, BAR * 3 / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    if r.is_cycling() {
        r.press("c", false);
    }
    let strip = r.in_seek_strip(3 * BAR);
    r.click(strip);
    r.press("space", false);
    r.advance(100);
    assert!(r.is_playing());
    r.press("cmd-v", false);
    r.advance(100);
    let before = r.playhead();
    r.press("cmd-v", false);
    r.press("cmd-v", false);
    assert_eq!(r.playhead(), before);
    let found = starts(&mut r);
    assert!(found[1] >= 3 * BAR, "{found:?}");
    let first = found[1];
    assert_eq!(found[1..], [first, first + BAR, first + 2 * BAR]);
    // Somebody else moves the second one a little. The next one follows it.
    let second = r.project(|p| {
        let mut clips = p.clips_on(TRACK);
        clips.find(|c| c.start == first + BAR).unwrap().id
    });
    r.document.update(r.cx, |w, cx| {
        let target = ClipTarget {
            clip: second,
            track: TRACK,
            start: first + 4 * BAR,
        };
        w.edit(cx, |e| e.move_clips(&[target]));
    });
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r)[2], first + BAR, "the gap that is there now");

    r.press("space", false);
    assert!(!r.is_playing());
    let end = first + 2 * BAR;
    r.timeline.update(r.cx, |t, cx| t.go_to(end, cx));
    r.press("cmd-z", false);
    assert_eq!(starts(&mut r)[2], first + 2 * BAR);
    assert_eq!(r.playhead(), end as f64, "the paste did not move it");
}

#[gpui::test]
fn paste_uses_the_transport_before_the_timeline_refreshes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let at = edge(&mut r, 3 * BAR / 2, 0.5);
    r.click(at);
    assert_eq!(r.selected(), [id]);
    r.press("cmd-c", false);

    let at = 4 * BAR;
    r.cx.update(|_, cx| {
        r.document.update(cx, |w, cx| {
            w.with_session(cx, |s| s.play_from(at));
        });
        r.timeline.update(cx, Timeline::paste);
    });
    assert_eq!(starts(&mut r), [BAR, at]);
    assert_eq!(r.playhead(), at as f64);

    r.cx.update(|_, cx| {
        r.document.update(cx, |w, cx| {
            w.with_session(cx, Session::stop);
        });
        r.timeline.update(cx, Timeline::paste);
    });
    assert_eq!(starts(&mut r), [BAR, at, at + BAR]);
    let end = at + 2 * BAR;
    assert_eq!(r.playhead(), end as f64);

    r.cx.update(|_, cx| {
        let before = r.document.update(cx, |w, cx| {
            w.with_session(cx, |s| s.play_from(end));
            let before = w.session().editor().history_len();
            w.undo(cx);
            before
        });
        r.timeline.update(cx, |t, cx| t.follow_history(before, cx));
    });
    assert_eq!(starts(&mut r), [BAR, at]);
    assert_eq!(r.playhead(), end as f64);
}

#[gpui::test]
fn a_loop_without_an_end_is_pasted_in_a_row_too(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let at = edge(&mut r, BAR * 3 / 2, 0.5);
    r.click(at);
    r.press("ctrl-l", false);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(3 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 3 * BAR, 4 * BAR]);
    let overlaps = r.project(|p| {
        let mut clips: Vec<&Clip> = p.clips_on(TRACK).collect();
        clips.sort_by_key(|c| c.start);
        clips.windows(2).any(|c| c[0].repeats_until > c[1].start)
    });
    assert!(!overlaps);
}

#[gpui::test]
fn the_pointer_stays_the_same_while_it_loops_and_changes_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let at = edge(&mut r, 2 * BAR, 0.3);
    assert_eq!(hover(&mut r, at), Some(LOOP_POINTER));
    let to = edge(&mut r, 3 * BAR, 0.3);
    r.drag_moves(at, to, Modifiers::default());
    let dragged = r.timeline(|t| match t.gesture {
        Some(Gesture::Region(drag)) => Some(drag.cursor()),
        _ => None,
    });
    assert_eq!(dragged, Some(LOOP_POINTER));
    r.press("escape", false);
    assert_eq!(looped(&mut r, id).0, Loop::Off);
    assert_ne!(hover(&mut r, to), Some(LOOP_POINTER));
    assert_eq!(hover(&mut r, at), Some(LOOP_POINTER));
    // The region leaves, and the pointer stays where it is.
    r.scroll(at, point(px(-60.), px(0.)), Modifiers::default());
    r.cx.run_until_parked();
    assert_ne!(r.timeline(|t| t.cursor), Some(LOOP_POINTER));
    let at = edge(&mut r, 2 * BAR, 0.3);
    assert_eq!(hover(&mut r, at), Some(LOOP_POINTER));
    r.press("cmd-right", false);
    r.cx.run_until_parked();
    assert_ne!(r.timeline(|t| t.cursor), Some(LOOP_POINTER));
}

#[gpui::test]
fn the_first_copy_is_not_pasted_onto_the_original(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let at = edge(&mut r, BAR * 3 / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    for start in [BAR, BAR * 3 / 2] {
        let strip = r.in_seek_strip(start);
        r.click(strip);
        assert_eq!(r.playhead(), start as f64);
        r.press("cmd-v", false);
        assert_eq!(starts(&mut r), [BAR, 2 * BAR]);
        r.press("cmd-z", false);
    }
    // Nor when a copy before it ends where it begins.
    let strip = r.in_seek_strip(0);
    r.click(strip);
    r.press("cmd-v", false);
    let strip = r.in_seek_strip(0);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [0, BAR, 2 * BAR]);
    r.press("cmd-z", false);
    r.press("cmd-z", false);
    // What was cut leaves room for itself, until the cut is undone.
    r.click(at);
    assert_eq!(r.selected(), [id]);
    r.press("cmd-x", false);
    r.press("cmd-z", false);
    assert_eq!(starts(&mut r), [BAR]);
    let strip = r.in_seek_strip(BAR);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 2 * BAR]);
    r.press("cmd-z", false);
    r.click(at);
    r.press("cmd-x", false);
    let strip = r.in_seek_strip(BAR);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR]);
    // On another track, the playhead alone decides.
    r.click(at);
    r.press("cmd-c", false);
    let track = r.document.update(r.cx, |w, cx| {
        let add = |e: &mut moss_project_model::Editor| {
            e.add_track(TrackKind::Instrument, "Shaker", Some(TRACK))
        };
        let track = w.edit(cx, add).unwrap();
        w.select(Some(track), vec![], cx);
        track
    });
    let strip = r.in_seek_strip(BAR);
    r.click(strip);
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_eq!(r.clip(pasted), (track, BAR));
}

#[gpui::test]
fn a_later_region_that_would_cover_an_original_moves_the_whole_paste(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let first = beat(&mut r, BAR);
    r.document.update(r.cx, |w, cx| {
        let second = w.edit(cx, |e| {
            let target = ClipTarget {
                clip: first,
                track: TRACK,
                start: 2 * BAR,
            };
            e.move_clips(&[target])?;
            e.add_midi_clip(TRACK, 4 * BAR, BAR, "Fill")
        });
        w.select(Some(TRACK), vec![first, second.unwrap()], cx);
    });
    r.cx.run_until_parked();
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(0);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [2 * BAR, 4 * BAR, 5 * BAR, 7 * BAR]);
    assert_eq!(r.playhead(), (8 * BAR) as f64);

    r.press("cmd-z", false);
    assert_eq!(r.playhead(), (5 * BAR) as f64);
    // Following the paste can leave the gap outside the ruler.
    r.timeline.update(r.cx, |t, cx| t.go_to(3 * BAR, cx));
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [2 * BAR, 3 * BAR, 4 * BAR, 5 * BAR]);
}

#[gpui::test]
fn a_copy_that_reaches_into_an_earlier_paste_goes_behind_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let at = edge(&mut r, 3 * BAR / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(4 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    let strip = r.in_seek_strip(7 * BAR / 2);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 4 * BAR, 5 * BAR]);
}

#[gpui::test]
fn the_repeats_of_a_pasted_loop_have_room_of_their_own(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    set_loop(&mut r, id, Loop::Until(3 * BAR));
    let at = edge(&mut r, 3 * BAR / 2, 0.5);
    r.click(at);
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(0);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(starts(&mut r), [BAR, 3 * BAR]);
    let pasted = r.selected()[0];
    assert_eq!(looped(&mut r, pasted), (Loop::Until(5 * BAR), 5 * BAR));

    r.timeline.update(r.cx, |t, cx| t.go_to(MAX_TIME - BAR, cx));
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_eq!(r.clip(pasted), (TRACK, MAX_TIME - BAR));
    assert_eq!(looped(&mut r, pasted).1, MAX_TIME);
}

fn one_second_recording(r: &mut Rig) -> (TrackId, ClipId) {
    let (track, original) = r.document.update(r.cx, |w, cx| {
        let (track, original) = w
            .edit(cx, |e| {
                e.set_bpm(Bpm::new(120.).unwrap())?;
                let track = e.add_track(TrackKind::Audio, "Percussion", Some(TRACK))?;
                let recording = NewRecording {
                    file: FileHash([42; 32]),
                    frames: 48_000,
                    beat_zero: 0,
                    bpm: None,
                    follow_tempo: false,
                };
                let id = e.add_recording(track, recording, BAR, 0, "Hit")?;
                Ok((track, id))
            })
            .unwrap();
        w.select(Some(track), vec![original], cx);
        (track, original)
    });
    r.cx.run_until_parked();
    (track, original)
}

#[gpui::test]
fn a_pasted_recording_has_room_at_the_current_tempo(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, original) = one_second_recording(&mut r);
    r.press("cmd-c", false);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_bpm(Bpm::new(240.).unwrap())).unwrap();
    });
    assert_eq!(r.project(|p| p.clip(original).unwrap().end()), 2 * BAR);
    let strip = r.in_seek_strip(BAR / 2);
    r.click(strip);
    r.press("cmd-v", false);
    assert_eq!(r.clip(r.selected()[0]), (track, 2 * BAR));
    assert_eq!(r.playhead(), (3 * BAR) as f64);
}

#[gpui::test]
fn a_paste_that_grows_past_the_project_end_leaves_the_earlier_copy_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, original) = one_second_recording(&mut r);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.add_tempo_point(MAX_TIME - 2 * BAR, Some(Bpm::new(240.).unwrap()))
        })
        .unwrap();
    });
    assert_eq!(r.project(|p| p.clip(original).unwrap().length), BAR / 2);
    r.press("cmd-c", false);

    let start = MAX_TIME - 3 * BAR / 2;
    r.timeline.update(r.cx, |t, cx| t.go_to(start, cx));
    r.press("cmd-v", false);
    let copy = r.selected()[0];
    assert_eq!(r.clip(copy), (track, start));
    let end = MAX_TIME - BAR / 2;
    assert_eq!(r.playhead(), end as f64);

    r.timeline.update(r.cx, |t, cx| t.go_to(start, cx));
    r.press("cmd-v", false);
    assert_eq!(r.project(|p| p.clips_on(track).count()), 2);
    assert_eq!(r.selected(), [copy]);
    assert_eq!(r.playhead(), start as f64);

    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.clips_on(track).count()), 1);
    r.timeline.update(r.cx, |t, cx| t.go_to(MAX_TIME - BAR, cx));
    r.press("cmd-v", false);
    assert_eq!(r.clip(r.selected()[0]), (track, MAX_TIME - BAR));
    assert_eq!(r.playhead(), MAX_TIME as f64);
}

#[gpui::test]
fn a_box_drawn_from_an_empty_track_does_not_put_the_original_there(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let id = beat(&mut r, BAR);
    let track = r.document.update(r.cx, |w, cx| {
        let track = w.edit(cx, |e| {
            e.add_track(TrackKind::Instrument, "Shaker", Some(TRACK))
        });
        track.unwrap()
    });
    r.cx.run_until_parked();
    let (from, to) = (r.at(BAR / 2, 1), r.at(3 * BAR / 2, 0));
    r.drag(from, to);
    assert_eq!((r.selected(), r.selected_track()), (vec![id], track));
    r.press("cmd-c", false);
    let strip = r.in_seek_strip(BAR);
    r.click(strip);
    for start in [BAR, 2 * BAR] {
        r.press("cmd-v", false);
        let pasted = r.selected()[0];
        assert_eq!(r.clip(pasted), (track, start));
    }
}

#[gpui::test]
fn copies_for_several_tracks_do_not_cover_an_original_below(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    beat(&mut r, BAR);
    let [middle, _] = r.document.update(r.cx, |w, cx| {
        let tracks = w.edit(cx, |e| {
            let last = e.add_track(TrackKind::Instrument, "Shaker", Some(TRACK))?;
            let middle = e.add_track(TrackKind::Instrument, "Bells", Some(TRACK))?;
            for track in [middle, last] {
                e.add_midi_clip(track, 3 * BAR, BAR, "Fill")?;
            }
            Ok([middle, last])
        });
        tracks.unwrap()
    });
    r.cx.run_until_parked();
    let (from, to) = (r.at(5 * BAR / 2, 0), r.at(7 * BAR / 2, 2));
    r.drag(from, to);
    assert_eq!((r.selected().len(), r.selected_track()), (2, TRACK));
    r.press("cmd-c", false);
    // The upper copy has room on the first track. The lower one would cover the
    // original in the middle.
    let strip = r.in_seek_strip(3 * BAR);
    r.click(strip);
    r.press("cmd-v", false);
    let places: Vec<_> = r.selected().iter().map(|&id| r.clip(id)).collect();
    assert_eq!(places, [(TRACK, 4 * BAR), (middle, 4 * BAR)]);
}

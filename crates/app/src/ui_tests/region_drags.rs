//! Drags of regions and the marquee: while the view scrolls or zooms, with a hand that slips,
//! and back to where they began.

use super::stacks::ben_edits;
use super::*;
use moss_project_model::{Automated, Clip, DragMode, FadeType, Loop, NewMidiTake, NewNote};

const NONE: Modifiers = Modifiers {
    alt: false,
    control: false,
    shift: false,
    platform: false,
    function: false,
};
const ALT: Modifiers = Modifiers { alt: true, ..NONE };
const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..NONE
};
/// Switches the grid off for one drag.
const FREE: Modifiers = Modifiers {
    control: true,
    ..SHIFT
};
const BEAT: Ticks = TICKS_PER_QUARTER;

/// Half a millimeter down, and not aside.
const SLIP: Point<Pixels> = Point {
    x: px(0.),
    y: px(5.),
};
/// From the middle of a row to the lower corner of a region, which trims it, and to the upper
/// one for a loop and for a fade.
const LOW: Point<Pixels> = Point {
    x: px(0.),
    y: px(36.),
};
const LOOP: Point<Pixels> = Point {
    x: px(0.),
    y: px(-30.),
};
const FADE: Point<Pixels> = Point {
    x: px(0.),
    y: px(-34.),
};

fn region(r: &mut Rig, id: ClipId) -> Clip {
    r.project(|p| p.clip(id).unwrap().clone())
}

fn regions(r: &mut Rig) -> Vec<Clip> {
    r.project(|p| p.clips().cloned().collect())
}

fn visible_tracks(r: &Rig) -> Vec<TrackId> {
    r.cx.read(|cx| {
        let tracks = r.document.read(cx).session().visible_tracks(false);
        tracks.iter().map(|t| t.id).collect()
    })
}

fn steps(r: &mut Rig) -> usize {
    r.document
        .read_with(r.cx, |w, _| w.session().editor().changes_since(0).count())
}

fn put(r: &mut Rig, id: ClipId, start: Ticks) {
    let track = r.clip(id).0;
    r.edit(|e| {
        let clip = id;
        e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
    });
    r.frames();
}

fn scroll_bars(r: &mut Rig, at: Point<Pixels>, bars: Ticks) {
    let scale = r.view().ticks_per_px();
    let way = (bars * BAR) as f64 / scale;
    r.scroll(at, point(px(-way as f32), px(0.)), NONE);
    r.frames();
}

fn move_to(r: &mut Rig, at: Point<Pixels>, modifiers: Modifiers) {
    r.cx.simulate_mouse_move(at, MouseButton::Left, modifiers);
}

fn let_go(r: &mut Rig, at: Point<Pixels>, modifiers: Modifiers) {
    r.cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
    r.frames();
}

fn drag_with(r: &mut Rig, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
    r.drag_moves(from, to, modifiers);
    let_go(r, to, modifiers);
}

#[gpui::test]
fn a_drag_of_everything_looks_at_each_region_a_few_times(cx: &mut TestAppContext) {
    use crate::timeline::regions::PREVIEW_LOOKS;

    let mut r = Rig::new(cx);
    let drums = region(&mut r, DRUMS);
    let track = drums.track;
    let next = r.project(|p| p.placed_on(track)[1].id);
    put(&mut r, next, drums.end());
    r.edit(|e| {
        e.set_fade_type(&[DRUMS], FadeType::X).unwrap();
        e.set_fade_length(&[DRUMS], false, 200.).unwrap();
    });
    r.press("cmd-a", false);
    let count = r.selected().len();
    assert_eq!(count, 40);
    let from = r.at(drums.start + BEAT, 1);
    let to = from + point(px(40.), px(0.));
    r.drag_moves(from, to, NONE);
    assert_eq!(r.timeline(|t| t.preview.len()), count);
    r.cx.read(|cx| {
        let preview = &r.timeline.read(cx).preview;
        let incoming = preview.get(next).unwrap();
        let w = r.document.read(cx);
        let fade = w
            .region_fade(incoming, incoming.start, true, preview)
            .unwrap();
        assert!(fade.is_crossfade());
    });
    PREVIEW_LOOKS.set(0);
    r.cx.update(|window, cx| window.draw(cx).clear(cx));
    let looks = PREVIEW_LOOKS.get();
    assert!(
        (1..=8 * count).contains(&looks),
        "{looks} looks for {count} regions"
    );
    let_go(&mut r, to, NONE);
}

#[gpui::test]
fn a_frame_of_a_drag_paints_only_the_regions_in_view(cx: &mut TestAppContext) {
    use crate::timeline::regions::PAINTED;

    let mut r = Rig::new(cx);
    r.timeline.update(r.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.fit_time(0..4 * BAR, extent);
        cx.notify();
    });
    r.frames();
    r.press("cmd-a", false);
    let start = region(&mut r, DRUMS).start;
    let from = r.at(start + BEAT, 1);
    let to = from + point(px(40.), px(0.));
    r.drag_moves(from, to, NONE);
    let (count, seen) = r.timeline(|t| {
        let width = f32::from(t.areas.lanes.size.width);
        let x = |tick| t.viewport.x_of(tick as f64);
        let is_seen = |c: &&Clip| x(c.start) < width && x(c.repeats_until) > 0.;
        (t.preview.len(), t.preview.iter().filter(is_seen).count())
    });
    PAINTED.set(0);
    r.cx.update(|window, cx| window.draw(cx).clear(cx));
    let painted = PAINTED.get();
    assert!(2 * seen < count, "{seen} of {count} regions in view");
    assert!(
        (1..=seen).contains(&painted),
        "{painted} painted, {seen} seen"
    );
    let_go(&mut r, to, NONE);
}

#[gpui::test]
fn the_loop_edge_of_many_regions_finds_the_next_ones_by_time(cx: &mut TestAppContext) {
    use moss_project_model::CLIP_VISITS;

    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    r.edit(|e| {
        let copy = |n: Ticks| ClipTarget {
            clip: DRUMS,
            track,
            start: (100 + 8 * n) * BAR,
        };
        let copies: Vec<_> = (0..200).map(copy).collect();
        e.copy_clips(&copies, true).unwrap();
    });
    let end = region(&mut r, DRUMS).end();
    let before = regions(&mut r);
    let count = before.len();
    r.press("cmd-a", false);
    assert_eq!(r.selected().len(), count);
    let from = r.at(end - 32 * T, 1) + LOOP;
    let to = r.at(end + BAR - 32 * T, 1) + LOOP;
    r.drag_moves(from, to, NONE);
    CLIP_VISITS.set(0);
    move_to(&mut r, to + point(px(1.), px(0.)), NONE);
    let looks = CLIP_VISITS.get();
    assert_eq!(r.timeline(|t| t.preview.len()), count);
    assert!(looks < 10 * count, "{looks} looks for {count} regions");
    let_go(&mut r, to, NONE);
    let after = regions(&mut r);
    assert!(before.iter().zip(&after).all(|(a, b)| a.start == b.start));
    let next = r.project(|p| p.next_start(p.clip(DRUMS).unwrap()).unwrap());
    assert_eq!(region(&mut r, DRUMS).looped, Loop::Until(next));
}

#[gpui::test]
fn a_region_follows_the_pointer_when_the_view_scrolls(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (from, near) = (r.at(BEAT, 1), r.at(2 * BEAT, 1));
    r.drag_moves(from, near, NONE);
    scroll_bars(&mut r, near, 5);
    // The mouse has not moved, and the region has.
    let shown = r.timeline(|t| t.preview[0].start);
    assert_eq!(shown, 5 * BAR + BEAT);
    let to = r.at(8 * BAR + BEAT, 1);
    move_to(&mut r, to, NONE);
    let_go(&mut r, to, NONE);
    assert_eq!(r.clip(DRUMS).1, 8 * BAR);
}

#[gpui::test]
fn a_region_lands_under_a_still_pointer_after_scrolling(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (from, near) = (r.at(BEAT, 1), r.at(2 * BEAT, 1));
    r.drag_moves(from, near, NONE);
    scroll_bars(&mut r, near, 5);
    let_go(&mut r, near, NONE);
    assert_eq!(r.clip(DRUMS).1, 5 * BAR + BEAT);
}

#[gpui::test]
fn a_region_stays_under_the_pointer_when_the_view_zooms(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    put(&mut r, DRUMS, 4 * BAR);
    let (from, near) = (r.at(6 * BAR, 1), r.at(6 * BAR + BEAT, 1));
    r.drag_moves(from, near, NONE);
    let before = r.view();
    for _ in 0..3 {
        r.press("cmd-right", false);
    }
    r.frames();
    assert_ne!(r.view(), before);
    let to = r.at(7 * BAR, 1);
    move_to(&mut r, to, NONE);
    let_go(&mut r, to, NONE);
    assert_eq!(r.clip(DRUMS).1, 5 * BAR);
}

#[gpui::test]
fn an_edge_and_a_loop_follow_the_pointer_when_the_view_scrolls(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let end = region(&mut r, MIDI).end();
    let from = r.at(end - 32 * T, 0) + LOW;
    let near = from + point(px(20.), px(0.));
    r.drag_moves(from, near, NONE);
    scroll_bars(&mut r, near, 5);
    let to = r.at(end + 6 * BAR - 32 * T, 0) + LOW;
    move_to(&mut r, to, NONE);
    let_go(&mut r, to, NONE);
    assert_eq!(region(&mut r, MIDI).end(), end + 6 * BAR);

    // A loop of the drums, with nothing behind them. The mouse stays where it is.
    let mut other = cx.clone();
    let mut r = Rig::new(&mut other);
    leave_only_the_drums(&mut r);
    let end = region(&mut r, DRUMS).end();
    let from = r.at(end - 32 * T, 1) + LOOP;
    let near = r.at(end + BAR - 32 * T, 1) + LOOP;
    r.drag_moves(from, near, NONE);
    scroll_bars(&mut r, near, 5);
    let_go(&mut r, near, NONE);
    assert_eq!(region(&mut r, DRUMS).looped, Loop::Until(end + 6 * BAR));
}

/// Of their track.
fn leave_only_the_drums(r: &mut Rig) {
    let track = r.clip(DRUMS).0;
    r.edit(|e| {
        let others = e.project().clips_on(track).map(|c| c.id);
        let others: Vec<_> = others.filter(|id| *id != DRUMS).collect();
        e.delete_clips(&others).unwrap();
    });
    r.frames();
}

#[gpui::test]
fn a_marquee_keeps_what_it_caught_when_the_view_scrolls(cx: &mut TestAppContext) {
    for what in ["sideways", "down", "sideways with a still mouse"] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        // An empty lane for the first corner, and tracks below to scroll to.
        let tracks = r.project(|p| {
            let tracks = p.tracks_in_order().into_iter();
            tracks.map(|t| t.id).collect::<Vec<_>>()
        });
        r.edit(|e| {
            let clips: Vec<_> = e.project().clips_on(tracks[1]).map(|c| c.id).collect();
            e.delete_clips(&clips).unwrap();
            for _ in 0..8 {
                e.add_track(TrackKind::Audio, "More", None).unwrap();
            }
        });
        r.frames();
        let (from, to) = (r.at(64 * T, 1), r.at(BAR, 4));
        r.drag_moves(from, to, NONE);
        let caught = r.selected();
        assert!(caught.len() >= 3, "{what}: {caught:?}");
        let before = r.view();
        if what == "down" {
            r.scroll(to, point(px(0.), px(-350.)), NONE);
            r.frames();
            let below = r.timeline(|t| t.y_of_row(3));
            assert!(below < 0., "the second row that was caught is in view");
        } else {
            // None of them can be seen any more.
            scroll_bars(&mut r, to, 5);
        }
        assert_ne!(r.view(), before, "{what}");
        let mut end = to;
        if what != "sideways with a still mouse" {
            end.x += px(30.);
            move_to(&mut r, end, NONE);
        }
        let under = r.tick_at(end) as Ticks;
        let_go(&mut r, end, NONE);
        let last = r.timeline(|t| t.row_at((end.y - t.areas.lanes.top()).into()));
        let mut wanted = r.project(|p| {
            let rows = tracks[1..=last.unwrap().min(7)].iter();
            let clips = rows.flat_map(|id| p.clips_on(*id));
            let inside = clips.filter(|c| c.start < under && c.repeats_until > 64 * T);
            inside.map(|c| c.id).collect::<Vec<_>>()
        });
        let mut now = r.selected();
        assert!(caught.iter().all(|id| now.contains(id)), "{what}: {now:?}");
        let track = r.document.read_with(r.cx, |w, _| w.selection().track);
        assert_eq!(track, Some(tracks[1]), "{what}: the track of its corner");
        now.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(now, wanted, "{what}");
    }
}

#[gpui::test]
fn a_marquee_keeps_its_first_track_when_tracks_zoom(cx: &mut TestAppContext) {
    for key in ["cmd-down", "cmd-up"] {
        for moved in [false, true] {
            let mut cx = cx.clone();
            let mut r = Rig::new(&mut cx);
            leave_no_region_on_row(&mut r, 4);
            if key == "cmd-down" && moved {
                let stack = super::stacks::stack(&mut r, 3, 3);
                r.document
                    .update(r.cx, |w, cx| w.toggle_stack(stack, false, false, cx));
                r.frames();
            }
            let tracks = visible_tracks(&r);
            let end_row = if key == "cmd-down" { 5 } else { 3 };
            let (from, mut to) = (r.at(64 * T, 4), r.at(BAR, end_row));
            r.drag_moves(from, to, NONE);
            assert!(!r.selected().is_empty());
            assert_eq!(r.selected_track(), tracks[4]);
            let before = r.view();
            r.press(key, false);
            r.frames();
            assert_ne!(r.view().track_height(), before.track_height(), "{key}");
            if moved {
                to.x += px(1.);
                move_to(&mut r, to, NONE);
            }
            let end_row = r
                .timeline(|t| t.row_at((to.y - t.areas.lanes.top()).into()))
                .unwrap();
            let end = r.tick_at(to).ceil() as Ticks;
            let mut wanted = r.project(|p| {
                tracks[4.min(end_row)..=4.max(end_row)]
                    .iter()
                    .flat_map(|&id| p.clips_on(id))
                    .filter(|c| c.start < end && c.repeats_until > 64 * T)
                    .map(|c| c.id)
                    .collect::<Vec<_>>()
            });
            let_go(&mut r, to, NONE);
            let mut caught = r.selected();
            wanted.sort_unstable();
            caught.sort_unstable();
            assert_eq!(caught, wanted, "{key}, pointer moved: {moved}");
            assert_eq!(
                r.selected_track(),
                tracks[4],
                "{key}, pointer moved: {moved}"
            );
        }
    }
}

#[gpui::test]
fn a_marquee_stays_on_its_side_of_the_take_lanes_when_tracks_zoom(cx: &mut TestAppContext) {
    for (key, offset, caught) in [("cmd-up", -2., true), ("cmd-down", 2., false)] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        let track = r.clip(MIDI).0;
        leave_no_region_on_row(&mut r, 0);
        let (region, folder) = r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                let region = e.add_midi_clip(track, 2 * BEAT, 2 * BEAT, "")?;
                let takes = [60, 62].map(|key| NewMidiTake {
                    start: 2 * BAR,
                    end: 3 * BAR,
                    notes: vec![NewNote {
                        hold: Default::default(),
                        start: 2 * BAR,
                        length: BEAT,
                        key,
                        velocity: 100,
                    }],
                    ..Default::default()
                });
                let folder = e.record_midi_takes(track, None, &takes, Some(1))?;
                Ok((region, folder))
            })
            .unwrap()
        });
        r.timeline
            .update(r.cx, |t, cx| t.show_takes(&[folder], true, cx));
        r.frames();
        assert!(r.timeline(|t| t.takes_height(0)) > 0.);
        let from = point(
            r.at(64 * T, 0).x,
            r.timeline(|t| t.lane_bounds(0).bottom()) + px(offset),
        );
        let to = r.at(BAR, 1);
        r.drag_moves(from, to, NONE);
        assert!(r.selected().contains(&DRUMS));
        assert_eq!(r.selected().contains(&region), caught);

        let before = r.view().track_height();
        r.press(key, false);
        r.frames();
        assert_ne!(r.view().track_height(), before);
        let_go(&mut r, to, NONE);
        assert!(r.selected().contains(&DRUMS), "{key}");
        assert_eq!(r.selected().contains(&region), caught, "{key}");
    }
}

#[gpui::test]
fn a_marquee_follows_its_first_track_when_rows_above_it_change(cx: &mut TestAppContext) {
    for change in ["insert a track", "delete a track", "open a stack"] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        leave_no_region_on_row(&mut r, 4);
        let (above, first, below) = r.project(|p| {
            let tracks = p.tracks_in_order();
            (tracks[0].id, tracks[4].id, tracks[5].id)
        });
        let stack = (change == "open a stack").then(|| {
            let stack = super::stacks::stack(&mut r, 1, 1);
            r.document
                .update(r.cx, |w, cx| w.toggle_stack(stack, false, false, cx));
            stack
        });
        r.frames();
        let row_of_first = |r: &Rig| {
            visible_tracks(r)
                .iter()
                .position(|&id| id == first)
                .unwrap()
        };
        let row = row_of_first(&r);
        let (from, to) = (r.at(64 * T, row), r.at(BAR, row + 2));
        r.drag_moves(from, to, NONE);
        let before = r.view();
        let caught = r.selected().len();
        assert_eq!(r.selected_track(), first);
        match change {
            "insert a track" => ben_edits(&mut r, |e| {
                e.add_track(TrackKind::Audio, "New", Some(above)).unwrap();
            }),
            "delete a track" => ben_edits(&mut r, |e| e.delete_tracks(&[above]).unwrap()),
            _ => r.document.update(r.cx, |w, cx| {
                w.toggle_stack(stack.unwrap(), false, false, cx);
            }),
        }
        r.frames();
        assert_eq!(r.view(), before, "{change}");
        assert_ne!(row_of_first(&r), row, "{change}");
        let_go(&mut r, to, NONE);
        assert_eq!(r.selected_track(), first, "{change}");
        assert_ne!(r.selected().len(), caught, "{change}");
        assert!(
            r.selected().iter().any(|&id| r.clip(id).0 == below),
            "{change}"
        );
    }
}

#[gpui::test]
fn a_marquee_keeps_its_row_when_its_first_track_is_missing(cx: &mut TestAppContext) {
    for change in [
        "start below the tracks",
        "delete the track",
        "hide the track",
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        let tracks = visible_tracks(&r);
        if change == "start below the tracks" {
            r.edit(|e| e.delete_tracks(&tracks[4..]).unwrap());
        } else {
            leave_no_region_on_row(&mut r, 4);
        }
        let stack = (change == "hide the track").then(|| super::stacks::stack(&mut r, 4, 4));
        r.frames();
        let row = if stack.is_some() { 5 } else { 4 };
        let (from, to) = (r.at(64 * T, row), r.at(BAR, 2));
        r.drag_moves(from, to, NONE);
        let before = r.view();
        let mut fallback = tracks[5];
        match change {
            "start below the tracks" => ben_edits(&mut r, |e| {
                fallback = e.add_track(TrackKind::Instrument, "New", None).unwrap();
                e.add_midi_clip(fallback, 0, BAR, "").unwrap();
            }),
            "delete the track" => ben_edits(&mut r, |e| e.delete_tracks(&[tracks[4]]).unwrap()),
            _ => r.document.update(r.cx, |w, cx| {
                w.toggle_stack(stack.unwrap(), false, false, cx);
            }),
        }
        r.frames();
        assert_eq!(r.view(), before, "{change}");
        let_go(&mut r, to, NONE);
        assert_eq!(r.selected_track(), fallback, "{change}");
        assert!(
            r.selected().iter().any(|&id| r.clip(id).0 == fallback),
            "{change}"
        );
    }
}

/// Only what one sees is caught by going there, not what lies behind the edge.
#[gpui::test]
fn a_marquee_ends_at_the_edge_of_the_lanes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    leave_no_region_on_row(&mut r, 1);
    let lanes = r.timeline(|t| t.areas.lanes);
    let behind = r.tick_at(lanes.top_right()) as Ticks + BAR;
    let home = r.clip(MIDI).0;
    let mut far = vec![];
    r.edit(|e| {
        let more = |_| e.add_track(TrackKind::Instrument, "More", None).unwrap();
        let below = (0..12).map(more).last().unwrap();
        for (track, start) in [(below, 0), (home, behind)] {
            far.push(e.add_midi_clip(track, start, BAR, "").unwrap());
        }
    });
    r.frames();
    let from = r.at(64 * T, 1);
    for to in [
        lanes.bottom_right() + point(px(-200.), px(2_000.)),
        lanes.top_right() + point(px(2_000.), px(20.)),
    ] {
        r.drag_moves(from, to, NONE);
        let caught = r.selected();
        assert!(!caught.is_empty(), "{to:?}");
        assert!(!far.iter().any(|id| caught.contains(id)), "{to:?}");
        let_go(&mut r, to, NONE);
        assert_eq!(r.selected(), caught, "{to:?}");
    }
}

#[gpui::test]
fn what_a_key_selects_during_a_marquee_stays_selected(cx: &mut TestAppContext) {
    for (scroll, moved) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        leave_no_region_on_row(&mut r, 1);
        let (from, mut to) = (r.at(64 * T, 1), r.at(BAR, 3));
        r.drag_moves(from, to, NONE);
        let caught = r.selected().len();
        r.press("cmd-a", false);
        r.frames();
        let all = r.selected();
        assert_eq!(all.len(), r.project(|p| p.clips().len()));
        assert!(all.len() > caught);
        if scroll {
            let before = r.view();
            scroll_bars(&mut r, to, 1);
            assert_ne!(r.view(), before);
        }
        if moved {
            to.x += px(1.);
            move_to(&mut r, to, NONE);
        }
        assert_eq!(r.selected(), all, "before release, scrolled: {scroll}");
        let_go(&mut r, to, NONE);
        assert_eq!(
            r.selected(),
            all,
            "scrolled: {scroll}, pointer moved: {moved}"
        );
    }
}

/// A click with ⇧ sets the playhead.
#[gpui::test]
fn a_marquee_that_comes_back_to_its_pixel_is_no_click(cx: &mut TestAppContext) {
    for bars in [0, 5] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        leave_no_region_on_row(&mut r, 1);
        let (from, near) = (r.at(BAR, 1), r.at(2 * BAR, 3));
        let playhead = |r: &mut Rig| r.document.read_with(r.cx, |w, _| w.playhead());
        let before = playhead(&mut r);
        r.cx.simulate_mouse_down(from, MouseButton::Left, SHIFT);
        move_to(&mut r, near, SHIFT);
        assert!(!r.selected().is_empty());
        if bars > 0 {
            scroll_bars(&mut r, near, bars);
        }
        move_to(&mut r, from, SHIFT);
        let_go(&mut r, from, SHIFT);
        assert_eq!(playhead(&mut r), before, "{bars} bars scrolled");
        // It really is one.
        r.cx.simulate_click(from, SHIFT);
        r.frames();
        assert_ne!(playhead(&mut r), before, "{bars} bars scrolled");
    }
}

fn leave_no_region_on_row(r: &mut Rig, row: usize) {
    r.edit(|e| {
        let track = e.project().tracks_in_order()[row].id;
        let clips: Vec<_> = e.project().clips_on(track).map(|c| c.id).collect();
        e.delete_clips(&clips).unwrap();
    });
    r.frames();
}

/// The view can still glide on while one clicks.
#[gpui::test]
fn a_click_is_no_marquee_when_the_view_scrolls(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let lanes = r.timeline(|t| t.areas.lanes);
    let at = point(lanes.left() + px(300.), lanes.bottom() - px(2.));
    r.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    scroll_bars(&mut r, at, 2);
    let_go(&mut r, at, NONE);
    assert!(r.selected().is_empty());
}

#[gpui::test]
fn a_region_off_the_grid_keeps_its_time_on_another_track(cx: &mut TestAppContext) {
    for (what, aside, modifiers) in [
        ("straight down", 0., NONE),
        ("a copy", 0., ALT),
        ("a little aside", 3., NONE),
        ("two regions", 0., NONE),
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        put(&mut r, DRUMS, 100 * T);
        let (home, start) = r.clip(DRUMS);
        let target = r.project(|p| p.tracks_in_order()[3].id);
        let next = r.project(|p| {
            let others = p.clips_on(home).filter(|c| c.id != DRUMS);
            others.min_by_key(|c| c.start).map(|c| c.id).unwrap()
        });
        let next_start = r.clip(next).1;
        if what == "two regions" {
            r.document
                .update(r.cx, |w, cx| w.select(Some(home), vec![DRUMS, next], cx));
            r.frames();
        }
        let from = r.at(start + BAR, 1);
        let to = r.at(start + BAR, 3) + point(px(aside), px(0.));
        drag_with(&mut r, from, to, modifiers);
        if what == "a copy" {
            let copy = r.selected()[0];
            assert_ne!(copy, DRUMS);
            assert_eq!(r.clip(copy), (target, start), "{what}");
            assert_eq!(r.clip(DRUMS), (home, start), "{what}");
        } else {
            assert_eq!(r.clip(DRUMS), (target, start), "{what}");
        }
        let wanted = match what {
            "two regions" => (target, next_start),
            _ => (home, next_start),
        };
        assert_eq!(r.clip(next), wanted, "{what}");
    }
    // Aside, it goes to the grid.
    let mut r = Rig::new(cx);
    put(&mut r, DRUMS, 100 * T);
    let from = r.at(100 * T + BAR, 1);
    drag_with(&mut r, from, from + point(px(6.), px(0.)), NONE);
    let start = r.clip(DRUMS).1;
    assert_eq!(start % (BAR / 16), 0, "{start}");
}

/// No line pulls at it then, so the last pixels count as much as the first.
#[gpui::test]
fn without_a_grid_a_region_can_go_a_little_aside(cx: &mut TestAppContext) {
    for (what, modifiers) in [("Snap off", NONE), ("⌃⇧", FREE)] {
        for part in ["region", "right edge"] {
            let mut cx = cx.clone();
            let mut r = Rig::new(&mut cx);
            if what == "Snap off" {
                r.press("cmd-g", false);
                r.frames();
            }
            // Off the lines, and off what the display can show.
            put(&mut r, DRUMS, BAR + 100 * T + 3);
            // With room on the right.
            r.edit(|e| {
                let end = e.project().clip(DRUMS).unwrap().end();
                e.trim_right(&[(DRUMS, end - BAR)]).unwrap();
            });
            r.frames();
            let scale = r.view().ticks_per_px();
            for (first, aside) in [(10., 1.), (10., 2.), (-10., 3.), (10., 0.), (3., 3.)] {
                let (before, count) = (region(&mut r, DRUMS), steps(&mut r));
                let from = match part {
                    "region" => r.at(before.start + BAR / 2, 1),
                    _ => r.at(before.end() - 32 * T, 1) + LOW,
                };
                let to = from + point(px(aside), px(0.));
                r.drag_moves(from, from + point(px(first), px(0.)), modifiers);
                move_to(&mut r, to, modifiers);
                let_go(&mut r, to, modifiers);
                let now = region(&mut r, DRUMS);
                let name = format!("{what}, {part}, {first} pixels and back to {aside}");
                // Three pixels are a slip as long as it was never further.
                if aside == 0. || first == aside {
                    assert!(now == before, "{name}");
                    assert_eq!(steps(&mut r), count, "{name}");
                    continue;
                }
                let moved = match part {
                    "region" => now.start - before.start,
                    _ => now.end() - before.end(),
                };
                let wanted = f64::from(aside) * scale;
                let is_near = (moved as f64 - wanted).abs() <= T as f64;
                assert!(is_near, "{name}: {moved} and not {wanted}");
            }
        }
    }
}

#[gpui::test]
fn a_slip_on_a_region_off_the_grid_moves_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    put(&mut r, DRUMS, 100 * T);
    let before = (regions(&mut r), steps(&mut r));
    let from = r.at(100 * T + BAR, 1);
    drag_with(&mut r, from, from + SLIP, NONE);
    assert_eq!(r.clip(DRUMS).1, 100 * T);
    assert!(before.0 == regions(&mut r));
}

#[gpui::test]
fn a_slip_on_an_edge_trims_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Both off the grid, with more sound on both sides.
    r.edit(|e| {
        e.trim_right(&[(DRUMS, 2 * BAR + 100 * T)]).unwrap();
        e.trim_left(&[(DRUMS, 100 * T)]).unwrap();
    });
    r.frames();
    let (before, count) = (region(&mut r, DRUMS), steps(&mut r));
    for (edge, modifiers) in [("right", NONE), ("left", NONE), ("right", ALT)] {
        let from = match edge {
            "right" => r.at(before.end() - 32 * T, 1),
            _ => r.at(before.start + 32 * T, 1),
        } + LOW;
        drag_with(&mut r, from, from + SLIP, modifiers);
        let now = region(&mut r, DRUMS);
        assert_eq!(
            (now.start / T, now.end() / T),
            (before.start / T, before.end() / T),
            "{edge}"
        );
        assert!(now == before, "{edge}");
        assert_eq!(steps(&mut r), count, "{edge}");
    }
}

#[gpui::test]
fn a_slip_on_a_loop_or_a_fade_changes_nothing(cx: &mut TestAppContext) {
    for what in [
        "loop off the grid",
        "loop until the next region",
        "fade in",
        "fade out",
        "no fade in",
        "no fade out",
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        if what == "loop off the grid" {
            leave_only_the_drums(&mut r);
        }
        let end = region(&mut r, DRUMS).end();
        r.edit(|e| {
            match what {
                "loop off the grid" => e.loop_clips(&[DRUMS], Loop::Until(end + BAR + 100 * T)),
                "loop until the next region" => {
                    let track = e.project().clip(DRUMS).unwrap().track;
                    let near = e.project().clips_on(track);
                    let near = near.filter(|c| c.id != DRUMS && c.start < 7 * BAR);
                    let near: Vec<_> = near.map(|c| c.id).collect();
                    e.delete_clips(&near).unwrap();
                    e.loop_clips(&[DRUMS], Loop::UntilNext)
                }
                "fade in" | "fade out" => e.set_fade_length(&[DRUMS], what == "fade in", 500.),
                _ => Ok(()),
            }
            .unwrap();
        });
        r.frames();
        let (before, count) = (region(&mut r, DRUMS), steps(&mut r));
        let from = match what {
            "fade in" | "no fade in" => r.at(before.start + 32 * T, 1) + FADE,
            "fade out" | "no fade out" => r.at(before.end() - 32 * T, 1) + FADE,
            _ => r.at(before.repeats_until - 32 * T, 1) + LOOP,
        };
        r.drag_moves(from, from + SLIP, NONE);
        let label = r.timeline(|t| match &t.gesture {
            Some(crate::timeline::Gesture::Region(drag)) => drag.label(),
            _ => "nothing",
        });
        let wanted = match what {
            "fade in" | "no fade in" => "Fade In",
            "fade out" | "no fade out" => "Fade Out",
            _ => "Loop",
        };
        assert_eq!(label, wanted, "{what}: another part was pressed");
        let_go(&mut r, from + SLIP, NONE);
        let now = region(&mut r, DRUMS);
        assert_eq!(
            (now.looped, now.fade_in_ms, now.fade_out_ms),
            (before.looped, before.fade_in_ms, before.fade_out_ms),
            "{what}"
        );
        assert!(now == before, "{what}");
        assert_eq!(steps(&mut r), count, "{what}");
    }
}

fn check_right_edge_preview(cx: &mut TestAppContext, modifiers: Modifiers) {
    let mut r = Rig::new(cx);
    let track = r.clip(MIDI).0;
    let end = 5 * BAR;
    let (anchor, looped, next) = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let clips: Vec<_> = e.project().clips().map(|c| c.id).collect();
            e.delete_clips(&clips)?;
            let anchor = e.add_midi_clip(track, BAR, 2 * BAR, "Beat")?;
            let looped = e.add_midi_clip(track, 4 * BAR, 2 * BAR, "Fill")?;
            let next = e.add_midi_clip(track, end + BEAT, BEAT, "Next")?;
            Ok((anchor, looped, next))
        })
        .unwrap()
    });
    for (mode, expected) in [
        (Loop::Off, end),
        (Loop::Until(end - BEAT), end),
        (Loop::Until(end), end),
        (Loop::Until(end + BEAT), end + BEAT),
        (Loop::Until(7 * BAR), 7 * BAR),
        (Loop::UntilNext, end + BEAT),
        (Loop::UntilNext, end),
    ] {
        r.edit(|e| {
            if mode == Loop::UntilNext && expected == end {
                e.delete_clips(&[next]).unwrap();
            }
            e.loop_clips(&[looped], mode).unwrap();
        });
        r.document.update(r.cx, |w, cx| {
            w.select(Some(track), vec![anchor, looped], cx)
        });
        r.frames();
        let from = r.at(3 * BAR - 32 * T, 0) + LOW;
        let to = r.at(2 * BAR - 32 * T, 0) + LOW;
        r.drag_moves(from, to, modifiers);
        let ids = [anchor, looped];
        let edges = |c: &Clip| (c.end(), c.repeats_until);
        let shown = r.timeline(|t| ids.map(|id| edges(t.preview.get(id).unwrap())));
        let_go(&mut r, to, modifiers);
        let landed = ids.map(|id| edges(&region(&mut r, id)));
        assert_eq!(landed, [(2 * BAR, 2 * BAR), (end, expected)]);
        assert_eq!(shown, landed, "{mode:?}, expected end {expected}");
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn the_loop_preview_matches_the_region_after_stretching(cx: &mut TestAppContext) {
    check_right_edge_preview(cx, ALT);
}

#[gpui::test]
fn the_loop_preview_matches_the_region_after_trimming(cx: &mut TestAppContext) {
    check_right_edge_preview(cx, NONE);
}

#[gpui::test]
fn a_loop_preview_follows_the_left_edge_of_the_next_selected_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(MIDI).0;
    leave_no_region_on_row(&mut r, 0);
    let (looped, next) = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let looped = e.add_midi_clip(track, BAR, 2 * BAR, "Beat")?;
            let next = e.add_midi_clip(track, 4 * BAR, 2 * BAR, "Next")?;
            e.loop_clips(&[looped], Loop::UntilNext)?;
            Ok((looped, next))
        })
        .unwrap()
    });
    r.document
        .update(r.cx, |w, cx| w.select(Some(track), vec![looped, next], cx));
    r.frames();
    let from = r.at(4 * BAR + 32 * T, 0) + LOW;
    let to = r.at(5 * BAR + 32 * T, 0) + LOW;
    r.drag_moves(from, to, NONE);
    let shown = r.timeline(|t| t.preview.get(looped).unwrap().repeats_until);
    let_go(&mut r, to, NONE);
    assert_eq!(region(&mut r, next).start, 5 * BAR);
    assert_eq!(region(&mut r, looped).repeats_until, 5 * BAR);
    assert_eq!(shown, 5 * BAR);
    r.press("cmd-z", false);
    assert_eq!(region(&mut r, looped).repeats_until, 4 * BAR);
    r.press("cmd-shift-z", false);
    assert_eq!(region(&mut r, looped).repeats_until, 5 * BAR);
}

#[gpui::test]
fn a_loop_preview_follows_the_end_of_the_song_when_somebody_moves_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(MIDI).0;
    let (looped, tail, other) = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let clips: Vec<_> = e.project().clips().map(|c| c.id).collect();
            e.delete_clips(&clips)?;
            let other = e.add_track(TrackKind::Instrument, "Other", None)?;
            let tail = e.add_midi_clip(other, 0, BEAT, "Tail")?;
            let looped = e.add_midi_clip(track, BAR, 2 * BAR, "Beat")?;
            e.loop_clips(&[looped], Loop::UntilNext)?;
            Ok((looped, tail, other))
        })
        .unwrap()
    });
    r.frames();
    let from = r.at(3 * BAR - 32 * T, 0) + LOW;
    let to = r.at(2 * BAR - 32 * T, 0) + LOW;
    r.drag_moves(from, to, NONE);
    let shown = |r: &mut Rig| r.timeline(|t| t.preview.get(looped).unwrap().repeats_until);
    let before = shown(&mut r);
    ben_edits(&mut r, |e| {
        e.move_clips(&[ClipTarget {
            clip: tail,
            track: other,
            start: 2 * BAR,
        }])
        .unwrap();
    });
    let after = shown(&mut r);
    let_go(&mut r, to, NONE);
    assert_eq!(region(&mut r, looped).end(), 2 * BAR);
    assert_eq!(region(&mut r, looped).repeats_until, 2 * BAR + BEAT);
    assert_eq!(before, 2 * BAR);
    assert_eq!(after, 2 * BAR + BEAT);
}

/// The mouse does not move after that, so only the change of the song can have an effect.
#[gpui::test]
fn a_trim_stays_at_its_place_in_the_music_when_somebody_moves_the_region(cx: &mut TestAppContext) {
    for (edge, reversed, by) in [
        ("right", false, 32),
        ("right", true, 32),
        ("left", false, 32),
        ("left", true, 32),
        ("right", false, -4),
        ("left", false, -4),
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        if reversed {
            r.edit(|e| e.set_region_reverse(&[DRUMS], true).unwrap());
        }
        put(&mut r, DRUMS, 4 * BAR);
        let old = region(&mut r, DRUMS);
        let (from, to) = match edge {
            "right" => (
                r.at(old.end() - 32 * T, 1),
                r.at(old.end() - BEAT - 32 * T, 1),
            ),
            _ => (
                r.at(old.start + 32 * T, 1),
                r.at(old.start + BEAT + 32 * T, 1),
            ),
        };
        r.drag_moves(from + LOW, to + LOW, NONE);
        ben_edits(&mut r, |e| {
            let target = ClipTarget {
                clip: DRUMS,
                track: old.track,
                start: old.start + by * BAR,
            };
            e.move_clips(&[target]).unwrap();
        });
        let_go(&mut r, to + LOW, NONE);
        let now = region(&mut r, DRUMS);
        let (start, end) = (old.start + by * BAR, old.end() + by * BAR);
        let wanted = match edge {
            "right" => (start, end - BEAT),
            _ => (start + BEAT, end),
        };
        let found = (now.start, now.end());
        assert_eq!(found, wanted, "{edge}, reversed {reversed}, by {by}");
    }
}

/// A short region that lies on the drums.
fn add_short_one(r: &mut Rig) -> ClipId {
    let track = r.clip(DRUMS).0;
    let start = r.clip(DRUMS).1 + BAR;
    let id = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.group("Short", |e| {
                let clip = DRUMS;
                let short = e.copy_clips(&[ClipTarget { clip, track, start }], false)?[0];
                e.trim_right(&[(short, start + BAR / 2)])?;
                Ok(short)
            })
        })
        .unwrap()
    });
    r.frames();
    id
}

#[gpui::test]
fn a_drag_that_ends_where_it_began_cuts_nothing(cx: &mut TestAppContext) {
    for mode in [DragMode::Overlap, DragMode::NoOverlap, DragMode::XFade] {
        for what in ["there and back", "a slip", "a slip aside", "off the grid"] {
            let mut cx = cx.clone();
            let mut r = Rig::new(&mut cx);
            if what == "off the grid" {
                put(&mut r, DRUMS, 100 * T);
            }
            let short = add_short_one(&mut r);
            r.timeline.update(r.cx, |t, _| t.drag_mode = mode);
            let (before, count) = (regions(&mut r), steps(&mut r));
            let from = r.at(100 * T + BEAT, 1);
            let end = match what {
                "there and back" => {
                    let far = r.at(4 * BAR, 1);
                    r.drag_moves(from, far, NONE);
                    from
                }
                "a slip aside" => {
                    r.drag_moves(from, from + point(px(5.), px(0.)), NONE);
                    from + point(px(5.), px(0.))
                }
                _ => {
                    r.drag_moves(from, from + SLIP, NONE);
                    from + SLIP
                }
            };
            move_to(&mut r, end, NONE);
            let_go(&mut r, end, NONE);
            let after = regions(&mut r);
            let is_there = after.iter().any(|c| c.id == short);
            assert!(is_there, "{mode:?}, {what}: the short one is gone");
            assert!(after == before, "{mode:?}, {what}");
            assert_eq!(steps(&mut r), count, "{mode:?}, {what}");
        }
    }
}

#[gpui::test]
fn a_move_and_a_copy_still_cut_what_they_cover(cx: &mut TestAppContext) {
    for mode in [DragMode::NoOverlap, DragMode::XFade] {
        let mut other = cx.clone();
        let mut r = Rig::new(&mut other);
        let short = add_short_one(&mut r);
        r.timeline.update(r.cx, |t, _| t.drag_mode = mode);
        let (from, to) = (r.at(BEAT, 1), r.at(BEAT + BAR, 1));
        drag_with(&mut r, from, to, NONE);
        assert_eq!(r.clip(DRUMS).1, BAR);
        assert!(r.project(|p| p.clip(short).is_none()), "{mode:?}");

        // A copy that lands on its original takes its place.
        let mut other = cx.clone();
        let mut r = Rig::new(&mut other);
        r.timeline.update(r.cx, |t, _| t.drag_mode = mode);
        let count = regions(&mut r).len();
        r.drag_moves(from, to, ALT);
        move_to(&mut r, from, ALT);
        let_go(&mut r, from, ALT);
        assert_eq!(regions(&mut r).len(), count, "{mode:?}");
        assert!(r.project(|p| p.clip(DRUMS).is_none()), "{mode:?}");
    }
}

#[gpui::test]
fn a_slip_on_the_edge_of_a_reversed_region_makes_no_step(cx: &mut TestAppContext) {
    for what in ["as it was recorded", "a pass from another tempo"] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        r.edit(|e| e.set_region_reverse(&[DRUMS], true).unwrap());
        let mut id = DRUMS;
        if what == "a pass from another tempo" {
            leave_only_the_drums(&mut r);
            // Its second pass lies where the song is faster, and keeps the length of the first.
            r.edit(|e| {
                e.trim_right(&[(DRUMS, BAR)]).unwrap();
                e.set_follow_tempo(&[DRUMS], false).unwrap();
                e.loop_clips(&[DRUMS], Loop::Until(2 * BAR)).unwrap();
                e.add_points(Automated::Tempo, &[(BAR, 170.)]).unwrap();
                let track = e.project().clip(DRUMS).unwrap().track;
                let copies = e.duplicate_part(&[track], BAR, 2 * BAR, 4 * BAR);
                id = copies.unwrap()[0];
            });
            let copy = region(&mut r, id);
            assert_ne!(copy.edge_at(copy.source_start), copy.end());
        }
        r.frames();
        let (before, count) = (region(&mut r, id), steps(&mut r));
        for edge in ["right", "left"] {
            let from = match edge {
                "right" => r.at(before.end() - 32 * T, 1),
                _ => r.at(before.start + 32 * T, 1),
            } + LOW;
            r.drag_moves(from, from + SLIP, NONE);
            // It is drawn as it was, too.
            let shown = r.timeline(|t| (t.preview[0].start, t.preview[0].end()));
            assert_eq!(shown, (before.start, before.end()), "{what}, {edge}");
            let_go(&mut r, from + SLIP, NONE);
            assert!(region(&mut r, id) == before, "{what}, {edge}");
            assert_eq!(steps(&mut r), count, "{what}, {edge}");
        }
    }
}

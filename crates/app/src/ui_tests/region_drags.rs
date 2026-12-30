//! Drags of regions and the marquee: while the view scrolls or zooms, with a hand that slips,
//! and back to where they began.

use super::*;
use moss_project_model::{Clip, Loop};

const NONE: Modifiers = Modifiers {
    alt: false,
    control: false,
    shift: false,
    platform: false,
    function: false,
};
const BEAT: Ticks = TICKS_PER_QUARTER;

/// From the middle of a row to the lower corner of a region, which trims it, and to the upper
/// one for a loop.
const LOW: Point<Pixels> = Point {
    x: px(0.),
    y: px(36.),
};
const LOOP: Point<Pixels> = Point {
    x: px(0.),
    y: px(-30.),
};

fn region(r: &mut Rig, id: ClipId) -> Clip {
    r.project(|p| p.clip(id).unwrap().clone())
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

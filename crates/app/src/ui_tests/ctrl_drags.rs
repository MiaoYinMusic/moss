//! Off the Mac, Ctrl adds to a selection. If it goes down before the button, a drag still ends on
//! the grid. Pressed again during the drag, it means finer steps, as on the Mac.

use std::fmt::Debug;

use super::zoom::NONE;
use super::*;
use crate::timeline::global_tracks::GlobalTrack::{Arrangement, Chord as Chords, Marker};
use crate::timeline::global_tracks::Selected;
use moss_project_model::{Automated, Chord};

type Place = Point<Pixels>;

const BEAT: Ticks = TICKS_PER_QUARTER;
/// To the next bar, and too far for its line.
const WAY: Ticks = BAR + BEAT + BEAT / 5;
const PAN: Automated = Automated::Pan(TrackId::from_raw(1));
const CTRL: Modifiers = Modifiers {
    control: true,
    ..NONE
};

/// A click on `other` takes away the selection that the drag before has left.
#[track_caller]
fn check<T: Debug + PartialEq>(
    r: &mut Rig,
    other: Place,
    [from, to]: [Place; 2],
    read: impl Fn(&mut Rig) -> T,
) {
    let before = read(r);
    let mut dragged = |pressed: Modifiers, then: &[Modifiers]| {
        r.click(other);
        r.cx.simulate_mouse_down(from, MouseButton::Left, pressed);
        for &keys in then {
            r.cx.simulate_modifiers_change(keys);
        }
        let now = then.last().copied().unwrap_or(pressed);
        r.cx.simulate_mouse_move(to, MouseButton::Left, now);
        r.cx.simulate_mouse_up(to, MouseButton::Left, now);
        r.frames();
        let after = read(r);
        r.press("cmd-z", false);
        assert_eq!(read(r), before);
        after
    };
    let plain = dragged(NONE, &[]);
    let fine = dragged(NONE, &[CTRL]);
    assert_ne!(plain, before);
    assert_ne!(fine, plain);
    assert_eq!(dragged(CTRL, &[]), plain);
    // Also if the pointer stands still meanwhile.
    assert_eq!(dragged(CTRL, &[NONE, CTRL]), fine);
}

fn with_bars(cx: &mut TestAppContext) -> Rig<'_> {
    let r = Rig::new(cx);
    r.timeline.update(r.cx, |t, _| t.grid.snap = Snap::Bar);
    r
}

#[gpui::test]
fn regions_and_their_edges_keep_to_the_grid(cx: &mut TestAppContext) {
    let mut r = with_bars(cx);
    // A loop would end at the next one.
    r.edit(|e| {
        let ids = e.project().clips().map(|c| c.id).filter(|id| *id != DRUMS);
        let others: Vec<_> = ids.collect();
        e.delete_clips(&others).unwrap();
    });
    let clip = r.project(|p| p.clip(DRUMS).unwrap().clone());
    let (start, end, loops) = (clip.start, clip.end(), clip.repeats_until);
    let near = 32 * TICKS_PER_SHOWN_TICK;
    for (from, way, y) in [
        (start + BAR / 4, WAY, 0.),
        (end - near, -WAY, 36.),
        (loops - near, WAY, -30.),
        (start + near, WAY, -34.),
    ] {
        let places = [from, from + way].map(|tick| r.at(tick, 1) + point(px(0.), px(y)));
        let other = r.at(BAR / 4, 2);
        check(&mut r, other, places, |r| {
            r.project(|p| p.clip(DRUMS).unwrap().clone())
        });
    }
}

#[gpui::test]
fn the_gain_of_a_region_goes_as_far_as_the_hand(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("tool-gain");
    let [other, from] = [2, 1].map(|row| r.at(BAR / 4, row));
    check(&mut r, other, [from, from - point(px(0.), px(20.))], |r| {
        r.project(|p| p.clip(DRUMS).unwrap().gain_db)
    });
}

#[gpui::test]
fn points_and_lines_of_automation_keep_to_the_grid(cx: &mut TestAppContext) {
    let mut r = with_bars(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, 0.5), (6 * BAR, 0.5)]);
    let other = r.on_curve(lane, 3 * BEAT, -0.9);
    for from in [BEAT, 3 * BEAT] {
        for (way, value) in [(WAY, 0.5), (0, -0.5)] {
            let places = [(from, 0.5), (from + way, value)];
            let places = places.map(|(tick, value)| r.on_curve(lane, tick, value));
            check(&mut r, other, places, |r| {
                let points = r.points(PAN).into_iter();
                // Each new one has a number of its own.
                points.map(|p| (p.tick, p.value)).collect::<Vec<_>>()
            });
        }
    }
}

fn with_global_tracks(cx: &mut TestAppContext) -> Rig<'_> {
    let mut r = with_bars(cx);
    r.press("g", false);
    r.edit(|e| {
        e.add_marker(0, "Intro").unwrap();
        e.add_marker(BAR, "Verse").unwrap();
        e.add_song_section("Intro", BAR).unwrap();
        e.add_song_section("Verse", 6 * BAR).unwrap();
        for (tick, name) in [(0, "Am"), (BAR, "D")] {
            e.add_chord(tick, None, Chord::parse(name).unwrap())
                .unwrap();
        }
        e.add_points(Automated::Tempo, &[(BAR, 90.), (6 * BAR, 105.)])
            .unwrap();
    });
    r
}

#[gpui::test]
fn markers_sections_chords_and_tempo_keep_to_the_grid(cx: &mut TestAppContext) {
    let mut r = with_global_tracks(cx);
    let other = r.at(BAR / 4, 1);
    let on = |r: &mut Rig, track, from| [from, from + WAY].map(|tick| r.global(track, tick));
    let places = [
        on(&mut r, Marker, BAR + BEAT),
        on(&mut r, Arrangement, BAR),
        on(&mut r, Chords, BAR + BEAT),
        [r.on_tempo(BAR, 90.), r.on_tempo(BAR + WAY, 90.)],
        [r.on_tempo(BAR, 90.), r.on_tempo(BAR, 100.)],
    ];
    for places in places {
        check(&mut r, other, places, |r| {
            r.project(|p| {
                let tempo: Vec<_> = p.tempo_points().map(|p| (p.tick, p.bpm.get())).collect();
                format!(
                    "{:?} {:?} {:?} {tempo:?}",
                    p.markers(),
                    p.song_sections(),
                    p.chords()
                )
            })
        });
    }
}

/// With Shift, Ctrl asks for these itself, as on the Mac. It selects nothing.
#[gpui::test]
fn fades_and_bends_with_ctrl_and_shift_are_as_fine_as_ever(cx: &mut TestAppContext) {
    let mut r = with_bars(cx);
    let both = Modifiers {
        shift: true,
        ..CTRL
    };
    let dragged = |r: &mut Rig, [from, to]: [Place; 2], pressed, then| {
        r.cx.simulate_mouse_down(from, MouseButton::Left, pressed);
        r.cx.simulate_modifiers_change(then);
        r.cx.simulate_mouse_move(to, MouseButton::Left, then);
        r.cx.simulate_mouse_up(to, MouseButton::Left, then);
        r.frames();
        let fade = r.project(|p| p.clip(DRUMS).unwrap().fade_in_ms);
        let bend = r.points(PAN).first().map_or(0., |p| p.bend.get());
        r.press("cmd-z", false);
        (fade, bend)
    };
    let start = r.clip(DRUMS).1 + 32 * TICKS_PER_SHOWN_TICK;
    let edge = [start, start + WAY].map(|tick| r.at(tick, 1));
    let corner = edge.map(|at| at - point(px(0.), px(34.)));
    let (plain, _) = dragged(&mut r, corner, NONE, NONE);
    let (fine, _) = dragged(&mut r, corner, NONE, both);
    assert!(plain > 0. && fine != plain);
    assert_eq!(dragged(&mut r, edge, both, both).0, fine);

    let lane = r.pan_lane();
    r.add_points(PAN, &[(0, 1.), (8 * BEAT, -1.)]);
    let from = r.on_curve(lane, 2 * BEAT, 0.5);
    let line = [from, from + point(px(0.), px(6.))];
    let (_, far) = dragged(&mut r, line, both, both);
    let (_, near) = dragged(&mut r, line, both, CTRL);
    assert!(0. < near && near < far, "{near} {far}");
}

/// One or two pixels are no drag, also if Ctrl comes up before the button.
#[gpui::test]
fn a_ctrl_click_that_slips_still_adds(cx: &mut TestAppContext) {
    let mut r = with_global_tracks(cx);
    let lane = r.pan_lane();
    r.add_points(PAN, &[(BEAT, 0.), (3 * BEAT, 0.)]);
    let places = [
        [BEAT, 3 * BEAT].map(|tick| r.on_curve(lane, tick, 0.)),
        [BEAT, BAR + BEAT].map(|tick| r.global(Marker, tick)),
        [BEAT, BAR + BEAT].map(|tick| r.global(Arrangement, tick)),
        [BEAT, BAR + BEAT].map(|tick| r.global(Chords, tick)),
        [r.on_tempo(BAR, 90.), r.on_tempo(6 * BAR, 105.)],
    ];
    for [a, b] in places {
        for last in [CTRL, NONE] {
            r.click(a);
            let slipped = b + point(px(1.), px(1.));
            r.cx.simulate_mouse_down(b, MouseButton::Left, CTRL);
            r.cx.simulate_mouse_move(slipped, MouseButton::Left, CTRL);
            r.cx.simulate_modifiers_change(last);
            r.cx.simulate_mouse_up(slipped, MouseButton::Left, last);
            let selected = r.timeline(|t| match &t.globals.selected {
                Selected::Nothing => 0,
                Selected::Markers(ids) => ids.len(),
                Selected::Sections(ids) => ids.len(),
                Selected::Chords(ids) => ids.len(),
                Selected::Tempo(ids) => ids.len(),
                other => panic!("{other:?}"),
            });
            assert_eq!(selected + r.selected_ticks(PAN).len(), 2);
        }
    }
}

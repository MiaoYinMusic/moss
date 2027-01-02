//! Check edits to the tracks that belong to the whole song: sections, markers, tempo,
//! signatures and chords.

use super::question::release;
use super::*;
use crate::timeline::global_tracks::GlobalTrack::{
    self, Arrangement, Chord as Chords, Marker, Signature, Tempo,
};
use crate::timeline::global_tracks::Selected;
use gpui::Focusable;
use moss_project_model::{Automated, Bpm, Chord, KeySignature, TempoPoint};

const BEAT: Ticks = TICKS_PER_QUARTER;
const ALT: Modifiers = Modifiers {
    alt: true,
    control: false,
    shift: false,
    platform: false,
    function: false,
};

impl Rig<'_> {
    pub(super) fn global(&mut self, track: GlobalTrack, tick: Ticks) -> Point<Pixels> {
        let x = self.at(tick, 0).x;
        let rows: Vec<_> = self.timeline(|t| t.global_rows().collect());
        let (_, row) = rows.into_iter().find(|row| row.0 == track).unwrap();
        point(x, row.center().y)
    }

    fn drag_with(&mut self, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
        self.drag_moves(from, to, modifiers);
        self.cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
    }

    /// Where a click adds something to a track.
    fn plus(&mut self, track: GlobalTrack) -> Point<Pixels> {
        self.timeline(|t| {
            let mut rows = t.global_rows();
            let (_, row) = rows.find(|row| row.0 == track).unwrap();
            t.add_button(track, row).unwrap().center()
        })
    }

    fn named_markers(&mut self) -> Vec<(Ticks, String)> {
        self.project(|p| {
            p.markers()
                .iter()
                .map(|m| (m.tick, m.name.clone()))
                .collect()
        })
    }

    fn sections(&mut self) -> Vec<(Ticks, Ticks, String)> {
        self.project(|p| {
            let sections = p.song_sections().iter();
            sections
                .map(|s| (s.start, s.length, s.name.clone()))
                .collect()
        })
    }

    fn tempo(&mut self) -> Vec<(Ticks, f64, Option<f64>)> {
        let shown = |p: TempoPoint| (p.tick, p.bpm.get(), p.bend);
        self.project(|p| p.tempo_points().map(shown).collect())
    }

    pub(super) fn on_tempo(&mut self, tick: Ticks, bpm: f64) -> Point<Pixels> {
        let timeline = self.timeline.clone();
        self.cx.update(|_, cx| {
            timeline.update(cx, |t, cx| {
                let lane = t.tempo_lane(cx).unwrap();
                t.tempo_place(&lane, tick as f64, bpm)
            })
        })
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(&crate::commands::pressed(keys));
    }

    fn go_to(&mut self, tick: Ticks) {
        let to = self.in_seek_strip(tick);
        self.click(to);
        self.tick();
    }
}

#[gpui::test]
fn markers_are_made_at_the_playhead_and_by_hand(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.go_to(BAR + 3 * BEAT);
    rig.keys("alt-'");
    // Otherwise one would not see it.
    assert!(rig.timeline(|t| t.globals.is_shown));
    assert_eq!(rig.named_markers(), [(2 * BAR, "Marker 1".to_owned())]);
    rig.keys("ctrl-alt-'");
    assert_eq!(rig.named_markers()[0].0, BAR + 3 * BEAT);
    rig.keys("cmd-z");
    // The button rounds less than the command.
    let plus = rig.plus(Marker);
    rig.click(plus);
    assert_eq!(rig.named_markers()[0].0, BAR + 3 * BEAT);
    rig.keys("backspace");
    assert_eq!(rig.named_markers().len(), 1);

    // Before the first one, a double click makes one. In a box it asks for a name.
    let start = rig.global(Marker, BEAT / 8);
    rig.double_click(start);
    assert_eq!(rig.named_markers()[0].0, 0);
    rig.double_click(start);
    rig.frames();
    rig.keys("cmd-a");
    rig.enter_text("Intro");
    assert_eq!(rig.named_markers()[0], (0, "Intro".to_owned()));
    let label = |rig: &mut Rig| {
        let label = |cx: &gpui::App| {
            let editor = rig.document.read(cx).session().editor();
            editor
                .undo_label(moss_project_model::UndoScope::Edits)
                .unwrap()
                .to_owned()
        };
        rig.cx.read(label)
    };
    assert_eq!(label(&mut rig), "Rename Marker");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_marker_without_changing_other_markers(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.keys("g");
    r.edit(|e| {
        e.add_marker(0, "Intro").unwrap();
        e.add_marker(2 * BAR, "Verse").unwrap();
    });
    let [a, b] = r.project(|p| [p.markers()[0].id, p.markers()[1].id]);
    let [first, second] = [BEAT, 2 * BAR + BEAT].map(|tick| r.global(Marker, tick));
    r.click(first);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Markers([a, b].into()));
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Markers([a].into()));
    r.right_click(second);
    assert!(r.shell(|s| s.open_popup).is_some());
}

#[gpui::test]
fn markers_move_and_are_copied_with_the_mouse(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            e.add_marker(0, "Intro")?;
            e.add_marker(2 * BAR, "Verse")
        })
        .unwrap();
    });
    rig.cx.run_until_parked();
    let (from, to) = (
        rig.global(Marker, 2 * BAR + BEAT),
        rig.global(Marker, 4 * BAR + BEAT),
    );
    rig.drag(from, to);
    let ticks = |rig: &mut Rig| -> Vec<_> { rig.named_markers().iter().map(|m| m.0).collect() };
    assert_eq!(ticks(&mut rig), [0, 4 * BAR]);
    let back = rig.global(Marker, 5 * BAR);
    let there = rig.global(Marker, 3 * BAR);
    rig.drag_with(back, there, ALT);
    let copied = [(0, "Intro"), (2 * BAR, "Verse"), (4 * BAR, "Verse")];
    assert_eq!(
        rig.named_markers(),
        copied.map(|(tick, name)| (tick, name.to_owned()))
    );
    // The copy is selected now.
    rig.press("backspace", false);
    assert_eq!(ticks(&mut rig), [0, 4 * BAR]);

    // A click with ⌥ goes there, and the commands go from one to the next.
    rig.cx.simulate_click(back, ALT);
    rig.tick();
    assert_eq!(rig.playhead(), (4 * BAR) as f64);
    rig.keys("alt-,");
    rig.tick();
    assert_eq!(rig.playhead(), 0.0);
    assert_eq!(rig.cycle(), (0, 4 * BAR, false));
    rig.keys("ctrl-alt-c");
    assert_eq!(rig.cycle(), (0, 4 * BAR, true));
    rig.keys("ctrl-alt-.");
    rig.tick();
    assert_eq!(rig.playhead(), (4 * BAR) as f64);
    let end = rig.project(|p| p.end());
    assert_eq!(rig.cycle(), (4 * BAR, end, true));
    rig.keys("alt-backspace");
    assert_eq!(ticks(&mut rig), [0]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_section_without_changing_other_sections(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.keys("g");
    r.edit(|e| {
        e.add_song_section("Intro", BAR).unwrap();
        e.add_song_section("Verse", BAR).unwrap();
    });
    let [a, b] = r.project(|p| [p.song_sections()[0].id, p.song_sections()[1].id]);
    let [first, second] = [BEAT, BAR + BEAT].map(|tick| r.global(Arrangement, tick));
    r.click(first);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Sections([a, b].into()));
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Sections([a].into()));
    r.right_click(second);
    assert!(r.shell(|s| s.open_popup).is_some());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_tempo_point_without_changing_other_tempo_points(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.keys("g");
    r.edit(|e| {
        e.add_points(Automated::Tempo, &[(BAR, 90.), (2 * BAR, 105.)])
            .unwrap();
    });
    let [a, b] = r.project(|p| {
        let points = p.points(Automated::Tempo);
        [points[0].id, points[1].id]
    });
    let first = r.on_tempo(BAR, 90.);
    let second = r.on_tempo(2 * BAR, 105.);
    r.click(first);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(
        r.what_is_selected(),
        Selected::Tempo([Some(a), Some(b)].into())
    );
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Tempo([Some(a)].into()));
    // Twice in quick succession is no double-click.
    r.cx.simulate_click(second, Modifiers::control());
    r.second_click_with(second, Modifiers::control());
    assert_eq!(r.project(|p| p.points(Automated::Tempo).len()), 2);
    assert_eq!(r.what_is_selected(), Selected::Tempo([Some(a)].into()));
    r.right_click(second);
    assert!(r.shell(|s| s.open_popup).is_some());
}

pub(super) fn check_small_time_drags(
    rig: &mut Rig,
    from: Point<Pixels>,
    position: impl Fn(&mut Rig) -> Ticks,
) {
    let steps = |rig: &Rig| {
        rig.cx
            .read(|cx| rig.document.read(cx).session().editor().history().len())
    };
    let none = Modifiers::default();
    rig.timeline.update(rig.cx, |t, _| t.grid.snap = Snap::Bar);
    let (start, before) = (position(rig), steps(rig));
    for (x, y) in [(2., 0.), (2., 3.), (3., 0.)] {
        rig.drag(from, from + point(px(x), px(y)));
        assert_eq!(position(rig), start, "a slip of {x} by {y} pixels");
        assert_eq!(steps(rig), before);
    }

    let far = from + point(px(8.), px(0.));
    let near = from + point(px(2.), px(0.));
    rig.drag_moves(from, far, none);
    rig.cx.simulate_mouse_move(near, MouseButton::Left, none);
    rig.cx.simulate_mouse_up(near, MouseButton::Left, none);
    assert_eq!(position(rig), start);
    assert_eq!(steps(rig), before);

    rig.drag(from, from + point(px(4.), px(0.)));
    let snapped = start / BAR * BAR;
    assert_eq!(position(rig), snapped);
    let view = rig.view();
    let moved = view.x_of(snapped as f64) - view.x_of(start as f64);
    let from = from + point(px(moved), px(0.));
    let near = from + point(px(2.), px(0.));
    let far = from + point(px(8.), px(0.));
    let before = steps(rig);
    rig.press("cmd-g", false);
    rig.drag(from, near);
    assert_eq!(position(rig), snapped);
    assert_eq!(steps(rig), before);
    rig.drag_moves(from, far, none);
    rig.cx.simulate_mouse_move(from, MouseButton::Left, none);
    rig.cx.simulate_mouse_up(from, MouseButton::Left, none);
    assert_eq!(position(rig), snapped);
    assert_eq!(steps(rig), before);

    rig.drag_moves(from, far, none);
    rig.cx.simulate_mouse_move(near, MouseButton::Left, none);
    rig.cx.simulate_mouse_up(near, MouseButton::Left, none);
    let expected = snapped as f64 + rig.tick_at(near) - rig.tick_at(from);
    assert!((position(rig) as f64 - expected).abs() <= T as f64);
}

#[gpui::test]
fn a_slip_on_a_marker_off_the_grid_makes_no_edit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let start = BAR + 100 * T;
    rig.edit(|e| {
        e.add_marker(start, "Verse").unwrap();
    });
    let from = rig.global(Marker, start + BEAT);
    check_small_time_drags(&mut rig, from, |r| r.named_markers()[0].0);
    assert!(matches!(rig.what_is_selected(), Selected::Markers(ids) if ids.len() == 1));
}

#[gpui::test]
fn sections_move_with_their_music(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let plus = rig.plus(Arrangement);
    rig.click(plus);
    rig.click(plus);
    let names = |rig: &mut Rig| -> Vec<_> { rig.sections().into_iter().map(|s| s.2).collect() };
    assert_eq!(
        rig.sections(),
        [
            (0, 8 * BAR, "Section 1".into()),
            (8 * BAR, 8 * BAR, "Section 2".into())
        ]
    );
    // The border gives to the one what it takes from the other.
    let border = rig.global(Arrangement, 8 * BAR);
    let to = rig.global(Arrangement, 2 * BAR);
    rig.drag(border, to);
    let lengths: Vec<_> = rig.sections().iter().map(|s| (s.0, s.1)).collect();
    assert_eq!(lengths, [(0, 2 * BAR), (2 * BAR, 14 * BAR)]);
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            let second = e.project().song_sections()[1].id;
            e.resize_song_section(second, 2 * BAR)
        })
        .unwrap();
    });
    rig.cx.run_until_parked();

    let (first, second) = (
        rig.global(Arrangement, BAR),
        rig.global(Arrangement, 3 * BAR),
    );
    rig.double_click(first);
    rig.frames();
    rig.keys("cmd-a");
    rig.enter_text("Verse");
    rig.right_click(second);
    rig.click_widget("Chorus");
    assert_eq!(names(&mut rig), ["Verse", "Chorus"]);

    // What was played in the first two bars is heard two bars later.
    let starts = |rig: &mut Rig| -> Vec<_> {
        let mut starts: Vec<_> = rig.project(|p| {
            let clips = p.clips().filter(|c| c.end() <= 2 * BAR);
            clips.map(|c| (c.id, c.start)).collect()
        });
        starts.sort_unstable();
        starts
    };
    let before = starts(&mut rig);
    assert!(!before.is_empty());
    rig.drag(first, rig_end(second));
    assert_eq!(names(&mut rig), ["Chorus", "Verse"]);
    for (id, start) in before {
        assert_eq!(rig.clip(id).1, start + 2 * BAR);
    }
    rig.keys("cmd-z");
    assert_eq!(names(&mut rig), ["Verse", "Chorus"]);
    rig.drag_with(first, rig_end(second), ALT);
    assert_eq!(names(&mut rig), ["Verse", "Chorus", "Verse"]);
    rig.keys("cmd-z");

    // Delete first takes the music, and then the time.
    rig.click(first);
    let has_music = |rig: &mut Rig| rig.project(|p| p.clips().any(|c| c.start < 2 * BAR));
    rig.press("backspace", false);
    assert!(!has_music(&mut rig));
    assert_eq!(names(&mut rig).len(), 2);
    rig.press("backspace", false);
    assert_eq!(names(&mut rig), ["Chorus"]);
    rig.keys("cmd-z cmd-z");
    assert!(has_music(&mut rig));
}

/// Quarter triplets have no lines in 6/8.
#[gpui::test]
fn sections_and_tempo_points_keep_a_beat_if_the_division_does_not_fit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.edit(|e| {
        e.set_signature(0, TimeSignature::new(6, 8)).unwrap();
        e.add_points(Automated::Tempo, &[(BAR, 90.)]).unwrap();
    });
    (rig.timeline).update(rig.cx, |t, _| {
        t.grid.division = 6;
        t.grid.snap = Snap::Division;
    });
    rig.press("g", false);
    let plus = rig.plus(Arrangement);
    rig.click(plus);
    rig.click(plus);
    let border = rig.sections()[1].0;
    let (border, start) = (rig.global(Arrangement, border), rig.global(Arrangement, 0));
    rig.drag(border, start);
    assert_eq!(rig.sections()[0].1, BEAT / 2);
    // The other one keeps what is a division where it ends.
    rig.edit(|e| {
        let second = e.project().song_sections()[1].id;
        e.resize_song_section(second, 3 * BAR - BEAT / 2).unwrap();
        e.set_signature(2 * BAR, TimeSignature::new(4, 4)).unwrap();
    });
    let border = rig.global(Arrangement, BEAT / 2);
    let end = rig.global(Arrangement, 3 * BAR);
    rig.drag(border, end);
    assert_eq!(rig.sections()[1].1, BAR / 6);

    let (from, start) = (rig.on_tempo(BAR, 90.), rig.on_tempo(0, 90.));
    rig.drag(from, start);
    assert_eq!(rig.tempo()[1].0, BEAT / 2);
}

#[gpui::test]
fn a_slip_on_a_section_border_off_the_grid_makes_no_edit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let border = BAR + 100 * T;
    rig.edit(|e| {
        e.add_song_section("Intro", border).unwrap();
        e.add_song_section("Verse", BAR).unwrap();
    });
    let from = rig.global(Arrangement, border);
    check_small_time_drags(&mut rig, from, |r| r.sections()[0].1);
    let sections = rig.sections();
    assert_eq!(sections[0].1, sections[1].0);
    assert_eq!(sections[1].0 + sections[1].1, border + BAR);
}

#[gpui::test]
fn a_section_can_be_dragged_while_others_edit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let plus = rig.plus(Arrangement);
    rig.click(plus);
    rig.click(plus);
    let names = |rig: &mut Rig| rig.sections().into_iter().map(|s| s.1).collect::<Vec<_>>();
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            let sections: Vec<_> = e.project().song_sections().iter().map(|s| s.id).collect();
            e.resize_song_section(sections[0], 2 * BAR)?;
            e.resize_song_section(sections[1], 3 * BAR)
        })
        .unwrap();
    });
    rig.cx.run_until_parked();
    assert_eq!(names(&mut rig), [2 * BAR, 3 * BAR]);
    let from = rig.global(Arrangement, 3 * BAR);
    let to = rig.global(Arrangement, BAR / 4);
    rig.drag_moves(from, to, Modifiers::default());
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| e.add_marker(BAR, "Here")).unwrap();
    });
    rig.cx.run_until_parked();
    rig.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(names(&mut rig), [3 * BAR, 2 * BAR]);
}

/// A little to the right of the middle of a section.
fn rig_end(at: Point<Pixels>) -> Point<Pixels> {
    at + point(px(8.0), px(0.0))
}

#[gpui::test]
fn a_selected_section_can_be_split_and_cycled_over(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let plus = rig.plus(Arrangement);
    rig.click(plus);
    let count = rig.project(|p| p.clips().len());
    rig.go_to(2 * BAR);
    let inside = rig.global(Arrangement, BAR);
    rig.click(inside);
    rig.keys("cmd-t");
    let lengths: Vec<_> = rig.sections().iter().map(|s| s.1).collect();
    assert_eq!(lengths, [2 * BAR, 6 * BAR]);
    assert_eq!(
        rig.project(|p| p.clips().len()),
        count,
        "the music stays whole"
    );
    let second = rig.global(Arrangement, 3 * BAR);
    rig.click(second);
    rig.keys("u");
    assert_eq!(rig.cycle(), (2 * BAR, 8 * BAR, true));
}

#[gpui::test]
fn the_tempo_is_changed_by_hand(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let bpm = rig.tempo()[0].1;
    // A click does nothing, and a double click on the line makes a point there.
    let line = rig.on_tempo(2 * BAR, bpm);
    rig.click(line);
    assert_eq!(rig.tempo().len(), 1);
    rig.double_click(line);
    assert_eq!(rig.tempo(), [(0, bpm, None), (2 * BAR, bpm, None)]);
    let selected = rig.timeline(|t| t.globals.selected.clone());
    assert!(matches!(selected, Selected::Tempo(points) if points.len() == 1));

    // Up and down changes the tempo, to the side the time.
    let point_at = rig.on_tempo(2 * BAR, bpm);
    rig.drag(point_at, point_at - point(px(0.0), px(12.0)));
    let [_, (tick, faster, None)] = rig.tempo()[..] else {
        panic!("{:?}", rig.tempo());
    };
    assert!(tick == 2 * BAR && faster > bpm && faster.fract() == 0.0);
    let from = rig.on_tempo(2 * BAR, faster);
    let to = rig.on_tempo(3 * BAR, faster);
    rig.drag(from, to);
    assert_eq!(rig.tempo()[1].0, 3 * BAR);

    // The corner of the step becomes a ramp, and a double click a step again.
    let corner = rig.on_tempo(3 * BAR, bpm);
    let middle = rig.on_tempo(BAR + BAR / 2, bpm.midpoint(faster));
    rig.drag(corner, middle);
    assert!(rig.tempo()[0].2.is_some_and(|bend| bend.abs() < 0.2));
    let bend = rig.tempo()[0].2.unwrap();
    let half = bpm + (faster - bpm) * (0.5 + bend / 4.0);
    let handle = rig.on_tempo(3 * BAR / 2, half);
    rig.double_click(handle);
    assert_eq!(rig.tempo()[0].2, None);
    rig.keys("cmd-z");
    assert!(rig.tempo()[0].2.is_some());

    // Copies go to the playhead.
    let point_at = rig.on_tempo(3 * BAR, faster);
    rig.click(point_at);
    rig.keys("cmd-c");
    rig.go_to(4 * BAR);
    rig.keys("cmd-v");
    assert_eq!(rig.tempo()[2], (4 * BAR, faster, None));
    rig.press("backspace", false);
    assert_eq!(rig.tempo().len(), 2);
    // The tempo at the start cannot go.
    let start = rig.on_tempo(0, bpm);
    rig.click(start);
    rig.press("backspace", false);
    assert_eq!(rig.tempo().len(), 2);
}

#[gpui::test]
fn the_display_shows_and_changes_the_tempo_at_the_playhead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| e.add_points(Automated::Tempo, &[(2 * BAR, 90.0)]))
            .unwrap();
    });
    let first = rig.tempo()[0].1;
    rig.go_to(3 * BAR);
    rig.edit_tempo();
    assert_eq!(rig.typed(), "90");
    rig.enter_text("95");
    assert_eq!(rig.tempo(), [(0, first, None), (2 * BAR, 95.0, None)]);
    rig.go_to(BAR);
    rig.edit_tempo();
    rig.enter_text("101.5");
    assert_eq!(rig.tempo(), [(0, 101.5, None), (2 * BAR, 95.0, None)]);
    assert_eq!(rig.project(|p| p.bpm()), Bpm::new(101.5).unwrap());
}

#[gpui::test]
fn each_global_track_can_be_hidden(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let rows =
        |rig: &mut Rig| -> Vec<_> { rig.timeline(|t| t.global_rows().map(|r| r.0).collect()) };
    assert_eq!(rows(&mut rig), []);
    // The first command shows all of them, less what it stands for if that is seen.
    rig.press("g", false);
    assert_eq!(rows(&mut rig), GlobalTrack::ALL);
    rig.keys("shift-cmd-t shift-cmd-a");
    assert_eq!(
        rows(&mut rig),
        [Marker, GlobalTrack::Signature, GlobalTrack::Chord]
    );
    rig.keys("shift-cmd-t");
    assert_eq!(
        rows(&mut rig),
        [Marker, Tempo, GlobalTrack::Signature, GlobalTrack::Chord]
    );
    rig.keys("alt-g");
    rig.frames();
    rig.click_widget("Arrangement");
    assert_eq!(rows(&mut rig), GlobalTrack::ALL);
}

const SHIFT: Modifiers = Modifiers {
    alt: false,
    control: false,
    shift: true,
    platform: false,
    function: false,
};

impl Rig<'_> {
    pub(super) fn edit(&mut self, edit: impl FnOnce(&mut moss_project_model::Editor)) {
        self.document.update(self.cx, |w, cx| {
            w.edit(cx, |e| {
                edit(e);
                Ok(())
            })
            .unwrap();
        });
        self.cx.run_until_parked();
        self.tick();
    }

    fn what_is_selected(&mut self) -> Selected {
        self.timeline(|t| t.globals.selected.clone())
    }
}

#[gpui::test]
fn one_can_cycle_over_the_last_marker_behind_all_music(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let at = rig.project(|p| (p.end() / BAR + 4) * BAR);
    rig.edit(|e| {
        e.add_marker(at, "Later").unwrap();
    });
    // One can also scroll there.
    let lanes = rig.timeline(|t| t.areas.lanes);
    let far = point(px(-1e6), px(0.0));
    rig.scroll(lanes.center(), far, Modifiers::default());
    rig.frames();
    let marker = rig.global(Marker, at + BEAT / 2);
    assert!(lanes.left() < marker.x && marker.x < lanes.right());
    rig.click(marker);
    rig.keys("u");
    assert_eq!(rig.cycle(), (at, at + BAR, true));
}

#[gpui::test]
fn split_cuts_the_selected_section_or_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    rig.edit(|e| {
        e.add_song_section("Verse", 2 * BAR).unwrap();
        e.add_song_section("Chorus", 2 * BAR).unwrap();
        e.add_marker(0, "Here").unwrap();
    });
    let count = rig.project(|p| p.clips().len());
    let playhead = rig.project(|p| {
        let clip = p.clips().find(|c| c.start == 0 && c.length > BEAT);
        clip.unwrap().start + BEAT / 2
    });
    rig.go_to(playhead);
    // The playhead is in the first one, and the second one is selected.
    let second = rig.global(Arrangement, 3 * BAR);
    rig.click(second);
    rig.keys("cmd-t");
    let marker = rig.global(Marker, 3 * BAR);
    rig.click(marker);
    rig.keys("cmd-t");
    assert_eq!(rig.project(|p| p.clips().len()), count);
    assert_eq!(rig.sections().len(), 2);
}

#[gpui::test]
fn shift_on_a_selected_section_takes_it_out_unless_it_is_dragged(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    rig.edit(|e| {
        for name in ["A", "B", "C"] {
            e.add_song_section(name, 2 * BAR).unwrap();
        }
    });
    let [a, b, c] = [0, 1, 2].map(|i| rig.global(Arrangement, (2 * i + 1) * BAR));
    let names = |rig: &mut Rig| -> Vec<_> { rig.sections().into_iter().map(|s| s.2).collect() };
    let count = |rig: &mut Rig| match rig.what_is_selected() {
        Selected::Sections(ids) => ids.len(),
        _ => 0,
    };
    rig.click(a);
    rig.cx.simulate_click(b, SHIFT);
    assert_eq!(count(&mut rig), 2);
    // Both go together, whichever one is held.
    rig.drag_with(b, rig_end(c), SHIFT);
    assert_eq!(names(&mut rig), ["C", "A", "B"]);
    rig.keys("cmd-z");
    rig.click(a);
    rig.cx.simulate_click(b, SHIFT);
    rig.cx.simulate_click(b, SHIFT);
    assert_eq!(count(&mut rig), 1);
    rig.cx.simulate_click(a, SHIFT);
    assert_eq!(rig.what_is_selected(), Selected::Nothing);
}

#[gpui::test]
fn markers_can_be_set_while_one_works_on_a_region(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let region = rig.at(BEAT, 0);
    rig.click(region);
    let selected = rig.selected();
    assert_eq!(selected.len(), 1);
    rig.keys("ctrl-alt-'");
    assert_eq!(rig.named_markers().len(), 1);
    assert_eq!(rig.selected(), selected);
}

/// GPUI runs a key binding again as long as its key is held. The markers would lie upon each other
/// and look like one.
#[gpui::test]
fn a_held_key_makes_one_marker(cx: &mut TestAppContext) {
    hold_the_keys_for_markers(true, cx);
}

/// It sends each repeat as a new press. Only the release tells them from the next one.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_key_makes_one_marker_on_x11(cx: &mut TestAppContext) {
    hold_the_keys_for_markers(false, cx);
}

fn hold_the_keys_for_markers(says_it_repeats: bool, cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    #[cfg(target_os = "linux")]
    if !says_it_repeats {
        super::held_keys::as_on_x11(&mut rig);
    }
    let region = rig.at(BEAT, 0);
    rig.click(region);
    let roll = rig.cx.read(|cx| rig.shell.read(cx).roll.focus_handle(cx));
    for in_the_roll in [false, true] {
        if in_the_roll {
            rig.press("p", false);
            rig.frames();
        }
        let has_keys = rig.cx.update(|window, _| roll.is_focused(window));
        assert_eq!(has_keys, in_the_roll);
        for key in ["alt-'", "ctrl-alt-'", "alt-shift-'"] {
            // The next press counts.
            for _ in 0..2 {
                let markers = rig.named_markers().len();
                rig.press(key, false);
                for _ in 0..3 {
                    rig.press(key, says_it_repeats);
                }
                release(&mut rig, key);
                assert_eq!(rig.named_markers().len(), markers + 1, "{key}");
            }
        }
    }
}

#[gpui::test]
fn the_commands_for_markers_find_the_one_at_the_playhead(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    rig.edit(|e| {
        for tick in [0, 2 * BAR, 2 * BAR, 4 * BAR] {
            e.add_marker(tick, "").unwrap();
        }
    });
    // Somebody else deletes the selected one.
    let marker = rig.global(Marker, 5 * BAR);
    rig.click(marker);
    rig.edit(|e| {
        let last = e.project().markers().last().unwrap().id;
        e.delete_markers(&[last]).unwrap();
    });
    assert_eq!(rig.what_is_selected(), Selected::Nothing);
    rig.go_to(0);
    rig.keys("shift-'");
    rig.frames();
    rig.keys("cmd-a");
    rig.enter_text("Intro");
    assert_eq!(rig.named_markers()[0].1, "Intro");

    // Two in one place do not hold it up.
    rig.go_to(3 * BAR);
    rig.keys("alt-,");
    rig.tick();
    assert_eq!(rig.playhead(), 0.0);
    rig.keys("alt-.");
    rig.tick();
    assert_eq!(rig.playhead(), (2 * BAR) as f64);
    rig.keys("alt-,");
    rig.tick();
    assert_eq!(rig.playhead(), 0.0);
}

/// What a keyboard sends for Shift+' has no Shift. With Option, the key of a Mac types Æ, but GPUI
/// still names the sign. On a PC, a key with Alt types nothing.
#[gpui::test]
fn a_marker_is_renamed_and_made_with_shift(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let quote = |modifiers, typed: &str| gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers,
            key: "\"".into(),
            key_char: Some(typed.into()),
        },
        is_held: false,
        prefer_character_input: false,
    };
    let with_alt = if cfg!(target_os = "macos") {
        "Æ"
    } else {
        "\""
    };
    let none = Modifiers::default();
    rig.keys("cmd-a");
    rig.frames();
    // At the first region, and not where the playhead is.
    let start = rig.project(|p| p.clips().map(|clip| clip.start).min().unwrap());
    rig.go_to(start + 2 * BAR);
    rig.keys("cmd-a");
    rig.cx.simulate_event(quote(ALT, with_alt));
    rig.tick();
    let made: Vec<_> = rig.named_markers().iter().map(|it| it.0).collect();
    assert_eq!(made, [start]);
    rig.go_to(start);

    // Musical Typing has a note there.
    rig.keys("cmd-k");
    rig.cx.simulate_event(quote(none, "\""));
    rig.frames();
    assert!(rig.timeline(|t| t.dialog.is_none()));
    rig.keys("cmd-k");

    rig.cx.simulate_event(quote(none, "\""));
    rig.frames();
    assert!(rig.timeline(|t| t.dialog.is_some()));
    // A text field gets the signs themselves.
    rig.keys("cmd-a");
    rig.cx.simulate_event(quote(none, "\""));
    rig.cx.simulate_event(quote(ALT, with_alt));
    rig.enter_text("Intro");
    let named = if cfg!(target_os = "macos") {
        "\"ÆIntro"
    } else {
        "\"Intro"
    };
    assert_eq!(rig.named_markers(), [(start, named.to_owned())]);
}

#[gpui::test]
fn two_clicks_with_the_pencil_make_one_marker(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let timeline = rig.timeline.clone();
    timeline.update(rig.cx, |t, _| t.tool = crate::timeline::Tool::Pencil);
    for (track, tick) in [(Marker, 2 * BAR), (Arrangement, 5 * BAR)] {
        let at = rig.global(track, tick);
        rig.double_click(at);
        rig.frames();
        rig.keys("escape");
    }
    assert_eq!(rig.named_markers().len(), 1);
    assert_eq!(rig.sections().len(), 1);
}

#[gpui::test]
fn typing_a_tempo_changes_the_one_that_was_there(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.edit(|e| {
        (e.add_points(Automated::Tempo, &[(2 * BAR, 90.0)])).unwrap();
    });
    let first = rig.tempo()[0].1;
    let id = rig.project(|p| p.points(Automated::Tempo)[0].id);
    let place = |tick, value| moss_project_model::Point {
        id,
        tick,
        value,
        bend: Default::default(),
    };
    rig.go_to(3 * BAR);
    // Somebody else changes it meanwhile. Return alone leaves that as it is.
    rig.edit_tempo();
    rig.edit(|e| {
        (e.change_points(Automated::Tempo, &[place(2 * BAR, 100.0)], "Change Tempo")).unwrap();
    });
    rig.keys("enter");
    assert_eq!(rig.tempo(), [(0, first, None), (2 * BAR, 100.0, None)]);
    // Or takes it somewhere else.
    rig.edit_tempo();
    rig.edit(|e| {
        e.move_points(Automated::Tempo, &[place(5 * BAR, 100.0)])
            .unwrap()
    });
    rig.enter_text("110");
    assert_eq!(rig.tempo(), [(0, first, None), (5 * BAR, 110.0, None)]);
    // Or deletes it.
    rig.go_to(6 * BAR);
    rig.edit_tempo();
    rig.edit(|e| e.delete_points(Automated::Tempo, &[id]).unwrap());
    rig.enter_text("120.5");
    assert_eq!(rig.tempo(), [(0, first, None)]);
}

#[gpui::test]
fn the_menu_of_the_tempo_means_what_was_clicked_on(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let bpm = |value| Bpm::new(value).unwrap();
    rig.edit(|e| {
        let steps = [(0, 100.0), (2 * BAR, 140.0), (4 * BAR, 100.0)];
        let steps = steps.map(|(tick, tempo)| (tick, bpm(tempo), Some(0.0)));
        e.write_tempo(&steps).unwrap();
    });
    let bends = |rig: &mut Rig| rig.tempo().iter().map(|it| it.2).collect::<Vec<_>>();
    // The handle of the first ramp selects both of its ends.
    let handle = rig.on_tempo(BAR, 120.0);
    rig.click(handle);
    rig.right_click(handle);
    rig.click_widget("Ramp to Next Tempo");
    assert_eq!(bends(&mut rig)[..2], [None, Some(0.0)]);

    // All are selected, and one wants to change the second.
    let [first, second] = [(0, 100.0), (2 * BAR, 140.0)].map(|(t, bpm)| rig.on_tempo(t, bpm));
    rig.click(first);
    rig.cx.simulate_click(second, SHIFT);
    rig.right_click(second);
    rig.click_widget("Enter Tempo…");
    rig.frames();
    rig.keys("cmd-a");
    rig.enter_text("150");
    let tempos: Vec<_> = rig.tempo().iter().map(|it| it.1).collect();
    assert_eq!(tempos, [100.0, 150.0, 100.0]);
}

#[gpui::test]
fn a_new_tempo_point_keeps_a_curved_ramp(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.press("g", false);
    let bpm = |value| Bpm::new(value).unwrap();
    rig.edit(|e| {
        let steps = [(0, bpm(60.0), Some(0.8)), (4 * BAR, bpm(140.0), None)];
        e.write_tempo(&steps).unwrap();
    });
    let heard = |rig: &mut Rig| {
        rig.project(|p| [1, 5, 9, 13].map(|beat| p.tempo().bpm_at((beat * BEAT) as f64).get()))
    };
    let before = heard(&mut rig);
    let there = rig.project(|p| p.tempo().bpm_at((2 * BAR) as f64).get());
    let line = rig.on_tempo(2 * BAR, there);
    rig.right_click(line);
    rig.click_widget("Create Tempo Point");
    assert_eq!(rig.tempo().len(), 3);
    for (old, new) in before.into_iter().zip(heard(&mut rig)) {
        assert!((old - new).abs() < 1e-9, "{old} {new}");
    }
}

impl Rig<'_> {
    fn chords(&mut self) -> Vec<(Ticks, Ticks, String)> {
        self.project(|p| {
            p.chords()
                .iter()
                .map(|c| (c.start, c.length, c.chord.to_string()))
                .collect()
        })
    }

    fn key_at(&mut self, tick: Ticks) -> Point<Pixels> {
        self.global(Signature, tick) + point(px(0.), px(10.))
    }

    fn receive_globals(&mut self) {
        let mut remote = moss_project_model::Editor::in_memory(moss_project_model::Person {
            id: moss_project_model::PersonId::generate(),
            name: "Remote".into(),
            colour: None,
        });
        remote
            .add_chord(0, None, Chord::parse("D").unwrap())
            .unwrap();
        self.edit(|e| e.receive((1..).zip(remote.take_outgoing())).unwrap());
    }
}

#[gpui::test]
fn global_button_and_row_order(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let button = rig.timeline(|t| {
        point(
            t.areas.headers.right() - px(19.),
            t.areas.cycle.top() + px(19.),
        )
    });
    assert!(!rig.timeline(|t| t.globals.is_shown));
    rig.click(button);
    assert_eq!(
        rig.timeline(|t| t.global_rows().map(|r| r.0).collect::<Vec<_>>()),
        [Arrangement, Marker, Tempo, Signature, Chords]
    );
    for row in [Arrangement, Marker, Signature, Chords] {
        assert_eq!(rig.plus(row).x, button.x);
    }
    rig.click(button);
    rig.receive_globals();
    assert!(!rig.timeline(|t| t.globals.is_shown));
}

#[gpui::test]
fn first_shared_chord_reveals_the_rows(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.receive_globals();
    assert!(rig.timeline(|t| t.globals.is_shown));
}

#[gpui::test]
fn a_first_window_shows_existing_sections(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("sections");
    let mut editor = demo::editor(40, 7);
    editor.add_song_section("Verse", BAR).unwrap();
    let session = Session::with_editor(editor, parts.setup()).unwrap();
    let mut rig = Rig::with(session, parts, cx);
    assert!(rig.timeline(|t| t.globals.is_shown));
}

#[gpui::test]
fn a_saved_window_keeps_its_hidden_rows_as_chords_arrive(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("saved");
    let session = Session::with_editor(demo::editor(40, 7), parts.setup()).unwrap();
    let mut rig = Rig::with_window(
        session,
        parts,
        Some(crate::project_window::layout::SavedWindow::default()),
        cx,
    );
    rig.receive_globals();
    assert_eq!(rig.chords().len(), 1);
    assert!(!rig.timeline(|t| t.globals.is_shown));
}

#[gpui::test]
fn only_the_visible_part_of_a_long_song_reaches_the_painter(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        let chord = Chord::parse("Am7").unwrap();
        let changes: Vec<_> = (0..2000).map(|i| (i * BEAT, BEAT, chord)).collect();
        e.write_chords(0..2000 * BEAT, &changes).unwrap();
    });
    let mut shown = Vec::new();
    rig.timeline.update(rig.cx, |t, cx| {
        t.shown_chords(1900 * BEAT + 1, 1903 * BEAT, cx, |c, _| shown.push(c.start));
    });
    assert_eq!(shown, [1900 * BEAT, 1901 * BEAT, 1902 * BEAT]);
}

#[gpui::test]
fn enter_chords_by_hand_and_with_the_buttons(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.go_to(BEAT);
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    assert_eq!(rig.typed(), "C");
    assert_eq!(rig.chords(), [(BEAT, BAR, "C".into())]);
    rig.cx.simulate_input("Am7");
    rig.click_widget("Root-D");
    assert_eq!(rig.typed(), "Dm7");
    rig.click_widget("Type-maj");
    rig.click_widget("Extensions-maj7");
    rig.click_widget("Bass-A");
    assert_eq!(rig.typed(), "Dmaj7/A");
    rig.keys("cmd-a");
    rig.cx.simulate_input("xyzg");
    rig.keys("enter");
    assert!(rig.cx.read(|cx| {
        rig.shell
            .read(cx)
            .entry
            .as_ref()
            .unwrap()
            .field
            .read(cx)
            .is_wrong
    }));
    assert!(rig.timeline(|t| t.globals.is_shown));
    rig.click_widget("Bass-None");
    assert_eq!(rig.typed(), "Dmaj7");
    rig.keys("enter");
    assert_eq!(rig.chords(), [(BEAT, BAR, "Dmaj7".into())]);
    let next = rig.global(Chords, 3 * BAR);
    rig.double_click(next);
    rig.frames();
    rig.keys("escape");
    assert_eq!(rig.chords()[1], (3 * BAR, BAR, "C".into()));
    rig.timeline
        .update(rig.cx, |t, _| t.tool = crate::timeline::Tool::Pencil);
    let gap = rig.global(Chords, 2 * BAR + BEAT);
    rig.click(gap);
    rig.frames();
    rig.enter_text("F#m");
    assert_eq!(rig.chords()[1], (2 * BAR + BEAT, 3 * BEAT, "F#m".into()));
    let at = rig.global(Chords, 5 * BAR);
    rig.right_click(at);
    rig.click_widget("Create Chord");
    rig.frames();
    rig.keys("escape");
    assert_eq!(rig.chords()[3], (5 * BAR, BAR, "C".into()));
}

#[gpui::test]
fn tab_through_four_chords_and_undo_one_at_a_time(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    for name in ["C", "Am7", "Dm", "G7"] {
        rig.cx.simulate_input(name);
        rig.keys(if name == "G7" { "enter" } else { "tab" });
        rig.frames();
    }
    assert_eq!(
        rig.chords(),
        [
            (0, BAR, "C".into()),
            (BAR, BAR, "Am7".into()),
            (2 * BAR, BAR, "Dm".into()),
            (3 * BAR, BAR, "G7".into())
        ]
    );
    for count in (0..4).rev() {
        rig.keys("cmd-z");
        assert_eq!(rig.chords().len(), count);
    }
}

#[gpui::test]
fn tab_can_extend_or_go_back_without_leaving_a_new_chord(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.timeline.update(rig.cx, |t, _| t.grid.snap = Snap::Beat);
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    rig.keys("tab");
    rig.frames();
    assert_eq!(rig.chords(), [(0, BAR, "C".into())]);
    rig.keys("tab");
    rig.frames();
    assert_eq!(rig.chords(), [(0, BAR + BEAT, "C".into())]);
    rig.keys("escape");
    assert_eq!(rig.chords(), [(0, BAR + BEAT, "C".into())]);
    rig.edit(|e| {
        e.add_chord(2 * BAR, None, Chord::parse("Em").unwrap())
            .unwrap();
    });
    let first = rig.global(Chords, BEAT);
    rig.double_click(first);
    rig.frames();
    rig.keys("tab");
    rig.frames();
    assert_eq!(rig.typed(), "Em");
    rig.keys("shift-tab");
    rig.frames();
    assert_eq!(rig.typed(), "C");
    rig.keys("escape");
    assert_eq!(rig.chords().len(), 2);
}

#[gpui::test]
fn only_confirming_a_proposal_extends_the_last_chord(cx: &mut TestAppContext) {
    for action in ["escape", "dialog-cancel", "outside", "enter", "dialog-ok"] {
        let mut rig = Rig::new(cx);
        rig.keys("g");
        let add = rig.plus(Chords);
        rig.click(add);
        rig.frames();
        rig.cx.simulate_input("Am");
        rig.keys("tab");
        rig.frames();
        assert_eq!(rig.typed(), "Am");
        match action {
            "outside" => {
                let dialog = rig.cx.debug_bounds("dialog").unwrap();
                rig.click(dialog.origin - point(px(10.), px(10.)));
            }
            "dialog-cancel" | "dialog-ok" => rig.click_widget(action),
            _ => rig.keys(action),
        }
        rig.frames();
        assert!(rig.shell(|s| s.entry.is_none()), "{action}");
        let confirmed = matches!(action, "enter" | "dialog-ok");
        let length = if confirmed { 2 * BAR } else { BAR };
        assert_eq!(rig.chords(), [(0, length, "Am".into())], "{action}");
        rig.keys("cmd-z");
        let previous = if confirmed { "Am" } else { "C" };
        assert_eq!(rig.chords(), [(0, BAR, previous.into())]);
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_chord_without_changing_other_chords(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.keys("g");
    r.edit(|e| {
        for (tick, name) in [(0, "Am"), (BAR, "D")] {
            e.add_chord(tick, None, Chord::parse(name).unwrap())
                .unwrap();
        }
    });
    let [a, b] = r.project(|p| [p.chords()[0].id, p.chords()[1].id]);
    let [first, second] = [BEAT, BAR + BEAT].map(|tick| r.global(Chords, tick));
    r.click(first);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Chords([a, b].into()));
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_click(second, Modifiers::control());
    assert_eq!(r.what_is_selected(), Selected::Chords([a].into()));
    r.right_click(second);
    assert!(r.shell(|s| s.open_popup).is_some());
}

#[gpui::test]
fn move_copy_and_resize_chords_only_on_release(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        for (t, c) in [(0, "Am"), (BAR, "D")] {
            e.add_chord(t, None, Chord::parse(c).unwrap()).unwrap();
        }
    });
    let [a, b, c] = [0, 1, 3].map(|i| rig.global(Chords, i * BAR + BEAT));
    rig.click(a);
    rig.cx.simulate_click(b, SHIFT);
    let before = rig.chords();
    rig.drag_moves(b, c, Modifiers::default());
    assert_eq!(rig.chords(), before);
    rig.cx
        .simulate_mouse_up(c, MouseButton::Left, Modifiers::default());
    assert_eq!(
        rig.chords(),
        [(2 * BAR, BAR, "Am".into()), (3 * BAR, BAR, "D".into())]
    );
    rig.drag_with(c, b, ALT);
    assert_eq!(rig.chords().len(), 4);
    rig.cx.simulate_click(c, ALT);
    rig.tick();
    assert_eq!(rig.playhead(), (3 * BAR) as f64);
    let edge = rig.global(Chords, BAR);
    rig.drag(edge, b);
    assert_eq!(
        &rig.chords()[..2],
        &[
            (0, BAR + BEAT, "Am".into()),
            (BAR + BEAT, 3 * BEAT, "D".into())
        ]
    );
    rig.drag(b, edge);
    assert_eq!(rig.chords()[..2], before);
    let end = rig.global(Chords, 4 * BAR);
    let to = rig.global(Chords, 5 * BAR);
    rig.drag(end, to);
    assert_eq!(rig.chords()[3], (3 * BAR, 2 * BAR, "D".into()));
}

#[gpui::test]
fn a_slip_on_a_chord_off_the_grid_makes_no_edit(cx: &mut TestAppContext) {
    for part in [0, BEAT, BAR] {
        let mut cx = cx.clone();
        let mut rig = Rig::new(&mut cx);
        rig.keys("g");
        let start = BAR + 100 * T;
        rig.edit(|e| {
            e.add_chord(start, Some(BAR), Chord::parse("Am").unwrap())
                .unwrap();
        });
        let from = rig.global(Chords, start + part);
        check_small_time_drags(&mut rig, from, |r| {
            let (start, length, _) = r.chords()[0];
            if part == BAR { start + length } else { start }
        });
    }
}

#[gpui::test]
fn dragging_chords_requires_every_span_to_stay_in_place(cx: &mut TestAppContext) {
    for change in ["move", "resize", "delete", "symbol"] {
        let mut rig = Rig::new(cx);
        rig.keys("g");
        rig.edit(|e| {
            e.add_chord(0, None, Chord::parse("Am").unwrap()).unwrap();
            e.add_chord(BAR, None, Chord::parse("D").unwrap()).unwrap();
        });
        let [a, b, to] = [0, 1, 3].map(|i| rig.global(Chords, i * BAR + BEAT));
        rig.click(a);
        rig.cx.simulate_click(b, SHIFT);
        rig.drag_moves(b, to, Modifiers::default());
        rig.edit(|e| {
            let first = e.project().chords()[0].id;
            let grabbed = e.project().chords()[1].id;
            match change {
                "move" => e.move_chords(&[first], 5 * BAR).unwrap(),
                "resize" => e.resize_chord(first, 0, BEAT).unwrap(),
                "delete" => e.delete_chords(&[first]).unwrap(),
                _ => {
                    e.set_chord(first, Chord::parse("G").unwrap()).unwrap();
                    e.set_chord(grabbed, Chord::parse("C").unwrap()).unwrap();
                    e.add_chord(5 * BAR, None, Chord::parse("F").unwrap())
                        .unwrap();
                }
            }
        });
        let before = rig.chords();
        assert_eq!(rig.timeline(|t| t.gesture.is_some()), change == "symbol");
        if change == "symbol" {
            rig.keys("cmd-a");
            rig.timeline.update(rig.cx, |t, cx| {
                assert!(t.chord_tag(cx).unwrap().1.starts_with("C "));
                let mut shown = Vec::new();
                t.shown_chords(0, 8 * BAR, cx, |c, moving| {
                    if moving {
                        shown.push(c.start);
                    }
                });
                assert_eq!(shown, [2 * BAR, 3 * BAR]);
            });
        }
        rig.cx
            .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        if change == "symbol" {
            assert_eq!(
                rig.chords(),
                [
                    (2 * BAR, BAR, "G".into()),
                    (3 * BAR, BAR, "C".into()),
                    (5 * BAR, BAR, "F".into())
                ]
            );
        } else {
            assert_eq!(rig.chords(), before, "{change}");
        }
    }
}

#[gpui::test]
fn chord_clipboard_and_locators(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.add_chord(0, None, Chord::parse("Bb7").unwrap()).unwrap();
    });
    let a = rig.global(Chords, BEAT);
    rig.click(a);
    rig.keys("cmd-c");
    rig.go_to(2 * BAR);
    rig.keys("cmd-v");
    assert_eq!(rig.chords()[1], (2 * BAR, BAR, "Bb7".into()));
    rig.keys("cmd-a u");
    assert_eq!(rig.cycle(), (0, 3 * BAR, true));
    rig.keys("cmd-x");
    assert!(rig.chords().is_empty());
    rig.go_to(BAR);
    rig.keys("cmd-v");
    assert_eq!(
        rig.chords(),
        [(BAR, BAR, "Bb7".into()), (3 * BAR, BAR, "Bb7".into())]
    );
    rig.keys("backspace");
    assert!(rig.chords().is_empty());
}

#[gpui::test]
fn pasting_chords_reveals_the_selection(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.add_chord(0, None, Chord::parse("G").unwrap()).unwrap();
    });
    let at = rig.global(Chords, BEAT);
    rig.click(at);
    rig.keys("cmd-c");
    rig.go_to(BAR);
    for hide_all in [true, false] {
        if hide_all {
            rig.keys("g");
        } else {
            rig.timeline
                .update(rig.cx, |t, cx| t.toggle_global_track(Chords, cx));
        }
        assert!(!rig.timeline(|t| t.globals.shows(Chords)));
        rig.keys("cmd-v");
        assert!(rig.timeline(|t| t.globals.shows(Chords)));
        let id = rig.project(|p| p.chords()[1].id);
        assert_eq!(rig.what_is_selected(), Selected::Chords([id].into()));
        rig.keys("backspace");
        assert_eq!(rig.chords(), [(0, BAR, "G".into())]);
    }
}

#[gpui::test]
fn zoom_and_play_follow_the_selected_global_range(cx: &mut TestAppContext) {
    for row in [Chords, Arrangement, Marker] {
        let mut rig = Rig::new(cx);
        rig.keys("g");
        rig.edit(|e| {
            e.add_chord(BAR, None, Chord::parse("C").unwrap()).unwrap();
            e.add_song_section("Intro", BAR).unwrap();
            e.add_song_section("Verse", BAR).unwrap();
            e.add_marker(BAR, "A").unwrap();
            e.add_marker(2 * BAR, "B").unwrap();
        });
        let at = rig.global(row, BAR + BEAT);
        rig.click(at);
        let before = rig.timeline(|t| t.viewport);
        rig.keys("z");
        let (view, width) = rig.timeline(|t| (t.viewport, f32::from(t.areas.lanes.size.width)));
        assert!((0.0..0.05 * width).contains(&view.x_of(BAR as f64)));
        assert!((0.9 * width..=width).contains(&view.x_of((2 * BAR) as f64)));
        rig.keys("z");
        assert_eq!(rig.timeline(|t| t.viewport), before);
        rig.keys("shift-space");
        assert!(rig.is_playing());
        assert_eq!(rig.playhead(), BAR as f64);
    }
}

#[gpui::test]
fn key_changes_use_the_lower_lane_and_the_lcd(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        for at in [0, BAR, 2 * BAR] {
            e.add_chord(at, None, Chord::parse("C").unwrap()).unwrap();
        }
        e.set_key(2 * BAR, KeySignature::parse("F"), false).unwrap();
    });
    let place = rig.key_at(BAR + BEAT * 2);
    rig.double_click(place);
    rig.frames();
    rig.enter_text("D");
    assert_eq!(
        rig.chords(),
        [
            (0, BAR, "C".into()),
            (BAR, BAR, "D".into()),
            (2 * BAR, BAR, "C".into())
        ]
    );
    rig.go_to(BAR + BEAT);
    rig.click_widget("lcd-key");
    rig.frames();
    assert_eq!(rig.typed(), "D");
    rig.click_widget("transpose-chords");
    rig.click_widget("Mode-Minor");
    assert_eq!(rig.typed(), "Dm");
    rig.enter_text("Bbm");
    assert_eq!(rig.project(|p| p.keys().at(BAR).to_string()), "Bbm");
    assert_eq!(rig.chords()[1].2, "D");
    let key = rig.key_at(BAR) + point(px(8.), px(0.));
    let to = rig.key_at(3 * BAR) + point(px(8.), px(0.));
    rig.drag(key, to);
    assert_eq!(rig.project(|p| p.keys().at(3 * BAR).to_string()), "Bbm");
    assert_eq!(rig.signatures().len(), 1);
    rig.keys("backspace");
    assert_eq!(rig.project(|p| p.keys().at(3 * BAR).to_string()), "F");
    let add = rig.plus(Signature);
    rig.click(add);
    rig.frames();
    rig.click_widget("Key Signature Change at Playhead…");
    rig.frames();
    rig.enter_text("Em");
    assert_eq!(rig.project(|p| p.keys().at(BAR).to_string()), "Em");
    let start = rig.key_at(0) + point(px(6.), px(0.));
    rig.click(start);
    rig.keys("backspace");
    assert_eq!(rig.project(|p| p.keys().at(0)), KeySignature::default());
}

#[gpui::test]
fn the_c_of_a_song_without_a_key_has_to_be_chosen(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let chosen = |rig: &mut Rig| rig.project(|p| p.keys().chosen_at(0));
    rig.click_widget("lcd-key");
    rig.frames();
    assert_eq!(rig.typed(), "C");
    rig.keys("escape");
    assert_eq!(chosen(&mut rig), None);
    rig.click_widget("lcd-key");
    rig.frames();
    rig.keys("enter");
    assert_eq!(chosen(&mut rig), Some(KeySignature::default()));
    // Now it is as any other one.
    let steps = rig.project(|p| p.keys().clone());
    rig.click_widget("lcd-key");
    rig.frames();
    rig.edit(|e| e.set_key(0, KeySignature::parse("F"), false).unwrap());
    rig.keys("enter");
    assert_eq!(chosen(&mut rig), KeySignature::parse("F"));
    assert_ne!(rig.project(|p| p.keys().clone()), steps);
    rig.keys("cmd-z cmd-z");
    assert_eq!(chosen(&mut rig), None);
}

#[gpui::test]
fn section_moves_its_chord_and_keeps_its_colour(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.add_song_section("Intro", BAR).unwrap();
        e.add_song_section("Verse", BAR).unwrap();
        e.add_marker(0, "").unwrap();
        e.add_chord(0, None, Chord::parse("C").unwrap()).unwrap();
    });
    for row in [Arrangement, Marker] {
        let at = rig.global(row, BEAT);
        rig.right_click(at);
        rig.click_widget("Color");
        rig.frames();
        rig.click_widget("Blue");
    }
    let a = rig.global(Arrangement, BEAT);
    let b = rig.global(Arrangement, 2 * BAR + BEAT);
    rig.drag(a, b);
    assert_eq!(rig.chords(), [(BAR, BAR, "C".into())]);
    assert_eq!(
        rig.project(|p| [p.song_sections()[1].colour, p.markers()[0].colour]),
        [Some(0x5288d8); 2]
    );
}

#[gpui::test]
fn a_deleted_chord_cannot_come_back_on_release_or_confirmation(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let at = rig.global(Chords, BEAT);
    let to = rig.global(Chords, BAR + BEAT);
    for dialog in [false, true] {
        rig.edit(|e| {
            e.add_chord(0, None, Chord::parse("Am").unwrap()).unwrap();
        });
        if dialog {
            rig.double_click(at);
            rig.frames();
            rig.cx.simulate_input("C");
        } else {
            rig.drag_moves(at, to, ALT);
        }
        rig.edit(|e| {
            e.delete_chords(&[e.project().chords()[0].id]).unwrap();
        });
        if dialog {
            // No letter reaches the key commands. M would mute a track.
            rig.frames();
            let before = rig.project(|p| p.clone());
            rig.keys("m 7 / a tab");
            assert_eq!(rig.typed(), "Cm7/a");
            rig.click_widget("dialog-ok");
            assert_eq!(rig.project(|p| p.clone()), before);
            let notice = rig.cx.read(|cx| {
                let banner = rig.document.read(cx).notices.banner();
                banner.unwrap().text.clone()
            });
            assert_eq!(notice, "This chord was deleted.");
        }
        assert!(rig.shell(|s| s.entry.is_none()));
        assert!(rig.timeline(|t| t.gesture.is_none()));
        rig.cx.simulate_mouse_up(to, MouseButton::Left, ALT);
        assert!(rig.chords().is_empty());
        assert_eq!(rig.what_is_selected(), Selected::Nothing);
    }
}

#[gpui::test]
fn a_chord_that_an_undo_brings_back_can_be_typed_again(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.add_chord(0, None, Chord::parse("Am").unwrap()).unwrap();
    });
    let at = rig.global(Chords, BEAT);
    rig.double_click(at);
    rig.frames();
    rig.cx.simulate_input("D");
    rig.edit(|e| {
        e.delete_chords(&[e.project().chords()[0].id]).unwrap();
    });
    rig.frames();
    rig.keys("m");
    rig.document.update(rig.cx, |w, cx| w.undo(cx));
    rig.frames();
    rig.keys("7 enter");
    assert!(rig.shell(|s| s.entry.is_none()));
    assert_eq!(rig.chords()[0].2, "Dm7");
}

#[gpui::test]
fn the_signature_menu_and_pencil_use_the_bar_under_the_pointer(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let place = rig.key_at(2 * BAR + BEAT);
    rig.right_click(place);
    rig.click_widget("Key Signature Change Here…");
    rig.frames();
    assert!(rig.cx.debug_bounds("transpose-chords").is_none());
    rig.click_widget("Key-F♯");
    rig.keys("enter");
    let count = |rig: &mut Rig| rig.project(|p| p.keys().iter().len());
    assert_eq!(count(&mut rig), 2);
    rig.timeline
        .update(rig.cx, |t, _| t.tool = crate::timeline::Tool::Pencil);
    let at = rig.key_at(3 * BAR + BEAT);
    rig.click(at);
    rig.frames();
    rig.enter_text("F#");
    assert_eq!(count(&mut rig), 2);
    let at = rig.key_at(2 * BAR) + point(px(7.), px(0.));
    rig.right_click(at);
    rig.click_widget("Delete");
    assert_eq!(count(&mut rig), 1);
    rig.keys("cmd-z");
    assert_eq!(count(&mut rig), 2);
    rig.keys("cmd-z");
    assert_eq!(count(&mut rig), 1);
}

#[gpui::test]
fn a_new_key_in_a_local_edit_does_not_rearrange_the_window(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.click_widget("lcd-key");
    rig.frames();
    rig.enter_text("F#m");
    assert!(!rig.timeline(|t| t.globals.is_shown));
    rig.keys("g");
    let plus = rig.plus(Chords);
    rig.click(plus);
    rig.frames();
    assert_eq!(rig.typed(), "F♯m");
    rig.keys("escape");
    rig.cx.simulate_resize(size(px(1120.), px(600.)));
    rig.frames();
    assert!(rig.cx.debug_bounds("lcd-signature").is_some());
    assert!(rig.cx.debug_bounds("lcd-key").is_none());
}

#[gpui::test]
fn a_copy_previews_both_sides_of_a_cut_before_release(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.add_chord(0, Some(BAR), Chord::parse("D").unwrap())
            .unwrap();
        e.add_chord(2 * BAR, Some(3 * BAR), Chord::parse("G").unwrap())
            .unwrap();
    });
    let a = rig.global(Chords, BEAT);
    let b = rig.global(Chords, 3 * BAR + BEAT);
    rig.drag_moves(a, b, ALT);
    let mut shown = Vec::new();
    rig.timeline.update(rig.cx, |t, cx| {
        t.shown_chords(2 * BAR + BEAT, 5 * BAR, cx, |c, _| {
            shown.push((c.start, c.length, c.chord.to_string()))
        });
    });
    shown.sort();
    assert_eq!(
        shown,
        [
            (2 * BAR, BAR, "G".into()),
            (3 * BAR, BAR, "D".into()),
            (4 * BAR, BAR, "G".into())
        ]
    );
    assert_eq!(rig.chords().len(), 2);
    rig.cx.simulate_mouse_up(b, MouseButton::Left, ALT);
    assert_eq!(rig.chords()[1..], shown);
    rig.keys("cmd-z");
    assert_eq!(rig.chords().len(), 2);
}

#[gpui::test]
fn changing_a_chord_elsewhere_keeps_a_tab_proposal(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    rig.keys("tab");
    rig.frames();
    let mut other = moss_project_model::Editor::in_memory(moss_project_model::Person {
        id: moss_project_model::PersonId::generate(),
        name: "Remote".into(),
        colour: None,
    });
    rig.edit(|e| {
        let base: Vec<_> = (1..).zip(e.unsent().cloned()).collect();
        other.receive(base.clone()).unwrap();
        e.receive(base).unwrap();
        let id = e.project().chords()[0].id;
        other.set_chord(id, Chord::parse("E7").unwrap()).unwrap();
        e.receive((e.seen() + 1..).zip(other.take_outgoing()))
            .unwrap();
    });
    assert_eq!(rig.typed(), "C");
    rig.keys("enter");
    assert_eq!(rig.chords(), [(0, BAR, "E7".into())]);
}

#[gpui::test]
fn a_chord_edit_follows_a_move_and_resize(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    rig.cx.simulate_input("Am7");
    rig.edit(|e| {
        let id = e.project().chords()[0].id;
        e.resize_chord(id, 0, 2 * BAR).unwrap();
    });
    assert_eq!(rig.typed(), "Am7");
    rig.edit(|e| {
        let id = e.project().chords()[0].id;
        e.move_chords(&[id], BAR).unwrap();
    });
    assert_eq!(rig.typed(), "Am7");
    rig.keys("tab");
    rig.frames();
    rig.enter_text("D7");
    assert_eq!(
        rig.chords(),
        [(BAR, 2 * BAR, "Am7".into()), (3 * BAR, BAR, "D7".into())]
    );
}

#[gpui::test]
fn a_tab_proposal_keeps_its_text_when_another_chord_arrives(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    rig.keys("tab");
    rig.frames();
    rig.cx.simulate_input("F");
    rig.edit(|e| {
        e.add_chord(BAR + BEAT, None, Chord::parse("G").unwrap())
            .unwrap();
    });
    assert_eq!(rig.typed(), "F");
    rig.keys("enter");
    assert_eq!(
        rig.chords(),
        [
            (0, BAR, "C".into()),
            (BAR, BEAT, "F".into()),
            (BAR + BEAT, BAR, "G".into())
        ]
    );
}

#[gpui::test]
fn a_chord_at_the_proposed_start_keeps_its_length_and_identity(cx: &mut TestAppContext) {
    for change in [false, true] {
        let mut rig = Rig::new(cx);
        rig.keys("g");
        let add = rig.plus(Chords);
        rig.click(add);
        rig.frames();
        rig.keys("tab");
        rig.frames();
        if change {
            rig.cx.simulate_input("Am");
        }
        rig.edit(|e| {
            e.add_chord(BAR, Some(BEAT), Chord::parse("F").unwrap())
                .unwrap();
        });
        let id = rig.project(|p| p.chords()[1].id);
        assert_eq!(rig.typed(), if change { "Am" } else { "C" });
        rig.keys("enter");
        assert_eq!(rig.project(|p| p.chords()[1].id), id);
        let name = if change { "Am" } else { "F" };
        assert_eq!(
            rig.chords(),
            [(0, BAR, "C".into()), (BAR, BEAT, name.into())]
        );
    }
}

#[gpui::test]
fn deleting_the_chord_before_a_proposal_discards_the_proposal(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    rig.keys("tab");
    rig.frames();
    rig.cx.simulate_input("Am");
    rig.edit(|e| e.delete_chords(&[e.project().chords()[0].id]).unwrap());
    rig.keys("m");
    assert_eq!(rig.typed(), "Amm");
    rig.keys("enter");
    assert!(rig.shell(|s| s.entry.is_none()));
    assert!(rig.chords().is_empty());
}

#[gpui::test]
fn only_new_text_replaces_a_changed_symbol(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let add = rig.plus(Chords);
    rig.click(add);
    rig.frames();
    let change = |rig: &mut Rig, symbol| {
        rig.edit(|e| {
            let id = e.project().chords()[0].id;
            e.set_chord(id, Chord::parse(symbol).unwrap()).unwrap();
        })
    };
    change(&mut rig, "D");
    assert_eq!(rig.typed(), "C");
    rig.keys("enter");
    assert_eq!(rig.chords()[0].2, "D");
    rig.click(add);
    rig.frames();
    rig.cx.simulate_input("G");
    change(&mut rig, "F");
    assert_eq!(rig.typed(), "G");
    rig.keys("enter");
    assert_eq!(rig.chords()[0].2, "G");
}

#[gpui::test]
fn a_key_elsewhere_does_not_cancel_a_new_key(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    let at = rig.key_at(BAR + BEAT);
    rig.double_click(at);
    rig.frames();
    rig.cx.simulate_input("Am");
    rig.edit(|e| e.set_key(0, KeySignature::parse("F"), false).unwrap());
    assert_eq!(rig.typed(), "Am");
    rig.keys("enter");
    assert_eq!(rig.project(|p| p.keys().at(BAR).to_string()), "Am");
}

#[gpui::test]
fn a_signature_that_somebody_deletes_stays_deleted(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.keys("g");
    rig.edit(|e| {
        e.set_key(BAR, KeySignature::parse("D"), false).unwrap();
        e.set_signature(BAR, TimeSignature::new(3, 4)).unwrap();
    });
    let key = rig.key_at(BAR) + point(px(6.), px(0.));
    let time = rig.in_signature_track(BAR) + point(px(6.), px(0.));
    rig.double_click(key);
    rig.frames();
    rig.edit(|e| e.set_key(BAR, KeySignature::parse("F"), false).unwrap());
    assert_eq!(rig.typed(), "D");
    rig.keys("enter");
    assert_eq!(rig.project(|p| p.keys().at(BAR).to_string()), "F");
    rig.double_click(time);
    rig.frames();
    rig.edit(|e| e.set_signature(BAR, TimeSignature::new(6, 8)).unwrap());
    assert_eq!(rig.typed(), "3/4");
    rig.keys("enter");
    assert_eq!(rig.signatures()[1].1, TimeSignature::new(6, 8).unwrap());
    rig.double_click(key);
    rig.frames();
    rig.edit(|e| e.set_key(BAR, None, false).unwrap());
    rig.enter_text("Am");
    assert!(rig.shell(|s| s.entry.is_none()));
    assert!(rig.project(|p| p.keys().starting_at(BAR).is_none()));
    rig.double_click(time);
    rig.frames();
    rig.edit(|e| e.set_signature(BAR, None).unwrap());
    rig.enter_text("5/4");
    assert!(rig.shell(|s| s.entry.is_none()));
    assert!(rig.project(|p| p.bars().signature_at(BAR).is_none()));
}

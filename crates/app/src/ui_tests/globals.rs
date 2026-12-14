//! The tracks that belong to the whole song: its sections, markers and tempo.

use super::*;
use crate::globals::GlobalTrack::{self, Arrangement, Marker, Tempo};
use crate::globals::Selected;
use moss_model::{Automated, Bpm, TempoPoint};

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

    fn on_tempo(&mut self, tick: Ticks, bpm: f64) -> Point<Pixels> {
        let timeline = self.timeline.clone();
        self.cx.update(|_, cx| {
            timeline.update(cx, |t, cx| {
                let lane = t.tempo_lane(cx).unwrap();
                t.tempo_place(&lane, tick as f64, bpm)
            })
        })
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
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
                .undo_label(moss_model::UndoScope::Edits)
                .unwrap()
                .to_owned()
        };
        rig.cx.read(label)
    };
    assert_eq!(label(&mut rig), "Rename Marker");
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
    assert_eq!(rows(&mut rig), [Marker, GlobalTrack::Signature]);
    rig.keys("shift-cmd-t");
    assert_eq!(rows(&mut rig), [Marker, GlobalTrack::Signature, Tempo]);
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
    fn edit(&mut self, edit: impl FnOnce(&mut moss_model::Editor)) {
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
    let place = |tick, value| moss_model::Point { id, tick, value };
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

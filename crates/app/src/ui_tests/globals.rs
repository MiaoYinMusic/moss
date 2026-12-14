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

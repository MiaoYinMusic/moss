//! Test stack selection and reordering.

use super::*;
use crate::widgets::theme;
use moss_project_model::StackKind;

#[gpui::test]
fn stack_keys_and_disclosure_share_focus_with_the_mixer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(0, Modifiers::default());
    r.pick(
        1,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    let selected = r.tracks();
    r.press("shift-cmd-d", false);
    r.click_and_draw("folder-stack");
    r.click_widget("create-stack");
    let main = r.selected_track();
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), selected);
    r.press("down", false);
    assert_eq!(r.selected_track(), selected[0]);
    let arrow = r.header(0, 15., 39.);
    r.click(arrow);
    assert_eq!(r.selected_track(), main);
    r.press("down", false);
    assert_ne!(r.selected_track(), selected[0]);
    r.press("up", false);
    r.press("shift-cmd-u", false);
    assert!(r.project(|p| p.track(main).is_none()));
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.stack_kind(main)), Some(StackKind::Folder));
}

#[gpui::test]
fn a_closed_overview_moves_only_in_time(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (home, start) = r.clip(DRUMS);
    r.pick(1, Modifiers::default());
    r.press("shift-cmd-g", false);
    let sum = r.selected_track();
    assert_eq!(r.project(|p| p.stack_kind(sum)), Some(StackKind::Summing));
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    let from = r.at(start + TICKS_PER_QUARTER, 1);
    r.click(from);
    assert!(r.selected().contains(&DRUMS));
    let to = r.at(start + 3 * TICKS_PER_QUARTER, 3);
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS), (home, start + 2 * TICKS_PER_QUARTER));
    r.press("cmd-z", false);
    r.double_click(from);
    r.press("down", false);
    assert_eq!(r.selected_track(), home);
}

#[gpui::test]
fn drop_into_a_closed_stack_and_back_out_at_the_left_edge(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    let drums = r.selected_track();
    r.press("shift-cmd-h", false);
    let main = r.selected_track();
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.pick(2, Modifiers::default());
    let bass = r.selected_track();
    let from = r.header(2, 40., 30.);
    let onto = r.header(1, 40., 39.);
    r.drag(from, onto);
    r.tick();
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), [drums, bass]);
    assert_eq!(r.selected_track(), main);
    r.click(arrow);
    let from = r.header(3, 40., 30.);
    let out = r.header(3, 10., 77.);
    r.drag(from, out);
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), [drums]);
    assert_eq!(r.project(|p| p.track(bass).unwrap().stack), None);
}

pub(super) fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Default::default()
    }
}

pub(super) fn stack(r: &mut Rig, first: usize, last: usize) -> TrackId {
    r.pick(first, Modifiers::default());
    if first != last {
        r.pick(last, shift());
    }
    r.press("shift-cmd-g", false);
    r.selected_track()
}

/// The colors of all that is drawn in the row of a track, without its texts.
fn painted(r: &mut Rig, row: usize) -> Vec<gpui::Hsla> {
    let bounds = r.cx.read(|cx| {
        let t = r.timeline.read(cx);
        let lane = t.lane_bounds(row);
        gpui::Bounds::from_corners(
            point(t.areas.headers.left(), lane.top()),
            lane.bottom_right(),
        )
    });
    r.cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        let of_row = quads.iter().filter(|quad| {
            let at = quad.bounds.map(|v| px(v.0 / scale));
            bounds.contains(&at.origin) && bounds.contains(&at.center())
        });
        of_row
            .filter_map(|quad| quad.background.as_solid())
            .collect()
    })
}

/// How much of that has a color, beside the buttons that are on.
fn colored(r: &mut Rig, row: usize) -> usize {
    let colors = painted(r, row).into_iter();
    colors
        .filter(|color| color.s > 0.15 && color.a > 0. && *color != theme::mute())
        .count()
}

#[gpui::test]
fn a_muted_folder_is_gray_with_everything_in_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(0, Modifiers::default());
    r.pick(1, shift());
    r.press("shift-cmd-h", false);
    let main = r.selected_track();
    assert_eq!(r.project(|p| p.stack_kind(main)), Some(StackKind::Folder));
    let rows = |r: &mut Rig| [0, 1, 2, 3].map(|row| colored(r, row));
    let before = rows(&mut r);
    assert!(before.iter().all(|&count| count > 0), "{before:?}");

    // Of its fader.
    let is_bright =
        |r: &mut Rig| [0, 1, 2, 3].map(|row| painted(r, row).contains(&theme::handle()));
    assert_eq!(is_bright(&mut r), [true; 4]);

    let mute = r.header(0, 78., 52.);
    r.click(mute);
    assert_eq!(rows(&mut r), [0, 0, 0, before[3]]);
    assert_eq!(is_bright(&mut r), [false, false, false, true]);
    r.click(mute);
    assert_eq!(rows(&mut r), before);

    let own = r.header(1, 78., 52.);
    r.click(own);
    let [folder, muted, other, outside] = rows(&mut r);
    assert_eq!([other, outside], before[2..]);
    assert!(folder > 0 && muted < before[1], "{muted}");
    r.click(own);

    let triangle = r.header(0, 15., 39.);
    r.click(triangle);
    let closed = [0, 1].map(|row| colored(&mut r, row));
    assert!(closed[0] > 0);
    r.click(mute);
    assert_eq!([0, 1].map(|row| colored(&mut r, row)), [0, closed[1]]);
}

/// In a folder of 200 tracks inside of a muted Summing Stack, asking for each row took 6 ms.
#[gpui::test]
fn a_frame_asks_once_for_the_bar_of_a_stack(cx: &mut TestAppContext) {
    use crate::timeline::regions::BARS_ASKED;

    let mut r = Rig::new(cx);
    stack(&mut r, 0, 2);
    BARS_ASKED.set(0);
    r.cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(BARS_ASKED.get(), 1);
}

#[gpui::test]
fn a_track_heard_past_its_muted_stack_keeps_its_color(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = stack(&mut r, 0, 1);
    let inside = r.project(|p| p.subtracks(main).to_vec());
    let before = [0, 1, 2].map(|row| colored(&mut r, row));
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.set_output(&inside[1..], Some(TrackId::OUTPUT))?;
            e.mute_tracks(&[main], true)
        })
        .unwrap();
    });
    let [_, silent, heard] = [0, 1, 2].map(|row| colored(&mut r, row));
    // The bar of the stack beside it is gray.
    assert_eq!((silent, heard), (0, before[2] - 1));

    let triangle = r.header(0, 15., 39.);
    r.click(triangle);
    assert!(colored(&mut r, 0) > 0, "also in the overview");
}

/// It shows the same until it is told of a change, and a solo changes nothing in the song.
#[gpui::test]
fn the_audio_editor_is_gray_while_its_track_is_silent(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.look_for_sounds();
    let lane = r.header(1, 40., 20.);
    r.click(lane);
    r.press("e", false);
    let editor = r.shell(|s| s.audio.clone());
    let wave = |r: &mut Rig| {
        r.tick();
        (r.cx).read(|cx| editor.read(cx).regions()[0].colors.wave)
    };
    let before = wave(&mut r);
    let solo = r.header(2, 103., 52.);
    r.click(solo);
    assert_eq!(wave(&mut r), theme::text_dim());
    r.click(solo);
    assert_eq!(wave(&mut r), before);
}

pub(super) fn ben_edits(r: &mut Rig, edit: impl FnOnce(&mut moss_project_model::Editor)) {
    use moss_project_model::{Clock, Editor, Person, PersonId};
    let (here, count) = r.document.read_with(r.cx, |w, _| {
        let editor = w.session().editor();
        let here: Vec<_> = editor.unsent().cloned().collect();
        (here, editor.changes_since(0).count() as u64)
    });
    let ben = Person {
        id: PersonId::from_raw(77),
        name: "Ben".into(),
        colour: None,
    };
    // Each time another one, or his next change would count as known.
    let mut ben = Editor::with_session(ben, 77 + count, Clock::system());
    ben.receive((1..).zip(here)).unwrap();
    edit(&mut ben);
    let new = ben.take_outgoing();
    r.document.update(r.cx, |w, cx| {
        let numbers = 100_000 * (1 + count)..;
        w.edit(cx, |e| e.receive(numbers.zip(new))).unwrap();
    });
    r.tick();
    r.frames();
}

#[gpui::test]
fn an_unsteady_press_does_not_change_the_mix_or_send_an_edit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    stack(&mut r, 1, 2);
    let before = r.project(Clone::clone);
    let sent = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().editor().unsent().count())
    };
    let count = sent(&r);
    let wobble = |r: &mut Rig, row, x, y| {
        let p = r.header(row, x, y);
        r.drag(p, p + point(px(4.), px(0.)));
        assert!(r.project(|p| p == &before), "row {row} at {y}");
        assert_eq!(sent(r), count);
        assert!(r.cx.read(|cx| r.document.read(cx).notices.banner().is_none()));
    };
    wobble(&mut r, 4, 80., 20.);
    wobble(&mut r, 1, 40., 60.);
    r.pick(4, MOUSE_COMMAND);
    wobble(&mut r, 1, 40., 20.);
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    wobble(&mut r, 1, 40., 39.);
}

#[gpui::test]
fn a_selected_stack_and_its_children_do_not_count_as_drop_targets(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = stack(&mut r, 3, 4);
    r.pick(1, Modifiers::default());
    r.pick(3, MOUSE_COMMAND);
    let (from, to) = (r.header(1, 40., 39.), r.header(3, 40., 10.));
    r.drag(from, to);
    let [synth, drums, bass, guitar, keys, strings] = [1, 2, 3, 4, 5, 6].map(TrackId::from_raw);
    let order = r.project(|p| {
        p.tracks_in_order()[..7]
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()
    });
    assert_eq!(order, [synth, bass, drums, main, guitar, keys, strings]);
}

#[gpui::test]
fn a_drop_follows_the_track_above_when_ben_groups_the_pair(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [synth, drums, vocals] = [1, 2, 7].map(TrackId::from_raw);
    let (from, to) = (r.header(6, 40., 39.), r.header(1, 40., 10.));
    r.drag_moves(from, to, Modifiers::default());
    ben_edits(&mut r, |e| {
        e.create_track_stack(&[synth, drums], StackKind::Folder, "")
            .unwrap();
    });
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(
        r.project(|p| p.subtracks(p.tracks_in_order()[0].id).to_vec()),
        [synth, vocals, drums]
    );
}

#[gpui::test]
fn folding_repositions_takes_and_automation_before_the_next_click(cx: &mut TestAppContext) {
    use moss_project_model::Automated;
    let mut r = Rig::new(cx);
    let [guitar, keys] = [4, 5].map(TrackId::from_raw);
    let main = stack(&mut r, 1, 2);
    r.pick(4, Modifiers::default());
    r.press("ctrl-cmd-f", false);
    r.press("a", false);
    r.timeline.update(r.cx, |t, cx| {
        t.toggle_automation_lanes(guitar, cx);
        t.add_automation_lane(guitar, cx);
    });
    r.frames();
    r.tick();
    let heights = |r: &mut Rig, row| r.timeline(|t| (t.takes_height(row), t.lanes_below(row)));
    let open = heights(&mut r, 4);
    assert!(open.0 > 0. && open.1 > open.0);
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    assert_eq!(heights(&mut r, 2), open);
    let lane = r.cx.read(|cx| {
        let editor = r.document.read(cx).session().editor();
        r.timeline.read(cx).automation_lanes(2, guitar, editor)[1]
    });
    let at = point(r.at(TICKS_PER_WHOLE, 0).x, lane.bounds.center().y);
    r.double_click(at);
    assert_eq!(r.project(|p| p.points(Automated::Volume(keys)).len()), 0);
    assert!(!r.project(|p| p.points(lane.of).is_empty()));
    r.tick();
    r.document
        .update(r.cx, |w, cx| w.toggle_stack(main, true, false, cx));
    assert_eq!(heights(&mut r, 4), open);
    assert_eq!(heights(&mut r, 2), (0., 0.));
}

#[gpui::test]
fn paste_keeps_the_real_tracks_across_stack_disclosure(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [drums, bass] = [2, 3].map(TrackId::from_raw);
    let main = stack(&mut r, 1, 2);
    let arrow = r.header(1, 15., 39.);
    for closed in [false, true] {
        if closed {
            let block = r.at(10, 1);
            r.click(block);
        } else {
            let (a, b) = (r.at(10, 2), r.at(10, 3));
            r.click(a);
            r.cx.simulate_click(b, shift());
        }
        r.press("cmd-c", false);
        r.click(arrow);
        if closed {
            r.pick(2, Modifiers::default());
        }
        assert_eq!(r.selected_track(), if closed { drums } else { main });
        r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.seek(400 * TICKS_PER_WHOLE))
        });
        r.press("cmd-v", false);
        let tracks: Vec<_> = r.selected().iter().map(|&c| r.clip(c).0).collect();
        assert_eq!(tracks, [drums, bass]);
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn paste_onto_a_closed_stack_goes_behind_the_original_inside(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let drums = TrackId::from_raw(2);
    let main = stack(&mut r, 1, 2);
    // Copied from the open stack, and from the closed one.
    for row in [2, 1] {
        let region = r.at(10, row);
        r.click(region);
        let original = r.selected();
        let end = r.project(|p| {
            let clips = original.iter().map(|&id| p.clip(id).unwrap());
            clips.map(|c| c.repeats_until).max().unwrap()
        });
        r.press("cmd-c", false);
        if row == 2 {
            let arrow = r.header(1, 15., 39.);
            r.click(arrow);
        }
        assert_eq!(r.selected_track(), main);
        r.document
            .update(r.cx, |w, cx| w.with_session(cx, |s| s.seek(10)));
        r.press("cmd-v", false);
        let places: Vec<_> = r.selected().iter().map(|&id| r.clip(id)).collect();
        assert!(places.contains(&(drums, end)), "{places:?}, not at {end}");
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn a_moved_original_leaves_its_place_in_a_closed_stack(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [drums, bass] = [2, 3].map(TrackId::from_raw);
    stack(&mut r, 1, 2);
    let region = r.at(10, 2);
    r.click(region);
    r.press("cmd-c", false);
    let clip = r.selected()[0];
    r.document.update(r.cx, |w, cx| {
        let target = moss_project_model::ClipTarget {
            clip,
            track: bass,
            start: 0,
        };
        w.edit(cx, |e| e.move_clips(&[target])).unwrap();
    });
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.document
        .update(r.cx, |w, cx| w.with_session(cx, |s| s.seek(10)));
    r.press("cmd-v", false);
    let pasted = r.selected()[0];
    assert_eq!(r.clip(pasted), (drums, 10));
}

fn closed_drums(r: &mut Rig) -> TrackId {
    let main = stack(r, 1, 1);
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    main
}

#[gpui::test]
fn shift_toggles_a_block_and_a_drag_keeps_the_whole_selection(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let blocks = r.cx.read(|cx| r.document.read(cx).overview(main));
    let blocks = &blocks.blocks;
    let (a, b) = (r.at(10, 1), r.at(blocks[1].start + 10, 1));
    r.click(a);
    r.cx.simulate_click(b, shift());
    r.cx.simulate_click(b, shift());
    assert_eq!(r.selected(), blocks[0].clips);
    r.cx.simulate_click(b, shift());
    let bass = r.at(TICKS_PER_QUARTER, 2);
    r.cx.simulate_click(bass, shift());
    let before: Vec<_> = r
        .selected()
        .into_iter()
        .map(|id| (id, r.clip(id)))
        .collect();
    assert_eq!(
        before.len(),
        blocks[0].clips.len() + blocks[1].clips.len() + 1
    );
    // Start on the overview and on an ordinary region. Both moves cross a row.
    for (from, tick, row) in [(a, 10, 3), (bass, TICKS_PER_QUARTER, 1)] {
        let to = r.at(4 * TICKS_PER_WHOLE + tick, row);
        r.drag(from, to);
        for &(id, (home, start)) in &before {
            assert_eq!(r.clip(id), (home, start + 4 * TICKS_PER_WHOLE));
        }
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn a_block_has_a_region_menu_and_keeps_the_other_selected_regions(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let block = r.at(10, 1);
    let bass = r.at(TICKS_PER_QUARTER, 2);
    r.click(block);
    r.cx.simulate_click(bass, shift());
    let before = r.selected();
    assert_eq!(before.len(), 2);
    r.right_click(block);
    assert_eq!(r.selected(), before);
    assert_eq!(r.selected_track(), main);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
}

#[gpui::test]
fn return_deletes_the_selected_track_and_undo_restores_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (row, key, region) in [(0, "down", DRUMS), (1, "up", MIDI)] {
        let (track, start) = r.clip(region);
        r.pick(row, Modifiers::default());
        r.press(key, false);
        assert_eq!(r.selected_track(), track);
        let focus = r.cx.update(|window, cx| window.focused(cx)).unwrap();
        r.press(".", false);
        let playhead = r.playhead();
        assert!(playhead > 0.);

        r.press("cmd-backspace", false);
        r.frames();
        assert!(r.is_shown("confirm-delete"));
        r.press("enter", false);
        r.frames();
        assert!(!r.is_shown("confirm-delete"));
        r.press("enter", true);
        assert_eq!(r.playhead(), playhead);
        assert!(r.cx.update(|window, _| focus.is_focused(window)));
        r.project(|p| {
            assert!(p.track(track).is_none());
            assert!(p.clip(region).is_none());
        });

        r.press("cmd-z", false);
        assert!(r.project(|p| p.track(track).is_some()));
        assert_eq!(r.clip(region), (track, start));
    }
}

#[gpui::test]
fn only_a_fresh_unmodified_return_confirms_delete_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(0, Modifiers::default());
    let (track, start) = r.clip(MIDI);
    let focus = r.cx.update(|window, cx| window.focused(cx)).unwrap();
    r.press("cmd-backspace", false);
    r.frames();
    for (key, held) in [("enter", true), ("shift-enter", false), ("escape", true)] {
        r.press(key, held);
        r.frames();
        assert!(r.is_shown("confirm-delete"), "{key}, held: {held}");
        assert_eq!(r.clip(MIDI), (track, start));
    }

    r.press("escape", false);
    r.frames();
    assert!(!r.is_shown("confirm-delete"));
    assert_eq!(r.selected_track(), track);
    assert_eq!(r.clip(MIDI), (track, start));
    assert!(r.cx.update(|window, _| focus.is_focused(window)));

    r.press("cmd-backspace", false);
    r.frames();
    assert!(r.is_shown("confirm-delete"));
    r.press("enter", false);
    r.frames();
    assert!(!r.is_shown("confirm-delete"));
    assert!(r.project(|p| p.track(track).is_none() && p.clip(MIDI).is_none()));
}

#[gpui::test]
fn delete_leaves_a_late_arrival_playing_outside_the_stack(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [drums, vocals] = [2, 7].map(TrackId::from_raw);
    let main = stack(&mut r, 1, 1);
    r.press("cmd-backspace", false);
    ben_edits(&mut r, |e| {
        e.move_tracks_to(&[vocals], Some(main), None).unwrap()
    });
    let named = r.timeline(|t| match &t.dialog {
        Some(crate::project_window::track_dialogs::Dialog::Delete(ids)) => ids.clone(),
        _ => panic!("the question disappeared"),
    });
    assert_eq!(named, [main, drums]);
    r.press("enter", false);
    r.frames();
    assert!(!r.is_shown("confirm-delete"));
    r.project(|p| {
        assert!(p.track(main).is_none() && p.track(drums).is_none());
        let voice = p.track(vocals).unwrap();
        assert_eq!((voice.stack, voice.output), (None, Some(TrackId::OUTPUT)));
        assert_eq!(p.clips_on(vocals).count(), 5);
    });
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.subtracks(main).to_vec()), [drums, vocals]);
}

#[gpui::test]
fn arrow_keys_and_select_all_include_visible_blocks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let blocks = r.cx.read(|cx| r.document.read(cx).overview(main));
    let blocks = &blocks.blocks;
    for (key, i) in [("right", 0), ("right", 1), ("left", 0)] {
        r.press(key, false);
        assert_eq!(r.selected(), blocks[i].clips);
    }
    r.press("cmd-a", false);
    assert_eq!(r.selected().len(), 40);
}

#[gpui::test]
fn changing_track_height_anchors_the_selected_overview(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    closed_drums(&mut r);
    let block = r.at(10, 1);
    r.click(block);
    r.press("cmd-down", false);
    assert_eq!(r.at(10, 1).y, block.y);
}

#[gpui::test]
fn a_marquee_from_below_the_tracks_focuses_the_visible_main_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let (mut from, to) = (r.at(TICKS_PER_QUARTER, 8), r.at(10, 1));
    // The window is too short for a whole row under the tracks when a menu
    // bar takes room in it.
    let lanes = r.cx.read(|cx| r.timeline.read(cx).areas.lanes);
    from.y = from.y.min(lanes.bottom() - px(2.));
    r.drag(from, to);
    assert!(r.selected().contains(&DRUMS));
    assert_eq!(r.selected_track(), main);
}

#[gpui::test]
fn a_new_track_above_the_drop_does_not_push_the_drop_up_one_row(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [synth, drums, bass, vocals] = [1, 2, 3, 7].map(TrackId::from_raw);
    let (from, to) = (r.header(6, 40., 39.), r.header(2, 40., 10.));
    r.drag_moves(from, to, Modifiers::default());
    ben_edits(&mut r, |e| {
        e.add_track(TrackKind::Audio, "Lead", Some(synth)).unwrap();
    });
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(
        r.project(|p| p.tracks_in_order()[2..5]
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()),
        [drums, vocals, bass]
    );
}

#[gpui::test]
fn moving_an_ordinary_region_skips_the_hidden_rows(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Leave the destination empty so the return drag hits the same region.
    r.document.update(r.cx, |w, cx| {
        let ids: Vec<_> = w
            .project()
            .clips_on(TrackId::from_raw(5))
            .map(|c| c.id)
            .collect();
        w.edit(cx, |e| e.delete_clips(&ids)).unwrap();
    });
    stack(&mut r, 2, 3);
    let arrow = r.header(2, 15., 39.);
    r.click(arrow);
    let (from, to) = (r.at(TICKS_PER_QUARTER, 1), r.at(TICKS_PER_QUARTER, 3));
    r.drag(from, to);
    assert_eq!(r.clip(DRUMS).0, TrackId::from_raw(5));
    r.drag(to, from);
    assert_eq!(r.clip(DRUMS).0, TrackId::from_raw(2));
}

#[gpui::test]
fn the_timeline_steps_from_a_child_selected_in_the_independent_mixer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let [drums, bass] = [2, 3].map(TrackId::from_raw);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().follow_stacks(false);
        w.select_track(drums, cx);
    });
    r.press("shift-down", false);
    assert_eq!(r.tracks(), [main, bass]);
    r.document.update(r.cx, |w, cx| w.select_track(drums, cx));
    r.press("down", false);
    assert_eq!(r.selected_track(), bass);
}

/// Where each region is and how long it is.
fn places(r: &mut Rig) -> std::collections::BTreeMap<ClipId, (TrackId, Ticks, Ticks)> {
    r.project(|p| {
        let clips = p.clips();
        clips
            .map(|c| (c.id, (c.track, c.start, c.length)))
            .collect()
    })
}

/// Whatever is selected while the button is down.
#[gpui::test]
fn a_drag_moves_what_was_held_at_the_press(cx: &mut TestAppContext) {
    let option = Modifiers {
        alt: true,
        ..Default::default()
    };
    let none = Modifiers::default();
    for (what, modifiers) in [
        ("one", none),
        ("three", none),
        ("a trim", none),
        ("a stretch", option),
        ("a closed stack", none),
    ] {
        // Another one is also selected when a recording lands.
        for key in ["cmd-a", "down", "another"] {
            let mut cx = cx.clone();
            let mut r = Rig::new(&mut cx);
            if what == "a closed stack" {
                closed_drums(&mut r);
            }
            if what == "three" {
                r.document.update(r.cx, |w, cx| {
                    let track = w.project().clip(DRUMS).unwrap().track;
                    let ids = w.project().clips_on(track).map(|c| c.id).take(3);
                    let ids = ids.collect();
                    w.select(Some(track), ids, cx);
                });
                r.frames();
            }
            let (from, to) = if matches!(what, "a trim" | "a stretch") {
                // Its lower right corner.
                let end = r.project(|p| p.clip(MIDI).unwrap().end()) - 32 * T;
                let low = point(px(0.), px(36.));
                (r.at(end, 0) + low, r.at(end - BAR / 4, 0) + low)
            } else {
                (r.at(BAR / 8, 1), r.at(BAR + BAR / 8, 1))
            };
            let before = places(&mut r);
            r.drag_moves(from, from + (to - from) * 0.5, modifiers);
            let mut held = r.selected();
            assert_eq!(what == "three", held.len() == 3, "{what}: {held:?}");
            if key == "another" {
                r.document.update(r.cx, |w, cx| {
                    let other = w.project().clips().find(|c| !held.contains(&c.id));
                    let (track, id) = other.map(|c| (c.track, c.id)).unwrap();
                    w.select(Some(track), vec![id], cx);
                });
            } else {
                r.press(key, false);
            }
            r.frames();
            assert_ne!(r.selected(), held, "{what}, {key}");
            r.cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
            r.cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
            r.frames();
            let after = places(&mut r);
            let changed = before.iter().filter(|(id, place)| after[id] != **place);
            let mut changed: Vec<_> = changed.map(|(id, _)| *id).collect();
            changed.sort_unstable();
            held.sort_unstable();
            assert_eq!(changed, held, "{what}, {key}");
            assert_eq!(after.len(), before.len());
        }
    }
}

/// Rows can come and go while the button is down and the mouse is still.
#[gpui::test]
fn a_region_lands_on_the_track_under_the_pointer(cx: &mut TestAppContext) {
    use moss_project_model::TrackKind::Audio;

    for what in [
        "Ben adds one above",
        "Ben deletes one above",
        "undo takes one away above",
        "redo brings one back above",
        "a stack above is closed",
        "a stack above is opened",
    ] {
        let mut cx = cx.clone();
        let mut r = Rig::new(&mut cx);
        let add_first = |e: &mut moss_project_model::Editor, name: &str| {
            let new = e.add_track(Audio, name, None).unwrap();
            let first = e.project().tracks_in_order()[0].id;
            e.move_tracks(&[new], Some(first)).unwrap();
            new
        };
        let ids = r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(
                    "Add Tracks",
                    |e| Ok(["One", "Two"].map(|n| add_first(e, n))),
                )
            })
            .unwrap()
        });
        r.frames();
        if what.starts_with("a stack") {
            stack(&mut r, 0, 1);
            // The next window gets the same key.
            super::question::release(&mut r, "shift-cmd-g");
            if what.ends_with("opened") {
                let arrow = r.header(0, 15., 39.);
                r.click(arrow);
            }
        } else if what.starts_with("undo") || what.starts_with("redo") {
            r.document.update(r.cx, |w, cx| {
                w.edit(cx, |e| e.group("Add Track", |e| Ok(add_first(e, "Three"))))
                    .unwrap()
            });
            if what.starts_with("redo") {
                r.press("cmd-z", false);
            }
        }
        r.frames();
        // All tracks below it are for audio.
        let (home, start) = r.clip(DRUMS);
        let row_of = |r: &mut Rig, id| {
            let rows = r.document.read_with(r.cx, |w, _| {
                let rows = w.session().visible_tracks(false);
                rows.iter().map(|t| t.id).collect::<Vec<_>>()
            });
            rows.iter().position(|t| *t == id).unwrap()
        };
        let row = row_of(&mut r, home);
        let (from, to) = (r.at(start + BAR / 8, row), r.at(start + BAR / 8, row + 2));
        r.drag_moves(from, to, Modifiers::default());
        let aimed = r.timeline(|t| t.preview[0].track);
        assert_ne!(aimed, home, "{what}");
        match what {
            "Ben adds one above" => ben_edits(&mut r, |e| {
                add_first(e, "Ben");
            }),
            "Ben deletes one above" => ben_edits(&mut r, |e| e.delete_tracks(&[ids[0]]).unwrap()),
            "undo takes one away above" => r.press("cmd-z", false),
            "redo brings one back above" => r.press("shift-cmd-z", false),
            _ => {
                let main = r.project(|p| p.tracks_in_order()[0].id);
                r.document
                    .update(r.cx, |w, cx| w.toggle_stack(main, false, false, cx));
            }
        }
        r.frames();
        let under = r.timeline.read_with(r.cx, |t, cx| t.track_under(to, cx));
        let under = under.unwrap();
        assert_ne!(under, aimed, "{what}: the rows have not moved");
        let shown = r.timeline(|t| t.preview.iter().map(|c| c.track).collect::<Vec<_>>());
        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        r.frames();
        let landed = r.clip(DRUMS).0;
        assert_eq!((shown, landed), (vec![under], under), "{what}");
    }
}

#[gpui::test]
fn a_drag_to_a_track_that_is_deleted_moves_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let before = r.clip(DRUMS);
    let audio = r.project(|p| {
        let kinds = p.tracks_in_order().into_iter().map(|t| (t.id, t.kind));
        kinds.collect::<Vec<_>>()
    });
    // Another one comes up under the pointer.
    assert_eq!(
        [audio[2].1, audio[3].1],
        [moss_project_model::TrackKind::Audio; 2]
    );
    let (from, to) = (r.at(BAR / 8, 1), r.at(BAR / 8, 2));
    r.drag_moves(from, to, Modifiers::default());
    assert_eq!(r.timeline(|t| t.preview[0].track), audio[2].0);
    ben_edits(&mut r, |e| e.delete_tracks(&[audio[2].0]).unwrap());
    assert!(r.timeline(|t| t.gesture.is_none() && t.preview.is_empty()));
    assert_eq!(r.told().as_deref(), Some("This track has been deleted."));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.frames();
    assert_eq!(r.clip(DRUMS), before);
    assert_eq!(r.told(), None);
    // Of a region that goes with its track, nobody has chosen another track.
    let to = r.at(BAR + BAR / 8, 1);
    r.drag_moves(from, to, Modifiers::default());
    ben_edits(&mut r, |e| e.delete_tracks(&[before.0]).unwrap());
    assert!(r.timeline(|t| t.gesture.is_none() && t.preview.is_empty()));
    assert_eq!(r.told(), None);
}

/// What else is selected can lie in a closed stack, which moves only in time.
#[gpui::test]
fn select_all_does_not_keep_a_region_on_its_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    stack(&mut r, 3, 3);
    super::question::release(&mut r, "shift-cmd-g");
    let arrow = r.header(3, 15., 39.);
    r.click(arrow);
    let (from, to) = (r.at(BAR / 8, 1), r.at(BAR / 8, 2));
    r.drag_moves(from, to, Modifiers::default());
    r.press("cmd-a", false);
    let is_hidden = |w: &crate::project_window::workspace::Workspace, id: &ClipId| {
        let track = w.project().clip(*id).unwrap().track;
        w.session().visible_parent(track, false) != track
    };
    let ids = r.selected();
    let hidden = (r.document).read_with(r.cx, |w, _| ids.iter().any(|id| is_hidden(w, id)));
    assert!(hidden, "nothing of the closed stack is selected");
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.frames();
    assert_eq!(r.clip(DRUMS).0, r.project(|p| p.tracks_in_order()[2].id));
}

/// Nobody has moved the mouse or let go of the key when the drag is worked out again.
#[gpui::test]
fn a_copy_stays_a_copy_when_the_rows_change(cx: &mut TestAppContext) {
    let option = Modifiers {
        alt: true,
        ..Default::default()
    };
    let mut r = Rig::new(cx);
    let before = places(&mut r);
    let (from, to) = (r.at(BAR / 8, 1), r.at(BAR / 8, 2));
    r.drag_moves(from, to, option);
    ben_edits(&mut r, |e| {
        let new = e.add_track(moss_project_model::TrackKind::Audio, "Ben", None);
        let first = e.project().tracks_in_order()[0].id;
        e.move_tracks(&[new.unwrap()], Some(first)).unwrap();
    });
    r.cx.simulate_mouse_up(to, MouseButton::Left, option);
    r.frames();
    let after = places(&mut r);
    assert_eq!(after.len(), before.len() + 1);
    assert!(before.iter().all(|(id, place)| after[id] == *place));
}

/// The lanes of its takes go with a track, and what lies below comes up by more than a row.
#[gpui::test]
fn a_drag_follows_the_rows_also_when_the_selection_changes_first(cx: &mut TestAppContext) {
    use moss_project_model::{FileHash, NewTake, NewTakes, TrackKind::Audio};

    let mut r = Rig::new(cx);
    let folder = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.group("Record", |e| {
                let new = e.add_track(Audio, "Takes", None)?;
                let first = e.project().tracks_in_order()[0].id;
                e.move_tracks(&[new], Some(first))?;
                let pass = |index: usize| NewTake {
                    start: 0,
                    end: BAR,
                    frame: (index * 96_000) as f64,
                };
                let takes = NewTakes {
                    file: FileHash([77; 32]),
                    frames: 6 * 96_000,
                    bpm: e.project().bpm(),
                    takes: (0..6).map(pass).collect(),
                };
                Ok((new, e.record_takes(new, &takes, "")?))
            })
        })
        .unwrap()
    });
    r.timeline
        .update(r.cx, |t, cx| t.show_takes(&folder.1, true, cx));
    r.frames();
    assert!(r.timeline(|t| t.takes_height(0)) > 0.);
    let (from, to) = (r.at(BAR / 8, 2), r.at(BAR / 8, 3));
    r.drag_moves(from, to, Modifiers::default());
    r.document.update(r.cx, |w, cx| {
        w.select(Some(folder.0), folder.1.clone(), cx);
        w.edit(cx, |e| e.delete_tracks(&[folder.0])).unwrap();
    });
    let under = r.timeline.read_with(r.cx, |t, cx| t.track_under(to, cx));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.frames();
    assert_eq!(r.clip(DRUMS).0, under.unwrap());
}

/// A click is no drag, also if somebody else edits the song in the middle of it.
#[gpui::test]
fn a_press_that_does_not_move_moves_nothing_when_the_rows_change(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let before = r.clip(DRUMS);
    let from = r.at(BAR / 8, 1);
    r.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    ben_edits(&mut r, |e| {
        let new = e.add_track(moss_project_model::TrackKind::Audio, "Ben", None);
        let first = e.project().tracks_in_order()[0].id;
        e.move_tracks(&[new.unwrap()], Some(first)).unwrap();
    });
    r.cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
    r.frames();
    assert_eq!(r.clip(DRUMS), before);
}

#[gpui::test]
fn closed_stacks_keep_their_blocks_until_an_edit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let (track, _) = r.clip(DRUMS);
    r.tick();
    let overview = |r: &Rig| r.cx.read(|cx| r.document.read(cx).overview(main));
    let before = overview(&r);
    r.frames();
    assert!(Rc::ptr_eq(&before, &overview(&r)));

    let copy = |start| ClipTarget {
        clip: DRUMS,
        track,
        start,
    };
    let mine = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.copy_clips(&[copy(30 * BAR)], true))
            .unwrap()[0]
    });
    assert_eq!(overview(&r).blocks.last().unwrap().clips, [mine]);
    r.document.update(r.cx, |w, cx| w.undo(cx));
    let undone = overview(&r);
    assert_eq!(undone.blocks.len(), before.blocks.len());
    assert!(!undone.blocks.iter().any(|b| b.clips.contains(&mine)));

    let mut bens = None;
    ben_edits(&mut r, |e| {
        bens = Some(e.copy_clips(&[copy(40 * BAR)], true).unwrap()[0]);
    });
    assert_eq!(overview(&r).blocks.last().unwrap().clips, [bens.unwrap()]);

    r.document.update(r.cx, |w, cx| {
        let ids = w
            .with_session(cx, |s| s.edit(|e| e.copy_clips(&[copy(50 * BAR)], true)))
            .unwrap();
        assert_eq!(w.overview(main).blocks.last().unwrap().clips, ids);
    });

    let (first, second) = (r.at(10, 1), r.at(before.blocks[1].start + 10, 1));
    r.click(first);
    assert!(overview(&r).blocks[0].is_selected);
    r.click(second);
    assert!(!overview(&r).blocks[0].is_selected);
    assert!(overview(&r).blocks[1].is_selected);
    r.press("left", false);
    assert!(overview(&r).blocks[0].is_selected);
    assert!(!overview(&r).blocks[1].is_selected);
}

/// Whatever moves many of them at once, and also in the frame before the next tick.
#[gpui::test]
fn a_closed_stack_shows_the_regions_that_the_song_has_now(cx: &mut TestAppContext) {
    use moss_project_model::ChangeId;

    let mut r = alternatives::demo_song(cx);
    let main = closed_drums(&mut r);
    let shown = |w: &Workspace, _: &gpui::App| {
        let project = w.project();
        let clips = |track| project.clips_on(track);
        let there = project.descendants(main).flat_map(clips);
        let mut there: Vec<_> = there.map(|c| (c.start, c.id, c.repeats_until)).collect();
        there.sort_unstable();
        let mut rest = &there[..];
        for block in &w.overview(main).blocks {
            let here = rest.split_off(..block.clips.len()).unwrap();
            assert!(here.iter().map(|c| c.1).eq(block.clips.iter().copied()));
            assert_eq!(block.start, here[0].0);
            assert_eq!(Some(block.end), here.iter().map(|c| c.2).max());
            assert!(rest.first().is_none_or(|next| next.0 > block.end));
        }
        assert_eq!(rest, []);
        there
    };
    let mut seen = vec![r.document.read_with(r.cx, shown)];
    let mut look = |r: &Rig, place: usize| {
        let now = r.document.read_with(r.cx, shown);
        match seen.get(place) {
            Some(same) => assert!(now == *same, "not as after step {place}"),
            None => {
                assert!(Some(&now) != seen.last(), "nothing has changed");
                seen.push(now);
            }
        }
    };
    let edit = |r: &mut Rig, edit: &dyn Fn(&mut moss_project_model::Editor)| {
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                edit(e);
                Ok(())
            })
            .unwrap();
        });
    };
    let last_step = |r: &Rig| {
        let last = |w: &Workspace| w.session().editor().history().last().unwrap().id;
        r.document.read_with(r.cx, |w, _| last(w))
    };

    let verse = std::cell::Cell::default();
    edit(&mut r, &|e| {
        verse.set(Some(e.add_song_section("Verse", 2 * BAR).unwrap()));
        e.add_song_section("Chorus", 2 * BAR).unwrap();
    });
    look(&r, 0);
    let before = last_step(&r);
    edit(&mut r, &|e| {
        e.move_song_sections(&[verse.get().unwrap()], None).unwrap();
    });
    look(&r, 1);
    edit(&mut r, &|e| e.go_back_to(before).unwrap());
    look(&r, 0);
    r.document.update(r.cx, |w, cx| w.undo(cx));
    look(&r, 1);
    edit(&mut r, &|e| {
        let first = e.project().clips_on(e.project().clip(DRUMS).unwrap().track);
        let first = first.min_by_key(|clip| clip.start).unwrap().id;
        e.delete_clips(&[first]).unwrap();
    });
    look(&r, 2);
    let slow = r
        .document
        .read_with(r.cx, |w, _| w.session().editor().alternative());
    r.open_alternative(ChangeId::MAIN);
    assert!(
        r.project(|p| p.track(main).is_none()),
        "it is only in the other"
    );
    r.open_alternative(slow);
    look(&r, 2);
}

#[gpui::test]
fn a_block_lights_up_for_a_region_that_is_not_its_first(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let overview = |r: &Rig| r.cx.read(|cx| r.document.read(cx).overview(main));
    let before = overview(&r);
    let [first, second] = &before.blocks[..2] else {
        panic!("two blocks");
    };
    // Dragged until it touches the one before it, the second block becomes a part of it.
    let from = r.at(second.start + 10, 1);
    let to = r.at(first.end + 10, 1);
    r.drag(from, to);
    r.frames();
    assert_eq!(r.selected(), second.clips);
    let block = overview(&r).blocks[0].clone();
    assert_eq!(block.clips, [&first.clips[..], &second.clips].concat());
    assert!(block.is_selected);
}

#[gpui::test]
fn a_frame_looks_only_at_what_it_shows_of_a_closed_stack(cx: &mut TestAppContext) {
    use crate::timeline::paint::colors;
    use crate::timeline::regions::OVERVIEW_LOOKS;

    let mut r = Rig::new(cx);
    let main = closed_drums(&mut r);
    let (track, _) = r.clip(DRUMS);
    // One block of a hundred bars, of which one sees four.
    r.document.update(r.cx, |w, cx| {
        let targets: Vec<_> = (0..200)
            .map(|n| ClipTarget {
                clip: DRUMS,
                track,
                start: n * BAR / 2,
            })
            .collect();
        w.edit(cx, |e| e.copy_clips(&targets, true)).unwrap();
        assert_eq!(w.overview(main).blocks[0].clips.len(), 205);
    });
    r.timeline.update(r.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.fit_time(8 * BAR..12 * BAR, extent);
        cx.notify();
    });
    r.frames();
    OVERVIEW_LOOKS.set(0);
    r.cx.update(|window, cx| window.draw(cx).clear(cx));
    let looks = OVERVIEW_LOOKS.get();
    assert!((1..60).contains(&looks), "{looks} looks before the drag");

    let (from, to) = (r.at(9 * BAR, 1), r.at(11 * BAR, 1));
    r.drag_moves(from, to, Modifiers::default());
    let (shadow, ink) = r.cx.read(|cx| {
        let t = r.timeline.read(cx);
        let project = r.document.read(cx).project();
        let lane = t.lane_bounds(1);
        let x = |tick: Ticks| lane.left() + px(t.viewport.x_of(tick as f64));
        let shadow = t
            .preview
            .iter()
            .find(|moved| {
                let original = project.clip(moved.id).unwrap();
                x(original.repeats_until) < lane.left() - px(2.)
                    && x(moved.repeats_until) > lane.left() + px(2.)
                    && x(moved.start) < lane.right() - px(2.)
            })
            .expect("an offscreen region moves into view");
        let bounds = gpui::Bounds::from_corners(
            point(x(shadow.start), lane.top() + px(4.)),
            point(x(shadow.repeats_until), lane.bottom() - px(4.)),
        )
        .intersect(&lane);
        let stack = project.track(main).unwrap();
        let ink = colors(stack.created, stack.colour, false).wave.opacity(0.4);
        (bounds, ink)
    });
    OVERVIEW_LOOKS.set(0);
    r.cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(window.painted_quads().iter().any(|q| {
            let bounds = q.bounds.map(|v| px(v.0 / window.scale_factor()));
            q.background.as_solid() == Some(ink)
                && (bounds.left() - shadow.left()).abs() < px(1.)
                && (bounds.right() - shadow.right()).abs() < px(1.)
                && (bounds.top() - shadow.top()).abs() < px(1.)
                && (bounds.bottom() - shadow.bottom()).abs() < px(1.)
        }));
    });
    let looks = OVERVIEW_LOOKS.get();
    assert!((1..60).contains(&looks), "{looks} looks during the drag");
    r.press("escape", false);
}

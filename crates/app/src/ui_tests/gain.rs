//! Region gain in the Tracks area, with the demo's in-memory waveforms.

use super::stacks::ben_edits;
use super::*;
use crate::timeline::Tool;
use crate::timeline::takes::TAKE_HEIGHT;
use crate::widgets::theme;
use gpui::{Bounds, CursorStyle};
use moss_project_model::{FadeType, Loop, UndoScope};

const BASS: ClipId = ClipId::from_raw(0x1002);
const GUITAR: ClipId = ClipId::from_raw(0x1003);

fn gain(r: &mut Rig, id: ClipId) -> f64 {
    r.project(|p| p.clip(id).unwrap().gain_db)
}

fn heard(r: &Rig, id: ClipId) -> f64 {
    r.cx.read(|cx| {
        let w = r.document.read(cx);
        w.session().region_gain(w.project().clip(id).unwrap())
    })
}

fn history(r: &Rig) -> usize {
    r.cx.read(|cx| r.document.read(cx).session().editor().history().len())
}

fn select(r: &mut Rig, ids: &[ClipId]) {
    let track = r.clip(ids[0]).0;
    r.document
        .update(r.cx, |w, cx| w.select(Some(track), ids.to_vec(), cx));
    r.frames();
}

fn hover(r: &mut Rig, at: Point<Pixels>) -> Option<CursorStyle> {
    r.cx.simulate_mouse_move(at, None, Modifiers::default());
    r.frames();
    r.timeline(|t| t.cursor)
}

// At the default height, six dB plus the three points before the drag starts.
fn up(at: Point<Pixels>) -> Point<Pixels> {
    at - point(px(0.), px(9.2))
}

fn release(r: &mut Rig, at: Point<Pixels>) {
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    r.frames();
}

#[gpui::test]
fn closing_the_song_keeps_the_region_gains_in_a_hand(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let path = r.parts.song();
    r.document
        .update(r.cx, |w, _| w.session_mut().save_as(&path).unwrap());
    r.click_widget("tool-gain");
    select(&mut r, &[DRUMS, BASS]);
    let at = r.at(BAR / 4, 1);
    let steps = history(&r);
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, DRUMS), 6.);
    assert_eq!(heard(&r, BASS), 6.);
    assert_eq!(history(&r), steps);
    let mut reopened = r.close_and_reopen();
    assert_eq!(reopened.editor().history().len(), steps + 1);
    for id in [DRUMS, BASS] {
        assert_eq!(reopened.project().clip(id).unwrap().gain_db, 6.);
    }
    reopened.undo(UndoScope::Edits).unwrap();
    assert_eq!(reopened.project().clip(DRUMS).unwrap().gain_db, 0.);
    assert_eq!(reopened.project().clip(BASS).unwrap().gain_db, 0.);
}

#[gpui::test]
fn three_regions_share_one_named_step_and_leave_pinned_notes_alone(cx: &mut TestAppContext) {
    use moss_project_model::{FileHash, NewVersion, RenderFingerprint};
    let mut r = Rig::new(cx);
    let pinned = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let c = e.project().clip(MIDI).unwrap();
            let version = e.publish_version(NewVersion {
                source: c.source,
                is_cut: false,
                slots: vec![],
                file: FileHash([7; 32]),
                recipe: RenderFingerprint {
                    full: [1; 32],
                    without_tempo: [2; 32],
                },
                gain: 1.,
                bpm: e.project().bpm(),
                beat_zero: 0,
                frames: 48000,
                length: c.length,
            })?;
            e.pin_version(MIDI, Some(version))?;
            e.set_clip_gain(&[BASS], -3.27)?;
            e.set_clip_gain(&[GUITAR], 4.)?;
            Ok(version)
        })
        .unwrap()
    });
    r.click_widget("tool-gain");
    select(&mut r, &[MIDI, DRUMS, BASS, GUITAR]);
    let at = r.at(BAR / 4, 1);
    let gains = |r: &mut Rig| [MIDI, DRUMS, BASS, GUITAR].map(|id| gain(r, id));
    let before = gains(&mut r);
    let unsent = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().editor().unsent().count())
    };
    let pending = unsent(&r);
    let steps = history(&r);
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, BASS), 2.73);
    assert_eq!(heard(&r, MIDI), 0.);
    assert_eq!(gains(&mut r), before);
    assert_eq!(unsent(&r), pending);
    assert_eq!(history(&r), steps);
    release(&mut r, up(at));
    assert_eq!(history(&r), steps + 1);
    r.cx.read(|cx| {
        let w = r.document.read(cx);
        assert_eq!(
            w.session().editor().undo_label(UndoScope::Edits),
            Some("Change Region Gain")
        );
        assert_eq!(w.project().clip(MIDI).unwrap().pinned, Some(pinned));
    });
    let after = [0., 6., 2.73, 10.];
    assert_eq!(gains(&mut r), after);
    r.press("cmd-z", false);
    assert_eq!(gains(&mut r), before);
    assert_eq!(heard(&r, DRUMS), 0.);
    r.press("cmd-shift-z", false);
    assert_eq!(gains(&mut r), after);
}

#[gpui::test]
fn a_click_selects_partners_shift_toggles_and_option_resets_together(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let tracks = [r.clip(DRUMS).0, r.clip(BASS).0];
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.add_group("Kit", 1, &tracks)?;
            e.trim_right(&[(DRUMS, BAR / 2), (BASS, BAR / 2)])
        })
        .unwrap();
    });
    r.click_widget("tool-gain");
    select(&mut r, &[GUITAR]);
    let at = r.at(BAR / 4, 1);
    let steps = history(&r);
    r.double_click(at);
    assert_eq!(r.shell(|s| s.layout.lower), None);
    assert_eq!(r.selected(), [DRUMS, BASS]);
    r.drag(at, at + point(px(10.), px(2.)));
    r.drag_moves(at, up(at), Modifiers::default());
    let back = at - point(px(0.), px(3.));
    r.cx.simulate_mouse_move(back, MouseButton::Left, Modifiers::default());
    release(&mut r, back);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    r.cx.simulate_click(at, shift);
    assert!(r.selected().is_empty());
    r.cx.simulate_click(at, shift);
    assert_eq!(r.selected(), [DRUMS, BASS]);
    assert_eq!(history(&r), steps);
    r.drag(at, up(at));
    assert_eq!(gain(&mut r, BASS), 6.);
    assert_eq!(gain(&mut r, GUITAR), 0.);
    r.cx.simulate_click(at, Modifiers::alt());
    assert_eq!(gain(&mut r, DRUMS), 0.);
    assert_eq!(gain(&mut r, BASS), 0.);
    assert_eq!(r.timeline(|t| t.hover.map(|h| h.0)), Some(DRUMS));
    r.cx.simulate_click(at, Modifiers::alt());
    assert_eq!(history(&r), steps + 2);
    r.press("cmd-z", false);
    assert_eq!(gain(&mut r, BASS), 6.);
}

#[gpui::test]
fn a_click_on_part_of_the_selection_leaves_only_that_part(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (notes, drums) = (r.at(BAR / 4, 0), r.at(BAR / 4, 1));
    for tool in ["tool-pointer", "tool-gain"] {
        r.click_widget(tool);
        for (at, id) in [(notes, MIDI), (drums, DRUMS)] {
            select(&mut r, &[MIDI, DRUMS, BASS]);
            r.click(at);
            assert_eq!(r.selected(), [id], "{tool}");
        }
    }
    r.drag(drums, up(drums));
    assert_eq!(gain(&mut r, BASS), 0.);
}

#[gpui::test]
fn escape_brings_back_the_gain_and_the_selection(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 1);
    let steps = history(&r);
    r.click(at);
    r.press("e", false);
    r.click_widget("tool-gain");
    select(&mut r, &[BASS]);
    let (inspector, editor) = r.shell(|s| (s.mixing.inspector.clone(), s.audio.clone()));
    let shown = |r: &mut Rig| {
        r.tick();
        r.cx.read(|cx| {
            let clip = &editor.read(cx).regions()[0].clip;
            (inspector.read(cx).selected_gain(), clip.gain_db)
        })
    };
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, DRUMS), 6.);
    assert_eq!(shown(&mut r), (Some(6.), 6.));
    r.press("escape", false);
    release(&mut r, up(at));
    assert_eq!(shown(&mut r).1, 0.);
    assert_eq!(heard(&r, DRUMS), 0.);
    assert_eq!(history(&r), steps);
    assert_eq!(r.selected(), [BASS]);
    assert_eq!(r.timeline(|t| t.tool), Tool::Pointer);
}

#[gpui::test]
fn fine_moves_keep_the_preview_and_undo_still_undoes_the_last_edit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("tool-gain");
    let at = r.at(BAR / 4, 1);
    r.drag(at, up(at));
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, DRUMS), 12.);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let fine = up(at) - point(px(0.), px(10.));
    r.cx.simulate_mouse_move(fine, MouseButton::Left, shift);
    assert_eq!(heard(&r, DRUMS), 13.);
    r.cx.simulate_mouse_move(up(at), MouseButton::Left, Modifiers::control());
    assert_eq!(heard(&r, DRUMS), 12.);
    r.press("cmd-z", false);
    release(&mut r, up(at));
    assert_eq!(heard(&r, DRUMS), 0.);
    r.press("cmd-shift-z", false);
    assert_eq!(heard(&r, DRUMS), 6.);
}

#[gpui::test]
fn a_lost_release_finishes_at_the_next_press_or_move(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("tool-gain");
    let a = r.at(BAR / 4, 1);
    let b = r.at(BAR / 4, 2);
    r.drag_moves(a, up(a), Modifiers::default());
    r.drag_moves(b, up(b), Modifiers::default());
    assert_eq!(gain(&mut r, DRUMS), 6.);
    assert_eq!(gain(&mut r, BASS), 0.);
    hover(&mut r, b);
    assert_eq!(gain(&mut r, BASS), 6.);
    // A press beside the timeline, before the pointer has moved.
    let beside = r.center("tool-pointer");
    r.drag_moves(b, up(b), Modifiers::default());
    assert_eq!(gain(&mut r, BASS), 6.);
    r.cx.simulate_mouse_down(beside, MouseButton::Left, Modifiers::default());
    assert_eq!(gain(&mut r, BASS), 12.);
    r.cx.simulate_mouse_move(a, MouseButton::Left, Modifiers::default());
    release(&mut r, a);
    assert_eq!(gain(&mut r, BASS), 12.);
    r.press("cmd-z", false);
    // The right button, too: its moves would go on with the drag.
    r.drag_moves(a, up(a), Modifiers::default());
    r.right_click(b);
    assert_eq!(gain(&mut r, DRUMS), 12.);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
    r.press("escape", false);
    r.press("cmd-z", false);
    assert_eq!(heard(&r, DRUMS), 6.);
    r.press("cmd-z", false);
    assert_eq!(heard(&r, BASS), 0.);
}

#[gpui::test]
fn deleting_the_pressed_region_cancels_every_hold(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("tool-gain");
    select(&mut r, &[DRUMS, BASS]);
    let at = r.at(BAR / 4, 1);
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, BASS), 6.);
    ben_edits(&mut r, |e| e.delete_clips(&[DRUMS]).unwrap());
    assert!(r.timeline(|t| t.gesture.is_none()));
    assert_eq!(heard(&r, BASS), 0.);
    let steps = history(&r);
    release(&mut r, up(at));
    assert_eq!(history(&r), steps);
}

#[gpui::test]
fn release_writes_what_was_heard_after_deletions_moves_trims_and_gain_edits(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_clip_gain(&[GUITAR], 29.)).unwrap();
    });
    r.click_widget("tool-gain");
    select(&mut r, &[DRUMS, BASS, GUITAR]);
    let at = r.at(BAR / 4, 1);
    let track = r.clip(BASS).0;
    r.drag_moves(at, up(at), Modifiers::default());
    assert_eq!(heard(&r, BASS), 1.);
    ben_edits(&mut r, |e| {
        e.delete_clips(&[GUITAR]).unwrap();
        e.move_clips(&[ClipTarget {
            clip: BASS,
            track,
            start: 32 * BAR,
        }])
        .unwrap();
        e.trim_right(&[(DRUMS, BAR / 3)]).unwrap();
        e.set_clip_gain(&[DRUMS], -8.).unwrap();
    });
    assert_eq!(gain(&mut r, DRUMS), -8.);
    // Without the guitar, the others could go on to 6 dB, but nobody has heard that.
    assert_eq!(heard(&r, DRUMS), 1.);
    // A recording that begins or is refused lets go.
    r.document.update(r.cx, |w, _| {
        w.session_mut().hold_region_gains(Default::default());
    });
    release(&mut r, up(at));
    assert_eq!(gain(&mut r, DRUMS), 1.);
    assert_eq!(gain(&mut r, BASS), 1.);
    assert_eq!(r.clip(BASS), (track, 32 * BAR));
    r.press("cmd-z", false);
    assert_eq!(heard(&r, DRUMS), -8.);
    assert_eq!(heard(&r, BASS), 0.);
    assert!(r.project(|p| p.clip(GUITAR).is_none()));
}

#[gpui::test]
fn midi_and_closed_stacks_only_select_and_the_stack_still_opens(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    r.press("shift-cmd-g", false);
    let main = r.selected_track();
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.click_widget("tool-gain");
    let steps = history(&r);
    for (row, id) in [(0, MIDI), (1, DRUMS)] {
        let at = r.at(BAR / 4, row);
        assert_eq!(hover(&mut r, at), Some(CursorStyle::OperationNotAllowed));
        r.drag(at, up(at));
        assert!(r.selected().contains(&id));
        assert_eq!(history(&r), steps);
        r.double_click(at);
        assert_eq!(r.shell(|s| s.layout.lower), None);
    }
    assert!(
        !r.cx
            .read(|cx| r.document.read(cx).session().closed(main, false))
    );
}

#[gpui::test]
fn a_held_gain_scales_both_the_closed_overview_and_the_pressed_wave(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    r.press("shift-cmd-g", false);
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.click_widget("tool-gain");
    let overview = r.at(BAR / 4, 1);
    let bass = r.at(BAR / 4, 2);
    r.click(overview);
    r.cx.simulate_click(
        bass,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    assert!(r.selected().contains(&DRUMS) && r.selected().contains(&BASS));
    let over = |r: &mut Rig, row| {
        r.frames();
        let lane = r.timeline(|t| t.lane_bounds(row));
        r.cx.update(|window, _| {
            window.painted_quads().iter().any(|q| {
                let b = q.bounds.map(|v| px(v.0 / window.scale_factor()));
                q.background.as_solid() == Some(theme::alarm())
                    && b.size.height == px(2.)
                    && b.size.width > px(2.)
                    && lane.contains(&b.center())
            })
        })
    };
    assert!(!over(&mut r, 1) && !over(&mut r, 2));
    r.drag_moves(bass, bass - point(px(0.), px(24.)), Modifiers::default());
    assert!(over(&mut r, 1) && over(&mut r, 2));
    assert_eq!(gain(&mut r, DRUMS), 0.);
    r.press("escape", false);
    assert!(!over(&mut r, 1) && !over(&mut r, 2));
}

#[gpui::test]
fn gain_reaches_the_folder_through_automation_but_leaves_take_lanes_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    select(&mut r, &[DRUMS, ClipId::from_raw(0x1009)]);
    r.press("ctrl-cmd-f", false);
    r.frames();
    let folder = r.selected()[0];
    let at = r.at(BAR / 4, 1);
    // The first recording is in the lower lane. The upper one starts later.
    let take = point(
        at.x,
        r.timeline(|t| t.lane_bounds(1).bottom()) + px(1.5 * TAKE_HEIGHT),
    );
    r.click_widget("tool-gain");
    let steps = history(&r);
    r.drag(take, up(take));
    assert_eq!(history(&r), steps);
    assert_eq!(r.selected(), [folder]);
    r.press("a", false);
    r.frames();
    assert!(r.timeline(|t| t.automation.is_shown));
    assert_eq!(hover(&mut r, at), Some(CursorStyle::ResizeUpDown));
    r.drag(at, up(at));
    assert_eq!(gain(&mut r, folder), 6.);
}

#[gpui::test]
fn a_reversed_stretched_crossfade_keeps_its_shape_and_copies_use_saved_gain(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.split_clips(&[DRUMS], BAR / 4)?;
            e.set_region_reverse(&[DRUMS], true)?;
            e.stretch_regions(&[DRUMS], 1.5)?;
            e.trim_right(&[(DRUMS, BAR / 4)])?;
            e.set_clip_fades(&[DRUMS], 0., 80.)?;
            e.set_fade_type(&[DRUMS], FadeType::EqP)?;
            e.set_clip_gain(&[DRUMS], 2.)
        })
        .unwrap();
    });
    let mut expected = r.project(|p| p.clip(DRUMS).unwrap().clone());
    let copy = |r: &mut Rig, start| {
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                e.copy_clips(
                    &[ClipTarget {
                        clip: DRUMS,
                        track,
                        start,
                    }],
                    false,
                )
            })
            .unwrap()[0]
        })
    };
    r.click_widget("tool-gain");
    let at = r.at(BAR / 8, 1);
    r.drag_moves(at, up(at), Modifiers::default());
    let during = copy(&mut r, 32 * BAR);
    release(&mut r, up(at));
    let after = copy(&mut r, 34 * BAR);
    assert_eq!(gain(&mut r, during), 2.);
    assert_eq!(gain(&mut r, after), 8.);
    expected.gain_db = 8.;
    assert_eq!(r.project(|p| p.clip(DRUMS).unwrap().clone()), expected);
}

fn marks(r: &mut Rig, row: usize) -> (Vec<Bounds<Pixels>>, Vec<Bounds<Pixels>>) {
    r.frames();
    let lane = r.timeline(|t| t.lane_bounds(row));
    r.cx.update(|window, _| {
        let mut lines = vec![];
        let mut plates = vec![];
        for q in window.painted_quads() {
            let b = q.bounds.map(|v| px(v.0 / window.scale_factor()));
            if !lane.contains(&b.center()) {
                continue;
            }
            let color = q.background.as_solid();
            if color == Some(theme::cycle()) && b.size.height == px(1.5) {
                lines.push(b);
            }
            // One with round corners is painted in several pieces of the same bounds.
            let is_plate = color == Some(theme::window().opacity(0.95));
            if is_plate && b.size.height == px(18.) && !plates.contains(&b) {
                plates.push(b);
            }
        }
        (lines, plates)
    })
}

#[gpui::test]
fn only_gain_draws_a_line_through_all_passes_and_one_value(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.trim_right(&[(DRUMS, BAR / 8)])?;
            e.loop_clips(&[DRUMS], Loop::Until(3 * BAR / 8))
        })
        .unwrap();
    });
    let at = r.at(BAR / 5, 1);
    for tool in ["tool-pointer", "tool-pencil", "tool-scissors"] {
        r.click_widget(tool);
        hover(&mut r, at);
        assert!(marks(&mut r, 1).0.is_empty());
    }
    r.click_widget("tool-gain");
    assert_eq!(hover(&mut r, at), Some(CursorStyle::ResizeUpDown));
    let (lines, plates) = marks(&mut r, 1);
    assert_eq!((lines.len(), plates.len()), (1, 1));
    assert_eq!(lines[0].right(), r.at(3 * BAR / 8, 1).x);
    assert_eq!(plates[0].left(), r.timeline(|t| t.areas.lanes.left()));
    r.drag(at, up(at));
    let (louder, plates) = marks(&mut r, 1);
    assert_eq!((louder.len(), plates.len()), (1, 1));
    assert!(louder[0].top() < lines[0].top());
    r.cx.simulate_click(at, Modifiers::alt());
    assert_eq!(marks(&mut r, 1).0, lines);
    let empty = r.at(7 * BAR / 16, 1);
    hover(&mut r, empty);
    assert!(marks(&mut r, 1).0.is_empty());
    r.drag(empty, at);
    assert_eq!(r.selected(), [DRUMS]);
}

#[gpui::test]
fn the_pressed_tiny_region_keeps_its_value_inside_a_low_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.trim_right(&[(DRUMS, BAR / 8), (BASS, BAR / 8)]))
            .unwrap();
    });
    r.timeline.update(r.cx, |t, cx| t.zoom_tracks_by(0.25, cx));
    r.click_widget("tool-gain");
    select(&mut r, &[DRUMS, BASS]);
    let lane = r.timeline(|t| t.lane_bounds(1));
    let at = point(r.at(BAR / 16, 1).x, lane.center().y);
    r.drag_moves(at, at + point(px(0.), px(40.)), Modifiers::default());
    let (lines, plates) = marks(&mut r, 1);
    assert_eq!((lines.len(), plates.len()), (1, 1));
    assert!(plates[0].size.width > lines[0].size.width);
    assert!(plates[0].bottom() <= lane.bottom() && plates[0].top() >= lane.top());
    let (lines, plates) = marks(&mut r, 2);
    assert_eq!((lines.len(), plates.len()), (1, 0));
    r.press("escape", false);

    // After scrolling, the pointer is over another region without having moved.
    r.timeline.update(r.cx, |t, cx| t.zoom_tracks_by(8., cx));
    r.click_widget("tool-gain");
    let row = r.timeline(|t| t.lane_bounds(2).top() - t.lane_bounds(1).top());
    let at = point(at.x, r.timeline(|t| t.lane_bounds(1).top()) + px(30.));
    hover(&mut r, at);
    assert_eq!(r.timeline(|t| t.hover.map(|h| h.0)), Some(DRUMS));
    r.scroll(at, point(px(0.), -row), Modifiers::default());
    assert_eq!(r.timeline(|t| t.hover.map(|h| h.0)), Some(BASS));
}

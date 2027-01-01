//! The list shares the song's recordings, but has its own selection.
use super::audio::drums;
use super::takes::{finish_join, record_after_drums};
use super::*;
use gpui::{Focusable, InputEvent};
use moss_media_files::{Format, Store, write_wav};
use moss_project_model::{FileHash, NewTake, NewTakes, SAMPLE_RATE};

impl Rig<'_> {
    fn list_state(&mut self) -> (usize, usize, Option<usize>) {
        self.tick();
        self.frames();
        self.cx.read(|cx| {
            let panel = self.shell.read(cx).audio_panel.read(cx);
            panel.counts_and_selection()
        })
    }

    fn listening(&self) -> bool {
        self.cx
            .read(|cx| self.document.read(cx).session().listening().is_some())
    }

    /// The menu bar of the Mac gets the keys that the window does not take.
    fn takes(&mut self, key: &'static str) -> bool {
        let event = KeyDownEvent {
            keystroke: crate::commands::pressed_keystroke(key),
            is_held: false,
            prefer_character_input: false,
        };
        (self.cx).update(|window, cx| {
            !window
                .dispatch_event(event.to_platform_input(), cx)
                .propagate
        })
    }
}

#[gpui::test]
fn f_is_a_plain_key_and_find_selects_the_search(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("f", false);
    r.press("f", true);
    assert_eq!(r.shell(|s| s.layout.side), Some(Side::Audio));
    r.press("f", false);
    assert_eq!(r.shell(|s| s.layout.side), None);
    r.frames();
    r.edit_tempo();
    r.cx.simulate_input("f");
    assert_eq!(r.typed(), "f");
    assert_eq!(r.shell(|s| s.layout.side), None);
    r.press("escape", false);
    r.frames();
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("no match");
    assert_eq!(r.list_state().0, 0);
    r.press("cmd-f", false);
    let who = r.cx.read(|cx| {
        let editor = r.document.read(cx).session().editor();
        editor.name_of(editor.audio_files()[0].author)
    });
    r.cx.simulate_input(&format!("{who} drUMs"));
    assert_eq!(r.list_state().0, 5, "drums of {who}");
    r.press("enter", false);
    r.frames();
    assert!(r.cx.debug_bounds("file-wave").is_some());
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    assert!(r.cx.debug_bounds("file-wave").is_none());
    lie_apart(&mut r, 1120., &["file-0", "file-1", "file-2", "file-add"]);
    r.document
        .update(r.cx, |w, _| w.session_mut().set_keyboard_transpose(-24));
    r.tick();
    r.frames();
    lie_apart(
        &mut r,
        1120. - Side::Audio.width(),
        &[
            Popup::Edit.id(),
            Popup::View.id(),
            "catch",
            "tool-scissors",
            Popup::Transpose.id(),
            Popup::Drag.id(),
            Popup::Snap.id(),
            "zoom-horizontal",
        ],
    );
}

#[gpui::test]
fn the_song_marks_a_file_once_and_arrows_stay_in_the_list(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-0");
    r.press("down", false);
    assert_eq!(r.list_state().2, Some(1));
    r.press("up", false);
    assert_eq!(r.list_state().2, Some(0));
    // The menu bar would select more tracks.
    assert!(r.takes("shift-down"));
    assert_eq!(r.list_state().2, Some(1));
    assert!(r.takes("shift-up"));
    assert_eq!(r.list_state().2, Some(0));
    r.click_widget("files-sort");
    r.frames();
    r.press("down", false);
    r.press("enter", false);
    r.frames();
    assert!(r.cx.debug_bounds("files-Length").is_none());
    assert_eq!(r.project(|p| p.clips().count()), 40);
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("bass");
    assert_eq!(r.list_state(), (5, 0, None));
    let point = r.at(TICKS_PER_QUARTER / 2, 1);
    r.click(point);
    assert_eq!(r.list_state(), (5, 0, None));
    r.click_widget("files-clear");
    r.list_state();
    let other = r.at(TICKS_PER_QUARTER / 2, 2);
    r.click(other);
    r.list_state();
    r.click(point);
    let index = r.cx.read(|cx| {
        let mut files = r.document.read(cx).session().editor().audio_files();
        files.sort_by_key(|f| f.name.to_lowercase());
        files
            .iter()
            .position(|f| f.regions.contains(&DRUMS))
            .unwrap()
    });
    assert_eq!(r.list_state(), (35, 0, Some(index)));
    assert!(r.cx.debug_bounds("file-5").is_some());
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("drums");
    r.list_state();
    r.click_widget("file-0");
    r.press("down", false);
    assert_eq!(r.list_state().2, Some(1));
    assert_eq!(r.selected(), [DRUMS]);
    r.press("right", false);
    r.frames();
    assert!(r.cx.debug_bounds("file-region-1-0").is_some());
    r.press("left", false);
    r.frames();
    assert!(r.cx.debug_bounds("file-region-1-0").is_none());
    r.press("space", false);
    assert!(r.is_playing());
}

#[gpui::test]
fn copies_share_one_row_and_unused_follows_deletion(cx: &mut TestAppContext) {
    let (mut r, clip) = drums(cx);
    r.press("f", false);
    assert_eq!(r.list_state(), (1, 0, Some(0)));
    // The keys of regions belong to the song, not to a selected file.
    r.press("backspace", false);
    r.press("cmd-r", false);
    assert_eq!(r.project(|p| p.clips().count()), 1);
    r.click_widget("file-fold-0");
    r.frames();
    r.click_widget("file-region-0-0");
    r.press("cmd-r", false);
    assert_eq!(r.list_state().0, 1);
    assert!(r.cx.debug_bounds("file-0-uses-2").is_some());
    r.click_widget("file-region-0-0");
    assert_eq!(r.selected(), [clip]);
    r.click_widget("files-unused");
    r.frames();
    assert!(r.cx.debug_bounds("file-0").is_none());
    let point = r.at(TICKS_PER_QUARTER, 0);
    r.click(point);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    assert_eq!(r.list_state().1, 1);
    assert!(r.cx.debug_bounds("file-0-uses-0").is_some());
    // Nothing to unfold now, and later it must not be open by itself.
    r.click_widget("file-0");
    r.press("left", false);
    r.press("right", false);
    r.press("cmd-z", false);
    r.click_widget("files-all");
    assert_eq!(r.list_state().0, 1);
    assert!(r.cx.debug_bounds("file-0-uses-2").is_some());
    assert!(r.cx.debug_bounds("file-region-0-0").is_none());
}

#[gpui::test]
fn a_file_that_another_alternative_plays_is_not_unused(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    (r.document).update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.new_alternative("Slow").unwrap());
    });
    let point = r.at(TICKS_PER_QUARTER, 0);
    r.click(point);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
    assert_eq!(r.list_state(), (1, 0, Some(0)));
    assert!(r.cx.debug_bounds("file-0-uses-0").is_some());
    r.click_widget("files-unused");
    r.frames();
    assert!(r.cx.debug_bounds("file-0").is_none());
}

#[gpui::test]
fn adding_over_a_region_and_undoing_also_removes_the_track(cx: &mut TestAppContext) {
    let (mut r, clip) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-0");
    r.press("cmd-enter", false);
    r.tick();
    assert_eq!(r.project(|p| p.tracks_in_order().len()), 2);
    let added = r.selected()[0];
    assert_ne!(added, clip);
    assert_eq!(r.clip(added), (r.project(|p| p.tracks_in_order()[1].id), 0));
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(r.project(|p| p.tracks_in_order().len()), 1);
    assert_eq!(r.project(|p| p.clips().count()), 1);
}

#[gpui::test]
fn dragging_reuses_the_file_and_escape_cancels(cx: &mut TestAppContext) {
    let (mut r, clip) = drums(cx);
    r.press("f", false);
    r.list_state();
    let from = r.center("file-0");
    let to = r.at(2 * TICKS_PER_WHOLE, 0);
    r.drag_moves(from, to, Modifiers::default());
    assert!(r.timeline(|t| t.files.is_some()));
    r.press("escape", false);
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert!(r.timeline(|t| t.files.is_none()));
    assert_eq!(r.project(|p| p.clips().count()), 1);
    r.drag_moves(from, to, Modifiers::default());
    r.cx.simulate_mouse_move(from, MouseButton::Left, Modifiers::default());
    assert!(r.timeline(|t| t.files.is_none()));
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    assert!(r.timeline(|t| t.files.is_some()));
    r.cx.simulate_mouse_move(from, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
    r.drag(from, to);
    assert_eq!(r.list_state().0, 1);
    let added = r.selected()[0];
    assert_eq!(r.clip(added), (r.clip(clip).0, 2 * TICKS_PER_WHOLE));
    assert!(r.cx.debug_bounds("file-0-uses-2").is_some());
    // Only a Sampler takes a file on its header.
    let header = r.header(0, 40., 20.);
    r.drag(from, header);
    assert!(r.cx.debug_bounds("file-0-uses-2").is_some());
    // Below the tracks, as from the Finder.
    let header = r.header(1, 40., 20.);
    r.drag_moves(from, header, Modifiers::default());
    assert_eq!(r.file_plan(|p| p.header), Some((1, "New Sampler track")));
    r.cx.simulate_mouse_up(header, MouseButton::Left, Modifiers::default());
    assert_eq!(r.project(|p| p.tracks_in_order().len()), 2);
    assert_eq!(r.list_state().0, 1);
    assert!(r.cx.debug_bounds("file-0-uses-3").is_some());
    r.press("cmd-z", false);
    assert_eq!(r.project(|p| p.tracks_in_order().len()), 1);
}

#[gpui::test]
fn a_recording_from_the_list_lands_where_its_preview_was(cx: &mut TestAppContext) {
    const COUNT_IN: usize = 96_480;
    const FRAMES: usize = COUNT_IN + 96_000;
    let parts = support::Rig::without_project("added-again");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let path = parts.folder().join("Take.wav");
    let sung: Vec<_> = (0..FRAMES)
        .map(|frame| if frame < COUNT_IN { 0. } else { 0.25 })
        .collect();
    write_wav(&path, &sung, SAMPLE_RATE, 1, Format::Float32).unwrap();
    let store = Store::open(parts.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let new = NewTakes {
        file,
        frames: FRAMES as u64,
        bpm: session.project().bpm(),
        takes: vec![NewTake {
            start: 0,
            end: TICKS_PER_WHOLE,
            frame: COUNT_IN as f64,
        }],
    };
    let track = session.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = track.unwrap();
    session
        .edit(|e| {
            let clips = e.record_takes(track, &new, "Voice")?;
            e.delete_clips(&clips)
        })
        .unwrap();
    session.close().unwrap();
    let mut r = Rig::open(parts, cx);
    r.press("f", false);
    r.list_state();
    let started = std::time::Instant::now();
    while (r.cx).read(|cx| r.document.read(cx).session().read_frames(file).is_none()) {
        assert!(started.elapsed() < support::LIMIT, "the file is not read");
        std::thread::sleep(Duration::from_millis(2));
        r.list_state();
    }

    r.click_widget("file-0");
    let playhead = TICKS_PER_WHOLE + 777;
    (r.document).update(r.cx, |w, _| w.session_mut().seek(playhead));
    r.press("cmd-enter", false);
    r.list_state();
    let added = r.selected()[0];
    let ends = |r: &mut Rig, clip| r.project(|p| p.clip(clip).map(|c| (c.start, c.end())));
    let end = playhead + TICKS_PER_WHOLE;
    assert_eq!(ends(&mut r, added), Some((playhead, end)));

    let to = r.at(4 * TICKS_PER_WHOLE, 0);
    let from = r.center("file-0");
    r.drag_moves(from, to, Modifiers::default());
    let preview = r.file_plan(|p| (p.regions[0].start, p.regions[0].end.unwrap()));
    assert_eq!(preview, (4 * TICKS_PER_WHOLE, 5 * TICKS_PER_WHOLE));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.list_state();
    let dropped = r.selected()[0];
    assert_ne!(dropped, added);
    assert_eq!(ends(&mut r, dropped), Some(preview));

    for clip in [added, dropped] {
        let first = r.project(|p| {
            let clip = p.clip(clip).unwrap();
            let spans = p.audio_spans(clip.track);
            let span = spans.iter().find(|span| span.start == clip.start);
            span.unwrap().first_frame
        });
        assert_eq!(first, COUNT_IN as u64);
    }
}

#[gpui::test]
fn other_keys_with_delete_and_return_do_not_change_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    r.press("f", false);
    r.list_state();
    r.click_widget("file-0");
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| {
            s.edit(|e| e.add_marker(TICKS_PER_WHOLE, "Chorus")).unwrap();
            s.seek(TICKS_PER_WHOLE);
        });
    });
    r.frames();
    let before = r.project(Clone::clone);
    for key in [
        "cmd-backspace",
        "ctrl-shift-cmd-backspace",
        "alt-backspace",
        "ctrl-cmd-backspace",
        "cmd-delete",
        "enter",
    ] {
        assert!(r.takes(key), "{key}");
        r.frames();
        assert!(r.timeline(|t| t.dialog.is_none()), "{key}");
        assert!(r.project(|p| *p == before), "{key}");
    }
    assert_eq!(r.playhead(), 0.);
    r.pick(1, Modifiers::default());
    r.press("cmd-backspace", false);
    assert!(r.timeline(|t| t.dialog.is_some()));
}

#[gpui::test]
fn the_menu_of_a_track_can_delete_it_while_the_list_has_the_focus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("x", false);
    r.press("f", false);
    r.list_state();
    let header = r.header(1, 90., 29.);
    let pan = point(px(392.), r.center("pan").y);
    for place in [header, pan] {
        r.click_widget("file-0");
        r.frames();
        r.right_click(place);
        r.click_widget("Delete Track");
        assert!(r.timeline(|t| t.dialog.is_some()), "{place:?}");
        r.press("escape", false);
        r.frames();
    }
}

#[gpui::test]
fn closing_the_list_gives_the_keys_back_to_the_editor(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("e", false);
    r.frames();
    let editor = r.shell(|s| s.audio.clone());
    let has_focus = |r: &mut Rig| {
        let focus = r.cx.read(|cx| editor.focus_handle(cx));
        r.cx.update(|window, _| focus.is_focused(window))
    };
    assert!(has_focus(&mut r));
    r.press("f", false);
    r.frames();
    assert!(!has_focus(&mut r));
    r.press("f", false);
    r.frames();
    assert!(has_focus(&mut r));
    // The editor can also get the focus while the list is open.
    r.pick(0, Modifiers::default());
    r.press("f", false);
    r.list_state();
    r.cx.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
    r.frames();
    r.click_widget("file-0");
    r.frames();
    assert!(!has_focus(&mut r));
    r.press("f", false);
    r.frames();
    assert!(has_focus(&mut r));
}

#[gpui::test]
fn closing_the_list_after_new_track_gives_the_keys_back_to_the_editor(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("e", false);
    r.frames();
    let editor = r.shell(|s| s.audio.clone());
    let has_focus = |r: &mut Rig| {
        let focus = r.cx.read(|cx| editor.focus_handle(cx));
        r.cx.update(|window, _| focus.is_focused(window))
    };
    assert!(has_focus(&mut r));
    r.press("f", false);
    r.frames();
    r.press("alt-cmd-n", false);
    r.frames();
    assert!(r.timeline(|t| t.dialog.is_some()));
    r.press("escape", false);
    r.frames();
    assert!(r.timeline(|t| t.dialog.is_none()));
    r.press("f", false);
    r.frames();
    assert_eq!(r.shell(|s| s.layout.side), None);
    assert!(has_focus(&mut r));
}

#[gpui::test]
fn opening_the_list_remembers_the_current_focus_before_the_next_frame(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("e", false);
    r.frames();
    let editor = r.shell(|s| s.audio.clone());
    r.cx.update(|window, cx| {
        r.shell.update(cx, |s, cx| s.focus_tracks(window, cx));
    });
    r.frames();
    r.cx.update(|window, cx| {
        let focus = editor.focus_handle(cx);
        focus.focus(window, cx);
        r.shell.update(cx, |shell, cx| {
            shell.toggle_side(Side::Audio, window, cx);
            shell.toggle_side(Side::Audio, window, cx);
        });
        assert!(focus.is_focused(window));
    });
}

#[gpui::test]
fn a_use_far_from_the_playhead_stays_in_view(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-fold-0");
    let page = r.timeline.update(r.cx, |t, cx| {
        f64::from(t.extent(cx).width) * t.viewport.ticks_per_px()
    });
    // Also where the page would turn just after the region is in view.
    for playhead in [400 * TICKS_PER_WHOLE, (page * 0.97) as Ticks] {
        r.document
            .update(r.cx, |w, _| w.session_mut().seek(playhead));
        r.timeline.update(r.cx, |t, _| t.catch = true);
        r.press("space", false);
        r.list_state();
        assert!(r.timeline(|t| t.catch));
        r.click_widget("file-region-0-0");
        r.frames();
        assert!(!r.timeline(|t| t.catch), "{playhead}");
        r.press("space", false);
        r.frames();
    }
}

#[gpui::test]
fn the_preview_ends_with_the_panel(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-wave");
    let at =
        r.cx.read(|cx| r.document.read(cx).session().listening().unwrap().frame);
    assert!(at.is_some_and(|frame| (46_000..50_000).contains(&frame)));
    r.press("alt-space", false);
    assert!(!r.listening());
    r.press("alt-space", false);
    assert!(r.listening());
    r.press("alt-space", false);
    assert!(!r.listening());
    r.tick();
    r.frames();
    r.click_widget("file-play");
    assert!(r.listening());
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("no match");
    r.press("escape", false);
    assert_eq!(r.list_state(), (0, 0, None));
    r.press("alt-space", false);
    assert!(!r.listening());
    r.click_widget("files-clear");
    r.list_state();
    r.click_widget("file-0");
    r.press("alt-space", false);
    assert!(r.listening());
    r.press("f", false);
    assert!(!r.listening());
    r.press("alt-space", false);
    assert!(!r.listening());
}

#[gpui::test]
fn stop_ends_only_the_file_and_leaves_the_view(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-0");
    // Somebody looks at another place of the song.
    let lanes = r.at(0, 1);
    r.scroll(lanes, point(px(-300.), px(0.)), Modifiers::default());
    r.timeline.update(r.cx, |t, _| t.catch = false);
    r.press("alt-space", false);
    r.advance(10);
    r.frames();
    let before = r.timeline(|t| t.viewport);
    assert!(r.listening() && before.tick_at(0.) > 0.);
    let stop = |r: &mut Rig| {
        r.shell.update(r.cx, |s, cx| s.press_stop(cx));
        r.tick();
        r.frames();
    };
    stop(&mut r);
    assert!(!r.listening());
    assert!(!r.timeline(|t| t.catch));
    assert_eq!(r.timeline(|t| t.viewport), before);
    // The next one goes back to the beginning, as without a file.
    stop(&mut r);
    assert!(r.timeline(|t| t.catch));
    assert_eq!(r.timeline(|t| t.viewport.tick_at(0.)), 0.);
}

#[gpui::test]
fn clicking_a_use_opens_its_stack(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    let track = r.selected_track();
    r.press("shift-cmd-h", false);
    let stack = r.selected_track();
    let arrow = r.header(1, 15., 39.);
    r.click(arrow);
    r.tick();
    let visible = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().visible_parent(track, false))
    };
    assert_eq!(visible(&r), stack);
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("Drums");
    r.list_state();
    r.click_widget("file-fold-0");
    r.frames();
    r.click_widget("file-region-0-0");
    assert_eq!(visible(&r), track);
    assert_eq!(r.selected_track(), track);
    assert_eq!(r.selected().len(), 1);
}

#[gpui::test]
fn a_long_list_only_lays_out_the_rows_in_view(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("file-list");
    let session = Session::with_editor(demo::editor(572, 7), parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.press("f", false);
    assert_eq!(r.list_state().0, 500);
    assert!(r.cx.debug_bounds("file-0").is_some());
    assert!(r.cx.debug_bounds("file-100").is_none());
    let at = r.center("file-2");
    r.scroll(at, point(px(0.), px(-52. * 100.)), Modifiers::default());
    r.frames();
    assert!(r.cx.debug_bounds("file-100").is_some());
}

#[gpui::test]
fn a_file_from_the_finder_on_the_panel_goes_to_the_playhead(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    let path = file_drag::audio(&r);
    r.press("f", false);
    r.frames();
    let position = r.center("files-import");
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(gpui::FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 1);
    assert_eq!(r.project(|p| p.clips().next().unwrap().start), 0);
    assert_eq!(r.list_state().0, 1);
}

#[gpui::test]
fn a_file_that_is_not_here_says_so_and_cannot_be_added(cx: &mut TestAppContext) {
    use crate::project_window::audio_panel::{self, example};

    let parts = support::Rig::without_project("file-states");
    let (editor, unused) = example::song().unwrap();
    let session = Session::with_editor(editor, parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.delete_clips(&unused));
        example::invent_states(w);
    });
    r.press("f", false);
    assert_eq!(r.list_state(), (14, 5, None));
    let regions = r.project(|p| p.clips().count());
    let rows = ["file-0", "file-1", "file-2", "file-3", "file-4"];
    for (name, label, says) in [
        ("Guitar Idea", None, "Wait for the file to arrive"),
        ("Vocal Idea", None, "Wait for the file to arrive"),
        ("Vinyl", Some("Missing"), "The file is missing"),
        ("Chorus Low", Some("Damaged"), "The file is damaged"),
        (
            "Ad-lib",
            Some("Can't be read yet"),
            "Audio files can't be read on Linux yet.",
        ),
    ] {
        let in_the_row = r.document.read_with(r.cx, |w, _| {
            let files = w.session().editor().audio_files();
            let file = files.iter().find(|f| f.name.contains(name)).unwrap().file;
            audio_panel::problem(w, file)
        });
        assert_eq!(in_the_row, label, "{name}");
        r.press("cmd-f", false);
        r.frames();
        r.cx.simulate_input(name);
        assert_eq!(r.list_state().0, 1, "{name}");
        r.press("enter", false);
        r.frames();
        let hint = r.cx.read(|cx| {
            let panel = r.shell.read(cx).audio_panel.read(cx);
            panel.destination().to_owned()
        });
        assert_eq!(hint, says, "{name}");
        assert_eq!(r.cx.debug_bounds("file-listen-0"), None, "{name}");
        r.press("cmd-enter", false);
        assert_eq!(r.project(|p| p.clips().count()), regions, "{name}");
        r.press("cmd-f", false);
        r.frames();
        r.press("backspace", false);
        r.press("escape", false);
        r.list_state();
        for row in rows {
            assert_eq!(r.cx.debug_bounds(row).unwrap().size.height, px(52.));
        }
    }
}

#[gpui::test]
fn the_progress_of_a_transfer_is_drawn(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    r.list_state();
    let panel = r.shell(|s| s.audio_panel.clone());
    let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = drawn.clone();
    let watch =
        r.cx.update(|_, cx| cx.observe(&panel, move |_, _| count.set(count.get() + 1)));
    let mut changed = moss_project_session::Changed::default();
    for (jobs, times) in [(false, 0), (true, 1)] {
        changed.jobs = jobs;
        panel.update(r.cx, |p, cx| p.sync(Some(&changed), cx));
        r.cx.run_until_parked();
        assert_eq!(drawn.get(), times);
    }
    drop(watch);
}

#[gpui::test]
fn a_search_in_a_song_without_audio_does_not_speak_of_unused_files(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    r.press("cmd-f", false);
    r.frames();
    assert!(r.cx.debug_bounds("files-empty").is_some());
    assert!(r.cx.debug_bounds("files-none").is_none());
    r.cx.simulate_input("x");
    r.frames();
    assert!(r.cx.debug_bounds("files-none").is_some());
}

#[gpui::test]
fn a_file_plays_to_its_end_when_its_last_region_is_deleted(cx: &mut TestAppContext) {
    let (mut r, clip) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-play");
    r.document
        .update(r.cx, |w, cx| w.edit(cx, |e| e.delete_clips(&[clip])));
    assert_eq!(r.list_state(), (1, 1, Some(0)));
    let heard = r.advance(1000);
    assert!(heard.iter().any(|x| x.abs() > 0.1));
    assert!(r.listening());
    r.advance(1500);
    assert!(!r.listening());
    r.press("cmd-enter", false);
    assert_eq!(r.list_state(), (1, 0, Some(0)));
    assert_eq!(r.project(|p| p.clips().count()), 1);
}

#[gpui::test]
fn nothing_is_added_or_played_during_a_recording(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("file-play");
    assert!(r.listening());
    let _microphone = r.document.update(r.cx, |w, cx| {
        let microphone = w.session_mut().use_offline_input(1);
        let track = w.project().tracks_in_order()[0].id;
        w.with_session(cx, |s| s.arm_track(track, true));
        microphone
    });
    r.press("r", false);
    r.tick();
    assert!(r.transport().recording);
    assert!(!r.listening());
    r.list_state();
    let hint = r.cx.read(|cx| {
        let panel = r.shell.read(cx).audio_panel.read(cx);
        panel.destination().to_owned()
    });
    assert_eq!(hint, "Stop recording first");
    r.click_widget("file-0");
    r.press("cmd-enter", false);
    r.press("alt-space", false);
    assert!(!r.listening());
    assert_eq!(r.project(|p| p.clips().count()), 1);
    assert!(r.transport().recording);
    r.document
        .update(r.cx, |w, _| w.session_mut().cancel_recording());
}

#[gpui::test]
fn a_zone_is_a_use_that_leads_to_its_sampler(cx: &mut TestAppContext) {
    let (mut r, clip) = drums(cx);
    let keys = r.document.update(r.cx, |w, cx| {
        let source = w.project().clip(clip).unwrap().source;
        w.with_session(cx, |s| {
            let keys = s
                .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
                .unwrap();
            let sampler = moss_project_session::Instrument::Sampler;
            let slot = s.insert_instrument(keys, sampler).unwrap();
            s.add_zone_from_recording(slot, source).unwrap();
            s.edit(|e| e.delete_clips(&[clip])).unwrap();
            keys
        })
    });
    r.press("f", false);
    assert_eq!(r.list_state().0, 1);
    assert_eq!(r.list_state().1, 0, "a file of a Sampler is in use");
    r.click_widget("file-fold-0");
    r.frames();
    assert_ne!(r.selected_track(), keys);
    r.click_widget("file-region-0-0");
    assert_eq!(r.selected_track(), keys);
    assert_eq!(r.selected(), []);
}

#[gpui::test]
fn a_command_from_the_menu_bar_closes_the_menu_of_the_list(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("f", false);
    r.list_state();
    r.click_widget("files-sort");
    r.frames();
    assert!(r.cx.debug_bounds("files-Length").is_some());
    r.cx.dispatch_action(crate::commands::ToggleMetronome);
    r.frames();
    assert!(r.cx.debug_bounds("files-Length").is_none());
}

#[gpui::test]
fn the_empty_list_says_what_was_looked_for(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let says = |r: &mut Rig| {
        r.list_state();
        r.cx.read(|cx| r.shell.read(cx).audio_panel.read(cx).nothing(cx).1)
    };
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("drums");
    r.list_state();
    r.click_widget("files-unused");
    assert_eq!(says(&mut r), "No unused audio matches “drums”");
    r.click_widget("files-clear");
    assert_eq!(says(&mut r), "No unused audio files.");
    r.press("cmd-f", false);
    r.frames();
    r.cx.simulate_input("nobody");
    r.list_state();
    r.click_widget("files-all");
    assert_eq!(says(&mut r), "No audio matches “nobody”");
}

/// Without tracks, with the cards of New Track in the lanes and a file that is left.
fn empty_song(cx: &mut TestAppContext) -> Rig<'_> {
    let (mut r, _) = drums(cx);
    r.delete_all_tracks();
    assert_eq!(r.chosen_card(), Some(0));
    r.click_and_draw("new-track-details");
    r
}

#[gpui::test]
fn the_cards_of_an_empty_song_leave_the_keys_to_the_list(cx: &mut TestAppContext) {
    let mut r = empty_song(cx);
    let has_focus = |r: &mut Rig| {
        let focus =
            r.cx.read(|cx| r.shell.read(cx).audio_panel.focus_handle(cx));
        r.cx.update(|window, _| focus.is_focused(window))
    };
    r.press("f", false);
    assert_eq!(r.list_state(), (1, 1, None));
    let mut wrong = vec![];
    for key in [
        "enter",
        "shift-enter",
        "s",
        "a",
        "b",
        "tab",
        "shift-tab",
        "left",
        "right",
        "shift-right",
        "down",
        "up",
        "escape",
    ] {
        r.press(key, false);
        r.tick();
        r.frames();
        if !r.all_tracks().is_empty() || r.chosen_card() != Some(0) || !has_focus(&mut r) {
            wrong.push(key);
            r.delete_all_tracks();
            r.click_and_draw("new-instrument");
            r.click_widget("file-0");
            r.frames();
        }
    }
    assert_eq!(wrong, [""; 0]);
    assert_eq!(r.list_state().2, Some(0));
    r.press("alt-space", false);
    assert!(r.listening() && !r.is_playing());
    r.press("space", false);
    assert!(!r.listening() && r.is_playing());
    r.press("space", false);
    assert!(!r.is_playing());

    // The cards get them back with the focus, or when the list closes.
    r.click_and_draw("new-audio");
    r.press("right", false);
    r.frames();
    assert_eq!(r.chosen_card(), Some(2));
    r.click_widget("file-0");
    r.frames();
    r.press("f", false);
    r.press("a", false);
    r.frames();
    let new = r.all_tracks();
    assert_eq!(new.len(), 1);
    assert_eq!(
        r.project(|p| p.track(new[0]).unwrap().kind),
        TrackKind::Audio
    );
}

#[gpui::test]
fn a_file_is_the_first_track_of_an_empty_song(cx: &mut TestAppContext) {
    let mut r = empty_song(cx);
    r.press("f", false);
    r.list_state();
    for (with_name, by_dragging) in [(false, false), (false, true), (true, false), (true, true)] {
        if with_name {
            // Somebody was typing in the cards just before.
            r.click_widget("new-track-name");
            r.cx.simulate_input("x");
            r.frames();
        }
        r.click_widget("file-0");
        r.frames();
        if by_dragging {
            let (from, to) = (r.center("file-0"), r.center("new-audio"));
            r.drag_moves(from, to, Modifiers::default());
            r.frames();
            assert!(!r.is_shown("create-track"));
            r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        } else {
            r.press("cmd-enter", false);
        }
        r.tick();
        r.frames();
        assert_eq!(r.project(|p| p.clips().count()), 1);
        assert_eq!(r.all_tracks().len(), 1);
        assert!(!r.is_shown("create-track"));
        assert!(r.timeline(|t| t.first.is_none() && t.waiting.is_none() && t.dialog.is_none()));
        // Nothing has lost the keys, not even the field that is gone.
        r.press("f", false);
        r.tick();
        r.frames();
        r.press("space", false);
        assert!(r.is_playing(), "{with_name} {by_dragging}");
        r.press("space", false);
        r.press("cmd-z", false);
        r.tick();
        r.frames();
        assert!(r.all_tracks().is_empty());
        assert_eq!(r.project(|p| p.clips().count()), 0);
        assert_eq!(r.chosen_card(), Some(0));
        r.press("f", false);
        r.list_state();
    }
}

#[gpui::test]
fn the_list_grows_shorter_while_a_file_plays(cx: &mut TestAppContext) {
    let (mut r, _) = drums(cx);
    let path = file_drag::audio(&r);
    (r.document).update(r.cx, |w, _| {
        w.session_mut().import_audio(&path, None, 0).unwrap()
    });
    r.wait_import(|p| p.clips().len() == 2);
    r.delete_all_tracks();
    r.press("f", false);
    r.list_state();
    r.click_widget("files-unused");
    // The rows are drawn in each frame, and the next tick asks for the files in them.
    let play = |r: &mut Rig| {
        r.list_state();
        r.click_widget("file-0");
        assert_eq!(r.list_state(), (2, 2, Some(0)));
        // It goes on when it is added.
        if !r.listening() {
            r.press("alt-space", false);
        }
        r.advance(10);
        r.frames();
        assert!(r.listening());
    };
    play(&mut r);
    r.press("cmd-enter", false);
    assert_eq!(r.list_state(), (2, 1, None));
    r.press("cmd-z", false);

    play(&mut r);
    r.press("cmd-f", false);
    r.cx.simulate_input("beat");
    assert_eq!(r.list_state().0, 1);
    r.click_widget("files-clear");

    play(&mut r);
    stacks::ben_edits(&mut r, |e| {
        let (file, frames) = (e.audio_files()[0].file, e.audio_files()[0].frames);
        let place = e.free_place(file, frames, None, 0);
        e.add_audio_file(file, frames, place).unwrap();
    });
    assert_eq!(r.list_state(), (2, 1, None));
}

#[gpui::test]
fn the_toolbar_fits_beside_the_list_in_the_smallest_window(cx: &mut TestAppContext) {
    use crate::project_window::layout::INSPECTOR_WIDTH;

    let mut r = Rig::new(cx);
    assert!(r.shell(|s| s.layout.inspector));
    r.press("f", false);
    let words = [Popup::Edit, Popup::Functions, Popup::View, Popup::Drag];
    let words = [
        words.map(Popup::id),
        ["tool-pointer", "tool-pencil", "tool-scissors", "tool-gain"],
    ];
    let icons = ["catch", "snap", "zoom-horizontal"];
    for (snap, semitones) in Snap::ALL
        .into_iter()
        .flat_map(|s| [0, -1, -24].map(|n| (s, n)))
    {
        (r.timeline.clone()).update(r.cx, |t, _| t.grid.snap = snap);
        (r.document).update(r.cx, |w, _| {
            w.session_mut().set_keyboard_transpose(semitones)
        });
        r.tick();
        let more = match semitones {
            0 => "zoom-vertical",
            _ => Popup::Transpose.id(),
        };
        let all = [&words.concat()[..], &icons, &[more, Popup::Snap.id()]].concat();
        // From 1200 on there is as much room as beside People in the smallest window.
        for width in (1120..1480).step_by(4) {
            r.cx.simulate_resize(size(px(width as f32), MIN_WINDOW.height));
            r.frames();
            let end = width as f32 - Side::Audio.width();
            lie_apart(&mut r, end, &all);
            if width >= 1200 {
                lie_apart(&mut r, end, &["snap", "zoom-vertical", "zoom-horizontal"]);
            }
            let first = r.cx.debug_bounds(Popup::Edit.id()).unwrap();
            assert!(first.left() > px(INSPECTOR_WIDTH), "{width}");
        }
    }
}

#[gpui::test]
fn the_cards_of_new_track_fit_beside_the_list(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.delete_all_tracks();
    r.press("f", false);
    r.cx.simulate_resize(size(px(1440.), px(900.)));
    r.frames();
    // Enough for the longest name and its key.
    let card = r.cx.debug_bounds("new-instrument").unwrap();
    assert!(card.size.width > px(184.), "{card:?}");
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    for (card, key) in [
        ("new-instrument", "key-S"),
        ("new-audio", "key-A"),
        ("new-bus", "key-B"),
    ] {
        let card = r.cx.debug_bounds(card).unwrap();
        let key = r.cx.debug_bounds(key).unwrap();
        assert!(key.right() < card.right(), "{key:?} {card:?}");
    }
    lie_apart(
        &mut r,
        1120. - Side::Audio.width(),
        &["new-instrument", "new-audio", "new-bus"],
    );
}

#[gpui::test]
fn the_menu_bar_can_still_delete_while_the_list_has_the_focus(cx: &mut TestAppContext) {
    use crate::commands::{DeleteMarker, DeleteTrack, DeleteTrackAutomation};

    let mut r = Rig::new(cx);
    r.pick(1, Modifiers::default());
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.edit(|e| e.add_marker(0, "Verse")).unwrap());
    });
    r.press("f", false);
    r.list_state();
    r.click_widget("file-0");
    r.frames();
    r.cx.update(|window, cx| {
        assert!(window.is_action_available(&DeleteMarker, cx));
        assert!(window.is_action_available(&DeleteTrackAutomation, cx));
        assert!(window.is_action_available(&DeleteTrack, cx));
    });
    r.cx.dispatch_action(DeleteMarker);
    assert!(r.project(|p| p.markers().is_empty()));
    r.cx.dispatch_action(DeleteTrack);
    assert!(r.timeline(|t| t.dialog.is_some()));
}

/// An audio file and a recording behind it are joined, while the file plays alone.
#[gpui::test]
fn the_list_shows_a_joined_file_and_what_nothing_uses_any_more(cx: &mut TestAppContext) {
    let (mut r, _) = record_after_drums(cx, 0.75);
    let uses = |r: &mut Rig, rows: [&'static str; 3]| {
        for row in rows {
            assert!(r.is_shown(row), "{row}");
        }
        r.cx.read(|cx| {
            let w = r.document.read(cx);
            for file in w.session().editor().audio_files() {
                let state = w.file_state(file.file);
                assert_ne!(state, moss_project_session::FileState::Missing);
            }
        });
    };
    r.press("cmd-a", false);
    let old = r.selected();
    assert_eq!(old.len(), 2);
    r.press("f", false);
    assert_eq!(r.list_state().0, 2);
    r.press("alt-space", false);
    let file =
        |r: &Rig| (r.cx).read(|cx| r.document.read(cx).session().listening().map(|it| it.file));
    let heard = file(&r);
    assert!(heard.is_some());
    // The keys go back to the song, and both regions stay selected.
    let region = r.at(TICKS_PER_QUARTER, 0);
    r.click(region);
    r.press("cmd-a", false);
    r.press("cmd-j", false);
    finish_join(&mut r);
    assert_eq!(file(&r), heard);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_eq!(r.list_state(), (3, 2, Some(0)));
    uses(&mut r, ["file-0-uses-1", "file-1-uses-0", "file-2-uses-0"]);
    let below = r.at(TICKS_PER_QUARTER, 1);
    r.click(below);
    assert_eq!(r.selected(), []);
    r.click_widget("file-fold-0");
    r.frames();
    r.click_widget("file-region-0-0");
    assert_eq!(r.selected(), [joined]);

    r.press("cmd-z", false);
    assert_eq!(r.list_state().1, 1);
    uses(&mut r, ["file-0-uses-0", "file-1-uses-1", "file-2-uses-1"]);
    r.press("shift-cmd-z", false);
    assert_eq!(r.list_state().1, 2);
    uses(&mut r, ["file-0-uses-1", "file-1-uses-0", "file-2-uses-0"]);
}

#[gpui::test]
fn the_list_does_not_join_the_regions_of_the_song(cx: &mut TestAppContext) {
    use crate::commands::{FlattenAndMerge, Join};

    let (mut r, _) = record_after_drums(cx, 0.75);
    let can = |r: &mut Rig| {
        r.frames();
        (r.cx).update(|window, cx| window.is_action_available(&Join, cx))
    };
    r.press("cmd-a", false);
    let old = r.selected();
    assert!(can(&mut r));
    r.press("f", false);
    r.list_state();
    r.click_widget("file-1");
    assert_eq!(r.selected(), old);
    assert!(!can(&mut r));
    let before = r.project(Clone::clone);
    r.press("cmd-j", false);
    r.tick();
    // A file of the song may still be loading.
    let jobs = r.document.read_with(r.cx, |w, _| w.session().jobs());
    assert!(
        jobs.iter().all(|job| job.name != "Joined Regions"),
        "{jobs:?}"
    );
    assert!(r.project(|p| *p == before));

    // The menu of a region belongs to the song.
    let region = r.at(TICKS_PER_QUARTER, 0);
    r.right_click(region);
    assert_eq!(r.selected(), old);
    r.click_widget("Join Regions");
    finish_join(&mut r);
    assert_eq!(r.selected().len(), 1);

    // A folder that needs a file, too.
    let folder = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let clip = e.project().clips().next().unwrap().clone();
            let old = e.project().recording(clip.source).unwrap().clone();
            let takes = moss_project_model::NewTakes {
                file: old.file,
                frames: old.frames,
                bpm: e.project().bpm(),
                takes: [0., 4_800.]
                    .map(|frame| moss_project_model::NewTake {
                        start: 8 * TICKS_PER_WHOLE,
                        end: 9 * TICKS_PER_WHOLE,
                        frame,
                    })
                    .to_vec(),
            };
            let folder = e.record_takes(clip.track, &takes, "Verse")?[0];
            let region = e.project().clip(folder).unwrap();
            let stroke = moss_project_model::Stroke {
                start: region.source_start,
                end: region.source_start + TICKS_PER_QUARTER,
                take: Some(e.project().takes_of(region).unwrap().takes[0].id),
            };
            e.comp(folder, &[stroke])?;
            Ok(folder)
        })
        .unwrap()
    });
    let track = r.clip(folder).0;
    (r.document).update(r.cx, |w, cx| w.select(Some(track), vec![folder], cx));
    let can = |r: &mut Rig| {
        r.frames();
        (r.cx).update(|window, cx| window.is_action_available(&FlattenAndMerge, cx))
    };
    assert!(can(&mut r));
    r.click_widget("file-0");
    assert!(!can(&mut r));
    assert_eq!(r.selected(), [folder]);
}

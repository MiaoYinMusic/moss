//! Exercise audio editor input.

use super::*;
use crate::commands::{
    DeleteSelection, NextRegion, PreviousRegion, SliceAtTransients, ZoomIn, ZoomToFit,
    ZoomVerticalIn,
};
use crate::ui_tests::zoom::{HANDS, cursor_style, draw_around, let_go, zoom_tool};
use gpui::{Entity, MouseUpEvent, Render, TestAppContext, VisualTestContext, div};
use moss_project_model::{
    ClipTarget, Editor, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, TICKS_PER_WHOLE as BAR, demo,
};
use moss_project_session::Transient;
use std::cell::RefCell;
use std::rc::Rc;

const DRUMS: ClipId = ClipId::from_raw(0x1001);
const ALT: Modifiers = Modifiers {
    alt: true,
    control: false,
    shift: false,
    platform: false,
    function: false,
};
/// Switches the grid off for one drag, but for what can be told apart.
const FINE: Modifiers = Modifiers {
    control: true,
    shift: true,
    ..ALT
};
/// Without Option, which with Shift means the fine pitch of a note.
const FINE_TIME: Modifiers = Modifiers { alt: false, ..FINE };

/// What the focused editor does not use reaches the window.
struct Parent(Entity<AudioEditor>, Rc<RefCell<Vec<&'static str>>>);
impl Render for Parent {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (deleted, zoomed) = (self.1.clone(), self.1.clone());
        let (before, after) = (self.1.clone(), self.1.clone());
        div()
            .size_full()
            .key_context("Daw")
            .child(self.0.clone())
            .on_action(move |_: &DeleteSelection, _, _| deleted.borrow_mut().push("delete"))
            .on_action(move |_: &ZoomIn, _, _| zoomed.borrow_mut().push("zoom"))
            .on_action(move |_: &PreviousRegion, _, _| before.borrow_mut().push("previous"))
            .on_action(move |_: &NextRegion, _, _| after.borrow_mut().push("next"))
            .on_action(|_: &SliceAtTransients, _, _| {})
    }
}

/// The editor next to a project that does what it asks for.
struct Rig<'a> {
    editor: Entity<AudioEditor>,
    project: Editor,
    cx: &'a mut VisualTestContext,
    events: Rc<RefCell<Vec<AudioEvent>>>,
    /// Reached the window.
    passed_on: Rc<RefCell<Vec<&'static str>>>,
    hits: Vec<i64>,
}

impl<'a> Rig<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(crate::commands::bind_keys);
        let editor = cx.new(AudioEditor::new);
        let events = Rc::new(RefCell::new(Vec::new()));
        let queue = events.clone();
        cx.update(|cx| {
            cx.subscribe(&editor, move |_, e: &AudioEvent, _| {
                queue.borrow_mut().push(e.clone())
            })
            .detach()
        });
        let passed_on = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view(|_, _| Parent(editor.clone(), passed_on.clone()));
        cx.simulate_resize(size(px(1040.0), px(320.0)));
        let mut project = demo::editor(2, 7);
        let clip = project.project().clip(DRUMS).unwrap().clone();
        project
            .set_track_flex(clip.track, Some(FlexMode::Slicing))
            .unwrap();
        let mut rig = Self {
            editor,
            project,
            cx,
            events,
            passed_on,
            // At 120 BPM, an eighth note is 12 000 frames.
            hits: (1..8).map(|i| i * 12_000).collect(),
        };
        rig.show(&[DRUMS]);
        rig
    }

    fn show(&mut self, selected: &[ClipId]) {
        let project = self.project.project();
        let track = project.clip(DRUMS).unwrap().track;
        let hits = self.hits.iter().map(|frame| Transient {
            frame: *frame as u64,
            loudest: *frame as u64 + 480,
            strength: 1.0,
        });
        let analysis = Arc::new(Analysis {
            transients: hits.collect(),
            mode: FlexMode::Slicing,
        });
        let mut regions: Vec<_> = (project.clips_on(track))
            .map(|clip| AudioRegion {
                period: clip.length,
                clip: clip.clone(),
                recording: project.recording(clip.source).unwrap().clone(),
                flex: project.flex(clip.source),
                edges: project.flex_edges(clip).unwrap(),
                pitches: Some(Arc::new(moss_project_session::Pitches {
                    source: Some(clip.source),
                    notes: vec![
                        moss_project_model::PitchNote::new(12_000, 36_000, 6000),
                        moss_project_model::PitchNote {
                            shift: -45,
                            ..moss_project_model::PitchNote::new(36000, 60000, 6200)
                        },
                    ],
                    curve: Arc::from([]),
                    version: moss_project_model::PITCH_VERSION,
                })),
                analysis: Some(analysis.clone()),
                peaks: None,
                frames: None,
                name: clip.name.clone(),
                colors: crate::widgets::theme::track(0),
            })
            .collect();
        regions.sort_by_key(|region| region.clip.start);
        let content = AudioContent {
            track,
            name: "Drums".into(),
            mode: project.track(track).unwrap().flex,
            regions,
            bars: project.bars().clone(),
            tempo: project.tempo().clone(),
        };
        let selected = selected.to_vec();
        self.editor
            .update(self.cx, |e, cx| e.set_content(Some(content), selected, cx));
        self.cx.run_until_parked();
    }

    fn read<T>(&self, f: impl FnOnce(&AudioEditor) -> T) -> T {
        self.cx.read(|cx| f(self.editor.read(cx)))
    }

    /// Where this frame of the drums is heard now, in the upper or lower half.
    fn at(&self, frame: i64, part: f32) -> Pt {
        self.read(|e| {
            let region = e.region(DRUMS).unwrap();
            let waves = e.waves();
            let y = waves.top() + waves.size.height * part;
            point(e.x(region.tick_of(&region.flex, frame)), y)
        })
    }

    fn click(&mut self, at: Pt, count: usize) {
        let down = MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: count,
            ..Default::default()
        };
        let up = MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count: count,
            ..Default::default()
        };
        self.cx.simulate_event(down);
        self.cx.simulate_event(up);
    }

    fn backspace(&mut self, is_held: bool) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("backspace").unwrap(),
            is_held,
            prefer_character_input: false,
        });
    }

    fn let_backspace_go(&mut self) {
        self.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("backspace").unwrap(),
        });
    }

    /// The middles of the notes of a region, from left to right.
    fn notes(&self, clip: ClipId) -> Vec<(u64, Pt)> {
        self.read(|e| {
            let r = e.region(clip).unwrap();
            let notes = r.notes().map(|n| (n.from, e.bar(r, n, 0).center()));
            let mut notes: Vec<_> = notes.collect();
            notes.sort_by(|(_, a), (_, b)| f32::from(a.x).total_cmp(&b.x.into()));
            notes
        })
    }

    fn chosen(&self) -> Vec<u64> {
        self.read(|e| e.pitch.selected.iter().copied().collect())
    }

    fn turn_on_flex_pitch(&mut self) {
        let track = self.project.project().clip(DRUMS).unwrap().track;
        let mode = Some(FlexMode::Pitch);
        self.project.set_track_flex(track, mode).unwrap();
        self.show(&[DRUMS]);
    }

    fn double_click(&mut self, at: Pt) {
        self.click(at, 1);
        self.click(at, 2);
    }

    /// The same drums on their own track, three beats later.
    fn copy(&mut self) -> ClipId {
        let clip = self.project.project().clip(DRUMS).unwrap().clone();
        let target = ClipTarget {
            clip: DRUMS,
            track: clip.track,
            start: clip.start + 3 * TICKS_PER_QUARTER,
        };
        self.project.copy_clips(&[target], false).unwrap()[0]
    }

    fn drag(&mut self, from: Pt, to: Pt, modifiers: Modifiers) {
        let button = MouseButton::Left;
        self.cx.simulate_mouse_down(from, button, NONE);
        let middle = from + (to - from) / 2.0;
        self.cx.simulate_mouse_move(middle, button, modifiers);
        self.cx.simulate_mouse_move(to, button, modifiers);
        self.cx.simulate_mouse_up(to, button, modifiers);
    }

    fn scroll_sideways(&mut self, at: Pt, pixels: f32) {
        self.cx.simulate_event(ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(pixels), px(0.))),
            touch_phase: TouchPhase::Started,
            ..Default::default()
        });
        self.cx.run_until_parked();
    }

    fn take(&self) -> Vec<AudioEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// Carries out the only edit that was asked for, and returns the markers.
    fn apply(&mut self) -> Vec<(i64, i64)> {
        match &self.take()[..] {
            [
                AudioEvent::Flex {
                    clip,
                    points,
                    label,
                },
            ] => {
                self.project.flex(*clip, points, label).unwrap();
            }
            [AudioEvent::DeleteMarker { clip, frame }] => {
                self.project.delete_flex_markers(*clip, &[*frame]).unwrap();
            }
            other => panic!("{other:?}"),
        }
        self.show(&[DRUMS]);
        let project = self.project.project();
        let source = project.clip(DRUMS).unwrap().source;
        let map = project.flex(source);
        map.points().iter().map(|p| (p.frame, p.heard_at)).collect()
    }
}

const NONE: Modifiers = Modifiers { alt: false, ..ALT };

#[gpui::test]
fn an_open_question_keeps_menu_commands_from_the_audio_editor(cx: &mut TestAppContext) {
    use crate::commands::ToggleFlex;

    let rig = Rig::new(cx);
    let focus = rig.read(|e| e.focus.clone());
    rig.cx.update(|window, cx| {
        focus.focus(window, cx);
    });
    rig.cx.dispatch_action(ToggleFlex);
    assert_eq!(rig.take(), [AudioEvent::ToggleFlex]);

    rig.cx.update(|window, cx| {
        crate::file_dialogs::ask("Replace it?", None, &[n!("Cancel")], window, cx).detach();
    });
    rig.cx.update(|window, cx| window.simulate_next_frame(cx));
    rig.cx.dispatch_action(ToggleFlex);
    assert!(rig.take().is_empty());

    rig.cx.simulate_prompt_answer("Cancel");
    rig.cx.run_until_parked();
    rig.cx.update(|window, cx| window.simulate_next_frame(cx));
    rig.cx.dispatch_action(ToggleFlex);
    assert_eq!(rig.take(), [AudioEvent::ToggleFlex]);
}

#[gpui::test]
fn the_upper_half_makes_one_marker_and_the_lower_half_three(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    // Next to a hit, the marker goes right onto it.
    let near = rig.at(36_000, 0.25) + point(px(3.0), px(0.0));
    rig.click(near, 1);
    assert_eq!(rig.apply(), [(36_000, 36_000)]);
    let low = rig.at(72_000, 0.75);
    rig.click(low, 1);
    let all = [
        (36_000, 36_000),
        (60_000, 60_000),
        (72_000, 72_000),
        (84_000, 84_000),
    ];
    assert_eq!(rig.apply(), all);
    // A click on a marker only chooses it.
    let marker = rig.at(60_000, 0.75);
    rig.click(marker, 1);
    assert_eq!(rig.take(), []);
    assert_eq!(rig.read(|e| e.marker), Some((DRUMS, 60_000)));
}

#[gpui::test]
fn a_dragged_hit_snaps_to_the_grid_and_the_others_stay(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    // To the third beat, from a sixteenth after it.
    rig.hits[3] = 54_000;
    rig.show(&[DRUMS]);
    let (from, to) = (rig.at(54_000, 0.75), rig.at(48_000, 0.75));
    rig.drag(from, to + point(px(2.0), px(0.0)), NONE);
    let points = [(36_000, 36_000), (54_000, 48_000), (60_000, 60_000)];
    assert_eq!(rig.apply(), points);
    // Without the grid, it goes where the pointer is.
    let from = rig.at(54_000, 0.25);
    rig.drag(from, from + point(px(11.0), px(0.0)), FINE);
    let heard = rig.apply()[1].1;
    let frames_per_px = rig.read(|e| e.viewport.ticks_per_px()) * 1.5625;
    let wanted = 48_000.0 + 11.0 * frames_per_px;
    let tick = TICKS_PER_SHOWN_TICK as f64 * 1.5625;
    assert!((heard as f64 - wanted).abs() <= tick, "{heard} {wanted}");
}

#[gpui::test]
fn a_marker_follows_a_still_pointer_when_the_view_zooms(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let frame = 24_000;
    let marker = rig.at(frame, 0.25);
    rig.click(marker, 1);
    rig.apply();
    let from = marker + point(px(3.), px(0.));
    let to = from + point(px(18.), px(0.));
    let offset = rig.read(|e| e.tick(from.x) - e.tick(marker.x));
    rig.cx.simulate_mouse_down(from, MouseButton::Left, NONE);
    rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE);

    let under = rig.read(|e| e.tick(to.x));
    rig.cx.dispatch_action(ZoomIn);
    rig.cx.run_until_parked();
    assert_ne!(rig.read(|e| e.tick(to.x)), under);
    rig.read(|e| {
        let shown = e.place_of(DRUMS, frame).unwrap().x;
        let wanted = e.x(e.tick(to.x) - offset);
        assert!((shown - wanted).abs() < px(1.), "{shown:?} {wanted:?}");
    });
    assert_eq!(rig.take(), []);
    let shown = rig.read(|e| e.place_of(DRUMS, frame).unwrap());
    rig.cx.simulate_mouse_up(to, MouseButton::Left, FINE);
    rig.apply();
    assert_eq!(rig.read(|e| e.place_of(DRUMS, frame).unwrap()), shown);
}

#[gpui::test]
fn a_marker_click_does_not_move_it_when_the_view_zooms(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let at = rig.at(24_000, 0.25);
    rig.click(at, 1);
    rig.apply();
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    let under = rig.read(|e| e.tick(at.x));
    rig.cx.dispatch_action(ZoomIn);
    rig.cx.run_until_parked();
    assert_ne!(rig.read(|e| e.tick(at.x)), under);
    rig.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn a_vertical_marker_drag_does_not_move_it_when_the_view_zooms(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let at = rig.at(24_000, 0.25);
    rig.click(at, 1);
    rig.apply();
    let to = at + point(px(0.), px(18.));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE);
    let under = rig.read(|e| e.tick(to.x));
    rig.cx.dispatch_action(ZoomIn);
    rig.cx.run_until_parked();
    rig.read(|e| {
        assert_ne!(e.tick(to.x), under);
        let region = e.region(DRUMS).unwrap();
        let original = region.tick_of(&region.flex, 24_000);
        assert_eq!(e.place_of(DRUMS, 24_000).unwrap().x, e.x(original));
    });
    rig.cx.simulate_mouse_up(to, MouseButton::Left, FINE);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn a_marker_stays_between_its_neighbours(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (from, to) = (rig.at(48_000, 0.75), rig.at(84_000, 0.75));
    rig.drag(from, to, NONE);
    let heard = rig.apply()[1];
    // An eighth of what lay between them is left.
    assert_eq!(heard, (48_000, 60_000 - 1_500));
}

#[gpui::test]
fn a_marker_goes_away_by_a_double_click_or_the_delete_key(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for frame in [24_000, 60_000] {
        let at = rig.at(frame, 0.25);
        rig.click(at, 1);
        rig.apply();
    }
    let at = rig.at(24_000, 0.75);
    rig.double_click(at);
    assert_eq!(rig.apply(), [(60_000, 60_000)]);
    let at = rig.at(60_000, 0.75);
    rig.click(at, 1);
    rig.cx.simulate_keystrokes("backspace");
    assert_eq!(rig.apply(), []);
    assert!(rig.passed_on.borrow().is_empty());
    rig.let_backspace_go();
    // Without a marker, the key is about the region again.
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("backspace cmd-right"));
    assert_eq!(*rig.passed_on.borrow(), ["delete"]);
}

/// One press, however long, is about one thing.
#[gpui::test]
fn a_held_delete_key_takes_only_the_marker(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for frame in [24_000, 60_000] {
        let at = rig.at(frame, 0.25);
        rig.click(at, 1);
        rig.apply();
    }
    let at = rig.at(24_000, 0.75);
    rig.click(at, 1);
    rig.backspace(false);
    assert_eq!(rig.apply(), [(60_000, 60_000)]);
    // X11 does not say that a key repeats.
    for is_held in [true, true, true, false, false, false] {
        rig.backspace(is_held);
    }
    assert_eq!(rig.take(), []);
    assert!(rig.passed_on.borrow().is_empty());
    // The next press is about the region.
    rig.let_backspace_go();
    rig.backspace(false);
    assert_eq!(rig.take(), []);
    assert_eq!(*rig.passed_on.borrow(), ["delete"]);
}

/// The hand on the mouse does not wait for the one on the keys.
#[gpui::test]
fn a_click_does_not_free_a_held_delete_key(cx: &mut TestAppContext) {
    for place in ["the ruler", "another marker", "an empty place"] {
        let mut cx = cx.clone();
        let mut rig = Rig::new(&mut cx);
        for frame in [24_000, 60_000] {
            let at = rig.at(frame, 0.25);
            rig.click(at, 1);
            rig.apply();
        }
        let at = rig.at(24_000, 0.25);
        rig.click(at, 1);
        rig.backspace(false);
        assert_eq!(rig.apply(), [(60_000, 60_000)]);
        rig.backspace(true);
        let marker = rig.at(60_000, 0.25);
        let beside = match place {
            "the ruler" => point(at.x, rig.read(|e| e.areas.ruler.center().y)),
            "another marker" => marker,
            _ => rig.read(|e| e.areas.lane.bottom_right()) - point(px(5.0), px(5.0)),
        };
        rig.click(beside, 1);
        rig.take();
        rig.backspace(true);
        rig.backspace(false);
        assert_eq!(rig.take(), [], "{place}");
        assert!(rig.passed_on.borrow().is_empty(), "{place}");
        // The next press is about what was clicked.
        rig.let_backspace_go();
        rig.backspace(false);
        let is_marker = place == "another marker";
        assert_eq!(rig.take().len(), usize::from(is_marker), "{place}");
        assert_eq!(rig.passed_on.borrow().is_empty(), is_marker, "{place}");
    }
}

/// Another window has seen it, or nobody: a Mac does not tell while ⌘ is down.
#[gpui::test]
fn a_delete_key_that_comes_up_unseen_holds_nothing_back(cx: &mut TestAppContext) {
    for why in ["the focus goes", "the window goes", "another key"] {
        let mut cx = cx.clone();
        let mut rig = Rig::new(&mut cx);
        rig.cx.update(|window, _| window.activate_window());
        rig.cx.run_until_parked();
        let at = rig.at(24_000, 0.25);
        rig.click(at, 1);
        rig.apply();
        rig.click(at, 1);
        rig.backspace(false);
        assert_eq!(rig.apply(), []);
        let focus = rig.read(|e| e.focus.clone());
        match why {
            "the focus goes" => rig.cx.update(|window, cx| window.blur(cx)),
            "the window goes" => rig.cx.deactivate_window(),
            _ => rig.cx.simulate_keystrokes("x"),
        }
        rig.cx.run_until_parked();
        rig.cx.update(|window, cx| {
            window.activate_window();
            focus.focus(window, cx);
        });
        rig.cx.run_until_parked();
        rig.backspace(false);
        assert_eq!(*rig.passed_on.borrow(), ["delete"], "{why}");
    }
}

#[gpui::test]
fn the_delete_key_waits_while_a_marker_is_held(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let at = rig.at(24_000, 0.25);
    rig.click(at, 1);
    rig.apply();
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.backspace(false);
    rig.backspace(true);
    assert_eq!(rig.take(), []);
    assert!(rig.passed_on.borrow().is_empty());
    rig.let_backspace_go();
    // The drag goes on.
    let to = at + point(px(20.0), px(0.0));
    rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE);
    rig.cx.simulate_mouse_up(to, MouseButton::Left, FINE);
    let points = rig.apply();
    let heard = points.iter().find(|(frame, _)| *frame == 24_000).unwrap().1;
    assert!(heard > 24_000, "{points:?}");
}

/// Delete in the Edit menu has no key that comes up.
#[gpui::test]
fn the_delete_key_works_after_delete_in_the_menu(cx: &mut TestAppContext) {
    for with in ["the mouse", "enter"] {
        let mut cx = cx.clone();
        let mut rig = Rig::new(&mut cx);
        let at = rig.at(24_000, 0.25);
        rig.click(at, 1);
        rig.apply();
        rig.click(at, 1);
        if with == "enter" {
            rig.cx.simulate_keystrokes("down enter");
        }
        rig.cx.dispatch_action(DeleteSelection);
        assert_eq!(rig.apply(), []);
        assert!(rig.passed_on.borrow().is_empty());
        rig.backspace(false);
        assert_eq!(*rig.passed_on.borrow(), ["delete"], "{with}");
    }
}

/// The grid would pull at a marker or a note that lies beside it, and stretch the sound.
#[gpui::test]
fn a_slip_on_a_marker_off_the_grid_stretches_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.hits[3] = 55_000;
    rig.show(&[DRUMS]);
    let at = rig.at(55_000, 0.25);
    let slip = |x, y| at + point(px(x), px(y));
    // A new one is made where the sound is.
    rig.drag(at, slip(0.0, 5.0), NONE);
    assert_eq!(rig.apply(), [(55_000, 55_000)]);
    for to in [slip(0.0, 5.0), slip(0.0, -5.0), slip(3.0, 2.0)] {
        rig.drag(at, to, NONE);
        assert_eq!(rig.take(), [], "to {to:?}");
    }
    // There and back.
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    for to in [slip(30.0, 0.0), slip(1.0, 0.0)] {
        rig.cx.simulate_mouse_move(to, MouseButton::Left, NONE);
    }
    rig.cx
        .simulate_mouse_up(slip(1.0, 0.0), MouseButton::Left, NONE);
    assert_eq!(rig.take(), []);
    // Aside, it goes to the grid, and the ends of the recording stay.
    rig.drag(at, slip(-6.0, 0.0), NONE);
    assert_eq!(rig.apply(), [(0, 0), (55_000, 54_000), (240_000, 240_000)]);
}

#[gpui::test]
fn a_slip_on_a_note_off_the_grid_stretches_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    let target = ClipTarget {
        clip: DRUMS,
        track,
        start: 100 * TICKS_PER_SHOWN_TICK,
    };
    rig.project.move_clips(&[target]).unwrap();
    rig.turn_on_flex_pitch();
    let note = rig.read(|e| {
        let r = e.region(DRUMS).unwrap();
        let first = r.notes().next().unwrap();
        e.bar(r, first, 0)
    });
    let y = note.center().y;
    let (left, right) = (
        point(note.left() + px(1.0), y),
        point(note.right() - px(1.0), y),
    );
    for (what, at, slips) in [
        ("left edge", left, [(0.0, 5.0), (0.0, -3.0), (3.0, 1.0)]),
        ("right edge", right, [(0.0, 5.0), (0.0, -3.0), (-3.0, 1.0)]),
        ("note", note.center(), [(2.0, 0.0), (3.0, 1.0), (-3.0, 0.0)]),
    ] {
        for (x, y) in slips {
            rig.drag(at, at + point(px(x), px(y)), NONE);
            assert_eq!(rig.take(), [], "{what}, {x} aside and {y} down");
        }
        // Aside, it moves.
        rig.drag(at, at + point(px(12.0), px(0.0)), NONE);
        let events = rig.take();
        let is_moved = matches!(
            events[..],
            [AudioEvent::Pitch {
                action: PitchAction::Move(..),
                ..
            }]
        );
        assert!(is_moved, "{what}: {events:?}");
    }
}

/// Eighth triplets have no lines in 6/8, sixteenth triplets have. The song begins in 4/4, but
/// where the note is counts.
#[gpui::test]
fn the_keys_move_a_pitch_by_a_beat_if_the_division_does_not_fit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let signature = moss_project_model::TimeSignature::new(6, 8);
    let before_the_note = TICKS_PER_QUARTER / 4;
    (rig.project.set_signature(before_the_note, signature)).unwrap();
    rig.turn_on_flex_pitch();
    let note = rig.read(|e| {
        let r = e.region(DRUMS).unwrap();
        let first = r.notes().next().unwrap();
        e.bar(r, first, 0)
    });
    rig.click(note.center(), 1);
    rig.take();
    // An eighth lasts a quarter of a second.
    for (division, frames) in [(12, 12_000), (24, 4_000)] {
        rig.editor
            .update(rig.cx, |editor, cx| editor.set_division(division, cx));
        (rig.cx).simulate_keystrokes(&crate::commands::pressed("alt-right"));
        let events = rig.take();
        let [
            AudioEvent::Pitch {
                action: PitchAction::Move(way, ..),
                ..
            },
        ] = &events[..]
        else {
            panic!("{events:?}")
        };
        assert_eq!(*way, frames, "/{division}");
    }
}

#[gpui::test]
fn without_flex_a_press_changes_nothing(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    rig.project.set_track_flex(track, None).unwrap();
    rig.show(&[DRUMS]);
    let (from, to) = (rig.at(24_000, 0.75), rig.at(36_000, 0.75));
    rig.drag(from, to, NONE);
    assert_eq!(rig.take(), []);
    // A region that is not selected is selected first, also with Flex.
    let mode = Some(FlexMode::Polyphonic);
    rig.project.set_track_flex(track, mode).unwrap();
    rig.show(&[]);
    let select = AudioEvent::Select {
        clip: DRUMS,
        extend: false,
    };
    rig.click(from, 1);
    assert_eq!(rig.take(), [select]);
}

#[gpui::test]
fn somebody_elses_edit_does_not_end_a_drag_but_a_deletion_does(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (from, to) = (rig.at(48_000, 0.75), rig.at(54_000, 0.75));
    let button = MouseButton::Left;
    rig.cx.simulate_mouse_down(from, button, NONE);
    rig.cx.simulate_mouse_move(to, button, NONE);
    let other = FlexPoint::new(12_000, 13_000);
    rig.project.flex(DRUMS, &[other], "Somebody").unwrap();
    rig.show(&[DRUMS]);
    rig.cx.simulate_mouse_up(to, button, NONE);
    let points = rig.apply();
    assert!(points.contains(&(12_000, 13_000)), "{points:?}");
    assert!(points.contains(&(48_000, 54_000)), "{points:?}");
    let at = rig.at(48_000, 0.75);
    rig.cx.simulate_mouse_down(at, button, NONE);
    rig.project.delete_flex_markers(DRUMS, &[48_000]).unwrap();
    rig.show(&[DRUMS]);
    rig.cx.simulate_mouse_move(to, button, NONE);
    rig.cx.simulate_mouse_up(to, button, NONE);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn the_ruler_moves_the_playhead_on_the_grid(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let at = rig.at(48_000, 0.5);
    let in_ruler = point(at.x + px(2.0), rig.read(|e| e.areas.ruler.center().y));
    rig.click(in_ruler, 1);
    let start = rig.project.project().clip(DRUMS).unwrap().start;
    let half_a_bar = moss_project_model::TICKS_PER_WHOLE / 2;
    assert_eq!(rig.take(), [AudioEvent::GoTo(start + half_a_bar)]);
}

#[gpui::test]
fn a_close_look_reads_the_file_itself(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let mut region = rig.read(|e| e.region(DRUMS).unwrap().clone());
    let mut samples = vec![0.0; 2_000];
    (samples[2 * 500], samples[2 * 501 + 1]) = (0.75, -0.5);
    region.frames = Some(samples.into());
    assert_eq!(region.range(None, 490.0, 500.0), (0.0, 0.75));
    assert_eq!(region.range(None, 500.2, 501.0), (-0.5, 0.75));
    assert_eq!(region.range(None, 502.0, 600.0), (0.0, 0.0));
    // Behind the end, there is silence.
    assert_eq!(region.range(None, 5_000.0, 5_010.0), (0.0, 0.0));
    let [left, right] = [Channel::Left, Channel::Right].map(Some);
    assert_eq!(region.range(left, 500.2, 501.0), (0.0, 0.75));
    assert_eq!(region.range(right, 500.2, 501.0), (-0.5, 0.0));
}

impl Rig<'_> {
    /// `loud` has frames and how far each channel swings there. Elsewhere there is silence. Only a
    /// close look has the file itself.
    fn hear(&mut self, loud: &[(Range<usize>, [f32; 2])], is_close: bool) {
        let mut samples = vec![0.0; 2 * 96_000];
        for (frames, levels) in loud {
            let frames = samples.as_chunks_mut().0[frames.clone()].iter_mut();
            for (frame, sign) in frames.zip([1.0, -1.0].into_iter().cycle()) {
                *frame = levels.map(|level| sign * level);
            }
        }
        let mut peaks = Peaks::new();
        peaks.append(&samples).unwrap();
        self.editor.update(self.cx, |editor, cx| {
            let region = &mut editor.content.as_mut().unwrap().regions[0];
            region.peaks = Some(Arc::new(peaks));
            region.frames = is_close.then(|| samples.into());
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    fn drawn(&mut self, color: impl Fn(&AudioEditor) -> gpui::Hsla) -> Vec<Rect> {
        let color = self.read(color);
        self.cx.update(|window, _| {
            let quads = window.painted_quads();
            let quads = quads.iter();
            let quads = quads.filter(|quad| quad.background.as_solid() == Some(color));
            let quads = quads.map(|quad| quad.bounds.map(|v| px(v.0 / window.scale_factor())));
            quads.collect()
        })
    }

    fn columns(&mut self) -> Vec<Rect> {
        self.columns_in(|wave| wave)
    }

    fn columns_in(&mut self, ink: impl Fn(gpui::Hsla) -> gpui::Hsla) -> Vec<Rect> {
        let mut columns = self.drawn(|e| ink(e.regions()[0].colors.wave));
        // Not the middle lines.
        columns.retain(|column| column.size.height > px(2.0) && column.size.width < px(2.0));
        columns
    }

    /// Whether one waveform lies around the middle of everything.
    fn is_one_waveform(&mut self, columns: &[Rect]) -> bool {
        let middle = self.read(|e| e.waves().center().y);
        let is_there = |column: &Rect| (column.center().y - middle).abs() <= px(1.0);
        !columns.is_empty() && columns.iter().all(is_there)
    }

    /// The line between the two channels.
    fn divider(&mut self) -> Option<Pixels> {
        let middle = self.read(|e| e.waves().center().y);
        let mut lines = self.drawn(|_| crate::widgets::theme::border());
        lines.retain(|line| (line.top() - middle).abs() <= px(1.0) && line.size.width > px(100.0));
        assert!(lines.len() <= 1, "{lines:?}");
        lines.first().map(|line| line.top())
    }
}

#[gpui::test]
fn a_click_on_the_left_is_only_above_the_divider(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for is_close in [false, true] {
        for (levels, is_left) in [([0.8, 0.0], true), ([0.0, 0.8], false)] {
            rig.hear(&[(24_000..24_400, levels)], is_close);
            let divider = rig.divider().expect("two waveforms");
            let columns = rig.columns();
            assert!(!columns.is_empty(), "{is_close} {levels:?}");
            for column in columns {
                let is_above = column.bottom() <= divider;
                assert_eq!(is_above, is_left, "{column:?}, {divider:?}");
                assert!(is_above || column.top() >= divider, "{column:?}");
            }
        }
    }
}

#[gpui::test]
fn a_mono_file_stays_one_waveform(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.hear(&[(24_000..24_400, [0.8, 0.8])], false);
    assert_eq!(rig.divider(), None);
    let columns = rig.columns();
    assert!(rig.is_one_waveform(&columns), "{columns:?}");
}

/// Also after an edge was moved and with a marker of Flex Time.
#[gpui::test]
fn both_channels_begin_and_end_at_the_same_place(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let mut last = None;
    for step in 0..3 {
        match step {
            1 => {
                let clip = rig.project.project().clip(DRUMS).unwrap().clone();
                let end = clip.end() - TICKS_PER_QUARTER;
                rig.project.trim_right(&[(DRUMS, end)]).unwrap();
            }
            2 => rig
                .project
                .flex(DRUMS, &[FlexPoint::new(24_000, 30_000)], "Flex")
                .unwrap(),
            _ => {}
        }
        rig.show(&[DRUMS]);
        rig.hear(&[(0..96_000, [0.4, 0.8])], false);
        let divider = rig.divider().unwrap();
        let (above, below): (Vec<_>, Vec<_>) = rig
            .columns()
            .into_iter()
            .partition(|c| c.bottom() <= divider);
        let edges = |columns: &[Rect]| -> Vec<_> { columns.iter().map(|c| c.left()).collect() };
        assert!(above.len() > 100);
        assert_eq!(edges(&above), edges(&below), "step {step}");
        let right = above.last().unwrap().right();
        // The edge has moved, and the marker moves nothing there.
        assert_eq!(last.is_some_and(|last| right < last), step == 1);
        last = Some(right);
    }
}

#[gpui::test]
fn a_low_window_shows_one_waveform(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.hear(&[(24_000..24_400, [0.8, 0.0])], false);
    let above = rig.read(|e| e.waves().size.height);
    assert!(rig.divider().is_some());
    let low = px(320.0) - above + px(90.0);
    rig.cx.simulate_resize(size(px(1040.0), low));
    rig.cx.run_until_parked();
    assert_eq!(rig.divider(), None);
    assert!(!rig.columns().is_empty());
}

/// In Flex Pitch, one waveform lies behind the notes.
#[gpui::test]
fn the_notes_of_flex_pitch_have_one_waveform_behind_them(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    let mode = Some(FlexMode::Pitch);
    rig.project.set_track_flex(track, mode).unwrap();
    rig.show(&[DRUMS]);
    rig.hear(&[(24_000..24_400, [0.8, 0.0])], false);
    let columns = rig.columns_in(|wave| wave.opacity(0.23));
    assert!(rig.is_one_waveform(&columns), "{columns:?}");
}

#[gpui::test]
#[ignore = "release benchmark"]
fn painting_an_hour_of_stereo(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    rig.cx.simulate_resize(size(px(1400.0), px(320.0)));
    for (what, right) in [("one waveform", 1.0), ("two waveforms", -0.7)] {
        let wave = |i: usize| (i as f32 * 0.01).sin() * (i % 96_000) as f32 / 96_000.0;
        let mut peaks = Peaks::new();
        for part in 0..3_600 {
            let frames = (0..48_000).map(|i| wave(part * 48_000 + i));
            let samples: Vec<_> = frames.flat_map(|x| [x, right * x]).collect();
            peaks.append(&samples).unwrap();
        }
        let peaks = Arc::new(peaks);
        rig.editor.update(rig.cx, |editor, _| {
            let region = &mut editor.content.as_mut().unwrap().regions[0];
            region.recording.frames = 3_600 * 48_000;
            region.peaks = Some(peaks);
        });
        let start = std::time::Instant::now();
        for _ in 0..200 {
            rig.editor.update(rig.cx, |_, cx| cx.notify());
            rig.cx.run_until_parked();
        }
        eprintln!("{what}: {:?} for a frame", start.elapsed() / 200);
    }
}

#[gpui::test]
fn adjacent_peaks_over_full_scale_share_one_red_line_even_when_zoomed(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let mut peaks = Peaks::new();
    for level in [0.75, 0.375, -0.75] {
        peaks.append(&[level; 512]).unwrap();
    }
    rig.editor.update(rig.cx, |editor, cx| {
        let region = &mut editor.content.as_mut().unwrap().regions[0];
        region.peaks = Some(Arc::new(peaks));
        region.clip.gain_db = 6.0206;
        editor.wave_zoom = 4.;
        cx.notify();
    });
    rig.cx.run_until_parked();
    let (waves, ink) = rig.read(|e| (e.waves(), e.regions()[0].colors.wave));
    rig.cx.update(|window, _| {
        let quads = window.painted_quads();
        let of = |color| {
            let quads = quads.iter();
            let quads = quads.filter(move |q| q.background.as_solid() == Some(color));
            quads.map(|q| q.bounds.map(|v| px(v.0 / window.scale_factor())))
        };
        let marks = of(crate::widgets::theme::alarm());
        let marks = marks.filter(|b| b.bottom() == waves.bottom() && b.size.width > px(1.));
        assert_eq!(marks.count(), 2);
        // These peaks lie wholly beyond the edges, where a line remains of them.
        let lines: Vec<_> = of(ink).filter(|b| b.size.height < px(2.)).collect();
        assert!(lines.iter().any(|b| b.top() == waves.top()));
        assert!(lines.iter().any(|b| b.bottom() == waves.bottom()));
    });
}

impl Rig<'_> {
    /// As far zoomed out as possible, at `scale` device pixels for a point: 100 regions that are
    /// `length` long, and one begins `every` ticks after the other.
    fn zoom_out(&mut self, scale: f32, every: Ticks, length: Ticks) {
        let window = self.cx.window_handle();
        self.cx.simulate_window_scale_factor_change(window, scale);
        self.cx.run_until_parked();
        self.editor.update(self.cx, |editor, cx| {
            let content = editor.content.as_mut().unwrap();
            let mut region = content.regions[0].clone();
            region.clip.length = length;
            region.period = length;
            let regions = (0..100).map(|i| {
                region.clip.start = i * every;
                region.clip.repeats_until = region.clip.end();
                region.clone()
            });
            content.regions = regions.collect();
            let extent = editor.extent();
            editor.viewport.zoom_at(0., 1e-9, extent);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    /// The titles and the bodies of all regions, and nothing that is narrower than a pixel.
    fn titles_and_bodies(&mut self, scale: f32) -> [Vec<Rect>; 2] {
        let title = self.drawn(|e| crate::widgets::theme::under_text(e.regions()[0].colors.title));
        let body = self.drawn(|e| e.regions()[0].colors.body);
        [title, body].map(|mut drawn| {
            drawn.retain(|it| it.size.width >= px(0.99 / scale));
            drawn
        })
    }
}

#[gpui::test]
fn a_region_of_a_pixel_or_less_is_there_on_every_display(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.show(&[]);
    for scale in [1., 1.25, 1.5, 2.] {
        // A point is a bar. They begin everywhere between two pixels.
        for length in [BAR / 4, BAR * 13 / 10] {
            rig.zoom_out(scale, 337 * BAR / 100, length);
            let there = rig.titles_and_bodies(scale).map(|drawn| drawn.len());
            assert_eq!(there, [100, 100], "at {scale}, {length} long");
        }
    }
}

#[gpui::test]
fn many_short_regions_beside_each_other_leave_no_gap(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.show(&[]);
    for scale in [1., 1.25, 1.5, 2.] {
        let length = 3 * BAR / 10;
        rig.zoom_out(scale, length, length);
        for mut drawn in rig.titles_and_bodies(scale) {
            drawn.sort_by(|a, b| f32::from(a.left()).total_cmp(&b.left().into()));
            let ends = drawn.windows(2).map(|it| it[1].left() - it[0].right());
            assert!(ends.into_iter().all(|gap| gap < px(0.01)), "at {scale}");
            let all = drawn.last().unwrap().right() - drawn[0].left();
            assert!((all - px(30.)).abs() < px(1.), "at {scale}: {all}");
        }
    }
}

/// Regions can lie over each other. They come from the lowest to the highest.
#[gpui::test]
fn a_thin_region_over_a_long_one_is_there_on_every_display(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.show(&[]);
    let [below, above] = [1, 2].map(crate::widgets::theme::track);
    for scale in [1., 1.25, 1.5, 2.] {
        rig.zoom_out(scale, 10 * BAR, BAR * 2 / 5);
        rig.editor.update(rig.cx, |editor, cx| {
            let regions = &mut editor.content.as_mut().unwrap().regions;
            regions.truncate(20);
            let mut long = regions[0].clone();
            long.clip.length = 300 * BAR;
            long.period = long.clip.length;
            long.clip.repeats_until = long.clip.end();
            long.colors = below;
            for region in regions.iter_mut() {
                region.colors = above;
            }
            regions.insert(0, long);
            cx.notify();
        });
        rig.cx.run_until_parked();
        let mut there = rig.drawn(|_| above.body);
        there.retain(|it| it.size.width >= px(0.99 / scale));
        assert_eq!(there.len(), 20, "at {scale}");
    }
}

#[gpui::test]
fn silence_is_a_line_on_every_display_and_at_every_height(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.hear(&[(24_000..24_400, [0.8, 0.0])], false);
    for scale in [1., 1.1, 1.25, 1.5, 1.75, 2.] {
        let window = rig.cx.window_handle();
        rig.cx.simulate_window_scale_factor_change(window, scale);
        for height in 200..360 {
            rig.cx.simulate_resize(size(px(1040.0), px(height as f32)));
            rig.cx.run_until_parked();
            let middle = rig.read(|e| e.waves().center().y);
            let ink = rig.drawn(|e| e.regions()[0].colors.wave);
            let mut border = rig.drawn(|_| crate::widgets::theme::border());
            border.retain(|it| (it.top() - middle).abs() <= px(1.0));
            let pixel = px(0.99 / scale);
            let lines = [ink, border].map(|drawn| {
                let wide = drawn.iter().filter(|it| it.size.width > px(100.0));
                wide.filter(|it| it.size.height >= pixel).count()
            });
            // One for each channel, and one between them.
            assert_eq!(lines, [2, 1], "at {scale}, {height} high");
        }
    }
}

#[gpui::test]
fn a_piece_of_a_region_shows_only_what_is_in_it(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let held = |frame: i64| FlexPoint::new(frame, frame);
    let points: Vec<_> = rig.hits.iter().copied().map(held).collect();
    rig.project
        .flex(DRUMS, &points, "Add Flex Markers")
        .unwrap();
    // Between the hits, so that each piece has one of them.
    let cuts: Vec<_> = rig.hits.iter().map(|hit| hit - 6_000).collect();
    let pieces = rig.project.slice_clip(DRUMS, &cuts).unwrap();
    rig.show(&pieces);
    let hits = rig.hits.clone();
    rig.editor.read_with(rig.cx, |editor, _| {
        let shown = editor
            .regions()
            .iter()
            .filter(|r| pieces.contains(&r.clip.id));
        let mut seen = Vec::new();
        for region in shown {
            let map = editor.map(region);
            let markers = region.markers(&map, region.whole());
            let markers: Vec<_> = markers.iter().map(|point| point.frame).collect();
            let there: Vec<_> = region.hits(&map, region.whole()).collect();
            assert_eq!(markers, there);
            assert!(there.len() <= 1, "{there:?}");
            seen.extend(there);
        }
        assert_eq!(seen, hits);
    });
}

/// Up to 0.2.14, Moss has put it there.
#[gpui::test]
fn a_marker_on_the_loudest_moment_is_the_place_of_that_hit(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let old = FlexPoint::new(36_480, 36_480);
    rig.project.flex(DRUMS, &[old], "Add Flex Marker").unwrap();
    rig.show(&[DRUMS]);
    let hits = rig.read(|e| {
        let region = e.region(DRUMS).unwrap();
        region
            .hits(&region.flex, region.whole())
            .collect::<Vec<_>>()
    });
    assert_eq!(hits[1..4], [24_000, 36_480, 48_000]);
}

/// As for quantizing. Up to 0.2.14, Moss has sliced regions at the loudest moment.
#[gpui::test]
fn a_hit_is_shown_on_the_side_of_a_cut_where_it_is_loudest(cx: &mut TestAppContext) {
    for (cut, shown) in [(36_240, &[36_480, 48_000][..]), (36_480, &[48_000])] {
        let mut rig = Rig::new(cx);
        let pieces = rig.project.slice_clip(DRUMS, &[cut]).unwrap();
        rig.show(&pieces);
        let [left, right] = [pieces[0], pieces[1]].map(|piece| {
            rig.read(|e| {
                let region = e.region(piece).unwrap();
                let hits = region.hits(&region.flex, region.whole());
                hits.collect::<Vec<_>>()
            })
        });
        assert_eq!(left, [12_000, 24_000], "{cut}");
        assert_eq!(right[..shown.len()], *shown, "{cut}");
    }
}

#[gpui::test]
fn of_two_regions_the_one_that_is_heard_is_taken(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let copy = rig.copy();
    rig.show(&[DRUMS, copy]);
    rig.editor.update(rig.cx, |editor, _| editor.fit());
    rig.cx.run_until_parked();
    let before = rig.at(60_000, 0.5);
    let shared = rig.at(84_000, 0.5);
    let chosen = |editor: &AudioEditor, p| editor.region_at(p).map(|r| r.clip.id);
    assert_eq!(rig.read(|e| chosen(e, before)), Some(DRUMS));
    assert_eq!(rig.read(|e| chosen(e, shared)), Some(copy));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_in_the_audio_editor_asks_to_toggle_the_region(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let pieces = rig.project.slice_clip(DRUMS, &[42_000]).unwrap();
    let [a, b] = pieces[..] else {
        panic!("{pieces:?}");
    };
    rig.show(&[a, b]);
    let at = rig.at(12_000, 0.75);
    rig.cx.simulate_click(at, Modifiers::control());
    let toggle = AudioEvent::Select {
        clip: a,
        extend: true,
    };
    assert_eq!(rig.take(), std::slice::from_ref(&toggle));
    rig.show(&[b]);
    rig.cx.simulate_click(at, Modifiers::control());
    assert_eq!(rig.take(), [toggle]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_wheel_zooms_the_audio_editor(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let position = rig.read(|e| e.areas.lane.center());
    let before = rig.read(|e| e.viewport.ticks_per_px());
    rig.cx.simulate_event(ScrollEvent {
        position,
        modifiers: Modifiers::control(),
        delta: gpui::ScrollDelta::Lines(point(0., 3.)),
        touch_phase: TouchPhase::Started,
        ..Default::default()
    });
    assert!(rig.read(|e| e.viewport.ticks_per_px()) < before);
}

#[gpui::test]
fn a_click_on_one_of_several_regions_chooses_it(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let marker = rig.at(24_000, 0.25);
    rig.click(marker, 1);
    rig.apply();
    let pieces = rig.project.slice_clip(DRUMS, &[42_000]).unwrap();
    rig.show(&pieces);
    let select = AudioEvent::Select {
        clip: DRUMS,
        extend: false,
    };
    let at = rig.at(12_000, 0.75);
    rig.click(at, 1);
    assert_eq!(rig.take(), [select]);
    // A marker that is there can be taken at once.
    rig.drag(marker, marker + point(px(20.0), px(0.0)), FINE);
    let events = rig.take();
    assert!(
        matches!(events[..], [AudioEvent::Flex { .. }]),
        "{events:?}"
    );
}

#[gpui::test]
fn a_double_click_next_to_a_marker_makes_no_more_than_a_click(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let low = rig.at(48_000, 0.75);
    rig.click(low, 1);
    let three = [(36_000, 36_000), (48_000, 48_000), (60_000, 60_000)];
    assert_eq!(rig.apply(), three);
    rig.click(low, 2);
    assert_eq!(rig.take(), []);
    // The first click chooses the region, and the second one adds nothing.
    rig.show(&[]);
    let at = rig.at(84_000, 0.75);
    rig.click(at, 1);
    assert_eq!(rig.take().len(), 1);
    rig.show(&[DRUMS]);
    rig.click(at, 2);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn the_delete_key_is_only_about_a_marker_that_can_be_seen(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    let copy = rig.copy();
    let at = rig.at(24_000, 0.25);
    // Something else changes before the button is released.
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.show(&[DRUMS]);
    rig.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    rig.apply();
    assert_eq!(rig.read(|e| e.marker), Some((DRUMS, 24_000)));
    rig.show(&[copy]);
    assert_eq!(rig.read(|e| e.marker), None);

    rig.show(&[DRUMS]);
    rig.click(at, 1);
    assert_eq!(rig.read(|e| e.marker), Some((DRUMS, 24_000)));
    rig.project.set_track_flex(track, None).unwrap();
    rig.show(&[DRUMS]);
    rig.cx.simulate_keystrokes("backspace");
    assert_eq!(rig.take(), []);
    assert_eq!(*rig.passed_on.borrow(), ["delete"]);
}

#[gpui::test]
fn a_drag_goes_along_when_somebody_else_moves_the_region(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (from, to) = (rig.at(48_000, 0.25), rig.at(51_000, 0.25));
    let button = MouseButton::Left;
    rig.cx.simulate_mouse_down(from, button, NONE);
    rig.cx.simulate_mouse_move(to, button, FINE);
    let clip = rig.project.project().clip(DRUMS).unwrap().clone();
    let target = ClipTarget {
        clip: DRUMS,
        track: clip.track,
        start: clip.start + TICKS_PER_QUARTER,
    };
    rig.project.move_clips(&[target]).unwrap();
    rig.show(&[DRUMS]);
    rig.cx
        .simulate_mouse_move(to + point(px(1.0), px(0.0)), button, FINE);
    rig.cx.simulate_mouse_up(to, button, FINE);
    let points = rig.apply();
    let heard = points.iter().find(|(frame, _)| *frame == 48_000).unwrap().1;
    assert!((50_500..51_700).contains(&heard), "{points:?}");

    // Without Flex, there is nothing left to drag.
    let at = rig.at(48_000, 0.25);
    rig.cx.simulate_mouse_down(at, button, NONE);
    rig.cx.simulate_mouse_move(to, button, FINE);
    rig.project.set_track_flex(clip.track, None).unwrap();
    rig.show(&[DRUMS]);
    rig.cx.simulate_mouse_up(to, button, FINE);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn q_takes_the_grid_that_was_chosen(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.editor.update(rig.cx, |editor, cx| {
        editor.set_division(12, cx);
    });
    let at = rig.at(48_000, 0.25);
    rig.click(at, 1);
    rig.apply();
    rig.cx.dispatch_action(crate::commands::Quantize);
    let division = moss_project_model::TICKS_PER_WHOLE / 12;
    assert_eq!(rig.take(), [AudioEvent::Quantize(division)]);
    rig.editor
        .update(rig.cx, |editor, _| editor.grid.snap = Snap::Beat);
    rig.cx.dispatch_action(crate::commands::Quantize);
    assert_eq!(rig.take(), [AudioEvent::Quantize(TICKS_PER_QUARTER)]);

    // Eighth triplets have no lines in 6/8, but Q still means them.
    let signature = moss_project_model::TimeSignature::new(6, 8);
    rig.project.set_signature(0, signature).unwrap();
    rig.show(&[DRUMS]);
    rig.editor
        .update(rig.cx, |editor, _| editor.grid.snap = Snap::Division);
    rig.cx.dispatch_action(crate::commands::Quantize);
    assert_eq!(rig.take(), [AudioEvent::Quantize(division)]);
}

#[gpui::test]
fn pitch_drags_send_one_operation_on_release(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    rig.project
        .set_track_flex(track, Some(FlexMode::Pitch))
        .unwrap();
    rig.show(&[DRUMS]);
    let (at, height) = rig.read(|e| {
        let r = e.region(DRUMS).unwrap();
        let note = r.notes().next().unwrap();
        (e.bar(r, note, 0).center(), e.pitch_height())
    });
    rig.take();
    // ⌃⌥ during a drag is not the Zoom tool, so its pointer must not show.
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    let keys = Modifiers {
        control: true,
        ..ALT
    };
    for to in [at - point(px(0.), px(height)), at] {
        rig.cx.simulate_mouse_move(to, MouseButton::Left, keys);
        assert_ne!(cursor_style(rig.cx), "Crosshair");
    }
    rig.cx.simulate_keystrokes("escape");
    rig.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    assert_eq!(rig.take(), []);
    rig.drag(at, at - point(px(0.), px(height)), NONE);
    assert!(matches!(
        &rig.take()[..],
        [AudioEvent::Pitch {
            clip: DRUMS,
            action: PitchAction::Shift(100),
            ..
        }]
    ));
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    rig.drag(
        at,
        at - point(px(0.), px(13.)),
        Modifiers { shift: true, ..ALT },
    );
    assert!(matches!(&rig.take()[..], [AudioEvent::Pitch {
            clip: DRUMS,
            action: PitchAction::Shift(13),
            notes
        }] if notes.len() == 2 && notes[1].shift == -45));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_toggles_a_flex_pitch_note_without_changing_other_notes(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let [(a, first), (b, second)] = rig.notes(DRUMS)[..] else {
        panic!("the drums have two notes here");
    };
    rig.click(first, 1);
    rig.cx.simulate_click(second, Modifiers::control());
    assert_eq!(rig.chosen(), [a, b]);
    rig.cx.simulate_click(second, Modifiers::control());
    assert_eq!(rig.chosen(), [a]);
    assert!(rig.take().is_empty());
}

#[gpui::test]
fn pitch_note_bodies_and_edges_follow_a_still_pointer_when_the_view_scrolls(
    cx: &mut TestAppContext,
) {
    use super::pitch::Handle;

    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    for (handle, reversed, moves_start, moves_end) in [
        (Handle::Body, false, true, true),
        (Handle::Left, false, true, false),
        (Handle::Right, false, false, true),
        (Handle::Right, true, true, false),
    ] {
        rig.project.set_region_reverse(&[DRUMS], reversed).unwrap();
        rig.show(&[DRUMS]);
        rig.editor.update(rig.cx, |e, cx| {
            e.fit();
            cx.notify();
        });
        rig.cx.run_until_parked();
        let (note, from, pressed) = rig.read(|e| {
            let r = e.region(DRUMS).unwrap();
            let note = r.notes().next().unwrap();
            let bar = e.bar(r, note, 0);
            let x = match handle {
                Handle::Left => bar.left() + px(1.),
                Handle::Right => bar.right() - px(1.),
                _ => bar.center().x,
            };
            (note, point(x, bar.center().y), e.tick(x))
        });
        let to = from + point(px(10.), px(0.));
        rig.cx.simulate_mouse_down(from, MouseButton::Left, NONE);
        rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE_TIME);

        let under = rig.read(|e| e.tick(to.x));
        rig.scroll_sideways(to, -18.);
        let preview = rig.read(|e| {
            let pointer_tick = e.tick(to.x);
            assert!(pointer_tick > under);
            let r = e.region(DRUMS).unwrap();
            let frame = if moves_start { note.from } else { note.to };
            let original = r.tick_of(&r.flex, frame as i64);
            let bars = &e.content.as_ref().unwrap().bars;
            let wanted = e.grid.snap(
                original + (pointer_tick - pressed),
                bars,
                e.viewport.ticks_per_px(),
                FINE_TIME,
            );
            let delta = (r.heard_at(wanted as f64) - r.heard_at(original)).round() as i64;
            let a = if moves_start { delta } else { 0 };
            let b = if moves_end { delta } else { 0 };
            let action = PitchAction::Move(a, b, r.notes().collect());
            let shown = &e.pitch.drag.as_ref().unwrap().action;
            assert_eq!(
                shown.as_ref(),
                Some(&action),
                "{handle:?}, reversed {reversed}"
            );
            action
        });
        assert_eq!(rig.take(), []);
        rig.cx.simulate_mouse_up(to, MouseButton::Left, FINE_TIME);
        assert_eq!(
            rig.take(),
            [AudioEvent::Pitch {
                clip: DRUMS,
                notes: vec![note],
                action: preview,
            }]
        );
    }
}

#[gpui::test]
fn a_small_sideways_slip_does_not_move_a_pitch_note_when_the_view_scrolls(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let (_, at) = rig.notes(DRUMS)[0];
    let to = at + point(px(3.), px(0.));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE_TIME);
    let under = rig.read(|e| e.tick(to.x));
    rig.scroll_sideways(to, -18.);
    assert!(rig.read(|e| e.tick(to.x)) > under);
    assert!(rig.read(|e| e.pitch.drag.as_ref().unwrap().action.is_none()));
    let to = to + point(px(0.5), px(0.));
    rig.cx.simulate_mouse_move(to, MouseButton::Left, FINE_TIME);
    rig.cx.simulate_mouse_up(to, MouseButton::Left, FINE_TIME);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn scrolling_sideways_preserves_the_pitch_preview(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let (_, at) = rig.notes(DRUMS)[0];
    let height = rig.read(|e| e.pitch_height());
    let way = 0.52 * height;
    let up = at - point(px(0.), px(way));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.cx.simulate_mouse_move(up, MouseButton::Left, NONE);
    rig.cx.dispatch_action(ZoomVerticalIn);
    rig.cx.run_until_parked();
    assert!(rig.read(|e| e.pitch_height()) > 2. * way);
    let under = rig.read(|e| e.tick(up.x));
    rig.scroll_sideways(up, -2. * height);
    assert!(rig.read(|e| e.tick(up.x)) > under);
    rig.cx.simulate_mouse_up(up, MouseButton::Left, NONE);
    assert!(matches!(
        &rig.take()[..],
        [AudioEvent::Pitch {
            clip: DRUMS,
            action: PitchAction::Shift(100),
            ..
        }]
    ));
}

/// Of the regions that are selected, one is worked on, whichever comes first.
#[gpui::test]
fn flex_pitch_stays_with_the_region_of_the_chosen_note(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let drums = rig.project.project().clip(DRUMS).unwrap().clone();
    let target = ClipTarget {
        clip: DRUMS,
        track: drums.track,
        start: drums.end(),
    };
    let copy = rig.project.copy_clips(&[target], false).unwrap()[0];
    let both = [DRUMS, copy];
    rig.show(&both);
    rig.editor.update(rig.cx, |e, _| e.fit());
    rig.cx.run_until_parked();
    let (note, at) = rig.notes(copy)[0];
    rig.click(at, 1);
    rig.take();
    // As after each edit, also one of somebody else.
    for _ in 0..3 {
        let view = rig.read(|e| (e.pitch.centre, e.pitch.span));
        rig.cx.simulate_keystrokes("alt-up");
        let events = rig.take();
        let [AudioEvent::Pitch { clip, notes, .. }] = &events[..] else {
            panic!("{events:?}");
        };
        assert_eq!((*clip, notes.len(), notes[0].from), (copy, 1, note));
        rig.show(&both);
        assert_eq!(rig.read(|e| e.pitch.clip), Some(copy));
        assert_eq!(rig.chosen(), [note]);
        assert_eq!(rig.read(|e| (e.pitch.centre, e.pitch.span)), view);
    }
    let perfect = PitchAction::Perfect;
    rig.editor
        .update(rig.cx, |e, cx| e.pitch_command(perfect, cx));
    let events = rig.take();
    assert!(
        matches!(&events[..], [AudioEvent::Pitch { clip, notes, .. }]
            if *clip == copy && notes.len() == 1),
        "{events:?}"
    );
    // Whoever selects another region goes on with that one.
    rig.show(&[DRUMS]);
    assert_eq!(rig.read(|e| e.pitch.clip), Some(DRUMS));
    assert!(rig.chosen().is_empty());
}

#[gpui::test]
fn octave_commands_move_flex_pitch_notes_by_twelve_hundred_cents(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    rig.project
        .set_track_flex(track, Some(FlexMode::Pitch))
        .unwrap();
    rig.show(&[DRUMS]);
    let at = rig.read(|e| {
        let r = e.region(DRUMS).unwrap();
        e.bar(r, r.notes().next().unwrap(), 0).center()
    });
    rig.click(at, 1);
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    rig.take();
    // As from the menus, and by key.
    rig.cx.dispatch_action(crate::commands::TransposeOctaveUp);
    rig.cx.dispatch_action(crate::commands::TransposeOctaveDown);
    rig.cx.simulate_keystrokes("alt-shift-up alt-up");
    let shifts: Vec<_> = (rig.take().into_iter())
        .map(|event| match event {
            AudioEvent::Pitch {
                clip: DRUMS,
                action: PitchAction::Shift(cents),
                notes,
            } => (cents, notes.len()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(shifts, [(1200, 2), (-1200, 2), (1200, 2), (100, 2)]);

    #[cfg(not(target_os = "macos"))]
    {
        // AltGr and Super do not edit notes.
        let others = "ctrl-alt-up ctrl-alt-shift-down ctrl-alt-left super-alt-up super-j";
        rig.cx.simulate_keystrokes(others);
        assert_eq!(rig.take(), []);
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn shift_i_leaves_the_pitch_scissors_alone(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    rig.show(&[DRUMS]);
    let [(_, at), _] = rig.notes(DRUMS)[..] else {
        panic!("the drums have two notes here");
    };
    rig.click(at, 1);
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("ctrl-i"));
    assert!(!rig.read(|e| e.pitch.scissors));
    rig.cx.simulate_keystrokes("i");
    assert!(rig.read(|e| e.pitch.scissors));
}

#[gpui::test]
fn the_arrows_go_from_note_to_note(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    for reversed in [false, true] {
        rig.project.set_region_reverse(&[DRUMS], reversed).unwrap();
        rig.show(&[DRUMS]);
        rig.editor.update(rig.cx, |e, _| {
            e.fit();
            e.pitch.selected.clear();
        });
        rig.cx.run_until_parked();
        let [(left, at), (right, _)] = rig.notes(DRUMS)[..] else {
            panic!("the drums have two notes here");
        };
        rig.click(at, 1);
        assert_eq!(rig.chosen(), [left]);
        // The last one stays, and the key does not go on to the next region.
        for (key, note) in [
            ("right", right),
            ("right", right),
            ("left", left),
            ("left", left),
        ] {
            rig.cx.simulate_keystrokes(key);
            assert_eq!(rig.chosen(), [note], "{key}, reversed {reversed}");
        }
        // From the last of several, and there is none after it.
        let all = &crate::commands::pressed("cmd-a");
        rig.cx.simulate_keystrokes(all);
        for key in ["right", "left"] {
            rig.cx.simulate_keystrokes(key);
            assert_eq!(rig.chosen().len(), 2, "{key}, reversed {reversed}");
        }
        assert!(rig.passed_on.borrow().is_empty());
        assert_eq!(rig.take(), []);
    }
}

#[gpui::test]
fn the_arrows_wait_while_a_note_is_dragged(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let (note, at) = rig.notes(DRUMS)[0];
    let up = at - point(px(0.), px(rig.read(|e| e.pitch_height())));
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    rig.cx.simulate_mouse_move(up, MouseButton::Left, NONE);
    rig.cx.simulate_keystrokes("right");
    assert_eq!(rig.chosen(), [note]);
    rig.cx.simulate_mouse_up(up, MouseButton::Left, NONE);
    assert!(rig.passed_on.borrow().is_empty());
    assert_eq!(rig.take().len(), 1);
}

#[gpui::test]
fn without_a_chosen_note_the_arrows_are_about_the_regions(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.turn_on_flex_pitch();
    let editor = rig.editor.clone();
    rig.cx
        .update(|window, cx| editor.focus_handle(cx).focus(window, cx));
    rig.cx.simulate_keystrokes("right left");
    assert!(rig.chosen().is_empty());
    // A click beside the notes.
    let (_, at) = rig.notes(DRUMS)[0];
    rig.click(at, 1);
    let beside = rig.read(|e| e.waves().origin) + point(px(3.), px(3.));
    rig.click(beside, 1);
    assert!(rig.chosen().is_empty());
    rig.cx.simulate_keystrokes("right left");
    let passed_on = ["next", "previous", "next", "previous"];
    assert_eq!(*rig.passed_on.borrow(), passed_on);
}

#[gpui::test]
fn the_zoom_tool_zooms_sideways_and_changes_nothing_in_the_project(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let editor = rig.editor.clone();
    rig.cx.update(|_, cx| {
        cx.subscribe(&editor, |_, _: &OpenMenu, _| panic!("opened a menu"))
            .detach();
    });
    rig.double_click(rig.at(24_000, 0.25));
    rig.apply();
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    for mode in [FlexMode::Slicing, FlexMode::Pitch] {
        rig.project.set_track_flex(track, Some(mode)).unwrap();
        rig.show(&[DRUMS]);
        rig.take();
        let all = rig.read(|e| e.viewport);
        for hand in 0..HANDS.len() {
            // Both begin on something that one can drag: a marker, or else a note.
            let on_note = |e: &AudioEditor| {
                let region = e.region(DRUMS).unwrap();
                e.bar(region, region.notes().next().unwrap(), 0).center()
            };
            let from = match mode {
                FlexMode::Pitch => rig.read(on_note),
                _ => rig.at(24_000, 0.25),
            };
            let to = point(rig.at(72_000, 0.0).x, from.y + px(40.));
            let [start, end] = [from.x, to.x].map(|x| rig.read(|e| e.tick(x)));
            zoom_tool(rig.cx, from, to, hand);
            let [left, right] = [start, end].map(|tick| rig.read(|e| e.x(tick)));
            let lane = rig.read(|e| e.areas.lane);
            let margin = lane.size.width * 0.03;
            assert!(
                (lane.left()..lane.left() + margin).contains(&left),
                "{hand}"
            );
            assert!(
                (lane.right() - margin..lane.right()).contains(&right),
                "{hand}"
            );
            let phrase = rig.read(|e| e.viewport);
            // One cannot zoom upright here, and that is no click either.
            zoom_tool(rig.cx, from, from + point(px(3.), px(30.)), hand);
            assert_eq!(rig.read(|e| e.viewport), phrase);
            for _ in 0..2 {
                zoom_tool(rig.cx, from, from, hand);
                assert_eq!(rig.read(|e| e.viewport), all, "{hand}");
            }
        }
        assert_eq!(rig.take(), []);
    }

    let from = rig.at(12_000, 0.5);
    let to = rig.at(48_000, 0.5);
    draw_around(rig.cx, from, to, 1);
    assert_eq!(cursor_style(rig.cx), "Crosshair");
    let before = rig.read(|e| e.viewport);
    rig.cx.simulate_keystrokes("escape");
    let_go(rig.cx, to, 1);
    assert_eq!(rig.read(|e| e.viewport), before);

    // Another track. Two zooms, because the view before the first one is what it shows.
    zoom_tool(rig.cx, from, to, 1);
    zoom_tool(rig.cx, from, to, 1);
    let mut other = rig.read(|e| e.content.clone().unwrap());
    other.track = TrackId::from_raw(99);
    editor.update(rig.cx, |e, cx| {
        e.set_content(Some(other), vec![DRUMS], cx);
    });
    rig.cx.run_until_parked();
    let fitted = rig.read(|e| e.viewport);
    zoom_tool(rig.cx, from, from, 1);
    assert_eq!(rig.read(|e| e.viewport), fitted);
}

#[gpui::test]
fn option_drag_in_the_ruler_zooms_around_the_pressed_time_and_goes_there_once(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::new(cx);
    let view = |rig: &Rig| rig.read(|e| e.viewport);
    let lane = rig.read(|e| e.areas.lane);
    // Closer, so that nothing holds the view at the start of the song.
    zoom_tool(rig.cx, rig.at(16_000, 0.5), rig.at(88_000, 0.5), 0);
    let before = view(&rig);
    let ruler = rig.read(|e| e.areas.ruler);
    let at = point(rig.at(25_000, 0.5).x, ruler.center().y);
    let time = rig.read(|e| e.tick(at.x));
    let beat = rig.read(|e| e.seek(at, NONE)).unwrap();
    let hold = |rig: &mut Rig, right: f32, down: f32| {
        let to = at + point(px(right), px(down));
        // ⌥ may be let go.
        rig.cx.simulate_mouse_move(to, MouseButton::Left, NONE);
    };
    rig.cx.simulate_mouse_down(at, MouseButton::Left, ALT);
    for down in [70., -70.] {
        hold(&mut rig, 100., down);
        let factor = before.ticks_per_px() / view(&rig).ticks_per_px();
        assert!((factor.ln() - f64::from(down) * 0.01).abs() < 1e-3);
        assert!((rig.read(|e| e.x(time)) - at.x).abs() < px(0.01));
        assert_eq!(cursor_style(rig.cx), "ResizeUpDown");
        hold(&mut rig, 100., 2.);
        assert_eq!(view(&rig), before);
    }
    hold(&mut rig, 100., 70.);
    let zoomed = view(&rig);
    assert_eq!(rig.take(), []);
    rig.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    assert_eq!(rig.take(), [AudioEvent::GoTo(beat)]);
    assert_eq!(view(&rig), zoomed);

    rig.cx.simulate_mouse_down(at, MouseButton::Left, ALT);
    hold(&mut rig, 0., 50.);
    assert_ne!(view(&rig), zoomed);
    rig.cx.simulate_keystrokes("escape");
    hold(&mut rig, 0., 90.);
    rig.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
    assert_eq!(view(&rig), zoomed);
    assert_eq!(rig.take(), []);

    // Without ⌥ at the press, the playhead goes along.
    rig.cx.simulate_mouse_down(at, MouseButton::Left, NONE);
    let to = point(lane.left(), at.y + px(50.));
    rig.cx.simulate_mouse_move(to, MouseButton::Left, ALT);
    rig.cx.simulate_mouse_up(to, MouseButton::Left, ALT);
    assert_eq!(view(&rig), zoomed);
    assert!(matches!(rig.take()[..], [AudioEvent::GoTo(tick)] if tick < beat));
}

#[gpui::test]
fn what_is_shown_anew_ends_a_zoom_and_has_no_former_views(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let (from, to) = (rig.at(16_000, 0.5), rig.at(88_000, 0.5));
    let ruler = point(from.x, rig.read(|e| e.areas.ruler.center().y));
    let show = |rig: &mut Rig, track: u128| {
        let mut other = rig.read(|e| e.content.clone().unwrap());
        other.track = TrackId::from_raw(track);
        let editor = rig.editor.clone();
        editor.update(rig.cx, |e, cx| e.set_content(Some(other), vec![DRUMS], cx));
        rig.cx.run_until_parked();
        rig.read(|e| e.viewport)
    };
    zoom_tool(rig.cx, from, to, 0);
    rig.cx.simulate_mouse_down(ruler, MouseButton::Left, ALT);
    let fitted = show(&mut rig, 98);
    let down = ruler + point(px(0.), px(1.));
    rig.cx.simulate_mouse_move(down, MouseButton::Left, ALT);
    assert_eq!(rig.read(|e| e.viewport), fitted);
    rig.cx.simulate_mouse_up(down, MouseButton::Left, ALT);

    draw_around(rig.cx, from, to, 0);
    show(&mut rig, 99);
    let_go(rig.cx, to, 0);
    assert_eq!(rig.read(|e| e.viewport), fitted);

    // Another region of the same track, out of sight.
    let far = rig.copy();
    rig.show(&[DRUMS]);
    zoom_tool(rig.cx, from, from + point(px(40.), px(0.)), 0);
    rig.show(&[far]);
    let fitted = rig.read(|e| e.viewport);
    zoom_tool(rig.cx, from, from, 0);
    assert_eq!(rig.read(|e| e.viewport), fitted);
}

#[gpui::test]
fn a_click_of_the_zoom_tool_goes_back_from_zoom_to_fit(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let (from, to) = (rig.at(16_000, 0.5), rig.at(88_000, 0.5));
    let all = rig.read(|e| e.viewport);
    zoom_tool(rig.cx, from, to, 0);
    let phrase = rig.read(|e| e.viewport);
    zoom_tool(rig.cx, from, to, 0);
    let closer = rig.read(|e| e.viewport);
    rig.cx.dispatch_action(ZoomToFit);
    assert_eq!(rig.read(|e| e.viewport), all);
    for wanted in [closer, phrase, all] {
        zoom_tool(rig.cx, from, from, 0);
        assert_eq!(rig.read(|e| e.viewport), wanted);
    }
}

#[gpui::test]
fn another_height_of_the_editor_is_no_zoom(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let (from, to) = (rig.at(16_000, 0.5), rig.at(88_000, 0.5));
    let left = |rig: &Rig| rig.read(|e| (e.viewport.tick_at(0.), e.viewport.ticks_per_px()));
    zoom_tool(rig.cx, from, to, 0);
    let phrase = left(&rig);
    rig.cx.dispatch_action(ZoomToFit);
    rig.cx.simulate_resize(size(px(1040.), px(400.)));
    rig.cx.dispatch_action(ZoomToFit);
    zoom_tool(rig.cx, from, from, 0);
    assert_eq!(left(&rig), phrase);
}

#[gpui::test]
fn the_pointer_shows_the_zoom_over_the_ruler(cx: &mut TestAppContext) {
    let rig = Rig::new(cx);
    let (ruler, lane) = rig.read(|e| (e.areas.ruler, e.areas.lane));
    for (y, zooms) in [
        (ruler.top() - px(10.), false),
        (ruler.center().y, true),
        (lane.center().y, false),
    ] {
        let at = point(lane.center().x, y);
        rig.cx.simulate_mouse_move(at, None, ALT);
        assert_eq!(cursor_style(rig.cx) == "ResizeUpDown", zooms, "{y}");
    }
}

/// So a press next to an open menu, which asks for the next one, does no harm.
#[gpui::test]
fn the_zoom_tool_asks_for_no_menu_and_resets_no_handle(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let track = rig.project.project().clip(DRUMS).unwrap().track;
    (rig.project.set_track_flex(track, Some(FlexMode::Pitch))).unwrap();
    rig.show(&[DRUMS]);
    let position = rig.read(|e| {
        let region = e.region(DRUMS).unwrap();
        let note = region.notes().next().unwrap();
        super::pitch::handles(e.bar(region, note, 0))[1].1
    });
    let editor = rig.editor.clone();
    let press = MouseDownEvent {
        position,
        button: MouseButton::Right,
        modifiers: ALT,
        ..Default::default()
    };
    let is_done = rig
        .cx
        .update(|window, cx| editor.update(cx, |e, cx| e.press_for_menu(&press, window, cx)));
    assert!(!is_done);
    assert_eq!(rig.take(), []);
}

#[gpui::test]
fn command_plus_zooms_in_here_and_not_in_the_tracks(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    rig.click(rig.at(24_000, 0.25), 1);
    let before = rig.read(|e| e.viewport.ticks_per_px());
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-="));
    assert!(rig.read(|e| e.viewport.ticks_per_px()) < before);
    rig.cx
        .simulate_keystrokes(&crate::commands::pressed("cmd--"));
    assert!((rig.read(|e| e.viewport.ticks_per_px()) - before).abs() < 0.001);
    assert!(rig.passed_on.borrow().is_empty());
}

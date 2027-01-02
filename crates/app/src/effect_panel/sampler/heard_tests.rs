//! What one sees of the notes that sound, and what stands in the place of a file.

use super::example::{self, one_break};
use super::heard::{Plays, notes};
use super::tests::{SIZES, Stand, let_go, numbers, paint, place, played, pull};
use super::wave::WIDE;
use super::wave_tests::{made, part};
use super::*;
use crate::effect_panel::SamplePreview;
use crate::effect_panel::tests::{center, click};
use family::homes;
use family::live::News;
use gpui::{InputEvent, Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::{FileHash, SlotId, Zone};
use moss_project_session::sampler::{Swing, View};
use moss_project_session::wave_synth::{Passing, Stage};
use moss_project_session::{FileState, SAMPLE_RATE as FRAMES};
use std::rc::Rc;

/// The pictures of the wave in turn.
const SLICES: usize = 2;
const LINES: usize = 4;

pub(super) fn hear(stand: &Stand, view: View, cx: &mut VisualTestContext) {
    let heard = stand.read(cx, |panel, cx| panel.parameters.read(cx).values().clone());
    let news = News {
        ask: &Plays(view),
        ..News::quiet(&heard)
    };
    (stand.panels).update(cx, |panels, cx| panels.hear(7, &news, cx));
    cx.run_until_parked();
    // Only what has asked for it is drawn.
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

/// All that the pictures depend on.
fn of(stand: &Stand, picture: usize, cx: &VisualTestContext) -> Vec<f64> {
    stand.read(cx, |panel, cx| {
        let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
        let own = shown.own::<live::Sounding>();
        let mut pictures = family::live::Alive::pictures(own, &shown, LARGE);
        pictures.swap_remove(picture).of
    })
}

#[gpui::test]
fn another_song_has_no_notes_of_the_one_before(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    let heard = |cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            shown.own::<live::Sounding>().heard.0
        })
    };
    hear(&stand, notes(&[(2, 50_400, 0.7)]), cx);
    assert_eq!(heard(cx).count, 1);
    (stand.panels).update(cx, |panels, cx| panels.song_changed(cx));
    assert_eq!(heard(cx), View::SILENT);
}

#[gpui::test]
fn a_note_moves_its_line_and_then_rests(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    let count = |stand: &Stand, cx: &VisualTestContext| made(stand, LINES, cx);
    let before = count(&stand, cx);
    hear(&stand, View::SILENT, cx);
    assert_eq!(count(&stand, cx), before);
    // The open sample is the second one, and a note of another one has no line here.
    hear(&stand, notes(&[(2, 50_400, 0.7), (1, 9_000, 1.)]), cx);
    let lines = of(&stand, LINES, cx);
    let x = f64::from(part(&stand, cx).along(50_400.));
    assert_eq!(lines[..2], [x, f64::from(0.7_f32)]);
    assert!((x - f64::from(WIDE) / 4.).abs() < 1., "{x}");
    assert_eq!(lines.len(), 3, "one line and the height: {lines:?}");
    assert_eq!(count(&stand, cx), before + 1);
    hear(&stand, notes(&[(2, 52_000, 0.6)]), cx);
    assert!(of(&stand, LINES, cx)[0] > x);
    assert_eq!(count(&stand, cx), before + 2);
    // When it has died away the line goes, and then nothing is made or drawn.
    hear(&stand, View::SILENT, cx);
    assert_eq!(of(&stand, LINES, cx).len(), 1);
    let rests = count(&stand, cx);
    assert_eq!(rests, before + 3);
    let drawn = Rc::new(std::cell::Cell::new(0));
    let (keep, live) = (
        drawn.clone(),
        stand.read(cx, |panel, _| panel.family.as_ref().unwrap().1.clone()),
    );
    cx.update(|_, cx| {
        cx.observe(&live, move |_, _| keep.update(|n| n + 1))
            .detach()
    });
    for _ in 0..10 {
        let mut silent = View::SILENT;
        // They go on without a note.
        silent.lfos = [0.3, -0.2].map(|level| Swing {
            level,
            ..Swing::SILENT
        });
        hear(&stand, silent, cx);
    }
    assert_eq!((count(&stand, cx), drawn.get()), (rests, 0));
}

#[gpui::test]
fn the_envelopes_move_a_dot_on_their_tiles(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.set(cx, &[(FILTER, 0.), (CUTOFF, 800.), (ENV_DEPTH, 24.)]);
    let times = |stand: &Stand, cx: &VisualTestContext| {
        [0, 1, 2, 3].map(|tile| made(stand, family::live::OF_TILES + tile, cx))
    };
    let before = times(&stand, cx);
    let mut view = notes(&[(2, 50_400, 0.7)]);
    view.envelopes[1] = Passing {
        stage: Stage::Decay,
        way: 0.4,
        level: 0.5,
    };
    hear(&stand, view, cx);
    let wanted = [before[0] + 1, before[1] + 1, before[2], before[3]];
    assert_eq!(times(&stand, cx), wanted);
    // It is on the line where the sound is as loud as the line says.
    let values = numbers(&[(AMP_ENV[0], 200.), (AMP_ENV[2], 40.)]);
    let amp = tiles::Amp::of(&values, true, (506., 68.), true);
    let line = amp.line();
    let passing = Passing {
        stage: Stage::Attack,
        way: 0.5,
        level: 0.5,
    };
    let (x, y) = amp.passing(&passing).unwrap();
    let (from, to) = (line[0], line[1]);
    let on_line = from.1 + (to.1 - from.1) * (x - from.0) / (to.0 - from.0);
    assert!((y - on_line).abs() < 0.01, "{y} and {on_line}");
}

#[gpui::test]
fn the_slice_that_sounds_is_bright(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::slices);
    stand.show(cx, example::open(2));
    let silent = of(&stand, SLICES, cx);
    let frames = [3, 9].map(|n| stand.data.zones[n].zone);
    let sounds = notes(&[(4, frames[0].start as u32 + 900, 0.8)]);
    hear(&stand, sounds, cx);
    let bright = of(&stand, SLICES, cx);
    let view = part(&stand, cx);
    let ends = [frames[0].start, frames[0].end].map(|frame| f64::from(view.along(frame as f64)));
    assert_eq!(bright[silent.len()..], ends);
    // While the line goes on, the surface stays.
    let times = made(&stand, SLICES, cx);
    hear(
        &stand,
        notes(&[(4, frames[0].start as u32 + 2_000, 0.7)]),
        cx,
    );
    assert_eq!(made(&stand, SLICES, cx), times);
    let both = [
        (10, frames[1].start as u32, 0.8),
        (4, frames[0].start as u32 + 4_000, 0.5),
    ];
    hear(&stand, notes(&both), cx);
    assert_eq!(of(&stand, SLICES, cx).len(), silent.len() + 4);
}

/// The file says at each place where it is, so one hears which part plays.
#[gpui::test]
fn a_reversed_sample_runs_from_the_right(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    for (reverse, offset) in [(false, 0.), (false, 25.), (true, 0.), (true, 25.)] {
        stand.change(cx, |data| {
            let zone = &mut data.zones[1].zone;
            (zone.reverse, zone.sustain, zone.crossfade) = (reverse, None, 0);
            (zone.start, zone.end) = (20_000, 180_000);
        });
        stand.set(cx, &[(START_OFFSET, offset)]);
        let zone = Zone {
            file: FileHash([9; 32]),
            ..stand.data.zones[1].zone
        };
        let frames = stand.data.zones[1].frames() as usize;
        let file = (0..frames).flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2]);
        let knobs = numbers(&[
            (START_OFFSET, offset),
            (FILTER, FILTER_OFF),
            (VELOCITY, 0.),
            (AMP_ENV[0], 0.),
            (AMP_ENV[2], 100.),
        ]);
        let sound = played(zone, file.collect(), &knobs);
        let loud = {
            // How loud the Sampler plays a file that is the same everywhere.
            let even = played(zone, vec![0.5; 2 * frames], &knobs);
            even[9_600] / 0.5
        };
        let heard = |at: usize| {
            let place = (sound[at] / loud - 0.1) / 0.8;
            place * frames as f32
        };
        // The line of Start Offset is where it begins.
        let first = stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let now = controls::InHand::of(&shown).unwrap();
            let own = shown.own::<live::Sounding>();
            own.scene(&now, &shown, LARGE).first()
        });
        let way = if reverse { -1. } else { 1. };
        for at in [9_600, 24_000] {
            let wanted = first as f32 + way * at as f32;
            let heard = heard(at);
            let case = format!("{reverse} {offset} at {at}: {heard} and {wanted}");
            assert!((heard - wanted).abs() < 250., "{case}");
        }
        let grip = center(cx, "grip-2047");
        let wave = place(cx, "wave").unwrap();
        let x = f32::from(grip.x - wave.left());
        assert!(
            (part(&stand, cx).frame_at(x) - first).abs() < 260.,
            "{reverse} {offset}"
        );
    }
}

fn give_state(stand: &mut Stand, state: FileState, cx: &mut VisualTestContext) {
    stand.change(cx, |data| {
        let view = &mut data.zones[1];
        (view.samples, view.peaks) = (None, None);
        view.state = state;
    });
}

#[gpui::test]
fn a_file_that_arrives_takes_the_place_of_its_bar(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        let here = stand.data.zones[1].clone();
        give_state(&mut stand, FileState::Downloading(0.43), cx);
        assert!(place(cx, "wave").is_none());
        assert!(place(cx, "grip-60105").is_none());
        let bar = place(cx, "file-bar").unwrap();
        assert_eq!(bar.size.width, px(200.));
        assert!(homes::said(cx).contains("43 %"), "{}", homes::said(cx));
        assert!(homes::said(cx).contains(&here.name));
        // One can already set how it loops.
        click(cx, "tab-60101-0");
        assert!(!stand.told().is_empty());
        stand.change(cx, |data| data.zones[1] = here);
        assert!(place(cx, "file-bar").is_none());
        assert!(place(cx, "wave").is_some());
    }
}

#[gpui::test]
fn an_unreadable_file_offers_another_one(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.told();
    let (id, file) = (stand.data.zones[1].id, stand.data.zones[1].zone.file);
    give_state(&mut stand, FileState::Damaged, cx);
    click(cx, "replace-sample");
    assert_eq!(stand.told(), [PanelEvent::ReplaceSample(id, file)]);
    // These can be fine, so nobody is asked to replace them.
    for state in [
        FileState::Missing,
        FileState::OnDisk,
        FileState::Unsupported("Audio files can't be read on Linux yet."),
    ] {
        give_state(&mut stand, state, cx);
        assert!(place(cx, "file-state").is_some(), "{state:?}");
        assert!(place(cx, "replace-sample").is_none(), "{state:?}");
    }
}

/// A friend's file can arrive between the last picture and the click.
#[gpui::test]
fn a_click_replaces_only_the_file_that_was_shown(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    give_state(&mut stand, FileState::Damaged, cx);
    stand.told();
    let at = crate::effect_panel::tests::center(cx, "replace-sample");
    let mut data = stand.data.clone();
    data.zones[1].zone.file = FileHash([77; 32]);
    let panels = stand.panels.clone();
    cx.update(|w, cx| {
        panels.update(cx, |panels, cx| panels.set_data(vec![data], cx));
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        let down = gpui::MouseDownEvent {
            button,
            position: at,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            button,
            position: at,
            modifiers,
            click_count: 1,
        };
        w.dispatch_event(down.to_platform_input(), cx);
        w.dispatch_event(up.to_platform_input(), cx);
    });
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn what_one_drags_over_the_window_says_what_becomes_of_it(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let drag = |stand: &Stand, file: Option<(&str, bool)>, cx: &mut VisualTestContext| {
        let preview = file.map(|(name, invalid)| SamplePreview {
            invalid,
            ..SamplePreview::new(SlotId::from_raw(7), name.into())
        });
        (stand.panels).update(cx, |panels, cx| panels.show_sample(preview, cx));
        paint(cx);
    };
    drag(&stand, Some(("Oak Snare 1", false)), cx);
    let stage = place(cx, "landing").unwrap();
    assert_eq!((stage.size.width, stage.size.height), (px(874.), px(386.)));
    assert!(homes::said(cx).contains("Add “Oak Snare 1” as a new sample"));
    drag(&stand, Some(("Notes.txt", true)), cx);
    assert!(homes::said(cx).contains("Cannot import Notes.txt"));
    drag(&stand, None, cx);
    assert!(place(cx, "landing").is_none());
    // On an empty page it takes the place of the sentence.
    stand.change(cx, |data| {
        data.zones.clear();
        data.turns.clear();
    });
    assert!(place(cx, "add-first-sample").is_some());
    drag(&stand, Some(("Oak Snare 1", false)), cx);
    assert!(place(cx, "add-first-sample").is_none());
}

#[gpui::test]
fn a_window_that_closes_lets_go_of_its_note(cx: &mut TestAppContext) {
    type Leave = fn(&mut Stand, &mut VisualTestContext);
    let leaves: [Leave; 3] = [
        |stand, cx| stand.panels.update(cx, |panels, cx| panels.close(7, cx)),
        |_, cx| cx.deactivate_window(),
        |stand, cx| {
            let gone = |data: &mut PanelData| data.zones.truncate(1);
            stand.change(cx, gone);
        },
    ];
    for (n, leave) in leaves.into_iter().enumerate() {
        let (mut stand, cx) = Stand::new(cx, LARGE);
        let at = center(cx, "play-sample");
        pull(cx, at, (0., 0.));
        let id = ZoneId::from_raw(2);
        assert_eq!(stand.told(), [PanelEvent::Preview(id, true)], "{n}");
        leave(&mut stand, cx);
        cx.run_until_parked();
        let mut told = stand.told();
        told.retain(|event| matches!(event, PanelEvent::Preview(..)));
        assert_eq!(told, [PanelEvent::Preview(id, false)], "{n}");
        if n != 0 {
            let_go(cx, at);
            assert_eq!(stand.told(), [], "{n}");
        }
    }
}

/// A break that nobody has cut is one slice, from the first to the last frame.
#[gpui::test]
fn a_note_of_an_uncut_break_has_its_line(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, one_break);
    stand.show(cx, example::open(1));
    hear(&stand, notes(&[(1, (2. * FRAMES) as u32, 1.)]), cx);
    assert_eq!(of(&stand, LINES, cx).len(), 3);
    let wave = place(cx, "wave").unwrap();
    cx.simulate_click(wave.center(), Modifiers::none());
    assert!(!stand.told().is_empty());
}

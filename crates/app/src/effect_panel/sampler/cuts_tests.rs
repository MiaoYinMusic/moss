//! What cuts a sample, the borders that a hand pulls, and the keys of the slices.

use super::cuts::{
    BORDER, CUSTOM, CUT_BY, DIVISION, FIRST_KEY, ORDER, PARTS, SENSITIVITY, SLICE_KEY, TEMPO,
};
use super::ends_tests::{escape, grip, zoom_at};
use super::tests::{Stand, hear_mode, let_go, paint, place, pull};
use super::wave_tests::part;
use super::*;
use crate::effect_panel::tests::{center, click, double};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::SliceEdit::{self, *};
use moss_project_model::{MIN_SLICE, SliceMapping};
use moss_project_session::{FileState, SAMPLE_RATE};

/// The frames of each slice of the example.
const HIT: u64 = (5.217 * SAMPLE_RATE / 16.) as u64;
/// What each of these ways is in the menu.
const BY_HITS: f64 = 0.;
const BY_BEATS: f64 = 1.;
const BY_PARTS: f64 = 2.;
const BY_HAND: f64 = 3.;

/// Sixteen slices, and this one is open.
fn sliced(cx: &mut TestAppContext, n: u128) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::slices);
    stand.show(cx, example::open(n + 1));
    stand.told();
    (stand, cx)
}

/// One sample in the mode Slice that nobody has cut.
fn uncut(cx: &mut TestAppContext) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    stand.show(cx, example::open(1));
    stand.told();
    (stand, cx)
}

fn slice(n: u128) -> ZoneId {
    ZoneId::from_raw(n + 1)
}

/// As if somebody had turned these and let go.
fn give(stand: &Stand, values: &[(u16, f64)], cx: &mut VisualTestContext) {
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |numbers, cx| numbers.set(values.to_vec(), cx));
    paint(cx);
}

fn edits(told: Vec<PanelEvent>) -> Vec<(ZoneId, SliceEdit)> {
    let edit = |event| match event {
        PanelEvent::Slice(id, edit) => Some((id, edit)),
        _ => None,
    };
    told.into_iter().filter_map(edit).collect()
}

fn says(stand: &Stand, cx: &VisualTestContext) -> String {
    stand.read(cx, |panel, cx| {
        let slices = cuts::slices(panel, cx).unwrap();
        cuts::says(panel.own::<live::Sounding>(cx), &slices)
    })
}

#[gpui::test]
fn a_border_moves_both_slices_and_is_written_once(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let from = grip(cx, BORDER);
    for is_kept in [false, true] {
        let to = pull(cx, from, (14., 3.));
        let told = stand.told();
        let Some(PanelEvent::HoldSlices(id, Move(heard))) = told.last().cloned() else {
            panic!("{told:?}");
        };
        assert_eq!(id, slice(4));
        assert!(heard > 4 * HIT + MIN_SLICE);
        assert!((grip(cx, BORDER).x - to.x).abs() <= px(0.9));
        // Both slices have it in the picture, as they have it in the sound.
        let ends = stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let all = controls::InHand::of(&shown).unwrap().slices.unwrap().all;
            (all[3].1.end, all[4].1.start)
        });
        assert_eq!(ends, (heard, heard));
        if !is_kept {
            escape(&stand, cx);
        }
        let_go(cx, to);
        let wanted = match is_kept {
            true => PanelEvent::Slice(id, Move(heard)),
            false => PanelEvent::DropZones,
        };
        assert_eq!(stand.told(), [wanted]);
    }
}

/// The name of the offset stands below the names of the keys, also while I pull it.
#[gpui::test]
fn the_keys_of_the_slices_can_always_be_read(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let keys = |cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let words = shown.own::<live::Sounding>().words(&shown, LARGE);
            // The times on the axis are wider.
            words.iter().filter(|(frame, _)| frame.2 == 26.).count()
        })
    };
    assert_eq!(keys(cx), 16);
    stand.give_to_anna(&[START_OFFSET], cx);
    let of_anna = place(cx, "tag-Start Offset").expect("the name of the offset");
    stand.give_to_anna(&[], cx);
    let row = grip(cx, BORDER).y + px(7.);
    let dot = grip(cx, START_OFFSET);
    let at = pull(cx, dot, (20., 0.));
    let mine = place(cx, "tag-Start Offset").expect("the name of the offset");
    assert_eq!(keys(cx), 16);
    let_go(cx, at);
    for name in [of_anna, mine] {
        assert!(
            name.top() >= row,
            "{name:?} in the row that ends at {row:?}"
        );
    }
}

#[gpui::test]
fn another_border_opens_its_slice_in_the_same_pull(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let from = center(cx, "border-9");
    let to = pull(cx, from, (-11., 0.));
    assert_eq!(stand.open(cx).chosen, Some(slice(9).raw()));
    let_go(cx, to);
    let told = edits(stand.told());
    assert!(matches!(told[..], [(id, Move(frame))] if id == slice(9) && frame < 9 * HIT));
}

#[gpui::test]
fn a_border_beyond_its_neighbour_goes(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    for by in [-60., 60.] {
        let from = grip(cx, BORDER);
        // Near the neighbour it stops, and beyond it the hand takes it away.
        let near = pull(cx, from, (by * 0.84, 0.));
        let goes = |stand: &Stand, cx: &VisualTestContext| {
            stand.read(cx, |panel, cx| cuts::slices(panel, cx).unwrap().goes)
        };
        assert!(!goes(&stand, cx), "{by}");
        let to = from + point(px(by), px(0.));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert!(goes(&stand, cx), "{by}");
        // One can still change one's mind.
        cx.simulate_mouse_move(near, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert!(!goes(&stand, cx), "{by}");
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        paint(cx);
        let_go(cx, to);
        assert_eq!(edits(stand.told()), [(slice(4), Join)], "{by}");
        assert_eq!(stand.own_value(CUT_BY, cx), BY_HAND);
        assert!(!goes(&stand, cx), "{by}");
        // The song of this test has not changed.
        stand
            .panel(cx)
            .update(cx, |panel, cx| panel.sync_numbers(cx));
        paint(cx);
    }
}

/// Who gives the pull up keeps what has cut the sample.
#[gpui::test]
fn a_border_that_comes_back_leaves_the_cut_alone(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    // What the window says as soon as anything in the song is new.
    let later = |stand: &Stand, cx: &mut VisualTestContext| {
        let panel = stand.panel(cx);
        panel.update(cx, |panel, cx| panel.sync_numbers(cx));
        paint(cx);
    };
    give(&stand, &[(CUT_BY, BY_PARTS)], cx);
    let from = grip(cx, BORDER);
    let to = pull(cx, from, (-60., 0.));
    escape(&stand, cx);
    let_go(cx, to);
    later(&stand, cx);
    assert_eq!(stand.own_value(CUT_BY, cx), BY_PARTS);

    let from = grip(cx, BORDER);
    pull(cx, from, (14., 0.));
    cx.simulate_mouse_move(from, MouseButton::Left, Modifiers::none());
    let_go(cx, from);
    assert_eq!(stand.own_value(CUT_BY, cx), BY_PARTS);

    give(&stand, &[(CUT_BY, BY_HITS)], cx);
    let old = stand.own_value(SENSITIVITY, cx);
    stand.told();
    let from = center(cx, "knob-60110");
    let to = pull(cx, from, (0., 40.));
    assert_ne!(stand.own_value(SENSITIVITY, cx), old);
    escape(&stand, cx);
    let_go(cx, to);
    later(&stand, cx);
    assert!(edits(stand.told()).is_empty());
    assert_eq!(stand.own_value(SENSITIVITY, cx), old);
}

#[gpui::test]
fn delete_takes_the_border_and_not_the_sample(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let focus = |stand: &Stand, cx: &mut VisualTestContext| {
        let panel = stand.panel(cx);
        cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, BORDER, w, cx)));
        paint(cx);
    };
    for key in ["delete", "backspace"] {
        stand.show(cx, example::open(5));
        focus(&stand, cx);
        cx.simulate_keystrokes(key);
        paint(cx);
        assert_eq!(stand.told(), [PanelEvent::Slice(slice(4), Join)], "{key}");
        // The left one has both parts now, so it is open.
        assert_eq!(stand.open(cx).chosen, Some(slice(3).raw()));
    }
    // The first slice has no border, and with a slice in the hand the keys wait.
    stand.show(cx, example::open(1));
    focus(&stand, cx);
    cx.simulate_keystrokes("delete");
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn the_arrows_go_through_the_slices(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 0);
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, BORDER, w, cx)));
    paint(cx);
    for n in [1, 2, 3] {
        cx.simulate_keystrokes("right");
        paint(cx);
        assert_eq!(stand.open(cx).chosen, Some(slice(n).raw()));
    }
    assert_eq!(stand.told(), []);
    cx.simulate_keystrokes("shift-up");
    paint(cx);
    let wanted = PanelEvent::Slice(slice(3), Move(3 * HIT + 1));
    assert_eq!(stand.told().last(), Some(&wanted));
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(stand.told(), [PanelEvent::Preview(slice(3), true)]);
    for n in [2, 1, 0, 0] {
        cx.simulate_keystrokes("left");
        paint(cx);
        assert_eq!(stand.open(cx).chosen, Some(slice(n).raw()));
    }
    assert!(place(cx, "first-slice").is_some());
}

#[gpui::test]
fn a_gap_leaves_both_sets_of_slices_openable(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 7);
    stand.change(cx, |data| {
        data.zones.remove(8);
    });
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, BORDER, w, cx)));
    for (key, id) in [("right", slice(9)), ("left", slice(7))] {
        paint(cx);
        cx.simulate_keystrokes(key);
        assert_eq!(stand.open(cx).chosen, Some(id.raw()));
    }
    assert!(stand.told().is_empty());

    let wave = place(cx, "wave").unwrap();
    let at = |slice: f32| {
        point(
            wave.left() + wave.size.width * (slice / 16.),
            wave.bottom() - px(40.),
        )
    };
    cx.simulate_click(at(9.5), Modifiers::none());
    assert_eq!(stand.open(cx).chosen, Some(slice(9).raw()));
    assert_eq!(
        stand.told(),
        [
            PanelEvent::StopSample(stand.data.slot),
            PanelEvent::Preview(slice(9), true),
        ]
    );
    paint(cx);
    click(cx, "sample");
    paint(cx);
    assert!(place(cx, "option-0").is_some());
    assert!(place(cx, "option-1").is_some());
    assert!(place(cx, "option-2").is_none());
    let names = family::homes::said(cx);
    assert!(names.contains("Dusty Break 92  C1"));
    assert!(names.contains("Dusty Break 92  A1"));
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(slice(9).raw()));
    stand.told();
    cx.simulate_click(at(8.25), Modifiers::none());
    assert_eq!(stand.open(cx).chosen, Some(slice(7).raw()));
    assert!(stand.told().is_empty());
}

#[gpui::test]
fn the_arrows_reach_overlapping_slices_with_the_same_start(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 0);
    stand.change(cx, |data| {
        data.zones.truncate(4);
        data.zones[1].zone.start = 0;
        data.zones[2].zone.start = 0;
        data.zones[2].zone.end = 2 * HIT;
        // File order is by bounds and ID even when the list of zones comes in another order.
        data.zones.swap(1, 2);
    });
    stand.show(cx, example::open(1));
    let panel = stand.panel(cx);
    cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, BORDER, w, cx)));
    for (key, id) in [
        ("right", 1),
        ("right", 2),
        ("right", 3),
        ("right", 3),
        ("left", 2),
        ("left", 1),
        ("left", 0),
        ("left", 0),
    ] {
        paint(cx);
        cx.simulate_keystrokes(key);
        assert_eq!(stand.open(cx).chosen, Some(slice(id).raw()));
    }
    assert!(stand.told().is_empty());
    stand.show(cx, example::open(slice(2).raw()));
    give(&stand, &[(CUT_BY, BY_PARTS)], cx);
    stand.told();
    // All three zones begin here. The open set gets the click first.
    panel.update(cx, |panel, cx| cuts::press(panel, HIT as f64 / 2., cx));
    assert_eq!(stand.open(cx).chosen, Some(slice(2).raw()));
    assert_eq!(
        stand.told(),
        [
            PanelEvent::StopSample(stand.data.slot),
            PanelEvent::Preview(slice(2), true),
        ]
    );
}

#[gpui::test]
fn each_way_cuts_the_sample(cx: &mut TestAppContext) {
    let (stand, cx) = uncut(cx);
    assert_eq!(stand.own_value(CUT_BY, cx), BY_HAND);
    let cut = |values: &[(u16, f64)], cx: &mut VisualTestContext| {
        give(&stand, values, cx);
        let told = edits(stand.told());
        let [(id, Cut(frames, first, map))] = &told[..] else {
            panic!("{values:?}: {told:?}");
        };
        assert_eq!(*id, slice(0));
        let frames: Vec<u64> = frames.to_vec();
        (frames, *first, *map)
    };
    let (hits, first, map) = cut(&[(CUT_BY, BY_HITS), (SENSITIVITY, 100.)], cx);
    let all: Vec<u64> = (1..16).map(|n| n * HIT).collect();
    assert_eq!((hits, first, map), (all, 36, SliceMapping::Chromatic));
    let (few, ..) = cut(&[(SENSITIVITY, 20.)], cx);
    assert!(!few.is_empty() && few.len() < 15, "{few:?}");
    let (parts, ..) = cut(&[(CUT_BY, BY_PARTS), (PARTS, 4.)], cx);
    let part = stand.data.zones[0].frames() as f64 / 4.;
    assert_eq!(parts, [1., 2., 3.].map(|n| (n * part).round() as u64));
    // Every beat of a file with 92 beats a minute.
    let (beats, ..) = cut(&[(CUT_BY, BY_BEATS), (DIVISION, 2.)], cx);
    let beat = (SAMPLE_RATE * 60. / 92.).round() as u64;
    let ways: Vec<u64> = beats.windows(2).map(|two| two[1] - two[0]).collect();
    assert!(ways.iter().all(|way| way.abs_diff(beat) <= 1), "{ways:?}");
    let (faster, ..) = cut(&[(TEMPO, 184.)], cx);
    assert!(faster.len() > beats.len());
    let (_, first, _) = cut(&[(FIRST_KEY, 48.)], cx);
    assert_eq!(first, 48);
    let (_, _, map) = cut(&[(ORDER, 1.)], cx);
    assert_eq!(map, SliceMapping::White);
}

#[gpui::test]
fn beats_follow_the_project_tempo_while_the_sample_is_open(cx: &mut TestAppContext) {
    let (mut stand, cx) = uncut(cx);
    stand.change(cx, |data| data.zones[0].tempo = (120., false));
    give(&stand, &[(CUT_BY, BY_BEATS), (DIVISION, 1.)], cx);
    stand.told();
    assert_eq!(stand.own_value(TEMPO, cx), 120.);
    let slot = stand.data.slot;
    stand
        .panels
        .update(cx, |panels, cx| panels.set_tempo(slot, 90., cx));
    paint(cx);
    assert_eq!(stand.own_value(TEMPO, cx), 90.);
    let text = stand.read(cx, |panel, cx| {
        panel.numbers(cx).note(TEMPO).unwrap().says.clone()
    });
    assert_eq!(text.as_deref(), Some("90.00"));
    give(&stand, &[(DIVISION, 2.)], cx);
    let told = edits(stand.told());
    let [(id, Cut(frames, ..))] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(*id, slice(0));
    let beat = SAMPLE_RATE * 60. / 90.;
    let expected: Vec<_> = (1..=7)
        .map(|n| (f64::from(n) * beat).round() as u64)
        .collect();
    assert_eq!(frames.as_slice(), expected.as_slice());
}

#[gpui::test]
fn a_pulled_typed_or_stepped_border_switches_to_by_hand(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let panel = stand.panel(cx);
    for way in ["pull", "type", "up", "down"] {
        give(&stand, &[(CUT_BY, BY_PARTS)], cx);
        stand.told();
        match way {
            "pull" => {
                let from = grip(cx, BORDER);
                let to = pull(cx, from, (14., 0.));
                let_go(cx, to);
            }
            "type" => {
                double(cx, "grip-60117");
                paint(cx);
                cx.simulate_input("1.4");
                cx.simulate_keystrokes("enter");
            }
            _ => {
                cx.update(|w, cx| panel.update(cx, |panel, cx| ends::focus(panel, BORDER, w, cx)));
                paint(cx);
                cx.simulate_keystrokes(way);
            }
        }
        paint(cx);
        let told = edits(stand.told());
        assert!(
            matches!(told[..], [(id, Move(frame))] if id == slice(4) && frame != 4 * HIT),
            "{way}: {told:?}"
        );
        assert_eq!(stand.own_value(CUT_BY, cx), BY_HAND, "{way}");
        // In this stand the song does not apply the edit.
        panel.update(cx, |panel, cx| panel.sync_numbers(cx));
        paint(cx);
        give(&stand, &[(SENSITIVITY, 90.)], cx);
        assert!(edits(stand.told()).is_empty(), "{way}");
    }
}

/// What one sees while one turns is not written, and it is what comes then.
#[gpui::test]
fn a_cut_in_the_hand_is_only_a_picture(cx: &mut TestAppContext) {
    let (stand, cx) = uncut(cx);
    give(&stand, &[(CUT_BY, BY_PARTS)], cx);
    stand.told();
    let from = center(cx, "knob-60113");
    let to = pull(cx, from, (0., -12.));
    let count = |cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            controls::InHand::of(&shown)
                .unwrap()
                .slices
                .unwrap()
                .all
                .len()
        })
    };
    let seen = count(cx);
    assert!(seen > 8);
    assert_eq!(edits(stand.told()), []);
    escape(&stand, cx);
    let_go(cx, to);
    assert_eq!(count(cx), 1);
    assert_eq!(edits(stand.told()), []);
    let to = pull(cx, from, (0., -12.));
    let_go(cx, to);
    let told = edits(stand.told());
    assert!(matches!(&told[..], [(_, Cut(frames, ..))] if frames.len() + 1 == seen));
}

#[gpui::test]
fn hits_that_come_later_cut_the_sample_then(cx: &mut TestAppContext) {
    type Leave = fn(&mut Stand, &mut VisualTestContext);
    let leaves: [(Leave, bool); 9] = [
        (|_, _| {}, true),
        (|stand, cx| stand.set(cx, &[(MODE, CLASSIC)]), false),
        (|stand, cx| hear_mode(stand, CLASSIC, cx), false),
        (|_, cx| click(cx, "preset-name"), false),
        (|stand, cx| give(stand, &[(CUT_BY, BY_HAND)], cx), false),
        (
            |stand, cx| {
                let file = moss_project_model::FileHash([9; 32]);
                stand.change(cx, |data| data.zones[0].zone.file = file);
            },
            false,
        ),
        (
            |stand, cx| stand.change(cx, |data| data.zones[0].state = FileState::Damaged),
            false,
        ),
        (
            |stand, cx| {
                let state = FileState::Unsupported("Audio files can't be read on Linux yet.");
                stand.change(cx, |data| data.zones[0].state = state);
            },
            false,
        ),
        (
            |stand, cx| {
                let other = |data: &mut PanelData| {
                    let mut other = data.zones[0].clone();
                    other.id = slice(7);
                    other.zone.file = moss_project_model::FileHash([9; 32]);
                    data.zones.push(other);
                };
                stand.change(cx, other);
                stand.show(cx, example::open(8));
            },
            false,
        ),
    ];
    for (n, (leave, cuts)) in leaves.into_iter().enumerate() {
        let (mut stand, cx) = uncut(cx);
        let known = stand.data.zones[0].analysis.take();
        stand.change(cx, |_| {});
        give(&stand, &[(CUT_BY, BY_HITS), (SENSITIVITY, 100.)], cx);
        assert_eq!(edits(stand.told()), [], "{n}: nobody knows its hits");
        assert_ne!(says(&stand, cx), "1 slice", "{n}");
        leave(&mut stand, cx);
        stand.told();
        stand.change(cx, |data| data.zones[0].analysis = known);
        let told = edits(stand.told());
        assert_eq!(told.len(), usize::from(cuts), "{n}: {told:?}");
        // And not once more.
        stand.change(cx, |data| data.zones[0].zone.pan = 0.5);
        assert_eq!(edits(stand.told()), [], "{n}");
    }
}

#[gpui::test]
fn a_sample_that_cannot_be_read_waits_for_no_hits(cx: &mut TestAppContext) {
    let unsupported = FileState::Unsupported("Audio files can't be read on Linux yet.");
    let cases = [
        (FileState::Damaged, "1 slice"),
        (unsupported, "Can't be read yet"),
    ];
    for (state, notice) in cases {
        let (mut stand, cx) = uncut(cx);
        let known = stand.data.zones[0].analysis.take();
        stand.change(cx, |data| data.zones[0].state = FileState::Loading(0.));
        let by_hits = [(CUT_BY, BY_HITS), (SENSITIVITY, 100.)];
        give(&stand, &by_hits, cx);
        assert_eq!(says(&stand, cx), "Waiting for hits…");
        // The read fails.
        stand.change(cx, |data| data.zones[0].state = state);
        assert_eq!(says(&stand, cx), notice);
        // Nor do hits cut it that were found before it was damaged.
        if state == FileState::Damaged {
            stand.change(cx, |data| data.zones[0].analysis = known);
            give(&stand, &[(CUT_BY, BY_HAND)], cx);
            give(&stand, &by_hits, cx);
            assert_eq!(says(&stand, cx), "1 slice");
        }
        assert_eq!(edits(stand.told()), []);
    }
}

#[gpui::test]
fn slices_stay_if_another_file_comes_under_all_of_them_before_its_hits(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 4);
    let known = stand.data.zones[4].analysis.clone();
    assert!(known.is_some());
    let file = stand.data.zones[4].zone.file;
    let all = |data: &mut PanelData, to: &dyn Fn(&mut ZoneView)| {
        data.zones
            .iter_mut()
            .filter(|view| view.zone.file == file)
            .for_each(to);
    };
    stand.change(cx, |data| all(data, &|view| view.analysis = None));
    let before = says(&stand, cx);
    give(&stand, &[(CUT_BY, BY_HITS), (SENSITIVITY, 100.)], cx);
    assert_ne!(says(&stand, cx), before, "it waits");
    let other = moss_project_model::FileHash([9; 32]);
    stand.change(cx, |data| {
        all(data, &|view| {
            view.zone.file = other;
            view.analysis = known.clone();
        });
    });
    assert_eq!(edits(stand.told()), []);
    assert_eq!(says(&stand, cx), before);
}

#[gpui::test]
fn the_key_of_a_slice_is_learned_from_a_keyboard(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 4);
    let hold = |stand: &Stand, keys: &[u8], cx: &mut VisualTestContext| {
        (stand.panels).update(cx, |panels, cx| panels.held_keys(keys.iter().copied(), cx));
        paint(cx);
    };
    // A key that is down already is not the next one.
    hold(&stand, &[38], cx);
    click(cx, "learn-key");
    paint(cx);
    hold(&stand, &[38, 62], cx);
    hold(&stand, &[38, 62, 64], cx);
    assert_eq!(stand.told(), [PanelEvent::Slice(slice(4), Key(62))]);
    hold(&stand, &[], cx);
    // It waits for the key of this slice, and nobody else's.
    type Leave = fn(&mut Stand, &mut VisualTestContext);
    let leaves: [Leave; 5] = [
        |_, cx| click(cx, "learn-key"),
        |stand, cx| stand.show(cx, example::open(9)),
        |stand, cx| stand.set(cx, &[(MODE, CLASSIC)]),
        |stand, cx| hear_mode(stand, CLASSIC, cx),
        |_, cx| click(cx, "preset-name"),
    ];
    for (n, leave) in leaves.into_iter().enumerate() {
        stand.set(cx, &[(MODE, SLICE)]);
        hear_mode(&stand, SLICE, cx);
        click(cx, "learn-key");
        paint(cx);
        leave(&mut stand, cx);
        paint(cx);
        stand.told();
        hold(&stand, &[70], cx);
        assert_eq!(edits(stand.told()), [], "{n}");
        hold(&stand, &[], cx);
    }
}

#[gpui::test]
fn a_typed_key_changes_places_with_the_slice_that_has_it(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    assert_eq!(stand.own_value(SLICE_KEY, cx), 40.);
    assert_eq!(stand.own_value(ORDER, cx), 0.);
    let roots = |cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let all = controls::InHand::of(&shown).unwrap().slices.unwrap().all;
            [all[4].1.root, all[5].1.root]
        })
    };
    double(cx, "knob-60116");
    paint(cx);
    assert!(place(cx, "text-field").is_some());
    cx.simulate_input(&parts::notes::key_name(41));
    assert_eq!(roots(cx), [40, 41]);
    assert!(stand.told().is_empty());
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(stand.told(), [PanelEvent::Slice(slice(4), Key(41))]);
    assert_eq!(roots(cx), [41, 40]);
    click(cx, "play-sample");
    let hand = [true, false].map(|down| PanelEvent::Preview(slice(4), down));
    assert_eq!(stand.told(), hand);
}

#[gpui::test]
fn keys_in_no_order_are_custom(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 4);
    assert!(place(cx, "tab-60115-3").is_none());
    stand.change(cx, |data| {
        let zone = &mut data.zones[4].zone;
        (zone.root, zone.keys) = (90, (90, 90));
    });
    assert_eq!(stand.own_value(ORDER, cx), CUSTOM);
    assert!(place(cx, "tab-60115-3").is_some());
    // From there on all of them stand in order again.
    click(cx, "tab-60115-0");
    paint(cx);
    let told = edits(stand.told());
    assert!(
        matches!(told[..], [(_, Cut(_, 36, SliceMapping::Chromatic))]),
        "{told:?}"
    );
}

#[gpui::test]
fn a_click_auditions_a_slice_and_only_cuts_the_open_one_by_hand(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 0);
    let wave = place(cx, "wave").unwrap();
    // In the middle of the seventh slice.
    let at = point(
        wave.left() + wave.size.width * (6.5 / 16.),
        wave.bottom() - px(40.),
    );
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(slice(6).raw()));
    let audition = [
        PanelEvent::StopSample(stand.data.slot),
        PanelEvent::Preview(slice(6), true),
    ];
    assert_eq!(stand.told(), audition);
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    let told = stand.told();
    let [PanelEvent::Slice(id, Insert(frame, SliceMapping::Chromatic))] = told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(id, slice(6));
    assert!(frame.abs_diff(6 * HIT + HIT / 2) < 150, "{frame}");
    assert!(place(cx, "split-hint").is_some());
    give(&stand, &[(CUT_BY, BY_PARTS)], cx);
    stand.told();
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(slice(6).raw()));
    assert_eq!(stand.told(), audition);
}

#[gpui::test]
fn a_click_on_a_sample_that_takes_turns_only_plays_it(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::piano(data);
        data.values.insert(MODE, SLICE);
    });

    // The zone itself, and then another recording of it.
    for (chosen, keys) in [(8, BORDER), (17, controls::START)] {
        stand.show(cx, example::open(chosen));
        give(&stand, &[(CUT_BY, BY_HAND)], cx);
        stand.told();
        let wave = place(cx, "wave").unwrap();
        cx.simulate_click(wave.center(), Modifiers::none());
        paint(cx);
        let told = stand.told();
        let cuts = told.iter().any(|it| matches!(it, PanelEvent::Slice(..)));
        assert!(!cuts, "{chosen} {told:?}");
        let plays = told.contains(&PanelEvent::Preview(ZoneId::from_raw(8), true));
        assert_eq!(plays, chosen == 8, "{told:?}");
        assert!(place(cx, "split-hint").is_none());
        let panel = stand.panel(cx);
        let focused = cx.update(|w, cx| panel.read(cx).numbers(cx).focused(w));
        assert_eq!(focused, Some(keys), "{chosen}");
    }
}

#[gpui::test]
fn the_zoom_wheel_works_over_the_border_of_another_slice(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let before = part(&stand, cx);
    zoom_at(center(cx, "border-9"), cx);
    paint(cx);
    assert!(part(&stand, cx).span < before.span);
    assert!(stand.told().is_empty());
}

#[gpui::test]
fn start_and_end_are_those_of_all_slices(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 4);
    let from = grip(cx, controls::START);
    let to = pull(cx, from, (16., 0.));
    let_go(cx, to);
    let told = stand.told();
    assert!(
        matches!(told.last(), Some(PanelEvent::Zone(id, zone))
        if *id == slice(0) && zone.start > 0 && zone.end == HIT),
        "{told:?}"
    );
    // Together they go as far as there is room.
    stand.change(cx, |data| data.zones[0].zone.start = 3000);
    let from = grip(cx, controls::END);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
    let to = from - point(px(50.), px(0.));
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());
    paint(cx);
    let told = stand.told();
    assert!(
        matches!(told.last(), Some(PanelEvent::HoldSlices(_, Shift(-3000)))),
        "{told:?}"
    );
    let_go(cx, to);
    assert_eq!(edits(stand.told()), [(slice(4), Shift(-3000))]);
}

/// What another person changes while I pull wins nothing from me, and a slice that goes ends it.
#[gpui::test]
fn a_friend_takes_a_slice_out_of_my_hand(cx: &mut TestAppContext) {
    for gone in [4, 3] {
        let (mut stand, cx) = sliced(cx, 4);
        let from = grip(cx, BORDER);
        let to = pull(cx, from, (14., 0.));
        stand.told();
        stand.change(cx, |data| {
            data.zones.remove(gone);
        });
        cx.simulate_mouse_move(
            to + point(px(4.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        let_go(cx, to);
        let told = stand.told();
        // What one hears goes back by itself if what the hand holds has changed in the song.
        let gives_up = |event: &PanelEvent| *event == PanelEvent::DropZones;
        assert!(told.iter().all(gives_up), "{gone}: {told:?}");
    }
}

#[gpui::test]
fn another_mode_takes_the_border_out_of_the_hand(cx: &mut TestAppContext) {
    for mode in [CLASSIC, ONE_SHOT] {
        let (mut stand, cx) = sliced(cx, 4);
        let from = grip(cx, BORDER);
        let to = pull(cx, from, (14., 0.));
        assert!(
            matches!(stand.told().last(), Some(PanelEvent::HoldSlices(id, Move(_)))
                if *id == slice(4))
        );

        stand.set(cx, &[(MODE, mode)]);
        assert_eq!(stand.told(), [PanelEvent::DropZones]);
        let_go(cx, to);
        assert_eq!(stand.told(), []);
    }
}

/// The session moves the neighbour of a slice along if a curve has made slices of the samples, so
/// the hand must see them as slices, too.
#[gpui::test]
fn a_curve_decides_whether_the_samples_are_slices(cx: &mut TestAppContext) {
    for (set, heard) in [
        (CLASSIC, SLICE),
        (ONE_SHOT, SLICE),
        (SLICE, ONE_SHOT),
        (SLICE, CLASSIC),
    ] {
        let (mut stand, cx) = sliced(cx, 4);
        stand.set(cx, &[(MODE, set)]);
        hear_mode(&stand, heard, cx);
        stand.told();
        let is_cut = heard == SLICE;
        assert_eq!(place(cx, format!("grip-{BORDER}")).is_some(), is_cut);
        assert_eq!(place(cx, "learn-key").is_some(), is_cut);
        let from = grip(cx, controls::END);
        let to = pull(cx, from, (-20., 0.));
        let_go(cx, to);
        let told = stand.told();
        let Some(PanelEvent::Zone(id, zone)) = told.last() else {
            panic!("{told:?}");
        };
        // The last slice has no neighbour, and a sample that is no slice moves none.
        assert_eq!(*id, slice(if is_cut { 15 } else { 4 }));
        let before = stand.data.zones.iter().find(|view| view.id == *id).unwrap();
        assert!(zone.start == before.zone.start && zone.end < before.zone.end);
    }
}

#[gpui::test]
fn a_curve_that_moves_mode_takes_the_border_out_of_the_hand(cx: &mut TestAppContext) {
    let (stand, cx) = sliced(cx, 4);
    let from = grip(cx, BORDER);
    let to = pull(cx, from, (14., 0.));
    hear_mode(&stand, SLICE, cx);
    let told = stand.told();
    assert!(
        matches!(told.last(), Some(PanelEvent::HoldSlices(..))),
        "{told:?}"
    );
    hear_mode(&stand, CLASSIC, cx);
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    let_go(cx, to);
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn the_key_of_the_open_slice_is_green_only_while_the_sampler_is_on(cx: &mut TestAppContext) {
    use gpui::Styled;
    let (mut stand, cx) = sliced(cx, 4);
    for on in [true, false] {
        stand.change(cx, |data| data.bypassed = !on);
        let inks: Vec<_> = stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let words = shown.own::<live::Sounding>().words(&shown, LARGE);
            let keys = words.into_iter().filter(|(frame, _)| frame.2 == 26.);
            keys.filter_map(|(_, mut word)| word.style().text.color)
                .collect()
        });
        let green = gpui::Hsla::from(rgb(wave::PALE));
        assert!(inks.len() > 1);
        assert_eq!(inks.contains(&green), on);
    }
}

/// A window behind two others waits some pictures for its news.
#[gpui::test]
fn another_alternative_is_not_drawn_in_the_mode_that_a_curve_gave_the_one_before(
    cx: &mut TestAppContext,
) {
    for (set, heard) in [(CLASSIC, SLICE), (SLICE, CLASSIC)] {
        let (mut stand, cx) = sliced(cx, 4);
        stand.set(cx, &[(MODE, set)]);
        hear_mode(&stand, heard, cx);
        let has_border = |cx: &mut VisualTestContext| place(cx, format!("grip-{BORDER}")).is_some();
        assert_eq!(has_border(cx), heard == SLICE);
        (stand.panels).update(cx, |panels, cx| panels.song_changed(cx));
        paint(cx);
        assert_eq!(has_border(cx), set == SLICE);
        // Nor are its numbers those of that mode.
        let numbers =
            |cx: &VisualTestContext| stand.read(cx, |panel, cx| panel.numbers(cx).values().clone());
        let before = numbers(cx);
        hear_mode(&stand, set, cx);
        stand
            .panel(cx)
            .update(cx, |panel, cx| panel.sync_numbers(cx));
        assert_eq!(before, numbers(cx));
    }
}

/// Nobody has said there what cut the slices.
#[gpui::test]
fn another_alternative_does_not_go_on_with_the_cut_of_the_one_before(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 0);
    give(&stand, &[(CUT_BY, BY_BEATS), (TEMPO, 184.)], cx);
    assert_eq!(stand.own_value(CUT_BY, cx), BY_BEATS);
    assert_eq!(stand.own_value(TEMPO, cx), 184.);
    (stand.panels).update(cx, |panels, cx| panels.song_changed(cx));
    stand.change(cx, example::slices);
    stand.told();
    assert_eq!(stand.own_value(CUT_BY, cx), BY_HAND);
    assert_eq!(stand.own_value(TEMPO, cx), 92., "that of the file");
    let wave = place(cx, "wave").unwrap();
    let at = point(
        wave.left() + wave.size.width * (0.5 / 16.),
        wave.bottom() - px(40.),
    );
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    let told = edits(stand.told());
    assert!(
        matches!(told[..], [(id, Insert(..))] if id == slice(0)),
        "{told:?}"
    );
}

#[gpui::test]
fn the_border_of_the_lowest_key_uses_a_minus_sign(cx: &mut TestAppContext) {
    let (mut stand, cx) = sliced(cx, 4);
    stand.change(cx, |data| {
        let zone = &mut data.zones[4].zone;
        (zone.root, zone.keys) = (0, (0, 0));
    });
    assert_eq!(stand.own_value(SLICE_KEY, cx), 0.);
    let tip = stand.read(cx, |panel, cx| {
        panel.numbers(cx).note(BORDER).unwrap().tip.clone()
    });
    let wanted = t!(
        "Slice {n} of {count}, {key}",
        n = 5,
        count = 16,
        key = "C−2"
    );
    assert_eq!(tip.as_deref(), Some(wanted.as_str()));
}

use super::controls::{AFTER, CROSSFADE, LOOP, REVERSE};
use super::example::{one_hit, samples, second};
use super::tiles::{Amp, Filter};
use super::*;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::family::stand::open_window;
use crate::effect_panel::family::tests::key;
use crate::effect_panel::tests::{center, click, name_in_focus};
use crate::ui_tests::automation::in_each_language;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_audio_engine::Transport;
use moss_project_model::{FileHash, SliceEdit, Sound as Recording, Zone};
use moss_project_session::{LoopWay, sampler::preview};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

const FACE: Face = Face::Instrument(Instrument::Sampler);
pub(super) const SIZES: [Layout; 2] = [LARGE, LOW];
const SLOT: u128 = 7;

type Told = Rc<RefCell<Vec<PanelEvent>>>;

fn leaked(name: impl Into<String>) -> &'static str {
    String::leak(name.into())
}

/// The window with the samples of the example.
pub(super) struct Stand {
    pub(super) panels: Entity<Panels>,
    pub(super) data: PanelData,
    pub(super) told: Told,
}

impl Stand {
    pub(super) fn new(cx: &mut TestAppContext, layout: Layout) -> (Self, &mut VisualTestContext) {
        let family = Family::of(FACE).expect("the Sampler has a window");
        let (panels, cx) = open_window(cx, FACE, family);
        // An open tile is there at once.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
        cx.update(|w, _| w.activate_window());
        let front = panels.clone();
        // The window of the song asks the panels before anything in them gets a key.
        let ask = move |event: &gpui::KeystrokeEvent, w: &mut Window, cx: &mut App| {
            let around = w.context_stack();
            let typing = around.iter().any(|it| it.contains("TextField"));
            let event = KeyDownEvent {
                keystroke: event.keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            if front.update(cx, |panels, cx| {
                panels.menu_key(&event, w, cx) || panels.page_key(&event, typing, w, cx)
            }) {
                cx.stop_propagation();
            }
        };
        cx.update(|_, cx| cx.intercept_keystrokes(ask).detach());
        let data = cx.read(|cx| {
            panels
                .read(cx)
                .get(SLOT)
                .unwrap()
                .panel
                .read(cx)
                .data
                .clone()
        });
        let told = Told::default();
        let keep = told.clone();
        cx.update(|_, cx| {
            cx.subscribe(&panels, move |_, event: &PanelEvent, _| {
                keep.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let mut stand = Self { panels, data, told };
        stand.change(cx, samples);
        stand.show(cx, second(None));
        (stand, cx)
    }

    pub(super) fn panel(&self, cx: &VisualTestContext) -> Entity<Panel> {
        cx.read(|cx| self.panels.read(cx).get(SLOT).unwrap().panel.clone())
    }

    pub(super) fn read<R>(
        &self,
        cx: &VisualTestContext,
        read: impl FnOnce(&Panel, &App) -> R,
    ) -> R {
        let panel = self.panel(cx);
        cx.read(|cx| read(panel.read(cx), cx))
    }

    /// The song is different now.
    pub(super) fn change(
        &mut self,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut PanelData),
    ) {
        change(&mut self.data);
        let data = vec![self.data.clone()];
        (self.panels).update(cx, |panels, cx| panels.set_data(data, cx));
        paint(cx);
    }

    pub(super) fn set(&mut self, cx: &mut VisualTestContext, values: &[(u16, f64)]) {
        self.change(cx, |data| data.values.extend(values.iter().copied()));
    }

    pub(super) fn show(&self, cx: &mut VisualTestContext, open: Open) {
        self.panel(cx).update(cx, |panel, cx| panel.show(open, cx));
        paint(cx);
    }

    pub(super) fn open(&self, cx: &VisualTestContext) -> Open {
        self.read(cx, |panel, _| panel.open)
    }

    pub(super) fn panel_value(&self, id: u16, cx: &VisualTestContext) -> f64 {
        self.read(cx, |panel, cx| panel.value(id, cx))
    }

    pub(super) fn own_value(&self, id: u16, cx: &VisualTestContext) -> f64 {
        self.read(cx, |panel, cx| panel.numbers(cx).value(id))
    }

    pub(super) fn told(&self) -> Vec<PanelEvent> {
        self.told.take()
    }

    pub(super) fn give_to_anna(&self, ids: &[u16], cx: &mut VisualTestContext) {
        let hands = ids.iter().map(|id| ((SLOT, *id), "Anna".into())).collect();
        (self.panels).update(cx, |panels, cx| panels.set_hands(hands, cx));
        paint(cx);
    }
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

pub(super) fn place(cx: &mut VisualTestContext, name: impl Into<String>) -> Option<Rect> {
    cx.debug_bounds(leaked(name))
}

/// Presses there, moves and keeps the button down.
pub(super) fn pull(cx: &mut VisualTestContext, from: Pos, by: (f32, f32)) -> Pos {
    let to = from + point(px(by.0), px(by.1));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    paint(cx);
    to
}

pub(super) fn let_go(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
}

#[gpui::test]
fn both_forms_keep_page_tile_and_zone(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    click(cx, "part-1");
    paint(cx);
    click(cx, "Page-1");
    paint(cx);
    let open = stand.open(cx);
    assert_eq!(
        open,
        Open {
            page: MAPPING,
            ..second(Some(1))
        }
    );
    for layout in [LOW, LARGE] {
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
        paint(cx);
        assert_eq!(place(cx, "effect-7").unwrap().size, layout.extent());
        assert_eq!(stand.open(cx), open);
        assert!(place(cx, "mapping-zone-2").is_some());
    }
    click(cx, "Page-0");
    paint(cx);
    assert_eq!(stand.open(cx), second(Some(1)));
    assert!(place(cx, "amp-2006").is_some());
}

#[gpui::test]
fn a_curve_leaves_the_hand_where_it_is(cx: &mut TestAppContext) {
    use crate::presenters::support::Rig;
    use moss_project_model::{Automated, TrackKind};

    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    let setting = 1_200.;
    rig.turn_knobs(slot, &[(CUTOFF, Some(setting))]).unwrap();
    rig.edit(|e| e.add_points(Automated::Knob(slot, CUTOFF), &[(0, 400.)]))
        .unwrap();
    let heard = rig.knob(slot, CUTOFF).unwrap();
    assert_ne!(heard, setting);

    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        data.automated.insert(CUTOFF);
        data.values.insert(CUTOFF, setting);
    });
    let from = center(cx, "knob-2001");
    let to = pull(cx, from, (0., -18.));
    let held = stand.panel_value(CUTOFF, cx);
    assert_ne!(held, setting);
    let news = [(CUTOFF, heard)].into();
    stand
        .panels
        .update(cx, |panels, cx| panels.hear(SLOT, &News::quiet(&news), cx));
    paint(cx);
    assert_eq!(stand.panel_value(CUTOFF, cx), held);
    assert_eq!(center(cx, "knob-2001"), from);
    stand.read(cx, |panel, cx| {
        let live = &panel.family.as_ref().unwrap().1;
        assert_eq!(live.read(cx).shown().heard[&CUTOFF], heard);
    });
    let_go(cx, to);
    rig.close();
}

#[gpui::test]
fn with_reduce_motion_a_tile_opens_and_closes_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (stand, cx) = Stand::new(cx, LARGE);
    click(cx, "part-1");
    paint(cx);
    assert!(place(cx, "amp-2006").is_some());
    assert!(place(cx, "part-close").is_some());
    ends_tests::escape(&stand, cx);
    paint(cx);
    assert!(place(cx, "amp-2006").is_none());
    assert!(place(cx, "part-close").is_none());
}

#[gpui::test]
fn a_cut_stops_waiting_when_the_song_changes_or_the_file_cannot_be_read(cx: &mut TestAppContext) {
    use super::cuts::{CUT_BY, SENSITIVITY};
    use moss_project_session::FileState;

    for unsupported in [false, true] {
        let (mut stand, cx) = Stand::new(cx, LARGE);
        stand.change(cx, example::one_break);
        let mut ready = stand.data.zones[0].clone();
        let hits = ready.analysis.take().unwrap();
        stand.change(cx, |data| {
            let view = &mut data.zones[0];
            view.analysis = None;
            if unsupported {
                view.state = FileState::Unsupported("Audio files can't be read on Linux yet.");
                view.samples = None;
                view.peaks = None;
            }
        });
        stand.show(cx, example::open(1));
        let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
        numbers.update(cx, |p, cx| {
            p.set(vec![(CUT_BY, 0.), (SENSITIVITY, 100.)], cx)
        });
        paint(cx);
        let says = |stand: &Stand, cx: &VisualTestContext| {
            stand.read(cx, |panel, cx| {
                let slices = cuts::slices(panel, cx).unwrap();
                cuts::says(panel.own::<live::Sounding>(cx), &slices)
            })
        };
        let notice = if unsupported {
            t!("Can't be read yet")
        } else {
            t!("Waiting for hits…")
        };
        assert_eq!(says(&stand, cx), notice);
        let no_cut = |stand: &Stand| {
            assert!(
                !stand
                    .told()
                    .iter()
                    .any(|it| matches!(it, PanelEvent::Slice(..)))
            );
        };
        no_cut(&stand);
        if !unsupported {
            stand
                .panels
                .update(cx, |panels, cx| panels.song_changed(cx));
        }
        ready.analysis = Some(hits);
        stand.change(cx, |data| data.zones[0] = ready);
        no_cut(&stand);
    }
}

#[gpui::test]
fn newly_dropped_samples_disarm_learn_key(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    stand.show(cx, example::open(1));
    click(cx, "learn-key");
    paint(cx);
    assert!(stand.read(cx, |panel, _| panel.selection.learn.is_some()));
    stand.change(cx, |data| {
        let mut other = data.zones[0].clone();
        other.id = ZoneId::from_raw(2);
        other.zone.file = FileHash([42; 32]);
        data.zones.push(other);
    });
    assert_eq!(stand.open(cx).chosen, Some(2));
    stand.told();
    stand
        .panels
        .update(cx, |panels, cx| panels.held_keys([44].into_iter(), cx));
    assert!(stand.told().is_empty());
}

#[gpui::test]
fn a_mode_change_keeps_release_and_leaves_the_zones_in_place(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.set(cx, &[(AMP_ENV[3], 555.)]);
    let zone = stand.data.zones[1].zone;
    for (tab, mode, slicing) in [
        ("tab-2040-1", ONE_SHOT, false),
        ("tab-2040-2", SLICE, true),
        ("tab-2040-0", CLASSIC, false),
    ] {
        click(cx, tab);
        paint(cx);
        assert_eq!(stand.panel_value(MODE, cx), mode);
        assert_eq!(stand.panel_value(AMP_ENV[3], cx), 555.);
        assert_eq!(place(cx, "knob-60109").is_some(), slicing);
        assert_eq!(
            stand.told(),
            [PanelEvent::Turn {
                slot: SLOT,
                knobs: vec![(MODE, mode)],
                finished: true,
            }]
        );
    }
    stand.read(cx, |panel, _| assert_eq!(panel.data.zones[1].zone, zone));
}

#[gpui::test]
fn pinch_keeps_the_frame_under_the_pointer(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    let wave = place(cx, "wave").unwrap();
    let at = wave.origin + point(wave.size.width * 0.4, wave.size.height * 0.5);
    let x = f32::from(at.x - wave.left());
    let before = wave_tests::part(&stand, cx);
    cx.simulate_event(gpui::PinchEvent {
        position: at,
        delta: 1.,
        modifiers: Modifiers::none(),
        phase: gpui::TouchPhase::Started,
    });
    paint(cx);
    let after = wave_tests::part(&stand, cx);
    assert_eq!(after.span, before.span * 0.5);
    assert!((after.frame_at(x) - before.frame_at(x)).abs() < 1.);
}

#[gpui::test]
fn a_shorter_new_sample_does_not_take_the_trim_out_of_the_hand(cx: &mut TestAppContext) {
    use super::controls::START;
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        let zone = &mut data.zones[1].zone;
        (zone.start, zone.end) = (48_000, 144_000);
        zone.sustain = None;
    });
    let from = ends_tests::grip(cx, START);
    let option = Modifiers::alt();
    let to = from + point(px(60.), px(0.));
    cx.simulate_mouse_down(from, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    paint(cx);
    stand.told();
    stand.change(cx, |data| {
        let mut other = data.zones[1].clone();
        other.id = ZoneId::from_raw(50);
        other.zone = Zone::new(FileHash([50; 32]), 4_000);
        other.samples = Some(vec![0.; 8_000].into());
        other.peaks = None;
        data.zones.push(other);
        data.zones[1].zone.pan = -0.5;
    });
    assert_eq!(stand.open(cx).chosen, Some(2));
    let at = to + point(px(10.), px(0.));
    cx.simulate_mouse_move(at, MouseButton::Left, option);
    cx.simulate_mouse_up(at, MouseButton::Left, option);
    paint(cx);
    let edits = stand.told();
    let written = edits.iter().find_map(|event| match event {
        PanelEvent::Zone(id, zone) => Some((*id, *zone)),
        _ => None,
    });
    let (id, zone) = written.expect("the trim is written");
    assert_eq!(id.raw(), 2);
    assert_eq!(zone.end - zone.start, 96_000);
    assert_eq!(zone.pan, -0.5);
    assert!(zone.start > 48_000 && zone.end <= 201_600);
}

#[gpui::test]
fn a_friend_who_trims_the_sample_takes_it_out_of_my_hand(cx: &mut TestAppContext) {
    use super::controls::START;
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let from = ends_tests::grip(cx, START);
    let to = pull(cx, from, (40., 0.));
    assert!(matches!(
        stand.told().last(),
        Some(PanelEvent::HoldZone(..))
    ));
    stand.change(cx, |data| data.zones[1].zone.start += 7_000);
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    let_go(cx, to);
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn an_end_typed_where_it_is_writes_nothing(cx: &mut TestAppContext) {
    use super::controls::END;
    let (stand, cx) = Stand::new(cx, LARGE);
    let end = stand.own_value(END, cx);
    stand.panel(cx).update(cx, |panel, cx| {
        panel.numbers.as_ref().unwrap().update(cx, |numbers, cx| {
            // Typed seconds are rarely a whole frame. This is still the same one.
            numbers.set(vec![(END, end + 1e-6)], cx);
        });
    });
    paint(cx);
    let written = |event: &PanelEvent| matches!(event, PanelEvent::Zone(..));
    assert!(!stand.told().iter().any(written));
}

/// It would be cut with the key of before, and the key would be lost.
#[gpui::test]
fn hits_wait_until_the_song_has_the_typed_key(cx: &mut TestAppContext) {
    use super::{
        controls::END,
        cuts::{CUT_BY, SLICE_KEY},
    };
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    let hits = stand.data.zones[0].analysis.take();
    stand.change(cx, |_| {});
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| p.set(vec![(CUT_BY, 0.)], cx));
    paint(cx);
    cx.update(|w, cx| numbers.update(cx, |p, cx| p.type_value(END, w, cx)));
    paint(cx);
    stand.change(cx, |data| data.zones[0].analysis = hits);
    stand.told();
    // The key is new, and the field that the hits have waited for is gone.
    numbers.update(cx, |p, cx| {
        p.set(vec![(SLICE_KEY, 90.)], cx);
        p.escape(cx)
    });
    paint(cx);
    let told = stand.told();
    assert!(
        matches!(told[..], [PanelEvent::Slice(_, SliceEdit::Key(90))]),
        "{told:?}"
    );
    stand.change(cx, |data| data.zones[0].zone.root = 90);
    let told = stand.told();
    assert!(
        matches!(told[..], [PanelEvent::Slice(_, SliceEdit::Cut(..))]),
        "{told:?}"
    );
}

#[gpui::test]
fn a_number_that_is_too_large_goes_back_at_once(cx: &mut TestAppContext) {
    use super::controls::END;
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        let view = &mut data.zones[1];
        view.zone.end = view.frames();
    });
    let end = stand.own_value(END, cx);
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |numbers, cx| numbers.set(vec![(END, 400.)], cx));
    paint(cx);
    assert_eq!(stand.own_value(END, cx), end);
}

#[gpui::test]
fn a_sample_that_turns_round_takes_its_fade_out_of_my_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let view = &stand.data.zones[1].zone;
    assert!(view.sustain.is_some() && view.crossfade > 0);
    let from = ends_tests::grip(cx, CROSSFADE);
    pull(cx, from, (-8., 0.));
    stand.told();
    stand.change(cx, |data| data.zones[1].zone.reverse ^= true);
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
}

#[gpui::test]
fn hits_wait_until_a_number_is_typed(cx: &mut TestAppContext) {
    use super::{controls::END, cuts::CUT_BY};
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    let hits = stand.data.zones[0].analysis.take();
    stand.change(cx, |_| {});
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| p.set(vec![(CUT_BY, 0.)], cx));
    paint(cx);
    cx.update(|w, cx| numbers.update(cx, |p, cx| p.type_value(END, w, cx)));
    paint(cx);
    stand.told();
    stand.change(cx, |data| data.zones[0].analysis = hits);
    let cuts = |event: &PanelEvent| matches!(event, PanelEvent::Slice(..));
    assert!(!stand.told().iter().any(cuts));
    assert!(numbers.update(cx, |p, cx| p.escape(cx)));
    paint(cx);
    assert_eq!(numbers.read_with(cx, |p, _| p.in_use()), [None; 2]);
    assert!(stand.told().iter().any(cuts));
}

#[gpui::test]
fn hits_of_another_file_cut_nothing(cx: &mut TestAppContext) {
    use super::cuts::{CUT_BY, SENSITIVITY};
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    let hits = stand.data.zones[0].analysis.clone();
    stand.change(cx, |data| data.zones[0].analysis = None);
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| {
        p.set(vec![(CUT_BY, 0.), (SENSITIVITY, 100.)], cx)
    });
    paint(cx);
    stand.told();
    stand.change(cx, |data| data.zones[0].zone.file = FileHash([42; 32]));
    stand.change(cx, |data| data.zones[0].analysis = hits);
    let cuts = |event: &PanelEvent| matches!(event, PanelEvent::Slice(..));
    assert!(!stand.told().iter().any(cuts));
}

#[gpui::test]
fn a_recording_that_takes_turns_offers_no_slices(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::piano(data);
        data.values.insert(MODE, SLICE);
    });
    for (chosen, has_slices) in [(8, true), (17, false)] {
        stand.show(cx, example::open(chosen));
        assert_eq!(place(cx, "learn-key").is_some(), has_slices, "{chosen}");
        assert_eq!(place(cx, "knob-60109").is_some(), has_slices, "{chosen}");
        assert!(place(cx, "grip-60105").is_some());
    }
}

#[gpui::test]
fn the_list_of_samples_names_what_it_opens(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::piano);
    stand.show(cx, example::open(17));
    assert!(homes::said(cx).contains("Felt Piano F3 mf 2"));
    click(cx, "sample");
    paint(cx);
    click(cx, "option-7");
    assert_eq!(stand.open(cx).chosen, Some(8));
    assert!(!homes::said(cx).contains("Felt Piano F3 mf 2"));
    // In Slice, a recording that takes turns still points to its zone in the list.
    stand.change(cx, |data| {
        data.values.insert(MODE, SLICE);
    });
    stand.show(cx, example::open(17));
    click(cx, "sample");
    paint(cx);
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(8));
}

#[gpui::test]
fn a_one_frame_loop_has_four_separate_end_grips(cx: &mut TestAppContext) {
    use super::controls::{END, LOOP_END, LOOP_START, START};
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.change(cx, |data| {
            let zone = &mut data.zones[1].zone;
            zone.start = 0;
            zone.end = 1;
            zone.sustain = Some((0, 1));
            zone.crossfade = 0;
        });
        let names = [START, END, LOOP_START, LOOP_END];
        for zoomed in [false, true] {
            if zoomed {
                let view = &stand.data.zones[1];
                stand.panel(cx).update(cx, |panel, cx| {
                    panel.tell(cx, |own: &mut live::Sounding| {
                        own.zoom.look_at(view, 0., 400.)
                    });
                    panel.follow_notes(cx);
                });
                paint(cx);
            }
            let targets = names.map(|id| place(cx, format!("grip-{id}")).unwrap());
            for (i, a) in targets.iter().enumerate() {
                for b in &targets[i + 1..] {
                    // As two grips of the same picture, they may share their edge.
                    let both = a.intersect(b);
                    let shared = both.size.width.min(both.size.height);
                    assert!(shared <= px(1.), "{a:?} overlaps {b:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn a_typed_slice_count_uses_the_keys_of_now(cx: &mut TestAppContext) {
    use super::cuts::CUT_BY;
    use crate::effect_panel::tests::double;
    use moss_project_model::{SliceEdit, SliceMapping};

    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::slices(data);
        data.zones.truncate(2);
    });
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| p.set(vec![(CUT_BY, 2.)], cx));
    paint(cx);
    stand.told();
    double(cx, "knob-60113");
    stand.change(cx, |data| {
        for (view, key) in data.zones.iter_mut().zip([38, 40]) {
            view.zone.root = key;
            view.zone.keys = (key, key);
        }
    });
    stand.told();
    cx.simulate_input("3");
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert!(stand.told().iter().any(|event| matches!(
        event,
        PanelEvent::Slice(_, SliceEdit::Cut(cuts, 38, SliceMapping::White)) if cuts.len() == 2
    )));
}

#[gpui::test]
fn too_many_parts_leave_a_notice_in_the_slice_row(cx: &mut TestAppContext) {
    use super::cuts::CUT_BY;

    let (mut stand, cx) = Stand::new(cx, LOW);
    stand.change(cx, |data| {
        example::one_break(data);
        data.zones[0].zone.end = 100;
    });
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| p.set(vec![(CUT_BY, 2.)], cx));
    paint(cx);
    assert!(stand.told().is_empty());
    stand.read(cx, |panel, cx| {
        let slices = cuts::slices(panel, cx).unwrap();
        let notice = cuts::says(panel.own::<live::Sounding>(cx), &slices);
        assert_eq!(
            notice,
            t!("Choose fewer parts. Each one needs at least 1 ms.")
        );
    });
    assert!(place(cx, "slices").unwrap().size.height <= px(16.));
}

#[gpui::test]
fn a_cut_waits_for_the_hand_to_let_go_when_its_hits_arrive(cx: &mut TestAppContext) {
    use super::cuts::{CUT_BY, SENSITIVITY};
    use moss_project_model::SliceEdit;

    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::one_break);
    let hits = stand.data.zones[0].analysis.take().unwrap();
    stand.change(cx, |_| {});
    stand.show(cx, example::open(1));
    let numbers = stand.read(cx, |panel, _| panel.numbers.clone().unwrap());
    numbers.update(cx, |p, cx| {
        p.set(vec![(CUT_BY, 0.), (SENSITIVITY, 30.)], cx)
    });
    paint(cx);
    stand.told();

    let from = center(cx, "knob-60110");
    let to = pull(cx, from, (0., -120.));
    stand.change(cx, |data| data.zones[0].analysis = Some(hits));
    let is_cut = |event: &PanelEvent| matches!(event, PanelEvent::Slice(_, SliceEdit::Cut(..)));
    assert!(!stand.told().iter().any(is_cut));
    let_go(cx, to);
    let told = stand.told();
    assert_eq!(
        told.iter().filter(|event| is_cut(event)).count(),
        1,
        "{told:?}"
    );
}

#[gpui::test]
fn a_decay_pull_writes_both_values_once_when_the_window_closes(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    stand.show(cx, second(Some(1)));
    let from = center(cx, "amp-2007");
    let at = from + point(px(20.), px(16.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    paint(cx);
    let held = stand.told();
    let Some(PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    }) = held.last()
    else {
        panic!("{held:?}");
    };
    assert!(matches!(&knobs[..], [(2007, _), (2008, _)]));
    stand.panels.update(cx, |panels, cx| panels.close(SLOT, cx));
    let_go(cx, at);
    let told = stand.told();
    assert_eq!(
        told,
        [
            PanelEvent::StopSample(SLOT),
            PanelEvent::Turn {
                slot: SLOT,
                knobs: knobs.clone(),
                finished: true,
            },
        ]
    );
}

/// Two adjacent slices with room to move on either side.
fn two_slices(cx: &mut TestAppContext) -> (Stand, &mut VisualTestContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::slices(data);
        data.zones.truncate(2);
        data.zones[0].zone.start = 2_000;
    });
    stand.show(cx, example::open(2));
    stand.told();
    (stand, cx)
}

#[gpui::test]
fn a_shift_of_all_slices_ends_when_a_friend_moves_their_end(cx: &mut TestAppContext) {
    use moss_project_model::SliceEdit;

    let (mut stand, cx) = two_slices(cx);
    let from = ends_tests::grip(cx, controls::START);
    let to = from + point(px(25.), px(0.));
    let option = Modifiers::alt();
    cx.simulate_mouse_down(from, MouseButton::Left, option);
    cx.simulate_mouse_move(to, MouseButton::Left, option);
    paint(cx);
    assert!(stand.told().iter().any(|event| matches!(
        event,
        PanelEvent::HoldSlices(_, SliceEdit::Shift(frames)) if *frames > 100
    )));
    stand.change(cx, |data| {
        let last = &mut data.zones[1];
        last.zone.end = last.frames() - 100;
    });
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    cx.simulate_mouse_up(to, MouseButton::Left, option);
    paint(cx);
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn a_slice_drag_ends_when_the_slices_it_holds_change(cx: &mut TestAppContext) {
    for removed in [Some(0), Some(1), None] {
        let (mut stand, cx) = two_slices(cx);
        let (id, option) = match removed {
            Some(_) => (controls::START, Modifiers::alt()),
            None => (cuts::BORDER, Modifiers::none()),
        };
        let from = ends_tests::grip(cx, id);
        let to = from + point(px(25.), px(0.));
        cx.simulate_mouse_down(from, MouseButton::Left, option);
        cx.simulate_mouse_move(to, MouseButton::Left, option);
        paint(cx);
        assert!(
            stand
                .told()
                .iter()
                .any(|event| matches!(event, PanelEvent::HoldSlices(..)))
        );
        stand.change(cx, |data| {
            if let Some(index) = removed {
                data.zones.remove(index);
            } else {
                let left = &mut data.zones[0];
                let mut middle = left.clone();
                middle.id = ZoneId::from_raw(50);
                middle.zone.start = (left.zone.start + left.zone.end) / 2;
                middle.zone.root = 38;
                middle.zone.keys = (38, 38);
                left.zone.end = middle.zone.start;
                data.zones.push(middle);
            }
        });
        cx.simulate_mouse_up(to, MouseButton::Left, option);
        paint(cx);
        assert!(
            !stand
                .told()
                .iter()
                .any(|event| matches!(event, PanelEvent::Slice(..) | PanelEvent::Zone(..))),
            "{removed:?}"
        );
    }
}

#[gpui::test]
fn leaving_slice_mode_gives_up_a_slice_field_in_the_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = two_slices(cx);
    let from = center(cx, "knob-60114");
    let to = pull(cx, from, (0., -28.));
    stand.set(cx, &[(MODE, CLASSIC)]);
    assert!(place(cx, "knob-60114").is_none());
    let_go(cx, to);
    assert!(
        !stand
            .told()
            .iter()
            .any(|event| matches!(event, PanelEvent::Slice(..)))
    );
}

#[gpui::test]
fn a_horizontal_decay_pull_leaves_sustain_alone(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.show(cx, second(Some(1)));
    let from = center(cx, "amp-2007");
    let to = pull(cx, from, (20., 0.));
    let told = stand.told();
    assert!(
        matches!(
            told.last(),
            Some(PanelEvent::Turn { knobs, finished: false, .. })
                if matches!(&knobs[..], [(2007, _)])
        ),
        "{told:?}"
    );
    stand.set(cx, &[(2008, 30.)]);
    assert_eq!(stand.panel_value(2008, cx), 30.);
    let_go(cx, to);
}

#[test]
fn a_named_panel_button_has_an_accessible_role() {
    let button = instrument::named(div(), "play-sample".into(), t!("Play"));
    assert!(gpui::Element::a11y_role(&button).is_some());
}

/// The page Sample in all its states.
fn looks() -> Vec<Look> {
    let look = |open, values, data| Look {
        open,
        values,
        data: Some(data),
        then: None,
    };
    let mut looks: Vec<_> = [None, Some(0), Some(1), Some(2), Some(3)]
        .map(|part| look(second(part), &[][..], samples as fn(&mut PanelData)))
        .into();
    looks.push(look(second(None), &[(MODE, ONE_SHOT)], samples));
    // The ends and the loop are one stop, and so are the slices.
    type Then = fn(&mut Panel, &mut Context<Panel>);
    let choose: [Then; 3] = [
        |panel, cx| {
            panel.tell(cx, |own: &mut live::Sounding| {
                own.end.set(controls::LOOP_START)
            })
        },
        |panel, cx| {
            panel.tell(cx, |own: &mut live::Sounding| {
                own.end.set(controls::LOOP_END)
            })
        },
        |panel, cx| panel.tell(cx, |own: &mut live::Sounding| own.end.set(controls::END)),
    ];
    let of_samples = look(second(None), &[], samples);
    looks.extend(choose.map(|then| Look {
        then: Some(then),
        ..of_samples
    }));
    let of_slices = look(example::open(5), &[], example::slices);
    fn cut(panel: &mut Panel, line: usize, cx: &mut Context<Panel>) {
        panel.tell(cx, |own: &mut live::Sounding| own.cutting.choose(line));
        panel.sync_numbers(cx);
    }
    let cut: [Then; 4] = [
        |panel, cx| cut(panel, 0, cx),
        |panel, cx| cut(panel, 1, cx),
        |panel, cx| cut(panel, 2, cx),
        |panel, cx| cut(panel, 3, cx),
    ];
    looks.extend(cut.map(|then| Look {
        then: Some(then),
        ..of_slices
    }));
    looks.push(look(example::open(1), &[], example::slices));
    looks
}

#[gpui::test]
fn every_number_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::sampler::tests::every_number_has_one_home";
    let mut looks = looks();
    looks.extend(modulation_tests::looks());
    looks.extend(zone_tests::looks());
    homes::every_number_has_one_home(TEST, FACE, &SAMPLER, &looks, cx);
}

#[gpui::test]
fn nothing_of_the_page_sample_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(FACE, &SAMPLER, &looks(), cx);
}

#[gpui::test]
fn no_button_is_green_while_the_sampler_is_off(cx: &mut TestAppContext) {
    let mut looks = looks();
    looks.extend(modulation_tests::looks().into_iter().take(1));
    looks.extend(zone_tests::looks());
    // Without a sample, and while Moss waits for a key or looks for a loop.
    looks.extend([0, 1].map(|page| Look {
        open: Open {
            page,
            ..Open::default()
        },
        ..Look::default()
    }));
    looks.push(Look {
        open: example::open(5),
        data: Some(example::slices),
        then: Some(|panel, _| panel.selection.learn = Some(ZoneId::from_raw(5))),
        ..Look::default()
    });
    // A file that is on its way.
    looks.push(Look {
        open: second(None),
        data: Some(|data| {
            samples(data);
            let view = &mut data.zones[1];
            (view.samples, view.peaks) = (None, None);
            view.state = moss_project_session::FileState::Loading(0.5);
        }),
        ..Look::default()
    });
    looks.push(Look {
        open: second(None),
        data: Some(samples),
        then: Some(|panel, _| {
            panel.running = Some(Running {
                event: PanelEvent::FindLoop(ZoneId::from_raw(2)),
                percent: 40,
            })
        }),
        ..Look::default()
    });
    homes::no_button_is_green_while_off(FACE, &SAMPLER, &looks, cx);
}

#[gpui::test]
fn cutoff_turns_while_the_filter_is_off(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.set(cx, &[(FILTER, FILTER_OFF), (CUTOFF, 1200.)]);
        let quiet = |cx: &VisualTestContext| {
            stand.read(cx, |panel, cx| {
                look::is_quiet(panel.parameters.read(cx), CUTOFF)
            })
        };
        assert!(quiet(cx));
        stand.told();
        let ring = center(cx, leaked(format!("knob-{CUTOFF}")));
        let at = pull(cx, ring, (0., -30.));
        let_go(cx, at);
        assert!(stand.panel_value(CUTOFF, cx) > 1500.);
        assert_eq!(stand.panel_value(FILTER, cx), FILTER_OFF);
        let told = stand.told();
        let is_cutoff = |event: &PanelEvent| matches!(event, PanelEvent::Turn { knobs, .. } if knobs.iter().all(|(id, _)| *id == CUTOFF));
        assert!(!told.is_empty() && told.iter().all(is_cutoff), "{told:?}");
    }
}

/// The names that stand still and where they are, from the left edge of the window.
fn places(cx: &mut VisualTestContext, names: &[&str]) -> Vec<Option<Rect>> {
    let window = place(cx, format!("effect-{SLOT}")).unwrap().origin;
    let from_window = |it: Rect| Rect {
        origin: it.origin - window,
        ..it
    };
    names
        .iter()
        .map(|name| place(cx, *name).map(from_window))
        .collect()
}

#[gpui::test]
fn the_line_of_controls_keeps_its_places(cx: &mut TestAppContext) {
    for (layout, top) in SIZES.into_iter().zip([399., 263.]) {
        let (mut stand, cx) = Stand::new(cx, layout);
        let fixed = [
            "tab-60101-0",
            "tab-60101-1",
            "tab-60101-2",
            "find-loop",
            "knob-60104",
        ];
        let forward = places(cx, &fixed);
        assert!(forward.iter().all(Option::is_some), "{forward:?}");
        for it in forward.iter().flatten() {
            assert_eq!(it.top(), px(top), "{it:?}");
            assert_eq!(it.size.height, px(24.));
        }
        // Where the design has them.
        let edge = forward[4].unwrap().right();
        assert_eq!(edge, px(877.));
        let fade = places(cx, &["knob-60102", "tab-60103-0", "tab-60103-1"]);
        assert_eq!(fade[0].unwrap().left(), px(171.));
        assert_eq!(fade[0].unwrap().size.width, px(128.));
        let still = ["still-fade", "still-after-0", "still-after-1"];
        assert_eq!(places(cx, &still), [None; 3]);

        stand.change(cx, |data| {
            data.zones[1].bounce = true;
            data.zones[1].zone.crossfade = 0;
        });
        assert_eq!(places(cx, &fixed), forward);
        assert_eq!(places(cx, &still)[0], fade[0], "no fade back and forth");
        assert!(place(cx, "knob-60102").is_none());
        assert_eq!(places(cx, &["tab-60103-0"])[0], fade[1]);

        stand.change(cx, |data| data.zones[1].zone.sustain = None);
        assert_eq!(places(cx, &fixed), forward);
        assert_eq!(places(cx, &still), fade);
        assert!(place(cx, "tab-60103-0").is_none());
    }
}

#[gpui::test]
fn what_is_still_takes_no_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        data.zones[1].zone.sustain = None;
        data.zones[1].zone.crossfade = 0;
    });
    stand.told();
    let fade = center(cx, "still-fade");
    let at = pull(cx, fade, (0., -40.));
    let_go(cx, at);
    click(cx, "still-after-1");
    assert_eq!(stand.told(), []);
}

#[gpui::test]
fn the_controls_of_a_sample_change_it(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let zone = ZoneId::from_raw(2);
    let set = |way, release| PanelEvent::Loop { zone, way, release };
    stand.told();
    click(cx, "tab-60101-2");
    assert_eq!(stand.told(), [set(LoopWay::Both, None)]);
    stand.change(cx, |data| data.zones[1].bounce = true);
    assert_eq!(stand.own_value(LOOP, cx), 2.);
    click(cx, "tab-60103-1");
    assert_eq!(stand.told(), [set(LoopWay::Both, Some(false))]);
    stand.change(cx, |data| data.zones[1].release = Some(false));
    assert_eq!(stand.own_value(AFTER, cx), 1.);
    click(cx, "tab-60101-0");
    assert_eq!(stand.told(), [set(LoopWay::Off, None)]);
    stand.change(cx, |data| data.zones[1].zone.sustain = None);
    // A loop of today goes on after the key is up, unless this sample had another one.
    click(cx, "tab-60101-1");
    assert_eq!(stand.told(), [set(LoopWay::Forward, Some(false))]);
    stand.change(cx, |data| data.zones[1].release = None);
    click(cx, "tab-60101-0");
    stand.told();
    click(cx, "tab-60101-1");
    assert_eq!(stand.told(), [set(LoopWay::Forward, Some(true))]);
    stand.change(cx, |_| {});

    click(cx, "knob-60104");
    let turned = Zone {
        reverse: true,
        ..stand.data.zones[1].zone
    };
    assert_eq!(stand.told(), [PanelEvent::Zone(zone, turned)]);
}

/// Up to half of the loop, and no longer than the sample goes on around the loop. An old loop has
/// its fade inside.
#[gpui::test]
fn a_hand_on_the_fade_is_heard_before_it_is_written(cx: &mut TestAppContext) {
    for (release, longest) in [(Some(true), 4_800), (None, 54_000)] {
        let (mut stand, cx) = Stand::new(cx, LARGE);
        let zone = ZoneId::from_raw(2);
        stand.change(cx, |data| {
            let it = &mut data.zones[1];
            it.release = release;
            // 2400 frames before the loop and 2400 behind it.
            it.zone.sustain = Some((2_400, 199_200));
            it.zone.crossfade = 480;
            if release.is_none() {
                it.zone.sustain = Some((2_400, 110_400));
            }
        });
        stand.told();
        let field = center(cx, "knob-60102");
        pull(cx, field, (0., -3.));
        let told = stand.told();
        let Some(PanelEvent::HoldZone(held, now)) = told.last() else {
            panic!("{told:?}");
        };
        assert_eq!(*held, zone);
        assert!(now.crossfade > 480 && now.crossfade < longest, "{now:?}");
        let at = field + point(px(0.), px(-3000.));
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        paint(cx);
        let says = stand.read(cx, |panel, cx| panel.numbers(cx).says(CROSSFADE));
        assert_eq!(
            says,
            if release.is_some() {
                "100 ms"
            } else {
                "1.13 s"
            }
        );
        let_go(cx, at);
        let told = stand.told();
        let written = Zone {
            crossfade: longest,
            ..stand.data.zones[1].zone
        };
        assert_eq!(told.last(), Some(&PanelEvent::Zone(zone, written)));
        let writes = |event: &&PanelEvent| matches!(event, PanelEvent::Zone(..));
        assert_eq!(told.iter().filter(writes).count(), 1);
        // The next pull begins where the fade is, and not where the last hand has ended.
        for _ in 0..2 {
            stand.change(cx, |data| data.zones[1].zone = written);
            let now = stand.own_value(CROSSFADE, cx);
            assert_eq!(now, controls::milliseconds(longest));
            let at = pull(cx, field, (0., -90.));
            let_go(cx, at);
        }
        stand.change(cx, |data| data.zones[1].zone.crossfade = 480);
        stand.told();

        pull(cx, field, (0., -3.));
        assert!((stand.panels).update(cx, |panels, cx| panels.escape(cx)));
        paint(cx);
        assert_eq!(stand.told().last(), Some(&PanelEvent::DropZones));
        let_go(cx, field);
        assert_eq!(stand.told(), []);
    }
}

#[gpui::test]
fn a_friend_takes_the_sample_out_of_my_hand(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let field = center(cx, "knob-60102");
    let at = pull(cx, field, (0., -3.));
    // Others come and go, and the hand keeps its sample.
    stand.change(cx, |data| {
        let mut added = data.zones[0].clone();
        added.id = ZoneId::from_raw(50);
        data.zones.push(added);
        data.zones.remove(0);
    });
    assert_eq!(stand.open(cx).chosen, Some(2));
    assert!(!stand.told().contains(&PanelEvent::DropZones));
    stand.change(cx, |data| {
        data.zones.retain(|view| view.id != ZoneId::from_raw(2))
    });
    assert_eq!(stand.told(), [PanelEvent::DropZones]);
    let_go(cx, at);
    assert_eq!(stand.told(), []);
    // What is seen is the first one now, and no number of the other.
    assert_eq!(stand.own_value(LOOP, cx), 0.);
}

#[gpui::test]
fn a_new_sample_is_open_at_once(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        let mut added = data.turns[0].clone();
        added.id = ZoneId::from_raw(50);
        added.zone.file = FileHash([50; 32]);
        data.turns.push(added);
    });
    assert_eq!(stand.open(cx).chosen, Some(50));
    // Removing a turn opens the first recording of its zone.
    stand.change(cx, |data| {
        data.turns.pop();
    });
    let shown = |stand: &Stand, cx: &VisualTestContext| {
        stand.read(cx, |panel, _| {
            sample(&panel.data, panel.open).map(|view| view.id)
        })
    };
    assert_eq!(shown(&stand, cx), Some(ZoneId::from_raw(3)));
    stand.change(cx, |data| {
        data.zones.clear();
        data.turns.clear();
    });
    assert_eq!(shown(&stand, cx), None);
    stand.change(cx, one_hit);
    assert_eq!(shown(&stand, cx), Some(ZoneId::from_raw(1)));
}

#[gpui::test]
fn the_list_has_each_sample_once(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let ids = |stand: &Stand, is_slicing| {
        let (all, _) = stage::listed(&stand.data, is_slicing, ZoneId::from_raw(1));
        all.iter().map(|view| view.id.raw()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&stand, false), [1, 2, 3, 4, 5, 6]);
    click(cx, "sample");
    paint(cx);
    for name in ["down", "down", "enter"] {
        let event = key(name);
        let panels = stand.panels.clone();
        assert!(cx.update(|w, cx| panels.update(cx, |it, cx| it.menu_key(&event, w, cx))));
        paint(cx);
    }
    assert_eq!(stand.open(cx).chosen, Some(4));
    // Three slices of one file.
    let file = stand.data.zones[0].zone.file;
    stand.change(cx, |data| {
        for (n, view) in data.zones[..3].iter_mut().enumerate() {
            view.zone.file = file;
            view.zone.start = n as u64 * 10_000;
            view.zone.end = view.zone.start + 10_000;
        }
        data.values.insert(MODE, SLICE);
    });
    assert_eq!(ids(&stand, true), [1, 4, 5, 6]);
}

/// Each picture of the controls makes the list, also while it is closed.
#[gpui::test]
fn the_list_of_many_samples_takes_no_more_time_for_each_than_that_of_few(cx: &mut TestAppContext) {
    let (stand, _) = Stand::new(cx, LARGE);
    let quickest = |count: u128, is_one_file: bool| {
        let mut data = stand.data.clone();
        let another = |n: u128| {
            let mut view = data.zones[0].clone();
            view.id = ZoneId::from_raw(n + 1);
            if is_one_file {
                // None of them touches the next one.
                view.zone.start = 1_000 * n as u64;
                view.zone.end = view.zone.start + 900;
            } else {
                view.zone.file.0[..16].copy_from_slice(&n.to_le_bytes());
            }
            view
        };
        data.zones = (0..count).map(another).collect();
        let time = |_| {
            let begin = std::time::Instant::now();
            let (all, _) = stage::listed(&data, true, ZoneId::from_raw(1));
            assert_eq!(all.len() as u128, count);
            begin.elapsed()
        };
        (0..8).map(time).min().unwrap()
    };
    // Sixteen times as many. Somebody else can need the computer meanwhile, so there is room.
    for is_one_file in [false, true] {
        let [few, many] = [500, 8_000].map(|count| quickest(count, is_one_file));
        assert!(many < 100 * few, "{is_one_file}: {few:?} and {many:?}");
    }
}

#[gpui::test]
fn the_sample_list_plays_each_choice_until_the_next_one(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let slot = stand.data.slot;
    let choose = |stand: &Stand, line, zone, cx: &mut VisualTestContext| {
        click(cx, "sample");
        paint(cx);
        let at = center(cx, line);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        paint(cx);
        assert_eq!(stand.open(cx).chosen, Some(zone));
        let events = stand.told();
        let_go(cx, at);
        assert!(
            stand.told().is_empty(),
            "mouse up must leave the sample playing"
        );
        events
    };
    let preview = |id| {
        [
            PanelEvent::StopSample(slot),
            PanelEvent::Preview(ZoneId::from_raw(id), true),
        ]
    };
    stand.told();
    assert_eq!(choose(&stand, "option-0", 1, cx), preview(1));
    assert_eq!(choose(&stand, "option-2", 3, cx), preview(3));
    assert_eq!(choose(&stand, "option-2", 3, cx), preview(3));
    assert_eq!(
        choose(&stand, "option-1", 2, cx),
        [PanelEvent::StopSample(slot)]
    );
    stand.set(cx, &[(MODE, ONE_SHOT)]);
    assert_eq!(choose(&stand, "option-1", 2, cx), preview(2));
}

#[gpui::test]
fn slices_with_one_name_show_their_keys_in_the_field_and_list(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, example::slices);
    stand.set(cx, &[(MODE, ONE_SHOT)]);
    stand.show(cx, example::open(1));
    let (listed, chosen) = stage::listed(&stand.data, false, ZoneId::from_raw(1));
    assert_eq!((listed.len(), chosen), (16, 0));
    assert!(homes::said(cx).contains("Dusty Break 92  C1"));
    click(cx, "sample");
    paint(cx);
    let said = homes::said(cx);
    assert!(said.contains("Dusty Break 92  C1"));
    assert!(said.contains("Dusty Break 92  E1"));
    click(cx, "option-4");
    paint(cx);
    assert_eq!(stand.open(cx).chosen, Some(5));
    assert!(homes::said(cx).contains("Dusty Break 92  E1"));
}

#[gpui::test]
fn play_sounds_as_long_as_it_is_held(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let zone = ZoneId::from_raw(2);
    let button = center(cx, "play-sample");
    stand.told();
    cx.simulate_mouse_down(button, MouseButton::Left, Modifiers::none());
    assert_eq!(stand.told(), [PanelEvent::Preview(zone, true)]);
    let_go(cx, button + point(px(200.), px(90.)));
    assert_eq!(stand.told(), [PanelEvent::Preview(zone, false)]);
    // Return has no end, so a second one is the end.
    let params = stand.read(cx, |panel, _| panel.parameters.clone());
    for _ in 0..40 {
        if name_in_focus(cx) == t!("Play") {
            break;
        }
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
    }
    assert_eq!(name_in_focus(cx), t!("Play"));
    // Moss itself stops the sample then, whatever the mode.
    for mode in [CLASSIC, ONE_SHOT] {
        stand.set(cx, &[(MODE, mode)]);
        for _ in 0..2 {
            cx.simulate_keystrokes("enter");
            assert_eq!(stand.told(), [PanelEvent::Preview(zone, true)]);
        }
    }
}

/// A curve has moved Mode, and the tabs keep their setting.
pub(super) fn hear_mode(stand: &Stand, mode: f64, cx: &mut VisualTestContext) {
    let heard = [(MODE, mode)].into();
    (stand.panels).update(cx, |panels, cx| panels.hear(SLOT, &News::quiet(&heard), cx));
    cx.run_until_parked();
    // Only what has asked for it is drawn.
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

/// A loop needs its end, and a curve can have moved Mode since the window heard of it. So each press
/// has one, and the session knows whether it stops the sample.
#[gpui::test]
fn play_and_the_loop_go_by_the_mode_that_is_heard(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let zone = ZoneId::from_raw(2);
    let is_quiet = |stand: &Stand, cx: &VisualTestContext| {
        let notes = stand.read(cx, |panel, cx| {
            notes(&panel.family.as_ref().unwrap().1.read(cx).shown())
        });
        [AMP_ENV[3], GATE].map(|id| notes.get(&id).is_some_and(|note| note.quiet.is_some()))
    };
    for (set, heard) in [(ONE_SHOT, CLASSIC), (CLASSIC, ONE_SHOT)] {
        let loops = heard == CLASSIC;
        stand.set(cx, &[(MODE, set)]);
        hear_mode(&stand, heard, cx);
        assert_eq!(stand.panel_value(MODE, cx), set);
        assert_eq!(place(cx, "grip-60108").is_some(), loops);
        assert_eq!(place(cx, "find-loop").is_some(), loops);
        assert_eq!(is_quiet(&stand, cx), [!loops, loops]);

        let button = center(cx, "play-sample");
        stand.told();
        cx.simulate_mouse_down(button, MouseButton::Left, Modifiers::none());
        assert_eq!(stand.told(), [PanelEvent::Preview(zone, true)]);
        let_go(cx, button);
        assert_eq!(stand.told(), [PanelEvent::Preview(zone, false)]);

        // Nobody holds a sample that was chosen from the list.
        click(cx, "sample");
        paint(cx);
        click(cx, "option-1");
        let starts = PanelEvent::Preview(zone, true);
        assert_eq!(stand.told().contains(&starts), !loops);
    }
}

/// The waveform is that of the recording, and so is the name beside it.
#[gpui::test]
fn the_field_names_the_recording_that_is_open(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        for zone in [2, 3] {
            data.zones[zone].name = "Snare".into();
        }
        data.turns[0].name = "Snare Rim".into();
        data.turns[1].name = "Snare".into();
    });
    let said = |stand: &Stand, chosen, cx: &mut VisualTestContext| {
        let chosen = Some(chosen);
        stand.show(
            cx,
            Open {
                chosen,
                ..second(None)
            },
        );
        homes::said(cx)
    };
    let key = parts::notes::key_name(stand.data.zones[2].zone.root);
    let first = format!("Snare  {key}");
    assert!(said(&stand, 3, cx).contains(&first));
    let turn = said(&stand, 10, cx);
    assert!(turn.contains("Snare Rim") && !turn.contains(&first));
    assert!(said(&stand, 11, cx).contains(&first));
}

/// Slices that touch have one line in the list, whatever their names, and the field says the same.
#[gpui::test]
fn the_field_names_the_slices_as_the_list_does(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.change(cx, |data| {
        example::slices(data);
        data.zones[1].name = "Other Break".into();
    });
    stand.set(cx, &[(MODE, SLICE)]);
    stand.show(cx, example::open(2));
    let said = homes::said(cx);
    assert!(
        said.contains("Dusty Break 92") && !said.contains("Other Break"),
        "{said}"
    );
}

/// What a friend sets is not heard as long as a curve moves Mode, and then no number means
/// something else.
#[gpui::test]
fn a_trim_stays_in_the_hand_when_a_friend_sets_a_mode_that_is_not_heard(cx: &mut TestAppContext) {
    for (heard, is_kept) in [(CLASSIC, true), (ONE_SHOT, false)] {
        let (mut stand, cx) = Stand::new(cx, LARGE);
        stand.set(cx, &[(MODE, ONE_SHOT)]);
        hear_mode(&stand, heard, cx);
        let from = ends_tests::grip(cx, controls::END);
        let to = pull(cx, from, (-14., 0.));
        stand.told();
        stand.set(cx, &[(MODE, SLICE)]);
        let given_up = (!is_kept).then_some(PanelEvent::DropZones);
        assert_eq!(stand.told(), Vec::from_iter(given_up));
        let_go(cx, to);
        let told = stand.told();
        assert_eq!(
            matches!(told[..], [PanelEvent::Zone(..)]),
            is_kept,
            "{told:?}"
        );
    }
}

#[gpui::test]
fn without_a_sample_one_can_add_one(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        assert!(place(cx, "add-first-sample").is_none());
        stand.change(cx, |data| {
            data.zones.clear();
            data.turns.clear();
        });
        for name in ["play-sample", "sample", "find-loop", "knob-60104"] {
            assert!(place(cx, name).is_none(), "{name}");
        }
        stand.told();
        for name in ["add-sample", "add-first-sample"] {
            click(cx, name);
            assert_eq!(stand.told(), [PanelEvent::AddSamples(SLOT)], "{name}");
        }
        // The sound can be made before there is a sample.
        assert!(place(cx, format!("tab-{MODE}-1")).is_some());
        assert!(place(cx, format!("knob-{CUTOFF}")).is_some());
    }
}

#[gpui::test]
fn a_search_for_a_loop_says_how_far_it_is(cx: &mut TestAppContext) {
    let (stand, cx) = Stand::new(cx, LARGE);
    let event = PanelEvent::FindLoop(ZoneId::from_raw(2));
    stand.told();
    click(cx, "find-loop");
    assert_eq!(stand.told(), std::slice::from_ref(&event));
    let at = places(cx, &["find-loop"]);
    let running = Running {
        event: event.clone(),
        percent: 100,
    };
    let panels = stand.panels.clone();
    cx.update(|_, cx| panels.update(cx, |it, cx| it.set_running(SLOT, Some(running), cx)));
    paint(cx);
    assert_eq!(places(cx, &["find-loop"]), at);
    assert!(homes::said(cx).contains("100 %"));
    // The same again gives it up.
    click(cx, "find-loop");
    assert_eq!(stand.told(), [event]);
}

/// The presets cover the stage from here on, and do not hide what reaches out from under them.
#[gpui::test]
fn nothing_looks_out_from_under_the_presets(cx: &mut TestAppContext) {
    const EDGE: f32 = 446.;
    let mode = format!("tab-{MODE}-0");
    for layout in SIZES {
        for (is_empty, hits) in [
            (false, CLASSIC),
            (false, ONE_SHOT),
            (false, SLICE),
            (true, CLASSIC),
        ] {
            let (mut stand, cx) = Stand::new(cx, layout);
            stand.set(cx, &[(MODE, hits)]);
            if is_empty {
                stand.change(cx, |data| {
                    data.zones.clear();
                    data.turns.clear();
                });
            }
            let of_stage = [
                &*mode,
                "play-sample",
                "sample",
                "add-sample",
                "add-first-sample",
                "find-loop",
                "tab-60101-0",
                "tab-60101-2",
                "knob-60102",
                "tab-60103-0",
                "tab-60103-1",
                "knob-60104",
            ];
            assert!(places(cx, &of_stage)[0].is_some());
            click(cx, "preset-name");
            paint(cx);
            assert!(stand.read(cx, |panel, _| panel.is_browsing()));
            for (name, it) in of_stage.iter().zip(places(cx, &of_stage)) {
                let is_clear = it.is_none_or(|it| it.right() <= px(EDGE));
                assert!(is_clear, "{name} at {it:?}");
            }
            if !is_empty && hits == CLASSIC {
                let kept = places(cx, &["tab-60101-0", "knob-60102"]);
                assert!(
                    kept.iter().all(Option::is_some),
                    "the loop can still be set"
                );
            }
        }
        for look in zone_tests::looks() {
            let (mut stand, cx) = Stand::new(cx, layout);
            stand.change(cx, look.data.unwrap());
            stand.show(cx, look.open);
            let stage = ["mapping-layer-fade", "mapping-map", "add-sample"];
            let card = ["mapping-remove-zone", "add-turns", "knob-60124"];
            assert!(places(cx, &stage).iter().all(Option::is_some));
            click(cx, "preset-name");
            paint(cx);
            assert!(stand.read(cx, |panel, _| panel.is_browsing()));
            assert!(places(cx, &stage).iter().all(Option::is_none));
            assert!(places(cx, &card).iter().all(Option::is_some));
        }
    }
}

/// On a display that is not sharp, and on a sharp one.
#[gpui::test]
fn one_sees_what_somebody_else_holds(cx: &mut TestAppContext) {
    for (layout, scale) in SIZES
        .into_iter()
        .flat_map(|layout| [(layout, 1.), (layout, 2.)])
    {
        let (stand, cx) = Stand::new(cx, layout);
        let window = cx.update(|w, _| w.window_handle());
        cx.simulate_window_scale_factor_change(window, scale);
        let own = [LOOP, CROSSFADE, AFTER, REVERSE];
        let on_stage = [&own[..], &[MODE, LEVEL, TUNE, CUTOFF, AMP_HOLD]].concat();
        for id in on_stage {
            stand.give_to_anna(&[id], cx);
            assert!(place(cx, format!("hand-{id}")).is_some(), "{id}");
            assert!(homes::said(cx).contains("Anna"), "{id}");
        }
        // The grips of a picture have the color of the knob that they turn.
        for (part, grip, ids) in [
            (0, "filter-corner", &[CUTOFF, RESONANCE][..]),
            (1, "amp-2006", &[AMP_ENV[0]]),
            (1, "amp-2054", &[AMP_HOLD]),
            (1, "amp-2007", &[AMP_ENV[1], AMP_ENV[2]]),
            (1, "amp-2009", &[AMP_ENV[3]]),
        ] {
            stand.show(cx, second(Some(part)));
            for id in ids {
                stand.give_to_anna(&[*id], cx);
                assert!(
                    place(cx, format!("hand-on-{grip}")).is_some(),
                    "{grip} {id}"
                );
            }
            stand.give_to_anna(&[VOICES], cx);
            assert!(place(cx, format!("hand-on-{grip}")).is_none(), "{grip}");
        }
    }
}

/// How often a picture was made: those of the tiles come behind the others.
fn times_made(stand: &Stand, part: usize, cx: &VisualTestContext) -> usize {
    stand.read(cx, |panel, cx| {
        let (_, live) = panel.family.as_ref().unwrap();
        live.read(cx).kept.times_made(family::live::OF_TILES + part)
    })
}

#[gpui::test]
fn at_rest_nothing_is_drawn(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        let made =
            |stand: &Stand, cx: &VisualTestContext| [0, 1, 2, 3].map(|n| times_made(stand, n, cx));
        let before = made(&stand, cx);
        assert!(before.iter().all(|times| *times > 0), "{before:?}");
        // One number makes one picture new, and the test can see it.
        for (id, value, part) in [
            (CUTOFF, 700., 0),
            (AMP_HOLD, 300., 1),
            (DRIVE, 9., 2),
            (GLIDE, 80., 3),
        ] {
            let before = made(&stand, cx);
            stand.set(cx, &[(id, value)]);
            let mut wanted = before;
            wanted[part] += 1;
            assert_eq!(made(&stand, cx), wanted, "{id}");
        }
        let (before, drawn) = (made(&stand, cx), Rc::new(RefCell::new(0)));
        let count = drawn.clone();
        let live = stand.read(cx, |panel, _| panel.family.as_ref().unwrap().1.clone());
        cx.update(|_, cx| {
            cx.observe(&live, move |_, _| *count.borrow_mut() += 1)
                .detach()
        });
        let hear = |cx: &mut VisualTestContext| {
            let heard = stand.read(cx, |panel, cx| panel.parameters.read(cx).values().clone());
            (stand.panels).update(cx, |panels, cx| panels.hear(SLOT, &News::quiet(&heard), cx));
            cx.run_until_parked();
        };
        hear(cx);
        *drawn.borrow_mut() = 0;
        for _ in 0..10 {
            hear(cx);
        }
        assert_eq!((*drawn.borrow(), made(&stand, cx)), (0, before));
    }
}

/// A sample that plays once with these knobs, and what comes out of the left side.
fn rendered(wave: impl Fn(f64) -> f32, seconds: f64, knobs: &BTreeMap<u16, f64>) -> Vec<f32> {
    let rate = moss_project_session::SAMPLE_RATE;
    let frames = (seconds * rate) as usize;
    let data: Vec<f32> = (0..frames)
        .flat_map(|n| [wave(n as f64 / rate); 2])
        .collect();
    let zone = Zone::new(FileHash([9; 32]), frames as u64);
    played(zone, data, knobs)
}

/// The same for a part of a file, or backwards.
pub(super) fn played(zone: Zone, data: Vec<f32>, knobs: &BTreeMap<u16, f64>) -> Vec<f32> {
    played_as(Recording::new(ZoneId::from_raw(9), zone), data, knobs)
}

pub(super) fn played_as(sound: Recording, data: Vec<f32>, knobs: &BTreeMap<u16, f64>) -> Vec<f32> {
    let frames = (sound.zone.end - sound.zone.start) as usize;
    let knobs: Vec<_> = knobs.iter().map(|(id, value)| (*id, *value)).collect();
    let (mut player, _) = preview((sound, data.into()), &knobs);
    let transport = Transport {
        playing: false,
        bpm: 120.,
        position_beats: 0.,
        time_signature: (4, 4),
        bar_start_beats: 0.,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };
    let mut out = Vec::new();
    while out.len() < frames {
        let (mut left, mut right) = ([0.; 480], [0.; 480]);
        player.process(&transport, &[], Instant::now(), &mut left, &mut right);
        out.extend(left);
    }
    out
}

/// The numbers of a new Sampler with these.
pub(super) fn numbers(others: &[(u16, f64)]) -> BTreeMap<u16, f64> {
    let all = FACE.parameters().iter().map(|knob| (knob.id, knob.default));
    all.chain(others.iter().copied()).collect()
}

fn most(sound: &[f32]) -> f64 {
    sound.iter().fold(0_f32, |most, x| most.max(x.abs())).into()
}

#[test]
fn the_line_of_the_filter_is_what_it_does_to_a_tone() {
    for (pass, slope, cutoff, resonance) in [
        (0., 0., 900., 40.),
        (1., 0., 2000., 70.),
        (2., 1., 1500., 10.),
    ] {
        let knobs = |pass| {
            numbers(&[
                (FILTER, pass),
                (SLOPE, slope),
                (CUTOFF, cutoff),
                (RESONANCE, resonance),
                (ENV_DEPTH, 0.),
            ])
        };
        let size = (156., 68.);
        let line = Filter::of(&knobs(pass), size, true).line(0.);
        for tone in [220., 600., 1100., 2500., 6000.] {
            let wave = move |at: f64| (at * tone * std::f64::consts::TAU).sin() as f32 * 0.1;
            // Without the beginning, where the filter still moves.
            let loud = |pass| most(&rendered(wave, 0.3, &knobs(pass))[7_200..]);
            let heard = 20. * (loud(pass) / loud(FILTER_OFF)).log10();
            let x = 9. + 138. * (tone / 20_f64).ln() / (20_080_f64 / 20.).ln();
            let near = line
                .windows(2)
                .find(|ends| f64::from(ends[1].0) >= x)
                .unwrap();
            let drawn = near.map_place(x);
            // From 18 dB at 3 to -36 dB at 65.
            let at = 3. + 62. * (18. - heard.clamp(-36., 18.)) / 54.;
            assert!(
                (drawn - at).abs() < 0.8,
                "{pass} {tone} Hz: {drawn} and {at}"
            );
        }
    }
}

trait MapPlace {
    fn map_place(&self, x: f64) -> f64;
}

impl MapPlace for [(f32, f32)] {
    /// The height between two points of a line.
    fn map_place(&self, x: f64) -> f64 {
        let [from, to] = [self[0], self[1]].map(|(x, y)| (f64::from(x), f64::from(y)));
        from.1 + (to.1 - from.1) * (x - from.0) / (to.0 - from.0).max(1e-9)
    }
}

/// Each stage of the line against the same part of that stage in the sound.
#[test]
fn the_envelope_in_the_picture_is_the_one_that_sounds() {
    let knobs = numbers(&[
        (FILTER, FILTER_OFF),
        (AMP_ENV[0], 60.),
        (AMP_HOLD, 40.),
        (AMP_ENV[1], 200.),
        (AMP_ENV[2], 30.),
    ]);
    // So slow that it is the same all the time.
    let sound = rendered(|_| 0.5, 0.5, &knobs);
    let amp = Amp::of(&knobs, true, (506., 68.), true);
    let line = amp.line();
    let edges: Vec<_> = amp.edges().collect();
    let whole = most(&sound);
    let ends = [0., 60., 100., 300., 450.];
    for (stage, (from, to)) in edges.into_iter().take(4).enumerate() {
        for part in [0.1, 0.3, 0.5, 0.7, 0.9] {
            let at = ends[stage] + (ends[stage + 1] - ends[stage]) * part;
            let heard = f64::from(sound[(at * 48.) as usize]) / whole;
            let x = f64::from(from + (to - from) * part as f32);
            let near = line
                .windows(2)
                .find(|ends| f64::from(ends[1].0) >= x)
                .unwrap();
            let drawn = (58. - near.map_place(x)) / 48.;
            assert!(
                (drawn - heard).abs() < 0.03,
                "{stage} {part}: {drawn} and {heard}"
            );
        }
    }
}

#[gpui::test]
fn the_grips_of_a_picture_stay_under_the_hand(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (mut stand, cx) = Stand::new(cx, layout);
        stand.set(
            cx,
            &[
                (FILTER, 0.),
                (CUTOFF, 1200.),
                (RESONANCE, 70.),
                (AMP_ENV[2], 60.),
            ],
        );
        for (part, grip, by) in [
            (0, "filter-corner", (20., 0.)),
            (0, "filter-corner", (-25., 4.)),
            (1, "amp-2006", (40., 0.)),
            (1, "amp-2054", (33., 0.)),
            (1, "amp-2007", (-17., 6.)),
            (1, "amp-2009", (-12., 0.)),
        ] {
            stand.show(cx, second(Some(part)));
            let before = center(cx, grip);
            let at = pull(cx, before, by);
            let now = center(cx, grip);
            let off = now - at;
            assert!(
                off.x.abs() < px(0.6) && off.y.abs() < px(0.6),
                "{grip} {by:?}: {off:?}"
            );
            assert!((stand.panels).update(cx, |panels, cx| panels.escape(cx)));
            paint(cx);
            assert_eq!(center(cx, grip), before, "{grip}");
            let_go(cx, at);
        }
    }
}

/// A Hold of 0 ms has a grip of its own, and so has each other one.
#[gpui::test]
fn no_grip_lies_on_another_one(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LOW);
    stand.show(cx, second(Some(1)));
    for values in [[0.; 4], [0., 0., 0., 100.], [8000., 0., 0., 0.]] {
        let ids = [AMP_ENV[0], AMP_HOLD, AMP_ENV[1], AMP_ENV[2]];
        let values: Vec<_> = ids.into_iter().zip(values).collect();
        stand.set(cx, &values);
        let at = ["amp-2006", "amp-2054", "amp-2007", "amp-2009"].map(|grip| center(cx, grip));
        for pair in at.windows(2) {
            assert!(pair[1].x - pair[0].x >= px(24.), "{pair:?}");
        }
    }
}

#[gpui::test]
fn without_a_release_there_is_no_grip_for_it(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    stand.show(cx, second(Some(1)));
    let quiet = |stand: &Stand, id, cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            look::is_quiet(panel.parameters.read(cx), id)
        })
    };
    let line = |stand: &Stand, cx: &VisualTestContext| {
        stand.read(cx, |panel, cx| {
            let shown = panel.family.as_ref().unwrap().1.read(cx).shown();
            let own = shown.own::<live::Sounding>();
            let picture = family::live::Alive::part(own, &shown, 1, (0., 0., 506., 68.), true);
            let shapes = (picture.draw)(family::live::bounds(picture.at));
            (picture.of, format!("{shapes:?}"))
        })
    };
    let mut lines = [None, None];
    for (set, heard, gate, has_release) in [
        (CLASSIC, CLASSIC, 0., true),
        (ONE_SHOT, ONE_SHOT, 0., false),
        (SLICE, SLICE, 1., true),
        // A curve has moved Mode, and the notes end as one hears them.
        (ONE_SHOT, CLASSIC, 0., true),
        (CLASSIC, ONE_SHOT, 0., false),
    ] {
        stand.set(cx, &[(MODE, set), (GATE, gate)]);
        hear_mode(&stand, heard, cx);
        assert_eq!(
            place(cx, "amp-2009").is_some(),
            has_release,
            "{set} {heard}"
        );
        assert_eq!(quiet(&stand, AMP_ENV[3], cx), !has_release);
        assert_eq!(quiet(&stand, GATE, cx), heard == CLASSIC);
        let now = line(&stand, cx);
        let known = lines[usize::from(has_release)].get_or_insert_with(|| now.clone());
        assert_eq!(known.1, now.1, "{set} {heard}");
    }
    // The picture is made again when the line becomes another one.
    let [without, with] = lines.map(Option::unwrap);
    assert!(without.0 != with.0 && without.1 != with.1);
}

/// The window of a test has no font. So a Latin letter counts as 0.6 of the size, which is more
/// than most words need, and a Chinese one as all of it. The thin names of the small knobs need
/// less: "Release" has 0.53.
#[gpui::test]
fn the_words_fit_in_both_languages(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::sampler::tests::the_words_fit_in_both_languages";
    if !in_each_language(TEST, &["en", "zh-Hans"]) {
        return;
    }
    let width = |text: &str, latin: f32| {
        let wide = |letter| if letter < '\u{2e80}' { latin } else { 1. };
        text.chars().map(wide).sum::<f32>() * 11.
    };
    let mut tight = Vec::new();
    let mut fits = |what: String, needed: f32, room: Pixels| {
        if px(needed) > room {
            tight.push(format!("{what} needs {needed:.1} and has {room:?}"));
        }
    };
    for layout in SIZES {
        let (stand, cx) = Stand::new(cx, layout);
        let params = stand.read(cx, |panel, _| panel.parameters.clone());
        let size = if layout == LOW { "low" } else { "large" };
        for part in 0..4 {
            stand.show(cx, second(Some(part)));
            let of_part = match part {
                0 => &[ENV_DEPTH, KEY_TRACK, 2010, 2011, 2012, 2013][..],
                2 => &[DRIVE, SAMPLE_RATE, BITS],
                3 => &[GLIDE, BEND_RANGE, WHEEL_VIBRATO, VOICES],
                _ => &[
                    2001, 2002, 2005, 2006, 2007, 2008, 2009, AMP_HOLD, 2044, 2047,
                ],
            };
            for id in of_part {
                let knob = place(cx, format!("knob-{id}")).unwrap_or_else(|| panic!("{id}"));
                let name = place(cx, format!("name-{id}")).unwrap();
                // In a low row the words stand beside the ring.
                let room = match part != 1 && layout == LOW {
                    true => knob.right() - name.left(),
                    false => knob.size.width,
                };
                let says = match (layout == LOW, *id) {
                    (true, ENV_DEPTH) => t!("Depth"),
                    (true, KEY_TRACK) => t!("Track" as filter),
                    _ => cx.read(|cx| params.read(cx).name(*id)),
                };
                fits(format!("{size} {part}: {says}"), width(says, 0.55), room);
            }
        }
        // A row of buttons ends where the one below it does.
        for (part, last, below) in [
            (0, "tab-2000-3", "tab-2050-1"),
            (3, "tab-2041-2", "knob-2045"),
        ] {
            stand.show(cx, second(Some(part)));
            let [last, below] = [last, below].map(|key| place(cx, key).unwrap().right());
            assert_eq!(last, below, "{size} {part}");
        }
        stand.show(cx, second(None));
        for (key, name, around) in [
            ("tab-2040-0", t!("Classic"), 20.),
            ("tab-2040-1", t!("One Shot"), 20.),
            ("tab-2040-2", t!("Slice"), 20.),
            ("tab-60101-0", t!("Off"), 0.),
            ("find-loop", t!("Find Loop"), 0.),
        ] {
            let room = place(cx, key).unwrap().size.width;
            fits(format!("{size}: {name}"), width(name, 0.6) + around, room);
        }
        let field = place(cx, "knob-60102").unwrap().size.width;
        let needed = width(t!("Crossfade"), 0.6) + width("60.00 s", 0.6) + 16.;
        fits(format!("{size}: Crossfade"), needed, field);
        let both = place(cx, "tab-60103-1").unwrap().right();
        let both = both - place(cx, "tab-60103-0").unwrap().left();
        let words = [t!("Keep Looping"), t!("Play to End")];
        let needed = words.map(|name| width(name, 0.6) + 20.).iter().sum::<f32>() + 4.;
        fits(format!("{size}: After Release"), needed, both);
        stand.show(cx, example::mapped(2));
        let field = place(cx, "mapping-layer-fade").unwrap().size.width * 0.95;
        let mut measured = |text: &str, weight| {
            let mut font = widgets::font();
            font.weight = weight;
            let run = gpui::TextRun {
                len: text.len(),
                font,
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            cx.update(|w, _| {
                w.text_system()
                    .shape_line(text.to_owned().into(), px(11.), &[run], None)
                    .width
            })
        };
        let needed = measured(t!("Layer Fade"), gpui::FontWeight::NORMAL)
            + measured("40", gpui::FontWeight::SEMIBOLD)
            + px(10.);
        fits(format!("{size}: Layer Fade"), needed.into(), field);
        for look in zone_tests::looks() {
            let (mut stand, cx) = Stand::new(cx, layout);
            stand.change(cx, look.data.unwrap());
            stand.show(cx, look.open);
            for (key, name, sample, padding) in [
                ("knob-60118", t!("Root"), "C♯3", 16.),
                ("knob-60123", t!("Choke"), "127", 16.),
                ("knob-60119", t!("Low"), "C♯3", 16.),
                ("knob-60120", t!("High"), "C♯3", 16.),
                ("knob-60121", t!("Low"), "127", 16.),
                ("knob-60122", t!("High"), "127", 16.),
                ("knob-60124", t!("Gain"), "-96.0 dB", 10.),
                ("knob-60125", t!("Pan"), "-100 %", 10.),
                ("knob-60126", t!("Fine"), "-1200 ct", 10.),
                ("mapping-map", t!("Map"), "", 15.),
                ("add-turns", t!("Add"), "", 21.),
                ("knob-60104", t!("Reverse"), "", 0.),
                ("mapping-remove-zone", t!("Remove"), "", 0.),
            ] {
                let room = place(cx, key).unwrap().size.width * 0.95;
                let need = width(name, 0.6);
                let value = width(sample, 0.6);
                let wide = if matches!(key, "knob-60124" | "knob-60125" | "knob-60126") {
                    need.max(value)
                } else {
                    need + value
                };
                fits(format!("{size}: {name}"), wide + padding, room);
            }
        }
    }
    assert!(tight.is_empty(), "\n{}", tight.join("\n"));
}

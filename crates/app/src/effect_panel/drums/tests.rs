use super::live::Beat;
use super::shapes::{self, Outline, Plan, Strike};
use super::*;
use crate::effect_panel::family::ask_tests::Desk;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::family::stand::open_window;
use crate::effect_panel::tests::{center, name_in_focus};
use crate::presenters::effects::Effects;
use crate::presenters::support::Rig;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_model::{
    NewNote, SlotId, TICKS_PER_QUARTER, TICKS_PER_WHOLE, TrackKind, UndoScope,
};
use moss_project_session::{Instrument, SlotStatus};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub(super) const FACE: Face = Face::Instrument(Instrument::Drums);
pub(super) const SIZES: [Layout; 2] = [LARGE, LOW];
/// A pad without a body.
const CLOSED_HAT: usize = 4;

pub(super) fn open(
    cx: &mut TestAppContext,
    layout: Layout,
) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = open_window(cx, FACE, &DRUMS);
    // An open tile is there at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
    paint(cx);
    (panels, cx)
}

pub(super) fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
    cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
}

pub(super) fn show(cx: &mut VisualTestContext, panels: &Entity<Panels>, open: Open) {
    panel(cx, panels).update(cx, |panel, cx| panel.show(open, cx));
    paint(cx);
}

pub(super) fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

/// All that the window tells the song from now on.
pub(super) fn told(
    cx: &mut VisualTestContext,
    panels: &Entity<Panels>,
) -> Rc<RefCell<Vec<PanelEvent>>> {
    let told: Rc<RefCell<Vec<PanelEvent>>> = Rc::default();
    let keep = told.clone();
    cx.update(|_, cx| {
        cx.subscribe(panels, move |_, event: &PanelEvent, _| {
            keep.borrow_mut().push(event.clone());
        })
        .detach();
    });
    told
}

/// Each tile with each pad, the whole kit and the page Mix.
fn looks() -> Vec<Look> {
    let look = |page, part, chosen: usize| Look {
        open: Open {
            page,
            part,
            chosen: Some(chosen as u128),
        },
        ..Look::default()
    };
    let of_pads = (0..PADS.len()).flat_map(|pad| (0..3).map(move |part| (Some(part), pad)));
    let mut looks: Vec<_> = of_pads.map(|(part, pad)| look(0, part, pad)).collect();
    looks.extend([look(0, None, 0), look(0, Some(3), 0), look(MIX, None, 0)]);
    looks
}

#[gpui::test]
fn every_number_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::drums::tests::every_number_has_one_home";
    homes::every_number_has_one_home(TEST, FACE, &DRUMS, &looks(), cx);
}

#[gpui::test]
fn nothing_of_the_drums_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(FACE, &DRUMS, &looks(), cx);
}

#[gpui::test]
fn a_knob_without_use_says_so_and_still_turns(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let ids = knobs_of_pad(CLOSED_HAT);
        let body = ids[Of::Body as usize];
        let at = |part| Open {
            part: Some(part),
            chosen: Some(CLOSED_HAT as u128),
            ..Open::default()
        };
        show(cx, &panels, at(0));
        let view = panel(cx, &panels);
        let params = cx.read(|cx| view.read(cx).parameters.clone());
        let quiet = |cx: &VisualTestContext, of: Of| {
            cx.read(|cx| look::is_quiet(params.read(cx), ids[of as usize]))
        };
        assert!(quiet(cx, Of::Body) && quiet(cx, Of::Sweep));
        assert!(!quiet(cx, Of::Noise) && !quiet(cx, Of::Hold));
        let before = cx.read(|cx| params.read(cx).value(body));
        let ring = cx.debug_bounds(format!("knob-{body}").leak()).unwrap();
        let none = gpui::Modifiers::none();
        cx.simulate_mouse_down(ring.center(), MouseButton::Left, none);
        let up = ring.center() - point(px(0.), px(30.));
        cx.simulate_mouse_move(up, MouseButton::Left, none);
        cx.simulate_mouse_up(up, MouseButton::Left, none);
        assert!(cx.read(|cx| params.read(cx).value(body)) > before);
    }
}

#[gpui::test]
fn the_arrows_go_from_pad_to_pad_and_return_strikes_it(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let told = told(cx, &panels);
        let params = panel(cx, &panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        let mut passed = Vec::new();
        while passed.last().is_none_or(|name| name != "Kit") {
            assert!(passed.len() < 60, "Tab reaches {passed:?}");
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
            passed.push(name_in_focus(cx));
        }
        let now = |cx: &VisualTestContext| {
            let panel = panel(cx, &panels);
            cx.read(|cx| PADS[chosen(panel.read(cx).open)].1)
        };
        for (keys, name) in [
            ("right", "Snare"),
            ("down", "Snare"),
            ("up", "Pedal Hat"),
            ("up up up", "Ride"),
            ("right right right", "Shaker"),
            ("left left left left", "Crash"),
        ] {
            cx.simulate_keystrokes(keys);
            paint(cx);
            assert_eq!(now(cx), name, "after {keys}");
        }
        assert!(told.borrow().is_empty(), "the arrows make no sound");
        cx.simulate_keystrokes("enter");
        let crash = PADS[12].0;
        let expected = [
            PanelEvent::Play(7, crash, Some(USUAL_VELOCITY)),
            PanelEvent::Release(7, crash),
        ];
        assert_eq!(*told.borrow(), expected);
    }
}

/// All numbers of a new kit.
pub(super) fn new_kit() -> BTreeMap<u16, f64> {
    let all = FACE.parameters().iter();
    all.map(|knob| (knob.id, knob.default)).collect()
}

pub(super) fn set(
    cx: &mut VisualTestContext,
    panels: &Entity<Panels>,
    values: &BTreeMap<u16, f64>,
) {
    panels.update(cx, |panels, cx| panels.set_values(7, values, cx));
    // A picture while the job behind the window goes on.
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

pub(super) fn beat<R>(
    cx: &VisualTestContext,
    panels: &Entity<Panels>,
    read: impl FnOnce(&Beat) -> R,
) -> R {
    let panel = panel(cx, panels);
    cx.read(|cx| read(panel.read(cx).own::<Beat>(cx)))
}

#[test]
fn an_axis_is_the_first_of_which_a_hit_fills_at_most_four_fifths() {
    let ends = (1..200).map(|n| f64::from(n) * 0.04);
    let axes: Vec<_> = ends.clone().map(shapes::axis).collect();
    for (n, (end, axis)) in ends.zip(&axes).enumerate() {
        assert!(end <= axis * 0.8, "{end} s on {axis} s");
        let shorter = axes[..n].iter().rev().find(|it| *it < axis);
        assert!(shorter.is_none_or(|it| end > it * 0.8), "{end} s on {axis}");
        let ticks = shapes::ticks(*axis);
        assert_eq!((ticks[0], *ticks.last().unwrap()), (0., *axis));
    }
    assert_eq!(
        shapes::axis(60.),
        10.,
        "a longer one goes on behind the end"
    );
}

#[test]
fn a_layer_at_off_lets_the_others_close_up() {
    let kick = knobs_of_pad(0);
    let plan = |off: &[Of]| {
        let mut values = new_kit();
        values.extend(off.iter().map(|&of| (kick[of as usize], shapes::OFF)));
        let strike = Strike::new(shapes::numbers(&values, 0), 0);
        let room = live::room_gain(&values, 0) > 0.;
        Plan::new(&strike, 12., room, false)
    };
    let all = plan(&[]);
    let behind = |plan: &Plan| plan.behind.iter().map(|it| it.0).collect::<Vec<_>>();
    assert!(behind(&all) == [Of::Strike, Of::Noise]);
    assert!(all.pitch.is_some() && all.room.is_some());
    let top = |plan: &Plan| plan.front.0 - plan.front.1;

    let without = plan(&[Of::Strike]);
    assert!(behind(&without) == [Of::Noise]);
    assert!(without.behind[0].1 < all.behind[1].1, "Noise goes up");
    assert!(without.room < all.room && top(&without) < top(&all));

    let alone = plan(&[Of::Strike, Of::Noise]);
    assert!(alone.behind.is_empty() && alone.room < without.room);

    let silent = plan(&[Of::Strike, Of::Noise, Of::Body]);
    assert!(silent.pitch.is_none() && silent.behind.is_empty() && silent.room.is_none());
}

#[gpui::test]
fn every_layer_at_off_says_off(cx: &mut TestAppContext) {
    let ids = knobs_of_pad(0);
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let says_off = |cx: &mut VisualTestContext| cx.debug_bounds("strike-is-off").is_some();
        assert!(!says_off(cx));
        for off in [&[Of::Level][..], &[Of::Body, Of::Strike, Of::Noise]] {
            let mut values = new_kit();
            values.extend(off.iter().map(|&of| (ids[of as usize], shapes::OFF)));
            set(cx, &panels, &values);
            paint(cx);
            assert!(says_off(cx));
            assert!(cx.debug_bounds("strike-hold").is_some());
            assert!(cx.debug_bounds("strike-sweep").is_none());
            values.insert(ids[off[0] as usize], -20.);
            set(cx, &panels, &values);
            paint(cx);
            assert!(!says_off(cx));
        }
    }
}

#[gpui::test]
fn one_sees_which_number_somebody_else_holds(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let mut hidden = Vec::new();
        for knob in FACE.parameters() {
            let id = knob.id;
            let hands = [((7, id), "Anna".into())].into();
            panels.update(cx, |panels, cx| panels.set_hands(hands, cx));
            let place = (0..PADS.len()).find_map(|pad| {
                let of = knobs_of_pad(pad).iter().position(|it| *it == id)?;
                Some((pad, of))
            });
            let there = |cx: &mut VisualTestContext, key: String| {
                cx.debug_bounds(String::leak(key)).is_some()
            };
            let of_pad = place.map_or(0, |(pad, _)| pad);
            for page in [0, MIX] {
                // From another pad one sees at least which one it is on.
                if let Some((pad, _)) = place {
                    let chosen = Some(((pad + 1) % PADS.len()) as u128);
                    show(
                        cx,
                        &panels,
                        Open {
                            page,
                            chosen,
                            ..Open::default()
                        },
                    );
                    let dot = there(cx, format!("hand-on-pad-{pad}"));
                    // Where the number is seen, the name stands there.
                    assert_ne!(dot, there(cx, format!("hand-{id}")), "{id} on page {page}");
                    if pad == 0 && page == 0 {
                        assert!(
                            homes::said(cx).contains(t!("Somebody else is in there")),
                            "{id}"
                        );
                    }
                }
                let chosen = Some(of_pad as u128);
                show(
                    cx,
                    &panels,
                    Open {
                        page,
                        chosen,
                        ..Open::default()
                    },
                );
                assert!(!there(cx, format!("hand-on-pad-{of_pad}")));
                let seen = there(cx, format!("hand-{id}"));
                // The dot of a tile is drawn after that of the page Mix.
                let dot = cx.debug_bounds("hand-dot").map(|dot| dot.center());
                let part = (0..4).find(|part| {
                    let tile = cx.debug_bounds(parts::tiles::key_of(*part).leak()).unwrap();
                    dot.is_some_and(|dot| tile.contains(&dot))
                });
                assert!(seen || part.is_some(), "{id} on page {page}");
                if let Some(part) = part {
                    let open = Open {
                        page,
                        chosen,
                        part: Some(part),
                    };
                    show(cx, &panels, open);
                    assert!(there(cx, format!("hand-{id}")), "{id} in part {part}");
                    hidden.push(id);
                }
            }
        }
        // Those of the tiles, on both pages: 14 of each pad and 4 of the kit.
        assert_eq!(hidden.len(), 2 * (14 * PADS.len() + 4));
    }
}

/// What the device plays of a kit without its room and its effects, one pad after the other.
fn heard(values: &BTreeMap<u16, f64>, pads: &[usize]) -> Vec<Vec<f32>> {
    let mut rig = Rig::new("Anna");
    let slot = rig.edit(|e| {
        let track = e.add_track(TrackKind::Instrument, "Beat", None)?;
        let clip = e.add_midi_clip(track, 0, TICKS_PER_WHOLE, "Beat")?;
        let source = e.project().clip(clip).unwrap().source;
        let note = |(&pad, beat): (&usize, i64)| NewNote {
            start: beat * TICKS_PER_QUARTER,
            length: TICKS_PER_QUARTER / 4,
            key: PADS[pad].0,
            velocity: USUAL_VELOCITY,
            hold: Default::default(),
        };
        e.add_notes(source, &pads.iter().zip(0..).map(note).collect::<Vec<_>>())?;
        Ok(track)
    });
    let slot = rig
        .insert_instrument(slot.unwrap(), Instrument::Drums)
        .unwrap();
    let knobs: Vec<_> = values
        .iter()
        .map(|(id, value)| (*id, Some(*value)))
        .collect();
    rig.edit(|e| e.turn_knobs(slot, &knobs)).unwrap();
    rig.until("the drums run", |s| {
        s.slot_state(slot).status == SlotStatus::Ready
    });
    // What was changed fades in.
    rig.play_for(Duration::from_millis(200));
    rig.play_from(0);
    let sound = rig.play_for(Duration::from_millis(500 * pads.len() as u64 + 50));
    let left: Vec<_> = sound.iter().step_by(2).copied().collect();
    // Half a second at 120 BPM for each.
    left.chunks(24_000)
        .take(pads.len())
        .map(<[_]>::to_vec)
        .collect()
}

/// How far this part of a sound goes up or down, as a picture shows it.
fn height(sound: &[f32], from: usize, to: usize) -> f32 {
    let part = &sound[from.min(sound.len())..to.min(sound.len())];
    part.iter().fold(0_f32, |most, x| most.max(x.abs())).sqrt()
}

#[test]
fn what_is_drawn_is_what_the_device_plays() {
    let mut values = new_kit();
    for id in [VARY, GLUE, KIT_DRIVE, LO_FI] {
        values.insert(id, 0.);
    }
    values.insert(ROOM_LEVEL, shapes::OFF);
    let (kick, snare, clap, hat) = (0, 1, 3, CLOSED_HAT);
    let turn = |values: &mut BTreeMap<u16, f64>, pad: usize, of: Of, value: f64| {
        values.insert(knobs_of_pad(pad)[of as usize], value);
    };
    for pad in [kick, snare, clap, hat] {
        turn(&mut values, pad, Of::Pan, 0.);
    }
    turn(&mut values, kick, Of::Sweep, 12.);
    turn(&mut values, kick, Of::Hold, 40.);
    turn(&mut values, snare, Of::Decay, 60.);
    turn(&mut values, clap, Of::Attack, 20.);
    turn(&mut values, hat, Of::Filter, -40.);
    let pads = [kick, snare, clap, hat];
    for (pad, mut sound) in pads.into_iter().zip(heard(&values, &pads)) {
        let name = PADS[pad].1;
        sound.truncate(12_000);
        let most = sound.iter().fold(0_f32, |most, x| most.max(x.abs()));
        sound.iter_mut().for_each(|x| *x /= most);
        let shape = shapes::on_a_pad(&shapes::numbers(&values, pad), pad);
        let heights = shape.heights();
        let place = |n: usize| n * sound.len() / heights.len();
        for (n, &drawn) in heights.iter().enumerate() {
            let (from, to) = (place(n), place(n + 1));
            let what = format!("{name}, {} ms", from / 48);
            match shape {
                Outline::Line(_) => {
                    let of = |it: &f32| it.abs().sqrt().copysign(*it);
                    let near = sound[from.saturating_sub(9)..(to + 9).min(12_000)].iter();
                    let ends = near.fold([2_f32, -2.], |[low, high], it| {
                        [low.min(of(it)), high.max(of(it))]
                    });
                    let fits = (ends[0] - 0.02..=ends[1] + 0.02).contains(&drawn);
                    assert!(fits, "{what}: {drawn} is not in {ends:?}");
                }
                Outline::Band(_) => {
                    let least = height(&sound, from, to);
                    // Four waves of a snare.
                    let most = height(&sound, from.saturating_sub(1100), to + 1100);
                    let fits = (least - 0.12..=most + 0.02).contains(&drawn);
                    assert!(fits, "{what}: {drawn} is not in {least} to {most}");
                }
            }
        }
        assert_eq!(matches!(shape, Outline::Line(_)), pad == kick, "{name}");
    }
}

#[gpui::test]
fn a_pull_keeps_the_last_picture_and_never_queues(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    assert_eq!(beat(cx, &panels, Beat::strikes), 1);
    let id = knobs_of_pad(0)[Of::Decay as usize];
    let mut values = new_kit();
    for step in 1..=10 {
        values.insert(id, 100. + f64::from(step));
        set(cx, &panels, &values);
        let decay = beat(cx, &panels, |beat| {
            let strike = beat.strike.as_ref().expect("the last picture stays");
            strike.number(Of::Decay)
        });
        assert_eq!(decay, 100.);
    }
    cx.run_until_parked();
    let (strikes, decay) = beat(cx, &panels, |beat| {
        (
            beat.strikes(),
            beat.strike.as_ref().unwrap().number(Of::Decay),
        )
    });
    assert_eq!((strikes, decay), (3, 110.), "the first and the last step");
}

#[gpui::test]
fn only_what_has_changed_is_made_again(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let times = |cx: &VisualTestContext| beat(cx, &panels, |beat| beat.times);
    let mut expected = [1; PADS.len() + 1];
    assert_eq!(times(cx), expected);
    for _ in 0..3 {
        paint(cx);
    }
    assert_eq!(times(cx), expected, "at rest nothing is made");

    let chosen = Some(CLOSED_HAT as u128);
    let snare = Open {
        chosen,
        ..Open::default()
    };
    show(cx, &panels, snare);
    expected[PADS.len()] += 1;
    assert_eq!(times(cx), expected, "another pad has only another strike");

    // A level only draws the same waves higher or lower.
    let ids = knobs_of_pad(CLOSED_HAT);
    let mut values = new_kit();
    values.insert(ids[Of::Level as usize], -12.);
    set(cx, &panels, &values);
    cx.run_until_parked();
    assert_eq!(times(cx), expected);

    values.insert(ids[Of::Tone as usize], 80.);
    set(cx, &panels, &values);
    cx.run_until_parked();
    expected[CLOSED_HAT] += 1;
    expected[PADS.len()] += 1;
    assert_eq!(times(cx), expected);
}

/// A picture is made again only when its numbers change, so they have to have all that is in it.
#[gpui::test]
fn what_one_turns_is_drawn_again(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let panel = panel(cx, &panels);
    let start = new_kit();
    let mut draw = |values: &BTreeMap<u16, f64>| {
        set(cx, &panels, values);
        paint(cx);
        cx.read(|cx| {
            let panel = panel.read(cx);
            let (beat, shown) = (panel.own::<Beat>(cx), &panel.family.as_ref().unwrap().1);
            let shown = shown.read(cx).shown();
            let tile = |part| beat.part(&shown, part, (0., 0., 200., 40.), false);
            let pictures = beat.pictures(&shown, LARGE).into_iter();
            let drawn = pictures.chain((0..4).map(tile)).map(|picture| {
                let shapes = (picture.draw)(family::live::bounds(picture.at));
                (picture.of, format!("{shapes:?}"))
            });
            drawn.collect::<Vec<_>>()
        })
    };
    let all = Instrument::Drums.parameters().iter();
    let of_pad = knobs_of_pad(0);
    for p in all.filter(|p| p.id >= 2180 || of_pad.contains(&p.id)) {
        // Each time the same strike before it.
        let before = draw(&start);
        let far = if start[&p.id] < p.from_unit(0.6) {
            0.9
        } else {
            0.2
        };
        let mut turned = start.clone();
        turned.insert(p.id, p.from_unit(far));
        for (n, (old, new)) in before.iter().zip(draw(&turned)).enumerate() {
            let is_same = old.1 == new.1;
            assert!(is_same || old.0 != new.0, "{} and picture {n}", p.name);
        }
    }
}

pub(super) fn press(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    paint(cx);
}

pub(super) fn pull_to(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    paint(cx);
}

pub(super) fn let_go(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    paint(cx);
}

pub(super) fn value(cx: &VisualTestContext, panels: &Entity<Panels>, id: u16) -> f64 {
    let panel = panel(cx, panels);
    cx.read(|cx| panel.read(cx).parameters.read(cx).value(id))
}

fn scale(cx: &VisualTestContext, panels: &Entity<Panels>, name: &'static str) -> f32 {
    let panel = panel(cx, panels);
    cx.read(|cx| panel.read(cx).scale(name, cx))
}

/// The time below this place of the strike, as its axis says it.
fn time_at(cx: &VisualTestContext, panels: &Entity<Panels>, x: Pixels, layout: Layout) -> f64 {
    let window = cx.read(|cx| panels.read(cx).get(7).unwrap().origin.unwrap());
    let (left, ..) = live::strike_at(layout);
    let way = f32::from(x - window.x) - left - live::LEFT;
    f64::from(way / live::WIDE * scale(cx, panels, live::TIME))
}

#[gpui::test]
fn the_grip_stays_under_the_hand(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let kick = knobs_of_pad(0);
        for (key, of, places) in [
            ("strike-hold", Of::Hold, [30., 60., 5., 90., 20.]),
            ("strike-decay", Of::Decay, [-60., 40., -110., 12., 25.]),
            ("strike-sweep", Of::Sweep, [-4., 2., -7., 5., -2.]),
        ] {
            let id = kick[of as usize];
            let from = center(cx, key);
            press(cx, from);
            for place in places {
                let to = from
                    + match of {
                        Of::Sweep => point(px(0.), px(place)),
                        _ => point(px(place), px(0.)),
                    };
                pull_to(cx, to);
                // With the wave of this number there, too.
                let way = center(cx, key) - to;
                assert!(way.magnitude() < 1., "{key} at {place} is {way:?} away");
                if of == Of::Hold {
                    let expected = time_at(cx, &panels, to.x, layout) * 1000.;
                    let hold = value(cx, &panels, id);
                    assert!((hold - expected).abs() < 0.6, "{hold} for {expected} ms");
                }
            }
            let_go(cx, from);
        }
    }
}

#[gpui::test]
fn decay_and_hold_stand_where_one_hears_them(cx: &mut TestAppContext) {
    let (panels, cx) = open(cx, LARGE);
    let ids = knobs_of_pad(0);
    let mut values = new_kit();
    for id in [VARY, GLUE, KIT_DRIVE, LO_FI] {
        values.insert(id, 0.);
    }
    for (of, value) in [
        (Of::Strike, shapes::OFF),
        (Of::Noise, shapes::OFF),
        (Of::Pan, 0.),
        (Of::Decay, 50.),
        (Of::Hold, 60.),
    ] {
        values.insert(ids[of as usize], value);
    }
    values.insert(ROOM_LEVEL, shapes::OFF);
    set(cx, &panels, &values);
    paint(cx);
    let sound = heard(&values, &[0]).remove(0);
    let most = height(&sound, 0, sound.len());
    let seconds = |cx: &mut VisualTestContext, key| {
        let at = center(cx, key).x;
        time_at(cx, &panels, at, LARGE)
    };
    // 60 dB is a thousandth, and heights are roots.
    let end = sound
        .iter()
        .rposition(|x| x.abs().sqrt() > most * 1e-3_f32.sqrt());
    let (end, grip) = (end.unwrap() as f64 / 48_000., seconds(cx, "strike-decay"));
    assert!(
        (end - grip).abs() < 0.006,
        "it ends at {end} and not {grip}"
    );
    // Until there it does not get softer.
    let hold = seconds(cx, "strike-hold");
    assert!((hold - 0.06).abs() < 0.001, "{hold}");
    let of = |from: f64, to: f64| height(&sound, (from * 48e3) as usize, (to * 48e3) as usize);
    let (first, last) = (of(0.01, 0.035), of(hold - 0.025, hold));
    assert!(last > first * 0.95, "{first} to {last}");
    assert!(of(hold + 0.08, hold + 0.105) < last * 0.7);
}

/// Each can be taken at its whole place, also where the two are close to each other.
#[gpui::test]
fn the_grips_of_hold_and_decay_never_cover_each_other(cx: &mut TestAppContext) {
    const CLAP: usize = 2;
    let (panels, cx) = open(cx, LARGE);
    let chosen = Some(CLAP as u128);
    let clap = Open {
        chosen,
        ..Open::default()
    };
    show(cx, &panels, clap);
    let ids = knobs_of_pad(CLAP);
    let mut values = new_kit();
    values.insert(ids[Of::Decay as usize], 10.);
    let mut is_close = false;
    for step in 0..12 {
        values.insert(ids[Of::Hold as usize], 7.3 * f64::from(step));
        set(cx, &panels, &values);
        paint(cx);
        let grips = ["strike-hold", "strike-decay"].map(|key| cx.debug_bounds(key));
        let [hold, decay] = grips.map(|grip| grip.expect("both grips"));
        let apart = f32::from(decay.center().x - hold.center().x);
        is_close |= (24. ..25.).contains(&apart);
        let is_free = decay.left() >= hold.right() || decay.bottom() <= hold.top();
        assert!(is_free, "{apart} apart: {hold:?}, {decay:?}");
    }
    assert!(is_close, "no step where they almost touch");
}

#[gpui::test]
fn the_axis_waits_for_the_hand(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let id = knobs_of_pad(0)[Of::Decay as usize];
        let from = center(cx, "strike-decay");
        assert_eq!(scale(cx, &panels, live::TIME), 0.8);
        press(cx, from);
        for way in [60., 120., 180.] {
            pull_to(cx, from + point(px(way), px(0.)));
            assert_eq!(scale(cx, &panels, live::TIME), 0.8);
        }
        let decay = value(cx, &panels, id);
        assert!(decay > 150., "{decay}: the hand can go past the end");
        let_go(cx, from + point(px(180.), px(0.)));
        assert_eq!(value(cx, &panels, id), decay);
        assert_eq!(scale(cx, &panels, live::TIME), 1.5);
        let end = beat(cx, &panels, |beat| beat.strike.as_ref().unwrap().end());
        let x = center(cx, "strike-decay").x;
        let grip = time_at(cx, &panels, x, layout);
        assert!((grip - end).abs() < 0.004, "{grip} and {end}");
    }
}

/// The window in front of a real session.
pub(super) struct Stand {
    pub desk: Desk,
    pub slot: SlotId,
    pub panels: Entity<Panels>,
    events: Rc<RefCell<Vec<PanelEvent>>>,
}

struct Root(Entity<Panels>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

impl Stand {
    pub fn new(cx: &mut TestAppContext, layout: Layout) -> (Self, &mut VisualTestContext) {
        let (mut desk, slot) = Desk::with(Instrument::Drums, cx);
        desk.run();
        cx.update(|cx| library::install(&desk.rig.profile, cx));
        desk.open(slot, &DRUMS, cx);
        let panels = desk.effects.panels.clone();
        let (_, cx) = cx.add_window_view(|_, _| Root(panels.clone()));
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
        let events = told(cx, &panels);
        let mut stand = Self {
            desk,
            slot,
            panels,
            events,
        };
        stand.settle(cx);
        (stand, cx)
    }

    /// The song takes what the window says, and the window shows what the song has then. Returns
    /// what it has said.
    pub fn settle(&mut self, cx: &mut VisualTestContext) -> Vec<PanelEvent> {
        paint(cx);
        let told = self.events.take();
        for event in &told {
            Effects::event(&mut self.desk.rig, event).unwrap();
        }
        cx.update(|_, cx| self.desk.effects.frame(&self.desk.rig, cx));
        paint(cx);
        told
    }

    pub fn steps(&self) -> usize {
        self.desk.rig.editor().history_len()
    }

    pub fn knob(&self, id: u16) -> f64 {
        self.desk.rig.knob(self.slot, id).unwrap()
    }

    fn strike<R>(&self, cx: &VisualTestContext, read: impl FnOnce(&Strike) -> R) -> R {
        cx.read(|cx| {
            let panels = self.panels.read(cx);
            let panel = panels.get(self.slot.raw()).unwrap().panel.read(cx);
            read(panel.own::<Beat>(cx).strike.as_ref().unwrap())
        })
    }
}

#[gpui::test]
fn a_pull_is_one_step_to_undo_and_escape_gives_the_pad_back(cx: &mut TestAppContext) {
    let (mut stand, cx) = Stand::new(cx, LARGE);
    let ids = knobs_of_pad(0);
    for (key, of, way) in [
        ("strike-decay".into(), Of::Decay, point(px(-60.), px(0.))),
        ("strike-hold".into(), Of::Hold, point(px(50.), px(0.))),
        ("strike-sweep".into(), Of::Sweep, point(px(0.), px(-5.))),
        (layer(0, Of::Noise), Of::Noise, point(px(0.), px(20.))),
    ] {
        let id = ids[of as usize];
        let (before, steps) = (stand.knob(id), stand.steps());
        let drawn = stand.strike(cx, |strike| strike.numbers.clone());
        for is_kept in [false, true] {
            let from = center(cx, String::leak(key.clone()));
            press(cx, from);
            for part in [0.3, 0.7, 1.] {
                pull_to(cx, from + way * part);
                stand.settle(cx);
                assert_ne!(stand.knob(id), before, "{key} is heard in the hand");
            }
            assert!(stand.strike(cx, |strike| strike.numbers != drawn), "{key}");
            assert_eq!(stand.steps(), steps);
            if !is_kept {
                assert!(cx.update(|_, cx| stand.panels.update(cx, |p, cx| p.escape(cx))));
            }
            let_go(cx, from + way);
            stand.settle(cx);
            let is_there = stand.strike(cx, |strike| strike.numbers == drawn);
            assert_eq!((stand.knob(id) != before, !is_there), (is_kept, is_kept));
            assert_eq!(stand.steps(), steps + usize::from(is_kept), "{key}");
        }
        stand.desk.rig.undo(UndoScope::Everything).unwrap();
        stand.settle(cx);
        assert_eq!(stand.knob(id), before);
        assert!(stand.strike(cx, |strike| strike.numbers == drawn), "{key}");
    }
}

pub(super) fn layer(pad: usize, of: Of) -> String {
    format!("layer-{}", knobs_of_pad(pad)[of as usize])
}

#[gpui::test]
fn the_name_of_a_layer_pulls_its_level_down_to_off(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        for of in [Of::Strike, Of::Noise, Of::Room, Of::Body] {
            let key: &str = String::leak(layer(0, of));
            let id = knobs_of_pad(0)[of as usize];
            let from = center(cx, key);
            let before = value(cx, &panels, id);
            press(cx, from);
            pull_to(cx, from + point(px(0.), px(16.)));
            // A tenth of the way that a knob has from one end to the other.
            let range = FACE.parameter(id).unwrap();
            let way = range.to_unit(before) - range.to_unit(value(cx, &panels, id));
            assert!((way - 0.1).abs() < 0.02, "{key}: {way}");
            pull_to(cx, from + point(px(0.), px(200.)));
            let least = if of == Of::Room { 0. } else { shapes::OFF };
            assert_eq!(value(cx, &panels, id), least);
            assert!(cx.debug_bounds(key).is_some(), "{key} is in the hand");
            let_go(cx, from);
            assert!(cx.debug_bounds(key).is_none(), "{key} has nothing to show");
        }
        let layers = beat(cx, &panels, |beat| {
            beat.strike.as_ref().unwrap().layers.len()
        });
        assert_eq!(layers, 0);
    }
}

fn mixer(chosen: u128) -> Open {
    Open {
        page: MIX,
        chosen: Some(chosen),
        ..Open::default()
    }
}

#[gpui::test]
fn a_bar_and_its_knob_are_one_number(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        show(cx, &panels, mixer(1));
        let all = [("level", Of::Level), ("pan", Of::Pan), ("room", Of::Room)];
        for ((key, of), (_, _, wide)) in all.into_iter().zip(mix::bars(layout)) {
            let [id, of_kick] = [1, 0].map(|pad| knobs_of_pad(pad)[of as usize]);
            let unit = |cx: &VisualTestContext| {
                let knob = FACE.parameter(id).unwrap();
                knob.to_unit(value(cx, &panels, id)) as f32
            };
            let (before, kick) = (unit(cx), value(cx, &panels, of_kick));
            let from = center(cx, String::leak(format!("mix-{key}-1")));
            press(cx, from);
            pull_to(cx, from + point(px(-9.), px(0.)));
            let_go(cx, from + point(px(-9.), px(0.)));
            // The end of the bar has gone as far as the hand.
            let way = (before - unit(cx)) * wide;
            assert!((way - 9.).abs() < 0.6, "{key}: {way} points");
            assert_eq!(value(cx, &panels, of_kick), kick, "{key} of the Kick");
            // The knob in the card below turns it, too. That of Room stands in a tile.
            if of != Of::Room {
                let after = unit(cx);
                let knob = center(cx, String::leak(format!("knob-{id}")));
                press(cx, knob);
                pull_to(cx, knob - point(px(0.), px(12.)));
                let_go(cx, knob - point(px(0.), px(12.)));
                assert!(unit(cx) > after, "{key}");
            }
            let bars = panel(cx, &panels);
            let bars = cx.read(|cx| {
                let (_, live) = bars.read(cx).family.as_ref().unwrap();
                let live = live.read(cx);
                let beat = Beat::default();
                let bars = mix::Bars::of(&beat, 1, &live.shown(), layout);
                bars.values().collect::<Vec<_>>()
            });
            let n = [Of::Level, Of::Pan, Of::Room]
                .iter()
                .position(|it| *it == of);
            assert_eq!(bars[n.unwrap()] as f32, unit(cx), "{key} is drawn");
        }
    }
}

#[gpui::test]
fn escape_goes_back_to_the_pads(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        show(cx, &panels, mixer(5));
        assert!(panels.update(cx, |panels, cx| panels.escape(cx)));
        paint(cx);
        let open = panel(cx, &panels);
        let open = cx.read(|cx| open.read(cx).open);
        assert_eq!((open.page, open.chosen), (0, Some(5)));
        assert!(cx.debug_bounds("strike-decay").is_some());
    }
}

#[gpui::test]
fn tab_stops_once_at_the_pads_in_mix(cx: &mut TestAppContext) {
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let params = panel(cx, &panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        show(cx, &panels, mixer(1));
        let mut names: Vec<String> = Vec::new();
        for _ in 0..60 {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            paint(cx);
            names.push(name_in_focus(cx));
        }
        let first = names.iter().position(|name| name == "Kit").unwrap();
        let round = &names[first..];
        let next = round.iter().skip(1).position(|name| name == "Kit");
        let round = &round[..=next.expect("Tab comes back")];
        assert!(round.len() < 25, "{round:?}");
        // They stand in the card, once.
        for name in ["Level", "Pan"] {
            let count = round.iter().filter(|it| *it == name).count();
            assert_eq!(count, 1, "{name} in {round:?}");
        }
    }
}

#[gpui::test]
fn no_two_controls_overlap(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::drums::tests::no_two_controls_overlap";
    crate::ui_tests::automation::in_each_language(TEST, &["zh-Hans"]);
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        for part in [None, Some(0), Some(1), Some(2), Some(3)] {
            show(
                cx,
                &panels,
                Open {
                    part,
                    ..Open::default()
                },
            );
            let window = cx.debug_bounds("effect-7").unwrap();
            let mut names = [
                "effect-power",
                "effect-close",
                "preset-name",
                "preset-previous",
                "preset-next",
                "part-close",
                "View-0",
                "View-1",
            ]
            .map(String::from)
            .to_vec();
            names.extend((0..4).map(|part| format!("part-{part}")));
            names.extend((0..PADS.len()).map(name_of_pad));
            let pad = knobs_of_pad(0);
            let choke = pad[Of::Choke as usize];
            let items = Instrument::Drums.parameter(choke).unwrap().items().unwrap();
            names.extend((0..items.len()).map(|item| format!("tab-{choke}-{item}")));
            let knobs = pad.into_iter().chain([
                VARY, ROOM_DECAY, ROOM_LEVEL, ROOM_GATE, GLUE, KIT_DRIVE, LO_FI, KIT_LEVEL,
            ]);
            names.extend(knobs.map(|id| format!("knob-{id}")));
            let controls: Vec<_> = names
                .into_iter()
                .filter_map(|name| Some((cx.debug_bounds(name.clone().leak())?, name)))
                .collect();
            assert!(controls.len() > 25, "{layout:?} {part:?}");
            for (n, (one, name)) in controls.iter().enumerate() {
                assert!(
                    window.contains(&one.origin) && window.contains(&one.bottom_right()),
                    "{name} leaves the window"
                );
                for (other, other_name) in &controls[n + 1..] {
                    let both = one.intersect(other).size;
                    assert!(
                        both.width < px(0.5) || both.height < px(0.5),
                        "{name} and {other_name} at {layout:?} with {part:?}"
                    );
                }
            }
        }
    }
}

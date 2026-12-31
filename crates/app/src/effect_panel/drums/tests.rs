use super::live::Beat;
use super::shapes::{self, Outline, Plan, Strike};
use super::*;
use crate::effect_panel::family::example::tests::open_example;
use crate::effect_panel::family::homes::{self, Look};
use crate::effect_panel::tests::{center, name_in_focus};
use crate::presenters::support::Rig;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use moss_project_model::{NewNote, TICKS_PER_QUARTER, TICKS_PER_WHOLE, TrackKind};
use moss_project_session::{Instrument, SlotStatus};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const FACE: Face = Face::Instrument(Instrument::Drums);
const SIZES: [Layout; 2] = [LARGE, LOW];
/// A pad without a body.
const CLOSED_HAT: usize = 4;

fn open(cx: &mut TestAppContext, layout: Layout) -> (Entity<Panels>, &mut VisualTestContext) {
    let (panels, cx) = open_example(cx, FACE, &DRUMS);
    // An open tile is there at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
    paint(cx);
    (panels, cx)
}

fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
    cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
}

fn show(cx: &mut VisualTestContext, panels: &Entity<Panels>, open: Open) {
    panel(cx, panels).update(cx, |panel, cx| panel.show(open, cx));
    paint(cx);
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

/// All that the window tells the song from now on.
fn told(cx: &mut VisualTestContext, panels: &Entity<Panels>) -> Rc<RefCell<Vec<PanelEvent>>> {
    let told: Rc<RefCell<Vec<PanelEvent>>> = Rc::default();
    let keep = told.clone();
    let panel = panel(cx, panels);
    cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, event: &PanelEvent, _| {
            keep.borrow_mut().push(event.clone());
        })
        .detach();
    });
    told
}

#[gpui::test]
fn every_number_has_one_home(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::drums::tests::every_number_has_one_home";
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
    homes::every_number_has_one_home(TEST, FACE, &DRUMS, &looks, cx);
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
fn new_kit() -> BTreeMap<u16, f64> {
    let all = FACE.parameters().iter();
    all.map(|knob| (knob.id, knob.default)).collect()
}

fn set(cx: &mut VisualTestContext, panels: &Entity<Panels>, values: &BTreeMap<u16, f64>) {
    panels.update(cx, |panels, cx| panels.set_values(7, values, cx));
    // A picture while the job behind the window goes on.
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn beat<R>(cx: &VisualTestContext, panels: &Entity<Panels>, read: impl FnOnce(&Beat) -> R) -> R {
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

#[gpui::test]
fn the_grips_of_the_strike_turn_their_knobs(cx: &mut TestAppContext) {
    let none = Modifiers::none();
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let params = panel(cx, &panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        for (key, of, (x, y)) in [
            ("strike-sweep", Of::Sweep, (0., -4.)),
            ("strike-hold", Of::Hold, (60., 0.)),
            ("strike-decay", Of::Decay, (40., 0.)),
        ] {
            let id = knobs_of_pad(0)[of as usize];
            let before = cx.read(|cx| params.read(cx).value(id));
            let from = center(cx, key);
            let to = from + point(px(x), px(y));
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            let value = cx.read(|cx| params.read(cx).value(id));
            assert!(value > before, "{key}: {before} to {value}");
            // The grip is under the hand.
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let way = center(cx, key) - to;
            // The end of the new wave follows Decay only nearly.
            assert!(way.magnitude() < 3., "{key} is {way:?} from the hand");
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            paint(cx);
        }
    }
}

#[gpui::test]
fn a_bar_of_the_mixer_turns_the_number_of_its_own_pad(cx: &mut TestAppContext) {
    let none = Modifiers::none();
    for layout in SIZES {
        let (panels, cx) = open(cx, layout);
        let mix = Open {
            page: MIX,
            ..Open::default()
        };
        show(cx, &panels, mix);
        let params = panel(cx, &panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        let value = |cx: &VisualTestContext, pad, of| {
            let id = knobs_of_pad(pad)[of as usize];
            cx.read(|cx| params.read(cx).value(id))
        };
        for (key, of) in [("level", Of::Level), ("pan", Of::Pan), ("room", Of::Room)] {
            let before = [1, 0].map(|pad| value(cx, pad, of));
            let name = String::leak(format!("mix-{key}-1"));
            let from = center(cx, name);
            let to = from + point(px(-9.), px(0.));
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            paint(cx);
            assert!(value(cx, 1, of) < before[0], "{name}");
            assert_eq!(value(cx, 0, of), before[1], "the Kick keeps its {name}");
        }
    }
}

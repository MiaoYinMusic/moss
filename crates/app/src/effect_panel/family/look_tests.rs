//! Exercise names, fields, notices and grips in the example windows, in both languages.

use super::*;
use crate::effect_panel::tests::{center, name_in_focus};
use crate::ui_tests::automation::in_each_language;
use crate::widgets::parameters::name_of;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use parts::look::{Ring, Slot, Way, grip_at, line_grip, named_knob_row};
use pull::Pull;
use tests::drag;

const LANGUAGES: &[&str] = &["en", "zh-Hans"];

fn compressor(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let device = Face::Fx(Effect::Compressor);
    example::tests::open_example(cx, device, &example::dynamics::DYNAMICS)
}

fn parameters(view: &Entity<Panels>, cx: &mut VisualTestContext) -> Entity<Parameters> {
    cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        panel.parameters.clone()
    })
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn choose(params: &Entity<Parameters>, id: u16, item: usize, cx: &mut VisualTestContext) {
    params.update(cx, |params, cx| params.choose(id, item, cx));
    paint(cx);
}

#[gpui::test]
fn a_short_name_is_drawn_and_the_whole_one_is_said(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::look_tests::a_short_name_is_drawn_and_the_whole_one_is_said";
    if !in_each_language(TEST, LANGUAGES) {
        return;
    }
    let (view, cx) = compressor(cx);
    let params = parameters(&view, cx);
    let whole = name_of(cx.read(|cx| params.read(cx).parameter(12)));
    assert_eq!(whole, t!("Detector Low Cut"));
    let short = cx.debug_bounds("name-12").unwrap().size.width;
    let width = |text: &str, cx: &mut VisualTestContext| {
        let run = gpui::TextRun {
            len: text.len(),
            font: crate::widgets::font(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shape = |w: &mut Window, _: &mut App| {
            let system = w.text_system();
            system
                .shape_line(text.to_owned().into(), px(11.), &[run], None)
                .width
        };
        cx.update(shape)
    };
    assert_eq!(short.ceil(), width(t!("Low Cut"), cx).ceil());
    assert!(short < width(whole, cx));
    while cx.update(|w, cx| params.read(cx).focused(w)) != Some(12) {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
    }
    assert_eq!(name_in_focus(cx), whole);
    // Half of a field has its own name as well, and the first half none.
    assert!(cx.debug_bounds("name-25").is_some());
    assert!(cx.debug_bounds("name-24").is_none());
}

#[gpui::test]
fn a_field_at_off_shows_no_number(cx: &mut TestAppContext) {
    const TEST: &str = "effect_panel::family::look_tests::a_field_at_off_shows_no_number";
    if !in_each_language(TEST, LANGUAGES) {
        return;
    }
    let (view, cx) = compressor(cx);
    let params = parameters(&view, cx);
    let whole = cx.debug_bounds("knob-21").unwrap();
    assert!(cx.debug_bounds("knob-22").is_none());

    choose(&params, 21, 1, cx);
    let list = cx.debug_bounds("knob-21").unwrap();
    let number = cx.debug_bounds("knob-22").unwrap();
    assert_eq!(list.left(), whole.left());
    assert!(list.right() < number.left());
    assert_eq!(number.right(), whole.right());
    // The number keeps what it had, and all of the field opens the list again.
    drag(cx, "knob-22", point(px(0.), px(-20.)));
    paint(cx);
    let turned = cx.read(|cx| params.read(cx).value(22));
    assert!(turned > 100.);
    choose(&params, 21, 0, cx);
    assert_eq!(cx.debug_bounds("knob-21"), Some(whole));
    assert!(cx.debug_bounds("knob-22").is_none());
    assert_eq!(cx.read(|cx| params.read(cx).value(22)), turned);
    for x in [whole.left() + px(3.), whole.right() - px(3.)] {
        cx.simulate_click(point(x, whole.center().y), Modifiers::none());
        paint(cx);
        let options = cx.debug_bounds("options").unwrap();
        assert_eq!(options.bottom(), whole.top() - px(4.));
        cx.simulate_click(whole.origin - point(px(0.), px(200.)), Modifiers::none());
        paint(cx);
        assert!(cx.debug_bounds("options").is_none());
    }
}

#[gpui::test]
fn the_cross_of_a_notice_ends_it_with_mouse_and_keys(cx: &mut TestAppContext) {
    const TEST: &str =
        "effect_panel::family::look_tests::the_cross_of_a_notice_ends_it_with_mouse_and_keys";
    if !in_each_language(TEST, LANGUAGES) {
        return;
    }
    let (view, cx) = compressor(cx);
    let params = parameters(&view, cx);
    let heard = |cx: &mut VisualTestContext| {
        let monitors = cx.read(|cx| [23, 28].map(|id| params.read(cx).value(id)));
        (monitors, cx.debug_bounds("monitor-notice").is_some())
    };
    assert_eq!(heard(cx), ([0., 0.], false));

    // The mouse, on the cross at its right end.
    for id in ["knob-23", "knob-28"] {
        let at = center(cx, id);
        cx.simulate_click(at, Modifiers::none());
        paint(cx);
    }
    assert_eq!(heard(cx), ([1., 1.], true));
    let notice = cx.debug_bounds("monitor-notice").unwrap();
    let stage = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(notice.size.height, px(24.));
    assert_eq!(notice.right(), stage.left() + px(796.));
    let next = cx.debug_bounds("preset-next").unwrap();
    assert!(next.right() < notice.left());
    let cross = point(notice.right() - px(17.), notice.center().y);
    cx.simulate_click(cross, Modifiers::none());
    paint(cx);
    assert_eq!(heard(cx), ([0., 0.], false));

    // The keys: it is the first stop behind the presets.
    let at = center(cx, "knob-23");
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
    cx.update(|w, cx| w.blur(cx));
    let mut before = String::new();
    loop {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
        let name = name_in_focus(cx);
        if name == "Everyone hears the detector" {
            break;
        }
        before = name;
    }
    assert_eq!(before, t!("Next Preset"));
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(heard(cx), ([0., 0.], false));
    // It is gone, so the keys are again where Tab came from.
    assert!(!cx.update(|w, cx| params.read(cx).has_focus(w)));
}

#[gpui::test]
fn a_line_is_a_grip_along_its_whole_width(cx: &mut TestAppContext) {
    let (view, cx) = compressor(cx);
    let params = parameters(&view, cx);
    let line = cx.debug_bounds("compressor-threshold").unwrap();
    // The history and the 11 points at each side of the bars.
    assert_eq!(line.size, size(px(796. - 212. + 22.), px(15.)));
    let threshold = |cx: &mut VisualTestContext| cx.read(|cx| params.read(cx).value(0));
    let left = MouseButton::Left;
    let none = Modifiers::none();
    let middle = line.center().y;
    let places = [
        (line.left() + px(2.), middle, true),
        (line.center().x, middle - px(6.), true),
        (line.right() - px(2.), middle + px(6.), true),
        (line.center().x, middle - px(8.), false),
        (line.center().x, middle + px(8.), false),
    ];
    for (x, y, is_on_it) in places {
        let before = threshold(cx);
        let at = point(x, y);
        cx.simulate_mouse_down(at, left, none);
        cx.simulate_mouse_move(at + point(px(0.), px(10.)), left, none);
        let is_pulled = threshold(cx) < before;
        params.update(cx, |params, cx| params.escape(cx));
        cx.simulate_mouse_up(at, left, none);
        paint(cx);
        assert_eq!(is_pulled, is_on_it, "at {at:?}");
        assert_eq!(threshold(cx), before);
    }
}

/// GPUI rounds the place of each element in the one around it, and a line of a picture is rounded by
/// [`drawing::straight`]. A grip is 5 thick, so both have one pixel in the middle.
#[gpui::test]
fn a_grip_lies_in_the_middle_of_its_line_without_retina(cx: &mut TestAppContext) {
    const COUNT: usize = 20;
    fn at(n: usize) -> Pos {
        point(px(40. + 30. * n as f32), px(20. + 0.07 * n as f32))
    }
    static GRIPS: Family = Family {
        stage: |panel, _, cx| {
            let params = panel.parameters.read(cx);
            let grips = (0..COUNT).map(|n| {
                let pull = Pull::new(format!("grip-{n}"), None, Some((0, 10.)));
                match n % 2 {
                    0 => grip_at(params, at(n), Way::Up, pull),
                    _ => line_grip(
                        params,
                        at(n) - point(px(8.), px(0.)),
                        16.,
                        at(n),
                        Way::Up,
                        pull,
                    ),
                }
            });
            let stage = area(0., 100., 700., 60.).debug_selector(|| "grips".into());
            div().child(stage.children(grips))
        },
        ..preview::EMPTY
    };
    let (_, cx) = example::tests::open_example(cx, Face::Fx(Effect::Gain), &GRIPS);
    let window = cx.window_handle();
    cx.simulate_window_scale_factor_change(window, 1.);
    paint(cx);
    let corner = cx.debug_bounds("grips").unwrap().origin;
    let quads = cx.update(|w, _| w.painted_quads());
    for n in 0..COUNT {
        let at = corner + at(n);
        let ends = [at, at + point(px(9.), px(0.))];
        let line = drawing::made_for(1., || drawing::straight(&ends, 1.2, gpui::white()));
        let line = drawing::places(&line.unwrap());
        let line = [
            line.iter().map(|at| at.y).min(),
            line.iter().map(|at| at.y).max(),
        ];
        let bar = quads.iter().map(|quad| quad.bounds.map(|edge| px(edge.0)));
        let bar = bar.filter(|bar| bar.size == size(px(16.), px(5.)));
        let bar = bar.min_by_key(|bar| (bar.center().x - at.x).abs()).unwrap();
        assert!((bar.center().x - at.x).abs() <= px(1.), "{n} has no bar");
        let inside = [bar.top() + px(2.), bar.bottom() - px(2.)];
        assert_eq!(line, inside.map(Some), "{n} at {at:?}");
    }
}

#[gpui::test]
fn a_second_value_stands_behind_the_first_and_is_said(cx: &mut TestAppContext) {
    let reverb = Face::Fx(Effect::Reverb);
    let (_, cx) = example::tests::open_example(cx, reverb, &example::REVERB);
    let knob = cx.debug_bounds("knob-3").unwrap();
    let also = cx.debug_bounds("also-3").unwrap();
    assert!(also.left() > knob.center().x - px(20.));
    assert!(also.bottom() <= knob.bottom());
    cx.simulate_accessibility_activation();
    let tree = cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    });
    assert!(tree.contains("24 ms 8 m"), "{tree}");
}

#[gpui::test]
fn a_named_row_keeps_its_first_80_points_for_the_name(cx: &mut TestAppContext) {
    let drums = Face::Instrument(Instrument::Drums);
    static ROW: Family = Family {
        cards: |panel, layout, cx| {
            let knobs = [2100, 2101, 2102, 2103, 2104].map(|id| Slot::new(id, Ring::Small));
            let params = panel.parameters.read(cx);
            div().child(named_knob_row(
                layout.knobs(),
                n!("Kick"),
                params,
                true,
                knobs,
            ))
        },
        ..preview::EMPTY
    };
    let (_, cx) = example::tests::open_example(cx, drums, &ROW);
    let panel = cx.debug_bounds("effect-7").unwrap();
    let knobs = [2100, 2101, 2102, 2103, 2104]
        .map(|id| cx.debug_bounds(format!("knob-{id}").leak()).unwrap());
    // The card begins at 12 and is 876 wide.
    assert_eq!(knobs[0].left() - panel.left(), px(92.));
    for knob in knobs {
        assert!((knob.size.width - px(796. / 5.)).abs() < px(1.));
    }
}

#[gpui::test]
fn words_behind_the_name_of_the_strip_give_way_and_move_the_window(cx: &mut TestAppContext) {
    let reverb = Face::Fx(Effect::Reverb);
    let (view, cx) = example::tests::open_example(cx, reverb, &example::REVERB);
    assert!(cx.debug_bounds("title-aside").is_none());
    let mut data = {
        let sound = Sound {
            device: Some(reverb),
            ..Sound::default()
        };
        preview::data(reverb, 7, sound)
    };
    data.fitted = vec![(10, Some(0.))];
    view.update(cx, |panels, cx| panels.set_data(vec![data.clone()], cx));
    paint(cx);
    let track = cx.debug_bounds("title-track").unwrap();
    let aside = cx.debug_bounds("title-aside").unwrap();
    assert_eq!(aside.left() - track.right(), px(12.));

    let window = cx.debug_bounds("effect-7").unwrap();
    let way = point(px(-30.), px(0.));
    let at = point(aside.left() + px(40.), aside.center().y);
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(at + way, MouseButton::Left, none);
    cx.simulate_mouse_up(at + way, MouseButton::Left, none);
    paint(cx);
    let moved = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(moved.origin, window.origin + way);

    data.track = "Ben’s double, second verse, take three, wider than in the chorus, but only \
                  in the last bars of the song"
        .into();
    view.update(cx, |panels, cx| panels.set_data(vec![data], cx));
    paint(cx);
    let track = cx.debug_bounds("title-track").unwrap();
    let close = cx.debug_bounds("effect-close").unwrap();
    assert!(track.right() <= close.left());
    let aside = cx.debug_bounds("title-aside").unwrap();
    assert!(aside.size.width < px(1.), "{aside:?}");
}

#[gpui::test]
fn a_round_grip_turns_its_number(cx: &mut TestAppContext) {
    let gain = Face::Fx(Effect::Gain);
    let (view, cx) = example::tests::open_example(cx, gain, &preview::NARROW);
    let params = parameters(&view, cx);
    let grip = cx.debug_bounds("gain-width").unwrap();
    assert_eq!(grip.size, size(px(25.), px(25.)));
    let before = cx.read(|cx| params.read(cx).value(2));
    drag(cx, "gain-width", point(px(0.), px(-10.)));
    paint(cx);
    assert!(cx.read(|cx| params.read(cx).value(2)) > before);
    let moved = cx.debug_bounds("gain-width").unwrap();
    assert!((moved.top() - grip.top() + px(10.)).abs() < px(0.5));
}

#[gpui::test]
fn a_device_that_is_off_says_of_nobody_that_they_hear_something_else(cx: &mut TestAppContext) {
    const LISTEN: u16 = 23;
    const DELTA: u16 = 28;
    for (effect, id) in [
        (Effect::Compressor, LISTEN),
        (Effect::Compressor, DELTA),
        (Effect::Limiter, DELTA),
        (Effect::Gate, LISTEN),
    ] {
        let device = Face::Fx(effect);
        let family = Family::of(device).unwrap();
        let (_, cx) = example::tests::open_example(cx, device, family);
        let gold = |cx: &mut VisualTestContext| {
            paint(cx);
            let gold = gpui::Background::from(gpui::Hsla::from(gpui::rgb(0xedc456)));
            let quads = cx.update(|w, _| w.painted_quads());
            let is_there = quads.iter().any(|quad| quad.background == gold);
            (is_there, cx.debug_bounds("monitor-notice").is_some())
        };
        let press = |cx: &mut VisualTestContext, button| {
            let at = center(cx, button);
            cx.simulate_click(at, Modifiers::none());
        };
        assert_eq!(gold(cx), (false, false), "{effect:?}");
        press(cx, format!("knob-{id}").leak());
        assert_eq!(gold(cx), (true, true), "{effect:?}");
        press(cx, "effect-power");
        assert_eq!(gold(cx), (false, false), "{effect:?} is off");
        press(cx, "effect-power");
        assert_eq!(gold(cx), (true, true), "{effect:?} is on again");
    }
}

/// The power button, tabs and switches are all on the same green while it is on.
#[gpui::test]
fn no_button_is_green_while_the_device_is_off(cx: &mut TestAppContext) {
    for device in [
        Face::Fx(Effect::Delay),
        Face::Fx(Effect::Reverb),
        Face::Fx(Effect::Compressor),
        Face::Fx(Effect::Limiter),
        Face::Fx(Effect::Gate),
        Face::Fx(Effect::Gain),
        Face::Fx(Effect::Eq),
        Face::Instrument(Instrument::Drums),
        Face::Midi(MidiEffect::Arpeggiator),
        Face::Midi(MidiEffect::Chord),
        Face::Midi(MidiEffect::Transposer),
        Face::Midi(MidiEffect::Velocity),
        Face::Midi(MidiEffect::NoteRepeater),
        Face::Midi(MidiEffect::Randomizer),
    ] {
        let family = Family::of(device).unwrap();
        let (panels, cx) = example::tests::open_example(cx, device, family);
        let green = |cx: &mut VisualTestContext| {
            paint(cx);
            let lit = gpui::Background::from(gpui::Hsla::from(gpui::rgb(0x3c5130)));
            let quads = cx.update(|w, _| w.painted_quads());
            quads.iter().filter(|quad| quad.background == lit).count()
        };
        assert!(green(cx) > 1, "{device:?} has a lit button");
        let power = center(cx, "effect-power");
        cx.simulate_click(power, Modifiers::none());
        assert_eq!(green(cx), 0, "{device:?} at once");
        // Then the song says the same.
        panels.update(cx, |panels, cx| {
            let sound = Sound {
                device: Some(device),
                ..Sound::default()
            };
            let mut data = preview::data(device, 7, sound);
            data.bypassed = true;
            panels.set_data(vec![data], cx);
        });
        assert_eq!(green(cx), 0, "{device:?}");
    }
}

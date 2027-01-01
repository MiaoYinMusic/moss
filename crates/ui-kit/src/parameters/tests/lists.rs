//! Lists and fields that open beside something, and what a window does to its numbers without a knob.
use super::*;
use gpui::SharedString;
use moss_sound_kit::{list, switch};

const TABLE: &[Parameter] = &[
    list(1, "Type", &["Bell", "Low Shelf", "Notch"], 8, 1.),
    range(2, "Mix", Percent, 0., 50., 100., 50.),
    switch(3, "On", false),
    // The lengths of a Reverb's Pre-Delay: the last one has no dot.
    list(
        4,
        "Note",
        &[
            "1/64 T", "1/64", "1/64 D", "1/32 T", "1/32", "1/32 D", "1/16 T", "1/16", "1/16 D",
            "1/8 T", "1/8", "1/8 D", "1/4 T", "1/4",
        ],
        14,
        7.,
    ),
];
const EXTENT: gpui::Size<Pixels> = size(px(400.), px(300.));

/// A field for the list of the parameter 1, and one for a list of 40 lines of its own.
struct Fields {
    params: Entity<Parameters>,
    at: Pos,
    chosen: Rc<Cell<usize>>,
}

impl Render for Fields {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.params.read(cx);
        let field = area(f32::from(self.at.x), f32::from(self.at.y), 80., 24.);
        let field = field.child(p.knob(div().size_full().children(p.place(1)), 1));
        let note = area(100., 100., 80., 24.);
        let note = note.child(p.knob(div().size_full().children(p.place(4)), 4));
        let own = area(20., 0., 80., 24.).id("scale");
        let own = own.debug_selector(|| "scale".into());
        let (chosen, params) = (self.chosen.clone(), self.params.downgrade());
        let own = p.stop_list(own, "scale", cx, move |_| {
            let (kept, params) = (chosen.clone(), params.clone());
            List {
                items: (0..40)
                    .map(|n| SharedString::from(format!("{n} dB")))
                    .collect(),
                chosen: Some(chosen.get()),
                lines: Lines::Names,
                choose: Rc::new(move |item, cx| {
                    // The owner can look at the parameters here.
                    assert!(!params.upgrade().unwrap().read(cx).has_menu());
                    kept.set(item);
                }),
            }
        });
        let body = div().relative().size_full().child(field).child(own);
        let body = body.child(note);
        // Not at the corner of the main window.
        area(30., 40., 400., 300.).child(p.panel(body, EXTENT))
    }
}

fn open(cx: &mut TestAppContext, at: Pos) -> (Entity<Fields>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let params = cx.new(|cx| {
            let mut p = Parameters::new(TABLE, None, cx);
            p.say_places();
            p
        });
        cx.observe(&params, |_, _, cx| cx.notify()).detach();
        Fields {
            params,
            at,
            chosen: Rc::new(Cell::new(30)),
        }
    });
    cx.simulate_resize(size(px(500.), px(400.)));
    paint(cx);
    (view, cx)
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let at = center(cx, id);
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
}

fn press(cx: &mut VisualTestContext, view: &Entity<Fields>, key: &'static str) {
    let event = KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    let params = cx.read(|cx| view.read(cx).params.clone());
    params.update(cx, |p, cx| assert!(p.menu_key(&event, cx)));
    paint(cx);
}

#[gpui::test]
fn a_list_opens_below_its_field_or_above_it_and_stays_in_the_panel(cx: &mut TestAppContext) {
    // Three rows of 26 and twice 5.
    let height = px(88.);
    for (x, y) in [
        (100., 60.),
        (0., 60.),
        (320., 60.),
        (100., 200.),
        (320., 270.),
    ] {
        let (_, cx) = open(cx, point(px(x), px(y)));
        click(cx, "knob-1");
        let field = cx.debug_bounds("knob-1").unwrap();
        let list = cx.debug_bounds("options").unwrap();
        assert_eq!(list.size.height, height);
        if y + 24. + 4. + 88. + 6. <= 300. {
            assert_eq!(list.top(), field.bottom() + px(4.), "{x} {y}");
        } else {
            assert_eq!(list.bottom(), field.top() - px(4.), "{x} {y}");
        }
        let panel = Bounds::new(point(px(30.), px(40.)), EXTENT);
        assert!(list.left() >= panel.left() + px(6.), "{x} {y}");
        assert!(list.right() <= panel.right() - px(6.), "{x} {y}");
        assert!(list.size.width >= field.size.width);
        if x == 100. {
            assert_eq!(list.left(), field.left());
        }
        let line = cx.debug_bounds("option-1").unwrap();
        assert_eq!(line.size.height, px(26.));
        assert_eq!(line.top(), list.top() + px(5. + 26.));
    }
}

#[gpui::test]
fn a_list_at_its_field_has_one_column_for_the_pointer_and_the_keys(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let value = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).params.read(cx).value(1));
    click(cx, "knob-1");
    click(cx, "option-2");
    assert_eq!(value(cx), 2.);
    assert!(cx.debug_bounds("options").is_none());
    click(cx, "knob-1");
    press(cx, &view, "up");
    press(cx, &view, "left");
    press(cx, &view, "enter");
    assert_eq!(value(cx), 1.);
}

#[gpui::test]
fn a_list_that_is_no_parameter_scrolls_to_its_choice_and_gives_the_number(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let chosen = cx.read(|cx| view.read(cx).chosen.clone());
    let params = cx.read(|cx| view.read(cx).params.clone());
    let mut events = cx.events::<Edit, _>(&params);
    // As a hand does, and as Return does at the field.
    for way in ["click", "return"] {
        chosen.set(30);
        if way == "click" {
            click(cx, "scale");
        } else {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            cx.simulate_keystrokes("enter");
            paint(cx);
        }
        // The list is there after the first picture has told its height.
        paint(cx);
        let list = cx.debug_bounds("options").expect(way);
        assert!(list.size.height <= px(320.));
        assert!(list.bottom() <= px(40. + 300. - 6.), "{list:?}");
        let line = cx.debug_bounds("option-30").unwrap();
        assert!(list.contains(&line.center()), "{way}: {line:?} in {list:?}");
        press(cx, &view, "down");
        press(cx, &view, "enter");
        assert_eq!(chosen.get(), 31, "{way}");
    }
    assert!(events.try_recv().is_err(), "nothing of it is in the song");
}

/// The room for a sign and the 8 points behind it.
const SIGNED: Pixels = px(26. + 8.);

#[gpui::test]
fn a_sign_stands_in_each_row(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let params = cx.read(|cx| view.read(cx).params.clone());
    click(cx, "knob-1");
    let plain = cx.debug_bounds("options").unwrap();
    press(cx, &view, "escape");

    let sign = |item: usize| {
        let sign = div().w(px(26.)).h(px(16.));
        sign.debug_selector(move || format!("sign-{item}"))
    };
    let note = Note {
        lines: Lines::Signs(Rc::new(sign)),
        ..Note::default()
    };
    let is_new = params.update(cx, |p, _| {
        assert!(p.sign(1).is_none());
        let is_new = p.set_notes([(1, note.clone())].into());
        assert!(!p.set_notes([(1, note)].into()), "and then it rests");
        is_new
    });
    assert!(is_new, "a field can show it");
    assert!(cx.read(|cx| params.read(cx).sign(1)).is_some());
    params.update(cx, |_, cx| cx.notify());
    paint(cx);
    click(cx, "knob-1");
    let list = cx.debug_bounds("options").unwrap();
    assert_eq!(list.origin, plain.origin);
    assert_eq!(list.size.height, plain.size.height);
    // The longest name, two margins, the check and the sign with its gap.
    assert!(list.size.width >= plain.size.width);
    for item in 0..3 {
        let line = cx.debug_bounds(format!("option-{item}").leak()).unwrap();
        let sign = cx.debug_bounds(format!("sign-{item}").leak()).unwrap();
        assert_eq!(sign.left(), line.left() + px(8.));
        assert_eq!(sign.center().y, line.center().y);
        assert_eq!(sign.size, size(px(26.), px(16.)));
        assert!(line.right() - sign.left() >= SIGNED + px(8. + 12. + 8.));
    }
    click(cx, "sign-2");
    cx.read(|cx| assert_eq!(params.read(cx).value(1), 2.));
}

/// The list of note lengths as a grid with T, plain and D.
fn open_grid(cx: &mut TestAppContext) -> (Entity<Fields>, &mut VisualTestContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let note = Note {
        lines: Lines::Grid(3),
        ..Note::default()
    };
    let params = cx.read(|cx| view.read(cx).params.clone());
    params.update(cx, |p, _| p.set_notes([(4, note)].into()));
    click(cx, "knob-4");
    (view, cx)
}

#[gpui::test]
fn the_arrows_go_through_the_grid_of_notes(cx: &mut TestAppContext) {
    let (view, cx) = open_grid(cx);
    let note = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).params.read(cx).value(4));
    assert_eq!(note(cx), 7.);
    let marked = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let choices = view.read(cx).params.read(cx).choices.as_ref();
            choices.unwrap().keys.marked().unwrap()
        })
    };
    for (key, expected) in [
        ("up", 6),
        ("up", 6), // The column ends here.
        ("left", 3),
        ("down", 4),
        ("down", 5),
        ("down", 5),
        ("right", 8),
        ("right", 11),
        ("right", 11), // 1/4 has no dot.
        ("up", 10),
        ("right", 13),
        ("down", 13),
        ("right", 13),
        ("up", 12),
        ("left", 9),
        ("left", 6),
        ("left", 3),
        ("left", 0),
        ("left", 0),
        ("down", 1),
    ] {
        press(cx, &view, key);
        assert_eq!(marked(cx), expected, "{key}");
    }
    assert_eq!(note(cx), 7.);
    press(cx, &view, "enter");
    assert_eq!(note(cx), 1.);
    assert!(cx.debug_bounds("options").is_none());
}

#[gpui::test]
fn a_grid_of_notes_has_a_cell_for_each_under_its_field(cx: &mut TestAppContext) {
    let (view, cx) = open_grid(cx);
    let field = cx.debug_bounds("knob-4").unwrap();
    let grid = cx.debug_bounds("options").unwrap();
    // Five columns of 58 and three rows of 26, 3 between them and 5 around them.
    assert_eq!(grid.size, size(px(312.), px(94.)));
    assert_eq!(grid.top(), field.bottom() + px(4.));
    // It would reach over the right edge of the panel at the left end of its field.
    assert_eq!(grid.right(), px(30. + 400. - 6.));
    for item in 0..14 {
        let cell = cx.debug_bounds(format!("option-{item}").leak()).unwrap();
        let (column, row) = ((item / 3) as f32, (item % 3) as f32);
        let corner = point(px(5. + 61. * column), px(5. + 29. * row));
        assert_eq!(cell.origin, grid.origin + corner, "{item}");
        assert_eq!(cell.size, size(px(58.), px(26.)));
    }
    click(cx, "option-10");
    cx.read(|cx| assert_eq!(view.read(cx).params.read(cx).value(4), 10.));
    assert!(cx.debug_bounds("options").is_none());
}

#[gpui::test]
fn a_list_of_its_own_gives_back_its_choice_and_the_keys_return(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let chosen = cx.read(|cx| view.read(cx).chosen.clone());
    let params = cx.read(|cx| view.read(cx).params.clone());
    let at_field = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            let params = params.read(cx);
            // The only stop that is no parameter.
            params.has_focus(w) && params.focused(w).is_none()
        })
    };
    cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
    while !at_field(cx) {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
    }
    for (key, expected) in [("up", 29), ("down", 30), ("down", 31)] {
        cx.simulate_keystrokes("enter");
        paint(cx);
        assert!(cx.debug_bounds("options").is_some());
        press(cx, &view, key);
        press(cx, &view, "enter");
        assert_eq!(chosen.get(), expected);
        assert!(cx.debug_bounds("options").is_none());
        assert!(at_field(cx), "the next Return opens it again");
    }
    cx.simulate_keystrokes("enter");
    paint(cx);
    press(cx, &view, "up");
    press(cx, &view, "escape");
    assert_eq!(chosen.get(), 31);
    assert!(at_field(cx));

    click(cx, "scale");
    // The list is there after the first picture has told its height.
    paint(cx);
    let list = cx.debug_bounds("options").unwrap();
    let beside = cx.debug_bounds("option-30").unwrap();
    assert!(list.contains(&beside.center()));
    click(cx, "option-30");
    assert_eq!(chosen.get(), 30);
    assert!(cx.debug_bounds("options").is_none());
}

#[gpui::test]
fn a_window_turns_several_numbers_in_one_step_but_not_what_a_hand_holds(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, point(px(100.), px(60.)));
    let params = cx.read(|cx| view.read(cx).params.clone());
    let mut events = cx.events::<Edit, _>(&params);
    params.update(cx, |p, cx| {
        p.set(vec![(1, 2.), (2, 180.), (3, 0.)], cx);
        p.set(vec![(1, 2.)], cx);
    });
    let step = Edit::Turn {
        values: vec![(1, 2.), (2, 100.)],
        finished: true,
    };
    assert_eq!(events.try_recv().unwrap(), step);
    assert!(events.try_recv().is_err());

    cx.update(|w, cx| {
        params.update(cx, |p, cx| {
            p.type_value(2, w, cx);
            p.set(vec![(2, 0.), (3, 1.)], cx);
        });
    });
    assert_eq!(events.try_recv().unwrap(), turn(3, 1., true));
    let key = |p: &mut Parameters, press, w: &mut Window, cx: &mut Context<Parameters>| {
        p.apply(1, press, Pos::default(), w, cx);
        p.value(1)
    };
    let fine = false;
    let back = Press::Step {
        across: -1,
        up: 0,
        fine,
    };
    cx.update(|w, cx| {
        params.update(cx, |p, cx| {
            assert_eq!(key(p, back, w, cx), 1.);
            assert_eq!(key(p, Press::End(1), w, cx), 2.);
            assert_eq!(key(p, Press::Usual, w, cx), 1.);
        });
    });
}

/// Something that turns the parameter 2, in a window that shows no field for it.
struct Grip(Entity<Parameters>, Pos);

impl Render for Grip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.read(cx);
        let at = self.1 - point(px(12.), px(12.));
        let grip = area(f32::from(at.x), f32::from(at.y), 24., 24.);
        let grip = grip.child(p.knob(div().size_full(), 2));
        area(30., 40., 400., 300.).child(p.panel(div().relative().size_full().child(grip), EXTENT))
    }
}

#[gpui::test]
fn a_number_is_typed_below_its_grip_or_above_it_and_in_the_panel(cx: &mut TestAppContext) {
    for (x, y) in [
        (200., 100.),
        (12., 100.),
        (388., 100.),
        (200., 260.),
        (388., 288.),
    ] {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let params = cx.new(|cx| Parameters::new(TABLE, None, cx));
            cx.observe(&params, |_, _, cx| cx.notify()).detach();
            Grip(params, point(px(x), px(y)))
        });
        cx.simulate_resize(size(px(500.), px(400.)));
        paint(cx);
        double(cx, "knob-2");
        paint(cx);
        let grip = cx.debug_bounds("knob-2").unwrap();
        let field = cx.debug_bounds("field-2").unwrap();
        if y < 250. {
            assert_eq!(field.top(), grip.bottom() + px(4.), "{x} {y}");
        } else {
            assert_eq!(field.bottom(), grip.top() - px(4.), "{x} {y}");
        }
        let panel = Bounds::new(point(px(30.), px(40.)), EXTENT);
        assert!(panel.contains(&field.origin) && panel.contains(&field.bottom_right()));
        assert!(field.left() < grip.right() && grip.left() < field.right());
    }
}

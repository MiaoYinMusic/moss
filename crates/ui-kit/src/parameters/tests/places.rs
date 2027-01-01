//! A number that is a place in a file, whose picture can move below the hand.
use super::*;

const PLACES: &[Parameter] = &[
    range(1, "Start", Seconds, 0., 600., 86_400., 2.),
    range(2, "End", Seconds, 0., 600., 86_400., 4.),
];

/// A second is ten points wide.
struct Grip {
    first: Rc<Cell<f64>>,
}

impl Handle for Grip {
    fn key(&self) -> String {
        "grip".into()
    }
    fn ids(&self) -> &[u16] {
        &[1]
    }
    fn drag(&self) -> Box<Movement> {
        let first = self.first.clone();
        Box::new(move |_, _, way, _| vec![(1, first.get() + 2. + f64::from(way.x / px(10.)))])
    }
    fn other_drag(&self) -> Option<Box<Movement>> {
        Some(Box::new(|_, _, way, _| {
            let way = f64::from(way.x / px(10.));
            vec![(1, 2. + way), (2, 4. + way)]
        }))
    }
}

struct Picture(Entity<Parameters>, Rc<Cell<f64>>);

impl Render for Picture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.read(cx);
        let first = self.1.clone();
        let grip = p.handle(div().size(px(20.)), Grip { first });
        let knob = p.knob(div().size(px(20.)), 2);
        let both = div().flex().child(grip).child(knob);
        p.panel(both, size(px(400.), px(100.)))
    }
}

fn picture(cx: &mut TestAppContext) -> (Entity<Parameters>, Rc<Cell<f64>>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let p = cx.new(|cx| Parameters::new(PLACES, None, cx));
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        Picture(p, Rc::default())
    });
    let (p, first) = cx.read(|cx| (view.read(cx).0.clone(), view.read(cx).1.clone()));
    let step = OwnStep {
        plain: 0.5,
        fine: 0.01,
    };
    let note = Note {
        step: Some(step),
        usual: Some(7.),
        ..Note::default()
    };
    p.update(cx, |p, _| p.set_notes([(2, note)].into()));
    (p, first, cx)
}

#[gpui::test]
fn a_hand_that_rests_goes_on_while_the_picture_moves_below_it(cx: &mut TestAppContext) {
    let (p, first, cx) = picture(cx);
    let mut events = cx.events::<Edit, _>(&p);
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let at = center(cx, "grip");
    cx.simulate_mouse_down(at, left, none);
    first.set(1.);
    p.update(cx, |p, cx| p.ask_grip(cx));
    assert_eq!(events.try_recv().unwrap(), turn(1, 3., false));
    first.set(2.);
    p.update(cx, |p, cx| p.ask_grip(cx));
    assert_eq!(events.try_recv().unwrap(), turn(1, 4., false));
    cx.simulate_mouse_up(at, left, none);
    assert_eq!(events.try_recv().unwrap(), turn(1, 4., true));
    // Without a hand there is nothing to ask.
    p.update(cx, |p, cx| p.ask_grip(cx));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn option_can_pull_two_places_together(cx: &mut TestAppContext) {
    let (p, _, cx) = picture(cx);
    let mut events = cx.events::<Edit, _>(&p);
    let at = center(cx, "grip");
    let to = at + point(px(30.), px(0.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::alt());
    assert!(events.try_recv().is_err(), "it sets nothing back");
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::alt());
    let both = Edit::Turn {
        values: vec![(1, 5.), (2, 7.)],
        finished: false,
    };
    assert_eq!(events.try_recv().unwrap(), both);
    cx.simulate_keystrokes("escape");
    p.update(cx, |p, cx| p.escape(cx));
    assert_eq!(events.try_recv().unwrap(), Edit::LetGo(vec![1, 2]));
}

#[gpui::test]
fn a_place_has_steps_of_its_own(cx: &mut TestAppContext) {
    let (p, _, cx) = picture(cx);
    let knob = center(cx, "knob-2");
    let wheel = |cx: &mut VisualTestContext, y: f32| {
        cx.simulate_event(gpui::ScrollEvent {
            position: knob,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(y))),
            ..Default::default()
        });
        cx.read(|cx| p.read(cx).value(2))
    };
    assert_eq!(wheel(cx, 3.), 5.5);
    assert_eq!(wheel(cx, -1.), 5.);
    let press = |cx: &mut VisualTestContext, up, fine| {
        cx.update(|w, cx| {
            p.update(cx, |p, cx| {
                let step = Press::Step {
                    across: 0,
                    up,
                    fine,
                };
                p.apply(2, step, Pos::default(), w, cx);
                p.value(2)
            })
        })
    };
    assert_eq!(press(cx, 1, false), 5.5);
    assert!((press(cx, -1, true) - 5.49).abs() < 1e-9);
    let usual = cx.update(|w, cx| {
        p.update(cx, |p, cx| {
            p.apply(2, Press::Usual, Pos::default(), w, cx);
            p.value(2)
        })
    });
    assert_eq!(
        usual, 7.,
        "where this place belongs, and not the one of the table"
    );
}

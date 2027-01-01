//! A small Velocity example with silent keys.

use super::super::*;
use live::Picture;
use parts::Frame;
use parts::look::{GREEN, Ring::*, detail_card, knob_row, signal};
use parts::notes::{Keys, Look, Marks, Touch, range_card, range_picture, sounding};
use sketch::Sketch;

const SCALE: u16 = 3030;
const FIXED: u16 = 3031;
const LIMITS: [u16; 2] = [4323, 4324];
const KEY_TRACK: u16 = 3034;
const KEYBOARD: Keys = Keys {
    from: 36,
    count: 61,
};
const LIT: [u8; 2] = [55, 69];

pub(in crate::effect_panel) const NOTES: Family = Family {
    sizes: |_| &[Layout::NARROW],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Notes),
    sketch: |_, _| Sketch::default(),
    own: None,
};

pub(in crate::effect_panel) const KNOBS: [(u16, Option<f64>); 2] =
    [(LIMITS[0], Some(40.)), (LIMITS[1], Some(89.))];

#[cfg(test)]
pub(in crate::effect_panel) fn set_limits(data: &mut PanelData) {
    let knobs = KNOBS.into_iter();
    (data.values).extend(knobs.filter_map(|(id, value)| Some((id, value?))));
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let note = Note {
        // Not in the language files, because no released Moss has this window.
        quiet: Some("Fixed replaces it"),
        ..Note::default()
    };
    let is_fixed = shown.heard[&FIXED] > 0.;
    is_fixed.then_some((SCALE, note)).into_iter().collect()
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([300., 228.]))
}

fn keyboard(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 16., y + 64., w - 32., h - 104.)
}

fn stage(_: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (x, y, w, _) = layout.stage_end();
    let touch = Touch {
        id: "velocity-keyboard",
        keys: KEYBOARD,
        cursor: None,
        menu: None,
        play: sounding(cx),
    };
    div()
        .child(parts::placed(keyboard(layout)).child(touch))
        .child(look::example((x + w - 80., y + 6., 80., 20.)))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let [range, track] = card_frames(layout);
    let slope = (params.value(KEY_TRACK) / 127.) as f32;
    let line = drawing::sketch(&[-slope, slope], signal(on, GREEN));
    div()
        .child(knob_row(
            layout.knobs(),
            n!("Velocity"),
            params,
            on,
            [(SCALE, Large), (FIXED, Middle)],
        ))
        .child(range_card(params, range, LIMITS, &[]))
        .child(detail_card(
            track,
            n!("Key Track"),
            line,
            params,
            &[KEY_TRACK],
        ))
}

struct Notes;

impl Alive for Notes {
    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        let [range, _] = card_frames(layout);
        vec![range]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let [low, high] = LIMITS.map(|id| shown.heard[&id].round() as u8);
        let on = shown.is_on;
        let marks = Marks {
            range: Some((low, high)),
            lit: LIT.map(|key| (key, Look::Sounds)).to_vec(),
            dots: vec![48, 60, 72, 84],
            ..Marks::default()
        };
        let [range, _] = card_frames(layout);
        vec![
            range_picture(shown, range, LIMITS, LIT.to_vec()),
            Picture {
                at: keyboard(layout),
                of: vec![low.into(), high.into()],
                draw: Box::new(move |b| KEYBOARD.draw(b, &marks, on)),
            },
        ]
    }
}

/// The picture of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::FamilyCapture;

    const VELOCITY: Face = Face::Midi(MidiEffect::Velocity);

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[(
        "effect-family-notes",
        FamilyCapture {
            knobs: &KNOBS,
            ..FamilyCapture::new(VELOCITY, Layout::NARROW, &NOTES)
        },
    )];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::example::tests::open_example;
    use crate::effect_panel::family::tests::drag;
    use crate::effect_panel::tests::{center, double, tap};
    use gpui::{Modifiers, MouseButton, TestAppContext};
    use parts::notes::ALL;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    fn a_key_sounds_until_the_hand_lets_go_of_it_anywhere(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let board = cx.debug_bounds("velocity-keyboard").unwrap();
        let sharp = KEYBOARD.place(board, 61).unwrap();
        cx.simulate_mouse_down(sharp.center(), MouseButton::Left, Modifiers::none());
        assert_eq!(
            events.try_recv().unwrap(),
            PanelEvent::Play(7, 61, Some(64)),
        );
        let away = board.origin - point(px(0.), px(60.));
        cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::none());
        assert!(events.try_recv().is_err());
        cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, 61));
    }

    /// Also where a key does not sound but only is chosen, such as the voices of a Chord.
    #[gpui::test]
    fn a_quick_tap_lets_go_of_its_key(cx: &mut TestAppContext) {
        struct Board(Rc<RefCell<Vec<(u8, bool)>>>);
        impl Render for Board {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let said = self.0.clone();
                let play = move |key, velocity: Option<u8>, _: &mut App| {
                    said.borrow_mut().push((key, velocity.is_some()));
                };
                div().w(px(488.)).h(px(60.)).child(Touch {
                    id: "keys",
                    keys: KEYBOARD,
                    cursor: None,
                    menu: None,
                    play: Rc::new(play),
                })
            }
        }
        let said = Rc::<RefCell<Vec<_>>>::default();
        let (_, cx) = cx.add_window_view(|_, _| Board(said.clone()));
        let board = cx.debug_bounds("keys").unwrap();
        tap(cx, KEYBOARD.place(board, 61).unwrap().center());
        assert_eq!(*said.borrow(), [(61, true), (61, false)]);
    }

    #[gpui::test]
    fn a_strike_has_the_velocity_of_its_place(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let board = cx.debug_bounds("velocity-keyboard").unwrap();
        for key in [60, 61] {
            let place = KEYBOARD.place(board, key).unwrap();
            // Beside the sharp, which lies on the upper part.
            let x = place.left() + px(1.);
            for (part, velocity) in [(0., 1), (0.5, 64), (0.999, 127)] {
                let at = point(x, place.top() + place.size.height * part);
                cx.simulate_click(at, Modifiers::none());
                let strike = PanelEvent::Play(7, key, Some(velocity));
                assert_eq!(events.try_recv().unwrap(), strike);
                assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, key));
            }
        }
    }

    #[gpui::test]
    fn a_window_that_closes_lets_go_of_its_key(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let board = cx.debug_bounds("velocity-keyboard").unwrap();
        let at = KEYBOARD.place(board, 61).unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        assert_eq!(
            events.try_recv().unwrap(),
            PanelEvent::Play(7, 61, Some(64)),
        );
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Release(7, 61));
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn each_velocity_range_grip_turns_its_own_limit(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let [(x, y, w, _), _] = card_frames(Layout::NARROW);
        let strip = live::bounds((x + 44., y + 8., w - 52., 24.));
        let x = |key| ALL.place(strip, key).unwrap().center().x;
        for (id, selector, from, to) in [
            (LIMITS[0], "range-grip-4323", 40, 50),
            (LIMITS[1], "range-grip-4324", 89, 80),
        ] {
            drag(cx, selector, point(x(to) - x(from), px(0.)));
            let mut finished = false;
            while let Ok(PanelEvent::Turn {
                slot,
                knobs,
                finished: done,
            }) = events.try_recv()
            {
                assert_eq!(slot, 7);
                assert_eq!(knobs, [(id, f64::from(to))]);
                finished = done;
            }
            assert!(finished);
        }
    }

    #[gpui::test]
    fn scale_is_quiet_while_a_curve_brings_a_fixed_velocity(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        for (fixed, is_quiet) in [(64., true), (0., false)] {
            let heard = BTreeMap::from([(FIXED, fixed)]);
            panels.update(cx, |p, cx| p.hear(7, &News::quiet(&heard), cx));
            let quiet = cx.read(|cx| {
                let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
                let params = panel.parameters.read(cx);
                params.note(SCALE).and_then(|note| note.quiet)
            });
            assert_eq!(quiet.is_some(), is_quiet);
        }
    }

    #[gpui::test]
    fn a_key_is_typed_as_it_is_said(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        for (text, key) in [("g2", 55.), ("G♯2", 56.), ("43", 43.)] {
            double(cx, "knob-4323");
            cx.simulate_input(text);
            cx.simulate_keystrokes("enter");
            let turn = PanelEvent::Turn {
                slot: 7,
                knobs: vec![(LIMITS[0], key)],
                finished: true,
            };
            assert_eq!(events.try_recv().unwrap(), turn, "{text}");
        }
    }

    #[gpui::test]
    fn a_range_without_a_key_says_pass_through_beside_its_grips(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        assert!(cx.debug_bounds("pass-through").is_none());
        for range in [[127., 0.], [40., 38.], [127., 120.], [90., 30.]] {
            let values = LIMITS.into_iter().zip(range).collect();
            panels.update(cx, |panels, cx| panels.set_values(7, &values, cx));
            cx.run_until_parked();
            let word = cx.debug_bounds("pass-through").unwrap();
            for grip in ["range-grip-4323", "range-grip-4324"] {
                let bar = Rect::centered_at(center(cx, grip), size(px(8.), px(24.)));
                assert!(!bar.intersects(&word), "{range:?} {grip}");
            }
        }
    }
}

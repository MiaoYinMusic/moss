//! A Velocity example with silent keys and grips for its two limits.

use super::super::*;
use live::Picture;
use parts::Frame;
use parts::look::{GREEN, Ring::Middle, datum, knob_row, lit_card};
use parts::notes::{Keys, Marks, Touch, range_grips};
use std::rc::Rc;

const LIMITS: [u16; 2] = [3032, 3033];
const STRIP: Keys = Keys {
    from: 1,
    count: 127,
};
const KEYBOARD: Keys = Keys {
    from: 36,
    count: 61,
};
const LIT: [u8; 2] = [55, 69];

pub(in crate::effect_panel) const NOTES: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |_, _, _| Vec::new(),
    stage,
    cards,
    notes: |_| BTreeMap::new(),
    escape: |_, _| false,
    live: || Box::new(Notes),
    sketch: |_| Vec::new(),
};

pub(in crate::effect_panel) fn set_limits(data: &mut PanelData) {
    data.values.extend(LIMITS.into_iter().zip([40., 89.]));
}

fn strip(layout: Layout) -> Frame {
    let (x, y, w, _) = layout.stage();
    (x + 24., y + 57., w - 48., 24.)
}

fn keyboard(layout: Layout) -> Frame {
    let (x, y, w, _) = layout.stage();
    (x + (w - 522.) * 0.5, y + 108., 522., 76.)
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let (x, y, w, _) = layout.stage_end();
    let view = cx.weak_entity();
    let touch = Touch {
        id: "velocity-keyboard",
        keys: KEYBOARD,
        cursor: None,
        play: Rc::new(move |key, hit, cx| {
            let play = |p: &mut Panel, cx: &mut Context<Panel>| {
                cx.emit(PanelEvent::Play(p.data.slot, key, hit.is_some()));
            };
            view.update(cx, play).ok();
        }),
    };
    div()
        .child(range_grips(
            panel.parameters.read(cx),
            strip(layout),
            STRIP,
            LIMITS,
        ))
        .child(parts::placed(keyboard(layout)).child(touch))
        .child(look::example((x + w - 80., y + 6., 80., 20.)))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    div()
        .child(knob_row(
            layout.knobs(),
            n!("Velocity"),
            params,
            !panel.data.bypassed,
            [(3030, Middle), (3031, Middle), (3034, Middle)],
        ))
        .child(
            lit_card(layout.cards(), n!("Range"))
                .p(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .children(LIMITS.map(|id| div().flex_1().child(datum(params, id)))),
        )
}

fn limits(shown: &Shown) -> (u8, u8) {
    let [lo, hi] = LIMITS.map(|id| shown.values[&id].round() as u8);
    (lo, hi)
}

struct Notes;

impl Alive for Notes {
    fn hear(&mut self, _: &News) -> bool {
        false
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let range = limits(shown);
        let on = shown.is_on;
        let of = vec![f64::from(range.0), f64::from(range.1)];
        let marks = Marks {
            range: Some(range),
            lit: LIT.map(|key| (key, GREEN)).to_vec(),
            dots: vec![48, 60, 72, 84],
        };
        vec![
            Picture {
                at: strip(layout),
                of: of.clone(),
                draw: Box::new(move |b| STRIP.strip(b, range, &LIT, on)),
            },
            Picture {
                at: keyboard(layout),
                of,
                draw: Box::new(move |b| KEYBOARD.draw(b, &marks)),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::example::tests::open_example;
    use crate::effect_panel::family::tests::drag;
    use gpui::{Modifiers, MouseButton, TestAppContext};

    #[gpui::test]
    fn a_key_sounds_until_the_hand_lets_go_of_it_anywhere(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let board = cx.debug_bounds("velocity-keyboard").unwrap();
        let sharp = KEYBOARD.place(board, 61).unwrap();
        cx.simulate_mouse_down(sharp.center(), MouseButton::Left, Modifiers::none());
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Play(7, 61, true));
        let away = board.origin - point(px(0.), px(60.));
        cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::none());
        assert!(events.try_recv().is_err());
        cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
        assert_eq!(events.try_recv().unwrap(), PanelEvent::Play(7, 61, false));
    }

    #[gpui::test]
    fn each_velocity_range_grip_turns_its_own_limit(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Midi(MidiEffect::Velocity), &NOTES);
        let mut events = cx.events(&panels);
        let strip = live::bounds(strip(Layout::EFFECT));
        let x = |key| STRIP.place(strip, key).unwrap().center().x;
        for (id, selector, from, to) in [
            (LIMITS[0], "range-grip-3032", 40, 50),
            (LIMITS[1], "range-grip-3033", 89, 80),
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
}

//! A small Velocity example with silent keys. Velocity has no range of keys today, so its two
//! limits stand for one and are said as notes.

use super::super::*;
use crate::piano_roll::key_name;
use drawing::sketch;
use live::Picture;
use parts::Frame;
use parts::look::{GREEN, Ring::*, datum, detail_card, knob_row, open_card, signal};
use parts::notes::{Keys, Marks, Touch, range_grips, sounding};
use std::rc::Rc;

const SCALE: u16 = 3030;
const FIXED: u16 = 3031;
const LIMITS: [u16; 2] = [3032, 3033];
const KEY_TRACK: u16 = 3034;
const STRIP: Keys = Keys {
    from: 0,
    count: 128,
};
const KEYBOARD: Keys = Keys {
    from: 36,
    count: 61,
};
const LIT: [u8; 2] = [55, 69];

pub(in crate::effect_panel) const NOTES: Family = Family {
    sizes: |_| &[Layout::NARROW],
    title: |_, _, _| Vec::new(),
    stage,
    cards,
    notes,
    live: || Box::new(Notes),
    sketch: |_| Vec::new(),
};

pub(in crate::effect_panel) fn set_limits(data: &mut PanelData) {
    data.values.extend(LIMITS.into_iter().zip([40., 89.]));
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let range = LIMITS.map(|id| {
        let note = Note {
            says: Some(key_name(shown.values[&id].round() as u8)),
            typed: Some(Rc::new(key_of)),
            ..Note::default()
        };
        (id, note)
    });
    let mut notes = BTreeMap::from(range);
    if shown.heard[&FIXED] > 0. {
        let note = Note {
            // Not in the language files, because no released Moss has this window.
            quiet: Some("Fixed replaces it"),
            ..Note::default()
        };
        notes.insert(SCALE, note);
    }
    notes
}

/// Reads what `key_name` says, with # too.
fn key_of(text: &str) -> Option<f64> {
    let text = text.trim().replace('#', "♯");
    (0..128)
        .find(|&key| key_name(key).eq_ignore_ascii_case(&text))
        .map(f64::from)
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([300., 228.]))
}

fn strip(layout: Layout) -> Frame {
    let [(x, y, w, _), _] = card_frames(layout);
    (x + 44., y + 8., w - 52., 24.)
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
    let line = sketch(&[-slope, slope], signal(on, GREEN));
    let fields = LIMITS.map(|id| div().flex_1().min_w_0().child(datum(params, id)));
    div()
        .child(knob_row(
            layout.knobs(),
            n!("Velocity"),
            params,
            on,
            [(SCALE, Large), (FIXED, Middle)],
        ))
        .child(
            open_card(range, n!("Keys"))
                .child(
                    area(8., 8., 36., 24.)
                        .flex()
                        .items_center()
                        .child(parts::heading(t!("Keys"))),
                )
                .child(
                    area(8., 38., range.2 - 16., 24.)
                        .flex()
                        .gap(px(4.))
                        .children(fields),
                ),
        )
        .child(range_grips(params, strip(layout), STRIP, LIMITS))
        .child(detail_card(
            track,
            n!("Key Track"),
            line,
            params,
            &[KEY_TRACK],
        ))
}

fn limits(shown: &Shown) -> (u8, u8) {
    let [lo, hi] = LIMITS.map(|id| shown.values[&id].round() as u8);
    (lo, hi)
}

struct Notes;

impl Alive for Notes {
    fn grounds(&self, layout: Layout) -> Vec<Frame> {
        let [range, _] = card_frames(layout);
        vec![range]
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
        let strip = live::bounds(strip(Layout::NARROW));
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

    #[test]
    fn a_note_is_read_as_it_is_said() {
        for key in [0, 60, 61, 127] {
            assert_eq!(key_of(&key_name(key)), Some(f64::from(key)));
        }
        assert_eq!(key_of(" f#3 "), Some(66.));
        assert_eq!(
            key_of("66"),
            None,
            "the field reads the plain number itself"
        );
    }
}

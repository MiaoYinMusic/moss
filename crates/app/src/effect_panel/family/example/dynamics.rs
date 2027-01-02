//! A Compressor example with a side chain and two bars of level and reduction history.

use super::super::*;
use crate::effect_panel::history::{History, Piece};
use crate::widgets::icons::Icon;
use drawing::{Shape, below, spot, straight};
use live::{Picture, Wants};
use parts::Frame;
use parts::look::{GREEN, Ring::*, SILVER, Slot, Way, double, knob_row, lit_card};
use parts::tags::{Side, names};
use pull::Pull;
use sketch::{Ink, Sketch};

const THRESHOLD: u16 = 0;
const AUTO_RELEASE: u16 = 5;
const LOW_CUT: u16 = 12;
const HOLD: u16 = 25;
/// The two switches that let everybody hear something else than the sound.
const MONITORS: [u16; 2] = [23, 28];
/// The name of its scale: how many decibels below 0 the pictures show.
const LEVEL: &str = "level";
/// Half a grip and three points, so that it stands beside the history and not on it.
const BESIDE: f32 = 11.;

pub(in crate::effect_panel) const DYNAMICS: Family = Family {
    sizes: |_| &[Layout::EFFECT],
    title: |panel, layout, cx| vec![panel.title_side_chain(layout, cx)],
    stage,
    cards,
    aside: |_| None,
    notes: |_| {
        let named = |id, name| {
            let name = Some(name);
            (
                id,
                Note {
                    name,
                    ..Note::default()
                },
            )
        };
        [named(LOW_CUT, t!("Low Cut")), named(HOLD, t!("Hold"))].into()
    },
    live: || Box::new(Dynamics::default()),
    sketch,
    own: None,
};

/// Its curve, and beside it what it takes away from a hit.
fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let value = |id| values[&id];
    let (third, high) = (width * 0.33, height - 3.);
    let unit = |n: u8| f64::from(n) / 26.;
    let curve = (0..=26).map(|n| {
        let output = moss_effects::compressor_curve(&value, 48. * unit(n) - 48.);
        let up = (1. + output / 48.).clamp(0., 1.) as f32;
        (1. + third * unit(n) as f32, height - 2. - high * up)
    });
    let times: Vec<_> = (0..=26).map(|n| 0.56 * unit(n)).collect();
    let hit = |t: f64| if t < 0.15 { -6. } else { -48. };
    let after = moss_effects::answer(Effect::Compressor, &value, 12_000., &times, &hit, None);
    let reduction = (0..=26).zip(after).map(|(n, slice)| {
        let down = (slice.reduction / 14.).clamp(0., 1.);
        let (left, wide) = (third + 6., width - third - 8.);
        (left + wide * unit(n) as f32, 2. + (height - 5.) * down)
    });
    Sketch::default()
        .line(vec![(1., height - 2.), (1. + third, 1.)], 1., Ink::Behind)
        .line(curve.collect(), 1.5, Ink::Front)
        .line(reduction.collect(), 1.4, Ink::Front)
}

fn plot(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 56., y + 52., w - 212., h - 68.)
}

fn level_y(db: f32, seen: f32) -> f32 {
    (-db / seen).clamp(0., 1.)
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (x, y, w, h) = plot(layout);
    let seen = panel.scale(LEVEL, cx);
    let at = point(
        px(w + BESIDE),
        px(level_y(params.value(THRESHOLD) as f32, seen) * h),
    );
    let ids = vec![THRESHOLD];
    let value = move |at: Pos| vec![(THRESHOLD, f64::from(-seen * (at.y / px(h))))];
    let pull = Pull::to("compressor-threshold".into(), ids, at, value);
    let inside = Bounds::new(Pos::default(), size(px(w), px(h)));
    let name = look::name(params, at, &[THRESHOLD]);
    let name = name.side(Side::Left).within(inside);
    let start = point(px(0.), at.y);
    let whole = w + 2. * BESIDE;
    div()
        .children(notice(panel, layout, cx))
        .child(
            area(x, y, whole, h)
                .child(names(vec![name], Vec::new()).size_full())
                .child(look::line_grip(params, start, whole, at, Way::Up, pull)),
        )
        .children([0_u8, 12, 24, 36, 48, 60].into_iter().filter_map(|db| {
            let dy = f32::from(db) / seen * h;
            let label = area(x - 48., y + dy - 8., 42., 16.)
                .text_right()
                .text_color(theme::text_dim())
                .text_size(px(11.))
                .child(if db == 0 {
                    "0".into()
                } else {
                    format!("−{db}")
                });
            (dy <= h).then_some(label)
        }))
        .child(
            area(x + w + 26., y, 96., 18.)
                .text_right()
                .child(parts::heading(t!("Reduction"))),
        )
}

fn notice(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Option<Div> {
    let params = panel.parameters.read(cx);
    if params.is_off() {
        return None;
    }
    let [listen, delta] = MONITORS.map(|id| params.value(id) != 0.);
    let says = match (listen, delta) {
        (false, false) => return None,
        (true, false) => "Everyone hears the detector",
        (false, true) => "Everyone hears Delta",
        (true, true) => "Everyone hears the detector + Delta",
    };
    let end = |panel: &mut Panel, cx: &mut Context<Panel>| {
        let off = MONITORS.map(|id| (id, 0.)).to_vec();
        (panel.parameters).update(cx, |params, cx| params.set(off, cx));
    };
    let notice = look::notice(panel, "monitor-notice", says.into(), end, cx);
    let row = parts::placed(layout.stage_end()).flex().items_center();
    Some(row.justify_end().child(notice))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let auto = look::switch(params, AUTO_RELEASE, n!("Auto Release"));
    let dials = [
        Slot::new(THRESHOLD, Large),
        Slot::new(1, Middle),
        Slot::new(3, Middle),
        Slot::new(4, Middle).wide(190.).beside(auto),
        Slot::new(6, Small),
        Slot::new(8, Small),
    ];
    let [shape, detector] = Layout::split(layout.cards(), None);
    let [listen, delta] = MONITORS;
    let headphones = Some(Icon::Headphones);
    let filter = look::list_and_number(params, n!("Filter"), [21, 22], 6.);
    let fields = |ids: &[u16]| {
        div().flex().gap(px(4.)).children(
            ids.iter()
                .map(|&id| div().flex_1().min_w_0().child(look::datum(params, id))),
        )
    };
    div()
        .child(knob_row(
            layout.knobs(),
            n!("Compressor"),
            params,
            !panel.data.bypassed,
            dials,
        ))
        .child(
            lit_card(shape, n!("Compressor"))
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(double(params, n!("Range"), &[24, HOLD], 6.))
                .child(look::tabs(params, 20)),
        )
        .child(
            lit_card(detector, n!("Detector"))
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(fields(&[LOW_CUT]).flex_1())
                        .child(filter.flex_1().min_w_0()),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(fields(&[11, 10]).flex_1())
                        .child(look::monitor(params, listen, headphones, n!("Listen")))
                        .child(look::monitor(params, delta, None, n!("Delta"))),
                ),
        )
}

#[derive(Default)]
struct Dynamics {
    history: History<3>,
    reduction: f32,
}

impl Alive for Dynamics {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let meters = news.meters;
        let old = std::mem::replace(&mut self.reduction, meters.reduction);
        let changed = if news.song.is_playing {
            let peak = |[left, right]: [f32; 2]| 20. * left.max(right).max(0.001).log10();
            self.history.add(
                news.song.beat,
                [peak(meters.input), peak(meters.output), meters.reduction],
            )
        } else {
            self.history.rest()
        };
        Wants::pictures(changed || old != meters.reduction)
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let is_low = shown.values[&THRESHOLD] < -30.;
        vec![(LEVEL, if is_low { 60. } else { 36. })]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let on = shown.is_on;
        let seen = shown.scale(LEVEL);
        let (x, y, w, h) = plot(layout);
        let draw = move |piece: &Piece<3>, b| trace(piece, b, seen, on);
        let of = [f64::from(seen)];
        let mut pictures = self.history.pieces((x, y, w, h), &of, draw);
        let head = self.history.head();
        pictures.push(Picture {
            at: (x + head.unwrap_or(0.) * w, y, 1., h),
            of: vec![f64::from(u8::from(head.is_some()))],
            draw: Box::new(move |b| match head {
                Some(_) => upright(b, look::signal(on, look::INK))
                    .into_iter()
                    .collect(),
                None => Vec::new(),
            }),
        });
        pictures.push(threshold(shown, layout));
        pictures
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let (x, y, w, _) = plot(layout);
        vec![(
            (x + w + 26., y + 18., 96., 30.),
            parts::reduction::number(Some(self.reduction), shown.is_on),
        )]
    }
}

/// A line where it is set and, under a curve, a dot where it is heard.
fn threshold(shown: &Shown, layout: Layout) -> Picture {
    let seen = shown.scale(LEVEL);
    let [set, heard] = [shown.values, shown.heard].map(|values| values[&THRESHOLD]);
    let white = look::signal(shown.is_on, look::INK);
    Picture {
        at: plot(layout),
        of: vec![set, heard, f64::from(seen)],
        draw: Box::new(move |b| {
            let y = |db| b.top() + b.size.height * level_y(db as f32, seen);
            let ends = [b.left(), b.right()].map(|x| point(x, y(set)));
            let mut shapes: Vec<_> = straight(&ends, 1., white.opacity(0.8))
                .into_iter()
                .collect();
            if heard != set {
                shapes.extend(spot(point(b.right(), y(heard)), 3., white));
            }
            shapes
        }),
    }
}

/// A line at the left end of a frame.
fn upright(b: Rect, color: Hsla) -> Option<Shape> {
    straight(&[b.origin, b.bottom_left()], 1., color)
}

fn trace(piece: &Piece<3>, b: Rect, seen: f32, on: bool) -> Vec<Shape> {
    let level = |db| level_y(db, seen);
    let strength = if piece.number.is_multiple_of(4) {
        0.16
    } else {
        0.06
    };
    let grid = gpui::white().opacity(strength);
    let mut shapes: Vec<_> = upright(b, grid).into_iter().collect();
    for run in piece.runs() {
        let active = !piece.resting && run.is_now;
        for (channel, tint) in [(0, SILVER), (1, GREEN)] {
            let line = run.line(channel, b, level);
            let color = look::signal(on, tint).opacity(if active { 1. } else { 0.45 });
            shapes.extend(below(&line, b.bottom(), color.opacity(0.16)));
            shapes.extend(straight(&line, 1.3, color));
        }
        let line = run.line(2, b, |db| level_y(-db, seen));
        shapes.extend(parts::reduction::strip(&line, b.top(), on, active));
    }
    shapes
}

/// The pictures of `--capture`.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::{FamilyCapture, open_list};

    const PLAIN: FamilyCapture =
        FamilyCapture::new(Face::Fx(Effect::Compressor), Layout::EFFECT, &DYNAMICS);

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        (
            "effect-family-dynamics",
            FamilyCapture {
                prepare: Some(swell),
                ..PLAIN
            },
        ),
        (
            "effect-family-notice",
            FamilyCapture {
                prepare: Some(listen),
                ..PLAIN
            },
        ),
        (
            "effect-family-list-above",
            FamilyCapture {
                input: Some(|panels, w, cx| open_list(panels, 21, w, cx)),
                ..PLAIN
            },
        ),
    ];

    fn swell(panels: &mut Panels, data: PanelData, cx: &mut Context<Panels>) {
        let heard = BTreeMap::new();
        for n in 0..=160 {
            let t = n as f32 / 160.;
            let rise = (std::f32::consts::PI * t * 0.85).sin();
            let pulse = (t * 29.).sin().abs();
            let input = 0.008 + (0.08 + 0.7 * pulse) * rise;
            let reduction = (20. * input.log10() + 18.).max(0.) * 0.75;
            let output = input * 10_f32.powf(-reduction / 20.);
            let news = News {
                meters: Meters {
                    input: [input; 2],
                    output: [output; 2],
                    level: input,
                    reduction,
                    held: false,
                },
                song: Song {
                    // Stop before wrapping so the whole picture is still in the same pass.
                    beat: f64::from(n) / 160. * 7.999,
                    bpm: 120.,
                    rate: 48000.,
                    is_playing: true,
                },
                ..News::quiet(&heard)
            };
            panels.hear(data.slot, &news, cx);
        }
    }

    /// Everybody hears the detector, and a filter is on.
    fn listen(panels: &mut Panels, mut data: PanelData, cx: &mut Context<Panels>) {
        data.values.extend([(MONITORS[0], 1.), (21, 1.)]);
        panels.set_data(vec![data.clone()], cx);
        swell(panels, data, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::example::tests::open_example;
    use crate::effect_panel::family::tests::drag;
    use gpui::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn levels_are_joined_by_a_straight_line_in_decibels() {
        let mut dynamics = Dynamics::default();
        for (beat, level) in [(0.005, 0.1), (0.045, 1.)] {
            let heard = BTreeMap::new();
            let news = News {
                meters: Meters {
                    input: [level; 2],
                    ..Meters::default()
                },
                song: Song {
                    beat,
                    is_playing: true,
                    ..Song::default()
                },
                ..News::quiet(&heard)
            };
            dynamics.hear(&news, Open::default());
        }
        let levels = Rc::new(RefCell::new(Vec::new()));
        let seen = levels.clone();
        let read = move |piece: &Piece<3>, _| {
            let runs = piece.runs();
            let columns = runs.iter().flat_map(|run| &run.columns);
            seen.borrow_mut()
                .extend(columns.map(|(_, levels)| levels[0].round()));
            Vec::new()
        };
        let pieces = dynamics.history.pieces((0., 0., 800., 10.), &[], read);
        (pieces[0].draw)(Rect::default());
        assert_eq!(*levels.borrow(), [-20., -15., -10., -5., 0.]);
    }

    #[gpui::test]
    fn the_browser_below_leaves_the_reduction_in_sight(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Fx(Effect::Compressor), &DYNAMICS);
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
        cx.run_until_parked();
        assert!(cx.read(|cx| panel.read(cx).is_browsing()));
        assert!(cx.debug_bounds("reduction").is_some());
    }

    #[gpui::test]
    fn only_the_beat_of_now_is_drawn_again_and_at_rest_nothing(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Fx(Effect::Compressor), &DYNAMICS);
        let live = cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            panel.family.as_ref().unwrap().1.clone()
        });
        let made = |cx: &mut gpui::VisualTestContext| {
            cx.update(|w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
                let kept = &live.read(cx).kept;
                assert_eq!(kept.times_made(10), 0);
                std::array::from_fn::<_, 10, _>(|n| kept.times_made(n))
            })
        };
        let empty = made(cx);
        assert!(empty.iter().all(|&n| n > 0));
        let send = |cx: &mut gpui::VisualTestContext, beat, is_playing| {
            panels.update(cx, |p, cx| {
                p.hear(
                    7,
                    &News {
                        meters: Meters {
                            input: [0.7; 2],
                            output: [0.4; 2],
                            reduction: 4.9,
                            ..Meters::default()
                        },
                        song: Song {
                            beat,
                            is_playing,
                            ..Song::default()
                        },
                        ..News::quiet(&BTreeMap::new())
                    },
                    cx,
                );
            });
        };
        send(cx, 2.2, true);
        let playing = made(cx);
        let mut next = empty;
        next[2] += 1;
        next[8] += 1;
        assert_eq!(playing, next);
        send(cx, 2.2, false);
        let stopped = made(cx);
        let mut next = playing.map(|n| n + 1);
        next[8..].copy_from_slice(&playing[8..]);
        assert_eq!(stopped, next);
        send(cx, 4.3, false);
        assert_eq!(made(cx), stopped);
        assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
    }

    #[gpui::test]
    fn a_grip_stays_under_the_hand_and_then_glides_with_its_scale(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton::Left};
        let (panels, cx) = open_example(cx, Face::Fx(Effect::Compressor), &DYNAMICS);
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        let looks = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let grip = cx.debug_bounds("compressor-threshold").unwrap().center().y;
            cx.read(|cx| {
                let panel = panel.read(cx);
                let (_, live) = panel.family.as_ref().unwrap();
                let drawn = live.read(cx).kept.made_of(0)[3];
                assert_eq!(drawn, f64::from(panel.scale(LEVEL, cx)));
                (grip, drawn)
            })
        };
        let (start, seen) = looks(cx);
        assert_eq!(seen, 36.);
        let at = cx.debug_bounds("compressor-threshold").unwrap().center();
        let to = at + point(px(0.), px(72.));
        cx.simulate_mouse_down(at, Left, Modifiers::none());
        cx.simulate_mouse_move(to, Left, Modifiers::none());
        assert_eq!(looks(cx), (start + px(72.), 36.));

        cx.simulate_mouse_up(to, Left, Modifiers::none());
        let later = |cx: &mut gpui::VisualTestContext| {
            let step = std::time::Duration::from_millis(16);
            cx.executor().advance_clock(step);
            cx.update(|w, cx| w.simulate_next_frame(cx));
        };
        (0..4).for_each(|_| later(cx));
        let midway = looks(cx);
        assert!(36. < midway.1 && midway.1 < 60.);
        let at = cx.debug_bounds("compressor-threshold").unwrap().center();
        cx.simulate_mouse_down(at, Left, Modifiers::none());
        (0..4).for_each(|_| later(cx));
        assert_eq!(
            looks(cx),
            midway,
            "it stays under a hand that does not move"
        );
        cx.simulate_mouse_up(at, Left, Modifiers::none());

        let mut before = midway.1;
        for _ in 0..60 {
            later(cx);
            let (_, seen) = looks(cx);
            assert!(before <= seen && seen <= 60.);
            before = seen;
        }
        // From half of 36 dB to 36 of 60 dB, on 144 points.
        let (grip, seen) = looks(cx);
        assert_eq!(seen, 60.);
        assert!((grip - start - px(14.4)).abs() < px(0.6), "{grip:?}");
        assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
    }

    #[gpui::test]
    fn the_threshold_grip_turns_only_threshold(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Fx(Effect::Compressor), &DYNAMICS);
        let mut events = cx.events(&panels);
        drag(cx, "compressor-threshold", point(px(0.), px(-36.)));
        let mut finished = false;
        while let Ok(PanelEvent::Turn {
            slot,
            knobs,
            finished: done,
        }) = events.try_recv()
        {
            assert_eq!(slot, 7);
            let [(THRESHOLD, db)] = knobs[..] else {
                panic!("expected only Threshold: {knobs:?}");
            };
            assert!((db + 9.).abs() < 0.01, "Threshold was {db} dB");
            finished = done;
        }
        assert!(finished);
    }

    #[gpui::test]
    fn a_switch_and_one_button_of_a_row_each_turn_their_number(cx: &mut TestAppContext) {
        let (panels, cx) = open_example(cx, Face::Fx(Effect::Compressor), &DYNAMICS);
        let mut events = cx.events(&panels);
        for (button, turned) in [("knob-5", (AUTO_RELEASE, 1.)), ("tab-20-1", (20, 1.))] {
            crate::effect_panel::tests::click(cx, button);
            let Ok(PanelEvent::Turn { knobs, .. }) = events.try_recv() else {
                panic!("{button} should turn a number")
            };
            assert_eq!(knobs, [turned]);
        }
    }
}

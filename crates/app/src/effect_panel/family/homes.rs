//! Finds numbers of a device that its window forgets, or shows twice at the same time, and what
//! nobody sees on a display without Retina. For the tests of each window.

use super::*;
use crate::ui_tests::automation::in_each_language;
use gpui::{TestAppContext, VisualTestContext};
use std::fmt::Write;

/// One state of a window: a page or a tile that is open, and numbers without their usual value.
/// Some numbers share a place, such as a time and its length in notes.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::effect_panel) struct Look {
    pub open: Open,
    pub values: &'static [(u16, f64)],
    /// What else the window needs to show them, such as the samples of a Sampler.
    pub data: Option<fn(&mut PanelData)>,
    /// What one has done in the open window, such as chosen another one of several grips that are
    /// one stop for Tab.
    pub then: Option<fn(&mut Panel, &mut Context<Panel>)>,
}

/// In each language and in each size, each number of the device and of `Family::own` has a knob, a
/// field or tabs in one of these looks, and in no look two. An own number is also the home of the
/// knobs that it turns. Tab reaches all that one sees. Each says whose hand it is in, and so do the
/// tiles and the pages that are closed. `test` is the path of the test that calls this, and it
/// calls nothing else.
pub(in crate::effect_panel) fn every_number_has_one_home(
    test: &str,
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) {
    every_number_but(&[], test, device, family, looks, cx);
}

/// The same for a window that is not whole: `missing` have no home yet. As soon as one of them has
/// one, it has to leave this list.
pub(in crate::effect_panel) fn every_number_but(
    missing: &[u16],
    test: &str,
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) {
    if in_each_language(test, &["en", "zh-Hans"]) {
        let faults = but(missing, device, family, faults(device, family, looks, cx));
        assert!(faults.is_empty(), "\n{}", faults.join("\n"));
    }
}

fn but(missing: &[u16], device: Face, family: &Family, mut faults: Vec<String>) -> Vec<String> {
    for id in missing {
        let name = name(device, family, *id);
        let all = faults.len();
        faults.retain(|fault| !fault.ends_with(&format!(": {name} has no home")));
        if faults.len() == all {
            faults.push(format!("{name} has a home and still stands in the list"));
        }
    }
    faults
}

fn faults(
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) -> Vec<String> {
    let mut faults = Vec::new();
    let mut seen = Vec::new();
    let mut homeless = BTreeMap::<String, BTreeSet<u16>>::new();
    for look in looks {
        for layout in (family.sizes)(look.open) {
            let size = format!("{} × {}", layout.width, layout.height);
            let shown = Shown::of(device, family, *look, *layout, cx);
            let known = parameters(device, family).map(|knob| knob.id);
            let without = (homeless.entry(size.clone())).or_insert_with(|| known.collect());
            let without_name = shown.without_name.iter();
            faults.extend(without_name.map(|id| {
                let name = name(device, family, *id);
                format!("{size}: {name} does not say whose hand it is in")
            }));
            seen.push((*look, *layout, shown.homes.keys().copied().collect()));
            for (id, count) in shown.homes {
                without.remove(&id);
                let name = name(device, family, id);
                let mut say = |what: &str| {
                    let mut fault = format!("{size}: {name} {what}");
                    if looks.len() > 1 {
                        write!(fault, " in {look:?}").unwrap();
                    }
                    faults.push(fault);
                };
                if count > 1 {
                    say(&format!("has {count} homes"));
                }
                if !shown.tabbed.contains(&id) {
                    say("is not reached by Tab");
                }
            }
        }
    }
    for (size, ids) in homeless {
        let missing = ids.into_iter().map(|id| name(device, family, id));
        faults.extend(missing.map(|name| format!("{size}: {name} has no home")));
    }
    faults.extend(without_dot(device, family, &seen, cx));
    faults
}

/// Without Retina a display has one pixel for a point, or one and a quarter. GPUI moves the edges of
/// each element to whole pixels, so something thinner than one can become nothing. In each size,
/// all that these looks show with many pixels is there with few, at rest and while somebody else
/// holds each number. `at_least_a_pixel` and a whole point of width repair a fault. The lines of
/// pictures are never lost, `drawing::straight` keeps them sharp.
pub(in crate::effect_panel) fn nothing_vanishes_without_retina(
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) {
    let faults: Vec<_> = vanished(device, family, looks, cx).into_iter().collect();
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// In each of these looks some buttons are green, and none as soon as somebody switches the device
/// off.
pub(in crate::effect_panel) fn no_button_is_green_while_off(
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) {
    for look in looks {
        for layout in (family.sizes)(look.open) {
            let (panel, panels, cx) = open(device, family, *look, *layout, cx);
            let green = |cx: &mut VisualTestContext| {
                paint(cx);
                // Behind what is lit, the signals, and Play at a slice.
                let greens =
                    [0x3c5130, look::GREEN, 0xb8ef91].map(|color| Hsla::from(gpui::rgb(color)));
                let greens = greens.map(gpui::Background::from);
                let quads = cx.update(|w, _| w.painted_quads());
                let backgrounds = quads.iter().map(|quad| quad.background);
                backgrounds.filter(|it| greens.contains(it)).count()
            };
            assert!(green(cx) > 1, "{device:?} has a lit button in {look:?}");
            let power = crate::effect_panel::tests::center(cx, "effect-power");
            cx.simulate_click(power, gpui::Modifiers::none());
            assert_eq!(green(cx), 0, "{device:?} at once in {look:?}");
            // Then the song says the same.
            panels.update(cx, |panels, cx| {
                let mut data = panel.read(cx).data.clone();
                data.bypassed = true;
                panels.set_data(vec![data], cx);
            });
            assert_eq!(green(cx), 0, "{device:?} in {look:?}");
        }
    }
}

fn vanished(
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) -> BTreeSet<String> {
    let mut faults = BTreeSet::new();
    let of_device: Vec<_> = device.parameters().iter().map(|knob| knob.id).collect();
    for look in looks {
        for layout in (family.sizes)(look.open) {
            let (_, panels, cx) = open(device, family, *look, *layout, cx);
            for ids in [&[][..], &of_device] {
                show_hands(&panels, ids, cx);
                let all = painted(8., cx);
                for scale in [1., 1.25] {
                    let seen = painted(scale, cx);
                    // Anything else covers a pixel wherever it is.
                    let thin = (all.iter())
                        .filter(|it| it.at.size.width.min(it.at.size.height) * scale < px(1.));
                    // A second line beside it does not stand for it.
                    let count =
                        |it: &Painted, of: &[Painted]| of.iter().filter(|at| it.is(at)).count();
                    let lost = thin.filter(|it| count(it, &seen) < count(it, &all));
                    faults.extend(lost.map(|Painted { at, color, edge }| {
                        let (w, h) = (at.size.width, at.size.height);
                        let size = format!("{} × {}", layout.width, layout.height);
                        let place = format!("{w} × {h} at {}, {}", at.left(), at.top());
                        format!("{size}, {scale} pixels for a point: {place} ({color:?}, {edge:?})")
                    }));
                }
            }
        }
    }
    faults
}

/// An element with a surface or an edge, in points of the window.
#[derive(PartialEq)]
struct Painted {
    at: Rect,
    color: gpui::Background,
    edge: Hsla,
}

impl Painted {
    /// What is in a row with others moves a little, because each of them is as wide as whole pixels.
    fn is(&self, other: &Self) -> bool {
        let edges = |at: Rect| [at.left(), at.top(), at.right(), at.bottom()].map(f32::from);
        let (here, there) = (edges(self.at), edges(other.at));
        let is_near = here.iter().zip(there).all(|(a, b)| (a - b).abs() < 4.);
        is_near && self.color == other.color && self.edge == other.edge
    }
}

/// What the window shows on a display with so many pixels for a point.
fn painted(scale: f32, cx: &mut VisualTestContext) -> Vec<Painted> {
    let window = cx.window_handle();
    cx.simulate_window_scale_factor_change(window, scale);
    paint(cx);
    let mut all = Vec::new();
    for quad in cx.update(|w, _| w.painted_quads()) {
        let painted = Painted {
            at: quad.bounds.map(|edge| px(edge.0 / scale)),
            color: quad.background,
            edge: quad.border_color,
        };
        // GPUI paints the edges of an element in pieces.
        if !all.contains(&painted) {
            all.push(painted);
        }
    }
    all
}

/// The closed tiles and pages that say nothing of a hand in them, and the open tiles that say it of
/// one that is seen. Of each, one number is enough.
fn without_dot(
    device: Face,
    family: &'static Family,
    seen: &[(Look, Layout, BTreeSet<u16>)],
    cx: &mut TestAppContext,
) -> Vec<String> {
    let mut faults = Vec::new();
    let of_device: BTreeSet<_> = device.parameters().iter().map(|knob| knob.id).collect();
    for (here, layout, near) in seen.iter().filter(|(here, ..)| here.open.part.is_some()) {
        let is_other = |(there, other, _): &&(Look, Layout, _)| {
            other == layout && there.open.part != here.open.part
        };
        let others = seen.iter().filter(is_other).flat_map(|(.., far)| far);
        let others: BTreeSet<_> = others.collect();
        let mut own = (near.iter()).filter(|id| of_device.contains(id) && !others.contains(id));
        if let Some(&id) = own.next() {
            let (_, panels, cx) = open(device, family, *here, *layout, cx);
            show_hands(&panels, &[id], cx);
            if cx.debug_bounds("hand-dot").is_some() {
                let name = name(device, family, id);
                faults.push(format!("{here:?} shows {name}, and a dot for it"));
            }
        }
    }
    for (n, (here, layout, near)) in seen.iter().enumerate() {
        // From the first of its size to all others, and back.
        let first = seen.iter().position(|(_, other, _)| other == layout);
        let from_first = seen
            .iter()
            .enumerate()
            .filter(|(to, _)| Some(n) == first || Some(*to) == first);
        for (_, (there, other, far)) in from_first {
            let is_closed = here.open.page != there.open.page
                || there.open.part.is_some() && here.open.part != there.open.part;
            let is_same = layout == other
                && here.open.chosen == there.open.chosen
                && here.values == there.values;
            let mut hidden = far.difference(near).filter(|id| of_device.contains(id));
            let Some(&id) = hidden.next().filter(|_| is_closed && is_same) else {
                continue;
            };
            let (_, panels, cx) = open(device, family, *here, *layout, cx);
            show_hands(&panels, &[id], cx);
            if cx.debug_bounds("hand-dot").is_none() {
                let name = name(device, family, id);
                faults.push(format!(
                    "{} × {}: in {here:?} nothing says that somebody is at {name} in {there:?}",
                    layout.width, layout.height
                ));
            } else if !said(cx).contains(t!("Somebody else is in there")) {
                faults.push(format!(
                    "{} × {}: in {here:?} a reader does not hear of the dot for {there:?}",
                    layout.width, layout.height
                ));
            }
        }
    }
    faults
}

/// All that a screen reader can say of the window.
pub(in crate::effect_panel) fn said(cx: &mut VisualTestContext) -> String {
    cx.simulate_accessibility_activation();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    })
}

fn show_hands(panels: &Entity<Panels>, ids: &[u16], cx: &mut VisualTestContext) {
    let hands = ids.iter().map(|&id| ((SLOT, id), "Anna".into()));
    panels.update(cx, |panels, cx| panels.set_hands(hands.collect(), cx));
    paint(cx);
}

const SLOT: u128 = 7;

/// The window in this look, painted.
fn open<'a>(
    device: Face,
    family: &'static Family,
    look: Look,
    layout: Layout,
    cx: &'a mut TestAppContext,
) -> (Entity<Panel>, Entity<Panels>, &'a mut VisualTestContext) {
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut data = stand::data(device, SLOT, sound);
        data.values.extend(look.values.iter().copied());
        if let Some(more) = look.data {
            more(&mut data);
        }
        let mut panels = Panels::default();
        panels.open_as(data, Some(family), cx);
        let panel = panels.get(SLOT).unwrap().panel.clone();
        panel.update(cx, |panel, cx| {
            panel.show(look.open, cx);
            if let Some(then) = look.then {
                then(panel, cx);
            }
        });
        panels
    });
    // The largest size that fits is this one.
    cx.simulate_resize(size(
        px(layout.width + 64.),
        px(BELOW_TITLE_ROW + layout.height),
    ));
    let panel = cx.read(|cx| panels.read(cx).get(SLOT).unwrap().panel.clone());
    cx.update(|w, cx| assert_eq!(panel.read(cx).layout(w), Some(layout)));
    paint(cx);
    (panel, panels, cx)
}

fn parameters(device: Face, family: &Family) -> impl Iterator<Item = &'static Parameter> {
    let own = family.own.as_ref().map(|own| (own.parameters)());
    device.parameters().iter().chain(own.into_iter().flatten())
}

fn name(device: Face, family: &Family, id: u16) -> String {
    let knob = parameters(device, family).find(|knob| knob.id == id);
    format!("{id} {}", knob.map_or("of nobody", |knob| knob.name))
}

/// What one sees of the numbers, how often, and what Tab reaches.
struct Shown {
    homes: BTreeMap<u16, usize>,
    /// Those that somebody else can hold without a name beside them.
    without_name: BTreeSet<u16>,
    tabbed: BTreeSet<u16>,
}

impl Shown {
    fn of(
        device: Face,
        family: &'static Family,
        look: Look,
        layout: Layout,
        cx: &mut TestAppContext,
    ) -> Self {
        let (panel, panels, cx) = open(device, family, look, layout, cx);
        let sets: Vec<_> = cx.read(|cx| panel.read(cx).sets().cloned().collect());
        let sets: Vec<_> = sets.iter().collect();
        let homes = sets.iter().map(|set| cx.read(|cx| set.read(cx).homes()));
        let mut homes: BTreeMap<_, _> = homes.flatten().collect();
        let mut held: Vec<_> = device.parameters().iter().map(|knob| knob.id).collect();
        // Nobody holds a number of the window that is a knob in truth.
        let stands_alone = |id: &u16| {
            !held.contains(id) && cx.read(|cx| panel.read(cx).knobs_of(*id, cx).is_empty())
        };
        let alone: Vec<_> = homes.keys().copied().filter(stands_alone).collect();
        held.extend(alone);
        show_hands(&panels, &held, cx);
        let is_nameless = |id: &u16| cx.debug_bounds(format!("hand-{id}").leak()).is_none();
        let without_name = homes.keys().copied().filter(is_nameless).collect();
        show_hands(&panels, &[], cx);

        let mut tabbed = BTreeSet::new();
        let mut first = None;
        loop {
            let focus = cx.update(|w, cx| {
                let went = Parameters::tab(&sets, false, w, cx);
                w.focused(cx).filter(|_| went)
            });
            paint(cx);
            if focus.is_none() || focus == first {
                break;
            }
            let focused =
                |set: &&Entity<Parameters>| cx.update(|w, cx| set.read(cx).focused_homes(w));
            tabbed.extend(sets.iter().flat_map(focused));
            first = first.or(focus);
        }
        let own = cx.read(|cx| {
            let own = family.own.as_ref()?;
            let panel = panel.read(cx);
            let numbers = panel.numbers(cx);
            let (_, live) = panel.family.as_ref()?;
            let is_seen = !numbers.homes().is_empty();
            is_seen.then(|| (own.turn)(numbers.values(), &live.read(cx).shown()))
        });
        if let Some(own::Turned::Knobs(knobs)) = own {
            for (id, _) in knobs {
                *homes.entry(id).or_default() += 1;
                tabbed.insert(id);
            }
        }
        Self {
            homes,
            without_name,
            tabbed,
        }
    }
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

mod tests {
    use super::*;
    use parts::look;
    use parts::pages::{Pages, pages};

    const GAIN: Face = Face::Fx(Effect::Gain);

    fn field(panel: &Panel, id: u16, n: u8, cx: &Context<Panel>) -> Div {
        let params = panel.parameters.read(cx);
        let (column, row) = (f32::from(n / 6), f32::from(n % 6));
        area(20. + 200. * column, 240. + 26. * row, 180., 24.).child(look::datum(params, id))
    }

    fn fields(panel: &Panel, ids: impl Iterator<Item = u16>, cx: &Context<Panel>) -> Div {
        div().children((0..).zip(ids).map(|(n, id)| field(panel, id, n, cx)))
    }

    fn all() -> impl Iterator<Item = u16> {
        Effect::Gain.parameters().iter().map(|knob| knob.id)
    }

    const WHOLE: Family = Family {
        sizes: |_| &[Layout::LARGE, Layout::LOW],
        title: |_, _, _| Vec::new(),
        stage: |_, _, _| div(),
        notes: |_| BTreeMap::new(),
        cards: |panel, _, cx| fields(panel, all(), cx),
        ..stand::EMPTY
    };

    #[gpui::test]
    fn a_window_with_each_number_once_has_no_fault(cx: &mut TestAppContext) {
        const TEST: &str = concat!(
            "effect_panel::family::homes::tests::",
            "a_window_with_each_number_once_has_no_fault"
        );
        every_number_has_one_home(TEST, GAIN, &WHOLE, &[Look::default()], cx);
    }

    /// At 300.6 the thin one lies between the edges of two pixels, in both scales. The one below it
    /// is there and does not stand for it.
    #[gpui::test]
    fn what_vanishes_without_retina_is_found(cx: &mut TestAppContext) {
        const THIN: Family = Family {
            sizes: |_| &[Layout::LARGE],
            stage: |_, _, _| {
                let line = |y, high: f32| area(100., y, 40., high).bg(gpui::rgb(0xff8040));
                div().child(line(300.6, 0.3)).child(line(302.6, 1.))
            },
            ..WHOLE
        };
        let looks = [Look::default()];
        assert!(vanished(GAIN, &WHOLE, &looks, cx).is_empty());
        let found = vanished(GAIN, &THIN, &looks, cx);
        let expected = ["1 pixels for a point", "1.25 pixels for a point"];
        assert_eq!(found.len(), expected.len(), "{found:#?}");
        for (fault, scale) in found.iter().zip(expected) {
            assert!(
                fault.contains(scale) && fault.contains("40px × 0.25px"),
                "{fault}"
            );
        }
    }

    #[gpui::test]
    fn a_number_without_a_home_is_found(cx: &mut TestAppContext) {
        const FORGETS: Family = Family {
            cards: |panel, _, cx| fields(panel, all().filter(|&id| id != 2), cx),
            ..WHOLE
        };
        let faults = faults(GAIN, &FORGETS, &[Look::default()], cx);
        let expected = [
            "900 × 480: 2 Stereo Width has no home",
            "900 × 672: 2 Stereo Width has no home",
        ];
        assert_eq!(faults, expected);
        assert_eq!(but(&[2], GAIN, &FORGETS, faults.clone()), [""; 0]);
        let late = "1 Balance has a home and still stands in the list";
        assert_eq!(but(&[1, 2], GAIN, &FORGETS, faults), [late]);
    }

    #[gpui::test]
    fn a_number_with_two_homes_is_found(cx: &mut TestAppContext) {
        const TWICE: Family = Family {
            sizes: |_| &[Layout::LARGE],
            stage: |panel, _, cx| div().child(field(panel, 2, 0, cx).left(px(600.))),
            ..WHOLE
        };
        let found = faults(GAIN, &TWICE, &[Look::default()], cx);
        // It is one stop at two places, so Tab jumps over what lies between them.
        let expected = [
            "900 × 672: 0 Gain is not reached by Tab",
            "900 × 672: 1 Balance is not reached by Tab",
            "900 × 672: 2 Stereo Width has 2 homes",
        ];
        assert_eq!(found, expected);
    }

    #[gpui::test]
    fn one_named_stop_has_two_homes_and_tab_reaches_both(cx: &mut TestAppContext) {
        const NAMED: Family = Family {
            sizes: |_| &[Layout::LARGE],
            stage: |panel, _, cx| {
                let params = panel.parameters.read(cx);
                let ids = [1, 2];
                let stop = || {
                    let face = div()
                        .id("pair")
                        .size_full()
                        .children(ids.into_iter().filter_map(|id| params.hand_tag(id)));
                    params.stop_for(face, "pair", &ids, cx)
                };
                div().child(area(20., 180., 180., 40.).child(stop()))
            },
            cards: |panel, _, cx| fields(panel, all().filter(|id| ![1, 2].contains(id)), cx),
            ..WHOLE
        };
        let found = faults(GAIN, &NAMED, &[Look::default()], cx);
        assert!(found.is_empty(), "{found:?}");
        let (panel, _, cx) = open(GAIN, &NAMED, Look::default(), Layout::LARGE, cx);
        cx.update(|_, cx| {
            let panel = panel.read(cx);
            let params = panel.parameters.read(cx);
            let drawn = params.drawn_by(|| {
                params.stop_for(div().id("pair"), "pair", &[1, 2], cx);
            });
            assert_eq!(drawn, [1, 2].into());
        });
    }

    /// A menu that stands for the balance and the width.
    const PAIR: u16 = 900;
    static PAIRS: [Parameter; 1] = [Parameter::new(
        PAIR,
        "Pair",
        moss_effects::Kind::Choice(&["Narrow", "Wide"]),
        0.,
    )];
    const OWN: Family = Family {
        sizes: |_| &[Layout::LARGE],
        stage: |panel, _, cx| {
            let menu = look::datum(panel.numbers(cx), PAIR);
            div().child(area(20., 180., 180., 24.).child(menu))
        },
        cards: |panel, _, cx| fields(panel, all().filter(|id| ![1, 2].contains(id)), cx),
        own: Some(own::Own {
            parameters: || &PAIRS,
            values: |_| [(PAIR, 0.)].into(),
            about: |_| Vec::new(),
            turn: |numbers, _| {
                let to = numbers[&PAIR];
                own::Turned::Knobs(vec![(1, to), (2, to)])
            },
        }),
        ..WHOLE
    };

    #[gpui::test]
    fn an_own_number_is_the_home_of_what_it_turns(cx: &mut TestAppContext) {
        assert_eq!(faults(GAIN, &OWN, &[Look::default()], cx), [""; 0]);

        const FORGETS: Family = Family {
            stage: |_, _, _| div(),
            ..OWN
        };
        let expected = [
            "900 × 672: 1 Balance has no home",
            "900 × 672: 2 Stereo Width has no home",
            "900 × 672: 900 Pair has no home",
        ];
        assert_eq!(faults(GAIN, &FORGETS, &[Look::default()], cx), expected);

        const TWICE: Family = Family {
            cards: |panel, _, cx| fields(panel, all().filter(|&id| id != 1), cx),
            ..OWN
        };
        let expected = ["900 × 672: 2 Stereo Width has 2 homes"];
        assert_eq!(faults(GAIN, &TWICE, &[Look::default()], cx), expected);
    }

    /// The rows of the tiles are there at once, without their motion.
    #[gpui::test]
    fn each_tile_is_a_look(cx: &mut TestAppContext) {
        struct Four;
        impl Alive for Four {
            fn hear(&mut self, _: &News, _: Open) -> live::Wants {
                live::Wants::default()
            }
            fn pictures(&self, _: &live::Shown, _: Layout) -> Vec<live::Picture> {
                Vec::new()
            }
            fn tiles(&self, _: &live::Shown) -> Option<[parts::tiles::Tile; 4]> {
                Some([n!("Gain"); 4].map(|name| parts::tiles::Tile::new(name, [0, 1])))
            }
        }
        const TILES: Family = Family {
            cards: |panel, layout, cx| {
                let row = |row: parts::tiles::Row| {
                    let ids = all().skip(row.part.into()).step_by(4);
                    let slots = ids.map(|id| (id, look::Ring::Small));
                    parts::tiles::knobs(panel.parameters.read(cx), row.rest, true, slots)
                };
                parts::tiles::controls(panel, layout, row, cx)
            },
            live: || Box::new(Four),
            ..WHOLE
        };
        let looks = [0, 1, 2, 3].map(|part| Look {
            open: Open {
                part: Some(part),
                ..Open::default()
            },
            ..Look::default()
        });
        assert_eq!(faults(GAIN, &TILES, &looks, cx), [""; 0]);
        let found = faults(GAIN, &TILES, &looks[1..], cx);
        let missing = "900 × 480: 0 Gain has no home";
        assert!(found.iter().any(|fault| fault == missing), "{found:?}");
    }

    /// The balance shares the place of the width, and the second page has the gain again.
    #[gpui::test]
    fn numbers_can_share_a_place_and_have_one_on_each_page(cx: &mut TestAppContext) {
        // The lanes are four, and there are only two pages.
        const SHARED: Family = Family {
            stage: |panel, _, cx| {
                let row = |name, y, count: usize, chosen: usize| {
                    let row = Pages {
                        name,
                        names: (0..count).map(|n| n.to_string().into()).collect(),
                        chosen,
                        signs: &[],
                        dots: &[],
                        hands: &[],
                    };
                    let choose = |panel: &mut Panel, page: usize, cx: &mut Context<Panel>| {
                        let page = page as u8;
                        panel.show(Open { page, ..panel.open }, cx);
                    };
                    pages(panel, (20., y, 200., 24.), row, choose, cx)
                };
                let page = panel.open.page.into();
                let lanes = row(n!("Mode"), 210., 4, 0);
                div().child(lanes).child(row(n!("Page"), 180., 2, page))
            },
            ..WITHOUT_BUTTONS
        };
        const WITHOUT_BUTTONS: Family = Family {
            sizes: |_| &[Layout::LARGE],
            cards: |panel, _, cx| {
                assert!(panel.open.page < 2);
                let is_loud = panel.parameters.read(cx).value(0) > 0.;
                let hidden = if is_loud { 2 } else { 1 };
                let page = all().filter(move |&id| id != hidden);
                match panel.open.page {
                    0 => fields(panel, page, cx),
                    _ => fields(panel, [0].into_iter(), cx),
                }
            },
            ..WHOLE
        };
        let look = |page, values: &'static [_]| Look {
            open: Open {
                page,
                ..Open::default()
            },
            values,
            ..Look::default()
        };
        let looks = [look(0, &[]), look(0, &[(0, 3.)]), look(1, &[])];
        assert_eq!(faults(GAIN, &SHARED, &looks, cx), [""; 0]);
        let found = faults(GAIN, &WITHOUT_BUTTONS, &looks, cx);
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("nothing says that somebody is at 2 Stereo Width"));
        let found = faults(GAIN, &SHARED, &looks[1..], cx);
        assert_eq!(found, ["900 × 672: 2 Stereo Width has no home"]);
    }
}

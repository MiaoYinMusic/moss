//! Finds numbers of a device that its window forgets, or shows twice at the same time. For the
//! tests of each window.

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
}

/// In each language and in each size, each number of the device and of `Family::own` has a knob, a
/// field or tabs in one of these looks, and in no look two. An own number is also the home of the
/// knobs that it turns. Tab reaches all that one sees. `test` is the path of the test that calls
/// this, and it calls nothing else.
pub(in crate::effect_panel) fn every_number_has_one_home(
    test: &str,
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) {
    if in_each_language(test, &["en", "zh-Hans"]) {
        let faults = faults(device, family, looks, cx);
        assert!(faults.is_empty(), "\n{}", faults.join("\n"));
    }
}

fn faults(
    device: Face,
    family: &'static Family,
    looks: &[Look],
    cx: &mut TestAppContext,
) -> Vec<String> {
    let mut faults = Vec::new();
    let mut homeless = BTreeMap::<String, BTreeSet<u16>>::new();
    for look in looks {
        for layout in (family.sizes)(look.open) {
            let size = format!("{} × {}", layout.width, layout.height);
            let shown = Shown::of(device, family, *look, *layout, cx);
            let known = parameters(device, family).map(|knob| knob.id);
            let without = (homeless.entry(size.clone())).or_insert_with(|| known.collect());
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
    faults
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
        let (panels, cx) = cx.add_window_view(|_, cx| {
            let sound = Sound {
                device: Some(device),
                ..Sound::default()
            };
            let mut data = preview::data(device, 7, sound);
            data.values.extend(look.values.iter().copied());
            let mut panels = Panels::default();
            panels.open_as(data, Some(family), cx);
            let panel = panels.get(7).unwrap().panel.clone();
            panel.update(cx, |panel, cx| panel.show(look.open, cx));
            panels
        });
        // The largest size that fits is this one.
        cx.simulate_resize(size(
            px(layout.width + 64.),
            px(BELOW_TITLE_ROW + layout.height),
        ));
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        cx.update(|w, cx| assert_eq!(panel.read(cx).layout(w), Some(layout)));
        let sets: Vec<_> = cx.read(|cx| panel.read(cx).sets().cloned().collect());
        let sets: Vec<_> = sets.iter().collect();
        paint(cx);
        let homes = sets.iter().map(|set| cx.read(|cx| set.read(cx).homes()));
        let mut homes: BTreeMap<_, _> = homes.flatten().collect();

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
            let focused = |set: &&Entity<Parameters>| cx.update(|w, cx| set.read(cx).focused(w));
            tabbed.extend(sets.iter().find_map(focused));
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
        Self { homes, tabbed }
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
        live: || Box::new(preview::Still),
        ..example::REVERB
    };

    #[gpui::test]
    fn a_window_with_each_number_once_has_no_fault(cx: &mut TestAppContext) {
        const TEST: &str = concat!(
            "effect_panel::family::homes::tests::",
            "a_window_with_each_number_once_has_no_fault"
        );
        every_number_has_one_home(TEST, GAIN, &WHOLE, &[Look::default()], cx);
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
        const SHARED: Family = Family {
            sizes: |_| &[Layout::LARGE],
            cards: |panel, _, cx| {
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
        };
        let looks = [look(0, &[]), look(0, &[(0, 3.)]), look(1, &[])];
        assert_eq!(faults(GAIN, &SHARED, &looks, cx), [""; 0]);
        let found = faults(GAIN, &SHARED, &looks[1..], cx);
        assert_eq!(found, ["900 × 672: 2 Stereo Width has no home"]);
    }
}

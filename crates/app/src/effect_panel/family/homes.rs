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

/// In each language and in each size, each number of the device has a knob, a field or tabs in one
/// of these looks, and in no look two. Tab reaches all that one sees. `test` is the path of the
/// test that calls this, and it calls nothing else.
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
            let known = device.parameters().iter().map(|knob| knob.id);
            let without = (homeless.entry(size.clone())).or_insert_with(|| known.collect());
            for (id, count) in shown.homes {
                without.remove(&id);
                let name = name(device, id);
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
        let missing = ids.into_iter().map(|id| name(device, id));
        faults.extend(missing.map(|name| format!("{size}: {name} has no home")));
    }
    faults
}

fn name(device: Face, id: u16) -> String {
    let knob = device.parameters().iter().find(|knob| knob.id == id);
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
        let params = cx.read(|cx| panel.read(cx).parameters.clone());
        paint(cx);
        let homes = cx.read(|cx| params.read(cx).homes());

        let mut tabbed = BTreeSet::new();
        let mut first = None;
        loop {
            let focus = cx.update(|w, cx| {
                let went = Parameters::tab(&[&params], false, w, cx);
                w.focused(cx).filter(|_| went)
            });
            paint(cx);
            if focus.is_none() || focus == first {
                break;
            }
            tabbed.extend(cx.update(|w, cx| params.read(cx).focused(w)));
            first = first.or(focus);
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

//! The window of the Wave Synth without a song behind it.

use super::*;
use crate::application::WINDOW;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::collections::{BTreeMap, BTreeSet};

const SLOT: u128 = 7;

fn data() -> PanelData {
    PanelData {
        slot: SLOT,
        effect: Face::Instrument(Instrument::WaveSynth),
        zones: vec![],
        track: "Lead".into(),
        side_chain: None,
        bypassed: false,
        values: BTreeMap::new(),
        automated: BTreeSet::new(),
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(data(), cx);
        layer
    });
    cx.simulate_resize(WINDOW);
    (view, cx)
}

/// Where the element with this id is, if it is there.
fn find(cx: &mut VisualTestContext, id: impl ToString) -> Option<Rect> {
    cx.debug_bounds(id.to_string().leak())
}

fn click(cx: &mut VisualTestContext, id: impl ToString) {
    let id = id.to_string();
    let bounds = find(cx, &id).unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
}

/// All pages, by what opens them. A part opens on the page Sound and beside other parts.
const PAGES: [&str; 15] = [
    "Sound",
    "Osc A",
    "Osc B",
    "Sub + Noise",
    "Filter",
    "Voices",
    "Env 1",
    "Env 2",
    "Env 3",
    "LFO 1",
    "LFO 2",
    "LFO 3",
    "LFO 4",
    "Effects",
    "Matrix",
];

fn open(cx: &mut VisualTestContext, page: &str) {
    if page != "Sound" {
        click(cx, "wave-Sound");
    }
    click(cx, format!("wave-{page}"));
}

fn knobs(cx: &mut VisualTestContext) -> Vec<(u16, Rect)> {
    let ids = Instrument::WaveSynth.parameters().iter().map(|p| p.id);
    let shown = |id| Some((id, find(cx, format!("knob-{id}"))?));
    ids.filter_map(shown).collect()
}

/// A screen reader finds each one once, or else GPUI panics, and none lies on another.
#[gpui::test]
fn every_knob_of_a_page_exists_once(cx: &mut TestAppContext) {
    let (_, cx) = setup(cx);
    cx.simulate_accessibility_activation();
    let frame = find(cx, format!("effect-{SLOT}")).unwrap();
    for page in PAGES {
        open(cx, page);
        let shown = knobs(cx);
        for (i, (id, bounds)) in shown.iter().enumerate() {
            let is_inside = !bounds.is_empty() && bounds.intersect(&frame) == *bounds;
            assert!(is_inside, "{page}: {id} at {bounds:?}");
            for (other, under) in &shown[..i] {
                let both = bounds.intersect(under);
                assert!(both.is_empty(), "{page}: {id} lies on {other}");
            }
        }
    }
}

#[gpui::test]
fn every_knob_is_on_some_page(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let mut missing: BTreeSet<_> = Instrument::WaveSynth
        .parameters()
        .iter()
        .map(|p| p.id)
        .collect();
    for sync in [0., 1.] {
        view.update(cx, |v, cx| {
            let mut data = data();
            data.values = [4402, 4502, 4602, 4702].map(|id| (id, sync)).into();
            v.set_data(vec![data], cx);
        });
        for page in PAGES {
            open(cx, page);
            for (id, _) in knobs(cx) {
                missing.remove(&id);
            }
        }
    }
    // The points of drawn LFOs, and what is on the page Effects.
    missing.retain(|id| !(4400..4800).contains(id) || id % 100 < 10);
    missing.retain(|id| *id < 6000);
    assert_eq!(missing, BTreeSet::new());
}

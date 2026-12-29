//! The window of the Wave Synth without a song behind it.

use super::*;
use crate::application::WINDOW;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_project_session::wave_synth::{Passing, Stage};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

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
        wave: WaveView::default(),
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

/// What a note does that has just begun.
fn view(moved: &[(u16, f32)]) -> View {
    let passing = Passing {
        stage: Stage::Decay,
        way: 0.4,
        level: 0.8,
    };
    let mut places = TARGETS.map(|id| {
        let knob = parameter(id);
        knob.to_unit(knob.default) as f32
    });
    for (id, place) in moved {
        places[TARGETS.iter().position(|target| target == id).unwrap()] = *place;
    }
    View {
        moved: places,
        envelopes: [passing; 3],
        lfos: [0.25; 4],
        voices: 1,
        keys: 1 << 60,
    }
}

/// Counts how often the controls and the pictures are drawn again.
struct Drawn([Rc<Cell<usize>>; 2]);

impl Drawn {
    fn new(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Self {
        let counts = [0, 1].map(|_| Rc::<Cell<usize>>::default());
        let [controls, pictures] = counts.clone();
        layer.update(cx, |layer, cx| {
            let panel = &layer.get(SLOT).unwrap().panel;
            let live = panel.read(cx).live.clone().unwrap();
            let count = |of: Rc<Cell<usize>>| move || of.set(of.get() + 1);
            let (controls, pictures) = (count(controls), count(pictures));
            cx.observe(&panel.clone(), move |_, _, _| controls())
                .detach();
            cx.observe(&live, move |_, _, _| pictures()).detach();
        });
        Self(counts)
    }

    fn take(&self) -> [usize; 2] {
        self.0.each_ref().map(|count| count.take())
    }
}

fn hear(layer: &Entity<Panels>, view: Option<View>, cx: &mut VisualTestContext) {
    layer.update(cx, |layer, cx| layer.set_waves(|_| view, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn the_stage_repaints_alone(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let drawn = Drawn::new(&layer, cx);
    for place in [0.2, 0.3, 0.3, 0.4] {
        hear(&layer, Some(view(&[(4102, place)])), cx);
    }
    // The same twice is one picture.
    assert_eq!(drawn.take(), [0, 3]);
}

#[gpui::test]
fn silence_draws_nothing(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let drawn = Drawn::new(&layer, cx);
    hear(&layer, None, cx);
    assert_eq!(drawn.take(), [0, 0]);
    hear(&layer, Some(view(&[])), cx);
    // The LFOs go on behind the last note, but no voice sounds.
    for phase in [0.3, 0.4, 0.5] {
        let silent = View {
            voices: 0,
            keys: 0,
            lfos: [phase; 4],
            ..view(&[])
        };
        hear(&layer, Some(silent), cx);
    }
    hear(&layer, None, cx);
    // One picture of the note, and one of the end.
    assert_eq!(drawn.take(), [0, 2]);
}

/// Each picture of a Stage takes some milliseconds.
#[gpui::test]
fn ten_open_windows_move_in_turn(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let counts = [0; 10].map(|_| Rc::<Cell<usize>>::default());
    layer.update(cx, |layer, cx| {
        for (slot, count) in counts.iter().enumerate() {
            let slot = 100 + slot as u128;
            layer.open(PanelData { slot, ..data() }, cx);
            let live = layer.get(slot).unwrap().panel.read(cx).live.clone();
            let count = count.clone();
            let add = move |_: &mut Panels, _, _: &mut Context<Panels>| count.set(count.get() + 1);
            cx.observe(&live.unwrap(), add).detach();
        }
    });
    for n in 0..20 {
        hear(&layer, Some(view(&[(4102, n as f32 * 0.04)])), cx);
        let moved: usize = counts.iter().map(|count| count.get()).sum();
        assert!(moved <= 2 * (n + 1), "{moved} in {n}");
    }
    let [behind @ .., front] = counts.map(|count| count.get());
    assert_eq!((front, behind), (20, [2; 9]));
}

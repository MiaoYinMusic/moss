//! The window of the Wave Synth without a song behind it.

use super::*;
use crate::application::WINDOW;
use gpui::{KeyDownEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext};
use moss_project_session::wave_synth::{CATEGORIES, LfoPoint, Passing, Stage};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

mod effects;
mod hands;
mod modulation;
mod motion;
mod places;
mod rings;

const SLOT: u128 = 7;

fn data() -> PanelData {
    PanelData {
        slot: SLOT,
        effect: Face::Instrument(Instrument::WaveSynth),
        zones: vec![],
        turns: vec![],
        track: "Lead".into(),
        side_chain: None,
        bypassed: false,
        values: BTreeMap::new(),
        automated: BTreeSet::new(),
        sound: Sound::default(),
        is_tried: false,
        fitted: Vec::new(),
        wave: WaveView::default(),
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Panels>, &mut VisualTestContext) {
    setup_with(data(), cx)
}

fn setup_with(
    data: PanelData,
    cx: &mut TestAppContext,
) -> (Entity<Panels>, &mut VisualTestContext) {
    // Only the tests of the motion wait for it.
    cx.update(|cx| cx.set_global(widgets::Still));
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut layer = Panels::default();
        layer.open(data, cx);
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
    click(
        cx,
        format!("wave-{}", page.replace(" + ", "-").replace(' ', "-")),
    );
}

fn knobs(cx: &mut VisualTestContext) -> Vec<(u16, Rect)> {
    let ids = Instrument::WaveSynth.parameters().iter().map(|p| p.id);
    let shown = |id| Some((id, find(cx, format!("knob-{id}"))?));
    ids.filter_map(shown).collect()
}

/// A screen reader finds each one once, or else GPUI panics, and none lies on another.
#[gpui::test]
fn every_knob_of_a_page_exists_once(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    cx.simulate_accessibility_activation();
    let corner = find(cx, format!("effect-{SLOT}")).unwrap().origin;
    for page in PAGES {
        open(cx, page);
        let shown = knobs(cx);
        let cards = layer.read_with(cx, |layer, cx| {
            layer.get(SLOT).unwrap().panel.read(cx).wave.cards()
        });
        for (i, (id, bounds)) in shown.iter().enumerate() {
            let holds = |&(x, y, w, h): &Frame| {
                let card = Rect::new(corner + point(px(x), px(y)), size(px(w), px(h)));
                !bounds.is_empty() && bounds.intersect(&card) == *bounds
            };
            // The level of all is beside the tabs.
            let is_inside = *id == 4000 || cards.iter().any(holds);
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
            for lfo in [4400, 4500, 4600, 4700] {
                // Drawn, with all points on. Each has a time of its own.
                data.values.extend([(lfo, 6.), (lfo + 2, sync)]);
                let points = (0..16).flat_map(|n| {
                    let on = lfo + 10 + 4 * n;
                    [(on, 1.), (on + 1, 5. * f64::from(n))]
                });
                data.values.extend(points);
            }
            v.set_data(vec![data], cx);
        });
        for page in PAGES {
            open(cx, page);
            let tiles: Vec<_> = match page {
                "Effects" => (6000..6700).step_by(100).collect(),
                _ => vec![0],
            };
            for tile in tiles {
                if tile != 0 {
                    click(cx, format!("wave-effect-{tile}"));
                }
                for (id, _) in knobs(cx) {
                    missing.remove(&id);
                }
            }
            for on in (4410..4800).filter(|id| id % 100 >= 10) {
                if find(cx, format!("point-{on}")).is_some() {
                    missing.retain(|id| !(on..on + 3).contains(id));
                }
                if find(cx, format!("line-{on}")).is_some() {
                    missing.remove(&(on + 3));
                }
            }
        }
    }
    // An effect has its place by its tile.
    missing.retain(|id| Instrument::WaveSynth.parameter(*id).unwrap().name != "Place");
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
        random: [0.8; 4],
        up: 0.,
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

fn live(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Entity<Live> {
    layer.read_with(cx, |layer, cx| {
        let panel = layer.get(SLOT).unwrap().panel.read(cx);
        panel.live.clone().unwrap()
    })
}

/// The values that hands have turned knobs to, and whether each was the end of a gesture.
fn turns(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<Turned>>> {
    let turns = Rc::<RefCell<Vec<Turned>>>::default();
    let all = turns.clone();
    layer.update(cx, |_, cx| {
        cx.subscribe(&cx.entity(), move |_, _, event, _| {
            if let PanelEvent::Turn {
                knobs, finished, ..
            } = event
            {
                all.borrow_mut().push((knobs.clone(), *finished));
            }
        })
        .detach();
    });
    turns
}

type Turned = (Vec<(u16, f64)>, bool);

/// Presses in the middle of something, and moves so far with some steps.
fn drag(cx: &mut VisualTestContext, id: &str, by: Pos) {
    let from = find(cx, id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    drag_from(cx, from, by, Modifiers::none());
}

fn drag_from(cx: &mut VisualTestContext, from: Pos, by: Pos, modifiers: Modifiers) {
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    for n in 1..=4 {
        cx.simulate_mouse_move(from + by * (n as f32 / 4.), MouseButton::Left, modifiers);
    }
    cx.simulate_mouse_up(from + by, MouseButton::Left, modifiers);
}

#[gpui::test]
fn a_drag_in_the_picture_turns_position(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc B");
    let turns = turns(&layer, cx);
    // Half of the way from the lowest line to the highest.
    drag(cx, "table-1", point(px(0.), px(-0.26 * 226.)));
    let turned = turns.borrow();
    let (last, finished) = turned.last().unwrap();
    assert_eq!((last[0].0, *finished), (4132, true));
    assert!((last[0].1 - 50.).abs() < 0.5, "{last:?}");
    assert!(turned.iter().rev().skip(1).all(|(_, finished)| !finished));
}

#[gpui::test]
fn the_table_menu_has_all_categories_and_keys(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let turns = turns(&layer, cx);
    let has_menu = |cx: &mut VisualTestContext| layer.read_with(cx, |l, cx| l.has_menu(cx));
    let press = |key, cx: &mut VisualTestContext| menu_key(&layer, key, cx);
    click(cx, "knob-4101");
    assert!(has_menu(cx));
    let panel = find(cx, format!("effect-{SLOT}")).unwrap();
    let places: Vec<_> = (0..40)
        .map(|table| find(cx, format!("wavetable-{table}")).unwrap_or_else(|| panic!("{table}")))
        .collect();
    assert!(places.iter().all(|place| place.is_contained_within(&panel)));
    // Each category begins a column of its own.
    let first = CATEGORIES.map(|(_, table)| places[table]);
    assert!(first.is_sorted_by(|a, b| a.right() < b.left() && a.top() == b.top()));
    assert_eq!(places[8].left(), first[0].left());

    // Down, and to the next category.
    for key in ["down", "right", "down", "enter"] {
        press(key, cx);
    }
    assert_eq!(turns.take(), [(vec![(4101, 11.)], true)]);
    assert!(!has_menu(cx));

    click(cx, "knob-4101");
    press("escape", cx);
    assert!(!has_menu(cx));
    click(cx, "knob-4101");
    click(cx, "wavetable-26");
    assert_eq!(turns.take(), [(vec![(4101, 26.)], true)]);
    assert!(!has_menu(cx));
}

#[gpui::test]
fn the_bright_line_is_the_heard_frame(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(508.), px(226.)));
    let lines = |cx: &mut VisualTestContext| {
        live.read_with(cx, |live, _| [live.set_line(0, b), live.heard_line(0, b)])
    };
    let [set, heard] = lines(cx);
    assert_eq!(set, heard);
    hear(&layer, Some(view(&[(4102, 0.6)])), cx);
    let [still, heard] = lines(cx);
    assert_eq!(still, set);
    // Where the line of that frame is once somebody turns the knob to it.
    hear(&layer, None, cx);
    let data = PanelData {
        values: [(4102, 60.)].into(),
        ..data()
    };
    layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
    cx.run_until_parked();
    let near = |a: &Pos, b: &Pos| (a.y - b.y).abs() < px(0.01) && a.x == b.x;
    let [set, _] = lines(cx);
    assert!(set != still && set.iter().zip(&heard).all(|(a, b)| near(a, b)));
}

#[gpui::test]
fn no_table_leaves_its_picture(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(508.), px(226.)));
    for table in 0..40 {
        for position in [0., 25., 50., 75., 100.] {
            show(&layer, &[(4101, f64::from(table)), (4102, position)], cx);
            let line = live.read_with(cx, |live, _| live.set_line(0, b));
            let away = line.iter().find(|at| !b.contains(at));
            assert_eq!(away, None, "{table} at {position}");
        }
    }
}

#[gpui::test]
fn the_handle_turns_cutoff_and_resonance(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Filter");
    let turns = turns(&layer, cx);
    drag(cx, "filter-curve", point(px(-140.), px(-30.)));
    let turned = turns.borrow();
    let (last, _) = turned.last().unwrap();
    let ids: Vec<_> = last.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [4202, 4203]);
    // The picture is 560 points wide, and the cutoff was at its right end.
    let place = parameter(4202).to_unit(last[0].1);
    assert!((place - 0.75).abs() < 0.01, "{place}");
    assert!((last[1].1 - 40.).abs() < 0.5, "{last:?}");
    // One gesture is one step.
    let ends = turned.iter().filter(|(_, finished)| *finished).count();
    assert_eq!(ends, 1);
}

/// The song with these knobs.
fn show(layer: &Entity<Panels>, values: &[(u16, f64)], cx: &mut VisualTestContext) {
    let values = values.iter().copied().collect();
    let data = PanelData { values, ..data() };
    layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
    cx.run_until_parked();
}

#[gpui::test]
fn the_bright_curve_has_key_track_and_mix(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(560.), px(144.)));
    let mut highest = |mix: f64| {
        let knobs = [(4200, 1.), (4201, 1.), (4202, 500.), (4206, mix)];
        show(&layer, &knobs, cx);
        let line = live.read_with(cx, |live, _| live.response(true, b));
        f32::from(line.last().unwrap().y)
    };
    // The picture goes from 24 to -36 dB, and of the highest tone half is 6 dB less.
    assert!(highest(100.) > 140.);
    assert!((highest(50.) - 144. * 30. / 60.).abs() < 0.5);
    assert!((highest(0.) - 144. * 24. / 60.).abs() < 0.1);
    // A note an octave above C3 moves the bright curve, and the other stays.
    let mut curves = |cutoff: f64, key_track: f64, up: f32| {
        let knobs = [(4200, 1.), (4201, 1.), (4202, cutoff), (4205, key_track)];
        show(&layer, &knobs, cx);
        let places = knobs.map(|(id, value)| (id, parameter(id).to_unit(value) as f32));
        let view = View {
            up,
            ..view(&places[2..])
        };
        hear(&layer, Some(view), cx);
        live.read_with(cx, |live, _| {
            let cutoff = live.filter_as(true).heard_cutoff();
            ([false, true].map(|heard| live.response(heard, b)), cutoff)
        })
    };
    let ([set, heard], cutoff) = curves(500., 100., 12.);
    let ([still, higher], _) = curves(1000., 0., 12.);
    let is_near =
        |a: &[Pos], b: &[Pos]| (a.iter().zip(b)).all(|(a, b)| (a.y - b.y).abs() < px(0.1));
    assert!(is_near(&heard, &higher) && is_near(&higher, &still) && !is_near(&set, &heard));
    assert!((cutoff - 1000.).abs() < 1.);
    // So the same knobs make another picture for another note, and only if the filter follows it.
    open(cx, "Filter");
    let mut made_of = |key_track: f32, up: f32| {
        let view = View {
            up,
            ..view(&[(4205, key_track)])
        };
        hear(&layer, Some(view), cx);
        live.read_with(cx, |live, _| live.made_of((Picture::Filter, true)))
    };
    assert_ne!(made_of(1., 0.), made_of(1., 7.));
    assert_eq!(made_of(0., 0.), made_of(0., 7.));
}

/// Level is a square law, so at 50 % a sound has a quarter of its height.
#[gpui::test]
fn a_level_is_drawn_as_it_is_heard(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let live = live(&layer, cx);
    for (switch, level) in [(4100, 4115), (4130, 4145), (4160, 4163)] {
        let mut height = |percent: f64| {
            let others = [4100, 4130, 4160].map(|id| (id, f64::from(u8::from(id == switch))));
            show(&layer, &[&others[..], &[(level, percent)]].concat(), cx);
            let wave = live.read_with(cx, |live, _| live.wave(0.));
            wave.iter().fold(0_f32, |most, x| most.max(x.abs()))
        };
        let part = height(50.) / height(100.);
        assert!((part - 0.25).abs() < 1e-3, "{level}: {part}");
    }
    let b = Rect::new(point(px(0.), px(0.)), size(px(492.), px(144.)));
    let mut heights = |percent: f64| {
        show(&layer, &[(4163, percent), (4172, percent)], cx);
        let lines = live.read_with(cx, |live, _| [live.sub_line(b), live.noise_line(b)]);
        lines.map(|line| {
            let ys = line.iter().map(|at| f32::from(at.y - b.center().y).abs());
            ys.fold(0_f32, f32::max)
        })
    };
    let [half, whole] = [50., 100.].map(&mut heights);
    for (half, whole) in half.into_iter().zip(whole) {
        assert!((half / whole - 0.25).abs() < 1e-3, "{half} of {whole}");
    }
}

/// A curve goes through what lies between two numbers. The sound takes the nearest one.
#[gpui::test]
fn a_number_between_two_is_drawn_as_it_is_heard(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let live = live(&layer, cx);
    let mut wave = |id: u16, value: f64| {
        let knobs = [(4100, 1.), (4130, 1.), (4160, 1.), (id, value)];
        show(&layer, &knobs, cx);
        live.read_with(cx, |live, _| live.wave(0.))
    };
    for (id, between, whole) in [(4135, 0.6, 1.), (4136, 6.6, 7.), (4162, -1.6, -2.)] {
        assert!(wave(id, between) == wave(id, whole), "{id}");
        assert!(wave(id, whole) != wave(id, 0.), "{id}");
    }
    open(cx, "Osc A");
    let mut unison = |voices: f64| {
        show(&layer, &[(4108, voices)], cx);
        live.read_with(cx, |live, _| live.made_of((Picture::Unison(0), true)))
    };
    assert_eq!(unison(6.6), unison(7.));
    assert_ne!(unison(6.4), unison(7.));
}

#[gpui::test]
fn formant_and_comb_have_a_curve(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Filter");
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(560.), px(144.)));
    for (kind, most) in [(0., 0..=1), (8., 6..=400), (9., 6..=400), (10., 2..=6)] {
        let data = PanelData {
            values: [(4201, kind), (4202, 500.), (4203, 60.)].into(),
            ..data()
        };
        layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
        cx.run_until_parked();
        let line = live.read_with(cx, |live, _| live.response(false, b));
        assert!(line.iter().all(|at| at.y > b.top() && at.y < b.bottom()));
        let hills = line
            .windows(3)
            .filter(|p| p[1].y < p[0].y && p[1].y <= p[2].y);
        let hills = hills.count();
        assert!(most.contains(&hills), "{kind}: {hills}");
    }
}

/// Somebody with a newer Moss chose them. The synth is silent, but its window can be open.
#[gpui::test]
fn an_item_that_is_not_there_breaks_no_picture(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    cx.simulate_accessibility_activation();
    let live = live(&layer, cx);
    let turns = turns(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(492.), px(144.)));
    // Each menu so many places behind its last item, with everything on and in time.
    let mut lines = |more: usize| {
        let knobs = Instrument::WaveSynth.parameters().iter();
        let values = knobs.filter_map(|p| match p.items() {
            Some(items) => Some((p.id, (items.len() - 1 + more) as f64)),
            None if ["On", "Sync"].contains(&p.name) => Some((p.id, 1.)),
            None => None,
        });
        // A macro as the source, because it says what it moves.
        let modulations = [1, 7].map(|source| Modulation {
            source,
            target: 0,
            amount: 10.,
            both: false,
            via: Some(SOURCES.len() - 1 + more),
        });
        let wave = WaveView {
            modulations: modulations.into(),
        };
        let data = PanelData {
            values: values.collect(),
            wave,
            ..data()
        };
        layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
        cx.run_until_parked();
        for page in PAGES {
            open(cx, page);
            let menus = knobs_of_menus(cx);
            for id in menus {
                click(cx, format!("knob-{id}"));
                // Return takes what is marked, and nothing here is what the song has.
                menu_key(&layer, "enter", cx);
                let chosen = turns.take();
                assert!(more == 0 || chosen.is_empty(), "{chosen:?}");
                if layer.read_with(cx, |layer, cx| layer.has_menu(cx)) {
                    menu_key(&layer, "escape", cx);
                }
            }
        }
        let via = read(cx).into_iter().filter(|it| it[1] == "Unknown").count();
        assert_eq!(via, 2 * more, "on the page Matrix");
        click(cx, "matrix-via-0");
        menu_key(&layer, "escape", cx);
        live.read_with(cx, |live, _| [live.sub_line(b), live.noise_line(b)])
    };
    assert_eq!(lines(0), lines(1));
}

/// The knobs of this page that open a menu.
fn knobs_of_menus(cx: &mut VisualTestContext) -> Vec<u16> {
    let ids = knobs(cx).into_iter().map(|(id, _)| id);
    ids.filter(|id| parameter(*id).items().is_some()).collect()
}

/// A menu is open and takes it.
fn menu_key(layer: &Entity<Panels>, key: &'static str, cx: &mut VisualTestContext) {
    let event = KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    assert!(cx.update(|w, cx| layer.update(cx, |layer, cx| layer.menu_key(&event, w, cx))));
    cx.run_until_parked();
}

/// What the panel wants an LFO to become.
fn drawn(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<LfoPoint>>> {
    let drawn = Rc::<RefCell<Vec<LfoPoint>>>::default();
    let last = drawn.clone();
    layer.update(cx, |_, cx| {
        cx.subscribe(&cx.entity(), move |_, _, event, _| {
            if let PanelEvent::DrawLfo { lfo: 1, points, .. } = event {
                last.replace(points.clone());
            }
        })
        .detach();
    });
    drawn
}

/// The song with LFO 2 as it is drawn there. The points take numbers from 1 on.
fn show_points(layer: &Entity<Panels>, points: &[LfoPoint], cx: &mut VisualTestContext) {
    let mut values = BTreeMap::from([(4500, 6.)]);
    for (n, point) in points.iter().enumerate() {
        let id = 4510 + 4 * n as u16;
        let parts = [1., point.time, point.level, point.curve];
        values.extend((id..).zip(parts));
    }
    let data = PanelData { values, ..data() };
    layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
    cx.run_until_parked();
}

#[gpui::test]
fn a_jump_stands_upright(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    show_points(&layer, &lfo::drawing(0), cx);
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(832.), px(178.)));
    let line = live.read_with(cx, |live, _| live.lfo_line(4, b));
    let slanted = |pair: &&[Pos]| pair[0].y != pair[1].y && pair[1].x - pair[0].x > px(0.1);
    assert_eq!(line.windows(2).find(slanted), None);
    let jumps = line.windows(2).filter(|pair| pair[0].y != pair[1].y);
    assert_eq!(jumps.count(), 3);
}

/// A place in the large picture of an LFO, in percent of a cycle and of the height.
fn in_lfo(cx: &mut VisualTestContext, time: f32, level: f32) -> Pos {
    let b = find(cx, "lfo-picture").unwrap();
    let field = b.size - size(px(32.), px(32.));
    let way = point(
        field.width * (time * 0.01),
        field.height * (1. - level * 0.01),
    );
    b.origin + point(px(16.), px(16.)) + way
}

fn double_click(cx: &mut VisualTestContext, at: Pos) {
    for click_count in [1, 2] {
        let (position, modifiers) = (at, Modifiers::none());
        cx.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        });
        cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
    }
}

fn rounded(points: &[LfoPoint]) -> Vec<[i32; 3]> {
    let parts = |p: &LfoPoint| [p.time, p.level, p.curve].map(|x| x.round() as i32);
    let mut points: Vec<_> = points.iter().map(parts).collect();
    points.sort();
    points
}

#[gpui::test]
fn drawing_makes_moves_bends_and_removes_a_point(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "LFO 2");
    let (drawn, turns) = (drawn(&layer, cx), turns(&layer, cx));
    // A sine from the menu becomes points, and the new one is among them. It is near a line of
    // the grid, which has 8 parts without Sync.
    let at = in_lfo(cx, 62.7, 90.);
    double_click(cx, at);
    let points = drawn.take();
    let wanted = [
        [0, 50, 43],
        [25, 100, -43],
        [50, 50, 43],
        [63, 90, 0],
        [75, 0, -43],
    ];
    assert_eq!(rounded(&points), wanted);
    assert_eq!(points.last().unwrap().time, 62.5);
    show_points(&layer, &points, cx);

    // The newest point is the last, so its switch is 4526.
    let by = in_lfo(cx, 70., 40.) - in_lfo(cx, 62.5, 90.);
    drag(cx, "point-4526", by);
    let turned = turns.take();
    let ids: Vec<_> = turned[0].0.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [4527, 4528]);
    // The end is a drawing, so that Cmd-Z takes it back.
    assert!(turned.iter().all(|(_, finished)| !finished));
    let moved = [
        [0, 50, 43],
        [25, 100, -43],
        [50, 50, 43],
        [70, 40, 0],
        [75, 0, -43],
    ];
    assert_eq!(rounded(&drawn.take()), moved);
    // Straight up, its time stays beside the line at 75 %.
    let beside = |time| {
        let mut points = points.clone();
        points.last_mut().unwrap().time = time;
        points
    };
    show_points(&layer, &beside(74.7), cx);
    drag(cx, "point-4526", point(px(0.), px(-4.)));
    assert_eq!(
        drawn
            .take()
            .iter()
            .filter(|point| (point.time - 74.7).abs() < 0.01)
            .count(),
        1
    );
    turns.take();
    show_points(&layer, &points, cx);
    // A double-click opens no field for its time.
    let at = find(cx, "point-4526").unwrap().center();
    double_click(cx, at);
    let time = layer.read_with(cx, |layer, cx| {
        let panel = layer.get(SLOT).unwrap().panel.read(cx);
        panel.parameters.read(cx).editor(4527).is_some()
    });
    assert!(!time && drawn.borrow().is_empty() && turns.borrow().is_empty());

    // The line from 0 to 25 % rises. Only with Shift it goes with the hand.
    let line = in_lfo(cx, 12., 60.);
    let up = point(px(0.), px(-20.));
    drag_from(cx, line, up, Modifiers::none());
    assert!(turns.borrow().is_empty() && drawn.borrow().is_empty());
    drag_from(cx, line, up, Modifiers::shift());
    assert_eq!(rounded(&drawn.take())[0], [0, 50, 63]);
    // The last line leads to the first point of the next cycle. It rises too.
    let line = in_lfo(cx, 90., 60.);
    drag_from(cx, line, up, Modifiers::shift());
    assert!(rounded(&drawn.take()).contains(&[75, 0, -23]));

    let at = in_lfo(cx, 25., 100.);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(drawn.borrow().iter().all(|point| point.time != 25.));
    assert_eq!(drawn.borrow().len(), 4);

    click(cx, "lfo-drawings");
    click(cx, "drawing-0");
    let steps = [[0, 100, 100], [25, 50, 100], [50, 75, 100], [75, 25, 100]];
    assert_eq!(rounded(&drawn.borrow()), steps);
}

#[gpui::test]
fn sixteen_points_are_the_end(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "LFO 2");
    let drawn = drawn(&layer, cx);
    click(cx, "lfo-drawings");
    click(cx, "drawing-2");
    let points = drawn.take();
    assert_eq!(points.len(), 16);
    show_points(&layer, &points, cx);
    let refused = |cx: &mut VisualTestContext| {
        layer.read_with(cx, |layer, cx| {
            layer.get(SLOT).unwrap().panel.read(cx).refused
        })
    };
    assert_eq!(refused(cx), None);
    let at = in_lfo(cx, 52., 50.);
    double_click(cx, at);
    assert!(drawn.borrow().is_empty());
    assert!(refused(cx).unwrap().contains("16 points"));
    // The next press that works takes the text away.
    let at = in_lfo(cx, points[3].time as f32, points[3].level as f32);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    assert_eq!(drawn.borrow().len(), 15);
    assert_eq!(refused(cx), None);
}

#[gpui::test]
fn a_dot_runs_along_envelopes_and_lfos(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(124.), px(32.)));
    let dots = |cx: &mut VisualTestContext| {
        live.read_with(cx, |live, _| [live.envelope_dot(1, b), live.lfo_dot(3, b)])
    };
    assert_eq!(dots(cx), [None; 2]);
    let mut view = view(&[]);
    let mut last = None;
    for (stage, way, level) in [
        (Stage::Attack, 0.5, 0.5),
        (Stage::Hold, 0.5, 1.),
        (Stage::Decay, 0.5, 0.1),
        (Stage::Sustain, 0., 0.),
        (Stage::Release, 0.5, 0.),
    ] {
        view.envelopes[1] = Passing { stage, way, level };
        hear(&layer, Some(view), cx);
        let [Some(at), Some(lfo)] = dots(cx) else {
            panic!("no dot in {stage:?}")
        };
        // Hold is 0 ms long, so the note is there at the end of the attack.
        assert!(last.is_none_or(|last| at.x >= last), "{stage:?}");
        last = Some(at.x);
        // A quarter of a sine from 0 up to its top.
        assert!((lfo.x - px(5. + 114. / 4.)).abs() < px(0.01) && lfo.y < px(5.1));
    }
}

/// There is no room for more beside the name, and Random has no picture without a note.
#[gpui::test]
fn a_tile_says_at_most_three_digits_or_that_it_is_random(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let first = [1, 3].map(sources::first_id);
    let amp = sources::first_id(0);
    let mut says = |values: &[(u16, f64)], source| {
        show(&layer, values, cx);
        layer.read_with(cx, |layer, cx| {
            let panel = layer.get(SLOT).unwrap().panel.read(cx);
            sources::speed(panel.parameters.read(cx), source)
        })
    };
    assert_eq!(says(&[(amp, 899.6)], 0), "900 ms");
    assert_eq!(says(&[(first[0], 102.95)], 1), "A 103 ms");
    assert_eq!(says(&[(first[0], 1.234)], 1), "A 1.2 ms");
    assert_eq!(says(&[(first[1] + 1, 12.345)], 3), "12.3 Hz");
    assert_eq!(says(&[(first[1], 5.)], 3), "Random");
}

/// A note hears one level for a whole cycle, and nobody knows the next.
#[gpui::test]
fn random_has_one_level_in_a_cycle(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    show(&layer, &[(4500, 5.)], cx);
    let live = live(&layer, cx);
    let b = Rect::new(point(px(0.), px(0.)), size(px(832.), px(178.)));
    let line = live.read_with(cx, |live, _| live.lfo_line(4, b));
    assert!(line.iter().all(|at| at.y == line[0].y), "{line:?}");
    // While a note sounds, that is the one that it hears.
    hear(&layer, Some(view(&[])), cx);
    let (line, dot) = live.read_with(cx, |live, _| (live.lfo_line(4, b), live.lfo_dot(4, b)));
    // The curve has 16 points of the screen around it.
    let y = px(16. + 0.2 * (178. - 32.));
    assert!(
        (line.iter().chain(&dot)).all(|at| (at.y - y).abs() < px(0.1)),
        "{line:?} {dot:?}"
    );
    open(cx, "LFO 2");
    let made_of = |cx: &mut VisualTestContext| {
        live.read_with(cx, |live, _| live.made_of((Picture::Large(4), false)))
    };
    let before = made_of(cx);
    let next = View {
        random: [0.3; 4],
        ..view(&[])
    };
    hear(&layer, Some(next), cx);
    assert_ne!(before, made_of(cx));
    hear(&layer, None, cx);
    // So it has one as points, too.
    let drawn = drawn(&layer, cx);
    let at = in_lfo(cx, 70., 80.);
    double_click(cx, at);
    assert_eq!(rounded(&drawn.take()), [[0, 50, 100], [70, 80, 0]]);
}

/// The menus and the field for a value close with any press beside them.
#[gpui::test]
fn a_press_in_the_picture_of_an_lfo_closes_what_is_open(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    show_points(&layer, &lfo::drawing(0), cx);
    open(cx, "LFO 2");
    let is_typed = |cx: &mut VisualTestContext| {
        layer.read_with(cx, |layer, cx| {
            let panel = layer.get(SLOT).unwrap().panel.read(cx);
            panel.parameters.read(cx).editor(4501).is_some()
        })
    };
    // Beside the lines and points, and on a point.
    for (time, level) in [(12., 30.), (0., 100.)] {
        for menu in ["lfo-drawings", "knob-4500"] {
            click(cx, menu);
            assert!(layer.read_with(cx, |layer, cx| layer.has_menu(cx)));
            let at = in_lfo(cx, time, level);
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            assert!(
                !layer.read_with(cx, |layer, cx| layer.has_menu(cx)),
                "{menu} at {time}"
            );
        }
        let rate = find(cx, "knob-4501").unwrap().center();
        double_click(cx, rate);
        cx.run_until_parked();
        assert!(is_typed(cx));
        let at = in_lfo(cx, time, level);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        assert!(!is_typed(cx), "at {time}");
    }
}

/// Somebody else chooses a shape from the menu while a point is in the hand.
#[gpui::test]
fn a_drag_of_a_point_keeps_the_drawing(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let steps = lfo::drawing(0);
    show_points(&layer, &steps, cx);
    open(cx, "LFO 2");
    let drawn = drawn(&layer, cx);
    let from = find(cx, "point-4514").unwrap().center();
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    let to = from + (in_lfo(cx, 35., 40.) - in_lfo(cx, 25., 50.));
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    let mut values = BTreeMap::from([(4500, 1.)]);
    for (n, point) in steps.iter().enumerate() {
        let id = 4510 + 4 * n as u16;
        values.extend((id..).zip([1., point.time, point.level, point.curve]));
    }
    let values: Vec<_> = values.into_iter().collect();
    show(&layer, &values, cx);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    let moved = [[0, 100, 100], [35, 40, 100], [50, 75, 100], [75, 25, 100]];
    assert_eq!(rounded(&drawn.take()), moved);
}

/// A shape from the menu becomes a drawing as soon as somebody changes it.
#[gpui::test]
fn a_shape_from_the_menu_can_be_bent(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    // A triangle, and the points of a drawing from before.
    let old = [(4500, 1.), (4514, 1.), (4515, 80.), (4526, 1.), (4527, 90.)];
    show(&layer, &old, cx);
    open(cx, "LFO 2");
    let (drawn, turns) = (drawn(&layer, cx), turns(&layer, cx));
    let line = in_lfo(cx, 20., 50.);
    let up = point(px(0.), px(-20.));
    drag_from(cx, line, up, Modifiers::none());
    assert!(turns.borrow().is_empty() && drawn.borrow().is_empty());
    drag_from(cx, line, up, Modifiers::shift());
    assert_eq!(rounded(&drawn.take()), [[0, 0, 20], [50, 100, 0]]);
    // One hears it from the first move on, and the end is one drawing.
    let turned = turns.take();
    assert!(turned.iter().all(|(_, finished)| !finished));
    let first: BTreeMap<_, _> = turned[0].0.iter().copied().collect();
    assert_eq!(
        [4500, 4510, 4514, 4526].map(|id| first[&id]),
        [6., 1., 1., 0.]
    );
    // A screen reader hears how the line is now, and not how the knob for it stands.
    cx.simulate_accessibility_activation();
    show(&layer, &[(4500, 0.)], cx);
    let is_line = |[_, name, _]: &[String; 3]| name == "Line after Point 1";
    let [_, _, value] = read(cx).into_iter().find(is_line).unwrap();
    assert_eq!(value, value_of(parameter(4513), 43.));
}

/// The tabs lie on the title of all panels.
#[gpui::test]
fn a_long_name_of_a_track_ends_before_the_tabs(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let mut name = |track: &str| {
        let data = PanelData {
            track: track.into(),
            ..data()
        };
        layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
        cx.run_until_parked();
        find(cx, "title-track").unwrap()
    };
    let short = name("Lead");
    let long = name("Lead double, second verse, take three, wider than the one of the chorus");
    let tab = find(cx, "wave-Sound").unwrap();
    assert!(long.right() < tab.left(), "{long:?} and {tab:?}");
    assert!(long.left() == short.left() && long.size.width > px(150.));
}

/// Role, name and value of each control in the last picture, as a screen reader gets them.
fn read(cx: &mut VisualTestContext) -> Vec<[String; 3]> {
    let tree = cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.debug_a11y_tree_json().unwrap()
    });
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = tree["nodes"].as_object().unwrap().values();
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    let nodes = nodes.map(|node| {
        let aria = &node["aria"];
        let value = ["value", "toggled", "selected"].map(|key| match &aria[key] {
            serde_json::Value::Bool(is) => is.to_string(),
            value => text(value),
        });
        [text(&aria["role"]), text(&aria["label"]), value.concat()]
    });
    nodes.collect()
}

#[gpui::test]
fn every_control_has_a_role_a_name_and_a_value(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    cx.simulate_accessibility_activation();
    show_points(&layer, &lfo::drawing(0), cx);
    let check = |cx: &mut VisualTestContext, page: &str| {
        let all = read(cx);
        for [role, name, value] in &all {
            // A pane without a name only holds others.
            let is_control = !matches!(&**role, "GenericContainer" | "Window" | "Label");
            assert!(
                !is_control || !name.is_empty(),
                "{page}: a {role} has no name"
            );
            let has_value = matches!(&**role, "Slider" | "Switch" | "Tab");
            assert!(
                !has_value || !value.is_empty(),
                "{page}: {name} has no value"
            );
        }
        all
    };
    for page in PAGES {
        open(cx, page);
        let count = knobs(cx).len();
        let all = check(cx, page);
        if page == "LFO 2" {
            let point = ["Slider", "Point 2", "Time 25 %, Level 50 %"];
            assert!(all.iter().any(|it| *it == point));
            assert!(all.iter().any(|it| it[1] == "Line after Point 4"));
        }
        let roles = ["Slider", "Switch", "Button"];
        for button in ["Bypass", "Close"] {
            assert_eq!(
                all.iter().filter(|it| it[1] == button).count(),
                1,
                "{page}: {button}"
            );
        }
        let read = all.iter().filter(|it| roles.contains(&&*it[0])).count();
        assert!(read >= count, "{page}: {read} of {count}");
    }
    open(cx, "Osc A");
    click(cx, "knob-4101");
    let all = check(cx, "the tables");
    let tables = all.iter().filter(|it| it[0] == "MenuItem").count();
    assert_eq!(tables, menus::names().len());
}

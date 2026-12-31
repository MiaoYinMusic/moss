//! What lies on the knobs that sources move.

use super::*;

/// These as in `SOURCES`.
pub(super) const ENV_2: usize = 1;
const ENV_3: usize = 2;
pub(super) const LFO_1: usize = 3;
const MACRO_1: usize = 7;

pub(super) fn moves(source: usize, id: u16, amount: f64) -> Modulation {
    let target = TARGETS.iter().position(|target| *target == id).unwrap();
    let both = (3..7).contains(&source);
    Modulation {
        source,
        target,
        amount,
        both,
        via: None,
    }
}

pub(super) fn assigned(values: &[(u16, f64)], modulations: &[Modulation]) -> PanelData {
    PanelData {
        values: values.iter().copied().collect(),
        wave: WaveView {
            modulations: modulations.to_vec(),
        },
        ..data()
    }
}

pub(super) fn set(layer: &Entity<Panels>, data: PanelData, cx: &mut VisualTestContext) {
    layer.update(cx, |layer, cx| layer.set_data(vec![data], cx));
    cx.run_until_parked();
}

pub(super) fn rings(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Entity<Rings> {
    layer.read_with(cx, |layer, cx| {
        let panel = layer.get(SLOT).unwrap().panel.read(cx);
        panel.rings.clone().unwrap()
    })
}

#[gpui::test]
fn a_ring_shows_the_range(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let knob = find(cx, "knob-4102").unwrap();
    let rings = rings(&layer, cx);
    let mut ranges = |moves: &[Modulation]| {
        set(&layer, assigned(&[(4102, 40.)], moves), cx);
        rings.read_with(cx, |rings, _| {
            let arcs = rings.arcs().iter().map(|(at, n, range, source, _)| {
                assert!(knob.contains(&at.center()));
                (*n, range.map(|end| (end * 100.).round()), *source)
            });
            arcs.collect::<Vec<_>>()
        })
    };
    // From the knob to one side, and around it.
    let both = [moves(ENV_2, 4102, 25.), moves(LFO_1, 4102, 40.)];
    let there = [(0, [40., 65.], ENV_2), (1, [20., 60.], LFO_1)];
    assert_eq!(ranges(&both), there);
    // It ends where the knob does.
    assert_eq!(
        ranges(&[moves(ENV_2, 4102, 90.)]),
        [(0, [40., 100.], ENV_2)]
    );
    assert_eq!(ranges(&[moves(ENV_2, 4102, -60.)]), [(0, [40., 0.], ENV_2)]);
    // There is room for the three that move it furthest.
    let all = [
        moves(ENV_2, 4102, 5.),
        moves(ENV_3, 4102, -20.),
        moves(LFO_1, 4102, 10.),
        moves(MACRO_1, 4102, 30.),
    ];
    let sources = ranges(&all).into_iter().map(|arc| arc.2);
    assert_eq!(sources.collect::<Vec<_>>(), [ENV_3, LFO_1, MACRO_1]);
    // What moves another knob is not here.
    assert_eq!(ranges(&[moves(ENV_2, 4202, 30.)]), []);
}

/// In points from the middle of the knob, in the picture of 0.2.14.
#[gpui::test]
fn the_arcs_of_the_synth_have_not_moved(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let middle = find(cx, "knob-4102").unwrap().center();
    let all = [
        moves(ENV_2, 4102, 25.),
        moves(LFO_1, 4102, 40.),
        moves(MACRO_1, 4102, -90.),
    ];
    set(&layer, assigned(&[(4102, 40.)], &all), cx);
    let ends = rings(&layer, cx).read_with(cx, |rings, _| rings.ends());
    let from_middle = |at: Pos| {
        let away = at - middle;
        [away.x, away.y].map(|way| (f32::from(way) * 100.).round() / 100.)
    };
    let ends: Vec<_> = ends.into_iter().map(|ends| ends.map(from_middle)).collect();
    assert_eq!(
        ends,
        [
            [[-10.44, -20.99], [14.94, -17.99]],
            [[-25.68, -4.57], [11.8, -23.67]],
            [[-13.17, -26.34], [-20.51, 20.01]],
        ]
    );
}

#[gpui::test]
fn dots_do_not_repaint_the_knobs(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Osc A");
    let moves = [moves(LFO_1, 4102, 40.), moves(ENV_2, 4114, 25.)];
    set(&layer, assigned(&[], &moves), cx);
    let rings = rings(&layer, cx);
    let dots = |cx: &mut VisualTestContext| rings.read_with(cx, |rings, cx| rings.dots(cx));
    assert_eq!(dots(cx), []);
    let drawn = Drawn::new(&layer, cx);
    let mut before = Pos::default();
    for place in [0.5, 0.6, 0.7] {
        // Nobody moves the level.
        hear(&layer, Some(view(&[(4102, place), (4115, place)])), cx);
        let dots = dots(cx);
        assert_eq!(
            dots.iter().map(|dot| dot.0).collect::<Vec<_>>(),
            [4102, 4114]
        );
        let knob = find(cx, "knob-4102").unwrap();
        let at = dots[0].1;
        // On its way around the right half.
        assert!(knob.contains(&at) && at.x > before.x && at.x >= knob.center().x);
        before = at;
    }
    assert_eq!(drawn.take(), [0, 3]);
}

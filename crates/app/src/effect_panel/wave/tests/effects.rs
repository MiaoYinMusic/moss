//! The tiles of the effects.

use super::modulation::{drop_at, events, lift, middle, to};
use super::*;

/// The ids of the switches of the tiles, from left to right.
fn tiles(cx: &mut VisualTestContext) -> Vec<u16> {
    let ids = [6000, 6100, 6200, 6300, 6400, 6500, 6600];
    let mut tiles = ids.map(|id| (middle(cx, &format!("wave-effect-{id}")).x, id));
    tiles.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    tiles.map(|tile| tile.1).into()
}

/// The ids whose values the picture on each tile was made of, by the number that tells them apart.
fn pictures(layer: &Entity<Panels>, cx: &mut VisualTestContext) -> Vec<usize> {
    let live = layer.read_with(cx, |layer, cx| {
        let panel = layer.get(SLOT).unwrap().panel.read(cx);
        panel.live.clone().unwrap()
    });
    live.read_with(cx, |live, _| {
        let made_of = |place| live.made_of((Picture::EffectTile(place), true));
        (0..7)
            .map(|place| made_of(place).iter().rev().nth(1).copied().unwrap() as usize)
            .collect()
    })
}

#[gpui::test]
fn a_tile_takes_its_picture_along(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Effects");
    let events = events(&layer, cx);
    let first = [6000, 6100, 6200, 6500, 6600, 6300, 6400];
    assert_eq!(tiles(cx), first);
    assert_eq!(pictures(&layer, cx), [0, 1, 2, 3, 4, 5, 6]);
    let goal = middle(cx, "wave-effect-6100");
    let pull = |cx: &mut VisualTestContext| {
        lift(cx, "wave-effect-6400");
        to(cx, goal + point(px(30.), px(12.)));
        assert_eq!(tiles(cx), [6000, 6400, 6100, 6200, 6500, 6600, 6300]);
        assert_eq!(pictures(&layer, cx), [0, 6, 1, 2, 3, 4, 5]);
    };
    pull(cx);
    assert!(layer.update(cx, |layer, cx| layer.escape(cx)));
    cx.run_until_parked();
    drop_at(cx, goal);
    assert_eq!(tiles(cx), first);
    assert_eq!(events.take(), []);
    pull(cx);
    drop_at(cx, goal);
    let slot = SLOT;
    let moved = PanelEvent::MoveEffect {
        slot,
        effect: "Reverb",
        place: 1,
    };
    assert_eq!(events.take(), [moved]);
    // A press alone only opens it.
    let tile = middle(cx, "wave-effect-6300");
    cx.simulate_click(tile, Modifiers::none());
    assert_eq!(events.take(), []);
    assert!(find(cx, "knob-6305").is_some());
}

#[gpui::test]
fn each_effect_draws_what_it_does(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    let on = [6000, 6100, 6200, 6300, 6400, 6500, 6600].map(|id| (id, 1.));
    let live = layer.read_with(cx, |layer, cx| {
        layer
            .get(SLOT)
            .unwrap()
            .panel
            .read(cx)
            .live
            .clone()
            .unwrap()
    });
    open(cx, "Effects");
    // Where the line of an effect is in its picture, at some places from the left.
    let mut line = |values: &[(u16, f64)], effect: usize, at: &[f32]| {
        let values: Vec<_> = on.iter().chain(values).copied().collect();
        rings::set(&layer, rings::assigned(&values, &[]), cx);
        live.read_with(cx, |live, _| {
            let line = live.effect_line(effect).unwrap();
            at.iter().map(|x| line(*x)).collect::<Vec<f32>>()
        })
    };
    // A Drive that does nothing is a sine, and one that folds turns back.
    let sine = line(&[(6003, 0.), (6002, 1.)], 0, &[0., 0.25, 0.5, 0.75]);
    let round = |all: Vec<f32>| all.iter().map(|y| (y * 100.).round()).collect::<Vec<_>>();
    assert_eq!(round(sine), [50., 14., 50., 86.]);
    let folded = line(&[(6003, 12.), (6002, 2.)], 0, &[0.125, 0.25]);
    assert!(folded[1] > folded[0], "{folded:?}");
    // The phaser takes most away where its filters turn a wave around.
    let place = |hz: f64| ((hz / 20.).log10() / 3.) as f32;
    let phaser = line(
        &[(6204, 1000.), (6205, 0.)],
        2,
        &[place(1000.), place(5000.)],
    );
    assert!(phaser[0] > 0.9 && phaser[1] < 0.6, "{phaser:?}");
    // An EQ lifts its middle, and a compressor lowers what is loud.
    let eq = line(
        &[(6504, 1000.), (6505, 12.)],
        3,
        &[place(1000.), place(30.)],
    );
    assert_eq!(round(eq), [27., 50.]);
    let still = line(&[(6603, 1.)], 4, &[0.5, 1.]);
    let pressed = line(&[(6602, -40.), (6603, 8.)], 4, &[0.1, 1.]);
    assert!(pressed[1] > still[1] + 0.3, "{pressed:?}, {still:?}");
}

#[gpui::test]
fn the_dot_of_the_bell_stands_on_the_line(cx: &mut TestAppContext) {
    let (layer, cx) = setup(cx);
    open(cx, "Effects");
    let live = live(&layer, cx);
    for hz in [60., 1000., 8000.] {
        let bell = [(6500, 1.), (6504, hz), (6505, 12.)];
        rings::set(&layer, rings::assigned(&bell, &[]), cx);
        live.read_with(cx, |live, _| {
            let [_, (x, y), _] = live.eq_dots();
            let line = live.effect_line(3).unwrap()(x);
            assert!((line - y).abs() < 0.005, "{hz} Hz: {line}, {y}");
        });
    }
}

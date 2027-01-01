//! The window of the Arpeggiator against what the Arpeggiator plays.

use super::bench::{Bench, drawn, rhythm};
use super::*;
use crate::effect_panel::tests::center;
use family::{example::tests::open_example, homes, homes::Look};
use gpui::{TestAppContext, VisualTestContext};

const DEVICE: Face = Face::Midi(MidiEffect::Arpeggiator);

pub(super) struct Desk<'a> {
    pub panels: Entity<Panels>,
    pub panel: Entity<Panel>,
    pub bench: Bench,
    pub cx: &'a mut VisualTestContext,
}

pub(super) fn open<'a>(cx: &'a mut TestAppContext, own: &[(u16, f64)]) -> Desk<'a> {
    let (panels, cx) = open_example(cx, DEVICE, &ARPEGGIATOR);
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    let bench = Bench::new(own);
    let mut desk = Desk {
        panels,
        panel,
        bench,
        cx,
    };
    desk.hear();
    desk
}

impl Desk<'_> {
    /// One tick of the project window.
    pub fn hear(&mut self) {
        let Self {
            panels, bench, cx, ..
        } = self;
        panels.update(*cx, |panels, cx| {
            panels.set_values(7, &bench.values, cx);
            panels.hear(7, &bench.news(), cx);
        });
        self.paint();
    }

    pub fn paint(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    pub fn set(&mut self, own: &[(u16, f64)]) {
        self.bench.values.extend(own.iter().copied());
        self.hear();
    }

    pub fn choose(&mut self, lane: StepLane) {
        let place = Place { lane, column: 0 };
        self.panel.update(self.cx, |panel, cx| {
            panel.show(place.open(panel.open), cx);
        });
        self.hear();
    }

    pub fn own<T>(&self, read: impl Fn(&Arpeggio) -> T) -> T {
        self.cx.read(|cx| read(self.panel.read(cx).own(cx)))
    }

    /// How often each picture was made.
    pub fn made(&self) -> Vec<usize> {
        self.cx.read(|cx| {
            let (_, live) = self.panel.read(cx).family.as_ref().unwrap();
            let live = live.read(cx);
            (0..8).map(|n| live.kept.times_made(n)).collect()
        })
    }
}

#[gpui::test]
fn every_number_of_the_arpeggiator_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::arpeggiator::tests::",
        "every_number_of_the_arpeggiator_has_one_place"
    );
    let look = |lane, values| Look {
        open: Place { lane, column: 0 }.open(Open::default()),
        values,
    };
    let long = &[(STEPS, 32.)][..];
    let looks = [
        look(StepLane::Velocity, &[]),
        look(StepLane::Pitch, &[]),
        look(StepLane::Kind, long),
    ];
    homes::every_number_has_one_home(TEST, DEVICE, &ARPEGGIATOR, &looks, cx);
}

#[gpui::test]
fn the_window_shows_a_pattern_of_rests(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    assert!(desk.cx.debug_bounds("no-notes").is_none());
    assert_eq!(desk.own(|own| own.pass.bars.len()), 16);
    desk.set(&rhythm(&".".repeat(16)));
    assert!(desk.cx.debug_bounds("no-notes").is_some());
    assert!(desk.own(|own| own.pass.bars.is_empty() && !own.pass.sounds.contains(&true)));
}

/// Against the notes that the player gives for a region with the same keys.
#[gpui::test]
fn a_step_that_sounds_is_green_and_a_rest_is_grey(cx: &mut TestAppContext) {
    let mut desk = open(cx, &rhythm("x.C-LxH."));
    for own in [
        vec![(STEPS, 8.)],
        drawn(StepLane::Velocity, &[100, 50, 0, 80, 120]),
        vec![(CHANCE, 40.)],
        vec![(RATE, 4.), (STEPS, 3.)],
    ] {
        desk.set(&own);
        let (sounds, lines) = desk.own(|own| (own.pass.sounds.clone(), own.pass.lines.clone()));
        let step = desk.own(|own| own.step);
        let end = (lines[16] * step as f64) as Ticks;
        let keys = example()
            .into_iter()
            .map(|down| bench::held(down.key, 0., 16.));
        let notes = desk
            .bench
            .chain()
            .unwrap()
            .plays(&keys.collect::<Vec<_>>(), end);
        for column in 0..16 {
            let line = (lines[column] * step as f64) as Ticks;
            let is_struck = notes.iter().any(|note| note.start == line);
            assert_eq!(sounds[column], is_struck, "{column} with {own:?}");
        }
        assert!(sounds.contains(&true) && sounds.contains(&false), "{own:?}");
    }
}

/// What luck leaves out has an outline, and only that.
#[gpui::test]
fn what_chance_leaves_out_stands_beside_what_sounds(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let count = |desk: &Desk| {
        let left_out = desk.own(|own| own.pass.bars.iter().filter(|bar| bar.is_left_out).count());
        (left_out, desk.own(|own| own.pass.bars.len()))
    };
    assert_eq!(count(&desk), (0, 16));
    desk.set(&[(CHANCE, 50.)]);
    let (left_out, all) = count(&desk);
    assert!((3..13).contains(&left_out), "{left_out}");
    assert_eq!(all, 16);
    desk.set(&[(CHANCE, 100.)]);
    desk.set(&drawn(StepLane::Chance, &[0, 100, 0]));
    assert_eq!(count(&desk), (2, 16));
}

#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    let ends = |end: fn(&Parameter) -> f64| -> Vec<(u16, f64)> {
        let all = DEVICE.parameters().iter();
        all.map(|p| (p.id, end(p))).collect()
    };
    let least = ends(|p| p.from_unit(0.));
    let most = ends(|p| {
        p.items()
            .map_or_else(|| p.from_unit(1.), |it| it.len() as f64 - 1.)
    });
    for numbers in [least, most] {
        for lane in StepLane::ALL {
            let (low, high) = lane.range().into_inner();
            for value in [low, high] {
                let mut desk = open(cx, &numbers);
                desk.set(&drawn(lane, &[value; MIDI_STEPS]));
                desk.choose(lane);
                let stage = desk.cx.debug_bounds("effect-7").unwrap();
                let (x, y, w, h) = LAYOUT.stage();
                let at = Rect::new(stage.origin + point(px(x), px(y)), size(px(w), px(h)));
                let drawn = desk.cx.read(|cx| {
                    let (_, live) = desk.panel.read(cx).family.as_ref().unwrap();
                    let live = live.read(cx);
                    (0..8)
                        .filter_map(|n| live.kept.bounds(n))
                        .collect::<Vec<_>>()
                });
                assert!(drawn.len() > 3, "{lane:?} {value}");
                for shapes in drawn {
                    let is_inside = shapes.left() >= at.left()
                        && shapes.right() <= at.right()
                        && shapes.top() >= at.top()
                        && shapes.bottom() <= at.bottom();
                    assert!(is_inside, "{lane:?} {value}: {shapes:?} in {at:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn at_rest_the_arpeggiator_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let before = desk.made();
    desk.set(&[(LENGTH, 40.)]);
    let after = desk.made();
    let new: Vec<_> = (before.iter().zip(&after))
        .map(|(old, new)| new - old)
        .collect();
    assert_eq!(
        new,
        [0, 1, 0, 0, 0, 0, 0, 0],
        "shorter notes on the same grid"
    );
    for _ in 0..10 {
        let Desk {
            panels, bench, cx, ..
        } = &mut desk;
        let is_asked = panels.update(*cx, |panels, cx| panels.hear(7, &bench.news(), cx));
        let _ = is_asked;
        assert_eq!(desk.cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
    }
    assert_eq!(desk.made(), after);
}

/// The dot on the tab of the lane that is closed.
#[gpui::test]
fn a_hand_on_the_length_of_a_closed_lane_has_a_dot(cx: &mut TestAppContext) {
    let desk = open(cx, &[]);
    let hands = [((7, PITCH_STEPS), "Anna".into())].into();
    desk.panels
        .update(desk.cx, |panels, cx| panels.set_hands(hands, cx));
    let mut desk = desk;
    desk.paint();
    let dot = center(desk.cx, "hand-dot");
    assert!(desk.cx.debug_bounds("Lane-3").unwrap().contains(&dot));
    desk.choose(StepLane::Pitch);
    assert!(desk.cx.debug_bounds("hand-dot").is_none());
    assert!(desk.cx.debug_bounds("hand-4008").is_some());
}

//! A point in a picture that turns one knob or two.

use super::Pos;
use crate::widgets::parameters::{Handle, Movement};
use gpui::px;
use moss_effects::Parameter;
use std::collections::BTreeMap;
use std::rc::Rc;

type Changes = Vec<(u16, f64)>;

/// Something in a picture that a hand pulls to turn knobs.
#[derive(Clone)]
pub(super) struct Pull {
    key: String,
    ids: Vec<u16>,
    grip: Grip,
    with_option: Option<Place>,
    tip: Option<String>,
    is_knob: bool,
    own_keys: bool,
    focus: Option<&'static str>,
    direct: bool,
}

#[derive(Clone)]
enum Grip {
    By([Option<(u16, f32)>; 2]),
    To(Place, Changes),
}

/// Where the grip is at the press, and what a place says.
type Place = (Pos, Rc<dyn Fn(Pos) -> Changes>);

/// A number that the hand has not moved yet is not in the answer. Its curve would end there.
/// `starts` are the numbers that the grip stands for, if they are not those of the knobs.
fn to_place((from, value): Place, starts: &[(u16, f64)]) -> Box<Movement> {
    // Somebody else can turn such a number during the pull.
    let mut starts: BTreeMap<_, _> = starts.iter().copied().collect();
    Box::new(move |params, _, travel, held| {
        let mut turns = held.to_vec();
        let at_press: BTreeMap<_, _> = value(from).into_iter().collect();
        for (id, place) in value(from + travel) {
            let knob = params.parameter(id);
            let start = *starts.entry(id).or_insert_with(|| params.value(id));
            let place = knob.clamp(place);
            let press = at_press.get(&id).map(|press| knob.clamp(*press));
            let is_back = press == Some(place);
            if is_back && !turns.iter().any(|turn| turn.0 == id) {
                continue;
            }
            let value = match press {
                _ if is_back => start,
                Some(press) => going_on(knob, start, press, place),
                None => place,
            };
            turns.retain(|turn| turn.0 != id);
            turns.push((id, value));
        }
        turns
    })
}

/// The number for a place, if it was `start` at the press, where the place said `press`. A grip at
/// the edge of an axis that is too short for its number says less than that. The pull begins at
/// the number all the same, and both ends of the knob stay in reach.
fn going_on(knob: &Parameter, start: f64, press: f64, place: f64) -> f64 {
    let [from, at, to] = [start, press, place].map(|value| knob.to_unit(value));
    // The picture only rounds. Then a place means the same in each pull.
    if (from - at).abs() < 1e-3 {
        return place;
    }
    knob.from_unit(if to < at {
        from * to / at
    } else if to > at {
        1. - (1. - from) * (1. - to) / (1. - at)
    } else {
        from
    })
}

impl Pull {
    /// To the right and up, the value grows.
    pub(super) fn new(key: String, across: Option<(u16, f32)>, up: Option<(u16, f32)>) -> Self {
        let ways = [across, up.map(|(id, travel)| (id, -travel))];
        debug_assert!(
            across.is_none_or(|across| up.is_none_or(|up| across.0 != up.0)),
            "the second way would take the place of the first: use `Pull::to`"
        );
        let ids = ways.iter().flatten().map(|way| way.0).collect();
        Self {
            key,
            ids,
            grip: Grip::By(ways),
            with_option: None,
            tip: None,
            is_knob: false,
            own_keys: false,
            focus: None,
            direct: false,
        }
    }

    /// A grip whose place in the picture says the values. `value` reads the place using the
    /// scale of the picture at the press, which the pull keeps until the hand lets go.
    pub(super) fn to(
        key: String,
        ids: Vec<u16>,
        from: Pos,
        value: impl Fn(Pos) -> Changes + 'static,
    ) -> Pull {
        Self {
            key,
            ids,
            grip: Grip::To((from, Rc::new(value)), Vec::new()),
            with_option: None,
            tip: None,
            is_knob: false,
            own_keys: false,
            focus: None,
            direct: false,
        }
    }

    /// The grip stands for these numbers, such as those that a curve plays, and the pull goes on
    /// from them. Else it stands where the knobs are set.
    pub(super) fn goes_on_from(mut self, numbers: Changes) -> Self {
        if let Grip::To(_, starts) = &mut self.grip {
            *starts = numbers;
        }
        self
    }

    /// The object moves with the pointer and interprets the modifiers at the press.
    pub(super) fn direct(mut self) -> Self {
        self.direct = true;
        self
    }

    /// Pressed with Option, its place says this instead.
    pub(super) fn with_option(
        mut self,
        from: Pos,
        value: impl Fn(Pos) -> Changes + 'static,
    ) -> Self {
        self.with_option = Some((from, Rc::new(value)));
        self
    }

    pub(super) fn says(mut self, tip: String) -> Self {
        self.tip = Some(tip);
        self
    }

    /// The same on something else, such as the name of the grip.
    pub(super) fn named(mut self, key: String) -> Self {
        self.key = key;
        self
    }

    /// Its number has no other knob in the window, so Tab stops here.
    pub(super) fn with_stop(mut self) -> Self {
        self.is_knob = true;
        self
    }

    /// The same, where the picture around it reads the keys.
    pub(super) fn with_own_keys(mut self) -> Self {
        self.own_keys = true;
        self.with_stop()
    }

    /// A press gives the keys to this stop, where the picture reads them.
    pub(super) fn with_focus(mut self, stop: &'static str) -> Self {
        self.focus = Some(stop);
        self
    }
}

impl Handle for Pull {
    fn direct_drag(&self) -> bool {
        self.direct
    }

    fn other_drag(&self) -> Option<Box<Movement>> {
        let place = self.with_option.clone()?;
        Some(to_place(place, &[]))
    }
    fn key(&self) -> String {
        self.key.clone()
    }
    fn held(&self) -> Vec<u16> {
        if self.direct {
            self.ids.clone()
        } else {
            Vec::new()
        }
    }
    fn ids(&self) -> &[u16] {
        &self.ids
    }
    fn tip(&self) -> Option<String> {
        self.tip.clone()
    }
    fn is_knob(&self) -> bool {
        self.is_knob
    }
    fn reads_keys(&self) -> bool {
        self.own_keys
    }
    fn focus_stop(&self) -> Option<&'static str> {
        self.focus
    }
    fn brings_keys(&self) -> bool {
        self.own_keys || self.focus.is_some()
    }
    fn drag(&self) -> Box<Movement> {
        let ways = match &self.grip {
            Grip::By(ways) => *ways,
            Grip::To(place, starts) => return to_place(place.clone(), starts),
        };
        let mut units = [None; 2];
        Box::new(move |params, delta, _, held| {
            let mut turns = held.to_vec();
            for ((way, unit), delta) in ways.iter().zip(&mut units).zip([delta.x, delta.y]) {
                let Some((id, travel)) = *way else { continue };
                if delta == px(0.) && unit.is_none() {
                    continue;
                }
                let knob = params.parameter(id);
                let from = unit.unwrap_or_else(|| knob.to_unit(params.value(id)));
                let to = (from + f64::from(delta / px(travel))).clamp(0., 1.);
                *unit = Some(to);
                turns.retain(|turn| turn.0 != id);
                turns.push((id, knob.from_unit(to)));
            }
            turns
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::tests::center;
    use crate::widgets::parameters::{Edit, Parameters};
    use gpui::{
        Context, Entity, Modifiers, MouseButton, TestAppContext, Window, div, point, prelude::*,
        size,
    };
    use moss_effects::Effect;

    struct Picture {
        params: Entity<Parameters>,
        scale: f64,
    }

    impl Render for Picture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let from = point(px(20.), px(20.));
            let scale = self.scale;
            let grip = Pull::to("curve".into(), vec![0, 1], from, move |at| {
                let x = f64::from((at.x - from.x) / px(1.));
                let mut turns = vec![(0, (x / scale).exp())];
                if x <= 15. {
                    turns.push((1, 20. + x));
                }
                turns
            });
            let params = self.params.read(cx);
            let handle = params.handle(div().size(px(40.)), grip);
            params.panel(div().size_full().child(handle), size(px(320.), px(200.)))
        }
    }

    struct Cross(Entity<Parameters>);

    impl Render for Cross {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let from = point(px(20.), px(20.));
            let grip = Pull::to("cross".into(), vec![0, 1], from, move |at| {
                let [x, y] = [at.x - from.x, at.y - from.y].map(|way| f64::from(way / px(1.)));
                vec![(0, x / 10.), (1, 30. + y)]
            });
            let params = self.0.read(cx);
            let handle = params.handle(div().size(px(40.)), grip);
            params.panel(div().size_full().child(handle), size(px(320.), px(200.)))
        }
    }

    #[gpui::test]
    fn a_pull_across_leaves_the_other_number_to_a_friend(cx: &mut TestAppContext) {
        let (picture, cx) = cx.add_window_view(|_, cx| {
            let params = cx.new(|cx| Parameters::new(Effect::Gain.parameters(), cx));
            params.update(cx, |p, _| p.update_values(&[(1, 30.)].into()));
            cx.observe(&params, |_, _, cx| cx.notify()).detach();
            Cross(params)
        });
        let params = cx.read(|cx| picture.read(cx).0.clone());
        let mut events = cx.events(&params);
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let start = center(cx, "cross");
        let mut ids = |cx: &mut gpui::VisualTestContext, to: (f32, f32)| {
            cx.simulate_mouse_move(start + point(px(to.0), px(to.1)), left, none);
            match events.try_recv().unwrap() {
                Edit::Turn { values, .. } => values.iter().map(|turn| turn.0).collect::<Vec<_>>(),
                _ => panic!("expected a turn"),
            }
        };
        cx.simulate_mouse_down(start, left, none);
        assert_eq!(ids(cx, (20., 0.)), [0]);
        params.update(cx, |p, cx| {
            p.update_values(&[(1, 60.)].into());
            cx.notify();
        });
        assert_eq!(ids(cx, (40., 0.)), [0]);
        assert_eq!(cx.read(|cx| params.read(cx).value(1)), 60.);
        assert_eq!(ids(cx, (40., 5.)), [0, 1]);
    }

    /// While an axis still glides to a larger scale, a grip can wait at its edge.
    #[gpui::test]
    fn a_grip_at_the_edge_of_its_axis_goes_on_from_its_number(cx: &mut TestAppContext) {
        let (picture, cx) = cx.add_window_view(|_, cx| {
            let params = cx.new(|cx| Parameters::new(Effect::Gain.parameters(), cx));
            // The place at the press says 0 for the first one.
            params.update(cx, |p, _| p.update_values(&[(0, 12.), (1, 30.)].into()));
            cx.observe(&params, |_, _, cx| cx.notify()).detach();
            Cross(params)
        });
        let params = cx.read(|cx| picture.read(cx).0.clone());
        let mut events = cx.events(&params);
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let start = center(cx, "cross");
        let mut turned = |cx: &mut gpui::VisualTestContext, to: (f32, f32)| {
            cx.simulate_mouse_move(start + point(px(to.0), px(to.1)), left, none);
            match events.try_recv() {
                Ok(Edit::Turn { values, .. }) => BTreeMap::from_iter(values),
                _ => panic!("expected a turn"),
            }
        };
        cx.simulate_mouse_down(start, left, none);
        assert_eq!(turned(cx, (0., 5.)), [(1, 35.)].into());
        let near = turned(cx, (1., 5.))[&0];
        assert!(near > 12. && near < 12.2, "{near}");
        let near = turned(cx, (-1., 5.))[&0];
        assert!(near < 12. && near > 11.5, "{near}");
        assert_eq!(turned(cx, (0., 5.))[&0], 12.);
        let knob = &Effect::Gain.parameters()[0];
        for (x, unit) in [(-2000., 0.), (2000., 1.)] {
            assert_eq!(turned(cx, (x, 5.))[&0], knob.from_unit(unit));
        }
    }

    #[gpui::test]
    fn a_curve_grip_follows_total_travel_and_keeps_its_scale_and_omitted_turns(
        cx: &mut TestAppContext,
    ) {
        let (picture, cx) = cx.add_window_view(|_, cx| {
            let params = cx.new(|cx| Parameters::new(Effect::Gain.parameters(), cx));
            params.update(cx, |p, _| p.update_values(&[(0, 1.), (1, 20.)].into()));
            cx.observe(&params, |_, _, cx| cx.notify()).detach();
            Picture { params, scale: 20. }
        });
        let params = cx.read(|cx| picture.read(cx).params.clone());
        let mut events = cx.events(&params);
        let left = MouseButton::Left;
        let none = Modifiers::none();
        let start = center(cx, "curve");
        let at = |x| start + point(px(x), px(0.));
        cx.simulate_mouse_down(start, left, none);
        cx.simulate_mouse_move(start, left, none);
        assert!(events.try_recv().is_err());

        cx.simulate_mouse_move(
            at(100.),
            left,
            Modifiers {
                shift: true,
                ..none
            },
        );
        let check = |event: Edit, value: f64, other: f64, done| {
            let Edit::Turn { values, finished } = event else {
                panic!("expected a turn")
            };
            assert_eq!(finished, done);
            assert_eq!(values.len(), 2);
            let gain = values.iter().find(|turn| turn.0 == 0).unwrap().1;
            assert!((gain - value).abs() < 1e-10, "{gain} should be {value}");
            assert!(values.contains(&(1, other)));
        };
        check(events.try_recv().unwrap(), 0.5_f64.exp(), 30., false);

        picture.update(cx, |picture, cx| {
            picture.scale = 40.;
            cx.notify();
        });
        cx.simulate_mouse_move(at(180.), left, none);
        check(events.try_recv().unwrap(), 24., 30., false);
        cx.simulate_mouse_move(at(145.), left, none);
        check(events.try_recv().unwrap(), 2.75_f64.exp(), 30., false);
        cx.simulate_mouse_move(at(90.), left, none);
        check(events.try_recv().unwrap(), 1., 20., false);
        cx.simulate_mouse_up(at(90.), left, none);
        check(events.try_recv().unwrap(), 1., 20., true);
        assert!(events.try_recv().is_err());
    }
}

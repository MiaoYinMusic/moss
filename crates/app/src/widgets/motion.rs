//! What moves in a window. Few things do: a light that goes to another half, so that the eye can
//! follow it, and a part that opens.

use gpui::{
    AnimationPhase, App, Bounds, ElementId, Global, Pixels, Rgba, SpringConfig, SpringState,
    Window, point, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

/// It looks finished after a quarter of a second, and it never goes too far.
const SPRING: SpringConfig = SpringConfig::new(631.655, 50.2655, 1.0);
/// For what is larger: a third of a second.
const WIDE_SPRING: SpringConfig = SpringConfig::new(322.273, 35.9039, 1.0);
/// So little is left of the way when it is there, after 367 ms.
const REST: f32 = 0.001;

/// While this is there, everything is at its goal at once. The pictures of a script must not
/// catch something on its way.
pub struct Still;
impl Global for Still {}

struct Glide {
    config: SpringConfig,
    spring: SpringState,
    goal: f32,
    at: Instant,
}

impl Glide {
    /// At its goal.
    fn new(config: SpringConfig, goal: f32, cx: &App) -> Self {
        Self {
            config,
            spring: at_rest(goal),
            goal,
            at: cx.background_executor().now(),
        }
    }

    /// Where it is now.
    fn step(&mut self, goal: f32, cx: &App) -> f32 {
        let now = cx.background_executor().now();
        // The goal was the old one until now.
        let time = now.duration_since(self.at).as_secs_f32();
        self.spring = self.config.step(self.spring, self.goal, time);
        let is_still = cx.has_global::<Still>();
        if is_still || self.config.is_settled(self.spring, goal, REST) {
            self.spring = at_rest(goal);
        }
        (self.goal, self.at) = (goal, now);
        self.spring.position
    }

    /// The same for something that is on or off. It asks for the next frame until it is there.
    fn way(&mut self, is_on: bool, window: &mut Window, cx: &App) -> f32 {
        let goal = f32::from(u8::from(is_on));
        let way = self.step(goal, cx);
        if self.spring != at_rest(goal) {
            window.request_animation_frame();
        }
        way
    }
}

fn at_rest(goal: f32) -> SpringState {
    SpringState {
        position: goal,
        velocity: 0.0,
    }
}

/// How far something is on its way from 0 to 1, or back while `is_on` is false. It goes on from
/// where it is and as fast as it is when that changes, and it does not move when it appears.
/// The view is drawn again as long as it moves.
///
/// With Reduce Motion, too: whoever draws it then changes a colour and no place.
pub fn glide(id: impl Into<ElementId>, is_on: bool, window: &mut Window, cx: &mut App) -> f32 {
    glide_if(true, id, is_on, window, cx)
}

/// [`glide`] for something that is not always there. While `is_seen` is false, it is at its goal
/// and asks for no frames, in which nothing would change.
pub fn glide_if(
    is_seen: bool,
    id: impl Into<ElementId>,
    is_on: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let goal = f32::from(u8::from(is_on));
    let glide = window.use_keyed_state(id, cx, |_, cx| Glide::new(SPRING, goal, cx));
    glide.update(cx, |glide, cx| {
        if !is_seen {
            *glide = Glide::new(SPRING, goal, cx);
        }
        glide.way(is_on, window, cx)
    })
}

/// Where the light behind one of some buttons is, and how bright, if each of them has so much of it
/// from [`glide`]. All parts have the same spring, so between two of them it goes straight from one
/// to the other, and it can turn round to a third one. If none of them is open any more, it goes
/// out where it is.
pub fn light_at(places: &[Bounds<Pixels>], parts: &[f32]) -> Option<(Bounds<Pixels>, f32)> {
    let all: f32 = parts.iter().sum();
    let mean = |of: fn(&Bounds<Pixels>) -> Pixels| {
        let sum = places.iter().zip(parts).map(|(b, part)| of(b) * *part);
        sum.fold(px(0.), |all, one| all + one) / all
    };
    (all > 0.01).then(|| {
        let (left, right) = (mean(Bounds::left), mean(Bounds::right));
        let (top, bottom) = (mean(Bounds::top), mean(Bounds::bottom));
        let place = Bounds::from_corners(point(left, top), point(right, bottom));
        (place, all.min(1.))
    })
}

/// How far a part of a window has opened. All views that draw it keep the same one, and each asks
/// it in every frame. With Reduce Motion, it is open or closed at once.
#[derive(Clone, Default)]
pub struct Opening(Rc<RefCell<Option<Glide>>>);

impl Opening {
    /// From 0 to 1, or back while it closes. It does not move when it appears.
    pub fn way(&self, is_open: bool, window: &mut Window, cx: &App) -> f32 {
        let mut glide = self.0.borrow_mut();
        if cx.reduce_motion() {
            *glide = None;
        }
        let goal = f32::from(u8::from(is_open));
        let glide = glide.get_or_insert_with(|| Glide::new(WIDE_SPRING, goal, cx));
        glide.way(is_open, window, cx)
    }

    /// It is not there any more. The next time it appears.
    pub fn forget(&self) {
        self.0.take();
    }
}

/// The scales of the pictures in a window: how many bars, milliseconds or decibels are seen, never
/// 0. All views that draw one keep the same.
#[derive(Clone, Default)]
pub struct Scales(Rc<RefCell<HashMap<&'static str, Scale>>>);

struct Scale {
    /// Of the logarithm: from 1 to 2 is as far as from 100 to 200.
    way: Glide,
    seen: f32,
    /// It has moved for the frame that is being drawn.
    is_fresh: bool,
}

impl Scale {
    fn new(seen: f32, cx: &App) -> Self {
        Self {
            way: Glide::new(SPRING, seen.ln(), cx),
            seen,
            is_fresh: false,
        }
    }
}

impl Scales {
    /// What is seen now. While a hand holds a grip on the picture, its scale stays, so that the
    /// grip stays under the hand. Then it glides to its goal.
    pub fn at(
        &self,
        name: &'static str,
        goal: f32,
        is_held: bool,
        window: &mut Window,
        cx: &App,
    ) -> f32 {
        let mut scales = self.0.borrow_mut();
        let scale = scales.entry(name).or_insert_with(|| Scale::new(goal, cx));
        if is_held {
            *scale = Scale::new(scale.seen, cx);
            return scale.seen;
        }
        if cx.reduce_motion() {
            *scale = Scale::new(goal, cx);
        } else if !scale.is_fresh {
            let way = scale.way.step(goal.ln(), cx);
            scale.seen = if way == goal.ln() { goal } else { way.exp() };
        }
        if scale.seen != goal {
            // The picture and its grips can be in two views. Both see the same in one frame.
            scale.is_fresh = true;
            let scales = self.clone();
            window.on_next_frame(move |_, _| {
                if let Some(scale) = scales.0.borrow_mut().get_mut(name) {
                    scale.is_fresh = false;
                }
            });
            window.request_animation_frame();
        }
        scale.seen
    }

    /// What was seen last. `None` before the first picture.
    pub fn seen(&self, name: &'static str) -> Option<f32> {
        self.0.borrow().get(name).map(|scale| scale.seen)
    }
}

/// Without the detour through other hues that `Hsla` would make.
pub fn mix(from: impl Into<Rgba>, to: impl Into<Rgba>, part: f32) -> Rgba {
    AnimationPhase(part).interpolate(from.into(), to.into())
}

/// A place on its way to `goal`, as in [`glide`]. `rest` is a way that nobody can see. While
/// `is_still` it is there at once, and with Reduce Motion always.
pub fn glide_to(
    id: impl Into<ElementId>,
    goal: f32,
    rest: f32,
    is_still: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let at_goal = at_rest(goal);
    let now = cx.background_executor().now();
    let is_still = is_still || cx.reduce_motion() || cx.has_global::<Still>();
    let glide = window.use_keyed_state(id, cx, |_, _| Glide {
        config: SPRING,
        spring: at_goal,
        goal,
        at: now,
    });
    let spring = glide.update(cx, |glide, _| {
        let time = now.duration_since(glide.at).as_secs_f32();
        glide.spring = SPRING.step(glide.spring, glide.goal, time);
        if is_still || SPRING.is_settled(glide.spring, goal, rest) {
            glide.spring = at_goal;
        }
        (glide.goal, glide.at) = (goal, now);
        glide.spring
    });
    if spring != at_goal {
        window.request_animation_frame();
    }
    spring.position
}

#[cfg(test)]
mod tests {
    use super::Still;
    use crate::widgets::Scales;
    use gpui::{Context, Entity, TestAppContext, VisualTestContext, Window, div, prelude::*};
    use std::time::Duration;

    const NAMES: [&str; 2] = ["small", "large"];
    const START: [f32; 2] = [0.01, 20.];
    const END: [f32; 2] = [0.02, 40.];

    struct Picture {
        scales: Scales,
        goals: [f32; 2],
        held: bool,
        read_twice: bool,
    }

    impl Render for Picture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let [small, _] = [0, 1].map(|n| {
                self.scales
                    .at(NAMES[n], self.goals[n], self.held, window, cx)
            });
            if self.read_twice {
                cx.background_executor()
                    .advance_clock(Duration::from_millis(1));
                assert_eq!(
                    self.scales
                        .at("small", self.goals[0], self.held, window, cx),
                    small,
                );
            }
            div()
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<Picture>, Scales, &mut VisualTestContext) {
        let scales = Scales::default();
        assert_eq!(scales.seen("small"), None);
        let (view, cx) = cx.add_window_view(|_, _| Picture {
            scales: scales.clone(),
            goals: START,
            held: false,
            read_twice: false,
        });
        assert_eq!(seen(&scales), START);
        (view, scales, cx)
    }

    fn seen(scales: &Scales) -> [f32; 2] {
        NAMES.map(|name| scales.seen(name).unwrap())
    }

    fn show(view: &Entity<Picture>, goals: [f32; 2], held: bool, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.goals = goals;
            view.held = held;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn later(cx: &mut VisualTestContext, millis: u64) -> usize {
        cx.executor().advance_clock(Duration::from_millis(millis));
        let asked = cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
        asked
    }

    #[gpui::test]
    fn held_scales_request_no_frames_and_both_glide_to_their_goals_together(
        cx: &mut TestAppContext,
    ) {
        let (view, scales, cx) = setup(cx);
        show(&view, END, true, cx);
        assert_eq!(later(cx, 200), 0);
        assert_eq!(seen(&scales), START);

        show(&view, END, false, cx);
        assert_eq!(seen(&scales), START);
        let mut before = START;
        for _ in 0..40 {
            assert!(later(cx, 16) > 0);
            let now = seen(&scales);
            assert!(
                now.into_iter()
                    .zip(before)
                    .zip(END)
                    .all(|((a, b), end)| b < a && a <= end)
            );
            assert_eq!(now[0] == END[0], now[1] == END[1]);
            before = now;
            if now == END {
                break;
            }
        }
        assert_eq!(seen(&scales), END);
        assert_eq!(later(cx, 16), 0);
    }

    #[gpui::test]
    fn a_scale_held_midway_stops_and_starts_again_from_rest(cx: &mut TestAppContext) {
        let (view, scales, cx) = setup(cx);
        show(&view, END, false, cx);
        assert!(later(cx, 64) > 0);
        let held = seen(&scales);
        assert!(START[1] < held[1] && held[1] < END[1]);

        show(&view, END, true, cx);
        later(cx, 16); // The request made before the press is still queued.
        assert_eq!(later(cx, 200), 0);
        assert_eq!(seen(&scales), held);

        show(&view, START, false, cx);
        assert_eq!(seen(&scales), held);
        assert!(later(cx, 1) > 0);
        assert!(seen(&scales)[1] < held[1]);
        later(cx, 500);
        assert_eq!(seen(&scales), START);
        assert_eq!(later(cx, 16), 0);
    }

    #[gpui::test]
    fn two_reads_in_one_frame_see_the_same_scale(cx: &mut TestAppContext) {
        let (view, scales, cx) = setup(cx);
        view.update(cx, |view, _| view.read_twice = true);
        show(&view, END, false, cx);
        assert!(later(cx, 64) > 0);
        assert!(START[0] < seen(&scales)[0] && seen(&scales)[0] < END[0]);
    }

    #[gpui::test]
    fn reduce_motion_and_still_snap_scales_as_soon_as_they_are_released(cx: &mut TestAppContext) {
        let (view, scales, cx) = setup(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        show(&view, END, true, cx);
        assert_eq!(seen(&scales), START);
        show(&view, END, false, cx);
        assert_eq!(seen(&scales), END);
        assert_eq!(later(cx, 16), 0);

        cx.update(|_, cx| {
            cx.set_reduce_motion(false);
            cx.set_global(Still);
        });
        show(&view, START, true, cx);
        assert_eq!(seen(&scales), END);
        show(&view, START, false, cx);
        assert_eq!(seen(&scales), START);
        assert_eq!(later(cx, 16), 0);
    }
}

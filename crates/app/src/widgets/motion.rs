//! What moves in a window. Few things do: a light that goes to another half, so that the eye can
//! follow it, and a part that opens.

use gpui::{AnimationPhase, App, ElementId, Global, Rgba, SpringConfig, SpringState, Window};
use std::cell::RefCell;
use std::rc::Rc;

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
    at: std::time::Instant,
}

impl Glide {
    /// At its goal.
    fn new(config: SpringConfig, is_on: bool, cx: &App) -> Self {
        let goal = f32::from(u8::from(is_on));
        Self {
            config,
            spring: at_rest(goal),
            goal,
            at: cx.background_executor().now(),
        }
    }

    /// Where it is now. It asks for the next frame until it is there.
    fn step(&mut self, is_on: bool, window: &mut Window, cx: &App) -> f32 {
        let goal = f32::from(u8::from(is_on));
        let now = cx.background_executor().now();
        // The goal was the old one until now.
        let time = now.duration_since(self.at).as_secs_f32();
        self.spring = self.config.step(self.spring, self.goal, time);
        let is_still = cx.has_global::<Still>();
        if is_still || self.config.is_settled(self.spring, goal, REST) {
            self.spring = at_rest(goal);
        }
        (self.goal, self.at) = (goal, now);
        if self.spring != at_rest(goal) {
            window.request_animation_frame();
        }
        self.spring.position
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
    let glide = window.use_keyed_state(id, cx, |_, cx| Glide::new(SPRING, is_on, cx));
    glide.update(cx, |glide, cx| {
        if !is_seen {
            *glide = Glide::new(SPRING, is_on, cx);
        }
        glide.step(is_on, window, cx)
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
        let glide = glide.get_or_insert_with(|| Glide::new(WIDE_SPRING, is_open, cx));
        glide.step(is_open, window, cx)
    }

    /// It is not there any more. The next time it appears.
    pub fn forget(&self) {
        self.0.take();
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

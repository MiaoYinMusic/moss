//! What moves in a window. Few things do: a light that goes to another half, so that the eye can
//! follow it. All of them have the same spring.

use gpui::{App, ElementId, Global, SpringConfig, SpringState, Window};

/// It looks finished after a quarter of a second, and it never goes too far.
const SPRING: SpringConfig = SpringConfig::new(631.655, 50.2655, 1.0);
/// So little is left of the way when it is there, after 367 ms.
const REST: f32 = 0.001;

/// While this is there, everything is at its goal at once. The pictures of a script must not
/// catch something on its way.
pub struct Still;
impl Global for Still {}

struct Glide {
    spring: SpringState,
    goal: f32,
    at: std::time::Instant,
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
    let at_goal = SpringState {
        position: goal,
        velocity: 0.0,
    };
    let now = cx.background_executor().now();
    let glide = window.use_keyed_state(id, cx, |_, _| Glide {
        spring: at_goal,
        goal,
        at: now,
    });
    let is_still = !is_seen || cx.has_global::<Still>();
    let spring = glide.update(cx, |glide, _| {
        // The goal was the old one until now.
        let time = now.duration_since(glide.at).as_secs_f32();
        glide.spring = SPRING.step(glide.spring, glide.goal, time);
        if is_still || SPRING.is_settled(glide.spring, goal, REST) {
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

/// A place on its way to `goal`, with the same spring. `rest` is a way that nobody can see. While
/// `is_still` it is there at once, and with Reduce Motion always.
pub fn glide_to(
    id: impl Into<ElementId>,
    goal: f32,
    rest: f32,
    is_still: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let at_goal = SpringState {
        position: goal,
        velocity: 0.0,
    };
    let now = cx.background_executor().now();
    let is_still = is_still || cx.reduce_motion() || cx.has_global::<Still>();
    let glide = window.use_keyed_state(id, cx, |_, _| Glide {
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

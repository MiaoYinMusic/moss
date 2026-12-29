//! An ADSR drawing in local pixels. Times are fractions of their own travel.
use super::{editor_paint::path, theme};
use gpui::{Bounds, CursorStyle, Div, Pixels, Point, canvas, div, point, prelude::*, px, size};
use moss_sound_kit::Stage;

type Pos = Point<Pixels>;
const PAD: f32 = 11.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Attack,
    Decay,
    Sustain,
    Release,
}
use Handle::*;

#[derive(Clone, Copy)]
pub struct Envelope {
    pub units: [f64; 4],
    pub width: f32,
    pub height: f32,
    pub release: bool,
    /// The envelope that plays, as `envelope_level` of the sound-kit.
    pub level: fn(Stage, f64, f64) -> f64,
}

impl Envelope {
    fn span(self) -> f32 {
        (self.width - 2. * PAD) / if self.release { 3.6 } else { 2.6 }
    }

    fn rise(self) -> f32 {
        self.height - 2. * PAD
    }

    pub fn handles(self) -> impl Iterator<Item = Handle> {
        [Attack, Decay, Sustain, Release]
            .into_iter()
            .take(if self.release { 4 } else { 3 })
    }

    pub fn position(self, handle: Handle) -> Pos {
        let [a, d, s, r] = self.units.map(|v| v as f32);
        let (time, level) = match handle {
            Attack => (a, 1.),
            Decay => (a + d, s),
            Sustain => (a + d + 0.6, s),
            Release => (a + d + 0.6 + r, 0.),
        };
        point(
            px(PAD + self.span() * time),
            px(PAD + self.rise() * (1. - level)),
        )
    }

    pub fn curve(self) -> Vec<Pos> {
        let [a, d, s, r] = self.units;
        let at = |time: f64, level: f64| {
            point(
                px(PAD + self.span() * time as f32),
                px(PAD + self.rise() * (1. - level as f32)),
            )
        };
        let mut points = vec![at(0., 0.), at(a, (self.level)(Stage::Attack, 1., s))];
        let fall = |stage, start: f64, length: f64| {
            let parts = if length > 0. { 64 } else { 0 };
            (1..=parts).map(move |i| {
                let t = f64::from(i) / 64.;
                at(start + length * t, (self.level)(stage, t, s))
            })
        };
        points.extend(fall(Stage::Decay, a, d));
        points.extend([self.position(Decay), self.position(Sustain)]);
        if self.release {
            points.extend(fall(Stage::Release, a + d + 0.6, r));
            points.push(self.position(Release));
        }
        points
    }

    // Split overlapping targets at their midpoint, even at zero time.
    pub fn bounds(self, h: Handle) -> Bounds<Pixels> {
        let p = self.position(h);
        let mut b = Bounds::centered_at(p, size(px(20.), px(20.)));
        if h == Sustain {
            let right = b.right();
            b.origin.x = self.position(Decay).x + px(10.);
            b.size.width = right - b.left();
        }
        let other = match h {
            Attack => Decay,
            Decay => Attack,
            Sustain if !self.release => return b,
            Sustain => Release,
            Release => Sustain,
        };
        let q = self.position(other);
        let dx = (p.x - q.x).abs();
        let dy = (p.y - q.y).abs();
        if dx >= px(20.) || dy >= px(20.) {
            return b;
        }
        let mid = (p + q) * 0.5;
        if dy > dx {
            if p.y < q.y {
                b.size.height = mid.y - b.top();
            } else {
                b.size.height = b.bottom() - mid.y;
                b.origin.y = mid.y;
            }
        } else if matches!(h, Attack | Sustain) {
            b.size.width = mid.x - b.left();
        } else {
            b.size.width = b.right() - mid.x;
            b.origin.x = mid.x;
        }
        b
    }

    pub fn hit(self, at: Pos) -> Option<Handle> {
        self.handles().find(|&h| self.bounds(h).contains(&at))
    }

    pub fn dragged(self, h: Handle, delta: Pos) -> [f64; 4] {
        let mut u = self.units;
        let dx = f64::from(delta.x / px(self.span()));
        let dy = f64::from(delta.y / px(self.rise()));
        let i = h as usize;
        if h != Sustain && (h != Release || self.release) {
            u[i] = (u[i] + dx).clamp(0., 1.);
        }
        if matches!(h, Decay | Sustain) {
            u[2] = (u[2] - dy).clamp(0., 1.);
        }
        u
    }

    pub fn drawing(self, dim: bool) -> Div {
        div()
            .relative()
            .w(px(self.width))
            .h(px(self.height))
            .rounded(px(5.))
            .bg(theme::lcd())
            .when(dim, |d| d.opacity(0.5))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let base = b.origin + point(px(PAD), px(self.height - PAD));
                        path(
                            w,
                            [base, point(b.right() - px(PAD), base.y)],
                            1.,
                            theme::lit(),
                        );
                        let curve = self.curve();
                        let line = curve.iter().map(|&p| b.origin + p);
                        let end = point(b.left() + curve.last().unwrap().x, base.y);
                        path(
                            w,
                            line.clone().chain([end]),
                            0.,
                            theme::accent().opacity(0.16),
                        );
                        path(w, line, 2., theme::accent());
                    },
                )
                .size_full(),
            )
    }

    pub fn handle(self, h: Handle, held: bool) -> Div {
        let b = self.bounds(h);
        debug_assert_eq!(self.hit(b.center()), Some(h));
        let center = self.position(h) - b.origin;
        let cursor = match h {
            Attack | Release => CursorStyle::ResizeLeftRight,
            Decay => CursorStyle::OpenHand,
            Sustain => CursorStyle::ResizeUpDown,
        };
        div()
            .absolute()
            .left(b.left())
            .top(b.top())
            .w(b.size.width)
            .h(b.size.height)
            .cursor(cursor)
            .group("envelope-handle")
            .child(
                div()
                    .absolute()
                    .left(center.x - px(7.))
                    .top(center.y - px(7.))
                    .size(px(14.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme::accent())
                    .opacity(if held { 1. } else { 0. })
                    .group_hover("envelope-handle", |s| s.opacity(1.)),
            )
            .child(
                div()
                    .absolute()
                    .left(center.x - px(4.))
                    .top(center.y - px(4.))
                    .size(px(8.))
                    .rounded_full()
                    .bg(theme::accent()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ENV: Envelope = Envelope {
        width: 420.,
        height: 78.,
        release: true,
        level: moss_sound_kit::envelope_level,
        units: [0.25, 0.4, 0.5, 0.6],
    };

    #[test]
    fn separate_dots_respond_at_their_centers_and_edges() {
        let grid = [0., 0.05, 0.2, 0.5, 0.8, 0.95, 1.];
        for release in [false, true] {
            for a in grid {
                for d in grid {
                    for s in grid {
                        for r in grid {
                            check_dots(Envelope {
                                units: [a, d, s, r],
                                release,
                                ..ENV
                            });
                        }
                    }
                }
            }
        }
    }

    fn check_dots(env: Envelope) {
        for h in env.handles() {
            let p = env.position(h);
            if env.handles().any(|other| {
                let delta = env.position(other) - p;
                other != h && f32::from(delta.x).hypot(f32::from(delta.y)) <= 8.
            }) {
                continue;
            }
            assert_eq!(env.hit(p), Some(h), "{:?}", env.units);
            for (x, y) in [(3., 0.), (-3., 0.), (0., 3.), (0., -3.)] {
                assert_eq!(env.hit(p + point(px(x), px(y))), Some(h), "{:?}", env.units);
            }
        }
    }

    #[test]
    fn handle_follows_pointer_and_returns_on_both_time_scales() {
        for release in [true, false] {
            let env = Envelope { release, ..ENV };
            for h in env.handles() {
                let dx = if h == Sustain { 0. } else { 12. };
                let dy = if matches!(h, Decay | Sustain) {
                    -7.
                } else {
                    0.
                };
                let delta = point(px(dx), px(dy));
                let moved = Envelope {
                    units: env.dragged(h, delta),
                    ..env
                };
                let error = moved.position(h) - (env.position(h) + delta);
                assert!(error.x.abs() < px(0.001) && error.y.abs() < px(0.001));
                assert_eq!(moved.dragged(h, delta * -1.), env.units);
            }
        }
    }

    #[test]
    fn coincident_points_keep_both_sides_and_the_whole_plateau_is_live() {
        for s in [0., 1.] {
            let env = Envelope {
                units: [0., 0., s, 0.],
                ..ENV
            };
            for h in env.handles() {
                let dx = if matches!(h, Attack | Sustain) {
                    -5.
                } else {
                    5.
                };
                assert_eq!(env.hit(env.position(h) + point(px(dx), px(0.))), Some(h));
            }
            assert_eq!(
                env.hit((env.position(Sustain) + env.position(Decay)) * 0.5),
                Some(Sustain)
            );
        }
    }

    #[test]
    fn drags_stop_at_the_edges_and_leave_other_values_alone() {
        let far = point(px(900.), px(900.));
        assert_eq!(ENV.dragged(Decay, far), [0.25, 1., 0., 0.6]);
        assert_eq!(ENV.dragged(Sustain, far * -1.), [0.25, 0.4, 1., 0.6]);
        assert_eq!(ENV.dragged(Attack, far * -1.), [0., 0.4, 0.5, 0.6]);
        assert_eq!(ENV.dragged(Release, far), [0.25, 0.4, 0.5, 1.]);
        let ads = Envelope {
            release: false,
            ..ENV
        };
        assert_eq!(ads.curve().last(), Some(&ads.position(Sustain)));
        assert_eq!(ads.dragged(Release, far), ads.units);
    }
}

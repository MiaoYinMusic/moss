//! An ADSR drawing in local pixels. Times are fractions of their own travel.
use super::{editor_paint::path, theme};
use gpui::{
    Bounds, CursorStyle, Div, Hsla, Pixels, Point, canvas, div, point, prelude::*, px, size,
};
use moss_sound_kit::{Stage, envelope_level};

type Pos = Point<Pixels>;
const PAD: f32 = 11.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Attack,
    Decay,
    Sustain,
    Release,
    /// Where the hold ends.
    Hold,
}
use Handle::*;

#[derive(Clone, Copy)]
pub struct Envelope {
    pub units: [f64; 4],
    pub width: f32,
    pub height: f32,
    pub release: bool,
    /// Between attack and decay, if it has one.
    pub hold: Option<f64>,
    /// Around the curve.
    pub pad: f32,
    /// The level at a fraction of a stage, as [`envelope_level`].
    pub level: fn(Stage, f64, f64) -> f64,
}

impl Envelope {
    /// Without a hold, and with the curves of [`moss_sound_kit::Envelope`].
    pub fn adsr(units: [f64; 4], width: f32, height: f32, release: bool) -> Self {
        Self {
            units,
            width,
            height,
            release,
            hold: None,
            pad: PAD,
            level: envelope_level,
        }
    }

    fn span(self) -> f32 {
        let stages = if self.release { 3.6 } else { 2.6 };
        let hold = if self.hold.is_some() { 1. } else { 0. };
        (self.width - 2. * self.pad) / (stages + hold)
    }

    fn rise(self) -> f32 {
        self.height - 2. * self.pad
    }

    /// Where a level is after so many travels of a time.
    pub fn at(self, time: f64, level: f64) -> Pos {
        point(
            px(self.pad + self.span() * time as f32),
            px(self.pad + self.rise() * (1. - level as f32)),
        )
    }

    /// The times at which attack, hold, decay, the plateau and the release end.
    pub fn ends(self) -> [f64; 5] {
        let [attack, decay, _, release] = self.units;
        let hold = attack + self.hold.unwrap_or(0.);
        let plateau = hold + decay + 0.6;
        [attack, hold, hold + decay, plateau, plateau + release]
    }

    pub fn handles(self) -> impl Iterator<Item = Handle> {
        [Attack, Decay, Sustain, Release]
            .into_iter()
            .take(if self.release { 4 } else { 3 })
            .chain(self.hold.map(|_| Hold))
    }

    pub fn position(self, handle: Handle) -> Pos {
        let ([attack, hold, decay, plateau, release], s) = (self.ends(), self.units[2]);
        let (time, level) = match handle {
            Attack => (attack, 1.),
            Hold => (hold, 1.),
            Decay => (decay, s),
            Sustain => (plateau, s),
            Release => (release, 0.),
        };
        self.at(time, level)
    }

    pub fn curve(self) -> Vec<Pos> {
        let [_, d, s, r] = self.units;
        let ends = self.ends();
        let level = |stage, t| (self.level)(stage, t, s);
        let mut points = vec![self.at(0., 0.), self.at(ends[0], level(Stage::Attack, 1.))];
        points.extend(self.hold.map(|_| self.position(Hold)));
        let fall = |stage, start: f64, length: f64, steps: u8| {
            (1..=steps).map(move |i| {
                let t = f64::from(i) / f64::from(steps);
                self.at(start + length * t, (self.level)(stage, t, s))
            })
        };
        points.extend(fall(Stage::Decay, ends[1], d, if d > 0. { 64 } else { 0 }));
        points.extend([self.position(Decay), self.position(Sustain)]);
        if self.release {
            // A line, as in the Synth, needs only its end.
            let is_line = (level(Stage::Release, 0.5) - s / 2.).abs() < 1e-9;
            let steps = if is_line { 1 } else { 64 };
            points.extend(fall(Stage::Release, ends[3], r, steps));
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
        // Each with whether this one lies on its left if both are at one place.
        let others = match (h, self.hold.is_some()) {
            (Attack, true) => [Some((Hold, true)), Some((Decay, true))],
            (Attack, false) => [Some((Decay, true)), None],
            (Hold, _) => [Some((Attack, false)), Some((Decay, true))],
            (Decay, true) => [Some((Hold, false)), Some((Attack, false))],
            (Decay, false) => [Some((Attack, false)), None],
            (Sustain, _) if !self.release => [None; 2],
            (Sustain, _) => [Some((Release, true)), None],
            (Release, _) => [Some((Sustain, false)), None],
        };
        for (other, is_left) in others.into_iter().flatten() {
            let q = self.position(other);
            let dx = (p.x - q.x).abs();
            let dy = (p.y - q.y).abs();
            if dx >= px(20.) || dy >= px(20.) {
                continue;
            }
            let mid = (p + q) * 0.5;
            let (mut from, mut to) = (b.origin, b.bottom_right());
            if dy > dx {
                if p.y < q.y {
                    to.y = to.y.min(mid.y);
                } else {
                    from.y = from.y.max(mid.y);
                }
            } else if is_left {
                to.x = to.x.min(mid.x);
            } else {
                from.x = from.x.max(mid.x);
            }
            b = Bounds::from_corners(from, to);
        }
        // The hold is between two others and lies on them, so it keeps some room.
        if h == Hold && b.size.width < px(6.) {
            b.origin.x = p.x - px(3.);
            b.size.width = px(6.);
        }
        b
    }

    /// The last one lies on the others.
    pub fn hit(self, at: Pos) -> Option<Handle> {
        let hit = self.handles().filter(|&h| self.bounds(h).contains(&at));
        hit.last()
    }

    /// The hold after its handle was dragged so far.
    pub fn held(self, delta: Pos) -> f64 {
        let hold = self.hold.unwrap_or(0.);
        (hold + f64::from(delta.x / px(self.span()))).clamp(0., 1.)
    }

    pub fn dragged(self, h: Handle, delta: Pos) -> [f64; 4] {
        let mut u = self.units;
        let dx = f64::from(delta.x / px(self.span()));
        let dy = f64::from(delta.y / px(self.rise()));
        if matches!(h, Attack | Decay) || (h == Release && self.release) {
            let i = h as usize;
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

    pub fn handle(self, h: Handle, held: bool, color: Hsla) -> Div {
        let b = self.bounds(h);
        debug_assert_eq!(self.hit(b.center()), Some(h));
        let center = self.position(h) - b.origin;
        let cursor = match h {
            Attack | Hold | Release => CursorStyle::ResizeLeftRight,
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
                    .border_color(color)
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
                    .bg(color),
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
        units: [0.25, 0.4, 0.5, 0.6],
        hold: None,
        pad: PAD,
        level: envelope_level,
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

    #[test]
    fn a_hold_has_a_dot_that_can_always_be_reached() {
        for hold in [0., 0.03, 0.1, 0.8] {
            for d in [0., 0.03, 0.4] {
                for s in [0., 0.9, 1.] {
                    let env = Envelope {
                        units: [0.2, d, s, 0.3],
                        hold: Some(hold),
                        ..ENV
                    };
                    check_dots(env);
                    for h in env.handles() {
                        let center = env.bounds(h).center();
                        assert_eq!(env.hit(center), Some(h), "{hold} {d} {s}");
                    }
                    let delta = point(px(12.), px(0.));
                    let moved = Envelope {
                        hold: Some(env.held(delta)),
                        ..env
                    };
                    let far = moved.position(Hold) - env.position(Hold);
                    assert!((far.x - delta.x).abs() < px(0.001) || hold == 0.8);
                }
            }
        }
    }

    /// The curve and the places to touch in the panels of the old instruments, in hundredths of
    /// a point. The number was written down before a hold came.
    #[test]
    fn the_old_envelope_card_is_unchanged() {
        let grid = [0., 0.07, 0.31, 0.66, 1.];
        let mut places = Vec::new();
        for n in 0..2 * 5_usize.pow(4) {
            let units = [1, 5, 25, 125].map(|step| grid[n / step % 5]);
            let env = Envelope::adsr(units, 419., 76., n < 625);
            places.extend(env.curve());
            for handle in env.handles() {
                let b = env.bounds(handle);
                places.extend([env.position(handle), b.origin, b.bottom_right()]);
                assert_eq!(env.hit(b.center()), Some(handle), "{units:?}");
            }
        }
        let numbers = places.iter().flat_map(|p| [p.x, p.y]);
        let hash = numbers.fold(0xcbf2_9ce4_8422_2325_u64, |hash, number| {
            let number = (f32::from(number) * 100.).round() as i64 as u64;
            (hash ^ number).wrapping_mul(0x100_0000_01b3)
        });
        assert_eq!(hash, 12_320_152_036_468_065_614);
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

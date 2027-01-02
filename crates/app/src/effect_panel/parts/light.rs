//! The light of something that was struck, such as a pad. It has no timer: how bright it is follows
//! from the time of the news.

use std::time::{Duration, Instant};

const GOES_OUT_IN: Duration = Duration::from_millis(280);

#[derive(Clone, Copy, Default)]
pub(in crate::effect_panel) struct Light {
    struck: Option<(Instant, f32)>,
    level: f32,
}

impl Light {
    /// Full at once, and as bright as its velocity. A strike of the song can be older than the news
    /// that tells it.
    pub fn strike(&mut self, velocity: u8, at: Instant) {
        self.struck = Some((at, f32::from(velocity) / 127.));
    }

    /// Goes on to this time. Whether that is another picture, which it never is once the light is
    /// out.
    pub fn hear(&mut self, now: Instant) -> bool {
        let before = self.level;
        self.level = self.struck.map_or(0., |(at, brightness)| {
            let age = now.saturating_duration_since(at).as_secs_f32();
            brightness * (1. - age / GOES_OUT_IN.as_secs_f32()).max(0.)
        });
        if self.level == 0. {
            self.struck = None;
        }
        self.level != before
    }

    /// From 0 to 1.
    pub fn level(&self) -> f32 {
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, seconds: f32) -> Instant {
        start + Duration::from_secs_f32(seconds)
    }

    #[test]
    fn a_light_goes_out_and_then_nothing_is_drawn() {
        let start = Instant::now();
        let mut light = Light::default();
        assert!(!light.hear(start), "nothing was struck");
        light.strike(127, start);
        for (time, level) in [
            (0., 1.),
            (0.07, 0.75),
            (0.14, 0.5),
            (0.21, 0.25),
            (0.28, 0.),
        ] {
            assert!(light.hear(after(start, time)), "another picture at {time}");
            assert!(
                (light.level() - level).abs() < 1e-3,
                "{} at {time}",
                light.level()
            );
        }
        for time in [0.29, 1., 60.] {
            assert!(!light.hear(after(start, time)), "dark already at {time}");
        }
    }

    #[test]
    fn a_second_strike_begins_anew() {
        let start = Instant::now();
        let mut light = Light::default();
        light.strike(127, start);
        light.hear(after(start, 0.2));
        light.strike(64, after(start, 0.2));
        assert!(light.hear(after(start, 0.2)));
        assert!(
            (light.level() - 64. / 127.).abs() < 1e-3,
            "{}",
            light.level()
        );
        light.hear(after(start, 0.34));
        assert!(
            (light.level() - 32. / 127.).abs() < 1e-3,
            "{}",
            light.level()
        );
        assert!(light.hear(after(start, 0.48)));
        assert_eq!(light.level(), 0.);
    }

    /// The news come once for each picture, and a hit can lie between two of them.
    #[test]
    fn a_strike_that_is_heard_late_has_already_lost_some_light() {
        let start = Instant::now();
        let mut light = Light::default();
        light.strike(127, start);
        assert!(light.hear(after(start, 0.14)));
        assert!((light.level() - 0.5).abs() < 1e-3, "{}", light.level());
        light.strike(127, start);
        assert!(light.hear(after(start, 1.)), "the picture without it");
        assert_eq!(light.level(), 0.);
    }
}

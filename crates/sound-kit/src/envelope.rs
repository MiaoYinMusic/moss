use crate::clean;

#[derive(Clone, Copy)]
pub enum Stage {
    Attack,
    Decay,
    Release,
}

/// Continuous level at a fraction of a stage. Release starts at the held level.
pub fn envelope_level(stage: Stage, t: f64, level: f64) -> f64 {
    match stage {
        Stage::Attack => t,
        Stage::Decay => level + (1. - level) * (-5. * t).exp(),
        Stage::Release => level * (1. - t),
    }
}

#[derive(Clone, Copy)]
pub struct Adsr {
    pub attack_ms: f64,
    pub decay_ms: f64,
    pub sustain_pct: f64,
    pub release_ms: f64,
}

#[test]
fn drawn_stages_follow_the_playing_envelope() {
    let mut env = Envelope::default();
    let p = Adsr {
        attack_ms: 200.,
        decay_ms: 200.,
        sustain_pct: 35.,
        release_ms: 200.,
    };
    let mut check = |stage, start, off| {
        for i in 1..=9600 {
            let actual = env.tick(&p, 48000., off);
            let drawn = envelope_level(stage, i as f64 / 9600., start);
            // The decay takes discrete steps towards sustain.
            assert!((actual - drawn).abs() < 0.00007, "{i}: {actual} vs {drawn}");
        }
        env.level
    };
    check(Stage::Attack, 0., false);
    let held = check(Stage::Decay, 0.35, false);
    check(Stage::Release, held, true);
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Envelope {
    level: f64,
    peaked: bool,
    release: Option<f64>,
}
impl Envelope {
    #[inline]
    pub(crate) fn tick(&mut self, p: &Adsr, rate: f64, off: bool) -> f64 {
        let samples = |ms: f64| (ms * 0.001 * rate).max(1.);
        if off {
            let step = *self
                .release
                .get_or_insert_with(|| self.level / samples(p.release_ms));
            self.level = (self.level - step).max(0.);
        } else if !self.peaked {
            self.level = (self.level + 1. / samples(p.attack_ms)).min(1.);
            self.peaked = self.level >= 1.;
        } else {
            let sustain = p.sustain_pct * 0.01;
            self.level += (sustain - self.level) * (5. / samples(p.decay_ms)).min(1.);
        }
        self.level = clean(self.level);
        self.level
    }
}

#[test]
fn changing_release_time_keeps_the_first_release_step() {
    let mut env = Envelope::default();
    let mut p = Adsr {
        attack_ms: 1.,
        decay_ms: 0.,
        sustain_pct: 100.,
        release_ms: 1.,
    };
    for _ in 0..4 {
        env.tick(&p, 8000., false);
    }
    assert_eq!(env.tick(&p, 8000., true), 0.4375);
    p.release_ms = 0.;
    assert_eq!(env.tick(&p, 8000., true), 0.375);
}

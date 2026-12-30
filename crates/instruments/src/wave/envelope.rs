//! An envelope that runs from frame to frame.

use super::{parameters::Values, shown::Passing, step::FRAMES};
use moss_sound_kit::octaves;
use std::f64::consts::LOG2_E;

/// Its knobs: times in frames, Sustain from 0 to 1.
#[derive(Clone, Copy)]
pub struct Stages {
    pub attack: f64,
    pub hold: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

impl Stages {
    /// `id` is that of Attack.
    pub fn new(values: &Values, id: u16, rate: f64) -> Self {
        let frames = |id| (values.of(id) * 0.001 * rate).round();
        Self {
            attack: frames(id),
            hold: frames(id + 1),
            decay: frames(id + 2),
            sustain: values.of(id + 3) * 0.01,
            release: frames(id + 4),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
    Over,
}

impl Stage {
    pub const ALL: [Self; 6] = [
        Self::Attack,
        Self::Hold,
        Self::Decay,
        Self::Sustain,
        Self::Release,
        Self::Over,
    ];
}

/// Attack is a straight line. Decay and release fall like a discharge, but end on time. A
/// stage takes its length from the knobs when it begins.
#[derive(Clone, Copy)]
pub struct Envelope {
    stages: Stages,
    stage: Stage,
    level: f64,
    /// How many frames it moves in all and still, and where it is then.
    whole: u32,
    left: u32,
    goal: f64,
    /// Each frame multiplies the level by the first and adds the second.
    factor: f64,
    offset: f64,
}

impl Envelope {
    pub fn new(stages: Stages) -> Self {
        let mut envelope = Self {
            stages,
            stage: Stage::Attack,
            level: 0.,
            whole: 0,
            left: 0,
            goal: 0.,
            factor: 1.,
            offset: 0.,
        };
        envelope.line(stages.attack, 1.);
        envelope
    }

    /// Before each step. Only Sustain moves with its knob.
    pub fn next(&mut self, stages: Stages) {
        self.stages = stages;
        if self.stage == Stage::Sustain && self.goal != stages.sustain {
            self.line(FRAMES as f64, stages.sustain);
        }
    }

    /// Within a step. It counts when the release begins.
    pub fn hear(&mut self, stages: Stages) {
        self.stages.release = stages.release;
    }

    pub fn level(&self) -> f64 {
        self.level
    }

    pub fn passing(&self) -> Passing {
        Passing {
            stage: self.stage,
            way: 1. - self.left as f32 / self.whole.max(1) as f32,
            level: self.level as f32,
        }
    }

    pub fn is_over(&self) -> bool {
        self.stage == Stage::Over
    }

    pub fn release(&mut self) {
        self.end(self.stages.release);
    }

    /// Falls silent within so many frames, also when it is in its release already.
    pub fn end(&mut self, frames: f64) {
        let ends_before = self.stage == Stage::Release && f64::from(self.left) <= frames;
        if !ends_before && !self.is_over() {
            self.stage = Stage::Release;
            self.fall(frames, 0.);
        }
    }

    /// The level at the next frame.
    #[inline(always)]
    pub fn frame(&mut self) -> f64 {
        if self.left > 0 {
            self.level = self.level * self.factor + self.offset;
            self.left -= 1;
            if self.left == 0 {
                self.arrive();
            }
        }
        self.level
    }

    /// The level after so many frames.
    pub fn run(&mut self, frames: u32) -> f64 {
        for _ in 0..frames {
            if self.left == 0 {
                break;
            }
            self.frame();
        }
        self.level
    }

    fn arrive(&mut self) {
        self.level = self.goal;
        match self.stage {
            Stage::Attack if self.stages.hold > 0. => {
                self.stage = Stage::Hold;
                self.line(self.stages.hold, 1.);
            }
            Stage::Attack | Stage::Hold => {
                self.stage = Stage::Decay;
                self.fall(self.stages.decay, self.stages.sustain);
            }
            Stage::Decay => self.stage = Stage::Sustain,
            Stage::Release => self.stage = Stage::Over,
            Stage::Sustain | Stage::Over => {}
        }
    }

    fn line(&mut self, frames: f64, goal: f64) {
        let frames = frames.max(1.);
        self.factor = 1.;
        self.offset = (goal - self.level) / frames;
        (self.whole, self.left, self.goal) = (frames as u32, frames as u32, goal);
    }

    /// Five time constants, and the rest that a discharge would keep is spread over them.
    fn fall(&mut self, frames: f64, goal: f64) {
        let frames = frames.max(1.);
        let rest = octaves(-5. * LOG2_E);
        let floor = goal - (self.level - goal) * rest / (1. - rest);
        self.factor = octaves(-5. * LOG2_E / frames);
        self.offset = floor * (1. - self.factor);
        (self.whole, self.left, self.goal) = (frames as u32, frames as u32, goal);
    }
}

/// The level of a drawn envelope at a fraction of a stage. The release starts at `level`.
pub fn envelope_level(stage: moss_sound_kit::Stage, way: f64, level: f64) -> f64 {
    use moss_sound_kit::Stage;
    let (from, goal) = match stage {
        Stage::Attack => return way,
        Stage::Decay => (1., level),
        Stage::Release => (level, 0.),
    };
    let rest = octaves(-5. * LOG2_E);
    goal + (from - goal) * (octaves(-5. * LOG2_E * way) - rest) / (1. - rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGES: Stages = Stages {
        attack: 100.,
        hold: 50.,
        decay: 1000.,
        sustain: 0.4,
        release: 300.,
    };

    #[test]
    fn stages_end_on_time() {
        let mut envelope = Envelope::new(STAGES);
        assert!((envelope.run(50) - 0.5).abs() < 1e-12);
        assert!(envelope.run(49) < 1.);
        for _ in 0..51 {
            assert_eq!(envelope.frame(), 1.);
        }
        // Halfway only e^-2.5 of the way is left.
        let middle = envelope.run(500);
        assert!((middle - (0.4 + 0.6 * 0.0759)).abs() < 1e-3, "{middle}");
        assert!(envelope.run(499) > 0.4);
        for _ in 0..500 {
            assert_eq!(envelope.frame(), 0.4);
        }
        envelope.release();
        assert!(envelope.run(299) > 0. && !envelope.is_over());
        assert_eq!(envelope.run(1), 0.);
        assert!(envelope.is_over());
    }

    #[test]
    fn drawn_stages_follow_the_playing_envelope() {
        use moss_sound_kit::Stage;
        let mut envelope = Envelope::new(STAGES);
        let mut check = |stage, frames: u32, way, held| {
            let level = envelope.run(frames);
            let drawn = envelope_level(stage, way, held);
            assert!((level - drawn).abs() < 1e-9, "{way}: {level} {drawn}");
        };
        check(Stage::Attack, 50, 0.5, 0.4);
        check(Stage::Decay, 100 + 250, 0.25, 0.4);
        check(Stage::Decay, 500, 0.75, 0.4);
        envelope.run(1000);
        envelope.release();
        let level = envelope.run(90);
        assert!((level - envelope_level(Stage::Release, 0.3, 0.4)).abs() < 1e-9);
        assert_eq!(envelope_level(Stage::Release, 1., 0.4), 0.);
    }

    #[test]
    fn a_key_may_go_up_at_any_time() {
        for frames in [0, 30, 120, 400, 2000] {
            let mut envelope = Envelope::new(STAGES);
            envelope.run(frames);
            let held = envelope.level();
            envelope.release();
            let next = envelope.frame();
            assert!(next <= held && held - next < 0.02, "{frames}");
            envelope.run(298);
            // It is on its way out already, and that does not take longer now.
            envelope.end(100.);
            assert!(!envelope.is_over());
            envelope.run(1);
            assert!(envelope.is_over());
        }
    }

    #[test]
    fn sustain_follows_its_knob_in_a_line() {
        let mut envelope = Envelope::new(STAGES);
        envelope.run(2000);
        envelope.next(Stages {
            sustain: 0.8,
            ..STAGES
        });
        assert!((envelope.run(FRAMES as u32 / 2) - 0.6).abs() < 1e-12);
        assert_eq!(envelope.run(FRAMES as u32 / 2), 0.8);
        assert_eq!(envelope.run(100), 0.8);
    }

    #[test]
    fn stages_without_a_length_are_skipped() {
        let mut envelope = Envelope::new(Stages {
            attack: 0.,
            hold: 0.,
            decay: 0.,
            sustain: 0.3,
            release: 0.,
        });
        assert_eq!(envelope.frame(), 1.);
        assert_eq!(envelope.frame(), 0.3);
        envelope.release();
        assert_eq!(envelope.frame(), 0.);
        assert!(envelope.is_over());
    }
}

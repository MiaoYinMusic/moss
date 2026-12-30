//! What moves in a voice: two envelopes and the LFOs, beside what its note says.

use super::{
    envelope::{Envelope, Stages},
    lfo::CYCLE,
    matrix::{
        ENV_1, KEY, LFO_1, MACRO_1, MOD_WHEEL, Matrix, PITCH_BEND, PRESSURE, RANDOM, Sources,
        VELOCITY,
    },
    parameters::Values,
    shown::Passing,
    step::FRAMES,
    voice::{Sound, draw},
};

/// The first knobs of Env 2 and 3.
const ENVELOPES: [u16; 2] = [4320, 4340];

#[derive(Clone, Copy)]
pub struct Mover {
    pub key: u8,
    velocity: f64,
    /// All that is random in the note comes from here.
    seed: u32,
    envelopes: [Envelope; 2],
    /// Where each LFO began, how far it has gone since, and how far it goes in a frame. A free
    /// one is in [`Sound`], but begins where the note wants it.
    starts: [u128; 4],
    ways: [u128; 4],
    pub speeds: [u64; 4],
    /// How many frames of a step were left when it began.
    late: u32,
}

impl Mover {
    /// `late` is how many frames there are before the next step.
    pub fn new(
        key: u8,
        velocity: f64,
        seed: u32,
        late: u32,
        sound: &Sound,
        matrix: &mut Matrix,
    ) -> Self {
        let mut mover = Self {
            key,
            velocity,
            seed,
            envelopes: ENVELOPES.map(|id| Envelope::new(Stages::new(&sound.knobs, id, sound.rate))),
            starts: starts(&sound.knobs),
            ways: [0; 4],
            speeds: [0; 4],
            late,
        };
        // Sources can move what counts only at the beginning.
        let values = matrix.moved(&mover.sources(0., sound, matrix));
        mover.envelopes = ENVELOPES.map(|id| Envelope::new(Stages::new(values, id, sound.rate)));
        mover.starts = starts(values);
        mover.follow(values, sound);
        mover
    }

    /// Goes on to the end of a step.
    pub fn go(&mut self) {
        let frames = FRAMES as u32 + std::mem::take(&mut self.late);
        for envelope in &mut self.envelopes {
            envelope.run(frames);
        }
        for (way, speed) in self.ways.iter_mut().zip(self.speeds) {
            *way += u128::from(speed) * u128::from(frames);
        }
    }

    /// What the knobs say about the next step.
    pub fn follow(&mut self, values: &Values, sound: &Sound) {
        for (envelope, id) in self.envelopes.iter_mut().zip(ENVELOPES) {
            envelope.next(Stages::new(values, id, sound.rate));
        }
        self.speeds = std::array::from_fn(|i| {
            let rate = values.of(4401 + 100 * i as u16) / sound.rate;
            sound.lfos[i].speed(rate, &sound.tempo)
        });
    }

    /// Within a step, see [`Envelope::hear`].
    pub fn hear(&mut self, values: &Values, sound: &Sound) {
        for (envelope, id) in self.envelopes.iter_mut().zip(ENVELOPES) {
            envelope.hear(Stages::new(values, id, sound.rate));
        }
    }

    pub fn release(&mut self) {
        self.envelopes.iter_mut().for_each(Envelope::release);
    }

    /// In which cycle an LFO is, and where in it, from 0 to 1.
    fn phase(&self, i: usize, sound: &Sound) -> (u32, f64) {
        let lfo = &sound.lfos[i];
        let way = if lfo.is_free() {
            sound.free[i]
        } else {
            self.ways[i]
        };
        lfo.phase(way.wrapping_add(self.starts[i]))
    }

    /// What the shape Random has for a cycle of an LFO.
    fn drawn(&self, i: usize, cycle: u32, sound: &Sound) -> f64 {
        // All voices hear the same free one.
        let seed = if sound.lfos[i].is_free() {
            0
        } else {
            self.seed
        };
        // The first numbers are for the note itself.
        draw(seed, cycle.wrapping_mul(4).wrapping_add(1000 + i as u32))
    }

    /// For a window: Env 2 and 3, and the phases of the LFOs with what Random has drawn.
    pub fn passing(&self, sound: &Sound) -> ([Passing; 2], [f32; 4], [f32; 4]) {
        let phases: [_; 4] = std::array::from_fn(|i| self.phase(i, sound));
        let drawn = std::array::from_fn(|i| self.drawn(i, phases[i].0, sound) as f32);
        let envelopes = self.envelopes.each_ref().map(Envelope::passing);
        (envelopes, phases.map(|(_, phase)| phase as f32), drawn)
    }

    /// `amp` is Env 1, which the voice has itself.
    pub fn sources(&self, amp: f64, sound: &Sound, matrix: &Matrix) -> Sources {
        let mut all = [0.; _];
        all[ENV_1] = amp;
        for (i, envelope) in self.envelopes.iter().enumerate() {
            all[ENV_1 + 1 + i] = envelope.level();
        }
        for (i, lfo) in sound.lfos.iter().enumerate() {
            if !matrix.uses(LFO_1 + i) {
                continue;
            }
            let (cycle, phase) = self.phase(i, sound);
            all[LFO_1 + i] = lfo.value(phase, self.drawn(i, cycle, sound));
        }
        for (i, id) in (4010..4014).enumerate() {
            all[MACRO_1 + i] = sound.knobs.of(id) * 0.01;
        }
        all[VELOCITY] = self.velocity;
        all[KEY] = (0.5 + (f64::from(self.key) - 60.) / 120.).clamp(0., 1.);
        all[MOD_WHEEL] = sound.wheel;
        all[PITCH_BEND] = 0.5 + 0.5 * sound.bend;
        all[PRESSURE] = sound.pressure;
        all[RANDOM] = draw(self.seed, 0);
        all
    }
}

fn starts(values: &Values) -> [u128; 4] {
    std::array::from_fn(|i| (values.of(4405 + 100 * i as u16) / 360. * CYCLE as f64) as u128)
}

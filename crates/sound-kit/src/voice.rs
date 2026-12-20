use crate::{Adsr, clean, envelope::Envelope, octaves, sine};

pub type Frame = [f64; 2];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Low,
    Band,
    High,
    Off,
}

pub struct Patch {
    pub amp: Adsr,
    pub filter_env: Adsr,
    pub mode: Mode,
    pub cutoff_hz: f64,
    pub resonance: f64,
    pub env_semitones: f64,
    pub tracking_pct: f64,
    pub velocity_pct: f64,
    /// Linear gain, with 1 for unity.
    pub gain: f64,
}

#[derive(Default)]
pub struct Voice {
    amp: Envelope,
    filter_env: Envelope,
    state: [Frame; 2],
    finished: bool,
}

impl Voice {
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Pitch is a MIDI note, velocity is 0 to 1 and modulation is in semitones.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        frame: Frame,
        p: &Patch,
        rate: f64,
        pitch: f64,
        velocity: f64,
        modulation: f64,
        released: bool,
    ) -> Frame {
        let env = self.filter_env.tick(&p.filter_env, rate, released);
        let amp = self.amp.tick(&p.amp, rate, released);
        self.finished |= released && amp == 0.;
        let gain = amp * p.gain * (1. - (1. - velocity) * p.velocity_pct * 0.01);
        if p.mode == Mode::Off {
            return frame.map(|x| x * gain);
        }
        let semi = (pitch - 60.) * p.tracking_pct * 0.01 + p.env_semitones * env + modulation;
        let f = (p.cutoff_hz * octaves(semi / 12.) / rate).clamp(0.0001, 0.46);
        // Trapezoidal state variable filter.
        let g = sine(f * 0.5) / sine(0.25 + f * 0.5);
        let damping = 1.65 - 0.0155 * p.resonance;
        let a = 1. / (1. + g * (damping + g));
        std::array::from_fn(|i| {
            let [s, t] = self.state[i];
            let band = (s + g * (frame[i] - t)) * a;
            let low = t + g * band;
            self.state[i] = [clean(2. * band - s), clean(2. * low - t)];
            gain * match p.mode {
                Mode::Low => low,
                Mode::Band => band,
                Mode::Off => unreachable!(),
                Mode::High => frame[i] - damping * band - low,
            }
        })
    }
}

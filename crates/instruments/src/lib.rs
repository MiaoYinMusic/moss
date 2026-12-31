//! In-process instruments. The callback only touches preallocated voices, immutable
//! sample memory and atomic knob mailboxes.
mod clock;
pub mod drums;
mod parameters;
pub mod preset_text;
pub mod sampler;
mod synth;
mod travel;
pub mod wave;
pub use drums::PADS;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_project_model::Sound;
use moss_sound_kit::{
    Adsr, Frame, Kind, Manual, Mode, Parameter, Patch, clean, octaves, sample_rate_or_default, sine,
};
use parameters::SYNTH;
pub use parameters::{Instrument, offer_wave_synth};
pub use sampler::preview;
use std::{sync::Arc, time::Instant};
use travel::Travel;

/// A zone with its file.
pub type Sample = (Sound, Arc<[f32]>);

#[derive(Clone)]
pub struct Controls {
    /// All knobs, and behind them the pairs of the Wave Synth.
    knobs: Arc<[Manual]>,
    wave: Option<Arc<wave::Shared>>,
    sampler: Option<Arc<sampler::Changes>>,
    drums: Option<Arc<drums::Shared>>,
}

impl Controls {
    pub fn set(&self, id: u16, value: f64) {
        if let Some(drums) = &self.drums {
            if let Some(place) = drums::place(id) {
                prepare(id, value);
                self.knobs[place].set(value);
                drums.has_turned();
            }
            return;
        }
        prepare(id, value);
        if let Some(k) = self.knobs.iter().find(|k| k.param.id == id) {
            k.set(value);
            if let Some(wave) = &self.wave {
                wave.has_turned(id);
            }
        }
    }

    /// Gives a Sampler other zones. Notes go on, if theirs is still there.
    pub fn set_samples(&self, samples: Vec<Sample>) {
        if let Some(sampler) = &self.sampler {
            sampler.set(samples);
        }
    }

    /// Many times in a second, so that the last zones arrive.
    pub fn tick(&self) {
        if let Some(sampler) = &self.sampler {
            sampler.offer();
        }
    }

    /// Several at once, such as a whole sound. A table can take many milliseconds, so none of
    /// them turns before all tables are there.
    pub fn set_all(&self, knobs: &[(u16, f64)]) {
        for (id, value) in knobs {
            prepare(*id, *value);
        }
        for (id, value) in knobs {
            self.set(*id, *value);
        }
    }

    /// What the newest note of a Wave Synth does. A window asks for each of its pictures, and
    /// the first time the answer is still `None`.
    pub fn shown(&self) -> Option<wave::View> {
        self.wave.as_ref()?.shown.read()
    }

    /// The same of a Sampler.
    pub fn sampler_shown(&self) -> Option<sampler::View> {
        self.sampler.as_ref()?.shown.read()
    }

    /// The same for the Drums.
    pub fn drums_shown(&self) -> Option<drums::View> {
        self.drums.as_ref()?.shown.read()
    }
}

/// Before a knob turns, but not on the audio thread: builds the table that it chooses.
pub fn prepare(id: u16, value: f64) {
    wave::prepare(id, value);
    drums::prepare(id, value);
}

pub fn create(
    kind: Instrument,
    rate: f64,
    values: &[(u16, f64)],
    samples: Vec<Sample>,
) -> (Box<dyn AudioProcessor>, Controls) {
    match kind {
        Instrument::WaveSynth => return wave::create(rate, values),
        Instrument::Drums => return drums::create(rate, values),
        Instrument::Sampler => return sampler::create(rate, values, samples),
        Instrument::Synth => {}
    }
    let player = Player::new(rate, values);
    let controls = player.controls.clone();
    (Box::new(player), controls)
}

impl Player {
    fn new(rate: f64, values: &[(u16, f64)]) -> Self {
        let rate = sample_rate_or_default(rate);
        let mut v = [0.; KNOBS];
        let knobs = (SYNTH.iter())
            .enumerate()
            .map(|(i, p)| {
                let manual = Manual::new(p, values);
                v[i] = manual.get();
                manual
            })
            .collect();
        let controls = Controls {
            knobs,
            wave: None,
            sampler: None,
            drums: None,
        };
        Self {
            rate,
            controls,
            revisions: [0; KNOBS],
            values: v,
            targets: v,
            ramps: [0; KNOBS],
            active: 0,
            voices: Vec::with_capacity(64),
            pedal: false,
            bend: 0.,
            wheel: 0.,
            keys: [0; 128],
            serial: 0,
            tail: [0.; 2],
            fresh: true,
        }
    }
}

fn db(x: f64) -> f64 {
    octaves(x * (std::f64::consts::LOG2_10 / 20.))
}
fn balance([l, r]: Frame, pan: f64) -> Frame {
    [l * (1. - pan.max(0.)), r * (1. + pan.min(0.))]
}

fn plain(p: &Parameter, value: f32) -> f64 {
    let t = f64::from(value).clamp(0., 1.);
    if let Kind::Range { min, mid, max, .. } = p.kind
        && mid != (min + max) * 0.5
    {
        return p.clamp(Travel::new(p).value(t));
    }
    p.from_unit(t)
}

#[derive(Default)]
struct Voice {
    key: u8,
    velocity: f64,
    serial: u64,
    age: u64,
    released: bool,
    sustained: bool,
    fade_in: bool,
    done: bool,
    rng: u32,
    phase: [f64; 10],
    pitch: f64,
    pitched: moss_sound_kit::Voice,
    last: Frame,
}
impl Voice {
    fn noise(&mut self) -> f64 {
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.rng as i32) / 2147483648.
    }
    fn filtered(&mut self, frame: Frame, patch: &Patch, rate: f64, modulation: f64) -> Frame {
        let out = self.pitched.tick(
            frame,
            patch,
            rate,
            self.pitch,
            self.velocity,
            modulation,
            self.released,
        );
        self.done |= self.pitched.finished();
        out
    }
}

fn patch(p: &[f64; KNOBS]) -> Patch {
    let adsr = |i: usize| Adsr {
        attack_ms: p[i],
        decay_ms: p[i + 1],
        sustain_pct: p[i + 2],
        release_ms: p[i + 3],
    };
    Patch {
        amp: adsr(6),
        filter_env: adsr(10),
        mode: match p[0] as usize {
            0 => Mode::Low,
            1 => Mode::Band,
            2 => Mode::High,
            _ => Mode::Off,
        },
        cutoff_hz: p[1],
        resonance: p[2],
        env_semitones: p[3],
        tracking_pct: p[4],
        velocity_pct: p[5],
        gain: db(p[14]),
    }
}

const KNOBS: usize = SYNTH.len();

/// Plays the Synth. The others have players of their own.
struct Player {
    rate: f64,
    controls: Controls,
    revisions: [u64; KNOBS],
    values: [f64; KNOBS],
    targets: [f64; KNOBS],
    ramps: [u32; KNOBS],
    /// A bit for each knob that still moves.
    active: u32,
    voices: Vec<Voice>,
    pedal: bool,
    bend: f64,
    wheel: f64,
    keys: [u64; 128],
    serial: u64,
    tail: Frame,
    fresh: bool,
}

impl Player {
    fn set(&mut self, i: usize, v: f64) {
        self.targets[i] = v;
        if self.fresh || !matches!(self.controls.knobs[i].param.kind, Kind::Range { .. }) {
            self.values[i] = v;
        } else {
            self.active |= 1 << i;
            self.ramps[i] = (self.rate * 0.005) as u32;
        }
    }
    fn glide(&mut self) {
        let mut mask = self.active;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            self.values[i] += (self.targets[i] - self.values[i]) / f64::from(self.ramps[i]);
            self.ramps[i] -= 1;
            if self.ramps[i] == 0 {
                self.active &= !(1 << i);
                self.values[i] = self.targets[i];
            }
        }
    }
    fn retire(&mut self, i: usize) {
        // Continue the last sample in a short decaying tail. Adding the tails
        // also works when a chord steals many voices in the same frame.
        let old = self.voices.swap_remove(i);
        for (out, x) in self.tail.iter_mut().zip(old.last) {
            *out += x;
        }
    }
    fn trigger(&mut self, key: u8, velocity: f64) {
        let max = self.values[15].round() as usize;
        let previous_count = self.voices.len();
        if max == 1 && self.voices.len() == 1 && !self.voices[0].released {
            let voice = &mut self.voices[0];
            voice.key = key;
            voice.velocity = velocity;
            voice.sustained = false;
            return;
        }
        while self.voices.len() >= max {
            let Some((i, _)) = self
                .voices
                .iter()
                .enumerate()
                .min_by_key(|(_, v)| (!v.released, v.serial))
            else {
                return;
            };
            self.retire(i);
        }
        self.voices.push(Voice {
            key,
            velocity,
            fade_in: previous_count != self.voices.len(),
            serial: self.serial,
            pitch: f64::from(key),
            rng: 0xabcd321 ^ (u32::from(key) * 991) ^ (velocity * 127.) as u32,
            phase: [0., 0.31, 0.25, 0.81, 0.51, 0.21, 0.72, 0.65, 0., 0.],
            ..Default::default()
        });
    }
    fn event(&mut self, event: NoteEvent) {
        let key = event.key.min(127);
        match event.kind {
            NoteKind::Parameter { id, value } => {
                if let Some(i) = self
                    .controls
                    .knobs
                    .iter()
                    .position(|k| u32::from(k.param.id) == id)
                {
                    self.set(i, plain(self.controls.knobs[i].param, value))
                }
            }
            NoteKind::On { velocity } if velocity > 0. => {
                self.serial = self.serial.wrapping_add(1);
                self.keys[key as usize] = self.serial;
                self.trigger(key, f64::from(velocity.min(1.)));
            }
            NoteKind::Off | NoteKind::On { .. } => {
                self.keys[key as usize] = 0;
                for v in self
                    .voices
                    .iter_mut()
                    .filter(|v| v.key == key && !v.released)
                {
                    if self.values[15].round() == 1.
                        && let Some((i, _)) = self
                            .keys
                            .iter()
                            .enumerate()
                            .filter(|(_, n)| **n > 0)
                            .max_by_key(|(_, n)| **n)
                    {
                        v.key = i as u8;
                    } else {
                        v.sustained = self.pedal;
                        v.released = !self.pedal;
                    }
                }
            }
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.pedal = value >= 0.5;
                if !self.pedal {
                    for v in self.voices.iter_mut().filter(|v| v.sustained) {
                        v.released = true;
                    }
                }
            }
            NoteKind::Control {
                controller: 1,
                value,
            } => self.wheel = clean(f64::from(value)).clamp(0., 1.),
            NoteKind::PitchBend(v) => self.bend = clean(f64::from(v)).clamp(-1., 1.),
            NoteKind::Control {
                controller: 120, ..
            } => self.silence(),
            NoteKind::Control {
                controller: 123, ..
            } => {
                // All Notes Off leaves controllers alone.
                for key in 0..128 {
                    if self.keys[key as usize] != 0 {
                        self.event(NoteEvent {
                            key,
                            kind: NoteKind::Off,
                            ..event
                        });
                    }
                }
            }
            _ => {}
        }
    }
    fn tick(&mut self) -> Frame {
        self.glide();
        self.fresh = false;
        let mut out = self.tail;
        self.tail = self.tail.map(|x| clean(x * (1. - 1500. / self.rate)));
        if self.voices.is_empty() {
            return out;
        }
        let p = &self.values;
        let rate = self.rate;
        let patch = patch(p);
        let tuning = synth::tuning(p);
        for v in &mut self.voices {
            let (frame, modulation) = v.synth(p, &tuning, rate, self.bend, self.wheel);
            v.last = v.filtered(frame, &patch, rate, modulation);
            // Ease it in only when it replaces another voice.
            if v.fade_in {
                let mix = (v.age as f64 * 1000. / rate).min(1.);
                v.last = v.last.map(|x| x * mix);
                v.fade_in = mix < 1.;
            }
            v.age += 1;
            out[0] += v.last[0];
            out[1] += v.last[1];
        }
        self.voices.retain(|v| !v.done);
        out
    }
}

impl AudioProcessor for Player {
    fn silence(&mut self) {
        self.voices.clear();
        self.tail = [0.; 2];
        self.reset();
    }

    fn reset(&mut self) {
        for voice in &mut self.voices {
            voice.released = true;
            voice.sustained = false;
        }
        self.keys.fill(0);
        self.pedal = false;
        self.bend = 0.;
        self.wheel = 0.;
        self.fresh = true;
        self.active = 0;
        self.values = self.targets;
    }
    fn process(
        &mut self,
        _: &Transport,
        mut notes: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        for i in 0..self.controls.knobs.len() {
            if let Some(value) = self.controls.knobs[i].changed(&mut self.revisions[i]) {
                self.set(i, value);
            }
        }
        for i in 0..l.len() {
            while let Some((event, rest)) = notes.split_first()
                && event.offset as usize <= i
            {
                self.event(*event);
                notes = rest;
            }
            [l[i], r[i]] = self.tick().map(|x| clean(x).clamp(-1e6, 1e6) as f32);
        }
    }
}

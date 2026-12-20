//! In-process instruments. The callback only touches preallocated voices, immutable
//! sample memory and atomic knob mailboxes.
mod drums;
mod parameters;
mod sample;
mod synth;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_effects::{Kind, Parameter};
use moss_project_model::Zone;
pub use parameters::{Instrument, PADS};
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    time::Instant,
};

pub type Sample = (Zone, Arc<[f32]>);
type Frame = [f64; 2];

#[derive(Clone)]
pub struct Controls(Arc<[Knob]>);
struct Knob {
    param: &'static Parameter,
    bits: AtomicU64,
    revision: AtomicU64,
}

impl Controls {
    pub fn set(&self, id: u16, value: f64) {
        if let Some(k) = self.0.iter().find(|k| k.param.id == id) {
            k.bits.store(k.param.clamp(value).to_bits(), Relaxed);
            k.revision.fetch_add(1, Release);
        }
    }
}

pub fn create(
    kind: Instrument,
    rate: f64,
    values: &[(u16, f64)],
    samples: Vec<Sample>,
) -> (Box<dyn AudioProcessor>, Controls) {
    let player = Player::new(kind, rate, values, samples);
    let controls = player.controls.clone();
    (Box::new(player), controls)
}

/// A local player has no MIDI route and cannot steal a project voice.
pub fn preview(
    sample: Sample,
    values: &[(u16, f64)],
) -> (Box<dyn AudioProcessor>, Arc<AtomicBool>) {
    let mut player = Player::new(
        Instrument::Sampler,
        moss_project_model::SAMPLE_RATE,
        values,
        vec![sample],
    );
    let playing = Arc::new(AtomicBool::new(!player.samples.is_empty()));
    if let Some((z, _)) = player.samples.first() {
        player.trigger(z.root, 1., 0, 0);
        player.preview = Some(playing.clone());
    }
    (Box::new(player), playing)
}

impl Player {
    fn new(kind: Instrument, rate: f64, values: &[(u16, f64)], mut samples: Vec<Sample>) -> Self {
        let rate = if (8000.0..=384000.).contains(&rate) {
            rate
        } else {
            48000.
        };
        let mut v = [0.; 80];
        let knobs = kind
            .parameters()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                v[i] = values
                    .iter()
                    .rev()
                    .find(|k| k.0 == p.id)
                    .map_or(p.default, |k| p.clamp(k.1));
                Knob {
                    param: p,
                    bits: AtomicU64::new(v[i].to_bits()),
                    revision: AtomicU64::new(0),
                }
            })
            .collect();
        samples.retain(|(z, data)| z.valid() && z.end <= data.len() as u64 / 2);
        let controls = Controls(knobs);
        Self {
            preview: None,
            kind,
            rate,
            controls,
            revisions: [0; 80],
            values: v,
            targets: v,
            ramps: [0; 80],
            active: 0,
            voices: Vec::with_capacity(64),
            samples,
            kernel: if kind == Instrument::Sampler {
                sample::kernel()
            } else {
                Box::default()
            },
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

// Range reduction followed by fixed polynomials keeps oscillator phases independent
// of the OS math library. x in cycles.
fn sine(x: f64) -> f64 {
    let t = x - x.round();
    let a = std::f64::consts::TAU * (0.25 - (t.abs() - 0.25).abs()).copysign(t);
    let b = a * a;
    a * (1.
        + b * (-1. / 6.
            + b * (1. / 120.
                + b * (-1. / 5040.
                    + b * (1. / 362880. + b * (-1. / 39916800. + b / 6227020800.))))))
}
fn octaves(x: f64) -> f64 {
    let x = x.clamp(-90., 90.);
    let whole = x.round();
    let t = (x - whole) * std::f64::consts::LN_2;
    let power = f64::from_bits(((1023. + whole) as u64) << 52);
    power
        * (1.
            + t * (1.
                + t * (0.5
                    + t * (1. / 6.
                        + t * (1. / 24.
                            + t * (1. / 120. + t * (1. / 720. + t * (1. / 5040. + t / 40320.))))))))
}
fn db(x: f64) -> f64 {
    octaves(x * (std::f64::consts::LOG2_10 / 20.))
}
fn clean(v: f64) -> f64 {
    if v.abs() > 1e-25 && v.is_finite() {
        v
    } else {
        0.
    }
}
fn balance([l, r]: Frame, pan: f64) -> Frame {
    [l * (1. - pan.max(0.)), r * (1. + pan.min(0.))]
}

fn plain(p: &Parameter, value: f32) -> f64 {
    let t = f64::from(value).clamp(0., 1.);
    // Time and cutoff laws have midpoint ratios of 32 and 16 respectively.
    if let Kind::Range { min, mid, max, .. } = p.kind
        && mid != (min + max) * 0.5
    {
        let power = if p.id == 2001 { 8. } else { 10. };
        return p.clamp(min + (max - min) * (octaves(t * power) - 1.) / (octaves(power) - 1.));
    }
    p.from_unit(t)
}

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

#[test]
fn drawn_stages_follow_the_playing_envelope() {
    let mut env = Envelope::default();
    let p = [200., 200., 35., 200.];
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
struct Envelope {
    level: f64,
    peaked: bool,
    release: Option<f64>,
}
impl Envelope {
    fn tick(&mut self, p: &[f64], rate: f64, off: bool) -> f64 {
        let samples = |ms: f64| (ms * 0.001 * rate).max(1.);
        if off {
            let step = *self
                .release
                .get_or_insert_with(|| self.level / samples(p[3]));
            self.level = (self.level - step).max(0.);
        } else if !self.peaked {
            self.level = (self.level + 1. / samples(p[0])).min(1.);
            self.peaked = self.level >= 1.;
        } else {
            let sustain = p[2] * 0.01;
            self.level += (sustain - self.level) * (5. / samples(p[1])).min(1.);
        }
        self.level = clean(self.level);
        self.level
    }
}

#[derive(Default)]
struct Voice {
    key: u8,
    velocity: f64,
    serial: u64,
    age: u64,
    index: usize,
    group: u8,
    released: bool,
    sustained: bool,
    fade_in: bool,
    done: bool,
    rng: u32,
    phase: [f64; 10],
    pitch: f64,
    position: f64,
    amp: Envelope,
    filter_env: Envelope,
    state: [Frame; 2],
    last: Frame,
}
impl Voice {
    fn noise(&mut self) -> f64 {
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.rng as i32) / 2147483648.
    }
    fn filtered(&mut self, frame: Frame, p: &[f64], rate: f64, modulation: f64) -> Frame {
        let env = self.filter_env.tick(&p[10..14], rate, self.released);
        let amp = self.amp.tick(&p[6..10], rate, self.released);
        self.done |= self.released && amp == 0.;
        let gain = amp * db(p[14]) * (1. - (1. - self.velocity) * p[5] * 0.01);
        if p[0] == 3. {
            return frame.map(|x| x * gain);
        }
        let semi = (self.pitch - 60.) * p[4] * 0.01 + p[3] * env + modulation;
        let f = (p[1] * octaves(semi / 12.) / rate).clamp(0.0001, 0.46);
        // Trapezoidal state variable filter.
        let g = sine(f * 0.5) / sine(0.25 + f * 0.5);
        let damping = 1.65 - 0.0155 * p[2];
        let a = 1. / (1. + g * (damping + g));
        std::array::from_fn(|i| {
            let [s, t] = self.state[i];
            let band = (s + g * (frame[i] - t)) * a;
            let low = t + g * band;
            self.state[i] = [clean(2. * band - s), clean(2. * low - t)];
            gain * match p[0] as usize {
                0 => low,
                1 => band,
                _ => frame[i] - damping * band - low,
            }
        })
    }
}

struct Player {
    preview: Option<Arc<AtomicBool>>,
    kind: Instrument,
    rate: f64,
    controls: Controls,
    revisions: [u64; 80],
    values: [f64; 80],
    targets: [f64; 80],
    ramps: [u32; 80],
    active: u128,
    voices: Vec<Voice>,
    samples: Vec<Sample>,
    kernel: Box<[f64]>,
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
        // One Shot and Slice ignore note offs, but switching back to Classic
        // must not put a voice into a loop after its key has gone up.
        if self.kind == Instrument::Sampler && i == 16 && v == 0. && self.values[i] != 0. {
            for voice in &mut self.voices {
                if self.keys[voice.key as usize] != voice.serial {
                    voice.released = true;
                }
            }
        }
        self.targets[i] = v;
        if self.fresh || !matches!(self.controls.0[i].param.kind, Kind::Range { .. }) {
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
    fn trigger(&mut self, key: u8, velocity: f64, index: usize, group: u8) {
        let max = match self.kind {
            Instrument::Drums => 32,
            _ => self.values[15].round() as usize,
        };
        let previous_count = self.voices.len();
        if group != 0 {
            for i in (0..self.voices.len()).rev() {
                if self.voices[i].group == group {
                    self.retire(i)
                }
            }
        }
        if max == 1
            && self.kind == Instrument::Synth
            && self.voices.len() == 1
            && !self.voices[0].released
        {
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
        let mut v = Voice {
            key,
            velocity,
            index,
            group,
            fade_in: previous_count != self.voices.len(),
            serial: self.serial,
            pitch: f64::from(key),
            rng: 0xabcd321 ^ (u32::from(key) * 991) ^ (velocity * 127.) as u32,
            ..Default::default()
        };
        if self.kind == Instrument::Synth {
            v.phase = [0., 0.31, 0.25, 0.81, 0.51, 0.21, 0.72, 0.65, 0., 0.];
        }
        self.voices.push(v);
    }
    fn event(&mut self, event: NoteEvent) {
        let key = event.key.min(127);
        match event.kind {
            NoteKind::Parameter { id, value } => {
                if let Some(i) = self
                    .controls
                    .0
                    .iter()
                    .position(|k| u32::from(k.param.id) == id)
                {
                    self.set(i, plain(self.controls.0[i].param, value))
                }
            }
            NoteKind::On { velocity } if velocity > 0. => {
                self.serial = self.serial.wrapping_add(1);
                self.keys[key as usize] = self.serial;
                let velocity = f64::from(velocity.min(1.));
                match self.kind {
                    Instrument::Synth => self.trigger(key, velocity, 0, 0),
                    Instrument::Drums => {
                        if let Some(i) = Instrument::drum_pad(key) {
                            self.trigger(key, velocity, i, u8::from((4..=6).contains(&i)))
                        }
                    }
                    Instrument::Sampler => {
                        let vel = (velocity * 127.).round().max(1.) as u8;
                        for i in 0..self.samples.len() {
                            let z = self.samples[i].0;
                            if (z.keys.0..=z.keys.1).contains(&key)
                                && (z.velocities.0..=z.velocities.1).contains(&vel)
                            {
                                self.trigger(key, velocity, i, z.choke)
                            }
                        }
                    }
                }
            }
            NoteKind::Off | NoteKind::On { .. } => {
                self.keys[key as usize] = 0;
                if self.kind == Instrument::Drums
                    || (self.kind == Instrument::Sampler && self.values[16] != 0.)
                {
                    return;
                }
                for v in self
                    .voices
                    .iter_mut()
                    .filter(|v| v.key == key && !v.released)
                {
                    if self.kind == Instrument::Synth
                        && self.values[15].round() == 1.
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
                // All Notes Off leaves controllers and one-shots alone.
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
        for v in &mut self.voices {
            v.last = match self.kind {
                Instrument::Synth => v.synth(&self.values, self.rate, self.bend, self.wheel),
                Instrument::Drums => v.drum(&self.values, self.rate),
                Instrument::Sampler => v.sample(
                    &self.samples[v.index],
                    &self.kernel,
                    &self.values,
                    self.rate,
                    self.bend,
                ),
            };
            // A sample can begin at full scale. Ease it in only when it
            // replaces another voice, leaving ordinary slice attacks intact.
            if v.fade_in {
                let mix = (v.age as f64 * 1000. / self.rate).min(1.);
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
        if let Some(active) = &self.preview {
            active.store(false, Release);
        }
        self.voices.clear();
        self.tail = [0.; 2];
        self.reset();
    }

    fn reset(&mut self) {
        match self.kind {
            Instrument::Drums => {}
            Instrument::Sampler if self.values[16] != 0. => {
                // No envelope release in One Shot or Slice. Fade the cut.
                while !self.voices.is_empty() {
                    self.retire(0);
                }
            }
            _ => {
                for voice in &mut self.voices {
                    voice.released = true;
                    voice.sustained = false;
                }
            }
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
        for i in 0..self.controls.0.len() {
            let k = &self.controls.0[i];
            let rev = k.revision.load(Acquire);
            if rev != self.revisions[i] {
                self.revisions[i] = rev;
                self.set(i, f64::from_bits(k.bits.load(Relaxed)));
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
        if let Some(playing) = &self.preview
            && self.voices.is_empty()
        {
            playing.store(false, Release);
        }
    }
}

//! One note: two oscillators, the sub and the noise, through a filter and an envelope.

use super::{
    envelope::{Envelope, Stages},
    filter::Filter,
    lfo::{Lfo, Tempo},
    matrix::{ENV_1, Matrix},
    mover::Mover,
    noise::Noise,
    osc::{Aim, Oscillator, Room, UNISON, Warp},
    parameters::Values,
    shown::Passing,
    step::{FRAMES, Lane, Ramp, STEP},
    tables::{self, Table},
};
use crate::db;
use moss_sound_kit::octaves;

/// What all voices share in a step.
pub struct Sound {
    pub rate: f64,
    pub knobs: Values,
    /// Of both oscillators. A table that is not built yet leaves the one before in its place.
    pub tables: [&'static Table; 2],
    /// The basic shapes, for the sub.
    pub shapes: &'static Table,
    /// The wheel, from -1 to 1.
    pub bend: f64,
    /// The other wheel and the pressure, from 0 to 1.
    pub wheel: f64,
    pub pressure: f64,
    pub tempo: Tempo,
    pub lfos: [Lfo; 4],
    /// Where the free ones are at the end of the step.
    pub free: [u128; 4],
}

/// A key that goes down.
pub struct Start {
    /// Counts the keys that went down.
    pub pressed: u32,
    pub key: u8,
    pub velocity: f64,
    /// Where in the song, see [`super::Player::place`].
    pub place: u32,
    /// All that is random in this note comes from here.
    pub seed: u32,
    /// Its part of the room for echoes. No other voice has it.
    pub room: usize,
    /// The pitch that it glides away from.
    pub from: f64,
    /// How many frames there are before the next step.
    pub late: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Held,
    /// The key is up, but the pedal is down.
    Sustained,
    Released,
    /// Another one took its place.
    Replaced,
}

pub struct Voice {
    pub pressed: u32,
    pub place: u32,
    pub room: usize,
    pub mover: Mover,
    state: State,
    velocity: f64,
    /// In semitones, as the keys. It arrives at its key in so many frames.
    pub pitch: f64,
    gliding: u32,
    /// How many frames the next glide takes.
    glide: u32,
    /// How many frames have sounded since the last step, or since the glide began. A note can
    /// begin anywhere in a step, also at its first frame.
    sounded: u32,
    tones: [Tone; 2],
    sub: Oscillator,
    sub_level: Ramp,
    noise: Noise,
    noise_color: usize,
    noise_level: Ramp,
    filter: Filter,
    /// How much of Osc A, Osc B, the sub and the noise goes through the filter.
    through: [Ramp; 4],
    amp: Envelope,
    loudness: Ramp,
}

/// One of the two oscillators.
struct Tone {
    oscillator: Oscillator,
    unison: Unison,
    left: Ramp,
    right: Ramp,
}

impl Voice {
    /// It stands still until the next step, also when it begins in the middle of one.
    pub fn new(start: &Start, sound: &Sound, matrix: &mut Matrix) -> Self {
        let Start {
            key,
            velocity,
            seed,
            late,
            ..
        } = *start;
        let mover = Mover::new(key, velocity, seed, late, sound, matrix);
        let values = matrix.moved(&mover.sources(0., sound, matrix));
        // The first is that of the source Random.
        let mut draws = (1..).map(|n| draw(seed, n));
        let mut draw = || draws.next().unwrap();
        let noise = draw();
        let glide = glide_frames(values, sound.rate);
        let is_gliding = glide > 0 && start.from != f64::from(key);
        let pitch = if is_gliding {
            start.from
        } else {
            f64::from(key)
        };
        let unisons = [0, 1].map(|i| {
            let count = values.of(knob(i, 8)).round() as usize;
            Unison::new(count.clamp(1, UNISON), UnisonKnobs::new(values, i))
        });
        let aims = aims(values, sound, &unisons, pitch);
        let mut i = 0;
        let tones = unisons.map(|unison| {
            let phase = values.of(knob(i, 12)) / 360.;
            let random = values.of(knob(i, 13)) * 0.01;
            let phases = [0; UNISON].map(|_| cycles(phase + random * draw()));
            let [left, right] = sides(values, i).map(Ramp::still);
            let tone = Tone {
                oscillator: Oscillator::new(&phases[..unison.count], aims[i]),
                unison,
                left,
                right,
            };
            i += 1;
            tone
        });
        Self {
            pressed: start.pressed,
            place: start.place,
            room: start.room,
            mover,
            state: State::Held,
            velocity,
            pitch,
            gliding: if is_gliding { glide } else { 0 },
            glide,
            sounded: 0,
            tones,
            sub: Oscillator::new(&[0], sub_aim(values, sound, pitch)),
            sub_level: Ramp::still(level(values, 4160, 4163)),
            noise: Noise::new((noise * 4294967296.) as u32),
            noise_color: values.of(4171) as usize,
            noise_level: Ramp::still(level(values, 4170, 4172)),
            filter: Filter::new(values, above_c3(values, sound, pitch), sound.rate),
            through: through(values).map(Ramp::still),
            amp: Envelope::new(Stages::new(values, 4300, sound.rate)),
            loudness: Ramp::still(loudness(values, sound, velocity)),
        }
    }

    /// Before each further step.
    pub fn next(&mut self, sound: &Sound, matrix: &mut Matrix) {
        self.mover.go();
        // Env 1 runs from frame to frame, so its end of the step is still to come.
        let mut amp = self.amp;
        let amp = if matrix.uses(ENV_1) {
            amp.run(FRAMES as u32)
        } else {
            0.
        };
        let values = matrix.moved(&self.mover.sources(amp, sound, matrix));
        self.mover.follow(values, sound);
        self.glide = glide_frames(values, sound.rate);
        let key = f64::from(self.mover.key);
        if self.gliding > self.sounded {
            let way = f64::from(self.sounded) / f64::from(self.gliding);
            self.pitch += (key - self.pitch) * way;
            self.gliding -= self.sounded;
        } else {
            self.pitch = key;
            self.gliding = 0;
        }
        self.sounded = 0;
        for (i, tone) in self.tones.iter_mut().enumerate() {
            tone.unison.follow(UnisonKnobs::new(values, i));
            let [left, right] = sides(values, i);
            tone.left = tone.left.to(left);
            tone.right = tone.right.to(right);
        }
        let [a, b] = &self.tones;
        let aims = aims(values, sound, &[a, b].map(|tone| tone.unison), self.pitch);
        for (tone, aim) in self.tones.iter_mut().zip(aims) {
            if tone.is_heard() {
                // In 5 ms it is gone, and a new table or warp would cost as much as one more.
                let is_going = self.state == State::Replaced;
                let aim = if is_going { tone.oscillator.aim() } else { aim };
                tone.oscillator.next(aim);
            } else {
                tone.oscillator.tune(&aim);
            }
        }
        self.sub_level = self.sub_level.to(level(values, 4160, 4163));
        let aim = sub_aim(values, sound, self.pitch);
        if is_heard(self.sub_level) {
            self.sub.next(aim);
        } else {
            self.sub.tune(&aim);
        }
        self.noise_color = values.of(4171) as usize;
        self.noise_level = self.noise_level.to(level(values, 4170, 4172));
        (self.filter).next(values, above_c3(values, sound, self.pitch), sound.rate);
        for (ramp, to) in self.through.iter_mut().zip(through(values)) {
            *ramp = ramp.to(to);
        }
        self.amp.next(Stages::new(values, 4300, sound.rate));
        self.loudness = (self.loudness).to(loudness(values, sound, self.velocity));
    }

    /// Adds the next `n` samples of a step, of which `done` are over.
    pub fn render(
        &mut self,
        done: usize,
        n: usize,
        room: &mut Room,
        echoes: &mut [[f32; 2]],
        out: &mut [Lane; 2],
    ) {
        let [mut sum, mut filtered] = [[[0.; STEP]; 2]; 2];
        let is_off = self.filter.is_off();
        let mut add = |lanes: [Lane; 2], levels: [Ramp; 2], through: Ramp| {
            let through = if is_off { Ramp::still(0.) } else { through };
            for (side, (lane, level)) in lanes.iter().zip(levels).enumerate() {
                for s in 0..n {
                    let sample = lane[s] * level.at(done + s);
                    let through = through.at(done + s);
                    sum[side][s] += sample * (1. - through);
                    filtered[side][s] += sample * through;
                }
            }
        };
        let [through_a, through_b, through_sub, through_noise] = self.through;
        for (tone, through) in self.tones.iter_mut().zip([through_a, through_b]) {
            if tone.is_heard() {
                let [mut left, mut right] = [[0.; STEP]; 2];
                (tone.oscillator).render(done, n, room, &mut left, &mut right);
                add([left, right], [tone.left, tone.right], through);
            } else {
                tone.oscillator.pass(n);
            }
        }
        if is_heard(self.sub_level) {
            let [mut left, mut right] = [[0.; STEP]; 2];
            self.sub.render(done, n, room, &mut left, &mut right);
            add([left, right], [self.sub_level; 2], through_sub);
        } else {
            self.sub.pass(n);
        }
        if is_heard(self.noise_level) {
            let mut lane = [0.; STEP];
            for sample in &mut lane[..n] {
                *sample = self.noise.sample(self.noise_color);
            }
            add([lane; 2], [self.noise_level; 2], through_noise);
        }
        if !is_off {
            self.filter.run(done, n, &mut filtered, echoes);
            for (sum, filtered) in sum.iter_mut().zip(&filtered) {
                for s in 0..n {
                    sum[s] += filtered[s];
                }
            }
        }
        let [left, right] = out;
        let mut before = self.amp.level() as f32;
        for s in (0..n).step_by(2) {
            // The envelope has a level for each frame, and a frame has two samples.
            let after = self.amp.frame() as f32;
            for (s, amp) in [(s, (before + after) * 0.5), (s + 1, after)] {
                let amp = amp * self.loudness.at(done + s);
                left[s] += sum[0][s] * amp;
                right[s] += sum[1][s] * amp;
            }
            before = after;
        }
        self.sounded += n as u32 / 2;
    }

    pub fn is_over(&self) -> bool {
        self.amp.is_over()
    }

    /// Env 1, for a window.
    pub fn passing(&self) -> Passing {
        self.amp.passing()
    }

    pub fn is_held(&self) -> bool {
        self.state == State::Held
    }

    /// Whether its key or the pedal keeps it.
    pub fn is_kept(&self) -> bool {
        matches!(self.state, State::Held | State::Sustained)
    }

    pub fn is_replaced(&self) -> bool {
        self.state == State::Replaced
    }

    /// Goes on with another key, without a new start.
    pub fn go_to(&mut self, key: u8) {
        self.mover.key = key;
        self.state = State::Held;
        self.gliding = self.glide;
        self.sounded = 0;
    }

    /// Knobs have changed in the frame in which it may be let go or get another key. How long it
    /// falls or glides then counts at once, all else from the next step.
    pub fn hear(&mut self, sound: &Sound, matrix: &mut Matrix) {
        let values = matrix.moved(&self.mover.sources(self.amp.level(), sound, matrix));
        self.amp.hear(Stages::new(values, 4300, sound.rate));
        self.mover.hear(values, sound);
        self.glide = glide_frames(values, sound.rate);
    }

    pub fn key_up(&mut self, has_pedal: bool) {
        if self.state == State::Held {
            self.state = State::Sustained;
        }
        if !has_pedal {
            self.pedal_up();
        }
    }

    pub fn pedal_up(&mut self) {
        if self.state == State::Sustained {
            self.state = State::Released;
            self.amp.release();
            self.mover.release();
        }
    }

    /// Makes room for another voice: silent in 5 ms, which nobody hears as a click.
    pub fn replace(&mut self, rate: f64) {
        self.state = State::Replaced;
        self.amp.end((0.005 * rate).round());
    }
}

impl Tone {
    fn is_heard(&self) -> bool {
        is_heard(self.left) || is_heard(self.right)
    }
}

fn is_heard(level: Ramp) -> bool {
    level != Ramp::still(0.)
}

/// The id of a knob of Osc A or B, counted from its switch.
const fn knob(oscillator: usize, number: u16) -> u16 {
    4100 + 30 * oscillator as u16 + number
}

/// From 0 to 1: number `n` of the numbers that a note draws. Each computer draws the same.
pub fn draw(seed: u32, n: u32) -> f64 {
    f64::from(scatter(seed ^ scatter(n + 1))) / 4294967296.
}

/// Two numbers that differ in one bit become as different as any two.
pub fn scatter(mut x: u32) -> u32 {
    x = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
    x ^ (x >> 16)
}

fn cycles(phase: f64) -> u32 {
    (phase * 4294967296.) as u64 as u32
}

fn glide_frames(values: &Values, rate: f64) -> u32 {
    (values.of(4003) * 0.001 * rate).round() as u32
}

/// 1 at full velocity. The knob says how much of it a soft key loses. The whole sound has the
/// knob Level, so here is only what moves it in this voice.
fn loudness(values: &Values, sound: &Sound, velocity: f64) -> f32 {
    let level = db(values.of(4000) - sound.knobs.of(4000));
    ((1. - (1. - velocity) * values.of(4005) * 0.01) * level) as f32
}

/// How loud a Level in percent makes a sound: a square law, and 1 at 100 %.
pub fn level_gain(level: f64) -> f64 {
    let level = level * 0.01;
    level * level
}

/// Nothing while the switch is off.
fn level(values: &Values, switch: u16, level: u16) -> f32 {
    (values.of(switch) * level_gain(values.of(level))) as f32
}

/// How much of an oscillator goes to the left and to the right.
fn sides(values: &Values, i: usize) -> [f32; 2] {
    let level = level(values, knob(i, 0), knob(i, 15));
    let pan = values.of(knob(i, 14)) as f32 * 0.01;
    [level * (1. - pan.max(0.)), level * (1. + pan.min(0.))]
}

/// `pitch` in semitones, as the keys.
fn hertz(pitch: f64) -> f64 {
    440. * octaves((pitch - 69.) / 12.)
}

/// How far a phase goes in a sample at twice the rate. The filter takes away everything from
/// half of that rate on, so it does not have to go faster.
fn increment(hz: f64, rate: f64) -> u32 {
    (hz / (2. * rate) * 4294967296.).min(2147483648.) as u32
}

/// The four switches of the filter.
fn through(values: &Values) -> [f32; 4] {
    [4207, 4208, 4209, 4210].map(|id| values.of(id) as f32)
}

/// Of all that sounds, in semitones.
pub fn above_c3(values: &Values, sound: &Sound, pitch: f64) -> f64 {
    pitch + shift(values, sound) - 60.
}

/// What moves the pitch of a whole voice.
fn shift(values: &Values, sound: &Sound) -> f64 {
    values.of(4006) + sound.bend * values.of(4004)
}

fn aims(values: &Values, sound: &Sound, unisons: &[Unison; 2], pitch: f64) -> [Aim; 2] {
    let hz = [0, 1].map(|i| {
        let octave = values.of(knob(i, 5)).round();
        let semitone = values.of(knob(i, 6)).round();
        let own = 12. * octave + semitone + values.of(knob(i, 7)) * 0.01;
        hertz(pitch + shift(values, sound) + own)
    });
    let position = |i| (values.of(knob(i, 2)) * 0.01 * (tables::FRAMES - 1) as f64) as f32;
    [0, 1].map(|i| {
        let (unison, other) = (&unisons[i], 1 - i);
        let increments = |hz| unison.ratio.map(|ratio| increment(hz * ratio, sound.rate));
        let warp = Warp::ALL.get(values.of(knob(i, 3)) as usize);
        Aim {
            table: sound.tables[i],
            warp: *warp.unwrap_or(&Warp::Off),
            position: position(i),
            amount: values.of(knob(i, 4)) as f32 * 0.01,
            increment: increments(hz[i]),
            left: unison.left,
            right: unison.right,
            other_table: sound.tables[other],
            other_position: position(other),
            other_increment: increments(hz[other]),
        }
    })
}

fn sub_aim(values: &Values, sound: &Sound, pitch: f64) -> Aim {
    let own = 12. * values.of(4162).round();
    let hz = hertz(pitch + shift(values, sound) + own);
    // Sine, triangle, saw and square are the corners of the table.
    let position = values.known(4161) as f32 * ((tables::FRAMES - 1) / 3) as f32;
    let increment = [increment(hz, sound.rate); UNISON];
    Aim {
        table: sound.shapes,
        warp: Warp::Off,
        position,
        amount: 0.,
        increment,
        left: [1.; UNISON],
        right: [1.; UNISON],
        other_table: sound.shapes,
        other_position: position,
        other_increment: increment,
    }
}

/// The unison voices of an oscillator for the window, from the lowest to the highest: how many
/// cents above the note, and how loud on the left and on the right. The knobs are in their units.
pub fn unison(voices: usize, detune: f64, blend: f64, width: f64) -> Vec<(f64, [f32; 2])> {
    let count = voices.clamp(1, UNISON);
    let unison = Unison::new(
        count,
        UnisonKnobs {
            detune,
            blend: blend * 0.01,
            width: width * 0.01,
        },
    );
    let voice = |u: usize| {
        let cents = 1200. * unison.ratio[u].log2();
        (cents, [unison.left[u], unison.right[u]])
    };
    (0..count).map(voice).collect()
}

/// The unison voices of an oscillator: how much higher than the note, and how loud.
#[derive(Clone, Copy)]
struct Unison {
    count: usize,
    knobs: UnisonKnobs,
    ratio: [f64; UNISON],
    left: [f32; UNISON],
    right: [f32; UNISON],
}

#[derive(Clone, Copy, PartialEq)]
struct UnisonKnobs {
    /// Cents from the middle to the outermost voice.
    detune: f64,
    /// From 0 to 1.
    blend: f64,
    width: f64,
}

impl UnisonKnobs {
    fn new(values: &Values, i: usize) -> Self {
        Self {
            detune: values.of(knob(i, 9)),
            blend: values.of(knob(i, 10)) * 0.01,
            width: values.of(knob(i, 11)) * 0.01,
        }
    }
}

impl Unison {
    fn new(count: usize, knobs: UnisonKnobs) -> Self {
        let mut ratio = [1.; UNISON];
        let mut gains = [[0.; UNISON]; 2];
        let mut power = 0.;
        let last = count - 1;
        for u in 0..count {
            // From -1 for the lowest to 1 for the highest.
            let x = if last == 0 {
                0.
            } else {
                2. * u as f64 / last as f64 - 1.
            };
            // Closer together in the middle, so they do not beat in one rhythm.
            ratio[u] = octaves(x.abs().sqrt() * x * knobs.detune / 1200.);
            // One voice in the middle, or two. Blend turns the others down.
            let is_middle = (2 * u).abs_diff(last) <= 1;
            let gain = if is_middle { 1. } else { knobs.blend };
            power += gain * gain;
            // Neighbours go to different sides, and so do the two that are equally far out.
            let side = if u.min(last - u) % 2 == 0 { x } else { -x };
            let pan = side * knobs.width;
            gains[0][u] = gain * (1. - pan).sqrt();
            gains[1][u] = gain * (1. + pan).sqrt();
        }
        // They are never in phase for long, so their powers add up.
        let scale = 1. / power.sqrt();
        let [left, right] = gains.map(|side| side.map(|gain| (gain * scale) as f32));
        Self {
            count,
            knobs,
            ratio,
            left,
            right,
        }
    }

    fn follow(&mut self, knobs: UnisonKnobs) {
        if knobs != self.knobs {
            *self = Self::new(self.count, knobs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unison_is_as_loud_on_both_sides_and_with_any_number() {
        for count in 1..=UNISON {
            for (blend, width) in [(1., 1.), (0.3, 0.5), (0., 1.), (0., 0.)] {
                let knobs = UnisonKnobs {
                    detune: 20.,
                    blend,
                    width,
                };
                let unison = Unison::new(count, knobs);
                for side in [unison.left, unison.right] {
                    let power: f32 = side.iter().map(|x| x * x).sum();
                    assert!(
                        (power - 1.).abs() < 1e-5,
                        "{count} {blend} {width}: {power}"
                    );
                }
                // The outermost are 20 cents away, and in the middle nothing is.
                let cents = unison.ratio.map(|ratio| 1200. * ratio.log2());
                let sum: f64 = cents.iter().sum();
                assert!(sum.abs() < 1e-6);
                if count > 1 {
                    assert!((cents[count - 1] - 20.).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn draws_are_spread_evenly() {
        let mut places = [0; 10];
        for seed in 0..1000 {
            for n in 0..10 {
                places[(draw(seed, n) * 10.) as usize] += 1;
            }
        }
        assert!(places.iter().all(|n| (900..1100).contains(n)), "{places:?}");
    }
}

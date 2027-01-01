//! One hit on a pad.
//!
//! A step is made as a whole when its first frame is due, so neither the end of a block nor the
//! next hit changes it. Only the way out of a voice that has to go is counted by the frame.

use super::{
    body::{Body, BodyAim, Falling, Modes},
    chance::Chance,
    curve::{self, Drive, Push},
    filter::{Filters, Pass, Shape},
    lines::{Lines, LinesAim},
    noise::{HissAim, Noise},
    parameters::{Knobs, Of},
    sounds::Sound,
    step::{FRAMES, Lane, Line, decibels, knob_gain, sine},
    strike::Contact,
};
use moss_sound_kit::{log2, octaves};

/// What is softer than this at the output is over: -94 dB.
const SILENT: f32 = 2e-5;

/// How a knob gets to a new place without a click, in seconds.
const GLIDE: f64 = 0.005;

/// The knobs that act on what already sounds.
const MOVING: [Of; 11] = [
    Of::Tune,
    Of::Decay,
    Of::Tone,
    Of::Level,
    Of::Pan,
    Of::Body,
    Of::Noise,
    Of::NoiseDecay,
    Of::Drive,
    Of::Filter,
    Of::Room,
];

/// Where a knob is, as it moves: a level as a gain, because the first step up from silence would be
/// much too large in decibels.
fn place(knobs: &Knobs, pad: usize, of: Of) -> f64 {
    let value = knobs.pad(pad, of);
    match of {
        Of::Level | Of::Body | Of::Noise => knob_gain(value).into(),
        _ => value,
    }
}

/// The way of some knobs, in equal parts for each step.
#[derive(Clone, Copy)]
pub struct Glides<const N: usize> {
    now: [f64; N],
    target: [f64; N],
    left: [u32; N],
    /// Steps for the whole way.
    steps: u32,
}

impl<const N: usize> Glides<N> {
    pub fn new(at: [f64; N], rate: f64) -> Self {
        Self {
            now: at,
            target: at,
            left: [0; N],
            steps: ((GLIDE * rate / FRAMES as f64) as u32).max(1),
        }
    }

    pub fn go_to(&mut self, target: [f64; N]) {
        for (n, target) in target.into_iter().enumerate() {
            if self.target[n] != target {
                self.target[n] = target;
                self.left[n] = self.steps;
            }
        }
    }

    /// Whether anything has moved.
    pub fn next(&mut self) -> bool {
        let mut has_moved = false;
        for n in 0..N {
            if self.left[n] > 0 {
                self.now[n] += (self.target[n] - self.now[n]) / f64::from(self.left[n]);
                self.left[n] -= 1;
                if self.left[n] == 0 {
                    self.now[n] = self.target[n];
                }
                has_moved = true;
            }
        }
        has_moved
    }

    pub fn now(&self) -> [f64; N] {
        self.now
    }
}

/// How this hit differs from others.
struct Drift {
    pitch: f64,
    body: f64,
    noise: f64,
    decay: f64,
    /// In octaves.
    bright: f64,
}

/// Until the voice is gone: how loud it still is, and how much less in each frame.
#[derive(Clone, Copy)]
struct Fade {
    level: f32,
    step: f32,
}

#[expect(
    clippy::large_enum_variant,
    reason = "a hit begins on the audio thread, where nothing may be allocated"
)]
enum Ringing {
    Nothing,
    Modes(Modes),
    Falling(Falling),
}

/// The curve that belongs to a sound.
enum Inside {
    Nothing,
    Plain([f32; 2]),
    /// Has only one side.
    Hard(Drive<2>, Push),
}

enum Driven {
    Mono(Drive<2>),
    Stereo(Drive<4>),
}

/// The filter of a pad. Under 0 it lets through what is low, over 0 what is high. One does not
/// turn into the other: the first goes away before the second comes, which starts from nothing.
pub struct PadFilter {
    filters: Filters<2>,
    shape: Shape<2>,
    pass: Pass,
    /// Where the knob was when the shape was made.
    way: f64,
    /// How much of the filter one hears, and how much more or less of it in a step.
    wet: Line,
    step: f32,
    rate: f64,
}

impl PadFilter {
    pub const QUALITY: f64 = 0.8;

    fn new(knob: f64, rate: f64) -> Self {
        let mut filter = Self {
            filters: Filters::default(),
            shape: Shape::default(),
            pass: Pass::Low,
            way: 0.,
            wet: Line::default(),
            step: (FRAMES as f64 / (GLIDE * rate)).min(1.) as f32,
            rate,
        };
        let way = knob * 0.01;
        filter.set(way);
        filter.wet = Line::still(Self::share(way));
        filter
    }

    /// It comes with the first hundredths of the knob.
    pub fn share(way: f64) -> f32 {
        (way.abs() / 0.02).min(1.) as f32
    }

    /// What it lets through, and from where on, in Hertz.
    pub fn corner(way: f64) -> (Pass, f64) {
        if way < 0. {
            (Pass::Low, 18000. * octaves(log2(80. / 18000.) * -way))
        } else {
            (Pass::High, 20. * octaves(log2(300.) * way))
        }
    }

    fn set(&mut self, way: f64) {
        if way == 0. || way == self.way {
            return;
        }
        self.way = way;
        let (pass, hertz) = Self::corner(way);
        self.pass = pass;
        for side in 0..2 {
            (self.shape).set(side, pass, hertz, Self::QUALITY, self.rate);
        }
    }

    fn render(&mut self, knob: f64, left: &mut Lane, right: &mut Lane) {
        let way = knob * 0.01;
        let now = self.wet.end();
        if now == 0. {
            self.filters = Filters::default();
        }
        let stays = now == 0. || way == 0. || (way < 0.) == (self.pass == Pass::Low);
        let before = self.shape;
        if stays {
            self.set(way);
        }
        let has_moved = now > 0. && self.shape != before;
        let mut old = self.filters;
        let wanted = if stays { Self::share(way) } else { 0. };
        let step = (wanted - now).clamp(-self.step, self.step);
        self.wet = self.wet.then(now + step);
        if self.wet.is_still_at(0.) {
            return;
        }
        for i in 0..FRAMES {
            let wet = self.wet.at(i);
            let mut y = self.filters.next(&self.shape, [left[i], right[i]]);
            // A high pass jumps with its numbers, so the old ones go while the new ones come.
            if has_moved {
                let was = old.next(&before, [left[i], right[i]]);
                let share = i as f32 / FRAMES as f32;
                y = [0, 1].map(|side| was[side] + (y[side] - was[side]) * share);
            }
            left[i] += (y[0] - left[i]) * wet;
            right[i] += (y[1] - right[i]) * wet;
        }
        self.filters.settle();
    }
}

/// What everybody who strikes a pad has to say.
pub struct Hit<'a> {
    pub pad: usize,
    /// Counts up.
    pub number: u32,
    pub sound: &'static Sound,
    pub velocity: f64,
    pub chance: &'a Chance,
    pub rate: f64,
}

pub struct Voice {
    pub pad: usize,
    /// Pads of the same group end each other. 0 is none.
    pub group: u8,
    pub hit: u32,
    /// How much of it goes to the room, for the gate.
    pub sent: f32,
    pub sound: &'static Sound,
    rate: f64,
    velocity: f64,
    /// Vel Tone, from 0 to 1.
    touch: f64,
    /// What Vel Tone adds to the brightness, in octaves.
    softened: f64,
    drift: Drift,
    glides: Glides<{ MOVING.len() }>,
    /// Up to where the changes of the knobs are known.
    seen: u32,

    body: Ringing,
    noise: Option<Noise>,
    lines: Option<Lines>,
    strike: Option<Contact>,
    strike_gain: f32,
    /// Of the body, and of noise or metal.
    gains: [Line; 2],
    inside: Inside,
    /// Of this hit.
    loud: f32,
    /// Only one that is driven when it begins goes this way, which is 3.4 frames late.
    driven: Option<(Driven, Push)>,
    filter: PadFilter,
    /// Both sides, and what goes to the room.
    out: [Line; 3],
    /// How much louder something quiet gets on its way out of the pad.
    lift: f32,
    /// Frames of Attack.
    attack: u32,
    age: u32,

    /// Both sides and the room, and how much of that is gone.
    ready: [Lane; 3],
    at: usize,
    has_send: bool,
    fade: Option<Fade>,
    is_over: bool,
}

/// How loud a hit is with this Vel Range, before Drive: at velocity 0 as many decibels less as
/// `range` says, and evenly for the ear above that. The hardest has 1 for both.
pub fn velocity_gain(velocity: f64, range: f64) -> f64 {
    let least = octaves(-range / 40. * std::f64::consts::LOG2_10);
    (least + (1. - least) * velocity).powi(2)
}

/// By how many octaves noise and strike are brighter with this Vel Tone, from 0 to 100. The
/// hardest hit has 0, and all others less.
pub fn velocity_tone(velocity: f64, amount: f64) -> f64 {
    -2. * (amount * 0.01) * (1. - velocity)
}

fn frames(milliseconds: f64, rate: f64) -> u32 {
    (milliseconds * 0.001 * rate) as u32
}

impl Voice {
    pub fn new(hit: &Hit, knobs: &Knobs) -> Self {
        let Hit {
            pad,
            sound,
            velocity,
            chance,
            rate,
            ..
        } = *hit;
        let knob = |of| knobs.pad(pad, of);
        let touch = knob(Of::VelTone) * 0.01;
        let drift = Drift {
            pitch: octaves(sound.drifts / 1200. * chance.swing(0)),
            body: crate::db(0.8 * chance.swing(1)),
            noise: crate::db(1.5 * chance.swing(2)),
            decay: 1. + 0.05 * chance.swing(4),
            bright: 0.12 * chance.swing(5),
        };
        let attack = frames(knob(Of::Attack), rate);
        let waits = attack + frames(knob(Of::Hold), rate);
        let higher = |semitones: f64| {
            let depth = octaves((semitones + knob(Of::Sweep)) / 12.) - 1.;
            depth * (1. - 0.4 * touch * (1. - velocity))
        };
        let sweep_time = knob(Of::SweepTime) * 0.01;
        let body = match &sound.body {
            Body::None => Ringing::Nothing,
            Body::Skin(skin) => Ringing::Modes(Modes::new(
                skin,
                higher(skin.sweep.semitones),
                skin.sweep.time * sweep_time,
                waits,
                rate,
            )),
            Body::Tone(tone) => Ringing::Falling(Falling::new(
                tone,
                higher(tone.sweep.semitones),
                tone.sweep.time * sweep_time,
                waits,
                rate,
            )),
        };
        // On a single tone, Tone has nothing else to make brighter.
        let bright_strike = if matches!(sound.body, Body::Tone(_)) {
            6. * (knob(Of::Tone) / 50. - 1.)
        } else {
            0.
        };
        let strike_gain = knob_gain(knob(Of::Strike))
            * decibels(1.5 * chance.swing(3) + bright_strike)
            * octaves(4. * touch * log2(velocity)) as f32;
        let gain = velocity_gain(velocity, knob(Of::Velocity)) * crate::db(sound.level);
        let drive = knob(Of::Drive);
        let driven = (drive > 0.).then(|| {
            let curve = if sound.is_wide() {
                Driven::Stereo(Drive::default())
            } else {
                Driven::Mono(Drive::default())
            };
            (curve, Push::still(drive))
        });
        let room = (knob(Of::Room) * 0.01).powi(2);
        let mut voice = Self {
            pad,
            group: knob(Of::Choke) as u8,
            hit: hit.number,
            sent: (room * gain) as f32 * knob_gain(knob(Of::Level)),
            sound,
            rate,
            velocity,
            touch,
            softened: velocity_tone(velocity, knob(Of::VelTone)),
            drift,
            glides: Glides::new(MOVING.map(|of| place(knobs, pad, of)), rate),
            seen: knobs.changes(pad),
            body,
            noise: (sound.hiss.as_ref()).map(|hiss| Noise::new(hiss, chance, waits, rate)),
            lines: (sound.cymbal.as_ref())
                .and_then(|cymbal| Lines::new(cymbal, chance, waits, rate)),
            strike: (sound.is_struck()).then(|| Contact::new(&sound.strike, chance, rate)),
            strike_gain,
            gains: Default::default(),
            inside: Inside::Nothing,
            loud: gain as f32,
            driven,
            filter: PadFilter::new(knob(Of::Filter), rate),
            out: Default::default(),
            lift: 1.,
            attack,
            age: 0,
            ready: [[0.; FRAMES]; 3],
            at: FRAMES,
            has_send: false,
            fade: None,
            is_over: false,
        };
        voice.aim();
        if sound.drive != 0. {
            // A high sweep can make the drive fold even on a sound that usually starts low.
            voice.inside = if sound.is_hard || f64::from(voice.pitch()) > rate / 24. {
                Inside::Hard(Drive::default(), Push::still(sound.drive))
            } else {
                Inside::Plain(curve::ends(sound.drive))
            };
        }
        // The first step does not come from anywhere else.
        voice.gains = voice.gains.map(|line| Line::still(line.end()));
        voice.out = voice.out.map(|line| Line::still(line.end()));
        voice
    }

    /// Brings everything to where the knobs are.
    fn aim(&mut self) {
        let [
            tune,
            decay,
            tone,
            level,
            pan,
            body,
            noise,
            noise_decay,
            drive,
            _,
            room,
        ] = self.glides.now();
        let (rate, soft) = (self.rate, 1. - self.velocity);
        let tone = tone / 50. - 1.;
        let bright = 1.5 * tone + self.softened + self.drift.bright;
        let mut decay = decay * 0.01 * self.drift.decay;
        if self.sound.breathes {
            decay *= 1. - 0.75 * self.touch * soft;
        }
        let noise_decay = decay * noise_decay * 0.01;
        let pitch = octaves(tune / 12.) * self.drift.pitch;
        let aim = BodyAim {
            pitch,
            decay,
            tilt: 3. * tone,
            soft: 16. * self.touch * soft,
        };
        match &mut self.body {
            Ringing::Nothing => {}
            Ringing::Modes(modes) => modes.aim(&aim, rate),
            Ringing::Falling(falling) => falling.aim(&aim, rate),
        }
        if let Some(noise) = &mut self.noise {
            let aim = HissAim {
                up: bright,
                tune: tune / 12.,
                decay: noise_decay,
            };
            noise.aim(&aim, rate);
        }
        if let Some(lines) = &mut self.lines {
            let aim = LinesAim {
                pitch,
                decay: noise_decay,
                tilt: 6. * bright,
            };
            lines.aim(&aim, rate);
        }
        if let Some(strike) = &mut self.strike {
            strike.aim(bright, rate);
        }
        self.gains = [
            self.gains[0].then((body * self.drift.body * self.sound.body_gain) as f32),
            self.gains[1].then((noise * self.drift.noise) as f32),
        ];
        if let Some((_, push)) = &mut self.driven {
            *push = push.then(drive);
        }
        let level = level as f32;
        let pan = pan * 0.01;
        let room = (room * 0.01).powi(2) as f32;
        self.out = [
            self.out[0].then(level * (1. - pan.max(0.)) as f32),
            self.out[1].then(level * (1. + pan.min(0.)) as f32),
            self.out[2].then(level * room),
        ];
        // One that is turned down can be turned up again.
        let inside = curve::lift(self.sound.drive);
        let outside = if self.driven.is_some() {
            curve::lift(drive)
        } else {
            1.
        };
        self.lift = self.loud * (inside * outside) as f32 * level.max(1.);
    }

    /// For the hit that takes its place, or because its group is choked. The way is the same
    /// for all voices, so two that go together stay together.
    pub fn end(&mut self, seconds: f64) {
        let step = (1. / (seconds * self.rate)) as f32;
        let level = self.fade.map_or(1., |fade| fade.level);
        let step = self.fade.map_or(step, |fade| fade.step.max(step));
        self.fade = Some(Fade { level, step });
    }

    pub fn is_ending(&self) -> bool {
        self.fade.is_some()
    }

    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// How high the body is now, in Hertz. 0 is no pitch.
    pub fn pitch(&self) -> f32 {
        match &self.body {
            Ringing::Nothing => 0.,
            Ringing::Modes(modes) => modes.pitch(self.rate),
            Ringing::Falling(falling) => falling.pitch(self.rate),
        }
    }

    /// The highest sample of this step.
    pub fn level(&self) -> f32 {
        let [left, right, _] = &self.ready;
        let most = left
            .iter()
            .chain(right)
            .fold(0., |most: f32, x| most.max(x.abs()));
        most * self.fade.map_or(1., |fade| fade.level)
    }

    /// Whether anything of it goes to the room.
    pub fn has_send(&self) -> bool {
        self.has_send
    }

    /// Adds the next frames to both sides and to the room. `lift` is how much louder the kit
    /// makes something quiet.
    pub fn add(&mut self, knobs: &Knobs, lift: f32, mix: &mut [Lane; 3], frames: usize) {
        let mut done = 0;
        while done < frames && !self.is_over {
            if self.at == FRAMES {
                if self.is_silent(lift) {
                    self.is_over = true;
                    return;
                }
                self.step(knobs);
                self.at = 0;
            }
            let count = (FRAMES - self.at).min(frames - done);
            let mut fades = [1.; FRAMES];
            if let Some(fade) = &mut self.fade {
                for level in &mut fades[..count] {
                    *level = fade.level;
                    fade.level = (fade.level - fade.step).max(0.);
                }
                self.is_over = fade.level == 0.;
            }
            for (lane, ready) in mix.iter_mut().zip(&self.ready) {
                let ready = &ready[self.at..self.at + count];
                let lane = &mut lane[done..done + count];
                for ((out, x), fade) in lane.iter_mut().zip(ready).zip(&fades) {
                    *out += x * fade;
                }
            }
            self.at += count;
            done += count;
        }
    }

    /// Whether all layers have gone.
    fn is_silent(&mut self, lift: f32) -> bool {
        let least = SILENT / (self.lift * lift);
        let [body, noise] = [
            self.gains[0].most().max(self.sound.body_gain as f32),
            self.gains[1].most().max(1.),
        ];
        let is_heard = |most: f32, gain: f32| most * gain > least;
        let rings = match &self.body {
            Ringing::Nothing => false,
            Ringing::Modes(modes) => is_heard(modes.most(), body),
            Ringing::Falling(falling) => is_heard(falling.most(), body),
        };
        if !rings {
            self.body = Ringing::Nothing;
        }
        self.noise.take_if(|layer| !is_heard(layer.most(), noise));
        self.lines.take_if(|layer| !is_heard(layer.most(), noise));
        (self.strike).take_if(|strike| !is_heard(strike.most(), self.strike_gain));
        !rings && self.noise.is_none() && self.lines.is_none() && self.strike.is_none()
    }

    fn step(&mut self, knobs: &Knobs) {
        if self.seen != knobs.changes(self.pad) {
            self.seen = knobs.changes(self.pad);
            self.glides
                .go_to(MOVING.map(|of| place(knobs, self.pad, of)));
        }
        if self.glides.next() {
            self.aim();
        } else if self.age > 0 {
            // What moved in the step before has arrived.
            self.gains = self.gains.map(|line| Line::still(line.end()));
            self.out = self.out.map(|line| Line::still(line.end()));
            if let Some((_, push)) = &mut self.driven {
                *push = push.rest();
            }
        }
        let [mut body, mut middle, mut side] = [[0.; FRAMES]; 3];
        match &mut self.body {
            Ringing::Nothing => {}
            Ringing::Modes(modes) => modes.render(&mut body),
            Ringing::Falling(falling) => falling.render(&mut body),
        }
        for i in 0..FRAMES {
            middle[i] = body[i] * self.gains[0].at(i);
        }
        if let Some(noise) = &mut self.noise {
            noise.render(&body, self.gains[1], &mut middle, &mut side);
        }
        if let Some(lines) = &mut self.lines {
            lines.render(self.gains[1], &mut middle, &mut side);
        }
        if let Some(strike) = &mut self.strike {
            strike.render(self.strike_gain, &mut middle);
        }
        let is_wide = self.sound.is_wide();
        let [mut left, mut right] = [middle; 2];
        if is_wide {
            for i in 0..FRAMES {
                left[i] = middle[i] + side[i];
                right[i] = middle[i] - side[i];
            }
        }
        match &mut self.inside {
            Inside::Nothing => {}
            Inside::Plain(ends) => {
                curve::plain(&mut left, *ends);
                if is_wide {
                    curve::plain(&mut right, *ends);
                }
            }
            Inside::Hard(drive, push) => drive.mono(&mut left, push),
        }
        for (left, right) in left.iter_mut().zip(&mut right) {
            *left *= self.loud;
            *right *= self.loud;
        }
        match &mut self.driven {
            None => {}
            Some((Driven::Mono(drive), push)) => drive.mono(&mut left, push),
            Some((Driven::Stereo(drive), push)) => drive.stereo(&mut left, &mut right, push, 0),
        }
        let [.., filter, _] = self.glides.now();
        self.filter.render(filter, &mut left, &mut right);
        if !is_wide {
            right = left;
        }
        if self.age < self.attack {
            let way = 0.5 / self.attack as f32;
            for i in 0..FRAMES {
                let place = (self.age + i as u32).min(self.attack) as f32 * way;
                let level = 0.5 - 0.5 * sine(0.25 + place);
                left[i] *= level;
                right[i] *= level;
            }
        }
        self.has_send = !self.out[2].is_still_at(0.);
        let [l, r, send] = &mut self.ready;
        for i in 0..FRAMES {
            l[i] = left[i] * self.out[0].at(i);
            r[i] = right[i] * self.out[1].at(i);
            send[i] = 0.5 * (left[i] + right[i]) * self.out[2].at(i);
        }
        self.age = self.age.saturating_add(FRAMES as u32);
    }
}

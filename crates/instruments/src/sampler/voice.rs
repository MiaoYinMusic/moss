//! One zone that sounds: it reads its sample and shapes it.

use super::{
    banks::{Bank, bank},
    parameters::{Knobs, Smooth},
    read::{Follow, Reader, Take},
    tone::Tone,
};
use crate::{
    balance,
    clock::FRAMES,
    db,
    wave::{
        envelope::{Envelope, Stages},
        step::{Ramp, STEP},
    },
};
use moss_sound_kit::{octaves, sine};
use std::f64::consts::LOG2_E;

pub type Frames = [[f32; FRAMES]; 2];
/// The same at twice the rate.
pub type Twice = [[f32; STEP]; 2];

/// What all voices share in a step.
pub struct Patch {
    pub rate: f64,
    /// How much of its way a [`Smooth`] goes in a step.
    pub part: f64,
    pub knobs: Knobs,
    /// The wheel, in semitones.
    pub bend: f64,
    pub edges: Edges,
}

/// How a sound comes and goes without a click, frame by frame.
pub struct Edges {
    /// Half a cosine from 1 to 0, in 5 ms.
    pub out: Box<[f32]>,
    /// From 0 to 1 in half a millisecond, so that a hit stays a hit.
    into: Box<[f32]>,
}

impl Edges {
    pub fn new(rate: f64) -> Self {
        let edge = |seconds: f64, first: f64| {
            let frames = (seconds * rate).round();
            (0..frames as usize)
                .map(|i| (0.5 + 0.5 * sine(0.25 + (i as f64 + first) / frames * 0.5)) as f32)
                .collect::<Box<[f32]>>()
        };
        let mut into = edge(0.0005, 0.5);
        into.reverse();
        Self {
            out: edge(0.005, 0.),
            into,
        }
    }
}

/// A line of `f64` through a step, by frame.
#[derive(Clone, Copy, PartialEq)]
struct Line {
    from: f64,
    slope: f64,
}

impl Line {
    fn still(at: f64) -> Self {
        Self {
            from: at,
            slope: 0.,
        }
    }

    #[inline(always)]
    fn at(self, frame: usize) -> f64 {
        self.from + self.slope * frame as f64
    }

    fn to(self, target: f64) -> Self {
        let from = self.at(FRAMES);
        // On the same place it stays there to the last bit.
        if (target - from).abs() < 1e-12 * target {
            return Self::still(target);
        }
        Self {
            from,
            slope: (target - from) / FRAMES as f64,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Down,
    /// The key is up, but the pedal is down.
    Sustained,
    Up,
}

/// How a voice begins.
#[derive(Clone, Copy)]
enum Rise {
    /// After so many frames of [`Edges::into`].
    Edge(usize),
    /// It goes on elsewhere in its sample, while a copy of it goes away for so many frames.
    Over(usize),
    Done,
}

/// The envelope of the loudness. A release goes round its first corner, or a bass would click.
#[derive(Clone)]
struct Amp {
    envelope: Envelope,
    release: Option<Release>,
}

#[derive(Clone)]
struct Release {
    /// The level at which the key went up.
    held: f64,
    /// Falls from 1 to 0 in so many more frames.
    fall: Envelope,
    /// How many frames ago.
    age: usize,
}

impl Amp {
    fn new(stages: Stages) -> Self {
        Self {
            envelope: Envelope::new(stages),
            release: None,
        }
    }

    #[inline(always)]
    fn frame(&mut self, edges: &Edges) -> f64 {
        let Some(release) = &mut self.release else {
            return self.envelope.frame();
        };
        let fall = release.fall.frame();
        let edge = edges.out.get(release.age).copied().unwrap_or(0.);
        release.age += 1;
        release.held * (1. - (1. - f64::from(edge)) * (1. - fall))
    }

    fn end(&mut self, frames: f64) {
        let mut fall = Envelope::new(Stages {
            attack: 0.,
            hold: 0.,
            decay: 0.,
            sustain: 1.,
            release: 0.,
        });
        fall.frame();
        fall.end(frames);
        self.release = Some(Release {
            held: self.envelope.level(),
            fall,
            age: 0,
        });
    }

    fn is_over(&self, edges: &Edges) -> bool {
        let release = self.release.as_ref();
        release.is_some_and(|it| it.fall.is_over() && it.age >= edges.out.len())
    }
}

/// A key that goes down, for one of its zones.
pub struct Start {
    /// Counts the keys that went down.
    pub note: u32,
    pub key: u8,
    pub velocity: f64,
    /// Where the zone is among the others.
    pub take: usize,
    /// How many frames there are before the next step.
    pub late: u32,
}

#[derive(Clone)]
pub struct Voice {
    pub note: u32,
    pub key: u8,
    pub take: usize,
    /// Whether that is in the map before the last edit. Then it is going.
    pub is_old: bool,
    velocity: f64,
    state: Key,
    has_sounded: bool,
    reader: Reader,
    speed: Line,
    bank: &'static Bank,
    /// Those of the zone.
    zone_gain: Smooth,
    zone_pan: Smooth,
    gain: Ramp,
    amp: Amp,
    /// Without an attack.
    rises_at_once: bool,
    filter_envelope: Envelope,
    late: u32,
    loudness: Ramp,
    sides: [Ramp; 2],
    rise: Rise,
    /// How many frames of [`Edges::out`] are over, when something has ended the voice.
    out: Option<usize>,
    /// Filter and drive, and for how many frames it has them.
    tone: Option<(Tone, usize)>,
    /// The level of the frame before.
    before: f32,
    /// The frame before as it came out.
    last: [f32; 2],
}

/// Where everything goes in a step.
struct Aim {
    speed: f64,
    gain: f32,
    loudness: f32,
    sides: [f32; 2],
}

/// The knobs of an envelope with four stages. `id` is that of Attack.
fn stages(patch: &Patch, id: u16) -> Stages {
    let frames = |id| (patch.knobs.goal(id) * 0.001 * patch.rate).round();
    Stages {
        attack: frames(id),
        hold: 0.,
        decay: frames(id + 1),
        sustain: patch.knobs.now(id + 2) * 0.01,
        release: frames(id + 3),
    }
}

impl Voice {
    /// It stands still until the next step, also when it begins in the middle of one.
    pub fn new(start: &Start, take: &Take, patch: &Patch) -> Self {
        let Start {
            note,
            key,
            velocity,
            late,
            ..
        } = *start;
        let mut reader = Reader::new(0.);
        if patch.knobs.goal(2040) != 0. {
            reader.ignore_loop();
        }
        let mut voice = Self {
            note,
            key,
            take: start.take,
            is_old: false,
            velocity,
            state: Key::Down,
            has_sounded: false,
            reader,
            speed: Line::still(1.),
            bank: bank(1.),
            zone_gain: Smooth::at(db(take.sample.0.zone.gain_db)),
            zone_pan: Smooth::at(take.sample.0.zone.pan),
            gain: Ramp::default(),
            amp: Amp::new(stages(patch, 2006)),
            rises_at_once: stages(patch, 2006).attack == 0.,
            filter_envelope: Envelope::new(stages(patch, 2010)),
            late,
            loudness: Ramp::default(),
            sides: [Ramp::default(); 2],
            rise: match take.is_first(0.) {
                true => Rise::Done,
                false => Rise::Edge(0),
            },
            out: None,
            tone: None,
            before: 0.,
            last: [0.; 2],
        };
        let aim = voice.aim(take, patch);
        voice.speed = Line::still(aim.speed);
        voice.bank = bank(aim.speed);
        voice.gain = Ramp::still(aim.gain);
        voice.loudness = Ramp::still(aim.loudness);
        voice.sides = aim.sides.map(Ramp::still);
        if Tone::is_wanted(&patch.knobs) {
            let tone = Tone::new(&patch.knobs, voice.moved(patch), patch.rate);
            voice.tone = Some((tone, usize::MAX));
        }
        voice
    }

    fn aim(&self, take: &Take, patch: &Patch) -> Aim {
        let zone = &take.sample.0.zone;
        let semitones = f64::from(self.key) - f64::from(zone.root) + zone.cents * 0.01 + patch.bend;
        let soft = (1. - self.velocity) * patch.knobs.now(2005) * 0.01;
        Aim {
            speed: moss_project_model::SAMPLE_RATE / patch.rate * octaves(semitones / 12.),
            gain: self.zone_gain.now() as f32,
            loudness: (1. - soft) as f32,
            sides: balance([1.; 2], self.zone_pan.now()).map(|x| x as f32),
        }
    }

    /// How many semitones the filter is above its knob.
    fn moved(&self, patch: &Patch) -> f64 {
        (f64::from(self.key) - 60.) * patch.knobs.now(2004) * 0.01
            + self.filter_envelope.level() * patch.knobs.now(2003)
    }

    /// Before each further step.
    pub fn next(&mut self, take: &Take, patch: &Patch) {
        let frames = FRAMES as u32 + std::mem::take(&mut self.late);
        self.filter_envelope.next(stages(patch, 2010));
        self.filter_envelope.run(frames);
        if self.amp.release.is_none() {
            self.amp.envelope.next(stages(patch, 2006));
        }
        let zone = &take.sample.0.zone;
        self.zone_gain.go(db(zone.gain_db), patch.part);
        self.zone_pan.go(zone.pan, patch.part);
        let aim = self.aim(take, patch);
        self.speed = self.speed.to(aim.speed);
        self.bank = bank(aim.speed.max(self.speed.from));
        self.gain = self.gain.to(aim.gain);
        self.loudness = self.loudness.to(aim.loudness);
        for (ramp, to) in self.sides.iter_mut().zip(aim.sides) {
            *ramp = ramp.to(to);
        }
        let moved = self.moved(patch);
        match &mut self.tone {
            Some((tone, _)) => tone.next(&patch.knobs, moved, patch.rate),
            None if Tone::is_wanted(&patch.knobs) => {
                self.tone = Some((Tone::new(&patch.knobs, moved, patch.rate), 0));
            }
            None => {}
        }
    }

    /// Adds the next `n` frames of a step, of which `done` are over. A voice with a filter
    /// goes into `twice`, and one without into `plain`.
    pub fn render(
        &mut self,
        take: &Take,
        patch: &Patch,
        done: usize,
        n: usize,
        plain: &mut Frames,
        twice: &mut Twice,
    ) {
        let edges = &patch.edges;
        let is_whole = self.speed == Line::still(1.);
        let shorter = 1. / edges.out.len() as f32;
        let mut lanes: Frames = [[0.; FRAMES]; 2];
        let mut levels = [0.; FRAMES];
        for i in 0..n {
            if self.out.is_none() && self.reader.is_over(take) {
                self.out = Some(0);
            }
            let mut level = self.amp.frame(edges) as f32;
            if let Some(out) = &mut self.out {
                let Some(edge) = edges.out.get(*out) else {
                    break;
                };
                level *= edge;
                *out += 1;
            }
            self.rise = match self.rise {
                Rise::Edge(at) if at < edges.into.len() => {
                    level *= edges.into[at];
                    Rise::Edge(at + 1)
                }
                Rise::Over(at) if at < edges.out.len() => {
                    level *= 1. - edges.out[at];
                    Rise::Over(at + 1)
                }
                _ => Rise::Done,
            };
            levels[i] = level * self.loudness.at(2 * (done + i));
            let gain = self.gain.at(2 * (done + i));
            let frame = self.reader.sound(take, self.bank, is_whole);
            [lanes[0][i], lanes[1][i]] = frame.map(|x| x * gain);
            self.reader.end_fade(shorter);
            self.reader.go(take, self.speed.at(done + i));
        }
        self.has_sounded = true;
        self.last = [0.; 2];
        // A voice that gets its filter only now goes over to it.
        let age = self.tone.as_ref().map(|(_, age)| *age);
        let share = |i: usize| match age {
            Some(age) => (age.saturating_add(i) as f32 * shorter).min(1.),
            None => 0.,
        };
        if share(0) < 1. {
            for c in 0..2 {
                for i in 0..n {
                    let side = self.sides[c].at(2 * (done + i));
                    let x = lanes[c][i] * levels[i] * side * (1. - share(i));
                    plain[c][i] += x;
                    self.last[c] = x;
                }
            }
        }
        if let Some((tone, age)) = &mut self.tone {
            let shaped = tone.run(done, n, &lanes);
            for i in 0..n {
                // The level between two frames, and at the second.
                let before = if i == 0 { self.before } else { levels[i - 1] };
                for (h, level) in [(before + levels[i]) * 0.5, levels[i]]
                    .into_iter()
                    .enumerate()
                {
                    let s = 2 * i + h;
                    for c in 0..2 {
                        let side = self.sides[c].at(2 * done + s);
                        let x = shaped[c][s] * level * side * share(i);
                        twice[c][s] += x;
                        if s == 2 * n - 1 {
                            self.last[c] += x;
                        }
                    }
                }
            }
            *age = age.saturating_add(n);
        }
        self.before = levels[n - 1];
    }

    pub fn is_over(&self, patch: &Patch) -> bool {
        let is_gone = self.out.is_some_and(|out| out >= patch.edges.out.len());
        is_gone || self.amp.is_over(&patch.edges)
    }

    /// It has to go at once, and only its last frame is left to fade.
    pub fn leave(&self, tail: &mut [f32; 2]) {
        for (tail, last) in tail.iter_mut().zip(self.last) {
            *tail += last;
        }
    }

    /// Whether its key or the pedal keeps it.
    pub fn is_kept(&self) -> bool {
        self.state != Key::Up
    }

    /// Whether something else has ended it.
    pub fn is_going(&self) -> bool {
        self.out.is_some()
    }

    /// Whether it goes through a filter.
    pub fn has_tone(&self) -> bool {
        self.tone.is_some()
    }

    pub fn has_sounded(&self) -> bool {
        self.has_sounded
    }

    /// How long it has been going, for the choice of the one that has to go at once.
    pub fn gone(&self) -> usize {
        self.out.unwrap_or(0)
    }

    pub fn key_up(&mut self, has_pedal: bool, take: &Take, patch: &Patch) {
        if self.state == Key::Down {
            self.state = Key::Sustained;
        }
        if !has_pedal {
            self.pedal_up(take, patch);
        }
    }

    pub fn pedal_up(&mut self, take: &Take, patch: &Patch) {
        if self.state != Key::Sustained {
            return;
        }
        self.state = Key::Up;
        self.amp.end(stages(patch, 2006).release);
        self.filter_envelope.release();
        if !take.lap.is_some_and(|lap| lap.is_endless) {
            self.reader.leave(take);
        }
    }

    /// Ends it in 5 ms, which nobody hears as a click.
    pub fn end(&mut self) {
        self.out.get_or_insert(0);
    }

    /// After an edit. `new` is its zone in the new map, if it is still there. If the sound has
    /// to jump, this one goes and another one comes.
    pub fn follow(&mut self, old: &Take, new: Option<(usize, &Take)>) -> Option<Self> {
        let mut reader = self.reader;
        let new = new.filter(|_| !self.is_going());
        let follow = new.map(|(_, take)| reader.follow(old, take));
        let (Some((take, _)), Some(Follow::There | Follow::Elsewhere)) = (new, &follow) else {
            self.is_old = true;
            self.end();
            return None;
        };
        if let Some(Follow::There) = follow {
            (self.reader, self.take) = (reader, take);
            return None;
        }
        let other = Self {
            reader,
            take,
            rise: Rise::Over(0),
            ..self.clone()
        };
        self.is_old = true;
        self.end();
        Some(other)
    }

    /// Where a slice begins, the one before it may just end. Then the sound goes on in the
    /// file, and no edge is needed. If it is so, this one is heard instead of that one.
    pub fn takes_over(&mut self, take: &Take, old: &mut Self, old_take: &Take) -> bool {
        let is_new = old.out.is_none_or(|out| out <= 2);
        let is_as_fast = (self.speed.from - old.speed.from).abs() <= 1e-9 * self.speed.from;
        let meets = is_new
            && is_as_fast
            && self.rises_at_once
            && (self.reader).take_over(take, &old.reader, old_take);
        if meets {
            self.rise = Rise::Done;
            self.before = old.before;
            if self.tone.is_some() && old.tone.is_some() {
                self.tone = old.tone.take();
            }
        }
        meets
    }
}

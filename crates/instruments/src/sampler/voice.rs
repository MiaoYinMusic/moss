//! One zone that sounds: it reads its sample and shapes it.

use super::{
    banks::{Bank, bank},
    moves::{
        Amounts, CUTOFF, KEY, LFO_1, MOD_ENV, PAN, PITCH, PRESSURE, START, Sources, VELOCITY, WHEEL,
    },
    parameters::{Knobs, Smooth},
    read::{Follow, Reader, Take},
    shown::{Seen, Swing},
    tone::Tone,
    wear::{Held, Wear},
};
use crate::{
    balance,
    clock::FRAMES,
    db,
    wave::{
        Passing,
        envelope::{Envelope, Stages},
        lfo::{Lfo, Tempo},
        step::{Ramp, STEP},
        voice::draw,
    },
};
use moss_audio_engine::Transport;
use moss_sound_kit::{octaves, sine};
use std::f64::consts::LOG2_E;

#[cfg(test)]
thread_local! {
    pub(super) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub type Frames = [[f32; FRAMES]; 2];
/// The same at twice the rate.
pub type Twice = [[f32; STEP]; 2];

/// What all voices share in a step.
pub struct Patch {
    pub rate: f64,
    /// How much of its way a [`Smooth`] goes in a step.
    pub part: f64,
    pub knobs: Knobs,
    /// Whether one was turned since the last [`Patch::follow`].
    pub is_turned: bool,
    /// In semitones.
    pub bend: f64,
    /// Both from 0 to 1.
    pub wheel: f64,
    pub pressure: f64,
    pub amounts: Amounts,
    pub lfos: [Lfo; 2],
    pub tempo: Tempo,
    /// How far each LFO goes in a frame, and where it is at the end of the step if the song
    /// moves it.
    pub speeds: [u64; 2],
    pub free: [u128; 2],
    pub edges: Edges,
    pub wear: Wear,
}

impl Patch {
    /// After the knobs have moved.
    pub fn follow(&mut self) {
        self.is_turned = false;
        self.amounts.follow(&self.knobs);
        self.wear = Wear::new(&self.knobs);
        for (i, lfo) in self.lfos.iter_mut().enumerate() {
            let knob = |number| self.knobs.goal(2060 + 10 * i as u16 + number);
            lfo.shape = knob(0) as usize;
            lfo.note = (knob(2) != 0.).then_some(knob(3) as u32);
            lfo.mode = knob(4);
            let rate = self.knobs.now(2061 + 10 * i as u16) / self.rate;
            self.speeds[i] = lfo.speed(rate, &self.tempo);
        }
    }

    /// The song says where some LFOs are, so many frames behind the beginning of its block.
    pub fn keep_time(&mut self, transport: &Transport, frames: i64) {
        for (free, lfo) in self.free.iter_mut().zip(&self.lfos) {
            if let Some(place) = lfo.place(transport, &self.tempo, frames) {
                *free = place;
            }
        }
    }

    pub fn rises_at_once(&self) -> bool {
        frames(self, 2006) == 0.
    }

    fn reader_at_start(&self, take: &Take, sources: &Sources) -> Reader {
        let start = self.knobs.goal(2047) + sources.sum(START, &self.amounts);
        Reader::at_start(start, take, self.knobs.goal(2040) == 0.)
    }

    /// What an LFO says now, from -1 to 1.
    fn lfo(&self, i: usize, way: u128, seed: u32) -> f64 {
        let (_, phase, random) = self.lfo_place(i, way, seed);
        2. * self.lfos[i].value(phase, random) - 1.
    }

    fn lfo_place(&self, i: usize, way: u128, seed: u32) -> (u32, f64, f64) {
        let lfo = &self.lfos[i];
        // All voices hear the same free one.
        let (way, seed) = if lfo.is_free() {
            (self.free[i], 0)
        } else {
            (way, seed)
        };
        let (cycle, phase) = lfo.phase(way);
        // The first numbers are for the note itself.
        let random = draw(seed, cycle.wrapping_mul(4).wrapping_add(1000 + i as u32));
        (cycle, phase, random)
    }

    fn fade(&self, i: usize, age: u64) -> f64 {
        let frames = frames(self, 2065 + 10 * i as u16);
        if frames > 0. {
            (age as f64 / frames).min(1.)
        } else {
            1.
        }
    }

    fn speed(&self, take: &Take, sources: &Sources, pitch: Option<f64>, age: u64) -> f64 {
        let zone = &take.sample.0.zone;
        let pitch = pitch.map_or(0., |pitch| pitch - f64::from(zone.root));
        /// In Hertz.
        const VIBRATO: f64 = 5.5;
        let vibrato = match self.wheel {
            0. => 0.,
            wheel => wheel * self.knobs.now(2049) * 0.01 * sine(age as f64 * VIBRATO / self.rate),
        };
        let mut semitones = pitch + zone.cents * 0.01 + self.knobs.now(2044) + self.bend + vibrato;
        if self.amounts.is_any {
            semitones += sources.sum(PITCH, &self.amounts);
        }
        moss_project_model::SAMPLE_RATE / self.rate * octaves(semitones / 12.)
    }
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

/// Where an envelope of the Sampler is after a part of a stage from 0 to 1, for a picture.
/// `level` is Sustain, and in a release the level at which the key went up. That falls 5 ms
/// late at its beginning, which nobody sees.
pub fn stage_level(stage: moss_sound_kit::Stage, part: f64, level: f64) -> f64 {
    use moss_sound_kit::Stage;
    let rest = octaves(-5. * LOG2_E);
    let fall = (octaves(-5. * LOG2_E * part) - rest) / (1. - rest);
    match stage {
        Stage::Attack => part,
        Stage::Decay => level + (1. - level) * fall,
        Stage::Release => level * fall,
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

/// The way from one pitch to the next, a straight line in semitones.
#[derive(Clone, Copy)]
struct Glide {
    /// As a key, with what lies between two keys.
    pitch: f64,
    goal: f64,
    left: u32,
}

impl Glide {
    fn go(&mut self, frames: u32) {
        let part = f64::from(frames) / f64::from(self.left.max(1));
        self.pitch = if part >= 1. {
            self.goal
        } else {
            self.pitch + (self.goal - self.pitch) * part
        };
        self.left = self.left.saturating_sub(frames);
    }
}

/// How loud a note is with this Velocity, from 0 to 100, against the hardest one.
pub fn velocity_gain(velocity: f64, amount: f64) -> f64 {
    1. - (1. - velocity) * amount * 0.01
}

/// A key that goes down, for all of its zones.
#[derive(Clone, Copy)]
pub struct Note {
    /// Counts the keys that went down.
    pub number: u32,
    pub key: u8,
    pub velocity: f64,
    /// All that is left to chance in it comes from here.
    pub seed: u32,
    /// The pitch from which it glides.
    pub from: f64,
    /// How many frames there are before the next step.
    pub late: u32,
}

impl Note {
    fn glide(&self, patch: &Patch) -> Glide {
        let left = glide_frames(patch);
        let goal = f64::from(self.key);
        Glide {
            pitch: if left > 0 { self.from } else { goal },
            goal,
            left,
        }
    }

    fn height(&self) -> f64 {
        (f64::from(self.key) - 60.) / 60.
    }

    pub fn reader_and_speed(&self, take: &Take, patch: &Patch) -> (Reader, f64) {
        let lfos = [0, 1].map(|i| patch.lfo(i, 0, self.seed));
        let sources = sources(patch, lfos, 0., self.velocity, self.height(), 0, self.seed);
        let reader = patch.reader_at_start(take, &sources);
        let pitch = (patch.knobs.goal(2045) == 0.).then(|| self.glide(patch).pitch);
        (reader, patch.speed(take, &sources, pitch, 0))
    }
}

#[derive(Clone)]
pub struct Voice {
    pub note: u32,
    /// The one that is heard. In Mono and Legato a note can go to another key.
    pub key: u8,
    pub take: usize,
    /// Whether that is in the map before the last edit. Then it is going.
    pub is_old: bool,
    velocity: f64,
    /// Of its layer, where soft and hard ones meet.
    layer: f64,
    state: Key,
    /// Whether it listens when its key goes up.
    pub is_gated: bool,
    /// Every key plays the pitch of the file.
    is_fixed: bool,
    glide: Glide,
    /// In frames.
    age: u64,
    seed: u32,
    /// Where the key is around the middle of the keyboard, for what listens to it only at the
    /// beginning.
    height: f64,
    /// How far each LFO has gone since the beginning, and what it says from -1 to 1.
    ways: [u128; 2],
    lfos: [Smooth; 2],
    mod_envelope: Envelope,
    has_sounded: bool,
    reader: Reader,
    speed: Line,
    bank: &'static Bank,
    /// How much of the held values is heard, and the one that it holds now.
    share: Ramp,
    held: Option<Held>,
    /// That of the zone.
    zone_gain: Smooth,
    gain: Ramp,
    amp: Amp,
    filter_envelope: Envelope,
    late: u32,
    loudness: Ramp,
    /// How loud each side is. A pan that jumps over the middle goes round the corner there.
    pans: [Smooth; 2],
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
    sides: [f64; 2],
}

fn frames(patch: &Patch, id: u16) -> f64 {
    (patch.knobs.goal(id) * 0.001 * patch.rate).round()
}

fn glide_frames(patch: &Patch) -> u32 {
    frames(patch, 2042) as u32
}

/// The knobs of an envelope. `id` is that of Attack.
fn stages(patch: &Patch, id: u16) -> Stages {
    let frames = |id| frames(patch, id);
    Stages {
        attack: frames(id),
        hold: if id == 2006 { frames(2054) } else { 0. },
        decay: frames(id + 1),
        sustain: patch.knobs.now(id + 2) * 0.01,
        release: frames(id + 3),
    }
}

fn sources(
    patch: &Patch,
    lfos: [f64; 2],
    envelope: f64,
    velocity: f64,
    height: f64,
    age: u64,
    seed: u32,
) -> Sources {
    let mut values = [0.; _];
    values[LFO_1] = lfos[0];
    values[LFO_1 + 1] = lfos[1];
    values[MOD_ENV] = envelope;
    values[VELOCITY] = velocity - 1.;
    values[KEY] = height;
    values[WHEEL] = patch.wheel;
    values[PRESSURE] = patch.pressure;
    Sources {
        values,
        fades: [0, 1].map(|i| patch.fade(i, age)),
        seed,
    }
}

impl Voice {
    /// It stands still until the next step, also when it begins in the middle of one.
    /// `number` is where the zone is among the others, and `layer` is how loud it is there.
    pub fn new(note: &Note, number: usize, take: &Take, layer: f64, patch: &Patch) -> Self {
        #[cfg(test)]
        BUILT.set(BUILT.get() + 1);
        let knobs = &patch.knobs;
        let is_classic = knobs.goal(2040) == 0.;
        let mut voice = Self {
            note: note.number,
            key: note.key,
            take: number,
            is_old: false,
            velocity: note.velocity,
            layer,
            state: Key::Down,
            is_gated: is_classic || knobs.goal(2046) != 0.,
            is_fixed: knobs.goal(2045) != 0.,
            glide: note.glide(patch),
            age: 0,
            seed: note.seed,
            height: note.height(),
            ways: [0; 2],
            lfos: [0, 1].map(|i| Smooth::at(patch.lfo(i, 0, note.seed))),
            mod_envelope: Envelope::new(stages(patch, 2055)),
            has_sounded: false,
            reader: Reader::new(0., take, is_classic),
            speed: Line::still(1.),
            bank: bank(1.),
            share: Ramp::default(),
            held: None,
            zone_gain: Smooth::at(db(take.sample.0.zone.gain_db)),
            gain: Ramp::default(),
            amp: Amp::new(stages(patch, 2006)),
            filter_envelope: Envelope::new(stages(patch, 2010)),
            late: note.late,
            loudness: Ramp::default(),
            pans: Default::default(),
            sides: [Ramp::default(); 2],
            rise: Rise::Done,
            out: None,
            tone: None,
            before: 0.,
            last: [0.; 2],
        };
        let sources = voice.sources(patch);
        voice.reader = patch.reader_at_start(take, &sources);
        if !take.is_first(voice.reader.place(take)) {
            voice.rise = Rise::Edge(0);
        }
        let aim = voice.aim(take, patch, &sources);
        voice.speed = Line::still(aim.speed);
        voice.bank = bank(aim.speed.max(patch.wear.length()));
        voice.share = Ramp::still(patch.wear.share(aim.speed));
        voice.hold(take, patch);
        voice.gain = Ramp::still(aim.gain);
        voice.loudness = Ramp::still(aim.loudness);
        voice.pans = aim.sides.map(Smooth::at);
        voice.sides = aim.sides.map(|side| Ramp::still(side as f32));
        if Tone::is_wanted(&patch.knobs) {
            let up = voice.up(patch, &sources);
            let tone = Tone::new(patch, up, voice.zone_gain.now(), &take.losses);
            voice.tone = Some((tone, usize::MAX));
        }
        voice
    }

    fn sources(&self, patch: &Patch) -> Sources {
        sources(
            patch,
            self.lfos.map(|lfo| lfo.now()),
            self.mod_envelope.level(),
            self.velocity,
            self.height,
            self.age,
            self.seed,
        )
    }

    fn aim(&self, take: &Take, patch: &Patch, sources: &Sources) -> Aim {
        let zone = &take.sample.0.zone;
        let knobs = &patch.knobs;
        let pitch = (!self.is_fixed).then_some(self.glide.pitch);
        let mut loudness = self.layer * velocity_gain(self.velocity, knobs.now(2005));
        let mut pan = zone.pan;
        if patch.amounts.is_any {
            loudness *= db(sources.level(&patch.amounts));
            pan = (pan + sources.sum(PAN, &patch.amounts) * 0.01).clamp(-1., 1.);
        }
        Aim {
            speed: patch.speed(take, sources, pitch, self.age),
            gain: self.zone_gain.now() as f32,
            loudness: loudness as f32,
            sides: balance([1.; 2], pan),
        }
    }

    /// How many semitones the filter is above its knob.
    fn up(&self, patch: &Patch, sources: &Sources) -> f64 {
        sources.sum(CUTOFF, &patch.amounts)
            + (self.glide.pitch - 60.) * patch.knobs.now(2004) * 0.01
            + self.filter_envelope.level() * patch.knobs.now(2003)
    }

    /// Before each further step.
    pub fn next(&mut self, take: &Take, patch: &Patch) {
        let frames = FRAMES as u32 + std::mem::take(&mut self.late);
        self.age += u64::from(frames);
        self.glide.go(frames);
        for i in 0..2 {
            self.ways[i] += u128::from(patch.speeds[i]) * u128::from(frames);
            if patch.amounts.uses[i] {
                self.lfos[i].go(patch.lfo(i, self.ways[i], self.seed), patch.part);
            }
        }
        self.mod_envelope.next(stages(patch, 2055));
        self.mod_envelope.run(frames);
        self.filter_envelope.next(stages(patch, 2010));
        self.filter_envelope.run(frames);
        if self.amp.release.is_none() {
            self.amp.envelope.next(stages(patch, 2006));
        }
        let zone = &take.sample.0.zone;
        self.zone_gain.go(db(zone.gain_db), patch.part);
        let sources = self.sources(patch);
        let aim = self.aim(take, patch, &sources);
        self.speed = self.speed.to(aim.speed);
        self.bank = bank(aim.speed.max(self.speed.from).max(patch.wear.length()));
        let share = patch.wear.share(aim.speed);
        self.share = if (share - self.share.at(STEP)).abs() < 1e-6 {
            Ramp::still(share)
        } else {
            self.share.to(share)
        };
        self.hold(take, patch);
        self.gain = self.gain.to(aim.gain);
        self.loudness = self.loudness.to(aim.loudness);
        for (c, to) in aim.sides.into_iter().enumerate() {
            self.pans[c].go(to, patch.part);
            self.sides[c] = self.sides[c].to(self.pans[c].now() as f32);
        }
        let up = self.up(patch, &sources);
        match &mut self.tone {
            Some((tone, _)) => tone.next(patch, up, self.zone_gain.now(), &take.losses),
            None if Tone::is_wanted(&patch.knobs) => {
                let tone = Tone::new(patch, up, self.zone_gain.now(), &take.losses);
                self.tone = Some((tone, 0));
            }
            None => {}
        }
    }

    /// Whether it holds values depends on what is heard of them.
    fn hold(&mut self, take: &Take, patch: &Patch) {
        if self.share == Ramp::still(0.) {
            self.held = None;
        } else if self.held.is_none() {
            self.held = Some(Held::new(&self.reader, take, &patch.wear));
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
        let is_whole = self.speed == Line::still(1.) && patch.wear.length() == 1.;
        let is_only_held = self.share == Ramp::still(1.);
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
            let speed = self.speed.at(done + i);
            let mut frame = [0.; 2];
            if !is_only_held {
                frame = (patch.wear).round(self.reader.sound(take, self.bank, is_whole));
            }
            self.reader.end_fade(shorter);
            self.reader.go(take, speed);
            if let Some(held) = &mut self.held {
                let worn = held.frame(&self.reader, take, &patch.wear, speed);
                let share = self.share.at(2 * (done + i));
                frame = [0, 1].map(|c| frame[c] + (worn[c] - frame[c]) * share);
            }
            [lanes[0][i], lanes[1][i]] = frame.map(|x| x * gain);
        }
        self.has_sounded = true;
        self.last = [0.; 2];
        // A voice that gets its filter only now goes over to it, slowly at first, because the
        // filter begins with silence.
        let age = self.tone.as_ref().map(|(_, age)| *age);
        let share = |i: usize| match age {
            Some(age) => 1. - edges.out.get(age.saturating_add(i)).unwrap_or(&0.),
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
        // At twice the rate there is one more level between its last frame and silence.
        let is_silent = self.tone.is_none() || self.before == 0.;
        (is_gone || self.amp.is_over(&patch.edges)) && is_silent
    }

    /// It has to go at once, and only its last frame is left to fade.
    pub fn leave(&self, tail: &mut [f32; 2]) {
        for (tail, last) in tail.iter_mut().zip(self.last) {
            *tail += last;
        }
    }

    /// In Mono and Legato: another key takes it over.
    pub fn go_to(&mut self, key: u8, patch: &Patch) {
        self.key = key;
        self.state = Key::Down;
        self.glide.goal = key.into();
        self.glide.left = glide_frames(patch);
    }

    /// The pitch that it has just now, as a key.
    pub fn pitch(&self) -> f64 {
        self.glide.pitch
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

    /// For a window.
    pub fn seen(&self, take: &Take) -> Seen {
        Seen {
            zone: take.sample.0.id,
            key: self.key,
            frame: self.reader.frame(take),
            level: self.before,
        }
    }

    /// Its three envelopes and two LFOs, for a window.
    pub fn passing(&self, patch: &Patch) -> ([Passing; 3], [Swing; 2]) {
        let mut amp = self.amp.envelope.passing();
        if let Some(release) = &self.amp.release {
            let fall = release.fall.passing();
            amp = Passing {
                level: release.held as f32 * fall.level,
                ..fall
            };
        }
        let others = [&self.filter_envelope, &self.mod_envelope].map(Envelope::passing);
        let lfos = [0, 1].map(|i| {
            if !patch.amounts.uses[i] {
                return Swing::SILENT;
            }
            let (cycle, phase, random) = patch.lfo_place(i, self.ways[i], self.seed);
            let fade = patch.fade(i, self.age);
            // Keep the cycle number even when the fractional part rounds up.
            let end = (cycle & 1) as f32 + 1.;
            let way = if phase == 1. && patch.lfos[i].is_once() {
                1.
            } else {
                ((cycle & 1) as f32 + phase as f32).min(end - f32::EPSILON)
            };
            Swing {
                level: (self.lfos[i].now() * fade) as f32,
                way,
                fade: fade as f32,
                random: (2. * random - 1.) as f32,
            }
        });
        ([amp, others[0], others[1]], lfos)
    }

    pub fn has_sounded(&self) -> bool {
        self.has_sounded
    }

    /// How long it has been going, for the choice of the one that has to go at once.
    pub fn gone(&self) -> usize {
        self.out.unwrap_or(0)
    }

    pub fn is_held(&self) -> bool {
        self.state == Key::Down
    }

    pub fn key_up(&mut self, has_pedal: bool, take: &Take, patch: &Patch) {
        if !self.is_gated {
            return;
        }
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
        self.mod_envelope.release();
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

    /// Where a new voice can go on in the same file. Only ask for its start if the old one
    /// can pass it the sound.
    pub fn handoff(
        &self,
        take: &Take,
        new: &Take,
        start: impl FnOnce() -> (Reader, f64),
        level: (f64, f64),
    ) -> Option<Reader> {
        let ends = self.out.is_some();
        if !self.has_sounded
            || self.out.is_some_and(|out| out > 2)
            || !self.reader.can_pass_to(take, new, ends)
        {
            return None;
        }
        let (mut reader, speed) = start();
        let is_as_fast = (speed - self.speed.from).abs() <= 1e-9 * speed;
        let is_as_loud = level == (self.velocity, self.layer);
        (is_as_fast
            && (reader.take_over(new, &self.reader, take, ends)
                || is_as_loud && reader.closes_a_loop(new, &self.reader, take)))
        .then_some(reader)
    }

    /// Where a slice begins, the one before it may just end. Then the sound goes on in the
    /// file or in its loop, and no edge is needed. If it is so, this one is heard instead of
    /// that one.
    pub fn takes_over(&mut self, take: &Take, old: &mut Self, old_take: &Take) -> bool {
        let Some(reader) = old.handoff(
            old_take,
            take,
            || (self.reader, self.speed.from),
            (self.velocity, self.layer),
        ) else {
            return false;
        };
        self.reader = reader;
        self.rise = Rise::Done;
        self.before = old.before;
        if self.held.is_some() && old.held.is_some() {
            self.held = old.held;
        }
        if self.tone.is_some() && old.tone.is_some() {
            self.tone = old.tone.take();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_sound_kit::Stage;

    #[test]
    fn drawn_stages_follow_the_playing_envelope() {
        let mut envelope = Envelope::new(Stages {
            attack: 9600.,
            hold: 0.,
            decay: 9600.,
            sustain: 0.35,
            release: 9600.,
        });
        let stages = [
            (Stage::Attack, 0.),
            (Stage::Decay, 0.35),
            (Stage::Release, 0.35),
        ];
        for (stage, level) in stages {
            if let Stage::Release = stage {
                envelope.release();
            }
            for i in 1..=9600 {
                let drawn = stage_level(stage, f64::from(i) / 9600., level);
                let plays = envelope.frame();
                assert!((plays - drawn).abs() < 1e-9, "{i}: {plays}, {drawn}");
            }
        }
    }
}

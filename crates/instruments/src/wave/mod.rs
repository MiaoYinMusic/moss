//! The Wave Synth: two oscillators that read wave tables, and what moves them. It works at
//! twice the rate of the song, in steps of 32 frames that go on through the blocks.

mod effects;
pub(crate) mod envelope;
pub(crate) mod filter;
pub(crate) mod lfo;
mod matrix;
mod mover;
mod noise;
mod osc;
pub(crate) mod parameters;
mod picture;
pub mod preset;
mod shown;
pub(crate) mod step;
mod tables;
mod transform;
pub(crate) mod voice;

pub use envelope::envelope_level;
pub use filter::Response;
pub use lfo::{Points, lfo_value};
pub(crate) use parameters::{KNOBS, parameter};
pub use parameters::{Part, SOURCES, TARGETS, pair, pair_parameters, unpair};
pub use picture::{Wave, cycle, filtered, noise, table_picture, table_sketch};
pub(crate) use shown::Numbers;
pub use shown::{Passing, Stage, View};
pub use tables::CATEGORIES;
pub use voice::{level_gain, unison};

use crate::{Controls, db, plain};
use effects::Effects;
use filter::ECHOES;
use lfo::{Lfo, Tempo};
use matrix::Matrix;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Half, Manual, clean, sample_rate_or_default};
use mover::Mover;
use osc::Room;
use parameters::Values;
use shown::Shown;
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicU32,
            Ordering::{Acquire, Release},
        },
    },
    time::Instant,
};
use step::{FRAMES, Ramp, STEP};
pub(crate) use transform::transform;
use voice::{Sound, Start, Voice, above_c3, scatter};

/// The knobs that choose a table.
pub const TABLES: [u16; 2] = [4101, 4131];

/// Before a knob turns, but not on the audio thread: builds the table that it chooses.
pub fn prepare(id: u16, value: f64) {
    if TABLES.contains(&id) {
        tables::build(value as usize);
    }
}

/// Whether [`prepare`] has nothing to build for it.
pub fn is_prepared(id: u16, value: f64) -> bool {
    !TABLES.contains(&id) || tables::ready(value as usize).is_some()
}

/// What the player and those who turn its knobs both know.
#[derive(Default)]
pub(crate) struct Shared {
    /// Counts for each source the changes of its pairs. There are thousands, and most of the
    /// time none changes.
    pairs: [AtomicU32; SOURCES.len()],
    pub(crate) shown: Shown,
}

impl Shared {
    pub(crate) fn has_turned(&self, id: u16) {
        if let Some((source, ..)) = unpair(id) {
            self.pairs[source].fetch_add(1, Release);
        }
    }
}

pub(crate) fn create(rate: f64, values: &[(u16, f64)]) -> (Box<dyn AudioProcessor>, Controls) {
    let all = KNOBS.iter().chain(pair_parameters());
    let shared = Arc::<Shared>::default();
    let controls = Controls {
        knobs: all.map(|knob| Manual::new(knob, values)).collect(),
        wave: Some(shared.clone()),
        sampler: None,
        drums: None,
    };
    let knobs = Values(std::array::from_fn(|i| controls.knobs[i].get()));
    let shapes = tables::build(0).expect("the first table is always there");
    let mut matrix = Matrix::new(&knobs, &controls.knobs[KNOBS.len()..]);
    let sound = Sound {
        rate: sample_rate_or_default(rate),
        // One that only a newer Moss has sounds like the first.
        tables: TABLES.map(|id| tables::build(knobs.of(id) as usize).unwrap_or(shapes)),
        shapes,
        lfos: std::array::from_fn(|n| Lfo::new(n, &knobs)),
        knobs,
        bend: 0.,
        wheel: 0.,
        pressure: 0.,
        tempo: Tempo::default(),
        free: [0; 4],
    };
    let player = Player {
        controls: controls.clone(),
        revisions: [0; KNOBS.len()],
        shared,
        seen: [0; _],
        newest: nobody(&sound, &mut matrix),
        is_stale: true,
        matrix,
        sound,
        voices: Vec::with_capacity(ROOM),
        room: Box::default(),
        echoes: vec![[0.; 2]; ROOM * ECHOES].into(),
        halves: Default::default(),
        effects: Effects::new(sample_rate_or_default(rate)),
        level: None,
        done: STEP,
        keys: [0; 128],
        pressed: 0,
        started: 0,
        last: None,
        has_pedal: false,
        next: None,
        from: None,
        watched: 0,
    };
    (Box::new(player), controls)
}

/// What moves the effects before the first note.
fn nobody(sound: &Sound, matrix: &mut Matrix) -> Mover {
    let mut mover = Mover::new(60, 0., 0, 0, sound, matrix);
    mover.release();
    mover
}

/// Twice as many as can be held, because a voice that is replaced falls silent beside the new
/// one.
const ROOM: usize = 32;

/// The places in the menu Play Mode.
const POLY: f64 = 0.;
const LEGATO: f64 = 2.;

struct Player {
    controls: Controls,
    revisions: [u64; KNOBS.len()],
    shared: Arc<Shared>,
    /// Up to where the changes of pairs are known.
    seen: [u32; SOURCES.len()],
    matrix: Matrix,
    /// Whether a knob or a pair has changed since the matrix looked.
    is_stale: bool,
    /// Of the newest voice, or the last there was. It moves the effects.
    newest: Mover,
    sound: Sound,
    /// The newest is the last.
    voices: Vec<Voice>,
    room: Box<Room>,
    /// For the combs of all voices. Nothing touches the memory before one sounds.
    echoes: Box<[[f32; 2]]>,
    halves: [Half; 2],
    effects: Effects,
    /// Of the whole sound. `None` before the first step.
    level: Option<Ramp>,
    /// How much of the step is over, in samples at twice the rate.
    done: usize,
    /// When each key that is down was pressed, and 0 for the others.
    keys: [u32; 128],
    pressed: u32,
    /// How many notes began while the song stood still.
    started: u32,
    /// When the note that began last was pressed, and its pitch.
    last: Option<(u32, f64)>,
    has_pedal: bool,
    /// Where the song is in the next block if it does not jump, in frames. `None` while it
    /// stands still.
    next: Option<i64>,
    /// Where it began, or got the tempo that it has.
    from: Option<Transport>,
    /// For how many more frames a window wants to see something.
    watched: usize,
}

impl Player {
    /// A block tells the place of its first frame. In 1/64 beats, so that small differences
    /// between two computers do not matter. Each has 240 ticks, and a note that is halfway
    /// goes up. It begins in the frame in which it is due, so up to one frame early, and that
    /// is nearly a tick at 180 BPM. The tick before halfway goes down, so there is room for it.
    /// The odd digits keep all frames off the point where the rounding turns, at each usual rate
    /// and each tempo with one decimal.
    fn place(&self, transport: &Transport, offset: u32) -> u32 {
        let beats_per_frame = self.sound.tempo.beats_per_frame;
        let beats = transport.position_beats + f64::from(offset) * beats_per_frame;
        (beats * 64. + 0.504_123_457) as u32
    }

    fn knob(&self, id: u16) -> f64 {
        self.sound.knobs.of(id)
    }

    /// After knobs have changed, before somebody listens to them.
    fn follow(&mut self) {
        if std::mem::take(&mut self.is_stale) {
            self.matrix.follow(&self.sound.knobs);
            self.sound.lfos = std::array::from_fn(|n| Lfo::new(n, &self.sound.knobs));
        }
    }

    /// The same before the notes of a frame. They can end those that sound, or take them over.
    fn follow_now(&mut self) {
        if self.is_stale {
            self.follow();
            for voice in &mut self.voices {
                voice.hear(&self.sound, &mut self.matrix);
            }
            if self.voices.is_empty() {
                // The effects ask what they get, also if no voice has said it.
                let sources = self.newest.sources(0., &self.sound, &self.matrix);
                self.matrix.moved(&sources);
            }
        }
    }

    /// Whether the song begins to play here, or has jumped. Nobody says so when a bounce goes
    /// back to its start, after it has given plug-ins the time to get ready.
    fn is_elsewhere(&self, transport: &Transport) -> bool {
        // Each place is rounded to a frame.
        let is_there = |next: i64| next.abs_diff(transport.position_samples) <= 1;
        transport.playing && !self.next.is_some_and(is_there)
    }

    /// The engine rounds the place of the song for each block anew. From where it began, or got
    /// another tempo, it is counted here, so that blocks of every size agree.
    fn count(&mut self, transport: &Transport, is_elsewhere: bool) -> Transport {
        let mut here = *transport;
        if !here.playing {
            return here;
        }
        if let Some(next) = self.next.filter(|_| !is_elsewhere) {
            here.position_samples = next;
        }
        let from = match self.from {
            Some(from) if !is_elsewhere && from.bpm == here.bpm => from,
            _ => *self.from.insert(here),
        };
        let gone = (here.position_samples - from.position_samples) as f64;
        here.position_beats = from.position_beats + gone * here.bpm / (60. * self.sound.rate);
        here
    }

    /// When the song starts or jumps, the steps and the free LFOs go to where the song has them.
    /// Nothing that was played before counts, so an LFO in Hertz has come from the beginning of
    /// the song as fast as it is before a note. When the song stops, they go on.
    fn start(&mut self, transport: &Transport) {
        self.follow_now();
        self.sound.free = [0; 4];
        if !self.voices.iter().any(Voice::is_kept) {
            // The first note does not glide from a key that somebody has tried.
            self.last = None;
        }
        self.newest = nobody(&self.sound, &mut self.matrix);
        let gone = transport.position_samples.rem_euclid(FRAMES as i64);
        // What still sounds would jump with the steps. After silence all begins anew, so that a
        // knob does not glide from where it was before.
        let is_silent = self.voices.is_empty() && self.effects.is_silent();
        if is_silent {
            self.cut();
            self.level = None;
        }
        let at = if is_silent { -gone } else { self.left() };
        let samples = transport.position_samples + at;
        for (free, speed) in self.sound.free.iter_mut().zip(self.newest.speeds) {
            *free = (i128::from(samples) * i128::from(speed)) as u128;
        }
        self.keep_time(transport, at);
        if is_silent {
            self.done = STEP;
            if gone > 0 {
                // The song is in the middle of a step.
                self.step(transport, -gone);
                self.done = 2 * gone as usize;
            }
        }
    }

    /// Those with Sync are where the song says, so many frames behind the start of the block.
    fn keep_time(&mut self, transport: &Transport, frames: i64) {
        for (free, lfo) in self.sound.free.iter_mut().zip(&self.sound.lfos) {
            if let Some(place) = lfo.place(transport, &self.sound.tempo, frames) {
                *free = place;
            }
        }
    }

    /// How many frames of the step are to come.
    fn left(&self) -> i64 {
        (STEP - self.done) as i64 / 2
    }

    /// One begins at this frame of the block, or began before it.
    fn step(&mut self, transport: &Transport, at: i64) {
        self.follow();
        for (free, speed) in self.sound.free.iter_mut().zip(self.newest.speeds) {
            *free = free.wrapping_add(u128::from(speed) * FRAMES as u128);
        }
        self.keep_time(transport, at + FRAMES as i64);
        self.choose_tables();
        for voice in &mut self.voices {
            voice.next(&self.sound, &mut self.matrix);
        }
        if let Some(newest) = self.voices.last() {
            self.newest = newest.mover;
        } else {
            self.newest.go();
            let sources = self.newest.sources(0., &self.sound, &self.matrix);
            self.newest.follow(self.matrix.moved(&sources), &self.sound);
        }
        if let Some((pressed, pitch)) = &mut self.last
            && let Some(newest) = self.voices.last().filter(|voice| voice.pressed == *pressed)
        {
            *pitch = newest.pitch;
        }
        self.halves.iter_mut().for_each(Half::settle);
        self.effects.next(self.matrix.last(), transport, at);
        let level = db(self.knob(4000)) as f32;
        let before = self.level.unwrap_or(Ramp::still(level));
        self.level = Some(before.to(level));
    }

    fn choose_tables(&mut self) {
        for (table, id) in self.sound.tables.iter_mut().zip(TABLES) {
            // Until the main thread has built it, the old one goes on.
            if let Some(ready) = tables::ready(self.sound.knobs.of(id) as usize) {
                *table = ready;
            }
        }
    }

    fn event(&mut self, event: &NoteEvent, transport: &Transport) {
        let key = event.key.min(127);
        if !matches!(event.kind, NoteKind::Parameter { .. }) {
            self.follow_now();
        }
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                self.key_down(key, f64::from(velocity.min(1.)), transport, event.offset);
            }
            NoteKind::On { .. } | NoteKind::Off => self.key_up(key),
            NoteKind::Parameter { id, value } => {
                if let Ok(i) = KNOBS.binary_search_by_key(&id, |knob| knob.id.into()) {
                    self.sound.knobs.0[i] = plain(&KNOBS[i], value);
                }
                self.matrix.turn(id, value);
                self.is_stale = true;
            }
            NoteKind::PitchBend(bend) => self.sound.bend = clean(f64::from(bend)).clamp(-1., 1.),
            NoteKind::Pressure(value) => self.sound.pressure = from_0_to_1(value),
            NoteKind::Control {
                controller: 1,
                value,
            } => self.sound.wheel = from_0_to_1(value),
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.has_pedal = value >= 0.5;
                if !self.has_pedal {
                    self.voices.iter_mut().for_each(Voice::pedal_up);
                }
            }
            // All ends at once, or all keys go up. The pedal and the wheels stay.
            NoteKind::Control {
                controller: 120, ..
            } => {
                self.keys.fill(0);
                self.cut();
                if self.done < STEP {
                    // The next note does not wait for a step.
                    let at = i64::from(event.offset) - self.done as i64 / 2;
                    (self.effects).next(self.matrix.last(), transport, at);
                }
            }
            NoteKind::Control {
                controller: 123, ..
            } => {
                self.keys.fill(0);
                let has_pedal = self.has_pedal;
                self.voices.iter_mut().for_each(|v| v.key_up(has_pedal));
            }
            _ => {}
        }
    }

    fn key_down(&mut self, key: u8, velocity: f64, transport: &Transport, offset: u32) {
        self.pressed += 1;
        self.keys[usize::from(key)] = self.pressed;
        let mode = self.knob(4002);
        if mode == LEGATO
            && let Some(voice) = self.voices.iter_mut().rfind(|voice| voice.is_kept())
        {
            voice.go_to(key);
            return;
        }
        let most = if mode == POLY {
            self.knob(4001).round() as usize
        } else {
            1
        };
        self.make_room(most);
        let place = if transport.playing {
            self.place(transport, offset)
        } else {
            self.started += 1;
            self.started
        };
        let is_twin = |voice: &&Voice| voice.mover.key == key && voice.place == place;
        let twins = self.voices.iter().filter(is_twin).count() as u32;
        let is_free = |room: &usize| self.voices.iter().all(|voice| voice.room != *room);
        let start = Start {
            room: (0..ROOM).find(is_free).expect("there is room for one more"),
            pressed: self.pressed,
            key,
            velocity,
            place,
            seed: scatter(scatter(place) ^ (u32::from(key) << 8 | twins)),
            // A new start in Legato is one without an overlap, and that does not glide.
            from: (self.last)
                .filter(|_| mode != LEGATO)
                .map_or(f64::from(key), |(_, pitch)| pitch),
            late: self.left() as u32,
        };
        self.choose_tables();
        let voice = Voice::new(&start, &self.sound, &mut self.matrix);
        self.last = Some((self.pressed, voice.pitch));
        self.voices.push(voice);
    }

    /// For one more, when at most so many may play.
    fn make_room(&mut self, most: usize) {
        let rate = self.sound.rate;
        loop {
            let playing = || self.voices.iter().filter(|voice| !voice.is_replaced());
            if playing().count() < most {
                break;
            }
            // The oldest, but one that nobody holds first.
            let is_kept = playing().all(Voice::is_kept);
            let mut playing = self.voices.iter_mut().filter(|voice| !voice.is_replaced());
            let voice = playing.find(|voice| is_kept || !voice.is_kept());
            voice.expect("one of them plays").replace(rate);
        }
        if self.voices.len() == ROOM {
            // More than 16 new notes within 5 ms.
            let oldest = self.voices.iter().position(Voice::is_replaced);
            self.voices
                .remove(oldest.expect("at most half of them play"));
        }
    }

    fn key_up(&mut self, key: u8) {
        self.keys[usize::from(key)] = 0;
        let keys = self.keys.iter().enumerate();
        let newest = keys.max_by_key(|(_, pressed)| **pressed);
        let next = newest.filter(|(_, pressed)| **pressed > 0 && self.knob(4002) != POLY);
        let next = next.map(|(key, _)| key as u8);
        for voice in self.voices.iter_mut() {
            if voice.mover.key == key && voice.is_held() {
                // With a single voice, a key that is still down gets it back.
                match next {
                    Some(key) => voice.go_to(key),
                    None => voice.key_up(self.has_pedal),
                }
            }
        }
    }

    /// Nothing sounds any more.
    fn cut(&mut self) {
        self.voices.clear();
        self.halves = Default::default();
        self.effects.silence();
    }

    /// Behind a block of so many frames, if somebody looks.
    fn show(&mut self, frames: usize) {
        let shown = &self.shared.shown;
        if shown.is_asked() {
            self.watched = self.sound.rate as usize;
        }
        if self.watched == 0 {
            return;
        }
        self.watched = self.watched.saturating_sub(frames);
        if self.watched == 0 {
            shown.end();
            return;
        }
        let newest = self.voices.last();
        let amp = newest.map(Voice::passing);
        let up = |voice: &Voice| above_c3(self.matrix.last(), &self.sound, voice.pitch);
        let ([second, third], lfos, random) = self.newest.passing(&self.sound);
        let voices = self.voices.iter().filter(|voice| !voice.is_replaced());
        let keys = voices.clone().map(|voice| 1_u128 << voice.mover.key);
        shown.write(&View {
            moved: self.matrix.places(),
            envelopes: [amp.unwrap_or(SILENT), second, third],
            lfos,
            random,
            up: newest.map_or(0., up) as f32,
            voices: voices.count(),
            keys: keys.fold(0, |all, key| all | key),
        });
    }

    /// Fills these frames, which lie within one step.
    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let mut sum = [[0.; STEP]; 2];
        for voice in &mut self.voices {
            let echoes = &mut self.echoes[voice.room * ECHOES..][..ECHOES];
            voice.render(self.done, 2 * left.len(), &mut self.room, echoes, &mut sum);
        }
        self.voices.retain(|voice| !voice.is_over());
        let sides = [&mut *left, &mut *right].into_iter();
        for ((side, half), sum) in sides.zip(&mut self.halves).zip(&sum) {
            for (out, pair) in side.iter_mut().zip(sum.chunks(2)) {
                *out = half.down(pair[0], pair[1]);
            }
        }
        self.effects.run(self.done / 2, left, right);
        let level = self.level.unwrap_or_default();
        for (i, (left, right)) in left.iter_mut().zip(right).enumerate() {
            let level = level.at(self.done + 2 * i);
            *left *= level;
            *right *= level;
        }
    }
}

const SILENT: Passing = Passing {
    stage: Stage::Over,
    way: 1.,
    level: 0.,
};

fn from_0_to_1(value: f32) -> f64 {
    clean(f64::from(value)).clamp(0., 1.)
}

impl AudioProcessor for Player {
    fn has_pending_echo(&self) -> bool {
        self.effects.has_pending_echo()
    }

    fn silence(&mut self) {
        self.reset();
        self.cut();
        self.level = None;
        self.done = STEP;
        self.started = 0;
        self.sound.free = [0; 4];
        self.newest = nobody(&self.sound, &mut self.matrix);
        // While its slot is off, no block comes that would tell a window that nothing sounds.
        self.shared.shown.end();
    }

    fn reset(&mut self) {
        self.keys.fill(0);
        self.has_pedal = false;
        (self.sound.bend, self.sound.wheel, self.sound.pressure) = (0., 0., 0.);
        self.last = None;
        self.next = None;
        self.voices.iter_mut().for_each(|voice| voice.key_up(false));
    }

    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let (knobs, pairs) = self.controls.knobs.split_at(KNOBS.len());
        let knobs = knobs.iter().zip(&mut self.revisions);
        for ((knob, seen), value) in knobs.zip(&mut self.sound.knobs.0) {
            if let Some(turned) = knob.changed(seen) {
                *value = turned;
                self.is_stale = true;
            }
        }
        for (source, changes) in self.shared.pairs.iter().enumerate() {
            let changes = changes.load(Acquire);
            if changes != self.seen[source] {
                self.seen[source] = changes;
                self.matrix.read(source, pairs);
                self.is_stale = true;
            }
        }
        let is_elsewhere = self.is_elsewhere(transport);
        let transport = &self.count(transport, is_elsewhere);
        self.sound.tempo = Tempo::new(transport, self.sound.rate);
        let mut notes = notes;
        let mut at = 0;
        while at < left.len() {
            let now;
            (now, notes) = notes.split_at(notes.partition_point(|note| note.offset as usize <= at));
            // What a curve says counts for the notes of the same frame, and comes behind them.
            for is_knob in [true, false] {
                if !is_knob && at == 0 && is_elsewhere {
                    self.start(transport);
                }
                for event in now {
                    if matches!(event.kind, NoteKind::Parameter { .. }) == is_knob {
                        self.event(event, transport);
                    }
                }
            }
            if self.done == STEP {
                self.done = 0;
                self.step(transport, at as i64);
            }
            let next = (notes.first()).map_or(left.len(), |note| note.offset as usize);
            let frames = (next.min(left.len()) - at).min((STEP - self.done) / 2);
            let end = at + frames;
            self.render(&mut left[at..end], &mut right[at..end]);
            self.done += 2 * frames;
            at = end;
        }
        let next = transport.position_samples + left.len() as i64;
        self.next = transport.playing.then_some(next);
        self.show(left.len());
    }
}

//! The Wave Synth: two oscillators that read wave tables, and what moves them. It works at
//! twice the rate of the song, in steps of 32 frames that go on through the blocks.

mod effects;
mod envelope;
mod filter;
mod half;
mod lfo;
mod matrix;
mod noise;
mod osc;
mod parameters;
mod step;
mod tables;
mod transform;
mod voice;

pub use filter::filter_response;
pub use lfo::{Points, lfo_value};
pub(crate) use parameters::{KNOBS, parameter};
pub use parameters::{Part, SOURCES, TARGETS, pair, pair_parameters, unpair};

use crate::{Controls, db, plain};
use effects::Effects;
use filter::ECHOES;
use half::Half;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, clean, sample_rate_or_default};
use osc::Room;
use parameters::Values;
use std::time::Instant;
use step::{Ramp, STEP};
use voice::{Sound, Start, Voice, scatter};

/// The knobs that choose a table.
const TABLES: [u16; 2] = [4101, 4131];

/// Before a knob turns, on the main thread: builds the table that it chooses.
pub(crate) fn prepare(id: u16, value: f64) {
    if TABLES.contains(&id) {
        tables::build(value as usize);
    }
}

pub(crate) fn create(rate: f64, values: &[(u16, f64)]) -> (Box<dyn AudioProcessor>, Controls) {
    let controls = Controls(KNOBS.iter().map(|knob| Manual::new(knob, values)).collect());
    let knobs = Values(std::array::from_fn(|i| controls.0[i].get()));
    let shapes = tables::build(0).expect("the first table is always there");
    let player = Player {
        controls: controls.clone(),
        revisions: [0; KNOBS.len()],
        sound: Sound {
            rate: sample_rate_or_default(rate),
            // One that only a newer Moss has sounds like the first.
            tables: TABLES.map(|id| tables::build(knobs.of(id) as usize).unwrap_or(shapes)),
            shapes,
            knobs,
            bend: 0.,
        },
        voices: Vec::with_capacity(ROOM),
        room: Box::default(),
        echoes: vec![[0.; 2]; ROOM * ECHOES].into(),
        halves: Default::default(),
        effects: Effects,
        level: None,
        done: STEP,
        keys: [0; 128],
        pressed: 0,
        started: 0,
        last: None,
        has_pedal: false,
    };
    (Box::new(player), controls)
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
}

impl Player {
    /// A block tells the place of its first frame. In 1/64 beats, so that small differences
    /// between two computers do not matter. Each has 240 ticks, and a note that is halfway
    /// goes up. It begins in the frame in which it is due, so up to one frame early, and that
    /// is nearly a tick at 180 BPM. The tick before halfway goes down, so there is room for it.
    /// The odd digits keep all frames off the point where the rounding turns, at each usual rate
    /// and each tempo with one decimal.
    fn place(&self, transport: &Transport, offset: u32) -> u32 {
        let beats_per_frame = transport.bpm / (60. * self.sound.rate);
        let beats = transport.position_beats + f64::from(offset) * beats_per_frame;
        (beats * 64. + 0.504_123_457) as u32
    }

    fn knob(&self, id: u16) -> f64 {
        self.sound.knobs.of(id)
    }

    fn step(&mut self) {
        self.choose_tables();
        self.voices
            .iter_mut()
            .for_each(|voice| voice.next(&self.sound));
        if let Some((pressed, pitch)) = &mut self.last
            && let Some(newest) = self.voices.last().filter(|voice| voice.pressed == *pressed)
        {
            *pitch = newest.pitch;
        }
        self.halves.iter_mut().for_each(Half::settle);
        self.effects.next(&self.sound.knobs);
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
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                self.key_down(key, f64::from(velocity.min(1.)), transport, event.offset);
            }
            NoteKind::On { .. } | NoteKind::Off => self.key_up(key),
            NoteKind::Parameter { id, value } => {
                if let Ok(i) = KNOBS.binary_search_by_key(&id, |knob| knob.id.into()) {
                    self.sound.knobs.0[i] = plain(&KNOBS[i], value);
                }
            }
            NoteKind::PitchBend(bend) => self.sound.bend = clean(f64::from(bend)).clamp(-1., 1.),
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.has_pedal = value >= 0.5;
                if !self.has_pedal {
                    self.voices.iter_mut().for_each(Voice::pedal_up);
                }
            }
            NoteKind::Control {
                controller: 120, ..
            } => self.silence(),
            // All keys go up, but the pedal and the wheels stay.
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
        let is_twin = |voice: &&Voice| voice.key == key && voice.place == place;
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
        };
        self.choose_tables();
        let voice = Voice::new(&start, &self.sound);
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
            if voice.key == key && voice.is_held() {
                // With a single voice, a key that is still down gets it back.
                match next {
                    Some(key) => voice.go_to(key),
                    None => voice.key_up(self.has_pedal),
                }
            }
        }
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

impl AudioProcessor for Player {
    fn silence(&mut self) {
        self.reset();
        self.voices.clear();
        self.halves = Default::default();
        self.effects = Effects;
        self.level = None;
        self.done = STEP;
        self.started = 0;
    }

    fn reset(&mut self) {
        self.keys.fill(0);
        self.has_pedal = false;
        self.sound.bend = 0.;
        self.last = None;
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
        let knobs = self.controls.0.iter().zip(&mut self.revisions);
        for ((knob, seen), value) in knobs.zip(&mut self.sound.knobs.0) {
            if let Some(turned) = knob.changed(seen) {
                *value = turned;
            }
        }
        let mut notes = notes;
        let mut at = 0;
        while at < left.len() {
            let now;
            (now, notes) = notes.split_at(notes.partition_point(|note| note.offset as usize <= at));
            // What a curve says counts for the notes of the same frame, and comes behind them.
            for is_knob in [true, false] {
                for event in now {
                    if matches!(event.kind, NoteKind::Parameter { .. }) == is_knob {
                        self.event(event, transport);
                    }
                }
            }
            if self.done == STEP {
                self.done = 0;
                self.step();
            }
            let next = (notes.first()).map_or(left.len(), |note| note.offset as usize);
            let frames = (next.min(left.len()) - at).min((STEP - self.done) / 2);
            let end = at + frames;
            self.render(&mut left[at..end], &mut right[at..end]);
            self.done += 2 * frames;
            at = end;
        }
    }
}

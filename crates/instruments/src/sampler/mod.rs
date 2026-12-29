//! The Sampler: it plays zones of audio files. It works in steps of 32 frames that lie on the
//! song and go on through the blocks, so a block of any size gives the same sound.

mod banks;
mod map;
mod parameters;
mod read;
mod tone;
mod voice;

pub(crate) use map::Changes;
pub(crate) use parameters::KNOBS;
pub use read::{loop_gains, room_for_fade};

use crate::{
    Controls, Sample,
    clock::{Clock, FRAMES},
    plain,
    wave::{
        half::Half,
        step::{Ramp, settle},
    },
};
use map::Maps;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, clean, sample_rate_or_default};
use parameters::{Knobs, Smooth};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Release},
    },
    time::Instant,
};
use voice::{Edges, Frames, Patch, Start, Twice, Voice};

/// 64 can play. The others fade beside them after they were replaced.
const ROOM: usize = 80;

pub(crate) fn create(
    rate: f64,
    values: &[(u16, f64)],
    samples: Vec<Sample>,
) -> (Box<dyn AudioProcessor>, Controls) {
    let (maps, changes) = map::connect(samples);
    let mut player = Player::new(rate, values, maps);
    player.controls.sampler = Some(Arc::new(changes));
    let controls = player.controls.clone();
    (Box::new(player), controls)
}

/// Plays one zone at its own pitch. No track sends it notes, and it takes no voice of one.
pub fn preview(
    sample: Sample,
    values: &[(u16, f64)],
) -> (Box<dyn AudioProcessor>, Arc<AtomicBool>) {
    let (maps, _) = map::connect(vec![sample]);
    let mut player = Player::new(moss_project_model::SAMPLE_RATE, values, maps);
    let root = (player.maps.now.takes.first()).map(|take| take.sample.0.zone.root);
    let playing = Arc::new(AtomicBool::new(root.is_some()));
    if let Some(root) = root {
        player.done = 0;
        player.begin(root, 1., 0);
        player.preview = Some(playing.clone());
    }
    (Box::new(player), playing)
}

struct Player {
    preview: Option<Arc<AtomicBool>>,
    controls: Controls,
    revisions: [u64; KNOBS.len()],
    maps: Maps,
    patch: Patch,
    bend: Smooth,
    /// From -1 to 1.
    bend_goal: f64,
    voices: Vec<Voice>,
    halves: [Half; 2],
    /// Of the whole sound.
    level: Ramp,
    /// What is left of voices that had to go at once.
    tail: [f32; 2],
    /// How many frames of the step are over.
    done: usize,
    clock: Clock,
    /// When each key that is down was pressed, and 0 for the others.
    keys: [u32; 128],
    pressed: u32,
    has_pedal: bool,
}

impl Player {
    fn new(rate: f64, values: &[(u16, f64)], maps: Maps) -> Self {
        banks::build();
        let rate = sample_rate_or_default(rate);
        let controls = Controls {
            knobs: KNOBS.iter().map(|knob| Manual::new(knob, values)).collect(),
            wave: None,
            sampler: None,
        };
        let knobs = Knobs::new(|i| controls.knobs[i].get());
        Self {
            preview: None,
            controls,
            revisions: [0; _],
            maps,
            bend: Smooth::default(),
            bend_goal: 0.,
            voices: Vec::with_capacity(ROOM),
            halves: Default::default(),
            level: Ramp::still(knobs.goal(2014) as f32),
            tail: [0.; 2],
            done: FRAMES,
            clock: Clock::default(),
            keys: [0; 128],
            pressed: 0,
            has_pedal: false,
            patch: Patch {
                rate,
                part: Smooth::part(rate),
                knobs,
                bend: 0.,
                edges: Edges::new(rate),
            },
        }
    }

    fn turn(&mut self, i: usize, value: f64) {
        let had_note_offs = self.has_note_offs();
        self.patch.knobs.turn(i, value);
        if !had_note_offs && self.has_note_offs() {
            // One Shot and Slice do not listen to a key that goes up. But in Classic a voice
            // must not go round a loop after its key.
            for voice in &mut self.voices {
                if self.keys[usize::from(voice.key)] != voice.note {
                    voice.key_up(
                        self.has_pedal,
                        self.maps.take(voice.is_old, voice.take),
                        &self.patch,
                    );
                }
            }
        }
    }

    /// After an edit. Notes go on with what is still there.
    fn take_new_map(&mut self) {
        if !self.maps.take_new() {
            return;
        }
        let now = &self.maps.now.takes;
        for i in 0..self.voices.len() {
            let voice = &mut self.voices[i];
            let old = self.maps.take(true, voice.take);
            let new = now.iter().position(|take| take.goes_on_from(old));
            let Some(other) = voice.follow(old, new.map(|new| (new, &now[new]))) else {
                continue;
            };
            if self.voices.len() < ROOM {
                self.voices.push(other);
            } else {
                voice.leave(&mut self.tail);
                *voice = other;
            }
        }
    }

    /// Whether a key that goes up ends its notes.
    fn has_note_offs(&self) -> bool {
        self.patch.knobs.goal(2040) == 0.
    }

    fn is_silent(&self) -> bool {
        self.voices.is_empty() && self.halves.iter().all(|half| *half == Half::default())
    }

    /// Nobody hears anything, so everything can be where it is going at once.
    fn arrive(&mut self) {
        self.patch.knobs.arrive();
        self.bend = Smooth::at(self.bend_goal);
        self.patch.bend = 2. * self.bend_goal;
        self.level = Ramp::still(self.patch.knobs.goal(2014) as f32);
    }

    fn step(&mut self) {
        if self.is_silent() {
            self.arrive();
            return;
        }
        let part = self.patch.part;
        self.patch.knobs.go(part);
        self.bend.go(self.bend_goal, part);
        self.patch.bend = 2. * self.bend.now();
        for voice in &mut self.voices {
            voice.next(self.maps.take(voice.is_old, voice.take), &self.patch);
        }
        self.halves.iter_mut().for_each(Half::settle);
        self.level = self.level.to(self.patch.knobs.now(2014) as f32);
        settle(&mut self.tail);
    }

    /// When the song starts or jumps, the steps go to where the song has them. What still
    /// sounds would jump with them, so then they stay.
    fn start(&mut self, transport: &Transport) {
        if self.is_silent() {
            self.done = transport.position_samples.rem_euclid(FRAMES as i64) as usize;
            self.step();
        }
    }

    fn event(&mut self, event: &NoteEvent) {
        let key = event.key.min(127);
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                self.key_down(key, f64::from(velocity.min(1.)));
            }
            NoteKind::On { .. } | NoteKind::Off => self.key_up(key),
            NoteKind::Parameter { id, value } => {
                if let Ok(i) = KNOBS.binary_search_by_key(&id, |knob| knob.id.into()) {
                    self.turn(i, plain(&KNOBS[i], value));
                }
            }
            NoteKind::PitchBend(bend) => self.bend_goal = clean(f64::from(bend)).clamp(-1., 1.),
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.has_pedal = value >= 0.5;
                if !self.has_pedal {
                    for voice in &mut self.voices {
                        voice.pedal_up(self.maps.take(voice.is_old, voice.take), &self.patch);
                    }
                }
            }
            // All ends, or all keys go up. The pedal and the wheels stay.
            NoteKind::Control {
                controller: 120, ..
            } => {
                self.keys.fill(0);
                self.voices.iter_mut().for_each(Voice::end);
            }
            NoteKind::Control {
                controller: 123, ..
            } => self.all_keys_up(self.has_pedal),
            _ => {}
        }
    }

    fn key_down(&mut self, key: u8, velocity: f64) {
        self.pressed += 1;
        self.keys[usize::from(key)] = self.pressed;
        if self.is_silent() {
            self.arrive();
        }
        // Zones know the velocities of MIDI.
        let step = (velocity * 127.).round().max(1.) as u8;
        for i in 0..self.maps.now.takes.len() {
            let zone = &self.maps.now.takes[i].sample.0.zone;
            if (zone.keys.0..=zone.keys.1).contains(&key)
                && (zone.velocities.0..=zone.velocities.1).contains(&step)
            {
                self.begin(key, velocity, i);
            }
        }
    }

    /// A zone of the newest note begins to sound.
    fn begin(&mut self, key: u8, velocity: f64, take: usize) {
        let group = self.maps.now.takes[take].sample.0.zone.choke;
        if group != 0 {
            // The layers of one note spare each other.
            for voice in self.voices.iter_mut().filter(|it| it.note != self.pressed) {
                let of = self.maps.take(voice.is_old, voice.take);
                if of.sample.0.zone.choke == group {
                    voice.end();
                }
            }
        }
        self.make_room(self.patch.knobs.goal(2015).round() as usize);
        let start = Start {
            note: self.pressed,
            key,
            velocity,
            take,
            late: (FRAMES - self.done) as u32,
        };
        let new = &self.maps.now.takes[take];
        let mut voice = Voice::new(&start, new, &self.patch);
        let before = self.voices.iter_mut().position(|old| {
            old.note != voice.note
                && voice.takes_over(new, old, self.maps.take(old.is_old, old.take))
        });
        if let Some(before) = before {
            self.voices.remove(before);
        }
        self.voices.push(voice);
    }

    /// For one more, when at most so many may play.
    fn make_room(&mut self, most: usize) {
        loop {
            let playing = self.voices.iter().enumerate();
            let playing = playing.filter(|(_, voice)| !voice.is_going());
            if playing.clone().count() < most {
                break;
            }
            // The oldest, but one that nobody holds first.
            let first = playing.min_by_key(|(_, voice)| (voice.is_kept(), voice.note));
            let (i, _) = first.expect("one of them plays");
            if self.voices[i].has_sounded() {
                self.voices[i].end();
            } else {
                self.voices.remove(i);
            }
        }
        if self.voices.len() == ROOM {
            let going = self.voices.iter().enumerate();
            let (i, _) = (going.max_by_key(|(_, voice)| voice.gone())).expect("there are many");
            self.voices.remove(i).leave(&mut self.tail);
        }
    }

    fn key_up(&mut self, key: u8) {
        self.keys[usize::from(key)] = 0;
        if self.has_note_offs() {
            for voice in self.voices.iter_mut().filter(|voice| voice.key == key) {
                voice.key_up(
                    self.has_pedal,
                    self.maps.take(voice.is_old, voice.take),
                    &self.patch,
                );
            }
        }
    }

    fn all_keys_up(&mut self, has_pedal: bool) {
        self.keys.fill(0);
        if self.has_note_offs() {
            for voice in &mut self.voices {
                voice.key_up(
                    has_pedal,
                    self.maps.take(voice.is_old, voice.take),
                    &self.patch,
                );
            }
        }
    }

    /// Fills these frames, which lie within one step.
    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        if self.voices.is_empty() && self.tail == [0.; 2] && self.is_silent() {
            left.fill(0.);
            right.fill(0.);
            return;
        }
        let mut plain: Frames = [[0.; FRAMES]; 2];
        let mut twice: Twice = [[0.; _]; 2];
        let mut is_twice = self.halves.iter().any(|half| *half != Half::default());
        for voice in &mut self.voices {
            let take = self.maps.take(voice.is_old, voice.take);
            voice.render(take, &self.patch, self.done, n, &mut plain, &mut twice);
            is_twice |= voice.has_tone();
        }
        self.voices.retain(|voice| !voice.is_over(&self.patch));
        let shorter = (1. - 1500. / self.patch.rate) as f32;
        for (c, side) in [left, right].into_iter().enumerate() {
            let half = &mut self.halves[c];
            for (i, out) in side.iter_mut().enumerate() {
                let mut sum = plain[c][i] + self.tail[c];
                if is_twice {
                    sum += half.down(twice[c][2 * i], twice[c][2 * i + 1]);
                }
                self.tail[c] *= shorter;
                *out = sum * self.level.at(2 * (self.done + i));
            }
        }
    }
}

impl AudioProcessor for Player {
    /// The next block may come much later, so nothing fades.
    fn silence(&mut self) {
        self.reset();
        self.voices.clear();
        self.halves = Default::default();
        self.tail = [0.; 2];
        self.done = FRAMES;
        if let Some(playing) = &self.preview {
            playing.store(false, Release);
        }
    }

    fn reset(&mut self) {
        self.has_pedal = false;
        self.all_keys_up(false);
        if !self.has_note_offs() {
            self.voices.iter_mut().for_each(Voice::end);
        }
        self.bend_goal = 0.;
        self.clock.forget();
    }

    fn process(
        &mut self,
        transport: &Transport,
        mut notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        for i in 0..KNOBS.len() {
            if let Some(value) = self.controls.knobs[i].changed(&mut self.revisions[i]) {
                self.turn(i, value);
            }
        }
        self.take_new_map();
        let (transport, is_elsewhere) = self.clock.begin(transport, left.len(), self.patch.rate);
        let mut at = 0;
        while at < left.len() {
            let now;
            (now, notes) = notes.split_at(notes.partition_point(|note| note.offset as usize <= at));
            // What a curve says counts for the notes of the same frame, and comes behind them.
            for is_knob in [true, false] {
                if !is_knob && at == 0 && is_elsewhere {
                    self.start(&transport);
                }
                for event in now {
                    if matches!(event.kind, NoteKind::Parameter { .. }) == is_knob {
                        self.event(event);
                    }
                }
            }
            if self.done == FRAMES {
                self.done = 0;
                self.step();
            }
            let next = (notes.first()).map_or(left.len(), |note| note.offset as usize);
            let frames = (next.min(left.len()) - at).min(FRAMES - self.done);
            let end = at + frames;
            self.render(&mut left[at..end], &mut right[at..end]);
            self.done += frames;
            at = end;
        }
        if self.voices.iter().all(|voice| !voice.is_old) {
            self.maps.give_back();
        }
        if let Some(playing) = &self.preview
            && self.voices.is_empty()
        {
            playing.store(false, Release);
        }
    }
}

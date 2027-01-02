//! The Sampler: it plays zones of audio files. It works in steps of 32 frames that lie on the
//! song and go on through the blocks, so a block of any size gives the same sound.

mod banks;
mod find_loop;
mod losses;
mod map;
mod moves;
mod parameters;
mod picture;
mod presets;
mod read;
mod shown;
mod tone;
mod voice;
mod wear;

pub use crate::wave::lfo::note_rate;
pub use find_loop::{Loop, find_loop, steady_part};
pub(crate) use map::Changes;
pub use map::layer_gain;
/// For [`stage_level`].
pub use moss_sound_kit::Stage;
pub use moves::{level_from, source_range};
pub(crate) use parameters::KNOBS;
pub use picture::worn;
pub(crate) use presets::{good_for, knobs as preset_knobs, names as preset_names};
pub use read::{loop_gains, room_for_fade};
pub use shown::{Seen, Swing, View};
pub use tone::filter_response;
pub use voice::{stage_level, velocity_gain};

use crate::{
    Controls, Sample,
    clock::{Clock, FRAMES, place},
    plain,
    wave::{
        lfo::{Lfo, Points, Tempo},
        step::Ramp,
    },
};
use map::Maps;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_project_model::MOST_TURNS;
use moss_sound_kit::{Half, Manual, clean, sample_rate_or_default, scatter, settle};
use moves::Amounts;
use parameters::{Knobs, Smooth, Way};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Release},
    },
    time::Instant,
};
use voice::{Edges, Frames, Note, Patch, Twice, Voice};
use wear::Wear;

/// 64 can play. The others fade beside them after they were replaced.
const ROOM: usize = 80;

/// Plays samples in a Sampler and gives its parameter and voice readings.
pub fn create(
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
        let note = Note {
            number: 1,
            key: root,
            velocity: 1.,
            seed: 0,
            from: root.into(),
            late: FRAMES as u32,
        };
        player.begin(&note, 0, 1.);
        player.start_pending();
        player.preview = Some(playing.clone());
    }
    (Box::new(player), playing)
}

/// The places in the menu Play Mode.
const POLY: f64 = 0.;
const LEGATO: f64 = 2.;

/// A key that is down.
#[derive(Clone, Copy, Default)]
struct Press {
    /// Later ones are larger, and it is 0 for a key that is up.
    number: u32,
    velocity: f64,
}

struct Start {
    note: Note,
    take: usize,
    gain: f64,
}

struct Player {
    preview: Option<Arc<AtomicBool>>,
    controls: Controls,
    revisions: [u64; KNOBS.len()],
    maps: Maps,
    patch: Patch,
    /// From -1 to 1.
    bend: Way,
    /// Both from 0 to 1.
    wheel: Way,
    pressure: Way,
    voices: Vec<Voice>,
    /// The newest voices, still waiting for their first frame.
    pending: VecDeque<Start>,
    halves: [Half; 2],
    /// Of the whole sound.
    level: Ramp,
    /// What is left of voices that had to go at once.
    tail: [f32; 2],
    /// How many frames of the step are over.
    done: usize,
    /// Whether nothing is on its way while nobody hears it.
    is_settled: bool,
    /// For so many more frames a window sees what it plays.
    watched: usize,
    clock: Clock,
    /// Where the newest event is in the song, as [`place`]. While the song stands it counts.
    place: u32,
    keys: [Press; 128],
    play_mode: f64,
    /// How many notes there were.
    notes: u32,
    /// The newest of them and where its pitch is, as a key. The next one glides from there.
    last: Option<(u32, f64)>,
    turns: Turns,
    has_pedal: bool,
}

/// Which recording has played last on a key, and which before it, for zones with so many. All
/// zones of a key with the same number of them go together.
struct Turns(Box<[[[u8; 2]; MOST_TURNS + 1]; 128]>);

impl Turns {
    const NONE: u8 = u8::MAX;

    /// Where the song starts or jumps, so that it always sounds the same from there.
    fn forget(&mut self) {
        self.0.fill([[Self::NONE; 2]; _]);
    }

    /// Left to chance, but none comes twice, and of two none three times.
    fn next(&mut self, key: u8, count: u8, seed: u32) -> u8 {
        let past = &mut self.0[usize::from(key)][usize::from(count)];
        let mut turn = (scatter(seed) % u32::from(count)) as u8;
        let is_worn = turn == past[0] && (count > 2 || turn == past[1]);
        if is_worn {
            turn = (turn + 1) % count;
        }
        *past = [turn, past[0]];
        turn
    }
}

impl Player {
    fn new(rate: f64, values: &[(u16, f64)], maps: Maps) -> Self {
        banks::build();
        let rate = sample_rate_or_default(rate);
        let controls = Controls {
            knobs: KNOBS.iter().map(|knob| Manual::new(knob, values)).collect(),
            wave: None,
            sampler: None,
            drums: None,
        };
        let knobs = Knobs::new(|i| controls.knobs[i].get());
        let wear = Wear::new(&knobs);
        Self {
            preview: None,
            controls,
            revisions: [0; _],
            maps,
            bend: Way::default(),
            wheel: Way::default(),
            pressure: Way::default(),
            voices: Vec::with_capacity(ROOM),
            pending: VecDeque::with_capacity(ROOM),
            halves: Default::default(),
            level: Ramp::still(knobs.goal(2014) as f32),
            tail: [0.; 2],
            done: FRAMES,
            is_settled: false,
            watched: 0,
            clock: Clock::default(),
            place: 0,
            keys: [Press::default(); 128],
            play_mode: POLY,
            notes: 0,
            last: None,
            turns: Turns(Box::new([[[Turns::NONE; 2]; _]; _])),
            has_pedal: false,
            patch: Patch {
                rate,
                part: Smooth::part(rate),
                knobs,
                is_turned: false,
                bend: 0.,
                wheel: 0.,
                pressure: 0.,
                amounts: Amounts::default(),
                lfos: std::array::from_fn(|_| Lfo {
                    shape: 0,
                    mode: 0.,
                    note: None,
                    points: Points::default(),
                }),
                tempo: Tempo::default(),
                speeds: [0; 2],
                free: [0; 2],
                edges: Edges::new(rate),
                wear,
            },
        }
    }

    /// After an edit. Notes go on with what is still there.
    fn take_new_map(&mut self) {
        if !self.maps.take_new() {
            return;
        }
        let now = &self.maps.now.takes;
        for i in 0..self.voices.len() {
            let has_room = self.voices.len() < ROOM;
            let voice = &mut self.voices[i];
            let old = self.maps.take(true, voice.take);
            let new = now
                .binary_search_by_key(&old.sample.0.id, |take| take.sample.0.id)
                .ok()
                .map(|i| (i, &now[i]))
                .filter(|(_, take)| take.goes_on_from(old));
            let Some(other) = voice.follow(old, new) else {
                continue;
            };
            if has_room {
                self.voices.push(other);
            } else {
                voice.leave(&mut self.tail);
                *voice = other;
            }
        }
    }

    fn is_silent(&self) -> bool {
        self.voices.is_empty()
            && self.pending.is_empty()
            && self.halves.iter().all(|half| *half == Half::default())
    }

    /// Nobody hears anything, so everything can be where it is going at once.
    fn arrive(&mut self) {
        if std::mem::replace(&mut self.is_settled, true) {
            return;
        }
        self.patch.knobs.arrive();
        self.bend.arrive();
        self.wheel.arrive();
        self.pressure.arrive();
        self.listen();
        self.level = Ramp::still(self.patch.knobs.goal(2014) as f32);
    }

    /// To knobs and wheels.
    fn listen(&mut self) {
        self.patch.follow();
        self.patch.bend = self.patch.knobs.now(2043) * self.bend.now();
        self.patch.wheel = self.wheel.now();
        self.patch.pressure = self.pressure.now();
    }

    /// One begins at this frame of the block, or began before it.
    fn step(&mut self, transport: &Transport, at: i64) {
        let is_silent = self.is_silent();
        if is_silent {
            self.arrive();
        } else {
            self.is_settled = false;
            let part = self.patch.part;
            self.patch.knobs.go(part);
            for way in [&mut self.bend, &mut self.wheel, &mut self.pressure] {
                way.go(part);
            }
            self.listen();
        }
        for (free, speed) in self.patch.free.iter_mut().zip(self.patch.speeds) {
            *free = free.wrapping_add(u128::from(speed) * FRAMES as u128);
        }
        self.patch.keep_time(transport, at + FRAMES as i64);
        // It can be longer than the last voice.
        settle(&mut self.tail);
        if is_silent {
            return;
        }
        for voice in &mut self.voices {
            voice.next(self.maps.take(voice.is_old, voice.take), &self.patch);
        }
        if let Some((note, pitch)) = &mut self.last
            && let Some(voice) = self.voices.iter().rfind(|voice| voice.note == *note)
        {
            *pitch = voice.pitch();
        }
        self.halves.iter_mut().for_each(Half::settle);
        self.level = self.level.to(self.patch.knobs.now(2014) as f32);
    }

    /// When the song starts or jumps, the steps and the free LFOs go to where the song has
    /// them. What still sounds would jump with the steps, so then they stay.
    fn start(&mut self, transport: &Transport) {
        self.last = None;
        self.turns.forget();
        let gone = transport.position_samples.rem_euclid(FRAMES as i64);
        let is_silent = self.is_silent();
        // Where a step begins, from the start of the block.
        let at = if is_silent {
            self.is_settled = false;
            self.arrive();
            -gone
        } else {
            (FRAMES - self.done) as i64
        };
        // An LFO in Hertz has come from the beginning of the song as fast as it is now.
        let way = i128::from(transport.position_samples + at);
        for (free, speed) in self.patch.free.iter_mut().zip(self.patch.speeds) {
            *free = (way * i128::from(speed)) as u128;
        }
        self.patch.keep_time(transport, at);
        if is_silent && gone > 0 {
            self.done = gone as usize;
            self.step(transport, at);
        } else if is_silent {
            // It begins behind the notes of this frame, as in the middle of the song.
            self.done = FRAMES;
        }
    }

    fn event(&mut self, event: &NoteEvent, transport: &Transport) {
        if !matches!(event.kind, NoteKind::On { velocity } if velocity > 0.) {
            self.start_pending();
        }
        let key = event.key.min(127);
        self.is_settled = false;
        self.place = if transport.playing {
            place(transport, event.offset, self.patch.rate)
        } else {
            self.place.wrapping_add(1)
        };
        let is_key = matches!(event.kind, NoteKind::On { .. } | NoteKind::Off);
        if is_key && self.patch.is_turned {
            // A note asks the LFOs where it begins, which can be before the next step. What
            // sounds hears of it only then.
            self.patch.follow();
            let next = i64::from(event.offset) + (FRAMES - self.done) as i64;
            self.patch.keep_time(transport, next);
        }
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                self.key_down(key, f64::from(velocity.min(1.)));
            }
            NoteKind::On { .. } | NoteKind::Off => self.key_up(key),
            NoteKind::Parameter { id, value } => {
                if let Ok(i) = KNOBS.binary_search_by_key(&id, |knob| knob.id.into()) {
                    self.patch.knobs.turn(i, plain(&KNOBS[i], value));
                    self.patch.is_turned = true;
                }
            }
            NoteKind::PitchBend(bend) => self.bend.goal = clean(f64::from(bend)).clamp(-1., 1.),
            NoteKind::Control {
                controller: 1,
                value,
            } => self.wheel.goal = clean(f64::from(value)).clamp(0., 1.),
            NoteKind::Pressure(value) => {
                self.pressure.goal = clean(f64::from(value)).clamp(0., 1.);
            }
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
                self.keys.fill(Press::default());
                self.play_mode = POLY;
                self.end(|_| true);
            }
            NoteKind::Control {
                controller: 123, ..
            } => self.all_keys_up(self.has_pedal),
            _ => {}
        }
    }

    fn key_down(&mut self, key: u8, velocity: f64) {
        if self.is_silent() {
            self.arrive();
        }
        if (0..self.maps.now.takes.len()).all(|i| self.gain(i, key, velocity) == 0.) {
            return;
        }
        self.play_mode = self.patch.knobs.goal(2041);
        let is_joined =
            self.play_mode == LEGATO && self.voices.iter().any(|voice| self.is_joined(voice));
        if !(is_joined && self.go_to(key, velocity)) {
            self.play(key, velocity, is_joined);
        }
        self.notes += 1;
        self.keys[usize::from(key)] = Press {
            number: self.notes,
            velocity,
        };
    }

    /// Whether a new key in Legato comes before the end of this voice.
    fn is_joined(&self, voice: &Voice) -> bool {
        let is_down = self.keys[usize::from(voice.key)].number > 0;
        !voice.is_going() && voice.is_kept() && (voice.is_gated || is_down)
    }

    /// How loud a zone is for a key.
    fn gain(&self, take: usize, key: u8, velocity: f64) -> f64 {
        let map = &self.maps.now;
        map.gain(&map.takes[take], key, velocity, self.patch.knobs.goal(2048))
    }

    /// In Mono and Legato: what sounds goes to another key, if that has the same zones. Of
    /// those that take turns, the one that sounds goes on.
    fn go_to(&mut self, key: u8, velocity: f64) -> bool {
        let takes = &self.maps.now.takes;
        let is_wanted = |i: &usize| takes[*i].turn.0 == 0 && self.gain(*i, key, velocity) > 0.;
        let mut wanted = (0..takes.len()).filter(is_wanted);
        let count = wanted.clone().count();
        let joined = || self.voices.iter().filter(|voice| self.is_joined(voice));
        let has = |first| joined().any(|voice| takes[voice.take].first == first);
        let is_same = joined().count() == count && wanted.all(|i| has(takes[i].first));
        if is_same {
            for i in 0..self.voices.len() {
                if self.is_joined(&self.voices[i]) {
                    self.voices[i].go_to(key, &self.patch);
                }
            }
        }
        is_same
    }

    /// All zones for this key begin to sound.
    fn play(&mut self, key: u8, velocity: f64, is_joined: bool) {
        self.notes += 1;
        let mode = self.play_mode;
        if mode != POLY {
            self.end(|_| true);
        }
        let last = self.last.filter(|_| mode != LEGATO || is_joined);
        let note = Note {
            number: self.notes,
            key,
            velocity,
            seed: scatter(scatter(self.place) ^ u32::from(key)),
            from: last.map_or(key.into(), |(_, pitch)| pitch),
            late: (FRAMES - self.done) as u32,
        };
        self.last = Some((note.number, note.from));
        let mut chosen = [None; MOST_TURNS + 1];
        for i in 0..self.maps.now.takes.len() {
            let gain = self.gain(i, key, velocity);
            if gain == 0. {
                continue;
            }
            let (turn, count) = self.maps.now.takes[i].turn;
            let chosen = &mut chosen[usize::from(count)];
            let next = || self.turns.next(key, count, note.seed);
            if count == 1 || *chosen.get_or_insert_with(next) == turn {
                self.begin(&note, i, gain);
            }
        }
    }

    /// Ends some voices. One that nobody has heard yet goes at once.
    fn end(&mut self, which: impl Fn(&Voice) -> bool) {
        self.voices.retain_mut(|voice| {
            let is_meant = which(voice);
            if is_meant {
                voice.end();
            }
            !is_meant || voice.has_sounded()
        });
    }

    /// A zone begins to sound. `gain` is that of its layer.
    fn begin(&mut self, note: &Note, take: usize, gain: f64) {
        let group = self.maps.now.takes[take].sample.0.zone.choke;
        if group != 0 {
            // The layers of one note spare each other.
            let maps = &self.maps;
            self.voices.retain_mut(|voice| {
                let of = maps.take(voice.is_old, voice.take);
                let is_choked = voice.note != note.number && of.sample.0.zone.choke == group;
                if is_choked {
                    voice.end();
                }
                !is_choked || voice.has_sounded()
            });
            self.pending.retain(|start| {
                start.note.number == note.number
                    || maps.now.takes[start.take].sample.0.zone.choke != group
            });
        }
        if self
            .pending
            .back()
            .is_some_and(|start| start.note.number > note.number)
        {
            self.start_pending();
        }
        self.make_room(self.patch.knobs.goal(2015).round() as usize);
        let can_splice = self.patch.rises_at_once();
        if self.play_mode == POLY && !(can_splice && self.can_take_over(note, take, gain)) {
            self.pending.push_back(Start {
                note: *note,
                take,
                gain,
            });
            return;
        }

        // A splice can remove a sounding voice even if its successor is stolen in this frame.
        self.start_pending();
        let new = &self.maps.now.takes[take];
        let mut voice = Voice::new(note, take, new, gain, &self.patch);
        if can_splice
            && let Some(before) = self.voices.iter_mut().position(|old| {
                old.note != voice.note
                    && voice.takes_over(new, old, self.maps.take(old.is_old, old.take))
            })
        {
            self.voices.remove(before);
        }
        self.voices.push(voice);
    }

    fn can_take_over(&self, note: &Note, take: usize, gain: f64) -> bool {
        let patch = &self.patch;
        let new = &self.maps.now.takes[take];
        let mut start = None;
        self.voices.iter().any(|old| {
            old.note != note.number
                && old
                    .handoff(
                        self.maps.take(old.is_old, old.take),
                        new,
                        || *start.get_or_insert_with(|| note.reader_and_speed(new, patch)),
                        (note.velocity, gain),
                    )
                    .is_some()
        })
    }

    fn start_pending(&mut self) {
        while let Some(Start { note, take, gain }) = self.pending.pop_front() {
            let new = &self.maps.now.takes[take];
            self.voices
                .push(Voice::new(&note, take, new, gain, &self.patch));
        }
    }

    /// For one more, when at most so many may play.
    fn make_room(&mut self, most: usize) {
        if self.pending.len() == most {
            // Every playing voice is still pending.
            self.pending.pop_front();
            return;
        }
        loop {
            let playing = self.voices.iter().enumerate();
            let playing = playing.filter(|(_, voice)| !voice.is_going());
            if playing.clone().count() + self.pending.len() < most {
                break;
            }
            // The oldest, but one that nobody holds first.
            let first = playing.min_by_key(|(_, voice)| (voice.is_kept(), voice.note));
            if let Some((i, voice)) = first
                && self
                    .pending
                    .front()
                    .is_none_or(|start| (voice.is_kept(), voice.note) <= (true, start.note.number))
            {
                if self.voices[i].has_sounded() {
                    self.voices[i].end();
                } else {
                    self.voices.remove(i);
                }
            } else {
                self.pending.pop_front();
            }
        }
        if self.voices.len() + self.pending.len() == ROOM {
            // The one that has faded longest. Those that play are at most 64.
            let going = (self.voices.iter().enumerate()).filter(|(_, voice)| voice.is_going());
            let (i, _) = (going.max_by_key(|(_, voice)| voice.gone())).expect("there are many");
            self.voices.remove(i).leave(&mut self.tail);
        }
    }

    fn key_up(&mut self, key: u8) {
        self.keys[usize::from(key)] = Press::default();
        let is_of_key = |voice: &Voice| voice.key == key && voice.is_gated && voice.is_held();
        let next = if self.play_mode != POLY {
            self.newest_key()
        } else {
            None
        };
        if next.is_none() {
            self.play_mode = POLY;
        }
        if let Some((next, velocity)) = next
            && (self.voices.iter()).any(|voice| is_of_key(voice) && !voice.is_going())
        {
            // A key that is still down gets the sound back. But a hit does not come again
            // when another one ends.
            if self.go_to(next, velocity) {
                return;
            }
            if self.patch.knobs.goal(2040) == 0. {
                self.play(next, velocity, true);
                return;
            }
        }
        for voice in self.voices.iter_mut().filter(|voice| voice.key == key) {
            let take = self.maps.take(voice.is_old, voice.take);
            voice.key_up(self.has_pedal, take, &self.patch);
        }
    }

    fn newest_key(&self) -> Option<(u8, f64)> {
        let keys = self.keys.iter().enumerate();
        let (key, press) = keys.max_by_key(|(_, press)| press.number)?;
        (press.number > 0).then_some((key as u8, press.velocity))
    }

    fn all_keys_up(&mut self, has_pedal: bool) {
        self.keys.fill(Press::default());
        self.play_mode = POLY;
        for voice in &mut self.voices {
            let take = self.maps.take(voice.is_old, voice.take);
            voice.key_up(has_pedal, take, &self.patch);
        }
    }

    /// Behind a block of so many frames, if somebody looks.
    fn show(&mut self, frames: usize) {
        let Some(shown) = self.controls.sampler.as_ref().map(|it| &it.shown) else {
            return;
        };
        if shown.is_asked() {
            self.watched = self.patch.rate as usize;
        }
        if self.watched == 0 {
            return;
        }
        self.watched = self.watched.saturating_sub(frames);
        if self.watched == 0 {
            shown.end();
            return;
        }
        let mut view = View::SILENT;
        let playing = || self.voices.iter().rev().filter(|voice| !voice.is_going());
        for (seen, voice) in view.voices.iter_mut().zip(playing()) {
            *seen = Some(voice.seen(self.maps.take(voice.is_old, voice.take)));
        }
        view.count = playing().count();
        if let Some(voice) = playing().next() {
            (view.envelopes, view.lfos) = voice.passing(&self.patch);
        }
        shown.write(&view);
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
        self.end(|voice| !voice.is_gated);
        for way in [&mut self.bend, &mut self.wheel, &mut self.pressure] {
            way.goal = 0.;
        }
        self.last = None;
        self.turns.forget();
        self.is_settled = false;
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
                self.patch.knobs.turn(i, value);
                self.patch.is_turned = true;
                self.is_settled = false;
            }
        }
        self.take_new_map();
        let (transport, is_elsewhere) = self.clock.begin(transport, left.len(), self.patch.rate);
        self.patch.tempo = Tempo::new(&transport, self.patch.rate);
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
                        self.event(event, &transport);
                    }
                }
            }
            self.start_pending();
            if self.done == FRAMES {
                self.done = 0;
                self.step(&transport, at as i64);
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
        self.show(left.len());
        if let Some(playing) = &self.preview
            && self.voices.is_empty()
        {
            playing.store(false, Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_project_model::{FileHash, Sound, Zone, ZoneId};

    #[test]
    fn a_dense_chord_builds_only_the_voices_that_sound() {
        let samples = |same_file| {
            (1_u8..=8)
                .map(|layer| {
                    let file = if same_file { 1 } else { layer };
                    let zone = Zone::new(FileHash([file; 32]), 4096);
                    let sound = Sound::new(ZoneId::from_raw(layer.into()), zone);
                    (sound, vec![0.01; 8192].into())
                })
                .collect()
        };
        let cases = [(64_u8, false, false), (63, true, false), (64, true, true)];
        for (most, held, same_file) in cases {
            let velocity = if same_file { 0.5 } else { 1. };
            let on = |key| NoteEvent {
                offset: 0,
                key,
                kind: NoteKind::On { velocity },
            };
            let chord: Vec<_> = (0..768).map(|i| on((i % 128) as u8)).collect();
            let values = [
                (2015, f64::from(most)),
                (7044, if same_file { -20. } else { 0. }),
            ];
            let (maps, _) = map::connect(samples(same_file));
            let mut player = Player::new(48000., &values, maps);
            let mut transport = Transport {
                playing: true,
                bpm: 120.,
                position_beats: 0.,
                time_signature: (4, 4),
                bar_start_beats: 0.,
                bar: 0,
                position_samples: 0,
                continuous_samples: 0,
                loop_beats: None,
            };
            let (mut left, mut right) = ([0.; 64], [0.; 64]);
            if held {
                let keys: [_; 8] = std::array::from_fn(|i| on(52 + i as u8));
                player.process(&transport, &keys, Instant::now(), &mut left, &mut right);
                transport.position_samples = 64;
                transport.continuous_samples = 64;
                transport.position_beats = 64. / 24000.;
            }
            voice::BUILT.set(0);
            player.process(&transport, &chord, Instant::now(), &mut left, &mut right);

            let playing: Vec<_> = player
                .voices
                .iter()
                .filter(|voice| !voice.is_going())
                .map(|voice| (voice.key, voice.take))
                .collect();
            let expected: Vec<_> = (120..128_u8)
                .flat_map(|key| (0..8_usize).map(move |take| (key, take)))
                .skip(64 - usize::from(most))
                .collect();
            assert_eq!(playing, expected);
            assert_eq!(voice::BUILT.get(), usize::from(most), "{most}, {same_file}");
        }
    }
}

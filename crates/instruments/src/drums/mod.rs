//! The Drums: 16 pads that play synthetic sounds, and the kit that they share.

mod body;
mod chance;
mod curve;
mod filter;
mod kit;
mod kits;
mod lines;
mod noise;
mod parameters;
mod picture;
mod room;
mod shown;
mod sounds;
mod step;
mod strike;
mod voice;

pub(crate) use kits::{good_for as kit_good_for, names as kit_names, values as kit};
pub(crate) use parameters::{KNOBS, pad_of, place};
pub use parameters::{Of, PADS, is_newer, knobs_of_pad};
pub use picture::{
    BANDS, PadPicture, PadWave, front, pad_corner, pad_filter, pad_picture, pad_wave, pitch, uses,
};
pub use shown::View;
pub use sounds::NAMES;
pub use voice::{velocity_gain, velocity_tone};

use crate::{Controls, plain};
use chance::Chance;
use kit::Kit;
use lines::Metal;
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_sound_kit::{Manual, sample_rate_or_default};
use parameters::{All, COUNT, Knobs, of};
use shown::Shown;
use sounds::{SOUNDS, Sound, sound};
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
use step::FRAMES;
use voice::{Hit, Voice};

/// What the player and those who turn its knobs both know.
#[derive(Default)]
pub(crate) struct Shared {
    /// Counts how often a knob was turned. There are hundreds, and most of the time none moves.
    changes: AtomicU32,
    pub(crate) shown: Shown,
}

impl Shared {
    pub(crate) fn has_turned(&self) {
        self.changes.fetch_add(1, Release);
    }
}

/// The knobs that choose a sound, by pad.
pub fn sound_knobs() -> impl Iterator<Item = u16> {
    (0..PADS.len()).map(|pad| KNOBS[of(pad, Of::Sound)].id)
}

/// A knob and values of it that need all tables there are. Whoever builds them before the first
/// note lets nobody wait who chooses another sound later.
pub fn values_with_tables() -> impl Iterator<Item = (u16, u16)> {
    let id = KNOBS[of(0, Of::Sound)].id;
    [Metal::Plate, Metal::Squares]
        .into_iter()
        .map(move |metal| {
            let has = |sound: &Sound| (sound.cymbal.as_ref()).is_some_and(|it| it.metal == metal);
            let sound = SOUNDS.iter().position(has);
            (id, sound.expect("each metal has a sound") as u16)
        })
}

pub(crate) fn prepare(id: u16, value: f64) {
    if sound_knobs().any(|knob| knob == id)
        && let Some(cymbal) = &sound(value as usize).cymbal
    {
        lines::build(cymbal.metal);
    }
}

pub(crate) fn create(rate: f64, values: &[(u16, f64)]) -> (Box<dyn AudioProcessor>, Controls) {
    let shared = Arc::<Shared>::default();
    let controls = Controls {
        knobs: (KNOBS.iter())
            .map(|knob| Manual::new(knob, values))
            .collect(),
        wave: None,
        sampler: None,
        drums: Some(shared.clone()),
    };
    let knobs = Knobs::new(std::array::from_fn(|i| controls.knobs[i].get()));
    for (pad, id) in sound_knobs().enumerate() {
        prepare(id, knobs.pad(pad, Of::Sound));
    }
    let rate = sample_rate_or_default(rate);
    let player = Player {
        rate,
        controls: controls.clone(),
        shared,
        seen: 0,
        revisions: [0; COUNT],
        kit: Kit::new(&knobs, rate),
        knobs,
        voices: Vec::with_capacity(ROOM),
        hits: 0,
        started: 0,
        view: View::default(),
        watched: 0,
    };
    (Box::new(player), controls)
}

/// How many hits sound together.
const VOICES: usize = 32;
/// Those that have to go fall silent beside the new ones.
const ROOM: usize = 2 * VOICES;
/// How long that takes, in seconds.
const REPLACED: f64 = 0.005;
const CHOKED: f64 = 0.003;
/// The age of a hit in seconds after which nobody can hear it any more.
const LONG_AGO: f32 = 3600.;

struct Player {
    rate: f64,
    controls: Controls,
    shared: Arc<Shared>,
    /// Up to where the changes of the knobs are known.
    seen: u32,
    revisions: [u64; COUNT],
    knobs: Knobs,
    /// The kit sleeps only while there are none.
    voices: Vec<Voice>,
    kit: Kit,
    hits: u32,
    /// How many hits there were while the song stood still.
    started: u32,
    view: View,
    /// For how many more frames a window wants to see something.
    watched: usize,
}

impl Player {
    /// Of a hit in its bar, in 1/64 beats, so that small differences between two computers do not
    /// matter. Copies of a bar sound alike, and one file is enough for them.
    ///
    /// A block tells only the bar of its first frame, and a hit may begin one frame before its
    /// time. So the place is rounded first, and only then the bars go away that it is behind:
    /// one on a bar line has the place 0 in blocks of each size. The odd digits keep all frames
    /// off the point where the rounding turns, as in the Wave Synth.
    fn place(&mut self, transport: &Transport, offset: u32) -> u32 {
        if !transport.playing {
            self.started = self.started.wrapping_add(1);
            return self.started;
        }
        let gone = f64::from(offset) * transport.bpm / (60. * self.rate);
        let beats = transport.position_beats - transport.bar_start_beats + gone;
        let (count, unit) = transport.time_signature;
        let bar = 256 * u32::from(count) / u32::from(unit.max(1));
        (beats * 64. + 0.504_123_457) as u32 % bar.max(1)
    }

    fn hit(&mut self, key: u8, velocity: f64, transport: &Transport, offset: u32) {
        let Some(pad) = pad_of(key) else {
            return;
        };
        let place = self.place(transport, offset);
        let vary = self.knobs.kit(All::Vary);
        if self.kit.is_asleep() {
            self.kit.wake(&self.knobs);
        }
        self.hits = self.hits.wrapping_add(1);
        let voice = Voice::new(
            &Hit {
                pad,
                number: self.hits,
                sound: sound(self.knobs.pad(pad, Of::Sound) as usize),
                velocity,
                chance: &Chance::new(place, pad, vary),
                rate: self.rate,
            },
            &self.knobs,
        );
        self.make_room(&voice);
        let gate = self.knobs.kit(All::RoomGate);
        self.kit.room().hit(voice.sent, gate);
        self.voices.push(voice);
        self.view.hits[pad] = self.view.hits[pad].wrapping_add(1);
        self.view.velocities[pad] = (velocity * 127.).round() as u8;
        // The whole block is added at its end.
        self.view.ages[pad] = -(offset as f32) / self.rate as f32;
    }

    /// Ends those that cannot sound beside a new one.
    fn make_room(&mut self, new: &Voice) {
        for old in &mut self.voices {
            if new.group != 0 && old.group == new.group {
                old.end(CHOKED);
            }
        }
        self.end_oldest(new.sound.voices, |old| old.pad == new.pad);
        self.end_oldest(VOICES, |_| true);
        if self.voices.len() == ROOM {
            // All others are the newest, so this one has fallen for the longest time.
            let ending = self
                .voices
                .iter()
                .enumerate()
                .filter(|(_, it)| it.is_ending());
            if let Some((oldest, _)) = ending.min_by_key(|(_, it)| it.hit) {
                self.voices.swap_remove(oldest);
            }
        }
    }

    /// So that with a new one there are at most so many.
    fn end_oldest(&mut self, most: usize, of: impl Fn(&Voice) -> bool) {
        let sounding = |it: &&mut Voice| !it.is_ending() && of(it);
        let count = self.voices.iter_mut().filter(sounding).count();
        for _ in most..count + 1 {
            let oldest = self
                .voices
                .iter_mut()
                .filter(sounding)
                .min_by_key(|it| it.hit);
            oldest.expect("there are that many").end(REPLACED);
        }
    }

    fn event(&mut self, event: &NoteEvent, transport: &Transport) {
        match event.kind {
            NoteKind::On { velocity } if velocity > 0. => {
                let velocity = f64::from(velocity.min(1.));
                self.hit(event.key.min(127), velocity, transport, event.offset);
            }
            NoteKind::Control {
                controller: 120, ..
            } => self.silence(),
            // A pad rings as long as it likes.
            _ => {}
        }
    }

    fn render(&mut self, mut left: &mut [f32], mut right: &mut [f32]) {
        while !left.is_empty() {
            if !self.kit.is_asleep() && self.kit.left() == 0 {
                let sends = self.voices.iter().any(Voice::has_send);
                self.kit.next(&self.knobs, !self.voices.is_empty(), sends);
            }
            if self.kit.is_asleep() {
                left.fill(0.);
                right.fill(0.);
                return;
            }
            let frames = self.kit.left().min(left.len());
            let mut mix = [[0.; FRAMES]; 3];
            let lift = self.kit.lift();
            for voice in &mut self.voices {
                voice.add(&self.knobs, lift, &mut mix, frames);
            }
            self.voices.retain(|voice| !voice.is_over());
            let (l, r);
            (l, left) = left.split_at_mut(frames);
            (r, right) = right.split_at_mut(frames);
            self.kit.render(&mut mix, l, r);
        }
    }

    /// Once in a block, for a window that looks.
    fn show(&mut self, left: &[f32], right: &[f32]) {
        let frames = left.len();
        for age in &mut self.view.ages {
            *age += frames as f32 / self.rate as f32;
        }
        if self.shared.shown.is_asked() {
            self.watched = self.rate as usize;
        }
        if self.watched == 0 {
            return;
        }
        self.watched = self.watched.saturating_sub(frames);
        if self.watched == 0 {
            self.shared.shown.end();
            return;
        }
        self.view.levels = Default::default();
        for voice in &self.voices {
            let level = &mut self.view.levels[voice.pad];
            *level = level.max(voice.level());
        }
        let most = |side: &[f32]| side.iter().fold(0., |most: f32, x| most.max(x.abs()));
        self.view.output = [most(left), most(right)];
        self.view.room = self.kit.room().open();
        self.view.reduction = self.kit.reduction();
        self.shared.shown.write(&self.view);
    }
}

impl AudioProcessor for Player {
    fn silence(&mut self) {
        self.voices.clear();
        self.kit.sleep();
        self.started = 0;
        // Nobody may ask for a block after this, so a window hears it now.
        self.view = View {
            hits: self.view.hits,
            velocities: self.view.velocities,
            ages: [LONG_AGO; PADS.len()],
            room: self.kit.room().open(),
            ..View::default()
        };
        if self.watched > 0 {
            self.shared.shown.write(&self.view);
        }
    }

    fn reset(&mut self) {}

    fn process(
        &mut self,
        transport: &Transport,
        mut notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let changes = self.shared.changes.load(Acquire);
        if changes != self.seen {
            self.seen = changes;
            for i in 0..COUNT {
                if let Some(value) = self.controls.knobs[i].changed(&mut self.revisions[i]) {
                    self.knobs.set(i, value);
                }
            }
        }
        let (frames, mut from) = (left.len(), 0);
        while from < frames {
            let is_due = |event: &&NoteEvent| event.offset as usize <= from;
            let (now, later) = notes.split_at(notes.iter().take_while(is_due).count());
            notes = later;
            for event in now {
                if let NoteKind::Parameter { id, value } = event.kind
                    && let Some(i) = u16::try_from(id).ok().and_then(place)
                {
                    self.knobs.set(i, plain(&KNOBS[i], value));
                }
            }
            for event in now {
                self.event(event, transport);
            }
            let to = (notes.first()).map_or(frames, |next| (next.offset as usize).min(frames));
            self.render(&mut left[from..to], &mut right[from..to]);
            from = to;
        }
        self.show(left, right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sound_needs_a_table_that_nobody_has_built() {
        for (id, value) in values_with_tables() {
            prepare(id, value.into());
        }
        for sound in &SOUNDS {
            let table = sound.cymbal.as_ref().map(|it| lines::ready(it.metal));
            assert!(table.is_none_or(|table| table.is_some()), "{}", sound.name);
        }
    }
}

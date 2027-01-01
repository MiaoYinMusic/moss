//! All zones of a Sampler. When somebody changes one, a new map takes the place of the old one
//! while notes sound. It is built and freed on the main thread.

use super::{losses::Losses, read::Take, shown::Shown};
use crate::Sample;
use moss_project_model::{FileHash, MOST_TURNS, ZoneId};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

pub struct Map {
    pub takes: Box<[Take]>,
    /// For each key, a bit for each velocity at which one of its zones begins, and one at which
    /// one ends. A key that goes down asks for all zones, so none of them may go through all.
    borders: Box<[[u128; 2]; 128]>,
}

/// What takes a while to find out. Most edits change only one zone.
#[derive(Default)]
pub struct Known {
    /// How alike the two sides of a fade are: in this file, from these two frames on, for so many.
    pub likenesses: HashMap<(FileHash, bool, [i64; 3]), f32>,
    /// What Drive has to give back between these two frames.
    pub losses: HashMap<(FileHash, u64, u64), Losses>,
}

impl Map {
    pub fn new(samples: Vec<Sample>, known: &mut Known) -> Self {
        let is_there =
            |(sound, data): &Sample| sound.zone.valid() && sound.zone.end <= data.len() as u64 / 2;
        let before = std::mem::take(known);
        let samples = samples.into_iter().filter(is_there);
        let takes = samples.map(|sample| Take::new(sample, &before, known));
        let mut takes: Box<[Take]> = takes.collect();
        takes.sort_unstable_by_key(|take| take.sample.0.id);
        let mut counts = HashMap::<ZoneId, u8>::new();
        for take in &mut takes {
            let count = counts.entry(take.first).or_default();
            take.turn.0 = *count;
            // Behind the last turn nobody hears them. Two people can add too many at once.
            *count = (*count + 1).min(MOST_TURNS as u8);
        }
        for take in &mut takes {
            take.turn.1 = counts[&take.first];
        }
        let mut borders = Box::new([[0u128; 2]; 128]);
        for take in &takes {
            let zone = &take.sample.0.zone;
            let (low, high) = zone.velocities;
            for key in zone.keys.0..=zone.keys.1 {
                let [begins, ends] = &mut borders[usize::from(key)];
                *begins |= 1 << low;
                *ends |= 1 << high;
            }
        }
        Self { takes, borders }
    }

    /// How loud a take is for a key at a velocity from 0 to 1. `width` is that of Layer Fade.
    pub fn gain(&self, take: &Take, key: u8, velocity: f64, width: f64) -> f64 {
        let zone = &take.sample.0.zone;
        if !(zone.keys.0..=zone.keys.1).contains(&key) {
            return 0.;
        }
        // Zones know the velocities of MIDI.
        let velocity = (velocity * 127.).round().max(1.) as u8;
        let (low, high) = zone.velocities;
        let [begins, ends] = self.borders[usize::from(key)];
        // No zone begins at 128 or ends at 0.
        let has =
            |borders: u128, at: u8| borders.checked_shr(at.into()).is_some_and(|it| it & 1 == 1);
        let meets = [has(ends, low - 1), has(begins, high + 1)];
        layer_gain(velocity, zone.velocities, meets, width)
    }
}

/// How loud a zone with these velocities is. `meets` says whether another one on the same key
/// ends just below it, and whether one begins just above. Around such a border both sound for
/// `width` velocities, and their powers add up to 1.
pub fn layer_gain(
    velocity: u8,
    (low, high): (u8, u8),
    [below, above]: [bool; 2],
    width: f64,
) -> f64 {
    // How much of the sound is above a border.
    let over = |border: f64, is_blended: bool| {
        let far = f64::from(velocity) - border;
        if is_blended && width > 0. {
            ((far + 0.5) / width + 0.5).clamp(0., 1.)
        } else {
            f64::from(far >= 0.)
        }
    };
    let part = over(low.into(), below) - over(f64::from(high) + 1., above);
    part.max(0.).sqrt()
}

/// The main thread's end of the way to a player and back.
pub struct Changes {
    ways: Mutex<Ways>,
    pub shown: Shown,
}

struct Ways {
    known: Known,
    /// Each has room for one.
    to: Producer<Box<Map>>,
    back: Consumer<Box<Map>>,
    /// The newest one, until there is room for it.
    waiting: Option<Box<Map>>,
}

/// The player's end.
pub struct Maps {
    from: Consumer<Box<Map>>,
    back: Producer<Box<Map>>,
    pub now: Box<Map>,
    /// The one before, as long as a voice fades that reads it, or the way back is not free.
    pub old: Option<Box<Map>>,
}

pub fn connect(samples: Vec<Sample>) -> (Maps, Changes) {
    let mut known = Known::default();
    let now = Box::new(Map::new(samples, &mut known));
    let (to, from) = RingBuffer::new(1);
    let (back, returned) = RingBuffer::new(1);
    let ways = Ways {
        known,
        to,
        back: returned,
        waiting: None,
    };
    let maps = Maps {
        from,
        back,
        now,
        old: None,
    };
    let changes = Changes {
        ways: Mutex::new(ways),
        shown: Shown::default(),
    };
    (maps, changes)
}

impl Changes {
    /// Not on the audio thread.
    pub fn set(&self, samples: Vec<Sample>) {
        {
            let mut ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
            let map = Map::new(samples, &mut ways.known);
            ways.waiting = Some(Box::new(map));
        }
        self.offer();
    }

    /// Now and then, because the player may not have taken the last one yet. While its slot is
    /// bypassed it takes none.
    pub fn offer(&self) {
        let mut ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        // This frees them.
        while ways.back.pop().is_ok() {}
        if let Some(map) = ways.waiting.take()
            && let Err(PushError::Full(map)) = ways.to.push(map)
        {
            ways.waiting = Some(map);
        }
    }
}

impl Maps {
    /// Puts a new map in place, if there is one and the old one has gone back.
    pub fn take_new(&mut self) -> bool {
        if self.old.is_some() {
            return false;
        }
        let Ok(new) = self.from.pop() else {
            return false;
        };
        self.old = Some(std::mem::replace(&mut self.now, new));
        true
    }

    /// When no voice reads it any more.
    pub fn give_back(&mut self) {
        if let Some(old) = self.old.take()
            && let Err(PushError::Full(old)) = self.back.push(old)
        {
            self.old = Some(old);
        }
    }

    /// `is_old` is for a voice that fades from the map before.
    pub fn take(&self, is_old: bool, number: usize) -> &Take {
        let map = match &self.old {
            Some(old) if is_old => old,
            _ => &self.now,
        };
        &map.takes[number]
    }
}

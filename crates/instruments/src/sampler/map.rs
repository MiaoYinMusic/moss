//! All zones of a Sampler. When somebody changes one, a new map takes the place of the old one
//! while notes sound. It is built and freed on the main thread.

use super::read::Take;
use crate::Sample;
use moss_project_model::FileHash;
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

pub struct Map {
    pub takes: Box<[Take]>,
}

/// How alike the two sides of a fade are: in this file, from these two frames on, for so many.
/// It takes a while to find out, and most edits change only one zone.
pub type Likenesses = HashMap<(FileHash, bool, [i64; 3]), f32>;

impl Map {
    pub fn new(samples: Vec<Sample>, known: &mut Likenesses) -> Self {
        let is_there =
            |(sound, data): &Sample| sound.zone.valid() && sound.zone.end <= data.len() as u64 / 2;
        let before = std::mem::take(known);
        let samples = samples.into_iter().filter(is_there);
        let takes = samples.map(|sample| Take::new(sample, &before, known));
        Self {
            takes: takes.collect(),
        }
    }
}

/// The main thread's end of the way to a player and back.
pub struct Changes(Mutex<Ways>);

struct Ways {
    known: Likenesses,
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
    let mut known = Likenesses::new();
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
    (maps, Changes(Mutex::new(ways)))
}

impl Changes {
    /// Not on the audio thread.
    pub fn set(&self, samples: Vec<Sample>) {
        {
            let mut ways = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let map = Map::new(samples, &mut ways.known);
            ways.waiting = Some(Box::new(map));
        }
        self.offer();
    }

    /// Now and then, because the player may not have taken the last one yet. While its slot is
    /// bypassed it takes none.
    pub fn offer(&self) {
        let mut ways = self.0.lock().unwrap_or_else(PoisonError::into_inner);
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

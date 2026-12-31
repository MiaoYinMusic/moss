//! Connections that have not said yet what they want.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

/// An honest Moss says at once what it wants. So nobody has to wait for a place: when there are
/// too many, the one goes that has been silent for longest.
#[derive(Default)]
pub struct Greetings(Arc<Mutex<Queue>>);

#[derive(Default)]
struct Queue {
    last: u64,
    waiting: VecDeque<Waiting>,
}

struct Waiting {
    number: u64,
    has_asked: bool,
    sent_away: Arc<Notify>,
}

impl Greetings {
    /// Together with the forwarded ones, they need fewer open files than the 1,024 that a program
    /// may have on Linux.
    pub const MOST: usize = 128;

    pub fn enter(&self) -> Greeting {
        let mut queue = self.0.lock().expect("greetings");
        if queue.waiting.len() >= Self::MOST {
            let silent = queue.waiting.iter().position(|it| !it.has_asked);
            if let Some(oldest) = queue.waiting.remove(silent.unwrap_or(0)) {
                oldest.sent_away.notify_one();
            }
        }
        queue.last += 1;
        let (number, sent_away) = (queue.last, Arc::new(Notify::new()));
        queue.waiting.push_back(Waiting {
            number,
            has_asked: false,
            sent_away: sent_away.clone(),
        });
        Greeting {
            queue: self.0.clone(),
            number,
            sent_away,
        }
    }
}

/// The place of one connection, until this is dropped.
pub struct Greeting {
    queue: Arc<Mutex<Queue>>,
    number: u64,
    /// Nobody tells it any more after this is dropped.
    pub sent_away: Arc<Notify>,
}

impl Greeting {
    /// It has said all, and only needs its answer.
    pub fn has_asked(&self) {
        let mut queue = self.queue.lock().expect("greetings");
        let own = queue.waiting.iter_mut().find(|it| it.number == self.number);
        if let Some(own) = own {
            own.has_asked = true;
        }
    }
}

impl Drop for Greeting {
    fn drop(&mut self) {
        let mut queue = self.queue.lock().expect("greetings");
        queue.waiting.retain(|it| it.number != self.number);
    }
}

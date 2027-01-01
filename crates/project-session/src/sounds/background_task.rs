//! Work on a thread of its own, whose result a session collects in a tick.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;

use crate::SessionError;

const WORKING: u8 = 0;
const CANCELLED: u8 = 1;
const FINISHING: u8 = 2;

/// Dropping it asks the work to stop, and throws its result away.
pub(crate) struct Task<T> {
    result: mpsc::Receiver<Result<T, SessionError>>,
    signals: Arc<Signals>,
}

/// Between the work and the main thread.
#[derive(Default)]
pub(crate) struct Signals {
    /// The bits of an `f32`.
    progress: AtomicU32,
    state: AtomicU8,
}

impl Signals {
    /// Says which share is done, from 0 to 1. Returns whether to go on.
    pub fn report(&self, progress: f32) -> bool {
        self.progress.store(progress.to_bits(), Relaxed);
        self.state.load(Relaxed) != CANCELLED
    }

    /// Claims the point after which the caller needs the actual result of the work.
    pub fn begin_finishing(&self) -> bool {
        self.state
            .compare_exchange(WORKING, FINISHING, Relaxed, Relaxed)
            .is_ok()
    }
}

impl<T: Send + 'static> Task<T> {
    pub fn start(work: impl FnOnce(&Signals) -> Result<T, SessionError> + Send + 'static) -> Self {
        let signals = Arc::new(Signals::default());
        let (sender, result) = mpsc::channel();
        let theirs = signals.clone();
        // Without a thread, the sender is gone at once, and `poll` says so.
        let _ = thread::Builder::new().spawn(move || {
            // Fails if nobody wants the result any more.
            let _ = sender.send(work(&theirs));
        });
        Self { result, signals }
    }

    /// The result, once it is there. Do not ask again afterwards.
    pub fn poll(&self) -> Option<Result<T, SessionError>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(cut_off())),
        }
    }

    /// Waits for the result. Do not ask again afterwards.
    pub fn wait(&self) -> Result<T, SessionError> {
        self.result.recv().unwrap_or_else(|_| Err(cut_off()))
    }

    /// Whether there is no result yet that somebody could collect.
    pub fn is_at_work(&self) -> bool {
        // The thread has the other one until it ends.
        Arc::strong_count(&self.signals) > 1
    }

    /// The share that is done, from 0 to 1.
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.signals.progress.load(Relaxed))
    }
}

/// It has panicked, or there are too many threads.
fn cut_off() -> SessionError {
    SessionError::say("Moss could not finish this. Try again, or start Moss again.")
}

impl<T> Task<T> {
    /// Asks the work to stop. Returns whether this call won the decision to stop it.
    pub fn cancel(&self) -> bool {
        self.signals
            .state
            .compare_exchange(WORKING, CANCELLED, Relaxed, Relaxed)
            .is_ok()
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

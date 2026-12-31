//! Threads that compute the pieces of a wave together with the thread that renders a file.
//!
//! The renderer publishes a wave: some work, and how many pieces it has. Then it and the helpers
//! claim one piece after the other, with one atomic word. Nobody is ever given a piece, so a
//! helper that wakes up late costs nothing: the others do its share.

use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::mem::{forget, transmute};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::engine::realtime::AudioThreadGuard;

/// How long a helper looks out for the next wave before it sleeps, and the renderer for the last
/// pieces before it lets others have the core. Waking a thread takes about as long, and in a
/// block the buses follow the tracks.
const LOOK_OUT: Duration = Duration::from_micros(50);

/// So many nanoseconds of work are worth waking another thread. Small effects between two plug-ins
/// take less, and then the renderer would wait for a helper that has only just woken up.
const WORTH_A_THREAD: u64 = 50_000;

/// After so many waves the renderer looks whether its helpers have saved any time.
const TRIAL: u32 = 32;

/// Does the piece with this number.
type Work<'a> = dyn Fn(usize) + Sync + 'a;

struct Shared {
    /// The number of the wave (32 bits), how many pieces it has, and the next one (16 bits each).
    turn: AtomicU64,
    /// How many pieces of this wave are done.
    done: AtomicU32,
    /// Of this wave. Whoever has claimed a piece may look at it until the piece is done.
    work: UnsafeCell<&'static Work<'static>>,
    has_panicked: AtomicBool,
    quit: AtomicBool,
}

// SAFETY: `work` is only read with a claimed piece in the hand, and the renderer changes it only
// when all pieces are done. `turn` and `done` carry the memory from one to the other.
unsafe impl Sync for Shared {}

impl Shared {
    /// The next piece of the wave that goes on, for whoever asks first.
    fn claim(&self) -> Option<usize> {
        let mut turn = self.turn.load(Acquire);
        loop {
            let (count, next) = ((turn >> 16) as u16, turn as u16);
            if next >= count {
                return None;
            }
            // It fails if this is no longer the same wave.
            match self
                .turn
                .compare_exchange_weak(turn, turn + 1, AcqRel, Acquire)
            {
                Ok(_) => return Some(next.into()),
                Err(now) => turn = now,
            }
        }
    }

    /// Does the pieces of this wave that nobody has claimed yet.
    fn take_pieces(&self) {
        while let Some(piece) = self.claim() {
            // SAFETY: this piece is not done, so the work is still there and nobody changes it.
            let work = unsafe { *self.work.get() };
            // The renderer waits for the piece, also if it fails.
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| work(piece))) {
                self.has_panicked.store(true, Relaxed);
                // It has printed its message. Dropping it could panic again.
                forget(panic);
            }
            self.done.fetch_add(1, Release);
        }
    }

    /// The life of a helper.
    fn help(&self) {
        while !self.quit.load(Acquire) {
            {
                let _guard = AudioThreadGuard::enter();
                self.follow_waves();
            }
            thread::park();
        }
    }

    /// Returns when no wave has come for a while.
    fn follow_waves(&self) {
        loop {
            let wave = self.turn.load(Acquire) >> 32;
            self.take_pieces();
            let until = Instant::now() + LOOK_OUT;
            while self.turn.load(Acquire) >> 32 == wave {
                if Instant::now() > until {
                    return;
                }
                rest();
            }
        }
    }
}

/// Between two looks, so that they do not hold up the thread that writes.
fn rest() {
    for _ in 0..16 {
        std::hint::spin_loop();
    }
}

/// Finds out whether helpers save any time. If other programs need the fast cores, helpers land on
/// slow ones, and the renderer waits longer for them than it would take alone.
#[derive(Default)]
struct Trial {
    waves: u32,
    /// How long the renderer would take alone for these waves, and how much helpers have saved of
    /// that, in nanoseconds.
    work: u64,
    saved: i64,
    /// So much work the renderer does alone from now on.
    alone: u64,
    /// How many times as much as in the trial before.
    pause: u32,
}

impl Trial {
    /// Whether helpers get a part of the next wave.
    fn goes_on(&mut self, nanos: u64) -> bool {
        let goes_on = self.alone == 0;
        self.alone = self.alone.saturating_sub(nanos);
        goes_on
    }

    /// After a wave with helpers. As long as they save nothing, each pause is twice as long as the
    /// one before, up to 64 trials. It is measured in work, so it soon ends when the song gets
    /// dearer.
    fn learn(&mut self, nanos: u64, took: Duration) {
        self.waves += 1;
        self.work += nanos;
        self.saved += nanos as i64 - took.as_nanos() as i64;
        if self.waves == TRIAL {
            let pause = match self.saved > 0 {
                true => 0,
                false => (2 * self.pause).clamp(1, 64),
            };
            *self = Self {
                alone: u64::from(pause) * self.work,
                pause,
                ..Self::default()
            };
        }
    }
}

/// The helpers of one renderer. They end with it.
pub struct Helpers {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    trial: Trial,
}

impl Helpers {
    /// Starts so many threads.
    pub fn new(count: usize) -> Self {
        let shared = Arc::new(Shared {
            turn: AtomicU64::new(0),
            done: AtomicU32::new(0),
            work: UnsafeCell::new(&|_| ()),
            has_panicked: AtomicBool::new(false),
            quit: AtomicBool::new(false),
        });
        let start = |number| {
            let shared = shared.clone();
            let thread = thread::Builder::new().name(format!("moss-helper-{number}"));
            // Without it the others do the work.
            thread.spawn(move || shared.help()).ok()
        };
        let threads = (1..=count).filter_map(start).collect();
        Self {
            shared,
            threads,
            trial: Trial::default(),
        }
    }

    /// Calls `work` exactly once with each number below `count`, here and on the helpers. When it
    /// returns all are done, however long that takes. If one has panicked, it panics then.
    ///
    /// Here alone they would take about `nanos`. That decides how many helpers wake up. A little is
    /// done here alone, and everything as long as helpers save no time. Then a panic ends it at
    /// once.
    pub fn share(&mut self, count: usize, nanos: u64, work: &Work) {
        // One of the pieces is for this thread.
        let wanted = (count.saturating_sub(1)).min((nanos / WORTH_A_THREAD) as usize);
        if wanted == 0 || !self.trial.goes_on(nanos) {
            return (0..count).for_each(work);
        }
        let began = Instant::now();
        let shared = &*self.shared;
        let pieces = u16::try_from(count).expect("so many tracks do not exist");
        // SAFETY: only the lifetime changes. Nobody looks at the work without a piece in the
        // hand, and this function neither returns nor panics before all pieces are done.
        let work = unsafe { transmute::<&Work, &'static Work<'static>>(work) };
        // SAFETY: all pieces of the last wave are done, so nobody looks at it.
        unsafe { *shared.work.get() = work };
        shared.done.store(0, Relaxed);
        let wave = (shared.turn.load(Relaxed) >> 32) + 1;
        // Whoever claims a piece sees everything that was written before.
        (shared.turn).store(wave << 32 | u64::from(pieces) << 16, Release);
        for helper in self.threads.iter().take(wanted) {
            helper.thread().unpark();
        }
        shared.take_pieces();
        let until = Instant::now() + LOOK_OUT;
        while shared.done.load(Acquire) < pieces.into() {
            match Instant::now() < until {
                true => rest(),
                false => thread::yield_now(),
            }
        }
        self.trial.learn(nanos, began.elapsed());
        if shared.has_panicked.swap(false, Relaxed) {
            // Its message is out already.
            resume_unwind(Box::new(()));
        }
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        self.shared.quit.store(true, Release);
        for helper in self.threads.drain(..) {
            helper.thread().unpark();
            let _ = helper.join();
        }
    }
}

/// A list of which each piece of a wave changes other items.
pub struct Items<'a, T>(*mut [T], PhantomData<&'a mut [T]>);

// SAFETY: it only gives out pointers, and whoever follows them sees to it that no two threads
// have the same item. An item goes to another thread, so it has to be `Send`.
unsafe impl<T: Send> Sync for Items<'_, T> {}

impl<'a, T> Items<'a, T> {
    pub fn new(items: &'a mut [T]) -> Self {
        Self(items, PhantomData)
    }

    /// Where the item is. It may be followed as long as nobody else follows the same one.
    pub fn at(&self, index: usize) -> *mut T {
        assert!(index < self.0.len());
        // SAFETY: it is within the list.
        unsafe { self.0.cast::<T>().add(index) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::realtime::violations_on_this_thread;

    /// Enough work for all helpers, in nanoseconds.
    const MUCH: u64 = 1_000_000_000;

    #[test]
    fn share_calls_each_piece_once() {
        const MOST: usize = 40;
        for threads in [0, 1, 3, 7] {
            let mut helpers = Helpers::new(threads);
            let calls: [_; MOST] = std::array::from_fn(|_| AtomicU32::new(0));
            let is_over = AtomicBool::new(true);
            let helped = AtomicU32::new(0);
            let here = thread::current().id();
            for wave in 0..100_000 / 4 {
                let count = 1 + wave % MOST;
                is_over.store(false, Relaxed);
                helpers.share(count, MUCH, &|piece| {
                    // Now and then the others get enough time to come.
                    if wave % 1_000 == 999 {
                        thread::sleep(Duration::from_micros(100));
                    }
                    assert!(!is_over.load(Relaxed), "nothing comes after the end");
                    calls[piece].fetch_add(1, Relaxed);
                    helped.fetch_add((thread::current().id() != here).into(), Relaxed);
                });
                is_over.store(true, Relaxed);
                for (piece, calls) in calls.iter().enumerate() {
                    let expected = u32::from(piece < count);
                    let calls = calls.swap(0, Relaxed);
                    assert_eq!(calls, expected, "{threads} threads, wave {wave}, {piece}");
                }
            }
            assert_eq!(helped.into_inner() > 0, threads > 0);
        }
    }

    #[test]
    fn a_panic_in_a_piece_reaches_the_renderer_after_all_others_are_done() {
        for threads in [0, 3] {
            for failing in [0, 5, 11] {
                let mut helpers = Helpers::new(threads);
                let done = AtomicU32::new(0);
                let share = AssertUnwindSafe(|| {
                    helpers.share(12, MUCH, &|piece| {
                        thread::sleep(Duration::from_micros(200));
                        assert!(piece != failing, "piece {piece} fails, as the test wants");
                        done.fetch_add(1, Relaxed);
                    });
                });
                assert!(catch_unwind(share).is_err());
                assert_eq!(done.swap(0, Relaxed), 11);
                // They work on.
                helpers.share(12, MUCH, &|_| {
                    done.fetch_add(1, Relaxed);
                });
                assert_eq!(done.into_inner(), 12);
            }
        }
    }

    #[test]
    fn a_little_work_wakes_nobody() {
        let mut helpers = Helpers::new(7);
        let here = thread::current().id();
        let mut share = |count, nanos| {
            let helped = AtomicU32::new(0);
            for _ in 0..20 {
                helpers.share(count, nanos, &|_| {
                    thread::sleep(Duration::from_micros(20));
                    helped.fetch_add((thread::current().id() != here).into(), Relaxed);
                });
            }
            helped.into_inner() > 0
        };
        assert!(share(8, 7 * WORTH_A_THREAD));
        assert!(!share(8, WORTH_A_THREAD - 1));
        assert!(!share(1, MUCH), "nobody can help with a single piece");
    }

    #[test]
    fn a_pause_soon_ends_when_the_song_gets_dearer() {
        let mut trial = Trial::default();
        let mut waves_alone = |cheap: u64, later: u64| {
            for _ in 0..TRIAL {
                assert!(trial.goes_on(cheap));
                trial.learn(cheap, Duration::from_nanos(cheap));
            }
            (0..).take_while(|_| !trial.goes_on(later)).count() as u32
        };
        assert_eq!(waves_alone(100_000, 100_000), TRIAL);
        assert_eq!(waves_alone(100_000, 100_000), 2 * TRIAL);
        assert_eq!(waves_alone(100_000, 1_600_000), 4 * TRIAL / 16);
    }

    /// As on slow cores, when other programs need the fast ones.
    #[test]
    fn helpers_that_only_hold_up_the_renderer_are_left_alone() {
        let mut helpers = Helpers::new(1);
        let here = thread::current().id();
        let mut helped = |nanos| {
            let helped = AtomicU32::new(0);
            for _ in 0..8 * TRIAL {
                helpers.share(2, nanos, &|_| {
                    let is_helper = thread::current().id() != here;
                    thread::sleep(Duration::from_micros(if is_helper { 500 } else { 50 }));
                    helped.fetch_add(is_helper.into(), Relaxed);
                });
            }
            helped.into_inner()
        };
        // A trial, a pause of the same length, a trial, a pause twice as long, and a trial.
        // Now and then a helper gets both pieces.
        let held_up = helped(2 * WORTH_A_THREAD);
        assert!(held_up < 5 * TRIAL, "{held_up} times");
        // They are asked again.
        assert!(helped(MUCH) > 0);
    }

    /// Threads begin and end while pieces are on their way.
    #[test]
    fn helpers_begin_and_end_again_and_again() {
        for n in 0..2_000 {
            let mut helpers = Helpers::new(n % 8);
            let done = AtomicU32::new(0);
            for _ in 0..n % 5 {
                helpers.share(10, MUCH, &|_| {
                    done.fetch_add(1, Relaxed);
                });
            }
            let shared = helpers.shared.clone();
            drop(helpers);
            assert_eq!(done.into_inner() as usize, n % 5 * 10);
            // Each thread has one, until it ends.
            assert_eq!(Arc::strong_count(&shared), 1, "a thread is left");
        }
    }

    /// Else nobody would notice a device that allocates there, and tiny numbers could end in
    /// other digits than on the thread that renders.
    #[test]
    fn a_helper_works_under_the_guard_of_the_audio_thread() {
        let mut helpers = Helpers::new(1);
        let (here, seen) = (thread::current().id(), AtomicU32::new(0));
        for _ in 0..10_000 {
            helpers.share(2, MUCH, &|_| {
                if thread::current().id() == here {
                    // The other piece is for the helper.
                    return thread::sleep(Duration::from_micros(100));
                }
                let before = violations_on_this_thread();
                drop(std::hint::black_box(Box::new(1)));
                assert_eq!(
                    violations_on_this_thread(),
                    before + 2,
                    "nobody counts them"
                );
                seen.fetch_add(1, Relaxed);
            });
            if seen.load(Relaxed) > 0 {
                return;
            }
        }
        panic!("the helper has never helped");
    }
}

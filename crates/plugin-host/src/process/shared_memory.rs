//! The memory that the app shares with one plugin process.
//!
//! One block of audio goes back and forth in it. Two counters say whose turn it
//! is. The app keeps its own copy of `sent` outside the mapping. Only when
//! `finished` matches that copy can it use the block again.
//!
//! Both processes run the same program, so they agree on the layout of Rust
//! types. The plugin process believes what the app writes. The app does not
//! return the favour, because a broken plugin can write anywhere: it reads only
//! numbers for which every bit pattern is valid.

use std::cell::UnsafeCell;
use std::io;
use std::mem::offset_of;
use std::ops::Deref;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::KeyQueue;
use crate::sent_notes::{decode, encode};
use crate::vst3::processor::BLOCK_EVENTS;
use moss_audio_engine::{MAX_BLOCK, MAX_EVENTS, NoteEvent, Transport, is_usable};

/// An arbitrary nonzero word could be damage from a crash.
pub const QUIT: u32 = u32::from_le_bytes(*b"QUIT");

/// The bits of [`Shared::note_ports`].
pub const TAKES_NOTES: u32 = 1;
pub const SENDS_NOTES: u32 = 2;
/// It has a note output, but none for sound.
pub const ONLY_MAKES_NOTES: u32 = 4;

/// For a plugin with an input or an output for notes, and with one for sound.
pub fn note_ports(takes_notes: bool, sends_notes: bool, has_sound: bool) -> u32 {
    let bit = |has_port, bit| if has_port { bit } else { 0 };
    bit(takes_notes, TAKES_NOTES)
        | bit(sends_notes, SENDS_NOTES)
        | bit(sends_notes && !has_sound, ONLY_MAKES_NOTES)
}

/// Keeps the counters of the two sides in different cache lines.
#[repr(align(128))]
struct CacheLine<T>(T);

#[repr(C)]
pub struct Shared {
    /// Differs between builds with a different layout, at least usually. The app
    /// has checked already that both are the same build, so this is for the moment
    /// between the check and the start.
    layout: AtomicU32,

    /// Number of the newest block that the app has sent.
    sent: CacheLine<AtomicU32>,
    /// Number of the newest block that the plugin has finished.
    finished: CacheLine<AtomicU32>,
    block: UnsafeCell<Block>,
    pub buffer_frames: AtomicU32,
    outputs: AtomicU32,
    pub side_chain: AtomicU32,
    pub has_side_chain: AtomicU32,
    pub note_ports: AtomicU32,

    // What the plugin process tells about itself.
    /// How long the plugin took for the newest block.
    pub plugin_nanos: AtomicU64,
    /// How long after its deadline the newest block was done, or zero.
    pub late_nanos: AtomicU64,
    pub latency: AtomicU32,
    pub tail: AtomicU32,
    pub silence: std::sync::atomic::AtomicBool,
    /// Not zero if the plugin has refused the newest block of a render.
    pub refused: AtomicU32,
    pub keys: KeyQueue,
    pub edits: crate::parameters::gestures::EditQueue,
    pub parameter_revision: AtomicU32,
    /// Change number of an outstanding parameter edit, or zero. The processor
    /// can hang in a parameter flush with no ordinary block outstanding.
    pub setting: AtomicU32,
    /// Counts both ends of each call without a block, so it is odd during one.
    pub flush: AtomicU32,
    /// Counts up while the main thread handles events.
    pub heartbeat: AtomicU32,
    pub editor_open: AtomicU32,
    pub editor_closes: AtomicU32,
    /// Counts the changes to the plugin's settings.
    pub changes: AtomicU32,
    /// Set when the user pressed Cmd-Q in a plugin window.
    pub quit_requested: AtomicU32,
}

struct Block {
    transport: Transport,
    deadline: Instant,
    frames: usize,
    note_count: usize,
    notes: [NoteEvent; BLOCK_EVENTS],
    left: [f32; MAX_BLOCK],
    right: [f32; MAX_BLOCK],
    detector: [[f32; MAX_BLOCK]; 2],
    keyed: bool,
    /// More than there is room for if the plugin has sent more.
    sent_count: u32,
    /// See [`encode`].
    sent: [u64; MAX_EVENTS],
}

// The total size alone can stay the same, because it is rounded up.
const LAYOUT: u32 = (offset_of!(Block, left) as u32) << 16 ^ size_of::<Shared>() as u32;

/// The plugin process's view of a block.
pub struct ReceivedBlock<'a> {
    pub transport: Transport,
    pub deadline: Instant,
    pub notes: &'a [NoteEvent],
    pub left: &'a mut [f32],
    pub right: &'a mut [f32],
    pub detector: Option<[&'a [f32]; 2]>,
    pub sent: Sent<'a>,
}

/// Room for what the plugin sends from its note output.
pub struct Sent<'a> {
    count: &'a mut u32,
    words: &'a mut [u64; MAX_EVENTS],
}

impl Sent<'_> {
    pub fn write(&mut self, events: &[NoteEvent]) {
        *self.count = events.len() as u32;
        for (word, event) in self.words.iter_mut().zip(events) {
            *word = encode(event);
        }
    }
}

impl SharedMemory {
    // ---- app, audio thread -----------------------------------------------

    /// Whether the plugin has finished everything that was sent.
    pub fn is_idle(&self) -> bool {
        self.finished.0.load(Ordering::Acquire) == self.expected.load(Ordering::Relaxed)
    }

    /// Hands a block to the plugin. Returns `false`, and does nothing, if it is
    /// still busy. Takes at most [`BLOCK_EVENTS`] notes and [`MAX_BLOCK`] frames.
    ///
    /// Only one thread at a time may call this and [`receive_result`](Self::receive_result).
    pub fn send(
        &self,
        transport: &Transport,
        notes: impl Iterator<Item = NoteEvent>,
        deadline: Instant,
        left: &[f32],
        right: &[f32],
        detector: Option<&[[f32; MAX_BLOCK]; 2]>,
    ) -> bool {
        if !self.is_idle() {
            return false;
        }
        let frames = left.len().min(right.len()).min(MAX_BLOCK);
        let block = self.block.get();
        // SAFETY: the block is the app's turn, see the module description. A
        // plugin that breaks the rule can spoil the sound, but not the app:
        // nothing here is read. All lengths are limited to the arrays.
        unsafe {
            (&raw mut (*block).transport).write(*transport);
            (&raw mut (*block).deadline).write(deadline);
            (&raw mut (*block).frames).write(frames);
            (&raw mut (*block).keyed).write(detector.is_some());
            if let Some(key) = detector {
                for (i, channel) in key.iter().enumerate() {
                    ptr::copy_nonoverlapping(
                        channel.as_ptr(),
                        (&raw mut (*block).detector[i]).cast(),
                        frames,
                    );
                }
            }
            let slots = (&raw mut (*block).notes).cast::<NoteEvent>();
            let mut note_count = 0;
            for note in notes.take(BLOCK_EVENTS) {
                slots.add(note_count).write(note);
                note_count += 1;
            }
            (&raw mut (*block).note_count).write(note_count);
            ptr::copy_nonoverlapping(left.as_ptr(), (&raw mut (*block).left).cast(), frames);
            ptr::copy_nonoverlapping(right.as_ptr(), (&raw mut (*block).right).cast(), frames);
        }
        let number = self.expected.load(Ordering::Relaxed).wrapping_add(1);
        self.expected.store(number, Ordering::Relaxed);
        self.sent.0.store(number, Ordering::Release);
        wake(&self.sent.0);
        true
    }

    /// Waits for the block that was sent and copies it. Returns `false` if the
    /// plugin is not done by `deadline`, or `has_ended`.
    pub fn receive_result(
        &self,
        deadline: Instant,
        has_ended: impl Fn() -> bool,
        left: &mut [f32],
        right: &mut [f32],
    ) -> bool {
        let number = self.expected.load(Ordering::Relaxed);
        loop {
            let finished = self.finished.0.load(Ordering::Acquire);
            if finished == number {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || has_ended() {
                return false;
            }
            // macOS ends a wait too late by up to a quarter of its length. So wait
            // for less, and then again for the rest.
            // A child can also die just before the wait starts, losing the wake.
            wait(
                &self.finished.0,
                finished,
                (remaining * 3 / 4).min(Duration::from_millis(100)),
            );
        }
        let block = self.block.get();
        // SAFETY: as in `send`. Every bit pattern is a valid `f32`.
        unsafe {
            let frames = left.len().min(MAX_BLOCK);
            ptr::copy_nonoverlapping((&raw const (*block).left).cast(), left.as_mut_ptr(), frames);
            let frames = right.len().min(MAX_BLOCK);
            ptr::copy_nonoverlapping(
                (&raw const (*block).right).cast(),
                right.as_mut_ptr(),
                frames,
            );
        }
        true
    }

    /// What the plugin has sent during the newest block, and whether that is all.
    /// Only while it [`is_idle`](Self::is_idle).
    pub fn sent_notes(&self) -> (impl Iterator<Item = NoteEvent>, bool) {
        let block = self.block.get();
        // SAFETY: as in `send`. Every bit pattern is a valid number, and `decode`
        // believes none of them.
        let read = move |i: usize| unsafe {
            debug_assert!(i < MAX_EVENTS);
            (&raw const (*block).sent).cast::<u64>().add(i).read()
        };
        // SAFETY: as above.
        let (count, frames) = unsafe {
            (
                (&raw const (*block).sent_count).read() as usize,
                (&raw const (*block).frames).read().min(MAX_BLOCK),
            )
        };
        let events = (0..count.min(MAX_EVENTS)).filter_map(move |i| decode(read(i), frames));
        (events, count <= MAX_EVENTS)
    }
}

impl Shared {
    /// Returns whether the editor just closed.
    pub fn publish_editor(&self, open: bool) -> bool {
        let was_open = self.editor_open.swap(open.into(), Ordering::Relaxed) != 0;
        let closed = was_open && !open;
        if closed {
            // A whole session can fit between two polls by the app.
            self.editor_closes.fetch_add(1, Ordering::Relaxed);
        }
        closed
    }

    /// Ends a wait in [`SharedMemory::receive_result`] early. Any thread.
    pub fn wake_app(&self) {
        wake(&self.finished.0);
    }

    /// The number of the newest finished block. Any thread.
    pub fn finished(&self) -> u32 {
        self.finished.0.load(Ordering::Relaxed)
    }

    // ---- plugin process, audio thread ------------------------------------

    /// Waits until the app sends a block, or `timeout` has passed. Returns
    /// whether `process` was called.
    ///
    /// Only one thread may call this.
    pub fn serve(&self, timeout: Duration, process: impl FnOnce(ReceivedBlock)) -> bool {
        let finished = self.finished.0.load(Ordering::Relaxed);
        if self.sent.0.load(Ordering::Acquire) == finished {
            wait(&self.sent.0, finished, timeout);
        }
        let sent = self.sent.0.load(Ordering::Acquire);
        if sent == finished {
            return false;
        }
        // SAFETY: the block is the plugin's turn, and the app, which runs the same
        // program, has filled it with valid values.
        let block = unsafe { &mut *self.block.get() };
        let (started, deadline) = (Instant::now(), block.deadline);
        block.sent_count = 0;
        process(ReceivedBlock {
            sent: Sent {
                count: &mut block.sent_count,
                words: &mut block.sent,
            },
            detector: block
                .keyed
                .then(|| block.detector.each_ref().map(|c| &c[..block.frames])),
            transport: block.transport,
            deadline: block.deadline,
            notes: &block.notes[..block.note_count],
            left: &mut block.left[..block.frames],
            right: &mut block.right[..block.frames],
        });
        let done = Instant::now();
        let nanos = |since| done.saturating_duration_since(since).as_nanos() as u64;
        self.plugin_nanos.store(nanos(started), Ordering::Relaxed);
        self.late_nanos.store(nanos(deadline), Ordering::Relaxed);
        self.finished.0.store(sent, Ordering::Release);
        wake(&self.finished.0);
        true
    }

    /// Ends a wait in [`serve`](Self::serve) early, unless it is only about to
    /// begin. Any thread.
    pub fn wake_plugin(&self) {
        wake(&self.sent.0);
    }
}

/// Sleeps until another process or thread calls [`wake`], for `timeout` at most.
/// Returns at once if the counter is not `seen`. May also wake up for no reason.
#[cfg(target_os = "macos")]
fn wait(counter: &AtomicU32, seen: u32, timeout: Duration) {
    // SAFETY: the address is valid, and the size is that of the counter. Every
    // failure, including a timeout, is handled by looking at the counter again.
    unsafe {
        libc::os_sync_wait_on_address_with_timeout(
            counter.as_ptr().cast(),
            seen.into(),
            size_of::<AtomicU32>(),
            libc::OS_SYNC_WAIT_ON_ADDRESS_SHARED,
            libc::OS_CLOCK_MACH_ABSOLUTE_TIME,
            // Zero is not allowed.
            (timeout.as_nanos() as u64).max(1),
        );
    }
}

#[cfg(target_os = "linux")]
fn wait(counter: &AtomicU32, seen: u32, timeout: Duration) {
    let timeout = libc::timespec {
        tv_sec: timeout.as_secs() as libc::time_t,
        tv_nsec: timeout.subsec_nanos().into(),
    };
    // SAFETY: the address is that of a valid, aligned 32-bit counter, and the
    // timeout is a local. FUTEX_WAIT without FUTEX_PRIVATE, because the counter
    // lives in memory shared with another process. Every failure, including a
    // timeout, is handled by looking at the counter again.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            counter.as_ptr(),
            libc::FUTEX_WAIT,
            seen,
            &raw const timeout,
        );
    }
}

#[cfg(target_os = "linux")]
fn wake(counter: &AtomicU32) {
    // SAFETY: as in `wait`; wakes at most one waiter. Waking nobody is fine.
    unsafe {
        libc::syscall(libc::SYS_futex, counter.as_ptr(), libc::FUTEX_WAKE, 1);
    }
}

#[cfg(target_os = "macos")]
fn wake(counter: &AtomicU32) {
    // SAFETY: as in `wait`. It fails if nobody waits, which is fine.
    unsafe {
        libc::os_sync_wake_by_address_any(
            counter.as_ptr().cast(),
            size_of::<AtomicU32>(),
            libc::OS_SYNC_WAKE_BY_ADDRESS_SHARED,
        );
    }
}

/// Only tests in one process get here until plug-ins run on Windows. Looking again is enough.
#[cfg(windows)]
fn wait(_: &AtomicU32, _: u32, timeout: Duration) {
    std::thread::sleep(timeout.min(Duration::from_micros(100)));
}

#[cfg(windows)]
fn wake(_: &AtomicU32) {}

type Pair = [[f32; MAX_BLOCK]; 2];

pub(super) fn has_signal(left: &[f32], right: &[f32]) -> bool {
    left.iter()
        .chain(right)
        .any(|&sample| sample != 0. && is_usable(sample))
}

fn bytes(mask: u16) -> usize {
    size_of::<Shared>() + mask.count_ones() as usize * size_of::<Pair>()
}

/// A mapping of [`Shared`] and the connected output pairs into this process.
pub struct SharedMemory {
    // Never trust a mutable count in the other process when indexing the mapping.
    mask: u16,
    address: NonNull<Shared>,
    /// Written by the app's audio thread, also read by the health check.
    expected: AtomicU32,
}

// SAFETY: this only owns the mapping. `Shared` says which of its methods are
// limited to one thread; its users keep to that, see `remote` and `server`.
unsafe impl Send for SharedMemory {}
unsafe impl Sync for SharedMemory {}

impl SharedMemory {
    pub fn output_mask(&self) -> u16 {
        self.mask
    }

    fn pair_address(&self, index: usize) -> *mut Pair {
        // The packed array immediately follows the aligned header.
        self.address
            .as_ptr()
            .wrapping_add(1)
            .cast::<Pair>()
            .wrapping_add(index)
    }

    /// Child only, between accepting a block and publishing its result. Reports
    /// usable nonzero samples on connected pairs when `look_for_sound` is set.
    pub fn write_outputs(
        &self,
        processor: &dyn moss_audio_engine::AudioProcessor,
        frames: usize,
        look_for_sound: bool,
    ) -> bool {
        let mut mask = self.mask;
        let mut index = 0;
        let mut sound = false;
        while mask != 0 {
            let pair = mask.trailing_zeros() as u8;
            mask &= mask - 1;
            // SAFETY: one distinct mapped pair per set bit, exclusively owned by
            // the child until the release store of the finished counter.
            let [l, r] = unsafe { &mut *self.pair_address(index) };
            l[..frames].fill(0.);
            r[..frames].fill(0.);
            processor.output_pair(pair, &mut l[..frames], &mut r[..frames]);
            sound = sound || (look_for_sound && has_signal(&l[..frames], &r[..frames]));
            index += 1;
        }
        sound
    }

    /// App audio thread only, after receive_result and before the next send.
    pub fn read_output(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if pair >= 16 || self.mask & (1 << pair) == 0 {
            return;
        }
        let index = (self.mask & ((1 << pair) - 1)).count_ones() as usize;
        // SAFETY: the pair is mapped and the acquire load of the finished
        // counter has handed it back to the app. Every f32 bit pattern is valid.
        let [left, right] = unsafe { &*self.pair_address(index) };
        l.copy_from_slice(&left[..l.len()]);
        r.copy_from_slice(&right[..r.len()]);
    }

    /// Tests in one process need no named object or file descriptor.
    #[cfg(test)]
    pub fn for_test() -> Self {
        #[cfg(windows)]
        // SAFETY: `Shared` is not empty, and zero is how a new mapping starts.
        let address = unsafe { std::alloc::alloc_zeroed(std::alloc::Layout::new::<Shared>()) };
        #[cfg(unix)]
        // SAFETY: like a new shared mapping, anonymous memory starts at zero.
        let address = unsafe {
            libc::mmap(
                ptr::null_mut(),
                size_of::<Shared>(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        #[cfg(unix)]
        assert_ne!(address, libc::MAP_FAILED);
        Self {
            mask: 0,
            address: NonNull::new(address.cast()).unwrap(),
            expected: AtomicU32::new(0),
        }
    }

    /// Creates new memory. The descriptor is for the plugin process. Nothing
    /// else can open it, and it disappears with the last process that uses it.
    #[cfg(all(test, unix))]
    pub fn create() -> io::Result<(Self, OwnedFd)> {
        Self::with_outputs(0)
    }

    #[cfg(windows)]
    pub fn with_outputs(_: u16) -> io::Result<(Self, std::process::Stdio)> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(unix)]
    pub fn with_outputs(mask: u16) -> io::Result<(Self, OwnedFd)> {
        let mask = mask & !1;
        static CREATED: AtomicU32 = AtomicU32::new(0);
        let number = CREATED.fetch_add(1, Ordering::Relaxed);
        let name = format!("/moss-{}-{number}\0", std::process::id());
        let name = name.as_ptr().cast();
        // SAFETY: the name ends with a zero, and the descriptor is new.
        let descriptor = unsafe {
            let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL;
            let descriptor = libc::shm_open(name, flags, 0o600);
            if descriptor < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::shm_unlink(name);
            OwnedFd::from_raw_fd(descriptor)
        };
        // SAFETY: the descriptor is open.
        if unsafe { libc::ftruncate(descriptor.as_raw_fd(), bytes(mask) as i64) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // New memory is zero, which is how all counters start.
        let this = Self::map(&descriptor, mask)?;
        this.outputs.store(mask.into(), Ordering::Relaxed);
        this.layout.store(LAYOUT, Ordering::Relaxed);
        Ok((this, descriptor))
    }

    /// Opens the memory that the app created.
    #[cfg(unix)]
    pub fn open(descriptor: &OwnedFd) -> io::Result<Self> {
        // SAFETY: all-zero is valid for this plain C struct, and the pointer is
        // to a local. The size has to be known before anything is read.
        let size = unsafe {
            let mut status: libc::stat = std::mem::zeroed();
            if libc::fstat(descriptor.as_raw_fd(), &mut status) != 0 {
                return Err(io::Error::last_os_error());
            }
            status.st_size
        };
        let other_build = || io::Error::other("the app was rebuilt while it was running");
        if size < size_of::<Shared>() as i64 {
            return Err(other_build());
        }
        let this = Self::map(descriptor, 0)?;
        if this.layout.load(Ordering::Relaxed) != LAYOUT {
            return Err(other_build());
        }
        let mask = this.outputs.load(Ordering::Relaxed) as u16 & !1;
        if size < bytes(mask) as i64 {
            return Err(other_build());
        }
        if mask == 0 {
            Ok(this)
        } else {
            drop(this);
            Self::map(descriptor, mask)
        }
    }

    /// The descriptor must refer to at least `bytes(mask)` bytes.
    #[cfg(unix)]
    fn map(descriptor: &OwnedFd, mask: u16) -> io::Result<Self> {
        // SAFETY: creates a new mapping and touches no existing memory.
        let address = unsafe {
            libc::mmap(
                ptr::null_mut(),
                bytes(mask),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                descriptor.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the mapping was just created. Keeping it in memory saves the
        // audio thread a page fault; a refusal is harmless.
        unsafe { libc::mlock(address, bytes(mask)) };
        NonNull::new(address.cast())
            .map(|address| Self {
                address,
                mask,
                expected: AtomicU32::new(0),
            })
            .ok_or_else(|| io::Error::other("mapped at address zero"))
    }
}

impl Deref for SharedMemory {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        // SAFETY: mapped until `drop`. All fields are atomics or in a cell.
        unsafe { self.address.as_ref() }
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        #[cfg(all(test, windows))]
        // SAFETY: `for_test` has made it like this, and nothing borrows it any more.
        unsafe {
            let layout = std::alloc::Layout::new::<Shared>();
            std::alloc::dealloc(self.address.as_ptr().cast(), layout);
        }
        #[cfg(unix)]
        // SAFETY: nothing borrows the mapping any more.
        unsafe {
            libc::munmap(self.address.as_ptr().cast(), bytes(self.mask))
        };
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::thread;

    use moss_audio_engine::NoteKind;

    use super::*;
    use crate::process::realtime::make_realtime;

    const TRANSPORT: Transport = Transport {
        playing: true,
        bpm: 90.0,
        position_beats: 6.5,
        time_signature: (7, 8),
        bar_start_beats: 3.5,
        bar: 0,
        position_samples: 208_000,
        continuous_samples: 5,
        loop_beats: Some((4.0, 8.0)),
    };
    const NOTE: NoteEvent = NoteEvent {
        offset: 3,
        key: 60,
        kind: NoteKind::On { velocity: 0.5 },
    };

    /// Two mappings of the same memory, as the two processes have them.
    fn pair() -> (SharedMemory, SharedMemory) {
        let (app, descriptor) = SharedMemory::create().unwrap();
        (app, SharedMemory::open(&descriptor).unwrap())
    }

    #[test]
    fn another_child_cannot_inherit_the_memory_descriptor() {
        let (_mapping, descriptor) = SharedMemory::create().unwrap();
        // SAFETY: the descriptor stays open through the query.
        let flags = unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags, libc::FD_CLOEXEC);
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn output_pairs_are_packed_even_when_the_middle_ones_are_off() {
        struct Tone;
        impl moss_audio_engine::AudioProcessor for Tone {
            fn process(
                &mut self,
                _: &Transport,
                _: &[NoteEvent],
                _: Instant,
                _: &mut [f32],
                _: &mut [f32],
            ) {
            }
            fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
                l.fill(pair as f32);
                r.fill(-(pair as f32));
            }
        }
        let (app, fd) = SharedMemory::with_outputs(0x8002).unwrap();
        let child = SharedMemory::open(&fd).unwrap();
        assert_eq!(bytes(app.mask) - bytes(0), 2 * size_of::<Pair>());
        assert!(app.send(
            &TRANSPORT,
            std::iter::empty(),
            soon(),
            &[0.; 7],
            &[0.; 7],
            None
        ));
        assert!(child.serve(Duration::ZERO, |b| {
            assert!(child.write_outputs(&Tone, b.left.len(), true));
        }));
        assert!(app.receive_result(soon(), || false, &mut [0.; 7], &mut [0.; 7]));
        for pair in [1, 15] {
            let (mut l, mut r) = ([0.; 7], [0.; 7]);
            app.read_output(pair, &mut l, &mut r);
            assert_eq!(l, [pair as f32; 7]);
            assert_eq!(r, [-(pair as f32); 7]);
        }
    }

    #[test]
    fn a_block_goes_there_and_back() {
        let (app, plugin) = pair();
        let deadline = soon();
        let server = thread::spawn(move || {
            plugin.serve(Duration::from_secs(30), |block| {
                assert_eq!(block.transport, TRANSPORT);
                assert_eq!(block.deadline, deadline);
                assert_eq!(block.notes, [NOTE, NOTE]);
                assert_eq!(block.detector, Some([&[0.25; 7][..], &[-0.5; 7][..]]));
                assert_eq!(
                    (&*block.left, &*block.right),
                    (&[1.0; 7][..], &[2.0; 7][..])
                );
                block.left.fill(3.0);
                block.right.fill(4.0);
            })
        });
        let (mut left, mut right) = ([1.0; 7], [2.0; 7]);
        let notes = [NOTE, NOTE].into_iter();
        assert!(app.send(
            &TRANSPORT,
            notes,
            deadline,
            &left,
            &right,
            Some(&[[0.25; MAX_BLOCK], [-0.5; MAX_BLOCK]])
        ));
        assert!(app.receive_result(deadline, || false, &mut left, &mut right));
        assert_eq!((left, right), ([3.0; 7], [4.0; 7]));
        assert!(app.is_idle());
        assert!(server.join().unwrap());
    }

    #[test]
    fn sent_notes_come_back_and_too_many_are_told() {
        let (app, plugin) = pair();
        let run = |sent: &[NoteEvent]| {
            let none = std::iter::empty();
            assert!(app.send(&TRANSPORT, none, soon(), &[0.0; 7], &[0.0; 7], None));
            assert!(plugin.serve(Duration::ZERO, |mut block| block.sent.write(sent)));
            let (events, is_complete) = app.sent_notes();
            (events.collect::<Vec<_>>(), is_complete)
        };
        let beyond = NoteEvent { offset: 7, ..NOTE };
        assert_eq!(run(&[NOTE, beyond, NOTE]), (vec![NOTE, NOTE], true));
        assert_eq!(run(&[]), (vec![], true));
        let full = [NOTE; MAX_EVENTS + 1];
        assert_eq!(run(&full[1..]), (full[1..].to_vec(), true));
        assert_eq!(run(&full), (full[1..].to_vec(), false));
        // A block in which the plugin does not say anything has none.
        assert!(app.send(&TRANSPORT, std::iter::empty(), soon(), &[0.0], &[0.0], None));
        assert!(plugin.serve(Duration::ZERO, |_| {}));
        assert_eq!(app.sent_notes().0.count(), 0);
    }

    #[test]
    fn a_late_block_is_neither_waited_for_nor_overwritten() {
        let (app, plugin) = pair();
        let mut sound = [1.0; 4];
        let mut other = sound;
        let now = Instant::now();
        let none = || std::iter::empty();
        assert!(app.send(&TRANSPORT, none(), now, &sound, &sound, None));
        let deadline = now + Duration::from_millis(5);
        assert!(!app.receive_result(deadline, || false, &mut sound, &mut other));
        assert!(Instant::now() >= deadline);

        assert!(!app.is_idle());
        assert!(!app.send(&TRANSPORT, none(), now, &[9.0; 4], &[9.0; 4], None));
        // The plugin gets to it at last, and the next block is welcome again.
        assert!(plugin.serve(Duration::ZERO, |block| assert_eq!(*block.left, [1.0; 4])));
        assert!(app.late_nanos.load(Ordering::Relaxed) >= 5_000_000);
        assert!(app.send(&TRANSPORT, none(), soon(), &sound, &sound, None));
        assert!(plugin.serve(Duration::ZERO, |_| {}));
        assert_eq!(app.late_nanos.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn rolling_back_sent_cannot_acknowledge_a_block() {
        let app = SharedMemory::for_test();
        let plugin: &Shared = &app;
        let now = Instant::now();
        let send = || app.send(&TRANSPORT, [NOTE].into_iter(), now, &[1.0], &[2.0], None);
        assert!(send());
        plugin.sent.0.store(0, Ordering::Relaxed);
        assert!(!app.receive_result(now, || false, &mut [0.0], &mut [0.0]));
        assert!(!send());
        plugin.finished.0.store(1, Ordering::Release);
        assert!(send());
        assert_eq!(plugin.sent.0.load(Ordering::Acquire), 2);
    }

    #[test]
    fn waiting_ends_on_time() {
        let (app, _plugin) = pair();
        let mut sound = [1.0; 4];
        let mut other = sound;
        assert!(app.send(&TRANSPORT, std::iter::empty(), soon(), &sound, &sound, None));
        // The app waits on a thread like this one.
        assert!(make_realtime(Duration::from_millis(10)));
        crate::process::timing::check(|| {
            let mut lateness: Vec<_> = (0..21)
                .map(|_| {
                    let deadline = Instant::now() + Duration::from_millis(8);
                    assert!(!app.receive_result(deadline, || false, &mut sound, &mut other));
                    deadline.elapsed()
                })
                .collect();
            lateness.sort();
            lateness[10] < Duration::from_micros(300)
        });
    }

    #[test]
    fn waiting_stops_when_the_process_has_ended() {
        let (app, _plugin) = pair();
        let mut sound = [1.0; 4];
        let mut other = sound;
        assert!(app.send(&TRANSPORT, std::iter::empty(), soon(), &sound, &sound, None));
        let start = Instant::now();
        assert!(!app.receive_result(soon(), || true, &mut sound, &mut other));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn too_many_notes_are_cut_off() {
        let (app, plugin) = pair();
        let notes = std::iter::repeat_n(NOTE, BLOCK_EVENTS + 9);
        assert!(app.send(&TRANSPORT, notes, soon(), &[0.0], &[0.0], None));
        assert!(plugin.serve(Duration::ZERO, |block| {
            assert_eq!(block.notes.len(), BLOCK_EVENTS);
        }));
    }

    #[test]
    fn other_layouts_are_refused() {
        let (app, descriptor) = SharedMemory::create().unwrap();
        app.layout.store(LAYOUT + 8, Ordering::Relaxed);
        assert!(SharedMemory::open(&descriptor).is_err());
    }
}

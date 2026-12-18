//! Everything on CoreMIDI's receive thread uses preallocated storage.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Arc, OnceLock};

use objc2_core_foundation::CFString;
use objc2_core_midi::*;

use super::message::{voice, voices};
use super::{Activity, InputId, Message, MidiEvent};

pub(super) type Callback = Arc<dyn Fn(MidiEvent) + Send + Sync>;

#[expect(
    deprecated,
    reason = "libc exposes this clock without another dependency"
)]
fn now() -> u64 {
    // SAFETY: reads the system clock, with no arguments or preconditions.
    unsafe { libc::mach_absolute_time() }.max(1)
}

/// A tenth of a second, in units of [`now`].
#[expect(
    deprecated,
    reason = "libc exposes this clock without another dependency"
)]
fn tenth_of_a_second() -> u64 {
    static TICKS: OnceLock<u64> = OnceLock::new();
    *TICKS.get_or_init(|| {
        let mut base = libc::mach_timebase_info { numer: 1, denom: 1 };
        // SAFETY: `base` is valid for writes.
        unsafe { libc::mach_timebase_info(&mut base) };
        100_000_000 * u64::from(base.denom) / u64::from(base.numer.max(1))
    })
}

struct Channel {
    // Overlapping notes of the same pitch each need a matching release.
    held: [AtomicU32; 128],
    sustain: AtomicBool,
    sostenuto: AtomicBool,
    bent: AtomicBool,
}

impl Channel {
    fn track(&self, message: Message) {
        match message {
            Message::NoteOn { key, .. } => {
                self.held[key as usize].fetch_add(1, Relaxed);
            }
            Message::NoteOff { key, .. } => {
                let _ = self.held[key as usize].try_update(Relaxed, Relaxed, |n| n.checked_sub(1));
            }
            Message::Control {
                controller: 64,
                value,
            } => self.sustain.store(value >= 64, Relaxed),
            Message::Control {
                controller: 66,
                value,
            } => self.sostenuto.store(value >= 64, Relaxed),
            Message::PitchBend(value) => self.bent.store(value != 0, Relaxed),
            Message::Control {
                controller: 121, ..
            } => {
                self.sustain.store(false, Relaxed);
                self.sostenuto.store(false, Relaxed);
                self.bent.store(false, Relaxed);
            }
            Message::Control {
                controller: 120 | 123..=127,
                ..
            } => {
                for key in &self.held {
                    key.store(0, Relaxed);
                }
            }
            _ => {}
        }
    }
}

struct Receiver {
    id: InputId,
    callback: Callback,
    activity: Arc<Activity>,
    channels: [Channel; 16],
    in_flight: AtomicUsize,
}

const CLOSED: usize = 1 << (usize::BITS - 1);

impl Receiver {
    fn new(id: InputId, callback: Callback, activity: Arc<Activity>) -> Self {
        Self {
            id,
            callback,
            activity,
            channels: std::array::from_fn(|_| Channel {
                held: [const { AtomicU32::new(0) }; 128],
                sustain: AtomicBool::new(false),
                sostenuto: AtomicBool::new(false),
                bent: AtomicBool::new(false),
            }),
            in_flight: AtomicUsize::new(0),
        }
    }

    fn packet(&self, timestamp: u64, words: &[u32]) {
        if words.is_empty() {
            return;
        }
        let arrival = now();
        // Sequencers and Bluetooth keyboards send a little ahead of time, and
        // mean it. Anything later than that is a broken time stamp.
        let host_time = match timestamp {
            0 => arrival,
            ahead if ahead > arrival + tenth_of_a_second() => arrival,
            time => time,
        };
        self.activity.at.fetch_max(host_time, Relaxed);
        for word in voices(words) {
            let Some((channel, message)) = voice(word) else {
                continue;
            };
            if !matches!(message, Message::NoteOff { .. }) {
                self.activity.word.store(word, Relaxed);
            }
            self.channels[channel as usize].track(message);
            (self.callback)(MidiEvent {
                source: self.id,
                host_time,
                channel,
                message,
            });
        }
    }

    fn release(&self) {
        // Stop new deliveries before waiting for an already accepted list.
        // Only the control thread waits. The receive thread never takes a lock.
        self.in_flight.fetch_or(CLOSED, AcqRel);
        while self.in_flight.load(Acquire) != CLOSED {
            std::thread::yield_now();
        }
        // After the last note, even if that was sent ahead of time.
        let host_time = now().max(self.activity.at.load(Relaxed));
        for (index, state) in self.channels.iter().enumerate() {
            let send = |message| {
                (self.callback)(MidiEvent {
                    source: self.id,
                    host_time,
                    channel: index as u8,
                    message,
                })
            };
            let mut pedal_off = state.sustain.load(Relaxed);
            for (key, count) in state.held.iter().enumerate() {
                for _ in 0..count.load(Relaxed) {
                    pedal_off = true;
                    send(Message::NoteOff {
                        key: key as u8,
                        velocity: 0,
                    });
                }
            }
            if state.sostenuto.load(Relaxed) {
                send(Message::Control {
                    controller: 66,
                    value: 0,
                });
            }
            if state.bent.load(Relaxed) {
                send(Message::PitchBend(0));
            }
            if pedal_off {
                send(Message::Control {
                    controller: 64,
                    value: 0,
                });
            }
        }
    }
}

pub(super) struct Connection {
    endpoint: MIDIEndpointRef,
    port: MIDIPortRef,
    receiver: Arc<Receiver>,
}

impl Connection {
    pub fn connect(
        client: MIDIClientRef,
        endpoint: MIDIEndpointRef,
        id: InputId,
        callback: Callback,
        activity: Arc<Activity>,
    ) -> Result<Self, i32> {
        // One port per source keeps the connection alive through the block,
        // even if CoreMIDI delivers a stale packet after a rapid reconnect.
        let receiver = Arc::new(Receiver::new(id, callback, activity));
        let port = create_port(client, &receiver)?;
        // SAFETY: the block captures the source so the connection needs no context.
        let status = unsafe { MIDIPortConnectSource(port, endpoint, ptr::null_mut()) };
        if status != 0 {
            // SAFETY: this port was just created and is still ours.
            unsafe { MIDIPortDispose(port) };
            return Err(status);
        }
        Ok(Self {
            endpoint,
            port,
            receiver,
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.receiver.release();
        // SAFETY: we own this port. An endpoint already removed by the
        // server may return an error, but the port still needs disposing.
        unsafe {
            MIDIPortDisconnectSource(self.port, self.endpoint);
            MIDIPortDispose(self.port);
        }
    }
}

// The binding exposes MIDIReceiveBlock as a pointer, with no constructor.
// Apple Blocks ABI for a stack block with one captured Arc. CoreMIDI copies it
// for the port. The runtime calls dispose when the last copy goes away.
#[repr(C)]
struct ReceiveBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const Self, NonNull<MIDIEventList>, *mut c_void),
    descriptor: &'static Descriptor,
    receiver: *const Receiver,
}

#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
    copy: unsafe extern "C" fn(*mut ReceiveBlock, *const ReceiveBlock),
    dispose: unsafe extern "C" fn(*const ReceiveBlock),
}

unsafe extern "C" fn copy_block(_: *mut ReceiveBlock, source: *const ReceiveBlock) {
    // SAFETY: the runtime bit-copied a live block. Give that copy its own count.
    unsafe { Arc::increment_strong_count((*source).receiver) };
}

unsafe extern "C" fn dispose_block(block: *const ReceiveBlock) {
    // SAFETY: balances copy_block once for each heap block.
    unsafe { Arc::decrement_strong_count((*block).receiver) };
}

fn create_port(client: MIDIClientRef, receiver: &Arc<Receiver>) -> Result<MIDIPortRef, i32> {
    unsafe extern "C" {
        static _NSConcreteStackBlock: [*const c_void; 32];
    }
    static DESCRIPTOR: Descriptor = Descriptor {
        reserved: 0,
        size: size_of::<ReceiveBlock>(),
        copy: copy_block,
        dispose: dispose_block,
    };
    let mut block = ReceiveBlock {
        isa: (&raw const _NSConcreteStackBlock).cast(),
        flags: 1 << 25, // BLOCK_HAS_COPY_DISPOSE
        reserved: 0,
        invoke: receive,
        descriptor: &DESCRIPTOR,
        receiver: Arc::into_raw(receiver.clone()),
    };
    let mut port = 0;
    // SAFETY: valid out pointer and stack block with the MIDIReceiveBlock
    // signature. The stack block owns a count until the call returns.
    let status = unsafe {
        MIDIInputPortCreateWithProtocol(
            client,
            &CFString::from_static_str("Moss input"),
            MIDIProtocolID::Protocol_1_0,
            NonNull::from(&mut port),
            (&raw mut block).cast(),
        )
    };
    // SAFETY: balances into_raw for the stack block, including on error.
    drop(unsafe { Arc::from_raw(block.receiver) });
    if status == 0 { Ok(port) } else { Err(status) }
}

unsafe extern "C" fn receive(
    block: *const ReceiveBlock,
    list: NonNull<MIDIEventList>,
    _: *mut c_void,
) {
    // SAFETY: the calling block holds a strong count throughout this invocation.
    let receiver = unsafe { &*(*block).receiver };
    if receiver.in_flight.fetch_add(1, Acquire) & CLOSED == 0 {
        // Don't unwind through CoreMIDI if a caller's callback panics.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: CoreMIDI supplies a complete list valid until we return.
            unsafe { visit_packets(list, |time, words| receiver.packet(time, words)) };
        }));
    }
    receiver.in_flight.fetch_sub(1, Release);
}

unsafe fn visit_packets(list: NonNull<MIDIEventList>, mut visit: impl FnMut(u64, &[u32])) {
    // SAFETY: the caller provides a valid CoreMIDI list. Read only the headers
    // and wordCount words. Neither struct's nominal array length describes its
    // actual storage. The next packet starts immediately after the last word.
    unsafe {
        let list = list.as_ptr();
        let mut packet = (&raw const (*list).packet).cast::<MIDIEventPacket>();
        for _ in 0..(*list).numPackets {
            let count = (*packet).wordCount as usize;
            let words = (&raw const (*packet).words).cast::<u32>();
            visit(
                (*packet).timeStamp,
                std::slice::from_raw_parts(words, count),
            );
            packet = words.add(count).cast();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn variable_length_packets_preserve_boundaries_and_unaligned_timestamps() {
        // A two-word packet puts the second timestamp on a four-byte boundary.
        // CoreMIDI permits more than 64 words in dynamically sized packets.
        let mut list = vec![1u32, 2, 17, 0, 2, 0x2090_0040, 0x2080_0000, 18, 1, 67];
        list.extend([0x20c0_2300; 67]);
        let ptr = NonNull::from(&mut list[..]).cast::<MIDIEventList>();
        let mut packets = Vec::new();
        // SAFETY: this buffer holds the list header followed by two complete
        // packets in native (little-endian) word order, aligned to four bytes.
        unsafe {
            visit_packets(ptr, |time, words| packets.push((time, words.to_vec())));
        }
        assert_eq!(
            packets,
            [
                (17, vec![0x2090_0040, 0x2080_0000]),
                ((1 << 32) + 18, vec![0x20c0_2300; 67])
            ]
        );
    }

    #[test]
    fn release_only_outstanding_keys_and_pedals_on_each_channel() {
        let (send, events) = mpsc::channel();
        let receiver = Receiver::new(
            -7,
            Arc::new(move |event| send.send(event).unwrap()),
            Arc::default(),
        );
        receiver.packet(
            0,
            &[
                0x2080_7f00, // stray off
                0x2090_7f20,
                0x2090_7f20, // two outstanding attacks on one key
                0x2090_0040,
                0x2090_0000, // released by zero velocity
                0x20b1_407f,
                0x2091_3c40,
                0x2081_3c40, // sustained after release
                0x20b2_407f,
                0x20b2_7900, // reset controllers
                0x2093_3c40,
                0x20b3_7b00, // all notes off
                0x209f_3c40,
            ],
        );
        let before = events.try_iter().collect::<Vec<_>>();
        assert_eq!(before.len(), 13);
        let arrival = receiver.activity.at.load(Relaxed);
        assert_ne!(arrival, 0);
        assert!(before.iter().all(|e| e.host_time == arrival));
        receiver.release();
        let releases = events
            .try_iter()
            .map(|e| {
                assert_eq!(e.source, -7);
                assert!(e.host_time >= arrival);
                (e.channel, e.message)
            })
            .collect::<Vec<_>>();
        let off = |key| Message::NoteOff { key, velocity: 0 };
        let pedal = Message::Control {
            controller: 64,
            value: 0,
        };
        assert_eq!(
            releases,
            [
                (0, off(127)),
                (0, off(127)),
                (0, pedal),
                (1, pedal),
                (15, off(60)),
                (15, pedal)
            ]
        );
    }

    fn capture() -> (Receiver, mpsc::Receiver<MidiEvent>) {
        let (send, events) = mpsc::channel();
        (
            Receiver::new(7, Arc::new(move |e| send.send(e).unwrap()), Arc::default()),
            events,
        )
    }

    #[test]
    fn a_bad_future_timestamp_cannot_put_a_key_after_its_release() {
        let (receiver, events) = capture();
        receiver.packet(u64::MAX, &[0x2090_3c40]);
        receiver.release();
        let note = events.try_recv().unwrap();
        let release = events.try_recv().unwrap();
        assert!(note.host_time > 0 && note.host_time <= release.host_time);
        assert_eq!(note.host_time, receiver.activity.at.load(Relaxed));
    }

    #[test]
    fn a_note_sent_a_little_early_keeps_its_time() {
        let (receiver, events) = capture();
        let soon = now() + tenth_of_a_second() / 2;
        receiver.packet(soon, &[0x2090_3c40]);
        receiver.release();
        assert_eq!(events.try_recv().unwrap().host_time, soon);
        assert!(events.try_recv().unwrap().host_time >= soon);
    }

    #[test]
    fn removing_a_bent_keyboard_returns_the_instrument_to_pitch() {
        let (receiver, events) = capture();
        receiver.packet(
            17,
            &[
                0x20e5_7f7f,
                0x20e6_0000,
                0x20e6_0040,
                0x20e7_0000,
                0x20b7_7900,
            ],
        );
        assert_eq!(events.try_iter().count(), 5);
        receiver.release();
        let resets: Vec<_> = events.try_iter().map(|e| (e.channel, e.message)).collect();
        assert_eq!(resets, [(5, Message::PitchBend(0))]);
    }

    #[test]
    fn held_sostenuto_cannot_outlive_the_keyboard() {
        let (receiver, events) = capture();
        receiver.packet(
            17,
            &[
                0x2090_3c40,
                0x20b0_427f,
                0x2080_3c00,
                0x20b1_427f,
                0x20b1_4200,
            ],
        );
        assert_eq!(events.try_iter().count(), 5);
        receiver.release();
        let resets: Vec<_> = events.try_iter().map(|e| (e.channel, e.message)).collect();
        assert_eq!(
            resets,
            [(
                0,
                Message::Control {
                    controller: 66,
                    value: 0
                }
            )]
        );
    }

    #[test]
    fn interleaved_system_packets_do_not_change_the_note_stream() {
        let (receiver, events) = capture();
        let mut seed = 0x0357d135u32;
        for _ in 0..256 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let key = (seed >> 25) as u8;
            let k = u32::from(key) << 8;
            receiver.packet(
                1,
                &[
                    0x2093_0040 | k,
                    0x10f8_0000,
                    0x3006_0102,
                    0x2093_4040,
                    0x10fe_0000,
                    0x2093_0000 | k,
                ],
            );
            for message in [
                Message::NoteOn { key, velocity: 64 },
                Message::NoteOff { key, velocity: 0 },
            ] {
                assert_eq!(events.try_recv().unwrap().message, message);
            }
        }
        receiver.release();
        assert!(events.try_recv().is_err());
    }
}

//! Take the MIDI that an Audio Unit sends.

use objc2_audio_toolbox::*;
use objc2_core_audio_types::AudioTimeStamp;
use objc2_core_foundation::{CFArray, CFRetained};
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use super::callbacks::Block;
use super::property::{GLOBAL, get, set};

/// `AUMIDIOutputCallbackStruct`, without the bindings of Core MIDI.
#[repr(C)]
#[derive(Clone, Copy)]
struct Callback {
    call: unsafe extern "C-unwind" fn(
        *mut c_void,
        *const AudioTimeStamp,
        u32,
        list: *const u8,
    ) -> i32,
    data: *mut c_void,
}

/// Before the unit is initialized. Returns whether it has an output.
pub(super) fn install(block: *mut Block, unit: AudioUnit) -> bool {
    let names = get(
        unit,
        kAudioUnitProperty_MIDIOutputCallbackInfo,
        0,
        ptr::null_mut::<CFArray>(),
    );
    let Some(names) = names.and_then(NonNull::new) else {
        return false;
    };
    // SAFETY: a list of names, which now belongs to the host.
    let names = unsafe { CFRetained::from_raw(names) };
    let data = block.cast();
    let callback = Callback { call: take, data };
    names.count() > 0
        && set(
            unit,
            kAudioUnitProperty_MIDIOutputCallback,
            GLOBAL,
            callback,
        ) == 0
}

unsafe extern "C-unwind" fn take(
    data: *mut c_void,
    _: *const AudioTimeStamp,
    output: u32,
    list: *const u8,
) -> i32 {
    if output != 0 || list.is_null() {
        // No device behind this one gets it.
        return 0;
    }
    // SAFETY: called while the unit gets its notes or renders, with the current block as
    // context, and with a `MIDIPacketList` that is valid for this call.
    unsafe {
        let block = &mut *data.cast::<Block>();
        for_each_packet(list, |time, bytes| {
            // Rather at the edge of the block than lost, because it can be a release.
            let last = block.frames.saturating_sub(1) as u64;
            let offset = block.start + time.min(last) as u32;
            for message in messages(bytes) {
                if let Some(event) = crate::midi::event(offset, message) {
                    block.sent.push(event);
                }
            }
        });
    }
    0
}

/// # Safety
///
/// `list` is a complete `MIDIPacketList`.
unsafe fn for_each_packet(list: *const u8, mut packet: impl FnMut(u64, &[u8])) {
    // The number of packets, and then each one: its time, how many bytes it has, and
    // these bytes. Nothing is aligned to more than four bytes.
    const TIME: usize = 0;
    const LENGTH: usize = 8;
    const BYTES: usize = 10;
    // SAFETY: see above.
    unsafe {
        let count = list.cast::<u32>().read_unaligned();
        let mut next = list.add(4);
        for _ in 0..count {
            let time = next.add(TIME).cast::<u64>().read_unaligned();
            let length = usize::from(next.add(LENGTH).cast::<u16>().read_unaligned());
            packet(time, std::slice::from_raw_parts(next.add(BYTES), length));
            let end = BYTES + length;
            next = next.add(match cfg!(target_arch = "aarch64") {
                true => end.next_multiple_of(4),
                false => end,
            });
        }
    }
}

/// The channel messages in a packet.
fn messages(bytes: &[u8]) -> impl Iterator<Item = [u8; 3]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        loop {
            let (&status, data) = rest.split_first()?;
            rest = data;
            let length = match status {
                0x80..=0xbf | 0xe0..=0xef => 2,
                0xc0..=0xdf => 1,
                // Data of something else, or a message for the whole system.
                _ => continue,
            };
            let (data, others) = data.split_at_checked(length)?;
            rest = others;
            return Some([status, data[0], data.get(1).copied().unwrap_or(0)]);
        }
    })
}

#[test]
fn packets_can_hold_several_messages_and_others_between_them() {
    let mut list = 3u32.to_ne_bytes().to_vec();
    let packets: [(u64, &[u8]); 3] = [
        (5, &[0x90, 60, 100]),
        (7, &[0xf0, 1, 2, 3, 0xf7, 0xc1, 9, 0xd2, 64, 0x81, 60, 0]),
        (9, &[0xb0, 64]),
    ];
    for (time, bytes) in packets {
        list.extend(time.to_ne_bytes());
        list.extend((bytes.len() as u16).to_ne_bytes());
        list.extend(bytes);
        while cfg!(target_arch = "aarch64") && !list.len().is_multiple_of(4) {
            list.push(0xee);
        }
    }
    let mut found = Vec::new();
    // SAFETY: built like one of the system.
    unsafe {
        for_each_packet(list.as_ptr(), |time, bytes| {
            found.extend(messages(bytes).map(|message| (time, message)));
        });
    }
    assert_eq!(
        found,
        [
            (5, [0x90, 60, 100]),
            (7, [0xc1, 9, 0]),
            (7, [0xd2, 64, 0]),
            (7, [0x81, 60, 0]),
        ]
    );
}

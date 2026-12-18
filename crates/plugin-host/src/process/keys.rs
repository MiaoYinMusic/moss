//! A single producer (the editor) and a single consumer (the app).

use std::sync::atomic::{
    AtomicU8, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

const CAPACITY: usize = 32;
const MAX_BYTES: usize = 16;

/// A key-down event from a plugin editor. Treat it as untrusted input and
/// dispatch only shortcuts that Moss allows from a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    /// macOS virtual key code.
    pub key_code: u16,
    /// Characters produced by the event, up to 16 UTF-8 bytes.
    pub characters: String,
    /// Device-independent NSEvent flags (Shift, Control, Option, Command
    /// are bits 17 through 20 respectively).
    pub modifiers: u32,
}

#[repr(C)]
pub(crate) struct KeyQueue {
    read: AtomicU32,
    written: AtomicU32,
    entries: [Entry; CAPACITY],
}

#[repr(C)]
struct Entry {
    code: AtomicU32,
    modifiers: AtomicU32,
    length: AtomicU32,
    text: [AtomicU8; MAX_BYTES],
}

impl KeyQueue {
    /// Drop a new press if the app hasn't caught up.
    pub fn push(&self, key: &KeyPress) {
        let written = self.written.load(Relaxed);
        if written.wrapping_sub(self.read.load(Acquire)) >= CAPACITY as u32
            || key.characters.len() > MAX_BYTES
        {
            return;
        }
        let slot = &self.entries[written as usize % CAPACITY];
        slot.code.store(key.key_code.into(), Relaxed);
        slot.modifiers.store(key.modifiers, Relaxed);
        slot.length.store(key.characters.len() as u32, Relaxed);
        for (byte, value) in slot.text.iter().zip(key.characters.bytes()) {
            byte.store(value, Relaxed);
        }
        self.written.store(written.wrapping_add(1), Release);
    }

    pub fn take(&self) -> Vec<KeyPress> {
        let read = self.read.load(Relaxed);
        let end = self.written.load(Acquire);
        let mut keys = Vec::new();
        // Snapshot both counters and cap the work even if the child corrupts them.
        let count = end.wrapping_sub(read);
        if count <= CAPACITY as u32 {
            for i in 0..count {
                let slot = &self.entries[read.wrapping_add(i) as usize % CAPACITY];
                if let Some(key) = slot.decode() {
                    keys.push(key);
                }
            }
        }
        self.read.store(end, Release);
        keys
    }
}

impl Entry {
    fn decode(&self) -> Option<KeyPress> {
        let code = self.code.load(Relaxed);
        let modifiers = self.modifiers.load(Relaxed);
        if code > 127 || modifiers & !0xff0000 != 0 {
            return None;
        }
        let bytes = self.text.get(..self.length.load(Relaxed) as usize)?;
        let characters = String::from_utf8(bytes.iter().map(|b| b.load(Relaxed)).collect()).ok()?;
        Some(KeyPress {
            key_code: code as u16,
            characters,
            modifiers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::shared_memory::SharedMemory;

    fn press(code: u16) -> KeyPress {
        KeyPress {
            key_code: code,
            characters: "音".into(),
            modifiers: 1 << 20,
        }
    }

    #[test]
    fn bounded_and_ordered_even_at_wraparound() {
        let memory = SharedMemory::for_test();
        let queue = &memory.keys;
        queue.read.store(u32::MAX, Relaxed);
        queue.written.store(u32::MAX, Relaxed);
        for code in 0..=CAPACITY {
            queue.push(&press(code as u16));
        }
        assert!(queue.take().into_iter().eq((0..CAPACITY as u16).map(press)));
        assert!(queue.take().is_empty());
        queue.push(&press(12));
        assert_eq!(queue.take(), [press(12)]);
    }

    #[test]
    fn rejects_damaged_counters_lengths_text_and_keys() {
        let memory = SharedMemory::for_test();
        let queue = &memory.keys;
        queue.written.store(u32::MAX, Relaxed);
        assert!(queue.take().is_empty());
        queue.push(&press(0));
        queue.entries[CAPACITY - 1].length.store(u32::MAX, Relaxed);
        queue.push(&press(1));
        queue.entries[0].text[0].store(0xff, Relaxed);
        queue.push(&press(128));
        queue.push(&press(2));
        queue.entries[2].modifiers.store(u32::MAX, Relaxed);
        queue.push(&press(3));
        assert_eq!(queue.take(), [press(3)]);
    }
}

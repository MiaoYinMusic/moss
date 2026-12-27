//! Decode MIDI packets into events.

use super::InputId;

/// A MIDI 1.0 channel voice event. Data bytes are in 0..=127.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MidiEvent {
    pub source: InputId,
    /// Nonzero mach_absolute_time ticks, in the same clock as CoreAudio.
    pub host_time: u64,
    /// Zero-based, 0..16.
    pub channel: u8,
    pub message: Message,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    NoteOn {
        key: u8,
        velocity: u8,
    },
    NoteOff {
        key: u8,
        velocity: u8,
    },
    PolyPressure {
        key: u8,
        pressure: u8,
    },
    Control {
        controller: u8,
        value: u8,
    },
    ProgramChange(u8),
    ChannelPressure(u8),
    /// Signed displacement from centre, -8192..=8191.
    PitchBend(i16),
}

/// What one of the [`words`] says, and on which channel.
pub(crate) fn voice(word: u32) -> Option<(u8, Message)> {
    let [_, status, a, b] = word.to_be_bytes();
    if a > 127 || (b > 127 && !matches!(status >> 4, 12 | 13)) {
        return None;
    }
    let message = match status >> 4 {
        8 => Message::NoteOff {
            key: a,
            velocity: b,
        },
        9 if b == 0 => Message::NoteOff {
            key: a,
            velocity: 0,
        },
        9 => Message::NoteOn {
            key: a,
            velocity: b,
        },
        10 => Message::PolyPressure {
            key: a,
            pressure: b,
        },
        11 => Message::Control {
            controller: a,
            value: b,
        },
        12 => Message::ProgramChange(a),
        13 => Message::ChannelPressure(a),
        14 => Message::PitchBend((i16::from(b) << 7 | i16::from(a)) - 8192),
        _ => return None,
    };
    Some((status & 15, message))
}

/// CoreMIDI delivers native-endian UMP words. Even reserved types have a
/// defined width. Skipping just one word could play notes from a SysEx payload.
///
/// Returns those that [`voice`] understands.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn voices(mut words: &[u32]) -> impl Iterator<Item = u32> {
    const WIDTH: [usize; 16] = [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4];
    std::iter::from_fn(move || {
        while let Some(&word) = words.first() {
            let kind = (word >> 28) as usize;
            words = words.get(WIDTH[kind]..)?;
            if kind == 2 && voice(word).is_some() {
                return Some(word);
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::{Message::*, *};

    fn messages(words: &[u32]) -> impl Iterator<Item = (u8, Message)> {
        voices(words).filter_map(voice)
    }

    #[test]
    fn channel_voice_and_zero_velocity() {
        let words = [
            0x2090_3c7f,
            0x2f9f_3c00,
            0x2081_3d34,
            0x20a2_3e2b,
            0x20b3_407f,
            0x20c4_0700,
            0x20d5_5200,
            0x20e6_0000,
            0x20e7_0040,
            0x20e8_7f7f,
            0x20e9_0140,
        ];
        assert_eq!(
            messages(&words).collect::<Vec<_>>(),
            [
                (
                    0,
                    NoteOn {
                        key: 60,
                        velocity: 127
                    }
                ),
                (
                    15,
                    NoteOff {
                        key: 60,
                        velocity: 0
                    }
                ),
                (
                    1,
                    NoteOff {
                        key: 61,
                        velocity: 52
                    }
                ),
                (
                    2,
                    PolyPressure {
                        key: 62,
                        pressure: 43
                    }
                ),
                (
                    3,
                    Control {
                        controller: 64,
                        value: 127
                    }
                ),
                (4, ProgramChange(7)),
                (5, ChannelPressure(82)),
                (6, PitchBend(-8192)),
                (7, PitchBend(0)),
                (8, PitchBend(8191)),
                (9, PitchBend(1)),
            ]
        );
    }

    #[test]
    fn skips_whole_packets_including_reserved_types_and_truncated_tails() {
        let note = 0x2090_3c40;
        for (kind, width) in [
            (0, 1),
            (1, 1),
            (3, 2),
            (4, 2),
            (5, 4),
            (6, 1),
            (7, 1),
            (8, 2),
            (9, 2),
            (10, 2),
            (11, 3),
            (12, 3),
            (13, 4),
            (14, 4),
            (15, 4),
        ] {
            let mut words = [note; 5];
            words[0] = kind << 28;
            assert_eq!(messages(&words[..=width]).count(), 1);
            for len in 0..=width {
                assert_eq!(messages(&words[..len]).next(), None);
            }
        }
    }

    #[test]
    fn bad_data_and_non_voice_status_do_not_hide_the_next_message() {
        let words = [
            0x2090_8000,
            0x2090_01ff,
            0x20ef_7f80,
            0x20d0_8100,
            0x20f8_0000,
            0x2000_0000,
            0x10f8_0000,
            0x20cb_7f00,
        ];
        assert_eq!(
            messages(&words).collect::<Vec<_>>(),
            [(11, ProgramChange(127))]
        );
    }
}

//! Standard MIDI files. All positions are absolute ticks at the file's division.
//! Each track is separated by MIDI channel in both formats.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

#[cfg(target_os = "macos")]
use objc2_core_foundation::{CFString, CFStringEncodings};

use crate::{MediaError, Pending, file_sync};

type Result<T> = std::result::Result<T, MediaError>;
const DAMAGED: MediaError = MediaError::Invalid(
    "This MIDI file is incomplete or damaged. Try exporting it again as format 0 or 1.",
);
const LARGE: MediaError = MediaError::Invalid("This MIDI file is too large. Import it in parts.");
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DELTA: u64 = 0x0fff_ffff;

#[derive(Debug, Default, PartialEq)]
pub struct Song {
    pub division: u16,
    /// Tick and microseconds per quarter note.
    pub tempos: Vec<(u64, u32)>,
    /// Tick, numerator and denominator exponent (2 means quarter notes).
    pub signatures: Vec<(u64, u8, u8)>,
    /// Tick, signed number of sharps (negative for flats) and minor mode.
    pub keys: Vec<(u64, i8, bool)>,
    pub unsupported_keys: usize,
    pub tracks: Vec<Track>,
    pub program_changes: usize,
    pub key_pressures: usize,
    pub sysex_packets: usize,
    /// Announced by the file, but not in it. Part of it may have been lost.
    pub missing_tracks: usize,
}

#[derive(Debug, Default, PartialEq)]
pub struct Track {
    pub name: String,
    pub end: u64,
    pub notes: Vec<Note>,
    pub controls: Vec<(u64, Control)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub start: u64,
    pub end: u64,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Controller(u8, u8),
    Pressure(u8),
    /// -8192 through 8191.
    PitchBend(i16),
}

pub fn read(path: &Path) -> Result<Song> {
    read_until_cancelled(path, || false)
}

pub fn read_until_cancelled(path: &Path, cancelled: impl Fn() -> bool) -> Result<Song> {
    // Limit actual bytes read even if the file grows under us.
    let mut input = File::open(path)?.take(MAX_BYTES + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0; 32768];
    loop {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    parse_bytes(&bytes, &cancelled)
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        self.0.split_off(..count).ok_or(DAMAGED)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn data(&mut self) -> Result<u8> {
        let byte = self.byte()?;
        if byte >= 128 {
            return Err(DAMAGED);
        }
        Ok(byte)
    }

    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes([self.byte()?, self.byte()?]))
    }

    fn variable(&mut self) -> Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = self.byte()?;
            value = (value << 7) | u32::from(byte & 127);
            if byte < 128 {
                return Ok(value);
            }
        }
        Err(DAMAGED)
    }

    fn payload(&mut self) -> Result<&'a [u8]> {
        let length = self.variable()?;
        self.take(length as usize)
    }

    fn chunk(&mut self) -> Result<(&'a [u8], Input<'a>)> {
        let tag = self.take(4)?;
        let length = (u32::from(self.word()?) << 16) | u32::from(self.word()?);
        Ok((tag, Input(self.take(length as usize)?)))
    }
}

pub fn parse(bytes: &[u8]) -> Result<Song> {
    parse_bytes(bytes, &|| false)
}

fn parse_bytes(bytes: &[u8], cancelled: &dyn Fn() -> bool) -> Result<Song> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(LARGE);
    }
    let mut input = Input(bytes);
    let (tag, mut header) = input.chunk()?;
    if tag != b"MThd" {
        return Err(DAMAGED);
    }
    let format = header.word()?;
    let announced = header.word()?;
    let division = header.word()?;
    if format > 1 {
        return Err(MediaError::Invalid(
            "Moss cannot read format 2 or newer MIDI files. Export as format 0 or 1.",
        ));
    }
    if division & 0x8000 != 0 {
        return Err(MediaError::Invalid(
            "Moss cannot read SMPTE timing. Export with ticks per quarter note.",
        ));
    }
    if division == 0 {
        return Err(DAMAGED);
    }

    let mut song = Song {
        division,
        ..Song::default()
    };
    // Bound decoded work too. Never reserve space based on a declared length.
    let mut remaining = 1_000_000_usize;
    let mut names_left = MAX_BYTES as usize;
    let mut found = 0;
    // Writers sometimes forget the conductor in the count. Trust the chunks.
    while !input.0.is_empty() {
        let track = input.0.starts_with(b"MTrk") || b"MTrk".starts_with(input.0);
        let (tag, data) = match input.chunk() {
            Ok(chunk) => chunk,
            // Allow trailing junk, but never a truncated track.
            Err(_) if found > 0 && !track => break,
            Err(error) => return Err(error),
        };
        if tag == b"MTrk" {
            found += 1;
            parse_track(data, &mut song, &mut remaining, &mut names_left, cancelled)?;
        }
    }
    if found == 0 {
        return Err(DAMAGED);
    }
    song.missing_tracks = usize::from(announced).saturating_sub(found);
    song.tempos.sort_by_key(|t| t.0);
    song.signatures.sort_by_key(|s| s.0);
    song.keys.sort_by_key(|k| k.0);
    Ok(song)
}

#[cfg(not(target_os = "macos"))]
fn track_name(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    }
    .trim_matches('\0')
    .to_owned()
}

#[cfg(target_os = "macos")]
fn track_name(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.trim_matches('\0').to_owned();
    }
    let decode = |encoding: CFStringEncodings| {
        // SAFETY: None selects the default allocator. CF copies the bounded slice.
        unsafe {
            CFString::with_bytes(
                None,
                bytes.as_ptr(),
                bytes.len() as isize,
                encoding.0 as u32,
                false,
            )
        }
        .map(|s| s.to_string())
    };
    // Most Shift-JIS pairs also decode as GB18030. Prefer Japanese for
    // its common lead bytes, Chinese over a string of half-width kana.
    let japanese = CFStringEncodings::ShiftJIS;
    let chinese = CFStringEncodings::GB_18030_2000;
    let legacy = if bytes.iter().any(|b| (0x81..=0x9f).contains(b)) {
        decode(japanese).or_else(|| decode(chinese))
    } else if bytes
        .windows(2)
        .any(|pair| pair[0] >= 0x80 && pair[1] >= 0x80)
    {
        decode(chinese).or_else(|| decode(japanese))
    } else {
        // An isolated accented letter can otherwise swallow the next letter.
        None
    };
    legacy
        .unwrap_or_else(|| bytes.iter().copied().map(char::from).collect())
        .trim_matches('\0')
        .to_owned()
}

// True only at End of Track. All lengths have already been checked against
// the remaining bytes of this chunk.
fn meta(
    tick: u64,
    kind: u8,
    data: &[u8],
    name: &mut Option<String>,
    song: &mut Song,
) -> Result<bool> {
    match (kind, data) {
        (0x2f, []) => return Ok(true),
        (0x03, text) if name.is_none() => {
            if text.len() > 65535 {
                return Err(LARGE);
            }
            *name = Some(track_name(text));
        }
        (0x51, [a, b, c]) => {
            let tempo = u32::from_be_bytes([0, *a, *b, *c]);
            if tempo == 0 {
                return Err(DAMAGED);
            }
            song.tempos.push((tick, tempo));
        }
        (0x58, [beats, power, _, _]) => song.signatures.push((tick, *beats, *power)),
        (0x59, [sf, mi]) if (-7..=7).contains(&(*sf as i8)) && *mi <= 1 => {
            song.keys.push((tick, *sf as i8, *mi == 1));
        }
        (0x59, _) => song.unsupported_keys += 1,
        (0x2f | 0x51 | 0x58, _) => return Err(DAMAGED),
        _ => {}
    }
    Ok(false)
}

fn parse_track(
    mut input: Input<'_>,
    song: &mut Song,
    remaining: &mut usize,
    names_left: &mut usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    let mut name = None;
    let mut tracks = BTreeMap::<u8, Track>::new();
    let mut down = BTreeMap::<(u8, u8), (usize, bool)>::new();
    let mut running = None;
    let mut tick = 0_u64;
    while !input.0.is_empty() {
        if remaining.is_multiple_of(1024) && cancelled() {
            return Err(MediaError::Cancelled);
        }
        *remaining = remaining.checked_sub(1).ok_or(LARGE)?;
        tick += u64::from(input.variable()?);
        let status = match input.0.first() {
            Some(0..=127) => running.ok_or(DAMAGED)?,
            _ => input.byte()?,
        };
        match status {
            0xff => {
                let kind = input.data()?;
                let data = input.payload()?;
                if meta(tick, kind, data, &mut name, song)? {
                    break;
                }
            }
            0xf0 | 0xf7 => {
                running = None;
                input.payload()?;
                song.sysex_packets += 1;
            }
            0x80..=0xef => {
                running = Some(status);
                let channel = status & 15;
                let track = tracks.entry(channel).or_default();
                let a = input.data()?;
                match status >> 4 {
                    8 | 9 => {
                        let velocity = input.data()?;
                        let strike = status >> 4 == 9 && velocity > 0;
                        let mut retrigger = false;
                        if let Some((i, replaced)) = down.remove(&(channel, a)) {
                            let note = &mut track.notes[i];
                            // Some writers put the old release just after the new
                            // strike. Consume that release once, on this tick only.
                            if !strike && replaced && note.start == tick {
                                down.insert((channel, a), (i, false));
                                continue;
                            }
                            note.end = tick;
                            retrigger = note.start < tick;
                        }
                        if strike {
                            down.insert((channel, a), (track.notes.len(), retrigger));
                            track.notes.push(Note {
                                start: tick,
                                end: tick,
                                key: a,
                                velocity,
                            });
                        }
                    }
                    10 => {
                        input.data()?;
                        song.key_pressures += 1;
                    }
                    11 => track
                        .controls
                        .push((tick, Control::Controller(a, input.data()?))),
                    12 => song.program_changes += 1,
                    13 => track.controls.push((tick, Control::Pressure(a))),
                    _ => {
                        let bend = (i16::from(input.data()?) << 7 | i16::from(a)) - 8192;
                        track.controls.push((tick, Control::PitchBend(bend)));
                    }
                }
            }
            _ => return Err(DAMAGED),
        }
    }
    for ((channel, _), (i, _)) in down {
        if let Some(track) = tracks.get_mut(&channel) {
            track.notes[i].end = tick;
        }
    }
    tracks.retain(|_, track| !track.notes.is_empty() || !track.controls.is_empty());
    let split = tracks.values().filter(|t| !t.notes.is_empty()).count() > 1;
    let name = name.unwrap_or_default();
    for (channel, mut track) in tracks {
        track.name.clone_from(&name);
        if split {
            if !name.is_empty() {
                track.name.push(' ');
            }
            track.name.push_str(&format!("Ch {}", channel + 1));
        }
        // A long name can be copied onto as many as sixteen parts.
        *names_left = names_left.checked_sub(track.name.len()).ok_or(LARGE)?;
        track.end = tick;
        song.tracks.push(track);
    }
    Ok(())
}

/// Format 1, with a conductor track and one MIDI channel per musical track
/// (reused after fifteen). Sync the entire file before publishing it.
pub fn write(path: &Path, song: &Song) -> Result<()> {
    prepare_write(path, song)?.publish(path)?;
    Ok(())
}

/// Write to a new name. A file already there must be chosen explicitly to replace it.
pub fn write_new(path: &Path, song: &Song) -> Result<()> {
    Pending::check_absent(path)?;
    prepare_write(path, song)?.publish_new(path)?;
    Ok(())
}

fn prepare_write(path: &Path, song: &Song) -> Result<Pending> {
    let mut pending = Pending::new(path.parent().unwrap_or(Path::new(".")))?;
    encode(&mut pending.file, song)?;
    file_sync::sync(&pending.file)?;
    Ok(pending)
}

fn encode(mut out: impl Write, song: &Song) -> Result<()> {
    let count = u16::try_from(song.tracks.len() + 1).map_err(|_| LARGE)?;
    if !(1..=32767).contains(&song.division) {
        return Err(DAMAGED);
    }
    out.write_all(b"MThd\0\0\0\x06\0\x01")?;
    out.write_all(&count.to_be_bytes())?;
    out.write_all(&song.division.to_be_bytes())?;
    let mut events = Vec::new();
    for &(tick, tempo) in &song.tempos {
        if !(1..=0xffffff).contains(&tempo) {
            return Err(DAMAGED);
        }
        let [_, a, b, c] = tempo.to_be_bytes();
        events.push((tick, [0xff, 0x51, 3, a, b, c, 0]));
    }
    for &(tick, beats, power) in &song.signatures {
        events.push((tick, [0xff, 0x58, 4, beats, power, 24, 8]));
    }
    for &(tick, fifths, minor) in &song.keys {
        if !(-7..=7).contains(&fifths) {
            return Err(DAMAGED);
        }
        events.push((tick, [0xff, 0x59, 2, fifths as u8, u8::from(minor), 0, 0]));
    }
    events.sort_by_key(|e| e.0);
    let mut conductor = Chunk::default();
    for (tick, event) in events {
        conductor.at(tick)?;
        conductor.bytes.extend(&event[..3 + event[2] as usize]);
    }
    conductor.finish(&mut out, 0)?;
    for (index, track) in song.tracks.iter().enumerate() {
        // General MIDI players use channel 10 for drums.
        let channel = (index % 15) as u8;
        encode_track(&mut out, track, channel + u8::from(channel >= 9))?;
    }
    Ok(())
}

fn encode_track(out: &mut impl Write, track: &Track, channel: u8) -> Result<()> {
    let mut chunk = Chunk::default();
    chunk.bytes.extend([0, 0xff, 3]);
    variable(&mut chunk.bytes, track.name.len() as u64)?;
    chunk.bytes.extend(track.name.as_bytes());

    let mut events = Vec::new();
    for note in &track.notes {
        if note.key > 127 || !(1..=127).contains(&note.velocity) || note.end <= note.start {
            return Err(DAMAGED);
        }
        events.push((note.end, 0, [0x80 | channel, note.key, 0]));
        events.push((note.start, 2, [0x90 | channel, note.key, note.velocity]));
    }
    for &(tick, control) in &track.controls {
        let data = match control {
            Control::Controller(cc, value) if cc < 128 && value < 128 => {
                [0xb0 | channel, cc, value]
            }
            Control::Pressure(value) if value < 128 => [0xd0 | channel, value, 0],
            Control::PitchBend(bend @ -8192..=8191) => {
                let value = (bend + 8192) as u16;
                [0xe0 | channel, (value & 127) as u8, (value >> 7) as u8]
            }
            _ => return Err(DAMAGED),
        };
        events.push((tick, 1, data));
    }
    // At a retrigger, release first, then set controllers before striking.
    events.sort_by_key(|e| (e.0, e.1));
    for (tick, _, data) in events {
        chunk.at(tick)?;
        let count = if data[0] >> 4 == 13 { 2 } else { 3 };
        chunk.bytes.extend(&data[..count]);
    }
    chunk.finish(out, track.end)
}

#[derive(Default)]
struct Chunk {
    tick: u64,
    bytes: Vec<u8>,
}

impl Chunk {
    fn at(&mut self, tick: u64) -> Result<()> {
        variable(&mut self.bytes, tick - self.tick)?;
        self.tick = tick;
        Ok(())
    }

    fn finish(mut self, out: &mut impl Write, end: u64) -> Result<()> {
        self.at(end.max(self.tick))?;
        self.bytes.extend([0xff, 0x2f, 0]);
        let size = u32::try_from(self.bytes.len()).map_err(|_| LARGE)?;
        out.write_all(b"MTrk")?;
        out.write_all(&size.to_be_bytes())?;
        out.write_all(&self.bytes)?;
        Ok(())
    }
}

fn variable(bytes: &mut Vec<u8>, value: u64) -> Result<()> {
    if value > MAX_DELTA {
        return Err(MediaError::Invalid(
            "This MIDI interval is too long. Export a shorter selection.",
        ));
    }
    for shift in [21, 14, 7] {
        if value >> shift != 0 {
            bytes.push(((value >> shift) as u8) | 128);
        }
    }
    bytes.push((value & 127) as u8);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(format: u8, chunks: &[&[u8]]) -> Vec<u8> {
        let mut bytes = b"MThd\0\0\0\x06\0".to_vec();
        bytes.extend([format, 0, chunks.len() as u8, 1, 224]);
        for chunk in chunks {
            bytes.extend(b"MTrk");
            bytes.extend((chunk.len() as u32).to_be_bytes());
            bytes.extend(*chunk);
        }
        bytes
    }

    const MELODY: &[u8] = &[
        0, 0xff, 3, 3, b'K', b'e', b'y', 0, 0x90, 60, 101, 7, 60, 102, 3, 60, 0, 0, 0x91, 60, 103,
        0, 0xb1, 64, 127, 0, 11, 50, 0, 0xc1, 5, 0, 6, 0, 0xa1, 60, 55, 0, 0xff, 0x7f, 2, 0xff, 0,
        0, 0xf0, 3, 0xff, 1, 0xf7, 0, 0xf7, 0, 0x81, 0, 0xff, 0x2f, 0,
    ];
    const TIME: &[u8] = &[
        0, 0xff, 0x51, 3, 7, 0xa1, 0x20, 0, 0xff, 0x58, 4, 7, 3, 24, 8, 0, 0xff, 0x59, 2, 0xf9, 1,
        0, 0xff, 0x2f, 0,
    ];

    #[test]
    fn zero_separates_channels_retriggers_and_closes_unreleased_notes() {
        let song = parse(&file(0, &[MELODY])).unwrap();
        assert_eq!(song.division, 480);
        assert_eq!(song.tracks.len(), 2);
        let notes = |i: usize| {
            song.tracks[i]
                .notes
                .iter()
                .map(|n| (n.start, n.end, n.velocity))
                .collect::<Vec<_>>()
        };
        assert_eq!(notes(0), [(0, 7, 101), (7, 10, 102)]);
        assert_eq!(notes(1), [(10, 138, 103)]);
        assert_eq!(
            song.tracks[1].controls,
            [
                (10, Control::Controller(64, 127)),
                (10, Control::Controller(11, 50))
            ]
        );
        assert_eq!((song.program_changes, song.key_pressures), (2, 1));
    }

    #[test]
    fn one_separates_channels_and_reads_the_conductor() {
        let song = parse(&file(1, &[TIME, MELODY])).unwrap();
        assert_eq!(song.tracks.len(), 2);
        assert_eq!(song.tracks[0].notes.len(), 2);
        assert!(song.tracks[0].controls.is_empty());
        assert_eq!(song.tracks[1].notes.len(), 1);
        assert_eq!(song.tracks[1].controls.len(), 2);
        assert_eq!(song.tracks[0].name, "Key Ch 1");
        assert_eq!(song.tempos, [(0, 500_000)]);
        assert_eq!(song.signatures, [(0, 7, 3)]);
        assert_eq!(song.keys, [(0, -7, true)]);
    }

    #[test]
    fn bad_keys_do_not_hide_later_changes() {
        let keys = [
            0, 0xff, 0x59, 2, 8, 0, 0, 0xff, 0x59, 2, 0xf8, 1, 0, 0xff, 0x59, 2, 0, 2, 7, 0xff,
            0x59, 2, 7, 0,
        ];
        let song = parse(&file(1, &[&keys, TIME])).unwrap();
        assert_eq!(song.keys, [(0, -7, true), (7, 7, false)]);
        assert_eq!(song.unsupported_keys, 3);
    }

    const LEGATO: &[u8] = &[
        0, 0x90, 60, 90, 7, 60, 91, 0, 0x80, 60, 0, 7, 0x90, 60, 92, 0, 60, 0, 7, 60, 0, 0, 61, 99,
        0, 61, 0, 7, 0xff, 47, 0,
    ];
    const LYRIC: &[u8] = &[0, 0x90, 60, 100, 0, 0xff, 5, 1, b'a', 7, 60, 0];
    const NAMED: &[u8] = &[
        0, 0xff, 3, 4, b'S', b'o', b'n', b'g', 0, 0xff, 3, 3, b'K', b'i', b't', 0, 0x90, 60, 90, 0,
        0x99, 40, 90, 7, 0xff, 47, 0,
    ];

    #[test]
    fn a_late_release_belongs_to_the_previous_strike_only_once() {
        let song = parse(&file(0, &[LEGATO])).unwrap();
        let times: Vec<_> = song.tracks[0]
            .notes
            .iter()
            .map(|n| (n.start, n.end))
            .collect();
        assert_eq!(times, [(0, 7), (7, 14), (14, 21), (21, 21)]);
    }

    #[test]
    fn running_status_survives_lyrics_and_a_chunk_can_end_between_events() {
        let mut bytes = file(1, &[&[], LYRIC]);
        bytes[11] = 5;
        let song = parse(&bytes).unwrap();
        assert_eq!(song.tracks[0].notes[0].end, 7);
        assert_eq!(song.tracks[0].end, 7);
        bytes.pop();
        assert!(parse(&bytes).is_err());
        assert!(parse(&file(1, &[TIME, &LYRIC[..LYRIC.len() - 1]])).is_err());
    }

    #[test]
    fn track_chunks_count_even_when_the_header_disagrees() {
        for format in [0, 1] {
            let mut bytes = file(format, &[TIME, LEGATO]);
            for count in [2, 1, 0] {
                bytes[11] = count;
                assert_eq!(parse(&bytes).unwrap().tracks[0].notes.len(), 4);
            }
            bytes.extend(b"trailing garbage");
            assert_eq!(parse(&bytes).unwrap().tracks.len(), 1);
            check_mutations(bytes);
        }
        assert!(parse(&file(1, &[])).is_err());
    }

    #[test]
    fn split_channels_use_the_first_name_and_the_actual_channel() {
        for format in [0, 1] {
            let song = parse(&file(format, &[NAMED])).unwrap();
            assert_eq!(song.tracks[0].name, "Song Ch 1");
            assert_eq!(song.tracks[1].name, "Song Ch 10");
        }
    }

    fn named_track(name: &[u8]) -> Vec<u8> {
        let mut track = vec![0, 0xff, 3, name.len() as u8];
        track.extend(name);
        track.extend(LEGATO);
        file(0, &[&track])
    }

    const NAMES: &[(&[u8], &str)] = &[
        ("键盘".as_bytes(), "键盘"),
        (b"\xb8\xd6\xc7\xd9", "钢琴"),
        (b"\xbc\xfc\xc5\xcc", "键盘"),
        (b"\x95\x32\x82\x36", "𠀀"),
        (b"\x83\x73\x83\x41\x83\x6d", "ピアノ"),
        (b"\x8c\xae\x94\xd5", "鍵盤"),
        (b"Caf\xe9", "Café"),
        (b"M\xe9lodie", "Mélodie"),
    ];

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_track_names() {
        for &(bytes, expected) in NAMES {
            assert_eq!(parse(&named_track(bytes)).unwrap().tracks[0].name, expected);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn track_names_are_utf8_or_else_latin1() {
        let names: &[(&[u8], &str)] =
            &[("Café\0".as_bytes(), "Café"), (b"M\xe9lodie\0", "Mélodie")];
        for &(bytes, expected) in names {
            assert_eq!(parse(&named_track(bytes)).unwrap().tracks[0].name, expected);
        }
    }

    fn sixteen_tracks() -> Vec<u8> {
        let mut song = Song {
            division: 480,
            ..Song::default()
        };
        for _ in 0..16 {
            song.tracks.push(Track {
                notes: vec![Note {
                    start: 0,
                    end: 480,
                    key: 60,
                    velocity: 90,
                }],
                end: 480,
                ..Track::default()
            });
        }
        let mut bytes = Vec::new();
        encode(&mut bytes, &song).unwrap();
        bytes
    }

    #[test]
    fn melodic_channels_wrap_without_using_the_drum_channel() {
        let channels: Vec<_> = sixteen_tracks()
            .windows(2)
            .filter(|w| w[0] & 0xf0 == 0x90 && w[1] == 60)
            .map(|w| w[0] & 15)
            .collect();
        assert_eq!(
            channels,
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 0]
        );
    }

    #[test]
    fn bad_lengths_statuses_and_unsupported_clocks() {
        for bad in [
            &[0, 60, 100][..],
            &[0, 0x90, 60, 128],
            &[0, 0xf0, 0xff, 0xff, 0xff, 127],
            &[0x80, 0x80, 0x80, 0x80, 0, 0xff, 47, 0],
            &[0, 0xff, 81, 1, 1],
            &[0, 0x90, 60],
            &[0, 0xff, 47, 1, 0],
        ] {
            let bytes = file(0, &[bad]);
            assert!(parse(&bytes).is_err(), "{bad:?}");
            check_mutations(bytes);
        }
        assert!(
            parse(&file(2, &[TIME]))
                .unwrap_err()
                .to_string()
                .contains("format 2")
        );
        check_mutations(file(2, &[TIME]));
        let mut bytes = file(0, &[MELODY]);
        bytes[12] = 0xe7;
        assert!(parse(&bytes).unwrap_err().to_string().contains("SMPTE"));
        check_mutations(bytes.clone());
        bytes[12..14].fill(0);
        assert!(parse(&bytes).is_err());
        check_mutations(bytes);
    }

    fn check_mutations(mut bytes: Vec<u8>) {
        let check = |data: &[u8]| {
            if let Ok(song) = parse(data) {
                let events: usize = song
                    .tracks
                    .iter()
                    .map(|t| t.notes.len() + t.controls.len())
                    .sum();
                assert!(song.tracks.len() <= events && events <= data.len());
                assert!(song.tempos.len() + song.signatures.len() + song.keys.len() <= data.len());
                // No vector should have been sized from a corrupt count or length.
                assert!(song.tracks.capacity() <= data.len());
                assert!(
                    song.tempos.capacity() + song.signatures.capacity() + song.keys.capacity()
                        <= data.len()
                );
                for track in song.tracks {
                    assert!(track.controls.capacity() + track.notes.capacity() <= data.len());
                    assert!(track.name.capacity() <= 4 * data.len());
                }
            }
        };
        for i in 0..bytes.len() {
            check(&bytes[..i]);
            let original = bytes[i];
            for value in [0, 0x7f, 0x80, 0xff] {
                bytes[i] = value;
                check(&bytes);
            }
            bytes[i] = original;
        }
    }

    #[test]
    fn cut_and_replace_each_byte_of_the_corpus() {
        for format in [0, 1] {
            for track in [MELODY, TIME, LEGATO, NAMED, LYRIC] {
                check_mutations(file(format, &[track]));
                check_mutations(file(format, &[TIME, track]));
            }
            let mut irregular = file(format, &[&[], LYRIC]);
            irregular[11] = 5;
            check_mutations(irregular);
        }
        for &(name, _) in NAMES {
            check_mutations(named_track(name));
        }
        check_mutations(sixteen_tracks());
    }

    #[test]
    fn every_truncation_and_ten_thousand_mutations() {
        let good = file(1, &[TIME, MELODY]);
        let boundary = file(1, &[TIME]).len();
        for i in 0..good.len() {
            assert_eq!(parse(&good[..i]).is_ok(), i == boundary, "{i}");
        }
        let mut seed = 0x13249f51_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for _ in 0..10_000 {
            let mut bytes = good.clone();
            for _ in 0..=next() % 8 {
                bytes[next() % good.len()] ^= next() as u8;
            }
            let _ = parse(&bytes);
        }
    }

    #[test]
    fn round_trip_and_a_failed_write_keeps_the_old_file() {
        let mut song = parse(&file(1, &[TIME, MELODY])).unwrap();
        song.program_changes = 0;
        assert_eq!(song.sysex_packets, 2);
        song.sysex_packets = 0;
        song.key_pressures = 0;
        song.tracks[0].name = "键盘".into();
        song.tracks[0].controls.extend([
            (10, Control::PitchBend(-8192)),
            (11, Control::PitchBend(8191)),
            (12, Control::Pressure(127)),
            (MAX_DELTA, Control::Pressure(0)),
        ]);
        song.tracks[0].end = MAX_DELTA;
        song.signatures.push((1920, 4, 2));
        song.keys.push((960, 7, false));
        let path = std::env::temp_dir().join(format!("moss-midi-{}.mid", std::process::id()));
        write(&path, &song).unwrap();
        let good = std::fs::read(&path).unwrap();
        assert_eq!(parse(&good).unwrap(), song);
        check_mutations(good.clone());
        song.tracks[0].end = MAX_DELTA * 3;
        assert!(write(&path, &song).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), good);
        std::fs::remove_file(path).unwrap();
    }
}

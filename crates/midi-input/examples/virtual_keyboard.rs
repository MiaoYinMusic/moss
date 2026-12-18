//! A scriptable MIDI 1.0 source. See “Virtual MIDI keyboard” in docs/en/development/ui-tests.md.
use std::io::{self, BufRead, Write};
use std::ptr::{self, NonNull};
use std::time::Duration;

use objc2_core_foundation::CFString;
use objc2_core_midi::*;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Source(MIDIEndpointRef);

fn check(status: i32) -> Result<()> {
    if status != 0 {
        return Err(format!("CoreMIDI error {status}. Check Audio MIDI Setup and retry.").into());
    }
    Ok(())
}

impl Source {
    fn open(name: &str) -> Result<Self> {
        let name = CFString::from_str(name);
        let mut client = 0;
        let mut source = 0;
        // SAFETY: Both output pointers are local. No callbacks or context
        // outlive this call. The MIDI client lives until process exit.
        unsafe {
            check(MIDIClientCreate(
                &name,
                None,
                ptr::null_mut(),
                NonNull::from(&mut client),
            ))?;
            check(MIDISourceCreateWithProtocol(
                client,
                &name,
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut source),
            ))?;
        }
        Ok(Self(source))
    }

    fn send(&self, time: u64, message: [u8; 3]) -> Result<()> {
        let mut words = [0; 64];
        words[0] = u32::from_be_bytes([0x20, message[0], message[1], message[2]]);
        let mut list = MIDIEventList {
            protocol: MIDIProtocolID::Protocol_1_0,
            numPackets: 1,
            packet: [MIDIEventPacket {
                timeStamp: time,
                wordCount: 1,
                words,
            }],
        };
        // SAFETY: The endpoint is live and the list contains one complete UMP.
        check(unsafe { MIDIReceivedEventList(self.0, NonNull::from(&mut list)) })
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: This process owns this virtual source.
        unsafe { MIDIEndpointDispose(self.0) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Event(Duration, [u8; 3]);

fn parse(line: &str) -> Result<Event> {
    let parts: Vec<_> = line.split_whitespace().collect();
    let [ms, status, first, second] = parts.as_slice() else {
        return Err("Use milliseconds status data1 data2.".into());
    };
    let byte = |s: &str| match s.strip_prefix("0x") {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => s.parse::<u8>(),
    };
    let data = [byte(status)?, byte(first)?, byte(second)?];
    if !(0x80..=0xef).contains(&data[0])
        || data[1] > 127
        || data[2] > 127
        || (matches!(data[0] >> 4, 12 | 13) && data[2] != 0)
    {
        return Err(
            "Use channel status 128–239 and data 0–127. Pad short messages with zero.".into(),
        );
    }
    Ok(Event(Duration::from_millis(ms.parse()?), data))
}

fn pattern(bpm: u32, bars: u32) -> Result<Vec<Event>> {
    if bpm == 0 || !(1..=100_000).contains(&bars) {
        return Err("Use a positive BPM and 1–100000 bars.".into());
    }
    // Compute from the start each time. Rounding one beat and adding it
    // repeatedly drifts for tempos such as 137 BPM.
    let at = |step: u64| Duration::from_nanos(step * 15_000_000_000 / u64::from(bpm));
    let mut events = Vec::new();
    for bar in 0..u64::from(bars) {
        let start = bar * 16;
        events.push(Event(at(start), [0xb0, 64, 127]));
        for (beat, key, velocity) in [(0, 60, 96), (1, 64, 68), (2, 67, 86), (3, 72, 74)] {
            events.push(Event(at(start + 4 * beat), [0x90, key, velocity]));
            events.push(Event(at(start + 4 * beat + 3), [0x80, key, 0]));
        }
        events.push(Event(at(start + 16), [0xb0, 64, 0]));
    }
    Ok(events)
}

fn timestamp(origin: u64, offset: Duration, numer: u32, denom: u32) -> Result<u64> {
    let ticks = offset.as_nanos() * u128::from(denom) / u128::from(numer);
    Ok(origin
        .checked_add(u64::try_from(ticks)?)
        .ok_or("MIDI timestamp overflow.")?)
}

#[allow(
    deprecated,
    reason = "libc exposes the same host clock used by CoreMIDI"
)]
fn play(source: &Source, events: &[Event]) -> Result<()> {
    unsafe extern "C" {
        fn mach_wait_until(deadline: u64) -> i32;
    }
    let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: The timebase output points to local storage.
    check(unsafe { libc::mach_timebase_info(&mut info) })?;
    // SAFETY: Reads the host clock without any arguments.
    let origin = unsafe { libc::mach_absolute_time() };
    for &Event(offset, message) in events {
        let time = timestamp(origin, offset, info.numer, info.denom)?;
        // SAFETY: This is an absolute Mach deadline on the sender thread.
        check(unsafe { mach_wait_until(time) })?;
        source.send(time, message)?;
    }
    Ok(())
}

fn read(input: impl BufRead) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    for (i, line) in input.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let event = parse(&line).map_err(|e| format!("Line {}. {e}", i + 1))?;
        if events.last().is_some_and(|prev: &Event| prev.0 > event.0) {
            return Err(format!("Line {}. Put events in time order.", i + 1).into());
        }
        events.push(event);
    }
    Ok(events)
}

fn main() -> Result<()> {
    const USAGE: &str = "Usage: virtual_keyboard NAME [FILE | - | --pattern BPM BARS]";
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (name, options) = args.split_first().ok_or(USAGE)?;
    let events = match options {
        [] => None,
        [file] if file == "-" => None,
        [file] if file != "--pattern" => {
            Some(read(io::BufReader::new(std::fs::File::open(file)?))?)
        }
        [flag, bpm, bars] if flag == "--pattern" => Some(pattern(bpm.parse()?, bars.parse()?)?),
        _ => return Err(USAGE.into()),
    };
    let source = Source::open(name)?;
    println!("ready {name}");
    io::stdout().flush()?;
    let events = if let Some(events) = events {
        if io::stdin().read_line(&mut String::new())? == 0 {
            return Err("Send a newline to start playback.".into());
        }
        events
    } else {
        read(io::stdin().lock())?
    };
    play(&source, &events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_preserves_chords_and_rejects_invalid_packets() {
        let events = read(&b"0 0x90 60 96\n0 144 64 80\n100 128 60 0\n"[..]).unwrap();
        assert_eq!(events[0], Event(Duration::ZERO, [144, 60, 96]));
        assert_eq!(events[0].0, events[1].0);
        assert_eq!(events[2].0, Duration::from_millis(100));
        for bad in [
            "10 144 128 1",
            "0 240 0 0",
            "0 144 0",
            "1 192 1 2",
            "5 144 0 0\n4 144 0 0",
        ] {
            assert!(read(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn pattern_releases_notes_and_pedal_on_schedule() {
        let events = pattern(137, 3).unwrap();
        assert_eq!(events.len(), 30);
        for bar in events.chunks_exact(10) {
            assert_eq!(bar[0].1, [176, 64, 127]);
            for pair in bar[1..9].chunks_exact(2) {
                assert_eq!(pair[1].1, [128, pair[0].1[1], 0]);
                assert!(pair[1].0 > pair[0].0);
            }
            assert_eq!(bar[9].1, [176, 64, 0]);
        }
        assert_eq!(events[29].0.as_nanos(), 720_000_000_000 / 137);
        assert_eq!(
            timestamp(500, Duration::from_millis(1), 125, 3).unwrap(),
            24_500
        );
        assert!(pattern(0, 1).is_err());
    }
}

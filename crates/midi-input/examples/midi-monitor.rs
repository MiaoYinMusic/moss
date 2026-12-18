//! Listen for 30 seconds without making sound.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use moss_midi_input::{MidiError, MidiInput};

fn list(input: &MidiInput) {
    let inputs = input.inputs();
    if inputs.is_empty() {
        println!("No MIDI inputs. Connect a keyboard to see its events.");
    }
    for info in inputs {
        let state = if info.online { "online" } else { "offline" };
        println!("{}  {}  {}  {state}", info.id, info.name, info.manufacturer);
        if let Some(error) = info.error {
            eprintln!("{error}");
        }
    }
}

fn main() -> Result<(), MidiError> {
    // Keep terminal I/O off the receive thread.
    let (send, events) = mpsc::sync_channel(4096);
    let changes = send.clone();
    let input = MidiInput::open(
        move |event| {
            let _ = send.try_send(Some(event));
        },
        move || {
            let _ = changes.try_send(None);
        },
    )?;
    list(&input);
    let until = Instant::now() + Duration::from_secs(30);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Some(event)) => println!("{event:?}"),
            Ok(None) => list(&input),
            Err(_) => break,
        }
    }
    Ok(())
}

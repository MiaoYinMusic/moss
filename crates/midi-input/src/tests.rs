//! Test virtual keyboards and source changes.

use std::io::Write;
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use objc2_core_foundation::CFString;
use objc2_core_midi::*;

use super::*;

pub(super) fn prefix() -> String {
    format!("Moss MIDI test {} ", std::process::id())
}

struct Keyboard(MIDIEndpointRef);

impl Keyboard {
    fn new(client: MIDIClientRef, suffix: &str) -> Result<Self, i32> {
        let mut endpoint = 0;
        let name = CFString::from_str(&format!("{}{suffix}", prefix()));
        // SAFETY: client is live and endpoint is local.
        let status = unsafe {
            MIDISourceCreateWithProtocol(
                client,
                &name,
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut endpoint),
            )
        };
        if status != 0 {
            return Err(status);
        }
        let keyboard = Self(endpoint);
        // SAFETY: set properties only on our own virtual endpoint.
        unsafe {
            assert_eq!(
                MIDIObjectSetStringProperty(
                    endpoint,
                    kMIDIPropertyManufacturer,
                    &CFString::from_static_str("Moss")
                ),
                0
            );
        }
        Ok(keyboard)
    }

    fn play(&self, time: u64, words: &[u32]) {
        let mut list = MIDIEventList {
            protocol: MIDIProtocolID::Protocol_1_0,
            numPackets: 1,
            packet: [MIDIEventPacket {
                timeStamp: time,
                wordCount: words.len() as u32,
                words: [0; 64],
            }],
        };
        list.packet[0].words[..words.len()].copy_from_slice(words);
        // SAFETY: the source is live and all words fit in this list.
        let status = unsafe { MIDIReceivedEventList(self.0, NonNull::from(&mut list)) };
        assert_eq!(status, 0);
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: this is the virtual source created by this test.
        unsafe { MIDIEndpointDispose(self.0) };
    }
}

const WAIT: Duration = Duration::from_secs(60);

fn wait_for(
    input: &MidiInput,
    changes: &Receiver<()>,
    ready: impl Fn(&[InputInfo]) -> bool,
) -> Vec<InputInfo> {
    let deadline = Instant::now() + WAIT;
    loop {
        changes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| panic!("setup notification: {e}, inputs: {:?}", input.inputs()));
        let inputs = input.inputs();
        if ready(&inputs) {
            return inputs;
        }
    }
}

fn assert_released(events: &Receiver<MidiEvent>, source: InputId, channel: u8) {
    for message in [
        Message::NoteOff {
            key: 60,
            velocity: 0,
        },
        Message::Control {
            controller: 64,
            value: 0,
        },
    ] {
        let event = events.recv_timeout(WAIT).unwrap();
        assert_ne!(event.host_time, 0);
        assert_eq!(
            (event.source, event.channel, event.message),
            (source, channel, message)
        );
    }
}

#[test]
fn virtual_keyboard() {
    let (send, events) = mpsc::sync_channel(21_000);
    let (change, changes) = mpsc::channel();
    let input = match MidiInput::open(
        move |event| {
            let _ = send.try_send(event);
        },
        move || {
            let _ = change.send(());
        },
    ) {
        Ok(input) => input,
        Err(MidiError::Server(status)) => {
            let _ = writeln!(
                std::io::stderr(),
                "SKIP virtual keyboard: no CoreMIDI server (OSStatus {status})"
            );
            return;
        }
        Err(err) => panic!("{err}"),
    };
    assert!(input.inputs().is_empty());
    let client = input.0.client;
    let keyboard = match Keyboard::new(client, "A") {
        Ok(keyboard) => keyboard,
        Err(status) => {
            let _ = writeln!(
                std::io::stderr(),
                "SKIP virtual keyboard: couldn't create a source (OSStatus {status})"
            );
            return;
        }
    };
    let infos = wait_for(&input, &changes, |infos| {
        infos.len() == 1 && infos[0].manufacturer == "Moss"
    });
    let info = &infos[0];
    assert!(info.enabled && info.online);
    assert_eq!(info.name, format!("{}A", prefix()));
    assert_eq!(info.error, None);
    assert_eq!((info.last_activity, info.last_message), (None, None));
    let id = info.id;
    keyboard.play(12345, &[0x2092_3c60, 0x20b2_407f]);
    let next = || events.recv_timeout(WAIT).unwrap();
    assert_eq!(
        next(),
        MidiEvent {
            source: id,
            channel: 2,
            host_time: 12345,
            message: Message::NoteOn {
                key: 60,
                velocity: 96
            }
        }
    );
    assert_eq!(
        next().message,
        Message::Control {
            controller: 64,
            value: 127
        }
    );
    let info = &input.inputs()[0];
    assert!(info.last_activity.is_some_and(|t| t > 0));
    let pedal = Message::Control {
        controller: 64,
        value: 127,
    };
    assert_eq!(info.last_message, Some(pedal));
    drop(keyboard);
    wait_for(&input, &changes, |infos| infos.is_empty());
    assert_released(&events, id, 2);

    let keyboard = Keyboard::new(client, "B").unwrap();
    let id = wait_for(&input, &changes, |infos| infos.len() == 1)[0].id;
    keyboard.play(0, &[0x209f_3c40]);
    let note = next();
    assert_ne!(note.host_time, 0);
    assert_eq!(note.channel, 15);
    let renamed = format!("{}renamed", prefix());
    // SAFETY: this virtual source belongs to the test and is still live.
    unsafe {
        assert_eq!(
            MIDIObjectSetStringProperty(
                keyboard.0,
                kMIDIPropertyName,
                &CFString::from_str(&renamed)
            ),
            0
        );
    }
    wait_for(&input, &changes, |infos| {
        infos.iter().any(|i| i.id == id && i.name == renamed)
    });
    assert!(events.try_recv().is_err());
    input.set_disabled(&[id]);
    assert!(!input.inputs()[0].enabled);
    assert_released(&events, id, 15);
    keyboard.play(1, &[0x209f_4050]);
    drop(keyboard);
    wait_for(&input, &changes, |infos| infos.is_empty());

    let keyboard = Keyboard::new(client, "B").unwrap();
    // SAFETY: restore the test keyboard's ID on our replacement endpoint.
    let status = unsafe { MIDIObjectSetIntegerProperty(keyboard.0, kMIDIPropertyUniqueID, id) };
    assert_eq!(status, 0);
    let infos = wait_for(&input, &changes, |infos| {
        infos.len() == 1 && infos[0].id == id
    });
    assert!(!infos[0].enabled);
    keyboard.play(2, &[0x209f_4450]);

    let other = Keyboard::new(client, "C").unwrap();
    let infos = wait_for(&input, &changes, |infos| infos.len() == 2);
    let other_id = infos.iter().find(|info| info.enabled).unwrap().id;
    assert_ne!(other_id, id);
    other.play(3, &[0x20c0_0400]);
    let program = next();
    assert_eq!(program.source, other_id);
    assert_eq!(program.message, Message::ProgramChange(4));
    input.set_disabled(&[]);
    input.refresh();
    burst(&keyboard, id, &events);
    keyboard.play(5, &[0x2090_3c7f]);
    assert_eq!(next().source, id);
    drop(input);
    assert_released(&events, id, 0);
    assert!(events.try_recv().is_err());

    // Opening again should find already connected devices synchronously.
    let (send, events) = mpsc::sync_channel(4);
    let reopened = MidiInput::open(
        move |event| {
            let _ = send.try_send(event);
        },
        || {},
    )
    .unwrap();
    assert_eq!(reopened.inputs().len(), 2);
    keyboard.play(6, &[0x20d0_3100]);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap().message,
        Message::ChannelPressure(49)
    );
}

fn burst(keyboard: &Keyboard, id: InputId, events: &Receiver<MidiEvent>) {
    const NOTES: usize = 10_000;
    for start in (0..NOTES).step_by(32) {
        let mut words = [0; 64];
        let count = 32.min(NOTES - start);
        for i in 0..count {
            let key = ((start + i) % 128) as u32;
            words[2 * i] = 0x2095_007f | key << 8;
            words[2 * i + 1] = 0x2085_0020 | key << 8;
        }
        keyboard.play((start + 1) as u64, &words[..count * 2]);
    }
    let deadline = Instant::now() + WAIT;
    for i in 0..NOTES {
        let key = (i % 128) as u8;
        for message in [
            Message::NoteOn { key, velocity: 127 },
            Message::NoteOff { key, velocity: 32 },
        ] {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|e| panic!("note {i}: {e}"));
            assert_eq!(
                event,
                MidiEvent {
                    source: id,
                    host_time: ((i / 32) * 32 + 1) as u64,
                    channel: 5,
                    message
                },
                "note {i}"
            );
        }
    }
}

#[test]
fn offline_and_disabled_sources_do_not_connect_and_failures_can_be_retried() {
    let mut state = State {
        disabled: vec![-4],
        ..State::default()
    };
    let sources = || {
        [-4, 5, 6]
            .map(|id| {
                (
                    id,
                    Source {
                        id,
                        endpoint: 1,
                        name: "keyboard".into(),
                        manufacturer: String::new(),
                        online: id != 5,
                    },
                )
            })
            .into()
    };
    let refuse = |source: &Source, _| {
        assert_eq!(source.id, 6);
        Err(kMIDIUnknownEndpoint)
    };
    assert!(state.update(sources(), refuse));
    let infos = state.entries.values().map(Entry::info).collect::<Vec<_>>();
    assert!(!infos[0].enabled);
    assert!(!infos[1].online);
    assert!(infos[2].enabled && infos[2].online);
    assert_eq!(
        infos[2].error,
        Some(MidiError::Connect {
            id: 6,
            status: kMIDIUnknownEndpoint
        })
    );
    assert!(!state.update(sources(), refuse));
    assert!(state.update(sources(), |_, _| Err(kMIDIInvalidPort)));
    state.disabled.push(6);
    assert!(state.update(sources(), |_, _| panic!("disabled")));
    assert_eq!(state.entries[&6].error, None);
}

//! Client lifetime, configuration changes and source enumeration.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Mutex, OnceLock, Weak, mpsc};
use std::thread;

use objc2_core_foundation::{CFRetained, CFRunLoop, CFString};
use objc2_core_midi::*;

use super::{Inner, InputId, MidiError};

// Apple discourages disposing the last client. The first client's run loop
// must also survive closing and reopening the settings window.
static CLIENT: Mutex<Option<MIDIClientRef>> = Mutex::new(None);
static LISTENERS: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());
static CHANGES: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();

pub(super) fn subscribe(input: Weak<Inner>) {
    let mut listeners = LISTENERS.lock().expect("MIDI listener list poisoned");
    listeners.retain(|item| item.strong_count() != 0);
    listeners.push(input);
}

unsafe extern "C-unwind" fn notify(_: NonNull<MIDINotification>, _: *mut c_void) {
    // Don't call back into CoreMIDI during a setup change. One pending
    // scan covers all the property changes during a single hot plug.
    if let Some(changes) = CHANGES.get() {
        let _ = changes.try_send(());
    }
}

fn watch(changes: mpsc::Receiver<()>) {
    for () in changes {
        let listeners = LISTENERS
            .lock()
            .expect("MIDI listener list poisoned")
            .clone();
        for listener in listeners {
            if let Some(input) = listener.upgrade() {
                input.refresh(None);
            }
        }
    }
}

pub(super) fn client() -> Result<MIDIClientRef, MidiError> {
    let mut shared = CLIENT.lock().expect("MIDI client lock poisoned");
    if let Some(client) = *shared {
        return Ok(client);
    }
    if CHANGES.get().is_none() {
        let (send, changes) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("Moss MIDI setup".into())
            .spawn(move || watch(changes))
            .map_err(|_| MidiError::Thread)?;
        let _ = CHANGES.set(send);
    }
    let (send, ready) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("Moss MIDI notifications".into())
        .spawn(move || {
            let mut client = 0;
            // SAFETY: the output is local and notify uses only process-lifetime
            // state, even if another library created the first client on main.
            let status = unsafe {
                MIDIClientCreate(
                    &CFString::from_static_str("Moss"),
                    Some(notify),
                    ptr::null_mut(),
                    NonNull::from(&mut client),
                )
            };
            if status == 0 {
                let _ = send.send(Ok(client));
                CFRunLoop::run();
            } else {
                let _ = send.send(Err(MidiError::Server(status)));
            }
        })
        .map_err(|_| MidiError::Thread)?;
    let client = ready.recv().map_err(|_| MidiError::Thread)??;
    *shared = Some(client);
    Ok(client)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub id: InputId,
    pub endpoint: MIDIEndpointRef,
    pub name: String,
    pub manufacturer: String,
    pub online: bool,
}

fn integer(object: MIDIObjectRef, property: &CFString) -> Option<i32> {
    let mut value = 0;
    // SAFETY: CoreMIDI validates the object and writes to a local i32.
    let status =
        unsafe { MIDIObjectGetIntegerProperty(object, property, NonNull::from(&mut value)) };
    (status == 0).then_some(value)
}

fn string(object: MIDIObjectRef, property: &CFString) -> Option<String> {
    let mut value = ptr::null();
    // SAFETY: the output points to a local CFStringRef.
    let status =
        unsafe { MIDIObjectGetStringProperty(object, property, NonNull::from(&mut value)) };
    if status != 0 {
        return None;
    }
    let ptr = NonNull::new(value.cast_mut())?;
    // SAFETY: MIDIServices.h gives the caller a new reference even for Get.
    let value = unsafe { CFRetained::from_raw(ptr) }.to_string();
    (!value.is_empty()).then_some(value)
}

fn source(endpoint: MIDIEndpointRef, offline: bool) -> Option<Source> {
    if endpoint == 0 {
        return None;
    }
    // SAFETY: these property names are immutable CoreMIDI constants.
    unsafe {
        let name = string(endpoint, kMIDIPropertyDisplayName)
            .or_else(|| string(endpoint, kMIDIPropertyName));
        #[cfg(test)]
        if !name
            .as_deref()
            .is_some_and(|name| name.starts_with(&super::tests::prefix()))
        {
            return None;
        }
        let id = integer(endpoint, kMIDIPropertyUniqueID)?;
        if id == kMIDIInvalidUniqueID {
            return None;
        }
        Some(Source {
            id,
            endpoint,
            name: name.unwrap_or_else(|| format!("MIDI input {id}")),
            manufacturer: string(endpoint, kMIDIPropertyManufacturer).unwrap_or_default(),
            online: !offline && integer(endpoint, kMIDIPropertyOffline).unwrap_or(0) == 0,
        })
    }
}

pub(super) fn sources() -> BTreeMap<InputId, Source> {
    let mut sources = BTreeMap::new();
    // SAFETY: indices come from the corresponding counts. CoreMIDI returns
    // null handles if a device disappears during enumeration.
    unsafe {
        for index in 0..MIDIGetNumberOfSources() {
            if let Some(input) = source(MIDIGetSource(index), false) {
                sources.insert(input.id, input);
            }
        }
        // MIDIGetSource omits offline hardware. The device tree retains it.
        for index in 0..MIDIGetNumberOfDevices() {
            let device = MIDIGetDevice(index);
            if integer(device, kMIDIPropertyOffline).unwrap_or(0) == 0 {
                continue;
            }
            for entity_index in 0..MIDIDeviceGetNumberOfEntities(device) {
                let entity = MIDIDeviceGetEntity(device, entity_index);
                for source_index in 0..MIDIEntityGetNumberOfSources(entity) {
                    let endpoint = MIDIEntityGetSource(entity, source_index);
                    if integer(endpoint, kMIDIPropertyPrivate).unwrap_or(0) == 0
                        && let Some(input) = source(endpoint, true)
                    {
                        sources.entry(input.id).or_insert(input);
                    }
                }
            }
        }
    }
    sources
}

//! Save and restore Audio Unit settings.

use objc2::rc::Retained;
use objc2_audio_toolbox::{AudioUnit, kAudioUnitProperty_ClassInfo};
use objc2_foundation::{
    NSData, NSDictionary, NSPropertyListFormat, NSPropertyListMutabilityOptions,
    NSPropertyListSerialization as Plist,
};
use std::ptr;

use super::property::{GLOBAL, get, set};
use crate::{HostError, PluginId, state::State};

pub(super) fn save(unit: AudioUnit, id: &[u8; 16]) -> Result<Vec<u8>, HostError> {
    let raw = get(
        unit,
        kAudioUnitProperty_ClassInfo,
        0,
        ptr::null_mut::<NSDictionary>(),
    )
    .unwrap_or_default();
    // SAFETY: ClassInfo returns a retained CFDictionary, bridged to NSDictionary.
    let dict =
        unsafe { Retained::from_raw(raw) }.ok_or(HostError::Unsupported("settings to save"))?;
    // SAFETY: ClassInfo is a property list. Foundation validates it before encoding.
    let data = unsafe {
        Plist::dataWithPropertyList_format_options_error(
            &dict,
            NSPropertyListFormat::BinaryFormat_v1_0,
            0,
        )
    }
    .map_err(|_| HostError::InvalidState("cannot encode the Audio Unit settings"))?;
    Ok(State::encode_au(&data.to_vec(), id))
}

pub(super) fn restore(unit: AudioUnit, id: PluginId, bytes: &[u8]) -> Result<(), HostError> {
    let state = State::decode_for(bytes, id)?;
    let data = NSData::with_bytes(state.component);
    let invalid = HostError::InvalidState("expected an Audio Unit settings dictionary");
    // SAFETY: format output is optional. No object unarchiving is involved.
    let value = unsafe {
        Plist::propertyListWithData_options_format_error(
            &data,
            NSPropertyListMutabilityOptions::Immutable,
            ptr::null_mut(),
        )
    }
    .ok();
    let dict = value
        .as_deref()
        .and_then(|v| v.downcast_ref::<NSDictionary>())
        .ok_or(invalid)?;
    HostError::check(
        "restoring Audio Unit settings",
        set(
            unit,
            kAudioUnitProperty_ClassInfo,
            GLOBAL,
            ptr::from_ref(dict),
        ),
    )
}

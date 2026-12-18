//! Read and write Audio Unit properties.

use objc2_audio_toolbox::*;
use std::ptr::{self, NonNull};

pub(super) const GLOBAL: u32 = kAudioUnitScope_Global;

// All property calls are on the child's main thread. Only pass C property
// payloads here, never references to Rust objects.
pub(super) fn get<T: Copy>(
    unit: AudioUnit,
    property: u32,
    element: u32,
    mut value: T,
) -> Option<T> {
    let mut size = size_of::<T>() as u32;
    // SAFETY: value is a writable property buffer of exactly size bytes.
    let status = unsafe {
        AudioUnitGetProperty(
            unit,
            property,
            GLOBAL,
            element,
            NonNull::from(&mut value).cast(),
            NonNull::from(&mut size),
        )
    };
    (status == 0 && size as usize == size_of::<T>()).then_some(value)
}

pub(super) fn list<T: Copy + Default>(unit: AudioUnit, property: u32, limit: usize) -> Vec<T> {
    let mut size = 0;
    // SAFETY: only the byte count is requested.
    if unsafe { AudioUnitGetPropertyInfo(unit, property, GLOBAL, 0, &mut size, ptr::null_mut()) }
        != 0
        || size == 0
        || !size.is_multiple_of(size_of::<T>() as u32)
        || size as usize > limit * size_of::<T>()
    {
        return vec![];
    }
    let mut values = vec![T::default(); size as usize / size_of::<T>()];
    // SAFETY: allocation covers the requested bytes. Ignore incomplete entries.
    if unsafe {
        AudioUnitGetProperty(
            unit,
            property,
            GLOBAL,
            0,
            NonNull::from(values.as_mut_slice()).cast(),
            NonNull::from(&mut size),
        )
    } != 0
    {
        return vec![];
    }
    values.truncate(size as usize / size_of::<T>());
    values
}

pub(super) fn set<T: Copy>(unit: AudioUnit, property: u32, scope: u32, value: T) -> i32 {
    // SAFETY: AudioUnitSetProperty borrows this C payload only for the call.
    unsafe {
        AudioUnitSetProperty(
            unit,
            property,
            scope,
            0,
            ptr::from_ref(&value).cast(),
            size_of::<T>() as u32,
        )
    }
}

//! Supply Audio Unit host callbacks.

use moss_audio_engine::{MAX_BLOCK, Transport};
use objc2_audio_toolbox::*;
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp};
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use super::property::{GLOBAL, set};
use crate::{HostError, sent_notes::SentNotes};

pub(super) struct Block {
    pub input: [[f32; MAX_BLOCK]; 2],
    pub frames: usize,
    /// Where these frames begin in the block of the engine.
    pub start: u32,
    pub sent: SentNotes,
    pub sample: f64,
    pub rate: f64,
    pub transport: Option<Transport>,
    pub changed: bool,
}

impl Block {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            transport: None,
            input: [[0.; MAX_BLOCK]; 2],
            frames: 0,
            start: 0,
            sent: SentNotes::new(),
            sample: 0.,
            changed: true,
        }
    }

    pub fn install(block: *mut Self, unit: AudioUnit, effect: bool) -> Result<(), HostError> {
        let data = block.cast();
        let callbacks = HostCallbackInfo {
            hostUserData: data,
            beatAndTempoProc: Some(tempo),
            musicalTimeLocationProc: Some(location),
            transportStateProc: Some(transport),
            transportStateProc2: Some(transport2),
        };
        set(unit, kAudioUnitProperty_HostCallbacks, GLOBAL, callbacks);
        if effect {
            let cb = AURenderCallbackStruct {
                inputProc: Some(input),
                inputProcRefCon: data,
            };
            HostError::check(
                "connecting the Audio Unit input",
                set(
                    unit,
                    kAudioUnitProperty_SetRenderCallback,
                    kAudioUnitScope_Input,
                    cb,
                ),
            )?;
        }
        Ok(())
    }
}

unsafe extern "C-unwind" fn input(
    data: NonNull<c_void>,
    _: NonNull<AudioUnitRenderActionFlags>,
    stamp: NonNull<AudioTimeStamp>,
    _: u32,
    frames: u32,
    list: *mut AudioBufferList,
) -> i32 {
    // SAFETY: the host owns this block for the whole render. The AU supplies
    // its requested buffer list and timestamp for the duration of the pull.
    unsafe {
        let block = &mut *data.cast::<Block>().as_ptr();
        if list.is_null() || (*list).mNumberBuffers > 2 {
            return -50;
        }
        let offset = stamp.as_ref().mSampleTime - block.sample;
        if !(0.0..=block.frames as f64).contains(&offset)
            || offset as usize + frames as usize > block.frames
        {
            return -50;
        }
        let buffers = (&raw mut (*list).mBuffers).cast::<objc2_core_audio_types::AudioBuffer>();
        for (i, channel) in block
            .input
            .iter_mut()
            .take((*list).mNumberBuffers as usize)
            .enumerate()
        {
            let buffer = &mut *buffers.add(i);
            let samples = channel.as_mut_ptr().add(offset as usize);
            if buffer.mData.is_null() {
                buffer.mData = samples.cast();
            } else if buffer.mDataByteSize >= frames * 4 {
                ptr::copy(samples, buffer.mData.cast(), frames as usize);
            } else {
                return -50;
            }
            buffer.mNumberChannels = 1;
            buffer.mDataByteSize = frames * 4;
        }
    }
    0
}

// All output arguments to AU host callbacks are optional.
unsafe fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: the caller supplies writable storage for requested outputs.
        unsafe { out.write(value) }
    }
}

unsafe extern "C-unwind" fn tempo(data: *mut c_void, beat: *mut f64, bpm: *mut f64) -> i32 {
    // SAFETY: callbacks only run within render with the current Block as context.
    unsafe {
        let Some(t) = (*data.cast::<Block>()).transport else {
            return -50;
        };
        put(beat, t.position_beats);
        put(bpm, t.bpm);
    }
    0
}

unsafe extern "C-unwind" fn location(
    data: *mut c_void,
    next: *mut u32,
    num: *mut f32,
    den: *mut u32,
    bar: *mut f64,
) -> i32 {
    // SAFETY: same callback contract as tempo.
    unsafe {
        let block = &*data.cast::<Block>();
        let Some(t) = block.transport else { return -50 };
        let beats = t.position_beats.ceil() - t.position_beats;
        put(next, (beats * 60. * block.rate / t.bpm).round() as u32);
        put(num, t.time_signature.0.into());
        put(den, t.time_signature.1.into());
        put(bar, t.bar_start_beats);
    }
    0
}

unsafe extern "C-unwind" fn transport(
    data: *mut c_void,
    playing: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    start: *mut f64,
    end: *mut f64,
) -> i32 {
    // SAFETY: the first version omits only the recording flag.
    unsafe {
        transport2(
            data,
            playing,
            ptr::null_mut(),
            changed,
            sample,
            cycling,
            start,
            end,
        )
    }
}

unsafe extern "C-unwind" fn transport2(
    data: *mut c_void,
    playing: *mut u8,
    recording: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    start: *mut f64,
    end: *mut f64,
) -> i32 {
    // SAFETY: same callback contract as tempo.
    unsafe {
        let block = &*data.cast::<Block>();
        let Some(t) = block.transport else { return -50 };
        put(playing, t.playing.into());
        put(recording, 0);
        put(changed, block.changed.into());
        put(sample, t.position_samples as f64);
        put(cycling, t.loop_beats.is_some().into());
        let (a, b) = t.loop_beats.unwrap_or_default();
        put(start, a);
        put(end, b);
    }
    0
}

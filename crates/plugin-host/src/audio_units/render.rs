//! Schedule events and render Audio Unit buffers.

use moss_audio_engine::{AudioProcessor, MAX_BLOCK, NoteEvent, NoteKind, Transport};
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use std::ptr::NonNull;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::{
    Instance,
    parameters::Ranges,
    property::{GLOBAL, set},
};
use crate::{HostError, main_thread::MainThreadDrop, midi::message, vst3::processor::BLOCK_EVENTS};

pub(super) fn format(unit: AudioUnit, rate: f64, effect: bool) -> Result<u32, HostError> {
    HostError::check(
        "setting the maximum block size",
        set(
            unit,
            kAudioUnitProperty_MaximumFramesPerSlice,
            GLOBAL,
            MAX_BLOCK as u32,
        ),
    )?;
    for channels in [2, 1] {
        let stream = AudioStreamBasicDescription {
            mSampleRate: rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        if set(
            unit,
            kAudioUnitProperty_StreamFormat,
            kAudioUnitScope_Output,
            stream,
        ) == 0
            && (!effect
                || set(
                    unit,
                    kAudioUnitProperty_StreamFormat,
                    kAudioUnitScope_Input,
                    stream,
                ) == 0)
        {
            return Ok(channels);
        }
    }
    Err(HostError::Unsupported(
        "mono or stereo float stream at this sample rate",
    ))
}

// AudioBufferList with space for both non-interleaved channels.
#[repr(C)]
struct Buffers {
    count: u32,
    buffers: [AudioBuffer; 2],
}

// The bindings omit this union. An immediate event has a float in the
// duration word and ignores the last two words.
#[repr(C)]
struct Event {
    scope: u32,
    element: u32,
    id: u32,
    kind: AUParameterEventType,
    offset: i32,
    duration: u32,
    start: f32,
    end: f32,
}

unsafe extern "C" {
    fn AudioUnitScheduleParameters(unit: AudioUnit, events: *const Event, count: u32) -> i32;
}

#[derive(Clone, Copy)]
struct Point {
    offset: u32,
    id: u32,
    value: f32,
    order: usize,
    next: Option<(u32, f32)>,
}

pub(crate) struct Processor {
    instance: Arc<MainThreadDrop<Instance>>,
    channels: u32,
    midi: bool,
    /// Whether there is time to wait for a unit that is busy with itself.
    waits: bool,
    /// The last block, or a part of it.
    refused: bool,
    ranges: Ranges,
    updates: rtrb::Consumer<Ranges>,
    retired: rtrb::Producer<Ranges>,
    points: Vec<Point>,
    ramps: Vec<Point>,
    scheduled: Vec<Event>,
    sample: i64,
}

// SAFETY: only this half calls Render and owns the callback buffers. The
// server joins its thread before disposing the instance on the main thread.
unsafe impl Send for Processor {}

impl Processor {
    pub(super) fn new(
        instance: Arc<MainThreadDrop<Instance>>,
        channels: u32,
        midi: bool,
        offline: bool,
        ranges: Ranges,
        updates: rtrb::Consumer<Ranges>,
        retired: rtrb::Producer<Ranges>,
    ) -> Self {
        Self {
            instance,
            channels,
            midi,
            waits: offline,
            refused: false,
            ranges,
            updates,
            retired,
            points: Vec::with_capacity(BLOCK_EVENTS),
            ramps: Vec::with_capacity(BLOCK_EVENTS),
            scheduled: Vec::with_capacity(BLOCK_EVENTS),
            sample: 0,
        }
    }

    fn events(&mut self, notes: &[NoteEvent], frames: u32) {
        if !self.retired.is_full()
            && let Ok(new) = self.updates.pop()
        {
            // The sole producer just checked for space. Drop old maps on the main thread.
            let old = std::mem::replace(&mut self.ranges, new);
            let _ = self.retired.push(old);
        }
        self.points.clear();
        self.ramps.clear();
        for (order, note) in notes.iter().take(BLOCK_EVENTS).enumerate() {
            if note.offset >= frames {
                continue;
            }
            if let NoteKind::Parameter { id, value } = note.kind
                && value.is_finite()
                && let Some(range) = self.ranges.get(&id)
            {
                self.points.push(Point {
                    id,
                    offset: note.offset,
                    value: range.plain(value.into()),
                    order,
                    next: None,
                });
            }
        }
        self.points
            .sort_unstable_by_key(|p| (p.id, p.offset, p.order));
        self.points.dedup_by(|next, first| {
            if next.id != first.id || next.offset != first.offset {
                return false;
            }
            *first = *next;
            true
        });
        for group in self.points.chunk_by_mut(|a, b| a.id == b.id) {
            if self.ranges[&group[0].id].ramp {
                for i in 1..group.len() {
                    group[i - 1].next = Some((group[i].offset, group[i].value));
                }
            }
        }
        self.points.sort_unstable_by_key(|p| p.offset);
    }

    fn schedule(&mut self, start: u32, end: u32, notes: &[NoteEvent]) {
        let unit = self.instance.unit;
        if self.midi {
            for note in notes.iter().take(BLOCK_EVENTS) {
                if (start..end).contains(&note.offset)
                    && let Some((status, a, b)) = message(note)
                {
                    // SAFETY: a music unit, channel one and an offset in this slice.
                    unsafe { MusicDeviceMIDIEvent(unit, status, a, b, note.offset - start) };
                }
            }
        }
        self.scheduled.clear();
        self.ramps.retain(|p| {
            let next = p.next;
            let at = |frame: u32| {
                next.map_or(p.value, |(offset, value)| {
                    p.value
                        + (value - p.value)
                            * ((frame - p.offset) as f32 / (offset - p.offset) as f32)
                })
            };
            self.scheduled.push(Event {
                scope: GLOBAL,
                element: 0,
                id: p.id,
                kind: if next.is_some() {
                    AUParameterEventType::ParameterEvent_Ramped
                } else {
                    AUParameterEventType::ParameterEvent_Immediate
                },
                offset: 0,
                duration: if next.is_some() {
                    end - start
                } else {
                    p.value.to_bits()
                },
                start: at(start),
                end: at(end),
            });
            next.is_some_and(|(offset, _)| offset > end)
        });
        if !self.scheduled.is_empty() {
            // SAFETY: contiguous C events, valid until the call returns.
            let status = unsafe {
                AudioUnitScheduleParameters(
                    unit,
                    self.scheduled.as_ptr(),
                    self.scheduled.len() as u32,
                )
            };
            if status != 0 {
                for p in &self.scheduled {
                    // SAFETY: same global ids and sample offsets as above.
                    unsafe { AudioUnitSetParameter(unit, p.id, GLOBAL, 0, p.start, 0) };
                }
            }
        }
    }
}

#[test]
fn channel_messages_use_midi_byte_ranges() {
    let bytes = |kind| {
        message(&NoteEvent {
            offset: 7,
            key: 0,
            kind,
        })
    };
    assert_eq!(bytes(NoteKind::PitchBend(-1.)), Some((0xe0, 0, 0)));
    assert_eq!(bytes(NoteKind::PitchBend(0.)), Some((0xe0, 0, 64)));
    assert_eq!(bytes(NoteKind::PitchBend(1.)), Some((0xe0, 127, 127)));
    assert_eq!(bytes(NoteKind::Pressure(0.5)), Some((0xd0, 64, 0)));
    assert_eq!(
        bytes(NoteKind::Control {
            controller: 64,
            value: 1.
        }),
        Some((0xb0, 64, 127))
    );
    assert_eq!(
        bytes(NoteKind::Control {
            controller: 128,
            value: 1.
        }),
        None
    );
}

/// Renders again as long as the unit is changing something of its own, which it can
/// tell. A file has the time for that. But one that is not done with it by the deadline
/// has spoiled the file, and does not hold up the rest of it.
fn until_free(waits: &mut bool, deadline: Instant, mut render: impl FnMut() -> i32) -> i32 {
    loop {
        let status = render();
        if !*waits || status != kAudioUnitErr_CannotDoInCurrentContext {
            return status;
        }
        if Instant::now() >= deadline {
            *waits = false;
            return status;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_unit_that_stays_busy_holds_up_one_block_only() {
    const BUSY: i32 = kAudioUnitErr_CannotDoInCurrentContext;
    let soon = || Instant::now() + Duration::from_millis(50);
    let mut waits = true;
    let mut answers = [BUSY, BUSY, 0].into_iter();
    let later = Instant::now() + Duration::from_secs(30);
    assert_eq!(until_free(&mut waits, later, || answers.next().unwrap()), 0);
    let deadline = soon();
    assert_eq!(until_free(&mut waits, deadline, || BUSY), BUSY);
    assert!(Instant::now() >= deadline);
    let mut count = 0;
    let mut render = || {
        count += 1;
        BUSY
    };
    assert_eq!(until_free(&mut waits, later, &mut render), BUSY);
    assert_eq!(count, 1);
}

impl crate::hosted::HostedProcessor for Processor {
    fn has_refused(&self) -> bool {
        self.refused
    }
}

impl AudioProcessor for Processor {
    fn sent_notes(&self) -> &[NoteEvent] {
        // SAFETY: only this thread uses the block. The next render, which writes there,
        // needs `self` exclusively.
        unsafe { (*self.instance.block.get()).sent.as_slice() }
    }

    fn silence(&mut self) {
        // SAFETY: between renders on the one audio thread.
        unsafe { AudioUnitReset(self.instance.unit, GLOBAL, 0) };
    }

    fn process(
        &mut self,
        t: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.refused = false;
        self.events(notes, left.len() as u32);
        // SAFETY: only this thread uses the block, and nothing renders now.
        unsafe { (*self.instance.block.get()).sent.clear() };
        // Some units apply even a scheduled immediate event at frame zero.
        // Split at each point, continuing concurrent ramps across boundaries.
        let mut start = 0;
        let mut index = 0;
        while start < left.len() as u32 {
            while let Some(point) = self.points.get(index).filter(|p| p.offset == start) {
                self.ramps.push(*point);
                index += 1;
            }
            let end = self
                .points
                .get(index)
                .map_or(left.len() as u32, |p| p.offset);
            let range = start as usize..end as usize;
            let (left, right) = (&mut left[range.clone()], &mut right[range]);
            self.render(*t, start, notes, deadline, left, right);
            start = end;
        }
    }
}

impl Processor {
    fn render(
        &mut self,
        mut t: Transport,
        offset: u32,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let frames = left.len();
        // SAFETY: only this thread writes the block. End the mutable borrow
        // before calling the AU, which may pull input from the same storage.
        let block = unsafe { &mut *self.instance.block.get() };
        t.continuous_samples += i64::from(offset);
        if t.playing {
            t.position_samples += i64::from(offset);
            t.position_beats += f64::from(offset) * t.bpm / (60. * block.rate);
            let bar = f64::from(t.time_signature.0) * 4. / f64::from(t.time_signature.1);
            if t.position_beats >= t.bar_start_beats + bar {
                t.bar_start_beats += bar;
                t.bar += 1;
            }
        }
        block.changed = block.transport.is_none_or(|old| {
            old.playing != t.playing
                || old.loop_beats != t.loop_beats
                || old.position_samples + if old.playing { block.frames as i64 } else { 0 }
                    != t.position_samples
        });
        block.transport = Some(t);
        block.frames = frames;
        block.start = offset;
        block.sample = self.sample as f64;
        if self.channels == 1 {
            for ((sample, l), r) in block.input[0].iter_mut().zip(&*left).zip(&*right) {
                *sample = l.midpoint(*r);
            }
        } else {
            block.input[0][..frames].copy_from_slice(left);
            block.input[1][..frames].copy_from_slice(right);
        }
        // Some units send notes at once when they get theirs, so the block has to be ready.
        self.schedule(offset, offset + frames as u32, notes);

        // SAFETY: timestamp consists of numeric fields, unused fields are zero.
        let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
        stamp.mFlags = AudioTimeStampFlags::SampleTimeValid;
        stamp.mSampleTime = self.sample as f64;
        self.sample += frames as i64;
        let mut flags = AudioUnitRenderActionFlags::empty();
        // What it has sent so far stays, because it gets its notes only once.
        // SAFETY: only this thread uses the block, and nothing renders now.
        unsafe { (*self.instance.block.get()).sent.keep() };
        let status = until_free(&mut self.waits, deadline, || {
            // It may have sent notes before it said that it is busy. It sends them again.
            // SAFETY: as above.
            unsafe { (*self.instance.block.get()).sent.back_to_kept() };
            let mut list = Buffers {
                count: self.channels,
                buffers: [left.as_mut_ptr(), right.as_mut_ptr()].map(|p| AudioBuffer {
                    mData: p.cast(),
                    mNumberChannels: 1,
                    mDataByteSize: (frames * 4) as u32,
                }),
            };
            flags = AudioUnitRenderActionFlags::empty();
            // SAFETY: initialized unit, increasing sample times and writable,
            // non-overlapping buffers for all negotiated output channels.
            unsafe {
                AudioUnitRender(
                    self.instance.unit,
                    &mut flags,
                    NonNull::from(&mut stamp),
                    0,
                    frames as u32,
                    NonNull::from(&mut list).cast(),
                )
            }
        });
        self.refused |= status != 0;
        if status != 0
            || flags.contains(AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence)
        {
            left.fill(0.);
            right.fill(0.);
        } else if self.channels == 1 {
            right.copy_from_slice(left)
        }
    }
}

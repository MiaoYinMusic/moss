//! The audio-thread half of a plugin.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{mem, ptr};

use moss_audio_engine::{AudioProcessor, MAX_BLOCK, MAX_EVENTS, NoteEvent, NoteKind, Transport};
use rtrb::{Consumer, Producer};
use vst3::ComWrapper;
use vst3::Steinberg::Vst::ProcessContext_::StatesAndFlags_ as flags;
use vst3::Steinberg::Vst::SymbolicSampleSizes_::kSample32;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, IAudioProcessorTrait, ParamID, ParamValue,
    ProcessContext, ProcessData,
};
use vst3::Steinberg::{int32, kResultOk, uint32};

use crate::main_thread::MainThreadDrop;
use crate::midi::{CONTROLLERS, controller};
use crate::parameters::edits::{Edit, MAX_EDITS, MAX_PENDING_EDITS};
use crate::sent_notes::SentNotes;
use crate::vst3::com::{EventList, ParameterChanges, SentEvents, interface};
use crate::vst3::{BusLayout, Buses, Instance};

/// A full live block plus all retriggers, controllers and parameters that
/// could have accumulated while the child was busy.
pub const BLOCK_EVENTS: usize = MAX_EVENTS + 2 * 128 + CONTROLLERS + MAX_EVENTS;

const IDLE_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const IDLE_RETRIES: u8 = 3;

/// Different parameters a plugin can report per block.
const MAX_OUTPUT_PARAMETERS: usize = 256;

/// A parameter value that the plugin reported while processing.
pub struct OutputValue {
    pub id: ParamID,
    pub value: ParamValue,
    /// [`Instance::states_loaded`] when the block began.
    pub states_loaded: u32,
}

#[derive(Default)]
struct ReceivedEdits {
    from_app: bool,
    native: usize,
}

enum IdleRetry {
    Ready,
    Waiting { at: Instant, remaining: u8 },
    Exhausted,
}

/// Implements the engine's [`AudioProcessor`] for an active VST3 plugin.
pub struct Processor {
    instance: Arc<MainThreadDrop<Instance>>,
    sample_rate: f64,
    inputs: BusBuffers,
    keyed: bool,
    outputs: BusBuffers,
    notes: ComWrapper<EventList>,
    output_events: ComWrapper<SentEvents>,
    /// Those of the last block.
    sent: SentNotes,
    parameters: ComWrapper<ParameterChanges>,
    played: HashMap<u32, usize>,
    output_parameters: ComWrapper<ParameterChanges>,
    edits: Consumer<Edit>,
    /// Knobs of its window, until the plugin has accepted a call with them.
    kept: Vec<Edit>,
    native_revision: u32,
    idle_retry: IdleRetry,
    output_values: Producer<OutputValue>,
    /// The last block, see `HostedProcessor::has_refused`.
    pub refused: bool,
}

// SAFETY: `BusBuffers` only points into its own heap memory. The event and
// parameter lists are not `Sync`, but nothing except this processor refers to
// them, and plugins may use them during `process` only. So everything moves
// between threads together. `Instance` is `Send` and `Sync` by itself.
unsafe impl Send for Processor {}

impl Processor {
    /// Main thread. Tells the plugin that processing begins.
    pub fn new(
        instance: Arc<MainThreadDrop<Instance>>,
        buses: Buses,
        sample_rate: f64,
        edits: Consumer<Edit>,
        output_values: Producer<OutputValue>,
    ) -> Self {
        // SAFETY: the plugin is active. The call is optional for plugins, many
        // answer "not implemented".
        unsafe { instance.processor.setProcessing(1) };
        Self {
            instance,
            sample_rate,
            keyed: false,
            inputs: BusBuffers::new(buses.inputs),
            outputs: BusBuffers::new(buses.outputs),
            notes: EventList::new(MAX_EVENTS + 2 * 128),
            output_events: SentEvents::new(),
            sent: SentNotes::new(),
            played: HashMap::with_capacity(crate::MAX_PARAMETERS),
            parameters: ParameterChanges::input(MAX_PENDING_EDITS + 1 + BLOCK_EVENTS),
            output_parameters: ParameterChanges::new(MAX_OUTPUT_PARAMETERS),
            edits,
            kept: Vec::with_capacity(MAX_PENDING_EDITS),
            native_revision: 0,
            idle_retry: IdleRetry::Ready,
            output_values,
            refused: false,
        }
    }

    fn receive_edits(&mut self) -> ReceivedEdits {
        let mut received = ReceivedEdits::default();
        let edits = &self.instance.handler.edits;
        self.kept.retain(|edit| edits.is_current(edit));
        let kept = self.kept.len();
        received.native = kept;
        for edit in &self.kept {
            self.parameters.push(edit.id, 0, edit.value, false);
        }
        for _ in 0..MAX_EDITS {
            let Ok(edit) = self.edits.pop() else {
                break;
            };
            received.from_app |= edit.from_app;
            if !edits.is_current(&edit) {
                continue;
            }
            self.parameters.push(edit.id, 0, edit.value, false);
            // An app refusal is reported to its caller. Keep the native edit for retry.
            if !edit.from_app {
                received.native += 1;
                if let Some(index) = self.kept.iter().position(|kept| kept.id == edit.id) {
                    self.kept[index] = edit;
                } else {
                    self.kept.push(edit);
                }
            }
        }
        if received.native > kept {
            self.idle_retry = IdleRetry::Ready;
        }
        received
    }

    /// The plugin has got what [`receive_edits`](Self::receive_edits) has collected.
    fn finish_edits(&mut self, received: ReceivedEdits, is_accepted: bool) {
        if is_accepted {
            self.kept.clear();
            self.idle_retry = IdleRetry::Ready;
        }
        let edits = &self.instance.handler.edits;
        edits.finish_native(received.native - self.kept.len());
        if received.from_app {
            edits.finish(is_accepted);
        }
    }

    /// With no stream, use the VST3 parameter flush on the same audio
    /// thread. There are no audio buses, samples or transport to advance.
    /// Knobs in the window count, too: the settings are saved without a block.
    pub fn flush_if_idle(&mut self) {
        self.flush_if_due(Instant::now());
    }

    fn flush_if_due(&mut self, now: Instant) {
        if self.edits.is_empty() && self.kept.is_empty() {
            return;
        }
        let revision = self.instance.handler.edits.native_revision();
        // A full retained batch leaves a newer turn on the main thread.
        if self.kept.len() == MAX_PENDING_EDITS && self.native_revision != revision {
            self.idle_retry = IdleRetry::Ready;
        }
        self.native_revision = revision;
        let can_retry = match self.idle_retry {
            IdleRetry::Ready => true,
            IdleRetry::Waiting { at, .. } => now >= at,
            IdleRetry::Exhausted => false,
        };
        if self.edits.is_empty() && !can_retry {
            return;
        }
        if self.instance.handler.edits.try_begin_state_or_edits() {
            self.flush_edits(now);
            self.instance.handler.edits.end_state_or_edits();
        }
    }

    fn flush_edits(&mut self, now: Instant) {
        self.parameters.clear();
        let received = self.receive_edits();
        if !received.from_app && self.kept.is_empty() {
            // It has got other settings meanwhile.
            self.finish_edits(received, true);
            return;
        }
        self.parameters.prepare();
        self.output_parameters.clear();
        self.notes.clear();
        self.output_events.begin(0);
        // SAFETY: all-zero is valid for this C struct. Null buses and context
        // denote a parameter-only call.
        let mut data: ProcessData = unsafe { mem::zeroed() };
        data.processMode = self.instance.process_mode;
        data.symbolicSampleSize = kSample32 as int32;
        data.inputEvents = interface(&self.notes);
        data.outputEvents = interface(&self.output_events);
        data.inputParameterChanges = interface(&self.parameters);
        data.outputParameterChanges = interface(&self.output_parameters);
        // SAFETY: all populated pointers live for this call.
        let result = unsafe { self.instance.processor.process(&mut data) };
        let accepted = result == kResultOk;
        self.finish_edits(received, accepted);
        if !accepted && !self.kept.is_empty() {
            let remaining = match self.idle_retry {
                IdleRetry::Ready => IDLE_RETRIES,
                IdleRetry::Waiting { at, remaining } if now >= at => remaining - 1,
                IdleRetry::Waiting { .. } | IdleRetry::Exhausted => return,
            };
            self.idle_retry = if remaining == 0 {
                IdleRetry::Exhausted
            } else {
                IdleRetry::Waiting {
                    at: now + IDLE_RETRY_INTERVAL,
                    remaining,
                }
            };
        }
    }
}

impl AudioProcessor for Processor {
    fn sent_notes(&self) -> &[NoteEvent] {
        self.sent.as_slice()
    }
    fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if self.refused {
            l.fill(0.0);
            r.fill(0.0);
        } else if let Some(range) = self.outputs.pairs.get(usize::from(pair)) {
            self.outputs.read(range.clone(), l, r);
        }
    }
    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        if !self.inputs.auxiliary.is_empty() {
            self.inputs.clear(l.len());
            self.inputs.write(self.inputs.auxiliary.clone(), l, r);
            self.keyed = true;
        }
    }
    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        _deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let states_loaded = self.instance.states_loaded();
        let frames = left.len();
        if !std::mem::take(&mut self.keyed) {
            self.inputs.clear(frames);
        }
        self.inputs.write_main(left, right);
        self.outputs.clear(frames);
        self.parameters.clear();
        let received = if (!self.edits.is_empty() || !self.kept.is_empty())
            && self.instance.handler.edits.try_begin_state_or_edits()
        {
            Some(self.receive_edits())
        } else {
            None
        };
        self.notes.clear();
        for note in notes.iter().take(BLOCK_EVENTS) {
            if let Some((number, value)) = controller(note.kind) {
                if let Some(id) = self.instance.midi.parameter(number) {
                    self.parameters.push(id, note.offset as i32, value, true);
                }
            } else {
                self.notes.push_note(note);
            }
        }
        // Automation wins ties with MIDI even if the engine delivered it first.
        for note in notes.iter().take(BLOCK_EVENTS) {
            if let NoteKind::Parameter { id, value } = note.kind {
                self.parameters
                    .push(id, note.offset as i32, f64::from(value), true);
            }
        }
        self.parameters.prepare();
        self.output_events.begin(frames);
        self.output_parameters.clear();

        let mut context = process_context(transport, self.sample_rate);
        let mut data = ProcessData {
            processMode: self.instance.process_mode,
            symbolicSampleSize: kSample32 as int32,
            numSamples: frames as i32,
            numInputs: self.inputs.count(),
            numOutputs: self.outputs.count(),
            inputs: self.inputs.as_vst3(),
            outputs: self.outputs.as_vst3(),
            inputParameterChanges: interface(&self.parameters),
            outputParameterChanges: interface(&self.output_parameters),
            inputEvents: interface(&self.notes),
            outputEvents: interface(&self.output_events),
            processContext: &mut context,
        };
        // SAFETY: the plugin is active, and every pointer in `data` is valid
        // during the call.
        let result = unsafe { self.instance.processor.process(&mut data) };
        self.output_events.finish(&mut self.sent);

        if let Some(received) = received {
            self.finish_edits(received, result == kResultOk);
            self.instance.handler.edits.end_state_or_edits();
        }
        self.refused = result != kResultOk;
        if !self.refused {
            // One that only makes notes lets the sound pass.
            if !self.instance.only_makes_notes() {
                self.outputs.read_main(left, right);
            }
            for (id, value) in self.parameters.played_values() {
                self.instance
                    .playback
                    .played(&mut self.played, id, value, states_loaded);
            }
        } else {
            left.fill(0.0);
            right.fill(0.0);
        }
        for (id, value) in self.output_parameters.newest_values() {
            // Only for display: when the main thread is behind, values are lost.
            let _ = self.output_values.push(OutputValue {
                id,
                value,
                states_loaded,
            });
        }
    }
}

impl Drop for Processor {
    /// Tells the plugin that processing ended. Deactivating it is up to the last
    /// owner of `instance`.
    fn drop(&mut self) {
        // SAFETY: allowed on the main and the audio thread, and `process` is not
        // running, because `self` is borrowed exclusively.
        unsafe { self.instance.processor.setProcessing(0) };
    }
}

fn process_context(transport: &Transport, sample_rate: f64) -> ProcessContext {
    let mut state = flags::kProjectTimeMusicValid
        | flags::kBarPositionValid
        | flags::kTempoValid
        | flags::kTimeSigValid
        | flags::kContTimeValid;
    if transport.playing {
        state |= flags::kPlaying;
    }
    // SAFETY: all-zero is valid for this plain C struct.
    let mut context: ProcessContext = unsafe { mem::zeroed() };
    if let Some((start, end)) = transport.loop_beats {
        state |= flags::kCycleActive | flags::kCycleValid;
        context.cycleStartMusic = start;
        context.cycleEndMusic = end;
    }
    context.state = state as uint32;
    context.sampleRate = sample_rate;
    context.projectTimeSamples = transport.position_samples;
    context.continousTimeSamples = transport.continuous_samples;
    context.projectTimeMusic = transport.position_beats;
    context.barPositionMusic = transport.bar_start_beats;
    context.tempo = transport.bpm;
    let (beats, unit) = transport.time_signature;
    context.timeSigNumerator = beats.into();
    context.timeSigDenominator = unit.into();
    context
}

/// Memory for every channel of all buses in one direction. Plugins expect it
/// for inactive buses too.
struct BusBuffers {
    /// The channels of all buses, one bus after the other.
    channels: Box<[[f32; MAX_BLOCK]]>,
    /// The part of `channels` that belongs to the main bus.
    main: Range<usize>,
    auxiliary: Range<usize>,
    pairs: Vec<Range<usize>>,
    channel_counts: Vec<usize>,
    /// What [`as_vst3`](Self::as_vst3) hands out. Meaningless at other times.
    pointers: Box<[*mut f32]>,
    buses: Box<[AudioBusBuffers]>,
}

impl BusBuffers {
    fn new(layout: BusLayout) -> Self {
        let counts = layout.channels;
        let total = counts.iter().sum();
        let range = |main: usize| {
            let start = counts[..main].iter().sum();
            start..start + counts[main]
        };
        let main = layout.main.map_or(0..0, range);
        let auxiliary = layout.auxiliary.map_or(0..0, range);
        let pairs = layout
            .main
            .into_iter()
            .chain((0..counts.len()).filter(|&i| Some(i) != layout.main))
            .take(16)
            .map(range)
            .collect();
        Self {
            channels: vec![[0.0; MAX_BLOCK]; total].into(),
            main,
            auxiliary,
            pairs,
            pointers: vec![ptr::null_mut(); total].into(),
            buses: vec![bus_buffers(0, ptr::null_mut()); counts.len()].into(),
            channel_counts: counts,
        }
    }

    fn count(&self) -> i32 {
        self.buses.len() as i32
    }

    /// The buffers in the form the plugin wants. Built anew for every block, so
    /// nothing that a plugin does to the structs or pointers lasts.
    fn as_vst3(&mut self) -> *mut AudioBusBuffers {
        if self.buses.is_empty() {
            return ptr::null_mut();
        }
        for (pointer, channel) in self.pointers.iter_mut().zip(&mut self.channels) {
            *pointer = channel.as_mut_ptr();
        }
        let mut pointers = self.pointers.as_mut_ptr();
        for (bus, count) in self.buses.iter_mut().zip(&self.channel_counts) {
            *bus = bus_buffers(*count, pointers);
            // SAFETY: the counts add up to the number of pointers.
            pointers = unsafe { pointers.add(*count) };
        }
        self.buses.as_mut_ptr()
    }

    /// Silences the first `frames` samples of every channel.
    fn clear(&mut self, frames: usize) {
        for channel in &mut self.channels {
            channel[..frames].fill(0.0);
        }
    }

    /// Feeds a stereo signal to the main bus, if there is one. A mono bus gets
    /// the average, and channels beyond the second stay silent.
    fn write_main(&mut self, left: &[f32], right: &[f32]) {
        self.write(self.main.clone(), left, right);
    }

    fn write(&mut self, range: Range<usize>, left: &[f32], right: &[f32]) {
        match &mut self.channels[range] {
            [] => {}
            [mono] => {
                for ((sample, left), right) in mono.iter_mut().zip(left).zip(right) {
                    *sample = left.midpoint(*right);
                }
            }
            [first, second, ..] => {
                first[..left.len()].copy_from_slice(left);
                second[..right.len()].copy_from_slice(right);
            }
        }
    }

    /// Takes the stereo signal from the main bus. Silence if there is none.
    fn read_main(&self, left: &mut [f32], right: &mut [f32]) {
        self.read(self.main.clone(), left, right);
    }
    fn read(&self, range: Range<usize>, left: &mut [f32], right: &mut [f32]) {
        let (first, second) = match &self.channels[range] {
            [] => {
                left.fill(0.0);
                right.fill(0.0);
                return;
            }
            [mono] => (mono, mono),
            [first, second, ..] => (first, second),
        };
        left.copy_from_slice(&first[..left.len()]);
        right.copy_from_slice(&second[..right.len()]);
    }
}

fn bus_buffers(channel_count: usize, channels: *mut *mut f32) -> AudioBusBuffers {
    AudioBusBuffers {
        numChannels: channel_count as i32,
        silenceFlags: 0,
        __field0: AudioBusBuffers__type0 {
            channelBuffers32: channels,
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use moss_audio_engine::NoteKind;
    use rtrb::RingBuffer;

    use super::*;
    use crate::state::State;
    use crate::vst3::test_plugin::{Bus, COMPONENT_ID, ECHO, LEVEL, TestPlugin};

    const MAIN_STEREO: Bus = bus(2, true);
    const FRAMES: usize = 8;
    const TRANSPORT: Transport = Transport {
        playing: true,
        bpm: 90.0,
        position_beats: 6.5,
        time_signature: (7, 8),
        bar_start_beats: 3.5,
        bar: 0,
        position_samples: 208_000,
        continuous_samples: 5,
        loop_beats: Some((4.0, 8.0)),
    };

    const fn bus(channels: usize, main: bool) -> Bus {
        Bus { channels, main }
    }

    /// Counts the allocations of each thread.
    struct CountingAllocator;

    thread_local! {
        pub(crate) static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    }

    // SAFETY: passes everything on to the system allocator.
    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOCATIONS.set(ALLOCATIONS.get() + 1);
            // SAFETY: same contract.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            ALLOCATIONS.set(ALLOCATIONS.get() + 1);
            // SAFETY: same contract.
            unsafe { System.dealloc(pointer, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: CountingAllocator = CountingAllocator;

    struct Fixture {
        plugin: TestPlugin,
        processor: Processor,
        instance: Arc<MainThreadDrop<Instance>>,
        edits: Producer<Edit>,
        output_values: Consumer<OutputValue>,
    }

    impl Fixture {
        fn new(inputs: &[Bus], outputs: &[Bus]) -> Self {
            Self::with_events(inputs, outputs, [0; 2])
        }

        fn with_events(inputs: &[Bus], outputs: &[Bus], event_buses: [i32; 2]) -> Self {
            let plugin = TestPlugin::new(inputs, outputs);
            plugin.script().event_buses = event_buses;
            let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
            let buses = instance.activate(48_000.0, false).unwrap();
            let instance = Arc::new(MainThreadDrop::new(instance));
            let (edits, edits_out) = RingBuffer::new(16);
            let (output_values_in, output_values) = RingBuffer::new(2);
            Self {
                processor: Processor::new(
                    instance.clone(),
                    buses,
                    48_000.0,
                    edits_out,
                    output_values_in,
                ),
                plugin,
                instance,
                edits,
                output_values,
            }
        }

        /// Processes a block of 0.5 on the left and 1.0 on the right, and returns
        /// the first sample of each side.
        fn process(&mut self, notes: &[NoteEvent]) -> (f32, f32) {
            let (mut left, mut right) = ([0.5; FRAMES], [1.0; FRAMES]);
            self.processor
                .process(&TRANSPORT, notes, Instant::now(), &mut left, &mut right);
            (left[0], right[0])
        }
    }

    #[test]
    fn only_the_main_input_gets_the_signal() {
        let mut fixture = Fixture::new(&[bus(2, false), MAIN_STEREO], &[MAIN_STEREO]);
        assert_eq!(fixture.process(&[]), (1.0, 2.0));
        assert_eq!(fixture.plugin.script().seen_inputs, [0.0, 0.0, 0.5, 1.0]);

        let mut fixture = Fixture::new(&[bus(2, false)], &[MAIN_STEREO]);
        fixture.process(&[]);
        assert_eq!(fixture.plugin.script().seen_inputs, [0.0, 0.0]);
    }

    #[test]
    fn side_chain_reaches_only_the_first_auxiliary_for_one_block() {
        let mut f = Fixture::new(&[bus(1, false), MAIN_STEREO, bus(2, false)], &[MAIN_STEREO]);
        f.processor.side_chain(&[0.2; FRAMES], &[0.6; FRAMES]);
        f.process(&[]);
        assert_eq!(f.plugin.script().seen_inputs, [0.4, 0.5, 1., 0., 0.]);
        f.process(&[]);
        assert_eq!(f.plugin.script().seen_inputs, [0., 0.5, 1., 0., 0.]);
    }

    #[test]
    fn mono_average_cannot_overflow() {
        let mut fixture = Fixture::new(&[bus(1, true)], &[MAIN_STEREO]);
        let inputs = &mut fixture.processor.inputs;
        inputs.write_main(&[f32::MAX, f32::MIN, 0.5], &[f32::MAX, f32::MIN, 1.0]);
        assert_eq!(&inputs.channels[0][..3], &[f32::MAX, f32::MIN, 0.75]);
    }

    #[test]
    fn converts_other_channel_counts() {
        let mut fixture = Fixture::new(&[bus(1, true)], &[bus(1, true)]);
        assert_eq!(fixture.process(&[]), (1.0, 1.0));
        assert_eq!(fixture.plugin.script().seen_inputs, [0.75]);

        let mut fixture = Fixture::new(&[bus(4, true)], &[bus(1, false), bus(4, true)]);
        assert_eq!(fixture.process(&[]), (1.0, 2.0));
        assert_eq!(fixture.plugin.script().seen_inputs, [0.5, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn silence_without_usable_output() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[]);
        assert_eq!(fixture.process(&[]), (0.0, 0.0));

        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO, bus(2, false)]);
        for (failing_call, (left, right)) in [(Some("process"), (0.0, 0.0)), (None, (1.0, 2.0))] {
            fixture.plugin.script().failing_call = failing_call;
            let expected = ([left; FRAMES], [right; FRAMES]);

            let (mut l, mut r) = ([0.5; FRAMES], [1.0; FRAMES]);
            fixture
                .processor
                .process(&TRANSPORT, &[], Instant::now(), &mut l, &mut r);
            assert_eq!((l, r), expected);

            let (mut l, mut r) = ([0.0; FRAMES], [0.0; FRAMES]);
            fixture.processor.output_pair(1, &mut l, &mut r);
            assert_eq!((l, r), expected);
        }
    }

    #[test]
    fn sends_notes_and_lets_the_sound_pass_if_it_makes_none() {
        for (outputs, sound) in [(&[][..], (0.5, 1.0)), (&[MAIN_STEREO], (1.0, 2.0))] {
            let mut fixture = Fixture::with_events(&[], outputs, [1, 1]);
            assert!(fixture.instance.takes_notes() && fixture.instance.sends_notes());
            assert_eq!(fixture.instance.only_makes_notes(), outputs.is_empty());
            let on = NoteEvent {
                offset: 3,
                key: 60,
                kind: NoteKind::On { velocity: 1.0 },
            };
            let off = NoteEvent {
                offset: 7,
                key: 60,
                kind: NoteKind::Off,
            };
            let before = ALLOCATIONS.get();
            // The test plugin sends what it hears.
            assert_eq!(fixture.process(&[on, off]), sound);
            assert_eq!(fixture.processor.sent_notes(), [on, off]);
            assert_eq!(fixture.process(&[]), sound);
            assert_eq!(fixture.processor.sent_notes(), []);
            assert_eq!(ALLOCATIONS.get(), before);
        }
    }

    #[test]
    fn passes_notes_and_parameters_without_allocating() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let edits = &fixture.instance.handler.edits;
        for id in 1..=3 {
            edits.record(id, f64::from(id) / 10.0);
        }
        edits.send(&mut fixture.edits);
        let note = NoteEvent {
            offset: 3,
            key: 60,
            kind: NoteKind::On { velocity: 1.0 },
        };

        let before = ALLOCATIONS.get();
        fixture.process(&[note, note]);
        assert_eq!(ALLOCATIONS.get(), before);

        let script = fixture.plugin.script();
        assert_eq!(script.seen_notes, 2);
        assert_eq!(script.seen_edits, [(1, 0.1), (2, 0.2), (3, 0.3)]);
        // The third value does not fit into the ring and is lost.
        for id in 1..=2 {
            let output = fixture.output_values.pop().unwrap();
            let expected = (id + ECHO, f64::from(id) / 10.0);
            assert_eq!((output.id, output.value), expected);
        }
        assert!(fixture.output_values.pop().is_err());
    }

    #[test]
    fn plays_sorted_points_with_automation_winning_ties() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let point = |offset, id, value| NoteEvent {
            offset,
            key: 0,
            kind: NoteKind::Parameter { id, value },
        };
        let notes = [
            point(5, 64, 2.0),
            point(2, 64, 0.25),
            NoteEvent {
                offset: 2,
                key: 0,
                kind: NoteKind::Control {
                    controller: 64,
                    value: 0.75,
                },
            },
            point(1, 65, -1.0),
            point(3, 65, 0.5),
            point(6, 64, f32::NAN),
            point(7, 66, f32::INFINITY),
        ];
        let before = ALLOCATIONS.get();
        fixture.process(&notes);
        assert_eq!(ALLOCATIONS.get(), before);
        {
            let script = fixture.plugin.script();
            assert_eq!(
                script.seen_points,
                [(64, 2, 0.25), (64, 5, 1.0), (65, 1, 0.0), (65, 3, 0.5)]
            );
            assert_eq!(script.seen_edits, [(64, 1.0), (65, 0.5)]);
        }
        let mut pending = HashMap::new();
        fixture.instance.playback.collect(0, &mut pending);
        assert_eq!(pending, HashMap::from([(64, 1.0), (65, 0.5)]));
    }

    #[test]
    fn every_event_can_have_a_different_id_without_allocating() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let events = std::array::from_fn::<_, MAX_EVENTS, _>(|i| NoteEvent {
            offset: (i % FRAMES) as u32,
            key: 0,
            kind: NoteKind::Parameter {
                id: i as u32,
                value: 0.5,
            },
        });
        let before = ALLOCATIONS.get();
        fixture.process(&events);
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(fixture.plugin.script().seen_points.len(), MAX_EVENTS);
    }

    #[test]
    fn catalog_handles_bad_utf16_and_flags() {
        let fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let catalog = crate::parameters::Catalog::read(fixture.instance.controller().unwrap());
        assert_eq!(catalog.parameters.len(), 6);
        assert!(catalog.get(1002).unwrap().is_list);
        assert_eq!(catalog.get(1001).unwrap().group, "");
        assert_eq!(catalog.get(1002).unwrap().group, "Filter");
        assert_eq!(catalog.get(1005).unwrap().title, "Parameter 1005");
        assert_eq!(catalog.get(1006).unwrap().title, "Parameter 1006");
        assert!(catalog.get(1007).is_err());
    }

    #[test]
    fn callbacks_during_audio_are_allocation_free_and_ignore_host_updates() {
        use crate::ParameterEdit::*;
        use vst3::Steinberg::Vst::{IComponentHandler2Trait, IComponentHandlerTrait};
        let fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let handler = &fixture.instance.handler;
        let before = ALLOCATIONS.get();
        // SAFETY: the test handler lives throughout, no pointer arguments.
        unsafe {
            handler.setting(1, || {
                handler.beginEdit(1);
                handler.performEdit(1, 0.25);
                handler.endEdit(1);
                handler.setDirty(1);
            });
            handler.performEdit(2, f64::INFINITY);
            handler.performEdit(3, 1.5);
        }
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(handler.changes(), 1);
        assert!(
            handler
                .gestures
                .take()
                .iter()
                .map(|e| e.edit)
                .eq([Moved(3, 1.0)])
        );
    }

    #[test]
    fn a_running_processor_applies_app_edits_to_the_next_block() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let edit = fixture.instance.handler.edits.app_edit(1001, 0.875);
        fixture.edits.push(edit).unwrap();
        assert!(fixture.instance.handler.edits.waiting());
        let before = ALLOCATIONS.get();
        fixture.process(&[]);
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(fixture.plugin.script().seen_points, [(1001, 0, 0.875)]);
        assert!(!fixture.instance.handler.edits.waiting());
        fixture.process(&[]);
        assert!(fixture.plugin.script().seen_points.is_empty());
    }

    #[test]
    fn idle_edits_flush_once_and_report_processor_refusal() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        fixture.plugin.script().failing_call = Some("process");
        let edits = &fixture.instance.handler.edits;
        fixture.edits.push(edits.app_edit(1001, 0.25)).unwrap();
        let before = ALLOCATIONS.get();
        fixture.processor.flush_if_idle();
        assert_eq!(ALLOCATIONS.get(), before);
        assert!(edits.take_refusal());
        assert!(!edits.waiting());
        assert_eq!(fixture.plugin.script().seen_points, [(1001, 0, 0.25)]);
        assert!(fixture.plugin.script().seen_inputs.is_empty());
        fixture.plugin.script().seen_points.clear();
        fixture.processor.flush_if_idle();
        assert!(fixture.plugin.script().seen_points.is_empty());
    }

    /// A bypassed plug-in gets no blocks, and its window stays open.
    #[test]
    fn a_knob_of_the_window_reaches_an_idle_processor() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let edits = &fixture.instance.handler.edits;
        edits.record(1001, 0.25);
        edits.send(&mut fixture.edits);
        let before = ALLOCATIONS.get();
        fixture.processor.flush_if_idle();
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(fixture.plugin.script().seen_points, [(1001, 0, 0.25)]);
        assert!(!edits.waiting());
        fixture.plugin.script().seen_points.clear();
        fixture.processor.flush_if_idle();
        assert!(fixture.plugin.script().seen_points.is_empty(), "only once");
    }

    #[test]
    fn a_save_fails_while_a_native_edit_is_pending() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let edits = &fixture.instance.handler.edits;
        edits.record(LEVEL, 0.25);
        let save = || fixture.instance.save_state(&COMPONENT_ID);
        assert!(matches!(
            save(),
            Err(crate::HostError::PendingParameterEdits)
        ));
        edits.send(&mut fixture.edits);
        assert!(matches!(
            save(),
            Err(crate::HostError::PendingParameterEdits)
        ));

        fixture.plugin.script().failing_call = Some("process");
        fixture.processor.flush_if_due(Instant::now());
        assert!(matches!(
            save(),
            Err(crate::HostError::PendingParameterEdits)
        ));
    }

    #[test]
    fn another_idle_refusal_waits_a_full_interval_before_retrying() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let edits = &fixture.instance.handler.edits;
        edits.record(LEVEL, 0.25);
        edits.send(&mut fixture.edits);
        fixture.plugin.script().failing_call = Some("process");
        let mut now = Instant::now();
        fixture.processor.flush_if_due(now);

        for _ in 0..3 {
            fixture.plugin.script().seen_points.clear();
            fixture.processor.flush_if_due(now);
            fixture
                .processor
                .flush_if_due(now + IDLE_RETRY_INTERVAL - Duration::from_millis(1));
            assert!(fixture.plugin.script().seen_points.is_empty());

            now += IDLE_RETRY_INTERVAL;
            let before = ALLOCATIONS.get();
            fixture.processor.flush_if_due(now);
            assert_eq!(ALLOCATIONS.get(), before);
            assert_eq!(fixture.plugin.script().seen_points, [(LEVEL, 0, 0.25)]);
        }
    }

    #[test]
    fn an_idle_processor_stops_retrying_a_knob_that_keeps_being_refused() {
        for receives_audio in [false, true] {
            let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
            fixture.plugin.script().component_level = Some(0.75);
            let instance = fixture.instance.clone();
            let edits = &instance.handler.edits;
            edits.record(LEVEL, 0.25);
            edits.send(&mut fixture.edits);
            fixture.plugin.script().failing_call = Some("process");
            let now = Instant::now();
            for interval in 0..=3 {
                fixture
                    .processor
                    .flush_if_due(now + interval * IDLE_RETRY_INTERVAL);
            }

            for interval in [4, 5, 100] {
                fixture.plugin.script().seen_points.clear();
                fixture
                    .processor
                    .flush_if_due(now + interval * IDLE_RETRY_INTERVAL);
                assert!(fixture.plugin.script().seen_points.is_empty());
            }
            assert!(matches!(
                fixture.instance.save_state(&COMPONENT_ID),
                Err(crate::HostError::PendingParameterEdits)
            ));

            let value = if receives_audio {
                fixture.plugin.script().failing_call = None;
                fixture.process(&[]);
                0.25_f64
            } else {
                edits.record(LEVEL, 0.875);
                edits.send(&mut fixture.edits);
                let next = now + 100 * IDLE_RETRY_INTERVAL;
                fixture.processor.flush_if_due(next);
                assert_eq!(fixture.plugin.script().seen_points, [(LEVEL, 0, 0.875)]);
                fixture.plugin.script().failing_call = None;
                fixture.processor.flush_if_due(next + IDLE_RETRY_INTERVAL);
                0.875
            };
            let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
            let state = State::decode(&saved, &COMPONENT_ID).unwrap();
            assert_eq!(state.component, &value.to_le_bytes());
        }
    }

    #[test]
    fn a_new_knob_restarts_idle_retries_when_the_refused_batch_is_full() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        fixture.plugin.script().component_level = Some(0.75);
        let (mut ring, receiver) = RingBuffer::new(MAX_PENDING_EDITS);
        fixture.processor.edits = receiver;
        let edits = &fixture.instance.handler.edits;
        edits.record(LEVEL, 0.25);
        for id in 1..MAX_PENDING_EDITS as ParamID {
            edits.record(LEVEL + id, 0.5);
        }
        edits.send(&mut ring);
        fixture.plugin.script().failing_call = Some("process");
        let now = Instant::now();
        for interval in 0..=4 {
            fixture
                .processor
                .flush_if_due(now + interval * IDLE_RETRY_INTERVAL);
        }

        fixture.plugin.script().seen_points.clear();
        let later = now + 5 * IDLE_RETRY_INTERVAL;
        fixture.processor.flush_if_due(later);
        assert!(fixture.plugin.script().seen_points.is_empty());

        fixture.plugin.script().failing_call = None;
        edits.record(LEVEL, 0.875);
        edits.send(&mut ring);
        assert!(
            fixture.processor.edits.is_empty(),
            "the full batch is still held"
        );
        fixture.processor.flush_if_due(later);
        edits.send(&mut ring);
        fixture.processor.flush_if_due(later);
        let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        assert_eq!(state.component, &0.875_f64.to_le_bytes());
    }

    #[test]
    fn app_calls_before_the_next_idle_retry_do_not_use_up_its_budget() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        fixture.plugin.script().component_level = Some(0.75);
        let edits = &fixture.instance.handler.edits;
        edits.record(LEVEL, 0.25);
        edits.send(&mut fixture.edits);
        fixture.plugin.script().failing_call = Some("process");
        let now = Instant::now();
        fixture.processor.flush_if_due(now);
        for _ in 0..3 {
            fixture.edits.push(edits.app_edit(LEVEL + 1, 0.5)).unwrap();
            fixture.processor.flush_if_due(now);
            assert!(edits.take_refusal());
        }

        fixture.plugin.script().failing_call = None;
        fixture.processor.flush_if_due(now + IDLE_RETRY_INTERVAL);
        let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        assert_eq!(state.component, &0.25_f64.to_le_bytes());
    }

    #[test]
    fn repeated_refusals_do_not_lose_edits_beyond_one_batch() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        fixture.plugin.script().component_level = Some(0.75);
        let (mut ring, receiver) = RingBuffer::new(MAX_PENDING_EDITS + 1);
        fixture.processor.edits = receiver;
        let edits = &fixture.instance.handler.edits;
        for id in 0..MAX_PENDING_EDITS as ParamID {
            edits.record(id, 0.5);
        }
        edits.send(&mut ring);
        fixture.plugin.script().failing_call = Some("process");
        let now = Instant::now();
        fixture.processor.flush_if_due(now);

        fixture.processor.flush_if_due(now);
        edits.record(LEVEL, 0.25);
        edits.send(&mut ring);
        let due = now + IDLE_RETRY_INTERVAL;
        fixture.processor.flush_if_due(due);
        fixture.plugin.script().failing_call = None;
        let before = ALLOCATIONS.get();
        fixture.processor.flush_if_due(due + IDLE_RETRY_INTERVAL);
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(fixture.plugin.script().seen_points.len(), MAX_PENDING_EDITS);
        assert!(edits.has_pending_native());

        edits.send(&mut ring);
        fixture.processor.flush_if_due(due + IDLE_RETRY_INTERVAL);
        let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        assert_eq!(state.component, &0.25_f64.to_le_bytes());
    }

    #[test]
    fn a_refused_app_edit_does_not_replace_a_waiting_native_edit() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let edits = &fixture.instance.handler.edits;
        edits.record(LEVEL, 0.25);
        edits.send(&mut fixture.edits);
        fixture.plugin.script().failing_call = Some("process");
        let now = Instant::now();
        fixture.processor.flush_if_due(now);

        fixture.edits.push(edits.app_edit(LEVEL, 0.875)).unwrap();
        fixture.processor.flush_if_due(now);
        assert!(edits.take_refusal());
        assert_eq!(fixture.plugin.script().seen_points, [(LEVEL, 0, 0.875)]);

        fixture.plugin.script().failing_call = None;
        fixture.process(&[]);
        assert_eq!(fixture.plugin.script().seen_points, [(LEVEL, 0, 0.25)]);
    }

    /// Not every plug-in can take a call without buses.
    #[test]
    fn a_knob_of_the_window_that_is_refused_comes_with_the_next_call() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let instance = fixture.instance.clone();
        let edits = &instance.handler.edits;
        let turn = |ring: &mut Producer<Edit>, id, value| {
            edits.record(id, value);
            edits.send(ring);
        };
        fixture.plugin.script().failing_call = Some("process");
        turn(&mut fixture.edits, 1001, 0.25);
        turn(&mut fixture.edits, 1002, 0.75);
        let before = ALLOCATIONS.get();
        fixture.processor.flush_if_idle();
        assert_eq!(ALLOCATIONS.get(), before);
        // What Moss has turned is refused for good, because it says so.
        let of_moss = edits.app_edit(1003, 0.5);
        fixture.edits.push(of_moss).unwrap();
        turn(&mut fixture.edits, 1001, 0.5);
        fixture.processor.flush_if_idle();
        assert!(edits.take_refusal());

        fixture.plugin.script().failing_call = None;
        fixture.process(&[]);
        let seen = std::mem::take(&mut fixture.plugin.script().seen_points);
        assert_eq!(seen, [(1001, 0, 0.5), (1002, 0, 0.75)]);
        fixture.process(&[]);
        assert!(fixture.plugin.script().seen_points.is_empty(), "only once");

        fixture.plugin.script().failing_call = Some("process");
        turn(&mut fixture.edits, 1001, 0.125);
        fixture.processor.flush_if_idle();
        edits.discard();
        fixture.plugin.script().failing_call = None;
        fixture.process(&[]);
        let seen = &fixture.plugin.script().seen_points;
        assert!(seen.is_empty(), "it has other settings since then");
    }

    /// Nothing else may come after it while the plug-in is bypassed.
    #[test]
    fn a_refused_knob_of_the_window_comes_again_without_a_block_or_another_edit() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let instance = fixture.instance.clone();
        let edits = &instance.handler.edits;
        let flush = |fixture: &mut Fixture, now| {
            fixture.plugin.script().seen_points.clear();
            let before = ALLOCATIONS.get();
            fixture.processor.flush_if_due(now);
            assert_eq!(ALLOCATIONS.get(), before);
            fixture.plugin.script().seen_points.clone()
        };
        for (refusals, is_loaded_meanwhile) in [(1, false), (2, false), (2, true)] {
            fixture.plugin.script().component_level = Some(0.75);
            fixture.plugin.script().failing_call = Some("process");
            edits.record(LEVEL, 0.25);
            edits.send(&mut fixture.edits);
            let now = Instant::now();
            for interval in 0..refusals {
                assert_eq!(
                    flush(&mut fixture, now + interval * IDLE_RETRY_INTERVAL),
                    [(LEVEL, 0, 0.25)]
                );
            }
            let due = now + refusals * IDLE_RETRY_INTERVAL;
            fixture.plugin.script().failing_call = None;
            let expected = if is_loaded_meanwhile {
                edits.discard();
                0.75_f64
            } else {
                assert_eq!(flush(&mut fixture, due), [(LEVEL, 0, 0.25)]);
                0.25
            };
            let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
            assert_eq!(
                State::decode(&saved, &COMPONENT_ID).unwrap().component,
                &expected.to_le_bytes()
            );
            assert_eq!(
                flush(&mut fixture, due + IDLE_RETRY_INTERVAL),
                [],
                "it has the value, or other settings"
            );
        }
    }

    #[test]
    fn a_block_during_state_load_plays_without_applying_older_edits() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let instance = fixture.instance.clone();
        let edits = &instance.handler.edits;
        let saved = instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        edits.record(LEVEL, 0.25);
        edits.send(&mut fixture.edits);
        assert!(edits.try_begin_state_or_edits());

        let before = ALLOCATIONS.get();
        assert_eq!(fixture.process(&[]), (1.0, 2.0));
        assert_eq!(ALLOCATIONS.get(), before);
        assert!(fixture.plugin.script().seen_points.is_empty());
        instance.load_state(&state).unwrap();
        edits.end_state_or_edits();

        fixture.process(&[]);
        assert!(fixture.plugin.script().seen_points.is_empty());
        assert!(!edits.has_pending_native());
    }

    #[test]
    fn mapped_controls_share_edit_queues_without_allocating_or_losing_pedal_up() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        fixture.instance.handler.edits.record(64, 0.5);
        fixture.instance.handler.edits.send(&mut fixture.edits);
        let mut events = std::array::from_fn::<_, MAX_EVENTS, _>(|i| NoteEvent {
            key: 0,
            offset: i as u32 + 1,
            kind: NoteKind::Control {
                controller: 64,
                value: 1.0,
            },
        });
        events[MAX_EVENTS - 1].kind = NoteKind::Control {
            controller: 64,
            value: 0.0,
        };
        let before = ALLOCATIONS.get();
        fixture.processor.process(
            &TRANSPORT,
            &events,
            Instant::now(),
            &mut [0.0; MAX_BLOCK],
            &mut [0.0; MAX_BLOCK],
        );
        assert_eq!(ALLOCATIONS.get(), before);
        assert_eq!(fixture.plugin.script().seen_notes, 0);
        assert_eq!(fixture.plugin.script().seen_edits, [(64, 0.0)]);

        let kinds = [
            NoteKind::Pressure(0.25),
            NoteKind::PitchBend(-0.5),
            NoteKind::Control {
                controller: 12,
                value: 1.0,
            },
            NoteKind::Control {
                controller: 128,
                value: 1.0,
            },
        ];
        fixture.process(&kinds.map(|kind| NoteEvent {
            key: 0,
            offset: 1,
            kind,
        }));
        assert_eq!(
            fixture.plugin.script().seen_edits,
            [(128, 0.25), (129, 0.25)]
        );
        assert_eq!(fixture.plugin.script().seen_notes, 0);
    }

    #[test]
    fn a_crowded_block_does_not_allocate_either() {
        let mut fixture = Fixture::new(&[MAIN_STEREO], &[MAIN_STEREO]);
        let (mut edits, edits_out) = RingBuffer::new(2 * MAX_EDITS);
        fixture.processor.edits = edits_out;
        for id in 0..2 * MAX_EDITS as ParamID {
            fixture.instance.handler.edits.record(id, 0.5);
        }
        fixture.instance.handler.edits.send(&mut edits);
        let note = NoteEvent {
            offset: 0,
            key: 60,
            kind: NoteKind::Off,
        };

        let before = ALLOCATIONS.get();
        for _ in 0..2 {
            fixture.process(&[note; MAX_EVENTS + 2 * 128 + 1]);
        }
        assert_eq!(ALLOCATIONS.get(), before);

        let script = fixture.plugin.script();
        assert_eq!(script.seen_notes, (MAX_EVENTS + 2 * 128) as i32);
        // The second block got the edits that the first had no room for.
        assert_eq!(script.seen_edits.len(), MAX_EDITS);
        assert_eq!(script.seen_edits[0], (MAX_EDITS as ParamID, 0.5));
    }

    #[test]
    fn values_reported_before_loading_a_state_are_outdated() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        let saved = fixture.instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        for is_outdated in [true, false] {
            fixture.instance.handler.edits.record(1, 0.1);
            fixture.instance.handler.edits.send(&mut fixture.edits);
            fixture.process(&[]);
            if is_outdated {
                fixture.instance.load_state(&state).unwrap();
            }
            let output = fixture.output_values.pop().unwrap();
            let current = fixture.instance.states_loaded();
            assert_eq!(output.states_loaded != current, is_outdated);
        }
    }

    #[test]
    fn edits_apply_to_one_block_and_not_after_loading_a_state() {
        let mut fixture = Fixture::new(&[], &[MAIN_STEREO]);
        fixture.instance.handler.edits.record(1, 0.1);
        fixture.instance.handler.edits.send(&mut fixture.edits);
        fixture.process(&[]);
        assert_eq!(fixture.plugin.script().seen_edits.len(), 1);
        fixture.process(&[]);
        assert_eq!(fixture.plugin.script().seen_edits.len(), 0);

        fixture.instance.handler.edits.record(1, 0.2);
        fixture.instance.handler.edits.send(&mut fixture.edits);
        fixture.instance.handler.edits.discard();
        fixture.process(&[]);
        assert_eq!(fixture.plugin.script().seen_edits.len(), 0);
    }

    #[test]
    fn describes_the_transport() {
        let context = process_context(&TRANSPORT, 48_000.0);
        assert_ne!(context.state & flags::kPlaying as uint32, 0);
        assert_ne!(context.state & flags::kCycleActive as uint32, 0);
        assert_eq!(context.barPositionMusic, 3.5);
        assert_eq!(
            (context.timeSigNumerator, context.timeSigDenominator),
            (7, 8)
        );
        assert_eq!((context.cycleStartMusic, context.cycleEndMusic), (4.0, 8.0));
        assert_eq!(context.projectTimeSamples, 208_000);
        assert_eq!(context.continousTimeSamples, 5);

        let stopped = Transport {
            playing: false,
            loop_beats: None,
            ..TRANSPORT
        };
        let state = process_context(&stopped, 48_000.0).state;
        assert_eq!(state & (flags::kPlaying | flags::kCycleActive) as uint32, 0);
    }

    #[test]
    fn the_last_half_off_the_main_thread_leaks_the_plugin() {
        let Fixture {
            plugin,
            processor,
            instance,
            ..
        } = Fixture::new(&[], &[MAIN_STEREO]);
        drop(instance);
        drop(processor);
        // Processing ends, but nothing is torn down on this test's thread.
        assert_eq!(plugin.script().calls.last(), Some(&"stop"));
    }
}

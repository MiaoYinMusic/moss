//! Run a CLAP plugin on the audio thread, with its ports and buffers.

use super::{
    Shared,
    abi::*,
    events::{self, Events, Output, Voices},
    parameters::{Ranges, label},
};
use crate::{
    HostError,
    hosted::HostedProcessor,
    process::{MissedNotes, note_ports},
    sent_notes::SentNotes,
};
use moss_audio_engine::{AudioProcessor, MAX_BLOCK, NoteEvent, NoteKind};
use std::{
    ptr,
    sync::atomic::Ordering::{Acquire, Relaxed, Release},
    thread,
    time::{Duration, Instant},
};

struct Port {
    name: String,
    channels: Vec<[f32; MAX_BLOCK]>,
    pointers: Vec<*mut f32>,
}

#[derive(Default)]
struct Ports {
    ports: Vec<Port>,
    buffers: Vec<AudioBuffer>,
}

impl Ports {
    fn read(p: &Plugin, input: bool) -> Result<Self, HostError> {
        let error = HostError::Unsupported("valid CLAP audio ports");
        let Some(ext) = p.audio_ports() else {
            return Err(error);
        };
        let (Some(count), Some(get)) = (ext.count, ext.get) else {
            return Err(error);
        };
        // SAFETY: inactive plugin, main thread.
        let count = unsafe { count(p, input) };
        if count > 128 || (!input && count == 0) {
            return Err(error);
        }
        let mut ports = Vec::new();
        for i in 0..count {
            // SAFETY: plain C struct, index in range.
            let info: AudioPortInfo = unsafe {
                let mut info = std::mem::zeroed();
                if !get(p, i, input, &mut info) {
                    return Err(error);
                }
                info
            };
            let n = info.channel_count as usize;
            if !(1..=64).contains(&n) {
                return Err(error);
            }
            let name = label(&info.name)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Output {}", i + 1));
            ports.push(Port {
                name,
                channels: vec![[0.; MAX_BLOCK]; n],
                pointers: vec![ptr::null_mut(); n],
            });
        }
        Ok(Self {
            ports,
            buffers: Vec::with_capacity(count as usize),
        })
    }

    fn prepare(&mut self, n: usize) {
        self.buffers.clear();
        for port in &mut self.ports {
            for (channel, pointer) in port.channels.iter_mut().zip(&mut port.pointers) {
                channel[..n].fill(0.);
                *pointer = channel.as_mut_ptr();
            }
            let count = port.pointers.len();
            self.buffers.push(AudioBuffer {
                data32: port.pointers.as_mut_ptr(),
                data64: ptr::null_mut(),
                channel_count: count as u32,
                latency: 0,
                constant_mask: u64::MAX >> (64 - count),
            });
        }
    }

    fn write(&mut self, i: usize, l: &[f32], r: &[f32]) {
        let Some(port) = self.ports.get_mut(i) else {
            return;
        };
        match &mut port.channels[..] {
            [mono] => {
                for ((x, a), b) in mono.iter_mut().zip(l).zip(r) {
                    *x = a.midpoint(*b)
                }
            }
            [a, b, ..] => {
                a[..l.len()].copy_from_slice(l);
                b[..r.len()].copy_from_slice(r);
            }
            [] => return,
        }
        self.buffers[i].constant_mask &= !3;
        // Reborrow the channel pointers after writing the input.
        for (channel, pointer) in port.channels.iter_mut().zip(&mut port.pointers) {
            *pointer = channel.as_mut_ptr()
        }
        self.buffers[i].data32 = port.pointers.as_mut_ptr();
    }

    fn copy(&self, i: usize, l: &mut [f32], r: &mut [f32]) {
        if let Some(port) = self.ports.get(i) {
            let first = &port.channels[0];
            let second = port.channels.get(1).unwrap_or(first);
            l.copy_from_slice(&first[..l.len()]);
            r.copy_from_slice(&second[..r.len()]);
        } else {
            l.fill(0.);
            r.fill(0.)
        }
    }
}

pub struct Layout {
    inputs: Ports,
    outputs: Ports,
    /// Of the first input for notes. None without one.
    dialects: u32,
    sends_notes: bool,
    ranges: Ranges,
    effect: bool,
}

// SAFETY: pointers into owned channels are rebuilt every block. Cookies
// are opaque and only returned to the plugin during this activation.
unsafe impl Send for Layout {}

impl Layout {
    pub fn new(p: &Plugin, effect: bool, ranges: Ranges) -> Result<Self, HostError> {
        let mut dialects = 0;
        let mut sends_notes = false;
        if let Some(ext) = p.note_ports()
            && let (Some(count), Some(get)) = (ext.count, ext.get)
        {
            // SAFETY: main thread. Only ask about a declared first input.
            unsafe {
                let mut info: NotePortInfo = std::mem::zeroed();
                if (1..=128).contains(&count(p, true)) && get(p, 0, true, &mut info) {
                    dialects = info.supported_dialects
                }
                sends_notes = (1..=128).contains(&count(p, false));
            }
        }
        let has_sound = |input| {
            let count = p.audio_ports().and_then(|ext| ext.count);
            // SAFETY: inactive plugin, main thread.
            count.is_some_and(|count| unsafe { count(p, input) } != 0)
        };
        // One that only makes notes needs no ports for sound. It may still listen to
        // some, as one that finds the notes in it does.
        let only_makes_notes = sends_notes && !has_sound(false);
        let read = |input| match only_makes_notes && !has_sound(input) {
            true => Ok(Ports::default()),
            false => Ports::read(p, input),
        };
        Ok(Self {
            inputs: read(true)?,
            outputs: read(false)?,
            dialects,
            sends_notes,
            ranges,
            effect,
        })
    }
    pub fn names(&self) -> Vec<String> {
        if self.effect || self.outputs.ports.len() < 2 {
            return Vec::new();
        }
        self.outputs
            .ports
            .iter()
            .take(16)
            .map(|p| p.name.clone())
            .collect()
    }
    pub fn note_ports(&self) -> u32 {
        let takes = self.dialects & (DIALECT_CLAP | DIALECT_MIDI) != 0;
        note_ports(takes, self.sends_notes, !self.outputs.ports.is_empty())
    }
    pub fn side_chain(&self) -> bool {
        self.effect && self.inputs.ports.len() > 1
    }
}

pub struct Processor {
    instance: Shared,
    layout: Option<Layout>,
    ready: rtrb::Consumer<Layout>,
    stopped: rtrb::Producer<Layout>,
    edits: rtrb::Consumer<(u32, f64)>,
    events: Events,
    /// Those of the last block.
    sent: SentNotes,
    voices: Voices,
    has_restarted: bool,
    /// What came while the plugin was restarting.
    missed: MissedNotes,
    offline: bool,
    started: bool,
    keyed: bool,
    detector: [[f32; MAX_BLOCK]; 2],
    valid: bool,
    reset: bool,
}

// SAFETY: only the processor moves. It sees the plugin's immutable table,
// atomic requests and its own buffers. The last owner drops on main.
unsafe impl Send for Processor {}

impl Processor {
    pub(super) fn new(
        instance: Shared,
        layout: Layout,
        offline: bool,
        ready: rtrb::Consumer<Layout>,
        stopped: rtrb::Producer<Layout>,
        edits: rtrb::Consumer<(u32, f64)>,
    ) -> Self {
        Self {
            instance,
            layout: Some(layout),
            ready,
            stopped,
            edits,
            events: Events::new(),
            sent: SentNotes::new(),
            voices: Voices::default(),
            has_restarted: false,
            missed: MissedNotes::default(),
            offline,
            started: false,
            keyed: false,
            detector: [[0.; MAX_BLOCK]; 2],
            valid: false,
            reset: false,
        }
    }

    fn boundary(&mut self) -> bool {
        let r = &self.instance.requests;
        r.audio.store(super::host::thread(), Relaxed);
        if self.layout.is_none() {
            self.layout = self.ready.pop().ok()
        }
        if self.layout.is_none() {
            return false;
        }
        if r.restart.load(Acquire) {
            self.stop();
            self.valid = false;
            self.has_restarted = true;
            // Only one layout exists. Main returns it after reactivation.
            if let Some(layout) = self.layout.take()
                && let Err(rtrb::PushError::Full(old)) = self.stopped.push(layout)
            {
                self.layout = Some(old);
                self.instance.requests.restart.store(true, Release);
            }
            return false;
        }
        if std::mem::take(&mut self.reset) {
            let p = self.instance.plugin();
            if let Some(reset) = p.reset {
                // SAFETY: audio thread, active.
                unsafe { reset(p) }
            }
        }
        if r.resume.swap(false, Acquire) {
            let p = self.instance.plugin();
            // SAFETY: main has returned the new active layout to this thread.
            self.started = unsafe { p.start_processing.is_some_and(|start| start(p)) };
        }
        true
    }

    /// After a restart the plugin has forgotten the notes, the pedal and the wheel that it
    /// has sent, and nobody else would end them.
    fn end_notes(&mut self) {
        if std::mem::take(&mut self.has_restarted) {
            let control = |controller| NoteKind::Control {
                controller,
                value: 0.,
            };
            for kind in [control(123), control(64), NoteKind::PitchBend(0.)] {
                self.sent.push(NoteEvent {
                    offset: 0,
                    key: 0,
                    kind,
                });
            }
        }
    }

    fn run(
        &mut self,
        transport: Option<&moss_audio_engine::Transport>,
        notes: &[NoteEvent],
        l: &mut [f32],
        r: &mut [f32],
    ) -> bool {
        let keyed = std::mem::take(&mut self.keyed);
        while !self.boundary() {
            if transport.is_none() {
                return false;
            }
            self.end_notes();
            if !self.offline {
                self.missed.record(notes);
                return false;
            }
            // Silence would go into the file unnoticed. If the main thread never
            // comes back, the app gives up on this block and the render fails.
            thread::sleep(Duration::from_millis(1));
        }
        if transport.is_some() {
            self.end_notes();
        }
        let Some(layout) = &mut self.layout else {
            return false;
        };
        let p = self.instance.plugin();
        let requests = &self.instance.requests;
        let rate = self.instance.rate;
        // A file has no room for a block between two others.
        let asked = requests.process.swap(false, Acquire) && !self.offline;
        let process = asked || transport.is_some();
        let flush = requests.flush.swap(false, Acquire);
        let edit = self.edits.pop().ok();
        if !process && !flush && edit.is_none() {
            return false;
        }
        self.events.clear();
        let accepted = edit.is_none_or(|(id, n)| self.events.value(&layout.ranges, id, n, 0));
        let frames = l.len() as u32;
        let missed = transport.is_some().then(|| self.missed.iter());
        self.events.prepare(
            missed.into_iter().flatten().chain(notes.iter().copied()),
            frames,
            layout.dialects,
            &layout.ranges,
        );
        if transport.is_some() {
            self.missed.sent(notes)
        }
        let input = self.events.input();
        let output = Output::new(
            requests,
            &layout.ranges,
            &self.events,
            if process { frames } else { 1 },
            requests.loaded.swap(false, Acquire),
            rate,
            (transport.is_some() && layout.sends_notes)
                .then_some((&mut self.sent, &mut self.voices)),
        );
        let out = output.list();
        let success = if process {
            layout.inputs.prepare(l.len());
            layout.outputs.prepare(l.len());
            if transport.is_some() {
                layout.inputs.write(0, l, r)
            }
            if keyed && layout.side_chain() {
                layout.inputs.write(
                    1,
                    &self.detector[0][..l.len()],
                    &self.detector[1][..l.len()],
                )
            }
            let context = transport.map(|t| events::transport(t, rate));
            let data = Process {
                steady_time: transport.map_or(-1, |t| t.continuous_samples),
                frames,
                transport: context.as_ref().map_or(ptr::null(), ptr::from_ref),
                inputs: layout.inputs.buffers.as_ptr(),
                outputs: layout.outputs.buffers.as_mut_ptr(),
                input_count: layout.inputs.buffers.len() as u32,
                output_count: layout.outputs.buffers.len() as u32,
                in_events: &input,
                out_events: &out,
            };
            // SAFETY: the audio thread owns the active layout. All buffers
            // and event lists stay in place until the plugin returns.
            unsafe {
                if !self.started {
                    self.started = p.start_processing.is_some_and(|start| start(p))
                }
                self.started
                    && p.process.is_some_and(|call| {
                        (PROCESS_CONTINUE..=PROCESS_SLEEP).contains(&call(p, &data))
                    })
            }
        } else if let Some(call) = self.instance.flush {
            // SAFETY: active and on the audio thread, outside process.
            unsafe { call(p, &input, &out) }
            true
        } else {
            false
        };
        if edit.is_some() {
            requests.refused.store(!accepted || !success, Relaxed);
            requests.setting.store(false, Release);
        }
        // Without a port for sound, that passes.
        if process && success && !layout.outputs.ports.is_empty() {
            layout.outputs.copy(0, l, r)
        }
        process && success
    }
}

impl HostedProcessor for Processor {
    fn has_refused(&self) -> bool {
        !self.valid
    }
    fn flush(&mut self) {
        let mut l = [0.; MAX_BLOCK];
        let mut r = [0.; MAX_BLOCK];
        let n = self.instance.frames;
        self.run(None, &[], &mut l[..n], &mut r[..n]);
    }
    fn stop(&mut self) {
        self.instance
            .requests
            .audio
            .store(super::host::thread(), Relaxed);
        let p = self.instance.plugin();
        if std::mem::take(&mut self.started)
            && let Some(stop) = p.stop_processing
        {
            // SAFETY: paired with a successful start on this thread.
            unsafe { stop(p) }
        }
    }
}

impl AudioProcessor for Processor {
    fn silence(&mut self) {
        self.reset();
    }
    fn reset(&mut self) {
        self.missed.reset();
        self.reset = true
    }
    fn sent_notes(&self) -> &[NoteEvent] {
        self.sent.as_slice()
    }
    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        self.detector[0][..l.len()].copy_from_slice(l);
        self.detector[1][..r.len()].copy_from_slice(r);
        self.keyed = true;
    }
    fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if self.valid
            && pair < 16
            && let Some(layout) = &self.layout
        {
            layout.outputs.copy(pair.into(), l, r)
        } else {
            l.fill(0.);
            r.fill(0.)
        }
    }
    fn process(
        &mut self,
        t: &moss_audio_engine::Transport,
        notes: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        self.sent.clear();
        self.valid = self.run(Some(t), notes, l, r);
        if !self.valid {
            l.fill(0.);
            r.fill(0.)
        }
    }
}

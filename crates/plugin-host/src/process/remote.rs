//! The app's stand-in for a plugin's audio processor. See [`super::shared_memory`] for
//! how a block gets to the plugin and back.

use std::sync::Arc;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed},
};
use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, MAX_EVENTS, NoteEvent, NoteKind, Transport, is_usable};

use super::client::Link;
use super::shared_memory::{ONLY_MAKES_NOTES, SENDS_NOTES, TAKES_NOTES};
use crate::midi::{CONTROLLERS, controller};
use crate::sent_notes::NoteOutput;

/// Twice what the slowest plugin needs that is known so far. BA-1 plays no notes
/// until it has heard 85 ms, and its timer has run after that. The filters of
/// Repro-1 need 250 ms with a moving transport, or its first note has a thump.
const LEAD_IN: Duration = Duration::from_millis(500);

/// About a second. If the plugin is silent for that long, its notes end, too.
const LONGEST_GAP: usize = 48_000;

pub struct RemoteProcessor {
    /// Keeps the plugin alive for as long as the engine uses it.
    link: Arc<Link>,
    missed: MissedNotes,
    output: NoteOutput,
    /// The plugin has or gets a block whose notes were not fetched.
    is_unread: bool,
    /// How many frames came without a result since the last one.
    gap: usize,
    detector: Box<[[f32; moss_audio_engine::MAX_BLOCK]; 2]>,
    keyed: bool,
    completed: bool,
    offline_timeout: Option<Duration>,
    pending: Option<Pending>,
    /// The deadline of the last callback in which the plugin was late.
    late_for: Option<Instant>,
    track_late: Option<Arc<AtomicU64>>,
    tail: u32,
    silence: bool,
    /// The plugin has something to play, or has shown that it is ready.
    has_begun: bool,
}

impl RemoteProcessor {
    pub fn new(link: Arc<Link>, offline_timeout: Option<Duration>) -> Self {
        Self {
            link,
            offline_timeout,
            pending: None,
            missed: MissedNotes::default(),
            output: NoteOutput::default(),
            is_unread: false,
            gap: 0,
            detector: Box::new([[0.; moss_audio_engine::MAX_BLOCK]; 2]),
            keyed: false,
            completed: false,
            late_for: None,
            track_late: None,
            tail: 0,
            silence: false,
            has_begun: false,
        }
    }
}

impl AudioProcessor for RemoteProcessor {
    fn count_late_blocks_in(&mut self, counter: Arc<AtomicU64>) {
        self.track_late = Some(counter);
    }

    fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if self.completed {
            self.link.process.shared.read_output(pair, l, r);
            self.count_unusable(l, r);
        }
    }

    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        self.detector[0][..l.len()].copy_from_slice(l);
        self.detector[1][..r.len()].copy_from_slice(r);
        self.keyed = true;
    }
    fn lead_in(&self) -> Duration {
        self.offline_timeout.map_or(Duration::ZERO, |_| LEAD_IN)
    }

    fn reset(&mut self) {
        self.missed.reset();
    }

    fn silence(&mut self) {
        self.reset();
        self.silence = true;
        self.tail = 0;
        self.output.forget();
        self.is_unread = false;
    }

    fn takes_notes(&self) -> bool {
        self.has_note_port(TAKES_NOTES)
    }

    fn sends_notes(&self) -> bool {
        self.has_note_port(SENDS_NOTES)
    }

    fn only_makes_notes(&self) -> bool {
        self.has_note_port(ONLY_MAKES_NOTES)
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        self.output.events()
    }

    fn has_pending_echo(&self) -> bool {
        self.tail > 0
    }

    fn begin_callback(&mut self, frames: usize) {
        self.link
            .process
            .shared
            .buffer_frames
            .store(frames as u32, Relaxed);
    }

    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        self.begin(transport, notes, deadline, left, right);
        // Waits until the own deadline when offline, which is later.
        while !self.finish(deadline.max(self.deadline()), left, right) {}
    }

    /// Sends the block to the plugin. Always `true`: without a plugin that can take
    /// it, `finish` returns silence at once.
    fn begin(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &[f32],
        right: &[f32],
    ) -> bool {
        let started = Instant::now();
        let deadline = match self.offline_timeout {
            Some(timeout) => started + timeout,
            None => deadline,
        };
        self.completed = false;
        self.output.clear();
        self.pending = self
            .send(transport, notes, deadline, left, right)
            .then_some(Pending { started, deadline });
        true
    }

    fn finish(&mut self, until: Instant, left: &mut [f32], right: &mut [f32]) -> bool {
        if let Some(Pending { started, deadline }) = self.pending {
            let process = &*self.link.process;
            let has_result = process.shared.receive_result(
                until.min(deadline),
                || process.has_ended(),
                left,
                right,
            );
            let has_refused = has_result
                && self.offline_timeout.is_some()
                && process.shared.refused.load(Relaxed) != 0;
            let finished = Instant::now();
            if !has_result && finished < deadline && !process.has_ended() {
                return false;
            }
            self.pending = None;
            if has_result {
                let plugin_nanos = process.shared.plugin_nanos.load(Relaxed);
                process.timing.record(finished - started, plugin_nanos);
                let (events, is_complete) = process.shared.sent_notes();
                self.output.add(events, is_complete);
                self.is_unread = false;
                self.gap = 0;
            }
            if finished >= deadline {
                // Perhaps just in time, but whatever comes after it has none left.
                self.count_late(deadline);
            }
            if has_refused {
                // The file has a hole there. Before the first sound that does no harm:
                // some plugins are not ready at once, and are told about the pedal and
                // all the other values again.
                let counts = u64::from(self.has_begun);
                self.link.process.timing.refused.fetch_add(counts, Relaxed);
                left.fill(0.0);
                right.fill(0.0);
                return true;
            }
            self.has_begun |= has_result;
            if has_result && (self.offline_timeout.is_none() || finished < deadline) {
                self.completed = true;
                self.count_unusable(left, right);
                return true;
            }
        }
        self.gap = self.gap.saturating_add(left.len());
        if self.gap >= LONGEST_GAP || self.link.process.has_ended() {
            // Nobody else would end its notes.
            self.output.release();
        }
        // Offline each missing block matters, even after a crash.
        let timing = &self.link.process.timing;
        let missing = match self.offline_timeout {
            Some(_) => &timing.late,
            None => &timing.silent,
        };
        missing.fetch_add(1, Relaxed);
        left.fill(0.0);
        right.fill(0.0);
        true
    }

    fn latency(&self) -> u32 {
        self.link.process.shared.latency.load(Acquire)
    }
}

/// A block that the plugin is working on.
#[derive(Clone, Copy)]
struct Pending {
    started: Instant,
    deadline: Instant,
}

impl RemoteProcessor {
    fn has_note_port(&self, port: u32) -> bool {
        self.link.process.shared.note_ports.load(Acquire) & port != 0
    }

    fn deadline(&self) -> Instant {
        self.pending
            .map_or_else(Instant::now, |pending| pending.deadline)
    }

    /// Lets the plugin begin with a block. Returns `false` if it cannot.
    fn send(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &[f32],
        right: &[f32],
    ) -> bool {
        let detector = std::mem::take(&mut self.keyed).then_some(&*self.detector);
        let process = &*self.link.process;
        if process.has_ended() {
            return false;
        }
        if Instant::now() >= deadline {
            // Another plugin has used up the time, or this one did in an earlier
            // block. Nobody could wait for the result, and working on it would
            // make the plugin late in the next callback.
            self.missed.record(notes);
            return false;
        }
        let notes = &notes[..notes.len().min(MAX_EVENTS)];
        // One look for all of it. If the plugin is done a moment later, the next block
        // would overwrite what it has sent, perhaps the end of a note.
        let is_idle = process.shared.is_idle();
        if self.silence && is_idle {
            process
                .shared
                .silence
                .store(true, std::sync::atomic::Ordering::Release);
            self.silence = false;
        }
        if self.offline_timeout.is_some() {
            let plays = notes
                .iter()
                .any(|e| matches!(e.kind, NoteKind::On { .. } | NoteKind::Off))
                || left.iter().chain(right).any(|s| *s != 0.0);
            self.has_begun |= plays;
            let duration = process.shared.tail.load(Acquire);
            if duration > 0 && plays {
                self.tail = duration;
            } else {
                self.tail = self.tail.saturating_sub(left.len() as u32);
            }
        }
        if self.is_unread && is_idle {
            // The last block came too late. A note that starts or ends late is better
            // than one that does neither.
            let (events, is_complete) = process.shared.sent_notes();
            let events = events.map(|event| NoteEvent { offset: 0, ..event });
            self.output.add(events, is_complete);
            self.is_unread = false;
            self.gap = 0;
            let late = process.shared.late_nanos.load(Relaxed);
            if late > 0 {
                process.timing.record_late(late);
            }
        }
        let is_sent = is_idle && {
            let all_notes = self.missed.iter().chain(notes.iter().copied());
            process
                .shared
                .send(transport, all_notes, deadline, left, right, detector)
        };
        if !is_sent {
            // Still busy with an older block.
            self.missed.record(notes);
            self.count_late(deadline);
            return false;
        }
        self.is_unread = true;
        // Even if the result is late, these notes reached the plugin.
        self.missed.sent(notes);
        true
    }

    /// A render says how much of the sound is missing for that reason.
    fn count_unusable(&self, left: &[f32], right: &[f32]) {
        if self.offline_timeout.is_some() {
            let frames = left.iter().zip(right);
            let unusable = frames.filter(|(l, r)| !is_usable(**l) || !is_usable(**r));
            let unusable = unusable.count() as u64;
            self.link
                .process
                .timing
                .unusable
                .fetch_add(unusable, Relaxed);
        }
    }

    /// Several blocks can share a deadline. All of them are silent if the first
    /// one is late, which is one dropout.
    fn count_late(&mut self, deadline: Instant) {
        if self.offline_timeout.is_none() && self.late_for.replace(deadline) != Some(deadline) {
            self.link.process.timing.late.fetch_add(1, Relaxed);
            if let Some(counter) = &self.track_late {
                counter.fetch_add(1, Relaxed);
            }
        }
    }
}

/// What happened to the keys while the plugin was busy. It is told later: a note
/// that begins late is better than none, and than one that never ends.
pub(crate) struct MissedNotes {
    /// Keys down at the end of the last block sent to the plugin.
    held: u128,
    /// Keys that were released, one bit each.
    released: u128,
    /// Keys that were pressed, after any release, and are still down.
    pressed: u128,
    /// For the keys in `pressed`.
    velocities: [f32; 128],
    controllers: [Option<NoteKind>; CONTROLLERS],
    parameters: Vec<(u32, f32)>,
}

impl Default for MissedNotes {
    fn default() -> Self {
        Self {
            held: 0,
            released: 0,
            pressed: 0,
            velocities: [0.0; 128],
            controllers: [None; CONTROLLERS],
            parameters: Vec::with_capacity(MAX_EVENTS),
        }
    }
}

impl MissedNotes {
    /// Values of parameters stay: nobody will send them again.
    pub fn reset(&mut self) {
        self.released = self.held;
        self.pressed = 0;
        self.controllers.fill(None);
        self.controllers[64] = Some(NoteKind::Control {
            controller: 64,
            value: 0.0,
        });
        self.controllers[129] = Some(NoteKind::PitchBend(0.0));
    }

    /// The plugin has refused a block with these notes, but may have heard them all the
    /// same. So this keeps only what it can be told twice, which a pressed key is not.
    pub fn refused(&mut self, notes: &[NoteEvent]) {
        for note in notes {
            let bit = 1u128 << (note.key & 127);
            match note.kind {
                NoteKind::On { .. } => self.released &= !bit,
                NoteKind::Off => self.released |= bit,
                _ => self.record(std::slice::from_ref(note)),
            }
        }
    }

    pub fn record(&mut self, notes: &[NoteEvent]) {
        for note in notes {
            let key = note.key & 127;
            match note.kind {
                NoteKind::On { velocity } => {
                    self.pressed |= 1 << key;
                    self.velocities[usize::from(key)] = velocity;
                }
                NoteKind::Off => {
                    self.released |= self.held & (1 << key);
                    self.pressed &= !(1 << key);
                }
                NoteKind::Parameter { id, value } => {
                    if !value.is_finite() {
                        continue;
                    }
                    // Keep the first MAX_EVENTS distinct ids until delivery.
                    // Even when full, later values of those ids still replace.
                    if let Some(pair) = self.parameters.iter_mut().find(|p| p.0 == id) {
                        pair.1 = value;
                    } else if self.parameters.len() < MAX_EVENTS {
                        self.parameters.push((id, value));
                    }
                }
                kind => {
                    if let Some((number, _)) = controller(kind) {
                        self.controllers[number] = Some(kind);
                    }
                }
            }
        }
    }

    pub fn sent(&mut self, notes: &[NoteEvent]) {
        self.held = (self.held & !self.released) | self.pressed;
        for note in notes {
            let bit = 1u128 << (note.key & 127);
            match note.kind {
                NoteKind::On { .. } => self.held |= bit,
                NoteKind::Off => self.held &= !bit,
                _ => {}
            }
        }
        self.released = 0;
        self.pressed = 0;
        self.controllers.fill(None);
        self.parameters.clear();
    }

    /// The events that lead to the same keys being down.
    pub fn iter(&self) -> impl Iterator<Item = NoteEvent> {
        let keys = |set: u128| (0..128).filter(move |key| set & (1 << key) != 0);
        let event = |key, kind| NoteEvent {
            offset: 0,
            key,
            kind,
        };
        let released = keys(self.released).map(move |key| event(key, NoteKind::Off));
        let pressed = keys(self.pressed).map(move |key| {
            let velocity = self.velocities[usize::from(key)];
            event(key, NoteKind::On { velocity })
        });
        let controls = self
            .controllers
            .iter()
            .flatten()
            .map(move |&kind| event(0, kind));
        let parameters = self
            .parameters
            .iter()
            .map(move |&(id, value)| event(0, NoteKind::Parameter { id, value }));
        released.chain(controls).chain(pressed).chain(parameters)
    }
}

/// How a plugin's audio has kept up since it was loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    /// Blocks that were finished in time.
    pub blocks: u64,
    /// Callbacks in which the plugin was still working when the time was up, or
    /// had only just finished. The plugin or what comes after it was then silent,
    /// except if it just finished and nothing comes after it. Offline this
    /// counts failed blocks, including any sent after the process died.
    pub late: u64,
    /// Blocks of playback that are missing: the plugin was not done, or has ended.
    pub silent: u64,
    /// Blocks that were finished after all, but too late to be heard, and how long after
    /// their deadlines, all together.
    pub finished_late: u64,
    pub lateness: Duration,
    /// Blocks that the plugin has refused in a render. They are silent.
    pub refused: u64,
    /// Frames of a render with values in them that are no sound, such as infinity.
    /// They are silent.
    pub unusable: u64,
    /// Mean time that the plugin itself took for a block.
    pub plugin: Duration,
    /// What its being in another process added to that, on average and at most.
    pub overhead: Duration,
    pub worst_overhead: Duration,
}

/// [`Timing`] in the making. Only the audio thread writes.
#[derive(Default)]
pub struct TimingCounters {
    blocks: AtomicU64,
    late: AtomicU64,
    silent: AtomicU64,
    finished_late: AtomicU64,
    late_nanos: AtomicU64,
    refused: AtomicU64,
    unusable: AtomicU64,
    plugin_nanos: AtomicU64,
    overhead_nanos: AtomicU64,
    worst_overhead_nanos: AtomicU64,
}

impl TimingCounters {
    fn record(&self, total: Duration, plugin_nanos: u64) {
        let total = total.as_nanos() as u64;
        // The plugin process could report anything.
        let plugin = plugin_nanos.min(total);
        self.blocks.fetch_add(1, Relaxed);
        self.plugin_nanos.fetch_add(plugin, Relaxed);
        self.overhead_nanos.fetch_add(total - plugin, Relaxed);
        self.worst_overhead_nanos.fetch_max(total - plugin, Relaxed);
    }

    fn record_late(&self, nanos: u64) {
        self.finished_late.fetch_add(1, Relaxed);
        self.late_nanos.fetch_add(nanos, Relaxed);
    }

    pub fn read(&self) -> Timing {
        let blocks = self.blocks.load(Relaxed);
        let mean = |total: &AtomicU64| Duration::from_nanos(total.load(Relaxed) / blocks.max(1));
        Timing {
            blocks,
            late: self.late.load(Relaxed),
            silent: self.silent.load(Relaxed),
            finished_late: self.finished_late.load(Relaxed),
            lateness: Duration::from_nanos(self.late_nanos.load(Relaxed)),
            refused: self.refused.load(Relaxed),
            unusable: self.unusable.load(Relaxed),
            plugin: mean(&self.plugin_nanos),
            overhead: mean(&self.overhead_nanos),
            worst_overhead: Duration::from_nanos(self.worst_overhead_nanos.load(Relaxed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missed_notes_lead_to_the_same_keys_being_down() {
        let on = |key, velocity| NoteEvent {
            offset: 7,
            key,
            kind: NoteKind::On { velocity },
        };
        let off = |key| NoteEvent {
            offset: 7,
            key,
            kind: NoteKind::Off,
        };
        let mut missed = MissedNotes::default();
        assert_eq!(missed.iter().count(), 0);
        missed.record(&[on(0, 0.1), on(60, 0.2), off(127)]);
        missed.record(&[off(0), off(60), on(60, 0.3)]);
        let at_once = |note| NoteEvent { offset: 0, ..note };
        assert_eq!(
            missed.iter().collect::<Vec<_>>(),
            [on(60, 0.3)].map(at_once)
        );
        missed.sent(&[on(127, 1.0)]);
        missed.record(&[off(60), off(127), on(60, 0.4)]);
        assert_eq!(
            missed.iter().collect::<Vec<_>>(),
            [off(60), off(127), on(60, 0.4)].map(at_once)
        );
    }

    fn event(key: u8, kind: NoteKind) -> NoteEvent {
        NoteEvent {
            offset: 0,
            key,
            kind,
        }
    }

    fn cc(controller: u8, value: f32) -> NoteEvent {
        event(0, NoteKind::Control { controller, value })
    }

    #[test]
    fn missed_controls_keep_the_latest_value_and_reset_forgets_the_backlog() {
        let mut missed = MissedNotes::default();
        let on = NoteKind::On { velocity: 0.5 };
        missed.sent(&[event(60, on)]);
        missed.record(&[
            event(61, on),
            cc(64, 1.0),
            event(0, NoteKind::PitchBend(-0.5)),
        ]);
        missed.record(&[
            event(0, NoteKind::Pressure(0.5)),
            cc(64, 0.0),
            event(0, NoteKind::PitchBend(1.0)),
        ]);
        assert!(missed.iter().eq([
            cc(64, 0.0),
            event(0, NoteKind::Pressure(0.5)),
            event(0, NoteKind::PitchBend(1.0)),
            event(61, on)
        ]));
        missed.reset();
        missed.reset();
        assert!(missed.iter().eq([
            event(60, NoteKind::Off),
            cc(64, 0.0),
            event(0, NoteKind::PitchBend(0.0))
        ]));
        missed.sent(&[event(60, on)]);
        missed.reset();
        assert_eq!(missed.iter().next(), Some(event(60, NoteKind::Off)));
    }

    #[test]
    fn all_releases_and_controllers_fit_even_with_every_key_retriggered() {
        let mut missed = MissedNotes::default();
        let on = NoteKind::On { velocity: 0.75 };
        for key in 0..128 {
            missed.sent(&[event(key, on)]);
        }
        for key in 0..128 {
            missed.record(&[event(key, NoteKind::Off), event(key, on), cc(key, 0.0)]);
        }
        missed.record(&[
            event(0, NoteKind::PitchBend(0.5)),
            event(0, NoteKind::Pressure(0.5)),
        ]);
        let first: Vec<_> = missed.iter().take(MAX_EVENTS).collect();
        assert_eq!(
            first[..128],
            std::array::from_fn::<_, 128, _>(|i| event(i as u8, NoteKind::Off))
        );
        assert!(first.contains(&cc(64, 0.0)));
        assert!(first.contains(&event(0, NoteKind::PitchBend(0.5))));
        missed.sent(&[]);
        let keys = first
            .into_iter()
            .chain(missed.iter())
            .filter(|e| e.kind == on);
        assert!(keys.eq((0..128).map(|key| event(key, on))));
        missed.sent(&[]);
        assert_eq!(missed.held, u128::MAX);
        assert_eq!(missed.iter().count(), 0);
    }

    #[test]
    fn missed_parameters_keep_updating_even_at_the_limit() {
        let mut missed = MissedNotes::default();
        let point = |id, value| event(0, NoteKind::Parameter { id, value });
        for id in 0..=MAX_EVENTS as u32 {
            missed.record(&[point(id, 0.25)]);
        }
        missed.record(&[point(0, 0.5), point(0, f32::NAN)]);
        assert_eq!(missed.iter().count(), MAX_EVENTS);
        assert_eq!(missed.iter().next(), Some(point(0, 0.5)));
        assert_eq!(
            missed.iter().last(),
            Some(point(MAX_EVENTS as u32 - 1, 0.25))
        );
        missed.sent(&[]);
        assert!(missed.iter().next().is_none());
        missed.record(&[point(0, 0.25)]);
        missed.reset();
        let parameters = missed
            .iter()
            .filter(|e| matches!(e.kind, NoteKind::Parameter { .. }));
        assert!(parameters.eq([point(0, 0.25)]));
    }

    #[test]
    fn timing_survives_nonsense_from_the_plugin() {
        let counters = TimingCounters::default();
        assert_eq!(counters.read(), Timing::default());
        counters.record(Duration::from_nanos(100), 60);
        counters.record(Duration::from_nanos(100), u64::MAX);
        let timing = counters.read();
        assert_eq!(timing.blocks, 2);
        assert_eq!(timing.plugin, Duration::from_nanos(80));
        assert_eq!(timing.overhead, Duration::from_nanos(20));
        assert_eq!(timing.worst_overhead, Duration::from_nanos(40));
    }
}

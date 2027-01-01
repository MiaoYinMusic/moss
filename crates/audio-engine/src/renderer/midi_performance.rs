//! What an instrument is told: the notes and controllers of the plan and those
//! played live, merged so that no key is left hanging.

use std::sync::Arc;

use moss_project_model::{MidiInput, MidiLights, MidiPlayer, MidiScore, TICKS_PER_QUARTER, Ticks};

pub(crate) enum ScoreChange {
    Same,
    Retime,
    Replace,
}

pub(crate) fn score_change(a: &PlanTrack, b: &PlanTrack) -> ScoreChange {
    match (&a.midi_fx, &b.midi_fx) {
        (None, None) => ScoreChange::Same,
        (Some(a), Some(b)) if Arc::ptr_eq(a, b) || a.chain() == b.chain() => ScoreChange::Same,
        (Some(a), Some(b)) if a.chain().keeps_timing_of(b.chain()) => ScoreChange::Retime,
        _ => ScoreChange::Replace,
    }
}

/// Whether a take plays at `from` in `a` and not in `b`, or there only from a file. After a
/// split, it goes on in a new region, and it can play in two copies of a region that overlap.
fn has_more_takes(a: &[PlanTake], b: &[PlanTake], from: f64) -> bool {
    let plays = |take: &&PlanTake| (take.start as f64..take.end as f64).contains(&from);
    let count = |takes: &[PlanTake], it: &PlanTake| {
        let takes = takes.iter().filter(plays);
        let same = takes.filter(|take| (take.choice, take.is_live) == (it.choice, it.is_live));
        same.count()
    };
    let mut takes = a.iter().filter(plays);
    takes.any(|take| count(a, take) > count(b, take))
}

/// Whether both have played the same up to `from`. A take that was punched in later begins
/// with the music of the one before it.
fn is_same_until(a: &PlanTrack, b: &PlanTrack, from: f64) -> bool {
    let notes = |track: &PlanTrack| (track.notes).partition_point(|n| (n.start as f64) < from);
    let controls = |track: &PlanTrack| {
        let controls = &track.controls;
        controls.partition_point(|control| (control.tick as f64) < from)
    };
    let same_note = |(a, b): (&PlanNote, &PlanNote)| {
        let same_end = a.end == b.end || a.end.min(b.end) as f64 > from;
        (a.start, a.key, a.velocity) == (b.start, b.key, b.velocity) && same_end
    };
    let (a_notes, b_notes) = (&a.notes[..notes(a)], &b.notes[..notes(b)]);
    let is_plain = a.midi_fx.is_none() && b.midi_fx.is_none();
    is_plain
        && a_notes.len() == b_notes.len()
        && a.controls[..controls(a)] == b.controls[..controls(b)]
        // Different takes differ in their last notes, so this ends soon for them.
        && a_notes.iter().zip(b_notes).rev().all(same_note)
}

use crate::engine::playback_plan::{
    CONTROLS, PITCH_BEND, PRESSURE, PlanNote, PlanTake, PlanTrack, control_of, event_of,
};
use crate::processor::{MAX_EVENTS, NoteEvent, NoteKind};

/// Most notes of the plan that begin in one block.
const MAX_NOTE_ONS: usize = 128;
/// Most live events in one block.
pub(crate) const MAX_LIVE: usize = 64;
/// Most moves of controllers in one block.
const MAX_CONTROLS: usize = 128;
// Each of the 128 keys may be held by the plan, and be released. Each new note can
// release the same key first, if it is held by the plan or live.
const _: () = assert!(128 + 2 * MAX_NOTE_ONS + 128 + 2 * MAX_LIVE + MAX_CONTROLS <= MAX_EVENTS);

/// The pedals: sustain, portamento, sostenuto, soft, legato and hold 2.
const PEDALS: std::ops::RangeInclusive<usize> = 64..=69;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Plan,
    Live,
}

/// What comes first of the events on the same frame.
///
/// For the plan, a key is released before it is struck again, and controllers come
/// before the notes that they are for. A note that is over within its first frame
/// ends after it has begun, or it would never end.
///
/// What is played live keeps the order in which it was played. A drum pad can press
/// and release at the same moment, and so does everything that arrives late.
#[derive(Clone, Copy, PartialEq, PartialOrd, Eq, Ord)]
enum Rank {
    Release,
    ControlOrLive,
    Strike,
    EndAtOnce,
}

/// An event before it is known whether the instrument has to hear it.
#[derive(Clone, Copy)]
struct Raw {
    event: NoteEvent,
    source: Source,
    rank: Rank,
}

/// Only the resolved events must survive while a processor works. The
/// temporary list used for sorting can be shared by all tracks.
pub(crate) struct Scratch(EventList<Raw>);

impl Scratch {
    pub fn new() -> Self {
        Self(EventList::new(Raw {
            event: UNUSED,
            source: Source::Plan,
            rank: Rank::Release,
        }))
    }
}

/// Input survives a change of chain. Keep strike order for As Played,
/// including keys whose physical release the pedal or Latch caught.
struct Keyboard {
    down: u128,
    held: Vec<(u8, u8)>,
    pedal: f32,
}

impl Keyboard {
    fn clear(&mut self) {
        self.down = 0;
        self.held.clear();
        self.pedal = 0.;
    }

    fn lift(&mut self, latch: bool) {
        if !latch && self.pedal < 0.5 {
            self.held.retain(|&(k, _)| self.down & (1 << k) != 0);
        }
    }

    fn input(&mut self, event: &NoteEvent, latch: bool) -> Option<MidiInput> {
        let key = event.key & 127;
        let bit = 1u128 << key;
        match event.kind {
            NoteKind::On { velocity } => {
                let velocity = (velocity * 127.).round().clamp(1., 127.) as u8;
                if self.down == 0 && self.pedal < 0.5 {
                    self.held.clear();
                }
                self.down |= bit;
                self.held.retain(|&(k, _)| k != key);
                self.held.push((key, velocity));
                Some(MidiInput::Key { key, velocity })
            }
            NoteKind::Off => {
                self.down &= !bit;
                self.lift(latch);
                Some(MidiInput::Key { key, velocity: 0 })
            }
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.pedal = value;
                self.lift(latch);
                Some(MidiInput::Sustain(value >= 0.5))
            }
            NoteKind::Control {
                controller: 120, ..
            } => {
                self.clear();
                Some(MidiInput::AllSoundOff)
            }
            NoteKind::Control {
                controller: 123, ..
            } => {
                self.down = 0;
                self.lift(latch);
                Some(MidiInput::AllNotesOff)
            }
            _ => None,
        }
    }

    fn restore(&self, arp: bool, mut send: impl FnMut(MidiInput)) {
        if arp && self.pedal >= 0.5 {
            send(MidiInput::Sustain(true));
        }
        for &(key, velocity) in &self.held {
            if arp || self.down & (1 << key) != 0 {
                send(MidiInput::Again { key, velocity });
            }
        }
        for &(key, _) in &self.held {
            if arp && self.down & (1 << key) == 0 {
                send(MidiInput::Key { key, velocity: 0 });
            }
        }
    }
}

/// The state of an instrument's keys and controllers, and its next events.
pub(crate) struct Performance {
    /// Start and end of the note of the plan that holds each key.
    held: [Option<(Ticks, Ticks)>; 128],
    /// Keys that the instrument was told to hold, one bit each, for the plan and
    /// for the live player. It sounds until both have let go.
    by_plan: u128,
    by_live: u128,
    keyboard: Keyboard,
    listening: bool,
    /// Keep collecting releases after the last route to this track goes away.
    releasing: bool,
    /// Do not send a new instrument a strike meant for its predecessor.
    pub first_live: u64,
    arp: bool,
    midi_until: Option<Ticks>,
    running: bool,
    deferred: Vec<(Ticks, MidiInput)>,
    free_tick: f64,
    restart: bool,
    follow_score: bool,
    retime_score: bool,
    /// What each controller was last set to. `NaN` if it never was.
    controls: [f32; CONTROLS],
    /// Controllers that the live player has moved away from zero.
    live_controls: [bool; CONTROLS],

    release_plan: bool,
    release_live: bool,
    chase: bool,
    chase_take: bool,
    chase_controls: bool,

    raw: EventList<Raw>,
    raw_controls: usize,
    pub events: Vec<NoteEvent>,
}

/// The part of the plan that falls into a block.
pub(crate) struct Window<F> {
    /// Notes that start in `from..until` begin now.
    pub from: f64,
    pub until: f64,
    /// Turns a tick into a frame of the block.
    pub offset_of: F,
}

impl Performance {
    pub fn new() -> Self {
        Self {
            held: [None; 128],
            by_plan: 0,
            by_live: 0,
            listening: false,
            releasing: false,
            first_live: 0,
            keyboard: Keyboard {
                down: 0,
                held: Vec::with_capacity(128),
                pedal: 0.,
            },
            arp: false,
            midi_until: None,
            running: false,
            deferred: Vec::with_capacity(MAX_LIVE),
            free_tick: 0.,
            restart: true,
            follow_score: false,
            retime_score: false,
            controls: [f32::NAN; CONTROLS],
            live_controls: [false; CONTROLS],
            release_plan: false,
            release_live: false,
            chase: true,
            chase_take: false,
            chase_controls: false,
            raw: EventList {
                events: Box::default(),
                len: 0,
            },
            raw_controls: 0,
            events: Vec::with_capacity(MAX_EVENTS),
        }
    }

    pub fn listen(&mut self, on: bool) {
        self.releasing = !on && (self.listening || self.releasing);
        self.listening = on;
    }

    /// New keys follow R. A physical release goes only to the instruments
    /// that got the press, even across a route change within this block.
    pub fn route<'a>(
        &mut self,
        key: crate::TrackKey,
        destinations: &crate::renderer::live_input::Destinations,
        (events, numbers): (&'a [NoteEvent], &[u64]),
        scratch: &'a mut Vec<NoteEvent>,
    ) -> &'a [NoteEvent] {
        let first = numbers.first().copied().unwrap_or(u64::MAX);
        let current = destinations.since();
        if !self.listening && !self.releasing && first >= current {
            return &[];
        }
        let mut down = self.keyboard.down;
        let mut pedal = self.keyboard.pedal > 0.;
        if self.release_live {
            down = 0;
            pedal = false;
        }
        if self.releasing && down == 0 && !pedal {
            // A latched arpeggio or a bend must not outlive its last key.
            self.releasing = false;
            if self.is_played_live() {
                self.release_live();
            }
        }
        if events.is_empty() {
            return &[];
        }
        // With unchanged routing, all layers can borrow the very same
        // block. Only releases may belong to a different set of tracks.
        if self.listening
            && first >= current.max(self.first_live)
            && events.iter().all(|e| matches!(e.kind, NoteKind::On { .. }))
        {
            return events;
        }
        scratch.clear();
        for (&event, &number) in events.iter().zip(numbers) {
            if number < self.first_live {
                continue;
            }
            let selected = if number >= current {
                self.listening
            } else {
                destinations.received(key, number)
            };
            let bit = 1_u128 << event.key;
            let send = match event.kind {
                NoteKind::On { .. } if selected => {
                    down |= bit;
                    true
                }
                NoteKind::Off => {
                    let held = down & bit != 0;
                    down &= !bit;
                    held
                }
                NoteKind::Control {
                    controller: 64,
                    value,
                } => {
                    let send = if value == 0. {
                        pedal
                    } else {
                        selected || pedal
                    };
                    pedal = send && value > 0.;
                    send
                }
                NoteKind::Control {
                    controller: 120 | 123,
                    ..
                } => {
                    let send = selected || down != 0 || pedal;
                    down = 0;
                    send
                }
                _ => selected,
            };
            if send {
                scratch.push(event);
            }
        }
        self.releasing |= !self.listening && !scratch.is_empty();
        scratch
    }

    /// For a new instrument, which has heard nothing yet.
    pub fn forget(&mut self) {
        self.restart = true;
        self.keyboard.clear();
        self.midi_until = None;
        self.deferred.clear();
        self.held = [None; 128];
        (self.by_plan, self.by_live) = (0, 0);
        self.controls = [f32::NAN; CONTROLS];
        self.live_controls = [false; CONTROLS];
        self.chase = true;
    }

    /// A reset may have cleared any controller. Keep the values that let_go
    /// still needs to release explicitly before the next chase.
    pub fn processors_reset(&mut self) {
        for (id, value) in self.controls.iter_mut().enumerate() {
            if !PEDALS.contains(&id) && id != PRESSURE && id != PITCH_BEND {
                *value = f32::NAN;
            }
        }
    }

    /// With the next block, the plan lets go of keys, pedals and the pitch wheel.
    pub fn release_plan(&mut self) {
        self.release_plan = true;
    }

    /// The same for what is played live.
    pub fn release_live(&mut self) {
        self.release_live = true;
    }

    /// With the next block, controllers take the values that they have there in
    /// the plan.
    pub fn chase(&mut self) {
        self.chase = true;
    }

    /// Pick up the notes and controllers of another take that is chosen here, and leave
    /// nothing of one that is gone.
    pub fn follow_takes(&mut self, old: &PlanTrack, new: &PlanTrack, from: f64) {
        let has_arp = (new.midi_fx.as_ref()).is_some_and(|score| score.has_arp());
        let (was, now) = (&old.performance, &new.performance);
        let is_gone = !Arc::ptr_eq(was, now) && has_more_takes(was, now, from);
        let has_come = is_gone && has_more_takes(now, was, from);
        // The old take is let go at the left end, which can be behind the playhead.
        let begins_take =
            old.punch.is_none() && new.punch.is_some() || !old.is_silenced && new.is_silenced;
        let has_fx = new.midi_fx.is_some() && !Arc::ptr_eq(&new.controls, &old.controls);
        if !has_arp && has_come && !is_same_until(old, new, from) {
            self.chase_take = true;
        } else if is_gone || begins_take || has_fx {
            self.chase_controls = true;
        }
    }

    pub fn is_played_live(&self) -> bool {
        self.by_live != 0
            || self.live_controls.contains(&true)
            || self.keyboard.pedal >= 0.5
            || !self.keyboard.held.is_empty()
    }

    /// The notes have changed. Those that go on keep sounding, up to their new
    /// end. The others stop.
    pub fn follow(&mut self, track: &PlanTrack, notes_by_key: &[usize], from: f64) {
        self.follow_score = track.midi_fx.is_some();
        for (key, held) in self.held.iter_mut().enumerate() {
            let Some((start, end)) = held else { continue };
            let key = key as u8;
            let same = (track.notes)
                .binary_search_by_key(&(*start, key), |note| (note.start, note.key))
                .ok()
                .filter(|&i| track.notes[i].end as f64 > from);
            // While the halves of a split folder have the same take, a note over the split
            // begins before it. Otherwise it begins there, and its end is the same.
            let rest = || {
                let before = |&i: &usize| {
                    let note = &track.notes[i];
                    (note.key, note.start as f64) < (key, from)
                };
                let last = notes_by_key.partition_point(before).checked_sub(1)?;
                let i = notes_by_key[last];
                let note = &track.notes[i];
                let split = note.start.max(*start);
                let goes_on = (note.key, note.end) == (key, *end)
                    && track.performance.iter().any(|take| take.start == split);
                (goes_on && !self.chase_take).then_some(i)
            };
            match same.or_else(rest) {
                Some(i) => (*start, *end) = (track.notes[i].start, track.notes[i].end),
                None => *end = Ticks::MIN,
            }
        }
    }

    pub fn change_score(&mut self, change: ScoreChange) {
        match change {
            ScoreChange::Same => {}
            ScoreChange::Retime => self.retime_score = true,
            ScoreChange::Replace => {
                self.chase();
                self.restart = true;
                self.retime_score = false;
            }
        }
    }

    /// The last insert was removed. The unprocessed keys are already
    /// known, so there is no need to scan the track back to the start.
    pub fn bypass(&mut self, player: &MidiPlayer) {
        self.held.fill(None);
        for (key, start) in player.plan_keys() {
            self.held[key as usize] = Some((start, start));
        }
    }

    /// The ordinary controller chase still handles wheels, pressure and CCs.
    /// Only an arpeggiator consumes the pedal itself.
    pub fn prepare_midi(
        &mut self,
        track: (&PlanTrack, usize),
        window: Option<Window<impl Fn(Ticks) -> u32>>,
        live: &[NoteEvent],
        scratch: &mut Scratch,
        block: &crate::renderer::track::Block,
        (score, player, lights): (&MidiScore, &mut MidiPlayer, &MidiLights),
    ) {
        let playing = window.is_some();
        if self.release_plan || self.midi_until.is_none() {
            self.free_tick = block.transport.position_beats * TICKS_PER_QUARTER as f64;
        }
        let step = block.transport.bpm * TICKS_PER_QUARTER as f64 / (60. * block.stretch.rate);
        // While the song stands still, an arpeggio begins with its chord. Nobody hears the
        // clock for which it would have to wait.
        let strike = |e: &&NoteEvent| matches!(e.kind, NoteKind::On { .. });
        let place = block.transport.position_beats * TICKS_PER_QUARTER as f64;
        player.stand(block.is_stopped.then_some(place as Ticks));
        if block.is_stopped
            && self.keyboard.down == 0
            && self.deferred.is_empty()
            // Before the player looks at all of its voices. Most blocks have no key.
            && let Some(strike) = live.iter().find(strike)
            && player.is_idle()
            && let Some(start) = score.free_start(place as Ticks)
        {
            // Half a tick less, because a tick is rounded up.
            self.free_tick = start as f64 - f64::from(strike.offset) * step - 0.5;
        }
        let first = self.free_tick;
        self.free_tick += block.frames as f64 * step;
        let from = window.as_ref().map_or(first, |w| w.from).ceil() as Ticks;
        let until = window.as_ref().map_or(self.free_tick, |w| w.until).ceil() as Ticks;
        // A count-in or a plug-in lead-in runs the keyboard clock only.
        // The first playing window still has to position the score.
        let moved_clock =
            self.release_plan || self.running != playing || self.midi_until != Some(from);
        let is_released = self.release_live;
        let rebuild = self.restart || is_released;
        let previous = self.midi_until.filter(|_| !rebuild);
        self.restart = false;
        self.running = playing;
        self.midi_until = Some(until);
        if self.release_live {
            self.keyboard.clear();
            self.chase();
        }
        let arp = score.has_arp();
        // At most one pedal and two edges per restored key, plus this block.
        let mut input = [(0, MidiInput::End); MAX_LIVE + 1 + 2 * 128];
        let mut count = 0;
        let mut controls = [UNUSED; MAX_LIVE];
        let mut moved = 0;
        self.keyboard.lift(score.latches(from));
        if rebuild {
            self.keyboard.restore(arp, |message| {
                input[count] = (from, message);
                count += 1;
            });
        } else {
            for &(_, message) in &self.deferred {
                input[count] = (from, message);
                count += 1;
            }
        }
        self.deferred.clear();
        for event in live.iter().take(MAX_LIVE) {
            let tick = block.from.map_or(first + event.offset as f64 * step, |f| {
                block.stretch.tick_at(f + u64::from(event.offset))
            });
            let tick = (tick.ceil() as Ticks).max(from);
            if let Some(message) = self.keyboard.input(event, score.latches(tick))
                && (!matches!(message, MidiInput::Sustain(_)) || arp)
            {
                input[count] = (tick, message);
                count += 1;
                if !matches!(message, MidiInput::AllNotesOff | MidiInput::AllSoundOff) {
                    continue;
                }
            }
            controls[moved] = *event;
            moved += 1;
        }
        // Some one-frame blocks contain no tick. Keep the input until its
        // tick arrives, so the grid is independent of the device block size.
        let due = input[..count].partition_point(|e| e.0 < until);
        if count - due <= MAX_LIVE {
            self.deferred.extend_from_slice(&input[due..count]);
        } else {
            // Reconstruct the final physical key state after a flood.
            self.restart = true;
        }
        let offsets = window.as_ref().map(|w| &w.offset_of);
        let offset = |t| {
            offsets.map_or_else(
                || (((t as f64 - first) / step).floor() as u32).min(block.frames as u32 - 1),
                |f| f(t),
            )
        };
        // The output of the chain has a single owner. Let the normal
        // controller path release only the song keys on a transport jump.
        self.by_plan |= self.by_live;
        self.by_live = 0;
        let keep = if self.release_plan && previous.is_some() {
            self.by_plan & player.live_output(score)
        } else {
            0
        };
        self.by_plan &= !keep;
        self.held.fill(None);
        // The player cannot release keys until the first block with a tick.
        let wait = playing && from == until && std::mem::take(&mut self.chase_take);
        let mut releasing = playing && self.chase_take;
        self.prepare(
            track.0,
            track.1,
            &[],
            window.as_ref().map(|w| Window {
                from: w.from,
                until: w.until,
                offset_of: &w.offset_of,
            }),
            &controls[..moved],
            scratch,
        );
        self.by_plan |= keep;
        self.chase_take |= wait;
        let retime = std::mem::take(&mut self.retime_score);
        if rebuild || moved_clock {
            if moved_clock || is_released {
                player.begin_anew();
            }
            player.position(score, from, playing, previous, self.by_plan);
        } else {
            if self.follow_score && playing {
                player.follow(score, from, self.by_plan);
            }
            if retime {
                player.retime(score, from);
            }
        }
        self.follow_score = false;
        let send = |at: Ticks, key: u8, velocity: u8| {
            let bit = 1u128 << key;
            let kind = if velocity == 0 {
                if self.by_plan & bit == 0 {
                    return;
                }
                self.by_plan &= !bit;
                NoteKind::Off
            } else {
                // Keep space for every possible release, even after fan-out.
                if self.events.len() >= MAX_EVENTS - 128 {
                    return;
                }
                self.by_plan |= bit;
                NoteKind::On {
                    velocity: f32::from(velocity) / 127.,
                }
            };
            // The player's initial releases must precede the returning pedal.
            releasing &= at == from && velocity == 0;
            if releasing {
                let offs = self.events.iter().take_while(|e| e.kind == NoteKind::Off);
                let i = offs.count();
                self.events.insert(i, event(0, key, kind));
                return;
            }
            // Edits take effect at the block boundary, which can fall
            // between ticks. Scheduled events keep the song clock.
            let at = if rebuild && !moved_clock && at == from {
                0
            } else {
                offset(at)
            };
            let i = self.events.partition_point(|e| e.offset <= at);
            self.events.insert(i, event(at, key, kind));
        };
        player.run_lit(score, until, playing, &input[..due], Some(lights), send);
    }

    /// Takes down the events of a block. `window` is `None` while nothing plays.
    pub fn prepare(
        &mut self,
        track: &PlanTrack,
        controls_used: usize,
        notes_by_key: &[usize],
        window: Option<Window<impl Fn(Ticks) -> u32>>,
        live: &[NoteEvent],
        scratch: &mut Scratch,
    ) {
        std::mem::swap(&mut self.raw, &mut scratch.0);
        self.raw.clear();
        self.raw_controls = 0;
        let plain = track.midi_fx.is_none();
        if plain && self.release_live {
            self.keyboard.clear();
        }
        if plain && self.midi_until.take().is_some() {
            self.resume_plain(track, window.as_ref().map(|w| w.from));
        }
        self.let_go();
        let arp = track.midi_fx.as_ref().is_some_and(|score| score.has_arp());
        if self.arp != arp {
            self.arp = arp;
            let pedal = if arp { 0. } else { self.keyboard.pedal };
            if pedal != 0. || self.controls[64] > 0. {
                self.push_control(0, event_of(64, pedal), Source::Live);
                self.controls[64] = pedal;
                self.live_controls[64] = pedal != 0.;
            }
        }
        if let Some(window) = window {
            let mut chased = 0;
            let with_notes = self.chase || self.chase_take;
            if with_notes || self.chase_controls {
                // After a jump nothing of the old take is left.
                self.chase_take &= !self.chase;
                self.chase_controls(track, controls_used, window.from);
                if with_notes {
                    chased = self.chase_notes(track, notes_by_key, window.from);
                }
                self.chase = false;
                self.chase_take = false;
                self.chase_controls = false;
            }
            self.collect_controls(track, &window);
            if track.midi_fx.is_none() {
                self.collect_notes(track, &window, chased);
            }
        }
        for event in live {
            if plain {
                self.keyboard.input(event, false);
            }
            self.push(*event, Source::Live, Rank::ControlOrLive);
        }
        self.raw.sort_by_key(|raw| (raw.event.offset, raw.rank));
        self.resolve();
        std::mem::swap(&mut self.raw, &mut scratch.0);
    }

    fn resume_plain(&mut self, track: &PlanTrack, from: Option<f64>) {
        self.keyboard.lift(false);
        let mut velocity = [0.; 128];
        let mut plan = 0u128;
        for (key, held) in self.held.iter_mut().enumerate() {
            let Some((start, end)) = *held else { continue };
            if !self.release_plan
                && from.is_some_and(|t| t < end as f64)
                && let Ok(i) = track
                    .notes
                    .binary_search_by_key(&(start, key as u8), |n| (n.start, n.key))
            {
                plan |= 1 << key;
                velocity[key] = track.notes[i].velocity;
            } else {
                *held = None;
            }
        }
        let live = self.keyboard.down;
        for &(key, v) in &self.keyboard.held {
            velocity[key as usize] = f32::from(v) / 127.;
        }
        let old = self.by_plan;
        for k in keys(old & !(plan | live)) {
            self.push(event(0, k, NoteKind::Off), Source::Plan, Rank::Release);
        }
        self.by_live = live & old;
        self.by_plan = old & (!live | plan);
        for k in keys((plan | live) & !old) {
            let source = if plan & (1 << k) != 0 {
                Source::Plan
            } else {
                Source::Live
            };
            self.push(
                event(
                    0,
                    k,
                    NoteKind::On {
                        velocity: velocity[k as usize],
                    },
                ),
                source,
                Rank::ControlOrLive,
            );
        }
    }

    pub fn events(&self) -> &[NoteEvent] {
        self.events.as_slice()
    }

    fn push(&mut self, event: NoteEvent, source: Source, rank: Rank) {
        self.raw.push(Raw {
            event,
            source,
            rank,
        });
    }

    fn let_go(&mut self) {
        let plan = std::mem::take(&mut self.release_plan);
        let live = std::mem::take(&mut self.release_live);
        for key in keys(if plan { self.by_plan } else { 0 }) {
            self.push(event(0, key, NoteKind::Off), Source::Plan, Rank::Release);
        }
        for key in keys(if live { self.by_live } else { 0 }) {
            self.push(event(0, key, NoteKind::Off), Source::Live, Rank::Release);
        }
        if plan {
            self.held = [None; 128];
        }
        for control in PEDALS.chain([PRESSURE, PITCH_BEND, 1]) {
            let is_live = self.live_controls[control];
            let is_set = self.controls[control].abs() > 0.0;
            // Up for a moment, so that no key of the old take stays in the pedal.
            let is_old = self.chase_take && PEDALS.contains(&control);
            let goes = if is_live {
                live
            } else {
                is_old || plan && control != 1
            };
            if is_set && goes {
                let source = if is_live { Source::Live } else { Source::Plan };
                self.push_control(0, event_of(control, 0.0), source);
                // So that chasing compares with what the instrument will have.
                self.controls[control] = 0.0;
            }
        }
        if live {
            self.live_controls = [false; CONTROLS];
        }
    }

    fn push_control(&mut self, offset: u32, kind: NoteKind, source: Source) {
        if self.arp
            && source == Source::Plan
            && matches!(kind, NoteKind::Control { controller: 64, .. })
        {
            return;
        }
        if self.raw_controls < MAX_CONTROLS {
            self.raw_controls += 1;
            self.push(event(offset, 0, kind), source, Rank::ControlOrLive);
        }
    }

    fn chase_controls(&mut self, track: &PlanTrack, controls_used: usize, from: f64) {
        let next = (track.controls).partition_point(|control| (control.tick as f64) < from);
        let mut seen = [false; CONTROLS];
        let mut missing = controls_used;
        for (control, value) in
            (track.controls[..next].iter().rev()).filter_map(|control| control_of(control.kind))
        {
            if missing == 0 {
                break;
            }
            if !std::mem::replace(&mut seen[control], true) {
                missing -= 1;
                if self.controls[control] != value && !self.live_controls[control] {
                    self.push_control(0, event_of(control, value), Source::Plan);
                }
            }
        }
        // Removing a region or a lane also removes its last value. Only
        // controls that Moss holds to the end of a region have a known rest.
        for id in PEDALS.chain([1, PRESSURE, PITCH_BEND]) {
            if !seen[id] && !self.live_controls[id] && self.controls[id].abs() > 0. {
                self.push_control(0, event_of(id, 0.), Source::Plan);
            }
        }
    }

    fn collect_controls(&mut self, track: &PlanTrack, window: &Window<impl Fn(Ticks) -> u32>) {
        let before =
            |tick: f64| (track.controls).partition_point(|control| (control.tick as f64) < tick);
        let due =
            &track.controls[before(window.from)..before(window.until).max(before(window.from))];
        // If there are too many, the last ones matter most.
        let room = MAX_CONTROLS - self.raw_controls;
        for control in &due[due.len().saturating_sub(room)..] {
            if control_of(control.kind).is_some() {
                self.push_control((window.offset_of)(control.tick), control.kind, Source::Plan);
            }
        }
    }

    // The last strike of each key supersedes all earlier strikes. Its
    // original start identifies it when a new plan arrives during playback.
    fn chase_notes(&mut self, track: &PlanTrack, mut indices: &[usize], from: f64) -> u128 {
        let mut chased = 0;
        if from <= 0. {
            return chased;
        }
        while let Some(&i) = indices.first() {
            let key = track.notes[i].key;
            let end = indices.partition_point(|&i| track.notes[i].key == key);
            let (group, rest) = indices.split_at(end);
            indices = rest;
            let due = group.partition_point(|&i| (track.notes[i].start as f64) < from);
            let Some(&i) = group[..due].last() else {
                continue;
            };
            let note = &track.notes[i];
            let bit = 1u128 << (key & 127);
            let held = &mut self.held[usize::from(key & 127)];
            let keep = held.is_some_and(|(_, end)| !self.chase_take || end as f64 > from);
            if keep
                || note.end as f64 <= from
                || group
                    .get(due)
                    .is_some_and(|&i| track.notes[i].start as f64 == from)
            {
                continue;
            }
            let before = held.replace((note.start, note.end));
            if self.chase_take && self.by_live & bit != 0 {
                // It sounds already, and goes on when the player lets go.
                self.by_plan |= bit;
                continue;
            }
            if before.is_some() {
                self.push(event(0, key, NoteKind::Off), Source::Plan, Rank::Release);
            }
            chased |= bit;
            self.push(
                event(
                    0,
                    key,
                    NoteKind::On {
                        velocity: note.velocity,
                    },
                ),
                Source::Plan,
                Rank::Strike,
            );
        }
        chased
    }

    /// Queues the notes that start in the window, and the ends of those that end
    /// before it does.
    fn collect_notes(
        &mut self,
        track: &PlanTrack,
        window: &Window<impl Fn(Ticks) -> u32>,
        chased: u128,
    ) {
        let offset_of = &window.offset_of;
        let first = (track.notes).partition_point(|note| (note.start as f64) < window.from);
        for note in track.notes[first..]
            .iter()
            .take_while(|note| (note.start as f64) < window.until)
            .take(MAX_NOTE_ONS - chased.count_ones() as usize)
        {
            let key = note.key & 127;
            let held = &mut self.held[usize::from(key)];
            // The key may still be down from an overlapping note.
            if let Some((_, previous_end)) = held.replace((note.start, note.end)) {
                let off = offset_of(previous_end.min(note.start));
                let off = event(off, key, NoteKind::Off);
                self.push(off, Source::Plan, Rank::Release);
            }
            let velocity = note.velocity;
            let on = event(offset_of(note.start), key, NoteKind::On { velocity });
            self.push(on, Source::Plan, Rank::Strike);
        }
        for key in 0..128u8 {
            let held = &mut self.held[usize::from(key)];
            if let Some((start, end)) = *held
                && (end as f64) < window.until
            {
                *held = None;
                let off = offset_of(end);
                let is_new = start as f64 >= window.from || chased & (1 << key) != 0;
                let rank = match is_new && offset_of(start) == off {
                    true => Rank::EndAtOnce,
                    false => Rank::Release,
                };
                self.push(event(off, key, NoteKind::Off), Source::Plan, rank);
            }
        }
    }

    /// Turns the events of both players, in the order of time, into what the
    /// instrument should hear.
    fn resolve(&mut self) {
        self.events.clear();
        for Raw { event, source, .. } in self.raw.as_slice() {
            let bit = 1u128 << (event.key & 127);
            let (own, other) = match source {
                Source::Plan => (&mut self.by_plan, self.by_live),
                Source::Live => (&mut self.by_live, self.by_plan),
            };
            match event.kind {
                NoteKind::On { .. } => {
                    if (*own | other) & bit != 0 {
                        // Released before it is struck again.
                        let off = NoteKind::Off;
                        self.events.push(NoteEvent {
                            kind: off,
                            ..*event
                        });
                    }
                    *own |= bit;
                    self.events.push(*event);
                }
                NoteKind::Off => {
                    if *own & bit != 0 && other & bit == 0 {
                        self.events.push(*event);
                    }
                    *own &= !bit;
                }
                kind => {
                    if let Some((control, value)) = control_of(kind) {
                        if matches!(control, 120 | 123) {
                            self.by_live = 0;
                        }
                        self.controls[control] = value;
                        self.live_controls[control] = *source == Source::Live && value != 0.0;
                        self.events.push(*event);
                    }
                }
            }
        }
    }
}

const UNUSED: NoteEvent = event(0, 0, NoteKind::Off);

const fn event(offset: u32, key: u8, kind: NoteKind) -> NoteEvent {
    NoteEvent { offset, key, kind }
}

fn keys(set: u128) -> impl Iterator<Item = u8> {
    (0..128).filter(move |key| set & (1 << key) != 0)
}

/// A list of fixed capacity.
struct EventList<T> {
    events: Box<[T]>,
    len: usize,
}

impl<T: Copy> EventList<T> {
    fn new(unused: T) -> Self {
        Self {
            events: vec![unused; MAX_EVENTS].into(),
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    /// Does nothing if the list is full, which the limits above rule out.
    fn push(&mut self, event: T) {
        if let Some(slot) = self.events.get_mut(self.len) {
            *slot = event;
            self.len += 1;
        }
    }

    /// Keeps the order of events with equal keys. The sort in the standard
    /// library that does so allocates. The list is nearly sorted already.
    fn sort_by_key<K: Ord>(&mut self, key: impl Fn(&T) -> K) {
        for end in 1..self.len {
            let mut i = end;
            while i > 0 && key(&self.events[i - 1]) > key(&self.events[i]) {
                self.events.swap(i - 1, i);
                i -= 1;
            }
        }
    }

    fn as_slice(&self) -> &[T] {
        &self.events[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::engine::playback_plan::{PlanControl, PlanNote};

    /// Small random numbers, the same ones each time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, below: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040);
            (self.0 >> 33) % below
        }
    }

    fn random_track(dice: &mut Dice) -> PlanTrack {
        let notes = (0..dice.roll(600)).map(|_| {
            let start = dice.roll(2_000) as Ticks;
            PlanNote {
                start,
                end: start + 1 + dice.roll(300) as Ticks,
                key: dice.roll(128) as u8,
                velocity: 1.0,
            }
        });
        let notes = PlanNote::sorted(notes);
        let mut controls: Vec<_> = (0..dice.roll(600))
            .map(|_| PlanControl {
                tick: dice.roll(2_000) as Ticks,
                kind: NoteKind::Control {
                    controller: 60 + dice.roll(6) as u8,
                    value: dice.roll(3) as f32 / 2.0,
                },
            })
            .collect();
        controls.sort_by_key(|control| control.tick);
        PlanTrack {
            notes,
            controls: Arc::from(controls),
            ..PlanTrack::default()
        }
    }

    #[test]
    fn whatever_happens_every_key_is_released_once_and_every_pedal_lifted() {
        let mut dice = Dice(7);
        for _ in 0..300 {
            let mut performance = Performance::new();
            let mut scratch = Scratch::new();
            let mut track = random_track(&mut dice);
            let mut down = [false; 128];
            let mut held_live = [false; 128];
            let mut pedals = [0.0; 128];
            let mut from = 0.0;
            for step in 0..40 {
                let is_last = step == 39;
                if dice.roll(8) == 0 {
                    track = random_track(&mut dice);
                    let mut by_key: Vec<_> = (0..track.notes.len()).collect();
                    by_key.sort_by_key(|&i| track.notes[i].key);
                    performance.follow(&track, &by_key, from);
                }
                if dice.roll(8) == 0 || is_last {
                    performance.release_plan();
                    performance.chase();
                    from = dice.roll(2_000) as f64;
                }
                if dice.roll(10) == 0 || is_last {
                    performance.release_live();
                    held_live = [false; 128];
                }
                let mut live: Vec<_> = (0..dice.roll(MAX_LIVE as u64 + 1))
                    .map(|_| {
                        let kind = match dice.roll(5) {
                            0 | 1 => NoteKind::On { velocity: 1.0 },
                            2 | 3 => NoteKind::Off,
                            _ => NoteKind::Control {
                                controller: 64,
                                value: dice.roll(2) as f32,
                            },
                        };
                        // Few keys and frames, so that some come at once.
                        let key = match kind {
                            NoteKind::Control { .. } => 0,
                            _ => dice.roll(20) as u8,
                        };
                        event(14 * dice.roll(8) as u32, key, kind)
                    })
                    .collect();
                live.sort_by_key(|event| event.offset);
                let until = from + dice.roll(200) as f64 + 1.0;
                let window = Window {
                    from,
                    until,
                    offset_of: |tick: Ticks| (tick as f64 - from).clamp(0.0, 99.0) as u32,
                };
                // Stopped now and then, and at the end.
                let window = (dice.roll(6) > 0 && !is_last).then_some(window);
                let live = if is_last { &[][..] } else { &live };
                for event in live {
                    match event.kind {
                        NoteKind::On { .. } => held_live[usize::from(event.key)] = true,
                        NoteKind::Off => held_live[usize::from(event.key)] = false,
                        _ => {}
                    }
                }
                performance.prepare(&track, 6, &[], window, live, &mut scratch);
                from = until;
                let events = performance.events();
                assert!(events.len() <= MAX_EVENTS && events.is_sorted_by_key(|e| e.offset));
                for event in events {
                    let down = &mut down[usize::from(event.key)];
                    match event.kind {
                        NoteKind::On { .. } => assert!(!std::mem::replace(down, true)),
                        NoteKind::Off => assert!(std::mem::replace(down, false)),
                        NoteKind::Control { controller, value } => {
                            pedals[usize::from(controller)] = value;
                        }
                        _ => unreachable!(),
                    }
                }
                // What sounds is what somebody holds, also after events at once.
                for (key, down) in down.iter().enumerate() {
                    let held = performance.held[key].is_some() || held_live[key];
                    assert_eq!(*down, held, "key {key}");
                }
            }
            assert_eq!(down, [false; 128]);
            // Only those that are pedals.
            assert_eq!(pedals[64..], [0.0; 64]);
        }
    }

    #[test]
    fn a_flood_of_events_loses_neither_the_end_of_a_note_nor_the_last_value() {
        let chord = |start: Ticks| {
            (0..128).map(move |key| PlanNote {
                start,
                end: start + 10,
                key,
                velocity: 1.0,
            })
        };
        let controls = (0..1_000).map(|i| PlanControl {
            tick: 5,
            kind: NoteKind::PitchBend(i as f32 / 999.0),
        });
        let track = PlanTrack {
            notes: PlanNote::sorted(chord(0).chain(chord(5))),
            controls: controls.collect(),
            ..PlanTrack::default()
        };
        let mut performance = Performance::new();
        let mut scratch = Scratch::new();
        let live = [event(0, 5, NoteKind::On { velocity: 1.0 }); MAX_LIVE];
        for from in [0.0, 5.0, 10.0] {
            let window = Window {
                from,
                until: from + 5.0,
                offset_of: |_| 0,
            };
            performance.prepare(&track, 1, &[], Some(window), &live, &mut scratch);
            if from == 5.0 {
                assert_eq!(performance.controls[PITCH_BEND], 1.0);
            }
        }
        performance.release_live();
        let window = Window {
            from: 15.0,
            until: 20.0,
            offset_of: |_| 0,
        };
        performance.prepare(&track, 1, &[], Some(window), &[], &mut scratch);
        assert_eq!((performance.by_plan, performance.by_live), (0, 0));
    }
}

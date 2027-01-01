//! Keys, pedals and wheels that are being recorded, and how they become part of a
//! region.

use std::collections::{BTreeMap, BTreeSet};

use moss_audio_engine::{Heard, NoteKind};
use moss_project_model::{
    Bars, Clip, ClipId, ControlKind, EditError, Editor, Loop, MAX_TIME, NewControl, NewMidiTake,
    NewNote, ObjectId, OverlappingMidi, Placed, Project, SourceId, TICKS_PER_QUARTER,
    TICKS_PER_SHOWN_TICK, Ticks, TrackId, TrackKind,
};

use super::Punch;
use super::capture::Spot;
use super::keyboards::Played;
use recovery_log::{KindText, MidiRecoveryLog};

mod recovery_log;
pub(super) use recovery_log::{CopiedDiary, DiaryCopy, read};

/// Somebody who plays this much before the recording begins means its beginning.
pub(super) const EARLY: Ticks = TICKS_PER_QUARTER / 4;

/// A downbeat can come a thirty-second note early.
const DOWNBEAT: Ticks = TICKS_PER_QUARTER / 8;

/// What was played this long ago is behind what the engine is working on.
const SETTLED: Ticks = 2 * TICKS_PER_SHOWN_TICK;

/// The shortest note: one tick of those that people see.
pub(super) const SHORTEST: Ticks = TICKS_PER_SHOWN_TICK;

/// Musical time while recording. Later is greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    /// Counts the passes of the cycle since the recording began.
    pass: usize,
    tick: Ticks,
}

/// Before the engine was where the recording begins.
const BEFORE: Place = Place {
    pass: 0,
    tick: Ticks::MIN / 4,
};

const NEVER: Place = Place {
    pass: usize::MAX,
    tick: Ticks::MAX,
};

/// What is down on the live track now, whether something records or not.
#[derive(Clone, Default)]
pub(super) struct HeldMidiInput {
    /// With velocities.
    keys: BTreeMap<u8, u8>,
    /// Those that have been moved, with their values.
    controls: BTreeMap<ControlKind, f32>,
}

impl HeldMidiInput {
    pub fn has_keys(&self) -> bool {
        !self.keys.is_empty()
    }

    pub fn clear_keys(&mut self) {
        self.keys.clear();
    }

    pub fn releases(&self, played: &Played) -> bool {
        match played.kind {
            NoteKind::Off => self.keys.contains_key(&played.key),
            NoteKind::Control { controller: 64, .. } => self.pedal_down(),
            _ => false,
        }
    }

    pub fn play(&mut self, played: &Played) {
        match played.kind {
            NoteKind::On { velocity } => {
                self.keys.insert(played.key, velocity_of(velocity));
            }
            NoteKind::Off => {
                self.keys.remove(&played.key);
            }
            kind => {
                if let Some((kind, amount)) = control_of(kind) {
                    self.controls.insert(kind, amount);
                }
            }
        }
    }

    /// The pedals and wheels that the hands hold. Without them in the plan, it would let go of
    /// them where the recording begins.
    pub fn held_at(&self, tick: Ticks) -> Vec<NewControl> {
        self.controls
            .iter()
            .filter(|(kind, amount)| kind.is_held() && **amount != 0.0)
            .map(|(&kind, &amount)| NewControl::new(tick, kind, amount))
            .collect()
    }

    /// An instrument can still be sounding after its R button goes off.
    pub fn held(&self) -> bool {
        self.has_keys() || self.pedal_down()
    }

    fn pedal_down(&self) -> bool {
        self.controls
            .get(&ControlKind::Controller(64))
            .is_some_and(|v| *v > 0.)
    }

    /// The engine does the same when it stops: the keys and the pedals that are
    /// still down are not heard any more. A wheel stays where it is.
    pub fn let_go(&mut self) {
        self.keys.clear();
        self.controls.retain(|kind, _| match kind {
            ControlKind::Controller(number) => !(64..=69).contains(number),
            ControlKind::PitchBend | ControlKind::Pressure | ControlKind::Parameter { .. } => false,
        });
    }
}

/// The destination is known only when the recording is laid across regions.
#[derive(Clone, Copy)]
struct RecordedNote {
    played: NewNote,
    snapped: NewNote,
    /// The pass of `played`, before any move across the cycle jump.
    played_in: usize,
    /// The pass this note can start on its own.
    take_pass: usize,
}

/// What was played between two jumps of the cycle, for a take.
#[derive(Default)]
struct Pass {
    number: usize,
    alternative: bool,
    start: Ticks,
    end: Ticks,
    notes: Vec<NewNote>,
    controls: Vec<NewControl>,
    /// Where the hands have moved a controller. `controls` also says again what they had set
    /// before.
    moves: Vec<Ticks>,
}

/// The region on top up to this time. It may come to the top again later.
struct Part {
    region: usize,
    end: Ticks,
}

/// What one region gets of a recording in Take Folder mode.
struct RegionTakes {
    /// `None` makes a new one, which ends at `end`.
    into: Option<ClipId>,
    exact: bool,
    start: Ticks,
    end: Ticks,
    /// Where its last part ends, even if the region goes on underneath another.
    until: Ticks,
    takes: Vec<NewMidiTake>,
    /// The number of the one that is heard. `None` if the region goes on with what it played.
    plays: Option<usize>,
}

/// What the engine must play that the project does not have yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Unsaved {
    pub notes: Vec<NewNote>,
    pub controls: Vec<NewControl>,
    /// Between these times nothing else of the track is heard: the takes before this one.
    pub silences: Option<(Ticks, Ticks)>,
}

struct Stroke {
    key: u8,
    velocity: u8,
    start: Place,
    /// `None` while the key is down.
    end: Option<Place>,
}

struct Move {
    place: Place,
    kind: ControlKind,
    amount: f32,
}

impl Move {
    fn counts(&self) -> bool {
        self.amount != 0. || !self.kind.is_held() || self.kind == ControlKind::Controller(1)
    }
}

/// A recording of notes. Times are on the timeline.
pub(super) struct NoteTake {
    pub rides: Option<crate::sounds::RecordedAutomation>,
    pub track: TrackId,
    pub track_name: String,
    pub from: Ticks,
    pub punch: Option<Punch>,
    /// Engine jumps that did not reach the punch range.
    skipped: u32,
    engine_cycle: Option<(Ticks, Ticks)>,
    bars: Bars,
    /// Notes begin on this grid.
    grid: Option<Ticks>,
    /// Where the engine goes first, and how it counts that pass.
    starts_at: Ticks,
    first_pass: u32,
    /// What was played before the recording may still be heard.
    waits_for_old: bool,
    has_begun: bool,
    /// The newest one, also if it is off now.
    cycle: Option<(Ticks, Ticks)>,
    is_cycling: bool,
    /// The end of each recorded pass and the start of the next.
    jumps: Vec<(Ticks, Ticks)>,
    now: Place,
    /// A capture can leave out bars at the end in which nobody played.
    ended_at: Option<(Place, bool)>,
    /// The grid keeps the notes of a capture out of what a punch has recorded before and
    /// after them.
    room: (Place, Place),
    strokes: Vec<Stroke>,
    /// Where the keys that are down are in `strokes`.
    down: BTreeMap<u8, usize>,
    moves: Vec<Move>,
    diary: MidiRecoveryLog,
    /// MIDI sources also used by another instrument in this pass.
    pub shared: BTreeSet<SourceId>,
    overlapping: OverlappingMidi,
}

/// Where a [`NoteTake`] begins.
pub(super) struct Beginning {
    pub track: TrackId,
    pub track_name: String,
    pub from: Ticks,
    pub punch: Option<(Punch, u32)>,
    /// Where the engine was told to begin: earlier than `from` with a count-in.
    /// `None` if something plays already and goes on.
    pub starts_at: Option<Ticks>,
    pub first_pass: u32,
    pub waits_for_old: bool,
    pub grid: Option<Ticks>,
    pub overlapping: OverlappingMidi,
}

impl NoteTake {
    pub fn new(beginning: Beginning, bars: Bars, hands: &HeldMidiInput) -> Self {
        let Beginning {
            track,
            track_name,
            from,
            punch,
            starts_at,
            first_pass,
            waits_for_old,
            grid,
            overlapping,
        } = beginning;
        let mut take = Self {
            rides: None,
            track,
            track_name,
            from,
            punch: punch.map(|(p, _)| p),
            skipped: punch.map_or(0, |(_, jumps)| jumps),
            engine_cycle: None,
            bars,
            grid: grid.filter(|grid| *grid > 0),
            starts_at: starts_at.unwrap_or(from - EARLY),
            first_pass,
            waits_for_old,
            has_begun: starts_at.is_none(),
            cycle: None,
            is_cycling: false,
            jumps: Vec::new(),
            ended_at: None,
            room: (BEFORE, NEVER),
            now: match punch {
                Some(_) => BEFORE,
                None => Place {
                    pass: 0,
                    tick: starts_at.unwrap_or(from),
                },
            },
            strokes: Vec::new(),
            down: BTreeMap::new(),
            moves: Vec::new(),
            diary: MidiRecoveryLog::default(),
            shared: BTreeSet::new(),
            overlapping,
        };
        for (key, velocity) in &hands.keys {
            take.press(*key, *velocity, BEFORE);
        }
        for (kind, amount) in &hands.controls {
            take.turn(*kind, *amount, BEFORE);
        }
        take
    }

    /// Time goes on. `heard` is heard now, and `playhead` is where the engine was
    /// told to be.
    pub fn look(&mut self, heard: Option<Heard>, playhead: f64, cycle: Option<(Ticks, Ticks)>) {
        // After a jump, the cycle is already the one that has caused it.
        let cycle = if let Some(punch) = self.punch {
            self.engine_cycle = cycle.filter(|&(_, end)| self.from < end);
            self.engine_cycle.and_then(|c| punch.in_cycle(c))
        } else {
            cycle
        };
        let new = (cycle.or(self.cycle), cycle.is_some());
        if let (Some((start, end)), is_on) = new
            && new != (self.cycle, self.is_cycling)
        {
            let is_on = u8::from(is_on);
            (self.diary).add(format_args!("cycle = {start} {end} {is_on}"));
        }
        (self.cycle, self.is_cycling) = new;
        let Some(heard) = heard.filter(|heard| heard.playing) else {
            return;
        };
        let is_there = (heard.tick - playhead).abs() < EARLY as f64;
        let is_new = heard.pass == self.first_pass && is_there;
        self.has_begun |= is_new || !self.waits_for_old;
        if self.has_begun {
            self.now = self.place(&heard);
            let turns = heard.pass.saturating_sub(self.first_pass + self.skipped);
            if self.punch.is_some() && self.now.pass > turns as usize {
                self.move_entry();
            }
        }
    }

    /// Between the punch-out and the jump, which can still go somewhere else.
    fn move_entry(&mut self) {
        let pass = self.now.pass;
        let Some((start, _)) = self.cycle.filter(|(start, _)| *start != self.left(pass)) else {
            return;
        };
        // What was played in the gap keeps its distance to the entry.
        let by = start - self.left(pass);
        let strokes = self.strokes.iter_mut();
        let strokes = strokes.flat_map(|s| [Some(&mut s.start), s.end.as_mut()]);
        let moves = self.moves.iter_mut().map(|m| &mut m.place);
        for place in strokes.flatten().chain(moves).filter(|p| p.pass == pass) {
            place.tick += by;
        }
        self.jumps[pass - 1].1 = start;
        self.diary.add(format_args!("entry = {pass} {start}"));
    }

    /// Finds out about jumps on the way.
    fn place(&mut self, heard: &Heard) -> Place {
        let pass = heard.pass.saturating_sub(self.first_pass);
        let tick = heard.tick.round() as Ticks;
        let (pass, mut tick) = match self.punch {
            Some(punch) => {
                // A cycle behind the range never comes back to it.
                let cycle = (self.engine_cycle).filter(|&(start, _)| start < punch.right);
                if cycle.is_none() {
                    let last = self.now.pass;
                    let is_over = punch.right <= self.now.tick;
                    if pass < self.skipped {
                        // After the range it can have waited in the queue across a jump.
                        let tick = tick.min(punch.right);
                        return if is_over {
                            Place { pass: last, tick }
                        } else {
                            BEFORE
                        };
                    }
                    if is_over || self.now.tick <= self.left(last) {
                        self.skipped = self.skipped.max(pass.saturating_sub(last as u32));
                    }
                }
                punch.place(cycle, self.skipped, pass, tick)
            }
            None => (pass as usize, tick),
        };
        while self.jumps.len() < pass {
            let (start, end) = self.cycle.unwrap_or((tick, tick));
            self.jumps.push((end, start));
            self.diary.add(format_args!("jump = {end} {start}"));
        }
        // During a punch the time before the next left edge is meaningful.
        if self.punch.is_some() {
            return Place { pass, tick };
        }
        if let Some((end, _)) = self.jumps.get(pass) {
            tick = tick.min(end - 1);
        }
        if let Some(before) = pass.checked_sub(1) {
            tick = tick.max(self.jumps[before].1);
        }
        Place { pass, tick }
    }

    /// Call [`look`](Self::look) first.
    pub fn play(&mut self, played: &Played) {
        let place = match played.heard.filter(|heard| heard.playing) {
            _ if !self.has_begun => BEFORE,
            // Audio stands still, for example because the output was unplugged.
            None => self.now,
            Some(heard) => {
                let is_old = heard.pass < self.first_pass
                    || (heard.pass == self.first_pass && heard.tick < (self.starts_at - 1) as f64);
                match is_old {
                    true => BEFORE,
                    false => self.place(&heard),
                }
            }
        };
        self.play_at(played, place);
    }

    pub fn play_before(&mut self, played: &Played) {
        self.play_at(played, BEFORE);
    }

    fn play_at(&mut self, played: &Played, place: Place) {
        self.now = self.now.max(place);
        match played.kind {
            NoteKind::On { velocity } => self.press(played.key, velocity_of(velocity), place),
            NoteKind::Off => {
                let Place { pass, tick } = place;
                if self.punch.is_none() {
                    self.diary
                        .add(format_args!("off = {pass} {tick} {}", played.key));
                }
                self.release(played.key, place);
            }
            kind => {
                if let Some((kind, amount)) = control_of(kind) {
                    self.turn(kind, amount, place);
                }
            }
        }
    }

    fn press(&mut self, key: u8, velocity: u8, place: Place) {
        let Place { pass, tick } = place;
        if self.punch.is_none() {
            self.diary
                .add(format_args!("on = {pass} {tick} {key} {velocity}"));
        }
        self.strike(key, velocity, place);
    }

    fn turn(&mut self, kind: ControlKind, amount: f32, place: Place) {
        // The pedal may have gone down before this layer was armed.
        if kind == ControlKind::Controller(64)
            && amount == 0.
            && self
                .moves
                .iter()
                .rev()
                .find(|m| m.kind == kind)
                .is_none_or(|m| m.amount == 0.)
        {
            return;
        }
        let Some(text) = KindText::of(kind) else {
            return;
        };
        let Place { pass, tick } = place;
        if self.punch.is_none() {
            self.diary
                .add(format_args!("move = {pass} {tick} {text} {amount}"));
        }
        self.moves.push(Move {
            place,
            kind,
            amount,
        });
    }

    fn strike(&mut self, key: u8, velocity: u8, start: Place) {
        // Two keyboards can press the same key.
        self.release(key, start);
        self.down.insert(key, self.strokes.len());
        self.strokes.push(Stroke {
            key,
            velocity,
            start,
            end: None,
        });
    }

    fn release(&mut self, key: u8, end: Place) {
        if let Some(stroke) = self.down.remove(&key) {
            self.strokes[stroke].end = Some(end);
        }
    }

    /// Counts the passes of the cycle, from 0.
    pub fn pass(&self) -> u32 {
        self.visible_pass() as u32
    }

    fn left(&self, pass: usize) -> Ticks {
        match pass {
            0 => self.from,
            _ => self.jumps[pass - 1].1,
        }
    }

    /// Forgets a last pass that has reached less than one displayed tick into the range.
    /// `Capture::taken` leaves the same out, so what was played there can still be captured.
    pub fn drop_short_pass(&mut self) {
        let left = self.left(self.now.pass);
        if self.punch.is_some() && (left..left + SHORTEST).contains(&self.now.tick) {
            self.now.tick = left;
        }
    }

    /// Leave the completed pass in sight during the gap.
    fn visible_pass(&self) -> usize {
        let pass = self.now.pass;
        if self.punch.is_some() && pass > 0 && self.now.tick <= self.left(pass) {
            pass - 1
        } else {
            pass
        }
    }

    /// The part of the timeline that has been recorded. Both are `from` before it
    /// has begun.
    pub fn range(&self) -> (Ticks, Ticks) {
        let jumps = match self.punch {
            Some(_) => &self.jumps[..self.visible_pass()],
            None => &self.jumps[..],
        };
        let starts = jumps.iter().map(|j| j.1);
        let ends = self.jumps.iter().map(|(end, _)| *end);
        let start = starts.min().map_or(self.from, |start| start.min(self.from));
        let end = ends.max().unwrap_or(self.from);
        (start, end.max(self.now.tick).max(self.from))
    }

    /// How much time has been recorded, with all passes.
    pub fn seconds(&self, tempo: &moss_project_model::TempoMap) -> f64 {
        let mut length = 0.;
        let mut start = self.from;
        for (end, next) in &self.jumps {
            length += tempo.frames_between(start, *end);
            start = *next;
        }
        (length + tempo.frames_between(start, self.now.tick.max(start))) / crate::SAMPLE_RATE
    }

    /// Letting go alone makes no take. Turning modulation down to zero counts.
    fn played_moves(&self) -> impl Iterator<Item = &Move> {
        self.moves.iter().filter(move |m| {
            let Place { pass, tick } = m.place;
            let inside = match self.punch {
                Some(punch) => m.place < self.now && (self.left(pass)..punch.right).contains(&tick),
                None => pass > 0 || tick >= self.from,
            };
            inside && (!self.makes_takes() || m.counts())
        })
    }

    /// Whether nothing was played.
    pub fn is_empty(&self) -> bool {
        self.played_moves().next().is_none() && self.notes_at(self.now).next().is_none()
    }

    /// First attack or movement, before quantizing. A release alone never starts a capture.
    pub fn first_played(&self) -> Option<(u32, Ticks)> {
        let notes = self.notes_at(self.now).map(|(_, note)| Place {
            pass: note.played_in,
            tick: note.played.start,
        });
        let moved = self.played_moves().filter(|m| m.counts()).map(|m| m.place);
        let first = notes.chain(moved).min()?;
        let bar = self.bars.at(first.tick).end;
        let tick = if bar - first.tick <= EARLY && self.downbeat(first.pass, bar) {
            bar
        } else {
            first.tick
        };
        Some((self.first_pass + first.pass as u32, tick))
    }

    fn downbeat(&self, pass: usize, bar: Ticks) -> bool {
        let end = self
            .jumps
            .get(pass)
            .map(|jump| jump.0)
            .or_else(|| self.cycle.filter(|_| self.is_cycling).map(|cycle| cycle.1));
        if end == Some(bar) {
            return false;
        }
        let mut struck = false;
        for stroke in &self.strokes {
            let Some((_, note)) = self.note(stroke, stroke.start.pass, self.now) else {
                continue;
            };
            if note.played_in == pass && note.played.start <= bar {
                let early = bar - note.played.start;
                // A key that was down before is no stroke, however late playback began.
                let is_held = stroke.start == BEFORE;
                if is_held || early > DOWNBEAT || note.played.length <= early {
                    return false;
                }
                struck = true;
            }
        }
        struck
    }

    /// Only the choice of take needs to know how long playback went on. For `room` see there.
    pub fn ended_at(&mut self, end: Spot, cycling: bool, room: [Option<Spot>; 2]) {
        let place = |(pass, tick): Spot| {
            let pass = pass.checked_sub(self.first_pass)? as usize;
            let tick = tick.round() as Ticks;
            Some(Place { pass, tick })
        };
        self.ended_at = place(end).map(|end| (end, cycling));
        let [first, last] = room.map(|edge| edge.and_then(place));
        self.room = (first.unwrap_or(BEFORE), last.unwrap_or(NEVER));
    }

    /// The region that takes the notes, if there is one.
    pub fn region(&self, editor: &Editor) -> Option<ClipId> {
        region_at(editor, self.track, self.range().0)
    }

    /// Until now, also those whose keys are down.
    pub fn notes(&self) -> Vec<NewNote> {
        self.notes_at(self.now)
            .map(|(_, note)| note.snapped)
            .collect()
    }

    pub fn makes_takes(&self) -> bool {
        self.overlapping == OverlappingMidi::TakeFolder
    }

    /// Notes to draw and the highest number among the takes the recording would add.
    pub fn shown(&self, editor: &mut Editor, is_over: bool) -> (Vec<NewNote>, Option<usize>) {
        if !self.makes_takes() {
            return (self.notes(), None);
        }
        let regions = self.regions(editor, self.track, true);
        let project = editor.project();
        let mut folders = BTreeMap::new();
        let number = regions.iter().fold(1, |highest, region| {
            let (before, folder) = match region.into.and_then(|id| project.clip(id)) {
                // record_midi_takes_in keeps an empty first take if no recorded pass plays.
                None => (usize::from(region.plays.is_none()), None),
                Some(clip) if self.shared.contains(&clip.source) => {
                    // Another armed track uses these notes, so landing copies the visible takes.
                    let copies = project.takes_of(clip).map_or(1, |folder| folder.takes.len());
                    (copies, None)
                }
                Some(clip) => (project.takes_ever(clip), clip.chosen.map(|it| it.folder)),
            };
            let number = match folder {
                Some(id) => {
                    let count = folders.entry(id).or_insert(before);
                    *count += region.takes.len();
                    *count
                }
                None => before + region.takes.len(),
            };
            highest.max(number)
        });
        let notes = if is_over {
            regions
                .into_iter()
                .filter_map(|region| region.shown(project))
                .flatten()
                .collect()
        } else {
            self.notes_at(self.now)
                .filter(|(place, _)| place.pass == self.visible_pass())
                .map(|(_, note)| note.snapped)
                .collect()
        };
        (notes, Some(number))
    }

    /// The passes in which something was played.
    fn passes(&self) -> Vec<Pass> {
        let mut passes = BTreeMap::<_, Pass>::new();
        for (_, note) in self.notes_at(self.now) {
            passes.entry(note.take_pass).or_default();
        }
        let has_notes = !passes.is_empty();
        for m in self.played_moves() {
            passes
                .entry(m.place.pass)
                .or_default()
                .moves
                .push(m.place.tick);
        }
        for (place, note) in self.notes_at(self.now) {
            if let Some(pass) = passes.get_mut(&place.pass) {
                pass.notes.push(note.snapped);
            } else {
                // The grid would put it alone into a pass where nobody has played.
                passes
                    .get_mut(&note.played_in)
                    .unwrap()
                    .notes
                    .push(note.played);
            }
        }
        for (place, control) in self.controls_at(self.now, true) {
            if let Some(pass) = passes.get_mut(&place.pass) {
                pass.controls.push(control);
            }
        }
        // The grid can have moved all that was played in a pass into the next one.
        passes
            .into_iter()
            .filter(|(_, pass)| !pass.moves.is_empty() || !pass.notes.is_empty())
            .map(|(number, pass)| {
                let start = self.left(number);
                let end = self.jumps.get(number).map_or(self.now.tick, |jump| jump.0);
                Pass {
                    number,
                    start,
                    end: end.max(start + 1),
                    alternative: has_notes && pass.notes.is_empty(),
                    ..pass
                }
            })
            .collect()
    }

    /// The number of the pass that is heard afterwards: the last one, unless it was cut off
    /// in its first bar.
    fn plays(&self, passes: &[Pass]) -> usize {
        let mut played = passes.iter().rev().filter(|pass| !pass.alternative);
        let Some(last) = played.next() else { return 0 };
        let bar = self.bars.at(last.start).signature.bar_length();
        let (end, cycling) = self.ended_at.unwrap_or((self.now, self.is_cycling));
        let is_cut_off = last.number == end.pass && cycling;
        match is_cut_off && last.end.max(end.tick) - last.start < bar {
            true => played.next().unwrap_or(last).number,
            false => last.number,
        }
    }

    /// With the time at which each begins, as if the keys that are down were
    /// released at `now`.
    fn notes_at(&self, now: Place) -> impl Iterator<Item = (Place, RecordedNote)> {
        self.strokes.iter().flat_map(move |s| {
            let last = match self.punch {
                Some(_) => s.end.unwrap_or(now).pass,
                None => s.start.pass,
            };
            (s.start.pass..=last).filter_map(move |pass| self.note(s, pass, now))
        })
    }

    /// `None` if it adds nothing to this pass.
    fn note(&self, stroke: &Stroke, pass: usize, now: Place) -> Option<(Place, RecordedNote)> {
        let released = stroke.end.unwrap_or(now);
        let mut start = stroke.start;
        let right = self.jumps.get(pass).map_or(now.tick, |jump| jump.0);
        let mut end = if released.pass > pass {
            right
        } else {
            released.tick
        };
        if self.punch.is_some() {
            let left = self.left(pass);
            if pass > start.pass {
                // Still down after a gap. It has no early attack in this pass.
                if end <= left {
                    return None;
                }
                start = Place { pass, tick: left };
            } else if start.tick < left {
                if start.tick >= left - EARLY {
                    end = end.max(left + (end - start.tick).min(EARLY));
                } else if end <= left {
                    return None;
                }
                start.tick = left;
            }
            if start.tick + SHORTEST > right {
                return None;
            }
            end = end.min(right);
        } else if start.pass == 0 && start.tick < self.from {
            if start.tick < self.from - EARLY && end <= self.from + EARLY {
                return None;
            }
            let length = (end - start.tick).min(EARLY);
            // In the cycle, what lies before it would never be heard again.
            let can_stay = start.tick >= self.from - EARLY
                && end > self.from
                && !self.is_cycling
                && self.jumps.is_empty();
            if !can_stay {
                start.tick = self.from;
                end = end.max(start.tick + length);
            }
        }
        let note = |start: Place, end: Ticks| NewNote {
            hold: Default::default(),
            start: start.tick,
            length: (end - start.tick).max(SHORTEST),
            key: stroke.key,
            velocity: stroke.velocity,
        };
        let played = note(start, end);
        let played_in = start.pass;
        let snapped = self
            .grid
            .map_or((start, end), |grid| self.quantized(start, end, grid, right));
        let crosses = snapped.0.pass > played_in;
        let (start, end, take_pass) = if (crosses || self.grid.is_none())
            && let Some((next, end, before)) = self.held_into_next_pass(stroke.start, released)
            && (crosses || before <= DOWNBEAT)
        {
            let take_pass = if before <= DOWNBEAT {
                next.pass
            } else {
                played_in
            };
            (next, end, take_pass)
        } else if crosses && released.pass > played_in {
            (start, end, played_in)
        } else {
            (snapped.0, snapped.1, played_in)
        };
        let note = RecordedNote {
            played,
            snapped: note(start, end),
            played_in,
            take_pass,
        };
        Some((start, note))
    }

    fn held_into_next_pass(&self, start: Place, released: Place) -> Option<(Place, Ticks, Ticks)> {
        if self.punch.is_some() || released.pass <= start.pass {
            return None;
        }
        let &(right, left) = self.jumps.get(start.pass)?;
        let before = right.checked_sub(start.tick)?;
        if before < 0 {
            return None;
        }
        let next = Place {
            pass: start.pass + 1,
            tick: left,
        };
        let mut end = if released.pass == next.pass {
            released.tick
        } else {
            self.jumps.get(next.pass)?.0
        };
        if next.pass == self.room.1.pass {
            end = end.min(self.room.1.tick);
        }
        // A late release belongs to the earlier pass. There must also be room for a note.
        let after = end - left;
        (next >= self.room.0 && next <= self.room.1 && after > before && after >= SHORTEST)
            .then_some((next, end, before))
    }

    /// Moves a note to the next line of the grid. It keeps its length.
    fn quantized(&self, start: Place, end: Ticks, grid: Ticks, right: Ticks) -> (Place, Ticks) {
        let bar = self.bars.at(start.tick);
        let into_bar = (start.tick - bar.start + grid / 2).div_euclid(grid) * grid;
        let tick = (bar.start + into_bar).min(bar.end);
        let length = end - start.tick;
        let jump = self.jumps.get(start.pass).copied();
        let cycle = self.cycle.filter(|_| self.is_cycling);
        let jump = jump.or(cycle.map(|(start, end)| (end, start)));
        // What a punch has recorded of this pass has an edge of its own, see below.
        let (place, to) = match jump.filter(|_| self.punch.is_none()) {
            Some((last, next)) if start.tick < last && tick >= last => (
                Place {
                    pass: start.pass + 1,
                    tick: next,
                },
                next + length,
            ),
            Some((last, _)) if end <= last => (Place { tick, ..start }, (tick + length).min(last)),
            _ => (Place { tick, ..start }, tick + length),
        };
        // It takes nothing out of a punch and nothing into one.
        let (first, last) = match self.punch {
            Some(_) => {
                let place = |tick| Place { tick, ..start };
                (place(self.left(start.pass)), place(right))
            }
            None => self.room,
        };
        let shortest = Place {
            tick: place.tick + SHORTEST,
            ..place
        };
        if place < first || shortest > last {
            return (start, end);
        }
        let is_last = place.pass == last.pass;
        (place, if is_last { to.min(last.tick) } else { to })
    }

    /// Until `now`. At the end of a recording, pedals go up and wheels go back.
    fn controls_at(&self, now: Place, is_over: bool) -> Vec<(Place, NewControl)> {
        let mut controls = Controls {
            // Another take does not have what the first one has set.
            starts_anew: self.makes_takes() || self.punch.is_some(),
            ..Controls::default()
        };
        let first = Place {
            pass: 0,
            tick: self.from,
        };
        // The grid can put the first notes before it.
        let notes = (self.grid.iter()).flat_map(|_| self.notes_at(now));
        let beginning = notes.map(|(place, _)| place).fold(first, Ord::min);
        let mut has_begun = false;
        let mut pass = 0;
        let moves = self
            .moves
            .iter()
            .map(|m| (m.place, Some((m.kind, m.amount))));
        for (place, moved) in moves.chain([(now, None)]) {
            loop {
                let first = Place {
                    pass,
                    tick: self.left(pass),
                };
                if !has_begun && place >= first && (self.punch.is_none() || now > first) {
                    // What was down before counts from the beginning on.
                    has_begun = true;
                    let start = if pass == 0 { beginning } else { first };
                    controls.set_all(start);
                    if start < first && !controls.starts_anew {
                        // Merge can have old movements in between.
                        controls.set_all(first);
                    }
                }
                if pass >= place.pass {
                    break;
                }
                controls.let_go(Place {
                    pass,
                    tick: self.jumps[pass].0,
                });
                pass += 1;
                has_begun = false;
            }
            if let Some((kind, amount)) = moved {
                if self.punch.is_some() && place >= now {
                    continue;
                }
                controls.set(has_begun.then_some(place), kind, amount);
            }
        }
        if has_begun && is_over {
            // The pedal can go down again right there, in what a punch has recorded.
            let is_edge = Ticks::from(now == self.room.1);
            let tick = now.tick - is_edge;
            controls.let_go(Place { tick, ..now });
        }
        controls.list
    }

    /// What the engine must play with the cycle on, because the project does not
    /// have it yet. `None` without a cycle.
    ///
    /// It contains this pass as well, as far as the engine has passed it: the first
    /// note of the next pass must be there before the jump. What is behind the
    /// engine is not played twice.
    ///
    /// Of takes, nothing is heard again: not the passes before, and not the region.
    pub fn repeated(&self) -> Option<Unsaved> {
        if self.makes_takes() {
            let silences = if let Some(punch) = self.punch {
                (punch.left, punch.right)
            } else {
                let (start, end) = self.range();
                // Behind the end of the cycle it does not jump any more.
                match self.cycle {
                    Some((first, last)) if self.is_cycling && self.now.tick < last => {
                        (start.min(first), end.max(last))
                    }
                    _ => (start, MAX_TIME),
                }
            };
            return Some(Unsaved {
                silences: Some(silences),
                ..Unsaved::default()
            });
        }
        let (_, end) = self.cycle?;
        if self.jumps.is_empty() && !self.is_cycling {
            return None;
        }
        let pass = self.now.pass;
        let settled = Place {
            pass,
            tick: self.now.tick - SETTLED,
        };
        let held_until = Place { pass, tick: end };
        let notes = self.notes_at(held_until);
        let controls = self.controls_at(self.now, false).into_iter();
        Some(Unsaved {
            notes: notes
                .filter(|n| n.0 < settled)
                .map(|n| n.1.snapped)
                .collect(),
            controls: controls.filter(|c| c.0 < settled).map(|c| c.1).collect(),
            silences: None,
        })
    }

    /// All merged passes after punch-out, including the last key and pedal releases.
    pub fn finished(&self) -> Unsaved {
        if self.punch.is_some() && self.is_empty() {
            return Unsaved::default();
        }
        let controls = self.controls_at(self.now, true);
        Unsaved {
            notes: self.notes(),
            controls: controls.into_iter().map(|(_, control)| control).collect(),
            silences: None,
        }
    }

    /// Puts it into the project, as one step. Returns the regions that have it now, none
    /// if nothing was played.
    pub fn land(&self, editor: &mut Editor) -> Result<Vec<ClipId>, EditError> {
        if self.is_empty() {
            return Ok(Vec::new());
        }
        if self.makes_takes() {
            return editor.group("Record", |editor| {
                let track = self.usable_track(editor)?;
                let regions = self.regions(editor, track, false).into_iter();
                regions
                    .map(|region| {
                        let (is_new, filled) =
                            (region.into.is_none(), (region.start, region.until));
                        let id = region.write(editor, &self.shared, track)?;
                        if is_new {
                            self.trim_new(editor, id, filled)?;
                        }
                        Ok(id)
                    })
                    .collect()
            });
        }
        let notes = self.notes_at(self.now).collect();
        let (start, end) = self.range();
        let end = end.max(self.from + 1);
        let controls = self.controls_at(self.now, true);
        let is_before = |place: &Place| place.pass > 0 && place.tick < self.from;
        let (notes_before, notes) = part(notes, is_before);
        let (controls_before, controls) = part(controls, is_before);
        // The grid can reach the next pass before the cycle jumps.
        let start = notes_before
            .iter()
            .map(|note| note.snapped.start)
            .fold(start, Ticks::min);
        editor.group("Record", |editor| {
            let track = self.usable_track(editor)?;
            let whole = region_at(editor, track, start) == region_at(editor, track, self.from);
            if whole {
                let notes = [notes_before, notes].concat();
                let controls = [controls_before, controls].concat();
                return lay(editor, self, track, (start, end), notes, controls);
            }
            // It began in the middle of the cycle, in another region than the one
            // at the cycle's start.
            let mut clips = lay(editor, self, track, (self.from, end), notes, controls)?;
            // A key can still be held where the recording began.
            let ends = notes_before
                .iter()
                .map(|n| n.snapped.start + n.snapped.length);
            let range = (start, ends.fold(self.from, Ticks::max));
            clips.extend(lay(
                editor,
                self,
                track,
                range,
                notes_before,
                controls_before,
            )?);
            Ok(clips)
        })
    }

    /// A new region with something in this range fills whole bars, but stays out of what a punch
    /// has recorded.
    fn trim_new(
        &self,
        editor: &mut Editor,
        id: ClipId,
        (from, to): (Ticks, Ticks),
    ) -> Result<(), EditError> {
        let clip = editor.project().clip(id).map(|c| (c.start, c.end()));
        let Some((start, end)) = clip else {
            return Ok(());
        };
        let (left, right) = (self.room.0.tick, self.room.1.tick);
        if start < left && left <= from {
            editor.trim_left(&[(id, left)])?;
        }
        if to <= right && right < end {
            editor.trim_right(&[(id, right)])?;
        }
        Ok(())
    }

    /// Somebody can have deleted the track meanwhile, or taken over its instrument.
    pub fn can_use_track(&self, editor: &Editor) -> bool {
        let project = editor.project();
        let is_mine = (project.instrument(self.track))
            .is_none_or(|slot| editor.slot_locked_by(slot.id).is_none());
        project.track(self.track).is_some() && is_mine
    }

    pub fn usable_track(&self, editor: &mut Editor) -> Result<TrackId, EditError> {
        if self.can_use_track(editor) {
            return Ok(self.track);
        }
        let after = editor.project().track(self.track).map(|track| track.id);
        editor.add_track(TrackKind::Instrument, &self.track_name, after)
    }
}

/// Collects the moves of controllers.
#[derive(Default)]
struct Controls {
    list: Vec<(Place, NewControl)>,
    values: BTreeMap<ControlKind, f32>,
    /// After a jump, everything is said again, not only what is held.
    starts_anew: bool,
}

impl Controls {
    fn set(&mut self, place: Option<Place>, kind: ControlKind, amount: f32) {
        let old = self.values.insert(kind, amount);
        if let Some(place) = place
            && old != Some(amount)
        {
            self.push(place, kind, amount);
        }
    }

    fn push(&mut self, place: Place, kind: ControlKind, amount: f32) {
        let control = NewControl::new(place.tick, kind, amount);
        self.list.push((place, control));
    }

    fn set_all(&mut self, place: Place) {
        for (kind, amount) in self.values.clone() {
            // What is not held stays as it is after a jump. A new take says it again, also if
            // it is at zero.
            let is_said = match kind.is_held() {
                true => amount != 0.,
                false => self.starts_anew || place.pass == 0 && amount != 0.,
            };
            if is_said {
                self.push(place, kind, amount);
            }
        }
    }

    /// What is held would go on without end in the other passes and after the
    /// recording.
    fn let_go(&mut self, place: Place) {
        for (kind, amount) in self.values.clone() {
            if amount != 0.0 && kind.is_held() {
                self.push(place, kind, 0.0);
            }
        }
    }
}

fn part<T>(list: Vec<(Place, T)>, is_before: impl Fn(&Place) -> bool) -> (Vec<T>, Vec<T>) {
    let (before, after): (Vec<_>, Vec<_>) = list.into_iter().partition(|(p, _)| is_before(p));
    let only = |list: Vec<(Place, T)>| list.into_iter().map(|(_, value)| value).collect();
    (only(before), only(after))
}

/// An overdub normally edits aliases together. Two overdubs into the same
/// source would write every note twice, including after crash recovery.
pub(super) fn shared_sources(
    project: &Project,
    tracks: &[TrackId],
    overlapping: OverlappingMidi,
) -> BTreeMap<TrackId, BTreeSet<SourceId>> {
    let mut shared = BTreeMap::<_, BTreeSet<_>>::new();
    if tracks.len() > 1 {
        let mut first = BTreeMap::new();
        for &track in tracks {
            for clip in project.clips_on(track) {
                // Aliases can play different takes, and a new one goes to all of them.
                let folder = project.takes_of(clip);
                let folder = folder.filter(|_| overlapping == OverlappingMidi::TakeFolder);
                let takes = folder.into_iter().flat_map(|folder| &folder.takes);
                for source in takes.map(|take| take.source).chain([clip.source]) {
                    let other = *first.entry(source).or_insert(track);
                    if other != track {
                        shared.entry(other).or_default().insert(source);
                        shared.entry(track).or_default().insert(source);
                    }
                }
            }
        }
    }
    shared
}

/// Writes what was played in `start..end` into the region that is there, and into
/// a new one where there is none. Returns those regions.
fn lay(
    editor: &mut Editor,
    take: &NoteTake,
    track: TrackId,
    (start, end): (Ticks, Ticks),
    notes: Vec<RecordedNote>,
    mut controls: Vec<NewControl>,
) -> Result<Vec<ClipId>, EditError> {
    if notes.is_empty() && controls.is_empty() {
        return Ok(Vec::new());
    }
    let into = own_region_at(editor, &take.shared, track, start)?;
    let into = match into {
        None if take.punch.is_some() => {
            Some(editor.add_midi_clip(track, start, end - start, "")?)
        }
        _ => into,
    };
    if let Some(clip) = into.and_then(|id| editor.project().clip(id)) {
        // The region does not grow to the left for what the grid would hide.
        for control in &mut controls {
            control.tick = control.tick.max(clip.start);
        }
    }
    // A region does not play what lies at its end. Letting go there is not needed.
    let moved = (controls.iter()).filter(|c| c.amount != 0. || !c.kind.is_held());
    let last = moved.map(|c| c.tick + 1).fold(end, Ticks::max);
    let seam = into.and_then(|clip| seam(editor, clip, last));
    let (later_notes, here): (Vec<_>, Vec<_>) =
        (notes.into_iter()).partition(|n| seam.is_some_and(|at| n.snapped.start >= at));
    let here = inside(editor, into, end, &here);
    let Some(seam) = seam else {
        let clips = editor.record_midi(track, into, start, last, &here, &controls)?;
        let moves = controls.iter().map(|c| (c.tick, c.tick));
        let parts = here.iter().map(|n| (n.start, n.start + n.length));
        let filled = moves
            .chain(parts)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        if let (None, &[new], Some(filled)) = (into, clips.as_slice(), filled) {
            take.trim_new(editor, new, filled)?;
        }
        return Ok(clips);
    };
    let (controls, later_controls): (Vec<_>, _) = controls.into_iter().partition(|c| c.tick < seam);
    let mut clips = Vec::new();
    if !(here.is_empty() && controls.is_empty()) {
        clips = editor.record_midi(track, into, start, seam, &here, &controls)?;
    }
    clips.extend(lay(
        editor,
        take,
        track,
        (seam, end),
        later_notes,
        later_controls,
    )?);
    Ok(clips)
}

impl NoteTake {
    /// Gives every region that lies there its part of each pass, and a new one what lies before
    /// the next region. Nothing is written. A region in which nobody has played stays as it is.
    ///
    /// The pass that is heard is the same one in all regions, or the last one before it that
    /// has something in that region.
    fn regions(&self, editor: &mut Editor, track: TrackId, preview: bool) -> Vec<RegionTakes> {
        let mut passes = self.passes();
        if passes.is_empty() {
            return Vec::new();
        }
        let plays = self.plays(&passes);
        for pass in &mut passes {
            // The grid can put an attack on either side of the recorded time.
            if self.grid.is_some() {
                pass.start = pass
                    .notes
                    .iter()
                    .map(|n| n.start)
                    .fold(pass.start, Ticks::min)
                    .max(0);
            }
            let ends = pass.notes.iter().map(|n| n.start + n.length);
            let moves = pass.moves.iter().map(|tick| tick + 1);
            pass.end = ends.chain(moves).fold(pass.end, Ticks::max);
        }
        let mut regions: Vec<RegionTakes> = Vec::new();
        let mut hosts = BTreeMap::new();
        let mut parts = Vec::new();
        let (mut start, end) = match self.punch {
            Some(_) => self.range(),
            None => (
                passes.iter().map(|p| p.start).min().unwrap_or_default(),
                passes.iter().map(|p| p.end).max().unwrap_or_default(),
            ),
        };
        let project = editor.project();
        let lane = if preview && !self.can_use_track(editor) {
            &[]
        } else {
            project.placed_on(track)
        };
        let at = |tick| region_in(editor, lane, tick);
        while start < end {
            let clip = at(start).and_then(|id| project.clip(id));
            let after = lane.partition_point(|c| c.start <= start);
            let next = lane[after..]
                .iter()
                .filter_map(|c| project.clip(c.id))
                .find(|c| c.start < c.end() && can_take_notes(editor, c))
                .map(|c| c.start);
            // A region pulled left has no room before the zero of its source.
            let zero = clip.map(|c| c.to_timeline(0)).filter(|&t| start < t);
            let clip = clip.filter(|_| zero.is_none());
            let into = clip.map(|c| c.id);
            let cut = clip.and_then(|c| {
                at(c.end())
                    .map(|_| c.end())
                    .or_else(|| seam(editor, c.id, end))
            });
            let border = next.into_iter().chain(cut).chain(zero).min();
            let until = border.unwrap_or(end).min(end);
            let id = into.and_then(|clip| hosts.get(&clip).copied());
            let region = id.unwrap_or_else(|| {
                let right = match clip {
                    Some(clip) => clip.end(),
                    None if self.punch.is_some() => until,
                    None => {
                        let bar = project.bars().at(until - 1).end;
                        border.unwrap_or(bar).min(bar)
                    }
                };
                regions.push(RegionTakes {
                    into,
                    exact: self.punch.is_some(),
                    start,
                    until,
                    end: right,
                    takes: Vec::new(),
                    plays: None,
                });
                let index = regions.len() - 1;
                if let Some(clip) = into {
                    hosts.insert(clip, index);
                }
                index
            });
            regions[region].until = until;
            regions[region].end = regions[region].end.max(until);
            parts.push(Part { region, end: until });
            start = until;
        }
        for pass in passes {
            pass.divide(&parts, &mut regions, plays, || {
                (!preview).then(|| editor.new_id())
            });
        }
        regions.retain(|r| !r.takes.is_empty());
        regions
    }
}

impl Pass {
    /// Each region gets one take spanning all its parts.
    fn divide(
        self,
        parts: &[Part],
        regions: &mut [RegionTakes],
        plays: usize,
        mut new_hold: impl FnMut() -> Option<ObjectId>,
    ) {
        let at = |tick| &parts[parts.partition_point(|p| p.end <= tick)];
        let mut takes: Vec<_> = regions
            .iter()
            .map(|r| NewMidiTake {
                alternative: self.alternative,
                start: self.start.max(r.start),
                ..NewMidiTake::default()
            })
            .collect();
        let mut played = vec![false; regions.len()];
        for tick in self.moves {
            played[at(tick).region] = true;
        }
        let mut downbeats = BTreeSet::new();
        for note in &self.notes {
            let part = at(note.start);
            // A key already sounding here keeps an early attack in this region.
            let mut edge = regions[part.region].end;
            while goes_into(note, edge) {
                let next = at(edge).region;
                played[next] = true;
                edge = regions[next].end;
            }
            if part.end - note.start <= DOWNBEAT && goes_into(note, part.end) {
                downbeats.insert(part.end);
            } else {
                played[part.region] = true;
            }
        }
        let mut held = BTreeMap::new();
        let mut controls = self.controls.into_iter();
        let edges = parts
            .iter()
            .map(|part| part.end)
            .filter(|t| (self.start..self.end).contains(t));
        for tick in edges.chain([self.end]) {
            let i = at(tick - 1).region;
            let count = controls
                .as_slice()
                .partition_point(|c| c.tick < tick || tick == self.end);
            for c in controls.by_ref().take(count) {
                if c.kind.is_held() {
                    if c.amount == 0. {
                        held.remove(&c.kind);
                    } else {
                        held.insert(c.kind, c.amount);
                    }
                }
                takes[i].controls.push(c);
            }
            if tick == self.end {
                break;
            }
            let next = at(tick).region;
            // A downbeat on its own belongs to the next part. What is held
            // there can then carry on into the parts after it.
            played[next] |= !played[i] && downbeats.contains(&tick);
            for (&kind, &amount) in &held {
                let id = new_hold();
                let ahead = controls.as_mut_slice().iter_mut();
                let mut soon = ahead.take_while(|c| c.tick <= tick + EARLY);
                let release = soon.find(|c| c.kind == kind && c.amount == 0.);
                played[next] |= played[i] && self.end - tick > EARLY && release.is_none();
                // If the foot goes up right there, the next region only has that.
                if let Some(up) = release.filter(|c| c.tick == tick) {
                    up.hold.from = id;
                } else {
                    let mut again = NewControl::new(tick, kind, amount);
                    again.hold.from = id;
                    takes[next].controls.push(again);
                }
                if regions[i].end > tick {
                    // The lower region lets go here unless the upper one carries on.
                    let mut release = NewControl::new(tick, kind, 0.);
                    release.hold.to = id;
                    takes[i].controls.push(release);
                } else {
                    // Deleting the last adjustment must leave the pedal down.
                    let lane = takes[i]
                        .controls
                        .iter_mut()
                        .rev()
                        .filter(|c| c.kind == kind);
                    for c in lane.take_while(|c| c.amount != 0.) {
                        c.hold.to = id;
                    }
                }
            }
        }

        for whole in self.notes {
            let part = at(whole.start);
            let mut note = if played[part.region] {
                whole
            } else {
                from_there(whole, part.end)
            };
            let mut i = at(note.start).region;
            loop {
                let edge = regions[i].end;
                let crosses = note.start + note.length > edge;
                let id = if crosses { new_hold() } else { None };
                note.hold.to = id;
                takes[i].notes.push(note);
                if !crosses {
                    break;
                }
                note = from_there(whole, edge);
                note.hold.from = id;
                if !goes_into(&whole, edge) {
                    note.velocity = 0;
                }
                // A downbeat can have moved into a shorter region.
                i = at(edge).region;
                played[i] |= note.velocity != 0;
            }
        }

        // Underneath the next region it replaces what was there if somebody has played there.
        let last = parts
            .iter()
            .rfind(|p| played[p.region])
            .map_or(self.start, |p| p.end);
        for ((region, mut take), played) in regions.iter_mut().zip(takes).zip(played) {
            if played {
                take.end = self.end.min(region.end).min(region.until.max(last));
                if !self.alternative && self.number <= plays {
                    region.plays = Some(region.takes.len());
                }
                region.takes.push(take);
            }
        }
    }
}

impl RegionTakes {
    /// Draw only the part inside the window. The next region draws the rest.
    fn shown(self, project: &Project) -> Option<Vec<NewNote>> {
        let plays = self.plays?;
        let first = self.takes.iter().map(|take| take.start).min()?;
        let left = match self.into.and_then(|id| project.clip(id)) {
            Some(clip) if clip.looped != Loop::Off => clip.start,
            Some(clip) => clip.to_timeline(0),
            None if self.exact => self.start,
            None => project.bars().at(first).start,
        };
        let mut take = self
            .takes
            .into_iter()
            .take(plays + 1)
            .filter(|take| !take.alternative)
            .reduce(|before, take| take.over_with_range(&before, self.exact).0)?;
        for note in &mut take.notes {
            let end = (note.start + note.length).min(self.end);
            note.start = note.start.max(left);
            note.length = (end - note.start).max(1);
        }
        Some(take.notes)
    }

    fn write(
        self,
        editor: &mut Editor,
        shared: &BTreeSet<SourceId>,
        track: TrackId,
    ) -> Result<ClipId, EditError> {
        if self.into.is_some() {
            own_region_at(editor, shared, track, self.start)?;
        }
        let punch = self.exact.then_some((self.start, self.end));
        let id = editor.record_midi_takes_in(track, self.into, &self.takes, self.plays, punch)?;
        // A new region stops at the edge even if its source holds a longer note.
        let clip = editor.project().clip(id).filter(|_| self.into.is_none());
        if clip.is_some_and(|clip| clip.end() > self.end) {
            editor.trim_right(&[(id, self.end)])?;
        }
        Ok(id)
    }
}

/// Whether more than the late release of this key lies behind the edge.
fn goes_into(note: &NewNote, edge: Ticks) -> bool {
    let rest = note.start + note.length - edge;
    rest > EARLY.min(edge - note.start)
}

/// The part of a note that is not before this time.
fn from_there(note: NewNote, from: Ticks) -> NewNote {
    NewNote {
        start: from,
        length: note.start + note.length - from,
        ..note
    }
}

/// Merge keeps an attack at its played time if the grid would hide it.
fn inside(
    editor: &Editor,
    into: Option<ClipId>,
    end: Ticks,
    notes: &[RecordedNote],
) -> Vec<NewNote> {
    let edges = into
        .and_then(|id| editor.project().clip(id))
        .filter(|c| c.looped != Loop::Off || !c.is_open_ended)
        .map(|c| (c.start, c.end().max(end)));
    let is_lost = |note: &RecordedNote| {
        edges.is_some_and(|(left, right)| {
            note.snapped.start >= right || (note.snapped.start < left && note.played.start >= left)
        })
    };
    let notes = notes.iter().map(|note| match is_lost(note) {
        true => note.played,
        false => note.snapped,
    });
    notes.collect()
}

/// The same as [`region_at`]. It gets notes of its own if another track records into them.
fn own_region_at(
    editor: &mut Editor,
    shared: &BTreeSet<SourceId>,
    track: TrackId,
    tick: Ticks,
) -> Result<Option<ClipId>, EditError> {
    let into = region_at(editor, track, tick);
    if let Some(id) = into
        && editor
            .project()
            .clip(id)
            .is_some_and(|c| shared.contains(&c.source))
    {
        editor.make_independent(&[id])?;
    }
    Ok(into)
}

/// The region that takes what is recorded at `tick`: the one on top, if its notes
/// are mine and are what is heard of it.
fn region_at(editor: &Editor, track: TrackId, tick: Ticks) -> Option<ClipId> {
    region_in(editor, editor.project().placed_on(track), tick)
}

fn region_in(editor: &Editor, lane: &[Placed], tick: Ticks) -> Option<ClipId> {
    let clips = Placed::between(lane, tick, tick.saturating_add(1))
        .filter_map(|c| editor.project().clip(c.id))
        .filter(|clip| tick < clip.end() && can_take_notes(editor, clip));
    let top = clips.max_by_key(|clip| (clip.start, clip.id))?;
    Some(top.id)
}

fn can_take_notes(editor: &Editor, clip: &Clip) -> bool {
    !clip.muted
        && clip.pinned.is_none()
        && clip.sound_from == clip.track
        && editor.notes_locked_by(clip.source).is_none()
}

/// Where a region must not grow: a loop would repeat later, and notes that were cut
/// off at its end would be heard again before `end`.
fn seam(editor: &Editor, clip: ClipId, end: Ticks) -> Option<Ticks> {
    let project = editor.project();
    let clip = project.clip(clip)?;
    let hidden = clip.source_end..clip.to_source(end);
    let notes = project.notes(clip.source);
    let controls = project.controls(clip.source);
    let hides = notes.iter().any(|note| hidden.contains(&note.start))
        || controls
            .iter()
            .any(|control| hidden.contains(&control.tick));
    let is_longer = clip.looped != Loop::Off && clip.end() < end;
    (hides || is_longer).then_some(clip.end())
}

fn velocity_of(velocity: f32) -> u8 {
    (velocity * 127.0).round().clamp(1.0, 127.0) as u8
}

/// `None` for keys, and for messages such as "all notes off", which have numbers
/// of controllers but are none.
pub(crate) fn control_of(kind: NoteKind) -> Option<(ControlKind, f32)> {
    match kind {
        NoteKind::Control { controller, value } => {
            (controller < 120).then_some((ControlKind::Controller(controller), value))
        }
        NoteKind::PitchBend(value) => Some((ControlKind::PitchBend, value)),
        NoteKind::Pressure(value) => Some((ControlKind::Pressure, value)),
        NoteKind::On { .. } | NoteKind::Off | NoteKind::Parameter { .. } => None,
    }
}

#[cfg(test)]
mod tests;

//! Process MIDI effects during playback.

use super::{
    MAX_MIDI_FX, MidiChain, MidiEffect, MidiLight, MidiLightKind, MidiLights, MidiPage, Stage, arp,
    arpeggiator::TIED,
    chord,
    mapping::{Release, song_key},
    transpose,
};
use crate::{ControlKind, Performance, PlayNote, Ticks};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    hash::{DefaultHasher, Hash, Hasher},
};

// A chain of repeaters can request billions of echoes. If the event heap overflows,
// release everything, including any note whose matching release would have been lost.
// A repeater stops at less than half of it, because a Chord behind it makes up
// to seven notes of each echo later.
const CAPACITY: usize = 4096;
const NEVER: Ticks = Ticks::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MidiInput {
    /// Velocity zero releases it.
    Key {
        key: u8,
        velocity: u8,
    },
    /// A key that is down already, for a player that takes the place of another one. What it
    /// has set off there goes on.
    Again {
        key: u8,
        velocity: u8,
    },
    Sustain(bool),
    AllNotesOff,
    AllSoundOff,
    End,
}

// Keep the two mappings until the instrument, even when they share a
// pitch. A delayed Off needs the token and strike time of its own On.
pub(super) const PLAN: usize = 0;
pub(super) const LIVE: usize = 1;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Voice {
    pub output: u64,
    pub start: Ticks,
    /// Tells the release that belongs to this strike. That of an arpeggiator also holds, as the
    /// rest by 128, the key that it comes from.
    pub token: u64,
    /// The low bits of the tick at which it was struck, on a clock that jumps with the song.
    /// They tell how long ago that is. `start` stays, because it tells which numbers count.
    pub struck: u32,
    /// Index plus one of the next earlier strike, or zero.
    pub(super) older: u16,
    pub velocity: u8,
    /// The pitches and delays chosen at the strike, before any later settings edit.
    pub(super) release: Release,
    /// The key of the song for this strike in a Transposer, from [`song_key`].
    pub song: u8,
}

#[derive(Default)]
struct Overlaps {
    voices: Vec<Voice>,
    /// Free slots reuse the same link as the held strikes.
    free: u16,
    len: usize,
}

impl Overlaps {
    fn new() -> Self {
        Self {
            voices: Vec::with_capacity(CAPACITY),
            ..Self::default()
        }
    }

    fn clear(&mut self) {
        self.voices.clear();
        self.free = 0;
        self.len = 0;
    }

    fn push(&mut self, voice: Voice) -> Option<u16> {
        let index = if self.free != 0 {
            let index = self.free;
            let slot = &mut self.voices[usize::from(index) - 1];
            self.free = slot.older;
            *slot = voice;
            index
        } else {
            if self.voices.len() == CAPACITY {
                return None;
            }
            self.voices.push(voice);
            self.voices.len() as u16
        };
        self.len += 1;
        Some(index)
    }

    fn remove(&mut self, first: u16, token: Option<u64>) -> Option<(Voice, u16)> {
        let (mut previous, mut index) = (0, first);
        while index != 0 {
            let pos = usize::from(index) - 1;
            let voice = self.voices[pos];
            if token.is_none_or(|token| voice.token == token) {
                self.voices[pos] = Voice {
                    older: self.free,
                    ..Voice::default()
                };
                self.free = index;
                self.len -= 1;
                if previous == 0 {
                    return Some((voice, voice.older));
                }
                self.voices[usize::from(previous) - 1].older = voice.older;
                return Some((voice, first));
            }
            previous = index;
            index = voice.older;
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Edge {
    pub at: Ticks,
    pub stage: usize,
    /// How long ago it would have come, if its key is played again. The oldest first.
    pub age: Reverse<u32>,
    // Preserve keyboard order, even when a pad strikes and releases at once.
    pub sequence: u64,
    pub owner: usize,
    pub strike: bool,
    pub token: u64,
    pub key: u8,
    pub velocity: u8,
}

impl Edge {
    /// A release. What sends it gives it its number.
    pub fn new(at: Ticks, stage: usize, key: u8, owner: usize) -> Self {
        Self {
            at,
            stage,
            age: Reverse(0),
            sequence: 0,
            owner,
            strike: false,
            token: 0,
            key,
            velocity: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Keys {
    pressed: [u128; 2],
    pub pedal: [bool; 2],
    down: [[u128; MAX_MIDI_FX]; 2],
    /// When each arpeggiator has to look at its keys again.
    pub next: [Option<Ticks>; MAX_MIDI_FX],
    /// When the first key of its chord was struck, for both players together.
    pub began: [Ticks; MAX_MIDI_FX],
    /// The last line that it has struck, so that none is struck twice.
    pub played: [Ticks; MAX_MIDI_FX],
    /// How many lines it has struck since the chord began.
    pub count: [i64; MAX_MIDI_FX],
    pub serial: u64,
    /// Releases of echoes that are not among the waiting edges yet, because their key is
    /// still down.
    pub owed: usize,
    cursor: usize,
    prefix: u64,
}

/// Before every song. Far from the end of the numbers, because a jump adds to it.
const LONG_AGO: Ticks = Ticks::MIN / 4;

impl Default for Keys {
    fn default() -> Self {
        Self {
            pressed: [0; 2],
            pedal: [false; 2],
            down: [[0; MAX_MIDI_FX]; 2],
            next: [None; MAX_MIDI_FX],
            began: [LONG_AGO; MAX_MIDI_FX],
            played: [LONG_AGO; MAX_MIDI_FX],
            count: [0; MAX_MIDI_FX],
            serial: 0,
            owed: 0,
            cursor: 0,
            prefix: 0,
        }
    }
}

/// The keys that are down on the keyboard, a bit for each, and when they were struck, as in
/// [`Voice::struck`].
#[derive(Clone, Copy, Debug)]
struct Held {
    down: u128,
    struck: [u32; 128],
}

/// What a player that is replaced leaves to the next one: the held keys, and for its
/// arpeggiators `began`, `played` and `count` of the stages where the keyboard sounds, a bit
/// for each.
#[derive(Clone, Copy, Debug)]
struct Carried {
    keys: Keys,
    stages: u8,
    held: Held,
}

#[derive(Debug)]
struct Checkpoint {
    at: Ticks,
    keys: Keys,
    voices: Vec<(usize, Voice)>,
    overlaps: Vec<Voice>,
    pending: Vec<Reverse<Edge>>,
}

/// Immutable, built off the audio thread. Save sparse checkpoints by work
/// done, so jumping never has to replay the song from the beginning.
#[derive(Debug)]
pub struct MidiScore {
    chain: MidiChain,
    /// The last stage that receives strikes that have not come from an arpeggiator.
    hold_through: usize,
    input: Vec<(Ticks, MidiInput)>,
    checkpoints: Vec<Checkpoint>,
    prefixes: Vec<u64>,
}

// Checkpoints are derived entirely from these two inputs.
impl PartialEq for MidiScore {
    fn eq(&self, other: &Self) -> bool {
        self.chain == other.chain && self.input == other.input
    }
}

pub struct MidiPlayer {
    pub(super) keys: Keys,
    pub(super) voices: Vec<[Voice; 2]>,
    overlaps: [Overlaps; 2],
    pending: BinaryHeap<Reverse<Edge>>,
    overflow: bool,
    chase: Option<(Ticks, u128, bool)>,
    carried: Option<Carried>,
    /// The keyboard is played again at this tick, for a new chain. In these stages, that is no
    /// new chord.
    goes_on: Option<(Ticks, u8)>,
    /// Where to look for the age of these keys.
    held: Option<Held>,
    /// See [`stand`](Self::stand).
    pub(super) stands: Option<Ticks>,
    /// Why voices have gone or come without an edge, until the windows know it.
    unseen: Option<MidiLightKind>,
    // Scratch for moving just the keyboard across a discontinuity.
    saved_voices: Vec<[Voice; 2]>,
    saved_edges: BinaryHeap<Reverse<Edge>>,
}

impl MidiChain {
    pub fn has_arp(&self) -> bool {
        self.stages.iter().any(Stage::is_arp)
    }

    fn same_stages(&self, other: &Self) -> bool {
        self.stages
            .iter()
            .map(|stage| (stage.slot, stage.effect))
            .eq(other.stages.iter().map(|stage| (stage.slot, stage.effect)))
    }

    /// Keep gates and echoes for settings edits in the same rack and song context. What comes
    /// before them decides which notes are held, and a turn there is heard without a new key.
    /// A Note Repeater before an Arpeggiator may change all the same.
    pub fn keeps_timing_of(&self, other: &Self) -> bool {
        let place = |effect| self.stages.iter().position(|s| s.effect == effect);
        let timed = place(MidiEffect::Arpeggiator).or_else(|| place(MidiEffect::NoteRepeater));
        let same = |(a, b): (&Stage, &Stage)| a.effect == MidiEffect::NoteRepeater || a == b;
        self.same_stages(other)
            && timed.is_some_and(|i| self.stages[..i].iter().zip(&other.stages).all(same))
            && self.bars == other.bars
            && self.tempo == other.tempo
            // A turn of More Scales can start or stop reading the song's keys.
            && (self.keys == other.keys
                || !self.stages.iter().any(Stage::can_hear_key)
                || !other.stages.iter().any(Stage::can_hear_key))
    }

    /// Whether each strike makes all of its notes at once, and the same ones at any time.
    pub(crate) fn is_steady(&self) -> bool {
        self.stages.iter().all(|s| match s.effect {
            MidiEffect::Velocity => true,
            MidiEffect::Transposer => {
                s.curves.is_empty() && s.values[transpose::MORE] != transpose::SONG_KEY
            }
            MidiEffect::Chord => s.curves.is_empty() && s.values[chord::STRUM] == 0,
            _ => false,
        })
    }

    /// A region boundary ends pending echoes and latched notes. Adjacent
    /// slices of a single source should supply just their joint end.
    pub fn score(self, music: &Performance, ends: impl IntoIterator<Item = Ticks>) -> MidiScore {
        let mut score = self.events(music, ends);
        let mut player = MidiPlayer::default();
        let mut work = 0;
        while player.keys.cursor < score.input.len() {
            let at = player.next(&score, true);
            // As much work as the checkpoint is long. So all of them together stay in proportion
            // to the notes, however many echoes wait.
            if work >= 128 + player.waiting() + player.overlaps[PLAN].len {
                score.checkpoints.push(player.snapshot(at));
                work = 0;
            }
            work += player.process(&score, at, true, &[], None, &mut |_, _, _| {});
        }
        score
    }

    fn events(self, music: &Performance, ends: impl IntoIterator<Item = Ticks>) -> MidiScore {
        let mut input = Vec::new();
        for n in &music.notes {
            input.push((
                n.start,
                MidiInput::Key {
                    key: n.key,
                    velocity: n.velocity.clamp(1, 127),
                },
            ));
            input.push((
                n.end,
                MidiInput::Key {
                    key: n.key,
                    velocity: 0,
                },
            ));
        }
        for c in &music.controls {
            if c.kind == ControlKind::Controller(64) {
                input.push((c.tick, MidiInput::Sustain(c.amount >= 0.5)));
            }
        }
        input.extend(ends.into_iter().map(|t| (t, MidiInput::End)));
        input.sort_by_key(|&(at, event)| {
            (
                at,
                match event {
                    MidiInput::End => 0,
                    MidiInput::Key { velocity: 0, .. } => 1,
                    MidiInput::Sustain(_) => 2,
                    _ => 3,
                },
            )
        });
        // A future edit must leave the current mixed arpeggio alone. Save
        // the history at each input so the callback need not compare notes
        // back to the beginning of the region.
        let mut history = DefaultHasher::new();
        let prefixes = input
            .iter()
            .map(|event| {
                if event.1 == MidiInput::End {
                    history = DefaultHasher::new();
                    return 0;
                }
                event.hash(&mut history);
                history.finish()
            })
            .collect();
        MidiScore {
            hold_through: self
                .stages
                .iter()
                .position(Stage::is_arp)
                .unwrap_or(self.stages.len()),
            chain: self,
            prefixes,
            input,
            checkpoints: Vec::new(),
        }
    }

    /// Replace the notes in song time. Controller data stays in the source.
    pub fn process(self, music: &mut Performance, ends: impl IntoIterator<Item = Ticks>) {
        let score = self.events(music, ends);
        music.notes = score.notes();
        if score.has_arp() {
            // The pedal holds the input chord, not the individual steps.
            music
                .controls
                .retain(|c| c.kind != ControlKind::Controller(64));
        }
    }

    /// What it makes of these notes until this time.
    pub fn plays(self, notes: &[PlayNote], until: Ticks) -> Vec<PlayNote> {
        self.plays_on(MidiPage::default(), None, notes, until)
    }

    /// What it makes of the held keys on this page. With a chord, the first effect counts on
    /// from it if it is an arpeggiator, and the keys are already there as the page begins.
    pub fn plays_on(
        self,
        page: MidiPage,
        chord: Option<Ticks>,
        notes: &[PlayNote],
        until: Ticks,
    ) -> Vec<PlayNote> {
        let mut music = Performance::default();
        music.notes.extend_from_slice(notes);
        let mut player = MidiPlayer::default();
        if let Some(chord) = chord
            && self.stages.first().is_some_and(Stage::is_arp)
        {
            player.keys.began[0] = chord;
            player.keys.count[0] = page.number;
            player.goes_on = Some((page.from, 1));
            for note in &mut music.notes {
                note.start = page.from;
            }
        }
        let mut played = self.events(&music, [until]).notes_with(player);
        played.retain(|note| note.start < until);
        played
    }
}

#[cfg(test)]
impl MidiScore {
    /// The size of all checkpoints in bytes.
    pub(super) fn kept(&self) -> usize {
        let size = |c: &Checkpoint| {
            size_of::<Checkpoint>()
                + size_of_val(c.voices.as_slice())
                + size_of_val(c.overlaps.as_slice())
                + size_of_val(c.pending.as_slice())
        };
        self.checkpoints.iter().map(size).sum()
    }
}

impl MidiScore {
    pub fn has_arp(&self) -> bool {
        self.chain.has_arp()
    }
    pub fn latches(&self, at: Ticks) -> bool {
        self.chain
            .stages
            .iter()
            .any(|s| s.is_arp() && s.value(arp::LATCH, at) != 0)
    }
    pub fn chain(&self) -> &MidiChain {
        &self.chain
    }
    pub fn notes(&self) -> Vec<PlayNote> {
        self.notes_with(MidiPlayer::default())
    }

    fn notes_with(&self, mut player: MidiPlayer) -> Vec<PlayNote> {
        let mut notes: Vec<PlayNote> = Vec::new();
        let mut held = [None::<usize>; 128];
        let until = self.input.last().map_or(0, |(t, _)| t + 1);
        player.run(self, until, true, &[], |at, key, velocity| {
            let voice = &mut held[key as usize];
            if let Some(i) = voice.take() {
                notes[i].end = at;
            }
            if velocity != 0 {
                *voice = Some(notes.len());
                notes.push(PlayNote {
                    hold: Default::default(),
                    start: at,
                    end: until,
                    key,
                    velocity,
                });
            }
        });
        notes.retain(|n| n.end > n.start);
        notes.sort_unstable_by_key(|n| (n.start, n.key));
        notes
    }
}

impl Default for MidiPlayer {
    fn default() -> Self {
        Self {
            keys: Keys::default(),
            voices: vec![[Voice::default(); 2]; 128 * (MAX_MIDI_FX + 1)],
            overlaps: [Overlaps::new(), Overlaps::new()],
            pending: BinaryHeap::with_capacity(CAPACITY),
            overflow: false,
            chase: None,
            carried: None,
            goes_on: None,
            held: None,
            stands: None,
            unseen: Some(MidiLightKind::Clear),
            saved_voices: vec![[Voice::default(); 2]; 128 * (MAX_MIDI_FX + 1)],
            saved_edges: BinaryHeap::with_capacity(CAPACITY),
        }
    }
}

impl MidiPlayer {
    fn snapshot(&self, at: Ticks) -> Checkpoint {
        let plan = &self.overlaps[PLAN];
        let mut overlaps = Vec::with_capacity(plan.len);
        let voices = self
            .voices
            .iter()
            .map(|pair| pair[PLAN])
            .enumerate()
            .filter(|(_, v)| v.velocity != 0)
            .map(|(pos, mut voice)| {
                let mut next = voice.older;
                if next != 0 {
                    voice.older = overlaps.len() as u16 + 1;
                }
                while next != 0 {
                    let mut earlier = plan.voices[usize::from(next) - 1];
                    next = earlier.older;
                    if next != 0 {
                        earlier.older = overlaps.len() as u16 + 2;
                    }
                    overlaps.push(earlier);
                }
                (pos, voice)
            })
            .collect();
        Checkpoint {
            at,
            keys: self.keys,
            voices,
            overlaps,
            pending: self.pending.as_slice().to_vec(),
        }
    }
    pub fn reset(&mut self) {
        self.keys = Keys::default();
        self.voices.fill([Voice::default(); 2]);
        for overlaps in &mut self.overlaps {
            overlaps.clear();
        }
        self.pending.clear();
        self.overflow = false;
        self.chase = None;
        self.carried = None;
        self.goes_on = None;
        self.held = None;
        self.unseen = Some(MidiLightKind::Clear);
    }

    /// For a player that takes the place of `old` with another chain, on the same clock.
    /// Before the keys that are held are played to it, it has to know how old they are and how
    /// far their arpeggios have got. Otherwise each movement of a knob would begin a strum, the
    /// echoes and the last line again.
    pub fn carry_on(&mut self, new: &MidiScore, old: &Self, before: &MidiScore) {
        // Two chains can come before a block is played.
        let mut carried = old.carried.unwrap_or_else(|| {
            let stages = (0..before.chain.stages.len()).filter(|&i| old.holds(LIVE, i..i + 2));
            let struck = |key: usize| old.voices[key][LIVE];
            Carried {
                keys: old.keys,
                stages: stages.fold(0, |all, i| all | 1 << i),
                held: Held {
                    down: (0..128).fold(0, |all, key| {
                        all | u128::from(struck(key).velocity != 0) << key
                    }),
                    struck: std::array::from_fn(|key| struck(key).struck),
                },
            }
        });
        if !new.chain.same_stages(&before.chain) {
            carried.stages = 0;
        }
        self.carried = Some(carried);
    }

    /// Whether nothing sounds or is still to come before the next key.
    pub fn is_idle(&self) -> bool {
        // A bare grid check cannot strike without a voice.
        self.pending.is_empty() && self.voices.iter().flatten().all(|v| v.velocity == 0)
    }

    /// Where the song stands still, or `None` while it goes on. There, its key is still that of
    /// this place, although the clock runs on for the keyboard.
    pub fn stand(&mut self, place: Option<Ticks>) {
        self.stands = place;
    }

    /// The song clock has jumped, so [`carry_on`](Self::carry_on) means nothing any more.
    pub fn begin_anew(&mut self) {
        self.carried = None;
    }

    /// Whether this player has a note in one of these stages.
    fn holds(&self, owner: usize, stages: std::ops::Range<usize>) -> bool {
        let voices = &self.voices[stages.start * 128..stages.end * 128];
        voices.iter().any(|v| v[owner].velocity != 0)
    }

    pub(super) fn sounds(&self, stage: usize) -> bool {
        self.holds(PLAN, stage..stage + 1) || self.holds(LIVE, stage..stage + 1)
    }

    /// Restore everything immediately before this tick, including the
    /// original velocity and strike time of keys held by a pedal.
    pub fn seek(&mut self, score: &MidiScore, from: Ticks) {
        self.reset();
        let n = score.checkpoints.partition_point(|c| c.at <= from);
        if let Some(c) = score.checkpoints[..n].last() {
            self.keys = c.keys;
            for &(i, v) in &c.voices {
                self.voices[i][PLAN] = v;
            }
            let plan = &mut self.overlaps[PLAN];
            plan.voices.extend_from_slice(&c.overlaps);
            plan.len = c.overlaps.len();
            for &edge in &c.pending {
                self.pending.push(edge);
            }
        }
        self.run(score, from, true, &[], |_, _, _| {});
        self.chase = Some((from, 0, false));
    }

    /// Move the song clock. With the same chain, carry live voices and
    /// delays across the jump, including the original mapping of each Off.
    /// With a new chain the caller supplies the held keys as fresh input.
    pub fn position(
        &mut self,
        score: &MidiScore,
        from: Ticks,
        playing: bool,
        previous: Option<Ticks>,
        sounding: u128,
    ) {
        self.reposition(score, from, playing, previous, sounding, MAX_MIDI_FX + 1);
    }

    fn reposition(
        &mut self,
        score: &MidiScore,
        from: Ticks,
        playing: bool,
        previous: Option<Ticks>,
        sounding: u128,
        keep_from: usize,
    ) {
        let old = self.keys;
        let carried = self.carried.take();
        // Seeking reconstructs only the arrangement, so the keyboard can keep its pool.
        let live = previous.map(|until| {
            std::mem::swap(&mut self.voices, &mut self.saved_voices);
            std::mem::swap(&mut self.pending, &mut self.saved_edges);
            (until, std::mem::take(&mut self.overlaps[LIVE]))
        });
        if playing {
            self.seek(score, from);
        } else {
            self.reset();
        }
        if let Some((until, mut overlaps)) = live {
            self.keys.pressed[LIVE] = old.pressed[LIVE];
            self.keys.pedal[LIVE] = old.pedal[LIVE];
            self.keys.down[LIVE] = old.down[LIVE];
            self.keys.serial = self.keys.serial.max(old.serial);
            if keep_from <= MAX_MIDI_FX {
                self.pending.retain(|e| e.0.stage < keep_from);
                self.voices[keep_from * 128..]
                    .copy_from_slice(&self.saved_voices[keep_from * 128..]);
                self.keys.down[PLAN][keep_from..].copy_from_slice(&old.down[PLAN][keep_from..]);
                self.keys.next[keep_from..].copy_from_slice(&old.next[keep_from..]);
                self.keys.began[keep_from..].copy_from_slice(&old.began[keep_from..]);
                self.keys.played[keep_from..].copy_from_slice(&old.played[keep_from..]);
                self.keys.count[keep_from..].copy_from_slice(&old.count[keep_from..]);
            }
            let jump = |pos: usize, v: &mut Voice| {
                // Keep strike order across a loop where the two players share a pitch.
                let stage = pos / 128;
                let arp = old.next.get(stage).is_some_and(Option::is_some);
                if arp || stage == score.chain.stages.len() {
                    v.start = from - (until - v.start);
                }
                v.struck = v.struck.wrapping_add((from - until) as u32);
            };
            for (pos, pair) in self.saved_voices[..keep_from * 128].iter().enumerate() {
                let mut v = pair[LIVE];
                if v.velocity == 0 {
                    continue;
                }
                jump(pos, &mut v);
                let mut next = v.older;
                while next != 0 {
                    let earlier = &mut overlaps.voices[usize::from(next) - 1];
                    jump(pos, earlier);
                    next = earlier.older;
                }
                self.voices[pos][LIVE] = v;
            }
            self.overlaps[LIVE] = overlaps;
            for i in 0..keep_from.min(score.chain.stages.len()) {
                // Also if only a note sounds that is tied over the next lines.
                if old.next[i].is_none() || !self.holds(LIVE, i..i + 2) {
                    continue;
                }
                // The region leads if it holds a key, too. Otherwise the arpeggio of the
                // keyboard has gone on over the jump.
                if !self.holds(PLAN, i..i + 1) {
                    self.keys.began[i] = from - (until - old.began[i]);
                    self.keys.played[i] = from - (until - old.played[i]);
                    self.keys.count[i] = old.count[i];
                    self.keys.next[i] = None;
                }
                if self.keys.next[i].is_none() {
                    self.keys.next[i] = Some(self.strike(&score.chain, i, from));
                }
            }
            for Reverse(mut edge) in self.saved_edges.drain() {
                if edge.owner == LIVE || edge.stage >= keep_from {
                    if self.pending.len() == CAPACITY {
                        self.overflow = true;
                        break;
                    }
                    edge.at = from + (edge.at - until).max(0);
                    self.pending.push(Reverse(edge));
                }
            }
        }
        if let Some(carried) = carried.filter(|_| previous.is_none()) {
            let Carried { keys, stages, held } = carried;
            let mut goes_on = 0;
            for i in 0..score.chain.stages.len() {
                if stages & (1 << i) != 0 && !self.holds(PLAN, i..i + 1) {
                    self.keys.began[i] = keys.began[i];
                    self.keys.played[i] = keys.played[i];
                    self.keys.count[i] = keys.count[i];
                    goes_on |= 1 << i;
                }
            }
            self.goes_on = Some((from, goes_on));
            self.held = Some(held);
        }
        self.count_owed();
        self.chase = Some((from, sounding, previous.is_none()));
    }

    /// Anew, after voices have gone or come.
    fn count_owed(&mut self) {
        let voices = self.voices.iter().flatten().filter(|v| v.velocity != 0);
        self.keys.owed = voices
            .chain(self.overlaps.iter().flat_map(|overlaps| &overlaps.voices))
            .map(|v| v.release.owed())
            .sum();
    }

    pub(super) fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// Continue with an edited score on the same clock and a compatible chain.
    /// Only chase if the region input before this block actually changed.
    pub fn follow(&mut self, score: &MidiScore, from: Ticks, sounding: u128) {
        let cursor = score.input.partition_point(|e| e.0 < from);
        let prefix = cursor.checked_sub(1).map_or(0, |i| score.prefixes[i]);
        if self.keys.prefix == prefix {
            self.keys.cursor = cursor;
            return;
        }
        // The score alone cannot reconstruct which step the combined chord played. Keep
        // the first arpeggiator's output and later stages. Overlaps end at its input.
        let i = score.hold_through;
        let keep_from = if i < score.chain.stages.len()
            && self.voices[i * 128..].iter().any(|v| v[LIVE].velocity != 0)
        {
            i + 1
        } else {
            MAX_MIDI_FX + 1
        };
        self.reposition(score, from, true, Some(from), sounding, keep_from);
    }

    /// Move the next grid check after a settings edit. Already queued edges keep their times.
    pub fn retime(&mut self, score: &MidiScore, from: Ticks) {
        for i in 0..score.chain.stages.len() {
            if self.keys.next[i].is_some() {
                self.keys.next[i] = Some(self.strike(&score.chain, i, from));
            }
        }
    }

    pub fn plan_keys(&self) -> impl Iterator<Item = (u8, Ticks)> + '_ {
        (0..128u8)
            .filter(|key| self.keys.pressed[PLAN] & (1 << key) != 0)
            .map(|key| (key, self.voices[key as usize][PLAN].start))
    }

    pub fn live_output(&self, score: &MidiScore) -> u128 {
        let base = score.chain.stages.len() * 128;
        let mut keys = 0;
        for (key, v) in self.voices[base..base + 128].iter().enumerate() {
            if v[LIVE].velocity != 0 {
                keys |= 1 << key;
            }
        }
        keys
    }

    fn sounding(&self, score: &MidiScore, mut emit: impl FnMut(u8, u8)) {
        let base = score.chain.stages.len() * 128;
        for (key, v) in self.voices[base..base + 128].iter().enumerate() {
            let voice = latest(v);
            if voice.velocity != 0 {
                emit(key as u8, voice.velocity);
            }
        }
    }

    fn next(&self, score: &MidiScore, playing: bool) -> Ticks {
        let input = if playing {
            score.input.get(self.keys.cursor).map_or(NEVER, |e| e.0)
        } else {
            NEVER
        };
        let pending = self.pending.peek().map_or(NEVER, |e| e.0.at);
        self.keys
            .next
            .iter()
            .flatten()
            .copied()
            .fold(input.min(pending), Ticks::min)
    }

    /// Half-open windows. Keyboard events are sorted by song tick. No
    /// allocation, including when a loop wraps or the pedal goes up.
    pub fn run(
        &mut self,
        score: &MidiScore,
        until: Ticks,
        playing: bool,
        live: &[(Ticks, MidiInput)],
        emit: impl FnMut(Ticks, u8, u8),
    ) {
        self.run_lit(score, until, playing, live, None, emit);
    }

    /// The same, and shows the windows what happens.
    pub fn run_lit(
        &mut self,
        score: &MidiScore,
        until: Ticks,
        playing: bool,
        mut live: &[(Ticks, MidiInput)],
        lights: Option<&MidiLights>,
        mut emit: impl FnMut(Ticks, u8, u8),
    ) {
        if self.unseen.is_some() && lights.is_some() {
            let first = live.first().map_or(until, |e| e.0.min(until));
            let first = first.min(self.next(score, playing));
            self.show_all(score, self.chase.map_or(first, |c| c.0), lights);
        }
        // Include releases due exactly at the seek point before chasing.
        // Otherwise a jump to the end of a gate would strike it again.
        if let Some((from, held, replay)) = self.chase.filter(|(t, ..)| *t < until) {
            self.chase = None;
            let count = live.partition_point(|e| e.0 <= from);
            let mut attacks = [0; 128];
            if self.next(score, playing) == from || count != 0 || self.overflow {
                self.process(
                    score,
                    from,
                    playing,
                    &live[..count],
                    lights,
                    &mut |_, k, v| {
                        if v != 0 {
                            attacks[k as usize] = v;
                        }
                    },
                );
                live = &live[count..];
            }
            self.held = None;
            let mut gone = held;
            let base = score.chain.stages.len() * 128;
            self.sounding(score, |k, _| {
                // A scheduled attack exactly at the boundary still plays.
                // Replaying the keyboard into a new chain is a chase.
                if attacks[k as usize] == 0
                    || (replay && self.voices[base + k as usize][LIVE].velocity != 0)
                {
                    gone &= !(1 << k);
                }
                attacks[k as usize] = 0;
            });
            let continuing = held & !gone;
            while gone != 0 {
                emit(from, gone.trailing_zeros() as u8, 0);
                gone &= gone - 1;
            }
            self.sounding(score, |k, v| {
                if continuing & (1 << k) == 0 {
                    emit(from, k, v);
                }
            });
            for (key, velocity) in attacks.into_iter().enumerate() {
                if velocity != 0 {
                    emit(from, key as u8, velocity);
                    emit(from, key as u8, 0);
                }
            }
        }
        loop {
            let tick = self
                .next(score, playing)
                .min(live.first().map_or(NEVER, |e| e.0));
            if tick >= until {
                return;
            }
            let count = live.partition_point(|e| e.0 <= tick);
            self.process(score, tick, playing, &live[..count], lights, &mut emit);
            live = &live[count..];
        }
    }

    /// After a jump and the like.
    fn show_all(&mut self, score: &MidiScore, tick: Ticks, lights: Option<&MidiLights>) {
        let Some((lights, kind)) = lights.and_then(|lights| Some((lights, self.unseen.take()?)))
        else {
            return;
        };
        lights.show(MidiLight {
            tick,
            passed: 0,
            kind,
        });
        for (passed, stage) in score.chain.stages.iter().enumerate() {
            if stage.is_arp() && self.sounds(passed) {
                lights.show(MidiLight {
                    tick: self.keys.began[passed],
                    passed,
                    kind: MidiLightKind::Begins,
                });
            }
        }
        let voices = &self.voices[..(score.chain.stages.len() + 1) * 128];
        for (i, pair) in voices.iter().enumerate() {
            let voice = latest(pair);
            let (key, velocity) = ((i % 128) as u8, voice.velocity);
            if velocity != 0 {
                lights.show(MidiLight {
                    // A loop can have gone back to before its beginning.
                    tick: voice.start.min(tick),
                    passed: i / 128,
                    kind: MidiLightKind::Again { key, velocity },
                });
            }
        }
    }

    fn process(
        &mut self,
        score: &MidiScore,
        at: Ticks,
        playing: bool,
        live: &[(Ticks, MidiInput)],
        lights: Option<&MidiLights>,
        emit: &mut impl FnMut(Ticks, u8, u8),
    ) -> usize {
        // Resolve fan-out before it reaches an instrument. In particular,
        // a one-shot drum cannot take back a strike after hearing its Off.
        let mut attacks = [0u8; 128];
        let mut touched = 0u128;
        let mut release = 0u128;
        let mut collect = |_: Ticks, key: u8, velocity: u8| {
            let bit = 1u128 << key;
            if velocity != 0 {
                attacks[key as usize] = velocity;
            } else if touched & bit == 0 {
                release |= bit;
            }
            touched |= bit;
        };
        let show = |tick, passed, kind| {
            if let Some(lights) = lights {
                lights.show(MidiLight { tick, passed, kind });
            }
        };
        let mut work = 1;
        if playing {
            while let Some(&(time, event)) = score.input.get(self.keys.cursor) {
                if time != at {
                    break;
                }
                self.keys.prefix = score.prefixes[self.keys.cursor];
                self.keys.cursor += 1;
                self.input(score, at, event, PLAN, &mut collect);
                work += 1;
            }
        }
        for &(_, event) in live {
            self.input(score, at, event, LIVE, &mut collect);
        }
        for index in 0..=score.chain.stages.len() {
            while self
                .pending
                .peek()
                .is_some_and(|e| e.0.at == at && e.0.stage == index)
                && !self.overflow
            {
                if let Some(Reverse(edge)) = self.pending.pop() {
                    if self.edge(score, edge, &show, &mut collect) {
                        let (key, velocity) = (edge.key, edge.velocity);
                        let pair = &self.voices[index * 128 + usize::from(key)];
                        if velocity != 0 || pair[1 - edge.owner].velocity == 0 {
                            let is_again = velocity != 0 && edge.age.0 != 0;
                            let kind = if is_again {
                                MidiLightKind::Again { key, velocity }
                            } else {
                                MidiLightKind::Note { key, velocity }
                            };
                            show(at, index, kind);
                        }
                    }
                    work += 1;
                    if work > CAPACITY * 4 {
                        self.overflow = true;
                    }
                }
            }
            if self.keys.next.get(index) == Some(&Some(at))
                && let Some(step) = self.step(&score.chain, index, at)
            {
                show(at, index, MidiLightKind::Step(step));
            }
        }
        if self.overflow {
            self.release(score, at, &mut collect);
        }
        self.show_all(score, at, lights);
        let base = score.chain.stages.len() * 128;
        while touched != 0 {
            let key = touched.trailing_zeros() as u8;
            touched &= touched - 1;
            if release & (1 << key) != 0 {
                emit(at, key, 0);
            }
            let velocity = attacks[key as usize];
            if velocity != 0 {
                emit(at, key, velocity);
                // A live pad can send both edges on the same tick.
                if latest(&self.voices[base + key as usize]).velocity == 0 {
                    emit(at, key, 0);
                }
            }
        }
        work
    }

    fn release(&mut self, score: &MidiScore, at: Ticks, emit: &mut impl FnMut(Ticks, u8, u8)) {
        self.sounding(score, |key, _| emit(at, key, 0));
        let Keys {
            cursor,
            played,
            prefix,
            ..
        } = self.keys;
        self.reset();
        self.keys.cursor = cursor;
        self.keys.played = played;
        self.keys.prefix = prefix;
    }

    fn input(
        &mut self,
        score: &MidiScore,
        at: Ticks,
        event: MidiInput,
        owner: usize,
        emit: &mut impl FnMut(Ticks, u8, u8),
    ) {
        match event {
            MidiInput::End => {
                // Region boundaries retire only the arrangement. An echo
                // or a latched key may outlive the physical key press.
                self.keys.pressed[PLAN] = 0;
                self.keys.pedal[PLAN] = false;
                self.keys.down[PLAN].fill(0);
                self.pending.retain(|e| e.0.owner == LIVE);
                self.overlaps[PLAN].clear();
                let base = score.chain.stages.len() * 128;
                for (pos, pair) in self.voices[..base + 128].iter_mut().enumerate() {
                    if pos >= base && pair[PLAN].velocity != 0 && pair[LIVE].velocity == 0 {
                        emit(at, (pos - base) as u8, 0);
                    }
                    pair[PLAN] = Voice::default();
                }
                self.unseen.get_or_insert(MidiLightKind::RegionEnd);
                self.count_owed();
                for i in 0..score.chain.stages.len() {
                    if !self.holds(LIVE, i..i + 2) {
                        self.keys.next[i] = None;
                    }
                }
            }
            MidiInput::AllSoundOff => self.release(score, at, emit),
            MidiInput::AllNotesOff => {
                let mut lift = std::mem::take(&mut self.keys.pressed[owner]);
                while lift != 0 {
                    let key = lift.trailing_zeros() as u8;
                    self.schedule(at, 0, key, 0, 0, owner);
                    lift &= lift - 1;
                }
            }
            MidiInput::Sustain(on) => {
                self.keys.pedal[owner] = on;
                if !on {
                    for (i, s) in score.chain.stages.iter().enumerate() {
                        if s.is_arp() && s.value(arp::LATCH, at) == 0 {
                            self.lift(i, owner);
                        }
                    }
                }
            }
            MidiInput::Key { key, velocity } | MidiInput::Again { key, velocity } if key < 128 => {
                let bit = 1u128 << key;
                let held = self.held.filter(|held| {
                    matches!(event, MidiInput::Again { .. }) && held.down & bit != 0
                });
                let struck = held.map_or(at as u32, |held| held.struck[usize::from(key)]);
                if velocity == 0 {
                    self.keys.pressed[owner] &= !bit;
                } else {
                    self.keys.pressed[owner] |= bit;
                }
                self.push(Edge {
                    age: Reverse((at as u32).wrapping_sub(struck)),
                    velocity: velocity.min(127),
                    ..Edge::new(at, 0, key, owner)
                });
            }
            _ => {}
        }
    }

    pub(super) fn schedule(
        &mut self,
        at: Ticks,
        stage: usize,
        key: u8,
        velocity: u8,
        token: u64,
        owner: usize,
    ) {
        self.push(Edge {
            velocity,
            token,
            ..Edge::new(at, stage, key, owner)
        });
    }

    pub(super) fn push(&mut self, edge: Edge) {
        if self.pending.len() == CAPACITY {
            self.overflow = true;
            return;
        }
        self.keys.serial += 1;
        self.pending.push(Reverse(Edge {
            sequence: self.keys.serial,
            strike: edge.velocity != 0,
            ..edge
        }));
    }

    pub(super) fn lift(&mut self, i: usize, owner: usize) {
        for (key, pair) in self.voices[128 * i..128 * (i + 1)].iter_mut().enumerate() {
            if self.keys.down[owner][i] & (1 << key) == 0 {
                pair[owner].velocity = 0;
            }
        }
    }

    /// Whether it means anything: a release can belong to a strike that is gone.
    fn edge(
        &mut self,
        score: &MidiScore,
        e: Edge,
        show: &impl Fn(Ticks, usize, MidiLightKind),
        emit: &mut impl FnMut(Ticks, u8, u8),
    ) -> bool {
        let i = e.stage;
        let pos = i * 128 + e.key as usize;
        let old = self.voices[pos][e.owner];
        if !e.strike {
            if old.older != 0 {
                self.release_overlap(&score.chain, e, pos, old);
                return false;
            }
            if old.velocity == 0 || old.token != e.token {
                return false;
            }
        }
        let s = score.chain.stages.get(i);
        let arp = s.is_some_and(Stage::is_arp);
        let start = e.at - Ticks::from(e.age.0);
        let mut voice = Voice {
            output: e.sequence,
            start,
            struck: start as u32,
            velocity: e.velocity,
            token: e.token,
            older: 0,
            release: Release::default(),
            song: 0,
        };
        let keep = e.strike
            && old.velocity != 0
            && i != 0
            && i <= score.hold_through
            && (!arp || self.keys.down[e.owner][i] & (1 << e.key) != 0);
        if keep {
            let Some(older) = self.overlaps[e.owner].push(old) else {
                // This strike cannot be tracked. The strikes already held still have releases.
                return false;
            };
            voice.older = older;
        }
        if arp {
            let bit = 1u128 << e.key;
            if e.strike {
                // A new chord replaces just this player's latch.
                if self.keys.down[e.owner][i] == 0 && !self.keys.pedal[e.owner] {
                    self.lift(i, e.owner);
                }
                let is_free = self.keys.down.iter().all(|down| down[i] == 0);
                let goes_on = self
                    .goes_on
                    .is_some_and(|(at, stages)| at == e.at && stages & (1 << i) != 0);
                let begins = is_free && !goes_on && !self.sounds(i);
                if begins {
                    self.keys.began[i] = e.at;
                    self.keys.count[i] = 0;
                }
                // After a chain change the carried keys can come in behind its Clear.
                if begins || (goes_on && !self.sounds(i)) {
                    show(self.keys.began[i], i, MidiLightKind::Begins);
                }
                self.keys.down[e.owner][i] |= bit;
                if begins || self.keys.next[i].is_none() {
                    self.keys.next[i] = Some(self.strike(&score.chain, i, e.at));
                }
            } else if let Some(strike) = self.waits(&score.chain, i, e.at) {
                // It has been struck, so it is heard. Its strike gets a number of its own, or
                // this would end also another one with the same key.
                self.keys.serial += 1;
                let token = (self.keys.serial * 128 + old.token % 128) | (old.token & TIED);
                self.voices[pos][e.owner].token = token;
                self.schedule(strike + 1, i, e.key, 0, token, e.owner);
                return false;
            } else {
                self.keys.down[e.owner][i] &= !bit;
                if self.keys.pedal[e.owner] || s.is_some_and(|s| s.value(arp::LATCH, e.at) != 0) {
                    return true;
                }
            }
        } else if let Some(s) = s {
            if old.velocity != 0 && !keep {
                self.unmap(e, old);
            }
            if e.strike {
                self.keys.serial += 1;
                voice.output = self.keys.serial;
                if s.can_hear_key() {
                    voice.song = song_key(score.chain.keys.at(self.stands.unwrap_or(start)));
                }
                voice.release = self.map(&score.chain, e, voice);
            }
        } else if e.age.0 == 0 {
            let other = self.voices[pos][1 - e.owner].velocity != 0;
            // Retrigger a sounding pitch once. Release it only when the
            // last owner lets go.
            if (old.velocity != 0 && !other) || (e.strike && other) {
                emit(e.at, e.key, 0);
            }
            if e.strike {
                emit(e.at, e.key, e.velocity);
            }
        }
        // What has come before sounds already, or it begins with the other notes of the chase.
        self.voices[pos][e.owner] = voice;
        true
    }

    fn release_overlap(&mut self, chain: &MidiChain, e: Edge, pos: usize, old: Voice) {
        let newest = old.token == e.token;
        let token = (!newest).then_some(e.token);
        let Some((earlier, older)) = self.overlaps[e.owner].remove(old.older, token) else {
            return;
        };
        let head = &mut self.voices[pos][e.owner];
        head.older = older;
        if newest {
            if e.stage == chain.stages.len() {
                // A chase must hear the last attack's velocity until the pitch ends.
                head.token = earlier.token;
            } else {
                *head = Voice { older, ..earlier };
            }
        }
        if chain.stages.get(e.stage).is_some_and(|s| !s.is_arp()) {
            self.unmap(e, if newest { old } else { earlier });
        }
    }
}

// Both owners contribute one pitch, with the last strike's velocity.
pub(super) fn latest(pair: &[Voice; 2]) -> Voice {
    let [plan, live] = *pair;
    if live.velocity != 0
        && (plan.velocity == 0 || (live.start, live.output) >= (plan.start, plan.output))
    {
        live
    } else {
        plan
    }
}

use super::{MAX_MIDI_FX, MidiChain, MidiEffect, STEPS, Stage, chord_start};
use crate::{ControlKind, Performance, PlayNote, TICKS_PER_SHOWN_TICK, Ticks};
use std::{cmp::Reverse, collections::BinaryHeap};

// A chain of repeaters can request billions of echoes. On overflow release
// everything, including any note whose matching release would have been lost.
const CAPACITY: usize = 2048;
const NEVER: Ticks = Ticks::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiInput {
    Key { key: u8, velocity: u8 }, // zero releases
    Sustain(bool),
    AllNotesOff,
    AllSoundOff,
    End,
}

// Keep the input key through transposition and fan-out. A live strike
// can be held solely by the score after the musician lifts that key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Origin {
    key: u8,
    live: bool,
}

impl Keys {
    fn keeps(&self, origin: Origin) -> bool {
        origin.live && self.plan & !self.live & (1 << origin.key) == 0
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    origin: Origin,
    output: u64,
    start: Ticks,
    token: u64,
    velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Edge {
    at: Ticks,
    stage: usize,
    // Preserve keyboard order, even when a pad strikes and releases at once.
    sequence: u64,
    origin: Origin,
    strike: bool,
    token: u64,
    key: u8,
    velocity: u8,
}

#[derive(Clone, Copy, Debug, Default)]
struct Keys {
    plan: u128,
    live: u128,
    pedal: [bool; 2],
    down: [u128; MAX_MIDI_FX],
    next: [Option<Ticks>; MAX_MIDI_FX],
    serial: u64,
    cursor: usize,
}

#[derive(Debug)]
struct Checkpoint {
    at: Ticks,
    keys: Keys,
    voices: Vec<(usize, Voice)>,
    pending: Vec<Reverse<Edge>>,
}

/// Immutable, built off the audio thread. Save sparse checkpoints by work
/// done, so jumping never has to replay the song from the beginning.
#[derive(Debug)]
pub struct MidiScore {
    chain: MidiChain,
    input: Vec<(Ticks, MidiInput)>,
    checkpoints: Vec<Checkpoint>,
}

// Checkpoints are derived entirely from these two inputs.
impl PartialEq for MidiScore {
    fn eq(&self, other: &Self) -> bool {
        self.chain == other.chain && self.input == other.input
    }
}

pub struct MidiPlayer {
    keys: Keys,
    voices: Vec<Voice>,
    pending: BinaryHeap<Reverse<Edge>>,
    overflow: bool,
    chase: Option<(Ticks, u128)>,
    // Scratch for moving just the keyboard across a discontinuity.
    saved_voices: Vec<Voice>,
    saved_edges: BinaryHeap<Reverse<Edge>>,
}

impl MidiChain {
    pub fn has_arp(&self) -> bool {
        self.stages
            .iter()
            .any(|s| s.effect == MidiEffect::Arpeggiator)
    }

    /// A region boundary ends pending echoes and latched notes. Adjacent
    /// slices of a single source should supply just their joint end.
    pub fn score(self, music: &Performance, ends: impl IntoIterator<Item = Ticks>) -> MidiScore {
        let mut score = self.events(music, ends);
        let mut player = MidiPlayer::default();
        let mut work = 0;
        while player.keys.cursor < score.input.len() {
            let at = player.next(&score, true);
            if work >= 128 {
                score.checkpoints.push(player.snapshot(at));
                work = 0;
            }
            work += player.process(&score, at, true, &[], &mut |_, _, _| {});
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
        MidiScore {
            chain: self,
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
}

impl MidiScore {
    pub fn has_arp(&self) -> bool {
        self.chain.has_arp()
    }
    pub fn latches(&self, at: Ticks) -> bool {
        self.chain
            .stages
            .iter()
            .any(|s| s.effect == MidiEffect::Arpeggiator && s.value(5, at) != 0)
    }
    pub fn chain(&self) -> &MidiChain {
        &self.chain
    }
    pub fn notes(&self) -> Vec<PlayNote> {
        let mut notes: Vec<PlayNote> = Vec::new();
        let mut held = [None::<usize>; 128];
        let mut player = MidiPlayer::default();
        let until = self.input.last().map_or(0, |(t, _)| t + 1);
        player.run(self, until, true, &[], |at, key, velocity| {
            let voice = &mut held[key as usize];
            if let Some(i) = voice.take() {
                notes[i].end = at;
            }
            if velocity != 0 {
                *voice = Some(notes.len());
                notes.push(PlayNote {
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
            voices: vec![Voice::default(); 128 * (MAX_MIDI_FX + 1)],
            pending: BinaryHeap::with_capacity(CAPACITY),
            overflow: false,
            chase: None,
            saved_voices: vec![Voice::default(); 128 * (MAX_MIDI_FX + 1)],
            saved_edges: BinaryHeap::with_capacity(CAPACITY),
        }
    }
}

impl MidiPlayer {
    fn snapshot(&self, at: Ticks) -> Checkpoint {
        Checkpoint {
            at,
            keys: self.keys,
            voices: self
                .voices
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, v)| v.velocity != 0)
                .collect(),
            pending: self.pending.as_slice().to_vec(),
        }
    }
    pub fn reset(&mut self) {
        self.keys = Keys::default();
        self.voices.fill(Voice::default());
        self.pending.clear();
        self.overflow = false;
        self.chase = None;
    }
    /// Restore everything immediately before this tick, including the
    /// original velocity and strike time of keys held by a pedal.
    pub fn seek(&mut self, score: &MidiScore, from: Ticks) {
        self.reset();
        let n = score.checkpoints.partition_point(|c| c.at <= from);
        if let Some(c) = score.checkpoints[..n].last() {
            self.keys = c.keys;
            for &(i, v) in &c.voices {
                self.voices[i] = v;
            }
            for &edge in &c.pending {
                self.pending.push(edge);
            }
        }
        self.run(score, from, true, &[], |_, _, _| {});
        self.chase = Some((from, 0));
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
        let old = self.keys;
        if previous.is_some() {
            std::mem::swap(&mut self.voices, &mut self.saved_voices);
            std::mem::swap(&mut self.pending, &mut self.saved_edges);
        }
        if playing {
            self.seek(score, from);
        } else {
            self.reset();
        }
        if let Some(until) = previous {
            self.keys.live = old.live;
            self.keys.pedal[1] = old.pedal[1];
            self.keys.serial = self.keys.serial.max(old.serial);
            for (pos, v) in self.saved_voices.iter().enumerate() {
                if !old.keeps(v.origin) || v.velocity == 0 {
                    continue;
                }
                self.voices[pos] = *v;
                let stage = pos / 128;
                if old.next.get(stage).is_some_and(Option::is_some) {
                    let bit = 1u128 << (pos % 128);
                    self.keys.down[stage] |= old.down[stage] & bit;
                    self.keys.next[stage] = Some(score.chain.grid(stage, from).0);
                }
            }
            for Reverse(mut edge) in self.saved_edges.drain() {
                if old.keeps(edge.origin) {
                    if self.pending.len() == CAPACITY {
                        self.overflow = true;
                        break;
                    }
                    edge.at = from + (edge.at - until).max(0);
                    self.pending.push(Reverse(edge));
                }
            }
        }
        self.chase = Some((from, sounding));
    }

    pub fn plan_keys(&self) -> impl Iterator<Item = (u8, Ticks)> + '_ {
        (0..128u8)
            .filter(|key| self.keys.plan & (1 << key) != 0)
            .map(|key| (key, self.voices[key as usize].start))
    }

    pub fn live_output(&self, score: &MidiScore) -> u128 {
        let base = score.chain.stages.len() * 128;
        let mut keys = 0;
        for (key, v) in self.voices[base..base + 128].iter().enumerate() {
            if self.keys.keeps(v.origin) && v.velocity != 0 {
                keys |= 1 << key;
            }
        }
        keys
    }

    fn sounding(&self, score: &MidiScore, mut emit: impl FnMut(u8, u8)) {
        let base = score.chain.stages.len() * 128;
        for (key, v) in self.voices[base..base + 128].iter().enumerate() {
            if v.velocity != 0 {
                emit(key as u8, v.velocity);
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
        mut live: &[(Ticks, MidiInput)],
        mut emit: impl FnMut(Ticks, u8, u8),
    ) {
        // Include releases due exactly at the seek point before chasing.
        // Otherwise a jump to the end of a gate would strike it again.
        if let Some((from, held)) = self.chase.filter(|(t, _)| *t < until) {
            self.chase = None;
            let count = live.partition_point(|e| e.0 <= from);
            let mut attacks = [0; 128];
            if self.next(score, playing) == from || count != 0 || self.overflow {
                self.process(score, from, playing, &live[..count], &mut |_, k, v| {
                    if v != 0 {
                        attacks[k as usize] = v;
                    }
                });
                live = &live[count..];
            }
            let mut gone = held;
            let base = score.chain.stages.len() * 128;
            self.sounding(score, |k, _| {
                // A scheduled attack exactly at the boundary still plays.
                // Replaying the keyboard into a new chain is a chase.
                if attacks[k as usize] == 0 || self.voices[base + k as usize].origin.live {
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
            self.process(score, tick, playing, &live[..count], &mut emit);
            live = &live[count..];
        }
    }

    fn process(
        &mut self,
        score: &MidiScore,
        at: Ticks,
        playing: bool,
        live: &[(Ticks, MidiInput)],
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
        let mut work = 1;
        if playing {
            while let Some(&(time, event)) = score.input.get(self.keys.cursor) {
                if time != at {
                    break;
                }
                self.keys.cursor += 1;
                self.input(score, at, event, false, &mut collect);
                work += 1;
            }
        }
        for &(_, event) in live {
            self.input(score, at, event, true, &mut collect);
        }
        for index in 0..=score.chain.stages.len() {
            while self
                .pending
                .peek()
                .is_some_and(|e| e.0.at == at && e.0.stage == index)
                && !self.overflow
            {
                if let Some(Reverse(edge)) = self.pending.pop() {
                    self.edge(score, edge, &mut collect);
                    work += 1;
                    if work > CAPACITY * 4 {
                        self.overflow = true;
                    }
                }
            }
            if self.keys.next.get(index) == Some(&Some(at)) {
                self.step(&score.chain, index, at);
            }
        }
        if self.overflow {
            self.release(score, at, &mut collect);
        }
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
                if self.voices[base + key as usize].velocity == 0 {
                    emit(at, key, 0);
                }
            }
        }
        work
    }

    fn release(&mut self, score: &MidiScore, at: Ticks, emit: &mut impl FnMut(Ticks, u8, u8)) {
        self.sounding(score, |key, _| emit(at, key, 0));
        let cursor = self.keys.cursor;
        self.reset();
        self.keys.cursor = cursor;
    }

    fn input(
        &mut self,
        score: &MidiScore,
        at: Ticks,
        event: MidiInput,
        live: bool,
        emit: &mut impl FnMut(Ticks, u8, u8),
    ) {
        match event {
            MidiInput::End => {
                // Region boundaries retire only the arrangement. An echo
                // or a latched key may outlive the physical key press.
                let old = self.keys;
                self.keys.plan = 0;
                self.keys.pedal[0] = false;
                self.pending.retain(|e| old.keeps(e.0.origin));
                let base = score.chain.stages.len() * 128;
                for (pos, v) in self.voices[..base + 128].iter_mut().enumerate() {
                    if old.keeps(v.origin) || v.velocity == 0 {
                        continue;
                    }
                    v.velocity = 0;
                    if pos >= base {
                        emit(at, (pos - base) as u8, 0);
                    } else {
                        self.keys.down[pos / 128] &= !(1 << (pos % 128));
                    }
                }
                for (i, next) in self.keys.next.iter_mut().enumerate() {
                    if next.is_some()
                        && self.voices[i * 128..(i + 1) * 128]
                            .iter()
                            .all(|v| v.velocity == 0)
                    {
                        *next = None;
                    }
                }
            }
            MidiInput::AllSoundOff => self.release(score, at, emit),
            MidiInput::AllNotesOff => {
                let mut lift = self.keys.live & !self.keys.plan;
                self.keys.live = 0;
                while lift != 0 {
                    let key = lift.trailing_zeros() as u8;
                    self.schedule(at, 0, key, 0, 0, Origin { key, live: true });
                    lift &= lift - 1;
                }
            }
            MidiInput::Sustain(on) => {
                self.keys.pedal[live as usize] = on;
                if !self.keys.pedal.contains(&true) {
                    for (i, s) in score.chain.stages.iter().enumerate() {
                        if s.effect == MidiEffect::Arpeggiator && s.value(5, at) == 0 {
                            self.lift(i, None);
                        }
                    }
                }
            }
            MidiInput::Key { key, velocity } if key < 128 => {
                let bit = 1u128 << key;
                let (own, other) = if live {
                    (&mut self.keys.live, self.keys.plan)
                } else {
                    (&mut self.keys.plan, self.keys.live)
                };
                if velocity == 0 {
                    *own &= !bit;
                    if other & bit != 0 {
                        return;
                    }
                } else {
                    *own |= bit;
                }
                let origin = Origin {
                    key,
                    live: live || other & bit != 0,
                };
                self.schedule(at, 0, key, velocity.min(127), 0, origin);
            }
            _ => {}
        }
    }

    fn schedule(
        &mut self,
        at: Ticks,
        stage: usize,
        key: u8,
        velocity: u8,
        token: u64,
        origin: Origin,
    ) {
        if self.pending.len() == CAPACITY {
            self.overflow = true;
            return;
        }
        self.keys.serial += 1;
        self.pending.push(Reverse(Edge {
            sequence: self.keys.serial,
            at,
            stage,
            key,
            velocity,
            token,
            origin,
            strike: velocity != 0,
        }));
    }

    fn lift(&mut self, i: usize, owner: Option<bool>) {
        for (key, v) in self.voices[128 * i..128 * (i + 1)].iter_mut().enumerate() {
            if self.keys.down[i] & (1 << key) == 0 && owner.is_none_or(|live| live == v.origin.live)
            {
                v.velocity = 0;
            }
        }
    }

    fn edge(&mut self, score: &MidiScore, e: Edge, emit: &mut impl FnMut(Ticks, u8, u8)) {
        let i = e.stage;
        let pos = i * 128 + e.key as usize;
        let old = self.voices[pos];
        if !e.strike
            && (old.velocity == 0 || old.token != e.token || (i != 0 && old.origin != e.origin))
        {
            return;
        }
        let s = score.chain.stages.get(i);
        let arp = s.is_some_and(|s| s.effect == MidiEffect::Arpeggiator);
        let mut voice = Voice {
            origin: e.origin,
            output: 0,
            start: e.at,
            velocity: e.velocity,
            token: e.token,
        };
        if arp {
            let bit = 1u128 << e.key;
            if e.strike {
                if self.keys.down[i] == 0 && !self.keys.pedal.contains(&true) {
                    // A new region at the cycle start must not replace
                    // the chord the musician has latched.
                    self.lift(i, Some(e.origin.live));
                }
                voice.output = e.sequence;
                self.keys.down[i] |= bit;
                if self.keys.next[i].is_none() {
                    self.keys.next[i] = Some(score.chain.grid(i, e.at).0);
                }
            } else {
                self.keys.down[i] &= !bit;
                if self.keys.pedal.contains(&true) || s.is_some_and(|s| s.value(5, e.at) != 0) {
                    return;
                }
            }
        } else if let Some(stage) = s {
            // Re-evaluate a note's mapping at its original strike, even if
            // automation has since changed the key or delay.
            if old.velocity != 0 {
                self.map(stage, i, e.key, old, e.at, false);
            }
            if e.strike {
                self.keys.serial += 1;
                voice.output = self.keys.serial;
                self.map(stage, i, e.key, voice, e.at, true);
            }
        } else {
            if old.velocity != 0 {
                emit(e.at, e.key, 0);
            }
            if e.strike {
                emit(e.at, e.key, e.velocity);
            }
        }
        self.voices[pos] = voice;
    }

    fn map(&mut self, s: &Stage, i: usize, key: u8, v: Voice, at: Ticks, on: bool) {
        let p = |n| s.value(n, v.start);
        let k = i32::from(key);
        let vel = i32::from(v.velocity);
        let mut copy = 0;
        let mut send = |pitch: i32, value: i32, delay: Ticks| {
            if (0..128).contains(&pitch) {
                let velocity = if on { value.clamp(1, 127) as u8 } else { 0 };
                // Overlapping echoes of the same key have separate releases.
                let token = v.output * 32 + copy;
                copy += 1;
                self.schedule(at + delay, i + 1, pitch as u8, velocity, token, v.origin);
            }
        };
        match s.effect {
            MidiEffect::Chord => {
                if p(0) == 1 {
                    let first = chord_start(key);
                    for id in first..first + 6 {
                        if let Some(&note) = s.knobs.get(&id) {
                            send(note as i32, vel, 0);
                        }
                    }
                } else {
                    for n in 1..=6 {
                        let delta = p(n);
                        if delta != 25 {
                            send(k + delta, vel, 0);
                        }
                    }
                }
            }
            MidiEffect::Transposer => {
                let pitch = k + p(0);
                if (0..128).contains(&pitch) {
                    send(snap(pitch, p(1), p(2)), vel, 0);
                }
            }
            MidiEffect::Velocity => {
                let fixed = p(1);
                let scaled = if fixed == 0 {
                    (vel * p(0) + 50) / 100
                } else {
                    fixed
                };
                let tracked = scaled + (k - 60) * p(4) / 64;
                send(k, tracked.clamp(p(2), p(3).max(p(2))), 0);
            }
            MidiEffect::NoteRepeater => {
                for n in 0..=p(0) {
                    send(
                        k + n * p(3),
                        vel + n * p(2),
                        i64::from(n) * STEPS[p(1) as usize],
                    );
                }
            }
            MidiEffect::Randomizer => {
                let r = random(p(3), v.start, key);
                let shift = |n, bits: u64| ((r >> bits) % ((p(n) * 2 + 1) as u64)) as i32 - p(n);
                let delay = (r >> 32) % (p(2) as u64 + 1);
                send(
                    k + shift(0, 0),
                    vel + shift(1, 16),
                    delay as Ticks * TICKS_PER_SHOWN_TICK,
                );
            }
            MidiEffect::Arpeggiator => {}
        }
    }

    fn step(&mut self, chain: &MidiChain, i: usize, at: Ticks) {
        let s = &chain.stages[i];
        let p = |n| s.value(n, at);
        self.keys.next[i] = None;
        if !self.keys.pedal.contains(&true) && p(5) == 0 {
            self.lift(i, None);
        }
        let mut keys = [0u8; 128];
        let voices = &self.voices[i * 128..(i + 1) * 128];
        let mut n = 0;
        for (k, v) in voices.iter().enumerate() {
            if v.velocity > 0 {
                keys[n] = k as u8;
                n += 1;
            }
        }
        if n == 0 {
            return;
        }
        let (now, index) = chain.grid(i, at);
        if now != at {
            self.keys.next[i] = Some(now);
            return;
        }
        let next = chain.grid(i, at + 1).0;
        self.keys.next[i] = Some(next);
        let len = n * p(2) as usize;
        let order = p(0);
        let position = match order {
            1 => len - 1 - index % len,
            2 if len > 1 => {
                let span = len * 2 - 2;
                let x = index % span;
                x.min(span - x)
            }
            3 => random(p(6), at, keys[0]) as usize % len,
            4 => {
                keys[..n].sort_unstable_by_key(|k| {
                    (voices[*k as usize].start, voices[*k as usize].output)
                });
                index % len
            }
            _ => index % len,
        };
        let key = keys[position % n];
        let pitch = key as usize + 12 * (position / n);
        if pitch < 128 {
            let voice = voices[key as usize];
            let end = at + ((next - at) * i64::from(p(3)) / 100).max(1);
            self.keys.serial += 1;
            let token = self.keys.serial;
            self.schedule(at, i + 1, pitch as u8, voice.velocity, token, voice.origin);
            self.schedule(end, i + 1, pitch as u8, 0, token, voice.origin);
        }
    }
}

impl MidiChain {
    fn grid(&self, i: usize, at: Ticks) -> (Ticks, usize) {
        let s = &self.stages[i];
        let bar = self.bars.at(at);
        let interval = STEPS[s.value(1, at) as usize];
        let pair = 2 * interval;
        let n = (at - bar.start).div_euclid(pair);
        let first = bar.start + n * pair;
        let second = first + pair * i64::from(s.value(4, at)) / 100;
        let (tick, index) = if at == first {
            (first, 2 * n)
        } else if at <= second {
            (second, 2 * n + 1)
        } else {
            (first + pair, 2 * n + 2)
        };
        if tick >= bar.end {
            (bar.end, 0)
        } else {
            (tick, index as usize)
        }
    }
}

fn snap(key: i32, scale: i32, root: i32) -> i32 {
    let notes: &[i32] = match scale {
        1 => &[0, 2, 4, 5, 7, 9, 11],
        2 => &[0, 2, 3, 5, 7, 8, 10],
        3 => &[0, 2, 4, 7, 9],
        4 => &[0, 3, 5, 7, 10],
        5 => &[0, 2, 3, 5, 7, 9, 10],
        6 => &[0, 2, 4, 5, 7, 9, 10],
        _ => return key,
    };
    (0..=6)
        .flat_map(|d| [key + d, key - d])
        .find(|k| notes.contains(&(k - root).rem_euclid(12)))
        .unwrap_or(key)
}

// SplitMix64, addressed by the music, independent of playback history.
fn random(seed: i32, tick: Ticks, key: u8) -> u64 {
    let x = (tick as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ (seed as u64) << 8 ^ u64::from(key);
    let x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

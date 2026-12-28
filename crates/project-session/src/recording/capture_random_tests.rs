//! Random performances with and without Record. Replay one with MOSS_SEEDS_FROM and
//! MOSS_CAPTURE_SEEDS=1. Among a thousand, up to four differ and are right: a pedal can go
//! up before the first note of a slower keyboard arrives, a wheel counts until the take ends,
//! which Record lets end later, a held key can end at the edge of the region, and a key struck
//! in the tick in which Record ends is only in the capture.

use moss_midi_input::Message;
use moss_project_model::{
    Bpm, Clip, ControlKind, NewMidiTake, OverlappingMidi, SourceId, TICKS_PER_QUARTER as BEAT,
    TICKS_PER_SHOWN_TICK as SHORTEST,
};

use super::capture_tests::{
    BAR, arm_with_aliases, clip, events, four_bars, keys, nothing, off, on, send, undo_and_redo,
    wait,
};
use super::*;
use crate::support::Rig;

#[derive(Clone, Copy, Debug)]
enum Step {
    Down(u8),
    Up(u8),
    Pedal(bool),
    Midi(u8, u64, Message),
    Cycle(Option<(Ticks, Ticks)>),
    Tempo(u8),
}

struct Random(u64);

impl Random {
    fn draw(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) % n
    }

    fn cycle(&mut self) -> (Ticks, Ticks) {
        let start = self.draw(2) as Ticks * BAR;
        (start, start + (1 + self.draw(3) as Ticks) * BAR)
    }

    fn step(&mut self) -> Step {
        let key = 60 + self.draw(3) as u8;
        let value = self.draw(128) as u8;
        let cc = |controller, value| Message::Control { controller, value };
        let message = match self.draw(32) {
            0..=2 => return Step::Down(key),
            3..=5 => return Step::Up(key),
            6 => return Step::Pedal(self.draw(2) == 0),
            7 => return Step::Cycle(None),
            8..=9 => return Step::Cycle(Some(self.cycle())),
            10..=11 => return Step::Tempo(80 + self.draw(101) as u8),
            12 => cc(121, 0),
            13 => cc(123, 0),
            14..=15 => Message::PitchBend(self.draw(16384) as i16 - 8192),
            16 => Message::ChannelPressure(value),
            17 => cc(1, value),
            18 => cc(11, value),
            19..=21 => cc(64, 127 * (value % 2)),
            22..=26 => Message::NoteOff { key, velocity: 0 },
            _ => Message::NoteOn {
                key,
                velocity: value.max(1),
            },
        };
        let late = if self.draw(2) == 0 { 0 } else { self.draw(41) };
        Step::Midi(1 + self.draw(2) as u8, late, message)
    }

    fn setup(&mut self) -> (Rig, Vec<TrackId>, bool) {
        let (mut rig, first) = instruments(self.draw(5));
        let mut tracks = vec![first];
        if self.draw(2) == 0 {
            tracks.push(arm_with_aliases(&mut rig, first));
        }
        rig.set_overlapping_midi(OverlappingMidi::ALL[self.draw(2) as usize]);
        let grids = [None, Some(BEAT), Some(BEAT / 4)];
        rig.core.preferences.input_quantize = grids[self.draw(3) as usize];
        rig.set_keyboard_transpose(self.draw(13) as i8 - 6);
        rig.set_cycle(Some(self.cycle()), self.draw(2) == 0);
        rig.seek(self.draw(7) as Ticks * BEAT);
        rig.tick();
        if self.draw(4) == 0 {
            on(&mut rig, 60);
        }
        let pedal = self.draw(4) == 0;
        if pedal {
            rig.play_live(LiveEvent::Sustain(true));
        }
        (rig, tracks, pedal)
    }
}

fn instruments(old: u64) -> (Rig, TrackId) {
    if old < 2 {
        return keys();
    }
    let (mut rig, track, _, mut notes) = four_bars();
    if old == 4 {
        let id = clip(&rig, track).id;
        notes[0].key = 45;
        let take = NewMidiTake {
            end: 4 * BAR,
            notes: notes.into(),
            ..Default::default()
        };
        rig.edit(|e| e.record_midi_takes(track, Some(id), &[take], Some(0)))
            .unwrap();
    }
    if old >= 3 {
        notes[1].key = 47;
        rig.edit(|e| e.record_midi(track, None, BAR, 2 * BAR, &[notes[1]], &[]))
            .unwrap();
    }
    (rig, track)
}

fn perform(rig: &mut Rig, step: Step, last: &mut [u64; 2]) {
    match step {
        Step::Down(key) => on(rig, key),
        Step::Up(key) => off(rig, key),
        Step::Pedal(down) => rig.play_live(LiveEvent::Sustain(down)),
        Step::Midi(k, late, message) => {
            let time = &mut last[usize::from(k - 1)];
            let lag = host_time_from_nanos(late * 1_000_000);
            *time = (*time).max(rig.host_time().saturating_sub(lag));
            send(rig, k, *time, message);
        }
        Step::Cycle(range) => rig.set_cycle(range, range.is_some()),
        Step::Tempo(bpm) => {
            rig.edit(|e| e.set_bpm(Bpm::new(bpm.into()).unwrap()))
                .unwrap();
            // Record freezes the plan. Refresh both clocks before the next block.
            let s: &mut crate::Session = rig;
            let core = &mut s.core;
            s.planner
                .plan(core.editor.project(), &s.sounds, &core.mix, None, false);
            core.mix.is_new = true;
            rig.tick();
        }
    }
}

// The most recent event wins, including events on the attack itself. An
// uninitialised CC11 is different from zero. Held controllers rest at zero.
type Values = BTreeMap<ControlKind, f32>;
type Attack = (Ticks, Ticks, u8, u8, Values);

fn values(events: impl Iterator<Item = (ControlKind, f32)>) -> Values {
    let mut state = Values::new();
    state.extend(events);
    state.retain(|kind, value| !kind.is_held() || *value != 0.);
    state
}

fn music(p: &Project, track: TrackId) -> Vec<Attack> {
    let played = p.performance(track);
    let mut heard = Vec::new();
    for n in played.notes {
        let past = played.controls.iter().take_while(|c| c.tick <= n.start);
        let mut state = values(past.map(|c| (c.kind, c.amount)));
        // Record holds a pedal also under old notes, in bars in which nobody plays.
        if n.key < 50 {
            state.clear();
        }
        heard.push((n.start, n.end, n.key, n.velocity, state));
    }
    heard
}

fn sources(p: &Project, clip: &Clip) -> Vec<(SourceId, std::ops::Range<Ticks>)> {
    let whole = (clip.source_start, clip.source_end);
    let Some(folder) = p.takes_of(clip) else {
        return vec![(clip.source, whole.0..whole.1)];
    };
    let mut result = Vec::new();
    for t in &folder.takes {
        let (a, b) = t.played.unwrap_or(whole);
        result.push((t.source, a..b));
    }
    result
}

// Take sources contain copies from earlier passes outside their own part.
// Those copies differ when Capture leaves out the bars spent listening.
fn takes(p: &Project, track: TrackId, before: &Project) -> Vec<(usize, Vec<Vec<Attack>>)> {
    let mut clips: Vec<_> = p.clips_on(track).collect();
    clips.sort_by_key(|c| c.start);
    let mut result = Vec::new();
    for c in clips {
        let skip = before
            .clip(c.id)
            .map_or(0, |old| sources(before, old).len());
        let all = sources(p, c);
        let choice = all.iter().position(|t| t.0 == c.source).unwrap();
        let mut takes = Vec::new();
        for (source, part) in all.into_iter().skip(skip) {
            let (notes, controls) = events(p, source);
            let mut own = Vec::new();
            for n in notes.iter().filter(|n| part.contains(&n.start)) {
                let past = controls.iter().take_while(|c| c.tick <= n.start);
                let start = c.to_timeline(n.start);
                let state = values(past.map(|c| (c.kind, c.amount)));
                own.push((start, start + n.length, n.key, n.velocity, state));
            }
            // Record also makes a take where only a pitch bend rests behind the last note.
            if !own.is_empty() {
                takes.push(own);
            }
        }
        if !takes.is_empty() {
            result.push((choice, takes));
        }
    }
    result
}

fn check_regions(p: &Project, before: &Project, bounds: (Ticks, Ticks)) {
    assert!(before.clips().all(|c| p.clip(c.id).is_some()));
    for c in p.clips() {
        let takes = sources(p, c);
        for (source, _) in &takes {
            for n in p.notes(*source).iter() {
                assert!(
                    (c.source_start..c.source_end).contains(&n.start),
                    "{n:?} in {c:?}"
                );
                // The rest of a key behind the edge of a region can be shorter.
                assert!(n.length >= SHORTEST || n.hold.from.is_some(), "{n:?}");
            }
        }
        let Some(old) = before.clip(c.id) else {
            continue;
        };
        let first = sources(before, old).len();
        let chosen = takes.iter().position(|t| t.0 == c.source).unwrap();
        let heard = p.performance_of([c]);
        for n in before.performance_of([old]).notes {
            // A pickup crossing the left edge belongs to the replaced part.
            let outside = takes.iter().take(chosen + 1).skip(first).all(|(_, part)| {
                n.end <= c.to_timeline(part.start) || n.start >= c.to_timeline(part.end)
            });
            if outside || n.end <= bounds.0 || n.start >= bounds.1 {
                assert!(heard.notes.contains(&n), "lost {n:?} in {heard:?}");
            }
        }
    }
}

fn capture(rig: &mut Rig, bounds: Option<(Ticks, Ticks)>) -> Project {
    let before = rig.project().clone();
    let count = rig.editor().history_len();
    if let Some(bounds) = bounds {
        rig.capture_midi().unwrap();
        let after = rig.project().clone();
        nothing(rig);
        assert_eq!(rig.editor().history_len(), count + 1);
        assert_eq!(rig.project(), &after);
        check_regions(&after, &before, bounds);
        undo_and_redo(rig, &before);
    } else {
        nothing(rig);
        nothing(rig);
        assert_eq!(rig.editor().history_len(), count);
        assert_eq!(rig.project(), &before);
    }
    before
}

// At an early downbeat the first stroke can move, even changing its length
// before quantizing. Ask Record to preview the bar-line start, then restore it.
fn downbeat(s: &mut crate::Session, first: Option<(u32, Ticks)>) -> Option<Project> {
    let (pass, bar) = first?;
    let takes = &mut s.recording.running.notes;
    if pass != 0 || bar % BAR != 0 || bar <= takes[0].from {
        return None;
    }
    let preview = s.core.editor.preview(|editor| {
        for take in takes {
            let from = std::mem::replace(&mut take.from, bar);
            take.land(editor)?;
            take.from = from;
        }
        Ok(())
    });
    Some(preview.unwrap().0)
}

// Bound the replacement independently of the ranges written by Capture.
// Across jumps the union can also include both edges of each cycle.
fn bounds(rig: &Rig, from: Ticks, last: Ticks) -> (Ticks, Ticks) {
    let take = &rig.recording.running.notes[0];
    let mut span = take.range();
    if take.pass() == 0 {
        span.0 = from;
        if !rig.recording.hands.values().any(HeldMidiInput::held) {
            span.1 = last + 1;
        }
    }
    for n in take.notes() {
        span.0 = span.0.min(n.start);
        span.1 = span.1.max(n.start + n.length);
    }
    span
}

fn play(a: &mut Rig, b: &mut Rig, steps: &[(u64, Step)]) -> Ticks {
    let mut times = [[0; 2]; 2];
    let mut last = 0;
    for &(ms, step) in steps {
        wait(a, ms);
        wait(b, ms);
        assert_eq!(a.playhead(), b.playhead());
        match step {
            Step::Tempo(_) | Step::Cycle(_) => {}
            Step::Midi(
                _,
                _,
                Message::Control {
                    controller: 121 | 123,
                    ..
                },
            ) => {}
            _ => last = a.playhead().round() as Ticks,
        }
        perform(a, step, &mut times[0]);
        perform(b, step, &mut times[1]);
    }
    a.tick();
    b.tick();
    last
}

fn compare(seed: u64, steps: &[(u64, Step)], punch: bool) {
    let (mut a, left, pedal) = Random(seed).setup();
    let (mut b, right, _) = Random(seed).setup();
    let old = a.project().clone();
    a.record().unwrap();
    b.play();
    let last = play(&mut a, &mut b, steps);
    let first = a.recording.running.notes[0].first_played();
    let span = first.map(|(_, from)| bounds(&a, from, last));
    let early = downbeat(&mut a, first);
    if punch {
        a.record().unwrap();
    } else {
        a.stop();
        b.stop();
    }
    let before = capture(&mut b, span);
    let recorded = early.as_ref().unwrap_or_else(|| a.project());
    for (x, y) in left.into_iter().zip(right) {
        if first.is_none() {
            // Merge can write a pedal-up alone. That never starts a capture.
            assert_eq!(recorded.performance(x).notes, old.performance(x).notes);
            continue;
        }
        let mut played = music(recorded, x);
        let mut captured = music(b.project(), y);
        if a.core.preferences.overlapping_midi == OverlappingMidi::Merge {
            // With Record a pedal is down from the start on, also for the other passes.
            for note in played.iter_mut().chain(&mut captured).filter(|_| pedal) {
                note.4.remove(&ControlKind::Controller(64));
            }
            assert_eq!(played, captured);
        } else {
            assert_eq!(takes(recorded, x, &old), takes(b.project(), y, &before));
            // Check the actual mix of overlapping regions at every shared attack too.
            for (start, _, key, _, state) in played {
                if let Some(n) = captured.iter().find(|n| (n.0, n.2) == (start, key)) {
                    assert_eq!(state, n.4, "key {key} at {start}");
                }
            }
        }
    }
}

#[test]
fn random_performances_with_and_without_record() {
    let number = |name, default: u64| std::env::var(name).map_or(default, |s| s.parse().unwrap());
    let first = number("MOSS_SEEDS_FROM", 1);
    let mut failed = Vec::new();
    for seed in first..first + number("MOSS_CAPTURE_SEEDS", 48) {
        let mut rng = Random(seed ^ 0x5eed);
        let punch = rng.draw(2) == 0;
        let mut steps = Vec::new();
        for i in 0..10 + rng.draw(15) {
            let limit = if rng.draw(3) == 0 { 5 } else { 44 };
            // The first live event needs an audio block with a playback position.
            let wait = rng.draw(limit).max(u64::from(i == 0));
            steps.push((16 * wait, rng.step()));
        }
        if std::panic::catch_unwind(|| compare(seed, &steps, punch)).is_err() {
            eprintln!("seed {seed}, punch {punch}, steps {steps:?}");
            failed.push(seed);
        }
    }
    assert!(failed.is_empty(), "seeds {failed:?}");
}

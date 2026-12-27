//! Edits that nobody has thought of, in songs that nobody has thought of. Where the key of a
//! track stays the same, a new file of its strip in front of the fader has the same samples.
//! `MOSS_RANDOM_SONGS=2000` tries that many songs.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::random_joins::{change, one_of, place, sorted};
use super::*;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{
    Bend, Bpm, ControlKind, EditError, Editor, FlexMode, FlexPoint, FreezeKey, Loop, MidiEffect,
    NewControl, PitchNote, StackKind, Tap, TimeSignature, UndoScope, Zone,
};
use moss_project_session::Instrument;

struct Song {
    voice: TrackId,
    file: FileHash,
    keys: TrackId,
    other: TrackId,
    /// Whether the voice and the keys have effects that hear other tracks.
    is_steered: bool,
}

/// Below what the tracks play, so that every change of them is heard.
const THRESHOLD: (u16, Option<f64>) = (0, Some(-50.));

const TAPS: [Tap; 3] = [Tap::PostPan, Tap::PostFader, Tap::PreFader];

impl Song {
    fn new(rig: &mut Rig, random: &mut SplitMix64, is_steered: bool) -> Self {
        let (voice, clip) = sing(rig, 2);
        let file = file_of(rig, clip);
        let [keys, other] = ["Keys", "Other"].map(|name| {
            let track = rig.edit(|e| e.add_track(TrackKind::Instrument, name, None));
            let track = track.unwrap();
            let sampler = random.below(3) == 0;
            let instrument = match sampler {
                true => Instrument::Sampler,
                false => Instrument::Synth,
            };
            let slot = rig.insert_instrument(track, instrument).unwrap();
            if sampler {
                let zone = Zone::new(file, 96_000);
                rig.edit(|e| e.add_chromatic_zone(slot, zone, "Hit"))
                    .unwrap();
            }
            play_notes(rig, track, 0, &[60, 64, 67, 72]);
            track
        });
        for track in [voice, keys] {
            let effects = [Effect::Delay, Effect::Reverb, Effect::Limiter];
            for effect in [Effect::Eq, one_of(random, &effects)] {
                rig.insert_effect(track, effect, None).unwrap();
            }
        }
        if is_steered {
            Self::steer_all(rig, random, [voice, keys, other]);
        }
        rig.edit(|e| {
            if random.below(3) == 0 {
                e.insert_midi_effect(keys, MidiEffect::Arpeggiator, None)?;
            }
            if random.below(3) == 0 {
                e.set_follow_tempo(&[clip], true)?;
            }
            if random.below(4) == 0 {
                let (from, to) = (24_000, 24_000 + random.below(6_000) as i64);
                e.set_track_flex(voice, Some(FlexMode::Slicing))?;
                e.flex(clip, &[FlexPoint::new(from, to)], "Move Hit")?;
            }
            e.add_send_to_new_bus(voice, "Hall").map(drop)
        })
        .unwrap();
        Self {
            voice,
            file,
            keys,
            other,
            is_steered,
        }
    }

    /// The keys hear the voice or a bus, and the voice hears another track or the bus. Another
    /// track and one that nobody hears otherwise play into the bus, perhaps from a folder. The
    /// bus can have an effect of its own.
    fn steer_all(rig: &mut Rig, random: &mut SplitMix64, [voice, keys, other]: [TrackId; 3]) {
        let hidden = rig.edit(|e| e.duplicate_track(other, |_| true)).unwrap();
        let bus = rig.edit(|e| {
            e.set_output(&[hidden], None)?;
            let (send, bus) = e.add_send_to_new_bus(hidden, "Drums")?;
            e.set_send_tap(send, one_of(random, &TAPS))?;
            match random.below(2) {
                0 => e.set_output(&[other], bus)?,
                _ => e.add_send(other, bus).map(drop)?,
            }
            if random.below(2) == 0 {
                e.create_track_stack(&[other, hidden], StackKind::Folder, "Band")?;
            }
            Ok(bus)
        });
        let bus = bus.unwrap();
        let hears = [
            (keys, one_of(random, &[voice, bus, bus])),
            (voice, one_of(random, &[other, bus, bus])),
            (bus, hidden),
        ];
        let hears = &hears[..2 + random.below(2) as usize];
        for &(track, source) in hears {
            let effect = one_of(random, &[Effect::Compressor, Effect::Gate]);
            let slot = rig.insert_effect(track, effect, None).unwrap();
            let slower = (4, Some(400.));
            rig.edit(|e| {
                e.turn_knobs(slot, &[THRESHOLD, slower])?;
                // The bus cannot hear a track that it plays.
                e.set_side_chain(&[slot], Some(source)).or(Ok(()))
            })
            .unwrap();
        }
    }

    /// Something that somebody does with the ways between the tracks.
    fn steer(&self, e: &mut Editor, random: &mut SplitMix64) -> Result<(), EditError> {
        let p = e.project();
        let strips: Vec<_> = p.track_order().iter().map(|t| (t.id, t.kind)).collect();
        let sends = strips.iter().flat_map(|(id, _)| p.sends(*id));
        let sends: Vec<_> = sends.map(|send| send.id).collect();
        let slots = strips.iter().flat_map(|(id, _)| p.slots(*id));
        let slots = slots.filter(|slot| !slot.device.is_instrument());
        let slots: Vec<_> = slots.collect();
        let steered = slots.iter().filter(|slot| slot.side_chain.is_some());
        let steered: Vec<_> = steered.map(|slot| slot.id).collect();
        let slots: Vec<_> = slots.iter().map(|slot| slot.id).collect();
        if steered.is_empty() || sends.is_empty() {
            return e.undo(UndoScope::Everything).map(drop);
        }
        let buses = strips.iter().filter(|(_, kind)| *kind == TrackKind::Bus);
        let buses: Vec<_> = buses.map(|(id, _)| *id).collect();
        let (on, kind) = one_of(random, &strips);
        let (from, _) = one_of(random, &strips);
        let bus = one_of(random, &buses);
        let send = one_of(random, &sends);
        let line = [(0, -9.), (BAR, 0.)];
        match random.below(26) {
            0 | 1 => e.set_side_chain(&[one_of(random, &steered)], Some(from)),
            2 => e.set_side_chain(&[one_of(random, &slots)], Some(from)),
            3 => e.bypass_slot(one_of(random, &steered), true),
            4 => e.set_output(&[on], bus),
            5 => e.set_output(&[on], one_of(random, &[None, Some(TrackId::OUTPUT)])),
            6 => e.add_send(on, bus).map(drop),
            7 => e.set_send_target(send, bus),
            8 => {
                let is_off = p.send(send).unwrap().bypassed;
                e.bypass_send(send, !is_off)
            }
            9 => e.remove_send(send),
            10 => e.set_send_tap(send, one_of(random, &TAPS)),
            11 | 12 => e.set_send_level(send, one_of(random, &[-12., -3., 3.])),
            13 => e.add_points(Automated::Level(send), &line).map(drop),
            14 | 15 => e.set_volume(on, one_of(random, &[-12., -4., 2.])),
            16 => e.add_points(Automated::Volume(on), &line).map(drop),
            17 => e.set_pan(on, one_of(random, &[-0.7, 0.4])),
            18 | 19 => {
                let is_off = p.track(on).unwrap().muted;
                e.mute_tracks(&[on], !is_off)
            }
            20 => {
                let points = [(0, 0.), (BEAT, 1.), (2 * BEAT, 0.)];
                e.add_points(Automated::Mute(on), &points).map(drop)
            }
            21 | 22 => {
                let kinds = [StackKind::Folder, StackKind::Summing];
                e.create_track_stack(&[on, from], one_of(random, &kinds), "")
                    .map(drop)
            }
            23 if ![self.voice, self.keys, self.other].contains(&on) => e.delete_tracks(&[on]),
            24 => e.move_tracks(&[on], Some(from)),
            _ if kind.has_clips() => e.duplicate_track(on, |_| true).map(drop),
            _ => e.undo(UndoScope::Everything).map(drop),
        }
    }

    /// Something that somebody does with this track, one that steers it or the ways between
    /// them.
    fn edit_all(
        &self,
        e: &mut Editor,
        random: &mut SplitMix64,
        track: TrackId,
    ) -> Result<(), EditError> {
        if !self.is_steered {
            return self.edit(e, random, track);
        }
        if random.below(2) == 0 {
            return self.steer(e, random);
        }
        let p = e.project();
        let has_clips = |id: &TrackId| p.clips_on(*id).next().is_some();
        let tracks = p.track_order().into_iter().map(|track| track.id);
        let tracks: Vec<_> = tracks.filter(has_clips).collect();
        let on = one_of(random, &tracks);
        self.edit(e, random, on)
    }

    /// Something that somebody does with this track or around it.
    fn edit(&self, e: &mut Editor, random: &mut SplitMix64, on: TrackId) -> Result<(), EditError> {
        let p = e.project();
        let is_bare = |track| p.clips_on(track).next().is_none() || p.slots(track).is_empty();
        if is_bare(on) || is_bare(self.other) || p.sends(self.voice).is_empty() {
            return e.undo(UndoScope::Everything).map(drop);
        }
        let slots = p.slots(on).iter().chain(p.midi_slots(on));
        let slots: Vec<_> = slots.map(|slot| slot.id).collect();
        let tick = place(random, e.project(), on);
        match random.below(28) {
            0..=6 => change(e, random, on, self.file),
            7..=9 => self.play(e, random, on),
            10 => {
                let curve = Automated::Knob(one_of(random, &slots), one_of(random, &[302, 3001]));
                let mut point = |tick| {
                    let [value, bend] = [0; 2].map(|_| random.below(100) as f64 / 100.);
                    (tick, value, Bend::new(bend).unwrap())
                };
                let line = [point(tick), point(tick + BAR)];
                e.add_course(curve, &line).map(drop)
            }
            11 => {
                let slot = one_of(random, &slots);
                let is_off = e.project().slot(slot).unwrap().bypassed;
                e.bypass_slot(slot, !is_off)
            }
            12 => {
                let knob = (one_of(random, &[302, 305]), Some(random.below(12) as f64));
                e.turn_knobs(one_of(random, &slots), &[knob])
            }
            13 => {
                let is_off = e.project().track(on).unwrap().ignores_automation;
                e.ignore_automation(&[on], !is_off)
            }
            14 => {
                let bpm = one_of(random, &[90., 120., 133.]);
                // Among the notes.
                let tick = random.below(4) as Ticks * BEAT;
                e.write_tempo(&[(tick, Bpm::new(bpm).unwrap(), None)])
                    .map(drop)
            }
            15 => e.set_signature(BAR, TimeSignature::new(one_of(random, &[3, 4, 7]), 8)),
            16 => self.mix(e, random, on),
            17 => {
                let clip = sorted(e.project().clips_on(self.other))[0].id;
                e.move_clips(&[to(clip, self.other, tick)])
            }
            18 => e
                .create_track_stack(&[on, self.other], StackKind::Summing, "")
                .map(drop),
            19 => {
                let clips = sorted(e.project().clips_on(on));
                let ids: Vec<_> = clips.iter().take(2).map(|c| c.id).collect();
                e.join_clips(&ids).map(drop)
            }
            20 => {
                let clips = sorted(e.project().clips_on(on));
                let clip = one_of(random, &clips).id;
                e.loop_clips(&[clip], one_of(random, &[Loop::Off, Loop::UntilNext]))
            }
            21 => e.duplicate_track(on, |_| true).map(drop),
            22..=25 => self.stretch(e, random),
            _ => e.undo(UndoScope::Everything).map(drop),
        }
    }

    /// Writes notes and controllers, also where a region does not show them.
    fn play(&self, e: &mut Editor, random: &mut SplitMix64, on: TrackId) -> Result<(), EditError> {
        if on != self.keys {
            return self.mix(e, random, on);
        }
        let clips = sorted(e.project().clips_on(on));
        let source = one_of(random, &clips).source;
        let start = random.below(24) as Ticks * BEAT / 4;
        let notes = e.project().notes(source).to_vec();
        match random.below(5) {
            0 | 1 => {
                let note = NewNote {
                    start,
                    length: BEAT / 4 + random.below(2) as Ticks * BEAT,
                    key: 50 + random.below(20) as u8,
                    velocity: 40 + random.below(80) as u8,
                    hold: Default::default(),
                };
                e.add_notes(source, &[note]).map(drop)
            }
            2 if !notes.is_empty() => e.delete_notes(source, &[one_of(random, &notes).id]),
            3 if !notes.is_empty() => {
                e.quantize_notes(source, &[one_of(random, &notes).id], BEAT, 1.)
            }
            _ => {
                let kind = one_of(
                    random,
                    &[ControlKind::Controller(64), ControlKind::PitchBend],
                );
                let amount = one_of(random, &[0., 0.5, 1.]);
                let control = NewControl::new(start, kind, amount);
                e.add_controls(source, &[control]).map(drop)
            }
        }
    }

    /// Everything here sends a recording through another algorithm.
    fn stretch(&self, e: &mut Editor, random: &mut SplitMix64) -> Result<(), EditError> {
        let clip = one_of(random, &sorted(e.project().clips_on(self.voice))).id;
        let frame = random.below(6) * 20_000;
        match random.below(7) {
            0 => e.set_region_transpose(&[clip], one_of(random, &[0, 1, -2])),
            1 => e.set_region_fine_tune(&[clip], one_of(random, &[0, 20])),
            2 => e.set_region_stretch(&[clip], one_of(random, &[80., 100., 125.])),
            3 => e.set_follow_tempo(&[clip], random.below(2) == 0),
            4 => {
                let modes = [FlexMode::Slicing, FlexMode::Polyphonic, FlexMode::Pitch];
                e.set_track_flex(self.voice, Some(one_of(random, &modes)))
            }
            5 => {
                let note = PitchNote::new(frame, frame + 24_000, 6900);
                e.shift_pitch(clip, &[note], one_of(random, &[0, 100, -200]))
            }
            _ => {
                let to = frame + random.below(5_000);
                let hit = FlexPoint::new(frame as i64, to as i64);
                e.flex(clip, &[hit], "Move Hit").map(drop)
            }
        }
    }

    /// Everything here is behind the inserts.
    fn mix(&self, e: &mut Editor, random: &mut SplitMix64, on: TrackId) -> Result<(), EditError> {
        let send = e.project().sends(self.voice)[0].id;
        let curve = one_of(random, &[Automated::Volume(on), Automated::Pan(on)]);
        match random.below(7) {
            0 => e.set_volume(on, -6.),
            1 => e.set_pan(on, 0.5),
            2 => e.mute_tracks(&[on], true),
            3 => e.add_points(curve, &[(0, -0.5), (BAR, 0.5)]).map(drop),
            4 => e.set_send_tap(send, Tap::PreFader),
            5 => e.rename_track(on, "Another"),
            _ => e.set_send_level(send, -3.),
        }
    }
}

/// What freezing writes. `None` if there is nothing to freeze.
fn file(rig: &mut Rig, track: TrackId) -> Option<Vec<f32>> {
    let key = rig.project().freeze_key(track).unwrap();
    let job = match rig.freeze_track(track) {
        Ok(job) => job,
        Err(why) if why.to_string().contains("has no regions to freeze") => return None,
        Err(why) => panic!("{why}"),
    };
    rig.until("the file is there", |rig| {
        rig.bounce_jobs().all(|(id, _)| id != job)
    });
    let result = rig.take_finished_job(job).unwrap();
    result.unwrap_or_else(|why| panic!("{why}"));
    let name = format!("freeze/{:032x}-{key}.wav", track.raw());
    let sound = read(&rig.song().join(name));
    rig.unfreeze_track(track).unwrap();
    Some(sound)
}

/// One can be longer, because a region that nobody hears can be the last one.
fn is_same(a: &Option<Vec<f32>>, b: &Option<Vec<f32>>) -> bool {
    let [a, b] = [a, b].map(|sound| sound.as_deref().unwrap_or_default());
    let common = a.len().min(b.len());
    a[..common] == b[..common] && peak(&a[common..]).max(peak(&b[common..])) < 1e-4
}

/// How often each kind of edit left the key alone, and where that was wrong.
#[derive(Default)]
struct Found {
    kept: BTreeMap<String, u32>,
    wrong: Vec<String>,
}

fn try_song(seed: u64, is_steered: bool, found: &Mutex<Found>) {
    let mut random = SplitMix64(seed);
    let mut rig = Rig::new("A");
    let song = Song::new(&mut rig, &mut random, is_steered);
    let mut files = Vec::<(FreezeKey, Option<Vec<f32>>)>::new();
    for step in 0..12 {
        let track = one_of(&mut random, &[song.voice, song.keys]);
        let Some(key) = rig.project().freeze_key(track) else {
            return;
        };
        if !files.iter().any(|(known, _)| *known == key) {
            files.push((key, file(&mut rig, track)));
        }
        let steps = rig.history().len();
        let done = rig.edit(|e| song.edit_all(e, &mut random, track));
        if done.is_err() || rig.history().len() == steps {
            continue;
        }
        let Some(key) = rig.project().freeze_key(track) else {
            return;
        };
        let Some((_, before)) = files.iter().find(|(known, _)| *known == key) else {
            continue;
        };
        let label = rig.history().last().unwrap().label.clone();
        let after = file(&mut rig, track);
        let mut found = found.lock().unwrap();
        if !is_same(&after, before) {
            let which = &rig.project().track(track).unwrap().name;
            let text = format!("song {seed}, step {step}, {which}, {label}");
            found.wrong.push(text);
        }
        *found.kept.entry(label).or_default() += 1;
    }
}

#[test]
fn random_edits_that_keep_the_key_keep_every_sample() {
    try_songs(false);
}

#[test]
fn random_edits_around_a_side_chain_that_keep_the_key_keep_every_sample() {
    try_songs(true);
}

fn try_songs(are_steered: bool) {
    let count = std::env::var("MOSS_RANDOM_SONGS").ok();
    let count = count.map_or(40, |count| count.parse().unwrap());
    let next = AtomicU64::new(0);
    let found = Mutex::new(Found::default());
    let work = || {
        loop {
            let seed = next.fetch_add(1, Ordering::Relaxed);
            if seed >= count {
                return;
            }
            try_song(seed, are_steered, &found);
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(work);
        }
    });
    let Found { kept, wrong } = found.into_inner().unwrap();
    println!("{kept:#?}");
    assert!(kept.values().sum::<u32>() as u64 > 2 * count);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

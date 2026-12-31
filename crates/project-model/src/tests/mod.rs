//! What people do with projects, alone and together.

mod alternatives;
mod arrangement;
mod audio_files;
mod bent_lines;
mod chords;
mod closed_alternatives;
mod concurrent_edits;
mod conflicts;
mod editing;
mod eq;
mod landing;
mod limits;
mod many_regions;
mod midi_effects;
mod multitrack_takes;
mod playback;
mod project_folder;
mod random;
mod region_automation;
mod region_automation_random;
mod sampler;
mod stack_regions;
mod template;
mod undo;

use self::many_regions::check_lists;
use crate::{
    Change, ClipId, Clock, Device, Editor, FileHash, NewNote, NewRecording, NewVersion, Person,
    PersonId, Plugin, Project, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks, TrackId, TrackKind,
    VersionId,
};

const BAR: Ticks = TICKS_PER_WHOLE;
const BEAT: Ticks = TICKS_PER_QUARTER;
const NAMES: [&str; 4] = ["Anna", "Ben", "Carla", "Dan"];

fn person(index: usize) -> Person {
    Person {
        id: PersonId::from_raw(0xA0 + index as u128),
        name: NAMES[index].to_owned(),
        colour: Some(index as u32),
    }
}

fn editor(index: usize) -> Editor {
    // Far apart, as random numbers are. What takes a change back is dated between them.
    let session = (100 + index as u64) << 40;
    Editor::with_session(person(index), session, Clock::fixed(1_000_000))
}

fn plugin(name: &str, is_instrument: bool) -> Device {
    let mut class_id = [0; 16];
    class_id[..name.len()].copy_from_slice(name.as_bytes());
    Device::Plugin(Plugin {
        format: crate::PluginFormat::Vst3,
        id: String::new(),
        class_id,
        name: name.to_owned(),
        vendor: "Vendor".to_owned(),
        version: "1.0".to_owned(),
        is_instrument,
    })
}

fn note(start: Ticks, length: Ticks, key: u8) -> NewNote {
    NewNote {
        hold: Default::default(),
        start,
        length,
        key,
        velocity: 100,
    }
}

fn hash(n: u8) -> FileHash {
    FileHash([n; 32])
}

/// Two bars, recorded at the tempo of the project.
fn two_bars(file: u8) -> NewRecording {
    NewRecording {
        file: hash(file),
        frames: 192_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    }
}

impl Editor {
    /// An instrument track with a plug-in that belongs to whoever adds it.
    fn synth_track(&mut self, plugin_name: &str) -> TrackId {
        let track = self.add_track(TrackKind::Instrument, "", None).unwrap();
        self.add_slot(track, plugin(plugin_name, true), None, None)
            .unwrap();
        track
    }

    fn audio_track(&mut self) -> TrackId {
        self.add_track(TrackKind::Audio, "", None).unwrap()
    }

    /// A region with some notes in it.
    fn chords(&mut self, track: TrackId, start: Ticks, length: Ticks) -> ClipId {
        let clip = self.add_midi_clip(track, start, length, "Chords").unwrap();
        let notes: Vec<_> = (0..length / BEAT)
            .map(|i| note(i * BEAT, BEAT, 60 + (i % 12) as u8))
            .collect();
        let source = self.project().clip(clip).unwrap().source;
        self.add_notes(source, &notes).unwrap();
        clip
    }

    /// A version of what the clip sounds like now, if it has an instrument.
    fn render(&mut self, clip: ClipId) -> Option<VersionId> {
        let project = self.project();
        let clip = project.clip(clip)?;
        let recipe = project.recipe_for(clip)?;
        let slots = project.first_segment(clip.sound_from);
        let version = NewVersion {
            is_cut: false,
            source: clip.source,
            slots: slots.iter().map(|slot| slot.id).collect(),
            recipe,
            file: FileHash(recipe.full),
            gain: 1.0,
            bpm: project.bpm(),
            beat_zero: 0,
            frames: 1_000,
            length: project.source(clip.source)?.end,
        };
        Some(self.publish_version(version).unwrap())
    }

    fn span(&self, clip: ClipId) -> (Ticks, Ticks) {
        let clip = self.project().clip(clip).expect("the clip is there");
        (clip.start, clip.end())
    }
}

/// People who work on one project, and the server between them.
struct Band {
    editors: Vec<Editor>,
    server: Vec<Change>,
}

impl Band {
    fn new(size: usize) -> Self {
        Self {
            editors: (0..size).map(editor).collect(),
            server: Vec::new(),
        }
    }

    /// Connects one of them: sends what they did and gets what they missed.
    fn sync(&mut self, index: usize) {
        let editor = &mut self.editors[index];
        for change in editor.take_outgoing() {
            // As it goes over the wire.
            let bytes = change.to_bytes();
            self.server.push(Change::from_bytes(&bytes).unwrap());
        }
        let seen = editor.seen();
        let missed = (1..).zip(self.server.iter().cloned());
        editor.receive(missed.skip(seen as usize)).unwrap();
    }

    fn sync_all(&mut self) {
        for _ in 0..2 {
            (0..self.editors.len()).for_each(|index| self.sync(index));
        }
        for editor in &self.editors {
            check(editor);
            assert_eq!(editor.document(), self.editors[0].document());
            assert_eq!(editor.project(), self.editors[0].project());
        }
    }
}

/// Undo writes fresh stamps and leaves deleted rows for redo. Compare
/// every live value and its original writer, including hidden objects.
fn live_fields(
    e: &Editor,
) -> std::collections::BTreeMap<(crate::ObjectId, crate::Field), (crate::Value, crate::ChangeId)> {
    let mut values = std::collections::BTreeMap::new();
    for (id, record) in e.document().objects() {
        if !record.is_deleted() {
            for (field, entry) in record.entries() {
                if entry.value != crate::Value::Unset {
                    values.insert((id, field), (entry.value.clone(), entry.origin));
                }
            }
        }
    }
    values
}

/// What must be true of every project at any time.
fn check(editor: &Editor) {
    let project = editor.project();
    let at_once = Project::of(editor.document());
    assert_eq!(project.removed.0, at_once.removed.0);
    assert_eq!(*project, at_once, "computed in steps and at once");
    check_lists(project);
    assert_eq!(project.strips_in_order().len(), project.tracks.len() + 1);
    for track in project.strips_in_order() {
        let goes_to = |to| project.track(to).is_some_and(|to| !to.kind.has_clips());
        assert_eq!(
            track.output.is_none(),
            matches!(track.kind, TrackKind::Output | TrackKind::Folder) || track.no_output
        );
        assert!(track.output.is_none_or(goes_to));
        assert!(!project.ancestors(track.id).any(|id| id == track.id));
        if track.kind != TrackKind::Folder && !project.strips_in_order().iter().any(|t| t.no_output)
        {
            assert!(project.reaches(track.id, TrackId::OUTPUT));
        }
        for next in project
            .sends(track.id)
            .iter()
            .map(|send| send.to)
            .chain(track.output)
        {
            assert!(goes_to(next));
            assert!(!project.reaches(next, track.id), "a circle");
        }
        for of in project.automated(track.id) {
            assert_eq!(project.track_of(of), Some(track.id));
            let points = project.points(of);
            assert!(project.curve(of).is_some());
            if points.is_empty() {
                assert!(
                    matches!(of, crate::Automated::Parameter(..))
                        && track.kind == TrackKind::Instrument
                );
            }
            assert!(points.is_sorted_by_key(|p| (p.tick, p.id)));
            assert!(
                points
                    .iter()
                    .all(|p| of.limit(p.value) == p.value && p.tick >= 0)
            );
        }
    }
    let mut layers = std::collections::BTreeMap::<_, Vec<_>>::new();
    let mut own = Vec::new();
    for clip in project.clips() {
        let kind = project.track(clip.track).unwrap().kind;
        assert_eq!(clip.above, None);
        if kind == TrackKind::Bus {
            assert_eq!(clip.kind, TrackKind::Instrument);
            assert_eq!(clip.sound_from, clip.track);
            assert_eq!(clip.pinned, None);
            assert!(project.played_on(clip.track).next().is_none());
            for track in project.players(clip.track) {
                let played = crate::Clip {
                    above: Some(clip.track),
                    track,
                    sound_from: track,
                    ..clip.clone()
                };
                assert_eq!(project.played(clip.id, track), Some(&played));
                layers.entry(track).or_default().push(played);
            }
        } else {
            assert!(kind.has_clips());
            own.push(clip);
        }
        assert!(project.source(clip.source).is_some());
        if clip.kind == TrackKind::Instrument {
            let written = editor.document().record(clip.id.0).unwrap();
            assert_eq!(written.object(crate::Field::SOURCE), Some(clip.source.0));
        }
        assert!(clip.start >= 0 && clip.length > 0 && clip.end() <= crate::MAX_TIME);
        assert!(clip.source_start < clip.source_end);
        assert!(clip.repeats_until >= clip.end());
        let sections = project.sections(clip);
        assert!(sections.windows(2).all(|pair| pair[0].end <= pair[1].start));
        for section in &sections {
            assert!(clip.source_start <= section.start && section.start < section.end);
            assert!(section.end <= clip.source_end);
            let is_audio = project.recording(section.source).is_some();
            assert!(is_audio == (clip.kind == TrackKind::Audio) || clip.chosen.is_none());
        }
        for pair in project.flex(clip.source).points().windows(2) {
            assert!(pair[0].frame < pair[1].frame && pair[0].heard_at < pair[1].heard_at);
        }
    }
    assert_eq!(project.layers, layers);
    assert!(
        project
            .all_played()
            .eq(own.into_iter().chain(layers.values().flatten()))
    );
}

#[test]
fn midi_fx_slot_limit_order_chords_and_loop_guard() {
    use crate::{Loop, MidiEffect::*};
    let mut e = editor(0);
    let audio = e.audio_track();
    assert!(e.insert_midi_effect(audio, Chord, None).is_err());
    let t = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let c = e.chords(t, 0, BAR);
    let arp = e.insert_midi_effect(t, Arpeggiator, None).unwrap();
    let chord = e.insert_midi_effect(t, Chord, None).unwrap();
    e.set_midi_chord(chord, 60, &[36, 72]).unwrap();
    e.move_slot(chord, t, 0).unwrap();
    let played = e.project().performance(t);
    assert_eq!(
        played.notes.iter().map(|n| n.key).collect::<Vec<_>>(),
        [36, 72, 36, 72]
    );
    assert!(e.move_slot(chord, audio, 0).is_err());
    assert!(e.turn_knobs(arp, &[(3010, Some(1.))]).is_err());
    for (slot, effect) in [(arp, Arpeggiator), (chord, Chord)] {
        let count = effect.presets().len();
        for i in 0..count {
            e.load_midi_preset(slot, i).unwrap();
        }
        assert!(e.load_midi_preset(slot, count).is_err());
    }
    for _ in 0..6 {
        e.insert_midi_effect(t, Velocity, None).unwrap();
    }
    assert!(e.insert_midi_effect(t, Velocity, None).is_err());
    e.loop_clips(&[c], Loop::Until(2 * BAR)).unwrap();
    let before = e.project().clone();
    assert!(e.apply_midi_effects(&[c]).is_err());
    assert_eq!(*e.project(), before);
}

#[test]
fn swing_strength_and_range_select_which_notes_move() {
    let mut e = editor(0);
    let t = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let c = e.add_midi_clip(t, 0, BAR, "Keys").unwrap();
    let s = e.project().clip(c).unwrap().source;
    let ids = e
        .add_notes(s, &[note(180, 40, 60), note(330, 40, 64)])
        .unwrap();
    let mut options = crate::QuantizeOptions {
        swing: 0.6,
        strength: 0.5,
        range: 60,
    };
    e.quantize_notes_with(s, &ids, 200, options).unwrap();
    assert_eq!(e.project().notes(s)[0].start, 210);
    assert_eq!(e.project().notes(s)[1].start, 330);
    options.range = -60;
    e.quantize_notes_with(s, &ids, 200, options).unwrap();
    assert_eq!(e.project().notes(s)[1].start, 365);
}

#[test]
fn midi_fx_render_jobs_hear_the_chord_across_trimmed_overlaps_and_splits() {
    let mut e = editor(0);
    let t = e.synth_track("Organ");
    e.insert_midi_effect(t, crate::MidiEffect::Arpeggiator, None)
        .unwrap();
    let a = e.add_midi_clip(t, BEAT, BAR, "Lower").unwrap();
    let b = e.add_midi_clip(t, BEAT, BAR, "Upper").unwrap();
    for (id, key) in [(a, 60), (b, 67)] {
        let source = e.project().clip(id).unwrap().source;
        e.add_notes(source, &[note(0, BAR, key)]).unwrap();
    }
    e.trim_left(&[(b, 2 * BEAT)]).unwrap();
    let p = e.project();
    let mut notes = vec![];
    for id in [a, b] {
        let clip = p.clip(id).unwrap();
        let job = p.render_job(clip).unwrap();
        assert_eq!(job.recipe, p.recipe_for(clip).unwrap());
        for mut n in job.midi_notes.unwrap() {
            n.start += clip.start - clip.source_start;
            n.end += clip.start - clip.source_start;
            notes.push(n);
        }
    }
    notes.sort_by_key(|n| n.start);
    assert_eq!(notes, p.performance(t).notes);
    assert_eq!(notes[1].key, 60);
    assert_eq!(notes[5].key, 67);
    let recipe = p.recipe_for(p.clip(a).unwrap()).unwrap();
    let other = e.split_clips(&[a], 3 * BEAT).unwrap()[0];
    for id in [a, other] {
        let p = e.project();
        assert_eq!(p.recipe_for(p.clip(id).unwrap()), Some(recipe));
    }
    let before = e.project().performance(t);
    e.apply_midi_effects(&[a, b, other]).unwrap();
    assert_eq!(e.project().performance(t), before);
}

#[test]
fn midi_fx_one_performance_for_overlapping_loop_passes() {
    use crate::playback::MIDI_PART_RUNS;
    let mut e = editor(0);
    let t = e.synth_track("Organ");
    let slot = e
        .insert_midi_effect(t, crate::MidiEffect::Arpeggiator, None)
        .unwrap();
    let short = e.chords(t, 0, BEAT);
    e.loop_clips(&[short], crate::Loop::Until(16 * BAR))
        .unwrap();
    let long = e.add_midi_clip(t, 0, 16 * BAR, "Upper").unwrap();
    let source = e.project().clip(long).unwrap().source;
    e.add_notes(source, &[note(0, 16 * BAR, 72)]).unwrap();
    let jobs = |e: &Editor| e.project().render_jobs(e.me(), |_| true, |_| true);
    MIDI_PART_RUNS.set(0);
    let first = jobs(&e);
    let p = e.project();
    for c in p.clips_on(t) {
        for pass in p.render_passes(c) {
            assert!(p.version_at(c, pass).is_none());
        }
    }
    assert_eq!(MIDI_PART_RUNS.get(), 1);
    let recipe = |e: &Editor| {
        jobs(e)
            .into_iter()
            .find(|j| j.source == source)
            .unwrap()
            .recipe
    };
    let original = first.iter().find(|j| j.source == source).unwrap().recipe;
    e.add_notes(source, &[note(0, BEAT, 67)]).unwrap();
    let changed = recipe(&e);
    assert_ne!(original, changed);
    e.turn_knobs(slot, &[(3001, Some(4.))]).unwrap();
    let tuned = recipe(&e);
    assert_ne!(changed, tuned);
    e.undo(crate::UndoScope::Everything).unwrap();
    assert_eq!(recipe(&e), changed);
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(jobs(&e), first);
    e.redo(crate::UndoScope::Edits).unwrap();
    assert_eq!(recipe(&e), changed);
    e.redo(crate::UndoScope::Everything).unwrap();
    assert_eq!(recipe(&e), tuned);
}

#[test]
fn midi_fx_apply_consumes_only_an_arpeggiators_pedal() {
    use crate::{ControlKind::Controller, MidiEffect::*, NewControl, UndoScope};
    for fx in [Arpeggiator, Chord] {
        let mut e = editor(0);
        let t = e.synth_track("Organ");
        let c = e.chords(t, 0, BAR);
        let source = e.project().clip(c).unwrap().source;
        let pedal = |tick, amount| NewControl::new(tick, Controller(64), amount);
        e.add_controls(source, &[pedal(0, 1.), pedal(3 * BEAT, 0.)])
            .unwrap();
        e.insert_midi_effect(t, fx, None).unwrap();
        let before = e.project().performance(t);
        let controls = e.project().controls(source);
        e.apply_midi_effects(&[c]).unwrap();
        assert_eq!(e.project().performance(t), before);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project().controls(source), controls);
        assert_eq!(e.project().performance(t), before);
    }
}

#[test]
fn midi_fx_trimmed_alias_cancels_the_carried_pedal_only_here() {
    use crate::{ClipTarget, ControlKind::Controller, MidiEffect, NewControl, UndoScope};
    let mut e = editor(0);
    let track = e.synth_track("Organ");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let pedal = |tick, amount| NewControl::new(tick, Controller(64), amount);
    e.add_controls(
        source,
        &[pedal(0, 1.), pedal(2 * BEAT, 0.), pedal(3 * BEAT, 1.)],
    )
    .unwrap();
    let original = e.project().controls(source);
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: BAR,
            }],
            true,
        )
        .unwrap()[0];
    e.trim_left(&[(clip, BEAT)]).unwrap();
    e.trim_right(&[(clip, 3 * BEAT)]).unwrap();
    e.insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    e.apply_midi_effects(&[clip]).unwrap();
    let p = e.project();
    assert_eq!(p.clip(alias).unwrap().source, source);
    assert_eq!(p.controls(source), original);
    let independent = p.clip(clip).unwrap();
    let visible: Vec<_> = p
        .controls(independent.source)
        .iter()
        .map(|c| (c.tick, c.amount))
        .collect();
    assert_eq!(visible, [(0, 1.), (BEAT, 0.), (3 * BEAT, 1.)]);
    let controls = p.performance_of([independent]).controls;
    assert_eq!(controls.last().unwrap().amount, 0.);
    assert!(controls.iter().all(|c| c.tick == BEAT));
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().source, source);
    assert_eq!(e.project().controls(source), original);
}

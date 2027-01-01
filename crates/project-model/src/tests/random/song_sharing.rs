//! Keep one song through edits, network partitions, a restart and a whole undo stack.

use super::*;
use crate::project::value::Birth;
use crate::{DragMode, FadeType, Field, MidiEffect, ObjectId, PitchNote, Placement, Value, Zone};
use std::fs;

fn instrument(e: &mut Editor, number: u16) -> Result<TrackId, EditError> {
    let name = ["Synth", "Drums", "Sampler"][number as usize];
    let track = e.add_track(TrackKind::Instrument, name, None)?;
    let device = Device::Instrument {
        number,
        name: name.into(),
    };
    let slot = e.add_slot(track, device, None, None)?;
    e.set_output_names(slot, &["Main".into(), "Aux".into()])?;
    if number == 2 {
        let zone = e.add_zone(slot, Zone::new(hash(2), 48000))?;
        e.add_round_robin(zone, Zone::new(hash(3), 48000), "Second")?;
    }
    Ok(track)
}

impl Session {
    fn song_action(&mut self, who: usize) -> Result<(), EditError> {
        let action = self.below(132);
        // Reuse the short sessions' gestures, replacing simulated external plug-ins.
        if action < 98 && !matches!(action, 0 | 29 | 31 | 32 | 37 | 72 | 73) {
            return self.perform(who, action);
        }
        let p = self.editors[who].project();
        let tracks: Vec<_> = p.tracks_in_order().iter().map(|t| t.id).collect();
        let slots: Vec<_> = tracks
            .iter()
            .flat_map(|id| p.slots(*id))
            .map(|s| s.id)
            .collect();
        let groups: Vec<_> = p.groups().map(|g| g.id).collect();
        let clips: Vec<_> = p.clips().map(|c| c.id).collect();
        let instruments: Vec<_> = tracks
            .iter()
            .copied()
            .filter(|t| p.instrument(*t).is_some())
            .collect();
        let track = self.pick(&tracks);
        let selected = self.some(&tracks);
        let clip = self.pick(&clips);
        let slot = self.pick(&slots);
        let synth = self.pick(&instruments);
        let group = self.pick(&groups);
        let n = self.below(100);
        let at = self.below(32) as Ticks * BEAT;
        let on = n.is_multiple_of(2);
        let e = &mut self.editors[who];
        let Some(track) = track else {
            return instrument(e, 0).map(drop);
        };
        let effect = Device::BuiltIn(BuiltIn {
            effect: 2,
            name: "Compressor".into(),
        });
        match (action, group, clip, synth, slot) {
            (0 | 98, ..) => {
                instrument(e, (n % 3) as u16)?;
            }
            (29 | 72 | 73, ..) => {
                e.add_slot(track, effect, None, None)?;
            }
            (31, ..) => e.set_side_chain(slot.as_slice(), Some(track))?,
            (32, ..) => e.set_side_chain(slot.as_slice(), None)?,
            (37, _, _, _, Some(id)) => {
                e.replace_slot(id, effect, None)?;
            }
            (99, ..) => e.set_pan(track, n as f64 / 50. - 1.)?,
            (100, ..) => e.mute_tracks(&selected, on)?,
            (101, ..) => e.set_track_colour(track, Some(n as u32))?,
            (102, ..) => {
                e.add_group("Band", 42, &selected)?;
            }
            (103 | 104, Some(g), ..) => {
                if n < 25 {
                    e.set_group_setting(g, Field::GROUP_VOLUME, on)?;
                } else {
                    e.set_group_membership(g, &selected, on)?;
                }
            }
            (105, Some(g), ..) => {
                e.delete_group(g)?;
            }
            (106, ..) => {
                e.add_tempo_point(at, Bpm::new(80. + n as f64))?;
            }
            (107, ..) => e.clear_tempo_from(at)?,
            (108, ..) => e.bend_tempo_start(Some(n as f64 / 100.))?,
            (109, ..) => e.set_clip_gain(clip.as_slice(), n as f64 - 50.)?,
            (110, ..) => e.set_region_reverse(clip.as_slice(), on)?,
            (111, ..) => e.set_region_transpose(clip.as_slice(), n as i32 % 12)?,
            (112, ..) => e.set_region_stretch(clip.as_slice(), n as f64 + 50.)?,
            (113, ..) => match n % 4 {
                0 => e.set_clip_colour(clip.as_slice(), Some(n as u32))?,
                1 => e.set_fade_curve(clip.as_slice(), on, n as i8 - 50)?,
                2 => e.set_fade_type(clip.as_slice(), FadeType::EqP)?,
                _ => e.set_region_fine_tune(clip.as_slice(), n as i32 - 50)?,
            },
            (114, ..) => e.set_track_flex(track, Some(FlexMode::Pitch))?,
            (115 | 116, _, Some(c), ..) => {
                let note = PitchNote::new(0, 24000, 6050);
                if on {
                    e.shift_pitch(c, &[note], n as i32)?;
                } else {
                    e.split_pitch_note(c, note, 12000)?;
                }
            }
            (117, ..) => e.apply_midi_effects(clip.as_slice())?,
            (118..=120, _, _, Some(t), ..) => {
                let fx = [
                    MidiEffect::Chord,
                    MidiEffect::Velocity,
                    MidiEffect::Transposer,
                ][n % 3];
                e.insert_midi_effect(t, fx, None)?;
            }
            (121, _, _, Some(t), ..) => {
                e.add_output_bus(t)?;
            }
            (122, _, _, Some(t), ..) => {
                e.remove_output_bus(t)?;
            }
            (123, _, _, _, Some(s)) => {
                e.duplicate_slot(s, track, 0)?;
            }
            (124, _, _, _, Some(s)) => {
                e.move_slot(s, track, 0)?;
            }
            (125, ..) => {
                e.write_ride(
                    Automated::Pan(track),
                    &[(at, -0.5), (at + BEAT, 0.8)],
                    0.,
                    BEAT,
                )?;
            }
            (126, _, Some(c), ..) => {
                let source = e.project().clip(c).unwrap().source;
                let notes: Vec<_> = e.project().notes(source).iter().map(|n| n.id).collect();
                match n % 4 {
                    0 => e.quantize_notes(source, &notes, BEAT / 2, 0.9)?,
                    1 => e.change_velocity(source, &notes, n as i32 - 50)?,
                    2 => e.resize_notes(source, &notes, BEAT / 2)?,
                    _ => {
                        let mode = if n < 40 {
                            DragMode::NoOverlap
                        } else {
                            DragMode::XFade
                        };
                        e.drag_regions_with_automation(
                            &[ClipTarget {
                                clip: c,
                                track,
                                start: at,
                            }],
                            n < 50,
                            false,
                            mode,
                            &|_, _| None,
                        )?;
                    }
                }
            }
            (127, ..) => e.rename_project(NAMES[n % 3])?,
            (128, ..) => {
                e.add_send_to_new_bus(track, "Room")?;
            }
            (129.., ..) => {
                e.set_agent(Some(Agent {
                    name: "Arrange".into(),
                    task: n as u64,
                }));
                let result = e.group("Tidy", |e| {
                    e.rename_track(track, "Lead")?;
                    e.rename_clips(clip.as_slice(), "Line")
                });
                e.set_agent(None);
                result?;
            }
            _ => {}
        }
        Ok(())
    }

    fn upload(&mut self, who: usize) {
        let changes = self.editors[who].take_outgoing();
        self.store_changes(who, changes);
    }

    fn store_changes(&mut self, who: usize, changes: Vec<Change>) {
        let first = self.changes.len();
        self.publish(who, changes);
        for (i, change) in self.changes.iter().enumerate().skip(first) {
            self.editors[who]
                .acknowledged(change.id, i as u64 + 1)
                .unwrap();
        }
    }

    /// One of them is online for a moment. Without `settles` the changes only meet, in any order.
    /// With it they come in the order of the server, and what cannot stand is taken back, as in
    /// a session.
    fn meet(&mut self, who: usize, all: bool, settles: bool) {
        self.upload(who);
        if !settles {
            return self.deliver(who, all);
        }
        let mut missing = std::mem::take(&mut self.missing[who]);
        missing.sort_unstable();
        let missing = missing.into_iter();
        let arriving = missing.map(|index| (index as u64 + 1, self.changes[index].clone()));
        self.editors[who].receive(arriving).unwrap();
        self.editors[who].settle_crossings().unwrap();
        self.upload(who);
    }

    fn exchange(&mut self, settles: bool) {
        for who in 0..3 {
            self.upload(who);
        }
        let mut is_quiet = false;
        for _ in 0..20 {
            let before = self.changes.len();
            for who in 0..3 {
                self.meet(who, true, settles);
            }
            is_quiet = self.changes.len() == before;
            if is_quiet {
                break;
            }
        }
        assert!(is_quiet, "they never come to an end");
        let history = self.editors[0].history();
        for who in 0..3 {
            let e = &self.editors[who];
            assert_eq!(e.seen(), self.changes.len() as u64);
            assert_eq!(e.document(), self.editors[0].document());
            assert_eq!(e.project(), self.editors[0].project());
            assert!(e.history() == history, "history differs for {who}");
            check(e);
        }
        self.check_result();
    }

    fn restart(&mut self) {
        for (who, old) in self.editors.iter_mut().enumerate() {
            let path = old.folder().unwrap().path().to_owned();
            let document = old.document().clone();
            let history = old.history();
            let project = old.project().clone();
            let seen = old.seen();
            // Release the folder lock before asking another editor to open it.
            *old = editor(who);
            let (opened, repaired) = Editor::open(&path, person(who)).unwrap();
            assert_eq!(repaired, None);
            assert_eq!(opened.me(), person(who).id);
            assert_eq!(opened.document(), &document);
            assert_eq!(opened.project(), &project);
            assert_eq!(opened.seen(), seen);
            assert!(opened.unsent().next().is_none());
            assert!(
                opened.history() == history,
                "history changed on reopen for {who}"
            );
            *old = opened;
        }
    }
}

fn explained(error: EditError) {
    assert!(!matches!(error, EditError::Disk(_)), "{error}");
    match &error {
        EditError::UndoBlocked {
            label, who, what, ..
        } => {
            for detail in [label, who, what] {
                assert!(!detail.trim().is_empty(), "{error:?}");
            }
        }
        EditError::Locked {
            owner_name,
            what,
            advice,
            ..
        } => {
            for detail in [owner_name.as_str(), what, advice] {
                assert!(!detail.trim().is_empty(), "{error:?}");
            }
        }
        _ => {}
    }
    assert!(!error.to_string().trim().is_empty(), "{error:?}");
}

/// Whether somebody sees or hears it. A track takes its regions along without a word about them.
fn is_in_song(e: &Editor, id: ObjectId) -> bool {
    let record = e.document().record(id);
    let is_clip = e.birth(id) == Some(&Birth::Clip);
    record.is_some_and(|it| !it.is_deleted())
        && (!is_clip || e.project().clip(ClipId(id)).is_some())
}

/// Undoes all that this person has done. What somebody else has written last stays as it is.
///
/// Only what comes back into the song with this can be at another time: it is where its section
/// is now, see “Undo and history” in docs/en/development/project-model.md. Whether that is the
/// right place, other tests ask, such as `what_comes_back_is_in_its_section_also_with_a_whole_track`.
fn undo_all(e: &mut Editor) {
    let before = e.document().clone();
    let objects = before.objects().map(|(id, _)| id);
    let away: HashSet<_> = objects.filter(|id| !is_in_song(e, *id)).collect();
    let others: HashSet<_> = e
        .history()
        .iter()
        .filter(|step| {
            (step.author.person != e.me() || step.author.agent.is_some())
                && matches!(
                    step.kind,
                    ChangeKind::Edit | ChangeKind::Mixer | ChangeKind::Plugin
                )
        })
        .map(|step| step.id)
        .collect();
    loop {
        match e.undo(UndoScope::Everything) {
            Ok(_) => {}
            Err(EditError::NothingToUndo) => break,
            Err(err @ EditError::UndoBlocked { .. }) => {
                explained(err);
                e.skip_undo(UndoScope::Everything);
            }
            Err(err) => panic!("{err}"),
        }
    }
    let after = e.document();
    let place = |document: &crate::Document, id| match document.value(id, Field::PLACEMENT) {
        Value::Placement(place) => Some(*place),
        _ => None,
    };
    for (object, record) in before.objects() {
        let has_come_back = away.contains(&object) && is_in_song(e, object);
        for (field, entry) in record.entries() {
            let now = after.value(object, field);
            if !others.contains(&entry.stamp) || *now == entry.value {
                continue;
            }
            let has_only_moved = match (&entry.value, now) {
                (Value::Placement(old), Value::Placement(new)) => {
                    Placement { at: new.at, ..*old } == *new
                }
                // The end of its loop goes along with a region, but not if this person had put
                // the region there and takes that back, too.
                (Value::Loop(Loop::Until(old)), Value::Loop(Loop::Until(new))) => {
                    let at = [&before, after].map(|it| place(it, object).unwrap().at);
                    let placed = before.entry(object, Field::PLACEMENT);
                    let is_mine = placed.is_some_and(|entry| !others.contains(&entry.stamp));
                    is_mine || new - old == at[1] - at[0]
                }
                (_, Value::Integer(_)) => field == Field::START,
                _ => false,
            };
            assert!(
                has_come_back && has_only_moved,
                "{object:?} {field:?}: {:?} is {now:?}",
                entry.value
            );
        }
    }
}

fn song(seed: u64, steps: usize, settles: bool) {
    eprintln!("song seed {seed}, settles: {settles}");
    let mut s = Session::empty(SplitMix64(seed), 3);
    let root = std::env::temp_dir().join(format!("moss-song-{}-{seed}", std::process::id()));
    // An earlier process with the same number may have left one behind.
    let _ = fs::remove_dir_all(&root);
    fs::create_dir(&root).unwrap();
    for (who, name) in NAMES.iter().take(3).enumerate() {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        let e = &mut s.editors[who];
        e.save_as(&dir.join("Song.moss")).unwrap();
        let initial = e.unsent().cloned().collect();
        s.store_changes(who, initial);
        let e = &mut s.editors[who];
        let synth = instrument(e, who as u16).unwrap();
        e.chords(synth, 0, BAR);
        let audio = e.audio_track();
        e.add_recording(audio, two_bars(who as u8), 0, 0, "Voice")
            .unwrap();
        e.add_send_to_new_bus(audio, "Room").unwrap();
    }
    s.exchange(settles);
    for step in 1..=steps {
        let who = s.below(3);
        let result = match s.below(64) {
            0..=3 => {
                s.is_online[who] ^= true;
                Ok(())
            }
            4..=9 => s.editors[who].undo(UndoScope::Everything).map(drop),
            10..=12 => s.editors[who].redo(UndoScope::Everything).map(drop),
            13 => {
                let history = s.editors[who].history();
                let id = history[s.below(history.len())].id;
                s.editors[who].go_back_to(id)
            }
            _ => s.song_action(who),
        };
        if let Err(error) = result {
            explained(error);
        }
        check_lists(s.editors[who].project());
        if s.is_online[who] {
            s.meet(who, false, settles);
            check_lists(s.editors[who].project());
        }
        if step % 100 == 0 {
            s.exchange(settles);
        }
    }
    // Leave one independent, visible edit each, even if Go Back just
    // removed everything or the next old undo will be blocked.
    let markers: Vec<_> = s
        .editors
        .iter_mut()
        .enumerate()
        .map(|(i, e)| e.group(NAMES[i], |e| e.add_marker(BAR, NAMES[i])).unwrap())
        .collect();
    s.exchange(settles);
    s.restart();
    for (i, e) in s.editors.iter().enumerate() {
        assert_eq!(e.undo_label(UndoScope::Everything), Some(NAMES[i]));
    }
    let who = s.below(3);
    undo_all(&mut s.editors[who]);
    s.exchange(settles);
    s.restart();
    for (i, id) in markers.iter().enumerate() {
        let present = s.editors[who]
            .project()
            .markers()
            .iter()
            .any(|m| m.id == *id);
        assert_eq!(present, i != who);
    }
    drop(s);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn three_copies_of_a_song() {
    song(42, 2_000, false);
}

/// Two seeds of the first 1,500 are known to fail:
/// * 57 while the changes only meet: after a Go Back that crosses a move of sections, the undo
///   of an older new section moves what is in the song, too. It stays in its section.
/// * 884 as in a session, before any undo of this test: two have cut the same region, and what
///   conflicts/split_regions.rs then does to the parts leaves one without a place.
#[test]
#[ignore = "long random sessions; set MOSS_SONG_SEED and MOSS_SEEDS to replay a range"]
fn long_songs() {
    let first = std::env::var("MOSS_SONG_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let count = std::env::var("MOSS_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    for seed in first..first + count {
        for settles in [false, true] {
            song(seed, 3000, settles);
        }
    }
}

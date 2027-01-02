//! Random sessions: two to four people edit the same project, are offline for a
//! long time, and get the changes of the others in any order and more than once.
//! The seeds are fixed. To look for more, set `MOSS_SEEDS` and optionally `MOSS_SEEDS_FROM`.

mod alternatives;
mod concurrent_edits;
mod partial_undo;
mod single_actions;
mod song_sharing;
mod stack_regions;
mod templates;
mod wave_synth;
mod whole_undo;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;

use super::*;
use crate::demo::SplitMix64;
use crate::{
    Agent, Automated, Bend, Bpm, BuiltIn, ChangeId, ChangeKind, Clip, ClipTarget, ControlKind,
    EditError, FlexMode, FlexPoint, Loop, Motion, NewControl, NewMidiTake, NewTake, NewTakes,
    OverlappingAudio, Point, SendId, Stroke, Tap, TimeSignature, UndoScope,
};

fn seed_range(count: u64) -> std::ops::Range<u64> {
    let first = std::env::var("MOSS_SEEDS_FROM")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    first..first + count
}

struct Session {
    rng: SplitMix64,
    editors: Vec<Editor>,
    /// Everything that was ever sent, and who has not got it yet.
    changes: Vec<Change>,
    missing: Vec<Vec<usize>>,
    is_online: Vec<bool>,
    /// Now and then, a change comes that nobody can have made.
    is_struck: bool,
}

fn some_bend(motion: Motion, number: usize) -> Bend {
    match motion {
        Motion::Step => Bend::STRAIGHT,
        _ => Bend::new((number % 5) as f64 / 2.0 - 1.0).unwrap(),
    }
}

/// What people do in the mixer.
fn mix(
    e: &mut Editor,
    action: usize,
    number: usize,
    tick: Ticks,
    [strip, bus]: [Option<TrackId>; 2],
    send: Option<SendId>,
    curve: Option<Automated>,
) -> Result<(), EditError> {
    let Some(strip) = strip else {
        return Ok(());
    };
    let value = (number % 41) as f64 / 10.0 - 2.0;
    match (action, bus, send, curve) {
        (59, None, ..) => drop(e.add_track(TrackKind::Bus, "", None)?),
        (59, Some(bus), ..) if number.is_multiple_of(4) => e.delete_tracks(&[bus])?,
        (59, ..) => drop(e.group_into_bus(&[strip], "Group")?),
        (60 | 61, Some(bus), ..) => e.set_output(&[strip], bus)?,
        (62, ..) => e.set_output(&[strip], TrackId::OUTPUT)?,
        (63 | 64, Some(bus), ..) => drop(e.add_send(strip, bus)?),
        (65, Some(bus), Some(send), _) => match number % 5 {
            0 => e.remove_send(send)?,
            1 => e.set_send_level(send, value)?,
            2 => e.set_send_tap(send, Tap::PreFader)?,
            3 => e.bypass_send(send, number.is_multiple_of(2))?,
            _ => e.set_send_target(send, bus)?,
        },
        (66, _, Some(send), _) => drop(e.add_points(Automated::Level(send), &[(tick, value)])?),
        (67, ..) => {
            let of = [Automated::Volume, Automated::Pan, Automated::Mute][number % 3](strip);
            e.add_points(of, &[(tick, value), (tick + BAR, -value)])?;
        }
        (68, .., Some(curve)) => {
            let points = e.project().points(curve);
            let some = points.iter().skip(number % 3).step_by(2);
            let moved: Vec<_> = some
                .map(|point| Point {
                    tick: (point.tick + tick - 4 * BAR).max(0),
                    value: -point.value,
                    bend: some_bend(curve.motion(), number),
                    ..*point
                })
                .collect();
            match number % 4 {
                0 => {
                    let ids: Vec<_> = moved.iter().map(|point| point.id).collect();
                    e.delete_points(curve, &ids)?;
                }
                1 => e.change_points(curve, &moved, "Change Automation")?,
                _ => e.move_points(curve, &moved)?,
            }
        }
        (69, .., Some(curve)) => {
            let drawn = [(tick, value), (tick + BEAT, -value)];
            e.write_automation(curve, tick..tick + BAR, &drawn, value)?;
        }
        (70, ..) => {
            let device = Device::BuiltIn(BuiltIn {
                effect: (number % 3) as u16,
                name: "EQ".into(),
            });
            let slot = e.add_slot(strip, device, Some(number % 3), None)?;
            e.turn_knobs(slot, &[(number as u16 % 4, Some(value))])?;
            let knob = Automated::Knob(slot, number as u16 % 4);
            if number.is_multiple_of(5) {
                e.add_points(knob, &[(tick, 0.5)])?;
            }
        }
        (72 | 73, ..) => {
            let slot = e.add_slot(strip, plugin("Chorus", false), Some(number % 2), None)?;
            e.add_points(
                Automated::Parameter(slot, 7),
                &[(tick, value), (tick + 1, -value)],
            )?;
        }
        (74, .., Some(curve)) => {
            e.thin_automation(&[curve], 0.002)?;
        }
        (75, .., Some(Automated::Parameter(slot, _))) => e.move_slot(slot, strip, 0)?,
        (71, .., Some(curve)) if number.is_multiple_of(3) => e.delete_automation(&[curve])?,
        (71, ..) => match number % 4 {
            0 => e.ignore_automation(&[strip], number.is_multiple_of(8))?,
            1 => e.set_volume(strip, value)?,
            _ => e.show_in_tracks(&[strip], number.is_multiple_of(3))?,
        },
        _ => {}
    }
    Ok(())
}

/// Regions that are locked together play the same moment of the pass at any time, as far
/// as their files go.
fn assert_in_phase(e: &Editor, clip: ClipId) {
    let project = e.project();
    let of = |id| {
        let source = project.clip(id).unwrap().source;
        let frames = project.recording(source).unwrap().frames;
        (project.flex(source), frames as f64)
    };
    for other in e.quantize_partners(clip).unwrap_or_default() {
        let ((a, long), (b, short)) = (of(clip), of(other));
        for heard in (0..600_000).step_by(5_000) {
            let (x, y) = (a.frame_at(heard as f64), b.frame_at(heard as f64));
            // Flex can delay the last hit. Its extrapolated file position then
            // still fits, even after the shorter microphone has stopped playing.
            let end = long.min(short);
            let is_in_both = (heard as f64) < end && x.min(y) < end;
            assert!(
                !is_in_both || (x - y).abs() <= 1.0,
                "{x} and {y} at {heard}"
            );
        }
    }
}

impl Session {
    fn new(seed: u64) -> Self {
        let mut rng = SplitMix64(seed);
        let count = 2 + rng.below(3) as usize;
        Self::with_people(seed, rng, count)
    }

    fn with_people(seed: u64, rng: SplitMix64, count: usize) -> Self {
        let mut session = Self::empty(rng, count);
        // Start some sessions with a shared comp. Otherwise most edits of
        // takes miss because the chosen region has no folder yet.
        if seed.is_multiple_of(3) {
            let e = &mut session.editors[0];
            let track = e.audio_track();
            let passes = [0.0, 384_000.0].map(|frame| NewTake {
                start: 0,
                end: 4 * BAR,
                frame,
            });
            let new = NewTakes {
                file: hash(42),
                frames: 768_000,
                bpm: e.project().bpm(),
                takes: passes.into(),
            };
            let clip = e.record_takes(track, &new, "Voice").unwrap()[0];
            e.new_comp(clip).unwrap();
            for name in ["Intro", "Verse", "Chorus"] {
                e.add_song_section(name, BAR).unwrap();
            }
            e.add_marker(BAR, "Start").unwrap();
        }
        // Others with two microphones that Quantize Locked keeps in phase.
        if seed % 3 == 1 {
            let e = &mut session.editors[0];
            let tracks = [0, 1].map(|microphone| {
                let track = e.audio_track();
                let new = NewTakes {
                    file: hash(42 + microphone),
                    frames: 600_000 - u64::from(microphone) * 1_000 * (seed % 7),
                    bpm: e.project().bpm(),
                    takes: vec![NewTake {
                        start: 0,
                        end: 4 * BAR,
                        frame: 0.0,
                    }],
                };
                e.record_takes(track, &new, "Drums").unwrap();
                track
            });
            let group = e.add_group("Kit", 1, &tracks).unwrap();
            e.set_group_setting(group, crate::Field::GROUP_QUANTIZE_LOCKED, true)
                .unwrap();
        }
        if seed % 3 < 2 {
            session.send(0);
            for who in 1..count {
                session.deliver(who, true);
            }
        }
        session
    }

    fn empty(rng: SplitMix64, count: usize) -> Self {
        Self {
            rng,
            editors: (0..count).map(editor).collect(),
            changes: Vec::new(),
            missing: vec![Vec::new(); count],
            is_online: vec![true; count],
            is_struck: false,
        }
    }

    fn below(&mut self, n: usize) -> usize {
        self.rng.below(n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())])
    }

    /// A few of them, without repetition.
    fn some<T: Copy>(&mut self, items: &[T]) -> Vec<T> {
        let mut chosen: Vec<_> = items.to_vec();
        chosen.retain(|_| self.rng.below(3) == 0);
        chosen.extend(if chosen.is_empty() {
            self.pick(items)
        } else {
            None
        });
        chosen
    }

    /// Any of the things that people do. Most errors are fine, such as a lock.
    fn act(&mut self, who: usize) -> Result<(), EditError> {
        let action = self.below(110);
        self.perform(who, action)
    }

    fn perform(&mut self, who: usize, action: usize) -> Result<(), EditError> {
        let project = self.editors[who].project();
        let clips: Vec<_> = project.clips().map(|clip| clip.id).collect();
        let tracks: Vec<_> = project.tracks_in_order().iter().map(|t| t.id).collect();
        let slots: Vec<_> = (tracks.iter())
            .flat_map(|track| project.slots(*track))
            .map(|slot| slot.id)
            .collect();
        let buses: Vec<_> = project.buses().iter().map(|bus| bus.id).collect();
        let strips: Vec<_> = project.strips_in_order().iter().map(|t| t.id).collect();
        let sends: Vec<_> = (strips.iter())
            .flat_map(|strip| project.sends(*strip))
            .map(|send| send.id)
            .collect();
        let curves: Vec<_> = (strips.iter())
            .flat_map(|strip| project.automated(*strip))
            .collect();
        let stacks: Vec<_> = tracks
            .iter()
            .copied()
            .filter(|&id| project.stack_kind(id).is_some())
            .collect();

        if action >= 98 {
            return self.harmony(who, action);
        }
        if action >= 90 {
            let selected = self.some(&tracks);
            let parent = self.pick(&stacks);
            let e = &mut self.editors[who];
            use crate::StackKind::*;
            match (action, parent) {
                (90, _) => drop(e.create_track_stack(&selected, Folder, "")?),
                (91, _) => drop(e.create_track_stack(&selected, Summing, "")?),
                (92, _) => e.move_tracks_to(&selected, parent, None)?,
                (93, _) => e.move_tracks_to(&selected, None, None)?,
                (94, Some(id)) => drop(e.flatten_track_stack(id)?),
                (95, Some(id)) => drop(e.convert_folder_stack(id)?),
                (96, Some(id)) if tracks.len() < 40 => drop(e.duplicate_track(id, |_| true)?),
                (97, Some(id)) => e.delete_tracks(&[id])?,
                _ => {}
            }
            return Ok(());
        }
        if action >= 76 {
            return self.arrange(who, action);
        }
        let tick = self.rng.below(40) as Ticks * BEAT + self.rng.below(3) as Ticks * 77;
        let (clip, track) = (self.pick(&clips), self.pick(&tracks));
        let few = self.some(&clips);
        let number = self.below(1_000);
        let targets: Vec<_> = (few.iter())
            .map(|clip| ClipTarget {
                clip: *clip,
                track: self.pick(&tracks).unwrap_or(TrackId::from_raw(0)),
                start: self.rng.below(60) as Ticks * BEAT,
            })
            .collect();
        let (bus, strip) = (self.pick(&buses), self.pick(&strips));
        let (send, automated) = (self.pick(&sends), self.pick(&curves));
        let slot = self.pick(&slots);
        let name = NAMES[number % 4];
        let e = &mut self.editors[who];
        let source = clip.and_then(|clip| Some(e.project().clip(clip)?.source));
        let notes: Vec<_> = source.map_or(Vec::new(), |source| {
            let notes = e.project().notes(source);
            (notes.iter().map(|note| note.id))
                .filter(|note| note.raw() as usize % 3 == number % 3)
                .collect()
        });
        if action >= 59 {
            return mix(e, action, number, tick, [strip, bus], send, automated);
        }
        match (action, clip, track, slot, source) {
            (0, ..) => drop(e.synth_track(["Serum", "Korg"][number % 2])),
            (1, ..) => drop(e.add_track(TrackKind::Audio, "", track)?),
            (2, _, Some(track), ..) if number.is_multiple_of(3) => e.delete_tracks(&[track])?,
            (3, _, Some(track), ..) => e.move_tracks(&[track], tracks.first().copied())?,
            (4, _, Some(track), ..) => e.rename_track(track, name)?,
            (5, _, Some(track), ..) => e.set_volume(track, number as f64 / -20.0)?,
            (6 | 7, _, Some(track), ..) => {
                let clip = e.add_midi_clip(track, tick, 2 * BAR, name)?;
                let source = e.project().clip(clip).map(|clip| clip.source);
                let notes = [note(0, BAR, 60), note(BEAT, BAR, 60), note(BAR, BEAT, 64)];
                if let Some(source) = source {
                    e.add_notes(source, &notes)?;
                    if let Some(slot) = e.project().instrument(track) {
                        e.add_points(
                            Automated::Parameter(slot.id, 3),
                            &[(tick, 0.25), (tick + BEAT, 0.5)],
                        )?;
                    }
                }
            }
            (8 | 9, _, Some(track), ..) => {
                let recording = NewRecording {
                    bpm: number.is_multiple_of(2).then_some(Bpm::new(100.0).unwrap()),
                    follow_tempo: number.is_multiple_of(3),
                    beat_zero: number as i64 * 10,
                    ..two_bars(number as u8)
                };
                e.add_recording(track, recording, tick, tick, name)?;
            }
            (10..=12, ..) => e.move_clips(&targets)?,
            (13, ..) => drop(e.copy_clips(&targets, false)?),
            (14, ..) => drop(e.copy_clips(&targets, true)?),
            (15, Some(clip), ..) => {
                let (start, end) = e.span(clip);
                e.trim_left(&[(clip, (start + end) / 2 - tick / 8)])?;
            }
            (16, Some(clip), ..) => {
                let (start, end) = e.span(clip);
                e.trim_right(&[(clip, (start + end) / 2 + tick / 8)])?;
            }
            (17 | 18, Some(clip), ..) => {
                let (start, end) = e.span(clip);
                e.split_clips(&[clip], (start + end) / 2)?;
            }
            (19, ..) => drop(e.join_clips(&few)?),
            (20, ..) => e.delete_clips(&few)?,
            (21, ..) => {
                let looped = [Loop::Off, Loop::UntilNext, Loop::Until(tick)][number % 3];
                e.loop_clips(&few, looped)?;
            }
            (22, ..) => e.mute_clips(&few, number.is_multiple_of(2))?,
            (23, Some(clip), ..) => e.set_clip_fades(&[clip], number as f64, 5.0)?,
            (24, Some(_), _, _, Some(source)) => {
                e.add_notes(source, &[note(tick, BEAT, number as u8 % 128)])?;
                let control = NewControl {
                    hold: Default::default(),
                    tick,
                    kind: if number.is_multiple_of(3) {
                        ControlKind::Parameter {
                            plugin: crate::PluginKey::Vst3([7; 16]),
                            nth: 0,
                            parameter: 3,
                        }
                    } else {
                        ControlKind::Controller(64)
                    },
                    amount: (number % 2) as f32,
                    bend: Default::default(),
                };
                e.add_controls(source, &[control])?;
            }
            (25, Some(_), _, _, Some(source)) => e.move_notes(source, &notes, BEAT, 1)?,
            (26, Some(_), _, _, Some(source)) => e.delete_notes(source, &notes)?,
            (27, ..) => e.set_bpm(Bpm::new(60.0 + (number % 5) as f64 * 20.0).unwrap())?,
            (28, ..) => {
                let signature = TimeSignature::new(1 + (number % 7) as u8, 4);
                e.set_signature(tick / BAR * BAR, signature)?;
            }
            (29, _, Some(track), ..) => {
                let device = plugin(["EQ", "Delay"][number % 2], false);
                e.add_slot(track, device, Some(number % 3), None)?;
            }
            (30, _, _, Some(slot), _) => e.remove_slot(slot)?,
            (31, _, _, Some(slot), _) => e.take_over_slots(&[slot])?,
            (32, _, _, Some(slot), _) if number.is_multiple_of(2) => {
                e.set_first_state(slot, hash(number as u8))?;
            }
            (32, _, _, Some(slot), _) => e.set_slot_state(slot, hash(number as u8))?,
            (33, ..) => e.make_independent(&few)?,
            (34, ..) => e.set_follow_tempo(&few, number.is_multiple_of(2))?,
            (35, _, Some(track), ..) => {
                e.duplicate_track(track, |_| !number.is_multiple_of(3))?;
            }
            (36, _, _, Some(slot), _) => e.bypass_slot(slot, number.is_multiple_of(2))?,
            (37, _, _, Some(slot), _) => {
                let is_instrument = e.project().slot(slot).unwrap().device.is_instrument();
                e.replace_slot(slot, plugin("New", is_instrument), None)?;
            }
            (38, Some(clip), ..) => {
                let version = e.render(clip);
                let version = version.filter(|_| number.is_multiple_of(2));
                e.pin_version(clip, version)?;
            }
            (39, _, _, _, Some(source)) => {
                let kind = ControlKind::Parameter {
                    plugin: crate::PluginKey::Vst3([7; 16]),
                    nth: 0,
                    parameter: 3,
                };
                let ids: Vec<_> = e.project().controls(source).iter().map(|c| c.id).collect();
                match number % 7 {
                    0 => e.delete_control_kind(source, kind)?,
                    1 => {
                        e.thin_controls(source, kind, 0.002)?;
                    }
                    2 => e.move_controls(source, &ids, BEAT, -0.2)?,
                    3 => e.draw_controls(
                        source,
                        ControlKind::PitchBend,
                        tick..tick + BAR,
                        &[
                            (tick, 0.5, Default::default()),
                            (tick + BEAT, -0.5, Default::default()),
                        ],
                    )?,
                    4 => {
                        let first = e.project().controls(source).first().copied();
                        let moved = first.map(|c| crate::Control { tick, ..c });
                        e.place_controls(source, moved.as_slice(), "Move")?;
                    }
                    _ => e.write_controls(
                        source,
                        kind,
                        tick..tick + BAR,
                        &[(tick, 0.8), (tick + BEAT, 0.2)],
                        0.5,
                    )?,
                }
            }
            (40 | 41, _, Some(track), ..) => {
                let into = clip.filter(|_| !number.is_multiple_of(3));
                let played = [note(tick, BAR, 62), note(tick + BAR, BEAT, 64)];
                let pedal = NewControl::new(tick, ControlKind::Controller(64), 1.0);
                if number.is_multiple_of(2) {
                    // So few numbers that the parts of different recordings meet.
                    let edge = |n: u128| Some(crate::ObjectId::from_raw(1 + n % 3));
                    let i = tick as u128 / 7;
                    let hold = crate::Hold {
                        from: edge(i),
                        to: edge(i + 1),
                    };
                    let held = |start, length, key| NewNote {
                        hold,
                        ..note(start, length, key)
                    };
                    let pass = |key| NewMidiTake {
                        start: tick,
                        end: tick + 2 * BAR,
                        notes: vec![held(tick, BAR, key), held(tick + BAR, BEAT, key + 2)],
                        controls: vec![NewControl { hold, ..pedal }],
                        ..Default::default()
                    };
                    let takes = [pass(62), pass(65), pass(68)];
                    let count = 1 + number / 2 % 3;
                    e.record_midi_takes(track, into, &takes[..count], Some(number % count))?;
                } else {
                    e.record_midi(track, into, tick, tick + 2 * BAR, &played, &[pedal])?;
                }
            }
            (42, _, Some(track), ..) => {
                let modes = [None, Some(FlexMode::Slicing), Some(FlexMode::Polyphonic)];
                e.set_track_flex(track, modes[number % 3])?;
            }
            (43 | 44, Some(clip), _, _, Some(source)) => {
                let frame = number as i64 * 190;
                let heard = e.project().flex(source).heard_at(frame as f64) as i64;
                let point = FlexPoint::new(frame, heard + tick / 100 - 3_000);
                e.flex(clip, &[point], "Move Flex Marker")?;
                if !self.is_struck {
                    assert_in_phase(e, clip);
                }
            }
            (45, Some(clip), _, _, Some(source)) => {
                let map = e.project().flex(source);
                let frames = map.points().iter().map(|point| point.frame);
                let frames: Vec<_> = frames.skip(number % 3).step_by(2).collect();
                match number % 4 {
                    0 => {
                        e.reset_flex(&few)?;
                        let few = few.iter().filter(|_| !self.is_struck);
                        few.for_each(|&clip| assert_in_phase(e, clip));
                    }
                    1 => drop(e.slice_clip(clip, &frames)?),
                    _ => e.delete_flex_markers(clip, &frames)?,
                }
            }
            (46, Some(clip), ..) => {
                let hits: Vec<_> = (0..8).map(|i| i * 24_000 + number as i64 * i).collect();
                e.quantize_audio(clip, &hits, BEAT / 2, (number % 3) as f64 / 2.0)?;
            }
            (47..=49, _, Some(track), ..) => {
                // Passes of a cycle of two bars, or one take that goes over its end.
                let start = tick / BAR * BAR;
                let cycle = |pass: i64| NewTake {
                    start,
                    end: start + 2 * BAR - (pass / 2) * BEAT,
                    frame: pass as f64 * 192_000.0,
                };
                let single = NewTake {
                    start: tick,
                    end: tick + BAR + number as Ticks * 40,
                    frame: number as f64 - 400.0,
                };
                let takes = match number % 4 {
                    0 => vec![single],
                    passes => (0..passes as i64).map(cycle).collect(),
                };
                let new = NewTakes {
                    file: hash(number as u8),
                    frames: 600_000,
                    bpm: match number.is_multiple_of(5) {
                        true => Bpm::new(100.0).unwrap(),
                        false => e.project().bpm(),
                    },
                    takes,
                };
                let overlapping = match number % 3 {
                    0 => OverlappingAudio::NewRegion,
                    _ => OverlappingAudio::TakeFolder,
                };
                e.record_takes_over(track, &new, name, &new.bpm.into(), overlapping)?;
            }
            (50..=52 | 57 | 58, Some(clip), ..) => {
                let Some(folder) = e.project().takes_of(e.project().clip(clip).unwrap()) else {
                    return Ok(());
                };
                let choices: Vec<_> = folder.choices().collect();
                let choice = choices[number % choices.len()];
                let take = folder.takes[number % folder.takes.len()].id;
                let start = folder.start + tick / 4;
                match action {
                    50 => e.choose_take(clip, choice)?,
                    51 => e.delete_take(choice)?,
                    57 => e.rename_take(choice, name)?,
                    58 => {
                        let start = e.span(clip).0;
                        let new = NewTakes {
                            file: hash(number as u8),
                            frames: 600_000,
                            bpm: e.project().bpm(),
                            takes: vec![NewTake {
                                start,
                                end: start + BAR,
                                frame: 0.0,
                            }],
                        };
                        let track = e.project().clip(clip).unwrap().track;
                        e.record_takes(track, &new, name)?;
                    }
                    _ => {
                        let stroke = |start, take| Stroke {
                            start,
                            end: start + BAR,
                            take,
                        };
                        let silence = stroke(start + BAR / 2, None);
                        let strokes = [stroke(start, Some(take)), silence];
                        e.comp(clip, &strokes[..1 + number / 2 % 2])?;
                    }
                }
            }
            (53, Some(clip), ..) => match number % 3 {
                0 => drop(e.new_comp(clip)?),
                1 => drop(e.unpack_takes(clip, number.is_multiple_of(2))?),
                _ => drop(e.flatten_takes(&few)?),
            },
            (54..=56, ..) => drop(e.pack_takes(&few)?),
            (39, ..) => {
                e.set_agent(Some(Agent {
                    task: 1,
                    name: "Claude".into(),
                }));
                let done = e.group("Tidy up", |e| {
                    e.rename_clips(&few, name)?;
                    e.move_clips(&targets)
                });
                e.set_agent(None);
                done?;
            }
            _ => {}
        }
        Ok(())
    }

    fn harmony(&mut self, who: usize, action: usize) -> Result<(), EditError> {
        let p = self.editors[who].project();
        let ids: Vec<_> = p.chords().iter().map(|c| c.id).collect();
        let changes: Vec<_> = p.keys().iter().skip(1).map(|(t, _)| t).collect();
        let chosen = self.some(&ids);
        let key = self.pick(&changes);
        let tick = self.below(20) as Ticks * BEAT;
        let by = tick - 5 * BEAT;
        let n = self.below(30);
        let colour = (!n.is_multiple_of(3)).then_some(n as u32 * 0x070509);
        let chord = crate::Chord::parse(["C", "Dm7", "G/B", "F#dim7"][n % 4]).unwrap();
        let e = &mut self.editors[who];
        match (action, chosen.first(), key) {
            (98, ..) => {
                let ids: Vec<_> = e.project().markers().iter().map(|m| m.id).collect();
                e.colour_markers(&ids, colour)?;
            }
            (99, ..) => {
                let ids: Vec<_> = e.project().song_sections().iter().map(|s| s.id).collect();
                e.colour_song_sections(&ids, colour)?;
            }
            (100, _, Some(from)) => e.move_key(from, tick)?,
            (101, _, Some(from)) => e.set_key(from, None, true)?,
            (100..=102, ..) => {
                e.set_key(tick, crate::KeySignature::all().nth(n), n.is_multiple_of(2))?
            }
            (103, ..) => drop(e.write_chords(tick..tick + BAR, &[(tick, BEAT, chord)])?),
            (104, Some(id), _) => e.set_chord(*id, chord)?,
            (105, Some(_), _) => e.move_chords(&chosen, by)?,
            (106, Some(_), _) => drop(e.copy_chords(&chosen, by)?),
            (107, Some(id), _) => {
                let c = e.project().chords().iter().find(|c| c.id == *id).unwrap();
                let (start, end) = match n % 3 {
                    0 => (tick.min(c.end() - 1), c.end()),
                    1 => (c.start, tick.max(c.start + 1)),
                    _ => (tick, tick + BEAT),
                };
                e.resize_chord(*id, start, end)?;
            }
            (108, Some(_), _) => e.delete_chords(&chosen)?,
            _ => drop(e.add_chord(tick, None, chord)?),
        }
        Ok(())
    }

    fn arrange(&mut self, who: usize, action: usize) -> Result<(), EditError> {
        let project = self.editors[who].project();
        let markers: Vec<_> = project.markers().iter().map(|m| m.id).collect();
        let sections: Vec<_> = project.song_sections().iter().map(|s| s.id).collect();
        let chosen = self.some(&sections);
        let group = self.some(&markers);
        let before = sections.get(self.below(sections.len() + 1)).copied();
        let tick = self.below(32) as Ticks * BEAT;
        let e = &mut self.editors[who];
        match (action, group.first(), chosen.first()) {
            (76..=77, ..) | (78..=80, None, _) => drop(e.add_marker(tick, "")?),
            (78, Some(id), _) => e.rename_marker(*id, "Bridge")?,
            (79, ..) => e.move_markers(&group, tick - 4 * BEAT)?,
            (80, ..) => e.delete_markers(&group)?,
            (81..=82, ..) | (_, _, None) => drop(e.add_song_section("", BAR + tick / 8)?),
            (83, _, Some(id)) => e.rename_song_section(*id, "Verse")?,
            (84, _, Some(id)) => e.resize_song_section(*id, BEAT + tick / 4)?,
            (85, _, Some(id)) => {
                let s = e
                    .project()
                    .song_sections()
                    .iter()
                    .find(|s| s.id == *id)
                    .unwrap();
                e.split_song_section(*id, s.start + s.length / 2)?;
            }
            (86, ..) => e.move_song_sections(&chosen, before)?,
            (87, ..) => drop(e.copy_song_sections(&chosen, before)?),
            (88, ..) => e.clear_song_sections(&chosen)?,
            _ => e.remove_song_sections(&chosen)?,
        }
        Ok(())
    }

    fn mix_song(&mut self, who: usize) -> Result<(), EditError> {
        let project = self.editors[who].project();
        let strips: Vec<_> = project.strips_in_order().iter().map(|t| t.id).collect();
        let buses: Vec<_> = project.buses().iter().map(|t| t.id).collect();
        let sends: Vec<_> = strips
            .iter()
            .flat_map(|t| project.sends(*t))
            .map(|s| s.id)
            .collect();
        let curves: Vec<_> = strips.iter().flat_map(|t| project.automated(*t)).collect();
        let slots: Vec<_> = strips
            .iter()
            .flat_map(|t| project.slots(*t))
            .map(|s| s.id)
            .collect();
        let clips: Vec<_> = project.clips().map(|c| c.id).collect();
        let strip = self.pick(&strips).unwrap();
        let (bus, send, curve) = (self.pick(&buses), self.pick(&sends), self.pick(&curves));
        let (slot, clip) = (self.pick(&slots), self.pick(&clips));
        let tick = self.below(16) as Ticks * BEAT;
        let number = self.below(1000);
        let action = self.below(32);
        let e = &mut self.editors[who];
        match (action, curve, slot, clip) {
            (0..=16, ..) => mix(
                e,
                action + 59,
                number,
                tick,
                [Some(strip), bus],
                send,
                curve,
            )?,
            (17, Some(of), ..) => e.write_automation_point(of, tick, 0.75)?,
            (18, Some(of), ..) => {
                e.write_ride(of, &[(tick, 0.25), (tick + BEAT, 0.75)], 0.5, BEAT)?;
            }
            (19, _, Some(slot), _) => {
                e.duplicate_slot(slot, strip, 0)?;
            }
            (20, _, Some(slot), _) => {
                e.replace_slot(slot, plugin("Echo", false), None)?;
            }
            (21, _, Some(slot), _) => e.turn_knobs(slot, &[(1, Some(number as f64))])?,
            (22, ..) => {
                e.add_send_to_new_bus(strip, "Return")?;
            }
            (23, ..) => {
                e.duplicate_track(strip, |_| true)?;
            }
            (24, _, _, Some(id)) => {
                e.split_clips(&[id], tick)?;
            }
            (25, _, _, Some(id)) => e.loop_clips(&[id], Loop::Until(16 * BEAT))?,
            (26, _, _, Some(id)) => e.trim_left(&[(id, tick)])?,
            (27, _, _, Some(id)) => {
                e.copy_clips(
                    &[ClipTarget {
                        clip: id,
                        track: strip,
                        start: tick,
                    }],
                    number.is_multiple_of(2),
                )?;
            }
            (28, ..) => {
                e.join_clips(&clips)?;
            }
            (29, _, Some(slot), _) => e.move_slot(slot, strip, 0)?,
            (30, _, _, Some(id)) => {
                let source = e.project().clip(id).unwrap().source;
                let controls = e.project().controls(source);
                if let Some(c) = controls.first() {
                    match number % 5 {
                        0 => e.delete_control_kind(source, c.kind)?,
                        1 => {
                            e.thin_controls(source, c.kind, 0.01)?;
                        }
                        2 => e.move_controls(source, &[c.id], BEAT, 0.1)?,
                        3 => {
                            let bend = some_bend(c.kind.motion(), number);
                            let moved = crate::Control { tick, bend, ..*c };
                            e.change_controls(source, &[moved], "Move")?;
                        }
                        _ => e.write_controls(
                            source,
                            c.kind,
                            tick..tick + BEAT,
                            &[(tick, 0.5)],
                            0.0,
                        )?,
                    }
                }
            }
            (31, ..) => e.group_for_plugins("Add Gain", |e| {
                let device = Device::BuiltIn(BuiltIn {
                    effect: 2,
                    name: "Gain".into(),
                });
                let gain = e.add_slot(strip, device, None, None)?;
                e.turn_knobs(gain, &[(1, Some(0.5))])
            })?,
            _ => return self.act(who),
        }
        Ok(())
    }

    fn undo(&mut self, who: usize) {
        let e = &mut self.editors[who];
        let before = e.project().clone();
        let scope = match self.rng.below(3) {
            0 => UndoScope::Everything,
            _ => UndoScope::Edits,
        };
        if self.is_struck {
            // What such a change has written stays, so nothing here is the opposite of anything.
            match e.undo(scope) {
                Ok(_) if self.rng.below(2) == 0 => drop(e.redo(scope)),
                Err(EditError::UndoBlocked { .. }) => e.skip_undo(scope).unwrap(),
                _ => {}
            }
            return;
        }
        match e.undo(scope) {
            Ok(_) => {}
            Err(EditError::UndoBlocked { .. }) => {
                assert_eq!(*e.project(), before, "refused, but not without a trace");
                e.skip_undo(scope).unwrap();
                return;
            }
            Err(EditError::NothingToUndo) => return,
            Err(error) => panic!("{error}"),
        }
        let history = e.history();
        let Some(ChangeKind::Undo(undone)) = history.last().map(|h| h.kind.clone()) else {
            panic!("undo is the last thing that happened")
        };
        let went_back =
            (history.iter()).any(|h| h.id == undone[0] && matches!(h.kind, ChangeKind::GoBack(_)));
        for clip in before.clips() {
            // Only what I have made myself may go away, and nobody's work on it.
            if e.project().clip(clip.id).is_none() && !went_back {
                let record = e.document().record(clip.id.into()).unwrap();
                // Here the edit that has made its source can come after others that use it.
                let has_arrived = |id| {
                    e.document()
                        .record(id)
                        .is_some_and(|it| it.birth().is_some())
                };
                let is_on_the_way = record.entries().any(|(_, entry)| match entry.value {
                    crate::Value::Object(id) => !has_arrived(id),
                    _ => false,
                });
                if is_on_the_way {
                    continue;
                }
                assert!(record.is_deleted(), "lost with its track or its source");
                for (_, entry) in record.entries() {
                    let author = history.iter().find(|h| h.id == entry.origin);
                    if entry.origin > undone[0] {
                        assert_eq!(author.unwrap().author.person, e.me());
                    }
                }
            }
        }
        if self.rng.below(2) == 0 {
            let undone = e.project().clone();
            match e.redo(scope) {
                Ok(_) => {
                    assert_eq!(*e.project(), before, "redo is the opposite of undo");
                    e.undo(scope).unwrap();
                    assert_eq!(*e.project(), undone);
                }
                // Somebody had put something on the track whose deletion has been
                // undone, or the clip that would come back has no track.
                Err(EditError::UndoBlocked { .. }) => assert_eq!(*e.project(), undone),
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn send(&mut self, who: usize) {
        let changes = self.editors[who].take_outgoing();
        self.publish(who, changes);
    }

    fn publish(&mut self, who: usize, changes: Vec<Change>) {
        for change in changes {
            let change = Change::from_bytes(&change.to_bytes()).unwrap();
            let index = self.changes.len();
            for (other, missing) in self.missing.iter_mut().enumerate() {
                if other != who {
                    missing.push(index);
                }
            }
            self.changes.push(change);
        }
    }

    /// Delivers some of what is missing, in any order, and some of it twice.
    fn deliver(&mut self, who: usize, all: bool) {
        let mut arriving = Vec::new();
        for index in std::mem::take(&mut self.missing[who]) {
            match all || self.rng.below(4) > 0 {
                true => arriving.push(index),
                false => self.missing[who].push(index),
            }
            if self.rng.below(5) == 0 {
                arriving.push(index);
            }
        }
        for i in (1..arriving.len()).rev() {
            let other = self.below(i + 1);
            arriving.swap(i, other);
        }
        let changes = arriving
            .into_iter()
            .map(|index| (index as u64 + 1, self.changes[index].clone()));
        self.editors[who].receive(changes).unwrap();
    }

    /// Everybody has everything.
    fn exchange_now(&mut self) {
        for who in 0..self.editors.len() {
            self.send(who);
        }
        for who in 0..self.editors.len() {
            self.deliver(who, true);
        }
    }

    fn run(&mut self) {
        self.run_with(Self::act);
    }

    fn run_with(&mut self, act: fn(&mut Self, usize) -> Result<(), EditError>) {
        for step in 0..60 + self.below(80) {
            let who = self.below(self.editors.len());
            match self.rng.below(12) {
                0 => self.is_online[who] = !self.is_online[who],
                1 | 2 => self.undo(who),
                3 if step % 4 == 0 => {
                    let history = self.editors[who].history();
                    let ids: Vec<_> = history.iter().map(|entry| entry.id).collect();
                    let id: ChangeId = self.pick(&ids).unwrap();
                    self.editors[who].go_back_to(id).unwrap();
                }
                _ => drop(act(self, who)),
            }
            check_lists(self.editors[who].project());
            if self.is_online[who] {
                self.send(who);
                self.deliver(who, false);
                check_lists(self.editors[who].project());
            }
            if step % 5 == 0 {
                check(&self.editors[who]);
            }
        }
        for who in 0..self.editors.len() {
            self.send(who);
        }
        for who in 0..self.editors.len() {
            self.deliver(who, true);
            check(&self.editors[who]);
        }
        let first = &self.editors[0];
        for other in &self.editors[1..] {
            assert_eq!(other.document(), first.document());
            assert_eq!(other.project(), first.project());
        }
        self.check_result();
    }

    /// What must be true when everybody has everything.
    fn check_result(&self) {
        let project = self.editors[0].project();
        let document = self.editors[0].document();
        assert_eq!(project.keys().iter().next().unwrap().0, 0);
        assert!(
            project
                .chords()
                .windows(2)
                .all(|pair| pair[0].end() <= pair[1].start)
        );
        assert!(
            project
                .chords()
                .iter()
                .all(|c| c.length > 0 && project.chord_at(c.start) == Some(c))
        );
        let visible: HashSet<_> = project.clips().map(|clip| clip.id).collect();
        for (id, record) in document.objects() {
            if matches!(
                record.birth(),
                Some(crate::project::value::Birth::Chord { .. })
            ) {
                assert!(record.integer(crate::Field::LENGTH).is_none());
            }
            let is_clip = record.birth() == Some(&crate::project::value::Birth::Clip);
            if !is_clip || record.is_deleted() || visible.contains(&ClipId(id)) {
                continue;
            }
            // It can only be hidden with its track.
            let crate::Value::Placement(placement) = record.raw(crate::Field::PLACEMENT) else {
                panic!("a clip without a place")
            };
            assert!(project.track(placement.track).is_none());
        }
        for track in project.tracks_in_order() {
            let spans = project.audio_spans(track.id);
            assert!(spans.windows(2).all(|pair| pair[0].end <= pair[1].start));
            assert!(spans.iter().all(|span| span.start < span.end));
            let performance = project.performance(track.id);
            assert!(
                performance
                    .controls
                    .iter()
                    .all(|c| c.kind.motion() == crate::Motion::Step)
            );
            for (kind, curve) in performance.parameters {
                assert!(matches!(kind, ControlKind::Parameter { .. }));
                if let ControlKind::Parameter {
                    plugin: device,
                    nth,
                    parameter,
                } = kind
                    && let Some(slot) = project.parameter_slot(track.id, device, nth)
                {
                    assert_eq!(
                        project.curve(Automated::Parameter(slot, parameter)),
                        Some(&curve)
                    );
                }
                assert_eq!(curve.motion(), crate::Motion::Straight);
                assert!(curve.points().iter().all(|p| (0.0..=1.0).contains(&p.1)));
            }
            let notes = performance.notes;
            let mut ends = BTreeMap::new();
            for note in notes {
                assert!(note.start < note.end);
                let before = ends.insert(note.key, note.end);
                assert!(before.is_none_or(|end| end <= note.start));
            }
        }
    }
}

#[test]
fn three_people_mix_the_same_song_offline() {
    let seeds = std::env::var("MOSS_MIX_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(24);
    for seed in 0..seeds {
        let result = std::panic::catch_unwind(|| {
            let mut session = Session::with_people(seed, SplitMix64(seed), 3);
            let e = &mut session.editors[0];
            let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
            let slot = e
                .add_slot(track, plugin("Echo", false), None, None)
                .unwrap();
            e.add_midi_clip(track, 0, 2 * BAR, "").unwrap();
            e.add_midi_clip(track, 2 * BAR, 2 * BAR, "").unwrap();
            let (send, bus) = e.add_send_to_new_bus(track, "Return").unwrap();
            e.group_into_bus(&[bus], "Group").unwrap();
            let eq = e
                .add_slot(
                    bus,
                    Device::BuiltIn(BuiltIn {
                        effect: 1,
                        name: "EQ".into(),
                    }),
                    None,
                    None,
                )
                .unwrap();
            for of in [
                Automated::Parameter(slot, 7),
                Automated::Knob(eq, 1),
                Automated::Level(send),
                Automated::Volume(track),
            ] {
                e.add_points(of, &[(0, 0.5), (BAR, 0.25), (3 * BAR, 0.75)])
                    .unwrap();
            }
            session.send(0);
            session.deliver(1, true);
            session.deliver(2, true);
            session.run_with(Session::mix_song);
        });
        assert!(result.is_ok(), "seed {seed}");
    }
}

// Agreement is not enough if both lost the recording. Vary the order of the
// original deletes, the clocks of the redos and who takes theirs back first.
fn two_deletes(seed: u64) {
    let mut s = Session::empty(SplitMix64(seed), 2);
    let e = &mut s.editors[0];
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Loop").unwrap();
    s.exchange_now();
    let before = s.editors[0].project().clip(clip).unwrap().clone();
    let first = (seed % 2) as usize;
    let redo = seed & 2 != 0;
    for i in [first, 1 - first] {
        s.editors[i].delete_clips(&[clip]).unwrap();
        if redo {
            s.editors[i].undo(UndoScope::Edits).unwrap();
            s.exchange_now();
        }
    }
    if redo {
        s.editors[((seed >> 2) % 2) as usize].set_clock_correction(1000);
        for e in &mut s.editors {
            e.redo(UndoScope::Edits).unwrap();
        }
    }
    s.exchange_now();
    let first = ((seed >> 3) % 2) as usize;
    for i in [first, 1 - first] {
        s.editors[i].undo(UndoScope::Edits).unwrap();
        if seed & 16 == 0 {
            s.exchange_now();
        }
    }
    s.exchange_now();
    for e in &mut s.editors {
        e.settle_crossings().unwrap();
    }
    s.exchange_now();
    for e in &s.editors {
        assert_eq!(e.project().clip(clip), Some(&before), "seed {seed}");
    }
}

#[test]
fn undo_keeps_a_placement_for_each_live_clip() {
    Session::new(552213).run();
}

/// A marker, a chord and automation points that came back after the song was rearranged. A
/// seed is this song only as long as `Session` draws the same random numbers.
#[test]
fn redo_is_the_opposite_of_undo_after_a_rearrangement() {
    for seed in [610212, 2009532, 2010094, 2021272] {
        Session::new(seed).run();
    }
}

/// Undo, redo and undo of a Go Back while sections came and went.
#[test]
fn undo_after_redo_is_the_first_undo_again() {
    for seed in [700737, 709186, 713209] {
        Session::new(seed).run();
    }
}

#[test]
fn everybody_ends_with_the_same_project() {
    let seeds = std::env::var("MOSS_SEEDS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(150);
    for seed in seed_range(seeds) {
        two_deletes(seed);
        let result = std::panic::catch_unwind(|| Session::new(seed).run());
        assert!(result.is_ok(), "seed {seed}");
    }
}

/// All that has a place in the song, as text. The project also knows what was deleted.
fn what_stands_where(project: &Project) -> String {
    let strips = project.strips_in_order();
    let curves = strips.iter().flat_map(|strip| project.automated(strip.id));
    format!(
        "{:?}",
        (
            project.song_sections(),
            project.markers(),
            project.chords(),
            project.keys(),
            project.clips().collect::<Vec<_>>(),
            curves.map(|of| project.points(of)).collect::<Vec<_>>(),
        )
    )
}

/// One person undoes up to five steps in a row, redoes them and undoes them again, among
/// sections and Go Back. Each time the song is the one that was there.
fn walk_through_steps(seed: u64) {
    let mut s = Session::with_people(seed, SplitMix64(seed), 1);
    const OFTEN: [usize; 14] = [10, 17, 67, 79, 81, 84, 86, 86, 87, 87, 89, 89, 103, 105];
    let undone = |e: &Editor| e.history.undo_and_redo()[0].len();
    for _ in 0..12 + s.below(16) {
        // The song before each step that the next undo takes back.
        let mut songs = Vec::new();
        for _ in 0..1 + s.below(5) {
            let before = s.editors[0].project().clone();
            let (steps, len) = (undone(&s.editors[0]), s.editors[0].history_len());
            if s.below(4) == 0 {
                let ids: Vec<_> = s.editors[0].history().iter().map(|h| h.id).collect();
                if let Some(id) = s.pick(&ids) {
                    s.editors[0].go_back_to(id).unwrap();
                }
            } else {
                let action = match s.below(3) {
                    0 => s.below(110),
                    _ => s.pick(&OFTEN).unwrap(),
                };
                let _ = s.perform(0, action);
            }
            let e = &s.editors[0];
            check_lists(e.project());
            match e.history_len() - len {
                0 => {}
                1 if undone(e) == steps + 1 => songs.push(before),
                _ => songs.clear(),
            }
        }
        let e = &mut s.editors[0];
        songs.push(e.project().clone());
        let count = songs.len() - 1;
        for i in (0..count).rev() {
            e.undo(UndoScope::Everything).unwrap();
            let [now, was] = [e.project(), &songs[i]].map(what_stands_where);
            assert_eq!(now, was, "undo of step {i} of {count}");
            check_lists(e.project());
            songs[i] = e.project().clone();
        }
        for (i, song) in songs.iter().enumerate().skip(1) {
            e.redo(UndoScope::Everything).unwrap();
            let [now, was] = [e.project(), song].map(what_stands_where);
            assert_eq!(now, was, "redo of step {i} of {count}");
            check_lists(e.project());
        }
        for i in (0..count).rev() {
            e.undo(UndoScope::Everything).unwrap();
            assert_eq!(*e.project(), songs[i], "second undo of step {i} of {count}");
        }
        for _ in 0..s.below(count + 1) {
            s.editors[0].redo(UndoScope::Everything).unwrap();
        }
    }
}

#[test]
fn one_person_comes_back_to_each_step() {
    let seeds = std::env::var("MOSS_SEEDS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(150);
    let mut failed = Vec::new();
    for seed in seed_range(seeds) {
        if std::panic::catch_unwind(|| walk_through_steps(seed)).is_err() {
            failed.push(seed);
        }
    }
    assert!(failed.is_empty(), "seeds {failed:?}");
}

/// The engine computes only dirty tracks again, so all others must look and
/// sound as before.
#[test]
fn what_is_not_dirty_has_not_changed() {
    for seed in 0..100 {
        let mut session = Session::new(seed);
        for _ in 0..80 {
            let who = session.below(session.editors.len());
            session.editors[who].take_dirty();
            let before = session.editors[who].project().clone();
            match session.rng.below(6) {
                0 => session.undo(who),
                1 | 2 => {
                    session.send(who);
                    session.deliver(who, false);
                }
                3 => {
                    let clips: Vec<_> = before.clips().map(|clip| clip.id).collect();
                    if let Some(clip) = session.pick(&clips) {
                        session.editors[who].render(clip);
                    }
                }
                _ => drop(session.act(who)),
            }
            let dirty = session.editors[who].take_dirty();
            let after = session.editors[who].project();
            if dirty.time {
                continue;
            }
            let tracks = before.tracks.keys().chain(after.tracks.keys());
            for track in tracks.filter(|track| !dirty.tracks.contains(track)) {
                assert_eq!(heard_on(&before, *track), heard_on(after, *track), "{seed}");
            }
        }
    }
}

/// Everything that a track is and plays, as text.
fn heard_on(project: &Project, track: TrackId) -> String {
    let versions = project.clips_on(track).map(|clip| {
        let version = project.version_for(clip);
        version.map(|(version, fit)| (version.id, fit))
    });
    let borrowed = project.borrowed_instruments(track).into_iter().map(|from| {
        let played = project.performance_from(track, from);
        (project.slots(from), played)
    });
    format!(
        "{:?}",
        (
            project.track(track),
            project.slots(track),
            project.clips_on(track).collect::<Vec<_>>(),
            versions.collect::<Vec<_>>(),
            project.performance(track),
            borrowed.collect::<Vec<_>>(),
            project.audio_spans(track),
            project
                .clips_on(track)
                .map(|clip| project.files_of(clip))
                .collect::<Vec<_>>(),
        )
    )
}

/// `audio_spans` against the rule itself, at many single times.
#[test]
fn of_audio_regions_the_one_that_starts_last_is_heard() {
    for seed in 0..1000 {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.audio_track();
        for file in 0..2 + rng.below(5) {
            let recording = NewRecording {
                frames: 1_000 + rng.below(6_000),
                beat_zero: rng.below(3_000) as i64 - 1_500,
                bpm: Bpm::new(80.0 + rng.below(3) as f64 * 40.0),
                follow_tempo: rng.below(2) == 0,
                ..two_bars(file as u8)
            };
            let at = rng.below(20) as Ticks * 400;
            let Ok(clip) = e.add_recording(track, recording, at, at, "") else {
                continue;
            };
            let (start, end) = e.span(clip);
            match rng.below(5) {
                0 => {
                    let until = Loop::Until(end + rng.below(5_000) as Ticks);
                    e.loop_clips(&[clip], until).unwrap();
                }
                1 => e.loop_clips(&[clip], Loop::UntilNext).unwrap(),
                2 => drop(e.split_clips(&[clip], (start + end) / 2)),
                3 => e.mute_clips(&[clip], true).unwrap(),
                _ => {}
            }
        }
        // What was cut or moved keeps no other rule than what was just recorded.
        for _ in 0..rng.below(12) {
            let clips: Vec<_> = e.project().clips_on(track).cloned().collect();
            let clip = &clips[rng.below(clips.len() as u64) as usize];
            let ids: Vec<_> = clips.iter().map(|c| c.id).collect();
            let tick = rng.below(40) as Ticks * 200;
            let target = [ClipTarget {
                clip: clip.id,
                track,
                start: tick,
            }];
            // Around each time, because a cut can be rounded by a tick.
            let heard = |e: &Editor, track| -> Vec<_> {
                let spans = e.project().audio_spans(track);
                let file = |at: Ticks| spans.iter().find(|s| (s.start..s.end).contains(&at));
                let around = |at| [at, at + 3, at + 6].map(|at| file(at).map(|s| s.file));
                (0..20_000).step_by(90).map(around).collect()
            };
            let before = heard(&e, track);
            let changed = |e: &Editor, outside: &dyn Fn(Ticks) -> bool| {
                let is_steady = |at: &[Option<FileHash>; 3]| at[0] == at[1] && at[1] == at[2];
                let both = before.iter().zip(heard(e, track)).enumerate();
                both.map(|(i, (a, b))| (i as Ticks * 90, *a, b))
                    .find(|(at, a, b)| outside(*at) && is_steady(a) && is_steady(b) && a != b)
            };
            let has_loop = |looped: fn(Loop) -> bool| clips.iter().any(|c| looped(c.looped));
            match rng.below(8) {
                // A whole stack keeps its order on another track, and wherever it goes.
                0 | 1 => {
                    let empty = e.audio_track();
                    let all = |e: &Editor, from, track, by| -> Vec<_> {
                        let clips = e.project().clips_on(from);
                        let target = |c: &Clip| ClipTarget {
                            clip: c.id,
                            track,
                            start: c.start + by,
                        };
                        clips.map(target).collect()
                    };
                    e.copy_clips(&all(&e, track, empty, 0), true).unwrap();
                    assert_eq!(heard(&e, empty), before, "seed {seed}");
                    // Such a loop goes on to the end of the song.
                    if clips.iter().any(|c| c.looped == Loop::UntilNext) {
                        continue;
                    }
                    let home = all(&e, empty, empty, 0);
                    e.move_clips(&all(&e, empty, empty, 90 * 30)).unwrap();
                    let later = heard(&e, empty);
                    assert_eq!(later[30..], before[..before.len() - 30], "seed {seed}");
                    e.move_clips(&home).unwrap();
                    assert_eq!(heard(&e, empty), before, "seed {seed}");
                }
                2 => drop(e.trim_left(&[(clip.id, tick)])),
                3 => drop(e.trim_right(&[(clip.id, tick)])),
                4 => {
                    // Cutting through a stack only makes more regions of it. Of a loop the
                    // second half repeats.
                    let selected = if tick % 400 == 0 {
                        &ids[..]
                    } else {
                        std::slice::from_ref(&clip.id)
                    };
                    if e.split_clips(selected, tick).is_ok() && !has_loop(|l| l != Loop::Off) {
                        assert_eq!(changed(&e, &|_| true), None, "seed {seed}");
                    }
                }
                5 => drop(e.drag_regions(&target, false, false, crate::DragMode::Overlap)),
                6 => drop(e.drag_regions(&target, false, false, crate::DragMode::XFade)),
                _ => {
                    let mode = crate::DragMode::NoOverlap;
                    if let Ok(new) = e.drag_regions(&target, true, true, mode)
                        && !has_loop(|l| l == Loop::UntilNext)
                    {
                        let (start, end) = e.span(new[0]);
                        let end = end.max(e.project().clip(new[0]).unwrap().repeats_until);
                        let outside = |at| at + 6 < start || at > end;
                        assert_eq!(changed(&e, &outside), None, "seed {seed}");
                    }
                }
            }
        }
        let project = e.project();
        let spans = project.audio_spans(track);
        for tick in (0..spans.last().map_or(0, |span| span.end) + 50).step_by(7) {
            let under = project
                .clips_on(track)
                .filter(|clip| !clip.muted && (clip.start..clip.repeats_until).contains(&tick));
            let top = under.max_by_key(|c| c.height());
            let expected = top.map(|clip| {
                let recording = project.recording(clip.source).unwrap();
                let into_pass = (tick - clip.start) % clip.length;
                let ratio = if clip.follow_tempo {
                    1.
                } else {
                    project.bpm().get() / recording.bpm.get()
                };
                let source_tick = clip.source_start as f64 + into_pass as f64 / ratio;
                let per_tick = recording.bpm.samples_per_tick(crate::SAMPLE_RATE);
                let frame = recording.beat_zero as f64 + source_tick * per_tick;
                (recording.file, frame)
            });
            let span = spans.iter().find(|s| (s.start..s.end).contains(&tick));
            let played = span.map(|span| {
                let part = (tick - span.start) as f64 / (span.end - span.start) as f64;
                (
                    span.file,
                    span.first_frame as f64 + part * span.frames as f64,
                )
            });
            let agrees = match (expected, played) {
                (Some((file, frame)), Some((other, played))) => {
                    file == other && (frame - played).abs() < 4.0
                }
                (None, None) => true,
                _ => false,
            };
            assert!(agrees, "seed {seed}, {tick}: {expected:?}, {played:?}");
        }
    }
}

#[test]
fn the_last_stroke_at_each_tick_wins() {
    for seed in 0..100 {
        let mut rng = SplitMix64(seed);
        let mut parts = Vec::new();
        let mut expected = [None; 128];
        for _ in 0..100 {
            let start = rng.below(128) as usize;
            let end = (start + rng.below(20) as usize).min(expected.len());
            let take = match rng.below(4) {
                0 => None,
                id => Some(crate::TakeId::from_raw(id.into())),
            };
            crate::project::takes::cover(&mut parts, start as Ticks, end as Ticks, take);
            expected[start..end].fill(take);
            assert!(
                parts
                    .windows(2)
                    .all(|p| p[0].end < p[1].start
                        || p[0].end == p[1].start && p[0].take != p[1].take)
            );
            let mut heard = [None; 128];
            for part in &parts {
                heard[part.start as usize..part.end as usize].fill(Some(part.take));
            }
            assert_eq!(heard, expected, "seed {seed}");
        }
    }
}

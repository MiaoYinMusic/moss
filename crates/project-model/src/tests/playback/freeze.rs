//! A frozen track plays one file. Which edits make that file old.

mod side_chain;

use Changes::*;

use crate::tests::project_folder::Scratch;
use crate::tests::*;
use crate::{
    Automated, Bend, Bpm, BuiltIn, Chord, ClipTarget, ControlKind, EditError, FadeType, FlexMode,
    FlexPoint, FreezeKey, KeySignature, Loop, MidiEffect, NewControl, NewTake, NewTakes,
    NewVersion, PitchNote, PitchTarget, SendId, SlotId, SourceId, StackKind, Stroke, Tap,
    TimeSignature, UndoScope,
};

/// Of a new project.
const BAR_FRAMES: f64 = 96_000.0;

/// The rate of the arpeggiator.
const QUARTERS: f64 = 1.0;

/// Which part of the key is another one afterwards.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Changes {
    Own,
    Around,
    Both,
    Nothing,
}

impl Changes {
    fn between(before: Option<FreezeKey>, after: Option<FreezeKey>) -> Self {
        let own = before.map(|key| key.own) != after.map(|key| key.own);
        // A track that cannot be frozen any more says nothing about its surroundings.
        let around = before
            .zip(after)
            .is_some_and(|(before, after)| before.around != after.around);
        match (own, around) {
            (true, false) => Own,
            (false, true) => Around,
            (true, true) => Both,
            (false, false) => Nothing,
        }
    }
}

type Row = (
    &'static str,
    Changes,
    fn(&mut Song) -> Result<(), EditError>,
);

/// Rows about one track.
type Table = (fn(&Song) -> TrackId, &'static [Row]);

struct Song {
    e: Editor,
    /// Chords through an instrument and three effects. The last one is bypassed.
    keys: TrackId,
    organ: SlotId,
    gain: SlotId,
    eq: SlotId,
    asleep: SlotId,
    /// Two regions that touch each other.
    first: ClipId,
    second: ClipId,
    source: SourceId,
    send: SendId,
    hall: TrackId,
    /// The arpeggiator counts from the bar lines.
    arp: TrackId,
    /// Two halves of a recording, and another one.
    voice: TrackId,
    halves: [ClipId; 2],
    other: ClipId,
    /// A recording that follows the tempo, with a flex marker.
    drums: TrackId,
    beat: ClipId,
    /// Two takes. The second one plays.
    solo: TrackId,
    takes: ClipId,
    /// Has nothing to do with the others.
    lead: TrackId,
}

impl Song {
    fn new(mut e: Editor) -> Self {
        let keys = e.synth_track("Organ");
        let organ = e.project().slots(keys)[0].id;
        e.set_slot_state(organ, hash(90)).unwrap();
        e.set_output_names(organ, &["Main".into(), "Room".into()])
            .unwrap();
        let add = |e: &mut Editor, device| e.add_slot(keys, device, None, Some(hash(91))).unwrap();
        let gain = add(&mut e, plugin("Gain", false));
        let eq = add(&mut e, equalizer());
        let asleep = add(&mut e, equalizer());
        e.bypass_slot(asleep, true).unwrap();
        let first = e.chords(keys, 0, 2 * BAR);
        let second = e.chords(keys, 2 * BAR, 2 * BAR);
        e.render(first).unwrap();
        e.add_points(Automated::Knob(eq, 302), &[(0, 0.2), (BAR, 0.6)])
            .unwrap();
        let (send, hall) = e.add_send_to_new_bus(keys, "Hall").unwrap();

        let arp = e.synth_track("Piano");
        let steps = e
            .insert_midi_effect(arp, MidiEffect::Arpeggiator, None)
            .unwrap();
        e.turn_knobs(steps, &[(3001, Some(QUARTERS))]).unwrap();
        e.chords(arp, 0, 3 * BAR);

        let voice = e.audio_track();
        let left = e.add_recording(voice, two_bars(1), 0, 0, "Voice").unwrap();
        let right = e.split_clips(&[left], BAR).unwrap()[0];
        let other = e
            .add_recording(voice, two_bars(2), 4 * BAR, 4 * BAR, "Other")
            .unwrap();

        let drums = e.audio_track();
        let beat = NewRecording {
            follow_tempo: true,
            ..two_bars(3)
        };
        let beat = e.add_recording(drums, beat, 0, 0, "Beat").unwrap();
        e.set_track_flex(drums, Some(FlexMode::Slicing)).unwrap();
        e.flex(beat, &markers(1_000), "Move Hit").unwrap();

        let solo = e.audio_track();
        let takes = e
            .record_takes(solo, &takes(4, &[(0.0, 2.0), (0.0, 2.0)]), "Solo")
            .unwrap()[0];

        let lead = e.synth_track("Lead");
        e.chords(lead, 0, BAR);
        let source = e.project().clip(first).unwrap().source;
        Self {
            e,
            keys,
            organ,
            gain,
            eq,
            asleep,
            first,
            second,
            source,
            send,
            hall,
            arp,
            voice,
            halves: [left, right],
            other,
            drums,
            beat,
            solo,
            takes,
            lead,
        }
    }

    fn key(&self, track: TrackId) -> Option<FreezeKey> {
        self.e.project().freeze_key(track)
    }

    fn tracks(&self) -> [TrackId; 6] {
        let Self {
            keys,
            arp,
            voice,
            drums,
            solo,
            lead,
            ..
        } = *self;
        [keys, arp, voice, drums, solo, lead]
    }

    fn take(&self, index: usize) -> crate::TakeId {
        let clip = self.e.project().clip(self.takes).unwrap();
        self.e.project().takes_of(clip).unwrap().takes[index].id
    }

    fn note(&self) -> crate::NoteId {
        self.e.project().notes(self.source)[0].id
    }
}

fn equalizer() -> Device {
    Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "Channel EQ".to_owned(),
    })
}

/// The second beat comes this much later.
fn markers(later: i64) -> [FlexPoint; 3] {
    [0, later, 0]
        .into_iter()
        .zip([24_000, 48_000, 72_000])
        .map(|(later, frame)| FlexPoint::new(frame, frame + later))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

/// These passes of one recording, from bar to bar.
fn takes(file: u8, passes: &[(f64, f64)]) -> NewTakes {
    let ticks = |bars: f64| (bars * BAR as f64) as Ticks;
    let takes = passes.iter().enumerate().map(|(i, (start, end))| NewTake {
        start: ticks(*start),
        end: ticks(*end),
        frame: i as f64 * 2.0 * BAR_FRAMES,
    });
    NewTakes {
        file: hash(file),
        bpm: Bpm::default(),
        takes: takes.collect(),
        frames: 10 * BAR_FRAMES as u64,
    }
}

fn pedal(tick: Ticks, amount: f32) -> NewControl {
    NewControl::new(tick, ControlKind::Controller(64), amount)
}

fn bent(tick: Ticks, value: f64) -> (Ticks, f64, Bend) {
    (tick, value, Bend::new(0.5).unwrap())
}

fn three_four() -> Option<TimeSignature> {
    TimeSignature::new(3, 4)
}

const KEYS: &[Row] = &[
    ("a new note", Own, |s| {
        s.e.add_notes(s.source, &[note(0, BEAT, 90)]).map(drop)
    }),
    ("a longer note", Own, |s| {
        s.e.resize_notes(s.source, &[s.note()], BEAT / 2)
    }),
    ("a louder note", Own, |s| {
        s.e.set_velocity(s.source, &[s.note()], 127)
    }),
    ("a deleted note", Own, |s| {
        s.e.delete_notes(s.source, &[s.note()])
    }),
    ("quantized notes", Own, |s| {
        let late = s.e.project().notes(s.source)[3].id;
        s.e.quantize_notes(s.source, &[late], BAR, 1.0)
    }),
    ("a pedal", Own, |s| {
        s.e.add_controls(s.source, &[pedal(0, 1.0), pedal(BEAT, 0.0)])
            .map(drop)
    }),
    ("captured notes", Own, |s| {
        let notes = [note(0, BEAT, 70)];
        s.e.group("Record", |e| {
            e.record_midi(s.keys, None, 8 * BAR, 9 * BAR, &notes, &[])
        })
        .map(drop)
    }),
    ("a region that moves", Own, |s| {
        let (clip, track) = (s.first, s.keys);
        let start = 5 * BAR;
        s.e.move_clips(&[ClipTarget { clip, track, start }])
    }),
    ("a region that goes to another track", Own, |s| {
        let (clip, track) = (s.first, s.lead);
        let start = 5 * BAR;
        s.e.move_clips(&[ClipTarget { clip, track, start }])
    }),
    ("a trimmed region", Own, |s| {
        s.e.trim_left(&[(s.first, BEAT)])
    }),
    ("a muted region", Own, |s| s.e.mute_clips(&[s.first], true)),
    ("a deleted region", Own, |s| s.e.delete_clips(&[s.first])),
    ("a looped region", Own, |s| {
        s.e.loop_clips(&[s.second], Loop::Until(8 * BAR))
    }),
    ("a transposed region", Own, |s| {
        s.e.transpose_regions(&[s.first], 1).map(drop)
    }),
    ("a chosen version", Own, |s| {
        let version = s.e.project().versions_of(s.source).next().unwrap().id;
        s.e.pin_version(s.first, Some(version))
    }),
    ("the settings of the instrument", Own, |s| {
        s.e.set_slot_state(s.organ, hash(92))
    }),
    ("another instrument", Own, |s| {
        s.e.add_slot(s.keys, plugin("Piano", true), None, None)
            .map(drop)
    }),
    ("a knob", Own, |s| {
        s.e.turn_knobs(s.eq, &[(301, Some(100.0))])
    }),
    ("a bypassed effect", Own, |s| s.e.bypass_slot(s.gain, true)),
    ("an effect that is heard again", Own, |s| {
        s.e.bypass_slot(s.asleep, false)
    }),
    ("the order of the effects", Own, |s| {
        s.e.move_slot(s.eq, s.keys, 0)
    }),
    ("an effect less", Own, |s| s.e.remove_slot(s.gain)),
    ("an effect more", Own, |s| {
        s.e.add_slot(s.keys, equalizer(), None, None).map(drop)
    }),
    ("an effect that goes to another track", Own, |s| {
        s.e.move_slot(s.eq, s.lead, 0)
    }),
    ("an arpeggiator", Own, |s| {
        s.e.insert_midi_effect(s.keys, MidiEffect::Arpeggiator, None)
            .map(drop)
    }),
    ("the curve of a knob", Own, |s| {
        s.e.add_points(Automated::Knob(s.eq, 302), &[(2 * BAR, 0.9)])
            .map(drop)
    }),
    ("the curve of a plug-in in a region", Own, |s| {
        let of = Automated::Parameter(s.gain, 7);
        s.e.add_points(of, &[(0, 0.1), (BAR, 0.8)]).map(drop)
    }),
    ("a bent line of a knob", Own, |s| {
        let line = [bent(0, 0.2), bent(BAR, 0.6)];
        s.e.add_course(Automated::Knob(s.eq, 302), &line).map(drop)
    }),
    ("a bent line of a plug-in in a region", Own, |s| {
        let line = [bent(0, 0.1), bent(BAR, 0.8)];
        s.e.add_course(Automated::Parameter(s.gain, 7), &line)
            .map(drop)
    }),
    ("knobs that ignore their curves", Own, |s| {
        s.e.ignore_automation(&[s.keys], true)
    }),
    (
        "an output of its own for a part of the instrument",
        Own,
        |s| s.e.add_output_bus(s.keys).map(drop),
    ),
    ("the tempo", Around, |s| {
        s.e.set_bpm(Bpm::new(97.0).unwrap())
    }),
    ("a tempo curve", Around, |s| {
        s.e.add_points(Automated::Tempo, &[(BAR, 100.0), (4 * BAR, 140.0)])
            .map(drop)
    }),
    ("a bent tempo ramp", Around, |s| {
        let bend = Some(0.5);
        let ramp = [(0, 100.0, bend), (4 * BAR, 140.0, None)];
        let ramp = ramp.map(|(tick, bpm, bend)| (tick, Bpm::new(bpm).unwrap(), bend));
        s.e.write_tempo(&ramp).map(drop)
    }),
    ("the time signature", Around, |s| {
        s.e.set_signature(BAR, three_four())
    }),
    ("a cut that nobody hears", Nothing, |s| {
        s.e.split_clips(&[s.first], BAR).map(drop)
    }),
    ("two regions that become one", Nothing, |s| {
        s.e.join_clips(&[s.first, s.second]).map(drop)
    }),
    ("the name of a region", Nothing, |s| {
        s.e.rename_clips(&[s.first], "Verse")
    }),
    ("the colour of a region", Nothing, |s| {
        s.e.set_clip_colour(&[s.first], Some(0x112233))
    }),
    ("a knob of a bypassed effect", Nothing, |s| {
        s.e.turn_knobs(s.asleep, &[(301, Some(100.0))])
    }),
    ("somebody else who owns the instrument", Nothing, |s| {
        s.e.hand_over_slot(s.organ, person(1).id)
    }),
    ("the fader", Nothing, |s| s.e.set_volume(s.keys, -7.0)),
    ("a bent line of the fader", Nothing, |s| {
        let line = [bent(0, -9.0), bent(BAR, 0.0)];
        s.e.add_course(Automated::Volume(s.keys), &line).map(drop)
    }),
    ("the curve of the fader", Nothing, |s| {
        s.e.add_points(Automated::Volume(s.keys), &[(0, -9.0), (BAR, 0.0)])
            .map(drop)
    }),
    ("the pan", Nothing, |s| s.e.set_pan(s.keys, 0.3)),
    ("the curve of the pan", Nothing, |s| {
        s.e.add_points(Automated::Pan(s.keys), &[(0, -0.5), (BAR, 0.5)])
            .map(drop)
    }),
    ("the mute button", Nothing, |s| {
        s.e.mute_tracks(&[s.keys], true)
    }),
    ("the level of a send", Nothing, |s| {
        s.e.set_send_level(s.send, -3.0)
    }),
    ("a send in front of the fader", Nothing, |s| {
        s.e.set_send_tap(s.send, Tap::PreFader)
    }),
    ("a send less", Nothing, |s| s.e.remove_send(s.send)),
    ("another output", Nothing, |s| {
        s.e.set_output(&[s.keys], s.hall)
    }),
    ("the name of the track", Nothing, |s| {
        s.e.rename_track(s.keys, "Chords")
    }),
    ("the colour of the track", Nothing, |s| {
        s.e.set_track_colour(s.keys, Some(0x445566))
    }),
    ("its place", Nothing, |s| {
        s.e.move_tracks_to(&[s.keys], None, None)
    }),
    ("a folder around it", Nothing, |s| {
        s.e.create_track_stack(&[s.keys, s.arp], StackKind::Folder, "Band")
            .map(drop)
    }),
    ("a summing stack around it", Nothing, |s| {
        s.e.create_track_stack(&[s.keys, s.arp], StackKind::Summing, "Band")
            .map(drop)
    }),
    ("a mixer group", Nothing, |s| {
        s.e.add_group("Band", 1, &[s.keys, s.arp]).map(drop)
    }),
    ("a copy of the track", Nothing, |s| {
        s.e.duplicate_track(s.keys, |_| true).map(drop)
    }),
    ("a note on another track", Nothing, |s| {
        s.e.add_midi_clip(s.lead, 4 * BAR, BAR, "").map(drop)
    }),
    ("a marker", Nothing, |s| {
        s.e.add_marker(BAR, "Verse").map(drop)
    }),
    ("a chord of the song", Nothing, |s| {
        s.e.add_chord(0, Some(BAR), Chord::parse("C").unwrap())
            .map(drop)
    }),
    ("the key of the song", Nothing, |s| {
        s.e.set_key(0, KeySignature::new(2, false), false)
    }),
];

const ARPEGGIO: &[Row] = &[
    ("a new note", Own, |s| {
        let clip = s.e.project().clips_on(s.arp).next().unwrap();
        s.e.add_notes(clip.source, &[note(0, BAR, 90)]).map(drop)
    }),
    ("a knob of the arpeggiator", Own, |s| {
        let slot = s.e.project().midi_slots(s.arp)[0].id;
        let knobs = MidiEffect::Arpeggiator.preset(1).unwrap().into_iter();
        let knobs: Vec<_> = knobs.map(|(id, value)| (id, Some(value))).collect();
        s.e.set_knobs(slot, &knobs)
    }),
    ("the time signature", Both, |s| {
        s.e.set_signature(BAR, TimeSignature::new(7, 8))
    }),
    ("the tempo", Around, |s| {
        s.e.set_bpm(Bpm::new(97.0).unwrap())
    }),
];

const VOICE: &[Row] = &[
    ("the gain of a region", Own, |s| {
        s.e.set_clip_gains(&[(s.other, -3.0)].into())
    }),
    ("a region that moves", Own, |s| {
        let (clip, track) = (s.other, s.voice);
        let start = 5 * BAR;
        s.e.move_clips(&[ClipTarget { clip, track, start }])
    }),
    ("a trimmed region", Own, |s| {
        s.e.trim_right(&[(s.other, 5 * BAR)])
    }),
    ("a region that covers another one", Own, |s| {
        let (clip, track) = (s.other, s.voice);
        let start = BEAT;
        s.e.move_clips(&[ClipTarget { clip, track, start }])
    }),
    ("a muted region", Own, |s| s.e.mute_clips(&[s.other], true)),
    ("a new recording", Own, |s| {
        s.e.add_recording(s.voice, two_bars(9), 8 * BAR, 8 * BAR, "")
            .map(drop)
    }),
    ("fades", Own, |s| {
        s.e.set_clip_fades(&[s.other], 100.0, 200.0)
    }),
    ("the curve of a fade", Own, |s| {
        s.e.group("Fade", |e| {
            e.set_clip_fades(&[s.other], 100.0, 0.0)?;
            e.set_fade_curve(&[s.other], true, 40)
        })
    }),
    ("a crossfade", Own, |s| {
        s.e.group("Fade", |e| {
            e.set_clip_gain(&[s.halves[1]], -2.0)?;
            e.set_fade_length(&[s.halves[0]], false, 50.0)?;
            e.set_fade_type(&[s.halves[0]], FadeType::X)
        })
    }),
    ("a region that plays backwards", Own, |s| {
        s.e.set_region_reverse(&[s.other], true)
    }),
    ("a stretched region", Own, |s| {
        s.e.set_region_stretch(&[s.other], 150.0)
    }),
    ("a transposed region", Own, |s| {
        s.e.set_region_transpose(&[s.other], 2)
    }),
    ("a fine tuned region", Own, |s| {
        s.e.set_region_fine_tune(&[s.other], 20)
    }),
    ("regions in one new recording", Own, |s| {
        let new = NewRecording {
            frames: 2 * BAR_FRAMES as u64,
            ..two_bars(8)
        };
        s.e.replace_with_recording(&s.halves, new, 2 * BAR, "Voice")
            .map(drop)
    }),
    ("an effect", Own, |s| {
        s.e.add_slot(s.voice, plugin("Gain", false), None, None)
            .map(drop)
    }),
    ("the tempo", Both, |s| s.e.set_bpm(Bpm::new(97.0).unwrap())),
    ("the time signature", Around, |s| {
        s.e.set_signature(BAR, three_four())
    }),
    ("two halves that become one", Nothing, |s| {
        s.e.join_clips(&s.halves).map(drop)
    }),
    ("a cut that nobody hears", Nothing, |s| {
        s.e.split_clips(&[s.other], 5 * BAR).map(drop)
    }),
    ("a crossfade that nobody hears", Nothing, |s| {
        s.e.group("Fade", |e| {
            e.split_clips(&[s.other], 5 * BAR)?;
            e.set_fade_type(&[s.other], FadeType::X)?;
            e.set_fade_length(&[s.other], false, 50.0)
        })
    }),
    ("the fader", Nothing, |s| s.e.set_volume(s.voice, -7.0)),
];

const DRUMS: &[Row] = &[
    ("a hit that moves", Own, |s| {
        s.e.flex(s.beat, &markers(2_000), "Move Hit")
    }),
    ("a marker less", Own, |s| {
        s.e.delete_flex_markers(s.beat, &[48_000])
    }),
    ("another flex mode", Own, |s| {
        s.e.set_track_flex(s.drums, Some(FlexMode::Polyphonic))
    }),
    ("no flex", Own, |s| s.e.set_track_flex(s.drums, None)),
    ("quantized audio", Own, |s| {
        let hits = [30_000, 50_000, 90_000];
        s.e.quantize_recording(s.beat, &hits, BEAT, FlexMode::Slicing)
    }),
    ("the tempo", Both, |s| s.e.set_bpm(Bpm::new(97.0).unwrap())),
];

const SOLO: &[Row] = &[
    ("another take", Own, |s| {
        s.e.choose_take(s.takes, crate::Choice::Take(s.take(0)))
    }),
    ("a comp", Own, |s| {
        let stroke = Stroke {
            start: BAR,
            end: 2 * BAR,
            take: Some(s.take(0)),
        };
        s.e.comp(s.takes, &[stroke]).map(drop)
    }),
    ("a new take", Own, |s| {
        s.e.record_takes(s.solo, &takes(5, &[(0.0, 2.0)]), "Solo")
            .map(drop)
    }),
    ("the name of a take", Nothing, |s| {
        s.e.rename_take(crate::Choice::Take(s.take(0)), "First")
    }),
    ("a take less that nobody hears", Nothing, |s| {
        s.e.delete_take(crate::Choice::Take(s.take(0)))
    }),
    ("the take as a region", Nothing, |s| {
        s.e.flatten_takes(&[s.takes]).map(drop)
    }),
];

/// All rows, each with the track that it is about.
fn rows() -> impl Iterator<Item = (fn(&Song) -> TrackId, &'static Row)> {
    let tables: [Table; 5] = [
        (|s| s.keys, KEYS),
        (|s| s.arp, ARPEGGIO),
        (|s| s.voice, VOICE),
        (|s| s.drums, DRUMS),
        (|s| s.solo, SOLO),
    ];
    (tables.into_iter()).flat_map(|(track, rows)| rows.iter().map(move |row| (track, row)))
}

#[test]
fn a_key_can_be_read_from_the_name_of_a_file() {
    let song = Song::new(editor(0));
    let key = song.e.project().freeze_key(song.keys).unwrap();
    let text = key.to_string();
    assert_eq!(text.len(), 128);
    assert_eq!(text.parse(), Ok(key));
    for wrong in [
        "",
        &text[1..],
        &format!("{text}0"),
        &text.replace(&text[..1], "x"),
    ] {
        assert!(wrong.parse::<FreezeKey>().is_err(), "{wrong}");
    }
}

#[test]
fn each_edit_changes_its_part_of_the_key_and_undo_brings_it_back() {
    let mut wrong = Vec::new();
    for (track, (name, expected, edit)) in rows() {
        let mut s = Song::new(editor(0));
        let track = track(&s);
        let before = s.key(track);
        assert!(before.is_some(), "it can be frozen");
        let steps = s.e.history_len();
        edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(s.e.history_len(), steps + 1, "{name}");
        let after = s.key(track);
        let changes = Changes::between(before, after);
        if changes != *expected {
            let track = &s.e.project().track(track).unwrap().name;
            wrong.push(format!("{track}, {name}: {changes:?}, not {expected:?}"));
        }
        s.e.undo(UndoScope::Everything).unwrap();
        assert_eq!(s.key(track), before, "undo of {name}");
        s.e.redo(UndoScope::Everything).unwrap();
        assert_eq!(s.key(track), after, "redo of {name}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_project_that_is_opened_again_has_the_same_keys() {
    let scratch = Scratch::new("freeze-keys");
    for (i, (_, (name, _, edit))) in rows().enumerate() {
        let path = scratch.0.join(format!("{i}.moss"));
        let mut s = Song::new(Editor::create(&path, person(0)).unwrap());
        edit(&mut s).unwrap();
        let tracks = s.tracks();
        let keys = tracks.map(|track| s.key(track));
        assert!(keys.iter().flatten().count() >= 5);
        drop(s);
        let (e, _) = Editor::open(&path, person(0)).unwrap();
        assert_eq!(
            keys,
            tracks.map(|track| e.project().freeze_key(track)),
            "{name}"
        );
    }
}

#[test]
fn a_key_is_never_that_of_another_track() {
    let s = Song::new(editor(0));
    let keys = s.tracks().map(|track| s.key(track).unwrap());
    for (i, key) in keys.iter().enumerate() {
        assert!(!keys[..i].contains(key));
    }
}

/// The planner looks for the exact place of a stretched recording. At this tempo a tick is
/// shorter than a frame of the file, but longer than one that is heard.
#[test]
fn a_stretched_recording_that_slips_by_less_than_a_frame_has_another_key() {
    let mut e = editor(0);
    let track = e.audio_track();
    let fast = NewRecording {
        bpm: Bpm::new(200.0),
        follow_tempo: true,
        ..two_bars(1)
    };
    let clip = e.add_recording(track, fast, 0, 0, "Fast").unwrap();
    let mut slip = |ticks| {
        e.trim_left(&[(clip, ticks)]).unwrap();
        let start = 0;
        e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
        e.trim_right(&[(clip, BAR)]).unwrap();
        let p = e.project();
        (p.audio_spans(track)[0].first_frame, p.freeze_key(track))
    };
    let (before, after) = (slip(8), slip(1));
    assert_eq!(before.0, after.0);
    assert_ne!(before.1, after.1);
}

/// The file can be turned down, so that nothing in it is too loud.
#[test]
fn a_version_with_another_file_or_gain_has_another_key() {
    let mut s = Song::new(editor(0));
    let clip = s.e.project().clip(s.first).unwrap();
    let recipe = s.e.project().recipe_for(clip).unwrap();
    let mut key = |file, gain| {
        let version = s.e.publish_version(NewVersion {
            is_cut: false,
            source: s.source,
            slots: vec![s.organ],
            recipe,
            file: hash(file),
            gain,
            bpm: Bpm::default(),
            beat_zero: 0,
            frames: 1_000,
            length: 2 * BAR,
        });
        s.e.pin_version(s.first, Some(version.unwrap())).unwrap();
        s.key(s.keys).unwrap()
    };
    let first = key(77, 1.0);
    assert_ne!(first, key(77, 0.5));
    assert_ne!(first, key(78, 1.0));
}

/// They are the names of the files, and those stay for months.
#[test]
fn a_track_without_a_side_chain_keeps_its_key_if_it_sounds_the_same() {
    let mut s = Song::new(editor(0));
    s.e.set_signature(BAR, three_four()).unwrap();
    s.e.add_points(Automated::Tempo, &[(9 * BAR, 100.0)])
        .unwrap();
    let keys = s.tracks().map(|track| s.key(track).unwrap());
    let own = keys.map(|key| crate::FileHash(key.own).to_string());
    let kept = [
        // 413ffaa7 up to 0.2.13. A curve goes through 0 dB of its EQ, and there a band begins
        // without a thump now.
        "df3a5118d9abe4cc9b745e063d51a1537fcf93c03dd61a1be24c7d27985b7e93",
        "8662087cf32b726f54dc5ea8a7b96a31e520270d905efdcfadcae7adf1721907",
        "a6889be57f3f932332dac9232218f2c466d4d63dc7624f0ce40a0801961529a2",
        // The drums have a moved marker. Slicing now keeps its attack whole.
        "b4d43a01e0308115d1a04de9371fd962cc5fa5353c639c59b37ce1739596307e",
        "3945df37caa8d7d63bb160c8670521b44e377c3c8ed65caabf36c3a146d7f8ec",
        "949c6f9b6fad9c0441578f62aeaa267b11b290a3960f8f3d2f05a3d5b75f9030",
    ];
    for ((track, now), old) in s.tracks().into_iter().zip(own).zip(kept) {
        assert_eq!(now == old, track != s.drums, "{track:?}: {now}");
    }
    for key in keys {
        let kept = "99c5d0a5a0429ed4544d407d003f66e0d5b58de7fa7c60d105f86e602c255751";
        assert_eq!(crate::FileHash(key.around).to_string(), kept);
    }
}

#[test]
fn a_recording_gets_a_new_freeze_key_only_when_slicing_changes_its_sound() {
    let mut e = editor(0);
    let track = e.audio_track();
    let recording = NewRecording {
        follow_tempo: true,
        ..two_bars(3)
    };
    e.add_recording(track, recording, 0, 0, "Beat").unwrap();
    let key = |e: &Editor| FileHash(e.project().freeze_key(track).unwrap().own).to_string();

    // The keys of this recording before Slicing had an algorithm number.
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let straight = "7cc92ca9ff49147d6f5db07e3b06a69265933a997e1ed9474c6e11161b9a2b9f";
    assert_eq!(key(&e), straight);

    e.set_bpm(Bpm::new(114.).unwrap()).unwrap();
    let old_slicing = "d5ac029a75b1431035e67248100ffba3bc9b36a49979f0a1b833eee59515d9f9";
    assert_ne!(key(&e), old_slicing);
    let old_stretched = "69d69c536d85e902c0f157ec7f7de23de96ae2b941238c9e9c178c9a2d6b3316";
    for mode in [None, Some(FlexMode::Polyphonic)] {
        e.set_track_flex(track, mode).unwrap();
        assert_eq!(key(&e), old_stretched, "{mode:?}");
    }
    e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
    let old_pitch = "d60ebfe9c5a82b8c088b1c35f424e00599f3296e47f0f36103b6e06563c7451d";
    assert_eq!(key(&e), old_pitch);
}

/// 0.2.13 and those before it freeze the old Drums and the old Sampler, and the silence of a Wave
/// Synth that they do not know.
#[test]
fn what_an_old_moss_froze_is_used_only_if_it_sounds_the_same() {
    let own = [(0, 2000), (1, 2101), (2, 2040), (3, 4101)].map(|(number, knob)| {
        let mut e = editor(0);
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        let name = "Instrument".to_owned();
        let device = Device::Instrument { number, name };
        let slot = e.add_slot(track, device, None, None).unwrap();
        e.turn_knobs(slot, &[(knob, Some(1.0))]).unwrap();
        e.chords(track, 0, BAR);
        crate::FileHash(e.project().freeze_key(track).unwrap().own).to_string()
    });
    let old = [
        "b1bf97794426f7ec669044a737eb3d55b71fc56dbc7ae067e4c0b1286ba0a211",
        "533514c0cfb58fd784d726f1d615494ee872c3fb510d3c5d47b45af03faddb0c",
        "9fe642e1636dfe6b1873e5924d1d172bf7c6aef721c70e2612d6796855c179fd",
        "8834903eafc212742ce61989719fff529afa544886698789a4e46973534159cc",
    ];
    let is_used = [0, 1, 2, 3].map(|number| own[number] == old[number]);
    assert_eq!(is_used, [true, false, false, false]);
}

#[test]
fn a_controller_or_signature_with_another_value_has_another_key() {
    let mut s = Song::new(editor(0));
    let mut key = |edit: &dyn Fn(&mut Song)| {
        edit(&mut s);
        let key = s.key(s.keys).unwrap();
        s.e.undo(UndoScope::Everything).unwrap();
        key
    };
    let [half, full] = [0.5, 1.0]
        .map(|amount| key(&|s| drop(s.e.add_controls(s.source, &[pedal(0, amount)]).unwrap())));
    assert_ne!(half, full);
    let [three, four, later] = [(BAR, 3), (BAR, 4), (2 * BAR, 3)].map(|(start, beats)| {
        key(&|s| {
            s.e.set_signature(start, TimeSignature::new(beats, 8))
                .unwrap()
        })
    });
    assert_ne!(three, four);
    assert_ne!(three, later);
}

#[test]
fn what_moss_does_by_itself_leaves_the_sound_alone() {
    let mut s = Song::new(editor(0));
    let before = s.key(s.keys);
    assert!(before.is_some());
    s.e.set_plugin_build(s.organ, Some([7; 16])).unwrap();
    s.e.set_parameter_names(s.gain, |_| Some("Cutoff".to_owned()))
        .unwrap();
    s.e.render(s.second).unwrap();
    assert_eq!(s.key(s.keys), before);
}

#[test]
fn some_tracks_cannot_be_frozen() {
    let mut s = Song::new(editor(0));
    assert_eq!(s.key(s.hall), None, "a bus");
    assert_eq!(s.key(TrackId::OUTPUT), None);
    let folder =
        s.e.create_track_stack(&[s.keys], StackKind::Folder, "")
            .unwrap();
    assert_eq!(s.key(folder), None);
    s.e.delete_tracks(&[s.voice]).unwrap();
    assert_eq!(s.key(s.voice), None);
    s.e.delete_clips(&[s.beat]).unwrap();
    assert_eq!(s.key(s.drums), None, "without regions");
    // This Moss cannot know how a newer one would play it.
    let mut next = plugin("Echo", false);
    if let Device::Plugin(plugin) = &mut next {
        plugin.format = crate::PluginFormat::Other("next".into());
    }
    for device in [Device::Unknown, next] {
        assert!(s.key(s.lead).is_some());
        s.e.group_for_plugins("Add", |e| {
            let slot = SlotId(e.new_id());
            let device = crate::project::value::Birth::Slot(Box::new(device));
            e.put(slot, crate::Field::BIRTH, device);
            e.put(slot, crate::Field::STRIP, crate::Value::Strip(s.lead, 0));
            Ok(())
        })
        .unwrap();
        assert_eq!(s.key(s.lead), None);
        s.e.undo(UndoScope::Everything).unwrap();
    }
}

// ---- the gate --------------------------------------------------------------

impl Song {
    fn freeze(&mut self, tracks: &[TrackId]) {
        self.e.set_frozen(tracks.iter().copied().collect());
    }

    fn refused(&self, tracks: &[TrackId], error: EditError) {
        let names = tracks.iter().map(|track| {
            let name = &self.e.project().track(*track).unwrap().name;
            (*track, name.clone())
        });
        let EditError::Frozen(frozen) = error else {
            panic!("{error}");
        };
        assert_eq!(frozen, names.collect::<Vec<_>>());
    }
}

/// Two edits as one gesture, in both orders.
fn both_ways(
    frozen: fn(&Song) -> TrackId,
    a: fn(&mut Editor, &Song) -> Result<(), EditError>,
    b: fn(&mut Editor, &Song) -> Result<(), EditError>,
) -> [Result<(), EditError>; 2] {
    [(a, b), (b, a)].map(|(first, second)| {
        let mut s = Song::new(editor(0));
        let track = frozen(&s);
        s.freeze(&[track]);
        let mut e = std::mem::replace(&mut s.e, editor(1));
        e.group("Both", |e| {
            first(e, &s)?;
            second(e, &s)
        })
    })
}

#[test]
fn an_own_edit_of_a_frozen_track_is_refused_and_leaves_nothing_behind() {
    for (track, (name, changes, edit)) in rows() {
        let mut s = Song::new(editor(0));
        let track = track(&s);
        s.freeze(&[track]);
        s.e.take_outgoing();
        s.e.take_dirty();
        let before = (s.e.project().clone(), s.e.document().clone());
        let steps = s.e.history_len();
        let result = edit(&mut s);
        if *changes != Own {
            result.unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(s.e.history_len(), steps + 1, "{name}");
            continue;
        }
        let error = result.map(|()| name).unwrap_err();
        s.refused(&[track], error);
        assert!(*s.e.project() == before.0, "{name}");
        assert!(*s.e.document() == before.1, "{name}");
        assert_eq!(s.e.history_len(), steps, "{name}");
        assert!(s.e.take_outgoing().is_empty(), "{name}");
        assert!(s.e.take_dirty().is_empty(), "{name}");
        // Everything goes on, also this track after it is thawed.
        s.e.set_volume(track, -3.0).unwrap();
        s.freeze(&[]);
        edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
        check(&s.e);
    }
}

#[test]
fn a_gesture_on_several_tracks_is_refused_as_a_whole() {
    let mut s = Song::new(editor(0));
    s.freeze(&[s.keys, s.voice, s.solo]);
    let before = s.e.document().clone();
    let agent = crate::Agent {
        task: 1,
        name: "Codex".to_owned(),
    };
    for agent in [None, Some(agent)] {
        s.e.set_agent(agent);
        let clips = [s.first, s.beat, s.other];
        let error = s.e.mute_clips(&clips, true).unwrap_err();
        assert_eq!(
            error.to_string(),
            "“Inst 1” and “Audio 1” are frozen. Unfreeze them first."
        );
        s.refused(&[s.keys, s.voice], error);
        assert_eq!(*s.e.document(), before);
    }
    let error = s.e.mute_clips(&[s.first], true).unwrap_err();
    assert_eq!(error.to_string(), "“Inst 1” is frozen. Unfreeze it first.");
}

#[test]
fn an_edit_that_ends_where_it_began_passes() {
    let mut s = Song::new(editor(0));
    s.freeze(&[s.keys]);
    s.e.group("There and Back", |e| {
        e.mute_clips(&[s.first], true)?;
        e.mute_clips(&[s.first], false)?;
        e.rename_clips(&[s.first], "Verse")
    })
    .unwrap();
}

/// So its file is still there if it comes back.
#[test]
fn a_frozen_track_that_goes_away_has_not_changed() {
    let mut s = Song::new(editor(0));
    s.freeze(&[s.keys]);
    s.e.group("Tidy Up", |e| {
        e.delete_clips(&[s.first])?;
        e.delete_tracks(&[s.keys])
    })
    .unwrap();
    assert!(s.e.take_edited().is_empty());
}

#[test]
fn a_part_that_fails_does_not_hide_what_was_written_before_it() {
    let mut s = Song::new(editor(0));
    s.freeze(&[s.keys]);
    let result = s.e.group("Mute", |e| {
        e.put(s.first, crate::Field::MUTED, true);
        let failed: Result<(), _> = e.group("", |e| {
            e.put(s.second, crate::Field::MUTED, true);
            Err(EditError::NeedsRecording)
        });
        assert!(failed.is_err());
        Ok(())
    });
    s.refused(&[s.keys], result.unwrap_err());
}

#[test]
fn the_notes_of_an_alias_belong_to_the_frozen_track_too() {
    let mut s = Song::new(editor(0));
    let (clip, track, start) = (s.first, s.lead, 4 * BAR);
    let alias =
        s.e.copy_clips(&[ClipTarget { clip, track, start }], true)
            .unwrap()[0];
    s.freeze(&[s.keys]);
    s.e.trim_left(&[(alias, 4 * BAR + BEAT)]).unwrap();
    let error = s.e.add_notes(s.source, &[note(0, BEAT, 90)]).unwrap_err();
    s.refused(&[s.keys], error);
}

/// Each part of a comp plays a recording of its own.
#[test]
fn every_take_in_a_comp_belongs_to_the_frozen_track() {
    let mut s = Song::new(editor(0));
    s.e.set_track_flex(s.solo, Some(FlexMode::Pitch)).unwrap();
    let takes = [0, 1].map(|index| s.take(index));
    let part = |(bar, take)| Stroke {
        start: bar * BAR,
        end: (bar + 1) * BAR,
        take: Some(take),
    };
    s.e.comp(s.takes, &[(0, takes[1]), (1, takes[0])].map(part))
        .unwrap();
    s.freeze(&[s.solo]);
    for (take, from) in [(takes[1], 200_000), (takes[0], 100_000)] {
        let note = PitchNote::new(from, from + 10_000, 6900);
        let target = PitchTarget(s.takes, Some(take));
        let result = s.e.shift_pitch(target, &[note], 100);
        s.refused(&[s.solo], result.unwrap_err());
    }
}

#[test]
fn the_tempo_passes_and_what_comes_with_it_is_judged_by_itself() {
    let tempo = |e: &mut Editor, _: &Song| e.set_bpm(Bpm::new(97.0).unwrap());
    let fader = |e: &mut Editor, s: &Song| {
        e.set_volume(s.voice, -5.0)?;
        e.set_pan(s.voice, 0.5)?;
        let curve = Automated::Volume(s.voice);
        e.add_points(curve, &[(0, -3.0), (BAR, 0.0)]).map(drop)
    };
    for result in both_ways(|s| s.voice, tempo, fader) {
        result.unwrap();
    }
    let gain = |e: &mut Editor, s: &Song| e.set_clip_gain(&[s.other], -3.0);
    for result in both_ways(|s| s.voice, tempo, gain) {
        assert!(matches!(result, Err(EditError::Frozen(_))));
    }
}

#[test]
fn a_loop_that_another_track_makes_longer_passes() {
    let mut s = Song::new(editor(0));
    s.e.loop_clips(&[s.second], Loop::UntilNext).unwrap();
    s.freeze(&[s.keys]);
    let before = s.key(s.keys);
    s.e.add_midi_clip(s.lead, 9 * BAR, BAR, "").unwrap();
    assert_eq!(Changes::between(before, s.key(s.keys)), Own);
}

#[test]
fn what_nobody_decided_passes_the_gate() {
    let mut s = Song::new(editor(0));
    let late =
        s.e.add_slot(s.keys, plugin("Late", false), None, None)
            .unwrap();
    s.e.mute_clips(&[s.first], true).unwrap();
    s.freeze(&[s.keys]);

    // Moss itself.
    let before = s.key(s.keys);
    s.e.set_first_state(late, hash(93)).unwrap();
    assert_eq!(Changes::between(before, s.key(s.keys)), Own);

    // A take that has been played already. After it, the gate is there again.
    let record = |e: &mut Editor, bar| {
        let notes = [note(0, BEAT, 70)];
        e.record_midi(s.keys, None, bar * BAR, (bar + 1) * BAR, &notes, &[])
    };
    s.e.land(|e| record(e, 8)).unwrap();
    let error = s.e.group("Record", |e| record(e, 9)).unwrap_err();
    s.refused(&[s.keys], error);
    let failed = s.e.land(|_| Err::<(), _>(EditError::NeedsRecording));
    assert!(matches!(failed, Err(EditError::NeedsRecording)));
    assert!(s.e.group("Record", |e| record(e, 9)).is_err());

    // The history.
    assert_eq!(s.e.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(s.e.undo(UndoScope::Edits).unwrap(), "Mute Region");
    assert_eq!(s.e.redo(UndoScope::Edits).unwrap(), "Mute Region");

    // A track that goes takes its freeze along.
    s.e.delete_tracks(&[s.keys]).unwrap();
    s.e.undo(UndoScope::Edits).unwrap();
    assert!(s.e.project().track(s.keys).is_some());
}

#[test]
fn the_edits_of_others_pass_the_gate() {
    let mut band = Band::new(2);
    let track = band.editors[0]
        .add_track(TrackKind::Instrument, "Bass", None)
        .unwrap();
    let clip = band.editors[0].chords(track, 0, BAR);
    band.sync_all();
    band.editors[0].set_frozen([track].into());
    band.editors[1].mute_clips(&[clip], true).unwrap();
    band.sync_all();
    assert!(band.editors[0].project().clip(clip).unwrap().muted);
}

#[test]
fn an_edit_that_is_only_tried_passes_and_changes_nothing() {
    let mut s = Song::new(editor(0));
    s.freeze(&[s.keys]);
    let before = s.key(s.keys);
    let (tried, _) = s.e.preview(|e| e.mute_clips(&[s.first], true)).unwrap();
    assert_ne!(tried.freeze_key(s.keys), before);

    // Also as a part of an edit, which is judged by what it has done itself.
    let mut around = |edit: fn(&mut Editor, &Song) -> Result<(), EditError>| {
        let mut e = std::mem::replace(&mut s.e, editor(1));
        let result = e.group("Try", |e| {
            e.preview(|e| e.mute_clips(&[s.first], true))?;
            edit(e, &s)?;
            e.preview(|e| e.mute_clips(&[s.second], true)).map(drop)
        });
        s.e = e;
        result
    };
    around(|e, s| e.set_volume(s.keys, -3.0)).unwrap();
    let error = around(|e, s| e.mute_clips(&[s.first], true)).unwrap_err();
    s.refused(&[s.keys], error);
    assert_eq!(s.key(s.keys), before);
}

#[test]
fn the_gate_stays_when_another_alternative_is_opened() {
    let scratch = Scratch::new("freeze-alternative");
    let mut s = Song::new(Editor::create(&scratch.project(), person(0)).unwrap());
    s.freeze(&[s.keys]);
    s.e.new_alternative("Slow").unwrap();
    s.e.open_alternative(crate::ChangeId::MAIN).unwrap();
    let error = s.e.mute_clips(&[s.first], true).unwrap_err();
    s.refused(&[s.keys], error);
}

/// Its file must not come back into play long after somebody went on with the track.
#[test]
fn an_own_edit_of_a_changed_track_is_noted() {
    for (track, (name, changes, edit)) in rows() {
        let mut s = Song::new(editor(0));
        let track = track(&s);
        s.e.set_changed_since_freeze([track].into());
        edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
        let edited = s.e.take_edited();
        assert_eq!(edited.contains(&track), *changes == Own, "{name}");
        assert!(s.e.take_edited().is_empty());
    }
}

#[test]
fn a_region_that_goes_elsewhere_or_away_changes_the_track_where_it_was() {
    let mut s = Song::new(editor(0));
    s.e.set_changed_since_freeze([s.keys, s.solo].into());
    s.e.delete_clips(&[s.first]).unwrap();
    assert_eq!(s.e.take_edited(), [s.keys].into());
    s.e.delete_tracks(&[s.keys]).unwrap();
    s.e.undo(UndoScope::Edits).unwrap();
    s.e.undo(UndoScope::Edits).unwrap();
    assert!(s.e.take_edited().is_empty());
}

#[test]
fn a_file_is_in_time_until_the_tempo_changes() {
    let mut s = Song::new(editor(0));
    let key = s.key(s.keys).unwrap();
    s.e.mute_clips(&[s.first], true).unwrap();
    assert!(key.is_in_time(s.e.project()));
    s.e.set_bpm(crate::Bpm::new(97.0).unwrap()).unwrap();
    assert!(!key.is_in_time(s.e.project()));
}

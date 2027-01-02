//! A frozen track with an effect that hears other tracks. What they play is in the file too, so
//! it belongs to the key: to the half that says what the track follows.

use super::*;

type Row = (
    &'static str,
    Changes,
    fn(&mut Chain) -> Result<(), EditError>,
);

/// Three strips play into the drums. These hold the gate of the pad open, and the voice steers
/// an effect on them.
struct Chain {
    e: Editor,
    pad: TrackId,
    gate: SlotId,
    echo: SlotId,
    /// Notes through an instrument and an effect, and another effect that is bypassed. The
    /// drums are its output.
    kick: TrackId,
    boom: SlotId,
    click: SlotId,
    asleep: SlotId,
    hits: ClipId,
    /// Not to the drums.
    kick_to_hall: SendId,
    /// Beside its output.
    kick_to_drums: SendId,
    /// A recording that goes to the drums behind its fader and its pan.
    snare: TrackId,
    bright: SlotId,
    crack: ClipId,
    snare_send: SendId,
    /// One that goes there in front of them.
    hat: TrackId,
    drums: TrackId,
    /// Another way to the drums.
    room: TrackId,
    glue: SlotId,
    voice: TrackId,
    word: ClipId,
    /// The folder with the kick and the snare.
    band: TrackId,
    hall: TrackId,
    /// Has nothing to do with all that.
    lead: TrackId,
}

impl Chain {
    fn new(mut e: Editor) -> Self {
        let pad = e.synth_track("Organ");
        e.chords(pad, 0, 2 * BAR);
        let add = |e: &mut Editor, track, device| {
            let slot = e.add_slot(track, device, None, Some(hash(91)));
            slot.unwrap()
        };
        let gate = add(&mut e, pad, plugin("Gate", false));
        let echo = add(&mut e, pad, plugin("Echo", false));
        let (_, hall) = e.add_send_to_new_bus(pad, "Hall").unwrap();

        let kick = e.synth_track("Boom");
        let boom = e.project().slots(kick)[0].id;
        let click = add(&mut e, kick, plugin("Click", false));
        let asleep = add(&mut e, kick, equalizer());
        e.bypass_slot(asleep, true).unwrap();
        let hits = e.chords(kick, 0, BAR);
        let kick_to_hall = e.add_send(kick, hall).unwrap();

        let drums = e.add_track(TrackKind::Bus, "Drums", None).unwrap();
        e.set_output(&[kick], drums).unwrap();
        let glue = add(&mut e, drums, plugin("Glue", false));
        let kick_to_drums = e.add_send(kick, drums).unwrap();
        let room = e.add_track(TrackKind::Bus, "Room", None).unwrap();
        e.set_output(&[room], drums).unwrap();
        let mut record = |file, start| {
            let track = e.audio_track();
            let clip = e.add_recording(track, two_bars(file), start, start, "");
            (track, clip.unwrap())
        };
        let (snare, crack) = record(1, BAR);
        let (hat, _) = record(2, 0);
        let (voice, word) = record(3, 0);
        let bright = add(&mut e, snare, equalizer());
        let [snare_send, hat_send] = [snare, hat].map(|track| {
            let send = e.add_send(track, drums).unwrap();
            e.set_send_level(send, -6.0).unwrap();
            send
        });
        e.set_send_tap(hat_send, Tap::PreFader).unwrap();
        e.set_side_chain(&[glue], Some(voice)).unwrap();
        e.set_side_chain(&[gate], Some(drums)).unwrap();
        let band = e.create_track_stack(&[kick, snare], StackKind::Folder, "Band");

        let lead = e.synth_track("Lead");
        e.chords(lead, 0, BAR);
        Self {
            pad,
            gate,
            echo,
            kick,
            boom,
            click,
            asleep,
            hits,
            kick_to_hall,
            kick_to_drums,
            snare,
            bright,
            crack,
            snare_send,
            hat,
            drums,
            room,
            glue,
            voice,
            word,
            band: band.unwrap(),
            hall,
            lead,
            e,
        }
    }

    fn key(&self) -> Option<FreezeKey> {
        self.e.project().freeze_key(self.pad)
    }

    fn source(&self) -> SourceId {
        self.e.project().clip(self.hits).unwrap().source
    }

    fn put(&mut self, clip: ClipId, track: TrackId, start: Ticks) -> Result<(), EditError> {
        self.e.move_clips(&[ClipTarget { clip, track, start }])
    }
}

/// Edits of the strips that steer the pad, and of what lies around them.
const STEERING: &[Row] = &[
    // Ways.
    ("a track that goes elsewhere", Around, |s| {
        s.e.set_output(&[s.kick], TrackId::OUTPUT)
    }),
    ("a track that goes nowhere", Around, |s| {
        s.e.set_output(&[s.kick], None)
    }),
    ("a track that takes another way", Around, |s| {
        s.e.set_output(&[s.kick], s.room)
    }),
    ("another track that goes there", Around, |s| {
        s.e.set_output(&[s.lead], s.drums)
    }),
    ("another send", Around, |s| {
        s.e.add_send(s.voice, s.drums).map(drop)
    }),
    ("a send that goes elsewhere", Around, |s| {
        s.e.set_send_target(s.snare_send, s.hall)
    }),
    ("a send that takes another way", Around, |s| {
        s.e.set_send_target(s.snare_send, s.room)
    }),
    ("a bypassed send", Around, |s| {
        s.e.bypass_send(s.snare_send, true)
    }),
    ("a send less", Around, |s| s.e.remove_send(s.snare_send)),
    ("a track less", Around, |s| s.e.delete_tracks(&[s.snare])),
    ("a track of others in front of them", Around, |s| {
        s.e.set_side_chain(&[s.glue], Some(s.lead))
    }),
    ("nothing any more in front of them", Around, |s| {
        s.e.set_side_chain(&[s.glue], None)
    }),
    // Taps.
    ("a send in front of the pan", Around, |s| {
        s.e.set_send_tap(s.snare_send, Tap::PostFader)
    }),
    ("a send in front of the fader", Around, |s| {
        s.e.set_send_tap(s.snare_send, Tap::PreFader)
    }),
    ("the tap of a send beside the output", Around, |s| {
        s.e.set_send_tap(s.kick_to_drums, Tap::PreFader)
    }),
    // Levels.
    ("the fader of a track", Around, |s| {
        s.e.set_volume(s.kick, -7.0)
    }),
    ("the curve of its fader", Around, |s| {
        let points = [(0, -9.0), (BAR, 0.0)];
        s.e.add_points(Automated::Volume(s.kick), &points).map(drop)
    }),
    ("a bent line of its fader", Around, |s| {
        let line = [bent(0, -9.0), bent(BAR, 0.0)];
        s.e.add_course(Automated::Volume(s.kick), &line).map(drop)
    }),
    ("its pan", Around, |s| s.e.set_pan(s.kick, 0.3)),
    ("the curve of its pan", Around, |s| {
        let points = [(0, -0.5), (BAR, 0.5)];
        s.e.add_points(Automated::Pan(s.kick), &points).map(drop)
    }),
    ("the fader in front of a send", Around, |s| {
        s.e.set_volume(s.snare, -7.0)
    }),
    ("the pan in front of a send", Around, |s| {
        s.e.set_pan(s.snare, 0.3)
    }),
    ("the level of a send", Around, |s| {
        s.e.set_send_level(s.snare_send, -3.0)
    }),
    ("the curve of a send", Around, |s| {
        let points = [(0, -9.0), (BAR, 0.0)];
        s.e.add_points(Automated::Level(s.snare_send), &points)
            .map(drop)
    }),
    ("the fader of the folder", Around, |s| {
        s.e.set_volume(s.band, -7.0)
    }),
    ("the curve of the folder", Around, |s| {
        let points = [(0, -9.0), (BAR, 0.0)];
        s.e.add_points(Automated::Volume(s.band), &points).map(drop)
    }),
    ("a bus instead of the folder", Around, |s| {
        s.e.convert_folder_stack(s.band).map(drop)
    }),
    // Mutes.
    ("a muted track", Around, |s| {
        s.e.mute_tracks(&[s.kick], true)
    }),
    (
        "a muted track with a send in front of the fader",
        Around,
        |s| s.e.mute_tracks(&[s.hat], true),
    ),
    ("the muted bus", Around, |s| {
        s.e.mute_tracks(&[s.drums], true)
    }),
    ("a muted track in front of them", Around, |s| {
        s.e.mute_tracks(&[s.voice], true)
    }),
    ("the muted folder", Around, |s| {
        s.e.mute_tracks(&[s.band], true)
    }),
    ("the curve of a mute", Around, |s| {
        let points = [(0, 1.0), (BAR, 0.0)];
        s.e.add_points(Automated::Mute(s.hat), &points).map(drop)
    }),
    // Regions.
    ("a region that moves", Around, |s| {
        s.put(s.crack, s.snare, 0)
    }),
    ("a region that goes to another track", Around, |s| {
        s.put(s.crack, s.hat, 5 * BAR)
    }),
    ("a region that comes from another track", Around, |s| {
        let clip = s.e.project().clips_on(s.lead).next().unwrap().id;
        s.put(clip, s.kick, 4 * BAR)
    }),
    ("a region in the last bar of the file", Around, |s| {
        let clip = s.e.project().clips_on(s.lead).next().unwrap().id;
        s.put(clip, s.kick, 16 * BAR)
    }),
    ("a muted region", Around, |s| {
        s.e.mute_clips(&[s.hits], true)
    }),
    ("a trimmed region", Around, |s| {
        s.e.trim_left(&[(s.hits, BEAT)])
    }),
    ("the gain of a region", Around, |s| {
        s.e.set_clip_gain(&[s.crack], -3.0)
    }),
    ("a looped region", Around, |s| {
        s.e.loop_clips(&[s.hits], Loop::Until(3 * BAR))
    }),
    ("a region in front of them", Around, |s| {
        s.e.delete_clips(&[s.word])
    }),
    // Notes. A freeze plays the instruments, so no version says what they are.
    ("a new note", Around, |s| {
        s.e.add_notes(s.source(), &[note(0, BEAT, 90)]).map(drop)
    }),
    ("a louder note", Around, |s| {
        let note = s.e.project().notes(s.source())[0].id;
        s.e.set_velocity(s.source(), &[note], 127)
    }),
    ("a pedal", Around, |s| {
        s.e.add_controls(s.source(), &[pedal(0, 1.0), pedal(BEAT, 0.0)])
            .map(drop)
    }),
    ("an arpeggiator", Around, |s| {
        s.e.insert_midi_effect(s.kick, MidiEffect::Arpeggiator, None)
            .map(drop)
    }),
    // Inserts and their curves.
    ("the settings of an instrument", Around, |s| {
        s.e.set_slot_state(s.boom, hash(92))
    }),
    ("the settings of an effect", Around, |s| {
        s.e.set_slot_state(s.click, hash(92))
    }),
    ("the settings of an effect of the bus", Around, |s| {
        s.e.set_slot_state(s.glue, hash(92))
    }),
    ("a knob", Around, |s| {
        s.e.turn_knobs(s.bright, &[(301, Some(100.0))])
    }),
    ("a bypassed effect", Around, |s| {
        s.e.bypass_slot(s.click, true)
    }),
    ("a bypassed effect of the bus", Around, |s| {
        s.e.bypass_slot(s.glue, true)
    }),
    ("an effect that is heard again", Around, |s| {
        s.e.bypass_slot(s.asleep, false)
    }),
    ("an effect more on the bus", Around, |s| {
        s.e.add_slot(s.drums, equalizer(), None, None).map(drop)
    }),
    ("an effect less", Around, |s| s.e.remove_slot(s.bright)),
    ("the curve of a knob", Around, |s| {
        s.e.add_points(Automated::Knob(s.bright, 302), &[(0, 0.2), (BAR, 0.9)])
            .map(drop)
    }),
    ("a bent line of a plug-in in a region", Around, |s| {
        let line = [bent(0, 0.1), bent(3 * BEAT, 0.8)];
        s.e.add_course(Automated::Parameter(s.click, 7), &line)
            .map(drop)
    }),
    ("the curve of a plug-in on the bus", Around, |s| {
        s.e.add_points(Automated::Parameter(s.glue, 7), &[(0, 0.1), (BAR, 0.8)])
            .map(drop)
    }),
    ("the time signature", Around, |s| {
        s.e.set_signature(BAR, three_four())
    }),
    // Behind it.
    ("the fader of the bus", Nothing, |s| {
        s.e.set_volume(s.drums, -7.0)
    }),
    ("the curve of the bus", Nothing, |s| {
        let points = [(0, -9.0), (BAR, 0.0)];
        s.e.add_points(Automated::Volume(s.drums), &points)
            .map(drop)
    }),
    ("the pan of the bus", Nothing, |s| s.e.set_pan(s.drums, 0.3)),
    ("the bus that goes elsewhere", Nothing, |s| {
        s.e.set_output(&[s.drums], s.hall)
    }),
    ("a send of the bus", Nothing, |s| {
        s.e.add_send(s.drums, s.hall).map(drop)
    }),
    ("the fader behind the tap", Nothing, |s| {
        s.e.set_volume(s.hat, -7.0)
    }),
    ("the pan behind the tap", Nothing, |s| {
        s.e.set_pan(s.hat, 0.3)
    }),
    ("the fader of a track in front of them", Nothing, |s| {
        s.e.set_volume(s.voice, -7.0)
    }),
    ("the output of a track that only sends", Nothing, |s| {
        s.e.set_output(&[s.hat], s.hall)
    }),
    ("the fader of the pad", Nothing, |s| {
        s.e.set_volume(s.pad, -7.0)
    }),
    ("the muted pad", Nothing, |s| {
        s.e.mute_tracks(&[s.pad], true)
    }),
    ("Stereo Out", Nothing, |s| {
        s.e.set_volume(TrackId::OUTPUT, -7.0)
    }),
    // After it. The file ends 30 seconds after the last region of the pad.
    ("a region after the file", Nothing, |s| {
        let clip = s.e.project().clips_on(s.lead).next().unwrap().id;
        s.put(clip, s.kick, 17 * BAR)
    }),
    ("a recording after the file", Nothing, |s| {
        s.e.add_recording(s.hat, two_bars(1), 17 * BAR, 17 * BAR, "")
            .map(drop)
    }),
    // Beside it.
    ("a send to another bus", Nothing, |s| {
        s.e.set_send_level(s.kick_to_hall, -3.0)
    }),
    ("the fader of another bus", Nothing, |s| {
        s.e.set_volume(s.hall, -7.0)
    }),
    ("an effect of another bus", Nothing, |s| {
        s.e.add_slot(s.hall, equalizer(), None, None).map(drop)
    }),
    ("another track", Nothing, |s| {
        s.e.group("Lead", |e| {
            e.add_midi_clip(s.lead, 4 * BAR, BAR, "")?;
            e.mute_tracks(&[s.lead], true)
        })
    }),
    ("a side chain of another track", Nothing, |s| {
        let lead = s.e.project().slots(s.lead)[0].id;
        s.e.group("Lead", |e| {
            let gate = e.add_slot(s.lead, plugin("Gate", false), None, None)?;
            e.move_slot(gate, s.lead, 0)?;
            e.set_slot_state(lead, hash(92))?;
            e.set_side_chain(&[gate], Some(s.drums))
        })
    }),
    ("a knob of a bypassed effect", Nothing, |s| {
        s.e.turn_knobs(s.asleep, &[(301, Some(100.0))])
    }),
    ("a cut in a recording that nobody hears", Nothing, |s| {
        s.e.split_clips(&[s.crack], 2 * BAR).map(drop)
    }),
    ("a cut in notes that nobody hears", Nothing, |s| {
        s.e.split_clips(&[s.hits], 2 * BEAT).map(drop)
    }),
    ("a name", Nothing, |s| s.e.rename_track(s.kick, "Bass Drum")),
    ("a marker", Nothing, |s| {
        s.e.add_marker(BAR, "Verse").map(drop)
    }),
];

/// Edits of the pad.
const PAD: &[Row] = &[
    ("another side chain", Both, |s| {
        s.e.set_side_chain(&[s.gate], Some(s.voice))
    }),
    ("no side chain", Both, |s| {
        s.e.set_side_chain(&[s.gate], None)
    }),
    ("a bypassed effect with a side chain", Both, |s| {
        s.e.bypass_slot(s.gate, true)
    }),
    ("another effect with a side chain", Both, |s| {
        s.e.set_side_chain(&[s.echo], Some(s.lead))
    }),
    ("another effect that hears the same", Own, |s| {
        s.e.set_side_chain(&[s.echo], Some(s.drums))
    }),
    ("the order of the effects", Own, |s| {
        s.e.move_slot(s.echo, s.pad, 0)
    }),
    ("a new note", Own, |s| {
        let clip = s.e.project().clips_on(s.pad).next().unwrap();
        s.e.add_notes(clip.source, &[note(0, BEAT, 90)]).map(drop)
    }),
];

#[test]
fn what_a_detector_hears_changes_what_is_around() {
    let mut wrong = Vec::new();
    for (name, expected, edit) in STEERING.iter().chain(PAD) {
        let mut s = Chain::new(editor(0));
        let before = s.key();
        assert!(before.is_some(), "it can be frozen");
        let steps = s.e.history_len();
        edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(s.e.history_len(), steps + 1, "{name}");
        let after = s.key();
        let changes = Changes::between(before, after);
        if changes != *expected || after.is_none() {
            wrong.push(format!("{name}: {changes:?}, not {expected:?}"));
        }
        // The file plays on until the plug-ins do.
        assert!(before.unwrap().is_in_time(s.e.project()), "{name}");
        s.e.undo(UndoScope::Everything).unwrap();
        assert_eq!(s.key(), before, "undo of {name}");
        s.e.redo(UndoScope::Everything).unwrap();
        assert_eq!(s.key(), after, "redo of {name}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_steers_a_frozen_track_can_be_edited() {
    for (name, _, edit) in STEERING {
        let mut s = Chain::new(editor(0));
        s.e.set_frozen([s.pad].into());
        edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(s.e.take_edited().is_empty(), "{name}");
    }
    for (name, _, edit) in PAD {
        let mut s = Chain::new(editor(0));
        s.e.set_frozen([s.pad].into());
        let before = s.e.document().clone();
        let error = edit(&mut s).map(|()| name).unwrap_err();
        assert_eq!(
            error.to_string(),
            "“Inst 1” is frozen. Unfreeze it first.",
            "{name}"
        );
        assert_eq!(*s.e.document(), before, "{name}");
    }
}

#[test]
fn a_curve_counts_up_to_the_end_of_the_file() {
    let curves: [fn(&Chain) -> Automated; 3] = [
        |s| Automated::Volume(s.kick),
        |s| Automated::Knob(s.bright, 302),
        |s| Automated::Parameter(s.glue, 7),
    ];
    for of in curves {
        let mut s = Chain::new(editor(0));
        let of = of(&s);
        let points = [(0, 0.2), (18 * BAR, 0.2), (20 * BAR, 0.9)];
        s.e.add_points(of, &points).unwrap();
        let before = s.key();
        let last = s.e.project().points(of)[2].id;
        s.e.delete_points(of, &[last]).unwrap();
        assert_eq!(s.key(), before, "{of:?}");
        s.e.add_points(of, &[(16 * BAR, 0.9)]).unwrap();
        assert_ne!(s.key(), before, "{of:?}");
    }
}

#[test]
fn a_pedal_counts_up_to_the_end_of_the_file() {
    let mut s = Chain::new(editor(0));
    let before = s.key();
    let late = s.e.chords(s.kick, 18 * BAR, BAR);
    let source = s.e.project().clip(late).unwrap().source;
    let pedals = [pedal(0, 1.0), pedal(BEAT, 0.0)];
    s.e.add_controls(source, &pedals).unwrap();
    assert_eq!(s.key(), before);
    s.e.add_controls(s.source(), &pedals).unwrap();
    assert_ne!(s.key(), before);
}

/// So that undo can bring the file back, but not after an edit of the track itself.
#[test]
fn only_an_edit_of_the_track_itself_gives_up_its_file() {
    for (rows, is_given_up) in [(STEERING, false), (PAD, true)] {
        for (name, _, edit) in rows {
            let mut s = Chain::new(editor(0));
            s.e.set_changed_since_freeze([s.pad].into());
            edit(&mut s).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(s.e.take_edited().contains(&s.pad), is_given_up, "{name}");
        }
    }
}

/// Whoever plays the file looks at the key again when one of the strips that steered the track
/// up to then has changed, or one that steers it now. A way that is gone leads nowhere any more.
#[test]
fn what_steers_a_track_marks_it_as_changed() {
    let mut wrong = Vec::new();
    for (name, changes, edit) in STEERING.iter().chain(PAD) {
        let mut s = Chain::new(editor(0));
        s.e.take_dirty();
        let mut step = |s: &mut Chain, how: &str, step: &dyn Fn(&mut Chain)| {
            let steering = s.e.project().steering(s.pad);
            step(s);
            let dirty = s.e.take_dirty();
            let is_marked =
                dirty.time || dirty.tracks.contains(&s.pad) || !dirty.tracks.is_disjoint(&steering);
            if *changes != Nothing && !is_marked {
                wrong.push(format!("{how}{name}"));
            }
        };
        step(&mut s, "", &|s| edit(s).unwrap());
        step(&mut s, "undo of ", &|s| {
            s.e.undo(UndoScope::Everything).unwrap();
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_song_that_is_opened_again_has_the_same_key_with_a_side_chain() {
    let scratch = Scratch::new("freeze-chain-keys");
    for (i, (name, _, edit)) in STEERING.iter().chain(PAD).enumerate() {
        let path = scratch.0.join(format!("{i}.moss"));
        let mut s = Chain::new(Editor::create(&path, person(0)).unwrap());
        edit(&mut s).unwrap();
        let (track, key) = (s.pad, s.key());
        assert!(key.is_some(), "{name}");
        drop(s);
        let (e, _) = Editor::open(&path, person(0)).unwrap();
        assert_eq!(e.project().freeze_key(track), key, "{name}");
    }
}

/// The effect hears nothing any more. The track itself was not edited.
#[test]
fn the_strip_that_steers_a_frozen_track_can_go_and_come_back() {
    let mut s = Chain::new(editor(0));
    let before = s.key();
    s.e.set_frozen([s.pad].into());
    s.e.take_dirty();
    s.e.delete_tracks(&[s.drums]).unwrap();
    assert_eq!(s.e.project().slot(s.gate).unwrap().side_chain, None);
    assert_eq!(Changes::between(before, s.key()), Both);
    assert!(s.e.take_dirty().tracks.contains(&s.pad));
    assert!(s.e.take_edited().is_empty());
    s.e.undo(UndoScope::Edits).unwrap();
    assert_eq!(s.key(), before);
    assert!(s.e.take_dirty().tracks.contains(&s.pad));
}

#[test]
fn the_tempo_is_told_apart_from_what_steers_a_track() {
    let mut s = Chain::new(editor(0));
    let before = s.key().unwrap();
    s.e.set_bpm(Bpm::new(97.0).unwrap()).unwrap();
    let after = s.key().unwrap();
    assert!(!before.is_in_time(s.e.project()));
    assert!(after.is_in_time(s.e.project()));
    // Without a side chain, it is the same.
    s.e.set_side_chain(&[s.gate], None).unwrap();
    assert!(after.is_in_time(s.e.project()));
}

/// The kick steers the bass, and the bass steers the pad.
#[test]
fn a_chain_of_tracks_belongs_to_the_last_one() {
    let mut e = editor(0);
    let [kick, bass, pad] = ["Kick", "Bass", "Pad"].map(|name| {
        let track = e.synth_track(name);
        e.chords(track, 0, BAR);
        track
    });
    for (from, to) in [(kick, bass), (bass, pad)] {
        let slot = e.add_slot(to, plugin("Duck", false), None, None).unwrap();
        e.set_side_chain(&[slot], Some(from)).unwrap();
    }
    let keys = |e: &Editor| [kick, bass, pad].map(|track| e.project().freeze_key(track));
    let mut changed = |edit: &dyn Fn(&mut Editor) -> Result<(), EditError>| {
        let before = keys(&e);
        edit(&mut e).unwrap();
        let after = keys(&e);
        e.undo(UndoScope::Everything).unwrap();
        [0, 1, 2].map(|i| Changes::between(before[i], after[i]))
    };
    let bypass = |e: &mut Editor, track| {
        let slot = e.project().slots(track).last().unwrap().id;
        e.bypass_slot(slot, true)
    };
    let mute = |e: &mut Editor, track| {
        let clip = e.project().clips_on(track).next().unwrap().id;
        let more = e.add_midi_clip(track, 4 * BAR, BAR, "")?;
        e.mute_clips(&[clip, more], true)
    };
    assert_eq!(
        changed(&|e| e.group("Mute", |e| mute(e, kick))),
        [Own, Around, Around]
    );
    // Then the file would have no length, and nothing would steer it.
    assert_eq!(
        changed(&|e| e.group("Mute", |e| mute(e, bass))),
        [Nothing, Both, Around]
    );
    assert_eq!(
        changed(&|e| e.group("Mute", |e| mute(e, pad))),
        [Nothing, Nothing, Both]
    );
    // Without the effect of the bass, nobody hears the kick.
    assert_eq!(changed(&|e| bypass(e, bass)), [Nothing, Both, Around]);
    assert_eq!(changed(&|e| bypass(e, pad)), [Nothing, Nothing, Both]);

    // All of them can be frozen, and each says no only for itself.
    e.set_frozen([kick, bass, pad].into());
    let error = e.group("Mute", |e| mute(e, kick)).unwrap_err();
    assert_eq!(error.to_string(), "“Inst 1” is frozen. Unfreeze it first.");
    e.set_frozen([bass, pad].into());
    e.group("Mute", |e| mute(e, kick)).unwrap();
}

/// The kick is the side chain of an EQ on the bass, in front of somebody's plug-in.
#[test]
fn an_equalizer_depends_on_its_side_chain_only_if_a_band_can_move() {
    type Knobs = &'static [(u16, f64)];
    type Lines = &'static [(u16, [f64; 2])];
    let rows: &[(&str, Knobs, Lines, bool)] = &[
        ("as it comes", &[], &[], false),
        ("a gain", &[(302, 6.0)], &[], false),
        ("a Range", &[(308, -6.0)], &[], true),
        ("a Range upwards", &[(708, 3.0)], &[], true),
        ("a Range at 0", &[(308, 0.0)], &[], false),
        ("off", &[(308, -6.0), (300, 0.0)], &[], false),
        (
            "the first band is off",
            &[(108, -6.0), (105, 0.0)],
            &[],
            false,
        ),
        (
            "the last one is on",
            &[(808, -6.0), (805, 2.0), (800, 1.0)],
            &[],
            true,
        ),
        ("a low cut", &[(108, -6.0), (100, 1.0)], &[], false),
        ("a notch", &[(308, -6.0), (305, 5.0)], &[], false),
        ("a tilt", &[(308, -6.0), (305, 6.0)], &[], false),
        (
            "the Range of another band",
            &[(308, -6.0), (300, 0.0), (408, 2.0)],
            &[],
            true,
        ),
        ("a curve on Range", &[], &[(308, [0.0, -6.0])], true),
        (
            "on a band that is off",
            &[(300, 0.0)],
            &[(308, [0.0, -6.0])],
            false,
        ),
        (
            "a curve on On",
            &[(300, 0.0), (308, -6.0)],
            &[(300, [0.0, 1.0])],
            true,
        ),
        (
            "a curve on Type",
            &[(305, 5.0), (308, -6.0)],
            &[(305, [5.0, 0.0])],
            true,
        ),
        ("a curve on Gain", &[], &[(302, [0.0, -6.0])], false),
        ("Amount at 0", &[(308, -6.0), (2, 0.0)], &[], false),
        (
            "a curve on Amount",
            &[(308, -6.0), (2, 0.0)],
            &[(2, [0.0, 100.0])],
            true,
        ),
    ];
    for &(what, knobs, lines, listens) in rows {
        let mut e = editor(0);
        let [kick, bass] = [1, 2].map(|file| {
            let track = e.audio_track();
            e.add_recording(track, two_bars(file), 0, 0, "").unwrap();
            track
        });
        let eq = e.add_slot(bass, equalizer(), None, None).unwrap();
        e.add_slot(bass, plugin("Amp", false), None, None).unwrap();
        for (knob, value) in knobs {
            e.turn_knobs(eq, &[(*knob, Some(*value))]).unwrap();
        }
        for (knob, [from, to]) in lines {
            let line = [(0, *from), (BAR, *to)];
            e.add_points(Automated::Knob(eq, *knob), &line).unwrap();
        }
        let recipe = |e: &Editor| {
            let p = e.project();
            p.print_recipe(&p.passages(bass)[0], &p.segments(bass)[0])
                .unwrap()
        };
        let key = |e: &Editor| e.project().freeze_key(bass);
        let alone = (key(&e), recipe(&e));
        e.set_side_chain(&[eq], Some(kick)).unwrap();
        let before = (key(&e), recipe(&e));
        assert_eq!(before != alone, listens, "{what}");
        assert_eq!(
            e.project().steering(bass).contains(&kick),
            listens,
            "{what}"
        );
        let behind = e.project().freeze_end(bass).unwrap() - 1;
        assert_eq!(e.project().moves_after(bass, behind), listens, "{what}");

        // Another sound, and what waits for a file of somebody else.
        e.add_slot(kick, plugin("Click", false), None, None)
            .unwrap();
        assert_eq!(key(&e) != before.0, listens, "{what}");
        let p = e.project();
        let found = p.print_recipe(&p.passages(bass)[0], &p.segments(bass)[0]);
        assert_eq!(found, (!listens).then_some(before.1), "{what}");
        assert_eq!(
            p.detector_tracks(&p.segments(bass)[0]).is_empty(),
            !listens,
            "{what}"
        );
        // An export waits for the kick only if something hears it.
        e.set_output(&[kick], None).unwrap();
        let is_needed = e.project().needed_in_mix(kick, (0, BAR));
        assert_eq!(is_needed, listens, "{what}");
        // Without its curves it is as its knobs are.
        if !lines.is_empty() {
            let on_its_own = e.project().slot(eq).unwrap().clone();
            e.ignore_automation(&[bass], true).unwrap();
            assert_eq!(e.project().heard_side_chain(&on_its_own), None, "{what}");
        }
    }
}

/// The snare steers the bass. The kick is the side chain of an EQ on one of them.
#[test]
fn nothing_behind_an_equalizer_depends_on_a_side_chain_that_it_ignores() {
    let reverb = Device::BuiltIn(BuiltIn {
        effect: 3,
        name: "Reverb".into(),
    });
    for (on, range) in [(1, 0.), (1, -6.), (2, 0.), (2, -6.)] {
        let listens = range != 0.;
        let what = format!("Range {range} on track {on}");
        let mut e = editor(0);
        let tracks @ [kick, snare, bass] = [1, 2, 3].map(|file| {
            let track = e.audio_track();
            e.add_recording(track, two_bars(file), 0, 0, "").unwrap();
            track
        });
        let eq = e.add_slot(tracks[on], equalizer(), None, None).unwrap();
        let duck = e.add_slot(bass, plugin("Duck", false), None, None).unwrap();
        e.turn_knobs(eq, &[(308, Some(range))]).unwrap();
        e.set_side_chain(&[duck], Some(snare)).unwrap();
        let found = |e: &Editor| {
            let p = e.project();
            let (passage, segment) = (&p.passages(bass)[0], &p.segments(bass)[0]);
            let recipe = p.print_recipe(passage, segment).unwrap();
            let holds_on = p.print_until(passage, segment, None).is_held();
            (p.freeze_key(bass), recipe, holds_on)
        };
        let alone = found(&e);
        e.set_side_chain(&[eq], Some(kick)).unwrap();
        let steered = found(&e);
        assert_eq!(steered != alone, listens, "{what}");
        assert_eq!(
            e.project().steering(bass).contains(&kick),
            listens,
            "{what}"
        );

        // Another sound, which still holds behind the end of the regions.
        let reverb = e.add_slot(kick, reverb.clone(), None, None).unwrap();
        let hold = [(0, 0.), (BAR, 1.)];
        e.add_points(Automated::Knob(reverb, 20), &hold).unwrap();
        let after = found(&e);
        assert_eq!(after != steered, listens, "{what}");
        assert_eq!(after.2, listens, "{what}");
    }
}

#[test]
fn a_side_chain_that_closes_a_loop_is_refused_and_changes_nothing() {
    let mut s = Chain::new(editor(0));
    let before = s.key();
    let drums = s.e.set_side_chain(&[s.glue], Some(s.pad));
    let error = drums.unwrap_err().to_string();
    assert!(error.contains("feedback loop"), "{error}");
    s.e.set_output(&[s.pad], s.drums).unwrap_err();
    s.e.add_send(s.pad, s.drums).unwrap_err();
    assert_eq!(s.key(), before);
}

/// Two people can close one together. Then the later way is cut on every computer.
#[test]
fn a_loop_that_two_people_close_gives_both_the_same_key() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b] = ["A", "B"].map(|name| {
        let track = e.synth_track(name);
        e.chords(track, 0, BAR);
        track
    });
    // Everybody can edit an effect of Moss.
    let [on_a, on_b] = [a, b].map(|track| {
        let slot = e.add_slot(track, equalizer(), None, None).unwrap();
        // With a Range it listens.
        e.turn_knobs(slot, &[(308, Some(-6.0))]).unwrap();
        slot
    });
    band.sync_all();
    let alone = band.editors[0].project().freeze_key(a);
    band.editors[0].set_side_chain(&[on_a], Some(b)).unwrap();
    band.editors[1].set_side_chain(&[on_b], Some(a)).unwrap();
    let steered = band.editors[0].project().freeze_key(a);
    assert_eq!(Changes::between(alone, steered), Both);
    band.sync_all();
    let [first, second] =
        [0, 1].map(|i| [a, b].map(|track| band.editors[i].project().freeze_key(track)));
    assert_eq!(first, second);
    let slot = |id| band.editors[0].project().slot(id).unwrap();
    assert_ne!(
        slot(on_a).side_chain.is_some(),
        slot(on_b).side_chain.is_some()
    );
    // The way that is left counts. Where it was cut, the track is as it was without.
    let is_cut = slot(on_a).side_chain.is_none();
    assert_eq!(first[0], if is_cut { alone } else { steered });
}

/// A bus can play a part of an instrument, in front of the strip of that.
#[test]
fn an_output_of_an_instrument_can_steer_a_frozen_track() {
    let mut s = Chain::new(editor(0));
    let names = ["Main", "Room", "Close"].map(str::to_owned);
    s.e.set_output_names(s.boom, &names).unwrap();
    let room = s.e.add_output_bus(s.kick).unwrap();
    s.e.set_side_chain(&[s.gate], Some(room)).unwrap();
    let before = s.key();
    assert!(before.is_some());
    let mut changed = |edit: &dyn Fn(&mut Chain) -> Result<(), EditError>| {
        edit(&mut s).unwrap();
        let after = s.key();
        s.e.undo(UndoScope::Everything).unwrap();
        Changes::between(before, after)
    };
    assert_eq!(
        changed(&|s| s.e.add_notes(s.source(), &[note(0, BEAT, 90)]).map(drop)),
        Around
    );
    assert_eq!(changed(&|s| s.e.set_slot_state(s.boom, hash(92))), Around);
    assert_eq!(changed(&|s| s.e.mute_tracks(&[room], true)), Around);
    assert_eq!(
        changed(&|s| s.e.add_slot(room, equalizer(), None, None).map(drop)),
        Around
    );
    // The plug-in runs with one more output.
    assert_eq!(changed(&|s| s.e.add_output_bus(s.kick).map(drop)), Around);
    assert_eq!(changed(&|s| s.e.set_volume(room, -3.0)), Nothing);
    assert_eq!(changed(&|s| s.e.set_volume(s.kick, -3.0)), Nothing);
    // Another output is another sound.
    let close = s.e.add_output_bus(s.kick).unwrap();
    let before = s.key();
    s.e.set_side_chain(&[s.gate], Some(close)).unwrap();
    assert_eq!(Changes::between(before, s.key()), Both);
}

/// What one of them plays through is not known here, so nobody can say how the pad sounds.
#[test]
fn a_track_is_not_frozen_behind_an_effect_that_needs_a_newer_moss() {
    let mut s = Chain::new(editor(0));
    s.e.group_for_plugins("Add", |e| {
        let slot = SlotId(e.new_id());
        let device = crate::project::value::Birth::Slot(Box::new(Device::Unknown));
        e.put(slot, crate::Field::BIRTH, device);
        e.put(slot, crate::Field::STRIP, crate::Value::Strip(s.voice, 0));
        Ok(())
    })
    .unwrap();
    assert_eq!(s.key(), None);
    // Not if nobody hears it.
    s.e.bypass_slot(s.glue, true).unwrap();
    assert!(s.key().is_some());
}

/// Somebody else plays the kick, and sends it again and again.
#[test]
fn a_new_render_of_the_same_notes_leaves_the_frozen_track_alone() {
    let mut s = Chain::new(editor(0));
    let before = s.key();
    s.e.render(s.hits).unwrap();
    s.e.set_plugin_build(s.click, Some([7; 16])).unwrap();
    assert_eq!(s.key(), before);
    // One that somebody has chosen plays instead of the notes.
    let version = s.e.project().versions_of(s.source()).next().unwrap().id;
    s.e.pin_version(s.hits, Some(version)).unwrap();
    assert_eq!(Changes::between(before, s.key()), Around);
}

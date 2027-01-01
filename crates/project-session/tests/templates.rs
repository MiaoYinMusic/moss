//! Templates, from a song that two people have made to the songs that begin from it.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moss_media_files::{Sound, Store, write_wav};
use moss_project_model::{
    Automated, Bpm, Chord, Device, Editor, FileHash, KeySignature, NewMidiTake, NewNote,
    NewRecording, NewTake, NewTakes, NewVersion, Plugin, Project, TICKS_PER_QUARTER as BEAT, Ticks,
    TimeSignature, TrackKind, UndoScope, Zone,
};
use moss_project_session::{
    BounceRange, Effect, Format, Instrument, MidiEffect, SavingTemplate, Session, SharingStatus,
    SlotStatus, Template,
};
use moss_sharing::Invite;
use support::{Rig, attempts, difference, effect, instrument, peak, until};

const BAR: Ticks = 4 * BEAT;

// ---- helpers ------------------------------------------------------------------

/// A tone among the files of the project.
fn add_file(rig: &mut Rig, pitch: f32, frames: u64) -> FileHash {
    let samples: Vec<f32> = (0..frames)
        .map(|i| (i as f32 * pitch).sin() * 0.2)
        .flat_map(|sample| [sample; 2])
        .collect();
    let path = rig.folder().join("tone.wav");
    write_wav(&path, &samples, 48_000.0, 2, Format::Float32).unwrap();
    let store = Store::open(rig.path().unwrap().join("files")).unwrap();
    FileHash(store.put_file(&path).unwrap().0)
}

fn note(start: Ticks, key: u8) -> NewNote {
    NewNote {
        hold: Default::default(),
        start,
        length: BEAT / 2,
        key,
        velocity: 100,
    }
}

/// Of everything that Moss can do, one.
fn compose(rig: &mut Rig) {
    let voice = add_file(rig, 0.03, 4 * 96_000);
    let click = add_file(rig, 0.05, 9_600);
    rig.edit(|e| {
        e.set_tempo_at(0, Bpm::new(100.0).unwrap())?;
        e.set_signature(4 * BAR, TimeSignature::new(3, 4))?;
        e.set_key(0, KeySignature::parse("Am"), false)?;
        e.add_chord(0, Some(BAR), Chord::parse("Am").unwrap())?;
        e.add_marker(BAR, "Entrance").map(drop)
    })
    .unwrap();

    let singer = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let passes = [0.0, 96_000.0].map(|frame| NewTake {
        start: 0,
        end: 2 * BAR,
        frame,
    });
    let takes = NewTakes {
        file: voice,
        frames: 4 * 96_000,
        bpm: rig.project().bpm(),
        takes: passes.into(),
    };
    rig.edit(|e| e.record_takes(singer, &takes, "Voice").map(drop))
        .unwrap();
    let (send, echo) = rig.edit(|e| e.add_send_to_new_bus(singer, "Echo")).unwrap();
    rig.edit(|e| e.set_send_level(send, -9.0)).unwrap();
    rig.insert_effect(echo, Effect::Delay, None).unwrap();

    let keys = |rig: &mut Rig, name: &str, notes: &[NewNote]| {
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, name, None))
            .unwrap();
        rig.edit(|e| {
            let clip = e.add_midi_clip(track, 0, 2 * BAR, name)?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, notes)
        })
        .unwrap();
        track
    };
    let synth = keys(rig, "Synth", &[note(0, 57), note(BAR, 64)]);
    let slot = rig.insert_instrument(synth, Instrument::Synth).unwrap();
    rig.turn_knobs(slot, &[(2001, Some(900.0))]).unwrap();
    rig.insert_midi_effect(synth, MidiEffect::Arpeggiator, None)
        .unwrap();
    let hits = keys(rig, "Hits", &[note(BEAT, 60)]);
    let slot = rig.insert_instrument(hits, Instrument::Sampler).unwrap();
    rig.add_zone(slot, Zone::new(click, 9_600)).unwrap();
    let organ = keys(rig, "Organ", &[note(0, 45), note(BEAT, 52)]);
    rig.insert_plugin(organ, instrument(), None).unwrap();
    rig.insert_plugin(organ, effect(), None).unwrap();
    rig.until("the plug-ins play", |session| {
        let slots = session.project().slots(organ);
        let mut states = slots.iter().map(|slot| session.slot_state(slot.id));
        states.all(|state| state.status == SlotStatus::Ready)
    });
    for plugin in rig.plugins.running() {
        plugin.turn_knob(90);
    }
    rig.edit(|e| {
        e.add_points(Automated::Volume(organ), &[(0, -12.0), (2 * BAR, 0.0)])?;
        e.set_volume(synth, -3.0)?;
        e.group_into_bus(&[synth, hits], "Band").map(drop)
    })
    .unwrap();
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("Mix.wav");
    let _ = fs::remove_file(&path);
    rig.until("everything is loaded", |session| {
        let mut slots = session
            .project()
            .strips_in_order()
            .into_iter()
            .flat_map(|track| session.project().slots(track.id));
        slots.all(|slot| {
            let status = session.slot_state(slot.id).status;
            slot.device.plugin().is_none() || status == SlotStatus::Ready
        })
    });
    let range = BounceRange::Ticks(0, 6 * BAR);
    rig.bounce(&path, range, Format::Float32).unwrap();
    rig.until("the bounce is done", |session| session.jobs().is_empty());
    let sound = Sound::load(&path, 48_000.0, |_| true).unwrap();
    sound.samples.to_vec()
}

fn template(rig: &Rig, name: &str) -> Template {
    Template::named(rig.profile.folder(), name).unwrap()
}

fn save(rig: &mut Rig, name: &str) -> Template {
    let template = template(rig, name);
    let copy = rig.copy_for(&template).unwrap();
    assert_eq!(copy.missing(), 0);
    copy.write(true).unwrap().unwrap()
}

fn begin(rig: &Rig, template: &Template, name: &str) -> Editor {
    let path = rig.folder().join(format!("{name}.moss"));
    let me = rig.profile.me().clone();
    template.begin(&path, me).unwrap()
}

/// The window shows another project now.
fn show(rig: &mut Rig, editor: Editor) {
    let session = Session::with_editor(editor, rig.setup()).unwrap();
    std::mem::replace(&mut **rig, session).close().unwrap();
}

fn names(rig: &Rig) -> Vec<String> {
    let all = Template::all(rig.profile.folder());
    all.into_iter().map(|template| template.name).collect()
}

/// What lies in the folder, without what a system puts there.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => files.extend(files_in(&path)),
            false => files.push(path),
        }
    }
    files.sort();
    files
}

fn contains(folder: &Path, text: &str) -> bool {
    files_in(folder).iter().any(|path| {
        let bytes = fs::read(path).unwrap();
        bytes.windows(text.len()).any(|it| it == text.as_bytes())
    })
}

/// What has to be the same, without who made it and what it is called.
fn song(project: &Project) -> String {
    let mut text = String::new();
    let mut add = |line: String| {
        text += &line;
        text.push('\n');
    };
    add(format!("{:?} {:?}", project.tempo(), project.bars()));
    add(format!("{:?}", project.keys()));
    for chord in project.chords() {
        add(format!("{} {} {}", chord.start, chord.length, chord.chord));
    }
    for marker in project.markers() {
        add(format!("{} {}", marker.tick, marker.name));
    }
    for track in project.strips_in_order() {
        let mixing = (track.volume_db, track.pan, track.muted, track.output);
        let look = (&track.name, track.kind, track.colour, track.stack);
        add(format!("{:?} {look:?} {mixing:?}", track.id));
        for slot in project
            .midi_slots(track.id)
            .iter()
            .chain(project.slots(track.id))
        {
            add(format!("{:?} {:?} {}", slot.id, slot.device, slot.bypassed));
            add(format!("{:?}", slot.knobs));
        }
        add(format!("{:?}", project.points(Automated::Volume(track.id))));
        for clip in project.clips_on(track.id) {
            add(format!("{clip:?} {:?}", project.notes(clip.source)));
            if let Some(folder) = project.takes_of(clip) {
                let takes = folder.takes.iter();
                add(format!("{:?}", takes.map(|it| it.id).collect::<Vec<_>>()));
            }
        }
    }
    text
}

// ---- a song and those that begin from it --------------------------------------------

#[test]
fn a_new_song_sounds_like_its_template() {
    let mut rig = Rig::new("Anna");
    compose(&mut rig);
    let sound = bounce(&mut rig);
    assert!(peak(&sound) > 0.1);
    let steps = rig.history().len();
    // Moss waits a little after the last turn of a knob before it saves that.
    rig.plugin().turn_knob(250);
    rig.tick();
    assert_eq!(rig.history().len(), steps);
    let template = save(&mut rig, "Rock");
    assert_eq!(template.name, "Rock");
    assert!(rig.history().len() <= steps + 1, "only the knob is a step");
    let turned = bounce(&mut rig);
    let change = difference(&sound, &turned);
    assert!(change > 0.01, "{change}");
    let original = song(rig.project());
    let path = rig.path();
    assert_eq!(names(&rig), ["Rock"]);

    let rock = template;
    let before = files_in(&rock.path);
    let editor = begin(&rig, &rock, "New Song");
    assert_eq!(rig.path(), path, "the open project stays");
    show(&mut rig, editor);
    assert_eq!(rig.project().name(), "New Song");
    assert_eq!(song(rig.project()), original);
    assert_eq!(difference(&bounce(&mut rig), &turned), 0.0);
    assert!(!rig.transport().playing && rig.playhead() == 0.0);
    assert_eq!(rig.sharing().status, SharingStatus::NotShared);
    for scope in [UndoScope::Edits, UndoScope::Everything] {
        assert!(rig.undo(scope).is_err(), "there is no step to take back");
    }
    assert_eq!(song(rig.project()), original);

    // Everything is hers, and what she does stays in her song.
    let plugins: Vec<_> = rig.project().strips_in_order();
    let plugins = plugins.into_iter().flat_map(|t| rig.project().slots(t.id));
    let mut locked = plugins.filter(|slot| rig.editor().slot_locked_by(slot.id).is_some());
    assert!(locked.next().is_none());
    let tracks: Vec<_> = rig
        .project()
        .tracks_in_order()
        .iter()
        .map(|t| t.id)
        .collect();
    rig.edit(|e| e.delete_tracks(&tracks)).unwrap();
    rig.tick();
    assert_eq!(files_in(&rock.path), before);
    let again = begin(&rig, &rock, "Another Song");
    assert_eq!(song(again.project()), original);
}

#[test]
fn a_template_of_a_shared_song_tells_nothing_about_it() {
    let mut anna = Rig::new("Anna Example");
    let mut ben = Rig::without_project("Ben Sample");
    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    let invite = anna.sharing().invite.clone().unwrap();
    ben.join(&invite);
    let (track, slot) = ben.add_instrument("Pad of Two");
    let gone = ben.edit(|e| e.add_track(TrackKind::Audio, "Awkward Attempt", None));
    let gone = gone.unwrap();
    let file = add_file(&mut ben, 0.07, 4_800);
    let recording = NewRecording {
        file,
        frames: 4_800,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    ben.edit(|e| e.add_recording(gone, recording, 0, 0, "Mumbling").map(drop))
        .unwrap();
    // Linux cannot read audio yet, so the file is never ready there.
    until([&mut anna, &mut ben], "Anna has it all", |[anna, ben]| {
        anna.project() == ben.project() && anna.files_on_their_way() == 0
    });
    ben.edit(|e| e.delete_tracks(&[gone])).unwrap();
    until([&mut anna, &mut ben], "Anna has the end", |[anna, ben]| {
        let has_state = |rig: &Rig| rig.project().slot(slot).unwrap().state.is_some();
        anna.project() == ben.project() && has_state(anna) && anna.files_on_their_way() == 0
    });
    assert_eq!(anna.editor().slot_locked_by(slot), Some(ben.editor().me()));

    let template = save(&mut anna, "Duet");
    // She goes on with Ben as before.
    assert_eq!(anna.sharing().invite.as_ref(), Some(&invite));
    assert_eq!(anna.sharing().status, SharingStatus::Connected);
    let address = invite.parse::<Invite>().unwrap().address.to_string();
    let song = begin(&anna, &template, "Solo");
    let song_folder = song.folder().unwrap().path().to_owned();
    for text in [
        "Awkward Attempt",
        "Mumbling",
        "Ben Sample",
        &invite,
        "moss://",
        &address,
        &file.to_string(),
    ] {
        assert!(!contains(&template.path, text), "{text} is in the template");
        assert!(!contains(&song_folder, text), "{text} is in the song");
    }
    assert!(!contains(&template.path, "Anna Example"));
    assert!(contains(&template.path, "Pad of Two"));
    let files = fs::read_dir(template.path.join("files")).unwrap().count();
    assert_eq!(files, 1, "only the settings of the pad");
    assert_eq!(song.project().tracks_in_order()[0].id, track);
    assert_eq!(song.slot_locked_by(slot), None);
    assert_eq!(song.project().people().count(), 1);
    assert_eq!(song.unsent().count(), song.history().len());
}

#[test]
fn two_songs_from_one_template_stay_apart_on_a_server() {
    let mut anna = Rig::new("Anna");
    let track = anna.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = track.unwrap();
    let template = save(&mut anna, "Rock");
    let two = begin(&anna, &template, "Two");
    let mut two = Session::with_editor(two, anna.setup()).unwrap();
    let one = begin(&anna, &template, "One");
    show(&mut anna, one);
    anna.share().unwrap();
    two.share().unwrap();
    let invite = |session: &Session| -> Invite {
        let invite = session.sharing().invite.clone().unwrap();
        invite.parse().unwrap()
    };
    assert_eq!(invite(&anna).address, invite(&two).address);
    assert_ne!(invite(&anna).project, invite(&two).project);

    let mut ben = Rig::without_project("Ben");
    ben.join(&invite(&anna).to_string());
    let is_named = |session: &Session, name| {
        let track = session.project().track(track);
        track.is_some_and(|track| track.name == name)
    };
    anna.edit(|e| e.rename_track(track, "One")).unwrap();
    two.edit(|e| e.rename_track(track, "Two")).unwrap();
    until([&mut anna, &mut ben], "Ben has the first song", |rigs| {
        two.tick();
        let is_sent = two.sharing().status == SharingStatus::Connected && two.sharing().unsent == 0;
        is_sent && is_named(rigs[1], "One")
    });
    let mut cleo = Rig::without_project("Cleo");
    cleo.join(&invite(&two).to_string());
    cleo.until("Cleo has the second one", |cleo| {
        two.tick();
        is_named(cleo, "Two")
    });
    for _ in 0..20 {
        anna.play_for(Duration::from_millis(10));
        ben.tick();
        two.tick();
    }
    assert!(is_named(&anna, "One") && is_named(&ben, "One"));
    assert!(is_named(&two, "Two") && is_named(&cleo, "Two"));
    // Each has its own past, and nobody in it whom the other has.
    let ids = |session: &Session| {
        let changes = session.history().into_iter();
        changes.map(|step| step.id).collect::<Vec<_>>()
    };
    assert!(ids(&anna).iter().all(|id| !ids(&two).contains(id)));
    two.close().unwrap();
}

// ---- what can be in the way -----------------------------------------------------------

#[test]
fn a_template_waits_for_a_recording() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    rig.select_track(Some(track));
    let rock = template(&rig, "Rock");
    rig.record().unwrap();
    rig.play_for(Duration::from_millis(100));
    let error = rig.copy_for(&rock).err().unwrap().to_string();
    assert_eq!(error, "Stop recording first.");
    rig.stop();
    rig.until("the recording is there", |session| {
        session.jobs().is_empty() && !session.has_pending_recording()
    });
    rig.copy_for(&rock).unwrap();
    assert!(names(&rig).is_empty(), "nobody has written it");
}

#[test]
fn a_template_says_what_has_not_arrived() {
    let mut rig = Rig::new("Anna");
    // Who has this one is gone.
    let recording = NewRecording {
        file: FileHash([7; 32]),
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let add = |rig: &mut Rig| {
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            e.add_recording(track, recording, 0, 0, "Take")?;
            Ok(track)
        })
        .unwrap()
    };
    let track = add(&mut rig);
    let rock = template(&rig, "Rock");
    assert_eq!(rig.copy_for(&rock).unwrap().missing(), 0, "nobody sends it");
    rig.share().unwrap();
    let copy = rig.copy_for(&rock).unwrap();
    assert_eq!(copy.missing(), 1);
    // Whoever does not want to wait gets a song in which it is silent.
    copy.write(false).unwrap().unwrap();
    let song = begin(&rig, &rock, "New");
    assert_eq!(song.project().clips().len(), 1);
    // Of a deleted region, nothing is missing. But a copy that has it waits on.
    let copy = rig.copy_for(&rock).unwrap();
    assert!(rig.can_complete(&copy));
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    assert_eq!(rig.copy_for(&rock).unwrap().missing(), 0);
    assert!(copy.missing() == 1 && rig.can_complete(&copy));
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.can_complete(&copy));
    // Not so if the project is not shared any more, or goes on elsewhere.
    let elsewhere = rig.folder().join("Elsewhere.moss");
    rig.save_as_confirmed(&elsewhere, true).unwrap();
    assert!(!rig.can_complete(&copy));
    rig.share().unwrap();
    assert!(!rig.can_complete(&copy));
    let copy = rig.copy_for(&rock).unwrap();
    assert!(rig.can_complete(&copy));
    rig.stop_sharing().unwrap();
    assert!(!rig.can_complete(&copy));
}

#[test]
fn a_template_does_not_wait_for_what_nobody_sends() {
    let mut rig = Rig::new("Anna");
    let store = Store::open(rig.path().unwrap().join("files")).unwrap();
    let here = FileHash(store.put_bytes(b"what plays", "caf").unwrap().0);
    // Only somebody else has the plug-in, and has made these.
    let organ = Plugin {
        name: "Nobody's Organ".into(),
        class_id: [9; 16],
        ..instrument()
    };
    rig.edit(|e| {
        let track = e.add_track(TrackKind::Instrument, "Organ", None)?;
        e.add_slot(track, Device::Plugin(organ), None, None)?;
        let render = |e: &mut Editor, clip, file| {
            let project = e.project();
            let clip = project.clip(clip).unwrap();
            let slots = project.first_segment(track).into_iter();
            let version = NewVersion {
                is_cut: false,
                source: clip.source,
                slots: slots.map(|slot| slot.id).collect(),
                recipe: project.recipe_for(clip).unwrap(),
                file,
                gain: 1.0,
                bpm: project.bpm(),
                beat_zero: 0,
                frames: 1_000,
                length: BAR,
            };
            e.publish_version(version)
        };
        let take = |key| NewMidiTake {
            start: 0,
            end: BAR,
            notes: vec![note(0, key)],
            ..Default::default()
        };
        let clip = e.record_midi_takes(track, None, &[take(60)], Some(0))?;
        render(e, clip, FileHash([7; 32]))?;
        e.record_midi_takes(track, Some(clip), &[take(72)], Some(0))?;
        render(e, clip, here).map(drop)
    })
    .unwrap();
    rig.share().unwrap();
    // Sharing gets the render of a take when somebody plays that.
    assert_eq!(rig.files_on_their_way(), 0);
    let rock = template(&rig, "Rock");
    let copy = rig.copy_for(&rock).unwrap();
    assert_eq!(copy.missing(), 0);
    copy.write(false).unwrap().unwrap();
}

#[test]
fn an_older_copy_never_takes_the_place_of_a_newer_one() {
    let mut rig = Rig::new("Anna");
    let rock = template(&rig, "Rock");
    let mut older = rig.copy_for(&rock).unwrap();
    older.choose();
    let jazz = template(&rig, "Jazz");
    let mut other = rig.copy_for(&jazz).unwrap();
    other.choose();
    let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    track.unwrap();
    let newer = rig.copy_for(&rock).unwrap();
    assert!(!older.is_outdated(), "nobody has chosen the newer one yet");
    assert_eq!(newer.write(false).unwrap(), Some(rock.clone()));
    assert!(older.is_outdated() && !other.is_outdated());
    assert_eq!(older.write(true).unwrap(), None);
    assert_eq!(begin(&rig, &rock, "New").project().track_count(), 1);

    // On Linux, these are two templates.
    let [lower, _upper] = ["pop", "Pop"].map(|name| {
        let template = template(&rig, name);
        let mut copy = rig.copy_for(&template).unwrap();
        copy.choose();
        copy
    });
    assert_eq!(lower.is_outdated(), !cfg!(target_os = "linux"));
}

#[cfg(debug_assertions)]
#[test]
fn a_copy_that_has_its_turn_can_finish_after_a_newer_copy_is_chosen() {
    let mut rig = Rig::new("Anna");
    let rock = save(&mut rig, "Rock");
    rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let older = rig.copy_for(&rock).unwrap();
    rig.edit(|e| e.add_track(TrackKind::Audio, "Guitar", None))
        .unwrap();
    let mut newer = rig.copy_for(&rock).unwrap();
    SavingTemplate::on_publish(move |begun| {
        if !begun {
            newer.choose();
        }
    });
    let job = SavingTemplate::start(older, true);
    let saved = attempts().find_map(|()| job.poll()).unwrap().unwrap();
    assert_eq!(saved.as_ref(), Some(&rock));
    assert_eq!(begin(&rig, &rock, "New").project().track_count(), 1);
}

#[test]
fn a_prepared_template_keeps_its_source_locked_until_it_is_used_or_dropped() {
    let mut rig = Rig::new("Anna");
    let rock = save(&mut rig, "Rock");
    let me = rig.profile.me().clone();
    let prepared = rock.prepare_begin(me.clone(), None).unwrap();
    let error = rock.keep_closed().map(drop).unwrap_err().to_string();
    assert!(error.contains("open as a project"), "{error}");
    drop(prepared);

    assert!(rock.keep_closed().is_ok());

    let (mut open, _) = Session::prepare_open(&rock.path, me.clone()).unwrap();
    let lock = open.folder().unwrap().open_lock();
    let prepared = rock.prepare_begin(me, Some(lock)).unwrap();
    open.add_track(TrackKind::Audio, "Voice", None).unwrap();
    drop(open);
    assert!(rock.keep_closed().is_err());

    let editor = prepared.begin(&rig.folder().join("New.moss")).unwrap();
    assert_eq!(editor.project().name(), "New");
    assert_eq!(editor.project().tracks_in_order()[0].name, "Voice");
    assert!(rock.keep_closed().is_ok());
}

#[test]
fn templates_are_replaced_and_renamed_by_their_names() {
    let mut rig = Rig::new("Anna");
    let folder = rig.profile.folder().to_owned();
    assert!(names(&rig).is_empty());
    for name in [
        "",
        "  ",
        ".moss",
        "a/b",
        "a:b",
        "a\nb",
        ".hidden",
        &"x".repeat(300),
    ] {
        assert!(Template::named(&folder, name).is_err(), "{name:?}");
    }
    assert_eq!(template(&rig, " Rock.moss ").name, "Rock");
    save(&mut rig, "rock");
    // Most disks have only one of these names.
    assert_eq!(template(&rig, "rock").existing().unwrap().name, "rock");
    if template(&rig, "Rock").exists() {
        assert_eq!(template(&rig, "Rock").existing().unwrap().name, "rock");
    }
    assert!(template(&rig, "Jazz").existing().is_none());
    let jazz = save(&mut rig, "Jazz & 爵士");
    // What a crash or a person has left there is no template.
    fs::create_dir(folder.join("Templates/.moss-unfinished-1.moss")).unwrap();
    fs::create_dir(folder.join("Templates/Empty.moss")).unwrap();
    fs::write(folder.join("Templates/Notes.txt"), "").unwrap();
    assert_eq!(names(&rig), ["Jazz & 爵士", "rock"]);

    let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    track.unwrap();
    let copy = rig.copy_for(&jazz).unwrap();
    let error = copy.write(false).unwrap_err().to_string();
    assert!(error.contains("already a template named “Jazz & 爵士”"));
    let tracks = |rig: &Rig, name: &str| {
        let editor = begin(rig, &jazz, name);
        editor.project().track_count()
    };
    assert_eq!(tracks(&rig, "Before"), 0);
    let copy = rig.copy_for(&jazz).unwrap();
    let job = SavingTemplate::start(copy, true);
    let done = attempts().find_map(|()| job.poll());
    assert_eq!(done.unwrap().unwrap(), Some(jazz.clone()));
    assert_eq!(tracks(&rig, "After"), 1);

    let error = jazz.rename("ROCK/").unwrap_err().to_string();
    assert!(error.contains("slash"), "{error}");
    let error = jazz.rename("rock").unwrap_err().to_string();
    assert!(error.contains("already"), "{error}");
    let blues = jazz.rename("Blues").unwrap();
    assert_eq!(names(&rig), ["Blues", "rock"]);
    let upper = blues.rename("BLUES").unwrap();
    assert_eq!(names(&rig), ["BLUES", "rock"]);

    // Somebody has opened the template itself, to change it.
    let me = rig.profile.me().clone();
    let (open, _) = Session::prepare_open(&upper.path, me).unwrap();
    for error in [
        upper.rename("Soul").map(drop).unwrap_err(),
        upper.keep_closed().map(drop).unwrap_err(),
        rig.copy_for(&upper).unwrap().write(true).unwrap_err(),
    ] {
        let error = error.to_string();
        assert!(error.contains("open as a project"), "{error}");
    }
    drop(open);
    upper.rename("Soul").unwrap();
    assert_eq!(names(&rig), ["rock", "Soul"]);
    for name in ["Rock 10", "rock 9b", "Rock 9", "rock 010 2", "Rock Band"] {
        save(&mut rig, name);
    }
    let sorted = [
        "rock",
        "Rock 9",
        "rock 9b",
        "Rock 10",
        "rock 010 2",
        "Rock Band",
        "Soul",
    ];
    assert_eq!(names(&rig), sorted, "as in the Finder");
}

/// Not every disk can exchange the old one with the new one in one step.
#[test]
fn a_crash_between_two_templates_loses_none() {
    let mut rig = Rig::new("Anna");
    let rock = save(&mut rig, "Rock");
    let folder = rock.path.parent().unwrap();
    // ULIDs from the year 2016 and from 2283, as if it had just happened.
    let [old, now] = ["01ARZ3NDEKTSV4RRFFQ69G5FAV", "08ZZZZZZZZTSV4RRFFQ69G5FAV"]
        .map(|id| folder.join(format!(".moss-aside-{id}-Rock.moss")));
    fs::rename(&rock.path, &now).unwrap();
    assert!(names(&rig).is_empty(), "another Moss may be exchanging it");
    fs::rename(&now, &old).unwrap();
    assert_eq!(names(&rig), ["Rock"]);
    assert_eq!(begin(&rig, &rock, "New").project().track_count(), 0);

    // Here the new one is there already, and only the old one was not deleted any more.
    let jazz = save(&mut rig, "Jazz");
    fs::rename(&jazz.path, &old).unwrap();
    assert_eq!(names(&rig), ["Rock"]);
    assert!(rock.path.exists() && !old.exists());
}

#[test]
fn a_song_can_begin_while_its_template_is_replaced() {
    // Each has files of its own, so a mixture of both is found.
    let mut rigs = ["Anna", "Ben"].map(Rig::new);
    for (number, rig) in (0u8..).zip(&mut rigs) {
        let store = Store::open(rig.path().unwrap().join("files")).unwrap();
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            for i in 0..40 {
                let recording = NewRecording {
                    file: FileHash(store.put_bytes(&[number, i], "wav").unwrap().0),
                    frames: 1_000,
                    beat_zero: 0,
                    bpm: None,
                    follow_tempo: false,
                };
                e.add_recording(track, recording, Ticks::from(i) * BAR, 0, "Voice")?;
            }
            Ok(())
        })
        .unwrap();
    }
    let rock = template(&rigs[0], "Rock");
    let initial = rigs[0].copy_for(&rock).unwrap();
    initial.write(false).unwrap().unwrap();
    for round in 0..20 {
        let rig = &mut rigs[round % 2];
        let job = SavingTemplate::start(rig.copy_for(&rock).unwrap(), true);
        let song = begin(rig, &rock, &format!("Song {round}"));
        assert_eq!(song.project().clips().len(), 40);
        let files = fs::read_dir(song.folder().unwrap().files()).unwrap();
        assert_eq!(files.count(), 40, "in round {round}");
        let saved = attempts().find_map(|()| job.poll());
        saved.unwrap().unwrap().unwrap();
    }
}

#[test]
fn a_damaged_template_leaves_no_song() {
    let mut rig = Rig::new("Anna");
    let rock = save(&mut rig, "Rock");
    let song = rig.folder().join("New.moss");
    let me = rig.profile.me().clone();
    let log = rock.path.join("changes.log");
    let whole = fs::read(&log).unwrap();
    let is_refused = || {
        let begun = rock.begin(&song, me.clone()).map(drop);
        let checked = rock.prepare_begin(me.clone(), None).map(drop);
        for error in [checked, begun].map(Result::unwrap_err) {
            let error = error.to_string();
            let bin = if cfg!(windows) {
                "Recycle Bin"
            } else {
                "Trash"
            };
            assert!(
                error.contains(&format!("“Rock” is damaged. Move it to the {bin}")),
                "{error}"
            );
        }
        assert!(!song.exists());
    };
    for bytes in [&whole[..whole.len() - 3], b"something else", b""] {
        fs::write(&log, bytes).unwrap();
        is_refused();
    }
    fs::write(&log, &whole).unwrap();
    drop(rock.prepare_begin(me.clone(), None).unwrap());
    // The name is taken, by a file of somebody.
    fs::write(&song, "mine").unwrap();
    assert!(rock.begin(&song, me.clone()).is_err());
    assert_eq!(fs::read(&song).unwrap(), b"mine");
    fs::remove_file(&song).unwrap();
    fs::remove_dir_all(rock.path.join("files")).unwrap();
    is_refused();
    let left = fs::read_dir(rig.folder()).unwrap().flatten();
    let mut left = left.map(|entry| entry.file_name().into_string().unwrap());
    assert!(left.all(|name| !name.starts_with(".moss")));
}

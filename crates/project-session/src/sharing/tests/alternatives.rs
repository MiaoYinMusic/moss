//! A shared song gets alternatives from somebody else: their files, who is where, and what plays.
//!
//! Where only the song counts, Ben's model does alone what his window does. Then nothing is
//! rendered or sent that a test does not name.

use std::collections::BTreeSet;

use moss_media_files::{Format, Sound, Store, write_wav};
use moss_project_model::{
    AllSongs, Alternative, Bpm, ChangeId, Clip, ClipId, ClipTarget, Device, FileHash, NewMidiTake,
    NewNote, NewPrint, NewRecording, NewVersion, PersonId, Project, SlotId, TICKS_PER_QUARTER,
    Ticks, TrackId,
};
use moss_sharing::{Client, ClientConfig};
use serde::Serialize;

use super::*;
use crate::PersonState;
use crate::sharing::shared_playback::AfterRecording;
use crate::state::media_hash;
use crate::support::{difference, effect, instrument, peak};
use crate::{BounceRange, RegionSound, SAMPLE_RATE, Session, SlotStatus, Template, TemplateCopy};
use crate::{MissingFiles, Notice, Offer};

/// Ben makes “Slower” and records in it, makes another one and deletes it, and is back in Main.
fn make_alternatives(ben: &mut Rig) -> (ChangeId, FileHash) {
    let take = ben.core.store.put_bytes(b"only in there", "wav").unwrap();
    ben.sharing.files.look_again();
    let file = FileHash(take.0);
    let recording = NewRecording {
        file,
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let editor = &mut ben.core.editor;
    let slow = editor.new_alternative("Slow").unwrap();
    let track = editor.project().tracks_in_order()[0].id;
    editor.rename_track(track, "Slow Voice").unwrap();
    editor
        .add_recording(track, recording, 0, 0, "Take")
        .unwrap();
    editor.rename_alternative(slow, "Slower").unwrap();
    let gone = editor.new_alternative("Gone").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    editor.delete_alternative(gone).unwrap();
    (slow, file)
}

/// The same, but Ben does not have the file any more, so nobody gets it. Returns what is in it.
fn record_without_the_file(ben: &mut Rig) -> (FileHash, Vec<u8>) {
    let (_, take) = make_alternatives(ben);
    let path = ben.core.store.path(&media_hash(take)).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    (take, bytes)
}

/// Every alternative that is on the disk here, with its song.
pub(super) fn songs(rig: &Rig) -> Vec<(Alternative, Option<Project>)> {
    let songs = AllSongs::read(rig.editor().folder().unwrap().path()).unwrap();
    let all = rig.editor().alternatives().into_iter();
    all.map(|it| (it.clone(), songs.song(it.id))).collect()
}

/// Whether everything has reached everybody.
fn is_everywhere(rigs: &[&mut Rig]) -> bool {
    let has_all = |rig: &Rig| {
        rig.sharing().status == SharingStatus::Connected
            && rig.editor().unsent().count() == 0
            && rig.editor().seen() == rigs[0].editor().seen()
    };
    rigs.iter().all(|rig| has_all(rig))
}

pub(super) fn agree<const N: usize>(rigs: [&mut Rig; N]) {
    until(rigs, "everybody has everything", |rigs| {
        is_everywhere(&rigs[..])
    });
}

/// Anna shares a song with one track from her Mac, and Ben is there.
pub(super) fn together() -> (Rig, Rig, TrackId) {
    let mut a = shared();
    let voice = (a.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    (a, b, voice)
}

pub(super) fn invite(rig: &Rig) -> String {
    rig.sharing().invite.clone().unwrap()
}

/// The alternatives to which somebody can go here.
fn shown(rig: &Rig) -> Vec<String> {
    rig.alternatives().into_iter().map(|it| it.name).collect()
}

pub(super) fn names(rig: &Rig) -> Vec<String> {
    let tracks = rig.project().tracks_in_order().into_iter();
    tracks.map(|track| track.name.clone()).collect()
}

#[test]
fn a_shared_song_stays_in_main_when_somebody_else_makes_alternatives() {
    let (mut a, mut b, voice) = together();
    let main = a.project().clone();
    let steps = a.history().len();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    assert_eq!(a.editor().alternative(), ChangeId::MAIN);
    assert!(*a.project() == main);
    let new = a.history().split_off(steps).into_iter();
    let new: Vec<_> = new.map(|step| (step.author.person, step.label)).collect();
    let labels = [
        "New Alternative “Slow”",
        "Rename Alternative “Slow” to “Slower”",
        "New Alternative “Gone”",
        "Delete Alternative “Gone”",
    ];
    let ben = b.editor().me();
    assert_eq!(new, labels.map(|label| (ben, label.to_owned())));
    let all = songs(&b);
    let list: Vec<_> = (all.iter().map(|(it, _)| (it.name.as_str(), it.is_gone))).collect();
    assert_eq!(list, [("Main", false), ("Slower", false), ("Gone", true)]);
    assert!(songs(&a) == all);
    assert_eq!(a.notices(), Vec::<String>::new());

    // They are still there after a restart, and both go on in Main.
    a.open();
    a.edit(|e| e.rename_track(voice, "Lead")).unwrap();
    (b.edit(|e| e.add_track(TrackKind::Audio, "Bass", None))).unwrap();
    agree([&mut a, &mut b]);
    assert!(songs(&a) == songs(&b));
    assert!(songs(&a)[1..] == all[1..], "as he has left them");
    // What Ben did there is nothing that Anna can take back.
    a.undo(UndoScope::Everything).unwrap();
    assert_eq!(names(&a), ["Voice", "Bass"]);

    // Somebody new gets everything, and begins in Main.
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), ChangeId::MAIN);
    assert!(songs(&c) == songs(&b));
    c.open();
    (c.edit(|e| e.rename_track(voice, "Choir"))).unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(names(&a), ["Choir", "Bass"]);
    assert!(songs(&c) == songs(&b) && songs(&a) == songs(&b));
}

/// Anna passes on what she has never opened, also the recording in it.
#[test]
fn a_song_with_alternatives_of_others_moves_to_a_server() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let (_, take) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "her server has the take", |[_, b]| {
        b.sharing().uploads == Some(0)
    });
    let all = songs(&b);

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let old = invite(&a);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.move_to_server(true, 0).unwrap();
    a.until("the server has everything", |a| {
        !a.sharing().moving && !a.sharing().is_host && a.sharing().uploads == Some(0)
    });
    assert_eq!(a.sharing().not_moved, None);
    agree([&mut a]);
    assert_ne!(invite(&a), old);
    assert!(a.core.store.contains(&moss_media_files::Hash(take.0)));
    a.open();
    agree([&mut a]);

    // Ben follows with a new copy, and Cleo has never been there before.
    b.close();
    fs::rename(b.song(), b.folder().join("Old.moss")).unwrap();
    for mut other in [b, Rig::without_project("Cleo")] {
        other.profile.set_tls_options(relay.options());
        other.join(&invite(&a));
        agree([&mut a, &mut other]);
        assert!(songs(&other) == songs(&a));
        assert!(songs(&other)[1..] == all[1..], "Cleo is only in Main");
    }
}

/// Like [`together`], but Anna asks soon what the other alternatives need.
fn together_and_quick() -> (Rig, Rig, TrackId) {
    let (mut a, b, voice) = together();
    a.sharing.files.pace.quiet = Duration::from_millis(50);
    (a, b, voice)
}

fn has(rig: &Rig, file: FileHash) -> bool {
    rig.core.store.contains(&media_hash(file))
}

/// Nobody opens it here.
#[test]
fn a_recording_that_only_an_alternative_plays_arrives() {
    let (mut a, mut b, _) = together_and_quick();
    let (_, take) = make_alternatives(&mut b);
    until([&mut a, &mut b], "the take is here", |[a, _]| has(a, take));
    assert_eq!(a.editor().alternative(), ChangeId::MAIN);

    // Also for somebody who comes later, and after a restart.
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    until([&mut a, &mut b, &mut c], "Cleo has it", |[.., c]| {
        has(c, take)
    });
    fs::remove_file(c.core.store.path(&media_hash(take)).unwrap()).unwrap();
    c.open();
    until([&mut a, &mut b, &mut c], "Cleo has it again", |[.., c]| {
        has(c, take)
    });
}

/// Somebody takes it out of the folder while Moss runs, and nothing else happens.
#[test]
fn a_recording_of_an_alternative_that_is_not_in_the_folder_any_more_arrives_again() {
    let (mut a, mut b, _) = together_and_quick();
    let (_, take) = make_alternatives(&mut b);
    until([&mut a, &mut b], "the take is here", |[a, _]| {
        has(a, take) && a.sharing.files.knows_elsewhere(ChangeId::MAIN)
    });
    fs::remove_file(a.core.store.path(&media_hash(take)).unwrap()).unwrap();
    assert_eq!(
        (a.files_on_their_way(), a.files_missing_to_move()),
        (1, Some(1))
    );
    a.sharing.files.look_again();
    until([&mut a, &mut b], "it is here again", |[a, _]| has(a, take));
}

/// Somebody can restore it.
#[test]
fn a_recording_that_only_a_deleted_alternative_plays_arrives() {
    let (mut a, mut b, _) = together_and_quick();
    let (slow, take) = make_alternatives(&mut b);
    // Both arrive together.
    b.core.editor.delete_alternative(slow).unwrap();
    until([&mut a, &mut b], "the take is here", |[a, _]| has(a, take));
    assert!(
        a.editor()
            .alternatives()
            .iter()
            .any(|it| it.is_gone && it.id == slow)
    );
}

#[test]
fn a_busy_song_fetches_the_files_of_alternatives_as_well() {
    let (mut a, mut b, voice) = together();
    a.sharing.files.pace.quiet = crate::support::LIMIT * 2;
    a.sharing.files.pace.latest = Duration::from_millis(500);
    let (_, take) = make_alternatives(&mut b);
    let mut names = 0;
    until([&mut a, &mut b], "the take is here", |[a, b]| {
        names += 1;
        let name = format!("Voice {names}");
        b.edit(|e| e.rename_track(voice, &name)).unwrap();
        has(a, take)
    });
}

pub(super) fn note(key: u8) -> NewNote {
    NewNote {
        hold: Default::default(),
        start: 0,
        length: TICKS_PER_QUARTER,
        key,
        velocity: 100,
    }
}

/// Two seconds of a tone, from this bar on.
fn sing(rig: &mut Rig, track: TrackId, bar: Ticks, hertz: f32) {
    let wave = |frame: usize| (frame as f32 / 48_000.0 * hertz * std::f32::consts::TAU).sin();
    let samples: Vec<_> = (0..192_000).map(|i| 0.4 * wave(i / 2)).collect();
    let path = rig.folder().join("voice.wav");
    write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    let recording = NewRecording {
        file: FileHash(rig.core.store.put_file(&path).unwrap().0),
        frames: 96_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let start = bar * 4 * TICKS_PER_QUARTER;
    (rig.edit(|e| e.add_recording(track, recording, start, 0, "Voice"))).unwrap();
}

fn is_complete(session: &Session) -> bool {
    let sounds = |clip: &Clip| session.region_sound(clip.id) == Some(RegionSound::UpToDate);
    session.jobs().is_empty() && session.project().clips().all(sounds)
}

/// Whether everything has been rendered for those who lack a plug-in, and sent.
fn is_rendered(session: &Session) -> bool {
    let (project, me) = (session.project(), session.editor().me());
    let sharing = session.sharing();
    (project.render_jobs(me, |_| true, |_| true)).is_empty()
        && (project.print_jobs(me, |_| true, |_| true, |_, _| false)).is_empty()
        && is_complete(session)
        && sharing.unsent == 0
        && sharing.uploads == Some(0)
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("Bounce.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    rig.until("the bounce is done", |s| s.bounce_jobs().next().is_none());
    rig.take_finished_job(job.unwrap()).unwrap().unwrap();
    let sound = Sound::load(&path, SAMPLE_RATE, |_| true).unwrap();
    fs::remove_file(path).unwrap();
    sound.samples.to_vec()
}

/// Anna has recorded in both songs, through plug-ins that Ben lacks.
#[test]
fn after_a_switch_without_a_connection_everything_sounds() {
    let mut a = Rig::new("Anna");
    let voice = (a.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let slot = a.insert_plugin(voice, effect(), None).unwrap();
    a.until("the effect is ready", |s| {
        s.slot_state(slot).status == SlotStatus::Ready
    });
    a.plugin().turn_knob(128);
    let slow = a.new_alternative("Slow").unwrap();
    sing(&mut a, voice, 0, 220.0);
    let (keys, _) = a.add_instrument("Keys");
    a.edit(|e| {
        let clip = e.add_midi_clip(keys, 4 * TICKS_PER_QUARTER, 4 * TICKS_PER_QUARTER, "Line")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note(60)])
    })
    .unwrap();
    a.share().unwrap();
    a.until("Slow is there for the others", is_rendered);
    let in_slow = bounce(&mut a);
    a.open_alternative(ChangeId::MAIN).unwrap();
    sing(&mut a, voice, 1, 330.0);
    a.until("so is Main", is_rendered);
    let in_main = bounce(&mut a);

    let mut b = Rig::without_project("Ben");
    b.plugins.uninstall(&effect());
    b.plugins.uninstall(&instrument());
    b.join(&invite(&a));
    b.sharing.files.pace.quiet = Duration::from_millis(50);
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "nothing is on its way", |[_, b]| {
        b.sharing.files.knows_elsewhere(ChangeId::MAIN) && b.files_on_their_way() == 0
    });
    a.close();
    b.until("he is alone", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    let expect = |b: &mut Rig, expected: &[f32]| {
        b.until("he has read the files", is_complete);
        let heard = bounce(b);
        assert!(peak(expected) > 0.1);
        // Files have 24 bits, and what came as one can end in a little silence.
        let (same, rest) = heard.split_at(expected.len());
        assert!(difference(same, expected) < 1e-5 && peak(rest) < 1e-3);
    };
    expect(&mut b, &in_main);
    b.open_alternative(slow).unwrap();
    expect(&mut b, &in_slow);
}

/// Ben is still sending it, and nobody else has it. When the server here is closed, it cannot
/// arrive any more.
#[test]
fn a_move_waits_for_a_recording_that_only_an_alternative_plays() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let (take, bytes) = record_without_the_file(&mut b);
    agree([&mut a, &mut b]);

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    until([&mut a, &mut b], "the thread has said it", |[a, _]| {
        a.files_missing_to_move() == Some(1)
    });
    a.move_to_server(true, 0).unwrap();
    let start = Instant::now();
    until([&mut a, &mut b], "some time", |_| {
        start.elapsed() > Duration::from_millis(500)
    });
    assert!(a.sharing().moving && a.sharing().is_host);
    b.core.store.put_bytes(&bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
    assert!(!a.sharing().is_host && has(&a, take));
}

/// She would go on in a copy in which a part of “Slower” is silent.
#[test]
fn a_copy_waits_for_a_recording_that_only_an_alternative_plays() {
    for waits in [false, true] {
        let (mut a, mut b, _) = together();
        let (take, bytes) = record_without_the_file(&mut b);
        agree([&mut a, &mut b]);
        assert_eq!(a.files_on_their_way(), 1);
        let copy = a.folder().join("Copy.moss");
        let why = a.save_as(&copy).unwrap_err().to_string();
        assert!(why.starts_with("One file of this project has not"), "{why}");
        if waits {
            b.core.store.put_bytes(&bytes, "wav").unwrap();
            b.sharing.files.look_again();
            until([&mut a, &mut b], "it is here", |[a, _]| {
                a.files_on_their_way() == 0
            });
            a.save_as(&copy).unwrap();
        } else {
            a.save_as_it_is(&copy).unwrap();
        }
        assert_eq!(has(&a, take), waits);
    }
}

/// Whoever is there can still be sending it, and Moss knows of that only when it has come. So it
/// says of no file too early that nobody has it: the copy would be silent there for good.
#[test]
fn a_file_that_nobody_has_is_told_apart() {
    let (mut a, mut b, voice) = together_and_quick();
    b.sharing.files.pace.quiet = Duration::from_millis(50);
    let (take, bytes) = record_without_the_file(&mut b);
    let is_absent = |rig: &Rig| rig.sharing.files.is_absent(take);
    until([&mut a, &mut b], "the server does not have it", |[a, b]| {
        is_everywhere(&[a, b]) && is_absent(a) && is_absent(b)
    });
    let missing = |coming: &[FileHash], nobody: &[FileHash]| MissingFiles {
        coming: coming.iter().copied().collect(),
        nobody: nobody.iter().copied().collect(),
        ..MissingFiles::default()
    };
    assert_eq!(a.missing_files(), missing(&[take], &[]));
    b.close();
    a.until("Ben is gone", |s| s.sharing.people.online().is_empty());
    assert_eq!(a.missing_files(), missing(&[], &[take]));

    // This one the server has.
    sing(&mut a, voice, 0, 220.0);
    a.until("it is there", |s| s.sharing().uploads == Some(0));
    let clips = a.project().clips_on(voice);
    let sung = clips.filter_map(|clip| a.project().recording(clip.source));
    let sung = sung.last().unwrap().file;
    fs::remove_file(a.core.store.path(&media_hash(sung)).unwrap()).unwrap();
    assert_eq!(a.missing_files(), missing(&[sung], &[take]));
    a.sharing.files.look_again();
    a.until("it is here again", |s| s.missing_files().coming.is_empty());
    assert_eq!(a.missing_files(), missing(&[], &[take]));

    b.open();
    b.core.store.put_bytes(&bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it comes after all", |[a, _]| {
        a.missing_files() == MissingFiles::default()
    });
}

/// It is often there again after a moment, and then somebody can still have it.
#[test]
fn without_a_connection_nobody_knows_who_has_a_file() {
    let (mut a, mut b, _) = together();
    b.sharing.files.pace.quiet = Duration::from_millis(50);
    let (take, _) = record_without_the_file(&mut b);
    until([&mut a, &mut b], "the server does not have it", |[_, b]| {
        b.sharing.files.is_absent(take)
    });
    a.close();
    b.until("Anna’s server is gone", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    let missing = b.missing_files();
    assert_eq!(missing.coming, [take].into());
    assert!(missing.nobody.is_empty());
}

/// An instrument of Ben’s.
fn add_keys(editor: &mut Editor) -> (TrackId, SlotId) {
    let keys = (editor.add_track(TrackKind::Instrument, "Keys", None)).unwrap();
    let organ = Device::Plugin(instrument());
    (keys, editor.add_slot(keys, organ, None, None).unwrap())
}

/// He has sent that there is a file with the sound, but not yet the file.
fn render(editor: &mut Editor, clip: ClipId, slot: SlotId, file: FileHash) {
    let project = editor.project();
    let clip = project.clip(clip).unwrap();
    let version = NewVersion {
        source: clip.source,
        is_cut: false,
        slots: vec![slot],
        recipe: project.recipe_for(clip).unwrap(),
        file,
        gain: 1.0,
        bpm: project.bpm(),
        beat_zero: 0,
        frames: 96_000,
        length: 4 * TICKS_PER_QUARTER,
    };
    editor.publish_version(version).unwrap();
}

/// The same with what his effect makes of the only recording that goes through it.
fn print(editor: &mut Editor, file: FileHash) {
    let jobs = (editor.project()).print_jobs(editor.me(), |_| true, |_| true, |_, _| false);
    let print = NewPrint {
        job: jobs[0].clone(),
        file,
        gain: 1.0,
        bpm: editor.project().bpm(),
        frames: 48_000,
    };
    editor.publish_print(&print).unwrap();
}

/// Whoever does not have the plug-in hears nothing without them.
#[test]
fn a_copy_and_a_move_wait_for_the_rendered_sounds_of_alternatives() {
    let (mut a, mut b, _) = together_and_quick();
    let editor = &mut b.core.editor;
    editor.new_alternative("Slow").unwrap();
    let (keys, slot) = add_keys(editor);
    let clip = editor.add_midi_clip(keys, 0, 4 * TICKS_PER_QUARTER, "Verse");
    render(editor, clip.unwrap(), slot, FileHash([7; 32]));
    editor.open_alternative(ChangeId::MAIN).unwrap();
    until([&mut a, &mut b], "she waits for it", |[a, _]| {
        (a.files_on_their_way(), a.files_missing_to_move()) == (1, Some(1))
    });
}

/// Ben has sent that his effect has rendered his voice, but not yet the file. It counts, whether
/// the alternative is open here or not.
#[test]
fn a_copy_and_a_move_wait_for_what_the_effects_of_others_make() {
    let (mut a, mut b, voice) = together_and_quick();
    a.plugins.uninstall(&effect());
    // His Moss would send the real file.
    b.plugins.uninstall(&effect());
    let recorded = FileHash(b.core.store.put_bytes(b"a voice", "wav").unwrap().0);
    let editor = &mut b.core.editor;
    let slow = editor.new_alternative("Slow").unwrap();
    (editor.add_slot(voice, Device::Plugin(effect()), None, None)).unwrap();
    let take = NewRecording {
        file: recorded,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor.add_recording(voice, take, 0, 0, "Take").unwrap();
    print(editor, FileHash([7; 32]));
    editor.open_alternative(ChangeId::MAIN).unwrap();
    b.sharing.files.look_again();
    agree([&mut a, &mut b]);
    for open in [ChangeId::MAIN, slow] {
        a.core.editor.open_alternative(open).unwrap();
        a.sharing.files.project_changed();
        until([&mut a, &mut b], "the lists are new", |[a, _]| {
            has(a, recorded) && a.sharing.files.knows_elsewhere(open)
        });
        let missing = (a.files_on_their_way(), a.files_missing_to_move());
        assert_eq!(missing, (1, Some(1)), "in Main: {}", open == ChangeId::MAIN);
        // A template has only the open one.
        let rock = Template::named(a.profile.folder(), "Rock").unwrap();
        let copy = a.copy_for(&rock).unwrap();
        assert_eq!(copy.missing(), usize::from(open == slow));
        assert!(a.can_complete(&copy));
    }
}

/// To read all alternatives here would stop the window of a large song for seconds, each time that
/// something new comes.
#[test]
fn a_move_leaves_it_to_the_thread_to_read_the_other_alternatives() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    a.sharing.files.pace.quiet = 2 * crate::support::LIMIT;
    a.sharing.files.pace.latest = 2 * crate::support::LIMIT;
    let (take, bytes) = record_without_the_file(&mut b);
    agree([&mut a, &mut b]);
    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.move_to_server(true, 0).unwrap();
    // This computer can be slow.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    for _ in 0..3 {
        let next = a.sharing.moving.as_ref().unwrap().look_at;
        until([&mut a, &mut b], "it looks again", |[a, _]| {
            a.sharing.moving.as_ref().unwrap().look_at > next
        });
        assert!(
            a.sharing.files.still_wanted().is_empty(),
            "the window has read them"
        );
    }
    a.sharing.files.pace.quiet = Duration::ZERO;
    until([&mut a, &mut b], "the thread has said it", |[a, _]| {
        a.sharing.files.still_wanted().contains(&take)
    });
    assert!(a.sharing().moving && a.sharing().is_host, "it has left");
    b.core.store.put_bytes(&bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
}

/// Ben has rendered another verse in “Slow” in this moment. What the thread had said before does
/// not count any more.
#[test]
fn a_move_right_after_a_change_waits_for_its_rendered_sound() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let bytes = b"a verse of the organ";
    let sound = b.core.store.put_bytes(bytes, "wav").unwrap();
    fs::remove_file(b.core.store.path(&sound).unwrap()).unwrap();
    let file = FileHash(sound.0);
    let slow = b.core.editor.new_alternative("Slow").unwrap();
    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "the thread has answered", |[a, _]| {
        a.sharing.files.knows_elsewhere(ChangeId::MAIN)
    });
    let editor = &mut b.core.editor;
    editor.open_alternative(slow).unwrap();
    let (keys, slot) = add_keys(editor);
    let clip = editor.add_midi_clip(keys, 0, 4 * TICKS_PER_QUARTER, "Verse");
    render(editor, clip.unwrap(), slot, file);
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.move_to_server(true, 0).unwrap();
    // This computer can be slow.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    until([&mut a, &mut b], "she knows of it", |[a, _]| {
        a.files_missing_to_move() == Some(1)
    });
    assert!(a.sharing().moving && a.sharing().is_host, "it has left");
    b.core.store.put_bytes(bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
    assert!(!a.sharing().is_host && has(&a, file));
}

/// The window of Share asks for the number after each edit of others.
#[test]
fn how_many_files_are_missing_is_what_the_thread_has_said() {
    let (mut a, mut b, _) = together();
    let is_held = |a: &mut Rig, it: bool| {
        a.sharing.files.pace.quiet = 2 * crate::support::LIMIT * u32::from(it);
        a.sharing.files.pace.latest = 2 * crate::support::LIMIT;
    };
    is_held(&mut a, true);
    assert_eq!(a.files_missing_to_move(), Some(0), "there is only Main");
    let (take, _) = record_without_the_file(&mut b);
    agree([&mut a, &mut b]);
    assert_eq!(a.files_missing_to_move(), None);
    is_held(&mut a, false);
    until([&mut a, &mut b], "the thread has said it", |[a, _]| {
        a.files_missing_to_move() == Some(1)
    });

    is_held(&mut a, true);
    let editor = &mut b.core.editor;
    let slow = editor.alternatives()[1].id;
    editor.open_alternative(slow).unwrap();
    let voice = editor.project().tracks_in_order()[0].id;
    let second = NewRecording {
        file: FileHash([7; 32]),
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor.add_recording(voice, second, 0, 0, "Take").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(a.files_missing_to_move(), Some(1), "the window has read it");
    // It comes, so there is one less, without a look.
    b.core.store.put_bytes(b"only in there", "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "the first one is here", |[a, _]| {
        has(a, take)
    });
    assert_eq!(a.files_missing_to_move(), Some(0));
    is_held(&mut a, false);
    until([&mut a, &mut b], "the thread has said more", |[a, _]| {
        a.files_missing_to_move() == Some(1)
    });
}

/// In a busy song the thread is always behind. When there is no more time, the window reads the
/// alternatives once, also what an effect of somebody else has made there.
#[test]
fn a_move_that_is_late_does_not_leave_without_a_rendered_sound() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, voice) = together();
    a.sharing.files.pace.quiet = 2 * crate::support::LIMIT;
    a.sharing.files.pace.latest = 2 * crate::support::LIMIT;
    b.plugins.uninstall(&effect());
    let recorded = FileHash(b.core.store.put_bytes(b"a voice", "wav").unwrap().0);
    let editor = &mut b.core.editor;
    editor.new_alternative("Slow").unwrap();
    (editor.add_slot(voice, Device::Plugin(effect()), None, None)).unwrap();
    let take = NewRecording {
        file: recorded,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor.add_recording(voice, take, 0, 0, "Take").unwrap();
    print(editor, FileHash([7; 32]));
    editor.open_alternative(ChangeId::MAIN).unwrap();
    b.sharing.files.look_again();
    agree([&mut a, &mut b]);
    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.core.store.put_bytes(b"a voice", "wav").unwrap();

    // Save As asks the same.
    assert_eq!(a.files_on_their_way(), 1);
    a.move_to_server(true, 0).unwrap();
    // This computer can be slow.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    until([&mut a, &mut b], "nothing has crossed", |[a, _]| {
        a.sharing.settling.left(&a.core, false).is_empty()
    });
    a.sharing.moving.as_mut().unwrap().until = Instant::now();
    until([&mut a, &mut b], "the time is up", |[a, _]| {
        !a.sharing().moving
    });
    let why = a.sharing().not_moved.clone();
    let expected = "One file has not arrived from the others yet.";
    assert_eq!(why.as_deref(), Some(expected));
    assert!(a.sharing().is_host, "it has left");
}

/// Stop Sharing has forgotten what the thread had said.
#[test]
fn sharing_again_through_a_server_waits_for_the_rendered_sounds_of_alternatives() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together_and_quick();
    let bytes = b"a verse of the organ";
    let sound = b.core.store.put_bytes(bytes, "wav").unwrap();
    fs::remove_file(b.core.store.path(&sound).unwrap()).unwrap();
    let file = FileHash(sound.0);
    let editor = &mut b.core.editor;
    editor.new_alternative("Slow").unwrap();
    let (keys, slot) = add_keys(editor);
    let clip = editor.add_midi_clip(keys, 0, 4 * TICKS_PER_QUARTER, "Verse");
    render(editor, clip.unwrap(), slot, file);
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    a.stop_sharing().unwrap();

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.share().unwrap();
    assert!(a.sharing().moving && a.sharing().is_host, "it has left");
    // Ben can need a while to come back.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    a.sharing.files.pace.quiet = Duration::from_millis(50);
    until([&mut a, &mut b], "she waits for it", |[a, b]| {
        a.files_missing_to_move() == Some(1) && b.sharing().status == SharingStatus::Connected
    });
    assert!(a.sharing().moving && a.sharing().is_host);
    b.core.store.put_bytes(bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
    assert!(!a.sharing().is_host && has(&a, file));
}

/// It holds only the open song. That also names the sound of the first take, but only “Slow”
/// plays it.
#[test]
fn a_template_does_not_wait_for_other_alternatives() {
    let (mut a, mut b, _) = together_and_quick();
    let editor = &mut b.core.editor;
    let (keys, slot) = add_keys(editor);
    let take = |key| NewMidiTake {
        start: 0,
        end: 4 * TICKS_PER_QUARTER,
        notes: vec![note(key)],
        ..Default::default()
    };
    let clip = (editor.record_midi_takes(keys, None, &[take(60)], Some(0))).unwrap();
    render(editor, clip, slot, FileHash([7; 32]));
    editor.new_alternative("Slow").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    (editor.record_midi_takes(keys, Some(clip), &[take(72)], Some(0))).unwrap();
    render(editor, clip, slot, FileHash([8; 32]));
    until([&mut a, &mut b], "a copy waits for both", |[a, _]| {
        a.files_on_their_way() == 2
    });
    let rock = Template::named(a.profile.folder(), "Rock").unwrap();
    let copy = a.copy_for(&rock).unwrap();
    assert!(copy.missing() == 1 && a.can_complete(&copy));
}

/// Ben sings through an effect that only he has, and nobody renders by itself. Returns the effect.
fn sing_through_an_effect(a: &mut Rig, b: &mut Rig, voice: TrackId, sounds: [&Late; 2]) -> SlotId {
    for rig in [a, &mut *b] {
        rig.plugins.uninstall(&effect());
    }
    let editor = &mut b.core.editor;
    let slot = editor.add_slot(voice, Device::Plugin(effect()), None, None);
    let take = NewRecording {
        file: sounds[0].file,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor.add_recording(voice, take, 0, 0, "Take").unwrap();
    print(editor, sounds[1].file);
    slot.unwrap()
}

/// A file of Ben’s that arrives only after everybody knows of it.
struct Late {
    file: FileHash,
    bytes: Vec<u8>,
}

impl Late {
    fn new(ben: &Rig, bytes: &[u8]) -> Self {
        // Not in the folder of the song yet.
        let aside = Store::open(ben.folder().join("aside")).unwrap();
        Self {
            file: FileHash(aside.put_bytes(bytes, "wav").unwrap().0),
            bytes: bytes.to_vec(),
        }
    }

    fn send(&self, ben: &mut Rig) {
        ben.core.store.put_bytes(&self.bytes, "wav").unwrap();
        ben.sharing.files.look_again();
    }
}

/// A template that waits only for this file.
fn template_that_waits_for(late: &Late, a: &mut Rig, b: &mut Rig) -> TemplateCopy {
    until([&mut *a, b], "she misses only this one", |[a, _]| {
        a.sharing.missing(&a.core) == BTreeSet::from([late.file])
    });
    let rock = Template::named(a.profile.folder(), "Rock").unwrap();
    let copy = a.copy_for(&rock).unwrap();
    assert_eq!(copy.missing(), 1);
    copy
}

/// It never gives up, and in the end it has everything.
fn waits_until_it_is_there(copy: TemplateCopy, late: &Late, a: &mut Rig, b: &mut Rig) {
    until([a, b], "the file is here for the template", |[a, _]| {
        let is_whole = copy.missing() == 0;
        assert!(is_whole || a.can_complete(&copy), "it gives up");
        is_whole
    });
    let folder = copy.write(false).unwrap().unwrap().path.join("files");
    let store = Store::open(folder).unwrap();
    assert!(store.contains(&media_hash(late.file)));
}

#[test]
fn a_template_waits_on_in_another_alternative() {
    for is_effect in [false, true] {
        let (mut a, mut b, voice) = together_and_quick();
        let slow = b.core.editor.new_alternative("Slow").unwrap();
        b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
        let sounds = [&b"a voice"[..], b"what the effect makes of it"];
        let [first, second] = &sounds.map(|bytes| Late::new(&b, bytes));
        sing_through_an_effect(&mut a, &mut b, voice, [first, second]);
        let (soon, late) = match is_effect {
            true => (first, second),
            false => (second, first),
        };
        soon.send(&mut b);
        let copy = template_that_waits_for(late, &mut a, &mut b);
        a.core.editor.open_alternative(slow).unwrap();
        assert!(a.can_complete(&copy), "right after she has gone there");
        a.sharing.files.project_changed();
        until(
            [&mut a, &mut b],
            "her Moss knows what Slow needs",
            |[a, _]| {
                assert!(a.can_complete(&copy), "it gives up");
                a.sharing.files.knows_elsewhere(slow)
            },
        );
        late.send(&mut b);
        waits_until_it_is_there(copy, late, &mut a, &mut b);
    }
}

/// Nobody needs the first sound any more then, but the template has the song from before.
#[test]
fn a_template_waits_on_when_the_effect_is_changed_again() {
    let (mut a, mut b, voice) = together_and_quick();
    let sounds = [&b"a voice"[..], b"what the effect made first"];
    let [take, first] = sounds.map(|bytes| Late::new(&b, bytes));
    let slot = sing_through_an_effect(&mut a, &mut b, voice, [&take, &first]);
    take.send(&mut b);
    let copy = template_that_waits_for(&first, &mut a, &mut b);
    let settings = b.core.store.put_bytes(b"other settings", "state").unwrap();
    let editor = &mut b.core.editor;
    editor.set_slot_state(slot, FileHash(settings.0)).unwrap();
    let second = FileHash([8; 32]);
    print(editor, second);
    until([&mut a, &mut b], "she waits for the new sound", |[a, _]| {
        assert!(a.can_complete(&copy), "it gives up");
        let missing = a.sharing.missing(&a.core);
        missing.contains(&second) && !missing.contains(&first.file)
    });
    first.send(&mut b);
    waits_until_it_is_there(copy, &first, &mut a, &mut b);
}

/// Ben sings, and deletes the region before a file of it has arrived. Only a template waits for it.
fn template_of_a_deleted_region() -> (Rig, Rig, TemplateCopy, Late) {
    let (mut a, mut b, voice) = together_and_quick();
    let sounds = [&b"a voice"[..], b"what the effect makes of it"];
    let [take, late] = sounds.map(|bytes| Late::new(&b, bytes));
    sing_through_an_effect(&mut a, &mut b, voice, [&take, &late]);
    take.send(&mut b);
    let copy = template_that_waits_for(&late, &mut a, &mut b);
    let clip = b.project().clips().next().unwrap().id;
    b.core.editor.delete_clips(&[clip]).unwrap();
    until([&mut a, &mut b], "her song needs nothing", |[a, _]| {
        a.project().clips().len() == 0 && a.sharing.missing(&a.core).is_empty()
    });
    (a, b, copy, late)
}

/// The new client has not been told what the last one was to fetch.
#[test]
fn a_template_gets_what_the_song_does_not_need_also_after_a_lost_connection() {
    let (mut a, mut b, copy, late) = template_of_a_deleted_region();
    let session: &mut Session = &mut a;
    session.sharing.connect(&mut session.core);
    until([&mut a, &mut b], "she is back", |[a, _]| {
        a.sharing().status == SharingStatus::Connected
    });
    late.send(&mut b);
    waits_until_it_is_there(copy, &late, &mut a, &mut b);
}

/// The song does not need the file, so it moves without it. Ben stays behind with it.
#[test]
fn a_template_gives_up_when_the_song_goes_to_a_server() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, copy, _) = template_of_a_deleted_region();
    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    assert!(a.can_complete(&copy));
    a.move_to_server(true, 0).unwrap();
    // This computer can be slow.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    until([&mut a, &mut b], "it has moved", |[a, _]| {
        !a.sharing().is_host && a.sharing().status == SharingStatus::Connected
    });
    assert!(copy.missing() == 1 && !a.can_complete(&copy));
}

/// A region that somebody has moved to an empty track goes on with its instrument, also when the
/// track of that is gone. Without the settings, nobody can render it again.
#[test]
fn a_copy_and_a_move_wait_for_the_settings_of_a_borrowed_instrument() {
    for is_open in [true, false] {
        let (mut a, mut b, _) = together_and_quick();
        a.plugins.uninstall(&instrument());
        let add = |e: &mut Editor| {
            let [keys, empty] = ["Keys", "Empty"].map(|name| {
                let track = e.add_track(TrackKind::Instrument, name, None);
                track.unwrap()
            });
            // They have not arrived.
            let settings = Some(FileHash([7; 32]));
            e.add_slot(keys, Device::Plugin(instrument()), None, settings)?;
            let clip = e.add_midi_clip(keys, 0, 4 * TICKS_PER_QUARTER, "Verse")?;
            Ok((keys, empty, clip))
        };
        let (keys, track, clip) = a.edit(add).unwrap();
        agree([&mut a, &mut b]);
        let missing = |rig: &Rig| (rig.files_on_their_way(), rig.files_missing_to_move());
        assert_eq!(missing(&a), (1, Some(1)));

        let editor = &mut b.core.editor;
        if !is_open {
            editor.new_alternative("Slow").unwrap();
        }
        let start = 0;
        (editor.move_clips(&[ClipTarget { clip, track, start }])).unwrap();
        editor.delete_tracks(&[keys]).unwrap();
        assert_eq!(editor.project().clip(clip).unwrap().sound_from, keys);
        if !is_open {
            editor.open_alternative(ChangeId::MAIN).unwrap();
            editor.delete_tracks(&[keys]).unwrap();
        }
        agree([&mut a, &mut b]);
        assert_eq!(a.files_on_their_way(), 1, "open: {is_open}");
        until([&mut a, &mut b], "the thread says so, too", |[a, _]| {
            missing(a) == (1, Some(1))
        });
    }
}

/// Until the old server says the numbers again, they have only the former ones.
#[test]
fn alternatives_of_others_do_not_hold_up_the_way_back_after_a_move_that_failed() {
    let (mut a, mut b, _) = together();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let all = songs(&b);
    a.core.editor.leave_server().unwrap();
    a.open();
    agree([&mut a, &mut b]);
    assert!(songs(&a) == all);
}

/// Cleo joins and opens “Slower”.
fn left_in_slower(a: &mut Rig, b: &mut Rig) -> (Rig, ChangeId) {
    let (slow, _) = make_alternatives(b);
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(a));
    agree([a, b, &mut c]);
    c.open_alternative(slow).unwrap();
    (c, slow)
}

#[test]
fn a_song_that_was_left_in_another_alternative_opens_and_connects_there() {
    let (mut a, mut b, voice) = together();
    let (mut c, slow) = left_in_slower(&mut a, &mut b);
    c.open();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), slow);
    c.edit(|e| e.rename_track(voice, "Choir")).unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(names(&a), ["Voice"]);
    assert!(songs(&c) == songs(&b) && songs(&a) == songs(&b));
    c.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(names(&c), ["Voice"]);
}

/// Somebody whose Moss stopped in the middle of a recording in “Slower”.
fn interrupted_in_slower(a: &mut Rig, b: &mut Rig, voice: TrackId) -> (Rig, ChangeId) {
    let (mut c, slow) = left_in_slower(a, b);
    c.stop_sharing().unwrap();
    c.open();
    let mut mic = c.use_offline_input(1);
    c.arm_track(voice, true);
    c.record().unwrap();
    let unfinished = c.song().join("unfinished");
    let files = || {
        let files = fs::read_dir(&unfinished).into_iter().flatten();
        files.map(|it| it.unwrap().path())
    };
    // A thread of its own writes it. After the count-in, it replaces the note beside it, so a
    // file can be gone again. Half a second later, that is long over.
    let is_long = |path: std::path::PathBuf| path.metadata().is_ok_and(|it| it.len() > 500_000);
    for () in crate::support::attempts() {
        if files().any(is_long) {
            break;
        }
        c.tick();
        let at = c.host_time();
        let heard = c.let_pass(crate::support::TICK);
        mic.feed(&vec![0.2; heard.len() / 2], at);
    }
    // What a crash leaves at this moment.
    let kept: Vec<_> = files()
        .map(|it| (it.clone(), fs::read(it).unwrap()))
        .collect();
    c.cancel_recording();
    c.close();
    for (path, bytes) in kept {
        fs::write(path, bytes).unwrap();
    }
    (c, slow)
}

/// Everybody gets it, but not in Main.
#[test]
fn an_interrupted_recording_stays_in_its_alternative_when_somebody_joins_again() {
    let (mut a, mut b, voice) = together();
    let (mut c, slow) = interrupted_in_slower(&mut a, &mut b, voice);
    c.join(&invite(&a));
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), slow);
    let why = c.open_alternative(ChangeId::MAIN).unwrap_err().to_string();
    assert!(why.contains("the right alternative"), "{why}");
    let before = c.project().clone();
    let path = c.interrupted_recordings()[0].path.clone();
    c.recover_recording(&path).unwrap();
    c.until("recovered", |s| *s.project() != before);
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(a.project().clips().len(), 0);
    a.open_alternative(slow).unwrap();
    assert!(a.project() == c.project());
}

/// Moss advises this when the server has lost the song, or its invitation is lost.
#[test]
fn a_copy_of_a_song_with_the_alternatives_of_others_can_be_shared() {
    let (mut a, mut b, _) = together_and_quick();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "every file is here", |[a, _]| {
        a.files_on_their_way() == 0
    });
    let copy = a.folder().join("Copy.moss");
    a.save_as(&copy).unwrap();
    assert_eq!(shown(&a), ["Main", "Slower", "Gone"]);
    a.open_alternative(slow).unwrap();
    assert_eq!(names(&a), ["Slow Voice"]);
    a.share().unwrap();
    agree([&mut a]);
    assert_eq!(a.editor().alternative(), slow);
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut c]);
    assert!(songs(&c) == songs(&a));

    // It takes along what Anna has done in there herself.
    let copy = a.folder().join("Another.moss");
    a.save_as(&copy).unwrap();
    (a.edit(|e| e.add_track(TrackKind::Audio, "Mine", None))).unwrap();
    a.share().unwrap();
    agree([&mut a]);
    let mut d = Rig::without_project("Dora");
    d.join(&invite(&a));
    agree([&mut a, &mut d]);
    assert!(songs(&d) == songs(&a));
    d.open_alternative(slow).unwrap();
    assert_eq!(names(&d), ["Slow Voice", "Mine"]);
}

/// What has been edited since the last tick, but as a Moss that does not exist yet would do it.
pub(super) fn send_as_newer(rig: &mut Rig) {
    let newer = rig.core.editor.take_outgoing();
    let client = rig.sharing.client.as_ref().unwrap();
    for change in newer {
        let mut bytes = change.to_bytes();
        // The real change is packed into it, and begins with the same format and date.
        let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
        if inside > 0 {
            bytes[inside] = 99;
        }
        let author = change.author.person.to_bytes();
        let id = change.id.to_bytes();
        (client.send(moss_sharing::Change { id, author, bytes })).unwrap();
    }
}

/// It is only about that one.
#[test]
fn an_alternative_that_is_too_new_does_not_end_the_sharing_of_main() {
    let (mut a, mut b, voice) = together();
    let slow = b.core.editor.new_alternative("Slow").unwrap();
    b.core.editor.rename_track(voice, "Slow Voice").unwrap();
    send_as_newer(&mut b);
    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    a.until("Anna has it", |a| {
        let all = a.editor().alternatives();
        all.iter().any(|it| it.id == slow && it.needs_update)
    });
    a.open();
    (a.edit(|e| e.rename_track(voice, "Lead"))).unwrap();
    a.until("Main goes on", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    assert_eq!(names(&a), ["Lead"]);
}

/// The question before the Trash: whoever deletes this copy takes nothing away from the others.
#[test]
fn the_others_have_the_alternatives_of_a_closed_copy_when_everything_has_arrived() {
    let (mut a, mut b, _) = together();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let sent = |rig: &Rig| {
        Session::others(&rig.song(), rig.profile.folder())
            .unwrap()
            .sent
    };
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut b, &mut c]);
    c.close();
    assert_eq!(sent(&c), Sent::All);

    // As long as one of them is only here, somebody would lose it.
    let (mut editor, _) = Editor::open(&c.song(), c.profile.me().clone()).unwrap();
    editor.new_alternative("Mine").unwrap();
    let last = editor.unsent().last().unwrap().id;
    let seen = editor.seen();
    drop(editor);
    assert_eq!(sent(&c), Sent::NotAll);
    let (mut editor, _) = Editor::open(&c.song(), c.profile.me().clone()).unwrap();
    assert_eq!(editor.unsent().count(), 1);
    editor.acknowledged(last, seen + 1).unwrap();
    drop(editor);
    assert_eq!(sent(&c), Sent::All);
}

fn person(rig: &Rig, name: &str) -> PersonState {
    let mut people = rig.people().into_iter();
    people.find(|person| person.name == name).unwrap()
}

fn nobody_is_told_to_update(rigs: &[&Rig]) {
    let mut notices = rigs.iter().flat_map(|rig| rig.notices());
    assert!(!notices.any(|it| it.contains("older version")));
}

/// Tracks have the same ids in every alternative, so the others have to know where somebody is.
#[test]
fn the_others_know_in_which_alternative_i_am() {
    let (mut a, mut b, voice) = together();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    assert_eq!(person(&a, "Ben").alternative, Some(ChangeId::MAIN));

    b.core.editor.open_alternative(slow).unwrap();
    b.select_track(Some(voice));
    b.seek(960);
    let is_there = |rig: &Rig| {
        let ben = person(rig, "Ben");
        ben.alternative == Some(slow)
            && ben.selected_track == Some(voice)
            && ben.playhead == Some(960.0)
    };
    until([&mut a, &mut b], "Anna sees him in Slower", |[a, _]| {
        is_there(a)
    });
    assert_eq!(person(&b, "Anna").alternative, Some(ChangeId::MAIN));
    assert!(is_there(&b), "and he sees himself there");

    // Her Moss is the server. He comes back with the same connection, and she with another one.
    a.close();
    b.until("she is gone", |b| {
        matches!(b.sharing().status, SharingStatus::Offline(_))
    });
    assert_eq!(person(&b, "Anna").alternative, None);
    a.open();
    until([&mut a, &mut b], "both know it again", |[a, b]| {
        person(a, "Ben").is_online && is_there(a) && person(b, "Anna").is_online
    });
    assert_eq!(person(&b, "Anna").alternative, Some(ChangeId::MAIN));
    assert!(!person(&a, "Ben").knows_only_main && !person(&b, "Anna").knows_only_main);

    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    until([&mut a, &mut b], "he is back in Main", |[a, _]| {
        person(a, "Ben").alternative == Some(ChangeId::MAIN)
    });
    assert_eq!(person(&a, "Ben").selected_track, Some(voice));
    nobody_is_told_to_update(&[&a, &b]);
}

/// He works on the tracks of the other alternative, so nobody waits here until he is back.
#[test]
fn the_sound_of_somebody_elsewhere_is_made_here() {
    let (mut a, mut b, _) = together();
    let (slow, _) = make_alternatives(&mut b);
    b.core.editor.open_alternative(slow).unwrap();
    until([&mut a, &mut b], "Anna sees him in Slower", |[a, _]| {
        person(a, "Ben").alternative == Some(slow)
    });
    let ben = person(&a, "Ben").id;
    let (track, slot) = a.add_instrument("Keys");
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: TICKS_PER_QUARTER,
        key: 60,
        velocity: 100,
    };
    let of_ben = a.edit(|e| {
        let clip = e.add_midi_clip(track, 0, 4 * TICKS_PER_QUARTER, "Keys")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note])?;
        e.hand_over_slot(slot, ben)?;
        Ok(source)
    });
    let of_ben = of_ben.unwrap();
    until([&mut a, &mut b], "her Moss renders it", |[a, _]| {
        a.project().versions_of(of_ben).count() == 1
    });
}

/// The track is there in both of them, with the same id and another recording.
#[test]
fn a_recording_in_another_alternative_does_not_block_take_over() {
    let (mut a, mut b, _) = together();
    let (keys, slot) = b.add_instrument("Keys");
    b.until("the instrument is there", |b| {
        b.slot_state(slot).status == crate::SlotStatus::Ready
    });
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    b.select_track(Some(keys));
    b.record().unwrap();
    let records_in = |rig: &Rig, alternative| {
        let ben = person(rig, "Ben");
        ben.recording == Some(keys) && ben.alternative == Some(alternative)
    };
    until(
        [&mut a, &mut b],
        "Anna sees him record in Main",
        |[a, _]| records_in(a, ChangeId::MAIN),
    );
    let why = a.take_over_plugins(&[slot]).unwrap_err().to_string();
    assert!(why.contains("Ben is recording on “Keys”"), "{why}");
    b.stop();
    b.core.editor.open_alternative(slow).unwrap();
    b.record().unwrap();
    until(
        [&mut a, &mut b],
        "Anna sees him record in Slower",
        |[a, _]| records_in(a, slow),
    );
    a.take_over_plugins(&[slot]).unwrap();
    let me = a.editor().me();
    assert_eq!(a.project().slot(slot).unwrap().owner, Some(me));
}

/// Nobody may wait in another alternative for a Moss that cannot go there.
#[test]
fn an_older_moss_is_known_by_what_it_does_not_tell() {
    #[derive(Serialize)]
    struct StatusOf0_2_14 {
        selected: Option<TrackId>,
        recording: Option<TrackId>,
        is_playing: bool,
        is_following: bool,
        playhead: f64,
        called_at: i64,
        also_recording: Option<TrackId>,
        formats: u8,
    }
    let (mut a, mut b, voice) = together();
    a.core.is_older = true;
    a.select_track(Some(voice));
    a.seek(960);
    let expected = StatusOf0_2_14 {
        selected: Some(voice),
        recording: None,
        is_playing: false,
        is_following: false,
        playhead: 960.0,
        called_at: 0,
        also_recording: None,
        formats: 4,
    };
    let expected = postcard::to_stdvec(&expected).unwrap();
    // Somebody who sees the bytes.
    let invite = a.sharing.invite.clone().unwrap();
    let client = Client::join(ClientConfig {
        person: PersonId::from_raw(9).to_bytes(),
        ..super::super::Sharing::config(&a.core, &invite)
    });
    let anna = a.editor().me().to_bytes();
    let mut last = Vec::new();
    until([&mut a, &mut b], "Anna says where she is", |_| {
        for event in client.poll() {
            if let Event::People(people) = event {
                let people = people.into_iter().filter(|person| person.id == anna);
                last.extend(people.map(|person| person.status));
            }
        }
        last.last() == Some(&expected)
    });
    until([&mut a, &mut b], "Ben sees her", |[_, b]| {
        person(b, "Anna").selected_track == Some(voice)
    });
    assert!(person(&b, "Anna").knows_only_main);
    assert!(!person(&a, "Ben").knows_only_main);
    nobody_is_told_to_update(&[&a, &b]);
}

fn ben_sends_the_old_status(a: &mut Rig, b: &mut Rig) {
    b.core.is_older = true;
    b.seek(960);
    let ben = b.editor().me();
    until([a, b], "Anna knows Ben uses the older Moss", |[a, _]| {
        a.people().iter().any(|p| p.id == ben && p.knows_only_main)
    });
}

#[test]
fn the_newer_moss_names_who_hears_which_devices_differently() {
    let (mut a, mut b, voice) = together();
    let kit = a
        .edit(|e| e.add_track(TrackKind::Instrument, "Kit", None))
        .unwrap();
    a.insert_instrument(kit, crate::Instrument::Drums).unwrap();
    for track in [voice, kit] {
        a.insert_effect(track, moss_effects::Effect::Delay, None)
            .unwrap();
    }
    a.insert_effect(TrackId::OUTPUT, moss_effects::Effect::Reverb, None)
        .unwrap();
    ben_sends_the_old_status(&mut a, &mut b);
    agree([&mut a, &mut b]);

    let ben = person(&a, "Ben").id;
    let expected = Some((vec![ben], vec!["Delay", "Drums", "Reverb"]));
    assert_eq!(a.playback_differences(), expected);
    assert_eq!(b.playback_differences(), None);
    nobody_is_told_to_update(&[&a, &b]);

    let slow = a.new_alternative("Slow").unwrap();
    assert_eq!(a.editor().alternative(), slow);
    assert_eq!(a.playback_differences(), None);
    a.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(a.playback_differences(), expected);

    b.close();
    a.until("Ben has left", |a| {
        a.people().iter().any(|p| p.id == ben && !p.is_online)
    });
    assert_eq!(a.playback_differences(), None);

    b.open();
    b.select_track(Some(voice));
    until(
        [&mut a, &mut b],
        "Ben sends the current status",
        |[a, _]| {
            a.people()
                .iter()
                .any(|p| p.id == ben && p.selected_track == Some(voice) && !p.knows_only_main)
        },
    );
    assert_eq!(a.playback_differences(), None);
}

#[test]
fn only_devices_with_a_different_sound_are_named() {
    let (mut a, mut b, voice) = together();
    let eq = a
        .insert_effect(voice, moss_effects::Effect::Eq, None)
        .unwrap();
    let gain = a
        .insert_effect(voice, moss_effects::Effect::Gain, None)
        .unwrap();
    let reverb = a
        .insert_effect(voice, moss_effects::Effect::Reverb, None)
        .unwrap();
    a.edit(|e| e.turn_knobs(eq, &[(300, Some(1.)), (302, Some(-3.))]))
        .unwrap();
    a.edit(|e| e.bypass_slot(reverb, true)).unwrap();
    ben_sends_the_old_status(&mut a, &mut b);
    agree([&mut a, &mut b]);
    assert_eq!(a.playback_differences(), None);

    b.edit(|e| e.turn_knobs(eq, &[(2, Some(70.))])).unwrap();
    b.edit(|e| e.turn_knobs(gain, &[(8, Some(-3.))])).unwrap();
    agree([&mut a, &mut b]);
    let ben = person(&a, "Ben").id;
    assert_eq!(
        a.playback_differences(),
        Some((vec![ben], vec!["EQ", "Gain"]))
    );

    a.edit(|e| e.turn_knobs(eq, &[(2, None)])).unwrap();
    a.edit(|e| e.remove_slot(gain)).unwrap();
    assert_eq!(a.playback_differences(), None);
    a.edit(|e| e.bypass_slot(reverb, false)).unwrap();
    assert_eq!(a.playback_differences(), Some((vec![ben], vec!["Reverb"])));
    a.undo(UndoScope::Everything).unwrap();
    assert_eq!(a.playback_differences(), None);
    a.redo(UndoScope::Everything).unwrap();
    assert_eq!(a.playback_differences(), Some((vec![ben], vec!["Reverb"])));
    a.edit(|e| e.delete_tracks(&[voice])).unwrap();
    assert_eq!(a.playback_differences(), None);
}

/// Through a server, as for somebody who comes back.
#[test]
fn many_edits_that_cross_after_a_time_apart_give_few_messages() {
    let (mut a, mut b, _) = together();
    let keys = a
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let regions: Vec<_> = (0..40)
        .map(|i| {
            a.edit(|e| e.add_midi_clip(keys, i * BAR, BAR, &format!("Region {i}")))
                .unwrap()
        })
        .collect();
    agree([&mut a, &mut b]);
    for region in regions {
        b.edit(|e| e.set_clip_gain(&[region], -3.0)).unwrap();
        a.edit(|e| e.delete_clips(&[region])).unwrap();
    }
    a.until("the server has what Anna did", |a| {
        a.editor().unsent().next().is_none()
    });
    // A slow line can bring them in several parts, and each has messages of its own.
    b.sharing.waiting_until = Some(Instant::now() + 2 * crate::support::LIMIT);
    b.until("Ben has got all of it", |b| b.sharing.waiting.len() >= 40);
    b.sharing.waiting_until = Some(Instant::now());
    agree([&mut a, &mut b]);
    let notices = b.notices();
    assert_eq!(notices.len(), 4, "{notices:#?}");
}

#[test]
fn the_same_moss_plays_the_same_devices_even_after_reconnecting() {
    let (mut a, mut b, voice) = together();
    a.insert_effect(voice, moss_effects::Effect::Reverb, None)
        .unwrap();
    let (anna, ben) = (a.editor().me(), b.editor().me());
    let sees_voice = |rig: &Rig, id| {
        rig.people()
            .iter()
            .any(|p| p.id == id && p.selected_track == Some(voice))
    };
    for reconnect in [false, true] {
        if reconnect {
            b.close();
            a.until("Ben has left", |a| {
                a.people().iter().any(|p| p.id == ben && !p.is_online)
            });
            b.open();
        }
        agree([&mut a, &mut b]);
        a.select_track(Some(voice));
        b.select_track(Some(voice));
        until(
            [&mut a, &mut b],
            "both have each other's status",
            |[a, b]| sees_voice(a, ben) && sees_voice(b, anna),
        );
        assert_eq!(a.playback_differences(), None);
        assert_eq!(b.playback_differences(), None);
    }
}

// ---- a song that everybody can open elsewhere -----------------------------------------

pub(super) const BAR: Ticks = 4 * TICKS_PER_QUARTER;

/// Anna and Ben share a song with “Slow”, and both are in Main.
fn with_slow() -> (Rig, Rig, ChangeId) {
    let (mut a, mut b, _) = together();
    let slow = a.new_alternative("Slow").unwrap();
    a.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    (a, b, slow)
}

/// What Ben is in, Anna deletes. He goes on in it, and can bring it back for both.
#[test]
fn whoever_is_in_a_deleted_alternative_hears_it_once() {
    let (mut a, mut b, slow) = with_slow();
    b.open_alternative(slow).unwrap();
    // The tabs and the history show all of this.
    a.rename_alternative(slow, "Slower").unwrap();
    let fast = a.new_alternative("Fast").unwrap();
    a.open_alternative(ChangeId::MAIN).unwrap();
    a.delete_alternative(fast).unwrap();
    a.restore_alternative(fast).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(b.notices(), Vec::<String>::new());

    let told = |rig: &Rig| {
        let text = "Anna deleted “Slower”. You are still in it and can keep working.";
        let notices = rig.changes.iter().flat_map(|changed| &changed.notices);
        let notice = Notice::offering(text, Offer::RestoreAlternative(slow));
        notices.filter(|it| **it == notice).count()
    };
    a.delete_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!((told(&a), told(&b)), (0, 1));
    let hiss = |e: &mut Editor| e.add_track(TrackKind::Audio, "Hiss", None);
    a.edit(hiss).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(told(&b), 1, "not again with the next change");

    let come_back = |a: &mut Rig, b: &mut Rig, meanwhile: &dyn Fn(&mut Rig)| {
        a.close();
        b.until("she is gone", |b| {
            matches!(b.sharing().status, SharingStatus::Offline(_))
        });
        a.open();
        meanwhile(a);
        agree([a, b]);
    };
    come_back(&mut a, &mut b, &|_| ());
    assert_eq!(told(&b), 1, "he knows it already");
    let hum = |e: &mut Editor| e.add_track(TrackKind::Audio, "Hum", None);
    b.edit(hum).unwrap();
    b.restore_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(songs(&a), songs(&b));
    a.open_alternative(slow).unwrap();
    assert_eq!(names(&a), ["Voice", "Hum"]);
    assert_eq!(a.editor().alternative_deleted_by(slow), None);

    // Also if it happens while he is not connected.
    a.open_alternative(ChangeId::MAIN).unwrap();
    come_back(&mut a, &mut b, &|a| a.delete_alternative(slow).unwrap());
    assert_eq!(told(&b), 2);
}

/// Ben has joined after “Slow” began, was never in it, and has chosen no color.
#[test]
fn whoever_came_later_has_a_name_and_a_color_in_an_older_alternative() {
    let mut a = shared();
    let slow = a.new_alternative("Slow").unwrap();
    let mut b = Rig::without_project("Ben");
    b.profile.set_me("Ben", None).unwrap();
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "he is there", |[a, _]| {
        a.people().iter().any(|it| it.name == "Ben" && it.is_online)
    });
    assert_eq!(person(&a, "Ben").colour, None);
    b.delete_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    let told = "Ben deleted “Slow”. You are still in it and can keep working.";
    assert_eq!(a.notices(), [told]);
}

fn is_in(rig: &Rig) -> bool {
    rig.follow_state().is_following
}

/// Anna and Ben play together, from the beginning.
fn play_together(a: &mut Rig, b: &mut Rig) {
    a.follow(true);
    until([a, b], "Ben is brought in", |[_, b]| is_in(b));
    a.play_from(0);
    until([a, b], "both play", |rigs| {
        rigs.iter()
            .all(|rig| rig.transport().playing && rig.playhead() > 100.0)
    });
}

/// Whether the last thing that the room was told is to play.
fn room_plays(rig: &Rig) -> bool {
    rig.sharing.room.command.is_some_and(|it| it.playing)
}

#[test]
fn together_ends_when_i_go_to_another_alternative() {
    let (mut a, mut b, slow) = with_slow();
    let own = (Some((20 * BAR, 21 * BAR)), false);
    b.set_cycle(own.0, own.1);
    a.set_cycle(Some((0, 64 * BAR)), true);
    play_together(&mut a, &mut b);
    assert_eq!(b.transport().active_cycle(), Some((0, 64 * BAR)));

    b.open_alternative(slow).unwrap();
    assert!(!is_in(&b) && b.transport().playing);
    assert_eq!((b.transport().cycle, b.transport().cycle_is_on), own);
    // Neither of them moves the other now.
    b.stop();
    until([&mut a, &mut b], "Anna knows where he is", |[a, _]| {
        person(a, "Ben").alternative == Some(slow)
    });
    assert!(is_in(&a) && a.transport().playing && room_plays(&a));
    b.play();
    a.stop();
    until([&mut a, &mut b], "the room has stopped", |[_, b]| {
        !room_plays(b)
    });
    assert!(b.transport().playing);

    // Coming back does not bring him in. But if he asks for it, he hears what she plays.
    b.stop();
    a.play_from(0);
    until([&mut a, &mut b], "the room plays", |[a, b]| {
        room_plays(b) && a.playhead() > 100.0
    });
    b.open_alternative(ChangeId::MAIN).unwrap();
    until([&mut a, &mut b], "he sees that she plays", |[_, b]| {
        person(b, "Anna").is_playing
    });
    assert!(!is_in(&b) && !b.transport().playing);
    b.follow(true);
    until([&mut a, &mut b], "he plays with her", |[a, b]| {
        let apart = (a.playhead() - b.playhead()).abs();
        b.transport().playing && apart < TICKS_PER_QUARTER as f64 / 10.0
    });
    assert_eq!(b.follow_state().leader, Some(a.editor().me()));
}

#[test]
fn nobody_is_brought_together_while_in_slow() {
    let (mut a, mut b, slow) = with_slow();
    b.open_alternative(slow).unwrap();
    until([&mut a, &mut b], "Anna knows where he is", |[a, _]| {
        person(a, "Ben").alternative == Some(slow)
    });
    b.follow(true);
    assert!(!is_in(&b), "the room plays only Main");
    a.follow(true);
    a.play_from(0);
    until([&mut a, &mut b], "he sees that she plays", |[_, b]| {
        room_plays(b) && person(b, "Anna").is_following && person(b, "Anna").is_playing
    });
    assert!(!is_in(&b) && !b.transport().playing);
    b.open_alternative(ChangeId::MAIN).unwrap();
    b.tick();
    assert!(!is_in(&b) && !b.transport().playing);
}

/// He has recorded while they were together, and still listens to it alone when he goes.
#[test]
fn whoever_goes_elsewhere_does_not_come_back_after_a_recording() {
    let (mut a, mut b, slow) = with_slow();
    b.play_from(0);
    a.follow(true);
    until([&mut a, &mut b], "she waits in the room", |[_, b]| {
        person(b, "Anna").is_following
    });
    b.sharing.room.after_recording = AfterRecording::ComesBack;
    b.tick();
    assert!(b.follow_state().comes_back);
    b.open_alternative(slow).unwrap();
    b.stop();
    b.tick();
    assert!(!is_in(&b) && !b.follow_state().comes_back);
}

/// Moss does not tell the room about a tempo that somebody else has set, because they do it.
#[test]
fn the_tempo_of_slow_is_not_that_of_the_room() {
    let (mut a, mut b, slow) = with_slow();
    for rig in [&mut a, &mut b] {
        rig.open_alternative(slow).unwrap();
    }
    let tempo = |rig: &mut Rig| {
        let bpm = Bpm::new(90.0).unwrap();
        rig.edit(|e| e.set_bpm(bpm)).unwrap();
    };
    tempo(&mut a);
    until([&mut a, &mut b], "Ben has it, too", |[_, b]| {
        b.project().bpm().get() == 90.0
    });
    for rig in [&mut a, &mut b] {
        rig.open_alternative(ChangeId::MAIN).unwrap();
    }
    play_together(&mut a, &mut b);
    // Now he gives Main the same tempo.
    let before = b.sharing.room.command;
    tempo(&mut b);
    b.tick();
    let ben = b.editor().me();
    until([&mut a, &mut b], "the room has a new command", |[_, b]| {
        b.sharing.room.command != before
    });
    let command = b.sharing.room.command.unwrap();
    assert_eq!((b.follow_state().leader, command.bpm), (Some(ben), 90.0));
}

#[test]
fn a_step_that_is_too_large_has_its_own_name_in_slow() {
    let (_a, mut b, slow) = with_slow();
    b.open_alternative(slow).unwrap();
    let name = "x".repeat(moss_sharing::MAX_CHANGE + 1);
    (b.edit(|e| e.add_track(TrackKind::Audio, &name, None))).unwrap();
    b.tick();
    let label = b.history().last().unwrap().label.clone();
    let notices = b.notices();
    let expected = format!("“{label}” is too large to be shared");
    assert!(
        notices.iter().any(|it| it.starts_with(&expected)),
        "{notices:?}"
    );
}

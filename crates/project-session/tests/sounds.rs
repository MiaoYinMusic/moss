//! Part A as the window sees it: plugins in slots, files, renders, the bounce and
//! the import. Without sound, windows or real plugins.

mod support;

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::Poll;
use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, MAX_EVENTS, NoteEvent, NoteKind, Transport};
use moss_media_files::{Sound, write_wav};
use moss_project_model::{
    Bpm, ChangeId, ClipId, FileHash, Loop, NewNote, Plugin, SlotId, SourceId, TICKS_PER_QUARTER,
    TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    AudioConfig, BounceRange, BounceSource, ExportOptions, FileFormat, FileKind, FileRate,
    FileState, FilesPerBounce, Format, InPlaceOptions, JobKind, KeyPress, LoadedPlugin, NamedRange,
    NamedRanges, PluginHost, RegionSound, RenderOptions, Reply, SAMPLE_RATE, Session, SlotStatus,
};
use support::{FakePlugin, FakePlugins, Rig, Saving, difference, effect, instrument, peak};

const BEAT: i64 = TICKS_PER_QUARTER;
const BAR: i64 = 4 * BEAT;

/// Longer than it takes until a change of the settings is in the project.
const REST: Duration = Duration::from_millis(1_800);

fn note(start: i64, length: i64, key: u8) -> NewNote {
    NewNote {
        hold: Default::default(),
        start,
        length,
        key,
        velocity: 100,
    }
}

/// A region of one bar at `start`, with a quarter note on the first beat.
fn add_region(rig: &mut Rig, track: TrackId, start: i64, key: u8) -> (ClipId, SourceId) {
    let clip = rig.edit(|editor| editor.add_midi_clip(track, start, BAR, ""));
    let clip = clip.unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    rig.edit(|editor| editor.add_notes(source, &[note(0, BEAT, key)]))
        .unwrap();
    (clip, source)
}

/// It runs, and the project knows how it has started.
fn is_ready(session: &Session, slot: SlotId) -> bool {
    session.slot_state(slot).status == SlotStatus::Ready && state(session, slot).is_some()
}

/// An instrument track with a region in the first bar, ready to play.
fn song(rig: &mut Rig) -> (TrackId, SlotId, ClipId) {
    let (track, slot) = rig.add_instrument("Keys");
    let (clip, _) = add_region(rig, track, 0, 69);
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    (track, slot, clip)
}

#[test]
fn late_blocks_add_up_by_track_and_outlast_the_plugins() {
    let mut rig = Rig::new("Anna");
    let (keys, _, _) = song(&mut rig);
    let organ = rig.plugin();
    let gain = rig.insert_plugin(keys, effect(), None).unwrap();
    rig.until("the effect is ready", |session| is_ready(session, gain));
    let effect = rig.plugin();
    rig.plugins.timing.set(moss_plugin_host::Timing {
        silent: 40,
        ..Default::default()
    });
    let (bass, slot) = rig.add_instrument("Bass");
    add_region(&mut rig, bass, 0, 45);
    rig.until("the bass is ready", |session| is_ready(session, slot));
    let bass_plugin = rig.plugin();
    assert_eq!(rig.plugin_dropouts(), (0, None));

    rig.play_from(0);
    organ.miss_blocks(2);
    bass_plugin.miss_blocks(3);
    rig.play_for(Duration::from_millis(50));
    assert_eq!(rig.plugin_dropouts(), (5, Some(bass)));

    effect.miss_blocks(2);
    rig.play_for(Duration::from_millis(50));
    assert_eq!(rig.plugin_dropouts(), (7, Some(keys)));

    rig.remove_plugin(gain).unwrap();
    rig.tick();
    // The engine still has the effect for its bypass fade.
    effect.miss_blocks(1);
    rig.advance(Duration::from_millis(10));
    assert_eq!(effect.missed_blocks(), 3);
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (8, Some(keys)));

    rig.stop();
    let alternative = rig.new_alternative("Alternate").unwrap();
    assert_eq!(rig.plugin_dropouts(), (8, Some(keys)));
    rig.edit(|editor| editor.delete_tracks(&[keys])).unwrap();
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (8, Some(bass)));
    rig.undo(UndoScope::Edits).unwrap();
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (8, Some(keys)));
    rig.redo(UndoScope::Edits).unwrap();
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (8, Some(bass)));
    rig.edit(|editor| editor.delete_tracks(&[bass])).unwrap();
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (8, None));
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(rig.plugin_dropouts(), (8, Some(keys)));
    rig.open_alternative(alternative).unwrap();
    assert_eq!(rig.plugin_dropouts(), (8, None));
    rig.close();
    rig.open();
    assert_eq!(rig.plugin_dropouts(), (0, None));
}

#[test]
fn a_moved_plugin_counts_late_blocks_on_the_track_that_played_them() {
    let mut rig = Rig::new("Anna");
    let (keys, _, _) = song(&mut rig);
    let (bass, instrument) = rig.add_instrument("Bass");
    add_region(&mut rig, bass, 0, 45);
    rig.until("the bass is ready", |session| is_ready(session, instrument));
    let gain = rig.insert_plugin(keys, effect(), None).unwrap();
    rig.until("the effect is ready", |session| is_ready(session, gain));
    let effect = rig.plugin();
    rig.play_from(0);
    rig.play_for(Duration::from_millis(50));

    rig.move_plugin(gain, bass, 0).unwrap();
    rig.tick();
    effect.miss_blocks(1);
    rig.advance(Duration::from_millis(10));
    assert_eq!(effect.missed_blocks(), 1);
    rig.tick();
    assert_eq!(rig.plugin_dropouts(), (1, Some(keys)));

    effect.miss_blocks(2);
    rig.until("the effect plays on the bass", |session| {
        session.plugin_dropouts().0 == 3
    });
    assert_eq!(rig.plugin_dropouts(), (3, Some(bass)));
}

/// Plays the first second from the start, and stops again.
fn listen(rig: &mut Rig) -> Vec<f32> {
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(1_050));
    // It comes in whole blocks.
    heard.truncate(2 * 48_000);
    rig.stop();
    // Nothing sounds on into the next time.
    rig.play_for(Duration::from_secs(1));
    heard
}

fn state(session: &Session, slot: SlotId) -> Option<FileHash> {
    session.project().slot(slot)?.state
}

/// Lets real time pass, for what does not depend on how much music is played.
fn rest(rig: &mut Rig, time: Duration) {
    let start = Instant::now();
    rig.until("a rest", |_| start.elapsed() > time);
}

/// Time for something that must not happen.
const MOMENT: Duration = Duration::from_millis(60);

/// A moment for the engine, in which an effect fades out and leaves it. The session and
/// the engine answer each other several times, so what counts is the number of steps.
fn fade(rig: &mut Rig) {
    for _ in 0..20 {
        rig.tick();
        rig.let_pass(MOMENT / 20);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Until the settings of the plugin are in the project.
fn until_saved(rig: &mut Rig, slot: SlotId) {
    let old = state(rig, slot);
    rig.until("the settings are saved", |session| {
        state(session, slot) != old
    });
}

fn bounce(rig: &mut Rig, name: &str, format: Format) -> Vec<f32> {
    let path = rig.folder().join(name);
    rig.bounce(&path, BounceRange::Song, format).unwrap();
    rig.until("the bounce is done", |session| !has_job(session));
    read(&path)
}

fn has_job(session: &Session) -> bool {
    !session.jobs().is_empty()
}

fn read(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
    sound.samples.to_vec()
}

#[test]
fn a_range_that_starts_in_a_hold_or_soon_after_it_has_the_held_sound() {
    use moss_project_model::Automated;
    use moss_project_session::{Effect, Instrument};

    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    rig.insert_instrument(track, Instrument::Synth).unwrap();
    let reverb = rig.insert_effect(track, Effect::Reverb, None).unwrap();
    rig.turn_knobs(reverb, &[(2, Some(1.)), (10, Some(0.)), (11, Some(100.))])
        .unwrap();
    add_region(&mut rig, track, 0, 69);
    // Keep the song going past the range without giving the Reverb another note.
    rig.edit(|e| e.add_midi_clip(track, 22 * BAR, BAR, ""))
        .unwrap();
    let freeze = Automated::Knob(reverb, 20);
    let start = 20 * BAR;
    // The bounce listens to 15 bars before the range. The hold begins before them or in them.
    for (decay, on, off) in [
        (1., BEAT, start + BAR),
        (1., BEAT, start - BEAT / 2),
        (20., 6 * BAR, start - BEAT / 2),
    ] {
        rig.turn_knobs(reverb, &[(2, Some(decay))]).unwrap();
        let hold = [(0, 0.), (on - 1, 0.), (on, 1.), (off - 1, 1.), (off, 0.)];
        rig.edit(|e| {
            e.delete_automation(&[freeze])?;
            e.add_points(freeze, &hold)
        })
        .unwrap();
        let whole = bounce(&mut rig, "Song.wav", Format::Float32);
        let path = rig.folder().join("Range.wav");
        let range = BounceRange::Ticks(start, start + 2 * BEAT);
        rig.bounce(&path, range, Format::Float32).unwrap();
        rig.until("the bounce is done", |s| !has_job(s));
        let part = read(&path);
        let second = 2 * SAMPLE_RATE as usize;
        let expected = &whole[40 * second..41 * second];
        let loud = peak(expected);
        assert!(loud > 0.001, "{loud}");
        let most = difference(expected, &part[..second]);
        assert!(most < 0.01 * loud, "{on} to {off}: {most} of {loud}");
    }
}

/// A sine of `seconds` in a file.
fn write_tone(rig: &Rig, name: &str, seconds: f64) -> PathBuf {
    let path = rig.folder().join(name);
    let frames = (seconds * SAMPLE_RATE) as usize;
    let samples: Vec<_> = (0..frames)
        .flat_map(|frame| [0.5 * (frame as f32 * 0.05).sin(); 2])
        .collect();
    write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    path
}

fn tone_start() -> Vec<f32> {
    (0..4_800)
        .flat_map(|frame| [0.5 * (frame as f32 * 0.05).sin(); 2])
        .collect()
}

// ---- plugins ------------------------------------------------------------------

#[test]
fn an_instrument_is_heard_once_it_is_ready() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Keys");
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Loading);
    add_region(&mut rig, track, 0, 69);
    rig.until("it is ready", |session| is_ready(session, slot));
    let told = rig.changes.iter().any(|c| c.slots.contains(&slot));
    assert!(told, "the window has to draw the slot again");
    assert!(peak(&listen(&mut rig)) > 0.05);

    rig.edit(|editor| editor.remove_slot(slot)).unwrap();
    fade(&mut rig);
    assert_eq!(peak(&listen(&mut rig)), 0.0);
    assert!(rig.plugins.running().is_empty());
}

#[test]
fn settings_are_saved_after_a_rest_and_come_back() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let before = listen(&mut rig);
    rig.plugin().turn_knob(200);
    until_saved(&mut rig, slot);
    let after = listen(&mut rig);
    assert!(difference(&before, &after) > 0.01);
    let changes = rig.history().len();

    rig.open();
    rig.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(rig.plugin().knob(), 200);
    assert_eq!(difference(&listen(&mut rig), &after), 0.0);
    rig.play_for(Duration::from_millis(50));
    rest(&mut rig, REST);
    assert_eq!(rig.history().len(), changes, "nobody has changed anything");
}

#[test]
fn a_change_that_changes_nothing_is_no_edit() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let changes = rig.history().len();
    let started = state(&rig, slot);
    // As plugins do that report something after loading.
    let plugin = rig.plugin();
    plugin.turn_knob(plugin.knob());
    rest(&mut rig, REST);
    assert_eq!(state(&rig, slot), started);
    assert_eq!(rig.history().len(), changes);
}

#[test]
fn undo_also_turns_the_knob_back() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let started = state(&rig, slot);
    rig.plugin().turn_knob(50);
    until_saved(&mut rig, slot);
    let fifty = state(&rig, slot);
    rig.plugin().turn_knob(100);
    until_saved(&mut rig, slot);

    rig.undo(UndoScope::Everything).unwrap();
    rig.until("the knob is back", |_| true);
    let plugin = rig.plugin();
    rig.until("the knob is back", |_| plugin.knob() == 50);
    rest(&mut rig, REST);
    assert_eq!(
        state(&rig, slot),
        fifty,
        "the undo itself is no new setting"
    );

    // Before the first change, the plugin was as it starts.
    drop(plugin);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), started);
    rig.until("it is as it starts", |session| is_ready(session, slot));
    let plugin = rig.plugin();
    rig.until("it is as it starts", |_| plugin.knob() == 0);
    drop(plugin);
    assert_eq!(rig.plugins.running().len(), 1);
    rig.redo(UndoScope::Everything).unwrap();
    let plugin = rig.plugin();
    rig.until("the knob is turned again", |_| plugin.knob() == 50);
}

/// As Repro-5, whose oscillators and knobs are never the same at the start.
#[test]
fn a_plugin_that_starts_at_random_is_stored_as_it_has_started() {
    let mut rig = Rig::new("Anna");
    rig.plugins.starts_at_random.set(true);
    let (track, slot) = rig.add_instrument("Keys");
    add_region(&mut rig, track, 0, 69);
    let changes = rig.history().len();
    // These come before anybody knows how it has started.
    let copy = rig.edit(|e| e.duplicate_track(track, |_| true)).unwrap();
    let copied = rig.project().instrument(copy).unwrap().id;
    let first = bounce(&mut rig, "First.wav", Format::Float32);
    let started = state(&rig, slot);
    assert!(started.is_some());
    assert_eq!(state(&rig, copied), started);
    let labels: Vec<_> = rig.history().into_iter().map(|h| h.label).collect();
    assert_eq!(labels.len(), changes + 1, "{labels:?}");
    rig.until("both play it", |session| {
        is_ready(session, slot) && is_ready(session, copied)
    });
    let [one, two] = &rig.plugins.running()[..] else {
        panic!("two plugins");
    };
    assert_eq!(one.knob(), two.knob());
    let second = bounce(&mut rig, "Second.wav", Format::Float32);
    assert_eq!(difference(&first, &second), 0.0);
    assert!(difference(&listen(&mut rig), &first[..2 * 48_000]) < 1e-5);

    // The first change by hand can be taken back to the same sound.
    one.turn_knob(one.knob() ^ 128);
    until_saved(&mut rig, slot);
    let third = bounce(&mut rig, "Third.wav", Format::Float32);
    assert!(difference(&first, &third) > 0.01);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), started);
    let fourth = bounce(&mut rig, "Fourth.wav", Format::Float32);
    assert_eq!(difference(&first, &fourth), 0.0);

    // One that takes its place starts in its own way.
    let new = rig.insert_plugin(track, instrument(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, new));
    assert_ne!(state(&rig, new), started);
    rig.open();
    let again = rig.history().len();
    rest(&mut rig, REST);
    assert_eq!(rig.history().len(), again);
}

#[test]
fn a_bounce_waits_for_a_plugin_that_is_still_starting() {
    let mut rig = Rig::new("Anna");
    rig.plugins.starts_at_random.set(true);
    rig.plugins.is_slow.set(true);
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let track = track.unwrap();
    let slot = rig.insert_plugin(track, instrument(), None).unwrap();
    add_region(&mut rig, track, 0, 69);
    let path = rig.folder().join("First.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rest(&mut rig, MOMENT);
    assert!(has_job(&rig) && state(&rig, slot).is_none());
    rig.plugins.is_slow.set(false);
    rig.until("the bounce is done", |session| !has_job(session));
    let second = bounce(&mut rig, "Second.wav", Format::Float32);
    assert!(peak(&second) > 0.01);
    assert_eq!(difference(&read(&path), &second), 0.0);
}

#[test]
fn a_plugin_that_was_taken_back_at_once_leaves_nothing() {
    let mut rig = Rig::new("Anna");
    rig.plugins.starts_at_random.set(true);
    let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None));
    let slot = rig
        .insert_plugin(track.unwrap(), instrument(), None)
        .unwrap();
    rig.tick();
    rig.undo(UndoScope::Everything).unwrap();
    let changes = rig.history().len();
    let plugins = rig.plugins.clone();
    rest(&mut rig, MOMENT);
    rig.until("it is closed", |_| plugins.running().is_empty());
    assert_eq!(state(&rig, slot), None);
    assert_eq!(rig.history().len(), changes);
    rig.redo(UndoScope::Everything).unwrap();
    rig.until("it has started", |session| is_ready(session, slot));
    assert_eq!(rig.editor().redo_label(UndoScope::Everything), None);
}

#[test]
fn closing_keeps_the_last_turn_of_a_knob() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    rig.plugin().turn_knob(7);
    rig.open();
    assert!(state(&rig, slot).is_some());
    rig.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(rig.plugin().knob(), 7);
}

#[test]
fn closing_keeps_an_edit_that_the_open_plugin_did_not_report() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let original = state(&rig, slot);
    rig.open_plugin_window(slot).unwrap();
    rig.until("the window is open", |session| {
        session.slot_state(slot).window_is_open
    });
    rig.plugin().turn_silently(7);
    rig.close();

    rig.open();
    rig.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(rig.plugin().knob(), 7);
    let saved = state(&rig, slot);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), original);
    rig.redo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), saved);
}

#[test]
fn closing_after_undo_does_not_save_the_previous_plugin_state() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let original = state(&rig, slot);
    rig.open_plugin_window(slot).unwrap();
    rig.until("the window is open", |session| {
        session.slot_state(slot).window_is_open
    });
    rig.plugin().turn_knob(5);
    rig.until("the knob is saved", |session| {
        state(session, slot) != original
    });
    rig.plugin().turn_silently(9);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), original);
    assert_eq!(
        rig.plugin().knob(),
        9,
        "the plug-in has yet to restore Undo"
    );
    rig.close();

    rig.open();
    assert_eq!(state(&rig, slot), original);
}

#[test]
fn a_silent_plugin_edit_stays_in_the_alternative_where_it_was_made() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let original = state(&rig, slot);
    let slow = rig.new_alternative("Slow").unwrap();
    rig.open_plugin_window(slot).unwrap();
    rig.until("the window is open", |session| {
        session.slot_state(slot).window_is_open
    });
    rig.plugin().turn_silently(7);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    rig.close();

    rig.open();
    assert_eq!(state(&rig, slot), original);
    rig.open_alternative(slow).unwrap();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    assert_eq!(rig.plugin().knob(), 7);
}

#[test]
fn closing_names_an_open_plugin_whose_silent_edit_cannot_be_saved() {
    for saving in [Saving::Refused, Saving::NoAnswer] {
        let mut rig = Rig::new("Anna");
        let (_, slot, _) = song(&mut rig);
        rig.open_plugin_window(slot).unwrap();
        rig.until("the window is open", |session| {
            session.slot_state(slot).window_is_open
        });
        let plugin = rig.plugin();
        plugin.turn_silently(7);
        plugin.saving.set(saving);
        let told = rig.try_to_close().unwrap().unwrap();
        assert!(told.contains("last settings of “Fake Organ” on “Keys”"));
    }
}

#[test]
fn closing_names_a_plugin_that_does_not_give_its_settings() {
    let mut rig = Rig::new("Anna");
    let (track, organ, _) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("both are ready", |session| {
        is_ready(session, organ) && is_ready(session, gain)
    });
    for plugin in rig.plugins.running() {
        plugin.keeps_settings.set(true);
        plugin.turn_knob(99);
    }
    let name = rig.project().name().to_owned();
    let told = rig.try_to_close().unwrap().unwrap();
    assert_eq!(
        told,
        format!(
            "Moss did not get the last settings of “Fake Organ” on “Keys”. Moss did not get the \
             last settings of “Fake Gain” on “Keys”. Open “{name}” again and check the sound."
        )
    );
}

fn turn_without_saving(plugin: &FakePlugin) {
    plugin.saving.set(Saving::Refused);
    plugin.turn_knob(plugin.knob() ^ 128);
}

#[test]
fn closing_the_same_song_names_a_plugin_only_once() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    let moved = rig.folder().join("Moved.moss");
    std::fs::rename(rig.song(), &moved).unwrap();
    rig.open_song(&moved);
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    rig.plugin().keeps_settings.set(true);
    rig.plugin().turn_knob(99);
    assert_eq!(rig.try_to_close().unwrap(), None);

    rig.restart();
    rig.open_song(&moved);
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));
}

#[test]
fn closing_names_a_plugin_again_after_it_saves() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    let started = state(&rig, slot);
    let plugin = rig.plugin();
    let initial_knob = plugin.knob();
    plugin.turn_knob(initial_knob ^ 128);
    until_saved(&mut rig, slot);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig, slot), started);
    rig.until("the instrument has its old settings", |session| {
        is_ready(session, slot) && plugin.knob() == initial_knob
    });
    drop(plugin);
    rig.close();

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert_eq!(rig.try_to_close().unwrap(), None);
}

#[test]
fn closing_does_not_name_a_plugin_again_after_the_log_refuses_its_settings() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    let started = state(&rig, slot);
    rig.edit(|editor| {
        editor.folder_mut().unwrap().break_log();
        Ok(())
    })
    .unwrap();
    rig.plugin().turn_knob(7);
    support::wait_for_message([&mut rig], "the log has refused the settings", |[rig]| {
        rig.notices()
            .iter()
            .any(|text| text.contains("The change could not be saved and was not made"))
    });
    assert_eq!(state(&rig, slot), started);

    turn_without_saving(&rig.plugin());
    rig.edit(|editor| {
        editor.folder_mut().unwrap().mend_log();
        Ok(())
    })
    .unwrap();
    assert_eq!(rig.try_to_close().unwrap(), None);
}

#[test]
fn closing_names_a_plugin_again_after_it_saves_its_first_settings() {
    let mut rig = Rig::new("Anna");
    rig.plugins.saving.set(Saving::Refused);
    let (_, slot) = rig.add_instrument("Keys");
    rig.until("the instrument is ready", |session| {
        session.slot_state(slot).status == SlotStatus::Ready
    });
    assert_eq!(state(&rig, slot), None);
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.plugins.saving.set(Saving::Works);
    rig.open();
    rig.until("the instrument is ready", |session| {
        session.slot_state(slot).status == SlotStatus::Ready
    });
    rig.prepare_parameter_edit(slot).unwrap();
    rig.until("the first settings are in the song", |session| {
        is_ready(session, slot)
    });
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert_eq!(rig.try_to_close().unwrap(), None);
}

#[test]
fn closing_names_only_the_new_loss_on_the_same_track() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let first = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("the effect is ready", |session| is_ready(session, first));
    turn_without_saving(&rig.plugin());
    let told = rig.try_to_close().unwrap().unwrap();

    rig.open();
    rig.until("the first effect is ready", |session| {
        is_ready(session, first)
    });
    let second = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("the second effect is ready", |session| {
        is_ready(session, second)
    });
    for plugin in rig.plugins.running() {
        turn_without_saving(&plugin);
    }
    assert_eq!(rig.try_to_close().unwrap().as_deref(), Some(told.as_str()));
}

#[test]
fn closing_names_a_loss_in_a_copy_of_the_song() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open_song(&copy);
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    rig.plugin().turn_knob(7);
    until_saved(&mut rig, slot);
    rig.close();

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert_eq!(rig.try_to_close().unwrap(), None);
}

#[test]
fn closing_names_a_loss_in_another_alternative() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    let other = rig.new_alternative("Alternate").unwrap();
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.open_alternative(other).unwrap();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.open_alternative(ChangeId::MAIN).unwrap();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert_eq!(rig.try_to_close().unwrap(), None);
}

#[test]
fn dropping_a_session_leaves_its_first_close_warning() {
    let mut rig = Rig::new("Anna");
    let (_, slot, _) = song(&mut rig);
    rig.close();

    let (mut session, _) = Session::open(&rig.song(), rig.setup()).unwrap();
    for () in support::attempts() {
        session.tick();
        if is_ready(&session, slot) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(is_ready(&session, slot));
    turn_without_saving(&rig.plugin());
    drop(session);

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert!(rig.try_to_close().unwrap().unwrap().contains("Fake Organ"));

    rig.open();
    rig.until("the instrument is ready", |session| is_ready(session, slot));
    turn_without_saving(&rig.plugin());
    assert_eq!(rig.try_to_close().unwrap(), None);
}

/// Nobody can open it again.
#[test]
fn closing_a_song_that_is_on_no_disk_names_no_plugin() {
    let rig = Rig::without_project("Anna");
    let editor = moss_project_model::Editor::in_memory(rig.profile.me().clone());
    let mut session = Session::with_editor(editor, rig.setup()).unwrap();
    let track = session.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let gain = session.insert_plugin(track.unwrap(), effect(), None);
    let gain = gain.unwrap();
    for () in support::attempts() {
        if is_ready(&session, gain) {
            break;
        }
        session.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(is_ready(&session, gain));
    let plugin = rig.plugin();
    plugin.keeps_settings.set(true);
    plugin.turn_knob(99);
    assert_eq!(session.close().unwrap(), None);
}

#[test]
fn closing_names_no_plugin_that_owes_nothing() {
    let mut rig = Rig::new("Anna");
    let (track, organ, _) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("both are ready", |session| {
        is_ready(session, organ) && is_ready(session, gain)
    });
    let running = rig.plugins.running();
    // One is quick, one has crashed, and one is still loading.
    running[0].turn_knob(99);
    running[1].turn_knob(99);
    running[1].crash();
    rig.until("the crash is noticed", |session| !is_ready(session, gain));
    drop(running);
    rig.plugins.is_slow.set(true);
    rig.add_instrument("Bass");
    rig.tick();
    rig.close();
}

#[test]
fn a_crashed_instrument_comes_back_with_its_settings() {
    let mut rig = Rig::new("Anna");
    let (track, slot, _) = song(&mut rig);
    let (_, other) = rig.add_instrument("Bass");
    rig.until("both are ready", |session| {
        is_ready(session, slot) && is_ready(session, other)
    });
    let plugin = rig.plugins.running().remove(0);
    plugin.turn_knob(120);
    until_saved(&mut rig, slot);
    let sound = listen(&mut rig);
    plugin.miss_blocks(1);
    rig.play_from(0);
    rig.advance(Duration::from_millis(10));
    plugin.crash();
    rig.until("the crash is noticed", |session| {
        matches!(session.slot_state(slot).status, SlotStatus::Crashed(_))
    });
    let notices = rig.notices();
    assert!(notices[0].contains("Fake Organ"), "{notices:?}");
    assert!(is_ready(&rig, other), "the others do not notice");
    assert_eq!(peak(&listen(&mut rig)), 0.0);
    assert_eq!(rig.plugin_dropouts(), (1, Some(track)));

    drop(plugin);
    rig.restart_plugin(slot).unwrap();
    rig.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(difference(&listen(&mut rig), &sound), 0.0);
    assert_eq!(rig.plugins.running().len(), 2);
    rig.plugin().miss_blocks(1);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(50));
    assert_eq!(rig.plugin_dropouts(), (2, Some(track)));
}

#[test]
fn a_crashed_effect_does_not_silence_the_track() {
    let mut rig = Rig::new("Anna");
    let (track, ..) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, gain));
    rig.plugin().crash();
    rig.until("the crash is noticed", |session| !is_ready(session, gain));
    rig.play_for(Duration::from_millis(100));
    assert!(peak(&listen(&mut rig)) > 0.05);
}

#[test]
fn a_plugin_that_does_not_start_says_why_and_can_be_tried_again() {
    let mut rig = Rig::new("Anna");
    rig.plugins.is_broken.set(true);
    let (track, slot) = rig.add_instrument("Keys");
    add_region(&mut rig, track, 0, 69);
    rig.until("it has failed", |session| {
        matches!(session.slot_state(slot).status, SlotStatus::Crashed(_))
    });
    let SlotStatus::Crashed(why) = rig.slot_state(slot).status else {
        unreachable!();
    };
    assert!(why.contains("it is broken"), "{why}");
    assert!(rig.open_plugin_window(slot).is_err());
    rig.plugins.is_broken.set(false);
    rig.restart_plugin(slot).unwrap();
    rig.until("it is ready", |session| is_ready(session, slot));
    assert!(peak(&listen(&mut rig)) > 0.05);
}

#[test]
fn a_plugin_that_is_not_installed_starts_once_it_is_found() {
    let host = Rc::new(StrangeHost::default());
    host.is_hidden.set(true);
    let mut rig = strange_rig(&host);
    let (track, slot) = rig.add_instrument("Keys");
    rig.until("a moment", |_| true);
    assert_eq!(rig.slot_state(slot).status, SlotStatus::NotInstalled);
    let error = rig.open_plugin_window(slot).unwrap_err();
    assert!(error.to_string().contains("not installed"), "{error}");
    assert!(rig.render_track(track).is_err());
    // The search for plugins goes on while projects are open.
    host.is_hidden.set(false);
    rig.until("it is ready", |session| is_ready(session, slot));
}

const LOOKING: &str = "Moss is still looking for “Fake Organ”. Try again in a moment.";

/// macOS can take most of a minute to name its plug-ins, and a scan of many takes longer.
#[test]
fn a_slot_says_that_moss_is_still_looking() {
    for is_found in [true, false] {
        let mut rig = Rig::new("Anna");
        rig.plugins.uninstall(&instrument());
        rig.plugins.is_searching.set(true);
        let (track, slot) = rig.add_instrument("Keys");
        rest(&mut rig, MOMENT);
        assert_eq!(rig.slot_state(slot).status, SlotStatus::Searching);
        assert_eq!(rig.why_not_heard(slot).unwrap(), LOOKING);
        let errors = [rig.open_plugin_window(slot), rig.render_track(track)];
        for error in errors {
            assert_eq!(error.unwrap_err().to_string(), LOOKING);
        }

        rig.changes.clear();
        if is_found {
            rig.plugins.install(&instrument());
        }
        rig.plugins.is_searching.set(false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !rig.tick().slots.contains(&slot) {
            assert!(Instant::now() < deadline, "the window is not told");
            std::thread::sleep(Duration::from_millis(5));
        }
        match is_found {
            true => rig.until("it plays by itself", |session| is_ready(session, slot)),
            false => assert_eq!(rig.slot_state(slot).status, SlotStatus::NotInstalled),
        }
    }
}

/// The plug-in is away, as it is while Moss looks for it.
fn lose(rig: &mut Rig, plugin: &Plugin, slot: SlotId) {
    rig.plugins.uninstall(plugin);
    rig.plugins.is_searching.set(true);
    // Moss looks at the song again.
    let track = rig.project().slot(slot).unwrap().track;
    rig.edit(|editor| editor.rename_track(track, &plugin.name))
        .unwrap();
    rig.until("it is gone", |session| {
        session.slot_state(slot).status == SlotStatus::Searching
    });
}

#[test]
fn a_bounce_refuses_while_moss_is_still_looking() {
    let mut rig = Rig::new("Anna");
    let (track, organ, _) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, gain));
    // Linux cannot read sound files yet, but it can compare them.
    let bounce = |rig: &mut Rig, name: &str| {
        let path = rig.folder().join(name);
        rig.bounce(&path, BounceRange::Song, Format::Float32)
            .unwrap();
        rig.until("the bounce is done", |session| !has_job(session));
        std::fs::read(path).unwrap()
    };
    let whole = bounce(&mut rig, "Whole.wav");

    for (slot, plugin) in [(organ, instrument()), (gain, effect())] {
        lose(&mut rig, &plugin, slot);
        let looking = format!(
            "Moss is still looking for “{}”. Try again in a moment.",
            plugin.name
        );
        let path = rig.folder().join("Refused.wav");
        let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
        let jobs = [job, rig.freeze_track(track)].map(Result::unwrap);
        rig.until("both have ended", |session| !has_job(session));
        for job in jobs {
            let why = rig.take_finished_job(job).unwrap().unwrap_err();
            assert!(why.contains(&looking), "{why}");
        }
        assert!(!path.exists(), "a file without {}", plugin.name);

        rig.plugins.install(&plugin);
        rig.plugins.is_searching.set(false);
        rig.until("it is found", |session| is_ready(session, slot));
        let found = bounce(&mut rig, "Found.wav");
        assert!(found == whole, "it sounds different with {}", plugin.name);
    }

    // Nobody hears a bypassed one.
    for (slot, plugin) in [(gain, effect()), (organ, instrument())] {
        rig.bypass_plugin(slot, true).unwrap();
        lose(&mut rig, &plugin, slot);
        let without = bounce(&mut rig, "Without.wav");
        let is_heard = without.iter().skip(1_000).any(|byte| *byte != 0);
        assert_eq!(is_heard, slot == gain, "without {}", plugin.name);
    }
}

#[test]
fn a_finished_file_is_bounced_while_moss_is_still_looking() {
    let mut rig = Rig::new("Anna");
    let (track, organ, clip) = song(&mut rig);
    rig.render_track(track).unwrap();
    rig.until("the file is there", |session| {
        !has_job(session) && session.project().clip(clip).is_some()
    });
    lose(&mut rig, &instrument(), organ);
    let sound = bounce(&mut rig, "File.wav", Format::Float32);
    assert!(peak(&sound) > 0.01);
}

#[test]
fn a_bypassed_effect_lets_the_sound_pass() {
    let mut rig = Rig::new("Anna");
    let (track, ..) = song(&mut rig);
    let dry = listen(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, gain));
    rig.plugin().turn_knob(255);
    // It fades in.
    rig.play_for(Duration::from_millis(100));
    assert_eq!(peak(&listen(&mut rig)), 0.0);
    rig.bypass_plugin(gain, true).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(difference(&listen(&mut rig), &dry), 0.0);
    rig.bypass_plugin(gain, false).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert_eq!(peak(&listen(&mut rig)), 0.0);
}

#[test]
fn a_deleted_track_plays_again_after_the_undo() {
    let mut rig = Rig::new("Anna");
    let (track, slot, _) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, gain));
    rig.plugin().turn_knob(100);
    until_saved(&mut rig, gain);
    let sound = listen(&mut rig);

    rig.edit(|editor| editor.delete_tracks(&[track])).unwrap();
    let plugins = rig.plugins.clone();
    rig.until("the plugins are closed", |_| plugins.running().is_empty());
    rig.undo(UndoScope::Edits).unwrap();
    rig.until("they are ready", |session| {
        is_ready(session, slot) && is_ready(session, gain)
    });
    rig.play_for(Duration::from_millis(100));
    assert_eq!(difference(&listen(&mut rig), &sound), 0.0);
}

#[test]
fn a_new_instrument_takes_the_place_of_the_old_one() {
    let mut rig = Rig::new("Anna");
    let (track, old, _) = song(&mut rig);
    rig.plugin().turn_knob(99);
    until_saved(&mut rig, old);
    let new = rig.insert_plugin(track, instrument(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, new));
    assert_eq!(rig.plugin().knob(), 0);
    rig.play_for(Duration::from_millis(100));
    assert_eq!(rig.plugins.running().len(), 1);
    assert!(peak(&listen(&mut rig)) > 0.05);
}

#[test]
fn windows_open_and_pass_on_keys() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = rig.add_instrument("Keys");
    // As Logic does: inserting a plugin opens its window, as soon as it can.
    rig.open_plugin_window(slot).unwrap();
    rig.until("the window is open", |session| {
        session.slot_state(slot).window_is_open
    });
    let key = KeyPress {
        key_code: 49,
        characters: " ".into(),
        modifiers: 0,
    };
    rig.plugin().press_key(key.clone());
    assert_eq!(rig.tick().keys, [key]);
    rig.close_plugin_window(slot);
    assert!(rig.tick().slots.contains(&slot));
    assert!(!rig.slot_state(slot).window_is_open);
    rig.open_plugin_window(slot).unwrap();
    rig.tick();
    rig.plugin().close_window();
    assert!(rig.tick().slots.contains(&slot), "closed by the user");
}

// ---- plugins that are not so simple ---------------------------------------------

/// Plugins whose order can be heard, and that take their time.
#[derive(Default)]
struct StrangeHost {
    fakes: FakePlugins,
    is_hidden: Cell<bool>,
    /// New plugins wait until this is false.
    is_stuck: Rc<Cell<bool>>,
    /// Those that render do not keep up.
    is_late: Cell<bool>,
    /// Those that render refuse a block.
    is_unwilling: Cell<bool>,
    /// Those that render give this many frames with values that are no sound.
    unusable: Cell<u64>,
    /// New ones hear no notes, as with Moss 0.2.8.
    is_deaf: Cell<bool>,
    loaded: RefCell<Vec<(String, bool)>>,
}

fn strange_rig(host: &Rc<StrangeHost>) -> Rig {
    Rig::with_plugins("Anna", host.clone())
}

/// `+1` adds a constant, `x2` doubles what comes.
fn arithmetic(id: u8, name: &str) -> Plugin {
    Plugin {
        format: moss_project_model::PluginFormat::Vst3,
        id: String::new(),
        class_id: [id; 16],
        name: name.into(),
        ..effect()
    }
}

struct Arithmetic {
    times: f32,
    plus: f32,
}

impl AudioProcessor for Arithmetic {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        for sample in left.iter_mut().chain(right) {
            *sample = *sample * self.times + self.plus;
        }
    }
}

/// Its level is the key that is down.
#[derive(Default)]
struct Reed(u8);

impl AudioProcessor for Reed {
    fn takes_notes(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.0 = 0;
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let mut notes = notes.iter().peekable();
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            while let Some(note) = notes.next_if(|note| note.offset as usize <= i) {
                match note.kind {
                    NoteKind::On { .. } => self.0 = note.key,
                    NoteKind::Off if note.key == self.0 => self.0 = 0,
                    _ => {}
                }
            }
            let level = f32::from(self.0) / 128.0;
            (*l, *r) = (*l + level, *r + level);
        }
    }
}

/// Sends the notes that it hears an octave higher.
struct Octave(Vec<NoteEvent>);

impl AudioProcessor for Octave {
    fn takes_notes(&self) -> bool {
        true
    }

    fn sends_notes(&self) -> bool {
        true
    }

    fn sent_notes(&self) -> &[NoteEvent] {
        &self.0
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        self.0.clear();
        let higher = |note: &NoteEvent| NoteEvent {
            key: note.key + 12,
            ..*note
        };
        self.0.extend(notes.iter().map(higher));
    }
}

/// Like a fake one, but too slow for a render.
/// With how many blocks were late, how many it has refused, and its unusable frames.
struct Late(Box<dyn LoadedPlugin>, [u64; 3]);

#[rustfmt::skip]
impl LoadedPlugin for Late {
    fn takes_notes(&self) -> bool { self.0.takes_notes() }
    fn sends_notes(&self) -> bool { self.0.sends_notes() }
    fn health(&self) -> moss_project_session::Health { self.0.health() }
    fn changes(&self) -> u32 { self.0.changes() }
    fn save_state(&self) -> Reply<Vec<u8>> { self.0.save_state() }
    fn load_state(&self, state: Vec<u8>) -> Reply<()> { self.0.load_state(state) }
    fn open_editor(&self) -> Reply<()> { self.0.open_editor() }
    fn close_editor(&self) -> Reply<()> { self.0.close_editor() }
    fn is_editor_open(&self) -> bool { self.0.is_editor_open() }
    fn take_keys(&self) -> Vec<KeyPress> { self.0.take_keys() }
    fn take_quit_request(&self) -> bool { self.0.take_quit_request() }
    fn latency(&self) -> u32 { u32::MAX }
    fn timing(&self) -> moss_plugin_host::Timing {
        let [late, refused, unusable] = self.1;
        moss_plugin_host::Timing { late, refused, unusable, ..self.0.timing() }
    }
}

impl PluginHost for StrangeHost {
    fn installed(&self) -> Vec<moss_project_model::Device> {
        self.fakes.installed()
    }

    fn is_installed(&self, plugin: &moss_project_model::Device) -> bool {
        !self.is_hidden.get() && self.fakes.is_installed(plugin)
    }

    fn load(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        (self.loaded.borrow_mut()).push((plugin.name().to_owned(), offline));
        let mut reply = self.fakes.load(plugin, config, offline);
        let is_stuck = self.is_stuck.clone();
        let [late, refused] = [&self.is_late, &self.is_unwilling].map(|it| it.get().into());
        let missing = [late, refused, self.unusable.get()];
        let is_deaf = self.is_deaf.get();
        let name = plugin.name().to_owned();
        Box::pin(poll_fn(move |context| {
            if is_stuck.get() {
                return Poll::Pending;
            }
            let Poll::Ready(result) = reply.as_mut().poll(context) else {
                return Poll::Pending;
            };
            Poll::Ready(result.map(|(plugin, processor)| {
                let plugin = match missing {
                    [0, 0, 0] => plugin,
                    _ => Box::new(Late(plugin, missing)) as Box<dyn LoadedPlugin>,
                };
                let arithmetic = |times, plus| Box::new(Arithmetic { times, plus }) as Box<_>;
                let processor: Box<dyn AudioProcessor> = match &*name {
                    "+1" => arithmetic(1.0, 0.125),
                    "x2" => arithmetic(2.0, 0.0),
                    "x0" => arithmetic(0.0, 0.0),
                    "Reed" if !is_deaf => Box::new(Reed::default()),
                    "Reed" => arithmetic(1.0, 0.0),
                    "Octave" => Box::new(Octave(Vec::with_capacity(MAX_EVENTS))),
                    _ => processor,
                };
                (plugin, processor)
            }))
        }))
    }
}

/// What an audio track without regions gives: the result of the arithmetic.
fn result(rig: &mut Rig) -> f32 {
    fade(rig);
    let heard = rig.play_for(Duration::from_millis(20));
    let last = heard[heard.len() - 1];
    assert!(heard.iter().all(|sample| *sample == last), "it has settled");
    last / 0.125
}

#[test]
fn effects_work_in_their_order_wherever_they_are_put() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let add_track = |rig: &mut Rig| {
        let track = rig.edit(|editor| editor.add_track(TrackKind::Audio, "", None));
        track.unwrap()
    };
    let track = add_track(&mut rig);
    let (plus, times) = (arithmetic(10, "+1"), arithmetic(11, "x2"));
    let add = |rig: &mut Rig, plugin: &Plugin, index| {
        let slot = rig.insert_plugin(track, plugin.clone(), index).unwrap();
        rig.until("it is ready", |session| is_ready(session, slot));
        slot
    };
    let first = add(&mut rig, &plus, None);
    let second = add(&mut rig, &times, None);
    assert_eq!(result(&mut rig), 2.0, "(0 + 1) * 2");
    // Between the two, so that the last one has to make room.
    let third = add(&mut rig, &plus, Some(1));
    assert_eq!(result(&mut rig), 4.0, "(0 + 1 + 1) * 2");
    rig.move_plugin(second, track, 0).unwrap();
    assert_eq!(result(&mut rig), 2.0, "0 * 2 + 1 + 1");
    rig.move_plugin(second, track, 1).unwrap();
    assert_eq!(result(&mut rig), 3.0, "(0 + 1) * 2 + 1");
    rig.remove_plugin(first).unwrap();
    assert_eq!(result(&mut rig), 1.0, "0 * 2 + 1");

    let other = add_track(&mut rig);
    rig.move_plugin(third, other, 0).unwrap();
    rig.move_plugin(second, other, 1).unwrap();
    assert_eq!(result(&mut rig), 2.0, "(0 + 1) * 2 on another track");
    assert_eq!(host.loaded.borrow().len(), 3, "nothing was started again");
}

#[test]
fn an_effect_hears_the_notes_of_its_track_and_of_the_note_effect_before_it() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, _) = song(&mut rig);
    let names = ["x0", "Octave", "Reed"].into_iter().zip(20..);
    let slots: Vec<_> = names
        .map(|(name, id)| {
            let slot = rig.insert_plugin(track, arithmetic(id, name), None);
            slot.unwrap()
        })
        .collect();
    rig.until("they are ready", |session| {
        slots.iter().all(|slot| is_ready(session, *slot))
    });
    fade(&mut rig);
    // The note of the song lasts for half a second.
    let check = |sound: &[f32], key: f32| {
        let (note, rest) = sound.split_at(2 * 24_000);
        assert!(note.iter().all(|sample| *sample == key / 128.0), "{key}");
        assert_eq!(peak(rest), 0.0);
    };
    check(&listen(&mut rig), 69.0 + 12.0);
    let sound = bounce(&mut rig, "Octave.wav", Format::Float32);
    check(&sound, 69.0 + 12.0);
    rig.bypass_plugin(slots[1], true).unwrap();
    fade(&mut rig);
    check(&listen(&mut rig), 69.0);
    let sound = bounce(&mut rig, "Bypassed.wav", Format::Float32);
    check(&sound, 69.0);
    rig.remove_plugin(slots[1]).unwrap();
    fade(&mut rig);
    check(&listen(&mut rig), 69.0);
}

#[test]
fn a_bounce_does_not_take_the_file_of_a_moss_whose_effects_heard_no_notes() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, clip) = song(&mut rig);
    // With a MIDI effect, a bounce would rather take the file.
    rig.insert_midi_effect(track, moss_project_model::MidiEffect::Transposer, None)
        .unwrap();
    host.fakes.note_ports.set([true, false]);
    for (name, id) in [("x0", 20), ("Reed", 21)] {
        let slot = rig.insert_plugin(track, arithmetic(id, name), None);
        let slot = slot.unwrap();
        rig.until("it is ready", |session| is_ready(session, slot));
    }
    fade(&mut rig);
    host.is_deaf.set(true);
    render(&mut rig, track);
    host.is_deaf.set(false);
    rig.until("the file is loaded", |session| {
        session.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    let live = listen(&mut rig);
    assert_eq!(peak(&live), 69.0 / 128.0);
    let file = bounce(&mut rig, "Bounce.wav", Format::Float32);
    assert_eq!(difference(&live, &file[..live.len()]), 0.0);

    // Frozen, no effect runs that could say it. A range that cuts the file off needs them.
    rig.freeze_track(track).unwrap();
    rig.until("it is frozen", |session| !has_job(session));
    let path = rig.folder().join("Part.wav");
    let part = BounceRange::Ticks(0, BEAT);
    rig.bounce(&path, part, Format::Float32).unwrap();
    rig.until("the bounce is done", |session| !has_job(session));
    let file = read(&path);
    assert_eq!(difference(&live[..file.len()], &file), 0.0);
}

/// Whoever draws hears it at once, and the song has it when the hand lets go.
#[test]
fn a_step_is_heard_before_it_is_written() {
    use moss_project_model::{DrawnSteps, MidiEffect, StepLane};
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, _) = song(&mut rig);
    let slot = rig.insert_midi_effect(track, MidiEffect::Arpeggiator, None);
    let slot = slot.unwrap();
    // The last one says which key it hears.
    host.fakes.note_ports.set([true, false]);
    for (name, id) in [("x0", 20), ("Reed", 21)] {
        let slot = rig.insert_plugin(track, arithmetic(id, name), None);
        let slot = slot.unwrap();
        rig.until("it is ready", |session| is_ready(session, slot));
    }
    // Steps of 1/4: one for the note of the song, which lasts for half a second.
    rig.turn_knobs(slot, &[(3001, Some(1.))]).unwrap();
    fade(&mut rig);
    let heard = |rig: &mut Rig| peak(&listen(rig)) * 128.;
    assert_eq!(heard(&mut rig), 69.);
    let octave = DrawnSteps {
        slot,
        lane: StepLane::Pitch,
        values: [(0, 12)].into(),
    };
    let before = rig.history().len();
    for finished in [false, true] {
        rig.draw_midi_steps(octave.clone(), finished).unwrap();
        fade(&mut rig);
        assert_eq!(heard(&mut rig), 81.);
        assert_eq!(rig.midi_fields(slot)[&StepLane::Pitch.id(0)], 12.);
        let knobs = &rig.project().slot(slot).unwrap().knobs;
        assert_eq!(knobs.contains_key(&StepLane::Pitch.id(0)), finished);
        assert_eq!(rig.history().len(), before + usize::from(finished));
    }
    let rest = DrawnSteps {
        lane: StepLane::Kind,
        values: [(0, 1)].into(),
        ..octave
    };
    rig.draw_midi_steps(rest, false).unwrap();
    fade(&mut rig);
    assert_eq!(heard(&mut rig), 0.);
    rig.cancel_midi_steps();
    fade(&mut rig);
    assert_eq!(heard(&mut rig), 81.);
    assert_eq!(rig.history().len(), before + 1);
}

#[test]
fn a_track_has_room_for_eight_effects() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let track = rig.edit(|editor| editor.add_track(TrackKind::Audio, "", None));
    let track = track.unwrap();
    let slots: Vec<_> = (0..9)
        .map(|_| rig.insert_plugin(track, arithmetic(10, "+1"), None))
        .collect::<Result<_, _>>()
        .unwrap();
    rig.until("eight are ready", |session| {
        slots[..8].iter().all(|slot| is_ready(session, *slot))
    });
    let SlotStatus::Crashed(why) = rig.slot_state(slots[8]).status else {
        panic!("the ninth has no room");
    };
    assert!(why.contains('8'), "{why}");
    assert_eq!(result(&mut rig), 8.0);
    rig.remove_plugin(slots[3]).unwrap();
    rig.until("now it has", |session| is_ready(session, slots[8]));
    assert_eq!(result(&mut rig), 8.0);
}

#[test]
fn slow_plugins_load_together_and_nobody_waits() {
    let host = Rc::new(StrangeHost::default());
    host.is_stuck.set(true);
    let mut rig = strange_rig(&host);
    let tracks: Vec<_> = (0..3).map(|_| rig.add_instrument("")).collect();
    let start = Instant::now();
    rig.play();
    rig.play_for(Duration::from_millis(200));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(rig.playhead() > 0.0);
    assert_eq!(host.loaded.borrow().len(), 3, "all at the same time");
    // One that never ends can be removed.
    let (track, slot) = tracks[0];
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Loading);
    rig.remove_plugin(slot).unwrap();
    rig.tick();
    host.is_stuck.set(false);
    rig.until("the others are ready", |session| {
        tracks[1..].iter().all(|(_, slot)| is_ready(session, *slot))
    });
    assert!(rig.project().instrument(track).is_none());
    assert_eq!(host.fakes.running().len(), 2);
}

#[test]
fn a_wrong_latency_does_no_harm() {
    let host = Rc::new(StrangeHost::default());
    host.is_late.set(true);
    let mut rig = strange_rig(&host);
    let (_, slot) = rig.add_instrument("Keys");
    rig.until("it is loaded", |session| {
        session.slot_state(slot).latency > 0
    });
    let latency = rig.slot_state(slot).latency as usize;
    assert_eq!(latency, moss_audio_engine::MAX_LATENCY);
}

// ---- files ----------------------------------------------------------------------

#[test]
fn an_imported_file_is_heard_where_it_was_dropped() {
    let mut rig = Rig::new("Anna");
    // The extension is wrong, as it often is.
    let tone = write_tone(&rig, "Tone.wave", 1.5);
    rig.import_audio(&tone, None, BEAT).unwrap();
    assert!(rig.jobs().iter().any(|job| job.kind == JobKind::Importing));
    rig.until("it is imported", |session| {
        session.project().clips().len() == 1 && !has_job(session)
    });
    let project = rig.project();
    let clip = project.clips().next().unwrap();
    assert_eq!((clip.start, &*clip.name), (BEAT, "Tone"));
    assert_eq!(clip.length, 3 * BEAT);
    assert_eq!(project.track(clip.track).unwrap().name, "Tone");
    let (clip, track) = (clip.id, clip.track);
    let recording = project
        .recording(project.clip(clip).unwrap().source)
        .unwrap()
        .clone();
    assert_eq!(recording.frames, 72_000);
    assert_eq!(rig.file_state(recording.file), FileState::Ready);
    assert_eq!(rig.region_sound(clip), Some(RegionSound::UpToDate));
    let peaks = rig.peaks(recording.file).unwrap();
    assert_eq!(peaks.frames(), 72_000);
    // With the same name on every computer.
    let stored = rig
        .song()
        .join("files")
        .join(format!("{}.wav", recording.file));
    assert!(stored.exists(), "{stored:?}");

    let sound = listen(&mut rig);
    assert_eq!(peak(&sound[..2 * 23_000]), 0.0);
    assert!((peak(&sound[2 * 24_500..]) - 0.5).abs() < 0.01);

    // Once more on the same track, all of it as one step.
    let steps = rig.history().len();
    rig.import_audio(&tone, Some(track), 2 * BAR).unwrap();
    rig.until("it is imported", |session| {
        session.project().clips().len() == 2
    });
    assert_eq!(rig.project().track_count(), 1);
    assert_eq!(rig.history().len(), steps + 1);
}

#[test]
fn several_files_come_in_the_order_in_which_they_were_dropped() {
    let mut rig = Rig::new("Anna");
    let long = write_tone(&rig, "Long.wav", 20.0);
    let short = write_tone(&rig, "Short.wav", 0.1);
    rig.import_audio(&long, None, 0).unwrap();
    rig.import_audio(&short, None, 0).unwrap();
    rig.until("both are there", |session| {
        session.project().track_count() == 2
    });
    let tracks = rig.project().tracks_in_order();
    let names: Vec<_> = tracks.iter().map(|track| &*track.name).collect();
    assert_eq!(names, ["Long", "Short"]);
}

#[test]
fn what_is_under_way_goes_into_the_copy() {
    let mut rig = Rig::new("Anna");
    let (track, slot, _) = song(&mut rig);
    rig.plugin().turn_knob(9);
    let long = write_tone(&rig, "Long.wav", 20.0);
    rig.import_audio(&long, None, 0).unwrap();
    rig.render_track(track).unwrap();
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    rig.until("all is done", |session| {
        session.project().clips().len() == 2 && !has_job(session) && state(session, slot).is_some()
    });
    let project = rig.project();
    let recordings = project
        .clips()
        .filter_map(|clip| project.recording(clip.source));
    let mut files: Vec<_> = recordings.map(|recording| recording.file).collect();
    let versions = project
        .clips()
        .flat_map(|clip| project.versions_of(clip.source));
    files.extend(versions.map(|version| version.file));
    files.extend(state(&rig, slot));
    assert_eq!(files.len(), 3);
    let there: Vec<_> = std::fs::read_dir(copy.join("files"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    for file in files {
        let name = file.to_string();
        assert!(there.iter().any(|other| other.starts_with(&name)), "{name}");
    }
}

#[test]
fn what_cannot_be_imported_says_why() {
    let mut rig = Rig::new("Anna");
    let tone = write_tone(&rig, "Tone.wav", 0.1);
    let (track, _) = rig.add_instrument("Keys");
    let error = rig.import_audio(&tone, Some(track), 0).unwrap_err();
    assert!(error.to_string().contains("audio track"), "{error}");
    let missing = rig.folder().join("Nothing.wav");
    assert!(rig.import_audio(&missing, None, 0).is_err());

    let text = rig.folder().join("Letter.wav");
    std::fs::write(&text, b"Dear Anna, this is no sound at all.").unwrap();
    rig.import_audio(&text, None, 0).unwrap();
    rig.until("it has failed", |session| !has_job(session));
    let notices = rig.notices();
    assert!(notices[0].contains("Letter.wav"), "{notices:?}");
    assert_eq!(rig.project().track_count(), 1);
}

fn stopped_take() -> Rig {
    let mut rig = Rig::new("Test");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let mut input = rig.use_offline_input(1);
    rig.arm_track(track, true);
    rig.play();
    rig.record().unwrap();
    for _ in 0..50 {
        rig.tick();
        let at = rig.host_time();
        let heard = rig.let_pass(support::TICK);
        input.feed(&vec![0.2; heard.len() / 2], at);
    }
    rig.stop();
    input.feed(&[0.2; 480], rig.host_time());
    rig
}

#[test]
fn a_recording_without_a_region_loads_again_after_undo() {
    let mut rig = stopped_take();
    rig.until("the region is there", |s| s.project().clips().len() == 1);
    let clip = rig.project().clips().next().unwrap();
    let file = rig.project().recording(clip.source).unwrap().file;
    let id = clip.id;
    rig.edit(|e| e.delete_clips(&[id])).unwrap();
    rig.open();
    rig.tick();
    assert_eq!(rig.file_state(file), FileState::OnDisk);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.region_sound(id), Some(RegionSound::Loading));
    assert!(rig.unavailable_for_sample(id).unwrap().is_empty());
    rig.until("it is loading", |s| {
        matches!(s.file_state(file), FileState::Loading(_))
    });
    rig.until("it is ready", |s| s.file_state(file) == FileState::Ready);
}

#[test]
fn a_recording_undone_at_once_is_still_here() {
    let mut rig = stopped_take();
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    rig.until("it was undone", |s| {
        s.editor().redo_label(UndoScope::Edits) == Some("Record")
    });
    assert_eq!(rig.project().clips().len(), 0);
    let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.list().unwrap()[0].0);
    // Linux and Windows have it, too, but cannot read it yet.
    assert!(matches!(
        rig.file_state(file),
        FileState::OnDisk | FileState::Ready | FileState::Unsupported(_)
    ));
}

#[test]
fn files_are_there_again_after_opening() {
    let mut rig = Rig::new("Anna");
    let tone = write_tone(&rig, "Tone.wav", 1.0);
    rig.import_audio(&tone, None, 0).unwrap();
    rig.until("it is imported", |session| {
        session.project().clips().len() == 1
    });
    rig.open();
    let clip = rig.project().clips().next().unwrap().clone();
    let file = rig.project().recording(clip.source).unwrap().file;
    assert_eq!(rig.region_sound(clip.id), Some(RegionSound::Loading));
    rig.until("it is loaded", |session| {
        session.file_state(file) == FileState::Ready
    });
    assert!(rig.changes.iter().any(|c| c.files.contains(&file)));
    let sound = listen(&mut rig);
    // Two milliseconds of fade at the cut edge.
    let (heard, tone) = (&sound[200..4_800], &tone_start()[200..4_800]);
    assert!(difference(heard, tone) < 1e-4);

    // A missing file is silent and marked, until it is found.
    rig.close();
    let stored = rig.song().join("files").join(format!("{file}.wav"));
    let hidden = rig.folder().join("hidden.wav");
    std::fs::rename(&stored, &hidden).unwrap();
    rig.open();
    rig.until("it is missed", |session| {
        session.file_state(file) == FileState::Missing
    });
    assert_eq!(peak(&listen(&mut rig)), 0.0);
    assert_eq!(rig.peaks(file), None);
    std::fs::rename(&hidden, &stored).unwrap();
    rig.until("it is found", |session| {
        session.file_state(file) == FileState::Ready
    });

    rig.close();
    std::fs::write(&stored, b"RIFF, or so it says, but then nothing").unwrap();
    rig.open();
    rig.until("it is damaged", |session| {
        session.file_state(file) == FileState::Damaged
    });
    let notices = rig.notices();
    assert!(notices.iter().any(|n| n.contains("Tone")), "{notices:?}");
}

// ---- bounce ---------------------------------------------------------------------

#[test]
fn the_bounce_is_the_same_after_opening_again() {
    let mut rig = Rig::new("Anna");
    let (track, slot, _) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    let tone = write_tone(&rig, "Tone.wav", 1.0);
    rig.import_audio(&tone, None, BAR).unwrap();
    rig.until("all is ready", |session| {
        is_ready(session, gain) && session.project().clips().len() == 2
    });
    let [organ, quieter] = &rig.plugins.running()[..] else {
        panic!("two plugins");
    };
    quieter.turn_knob(100);
    // Right before the bounce: it belongs to it.
    organ.turn_knob(200);
    let first = bounce(&mut rig, "First.wav", Format::Float32);
    assert!(rig.notices().last().unwrap().contains("First.wav"));
    assert!(state(&rig, slot).is_some());
    let seconds = first.len() as f64 / 2.0 / SAMPLE_RATE;
    assert!((3.0..3.2).contains(&seconds), "{seconds}");
    assert!((peak(&first[2 * 96_000..]) - 0.5).abs() < 0.01);

    let heard = listen(&mut rig);
    assert!(difference(&heard[..96_000], &first[..96_000]) < 1e-6);
    rig.open();
    let second = bounce(&mut rig, "Second.wav", Format::Float32);
    assert_eq!(difference(&first, &second), 0.0);
}

/// For the window and for agents, so that both mean the same by “the selected regions”.
#[test]
fn named_ranges_say_where_they_are() {
    use NamedRange::{Cycle, Regions, Song};
    let mut rig = Rig::new("Anna");
    let named = |rig: &Rig, regions: &[ClipId]| {
        let ranges = NamedRanges::of(rig.project(), rig.transport().cycle, regions);
        [Song, Cycle, Regions].map(|name| ranges.get(name))
    };
    assert_eq!(named(&rig, &[]), [None; 3], "an empty song");

    let (track, _) = rig.add_instrument("Keys");
    let (other, _) = rig.add_instrument("Pad");
    let (first, _) = add_region(&mut rig, track, BAR, 60);
    let (second, _) = add_region(&mut rig, track, 3 * BAR, 60);
    let (endless, _) = add_region(&mut rig, other, 2 * BAR, 60);
    rig.edit(|e| {
        e.loop_clips(&[second], Loop::Until(6 * BAR))?;
        e.loop_clips(&[endless], Loop::UntilNext)
    })
    .unwrap();
    let song = Some((0, 6 * BAR));
    assert_eq!(named(&rig, &[]), [song, None, None], "nothing is selected");
    assert_eq!(named(&rig, &[first])[2], Some((BAR, 2 * BAR)));
    let whole = Some((BAR, 6 * BAR));
    assert_eq!(named(&rig, &[second, first])[2], whole, "with its loop");
    assert_eq!(named(&rig, &[endless])[2], Some((2 * BAR, 6 * BAR)));

    // Off, and behind the song.
    rig.set_cycle(Some((8 * BAR, 9 * BAR)), false);
    assert_eq!(named(&rig, &[])[1], Some((8 * BAR, 9 * BAR)));

    // It is still a part of the song.
    let muted = add_region(&mut rig, other, 7 * BAR, 60).0;
    rig.edit(|e| e.mute_clips(&[muted], true)).unwrap();
    let ranges = named(&rig, &[first, muted]);
    assert_eq!(ranges[0], Some((0, 8 * BAR)));
    assert_eq!(ranges[2], Some((BAR, 8 * BAR)));

    rig.edit(|e| e.delete_clips(&[first])).unwrap();
    assert_eq!(named(&rig, &[first, muted])[2], Some((7 * BAR, 8 * BAR)));
    assert_eq!(named(&rig, &[first])[2], None, "it is gone");
}

#[test]
fn a_bounce_can_be_shorter_and_can_be_stopped() {
    let mut rig = Rig::new("Anna");
    song(&mut rig);
    let path = rig.folder().join("Part.wav");
    let error = rig.bounce(&path, BounceRange::Cycle, Format::Pcm24);
    assert!(error.unwrap_err().to_string().contains("cycle"));
    rig.set_cycle(Some((0, BEAT)), true);
    rig.bounce(&path, BounceRange::Cycle, Format::Pcm24)
        .unwrap();
    assert!(
        rig.bounce(&path, BounceRange::Cycle, Format::Pcm24)
            .is_err(),
        "one at a time"
    );
    let jobs = rig.jobs();
    assert_eq!(
        (jobs[0].kind, &*jobs[0].name),
        (JobKind::Bouncing, "Part.wav")
    );
    rig.until("it is done", |session| !has_job(session));
    let frames = read(&path).len() / 2;
    assert!((24_000..30_000).contains(&frames), "{frames}");

    let long = rig.folder().join("Long.wav");
    let range = BounceRange::Ticks(0, 4_000 * BAR);
    rig.bounce(&long, range, Format::Pcm24).unwrap();
    rig.until("it has begun", |session| {
        session.jobs()[0].fraction.is_some_and(|share| share > 0.0)
    });
    rig.cancel_bounce();
    rig.until("it has stopped", |session| !has_job(session));
    assert!(!long.exists());
    let nowhere = rig.folder().join("no/such/folder/Song.wav");
    assert!(
        rig.bounce(&nowhere, BounceRange::Song, Format::Pcm24)
            .is_err()
    );
}

#[test]
fn a_bounce_refuses_a_range_that_exceeds_wav() {
    let mut rig = Rig::new("Anna");
    let range = BounceRange::Ticks(0, 6_000 * BAR);
    let path = rig.folder().join("Long.wav");
    let error = rig.bounce(&path, range, Format::Float32).unwrap_err();
    assert_eq!(
        error.to_string(),
        "This range exceeds the 4 GB WAV limit. Choose a shorter range."
    );
    assert!(!has_job(&rig));
    assert!(!path.exists());
}

#[test]
fn a_measurement_refuses_a_range_that_exceeds_wav() {
    let mut rig = Rig::new("Anna");
    let range = BounceRange::Ticks(0, 6_000 * BAR);
    let result = rig.render_measurements(&[TrackId::OUTPUT], range, |_, _| {
        Ok(Some(|_: &[f32], _, _: &dyn Fn(f32) -> bool| Ok(())))
    });
    assert!(result.unwrap_err().to_string().contains("4 GB"));
    assert!(!has_job(&rig));
}

#[test]
fn a_bounce_uses_the_bit_depth_and_sample_rate_to_check_wav_size() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Long.wav");
    for (bars, depth, rate, fits) in [
        // At 120 BPM the range fits, even though 30 seconds of tail would not.
        (5_590, Format::Float32, FileRate::Hz48000, true),
        (6_000, Format::Pcm24, FileRate::Hz48000, true),
        (11_600, Format::Pcm16, FileRate::Hz44100, true),
        (11_600, Format::Pcm16, FileRate::Hz48000, false),
    ] {
        let options = ExportOptions {
            range: BounceRange::Ticks(0, bars * BAR),
            format: FileFormat {
                kind: FileKind::Wav(depth),
                rate,
            },
            ..Default::default()
        };
        let result = rig.bounce_as(&path, options);
        if fits {
            assert!(rig.cancel(result.unwrap()));
        } else {
            assert!(result.unwrap_err().to_string().contains("4 GB"));
        }
        assert!(!has_job(&rig));
    }
}

#[test]
fn a_bounce_leaves_room_for_tempo_at_the_wav_limit() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Long.wav");
    let mut options = ExportOptions {
        range: BounceRange::Ticks(0, 343_597_379),
        format: Format::Float32.into(),
        ..Default::default()
    };
    let job = rig.bounce_as(&path, options).unwrap();
    assert!(rig.cancel(job));
    options.include_tempo = true;
    let error = rig.bounce_as(&path, options).unwrap_err();
    assert!(error.to_string().contains("4 GB"));
    assert!(!has_job(&rig));
}

#[test]
fn a_late_region_can_make_the_track_export_too_long() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 8_000 * BAR, BAR, "")?;
            Ok(track)
        })
        .unwrap();
    let folder = rig.folder().to_owned();
    let result = rig.export_tracks(&[track], &folder, ExportOptions::default());
    assert!(result.unwrap_err().to_string().contains("4 GB"));
    assert!(!has_job(&rig));
    assert!(!folder.join("Keys.wav").exists());
}

#[test]
fn one_region_that_exceeds_wav_refuses_the_whole_export() {
    let mut rig = Rig::new("Anna");
    let (first, long) = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let first = e.add_midi_clip(track, 0, BAR, "Short")?;
            let long = e.add_midi_clip(track, BAR, 8_000 * BAR, "Long")?;
            Ok((first, long))
        })
        .unwrap();
    let folder = rig.folder().to_owned();
    let result = rig.export_regions(&[first, long], &folder, ExportOptions::default());
    assert!(result.unwrap_err().to_string().contains("4 GB"));
    assert!(!has_job(&rig));
    assert!(!folder.join("Short.wav").exists());

    let job = rig
        .export_regions(&[first], &folder, ExportOptions::default())
        .unwrap();
    assert!(rig.cancel(job));
    assert!(!has_job(&rig));
}

#[test]
fn distant_regions_can_only_be_bounced_in_place_separately() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_midi_clip(track, 0, BAR, "")?;
            e.add_midi_clip(track, 6_000 * BAR, BAR, "")?;
            Ok(track)
        })
        .unwrap();
    let source = BounceSource::Tracks(vec![track]);
    let result = rig.bounce_in_place(source.clone(), InPlaceOptions::default());
    assert!(result.unwrap_err().to_string().contains("4 GB"));
    assert!(!has_job(&rig));
    assert!(rig.project().clips_on(track).all(|clip| !clip.muted));

    let options = InPlaceOptions {
        files: FilesPerBounce::Region,
        ..Default::default()
    };
    let job = rig.bounce_in_place(source, options).unwrap();
    assert!(rig.cancel(job));
    assert!(!has_job(&rig));
}

/// The window says it before, so a wrong number would show only beside the file.
#[test]
fn the_size_of_a_file_is_known_before() {
    let mut rig = Rig::new("Anna");
    rig.edit(|e| {
        let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
        e.add_midi_clip(track, 0, 5 * BAR, "")
    })
    .unwrap();
    let path = rig.folder().join("Song.wav");
    let (start, end) = (BAR, 4 * BAR + 7_331);
    let tempo = rig.project().tempo();
    let seconds = tempo.frames_between(start, end) / SAMPLE_RATE;
    for format in [Format::Pcm16, Format::Pcm24, Format::Float32] {
        for rate in [FileRate::Hz44100, FileRate::Hz48000] {
            let kind = FileKind::Wav(format);
            let format = FileFormat { kind, rate };
            let options = ExportOptions {
                range: BounceRange::Ticks(start, end),
                format,
                include_tempo: false,
                render: RenderOptions::default(),
            };
            rig.bounce_as(&path, options).unwrap();
            rig.until("it is done", |session| !has_job(session));
            let bytes = std::fs::metadata(&path).unwrap().len() as f64;
            let expected = format.expected_bytes(seconds);
            let header = bytes - expected;
            assert!((0.0..1_000.0).contains(&header), "{format:?}: {header}");
        }
    }
}

#[test]
fn the_bounce_says_what_is_wrong_with_it() {
    let mut rig = Rig::new("Anna");
    let (track, slot, clip) = song(&mut rig);
    rig.edit(|editor| editor.rename_clips(&[clip], "Verse"))
        .unwrap();
    rig.edit(|editor| editor.set_volume(track, 6.0)).unwrap();
    rig.edit(|editor| editor.set_volume(TrackId::OUTPUT, 6.0))
        .unwrap();
    for (beat, key) in [(0, 60), (0, 64), (0, 67), (0, 71)] {
        let source = rig.project().clip(clip).unwrap().source;
        let notes = [note(beat, BEAT, key)];
        rig.edit(|editor| editor.add_notes(source, &notes)).unwrap();
    }
    bounce(&mut rig, "Loud.wav", Format::Pcm24);
    let notice = rig.notices().pop().unwrap();
    assert!(notice.contains("too loud"), "{notice}");

    rig.plugin().crash();
    rig.until("the crash is noticed", |session| !is_ready(session, slot));
    let silent = bounce(&mut rig, "Silent.wav", Format::Pcm24);
    assert_eq!(peak(&silent), 0.0);
    let notice = rig.notices().pop().unwrap();
    assert!(notice.contains("Verse"), "{notice}");
    assert!(notice.contains("no sound in it"), "{notice}");
}

// ---- renders --------------------------------------------------------------------

/// Renders the regions of a track, and waits for it.
fn render(rig: &mut Rig, track: TrackId) {
    rig.render_track(track).unwrap();
    rig.until("it is rendered", |session| {
        session
            .jobs()
            .iter()
            .all(|job| job.kind != JobKind::Rendering)
    });
}

#[test]
fn who_does_not_have_the_plugin_hears_its_file() {
    let mut rig = Rig::new("Anna");
    let (track, slot, clip) = song(&mut rig);
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("it is ready", |session| is_ready(session, gain));
    let [organ, quieter] = &rig.plugins.running()[..] else {
        panic!("two plugins");
    };
    organ.turn_knob(150);
    quieter.turn_knob(60);
    let source = rig.project().clip(clip).unwrap().source;
    // Over the end of the region, so that it has a tail.
    let last = [note(3 * BEAT, BEAT, 72)];
    rig.edit(|editor| editor.add_notes(source, &last)).unwrap();
    let live = bounce(&mut rig, "Live.wav", Format::Float32);

    render(&mut rig, track);
    let notices = rig.notices();
    assert!(notices.last().unwrap().contains("Keys"), "{notices:?}");
    let project = rig.project();
    let version = project.versions_of(source).next().unwrap().clone();
    assert_eq!(version.slots, [slot, gain]);
    assert_eq!((version.beat_zero, version.length), (0, BAR));
    assert!(version.frames > 96_000, "the tail is there");
    let recipe = project.recipe(source, track).unwrap();
    assert_eq!(version.recipe, recipe);

    rig.close();
    rig.plugins.uninstall(&instrument());
    rig.plugins.uninstall(&effect());
    rig.open();
    rig.until("the file is loaded", |session| {
        session.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    assert_eq!(rig.slot_state(slot).status, SlotStatus::NotInstalled);
    let file = bounce(&mut rig, "File.wav", Format::Float32);
    let frames = live.len().min(file.len());
    assert!(difference(&live[..frames], &file[..frames]) < 1e-5);
    assert!(peak(&file) > 0.05);
}

#[test]
fn a_loud_render_is_turned_down_in_its_file_only() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, clip) = song(&mut rig);
    for _ in 0..5 {
        rig.insert_plugin(track, arithmetic(11, "x2"), None)
            .unwrap();
    }
    let live = bounce(&mut rig, "Live.wav", Format::Float32);
    assert!(peak(&live) > 2.0);
    render(&mut rig, track);
    let source = rig.project().clip(clip).unwrap().source;
    let version = rig.project().versions_of(source).next().unwrap().clone();
    assert!((version.gain - f64::from(peak(&live))).abs() < 1e-3);
    let stored = rig
        .song()
        .join("files")
        .join(format!("{}.wav", version.file));
    assert!(peak(&read(&stored)) <= 1.0);

    host.is_hidden.set(true);
    rig.close();
    rig.open();
    rig.until("the file is loaded", |session| {
        session.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    let file = bounce(&mut rig, "File.wav", Format::Float32);
    let frames = live.len().min(file.len());
    assert!(difference(&live[..frames], &file[..frames]) < 1e-4);
}

#[test]
fn a_render_with_a_hole_is_thrown_away() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, clip) = song(&mut rig);
    let source = rig.project().clip(clip).unwrap().source;
    for (trouble, why) in [
        (&host.is_late, "did not keep up"),
        (&host.is_unwilling, "left out a part of the sound"),
    ] {
        trouble.set(true);
        render(&mut rig, track);
        assert_eq!(rig.project().versions_of(source).count(), 0);
        let notice = rig.notices().pop().unwrap();
        assert!(notice.contains(why), "{notice}");
        trouble.set(false);
    }
    // Asking again is trying again.
    render(&mut rig, track);
    assert_eq!(rig.project().versions_of(source).count(), 1);
}

#[test]
fn a_gap_of_unusable_values_is_mentioned() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, clip) = song(&mut rig);
    let source = rig.project().clip(clip).unwrap().source;
    // A few wrong values are not heard as a gap.
    for (count, frames) in [(1, 20), (2, 4_608)] {
        host.unusable.set(frames);
        render(&mut rig, track);
        assert_eq!(rig.project().versions_of(source).count(), count);
        let mut notices = rig.notices();
        assert!(notices.pop().unwrap().contains("“Keys” is rendered"));
        let gap = "gave no usable sound for 96 ms when “Keys” was rendered";
        let is_told = notices.iter().any(|notice| notice.contains(gap));
        assert_eq!(is_told, frames > 20, "{notices:?}");
    }
    bounce(&mut rig, "Song.wav", Format::Float32);
    let notice = rig.notices().pop().unwrap();
    assert!(notice.contains("there can be a gap in it"), "{notice}");
}

#[test]
fn a_bounce_says_how_to_go_on_without_a_plugin_that_refuses() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (_, slot, _) = song(&mut rig);
    host.is_unwilling.set(true);
    let path = rig.folder().join("Song.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce has failed", |session| !has_job(session));
    let notice = rig.notices().pop().unwrap();
    assert!(notice.contains("left out a part"), "{notice}");
    assert!(notice.contains("bypass the plug-in"), "{notice}");
    assert!(!path.exists());
    rig.bypass_plugin(slot, true).unwrap();
    bounce(&mut rig, "Song.wav", Format::Float32);
}

#[test]
fn a_silent_render_is_mentioned_once() {
    let host = Rc::new(StrangeHost::default());
    let mut rig = strange_rig(&host);
    let (track, _, clip) = song(&mut rig);
    let muffler = rig.insert_plugin(track, arithmetic(12, "x0"), None);
    let muffler = muffler.unwrap();
    rig.until("it is ready", |session| is_ready(session, muffler));
    let told = |rig: &Rig| {
        let notices = rig.notices();
        let is_about_it = |notice: &&String| notice.contains("“Keys” made no sound");
        notices.iter().filter(is_about_it).count()
    };
    render(&mut rig, track);
    assert_eq!(told(&rig), 1, "{:?}", rig.notices());
    // The others have what there is, and an empty region is silent with good reason.
    let source = rig.project().clip(clip).unwrap().source;
    assert_eq!(rig.project().versions_of(source).count(), 1);
    let notes: Vec<_> = rig.project().notes(source).iter().map(|n| n.id).collect();
    rig.edit(|editor| editor.delete_notes(source, &notes))
        .unwrap();
    render(&mut rig, track);
    assert_eq!(rig.project().versions_of(source).count(), 2);
    assert_eq!(told(&rig), 1);
    // Who asks gets an answer each time.
    rig.edit(|editor| editor.add_notes(source, &[note(0, BEAT, 60)]))
        .unwrap();
    render(&mut rig, track);
    assert_eq!(told(&rig), 2);
}

#[test]
fn what_cannot_be_rendered_says_why() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|editor| editor.add_track(TrackKind::Audio, "Voice", None));
    let error = rig.render_track(voice.unwrap()).unwrap_err();
    assert!(error.to_string().contains("Everybody hears"), "{error}");
    let empty = rig.edit(|editor| editor.add_track(TrackKind::Instrument, "", None));
    assert!(rig.render_track(empty.unwrap()).is_err());
    let (track, _) = rig.add_instrument("Keys");
    render(&mut rig, track);
    let notices = rig.notices();
    assert!(notices[0].contains("no regions on “Keys”"), "{notices:?}");
}

#[test]
fn a_track_is_rendered_again_if_the_user_wants_it() {
    let mut rig = Rig::new("Anna");
    let (track, _, clip) = song(&mut rig);
    let source = rig.project().clip(clip).unwrap().source;
    let (_, second) = add_region(&mut rig, track, BAR, 72);
    for count in 1..=2 {
        render(&mut rig, track);
        // Each region once, though a new version is a reason to look again.
        assert_eq!(rig.project().versions_of(second).count(), count);
        let versions: Vec<_> = rig.project().versions_of(source).cloned().collect();
        assert_eq!(versions.len(), count);
        // The newest one is heard, by everybody.
        let found = rig.project().clip(clip).unwrap();
        let heard = rig.project().version_for(found).unwrap().0;
        assert_eq!(heard.id, versions[count - 1].id);
        let notices = rig.notices();
        assert_eq!(notices.len(), count);
        assert!(notices[count - 1].contains("“Keys” is rendered"));
    }

    // Not if nothing has become of it.
    rig.plugins.is_broken.set(true);
    render(&mut rig, track);
    let notices = rig.notices();
    assert_eq!(notices.len(), 4, "one for each region: {notices:?}");
    let failed = |notice: &&String| notice.contains("could not be rendered");
    assert_eq!(notices[2..].iter().filter(failed).count(), 2);
    assert_eq!(rig.project().versions_of(source).count(), 2);
}

#[test]
fn another_tempo_needs_another_file() {
    let mut rig = Rig::new("Anna");
    let (track, slot, clip) = song(&mut rig);
    render(&mut rig, track);
    rig.edit(|editor| editor.set_bpm(Bpm::new(90.0).unwrap()))
        .unwrap();
    render(&mut rig, track);
    let source = rig.project().clip(clip).unwrap().source;
    let versions: Vec<_> = rig.project().versions_of(source).cloned().collect();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[1].bpm.get(), 90.0);
    assert!(versions[1].frames > versions[0].frames);
    assert!(is_ready(&rig, slot));
}

#[test]
fn replacing_a_build_keeps_the_knob_and_window_and_removal_leaves_the_slot() {
    let mut rig = Rig::new("Anna");
    rig.plugins.build.set(1);
    let (_, slot) = rig.add_instrument("Keys");
    rig.open_plugin_window(slot).unwrap();
    rig.until("editor", |s| s.slot_state(slot).window_is_open);
    let p = rig.plugin();
    p.turn_knob(97);
    let id =
        moss_project_session::SystemPlugins::id(&rig.project().slot(slot).unwrap().device).unwrap();
    assert_eq!(
        rig.project().slot(slot).unwrap().plugin_build,
        Some([1; 16])
    );
    support::until([&mut rig], "settings saved", |[r]| {
        r.prepare_plugin_build(&[id], false) == Ok(1)
    });
    drop(p);
    rig.plugins.build.set(2);
    let host = rig.plugins.clone();
    rig.until("reopened", |s| {
        host.loads.get() >= 2 && s.slot_state(slot).window_is_open
    });
    assert_eq!(rig.plugin().knob(), 97);
    assert_eq!(
        rig.project().slot(slot).unwrap().plugin_build,
        Some([2; 16])
    );
    rig.plugins.uninstall(&rig.plugin().plugin);
    rig.plugins.build.set(0);
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::NotInstalled);
}

#[test]
fn a_crash_remains_visible_across_projects_until_the_build_changes() {
    let mut rig = Rig::new("Anna");
    rig.plugins.stats.replace(Some(rig.folder().join("stats")));
    rig.plugins.build.set(1);
    let (_, slot) = rig.add_instrument("Keys");
    rig.until("loaded", |s| s.slot_state(slot).status == SlotStatus::Ready);
    let id =
        moss_project_session::SystemPlugins::id(&rig.project().slot(slot).unwrap().device).unwrap();
    rig.plugin().crash();
    rig.tick();
    assert_eq!(rig.plugin_stats(id, ([1; 16], 1)).0.len(), 1);
    rig.open();
    assert!(rig.plugin_stats(id, ([1; 16], 1)).0[0].contains("crashed"));
    assert!(rig.plugin_stats(id, ([2; 16], 2)).0.is_empty());
}

#[test]
fn a_plugin_that_may_not_start_is_no_crash_of_its_build() {
    let mut rig = Rig::new("Anna");
    rig.plugins.build.set(1);
    rig.plugins.is_kept_out.set(true);
    let (_, slot) = rig.add_instrument("Keys");
    let why = "It did not start: it changed.";
    rig.until("kept out", |s| {
        s.slot_state(slot).status == SlotStatus::Crashed(why.into())
    });
    let id =
        moss_project_session::SystemPlugins::id(&rig.project().slot(slot).unwrap().device).unwrap();
    assert!(rig.plugin_stats(id, ([1; 16], 1)).0.is_empty());
    // One that cannot start by itself still counts.
    rig.plugins.is_kept_out.set(false);
    rig.plugins.is_broken.set(true);
    rig.restart_plugin(slot).unwrap();
    rig.until("broken", |s| !s.plugin_stats(id, ([1; 16], 1)).0.is_empty());
}

#[test]
fn each_mac_enters_its_build_once_and_an_ordinary_installation_clears_it() {
    let mut rig = Rig::new("Anna");
    rig.plugins.build.set(1);
    let (_, slot) = rig.add_instrument("Keys");
    let build = |rig: &Rig| rig.project().slot(slot).unwrap().plugin_build;
    rig.until("loaded", |s| is_ready(s, slot));
    assert_eq!(build(&rig), Some([1; 16]));
    // My other Mac has another build. Correcting it here would never end.
    rig.edit(|e| e.set_plugin_build(slot, Some([9; 16])))
        .unwrap();
    for _ in 0..5 {
        rig.tick();
    }
    assert_eq!(build(&rig), Some([9; 16]));
    rig.plugins.build.set(0);
    rig.until("it plays from the installation", |s| {
        is_ready(s, slot) && s.project().slot(slot).unwrap().plugin_build.is_none()
    });
}

#[test]
fn a_new_build_waits_for_a_recording_and_a_bounce() {
    let mut rig = Rig::new("Anna");
    rig.plugins.build.set(1);
    let (track, slot, _) = song(&mut rig);
    let id =
        moss_project_session::SystemPlugins::id(&rig.project().slot(slot).unwrap().device).unwrap();
    rig.select_track(Some(track));
    rig.record().unwrap();
    rig.tick();
    let answer = rig.prepare_plugin_build(&[id], true);
    assert_eq!(answer, Err(moss_project_session::BuildWait::Recording));
    rig.stop();
    rig.until("it has stopped", |s| !s.transport().recording);
    let path = rig.folder().join("Song.wav");
    rig.bounce(&path, BounceRange::Song, Format::Pcm24).unwrap();
    let answer = rig.prepare_plugin_build(&[id], true);
    assert_eq!(answer, Err(moss_project_session::BuildWait::Bounce));
    rig.until("it is bounced", |s| s.jobs().is_empty());
    support::until([&mut rig], "it is ready", |[r]| {
        r.prepare_plugin_build(&[id], false) == Ok(1)
    });
}

#[test]
fn a_render_that_the_user_wants_survives_a_new_build() {
    let mut rig = Rig::new("Anna");
    rig.plugins.build.set(1);
    let (track, _, clip) = song(&mut rig);
    rig.render_track(track).unwrap();
    rig.tick();
    rig.plugins.build.set(2);
    rig.until("it says so", |s| s.jobs().is_empty());
    let notices = rig.notices();
    assert!(
        notices.iter().any(|n| n.contains("“Keys” is rendered")),
        "{notices:?}"
    );
    assert_eq!(
        rig.region_sound(clip),
        Some(moss_project_session::RegionSound::UpToDate)
    );
}

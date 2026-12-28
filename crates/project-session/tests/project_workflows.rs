//! Two whole days with Moss, as the window goes through them: one person makes a
//! song, and two people work on one. Then what people do at the wrong moment.
//!
//! The other tests look at one part each. These look at what comes out at the end:
//! bounces are compared by their samples, and projects as a whole.

mod support;

use std::cell::Cell;
use std::future;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moss_audio_engine::AudioProcessor;
use moss_media_files::Sound;
use moss_midi_input::Message;
use moss_project_model::{
    Agent, Automated, Bpm, Clip, ClipId, ClipTarget, EditError, FileHash, Fit, Loop, NewNote,
    Plugin, SlotId, SourceId, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    AudioConfig, BounceRange, FileState, Format, Instrument, JobKind, LiveEvent, LoadedPlugin,
    MidiEvent, OfflineInput, PersonState, PluginHost, Preferences, RegionSound, Reply, SAMPLE_RATE,
    Session, SessionError, SharingStatus, SlotStatus,
};
use moss_sharing::{Invite, test_relay::Clock};
use support::{FakePlugins, Rig, TICK, difference, effect, instrument, peak, until};

const BAR: Ticks = 4 * BEAT;
/// At 120 bpm.
const BAR_TIME: Duration = Duration::from_secs(2);
const BEAT_TIME: Duration = Duration::from_millis(500);

// ---- at the keyboard --------------------------------------------------------------

/// What somebody plays, with milliseconds.
type Score = Vec<(u64, Message)>;

fn strike(at: u64, length: u64, keys: &[u8]) -> Score {
    let on = keys.iter().map(|&key| {
        let velocity = 80 + key % 40;
        (at, Message::NoteOn { key, velocity })
    });
    let off = keys.iter().map(|&key| {
        let velocity = 0;
        (at + length, Message::NoteOff { key, velocity })
    });
    on.chain(off).collect()
}

fn pedal(at: u64, is_down: bool) -> Score {
    let value = if is_down { 127 } else { 0 };
    let controller = 64;
    vec![(at, Message::Control { controller, value })]
}

/// So that only music is heard while recording.
fn count_silently(rig: &mut Rig) {
    rig.set_preferences(Preferences {
        metronome_while_recording: false,
        ..Preferences::default()
    })
    .unwrap();
}

fn inject(rig: &Rig, message: Message) {
    rig.keyboards.inject(MidiEvent {
        source: 1,
        host_time: rig.host_time(),
        channel: 0,
        message,
    });
}

/// Plays `score` while this much time passes, and returns what is heard.
fn perform(rig: &mut Rig, score: &[(u64, Message)], time: Duration) -> Vec<f32> {
    let mut heard = Vec::new();
    for tick in 0..time.as_millis() / TICK.as_millis() {
        let now = (tick * TICK.as_millis()) as u64;
        for (at, message) in score {
            if (now..now + TICK.as_millis() as u64).contains(at) {
                inject(rig, *message);
            }
        }
        rig.tick();
        heard.extend(rig.let_pass(TICK));
    }
    rig.tick();
    heard
}

// ---- at the microphone --------------------------------------------------------------

/// Sings with headphones on, so the microphone hears nothing else.
struct Singer {
    microphone: OfflineInput,
    /// Frames.
    sung: usize,
}

impl Singer {
    fn new(rig: &mut Rig) -> Self {
        Self {
            microphone: rig.use_offline_input(1),
            sung: 0,
        }
    }

    /// Higher and higher, so that no moment sounds like another one.
    fn voice(&mut self) -> f32 {
        let time = self.sung as f64 / SAMPLE_RATE;
        self.sung += 1;
        let turns = 220.0 * time + 10.0 * time * time;
        0.2 * (turns.fract() * std::f64::consts::TAU).sin() as f32
    }

    /// Returns what is heard, and the voice with it: the recording has to sound like
    /// that.
    fn sing(&mut self, rig: &mut Rig, time: Duration) -> Vec<f32> {
        let mut together = Vec::new();
        for _ in 0..time.as_millis() / TICK.as_millis() {
            rig.tick();
            let host_time = rig.host_time();
            let heard = rig.let_pass(TICK);
            let voice: Vec<_> = (0..heard.len() / 2).map(|_| self.voice()).collect();
            self.microphone.feed(&voice, host_time);
            let frames = heard.as_chunks::<2>().0.iter().zip(&voice);
            together.extend(frames.flat_map(|(heard, voice)| [heard[0] + voice, heard[1] + voice]));
        }
        rig.tick();
        together
    }

    /// After a stop: until the region is there.
    fn wait(&mut self, rig: &mut Rig) {
        // What was still on its way.
        self.sing(rig, Duration::from_millis(30));
        rig.until("the recording is complete", |s| s.recording().is_empty());
    }
}

// ---- what is there --------------------------------------------------------------------

fn note(start: Ticks, length: Ticks, key: u8) -> NewNote {
    NewNote {
        hold: Default::default(),
        start,
        length,
        key,
        velocity: 100,
    }
}

/// A region with a note on each of these beats.
fn add_region(
    rig: &mut Rig,
    track: TrackId,
    start: Ticks,
    length: Ticks,
    name: &str,
    notes: &[(Ticks, u8)],
) -> ClipId {
    let notes: Vec<_> = (notes.iter())
        .map(|(beat, key)| note(beat * BEAT, BEAT, *key))
        .collect();
    rig.edit(|editor| {
        editor.group("New Region", |editor| {
            let clip = editor.add_midi_clip(track, start, length, name)?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes)?;
            Ok(clip)
        })
    })
    .unwrap()
}

fn clip(rig: &Rig, id: ClipId) -> Clip {
    rig.project().clip(id).expect("it is there").clone()
}

fn clips(rig: &Rig, track: TrackId) -> Vec<Clip> {
    let mut clips: Vec<_> = rig.project().clips_on(track).cloned().collect();
    clips.sort_by_key(|clip| (clip.start, clip.id));
    clips
}

fn only_clip(rig: &Rig, track: TrackId) -> Clip {
    let clips = clips(rig, track);
    assert_eq!(clips.len(), 1, "{clips:?}");
    clips[0].clone()
}

fn keys(rig: &Rig, source: SourceId) -> Vec<u8> {
    let mut keys: Vec<_> = (rig.project().notes(source).iter())
        .map(|note| note.key)
        .collect();
    keys.sort_unstable();
    keys
}

fn track_names(rig: &Rig) -> Vec<String> {
    let tracks = rig.project().tracks_in_order();
    tracks.iter().map(|track| track.name.clone()).collect()
}

fn is_ready(session: &Session, slot: SlotId) -> bool {
    session.slot_state(slot).status == SlotStatus::Ready
}

fn state(session: &Session, slot: SlotId) -> Option<FileHash> {
    session.project().slot(slot)?.state
}

/// An instrument track that can be played.
fn ready_instrument(rig: &mut Rig, name: &str) -> (TrackId, SlotId) {
    let (track, slot) = rig.add_instrument(name);
    rig.until("the instrument is ready", |session| {
        is_ready(session, slot) && state(session, slot).is_some()
    });
    (track, slot)
}

fn add_voice_track(rig: &mut Rig) -> TrackId {
    // Singer::sing adds the directly monitored voice to the mix itself.
    rig.set_software_monitoring(false);
    let added = rig.edit(|editor| editor.add_track(TrackKind::Audio, "Voice", None));
    let track = added.unwrap();
    rig.arm_track(track, true);
    track
}

/// Every region sounds as it is in the project, and nothing is under way.
fn is_complete(session: &Session) -> bool {
    let is_right = |clip: &Clip| session.region_sound(clip.id) == Some(RegionSound::UpToDate);
    session.project().clips().all(is_right) && session.jobs().is_empty()
}

// ---- what is heard ----------------------------------------------------------------------

/// From the start of the project.
fn listen(rig: &mut Rig, time: Duration) -> Vec<f32> {
    rig.stop();
    rig.play_for(Duration::from_millis(300));
    rig.play_from(0);
    let heard = rig.play_for(time);
    rig.stop();
    rig.play_for(Duration::from_millis(300));
    heard
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    bounce_as(rig, "Bounce.wav", Format::Float32)
}

fn bounce_as(rig: &mut Rig, name: &str, format: Format) -> Vec<f32> {
    let path = rig.folder().join(name);
    // A bounce that fails must not look like the last one.
    let _ = std::fs::remove_file(&path);
    rig.bounce(&path, BounceRange::Song, format).unwrap();
    rig.until("the bounce is done", |session| !is_bouncing(session));
    read(&path)
}

fn is_bouncing(session: &Session) -> bool {
    (session.jobs().iter()).any(|job| job.kind == JobKind::Bouncing)
}

fn read(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
    sound.samples.to_vec()
}

/// Fails unless both sound the same. One may end earlier if there is silence.
#[track_caller]
fn assert_same_sound(a: &[f32], b: &[f32], tolerance: f32) {
    let length = a.len().min(b.len());
    assert!(length > 0);
    let most = difference(&a[..length], &b[..length]);
    if most > tolerance {
        let is_wrong = |i: &usize| (a[*i] - b[*i]).abs() > tolerance;
        let first = (0..length).find(is_wrong).unwrap_or_default();
        let last = (0..length).rfind(is_wrong).unwrap_or_default();
        let second = |sample: usize| sample as f64 / 2.0 / SAMPLE_RATE;
        panic!(
            "they differ by {most} from {} s to {} s",
            second(first),
            second(last)
        );
    }
    let rest = peak(&a[length..]).max(peak(&b[length..]));
    assert!(rest < 1e-3, "one of them goes on: {rest}");
}

/// The smallest difference if `a` is a little later than `b`. Keys that are played
/// live are heard some milliseconds later than the notes that are made of them.
fn difference_of_live(a: &[f32], b: &[f32]) -> f32 {
    let length = a.len().min(b.len()) - 2_000;
    let shifts = (0..2_000).step_by(2);
    let differences = shifts.map(|shift| difference(&a[shift..][..length], &b[..length]));
    differences.fold(f32::MAX, f32::min)
}

// ---- two people ---------------------------------------------------------------------------

/// The network between somebody's computer and the one that shares.
struct Cable {
    address: SocketAddr,
    invite: Invite,
    state: Arc<Mutex<Wires>>,
    is_slow: Arc<AtomicBool>,
}

#[derive(Default)]
struct Wires {
    is_cut: bool,
    ends: Vec<TcpStream>,
}

impl Cable {
    /// To the computer that shares this project.
    fn to(host: &Rig) -> Self {
        let mut invite: Invite = host.sharing().invite.as_ref().unwrap().parse().unwrap();
        let moss_sharing::Address::Local(server) = invite.address else {
            panic!("expected local")
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        invite.address = address.into();
        let state = Arc::<Mutex<Wires>>::default();
        let is_slow = Arc::<AtomicBool>::default();
        let (wires, slow) = (state.clone(), is_slow.clone());
        // It ends with the test.
        std::thread::spawn(move || {
            for near in listener.incoming().map_while(Result::ok) {
                let Ok(far) = TcpStream::connect(server) else {
                    continue;
                };
                let mut wires = wires.lock().unwrap();
                if wires.is_cut {
                    continue;
                }
                for (from, to) in [(&near, &far), (&far, &near)] {
                    let _ = from.set_nodelay(true);
                    let (from, to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
                    let slow = slow.clone();
                    std::thread::spawn(move || carry(from, to, &slow));
                }
                wires.ends.extend([near, far]);
            }
        });
        Self {
            address,
            invite,
            state,
            is_slow,
        }
    }

    /// The invitation, as it comes through this cable.
    fn invite(&self) -> String {
        assert_eq!(self.invite.address, self.address.into());
        self.invite.to_string()
    }

    fn cut(&self) {
        let mut wires = self.state.lock().unwrap();
        wires.is_cut = true;
        for end in wires.ends.drain(..) {
            let _ = end.shutdown(Shutdown::Both);
        }
    }

    fn repair(&self) {
        self.state.lock().unwrap().is_cut = false;
    }

    /// So slow that there is time to do something during a transfer.
    fn slow_down(&self, is_slow: bool) {
        self.is_slow.store(is_slow, Relaxed);
    }
}

fn carry(mut from: TcpStream, mut to: TcpStream, is_slow: &AtomicBool) {
    use std::io::{Read, Write};
    let mut bytes = vec![0; 64 * 1024];
    while let Ok(count) = from.read(&mut bytes) {
        if count == 0 || to.write_all(&bytes[..count]).is_err() {
            break;
        }
        if is_slow.load(Relaxed) {
            std::thread::sleep(Duration::from_micros(count as u64 / 16));
        }
    }
    // Whoever waits at the other end has to know.
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// The instrument that only Ben has.
fn synth() -> Plugin {
    Plugin {
        format: moss_project_model::PluginFormat::Vst3,
        id: String::new(),
        class_id: [3; 16],
        name: "Ben's Synth".into(),
        ..instrument()
    }
}

/// Anna shares what she has, and Ben joins her. Each has an instrument that the
/// other one does not have.
fn share(anna: &mut Rig) -> (Rig, Cable) {
    anna.share().unwrap();
    anna.plugins.uninstall(&synth());
    let cable = Cable::to(anna);
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&instrument());
    ben.join(&cable.invite());
    agree(anna, &mut ben);
    (ben, cable)
}

fn is_connected(session: &Session) -> bool {
    session.sharing().status == SharingStatus::Connected
}

fn is_offline(session: &Session) -> bool {
    matches!(session.sharing().status, SharingStatus::Offline(_))
}

fn have_the_same([a, b]: &[&mut Rig; 2]) -> bool {
    let is_done = |rig: &Rig| is_connected(rig) && rig.sharing().unsent == 0;
    is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
}

/// Waits until both have every change of the other one.
#[track_caller]
fn agree(a: &mut Rig, b: &mut Rig) {
    until([a, b], "both have the same project", |rigs| {
        have_the_same(rigs)
    });
    assert_eq!(a.project(), b.project());
}

/// Waits until both have everything, and checks that they hear the same. Returns
/// what they hear.
#[track_caller]
fn hear_the_same(a: &mut Rig, b: &mut Rig) -> Vec<f32> {
    // The files have 24 bits, and the gain of a track is at most 6 dB.
    hear_nearly_the_same(a, b, 1e-5)
}

fn hear_nearly_the_same(a: &mut Rig, b: &mut Rig, tolerance: f32) -> Vec<f32> {
    until([a, b], "both hear everything", |rigs| {
        have_the_same(rigs) && rigs.iter().all(|rig| is_complete(rig))
    });
    assert_eq!(a.project(), b.project());
    let (first, second) = (bounce(a), bounce(b));
    assert_same_sound(&first, &second, tolerance);
    assert!(peak(&first) > 0.02, "it is not silent");
    first
}

/// The clocks of two computers are not equal to the millisecond, so who was the last
/// one is only certain after a while.
fn a_moment_later() {
    std::thread::sleep(Duration::from_millis(50));
}

fn person(session: &Session, name: &str) -> PersonState {
    let people = session.people();
    let found = people.iter().find(|person| person.name == name);
    found
        .unwrap_or_else(|| panic!("no {name} in {people:?}"))
        .clone()
}

// ---- the first day: one person -------------------------------------------------------------

#[test]
fn one_person_makes_a_song() {
    let mut anna = Rig::new("Anna");
    let mut singer = Singer::new(&mut anna);
    count_silently(&mut anna);

    // An instrument with an effect. She turns the knobs in their windows.
    let (keys_track, organ) = anna.add_instrument("Organ");
    anna.open_plugin_window(organ).unwrap();
    let gain = anna.insert_plugin(keys_track, effect(), None).unwrap();
    anna.until("both are ready", |session| {
        let state = session.slot_state(organ);
        is_ready(session, organ) && is_ready(session, gain) && state.window_is_open
    });
    let [first, second] = &anna.plugins.running()[..] else {
        panic!("two plugins");
    };
    anna.until("it is known how they have started", |session| {
        [organ, gain]
            .iter()
            .all(|slot| state(session, *slot).is_some())
    });
    let started = [organ, gain].map(|slot| state(&anna, slot));
    first.turn_knob(120);
    second.turn_knob(40);
    anna.close_plugin_window(organ);
    anna.until("the settings are saved", |session| {
        let now = [organ, gain].map(|slot| state(session, slot));
        now.iter().zip(&started).all(|(now, old)| now != old)
    });

    // Two bars at the keyboard, after a bar that is counted in.
    anna.select_track(Some(keys_track));
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    let score = [
        strike(10, 380, &[60, 64]),
        pedal(400, true),
        strike(520, 300, &[67]),
        strike(1_030, 210, &[71]),
        pedal(1_800, false),
        strike(2_000, 700, &[59, 62, 67]),
        strike(2_990, 450, &[60, 64, 72]),
    ]
    .concat();
    let live = perform(&mut anna, &score, 2 * BAR_TIME);
    assert_eq!(anna.recording()[0].notes.len(), 10);
    anna.stop();
    let verse = only_clip(&anna, keys_track);
    assert_eq!((verse.start, verse.end()), (0, 2 * BAR));
    let played_back = listen(&mut anna, 2 * BAR_TIME);
    // A note lies on a tick, which is up to a frame beside the key.
    let wrong = difference_of_live(&live, &played_back) / peak(&live);
    assert!(peak(&live) > 0.1 && wrong < 0.1, "{wrong}");

    // The cycle: one thing after the other, until it is complete.
    anna.set_cycle(Some((2 * BAR, 4 * BAR)), true);
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    let bass = [strike(0, 900, &[36]), strike(2_000, 900, &[41])].concat();
    perform(&mut anna, &bass, 2 * BAR_TIME);
    let chords = [strike(1_000, 800, &[64, 67]), strike(3_000, 800, &[65, 69])].concat();
    perform(&mut anna, &chords, 2 * BAR_TIME);
    let third = perform(&mut anna, &[], 2 * BAR_TIME);
    anna.stop();
    let chorus = clips(&anna, keys_track)[1].clone();
    assert_eq!((chorus.start, chorus.end()), (2 * BAR, 4 * BAR));
    assert_eq!(keys(&anna, chorus.source), [36, 41, 64, 65, 67, 69]);
    anna.play();
    let cycle = anna.play_for(2 * BAR_TIME);
    anna.stop();
    // Except for what still sounds when the cycle jumps.
    let second = 96_000;
    assert_same_sound(&third[second..], &cycle[second..], 1e-5);
    anna.toggle_cycle();

    // She sings to it, and stops a little after the end.
    let voice_track = add_voice_track(&mut anna);
    anna.stop();
    assert_eq!(anna.playhead(), 0.0);
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME);
    let sung = singer.sing(&mut anna, 4 * BAR_TIME + Duration::from_millis(300));
    anna.stop();
    singer.wait(&mut anna);
    anna.disarm_tracks();
    let voice = only_clip(&anna, voice_track);
    assert_eq!(voice.start, 0);
    let file = anna.project().recording(voice.source).unwrap().file;
    anna.until("the voice is loaded", |session| {
        session.file_state(file) == FileState::Ready
    });
    let heard = listen(&mut anna, 4 * BAR_TIME);
    // The first milliseconds fade in.
    let part = 400..4 * 2 * 96_000;
    assert_same_sound(&sung[part.clone()], &heard[part], 1e-4);

    // Then she works on it, and changes her mind about all of it, twice.
    let before = anna.project().clone();
    let edits = edit_the_song(&mut anna, verse.id, chorus.id, voice.id);
    let after = anna.project().clone();
    assert_ne!(before, after);
    for _ in 0..edits {
        anna.undo(UndoScope::Edits).unwrap();
        anna.tick();
    }
    assert_eq!(anna.project(), &before);
    for _ in 0..edits {
        anna.redo(UndoScope::Edits).unwrap();
        anna.tick();
    }
    assert_eq!(anna.project(), &after);

    // The mixer: a fader moves, and its place is written when it is let go.
    for db in [-1.0, -2.0, -3.0] {
        anna.hold(Automated::Volume(keys_track), db);
        anna.play_for(TICK);
    }
    anna.release(Automated::Volume(keys_track)).unwrap();
    anna.edit(|editor| editor.set_pan(voice_track, 0.3))
        .unwrap();

    // What she hears is what she gives away.
    let length = anna.project().end();
    assert_eq!(length, 8 * BAR);
    let heard = listen(&mut anna, 8 * BAR_TIME);
    let first = bounce(&mut anna);
    let length = heard.len().min(first.len()) - 4_000;
    assert_same_sound(&heard[..length], &first[..length], 1e-6);
    assert!(peak(&first) > 0.1);

    // The next morning.
    anna.save().unwrap();
    anna.set_window_state(b"zoom".to_vec()).unwrap();
    let (project, document) = (anna.project().clone(), anna.editor().document().clone());
    let history = anna.history();
    anna.close();
    anna.open();
    assert_eq!(anna.project(), &project);
    assert_eq!(anna.history(), history);
    assert_eq!(anna.window_state(), b"zoom");
    let second = bounce(&mut anna);
    assert_eq!(difference(&first, &second), 0.0);
    assert_eq!(anna.editor().document(), &document, "opening is no edit");
    let for_others = bounce_as(&mut anna, "Song.wav", Format::Pcm24);
    assert_same_sound(&first, &for_others, 2e-7);
}

/// One gesture after the other. Returns how many.
fn edit_the_song(rig: &mut Rig, verse: ClipId, chorus: ClipId, voice: ClipId) -> usize {
    let target = |rig: &Rig, id, start| ClipTarget {
        clip: id,
        track: clip(rig, id).track,
        start,
    };
    let source = clip(rig, verse).source;
    let notes: Vec<_> = (rig.project().notes(source).iter())
        .map(|note| note.id)
        .collect();
    let mut count = 0;
    let mut edit = |rig: &mut Rig, gesture: &dyn Fn(&mut moss_project_model::Editor) -> _| {
        let result: Result<(), EditError> = rig.edit(gesture);
        result.unwrap();
        rig.play_for(TICK);
        count += 1;
    };
    edit(rig, &|e| e.quantize_notes(source, &notes, BEAT / 4, 1.0));
    edit(rig, &|e| e.move_notes(source, &notes[..1], BEAT / 2, 12));
    edit(rig, &|e| e.resize_notes(source, &notes[1..3], BEAT / 4));
    edit(rig, &|e| e.set_velocity(source, &notes, 90));
    edit(rig, &|e| e.delete_notes(source, &notes[3..4]));
    let copy = target(rig, verse, 4 * BAR);
    edit(rig, &|e| e.copy_clips(&[copy], true).map(drop));
    let there = target(rig, chorus, 6 * BAR);
    edit(rig, &|e| e.move_clips(&[there]));
    edit(rig, &|e| e.split_clips(&[chorus], 7 * BAR).map(drop));
    edit(rig, &|e| e.loop_clips(&[verse], Loop::Until(4 * BAR)));
    edit(rig, &|e| e.trim_right(&[(voice, 4 * BAR)]));
    edit(rig, &|e| e.split_clips(&[voice], 2 * BAR).map(drop));
    let later = target(rig, voice, 2 * BAR);
    edit(rig, &|e| e.copy_clips(&[later], false).map(drop));
    edit(rig, &|e| e.set_clip_fades(&[voice], 20.0, 50.0));
    edit(rig, &|e| e.set_clip_gain(&[voice], -2.0));
    edit(rig, &|e| e.rename_clips(&[voice], "First line"));
    count
}

// ---- the second day: two people --------------------------------------------------------------

/// Anna's song: four bars with her instrument and an effect, and her voice.
struct Song {
    organ: SlotId,
    chords: ClipId,
    voice_track: TrackId,
    voice: ClipId,
}

fn anna_makes_a_song(anna: &mut Rig) -> Song {
    let (track, organ) = ready_instrument(anna, "Organ");
    let gain = anna.insert_plugin(track, effect(), None).unwrap();
    anna.until("the effect is ready", |session| is_ready(session, gain));
    let notes = [(0, 60), (2, 64), (4, 67), (6, 72), (9, 65), (12, 62)];
    let chords = add_region(anna, track, 0, 4 * BAR, "Chords", &notes);
    let [first, second] = &anna.plugins.running()[..] else {
        panic!("two plugins");
    };
    first.turn_knob(90);
    second.turn_knob(30);

    let mut singer = Singer::new(anna);
    let voice_track = add_voice_track(anna);
    anna.record().unwrap();
    singer.sing(anna, 3 * BAR_TIME);
    anna.stop();
    singer.wait(anna);
    anna.disarm_tracks();
    Song {
        organ,
        chords,
        voice_track,
        voice: only_clip(anna, voice_track).id,
    }
}

#[test]
fn two_people_make_a_song() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let alone = bounce(&mut anna);

    // Ben does not have the organ. He hears it all the same.
    let (mut ben, cable) = share(&mut anna);
    let together = hear_the_same(&mut anna, &mut ben);
    assert_same_sound(&alone, &together, 1e-5);
    let status = ben.slot_state(song.organ).status;
    assert_eq!(status, SlotStatus::SomebodyElses("Anna".into()));
    let source = clip(&ben, song.chords).source;
    let error = ben.edit(|editor| editor.add_notes(source, &[note(0, BEAT, 40)]));
    let error = error.unwrap_err().to_string();
    assert!(error.contains("Anna"), "{error}");

    ben_works_on_it(&mut anna, &mut ben, &song);
    let with_ben = hear_the_same(&mut anna, &mut ben);
    assert!(with_ben.len() != together.len());

    both_work_alone(&mut anna, &mut ben, &cable, &song);
    let at_the_end = hear_the_same(&mut anna, &mut ben);

    // The next day, Ben is the first one.
    let project = anna.project().clone();
    ben.close();
    anna.close();
    ben.open();
    ben.until("nobody is there", is_offline);
    ben.until("he has all of it", is_complete);
    assert_eq!(ben.project(), &project);
    let of_ben = bounce(&mut ben);
    anna.open();
    agree(&mut anna, &mut ben);
    assert_eq!(anna.project(), &project);
    // His own instrument plays live, and that of Anna from the same file as before.
    assert_same_sound(&of_ben, &at_the_end, 1e-5);
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &at_the_end, 1e-5);
    // Nobody has done anything, so nothing is rendered or saved again.
    let start = Instant::now();
    until([&mut anna, &mut ben], "some time passes", |_| {
        start.elapsed() > Duration::from_millis(1_500)
    });
    assert_eq!(anna.project(), &project);
    assert_eq!(anna.history().len(), ben.history().len());
}

/// Ben cuts the chords, plays something on an instrument that Anna does not have,
/// and sings. Meanwhile, Anna goes on.
fn ben_works_on_it(anna: &mut Rig, ben: &mut Rig, song: &Song) {
    let chords = clip(ben, song.chords);
    let halves = ben.edit(|editor| editor.split_clips(&[song.chords], 2 * BAR));
    let half = halves.unwrap()[0];
    ben.edit(|editor| {
        editor.move_clips(&[ClipTarget {
            clip: half,
            track: chords.track,
            start: 4 * BAR,
        }])
    })
    .unwrap();
    agree(anna, ben);
    assert_eq!(clip(anna, half).start, 4 * BAR);

    // Not on the instrument of Anna.
    ben.select_track(Some(chords.track));
    let error = ben.record().unwrap_err().to_string();
    assert!(
        error.contains("Anna") && !ben.transport().recording,
        "{error}"
    );
    let track = ben.edit(|e| e.add_track(TrackKind::Instrument, "Lead", None));
    let track = track.unwrap();
    let slot = ben.insert_plugin(track, synth(), None).unwrap();
    ben.until("his synth is ready", |session| is_ready(session, slot));
    ben.plugin().turn_knob(200);
    ben.select_track(Some(track));
    ben.seek(2 * BAR);
    ben.record().unwrap();
    until([anna, ben], "Anna sees that he records", |[anna, _]| {
        person(anna, "Ben").recording == Some(track)
    });
    anna.edit(|editor| editor.rename_track(song.voice_track, "Anna's Voice"))
        .unwrap();
    anna.edit(|editor| editor.set_volume(song.voice_track, -4.0))
        .unwrap();
    until([anna, ben], "the count-in is over", |[_, ben]| {
        ben.playhead() > 2.1 * BAR as f64
    });
    assert_eq!(
        ben.project().track(song.voice_track).unwrap().volume_db,
        -4.0
    );
    for key in [76, 79, 81] {
        let velocity = 90;
        ben.play_live(LiveEvent::NoteOn { key, velocity });
        ben.play_for(BEAT_TIME);
        ben.play_live(LiveEvent::NoteOff { key });
        ben.play_for(Duration::from_millis(70));
    }
    ben.stop();
    assert_eq!(keys(ben, only_clip(ben, track).source), [76, 79, 81]);

    let mut singer = Singer::new(ben);
    let track = ben.edit(|e| e.add_track(TrackKind::Audio, "Ben's Voice", None));
    ben.arm_track(track.unwrap(), true);
    ben.seek(4 * BAR);
    ben.record().unwrap();
    singer.sing(ben, 2 * BAR_TIME + BEAT_TIME);
    ben.stop();
    singer.wait(ben);
    ben.disarm_tracks();
    until([anna, ben], "Anna sees the end", |[anna, _]| {
        person(anna, "Ben").recording.is_none() && anna.project().clips().len() == 5
    });
}

/// The connection breaks. Both go on, and afterwards nothing is lost.
fn both_work_alone(anna: &mut Rig, ben: &mut Rig, cable: &Cable, song: &Song) {
    cable.cut();
    until([anna, ben], "Ben is told", |[_, ben]| is_offline(ben));
    let lead = ben.project().tracks_in_order().iter().find_map(|track| {
        let is_lead = track.name == "Lead";
        is_lead.then_some(track.id)
    });
    let lead = lead.unwrap();
    let melody = only_clip(ben, lead);
    let notes = ben.project().notes(melody.source);
    let notes: Vec<_> = notes.iter().map(|note| note.id).collect();
    ben.edit(|e| e.quantize_notes(melody.source, &notes, BEAT / 2, 1.0))
        .unwrap();
    add_region(ben, lead, 6 * BAR, BAR, "Ending", &[(0, 84), (2, 72)]);
    ben.edit(|e| e.rename_clips(&[song.voice], "Both have named it"))
        .unwrap();
    ben.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    ben.tick();
    ben.undo(UndoScope::Edits).unwrap();

    a_moment_later();
    let source = clip(anna, song.chords).source;
    anna.edit(|e| e.add_notes(source, &[note(BEAT, BEAT, 48)]))
        .unwrap();
    anna.edit(|e| e.rename_clips(&[song.voice], "Verse"))
        .unwrap();
    anna.edit(|e| e.trim_right(&[(song.voice, 2 * BAR - BEAT)]))
        .unwrap();
    let track = clip(anna, song.chords).track;
    anna.edit(|editor| editor.mute_tracks(&[track], true))
        .unwrap();
    anna.tick();
    anna.undo(UndoScope::Everything).unwrap();
    let edits = ben.sharing().unsent;
    assert!(edits > 0, "he waits for the connection");
    assert_ne!(anna.project(), ben.project());

    cable.repair();
    agree(anna, ben);
    assert_eq!(clip(ben, song.voice).name, "Verse", "she was the last");
    assert_eq!(anna.project().bpm().get(), 120.0);
    assert!(keys(ben, source).contains(&48));
    assert_eq!(clips(anna, lead).len(), 2);
}

/// The first time that a song is shared, all of it has to be rendered.
#[test]
fn one_region_after_the_other_is_rendered_without_a_pause() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    for region in 0..9 {
        let key = 50 + region as u8;
        add_region(&mut anna, track, region * BAR, BAR, "", &[(0, key)]);
    }
    let (mut ben, _cable) = share(&mut anna);
    let mut times = Vec::new();
    until([&mut anna, &mut ben], "all are rendered", |[anna, _]| {
        let project = anna.project();
        let versions = project.clips().flat_map(|c| project.versions_of(c.source));
        let is_new = versions.count() > times.len();
        times.extend(is_new.then(Instant::now));
        times.len() == 9
    });
    let mut pauses: Vec<_> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    pauses.sort_unstable();
    // Only the first one waits until nobody has changed anything for a second.
    assert!(pauses[4] < Duration::from_millis(500), "{pauses:?}");
    hear_the_same(&mut anna, &mut ben);
}

#[test]
fn a_plugin_that_starts_at_random_sounds_the_same_for_both() {
    let mut anna = Rig::new("Anna");
    let (mut ben, _cable) = share(&mut anna);
    anna.plugins.starts_at_random.set(true);
    let (track, slot) = anna.add_instrument("Organ");
    add_region(&mut anna, track, 0, BAR, "Verse", &[(0, 69), (2, 60)]);
    let copy = anna.edit(|e| e.duplicate_track(track, |_| true)).unwrap();
    let copied = anna.project().instrument(copy).unwrap().id;
    let first = hear_the_same(&mut anna, &mut ben);
    assert!(state(&ben, slot).is_some());
    assert_eq!(state(&ben, slot), state(&ben, copied));
    assert_eq!(
        ben.project()
            .versions_of(only_clip(&ben, track).source)
            .count(),
        1
    );
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &first, 1e-5);
}

/// Nobody but Anna can play it, so she has to notice, whoever has put it there.
#[test]
fn what_comes_from_a_built_in_instrument_to_a_plugin_is_rendered() {
    let mut anna = Rig::new("Anna");
    let (organ, _) = ready_instrument(&mut anna, "Organ");
    let keys = (anna.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))).unwrap();
    anna.insert_instrument(keys, Instrument::Synth).unwrap();
    let region = add_region(&mut anna, keys, 0, BAR, "Verse", &[(0, 60)]);
    let (mut ben, _cable) = share(&mut anna);
    let to = |clip, track, start| ClipTarget { clip, track, start };
    let copy = ben.edit(|e| e.copy_clips(&[to(region, organ, 0)], false));
    let copy = copy.unwrap()[0];
    let copied = hear_the_same(&mut anna, &mut ben);
    assert_eq!(
        ben.project().versions_of(clip(&ben, copy).source).count(),
        1
    );
    ben.edit(|e| e.delete_clips(&[copy])).unwrap();
    ben.edit(|e| e.move_clips(&[to(region, organ, 0)])).unwrap();
    assert_eq!(clip(&ben, region).sound_from, organ);
    let moved = hear_the_same(&mut anna, &mut ben);
    assert!(
        difference(&copied, &moved) > 0.01,
        "the synth is silent now"
    );
    // Also when she comes back later.
    let late = ben.edit(|e| e.copy_clips(&[to(region, organ, 2 * BAR)], false));
    let source = clip(&ben, late.unwrap()[0]).source;
    let note = ben.project().notes(source)[0].id;
    assert!(ben.edit(|e| e.move_notes(source, &[note], 0, 3)).is_err());
    anna.open();
    hear_the_same(&mut anna, &mut ben);
}

/// Logic plays what stands on a track with the instrument of this track.
#[test]
fn what_comes_to_an_instrument_of_mine_is_played_by_it() {
    let mut anna = Rig::new("Anna");
    let (organ, _) = ready_instrument(&mut anna, "Organ");
    let region = add_region(&mut anna, organ, 0, BAR, "Verse", &[(0, 60)]);
    let (mut ben, _cable) = share(&mut anna);
    let keys = (ben.edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))).unwrap();
    let synth = ben.insert_instrument(keys, Instrument::Synth).unwrap();
    let to = |clip, start| ClipTarget {
        clip,
        track: keys,
        start,
    };
    let copy = ben.edit(|e| e.copy_clips(&[to(region, BAR)], false));
    let copy = clip(&ben, copy.unwrap()[0]);
    ben.edit(|e| e.move_clips(&[to(region, 0)])).unwrap();
    let before = hear_the_same(&mut anna, &mut ben);
    // His knobs and his notes count.
    let source = clip(&ben, region).source;
    for source in [source, copy.source] {
        let note = ben.project().notes(source)[0].id;
        ben.edit(|e| e.move_notes(source, &[note], 0, 12)).unwrap();
    }
    let higher = hear_the_same(&mut anna, &mut ben);
    assert!(difference(&before, &higher) > 0.01);
    ben.edit(|e| e.bypass_slot(synth, true)).unwrap();
    until([&mut anna, &mut ben], "both know it", |rigs| {
        have_the_same(rigs)
    });
    assert_eq!(peak(&bounce(&mut ben)), 0.0);
}

/// A note that is cut has a release, for both.
#[test]
fn a_cut_note_dies_away_for_both() {
    let mut anna = Rig::new("Anna");
    let (organ, _) = ready_instrument(&mut anna, "Organ");
    let (mut ben, cable) = share(&mut anna);
    let held = |rig: &mut Rig, start, key| {
        rig.edit(|editor| {
            let clip = editor.add_midi_clip(organ, start, BAR, "Pad")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &[note(0, 3 * BEAT, key)])?;
            Ok(clip)
        })
        .unwrap()
    };
    // A file ends where a release is below -90 dB.
    let both = |anna: &mut Rig, ben: &mut Rig| hear_nearly_the_same(anna, ben, 4e-5);
    let trimmed = held(&mut anna, 0, 60);
    let whole = both(&mut anna, &mut ben);
    anna.edit(|e| e.trim_right(&[(trimmed, BEAT)])).unwrap();
    let cut = both(&mut anna, &mut ben);
    let after = |sound: &[f32], beat: usize| {
        let from = 2 * 24_000 * beat;
        peak(&sound[from + 500..from + 2_000])
    };
    assert!(after(&cut, 1) > 0.01, "the release is there");
    assert!(after(&cut, 1) < after(&whole, 1));

    // Split and delete; a loop that ends inside a pass; the rest of a split.
    let split = held(&mut anna, 2 * BAR, 62);
    let right = anna
        .edit(|e| e.split_clips(&[split], 2 * BAR + BEAT))
        .unwrap()[0];
    let joined = both(&mut anna, &mut ben);
    let bar = 2 * 96_000;
    assert_same_sound(
        &joined[2 * bar..2 * bar + bar / 2],
        &{
            // Nothing is cut where the halves meet.
            anna.undo(UndoScope::Edits).unwrap();
            let joined = both(&mut anna, &mut ben);
            anna.redo(UndoScope::Edits).unwrap();
            joined[2 * bar..2 * bar + bar / 2].to_vec()
        },
        1e-5,
    );
    anna.edit(|e| e.delete_clips(&[split])).unwrap();
    both(&mut anna, &mut ben);
    anna.edit(|e| e.delete_clips(&[right])).unwrap();
    let looped = held(&mut anna, 2 * BAR, 64);
    let end = Loop::Until(3 * BAR + BEAT);
    anna.edit(|e| e.loop_clips(&[looped], end)).unwrap();
    both(&mut anna, &mut ben);

    // Ben has the rest as well, and can drag the edge out while Anna is away.
    let source = clip(&anna, trimmed).source;
    anna.edit(|e| e.add_notes(source, &[note(2 * BEAT, BEAT, 72)]))
        .unwrap();
    until([&mut anna, &mut ben], "the rest is here", |[_, ben]| {
        let clip = clip(ben, trimmed);
        let whole = ben.project().whole_version(&clip, clip.start);
        keys(ben, source).len() == 2
            && whole.is_some_and(|(_, fit)| fit == Fit::Exact)
            && ben.files_on_their_way() == 0
    });
    cable.cut();
    ben.edit(|e| e.trim_right(&[(trimmed, BAR)])).unwrap();
    ben.until("it is loaded", is_complete);
}

#[test]
fn the_old_sound_plays_until_the_new_one_has_arrived() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    let region = add_region(&mut anna, track, 0, 4 * BAR, "Chords", &[(0, 60)]);
    let (mut ben, cable) = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);

    cable.slow_down(true);
    let source = clip(&anna, region).source;
    anna.edit(|editor| editor.add_notes(source, &[note(2 * BEAT, BEAT, 67)]))
        .unwrap();
    let mut was_on_its_way = false;
    until([&mut anna, &mut ben], "the new one is here", |[_, ben]| {
        let sound = ben.region_sound(region).unwrap();
        let (_, fit) = ben.project().version_for(&clip(ben, region)).unwrap();
        was_on_its_way |= fit == Fit::Exact && sound == RegionSound::Older;
        let is_new = keys(ben, source).len() == 2 && fit == Fit::Exact;
        let is_heard = matches!(sound, RegionSound::Older | RegionSound::UpToDate);
        assert!(is_heard, "{sound:?}");
        is_new && sound == RegionSound::UpToDate
    });
    assert!(was_on_its_way, "the download was too fast");
    hear_the_same(&mut anna, &mut ben);
}

/// Anna writes a note and quits before her instrument has played it for Ben.
#[test]
fn what_anna_did_not_render_is_heard_as_it_was() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    let region = add_region(&mut anna, track, 0, BAR, "Chords", &[(0, 60)]);
    let (mut ben, _cable) = share(&mut anna);
    let before = hear_the_same(&mut anna, &mut ben);
    let source = clip(&anna, region).source;
    anna.edit(|e| e.add_notes(source, &[note(2 * BEAT, BEAT, 67)]))
        .unwrap();
    agree(&mut anna, &mut ben);
    anna.close();
    ben.until("he is alone", is_offline);
    assert_eq!(ben.region_sound(region), Some(RegionSound::Older));
    assert_same_sound(&bounce(&mut ben), &before, 1e-5);
    let said = ben.notices().pop().unwrap();
    assert!(said.contains("Not with the last edits"), "{said}");
}

/// The files follow a tempo that Ben chooses while Anna is away.
#[test]
fn another_tempo_is_heard_and_bounced_without_anna() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    let region = add_region(&mut anna, track, 0, BAR, "Chords", &[(0, 60), (2, 64)]);
    let (mut ben, _cable) = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);
    anna.close();
    ben.until("he is alone", is_offline);
    ben.edit(|e| e.set_bpm(Bpm::new(100.0).unwrap())).unwrap();
    ben.until("the file is stretched", |ben| {
        ben.region_sound(region) == Some(RegionSound::Older) && ben.jobs().is_empty()
    });
    // The third beat begins later.
    let heard = bounce(&mut ben);
    let at = |seconds: f64| {
        let from = 2 * (seconds * SAMPLE_RATE) as usize;
        peak(&heard[from..from + 8_000])
    };
    assert!(at(1.25) > 0.02, "{}", at(1.25));
    assert!(at(1.0) < at(1.25) / 4.0, "{}", at(1.0));
}

#[test]
fn an_audio_unit_owned_by_anna_reaches_ben_as_audio() {
    let device = moss_project_model::Device::Plugin(Plugin {
        format: moss_project_model::PluginFormat::AudioUnit,
        id: String::new(),
        class_id: *b"aumudls appl\0\0\0\0",
        ..instrument()
    });
    share_instrument(device);
}

#[test]
fn clap_is_shared_and_can_be_taken_over_after_installation() {
    let id = "test.organ";
    share_instrument(
        Plugin {
            format: moss_project_model::PluginFormat::Clap,
            id: id.into(),
            class_id: moss_plugin_host::PluginId::clap(id).class,
            ..instrument()
        }
        .into(),
    );
}

fn share_instrument(device: moss_project_model::Device) {
    let mut anna = Rig::new("Anna");
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = anna.insert_plugin(track, device.clone(), None).unwrap();
    anna.until("instrument ready", |s| is_ready(s, slot));
    let clip = add_region(&mut anna, track, 0, BAR, "Keys", &[(0, 69), (2, 72)]);
    let (mut ben, _cable) = share(&mut anna);
    ben.plugins.uninstall(device.plugin().unwrap());
    hear_the_same(&mut anna, &mut ben);
    assert!(ben.plugins.running().is_empty());
    assert_eq!(ben.region_sound(clip), Some(RegionSound::UpToDate));
    assert!(matches!(
        ben.slot_state(slot).status,
        SlotStatus::SomebodyElses(_)
    ));
    assert!(
        ben.take_over_plugins(&[slot])
            .unwrap_err()
            .to_string()
            .contains("not installed")
    );
    ben.plugins.install(device.plugin().unwrap());
    ben.take_over_plugins(&[slot]).unwrap();
    assert_eq!(
        ben.project().slot(slot).unwrap().owner,
        Some(ben.editor().me())
    );
}

/// Two copies of Moss on one Mac: Ben has every plug-in that Anna has.
#[test]
fn both_have_the_same_plugins() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let expected = bounce(&mut anna);
    anna.share().unwrap();
    let cable = Cable::to(&anna);
    let mut ben = Rig::without_project("Ben");
    ben.join(&cable.invite());
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &expected, 1e-5);
    // It is still hers, and runs on her computer only.
    assert!(ben.plugins.running().is_empty());
    let track = clip(&ben, song.chords).track;
    let source = clip(&ben, song.chords).source;
    let notes = [note(5 * BEAT, BEAT, 55)];
    assert!(ben.edit(|e| e.add_notes(source, &notes)).is_err());

    // Ben takes over the instrument. Its effect comes with it, because it is in the same
    // files. He goes on with their settings.
    let slots: Vec<_> = (ben.project().slots(track).iter())
        .map(|slot| slot.id)
        .collect();
    assert_eq!(slots.len(), 2);
    ben.take_over_plugins(&[slots[0]]).unwrap();
    // There is nothing more to take.
    ben.take_over_plugins(&[slots[1]]).unwrap();
    take_over_notes(&mut ben, source).unwrap();
    until([&mut anna, &mut ben], "it runs at Ben's", |[anna, ben]| {
        slots.iter().all(|slot| is_ready(ben, *slot)) && anna.plugins.running().is_empty()
    });
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &expected, 1e-5);
    let about_it = |rig: &Rig| -> Vec<_> {
        let notices = rig.notices().into_iter();
        notices.filter(|it| it.contains("taken over")).collect()
    };
    let notices = about_it(&anna);
    let [notice] = &notices[..] else {
        panic!("{notices:?}");
    };
    let start = "Ben has taken over “Fake Organ”, “Fake Gain” on “Organ”.";
    assert!(notice.starts_with(start), "{notice}");
    assert_eq!(about_it(&ben), [""; 0]);
    ben.edit(|e| e.add_notes(source, &notes)).unwrap();
    let with_note = hear_the_same(&mut anna, &mut ben);
    assert!(keys(&anna, source).contains(&55));
    let organ = (ben.plugins.running().into_iter()).find(|it| it.plugin.is_instrument);
    organ.unwrap().turn_knob(10);
    let with_knob = hear_the_turn(&mut anna, &mut ben, song.organ);
    assert!(difference(&with_note[..96_000], &with_knob[..96_000]) > 0.01);

    // Ben is gone. Anna wants to go on, and takes it back.
    ben.close();
    anna.until("he is gone", |anna| !person(anna, "Ben").is_online);
    // Also from the effect.
    anna.take_over_plugins(&[slots[1]]).unwrap();
    anna.until("it runs again", |anna| {
        slots.iter().all(|slot| is_ready(anna, *slot))
    });
    assert_same_sound(&bounce(&mut anna), &with_knob, 1e-5);
    anna.undo(UndoScope::Everything).unwrap();
    anna.redo(UndoScope::Everything).unwrap();
    ben.open();
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &with_knob, 1e-5);
    assert!(ben.plugins.running().is_empty());
}

/// What somebody does who wants to change these notes.
fn take_over_notes(rig: &mut Rig, source: SourceId) -> Result<(), SessionError> {
    let slots = rig.editor().instruments_locking(source);
    rig.take_over_plugins(&slots)
}

#[test]
fn only_what_is_installed_and_not_in_use_can_be_taken_over() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    anna.share().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&effect());
    ben.join(&anna.sharing().invite.clone().unwrap());
    hear_the_same(&mut anna, &mut ben);
    let Clip { track, source, .. } = clip(&ben, song.chords);
    let owners = |rig: &Rig| -> Vec<_> {
        let slots = rig.project().slots(track).iter();
        slots.map(|slot| slot.owner).collect()
    };
    let hers = owners(&ben);

    // He would have the instrument without its effect, and nobody else would hear that.
    let error = ben
        .take_over_plugins(&[song.organ])
        .unwrap_err()
        .to_string();
    assert!(error.contains("Fake Gain on the same track"), "{error}");
    let gain = ben.project().slots(track)[1].id;
    let error = ben.take_over_plugins(&[gain]).unwrap_err().to_string();
    assert!(
        error.contains(concat!(
            "not installed on this ",
            moss_project_session::computer!()
        )),
        "{error}"
    );
    assert_eq!(owners(&ben), hers);

    // Without it, he can have the instrument. But not while she plays it.
    ben.bypass_plugin(gain, true).unwrap();
    agree(&mut anna, &mut ben);
    anna.select_track(Some(track));
    count_silently(&mut anna);
    anna.record().unwrap();
    until([&mut anna, &mut ben], "he sees it", |[_, ben]| {
        person(ben, "Anna").recording == Some(track)
    });
    let error = take_over_notes(&mut ben, source).unwrap_err().to_string();
    assert!(error.contains("Anna is recording"), "{error}");
    assert_eq!(owners(&ben), hers);
    anna.cancel_recording();
    until([&mut anna, &mut ben], "she is done", |[_, ben]| {
        person(ben, "Anna").recording.is_none()
    });
    take_over_notes(&mut ben, source).unwrap();
    let me = ben.editor().me();
    assert_eq!(owners(&ben), [Some(me), hers[1]]);
    assert_eq!(ben.editor().notes_locked_by(source), None);
    // One step.
    ben.undo(UndoScope::Edits).unwrap();
    assert_eq!(owners(&ben), hers);
}

/// After Ben has turned a knob: waits until that is in the project, and heard by
/// both.
fn hear_the_turn(anna: &mut Rig, ben: &mut Rig, slot: SlotId) -> Vec<f32> {
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    let old = state(anna);
    until([anna, ben], "the new setting is there", |[anna, _]| {
        state(anna) != old
    });
    hear_the_same(anna, ben)
}

#[test]
fn another_tempo_is_heard_by_both() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let (mut ben, _cable) = share(&mut anna);
    let before = hear_the_same(&mut anna, &mut ben);
    // He may do that, also without her instrument.
    ben.edit(|e| e.set_bpm(Bpm::new(150.0).unwrap())).unwrap();
    let faster = hear_the_same(&mut anna, &mut ben);
    assert!(faster.len() < before.len());
    // The voice stays as it was sung.
    assert_eq!(clip(&anna, song.voice).to_timeline(0), 0);
    ben.undo(UndoScope::Edits).unwrap();
    // The files of the old tempo are still there.
    agree(&mut anna, &mut ben);
    assert!(is_complete(&ben));
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &before, 1e-5);
}

// ---- listening together -----------------------------------------------------------------------

/// How far apart two people are, in milliseconds.
fn distance([a, b]: &[&mut Rig; 2]) -> f64 {
    let ticks = (a.playhead() - b.playhead()).abs();
    ticks / BEAT as f64 * 60_000.0 / a.project().bpm().get()
}

/// How much later or earlier one of them hears the same, in milliseconds.
fn delay([a, b]: &[Vec<f32>; 2]) -> f64 {
    const MOST: usize = 4_800;
    let a = &a[MOST..];
    let length = a.len().min(b.len()) - 2 * MOST;
    // In frames, to both sides.
    let best = (0..2 * MOST)
        .step_by(2)
        .min_by(|x, y| {
            let wrong = |shift: usize| difference(&a[..length], &b[shift..][..length]);
            wrong(*x).total_cmp(&wrong(*y))
        })
        .unwrap();
    let wrong = difference(&a[..length], &b[best..][..length]);
    assert!(wrong < 0.05 * peak(&a[..length]), "not the same: {wrong}");
    (best as f64 - MOST as f64).abs() / 2.0 / SAMPLE_RATE * 1e3
}

#[track_caller]
fn assert_together(a: &mut Rig, b: &mut Rig, from: Ticks, leader: &str, clock: &mut Clock) {
    support::wait_for_message([a, b], "the leader's play command", |rigs| {
        rigs.iter().all(|rig| {
            rig.transport().playing && rig.follow_state().leader == Some(person(rig, leader).id)
        })
    });
    let mut heard = [Vec::new(), Vec::new()];
    let step = Duration::from_millis(10);
    let range = (from + 200) as f64..(from + 2 * BAR) as f64;
    let mut played = Duration::ZERO;
    let mut listening = Duration::ZERO;
    while listening < Duration::from_millis(700) {
        assert!(played < support::LIMIT, "both should play from {from}");
        let listen = [&*a, &*b].iter().all(|rig| range.contains(&rig.playhead()));
        if listen {
            listening += step;
            let apart = distance(&[a, b]);
            assert!(apart < 50.0, "{apart} ms");
        }
        played += step;
        clock.advance(step);
        for (rig, samples) in [&mut *a, &mut *b].into_iter().zip(&mut heard) {
            let audio = rig.let_pass(step);
            if listen {
                samples.extend(audio);
            }
            rig.tick();
        }
    }
    let delay = delay(&heard);
    assert!(delay < 50.0, "{delay} ms");
    for rig in [a, b] {
        assert_eq!(rig.follow_state().leader, Some(person(rig, leader).id));
    }
}

#[test]
fn they_hear_it_at_the_same_time() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    let melody = (0..40).map(|beat| (beat, 50 + (7 * beat % 30) as u8));
    let melody: Vec<_> = melody.collect();
    add_region(&mut anna, track, 0, 10 * BAR, "Melody", &melody);
    let (mut ben, _cable) = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);

    let mut clock = Clock::start();
    anna.follow(true);
    ben.follow(true);
    anna.play_from(0);
    assert_together(&mut anna, &mut ben, 0, "Anna", &mut clock);
    // Ben wants to hear something else, and Anna hears it with him.
    ben.play_from(5 * BAR);
    assert_together(&mut anna, &mut ben, 5 * BAR, "Ben", &mut clock);
    anna.stop();
    until([&mut anna, &mut ben], "both have stopped", |rigs| {
        rigs.iter().all(|rig| !rig.transport().playing) && distance(rigs) < 1.0
    });

    // Anna plays for herself. Nothing happens at Ben's.
    anna.follow(false);
    anna.play_from(0);
    until([&mut anna, &mut ben], "she plays", |[anna, _]| {
        anna.playhead() > BEAT as f64
    });
    assert!(!ben.transport().playing && ben.playhead() > 5.0 * BAR as f64);
}

// ---- crashes ------------------------------------------------------------------------------------

#[test]
fn a_crash_of_a_plugin_is_not_heard_by_the_others() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let (mut ben, _cable) = share(&mut anna);
    let before = hear_the_same(&mut anna, &mut ben);

    anna.play_from(0);
    ben.play_from(0);
    let plugin = anna.plugins.running()[0].clone();
    plugin.crash();
    until([&mut anna, &mut ben], "the crash is told", |[anna, _]| {
        let status = anna.slot_state(song.organ).status;
        matches!(status, SlotStatus::Crashed(_))
    });
    drop(plugin);
    assert!(anna.notices().pop().unwrap().contains("Fake Organ"));
    assert!(anna.transport().playing && ben.transport().playing);
    anna.stop();
    ben.stop();
    // Anna hears the file now, too.
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &before, 1e-5);
    let heard = listen(&mut anna, BAR_TIME);
    assert_same_sound(&heard, &before[..heard.len()], 1e-5);

    // She can go on working, because what renders is another process.
    let source = clip(&anna, song.chords).source;
    anna.edit(|editor| editor.add_notes(source, &[note(3 * BEAT, BEAT, 52)]))
        .unwrap();
    let after = hear_the_same(&mut anna, &mut ben);
    assert!(difference(&before[..96_000 * 4], &after[..96_000 * 4]) > 0.01);

    anna.restart_plugin(song.organ).unwrap();
    anna.until("it is back", |session| is_ready(session, song.organ));
    assert_eq!(anna.plugins.running().len(), 2);
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &after, 1e-5);
}

#[test]
fn what_was_played_survives_a_crash_of_the_instrument() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let (track, slot) = ready_instrument(&mut anna, "Organ");
    anna.select_track(Some(track));
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    perform(&mut anna, &strike(0, 400, &[60]), BEAT_TIME);
    anna.plugin().crash();
    let silence = perform(&mut anna, &strike(100, 300, &[62]), BEAT_TIME);
    assert_eq!(peak(&silence[2_000..]), 0.0);
    assert!(anna.transport().recording, "it is only silent");
    // In the middle of it, she starts it again, and goes on.
    anna.restart_plugin(slot).unwrap();
    anna.until("it is back", |session| is_ready(session, slot));
    let heard = perform(&mut anna, &strike(100, 300, &[64]), BEAT_TIME);
    assert!(peak(&heard) > 0.02);
    anna.stop();
    let region = only_clip(&anna, track);
    assert_eq!(keys(&anna, region.source), [60, 62, 64]);
    assert!(peak(&listen(&mut anna, BEAT_TIME)) > 0.02);
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &to),
            false => drop(std::fs::copy(entry.path(), to).unwrap()),
        }
    }
}

/// The disk of Anna is as it is at this moment, in the middle of everything.
#[test]
fn the_copy_that_shares_crashes() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let (mut ben, cable) = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);
    // Not sent, and not received: there is no tick any more.
    ben.edit(|e| e.rename_clips(&[song.voice], "Verse"))
        .unwrap();
    ben.tick();
    std::thread::sleep(Duration::from_millis(100));
    anna.edit(|e| e.add_track(TrackKind::Audio, "Guitar", None))
        .unwrap();
    cable.cut();
    let disk = anna.folder().join("disk");
    let server = anna.folder().join("profile/server");
    copy_folder(&anna.song(), &disk.join("song"));
    copy_folder(&server, &disk.join("server"));

    ben.until("Ben is told", is_offline);
    let source = clip(&ben, song.chords).source;
    assert!(ben.editor().notes_locked_by(source).is_some());
    ben.edit(|e| e.mute_clips(&[song.chords], true)).unwrap();
    ben.tick();

    // What she does now is not on the disk that she finds later.
    anna.close();
    std::thread::sleep(Duration::from_millis(200));
    std::fs::remove_dir_all(anna.song()).unwrap();
    std::fs::remove_dir_all(&server).unwrap();
    std::fs::rename(disk.join("song"), anna.song()).unwrap();
    std::fs::rename(disk.join("server"), &server).unwrap();
    anna.open();
    cable.repair();
    hear_the_same(&mut anna, &mut ben);
    assert_eq!(clip(&anna, song.voice).name, "Verse");
    assert!(clip(&anna, song.chords).muted);
    assert_eq!(track_names(&ben), ["Organ", "Voice", "Guitar"]);
}

/// A minute of noise, which is 23 MB.
fn import_something_large(rig: &mut Rig) -> ClipId {
    let mut random = moss_project_model::demo::SplitMix64(1);
    let samples: Vec<f32> = (0..6_000_000)
        .map(|_| (random.next() >> 40) as f32 / (1 << 24) as f32 - 0.5)
        .collect();
    let path = rig.folder().join("Noise.wav");
    moss_media_files::write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("it is imported", |session| {
        session.project().clips().len() == 1 && session.jobs().is_empty()
    });
    rig.project().clips().next().unwrap().id
}

/// Waits until a part of a file has arrived.
fn in_the_middle_of_a_download(anna: &mut Rig, ben: &mut Rig) {
    until([anna, ben], "it is on its way", |[_, ben]| {
        let jobs = ben.jobs();
        let job = jobs.iter().find(|job| job.kind == JobKind::Receiving);
        job.is_some_and(|job| job.fraction.is_some_and(|done| (0.05..0.9).contains(&done)))
    });
}

#[test]
fn a_download_is_interrupted_in_every_way() {
    let mut anna = Rig::new("Anna");
    let noise = import_something_large(&mut anna);
    let expected = bounce(&mut anna);
    anna.share().unwrap();
    until_sent(&mut anna);
    let cable = Cable::to(&anna);
    cable.slow_down(true);
    let mut ben = Rig::without_project("Ben");
    ben.join(&cable.invite());

    // The network breaks down. Ben is told what is missing in a bounce.
    in_the_middle_of_a_download(&mut anna, &mut ben);
    cable.cut();
    ben.until("Ben is told", is_offline);
    assert_eq!(ben.region_sound(noise), Some(RegionSound::Loading));
    bounce(&mut ben);
    let notice = ben.notices().pop().unwrap();
    assert!(notice.contains("Noise"), "{notice}");
    cable.repair();

    // Anna quits. Her window does not wait for Ben.
    in_the_middle_of_a_download(&mut anna, &mut ben);
    let start = Instant::now();
    anna.close();
    assert!(start.elapsed() < Duration::from_secs(1));
    ben.until("Ben is told", is_offline);
    assert_ne!(ben.region_sound(noise), Some(RegionSound::UpToDate));
    anna.open();

    // Ben quits.
    in_the_middle_of_a_download(&mut anna, &mut ben);
    let start = Instant::now();
    ben.close();
    assert!(start.elapsed() < Duration::from_secs(1));
    ben.open();
    in_the_middle_of_a_download(&mut anna, &mut ben);

    cable.slow_down(false);
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &expected, 0.0);
    let incoming = std::fs::read_dir(ben.song().join("incoming")).unwrap();
    assert_eq!(incoming.count(), 0, "nothing is left over");
}

fn until_sent(rig: &mut Rig) {
    let start = Instant::now();
    rig.until("all is on the server", |session| {
        let is_sending = session
            .jobs()
            .iter()
            .any(|job| job.kind == JobKind::Sending);
        // It looks for files a moment after the project is shared.
        !is_sending && start.elapsed() > Duration::from_millis(500)
    });
}

// ---- at the wrong moment: alone ------------------------------------------------------------------

#[test]
fn undo_while_recording_notes_throws_away_the_recording_only() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let (track, _) = ready_instrument(&mut anna, "Organ");
    anna.select_track(Some(track));
    add_region(&mut anna, track, 0, BAR, "Verse", &[(0, 69)]);
    let before = (anna.project().clone(), anna.history());
    let sound = bounce(&mut anna);
    anna.set_cycle(Some((0, BAR)), true);

    // In the count-in, in the first pass, and in the second one, which already plays
    // what the first one has.
    for time in [BEAT_TIME, BAR_TIME + BEAT_TIME, 2 * BAR_TIME + BEAT_TIME] {
        anna.record().unwrap();
        perform(&mut anna, &strike(100, 200, &[50]), time - BEAT_TIME);
        perform(&mut anna, &strike(0, 200, &[52]), BEAT_TIME);
        // This key is still down.
        perform(&mut anna, &strike(0, 60_000, &[40]), BEAT_TIME);
        assert!(anna.held_keys().eq([40]));
        assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "Record");
        assert!(anna.held_keys().eq([40]));
        let transport = anna.transport();
        assert!(!transport.recording && !transport.playing);
        assert!(anna.recording().is_empty());
        assert_eq!((anna.project().clone(), anna.history()), before);
        let heard = perform(&mut anna, &[], BAR_TIME);
        assert_eq!(peak(&heard[96_000..]), 0.0, "the key does not hang");
        inject(
            &anna,
            Message::NoteOff {
                key: 40,
                velocity: 0,
            },
        );
        assert_same_sound(&listen(&mut anna, BAR_TIME), &sound, 1e-5);
        assert!(anna.held_keys().next().is_none());
    }

    // The next time, it is the edit before.
    assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "New Region");
    assert!(clips(&anna, track).is_empty());
    anna.redo(UndoScope::Edits).unwrap();
    // And she tries again.
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    perform(&mut anna, &strike(600, 200, &[57]), BAR_TIME / 2);
    anna.stop();
    let region = only_clip(&anna, track);
    assert_eq!(keys(&anna, region.source), [57, 69]);
}

#[test]
fn undo_while_recording_a_voice_brings_the_old_one_back() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let mut singer = Singer::new(&mut anna);
    let track = add_voice_track(&mut anna);
    anna.record().unwrap();
    singer.sing(&mut anna, 2 * BAR_TIME);
    anna.stop();
    singer.wait(&mut anna);
    let before = (track_names(&anna), clips(&anna, track));
    let sound = bounce(&mut anna);

    for is_stopped in [false, true] {
        anna.stop();
        anna.record().unwrap();
        singer.sing(&mut anna, BAR_TIME + BEAT_TIME);
        if is_stopped {
            // The file is still being written.
            anna.stop();
        }
        assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "Record");
        assert!(!anna.transport().playing);
        singer.sing(&mut anna, Duration::from_millis(100));
        let start = Instant::now();
        anna.until("nothing comes late", |_| {
            start.elapsed() > Duration::from_millis(100)
        });
        assert_eq!((track_names(&anna), clips(&anna, track)), before);
        let heard = listen(&mut anna, BAR_TIME - BEAT_TIME);
        assert_same_sound(&heard, &sound[..heard.len()], 1e-5);
    }
    assert_eq!(anna.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(clips(&anna, track).is_empty());
}

#[test]
fn a_bounce_during_a_recording_has_the_old_take() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let mut singer = Singer::new(&mut anna);
    let track = add_voice_track(&mut anna);
    anna.record().unwrap();
    singer.sing(&mut anna, 3 * BAR_TIME);
    anna.stop();
    singer.wait(&mut anna);
    let sound = bounce(&mut anna);
    assert!(peak(&sound) > 0.1);

    anna.stop();
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME + BEAT_TIME);
    assert_eq!(anna.recording()[0].track, track);
    let meanwhile = bounce(&mut anna);
    assert!(anna.transport().recording);
    assert_same_sound(&meanwhile, &sound, 0.0);
}

#[test]
fn what_is_down_since_before_the_stop_is_not_recorded() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let (track, _) = ready_instrument(&mut anna, "Organ");
    anna.select_track(Some(track));
    anna.play();
    let mut score = pedal(50, true);
    score.extend(strike(100, 60_000, &[60]));
    perform(&mut anna, &score, BEAT_TIME);
    anna.stop();
    let heard = perform(&mut anna, &[], BEAT_TIME);
    assert_eq!(peak(&heard[24_000..]), 0.0, "stopping lets go of it");
    // This one is heard, from the start of the recording on.
    perform(&mut anna, &strike(0, 60_000, &[64]), BEAT_TIME);
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME + BEAT_TIME);
    anna.stop();
    let region = only_clip(&anna, track);
    assert_eq!(keys(&anna, region.source), [64]);
    assert!(anna.project().controls(region.source).is_empty());
}

#[test]
fn a_key_is_let_go_when_somebody_else_stops() {
    let mut anna = Rig::new("Anna");
    let (mut ben, _cable) = share(&mut anna);
    let track = ben.edit(|e| e.add_track(TrackKind::Instrument, "Lead", None));
    let track = track.unwrap();
    let slot = ben.insert_plugin(track, synth(), None).unwrap();
    ben.until("his synth is ready", |session| is_ready(session, slot));
    ben.select_track(Some(track));
    agree(&mut anna, &mut ben);
    for rig in [&mut anna, &mut ben] {
        rig.follow(true);
    }
    anna.play_from(0);
    until([&mut anna, &mut ben], "both play", |rigs| {
        rigs.iter().all(|rig| rig.transport().playing)
    });
    // A key is down in each moment, also in the one in which Ben hears of the stop.
    // The first goes down before it, because the stop can reach him at once.
    let mut pressed = (40..100).cycle();
    let mut press = |ben: &Rig| {
        let (key, velocity) = (pressed.next().unwrap(), 100);
        inject(ben, Message::NoteOn { key, velocity });
    };
    press(&ben);
    anna.stop();
    until([&mut anna, &mut ben], "Ben stops", |[_, ben]| {
        let has_stopped = !ben.transport().playing;
        if !has_stopped {
            press(ben);
        }
        has_stopped
    });
    ben.follow(false);
    ben.record().unwrap();
    ben.play_for(BAR_TIME + BEAT_TIME);
    ben.stop();
    let clips = clips(&ben, track);
    let mut notes = clips.iter().flat_map(|clip| keys(&ben, clip.source));
    assert_eq!(notes.next(), None, "nothing was played");
}

#[test]
fn stopping_twice_goes_back_and_keeps_the_recording() {
    let mut anna = Rig::new("Anna");
    let mut singer = Singer::new(&mut anna);
    let (keys_track, _) = ready_instrument(&mut anna, "Organ");
    anna.select_track(Some(keys_track));
    anna.seek(BAR);
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    perform(&mut anna, &strike(0, 300, &[60]), BEAT_TIME);
    anna.stop();
    anna.stop();
    assert_eq!(anna.playhead(), 0.0);
    anna.stop();
    let region = only_clip(&anna, keys_track);
    assert_eq!((region.start, region.end()), (BAR, 2 * BAR));

    let voice_track = add_voice_track(&mut anna);
    anna.seek(BAR);
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME);
    let sung = singer.sing(&mut anna, BAR_TIME);
    anna.stop();
    // The file is not complete yet.
    anna.stop();
    assert_eq!(anna.playhead(), 0.0);
    let error = anna.record().unwrap_err().to_string();
    assert!(error.contains("Try again"), "{error}");
    let copy = anna.folder().join("Copy.moss");
    assert!(anna.save_as(&copy).is_err());
    singer.wait(&mut anna);
    let voice = only_clip(&anna, voice_track);
    assert_eq!(voice.start, BAR);
    assert!((voice.end() - 2 * BAR).abs() < 1_000);
    anna.until("the voice is loaded", is_complete);
    // Everything as it was when she sang, also the clicks.
    anna.set_metronome(true);
    let heard = &listen(&mut anna, 2 * BAR_TIME)[2 * 96_000..];
    anna.set_metronome(false);
    let part = 400..2 * 95_000;
    assert_same_sound(&sung[part.clone()], &heard[part], 1e-4);

    // Only the count-in.
    let before = anna.project().clone();
    anna.select_track(Some(keys_track));
    for is_armed in [false, true] {
        anna.arm_track(voice_track, is_armed);
        anna.record().unwrap();
        singer.sing(&mut anna, BEAT_TIME);
        anna.stop();
        anna.stop();
        singer.wait(&mut anna);
        assert_eq!(anna.project(), &before);
    }
}

/// Plugins that start when the test wants it.
#[derive(Default)]
struct SlowPlugins {
    fakes: FakePlugins,
    may_start: Rc<Cell<bool>>,
}

impl PluginHost for SlowPlugins {
    fn installed(&self) -> Vec<moss_project_model::Device> {
        self.fakes.installed()
    }

    fn is_installed(&self, plugin: &moss_project_model::Device) -> bool {
        self.fakes.is_installed(plugin)
    }

    fn load(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let may_start = self.may_start.clone();
        let mut loading = self.fakes.load(plugin, config, offline);
        Box::pin(future::poll_fn(move |context| match may_start.get() {
            true => loading.as_mut().poll(context),
            false => std::task::Poll::Pending,
        }))
    }
}

#[test]
fn closing_while_a_plugin_loads_loses_nothing() {
    let host = Rc::new(SlowPlugins::default());
    host.may_start.set(true);
    let mut anna = Rig::with_plugins("Anna", host.clone());
    let (track, slot) = anna.add_instrument("Organ");
    add_region(&mut anna, track, 0, BAR, "Verse", &[(0, 60), (2, 64)]);
    anna.until("it is ready", |session| is_ready(session, slot));
    host.fakes.running()[0].turn_knob(77);
    let expected = bounce(&mut anna);
    let project = anna.project().clone();

    host.may_start.set(false);
    for _ in 0..3 {
        anna.open();
        anna.tick();
        assert_eq!(anna.slot_state(slot).status, SlotStatus::Loading);
        assert_eq!(host.fakes.running().len(), 1);
        // Everything that can wait for the plugin does.
        anna.open_plugin_window(slot).unwrap();
        anna.select_track(Some(track));
        anna.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 100,
        });
        let path = anna.folder().join("Never.wav");
        anna.bounce(&path, BounceRange::Song, Format::Pcm24)
            .unwrap();
        anna.render_track(track).unwrap();
        anna.play();
        anna.play_for(Duration::from_millis(50));
        let start = Instant::now();
        anna.close();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(host.fakes.running().is_empty(), "nobody is left");
        assert!(!path.exists());
        anna.open();
    }
    host.may_start.set(true);
    assert_eq!(anna.project(), &project);
    anna.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(host.fakes.running()[0].knob(), 77);
    assert_same_sound(&bounce(&mut anna), &expected, 0.0);
}

#[test]
fn closing_in_the_middle_of_a_recording_keeps_it() {
    let mut anna = Rig::new("Anna");
    let mut singer = Singer::new(&mut anna);
    let (keys_track, _) = ready_instrument(&mut anna, "Organ");
    anna.select_track(Some(keys_track));
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    // The key is still down.
    perform(&mut anna, &strike(100, 60_000, &[60]), BEAT_TIME);
    anna.open();
    let region = only_clip(&anna, keys_track);
    let notes = anna.project().notes(region.source);
    assert!((notes[0].length - BEAT * 4 / 5).abs() < 800, "{notes:?}");

    singer.microphone = anna.use_offline_input(1);
    let voice_track = add_voice_track(&mut anna);
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME + BEAT_TIME);
    anna.open();
    let voice = only_clip(&anna, voice_track);
    assert_eq!(voice.start, 0);
    assert!((voice.length - BEAT).abs() < 1_500, "{voice:?}");
    assert!(anna.interrupted_recordings().is_empty());
}

#[test]
fn deleting_the_track_that_is_recorded_does_not_lose_the_take() {
    let mut anna = Rig::new("Anna");
    count_silently(&mut anna);
    let mut singer = Singer::new(&mut anna);
    let (track, _) = ready_instrument(&mut anna, "Organ");
    add_region(&mut anna, track, 2 * BAR, BAR, "Verse", &[(0, 69)]);
    let verse = only_clip(&anna, track);
    anna.select_track(Some(track));
    anna.record().unwrap();
    perform(&mut anna, &[], BAR_TIME);
    perform(&mut anna, &strike(0, 300, &[60]), BEAT_TIME);
    anna.edit(|editor| editor.delete_tracks(&[track])).unwrap();
    perform(&mut anna, &strike(0, 300, &[62]), BEAT_TIME);
    assert!(anna.transport().recording);
    anna.stop();
    anna.tick();
    let tracks = anna.project().tracks_in_order();
    let [new] = &tracks[..] else {
        panic!("{tracks:?}");
    };
    let new = new.id;
    assert_ne!(new, track);
    assert_eq!(track_names(&anna), ["Organ"]);
    let region = only_clip(&anna, new);
    assert_eq!(keys(&anna, region.source), [60, 62]);
    // Both steps can be taken back, and the old track plays again.
    anna.undo(UndoScope::Edits).unwrap();
    assert_eq!(anna.project().track_count(), 0);
    anna.undo(UndoScope::Edits).unwrap();
    assert_eq!(only_clip(&anna, track), verse);
    let slot = anna.project().instrument(track).unwrap().id;
    anna.until("it is back", |session| is_ready(session, slot));
    assert!(peak(&listen(&mut anna, 3 * BAR_TIME)) > 0.05);

    let voice_track = add_voice_track(&mut anna);
    anna.stop();
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME);
    let mut sung = singer.sing(&mut anna, BEAT_TIME);
    anna.edit(|editor| editor.delete_tracks(&[voice_track]))
        .unwrap();
    sung.extend(singer.sing(&mut anna, BEAT_TIME));
    anna.stop();
    singer.wait(&mut anna);
    assert_eq!(track_names(&anna), ["Organ", "Voice"]);
    anna.until("the voice is loaded", is_complete);
    let heard = listen(&mut anna, 2 * BEAT_TIME);
    let part = 400..2 * 47_000;
    assert_same_sound(&sung[part.clone()], &heard[part], 1e-4);
}

// ---- at the wrong moment: together -----------------------------------------------------------------

#[test]
fn a_track_that_somebody_deletes_while_it_is_recorded() {
    let mut anna = Rig::new("Anna");
    ready_instrument(&mut anna, "Organ");
    let (mut ben, _cable) = share(&mut anna);
    let mut singer = Singer::new(&mut ben);
    let track = add_voice_track(&mut ben);
    agree(&mut anna, &mut ben);
    ben.record().unwrap();
    singer.sing(&mut ben, BAR_TIME + BEAT_TIME);
    anna.edit(|editor| editor.delete_tracks(&[track])).unwrap();
    until([&mut anna, &mut ben], "Ben's track is gone", |[_, ben]| {
        ben.project().track(track).is_none()
    });
    assert!(ben.transport().recording);
    singer.sing(&mut ben, BEAT_TIME);
    ben.stop();
    singer.wait(&mut ben);
    hear_the_same(&mut anna, &mut ben);
    assert_eq!(track_names(&anna), ["Organ", "Voice"]);

    // Anna sees what she has done.
    anna.undo(UndoScope::Edits).unwrap();
    hear_the_same(&mut anna, &mut ben);
    assert_eq!(anna.project().track_count(), 3);
    assert!(clips(&ben, track).is_empty());
    ben.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(anna.project().clips().len(), 0);
}

#[test]
fn one_deletes_the_region_that_the_other_one_edits() {
    let mut anna = Rig::new("Anna");
    let song = anna_makes_a_song(&mut anna);
    let (mut ben, _cable) = share(&mut anna);
    let before = hear_the_same(&mut anna, &mut ben);

    // At the same moment: nobody has seen yet what the other one does.
    anna.edit(|e| e.delete_clips(&[song.voice])).unwrap();
    let target = ClipTarget {
        clip: song.voice,
        track: song.voice_track,
        start: 3 * BAR,
    };
    ben.edit(|e| e.move_clips(&[target])).unwrap();
    agree(&mut anna, &mut ben);
    assert!(anna.project().clip(song.voice).is_none());
    // Ben's window may still show it.
    let error = ben.edit(|e| e.mute_clips(&[song.voice], true)).unwrap_err();
    assert!(matches!(error, EditError::NoSuchClip(_)), "{error}");
    // Nothing of what Ben has done is lost when it comes back.
    anna.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(clip(&ben, song.voice).start, 3 * BAR);
    ben.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &before, 1e-5);

    // Ben deletes the region whose notes Anna changes.
    let source = clip(&anna, song.chords).source;
    ben.edit(|e| e.delete_clips(&[song.chords])).unwrap();
    anna.edit(|e| e.add_notes(source, &[note(BEAT, BEAT, 52)]))
        .unwrap();
    hear_the_same(&mut anna, &mut ben);
    assert!(anna.project().clip(song.chords).is_none());
    ben.undo(UndoScope::Edits).unwrap();
    let after = hear_the_same(&mut anna, &mut ben);
    assert!(keys(&ben, source).contains(&52));
    assert!(difference(&before[..2 * 96_000], &after[..2 * 96_000]) > 0.01);

    // Anna deletes what Ben cuts in two. The second half is new, so it stays.
    let split = |rig: &mut Rig| {
        let halves = rig.edit(|e| e.split_clips(&[song.voice], BAR));
        halves.unwrap()[0]
    };
    anna.edit(|e| e.delete_clips(&[song.voice])).unwrap();
    a_moment_later();
    let half = split(&mut ben);
    hear_the_same(&mut anna, &mut ben);
    assert!(anna.project().clip(song.voice).is_none());
    assert_eq!(clip(&anna, half).start, BAR);
    ben.undo(UndoScope::Edits).unwrap();
    anna.undo(UndoScope::Edits).unwrap();
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &after, 1e-5);

    // One after the other: the undo of a half would take the rest of the voice away.
    split(&mut ben);
    agree(&mut anna, &mut ben);
    anna.edit(|e| e.delete_clips(&[song.voice])).unwrap();
    agree(&mut anna, &mut ben);
    let error = ben.undo(UndoScope::Edits).unwrap_err();
    assert!(matches!(error, EditError::UndoBlocked { .. }), "{error}");
    assert!(error.to_string().contains("Anna"), "{error}");
    anna.undo(UndoScope::Edits).unwrap();
    assert_same_sound(&hear_the_same(&mut anna, &mut ben), &after, 1e-5);
}

#[test]
fn nobody_stops_the_recording_of_somebody_else() {
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Organ");
    add_region(&mut anna, track, 0, 8 * BAR, "Verse", &[(0, 60), (9, 64)]);
    let voice_track = add_voice_track(&mut anna);
    let (mut ben, _cable) = share(&mut anna);
    agree(&mut anna, &mut ben);
    let mut singer = Singer::new(&mut anna);
    anna.follow(true);
    ben.follow(true);
    anna.record().unwrap();
    singer.sing(&mut anna, BAR_TIME + BEAT_TIME);
    // Ben plays something else, changes the tempo, takes away the notes that she
    // hears, undoes what he can, and goes.
    ben.play_from(5 * BAR);
    ben.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    ben.edit(|e| e.delete_tracks(&[track])).unwrap();
    until([&mut anna, &mut ben], "Anna has got it", |[anna, _]| {
        anna.project().bpm().get() == 90.0 && anna.project().track(track).is_none()
    });
    ben.stop();
    ben.undo(UndoScope::Edits).unwrap();
    ben.undo(UndoScope::Edits).unwrap();
    until(
        [&mut anna, &mut ben],
        "Anna has got that, too",
        |[anna, _]| anna.project().bpm().get() == 120.0 && anna.project().track(track).is_some(),
    );
    ben.close();
    assert!(anna.transport().recording);
    singer.sing(&mut anna, BEAT_TIME);
    let end = anna.playhead() as Ticks;
    assert!(
        (BEAT..5 * BAR).contains(&end),
        "she is not where Ben was: {end}"
    );
    anna.stop();
    singer.wait(&mut anna);
    let voice = only_clip(&anna, voice_track);
    assert_eq!(voice.start, 0);
    assert!((voice.length - end).abs() < 1_000, "{voice:?}, not {end}");
}

#[test]
fn both_record_on_the_same_track_at_the_same_time() {
    let mut anna = Rig::new("Anna");
    let track = add_voice_track(&mut anna);
    let (mut ben, _cable) = share(&mut anna);
    ben.arm_track(track, true);
    let mut singers = [Singer::new(&mut anna), Singer::new(&mut ben)];
    // So that they do not sing the same.
    singers[1].sung = 1_000_000;
    anna.record().unwrap();
    ben.record().unwrap();
    for _ in 0..6 {
        singers[0].sing(&mut anna, BEAT_TIME);
        singers[1].sing(&mut ben, BEAT_TIME);
    }
    anna.stop();
    singers[0].wait(&mut anna);
    singers[1].sing(&mut ben, BEAT_TIME);
    ben.stop();
    singers[1].wait(&mut ben);
    hear_the_same(&mut anna, &mut ben);
    // Ben was ready after Anna, so his is another take of her region.
    let voice = only_clip(&anna, track);
    let folder = anna.project().takes_of(&voice).unwrap();
    let authors: Vec<_> = folder.takes.iter().map(|take| take.author).collect();
    assert_eq!(authors, [anna.editor().me(), ben.editor().me()]);
    // She cannot take it away from under him. He can take back his own one.
    let error = anna.undo(UndoScope::Edits).unwrap_err().to_string();
    assert!(error.contains("Ben"), "{error}");
    ben.undo(UndoScope::Edits).unwrap();
    hear_the_same(&mut anna, &mut ben);
    let voice = only_clip(&anna, track);
    let recording = anna.project().recording(voice.source).unwrap();
    assert!(voice.chosen.is_none());
    assert_eq!(recording.author, anna.editor().me());
    anna.undo(UndoScope::Edits).unwrap();
    assert!(clips(&anna, track).is_empty());
}

#[test]
fn who_closes_right_after_joining_gets_the_rest_later() {
    let mut anna = Rig::new("Anna");
    anna_makes_a_song(&mut anna);
    let (_, cable) = share(&mut anna);
    let mut cleo = Rig::without_project("Cleo");
    cleo.join(&cable.invite());
    cleo.close();
    cleo.open();
    cleo.tick();
    cleo.close();
    cleo.open();
    cleo.plugins.uninstall(&instrument());
    hear_the_same(&mut anna, &mut cleo);
}

#[test]
fn region_parameters_reach_the_same_frame_live_in_a_bounce_and_for_ben() {
    use moss_project_model::{ControlKind, NewControl};
    let mut anna = Rig::new("Anna");
    let (track, _) = ready_instrument(&mut anna, "Keys");
    let first = anna.insert_plugin(track, effect(), None).unwrap();
    anna.bypass_plugin(first, true).unwrap();
    let gain = anna.insert_plugin(track, effect(), None).unwrap();
    anna.until("gain", |s| is_ready(s, gain));
    let region = add_region(
        &mut anna,
        track,
        0,
        BAR,
        "Keys",
        &[(0, 69), (1, 69), (2, 69)],
    );
    let source = clip(&anna, region).source;
    let kind = ControlKind::Parameter {
        plugin: moss_project_model::PluginKey::Vst3(effect().class_id),
        nth: 1,
        parameter: 7,
    };
    let point = |tick, amount| NewControl::new(tick, kind, amount);
    let points = [
        point(0, 0.0),
        point(BEAT, 1.0),
        point(2 * BEAT, 1.0),
        point(2 * BEAT + 1, 0.0),
    ];
    anna.edit(|e| e.add_controls(source, &points)).unwrap();
    let live = listen(&mut anna, BAR_TIME);
    let bounced = bounce(&mut anna);
    anna.render_track(track).unwrap();
    anna.until("the render is published", |s| {
        s.project().versions_of(source).next().is_some()
    });
    anna.save().unwrap();
    // Give Ben exactly the shared parts, leaving his identity and plug-ins local.
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&instrument());
    ben.plugins.uninstall(&effect());
    std::fs::create_dir_all(ben.song().join("files")).unwrap();
    std::fs::copy(
        anna.song().join("changes.log"),
        ben.song().join("changes.log"),
    )
    .unwrap();
    for file in std::fs::read_dir(anna.song().join("files")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), ben.song().join("files").join(file.file_name())).unwrap();
    }
    ben.open();
    assert_ne!(anna.editor().me(), ben.editor().me());
    ben.until("the published file is ready", is_complete);
    assert_same_sound(&bounced, &bounce(&mut ben), 1e-5);
    for samples in [&live, &bounced] {
        assert!(peak(&samples[..2 * 1000]) > 0.04);
        assert!(peak(&samples[2 * 24000..2 * 48000]) < 1e-6);
        assert!(peak(&samples[2 * 48010..2 * 49000]) > 0.04);
    }
    assert_same_sound(&live, &bounced, 1e-5);
    // Ben can turn his own effect but cannot write into Anna's region.
    let mut own = effect();
    own.class_id = [5; 16];
    let slot = ben.insert_plugin(track, own, None).unwrap();
    ben.until("Ben's effect", |s| is_ready(s, slot));
    ben.set_automation_mode(&[track], moss_project_session::AutomationMode::Touch);
    ben.play();
    ben.play_for(Duration::from_millis(50));
    ben.set_plugin_parameter(slot, 7, 0.25).unwrap();
    ben.play_for(Duration::from_millis(650));
    assert_eq!(
        ben.notices()
            .iter()
            .filter(|n| n.contains("belongs to Anna"))
            .count(),
        1
    );
    assert_eq!(
        ben.project().controls(source),
        anna.project().controls(source)
    );
    anna.play_from(BEAT);
    assert!(peak(&anna.play_for(Duration::from_millis(250))) < 1e-6);
    anna.seek(2 * BEAT);
    assert!(peak(&anna.play_for(Duration::from_millis(250))) > 0.04);
}

/// Cmd-Z does what it can, and the window says what is not as it was.
#[test]
fn the_window_says_why_an_undo_leaves_something_out() {
    let mut rig = Rig::new("Anna");
    let delete = |rig: &mut Rig| {
        let start = rig.history().len();
        rig.edit(|e| {
            let section = e.add_song_section("Verse", BAR)?;
            let marker = e.add_marker(BEAT, "Drop")?;
            e.delete_markers(&[marker])?;
            // Her Cmd-Z does not undo what an agent has done.
            e.set_agent(Some(Agent {
                name: "Band".to_owned(),
                task: 1,
            }));
            e.remove_song_sections(&[section])?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();
        rig.history()[start + 2].id
    };
    let is_told = |rig: &mut Rig, start: &str| {
        rig.tick();
        let mut notices = rig.notices().into_iter();
        notices.any(|it| it.starts_with(start) && it.contains("Band, for You removed its section"))
    };
    delete(&mut rig);
    let label = rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(label, "Delete Marker");
    assert!(is_told(&mut rig, "Undo Delete Marker: Restored"));
    let id = delete(&mut rig);
    rig.undo_changes(&[id]).unwrap();
    assert!(is_told(&mut rig, "Restored"));
}

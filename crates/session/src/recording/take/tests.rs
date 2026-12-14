//! How a complete file becomes regions, next to those that are there.

use moss_engine::{Engine, Plan};
use moss_model::{Bpm, Clip, Person, PersonId, TICKS_PER_QUARTER, Ticks};

use super::*;
use crate::support::{LIMIT, TempFolder};

const BAR: Ticks = 4 * TICKS_PER_QUARTER;
/// Of a bar at 120 bpm.
const BAR_FRAMES: u64 = 96_000;

fn editor() -> (Editor, TrackId) {
    let me = Person {
        id: PersonId::generate(),
        name: "Anna".into(),
        colour: None,
    };
    let mut editor = Editor::in_memory(me);
    let track = editor.add_track(TrackKind::Audio, "Voice", None);
    (editor, track.unwrap())
}

/// Recorded from `from` on, without a count-in.
fn written(track: TrackId, from: Ticks, frames: u64) -> Written {
    let mut facts = Facts::of_lost_file(48_000.0, Bpm::default());
    facts.track = track;
    facts.from = from;
    facts.segments[0].tick = from as f64;
    Written {
        file: FileHash([7; 32]),
        frames,
        facts,
        lost: 0,
        was_unplugged: false,
    }
}

/// An older recording.
fn add_old(editor: &mut Editor, track: TrackId, start: Ticks, bars: u64) -> ClipId {
    let recording = NewRecording {
        file: FileHash([1; 32]),
        frames: bars * BAR_FRAMES,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    (editor.add_recording(track, recording, start, start, "Old")).unwrap()
}

fn clip(editor: &Editor, id: ClipId) -> Clip {
    editor.project().clip(id).unwrap().clone()
}

/// What is heard on the track: from, to, and whether it is new.
fn heard(editor: &Editor, track: TrackId) -> Vec<(Ticks, Ticks, bool)> {
    let spans = editor.project().audio_spans(track).into_iter();
    spans
        .map(|span| (span.start, span.end, span.file.0[0] == 7))
        .collect()
}

#[test]
fn the_new_recording_is_heard_where_it_covers_old_ones() {
    let (mut editor, track) = editor();
    let before = add_old(&mut editor, track, 0, 2);
    let inside = add_old(&mut editor, track, 2 * BAR, 1);
    let beyond = add_old(&mut editor, track, 3 * BAR, 4);
    let is_there = land(&mut editor, &written(track, BAR, 4 * BAR_FRAMES));
    assert!(is_there.unwrap());
    let expected = [
        (0, BAR, false),
        (BAR, 5 * BAR, true),
        (5 * BAR, 7 * BAR, false),
    ];
    assert_eq!(heard(&editor, track), expected);
    assert!(!clip(&editor, before).muted);
    assert!(clip(&editor, inside).muted && clip(&editor, beyond).muted);
}

#[test]
fn stopping_a_little_late_does_not_cut_the_next_region() {
    let (mut editor, track) = editor();
    let next = add_old(&mut editor, track, 2 * BAR, 2);
    land(&mut editor, &written(track, 0, 2 * BAR_FRAMES + 30_000)).unwrap();
    assert_eq!(clip(&editor, next).length, 2 * BAR);
    let expected = [(0, 2 * BAR, true), (2 * BAR, 4 * BAR, false)];
    assert_eq!(heard(&editor, track), expected);
}

#[test]
fn a_region_that_ends_where_the_recording_does_is_not_split() {
    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, BAR, 1);
    // Some frames less than the old one.
    land(&mut editor, &written(track, 0, 2 * BAR_FRAMES - 10)).unwrap();
    assert!(clip(&editor, old).muted);
    assert_eq!(editor.project().clips_on(track).count(), 2);
}

#[test]
fn a_loop_under_a_recording_is_silent() {
    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, BAR, 1);
    let until = moss_model::Loop::Until(6 * BAR);
    editor.loop_clips(&[old], until).unwrap();
    land(&mut editor, &written(track, 0, 4 * BAR_FRAMES)).unwrap();
    assert_eq!(heard(&editor, track), [(0, 4 * BAR, true)]);
    editor.undo(moss_model::UndoScope::Edits).unwrap();
    assert_eq!(editor.project().clips_on(track).count(), 1);
    assert!(!clip(&editor, old).muted);
}

#[test]
fn a_file_without_music_changes_nothing() {
    let (mut editor, track) = editor();
    let mut written = written(track, BAR, BAR_FRAMES / 2);
    // Only half of the count-in.
    written.facts.segments[0].tick = 0.0;
    assert!(!land(&mut editor, &written).unwrap());
    assert_eq!(editor.project().clips_on(track).count(), 0);
}

/// A take of which nobody looks at the previews, and its microphone.
struct Forgotten {
    take: AudioTake,
    microphone: moss_engine::OfflineInput,
    engine: moss_engine::Engine,
    // Last, because the take writes into it.
    _folder: TempFolder,
}

impl Forgotten {
    fn new() -> Self {
        let engine = Engine::offline(Plan::default(), 48_000.0);
        let open = engine.open_offline_input(48_000.0, 1, Duration::ZERO);
        let (mut input, microphone) = open;
        let folder = TempFolder::new("take");
        let store = Store::open(folder.path().join("files")).unwrap();
        let facts = Facts::of_lost_file(48_000.0, Bpm::default());
        let take = AudioTake::start(folder.path(), vec![facts], &store, || {
            input.start_takes(&[moss_model::InputChannels::default()])
        });
        // The take ends without its input.
        std::mem::forget(input);
        Self {
            take: take.unwrap().remove(0),
            microphone,
            engine,
            _folder: folder,
        }
    }

    /// Sings for a moment, and waits longer than from one preview to the next.
    fn sing(&mut self) {
        (self.microphone).feed(&[0.1; 480], self.engine.host_time());
        std::thread::sleep(PREVIEW + Duration::from_millis(40));
    }
}

/// Waits for the thread of the take.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LIMIT, "waited for too long: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn only_one_preview_waits_while_nobody_looks() {
    let mut forgotten = Forgotten::new();
    forgotten.sing();
    let waiting = |it: &Forgotten| lock(&it.take.preview).as_ref().map(|it| it.0.clone());
    until("there is a preview", || waiting(&forgotten).is_some());
    let first = waiting(&forgotten).unwrap();
    for _ in 0..4 {
        forgotten.sing();
    }
    let second = waiting(&forgotten).unwrap();
    assert!(Arc::ptr_eq(&first, &second), "another copy for nobody");

    // The next one has everything.
    let take = &mut forgotten.take;
    take.look();
    let frames = |take: &AudioTake| take.peaks.as_ref().unwrap().frames();
    assert_eq!(frames(take), 480);
    until("all of it is shown", || {
        take.look();
        frames(take) == 5 * 480
    });
    // And when nothing is new, there is none.
    std::thread::sleep(2 * PREVIEW);
    assert!(waiting(&forgotten).is_none());
}

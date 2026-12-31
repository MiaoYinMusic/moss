//! How a complete file becomes regions, next to those that are there.

use moss_audio_engine::{Engine, Plan};
use moss_project_model::{
    Bpm, Choice, Clip, ClipId, NewRecording, Person, PersonId, TICKS_PER_QUARTER,
};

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
    let clips = land(&mut editor, &written(track, BAR, 4 * BAR_FRAMES));
    assert!(!clips.unwrap().is_empty());
    let expected = [
        (0, BAR, false),
        (BAR, 5 * BAR, true),
        (5 * BAR, 7 * BAR, false),
    ];
    assert_eq!(heard(&editor, track), expected);
    // All of them have it, and what they played before.
    for old in [before, inside, beyond] {
        let region = clip(&editor, old);
        let folder = editor.project().takes_of(&region).unwrap().clone();
        assert!(!region.muted && folder.takes.len() == 2);
        (editor.choose_take(old, Choice::Take(folder.takes[0].id))).unwrap();
    }
    let expected = [(0, 2), (2, 3), (3, 7)].map(|(from, to)| (from * BAR, to * BAR, false));
    assert_eq!(heard(&editor, track), expected);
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
fn the_punch_end_is_deliberate_even_just_inside_the_next_region() {
    use moss_project_model::OverlappingAudio;

    for mode in OverlappingAudio::ALL {
        let (mut editor, track) = editor();
        let old = add_old(&mut editor, track, BAR, 2);
        let end = BAR + BAR / 4;
        let mut take = written(track, 0, 2 * BAR_FRAMES);
        take.facts.punch = Some(Punch {
            left: 0,
            right: end,
        });
        take.facts.overlapping = mode;
        land(&mut editor, &take).unwrap();
        let region = clip(&editor, old);
        let expected = [(0, end, true), (end, 3 * BAR, false)];
        assert_eq!(heard(&editor, track), expected);
        match mode {
            OverlappingAudio::TakeFolder => {
                assert_eq!(editor.project().takes_of(&region).unwrap().takes.len(), 2);
                assert_eq!(editor.project().clips_on(track).count(), 1);
            }
            OverlappingAudio::NewRegion => {
                assert!(region.chosen.is_none());
                assert_eq!(region.start, BAR);
            }
        }
    }
}

#[test]
fn a_cycle_jump_inside_the_punch_also_sets_an_exact_end() {
    let (mut editor, track) = editor();
    add_old(&mut editor, track, BAR, 2);
    let end = BAR + BAR / 4;
    let mut take = written(track, 0, BAR_FRAMES * 5 / 4);
    // It was longer when the recording began.
    take.facts.cycle = Some((0, 2 * BAR));
    take.facts.punch = Some(Punch {
        left: 0,
        right: 2 * BAR,
    });
    let jump = Segment {
        frame: BAR_FRAMES * 5 / 4,
        tick: 0.,
        pass: 1,
        ..take.facts.segments[0]
    };
    take.facts.segments.push(jump);
    land(&mut editor, &take).unwrap();
    assert_eq!(
        heard(&editor, track),
        [(0, end, true), (end, 3 * BAR, false)]
    );
}

/// Of two passes through a `cycle` in a longer range, the second one goes on behind the cycle,
/// because somebody has switched it off, and stops there.
fn pass_through(take: &mut Written, cycle: Ticks, right: Ticks) {
    take.facts.cycle = Some((0, cycle));
    take.facts.punch = Some(Punch { left: 0, right });
    let jump = Segment {
        frame: BAR_FRAMES * cycle as u64 / BAR as u64,
        tick: 0.,
        pass: 1,
        ..take.facts.segments[0]
    };
    take.facts.segments.push(jump);
}

#[test]
fn an_early_stop_after_a_full_pass_keeps_the_next_region() {
    let (mut editor, track) = editor();
    let next = add_old(&mut editor, track, BAR, 2);
    let mut take = written(track, 0, BAR_FRAMES * 9 / 4);
    pass_through(&mut take, BAR, 4 * BAR);
    let found = land(&mut editor, &take).unwrap();
    assert!(!found.contains(&next));
    let region = clip(&editor, next);
    assert!(editor.project().takes_of(&region).is_none());
    assert_eq!(
        heard(&editor, track),
        [(0, BAR, true), (BAR, 3 * BAR, false)]
    );
}

/// As above, but this region has begun in the last beat of the cycle, and the first pass covers it
/// up to there.
#[test]
fn a_full_pass_is_heard_to_its_end_whatever_begins_in_it() {
    let (mut editor, track) = editor();
    let start = 2 * BAR - TICKS_PER_QUARTER;
    add_old(&mut editor, track, start, 4);
    let mut take = written(track, 0, BAR_FRAMES * (2 * 8 + 17) / 8);
    pass_through(&mut take, 2 * BAR, 6 * BAR);
    land(&mut editor, &take).unwrap();
    let end = 2 * BAR + BAR / 8;
    assert_eq!(
        heard(&editor, track),
        [(0, end, true), (end, start + 4 * BAR, false)]
    );
}

/// A loop cannot hold a take, and muting it would also silence what comes behind the range.
#[test]
fn an_early_stop_after_a_full_pass_leaves_the_rest_of_a_loop() {
    // It has just begun, or the recording goes on over it. In quarters of a bar.
    for (stop, end) in [(5, 4), (10, 10)] {
        let (mut editor, track) = editor();
        let old = add_old(&mut editor, track, BAR, 1);
        let until = moss_project_model::Loop::Until(8 * BAR);
        editor.loop_clips(&[old], until).unwrap();
        let mut take = written(track, 0, BAR_FRAMES * (4 + stop) / 4);
        pass_through(&mut take, BAR, 6 * BAR);
        land(&mut editor, &take).unwrap();
        let is_new = |at: Ticks| {
            let heard = heard(&editor, track).into_iter();
            let mut here = heard.filter(|(from, to, _)| (*from..*to).contains(&at));
            here.next().map(|(.., is_new)| is_new)
        };
        for quarter in 0..32 {
            let at = quarter * BAR / 4;
            assert_eq!(is_new(at), Some(quarter < end), "{stop}: at {quarter}");
        }
    }
}

/// The same if no pass is complete: nothing behind the place where it was stopped changes.
#[test]
fn an_early_stop_of_a_punch_leaves_the_rest_of_a_loop() {
    use moss_project_model::Loop;

    // It has just begun, or the recording goes on over it. In quarters of a bar.
    for (stop, end) in [(7, 4), (10, 10)] {
        for kind in ["until", "until next", "reversed", "stretched"] {
            let (mut editor, track) = editor();
            let bars = if kind.starts_with("until") { 1 } else { 7 };
            let old = add_old(&mut editor, track, BAR, bars);
            match kind {
                "until" => editor.loop_clips(&[old], Loop::Until(8 * BAR)).unwrap(),
                "until next" => {
                    editor.loop_clips(&[old], Loop::UntilNext).unwrap();
                    add_old(&mut editor, track, 8 * BAR, 1);
                }
                "reversed" => editor.set_region_reverse(&[old], true).unwrap(),
                _ => editor.stretch_from_edge(&[old], 1.1, false).unwrap(),
            }
            let before = clip(&editor, old);
            let mut take = written(track, 0, BAR_FRAMES * stop / 4);
            take.facts.punch = Some(Punch {
                left: 0,
                right: 6 * BAR,
            });
            let new = land(&mut editor, &take).unwrap();
            assert_eq!(clip(&editor, old), before, "{kind}, stopped at {stop}");
            assert!(!new.is_empty() && !new.contains(&old));
            for quarter in 0..32 {
                let at = quarter * BAR / 4;
                let heard = heard(&editor, track).into_iter();
                let mut here = heard.filter(|(from, to, _)| (*from..*to).contains(&at));
                let is_new = here.next().map(|(.., is_new)| is_new);
                assert_eq!(is_new, Some(quarter < end), "{kind}, {stop}: at {quarter}");
            }
        }
    }
}

#[test]
fn stopping_behind_the_end_of_an_older_cycle_is_still_stopping_late() {
    let (mut editor, track) = editor();
    let next = add_old(&mut editor, track, BAR, 2);
    let mut take = written(track, 0, BAR_FRAMES * 5 / 4);
    take.facts.cycle = Some((0, BAR));
    take.facts.punch = Some(Punch {
        left: 0,
        right: 2 * BAR,
    });
    let found = land(&mut editor, &take).unwrap();
    assert!(!found.contains(&next));
    assert_eq!(
        heard(&editor, track),
        [(0, BAR, true), (BAR, 3 * BAR, false)]
    );
}

#[test]
fn only_the_punch_and_its_crossfades_go_into_the_file() {
    let punch = Punch {
        left: 30,
        right: 40,
    };
    let segment = |frame, tick, pass| Segment {
        frame,
        tick,
        ticks_per_frame: 1.0,
        pass,
    };
    let first = segment(0, 0.25, 0);
    let mut facts = Facts::of_lost_file(100.0, Bpm::default());
    facts.from = punch.left;
    let still = Segment {
        ticks_per_frame: 0.0,
        ..segment(45, 35.0, 0)
    };
    let tail = |frame, pass| Segment {
        ticks_per_frame: 1e-9,
        ..segment(frame, 20.0, pass)
    };
    // At 100 Hz there are two frames on each side.
    for (segments, raw, expected) in [
        (vec![], 0..50, vec![]),
        (vec![first], 0..28, vec![]),
        (
            vec![first],
            0..50,
            vec![(28..42, Some(segment(7, 28.25, 0)))],
        ),
        (vec![first], 35..50, vec![(35..42, None)]),
        (vec![first], 42..50, vec![]),
        // The tail and the lead-in touch, or overlap.
        (
            vec![first, segment(40, 26.0, 1)],
            40..60,
            vec![(40..56, Some(segment(7, 26.0, 1)))],
        ),
        (
            vec![first, segment(40, 27.0, 1)],
            40..60,
            vec![(40..55, Some(segment(7, 27.0, 1)))],
        ),
        (vec![segment(12, 35.0, 0)], 0..10, vec![]),
        (
            vec![segment(12, 35.0, 0)],
            0..16,
            vec![(12..16, Some(segment(7, 35.0, 0)))],
        ),
        (
            vec![
                first,
                segment(32, 31.5, 0),
                still,
                segment(50, 50.0, 1),
                segment(70, 20.0, 2),
            ],
            20..90,
            vec![
                (28..32, Some(segment(7, 28.25, 0))),
                (32..43, Some(segment(11, 31.5, 0))),
                (70..72, Some(tail(22, 2))),
                (78..90, Some(segment(24, 28.0, 2))),
            ],
        ),
    ] {
        assert_eq!(parts(&segments, raw.clone(), 7, punch, &facts), expected);
        let mut file = 7;
        for frame in raw {
            let one = parts(&segments, frame..frame + 1, file, punch, &facts);
            let kept = expected.iter().find(|(range, _)| range.contains(&frame));
            if let Some((range, beginning)) = kept {
                let start = if frame == range.start {
                    *beginning
                } else {
                    None
                };
                assert_eq!(one, [(frame..frame + 1, start)]);
                file += 1;
            } else {
                assert!(one.is_empty());
            }
        }
    }
}

#[test]
fn a_region_that_ends_where_the_recording_does_is_not_split() {
    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, BAR, 1);
    // Some frames less than the old one.
    land(&mut editor, &written(track, 0, 2 * BAR_FRAMES - 10)).unwrap();
    assert_eq!(editor.project().clips_on(track).count(), 1);
    let region = clip(&editor, old);
    assert_eq!((region.start, region.end()), (0, 2 * BAR));
    let chosen = region.chosen.unwrap().choice;
    assert!(matches!(chosen, Choice::Take(_)), "no comp for some frames");
}

#[test]
fn a_loop_under_a_recording_is_silent() {
    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, BAR, 1);
    let until = moss_project_model::Loop::Until(6 * BAR);
    editor.loop_clips(&[old], until).unwrap();
    land(&mut editor, &written(track, 0, 4 * BAR_FRAMES)).unwrap();
    assert_eq!(heard(&editor, track), [(0, 4 * BAR, true)]);
    editor.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(editor.project().clips_on(track).count(), 1);
    assert!(!clip(&editor, old).muted);
}

#[test]
fn a_dropout_in_a_pass_makes_no_takes() {
    let (mut editor, track) = editor();
    let mut written = written(track, 0, 4 * BAR_FRAMES);
    let first = written.facts.segments[0];
    // The music has gone on for a beat, or comes back by a moment.
    for shift in [24_000.0, -480.0] {
        let tick = (2 * BAR) as f64 + shift * first.ticks_per_frame;
        let frame = 2 * BAR_FRAMES;
        written.facts.segments = vec![
            first,
            moss_audio_engine::Segment {
                frame,
                tick,
                ..first
            },
        ];
        land(&mut editor, &written).unwrap();
        let clips: Vec<_> = editor.project().clips_on(track).cloned().collect();
        assert_eq!(clips.len(), 2);
        assert!(clips.iter().all(|clip| clip.chosen.is_none()));
        editor.undo(moss_project_model::UndoScope::Edits).unwrap();
    }
}

#[test]
fn a_file_without_music_changes_nothing() {
    let (mut editor, track) = editor();
    let mut written = written(track, BAR, BAR_FRAMES / 2);
    // Only half of the count-in.
    written.facts.segments[0].tick = 0.0;
    assert_eq!(land(&mut editor, &written).unwrap(), []);
    assert_eq!(editor.project().clips_on(track).count(), 0);
}

/// A take of which nobody looks at the previews, and its microphone.
struct Forgotten {
    take: AudioTake,
    _input: moss_audio_engine::AudioInput,
    microphone: moss_audio_engine::OfflineInput,
    engine: moss_audio_engine::Engine,
    // Last, because the take writes into it.
    _folder: TempFolder,
}

impl Forgotten {
    fn new() -> Self {
        let engine = Engine::offline(Plan::default(), 48_000.0);
        let open = engine.open_offline_input(48_000.0, 2, Duration::ZERO);
        let (mut input, microphone) = open;
        let folder = TempFolder::new("take");
        let store = Store::open(folder.path().join("files")).unwrap();
        let facts = Facts::of_lost_file(48_000.0, Bpm::default());
        let channels = moss_project_model::InputChannels {
            first: 0,
            stereo: true,
        };
        let take = AudioTake::start(folder.path(), vec![facts], &store, || {
            input.start_takes(&[channels])
        });
        Self {
            take: take.unwrap().remove(0),
            _input: input,
            microphone,
            engine,
            _folder: folder,
        }
    }

    /// Sings for a moment, and waits longer than from one preview to the next.
    fn sing(&mut self) {
        let sound = [0.1, -0.2].repeat(480);
        (self.microphone).feed(&sound, self.engine.host_time());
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

/// They are copied again and again, and the Tracks area draws both channels together.
#[test]
fn a_preview_leaves_the_single_channels_out() {
    let mut forgotten = Forgotten::new();
    forgotten.sing();
    let take = &mut forgotten.take;
    until("there is a preview", || {
        take.look();
        take.peaks.is_some()
    });
    let peaks = take.peaks.as_ref().unwrap();
    assert!(!peaks.is_stereo());
    let (low, high) = peaks.range(0, 0..480);
    assert!((low + 0.2).abs() < 0.001 && (high - 0.1).abs() < 0.001);
}

#[test]
fn a_callback_between_stop_requests_cannot_split_a_pass() {
    let engine = Engine::offline(Plan::default(), 48_000.0);
    let (mut input, mut feed) = engine.open_offline_input(48_000.0, 2, Duration::ZERO);
    let folder = TempFolder::new("stop");
    let store = Store::open(folder.path().join("files")).unwrap();
    let facts = Facts::of_lost_file(48_000.0, Bpm::default());
    let channels = [0, 1].map(|first| moss_project_model::InputChannels {
        first,
        stereo: false,
    });
    let mut takes = AudioTake::start(folder.path(), vec![facts; 2], &store, || {
        input.start_takes(&channels)
    })
    .unwrap();
    let mut buffer = |n: u64| {
        feed.feed(
            &[0.1; 960],
            moss_audio_engine::host_time_from_nanos(n * 10_000_000_u64),
        )
    };
    buffer(0);
    // The main thread is preempted in the loop in Recording::stop.
    takes[0].stop(None);
    buffer(1);
    takes[1].stop(None);
    buffer(2);
    let end = Instant::now() + LIMIT;
    let frames: Vec<_> = takes
        .iter_mut()
        .map(|take| {
            assert!(take.wait(end));
            take.take_result().unwrap().unwrap().frames
        })
        .collect();
    assert_eq!(frames, [960, 960]);
}

#[test]
fn a_slow_writer_gets_the_last_silence_even_after_disconnect() {
    let engine = Engine::offline(Plan::default(), 48_000.0);
    let (mut input, mut feed) = engine.open_offline_input(1000.0, 2, Duration::ZERO);
    let channels =
        [false, true].map(|stereo| moss_project_model::InputChannels { first: 0, stereo });
    let mut takes = input.start_takes(&channels).unwrap();
    let mut samples = [0.0; 2000];
    let mut fast = 0;
    for n in 0..12 {
        feed.feed(
            &[0.25; 2000],
            moss_audio_engine::host_time_from_nanos(n * 1_000_000_000),
        );
        fast += takes[0].read(&mut samples);
    }
    feed.disconnect();
    let slow = &mut takes[1];
    assert_eq!(slow.handle().lost_frames(), 2000);
    let mut read = 0;
    loop {
        let count = slow.read(&mut samples);
        if count == 0 {
            break;
        }
        if read >= 10_000 {
            assert!(samples[..count].iter().all(|sample| *sample == 0.0));
        }
        read += count / 2;
    }
    assert_eq!(read, fast);
}

#[test]
fn a_writer_that_dies_cannot_hold_up_the_other_files() {
    let mut forgotten = Forgotten::new();
    forgotten.microphone.disconnect();
    let take = &mut forgotten.take;
    assert!(take.wait(Instant::now() + LIMIT));
    // As if the thread exited after closing the file but before sending the result.
    take.result = None;
    take.done = mpsc::channel().1;
    assert!(take.look());
    assert!(take.look());
    assert!(take.take_result().unwrap().is_err());
    assert!(take.wait(Instant::now()));
    assert!(take.take_result().unwrap().is_err());
}

#[test]
fn a_failed_create_does_not_remove_somebody_elses_file() {
    let folder = TempFolder::new("collision");
    let store = Store::open(folder.path().join("files")).unwrap();
    let engine = Engine::offline(Plan::default(), 48_000.0);
    let (mut input, _feed) = engine.open_offline_input(48_000.0, 2, Duration::ZERO);
    let facts = Facts::of_lost_file(48_000.0, Bpm::default());
    let mut occupied = PathBuf::new();
    let result = AudioTake::start(folder.path(), vec![facts; 2], &store, || {
        let notes = fs::read_dir(folder.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.path());
        let note = notes
            .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
            .max()
            .unwrap();
        occupied = note.with_extension("caf");
        fs::write(&occupied, b"another take").unwrap();
        input.start_takes(&[moss_project_model::InputChannels::default(); 2])
    });
    assert!(result.is_err());
    assert_eq!(fs::read(occupied).unwrap(), b"another take");
}

#[test]
fn a_take_shorter_than_one_tick_after_a_tempo_change_is_empty() {
    let (mut editor, track) = editor();
    let take = written(track, 0, 30);
    editor.set_bpm(Bpm::new(60.0).unwrap()).unwrap();
    assert_eq!(land(&mut editor, &take).unwrap(), []);
    assert!(editor.project().clips().next().is_none());
}

/// It lasts as long as it was sung, which is more beats when the song has become faster.
#[test]
fn a_faster_tempo_does_not_carry_a_punch_past_its_end() {
    for (bpm, end) in [(160.0, 3 * BAR), (60.0, 2 * BAR)] {
        let (mut editor, track) = editor();
        add_old(&mut editor, track, 0, 8);
        let mut take = written(track, BAR, 2 * BAR_FRAMES);
        take.facts.punch = Some(Punch {
            left: BAR,
            right: 3 * BAR,
        });
        editor.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
        land(&mut editor, &take).unwrap();
        let heard = heard(&editor, track);
        assert_eq!(heard[..2], [(0, BAR, false), (BAR, end, true)], "{bpm}");
        assert_eq!((heard.len(), heard[2].0, heard[2].2), (3, end, false));
    }
}

#[test]
fn a_new_region_covers_the_next_one_only_until_the_stop_in_the_old_tempo() {
    use moss_project_model::{OverlappingAudio, UndoScope};

    // Starting at 0.32 bars makes the stop at 8.08 reach 10.67 at 160 bpm.
    let start = 8 * BAR / 25;
    let stopped = 8 * BAR + 2 * BAR / 25;
    let end = 32 * BAR / 3;
    for bars in [1, 3] {
        let (mut editor, track) = editor();
        let old = add_old(&mut editor, track, 8 * BAR, bars);
        let frames = ((stopped - start) as u64 * BAR_FRAMES).div_ceil(BAR as u64);
        let mut take = written(track, start, frames);
        take.facts.until = Some((stopped as f64, 0));
        take.facts.overlapping = OverlappingAudio::NewRegion;
        editor.set_bpm(Bpm::new(160.).unwrap()).unwrap();
        let old_before = clip(&editor, old);
        let before = heard(&editor, track);
        land(&mut editor, &take).unwrap();

        let old_end = old_before.end();
        let mut expected = vec![(start, stopped, true), (stopped, old_end, false)];
        if old_end < end {
            expected.push((old_end, end, true));
        }
        assert_eq!(heard(&editor, track), expected);
        assert_eq!(clip(&editor, old), old_before);
        editor.undo(UndoScope::Edits).unwrap();
        assert_eq!(heard(&editor, track), before);
        editor.redo(UndoScope::Edits).unwrap();
        assert_eq!(heard(&editor, track), expected);
        editor.mute_clips(&[old], true).unwrap();
        assert_eq!(heard(&editor, track), [(start, end, true)]);
    }
}

#[test]
fn a_new_region_needs_a_displayed_tick_of_singing_to_cover_the_next_one() {
    use moss_project_model::OverlappingAudio;

    let stopped = 8 * BAR;
    let barely_faster = 120. * (stopped + TICKS_PER_SHOWN_TICK / 2) as f64 / stopped as f64;
    for bpm in [barely_faster, 160.] {
        for overlap in [0, TICKS_PER_SHOWN_TICK - 1, TICKS_PER_SHOWN_TICK] {
            let (mut editor, track) = editor();
            let begins = stopped - overlap;
            let old = add_old(&mut editor, track, begins, 3);
            let mut take = written(track, 0, 8 * BAR_FRAMES);
            take.facts.overlapping = OverlappingAudio::NewRegion;
            editor.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
            let old_end = clip(&editor, old).end();
            land(&mut editor, &take).unwrap();

            let resumes = if overlap < TICKS_PER_SHOWN_TICK {
                begins
            } else {
                stopped
            };
            assert_eq!(
                heard(&editor, track),
                [(0, resumes, true), (resumes, old_end, false)],
                "{bpm} bpm, overlap of {overlap} ticks"
            );
        }
    }
}

#[test]
fn rounding_the_stop_does_not_drop_a_displayed_tick_of_overlap() {
    use moss_project_model::OverlappingAudio;

    let (mut editor, track) = editor();
    let stopped = 8 * BAR + 1;
    let starts = stopped - TICKS_PER_SHOWN_TICK;
    let old = add_old(&mut editor, track, starts, 8);
    let frames = (stopped as u64 * BAR_FRAMES).div_ceil(BAR as u64);
    let mut take = written(track, 0, frames);
    take.facts.until = Some((stopped as f64, 0));
    take.facts.overlapping = OverlappingAudio::NewRegion;
    editor.set_bpm(Bpm::new(360.).unwrap()).unwrap();
    let old_end = clip(&editor, old).end();
    land(&mut editor, &take).unwrap();

    // The cut has to fall on a source tick, three song ticks apart at this tempo.
    let cut = stopped - 1;
    assert_eq!(
        heard(&editor, track),
        [(0, cut, true), (cut, old_end, false)]
    );
}

#[test]
fn a_new_region_leaves_the_repeats_after_the_stop_in_the_old_tempo() {
    use moss_project_model::{Loop, OverlappingAudio};

    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, 8 * BAR, 1);
    add_old(&mut editor, track, 12 * BAR, 1);
    editor.loop_clips(&[old], Loop::UntilNext).unwrap();
    let start = 8 * BAR / 25;
    let stopped = 8 * BAR + 2 * BAR / 25;
    let frames = ((stopped - start) as u64 * BAR_FRAMES).div_ceil(BAR as u64);
    let mut take = written(track, start, frames);
    take.facts.until = Some((stopped as f64, 0));
    take.facts.overlapping = OverlappingAudio::NewRegion;
    editor.set_bpm(Bpm::new(160.).unwrap()).unwrap();
    land(&mut editor, &take).unwrap();

    assert_eq!(clip(&editor, old).repeats_until, 12 * BAR);
    let spans = heard(&editor, track);
    assert_eq!(spans[0], (start, stopped, true));
    assert_eq!(spans[1].0, stopped);
    assert!(spans[1..].iter().all(|span| !span.2));
}

/// Eight bars were sung at 120, and somebody else changes the tempo shortly before they land or
/// shortly after it. An older region of three bars begins at `begins`. Returns what is heard, the
/// older region, how many takes it has, and where the recording ends.
fn sung_before_a_tempo_change(
    is_landed: bool,
    begins: Ticks,
    repeats_until: Option<Ticks>,
    change: fn(&mut Editor),
    choose: impl Fn(&mut Facts),
) -> (Vec<(Ticks, Ticks, bool)>, Clip, usize, Ticks) {
    let (mut editor, track) = editor();
    let old = add_old(&mut editor, track, begins, 3);
    if let Some(until) = repeats_until {
        let until = moss_project_model::Loop::Until(until);
        editor.loop_clips(&[old], until).unwrap();
    }
    let mut take = written(track, 0, 8 * BAR_FRAMES);
    choose(&mut take.facts);
    if take.facts.cycle.is_some() {
        take.frames *= 2;
        let jump = Segment {
            frame: 8 * BAR_FRAMES,
            tick: 0.,
            pass: 1,
            ..take.facts.segments[0]
        };
        take.facts.segments.push(jump);
    }
    if !is_landed {
        change(&mut editor);
    }
    let new = land(&mut editor, &take).unwrap();
    if is_landed {
        change(&mut editor);
    }
    let end = new.iter().map(|id| clip(&editor, *id).end()).max();
    let old = clip(&editor, old);
    let takes = editor.project().takes_of(&old);
    let takes = takes.map_or(0, |folder| folder.takes.len());
    (heard(&editor, track), old, takes, end.unwrap())
}

/// Nobody has sung over what follows, so it stays on top and gets no take, whichever comes first.
/// The recording keeps its full length all the same. The punch goes on for four bars more.
#[test]
fn a_tempo_change_before_or_after_the_landing_sounds_the_same() {
    use moss_project_model::OverlappingAudio;

    let faster: fn(&mut Editor) = |e| e.set_bpm(Bpm::new(160.).unwrap()).unwrap();
    let slower: fn(&mut Editor) = |e| e.set_bpm(Bpm::new(60.).unwrap()).unwrap();
    let later: fn(&mut Editor) = |e| {
        let tempo = moss_project_model::Automated::Tempo;
        e.add_points(tempo, &[(4 * BAR, 160.)]).unwrap();
    };
    let changes = [
        ("160", faster, 8 * BAR * 4 / 3),
        ("60", slower, 4 * BAR),
        ("160 from bar 5 on", later, 4 * BAR + 4 * BAR * 4 / 3),
    ];
    for (name, change, end) in changes {
        for mode in OverlappingAudio::ALL {
            for (cycle, right) in [
                (None, None),
                (Some((0, 8 * BAR)), None),
                (None, Some(12 * BAR)),
                (Some((0, 8 * BAR)), Some(12 * BAR)),
            ] {
                let choose = |facts: &mut Facts| {
                    facts.overlapping = mode;
                    facts.cycle = cycle;
                    facts.punch = right.map(|right| Punch { left: 0, right });
                };
                for until in [None, Some(20 * BAR)] {
                    let what = format!("{name}, {mode:?}, {cycle:?}, {right:?}, {until:?}");
                    let run = |is_landed| {
                        sung_before_a_tempo_change(is_landed, 8 * BAR, until, change, choose)
                    };
                    let (heard, old, takes, length) = run(false);
                    assert_eq!(heard, run(true).0, "{what}");
                    assert_eq!(heard[0], (0, end.min(8 * BAR), true), "{what}");
                    assert!(heard[1..].iter().all(|(.., is_new)| !is_new), "{what}");
                    assert_eq!((old.start, old.muted, takes), (8 * BAR, false, 0), "{what}");
                    assert!((length - end).abs() <= 1, "{what}: {length}");
                }
                // The last bar was sung over this one.
                if mode == OverlappingAudio::TakeFolder && end > 8 * BAR {
                    let takes = 2 + usize::from(cycle.is_some());
                    // Of this one it was too little: somebody stopped a little late. But where the
                    // cycle ends inside the range, nobody stopped.
                    let late = 8 * BAR - BAR / 4;
                    let is_complete = cycle.is_some() && right.is_some();
                    let of_late = if is_complete { takes } else { 0 };
                    for (begins, takes) in [(7 * BAR, takes), (late, of_late)] {
                        for is_landed in [false, true] {
                            let found =
                                sung_before_a_tempo_change(is_landed, begins, None, change, choose);
                            let what = format!("{name}, {cycle:?}, {right:?}, from {begins}");
                            assert_eq!(found.2, takes, "{what}, landed {is_landed}");
                        }
                    }
                    // A loop goes on where nobody has sung, so a punch does not silence it.
                    for is_landed in [false, true] {
                        let until = Some(9 * BAR);
                        let found =
                            sung_before_a_tempo_change(is_landed, 4 * BAR, until, change, choose);
                        let what = format!("{name}, {cycle:?}, {right:?}, landed {is_landed}");
                        assert_eq!(found.1.muted, right.is_none(), "{what}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_count_in_before_bar_one_is_kept_out_of_the_comp() {
    let (mut editor, track) = editor();
    add_old(&mut editor, track, 0, 2);
    let mut take = written(track, 0, 2 * BAR_FRAMES);
    take.facts.segments[0].tick = -BAR as f64;
    assert!(!land(&mut editor, &take).unwrap().is_empty());
    let spans = editor.project().audio_spans(track);
    assert_eq!(
        (spans[0].start, spans[0].end, spans[0].first_frame),
        (0, BAR, BAR_FRAMES)
    );
    assert_eq!(spans[1].file, FileHash([1; 32]));
}

#[test]
fn recording_notes_never_follow_a_stale_link() {
    let folder = TempFolder::new("take-links");
    let path = folder.path().join("voice.caf");
    let outside = folder.path().join("private");
    fs::write(&outside, "unchanged").unwrap();
    if !crate::links::symlink(&outside, &path.with_extension("new")) {
        return;
    }
    let facts = Facts::of_lost_file(48_000.0, Bpm::default());
    write_note(&path, &facts).unwrap();
    assert_eq!(fs::read(outside).unwrap(), b"unchanged");
    assert!(note_of(&path).symlink_metadata().unwrap().is_file());
}

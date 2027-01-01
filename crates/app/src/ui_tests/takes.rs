//! Check how the tracks area shows and edits take folders, and how takes are chosen and combined.

use moss_project_model::{
    Choice, Clip, ClipTarget, FileHash, NewMidiTake, NewNote, NewTake, NewTakes, OverlappingAudio,
    OverlappingMidi, TakeId,
};

use moss_project_session::{AuditionedTake, Instrument, OfflineInput};

use super::*;
use crate::commands::{
    CaptureRecording, Command, OVERLAPPING_AUDIO, OVERLAPPING_MIDI, RenameTake,
    SetOverlappingAudio, SetOverlappingMidi, UnpackTakesToTracks, app_menus,
};
use crate::timeline::takes::{Button, TAKE_HEIGHT};

const BEAT: Ticks = TICKS_PER_QUARTER;
const BAR: Ticks = 4 * BEAT;

/// What is heard of each take: beats of the region, and the number of the take.
type Played = Vec<(Ticks, Ticks, usize)>;

struct Folder<'a> {
    rig: Rig<'a>,
    clip: ClipId,
    row: usize,
    start: Ticks,
}

impl<'a> Folder<'a> {
    /// Three passes of two bars behind all other regions of the first audio track.
    fn new(cx: &'a mut TestAppContext) -> Self {
        Self::with_passes(cx, &[8; 3])
    }

    fn with_passes(cx: &'a mut TestAppContext, beats: &[Ticks]) -> Self {
        let mut rig = Rig::new(cx);
        let track = rig.clip(DRUMS).0;
        let start = rig.project(|p| p.clips_on(track).map(Clip::end).max().unwrap());
        let start = (start / BAR + 1) * BAR;
        let pass = |index: usize| NewTake {
            start,
            end: start + beats[index] * BEAT,
            frame: (index * 4 * 48_000) as f64,
        };
        let new = NewTakes {
            file: FileHash([77; 32]),
            frames: beats.len() as u64 * 4 * 48_000,
            bpm: rig.project(Project::bpm),
            takes: (0..beats.len()).map(pass).collect(),
        };
        rig.document.update(rig.cx, |w, cx| {
            let clips = w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap();
            w.select(Some(track), clips, cx);
        });
        Self::selected(rig, track, start)
    }

    /// Three passes of two bars with a note of a beat, behind the regions of an instrument.
    fn of_notes(cx: &'a mut TestAppContext) -> Self {
        let mut rig = Rig::new(cx);
        let track = rig.clip(MIDI).0;
        let start = rig.project(|p| p.clips_on(track).map(|c| c.repeats_until).max().unwrap());
        let start = (start / BAR + 1) * BAR;
        let takes = [60, 62, 64].map(|key| NewMidiTake {
            start,
            end: start + 2 * BAR,
            notes: vec![NewNote {
                hold: Default::default(),
                start: start + BEAT,
                length: BEAT,
                key,
                velocity: 100,
            }],
            controls: Vec::new(),
            ..Default::default()
        });
        rig.document.update(rig.cx, |w, cx| {
            let clip = w.edit(cx, |e| e.record_midi_takes(track, None, &takes, Some(2)));
            w.select(Some(track), vec![clip.unwrap()], cx);
        });
        Self::selected(rig, track, start)
    }

    /// The selected one, half a bar behind the left edge of the window.
    fn selected(mut rig: Rig<'a>, track: TrackId, start: Ticks) -> Self {
        let clip = rig.selected()[0];
        let row = rig.project(|p| {
            let tracks = p.tracks_in_order();
            tracks.iter().position(|it| it.id == track).unwrap()
        });
        // From half a bar before it.
        rig.timeline.update(rig.cx, |t, cx| {
            let extent = t.extent(cx);
            let x = t.viewport.x_of((start - BAR / 2) as f64);
            t.viewport.pan(-x, 0.0, extent);
            cx.notify();
        });
        rig.cx.run_until_parked();
        Self {
            rig,
            clip,
            row,
            start,
        }
    }

    fn open(cx: &'a mut TestAppContext) -> Self {
        let mut folder = Self::new(cx);
        folder.rig.press("alt-f", false);
        assert!(folder.is_open());
        folder
    }

    fn with_synth(cx: &'a mut TestAppContext) -> Self {
        let mut f = Self::of_notes(cx);
        let track = f.rig.clip(f.clip).0;
        f.rig.document.update(f.rig.cx, |w, cx| {
            w.change(cx, |s| s.insert_instrument(track, Instrument::Synth))
                .unwrap();
        });
        f.rig.press("alt-f", false);
        f.rig.tick();
        assert!(f.is_open());
        f
    }

    fn speaker(&mut self, take: usize) -> Point<Pixels> {
        let mut at = self.in_lane(take, 0.);
        at.x = at.x.max(self.rig.timeline(|t| t.areas.lanes.left())) + px(10.);
        at.y -= px(TAKE_HEIGHT / 2. - 8.);
        at
    }

    fn audition(&self) -> Option<AuditionedTake> {
        self.rig
            .cx
            .read(|cx| self.rig.document.read(cx).session().auditioned_take())
    }

    fn listen_from_rest(&mut self, at: Ticks) {
        let take = self.take_ids()[1];
        self.rig
            .document
            .update(self.rig.cx, |w, _| w.session_mut().seek(at));
        self.rig.tick();
        self.rig.document.update(self.rig.cx, |w, _| {
            w.session_mut()
                .audition_take(self.clip, take, None, false)
                .unwrap();
        });
        self.rig.tick();
        let a = self.audition().unwrap();
        assert!(a.is_playing && !a.is_held);
        assert_ne!(self.rig.playhead() as Ticks, at);
    }

    fn hold_speaker(&mut self, take: usize) {
        let at = self.speaker(take);
        self.rig
            .cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        self.rig.tick();
        let a = self.audition().unwrap();
        assert!(a.is_held);
        assert_eq!((a.clip, a.take), (self.clip, self.take_ids()[take - 1]));
    }

    fn check_released(&mut self) {
        self.rig.tick();
        assert!(self.audition().is_none());
        assert!(self.rig.timeline(|t| t.gesture.is_none()));
    }

    fn is_open(&mut self) -> bool {
        let clip = self.clip;
        self.rig.timeline(|t| t.shows_takes(clip))
    }

    fn take_ids(&mut self) -> Vec<TakeId> {
        let clip = self.clip;
        self.rig.project(|p| {
            let folder = p.takes_of(p.clip(clip).unwrap()).unwrap();
            folder.takes.iter().map(|take| take.id).collect()
        })
    }

    /// In the lane of a take, which are numbered from 1, at a beat of the region.
    fn in_lane(&mut self, take: usize, beat: f32) -> Point<Pixels> {
        let takes = self.take_ids().len();
        let tick = self.start + (beat * BEAT as f32) as Ticks;
        let row = self.row;
        let x = self.rig.at(tick, row).x;
        let bottom = self.rig.timeline(|t| t.lane_bounds(row).bottom());
        let y = ((takes - take) as f32 + 0.5) * TAKE_HEIGHT;
        point(x, bottom + px(y))
    }

    fn played(&mut self) -> Played {
        self.played_by(self.clip)
    }

    fn played_by(&mut self, clip: ClipId) -> Played {
        self.rig.project(|p| {
            let clip = p.clip(clip).unwrap();
            let folder = p.takes_of(clip).unwrap();
            let number = |id| folder.takes.iter().position(|take| take.id == id);
            let sections = p.sections(clip).into_iter().map(|it| {
                let beat = |tick| (clip.edge_at(tick) - clip.start) / BEAT;
                let take = it.take.and_then(number).unwrap() + 1;
                (beat(it.start), beat(it.end), take)
            });
            sections.collect()
        })
    }

    fn name(&mut self) -> String {
        let clip = self.clip;
        self.rig.project(|p| {
            let clip = p.clip(clip).unwrap();
            let folder = p.takes_of(clip).unwrap();
            folder.name_of(clip.chosen.unwrap().choice).to_owned()
        })
    }

    fn swipe(&mut self, take: usize, from: f32, to: f32) {
        let (from, to) = (self.in_lane(take, from), self.in_lane(take, to));
        self.rig.drag(from, to);
    }

    fn click_button(&mut self, button: Button) {
        let (clip, row) = (self.clip, self.row);
        let at = self.rig.cx.read(|cx| {
            let t = self.rig.timeline.read(cx);
            let clip = t.document.read(cx).project().clip(clip).unwrap();
            let lane = t.lane_bounds(row);
            let x = |tick: Ticks| t.areas.lanes.left() + px(t.viewport.x_of(tick as f64));
            let title = gpui::Bounds::from_corners(
                point(x(clip.start), lane.top()),
                point(x(clip.end()), lane.top() + px(16.0)),
            );
            let mut buttons = crate::timeline::takes::buttons(title, clip.kind).into_iter();
            buttons.find(|it| it.0 == button).unwrap().1.center()
        });
        self.rig.click(at);
        self.rig.frames();
    }
}

#[gpui::test]
fn a_recording_counts_only_the_takes_it_will_join(cx: &mut TestAppContext) {
    use crate::timeline::paint::recording_names;
    use moss_project_session::{PreviousPass, RecordingPreview};

    let folder = Folder::with_passes(cx, &[8, 8]);
    let r = folder.rig;
    r.document.update(r.cx, |w, _| {
        let drums = w.project().clip(DRUMS).unwrap();
        let track = drums.track;
        let file = w.project().recording(drums.source).unwrap().file;
        let peaks = w.peaks(file).unwrap();
        let whole = (0, BAR);
        // The last one is what is played now. A dropout makes two of a pass.
        let ways: [&[(Ticks, Ticks)]; 4] = [
            &[(0, BEAT)],
            &[whole, (0, BEAT)],
            &[whole, whole],
            &[whole, (0, BEAT), (BEAT, 2 * BEAT)],
        ];
        for (start, new_region, takes) in [
            (drums.start, false, 1),
            (folder.start, false, 2),
            (drums.start, true, 0),
            (folder.start, true, 0),
        ] {
            for passes in ways {
                let passes = passes.iter().map(|it| (start + it.0, start + it.1));
                let passes: Vec<_> = passes.collect();
                let is_second = passes.len() > 1;
                let now = *passes.last().unwrap();
                w.example_recording = Some(RecordingPreview {
                    track,
                    start: now.0,
                    end: now.1,
                    notes: vec![],
                    peaks: Some(peaks.clone()),
                    first_frame: if is_second { 96_000 } else { 0 },
                    frames: 24_000,
                    pass: u32::from(is_second),
                    midi_take: None,
                    new_region,
                    previous: is_second.then_some(PreviousPass {
                        start,
                        end: start + BAR,
                        first_frame: 0,
                        frames: 96_000,
                    }),
                    passes: passes.clone(),
                    complete_until: None,
                });
                let [name, before] = recording_names(w, &w.recording()[0]);
                let expected = match takes + passes.len() {
                    1 => "Recording".into(),
                    number => format!("Take {number}"),
                };
                assert_eq!(name, expected, "{takes} takes, {passes:?}");
                if is_second {
                    let expected = format!("Take {}", takes + 1);
                    assert_eq!(before, expected, "{takes} takes, {passes:?}");
                }
            }
        }
    });
}

#[gpui::test]
fn a_red_note_take_keeps_its_name_over_a_region_where_nobody_plays(cx: &mut TestAppContext) {
    use crate::timeline::paint::{colors, recording_names};
    use moss_project_session::LiveEvent;

    let parts = support::Rig::without_project("window");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let start = 2 * BAR;
    let (track, region) = session
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_slot(track, synth(), None, None)?;
            let region = e.add_midi_clip(track, start, 2 * BAR, "Existing")?;
            let source = e.project().clip(region).unwrap().source;
            let note = NewNote {
                hold: Default::default(),
                start: 0,
                length: BEAT,
                key: 48,
                velocity: 100,
            };
            e.add_notes(source, &[note])?;
            Ok((track, region))
        })
        .unwrap();
    let r = Rig::with(session, parts, cx);
    r.document.update(r.cx, |w, cx| {
        w.select(Some(track), vec![region], cx);
        w.session_mut().seek(start - BAR);
    });
    let Folder {
        rig: mut r, row, ..
    } = Folder::selected(r, track, start - BAR);
    r.cx.dispatch_action(SetOverlappingMidi {
        overlapping: OverlappingMidi::TakeFolder,
    });
    r.press("r", false);
    let bar = 4.0 * 60_000.0 / r.project(Project::bpm).get();
    // Let the count-in and half the first bar pass.
    r.advance((1.5 * bar) as u64);
    for event in [
        LiveEvent::NoteOn {
            key: 60,
            velocity: 100,
        },
        LiveEvent::NoteOff { key: 60 },
    ] {
        r.document
            .update(r.cx, |w, _| w.session_mut().play_live(event));
        r.advance(50);
    }
    let name = |r: &mut Rig, over_region| {
        r.frames();
        let red = colors(0, Some(0xf4574c), false).body;
        let tick = if over_region {
            start + BEAT
        } else {
            start - 3 * BEAT
        };
        let x = r.at(tick, row).x;
        let lane = r.timeline(|t| t.lane_bounds(row));
        assert!(r.cx.update(|window, _| {
            window.painted_quads().iter().any(|quad| {
                let bounds = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                let y = bounds.center().y;
                quad.background.as_solid() == Some(red)
                    && bounds.left() < x
                    && x < bounds.right()
                    && lane.top() < y
                    && y < lane.bottom()
            })
        }));
        r.document.read_with(r.cx, |w, _| {
            let [preview] = w.recording() else {
                panic!("expected one red region")
            };
            assert!(preview.start < start && !preview.notes.is_empty());
            assert_eq!(preview.end > start, over_region);
            let [name, _] = recording_names(w, preview);
            name
        })
    };
    let before = name(&mut r, false);
    r.advance(bar as u64);
    let over = name(&mut r, true);
    assert_eq!(over, "Take 1");
    assert_eq!(before, "Take 1");
    r.press("space", false);
    r.tick();
    let [landed] = r.selected()[..] else {
        panic!("expected one new region")
    };
    assert_ne!(landed, region);
    r.project(|p| {
        let region = p.clip(region).unwrap();
        assert_eq!(region.name, "Existing");
        let notes = p.notes(region.source);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 48);
        assert!(p.takes_of(region).is_none());
        let landed = p.clip(landed).unwrap();
        assert!(p.takes_of(landed).is_none());
        let notes = p.notes(landed.source);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 60);
    });
}

/// It counts deleted takes, too. Over the repetitions of a loop, notes begin a new region. One
/// without notes becomes the first take.
#[gpui::test]
fn the_red_region_of_notes_has_the_name_of_the_finished_take(cx: &mut TestAppContext) {
    use crate::timeline::paint::recording_names;
    use moss_project_session::LiveEvent;

    for (is_loop, is_empty, expected) in [
        (false, false, "Take 4"),
        (true, false, "Take 1"),
        (false, true, "Take 2"),
    ] {
        let Folder {
            rig: mut r,
            clip,
            start,
            ..
        } = Folder::of_notes(cx);
        let track = r.clip(clip).0;
        let first = r.project(|p| p.takes_of(p.clip(clip).unwrap()).unwrap().takes[0].id);
        let overlapping = OverlappingMidi::TakeFolder;
        r.cx.dispatch_action(SetOverlappingMidi { overlapping });
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| e.delete_take(Choice::Take(first))).unwrap();
            w.edit(cx, |e| e.add_slot(track, synth(), None, None));
            if is_loop {
                let until = moss_project_model::Loop::Until(start + 8 * BAR);
                w.edit(cx, |e| e.loop_clips(&[clip], until)).unwrap();
            }
            if is_empty {
                w.edit(cx, |e| {
                    e.delete_clips(&[clip])?;
                    e.add_midi_clip(track, start, 4 * BAR, "")
                })
                .unwrap();
            }
            w.select_track(track, cx);
            let at = if is_loop { start + 4 * BAR } else { start };
            w.session_mut().seek(at);
        });
        r.press("r", false);
        let bar = 4.0 * 60_000.0 / r.project(Project::bpm).get();
        // With a bar to count in.
        r.advance((1.5 * bar) as u64);
        for event in [
            LiveEvent::NoteOn {
                key: 60,
                velocity: 100,
            },
            LiveEvent::NoteOff { key: 60 },
        ] {
            r.document
                .update(r.cx, |w, _| w.session_mut().play_live(event));
            r.advance(50);
        }
        r.tick();
        let [shown, _] = r
            .document
            .read_with(r.cx, |w, _| recording_names(w, &w.recording()[0]));
        r.press("space", false);
        r.tick();
        let [landed] = r.selected()[..] else {
            panic!("{:?}", r.selected())
        };
        let finished = r.project(|p| {
            let folder = p.takes_of(p.clip(landed).unwrap());
            folder.map(|it| it.takes.last().unwrap().name.clone())
        });
        assert_eq!(shown, expected);
        assert_eq!(finished.as_deref(), (!is_loop).then_some(expected));
    }
}

/// Whenever somebody presses Stop, the region keeps the name that it had while it was red.
#[gpui::test]
fn the_red_region_has_the_name_of_the_finished_take(cx: &mut TestAppContext) {
    use crate::timeline::paint::recording_names;
    use moss_project_model::{Editor, Loop};
    use moss_project_session::RecordingPreview;

    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let mut bar_one = r.project(|p| p.end()) + BAR;
    type Change = fn(&mut Editor, ClipId);
    let ways: [(&str, Change); 5] = [
        ("plain", |_, _| {}),
        ("looped", |e, id| {
            let end = e.project().clip(id).unwrap().start + 8 * BAR;
            e.loop_clips(&[id], Loop::Until(end)).unwrap();
        }),
        ("reversed", |e, id| {
            e.set_region_reverse(&[id], true).unwrap()
        }),
        ("stretched", |e, id| {
            e.set_region_stretch(&[id], 120.).unwrap()
        }),
        ("louder", |e, id| e.set_clip_gain(&[id], 3.).unwrap()),
    ];
    // In quarters of a bar. The region lies over the bars three and four.
    let recordings: [&[(Ticks, Ticks)]; 5] = [
        &[(0, 9)],
        &[(0, 14)],
        &[(12, 16)],
        &[(8, 24)],
        // From the front into a cycle behind it.
        &[(8, 24), (16, 24), (16, 22)],
    ];
    let mut wrong = Vec::new();
    for (way, change) in ways {
        for quarters in recordings {
            let place = (bar_one + 2 * BAR, bar_one + 4 * BAR);
            let region = regions_at(&mut r, track, &[place])[0];
            let passes: Vec<_> = (quarters.iter())
                .map(|(start, end)| (bar_one + start * BEAT, bar_one + end * BEAT))
                .collect();
            let &(start, end) = passes.last().unwrap();
            let takes = passes
                .iter()
                .enumerate()
                .map(|(pass, &(start, end))| NewTake {
                    start,
                    end,
                    frame: pass as f64 * 480_000.0,
                });
            let new = NewTakes {
                file: FileHash([78; 32]),
                frames: 40 * 48_000,
                bpm: r.project(Project::bpm),
                takes: takes.collect(),
            };
            let (shown, made) = r.document.update(r.cx, |w, cx| {
                w.edit(cx, |e| {
                    change(e, region);
                    Ok::<_, moss_project_model::EditError>(())
                })
                .unwrap();
                let preview = RecordingPreview {
                    track,
                    start,
                    end,
                    notes: vec![],
                    peaks: None,
                    first_frame: 0,
                    frames: 24_000,
                    pass: passes.len() as u32 - 1,
                    midi_take: None,
                    new_region: false,
                    previous: None,
                    passes,
                    complete_until: None,
                };
                let [shown, _] = recording_names(w, &preview);
                (
                    shown,
                    w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap(),
                )
            });
            let finished = r.project(|p| {
                let mut folders = made
                    .iter()
                    .filter_map(|id| p.takes_of(p.clip(*id).unwrap()));
                folders
                    .next()
                    .map(|it| it.takes.last().unwrap().name.clone())
            });
            let finished = finished.unwrap_or("Recording".into());
            if shown != finished {
                wrong.push(format!("{way}, {quarters:?}: {shown}, then {finished}"));
            }
            bar_one += 14 * BAR;
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A pass that has reached the end of the range stays there, whenever somebody presses Stop.
#[gpui::test]
fn the_red_region_of_a_punch_has_the_name_of_the_finished_take(cx: &mut TestAppContext) {
    use crate::timeline::paint::recording_names;

    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let mut start = r.project(|p| p.end()) + BAR;
    for (is_loop, expected) in [(false, ["Take 3", "Take 2"]), (true, ["Take 2", "Take 1"])] {
        let punch = (start, start + 2 * BAR);
        let late = (punch.1 - BAR / 2, punch.1 + 2 * BAR);
        let region = regions_at(&mut r, track, &[late])[0];
        r.document.update(r.cx, |w, cx| {
            if is_loop {
                let until = moss_project_model::Loop::Until(late.1 + 4 * BAR);
                w.edit(cx, |e| e.loop_clips(&[region], until)).unwrap();
            }
            w.with_session(cx, |session| session.set_punch(Some(punch), true))
                .unwrap();
        });
        let cycle = (start, start + 3 * BAR);
        let (mut microphone, _) =
            sing_round(&mut r, track, cycle, OverlappingAudio::TakeFolder, 1.8);
        let names = |w: &Workspace| recording_names(w, &w.recording()[0]);
        let shown = r.document.read_with(r.cx, |w, _| names(w));
        assert_eq!(shown[0], "Recording", "in the first pass, loop: {is_loop}");
        // Stop would throw away a second one that is shorter than a bar.
        sing_until(&mut r, &mut microphone, |w| {
            let recording = w.recording();
            recording.first().is_some_and(|it| {
                it.pass == 1 && it.previous.is_some() && it.end - it.start > BAR + BAR / 8
            })
        });
        let shown = r.document.read_with(r.cx, |w, _| names(w));
        r.press("space", false);
        sing_until(&mut r, &mut microphone, |w| w.recording().is_empty());
        assert_eq!(shown, expected, "in the second pass, loop: {is_loop}");
        let selected = r.selected();
        assert!(!selected.is_empty());
        for clip in selected {
            let folder = r.project(|p| p.takes_of(p.clip(clip).unwrap()).cloned());
            let takes = folder.unwrap().takes;
            assert_eq!(takes.last().unwrap().name, shown[0], "loop: {is_loop}");
        }
        start += 12 * BAR;
    }
}

/// The number of a pass, and where the one before it is shown.
type Pass = (u32, Option<(Ticks, Ticks)>);

/// Sings on this track round a cycle, after a bar to count in. Returns the microphone, and
/// the passes that were shown.
fn sing_round(
    r: &mut Rig,
    track: TrackId,
    cycle: (Ticks, Ticks),
    overlapping: OverlappingAudio,
    bars: f64,
) -> (OfflineInput, Vec<Pass>) {
    r.cx.dispatch_action(SetOverlappingAudio { overlapping });
    let mut interface = r.document.update(r.cx, |w, cx| {
        let interface = w.session_mut().use_offline_input(1);
        w.select_track(track, cx);
        w.with_session(cx, |session| session.set_cycle(Some(cycle), true));
        w.session_mut().seek(cycle.0);
        interface
    });
    r.press("r", false);
    let bar = 4.0 * 60.0 / r.project(Project::bpm).get();
    let steps = ((1.0 + bars) * bar * 100.0) as usize;
    let shown = |r: &Rig| {
        r.document.read_with(r.cx, |w, _| {
            // Before a punch there is nothing to show.
            let recording = w.recording();
            recording.first().map_or((0, None), |preview| {
                let previous = preview.previous.map(|it| (it.start, it.end));
                (preview.pass, previous)
            })
        })
    };
    let mut passes = Vec::new();
    for _ in 0..steps {
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        // It goes on by whole buffers.
        let heard = r.advance(10);
        interface.feed(&vec![0.2; heard.len() / 2], host_time);
        // The file is far behind, as this test is faster than a song, and a slow
        // computer can keep its thread waiting for long. The song waits for it.
        let until = std::time::Instant::now() + support::LIMIT;
        let mut now = shown(r);
        while now.0 > 0 && now.1.is_none() {
            let pass = now.0;
            assert!(
                std::time::Instant::now() < until,
                "pass {pass} never shows the one before it: {passes:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
            r.tick();
            now = shown(r);
        }
        if passes.last() != Some(&now) {
            passes.push(now);
        }
    }
    (interface, passes)
}

/// Lets time pass until the files of a recording are written.
fn sing_until(r: &mut Rig, microphone: &mut OfflineInput, done: impl Fn(&Workspace) -> bool) {
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !r.document.read_with(r.cx, |w, _| done(w)) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
        let host_time = r.document.read_with(r.cx, |w, _| w.session().host_time());
        r.advance(10);
        microphone.feed(&[0.0; 480], host_time);
    }
    r.tick();
}

/// Regions of one take each that lie one after the other.
fn regions_at(r: &mut Rig, track: TrackId, places: &[(Ticks, Ticks)]) -> Vec<ClipId> {
    let bpm = r.project(Project::bpm);
    let new = places.iter().map(|&(start, end)| NewTakes {
        file: FileHash([77; 32]),
        frames: 20 * 48_000,
        bpm,
        takes: vec![NewTake {
            start,
            end,
            frame: 0.0,
        }],
    });
    r.document.update(r.cx, |w, cx| {
        let clips = new.map(|new| w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap()[0]);
        clips.collect()
    })
}

#[gpui::test]
fn recording_round_a_cycle_opens_a_folder_with_a_take_for_each_pass(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let start = r.project(|p| p.end()) + BAR;
    // Two passes, and a little too much.
    let cycle = (start, start + BAR);
    let (mut microphone, passes) =
        sing_round(&mut r, track, cycle, OverlappingAudio::TakeFolder, 2.1);
    r.press("space", false);
    sing_until(&mut r, &mut microphone, |w| w.recording().is_empty());
    // The pass before is still shown.
    assert_eq!(passes, [(0, None), (1, Some(cycle)), (2, Some(cycle))]);
    let [clip] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    let takes = r.project(|p| {
        let clip = p.clip(clip).unwrap();
        let folder = p.takes_of(clip).unwrap();
        assert_eq!((clip.start, clip.end()), (start, start + BAR));
        let last = folder.takes.last().unwrap().id;
        assert_eq!(clip.chosen.unwrap().choice, Choice::Take(last));
        folder.takes.len()
    });
    assert_eq!(takes, 2);
    assert!(r.timeline(|t| t.shows_takes(clip)));
}

/// Somebody who stops early in a later pass has still recorded all of the cycle before.
#[gpui::test]
fn all_that_a_recording_made_is_selected_wherever_it_stops(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let mut start = r.project(|p| p.end()) + BAR;
    use OverlappingAudio::{NewRegion, TakeFolder};
    // The last pass is left out if it is shorter than a bar.
    for (overlapping, last_pass, takes) in [
        (NewRegion, 0.3, 0),
        (NewRegion, 1.2, 2),
        (TakeFolder, 0.3, 2),
    ] {
        let case = format!("{overlapping:?}, stopped {last_pass} bars into the second pass");
        let (seam, end) = (start + 2 * BAR, start + 3 * BAR);
        let old = regions_at(&mut r, track, &[(start, seam), (seam, end)]);
        let (mut microphone, _) =
            sing_round(&mut r, track, (start, end), overlapping, 3.0 + last_pass);
        r.press("space", false);
        sing_until(&mut r, &mut microphone, |w| w.recording().is_empty());
        let selected = r.selected();
        let mut places: Vec<_> = r.project(|p| {
            let clips = selected.iter().map(|id| p.clip(*id).unwrap());
            clips.map(|clip| (clip.start, clip.end())).collect()
        });
        places.sort_unstable();
        assert_eq!(places, [(start, seam), (seam, end)], "{case}");
        for clip in selected {
            assert_eq!(old.contains(&clip), overlapping == TakeFolder, "{case}");
            let folder = r.project(|p| {
                let folder = p.takes_of(p.clip(clip).unwrap());
                folder.map_or(0, |folder| folder.takes.len())
            });
            assert_eq!(folder, takes, "{case}");
            assert_eq!(r.timeline(|t| t.shows_takes(clip)), takes > 0, "{case}");
        }
        start = end + BAR;
    }
}

/// Whoever has an instrument selected goes on playing it, although only the voice has got a
/// region this time.
#[gpui::test]
fn a_recording_leaves_the_keyboard_at_its_instrument(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let voice = r.clip(DRUMS).0;
    let start = r.project(|p| p.end()) + BAR;
    let keys = r.document.update(r.cx, |w, cx| {
        let sampler = moss_project_session::Instrument::Sampler;
        let add = |e: &mut moss_project_model::Editor| {
            let keys = e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None)?;
            let device = moss_project_model::Device::Instrument {
                number: sampler.number(),
                name: sampler.name().into(),
            };
            e.add_slot(keys, device, None, None)?;
            Ok(keys)
        };
        let keys = w.edit(cx, add).unwrap();
        w.session_mut().arm_track(voice, true);
        keys
    });
    for is_in_closed_stack in [false, true] {
        if is_in_closed_stack {
            // The mixer still shows the instrument there.
            r.document.update(r.cx, |w, cx| {
                let folder = moss_project_model::StackKind::Folder;
                let session = w.session_mut();
                let stack = session
                    .create_track_stack(&[keys], folder, "", None)
                    .unwrap();
                session.follow_stacks(false);
                w.toggle_stack(stack, false, false, cx);
            });
        }
        let cycle = (start, start + 4 * BAR);
        let (mut microphone, _) =
            sing_round(&mut r, keys, cycle, OverlappingAudio::TakeFolder, 1.5);
        r.press("space", false);
        sing_until(&mut r, &mut microphone, |w| w.recording().is_empty());
        let [clip] = r.selected()[..] else {
            panic!("{:?}", r.selected())
        };
        assert_eq!(r.project(|p| p.clip(clip).unwrap().track), voice);
        let selected = |w: &Workspace, _: &gpui::App| w.selection().track;
        assert_eq!(r.document.read_with(r.cx, selected), Some(keys));
    }
}

/// A folder that the recording has left as it was stays closed, and is not selected.
#[gpui::test]
fn a_recording_neither_selects_nor_opens_what_it_did_not_change(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let mut start = r.project(|p| p.end()) + BAR;
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        Stop,
        Discard,
        StopAndUndo,
    }
    for end in [End::Stop, End::Discard, End::StopAndUndo] {
        let seam = start + 3 * BAR;
        let places = [(start, seam), (seam, seam + 2 * BAR)];
        let old = regions_at(&mut r, track, &places);
        // Each holds two takes, and nobody has opened them.
        assert_eq!(regions_at(&mut r, track, &places), old);
        // Whoever stops less than a bar into a region does not mean it.
        let cycle = (start, seam + BAR / 2);
        let folders = OverlappingAudio::TakeFolder;
        let (mut microphone, _) = sing_round(&mut r, track, cycle, folders, 3.8);
        r.document
            .update(r.cx, |w, cx| w.select(Some(track), vec![], cx));
        match end {
            End::Stop => r.press("space", false),
            End::Discard => {
                let cancel = |w: &mut Workspace| w.session_mut().cancel_recording();
                r.document.update(r.cx, |w, _| cancel(w));
            }
            End::StopAndUndo => {
                r.press("space", false);
                r.press("cmd-z", false);
            }
        }
        sing_until(&mut r, &mut microphone, |w| {
            let is_undone = w
                .session()
                .editor()
                .redo_label(moss_project_model::UndoScope::Edits)
                .is_some();
            w.recording().is_empty() && (end != End::StopAndUndo || is_undone)
        });
        let changed: &[ClipId] = match end {
            End::Stop => &old[..1],
            _ => &[],
        };
        assert_eq!(r.selected(), changed, "{end:?}");
        for clip in &old {
            let is_open = r.timeline(|t| t.shows_takes(*clip));
            assert_eq!(is_open, changed.contains(clip), "{end:?}");
        }
        start = seam + 3 * BAR;
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_records_without_opening_the_record_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(1);
        w.select_track(TrackId::from_raw(2), cx);
    });
    r.tick();
    let record = r.center("record");
    r.cx.simulate_click(record, Modifiers::control());
    assert!(r.transport().recording);
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.press("cmd-.", false);
}

#[gpui::test]
fn the_record_button_has_a_menu_for_what_a_recording_does_over_others(cx: &mut TestAppContext) {
    use OverlappingAudio::{NewRegion, TakeFolder};
    let mut r = Rig::new(cx);
    let chosen = |r: &mut Rig| {
        let folder = r.parts.folder().to_owned();
        let (saved, _) = crate::settings::Settings::load(&folder).unwrap();
        let session = r
            .document
            .read_with(r.cx, |w, _| w.session().preferences().overlapping_audio);
        assert_eq!(saved.overlapping_audio, session, "it is kept");
        session
    };
    let steps = r
        .document
        .read_with(r.cx, |w, _| w.session().history().len());
    let button = r.center("record");
    r.right_click(button);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Record));
    let labels =
        (r.shell.clone()).update_in(r.cx, |s, window, cx| s.labels(Popup::Record, window, cx));
    assert_eq!(
        labels,
        [
            "Capture as Recording",
            OVERLAPPING_AUDIO.0,
            "Take Folder",
            "New Region",
            OVERLAPPING_MIDI.0,
            "Take Folder",
            "Merge"
        ]
    );
    // The heading is no button.
    r.click_widget(OVERLAPPING_AUDIO.0);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Record));
    r.click_widget("New Region");
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert_eq!(chosen(&mut r), NewRegion);

    context_click(r.cx, button);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Record));
    // The group for notes has an item with the same name. This one is above New Region.
    let [heading, below] = [OVERLAPPING_AUDIO.0, "New Region"].map(|it| r.center(it));
    r.click(point(below.x, (heading.y + below.y) / 2.0));
    assert_eq!(chosen(&mut r), TakeFolder);
    assert!(!r.transport().recording && !r.is_playing());

    // The Record menu of the menu bar.
    r.cx.dispatch_action(SetOverlappingAudio {
        overlapping: NewRegion,
    });
    assert_eq!(chosen(&mut r), NewRegion);
    let now = r
        .document
        .read_with(r.cx, |w, _| w.session().history().len());
    assert_eq!(now, steps, "it is no edit of the song");
}

fn nothing_to_capture(r: &mut Rig) {
    assert!(r.timeline(|t| t.dialog.is_none()));
    assert!(r.shell(|s| s.entry.is_none() && s.bounce_dialog.is_none()));
    r.document.read_with(r.cx, |w, _| {
        assert_eq!(
            *w.notices.banner().unwrap().text,
            format!(
                "Nothing to capture. Play a software instrument while the song plays, then press {}.",
                Command::of::<CaptureRecording>().key_hint()
            )
        );
    });
}

#[gpui::test]
fn both_record_menus_offer_capture_even_before_playback(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let record = app_menus(&[], &[], &[], None, Default::default())
        .into_iter()
        .find(|menu| menu.name == "Record")
        .unwrap();
    assert!(
        matches!(&record.items[1], gpui::MenuItem::Action { name, action, .. }
            if name.as_ref() == "Capture as Recording" && action.partial_eq(&CaptureRecording))
    );
    let key = if cfg!(target_os = "macos") {
        "⇧R"
    } else {
        "Shift+R"
    };
    assert_eq!(Command::of::<CaptureRecording>().key_hint(), key);
    let button = r.center("record");
    r.right_click(button);
    r.click_widget("Capture as Recording");
    assert_eq!(r.shell(|s| s.open_popup), None);
    nothing_to_capture(&mut r);
}

#[gpui::test]
fn shift_r_without_playing_gives_a_notice(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("shift-r", false);
    nothing_to_capture(&mut r);
}

fn synth() -> moss_project_model::Device {
    moss_project_model::Device::Instrument {
        number: moss_project_session::Instrument::Synth.number(),
        name: "Synth".into(),
    }
}

fn play_first_instrument(r: &mut Rig) -> (TrackId, TrackId) {
    let track = r.clip(MIDI).0;
    let start = r.project(|p| p.end()) + BAR;
    let next = r.document.update(r.cx, |w, cx| {
        let next = w.edit(cx, |e| {
            e.add_slot(track, synth(), None, None)?;
            let next = e.add_track(TrackKind::Instrument, "Lead", None)?;
            e.add_slot(next, synth(), None, None)?;
            Ok(next)
        });
        w.select_track(track, cx);
        w.session_mut().play_from(start);
        next.unwrap()
    });
    r.advance(100);
    (track, next)
}

#[gpui::test]
fn record_returns_to_the_instrument_that_recorded(cx: &mut TestAppContext) {
    use moss_project_session::LiveEvent;

    let mut r = Rig::new(cx);
    let (track, next) = play_first_instrument(&mut r);
    r.press("r", false);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 90,
        });
        w.select_track(next, cx);
    });
    r.advance(200);
    r.press("space", false);
    r.tick();
    r.document.read_with(r.cx, |w, _| {
        assert_eq!(w.session().live_track(), Some(track));
    });
}

#[gpui::test]
fn shift_r_keeps_what_was_played_in_musical_typing_in_one_step(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, next) = play_first_instrument(&mut r);
    r.press("cmd-k", false);
    r.press("a", false);
    r.advance(200);
    r.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("a").unwrap(),
    });
    // The keyboard has moved on to another instrument.
    r.document.update(r.cx, |w, cx| w.select_track(next, cx));
    let steps = |r: &Rig| {
        r.document
            .read_with(&*r.cx, |w, _| w.session().history().len())
    };
    let before = steps(&r);
    r.press("shift-r", false);
    r.tick();
    assert!(r.is_playing());
    assert_eq!(steps(&r), before + 1);
    let [clip] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    r.document.read_with(r.cx, |w, _| {
        assert_eq!(w.session().live_track(), Some(next));
        let clip = w.project().clip(clip).unwrap();
        assert_eq!(clip.track, track);
        assert_eq!(w.project().notes(clip.source)[0].key, 60);
    });
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clip(clip).is_none()));
}

#[gpui::test]
fn shift_r_in_the_piano_roll_does_not_capture_a_clicked_note(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let track = r.clip(MIDI).0;
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_slot(track, synth(), None, None))
            .unwrap();
    });
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.press("space", false);
    r.advance(100);
    assert!(r.is_playing());
    let first = r.project(|p| {
        let notes = p.notes(p.clip(MIDI).unwrap().source);
        let first = notes.iter().min_by_key(|n| (n.start, n.key)).unwrap();
        first.id.raw()
    });
    let at = r.cx.read(|cx| {
        let roll = r.shell.read(cx).roll.read(cx);
        roll.middle_of(first).unwrap()
    });
    r.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    r.advance(100);
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    r.cx.read(|cx| {
        assert_eq!(r.shell.read(cx).roll.read(cx).selection(), &[first]);
    });
    r.press("shift-r", false);
    nothing_to_capture(&mut r);
}

#[gpui::test]
fn what_an_agent_chooses_for_recordings_is_kept(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let other = OverlappingAudio::NewRegion;
    r.document
        .update(r.cx, |w, _| w.session_mut().set_overlapping_audio(other));
    r.tick();
    r.cx.update(|window, cx| r.shell.update(cx, |s, cx| s.put_away(window, cx)));
    let (saved, _) = crate::settings::Settings::load(r.parts.folder()).unwrap();
    assert_eq!(saved.overlapping_audio, other);
}

#[gpui::test]
fn whether_notes_become_takes_is_chosen_in_the_same_menus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let chosen = |r: &mut Rig| {
        let (saved, _) = crate::settings::Settings::load(r.parts.folder()).unwrap();
        let session = r
            .document
            .read_with(r.cx, |w, _| w.session().preferences().clone());
        assert_eq!(saved.overlapping_midi, session.overlapping_midi);
        assert_eq!(session.overlapping_audio, OverlappingAudio::TakeFolder);
        session.overlapping_midi
    };
    assert_eq!(chosen(&mut r), OverlappingMidi::Merge);
    let button = r.center("record");
    r.right_click(button);
    // The group for audio has an item with the same name. This one is above Merge.
    let [heading, below] = [OVERLAPPING_MIDI.0, "Merge"].map(|it| r.center(it));
    r.click(point(below.x, (heading.y + below.y) / 2.0));
    assert_eq!(chosen(&mut r), OverlappingMidi::TakeFolder);
    r.right_click(button);
    r.click_widget("Merge");
    assert_eq!(chosen(&mut r), OverlappingMidi::Merge);
    // The Record menu of the menu bar.
    let overlapping = OverlappingMidi::TakeFolder;
    r.cx.dispatch_action(SetOverlappingMidi { overlapping });
    assert_eq!(chosen(&mut r), OverlappingMidi::TakeFolder);
}

#[gpui::test]
fn playing_round_a_cycle_opens_a_folder_with_the_takes(cx: &mut TestAppContext) {
    play_two_passes(cx, false);
}

#[gpui::test]
fn capture_after_stopping_opens_the_folder_with_both_passes(cx: &mut TestAppContext) {
    play_two_passes(cx, true);
}

fn play_two_passes(cx: &mut TestAppContext, capture: bool) {
    use moss_project_session::LiveEvent;
    let mut r = Rig::new(cx);
    let track = r.clip(MIDI).0;
    let start = r.project(|p| p.end()) + BAR;
    let overlapping = OverlappingMidi::TakeFolder;
    r.cx.dispatch_action(SetOverlappingMidi { overlapping });
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_slot(track, synth(), None, None));
        w.select_track(track, cx);
        let cycle = Some((start, start + BAR));
        w.with_session(cx, |session| session.set_cycle(cycle, true));
        w.session_mut().seek(start);
    });
    r.press(if capture { "space" } else { "r" }, false);
    let bar = 4.0 * 60.0 / r.project(Project::bpm).get();
    let millis = |bars: f64| (bars * bar * 1000.0) as u64;
    // Only R has a bar to count in.
    r.advance(millis(if capture { 0.5 } else { 1.5 }));
    let play = |r: &mut Rig, event| {
        r.document
            .update(r.cx, |w, _| w.session_mut().play_live(event));
    };
    for key in [60, 62] {
        play(&mut r, LiveEvent::NoteOn { key, velocity: 100 });
        r.advance(50);
        play(&mut r, LiveEvent::NoteOff { key });
        r.advance(millis(1.0) - 50);
    }
    r.press("space", false);
    if capture {
        r.press("shift-r", false);
    }
    r.tick();
    let [clip] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    let takes = r.project(|p| {
        let folder = p.takes_of(p.clip(clip).unwrap()).unwrap();
        folder.takes.len()
    });
    assert_eq!(takes, 2);
    assert!(r.timeline(|t| t.shows_takes(clip)));
}

#[gpui::test]
fn listening_to_another_take_changes_neither_the_song_nor_the_selection(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    let track = f.rig.clip(DRUMS).0;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(Some(track), vec![DRUMS], cx);
    });
    let snapshot = |f: &Folder| {
        f.rig.cx.read(|cx| {
            let w = f.rig.document.read(cx);
            let clip = w.project().clip(f.clip).unwrap();
            (
                clip.clone(),
                w.project().takes_of(clip).unwrap().clone(),
                w.selection().track,
                w.selection().regions.clone(),
                w.session().history().len(),
            )
        })
    };
    let before = snapshot(&f);
    let drag = f.rig.timeline(|t| t.before_drag.clone());
    let away = f.in_lane(3, 5.);
    f.hold_speaker(2);
    assert!(f.rig.timeline(|t| t.before_drag == drag));
    let none = Modifiers::default();
    f.rig.cx.simulate_mouse_move(away, MouseButton::Left, none);
    f.rig.tick();
    assert!(f.audition().unwrap().is_held);
    assert_eq!(snapshot(&f), before);
    f.rig.cx.simulate_mouse_up(away, MouseButton::Left, none);
    f.check_released();
    assert_eq!(snapshot(&f), before);
}

#[gpui::test]
fn the_speaker_lets_go_even_if_the_release_was_missed(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    f.rig.click_widget("tool-scissors");
    let at = f.speaker(3);
    f.rig.cx.simulate_mouse_move(at, None, Modifiers::default());
    let cursor = f.rig.timeline(|t| t.cursor);
    assert_eq!(cursor, Some(gpui::CursorStyle::PointingHand));
    f.hold_speaker(3);
    f.rig.cx.simulate_mouse_move(at, None, Modifiers::default());
    f.check_released();
}

#[gpui::test]
fn the_speaker_works_with_the_gain_tool_and_changes_no_gain(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    let (track, start) = (f.rig.clip(DRUMS).0, f.start);
    f.rig.document.update(f.rig.cx, |w, cx| {
        let clip = DRUMS;
        w.edit(cx, |e| {
            e.move_clips(&[ClipTarget { clip, track, start }])?;
            e.set_clip_gain(&[clip], 3.)
        })
        .unwrap();
    });
    f.rig.frames();
    f.rig.click_widget("tool-gain");
    let state = |f: &Folder| {
        f.rig.cx.read(|cx| {
            let session = f.rig.document.read(cx).session();
            let clip = session.project().clip(DRUMS).unwrap();
            let steps = session.history().len();
            (session.region_gain(clip), clip.gain_db, steps)
        })
    };
    let (gain, _, steps) = state(&f);
    let at = f.speaker(2);
    // With ⌥, a click of this tool sets the gain to 0 dB.
    for alt in [false, true] {
        let m = Modifiers {
            alt,
            ..Default::default()
        };
        f.rig.cx.simulate_mouse_move(at, None, m);
        let cursor = f.rig.timeline(|t| t.cursor);
        assert_eq!(cursor, Some(gpui::CursorStyle::PointingHand));
        f.rig.cx.simulate_mouse_down(at, MouseButton::Left, m);
        let away = at + point(px(0.), px(40.));
        f.rig.cx.simulate_mouse_move(away, MouseButton::Left, m);
        f.rig.tick();
        assert!(f.audition().unwrap().is_held);
        f.rig.cx.simulate_mouse_up(away, MouseButton::Left, m);
        f.check_released();
        assert_eq!(state(&f), (gain, gain, steps));
    }

    // The release of a gain was missed. The press on the speaker writes it.
    let row = f.rig.project(|p| {
        let tracks = p.tracks_in_order();
        tracks.iter().position(|it| it.id == track).unwrap()
    });
    let from = f.rig.at(start + BEAT, row);
    let to = from - point(px(0.), px(9.2));
    f.rig.drag_moves(from, to, Modifiers::default());
    assert_eq!(state(&f), (gain + 6., gain, steps));
    f.hold_speaker(2);
    assert_eq!(state(&f), (gain + 6., gain + 6., steps + 1));
    let none = Modifiers::default();
    f.rig.cx.simulate_mouse_up(at, MouseButton::Left, none);
    f.check_released();
    assert_eq!(state(&f), (gain + 6., gain + 6., steps + 1));
}

#[gpui::test]
fn whatever_takes_the_speaker_away_ends_listening(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    f.hold_speaker(1);
    f.rig.press("escape", false);
    f.check_released();
    assert_eq!(f.rig.selected(), [f.clip]);

    f.rig.cx.update(|window, _| window.activate_window());
    f.hold_speaker(1);
    f.rig.cx.deactivate_window();
    f.check_released();

    f.hold_speaker(1);
    f.rig.press("alt-f", false);
    assert!(!f.is_open());
    f.check_released();

    f.rig.press("alt-f", false);
    f.hold_speaker(1);
    f.rig.press("cmd-z", false);
    f.check_released();
}

#[gpui::test]
fn a_double_click_on_the_speaker_leaves_the_roll_closed(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    let at = f.speaker(2);
    f.rig.double_click(at);
    f.check_released();
    assert!(f.rig.shell(|s| s.layout.lower.is_none()));
    assert_eq!(f.name(), "Take 3");
    f.rig.right_click(at);
    let take = Some(f.take_ids()[1]);
    let menu = Popup::Takes { clip: f.clip, take };
    assert_eq!(f.rig.shell(|s| s.open_popup), Some(menu));
}

#[gpui::test]
fn a_missing_take_explains_why_it_cannot_be_heard(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let before = f.played();
    let at = f.speaker(2);
    f.rig
        .cx
        .simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    assert!(f.audition().is_none());
    assert!(f.rig.timeline(|t| t.gesture.is_none()));
    f.rig.cx.read(|cx| {
        let notice = f.rig.document.read(cx).notices.banner().unwrap();
        assert!(notice.is_problem);
        assert_eq!(
            &*notice.text,
            concat!(
                "“Take 2” is not on this ",
                computer!(),
                " yet. Try again when its file has arrived."
            )
        );
    });
    f.rig
        .cx
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    assert_eq!(f.played(), before);
}

#[gpui::test]
fn the_speaker_stays_at_the_visible_edge_even_before_a_late_take(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let track = f.rig.clip(f.clip).0;
    let new = NewTakes {
        file: FileHash([78; 32]),
        frames: 4 * 48_000,
        bpm: f.rig.project(Project::bpm),
        takes: vec![NewTake {
            start: f.start + BAR,
            end: f.start + 2 * BAR,
            frame: 0.,
        }],
    };
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap();
    });
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.zoom_at(0., 4., extent);
        let x = t.viewport.x_of((f.start + BEAT) as f64);
        t.viewport.pan(-x, 0., extent);
        cx.notify();
    });
    f.rig.frames();
    let at = f.speaker(4);
    assert!(f.rig.at(f.start, f.row).x < f.rig.timeline(|t| t.areas.lanes.left()));
    assert!(f.rig.tick_at(at) < (f.start + BAR) as f64);
    f.rig.click(at);
    f.rig.cx.read(|cx| {
        let notice = f.rig.document.read(cx).notices.banner().unwrap();
        assert_eq!(
            &*notice.text,
            concat!(
                "“Take 4” is not on this ",
                computer!(),
                " yet. Try again when its file has arrived."
            )
        );
    });
}

#[gpui::test]
fn a_swipe_can_start_just_below_the_speaker(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let at = f.speaker(1);
    f.rig.cx.simulate_mouse_move(at, None, Modifiers::default());
    let cursor = f.rig.timeline(|t| t.cursor);
    assert_eq!(cursor, Some(gpui::CursorStyle::PointingHand));
    let from = f.in_lane(1, 0.) + point(px(5.), px(0.));
    let to = f.in_lane(1, 3.);
    f.rig.drag(from, to);
    assert_eq!(f.played(), [(0, 3, 1), (3, 8, 3)]);
}

#[gpui::test]
fn a_lane_too_narrow_for_the_speaker_still_chooses_the_take(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.trim_right(&[(f.clip, f.start + BEAT / 2)]))
            .unwrap();
    });
    f.rig.frames();
    let at = f.speaker(1);
    f.rig.click(at);
    assert_eq!(f.name(), "Take 1");
}

#[gpui::test]
fn a_take_outside_the_region_has_no_speaker(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let track = f.rig.clip(f.clip).0;
    let new = NewTakes {
        file: FileHash([78; 32]),
        frames: 48_000,
        bpm: f.rig.project(Project::bpm),
        takes: vec![NewTake {
            start: f.start + BAR,
            end: f.start + BAR + BEAT,
            frame: 0.,
        }],
    };
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap();
        w.edit(cx, |e| e.trim_right(&[(f.clip, f.start + BAR)]))
            .unwrap();
    });
    f.rig.frames();
    let at = f.speaker(4);
    let under = (f.rig.timeline).update(f.rig.cx, |t, cx| t.take_under(at, cx));
    assert!(under.is_none());
}

#[gpui::test]
fn the_play_button_plays_the_song_after_an_audition_from_rest(cx: &mut TestAppContext) {
    let mut f = Folder::with_synth(cx);
    f.listen_from_rest(BAR);
    f.rig.click_widget("play");
    assert!(f.audition().is_none());
    assert!(f.rig.transport().playing);
}

#[gpui::test]
fn ending_an_audition_from_rest_leaves_the_view(cx: &mut TestAppContext) {
    type End = fn(&mut Rig);
    let ends: [End; 2] = [
        |r| r.press("space", false),
        |r| r.shell.update(r.cx, |s, cx| s.press_stop(cx)),
    ];
    let mut f = Folder::with_synth(cx);
    for end in ends {
        f.listen_from_rest(40 * BAR);
        f.rig.timeline.update(f.rig.cx, |t, _| t.catch = false);
        f.rig.frames();
        let before = f.rig.timeline(|t| t.viewport);
        end(&mut f.rig);
        f.rig.tick();
        f.rig.frames();
        assert!(f.audition().is_none());
        assert_eq!(f.rig.playhead(), (40 * BAR) as f64);
        assert!(!f.rig.timeline(|t| t.catch));
        assert_eq!(f.rig.timeline(|t| t.viewport), before);
    }
}

#[gpui::test]
fn a_song_closed_while_a_take_plays_from_rest_keeps_the_playhead(cx: &mut TestAppContext) {
    use crate::project_window::layout::SavedWindow;
    let parts = support::Rig::without_project("window");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let pass = NewMidiTake {
        start: 0,
        end: BAR,
        notes: vec![NewNote {
            hold: Default::default(),
            start: 0,
            length: BEAT,
            key: 60,
            velocity: 100,
        }],
        ..Default::default()
    };
    let clip = session
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            e.add_slot(track, synth(), None, None)?;
            e.record_midi_takes(track, None, &[pass.clone(), pass], Some(1))
        })
        .unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.tick();
    r.document.update(r.cx, |w, _| {
        let session = w.session_mut();
        session.seek(8 * BAR);
        let project = session.project();
        let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
        let first = folder.takes[0].id;
        session.audition_take(clip, first, None, false).unwrap();
        assert!(session.auditioned_take().unwrap().is_playing);
    });
    assert!(r.playhead() < BAR as f64);
    let shell = r.shell.clone();
    (r.cx).update(|window, cx| shell.update(cx, |shell, cx| shell.put_away(window, cx)));
    let saved = r.cx.read(|cx| {
        let session = r.document.read(cx).session();
        let saved = SavedWindow::read(session.window_state()).unwrap();
        saved.with_extra(session.window_extra())
    });
    assert_eq!(saved.playhead, 8 * BAR);
}

#[gpui::test]
fn discarding_a_recording_returns_to_where_the_playhead_stood_before_listening(
    cx: &mut TestAppContext,
) {
    let mut f = Folder::with_synth(cx);
    f.listen_from_rest(BAR);
    f.rig.press("r", false);
    assert!(f.rig.transport().recording);
    f.rig
        .document
        .update(f.rig.cx, Workspace::discard_recording);
    assert_eq!(f.rig.playhead() as Ticks, BAR);
}

#[gpui::test]
fn takes_of_notes_are_chosen_as_a_whole(cx: &mut TestAppContext) {
    let mut f = Folder::of_notes(cx);
    f.click_button(Button::Triangle);
    assert!(f.is_open());
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));
    // A drag does the same as a click.
    f.swipe(1, 2.0, 5.0);
    assert_eq!((f.name(), f.played()), ("Take 1".into(), vec![(0, 8, 1)]));
    let at = f.in_lane(2, 7.0);
    f.rig.click(at);
    assert_eq!(f.name(), "Take 2");
    f.swipe(2, 0.0, 6.0);
    assert_eq!(f.name(), "Take 2");
    f.rig.press("cmd-z", false);
    assert_eq!(f.name(), "Take 1", "what is chosen already is no edit");
    f.rig.press("shift-cmd-up", false);
    assert_eq!(f.name(), "Take 2");

    // Two clicks also open the Piano Roll for it, as in Logic.
    let (clip, at) = (f.clip, f.in_lane(3, 7.0));
    let opened = std::rc::Rc::new(std::cell::Cell::new(None));
    let result = opened.clone();
    f.rig.shell.update(f.rig.cx, |_, cx| {
        cx.subscribe(
            &f.rig.timeline,
            move |_, _, event: &crate::timeline::OpenEditor, _| result.set(Some(event.0)),
        )
        .detach();
    });
    f.rig.double_click(at);
    assert_eq!(f.name(), "Take 3");
    assert_eq!(opened.get(), Some(clip));
}

#[gpui::test]
fn the_menus_offer_for_takes_of_notes_only_what_they_can_do(cx: &mut TestAppContext) {
    let mut f = Folder::of_notes(cx);
    let menus = [
        Popup::Takes {
            clip: f.clip,
            take: None,
        },
        Popup::Region,
    ];
    let (shell, rig) = (f.rig.shell.clone(), &mut f.rig);
    for menu in menus {
        let labels = shell.update_in(rig.cx, |s, window, cx| s.labels(menu, window, cx));
        let has = |label: &str| labels.iter().any(|it| it.contains(label));
        assert!(has("Flatten Take Folder") && has("Unpack"), "{labels:?}");
        assert!(has("Flatten and Merge"), "{labels:?}");
        for wrong in ["New Comp", "New Tracks", "Quick Swipe"] {
            assert!(!has(wrong), "{wrong} in {labels:?}");
        }
    }
    let clip = f.clip;
    let title = f.rig.project(|p| p.clip(clip).unwrap().kind);
    let title = crate::timeline::takes::buttons(
        gpui::Bounds::from_corners(point(px(0.), px(0.)), point(px(300.), px(16.))),
        title,
    );
    let buttons: Vec<_> = title.iter().map(|it| it.0).collect();
    assert_eq!(buttons, [Button::Triangle, Button::Menu]);
}

#[gpui::test]
fn takes_of_notes_are_cut_and_pasted_with_the_region(cx: &mut TestAppContext) {
    let mut f = Folder::of_notes(cx);
    let (old, start) = (f.clip, f.start);
    f.rig.press("cmd-x", false);
    assert!(f.rig.project(|p| p.clip(old).is_none()));
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(start + 4 * BAR));
    f.rig.press("cmd-v", false);
    let new = f.rig.selected()[0];
    let shown = |p: &Project, clip: &Clip| {
        let folder = p.takes_of(clip).unwrap();
        let keys = folder.takes.iter().map(|take| p.notes(take.source)[0].key);
        let name = folder.name_of(clip.chosen.unwrap().choice).to_owned();
        (clip.start, clip.length, keys.collect::<Vec<_>>(), name)
    };
    let pasted = f.rig.project(|p| shown(p, p.clip(new).unwrap()));
    let expected = (start + 4 * BAR, 2 * BAR, vec![60, 62, 64], "Take 3".into());
    assert_eq!(pasted, expected);
    // It has notes of its own if the first one comes back.
    f.rig.press("cmd-z", false);
    f.rig.press("cmd-z", false);
    f.rig.press("shift-cmd-z", false);
    f.rig.press("cmd-v", false);
    let folders = f
        .rig
        .project(|p| p.clips().filter(|c| c.chosen.is_some()).count());
    assert_eq!(folders, 1);
}

#[gpui::test]
fn swiping_over_takes_puts_a_comp_together(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));

    // Nothing is changed before the button is released, but one sees it.
    let (from, to) = (f.in_lane(1, 2.0), f.in_lane(1, 5.0));
    f.rig.drag_moves(from, to, Modifiers::default());
    assert_eq!(f.played(), [(0, 8, 3)]);
    let strokes = f.rig.cx.read(|cx| {
        let t = f.rig.timeline.read(cx);
        let Some(crate::timeline::Gesture::Swipe(swipe)) = &t.gesture else {
            panic!()
        };
        t.strokes(swipe, cx).len()
    });
    assert_eq!(strokes, 1);
    let none = Modifiers::default();
    f.rig.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(f.name(), "Comp A");
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);

    f.swipe(2, 5.0, 7.0);
    let before = vec![(0, 2, 3), (2, 5, 1), (5, 7, 2), (7, 8, 3)];
    assert_eq!(f.played(), before);

    // One edge for both of its neighbours, from either side.
    f.swipe(2, 5.0, 4.0);
    assert_eq!(f.played(), [(0, 2, 3), (2, 4, 1), (4, 7, 2), (7, 8, 3)]);
    f.swipe(1, 3.99, 5.0);
    assert_eq!(f.played(), before);

    // The part as a whole. What it leaves goes to what was before it.
    f.swipe(1, 3.0, 4.0);
    assert_eq!(f.played(), [(0, 3, 3), (3, 6, 1), (6, 7, 2), (7, 8, 3)]);
    f.rig.press("cmd-z", false);
    assert_eq!(f.played(), before);

    // A click somewhere else takes the part there from another take.
    let at = f.in_lane(3, 6.0);
    f.rig.click(at);
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);
    f.rig.press("cmd-z", false);
    // On what is chosen already, it does nothing, but with shift it is silent.
    let at = f.in_lane(2, 6.0);
    f.rig.click(at);
    assert_eq!(f.played(), before);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    f.rig.cx.simulate_click(at, shift);
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (7, 8, 3)]);

    // Each was one step.
    for _ in 0..4 {
        f.rig.press("cmd-z", false);
    }
    assert_eq!(f.played(), [(0, 2, 3), (2, 5, 1), (5, 8, 3)]);
    f.rig.press("cmd-z", false);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));
}

#[gpui::test]
fn a_click_chooses_a_take_if_nothing_is_put_together_or_quick_swipe_is_off(
    cx: &mut TestAppContext,
) {
    let mut f = Folder::open(cx);
    let at = f.in_lane(1, 4.0);
    f.rig.click(at);
    assert_eq!(f.name(), "Take 1");
    f.swipe(2, 1.0, 3.0);
    assert_eq!(f.name(), "Comp A");
    f.rig.press("alt-q", false);
    assert!(!f.rig.timeline(|t| t.takes.quick_swipe));
    f.swipe(3, 1.0, 3.0);
    assert_eq!((f.name(), f.played()), ("Take 3".into(), vec![(0, 8, 3)]));
    f.click_button(Button::QuickSwipe);
    assert!(f.rig.timeline(|t| t.takes.quick_swipe));

    // Up and down as in the menu: comps first, then the newest take.
    for name in ["Comp A", "Comp A"] {
        f.rig.press("cmd-shift-up", false);
        assert_eq!(f.name(), name);
    }
    for name in ["Take 3", "Take 2", "Take 1", "Take 1"] {
        f.rig.press("cmd-shift-down", false);
        assert_eq!(f.name(), name);
    }
}

#[gpui::test]
fn the_menu_of_a_take_folder_chooses_renames_and_deletes(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    f.click_button(Button::Triangle);
    assert!(f.is_open());
    f.click_button(Button::Menu);
    assert_eq!(
        f.rig.shell(|s| s.open_popup.map(Popup::id)),
        Some("menu-takes")
    );
    f.rig.click_widget("Take 2");
    f.rig.frames();
    assert_eq!(f.name(), "Take 2");

    // Of the one under the pointer, not of the one that is heard.
    let at = f.in_lane(1, 4.0);
    f.rig.right_click(at);
    f.rig.click_widget("Rename “Take 1”…");
    f.rig.frames();
    f.rig
        .cx
        .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    f.rig.enter_text("Whispered");
    assert_eq!(f.name(), "Take 2");
    f.rig.right_click(at);
    f.rig.click_widget("Delete “Whispered”");
    assert_eq!(f.take_ids().len(), 2);
    f.rig.press("cmd-z", false);
    f.click_button(Button::Menu);
    f.rig.click_widget("Whispered");
    assert_eq!(
        (f.name(), f.played()),
        ("Whispered".into(), vec![(0, 8, 1)])
    );

    f.click_button(Button::Menu);
    f.rig.click_widget("New Comp");
    f.rig.frames();
    assert_eq!((f.name(), f.played()), ("Comp A".into(), vec![(0, 8, 1)]));
    f.swipe(3, 2.0, 5.0);
    f.click_button(Button::Menu);
    f.rig.click_widget("Flatten Take Folder");
    let pieces = f.rig.selected();
    assert_eq!(pieces.len(), 3);
    let plain = |p: &Project| (pieces.iter()).all(|id| p.clip(*id).unwrap().chosen.is_none());
    assert!(f.rig.project(plain));
}

/// The others are in `a_dialog_waits_for_the_end_of_a_drag`.
#[gpui::test]
fn the_dialog_for_the_name_of_a_take_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    let from = f.rig.at(f.start + BEAT, f.row);
    let to = f.rig.at(f.start + BEAT + BAR, f.row);
    f.rig.drag_moves(from, to, Modifiers::default());
    f.rig.cx.dispatch_action(RenameTake);
    f.rig.frames();
    assert!(f.rig.timeline(|t| t.dialog.is_none()));
    (f.rig.cx).simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.rig.clip(f.clip).1, f.start + BAR);
    f.rig.cx.dispatch_action(RenameTake);
    f.rig.frames();
    assert!(f.rig.timeline(|t| t.dialog.is_some()));
}

/// The new tracks would come between the others.
#[gpui::test]
fn unpacking_to_new_tracks_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    let [from, to] = [0, BAR].map(|way| f.rig.at(f.start + BEAT + way, f.row));
    let tracks = |f: &mut Folder| f.rig.project(|p| p.tracks_in_order().len());
    let before = tracks(&mut f);
    f.rig.drag_moves(from, to, Modifiers::default());
    f.rig.cx.dispatch_action(UnpackTakesToTracks);
    assert_eq!(tracks(&mut f), before);
    (f.rig.cx).simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.rig.clip(f.clip).1, f.start + BAR);
    f.rig.cx.dispatch_action(UnpackTakesToTracks);
    assert!(tracks(&mut f) > before);
}

pub(super) fn record_after_drums(cx: &mut TestAppContext, bars: f64) -> (Rig<'_>, ClipId) {
    let (mut r, drums) = audio::drums(cx);
    let track = r.clip(drums).0;
    let cycle = (2 * BAR, 3 * BAR);
    let (mut input, _) = sing_round(&mut r, track, cycle, OverlappingAudio::TakeFolder, bars);
    r.press("space", false);
    sing_until(&mut r, &mut input, |w| w.recording().is_empty());
    (r, drums)
}

fn recorded_comp(cx: &mut TestAppContext) -> (Folder<'_>, ClipId) {
    let (mut r, drums) = record_after_drums(cx, 2.1);
    let track = r.clip(drums).0;
    let mut f = Folder::selected(r, track, 2 * BAR);
    f.swipe(1, 2.0, 4.0);
    assert_eq!(f.played(), [(0, 2, 2), (2, 4, 1)]);
    (f, drums)
}

pub(super) fn finish_join(r: &mut Rig) {
    let joining = |w: &Workspace, _: &gpui::App| {
        w.session()
            .jobs()
            .iter()
            .any(|job| job.kind == JobKind::Rendering && job.name == "Joined Regions")
    };
    assert!(r.document.read_with(r.cx, joining));
    let start = std::time::Instant::now();
    while r.document.read_with(r.cx, joining) {
        assert!(start.elapsed() < support::LIMIT);
        std::thread::sleep(Duration::from_millis(2));
        r.tick();
    }
}

#[gpui::test]
fn joining_two_recordings_selects_the_new_region(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    let track = r.clip(drums).0;
    r.press("cmd-a", false);
    r.frames();
    let old = r.selected();
    assert_eq!(old.len(), 2);
    r.press("cmd-j", false);
    assert_eq!(r.selected(), old);
    finish_join(&mut r);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_eq!(r.clip(joined), (track, 0));
    assert!(r.project(|p| old.iter().all(|&id| p.clip(id).is_none())));
}

/// Selects two recordings and, on a track below, two halves that need no file.
fn select_on_two_tracks(r: &mut Rig, drums: ClipId) -> [ClipId; 2] {
    let track = r.clip(drums).0;
    r.press("cmd-a", false);
    r.document.update(r.cx, |w, cx| {
        let mut ids = w.selection().regions.clone();
        assert_eq!(ids.len(), 2);
        let length = w.project().clip(drums).unwrap().length;
        let halves = w.edit(cx, |e| {
            let track = e.add_track(TrackKind::Audio, "Room", None)?;
            let target = moss_project_model::ClipTarget {
                clip: drums,
                track,
                start: 0,
            };
            let left = e.copy_clips(&[target], false)?[0];
            Ok([left, e.split_clips(&[left], length / 2)?[0]])
        });
        let halves = halves.unwrap();
        ids.extend(halves);
        w.select(Some(track), ids, cx);
        halves
    })
}

/// One track needs no file and keeps its first region, the other one gets a new region.
#[gpui::test]
fn joining_on_two_tracks_selects_both_results(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    let track = r.clip(drums).0;
    let [other, _] = select_on_two_tracks(&mut r, drums);
    r.press("cmd-j", false);
    finish_join(&mut r);
    let selected = r.selected();
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&other));
    assert!(selected.iter().any(|&id| r.clip(id).0 == track));
}

#[gpui::test]
fn joining_on_two_tracks_follows_only_the_half_selected_while_waiting(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    let [left, right] = select_on_two_tracks(&mut r, drums);
    r.press("cmd-j", false);
    r.document.update(r.cx, |w, cx| {
        w.select(Some(w.project().clip(left).unwrap().track), vec![left], cx);
    });
    finish_join(&mut r);
    assert!(r.project(|p| p.clip(right).is_none() && p.clip(drums).is_none()));
    assert_eq!(r.selected(), [left]);
}

#[gpui::test]
fn joining_in_a_closed_stack_selects_the_new_region(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    let track = r.clip(drums).0;
    r.press("cmd-a", false);
    r.document.update(r.cx, |w, cx| {
        let mut ids = w.selection().regions.clone();
        ids.retain(|&id| w.project().clip(id).is_some_and(|c| c.track == track));
        let folder = moss_project_model::StackKind::Folder;
        let main = w.change(cx, |s| s.create_track_stack(&[track], folder, "", None));
        let main = main.unwrap();
        w.toggle_stack(main, false, false, cx);
        assert!(w.session().closed(main, false));
        w.select(Some(main), ids, cx);
    });
    r.press("cmd-j", false);
    finish_join(&mut r);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_eq!(r.clip(joined), (track, 0));
}

#[gpui::test]
fn flatten_and_merge_keeps_the_folder_name(cx: &mut TestAppContext) {
    let (mut f, _) = recorded_comp(cx);
    f.rig.press("alt-shift-r", false);
    f.rig.enter_text("Chorus");
    f.click_button(Button::Menu);
    f.rig.click_widget("Flatten and Merge");
    finish_join(&mut f.rig);
    let [joined] = f.rig.selected()[..] else {
        panic!("{:?}", f.rig.selected())
    };
    f.rig.project(|p| {
        let clip = p.clip(joined).unwrap();
        assert!(clip.chosen.is_none());
        assert_eq!(clip.name, "Chorus");
    });
}

#[gpui::test]
fn flatten_and_merge_selects_results_from_midi_and_audio_folders(cx: &mut TestAppContext) {
    let (mut f, _) = recorded_comp(cx);
    let audio = f.clip;
    let midi = f.rig.document.update(f.rig.cx, |w, cx| {
        let midi = w
            .edit(cx, |e| {
                let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
                let passes = [60, 62].map(|key| NewMidiTake {
                    start: 8 * BAR,
                    end: 9 * BAR,
                    notes: vec![NewNote {
                        start: 8 * BAR,
                        length: BEAT,
                        key,
                        velocity: 100,
                        hold: Default::default(),
                    }],
                    ..Default::default()
                });
                e.record_midi_takes(track, None, &passes, Some(1))
            })
            .unwrap();
        let track = w.project().clip(audio).unwrap().track;
        w.select(Some(track), vec![audio, midi], cx);
        midi
    });
    f.rig.cx.dispatch_action(crate::commands::FlattenAndMerge);
    finish_join(&mut f.rig);
    let selected = f.rig.selected();
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&midi));
    f.rig.project(|p| {
        assert!(p.clip(audio).is_none());
        assert!(
            selected
                .iter()
                .all(|&id| p.clip(id).unwrap().chosen.is_none())
        );
    });
}

#[gpui::test]
fn joining_two_takes_leaves_a_later_selection_alone(cx: &mut TestAppContext) {
    let (mut f, drums) = recorded_comp(cx);
    f.click_button(Button::Menu);
    f.rig.click_widget("Flatten Take Folder");
    let mut r = f.rig;
    r.frames();
    let pieces = r.selected();
    assert_eq!(pieces.len(), 2);
    r.press("cmd-j", false);
    r.document.update(r.cx, |w, cx| {
        w.select(w.selection().track, vec![drums], cx);
    });
    finish_join(&mut r);
    assert!(r.project(|p| pieces.iter().all(|&id| p.clip(id).is_none())));
    assert_eq!(r.selected(), [drums]);
}

/// The mouse button is still down when the region that it holds is gone.
#[gpui::test]
fn a_gain_in_the_hand_ends_with_its_region_when_the_join_arrives(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    r.press("cmd-a", false);
    r.press("cmd-j", false);
    r.click_widget("tool-gain");
    let from = r.at(BEAT, 0);
    let to = from - point(px(0.), px(9.2));
    r.drag_moves(from, to, Modifiers::default());
    let state = |r: &Rig, clip: ClipId| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            let clip = session.project().clip(clip).unwrap();
            let steps = session.editor().history().len();
            (session.region_gain(clip), clip.gain_db, steps)
        })
    };
    let (held, written, steps) = state(&r, drums);
    assert!(held > 5. && written == 0., "{held}, {written}");
    finish_join(&mut r);
    let [joined] = r.selected()[..] else {
        panic!("{:?}", r.selected())
    };
    assert_eq!(state(&r, joined), (0., 0., steps + 1));
    r.cx.simulate_mouse_move(from, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.tick();
    r.frames();
    assert!(r.timeline(|t| t.gesture.is_none()));
    assert_eq!(state(&r, joined), (0., 0., steps + 1));
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(state(&r, drums).0, 0.);
}

/// This track needs no file, so its first region stays. As if the join had been done at once,
/// the gain is that of the whole region.
#[gpui::test]
fn a_gain_in_the_hand_goes_on_with_the_region_that_a_join_lengthens(cx: &mut TestAppContext) {
    let (mut r, drums) = record_after_drums(cx, 0.75);
    let [left, right] = select_on_two_tracks(&mut r, drums);
    r.press("cmd-j", false);
    r.document.update(r.cx, |w, cx| {
        w.select(w.selection().track, vec![left], cx);
    });
    r.frames();
    r.click_widget("tool-gain");
    let from = r.at(BEAT / 2, 1);
    let to = from - point(px(0.), px(9.2));
    r.drag_moves(from, to, Modifiers::default());
    let gain = |r: &Rig| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            let clip = session.project().clip(left).unwrap();
            (session.region_gain(clip), clip.gain_db)
        })
    };
    assert_eq!(gain(&r), (6., 0.));
    finish_join(&mut r);
    assert!(r.project(|p| p.clip(right).is_none()));
    assert_eq!(gain(&r), (6., 0.));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    r.tick();
    assert_eq!(gain(&r), (6., 6.));
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(gain(&r), (0., 0.));
    assert!(r.project(|p| p.clip(right).is_none()));
}

/// The speaker of a take is still held down when the merged region takes the place of the
/// folder.
#[gpui::test]
fn a_held_speaker_is_silent_when_the_merged_region_arrives(cx: &mut TestAppContext) {
    let (mut f, _) = recorded_comp(cx);
    let clip = f.clip;
    f.click_button(Button::Menu);
    f.rig.click_widget("Flatten and Merge");
    f.hold_speaker(1);
    let at = f.speaker(1);
    let rest = f
        .rig
        .cx
        .read(|cx| f.rig.document.read(cx).session().resting_playhead());
    finish_join(&mut f.rig);
    assert!(f.audition().is_none());
    let r = &mut f.rig;
    assert!(r.project(|p| p.clip(clip).is_none()));
    assert_eq!(r.playhead(), rest);
    assert!(!r.is_playing());
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    r.press("cmd-z", false);
    r.frames();
    f.check_released();
    assert!(f.rig.project(|p| p.clip(clip).unwrap().chosen.is_some()));
    assert!(!f.rig.is_playing());
    let heard = f.rig.advance(200);
    assert!(heard[heard.len() / 2..].iter().all(|x| x.abs() < 0.001));
}

#[gpui::test]
fn the_lanes_of_takes_push_the_other_tracks_down(cx: &mut TestAppContext) {
    let mut f = Folder::new(cx);
    let (row, lanes) = (f.row, 3.0 * TAKE_HEIGHT);
    let top = |f: &mut Folder, row| f.rig.timeline(|t| t.y_of_row(row));
    let before = [row, row + 1].map(|row| top(&mut f, row));
    // In the next track now, and in the lane of the newest take later.
    let below = f.in_lane(3, 4.0);
    let track =
        |f: &mut Folder, at| (f.rig.cx).read(|cx| f.rig.timeline.read(cx).track_under(at, cx));
    let next = f.rig.project(|p| p.tracks_in_order()[row + 1].id);
    assert_eq!(track(&mut f, below), Some(next));

    f.rig.press("alt-f", false);
    let after = [row, row + 1].map(|row| top(&mut f, row));
    assert_eq!(after, [before[0], before[1] + lanes]);
    let own = f.rig.clip(f.clip).0;
    assert_eq!(track(&mut f, below), Some(own));
    let at = f.rig.at(f.start, row + 1);
    assert_eq!(track(&mut f, at), Some(next));
    // The header reaches as far down as the lanes.
    let header = f.rig.header(row, 60.0, 0.0);
    f.rig.click(point(header.x, below.y));
    assert_eq!(f.rig.selected_track(), own);

    // To the next track, over the lanes between them.
    let (from, to) = (
        f.rig.at(f.start + BEAT, row),
        f.rig.at(f.start + BEAT, row + 1),
    );
    f.rig.drag(from, to);
    let clip = f.clip;
    assert_eq!(f.rig.clip(clip), (next, f.start));
    assert_eq!(top(&mut f, row + 1), before[1], "they went with it");
    f.rig.press("cmd-z", false);

    // The lowest track can still be seen, and Z fits the lanes as well.
    let height = |f: &mut Folder| f32::from(f.rig.timeline(|t| t.areas.lanes.size.height));
    let tracks = f.rig.project(Project::track_count);
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.pan(0.0, -10_000.0, extent);
        cx.notify();
    });
    f.rig.cx.run_until_parked();
    let (bottom, visible) = (top(&mut f, tracks), height(&mut f));
    assert!((bottom - visible).abs() < 0.5, "{bottom} {visible}");
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("z", false);
    f.rig.cx.run_until_parked();
    let (top, bottom) = (top(&mut f, row), top(&mut f, row + 1));
    assert!(top.abs() < 0.5 && bottom <= visible + 0.5, "{top} {bottom}");
}

#[gpui::test]
fn a_take_folder_can_be_copied_cut_and_split(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2.0, 5.0);
    let played = vec![(0, 2, 3), (2, 5, 1), (5, 8, 3)];
    let to = f.start + 2 * BAR;
    f.rig.press("cmd-c", false);
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to));
    f.rig.press("cmd-v", false);
    let [copy] = f.rig.selected()[..] else {
        panic!()
    };
    assert_ne!(copy, f.clip);
    assert_eq!(f.played_by(copy), played);
    // What is done to one does not change the other.
    f.swipe(2, 0.0, 1.0);
    assert_eq!(f.played_by(copy), played);
    f.rig.press("cmd-z", false);

    let clip = f.clip;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("cmd-x", false);
    assert!(f.rig.project(|p| p.clip(clip).is_none()));
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to + 2 * BAR));
    f.rig.press("cmd-v", false);
    let [pasted] = f.rig.selected()[..] else {
        panic!()
    };
    assert_eq!(f.played_by(pasted), played);
    eprintln!(
        "DBG {:?} to {to} head {}",
        f.rig.clip(pasted),
        f.rig.playhead()
    );

    // Both halves keep their takes.
    f.rig.press("alt-f", false);
    f.rig
        .document
        .update(f.rig.cx, |w, _| w.session_mut().seek(to + 3 * BAR));
    f.rig.tick();
    f.rig.press("cmd-t", false);
    let halves = f.rig.selected();
    assert_eq!(halves.len(), 2);
    assert_eq!(f.played_by(halves[0]), [(0, 2, 3), (2, 4, 1)]);
    assert_eq!(f.played_by(halves[1]), [(0, 1, 1), (1, 4, 3)]);
    assert!(
        halves
            .iter()
            .all(|id| f.rig.timeline(|t| t.shows_takes(*id)))
    );
}

#[gpui::test]
fn join_needs_two_regions_per_track_and_pack_needs_one_track(cx: &mut TestAppContext) {
    use crate::commands::{Join, PackTakes};

    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let ids = [0x1001, 0x1009, 0x1002, 0x100a].map(ClipId::from_raw);
    for (count, join, pack) in [(2, true, true), (3, false, false), (4, true, false)] {
        r.document.update(r.cx, |w, cx| {
            w.select(Some(track), ids[..count].to_vec(), cx);
        });
        r.frames();
        r.cx.update(|window, cx| {
            assert_eq!(window.is_action_available(&Join, cx), join);
            assert_eq!(window.is_action_available(&PackTakes, cx), pack);
        });
    }
}

#[gpui::test]
fn regions_are_packed_and_unpacked(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let tracks = f.rig.project(Project::track_count);
    f.rig.press("ctrl-shift-cmd-u", false);
    assert_eq!(f.rig.project(Project::track_count), tracks + 2);
    assert!(
        f.rig
            .project(|p| p.clips().all(|clip| clip.chosen.is_none()))
    );
    f.rig.press("cmd-z", false);

    let clip = f.clip;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![clip], cx);
    });
    f.rig.press("ctrl-cmd-u", false);
    let regions = f.rig.selected();
    assert_eq!(regions.len(), 3);
    f.rig.press("ctrl-cmd-f", false);
    let [packed] = f.rig.selected()[..] else {
        panic!()
    };
    f.clip = packed;
    assert!(f.is_open());
    assert_eq!(f.take_ids().len(), 3);
}

#[gpui::test]
fn gain_scales_the_region_comp_and_take_once(cx: &mut TestAppContext) {
    use crate::widgets::theme;

    let mut r = Rig::new(cx);
    let track = r.clip(DRUMS).0;
    let ink = r.project(|p| theme::track(p.track(track).unwrap().created).wave);
    let gain = |r: &mut Rig, id, db| {
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| e.set_clip_gain(&[id], db)).unwrap();
        });
        r.frames();
    };
    // Just inside the first hit, clear of the vertical edge of the take.
    let column = |r: &mut Rig, take: bool, color| {
        let lane = r.timeline(|t| t.lane_bounds(1));
        let x = lane.left() + px(2.5);
        let rows = if take {
            lane.bottom()..lane.bottom() + px(2. * TAKE_HEIGHT)
        } else {
            lane.top()..lane.bottom()
        };
        r.cx.update(|window, _| {
            window
                .painted_quads()
                .iter()
                .filter(|q| q.background.as_solid() == Some(color))
                .map(|q| q.bounds.map(|v| px(v.0 / window.scale_factor())))
                .filter(|b| b.left() <= x && x < b.right() && rows.contains(&b.center().y))
                .max_by_key(|b| b.size.height)
                .unwrap()
        })
    };
    let height = |r: &mut Rig, take| column(r, take, ink).size.height;
    r.frames();
    let full = height(&mut r, false);
    gain(&mut r, DRUMS, -6.0206);
    assert!(
        (height(&mut r, false) - full / 2.).abs() <= px(1.),
        "region"
    );

    gain(&mut r, DRUMS, 0.);
    r.document.update(r.cx, |w, cx| {
        w.select(Some(track), vec![DRUMS, ClipId::from_raw(0x1009)], cx);
    });
    r.press("ctrl-cmd-f", false);
    r.frames();
    let folder = r.selected()[0];
    let take = height(&mut r, true);
    let gain = |r: &mut Rig, id, db| {
        r.document.update(r.cx, |w, _| {
            w.session_mut().hold_region_gains([(id, db)].into());
        });
        r.tick();
    };
    gain(&mut r, folder, -6.0206);
    assert!((height(&mut r, false) - full / 2.).abs() <= px(1.), "comp");
    assert!((height(&mut r, true) - take / 2.).abs() <= px(1.), "take");

    gain(&mut r, folder, 30.);
    for take in [false, true] {
        assert!(column(&mut r, take, ink).size.width > px(1.));
        assert!(column(&mut r, take, theme::alarm()).size.width > px(1.));
    }
}

#[gpui::test]
fn the_audio_editor_shows_what_a_comp_plays(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2.0, 5.0);
    f.rig.press("e", false);
    f.rig.frames();
    let editor = f.rig.shell(|s| s.audio.clone());
    let names = f.rig.cx.read(|cx| {
        let editor = editor.read(cx);
        let regions = editor.regions().iter();
        let regions = regions.filter(|it| it.clip.id == f.clip);
        regions.map(|it| it.name.clone()).collect::<Vec<_>>()
    });
    let takes = names.iter().map(|name| name.rsplit(": ").next());
    let takes: Vec<_> = takes.flatten().collect();
    assert_eq!(takes, ["Take 3", "Take 1", "Take 3"]);
}

#[gpui::test]
fn undo_during_a_swipe_does_not_recreate_the_comp_on_release(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let (from, to) = (f.in_lane(2, 1.), f.in_lane(2, 4.));
    f.rig.drag_moves(from, to, Modifiers::default());
    f.rig.press("cmd-z", false);
    assert_eq!(f.name(), "Take 3");
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.name(), "Take 3");
}

#[gpui::test]
fn trimming_away_a_held_part_cancels_the_swipe(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 6.);
    let (from, to) = (f.in_lane(1, 4.), f.in_lane(1, 5.));
    f.rig.drag_moves(from, to, Modifiers::default());
    let cut = (f.clip, f.start + BEAT);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.trim_right(&[cut])).unwrap();
    });
    f.rig.frames();
    assert!(f.rig.timeline(|t| t.gesture.is_none()));
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.played(), [(0, 1, 3)]);
}

#[gpui::test]
fn escaping_a_swipe_restores_the_selection(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![DRUMS], cx);
    });
    let (from, to) = (f.in_lane(2, 1.), f.in_lane(2, 4.));
    f.rig.drag_moves(from, to, Modifiers::default());
    assert_eq!(f.rig.selected(), [f.clip]);
    f.rig.press("escape", false);
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.name(), "Take 3");
    assert_eq!(f.rig.selected(), [DRUMS]);
}

#[gpui::test]
fn split_keeps_the_folder_open_when_an_earlier_selection_is_not_cut(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.select(w.selection().track, vec![DRUMS, f.clip], cx);
        w.session_mut().seek(f.start + BAR);
    });
    f.rig.tick();
    f.rig.press("cmd-t", false);
    let ids = f.rig.selected();
    assert_eq!(ids.len(), 3);
    assert!(f.rig.timeline(|t| t.shows_takes(ids[2])));
}

#[gpui::test]
fn a_click_near_a_seam_chooses_the_part_under_the_pointer(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let at = f.in_lane(1, 1.95);
    f.rig.click(at);
    assert_eq!(f.played(), [(0, 5, 1), (5, 8, 3)]);
    let at = f.in_lane(1, 4.95);
    f.rig.cx.simulate_click(
        at,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(f.played(), [(5, 8, 3)]);
}

#[gpui::test]
fn a_loop_repeat_never_has_a_triangle_even_at_the_left_of_the_window(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let end = f.start + 2 * BAR;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| {
            e.loop_clips(&[f.clip], moss_project_model::Loop::Until(end + 6 * BAR))
        })
        .unwrap();
    });
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        let dx = t.viewport.x_of(end as f64);
        t.viewport.pan(-dx, 0., extent);
        cx.notify();
    });
    f.rig.frames();
    let at = f
        .rig
        .timeline(|t| t.lane_bounds(f.row).origin + point(px(11.), px(10.)));
    f.rig.click(at);
    assert!(f.is_open());
}

#[gpui::test]
fn a_take_menu_closes_when_its_take_disappears(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let take = f.take_ids()[0];
    let at = f.in_lane(1, 4.);
    f.rig.right_click(at);
    assert!(f.rig.shell(|s| s.open_popup.is_some()));
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.delete_take(Choice::Take(take))).unwrap();
    });
    f.rig.frames();
    assert!(f.rig.shell(|s| s.open_popup.is_none()));
}

#[gpui::test]
fn blank_space_beside_a_short_take_cannot_replace_a_full_take(cx: &mut TestAppContext) {
    let mut f = Folder::with_passes(cx, &[8, 2, 8]);
    f.rig.press("alt-f", false);
    let empty = f.in_lane(2, 6.);
    f.rig.click(empty);
    assert_eq!(f.played(), [(0, 8, 3)]);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.trim_left(&[(f.clip, f.start + BAR)]))
            .unwrap();
    });
    f.rig.frames();
    f.rig.click(empty);
    assert_eq!(f.played(), [(0, 4, 3)]);
}

#[gpui::test]
fn zooming_tracks_keeps_the_middle_take_in_place(cx: &mut TestAppContext) {
    let mut f = Folder::with_passes(cx, &[8; 50]);
    f.rig.press("alt-f", false);
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.pan(0., -800., extent);
        cx.notify();
    });
    f.rig.frames();
    let middle = f.rig.timeline(|t| t.areas.lanes.center().y);
    let at = (1..=50)
        .map(|n| f.in_lane(n, 4.))
        .find(|p| (p.y - middle).abs() <= px(20.))
        .unwrap();
    let top = f.rig.timeline(|t| t.lane_bounds(f.row).bottom());
    f.rig
        .timeline
        .update(f.rig.cx, |t, cx| t.zoom_tracks_by(2., cx));
    f.rig.frames();
    assert_eq!(f.rig.timeline(|t| t.lane_bounds(f.row).bottom()), top);
    f.rig.click(at);
    assert_ne!(f.name(), "Take 50");
}

#[gpui::test]
fn a_visible_lower_lane_still_works_under_a_smaller_folder(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let track = f.rig.clip(f.clip).0;
    let start = f.start + 2 * BAR;
    let pass = NewTake {
        start,
        end: start + BAR,
        frame: 0.,
    };
    let new = NewTakes {
        file: FileHash([78; 32]),
        frames: 4 * 48_000,
        bpm: f.rig.project(Project::bpm),
        takes: vec![pass, pass],
    };
    f.rig.document.update(f.rig.cx, |w, cx| {
        let clips = w.edit(cx, |e| e.record_takes(track, &new, "")).unwrap();
        let target = ClipTarget {
            clip: clips[0],
            track,
            start: f.start + BEAT,
        };
        w.edit(cx, |e| e.move_clips(&[target])).unwrap();
        w.select(Some(track), clips, cx);
    });
    f.rig.press("alt-f", false);
    let at = f.in_lane(1, 3.);
    f.rig.click(at);
    assert_eq!(f.name(), "Take 1");
}

#[gpui::test]
fn the_scissors_do_not_offer_swiping_over_a_take(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.click_widget("tool-scissors");
    let at = f.in_lane(1, 4.);
    f.rig
        .cx
        .simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    f.rig.click(at);
    assert_eq!(f.played(), [(0, 8, 3)]);
    assert_ne!(f.rig.timeline(|t| t.cursor), Some(gpui::CursorStyle::IBeam));
}

#[gpui::test]
fn the_audio_editor_uses_the_track_name_for_an_unnamed_folder(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.press("e", false);
    f.rig.frames();
    let editor = f.rig.shell(|s| s.audio.clone());
    let name = f.rig.cx.read(|cx| {
        let region = editor
            .read(cx)
            .regions()
            .iter()
            .find(|r| r.clip.id == f.clip)
            .unwrap();
        region.name.clone()
    });
    let track = f.rig.clip(f.clip).0;
    let title = f
        .rig
        .project(|p| format!("{}: Take 3", p.track(track).unwrap().name));
    assert_eq!(name, title);
}

#[gpui::test]
fn the_audio_editor_repeats_a_comp_in_folder_time(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let until = f.start + 3 * BAR;
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| {
            e.loop_clips(&[f.clip], moss_project_model::Loop::Until(until))
        })
        .unwrap();
    });
    f.rig.press("e", false);
    f.rig.frames();
    let editor = f.rig.shell(|s| s.audio.clone());
    f.rig.cx.read(|cx| {
        let pieces: Vec<_> = editor
            .read(cx)
            .regions()
            .iter()
            .filter(|r| r.clip.id == f.clip)
            .collect();
        assert_eq!(pieces.len(), 3);
        let heard = |beat| {
            pieces
                .iter()
                .position(|r| r.plays_at((f.start + beat * BEAT) as f64))
        };
        assert_eq!(heard(8), Some(0));
        assert_eq!(heard(11), Some(1));
        assert_eq!(heard(12), None);
    });
}

#[gpui::test]
fn the_title_of_a_tiny_folder_has_no_invisible_button(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.trim_right(&[(f.clip, f.start + BEAT / 2)]))
            .unwrap();
    });
    f.rig.frames();
    let x = f.rig.at(f.start, f.row).x + px(6.);
    let y = f.rig.timeline(|t| t.lane_bounds(f.row).top()) + px(10.);
    f.rig.click(point(x, y));
    assert!(f.is_open());
}

#[gpui::test]
fn shift_click_just_inside_a_seam_silences_the_part(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let at = f.in_lane(1, 4.95);
    f.rig.cx.simulate_click(
        at,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(f.played(), [(0, 2, 3), (5, 8, 3)]);
}

#[gpui::test]
fn a_swipe_keeps_its_start_when_the_view_scrolls_at_a_new_tempo(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.set_follow_tempo(&[f.clip], false))
            .unwrap();
        w.edit(cx, |e| {
            e.set_bpm(moss_project_model::Bpm::new(180.).unwrap())
        })
        .unwrap();
    });
    f.rig.frames();
    let (from, to) = (f.in_lane(1, 3.), f.in_lane(1, 6.));
    f.rig.drag_moves(from, to, Modifiers::default());
    f.rig.timeline.update(f.rig.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.pan(60., 0., extent);
        cx.notify();
    });
    let to = f.in_lane(1, 9.);
    f.rig
        .cx
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.played(), [(0, 3, 3), (3, 9, 1), (9, 12, 3)]);
}

#[gpui::test]
fn undo_within_the_same_comp_cancels_a_pending_swipe(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let before = f.played();
    f.swipe(2, 6., 7.);
    let (from, to) = (f.in_lane(2, 1.), f.in_lane(2, 4.));
    f.rig.drag_moves(from, to, Modifiers::default());
    f.rig.press("cmd-z", false);
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.played(), before);
}

#[gpui::test]
fn holding_a_short_take_previews_the_silence_after_it(cx: &mut TestAppContext) {
    let mut f = Folder::with_passes(cx, &[8, 2, 8]);
    f.rig.press("alt-f", false);
    let at = f.in_lane(2, 1.);
    f.rig
        .cx
        .simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    let preview = f.rig.cx.read(|cx| {
        let t = f.rig.timeline.read(cx);
        let w = t.document.read(cx);
        let clip = w.project().clip(f.clip).unwrap();
        crate::timeline::takes::paint::sections(t, w, clip, cx)
    });
    assert_eq!(f.played(), [(0, 8, 3)]);
    f.rig
        .cx
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    let heard = f.rig.project(|p| p.sections(p.clip(f.clip).unwrap()));
    assert_eq!(heard, preview);
    assert_eq!(f.played(), [(0, 2, 2)]);
}

#[gpui::test]
fn moving_a_seam_uses_the_current_neighbour(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    f.swipe(1, 2., 5.);
    let (from, to) = (f.in_lane(1, 2.), f.in_lane(1, 3.));
    f.rig.drag_moves(from, to, Modifiers::default());
    // The other person has chosen take 2 up to the seam we are moving.
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: 2 * BEAT,
        take: Some(f.take_ids()[1]),
    };
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.comp(f.clip, &[stroke])).unwrap();
    });
    f.rig
        .cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(f.played(), [(0, 3, 2), (3, 5, 1), (5, 8, 3)]);
}

#[gpui::test]
fn a_part_stays_under_the_pointer_in_another_tempo(cx: &mut TestAppContext) {
    let mut f = Folder::open(cx);
    let faster = (f.start + 2 * BEAT, f.rig.project(|p| p.bpm().get()) * 2.0);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| {
            e.add_points(moss_project_model::Automated::Tempo, &[faster])
        })
        .unwrap();
    });
    f.rig.cx.run_until_parked();
    f.rig.tick();
    f.swipe(1, 4.0, 6.0);
    assert_eq!(f.played(), [(0, 4, 3), (4, 6, 1), (6, 14, 3)]);
    f.swipe(1, 5.0, 7.0);
    assert_eq!(f.played(), [(0, 6, 3), (6, 8, 1), (8, 14, 3)]);
}

#[gpui::test]
fn an_alias_that_plays_another_take_is_still_one(cx: &mut TestAppContext) {
    let mut f = Folder::of_notes(cx);
    let (clip, start) = (f.clip, f.start);
    let track = f.rig.clip(clip).0;
    let target = moss_project_model::ClipTarget {
        clip,
        track,
        start: start + 4 * BAR,
    };
    let edit = f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| {
            let alias = e.copy_clips(&[target], true)?[0];
            let folder = e.project().takes_of(e.project().clip(alias).unwrap());
            let first = Choice::Take(folder.unwrap().takes[0].id);
            e.choose_take(alias, first)?;
            Ok(alias)
        })
    });
    let alias = edit.unwrap();
    let is_alias = |f: &Folder, id| f.rig.document.read_with(&*f.rig.cx, |w, _| w.is_alias(id));
    assert!(is_alias(&f, clip) && is_alias(&f, alias));
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| e.make_independent(&[alias]));
    });
    assert!(!is_alias(&f, clip) && !is_alias(&f, alias));
}

#[gpui::test]
fn copies_of_a_take_folder_stop_being_aliases_when_their_windows_only_touch(
    cx: &mut TestAppContext,
) {
    let f = Folder::of_notes(cx);
    let (clip, start) = (f.clip, f.start);
    let copy_start = start + 4 * BAR;
    f.rig.document.update(f.rig.cx, |w, cx| {
        let copy = w
            .edit(cx, |e| {
                let track = e.project().clip(clip).unwrap().track;
                let target = ClipTarget {
                    clip,
                    track,
                    start: copy_start,
                };
                let copy = e.copy_clips(&[target], true)?[0];
                let folder = e.project().takes_of(e.project().clip(copy).unwrap());
                let first = Choice::Take(folder.unwrap().takes[0].id);
                e.choose_take(copy, first)?;
                Ok(copy)
            })
            .unwrap();
        let original = w.project().clip(clip).unwrap();
        let alias = w.project().clip(copy).unwrap();
        assert_ne!(original.source, alias.source);
        assert!(w.is_alias(clip) && w.is_alias(copy));

        let cut = original.source_start + BAR;
        let right = original.to_timeline(cut);
        let left = alias.to_timeline(cut);
        w.edit(cx, |e| {
            e.trim_right(&[(clip, right)])?;
            e.trim_left(&[(copy, left)])
        })
        .unwrap();
        assert_eq!(
            w.project().clip(clip).unwrap().source_end,
            w.project().clip(copy).unwrap().source_start
        );
        assert!(!w.is_alias(clip) && !w.is_alias(copy));
    });
}

#[gpui::test]
fn pasting_takes_of_notes_restores_what_was_copied_before_the_edits(cx: &mut TestAppContext) {
    let mut f = Folder::of_notes(cx);
    let old = f.clip;
    f.rig.press("cmd-c", false);
    f.rig.document.update(f.rig.cx, |w, cx| {
        w.edit(cx, |e| {
            let clip = e.project().clip(old).unwrap();
            let track = clip.track;
            let takes = e.project().takes_of(clip).unwrap().takes.clone();
            let source = takes[0].source;
            let mut note = e.project().notes(source)[0];
            note.key = 80;
            e.change_notes(source, &[note], "Transpose")?;
            e.rename_take(Choice::Take(takes[0].id), "Later")?;
            e.delete_take(Choice::Take(takes[1].id))?;
            let pass = NewMidiTake {
                start: f.start,
                end: f.start + BAR,
                notes: vec![NewNote {
                    hold: Default::default(),
                    start: f.start,
                    length: BEAT,
                    key: 90,
                    velocity: 90,
                }],
                controls: vec![],
                ..Default::default()
            };
            e.record_midi_takes(track, Some(old), &[pass], Some(0))
        })
        .unwrap();
        w.session_mut().seek(f.start + 4 * BAR);
    });
    f.rig.press("cmd-v", false);
    let new = f.rig.selected()[0];
    assert_ne!(old, new);
    f.rig.project(|p| {
        let clip = p.clip(new).unwrap();
        let folder = p.takes_of(clip).unwrap();
        assert_eq!(folder.takes[0].name, "Take 1");
        assert_eq!(
            folder
                .takes
                .iter()
                .map(|t| p.notes(t.source)[0].key)
                .collect::<Vec<_>>(),
            [60, 62, 64]
        );
        assert_eq!(p.notes(clip.source)[0].key, 64);
    });
}

#[gpui::test]
fn the_zoom_tool_shows_the_takes_it_was_drawn_around(cx: &mut TestAppContext) {
    use super::zoom::zoom_tool;
    // More takes than fit into the window.
    let mut f = Folder::with_passes(cx, &[8; 30]);
    f.rig.press("alt-f", false);
    assert!(f.is_open());
    let row = f.row;
    let lanes = f.rig.timeline(|t| t.areas.lanes);
    let scroll = |f: &mut Folder, dy: f32| {
        let delta = point(px(0.), px(dy));
        f.rig.scroll(lanes.center(), delta, Modifiers::default());
        f.rig.frames();
    };
    scroll(&mut f, -900.);

    // Around two lanes far below the track.
    let (from, to) = (f.in_lane(12, 1.), f.in_lane(11, 3.));
    assert!(lanes.contains(&from) && lanes.contains(&to));
    let height = f.rig.view().track_height();
    zoom_tool(f.rig.cx, from, to, 1);
    f.rig.frames();
    let top = f.in_lane(12, 1.).y - px(TAKE_HEIGHT / 2.);
    assert!((top - lanes.top()).abs() < px(0.5), "{top:?}");
    assert_eq!(f.rig.view().track_height(), height);

    // Only the region, not the takes that begin below it.
    scroll(&mut f, 5000.);
    let y = f.rig.timeline(|t| t.y_of_row(row));
    scroll(&mut f, 20. - y);
    let from = f.rig.at(f.start + 2 * BEAT, row);
    zoom_tool(f.rig.cx, from, from + point(px(60.), px(20.)), 1);
    f.rig.frames();
    assert!(f.rig.view().track_height() > height);
    assert!(f.rig.timeline(|t| t.y_of_row(row)).abs() < 0.5);
}

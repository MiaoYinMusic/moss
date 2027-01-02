use super::*;
use crate::project_window::MidiFileGate;
use crate::timeline::files::{Data, Preview};
use gpui::{ExternalPaths, FileDropEvent, ScrollDelta, ScrollEvent};
use moss_media_files::{
    Format,
    midi_file::{self, Note, Song, Track},
    write_wav,
};
use moss_project_model::{Bpm, Device, EditError, Editor, FileHash, SAMPLE_RATE, Zone};
use moss_project_session::Instrument;
use std::path::PathBuf;

const Q: Ticks = TICKS_PER_QUARTER;

pub(super) fn audio(r: &Rig) -> PathBuf {
    let path = r.parts.folder().join("Loop.wav");
    write_wav(&path, &vec![0.25; 96001], SAMPLE_RATE, 1, Format::Float32).unwrap();
    path
}

fn midi(r: &Rig, conductor: bool) -> PathBuf {
    let path = r.parts.folder().join("Keys.mid");
    let track = || Track {
        name: "Part".into(),
        end: 2200,
        notes: vec![Note {
            start: 123,
            end: 2000,
            key: 65,
            velocity: 80,
        }],
        ..Default::default()
    };
    midi_file::write(
        &path,
        &Song {
            division: 480,
            tempos: if conductor {
                vec![(0, 600000), (480, 400000)]
            } else {
                vec![]
            },
            signatures: if conductor { vec![(0, 3, 2)] } else { vec![] },
            tracks: vec![track(), track()],
            ..Default::default()
        },
    )
    .unwrap();
    path
}

pub(super) fn project(cx: &mut TestAppContext) -> Rig<'_> {
    let parts = support::Rig::without_project("file-drag");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    session
        .edit(|e| {
            e.set_bpm(Bpm::new(94.).unwrap())?;
            e.add_tempo_point(4 * Q, Some(Bpm::new(161.).unwrap()))?;
            e.add_track(TrackKind::Audio, "Audio", None)?;
            e.add_track(TrackKind::Instrument, "Keys", None)
        })
        .unwrap();
    Rig::with(session, parts, cx)
}

impl Rig<'_> {
    pub(super) fn enter_files(&mut self, position: Point<Pixels>, paths: Vec<PathBuf>) {
        let paths = ExternalPaths(paths.into_iter().collect());
        self.cx
            .simulate_event(FileDropEvent::Entered { position, paths });
        self.cx.simulate_event(FileDropEvent::Pending { position });
        self.cx.run_until_parked();
    }

    pub(super) fn file_plan<R>(&mut self, read: impl FnOnce(Preview) -> R) -> R {
        self.timeline.update(self.cx, |t, cx| {
            read(t.file_preview(Modifiers::default(), cx).unwrap())
        })
    }

    pub(super) fn wait_import(&mut self, ready: impl Fn(&Project) -> bool) {
        let start = std::time::Instant::now();
        while !self.project(&ready) {
            assert!(start.elapsed() < support::LIMIT);
            std::thread::sleep(Duration::from_millis(2));
            self.tick();
        }
    }
}

fn compare(r: &mut Rig, snap: bool) {
    r.timeline.update(r.cx, |t, _| {
        t.grid.is_on = snap;
        t.grid.snap = Snap::Beat;
    });
    let position = r.at(Q * 7 / 3, 0);
    let paths = vec![audio(r), midi(r, false)];
    r.enter_files(position, paths);
    let mut expected = r.file_plan(|p| {
        assert_eq!(p.regions.len(), 3);
        let a = &p.regions[2];
        assert_eq!(a.row, 0);
        assert_eq!(a.file.name, "Loop.wav");
        assert!(matches!(a.file.data, Data::Audio(96001, Some(_))));
        assert_eq!(a.start == 2 * Q, snap);
        assert!(a.end.unwrap() > 4 * Q);
        for m in &p.regions[..2] {
            assert_eq!(m.file.name, "Keys.mid");
            assert_eq!(m.start, 4 * Q);
            assert_eq!(m.notes[0].key, 65);
        }
        p.regions
            .iter()
            .map(|r| (r.row, r.start, r.end.unwrap()))
            .collect::<Vec<_>>()
    });
    assert_eq!(r.project(|p| p.clips().len()), 0);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    assert!(r.timeline(|t| t.files.is_none()));
    r.wait_import(|p| p.clips().len() == 3);
    let mut placed = r.project(|p| {
        let tracks = p.tracks_in_order();
        p.clips()
            .map(|c| {
                (
                    tracks.iter().position(|t| t.id == c.track).unwrap(),
                    c.start,
                    c.end(),
                )
            })
            .collect::<Vec<_>>()
    });
    expected.sort();
    placed.sort();
    assert_eq!(placed, expected);
}

#[gpui::test]
fn snapped_audio_and_midi_match_the_drop_across_a_tempo_change(cx: &mut TestAppContext) {
    compare(&mut project(cx), true);
}

#[gpui::test]
fn unsnapped_audio_and_bar_aligned_midi_match_the_drop(cx: &mut TestAppContext) {
    compare(&mut project(cx), false);
}

#[gpui::test]
fn the_transport_works_while_a_midi_drop_reads_the_file_again(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(3 * Q, 1);
    let path = midi(&r, false);
    r.enter_files(position, vec![path.clone()]);
    r.file_plan(|p| {
        assert_eq!(p.regions.len(), 2);
        assert_eq!(p.regions[0].start, 4 * Q);
        assert_eq!(p.regions[0].notes[0].key, 65);
    });
    let mut changed = midi_file::read(&path).unwrap();
    changed.tracks[0].notes[0].key = 72;
    midi_file::write(&path, &changed).unwrap();

    let gate = MidiFileGate::install(r.cx);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.cx.run_until_parked();
    gate.assert_blocked();
    assert!(r.timeline(|t| t.files.is_none()));
    for playing in [true, false] {
        r.cx.simulate_keystrokes("space");
        assert_eq!(r.is_playing(), playing);
        assert_eq!(r.project(|p| p.clips().len()), 0);
    }
    gate.release();
    r.cx.run_until_parked();
    r.project(|p| {
        assert_eq!(p.clips().len(), 2);
        let tracks = p.tracks_in_order();
        assert_eq!(tracks.len(), 4);
        for (track, key) in tracks[2..].iter().zip([72, 65]) {
            let clip = p.clips_on(track.id).next().unwrap();
            assert_eq!(clip.start, 4 * Q);
            assert_eq!(p.notes(clip.source)[0].key, key);
        }
    });
}

#[gpui::test]
fn moves_reuse_peaks_and_cancel_discards_every_row(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let path = audio(&r);
    for finish in [
        Some(FileDropEvent::Exited),
        Some(FileDropEvent::Ended),
        None,
    ] {
        let position = r.at(2 * Q, 1);
        r.enter_files(position, vec![path.clone()]);
        let peaks = r.file_plan(|p| {
            assert_eq!(p.regions[0].row, 2);
            let Data::Audio(_, Some(peaks)) = &p.regions[0].file.data else {
                panic!()
            };
            peaks.clone()
        });
        let position = r.at(5 * Q, 2);
        r.cx.simulate_event(FileDropEvent::Pending { position });
        r.file_plan(|p| {
            assert_eq!(p.regions[0].row, 2);
            let Data::Audio(_, Some(next)) = &p.regions[0].file.data else {
                panic!()
            };
            assert!(std::sync::Arc::ptr_eq(next, &peaks));
        });
        if let Some(event) = finish {
            r.cx.simulate_event(event);
        } else {
            r.press("escape", false);
        }
        r.frames();
        assert!(r.timeline(|t| t.files.is_none()));
        assert_eq!(r.project(|p| p.clips().len()), 0);
    }
}

#[gpui::test]
fn a_file_can_be_dropped_in_the_middle_of_an_empty_song(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let all = r.project(|p| p.tracks_in_order().iter().map(|t| t.id).collect::<Vec<_>>());
    (r.document)
        .update(r.cx, |w, cx| w.edit(cx, |e| e.delete_tracks(&all)))
        .unwrap();
    r.frames();
    // Right on a card.
    let position = r.center("new-audio");
    let path = midi(&r, false);
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 2);
    r.frames();
    assert!(r.cx.debug_bounds("new-audio").is_none());
    assert!(r.timeline(|t| t.dialog.is_none()));
}

#[gpui::test]
fn a_folder_and_an_image_have_a_message_without_a_region(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(Q, 1);
    let image = r.parts.folder().join("image.png");
    std::fs::write(&image, b"not audio").unwrap();
    for path in [image, r.parts.folder().to_owned()] {
        r.enter_files(position, vec![path]);
        r.file_plan(|p| {
            assert!(p.regions.is_empty());
            assert!(p.error.unwrap().contains("Cannot import"));
        });
        r.cx.simulate_event(FileDropEvent::Exited);
    }
}

#[gpui::test]
fn sampler_headers_and_panel_follow_the_pointer_until_drop(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let path = audio(&r);
    let mut position = r.at(Q, 1);
    position.x = r.timeline(|t| t.areas.headers.center().x);
    r.enter_files(position, vec![path.clone()]);
    assert_eq!(r.file_plan(|p| p.header), Some((1, "Create Sampler")));
    position.y = r.at(Q, 2).y;
    r.cx.simulate_event(FileDropEvent::Pending { position });
    assert_eq!(r.file_plan(|p| p.header), Some((2, "New Sampler track")));
    r.cx.simulate_event(FileDropEvent::Exited);
    let slot = open_panel(&mut r, Instrument::Sampler);
    let panels = r.shell(|s| s.effects.panels.clone());
    position.y = r.at(Q, 1).y;
    position.x = r.timeline(|t| t.areas.headers.left() + px(12.));
    r.enter_files(position, vec![path]);
    assert_eq!(r.file_plan(|p| p.header), Some((1, "Add to Sampler")));
    let position = point(px(710.), px(279.));
    r.cx.simulate_event(FileDropEvent::Pending { position });
    r.frames();
    assert!(r.is_shown("landing"));
    panels.read_with(r.cx, |p, cx| {
        assert_eq!(p.preview(cx).unwrap().name, "Loop.wav");
    });
    assert_eq!(r.project(|p| p.zones(slot).count()), 0);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    assert!(panels.read_with(r.cx, |p, cx| p.preview(cx).is_none()));
    r.frames();
    assert!(!r.is_shown("landing"));
    r.wait_import(|p| p.zones(slot).count() == 1);
    assert_eq!(r.project(|p| p.clips().len()), 0);
}

#[gpui::test]
fn a_shared_project_records_only_the_drop(cx: &mut TestAppContext) {
    let mut r = project(cx);
    r.document
        .update(r.cx, |w, cx| w.with_session(cx, |s| s.share().unwrap()));
    let mut peer = support::Rig::without_project("listener");
    let invite = r.cx.read(|cx| {
        r.document
            .read(cx)
            .session()
            .sharing()
            .invite
            .clone()
            .unwrap()
    });
    peer.join(&invite);
    let start = std::time::Instant::now();
    while peer.project().tracks_in_order().len() != 2 {
        assert!(start.elapsed() < support::LIMIT);
        r.tick();
        peer.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    let history = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().editor().history_len())
    };
    let before = history(&r);
    let folder = r.parts.song().join("files");
    let files = || std::fs::read_dir(&folder).map_or(0, |dir| dir.count());
    let count = files();
    let position = r.at(Q, 2);
    let path = audio(&r);
    r.enter_files(position, vec![path]);
    peer.tick();
    assert_eq!(peer.project().clips().len(), 0);
    assert_eq!(files(), count);
    assert_eq!(history(&r), before);
    assert_eq!(r.project(|p| p.clips().len()), 0);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 1);
    let start = std::time::Instant::now();
    while peer.project().clips().len() != 1 {
        assert!(start.elapsed() < support::LIMIT);
        r.tick();
        peer.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    r.cx.read(|cx| {
        let editor = r.document.read(cx).session().editor();
        assert_eq!(
            editor
                .changes_since(before)
                .filter(|c| editor.is_from_here(c))
                .count(),
            1
        );
    });
    assert!(r.timeline(|t| t.files.is_none()));
}

#[gpui::test]
fn an_early_exit_cancels_the_placeholder_without_publishing_a_length(cx: &mut TestAppContext) {
    use gpui::InputEvent;
    let mut r = project(cx);
    let position = r.at(2 * Q, 0);
    let paths = ExternalPaths([audio(&r)].into_iter().collect());
    r.cx.update(|w, cx| {
        w.dispatch_event(
            FileDropEvent::Entered { position, paths }.to_platform_input(),
            cx,
        );
        r.timeline.update(cx, |t, cx| {
            let preview = t.file_preview(w.modifiers(), cx).unwrap();
            let region = &preview.regions[0];
            assert_eq!(region.start, 2 * Q);
            assert_eq!(region.end, None);
            assert_eq!(
                region.tag(&preview.bars, t.grid.division_length()),
                "Loop.wav   Position  1 3 1 1    Length  …"
            );
        });
        w.dispatch_event(FileDropEvent::Exited.to_platform_input(), cx);
    });
    r.frames();
    assert!(r.timeline(|t| t.files.is_none()));
}

#[gpui::test]
fn control_shift_overrides_the_grid_for_preview_and_drop(cx: &mut TestAppContext) {
    for held_before in [false, true] {
        let mut r = project(cx);
        let position = r.at(7 * Q / 3, 0);
        let path = audio(&r);
        let held = gpui::ModifiersChangedEvent {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            ..Default::default()
        };
        if held_before {
            r.press("escape", false);
            r.cx.simulate_event(held);
            r.enter_files(position, vec![path]);
        } else {
            r.enter_files(position, vec![path]);
            r.cx.simulate_event(held);
        }
        let start = r.cx.update(|w, cx| {
            r.timeline.update(cx, |t, cx| {
                t.file_preview(w.modifiers(), cx).unwrap().regions[0].start
            })
        });
        assert_ne!(start, 2 * Q);
        r.cx.simulate_event(FileDropEvent::Submit { position });
        r.wait_import(|p| p.clips().len() == 1);
        assert_eq!(r.project(|p| p.clips().next().unwrap().start), start);
    }
}

#[gpui::test]
fn only_the_first_midi_file_needs_a_usable_tempo(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(Q, 1);
    let good = midi(&r, true);
    let bad = good.with_file_name("Fast.mid");
    let mut song = midi_file::read(&good).unwrap();
    song.tempos[0].1 = 100_000;
    midi_file::write(&bad, &song).unwrap();

    r.enter_files(position, vec![bad.clone()]);
    r.file_plan(|p| {
        assert_eq!(p.error.as_deref(), Some("Cannot import Fast.mid"));
        assert!(p.regions.is_empty());
    });
    r.cx.simulate_event(FileDropEvent::Exited);
    r.enter_files(position, vec![good, bad]);
    r.file_plan(|p| {
        assert_eq!(p.error, None);
        assert_eq!(p.regions.len(), 4);
        assert_eq!(p.regions[2].notes[0].key, 65);
    });
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.cx.run_until_parked();
    assert_eq!(r.project(|p| p.clips().len()), 4);
}

#[gpui::test]
fn midi_preview_follows_the_first_region_during_a_drag(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(Q, 1);
    let track = r.project(|p| p.tracks_in_order()[1].id);
    let add = |e: &mut moss_project_model::Editor| {
        e.add_midi_clip(track, 0, Q, "Existing").unwrap();
    };
    r.edit(add);
    r.enter_files(position, vec![midi(&r, true)]);
    let timing = |p: Preview| (p.tempo.bpm_at(0.).get(), p.regions[0].end.unwrap());
    assert_eq!(r.file_plan(timing), (94., 8 * Q));
    r.edit(|e| {
        let id = e.project().clips().next().unwrap().id;
        e.delete_clips(&[id]).unwrap();
    });
    assert_eq!(r.file_plan(timing), (100., 6 * Q));
    r.edit(add);
    assert_eq!(r.file_plan(timing), (94., 8 * Q));
}

#[gpui::test]
fn the_first_midi_files_meter_and_tempo_also_apply_to_queued_audio(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(Q, 1);
    let paths = vec![audio(&r), midi(&r, true)];
    r.enter_files(position, paths);
    let expected = r.file_plan(|p| {
        assert_eq!(p.regions[0].end, Some(6 * Q));
        assert_eq!(
            p.regions[0].tag(&p.bars, Q / 4),
            "Keys.mid   Position  1 1 1 1    Length  2 0 0 0"
        );
        assert_eq!(p.tempo.bpm_at(0.).get(), 100.);
        p.regions
            .iter()
            .map(|r| (r.row, r.start, r.end.unwrap()))
            .collect::<Vec<_>>()
    });
    let gate = MidiFileGate::install(r.cx);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.cx.run_until_parked();
    gate.assert_blocked();
    r.document.read_with(r.cx, |w, _| {
        let jobs = w.session().jobs();
        assert!(jobs.iter().all(|job| job.kind != JobKind::Importing));
    });
    assert_eq!(r.project(|p| p.clips().len()), 0);
    gate.release();
    r.wait_import(|p| p.clips().len() == 3);
    r.project(|p| {
        let tracks = p.tracks_in_order();
        for (row, start, end) in expected {
            let clip = p.clips_on(tracks[row].id).next().unwrap();
            assert_eq!((clip.start, clip.end()), (start, end));
        }
    });
}

pub(super) fn open_panel(r: &mut Rig, kind: Instrument) -> moss_project_model::SlotId {
    let track = r.project(|p| p.tracks_in_order()[1].id);
    let slot = r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| {
            s.edit(|e| {
                e.add_slot(
                    track,
                    Device::Instrument {
                        number: kind.number(),
                        name: kind.name().into(),
                    },
                    None,
                    None,
                )
            })
            .unwrap()
        })
    });
    r.shell.update(r.cx, |s, cx| {
        let doc = s.document.clone();
        doc.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
    });
    r.frames();
    slot
}

#[gpui::test]
fn a_file_lands_after_the_last_input_was_a_key(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let path = audio(&r);
    let position = r.at(Q, 0);
    r.press("escape", false);
    r.enter_files(position, vec![path.clone()]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 1);

    let slot = open_panel(&mut r, Instrument::Sampler);
    let position = point(px(710.), px(345.));
    r.press("tab", false);
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.zones(slot).count() == 1);

    // A file of the project does not have to be imported again.
    r.press("f", false);
    r.tick();
    r.frames();
    let from = r.center("file-0");
    r.drag_moves(from, position, Modifiers::default());
    r.cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    assert_eq!(r.project(|p| p.zones(slot).count()), 2);
}

#[gpui::test]
fn a_synth_hides_both_the_sampler_and_the_lane_preview(cx: &mut TestAppContext) {
    let mut r = project(cx);
    open_panel(&mut r, Instrument::Synth);
    let panels = r.shell(|s| s.effects.panels.clone());
    let path = audio(&r);
    r.enter_files(point(px(710.), px(345.)), vec![path.clone()]);
    assert!(panels.read_with(r.cx, |p, cx| p.preview(cx).is_none()));
    assert!(r.timeline.update(r.cx, |t, cx| {
        t.file_preview(Modifiers::default(), cx).is_none()
    }));
    // Nothing lands behind the panel either. Files are imported in order.
    r.cx.simulate_event(FileDropEvent::Submit {
        position: point(px(710.), px(345.)),
    });
    let position = r.at(24 * Q, 0);
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().next().is_some());
    assert_eq!(r.project(|p| p.clips().len()), 1);
}

/// The drop would be refused, because nothing here can render it.
#[gpui::test]
fn a_region_whose_file_is_missing_is_not_offered_to_the_sampler(cx: &mut TestAppContext) {
    let mut r = project(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let track = e.project().tracks_in_order()[0].id;
            let recording = moss_project_model::NewRecording {
                file: FileHash([9; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 24 * Q, 0, "Voice")
        })
        .unwrap()
    });
    r.tick();
    open_panel(&mut r, Instrument::Sampler);
    let panels = r.shell(|s| s.effects.panels.clone());
    let mut from = r.at(26 * Q, 0);
    from.y = r.timeline(|t| t.lane_bounds(0).top() + px(12.));
    r.drag_moves(from, point(px(710.), px(345.)), Modifiers::default());
    r.frames();
    assert!(r.is_shown("landing"));
    panels.read_with(r.cx, |p, cx| {
        let preview = p.preview(cx).unwrap();
        assert_eq!((preview.name.as_str(), preview.invalid), ("Voice", true));
    });
}

/// The Sampler gets what one hears of the region, so a missing take below another region is no
/// obstacle.
#[gpui::test]
fn a_region_is_offered_to_the_sampler_if_all_that_one_hears_of_it_is_here(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(24 * Q, 0);
    let path = audio(&r);
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 1);
    let of = |file, frames| moss_project_model::NewRecording {
        file,
        frames,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let edit = |r: &mut Rig, edit: &mut dyn FnMut(&mut Editor) -> Result<ClipId, EditError>| {
        let done = r.document.update(r.cx, |w, cx| w.edit(cx, edit));
        r.tick();
        done.unwrap()
    };
    let (track, first, end) = r.project(|p| {
        let clip = p.clips().next().unwrap();
        (clip.track, clip.id, clip.start + clip.length)
    });
    let here = r.project(|p| {
        let recording = p.clip(first).and_then(|clip| p.recording(clip.source));
        recording.map(|it| of(it.file, it.frames)).unwrap()
    });
    let comp = edit(&mut r, &mut |e| {
        let missing = of(FileHash([9; 32]), here.frames);
        let last = e.add_recording(track, missing, end, 0, "Other")?;
        e.pack_takes(&[first, last])
    });
    open_panel(&mut r, Instrument::Sampler);
    let panels = r.shell(|s| s.effects.panels.clone());
    let is_refused = |r: &mut Rig| {
        let mut from = r.at(25 * Q, 0);
        from.y = r.timeline(|t| t.lane_bounds(0).top() + px(12.));
        r.drag_moves(from, point(px(710.), px(345.)), Modifiers::default());
        r.frames();
        let refused = panels.read_with(r.cx, |p, cx| p.preview(cx).unwrap().invalid);
        r.press("escape", false);
        refused
    };
    let needed = |r: &mut Rig| {
        r.document
            .update(r.cx, |w, _| w.session().unavailable_for_sample(comp))
            .unwrap()
            .len()
    };
    assert_eq!(needed(&mut r), 1);
    assert!(is_refused(&mut r));
    edit(&mut r, &mut |e| {
        e.add_recording(track, here.clone(), end, 0, "Cover")
    });
    // Each edit lets Moss look for the file again.
    let start = std::time::Instant::now();
    while !r.document.update(r.cx, |w, _| {
        w.session().file_state(FileHash([9; 32])) == moss_project_session::FileState::Missing
    }) {
        assert!(start.elapsed() < support::LIMIT);
        std::thread::sleep(Duration::from_millis(2));
        r.tick();
    }
    assert_eq!(needed(&mut r), 0);
    assert!(!is_refused(&mut r));
}

#[gpui::test]
fn dragging_an_imported_region_shows_the_same_sampler_overlay(cx: &mut TestAppContext) {
    let mut r = project(cx);
    // To the right of the Sampler.
    let position = r.at(24 * Q, 0);
    let path = audio(&r);
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 1);
    open_panel(&mut r, Instrument::Sampler);
    let panels = r.shell(|s| s.effects.panels.clone());
    let mut from = r.at(26 * Q, 0);
    from.y = r.timeline(|t| t.lane_bounds(0).top() + px(12.));
    r.drag_moves(from, point(px(710.), px(345.)), Modifiers::default());
    r.frames();
    assert!(r.is_shown("landing"));
    panels.read_with(r.cx, |p, cx| {
        let preview = p.preview(cx).unwrap();
        assert_eq!(preview.name, "Loop");
    });
    r.press("escape", false);
    assert!(panels.read_with(r.cx, |p, cx| p.preview(cx).is_none()));
}

#[gpui::test]
fn closing_the_project_cancels_the_platform_drag(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(Q, 0);
    let path = audio(&r);
    r.enter_files(position, vec![path]);
    r.cx.update(|window, cx| r.shell.update(cx, |s, cx| s.put_away(window, cx)));
    assert!(r.timeline(|t| t.files.is_none()));
    assert!(!r.cx.read(|cx| cx.has_active_drag()));
}

#[gpui::test]
fn only_the_first_audio_file_uses_the_existing_track(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let position = r.at(3 * Q, 0);
    let path = audio(&r);
    let other = r.parts.folder().join("Other.wav");
    std::fs::copy(&path, &other).unwrap();
    r.enter_files(position, vec![path, other]);
    r.file_plan(|p| {
        assert_eq!(p.regions.len(), 2);
        assert_eq!(p.regions[0].row, 0);
        assert_eq!(p.regions[1].row, 2);
        assert_eq!(p.regions[1].file.name, "Other.wav");
    });
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.clips().len() == 2);
    r.project(|p| {
        let tracks = p.tracks_in_order();
        for (row, name) in [(0, "Loop"), (2, "Other")] {
            assert_eq!(p.clips_on(tracks[row].id).next().unwrap().name, name);
        }
    });
}

#[gpui::test]
fn a_later_midi_file_is_checked_only_after_the_first_meter_arrives(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let at = moss_project_model::MAX_TIME - 4096;
    let position = r.timeline(|t| t.areas.lanes.center());
    let first = midi(&r, false);
    let second = first.with_file_name("Next.mid");
    let mut song = midi_file::read(&first).unwrap();
    song.tracks.truncate(1);
    song.tracks[0].notes[0].start = 0;
    song.tracks[0].notes[0].end = 120;
    song.tracks[0].end = 120;
    midi_file::write(&second, &song).unwrap();
    song.signatures = vec![(0, 1, 4)];
    midi_file::write(&first, &song).unwrap();
    r.enter_files(position, vec![first, second]);
    let ready = r.timeline.update(r.cx, |t, cx| {
        let mut extent = t.extent(cx);
        extent.end = at;
        t.viewport.pan(-f32::MAX, 0., extent);
        std::mem::replace(&mut t.files.as_mut().unwrap().files[0].data, Data::Waiting)
    });
    r.file_plan(|p| {
        assert_eq!(p.error, None);
        assert_eq!(p.regions.len(), 2);
        assert!(p.regions.iter().all(|r| r.start == at && r.end.is_none()));
    });
    r.timeline
        .update(r.cx, |t, _| t.files.as_mut().unwrap().files[0].data = ready);
    r.file_plan(|p| {
        assert_eq!(p.error, None);
        assert_eq!(p.regions.len(), 2);
        assert!(p.regions.iter().all(|r| r.end == Some(at + Q / 4)));
    });
}

#[gpui::test]
fn a_midi_file_that_would_end_too_late_leaves_the_first_tempo_to_the_next_file(
    cx: &mut TestAppContext,
) {
    let mut r = project(cx);
    let position = r.at(5 * Q, 1);
    let good = midi(&r, true);
    let bad = good.with_file_name("Long.mid");
    let mut song = midi_file::read(&good).unwrap();
    song.tempos[0].1 = 750_000;
    song.tracks[0].end = (moss_project_model::MAX_TIME / Q * 480) as u64;
    song.tracks[0].notes[0].end = song.tracks[0].end;
    midi_file::write(&bad, &song).unwrap();
    r.enter_files(position, vec![bad, good]);
    r.file_plan(|p| {
        assert_eq!(p.error.as_deref(), Some("Cannot import Long.mid"));
        assert_eq!(p.regions.len(), 2);
        assert_eq!(p.tempo.bpm_at((4 * Q) as f64).get(), 100.);
    });
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.cx.run_until_parked();
    assert_eq!(r.project(|p| p.clips().len()), 2);
}

/// The next key that is played would change the sample in the other song.
#[gpui::test]
fn a_sampler_does_not_learn_a_key_for_another_alternative(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let path = audio(&r);
    let slot = open_panel(&mut r, Instrument::Sampler);
    let position = point(px(710.), px(345.));
    r.enter_files(position, vec![path]);
    r.cx.simulate_event(FileDropEvent::Submit { position });
    r.wait_import(|p| p.zones(slot).count() == 1);
    r.click_and_draw("tab-2040-2");
    r.press("cmd-k", false);
    for (goes_back, key) in [(false, "a"), (true, "s")] {
        r.click_and_draw("learn-key");
        if goes_back {
            r.open_alternative(moss_project_model::ChangeId::MAIN);
            assert_eq!(r.open_name(), "Main");
        } else {
            r.cx.dispatch_action(crate::commands::NewAlternative);
            r.type_keys("enter");
            assert_eq!(r.open_name(), "Alternative 1");
        }
        let song = r.project(Project::clone);
        r.press(key, false);
        r.tick();
        assert!(r.project(|p| *p == song), "{key}");
    }
}

/// The next step begins where the song is, and not where it was at the last tick.
#[gpui::test]
fn a_quick_step_back_is_written_too(cx: &mut TestAppContext) {
    let mut r = project(cx);
    let slot = open_panel(&mut r, Instrument::Sampler);
    let zone = Zone::new(FileHash([7; 32]), 48_000);
    r.document.update(r.cx, |w, cx| {
        let added = w.with_session(cx, |s| s.edit(|e| e.add_zone(slot, zone)));
        added.unwrap();
    });
    r.tick();
    r.frames();
    r.click_and_draw("Page-1");
    let position = r.center("knob-60124");
    let mut wheel = |by: f32| {
        r.cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        r.project(|p| p.zones(slot).next().unwrap().1.gain_db)
    };
    let (once, twice) = (wheel(12.), wheel(12.));
    assert!(once != 0. && once.abs() < twice.abs(), "{once} {twice}");
    assert_eq!((wheel(-12.), wheel(-12.)), (once, 0.));
}

//! The audio editor in the whole window, with a file that is there.

use std::time::Instant;

use moss_media_files::{Format, write_wav};
use moss_project_model::{
    FileHash, FlexMode, FlexPoint, NewNote, NewRecording, SAMPLE_RATE, TICKS_PER_WHOLE,
};

use super::*;
use crate::presenters::audio;
use crate::project_window::layout::Lower;

/// Half a beat apart, but the third one is late.
const HITS: [usize; 7] = [12_000, 24_000, 38_000, 48_000, 60_000, 72_000, 84_000];

/// A project with nothing but two seconds of drums at 120 BPM.
pub(super) fn drums(cx: &mut TestAppContext) -> (Rig<'_>, ClipId) {
    let parts = support::Rig::without_project("drums");
    let path = parts.folder().join("Beat.wav");
    let mut noise = 1_u32;
    let frames = (0..96_000).flat_map(|i| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let since = HITS.iter().filter(|hit| **hit <= i).max();
        let level = since.map_or(0.0, |hit| 0.6 * (-((i - hit) as f32) / 600.0).exp());
        let x = level * (noise as f32 / u32::MAX as f32 * 2.0 - 1.0);
        [x, x]
    });
    let frames: Vec<_> = frames.collect();
    write_wav(&path, &frames, SAMPLE_RATE, 2, Format::Float32).unwrap();
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    session.import_audio(&path, None, 0).unwrap();
    let started = Instant::now();
    let clip = loop {
        session.tick();
        let project = session.project();
        let clip = project.clips().next();
        let known = clip.filter(|clip| {
            let recording = project.recording(clip.source).unwrap();
            session.analysis(recording.file).is_some()
        });
        match known {
            Some(clip) => break clip.id,
            None => assert!(started.elapsed() < support::LIMIT, "no hits"),
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let mut rig = Rig::with(session, parts, cx);
    rig.tick();
    let region = rig.at(TICKS_PER_QUARTER, 0);
    rig.click(region);
    assert_eq!(rig.selected(), [clip]);
    (rig, clip)
}

impl Rig<'_> {
    fn markers(&mut self, clip: ClipId) -> Vec<(i64, i64)> {
        let map = self.project(|project| project.flex(project.clip(clip).unwrap().source));
        map.points().iter().map(|p| (p.frame, p.heard_at)).collect()
    }

    fn flex_mode(&mut self) -> Option<FlexMode> {
        self.project(|project| project.tracks_in_order()[0].flex)
    }

    /// Takes the regions from left to right.
    fn starts(&mut self) -> Vec<Ticks> {
        let mut starts: Vec<_> = self.project(|p| p.clips().map(|clip| clip.start).collect());
        starts.sort_unstable();
        starts
    }
}

#[gpui::test]
fn flex_pitch_keeps_snap_in_reach_at_minimum_width(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("e", false);
    rig.click_widget("audio-mode");
    rig.click_widget("flex-Flex Pitch");
    assert_eq!(rig.flex_mode(), Some(FlexMode::Pitch));
    rig.cx.simulate_resize(MIN_WINDOW);
    for side in [false, true] {
        if side {
            rig.click_widget("side-people");
        }
        rig.frames();
        let lane = rig.cx.debug_bounds("audio-editor").unwrap();
        assert!(rig.cx.debug_bounds("audio-caption").unwrap().size.width >= px(64.));
        let controls = [
            "pitch-scissors",
            "pitch-time",
            "pitch-root",
            "pitch-scale",
            "pitch-apply",
            "audio-flex",
            "audio-mode",
            "audio-snap",
            "audio-menu",
        ];
        lie_apart(&mut rig, lane.right().into(), &controls);
        for id in controls {
            assert!(
                rig.cx.debug_bounds(id).unwrap().bottom() <= lane.top(),
                "{id}"
            );
        }
        rig.click_widget("audio-menu");
        rig.click_widget("audio-Smart");
    }
}

#[gpui::test]
fn e_opens_the_editor_that_suits_the_region(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("e", false);
    assert!(rig.cx.debug_bounds("audio-flex").is_some());
    assert!(rig.cx.debug_bounds("roll-velocity").is_none());
    // The keys of the window go on working in there.
    rig.press("space", false);
    assert!(rig.is_playing());
    rig.press("space", false);
    rig.press("alt-cmd-s", false);
    rig.tick();
    assert!(rig.cx.debug_bounds("roll-velocity").is_some());
    assert!(rig.cx.debug_bounds("audio-flex").is_none());
    rig.press("e", false);
    assert_eq!(rig.shell(|shell| shell.layout.lower), None);
    let region = rig.at(TICKS_PER_QUARTER, 0);
    rig.double_click(region);
    assert_eq!(rig.shell(|shell| shell.layout.lower), Some(Lower::Editor));
    assert!(rig.cx.debug_bounds("audio-flex").is_some());
    rig.click_widget("audio-close");
    assert_eq!(rig.shell(|shell| shell.layout.lower), None);
}

#[gpui::test]
fn q_puts_the_late_hit_on_the_grid_in_one_step(cx: &mut TestAppContext) {
    let (mut rig, clip) = drums(cx);
    rig.press("q", false);
    // Drums are cut, not stretched.
    assert_eq!(rig.flex_mode(), Some(FlexMode::Slicing));
    let markers = rig.markers(clip);
    let late = markers
        .iter()
        .find(|(frame, _)| (37_990..38_010).contains(frame));
    assert_eq!(late.unwrap().1, 36_000, "{markers:?}");
    let heard = rig.advance(50);
    assert!(heard.iter().all(|x| *x == 0.0));
    rig.press("cmd-z", false);
    assert_eq!((rig.flex_mode(), rig.markers(clip)), (None, vec![]));
    assert!(rig.cx.debug_bounds("notice").is_none());
}

#[gpui::test]
fn slicing_selects_the_pieces_and_each_begins_with_a_hit(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("e", false);
    rig.cx.dispatch_action(crate::commands::SliceAtTransients);
    let starts = rig.starts();
    assert_eq!(starts.len(), HITS.len() + 1);
    assert_eq!(rig.selected().len(), HITS.len() + 1);
    let ticks_per_frame = TICKS_PER_WHOLE as f64 / 96_000.0;
    for (start, hit) in starts[1..].iter().zip(HITS) {
        let late = hit as f64 * ticks_per_frame - *start as f64;
        // Never after the beginning of the hit, and at most two milliseconds before.
        assert!((0.0..96.0 * ticks_per_frame).contains(&late), "{late}");
    }
    rig.press("cmd-z", false);
    assert_eq!(rig.starts(), [0]);
}

#[gpui::test]
fn the_menu_in_the_editor_cuts_at_the_hit_under_the_pointer(cx: &mut TestAppContext) {
    let (mut rig, clip) = drums(cx);
    rig.press("e", false);
    rig.press("ctrl-f", false);
    assert_eq!(rig.flex_mode(), Some(FlexMode::Slicing));
    let points = [FlexPoint::new(60_000, 60_000)];
    let document = rig.document.clone();
    document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| e.flex(clip, &points, "Add Flex Marker"));
    });
    rig.tick();
    let at = |rig: &mut Rig, frame| {
        let place = rig.shell(|shell| shell.audio.clone());
        rig.cx
            .read(|cx| place.read(cx).place_of(clip, frame).unwrap())
    };
    let marker = at(&mut rig, 60_000);
    rig.right_click(marker);
    rig.click_widget("Delete Flex Marker");
    assert_eq!(rig.markers(clip), []);
    let hit = at(&mut rig, 48_000);
    rig.right_click(hit);
    rig.click_widget("Split Region at This Transient");
    let starts = rig.starts();
    assert_eq!(starts.len(), 2);
    let half = TICKS_PER_WHOLE / 2;
    assert!((half - 100 * T..=half).contains(&starts[1]), "{starts:?}");
}

#[gpui::test]
fn the_toolbar_chooses_how_the_sound_is_stretched(cx: &mut TestAppContext) {
    let (mut rig, clip) = drums(cx);
    rig.press("e", false);
    rig.click_widget("audio-flex");
    assert_eq!(rig.flex_mode(), Some(FlexMode::Slicing));
    rig.click_widget("audio-mode");
    rig.click_widget("flex-Polyphonic");
    assert_eq!(rig.flex_mode(), Some(FlexMode::Polyphonic));
    // A press in the waveform makes a marker now.
    let editor = rig.cx.debug_bounds("audio-editor").unwrap();
    rig.click(editor.center() - point(px(0.0), px(30.0)));
    assert_eq!(rig.markers(clip).len(), 1);
    rig.cx.dispatch_action(crate::commands::ResetFlex);
    assert_eq!(rig.markers(clip), []);
    rig.click_widget("audio-flex");
    assert_eq!(rig.flex_mode(), None);
}

#[gpui::test]
fn the_playhead_moves_in_the_editor_while_nothing_plays(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("e", false);
    let shown = |rig: &mut Rig| rig.shell(|shell| shell.audio.clone());
    for (key, moves) in [(".", true), (",", false)] {
        rig.press(key, false);
        rig.tick();
        let editor = shown(&mut rig);
        let there = rig.cx.read(|cx| editor.read(cx).playhead());
        let playhead = rig.playhead();
        assert_eq!((there, there > 0.0), (playhead, moves), "{key}");
    }
}

#[gpui::test]
fn flex_comes_back_as_it_was(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("e", false);
    rig.press("ctrl-f", false);
    rig.click_widget("audio-mode");
    rig.click_widget("flex-Polyphonic");
    rig.press("ctrl-f", false);
    assert_eq!(rig.flex_mode(), None);
    rig.press("ctrl-f", false);
    assert_eq!(rig.flex_mode(), Some(FlexMode::Polyphonic));
}

#[gpui::test]
fn pieces_between_two_markers_can_be_put_back(cx: &mut TestAppContext) {
    let (mut rig, _) = drums(cx);
    rig.press("q", false);
    rig.cx.dispatch_action(crate::commands::SliceAtFlexMarkers);
    let pieces = rig.selected();
    assert!(pieces.len() > 4);
    let is_flexed = |rig: &mut Rig| {
        let pieces = pieces.clone();
        rig.project(move |p| pieces.iter().any(|id| audio::is_flexed(p, *id)))
    };
    assert!(is_flexed(&mut rig));
    rig.cx.dispatch_action(crate::commands::ResetFlex);
    assert!(!is_flexed(&mut rig));
}

/// Anna's drums, a synth with a late note, and a recording that only Ben has.
fn mixed(cx: &mut TestAppContext) -> (Rig<'_>, ClipId, ClipId) {
    let (rig, drums) = drums(cx);
    let document = rig.document.clone();
    let missing = document.update(rig.cx, |w, cx| {
        let mut there = None;
        w.edit(cx, |e| {
            let synth = e.add_track(TrackKind::Instrument, "Synth", None)?;
            let notes = e.add_midi_clip(synth, 0, TICKS_PER_WHOLE, "")?;
            let source = e.project().clip(notes).unwrap().source;
            let note = NewNote {
                hold: Default::default(),
                start: 500,
                length: 7_000,
                key: 60,
                velocity: 100,
            };
            e.add_notes(source, &[note])?;
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let take = NewRecording {
                file: FileHash([9; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            there = Some(e.add_recording(track, take, 0, 0, "")?);
            Ok(())
        });
        there.unwrap()
    });
    let mut rig = rig;
    rig.tick();
    (rig, drums, missing)
}

#[gpui::test]
fn a_recording_that_is_not_here_stops_nothing_else(cx: &mut TestAppContext) {
    let (mut rig, drums, missing) = mixed(cx);
    rig.press("cmd-a", false);
    assert_eq!(rig.selected().len(), 3);
    rig.press("q", false);
    let start = rig.project(|p| {
        let clip = p.clips().find(|clip| clip.kind == TrackKind::Instrument);
        p.notes(clip.unwrap().source)[0].start
    });
    assert_eq!(start, 0);
    assert!(!rig.markers(drums).is_empty());
    assert!(rig.cx.debug_bounds("notice").is_none());

    // Moss does not guess how to stretch what it cannot hear.
    let document = rig.document.clone();
    document.update(rig.cx, |w, cx| {
        let track = w.project().clip(missing).unwrap().track;
        w.select(Some(track), vec![missing], cx);
    });
    rig.press("ctrl-f", false);
    let mode = rig.project(|p| p.track(p.clip(missing).unwrap().track).unwrap().flex);
    assert_eq!(mode, None);
    assert!(rig.cx.debug_bounds("notice").is_some());
}

#[gpui::test]
fn everything_in_the_editor_is_one_track(cx: &mut TestAppContext) {
    let (mut rig, drums, _) = mixed(cx);
    let region = rig.at(TICKS_PER_QUARTER, 0);
    rig.double_click(region);
    rig.cx.dispatch_action(crate::commands::SliceAtTransients);
    let pieces = rig.selected();
    rig.click(region);
    assert_eq!(rig.selected().len(), 1);
    let editor = rig.cx.debug_bounds("audio-editor").unwrap();
    rig.click(editor.center());
    rig.press("cmd-a", false);
    assert!(rig.cx.debug_bounds("audio-flex").is_some());
    let [mut all, mut wanted] = [rig.selected(), pieces];
    all.sort_unstable();
    wanted.sort_unstable();
    assert_eq!(all, wanted);
    assert!(wanted.contains(&drums));
}

#[gpui::test]
fn audio_is_shown_as_long_as_it_will_be_in_another_tempo(cx: &mut TestAppContext) {
    let (mut rig, clip) = drums(cx);
    const BAR: Ticks = 4 * TICKS_PER_QUARTER;
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            e.set_follow_tempo(&[clip], false)?;
            e.add_points(moss_project_model::Automated::Tempo, &[(2 * BAR, 240.0)])
        })
        .unwrap();
    });
    rig.cx.run_until_parked();
    rig.tick();
    let length = |rig: &mut Rig| rig.project(|p| p.clip(clip).unwrap().length);
    assert_eq!(length(&mut rig), BAR);
    let [from, to] = [BAR / 2, 2 * BAR + BAR / 2].map(|tick| rig.at(tick, 0));
    rig.drag_moves(from, to, Modifiers::default());
    let shown = rig.timeline(|t| (t.preview[0].start, t.preview[0].length));
    assert_eq!(shown, (2 * BAR, 2 * BAR));
    rig.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!((rig.clip(clip).1, length(&mut rig)), shown);
}

#[gpui::test]
fn moving_or_copying_reversed_audio_previews_the_whole_window(cx: &mut TestAppContext) {
    let (mut r, id) = drums(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_region_reverse(&[id], true)).unwrap()
    });
    for m in [Modifiers::default(), Modifiers::alt()] {
        let [from, to] = [BAR / 2, 3 * BAR / 2].map(|t| r.at(t, 0));
        r.drag_moves(from, to, m);
        assert_eq!(r.timeline(|t| t.preview[0].length), BAR);
        r.cx.simulate_mouse_up(to, MouseButton::Left, m);
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn option_drag_across_a_tempo_step_ends_at_the_preview(cx: &mut TestAppContext) {
    let (mut r, id) = drums(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.write_tempo(&[(BAR, moss_project_model::Bpm::new(60.).unwrap(), None)])
        })
        .unwrap();
    });
    r.tick();
    let [from, to] = [BAR, 2 * BAR].map(|t| r.at(t - 32 * T, 0) + point(px(0.), px(36.)));
    r.drag_moves(from, to, Modifiers::alt());
    assert_eq!(r.timeline(|t| t.preview[0].end()), 2 * BAR);
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::alt());
    assert_eq!(r.project(|p| p.clip(id).unwrap().end()), 2 * BAR);
    assert_eq!(r.project(|p| p.clip(id).unwrap().stretch), 3.);
}

#[gpui::test]
fn option_drag_from_127_percent_reaches_the_minimum(cx: &mut TestAppContext) {
    let (mut r, id) = drums(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_region_stretch(&[id], 127.)).unwrap()
    });
    r.tick();
    let end = r.project(|p| p.clip(id).unwrap().end());
    let [from, to] = [end - 32 * T, 0].map(|t| r.at(t, 0) + point(px(0.), px(36.)));
    r.modified_drag(from, to, Modifiers::alt());
    assert_eq!(r.project(|p| p.clip(id).unwrap().stretch), 0.25);
}

fn crossed(cx: &mut TestAppContext) -> (Rig<'_>, ClipId, ClipId) {
    let (mut r, a) = drums(cx);
    let b = r.document.update(r.cx, |w, cx| {
        let track = w.project().clip(a).unwrap().track;
        w.edit(cx, |e| {
            let b = e.copy_clips(
                &[ClipTarget {
                    track,
                    clip: a,
                    start: BAR,
                }],
                false,
            )?[0];
            e.set_fade_type(&[a], moss_project_model::FadeType::X)?;
            e.set_fade_length(&[a], false, 1000.)?;
            Ok(b)
        })
        .unwrap()
    });
    r.tick();
    (r, a, b)
}

fn on_cross(r: &mut Rig, rising: bool) -> Point<Pixels> {
    let height = r.timeline(|t| t.viewport.track_height());
    let gain = if rising { 0.75 } else { 0.25 };
    r.at(BAR + BAR / 8, 0)
        + point(
            px(0.),
            px(height - 40. - gain * (height - clip_title_bottom(height))),
        )
}

#[gpui::test]
fn clicking_the_right_crossfade_line_selects_the_right_region(cx: &mut TestAppContext) {
    let (mut r, _, b) = crossed(cx);
    let at = on_cross(&mut r, true);
    r.click(at);
    assert_eq!(r.selected(), [b]);
}

#[gpui::test]
fn dragging_the_falling_line_up_raises_it(cx: &mut TestAppContext) {
    let (mut r, a, _) = crossed(cx);
    let at = on_cross(&mut r, false);
    r.drag(at, at - point(px(0.), px(12.)));
    assert_eq!(r.project(|p| p.clip(a).unwrap().fade_out_curve), -24);
}

#[gpui::test]
fn the_right_half_uses_the_preview_curve(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    let at = on_cross(&mut r, true);
    r.drag_moves(at, at - point(px(0.), px(30.)), Modifiers::default());
    r.cx.read(|cx| {
        let w = r.document.read(cx);
        let fade = w
            .region_fade(
                w.project().clip(b).unwrap(),
                BAR,
                true,
                &r.timeline.read(cx).preview,
            )
            .unwrap();
        assert!(fade.gain(0.25, true) > 0.75);
        assert_eq!(w.project().clip(a).unwrap().fade_out_curve, 0);
    });
}

#[gpui::test]
fn either_upper_corner_resizes_the_centred_crossing(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    for side in [1, -1] {
        let [from, to] =
            [32 * T, BAR / 2].map(|dt| r.at(BAR + side * dt, 0) - point(px(0.), px(35.)));
        r.drag(from, to);
        assert_eq!(r.project(|p| p.clip(b).unwrap().fade_in_ms), 0.);
        assert_eq!(r.project(|p| p.clip(a).unwrap().fade_out_ms), 2000.);
        r.press("cmd-z", false);
        assert_eq!(r.project(|p| p.clip(a).unwrap().fade_out_ms), 1000.);
    }
}

fn hold_crossfade_corner(r: &mut Rig, owner: ClipId, side: Ticks) -> Point<Pixels> {
    let [from, to] = [32 * T, BAR / 2].map(|dt| r.at(BAR + side * dt, 0) - point(px(0.), px(35.)));
    r.drag_moves(from, to, Modifiers::default());
    assert_eq!(
        r.timeline(|t| t.preview.get(owner).unwrap().fade_out_ms),
        2000.
    );
    to
}

fn fade_and_steps(r: &Rig, owner: ClipId) -> (f64, usize) {
    r.cx.read(|cx| {
        let w = r.document.read(cx);
        let length = w.project().clip(owner).unwrap().fade_out_ms;
        (length, w.session().history().len())
    })
}

#[gpui::test]
fn moving_the_incoming_region_while_held_keeps_the_original_fade(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    let to = hold_crossfade_corner(&mut r, a, 1);
    let (track, _) = r.clip(b);
    stacks::ben_edits(&mut r, |e| {
        e.move_clips(&[ClipTarget {
            clip: b,
            track,
            start: 2 * BAR,
        }])
        .unwrap();
    });
    assert_eq!(r.clip(b), (track, 2 * BAR));
    let cancelled = r.timeline(|t| t.preview.is_empty() && t.gesture.is_none());
    let (_, steps) = fade_and_steps(&r, a);
    r.lift(to);
    assert_eq!(fade_and_steps(&r, a), (1000., steps));
    assert!(cancelled);
}

#[gpui::test]
fn a_new_neighbour_cannot_take_over_a_crossfade_in_the_hand(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    let to = hold_crossfade_corner(&mut r, a, -1);
    let (track, _) = r.clip(b);
    stacks::ben_edits(&mut r, |e| {
        let target = ClipTarget {
            clip: b,
            track,
            start: 2 * BAR,
        };
        e.move_clips(&[target]).unwrap();
        e.copy_clips(
            &[ClipTarget {
                start: BAR,
                ..target
            }],
            false,
        )
        .unwrap();
    });
    assert_eq!(r.clip(b), (track, 2 * BAR));
    assert!(r.project(|p| {
        let owner = p.clip(a).unwrap();
        p.clips_on(track)
            .any(|c| c.start == BAR && p.crossfade_ms(owner, c).is_some())
    }));
    let cancelled = r.timeline(|t| t.preview.is_empty() && t.gesture.is_none());
    let (_, steps) = fade_and_steps(&r, a);
    r.lift(to);
    assert_eq!(fade_and_steps(&r, a), (1000., steps));
    assert!(cancelled);
}

#[gpui::test]
fn covering_the_held_crossfade_corner_keeps_the_original_fade(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    let to = hold_crossfade_corner(&mut r, a, 1);
    let (track, _) = r.clip(b);
    stacks::ben_edits(&mut r, |e| {
        e.copy_clips(
            &[ClipTarget {
                clip: b,
                track,
                start: BAR,
            }],
            false,
        )
        .unwrap();
    });
    assert_eq!(r.clip(b), (track, BAR));
    assert!(r.project(|p| {
        let top = p
            .clips_on(track)
            .filter(|c| c.start == BAR)
            .max_by_key(|c| c.height())
            .unwrap();
        top.id != b && p.crossfade_ms(p.clip(a).unwrap(), top).is_some()
    }));
    let cancelled = r.timeline(|t| t.preview.is_empty() && t.gesture.is_none());
    let (_, steps) = fade_and_steps(&r, a);
    r.lift(to);
    assert_eq!(fade_and_steps(&r, a), (1000., steps));
    assert!(cancelled);
}

#[gpui::test]
fn release_checks_the_crossfade_before_the_mute_reaches_the_preview(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    let to = hold_crossfade_corner(&mut r, a, -1);
    let steps = r.cx.update(|_, cx| {
        let steps = r.document.update(cx, |w, cx| {
            w.edit(cx, |e| e.mute_clips(&[b], true)).unwrap();
            w.session().history().len()
        });
        r.timeline.update(cx, |t, cx| {
            assert_eq!(t.preview.get(a).unwrap().fade_out_ms, 2000.);
            t.released(cx);
        });
        steps
    });
    r.lift(to);
    assert!(r.project(|p| p.clip(b).unwrap().muted));
    assert_eq!(fade_and_steps(&r, a), (1000., steps));
}

#[gpui::test]
fn a_crossfade_at_zero_in_the_preview_can_still_be_removed(cx: &mut TestAppContext) {
    let (mut r, a, b) = crossed(cx);
    hold_crossfade_corner(&mut r, a, 1);
    let to = r.at(BAR / 2, 0) - point(px(0.), px(35.));
    r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    assert_eq!(r.timeline(|t| t.preview.get(a).unwrap().fade_out_ms), 0.);
    stacks::ben_edits(&mut r, |e| e.set_clip_gain(&[b], -3.).unwrap());
    assert_eq!(r.timeline(|t| t.preview.get(a).unwrap().fade_out_ms), 0.);
    r.lift(to);
    assert_eq!(r.project(|p| p.clip(a).unwrap().fade_out_ms), 0.);
}

#[gpui::test]
fn a_full_length_fade_leaves_the_region_menu_on_the_title_and_body(cx: &mut TestAppContext) {
    let (mut r, a) = drums(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_fade_length(&[a], false, 2000.))
            .unwrap()
    });
    for y in [-30., 20.] {
        let at = r.at(BAR / 4, 0) + point(px(0.), px(y));
        r.right_click(at);
        assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
        r.press("escape", false);
    }
    let height = r.timeline(|t| t.viewport.track_height());
    let at = r.at(BAR / 2, 0) + point(px(0.), px((height + clip_title_bottom(height)) * 0.5 - 40.));
    r.right_click(at);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Fade(a, false)));
}

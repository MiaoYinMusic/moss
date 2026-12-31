//! The Wave Synth in a song.

#[path = "support/freezing.rs"]
mod freezing;
#[path = "../../test-support/links.rs"]
mod links;
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use freezing::*;
use moss_effects::Kind;
use moss_media_files::{WRITES_M4A, to_44100, write_wav};
use moss_project_model::{
    Automated, Bend, BuiltIn, ClipTarget, Device, EditError, Editor, NewNote, Person, PersonId,
    SlotId, TICKS_PER_QUARTER, TrackId, TrackKind, UndoScope,
};
use moss_project_session::instrument_presets::{
    CATEGORIES, InstrumentPreset, InstrumentPresets, PresetsOfSlots, Sound, changes, next_to,
    values_of,
};
use moss_project_session::wave_synth::{self, LfoPoint, Modulation, Part, SOURCES, TARGETS, pair};
use moss_project_session::{
    AutomationMode, BounceRange, BounceResult, BounceSource, ExportOptions, FactoryDevice,
    FileFormat, FileKind, FileRate, Format, FreezeState, Instrument, NameTemplate, Normalize,
    RegionSound, Session, SharingStatus, SlotStatus, built_in_parameters, modulations,
    offer_wave_synth,
};
use support::{Rig, difference, effect, peak, until};

const TABLE: u16 = 4101;
/// What to say about something that only a newer Moss has.
const UPDATE: &str = "Update Moss to use “Wave Synth”.";

/// A bar of notes on a Wave Synth.
fn lead(rig: &mut Rig) -> (TrackId, SlotId) {
    offer_wave_synth();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    play_notes(rig, track, 0, BAR);
    until_all_play(rig, track);
    (track, slot)
}

/// The id of a knob, or of an amount.
fn id(rig: &Rig, slot: SlotId, name: &str) -> u16 {
    let device = &rig.project().slot(slot).unwrap().device;
    let all = built_in_parameters(device).unwrap().iter();
    let mut all = all.chain(modulations(device));
    let found = all.find(|p| format!("{} {}", p.group, p.name).trim() == name);
    found.unwrap_or_else(|| panic!("no {name}")).id
}

// ---- what only a newer Moss has ---------------------------------------------------

fn told() -> SlotStatus {
    SlotStatus::Crashed(UPDATE.into())
}

type Edit = fn(&mut Editor, SlotId) -> Result<(), EditError>;

/// The slot falls silent and says why, and no file is made of that. Without the edit it plays
/// again.
#[track_caller]
fn assert_told(what: &str, edit: Edit) {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    assert!(peak(&listen(&mut rig, 1)) > 0.02);
    rig.edit(|e| edit(e, slot)).unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, told(), "{what}");
    assert_eq!(peak(&listen(&mut rig, 1)), 0.0, "{what}");
    let refused = rig.freeze_track(track).unwrap_err().to_string();
    assert_eq!(refused, UPDATE, "{what}");
    let path = rig.folder().join("Song.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    let refused = finish(&mut rig, job.unwrap()).unwrap_err();
    assert!(refused.ends_with(UPDATE), "{what}: {refused}");
    assert!(!path.exists(), "{what}");
    let stems = rig.folder().join("Stems");
    std::fs::create_dir(&stems).unwrap();
    let source = BounceSource::Tracks(vec![track]);
    let refused = export_named(&mut rig, source, &stems, ExportOptions::default()).unwrap_err();
    assert!(refused.ends_with(UPDATE), "{what}: {refused}");
    assert_eq!(std::fs::read_dir(&stems).unwrap().count(), 0, "{what}");

    rig.undo(UndoScope::Everything).unwrap();
    until_all_play(&mut rig, track);
    assert!(peak(&listen(&mut rig, 1)) > 0.02, "{what}");
    freeze(&mut rig, track).unwrap();
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
}

#[test]
fn an_unknown_table_is_told_and_not_frozen() {
    assert_told("a knob", |e, slot| {
        e.turn_knobs(slot, &[(TABLE, Some(100.0))])
    });
    assert_told("a point", |e, slot| {
        let of = Automated::Knob(slot, TABLE);
        e.set_knob_end(|_, _| 1.0);
        e.add_points(of, &[(0, 0.0), (BAR, 100.0 / 127.0)])
            .map(drop)
    });
}

/// The first place without an item in each menu, on the knob and in a curve.
#[test]
fn a_new_item_of_each_menu_is_told() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let menus = Instrument::WaveSynth.parameters().iter();
    for menu in menus.filter(|it| it.items().is_some()) {
        let last = menu.items().unwrap().len() as f64 - 1.0;
        for is_curve in [false, true] {
            let mut status = |item: f64| {
                rig.edit(|e| {
                    if !is_curve {
                        return e.turn_knobs(slot, &[(menu.id, Some(item))]);
                    }
                    e.set_knob_end(|_, _| 1.0);
                    let points = [(0, menu.to_unit(item)), (BAR, 0.0)];
                    e.add_points(Automated::Knob(slot, menu.id), &points)
                        .map(drop)
                })
                .unwrap();
                rig.tick();
                let status = rig.slot_state(slot).status;
                rig.undo(UndoScope::Everything).unwrap();
                rig.tick();
                status
            };
            let what = format!("{} {}, on a curve: {is_curve}", menu.group, menu.name);
            assert_eq!(status(last + 1.0), told(), "{what}");
            assert_ne!(status(last), told(), "{what}");
        }
    }
}

/// The ids of knobs end before those of a 48th source.
#[test]
fn via_has_room_for_every_source_that_a_song_can_hold() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let mut holds = |source| {
        let last = pair(source, 255, Part::Via);
        rig.edit(|e| e.turn_knobs(slot, &[(last, Some(1.0))]))
            .is_ok()
    };
    let sources = (0..48).filter(|source| holds(*source)).count();
    let via = Instrument::WaveSynth.parameter(pair(0, 0, Part::Via));
    let Kind::List { room, .. } = via.unwrap().kind else {
        panic!("a menu");
    };
    assert_eq!(usize::from(room), 1 + sources);
}

#[test]
fn an_unknown_id_is_told() {
    assert_told("a knob", |e, slot| e.turn_knobs(slot, &[(4999, Some(1.0))]));
    // A source of a later Moss.
    assert_told("a modulation", |e, slot| {
        e.turn_knobs(slot, &[(16384 + 30 * 1024, Some(1.0))])
    });
    assert_told("a curve", |e, slot| {
        let of = Automated::Knob(slot, 4999);
        e.add_points(of, &[(0, 0.5)]).map(drop)
    });
}

/// Songs can have such numbers from long ago, and these devices have never minded them.
#[test]
fn an_unknown_id_of_an_older_device_changes_nothing() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Bass", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Synth).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    until_all_play(&mut rig, track);
    let before = listen(&mut rig, 1);
    rig.edit(|e| {
        e.turn_knobs(slot, &[(302, Some(5.0))])?;
        e.add_points(Automated::Knob(slot, 305), &[(0, 0.5)])
            .map(drop)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
    assert!(peak(&before) > 0.02 && listen(&mut rig, 1) == before);
}

/// The remark says it, so nobody hears a wrong sound untold. This was so before the Wave Synth.
#[test]
fn a_bounce_leaves_out_an_effect_of_a_newer_moss() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Bass", None))
        .unwrap();
    rig.insert_instrument(track, Instrument::Synth).unwrap();
    play_notes(&mut rig, track, 0, BAR);
    let device = Device::BuiltIn(BuiltIn {
        effect: 999,
        name: "Vocoder".into(),
    });
    rig.edit(|e| e.add_slot(track, device, None, None)).unwrap();
    let path = rig.folder().join("Song.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    let made = finish(&mut rig, job.unwrap()).unwrap();
    let remark = "Without these effects, which do not run here: “Vocoder”.";
    assert_eq!(made.remarks, [remark]);
    assert!(path.exists());
}

#[test]
fn a_curve_that_is_switched_off_is_not_told() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    rig.edit(|e| {
        e.add_points(Automated::Knob(slot, 4999), &[(0, 0.5)])?;
        e.ignore_automation(&[track], true)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
}

/// Anna shares her song, and Ben joins it.
fn together() -> (Rig, Rig) {
    offer_wave_synth();
    let [mut a, mut b] = [Rig::new("Anna"), Rig::without_project("Ben")];
    a.share().unwrap();
    a.until("Anna can copy the invitation", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    let invite = a.sharing().invite.clone().unwrap();
    b.join(&invite);
    agree(&mut a, &mut b);
    (a, b)
}

/// Waits until both have the same project.
fn agree(a: &mut Rig, b: &mut Rig) {
    until([a, b], "both have the same project", |[a, b]| {
        let is_done = |rig: &Rig| {
            rig.sharing().status == SharingStatus::Connected && rig.sharing().unsent == 0
        };
        is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
    });
}

#[test]
fn it_is_told_while_playing() {
    let (mut a, mut b) = together();
    let (track, slot) = lead(&mut a);
    play_notes(&mut a, track, BAR, 8 * BAR);
    agree(&mut a, &mut b);
    a.play_from(0);
    assert!(peak(&a.play_for(Duration::from_millis(500))) > 0.02);

    // Ben has a newer Moss.
    b.edit(|e| e.turn_knobs(slot, &[(TABLE, Some(100.0))]))
        .unwrap();
    agree(&mut a, &mut b);
    a.tick();
    assert_eq!(a.slot_state(slot).status, told());
    // The notes last four seconds, and on a busy computer an edit can take as long to arrive.
    a.seek(0);
    a.play_for(Duration::from_millis(100));
    assert_eq!(peak(&a.play_for(Duration::from_millis(500))), 0.0);

    b.edit(|e| e.turn_knobs(slot, &[(TABLE, None)])).unwrap();
    agree(&mut a, &mut b);
    until_all_play(&mut a, track);
    a.seek(0);
    assert!(peak(&a.play_for(Duration::from_millis(1000))) > 0.02);
}

/// Only Anna has the effect, so Ben hears files of it. A Wave Synth does not sound the same in
/// each bar: the square here is up in one and down in the next.
#[test]
fn who_lacks_an_effect_hears_each_bar_as_it_is() {
    for steers in [false, true] {
        let (mut a, mut b) = together();
        b.plugins.uninstall(&effect());
        let (lead, slot) = lead(&mut a);
        let square = id(&a, slot, "LFO 1 to Osc A Level");
        let knobs = [
            (4115, 50.),
            (4400, 4.),
            (4402, 1.),
            (4403, 21.),
            (4404, 0.),
            (square, 100.),
        ];
        a.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))
            .unwrap();
        // Behind the Wave Synth, or on a pad that it steers.
        let mut heard = lead;
        if steers {
            heard = a
                .edit(|e| e.add_track(TrackKind::Instrument, "Pad", None))
                .unwrap();
            a.insert_instrument(heard, Instrument::Synth).unwrap();
            play_notes(&mut a, heard, 0, BAR);
        }
        let gain = a.insert_plugin(heard, effect(), None).unwrap();
        wait_for(&mut a, gain);
        let clips = a.project().clips().map(|clip| (clip.id, clip.track));
        let clips: Vec<_> = clips.collect();
        a.edit(|e| {
            // Nothing rings into the next bar. What steers another track in a file would lack it.
            let half = clips.iter().map(|&(clip, _)| (clip, BAR / 2));
            e.trim_right(&half.collect::<Vec<_>>())?;
            if steers {
                e.set_output(&[lead], None)?;
                e.set_side_chain(&[gain], Some(lead))?;
            }
            for start in [BAR, 2 * BAR] {
                let copy = |&(clip, track)| ClipTarget { clip, track, start };
                e.copy_clips(&clips.iter().map(copy).collect::<Vec<_>>(), false)?;
            }
            Ok(())
        })
        .unwrap();
        agree(&mut a, &mut b);
        until([&mut a, &mut b], "Ben has the files", |[a, b]| {
            let is_done = |rig: &Rig| {
                let mut clips = rig.project().clips_on(heard);
                let all = clips.all(|c| rig.region_sound(c.id) == Some(RegionSound::UpToDate));
                all && rig.jobs().is_empty() && rig.sharing().unsent == 0
            };
            is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
        });
        let [a, b] = [&mut a, &mut b].map(bounce);
        let bar = |sound: &[f32], n| sound[n * BAR_SAMPLES..][..BAR_SAMPLES / 2].to_vec();
        let [up, down] = [0, 1].map(|n| peak(&bar(&a, n)));
        assert!(up > 0.01 && down < 1e-3, "{steers}: {up} {down}");
        for n in 0..3 {
            let most = difference(&bar(&a, n), &bar(&b, n));
            // The files have 24 bits.
            assert!(most < 1e-5, "bar {n}, {steers}: {most}");
        }
    }
}

/// This version cannot play what presses the pad down, so its file would be wrong for everybody.
/// Whoever asks for one learns why there is none.
#[test]
fn what_only_a_newer_moss_plays_steers_no_file() {
    let mut rig = Rig::new("Anna");
    let (lead, slot) = lead(&mut rig);
    let pad = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Pad", None))
        .unwrap();
    rig.insert_instrument(pad, Instrument::Synth).unwrap();
    play_notes(&mut rig, pad, 0, BAR);
    let gain = rig.insert_plugin(pad, effect(), None).unwrap();
    wait_for(&mut rig, gain);
    rig.edit(|e| e.set_side_chain(&[gain], Some(lead))).unwrap();
    let choose = |rig: &mut Rig, table| {
        rig.edit(|e| e.turn_knobs(slot, &[(TABLE, table)])).unwrap();
    };
    let has_file = |rig: &mut Rig| {
        rig.until("the file is there, or none is made", |rig| {
            rig.jobs().is_empty()
        });
        let project = rig.project();
        let print = project.exact_print(&project.passages(pad)[0], &project.segments(pad)[0]);
        print.is_some()
    };
    // The table comes when the file is ordered already.
    rig.render_track(pad).unwrap();
    choose(&mut rig, Some(100.0));
    assert!(!has_file(&mut rig));
    let why = rig.render_track(pad).unwrap_err().to_string();
    assert_eq!(
        why,
        format!("“Wave Synth” on “Lead” does not run. {UPDATE}")
    );
    choose(&mut rig, None);
    rig.render_track(pad).unwrap();
    assert!(has_file(&mut rig));
}

// ---- curves on lists ----------------------------------------------------------------

/// The last table that this version knows, as a place on a curve.
fn last_table(rig: &Rig, slot: SlotId) -> f64 {
    let device = &rig.project().slot(slot).unwrap().device;
    let mut all = built_in_parameters(device).unwrap().iter();
    let table = all.find(|it| it.id == TABLE).unwrap();
    table.to_unit(table.items().unwrap().len() as f64 - 1.0)
}

#[test]
fn a_point_stays_inside_the_known_items() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    let of = Automated::Knob(slot, TABLE);
    let last = last_table(&rig, slot);
    assert!(last < 1.0);
    let values = |rig: &Rig| -> Vec<f64> {
        let points = rig.project().points(of);
        points.iter().map(|point| point.value).collect()
    };

    // The knob, turned at a point and between two, and a line that is drawn.
    rig.edit(|e| e.add_points(of, &[(0, 0.0), (BAR, 0.0)]))
        .unwrap();
    for tick in [0, BAR / 2] {
        rig.edit(|e| e.write_automation_point(of, tick, 1.0))
            .unwrap();
    }
    assert_eq!(values(&rig), [last, last, 0.0]);
    rig.edit(|e| e.write_automation(of, 0..BAR, &[(0, 1.0), (BAR / 2, 0.1)], 1.0))
        .unwrap();
    assert!(values(&rig).iter().all(|value| *value <= last));

    // A point that is dragged, and a curve that is thinned out.
    let mut points = rig.project().points(of).to_vec();
    points[0].value = 1.0;
    rig.edit(|e| e.move_points(of, &points)).unwrap();
    assert_eq!(values(&rig)[0], last);
    rig.edit(|e| e.thin_automation(&[of], 0.01)).unwrap();
    assert!(values(&rig).iter().all(|value| *value <= last));

    // The knob in a hand, over the curve.
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(0);
    rig.move_faders(of, 1.0, false, false).unwrap();
    rig.play_for(Duration::from_millis(300));
    rig.move_faders(of, 1.0, false, true).unwrap();
    rig.stop();
    rig.tick();
    assert!(values(&rig).contains(&last));
    assert!(values(&rig).iter().all(|value| *value <= last));
    assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
}

/// Points of a newer Moss keep their values as long as nobody chooses another one.
#[test]
fn an_unknown_point_keeps_its_value() {
    let (mut a, mut b) = together();
    let (track, slot) = lead(&mut a);
    let of = Automated::Knob(slot, TABLE);
    let far = 100.0 / 127.0;
    agree(&mut a, &mut b);
    b.edit(|e| {
        e.set_knob_end(|_, _| 1.0);
        e.add_points(of, &[(0, far)])
    })
    .unwrap();
    agree(&mut a, &mut b);
    let mut points = a.project().points(of).to_vec();
    points[0].tick = BAR;
    a.edit(|e| e.move_points(of, &points)).unwrap();
    let copy = a.edit(|e| e.duplicate_track(track, |_| true)).unwrap();
    let copy = a.project().slots(copy)[0].id;
    for slot in [slot, copy] {
        let points = a.project().points(Automated::Knob(slot, TABLE));
        assert_eq!((points[0].tick, points[0].value), (BAR, far));
    }

    // Commands that copy points, or cut a line without choosing a value.
    let course = [(4 * BAR, far, Bend::STRAIGHT)];
    a.edit(|e| e.add_course(of, &course)).unwrap();
    let clips: Vec<_> = a.project().clips_on(track).map(|clip| clip.id).collect();
    a.points_at_borders(of, &clips, true).unwrap();
    let points = a.project().points(of);
    assert!(points.len() > 3);
    assert!(points.iter().all(|point| point.value == far), "{points:?}");
}

/// The same notes twice: with a table that only a curve chooses, and with one on the knob.
fn on_a_curve_and_fixed(table: f64, play: fn(&mut Rig, TrackId) -> Vec<f32>) -> [Vec<f32>; 2] {
    let mut rig = Rig::new("Anna");
    offer_wave_synth();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    play_notes(&mut rig, track, 0, BAR);
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let of = Automated::Knob(slot, TABLE);
    rig.edit(|e| e.add_points(of, &[(0, table / 127.0)]))
        .unwrap();
    let on_curve = play(&mut rig, track);
    rig.edit(|e| {
        e.delete_automation(&[of])?;
        e.turn_knobs(slot, &[(TABLE, Some(table))])
    })
    .unwrap();
    [on_curve, play(&mut rig, track)]
}

// A table that is not there sounds like the one before it. These use tables that no other test
// here has, because they stay once they are built.

#[test]
fn no_table_is_built_while_playing() {
    let [on_curve, fixed] = on_a_curve_and_fixed(30.0, |rig, track| {
        until_all_play(rig, track);
        listen(rig, 1)
    });
    assert_same("the table of the curve", &on_curve, &fixed);
}

#[test]
fn a_bounce_builds_its_tables_first() {
    let [on_curve, fixed] = on_a_curve_and_fixed(31.0, |rig, _| bounce(rig));
    assert_same("the table of the curve", &on_curve, &fixed);
}

/// So close to the border of two tables, only the rounding decides which of them it is.
#[test]
fn a_point_between_two_tables_plays_the_same_one_each_time() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let of = Automated::Knob(slot, TABLE);
    // The audio thread gets it in single precision, and there it belongs to the next one.
    let below = |table: f64| (table + 0.5) / 127.0 - 1e-10;
    rig.edit(|e| e.add_points(of, &[(0, below(36.0))])).unwrap();
    let path = rig.folder().join("Song.wav");
    let mut play = || {
        let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
        finish(&mut rig, job.unwrap()).unwrap();
        samples(&path)
    };
    let first = play();
    for table in [36.0, 37.0] {
        moss_instruments::wave::prepare(TABLE, table);
    }
    assert!(peak(&first) > 0.02 && first == play());

    // Only a newer Moss has one behind the last.
    let last = last_table(&rig, slot) * 127.0;
    rig.edit(|e| {
        e.set_knob_end(|_, _| 1.0);
        e.add_points(of, &[(0, below(last.round()))]).map(drop)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, told());
}

// ---- one step to take back -----------------------------------------------------------

/// The places of a source and a target in their lists.
fn places(source: &str, target: &str) -> (usize, usize) {
    let target_id = |id: &u16| {
        let knob = Instrument::WaveSynth.parameter(*id).unwrap();
        format!("{} {}", knob.group, knob.name) == target
    };
    let source = SOURCES.iter().position(|it| *it == source);
    (source.unwrap(), TARGETS.iter().position(target_id).unwrap())
}

fn point(time: f64, level: f64) -> LfoPoint {
    LfoPoint {
        number: None,
        time,
        level,
        curve: 0.0,
    }
}

#[test]
fn each_is_one_step_and_cmd_z_takes_it_back() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let wobble = places("LFO 1", "Filter Cutoff");
    let amount = Automated::Knob(slot, pair(wobble.0, wobble.1, Part::Amount));
    type Step = Box<dyn Fn(&mut Editor) -> Result<(), EditError>>;
    let steps: [(&str, Step); 7] = [
        (
            "Assign LFO 1 to Filter Cutoff",
            Box::new(move |e| wave_synth::assign(e, slot, wobble, 40.0, None, Some(2))),
        ),
        (
            "Draw LFO 1",
            Box::new(move |e| {
                let points = [point(0.0, 100.0), point(50.0, 0.0), point(75.0, 30.0)];
                wave_synth::draw_lfo(e, slot, 0, &points)
            }),
        ),
        (
            "Draw LFO 1",
            Box::new(move |e| {
                // One point moves, one goes and one is new.
                let mut points = wave_synth::lfo_points(e.project(), slot, 0);
                points[0].level = 10.0;
                points[1] = point(60.0, 20.0);
                wave_synth::draw_lfo(e, slot, 0, &points)
            }),
        ),
        (
            "Move Reverb",
            Box::new(move |e| wave_synth::move_inside(e, slot, "Reverb", 0)),
        ),
        (
            "Name Macro",
            Box::new(move |e| e.name_macro(slot, 1, " Bright\n")),
        ),
        (
            "Add Automation Point",
            Box::new(move |e| e.add_points(amount, &[(0, 0.7)]).map(drop)),
        ),
        (
            "Remove LFO 1 to Filter Cutoff",
            Box::new(move |e| wave_synth::unassign(e, slot, wobble)),
        ),
    ];
    let mut songs = Vec::new();
    for (label, step) in &steps {
        songs.push(rig.project().clone());
        let count = rig.editor().history().len();
        rig.edit(|e| step(e)).unwrap();
        assert_eq!(rig.editor().history().len(), count + 1, "{label}");
        assert_eq!(rig.editor().undo_label(UndoScope::Edits), Some(*label));
        let project = rig.project();
        match *label {
            "Assign LFO 1 to Filter Cutoff" => {
                let is = Modulation {
                    source: wobble.0,
                    target: wobble.1,
                    amount: 40.0,
                    both: true,
                    via: Some(2),
                };
                assert_eq!(wave_synth::modulations(project, slot), [is]);
            }
            "Move Reverb" => assert_eq!(
                wave_synth::effects_inside(project, slot),
                [
                    "Reverb",
                    "Drive",
                    "Chorus",
                    "Phaser",
                    "EQ",
                    "Compressor",
                    "Delay"
                ]
            ),
            "Name Macro" => {
                assert_eq!(project.slot(slot).unwrap().macro_names[1], "Bright");
            }
            "Remove LFO 1 to Filter Cutoff" => {
                assert_eq!(wave_synth::modulations(project, slot), []);
                assert!(project.curve(amount).is_none());
            }
            _ => {}
        }
    }
    let points = wave_synth::lfo_points(rig.project(), slot, 0);
    let shape = points.iter().map(|it| (it.time, it.level));
    assert_eq!(
        shape.collect::<Vec<_>>(),
        [(0.0, 10.0), (60.0, 20.0), (75.0, 30.0)]
    );
    assert_eq!(rig.project().slot(slot).unwrap().knobs[&4400], 6.0);
    for (before, (label, _)) in songs.iter().zip(&steps).rev() {
        rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(rig.project(), before, "{label}");
    }
}

/// Songs hold only what somebody has turned. The older instruments stay as they were.
#[test]
fn a_knob_back_where_it_was_is_not_stored() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let old = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Bass", None))
        .unwrap();
    let old = rig.insert_instrument(old, Instrument::Synth).unwrap();
    let (level, first) = (4000, -12.0);
    let of = Automated::Knob(slot, level);
    let unit = Instrument::WaveSynth
        .parameter(level)
        .unwrap()
        .to_unit(first);
    for way in 0..4 {
        rig.turn_knobs(slot, &[(level, Some(-20.0))]).unwrap();
        assert_eq!(rig.project().slot(slot).unwrap().knobs.len(), 1);
        match way {
            0 => rig.turn_knobs(slot, &[(level, Some(first))]).unwrap(),
            1 => rig.turn_by_hand(slot, &[(level, first)], true).unwrap(),
            2 => drop(rig.move_faders(of, unit, false, true).unwrap()),
            _ => rig.turn_knobs(slot, &[(level, None)]).unwrap(),
        }
        assert!(rig.project().slot(slot).unwrap().knobs.is_empty(), "{way}");
    }
    let knob = Instrument::Synth.parameters()[0];
    rig.turn_knobs(old, &[(knob.id, Some(knob.default))])
        .unwrap();
    assert_eq!(
        rig.project().slot(old).unwrap().knobs,
        [(knob.id, knob.default)].into()
    );
    // An amount that is dragged to 0 stays among the modulations.
    let amount = pair(0, 0, Part::Amount);
    rig.turn_knobs(slot, &[(amount, Some(30.0))]).unwrap();
    rig.turn_knobs(slot, &[(amount, Some(0.0))]).unwrap();
    assert_eq!(wave_synth::modulations(rig.project(), slot).len(), 1);
}

/// A modulation that has only a curve is no number of the slot, so no preset names it.
#[test]
fn a_preset_ends_the_ride_of_a_modulation_that_has_only_a_curve() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    let (source, target) = places("LFO 4", "Reverb Size");
    let amount = pair(source, target, Part::Amount);
    let presets = FactoryDevice::Instrument(Instrument::WaveSynth).presets();
    let mut values = presets.iter().filter_map(|it| it.sound().ok());
    assert!(values.all(|sound| !sound.values.contains_key(&amount)));
    let ridden = Automated::Knob(slot, amount);
    rig.edit(|e| e.add_points(ridden, &[(0, 0.5)])).unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(200));
    rig.set_value(ridden, 0.9).unwrap();
    rig.play_for(Duration::from_millis(200));
    assert_eq!(rig.value_of(ridden), Some(0.9));
    rig.load_preset(slot, 1).unwrap();
    // What was ridden goes back to the curve within 0.2 seconds.
    rig.play_for(Duration::from_millis(400));
    assert_eq!(rig.value_of(ridden), Some(0.5));
}

#[test]
fn only_what_is_there_can_be_assigned_drawn_and_moved() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let synth = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Bass", None)?;
            Ok(track)
        })
        .unwrap();
    let synth = rig.insert_instrument(synth, Instrument::Synth).unwrap();
    let count = rig.editor().history().len();
    type Wrong = Box<dyn Fn(&mut Editor) -> Result<(), EditError>>;
    let twice = LfoPoint {
        number: Some(3),
        ..point(0.0, 0.0)
    };
    let wrong: [Wrong; 9] = [
        Box::new(move |e| wave_synth::assign(e, synth, (0, 0), 1.0, None, None)),
        Box::new(move |e| wave_synth::assign(e, slot, (SOURCES.len(), 0), 1.0, None, None)),
        Box::new(move |e| wave_synth::assign(e, slot, (0, TARGETS.len()), 1.0, None, None)),
        Box::new(move |e| wave_synth::assign(e, slot, (0, 0), 1.0, None, Some(SOURCES.len()))),
        Box::new(move |e| wave_synth::draw_lfo(e, slot, 4, &[point(0.0, 0.0)])),
        Box::new(move |e| wave_synth::draw_lfo(e, slot, 0, &[point(0.0, 0.0); 17])),
        Box::new(move |e| wave_synth::draw_lfo(e, slot, 0, &[twice; 2])),
        Box::new(move |e| wave_synth::move_inside(e, slot, "Reverb", 7)),
        Box::new(move |e| wave_synth::move_inside(e, slot, "Filter", 0)),
    ];
    for (number, wrong) in wrong.iter().enumerate() {
        assert!(rig.edit(|e| wrong(e)).is_err(), "{number}");
    }
    assert_eq!(rig.editor().history().len(), count);
}

#[test]
fn another_source_takes_the_amount_along_in_one_step() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let of = |source| places(source, "Filter Cutoff");
    let velocity = Some(places("Velocity", "Filter Cutoff").0);
    rig.edit(|e| wave_synth::assign(e, slot, of("LFO 1"), 40.0, Some(false), velocity))
        .unwrap();
    rig.edit(|e| wave_synth::assign(e, slot, of("Env 2"), 10.0, None, None))
        .unwrap();
    let all = |rig: &Rig| wave_synth::modulations(rig.project(), slot);
    let before = all(&rig);
    let count = rig.editor().history().len();

    // Another LFO usually moves around the knob.
    rig.edit(|e| wave_synth::reassign(e, slot, of("LFO 1"), of("LFO 2")))
        .unwrap();
    let (source, target) = of("LFO 2");
    let moved = Modulation {
        source,
        target,
        amount: 40.0,
        both: true,
        via: velocity,
    };
    assert_eq!(all(&rig), [before[0], moved]);
    assert_eq!(rig.editor().history().len(), count + 1);
    // Another target changes nothing else.
    let pitch = (source, places("LFO 2", "Osc A Position").1);
    rig.edit(|e| wave_synth::assign(e, slot, (source, target), 40.0, Some(false), velocity))
        .unwrap();
    rig.edit(|e| wave_synth::reassign(e, slot, (source, target), pitch))
        .unwrap();
    let there = all(&rig);
    let there = there.iter().find(|m| (m.source, m.target) == pitch);
    assert!(there.is_some_and(|m| !m.both && m.amount == 40.0));
    // Not where another one is.
    let taken = |e: &mut Editor| wave_synth::reassign(e, slot, pitch, of("Env 2"));
    let now = all(&rig);
    assert!(rig.edit(taken).is_err());
    assert_eq!(all(&rig), now);
}

/// It is behind the last source of this Moss, so nothing here can say its name.
#[test]
fn the_via_of_a_newer_moss_stays_until_somebody_chooses_another() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let [first, second, third] = ["LFO 1", "LFO 2", "LFO 3"].map(|it| places(it, "Filter Cutoff"));
    let via = |to: (usize, usize)| pair(to.0, to.1, Part::Via);
    let stands = |rig: &Rig, to| (rig.project().slot(slot).unwrap().knobs.get(&via(to))).copied();
    for number in [SOURCES.len() + 1, 47] {
        let unknown = Some(number as f64);
        rig.edit(|e| {
            wave_synth::assign(e, slot, first, 40.0, None, None)?;
            e.turn_knobs(slot, &[(via(first), unknown)])
        })
        .unwrap();
        rig.tick();
        assert_eq!(rig.slot_state(slot).status, told());
        let now = wave_synth::modulations(rig.project(), slot)[0];
        assert_eq!((now.amount, now.via), (40.0, Some(number - 1)));

        // As the window and agents change the amount and the direction.
        rig.edit(|e| wave_synth::assign(e, slot, first, -10.0, Some(false), now.via))
            .unwrap();
        assert_eq!(stands(&rig, first), unknown);
        let count = rig.editor().history().len();
        rig.edit(|e| wave_synth::reassign(e, slot, first, second))
            .unwrap();
        assert_eq!(rig.editor().history().len(), count + 1);
        assert_eq!((stands(&rig, first), stands(&rig, second)), (None, unknown));
        let moved = wave_synth::modulations(rig.project(), slot);
        assert_eq!((moved.len(), moved[0].amount), (1, -10.0));
        // Nobody can choose it for another pair.
        let other = |e: &mut Editor| wave_synth::assign(e, slot, third, 1.0, None, now.via);
        assert!(rig.edit(other).is_err());

        rig.edit(|e| wave_synth::assign(e, slot, second, -10.0, None, Some(2)))
            .unwrap();
        rig.tick();
        assert_ne!(rig.slot_state(slot).status, told());
        rig.edit(|e| wave_synth::unassign(e, slot, second)).unwrap();
    }
}

/// Somebody with a newer Moss has chosen the next item of each menu, and a source and a target
/// that are new.
#[test]
fn nothing_here_stumbles_over_the_items_of_a_newer_moss() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    let device = rig.project().slot(slot).unwrap().device.clone();
    let all = || (built_in_parameters(&device).unwrap().iter()).chain(modulations(&device));
    let next = |knob: &moss_effects::Parameter| Some((knob.id, Some(knob.items()?.len() as f64)));
    let mut knobs: Vec<_> = all().filter_map(next).collect();
    assert!(knobs.len() > SOURCES.len() * TARGETS.len());
    knobs.push((pair(SOURCES.len(), 0, Part::Amount), Some(1.0)));
    knobs.push((pair(0, TARGETS.len(), Part::Amount), Some(1.0)));
    rig.edit(|e| e.turn_knobs(slot, &knobs)).unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, told());

    let project = rig.project();
    let found = wave_synth::modulations(project, slot);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|it| it.via == Some(SOURCES.len())));
    assert_eq!(wave_synth::effects_inside(project, slot).len(), 7);
    let own = project.slot(slot).unwrap();
    assert_eq!(values_of(&own.knobs), None);
    for knob in all() {
        let is_named = !wave_synth::name_of(own, knob).is_empty();
        assert!(
            is_named
                && !knob
                    .text(knob.items().map_or(0.0, |it| it.len() as f64))
                    .is_empty()
        );
        wave_synth::is_off_point(&device, &own.knobs, knob.id);
    }
    assert!(save(&mut rig, slot, "New", false).is_err());
    for lfo in 0..wave_synth::LFOS {
        assert!(!wave_synth::is_drawn(rig.project(), slot, lfo));
        assert_eq!(wave_synth::lfo_points(rig.project(), slot, lfo), []);
        rig.edit(|e| wave_synth::draw_lfo(e, slot, lfo, &[point(0.0, 50.0)]))
            .unwrap();
        assert!(wave_synth::is_drawn(rig.project(), slot, lfo));
    }
    rig.edit(|e| wave_synth::move_inside(e, slot, "Reverb", 0))
        .unwrap();
    for to in found.iter().map(|it| (it.source, it.target)) {
        rig.edit(|e| wave_synth::unassign(e, slot, to)).unwrap();
    }
    assert_eq!(wave_synth::modulations(rig.project(), slot), []);
}

/// Cmd-W does not wait until the hand lets go of the arc around a knob.
#[test]
fn a_song_that_closes_keeps_the_amount_in_the_hand() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let to = places("LFO 1", "Filter Cutoff");
    let wheel = SOURCES.iter().position(|it| *it == "Mod Wheel");
    rig.edit(|e| wave_synth::assign(e, slot, to, 40.0, Some(false), wheel))
        .unwrap();
    let before = wave_synth::modulations(rig.project(), slot);
    let amount = pair(to.0, to.1, Part::Amount);
    rig.turn_by_hand(slot, &[(amount, -30.0)], false).unwrap();
    assert_eq!(wave_synth::modulations(rig.project(), slot), before);
    rig.open();
    let now = wave_synth::modulations(rig.project(), slot);
    let amount = now[0].amount;
    assert!((amount + 30.0).abs() < 1e-9, "{amount}");
    let turned = Modulation {
        amount,
        ..before[0]
    };
    assert_eq!(now, [turned]);
}

#[test]
fn two_people_assign_two_pairs_and_keep_both() {
    let (mut a, mut b) = together();
    let (_, slot) = lead(&mut a);
    agree(&mut a, &mut b);
    let [first, second] = ["LFO 1", "LFO 2"].map(|lfo| places(lfo, "Filter Cutoff"));
    a.edit(|e| wave_synth::assign(e, slot, first, 40.0, None, None))
        .unwrap();
    b.edit(|e| wave_synth::assign(e, slot, second, -20.0, Some(false), None))
        .unwrap();
    // The same pair at the same time: it is as one of them wants it, and no mixture.
    let third = places("LFO 3", "Filter Cutoff");
    a.edit(|e| wave_synth::assign(e, slot, third, 10.0, None, None))
        .unwrap();
    b.edit(|e| wave_synth::assign(e, slot, third, 90.0, Some(false), Some(0)))
        .unwrap();
    agree(&mut a, &mut b);
    let all = wave_synth::modulations(a.project(), slot);
    assert_eq!(all, wave_synth::modulations(b.project(), slot));
    let amounts: Vec<_> = all.iter().map(|it| (it.source, it.amount)).collect();
    assert_eq!(amounts[..2], [(first.0, 40.0), (second.0, -20.0)]);
    let last = all[2];
    let whole = [(10.0, true, None), (90.0, false, Some(0))];
    assert!(whole.contains(&(last.amount, last.both, last.via)));
}

/// Two people do something to the same modulation at the same moment, each thing with each other
/// one. It ends as one of them has it, and no mixture: also by a knob in a hand, and by Cmd-Z.
#[test]
fn a_modulation_ends_as_somebody_has_it() {
    offer_wave_synth();
    let editor = |(number, name): (u128, &str)| {
        Editor::in_memory(Person {
            id: PersonId::from_raw(number),
            name: name.into(),
            colour: None,
        })
    };
    let mut people = [(1, "Anna"), (2, "Ben")].map(editor);
    let mut seen = 0;
    let mut meet = |people: &mut [Editor; 2]| {
        loop {
            let new = people.each_mut().map(|e| e.take_outgoing()).concat();
            if new.is_empty() {
                break;
            }
            for e in people.iter_mut() {
                e.receive((seen + 1..).zip(new.iter().cloned())).unwrap();
            }
            seen += new.len() as u64;
        }
        assert_eq!(people[0].document(), people[1].document());
    };
    let track = people[0].add_track(TrackKind::Instrument, "Lead", None);
    let device = Device::Instrument {
        number: 3,
        name: "Wave Synth".into(),
    };
    let slot = people[0].add_slot(track.unwrap(), device, None, None);
    let slot = slot.unwrap();
    meet(&mut people);

    fn assign(e: &mut Editor, slot: SlotId, to: (usize, usize), amount: f64) {
        let wheel = SOURCES.iter().position(|it| *it == "Mod Wheel");
        let (both, via) = (amount < 50.0, wheel.filter(|_| amount > 20.0));
        wave_synth::assign(e, slot, to, amount, Some(both), via).unwrap();
    }
    fn turn(e: &mut Editor, slot: SlotId, to: (usize, usize), part: Part, value: f64) {
        let id = pair(to.0, to.1, part);
        e.turn_knobs(slot, &[(id, Some(value))]).unwrap();
    }
    type Step = fn(&mut Editor, SlotId, (usize, usize));
    let steps: [(&str, Step); 6] = [
        ("takes it off", |e, slot, to| {
            wave_synth::unassign(e, slot, to).unwrap()
        }),
        ("assigns 80", |e, slot, to| assign(e, slot, to, 80.0)),
        ("assigns 15", |e, slot, to| assign(e, slot, to, 15.0)),
        ("turns the amount", |e, slot, to| {
            turn(e, slot, to, Part::Amount, -20.0)
        }),
        ("chooses another via", |e, slot, to| {
            turn(e, slot, to, Part::Via, 1.0)
        }),
        // Refused where the last step is that of the other.
        ("presses Cmd-Z", |e, _, _| drop(e.undo(UndoScope::Edits))),
    ];
    let mut mixed = Vec::new();
    // A pair of its own for each, as one that was never there is another case.
    let mut pairs =
        (0..SOURCES.len()).flat_map(|from| (0..TARGETS.len()).map(move |to| (from, to)));
    for (first, one) in &steps {
        for (second, two) in &steps {
            for before in ["never there", "assigned", "taken off"] {
                let to = pairs.next().unwrap();
                if before != "never there" {
                    assign(&mut people[0], slot, to, 10.0);
                    meet(&mut people);
                    assign(&mut people[1], slot, to, 40.0);
                }
                if before == "taken off" {
                    wave_synth::unassign(&mut people[1], slot, to).unwrap();
                }
                meet(&mut people);
                let row = |e: &Editor| {
                    let all = wave_synth::modulations(e.project(), slot);
                    all.into_iter().find(|it| (it.source, it.target) == to)
                };
                let [a, b] = &mut people;
                one(a, slot, to);
                two(b, slot, to);
                let own = [row(a), row(b)];
                meet(&mut people);
                let now = row(&people[0]);
                if !own.contains(&now) {
                    let case = format!("{before}, A {first}, B {second}");
                    mixed.push(format!("{case}: {own:?} {now:?}"));
                }
            }
        }
    }
    assert!(mixed.is_empty(), "{}: {mixed:#?}", mixed.len());
}

#[test]
fn two_people_name_and_turn_at_once() {
    let (mut a, mut b) = together();
    let (track, slot) = lead(&mut a);
    agree(&mut a, &mut b);
    a.edit(|e| e.name_macro(slot, 0, "Wobble")).unwrap();
    b.edit(|e| e.name_macro(slot, 3, "Bright")).unwrap();
    b.turn_knobs(slot, &[(4010, Some(70.0))]).unwrap();
    agree(&mut a, &mut b);
    // The names go with a copy of the track.
    let copy = a.edit(|e| e.duplicate_track(track, |_| true)).unwrap();
    for slot in [
        a.project().slot(slot).unwrap(),
        a.project().instrument(copy).unwrap(),
    ] {
        assert_eq!(slot.macro_names, ["Wobble", "", "", "Bright"]);
        assert_eq!(slot.knobs[&4010], 70.0);
    }
}

#[test]
fn a_move_without_room_renumbers() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let stored = |rig: &Rig| rig.project().slot(slot).unwrap().knobs.clone();
    let order = |rig: &Rig| wave_synth::effects_inside(rig.project(), slot);
    let go = |rig: &mut Rig, effect: &str, position| {
        let mut expected = order(rig);
        expected.retain(|it| *it != effect);
        rig.edit(|e| wave_synth::move_inside(e, slot, effect, position))
            .unwrap();
        assert_eq!(order(rig)[position], effect);
        let mut others = order(rig);
        others.retain(|it| *it != effect);
        assert_eq!(others, expected);
    };
    // Between Drive at 10 and Chorus at 20.
    go(&mut rig, "Reverb", 1);
    assert_eq!(stored(&rig), [(6401, 15.0)].into());
    go(&mut rig, "Reverb", 6);
    assert_eq!(stored(&rig), [(6401, 80.0)].into());
    // Two of them take turns at the second place, until there is no more room before it.
    let mut most = 0;
    for turn in 0..40 {
        go(&mut rig, ["Delay", "EQ"][turn % 2], 1);
        most = most.max(stored(&rig).len());
    }
    assert!(most > 4, "all of them have new places");
    // Two people have put two effects at the same place.
    rig.turn_knobs(slot, &[(6001, Some(33.0)), (6101, Some(33.0))])
        .unwrap();
    let place = order(&rig).iter().position(|it| *it == "Chorus").unwrap();
    go(&mut rig, "Phaser", place);
}

// ---- names --------------------------------------------------------------------------

#[test]
fn a_modulation_on_a_curve_has_a_name() {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let named = |name| Automated::Knob(slot, id(&rig, slot, name));
    for (of, wanted) in [
        (named("Osc A Table"), "1 Wave Synth Osc A Table"),
        (
            named("LFO 1 to Filter Cutoff"),
            "1 Wave Synth LFO 1 to Filter Cutoff",
        ),
    ] {
        rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
        assert_eq!(rig.name_of(of).as_deref(), Some(wanted));
    }
    // Only a newer Moss has it.
    assert_eq!(rig.name_of(Automated::Knob(slot, 65000)), None);
}

// ---- the effects inside, in a file ----------------------------------------------------

/// How a song with a note of half a second sounds in a file, and how its track does when it
/// is frozen.
fn files(knobs: &[(u16, Option<f64>)]) -> [Vec<f32>; 2] {
    offer_wave_synth();
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Lead", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::WaveSynth).unwrap();
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: TICKS_PER_QUARTER,
        key: 60,
        velocity: 100,
    };
    rig.edit(|e| {
        e.turn_knobs(slot, knobs)?;
        let clip = e.add_midi_clip(track, 0, TICKS_PER_QUARTER, "Note")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note])
    })
    .unwrap();
    let song = bounce(&mut rig);
    freeze(&mut rig, track).unwrap();
    [song, read(&file_of(&rig, track))]
}

/// Between these seconds.
fn part(file: &[f32], from: f64, to: f64) -> &[f32] {
    let [from, to] = [from, to].map(|time| 2 * (time * 48000.) as usize);
    &file[from.min(file.len())..to.min(file.len())]
}

#[test]
fn the_reverb_inside_is_not_cut_off() {
    let dry = files(&[]);
    let wet = files(&[(6400, Some(1.)), (6404, Some(5.)), (6408, Some(50.))]);
    for (dry, wet) in dry.iter().zip(&wet) {
        assert_eq!(peak(part(dry, 1.5, 60.)), 0.);
        // It loses 60 dB in 5 seconds, and the file ends where it is at -90 dB.
        assert!(peak(part(wet, 4.5, 5.5)) > 1e-4);
        let end = &wet[wet.len() - 9600..];
        assert!(peak(end) > 0. && peak(end) < 1e-4, "{}", peak(end));
    }
}

#[test]
fn a_late_echo_inside_is_not_cut_off() {
    // A whole note with a dot, which is three seconds, and nothing of the note itself.
    let echo = [(6300, 1.), (6303, 20.), (6305, 0.), (6309, 100.)];
    for file in files(&echo.map(|(id, value)| (id, Some(value)))) {
        // That is longer than a file waits for more.
        assert_eq!(peak(part(&file, 0., 2.9)), 0.);
        assert!(peak(part(&file, 3.1, 3.4)) > 0.01);
        assert_eq!(peak(part(&file, 4.5, 60.)), 0.);
    }
}

/// There the song stands still, and the engine says that it is somewhere else.
#[test]
fn the_end_of_a_bounce_leaves_no_hole() {
    for effect in [6100, 6200] {
        let [song, frozen] = files(&[(4304, Some(1000.)), (effect, Some(1.))]);
        assert!(peak(part(&song, 0.5, 0.6)) > 0.01);
        assert!(song == frozen, "{effect}");
    }
}

// ---- the kinds of files ---------------------------------------------------------------

/// Each track or region alone, in a file with a name of its own.
fn export_named(
    rig: &mut Rig,
    source: BounceSource,
    folder: &Path,
    options: ExportOptions,
) -> Result<BounceResult, String> {
    let template: NameTemplate = "{number} {name} Night Drive".parse().unwrap();
    let job = rig.export_named(source, folder, options, &template);
    finish(rig, job.unwrap())
}

/// The table goes along a curve, and the reverb inside rings on behind the end.
#[test]
fn each_kind_of_file_has_the_sound_of_the_song() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    rig.edit(|e| {
        let tables = [(0, 26.0 / 127.0), (BAR, 29.0 / 127.0)];
        e.add_points(Automated::Knob(slot, TABLE), &tables)?;
        let reverb = [(6400, 1.), (6404, 1.), (6408, 50.)];
        e.turn_knobs(slot, &reverb.map(|(id, value)| (id, Some(value))))
    })
    .unwrap();
    let folder = rig.folder().join("Files");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("Song.wav");
    let bounce = |rig: &mut Rig, path: &Path, options: ExportOptions| {
        let job = rig.bounce_as(path, options).unwrap();
        let made = finish(rig, job).unwrap();
        assert!(made.remarks.is_empty(), "{:?}", made.remarks);
        made.levels[0]
    };
    let kind = |kind, rate| ExportOptions {
        format: FileFormat { kind, rate },
        ..ExportOptions::default()
    };
    let float = kind(FileKind::Wav(Format::Float32), FileRate::Hz48000);
    bounce(&mut rig, &path, float);
    let song = samples(&path);
    assert!(peak(&song) > 0.02 && song.len() > BAR_SAMPLES + 48_000);

    let slower = to_44100(&song, |_| true).unwrap();
    let expected = folder.join("Expected.wav");
    for format in [Format::Pcm16, Format::Pcm24, Format::Float32] {
        for (rate, hz, sound) in [
            (FileRate::Hz48000, 48_000., &song),
            (FileRate::Hz44100, 44_100., &slower),
        ] {
            write_wav(&expected, sound, hz, 2, format).unwrap();
            bounce(&mut rig, &path, kind(FileKind::Wav(format), rate));
            let [made, expected] = [&path, &expected].map(|path| std::fs::read(path).unwrap());
            assert!(made == expected, "{format:?}, {hz} Hz");
        }
    }

    let mut loud = kind(FileKind::Wav(Format::Pcm16), FileRate::Hz44100);
    loud.render.normalize = Normalize::On;
    let top = bounce(&mut rig, &path, loud).true_peak_dbtp;
    assert!((-0.005..=0.).contains(&top), "{top} dBTP");

    let mut alone = float;
    alone.render.include_tail = true;
    alone.render.include_volume_pan = true;
    let source = BounceSource::Tracks(vec![track]);
    let made = export_named(&mut rig, source, &folder, alone).unwrap();
    let stem = folder.join("01 Lead Night Drive.wav");
    assert_eq!(made.files, [stem.as_path()]);
    let stem = samples(&stem);
    assert_eq!(stem.len(), song.len());
    assert!(difference(&stem, &song) < 1e-6);

    if WRITES_M4A {
        let path = folder.join("Song.m4a");
        bounce(&mut rig, &path, kind(FileKind::M4a, FileRate::Hz48000));
        let small = read(&path);
        assert_eq!(small.len(), song.len());
        let energy = |sound: &mut dyn Iterator<Item = f32>| sound.map(|x| x * x).sum::<f32>();
        let lost = energy(&mut small.iter().zip(&song).map(|(a, b)| a - b));
        let whole = energy(&mut song.iter().copied());
        assert!(lost < 0.01 * whole, "{lost} of {whole}");
    }
}

/// A free LFO and a curve go by the place in the song, so a file from the middle has to begin
/// where they are. The files of the tracks are together that of the song.
#[test]
fn files_from_the_middle_sound_as_the_song_does_there() {
    let mut rig = Rig::new("Anna");
    let (lead, lead_slot) = lead(&mut rig);
    let pad = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Pad", None))
        .unwrap();
    let pad_slot = rig.insert_instrument(pad, Instrument::WaveSynth).unwrap();
    for (track, bar) in [(pad, 0), (lead, 2), (pad, 3), (lead, 5)] {
        play_notes(&mut rig, track, bar * BAR, BAR);
    }
    let wobble = places("LFO 1", "Filter Cutoff");
    // Mode is Free, and no bar begins with the same phase as another.
    let knobs = [(4200, 1.), (4202, 900.), (4404, 0.), (4401, 1.3)];
    let knobs = knobs.map(|(id, value)| (id, Some(value)));
    for slot in [lead_slot, pad_slot] {
        rig.edit(|e| {
            e.turn_knobs(slot, &knobs)?;
            wave_synth::assign(e, slot, wobble, 60., None, None)?;
            let tables = [(0, 26. / 127.), (6 * BAR, 29. / 127.)];
            e.add_points(Automated::Knob(slot, TABLE), &tables)
        })
        .unwrap();
    }
    for track in [lead, pad] {
        until_all_play(&mut rig, track);
    }
    let folder = rig.folder().join("Files");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("Song.wav");
    let mut options = ExportOptions {
        format: Format::Float32.into(),
        ..ExportOptions::default()
    };
    options.render.include_tail = true;
    options.render.include_volume_pan = true;
    let bounce = |rig: &mut Rig, options: ExportOptions| {
        let job = rig.bounce_as(&path, options).unwrap();
        finish(rig, job).unwrap();
        samples(&path)
    };
    let song = bounce(&mut rig, options);
    let bars = |from: usize, to: usize| &song[from * BAR_SAMPLES..to * BAR_SAMPLES];
    // The same notes sound otherwise in another bar.
    assert!(difference(bars(2, 3), bars(5, 6)) > 0.01);

    options.range = BounceRange::Ticks(2 * BAR, 4 * BAR);
    let mix = bounce(&mut rig, options);
    assert!(difference(&mix[..2 * BAR_SAMPLES], bars(2, 4)) < 1e-6);
    let source = BounceSource::Tracks(vec![lead, pad]);
    let made = export_named(&mut rig, source, &folder, options).unwrap();
    assert!(made.remarks.is_empty(), "{:?}", made.remarks);
    let [a, b] = [0, 1].map(|n| samples(&made.files[n]));
    assert_eq!([a.len(), b.len()], [mix.len(); 2]);
    let both: Vec<_> = a.iter().zip(&b).map(|(a, b)| a + b).collect();
    assert!(difference(&both, &mix) < 1e-6);

    let last = rig.project().clips_on(lead).find(|c| c.start == 5 * BAR);
    let source = BounceSource::Regions(vec![last.unwrap().id]);
    options.range = BounceRange::Song;
    options.render.include_tail = false;
    let made = export_named(&mut rig, source, &folder, options).unwrap();
    assert!(difference(&samples(&made.files[0]), bars(5, 6)) < 1e-6);
}

// ---- presets --------------------------------------------------------------------------

const WAVE: FactoryDevice = FactoryDevice::Instrument(Instrument::WaveSynth);

fn presets(rig: &Rig) -> InstrumentPresets {
    InstrumentPresets::of(rig.profile.folder())
}

fn file(rig: &Rig, name: &str) -> PathBuf {
    let folder = rig.profile.folder().join("Presets/Wave Synth");
    std::fs::create_dir_all(&folder).unwrap();
    folder.join(format!("{name}.mosspreset"))
}

/// Something of each kind that a sound can have.
fn growl(rig: &mut Rig, slot: SlotId) {
    let wobble = places("LFO 1", "Filter Cutoff");
    let still = places("Macro 2", "Filter Cutoff");
    rig.edit(|e| {
        let knobs = [(4002, 1.0), (TABLE, 33.0), (4200, 1.0), (4202, 123.456)];
        e.turn_knobs(slot, &knobs.map(|(id, value)| (id, Some(value))))?;
        wave_synth::assign(e, slot, wobble, 40.0, Some(false), Some(2))?;
        wave_synth::assign(e, slot, still, 0.0, None, None)?;
        e.name_macro(slot, 1, "Wobble")
    })
    .unwrap();
}

/// What is heard and what the macros are called.
fn sound(rig: &Rig, slot: SlotId) -> (BTreeMap<u16, f64>, [String; 4]) {
    let slot = rig.project().slot(slot).unwrap();
    (values_of(&slot.knobs).unwrap(), slot.macro_names.clone())
}

fn sound_of(rig: &Rig, slot: SlotId) -> Sound {
    Sound::of(rig.project(), rig.project().slot(slot).unwrap())
}

fn preset_of(rig: &Rig, slot: SlotId) -> &str {
    &rig.project().slot(slot).unwrap().preset
}

fn load(rig: &mut Rig, slot: SlotId, name: &str) {
    let preset = presets(rig).named(WAVE, name).unwrap();
    rig.load_instrument_preset(slot, &preset).unwrap();
}

/// As with the presets of all other devices: what a hand has left does not go on over the new sound.
#[test]
fn a_sound_ends_what_goes_on_as_a_hand_has_left_it() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    let id = id(&rig, slot, "Filter Cutoff");
    let cutoff = Automated::Knob(slot, id);
    let stands = |rig: &Rig| Session::standing_knob(rig.project().slot(slot).unwrap(), id);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(200));
    rig.set_value(cutoff, 0.123).unwrap();
    rig.play_for(Duration::from_millis(200));
    assert_ne!(rig.knob(slot, id), stands(&rig));
    let preset = presets(&rig).all(WAVE).swap_remove(0);
    rig.load_instrument_preset(slot, &preset).unwrap();
    // It glides to the new value.
    rig.play_for(Duration::from_secs(1));
    let (heard, stands) = (rig.knob(slot, id).unwrap(), stands(&rig).unwrap());
    assert!((heard / stands - 1.).abs() < 1e-6, "{heard}, not {stands}");
}

fn save(rig: &mut Rig, slot: SlotId, name: &str, replace: bool) -> Result<String, String> {
    let saved = rig.save_instrument_preset(slot, name, "Bass", None, replace);
    saved.map_err(|error| error.to_string())
}

fn names(rig: &Rig) -> Vec<String> {
    presets(rig)
        .all(WAVE)
        .into_iter()
        .map(|it| it.name)
        .collect()
}

#[test]
fn save_quit_and_load() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    let saved = sound(&rig, slot);
    let label = rig.editor().undo_label(UndoScope::Edits).map(str::to_owned);
    assert_eq!(
        save(&mut rig, slot, " My Growl.mosspreset ", false).unwrap(),
        "My Growl"
    );
    assert_eq!(preset_of(&rig, slot), "My Growl");
    // Cmd-Z takes back what somebody did to the song.
    assert_eq!(rig.editor().undo_label(UndoScope::Edits), label.as_deref());
    let other = rig.folder().join("Other.moss");
    rig.close();
    Session::create(&other, rig.setup())
        .unwrap()
        .close()
        .unwrap();
    rig.restart();

    rig.open_song(&other);
    let (_, slot) = lead(&mut rig);
    load(&mut rig, slot, "My Growl");
    assert_eq!(sound(&rig, slot), saved);
    assert_eq!(preset_of(&rig, slot), "My Growl");
    rig.open();
    let track = rig.project().tracks_in_order()[0].id;
    let slot = rig.project().instrument(track).unwrap().id;
    assert_eq!(preset_of(&rig, slot), "My Growl", "in the first song");

    // Somebody sends the file.
    let ben = Rig::new("Ben");
    std::fs::copy(file(&rig, "My Growl"), file(&ben, "From Anna")).unwrap();
    let list = presets(&ben).all(WAVE);
    let own: Vec<_> = list.iter().filter(|it| it.is_own()).collect();
    assert_eq!((own.len(), own[0].name.as_str()), (1, "From Anna"));
    assert_eq!(own[0].category(), "Bass");
    assert_eq!(own[0].sound().unwrap().values, saved.0);
}

#[test]
fn loading_clears_what_was_there() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = lead(&mut rig);
    let ours = presets(&rig).all(WAVE).remove(0);
    let is = ours.sound().unwrap().clone();
    load(&mut rig, slot, &ours.name);
    assert_eq!(sound(&rig, slot), (is.values.clone(), is.macros.clone()));

    growl(&mut rig, slot);
    let curve = Automated::Knob(slot, 4202);
    rig.edit(|e| {
        // One that only a newer Moss has, and a table that only it has.
        e.turn_knobs(slot, &[(4999, Some(1.0)), (TABLE, Some(100.0))])?;
        e.name_macro(slot, 3, "Another")?;
        e.add_points(curve, &[(0, 0.5)]).map(drop)
    })
    .unwrap();
    rig.tick();
    assert_eq!(rig.slot_state(slot).status, told());
    assert_eq!(save(&mut rig, slot, "Half", false).unwrap_err(), UPDATE);
    assert!(!names(&rig).contains(&"Half".into()));

    load(&mut rig, slot, &ours.name);
    let now = rig.project().slot(slot).unwrap();
    assert_eq!((&now.knobs, &now.macro_names), (&is.values, &is.macros));
    assert!(rig.project().curve(curve).is_some(), "curves stay");
    until_all_play(&mut rig, track);
}

/// The amount can be on a curve alone, and the rest of the assignment belongs to the preset.
#[test]
fn a_modulation_on_a_curve_keeps_its_via_and_both_ways() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let to = places("LFO 1", "Osc A Level");
    let amount = pair(to.0, to.1, Part::Amount);
    let wheel = SOURCES.iter().position(|it| *it == "Mod Wheel");
    rig.edit(|e| {
        wave_synth::assign(e, slot, to, 40.0, Some(false), wheel)?;
        e.add_points(Automated::Knob(slot, amount), &[(0, 0.7)])?;
        e.turn_knobs(slot, &[(amount, None)])
    })
    .unwrap();
    let before = wave_synth::modulations(rig.project(), slot);
    assert_eq!((before[0].both, before[0].via), (false, wheel));
    save(&mut rig, slot, "Curved", false).unwrap();
    load(&mut rig, slot, "Curved");
    assert_eq!(wave_synth::modulations(rig.project(), slot), before);
}

#[test]
fn cmd_z_brings_the_old_sound_back() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "Growl", false).unwrap();
    let ours = presets(&rig)
        .all(WAVE)
        .into_iter()
        .find(|it| !it.is_own())
        .unwrap();
    let before = rig.project().clone();
    let steps = rig.editor().history().len();
    load(&mut rig, slot, &ours.name);
    assert_eq!(rig.editor().history().len(), steps + 1);
    assert_eq!(
        rig.editor().undo_label(UndoScope::Edits),
        Some("Load Preset")
    );
    assert_ne!(rig.project(), &before);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project(), &before);
    assert_eq!(preset_of(&rig, slot), "Growl");
}

#[test]
fn the_name_stays_when_a_knob_is_turned() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "Growl", false).unwrap();
    let preset = presets(&rig).named(WAVE, "growl").unwrap();
    let is_edited = |rig: &Rig| {
        let mut now = sound_of(rig, slot);
        now.name = "gRoWl".into();
        preset.differs_from(&now)
    };
    load(&mut rig, slot, "Growl");
    assert!(!is_edited(&rig));
    rig.turn_knobs(slot, &[(4205, Some(20.0))]).unwrap();
    assert!(is_edited(&rig));
    assert_eq!(preset_of(&rig, slot), "Growl");
    rig.turn_knobs(slot, &[(4205, Some(0.0))]).unwrap();
    assert!(!is_edited(&rig));
    rig.edit(|e| e.name_macro(slot, 0, "Other")).unwrap();
    assert!(is_edited(&rig));
}

/// Also what only a newer Moss knows.
#[test]
fn escape_and_undo_bring_back_settings_from_a_newer_moss() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    let changed = changes();
    save(&mut rig, slot, "Growl", false).unwrap();
    assert!(changes() > changed);
    let of_newer = 6900;
    let knobs = [(4205, Some(20.0)), (of_newer, Some(1.0))];
    rig.edit(|e| e.turn_knobs(slot, &knobs)).unwrap();
    let before = sound_of(&rig, slot);
    assert_eq!(before.name, "Growl");
    let ours = presets(&rig).all(WAVE).into_iter().find(|it| !it.is_own());
    let steps = rig.editor().history().len();
    rig.try_preset(slot, ours.as_ref()).unwrap();
    assert_ne!(
        Sound::of(rig.project(), rig.slot_heard(slot).unwrap()),
        before
    );
    assert_eq!(sound_of(&rig, slot), before);
    rig.try_preset(slot, None).unwrap();
    assert_eq!(
        Sound::of(rig.project(), rig.slot_heard(slot).unwrap()),
        before
    );
    assert_eq!(rig.editor().history().len(), steps);

    rig.try_preset(slot, ours.as_ref()).unwrap();
    rig.keep_tried().unwrap();
    assert_eq!(sound_of(&rig, slot).knobs.get(&of_newer), None);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(sound_of(&rig, slot), before);
}

#[test]
fn a_name_that_exists_asks_first() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "Growl", false).unwrap();
    // A newer Moss has written more into it.
    let path = file(&rig, "Growl");
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text.replace("\nend\n", "\ncolor 3\nend\n");
    std::fs::write(&path, &text).unwrap();
    rig.turn_knobs(slot, &[(4202, Some(5000.0))]).unwrap();
    rig.edit(|e| e.name_preset(slot, "Before")).unwrap();
    let refused = save(&mut rig, slot, "Growl", false).unwrap_err();
    assert_eq!(
        refused,
        "There is already a preset named “Growl”. Choose another name."
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(preset_of(&rig, slot), "Before");

    assert_eq!(save(&mut rig, slot, "Growl", true).unwrap(), "Growl");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\n4202 5000\n") && text.contains("\ncolor 3\n"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );

    // One of ours: theirs takes its place until it goes.
    let all = names(&rig);
    let ours = presets(&rig)
        .all(WAVE)
        .into_iter()
        .find(|it| !it.is_own())
        .unwrap();
    let refused = save(&mut rig, slot, &ours.name, false).unwrap_err();
    assert!(refused.starts_with("There is already a preset named"));
    save(&mut rig, slot, &ours.name, true).unwrap();
    assert_eq!(names(&rig), all);
    assert_eq!(
        presets(&rig)
            .named(WAVE, &ours.name)
            .unwrap()
            .sound()
            .unwrap()
            .values,
        sound(&rig, slot).0
    );
    let trash = |path: &Path| std::fs::remove_file(path).map_err(|error| error.to_string());
    presets(&rig).delete(WAVE, &ours.name, trash).unwrap();
    assert_eq!(presets(&rig).named(WAVE, &ours.name).unwrap(), ours);
    let refused = presets(&rig).delete(WAVE, &ours.name, trash).unwrap_err();
    assert!(refused.to_string().contains("comes with Moss"), "{refused}");

    let mut say = |name: &str| save(&mut rig, slot, name, true).unwrap_err();
    assert_eq!(say(" "), "Enter a name for the preset.");
    assert!(say("AC/DC").starts_with("Enter a name without a slash"));
    assert_eq!(
        say(".hidden"),
        "Enter a preset name that does not begin with a period."
    );
    assert_eq!(say(&"é".repeat(129)), "Enter a shorter preset name.");
    let refused = rig.save_instrument_preset(slot, "Name", "Sounds", None, false);
    assert_eq!(
        refused.unwrap_err().to_string(),
        "Choose a category for the preset."
    );
}

/// How many files there are.
fn count(rig: &Rig) -> usize {
    let folder = file(rig, "").parent().unwrap().to_owned();
    std::fs::read_dir(folder).unwrap().count()
}

/// A Mac takes an accent for the same, whether it is a part of its letter or behind it, and "ss"
/// for "ß". On Linux these are two files each.
#[test]
fn what_the_disk_takes_for_the_same_name_asks_first() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "Other", false).unwrap();
    let other = std::fs::read(file(&rig, "Other")).unwrap();
    rig.turn_knobs(slot, &[(4202, Some(5000.0))]).unwrap();
    for (there, typed) in [
        ("Cafe\u{301}", "Caf\u{e9}"),
        ("\u{1112}\u{1161}\u{11ab}", "\u{d55c}"),
        ("Groß", "GROSS"),
        ("Loud", "LOUD"),
    ] {
        let path = file(&rig, there);
        std::fs::write(&path, &other).unwrap();
        let is_same = file(&rig, typed).exists();
        let files = count(&rig);
        let refused = save(&mut rig, slot, typed, false).err();
        assert_eq!(std::fs::read(&path).unwrap(), other, "{typed}");
        if !is_same {
            // Both are there, and each is found by its own name.
            assert_eq!((refused, count(&rig)), (None, files + 1), "{typed}");
            assert_eq!(presets(&rig).named(WAVE, there).unwrap().name, there);
            assert_eq!(presets(&rig).named(WAVE, typed).unwrap().name, typed);
            std::fs::remove_file(file(&rig, typed)).unwrap();
            // Somebody has answered a question about one that is gone meanwhile.
            assert!(presets(&rig).delete(WAVE, typed, |_| Ok(())).is_err());
            assert!(presets(&rig).rename(WAVE, typed, "New").is_err());
            assert_eq!(presets(&rig).rename(WAVE, "Other", typed).unwrap(), typed);
            assert_eq!(presets(&rig).rename(WAVE, typed, "Other").unwrap(), "Other");
            assert_eq!(std::fs::read(&path).unwrap(), other, "{typed}");
            continue;
        }
        let say = format!("There is already a preset named “{there}”. Choose another name.");
        assert_eq!(refused.as_ref(), Some(&say));
        let refused = presets(&rig).rename(WAVE, "Other", typed).unwrap_err();
        assert_eq!(refused.to_string(), say);
        assert_eq!(std::fs::read(&path).unwrap(), other, "{typed}");
        assert_eq!(presets(&rig).named(WAVE, typed).unwrap().name, there);

        assert_eq!(save(&mut rig, slot, typed, true).unwrap(), there);
        assert_ne!(std::fs::read(&path).unwrap(), other, "{typed}");
        assert_eq!(count(&rig), files);
        // Its own name can be written in another way.
        assert_eq!(presets(&rig).rename(WAVE, there, typed).unwrap(), typed);
        assert_eq!(count(&rig), files);
    }
}

/// Somebody else has named these files.
#[test]
fn a_file_is_the_preset_whatever_is_around_its_name() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "Other", false).unwrap();
    let other = std::fs::read(file(&rig, "Other")).unwrap();
    rig.turn_knobs(slot, &[(4202, Some(5000.0))]).unwrap();
    let files = [("Loud", "Loud.MOSSPRESET"), ("Wide", " Wide .mosspreset")];
    for (name, written) in files {
        let path = file(&rig, "").with_file_name(written);
        std::fs::write(&path, &other).unwrap();
        load(&mut rig, slot, name);
        assert_eq!(preset_of(&rig, slot), name);
        rig.turn_knobs(slot, &[(4202, Some(5000.0))]).unwrap();
        let refused = save(&mut rig, slot, name, false).unwrap_err();
        assert!(refused.contains(&format!("already a preset named “{name}”")));
        assert_eq!(std::fs::read(&path).unwrap(), other);
        save(&mut rig, slot, name, true).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), other);
        assert_eq!(count(&rig), 2);
        presets(&rig).rename(WAVE, name, "New").unwrap();
        assert!(!path.exists() && count(&rig) == 2);
        std::fs::remove_file(file(&rig, "New")).unwrap();
    }
}

#[test]
fn a_star_goes_with_its_preset() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    for name in ["Growl", "Other", "Third"] {
        save(&mut rig, slot, name, false).unwrap();
    }
    let ours = presets(&rig)
        .all(WAVE)
        .into_iter()
        .find(|it| !it.is_own())
        .unwrap();
    let starred = |rig: &Rig| {
        let all = presets(rig).all(WAVE).into_iter();
        let mut names: Vec<_> = all.filter(|it| it.is_starred).map(|it| it.name).collect();
        names.sort();
        names
    };
    assert_eq!(starred(&rig), [""; 0]);
    presets(&rig).star(WAVE, "growl", true).unwrap();
    presets(&rig).star(WAVE, &ours.name, true).unwrap();
    presets(&rig).star(WAVE, "Third", true).unwrap();
    presets(&rig).star(WAVE, "Third", false).unwrap();
    let mut wanted = ["Growl".into(), ours.name.clone()];
    wanted.sort();
    assert_eq!(starred(&rig), wanted);
    let refused = presets(&rig).star(WAVE, "Nothing", true).unwrap_err();
    assert_eq!(refused.to_string(), "There is no preset named “Nothing”.");

    // The favorites of plug-ins stay as they are, and lines of a newer Moss, too.
    assert!(!rig.profile.folder().join("plug-in-favorites.txt").exists());
    let list = rig.profile.folder().join("Presets/favorites.txt");
    let text = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, text.replace("end\n", "color = red\nend\n")).unwrap();

    let refused = presets(&rig).rename(WAVE, "Growl", "Other").unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("already a preset named “Other”")
    );
    assert!(presets(&rig).rename(WAVE, &ours.name, "Mine").is_err());
    assert_eq!(
        presets(&rig).rename(WAVE, "Growl", "growl").unwrap(),
        "growl"
    );
    assert_eq!(
        presets(&rig).rename(WAVE, "growl", "Snarl").unwrap(),
        "Snarl"
    );
    assert!(file(&rig, "Snarl").exists() && !file(&rig, "growl").exists());
    let mut wanted = ["Snarl".into(), ours.name.clone()];
    wanted.sort();
    assert_eq!(starred(&rig), wanted);
    assert!(
        std::fs::read_to_string(&list)
            .unwrap()
            .contains("color = red\n")
    );

    // It stays if the Trash refuses it.
    let refused = presets(&rig).delete(WAVE, "Snarl", |_| Err("No Trash.".into()));
    assert_eq!(
        refused.unwrap_err().to_string(),
        "“Snarl” is still where it was. No Trash."
    );
    assert_eq!(starred(&rig), wanted);
    let trash = |path: &Path| std::fs::remove_file(path).map_err(|error| error.to_string());
    presets(&rig).delete(WAVE, "Snarl", trash).unwrap();
    assert_eq!(starred(&rig), [ours.name.as_str()]);
    save(&mut rig, slot, "Snarl", false).unwrap();
    assert_eq!(starred(&rig), [ours.name]);
}

#[test]
fn an_unreadable_file_is_left_alone() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    growl(&mut rig, slot);
    save(&mut rig, slot, "A", false).unwrap();
    save(&mut rig, slot, "C", false).unwrap();
    let whole = std::fs::read(file(&rig, "A")).unwrap();
    let newer = [b"moss preset 2\n", &whole[14..]].concat();
    let torn = whole[..whole.len() - 9].to_vec();
    let damaged = if cfg!(windows) {
        "“B” is damaged. Move it to the Recycle Bin."
    } else {
        "“B” is damaged. Move it to the Trash."
    };
    for (bytes, say) in [
        (
            newer,
            "“B” comes from a newer version of Moss. Update Moss and try again.",
        ),
        (torn, damaged),
        (vec![0xff; 9], damaged),
    ] {
        let path = file(&rig, "B");
        std::fs::write(&path, &bytes).unwrap();
        let all = presets(&rig).all(WAVE);
        let preset = all.iter().find(|it| it.name == "B").unwrap();
        assert_eq!(preset.sound().unwrap_err().to_string(), say);
        let before = rig.project().clone();
        let refused = rig.load_instrument_preset(slot, preset).unwrap_err();
        assert_eq!(refused.to_string(), say);
        assert_eq!(save(&mut rig, slot, "B", true).unwrap_err(), say);
        let refused = presets(&rig).rename(WAVE, "B", "D").unwrap_err();
        assert_eq!(refused.to_string(), say);
        assert_eq!(rig.project(), &before);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // It is no step on the way from one to the next.
        let next = |name, back| next_to(&all, name, back).unwrap().name.as_str();
        assert_eq!([next("A", false), next("C", true)], ["C", "A"]);
        for it in &all {
            assert!(next(&it.name, false) != "B" && next(&it.name, true) != "B");
        }
    }
    // Somebody can have broken the list of stars, and all sounds are there without it.
    let list = rig.profile.folder().join("Presets/favorites.txt");
    std::fs::write(&list, "star").unwrap();
    assert!(names(&rig).contains(&"C".into()));
    let refused = presets(&rig).star(WAVE, "C", true).unwrap_err().to_string();
    assert!(refused.contains("favorites is damaged"), "{refused}");
    assert_eq!(std::fs::read(&list).unwrap(), b"star");
}

/// An agent often reads the knobs of a hundred slots, and few of them have a preset.
#[test]
fn the_presets_of_many_slots_are_read_at_most_once() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    let known = PresetsOfSlots::new(presets(&rig));
    let name = |known: &PresetsOfSlots, rig: &Rig| {
        let preset = known.of(rig.project(), rig.project().slot(slot).unwrap());
        preset.map(|(it, _)| it.name.clone())
    };
    assert_eq!(name(&known, &rig), None);
    // Nothing has been read for a slot without a name, or this one would be missing.
    save(&mut rig, slot, "One", false).unwrap();
    assert_eq!(name(&known, &rig).as_deref(), Some("One"));
    save(&mut rig, slot, "Two", false).unwrap();
    assert_eq!(name(&known, &rig), None, "read again");
    let known = PresetsOfSlots::new(presets(&rig));
    assert_eq!(name(&known, &rig).as_deref(), Some("Two"));
}

#[test]
fn the_list_has_an_order_and_is_searched_by_words() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    for (name, category) in [
        ("Low 10", "Bass"),
        ("low 9", "Bass"),
        ("Air", "FX"),
        ("Zoo", "Bass"),
    ] {
        rig.save_instrument_preset(slot, name, category, None, false)
            .unwrap();
    }
    // A category of a newer Moss is among the others.
    let text = std::fs::read_to_string(file(&rig, "Zoo")).unwrap();
    std::fs::write(file(&rig, "Zoo"), text.replace("Bass", "Animals")).unwrap();
    // These are no presets.
    for name in ["Notes.txt", ".hidden.mosspreset", ".moss-1.tmp"] {
        std::fs::write(file(&rig, "Zoo").with_file_name(name), "moss preset 1").unwrap();
    }
    let all = presets(&rig).all(WAVE);
    let own: Vec<_> = all.iter().filter(|it| it.is_own()).collect();
    let row = |it: &&InstrumentPreset| (it.name.clone(), it.category());
    let wanted = [
        ("low 9", "Bass"),
        ("Low 10", "Bass"),
        ("Air", "FX"),
        ("Zoo", "Other"),
    ];
    assert_eq!(
        own.iter().map(row).collect::<Vec<_>>(),
        wanted.map(|(a, b)| (a.into(), b))
    );
    let place = |it: &InstrumentPreset| CATEGORIES.iter().position(|name| *name == it.category());
    assert!(all.iter().map(place).is_sorted());

    let last = all.len() - 1;
    let next = |name: &str, back| next_to(&all, name, back).unwrap().name.as_str();
    assert_eq!(next(&all[last].name, false), all[0].name);
    assert_eq!(next(&all[0].name, true), all[last].name);
    assert_eq!(next("low 9", false), "Low 10");
    assert_eq!(next("Low 10", true), "low 9");
    // The song has a sound that is not here.
    assert_eq!(
        [next("", false), next("", true)],
        [&all[0].name, &all[last].name].map(String::as_str)
    );
    assert!(next_to(&[], "low 9", false).is_none());

    let found = |words: &str| {
        let in_chinese = |it: &InstrumentPreset| {
            if it.category() == "Bass" {
                "贝斯"
            } else {
                ""
            }
        };
        let found = own.iter().filter(|it| it.is_found(words, in_chinese(it)));
        found.map(|it| it.name.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(found(" "), ["low 9", "Low 10", "Air", "Zoo"]);
    assert_eq!(found("LOW bas"), ["low 9", "Low 10"]);
    assert_eq!(found("贝斯 10"), ["Low 10"]);
    assert_eq!(found("low fx"), [""; 0]);
}

/// A disk can be away, or a file can belong to somebody else.
#[test]
fn a_file_that_cannot_be_opened_is_listed_and_left_alone() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    save(&mut rig, slot, "Other", false).unwrap();
    std::fs::create_dir(file(&rig, "Folder")).unwrap();
    let mut closed = vec!["Folder"];
    if links::symlink(Path::new("absent"), &file(&rig, "Away")) {
        closed.push("Away");
    }
    for name in closed {
        let say = format!("Moss couldn’t read “{name}”. Check the permissions of its file.");
        let all = presets(&rig).all(WAVE);
        let preset = all.iter().find(|it| it.name == name).unwrap();
        assert_eq!(preset.sound().unwrap_err().to_string(), say);
        let refused = rig.load_instrument_preset(slot, preset).unwrap_err();
        assert_eq!(refused.to_string(), say);
        for replace in [false, true] {
            assert_eq!(save(&mut rig, slot, name, replace).unwrap_err(), say);
        }
        assert!(presets(&rig).rename(WAVE, "Other", name).is_err());
        let kind = file(&rig, name).symlink_metadata().unwrap().file_type();
        assert!(!kind.is_file());
    }
    assert!(file(&rig, "Other").is_file());
}

/// As on a full disk.
#[test]
fn a_preset_whose_star_cannot_move_keeps_its_name() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = lead(&mut rig);
    save(&mut rig, slot, "Growl", false).unwrap();
    presets(&rig).star(WAVE, "Growl", true).unwrap();
    // The list is written into this file first.
    let new = rig.profile.folder().join("Presets/favorites.new");
    std::fs::create_dir(&new).unwrap();
    let refused = presets(&rig).rename(WAVE, "Growl", "Snarl").unwrap_err();
    assert!(refused.to_string().contains("save the favorites"));
    assert!(presets(&rig).named(WAVE, "Growl").unwrap().is_starred);
    assert!(presets(&rig).named(WAVE, "Snarl").is_err());

    std::fs::remove_dir(&new).unwrap();
    presets(&rig).rename(WAVE, "Growl", "Snarl").unwrap();
    assert!(presets(&rig).named(WAVE, "Snarl").unwrap().is_starred);
    let list = rig.profile.folder().join("Presets/favorites.txt");
    assert!(!std::fs::read_to_string(list).unwrap().contains("Growl"));
}

/// Everybody has all of one sound and nothing of the other, also what the macros are called.
#[test]
fn two_people_load_two_presets() {
    let (mut a, mut b) = together();
    let (track, slot) = lead(&mut a);
    growl(&mut a, slot);
    let ours = presets(&a)
        .all(WAVE)
        .into_iter()
        .find(|it| !it.is_own())
        .unwrap();
    save(&mut a, slot, "Growl", false).unwrap();
    std::fs::copy(file(&a, "Growl"), file(&b, "Growl")).unwrap();
    // Neither has what is there now.
    a.edit(|e| {
        let knobs = [4304, 4999].map(|id| (id, Some(50.0)));
        e.turn_knobs(slot, &knobs)?;
        e.name_macro(slot, 2, "Old")
    })
    .unwrap();
    agree(&mut a, &mut b);
    load(&mut a, slot, "Growl");
    load(&mut b, slot, &ours.name);
    let own = [sound_of(&a, slot), sound_of(&b, slot)];
    assert_ne!(own[0], own[1]);
    agree(&mut a, &mut b);

    assert!(own.contains(&sound_of(&b, slot)));
    for rig in [&mut a, &mut b] {
        until_all_play(rig, track);
    }
}

//! The Wave Synth in a song. It has a file of its own because its switch is for the whole
//! process, and all other tests see Moss without it.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::time::Duration;

use freezing::*;
use moss_project_model::{
    Automated, Bend, BuiltIn, ClipTarget, Device, EditError, Editor, NewNote, Person, PersonId,
    SlotId, TICKS_PER_QUARTER, TrackId, TrackKind, UndoScope,
};
use moss_project_session::wave_synth::{self, LfoPoint, Modulation, Part, SOURCES, TARGETS, pair};
use moss_project_session::{
    AutomationMode, BounceRange, Format, FreezeState, Instrument, RegionSound, SharingStatus,
    SlotStatus, built_in_parameters, modulations, offer_wave_synth,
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

#[test]
fn an_unknown_id_is_told() {
    assert_told("a knob", |e, slot| e.turn_knobs(slot, &[(4999, Some(1.0))]));
    // Source 30 of 32.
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
    a.play_for(Duration::from_millis(100));
    assert_eq!(peak(&a.play_for(Duration::from_millis(500))), 0.0);

    b.edit(|e| e.turn_knobs(slot, &[(TABLE, None)])).unwrap();
    agree(&mut a, &mut b);
    until_all_play(&mut a, track);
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
        let bar = |sound: &[f32], n| sound[n * BAR_SAMPLES..][..BAR_SAMPLES].to_vec();
        // The square glides from one to the other.
        let middle = BAR_SAMPLES / 10..BAR_SAMPLES * 9 / 10;
        let [up, down] = [0, 1].map(|n| peak(&bar(&a, n)[middle.clone()]));
        assert!(up > 0.01 && down < 1e-3, "{steers}: {up} {down}");
        // What steers begins with the file, so it lacks the end of a note before.
        let from = if steers { middle.start } else { 0 };
        for n in 0..3 {
            let most = difference(&bar(&a, n)[from..], &bar(&b, n)[from..]);
            // The files have 24 bits.
            assert!(most < 1e-5, "bar {n}, {steers}: {most}");
        }
    }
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

// A table that is not there sounds like the one before it. These two use tables that no other
// test here has, because they stay once they are built.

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

//! Compressor, Gate, Limiter and Gain in a song: their presets, what a window sees of them, and
//! Match Loudness.

mod support;

use std::time::Duration;

use moss_effects::Slice;
use moss_project_model::{
    Automated, ChangeId, NewNote, SlotId, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind,
    UndoScope,
};
use moss_project_session::{
    AutomationMode, Effect, FactoryDevice, Instrument, MatchLoudness, Session, SessionError,
};
use support::{Rig, TICK, peak};

const BAR: Ticks = 4 * BEAT;

const THRESHOLD: u16 = 0;
const RATIO: u16 = 1;
const MAKEUP: u16 = 6;
const AUTO_GAIN: u16 = 7;
const MIX: u16 = 8;
const LISTEN: u16 = 23;
const DELTA: u16 = 28;

/// A chord that sounds for 16 bars, 32 seconds.
fn organ(rig: &mut Rig) -> TrackId {
    let note = |key| NewNote {
        start: 0,
        length: 16 * BAR,
        key,
        velocity: 100,
        hold: Default::default(),
    };
    let track = rig.edit(|e| {
        let track = e.add_track(TrackKind::Instrument, "Organ", None)?;
        let clip = e.add_midi_clip(track, 0, 16 * BAR, "Chord")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[57, 60, 64].map(note))?;
        Ok(track)
    });
    let track = track.unwrap();
    rig.insert_instrument(track, Instrument::Synth).unwrap();
    track
}

#[test]
fn a_preset_of_a_compressor_is_one_step_and_leaves_its_side_chain_and_curves() {
    let mut rig = Rig::new("Anna");
    let [voice, kick] = ["Voice", "Kick"].map(|name| {
        rig.edit(|e| e.add_track(TrackKind::Audio, name, None))
            .unwrap()
    });
    let slot = rig.insert_effect(voice, Effect::Compressor, None).unwrap();
    let mix = Automated::Knob(slot, MIX);
    rig.edit(|e| {
        e.set_side_chain(&[slot], Some(kick))?;
        e.turn_knobs(slot, &[(THRESHOLD, Some(-50.)), (AUTO_GAIN, Some(1.))])?;
        e.add_points(mix, &[(0, 0.5)])
    })
    .unwrap();
    let before = rig.project().slot(slot).unwrap().knobs.clone();
    let presets = Effect::Compressor.presets();
    for index in 0..presets.len() {
        rig.load_preset(slot, index).unwrap();
        for (id, value) in Effect::Compressor.preset(index).unwrap() {
            let stands = Session::knob_in(rig.project(), slot, id, None);
            assert_eq!(stands, Some(value), "{index}: {id}");
        }
        let there = rig.project().slot(slot).unwrap();
        assert_eq!(there.side_chain, Some(kick));
        assert_eq!(rig.project().points(mix).len(), 1);
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Load Preset");
        assert_eq!(rig.project().slot(slot).unwrap().knobs, before);
    }
    assert!(rig.load_preset(slot, presets.len()).is_err());
}

/// The curve of a Compressor over time, the loudness behind a Limiter and both sides behind a
/// Gain, while the song plays.
#[test]
fn a_window_sees_what_a_compressor_a_limiter_and_a_gain_do() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let [compressor, limiter, gain] = [Effect::Compressor, Effect::Limiter, Effect::Gain]
        .map(|effect| rig.insert_effect(track, effect, None).unwrap());
    rig.turn_knobs(compressor, &[(THRESHOLD, Some(-50.)), (RATIO, Some(4.))])
        .unwrap();
    let invert_right = 5;
    rig.turn_knobs(gain, &[(invert_right, Some(1.))]).unwrap();
    rig.tick();

    rig.play_from(0);
    let (mut left, mut right) = (vec![0.; 512], vec![0.; 512]);
    rig.effect_output_pair(gain, &mut left, &mut right);
    rig.play_for(Duration::from_millis(500));
    let mut slices = vec![Slice::default(); 1024];
    let seen = rig.effect_history(compressor, 0, &mut slices);
    // 256 frames each, and it counts from the first block that the engine has asked for.
    assert!((90..=110).contains(&seen), "{seen}");
    let last = slices[seen as usize - 1];
    let now = rig.effect_meters(compressor).unwrap();
    assert!(last.reduction > 6., "{last:?}");
    assert!(
        (last.reduction - now.reduction).abs() < 3.,
        "{last:?} {now:?}"
    );
    let over = 20. * f64::from(last.level).log10() + 50.;
    assert!(
        (f64::from(last.reduction) - 0.75 * over).abs() < 3.,
        "{last:?}"
    );
    // The next question brings only what is new.
    rig.play_for(Duration::from_millis(100));
    let next = rig.effect_history(compressor, seen, &mut slices) - seen;
    assert!((17..=21).contains(&next), "{next}");

    assert_eq!(rig.effect_output_pair(gain, &mut left, &mut right), 512);
    assert!(peak(&left) > 0.001);
    assert!(left.iter().zip(&right).all(|(l, r)| (l + r).abs() < 1e-6));
    assert_eq!(rig.effect_output_pair(limiter, &mut left, &mut right), 0);

    rig.play_for(Duration::from_secs(3));
    let loudness = rig.effect_loudness(limiter).unwrap();
    assert!((-60. ..-6.).contains(&loudness.integrated), "{loudness:?}");
    assert!((loudness.short_term - loudness.integrated).abs() < 3.);
    assert!(loudness.true_peak > 0.001);
    assert!(rig.effect_loudness(gain).is_none());
    // Without a song there is nothing to count.
    rig.stop();
    rig.play_for(Duration::from_secs(4));
    rig.restart_effect_loudness(limiter);
    rig.play_for(Duration::from_secs(1));
    let quiet = rig.effect_loudness(limiter).unwrap();
    assert_eq!(quiet.integrated, f64::NEG_INFINITY);
    assert!(quiet.true_peak < 0.001 * loudness.true_peak, "{quiet:?}");
}

#[test]
fn another_alternative_measures_its_own_loudness() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let limiter = rig.insert_effect(track, Effect::Limiter, None).unwrap();
    rig.new_alternative("Slow").unwrap();
    rig.play_from(0);
    rig.play_for(Duration::from_secs(2));
    rig.stop();
    let integrated = |rig: &Rig| rig.effect_loudness(limiter).unwrap().integrated;
    assert!(integrated(&rig) > -60.);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(integrated(&rig), f64::NEG_INFINITY);
}

/// Lets the song play until the Compressor has heard enough.
fn matched(rig: &mut Rig, mut matching: MatchLoudness) -> Result<f64, SessionError> {
    for _ in 0..600 {
        if let Some(result) = matching.poll(rig) {
            return result;
        }
        rig.play_for(TICK);
    }
    panic!("it listens for ever")
}

#[test]
fn match_loudness_counts_only_what_played_across_a_seek() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.play_from(0);
    rig.play_for(Duration::from_millis(100));
    let mut matching = MatchLoudness::start(&rig, slot, None).unwrap();
    rig.play_for(Duration::from_millis(600));
    assert!(matching.poll(&mut rig).is_none());
    let heard = matching.progress();

    let to = 20 * BEAT + rig.playhead() as Ticks;
    rig.seek(to);
    assert!(matching.poll(&mut rig).is_none());
    assert_eq!(matching.progress(), heard);
    rig.play_for(Duration::from_millis(4300));
    assert!(matching.poll(&mut rig).is_none());
    rig.play_for(Duration::from_millis(200));
    assert!(matching.poll(&mut rig).unwrap().is_ok());
}

#[test]
fn match_loudness_makes_a_track_as_loud_as_without_its_compressor() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    // Under a steady chord the gain stands still, and then each Mix has the same answer.
    let hits = (0..64).flat_map(|beat| {
        [69, 72, 76, 81].map(|key| NewNote {
            start: beat * BEAT,
            length: BEAT / 2,
            key,
            velocity: 127,
            hold: Default::default(),
        })
    });
    let hits: Vec<_> = hits.collect();
    rig.edit(|e| {
        let clip = e.project().clips_on(track).next();
        let source = clip.unwrap().source;
        e.add_notes(source, &hits)
    })
    .unwrap();
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let refused = |rig: &Rig, slot| {
        let error = MatchLoudness::start(rig, slot, None).err().unwrap();
        error.to_string()
    };
    assert_eq!(refused(&rig, slot), "Play the part first.");
    let limiter = rig.insert_effect(track, Effect::Limiter, None).unwrap();
    assert_eq!(refused(&rig, limiter), "Choose a Compressor.");
    // It would take away from the hits what Makeup Gain gives them.
    rig.remove_plugin(limiter).unwrap();

    let level = |rig: &mut Rig| {
        rig.play_from(BAR);
        rig.play_for(Duration::from_secs(1));
        let sound = rig.play_for(Duration::from_secs(4));
        let power: f64 = sound.iter().map(|x| f64::from(x * x)).sum();
        10. * (power / sound.len() as f64).log10()
    };
    rig.tick();
    rig.bypass_plugin(slot, true).unwrap();
    let without = level(&mut rig);
    rig.bypass_plugin(slot, false).unwrap();

    for mix in [100., 50.] {
        let knobs = [
            (THRESHOLD, Some(-30.)),
            (RATIO, Some(4.)),
            (AUTO_GAIN, Some(1.)),
            (MIX, Some(mix)),
        ];
        rig.turn_knobs(slot, &knobs).unwrap();
        rig.play_from(BAR);
        rig.play_for(Duration::from_secs(1));
        let matching = MatchLoudness::start(&rig, slot, None).unwrap();
        let makeup = matched(&mut rig, matching).unwrap();
        assert!(makeup > 3., "{makeup}");
        assert_eq!(rig.knob(slot, MAKEUP), Some(makeup));
        assert_eq!(rig.knob(slot, AUTO_GAIN), Some(0.));
        let with = level(&mut rig);
        assert!((with - without).abs() < 0.3, "Mix {mix}: {with} {without}");
    }
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Match Loudness");
    assert_eq!(rig.knob(slot, AUTO_GAIN), Some(1.));

    // Where nothing sounds, or where the knob is too short, nothing changes.
    let most = [(THRESHOLD, Some(-60.)), (RATIO, Some(30.)), (MIX, None)];
    rig.turn_knobs(slot, &most).unwrap();
    let before = rig.project().clone();
    for (bar, why) in [(1, "ends at 24 dB"), (20, "has heard nothing")] {
        rig.play_from(bar * BAR);
        rig.play_for(Duration::from_secs(4));
        let matching = MatchLoudness::start(&rig, slot, None).unwrap();
        let error = matched(&mut rig, matching).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
    assert_eq!(rig.project(), &before);
    // Neither can a single number follow a curve, nor a Compressor that is not in the sound.
    rig.bypass_plugin(slot, true).unwrap();
    assert_eq!(refused(&rig, slot), "Turn the Compressor on first.");
    rig.bypass_plugin(slot, false).unwrap();
    rig.turn_knobs(slot, &[(MIX, Some(0.))]).unwrap();
    assert!(refused(&rig, slot).starts_with("Raise Mix first."));
    rig.undo(UndoScope::Edits).unwrap();
    let of = Automated::Knob(slot, MAKEUP);
    rig.edit(|e| e.add_points(of, &[(0, 0.5)])).unwrap();
    assert!(refused(&rig, slot).starts_with("A curve moves"));
}

/// It has heard four of its five seconds.
fn half_matched(rig: &mut Rig, slot: SlotId) -> MatchLoudness {
    rig.play_from(BAR);
    rig.play_for(Duration::from_secs(1));
    let mut matching = MatchLoudness::start(rig, slot, None).unwrap();
    for _ in 0..400 {
        assert!(matching.poll(rig).is_none());
        rig.play_for(TICK);
    }
    matching
}

/// Else the number would be right neither for the knobs of before nor for those of now.
#[test]
fn match_loudness_refuses_if_the_compressor_is_turned_meanwhile() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.turn_knobs(slot, &[(THRESHOLD, Some(-20.))]).unwrap();
    // These knobs come behind what it hears.
    let matching = half_matched(&mut rig, slot);
    let behind = [MAKEUP, MIX, LISTEN, DELTA].into_iter();
    let behind: Vec<_> = behind.zip([9., 50., 1., 1.].map(Some)).collect();
    rig.turn_knobs(slot, &behind).unwrap();
    assert!(matched(&mut rig, matching).is_ok());

    let presets = Effect::Compressor.presets();
    let crushed = presets.iter().position(|it| it.name == "Parallel Drums");
    let changes: [&dyn Fn(&mut Rig); 2] = [
        &|rig| rig.turn_knobs(slot, &[(THRESHOLD, Some(-50.))]).unwrap(),
        &|rig| rig.load_preset(slot, crushed.unwrap()).unwrap(),
    ];
    for change in changes {
        let matching = half_matched(&mut rig, slot);
        change(&mut rig);
        let before = rig.project().clone();
        let error = matched(&mut rig, matching).unwrap_err().to_string();
        assert!(error.contains("changed the Compressor"), "{error}");
        assert_eq!(rig.project(), &before);
    }
}

/// What a hand holds is not in the song yet: it can go on, or give the old number back.
#[test]
fn match_loudness_waits_for_a_hand_to_let_go() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.turn_knobs(slot, &[(THRESHOLD, Some(-40.))]).unwrap();
    let matching = half_matched(&mut rig, slot);
    rig.turn_knobs(slot, &[(MIX, Some(50.))]).unwrap();
    let at_half = matched(&mut rig, matching).unwrap();

    rig.turn_knobs(slot, &[(MIX, Some(100.))]).unwrap();
    let mut matching = half_matched(&mut rig, slot);
    rig.turn_by_hand(slot, &[(MIX, 50.)], false).unwrap();
    for _ in 0..200 {
        assert!(matching.poll(&mut rig).is_none(), "Mix is still in a hand");
        rig.play_for(TICK);
    }
    rig.turn_by_hand(slot, &[(MIX, 50.)], true).unwrap();
    let makeup = matched(&mut rig, matching).unwrap();
    assert!((makeup - at_half).abs() < 0.5, "{makeup}, not {at_half}");

    // In Latch it goes on as the hand has left it, and becomes a curve when the song stops.
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    let matching = half_matched(&mut rig, slot);
    for finished in [false, true] {
        rig.turn_by_hand(slot, &[(MIX, 100.)], finished).unwrap();
    }
    let error = matched(&mut rig, matching).unwrap_err().to_string();
    assert!(error.contains("A curve moves"), "{error}");
}

#[test]
fn match_loudness_refuses_if_the_compressor_is_automated_bypassed_or_moved() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let other = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Other", None))
        .unwrap();
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let changes: [&dyn Fn(&mut Rig); 3] = [
        &|rig| {
            rig.edit(|e| e.add_points(Automated::Knob(slot, THRESHOLD), &[(0, 0.5)]))
                .unwrap();
        },
        &|rig| rig.bypass_plugin(slot, true).unwrap(),
        &|rig| rig.move_plugin(slot, other, 0).unwrap(),
    ];
    for change in changes {
        let mut matching = half_matched(&mut rig, slot);
        change(&mut rig);
        let before = rig.project().clone();
        let error = matching.poll(&mut rig).unwrap().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Somebody changed the Compressor while it listened. Match the loudness again."
        );
        assert_eq!(rig.project(), &before);
        rig.undo(UndoScope::Everything).unwrap();
    }
}

/// A preset that somebody tries and a knob in a hand are heard, but the song does not have them.
#[test]
fn match_loudness_refuses_what_only_this_computer_hears() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let preset = &FactoryDevice::Fx(Effect::Compressor).presets()[1];
    let changes: [&dyn Fn(&mut Rig); 2] =
        [&|rig| rig.try_preset(slot, Some(preset)).unwrap(), &|rig| {
            rig.turn_by_hand(slot, &[(THRESHOLD, -50.)], false).unwrap();
        }];
    let before = rig.project().clone();
    for change in changes {
        let mut matching = half_matched(&mut rig, slot);
        change(&mut rig);
        let error = matching.poll(&mut rig).unwrap().unwrap_err();
        assert!(error.to_string().contains("changed the Compressor"));
        rig.try_preset(slot, None).unwrap();
        rig.drop_hold(slot, &[THRESHOLD]);
        assert_eq!(rig.project(), &before);
    }
    // It would set the number of the tried one in the song.
    rig.try_preset(slot, Some(preset)).unwrap();
    let error = MatchLoudness::start(&rig, slot, None).err().unwrap();
    assert_eq!(error.to_string(), "Finish choosing the preset first.");
}

#[test]
fn match_loudness_ends_when_another_alternative_opens() {
    for in_both in [true, false] {
        let mut rig = Rig::new("Anna");
        let track = organ(&mut rig);
        if !in_both {
            rig.new_alternative("Other").unwrap();
        }
        let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
        if in_both {
            rig.new_alternative("Other").unwrap();
        }
        let mut matching = half_matched(&mut rig, slot);
        rig.open_alternative(ChangeId::MAIN).unwrap();
        assert_eq!(rig.project().slot(slot).is_some(), in_both);
        let before = rig.project().clone();
        let error = matching.poll(&mut rig).unwrap().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Another alternative was opened while the Compressor listened. Match the loudness again."
        );
        assert_eq!(rig.project(), &before);
    }
}

/// The one that comes back has heard nothing yet.
#[test]
fn match_loudness_goes_on_with_a_compressor_that_was_removed_for_a_moment() {
    let mut rig = Rig::new("Anna");
    let track = organ(&mut rig);
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    rig.turn_knobs(slot, &[(THRESHOLD, Some(-40.))]).unwrap();
    let matching = half_matched(&mut rig, slot);
    rig.remove_plugin(slot).unwrap();
    rig.play_for(Duration::from_millis(50));
    rig.undo(UndoScope::Everything).unwrap();
    let makeup = matched(&mut rig, matching).unwrap();
    assert!(makeup > 1., "{makeup}");
}

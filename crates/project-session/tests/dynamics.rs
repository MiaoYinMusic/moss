//! Compressor, Gate, Limiter and Gain in a song: their presets, and what a window sees of them.

mod support;

use std::time::Duration;

use moss_effects::Slice;
use moss_project_model::{
    Automated, NewNote, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{Effect, Instrument};
use support::{Rig, peak};

const BAR: Ticks = 4 * BEAT;

const THRESHOLD: u16 = 0;
const RATIO: u16 = 1;
const AUTO_GAIN: u16 = 7;
const MIX: u16 = 8;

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
        let there = rig.project().slot(slot).unwrap();
        let wanted = Effect::Compressor.preset(index).unwrap();
        assert!(there.knobs.clone().into_iter().eq(wanted));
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

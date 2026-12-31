//! The model says when an EQ listens to its side chain, and the EQ itself has to agree.

use std::time::Instant;

use moss_audio_engine::{MAX_BLOCK, Transport};
use moss_effects::Effect;
use moss_project_model::demo::SplitMix64;

use super::*;

/// A tenth of a second of noise, while the side chain has a tone with this level.
fn play(knobs: &[(u16, f64)], level: f32) -> Vec<f32> {
    let (mut eq, _) = moss_effects::create(Effect::Eq, 48_000., knobs);
    let mut noise = SplitMix64(5);
    let mut played = Vec::new();
    while played.len() < 4800 {
        let at = |i: usize| (played.len() + i) as f32;
        let key: Vec<_> = (0..MAX_BLOCK)
            .map(|i| level * (0.3 * at(i)).sin())
            .collect();
        let mut sound: Vec<_> = key
            .iter()
            .map(|_| noise.next() as i64 as f32 / 2e19)
            .collect();
        let mut right = sound.clone();
        let transport = Transport {
            playing: true,
            bpm: 120.,
            position_beats: 0.,
            time_signature: (4, 4),
            bar_start_beats: 0.,
            bar: 0,
            position_samples: played.len() as i64,
            continuous_samples: played.len() as i64,
            loop_beats: None,
        };
        eq.side_chain(&key, &key);
        eq.process(&transport, &[], Instant::now(), &mut sound, &mut right);
        played.extend(sound);
    }
    played
}

#[test]
fn an_eq_hears_its_side_chain_exactly_if_the_model_says_so() {
    let mut e = editor();
    let [bass, kick] = [(); 2].map(|()| e.add_track(TrackKind::Audio, "", None).unwrap());
    let mut dice = SplitMix64(17);
    let mut heard = [0; 2];
    for _ in 0..300 {
        let mut roll = |sides: u64| dice.below(sides);
        let mut knobs = Vec::new();
        for _ in 0..1 + roll(3) {
            let base = 100 * (1 + roll(8) as u16);
            // Every other number stays as it is in a new EQ.
            let on = (base, roll(2) as f64);
            let kind = (base + 5, roll(7) as f64);
            let range = (base + 8, [0., -12., 12.][roll(3) as usize]);
            knobs.extend([on, kind, range].into_iter().filter(|_| roll(2) == 0));
            // The tone alone moves it.
            knobs.extend([(base + 1, 2000.), (base + 9, -40.)]);
        }
        // Amount scales each Range.
        knobs.extend((roll(8) == 0).then_some((2, 0.)));
        let eq = crate::effects::device_of(Effect::Eq);
        let slot = e.add_slot(bass, eq, None, None).unwrap();
        e.set_side_chain(&[slot], Some(kick)).unwrap();
        let stored: Vec<_> = knobs.iter().map(|knob| (knob.0, Some(knob.1))).collect();
        e.turn_knobs(slot, &stored).unwrap();
        let project = e.project();
        let listens = project
            .heard_side_chain(project.slot(slot).unwrap())
            .is_some();
        assert_eq!(play(&knobs, 0.) != play(&knobs, 0.5), listens, "{knobs:?}");
        heard[usize::from(listens)] += 1;
        e.remove_slot(slot).unwrap();
    }
    assert!(heard.iter().all(|count| *count > 50), "{heard:?}");
}

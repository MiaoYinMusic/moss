//! Check effect chains and held notes.

use super::*;
use crate::{
    ControlKind, Performance, PlayControl, PlayNote, TICKS_PER_QUARTER as Q, TimeSignature,
};
use MidiEffect::*;

fn stage(effect: MidiEffect, values: &[(u16, i32)]) -> Stage {
    Stage {
        effect,
        knobs: values.iter().map(|&(id, v)| (id, v.into())).collect(),
        curves: BTreeMap::new(),
    }
}
fn chain(stages: Vec<Stage>) -> MidiChain {
    MidiChain {
        stages,
        bars: Bars::default(),
    }
}
fn note(start: Ticks, end: Ticks, key: u8, velocity: u8) -> PlayNote {
    PlayNote {
        hold: Default::default(),
        start,
        end,
        key,
        velocity,
    }
}
fn music(notes: Vec<PlayNote>) -> Performance {
    Performance {
        notes,
        ..Default::default()
    }
}
fn play(stages: Vec<Stage>) -> Vec<PlayNote> {
    chain(stages)
        .score(&music(vec![note(0, Q, 60, 100)]), [4 * Q])
        .notes()
}

#[test]
fn pitches_velocity_and_repeats_are_exact() {
    assert_eq!(
        play(vec![stage(Chord, &[])]),
        [
            note(0, Q, 60, 100),
            note(0, Q, 64, 100),
            note(0, Q, 67, 100)
        ]
    );
    assert_eq!(
        play(vec![stage(Transposer, &[(3020, 1), (3021, 1)])]),
        [note(0, Q, 62, 100)]
    );
    assert_eq!(
        play(vec![stage(Velocity, &[(3030, 150), (3033, 113)])]),
        [note(0, Q, 60, 113)]
    );
    assert_eq!(
        play(vec![stage(NoteRepeater, &[(3040, 2), (3043, 1)])]),
        [
            note(0, Q, 60, 100),
            note(Q / 2, Q + Q / 2, 61, 85),
            note(Q, 2 * Q, 62, 70)
        ]
    );
    assert_eq!(
        play(vec![stage(Randomizer, &[(3050, 3), (3052, 10)])]),
        [note(112, Q + 112, 58, 110)]
    );
    assert_eq!(
        play(vec![stage(NoteRepeater, &[(3040, 2)])]),
        [
            note(0, Q / 2, 60, 100),
            note(Q / 2, Q, 60, 85),
            note(Q, 2 * Q, 60, 70)
        ]
    );
    let mut c = chain(vec![stage(Transposer, &[(3020, 12)])]);
    let mut m = music(vec![note(0, Q, 116, 127)]);
    c.clone().process(&mut m, [Q]);
    assert!(m.notes.is_empty());
    c.stages[0].curves.insert(
        3020,
        Curve::new(crate::Motion::Straight, [(0, 0.), (Q, 1.)]).unwrap(),
    );
    let mut m = music(vec![note(0, Q, 60, 1), note(Q, 2 * Q, 60, 127)]);
    c.process(&mut m, [2 * Q]);
    assert_eq!(m.notes, [note(0, Q, 36, 1), note(Q, 2 * Q, 84, 127)]);
}

#[test]
fn chord_then_arp_obeys_pedal_bar_lines_and_order() {
    let mut c = chain(vec![stage(Chord, &[]), stage(Arpeggiator, &[(3003, 50)])]);
    let mut m = music(vec![note(0, 100, 60, 100)]);
    m.controls = [(0, 1.), (Q, 0.)]
        .map(|(tick, amount)| PlayControl {
            hold: Default::default(),
            tick,
            amount,
            kind: ControlKind::Controller(64),
        })
        .to_vec();
    c.bars.set(3 * Q / 4, TimeSignature::new(7, 8));
    c.process(&mut m, [2 * Q]);
    assert_eq!(
        m.notes,
        [
            note(0, Q / 8, 60, 100),
            note(Q / 4, 3 * Q / 8, 64, 100),
            note(Q / 2, 5 * Q / 8, 67, 100),
            note(3 * Q / 4, 7 * Q / 8, 60, 100)
        ]
    );
    let latch = play(vec![stage(Arpeggiator, &[(3005, 1), (3004, 60)])]);
    assert_eq!(latch.len(), 16);
    assert_eq!(latch[1].start, 4608);
    assert_eq!(latch[2].start, 7680);
}

#[test]
fn every_block_size_and_seek_reconstructs_the_same_notes() {
    let fx = chain(vec![
        stage(Chord, &[]),
        stage(Arpeggiator, &[(3000, 3)]),
        stage(Randomizer, &[(3052, 30)]),
        stage(NoteRepeater, &[(3040, 1), (3043, 12)]),
    ]);
    let score = fx.score(&music(vec![note(0, 8 * Q, 60, 100)]), [8 * Q]);
    let notes = score.notes();
    let expected = |from| {
        let mut events = Vec::new();
        for n in &notes {
            if n.end > from {
                events.extend([(n.start.max(from), n.key, n.velocity), (n.end, n.key, 0)]);
            }
        }
        events.sort_unstable();
        events
    };
    let mut player = MidiPlayer::default();
    for size in 1..=512 {
        let from = if size < 20 {
            notes[size as usize].end
        } else {
            (size * 191) % (8 * Q)
        };
        let mut out = Vec::new();
        player.seek(&score, from);
        let mut at = from;
        while at <= 8 * Q {
            at += size;
            player.run(&score, at, true, &[], |t, k, v| out.push((t, k, v)));
        }
        out.sort_unstable();
        assert_eq!(out, expected(from), "size {size}");
    }
}

#[test]
fn keyboard_and_regions_form_one_chord() {
    let fx = chain(vec![stage(Arpeggiator, &[])]);
    let region = fx.clone().score(&music(vec![note(0, Q, 60, 100)]), [Q]);
    let joined = fx.score(&music(vec![note(0, Q, 60, 100), note(0, Q, 65, 110)]), [Q]);
    let mut player = MidiPlayer::default();
    let mut strikes = Vec::new();
    let live = [
        (
            0,
            MidiInput::Key {
                key: 65,
                velocity: 110,
            },
        ),
        (
            Q,
            MidiInput::Key {
                key: 65,
                velocity: 0,
            },
        ),
    ];
    player.run(&region, Q + 1, true, &live, |t, k, v| {
        if v > 0 {
            strikes.push((t, k, v))
        }
    });
    assert_eq!(
        strikes,
        joined
            .notes()
            .iter()
            .map(|n| (n.start, n.key, n.velocity))
            .collect::<Vec<_>>()
    );
    assert_eq!(strikes[1], (Q / 4, 65, 110));
}

#[test]
fn stress_releases_retriggers_delayed_notes_and_simultaneous_pad_taps() {
    let score = chain(vec![
        stage(Chord, &[]),
        stage(Randomizer, &[(3052, 14)]),
        stage(NoteRepeater, &[(3040, 3), (3041, 11)]),
    ])
    .score(&Performance::default(), []);
    let mut player = MidiPlayer::default();
    let mut held = 0u128;
    let mut seed = 7u64;
    for i in 0..20000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let key = (seed >> 57) as u8;
        let at = i * 47;
        let live = [
            (at, MidiInput::Key { key, velocity: 80 }),
            (at, MidiInput::Key { key, velocity: 0 }),
        ];
        let events = match (seed >> 32) % 3 {
            0 => &live[..1],
            1 => &live[1..],
            _ => &live,
        };
        player.run(&score, at + 1, false, events, |_, k, v| {
            let bit = 1u128 << k;
            assert_eq!(held & bit != 0, v == 0);
            held ^= bit;
        });
    }
    let off: Vec<_> = (0..128)
        .map(|key| (1_000_000, MidiInput::Key { key, velocity: 0 }))
        .collect();
    player.run(&score, 1_100_000, false, &off, |_, k, v| {
        let bit = 1u128 << k;
        assert_eq!(held & bit != 0, v == 0);
        held ^= bit;
    });
    assert_eq!(held, 0);
}

#[test]
fn a_song_chord_at_the_cycle_start_joins_the_latched_keyboard() {
    let score =
        chain(vec![stage(Arpeggiator, &[(3005, 1)])]).score(&music(vec![note(0, Q, 40, 100)]), [Q]);
    let mut player = MidiPlayer::default();
    let live = [
        (
            1,
            MidiInput::Key {
                key: 72,
                velocity: 90,
            },
        ),
        (
            1000,
            MidiInput::Key {
                key: 72,
                velocity: 0,
            },
        ),
    ];
    player.run(&score, Q, true, &live, |_, _, _| {});
    player.position(&score, 0, true, Some(Q), 0);
    let mut strikes = Vec::new();
    player.run(&score, Q, true, &[], |_, key, velocity| {
        if velocity != 0 {
            strikes.push(key);
        }
    });
    assert_eq!(strikes, [40, 72, 40, 72]);
}

#[test]
fn only_the_remaining_owner_of_a_shared_key_can_carry_it_over_a_jump() {
    let score = chain(vec![stage(Chord, &[])]).score(&music(vec![note(0, Q, 60, 100)]), [Q]);
    for released in [true, false] {
        let mut player = MidiPlayer::default();
        let live = [
            (
                1,
                MidiInput::Key {
                    key: 60,
                    velocity: 90,
                },
            ),
            (
                1000,
                MidiInput::Key {
                    key: 60,
                    velocity: 0,
                },
            ),
        ];
        player.run(
            &score,
            Q / 2,
            true,
            &live[..if released { 2 } else { 1 }],
            |_, _, _| {},
        );
        let held = player.live_output(&score);
        player.position(&score, 2 * Q, true, Some(Q / 2), held);
        player.run(&score, 3 * Q, true, &[], |_, _, _| {});
        let expected = if released {
            0
        } else {
            (1 << 60) | (1 << 64) | (1 << 67)
        };
        assert_eq!(player.live_output(&score), expected);
    }
}

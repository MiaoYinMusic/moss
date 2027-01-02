//! Check effect chains and held notes.

use super::*;
use crate::{
    Bpm, ControlKind, Performance, PlayControl, PlayNote, TICKS_PER_QUARTER as Q, TempoMap,
    TimeSignature,
};
use MidiEffect::*;

fn stage(effect: MidiEffect, values: &[(u16, i32)]) -> Stage {
    let knobs = values.iter().map(|&(id, v)| (id, v.into())).collect();
    Stage::new(effect, knobs, Vec::new(), 0)
}
fn chain(stages: Vec<Stage>) -> MidiChain {
    MidiChain {
        stages,
        bars: Bars::default(),
        keys: Keys::default(),
        tempo: TempoMap::default(),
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
fn writing_neutral_values_keeps_the_chain_and_changing_a_per_key_pitch_changes_it() {
    let neutral = [(StepLane::Kind.id(0), step::NOTE), (3003, 80)];
    let arp = |values: &[_]| chain(vec![stage(Arpeggiator, values)]);
    assert_eq!(arp(&neutral), arp(&[]));

    let chord = |pitch| [(3010, 1), (chord_start(60), pitch)];
    let with_chord = |values: &[_]| chain(vec![stage(Chord, values)]);
    let mut neutral = chord(64).to_vec();
    neutral.push((4256, 0));
    assert_eq!(with_chord(&neutral), with_chord(&chord(64)));
    assert_ne!(with_chord(&chord(64)), with_chord(&chord(67)));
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
        [note(0, Q, 60, 100)]
    );
    // Up, as 0.2.13 has always done it.
    assert_eq!(
        play(vec![stage(Transposer, &[(3020, 1), (3021, 1), (4288, 1)])]),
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
    let rising = Curve::new(crate::Motion::Straight, [(0, 0.), (Q, 1.)]).unwrap();
    c.stages[0].curves.push((0, rising));
    let mut m = music(vec![note(0, Q, 60, 1), note(Q, 2 * Q, 60, 127)]);
    c.process(&mut m, [2 * Q]);
    assert_eq!(m.notes, [note(0, Q, 36, 1), note(Q, 2 * Q, 84, 127)]);
}

#[test]
fn a_held_chord_keeps_a_pitch_shared_with_another_key() {
    for stages in [
        vec![stage(Chord, &[])],
        vec![stage(Chord, &[]), stage(Velocity, &[])],
    ] {
        let output = stages.len();
        let score = chain(stages).score(&Performance::default(), []);
        let live = [
            press(0, 60, 100),
            press(100, 64, 90),
            press(200, 64, 0),
            press(300, 60, 0),
        ];
        let mut player = MidiPlayer::default();
        let mut sounding = Sounding::default();
        let lights = MidiLights::default();
        player.run_lit(&score, 201, false, &live[..3], Some(&lights), |_, k, v| {
            sounding.hear(k, v)
        });
        assert_eq!(sounding.0, (1 << 60) | (1 << 64) | (1 << 67));
        player.run_lit(&score, 301, false, &live[3..], Some(&lights), |_, k, v| {
            sounding.hear(k, v)
        });
        assert_eq!(sounding.0, 0);
        assert!(player.is_idle());

        let mut shared = Vec::new();
        lights.read(&mut 0, |light| {
            if light.passed == output
                && let MidiLightKind::Note { key: 64, velocity } = light.kind
            {
                shared.push((light.tick, velocity != 0));
            }
        });
        assert_eq!(shared, [(0, true), (100, true), (300, false)]);
    }
}

#[test]
fn three_keys_hold_one_pitch_until_the_last_release() {
    for (c, a) in [(500, 300), (300, 500)] {
        let m = music(vec![
            note(0, c, 60, 100),
            note(100, a, 57, 90),
            note(200, 400, 64, 80),
        ]);
        let score = chain(vec![stage(Chord, &[])]).score(&m, [600]);
        let e: Vec<_> = score.notes().into_iter().filter(|n| n.key == 64).collect();
        assert_eq!(
            e,
            [
                note(0, 100, 64, 100),
                note(100, 200, 64, 90),
                note(200, 500, 64, 80),
            ]
        );

        let mut player = MidiPlayer::default();
        let mut heard = Vec::new();
        player.seek(&score, 450);
        player.run(&score, 600, true, &[], |t, k, v| {
            if k == 64 {
                heard.push((t, v));
            }
        });
        assert_eq!(heard, [(450, 80), (500, 0)]);
    }
}

#[test]
fn overlapping_strikes_keep_their_own_mapping() {
    let mut transpose = stage(Transposer, &[]);
    let shift = Curve::new(crate::Motion::Step, [(0, 0.5), (100, 0.75)]).unwrap();
    transpose.curves.push((transpose::BY, shift));
    let score = chain(vec![stage(Chord, &[]), transpose]).score(
        &music(vec![note(0, 300, 60, 100), note(100, 200, 64, 90)]),
        [400],
    );
    let notes = score.notes();
    assert!(notes.contains(&note(0, 300, 64, 100)));
    assert!(notes.contains(&note(100, 200, 76, 90)));
}

#[test]
fn a_checkpoint_keeps_every_strike_of_a_shared_pitch() {
    let mut m = music(vec![
        note(0, 500, 60, 100),
        note(100, 350, 64, 90),
        note(150, 420, 57, 80),
    ]);
    m.notes.extend(
        (110..270)
            .step_by(4)
            .flat_map(|t| [note(t, t + 3, 72, 100), note(t + 1, t + 2, 76, 100)]),
    );
    let score = chain(vec![stage(Chord, &[]), stage(Velocity, &[])]).score(&m, [600]);
    assert!(score.kept() > 0);
    let mut player = MidiPlayer::default();
    let mut heard = Vec::new();
    player.seek(&score, 300);
    player.run(&score, 600, true, &[], |t, k, v| {
        if k == 64 {
            heard.push((t, v));
        }
    });
    assert_eq!(heard, [(300, 80), (500, 0)]);
}

#[test]
fn a_cycle_jump_keeps_both_live_strikes_of_a_shared_pitch() {
    let score =
        chain(vec![stage(Chord, &[]), stage(Velocity, &[])]).score(&Performance::default(), []);
    let mut player = MidiPlayer::default();
    let live = [press(100, 60, 100), press(200, 64, 90)];
    player.run(&score, 300, true, &live, |_, _, _| {});
    let held = player.live_output(&score);
    player.position(&score, 0, true, Some(300), held);
    let mut heard = Vec::new();
    let releases = [press(100, 64, 0), press(200, 60, 0)];
    player.run(&score, 300, true, &releases, |t, k, v| {
        if k == 64 {
            heard.push((t, v));
        }
    });
    assert_eq!(heard, [(200, 0)]);
    assert!(player.is_idle());
}

#[test]
fn too_many_overlapping_chords_leave_sounding_keys_held() {
    let stages = vec![stage(Chord, &[]); 3];
    let score = chain(stages).score(&Performance::default(), []);
    let mut player = MidiPlayer::default();
    let mut sounding = Sounding::default();
    let presses: Vec<_> = (0..128u8)
        .map(|key| press(Ticks::from(key), key, 100))
        .collect();
    player.run(&score, 128, false, &presses, |_, k, v| sounding.hear(k, v));
    assert_eq!(sounding.0 & 1, 1);

    let releases: Vec<_> = (0..128u8)
        .map(|key| press(200 + Ticks::from(key), key, 0))
        .collect();
    player.run(&score, 328, false, &releases, |_, k, v| sounding.hear(k, v));
    assert_eq!(sounding.0, 0);
    assert!(player.is_idle());
}

#[test]
fn a_jump_into_many_song_chords_keeps_live_chords_held() {
    let stages = vec![stage(Chord, &[]); 3];
    let notes = (0..96u8).map(|key| note(300 + Ticks::from(key), 600, key, 80));
    let score = chain(stages).score(&music(notes.collect()), [625]);
    let mut player = MidiPlayer::default();
    let mut sounding = Sounding::default();
    let presses: Vec<_> = (0..96u8)
        .map(|key| press(Ticks::from(key), key, 100))
        .collect();
    player.run(&score, 128, true, &presses, |_, k, v| sounding.hear(k, v));
    player.position(&score, 450, true, Some(128), sounding.0);
    player.run(&score, 626, true, &[], |_, k, v| sounding.hear(k, v));
    assert_eq!(sounding.0 & 1, 1);

    let releases: Vec<_> = (0..96u8)
        .map(|key| press(700 + Ticks::from(key), key, 0))
        .collect();
    player.run(&score, 796, true, &releases, |_, k, v| sounding.hear(k, v));
    assert_eq!(sounding.0, 0);
    assert!(player.is_idle());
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

const BAR: Ticks = 4 * Q;
/// A step of 1/16.
const S: Ticks = Q / 4;

/// What an arpeggiator makes of C, E and G, as start, end and key.
fn arpeggio(
    values: &[(u16, i32)],
    (from, to): (Ticks, Ticks),
    end: Ticks,
) -> Vec<(Ticks, Ticks, u8)> {
    let notes = [60, 64, 67].map(|key| note(from, to, key, 100));
    let score = chain(vec![stage(Arpeggiator, values)]).score(&music(notes.to_vec()), [end]);
    let notes = score.notes().into_iter();
    notes.map(|n| (n.start, n.end, n.key)).collect()
}

#[test]
fn a_late_chord_waits_for_its_keys() {
    // When the chord comes, from the line on, and what the first step plays then.
    let cases = [
        (-300, (0, 3072)),
        (-256, (0, 3072)),
        (-255, (1, 3073)),
        (-1, (255, 3327)),
        (0, (0, 3072)),
        (1, (257, 3329)),
        (160, (416, 3488)),
        (512, (768, 3840)),
        (513, (768, 3840)),
        (768, (768, 3840)),
        (769, (S, S + 3072)),
    ];
    for (at, (start, end)) in cases {
        let first = arpeggio(&[], (BAR + at, BAR + 2 * S), BAR + 2 * S)[0];
        let key = if start == S { 64 } else { 60 };
        assert_eq!(first, (BAR + start, BAR + end, key), "chord at {at}");
        // Without Catch it waits for the next line, as before.
        let first = arpeggio(&[(4002, 0)], (BAR + at, BAR + 2 * S), BAR + 2 * S)[0];
        let line = if at > 0 { S } else { 0 };
        assert_eq!(first.0, BAR + line, "chord at {at} without Catch");
    }
    let short = arpeggio(&[(3003, 10)], (BAR + 300, BAR + S), BAR + S);
    assert_eq!(short, [(BAR + 556, BAR + 940, 60)]);

    // The keys of one hand, the highest first.
    let keys = [(67, -200), (60, -60), (64, 40)];
    let keys = keys.map(|(key, at)| note(BAR + at, 2 * BAR, key, 100));
    let first = |catch| {
        let arp = stage(Arpeggiator, &[(4002, catch)]);
        let score = chain(vec![arp]).score(&music(keys.to_vec()), [2 * BAR]);
        (score.notes()[0].start, score.notes()[0].key)
    };
    assert_eq!(first(48), (BAR + 56, 60));
    assert_eq!(first(0), (BAR, 60));
}

#[test]
fn a_hand_has_as_long_in_every_tempo() {
    // A 1/120 of a second. In the end, Catch limits it.
    let at = |bpm| Bpm::new(bpm).unwrap();
    let first = |tempo: TempoMap, notes: &[PlayNote]| {
        let mut chain = chain(vec![stage(Arpeggiator, &[])]);
        chain.tempo = tempo;
        let score = chain.score(&music(notes.to_vec()), [4 * BAR]);
        score.notes()[0].start
    };
    let cases = [
        (30., 64),
        (40., 85),
        (60., 128),
        (120., 256),
        (240., 512),
        (400., 853),
    ];
    for (bpm, wait) in cases {
        let late = [note(BAR + 1, 2 * BAR, 60, 100)];
        let expected = BAR + (1 + wait).min(768);
        assert_eq!(first(at(bpm).into(), &late), expected, "{bpm} BPM");
        let early = [note(BAR - 1, 2 * BAR, 60, 100)];
        let expected = BAR + (wait - 1).min(768);
        assert_eq!(first(at(bpm).into(), &early), expected, "{bpm} BPM");
    }
    // It is the tempo of the line that counts.
    let map = TempoMap::new(at(120.), [(BAR, at(60.), None)]);
    assert_eq!(first(map.clone(), &[note(1, BAR / 2, 60, 100)]), 257);
    assert_eq!(first(map, &[note(BAR + 1, 2 * BAR, 60, 100)]), BAR + 129);
}

#[test]
fn a_tap_before_the_other_keys_is_heard() {
    let play = |values: &[(u16, i32)], notes: &[(Ticks, Ticks, u8)]| {
        let notes = notes
            .iter()
            .map(|&(from, to, key)| note(from, to, key, 100));
        let score = chain(vec![stage(Arpeggiator, values)]).score(&music(notes.collect()), [BAR]);
        let notes = score.notes().into_iter();
        notes.map(|n| (n.start, n.end, n.key)).collect::<Vec<_>>()
    };
    // From 20 ticks behind the line on, it waits until tick 276.
    let step = (276, 3348, 60);
    for end in [21, 100, 275, 276, 277] {
        assert_eq!(play(&[], &[(20, end, 60)]), [step], "until {end}");
    }
    assert_eq!(
        play(&[], &[(S - 200, S - 10, 60)]),
        [(S + 56, S + 3128, 60)]
    );
    // The whole hand, also if it comes one key after the other, and a key that is struck again.
    let chord = [(20, 90, 67), (100, 150, 60), (160, 230, 64)];
    assert_eq!(play(&[], &chord), [step]);
    assert_eq!(play(&[], &[(20, 90, 60), (150, 200, 60)]), [step]);
    let held = [step, (S, S + 3072, 60)];
    assert_eq!(play(&[], &[(20, 90, 60), (150, 2 * S, 60)]), held);
    // Without Catch nothing waits, and between two lines there is nothing to wait for.
    assert_eq!(play(&[(4002, 0)], &[(20, 90, 60)]), []);
    assert_eq!(play(&[], &[(1000, 1100, 60)]), []);
    // The next chord is a new one.
    let latch = [(3005, 1), (3000, 0)];
    let heard = play(&latch, &[(20, 90, 60), (2 * S, 2 * S + 90, 72)]);
    let keys: Vec<_> = heard.iter().take(4).map(|n| n.2).collect();
    assert_eq!(keys, [60, 60, 72, 72]);
}

#[test]
fn an_exact_chord_is_not_delayed() {
    for (rate, step) in (0..).zip(STEPS) {
        for line in [0, 1, 5] {
            let play = |catch| {
                let values = [(3001, rate), (4001, 4), (4002, catch)];
                arpeggio(&values, (line * step, 9 * step), 9 * step)
            };
            assert_eq!(play(120)[0].0, line * step);
            assert_eq!(play(120), play(0));
        }
    }
}

#[test]
fn a_line_is_not_struck_twice_when_a_region_ends() {
    let play = |length, first, second| {
        let notes = vec![note(0, first, 60, 100), note(second, 2 * BAR, 72, 100)];
        let score = chain(vec![stage(Arpeggiator, &[(3003, length)])])
            .score(&music(notes), [first, 2 * BAR]);
        let notes = score.notes().into_iter().filter(|n| n.start >= BAR);
        notes.map(|n| n.start - BAR).take(2).collect::<Vec<_>>()
    };
    assert_eq!(play(80, BAR + 30, BAR + 40), [0, S]);
    // A line that has passed without a key can still be caught.
    for length in [80, 100] {
        assert_eq!(play(length, BAR - 50, BAR + 100), [356, S]);
    }
}

#[test]
fn a_chord_begins_also_under_the_pedal_and_the_latch() {
    let pedal = |tick, amount| PlayControl {
        hold: Default::default(),
        tick,
        amount,
        kind: ControlKind::Controller(64),
    };
    let mut m = music(
        [60, 64, 67]
            .map(|k| note(BAR + 307, 2 * BAR, k, 100))
            .to_vec(),
    );
    m.controls = vec![pedal(BAR - 2000, 1.)];
    let mut held = m.clone();
    chain(vec![stage(Arpeggiator, &[])]).process(&mut held, [2 * BAR]);
    assert_eq!(held.notes[0], note(BAR + 563, BAR + 3635, 60, 100));

    // Latch lets go of the old chord when the first key of a new one comes.
    m.controls.clear();
    m.notes.insert(0, note(0, S, 48, 100));
    let latch = stage(Arpeggiator, &[(3005, 1), (4001, 5)]);
    let notes = chain(vec![latch]).score(&m, [2 * BAR]).notes();
    let keys: Vec<_> = { notes.iter() }
        .skip_while(|n| n.key == 48)
        .map(|n| n.key)
        .take(4)
        .collect();
    assert_eq!(keys, [60, 64, 67, 60]);
}

#[test]
fn with_song_a_pattern_runs_over_the_bar_line() {
    let first_of_bars = |restart| {
        let notes = arpeggio(&[(4001, restart)], (0, 8 * BAR), 8 * BAR);
        let firsts = notes.into_iter().filter(|n| n.0 % BAR == 0);
        firsts.map(|n| n.2).collect::<Vec<_>>()
    };
    assert_eq!(first_of_bars(0), [60; 8]);
    assert_eq!(first_of_bars(1), [60, 64, 60, 64, 60, 64, 60, 64]);
    assert_eq!(first_of_bars(2), [60, 64, 67, 60, 60, 64, 67, 60]);
    assert_eq!(first_of_bars(4), [60, 64, 67, 60, 64, 67, 60, 64]);
    // Dotted eighths fill two bars, but not one.
    let lines = |restart| {
        let values = [(3001, 3), (4001, restart)];
        arpeggio(&values, (0, 2 * BAR), 2 * BAR).len()
    };
    assert_eq!((lines(0), lines(1)), (12, 11));

    // Another time signature is another beginning, also for Song.
    let mut c = chain(vec![stage(Arpeggiator, &[(4001, 4)])]);
    c.bars.set(5 * Q, TimeSignature::new(3, 4));
    let notes = [60, 64, 67].map(|k| note(0, 8 * Q, k, 100));
    let notes = c.score(&music(notes.to_vec()), [8 * Q]).notes();
    let keys: Vec<_> = notes[18..24].iter().map(|n| n.key).collect();
    assert_eq!(keys, [60, 64, 60, 64, 67, 60]);
}

#[test]
fn a_chord_can_begin_the_pattern() {
    let at = 3 * S;
    let keys = |restart| {
        let notes = arpeggio(&[(4001, restart)], (at, 2 * BAR), 2 * BAR);
        notes.into_iter().map(|n| n.2).take(5).collect::<Vec<_>>()
    };
    assert_eq!(keys(0), [60, 64, 67, 60, 64]);
    let at = 4 * S;
    let keys = |restart| {
        let notes = arpeggio(&[(4001, restart)], (at, 2 * BAR), 2 * BAR);
        notes.into_iter().map(|n| n.2).take(5).collect::<Vec<_>>()
    };
    assert_eq!(keys(0), [64, 67, 60, 64, 67]);
    assert_eq!(keys(5), [60, 64, 67, 60, 64]);
}

/// The places of the first twelve notes among four keys.
fn places(variation: i32, order: i32) -> String {
    let notes = [60, 61, 62, 63].map(|key| note(0, 2 * BAR, key, 100));
    let arp = stage(Arpeggiator, &[(3000, order), (4000, variation)]);
    let notes = chain(vec![arp])
        .score(&music(notes.to_vec()), [2 * BAR])
        .notes();
    let places = notes.iter().take(12).map(|n| (n.key - 60).to_string());
    places.collect()
}

#[test]
fn every_order_and_variation_plays_the_list() {
    let up_down_both = [
        (0, "012301230123", "321032103210", "012321012321"),
        (2, "031203120312", "213021302130", "031213031213"),
        (3, "021320310213", "312013023120", "021322312011"),
        (4, "010203010203", "030201030201", "010203020102"),
        (5, "303132303132", "323130323130", "303132313031"),
        (6, "001122330011", "332211003322", "001122332211"),
    ];
    for (variation, up, down, both) in up_down_both {
        for (order, list) in [up, down, both].into_iter().enumerate() {
            assert_eq!(places(variation, order as i32), list, "{variation} {order}");
        }
    }
    assert_eq!(places(1, 0), "012332100123");
    assert_eq!(places(7, 0), "012323101032");
    assert_eq!(places(8, 0), "023102310231");
}

#[test]
fn the_pedal_notes_go_by_pitch_and_the_others_by_time() {
    let keys = |variation| {
        let struck = [67, 60, 64].into_iter().enumerate();
        let struck = struck.map(|(i, key)| note(BAR - 100 + i as Ticks, 2 * BAR, key, 100));
        let values = [(3000, 4), (4000, variation), (4002, 0)];
        let score =
            chain(vec![stage(Arpeggiator, &values)]).score(&music(struck.collect()), [2 * BAR]);
        let keys = score.notes().into_iter().map(|n| n.key);
        keys.take(8).collect::<Vec<_>>()
    };
    assert_eq!(keys(4), [60, 67, 60, 64, 60, 67, 60, 64]);
    assert_eq!(keys(5), [67, 60, 67, 64, 67, 60, 67, 64]);
}

#[test]
fn shuffled_never_repeats_a_note_where_a_round_ends() {
    let keys = [60, 61, 62, 63, 64];
    let long = 2500 * 5 * S;
    let notes = keys.map(|key| note(0, long, key, 100)).to_vec();
    let arp = stage(Arpeggiator, &[(4000, 7), (4001, 4)]);
    let notes = chain(vec![arp]).score(&music(notes), [long]).notes();
    assert_eq!(notes.len(), 12_500);
    assert!(notes.windows(2).all(|pair| pair[0].key != pair[1].key));
    let mut first = [0; 5];
    for round in notes.chunks(5) {
        first[usize::from(round[0].key - 60)] += 1;
        let mut round: Vec<_> = round.iter().map(|n| n.key).collect();
        round.sort_unstable();
        assert_eq!(round, keys);
    }
    assert!(first.iter().all(|n| (430..570).contains(n)), "{first:?}");
}

#[test]
fn chance_leaves_out_steps_and_a_higher_one_brings_them_back() {
    let steps = |chance| {
        let values = [(4001, 4), (4004, chance)];
        let notes = arpeggio(&values, (0, 10_000 * S), 10_000 * S);
        let steps = notes.into_iter().map(|n| n.0 / S);
        steps.collect::<std::collections::BTreeSet<_>>()
    };
    let (half, most) = (steps(50), steps(80));
    assert_eq!(half.len(), 5090);
    assert!(half.is_subset(&most) && most.len() < 8200);
    assert_eq!((steps(0).len(), steps(100).len()), (0, 10_000));
}

#[test]
fn legato_ties_the_steps_and_high_octaves_have_no_holes() {
    let values = [(3003, 100), (4003, 20)];
    let notes = arpeggio(&values, (0, Q), Q);
    let expected = [
        (0, 4608, 60),
        (3840, 8448, 64),
        (7680, 12288, 67),
        (11520, 15360, 60),
    ];
    assert_eq!(notes, expected);

    let high = [100, 108].map(|key| note(0, 3 * Q, key, 100)).to_vec();
    let score = chain(vec![stage(Arpeggiator, &[(3002, 4)])]).score(&music(high), [3 * Q]);
    let keys: Vec<_> = score.notes().iter().map(|n| n.key).collect();
    assert_eq!(
        keys,
        [100, 108, 112, 120, 124, 120, 124, 120, 100, 108, 112, 120]
    );
}

fn press(tick: Ticks, key: u8, velocity: u8) -> (Ticks, MidiInput) {
    (tick, MidiInput::Key { key, velocity })
}

/// The strikes of a player in this time, as tick and key.
fn strikes(
    player: &mut MidiPlayer,
    score: &MidiScore,
    until: Ticks,
    live: &[(Ticks, MidiInput)],
) -> Vec<(Ticks, u8)> {
    let mut all = Vec::new();
    player.run(score, until, true, live, |tick, key, velocity| {
        if velocity != 0 {
            all.push((tick, key));
        }
    });
    all
}

#[test]
fn a_jump_into_a_chord_keeps_its_count() {
    // The chord came just behind a line, and its pattern begins with it.
    let chord = [60, 64, 67].map(|key| press(BAR + 200, key, 100));
    for (from, to) in [
        (2 * S, 5 * S),
        (2 * S + 700, 9 * S + 700),
        (100, 8 * S + 100),
    ] {
        let score = chain(vec![stage(Arpeggiator, &[(4001, 5)])]).score(&music(vec![]), []);
        let mut player = MidiPlayer::default();
        let before = strikes(&mut player, &score, BAR + from, &chord);
        let held = player.live_output(&score);
        player.position(&score, to, true, Some(BAR + from), held);
        let after = strikes(&mut player, &score, to + 4 * S, &[]);
        // The next lines go on with the pattern, and none sounds twice.
        let next = [60u8, 64, 67].into_iter().cycle().skip(before.len());
        let keys: Vec<_> = after.iter().map(|s| s.1).collect();
        assert_eq!(keys, next.take(after.len()).collect::<Vec<_>>());
        let lines: Vec<_> = after.iter().map(|s| (s.0 % S, s.0 >= to)).collect();
        if from > 500 {
            assert!(lines.iter().all(|line| *line == (0, true)), "{after:?}");
        }
    }
}

/// The fields of a drawn lane, from the first step on.
fn lane(lane: StepLane, values: &[i32]) -> Vec<(u16, i32)> {
    let steps = values.iter().enumerate();
    steps.map(|(i, value)| (lane.id(i), *value)).collect()
}

/// A lane of steps, as `x` note, `.` rest, `-` tie, `C` chord, `L` low and `H` high.
fn drawn(steps: &str) -> Vec<(u16, i32)> {
    let kind = |c| "x.-CLH".find(c).unwrap() as i32;
    lane(StepLane::Kind, &steps.chars().map(kind).collect::<Vec<_>>())
}

/// What an arpeggiator with these numbers makes of these notes.
fn arpeggiated(values: &[(u16, i32)], notes: &[PlayNote], end: Ticks) -> Vec<PlayNote> {
    let score = chain(vec![stage(Arpeggiator, values)]).score(&music(notes.to_vec()), [end]);
    score.notes()
}

fn held_chord(end: Ticks) -> [PlayNote; 3] {
    [60, 64, 67].map(|key| note(0, end, key, 100))
}

#[test]
fn catch_gathers_the_next_chord_after_the_old_keys_are_up() {
    let early_press = BAR - 200;
    let late_press = BAR + 2;
    let late_release = BAR + 20 * Q / 500;
    for (catch, first, release, strike, keys) in [
        (48, early_press, early_press - 1, BAR + 56, &[65u8, 69][..]),
        (48, early_press, early_press, BAR + 56, &[65, 69]),
        (48, early_press, early_press + 1, BAR, &[65]),
        (48, early_press, BAR, BAR, &[65]),
        (48, early_press, late_release, BAR, &[60, 64, 65]),
        (48, late_press, BAR - 1, BAR + 258, &[65, 69]),
        (48, late_press, BAR + 1, BAR, &[60, 64]),
        (0, early_press, early_press - 1, BAR, &[65]),
        (0, early_press, late_release, BAR, &[60, 64, 65]),
    ] {
        let mut values = drawn("C");
        values.extend([(4002, catch), (4005, 1)]);
        let score = chain(vec![stage(Arpeggiator, &values)]).score(&music(vec![]), []);
        let mut live = [
            press(BAR - S, 60, 100),
            press(BAR - S, 64, 100),
            press(release, 60, 0),
            press(release, 64, 0),
            press(first, 65, 100),
            press(first + 240, 69, 100),
        ];
        live.sort_by_key(|&(at, _)| at);
        let heard: Vec<_> = strikes(&mut MidiPlayer::default(), &score, BAR + S, &live)
            .into_iter()
            .filter(|&(at, _)| at >= BAR)
            .collect();
        let expected: Vec<_> = keys.iter().map(|&key| (strike, key)).collect();
        assert_eq!(
            heard, expected,
            "Catch {catch}, press {first}, release {release}"
        );
    }
}

#[test]
fn adding_a_key_to_a_held_chord_keeps_the_step_on_the_line() {
    let mut values = drawn("C");
    values.push((4005, 1));
    let score = chain(vec![stage(Arpeggiator, &values)]).score(&music(vec![]), []);
    let live = [
        press(BAR - S, 60, 100),
        press(BAR - S, 64, 100),
        press(BAR - 200, 65, 100),
    ];
    assert_eq!(
        strikes(&mut MidiPlayer::default(), &score, BAR + 2 * S, &live),
        [
            (BAR - S, 60),
            (BAR - S, 64),
            (BAR, 60),
            (BAR, 64),
            (BAR, 65),
            (BAR + S, 60),
            (BAR + S, 64),
            (BAR + S, 65),
        ]
    );
}

#[test]
fn the_pedal_releases_overlapping_chords_after_the_last_key() {
    let mut values = drawn("C");
    values.extend([(3003, 50), (4002, 0), (4005, 1)]);
    let score = chain(vec![stage(Chord, &[]), stage(Arpeggiator, &values)])
        .score(&Performance::default(), []);
    let mut player = MidiPlayer::default();
    let live = [
        press(0, 60, 100),
        press(1, 64, 90),
        press(100, 64, 0),
        (S + 1, MidiInput::Sustain(true)),
        press(S + 2, 60, 0),
        press(2 * S + 1, 60, 80),
        press(2 * S + 2, 60, 0),
        (3 * S + 1, MidiInput::Sustain(false)),
    ];
    let mut shared = Vec::new();
    player.run(&score, 5 * S, false, &live, |t, k, v| {
        if k == 64 && v != 0 {
            shared.push((t, v));
        }
    });
    assert_eq!(shared, [(0, 100), (S, 100), (2 * S, 100), (3 * S, 80)]);
    assert!(player.is_idle());
}

#[test]
fn a_new_chord_replaces_overlapping_keys_held_by_latch() {
    let mut values = drawn("C");
    values.extend([(3003, 50), (3005, 1), (4002, 0), (4005, 1)]);
    let mut arp = stage(Arpeggiator, &values);
    let latch = Curve::new(crate::Motion::Step, [(0, 1.), (4 * S, 0.)]).unwrap();
    arp.curves.push((arp::LATCH, latch));
    let score = chain(vec![stage(Chord, &[]), arp]).score(&Performance::default(), []);
    let mut player = MidiPlayer::default();
    let live = [
        press(0, 60, 100),
        press(1, 64, 90),
        press(100, 64, 0),
        press(S + 1, 60, 0),
        press(2 * S + 1, 72, 80),
        press(3 * S + 1, 72, 0),
    ];
    let mut heard = Vec::new();
    player.run(&score, 5 * S, false, &live, |t, k, v| {
        if v != 0 && t != 0 {
            heard.push((t, k, v));
        }
    });
    assert_eq!(
        heard,
        [
            (S, 60, 100),
            (S, 64, 100),
            (S, 67, 100),
            (S, 68, 90),
            (S, 71, 90),
            (2 * S, 60, 100),
            (2 * S, 64, 100),
            (2 * S, 67, 100),
            (2 * S, 68, 90),
            (2 * S, 71, 90),
            (3 * S, 72, 80),
            (3 * S, 76, 80),
            (3 * S, 79, 80),
        ]
    );
    assert!(player.is_idle());
}

#[test]
fn a_short_arpeggiator_step_ends_before_the_gate_it_replaced() {
    let mut values = drawn("xx.");
    values.extend(lane(StepLane::Length, &[200, 50]));
    values.extend([(3003, 100), (4002, 0), (4005, 3)]);
    let m = music(vec![note(0, 2 * S, 60, 100)]);
    for stages in [
        vec![stage(Arpeggiator, &values)],
        vec![stage(Arpeggiator, &values), stage(Velocity, &[])],
    ] {
        let score = chain(stages).score(&m, [3 * S]);
        assert_eq!(
            score.notes(),
            [note(0, S, 60, 100), note(S, S + S / 2, 60, 100)]
        );
    }
}

#[test]
fn a_drawn_pattern_plays_its_steps() {
    let mut values = drawn("x.x-xCx.");
    values.extend(lane(StepLane::Velocity, &[100, 60, 80]));
    values.extend([(4005, 8), (4006, 3)]);
    let heard = arpeggiated(&values, &held_chord(8 * S), 8 * S);
    let chord = [60, 64, 67].map(|key| note(19200, 22272, key, 80));
    let mut expected = vec![
        note(0, 3072, 60, 100),
        note(7680, 14592, 64, 80),
        note(15360, 18432, 67, 60),
    ];
    expected.extend(chord);
    expected.push(note(23040, 26112, 60, 100));
    assert_eq!(heard, expected);

    let mut values = lane(StepLane::Hits, &[1, 1, 1, 3]);
    values.extend([(3004, 58), (4005, 4)]);
    let heard = arpeggiated(&values, &held_chord(Q), Q);
    let expected = [
        note(0, 3563, 60, 100),
        note(4454, 7034, 64, 100),
        note(7680, 11243, 67, 100),
        note(12134, 12994, 60, 100),
        note(13209, 14069, 60, 100),
        note(14284, 15144, 60, 100),
    ];
    assert_eq!(heard, expected);

    // The lowest and the highest by pitch, also with As Played, and a pitch for each step.
    let struck = [67, 60, 64].into_iter().enumerate();
    let struck: Vec<_> = struck
        .map(|(i, key)| note(BAR - 100 + i as Ticks, 2 * BAR, key, 100))
        .collect();
    let mut values = drawn("LxHx");
    values.extend(lane(StepLane::Pitch, &[0, 12]));
    values.extend([(3000, 4), (4005, 4), (4008, 2)]);
    let heard = arpeggiated(&values, &struck, BAR + 8 * S);
    let keys: Vec<_> = heard.iter().map(|n| n.key).collect();
    assert_eq!(keys, [60, 79, 67, 72, 60, 76, 67, 79]);

    // Without a sound, a step still uses up its note.
    let mut values = lane(StepLane::Velocity, &[100, 0, 50]);
    values.push((4006, 3));
    let heard = arpeggiated(&values, &held_chord(6 * S), 6 * S);
    let heard: Vec<_> = heard.iter().map(|n| (n.start, n.key, n.velocity)).collect();
    let expected = [
        (0, 60, 100),
        (2 * S, 67, 50),
        (3 * S, 60, 100),
        (5 * S, 67, 50),
    ];
    assert_eq!(heard, expected);
}

#[test]
fn the_lines_are_where_the_player_strikes() {
    let mut seven = Bars::default();
    seven.set(0, TimeSignature::new(7, 8));
    let mut both = Bars::default();
    both.set(3 * BAR, TimeSignature::new(7, 8));
    let end = 20 * BAR;
    for bars in [Bars::default(), seven, both] {
        for (rate, step) in STEPS.into_iter().enumerate() {
            for (swing, restart) in [50, 62, 75]
                .into_iter()
                .flat_map(|s| (0..5).map(move |r| (s, r)))
            {
                let values = [(3001, rate as i32), (3004, swing), (4001, restart)];
                let mut chain = chain(vec![stage(Arpeggiator, &values)]);
                chain.bars = bars.clone();
                let played = chain.clone().plays(&[note(0, end, 60, 100)], end);
                let struck: Vec<_> = played.iter().map(|n| n.start).collect();
                let lines = chain.lines_from(0, struck.len() + 1).unwrap();
                let (next, before) = lines.ticks.split_last().unwrap();
                assert_eq!(before, struck, "{values:?} {:?}", chain.bars);
                assert!(*next >= end);
                assert_eq!(lines.step, step);
                // From a line, and from between two.
                for from in [struck[9], struck[10] - 1] {
                    let ticks = chain.lines_from(from, 2).unwrap().ticks;
                    assert_eq!(ticks, struck[9..11], "{values:?} from {from}");
                }
            }
        }
    }
    assert_eq!(chain(vec![stage(Chord, &[])]).lines_from(0, 9), None);
}

#[test]
fn the_lines_go_with_a_curve_as_the_player_does() {
    let end = 8 * BAR;
    for (knob, from, to) in [
        (arp::SWING, 0., 1.),
        (arp::SWING, 1., 0.),
        (arp::RATE, 0.2, 0.9),
        (arp::RATE, 0.9, 0.2),
        (arp::RESTART, 0., 0.8),
    ] {
        let mut chain = chain(vec![stage(Arpeggiator, &[(3001, 3), (3004, 60)])]);
        let curve = Curve::new(crate::Motion::Straight, [(0, from), (end, to)]).unwrap();
        chain.stages[0].curves.push((knob, curve));
        let played = chain.clone().plays(&[note(0, end, 60, 100)], end);
        let struck: Vec<_> = played.iter().map(|n| n.start).collect();
        let lines = chain.lines_from(0, struck.len()).unwrap();
        assert_eq!(lines.ticks, struck, "{knob} from {from} to {to}");
    }
}

/// The lights of the player know the step only within Steps.
#[test]
fn a_line_says_which_step_of_the_pattern_begins_there() {
    let end = 9 * BAR;
    for (rate, swing, restart) in [(7, 50, 0), (7, 62, 1), (5, 50, 2), (3, 75, 3), (8, 50, 4)] {
        let values = [(3001, rate), (3004, swing), (4001, restart), (4005, 11)];
        let mut chain = chain(vec![stage(Arpeggiator, &values)]);
        chain.bars.set(5 * BAR, TimeSignature::new(7, 8));
        let score = chain
            .clone()
            .score(&music(vec![note(0, end, 60, 100)]), [end]);
        let lights = MidiLights::default();
        let (mut player, mut cursor) = (MidiPlayer::default(), 0);
        let mut shown = Vec::new();
        for beat in 1..=36 {
            player.run_lit(&score, beat * Q, true, &[], Some(&lights), |_, _, _| {});
            lights.read(&mut cursor, |light| {
                if let MidiLightKind::Step(step) = light.kind {
                    shown.push((light.tick, step));
                }
            });
        }
        let lines = chain.lines_from(0, shown.len()).unwrap();
        let steps = lines.numbers.iter().map(|number| *number as usize % 11);
        let told: Vec<_> = lines.ticks.iter().copied().zip(steps).collect();
        assert_eq!(told, shown, "{values:?}");
        // It does not end with the lanes, because each can have a length of its own.
        chain.stages[0].knobs.insert(4005, 7.);
        assert_eq!(chain.lines_from(0, shown.len()).unwrap(), lines);
        // In the middle of a pattern it goes on counting.
        let middle = chain.lines_from(shown[9].0, 5).unwrap();
        assert_eq!(middle.numbers, lines.numbers[9..14], "{values:?}");
    }
    // With Restart at Song, a count-in comes to the first step from the end of the pattern.
    let chain = chain(vec![stage(Arpeggiator, &[(4001, 4), (4005, 11)])]);
    let lines = chain.lines_from(-3 * Q / 4, 4).unwrap();
    let steps: Vec<_> = lines.numbers.iter().map(|n| n.rem_euclid(11)).collect();
    assert_eq!(steps, [8, 9, 10, 0]);
}

/// Steps, the values of a whole song and the signature of its bars.
fn patterns() -> impl Iterator<Item = (i64, MidiChain)> {
    let all = [
        (7, 0, 16),
        (7, 0, 3),
        (4, 0, 3),
        (4, 1, 5),
        (8, 2, 7),
        (3, 3, 11),
        (7, 4, 6),
    ];
    all.into_iter().flat_map(|(rate, restart, steps)| {
        [(4, 4), (3, 4)].map(|(beats, unit)| {
            let values = [(3001, rate), (3004, 58), (4001, restart), (4005, steps)];
            let mut chain = chain(vec![stage(Arpeggiator, &values)]);
            chain.bars.set(0, TimeSignature::new(beats, unit));
            (steps.into(), chain)
        })
    })
}

#[test]
fn a_page_has_what_the_player_plays_and_each_step_in_its_column() {
    let strikes =
        |notes: Vec<PlayNote>| -> Vec<_> { notes.iter().map(|n| (n.start, n.key)).collect() };
    let end = 9 * BAR;
    for (steps, chain) in patterns() {
        let all = strikes(chain.clone().plays(&held_chord(end), end));
        for place in (0..6 * BAR).step_by(S as usize - 7) {
            let from = chain.page_at(place, None, 16).unwrap().from;
            let lines = chain.lines_from(from, 17).unwrap();
            let (until, before) = lines.ticks.split_last().unwrap();
            assert!((from..*until).contains(&place), "{place} {from} {until}");
            let column = before.iter().rposition(|tick| *tick <= place).unwrap();
            let number = chain.lines_from(place, 1).unwrap().numbers[0];
            assert_eq!(column as i64 % steps, number % steps, "{steps} at {place}");
            let held = [60, 64, 67].map(|key| note(from, *until, key, 100));
            let page = strikes(chain.clone().plays(&held, *until));
            let heard = all.iter().filter(|(tick, _)| (from..*until).contains(tick));
            assert_eq!(
                page,
                heard.copied().collect::<Vec<_>>(),
                "{steps} at {place}"
            );
        }
    }
    assert_eq!(chain(vec![stage(Chord, &[])]).page_at(0, None, 16), None);
}

#[test]
fn with_restart_at_chord_the_pages_count_from_the_chord() {
    let end = 9 * BAR;
    for (rate, steps, chord) in [
        (7, 16, BAR / 2),
        (4, 3, S),
        (8, 11, 3 * S),
        (7, 6, BAR + 300),
    ] {
        let values = [(3001, rate), (3004, 62), (4001, 5), (4005, steps as i32)];
        let mut chain = chain(vec![stage(Arpeggiator, &values)]);
        chain.bars.set(3 * BAR, TimeSignature::new(7, 8));
        let (first, _) = chain.first_strike(chord);
        let lines = chain.lines_from(first, 200).unwrap().ticks;
        let notes = chain.clone().plays(&[note(chord, end, 60, 100)], end);
        assert!(notes[0].start >= chord && (first..first + S / 2).contains(&notes[0].start));
        for place in (chord..6 * BAR).step_by(S as usize - 7) {
            let from = chain.page_at(place, Some(chord), 16).unwrap().from;
            let [from, here] = [from, place.max(first)]
                .map(|tick| lines.iter().rposition(|line| *line <= tick).unwrap());
            assert!((from..from + 16).contains(&here), "{place}: {from} {here}");
            assert_eq!(from % steps, 0, "{place}");
        }
        // Without a chord, it is a bar as it would begin there.
        let page = chain.page_at(2 * BAR + 5, None, 16).unwrap();
        assert_eq!((page.from, page.number), (2 * BAR, 0));
    }
}

#[test]
fn a_chord_page_plays_on_with_the_keys_that_are_held_now() {
    let end = 4 * BAR;
    let cases = [
        (
            0,
            vec![note(0, 5 * S, 60, 100), note(S, end, 64, 100)],
            5 * S,
        ),
        (
            0,
            vec![
                note(0, 7 * S, 60, 100),
                note(0, 8 * S, 64, 100),
                note(6 * S, end, 65, 100),
                note(6 * S, end, 69, 100),
            ],
            8 * S,
        ),
        (0, vec![note(BAR - 3 * S, end, 60, 100)], BAR - 3 * S),
        (
            3,
            vec![
                note(3 * S, 9 * S, 60, 100),
                note(4 * S, end, 64, 100),
                note(4 * S, end, 67, 100),
            ],
            9 * S,
        ),
        (0, vec![note(BAR + 1, end, 60, 100)], BAR + 1),
        // As Played, where the higher key came first.
        (
            4,
            vec![
                note(3 * S, 9 * S, 60, 100),
                note(4 * S, end, 67, 100),
                note(5 * S, end, 64, 100),
            ],
            9 * S,
        ),
    ];
    let strikes = |notes: &[PlayNote], from, until| {
        notes
            .iter()
            .filter(|n| (from..until).contains(&n.start))
            .map(|n| (n.start, n.key, n.velocity))
            .collect::<Vec<_>>()
    };
    for (order, notes, changed) in cases {
        let mut values = vec![(3000, order), (4001, arp::CHORD), (4006, 5)];
        values.extend(lane(StepLane::Velocity, &[80, 90, 100, 110, 120]));
        let chain = chain(vec![stage(Arpeggiator, &values)]);
        let chord = notes[0].start;
        let all = chain.clone().plays(&notes, end);
        let held: Vec<_> = notes.into_iter().filter(|n| n.end == end).collect();
        for place in [changed, BAR + 9 * S, 2 * BAR + 9 * S] {
            let page = chain.page_at(place, Some(chord), 16).unwrap();
            let lines = chain.lines_from(page.from, 17).unwrap();
            let until = lines.ticks[16];
            let shown = chain.clone().plays_on(page, Some(chord), &held, until);
            let from = page.from.max(changed);
            assert_eq!(
                strikes(&shown, from, until),
                strikes(&all, from, until),
                "{held:?}"
            );
        }
    }
}

#[test]
fn a_drawn_lane_shows_the_steps_that_sound_on_each_page() {
    let end = 20 * BAR;
    let lane_id = StepLane::Velocity;
    for restart in 0..=arp::CHORD {
        for length in [5, 12, 16] {
            let mut values = vec![(3001, 7), (4001, restart), (4006, length)];
            let velocities: Vec<_> = (40..40 + length).collect();
            values.extend(lane(lane_id, &velocities));
            let chain = chain(vec![stage(Arpeggiator, &values)]);
            let chord = if restart == arp::CHORD { 3 * S } else { 0 };
            let played = chain.clone().plays(&[note(chord, end, 60, 100)], end);
            for place in [chord, 2 * BAR + S, 5 * BAR + S, 10 * BAR + S] {
                let page = chain.page_at(place, Some(chord), 16).unwrap();
                let lines = chain.lines_from(page.from, 16).unwrap();
                let steps = chain.steps_of(lane_id, page, 16).unwrap();
                for (tick, step) in lines.ticks.into_iter().zip(steps) {
                    let heard = played.iter().find(|note| note.start == tick).unwrap();
                    assert_eq!(
                        i32::from(heard.velocity),
                        velocities[step],
                        "{restart} at {tick}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_first_mark_in_a_long_lane_stays_under_the_hand() {
    let lane = StepLane::Velocity;
    let end = 10 * BAR;
    for restart in 0..=arp::CHORD {
        let chord = if restart == arp::CHORD { 3 * S } else { 0 };
        for length in [20, 32] {
            let values = [(3001, 7), (4001, restart), (4005, 16), (4006, length)];
            let quiet = chain(vec![stage(Arpeggiator, &values)]);
            for place in [BAR + S, 2 * BAR + S, 3 * BAR + S, 8 * BAR + S] {
                let page = quiet.page_at(place, Some(chord), 16).unwrap();
                let before = quiet.steps_of(lane, page, 16).unwrap();
                let mut values = values.to_vec();
                values.push((lane.id(before[3]), 73));
                let drawn = chain(vec![stage(Arpeggiator, &values)]);
                let page = drawn.page_at(place, Some(chord), 16).unwrap();
                let after = drawn.steps_of(lane, page, 16).unwrap();
                assert_eq!(before, after, "{restart}, {length} at {place}");

                let tick = drawn.lines_from(page.from, 4).unwrap().ticks[3];
                let played = drawn.plays(&[note(chord, end, 60, 100)], end);
                let heard = played.iter().find(|note| note.start == tick).unwrap();
                assert_eq!(heard.velocity, 73, "{restart}, {length} at {place}");
            }
        }
    }
}

#[test]
fn one_knows_which_step_of_a_lane_a_line_plays_before_somebody_draws_there() {
    let end = 6 * BAR;
    for (_, chain) in patterns() {
        for (of, own) in [(StepLane::Velocity, 0), (StepLane::Velocity, 7)] {
            let mut stages = chain.stages.clone();
            stages[0].values[arp::VELOCITY_STEPS] = own;
            let quiet = MidiChain {
                stages,
                ..chain.clone()
            };
            let steps = quiet.steps_of(of, MidiPage::default(), 20).unwrap();
            let mut drawn = quiet.clone();
            let values: Vec<_> = (0..MIDI_STEPS as i32).map(|step| 40 + step).collect();
            let knobs = lane(of, &values).into_iter().map(|(id, v)| (id, v.into()));
            drawn.stages[0].pattern = arpeggiator::Pattern::new(&knobs.collect());
            assert_eq!(drawn.steps_of(of, MidiPage::default(), 20).unwrap(), steps);
            let played = drawn.plays(&[note(0, end, 60, 100)], end);
            let played = played.iter().map(|n| usize::from(n.velocity) - 40);
            assert_eq!(played.take(20).collect::<Vec<_>>(), steps);
        }
    }
}

#[test]
fn a_preview_of_all_keeps_the_grid_of_a_drawn_chance_lane() {
    // Sixteen steps of a dotted 1/8 are three bars long, and only the chances are drawn. A
    // chain without them would begin anew in each bar.
    let mut values = vec![(3001, 3)];
    let chances: Vec<_> = (0..MIDI_STEPS as i32).map(|step| 40 * (step % 3)).collect();
    values.extend(lane(StepLane::Chance, &chances));
    let heard = chain(vec![stage(Arpeggiator, &values)]);
    let (some, all) = with_all(&heard, &held_chord(12 * BAR), 12 * BAR);
    let starts = |notes: &[PlayNote]| notes.iter().map(|n| n.start).collect::<Vec<_>>();
    assert_eq!(starts(&all), heard.lines_from(0, 64).unwrap().ticks);
    assert!((16..48).contains(&some.len()), "{}", some.len());
    let plain = arpeggiated(&[(3001, 3)], &held_chord(12 * BAR), 12 * BAR);
    let plain = starts(&plain);
    assert!(starts(&some).iter().any(|start| !plain.contains(start)));
}

#[test]
fn a_preview_of_all_has_what_chance_leaves_out() {
    let struck: Vec<_> = (0..16)
        .map(|i| note(i * Q, (i + 1) * Q, 50 + i as u8, 100))
        .collect();
    let end = 32 * Q;
    for (effect, chance, count) in [
        (Arpeggiator, 4004, 64),
        (NoteRepeater, 4354, 64),
        (Randomizer, 4384, 16),
    ] {
        let wide = [(3050, 7), (3052, 100), (4385, 10)];
        let mut values = vec![(chance, 50)];
        values.extend(wide.into_iter().filter(|_| effect == Randomizer));
        let (some, all) = with_all(&chain(vec![stage(effect, &values)]), &struck, end);
        assert_eq!(all.len(), count, "{effect:?}");
        assert!(
            (count / 4..count * 3 / 4).contains(&some.len()),
            "{effect:?}: {}",
            some.len()
        );
        values[0].1 = 100;
        assert_eq!(all, chain(vec![stage(effect, &values)]).plays(&struck, end));
    }
}

#[test]
fn a_preview_ends_at_its_right_edge() {
    let notes = [note(0, Q, 60, 100), note(BAR, 2 * BAR, 64, 100)];
    for effect in MidiEffect::ALL {
        let played = MidiChain::alone(effect, &BTreeMap::new()).plays(&notes, Q);
        assert!(!played.is_empty(), "{effect:?}");
        assert!(
            played.iter().all(|n| n.start < Q && n.end <= Q),
            "{effect:?}"
        );
    }
}

/// What a chain plays, and what it plays if Chance leaves nothing out. Every strike of the first
/// has to be in the second.
fn with_all(chain: &MidiChain, notes: &[PlayNote], end: Ticks) -> (Vec<PlayNote>, Vec<PlayNote>) {
    let [some, all] = [chain.clone(), chain.clone().letting_all()].map(|c| c.plays(notes, end));
    let strike = |n: &PlayNote| (n.start, n.key, n.velocity);
    let strikes: Vec<_> = all.iter().map(strike).collect();
    assert!(some.iter().all(|note| strikes.contains(&strike(note))));
    (some, all)
}

#[test]
fn a_caught_step_leaves_out_the_hits_that_are_over() {
    let mut values = lane(StepLane::Hits, &[4]);
    values.push((4005, 1));
    let chord = [60, 64, 67].map(|key| note(BAR + 400, BAR + S, key, 100));
    let heard = arpeggiated(&values, &chord, BAR + S);
    let heard: Vec<_> = heard.iter().map(|n| (n.start - BAR, n.end - BAR)).collect();
    assert_eq!(heard, [(960, 1728), (1920, 2688), (2880, 3648)]);
}

#[test]
fn a_long_pattern_is_not_cut_at_the_bar_line() {
    // Which step plays, seen in its velocity.
    let velocities: Vec<_> = (0..32).map(|step| 40 + step).collect();
    let heard = |rate, steps| {
        let mut values = lane(StepLane::Velocity, &velocities);
        values.extend([(3001, rate), (4005, steps)]);
        let end = 4 * BAR;
        let steps = arpeggiated(&values, &held_chord(end), end).into_iter();
        steps
            .map(|n| i32::from(n.velocity) - 40)
            .collect::<Vec<_>>()
    };
    let twice = |n: i32, lines: usize| -> Vec<i32> { (0..n).cycle().take(lines).collect() };
    assert_eq!(heard(7, 32), twice(32, 64));
    assert_eq!(heard(7, 16), twice(16, 64));
    assert_eq!(heard(4, 16), twice(16, 32));
    // Five steps do not fill a bar, so they begin anew in each one.
    let bar = twice(5, 16);
    assert_eq!(heard(7, 5), [&bar[..]; 4].concat());
}

#[test]
fn a_tie_ends_with_its_key() {
    let mut values = drawn("x-------");
    values.push((4005, 8));
    let heard = arpeggiated(&values, &[note(0, 10_000, 60, 100)], BAR);
    assert_eq!(heard, [note(0, 11_520, 60, 100)]);
    // The first of two keys goes, and its note with it, but not the other one.
    let mut values = drawn("C-------");
    values.push((4005, 8));
    let keys = [note(0, 10_000, 60, 100), note(0, 8 * S, 64, 100)];
    let heard = arpeggiated(&values, &keys, BAR);
    let last = note(0, 7 * S + 3072, 64, 100);
    assert_eq!(heard, [note(0, 11_520, 60, 100), last]);

    // The last step of a group is tied into the next group.
    let values = drawn("-..............x");
    let heard = arpeggiated(&values, &[note(0, 2 * BAR, 60, 100)], 2 * BAR);
    let expected = [
        note(57_600, 64_512, 60, 100),
        note(119_040, 122_880, 60, 100),
    ];
    assert_eq!(heard, expected);
}

#[test]
fn a_new_chord_releases_the_tie_that_it_replaces() {
    let tap = [press(S / 2, 65, 100), press(S / 2 + 100, 65, 0)];
    for (restart, next, strike, live) in [
        (5, S, S, &[][..]),
        (5, S, S, &tap[..]),
        (5, 2 * BAR, 2 * BAR, &[][..]),
        (0, S, 4 * S, &[][..]),
    ] {
        let mut values = drawn("x---");
        values.extend([(4001, restart), (4002, 0), (4005, 4)]);
        let region = music(vec![
            note(0, 1000, 60, 100),
            note(next, strike + S, 62, 100),
        ]);
        let score = chain(vec![stage(Arpeggiator, &values)]).score(&region, [strike + 2 * S]);
        let mut heard = Vec::new();
        MidiPlayer::default().run(&score, strike + 1, true, live, |t, k, v| {
            heard.push((t, k, v));
        });
        assert_eq!(heard, [(0, 60, 100), (S, 60, 0), (strike, 62, 100)]);
    }
}

#[test]
fn a_restarted_chord_only_releases_ties_whose_keys_did_not_join_the_catch() {
    let mut values = drawn("x---");
    values.extend([(4001, 5), (4005, 4)]);
    for played_again in [false, true] {
        let region = music(vec![note(0, 1000, 60, 100)]);
        let score = chain(vec![stage(Arpeggiator, &values)]).score(&region, [BAR]);
        let mut live = vec![press(S - 100, 59, 100)];
        if played_again {
            live.push(press(S + 50, 60, 100));
        }
        let strike = S - 100 + 256;
        let mut heard = Vec::new();
        MidiPlayer::default().run(&score, strike + 1, true, &live, |t, k, v| {
            heard.push((t, k, v));
        });
        let mut expected = vec![(0, 60, 100), (strike, 59, 100)];
        expected.extend((!played_again).then_some((strike, 60, 0)));
        assert_eq!(heard, expected, "key played again: {played_again}");
    }
}

#[test]
fn a_restarted_chord_leaves_an_ordinary_legato_gate_to_finish() {
    let mut values = drawn("xx--");
    values.extend(lane(StepLane::Length, &[200]));
    values.extend([(3003, 100), (4001, 5), (4002, 0), (4003, 100), (4005, 4)]);
    let region = music(vec![
        note(0, S + 100, 60, 100),
        note(0, S + 100, 64, 100),
        note(2 * S, 4 * S, 62, 100),
    ]);
    let score = chain(vec![stage(Arpeggiator, &values)]).score(&region, [BAR]);
    let mut heard = Vec::new();
    MidiPlayer::default().run(&score, 3 * S + 1, true, &[], |t, k, v| {
        if k != 62 {
            heard.push((t, k, v));
        }
    });
    assert_eq!(
        heard,
        [(0, 60, 100), (S, 64, 100), (2 * S, 64, 0), (3 * S, 60, 0)]
    );
}

#[test]
fn a_tie_ends_with_its_key_after_the_region() {
    let mut values = drawn("x-------");
    values.push((4005, 8));
    let region = music(vec![note(0, 5000, 72, 100)]);
    let score = chain(vec![stage(Arpeggiator, &values)]).score(&region, [5000]);
    let mut player = MidiPlayer::default();
    let mut heard = Vec::new();
    let live = [press(0, 60, 100), press(10_000, 60, 0)];
    player.run(&score, 10 * BAR, true, &live, |tick, key, velocity| {
        heard.push((tick, key, velocity));
    });
    assert_eq!(heard, [(0, 60, 100), (11_520, 60, 0)]);
}

#[test]
fn a_pattern_of_rests_is_silent_and_every_number_is_safe() {
    let rests = drawn(&".".repeat(32));
    assert_eq!(arpeggiated(&rests, &held_chord(BAR), BAR), []);
    let score = chain(vec![stage(Arpeggiator, &rests)]);
    assert!(score.stages[0].pattern.is_some());
    // Beyond the range of this version it stops at the end.
    let odd = [
        (StepLane::Kind.id(0), 99),
        (StepLane::Length.id(1), -7),
        (StepLane::Hits.id(2), 0),
        (StepLane::Pitch.id(3), 500),
    ];
    assert!(!arpeggiated(&odd, &held_chord(BAR), BAR).is_empty());
    // A lane that says what is there without it is no drawing.
    let neutral: Vec<_> = StepLane::ALL
        .iter()
        .flat_map(|of| lane(*of, &[of.neutral(); 32]))
        .collect();
    assert_eq!(stage(Arpeggiator, &neutral).pattern, None);
}

/// The notes that these effects make of a key that is held for a quarter note.
fn keyed(stages: Vec<Stage>, key: u8, velocity: u8) -> Vec<PlayNote> {
    let score = chain(stages).score(&music(vec![note(0, Q, key, velocity)]), [40 * Q]);
    score.notes()
}

fn keys_of(notes: &[PlayNote]) -> Vec<u8> {
    notes.iter().map(|n| n.key).collect()
}

/// C, E, G and the octave above.
const FOUR: [(u16, i32); 1] = [(3014, 12)];

#[test]
fn a_strummed_chord_ends_with_its_key() {
    let strummed = |ticks| {
        let mut values = FOUR.to_vec();
        values.push((4256, ticks));
        stage(Chord, &values)
    };
    let expected = [
        note(0, Q, 60, 100),
        note(288, Q, 64, 100),
        note(576, Q, 67, 100),
        note(864, Q, 72, 100),
    ];
    assert_eq!(keyed(vec![strummed(54)], 60, 100), expected);
    // Each string sounds for a 1/32 at least.
    let short = music(vec![note(0, S, 60, 100)]);
    let expected = [
        note(0, 3840, 60, 100),
        note(2560, 4480, 64, 100),
        note(5120, 7040, 67, 100),
        note(7680, 9600, 72, 100),
    ];
    let heard = chain(vec![strummed(480)]).score(&short, [2 * Q]).notes();
    assert_eq!(heard, expected);

    // So a Latch behind it takes only the new chord, and Restart at Chord begins with it.
    let song = [60, 65, 62, 67].into_iter().enumerate();
    let song = song.map(|(i, key)| note(i as Ticks * BAR, (i as Ticks + 1) * BAR, key, 100));
    let song = music(song.collect());
    let last_bar = |strum, arp: &[(u16, i32)]| {
        let stages = vec![stage(Chord, &[(4256, strum)]), stage(Arpeggiator, arp)];
        let heard = chain(stages).score(&song, [6 * BAR]).notes();
        let heard = heard.iter().filter(|n| n.start / BAR == 3).map(|n| n.key);
        heard.collect::<Vec<_>>()
    };
    let mut latched = last_bar(40, &[(3005, 1)]);
    latched.sort_unstable();
    latched.dedup();
    assert_eq!(latched, [67, 71, 74]);
    let by_chord = last_bar(40, &[(4001, 5), (4002, 0)]);
    assert_eq!(by_chord[..2], [67, 71]);
}

#[test]
fn a_strum_changes_its_direction_with_the_beat() {
    let order = |bars: Bars, at: Ticks, direction| {
        let values = [(4256, 54), (4257, direction)];
        let mut chain = chain(vec![stage(Chord, &values)]);
        chain.bars = bars;
        let music = music(vec![note(at, at + Q, 60, 100)]);
        keys_of(&chain.score(&music, [at + 2 * Q]).notes())
    };
    let (up, down) = ([60, 64, 67], [67, 64, 60]);
    let four = Bars::default;
    assert_eq!(order(four(), 0, 0), up);
    assert_eq!(order(four(), 0, 1), down);
    assert_eq!(order(four(), 0, 2), up);
    assert_eq!(order(four(), Q / 2, 2), down);
    assert_eq!(order(four(), S, 3), down);
    // A little before the bar line it is the first stroke of the next bar.
    assert_eq!(order(four(), BAR - 154, 2), up);
    let mut seven = Bars::default();
    seven.set(0, TimeSignature::new(7, 8));
    assert_eq!(order(seven, 7 * Q / 2 - 154, 2), up);
}

#[test]
fn voices_leave_in_the_order_they_are_set() {
    let voices = stage(Chord, &[(3012, 12), (3013, 7)]);
    let arp = stage(Arpeggiator, &[(3000, 4)]);
    let heard = keyed(vec![voices, arp], 48, 100);
    assert_eq!(keys_of(&heard), [48, 60, 55, 48]);
}

#[test]
fn close_chords_move_twelve_semitones() {
    let song_of = |voicing| {
        let song = [60, 67, 69, 65, 60].into_iter();
        let chords = song.map(|key| {
            let stages = vec![
                stage(Chord, &[(4259, voicing)]),
                stage(Transposer, &[(4289, 1)]),
            ];
            keys_of(&keyed(stages, key, 100))
        });
        chords.collect::<Vec<_>>()
    };
    let way = |chords: &[Vec<u8>]| -> i32 {
        let pairs = chords.windows(2).flat_map(|w| w[0].iter().zip(&w[1]));
        pairs
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .sum()
    };
    assert_eq!(way(&song_of(0)), 52);
    let close = song_of(1);
    let expected = [
        [55, 60, 64],
        [55, 59, 62],
        [57, 60, 64],
        [57, 60, 65],
        [55, 60, 64],
    ];
    assert_eq!(close, expected);
    assert_eq!(way(&close), 12);
    let open = song_of(2);
    assert_eq!(open[..2], [[55, 64, 72], [55, 62, 71]]);
    assert_eq!(way(&open), 12);
    let bass = song_of(3);
    assert_eq!(bass[..2], [[48, 55, 60, 64], [43, 55, 59, 62]]);
    assert_eq!(song_of(4)[3], [53, 57, 65, 72]);
}

#[test]
fn a_tilted_chord_is_louder_at_the_top() {
    let mut values = FOUR.to_vec();
    values.push((4258, 30));
    let heard = keyed(vec![stage(Chord, &values)], 60, 100);
    let heard: Vec<_> = heard.iter().map(|n| (n.key, n.velocity)).collect();
    assert_eq!(heard, [(60, 70), (64, 90), (67, 110), (72, 127)]);
}

#[test]
fn keys_outside_the_two_borders_pass_unchanged() {
    for (effect, low, values) in [
        (Chord, 4261, vec![]),
        (Velocity, 4323, vec![(3031, 1)]),
        (NoteRepeater, 4356, vec![]),
        (Randomizer, 4388, vec![(3050, 24)]),
    ] {
        let passes = |least, most| {
            let mut values = values.clone();
            values.extend([(low, least), (low + 1, most)]);
            keyed(vec![stage(effect, &values)], 60, 100) == [note(0, Q, 60, 100)]
        };
        assert!(!passes(60, 60), "{effect:?}");
        assert!(passes(61, 127) && passes(0, 59) && passes(61, 59));
    }
}

fn moved(values: &[(u16, i32)], keys: impl IntoIterator<Item = u8>) -> Vec<Option<u8>> {
    let heard = keys.into_iter().map(|key| {
        let notes = keyed(vec![stage(Transposer, values)], key, 100);
        notes.first().map(|n| n.key)
    });
    heard.collect()
}

#[test]
fn notes_outside_the_scale_go_down_up_or_away() {
    let outside = |rule| moved(&[(3021, 1), (4288, rule)], 60..72);
    let down = [60, 60, 62, 62, 64, 65, 65, 67, 67, 69, 69, 71].map(Some);
    let up = [60, 62, 62, 64, 64, 65, 67, 67, 69, 69, 71, 71].map(Some);
    assert_eq!(outside(0), down);
    assert_eq!(outside(1), up);
    let kept = |key: u8| [0, 2, 4, 5, 7, 9, 11].contains(&(key % 12));
    let away: Vec<_> = (60..72).map(|key| kept(key).then_some(key)).collect();
    assert_eq!(outside(2), away);
}

#[test]
fn steps_go_along_the_scale() {
    let thirds = moved(&[(3021, 1), (4290, 2)], [60, 62, 64, 65, 67, 69, 71, 72]);
    assert_eq!(thirds, [64, 65, 67, 69, 71, 72, 74, 76].map(Some));
    let below = moved(&[(3021, 1), (3022, 2), (4290, -8)], [62, 64]);
    assert_eq!(below, [49, 50].map(Some));
    // Without a scale there are none.
    assert_eq!(moved(&[(4290, 2)], [60]), [Some(60)]);
}

#[test]
fn an_empty_scale_changes_nothing() {
    let mut values = vec![(4289, 2), (4290, 2), (3020, 1)];
    values.extend((4291..4303).map(|id| (id, 0)));
    for outside in 0..3 {
        values.push((4288, outside));
        assert_eq!(moved(&values, [60, 61]), [61, 62].map(Some));
    }
    // One tone alone is a scale, too.
    values.push((4293, 1));
    values.push((4288, 0));
    assert_eq!(moved(&values, [60]), [Some(86)]);
}

#[test]
fn triads_are_right_on_every_degree() {
    let right = |scale, tones: [u8; 7], outside| {
        let is_right = |i: usize| {
            let stages = vec![
                stage(Chord, &[]),
                stage(Transposer, &[(3021, scale), (4288, outside)]),
            ];
            let heard = keyed(stages, 60 + tones[i], 100);
            let triad = [0, 2, 4].map(|step| tones[(i + step) % 7]);
            heard.iter().all(|n| triad.contains(&(n.key % 12))) && heard.len() == 3
        };
        (0..7).filter(|i| is_right(*i)).count()
    };
    let (major, minor) = ([0, 2, 4, 5, 7, 9, 11], [0, 2, 3, 5, 7, 8, 10]);
    assert_eq!(right(1, major, 0), 7);
    assert_eq!(right(2, minor, 0), 7);
    assert_eq!(right(1, major, 1), 3);
}

#[test]
fn the_song_key_is_that_of_the_strike() {
    let minor = KeySignature::parse("A minor").unwrap();
    let flat = KeySignature::parse("Db major").unwrap();
    let chain = MidiChain::alone(Transposer, &[(4289, 1.), (3022, 5.)].into())
        .with_key_at(BAR, minor)
        .with_key_at(2 * BAR, flat);
    assert_eq!(chain.song_key(BAR - 1), KeySignature::default());
    assert_eq!(chain.song_key(BAR), minor);
    assert_eq!(chain.song_key(2 * BAR).tonic().to_string(), "Db");
    let notes = [0, BAR - 1, BAR].map(|at| note(at, at + 100, 61 + 12 * (at / BAR) as u8, 100));
    let heard = chain.score(&music(notes.to_vec()), [2 * BAR]).notes();
    assert_eq!(keys_of(&heard), [60, 60, 72]);
    // D sharp lies in E minor, and nobody has to choose Root for it.
    assert_eq!(moved(&[(4289, 1)], [63]), [Some(62)]);
}

#[test]
fn the_scale_is_the_set_of_tones_that_pass() {
    let scales = (0..7).map(|scale| (3021, scale));
    let more = (1..16).map(|more| (4289, more));
    for choice in scales.chain(more) {
        for root in 0..12 {
            // Own Notes begin at C whatever Root says, and Song Key where the song says.
            let mut values = vec![choice, (3022, root), (4288, 1)];
            values.extend(
                (0..12).map(|tone| (4291 + tone, i32::from((tone as i32 * 5 + root) % 3 == 0))),
            );
            let mut chain = chain(vec![stage(Transposer, &values)]);
            for key in ["C", "F# minor"] {
                chain.keys.set(0, Some(crate::KeySignature::parse(key)));
                let (from, tones) = chain.scale(0).unwrap();
                let passes = |tone: u8| {
                    chain.clone().plays(&[note(0, Q, tone + 60, 100)], Q)[0].key == tone + 60
                };
                for tone in 0..12 {
                    let is_in = tones >> ((tone + 12 - from) % 12) & 1 != 0;
                    assert_eq!(
                        passes(tone),
                        is_in || tones == 0,
                        "{values:?} {tone} in {key}"
                    );
                }
            }
        }
    }
    let minor = chain(vec![stage(Transposer, &[(3021, 2), (3022, 9)])]);
    assert_eq!(minor.scale(0), Some((9, 0b0101_1010_1101)));
    // Own Notes are counted from C, whatever Root says.
    let own = chain(vec![stage(Transposer, &[(4289, 2), (3022, 9)])]);
    assert_eq!(own.scale(0), Some((0, 0b1010_1011_0101)));
    assert_eq!(chain(vec![stage(Transposer, &[])]).scale(0), Some((0, 0)));
    assert_eq!(chain(vec![stage(Chord, &[])]).scale(0), None);
}

#[test]
fn touch_says_what_the_player_does() {
    for index in 0..Velocity.presets().len() {
        for track in [None, Some(-60.), Some(90.)] {
            let mut knobs: BTreeMap<_, _> = Velocity.preset(index).unwrap().into_iter().collect();
            knobs.extend(track.map(|track| (3034, track)));
            let chain = MidiChain::alone(Velocity, &knobs);
            for key in [0, 40, 60, 96, 127] {
                for velocity in 1..128 {
                    let heard = chain.clone().plays(&[note(0, Q, key, velocity)], Q)[0].velocity;
                    assert_eq!(
                        touch(&knobs, key, velocity),
                        heard,
                        "{index}, {track:?}, {key}"
                    );
                }
            }
        }
    }
    let above = [(3031, 90.), (4323, 60.)].into();
    assert_eq!([59, 60].map(|key| touch(&above, key, 20)), [20, 90]);
}

#[test]
fn a_chain_with_other_knobs_keeps_the_luck_of_its_place() {
    let knobs: BTreeMap<u16, f64> = [(3050, 24.), (3051, 90.)].into();
    let of = |ordinal| chain(vec![Stage::new(Randomizer, knobs.clone(), vec![], ordinal)]);
    let other = Stage::new(Randomizer, BTreeMap::new(), vec![], 1);
    let other = chain(vec![other]).with_knobs(&knobs);
    assert!(other == of(1) && other != of(0));
    let plays = |chain: MidiChain| chain.plays(&[note(0, Q, 60, 64)], Q);
    assert_ne!(plays(other), plays(of(0)));
}

#[test]
fn an_echo_row_ends_where_the_player_ends() {
    let presets = 0..NoteRepeater.presets().len();
    let of = |i| NoteRepeater.preset(i).unwrap().into_iter().collect();
    let mut rows: Vec<BTreeMap<u16, f64>> = presets.map(of).collect();
    rows.push([(3040, 16.), (3041, 11.), (4353, 50.)].into());
    rows.push([(3040, 16.), (3042, 0.), (4352, 40.)].into());
    for mut knobs in rows {
        knobs.insert(3043, 0.);
        let chain = MidiChain::alone(NoteRepeater, &knobs).letting_all();
        let key = knobs.get(&4357).map_or(60, |high| *high as u8);
        for velocity in [1, 30, 64, 100, 127] {
            let row = echo_row(&knobs, velocity);
            let played = chain
                .clone()
                .plays(&[note(0, 100, key, velocity)], 64 * BAR);
            let echoes: Vec<_> = played.iter().skip(1).map(|n| n.start).collect();
            assert_eq!(row.at[..row.count.into()], echoes, "{knobs:?} {velocity}");
            let repeats = knobs.get(&3040).map_or(3, |repeats| *repeats as u8);
            assert_eq!(
                row.end.is_none(),
                row.count == repeats,
                "{knobs:?} {velocity}"
            );
            assert!(row.at.is_sorted());
        }
    }
    let row = echo_row(&[(3040, 16.), (3041, 11.), (4353, 50.)].into(), 127);
    assert_eq!((row.count, row.end), (4, Some(EchoEnd::TooClose)));
    assert_eq!(row.at[..5], [1280, 1920, 2240, 2400, 2480]);
    let row = echo_row(&[(3040, 16.), (3042, 0.), (4352, 40.)].into(), 100);
    assert_eq!((row.count, row.end), (5, Some(EchoEnd::Silent)));
    assert_eq!(row.at[15], 16 * STEPS[4]);
}

/// The velocity behind the effect.
fn touched(values: &[(u16, i32)], velocity: u8) -> u8 {
    keyed(vec![stage(Velocity, values)], 60, velocity)[0].velocity
}

#[test]
fn the_neutral_curve_changes_nothing() {
    for velocity in 1..128 {
        assert_eq!(touched(&[], velocity), velocity);
    }
    let soft_to_loud = [1, 16, 32, 64, 96, 112, 127];
    for (id, value, expected) in [
        (4320, -40, [1, 8, 16, 39, 73, 97, 127]),
        (4320, 40, [1, 31, 55, 89, 112, 120, 127]),
        (4320, 100, [1, 122, 125, 126, 127, 127, 127]),
        (4321, 0, [80; 7]),
        (4321, 50, [41, 48, 56, 72, 88, 96, 104]),
        (4321, 150, [1, 1, 8, 56, 104, 127, 127]),
    ] {
        let heard = soft_to_loud.map(|velocity| touched(&[(id, value)], velocity));
        assert_eq!(heard, expected, "{id} at {value}");
    }
    // Louder in is never softer out.
    for curve in (-100..=100).step_by(10) {
        for dynamics in [0, 1, 50, 100, 199, 200] {
            let values = [(4320, curve), (4321, dynamics)];
            let heard: Vec<_> = (1..128).map(|v| touched(&values, v)).collect();
            assert!(heard.is_sorted() && heard.iter().all(|v| (1..128).contains(v)));
        }
    }
}

#[test]
fn an_echo_and_a_held_key_share_a_pitch_until_both_end() {
    let m = music(vec![note(0, 100, 60, 100), note(Q / 4, Q, 64, 100)]);
    let repeater = stage(NoteRepeater, &[(3040, 1), (3043, 4)]);
    let score = chain(vec![repeater]).score(&m, [2 * Q]);
    let shared: Vec<_> = score.notes().into_iter().filter(|n| n.key == 64).collect();
    assert_eq!(
        shared,
        [note(Q / 4, Q / 2, 64, 100), note(Q / 2, Q, 64, 85)]
    );
}

#[test]
fn echoes_fall_by_a_share() {
    let echoes = |values: &[(u16, i32)]| {
        let mut all = vec![(3043, 1)];
        all.extend(values);
        let music = music(vec![note(0, 100, 40, 100)]);
        let score = chain(vec![stage(NoteRepeater, &all)]).score(&music, [40 * Q]);
        score.notes()
    };
    let loudness = |notes: Vec<PlayNote>| notes.iter().map(|n| n.velocity).collect::<Vec<_>>();
    let heard = echoes(&[(3040, 8), (3042, 0), (4352, 80)]);
    assert_eq!(loudness(heard), [100, 80, 64, 51, 41, 33, 26, 21, 17]);
    let heard = echoes(&[(3040, 8), (3042, 0), (4353, 80)]);
    let starts: Vec<_> = heard.iter().map(|n| n.start).collect();
    let expected = [0, 7680, 13824, 18739, 22671, 25816, 28332, 30344, 31953];
    assert_eq!(starts, expected);
    // With a share, the row ends where nothing is left.
    let heard = echoes(&[(3040, 16), (4352, 50)]);
    assert_eq!(loudness(heard), [100, 35, 3]);
    // Chance leaves out single echoes, and never the note itself.
    let heard = |chance| -> Vec<Ticks> {
        let notes = echoes(&[(3040, 16), (3042, 0), (4354, chance)]);
        notes.iter().map(|n| n.start).collect()
    };
    assert_eq!(heard(0), [0]);
    let (some, more) = (heard(40), heard(70));
    assert!(some.len() > 1 && some.len() < more.len() && more.len() < 17);
    assert!(some.iter().all(|start| more.contains(start)));
}

#[test]
fn an_echo_comes_for_the_whole_chord_or_not_at_all() {
    let mut count = [0; 4];
    for bar in 1..=40 {
        // Three keys as a hand puts them down.
        let keys = [(60, -154), (64, 20), (67, 154)];
        let start = |key| {
            let at = keys.iter().find(|k| k.0 == key).unwrap().1;
            bar * BAR + at
        };
        let chord = keys.map(|(key, at)| note(bar * BAR + at, bar * BAR + 1000, key, 100));
        let score = chain(vec![preset(NoteRepeater, "Dub Luck")]);
        let heard = score.score(&music(chord.to_vec()), [(bar + 3) * BAR]);
        let heard = heard.notes();
        for n in 1..=8 {
            let echo = heard.iter().filter(|e| e.start - start(e.key) == n * 11520);
            count[echo.count()] += 1;
        }
    }
    assert_eq!((count[1], count[2]), (0, 0), "{count:?}");
    assert!((140..210).contains(&count[3]), "{count:?}");
}

/// In 0.2.13 an echo goes on at velocity 1, and the next effect can make it loud again.
#[test]
fn a_row_without_a_share_never_ends_early() {
    let echoes = stage(NoteRepeater, &[(3040, 16)]);
    let alone = keyed(vec![echoes.clone()], 60, 100);
    let velocities: Vec<_> = alone.iter().map(|n| n.velocity).collect();
    assert_eq!(velocities[..7], [100, 85, 70, 55, 40, 25, 10]);
    assert_eq!(velocities[7..], [1; 10]);
    for (behind, velocity) in [((3031, 100), 100), ((3032, 60), 60)] {
        let heard = keyed(vec![echoes.clone(), stage(Velocity, &[behind])], 60, 100);
        assert_eq!((heard.len(), heard[16].velocity), (17, velocity));
    }
}

#[test]
fn too_many_echoes_never_silence_a_track() {
    for (hits, repeats, interval) in [(4, 8, 3), (1, 16, 1), (4, 16, 1)] {
        let mut arp = drawn("C");
        arp.extend(lane(StepLane::Hits, &[hits]));
        arp.push((4005, 1));
        let repeater = [(3040, repeats), (3041, interval), (3042, 0)];
        let chords = (0..6).flat_map(|bar| {
            let bar = bar * BAR;
            [60, 64, 67, 71].map(|key| note(bar, bar + BAR, key, 100))
        });
        let music = music(chords.collect());
        let dry = chain(vec![stage(Arpeggiator, &arp)]).score(&music, [12 * BAR]);
        let stages = vec![stage(Arpeggiator, &arp), stage(NoteRepeater, &repeater)];
        let wet = chain(stages).score(&music, [12 * BAR]);
        let mut player = MidiPlayer::default();
        let mut sounding = 0u128;
        let mut struck = std::collections::BTreeSet::new();
        player.run(&wet, 12 * BAR + 1, true, &[], |at, key, velocity| {
            sounding &= !(1 << key);
            if velocity != 0 {
                sounding |= 1 << key;
                struck.insert((at, key));
            }
        });
        assert_eq!((sounding, player.keys.owed, player.waiting()), (0, 0, 0));
        for n in dry.notes() {
            assert!(struck.contains(&(n.start, n.key)), "{hits} hits lost {n:?}");
        }
    }
}

/// The echoes come first, and each of them becomes a chord later.
#[test]
fn a_chord_behind_many_echoes_does_not_silence_a_track() {
    let ten = [36, 43, 48, 52, 55, 60, 64, 67, 72, 76];
    let keys = (0..32).flat_map(|i| ten.map(|key| note(i * Q / 2, i * Q / 2 + 7580, key, 100)));
    let keys = music(keys.collect());
    let built = |interval, strum| {
        let echoes = [(3040, 16), (3041, interval), (3042, 0)];
        let six = [(3014, 12), (3015, 16), (3016, 19), (4256, strum)];
        vec![stage(NoteRepeater, &echoes), stage(Chord, &six)]
    };
    for stages in [
        built(7, 0),
        built(7, 480),
        built(10, 0),
        built(10, 960),
        vec![
            preset(NoteRepeater, "Dropped Ball"),
            preset(Chord, "Slow Harp"),
        ],
    ] {
        let score = chain(stages).score(&keys, [4 * BAR]);
        let mut player = MidiPlayer::default();
        let mut most = 0;
        for step in 0..4 * BAR / 240 {
            player.run(&score, step * 240 + 1, true, &[], |_, _, _| {});
            most = most.max(player.waiting());
            // Too much at once lets go of everything.
            assert_ne!(player.waiting(), 0, "silent at {step} after {most} edges");
        }
        println!("at most {most} edges wait");
    }
}

/// A knob that somebody turns makes it anew each time.
#[test]
fn a_prepared_song_is_small_also_with_many_echoes() {
    let chords = (0..128)
        .flat_map(|i| [48, 55, 60, 64].map(|key| note(i * Q / 2, i * Q / 2 + 7000, key, 100)));
    let stages = vec![
        preset(Chord, "Slow Harp"),
        preset(NoteRepeater, "Dropped Ball"),
    ];
    let score = chain(stages).score(&music(chords.collect()), [16 * BAR]);
    let events = score.notes().len() * 2;
    assert!(events > 20_000, "{events}");
    // An event has 48 bytes itself.
    assert!(score.kept() < 200 * events, "{} bytes", score.kept());
}

/// The delay of a note of the Randomizer that is struck there, in shown ticks.
fn late(values: &[(u16, i32)], at: Ticks, key: u8) -> i64 {
    let score = chain(vec![stage(Randomizer, values)]);
    let v = playback::Voice {
        start: at,
        velocity: 100,
        ..Default::default()
    };
    let (_, _, delay) = score.stages[0].shaken(&score, key, v).unwrap();
    delay / crate::TICKS_PER_SHOWN_TICK
}

#[test]
fn human_errors_are_connected() {
    let values = [(3051, 0), (4385, 10)];
    let errors: Vec<_> = (0..8192)
        .map(|i| (late(&values, i * S, 60) - 20) as f64)
        .collect();
    let mean = |values: &mut dyn Iterator<Item = f64>| {
        let (sum, count) = values.fold((0., 0.), |(sum, n), v| (sum + v, n + 1.));
        sum / count
    };
    let middle = mean(&mut errors.iter().copied());
    let spread = mean(&mut errors.iter().map(|e| (e - middle).powi(2)));
    let next = errors.windows(2).map(|w| (w[0] - middle) * (w[1] - middle));
    let connected = mean(&mut { next }) / spread;
    assert!((9.7..10.7).contains(&spread.sqrt()), "{}", spread.sqrt());
    assert!((0.55..0.7).contains(&connected), "{connected}");
    assert!(errors.iter().all(|e| (-20. ..=20.).contains(e)));
}

#[test]
fn a_played_chord_stays_together() {
    // Three keys within 5 ms around a line get nearly the same error.
    let values = [(3051, 0), (4385, 10)];
    for line in [2 * BAR, BAR, Q, S] {
        let mut sum = 0.;
        let count = 400;
        for i in 1..=count {
            let keys = [(60, -154), (64, 20), (67, 154)];
            let late = keys.map(|(key, off)| late(&values, i * line + off, key) as f64);
            let middle = late.iter().sum::<f64>() / 3.;
            let spread = late.iter().map(|l| (l - middle).powi(2)).sum::<f64>() / 3.;
            sum += spread.sqrt();
        }
        let spread = sum / count as f64;
        assert!((1.3..2.5).contains(&spread), "{spread} on lines of {line}");
    }
}

#[test]
fn chance_repeats_with_its_bars() {
    let play = |every| {
        let values = [
            (4384, 60),
            (3050, 5),
            (3052, 40),
            (4385, 8),
            (4386, 9),
            (4387, every),
        ];
        let notes = (0..64).map(|i| note(i * S, i * S + 1000, 60, 100));
        let score = chain(vec![stage(Randomizer, &values)]).score(&music(notes.collect()), []);
        score.notes()
    };
    let bars = |notes: &[PlayNote], from: Ticks| -> Vec<_> {
        let (from, until) = (from * BAR, (from + 2) * BAR);
        let notes = notes.iter().filter(|n| (from..until).contains(&n.start));
        notes
            .map(|n| (n.start - from, n.end - from, n.key, n.velocity))
            .collect()
    };
    let two = play(2);
    assert_eq!(bars(&two, 0), bars(&two, 2));
    assert!(bars(&two, 0).len() > 10 && bars(&two, 0).len() < 30);
    let never = play(0);
    assert_ne!(bars(&never, 0), bars(&never, 2));
}

/// Some chains that nobody would build, with drawn steps and with curves on a few numbers, and
/// something to play for two bars.
fn strange_scores(count: usize) -> impl Iterator<Item = MidiScore> {
    let mut rng = crate::demo::SplitMix64(11);
    std::iter::repeat_with(move || {
        let mut between = |from: i32, to: i32| from + rng.below((to - from + 1) as u64) as i32;
        let mut stages = Vec::new();
        for _ in 0..between(1, 4) {
            let effect = MidiEffect::ALL[between(0, 5) as usize];
            let mut knobs = BTreeMap::new();
            let mut curves = Vec::new();
            for (index, knob) in effect.knobs().iter().enumerate() {
                match between(0, 9) {
                    0..=4 => {}
                    9 => {
                        let mut point = |tick| (tick, f64::from(between(0, 100)) / 100.);
                        let points = [point(0), point(BAR), point(2 * BAR)];
                        let curve = Curve::new(crate::Motion::Straight, points);
                        curves.push((index, curve.unwrap()));
                    }
                    _ => drop(knobs.insert(knob.id, between(knob.min, knob.max).into())),
                }
            }
            if effect == Arpeggiator && between(0, 1) == 1 {
                for lane in StepLane::ALL {
                    for step in 0..between(0, 1) as usize * MIDI_STEPS {
                        let value = between(*lane.range().start(), *lane.range().end());
                        knobs.insert(lane.id(step), value.into());
                    }
                }
            }
            stages.push(Stage::new(effect, knobs, curves, 0));
        }
        let notes = (0..between(1, 8)).map(|_| {
            let start = between(0, 2 * BAR as i32 - 2);
            let end = between(start + 1, 2 * BAR as i32);
            let (key, velocity) = (between(0, 127) as u8, between(1, 127) as u8);
            note(start.into(), end.into(), key, velocity)
        });
        let notes = notes.collect();
        chain(stages).score(&music(notes), [2 * BAR])
    })
    .take(count)
}

/// What a player plays from here on, in blocks of this size.
fn heard(score: &MidiScore, from: Ticks, block: Ticks) -> Vec<(Ticks, u8, u8)> {
    let mut player = MidiPlayer::default();
    player.seek(score, from);
    let mut all = Vec::new();
    let mut at = from;
    while at < 2 * BAR {
        at = (at + block).min(2 * BAR);
        player.run(score, at, true, &[], |t, key, velocity| {
            all.push((t, key, velocity))
        });
    }
    // Everything ends, also the longest echo.
    let mut sounding = 0u128;
    let mut hear = |key: u8, velocity| {
        sounding = sounding & !(1 << key) | u128::from(velocity != 0) << key;
    };
    all.iter().for_each(|e| hear(e.1, e.2));
    player.run(score, 400 * BAR, true, &[], |_, key, velocity| {
        hear(key, velocity)
    });
    assert!(sounding == 0 && player.is_idle(), "something goes on");
    all
}

/// The same as notes, without what is over by `from`.
fn notes_from(from: Ticks, events: &[(Ticks, u8, u8)]) -> Vec<(Ticks, Ticks, u8, u8)> {
    let mut held = [None; 128];
    let mut notes = Vec::new();
    let ends = (0..128).map(|key| (2 * BAR, key, 0));
    for (at, key, velocity) in events.iter().copied().chain(ends) {
        let next = (velocity != 0).then_some((at, velocity));
        if let Some((start, velocity)) = std::mem::replace(&mut held[usize::from(key)], next)
            && at > from.max(start)
        {
            notes.push((start.max(from), at, key, velocity));
        }
    }
    notes.sort_unstable();
    notes
}

#[test]
fn every_chain_plays_the_same_in_all_blocks_and_after_a_jump() {
    let mut jump = crate::demo::SplitMix64(7);
    let mut strikes = 0;
    for (i, score) in strange_scores(300).enumerate() {
        let whole = heard(&score, 0, 2 * BAR);
        strikes += whole.iter().filter(|e| e.2 != 0).count();
        for block in [1, 7, 64, 1024] {
            // One tick at a time takes long.
            if block > 1 || i % 40 == 0 {
                assert!(
                    whole == heard(&score, 0, block),
                    "chain {i}, blocks of {block}"
                );
            }
        }
        for _ in 0..2 {
            let from = jump.below(2 * BAR as u64) as Ticks;
            let late = notes_from(from, &heard(&score, from, 960));
            assert_eq!(late, notes_from(from, &whole), "chain {i} from {from}");
        }
    }
    assert!(strikes > 3000, "{strikes} strikes");
}

/// What a player has struck and not let go again.
#[derive(Default)]
struct Sounding(u128);

impl Sounding {
    fn hear(&mut self, key: u8, velocity: u8) {
        self.0 = self.0 & !(1 << key) | u128::from(velocity != 0) << key;
    }
}

/// Somebody holds keys while the song jumps, also before the last string of a strum has come.
#[test]
fn what_is_played_live_ends_after_every_jump() {
    let mut rng = crate::demo::SplitMix64(23);
    let mut between = |from: Ticks, to: Ticks| from + rng.below((to - from) as u64) as Ticks;
    for (i, score) in strange_scores(600).enumerate() {
        let mut player = MidiPlayer::default();
        let mut sounding = Sounding::default();
        let mut at = 20 * BAR;
        player.position(&score, at, true, None, 0);
        for _ in 0..3 {
            let keys = [between(0, 128) as u8, between(0, 128) as u8];
            let down = keys.map(|key| press(at, key, 100));
            let next = at + between(1, Q);
            player.run(&score, next, true, &down, |_, k, v| sounding.hear(k, v));
            let to = between(0, 40 * BAR);
            player.position(&score, to, true, Some(next), sounding.0);
            let next = to + between(1, Q);
            player.run(&score, next, true, &[], |_, k, v| sounding.hear(k, v));
            let up = keys.map(|key| press(next, key, 0));
            at = next + between(1, Q);
            player.run(&score, at, true, &up, |_, k, v| sounding.hear(k, v));
        }
        // Latch holds what it has, and the echoes of a long key can be far away.
        let is_latch = |s: &Stage| {
            s.effect == Arpeggiator && (0..200).any(|bar| s.value(arp::LATCH, bar * BAR) != 0)
        };
        if score.chain().stages.iter().any(is_latch) {
            continue;
        }
        let end = 200 * BAR;
        player.run(&score, end, true, &[], |_, k, v| sounding.hear(k, v));
        assert_eq!(sounding.0, 0, "chain {i} hangs");
    }
}

/// The keys that are down after these events, in the order in which they were struck.
fn held_after(live: &[(Ticks, MidiInput)]) -> Vec<(u8, u8)> {
    let mut held = Vec::new();
    for &(_, event) in live {
        if let MidiInput::Key { key, velocity } = event {
            held.retain(|(other, _)| *other != key);
            if velocity != 0 {
                held.push((key, velocity));
            }
        }
    }
    held
}

/// What one hears of these keys if somebody turns a knob at these ticks that changes nothing.
fn turned(
    score: &MidiScore,
    live: &[(Ticks, MidiInput)],
    (from, end): (Ticks, Ticks),
    turns: &[Ticks],
) -> Vec<(Ticks, u8, u8)> {
    let mut player = MidiPlayer::default();
    player.position(score, from, true, None, 0);
    let mut sounding = Sounding::default();
    let mut all = Vec::new();
    let mut hear = |tick, key, velocity| {
        sounding.hear(key, velocity);
        all.push((tick, key, velocity));
        sounding.0
    };
    let mut down = 0;
    let mut done = 0;
    for &at in turns {
        let before = live.partition_point(|event| event.0 < at);
        let now = &live[done..before];
        player.run(score, at, true, now, |t, k, v| down = hear(t, k, v));
        // Another chain needs another player. It gets the keys that are down once more.
        let mut next = MidiPlayer::default();
        next.carry_on(score, &player, score);
        next.position(score, at, true, None, down);
        let held = held_after(&live[..before]).into_iter();
        let again = held.map(|(key, velocity)| (at, MidiInput::Again { key, velocity }));
        let mut again: Vec<_> = again.collect();
        done = live.partition_point(|event| event.0 <= at);
        again.extend(&live[before..done]);
        next.run(score, at + 1, true, &again, |t, k, v| down = hear(t, k, v));
        player = next;
    }
    player.run(score, end, true, &live[done..], |t, k, v| {
        hear(t, k, v);
    });
    all.sort_unstable();
    all
}

#[test]
fn held_keys_go_on_when_a_knob_turns() {
    let mut rng = crate::demo::SplitMix64(31);
    let mut between = |from: Ticks, to: Ticks| from + rng.below((to - from) as u64) as Ticks;
    let mut count = 0;
    for (i, score) in strange_scores(600).enumerate() {
        // A replacement player cannot keep an arpeggio's scheduled steps.
        if score.has_arp() {
            continue;
        }
        // Before the region begins.
        let (from, end) = (-8 * BAR, -BAR);
        let mut live = Vec::new();
        for third in 0..3 {
            let (down, key) = (between(from, from + Q), 3 * between(0, 42) as u8 + third);
            let up = between(from + 3 * BAR, from + 4 * BAR);
            live.extend([press(down, key, 100), press(up, key, 0)]);
        }
        live.sort_by_key(|event| event.0);
        let mut turns = [0; 4].map(|_| between(from, from + 3 * BAR)).to_vec();
        turns.sort_unstable();
        turns.dedup();
        let heard = turned(&score, &live, (from, end), &turns);
        let plain = turned(&score, &live, (from, end), &[]);
        assert_eq!(heard, plain, "chain {i}, turned at {turns:?}");
        count += plain.len();
    }
    assert!(count > 1000, "{count}");
}

#[test]
fn a_release_keeps_the_pitch_and_delay_of_its_strike_after_an_edit() {
    for (effect, old, new) in [
        (Chord, &[(4256, 480)][..], &[(3012, 3)][..]),
        (Transposer, &[(3020, 12)][..], &[(3020, -12)][..]),
        (Randomizer, &[(3052, 960)][..], &[(4384, 0)][..]),
        (
            NoteRepeater,
            &[(3043, 4), (4353, 80)][..],
            &[(3043, -4), (4353, 130)][..],
        ),
    ] {
        let score = |knobs| chain(vec![stage(effect, knobs)]).score(&Performance::default(), []);
        let old = score(old);
        let new = score(new);
        let hear = |after: &MidiScore| {
            let mut player = MidiPlayer::default();
            let mut heard = Vec::new();
            let mut emit = |at, key, velocity| heard.push((at, key, velocity));
            player.run(
                &old,
                Q / 32,
                false,
                &[press(0, 60, 100), press(0, 64, 100)],
                &mut emit,
            );
            player.run(
                after,
                2 * Q,
                false,
                &[press(Q / 16, 60, 0), press(Q / 8, 64, 0)],
                emit,
            );
            heard
        };
        let before = hear(&old);
        assert!(before.iter().any(|&(_, _, velocity)| velocity == 0));
        assert_eq!(hear(&new), before, "{effect:?}");
    }
}

#[test]
fn the_lights_say_when_a_chord_begins_and_restore_it_after_a_seek() {
    let chain = chain(vec![stage(Velocity, &[]), stage(Arpeggiator, &[])]);
    let notes = vec![
        note(S, 5 * S, 60, 100),
        note(2 * S, 7 * S, 64, 100),
        note(8 * S, 4 * Q, 67, 100),
    ];
    let score = chain.score(&music(notes), [4 * Q]);
    let lights = MidiLights::default();
    let mut player = MidiPlayer::default();
    let mut cursor = 0;
    let mut seen = |player: &mut MidiPlayer, until| {
        player.run_lit(&score, until, true, &[], Some(&lights), |_, _, _| {});
        let mut all = Vec::new();
        lights.read(&mut cursor, |light| all.push(light));
        all
    };
    let begins = |tick| MidiLight {
        tick,
        passed: 1,
        kind: MidiLightKind::Begins,
    };
    let input = |tick, key| MidiLight {
        tick,
        passed: 1,
        kind: MidiLightKind::Note { key, velocity: 100 },
    };
    let played = seen(&mut player, 9 * S);
    let beginnings: Vec<_> = played
        .iter()
        .copied()
        .filter(|light| light.kind == MidiLightKind::Begins)
        .collect();
    assert_eq!(beginnings, [begins(S), begins(8 * S)]);
    assert!(
        played
            .windows(2)
            .any(|pair| pair == [begins(S), input(S, 60)])
    );
    assert!(
        played
            .windows(2)
            .any(|pair| pair == [begins(8 * S), input(8 * S, 67)])
    );

    let seek = 6 * S + 1;
    player.seek(&score, seek);
    let jumped = seen(&mut player, seek + 1);
    let clear = MidiLight {
        tick: seek,
        passed: 0,
        kind: MidiLightKind::Clear,
    };
    assert_eq!(jumped[..2], [clear, begins(S)]);
    let held = MidiLight {
        kind: MidiLightKind::Again {
            key: 64,
            velocity: 100,
        },
        ..input(2 * S, 64)
    };
    assert!(jumped.contains(&held));
}

#[test]
fn the_lights_keep_the_chord_of_carried_keys() {
    let score =
        chain(vec![stage(Arpeggiator, &[(4001, arp::CHORD)])]).score(&music(Vec::new()), [BAR]);
    let at = 2 * S - 1;
    let mut old = MidiPlayer::default();
    old.run(&score, at, false, &[press(S, 60, 100)], |_, _, _| {});

    let mut player = MidiPlayer::default();
    player.carry_on(&score, &old, &score);
    player.position(&score, at, false, None, old.live_output(&score));
    let again = [(
        at,
        MidiInput::Again {
            key: 60,
            velocity: 100,
        },
    )];
    let lights = MidiLights::default();
    player.run_lit(&score, at + 1, false, &again, Some(&lights), |_, _, _| {});
    let mut seen = Vec::new();
    lights.read(&mut 0, |light| {
        seen.push((light.tick, light.passed, light.kind));
    });
    assert_eq!(
        seen,
        [
            (at, 0, MidiLightKind::Clear),
            (S, 0, MidiLightKind::Begins),
            (
                at,
                0,
                MidiLightKind::Again {
                    key: 60,
                    velocity: 100,
                },
            ),
        ]
    );
}

#[test]
fn a_light_comes_out_as_it_went_in() {
    for tick in [-300, 0, 1, 61440 * 3000, (1 << 39) - 1] {
        for (passed, kind) in [
            (0, MidiLightKind::Step(0)),
            (0, MidiLightKind::Clear),
            (0, MidiLightKind::RegionEnd),
            (3, MidiLightKind::Begins),
            (7, MidiLightKind::Step(MIDI_STEPS - 1)),
            (
                8,
                MidiLightKind::Note {
                    key: 127,
                    velocity: 127,
                },
            ),
            (
                3,
                MidiLightKind::Note {
                    key: 0,
                    velocity: 0,
                },
            ),
            (
                8,
                MidiLightKind::Again {
                    key: 127,
                    velocity: 127,
                },
            ),
        ] {
            let lights = MidiLights::default();
            let light = MidiLight { tick, passed, kind };
            lights.show(light);
            let mut seen = Vec::new();
            lights.read(&mut 0, |light| seen.push(light));
            assert_eq!(seen, [light]);
        }
    }
}

/// Each window reads for itself, and one that opens late begins with what comes then.
#[test]
fn two_windows_read_every_strike() {
    let score = chain(vec![
        stage(Transposer, &[(3020, 12)]),
        stage(Arpeggiator, &drawn("x.")),
    ]);
    let score = score.score(&music(held_chord(2 * BAR).to_vec()), [2 * BAR]);
    let lights = MidiLights::default();
    let mut player = MidiPlayer::default();
    let (mut often, mut seldom, mut late) = (0, 0, 0);
    let mut seen = [vec![], vec![], vec![]];
    let mut heard = Vec::new();
    for beat in 1..=8 {
        player.run_lit(&score, beat * Q, true, &[], Some(&lights), |at, key, v| {
            heard.push((at, key, v));
        });
        lights.read(&mut often, |light| seen[0].push(light));
        if beat % 2 == 0 {
            lights.read(&mut seldom, |light| seen[1].push(light));
        }
        match beat {
            4 => late = lights.now(),
            8 => lights.read(&mut late, |light| seen[2].push(light)),
            _ => {}
        }
    }
    assert_eq!(seen[0], seen[1]);
    let beginnings: Vec<_> = seen[0]
        .iter()
        .copied()
        .filter(|light| light.kind == MidiLightKind::Begins)
        .collect();
    assert_eq!(
        beginnings,
        [MidiLight {
            tick: 0,
            passed: 1,
            kind: MidiLightKind::Begins,
        }]
    );
    let is_late = |light: &&MidiLight| light.tick >= BAR;
    assert!(seen[0].iter().filter(is_late).eq(&seen[2]));
    let notes = |passed| {
        let notes = seen[0].iter().filter(move |light| light.passed == passed);
        notes.filter_map(|light| match light.kind {
            MidiLightKind::Note { key, velocity } => Some((light.tick, key, velocity)),
            _ => None,
        })
    };
    // What goes in, what the first one makes of it, and what one hears.
    assert_eq!(
        notes(0).take(3).map(|n| n.1).collect::<Vec<_>>(),
        [60, 64, 67]
    );
    assert_eq!(
        notes(1).take(3).map(|n| n.1).collect::<Vec<_>>(),
        [72, 76, 79]
    );
    assert_eq!(notes(2).collect::<Vec<_>>(), heard);
    let steps = seen[0].iter().filter_map(|light| match light.kind {
        MidiLightKind::Step(step) => Some((light.tick, light.passed, step)),
        _ => None,
    });
    let expected = (0..32).map(|i| (i * S, 1, i as usize % 16));
    assert_eq!(steps.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
}

#[test]
fn a_cursor_of_other_lights_reads_all_of_these() {
    let light = |tick| MidiLight {
        tick,
        passed: 1,
        kind: MidiLightKind::Step(3),
    };
    let [old, new] = [3, 5].map(|count| {
        let lights = MidiLights::default();
        (0..count).for_each(|tick| lights.show(light(tick)));
        lights
    });
    for (from, to, count) in [(&old, &new, 5), (&new, &old, 3)] {
        let mut cursor = from.now();
        assert!(from.knows(cursor) && !to.knows(cursor));
        let mut seen = Vec::new();
        to.read(&mut cursor, |light| seen.push(light.tick));
        assert_eq!(seen, (0..count).collect::<Vec<_>>());
        assert_eq!(cursor, to.now());
    }
}

/// A window that was away forgets the lights it saw before the gap.
#[test]
fn old_lights_are_left_out() {
    let lights = MidiLights::default();
    let light = |tick| MidiLight {
        tick,
        passed: 1,
        kind: MidiLightKind::Step(3),
    };
    let mut cursor = 0;
    (0..1000).for_each(|tick| lights.show(light(tick)));
    let mut seen = Vec::new();
    lights.read(&mut cursor, |light| seen.push(light));
    let clear = MidiLight {
        tick: 745,
        passed: 0,
        kind: MidiLightKind::Clear,
    };
    let expected: Vec<_> = [clear].into_iter().chain((745..1000).map(light)).collect();
    assert_eq!(seen, expected);
    lights.read(&mut cursor, |_| panic!("nothing is new"));
}

#[test]
fn lights_overwritten_during_a_read_are_cleared_before_the_next_light() {
    let light = |tick| MidiLight {
        tick,
        passed: 1,
        kind: MidiLightKind::Step(3),
    };
    let clear = |tick| MidiLight {
        tick,
        passed: 0,
        kind: MidiLightKind::Clear,
    };
    for written in [259, 261] {
        let lights = MidiLights::default();
        let first = lights.now();
        (0..6).for_each(|tick| lights.show(light(tick)));
        let mut cursor = first;
        let mut seen = Vec::new();
        lights.read(&mut cursor, |event| {
            seen.push(event);
            if event == light(0) {
                (6..written).for_each(|tick| lights.show(light(tick)));
            }
        });
        if written == 259 {
            assert_eq!(seen, [light(0), clear(4), light(4), light(5)]);
            assert_eq!(cursor, first + 6);
        } else {
            assert_eq!(seen, [light(0)]);
            assert_eq!(cursor, first + 1);
            seen.clear();
            lights.read(&mut cursor, |event| seen.push(event));
            assert_eq!(seen[..2], [clear(6), light(6)]);
        }
    }
}

/// No window shows a key as held whose release never comes.
#[test]
fn after_a_stop_or_a_jump_the_lights_say_what_sounds() {
    let score = chain(vec![stage(Transposer, &[(3020, 12)])]);
    let score = score.score(&music(held_chord(BAR).to_vec()), [BAR]);
    let lights = MidiLights::default();
    let mut player = MidiPlayer::default();
    let mut cursor = 0;
    let mut held = Vec::new();
    let mut is_end = false;
    // How many lights have come, and what a window shows after them.
    let mut seen = |player: &mut MidiPlayer, until, playing| {
        player.run_lit(&score, until, playing, &[], Some(&lights), |_, _, _| {});
        let mut count = 0;
        lights.read(&mut cursor, |light| {
            count += 1;
            match light.kind {
                MidiLightKind::Clear | MidiLightKind::RegionEnd => {
                    is_end = light.kind == MidiLightKind::RegionEnd;
                    held.clear();
                }
                MidiLightKind::Note { key, velocity } | MidiLightKind::Again { key, velocity }
                    if velocity != 0 =>
                {
                    held.push((light.passed, key));
                }
                MidiLightKind::Note { key, .. } => {
                    held.retain(|note| *note != (light.passed, key));
                }
                _ => {}
            }
        });
        held.sort_unstable();
        (count, held.clone())
    };
    let chord = vec![(0, 60), (0, 64), (0, 67), (1, 72), (1, 76), (1, 79)];
    assert_eq!(seen(&mut player, Q, true), (7, chord.clone()));
    // The song goes on, and nothing is new.
    assert_eq!(seen(&mut player, 2 * Q, true), (0, chord.clone()));
    let sounding = player.live_output(&score);
    player.position(&score, 3 * Q, true, Some(2 * Q), sounding);
    assert_eq!(seen(&mut player, 3 * Q + 9, true), (7, chord.clone()));
    player.position(&score, 0, false, Some(3 * Q + 9), sounding);
    assert_eq!(seen(&mut player, 9, false), (1, vec![]));
    // A region ends without a release.
    player.position(&score, Q, true, Some(9), sounding);
    assert_eq!(seen(&mut player, BAR, true), (7, chord));
    assert_eq!(seen(&mut player, BAR + 1, true), (1, vec![]));
    assert!(is_end, "the player has not stopped or jumped");
}

#[test]
fn seeking_into_a_note_and_its_echo_shows_when_each_began() {
    let repeater = stage(NoteRepeater, &[(3040, 1), (3043, 1)]);
    let score = chain(vec![repeater]).score(&music(vec![note(Q, 2 * Q, 60, 100)]), [BAR]);
    let lights = MidiLights::default();
    let mut player = MidiPlayer::default();
    let seek = 7 * Q / 4;
    player.seek(&score, seek);
    player.run_lit(&score, seek + 1, true, &[], Some(&lights), |_, _, _| {});

    let mut seen = Vec::new();
    lights.read(&mut 0, |light| seen.push(light));
    let lit = |tick, passed, key, velocity| MidiLight {
        tick,
        passed,
        kind: MidiLightKind::Again { key, velocity },
    };
    assert_eq!(
        seen,
        [
            MidiLight {
                tick: seek,
                passed: 0,
                kind: MidiLightKind::Clear,
            },
            lit(Q, 0, 60, 100),
            lit(Q, 1, 60, 100),
            lit(Q + Q / 2, 1, 61, 85),
        ]
    );
}

#[test]
fn the_lights_hold_a_key_until_both_owners_release_it() {
    for (region_up, keyboard_up) in [(Q / 2, Q), (Q, Q / 2)] {
        let region = music(vec![note(0, region_up, 60, 100)]);
        let score = chain(vec![stage(Velocity, &[])]).score(&region, [2 * Q]);
        let lights = MidiLights::default();
        let live = [press(Q / 4, 60, 100), press(keyboard_up, 60, 0)];
        MidiPlayer::default().run_lit(&score, Q + 1, true, &live, Some(&lights), |_, _, _| {});
        let mut releases = Vec::new();
        lights.read(&mut 0, |light| {
            if light.kind
                == (MidiLightKind::Note {
                    key: 60,
                    velocity: 0,
                })
            {
                releases.push((light.tick, light.passed));
            }
        });
        assert_eq!(releases, [(Q, 0), (Q, 1)]);
    }
}

fn loaded(effect: MidiEffect, index: usize) -> Stage {
    let fields = effect.preset(index).unwrap().into_iter().collect();
    Stage::new(effect, fields, Vec::new(), 0)
}

fn preset(effect: MidiEffect, name: &str) -> Stage {
    let mut names = effect.presets().iter().map(|preset| preset.name);
    loaded(effect, names.position(|n| n == name).unwrap())
}

/// What a person would try a preset with: two bars of chords, or single strokes on a key that the
/// preset does not leave alone.
fn tried(effect: MidiEffect, preset: &MidiPreset, velocity: u8) -> (Vec<PlayNote>, Ticks) {
    if effect == Arpeggiator {
        let bars = [[60, 64, 67, 71], [57, 60, 64, 69]].into_iter().enumerate();
        let notes = bars.flat_map(|(bar, keys)| {
            let start = bar as Ticks * BAR;
            keys.map(|key| note(start, start + BAR, key, velocity))
        });
        return (notes.collect(), 2 * BAR);
    }
    let key = match preset.name {
        "Snare Roll" => 38,
        "Hat Doubles" | "Living Hi-Hat" => 42,
        "Left-Hand Chords" => 48,
        _ => 60,
    };
    let (count, apart) = match effect {
        Randomizer => (512, Q / 4),
        _ => (1, 5 * BAR),
    };
    let strokes = (0..count).map(|i| note(i * apart, i * apart + 600, key, velocity));
    (strokes.collect(), count * apart + BAR)
}

/// The number of strikes, their mean, lowest and highest velocity and the lowest and highest key.
fn measured(effect: MidiEffect, index: usize, velocity: u8) -> [usize; 6] {
    let (notes, end) = tried(effect, &effect.presets()[index], velocity);
    let played = chain(vec![loaded(effect, index)]).score(&music(notes), [end]);
    let played = played.notes();
    let count = played.len().max(1);
    let velocities = played.iter().map(|n| usize::from(n.velocity));
    let keys = played.iter().map(|n| usize::from(n.key));
    [
        played.len(),
        (velocities.clone().sum::<usize>() + count / 2) / count,
        velocities.clone().min().unwrap_or(0),
        velocities.max().unwrap_or(0),
        keys.clone().min().unwrap_or(0),
        keys.max().unwrap_or(0),
    ]
}

#[test]
fn every_preset_names_every_number() {
    for effect in MidiEffect::ALL {
        let mut names = std::collections::BTreeSet::new();
        let mut contents = std::collections::BTreeSet::new();
        for (index, preset) in effect.presets().iter().enumerate() {
            let name = preset.name;
            assert!(names.insert(name), "two are called {name}");
            assert!(preset.good_for.len() > 3, "{name} says nothing");
            let fields: BTreeMap<_, _> = effect.preset(index).unwrap().into_iter().collect();
            for knob in effect.knobs() {
                // The key of the song belongs to whoever chose it.
                let value = fields.get(&knob.id);
                assert_eq!(value.is_none(), knob.id == 3022, "{name}: {}", knob.name);
                let range = f64::from(knob.min)..=f64::from(knob.max);
                assert!(value.is_none_or(|v| range.contains(v)), "{name}");
            }
            let steps = fields.keys().filter(|id| StepLane::of(**id).is_some());
            let expected = if effect == Arpeggiator { 6 * 32 } else { 0 };
            assert_eq!(steps.count(), expected, "{name}");
            for (id, value) in &fields {
                if let Some((lane, _)) = StepLane::of(*id) {
                    assert!(lane.range().contains(&(*value as i32)), "{name}");
                }
            }
            let content: Vec<_> = fields.iter().map(|(id, v)| (*id, *v as i32)).collect();
            assert!(contents.insert(content), "{name} is there twice");
        }
        assert!(names.len() >= 12, "{}", effect.name());
        assert!(effect.preset(names.len()).is_none());
    }
}

/// Somebody who tries one preset after the other does not reach for the fader.
#[test]
fn every_preset_keeps_the_level() {
    println!("effect,preset,strikes,mean,lowest,highest,lowest key,highest key,at 127");
    for effect in MidiEffect::ALL {
        for (index, preset) in effect.presets().iter().enumerate() {
            let name = preset.name;
            let [strikes, mean, least, most, low, high] = measured(effect, index, 100);
            let hard = measured(effect, index, 127);
            println!(
                "{},\"{name}\",{strikes},{mean},{least},{most},{low},{high},{}",
                effect.name(),
                hard[1]
            );
            assert!(strikes > 0, "{name} is silent");
            let range = match (effect, name) {
                // These have it in their names.
                (Velocity, "Pad Bed") => 70..=76,
                (Velocity, _) => 78..=112,
                (Randomizer, _) => 97..=103,
                // The key itself stays, and its echoes are never louder.
                (NoteRepeater, _) => {
                    assert_eq!(most, 100, "{name}");
                    1..=100
                }
                _ => 75..=100,
            };
            assert!(range.contains(&mean), "{name} plays at {mean}");
            // The accents are still there when somebody plays hard.
            if effect == Arpeggiator {
                assert_eq!((most, hard[3]), (100, 127), "{name}");
                assert!(least == 100 || hard[2] < 105, "{name} at {}", hard[2]);
            }
        }
    }
}

/// The numbers come from a model of the rules that was written before this code.
#[test]
fn the_presets_play_what_was_designed() {
    let expected = [
        (Arpeggiator, "Triplet Climb", [48, 100, 100, 100, 57, 95]),
        (Arpeggiator, "Pulse Chords", [88, 81, 70, 100, 57, 71]),
        (Arpeggiator, "Off-Beat Bass", [8, 100, 100, 100, 57, 60]),
        (Arpeggiator, "Canter", [24, 81, 65, 100, 57, 71]),
        (Arpeggiator, "Three Three Two", [12, 88, 78, 100, 57, 71]),
        (Arpeggiator, "Long Threes", [32, 79, 63, 100, 57, 71]),
        (Arpeggiator, "Rubber Line", [20, 82, 67, 100, 45, 83]),
        (Arpeggiator, "Deep Thumb", [32, 78, 65, 100, 57, 71]),
        (Arpeggiator, "Found Riff", [20, 86, 70, 100, 57, 95]),
        (Arpeggiator, "Parade Turn", [42, 100, 100, 100, 57, 83]),
        (Arpeggiator, "Lantern Rain", [14, 100, 100, 100, 60, 95]),
        (Arpeggiator, "Harp Sweep", [64, 100, 100, 100, 57, 107]),
        (
            Arpeggiator,
            "Left Hand, Right Hand",
            [40, 77, 73, 100, 57, 71],
        ),
        (Randomizer, "Steady Drummer", [512, 101, 87, 116, 60, 60]),
        (Randomizer, "Loose Drummer", [512, 102, 76, 127, 60, 60]),
        (Randomizer, "Living Hi-Hat", [512, 102, 69, 127, 42, 42]),
        (Randomizer, "Drop a Few", [462, 100, 100, 100, 60, 60]),
        (Randomizer, "Half of Them", [257, 100, 100, 100, 60, 60]),
        (Randomizer, "Two-Bar Luck", [384, 100, 100, 100, 60, 60]),
    ];
    let place = |effect: MidiEffect, name| {
        let mut all = effect.presets().iter();
        all.position(|preset| preset.name == name).unwrap()
    };
    for (effect, name, numbers) in expected {
        assert_eq!(
            measured(effect, place(effect, name), 100),
            numbers,
            "{name}"
        );
    }
    // The echoes, where the last one is in hundredths of a beat, and its velocity.
    for (name, echoes, at, velocity) in [
        ("Dotted Echo", 4, 300, 24),
        ("Quarter Echo", 3, 300, 22),
        ("Slapback", 1, 25, 75),
        ("Triple Stroke", 2, 17, 49),
        ("Snare Roll", 8, 100, 52),
        ("Dropped Ball", 14, 260, 17),
        ("Slowing Wheel", 7, 220, 31),
        ("Falling Fifths", 3, 100, 51),
        ("Dub Luck", 4, 525, 31),
    ] {
        let index = place(NoteRepeater, name);
        let (notes, end) = tried(NoteRepeater, &NoteRepeater.presets()[index], 100);
        let played = chain(vec![loaded(NoteRepeater, index)]).score(&music(notes), [end]);
        let played = played.notes();
        let last = played.iter().max_by_key(|n| n.start).unwrap();
        assert_eq!(played.len(), echoes + 1, "{name}");
        assert_eq!((last.start * 100 + Q / 2) / Q, at, "{name}");
        assert_eq!(last.velocity, velocity, "{name}");
    }
}

/// Drums and chords. An unlucky seed took the first kick of a song away.
#[test]
fn a_preset_with_chance_keeps_the_first_beat() {
    let mut count = 0;
    for (index, preset) in Randomizer.presets().iter().enumerate() {
        let fields: BTreeMap<_, _> = Randomizer.preset(index).unwrap().into_iter().collect();
        let knobs = Randomizer.knobs();
        if fields[&knobs[random::CHANCE].id] == 100. {
            continue;
        }
        count += 1;
        let bars = match fields[&knobs[random::EVERY].id] {
            0. => 1,
            // It is the same luck again and again, so the kick is on each first beat.
            bars => bars as Ticks,
        };
        for key in [36, 38, 42, 46, 48, 60, 64, 67] {
            let bars = if key == 36 { bars } else { 1 };
            let notes = (0..bars).map(|bar| note(bar * BAR, bar * BAR + S, key, 100));
            let played = chain(vec![loaded(Randomizer, index)])
                .score(&music(notes.collect()), [bars * BAR])
                .notes();
            assert_eq!(played.len(), bars as usize, "{} on {key}", preset.name);
        }
    }
    assert_eq!(count, 4);
}

/// Somebody hears about 6 ms, and an experienced player is off by some 12.
#[test]
fn the_human_presets_can_be_heard() {
    // By how much a 1/16 is off its place, and how much later it comes, at 120 BPM.
    for (name, deviation, late) in [
        ("Steady Drummer", 4, 9),
        ("Piano Hands", 6, 13),
        ("Loose Drummer", 11, 22),
        ("String Section", 13, 26),
    ] {
        let steps = 0..2048;
        let notes = steps.map(|i| note(i * S, i * S + S / 2, 60, 100));
        let score = chain(vec![preset(Randomizer, name)]).score(&music(notes.collect()), []);
        let ms = |ticks: f64| ticks * 500. / Q as f64;
        let late_by: Vec<_> = (score.notes().iter())
            .map(|n| ms(n.start.rem_euclid(S) as f64))
            .collect();
        let mean = late_by.iter().sum::<f64>() / late_by.len() as f64;
        let square = late_by.iter().map(|ms| (ms - mean).powi(2)).sum::<f64>();
        let own = (square / late_by.len() as f64).sqrt();
        assert_eq!(
            (own.round(), mean.round()),
            (deviation.into(), late.into()),
            "{name}"
        );
    }
}

#[test]
fn the_accents_of_long_threes_run_over_the_bar_line() {
    for keys in [&[60, 64, 67][..], &[60, 64, 67, 71]] {
        let notes = keys.iter().map(|key| note(0, 3 * BAR, *key, 100));
        let score = chain(vec![preset(Arpeggiator, "Long Threes")]);
        let score = score.score(&music(notes.collect()), [3 * BAR]);
        let heard: Vec<_> = score.notes().iter().map(|n| (n.velocity, n.key)).collect();
        let bar = |n: usize| &heard[16 * n..16 * (n + 1)];
        assert_eq!(heard.len(), 48);
        assert!(heard.iter().step_by(3).all(|n| n.0 == 100));
        assert!(bar(0) != bar(1) && bar(1) != bar(2), "{keys:?}");
    }
}

/// The Synth lets only two thirds of the velocity through.
#[test]
fn a_velocity_that_follows_the_key_is_heard() {
    for (name, low, high) in [("Bright Highs", 78, 122), ("Weighty Lows", 122, 78)] {
        for (key, expected) in [(36, low), (60, 100), (84, high)] {
            let played = keyed(vec![preset(Velocity, name)], key, 100);
            assert_eq!(played[0].velocity, expected, "{name} on {key}");
        }
    }
}

/// Each of them says "before a Transposer with Song Key" in what it is good for.
#[test]
fn chords_before_a_transposer_stay_in_the_key() {
    let song_key = || loaded(Transposer, 0);
    for (index, preset) in Chord.presets().iter().enumerate() {
        if !preset.good_for.contains("before a Transposer") {
            continue;
        }
        let voices = play(vec![loaded(Chord, index)]).len();
        for key in [60, 62, 64, 65, 67, 69, 71] {
            let played = keyed(vec![loaded(Chord, index), song_key()], key, 100);
            assert_eq!(played.len(), voices, "{} on {key}", preset.name);
            // Nobody has chosen a key, so it is C major.
            let is_white = |n: &PlayNote| [0, 2, 4, 5, 7, 9, 11].contains(&(n.key % 12));
            assert!(played.iter().all(is_white), "{} on {key}", preset.name);
        }
    }
}

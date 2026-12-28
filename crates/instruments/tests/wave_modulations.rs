//! Check what the sources of the Wave Synth do to its knobs.

mod player;

use moss_audio_engine::{
    AudioThreadGuard, NoteEvent,
    NoteKind::{Control, On, PitchBend, Pressure},
    allocation_violations,
};
use moss_instruments::Instrument::WaveSynth;
use moss_instruments::wave::{Part, SOURCES, TARGETS, pair, pair_parameters};
use player::*;

const PAN: u16 = 4114;
const HARD_LEFT: (u16, f64) = (PAN, -100.);
/// The places in the menu Shape.
const SAW_UP: f64 = 2.;
const RANDOM: f64 = 5.;
const DRAWN: f64 = 6.;
/// The places in the menu Mode.
const FREE: f64 = 0.;
const ONCE: f64 = 2.;

fn source(name: &str) -> usize {
    SOURCES.iter().position(|source| *source == name).unwrap()
}
fn id(from: &str, to: u16, part: Part) -> u16 {
    let target = TARGETS.iter().position(|target| *target == to).unwrap();
    pair(source(from), target, part)
}
/// How much of a knob's travel a source moves, in percent.
fn route(from: &str, to: u16, amount: f64) -> (u16, f64) {
    (id(from, to, Part::Amount), amount)
}
fn both(from: &str, to: u16, is_on: bool) -> (u16, f64) {
    (
        id(from, to, Part::BothDirections),
        f64::from(u8::from(is_on)),
    )
}
fn via(from: &str, to: u16, other: &str) -> (u16, f64) {
    (id(from, to, Part::Via), 1. + source(other) as f64)
}
fn wheel(frame: usize, value: f32) -> NoteEvent {
    let controller = 1;
    event(frame, 0, Control { controller, value })
}

/// Where Pan stands, from 0 for the left to 1 for the right, in each piece of 48 frames. That
/// is how these tests hear a modulation, from a high sine on one oscillator.
fn pan([left, right]: &[Vec<f32>; 2]) -> Vec<f64> {
    let pieces = left.chunks(48).zip(right.chunks(48));
    let place = |(left, right)| {
        let [left, right] = [rms(left), rms(right)];
        if left > right {
            0.5 * right / left
        } else {
            1. - 0.5 * left / right
        }
    };
    pieces.map(place).collect()
}

fn heard(knobs: &[(u16, f64)], frames: usize, events: &[NoteEvent]) -> Vec<f64> {
    heard_from(&mut Player::new(knobs), frames, events)
}
fn heard_from(player: &mut Player, frames: usize, events: &[NoteEvent]) -> Vec<f64> {
    pan(&player.play(frames, events))
}

/// After a tenth of a second.
fn settled(knobs: &[(u16, f64)], events: &[NoteEvent]) -> f64 {
    heard(knobs, 4848, events)[100]
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn stages_end_on_time() {
    let knobs = [
        HARD_LEFT,
        route("Env 2", PAN, 100.),
        (4320, 100.),
        (4321, 50.),
        (4322, 200.),
        (4323, 40.),
        (4324, 300.),
        (4304, 2000.),
    ];
    // The key goes down inside of a step and goes up after half a second.
    let events = [on(10, 96), off(24000, 96)];
    let mut whole = None;
    for block in [512, 64, 1] {
        let mut player = Player::new(&knobs);
        player.block = block;
        let sound = player.play(48000, &events);
        let pan = pan(&sound);
        for (ms, wanted) in [
            (50, 0.5),
            (99, 0.99),
            (101, 1.),
            (149, 1.),
            (250, 0.4 + 0.6 * 0.0759),
            (351, 0.4),
            (499, 0.4),
            (650, 0.4 * 0.0759),
            (801, 0.),
            (990, 0.),
        ] {
            let there = pan[ms];
            assert!((there - wanted).abs() < 0.015, "{ms} ms: {there}");
        }
        assert!(whole.get_or_insert(sound.clone()) == &sound, "{block}");
    }
    // It does not matter where in a step a note begins.
    let attack = |late: usize| {
        let mut player = Player::new(&knobs);
        player.left(late, &[]);
        heard_from(&mut player, 4800, &[on(0, 96)])
    };
    let wanted = attack(0);
    for late in [1, 16, 31] {
        for (a, b) in attack(late).iter().zip(&wanted).skip(2) {
            assert!((a - b).abs() < 0.002, "{late}: {a} and {b}");
        }
    }
}

#[test]
fn once_holds_its_last_value() {
    // Five times in a second, from a quarter of the way.
    let once = |shape| {
        [
            HARD_LEFT,
            route("LFO 1", PAN, 100.),
            both("LFO 1", PAN, false),
            (4400, shape),
            (4401, 5.),
            (4404, ONCE),
            (4405, 90.),
        ]
    };
    let saw = heard(&once(SAW_UP), 24000, &[on(0, 96)]);
    assert!(is_near(saw[75], 0.63), "{}", saw[75]);
    assert!(saw[152..].iter().all(|x| is_near(*x, 1.)));
    // From one point to the other and back over the end of the circle.
    let points = [(4410, 1.), (4412, 80.), (4414, 1.), (4415, 50.)];
    let drawn = heard(&[&once(DRAWN)[..], &points].concat(), 24000, &[on(0, 96)]);
    assert!(is_near(drawn[50], 0.0), "{}", drawn[50]);
    assert!(drawn[152..].iter().all(|x| is_near(*x, 0.8)));
    let retrigger = [&once(SAW_UP)[..], &[(4404, 1.)]].concat();
    let retrigger = heard(&retrigger, 24000, &[on(0, 96)]);
    assert!(is_near(retrigger[175], 0.13), "{}", retrigger[175]);
}

#[test]
fn a_free_lfo_is_the_same_from_two_starts() {
    // A bar has 3000 steps, or 2812 and a half.
    for bpm in [120., 128.] {
        let beat = (60. * RATE / bpm) as usize;
        let bar = 4 * beat;
        // A note of 1/8 D, two bars, and Hertz.
        for lfo in [
            [(4402, 1.), (4403, 11.)],
            [(4402, 1.), (4403, 21.)],
            [(4401, 1.3), (4402, 0.)],
        ] {
            for shape in [SAW_UP, RANDOM] {
                let knobs = [
                    HARD_LEFT,
                    route("LFO 1", PAN, 100.),
                    both("LFO 1", PAN, false),
                    (4400, shape),
                    (4404, FREE),
                    (4405, 45.),
                ];
                let knobs = [&knobs[..], &lfo].concat();
                for block in [1, 64, 512] {
                    let start = |first: usize, events: &[NoteEvent], frames| {
                        let mut player = Player::new(&knobs);
                        (player.start, player.block) = (4. * first as f64, block);
                        player.bpm = bpm;
                        player.play(frames, events)
                    };
                    let whole = start(0, &[on(3 * bar, 96)], 3 * bar + beat);
                    let part = start(3, &[on(0, 96)], beat);
                    for (whole, part) in whole.iter().zip(&part) {
                        assert!(
                            whole[3 * bar..] == part[..],
                            "{bpm} BPM, {lfo:?} {shape} {block}"
                        );
                    }
                    let pan = pan(&part);
                    if shape == SAW_UP && lfo[0].0 == 4402 {
                        let beats = if lfo[1].1 == 11. { 0.75 } else { 8. };
                        for (piece, there) in pan.iter().enumerate().skip(1) {
                            // In the middle of a piece, which has 1 ms.
                            let time = 12. + (piece as f64 + 0.5) * 48. / beat as f64;
                            let wanted = (time / beats + 0.125).fract();
                            let is_jumping = !(0.02..0.98).contains(&wanted);
                            assert!(is_jumping || is_near(*there, wanted), "{piece}: {there}");
                        }
                    }
                }
            }
        }
    }
}

/// A bounce is what one has heard, whatever one has played before.
#[test]
fn a_start_forgets_what_was_played_before() {
    let knobs = |lfo: &[(u16, f64)]| {
        let all = [
            (PAN, -50.),
            route("LFO 1", PAN, 60.),
            route("Mod Wheel", PAN, 30.),
            route("Pressure", PAN, 30.),
            (4400, SAW_UP),
            (4404, FREE),
        ];
        [&all, lfo].concat()
    };
    let in_time = knobs(&[(4402, 1.), (4403, 10.)]);
    let in_hertz = knobs(&[(4401, 2.)]);
    let moving = knobs(&[(4401, 2.), route("Velocity", 4401, 30.)]);
    // The second makes the rate of the first.
    let by_another = knobs(&[(4401, 2.), (4504, FREE), route("LFO 2", 4401, 30.)]);
    let take = |player: &mut Player| {
        (player.playing, player.start, player.frame) = (true, 8., 0);
        player.play(9600, &[on(0, 96), off(9000, 96)])
    };
    for (name, knobs) in [
        ("in time", in_time),
        ("in Hertz", in_hertz),
        ("with a moving rate", moving),
        ("moved by another", by_another),
    ] {
        let first = take(&mut Player::new(&knobs));
        let used = || {
            let mut player = Player::new(&knobs);
            let soft = event(0, 96, On { velocity: 0.3 });
            let hands = [wheel(5, 0.8), event(6, 0, Pressure(0.7))];
            // A hand stops the song in the middle of a step.
            player.play(777, &[&[soft], &hands[..]].concat());
            player.synth.reset();
            player.play(4801, &[]);
            player
        };
        let mut player = used();
        player.synth.reset();
        player.playing = false;
        player.play(12345, &[]);
        assert!(take(&mut player) == first, "{name}, after Stop");
        let mut player = used();
        player.synth.reset();
        assert!(take(&mut player) == first, "{name}, after a jump");
        // A bounce lets plug-ins get ready, and then nobody says that the song goes back.
        let mut player = Player::new(&knobs);
        player.start = 8.;
        player.play(5000, &[]);
        assert!(take(&mut player) == first, "{name}, after getting ready");
        // Switched off for a moment.
        let mut player = Player::new(&knobs);
        player.start = 8. - 5000. / BEAT as f64;
        player.play(5000, &[]);
        player.synth.silence();
        let after = player.play(9600, &[on(0, 96), off(9000, 96)]);
        assert!(after == first, "{name}, after silence");
    }
}

/// The place of a block is rounded to a frame, now up and now down.
#[test]
fn a_place_between_two_frames_is_no_jump() {
    let knobs = [
        (PAN, -50.),
        route("LFO 1", PAN, 60.),
        route("Velocity", 4401, 30.),
        (4404, FREE),
    ];
    let sound = |block| {
        let mut player = Player::new(&knobs);
        // In the middle between two frames.
        (player.block, player.bpm, player.start) = (block, 128., 8.125);
        player.play(9600, &[on(0, 96)])
    };
    assert!(sound(512) == sound(1));
}

/// Somebody holds a key while the song begins.
#[test]
fn a_start_leaves_a_note_alone_that_sounds() {
    let start = |mode, begins| {
        let mut player = Player::new(&[
            (PAN, -50.),
            route("LFO 1", PAN, 90.),
            (4401, 30.),
            (4404, mode),
            route("Env 2", 4107, 50.),
        ]);
        player.playing = false;
        player.play(1013, &[on(0, 60)]);
        (player.playing, player.start) = (begins, 5.3);
        player.controls.shown();
        (player.play(4800, &[]), player.controls.shown().unwrap())
    };
    assert!(start(1., true).0 == start(1., false).0);
    // A free LFO goes to where the song has it. The last step ends 11 frames after the block.
    let there = start(FREE, true).1.lfos[0];
    let wanted = ((5.3 * BEAT as f64 + 4811.) / RATE * 30.).fract();
    assert!((f64::from(there) - wanted).abs() < 1e-4, "{there}");
}

/// All voices end at once, but the song goes on.
#[test]
fn all_sound_off_leaves_the_song_alone() {
    let knobs = [
        (PAN, -50.),
        route("LFO 1", PAN, 80.),
        route("Mod Wheel", PAN, 30.),
        (4400, SAW_UP),
        (4401, 2.),
        (4404, FREE),
    ];
    let sound = |block, events: &[NoteEvent]| {
        let mut player = Player::new(&knobs);
        player.block = block;
        player.play(9600, events)
    };
    let controller = 120;
    let quiet = event(
        1500,
        0,
        Control {
            controller,
            value: 0.,
        },
    );
    let events = [wheel(0, 0.6), on(0, 60), quiet, on(1600, 96)];
    let wanted = sound(512, &[events[0], events[3]]);
    for block in [1, 7, 64, 512] {
        let there = sound(block, &events);
        for (there, wanted) in there.iter().zip(&wanted) {
            assert!(rms(&there[1000..1500]) > 0.);
            assert!(there[1500..] == wanted[1500..], "block {block}");
        }
    }
}

#[test]
fn a_free_lfo_goes_on_through_the_notes() {
    let knobs = |mode| {
        [
            HARD_LEFT,
            route("LFO 1", PAN, 100.),
            both("LFO 1", PAN, false),
            (4400, SAW_UP),
            (4401, 1.),
            (4404, mode),
        ]
    };
    let events = [on(0, 96), off(9600, 96), on(24000, 96)];
    // Half a second later.
    let free = heard(&knobs(FREE), 28800, &events);
    assert!(is_near(free[100], 0.1) && is_near(free[550], 0.55));
    let own = heard(&knobs(1.), 28800, &events);
    assert!(is_near(own[100], 0.1) && is_near(own[550], 0.05));
    // It also goes on while the song stands still.
    let mut player = Player::new(&knobs(FREE));
    player.playing = false;
    let stopped = pan(&player.play(28800, &events));
    assert!((stopped[550] - stopped[100] - 0.45).abs() < 0.01);
}

#[test]
fn every_source_arrives() {
    let arrives = |name, wanted: f64, knobs: &[(u16, f64)], events: &[NoteEvent]| {
        let route = [
            HARD_LEFT,
            route(name, PAN, 100.),
            both(name, PAN, false),
            // Only the source is meant to be heard.
            (4005, 0.),
            (4004, 0.),
        ];
        let there = settled(&[&route[..], knobs].concat(), events);
        assert!(
            is_near(there, wanted),
            "{name}: {there} instead of {wanted}"
        );
    };
    let high = [on(0, 96)];
    arrives("Env 1", 0.6, &[(4302, 0.), (4303, 60.)], &high);
    arrives("Env 2", 0.7, &[(4322, 0.), (4323, 70.)], &high);
    arrives("Env 3", 0.2, &[(4342, 0.), (4343, 20.)], &high);
    for (name, first) in [
        ("LFO 1", 4400),
        ("LFO 2", 4500),
        ("LFO 3", 4600),
        ("LFO 4", 4700),
    ] {
        let lfo = [(first, SAW_UP), (first + 1, 0.), (first + 5, 108.)];
        arrives(name, 0.3, &lfo, &high);
    }
    for (i, name) in ["Macro 1", "Macro 2", "Macro 3", "Macro 4"]
        .into_iter()
        .enumerate()
    {
        arrives(name, 0.35, &[(4010 + i as u16, 35.)], &high);
    }
    let soft = event(0, 96, On { velocity: 0.25 });
    arrives("Velocity", 0.25, &[], &[soft]);
    arrives("Key", 0.8, &[], &high);
    arrives("Key", 0.9, &[], &[on(0, 108)]);
    arrives("Mod Wheel", 0.4, &[], &[on(0, 96), wheel(900, 0.4)]);
    arrives(
        "Pressure",
        0.4,
        &[],
        &[on(0, 96), event(900, 0, Pressure(0.4))],
    );
    for (bend, wanted) in [(-1., 0.), (0., 0.5), (0.5, 0.75)] {
        arrives(
            "Pitch Bend",
            wanted,
            &[],
            &[on(0, 96), event(900, 0, PitchBend(bend))],
        );
    }
}

/// Once for each note, and the same from each start of the song.
#[test]
fn random_is_drawn_once_in_a_note() {
    let knobs = [
        HARD_LEFT,
        route("Random", PAN, 100.),
        both("Random", PAN, false),
    ];
    let notes: Vec<_> = (0..32)
        .flat_map(|i| [on(i * 9600, 96), off(i * 9600 + 4800, 96)])
        .collect();
    let pan = heard(&knobs, 32 * 9600, &notes);
    let draws = |pan: &[f64]| -> Vec<_> { (0..32).map(|i| pan[i * 200 + 50]).collect() };
    let again = draws(&heard(&knobs, 32 * 9600, &notes));
    let draws = draws(&pan);
    assert_eq!(draws, again);
    for (i, draw) in draws.iter().enumerate() {
        assert!((1..99).all(|ms| (pan[i * 200 + ms] - draw).abs() < 1e-3));
    }
    let mean = draws.iter().sum::<f64>() / 32.;
    assert!((mean - 0.5).abs() < 0.2, "{mean}");
    assert!(draws.iter().any(|x| *x < 0.2) && draws.iter().any(|x| *x > 0.8));
}

#[test]
fn sums_are_clamped_once() {
    let macros = [(4010, 100.), (4011, 100.), (4012, 100.)];
    let sum = |amounts: [f64; 3]| {
        let names = ["Macro 1", "Macro 2", "Macro 3"];
        let routes: Vec<_> = (names.iter().zip(amounts))
            .map(|(name, amount)| route(name, PAN, amount))
            .collect();
        settled(&[&macros[..], &routes].concat(), &[on(0, 96)])
    };
    // Pan is in the middle, so the first alone would lead over the end.
    assert!(is_near(sum([80., 0., 0.]), 1.));
    assert!(is_near(sum([80., -50., 0.]), 0.8));
    assert!(is_near(sum([-80., 20., 40.]), 0.3));
    assert!(is_near(sum([-80., -50., 0.]), 0.));
}

#[test]
fn both_directions_is_centred() {
    let there = |turned: f64, amount: f64, is_both: bool| {
        let knobs = [
            (PAN, 20.),
            (4010, turned),
            route("Macro 1", PAN, amount),
            both("Macro 1", PAN, is_both),
        ];
        settled(&knobs, &[on(0, 96)])
    };
    for (turned, one_way, two_ways) in [(0., 0.6, 0.45), (50., 0.75, 0.6), (100., 0.9, 0.75)] {
        assert!(is_near(there(turned, 30., false), one_way), "{turned}");
        assert!(is_near(there(turned, 30., true), two_ways), "{turned}");
    }
    assert!(is_near(there(100., -30., false), 0.3) && is_near(there(100., -30., true), 0.45));
}

#[test]
fn via_multiplies() {
    // A square that goes from one end to the other, twice in a second.
    let knobs = |other| {
        [
            route("LFO 1", PAN, 80.),
            via("LFO 1", PAN, other),
            (4400, 4.),
            (4401, 2.),
            (4005, 0.),
        ]
    };
    let events = [on(0, 96), wheel(12000, 0.5), wheel(24000, 1.)];
    let pan = heard(&knobs("Mod Wheel"), 36000, &events);
    for (ms, wanted) in [
        (100, 0.5),
        (240, 0.5),
        (300, 0.3),
        (400, 0.3),
        (600, 0.9),
        (740, 0.9),
    ] {
        assert!(is_near(pan[ms], wanted), "{ms} ms: {}", pan[ms]);
    }
    let soft = event(0, 96, On { velocity: 0.25 });
    assert!(is_near(settled(&knobs("Velocity"), &[soft]), 0.6));
    // One that only a newer Moss has leaves the knob where it is.
    let newer = [
        route("Macro 1", PAN, 50.),
        (4010, 100.),
        (id("Macro 1", PAN, Part::Via), 20.),
    ];
    assert!(is_near(settled(&newer, &[on(0, 96)]), 0.5));
}

#[test]
fn a_curve_moves_an_amount_at_its_frame() {
    let amount = u32::from(id("Macro 1", PAN, Part::Amount));
    let stored = [(4010, 100.), route("Macro 1", PAN, 20.)];
    let mut player = Player::new(&stored);
    let sound = player.play(9600, &[on(0, 96), turn(4810, amount, 0.7)]);
    let pan = pan(&sound);
    assert!(is_near(pan[99], 0.7) && is_near(pan[102], 0.9));
    let still = Player::new(&stored).play(9600, &[on(0, 96)]);
    // It counts from the next step, and that begins at 4832.
    let first = sound[0].iter().zip(&still[0]).position(|(a, b)| a != b);
    assert!((4810..4880).contains(&first.unwrap()), "{first:?}");

    // Another pair that a hand turns leaves the curve alone. The same one takes over, also
    // when it says what it has always said.
    let mut next = |id, value| {
        player.controls.set(id, value);
        self::pan(&player.play(4848, &[]))[100]
    };
    assert!(is_near(
        next(self::id("Macro 2", PAN, Part::Amount), 40.),
        0.9
    ));
    let (id, value) = stored[1];
    assert!(is_near(next(id, value), 0.7));
    assert!(is_near(next(id, 0.), 0.5));
}

/// Everything in which a target can be heard.
fn all_on() -> Vec<(u16, f64)> {
    vec![
        (4001, 4.),
        (4002, 0.),
        (4003, 100.),
        (4006, 1.),
        (4102, 40.),
        (4103, 1.),
        (4104, 30.),
        (4108, 3.),
        (4110, 60.),
        (4130, 1.),
        (4131, 0.),
        (4132, 60.),
        (4133, 4.),
        (4134, 30.),
        (4138, 3.),
        (4140, 60.),
        (4160, 1.),
        (4170, 1.),
        (4200, 1.),
        (4202, 2000.),
        (4204, 6.),
        (4205, 30.),
        (4206, 80.),
        // Each stage of all envelopes is over before the notes are.
        (4300, 10.),
        (4301, 10.),
        (4302, 20.),
        (4303, 60.),
        (4304, 50.),
        (4320, 10.),
        (4321, 10.),
        (4322, 20.),
        (4323, 60.),
        (4324, 50.),
        (4340, 10.),
        (4341, 10.),
        (4342, 20.),
        (4343, 60.),
        (4344, 50.),
        (4404, FREE),
        (4504, ONCE),
        (4600, DRAWN),
        (4610, 1.),
        (4612, 100.),
        (4614, 1.),
        (4615, 50.),
        (4700, RANDOM),
        (4701, 20.),
        route("Env 2", 4102, 20.),
        route("Env 3", 4202, 20.),
        route("LFO 1", 4107, 10.),
        route("LFO 2", 4114, 50.),
        route("LFO 3", 4144, 50.),
        route("LFO 4", 4132, 30.),
    ]
}
fn two_notes() -> [NoteEvent; 4] {
    [on(0, 48), on(3000, 67), off(6000, 48), off(6000, 67)]
}

/// Macro 1 can turn each knob that is a target, and the sound becomes another one.
#[test]
fn every_target_answers() {
    let sound = |knobs: &[(u16, f64)], events: &[NoteEvent]| {
        Player::new(&[&all_on(), knobs].concat()).play(9600, &[events, &two_notes()].concat())
    };
    let plain = sound(&[], &[]);
    for target in TARGETS {
        // The effects do not sound yet. What reaches them is in `matrix.rs`.
        let is_effect = (6000..7000).contains(&target);
        let knob = WaveSynth.parameter(target).unwrap();
        let set = all_on().into_iter().rfind(|(id, _)| *id == target);
        let place = knob.to_unit(set.map_or(knob.default, |(_, value)| value));
        let amount = if place > 0.5 { -40. } else { 40. };
        let route = route("Macro 1", target, amount);
        assert!(sound(&[route], &[]) == plain, "{target}: the macro is at 0");
        let moved = sound(&[route, (4010, 100.)], &[]);
        assert_eq!(moved != plain, !is_effect, "{} {}", knob.group, knob.name);
        // It is what the knob itself does there, but Level is one for each voice.
        if !is_effect && target != 4000 && !(4401..4800).contains(&target) {
            let turned = knob.from_unit(place + amount * 0.01);
            let turned = sound(&[(target, turned)], &[]);
            for (moved, turned) in moved.iter().zip(&turned) {
                let off = moved.iter().zip(turned).map(|(a, b)| (a - b).abs());
                let off = off.fold(0., f32::max);
                assert!(off < 2e-3, "{} {}: {off}", knob.group, knob.name);
            }
        }
    }
}

#[test]
fn all_pairs_at_once() {
    let before = allocation_violations();
    let mut seed = 1_u32;
    let mut throw = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed >> 8) / 16777216.
    };
    let mut knobs = all_on();
    knobs.extend(
        pair_parameters()
            .iter()
            .map(|p| (p.id, p.from_unit(throw()))),
    );
    let mut player = Player::new(&knobs);
    let events = [&two_notes()[..], &[wheel(3000, 0.7)]].concat();
    assert!(
        player
            .play(9600, &events)
            .iter()
            .all(|side| side.iter().all(|x| x.is_finite()))
    );
    // They all change while it plays, by hand and by curves.
    for p in pair_parameters() {
        player.controls.set(p.id, p.default);
    }
    let curves = pair_parameters().iter().take(700);
    let curves: Vec<_> = curves.map(|p| turn(100, p.id.into(), 0.7)).collect();
    player.play(9600, &curves);
    player.play(9600, &two_notes());
    let _guard = AudioThreadGuard::enter();
    player.synth.reset();
    player.synth.silence();
    assert_eq!(allocation_violations(), before);
}

/// 32 pairs, each source and many targets among them.
fn moving() -> Vec<(u16, f64)> {
    let mut knobs = all_on();
    knobs.extend([
        (4010, 30.),
        (4011, 60.),
        (4012, 80.),
        (4013, 100.),
        (4402, 1.),
        (4303, 80.),
    ]);
    for i in 0..32 {
        // The first 45 targets are those of the voices.
        let (source, target) = (i % SOURCES.len(), (i * 11 + 3) % 45);
        let amount = [30., -20., 15., -45.][i % 4];
        knobs.push((pair(source, target, Part::Amount), amount));
        knobs.push((
            pair(source, target, Part::BothDirections),
            (i % 3 / 2) as f64,
        ));
        let via = if i % 5 == 0 {
            1 + (i * 7) % SOURCES.len()
        } else {
            0
        };
        knobs.push((pair(source, target, Part::Via), via as f64));
    }
    knobs
}
fn busy_events() -> Vec<NoteEvent> {
    let amount = u32::from(pair(5, 58 % 45, Part::Amount));
    vec![
        on(0, 40),
        on(5, 64),
        wheel(100, 0.3),
        turn(700, 4401, 0.6),
        event(900, 71, On { velocity: 0.4 }),
        event(1200, 0, Pressure(0.8)),
        turn(1500, amount, 0.8),
        event(2000, 0, PitchBend(0.4)),
        off(2500, 64),
        turn(3000, 4202, 0.4),
        on(3100, 52),
        off(4500, 40),
        wheel(4600, 0.9),
        off(5500, 71),
    ]
}

#[test]
fn equal_in_every_block_size() {
    for rate in [44100., 48000.] {
        for playing in [true, false] {
            let sound = |block| {
                let mut player = Player::at(rate, &moving());
                (player.block, player.playing, player.start) = (block, playing, 7.);
                player.play(8000, &busy_events())
            };
            let whole = sound(512);
            assert!(rms(&whole[0]) > 0.01);
            for block in [1, 7, 64, 480] {
                assert!(sound(block) == whole, "{rate} Hz, block {block}, {playing}");
            }
        }
    }
}

/// Nothing here depends on the system, so these are the same on each computer.
#[test]
fn samples_are_the_same_everywhere() {
    let sound = |rate, start| {
        let mut player = Player::at(rate, &moving());
        player.start = start;
        hash(&player.play(8000, &busy_events()))
    };
    let hashes = [44100., 48000.].map(|rate| [sound(rate, 0.), sound(rate, 7.)]);
    let expected = [
        [0xb3eed67bf6e49f4b, 0xa06220d476db6b02],
        [0xf9479388c037aba0, 0x6c4235bec0058cc5],
    ];
    assert_eq!(hashes, expected, "{hashes:#018x?}");
}

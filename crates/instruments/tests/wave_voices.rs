//! Check the notes of the Wave Synth.

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, CheckedAllocator, NoteEvent,
    NoteKind::{self, *},
    Transport, allocation_violations,
};
use moss_instruments::{Controls, Instrument, create};
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

const RATE: f64 = 48000.;
const BPM: f64 = 120.;
/// In frames.
const BEAT: usize = 24000;

fn event(frame: usize, key: u8, kind: NoteKind) -> NoteEvent {
    NoteEvent {
        offset: frame as u32,
        key,
        kind,
    }
}
fn on(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, On { velocity: 1. })
}
fn off(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, Off)
}
fn turn(frame: usize, id: u32, value: f32) -> NoteEvent {
    event(frame, 0, Parameter { id, value })
}
fn pedal(frame: usize, value: f32) -> NoteEvent {
    let controller = 64;
    event(frame, 0, Control { controller, value })
}

/// A Wave Synth in a song, on the audio thread.
struct Player {
    synth: Box<dyn AudioProcessor>,
    controls: Controls,
    rate: f64,
    block: usize,
    playing: bool,
    /// Where the song began, in beats, and how far it is.
    start: f64,
    frame: usize,
}

impl Player {
    fn new(knobs: &[(u16, f64)]) -> Self {
        Self::at(RATE, knobs)
    }

    fn at(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let (synth, controls) = create(Instrument::WaveSynth, rate, knobs, vec![]);
        Self {
            synth,
            controls,
            rate,
            block: 512,
            playing: true,
            start: 0.,
            frame: 0,
        }
    }

    /// The next frames on both sides. The events are in order and count from here.
    fn play(&mut self, frames: usize, events: &[NoteEvent]) -> [Vec<f32>; 2] {
        let [mut left, mut right] = [vec![0.; frames], vec![0.; frames]];
        let blocks = left
            .chunks_mut(self.block)
            .zip(right.chunks_mut(self.block));
        for (i, (left, right)) in blocks.enumerate() {
            let start = i * self.block;
            let of_block =
                |e: &&NoteEvent| (start..start + left.len()).contains(&(e.offset as usize));
            let mut events: Vec<_> = events.iter().filter(of_block).copied().collect();
            for event in &mut events {
                event.offset -= start as u32;
            }
            let frame = self.frame + if self.playing { start } else { 0 };
            let transport = Transport {
                playing: self.playing,
                bpm: BPM,
                position_beats: self.start + frame as f64 * BPM / (60. * self.rate),
                time_signature: (4, 4),
                bar_start_beats: 0.,
                bar: 0,
                position_samples: frame as i64,
                continuous_samples: 0,
                loop_beats: None,
            };
            let now = Instant::now();
            let _guard = AudioThreadGuard::enter();
            self.synth.process(&transport, &events, now, left, right);
        }
        self.frame += if self.playing { frames } else { 0 };
        assert!(left.iter().chain(&right).all(|x| x.abs() < 10.));
        [left, right]
    }

    fn left(&mut self, frames: usize, events: &[NoteEvent]) -> Vec<f32> {
        let [left, _] = self.play(frames, events);
        left
    }
}

fn rms(samples: &[f32]) -> f64 {
    let power: f64 = samples.iter().map(|x| f64::from(*x).powi(2)).sum();
    (power / samples.len() as f64).sqrt()
}

/// In semitones, as the keys.
fn pitch(samples: &[f32]) -> f64 {
    let pairs = samples.windows(2).enumerate();
    let crossings: Vec<_> = pairs
        .filter(|(_, pair)| pair[0] < 0. && pair[1] >= 0.)
        .map(|(i, pair)| i as f64 + f64::from(pair[0] / (pair[0] - pair[1])))
        .collect();
    let periods = (crossings.len() - 1) as f64;
    let hz = RATE * periods / (crossings.last().unwrap() - crossings[0]);
    69. + 12. * (hz / 440.).log2()
}

fn largest_step(samples: &[f32]) -> f32 {
    let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    steps.fold(0., f32::max)
}

const GLASS: f64 = 26.;

/// Everything on, with this warp in one oscillator and the next one in the other.
fn busy(warp: usize) -> Vec<(u16, f64)> {
    vec![
        (4001, 3.),
        (4003, 40.),
        (4103, warp as f64),
        (4104, 60.),
        (4108, 5.),
        (4114, -30.),
        (4130, 1.),
        (4131, GLASS),
        (4132, 40.),
        (4133, ((warp + 1) % 7) as f64),
        (4134, -45.),
        (4136, 7.),
        (4138, 2.),
        (4160, 1.),
        (4161, 2.),
        (4170, 1.),
        (4171, (warp % 3) as f64),
        (4302, 50.),
        (4303, 60.),
    ]
}

/// Notes that begin and end in the middle of steps and replace each other, while knobs turn.
fn events() -> Vec<NoteEvent> {
    vec![
        turn(0, 4102, 0.2),
        event(3, 60, On { velocity: 0.4 }),
        turn(97, 4102, 0.9),
        turn(97, 4104, 0.1),
        event(253, 0, PitchBend(-0.37)),
        turn(400, 4111, 1.),
        on(623, 67),
        pedal(750, 1.),
        off(811, 67),
        turn(1000, 4109, 0.7),
        off(1279, 60),
        turn(1300, 4163, 0.9),
        turn(1400, 4000, 0.8),
        pedal(1793, 0.),
        on(2145, 53),
        on(2145, 64),
        on(2718, 96),
        on(2719, 73),
        turn(2900, 4303, 0.2),
        turn(3000, 4100, 0.),
        off(3300, 73),
        turn(3400, 4103, 2. / 15.),
        turn(3400, 4100, 1.),
        turn(3500, 4002, 0.5),
        on(3700, 50),
        on(3950, 62),
        off(4200, 62),
        event(
            5000,
            0,
            Control {
                controller: 123,
                value: 0.,
            },
        ),
    ]
}

#[test]
fn equal_in_every_block_size() {
    for warp in 0..7 {
        for rate in [44100., 48000.] {
            let sound = |block| {
                let mut player = Player::at(rate, &busy(warp));
                player.block = block;
                player.play(6000, &events())
            };
            let whole = sound(512);
            assert!(rms(&whole[0]) > 0.01);
            for block in [1, 7, 64, 480] {
                assert!(sound(block) == whole, "{warp} at {rate} Hz, block {block}");
            }
        }
    }
}

/// Nothing here depends on the system, so these are the same on each computer.
#[test]
fn samples_are_the_same_everywhere() {
    let hash = |warp, rate| {
        let sound = Player::at(rate, &busy(warp)).play(6000, &events());
        let bytes = sound
            .iter()
            .flatten()
            .flat_map(|x| x.to_bits().to_le_bytes());
        bytes.fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
    };
    let hashes: Vec<_> = (0..7)
        .map(|w| [44100., 48000.].map(|rate| hash(w, rate)))
        .collect();
    let expected = [
        [0x46c3b7c80135b5f4, 0x7712fdbed412cc72],
        [0xc852ccc7de40f9e9, 0x74dc295008581145],
        [0xe3127c78ef2f4571, 0x3b69bb02b3da7f26],
        [0xaff0809b1c201ab9, 0xdd69042dde640887],
        [0xf64320c079604981, 0x8af8ead9cd9198b8],
        [0x82ff7544d79f03a5, 0x66cbe09efc195383],
        [0xe710ca11afc59825, 0x124320a469722122],
    ];
    assert_eq!(hashes, expected, "{hashes:#018x?}");
}

#[test]
fn nothing_is_allocated() {
    let before = allocation_violations();
    for warp in 0..7 {
        let mut player = Player::new(&busy(warp));
        player.play(6000, &events());
        for id in [4101, 4131] {
            player.controls.set(id, GLASS);
        }
        // Many more notes than there is room for.
        let notes: Vec<_> = (0..200).map(|i| on(i, i as u8 % 128)).collect();
        player.controls.set(4001, 16.);
        player.controls.set(4002, 0.);
        assert!(rms(&player.left(3000, &notes)) > 0.01);
        let _guard = AudioThreadGuard::enter();
        player.synth.reset();
        player.synth.silence();
    }
    assert_eq!(allocation_violations(), before);
}

#[test]
fn a_stolen_voice_does_not_click() {
    // One voice, and an attack as long as the old one needs to go.
    let knobs = [(4001, 1.), (4300, 5.)];
    let plain = Player::new(&knobs).left(9600, &[on(0, 84)]);
    let loudest = largest_step(&plain);
    for frame in 4800..4850 {
        let notes = [on(0, 84), on(frame, 84)];
        let stolen = Player::new(&knobs).left(9600, &notes);
        assert!(stolen != plain);
        let step = largest_step(&stolen);
        assert!(step < 1.05 * loudest, "{frame}: {step} after {loudest}");
        let [alone, after] = [&plain, &stolen].map(|sound| rms(&sound[7000..]));
        assert!((alone - after).abs() < 0.01 * alone);
    }
}

#[test]
fn two_starts_draw_the_same() {
    // Unison, so that sixteen phases are drawn.
    let knobs = [(4108, 16.), (4302, 100.), (4303, 0.)];
    let start = |beat: usize, notes: &[NoteEvent]| {
        let mut player = Player::new(&knobs);
        player.frame = beat * BEAT;
        player.play(8 * BEAT, notes)
    };
    let from_the_first_bar = start(0, &[on(100, 48), on(4 * BEAT + 77, 60)]);
    let from_the_second_bar = start(4, &[on(77, 60)]);
    let same = |a: &[Vec<f32>; 2], b: &[Vec<f32>; 2]| {
        (a.iter().zip(b)).all(|(a, b)| a[4 * BEAT..] == b[..4 * BEAT])
    };
    assert!(same(&from_the_first_bar, &from_the_second_bar));
    // Another place and another key draw something else.
    assert!(!same(&from_the_first_bar, &start(5, &[on(77, 60)])));
    let [one, other] = [60, 61].map(|key| {
        let mut player = Player::new(&[(4108, 1.)]);
        player.left(1, &[on(0, key)])
    });
    assert!(one != other);
    // Twice the same note is not one note that is twice as loud.
    let twins = start(4, &[on(77, 60), on(77, 60)]);
    let doubled = from_the_second_bar.map(|side| side.iter().map(|x| 2. * x).collect::<Vec<_>>());
    assert!(twins != doubled);
}

/// A note begins in the frame in which it is due, so up to one frame early. That must not
/// decide where one belongs that is halfway between two places.
#[test]
fn a_note_between_two_places_draws_the_same_from_every_start() {
    let sound = |start: u32, tick: u32| {
        let mut player = Player::new(&[(4108, 7.)]);
        player.start = f64::from(start) / 15360.;
        let frame = (tick - start) as usize * BEAT / 15360;
        player.left(frame + 2000, &[on(frame, 60)]).split_off(frame)
    };
    let [before, halfway, after] = [119, 120, 121].map(|tick| {
        let tick = 15360 + tick;
        let first = sound(0, tick);
        for start in 1..=16 {
            assert!(sound(start, tick) == first, "tick {tick} from {start}");
        }
        first
    });
    assert!(before != halfway && halfway == after);
}

/// Blocks count from their first frame, and the sums of two ways to a frame differ a little.
#[test]
fn a_note_draws_the_same_in_every_block() {
    // At 120 BPM, 375 frames are one place. At 0.504, each of these notes was exactly at a border.
    let notes: Vec<_> = (0..200).map(|i| on(186 + 375 * i, 60)).collect();
    let sound = |block| {
        let mut player = Player::new(&[(4001, 1.)]);
        player.block = block;
        player.left(375 * 200, &notes)
    };
    assert!(sound(512) == sound(33));
}

/// The engine puts what a curve says behind the notes of the same frame.
#[test]
fn a_curve_that_jumps_with_a_note_reaches_it() {
    for (id, value) in [(4300, 0.5), (4108, 1.), (4112, 0.5), (4113, 0.)] {
        for frame in [0, 1000] {
            let sound = |events: &[NoteEvent]| Player::new(&[]).play(4000, events);
            let (note, knob) = (on(frame, 60), turn(frame, id, value));
            let there = sound(&[note, knob]);
            assert!(there == sound(&[knob, note]), "{id} at {frame}");
            assert!(there != sound(&[note]), "{id}");
        }
    }
}

/// While the song stands still, notes are counted.
#[test]
fn a_stopped_song_draws_too() {
    let mut player = Player::new(&[(4108, 7.)]);
    player.playing = false;
    let mut notes = || [(); 3].map(|_| player.play(BEAT, &[on(0, 60), off(2000, 60)]));
    let [first, second, third] = notes();
    assert!(first != second && second != third && first != third);
    let mut again = Player::new(&[(4108, 7.)]);
    again.playing = false;
    assert!(again.play(BEAT, &[on(0, 60), off(2000, 60)]) == first);
}

const POLY: f64 = 0.;
const MONO: f64 = 1.;
const LEGATO: f64 = 2.;

/// Two keys with an octave between them. The second goes down after a second, and the first
/// goes up at this frame.
fn two_keys(mode: f64, glide: f64, first_up: usize) -> Vec<f32> {
    let knobs = [(4002, mode), (4003, glide), (4300, 100.), (4304, 1.)];
    let mut notes = [on(0, 60), on(48000, 72), off(first_up, 60)];
    notes.sort_by_key(|note| note.offset);
    Player::new(&knobs).left(96000, &notes)
}

#[test]
fn glide_and_legato() {
    let is_near = |samples: &[f32], wanted: f64| {
        let there = pitch(samples);
        assert!((there - wanted).abs() < 0.05, "{there} is not {wanted}");
    };
    for (mode, up, glides) in [
        (POLY, 47000, true),
        (MONO, 47000, true),
        (MONO, 50000, true),
        (LEGATO, 47000, false),
        (LEGATO, 50000, true),
    ] {
        let sound = two_keys(mode, 200., up);
        is_near(&sound[20000..46000], 60.);
        // In the middle of 200 ms it is in the middle of the octave.
        let middle = 48000 + 4800;
        is_near(
            &sound[middle - 480..middle + 480],
            if glides { 66. } else { 72. },
        );
        is_near(&sound[48000 + 9700..], 72.);
        is_near(&two_keys(mode, 0., up)[48300..58000], 72.);
    }
    // Only Legato goes on without a new attack, and only while a key is down.
    for (mode, up, starts) in [
        (MONO, 50000, true),
        (LEGATO, 50000, false),
        (LEGATO, 47000, true),
    ] {
        let sound = two_keys(mode, 0., up);
        let level = rms(&sound[48400..48600]) / rms(&sound[90000..]);
        assert_eq!(level < 0.2, starts, "mode {mode}: {level}");
        assert_eq!(level > 0.95, !starts, "mode {mode}: {level}");
    }
}

/// A step has 32 frames, and a glide goes on from step to step.
#[test]
fn a_glide_does_not_hear_where_in_a_step_it_begins() {
    let decibels = |a: &[f32], b: &[f32]| {
        let apart: Vec<_> = a.iter().zip(b).map(|(a, b)| a - b).collect();
        20. * (rms(&apart) / rms(a)).max(1e-9).log10()
    };
    for (mode, first_up) in [(POLY, 4700), (LEGATO, 5000)] {
        let sound = |wait: usize| {
            let mut player = Player::new(&[(4002, mode), (4003, 100.), (4113, 0.), (4304, 5.)]);
            player.left(wait, &[]);
            let mut notes = [on(0, 60), on(4800, 72), off(first_up, 60)];
            notes.sort_by_key(|note| note.offset);
            // Where it has arrived, its phase tells how long it took.
            player.left(19200, &notes).split_off(4800 + 9600)
        };
        let first = sound(0);
        for wait in 1..=32 {
            let there = decibels(&first, &sound(wait));
            assert!(there < -40., "mode {mode}, {wait} frames later: {there:.1}");
        }
    }
}

/// The pedal holds what the keys let go, so a key that comes while it is down overlaps.
#[test]
fn the_pedal_counts_as_a_key_in_legato() {
    let knobs = [(4002, LEGATO), (4003, 200.), (4300, 100.), (4304, 1.)];
    let sound = |pedal_up| {
        let mut notes = [
            on(0, 60),
            pedal(1000, 1.),
            off(20000, 60),
            pedal(pedal_up, 0.),
            on(48000, 72),
        ];
        notes.sort_by_key(|note| note.offset);
        Player::new(&knobs).left(96000, &notes)
    };
    let start = |sound: &[f32]| rms(&sound[48400..48600]) / rms(&sound[90000..]);
    // It glides without a new attack, and one who lifts the pedal before hears a new note.
    let held = sound(50000);
    assert!(start(&held) > 0.95);
    let middle = 48000 + 4800;
    assert!((pitch(&held[middle - 480..middle + 480]) - 66.).abs() < 0.05);
    let lifted = sound(47000);
    assert!(start(&lifted) < 0.2);
    assert!((pitch(&lifted[middle - 480..middle + 480]) - 72.).abs() < 0.05);
}

#[test]
fn a_single_voice_returns_to_the_key_that_is_still_down() {
    for mode in [MONO, LEGATO] {
        let mut player = Player::new(&[(4002, mode), (4300, 100.), (4304, 1.)]);
        let notes = [
            on(0, 60),
            on(100, 64),
            on(200, 72),
            off(24000, 72),
            off(30000, 60),
        ];
        let sound = player.left(48000, &notes);
        assert!((pitch(&sound[10000..23000]) - 72.).abs() < 0.01);
        assert!((pitch(&sound[24100..]) - 64.).abs() < 0.01);
        // It has not begun again.
        assert!(rms(&sound[24000..24400]) > 0.95 * rms(&sound[10000..23000]));
        let end = player.left(1000, &[off(0, 64)]);
        assert_eq!(rms(&end[960..]), 0.);
    }
}

/// It sounds for 5 ms, and a new table would take as long and cost as much as another voice.
#[test]
fn a_stolen_voice_keeps_its_table() {
    // Nobody hears the second note.
    let knobs = [(4001, 1.), (4005, 100.)];
    let silent = event(1000, 60, On { velocity: 1e-9 });
    let sound = |events: &[NoteEvent]| Player::new(&knobs).play(4800, events);
    let alone = sound(&[on(0, 60), silent]);
    assert!(rms(&alone[0][1040..1140]) > 0.01);
    Player::new(&[(4101, GLASS)]);
    let turned = [turn(1000, 4101, GLASS as f32 / 127.), turn(1000, 4103, 0.5)];
    let after = sound(&[on(0, 60), silent, turned[0], turned[1]]);
    let mut pairs = alone.iter().flatten().zip(after.iter().flatten());
    assert!(pairs.all(|(a, b)| (a - b).abs() < 1e-6));
}

#[test]
fn a_chord_takes_the_voices_that_nobody_holds() {
    let knobs = [(4001, 2.), (4304, 2000.)];
    let ends = |notes: &[NoteEvent]| pitch(&Player::new(&knobs).left(48000, notes)[40000..]);
    // The older one is still down, so the one that rings makes room.
    let notes = [
        on(0, 60),
        on(10, 90),
        off(100, 90),
        on(200, 60),
        off(210, 60),
    ];
    assert!((ends(&notes) - 60.).abs() < 0.1);
}

#[test]
fn the_pedal_holds_what_the_keys_let_go() {
    let notes = [pedal(0, 1.), on(10, 60), off(5000, 60), pedal(20000, 0.)];
    let mut player = Player::new(&[]);
    let sound = player.left(30000, &notes);
    assert!((rms(&sound[15000..19900]) - rms(&sound[1000..5000])).abs() < 0.001);
    assert_eq!(rms(&sound[23000..]), 0.);
    // All Notes Off is no more than all keys up.
    let all_up = event(
        5000,
        0,
        Control {
            controller: 123,
            value: 0.,
        },
    );
    let notes = [pedal(0, 1.), on(10, 60), all_up, pedal(20000, 0.)];
    assert!(Player::new(&[]).left(30000, &notes) == sound);
}

#[test]
fn the_knobs_of_a_note_do_what_they_say() {
    let note = |knobs: &[(u16, f64)], velocity| {
        let all = [&[(4000, 0.), (4115, 100.)], knobs].concat();
        let on = event(0, 60, On { velocity });
        Player::new(&all).play(24000, &[event(0, 0, PitchBend(1.)), on])
    };
    let left = |knobs: &[_], velocity| note(knobs, velocity)[0].split_off(4800);
    // The bend of two semitones is always there.
    for (knobs, wanted) in [
        (&[][..], 62.),
        (&[(4004, 12.)], 72.),
        (&[(4006, -7.)], 55.),
        (&[(4105, 2.), (4106, -5.), (4107, 50.)], 81.5),
        // The sub alone, an octave lower.
        (&[(4100, 0.), (4160, 1.)], 50.),
        (&[(4100, 0.), (4160, 1.), (4162, 0.)], 62.),
        (&[(4100, 0.), (4130, 1.), (4135, 1.)], 74.),
    ] {
        let there = pitch(&left(knobs, 1.));
        assert!((there - wanted).abs() < 0.01, "{knobs:?}: {there}");
    }
    for (knobs, velocity, wanted) in [
        (&[][..], 1., 0.5),
        (&[(4000, -20.)], 1., 0.05),
        (&[(4115, 50.)], 1., 0.125),
        // 65 % of the velocity counts.
        (&[], 0.2, 0.5 * (0.35 + 0.65 * 0.2)),
        (&[(4005, 0.)], 0.2, 0.5),
        (&[(4100, 0.), (4160, 1.), (4163, 100.)], 1., 0.5),
        (&[(4303, 30.), (4302, 20.)], 1., 0.15),
        (&[(4100, 0.)], 1., 0.),
    ] {
        let there = rms(&left(knobs, velocity));
        assert!((there - wanted).abs() < 0.002, "{knobs:?}: {there}");
    }
    let [left, right] = note(&[(4114, 100.)], 1.);
    assert!(rms(&left) == 0. && rms(&right) > 0.4);
    for color in 0..3 {
        let noise = [
            (4100, 0.),
            (4170, 1.),
            (4171, f64::from(color)),
            (4172, 100.),
        ];
        assert!((0.2..0.5).contains(&rms(&note(&noise, 1.)[0])));
    }
}

#[test]
fn a_switch_does_not_click() {
    let knobs = [(4115, 100.), (4160, 1.), (4163, 100.)];
    let plain = largest_step(&Player::new(&knobs).left(9600, &[on(0, 48)]));
    for id in [4100, 4160] {
        for frame in 4800..4840 {
            let events = [on(0, 48), turn(frame, id, 0.), turn(frame + 500, id, 1.)];
            let sound = Player::new(&knobs).left(9600, &events);
            assert!(rms(&sound[frame + 100..frame + 400]) < 0.8 * rms(&sound[..4000]));
            // From the top of the wave to nothing in a step of 32 frames.
            let limit = plain + 0.25 * 0.75 / 32.;
            assert!(largest_step(&sound) < limit, "{id} {frame}");
        }
    }
}

#[test]
fn a_table_that_is_not_there_changes_nothing() {
    let sound = |table, events: &[NoteEvent]| {
        let knobs = [(4101, table), (4102, 50.)];
        Player::new(&knobs).play(4800, events)
    };
    let note = on(0, 60);
    let [shapes, glass] = [0., GLASS].map(|table| sound(table, &[note]));
    assert!(shapes != glass);
    // From a newer Moss.
    assert!(sound(99., &[note]) == shapes);
    // Drawn, but nobody has built the first, and only a newer Moss has the second.
    let drawn = [turn(1000, 4101, 38. / 127.), turn(2000, 4101, 1.)];
    assert!(sound(GLASS, &[note, drawn[0], drawn[1]]) == glass);
}

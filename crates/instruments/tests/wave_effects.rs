//! Check the effects inside the Wave Synth. Those of the mixer use the logarithms of the
//! system, so nothing here compares with numbers from another computer.

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, CheckedAllocator, NoteEvent,
    NoteKind::{self, *},
    Transport, allocation_violations,
};
use moss_effects::Effect;
use moss_instruments::{Instrument, create};
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

const RATE: usize = 48000;
/// The first id of each group. Its switch is there, and its Place behind it.
const DRIVE: u16 = 6000;
const CHORUS: u16 = 6100;
const PHASER: u16 = 6200;
const DELAY: u16 = 6300;
const REVERB: u16 = 6400;
const EQ: u16 = 6500;
const COMPRESSOR: u16 = 6600;
const ALL: [u16; 7] = [DRIVE, CHORUS, PHASER, DELAY, REVERB, EQ, COMPRESSOR];

type Knobs<'a> = &'a [(u16, f64)];
type Sound = [Vec<f32>; 2];

fn event(frame: usize, key: u8, kind: NoteKind) -> NoteEvent {
    let offset = frame as u32;
    NoteEvent { offset, key, kind }
}
fn on(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, On { velocity: 1. })
}
fn off(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, Off)
}
/// As a curve does it, from 0 to 1.
fn turn(frame: usize, id: u16, value: f32) -> NoteEvent {
    let id = id.into();
    event(frame, 0, Parameter { id, value })
}

/// So far along the travel of a knob. That of a menu ends at the last item that there is.
fn along(id: u16, way: f64) -> f64 {
    let p = Instrument::WaveSynth.parameter(id).unwrap();
    let end = p.items().map(|items| p.to_unit((items.len() - 1) as f64));
    way * end.unwrap_or(1.)
}

/// A processor in a song at 120 BPM, on the audio thread.
struct Player {
    processor: Box<dyn AudioProcessor>,
    block: usize,
    playing: bool,
    frame: usize,
}

impl Player {
    fn of(processor: Box<dyn AudioProcessor>) -> Self {
        Self {
            processor,
            block: 512,
            playing: true,
            frame: 0,
        }
    }

    fn new(knobs: Knobs) -> Self {
        // Osc A plays a sine, as in `Player::new`.
        let knobs = [&[(4102, 0.)], knobs].concat();
        let (synth, _) = create(Instrument::WaveSynth, RATE as f64, &knobs, vec![]);
        Self::of(synth)
    }

    /// The events are in order and count from here.
    fn hear(&mut self, [mut left, mut right]: Sound, events: &[NoteEvent]) -> Sound {
        for start in (0..left.len()).step_by(self.block) {
            let end = (start + self.block).min(left.len());
            let of_block = events
                .iter()
                .filter(|e| (start..end).contains(&(e.offset as usize)));
            let events: Vec<_> = of_block
                .map(|e| event(e.offset as usize - start, e.key, e.kind))
                .collect();
            let transport = Transport {
                playing: self.playing,
                bpm: 120.,
                position_beats: self.frame as f64 * 2. / RATE as f64,
                time_signature: (4, 4),
                bar_start_beats: 0.,
                bar: 0,
                position_samples: self.frame as i64,
                continuous_samples: 0,
                loop_beats: None,
            };
            let now = Instant::now();
            let _guard = AudioThreadGuard::enter();
            let [left, right] = [&mut left[start..end], &mut right[start..end]];
            self.processor
                .process(&transport, &events, now, left, right);
            self.frame += if self.playing { end - start } else { 0 };
        }
        [left, right]
    }

    fn play(&mut self, frames: usize, events: &[NoteEvent]) -> Sound {
        self.hear([vec![0.; frames], vec![0.; frames]], events)
    }
}

fn play(knobs: Knobs, frames: usize, events: &[NoteEvent]) -> Sound {
    Player::new(knobs).play(frames, events)
}

fn rms(samples: &[f32]) -> f64 {
    let power: f64 = samples.iter().map(|x| f64::from(*x).powi(2)).sum();
    (power / samples.len() as f64).sqrt()
}
fn decibels(ratio: f64) -> f64 {
    20. * ratio.log10()
}

/// Two saws of a chord, wide enough to differ between the sides.
const SAWS: [(u16, f64); 4] = [(4000, 0.), (4102, 200. / 3.), (4108, 5.), (4111, 100.)];
const CHORD: [u8; 4] = [45, 52, 57, 61];

/// Down at once, and up at this frame.
fn chord(up: usize) -> Vec<NoteEvent> {
    let up = CHORD.map(|key| off(up, key));
    CHORD.iter().map(|key| on(0, *key)).chain(up).collect()
}

fn with(mut events: Vec<NoteEvent>, more: &[NoteEvent]) -> Vec<NoteEvent> {
    events.extend(more);
    events.sort_by_key(|event| event.offset);
    events
}

/// All knobs of the effects somewhere else, with these effects on.
fn turned(effects: &[u16]) -> Vec<(u16, f64)> {
    let knobs = Instrument::WaveSynth.parameters().iter();
    let knobs = knobs.filter(|p| (6000..6700).contains(&p.id));
    let mut all: Vec<_> = knobs
        .map(|p| match p.name {
            "On" => (p.id, f64::from(u8::from(effects.contains(&p.id)))),
            _ => (p.id, p.from_unit(along(p.id, 0.35))),
        })
        .collect();
    // Louder than the default, to be heard.
    all.extend([(DELAY + 9, 80.), (REVERB + 8, 60.), (COMPRESSOR + 6, 9.)]);
    [&SAWS[..], &all].concat()
}

#[test]
fn all_off_is_bit_for_bit_the_dry_sound() {
    let dry = play(&SAWS, 24000, &chord(12000));
    assert!(rms(&dry[0]) > 0.1);
    assert!(play(&turned(&[]), 24000, &chord(12000)) == dry);
    // Also when they have been on.
    for effect in ALL {
        let mut events = chord(12000);
        events.insert(4, turn(6000, effect, 0.));
        let sound = play(&turned(&[effect]), 24000, &events);
        for (sound, dry) in sound.iter().zip(&dry) {
            assert!(sound[..6000] != dry[..6000], "{effect}");
            assert!(sound[6550..] == dry[6550..], "{effect}");
        }
    }
}

/// An effect of the mixer with these knobs, behind the dry sound.
fn in_the_mixer(effect: Effect, knobs: Knobs, dry: &Sound, events: &[NoteEvent]) -> Sound {
    let (processor, _) = moss_effects::create(effect, RATE as f64, knobs);
    Player::of(processor).hear(dry.clone(), events)
}

#[test]
fn the_same_as_in_the_mixer() {
    let notes = chord(12000);
    let dry = play(&SAWS, 72000, &notes);
    let only_wet = [(10, 0.), (11, 100.)];
    for (effect, own, twin, theirs) in [
        (
            DELAY,
            &[
                (6302, 0.),
                (6304, 123.),
                (6305, 70.),
                (6306, 1.),
                (6308, 3000.),
                (6309, 100.),
            ][..],
            Effect::Delay,
            &[(0, 0.), (2, 123.), (3, 70.), (4, 1.), (7, 3000.)][..],
        ),
        (
            DELAY,
            &[(6303, 8.), (6307, 300.), (6309, 100.)],
            Effect::Delay,
            &[(1, 8.), (6, 300.)],
        ),
        (
            REVERB,
            &[
                (6402, 2.),
                (6403, 77.),
                (6404, 1.3),
                (6405, 60.),
                (6406, 80.),
                (6407, 300.),
                (6408, 100.),
            ],
            Effect::Reverb,
            &[(0, 2.), (1, 77.), (2, 1.3), (3, 60.), (4, 80.), (5, 300.)],
        ),
        (
            EQ,
            &[
                (6502, 150.),
                (6503, 9.),
                (6504, 1300.),
                (6505, -12.),
                (6506, 5000.),
                (6507, 7.),
            ],
            Effect::Eq,
            &[
                (201, 150.),
                (202, 9.),
                (401, 1300.),
                (402, -12.),
                (701, 5000.),
                (702, 7.),
            ],
        ),
        (
            COMPRESSOR,
            &[
                (6602, -30.),
                (6603, 8.),
                (6604, 3.),
                (6605, 90.),
                (6606, 5.),
            ],
            Effect::Compressor,
            &[(0, -30.), (1, 8.), (3, 3.), (4, 90.), (6, 5.)],
        ),
    ] {
        let own = [&SAWS[..], &[(effect, 1.)], own].concat();
        let sound = play(&own, 72000, &notes);
        // The equalizer has no Dry and Wet, and 10 and 11 mean something else for a compressor.
        let has_dry = matches!(twin, Effect::Delay | Effect::Reverb);
        let theirs = [theirs, if has_dry { &only_wet } else { &[] }].concat();
        let wanted = in_the_mixer(twin, &theirs, &dry, &[]);
        assert!(wanted != dry && rms(&wanted[0]) > 0.01);
        assert!(sound == wanted, "{twin:?}");
        // Half of each, straight between them.
        let mix = match effect {
            DELAY => 6309,
            REVERB => 6408,
            COMPRESSOR => 6607,
            _ => continue,
        };
        let half = play(&[&own[..], &[(mix, 50.)]].concat(), 72000, &notes);
        for ((half, dry), wet) in half.iter().zip(&dry).zip(&wanted) {
            let mut frames = half.iter().zip(dry).zip(wet);
            assert!(frames.all(|((half, dry), wet)| (half - 0.5 * (dry + wet)).abs() < 1e-6));
        }
    }
}

/// The curves of its knobs have other laws than those of the instruments.
#[test]
fn a_curve_moves_a_knob_as_in_the_mixer() {
    let notes = chord(12000);
    let dry = play(&SAWS, 72000, &notes);
    for (id, twin, theirs) in [
        (6304, Effect::Delay, 2),
        (6308, Effect::Delay, 7),
        (6404, Effect::Reverb, 2),
        (6405, Effect::Reverb, 3),
        (6504, Effect::Eq, 401),
        (6603, Effect::Compressor, 1),
        (6605, Effect::Compressor, 4),
    ] {
        let effect = id / 100 * 100;
        // One is in the place of Sync and Mix, the other of the gain.
        let own = [
            (effect, 1.),
            (6302, 0.),
            (6309, 100.),
            (6408, 100.),
            (6505, 12.),
        ];
        let sound = |events: &[_]| play(&[&SAWS[..], &own].concat(), 72000, events);
        let wanted = |events: &[_]| {
            let knobs = match twin {
                Effect::Eq => &[(401, 1000.), (402, 12.)][..],
                Effect::Compressor => &[],
                _ => &[
                    (0, if twin == Effect::Delay { 0. } else { 1. }),
                    (10, 0.),
                    (11, 100.),
                ],
            };
            in_the_mixer(twin, knobs, &dry, events)
        };
        let with = |id| {
            let curve = turn(6400, id, 0.31);
            let mut all = notes.clone();
            all.insert(4, curve);
            (all, curve)
        };
        assert!(sound(&notes) == wanted(&[]), "{id}");
        assert!(sound(&with(id).0) != sound(&notes), "{id}");
        // The last digits of the value may differ.
        assert!(
            is_same(&sound(&with(id).0), &wanted(&[with(theirs).1]), 1e-6),
            "{id}"
        );
    }
}

/// So loud, high and slow that each order sounds different.
fn in_order(places: [f64; ALL.len()]) -> Vec<(u16, f64)> {
    let mut knobs = [
        &SAWS[..],
        &[
            (6503, 12.),
            (6602, -40.),
            (6603, 20.),
            (6606, 12.),
            (6303, 6.),
            (6309, 60.),
            // A higher one bends so much that it hides a click.
            (6003, 0.),
        ],
    ]
    .concat();
    for (effect, place) in ALL.into_iter().zip(places) {
        knobs.extend([(effect, 1.), (effect + 1, place)]);
    }
    knobs
}

fn is_same(a: &Sound, b: &Sound, tolerance: f32) -> bool {
    let mut frames = a.iter().flatten().zip(b.iter().flatten());
    frames.all(|(a, b)| (a - b).abs() < tolerance)
}

/// The first, the second and so on, in the order of their ids.
fn by_id() -> [f64; ALL.len()] {
    std::array::from_fn(|i| i as f64 + 1.)
}

#[test]
fn equal_places_follow_the_id() {
    let sound = |places| play(&in_order(places), 24000, &chord(12000));
    let wanted = sound(by_id());
    assert!(sound([50.; ALL.len()]) == wanted);
    // From the lowest to the highest.
    assert!(sound(by_id().map(|place| 50. - place)) != wanted);
    let [mut last_is_first, mut equal] = [by_id(), [50.; ALL.len()]];
    (last_is_first[ALL.len() - 1], equal[ALL.len() - 1]) = (0., 49.);
    assert!(sound(equal) == sound(last_is_first) && sound(equal) != wanted);
}

/// Told by an effect of the mixer behind the synth, which has the other one inside.
#[test]
fn a_higher_place_is_further_behind() {
    let loud = [&SAWS[..], &[(COMPRESSOR, 1.), (6602, -40.), (6606, 12.)]].concat();
    let compressed = play(&loud, 24000, &chord(12000));
    let echoes = [(1, 6.), (10, 0.), (11, 100.)];
    let echoes = in_the_mixer(Effect::Delay, &echoes, &compressed, &[]);
    let both = |place| {
        let delay = [(DELAY, 1.), (DELAY + 1, place), (6303, 6.), (6309, 100.)];
        play(&[&loud[..], &delay].concat(), 24000, &chord(12000))
    };
    assert!(both(51.) == echoes && both(49.) != echoes);
}

/// A low sine. All that is sudden in it comes from somebody who turns a knob.
const TONE: [(u16, f64); 2] = [(4000, 0.), (4115, 100.)];

/// The hardest bend in a wave. A click of any height has one that is as high.
fn corner(samples: &[f32]) -> f64 {
    let bends = samples.windows(3).map(|x| (x[2] - 2. * x[1] + x[0]).abs());
    bends.fold(0., f32::max).into()
}
fn loudest(samples: &[f32]) -> f64 {
    samples
        .iter()
        .fold(0_f32, |most, x| most.max(x.abs()))
        .into()
}

/// Whatever frame it is that knobs turn in, no click is louder than -50 dB of the sound.
fn check_for_clicks(name: &str, knobs: Knobs, turns: impl Fn(usize) -> Vec<NoteEvent>) {
    let plain = play(knobs, 36000, &[on(0, 40)]);
    for frame in (24000..24800).step_by(97) {
        let events = [vec![on(0, 40)], turns(frame)].concat();
        let sound = play(knobs, 36000, &events);
        for (plain, sound) in plain.iter().zip(&sound) {
            assert!(plain[..frame] == sound[..frame] && plain[frame..] != sound[frame..]);
            let sound = &sound[12000..];
            let click = decibels(corner(sound) / loudest(sound));
            assert!(click < -50., "{name} at {frame}: {click:.1} dB");
        }
    }
}

#[test]
fn a_switch_does_not_click() {
    for effect in ALL {
        // The echo is there again within the time, and must not begin with a click either.
        let loud = [
            (6503, 12.),
            (6602, -30.),
            (6303, 6.),
            (6309, 100.),
            (6408, 100.),
            (6103, 100.),
            (6104, 80.),
            (6105, 100.),
            (6205, 80.),
            (6206, 100.),
        ];
        let knobs = [&TONE[..], &[(effect, 1.)], &loud];
        check_for_clicks(&format!("the switch {effect}"), &knobs.concat(), |frame| {
            vec![turn(frame, effect, 0.), turn(frame + 1000, effect, 1.)]
        });
    }
}

#[test]
fn a_new_order_does_not_click() {
    // The first and the last change places.
    let turns = |frame| {
        let turn = |effect: u16, value| turn(frame, effect + 1, value);
        vec![turn(ALL[0], 0.9), turn(COMPRESSOR, 0.)]
    };
    let knobs = [&TONE[..], &in_order(by_id())[4..]].concat();
    check_for_clicks("a new order", &knobs, turns);
    // In the end it is the order that somebody else hears who opens the song now.
    let there = play(&knobs, 12000, &[vec![on(0, 40)], turns(0)].concat());
    let mut places = by_id();
    (places[0], places[ALL.len() - 1]) = (90., 0.);
    let knobs = [&TONE[..], &in_order(places)[4..]].concat();
    assert!(there == play(&knobs, 12000, &[on(0, 40)]));
}

/// Also when the next one comes before the last one is done.
#[test]
fn many_new_orders_end_in_the_last_one() {
    let without_echo = [(DELAY, 0.), (REVERB, 0.)];
    let last = |places| {
        play(
            &[&in_order(places)[..], &without_echo].concat(),
            96000,
            &chord(96000),
        )
    };
    let wanted = last(by_id());
    for pause in [32, 100, 250, 400] {
        let mut events = chord(96000);
        for i in 0..40 {
            let effect = ALL[i * 3 % 7];
            let place = if i < 33 { i * 5 % 11 } else { i * 3 % 7 + 1 };
            events.push(turn(1000 + i * pause, effect + 1, place as f32 * 0.01));
        }
        events.sort_by_key(|event| event.offset);
        let sound = play(
            &[&in_order([50.; 7])[..], &without_echo].concat(),
            96000,
            &events,
        );
        let end = |sound: &Sound| sound.each_ref().map(|side| side[72000..].to_vec());
        assert!(is_same(&end(&sound), &end(&wanted), 1e-3), "every {pause}");
    }
    let [mut other, reverse] = [by_id(), by_id().map(|place| 8. - place)];
    other.swap(0, 6);
    assert!(!is_same(&last(other), &wanted, 1e-3) && !is_same(&last(reverse), &wanted, 1e-3));
}

/// Without a loud moment in which something is away that holds the sound down.
#[test]
fn nothing_is_louder_on_its_way() {
    let many = [33, 40, 45, 49, 52, 57, 61, 64].map(|key| on(0, key));
    // The echo tells what the delay has heard meanwhile.
    let echo = [(DELAY, 1.), (6303, 6.), (6309, 100.)];
    let reverb = [(REVERB, 1.)];
    let saws = [(4102, 200. / 3.), (4130, 1.), (4132, 200. / 3.)];
    let check = |name: &str, knobs: Knobs, id, value| {
        let sound = play(
            knobs,
            48000,
            &[&many[..], &[turn(24000, id, value)]].concat(),
        );
        for side in sound {
            let [before, way, after] = [12000..24000, 24000..40000, 40000..48000]
                .map(|frames| decibels(loudest(&side[frames])));
            let more = way - before.max(after);
            assert!(more < 3., "{name}, {id} to {value}: {more:.1} dB");
        }
    };
    let compressed = [&in_order(by_id())[..], &[(6503, 0.), (6606, 0.)]].concat();
    let cut = [
        &saws[..],
        &[(EQ, 1.), (6502, 2000.), (6503, -24.), (REVERB, 1.)],
    ]
    .concat();
    for place in [0., 1.] {
        for effect in ALL {
            check("a compressor", &compressed, effect + 1, place);
        }
        check("an equalizer that cuts", &cut, EQ + 1, place);
    }
    for amount in [12., 24.] {
        for (sound, room) in [(&[][..], &echo[..]), (&saws, &echo), (&saws, &reverb)] {
            let knobs = [sound, room, &[(DRIVE, 1.), (6003, amount)]].concat();
            for (id, way) in [(DRIVE + 1, 1.), (6002, 0.5), (6002, 1.)] {
                let value = along(id, way) as f32;
                check(&format!("a drive of {amount} dB"), &knobs, id, value);
            }
        }
    }
}

#[test]
fn a_new_type_does_not_click() {
    // Soft bends the tone, and Hard leaves it as it is.
    let knobs = [&TONE[..], &[(DRIVE, 1.), (6003, 0.)]].concat();
    let hard = |frame| vec![turn(frame, 6002, along(6002, 0.5) as f32)];
    check_for_clicks("a new type", &knobs, hard);
    let there = play(&knobs, 12000, &[vec![on(0, 40)], hard(0)].concat());
    let knobs = [&knobs[..], &[(6002, 1.)]].concat();
    assert!(there == play(&knobs, 12000, &[on(0, 40)]));
}

/// Nobody notices a hole in a tone that goes on.
#[test]
fn a_new_order_leaves_no_gap() {
    // Both of them change nothing, so that all one could hear is the way from one to the other.
    let still = [(4115, 50.), (EQ, 1.), (COMPRESSOR, 1.), (6602, 0.)];
    let plain = play(&still, 36000, &[on(0, 60)]);
    let moved = play(&still, 36000, &[on(0, 60), turn(24000, COMPRESSOR + 1, 0.)]);
    for (plain, moved) in plain.iter().zip(&moved) {
        let mut frames = plain.iter().zip(moved);
        assert!(frames.all(|(plain, moved)| (plain - moved).abs() < 1e-4));
    }
}

#[test]
fn echoes_outlive_one_that_moves_past_them() {
    let notes = chord(12000);
    let moves = [&notes[..], &[turn(20000, EQ + 1, 0.9)]].concat();
    for echo in [DELAY, REVERB] {
        // The equalizer changes nothing, so one can only hear what it does to the other.
        let knobs = [&SAWS[..], &[(echo, 1.), (EQ, 1.)]].concat();
        let still = play(&knobs, 72000, &notes);
        assert!(rms(&still[0][24000..36000]) > 0.01);
        assert!(
            is_same(&play(&knobs, 72000, &moves), &still, 1e-4),
            "{echo}"
        );
    }
}

#[test]
fn one_that_comes_on_is_empty() {
    let knobs = [&TONE[..], &[(DELAY, 1.), (6303, 13.), (6309, 100.)]].concat();
    let notes = [on(0, 60), off(2000, 60)];
    // The echo comes after half a second, in frame 24000.
    let echo = play(&knobs, 36000, &notes);
    assert!(rms(&echo[0][24000..26000]) > 0.3);
    let events = [&notes[..], &[turn(8000, DELAY, 0.), turn(12000, DELAY, 1.)]].concat();
    assert_eq!(loudest(&play(&knobs, 36000, &events)[0][6000..]), 0.);
    // So are the others that ring. The Phaser does it longest where it is lowest.
    let ringing = [
        (6104, 100.),
        (6105, 100.),
        (6204, 20.),
        (6205, 100.),
        (6206, 100.),
    ];
    for effect in [CHORUS, PHASER, REVERB] {
        let knobs = [&TONE[..], &[(effect, 1.)], &ringing].concat();
        let notes = [on(0, 60), off(2000, 60)];
        assert!(loudest(&play(&knobs, 12000, &notes)[0][8000..]) > 1e-5);
        let events = [
            &notes[..],
            &[turn(5000, effect, 0.), turn(6000, effect, 1.)],
        ]
        .concat();
        let sound = play(&knobs, 12000, &events);
        assert_eq!(loudest(&sound[0][6000..]), 0., "{effect}");
    }
    // Their knobs are where they were turned to in the meantime.
    for (id, value) in [(6304, 0.1), (6308, 0.3), (6503, 0.9), (6602, 0.1)] {
        let effect = id / 100 * 100;
        let knobs = [&SAWS[..], &[(effect, 1.), (6302, 0.), (6309, 100.)]].concat();
        let parameter = Instrument::WaveSynth.parameter(id).unwrap();
        let there = [&knobs[..], &[(id, parameter.from_unit(value.into()))]].concat();
        // They look at their knobs in each second step.
        for end in [3000, 3032] {
            let switch = [turn(end, effect, 0.), turn(8000, effect, 1.)];
            let notes = with(chord(20000), &switch);
            let turned = with(notes.clone(), &[turn(5000, id, value)]);
            let [wanted, sound] = [play(&there, 24000, &notes), play(&knobs, 24000, &turned)]
                .map(|sound| sound.map(|side| side[4000..].to_vec()));
            assert!(is_same(&sound, &wanted, 1e-5), "{id} {end}");
        }
    }
    // And the same after the whole instrument was off.
    let mut player = Player::new(&knobs);
    player.play(12000, &notes);
    player.processor.silence();
    assert_eq!(loudest(&player.play(24000, &[])[0]), 0.);
}

/// A delay that feeds itself more than it loses, and a drive that makes it louder.
#[test]
fn loud_feedback_stays_in_bounds() {
    for place in [10., 90.] {
        let knobs = [
            &SAWS[..],
            &[(DELAY, 1.), (6303, 4.), (6305, 110.), (6309, 100.)],
            &[(DRIVE, 1.), (DRIVE + 1, place), (6002, 1.), (6003, 24.)],
        ];
        let sound = play(&knobs.concat(), 10 * RATE, &chord(5 * RATE));
        for side in sound {
            let peak = decibels(loudest(&side));
            assert!(
                side.iter().all(|x| x.is_finite()) && peak < 12.,
                "{peak:.1} dB"
            );
        }
    }
}

/// Alike on both sides, and with nothing in it that beats.
const MONO: [(u16, f64); 3] = [(4000, 0.), (4102, 200. / 3.), (4113, 0.)];

fn middle_and_difference([left, right]: &Sound) -> Sound {
    [1., -1.].map(|sign| {
        let sides = left.iter().zip(right);
        sides
            .map(|(left, right)| 0.5 * (left + sign * right))
            .collect()
    })
}

#[test]
fn chorus_is_wide_and_mono_safe() {
    let dry = play(&MONO, 10 * RATE, &chord(10 * RATE));
    assert!(dry[0] == dry[1]);
    for (depth, feedback) in [(40., 0.), (100., 0.), (40., 100.), (100., 100.)] {
        let own = [(CHORUS, 1.), (6103, depth), (6104, feedback)];
        let sound = play(&[&MONO[..], &own].concat(), 10 * RATE, &chord(10 * RATE));
        let [middle, difference] = middle_and_difference(&sound);
        let wide = decibels(rms(&difference) / rms(&middle));
        // A tenth of a second at a time.
        let parts = middle.chunks(RATE / 10).zip(dry[0].chunks(RATE / 10));
        let lost = parts.map(|(middle, dry)| decibels(rms(middle) / rms(dry)));
        let lost = lost.fold(f64::MAX, f64::min);
        let name = format!("{depth} % {feedback} %");
        assert!(lost > -6., "{name}: {lost:.1} dB");
        assert!(wide > -10., "{name}: {wide:.1} dB");
    }
}

/// What differs between the sides down there gets lost in many rooms. So a bass stays in the
/// middle on all its keys, and about as loud as it is.
#[test]
fn chorus_leaves_the_lows_in_the_middle() {
    // A sine on each key, up to 117 Hz.
    let heard = |key, knobs: Knobs| {
        let sound = play(&[&TONE[..], knobs].concat(), 4 * RATE, &[on(0, key)]);
        middle_and_difference(&sound).map(|part| rms(&part))
    };
    for (depth, softer) in [(40., 13.), (100., 7.)] {
        let strong = [(CHORUS, 1.), (6103, depth), (6105, 100.)];
        for key in 28..=46 {
            let [[dry, _], [middle, difference]] = [heard(key, &[]), heard(key, &strong)];
            let [wide, louder] = [decibels(difference / middle), decibels(middle / dry)];
            let name = format!("{depth} %, key {key}");
            assert!(wide < -softer, "{name}: {wide:.1} dB");
            assert!(louder.abs() < 4., "{name}: {louder:.1} dB");
        }
        let [middle, difference] = heard(72, &strong);
        assert!(decibels(difference / middle) > -6., "{depth} %");
    }
}

#[test]
fn feedback_dies_out() {
    let feedback = [(6104, 100.), (6105, 100.), (6205, 100.), (6206, 100.)];
    for effect in [CHORUS, PHASER] {
        let knobs = [&SAWS[..], &[(effect, 1.)], &feedback].concat();
        let sound = play(&knobs, 12 * RATE, &chord(RATE));
        for side in sound {
            assert!(rms(&side[RATE + 2000..RATE + 4000]) > 1e-4, "{effect}");
            assert_eq!(loudest(&side[11 * RATE + 2000..]), 0., "{effect}");
        }
    }
}

/// The swing of Chorus and Phaser belongs to a place of the song.
#[test]
fn two_starts_swing_alike() {
    let own = [(CHORUS, 1.), (6102, 0.7), (PHASER, 1.), (6202, 1.3)];
    let knobs = [&SAWS[..], &own].concat();
    let sound = |start: usize, note: usize| {
        let mut player = Player::new(&knobs);
        player.frame = start;
        let mut sound = player.play(note - start + 24000, &[on(note - start, 45)]);
        sound.each_mut().map(|side| side.split_off(note - start))
    };
    let from_the_first_bar = sound(0, 96000);
    assert!(is_same(&from_the_first_bar, &sound(70001, 96000), 1e-4));
    // Not only because nothing swings.
    let mut late = Player::new(&knobs);
    late.frame = 30000;
    let late = late.play(24000, &[on(0, 45)]);
    assert!(!is_same(&from_the_first_bar, &late, 1e-4));
}

/// Each turn of Cycle is such a jump, and so is the end of the song in a bounce.
#[test]
fn a_jump_of_the_song_changes_nothing_that_rings() {
    let loud = [(6104, 80.), (6105, 100.), (6205, 80.), (6206, 100.)];
    for effect in ALL {
        let knobs = [&SAWS[..], &[(effect, 1.)], &loud].concat();
        let sound = |jump: Option<usize>| {
            let mut player = Player::new(&knobs);
            player.play(24000, &chord(24000));
            player.frame = jump.unwrap_or(player.frame);
            player.play(24000, &CHORD.map(|key| off(12000, key)))
        };
        let wanted = sound(None);
        assert!(rms(&wanted[0]) > 0.01);
        for to in [0, 96000] {
            assert!(sound(Some(to)) == wanted, "{effect} to {to}");
        }
    }
}

/// Everything on, and all of it moves.
fn storm() -> Vec<NoteEvent> {
    let mut events = chord(9000);
    for i in 0..60 {
        let frame = 151 * i + 37;
        for (n, effect) in ALL.into_iter().enumerate() {
            let value = ((7 * i + 3 * n) % 11) as f32 / 10.;
            // The switch, the place and a knob.
            match (i + n) % 4 {
                0 => events.push(turn(frame, effect, value.round())),
                1 => events.push(turn(frame, effect + 1, value)),
                knob => {
                    let id = effect + knob as u16;
                    events.push(turn(frame, id, along(id, value.into()) as f32));
                }
            }
        }
    }
    events.sort_by_key(|event| event.offset);
    events
}

#[test]
fn equal_in_every_block_size() {
    let sound = |block| {
        let mut player = Player::new(&turned(&ALL));
        player.block = block;
        player.play(15000, &storm())
    };
    let whole = sound(512);
    assert!(rms(&whole[0]) > 0.01);
    for block in [1, 7, 64, 480] {
        assert!(sound(block) == whole, "{block}");
    }
}

#[test]
fn nothing_is_allocated() {
    let before = allocation_violations();
    let mut player = Player::new(&turned(&ALL));
    assert!(rms(&player.play(15000, &storm())[0]) > 0.01);
    let _guard = AudioThreadGuard::enter();
    assert_eq!(player.processor.latency(), 0);
    player.processor.has_pending_echo();
    player.processor.reset();
    player.processor.silence();
    assert_eq!(allocation_violations(), before);
}

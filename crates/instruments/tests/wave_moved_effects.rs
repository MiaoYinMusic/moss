//! Check the effects inside the Wave Synth while sources move their knobs. They get what the
//! newest voice makes of the knobs, or the last one that there was.

mod player;

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, Engine, NoteEvent as Event,
    NoteKind::{Control, On},
    Plan, PlanNote, PlanTrack, Tail, TrackKey, Transport, allocation_violations,
    render_offline_with,
};
use moss_instruments::{
    Instrument::WaveSynth,
    create,
    wave::{Part, SOURCES, TARGETS, pair},
};
use moss_project_model::{Bpm, TICKS_PER_QUARTER as BEAT, TempoMap, Ticks, TimeSignature};
use player::*;
use std::time::{Duration, Instant};

const DRIVE: u16 = 6000;
const CHORUS: u16 = 6100;
const PHASER: u16 = 6200;
const DELAY: u16 = 6300;
const REVERB: u16 = 6400;
const EQ: u16 = 6500;
const COMPRESSOR: u16 = 6600;
const DELAY_MIX: u16 = 6309;
/// The places in the menus Shape and Mode.
const SAW_UP: f64 = 2.;
const SQUARE: f64 = 4.;
const FREE: f64 = 0.;

type Knobs<'a> = &'a [(u16, f64)];
type Sound = [Vec<f32>; 2];

fn targets() -> impl Iterator<Item = u16> {
    let all = TARGETS.into_iter();
    all.filter(|target| (DRIVE..7000).contains(target))
}

/// The effect of this target alone, so that each of its knobs is heard, behind a loud low sine.
fn around(target: u16) -> Vec<(u16, f64)> {
    let effect = target / 100 * 100;
    let own: Knobs = match effect {
        CHORUS => &[(6104, 50.)],
        PHASER => &[(6205, 50.)],
        DELAY => &[(6302, 0.), (6304, 40.), (DELAY_MIX, 50.)],
        REVERB => &[(6408, 50.)],
        EQ => &[(6503, 9.), (6505, 9.), (6507, 9.)],
        COMPRESSOR => &[(6602, -30.)],
        _ => &[],
    };
    [&[(4000, 0.), (4115, 100.), (effect, 1.)], own].concat()
}

fn name_of(target: u16) -> String {
    let knob = WaveSynth.parameter(target).unwrap();
    format!("{} {}", knob.group, knob.name)
}

/// The greatest difference between two sounds.
fn between(a: &Sound, b: &Sound) -> f32 {
    let frames = a.iter().flatten().zip(b.iter().flatten());
    frames.fold(0., |most, (a, b)| most.max((a - b).abs()))
}

fn join(mut a: Vec<Event>, b: &[Event]) -> Vec<Event> {
    a.extend(b);
    a.sort_by_key(|event| event.offset);
    a
}

/// Macro 1 does to each knob what a hand does.
#[test]
fn every_target_answers() {
    let notes = [on(0, 45), off(9000, 45), on(12000, 57)];
    for target in targets() {
        let knobs = around(target);
        let sound = |more: Knobs| Player::new(&[&knobs, more].concat()).play(24000, &notes);
        let knob = WaveSynth.parameter(target).unwrap();
        let set = knobs.iter().rfind(|(id, _)| *id == target);
        let place = knob.to_unit(set.map_or(knob.default, |(_, value)| *value));
        let amount = if place > 0.5 { -40. } else { 40. };
        let route = route("Macro 1", target, amount);
        let plain = sound(&[]);
        let name = name_of(target);
        assert!(sound(&[route]) == plain, "{name}: the macro is at 0");
        let moved = sound(&[route, (4010, 100.)]);
        assert!(between(&moved, &plain) > 1e-3, "{name}");
        let turned = sound(&[(target, knob.from_unit(place + amount * 0.01))]);
        let off = between(&moved, &turned);
        assert!(off < 1e-4, "{name}: {off}");
    }
}

/// A square in the time of the beats does what a curve does that turns the knob in the steps in
/// which the square turns.
#[test]
fn an_lfo_moves_an_effect_in_time() {
    let lfo = [(4400, SQUARE), (4402, 1.), (4403, 10.), (4404, FREE)];
    for target in [6003, DELAY_MIX, 6403, 6502, 6602] {
        // An eighth is 12000 frames long. Its first half is up, and a step hears what the
        // source says at its end.
        let turns = (1..9).map(|half| {
            let frame = (half * 6000_usize).div_ceil(32) * 32 - 32;
            turn(
                frame,
                target.into(),
                if half % 2 == 0 { 0.75 } else { 0.25 },
            )
        });
        let turns: Vec<_> = turns.collect();
        let notes = [on(0, 45), off(20000, 45), on(26000, 52), off(40000, 52)];
        let middle = WaveSynth.parameter(target).unwrap();
        let knobs = [&around(target)[..], &lfo].concat();
        let still = [&knobs[..], &[(target, middle.from_unit(0.75))]].concat();
        let moved = [(target, middle.from_unit(0.5)), route("LFO 1", target, 50.)];
        let moved = [&knobs[..], &moved].concat();
        let turned = Player::new(&still).play(48000, &join(notes.to_vec(), &turns));
        let moved = Player::new(&moved).play(48000, &notes);
        let still = Player::new(&still).play(48000, &notes);
        let name = name_of(target);
        assert!(between(&turned, &still) > 0.01, "{name}");
        let off = between(&turned, &moved);
        assert!(off < 1e-4, "{name}: {off}");
    }
}

#[test]
fn the_newest_voice_moves_the_effects() {
    let knobs = [&around(DELAY_MIX)[..], &[(DELAY_MIX, 0.)]].concat();
    let struck = |frame, key, velocity| event(frame, key, On { velocity });
    // The second one ends before the first, and the echo of the third outlives it.
    let notes = [
        struck(0, 45, 1.),
        struck(6400, 52, 0.25),
        off(12800, 52),
        off(25600, 45),
        struck(32000, 57, 0.5),
        off(33600, 57),
    ];
    // A voice is over when its release of 30 ms is, which is 1440 frames.
    let turns = [(0, 1.), (6400, 0.25), (14240, 1.), (32000, 0.5)];
    let turns = turns.map(|(frame, value)| turn(frame, DELAY_MIX.into(), value));
    let moved = [&knobs[..], &[route("Velocity", DELAY_MIX, 100.)]].concat();
    let moved = Player::new(&moved).play(48000, &notes);
    let turned = Player::new(&knobs).play(48000, &join(turns.to_vec(), &notes));
    let off = between(&moved, &turned);
    assert!(off < 1e-4, "{off}");
    let still = Player::new(&knobs).play(48000, &join(turns[..1].to_vec(), &notes));
    assert!(between(&moved, &still) > 0.05);
}

/// A bounce, a frozen track and playback are the same. A bounce with plug-ins in it plays for a
/// while and goes back, and in Moss the song has stood still or played before.
#[test]
fn each_start_sounds_alike() {
    let notes = [on(0, 45), off(9000, 45), on(12000, 57), off(20000, 57)];
    let sound = |player: &mut Player| player.play(36000, &notes);
    let go_back = |player: &mut Player| {
        player.synth.reset();
        (player.playing, player.frame) = (true, 0);
    };
    for (mode, sync) in [(FREE, 0.), (FREE, 1.), (1., 0.)] {
        for target in targets() {
            let lfo = [(4401, 3.3), (4402, sync), (4404, mode)];
            let route = route("LFO 1", target, 60.);
            // The echo has to end before the song starts again.
            let short = [(6305, 20.), (6404, 0.5)];
            let knobs = [&around(target)[..], &short, &lfo, &[route]].concat();
            let first = sound(&mut Player::new(&knobs));
            assert!(rms(&first[0]) > 1e-3);

            let mut led_in = Player::new(&knobs);
            led_in.play(3 * 512, &[]);
            led_in.frame = 0;

            let mut stood = Player::new(&knobs);
            stood.playing = false;
            stood.play(5000, &[]);
            go_back(&mut stood);

            let mut again = Player::new(&knobs);
            again.play(20011, &notes);
            again.synth.reset();
            again.playing = false;
            again.play(10 * 48000, &[]);
            go_back(&mut again);

            for (what, player) in [
                ("after a lead-in", &mut led_in),
                ("after it stood", &mut stood),
                ("after it played", &mut again),
            ] {
                let off = between(&sound(player), &first);
                assert_eq!(off, 0., "{} {mode} {sync} {what}", name_of(target));
            }
        }
    }
}

/// Some plug-ins want to hear the song play before the first note.
struct Cold;

impl AudioProcessor for Cold {
    fn lead_in(&self) -> Duration {
        Duration::from_millis(50)
    }

    fn process(&mut self, _: &Transport, _: &[Event], _: Instant, _: &mut [f32], _: &mut [f32]) {}
}

type Processors = Vec<(TrackKey, usize, Box<dyn AudioProcessor>)>;

/// Notes for a Wave Synth, beside a track without any.
fn song(tempo: f64, notes: &[(Ticks, Ticks, u8)]) -> Plan {
    let notes = notes.iter().map(|(start, end, key)| PlanNote {
        start: *start,
        end: *end,
        key: *key,
        velocity: 1.,
    });
    let track = |key, notes| PlanTrack {
        key,
        is_instrument: true,
        notes,
        ..Default::default()
    };
    Plan {
        tempo: Bpm::new(tempo).unwrap().into(),
        tracks: vec![
            track(1, PlanNote::sorted(notes)),
            track(2, PlanNote::sorted([])),
        ],
        ..Default::default()
    }
}

fn synth(knobs: Knobs) -> Processors {
    vec![(1, 0, create(WaveSynth, RATE, knobs, vec![]).0)]
}

/// Three seconds with the engine of Moss. Its blocks are shorter than those of a bounce.
fn played(plan: &Plan, knobs: Knobs, from: Ticks) -> Vec<f32> {
    let mut engine = Engine::offline(plan.clone(), RATE);
    for (track, slot, processor) in synth(knobs) {
        engine.set_processor(track, slot, Some(processor));
    }
    engine.advance(Duration::from_millis(105));
    engine.seek(from);
    engine.play();
    engine.advance(Duration::from_secs(3))
}

/// The effects ring behind the last note, and the source moves on.
#[test]
fn a_bounce_sounds_as_it_is_played() {
    // The second one starts in the middle between two frames.
    for (tempo, from) in [(120., 0), (128., BEAT / 8)] {
        let notes = [
            (from, from + BEAT / 2, 45),
            (from + BEAT, from + 2 * BEAT, 57),
        ];
        let plan = song(tempo, &notes);
        for (mode, sync) in [(FREE, 0.), (FREE, 1.), (1., 0.)] {
            for target in [6103, 6203, 6204, 6304, DELAY_MIX, 6403, 6408, 6502, 6606] {
                let lfo = [(4401, 3.3), (4402, sync), (4404, mode)];
                // The echoes follow Time as fast as a tape can. From far away they would not be
                // back when the song ends.
                let amount = if target == 6304 { 10. } else { 60. };
                let route = route("LFO 1", target, amount);
                // They all ring behind the song.
                let echo = [(DELAY, 1.), (6302, 0.), (6305, 60.)];
                // Playback has a limiter, and a file has none.
                let level = (4000, -15.);
                let knobs = [&echo[..], &around(target), &lfo, &[route, level]].concat();
                let live = played(&plan, &knobs, from);
                let tail = Tail::Playing { may_return: false };
                for (tail, has_cold) in
                    [(tail, false), (Tail::Stopped, false), (Tail::Stopped, true)]
                {
                    let mut processors = synth(&knobs);
                    if has_cold {
                        processors.push((2, 0, Box::new(Cold)));
                    }
                    let range = from..from + 2 * BEAT;
                    let file =
                        render_offline_with(&plan, processors, range, tail, 0, RATE, |_| true)
                            .unwrap();
                    let name = name_of(target);
                    let rings = file.samples.len() / 2 - file.tail_start;
                    assert!(rings > 4000, "{name}");
                    let same = file.samples.iter().zip(&live).take_while(|(a, b)| a == b);
                    let same = same.count();
                    assert!(
                        same >= live.len().min(file.samples.len()),
                        "{tempo} {name} {mode} {sync} {tail:?} {has_cold}: until frame {}",
                        same / 2
                    );
                }
            }
        }
    }
}

/// LFOs in time go faster from there on, wherever the blocks of the engine end.
#[test]
fn a_new_time_signature_or_tempo_counts_from_its_frame() {
    let bpm = |tempo| Bpm::new(tempo).unwrap();
    let notes: Vec<_> = (0..6)
        .map(|i| (i * BEAT, i * BEAT + BEAT / 2, 45))
        .collect();
    let mut shorter = song(133., &notes);
    shorter.bars.set(4 * BEAT, TimeSignature::new(3, 4));
    let mut faster = song(97.3, &notes);
    faster.tempo = TempoMap::new(bpm(97.3), [(3 * BEAT + 1234, bpm(150.), None)]);
    for (plan, note) in [(shorter, 21.), (faster, 7.)] {
        // In a note of two bars, or of a sixteenth.
        let lfo = [(4402, 1.), (4403, note), (4404, FREE)];
        let more = [route("LFO 1", 4115, 60.), (4000, -15.)];
        let knobs = [&lfo[..], &more].concat();
        let live = played(&plan, &knobs, 0);
        let processors = synth(&knobs);
        let file = render_offline_with(
            &plan,
            processors,
            0..8 * BEAT,
            Tail::Stopped,
            0,
            RATE,
            |_| true,
        )
        .unwrap();
        let same = file.samples.iter().zip(&live).take_while(|(a, b)| a == b);
        assert_eq!(same.count(), live.len(), "{note}");
    }
}

/// The hardest bend in a wave. A click of any height has one that is as high.
fn corner(samples: &[f32]) -> f32 {
    let bends = samples.windows(3).map(|x| (x[2] - 2. * x[1] + x[0]).abs());
    bends.fold(0., f32::max)
}
fn loudest(samples: &[f32]) -> f32 {
    samples.iter().fold(0., |most, x| most.max(x.abs()))
}
fn decibels(ratio: f32) -> f32 {
    20. * ratio.log10()
}

/// How much harder a sound bends than another one, in decibels under the louder of the two.
fn click(sound: &[f32], smooth: &[f32]) -> f32 {
    let more = corner(sound) - corner(smooth);
    decibels(more.max(0.) / loudest(sound).max(loudest(smooth)))
}

/// A square and a saw jump, and a sine goes the same way as far.
#[test]
fn a_jump_of_a_source_does_not_click() {
    for target in targets() {
        // 7.3 Hz, so that it jumps at many places of the wave.
        let lfo = [(4401, 7.3), route("LFO 1", target, 100.)];
        let knobs = [&around(target)[..], &lfo].concat();
        let sound = |shape| {
            let knobs = [&knobs[..], &[(4400, shape)]].concat();
            let sound = Player::new(&knobs).play(48000, &[on(0, 40)]);
            // Without the start of the note.
            sound.map(|side| side[12000..].to_vec())
        };
        let smooth = sound(0.);
        for shape in [SAW_UP, SQUARE] {
            for (sound, smooth) in sound(shape).iter().zip(&smooth) {
                let click = click(sound, smooth);
                assert!(click < -40., "{} {shape}: {click:.1} dB", name_of(target));
            }
        }
    }
}

/// An LFO turns any number of knobs in the same step, but nobody has loaded a preset then.
#[test]
fn a_source_that_moves_four_knobs_does_not_let_an_echo_jump() {
    let knobs = |more: Knobs| {
        let moves = [6304, 6305, 6307].map(|target| route("LFO 1", target, 10.));
        [&around(DELAY)[..], &[(4401, 2.)], &moves, more].concat()
    };
    let sound = |more: Knobs| Player::new(&knobs(more)).play(48000, &[on(0, 45)]);
    let three = sound(&[]);
    // So far above the tone the High Cut takes nothing away from it, wherever it is.
    let four = sound(&[route("LFO 1", 6308, 1.)]);
    let apart = decibels(between(&three, &four) / loudest(&three.concat()));
    assert!(apart < -60., "{apart:.1} dB");
}

/// The song goes to where it plays, and an effect rings on.
#[test]
fn a_start_does_not_click_in_an_echo() {
    for target in targets() {
        // At the start the source jumps from its middle to where the song has it. That is at the
        // bottom, because a ring that jumps to a higher tone bends harder without a click.
        let lfo = [(4400, SAW_UP), (4401, 0.5), (4404, FREE)];
        let more = [(6305, 100.), (6104, 100.), (6205, 100.)];
        // The start of the note comes back as an echo while we look, so it is a soft one.
        let soft = [(4300, 60.)];
        let moves = [route("LFO 1", target, 100.)];
        let knobs = [&around(target)[..], &more, &soft, &lfo, &moves].concat();
        for gone in [0, 5, 16, 27] {
            let mut player = Player::new(&knobs);
            player.play(9000, &[on(0, 40), off(7000, 40)]);
            player.synth.reset();
            player.playing = false;
            let before = player.play(500 + gone, &[]);
            (player.playing, player.frame) = (true, 960 + gone);
            let after = player.play(3000, &[]);
            for (before, after) in before.iter().zip(&after) {
                let all = [&before[..], after].concat();
                // Where it is quiet, nothing rings that could click.
                if loudest(&all) > 1e-3 {
                    let click = click(&all[before.len() - 100..][..500], before);
                    assert!(click < -40., "{} {gone}: {click:.1} dB", name_of(target));
                }
            }
        }
    }
}

fn all_sound_off(frame: usize) -> Event {
    let (controller, value) = (120, 0.);
    event(frame, 0, Control { controller, value })
}

/// It can come in the middle of a step, and a new note right behind it.
#[test]
fn after_all_sound_off_the_effects_go_on() {
    let knobs = [(4000, 0.), (DELAY, 1.), (6303, 13.), (DELAY_MIX, 100.)];
    for frame in [1024, 1000, 1040] {
        let notes = [on(0, 60), all_sound_off(frame), on(frame + 1, 60)];
        // The echo is half a second late.
        let sound = Player::new(&knobs).play(frame + 24000, &notes);
        assert_eq!(loudest(&sound[0]), 0., "{frame}");
    }
}

/// While nothing sounds, no voice says what the sources make of their knobs.
#[test]
fn after_all_sound_off_the_sources_still_move_the_effects() {
    const AMOUNT: u16 = 6003;
    let macro_1 = [(4010, 100.), route("Macro 1", AMOUNT, 100.)];
    let knobs = [&[(DRIVE, 1.), (AMOUNT, 0.)], &macro_1[..]].concat();
    // The rate of an LFO that moves nothing, in the same step or long before.
    let sound = |turned| {
        let note = [turn(turned, 4501, 0.3), all_sound_off(3210), on(3210, 48)];
        Player::new(&knobs).play(9600, &note)
    };
    assert_eq!(between(&sound(3205), &sound(2000)), 0.);
}

/// All seven, and each target moved by some of the sources.
fn all_moved() -> Vec<(u16, f64)> {
    let switches = (DRIVE..7000).step_by(100).map(|effect| (effect, 1.));
    let mut knobs = vec![
        (4001, 4.),
        (4320, 50.),
        (4504, FREE),
        (4502, 1.),
        (4600, 5.),
    ];
    knobs.extend(switches);
    for (i, target) in targets().enumerate() {
        let source = i % SOURCES.len();
        let at = TARGETS.iter().position(|it| *it == target).unwrap();
        knobs.push((pair(source, at, Part::Amount), [40., -30., 25.][i % 3]));
    }
    knobs
}

#[test]
fn moved_effects_are_equal_in_every_block_size() {
    let before = allocation_violations();
    let notes = [
        on(0, 40),
        on(700, 64),
        off(5000, 40),
        on(5100, 52),
        off(9000, 64),
    ];
    // The second song starts in the middle between two frames.
    for (bpm, start) in [(120., 0.), (128., 0.125)] {
        let sound = |block| {
            let mut player = Player::new(&all_moved());
            (player.block, player.bpm, player.start) = (block, bpm, start);
            player.play(15000, &notes)
        };
        let whole = sound(512);
        assert!(rms(&whole[0]) > 0.01);
        for block in [1, 7, 64, 480] {
            assert!(sound(block) == whole, "{bpm} {block}");
        }
    }
    let mut player = Player::new(&all_moved());
    player.play(5000, &notes[..2]);
    // By hand, while two notes sound.
    for (id, _) in all_moved() {
        player.controls.set(id, 0.);
    }
    player.play(5000, &[]);
    let _guard = AudioThreadGuard::enter();
    player.synth.reset();
    player.synth.silence();
    assert_eq!(allocation_violations(), before);
}

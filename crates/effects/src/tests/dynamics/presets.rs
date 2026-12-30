//! Measure the presets of Compressor, Limiter, Gate and Gain with the music that each is for, and
//! write short files to listen to.

use super::*;
use crate::tests::music::{
    self, FRAMES, Sound,
    clips::{self, loudness},
    takes::{self, Take},
};
use Effect::Gain;
use std::ops::RangeInclusive;

/// Two bars, after two others that let everything settle, and what the meters have shown.
struct Played {
    sound: Sound,
    /// In dB, as the meter shows it while the part is loud.
    reduction: f64,
    most: f64,
}

fn through(effect: Effect, knobs: Knobs, sound: &Sound, key: Option<&Sound>) -> Played {
    const BLOCK: usize = 256;
    let (mut p, c) = create(effect, RATE, knobs);
    let late = c.latency() as usize;
    let mut out = vec![];
    let (mut weight, mut reduction, mut most) = (0., 0., 0_f64);
    for start in (0..2 * FRAMES + 2 * BLOCK).step_by(BLOCK) {
        let block = |of: &Sound, side: usize| -> [f32; BLOCK] {
            std::array::from_fn(|i| of[(start + i) % FRAMES][side] as f32)
        };
        if let Some(key) = key {
            p.side_chain(&block(key, 0), &block(key, 1));
        }
        let [mut l, mut r] = [0, 1].map(|side| block(sound, side));
        p.process(&TRANSPORT, &[], Instant::now(), &mut l, &mut r);
        let sides = l.into_iter().zip(r);
        out.extend(sides.map(|(l, r)| [f64::from(l), f64::from(r)]));
        if start >= FRAMES {
            let now = c.meters();
            let power = f64::from(now.level).powi(2);
            weight += power;
            reduction += power * f64::from(now.reduction);
            most = most.max(now.reduction.into());
        }
    }
    out.drain(..FRAMES + late);
    out.truncate(FRAMES);
    Played {
        sound: out,
        reduction: reduction / f64::max(weight, 1e-30),
        most,
    }
}

fn preset(effect: Effect, name: &str) -> Vec<(u16, f64)> {
    let index = effect.presets().iter().position(|it| it.name == name);
    effect.preset(index.expect(name)).unwrap()
}

/// What a preset of a Compressor is for, what plays into its side chain, and how much it should
/// take away there.
fn part_for(name: &str) -> (Sound, Option<Sound>, RangeInclusive<f64>) {
    let (sound, aim) = match name {
        "Vocal Level" => (music::sharp_voice(), 3. ..=6.),
        "Vocal Peaks" => (music::sharp_voice(), 3. ..=5.),
        "Speech" => (music::speech(), 4. ..=8.),
        "De-Ess" => (music::sharp_voice(), 3. ..=6.),
        "Drum Bus" => (music::drums(), 2. ..=4.),
        "Kick Punch" => (music::kick(), 4. ..=6.),
        "Snare Snap" => (music::snare(), 4. ..=8.),
        "Parallel Drums" => (music::drums(), 12. ..=18.),
        "Bass Even" => (music::bass(), 4. ..=6.),
        "Bass Grip" => (music::bass(), 6. ..=8.),
        "Acoustic Guitar" => (music::acoustic_guitar(), 2. ..=4.),
        "Electric Guitar" => (music::electric_guitar(), 3. ..=5.),
        "Piano" => (music::piano(), 2. ..=3.),
        "Duck to Side Chain" => return (music::pad(), Some(music::kick()), 11. ..=12.1),
        "Mix Glue" => (music::song(), 1. ..=2.),
        "Master Gentle" => (music::song(), 0.5..=1.5),
        _ => panic!("Choose the music for {name}"),
    };
    (sound, None, aim)
}

/// Whoever tries one after the other shall hear another sound, and not another volume. What this
/// prints is the Makeup Gain that is missing, for whoever changes a preset.
#[test]
fn a_preset_of_a_compressor_reduces_as_it_says_and_keeps_the_volume() {
    let mut wrong = vec![];
    for (index, preset) in Compressor.presets().iter().enumerate() {
        let (sound, key, aim) = part_for(preset.name);
        let knobs = Compressor.preset(index).unwrap();
        let played = through(Compressor, &knobs, &sound, key.as_ref());
        let louder = loudness(&played.sound) - loudness(&sound);
        let peak = clips::peak(&played.sound);
        let line = format!(
            "{:18} {:.1} dB off, at most {:.1}, {louder:+.2} dB louder, peak {peak:.1} dBFS",
            preset.name, played.reduction, played.most
        );
        println!("{line}");
        let is_even = match preset.name {
            "Duck to Side Chain" => true,
            // What is gone are the S sounds, and nobody wants them back.
            "De-Ess" => (-1.5..=0.).contains(&louder),
            _ => louder.abs() <= 0.5,
        };
        if !aim.contains(&played.reduction) || !is_even || peak > -1. {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// It listens to one pass of the music and says the Makeup Gain. Then the next pass is as loud as
/// the sound without a Compressor.
#[test]
fn match_loudness_makes_on_and_off_equally_loud() {
    let parts = [
        ("voice", music::voice()),
        ("drums", music::drums()),
        ("snare", music::snare()),
        ("bass", music::bass()),
        ("song", music::song()),
    ];
    for (part, sound) in &parts {
        for character in CHARACTERS {
            for mix in [100., 70., 35.] {
                let knobs = [(0, -30.), (1, 8.), (8, mix), (20, character), (26, 2.)];
                let (mut p, c) = create(Compressor, RATE, &knobs);
                // What it has given back so far does not count.
                c.set(6, 9.);
                let mut pieces = vec![];
                let mut seen = 0;
                for second in sound.chunks(24_000) {
                    seen = c.pieces(seen, &mut pieces);
                    let [mut l, mut r] = [0, 1]
                        .map(|side| second.iter().map(|x| x[side] as f32).collect::<Vec<_>>());
                    process(&mut *p, &TRANSPORT, &mut l, &mut r);
                }
                c.pieces(seen, &mut pieces);
                assert!((38..=40).contains(&pieces.len()), "{}", pieces.len());
                let makeup = matching_makeup(&pieces, mix * 0.01).unwrap();
                let matched = [&knobs[..], &[(6, makeup)]].concat();
                let played = through(Compressor, &matched, sound, None).sound;
                let louder = louder_where_it_is_heard(sound, &played);
                println!(
                    "{part}, character {character}, Mix {mix}: {makeup:.1} dB, {louder:+.2} LU"
                );
                assert!(louder.abs() < 0.3, "{part} {character} {mix}: {louder}");
            }
        }
    }
    assert_eq!(matching_makeup(&[Piece::default(); 40], 1.), None);
    let piece = Piece {
        dry: 0.1,
        both: 0.05,
        wet: 0.025,
    };
    assert!((matching_makeup(&[piece; 40], 1.).unwrap() - 6.02).abs() < 0.01);
    assert_eq!(matching_makeup(&[piece; 40], 0.), None);
    let gone = Piece {
        both: 0.,
        wet: 0.,
        ..piece
    };
    assert_eq!(matching_makeup(&[gone; 40], 1.), None);
}

/// Whoever takes back that a Compressor was removed starts another one, and the reader has already
/// seen more of the first than there is of this one.
#[test]
fn a_new_compressor_answers_a_reader_of_the_one_before() {
    let (mut p, c) = create(Compressor, RATE, &[]);
    let mut pieces = vec![];
    assert_eq!(c.pieces(20, &mut pieces), 0);
    render(&mut *p, &tone(SECOND, 1000., -6.));
    let seen = c.pieces(20, &mut pieces);
    assert!((8..=10).contains(&seen), "{seen}");
    assert_eq!(pieces.len() as u64, seen);
}

/// By how much, over the blocks that both gates of the loudness let through before.
fn louder_where_it_is_heard(before: &Sound, after: &Sound) -> f64 {
    let blocks = (0..before.len() / 4800 - 3).map(|i| {
        let block = 4800 * i..4800 * (i + 4);
        [before, after].map(|sound| 10_f64.powf(loudness(&sound[block.clone()]) / 10.))
    });
    let blocks: Vec<_> = blocks.collect();
    let mean = |gate: f64| {
        let heard: Vec<_> = blocks.iter().filter(|[before, _]| *before > gate).collect();
        [0, 1].map(|i| heard.iter().map(|block| block[i]).sum::<f64>() / heard.len() as f64)
    };
    let [before, after] = mean(0.1 * mean(1e-7)[0]);
    10. * (after / before).log10()
}

/// Nobody reads the purpose first. On the wrong part a preset may not fit, but it must not hurt.
#[test]
fn no_preset_clips_or_silences_any_part() {
    let parts = [
        ("voice", music::voice()),
        ("drums", music::drums()),
        ("percussion", music::percussion()),
        ("bass", music::bass()),
        ("guitar", music::electric_guitar()),
        ("choir", music::choir()),
        ("song", music::song()),
    ];
    for effect in [Compressor, Limiter, Gate, Gain] {
        for (index, preset) in effect.presets().iter().enumerate() {
            let knobs = effect.preset(index).unwrap();
            for (part, sound) in &parts {
                let (mut p, _) = create(effect, RATE, &knobs);
                let [mut l, mut r] =
                    [0, 1].map(|side| sound.iter().map(|x| x[side] as f32).collect::<Vec<_>>());
                process(&mut *p, &TRANSPORT, &mut l, &mut r);
                let sides = l.into_iter().zip(r);
                let played: Sound = sides.map(|(l, r)| [l.into(), r.into()]).collect();
                let peak = clips::peak(&played);
                let louder = loudness(&played) - loudness(sound);
                let line = format!("{} on {part}: {louder:+.1} dB, peak {peak:.1}", preset.name);
                // Most parts have nothing that is only at the sides.
                let is_there = louder > -20. || preset.name == "Sides Only";
                assert!(peak <= 0. && is_there, "{line}");
            }
        }
    }
}

/// Ten milliseconds of the part: is it loud, or is there nothing of it?
fn pieces(part: &Sound) -> Vec<(bool, bool)> {
    let of = |piece: &[[f64; 2]]| {
        let peak = clips::peak(piece);
        (peak > -20., peak < -60.)
    };
    part.chunks(480).map(of).collect()
}

/// How much a gate takes from the loud pieces of the part, from the first 5 ms of each of them
/// that begins one, and from the pieces where only the others are heard.
/// `closes` is the time that a Gate takes to close, in pieces.
fn change(take: &Take, played: &Sound, closes: usize) -> [f64; 3] {
    let all = take.all();
    let pieces = pieces(&take.part);
    let rests = |i: usize| {
        let before = (1..=closes).map(|n| pieces[(i + pieces.len() - n) % pieces.len()]);
        before.into_iter().all(|(_, is_gap)| is_gap)
    };
    let mut sums = [[0.; 2]; 3];
    for (i, (before, after)) in all.chunks(480).zip(played.chunks(480)).enumerate() {
        let (is_loud, is_gap) = pieces[i];
        let begins = is_loud && !pieces[(i + pieces.len() - 1) % pieces.len()].0;
        let power = |x: &[[f64; 2]]| x.iter().flatten().map(|v| v * v).sum::<f64>();
        for (sum, is_there, n) in [
            (0, is_loud, 480),
            (1, begins, 240),
            (2, is_gap && rests(i), 480),
        ] {
            if is_there {
                sums[sum][0] += power(&before[..n]);
                sums[sum][1] += power(&after[..n]);
            }
        }
    }
    sums.map(|[before, after]| 10. * (after / before).log10())
}

fn take_for(name: &str) -> Option<Take> {
    let take = match name {
        "Kick" => takes::kick_drum(),
        "Snare" => takes::snare_drum(),
        "Toms" => takes::tom_toms(),
        "Hi-Hat" => takes::hi_hat(),
        "Tight Room" => takes::drums_in_a_room(),
        "Vocal Spill" => takes::singer(),
        "Speech" => takes::speaker(),
        "Amp Hum" => takes::amplifier(),
        "Breaths" => takes::breather(),
        // These need a side chain.
        _ => return None,
    };
    Some(take)
}

/// The rests become quieter by 9 dB at least, or by most of a smaller Range.
#[test]
fn a_preset_of_a_gate_keeps_the_part_and_takes_what_is_between() {
    let mut wrong = vec![];
    for (index, preset) in Gate.presets().iter().enumerate() {
        let knobs = Gate.preset(index).unwrap();
        let Some(take) = take_for(preset.name) else {
            continue;
        };
        let sound = take.all();
        let played = through(Gate, &knobs, &sound, None).sound;
        let louder = loudness(&played) - loudness(&sound);
        let of = |id: u16| knobs.iter().find(|knob| knob.0 == id).unwrap().1;
        let closes = ((of(3) + of(4)) / 10.).ceil() as usize;
        let [loud, first, rests] = change(&take, &played, closes);
        let line = format!(
            "{:18} {louder:+.2} dB louder, the part {loud:+.2}, its first 5 ms {first:+.2}, the rests {rests:+.1}",
            preset.name
        );
        println!("{line}");
        if louder.abs() > 1.
            || loud.abs() > 0.3
            || first.abs() > 0.5
            || -rests < f64::min(9., 0.7 * of(5))
        {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn louder_by(sound: &Sound, level: f64) -> Sound {
    let frames = sound.iter().map(|frame| frame.map(|x| x * db(level)));
    frames.collect()
}

/// A part is rarely as loud as the one that a Threshold was chosen with.
#[test]
fn a_preset_still_works_on_a_quieter_part() {
    let mut wrong = vec![];
    for (name, sound, least) in [
        ("Drum Bus", music::drums(), 1.),
        ("De-Ess", music::sharp_voice(), 2.),
    ] {
        let quiet = louder_by(&sound, -6.);
        let found = through(Compressor, &preset(Compressor, name), &quiet, None);
        let line = format!("{name}: {:.2} dB off", found.reduction);
        println!("{line}");
        if found.reduction < least {
            wrong.push(line);
        }
    }
    let take = takes::hi_hat();
    let quiet = louder_by(&take.all(), -12.);
    let played = through(Gate, &preset(Gate, "Hi-Hat"), &quiet, None).sound;
    let [loud, first, rests] = change(&take, &louder_by(&played, 12.), 10);
    let line =
        format!("Hi-Hat: the part {loud:+.2}, its first 5 ms {first:+.2}, rests {rests:+.1}");
    println!("{line}");
    if loud < -0.3 || first < -0.5 || rests > -9. {
        wrong.push(line);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// With Makeup Gain, the S sounds that it does not reach would come out louder than before.
#[test]
fn a_de_esser_makes_nothing_louder() {
    let knobs = preset(Compressor, "De-Ess");
    for sound in [
        music::sharp_voice(),
        music::choir(),
        music::electric_guitar(),
    ] {
        let played = through(Compressor, &knobs, &sound, None).sound;
        for (before, after) in sound.chunks(480).zip(played.chunks(480)) {
            assert!(clips::peak(after) < clips::peak(before).max(-60.) + 0.01);
        }
    }
}

/// On every beat, as in most music that pumps.
fn kicks() -> Sound {
    let kick = music::kick();
    (0..FRAMES).map(|i| kick[i % BEAT]).collect()
}

const BEAT: usize = FRAMES / 8;

/// They have nothing to make up for: the sound is as loud as before whenever the key is silent.
#[test]
fn a_preset_that_ducks_steps_back_for_the_key_and_returns() {
    let mut wrong = vec![];
    for (effect, name, sound, key) in [
        (Compressor, "Duck to Side Chain", music::pad(), kicks()),
        (Gate, "Kick Ducks Bass", music::bass(), kicks()),
        (Gate, "Kick Ducks Pads", music::pad(), kicks()),
        (
            Gate,
            "Voice Ducks Music",
            music::strings(),
            takes::singer().part,
        ),
    ] {
        let knobs = preset(effect, name);
        let id = if effect == Gate { 5 } else { 24 };
        let range = knobs.iter().find(|knob| knob.0 == id).unwrap().1;
        let played = through(effect, &knobs, &sound, Some(&key));
        let gain = |from: usize, frames: usize| {
            let power = |x: &Sound| {
                let x = x[from..from + frames].iter().flatten();
                x.map(|v| v * v).sum::<f64>()
            };
            10. * (power(&played.sound) / power(&sound)).log10()
        };
        // The 20 ms before it steps back for the next beat.
        let back = (1..=8).map(|beat| gain(beat * BEAT - 1200, 960));
        let back = back.fold(0., f64::min);
        let line = format!(
            "{name:18} at most {:.1} of {range} dB, {:+.1} dB in all, {back:+.1} before a beat",
            played.most,
            loudness(&played.sound) - loudness(&sound),
        );
        println!("{line}");
        // Nobody sings on each beat.
        let returns = back > -1.5 || name == "Voice Ducks Music";
        if (played.most - range).abs() > 0.2 || !returns {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// With the same push over the ceiling, so that only the purpose makes the difference.
#[test]
fn a_preset_of_a_limiter_is_for_its_purpose() {
    let song = music::song();
    let mut found = vec![];
    for (index, preset) in Limiter.presets().iter().enumerate() {
        let mut knobs = Limiter.preset(index).unwrap();
        let ceiling = knobs[1].1;
        // Below its ceiling a sound comes out as it went in.
        let still = through(Limiter, &knobs, &song, None).sound;
        assert!(still.iter().zip(&song).all(|(a, b)| {
            let [l, r] = [0, 1].map(|i| (a[i] - b[i]).abs());
            l.max(r) < 1e-6
        }));
        knobs[0].1 = 13. + ceiling;
        let pushed = through(Limiter, &knobs, &song, None);
        let bass = music::bass();
        let held = through(Limiter, &knobs, &bass, None);
        let peak = [0, 1].map(|side| {
            let side: Vec<f32> = pushed.sound.iter().map(|x| x[side] as f32).collect();
            20. * reconstructed_peak(&side).log10()
        });
        let peak = peak[0].max(peak[1]);
        let loud = loudness(&pushed.sound) - ceiling;
        println!(
            "{:14} pushed by 13 dB: {loud:.1} LUFS above the ceiling, at most {:.1} dB off, true peak {:+.2} dB; bass {:.1}",
            preset.name,
            pushed.most,
            peak - ceiling,
            held.most,
        );
        assert!(peak <= ceiling, "{}: {peak}", preset.name);
        found.push((preset.name, loud));
    }
    let of = |name: &str| found.iter().find(|it| it.0 == name).unwrap().1;
    let loudest = found.iter().map(|it| it.1).fold(f64::MIN, f64::max);
    assert_eq!(of("Club Loud"), loudest);
    assert!(of("Club Loud") > of("Acoustic") + 0.7);
    // Two for loud songs are worth two names only if they differ.
    println!("{:.2} LU", of("Electronic") - of("Pop"));
    assert!(of("Electronic") > of("Pop") + 0.15);
}

fn middle(sound: &Sound) -> Sound {
    sound.iter().map(|[l, r]| [0.5 * (l + r); 2]).collect()
}

fn sides(sound: &Sound) -> Sound {
    sound.iter().map(|[l, r]| [0.5 * (l - r); 2]).collect()
}

#[test]
fn a_preset_of_a_gain_does_what_its_name_says() {
    let song = music::song();
    for (index, preset) in Gain.presets().iter().enumerate() {
        let knobs = Gain.preset(index).unwrap();
        let played = through(Gain, &knobs, &song, None).sound;
        let [all, mid, side] = [Sound::clone as fn(&Sound) -> Sound, middle, sides]
            .map(|part| loudness(&part(&played)) - loudness(&part(&song)));
        println!(
            "{:14} {all:+.2} dB louder, the middle {mid:+.1}, the sides {side:+.1}",
            preset.name
        );
        let is = |found: f64, wanted: f64| assert!((found - wanted).abs() < 0.1, "{found}");
        match preset.name {
            "Headroom" => is(all, -6.),
            "Wider" => is(side, 3.),
            "Narrower" => is(side, -6.),
            // The voice is quieter against the sides, and by itself.
            "Voice Down" => {
                is(mid, -3.);
                is(side, 3.);
            }
            "Middle Only" => assert!(side < -100.),
            "Sides Only" => assert!(mid < -100.),
            "Left to Both" | "Right to Both" => {
                let from = usize::from(preset.name == "Right to Both");
                let is_same =
                    |(x, y): (&[f64; 2], &[f64; 2])| y.iter().all(|y| (y - x[from]).abs() < 1e-6);
                assert!(song.iter().zip(&played).all(is_same));
            }
            "Swap Sides" => assert!(
                (song.iter().zip(&played))
                    .all(|(x, y)| { (x[0] - y[1]).abs() < 1e-6 && (x[1] - y[0]).abs() < 1e-6 })
            ),
            "Flip Polarity" => assert!(
                (song.iter().zip(&played))
                    .all(|(x, y)| (x[0] + y[0]).abs() < 1e-6 && (x[1] + y[1]).abs() < 1e-6)
            ),
            "Bass Mono" | "Sub Mono" | "Clean Up" => is(mid, 0.),
            name => panic!("Say what {name} does"),
        }
        let changes_the_level = [
            "Headroom",
            "Voice Down",
            "Middle Only",
            "Sides Only",
            "Left to Both",
            "Right to Both",
        ];
        if !changes_the_level.contains(&preset.name) {
            assert!(all.abs() < 1., "{}: {all}", preset.name);
        }
    }
}

/// One after the other, without a click between them.
fn joined(parts: &[&[[f64; 2]]]) -> Sound {
    const FADE: usize = 240;
    let faded = parts.iter().flat_map(|part| {
        let edge = |i: usize| i.min(part.len() - 1 - i).min(FADE) as f64 / FADE as f64;
        let part = part.iter().enumerate();
        part.map(move |(i, frame)| frame.map(|x| x * edge(i)))
    });
    faded.collect()
}

#[test]
#[ignore = "writes files into the folder CLIPS"]
fn write_clips() {
    let folder = std::path::PathBuf::from(std::env::var("CLIPS").unwrap());
    let write = |name: &str, parts: &[&[[f64; 2]]]| clips::write(&folder, name, &joined(parts));
    for (number, name) in [
        (1, "Vocal Level"),
        (2, "De-Ess"),
        (3, "Bass Grip"),
        (4, "Drum Bus"),
        (5, "Parallel Drums"),
    ] {
        let (sound, ..) = part_for(name);
        let played = through(Compressor, &preset(Compressor, name), &sound, None).sound;
        let name = name.to_lowercase().replace(' ', "-");
        write(&format!("{number}-without-then-{name}"), &[&sound, &played]);
    }

    // The same knobs and the same loudness, so that only the character differs.
    let drums = music::drums();
    let played = CHARACTERS.map(|character| {
        let knobs = [(0, -20.), (1, 4.), (3, 2.), (4, 120.), (20, character)];
        let mut played = through(Compressor, &knobs, &drums, None).sound;
        let makeup = db(loudness(&drums) - loudness(&played));
        played.iter_mut().flatten().for_each(|x| *x *= makeup);
        played
    });
    let bar = |sound: &Sound| sound[..FRAMES / 2].to_vec();
    let bars = [&drums, &played[0], &played[1], &played[2]].map(bar);
    write(
        "6-drums-without-digital-opto-vca",
        &bars.each_ref().map(Vec::as_slice),
    );

    let (pad, kick) = (music::pad(), kicks());
    let knobs = preset(Compressor, "Duck to Side Chain");
    let ducked = through(Compressor, &knobs, &pad, Some(&kick)).sound;
    let with_kick = |pad: &Sound| -> Sound {
        let frames = pad.iter().zip(&kick);
        frames.map(|(x, y)| [x[0] + y[0], x[1] + y[1]]).collect()
    };
    let parts = [&pad, &ducked].map(with_kick);
    write("7-pad-and-kick-then-ducked", &[&parts[0], &parts[1]]);

    let song = music::song();
    let pushed = [10., 200.].map(|release| {
        let knobs = [(0, 9.), (2, release), (3, 0.)];
        through(Limiter, &knobs, &song, None).sound
    });
    write("8-limiter-release-10-then-200", &[&pushed[0], &pushed[1]]);

    let room = takes::drums_in_a_room().all();
    let tight = through(Gate, &preset(Gate, "Tight Room"), &room, None).sound;
    write("9-room-then-tight-room", &[&room, &tight]);
}

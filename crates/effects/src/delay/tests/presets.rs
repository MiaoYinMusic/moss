//! Measure the presets with the music that each is for, and write short files to listen to.

use super::*;
use crate::tests::music::{
    self, FRAMES, Sound as Music,
    clips::{self, loudness},
};

const DRY: u16 = 10;
const WET: u16 = 11;
const MODULATION: u16 = 8;
const DRIVE: u16 = 13;
const INPUT: u16 = 21;
const DUCKING: u16 = 23;

fn music_for(name: &str) -> Music {
    match name {
        "Vocal Slap" | "Vocal Quarter" | "Vocal Throw" => music::voice(),
        "Lead Dotted" => music::lead_guitar(),
        "Guitar Dual" => music::acoustic_guitar(),
        "Guitar Ambient" | "Old Pedal" => music::electric_guitar(),
        "Drum Ping" => music::percussion(),
        "Snare Room" | "Dub Echo" => music::snare(),
        "Bass Safe" => music::bass(),
        "Synth Width" => in_mono(&music::pad()),
        "Pad Cloud" => music::pad(),
        _ => panic!("Choose the music for {name}"),
    }
}

fn preset(name: &str) -> Vec<(u16, f64)> {
    let presets = Effect::Delay.presets();
    let index = presets.iter().position(|preset| preset.name == name);
    Effect::Delay.preset(index.unwrap()).unwrap()
}

fn with(mut knobs: Vec<(u16, f64)>, changes: &[(u16, f64)]) -> Vec<(u16, f64)> {
    for (id, value) in changes {
        knobs.iter_mut().find(|knob| knob.0 == *id).unwrap().1 = *value;
    }
    knobs
}

fn through(song: &mut Song, sound: &[[f64; 2]]) -> Music {
    let [l, r] = [0, 1].map(|side| sound.iter().map(|x| x[side] as f32).collect::<Vec<_>>());
    let [l, r] = song.stereo(&l, &r);
    let sides = l.into_iter().zip(r);
    sides.map(|(l, r)| [f64::from(l), f64::from(r)]).collect()
}

/// Two bars, after so many others that the echoes are as loud as they get.
fn settled(knobs: &[(u16, f64)], sound: &[[f64; 2]]) -> Music {
    let mut song = Song::new(knobs);
    for _ in 0..3 {
        through(&mut song, sound);
    }
    through(&mut song, sound)
}

fn in_mono(sound: &[[f64; 2]]) -> Music {
    sound.iter().map(|[l, r]| [0.5 * (l + r); 2]).collect()
}

/// Whoever tries one after the other shall hear another echo, and not another volume.
#[test]
fn a_preset_is_as_loud_as_the_sound_without_it() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Delay.presets().iter().enumerate() {
        let sound = music_for(preset.name);
        let knobs = Effect::Delay.preset(index).unwrap();
        let played = settled(&knobs, &sound);
        let louder = loudness(&played) - loudness(&sound);
        let mono = loudness(&in_mono(&played)) - loudness(&in_mono(&sound));
        let peak = clips::peak(&played);
        let echoes = settled(&with(knobs.clone(), &[(DRY, 0.)]), &sound);
        let below = loudness(&sound) - loudness(&echoes);
        let bus = settled(&with(knobs, &[(DRY, 0.), (WET, 100.)]), &sound);
        let line = format!(
            "{:14} {louder:+.2} dB, mono {mono:+.2}, peak {peak:.1} dBFS, echoes {below:.1} dB below, on a bus peak {:.1}",
            preset.name,
            clips::peak(&bus)
        );
        println!("{line}");
        let is_good = louder.abs() <= 1.
            && mono.abs() <= 1.
            && peak <= 0.
            && clips::peak(&bus) <= 0.
            && (6. ..=24.).contains(&below);
        if !is_good {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Nobody reads the purpose first. On the wrong sound a preset may not fit, but it must not
/// hurt.
#[test]
fn a_preset_stays_in_bounds_with_any_music() {
    let parts = [
        ("voice", music::voice()),
        ("choir", music::choir()),
        ("kick", music::kick()),
        ("drums", music::drums()),
        ("percussion", music::percussion()),
        ("bass", music::bass()),
        ("piano", music::piano()),
        ("strings", music::strings()),
        ("lead", music::lead_guitar()),
        ("guitar", music::electric_guitar()),
        ("song", music::song()),
    ];
    for (index, preset) in Effect::Delay.presets().iter().enumerate() {
        let knobs = Effect::Delay.preset(index).unwrap();
        let mut most = (0., "");
        for (part, sound) in &parts {
            let mut song = Song::new(&knobs);
            through(&mut song, sound);
            let played = through(&mut song, sound);
            let louder = loudness(&played) - loudness(sound);
            let peak = clips::peak(&played);
            assert!(peak < 0., "{} on {part}: peak {peak:.1} dBFS", preset.name);
            if louder.abs() > f64::abs(most.0) {
                most = (louder, part);
            }
        }
        println!(
            "{:14} at most {:+.2} dB, on {}",
            preset.name, most.0, most.1
        );
        assert!(most.0.abs() < 1.5, "{}: {most:?}", preset.name);
    }
}

#[test]
fn a_preset_names_only_what_is_not_so_anyway() {
    for preset in Effect::Delay.presets() {
        for (id, value) in preset.knobs {
            let knob = Effect::Delay.parameter(*id).unwrap();
            assert_ne!(knob.default, *value, "{}: {}", preset.name, knob.name);
        }
    }
}

/// How loud the difference of two sounds is against the first.
fn apart(a: &[[f64; 2]], b: &[[f64; 2]]) -> f64 {
    let sides = a.iter().zip(b);
    let apart: Music = sides.map(|(a, b)| [a[0] - b[0], a[1] - b[1]]).collect();
    loudness(&apart) - loudness(a)
}

fn power(sound: &[f32]) -> f64 {
    sound.iter().map(|x| f64::from(*x).powi(2)).sum()
}

/// The answer of a preset to a short quiet sound, without that sound.
fn answer(name: &str, seconds: f64) -> [Vec<f32>; 2] {
    let mut song = Song::new(&with(preset(name), &[(DRY, 0.)]));
    let mut sound = vec![0.; (seconds * RATE) as usize];
    for (x, noise) in sound.iter_mut().zip(noise(48)) {
        *x = 0.05 * noise;
    }
    song.play(&sound)
}

/// What the purposes promise.
#[test]
fn the_presets_do_what_they_are_for() {
    let after = |name: &str, from: f64| {
        let [l, r] = answer(name, 12.);
        let left = |sound: &[f32]| {
            let late = &sound[(from * RATE) as usize..];
            0.5 * decibels(power(late) / power(sound))
        };
        let left = left(&l).max(left(&r));
        println!("{name}: {left:.1} dB of the echoes come after {from} s");
        left
    };
    // One echo, a room that is gone at once, and a doubling that nobody hears as an echo.
    assert!(after("Vocal Slap", 0.17) < -18.);
    assert!(after("Snare Room", 0.4) < -40.);
    assert!(after("Synth Width", 0.035) < -60.);
    // Long, and yet it ends by itself.
    assert!(after("Dub Echo", 3.) > -25.);
    assert!(after("Dub Echo", 11.) < -30.);

    // The echoes step back while the music plays.
    for (name, least) in [
        ("Vocal Quarter", 5.),
        ("Lead Dotted", 3.),
        ("Bass Safe", 2.),
    ] {
        let sound = music_for(name);
        let echoes = with(preset(name), &[(DRY, 0.)]);
        let ducked = settled(&echoes, &sound);
        let usual = settled(&with(echoes, &[(DUCKING, 0.)]), &sound);
        let less = loudness(&usual) - loudness(&ducked);
        println!("{name}: {less:.1} dB less under the music");
        assert!(less > least, "{name}: {less}");
    }

    // The low notes stay dry.
    let bass = music::bass();
    let echoes = settled(&with(preset("Bass Safe"), &[(DRY, 0.)]), &bass);
    let low = |sound: &Music| {
        let mut filter = Filter::default();
        let cut = cuts::matched(Keeps::Lows, 130., FRAC_1_SQRT_2, RATE);
        let sound: Vec<_> = sound.iter().map(|x| filter.run(&cut, *x)).collect();
        loudness(&sound)
    };
    let low = low(&bass) - low(&echoes);
    println!("Bass Safe: the low echoes are {low:.1} dB below the low notes");
    assert!(low > 24.);

    // From side to side, and another time on each side.
    let first = |sound: &[f32]| sound.iter().position(|x| x.abs() > 1e-5).unwrap() as f64 / 48.;
    for (name, times) in [
        ("Drum Ping", [187.5, 375.]),
        ("Guitar Dual", [375., 500.]),
        ("Synth Width", [17., 23.]),
    ] {
        let found = answer(name, 1.).map(|side| first(&side));
        println!("{name}: {found:.1?} ms");
        for (found, time) in found.iter().zip(times) {
            assert!((found - time).abs() < 0.5, "{name}: {found} {time}");
        }
    }
    // And no side has most of it.
    let echoes = |name: &str| {
        let knobs = with(preset(name), &[(DRY, 0.)]);
        settled(&knobs, &in_mono(&music_for(name)))
    };
    let ping = echoes("Drum Ping");
    let [l, r] = [0, 1].map(|side| {
        let alone: Music = ping.iter().map(|x| [x[side]; 2]).collect();
        loudness(&alone)
    });
    println!("Drum Ping: left {:+.1} dB against right", l - r);
    assert!((l - r).abs() < 6., "{l} {r}");

    // What moves is a little different on each side.
    let width = |sound: &Music| {
        let side: Music = sound.iter().map(|[l, r]| [0.5 * (l - r); 2]).collect();
        loudness(&side) - loudness(&in_mono(sound))
    };
    for name in ["Lead Dotted", "Bass Safe"] {
        let width = width(&echoes(name));
        println!("{name}: the sides of its echoes are {width:.1} dB against the middle");
        assert!((-20.0..0.).contains(&width), "{name}: {width}");
    }
    // A mono sound is wide then, and still there in mono.
    let width = width(&settled(&preset("Synth Width"), &music_for("Synth Width")));
    println!("Synth Width: the sides are {width:.1} dB against the middle");
    assert!((-14.0..-3.).contains(&width));
}

/// Input stands at 0, and a curve opens it for one word.
#[test]
fn a_throw_echoes_one_word_and_nothing_else() {
    let voice = music::voice();
    let word = 4 * 24_000..(5.4 * 24_000.) as usize;
    let mut song = Song::new(&with(preset("Vocal Throw"), &[(DRY, 0.), (INPUT, 0.)]));
    song.block = 64;
    let before = through(&mut song, &voice[..word.start]);
    assert!(before.iter().flatten().all(|x| *x == 0.));
    song.controls.set(INPUT, 100.);
    let mut thrown = through(&mut song, &voice[word.clone()]);
    song.controls.set(INPUT, 0.);
    thrown.extend(through(&mut song, &voice[word.end..]));
    thrown.extend(through(&mut song, &vec![[0.; 2]; 3 * FRAMES]));
    // The same word alone, cut out by hand with the way of a knob.
    let mut alone = vec![[0.; 2]; thrown.len()];
    for (i, x) in voice[word.start..].iter().enumerate() {
        let open = (i as f64 / 960.).min(1.);
        let shut = 1. - (i as f64 - word.len() as f64).clamp(0., 960.) / 960.;
        alone[i] = x.map(|x| x * open * shut);
    }
    let mut song = Song::new(&with(preset("Vocal Throw"), &[(DRY, 0.)]));
    through(&mut song, &vec![[0.; 2]; word.start]);
    let alone = through(&mut song, &alone);
    let apart = apart(&thrown, &alone);
    println!("the throw and the word alone are {apart:.0} dB apart");
    assert!(apart < -40.);
    // It is heard for a while, and then it is over.
    let seconds: Vec<_> = thrown.chunks(48_000).map(clips::peak).collect();
    println!("peaks of the seconds: {seconds:.0?}");
    assert!(seconds[1] > -20. && *seconds.last().unwrap() < -60.);
}

/// What the window draws is what is heard, for each preset and at another tempo, too.
#[test]
fn the_picture_of_each_preset_is_what_is_heard() {
    for (index, preset) in Effect::Delay.presets().iter().enumerate() {
        let knobs = Effect::Delay.preset(index).unwrap();
        for bpm in [120., 93.] {
            // Drive is balanced for the level of a voice, and lifts so quiet a sound a little.
            let still = [(DRY, 0.), (MODULATION, 0.), (DRIVE, 0.)];
            let mut song = Song::new(&with(knobs.clone(), &still));
            song.transport.bpm = bpm;
            // Short, and quiet enough that no machine bends it. Then all its echoes.
            let mut sound = vec![0.; 20 * SECOND];
            let burst = tone(1000., -50., 480);
            for (i, x) in burst.iter().enumerate() {
                sound[i] = x * (PI * i as f64 / 480.).sin() as f32;
            }
            let all = power(&sound);
            let heard = song.play(&sound);
            let echoes = delay_echoes(&|id| song.controls.get(id), bpm);
            for (side, heard) in heard.iter().enumerate() {
                // What the picture says of the loudness of a tone of 1 kHz.
                let share = |echo: &Echo| {
                    let x = (1000. / echo.high_hz).min(1.).powi(4) + (echo.low_hz / 1000.).powi(4);
                    10_f64.powf(0.1 * echo.gain_db) / (1. + x)
                };
                let here = |echo: &&Echo| echo.side == side;
                let drawn: f64 = echoes.iter().filter(here).map(share).sum();
                let level = 0.5 * decibels(power(heard) / all) - 0.5 * decibels(drawn);
                // And of the time at which the middle of all that sounds. A wash begins at the
                // time of its echo.
                let mean = |of: &dyn Fn(&Echo) -> f64| {
                    let here = echoes.iter().filter(here);
                    here.map(|echo| of(echo) * share(echo)).sum::<f64>() / drawn
                };
                let blur = mean(&|echo| echo.blur_ms);
                let middle = mean(&|echo| echo.ms) + 0.5 * blur;
                let squares = heard.iter().map(|x| f64::from(*x).powi(2));
                let moments = squares.enumerate().map(|(i, x)| x * i as f64 / 48.);
                let late = moments.sum::<f64>() / power(heard) - 5. - middle;
                println!(
                    "{:14} {bpm} BPM, side {side}: {level:+.2} dB, {late:+.1} ms at {middle:.0} ms, blur {blur:.0} ms",
                    preset.name
                );
                // Analog squeezes a voice and lifts it by as much, so what is quiet gets louder.
                let most = if song.controls.get(12) == ANALOG.1 {
                    1.5
                } else {
                    1.
                };
                assert!(level.abs() < most, "{}: {level:.2} dB", preset.name);
                // The first grains of a wash do not come in the same order on each side.
                let near = 0.04 * middle + 1. + 0.15 * blur;
                assert!(late.abs() < near, "{}: {late:.1} ms", preset.name);
            }
        }
    }
}

/// Each knob is worth its place: it changes the echoes, together with the knob that it needs.
#[test]
fn every_knob_does_something() {
    let sound = music::voice();
    // Turned in the middle: Freeze holds nothing if it is on from the beginning.
    let played = |partners: &[(u16, f64)], turned: &[(u16, f64)]| {
        let mut song = Song::new(&with(preset("Vocal Quarter"), partners));
        through(&mut song, &sound);
        for (id, value) in turned {
            song.controls.set(*id, *value);
        }
        through(&mut song, &sound)
    };
    type Knobs = &'static [(u16, f64)];
    let cases: [(u16, f64, Knobs); 23] = [
        (0, 0., &[]),
        (1, 10., &[]),
        (2, 400., &[(0, 0.)]),
        (3, 60., &[]),
        (4, 1., &[]),
        (5, 20., &[]),
        (6, 600., &[]),
        (7, 2000., &[]),
        (8, 50., &[]),
        (10, 50., &[]),
        (11, 60., &[]),
        (12, 1., &[]),
        (13, 12., &[]),
        (14, 2., &[(8, 50.)]),
        (15, 80., &[]),
        (16, 1., &[]),
        (17, 16., &[(16, 1.)]),
        (18, 300., &[(0, 0.), (16, 1.)]),
        (20, 0., &[(16, 1.)]),
        (21, 50., &[]),
        (22, 1., &[]),
        (23, 0., &[]),
        (24, 1000., &[]),
    ];
    let mut seen: Vec<_> = cases.iter().map(|case| case.0).collect();
    for (id, value, partners) in cases {
        let before = played(partners, &[]);
        let after = played(partners, &[(id, value)]);
        let apart = apart(&after, &before);
        let name = Effect::Delay.parameter(id).unwrap().name;
        println!("{name}: {apart:.0} dB");
        assert!(apart > -40., "{name}: {apart}");
    }
    // Time Change is heard only while the time changes.
    let changed = |how: f64| {
        let mut song = Song::new(&[(0, 0.), (2, 400.), (9, how)]);
        through(&mut song, &sound);
        song.controls.set(2, 300.);
        through(&mut song, &sound)
    };
    assert!(apart(&changed(0.), &changed(1.)) > -40.);
    seen.push(9);
    seen.sort_unstable();
    let mut all: Vec<_> = Effect::Delay.parameters().iter().map(|p| p.id).collect();
    all.sort_unstable();
    assert_eq!(seen, all);
}

/// The first bars without the preset, the next ones with it, and then what is left.
fn before_and_after(name: &str) -> Music {
    let sound = music_for(name);
    let mut song = Song::new(&preset(name));
    let mut all = sound.clone();
    all.extend(through(&mut song, &sound));
    all.extend(through(&mut song, &vec![[0.; 2]; (1.9 * RATE) as usize]));
    all
}

/// So much of the beginning, without a click at its end.
fn only(sound: &Music, frames: usize) -> Music {
    let mut sound = sound[..frames].to_vec();
    for (i, frame) in sound.iter_mut().rev().take(480).enumerate() {
        *frame = frame.map(|x| x * i as f64 / 480.);
    }
    sound
}

#[test]
#[ignore = "writes files into the folder CLIPS"]
fn write_clips() {
    let folder = std::path::PathBuf::from(std::env::var("CLIPS").unwrap());
    let write = |number: usize, name: &str, mut sound: Music| {
        sound.truncate((9.9 * RATE) as usize);
        // The last echo shall not be cut off.
        let last = (0.3 * RATE) as usize;
        for (i, frame) in sound.iter_mut().rev().take(last).enumerate() {
            *frame = frame.map(|x| x * i as f64 / last as f64);
        }
        clips::write(&folder, &format!("{number}-{name}"), &sound);
    };
    for (number, name) in [
        (1, "Vocal Slap"),
        (2, "Vocal Quarter"),
        (3, "Guitar Dual"),
        (4, "Drum Ping"),
    ] {
        let file = format!("dry-then-{}", name.to_lowercase().replace(' ', "-"));
        write(number, &file, before_and_after(name));
    }

    // Two bars of a voice. Only its last word goes into the echo, which goes on alone.
    let voice = music::voice();
    let word = 7 * 24_000;
    let mut song = Song::new(&with(preset("Vocal Throw"), &[(INPUT, 0.)]));
    let mut thrown = through(&mut song, &voice[..word]);
    song.controls.set(INPUT, 100.);
    thrown.extend(through(&mut song, &voice[word..]));
    thrown.extend(through(&mut song, &vec![[0.; 2]; 6 * SECOND]));
    write(5, "one-word-thrown", thrown);

    // One short chord, and two hands on Note and Feedback.
    let mut chord = only(&music::electric_guitar(), 12_000);
    chord.resize((9.9 * RATE) as usize, [0.; 2]);
    let mut song = Song::new(&with(preset("Dub Echo"), &[(WET, 90.)]));
    let mut dub = vec![];
    for (from, to, note, feedback) in [
        (0., 3., 11., 100.),
        (3., 5., 8., 115.),
        (5., 7., 13., 115.),
        (7., 9.9, 13., 60.),
    ] {
        song.controls.set(1, note);
        song.controls.set(3, feedback);
        let part = (from * RATE) as usize..(to * RATE) as usize;
        dub.extend(through(&mut song, &chord[part]));
    }
    write(6, "dub-echo-played-by-hand", dub);

    // The same notes through each machine, with the same knobs.
    let mut phrase = only(&music::electric_guitar(), 48_000);
    phrase.resize((3.3 * RATE) as usize, [0.; 2]);
    let mut machines = vec![];
    for character in [0., 1., 2.] {
        let knobs = [
            (1, 11.),
            (3, 60.),
            (8, 25.),
            (13, 6.),
            (DRY, 100.),
            (6, 80.),
            (7, 12000.),
            (WET, 60.),
            (12, character),
        ];
        machines.extend(through(&mut Song::new(&knobs), &phrase));
    }
    write(7, "digital-then-tape-then-analog", machines);

    // A chord is held from its second second on. Let go, it dies away.
    let mut chord = only(&music::pad(), 72_000);
    chord.resize((9.9 * RATE) as usize, [0.; 2]);
    let mut song = Song::new(&preset("Pad Cloud"));
    let mut held = vec![];
    for (from, to, freeze) in [(0., 1.4, 0.), (1.4, 6.5, 1.), (6.5, 9.9, 0.)] {
        song.controls.set(22, freeze);
        let part = (from * RATE) as usize..(to * RATE) as usize;
        held.extend(through(&mut song, &chord[part]));
    }
    write(8, "chord-held-then-released", held);
}

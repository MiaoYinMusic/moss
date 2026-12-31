//! Measures the presets with the music that each is for, and writes short files to listen to.

use super::*;
use crate::tests::music::{self, FRAMES, Sound, clips};

/// What a preset is for, and what plays into its side chain.
fn music_for(name: &str) -> (Sound, Option<Sound>) {
    let sound = match name {
        "Vocal Clear" | "Vocal Less Harsh" => music::voice(),
        "Speech" | "Telephone" => music::speech(),
        "Kick Punch" => music::kick(),
        "Snare Body" => music::snare(),
        "Overheads" => music::overheads(),
        "Drum Bus" => music::drums(),
        "Bass Even" => music::bass(),
        "Room for the Kick" => return (music::bass(), Some(music::kick())),
        "Acoustic Guitar" => music::acoustic_guitar(),
        "Electric Guitar" => music::electric_guitar(),
        "Piano" => music::piano(),
        "Room for the Voice" => return (music::pad(), Some(music::voice())),
        "Mix Gentle" | "Mono Bass" => music::song(),
        "Hum 50 Hz" => music::guitar_and_hum(50.),
        "Hum 60 Hz" => music::guitar_and_hum(60.),
        _ => panic!("Choose the music for {name}"),
    };
    (sound, None)
}

fn device(knobs: &[(u16, f64)], key: Option<Sound>) -> Playing {
    let mut device = Playing::new(RATE, knobs);
    if let Some(key) = key {
        device.key = Some(Box::new(move |i| key[i % FRAMES][0]));
    }
    device
}

/// Two bars, after two others that let everything settle.
fn two_bars(device: &mut Playing, sound: &Sound) -> Sound {
    let start = device.frame;
    device.play(FRAMES, |i| sound[(i - start) % FRAMES]);
    device.play(FRAMES, |i| sound[(i - start) % FRAMES])
}

fn quieter(sound: &Sound, by: f64) -> Sound {
    let volume = db(-by);
    sound.iter().map(|x| x.map(|x| x * volume)).collect()
}

fn preset(name: &str) -> Vec<(u16, f64)> {
    let presets = Effect::Eq.presets();
    let index = presets.iter().position(|preset| preset.name == name);
    Effect::Eq.preset(index.unwrap()).unwrap()
}

/// What this says is the Output Gain that is missing, for whoever changes a preset. On a quiet
/// track, a band with a Range does less, and the Output Gain that makes up for it is too much.
#[test]
fn a_preset_is_as_loud_as_the_sound_without_it() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Eq.presets().iter().enumerate() {
        let (sound, key) = music_for(preset.name);
        let knobs = Effect::Eq.preset(index).unwrap();
        for (by, limit) in [(0., 1.), (6., 1.2), (12., 1.2)] {
            let sound = quieter(&sound, by);
            let key = key.as_ref().map(|key| quieter(key, by));
            let played = two_bars(&mut device(&knobs, key), &sound);
            let louder = loudness(&played) - loudness(&sound);
            let peak = clips::peak(&played) + by;
            let line = format!(
                "{}, {by} dB quieter: {louder:+.2} dB, peak {peak:.1} dBFS",
                preset.name
            );
            println!("{line}");
            if louder.abs() > limit || peak > 0. {
                wrong.push(line);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A low cut turned the overtones of a low note so that its peaks rose by 6 to 7 dB, over 0 dBFS.
#[test]
fn a_bass_with_a_preset_keeps_its_peaks() {
    for name in ["Bass Even", "Room for the Kick"] {
        for hz in [41.2, 55., 73.4, 110.] {
            let saw = |i: usize| {
                let t = i as f64 / RATE;
                let tones = (1..9).map(|k| (TAU * hz * f64::from(k) * t).sin() / f64::from(k));
                [0.27 * tones.sum::<f64>() * (i as f64 / 480.).min(1.); 2]
            };
            let sound: Vec<_> = (0..96000).map(saw).collect();
            let played = Playing::new(RATE, &preset(name)).play(96000, saw);
            let higher = peak(&played) - peak(&sound);
            assert!(higher < 2., "{name}, {hz} Hz: {higher:+.1} dB");
        }
    }
}

/// Each notch takes one overtone, and there are more of them than notches.
#[test]
fn a_preset_against_hum_takes_most_of_it_and_little_of_a_voice() {
    for mains in [50., 60.] {
        let knobs = preset(&format!("Hum {mains} Hz"));
        let change = |sound: &Sound| {
            let played = two_bars(&mut Playing::new(RATE, &knobs), sound);
            loudness(&played) - loudness(sound)
        };
        let (hum, voice) = (change(&music::hum(mains)), change(&music::voice()));
        assert!(hum < -15., "{mains} Hz: {hum:.1} dB");
        assert!(voice > -0.6, "{mains} Hz: {voice:.1} dB");
    }
}

/// With peaks of -6 dBFS, the loudest moment moves a band by most of its Range, on a quieter track
/// by a part of it. On one that is quieter still, it does little, as in the pauses of a loud one.
#[test]
fn the_threshold_of_a_preset_fits_its_music() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Eq.presets().iter().enumerate() {
        let knobs = Effect::Eq.preset(index).unwrap();
        let value = |id| knobs.iter().find(|(knob, _)| *knob == id).unwrap().1;
        for band in 0..8 {
            let id = 100 * (band + 1);
            let Some(range) = Some(id + 8)
                .filter(|id| Effect::Eq.parameter(*id).is_some())
                .map(value)
                .filter(|range| *range != 0.)
            else {
                continue;
            };
            let (sound, key) = music_for(preset.name);
            let shares = [0., 6., 18.].map(|by| {
                let sound = quieter(&sound, by);
                let mut device = device(&knobs, key.as_ref().map(|key| quieter(key, by)));
                let mut most = 0_f64;
                for _ in 0..2 * FRAMES / 64 {
                    device.play(64, |i| sound[i % FRAMES]);
                    most = most.min(device.controls.bands()[usize::from(band)].1.into());
                }
                most / range
            });
            let [loud, quieter, soft] = shares;
            let line = format!("{} {id}: {shares:.2?} of {range}", preset.name);
            println!("{line}");
            if loud < 0.6 || quieter < 0.3 || soft > 0.5 {
                wrong.push(line);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Moss up to 0.2.13 has only cuts of the whole sound in the first and the last band, and would
/// cut the middle of a mix together with its sides.
#[test]
fn no_preset_has_a_cut_on_one_channel_in_the_first_or_last_band() {
    for preset in Effect::Eq.presets() {
        for id in [107, 807] {
            assert!(!preset.knobs.iter().any(|knob| knob.0 == id));
        }
    }
}

/// A low cut on the sides also turns them above its corner, and then a sound on the left comes back
/// on the right: with 12 dB per octave a tone of 180 Hz at -6.4 dB.
#[test]
fn mono_bass_brings_the_lows_to_the_middle_and_leaves_a_guitar_at_its_side() {
    let rms = |x: &[f64]| (x.iter().map(|x| x * x).sum::<f64>() / x.len() as f64).sqrt();
    let right = |x: &Sound| x.iter().map(|x| x[1]).collect::<Vec<_>>();
    let sides = |x: &Sound| x.iter().map(|x| 0.5 * (x[0] - x[1])).collect::<Vec<_>>();
    let ratio = |a: &[f64], b: &[f64]| 20. * (rms(a) / rms(b)).log10();
    let lows = |x: Vec<f64>| {
        let mut filters = [music::low(60.), music::low(60.)];
        let tick = |x| filters.iter_mut().fold(x, |x, filter| filter(x));
        x.into_iter().map(tick).collect::<Vec<_>>()
    };
    let guitar: Sound = (music::electric_guitar().iter())
        .map(|x| [x[0] + x[1], 0.])
        .collect();
    let left: Vec<_> = guitar.iter().map(|x| x[0]).collect();
    let song = music::song();
    let measure = |knobs: &[(u16, f64)]| {
        let tone = |hz: f64, to_right: f64| -> Sound {
            let x = |i: usize| 0.25 * (TAU * hz * i as f64 / RATE).sin();
            (0..FRAMES).map(|i| [x(i), to_right * x(i)]).collect()
        };
        let of = |sound: &Sound| two_bars(&mut Playing::new(RATE, knobs), sound);
        let comes_back = [180., 500.].map(|hz| {
            let tone = tone(hz, 0.);
            let left: Vec<_> = tone.iter().map(|x| x[0]).collect();
            ratio(&right(&of(&tone)), &left)
        });
        let apart = tone(60., -1.);
        let deep = ratio(&sides(&of(&apart)), &sides(&apart));
        let beside = ratio(&right(&of(&guitar)), &left);
        let in_song = ratio(&lows(sides(&of(&song))), &lows(sides(&song)));
        (comes_back, deep, beside, in_song)
    };
    let mono = preset("Mono Bass");
    let steeper = [&mono[..], &[(306, 0.)]].concat();
    let [here, steeper] = [&mono, &steeper].map(|knobs| {
        let ([at_180, at_500], deep, guitar, song) = measure(knobs);
        println!(
            "back on the right {at_180:.1} dB at 180 Hz, {at_500:.1} at 500, guitar {guitar:.1}; \
             sides at 60 Hz {deep:.1} dB, lows of the song {song:.1}"
        );
        (at_180, deep, guitar, song)
    });
    assert!(here.0 <= -10., "{:.1} dB on the other side", here.0);
    assert!(
        here.1 <= -6.,
        "{:.1} dB of the lows beside the middle",
        here.1
    );
    // Against 12 dB per octave, the guitar gains more than the lows of a song lose.
    let (gains, loses) = (steeper.2 - here.2, here.3 - steeper.3);
    assert!(gains > 3. && loses < 1.5, "{gains:.1} dB, {loses:.1} dB");
}

fn mix(a: &Sound, b: &Sound) -> Sound {
    let pairs = a.iter().zip(b);
    pairs.map(|(a, b)| [a[0] + b[0], a[1] + b[1]]).collect()
}

/// Two bars without, then two bars with the EQ.
#[test]
#[ignore = "writes files into the folder CLIPS"]
fn write_clips() {
    let folder = std::path::PathBuf::from(std::env::var("CLIPS").unwrap());
    let write = |name: &str, [mut before, after]: [Sound; 2]| {
        let [old, new] = [&before, &after].map(|sound| loudness(sound));
        println!("{name}: the second half is {:+.1} dB louder", new - old);
        before.extend(after);
        clips::write(&folder, name, &before);
    };
    for (number, name, beside) in [
        (1, "Vocal Clear", None),
        (2, "Vocal Less Harsh", None),
        (3, "Speech", None),
        (4, "Drum Bus", None),
        (5, "Bass Even", None),
        (6, "Room for the Kick", Some(music::kick())),
        (7, "Mix Gentle", None),
        (8, "Telephone", None),
        (9, "Hum 50 Hz", None),
    ] {
        let (sound, key) = music_for(name);
        let played = two_bars(&mut device(&preset(name), key), &sound);
        let mut both = [sound, played];
        if let Some(beside) = beside {
            both = both.map(|sound| mix(&sound, &beside));
        }
        let name = name.to_lowercase().replace(' ', "-");
        write(&format!("{number}-{name}"), both);
    }
    write("10-low-cut-on-and-off-old-new", cuts_that_are_switched());
}

/// A steep low cut goes on and off with each beat, in the EQ up to 0.2.13 and in this one.
fn cuts_that_are_switched() -> [Sound; 2] {
    let sound = mix(&music::bass(), &music::voice());
    let knobs = |beat: usize| [(100, (beat % 2) as f64), (101, 100.), (102, 2.)];
    let (mut old, mut new) = (Before::default(), Playing::new(RATE, &[]));
    let mut played = [vec![], vec![]];
    for (beat, sound) in sound.chunks(24000).enumerate() {
        let glide = if beat == 0 { 0 } else { 960 };
        old.configure(&new_numbers(&knobs(beat)), settings(glide));
        new.set(&knobs(beat));
        played[0].extend(sound.iter().map(|x| old.tick(*x)));
        let first = new.frame;
        played[1].extend(new.play(sound.len(), |i| sound[i - first]));
    }
    played
}

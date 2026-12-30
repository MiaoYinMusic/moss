//! Measures the presets with the music that each is for, and writes short files to listen to.

use super::*;
use crate::tests::music::{self, FRAMES, Sound, clips};

/// What a preset is for, and what plays into its side chain.
fn music_for(name: &str) -> (Sound, Option<Sound>) {
    let sound = match name {
        "Vocal Clear" | "Vocal Less Harsh" | "Telephone" => music::voice(),
        "Speech" => music::speech(),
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
        "Hum 50 Hz" => music::hum(50.),
        "Hum 60 Hz" => music::hum(60.),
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

#[test]
fn the_threshold_of_a_preset_fits_the_loudest_moment_of_its_music() {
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
            let mut device = device(&knobs, key);
            device.controls.loudest(band.into());
            let mut most = 0_f64;
            let mut loudest = f64::MIN;
            for i in 0..2 * FRAMES / 960 {
                device.play(960, |i| sound[i % FRAMES]);
                most = most.min(device.controls.bands()[usize::from(band)].1.into());
                let level = device.controls.loudest(band.into());
                if i > 50 {
                    loudest = loudest.max(level.map_or(f64::MIN, f64::from));
                }
            }
            let best = (loudest - f64::max(6., 1.5 * range.abs())).max(-60.);
            let threshold = value(id + 9);
            println!(
                "{:20} {id}: loudest {loudest:.1}, so {best:.1}, is {threshold}, moves {most:.1} of {range}",
                preset.name
            );
            // A moment that is shorter than the Attack does not move it all the way.
            if (threshold - best).abs() > 1. || most > 0.4 * range {
                wrong.push(format!("{} {id}: {best:.1}, not {threshold}", preset.name));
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

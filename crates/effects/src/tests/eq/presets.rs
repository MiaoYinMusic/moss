//! Measures the presets with the music that each is for, and writes short files to listen to.

use super::*;
use crate::tests::music::{
    self, FRAMES, Sound,
    clips::{self, loudness},
};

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

/// What this says is the Output Gain that is missing, for whoever changes a preset.
#[test]
fn a_preset_is_as_loud_as_the_sound_without_it() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Eq.presets().iter().enumerate() {
        let (sound, key) = music_for(preset.name);
        let knobs = Effect::Eq.preset(index).unwrap();
        let played = two_bars(&mut device(&knobs, key), &sound);
        let (louder, peak) = (loudness(&played) - loudness(&sound), clips::peak(&played));
        let line = format!("{}: {louder:+.2} dB, peak {peak:.1} dBFS", preset.name);
        println!("{line}");
        if louder.abs() > 1. || peak > 0. {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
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
        let presets = Effect::Eq.presets();
        let index = presets.iter().position(|preset| preset.name == name);
        let knobs = Effect::Eq.preset(index.unwrap()).unwrap();
        let (sound, key) = music_for(name);
        let played = two_bars(&mut device(&knobs, key), &sound);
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

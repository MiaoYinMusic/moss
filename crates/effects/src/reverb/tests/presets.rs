//! Measure the presets with the music that each is for, and write short files to listen to.

use super::*;
use crate::tests::music::{self, Sound as Music, clips};

const DRY: u16 = 10;
const WET: u16 = 11;
const DUCKING: u16 = 18;

fn music_for(name: &str) -> Music {
    match name {
        "Vocal Plate" | "Vocal Hall" | "Vocal Chamber" => music::voice(),
        "Choir" => music::choir(),
        "Drum Room" | "Drum Ambience" => music::drums(),
        "Snare Plate" => music::snare(),
        "Percussion" => music::percussion(),
        "Bass Room" => music::bass(),
        "Piano Hall" | "Cathedral" => music::piano(),
        "Acoustic Guitar" => music::acoustic_guitar(),
        "Guitar Solo" => music::lead_guitar(),
        "Strings" => music::strings(),
        "Synth Pad" | "Shimmer Pad" => music::pad(),
        "Mix Room" => music::song(),
        _ => panic!("Choose the music for {name}"),
    }
}

fn preset(name: &str) -> Vec<(u16, f64)> {
    let presets = Effect::Reverb.presets();
    let index = presets.iter().position(|preset| preset.name == name);
    Effect::Reverb.preset(index.unwrap()).unwrap()
}

fn with(mut knobs: Vec<(u16, f64)>, changes: &[(u16, f64)]) -> Vec<(u16, f64)> {
    for (id, value) in changes {
        knobs.iter_mut().find(|knob| knob.0 == *id).unwrap().1 = *value;
    }
    knobs
}

fn only_wet(knobs: Vec<(u16, f64)>) -> Vec<(u16, f64)> {
    with(knobs, &[(DRY, 0.), (WET, 100.)])
}

fn through(p: &mut dyn AudioProcessor, sound: &[[f64; 2]]) -> Music {
    let sides = [0, 1].map(|side| sound.iter().map(|x| x[side] as f32).collect());
    let [l, r] = play(p, sides);
    l.into_iter()
        .zip(r)
        .map(|(l, r)| [f64::from(l), f64::from(r)])
        .collect()
}

/// Two bars, after so many others that the tail is as loud as it gets.
fn settled(knobs: &[(u16, f64)], sound: &[[f64; 2]]) -> Music {
    let (mut p, _) = create(Effect::Reverb, RATE, knobs);
    let decay = knobs.iter().find(|knob| knob.0 == DECAY).unwrap().1;
    for _ in 0..1 + (decay / 4.).ceil() as usize {
        through(&mut *p, sound);
    }
    through(&mut *p, sound)
}

/// The level between two pitches.
fn between(sound: &Music, low: f64, high: f64) -> f64 {
    10. * band(&spectrum(&side(sound), 1 << 16), RATE, low, high).log10()
}

fn in_mono(sound: &[[f64; 2]]) -> Music {
    sound.iter().map(|[l, r]| [0.5 * (l + r); 2]).collect()
}

/// Whoever tries one after the other shall hear another space, and not another volume.
#[test]
fn a_preset_is_as_loud_as_the_sound_without_it() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Reverb.presets().iter().enumerate() {
        let sound = music_for(preset.name);
        let knobs = Effect::Reverb.preset(index).unwrap();
        let played = settled(&knobs, &sound);
        let louder = clips::loudness(&played) - clips::loudness(&sound);
        let mono = clips::loudness(&in_mono(&played)) - clips::loudness(&in_mono(&sound));
        let peak = clips::peak(&played);
        // Low notes would hide how much of the space there is.
        let wet = settled(&with(knobs.clone(), &[(DRY, 0.)]), &sound);
        let wet = between(&wet, 300., 12_000.) - between(&sound, 300., 12_000.);
        let bus = clips::loudness(&settled(&only_wet(knobs), &sound)) - clips::loudness(&sound);
        println!(
            "{:16} {louder:+.2} dB, mono {mono:+.2}, peak {peak:.1} dBFS, wet {wet:.1}, on a bus {bus:.1}",
            preset.name
        );
        let is_good =
            louder.abs() <= 0.5 && mono.abs() <= 1. && peak <= 0. && (-26. ..=-4.).contains(&wet);
        if !is_good {
            wrong.push(preset.name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// How much the space changes: the mean difference in decibels over windows of 50 ms and third
/// octaves, wherever the dry sound is within 40 dB of its loudest place.
fn change(dry: &Music, mix: &Music) -> f64 {
    const WINDOW: usize = 2400;
    let cells = |sound: &Music| -> Vec<f64> {
        let one = |x: &[f64; WINDOW]| {
            let shaped = x.iter().enumerate();
            let shaped: Vec<_> = shaped
                .map(|(i, x)| x * (PI * i as f64 / WINDOW as f64).sin())
                .collect();
            let power = spectrum(&shaped, 1 << 13);
            let bands = (0..24).map(|i| 63. * 2f64.powf(f64::from(i) / 3.));
            let level = |hz: f64| decibels(band(&power, RATE, hz * 0.89, hz * 1.122));
            bands.map(level).collect::<Vec<_>>()
        };
        side(sound).as_chunks().0.iter().flat_map(one).collect()
    };
    let (dry, mix) = (cells(dry), cells(mix));
    let top = dry.iter().copied().fold(f64::MIN, f64::max);
    let heard = dry.iter().zip(&mix).filter(|(dry, _)| **dry > top - 40.);
    let all: Vec<_> = heard.map(|(dry, mix)| mix - dry).collect();
    (energy(&all) / all.len() as f64).sqrt()
}

#[test]
fn a_preset_can_be_heard() {
    let mut wrong = vec![];
    for (index, preset) in Effect::Reverb.presets().iter().enumerate() {
        let sound = music_for(preset.name);
        let played = settled(&Effect::Reverb.preset(index).unwrap(), &sound);
        let change = change(&sound, &played);
        println!("{:16} changes the sound by {change:.2} dB", preset.name);
        if change < 0.6 {
            wrong.push(preset.name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Or two names would stand for one sound.
#[test]
fn no_two_presets_share_a_space_of_nearly_the_same_size_and_decay() {
    let all = Effect::Reverb.presets().iter().map(|preset| preset.name);
    let all: Vec<_> = all.map(|name| (name, preset(name))).collect();
    let value = |knobs: &[(u16, f64)], id| knobs.iter().find(|knob| knob.0 == id).unwrap().1;
    for (i, (name, a)) in all.iter().enumerate() {
        for (other, b) in &all[..i] {
            let is_near = |id| (value(a, id) / value(b, id)).ln().abs() < 0.15;
            let is_same = value(a, TYPE) == value(b, TYPE) && is_near(SIZE) && is_near(DECAY);
            assert!(!is_same, "{name} and {other}");
        }
    }
}

#[test]
fn a_preset_names_only_knobs_that_the_reverb_has() {
    let reverb = Effect::Reverb;
    for (index, preset) in reverb.presets().iter().enumerate() {
        let all = reverb.preset(index).unwrap();
        assert_eq!(all.len(), reverb.parameters().len());
        for (i, (id, value)) in preset.knobs.iter().enumerate() {
            let name = preset.name;
            let knob = reverb.parameter(*id);
            let knob = knob.unwrap_or_else(|| panic!("{name}: {id}"));
            assert_eq!(knob.clamp(*value), *value, "{name}: {}", knob.name);
            // The space stands there even if it is the usual one.
            let is_named = knob.default != *value || *id == TYPE;
            assert!(is_named, "{name}: {} is so anyway", knob.name);
            let is_twice = preset.knobs[..i].iter().any(|(other, _)| other == id);
            assert!(!is_twice, "{name}: {}", knob.name);
        }
        assert!(!preset.good_for.is_empty());
        assert_eq!(preset.knobs[0].0, TYPE, "{}", preset.name);
    }
    assert_eq!(reverb.preset(reverb.presets().len()), None);
}

fn side(sound: &Music) -> Vec<f64> {
    sound.iter().map(|x| x[0]).collect()
}

/// The answer of a preset to one sample, without the dry sound.
fn answer(name: &str, seconds: f64) -> Vec<f64> {
    let (mut p, _) = create(Effect::Reverb, RATE, &only_wet(preset(name)));
    let mut sound = vec![[0.; 2]; (seconds * RATE) as usize];
    sound[0] = [1.; 2];
    side(&through(&mut *p, &sound))
}

/// What the purposes promise.
#[test]
fn the_presets_do_what_they_are_for() {
    // The tail steps back while somebody sings.
    for (name, least) in [("Vocal Plate", 3.), ("Vocal Hall", 4.), ("Guitar Solo", 4.)] {
        let sound = music_for(name);
        let ducked = settled(&only_wet(preset(name)), &sound);
        let usual = settled(&only_wet(with(preset(name), &[(DUCKING, 0.)])), &sound);
        let less = clips::loudness(&usual) - clips::loudness(&ducked);
        println!("{name}: {less:.1} dB less under the music");
        assert!(less > least, "{name}: {less}");
    }
    // Low notes stay dry.
    let bass = music::bass();
    let wet = settled(&with(preset("Bass Room"), &[(DRY, 0.)]), &bass);
    let low = between(&wet, 30., 130.) - between(&bass, 30., 130.);
    println!("Bass Room: {low:.1} dB of the low notes");
    assert!(low < -30.);
    // No tail, and one that is gone before the next beat.
    for (name, most) in [
        ("Drum Ambience", 0.35),
        ("Mix Room", 0.55),
        ("Drum Room", 0.7),
    ] {
        let sound = answer(name, 2.);
        let last = energy(&sound[(most * RATE) as usize..]);
        let left = decibels(last / energy(&sound));
        println!("{name}: {left:.1} dB left after {most} s");
        assert!(left < -50., "{name}: {left}");
    }
    // Air takes the highs away in a building of this size.
    for (hz, most) in [(4000., 3.4), (8000., 1.6)] {
        let highs = filtered(&answer("Cathedral", 11.), RATE, around(hz, 1.));
        let seconds = decay(&highs, RATE);
        println!("Cathedral: {seconds:.2} s at {hz} Hz");
        assert!(seconds < most, "Cathedral: {seconds} s at {hz} Hz");
    }
    // A cloud comes slowly, and what is for drums at once.
    let middle = |name: &str| {
        let sound = answer(name, 3.);
        let half = energy(&sound) / 2.;
        let mut sum = 0.;
        let at = sound.iter().position(|x| {
            sum += x * x;
            sum > half
        });
        at.unwrap() as f64 / RATE * 1000.
    };
    let (pad, drums) = (middle("Synth Pad"), middle("Drum Ambience"));
    println!("half of the sound after {pad:.0} and {drums:.0} ms");
    assert!(pad > 200. && drums < 40.);
}

/// From nothing, without the step of a cut, because one hears it as a click.
fn fade<'a>(sound: impl Iterator<Item = &'a mut [f64; 2]>, seconds: f64) {
    let all = (seconds * RATE) as usize;
    for (i, frame) in sound.take(all).enumerate() {
        *frame = frame.map(|x| x * i as f64 / all as f64);
    }
}

/// Four seconds without, then with the preset, and two more in which it dies away.
fn before_and_after(name: &str) -> Music {
    let sound = music_for(name);
    let mut fed = sound.clone();
    // Only here: in the middle of the file one part follows the other like the bars of a loop.
    fade(fed.iter_mut().rev(), 0.05);
    fed.resize(music::FRAMES * 3 / 2, [0.; 2]);
    let (mut p, _) = create(Effect::Reverb, RATE, &preset(name));
    let mut all = sound;
    all.extend(through(&mut *p, &fed));
    all
}

#[test]
#[ignore = "writes files into the folder CLIPS"]
fn write_clips() {
    let folder = std::path::PathBuf::from(std::env::var("CLIPS").unwrap());
    let write = |number: usize, name: &str, mut sound: Music| {
        // The end of a tail shall not be cut off.
        fade(sound.iter_mut().rev(), 0.3);
        clips::write(&folder, &format!("{number}-{name}"), &sound);
    };

    // The same hit in each space, with the decay for which the space was made.
    let hit: Music = music::snare()[24_000..]
        .iter()
        .take(19_200)
        .copied()
        .collect();
    let mut six = vec![];
    for space in [ROOM, CHAMBER, HALL, PLATE, FOIL, BLOOM] {
        let knobs = [
            (TYPE, space as f64),
            (DECAY, OWN[space]),
            (3, 0.),
            (WET, 30.),
        ];
        let (mut p, _) = create(Effect::Reverb, RATE, &knobs);
        let mut sound = hit.clone();
        sound.resize((1.65 * RATE) as usize, [0.; 2]);
        six.extend(through(&mut *p, &sound));
    }
    write(1, "snare-room-chamber-hall-plate-foil-bloom", six);
    for (number, name) in [
        (2, "Vocal Plate"),
        (3, "Vocal Hall"),
        (4, "Drum Room"),
        (5, "Piano Hall"),
        (6, "Guitar Solo"),
        (7, "Shimmer Pad"),
        (8, "Mix Room"),
    ] {
        let file = format!("dry-then-{}", name.to_lowercase().replace(' ', "-"));
        let mut sound = before_and_after(name);
        if name == "Shimmer Pad" {
            // The end of this loop rings into its beginning.
            fade(sound.iter_mut(), 0.05);
        }
        write(number, &file, sound);
    }

    // A chord is held from its second second on. Let go, it dies away.
    let mut chord: Music = music::pad().into_iter().take(72_000).collect();
    fade(chord.iter_mut(), 0.05);
    fade(chord.iter_mut().rev(), 0.05);
    chord.resize((9.9 * RATE) as usize, [0.; 2]);
    let (mut p, controls) = create(Effect::Reverb, RATE, &[(WET, 45.)]);
    let mut held = vec![];
    for (from, to, freeze) in [(0., 1.2, 0.), (1.2, 6.5, 1.), (6.5, 9.9, 0.)] {
        controls.set(FREEZE, freeze);
        let part = (from * RATE) as usize..(to * RATE) as usize;
        held.extend(through(&mut *p, &chord[part]));
    }
    write(9, "chord-held-then-released", held);
}

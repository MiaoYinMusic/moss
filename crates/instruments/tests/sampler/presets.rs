//! The presets that come with the Sampler, each with what it is made for.

use super::music::{Sides, piece, programme, top};
use super::*;
use moss_instruments::{Instrument::Sampler, sampler::preset_purpose};

fn presets() -> impl Iterator<Item = (&'static str, Vec<(u16, f64)>)> {
    let names = Sampler.presets().into_iter().enumerate();
    names.map(|(i, name)| (name, Sampler.preset(i).unwrap()))
}

/// The same Mode without anything else, and with recordings that are not too loud for it.
fn plain(knobs: &[(u16, f64)]) -> [(u16, f64); 1] {
    [*knobs.iter().find(|knob| knob.0 == 2040).unwrap()]
}

#[test]
fn each_preset_sets_all_knobs_and_is_another_one() {
    let all: Vec<_> = presets().collect();
    assert_eq!(all.len(), 17);
    for (i, (name, knobs)) in all.iter().enumerate() {
        assert!(preset_purpose(i).is_some_and(|text| text.len() > 8));
        let ids = knobs.iter().map(|knob| knob.0);
        assert!(ids.eq(Sampler.parameters().iter().map(|knob| knob.id)));
        for (id, value) in knobs {
            let knob = Sampler.parameter(*id).unwrap();
            assert_eq!(knob.clamp(*value), *value, "{name}: {}", knob.name);
        }
        let before = &all[..i];
        assert!(before.iter().all(|it| it.0 != *name && it.1 != *knobs));
    }
    // The first is a new Sampler.
    let new = Sampler
        .parameters()
        .iter()
        .map(|knob| (knob.id, knob.default));
    assert!(new.eq(all[0].1.iter().copied()));
    assert_eq!(preset_purpose(17), None);
    assert_eq!(Sampler.preset(17), None);
}

/// Nobody shall choose one because it is louder. Level says what is missing.
#[test]
fn presets_are_as_loud_as_the_plain_sound() {
    let mut wrong = vec![];
    for (name, knobs) in presets() {
        let piece = piece(name);
        let before = piece.play(&plain(&knobs));
        let sound = piece.play(&knobs);
        let change = programme(&sound) - programme(&before);
        // As if the recordings were loud: the highest of the plain sound at -6 dBFS.
        let peak = top(&sound) - top(&before) - 6.;
        println!("{name}: {change:+.2} LU, peak {peak:.1} dBFS");
        if change.abs() > 0.5 || peak > -1. {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// One after the other, with what still sounds under the next one.
fn join(parts: Vec<Sides>) -> Sides {
    let mut all = [vec![], vec![]];
    for part in parts {
        let at = all[0].len();
        for (all, part) in all.iter_mut().zip(part) {
            all.resize(at + part.len(), 0.);
            for (all, x) in all[at..].iter_mut().zip(part) {
                *all += x;
            }
        }
    }
    all
}

/// Into `target/instruments/clips`, each at -16 LUFS and at most ten seconds long.
#[test]
#[ignore = "writes sound files for people who want to hear them"]
fn clips() {
    let folder = env!("CARGO_MANIFEST_DIR").to_owned() + "/../../target/instruments/clips";
    let folder = std::env::var("MOSS_CLIPS").unwrap_or(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let knobs = |name: &str| presets().find(|it| it.0 == name).unwrap().1;
    let own = |name: &str| piece(name).play(&knobs(name));
    // The first beats of a piece.
    let part = |piece: &str, preset: &str, beats: f64| {
        let mut piece = self::piece(piece);
        piece.notes.retain(|note| note.0 < beats);
        piece.beats = beats + 0.5;
        piece.play(&knobs(preset))
    };
    let one_snare = {
        let mut piece = piece("One Shot");
        piece.samples.truncate(1);
        piece.notes.truncate(16);
        piece.beats = 4.5;
        piece.play(&knobs("One Shot"))
    };
    let snares = {
        let mut piece = piece("Living Hits");
        piece.notes.truncate(16);
        piece.beats = 6.;
        piece.play(&knobs("Living Hits"))
    };
    let clips = [
        ("Velocity Piano, from soft to loud", own("Velocity Piano")),
        ("Sub Slide", own("Sub Slide")),
        ("Legato Bass", own("Legato Bass")),
        (
            "Vocal Chop, then Telephone",
            join(vec![
                part("Vocal Chop", "Vocal Chop", 8.),
                part("Telephone", "Telephone", 7.5),
            ]),
        ),
        (
            "Slice, then Tight Break, then Crate Break",
            join(
                ["Slice", "Tight Break", "Crate Break"]
                    .map(|it| part(it, it, 4.))
                    .into(),
            ),
        ),
        (
            "One snare again and again, then Living Hits with four",
            join(vec![one_snare, snares]),
        ),
        (
            "Worn Keys, then Glass Pluck",
            join(vec![
                part("Worn Keys", "Worn Keys", 7.),
                part("Glass Pluck", "Glass Pluck", 6.5),
            ]),
        ),
        ("Slow Pad", own("Slow Pad")),
        ("Gated Pad", own("Gated Pad")),
        (
            "Riser, then Moving Start",
            join(vec![
                part("Riser", "Riser", 8.),
                part("Moving Start", "Moving Start", 8.),
            ]),
        ),
    ];
    for (n, (name, mut sides)) in clips.into_iter().enumerate() {
        sides.iter_mut().for_each(|side| side.truncate(480_000));
        // Nothing stops at once.
        let frames = sides[0].len();
        for side in &mut sides {
            for (i, x) in side[frames - 9600..].iter_mut().enumerate() {
                *x *= 1. - i as f32 / 9600.;
            }
        }
        let gain = (-16. - programme(&sides)).min(-1. - top(&sides));
        let gain = 10f64.powf(gain / 20.) as f32;
        sides.iter_mut().flatten().for_each(|x| *x *= gain);
        let seconds = frames as f64 / RATE;
        let (level, peak) = (programme(&sides), top(&sides));
        println!(
            "{:02} {name}: {seconds:.1} s, {level:.1} LUFS, {peak:.1} dBFS",
            n + 1
        );
        let samples: Vec<_> = (sides[0].iter().zip(&sides[1]))
            .flat_map(|(l, r)| [*l, *r])
            .collect();
        let path = format!("{folder}/{:02} {name}.wav", n + 1);
        moss_media_files::write_wav(path, &samples, RATE, 2, moss_media_files::Format::Pcm24)
            .unwrap();
    }
}

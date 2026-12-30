//! Check the text form of the sounds of a Wave Synth, and those that come with Moss.

use moss_instruments::wave::preset::{CATEGORIES, Preset, Unreadable, factory, values_of};
use moss_instruments::wave::{Part, SOURCES, TARGETS, pair};
use std::collections::{BTreeMap, BTreeSet};

/// The id of an amount, or of another part of the modulation.
fn way(source: &str, target: u16, part: Part) -> u16 {
    let source = SOURCES.iter().position(|it| *it == source).unwrap();
    let target = TARGETS.iter().position(|it| *it == target).unwrap();
    pair(source, target, part)
}

/// Something of each kind.
fn sample() -> Preset {
    let values = [
        (4001, 1.),
        (4101, 22.),
        (4102, 100. / 3.),
        (4107, -12.),
        (4200, 1.),
        (4202, 1_234.567_890_123_456_7),
        (way("LFO 1", 4202, Part::Amount), 40.),
        (way("LFO 1", 4202, Part::BothWays), 0.),
        (way("LFO 1", 4202, Part::Via), 14.),
        // Assigned, although it does nothing yet.
        (way("Macro 1", 4202, Part::Amount), 0.),
    ];
    Preset {
        name: "Großer Bass 低音".into(),
        category: "Bass".into(),
        good_for: String::new(),
        macros: [
            "Brightness".into(),
            String::new(),
            "Wob ble".into(),
            String::new(),
        ],
        values: values.into(),
        unknown: Vec::new(),
    }
}

/// People send each other these files, so they look like this for ever.
const TEXT: &str = "\
moss preset 1
device Wave Synth
name Großer Bass 低音
category Bass
macro 1 Brightness
macro 3 Wob ble
4001 1
4101 22
4102 33.333333333333336
4107 -12
4200 1
4202 1234.5678901234567
19540 40
19541 0
19542 14
23636 0
end
";

fn read(text: &str) -> Result<Preset, Unreadable> {
    Preset::read(text.as_bytes())
}

#[test]
fn it_reads_what_it_writes() {
    let preset = sample();
    assert_eq!(preset.write(), TEXT);
    assert_eq!(read(TEXT), Ok(preset.clone()));
    // As some editors on Windows leave it.
    assert_eq!(read(&TEXT.replace('\n', "\r\n")), Ok(preset));
}

/// A name in a shared song can be anything, and one with a line of its own would end the file.
#[test]
fn a_name_stays_on_its_line() {
    let mut preset = sample();
    preset.name = " Two\nend\n".into();
    preset.macros[1] = "\u{7}\n".into();
    let read = read(&preset.write()).unwrap();
    assert_eq!(
        (read.name.as_str(), read.macros[1].as_str()),
        ("Two end", "")
    );
    assert_eq!(read.values, preset.values);
}

/// A newer Moss may add lines that this one can do without.
#[test]
fn unknown_lines_stay() {
    let lines = ["color 3", "macro 5 Fifth", "words  with   spaces", "lonely"];
    let text = TEXT.replace("4001 1\n", &format!("{}\n\n4001 1\n", lines.join("\n")));
    let preset = read(&text).unwrap();
    assert_eq!(preset.unknown, lines);
    assert_eq!(preset.values, sample().values);
    let again = preset.write();
    assert!(again.ends_with(&format!("23636 0\n{}\nend\n", lines.join("\n"))));
    assert_eq!(read(&again), Ok(preset));
}

/// A line that begins with a space belongs to the one before it. Behind a line that only a newer
/// Moss understands it can be anything, and behind any other it is half a sound.
#[test]
fn a_line_that_begins_with_a_space_never_vanishes() {
    let block = "notes\n  dark and slow\n\t4202 5\n  end\n";
    let text = TEXT.replace("4001 1\n", &format!("{block}4001 1\n"));
    let preset = read(&text).unwrap();
    assert_eq!(preset.values, sample().values);
    assert_eq!(preset.unknown, block.lines().collect::<Vec<_>>());
    assert!(preset.write().ends_with(&format!("\n{block}end\n")));
    assert_eq!(read(&preset.write()), Ok(preset));

    let lines: Vec<_> = TEXT.lines().collect();
    for at in 0..lines.len() {
        for space in [" ", "\t", "\u{a0}"] {
            let mut lines: Vec<_> = lines.iter().map(|line| line.to_string()).collect();
            lines[at].insert_str(0, space);
            let text = lines.join("\n") + "\n";
            assert_eq!(read(&text), Err(Unreadable::Damaged), "{text}");
        }
    }
    // An empty line can have some.
    assert_eq!(read(&TEXT.replace("4001", "  \n4001")), Ok(sample()));
}

/// Somebody can have typed one more. A song has none at the ends of a name either.
#[test]
fn spaces_around_a_name_do_not_count() {
    let lines = ["name ", "category ", "macro 1 ", "macro 3 "];
    let mut text = TEXT.to_owned();
    for line in lines {
        text = text.replace(&format!("\n{line}"), &format!("\n{line} "));
    }
    text = text.replace("Brightness\n", "Brightness \n");
    assert_eq!(read(&text), Ok(sample()));
}

#[test]
fn a_torn_file_is_refused() {
    let file = TEXT.as_bytes();
    let whole = file.len() - 1;
    for length in 0..whole {
        let read = Preset::read(&file[..length]);
        assert_eq!(read, Err(Unreadable::Damaged), "after {length} bytes");
    }
    // Only the end of its last line is missing.
    assert_eq!(Preset::read(&file[..whole]), Ok(sample()));
}

/// Half a sound would be a wrong one, so there is none.
#[test]
fn a_file_with_something_that_no_knob_can_have_is_refused() {
    // The last line for a knob counts.
    let with = |line: &str| read(&TEXT.replace("\nend\n", &format!("\n{line}\nend\n")));
    assert_eq!(with("4001 2").map(|it| it.values[&4001]), Ok(2.));
    let newer = [
        "4116 1",   // no knob yet
        "16383 0",  // the same
        "33792 10", // from source 18
        "4101 40",  // table 41
        "19542 20", // via source 20
    ];
    // The first place without an item in the other menus.
    let later_items = [
        "4002 3", "4161 4", "4171 3", "4201 11", "4400 7", "4403 24", "4404 3", "6002 3",
        "6303 21", "6402 3",
    ];
    for line in newer.into_iter().chain(later_items) {
        assert_eq!(with(line), Err(Unreadable::Newer), "{line}");
    }
    let damaged = [
        "4001", "4001 ", "4001 1 2", "4001 one", "4001 nan", "4001 inf", "4001 17", "4001 0",
        "4101 1.5", "4101 128", "4002 16", "4400 32", "4200 2", "70000 1", "4001x 1",
    ];
    for line in damaged {
        assert_eq!(with(line), Err(Unreadable::Damaged), "{line}");
    }
    let of = |from: &str, to: &str| read(&TEXT.replace(from, to));
    assert_eq!(of("preset 1", "preset 2"), Err(Unreadable::Newer));
    assert_eq!(of("Wave Synth", "Wave Drum"), Err(Unreadable::Newer));
    assert_eq!(of("device Wave Synth\n", ""), Err(Unreadable::Damaged));
    assert_eq!(of("moss preset 1", "RIFF"), Err(Unreadable::Damaged));
    assert_eq!(read(&(TEXT.to_owned() + TEXT)), Err(Unreadable::Damaged));
    assert_eq!(read(&(TEXT.to_owned() + "\n\n")), Ok(sample()));
}

/// What a song holds for a slot can be more than a preset needs.
#[test]
fn a_preset_holds_only_what_differs() {
    let assigned = way("LFO 2", 4204, Part::Amount);
    let [both, via] = [Part::BothWays, Part::Via].map(|part| way("LFO 2", 4204, part));
    let of = |knobs: &[(u16, f64)]| values_of(&knobs.iter().copied().collect());
    let only = |knobs: &[(u16, f64)]| Some(knobs.iter().copied().collect::<BTreeMap<_, _>>());
    // The usual values go, but not an amount of 0.
    assert_eq!(of(&[(4001, 16.), (4000, -3.)]), only(&[(4000, -3.)]));
    let usual = [(assigned, 0.), (both, 1.), (via, 0.)];
    assert_eq!(of(&usual), only(&[(assigned, 0.)]));
    let other = [(assigned, 5.), (both, 0.), (via, 2.)];
    assert_eq!(of(&other), only(&other));
    // Without an amount nothing is assigned.
    assert_eq!(of(&other[1..]), only(&[]));
    // A song can hold more than the knob has.
    assert_eq!(of(&[(4001, 99.), (4000, 99.)]), only(&[(4000, 6.)]));
    // Something that only a newer Moss knows.
    assert_eq!(of(&[(4116, 1.), (4000, -3.)]), None);
    assert_eq!(of(&[(4101, 40.)]), None);
}

/// They are as Moss would write them: sorted, only values that a knob can have, and none that it
/// has already.
#[test]
fn every_factory_value_is_known_and_no_default() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/wave/presets");
    let mut files = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n");
        let of_file = |preset: &&Preset| {
            let name = preset.category.to_lowercase() + ".txt";
            path.file_name().unwrap() == name.as_str()
        };
        let written: String = factory()
            .iter()
            .filter(of_file)
            .map(Preset::write)
            .collect();
        assert_eq!(text, written, "{}", path.display());
        files += 1;
    }
    let categories: Vec<_> = factory().iter().map(|it| it.category.as_str()).collect();
    assert_eq!(categories.iter().collect::<BTreeSet<_>>().len(), files);
    let place = |category| CATEGORIES.iter().position(|it| *it == category);
    assert!(categories.iter().map(|it| place(*it).unwrap()).is_sorted());
    for preset in factory() {
        assert_eq!(values_of(&preset.values), Some(preset.values.clone()));
        assert!(
            preset.macros.iter().all(|name| !name.is_empty()),
            "{}",
            preset.name
        );
        assert_eq!(preset.unknown, [""; 0], "{}", preset.name);
    }
    let names: BTreeSet<_> = factory().iter().map(|it| it.name.to_lowercase()).collect();
    assert_eq!(names.len(), factory().len());
}

/// Two each of the five that songs need most, one each of the others, and in Bass and Other one
/// that uses everything.
#[test]
fn each_category_has_a_sound() {
    let count = |category: &&str| {
        factory()
            .iter()
            .filter(|it| it.category == *category)
            .count()
    };
    assert_eq!(
        CATEGORIES.each_ref().map(count),
        [3, 2, 2, 2, 2, 1, 1, 1, 1, 1]
    );
}

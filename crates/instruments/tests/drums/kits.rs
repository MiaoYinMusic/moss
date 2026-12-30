//! The kits that come with the Drums.

use crate::kit::beat;
use crate::measure::*;
use crate::song::{Song, hit, on};
use moss_instruments::{Instrument::Drums, PADS, drums::kit_purpose};

pub fn kits() -> impl Iterator<Item = (&'static str, Vec<(u16, f64)>)> {
    let kits = Drums.presets().into_iter().enumerate();
    kits.map(|(n, name)| (name, Drums.preset(n).unwrap()))
}

/// Four bars at 120 BPM, so that nobody chooses a kit only because it is louder.
#[test]
fn kits_are_equally_loud_and_do_not_clip() {
    let mut rows = Rows::default();
    for (name, knobs) in kits() {
        let sound = Song::new(&knobs).play(4 * 96000 + 48000, &beat(4));
        rows.near(name, programme(&sound), -16.4..=-16.2);
        rows.near(&format!("{name}, peak"), peak(&sound), -12. ..=-0.5);
        let mean = |side: &Vec<f32>| side.iter().map(|x| f64::from(*x)).sum::<f64>();
        let constant = sound
            .iter()
            .map(|side| (mean(side) / side.len() as f64).abs());
        let constant = db(constant.fold(0., f64::max));
        // A swing that begins at zero has an area, so a low drum has some of it.
        rows.near(&format!("{name}, constant part"), constant, -300. ..=-50.);
    }
}

type Pattern = &'static [(u8, &'static str)];

/// Two bars at 120 BPM. In a pattern, x is a hit in this sixteenth.
fn bars(pattern: Pattern) -> Vec<(usize, u8, moss_audio_engine::NoteKind)> {
    let mut events = Vec::new();
    for sixteenth in 0..32 {
        for (key, hits) in pattern {
            if hits.as_bytes()[sixteenth % 16] == b'x' {
                events.push(on(sixteenth * 6000, *key, 127));
            }
        }
    }
    events
}

/// One that is good for a beat is as good for a fill, or for percussion beside another kit.
#[test]
fn kits_are_equally_loud_on_other_beats_too() {
    let mut rows = Rows::default();
    let patterns: [(&str, Pattern); 4] = [
        (
            "house",
            &[
                (36, "x...x...x...x..."),
                (39, "....x.......x..."),
                (42, "x.x.x.x.x.x.x.x."),
                (46, "..x...x...x...x."),
            ],
        ),
        (
            "hats",
            &[
                (36, "x..............."),
                (37, "....x.......x..."),
                (42, "x.x.x.x.x.x.x.x."),
            ],
        ),
        (
            "fill",
            &[
                (36, "x...x...x...x..."),
                (41, "x.x.....x.x....."),
                (45, "....x.x.....x.x."),
                (49, "x..............."),
                (50, "xx......xx......"),
            ],
        ),
        (
            "percussion",
            &[
                (41, "x..x..x...x.x..."),
                (42, "x.xxx.xxx.xxx.xx"),
                (44, "..x...x...x...x."),
                (45, "..x.....x.....x."),
                (46, "....x.......x..."),
                (50, "......x.....x..x"),
            ],
        ),
    ];
    for (name, pattern) in patterns {
        let level = |knobs: Vec<_>| programme(&Song::new(&knobs).play(216000, &bars(pattern)));
        let levels: Vec<_> = kits().map(|(kit, knobs)| (level(knobs), kit)).collect();
        let most = levels.iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let least = levels.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let what = format!("{name}, {} against {}", most.1, least.1);
        rows.near(&what, most.0 - least.0, 0. ..=2.8);
    }
}

#[test]
fn no_kit_goes_over_full_scale_when_a_beat_is_full() {
    let mut rows = Rows::default();
    let full = bars(&[
        (36, "x...x...x...x..."),
        (38, "....x.......x..."),
        (39, "....x.......x..."),
        (42, "xxxxxxxxxxxxxxxx"),
        (49, "x.......x......."),
        (51, "x.x.x.x.x.x.x.x."),
        (54, "x.x.x.x.x.x.x.x."),
    ]);
    let all: Vec<_> = PADS.iter().map(|pad| on(0, pad.0, 127)).collect();
    for (name, knobs) in kits() {
        for (what, events) in [("full", &full), ("all pads at once", &all)] {
            let most = true_peak(&Song::new(&knobs).play(216000, events));
            rows.near(&format!("{name}, {what}"), most, -12. ..=0.);
        }
    }
}

#[test]
fn each_kick_can_be_heard_on_a_small_speaker() {
    let mut rows = Rows::default();
    for (name, knobs) in kits() {
        let kick = hit(&knobs, 36, 127, 0.5);
        rows.near(name, lost_on_a_small_speaker(&kick), 0. ..=17.);
    }
}

/// So that a pad that somebody tries is neither lost nor a shock.
#[test]
fn no_pad_of_a_kit_is_much_louder_than_its_kick_or_silent() {
    let mut rows = Rows::default();
    for (name, knobs) in kits() {
        let level = |key| loudness(&hit(&knobs, key, 127, 0.5));
        let kick = level(36);
        for (key, pad) in PADS {
            rows.near(&format!("{name}, {pad}"), level(key) - kick, -16. ..=4.);
        }
    }
}

#[test]
fn each_kit_sets_all_knobs_and_is_another_one() {
    let all: Vec<_> = kits().collect();
    assert_eq!(all.len(), 14);
    for (n, (name, knobs)) in all.iter().enumerate() {
        assert!(kit_purpose(n).is_some(), "{name}");
        let ids = knobs.iter().map(|knob| knob.0);
        assert!(
            ids.eq(Drums.parameters().iter().map(|knob| knob.id)),
            "{name}"
        );
        for (id, value) in knobs {
            let knob = Drums.parameter(*id).unwrap();
            assert_eq!(
                knob.clamp(*value),
                *value,
                "{name} {} {}",
                knob.group,
                knob.name
            );
        }
        assert!(
            all[..n]
                .iter()
                .all(|(other, them)| other != name && them != knobs)
        );
    }
    // The first is what new Drums have.
    let first = Drums
        .parameters()
        .iter()
        .map(|knob| (knob.id, knob.default));
    assert!(first.eq(all[0].1.iter().copied()));
}

//! The kits that come with the Drums.

use crate::kit::beat;
use crate::measure::*;
use crate::song::{Song, hit};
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

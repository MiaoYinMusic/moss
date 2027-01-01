//! Invented samples for the tests and the pictures.

use super::*;
use moss_project_model::{FileHash, Zone};
use moss_project_session::FileState;

const SECOND: u64 = 48_000;

fn recording(id: u128, name: &str, length: f64) -> ZoneView {
    let file = FileHash([id as u8; 32]);
    let frames = (length * SECOND as f64) as u64;
    ZoneView {
        analysis: None,
        tempo: (120., false),
        id: ZoneId::from_raw(id),
        zone: Zone::new(file, frames),
        bounce: false,
        release: None,
        turn_of: None,
        name: name.into(),
        samples: None,
        peaks: None,
        state: FileState::Ready,
    }
}

/// Six samples on the keys. The second one is open and loops, and two recordings take turns with
/// the third.
pub(super) fn samples(data: &mut PanelData) {
    let names = ["C2", "C3", "F3", "C4", "F4", "C5"];
    let sample =
        |(n, key): (usize, &str)| recording(n as u128 + 1, &format!("Tape Choir {key}"), 4.2);
    data.zones = names.into_iter().enumerate().map(sample).collect();
    let second = &mut data.zones[1];
    second.zone.sustain = Some((SECOND * 27 / 20, SECOND * 18 / 5));
    second.zone.crossfade = SECOND * 18 / 100;
    second.release = Some(true);
    let turn = |n: u128| ZoneView {
        turn_of: Some(ZoneId::from_raw(3)),
        ..recording(10 + n, &format!("Tape Choir F3 {}", n + 2), 3.9)
    };
    data.turns = [0, 1].map(turn).into();
}

pub(super) fn one_hit(data: &mut PanelData) {
    data.zones = vec![recording(1, "Oak Snare 1", 0.49)];
}

/// The second of `samples` with a part of the sound.
pub(super) fn second(part: Option<u8>) -> Open {
    Open {
        part,
        chosen: Some(2),
        ..Open::default()
    }
}

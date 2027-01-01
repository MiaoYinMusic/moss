//! The numbers of the sample that is open: how it loops and whether it plays backwards. They stand
//! in the song beside the sample and not among the knobs of the device.

use super::*;
use crate::widgets::parameters::ms;
use family::own::{Own, Turned};
use moss_effects::{Kind, Unit};
use moss_project_model::Zone;
use moss_project_session::{LoopWay, SAMPLE_RATE as FRAMES, sampler::room_for_fade};

pub(super) const LOOP: u16 = 60101;
pub(super) const CROSSFADE: u16 = 60102;
/// What a loop does when the key is up.
pub(super) const AFTER: u16 = 60103;
pub(super) const REVERSE: u16 = 60104;

const WAYS: [LoopWay; 3] = [LoopWay::Off, LoopWay::Forward, LoopWay::Both];
/// The place of Play to End in the menu After Release.
const TO_END: f64 = 1.;

const FADE: Kind = Kind::Range {
    min: 0.,
    mid: 500.,
    max: 60_000.,
    unit: Unit::Milliseconds,
};

static NUMBERS: [Parameter; 4] = [
    Parameter::new(
        LOOP,
        n!("Loop").0,
        Kind::Choice(&[n!("Off").0, n!("Forward" as direction).0, n!("Both Ways").0]),
        0.,
    ),
    Parameter::new(CROSSFADE, n!("Crossfade").0, FADE, 0.),
    Parameter::new(
        AFTER,
        n!("After Release").0,
        Kind::Choice(&[n!("Keep Looping").0, n!("Play to End").0]),
        0.,
    ),
    Parameter::new(REVERSE, n!("Reverse").0, Kind::Switch, 0.),
];

pub(super) const OF_THE_SAMPLE: Own = Own {
    parameters: || &NUMBERS,
    values: |shown| sample(shown.data, shown.open).map_or_else(BTreeMap::new, values),
    turn,
};

fn values(view: &ZoneView) -> BTreeMap<u16, f64> {
    let way = WAYS.iter().position(|way| *way == way_of(view));
    [
        (LOOP, way.expect("all ways") as f64),
        (CROSSFADE, milliseconds(view.zone.crossfade)),
        (AFTER, if stays(view) { 0. } else { TO_END }),
        (REVERSE, f64::from(u8::from(view.zone.reverse))),
    ]
    .into()
}

pub(super) fn way_of(view: &ZoneView) -> LoopWay {
    match view.zone.sustain {
        None => LoopWay::Off,
        Some(_) if view.bounce => LoopWay::Both,
        Some(_) => LoopWay::Forward,
    }
}

/// Whether the loop goes on after the key is up. An old loop ends there.
fn stays(view: &ZoneView) -> bool {
    view.release == Some(true)
}

pub(super) fn milliseconds(frames: u64) -> f64 {
    frames as f64 * 1000. / FRAMES
}

/// How long the fade can be at most.
fn longest_fade(view: &ZoneView) -> u64 {
    let Some((start, end)) = view.zone.sustain else {
        return 0;
    };
    let half = (end - start) / 2;
    match view.has_old_loop() {
        true => half,
        false => half.min(room_for_fade(view.frames(), (start, end))),
    }
}

fn turn(numbers: &BTreeMap<u16, f64>, shown: &Shown) -> Turned {
    let Some(view) = sample(shown.data, shown.open) else {
        return Turned::Knobs(Vec::new());
    };
    let before = values(view);
    let is_new = |id| numbers[&id] != before[&id];
    let zone = view.id;
    let way = WAYS[numbers[&LOOP] as usize];
    if is_new(LOOP) {
        // Who loops for the first time hears the loop until the sound has died away.
        let is_first = view.zone.sustain.is_none();
        let release = is_first.then(|| view.release.unwrap_or(true));
        return Turned::Once(PanelEvent::Loop { zone, way, release });
    }
    if is_new(AFTER) {
        let release = Some(numbers[&AFTER] != TO_END);
        return Turned::Once(PanelEvent::Loop { zone, way, release });
    }
    if is_new(REVERSE) {
        let reverse = numbers[&REVERSE] != 0.;
        let turned = Zone {
            reverse,
            ..view.zone
        };
        return Turned::Once(PanelEvent::Zone(zone, turned));
    }
    let crossfade = (numbers[&CROSSFADE] * FRAMES / 1000.).round() as u64;
    let crossfade = crossfade.min(longest_fade(view));
    Turned::Zone(
        zone,
        Zone {
            crossfade,
            ..view.zone
        },
    )
}

/// A hand can pull the fade further than there is room for. Then it says what one hears.
pub(super) fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let Some(view) = sample(shown.data, shown.open) else {
        return BTreeMap::new();
    };
    let longest = milliseconds(longest_fade(view));
    let is_over = (shown.values.get(&CROSSFADE)).is_some_and(|pulled| *pulled > longest);
    let note = Note {
        says: is_over.then(|| ms(longest)),
        ..Note::default()
    };
    [(CROSSFADE, note)].into()
}

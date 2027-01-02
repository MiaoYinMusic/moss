//! The numbers of the sample that is open: how it loops and whether it plays backwards. They stand
//! in the song beside the sample and not among the knobs of the device.

use super::cuts::{BORDER, Slices};
use super::*;
use crate::widgets::parameters::ms;
use family::own::{Own, Turned};
use instrument::waveform::slices::Piece;
use instrument::waveform::{Trim, View, WIDTH};
use moss_effects::{Kind, Unit};
use moss_project_model::{SliceEdit, Zone};
use moss_project_session::{LoopWay, SAMPLE_RATE as FRAMES, sampler::room_for_fade};
use moss_ui_kit::parameters::OwnStep;
use std::rc::Rc;
use std::sync::LazyLock;

pub(super) const LOOP: u16 = 60101;
pub(in crate::effect_panel) const CROSSFADE: u16 = 60102;
/// What a loop does when the key is up.
pub(super) const AFTER: u16 = 60103;
pub(super) const REVERSE: u16 = 60104;
/// Places in the file, in seconds.
pub(super) const START: u16 = 60105;
pub(super) const END: u16 = 60106;
pub(super) const LOOP_START: u16 = 60107;
pub(super) const LOOP_END: u16 = 60108;
pub(super) const ROOT: u16 = 60118;
pub(super) const KEYS_LOW: u16 = 60119;
pub(super) const KEYS_HIGH: u16 = 60120;
pub(super) const VELOCITY_LOW: u16 = 60121;
pub(super) const VELOCITY_HIGH: u16 = 60122;
pub(super) const CHOKE: u16 = 60123;
pub(super) const GAIN: u16 = 60124;
pub(super) const PAN: u16 = 60125;
pub(super) const FINE: u16 = 60126;

// These numbers have grips on the map as well as fields.
pub(super) const MAPPED: [u16; 5] = [ROOT, KEYS_LOW, KEYS_HIGH, VELOCITY_LOW, VELOCITY_HIGH];

/// As `Trim` counts them.
const PLACES: [u16; 4] = [START, END, LOOP_START, LOOP_END];

const WAYS: [LoopWay; 3] = [LoopWay::Off, LoopWay::Forward, LoopWay::Both];
/// The place of Play to End in the menu After Release.
const TO_END: f64 = 1.;

const MOST_FADE: f64 = 60_000.;
const FADE: Kind = Kind::Range {
    min: 0.,
    mid: 500.,
    max: MOST_FADE,
    unit: Unit::Milliseconds,
};

const PLACE: Kind = Kind::Range {
    min: 0.,
    mid: 600.,
    // No file of a song is as long as a day.
    max: 86_400.,
    unit: Unit::Seconds,
};

const OF_THE_ZONE: [Parameter; 8] = [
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
    Parameter::new(START, n!("Start").0, PLACE, 0.),
    Parameter::new(END, n!("End").0, PLACE, 0.),
    Parameter::new(LOOP_START, n!("Loop Start").0, PLACE, 0.),
    Parameter::new(LOOP_END, n!("Loop End").0, PLACE, 0.),
];

const KEY: Kind = Kind::Range {
    min: 0.,
    mid: 60.,
    max: 127.,
    unit: Unit::Key,
};

const VELOCITY_EDGE: Kind = Kind::Range {
    min: 1.,
    mid: 64.,
    max: 127.,
    unit: Unit::Count,
};

const OF_THE_MAP: [Parameter; 9] = [
    Parameter::new(ROOT, n!("Root").0, KEY, 60.),
    Parameter::new(KEYS_LOW, n!("Low").0, KEY, 0.),
    Parameter::new(KEYS_HIGH, n!("High").0, KEY, 127.),
    Parameter::new(VELOCITY_LOW, n!("Low").0, VELOCITY_EDGE, 1.),
    Parameter::new(VELOCITY_HIGH, n!("High").0, VELOCITY_EDGE, 127.),
    Parameter::new(CHOKE, n!("Choke").0, range(0., 64., 255., Unit::Count), 0.),
    Parameter::new(GAIN, n!("Gain").0, range(-96., 0., 24., Unit::Decibels), 0.),
    Parameter::new(PAN, n!("Pan").0, range(-100., 0., 100., Unit::Percent), 0.),
    Parameter::new(
        FINE,
        n!("Fine").0,
        range(-1200., 0., 1200., Unit::Cents),
        0.,
    ),
];

const fn range(min: f64, mid: f64, max: f64, unit: Unit) -> Kind {
    Kind::Range {
        min,
        mid,
        max,
        unit,
    }
}

static NUMBERS: LazyLock<Vec<Parameter>> = LazyLock::new(|| {
    let all = OF_THE_ZONE.into_iter().chain(cuts::NUMBERS);
    all.chain(OF_THE_MAP).collect()
});

pub(super) const OF_THE_SAMPLE: Own = Own {
    parameters: || &NUMBERS,
    values: |shown| {
        if shown.open.page == MAPPING {
            return mapping::selected(shown.data, shown.open)
                .zip(sample(shown.data, shown.open))
                .map_or_else(BTreeMap::new, |(first, open)| {
                    mapping_values(first.zone)
                        .chain(recording_values(open.zone))
                        .collect()
                });
        }
        let view = sample(shown.data, shown.open);
        view.map_or_else(BTreeMap::new, |view| values(shown, view))
    },
    about: |shown| {
        // The map is the same in each mode.
        if shown.open.page == MAPPING {
            return Vec::new();
        }
        // Where no curve moves it, one hears what the song has.
        let set = shown.data.values.get(&MODE);
        let set = set.filter(|_| shown.heard[&MODE] == shown.values[&MODE]);
        vec![*set.unwrap_or(&shown.heard[&MODE])]
    },
    turn,
};

/// What has been turned, if that changes nothing.
pub(super) const NEUTRAL: Turned = Turned::Knobs(Vec::new());

pub(super) fn values(shown: &Shown, view: &ZoneView) -> BTreeMap<u16, f64> {
    let way = WAYS.iter().position(|way| *way == way_of(view));
    let set = cuts::set_of(shown, view);
    let others = [
        way.expect("all ways") as f64,
        milliseconds(view.zone.crossfade),
        if stays(view) { 0. } else { TO_END },
        f64::from(u8::from(view.zone.reverse)),
    ];
    let places = places_of(&view.zone, &set).map(|frame| frame as f64 / FRAMES);
    let numbers = OF_THE_ZONE
        .into_iter()
        .zip(others.into_iter().chain(places));
    let clamped = numbers.map(|(parameter, value)| (parameter.id, parameter.clamp(value)));
    clamped.chain(cuts::of_the_set(shown, view, &set)).collect()
}

/// The frames of `PLACES`. Start and End are those of all slices together, and without a loop the
/// whole sample is one.
fn places_of(zone: &Zone, set: &[Piece]) -> [u64; 4] {
    let ends = (set[0].1.start, set[set.len() - 1].1.end);
    let (from, to) = zone.sustain.unwrap_or((zone.start, zone.end));
    [ends.0, ends.1, from, to]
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

fn mapping_values(zone: Zone) -> impl Iterator<Item = (u16, f64)> {
    let (low, high) = zone.keys;
    let (soft, hard) = zone.velocities;
    MAPPED
        .into_iter()
        .zip([zone.root, low, high, soft, hard].map(f64::from))
        .chain([(CHOKE, f64::from(zone.choke))])
}

fn recording_values(zone: Zone) -> [(u16, f64); 4] {
    [
        (GAIN, zone.gain_db),
        (PAN, 100. * zone.pan),
        (FINE, zone.cents),
        (REVERSE, f64::from(zone.reverse as u8)),
    ]
}

fn mapped(view: &ZoneView, numbers: &BTreeMap<u16, f64>) -> Zone {
    let mut zone = view.zone;
    let value = |id, before| numbers.get(&id).map_or(before, |v| v.round() as u8);
    let ends = |(first, last), low, high| {
        let a = value(low, first);
        let b = value(high, last);
        if a <= b {
            (a, b)
        } else if a != first {
            (b, b)
        } else {
            (a, a)
        }
    };
    zone.root = value(ROOT, zone.root);
    zone.keys = ends(zone.keys, KEYS_LOW, KEYS_HIGH);
    zone.velocities = ends(zone.velocities, VELOCITY_LOW, VELOCITY_HIGH);
    zone.choke = value(CHOKE, zone.choke);
    zone
}

fn recorded(mut zone: Zone, numbers: &BTreeMap<u16, f64>) -> Zone {
    for (id, before) in recording_values(zone) {
        let Some(&now) = numbers.get(&id).filter(|&&now| now != before) else {
            continue;
        };
        match id {
            GAIN => zone.gain_db = now,
            PAN => zone.pan = now / 100.,
            FINE => zone.cents = now,
            _ => zone.reverse = now != 0.,
        }
    }
    zone
}

fn turn_mapping(numbers: &BTreeMap<u16, f64>, shown: &Shown) -> Turned {
    let Some((first, open)) =
        mapping::selected(shown.data, shown.open).zip(sample(shown.data, shown.open))
    else {
        return NEUTRAL;
    };
    let zone = recorded(open.zone, numbers);
    if zone.reverse != open.zone.reverse {
        return Turned::Once(PanelEvent::Zone(open.id, zone));
    }
    if zone != open.zone {
        return Turned::Zone(open.id, zone);
    }
    let zone = mapped(first, numbers);
    if zone != first.zone {
        return Turned::Zone(first.id, zone);
    }
    // A hand can return to where it began before it lets go.
    Turned::Once(PanelEvent::DropZones)
}

fn turn(numbers: &BTreeMap<u16, f64>, shown: &Shown) -> Turned {
    if shown.open.page == MAPPING {
        return turn_mapping(numbers, shown);
    }
    let Some(view) = sample(shown.data, shown.open) else {
        return Turned::Knobs(Vec::new());
    };
    let before = values(shown, view);
    let set = cuts::set_of(shown, view);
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
    if is_new(CROSSFADE) {
        let crossfade = (numbers[&CROSSFADE] * FRAMES / 1000.).round() as u64;
        let crossfade = crossfade.min(longest_fade(view));
        let faded = Zone {
            crossfade,
            ..view.zone
        };
        return Turned::Zone(zone, faded);
    }
    if let Some(turned) = cuts::turn(numbers, &before, shown, view, &set) {
        return turned;
    }
    if set.len() > 1 {
        return trimmed(numbers, shown, view, &set);
    }
    placed(view, moved(view, &set, numbers))
}

/// A hand can hold a number and leave it where it is, and the song has no step for that.
fn placed(view: &ZoneView, zone: Zone) -> Turned {
    if zone == view.zone {
        return Turned::Once(PanelEvent::DropZones);
    }
    Turned::Zone(view.id, zone)
}

/// Start belongs to the first slice and End to the last one. Together they move all of them.
fn trimmed(numbers: &BTreeMap<u16, f64>, shown: &Shown, view: &ZoneView, set: &[Piece]) -> Turned {
    let before = places_of(&view.zone, set);
    let ways = [0, 1].map(|n| way(numbers, &before, n));
    let (at, end) = match ways {
        [0, 0] => return Turned::Once(PanelEvent::DropZones),
        [one, other] if one == other => {
            let room = view.frames().saturating_sub(before[1]);
            let shift = SliceEdit::Shift(one.clamp(-(before[0] as i64), room as i64));
            return Turned::Slices {
                id: view.id,
                held: shift.clone(),
                then: shift,
            };
        }
        [0, _] => (set.len() - 1, 1),
        _ => (0, 0),
    };
    let id = set[at].0;
    let piece = shown.data.zones.iter().find(|view| view.id == id);
    piece.map_or(NEUTRAL, |piece| {
        placed(piece, Trim::moved(piece, end, false, ways[end]))
    })
}

/// How many frames a hand has moved one of `PLACES`.
fn way(numbers: &BTreeMap<u16, f64>, before: &[u64; 4], n: usize) -> i64 {
    (numbers[&PLACES[n]] * FRAMES).round() as i64 - before[n] as i64
}

/// The sample with its ends and its loop where the numbers say, as far as they go together.
fn moved(view: &ZoneView, set: &[Piece], numbers: &BTreeMap<u16, f64>) -> Zone {
    let before = places_of(&view.zone, set);
    let way = |n| way(numbers, &before, n);
    let mut view = view.clone();
    for (first, second) in [(0, 1), (2, 3)] {
        let (one, other) = (way(first), way(second));
        if (one, other) == (0, 0) {
            continue;
        }
        if one == other {
            view.zone = Trim::moved(&view, first, true, one);
        } else {
            view.zone = Trim::moved(&view, first, false, one);
            view.zone = Trim::moved(&view, second, false, other);
        }
    }
    view.zone
}

/// The sample that is open and the slices of its file, as the hand has them now. One hears them
/// like this already, if they are still the same ones.
pub(super) struct InHand {
    pub view: ZoneView,
    recording: Option<ZoneView>,
    pub slices: Option<Slices>,
}

impl InHand {
    pub fn of(shown: &Shown) -> Option<Self> {
        let open = sample(shown.data, shown.open)?;
        if shown.open.page == MAPPING {
            let mut view = mapping::selected(shown.data, shown.open)?.clone();
            view.zone = mapped(&view, shown.values);
            let recording = if view.id == open.id {
                view.zone = recorded(view.zone, shown.values);
                None
            } else {
                let mut open = open.clone();
                open.zone = recorded(open.zone, shown.values);
                Some(open)
            };
            return Some(Self {
                view,
                recording,
                slices: None,
            });
        }
        let mut view = open.clone();
        let turned = turn(shown.values, shown);
        let slices = Slices::in_hand(shown, &view, &turned);
        match (&slices, turned) {
            (Some(slices), _) => view.zone = slices.all[slices.chosen].1,
            (None, Turned::Zone(_, zone)) => view.zone = zone,
            _ => {}
        }
        Some(Self {
            view,
            recording: None,
            slices,
        })
    }

    pub fn recording(&self) -> &ZoneView {
        self.recording.as_ref().unwrap_or(&self.view)
    }

    /// What one hears of the file, with all of its slices.
    pub fn ends(&self) -> (u64, u64) {
        let zone = &self.view.zone;
        (self.slices.as_ref()).map_or((zone.start, zone.end), Slices::ends)
    }
}

/// A hand can pull a number further than there is room for. Then it says what one hears.
pub(super) fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let Some(now) = InHand::of(shown) else {
        return BTreeMap::new();
    };
    if shown.open.page == MAPPING {
        let key = |id: u16, value: f64| {
            let whole_name = match id {
                KEYS_LOW => Some(t!("Key Low")),
                KEYS_HIGH => Some(t!("Key High")),
                VELOCITY_LOW => Some(t!("Velocity Low")),
                VELOCITY_HIGH => Some(t!("Velocity High")),
                _ => None,
            };
            // In its row "Keys" or "Velocity".
            let name = match id {
                KEYS_LOW | VELOCITY_LOW => Some(t!("Low")),
                KEYS_HIGH | VELOCITY_HIGH => Some(t!("High")),
                _ => None,
            };
            let says = if id <= KEYS_HIGH {
                parts::notes::key_name(value as u8)
            } else if id == CHOKE && value == 0. {
                t!("Off").into()
            } else {
                value.to_string()
            };
            (
                id,
                Note {
                    says: Some(says),
                    name,
                    whole_name,
                    whole: true,
                    typed: if id == CHOKE {
                        Some(Rc::new(|text| {
                            text.trim().eq_ignore_ascii_case(t!("Off")).then_some(0.)
                        }))
                    } else {
                        None
                    },
                    ..Note::default()
                },
            )
        };
        return mapping_values(now.view.zone)
            .map(|(id, value)| key(id, value))
            .collect();
    }
    let (view, ends) = (&now.view, now.ends());
    let pulled = shown.values.get(&CROSSFADE).copied().unwrap_or_default();
    let heard = milliseconds(view.zone.crossfade);
    let fade = Note {
        says: (pulled > heard || heard > MOST_FADE).then(|| ms(heard)),
        ..Note::default()
    };
    let part = shown.own::<live::Sounding>().zoom.of(view);
    let point = (part.span / WIDTH).max(1.);
    let step = OwnStep {
        plain: point.round() / FRAMES,
        fine: 1. / FRAMES,
    };
    // As far as it goes: the whole file, and a loop of all that one hears.
    let usual = [0, view.frames(), view.zone.start, view.zone.end];
    let (from, to) = (view.zone.sustain).unwrap_or((view.zone.start, view.zone.end));
    let place = |(frame, usual): (u64, u64)| Note {
        says: Some(seconds(frame, part)),
        typed: Some(Rc::new(move |text| read_place(text, part))),
        step: Some(step),
        usual: Some(usual as f64 / FRAMES),
        ..Note::default()
    };
    let places = [ends.0, ends.1, from, to].into_iter().zip(usual).map(place);
    let places = PLACES.into_iter().zip(places);
    let mut all: BTreeMap<_, _> = places.chain([(CROSSFADE, fade)]).collect();
    if let Some(slices) = &now.slices {
        let border = place((view.zone.start, view.zone.start));
        for (id, note) in cuts::notes(shown, view, slices) {
            let note = match id {
                BORDER if slices.goes => Note {
                    says: Some(t!("Remove").into()),
                    ..note
                },
                BORDER => Note {
                    says: border.says.clone(),
                    typed: border.typed.clone(),
                    step: border.step,
                    usual: border.usual,
                    ..note
                },
                _ => note,
            };
            all.insert(id, note);
        }
        for p in cuts::NUMBERS {
            if matches!(
                p.kind,
                Kind::Range {
                    unit: Unit::Count | Unit::Key,
                    ..
                }
            ) {
                all.entry(p.id).or_default().whole = true;
            }
        }
    }
    all
}

/// Very close to the wave one frame has to change what one reads, and the axis has milliseconds.
pub(super) fn seconds(frame: u64, part: View) -> String {
    let seconds = frame as f64 / FRAMES;
    if wave::is_close(part) {
        let length = format!("{:.2}", seconds * 1000.);
        return t!("{length} ms", length);
    }
    t!("{length} s", length = format!("{seconds:.3}"))
}

/// "1.35 s", "1350 ms", or a number alone, which means what one reads there.
pub(super) fn read_place(text: &str, part: View) -> Option<f64> {
    let text = text.trim();
    let number = text.trim_end_matches(|it: char| it.is_alphabetic());
    let unit = text[number.len()..].trim();
    let number = number.trim().replace(',', ".").parse::<f64>().ok()?;
    let seconds = match unit {
        "ms" | "毫秒" => number / 1000.,
        "" if wave::is_close(part) => number / 1000.,
        "" | "s" | "秒" => number,
        _ => return None,
    };
    (seconds.is_finite() && seconds >= 0.).then_some(seconds)
}

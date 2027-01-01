//! What people and agents do to a Wave Synth in one step: assign a modulation, draw an LFO, move
//! an effect inside it. Each is one edit, so that Cmd-Z takes it back.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};

use moss_effects::Parameter;
pub use moss_instruments::wave::{Part, SOURCES, TARGETS, pair, unpair};
// What the window draws comes from the code that sounds.
pub use moss_instruments::wave::{
    CATEGORIES, Passing, Points, Response, Stage, View, Wave, cycle, envelope_level, filtered,
    is_prepared, level_gain, lfo_value, noise, prepare, table_sketch, unison,
};
use moss_project_model::{Automated, Device, EditError, Editor, Project, Slot, SlotId};

use crate::Instrument;
use crate::effects::instrument_of;

/// How far a source moves a target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modulation {
    /// The places in [`SOURCES`] and [`TARGETS`].
    pub source: usize,
    pub target: usize,
    /// From −100 to 100 percent of the travel.
    pub amount: f64,
    /// Around the knob instead of away from it.
    pub both: bool,
    /// Another source, which turns the amount up. One behind the end of [`SOURCES`] is one that
    /// only a newer Moss has. Then the synth is silent, and here it has no name.
    pub via: Option<usize>,
}

/// A point of a drawn LFO.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoPoint {
    /// From 0 to 15. `None` for a new one.
    pub number: Option<usize>,
    /// Of the cycle, in percent.
    pub time: f64,
    pub level: f64,
    /// Of the line to the next point, from −100 to 100.
    pub curve: f64,
}

/// How many LFOs there are.
pub const LFOS: usize = 4;
/// How many points a drawn one can have.
pub const LFO_POINTS: usize = 16;

pub fn is_wave_synth(device: &Device) -> bool {
    instrument_of(device) == Some(Instrument::WaveSynth)
}

pub(crate) fn synth(project: &Project, slot: SlotId) -> Result<&Slot, EditError> {
    let slot = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    match is_wave_synth(&slot.device) {
        true => Ok(slot),
        false => Err(EditError::WrongKind("choose a Wave Synth")),
    }
}

fn parameter(id: u16) -> Option<&'static Parameter> {
    Instrument::WaveSynth.parameter(id)
}

/// The value of a knob in the project. A curve can move it away from there.
fn stands(slot: &Slot, id: u16) -> f64 {
    let first = || parameter(id).map_or(0.0, |knob| knob.default);
    slot.knobs.get(&id).copied().unwrap_or_else(first)
}

/// What a song holds for this value of a knob. One of a Wave Synth that is back where it was at
/// first goes from the song, but not an amount: at 0 the modulation is still assigned.
pub fn stored(device: &Device, id: u16, value: f64) -> Option<f64> {
    let is_first = is_wave_synth(device)
        && unpair(id).is_none()
        && parameter(id).is_some_and(|knob| knob.default == value);
    (!is_first).then_some(value)
}

/// The same for several, each inside the range of its knob.
fn settings(slot: &Slot, knobs: &[(u16, f64)]) -> Result<Vec<(u16, Option<f64>)>, EditError> {
    let setting = |&(id, value): &(u16, f64)| {
        let knob = parameter(id).filter(|_| value.is_finite());
        let knob = knob.ok_or(EditError::OutOfRange("choose a value for each knob"))?;
        Ok((id, stored(&slot.device, id, knob.clamp(value))))
    };
    knobs.iter().map(setting).collect()
}

// ---- modulations ------------------------------------------------------------------------------

/// All that are assigned, in the order of their sources. One with an amount of 0 stays in the
/// list until somebody takes it off.
pub fn modulations(project: &Project, slot: SlotId) -> Vec<Modulation> {
    project
        .slot(slot)
        .map_or_else(Vec::new, |slot| modulations_of(project, slot))
}

/// The assignments of a slot as heard, with the automation curves of the song.
pub fn modulations_of(project: &Project, slot: &Slot) -> Vec<Modulation> {
    if !is_wave_synth(&slot.device) {
        return Vec::new();
    }
    let curves = project.automated_knobs(slot.id).filter_map(|of| match of {
        Automated::Knob(_, id) => Some(id),
        _ => None,
    });
    let ids: BTreeSet<_> = slot.knobs.keys().copied().chain(curves).collect();
    let pairs = ids.into_iter().filter_map(|id| match unpair(id)? {
        (source, target, Part::Amount) => Some((source, target)),
        _ => None,
    });
    let modulation = |(source, target)| {
        let value = |part| stands(slot, pair(source, target, part));
        Modulation {
            source,
            target,
            amount: value(Part::Amount),
            both: value(Part::BothWays) >= 0.5,
            via: (value(Part::Via) as usize).checked_sub(1),
        }
    };
    pairs.map(modulation).collect()
}

/// Assigns a source to a target, or gives the pair other values. `both` is `None` for what is
/// usual: around the knob for sources that swing or have a middle. A `via` that only a newer Moss
/// has can stay on its pair, but nobody can choose it here.
pub fn assign(
    editor: &mut Editor,
    slot: SlotId,
    to: (usize, usize),
    amount: f64,
    both: Option<bool>,
    via: Option<usize>,
) -> Result<(), EditError> {
    if via.is_some_and(|via| via >= SOURCES.len()) {
        let all = modulations(editor.project(), slot);
        let mut same = all.iter().filter(|m| (m.source, m.target) == to);
        if same.all(|m| m.via != via) {
            return Err(NO_PAIR);
        }
    }
    put(editor, slot, to, amount, both, via)
}

fn put(
    editor: &mut Editor,
    slot: SlotId,
    (source, target): (usize, usize),
    amount: f64,
    both: Option<bool>,
    via: Option<usize>,
) -> Result<(), EditError> {
    let name = pair_name(synth(editor.project(), slot)?, source, target)?;
    let value = |part, value: Option<f64>| {
        let id = pair(source, target, part);
        let knob = parameter(id).expect("there is this pair");
        (id, Some(knob.clamp(value.unwrap_or(knob.default))))
    };
    // All three, also those that are usual: the pair may be there with others.
    let knobs = [
        value(Part::Amount, Some(amount)),
        value(Part::BothWays, both.map(f64::from)),
        value(Part::Via, Some(via.map_or(0.0, |via| via as f64 + 1.0))),
    ];
    let label = format!("Assign {name}");
    editor.group(&label, |editor| editor.turn_knobs(slot, &knobs))
}

/// Takes a source off a target, with the curves of the pair.
pub fn unassign(
    editor: &mut Editor,
    slot: SlotId,
    (source, target): (usize, usize),
) -> Result<(), EditError> {
    let name = pair_name(synth(editor.project(), slot)?, source, target)?;
    let label = format!("Remove {name}");
    let ids = Part::ALL.map(|part| pair(source, target, part));
    let mut curves = ids.map(|id| Automated::Knob(slot, id)).to_vec();
    curves.retain(|of| editor.project().curve(*of).is_some());
    editor.group(&label, |editor| {
        editor.turn_knobs(slot, &ids.map(|id| (id, None)))?;
        editor.delete_automation(&curves)
    })
}

/// Gives a modulation another source or another target. The amount and what turns it up go along,
/// and with another source the directions that are usual for it. Its curves go.
pub fn reassign(
    editor: &mut Editor,
    slot: SlotId,
    old: (usize, usize),
    new: (usize, usize),
) -> Result<(), EditError> {
    let all = modulations(editor.project(), slot);
    let of = |pair| all.iter().find(|m| (m.source, m.target) == pair);
    let name = pair_name(synth(editor.project(), slot)?, new.0, new.1)?;
    let moved = *of(old).ok_or(NO_PAIR)?;
    if of(new).is_some() {
        return Err(EditError::Impossible("this source already moves this knob"));
    }
    let both = (old.0 == new.0).then_some(moved.both);
    editor.group(&format!("Assign {name}"), |editor| {
        unassign(editor, slot, old)?;
        put(editor, slot, new, moved.amount, both, moved.via)
    })
}

/// Whether a source usually moves a knob around where it is, and not away from it.
pub fn is_centred(source: usize) -> bool {
    parameter(pair(source, 0, Part::BothWays)).is_some_and(|knob| knob.default != 0.0)
}

const NO_PAIR: EditError = EditError::OutOfRange("choose a source and a target of the Wave Synth");

fn pair_name(slot: &Slot, source: usize, target: usize) -> Result<String, EditError> {
    let is_there = source < SOURCES.len() && target < TARGETS.len();
    let knob = is_there.then(|| parameter(pair(source, target, Part::Amount)));
    Ok(name_of(slot, knob.flatten().ok_or(NO_PAIR)?))
}

/// What a knob is called on its slot, with its group, such as "Filter Cutoff" or "LFO 1 to
/// Filter Cutoff".
pub fn name_of(slot: &Slot, knob: &Parameter) -> String {
    let name = match unpair(knob.id) {
        Some((source, ..)) => {
            let own = SOURCES[source];
            knob.name.replacen(own, called(slot, own), 1)
        }
        None => called(slot, knob.name).to_owned(),
    };
    match knob.group {
        "" => name,
        group => format!("{group} {name}"),
    }
}

/// The name that somebody gave a macro, for the knob and for the source. All others keep theirs.
pub fn called<'a>(slot: &'a Slot, name: &'a str) -> &'a str {
    let number = name.strip_prefix("Macro ").and_then(|it| it.parse().ok());
    let place = number.and_then(|number: usize| number.checked_sub(1));
    let given = place.and_then(|place| slot.macro_names.get(place));
    given
        .filter(|it| !it.is_empty())
        .map_or(name, String::as_str)
}

// ---- LFOs -------------------------------------------------------------------------------------

/// The first knob of an LFO, which is its shape.
fn lfo_id(lfo: usize) -> u16 {
    4400 + 100 * lfo as u16
}

pub fn lfo_shape(lfo: usize) -> &'static Parameter {
    parameter(lfo_id(lfo)).expect("each LFO has a shape")
}

/// The place of Drawn among the shapes.
fn drawn(lfo: usize) -> f64 {
    let mut shapes = lfo_shape(lfo).items().unwrap_or_default().iter();
    let place = shapes.position(|it| *it == "Drawn");
    place.expect("a shape can be drawn") as f64
}

/// Whether the song has a drawing there, and no shape from the menu.
pub fn is_drawn(project: &Project, slot: SlotId, lfo: usize) -> bool {
    synth(project, slot).is_ok_and(|slot| stands(slot, lfo_id(lfo)) == drawn(lfo))
}

/// Whether this belongs to a point that is off. A Wave Synth has 64, and most of them are.
pub fn is_off_point(device: &Device, knobs: &BTreeMap<u16, f64>, id: u16) -> bool {
    let mut points = (0..LFOS).flat_map(|lfo| (0..LFO_POINTS).map(move |n| point_ids(lfo, n)));
    let point = points.find(|ids| ids.contains(&id));
    let is_on = |[on, ..]: [u16; 4]| knobs.get(&on).is_some_and(|value| *value >= 0.5);
    is_wave_synth(device) && point.is_some_and(|ids| !is_on(ids))
}

/// Whether it is on, its time, its level and its curve.
fn point_ids(lfo: usize, number: usize) -> [u16; 4] {
    let first = lfo_id(lfo) + 10 + 4 * number as u16;
    [first, first + 1, first + 2, first + 3]
}

/// The points of a drawn LFO that are on, from left to right. LFO 1 is 0.
pub fn lfo_points(project: &Project, slot: SlotId, lfo: usize) -> Vec<LfoPoint> {
    let Ok(slot) = synth(project, slot) else {
        return Vec::new();
    };
    let point = |number| {
        let [on, time, level, curve] = point_ids(lfo, number).map(|id| stands(slot, id));
        (on >= 0.5).then_some(LfoPoint {
            number: Some(number),
            time,
            level,
            curve,
        })
    };
    let mut points: Vec<_> = (0..LFO_POINTS).filter_map(point).collect();
    points.sort_by(|a, b| a.time.total_cmp(&b.time));
    points
}

/// Gives an LFO these points, and the shape Drawn. Points that are not among them go.
pub fn draw_lfo(
    editor: &mut Editor,
    slot: SlotId,
    lfo: usize,
    points: &[LfoPoint],
) -> Result<(), EditError> {
    let old = synth(editor.project(), slot)?;
    if lfo >= LFOS {
        return Err(EditError::OutOfRange("choose LFO 1 to 4"));
    }
    let numbers: Vec<_> = points.iter().filter_map(|point| point.number).collect();
    let kept: BTreeSet<_> = numbers.iter().copied().collect();
    let is_known = kept.len() == numbers.len() && kept.iter().all(|it| *it < LFO_POINTS);
    if points.is_empty() || points.len() > LFO_POINTS || !is_known {
        return Err(EditError::OutOfRange("draw an LFO with 1 to 16 points"));
    }
    // Two people who add a point at the same time rarely take the same number. Those that were
    // free before go first.
    let mut free: Vec<_> = (0..LFO_POINTS).filter(|it| !kept.contains(it)).collect();
    let random = RandomState::new();
    free.sort_by_key(|&number| {
        let was_on = stands(old, point_ids(lfo, number)[0]) >= 0.5;
        (was_on, random.hash_one(number))
    });
    let mut free = free.into_iter();

    let mut knobs = vec![(lfo_id(lfo), drawn(lfo))];
    for point in points {
        let number = point.number.or_else(|| free.next());
        let ids = point_ids(lfo, number.expect("there are 16 for at most 16"));
        let values = [1.0, point.time, point.level, point.curve];
        knobs.extend(ids.into_iter().zip(values));
    }
    let mut knobs = settings(old, &knobs)?;
    for number in free {
        knobs.extend(point_ids(lfo, number).map(|id| (id, None)));
    }
    let label = format!("Draw LFO {}", lfo + 1);
    editor.group(&label, |editor| editor.turn_knobs(slot, &knobs))
}

// ---- effects inside ---------------------------------------------------------------------------

/// The knobs that say where an effect is.
fn place_knobs() -> impl Iterator<Item = &'static Parameter> {
    let knobs = Instrument::WaveSynth.parameters().iter();
    knobs.filter(|knob| knob.name == "Place")
}

/// Whether this group of knobs belongs to an effect.
pub fn is_effect_inside(group: &str) -> bool {
    place_knobs().any(|knob| knob.group == group)
}

/// Where the effects are, as they follow each other.
fn places(slot: &Slot) -> Vec<(f64, u16)> {
    let mut places: Vec<_> = place_knobs()
        .map(|knob| (stands(slot, knob.id), knob.id))
        .collect();
    places.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    places
}

fn effect_of_place(id: u16) -> &'static str {
    parameter(id).map_or("", |knob| knob.group)
}

/// The effects inside, in their order, such as "Reverb". Also those that are off.
pub fn effects_inside(project: &Project, slot: SlotId) -> Vec<&'static str> {
    let places = synth(project, slot).map(places).unwrap_or_default();
    let effects = places.into_iter().map(|(_, id)| effect_of_place(id));
    effects.collect()
}

/// Puts an effect at this place among all, counted from 0. The others keep their numbers as long
/// as there is room between them.
pub fn move_inside(
    editor: &mut Editor,
    slot: SlotId,
    effect: &str,
    position: usize,
) -> Result<(), EditError> {
    let synth = synth(editor.project(), slot)?;
    let mut places = places(synth);
    let from = places.iter().position(|it| effect_of_place(it.1) == effect);
    let from = from.ok_or(EditError::OutOfRange("choose an effect of the Wave Synth"))?;
    if position >= places.len() {
        return Err(EditError::OutOfRange("choose a place among the effects"));
    }
    if position == from {
        return Ok(());
    }
    let (_, id) = places.remove(from);
    let before = position.checked_sub(1).map_or(0.0, |i| places[i].0);
    let after = places.get(position).map_or(100.0, |it| it.0);
    let middle = (before + after) / 2.0;
    places.insert(position, (middle, id));
    let knobs = if after - before > ROOM {
        settings(synth, &[(id, middle)])?
    } else {
        let numbers = (1..).map(|n| 10.0 * f64::from(n));
        let all: Vec<_> = places.iter().map(|it| it.1).zip(numbers).collect();
        settings(synth, &all)?
    };
    editor.group(&format!("Move {effect}"), |editor| {
        editor.turn_knobs(slot, &knobs)
    })
}

/// Two places that are closer have none between them.
const ROOM: f64 = 0.001;

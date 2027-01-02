//! Who works on the project, and in which alternative.

use moss_project_model::{Alternative, TrackId};
use moss_project_session::{Hand, PersonState, Session, built_in_parameter};
use serde_json::{Value, json};

use super::{page, person};
use crate::actions::effects::title;
use crate::short_ids::{ShortIds, Thing};

pub(super) fn read(s: &Session, names: &mut ShortIds, skip: usize) -> Value {
    let (people, all) = (s.people(), s.alternatives());
    let differences = s.playback_differences();
    let rows = people.iter().map(|state| {
        let mut row = row(s, names, &all, state);
        if let Some((older, devices)) = &differences
            && older.contains(&state.id)
        {
            row["different_sounds"] = json!(devices);
        }
        row
    });
    page(skip, rows)
}

/// What there is nothing to tell of is left out.
fn row(s: &Session, names: &mut ShortIds, all: &[Alternative], state: &PersonState) -> Value {
    let mut row = json!({"name": person(s, state.id), "online": state.is_online});
    for (key, is_so) in [
        ("me", state.is_me),
        ("only_main", state.knows_only_main),
        ("playing", state.is_playing),
        ("together", state.is_following),
    ] {
        if is_so {
            row[key] = json!(true);
        }
    }
    // A new one can arrive a moment after its people.
    if let Some(at) = all.iter().find(|it| Some(it.id) == state.alternative) {
        row["alternative"] = json!(at.name);
    }
    // In another alternative, the track with this id can be another one.
    if state.alternative != Some(s.editor().alternative()) {
        return row;
    }
    let mut id = |track: Option<TrackId>| {
        let track = track.filter(|it| s.project().track(*it).is_some())?;
        Some(names.of(Thing::Track(track)))
    };
    if let Some(selected) = id(state.selected_track) {
        row["selected"] = json!(selected);
    }
    let recording = [state.recording, state.also_recording].map(&mut id);
    let recording: Vec<_> = recording.into_iter().flatten().collect();
    if !recording.is_empty() {
        row["recording"] = json!(recording);
    }
    if let Some(turning) = state.hand.and_then(|hand| turning(s, names, hand)) {
        row["turning"] = turning;
    }
    row
}

/// The device whose knobs somebody holds, and which, also the amount of a modulation. The knobs of
/// a plug-in have no name here.
fn turning(s: &Session, names: &mut ShortIds, hand: Hand) -> Option<Value> {
    let slot = s.project().slot(hand.device)?;
    let numbers = hand.numbers.into_iter().flatten();
    let known = numbers.filter_map(|id| built_in_parameter(slot, id.try_into().ok()?));
    let knobs: Vec<_> = known.map(title).collect();
    let id = names.of(Thing::Slot(slot.id));
    (!knobs.is_empty()).then(|| json!({"slot": id, "name": slot.device.name(), "knobs": knobs}))
}

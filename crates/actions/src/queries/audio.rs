//! The files of the project, including unused recordings and samples.

use std::collections::BTreeSet;

use moss_project_model::AudioFile;
use moss_project_session::{FileState, Session};
use serde_json::{Value, json};

use super::{ShortIds, Thing, page, person, recording_id, seconds};

pub(super) fn files(s: &Session, names: &mut ShortIds, skip: usize, unused: bool) -> Value {
    let mut files = s.editor().audio_files();
    if unused {
        files.retain(|f| !f.is_used());
    }
    page(skip, files.iter().map(|f| row(s, names, f)))
}

fn row(s: &Session, names: &mut ShortIds, f: &AudioFile) -> Value {
    let p = s.project();
    let mut tracks = BTreeSet::new();
    let mut regions = Vec::new();
    for &id in &f.regions {
        regions.push(names.of(Thing::Region(id)));
        if let Some(c) = p.clip(id) {
            tracks.insert(names.of(Thing::Track(c.track)));
        }
    }
    let mut zones = Vec::new();
    for &id in &f.zones {
        zones.push(names.of(Thing::Zone(id)));
        if let Some((slot, _)) = p.zone(id)
            && let Some(slot) = p.slot(slot)
        {
            tracks.insert(names.of(Thing::Track(slot.track)));
        }
    }
    let state = s.file_state(f.file);
    let name = match state {
        FileState::OnDisk => "ready",
        FileState::Missing if s.is_with_others(f.file) => "with others",
        _ => state.state_name(),
    };
    let frames = s.file_frames(f.file);
    let mut row = json!({
        "recording":recording_id(f.file), "name":f.name,
        "person":person(s, f.author), "unix_ms":f.made.unix_ms(),
        "seconds":frames.map(|n| seconds(n, n)), "uses":f.uses(),
        "regions":regions, "zones":zones, "tracks":tracks, "state":name
    });
    if !f.alternatives.is_empty() {
        let mut others = s.editor().alternatives();
        others.retain(|other| f.alternatives.contains(&other.id));
        let others: Vec<_> = others.into_iter().map(|other| other.name).collect();
        row["used_in"] = json!(others);
    }
    if let Some(percent) = state.percent() {
        row["percent"] = json!(percent);
    }
    if let Some(overview) = s.file_overview(f.file) {
        let facts = &overview.facts;
        row["format"] = json!(facts.kind);
        row["sample_rate"] = json!(facts.sample_rate);
        row["bits"] = json!(facts.bits);
        row["channels"] = json!(facts.channels);
        row["bytes"] = json!(facts.bytes);
    }
    row
}

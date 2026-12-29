//! The plug-ins of this Mac, with the stars and the groups that the person gave them.

use std::collections::BTreeSet;

use moss_effects::Effect;
use moss_project_model::{Device, MidiEffect};
use moss_project_session::{
    Instrument, PluginFavorites, PluginGroup, Session, SessionError, catalog_key,
};
use serde_json::{Value, json};

use super::{Query, page};
use crate::Problem;
use crate::actions::effects::built_in;

/// A device without a key has no star and is in no group.
fn key(device: &Device) -> String {
    catalog_key(device).unwrap_or_default()
}

pub(super) fn read(s: &Session, q: &Query) -> Result<Value, Problem> {
    let favorites = s.plugin_favorites().current();
    let problem = s.plugin_favorites().problem();
    let group = match &q.group {
        Some(name) => {
            let group = favorites.group(name);
            let why = |error: SessionError| problem.clone().unwrap_or_else(|| error.to_string());
            Some(group.map_err(|error| Problem::new(why(error)))?)
        }
        None => None,
    };
    let fits = |key: &str| {
        (!q.starred || favorites.is_starred(key)) && group.is_none_or(|group| group.contains(key))
    };
    let installed = s.installed_plugins();
    let mut list = page(
        q.skip,
        installed.iter().filter_map(|device| {
            let v = device.plugin()?;
            let key = key(device);
            if !fits(&key) {
                return None;
            }
            let format = v.format.name();
            let mut row = json!({
                "name":v.name, "vendor":v.vendor, "format":format,
                "instrument":v.is_instrument, "version":v.version
            });
            if favorites.is_starred(&key) {
                row["starred"] = json!(true);
            }
            let groups = favorites.groups().iter().filter(|g| g.contains(&key));
            let groups: Vec<_> = groups.map(PluginGroup::name).collect();
            if !groups.is_empty() {
                row["groups"] = json!(groups);
            }
            Some(row)
        }),
    );
    let [instruments, effects, midi_effects] = built_ins().map(|names| with_keys(names, fits));
    list["built_in"] =
        json!({"instruments":instruments,"effects":effects,"midi_effects":midi_effects});
    let starred = built_ins().map(|names| with_keys(names, |key| favorites.is_starred(key)));
    let starred = starred.concat();
    if !starred.is_empty() {
        list["built_in"]["starred"] = json!(starred);
    }
    let groups = rows(&favorites, &installed);
    if !groups.is_empty() {
        list["groups"] = json!(groups);
    }
    if let Some(problem) = problem {
        list["favorites_problem"] = json!(problem);
    }
    Ok(list)
}

/// The groups that somebody has made of plug-ins on this Mac, in their order.
pub fn plugin_groups(s: &Session) -> Vec<Value> {
    rows(&s.plugin_favorites().current(), &s.installed_plugins())
}

fn rows(favorites: &PluginFavorites, installed: &[Device]) -> Vec<Value> {
    let installed: BTreeSet<_> = installed.iter().map(key).collect();
    let groups = favorites.groups().iter().map(|group| {
        let built_in = built_ins().map(|names| with_keys(names, |key| group.contains(key)));
        let built_in = built_in.concat();
        let here = group
            .plugins()
            .filter(|key| installed.contains(*key))
            .count();
        // Not installed, switched off, or not scanned yet.
        let unavailable = group.plugins().len() - built_in.len() - here;
        let mut row = json!({"name":group.name(),"built_in":built_in,"installed":here});
        if unavailable > 0 {
            row["unavailable"] = json!(unavailable);
        }
        row
    });
    groups.collect()
}

/// The names of the instruments, the audio effects and the MIDI effects.
fn built_ins() -> [Vec<&'static str>; 3] {
    [
        Instrument::known().iter().map(|i| i.name()).collect(),
        Effect::ALL.iter().map(|e| e.name()).collect(),
        MidiEffect::ALL.iter().map(|e| e.name()).collect(),
    ]
}

fn with_keys(mut names: Vec<&'static str>, fits: impl Fn(&str) -> bool) -> Vec<&'static str> {
    names.retain(|name| built_in(name).is_some_and(|device| fits(&key(&device))));
    names
}

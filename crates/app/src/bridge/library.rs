//! One catalogue per app. The Settings tab already drives the scanner.

use std::rc::Rc;

use gpui::{App, Entity, Subscription, prelude::*};
use moss_host::{PluginInfo, PluginLibrary};
use moss_model::Plugin;
use moss_session::{SessionError, SystemPlugins};

use crate::plugin_menu::{PluginCatalog, PluginChoice};
use crate::plugins_tab;

pub struct Library {
    pub catalog: Entity<Rc<PluginCatalog>>,
    _scan: Option<Subscription>,
}

impl Library {
    /// After plugins_tab::install, before opening the first project.
    pub fn new(system: Rc<SystemPlugins>, cx: &mut App) -> Self {
        let source = plugins_tab::library(cx);
        let catalog = cx.new(|cx| {
            source
                .as_ref()
                .map_or_else(Rc::default, |lib| catalog_of(lib.read(cx), &system))
        });
        let target = catalog.clone();
        let scan = source.map(|lib| {
            cx.observe(&lib, move |lib, cx| {
                let next = catalog_of(lib.read(cx), &system);
                target.update(cx, |current, cx| {
                    if *current != next {
                        *current = next;
                        cx.notify();
                    }
                });
            })
        });
        Self {
            catalog,
            _scan: scan,
        }
    }
}

fn key(info: &PluginInfo) -> String {
    format!("{:032x}", u128::from_be_bytes(info.class_id))
}

fn choice(info: &PluginInfo) -> PluginChoice {
    let category = info
        .categories
        .split('|')
        .map(str::trim)
        .find(|c| {
            !matches!(
                *c,
                "" | "Fx" | "Instrument" | "Mono" | "Stereo" | "Surround"
            )
        })
        .unwrap_or("Other");
    PluginChoice {
        key: key(info),
        name: info.name.clone(),
        vendor: info.vendor.clone(),
        category: category.to_owned(),
        instrument: info.is_instrument(),
    }
}

fn catalog_of(source: &PluginLibrary, system: &SystemPlugins) -> Rc<PluginCatalog> {
    let plugins = source.plugins();
    let progress = source.progress();
    let catalog = PluginCatalog {
        choices: plugins.iter().map(choice).collect(),
        recent: source.recent().iter().map(key).collect(),
        scanning: (!progress.paused && progress.done < progress.total)
            .then_some((progress.done, progress.total)),
    };
    system.add(plugins);
    Rc::new(catalog)
}

/// A menu can stay open while someone switches off a bundle. Resolve the
/// class again, and only count a choice that the project accepted.
pub(super) fn choose(
    choice: &PluginChoice,
    cx: &mut App,
    insert: impl FnOnce(Plugin) -> Result<(), SessionError>,
) -> Result<(), String> {
    let unavailable =
        || "This plug-in is unavailable. Check Plug-ins in Settings and try again.".to_owned();
    let library = plugins_tab::library(cx).ok_or_else(unavailable)?;
    let id = u128::from_str_radix(&choice.key, 16)
        .map_err(|_| unavailable())?
        .to_be_bytes();
    let info = library
        .read(cx)
        .find(id)
        .filter(|p| p.is_instrument() == choice.instrument)
        .ok_or_else(unavailable)?;
    insert(SystemPlugins::describe(info)).map_err(|e| e.to_string())?;
    library.update(cx, |lib, cx| {
        let result = lib.used(id);
        cx.notify();
        result.map_err(|e| {
            format!("The plug-in was inserted. Check permissions for the recent plug-ins list. {e}")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_and_categories_distinguish_same_named_instruments_and_effects() {
        let mut info = PluginInfo {
            class_id: [17; 16],
            name: "Space".into(),
            categories: "Fx|Stereo|Reverb".into(),
            vendor: "Cloud".into(),
            path: "Space.vst3".into(),
            version: "1".into(),
        };
        let effect = choice(&info);
        info.class_id[0] = 0;
        info.categories = "Instrument|Synth".into();
        let instrument = choice(&info);
        assert_ne!(instrument.key, effect.key);
        assert_eq!(instrument.category, "Synth");
        assert_eq!(effect.category, "Reverb");
        assert_eq!(effect.vendor, "Cloud");
        assert!(instrument.instrument && !effect.instrument);
    }
}

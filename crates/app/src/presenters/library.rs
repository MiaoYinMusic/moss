//! One catalogue per app. The Settings tab already drives the scanner.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui::{App, Entity, Subscription, prelude::*};
use moss_plugin_host::{Format, PluginId, PluginInfo, PluginLibrary};
use moss_project_model::Device;
use moss_project_session::{SessionError, SystemPlugins};

use crate::favorites;
use crate::mixer::plugin_menu::{PluginCatalog, PluginChoice};
use crate::settings::plugins_tab;

pub struct Library {
    pub catalog: Entity<Rc<PluginCatalog>>,
    _subscriptions: [Option<Subscription>; 2],
}

impl Library {
    /// After favorites::install and plugins_tab::install, before opening the first project.
    pub fn new(system: Rc<SystemPlugins>, cx: &mut App) -> Self {
        if cx.has_global::<crate::agents::plugins::Home>() {
            let home = cx.global_mut::<crate::agents::plugins::Home>();
            home.system = Rc::downgrade(&system);
            system.check_before_load(home.guard());
        }
        let source = plugins_tab::library(cx);
        let catalog = match &source {
            Some(library) => catalog_of(library, &system, cx),
            None => PluginCatalog {
                favorites: favorites::current(cx),
                ..PluginCatalog::default()
            },
        };
        let catalog = cx.new(|_| Rc::new(catalog));
        let target = catalog.clone();
        let scan = source.map(|library| {
            cx.observe(&library, move |library, cx| {
                let next = catalog_of(&library, &system, cx);
                show(&target, next, cx);
            })
        });
        let target = catalog.clone();
        let stars = favorites::shared(cx).map(|shared| {
            cx.observe(&shared, move |shared, cx| {
                let next = PluginCatalog {
                    favorites: shared.read(cx).clone(),
                    ..PluginCatalog::clone(target.read(cx))
                };
                show(&target, next, cx);
            })
        });
        Self {
            catalog,
            _subscriptions: [scan, stars],
        }
    }
}

fn show(catalog: &Entity<Rc<PluginCatalog>>, next: PluginCatalog, cx: &mut App) {
    catalog.update(cx, |current, cx| {
        if **current != next {
            *current = Rc::new(next);
            cx.notify();
        }
    });
}

fn key(info: &PluginInfo) -> String {
    info.id.to_string()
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
        .unwrap_or(n!("Other").0);
    PluginChoice {
        key: key(info),
        name: info.name.clone(),
        vendor: info.vendor.clone(),
        category: category.to_owned(),
        instrument: info.is_instrument(),
        built_in: None,
        native: None,
        midi: None,
    }
}

fn choices(plugins: &[PluginInfo]) -> Vec<PluginChoice> {
    let mut names = HashMap::new();
    for p in plugins {
        names
            .entry((p.name.to_lowercase(), p.is_instrument()))
            .or_insert_with(BTreeSet::new)
            .insert(p.id.format);
    }
    plugins
        .iter()
        .map(|info| {
            let mut item = choice(info);
            if names[&(info.name.to_lowercase(), info.is_instrument())].len() > 1 {
                item.name = format!("{} ({})", info.name, info.id.format.name());
            }
            item
        })
        .collect()
}

fn catalog_of(source: &Entity<PluginLibrary>, system: &SystemPlugins, cx: &App) -> PluginCatalog {
    let source = source.read(cx);
    let plugins = source.plugins();
    let progress = source.progress();
    let mut catalog = PluginCatalog {
        recent: source.recent().iter().map(key).collect(),
        scanning: (!progress.paused && progress.done < progress.total)
            .then_some((progress.done, progress.total)),
        favorites: favorites::current(cx),
        ..PluginCatalog::default()
    };
    catalog.choices.extend(choices(&plugins));
    system.refresh(plugins);
    let formats = [Format::AudioUnit, Format::Vst3, Format::Clap].into_iter();
    system.set_searching(formats.filter(|format| source.is_searching(*format)));
    system.set_builds(&source.profile);
    catalog
}

pub(super) fn choose(
    choice: &PluginChoice,
    cx: &mut App,
    insert: impl FnOnce(Device) -> Result<(), SessionError>,
) -> Result<(), SessionError> {
    insert(installed(choice, cx)?)?;
    Ok(count_use(choice, cx)?)
}

/// A menu can stay open while someone switches off a bundle. Resolves the class again.
pub fn installed(choice: &PluginChoice, cx: &App) -> Result<Device, String> {
    let find = || {
        let id: PluginId = choice.key.parse().ok()?;
        let library = plugins_tab::library(cx)?;
        let info = library.read(cx).find(id)?;
        (info.is_instrument() == choice.instrument).then(|| SystemPlugins::describe(info))
    };
    find().ok_or_else(|| {
        n!("This plug-in is unavailable. Check Plug-ins in Settings and try again.")
            .0
            .to_owned()
    })
}

/// Only for a choice that the project has accepted.
pub fn count_use(choice: &PluginChoice, cx: &mut App) -> Result<(), String> {
    let Some((library, id)) = plugins_tab::library(cx).zip(choice.key.parse::<PluginId>().ok())
    else {
        return Ok(());
    };
    library.update(cx, |lib, cx| {
        let result = lib.used(id);
        cx.notify();
        result.map_err(|e| {
            n!(
                "The plug-in was inserted. Check permissions for the recent plug-ins list. {error}",
                error = e
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_fresh_catalogue_can_insert_and_replace_without_a_scanner(cx: &mut gpui::TestAppContext) {
        use crate::mixer::channel_strip::StripEvent;
        use crate::presenters::{mixing::Mixing, support::Rig};
        use moss_project_model::TrackId;
        use moss_project_session::{Effect, Instrument};

        let mut rig = Rig::new("Sam");
        cx.update(|cx| {
            let library = Library::new(Rc::default(), cx);
            let mut mixing = Mixing::new(&library, cx);
            let catalog = library.catalog.read(cx).clone();
            assert_eq!(
                catalog.choices.len(),
                Effect::ALL.len()
                    + Instrument::ALL.len()
                    + moss_project_model::MidiEffect::ALL.len()
            );
            for (choice, &effect) in catalog.choices.iter().zip(Effect::ALL) {
                assert_eq!(choice.built_in, Some(effect));
                assert_eq!(choice.key, format!("moss:{}", effect.number()));
                assert!(!choice.instrument);
            }
            let output = TrackId::OUTPUT;
            let add = StripEvent::AddPlugin {
                track: output.raw(),
                choice: catalog.choices[0].clone(),
                position: 0,
            };
            mixing.strip_event(&mut rig, &add, cx).unwrap();
            let slot = rig.project().slots(output)[0].id;
            assert_eq!(rig.effect(slot), Some(Effect::Gain));
            let replace = StripEvent::ReplacePlugin {
                slot: slot.raw(),
                choice: catalog.choices[1].clone(),
            };
            mixing.strip_event(&mut rig, &replace, cx).unwrap();
            let slots = rig.project().slots(output);
            assert_eq!(slots.len(), 1);
            assert_eq!(rig.effect(slots[0].id), Some(Effect::Eq));
            assert!(catalog.recent.is_empty());
        });
    }

    #[gpui::test]
    fn a_song_hears_for_which_formats_moss_is_still_looking(cx: &mut gpui::TestAppContext) {
        use std::sync::{Mutex, mpsc};
        use std::time::{Duration, Instant};

        let rig = crate::presenters::support::Rig::new("Sam");
        let folder = rig.folder().join("plug-ins");
        std::fs::create_dir_all(folder.join("Keys.clap")).unwrap();
        let (scan, answers) = mpsc::channel();
        let answers = Mutex::new(answers);
        let cache = rig.folder().join("cache");
        let library = PluginLibrary::open_with_scanner(cache, vec![folder], move |_| {
            let answer = answers
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
            answer.unwrap()
        });
        let system = Rc::new(SystemPlugins::default());
        let _library = cx.update(|cx| {
            plugins_tab::share(library.unwrap(), cx);
            Library::new(system.clone(), cx)
        });
        let clap = PluginInfo {
            path: "Keys.clap".into(),
            id: PluginId::clap("org.test.keys"),
            clap_id: "org.test.keys".into(),
            name: "Keys".into(),
            vendor: "Test".into(),
            version: "1".into(),
            categories: "Instrument".into(),
        };
        let vst = PluginInfo {
            id: [1; 16].into(),
            ..clap.clone()
        };
        let [clap_device, vst] = [&clap, &vst].map(SystemPlugins::describe);
        let host: &dyn moss_project_session::PluginHost = &*system;
        assert!(host.is_searching(&clap_device) && !host.is_searching(&vst));
        scan.send(Ok(vec![clap])).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !host.is_installed(&clap_device) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        assert!(!host.is_searching(&clap_device));
    }

    #[test]
    fn the_format_is_shown_only_when_there_is_a_choice() {
        let vst = PluginInfo {
            path: "Keys.vst3".into(),
            id: [0; 16].into(),
            clap_id: String::new(),
            name: "Keys".into(),
            vendor: "Test".into(),
            version: "1".into(),
            categories: "Instrument".into(),
        };
        let au = PluginInfo {
            path: "au:fixture".into(),
            id: PluginId::audio_unit([0; 16]),
            ..vst.clone()
        };
        assert_eq!(choices(std::slice::from_ref(&au))[0].name, "Keys");
        let clap = PluginInfo {
            path: "Keys.clap".into(),
            id: PluginId::clap("org.test.keys"),
            clap_id: "org.test.keys".into(),
            ..vst.clone()
        };
        let all = choices(&[au, vst, clap]);
        let names: Vec<_> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Keys (Audio Units)", "Keys (VST3)", "Keys (CLAP)"]);
        let keys: BTreeSet<_> = all.iter().map(|c| &c.key).collect();
        assert_eq!(keys.len(), 3);
    }

    #[test]
    fn class_ids_and_categories_distinguish_same_named_instruments_and_effects() {
        let mut info = PluginInfo {
            id: [17; 16].into(),
            clap_id: String::new(),
            name: "Space".into(),
            categories: "Fx|Stereo|Reverb".into(),
            vendor: "Cloud".into(),
            path: "Space.vst3".into(),
            version: "1".into(),
        };
        let effect = choice(&info);
        info.id.class[0] = 0;
        info.categories = "Instrument|Synth".into();
        let instrument = choice(&info);
        assert_ne!(instrument.key, effect.key);
        assert_eq!(instrument.category, "Synth");
        assert_eq!(effect.category, "Reverb");
        assert_eq!(effect.vendor, "Cloud");
        assert!(instrument.instrument && !effect.instrument);
    }
}

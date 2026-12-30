//! Preset catalogs shared by the open panels of each device.

use super::*;
use gpui::{Global, Task, WeakEntity};
use moss_project_session::Profile;
use moss_project_session::instrument_presets::{InstrumentPresets, changes};

pub(super) struct Listed {
    pub preset: InstrumentPreset,
    pub sketch: Vec<f32>,
}

pub(super) type List = Arc<Vec<Listed>>;
pub(super) type Sketch = fn(&BTreeMap<u16, f64>) -> Vec<f32>;

struct Catalog {
    device: Face,
    sketch: Sketch,
    list: WeakEntity<List>,
    changes: u64,
    _reading: Task<()>,
}

struct Library {
    files: InstrumentPresets,
    catalogs: Vec<Catalog>,
}

impl Global for Library {}

pub fn install(profile: &Profile, cx: &mut App) {
    cx.set_global(Library {
        files: InstrumentPresets::of(profile.folder()),
        catalogs: Vec::new(),
    });
}

pub(super) fn files(cx: &App) -> Option<InstrumentPresets> {
    Some(cx.try_global::<Library>()?.files.clone())
}

/// Only the panels keep the list alive.
pub(super) fn watch(device: Face, sketch: Sketch, cx: &mut Context<Panel>) -> Option<Entity<List>> {
    let catalog = cx
        .try_global::<Library>()?
        .catalogs
        .iter()
        .find(|it| it.device == device);
    let list = if let Some(list) = catalog.and_then(|it| it.list.upgrade()) {
        list
    } else {
        let list = cx.new(|_| List::default());
        let catalogs = &mut cx.global_mut::<Library>().catalogs;
        catalogs.retain(|it| it.list.upgrade().is_some());
        catalogs.push(Catalog {
            device,
            sketch,
            list: list.downgrade(),
            changes: changes(),
            _reading: Task::ready(()),
        });
        read(device, cx);
        list
    };
    cx.observe(&list, |_, _, cx| cx.notify()).detach();
    Some(list)
}

/// Opening the browser also finds files put there by hand.
pub(super) fn read(device: Face, cx: &mut App) {
    let Some(library) = cx.try_global::<Library>() else {
        return;
    };
    let Some(at) = library.catalogs.iter().position(|it| it.device == device) else {
        return;
    };
    let catalog = &library.catalogs[at];
    let list = catalog.list.clone();
    let sketch = catalog.sketch;
    let files = library.files.clone();
    let revision = changes();
    let all = cx.background_spawn(async move {
        files
            .all(device)
            .into_iter()
            .map(|preset| {
                let sketch = preset.sound().map_or_else(
                    |_| Vec::new(),
                    |sound| {
                        let mut values: BTreeMap<_, _> = device
                            .parameters()
                            .iter()
                            .map(|knob| (knob.id, knob.default))
                            .collect();
                        values.extend(sound.values.iter().map(|(&id, &value)| (id, value)));
                        sketch(&values)
                    },
                );
                Listed { preset, sketch }
            })
            .collect::<Vec<_>>()
    });
    let reading = cx.spawn(async move |cx| {
        let all = all.await;
        cx.update(|cx| {
            let Some(list) = list.upgrade() else { return };
            list.update(cx, |list, cx| {
                let before = list.iter().map(|it| &it.preset);
                if !before.eq(all.iter().map(|it| &it.preset)) {
                    *list = Arc::new(all);
                    cx.notify();
                }
            });
        });
    });
    let catalog = &mut cx.global_mut::<Library>().catalogs[at];
    (catalog.changes, catalog._reading) = (revision, reading);
}

/// An agent can change the files without a panel.
pub fn refresh(cx: &mut App) {
    let Some(library) = cx.try_global::<Library>() else {
        return;
    };
    let revision = changes();
    let devices: Vec<_> = library
        .catalogs
        .iter()
        .filter(|it| it.changes != revision && it.list.upgrade().is_some())
        .map(|it| it.device)
        .collect();
    for device in devices {
        read(device, cx);
    }
}

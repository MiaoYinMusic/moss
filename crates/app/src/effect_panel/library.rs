//! Preset catalogs shared by the open panels of each device.

use std::borrow::Borrow;

use super::sketch::Sketch;
use super::*;
use gpui::{Global, Task};
use moss_project_session::Profile;
use moss_project_session::instrument_presets::{InstrumentPresets, changes};

pub(super) struct Listed {
    pub preset: InstrumentPreset,
    pub sketch: Sketch,
}

impl Borrow<InstrumentPreset> for Listed {
    fn borrow(&self) -> &InstrumentPreset {
        &self.preset
    }
}

pub(super) type List = Arc<Vec<Listed>>;
/// Draws the values of a preset in a picture that is so wide and so high.
pub(super) type Draw = fn(&BTreeMap<u16, f64>, (f32, f32)) -> Sketch;

struct Catalog {
    device: Face,
    draw: Draw,
    size: (f32, f32),
    /// It stays without a panel, so the next one has it at once.
    list: Entity<List>,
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

/// The list of a panel that opens. The files are read again behind it.
pub(super) fn watch(
    device: Face,
    draw: Draw,
    size: (f32, f32),
    cx: &mut Context<Panel>,
) -> Option<Entity<List>> {
    let mut catalogs = cx.try_global::<Library>()?.catalogs.iter();
    let known = catalogs.find(|it| it.device == device);
    let list = if let Some(known) = known {
        known.list.clone()
    } else {
        let list = cx.new(|_| List::default());
        cx.global_mut::<Library>().catalogs.push(Catalog {
            device,
            draw,
            size,
            list: list.clone(),
            changes: changes(),
            _reading: Task::ready(()),
        });
        list
    };
    read(device, cx);
    cx.observe(&list, |panel, list, cx| {
        let all = list.read(cx).clone();
        panel.catalog_changed(&all, cx);
    })
    .detach();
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
    let (draw, size) = (catalog.draw, catalog.size);
    let before = list.read(cx).clone();
    let files = library.files.clone();
    let revision = changes();
    let all = cx.background_spawn(async move {
        files
            .all(device)
            .into_iter()
            .map(|preset| {
                let known = before.iter().find(|it| {
                    it.preset.name == preset.name && it.preset.sound().ok() == preset.sound().ok()
                });
                if let Some(known) = known {
                    let sketch = known.sketch.clone();
                    return Listed { preset, sketch };
                }
                let sketch = preset.sound().map_or_else(
                    |_| Sketch::default(),
                    |sound| {
                        let mut values: BTreeMap<_, _> = device
                            .parameters()
                            .iter()
                            .map(|knob| (knob.id, knob.default))
                            .collect();
                        values.extend(sound.values.iter().map(|(&id, &value)| (id, value)));
                        draw(&values, size)
                    },
                );
                Listed { preset, sketch }
            })
            .collect::<Vec<_>>()
    });
    let reading = cx.spawn(async move |cx| {
        let all = all.await;
        cx.update(|cx| {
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
        .filter(|it| it.changes != revision)
        .map(|it| it.device)
        .collect();
    for device in devices {
        read(device, cx);
    }
}

//! The presets of this computer, as all windows show them. Each own one is a file, so a task reads
//! them.

use super::*;
use gpui::{Global, Task};
use moss_project_session::Profile;
use moss_project_session::instrument_presets::{InstrumentPreset, InstrumentPresets, changes};
use moss_project_session::wave_synth::table_sketch;

/// The points of the small picture of a sound.
const POINTS: usize = 64;

pub(super) struct Listed {
    pub preset: InstrumentPreset,
    /// A cycle of its first oscillator that is on. Empty if Moss cannot read it.
    pub wave: Vec<f32>,
}

type List = Arc<Vec<Listed>>;

struct Library {
    presets: InstrumentPresets,
    list: Entity<List>,
    /// As many changes are in the list.
    changes: u64,
    _reading: Task<()>,
}
impl Global for Library {}

/// Before the first window.
pub fn install(profile: &Profile, cx: &mut App) {
    let list = cx.new(|_| List::default());
    cx.set_global(Library {
        presets: InstrumentPresets::of(profile.folder()),
        list,
        changes: changes(),
        _reading: Task::ready(()),
    });
}

/// Before a window that shows them. It follows changes in all windows and by agents.
pub(in crate::effect_panel) fn watch(cx: &mut Context<Panel>) {
    if let Some(list) = shared(cx) {
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
    }
    read(cx);
}

fn shared(cx: &App) -> Option<Entity<List>> {
    Some(cx.try_global::<Library>()?.list.clone())
}

pub(super) fn list(cx: &App) -> List {
    shared(cx).map_or_else(List::default, |list| list.read(cx).clone())
}

/// The files themselves.
pub(super) fn files(cx: &App) -> Option<InstrumentPresets> {
    Some(cx.try_global::<Library>()?.presets.clone())
}

/// Reads all of them again. Somebody may have put a file there.
pub(super) fn read(cx: &mut App) {
    let Some(library) = cx.try_global::<Library>() else {
        return;
    };
    let (presets, list) = (library.presets.clone(), library.list.clone());
    let changes = changes();
    let all = cx.background_spawn(async move {
        let all = presets.all(DEVICE).into_iter();
        all.map(Listed::of).collect::<Vec<_>>()
    });
    let reading = cx.spawn(async move |cx| {
        let all = all.await;
        cx.update(|cx| {
            list.update(cx, |list, cx| {
                let old = list.iter().map(|it| &it.preset);
                if !old.eq(all.iter().map(|it| &it.preset)) {
                    *list = Arc::new(all);
                    cx.notify();
                }
            });
        });
    });
    let library = cx.global_mut::<Library>();
    (library.changes, library._reading) = (changes, reading);
}

/// Call it as often as you like. An agent changes them without a window.
pub fn refresh(cx: &mut App) {
    let library = cx.try_global::<Library>();
    if library.is_some_and(|library| library.changes != changes()) {
        read(cx);
    }
}

impl Listed {
    fn of(preset: InstrumentPreset) -> Self {
        let wave = preset.sound().map_or_else(
            |_| Vec::new(),
            |sound| {
                let value = |id| {
                    let own = sound.values.get(&id).copied();
                    own.unwrap_or(parameter(id).default)
                };
                let [a, b] = [0, 1].map(oscillator_id);
                let id = if value(a) == 0. && value(b) != 0. {
                    b
                } else {
                    a
                };
                table_sketch(value(id + 1) as usize, value(id + 2), POINTS)
            },
        );
        Self { preset, wave }
    }
}

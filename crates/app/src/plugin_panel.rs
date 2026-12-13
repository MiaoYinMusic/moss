//! The side panel: browse installed plugins, load them, edit their state.

use std::cell::{Cell, RefCell};
use std::fmt::Display;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui::{
    AsyncApp, BackgroundExecutor, ClickEvent, Context, FocusHandle, KeyDownEvent, Render,
    SharedString, Task, WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use moss_engine::Slot;
use moss_host::{
    AudioConfig, Health, PluginError, PluginInfo, PluginKind, PluginProcess, ScanError, scan_bundle,
};

use crate::catalog::{Catalog, Filter, Row, Target};
use crate::rack::{LoadedPlugin, Rack, SLOTS};
use crate::{DeleteClip, GoToBeginning, Redo, Undo, theme, ui};

const WIDTH: f32 = 280.0;

/// Scanning runs each plugin's start-up code in a child process. Some never
/// finish, for example while waiting for a copy-protection service.
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);
const SCAN_WORKERS: usize = 6;

/// How often a plugin is checked for changed settings. A change is saved once
/// there was none for this long.
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(1);
/// Some plugins report changes all the time. Those are saved this often.
const SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(10);

pub struct PluginPanel {
    rack: Rc<Rack>,
    catalog: Catalog,
    filter: Filter,
    pub query: String,
    rows: Rc<[Row]>,
    search: FocusHandle,
    /// The outcome of the last action.
    status: SharedString,
    loading: Vec<Loading>,
    /// Bundles scanned so far, and in total, while a scan runs.
    scanning: Option<(usize, usize)>,
    /// What the slots showed when they were last drawn.
    shown: [Option<SlotStatus>; SLOTS.len()],
}

/// A plugin is being loaded. Dropping this cancels that. A scan that comes before
/// it goes on until its end, but has no effect any more.
struct Loading {
    origin: Origin,
    name: String,
    since: Instant,
    /// Seconds since then, as shown.
    seconds: u64,
    _task: Task<()>,
}

/// Where the user asked for a plugin. Each can load one at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    List,
    Restart(Slot),
}

impl Origin {
    /// An index would change when another load ends, perhaps in the middle of a
    /// click.
    fn cancel_button(self) -> &'static str {
        match self {
            Self::List => "cancel",
            Self::Restart(Slot::Instrument) => "cancel-instrument",
            Self::Restart(Slot::Effect) => "cancel-effect",
        }
    }
}

#[derive(Clone, PartialEq)]
struct SlotStatus {
    name: String,
    health: Health,
    restart_error: Option<String>,
    /// Only counted while the plugin is running.
    late_blocks: u64,
}

impl PluginPanel {
    pub fn new(rack: Rc<Rack>, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            rack,
            catalog: Catalog::new(paths),
            filter: Filter::All,
            query: String::new(),
            rows: Rc::default(),
            search: cx.focus_handle(),
            status: "Click a plugin to load it. Scan to sort by kind.".into(),
            loading: Vec::new(),
            scanning: None,
            shown: [None, None],
        };
        this.update_rows(cx);
        this
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = self.catalog.rows(self.filter, &self.query).into();
        cx.notify();
    }

    /// Draws the panel again if a plugin's condition has changed. Call often, or
    /// a hanging plugin is not noticed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let status = SLOTS.map(|slot| {
            let plugin = self.rack.plugin(slot)?;
            let health = plugin.process.health();
            // A hanging plugin misses every block, which is no news.
            let late_blocks = match health {
                Health::Running => plugin.process.timing().late,
                _ => 0,
            };
            Some(SlotStatus {
                name: plugin.process.info().name.clone(),
                health,
                restart_error: plugin.restart_error.borrow().clone(),
                late_blocks,
            })
        });
        if status != self.shown {
            self.shown = status;
            cx.notify();
        }
        for loading in &mut self.loading {
            let seconds = loading.since.elapsed().as_secs();
            if seconds != loading.seconds {
                loading.seconds = seconds;
                cx.notify();
            }
        }
    }

    // ---- loading ---------------------------------------------------------

    /// Loads the first plugin of a bundle that may never have been scanned.
    pub fn load_bundle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = name.into_owned();
        self.start_loading(Origin::List, name, cx, async move |this, rack, cx| {
            let scan = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { scan_bundle(&path, SCAN_TIMEOUT) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.catalog.record(&path, scan.clone());
                this.update_rows(cx);
            });
            let plugins = scan.map_err(|error| error.to_string())?;
            let info = plugins.into_iter().next();
            load(&rack, info.ok_or("it contains no audio plugin")?, None).await
        });
    }

    fn load_plugin(&mut self, info: PluginInfo, cx: &mut Context<Self>) {
        let name = info.name.clone();
        self.start_loading(Origin::List, name, cx, async move |_, rack, _| {
            load(&rack, info, None).await
        });
    }

    /// Brings a crashed plugin back with its last known settings.
    fn restart(&mut self, slot: Slot, cx: &mut Context<Self>) {
        let Some(plugin) = self.rack.plugin(slot) else {
            return;
        };
        plugin.restart_error.take();
        let info = plugin.process.info().clone();
        let state = plugin.snapshot.borrow().clone();
        let name = info.name.clone();
        self.start_loading(Origin::Restart(slot), name, cx, async move |_, rack, _| {
            load(&rack, info, state).await
        });
    }

    /// Runs `load` in a task. One that is still running for the same `origin` is
    /// cancelled.
    fn start_loading(
        &mut self,
        origin: Origin,
        name: String,
        cx: &mut Context<Self>,
        load: impl AsyncFnOnce(
            WeakEntity<Self>,
            Rc<Rack>,
            &mut AsyncApp,
        ) -> Result<Rc<LoadedPlugin>, String>
        + 'static,
    ) {
        let rack = self.rack.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = load(this.clone(), rack, cx).await;
            let _ = this.update(cx, |this, cx| this.finish_loading(origin, result, cx));
        });
        self.stop_loading(origin);
        self.loading.push(Loading {
            origin,
            name,
            since: Instant::now(),
            seconds: 0,
            _task: task,
        });
        cx.notify();
    }

    /// Returns the name of what was being loaded.
    fn stop_loading(&mut self, origin: Origin) -> Option<String> {
        let index = self.loading.iter().position(|l| l.origin == origin)?;
        Some(self.loading.remove(index).name)
    }

    fn finish_loading(
        &mut self,
        origin: Origin,
        result: Result<Rc<LoadedPlugin>, String>,
        cx: &mut Context<Self>,
    ) {
        let name = self.stop_loading(origin).unwrap_or_default();
        // The slot shows how a restart went. The status could be about another
        // plugin, whose error must stay.
        let plugin = match (result, origin) {
            (Ok(plugin), _) => plugin,
            (Err(error), Origin::List) => {
                return self.set_status(format!("Could not load {name}: {error}"), cx);
            }
            (Err(error), Origin::Restart(slot)) => {
                if let Some(plugin) = self.rack.plugin(slot) {
                    plugin.restart_error.replace(Some(error));
                }
                return cx.notify();
            }
        };
        // Otherwise the old plugin would come back and replace this one.
        self.stop_loading(Origin::Restart(slot_for(plugin.process.info().kind())));
        if origin == Origin::List {
            self.set_status(format!("Loaded {name}"), cx);
        }
        cx.notify();

        let editor = plugin.process.open_editor();
        let plugin = Rc::downgrade(&plugin);
        cx.spawn({
            let plugin = plugin.clone();
            async move |this, cx| {
                if let Err(error) = editor.await
                    && plugin.strong_count() > 0
                    && origin == Origin::List
                {
                    let status = format!("Loaded {name}, but {error}");
                    let _ = this.update(cx, |this, cx| this.set_status(status, cx));
                }
            }
        })
        .detach();
        cx.spawn(async move |_, cx| keep_snapshot(plugin, cx).await)
            .detach();
    }

    fn cancel_loading(&mut self, origin: Origin, cx: &mut Context<Self>) {
        if let Some(name) = self.stop_loading(origin) {
            self.set_status(format!("Cancelled {name}"), cx);
        }
    }

    fn set_status(&mut self, status: String, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    fn show_editor(&mut self, slot: Slot, cx: &mut Context<Self>) {
        let Some(plugin) = self.rack.plugin(slot) else {
            return;
        };
        let name = plugin.process.info().name.clone();
        let editor = plugin.process.open_editor();
        let plugin = Rc::downgrade(&plugin);
        cx.spawn(async move |this, cx| {
            if let Err(error) = editor.await
                && plugin.strong_count() > 0
            {
                let status = format!("No editor for {name}: {error}");
                let _ = this.update(cx, |this, cx| this.set_status(status, cx));
            }
        })
        .detach();
    }

    /// Saves or restores the settings of the plugin in `slot` and shows the
    /// outcome.
    ///
    /// The future must not own the plugin. If the plugin hangs, the future never
    /// ends, and the plugin could not be removed.
    fn transfer_settings<F>(
        &mut self,
        slot: Slot,
        transfer: impl FnOnce(&Rc<LoadedPlugin>, BackgroundExecutor) -> F,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<String, String>> + 'static,
    {
        let Some(plugin) = self.rack.plugin(slot) else {
            return;
        };
        // Two at once could overtake each other.
        if plugin.is_transferring.replace(true) {
            return self.set_status("Still busy with the last Save or Restore".into(), cx);
        }
        let outcome = transfer(&plugin, cx.background_executor().clone());
        let plugin = Rc::downgrade(&plugin);
        cx.spawn(async move |this, cx| {
            let status = outcome.await.unwrap_or_else(|error| error);
            if let Some(plugin) = plugin.upgrade() {
                plugin.is_transferring.set(false);
            }
            let _ = this.update(cx, |this, cx| this.set_status(status, cx));
        })
        .detach();
    }

    fn remove(&mut self, slot: Slot, cx: &mut Context<Self>) {
        self.stop_loading(Origin::Restart(slot));
        self.rack.remove(slot);
        cx.notify();
    }

    // ---- scanning --------------------------------------------------------

    fn scan_all(&mut self, cx: &mut Context<Self>) {
        let paths = self.catalog.unscanned();
        if self.scanning.is_some() || paths.is_empty() {
            return;
        }
        let total = paths.len();
        self.scanning = Some((0, total));
        cx.notify();

        let results = spawn_scan_workers(paths);
        cx.spawn(async move |this, cx| {
            let mut done = 0;
            while done < total {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let batch: Vec<_> = results.try_iter().collect();
                if batch.is_empty() {
                    continue;
                }
                done += batch.len();
                let updated = this.update(cx, |this, cx| {
                    for (path, result) in batch {
                        this.catalog.record(&path, result);
                    }
                    this.scanning = (done < total).then_some((done, total));
                    this.update_rows(cx);
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    // ---- search field ----------------------------------------------------

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if let Some(text) = &event.keystroke.key_char
            && !text.chars().any(char::is_control)
        {
            self.query.push_str(text);
            self.update_rows(cx);
            // Otherwise the space bar would also start playback.
            cx.stop_propagation();
        }
    }

    fn render_search(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.search.is_focused(window);
        div()
            .id("search")
            .track_focus(&self.search)
            .h(px(26.0))
            .px_2()
            .flex()
            .items_center()
            .rounded_md()
            .bg(theme::window())
            .border_1()
            .border_color(if focused {
                theme::accent()
            } else {
                theme::border()
            })
            // The window's shortcuts still fire while typing here. Handling
            // their actions first keeps them away from the project.
            .on_action(cx.listener(|this, _: &DeleteClip, _, cx| {
                this.query.pop();
                this.update_rows(cx);
            }))
            .on_action(|_: &GoToBeginning, _, _| {})
            .on_action(|_: &Undo, _, _| {})
            .on_action(|_: &Redo, _, _| {})
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_click(cx.listener(|this, _, window, cx| this.search.focus(window, cx)))
            .child(match (self.query.is_empty(), focused) {
                (true, false) => div().text_color(theme::text_dim()).child("Search"),
                (_, true) => div().child(format!("{}|", self.query)),
                (_, false) => div().child(self.query.clone()),
            })
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = [
            ("All", Filter::All),
            ("Synths", Filter::Only(PluginKind::Instrument)),
            ("Effects", Filter::Only(PluginKind::Effect)),
        ];
        let scan = match self.scanning {
            Some((done, total)) => format!("{done}/{total}"),
            None => "Scan".to_owned(),
        };
        div()
            .flex()
            .gap_1()
            .children(filters.map(|(label, filter)| {
                ui::toggle(label, label, self.filter == filter).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.filter = filter;
                        this.update_rows(cx);
                    },
                ))
            }))
            .child(div().flex_1())
            .child(
                ui::button("scan", scan).on_click(cx.listener(|this, _, _, cx| {
                    this.scan_all(cx);
                })),
            )
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = self.rows[index].clone();
        let usable = !matches!(row.target, Target::Unusable);
        div()
            // With the name, so that a click is dropped if scan results move
            // another plugin under the pointer halfway through it.
            .id((SharedString::from(row.name.clone()), index))
            .h(px(24.0))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .when(usable, |line| {
                line.cursor_pointer()
                    .hover(|style| style.bg(theme::control_hover()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() > 1 {
                            return;
                        }
                        match &row.target {
                            Target::Plugin(info) => this.load_plugin(info.clone(), cx),
                            Target::Bundle(path) => this.load_bundle(path.clone(), cx),
                            Target::Unusable => {}
                        }
                    }))
            })
            .when(!usable, |line| line.text_color(theme::text_dim()))
            .child(div().flex_1().min_w_0().truncate().child(row.name))
            .child(
                div()
                    .flex_none()
                    .max_w(px(110.0))
                    .truncate()
                    .text_xs()
                    .text_color(theme::text_dim())
                    .child(row.detail),
            )
    }

    fn render_slot(&self, slot: Slot, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, index, empty) = match slot {
            Slot::Instrument => ("Instrument", 0, "Built-in sine synth"),
            Slot::Effect => ("Effect", 1, "None"),
        };
        let status = self.shown[index].as_ref();
        let button =
            |label: &'static str| ui::button(SharedString::from(format!("{title}-{label}")), label);
        let note = match status {
            Some(SlotStatus {
                health: Health::Ended(how),
                ..
            }) => Some((format!("It {how}."), theme::playhead())),
            Some(SlotStatus {
                health: Health::NotResponding,
                ..
            }) => Some(("Not responding".to_owned(), theme::playhead())),
            Some(SlotStatus { late_blocks, .. }) if *late_blocks > 0 => Some((
                format!("Late audio blocks: {late_blocks}"),
                theme::text_dim(),
            )),
            _ => None,
        };
        let restart_error = status.and_then(|status| status.restart_error.as_ref());
        let row = div().flex().gap_1();
        let row = match status.map(|status| &status.health) {
            None => None,
            Some(Health::Running) => Some(
                row.child(
                    button("Editor").on_click(cx.listener(move |this, _, _, cx| {
                        this.show_editor(slot, cx);
                    })),
                )
                .child(button("Save").on_click(cx.listener(move |this, _, _, cx| {
                    this.transfer_settings(slot, save, cx);
                })))
                .child(
                    button("Restore").on_click(cx.listener(move |this, _, _, cx| {
                        this.transfer_settings(slot, restore, cx);
                    })),
                ),
            ),
            Some(Health::NotResponding) => Some(row.child(button("Stop").on_click(cx.listener(
                move |this, _, _, _| {
                    if let Some(plugin) = this.rack.plugin(slot) {
                        plugin.process.kill();
                    }
                },
            )))),
            Some(Health::Ended(_)) => Some(
                row.child(
                    button("Restart")
                        .on_click(cx.listener(move |this, _, _, cx| this.restart(slot, cx))),
                ),
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(70.0))
                            .flex_none()
                            .text_color(theme::text_dim())
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(status.map_or(empty.to_owned(), |status| status.name.clone())),
                    ),
            )
            .children(note.map(|(text, color)| div().text_xs().text_color(color).child(text)))
            .children(restart_error.map(|error| {
                let text = format!("Not restarted: {error}");
                div().text_xs().text_color(theme::playhead()).child(text)
            }))
            .children(row.map(|row| {
                row.child(div().flex_1()).child(
                    button("Remove")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(slot, cx))),
                )
            }))
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self.loading.iter().map(|loading| {
            let Loading {
                origin,
                name,
                seconds,
                ..
            } = loading;
            let origin = *origin;
            let text = match seconds {
                0..2 => format!("Loading {name}…"),
                _ => format!("Loading {name}… {seconds} s"),
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    ui::button(origin.cancel_button(), "Cancel").on_click(cx.listener(
                        move |this, event: &ClickEvent, _, cx| {
                            // The next line may have moved under the pointer.
                            if event.click_count() == 1 {
                                this.cancel_loading(origin, cx);
                            }
                        },
                    )),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(theme::text_dim())
            .child(self.status.clone())
            // At the end. Otherwise a button of a slot would move to where Cancel
            // was, and take the click of somebody who was a little late.
            .children(loading)
    }
}

impl Render for PluginPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "plugins",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| this.render_row(index, cx))
                    .collect::<Vec<_>>()
            }),
        );
        div()
            .w(px(WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.render_search(window, cx))
                    .child(self.render_filters(cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_dim())
                            .child(format!("{} VST3 plugins", self.rows.len())),
                    ),
            )
            .child(list.flex_1().min_h_0())
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(self.render_slot(Slot::Instrument, cx))
                    .child(self.render_slot(Slot::Effect, cx))
                    .child(self.render_status(cx)),
            )
    }
}

fn slot_for(kind: PluginKind) -> Slot {
    match kind {
        PluginKind::Instrument => Slot::Instrument,
        PluginKind::Effect => Slot::Effect,
    }
}

/// Loads a plugin with the settings in `state`. Only then does it replace the
/// plugin in its slot, which keeps sounding until then.
async fn load(
    rack: &Rack,
    info: PluginInfo,
    state: Option<Vec<u8>>,
) -> Result<Rc<LoadedPlugin>, String> {
    let config = rack.engine(|engine| {
        Some(AudioConfig {
            sample_rate: engine.output().sample_rate,
            buffer_frames: engine.output().buffer_frames,
        })
    });
    let (process, processor) =
        PluginProcess::load(&info, config.ok_or("there is no audio output")?)
            .await
            .map_err(|error| error.to_string())?;
    if let Some(state) = state.clone() {
        process.load_state(state).await.map_err(|error| {
            format!(
                "its last settings do not work ({error}). \
                 Load it from the list to start without them."
            )
        })?;
    }
    let plugin = Rc::new(LoadedPlugin {
        process,
        snapshot: RefCell::new(state),
        is_transferring: Cell::new(false),
        restart_error: RefCell::default(),
    });
    rack.insert(slot_for(info.kind()), plugin.clone(), processor);
    Ok(plugin)
}

struct SnapshotSchedule {
    saved: Option<u32>,
    seen: Option<u32>,
    unsaved_since: Instant,
    retry_at: Instant,
    delay: Duration,
}

impl SnapshotSchedule {
    fn new(now: Instant) -> Self {
        Self {
            saved: None,
            seen: None,
            unsaved_since: now,
            retry_at: now,
            delay: SNAPSHOT_INTERVAL,
        }
    }

    fn due(&mut self, changes: u32, now: Instant) -> bool {
        if self.seen == self.saved {
            self.unsaved_since = now;
        }
        let stable = self.seen.replace(changes) == Some(changes);
        now >= self.retry_at
            && self.saved != Some(changes)
            && (stable || now.duration_since(self.unsaved_since) >= SNAPSHOT_MAX_AGE)
    }

    fn finished(&mut self, success: bool, now: Instant) {
        if success {
            self.saved = self.seen;
            self.delay = SNAPSHOT_INTERVAL;
        } else {
            // Some plugins can never save, others just need time to load a preset.
            self.delay = (self.delay * 2).min(Duration::from_secs(60));
            self.retry_at = now + self.delay;
        }
    }
}

/// Saves the plugin's settings soon after they have changed, until it is closed.
async fn keep_snapshot(plugin: Weak<LoadedPlugin>, cx: &mut AsyncApp) {
    let mut schedule = SnapshotSchedule::new(Instant::now());
    loop {
        cx.background_executor().timer(SNAPSHOT_INTERVAL).await;
        let Some(strong) = plugin.upgrade() else {
            return;
        };
        if matches!(strong.process.health(), Health::Ended(_)) {
            return;
        }
        if schedule.due(strong.process.changes(), Instant::now()) {
            let state = strong.process.save_state();
            // While waiting, the plugin must not be kept from being removed.
            drop(strong);
            let result = state.await;
            schedule.finished(result.is_ok(), Instant::now());
            match result {
                Ok(state) => {
                    if let Some(strong) = plugin.upgrade() {
                        strong.snapshot.replace(Some(state));
                    }
                }
                Err(PluginError::Ended(_)) => return,
                Err(_) => {}
            }
        }
    }
}

/// The file that Save writes and Restore reads: one per plugin.
fn state_path(info: &PluginInfo) -> PathBuf {
    // Names may contain characters such as '/'.
    let name: String = info
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    // Different plugins can have the same name.
    let id = u128::from_be_bytes(info.class_id);
    std::env::home_dir()
        .unwrap_or_default()
        .join("Library/Application Support/Moss/plugin-state")
        .join(format!("{name}-{id:032x}.vst3state"))
}

fn save(
    plugin: &Rc<LoadedPlugin>,
    background: BackgroundExecutor,
) -> impl Future<Output = Result<String, String>> + use<> {
    let info = plugin.process.info().clone();
    let state = plugin.process.save_state();
    let plugin = Rc::downgrade(plugin);
    async move {
        let failed = |error: &dyn Display| format!("Not saved: {error}");
        let state = state.await.map_err(|error| failed(&error))?;
        if let Some(plugin) = plugin.upgrade() {
            plugin.snapshot.replace(Some(state.clone()));
        }
        let (path, size) = (state_path(&info), state.len());
        let written = background.spawn(async move { write_file(&path, &state) });
        written.await.map_err(|error| failed(&error))?;
        Ok(format!("Saved {}, {size} bytes", info.name))
    }
}

/// Replaces an older file only once the new one is complete.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let unfinished = path.with_extension("unfinished");
    std::fs::write(&unfinished, bytes)?;
    std::fs::rename(&unfinished, path)
}

fn restore(
    plugin: &Rc<LoadedPlugin>,
    background: BackgroundExecutor,
) -> impl Future<Output = Result<String, String>> + use<> {
    let info = plugin.process.info().clone();
    let plugin = Rc::downgrade(plugin);
    async move {
        let path = state_path(&info);
        let read = background.spawn(async move { std::fs::read(path) });
        let state = read.await.map_err(|error| match error.kind() {
            ErrorKind::NotFound => "Nothing saved yet".to_owned(),
            _ => format!("Not restored: {error}"),
        })?;
        let removed = || "The plugin was removed".to_owned();
        let loading = plugin
            .upgrade()
            .ok_or_else(removed)?
            .process
            .load_state(state.clone());
        let restored = loading.await;
        restored.map_err(|error| format!("Not restored: {error}"))?;
        let plugin = plugin.upgrade().ok_or_else(removed)?;
        plugin.snapshot.replace(Some(state));
        Ok(format!("Restored {}", info.name))
    }
}

type ScanResult = (PathBuf, Result<Vec<PluginInfo>, ScanError>);

fn spawn_scan_workers(paths: Vec<PathBuf>) -> mpsc::Receiver<ScanResult> {
    let (sender, receiver) = mpsc::channel();
    let queue = Arc::new(Mutex::new(paths.into_iter()));
    for _ in 0..SCAN_WORKERS {
        let (queue, sender) = (queue.clone(), sender.clone());
        std::thread::spawn(move || {
            loop {
                let next = queue.lock().ok().and_then(|mut paths| paths.next());
                let Some(path) = next else { break };
                let result = scan_bundle(&path, SCAN_TIMEOUT);
                if sender.send((path, result)).is_err() {
                    break;
                }
            }
        });
    }
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_snapshot_is_retried_without_another_edit() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut saves = SnapshotSchedule::new(start);
        assert!(!saves.due(0, start));
        assert!(saves.due(0, at(1)));
        saves.finished(true, at(1));
        assert!(!saves.due(1, at(2)));
        assert!(saves.due(1, at(3)));
        saves.finished(false, at(3));
        assert!(!saves.due(1, at(4)));
        assert!(saves.due(1, at(5)));
        saves.finished(false, at(5));
        assert!(!saves.due(1, at(8)));
        assert!(saves.due(1, at(9)));
        saves.finished(true, at(9));
        assert!(!saves.due(1, at(20)));
        assert!(!saves.due(2, at(21)));
        assert!(saves.due(2, at(22)));
        saves.finished(false, at(22));
        assert!(saves.due(2, at(24)));
        let mut now = 24;
        for delay in [4, 8, 16, 32, 60, 60] {
            saves.finished(false, at(now));
            now += delay;
            assert!(!saves.due(2, at(now - 1)));
            assert!(saves.due(2, at(now)));
        }
    }
}

//! The side panel: browse installed plugins, load them, edit their state.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use gpui::{
    AsyncApp, ClickEvent, Context, FocusHandle, KeyDownEvent, Render, SharedString, WeakEntity,
    Window, div, prelude::*, px, uniform_list,
};
use loindaw_engine::Slot;
use loindaw_host::{AudioConfig, Plugin, PluginInfo, PluginKind, ScanError, scan_bundle};

use crate::catalog::{Catalog, Filter, Row, Target};
use crate::rack::Rack;
use crate::{DeleteClip, Redo, Rewind, Undo, theme, ui};

const WIDTH: f32 = 280.0;

/// Scanning runs each plugin's start-up code in a child process. Some never
/// finish, for example while waiting for a copy-protection service.
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);
const SCAN_WORKERS: usize = 6;

/// Loading a plugin blocks the main thread. A pause before it lets the status
/// line appear. Clicks made while it was blocked arrive during a pause after it
/// and are ignored: they were meant for what was on the screen before.
const LOADING_PAUSE: Duration = Duration::from_millis(50);

pub struct PluginPanel {
    rack: Rc<Rack>,
    catalog: Catalog,
    filter: Filter,
    pub query: String,
    rows: Rc<[Row]>,
    search: FocusHandle,
    status: SharedString,
    /// A plugin is being scanned or loaded; ignore further clicks on the list.
    loading: bool,
    /// The main thread is blocked by loading, or was until just now; ignore all
    /// clicks on plugins.
    blocked: bool,
    /// Bundles scanned so far, and in total, while a scan runs.
    scanning: Option<(usize, usize)>,
    instrument: Option<PluginInfo>,
    effect: Option<PluginInfo>,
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
            loading: false,
            blocked: false,
            scanning: None,
            instrument: None,
            effect: None,
        };
        this.update_rows(cx);
        this
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = self.catalog.rows(self.filter, &self.query).into();
        cx.notify();
    }

    fn loaded(&mut self, slot: Slot) -> &mut Option<PluginInfo> {
        match slot {
            Slot::Instrument => &mut self.instrument,
            Slot::Effect => &mut self.effect,
        }
    }

    // ---- loading ---------------------------------------------------------

    /// Loads the first plugin of a bundle that may never have been scanned.
    pub fn load_bundle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        if !self.begin_loading(&name, cx) {
            return;
        }
        let rack = self.rack.clone();
        cx.spawn(async move |this, cx| {
            // Never load a bundle into this process before it has survived
            // loading in another one: a hang here cannot be interrupted.
            let scan = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { scan_bundle(&path, SCAN_TIMEOUT) }
                })
                .await;
            update(&this, &rack, cx, |this, cx| {
                this.catalog.record(&path, scan.clone());
                this.update_rows(cx);
            });
            let info = match scan.map(|plugins| plugins.into_iter().next()) {
                Ok(Some(info)) => Ok(info),
                Ok(None) => Err("it contains no audio plugin".to_owned()),
                Err(error) => Err(error.to_string()),
            };
            load_and_show(&this, &rack, info, cx).await;
        })
        .detach();
    }

    fn load_plugin(&mut self, info: PluginInfo, cx: &mut Context<Self>) {
        if !self.begin_loading(&info.name, cx) {
            return;
        }
        let rack = self.rack.clone();
        cx.spawn(async move |this, cx| load_and_show(&this, &rack, Ok(info), cx).await)
            .detach();
    }

    fn begin_loading(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        if self.loading {
            return false;
        }
        self.loading = true;
        self.status = format!("Loading {name}…").into();
        cx.notify();
        true
    }

    fn show_result(&mut self, result: Result<PluginInfo, String>, cx: &mut Context<Self>) {
        self.status = match result {
            Ok(info) => {
                let slot = slot_for(info.kind());
                let status = format!("Loaded {}", info.name);
                *self.loaded(slot) = Some(info);
                status.into()
            }
            Err(error) => format!("Could not load: {error}").into(),
        };
        cx.notify();
    }

    /// Runs `action` on the plugin in `slot`, from a task because it calls the
    /// plugin, and shows the outcome.
    fn with_plugin(
        &mut self,
        slot: Slot,
        action: impl FnOnce(&Plugin) -> Result<String, String> + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.blocked {
            return;
        }
        let rack = self.rack.clone();
        cx.spawn(async move |this, cx| {
            let Some(plugin) = rack.plugin(slot) else {
                return;
            };
            let status = action(&plugin).unwrap_or_else(|error| error);
            update(&this, &rack, cx, |this, cx| {
                this.status = status.into();
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, slot: Slot, cx: &mut Context<Self>) {
        if self.blocked {
            return;
        }
        *self.loaded(slot) = None;
        let rack = self.rack.clone();
        cx.spawn(async move |_, _| rack.remove(slot)).detach();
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
        let rack = self.rack.clone();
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
                let updated = update(&this, &rack, cx, |this, cx| {
                    for (path, result) in batch {
                        this.catalog.record(&path, result);
                    }
                    this.scanning = (done < total).then_some((done, total));
                    this.update_rows(cx);
                });
                if !updated {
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
            .on_action(|_: &Rewind, _, _| {})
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
        let (title, loaded, empty) = match slot {
            Slot::Instrument => ("Instrument", &self.instrument, "Built-in sine synth"),
            Slot::Effect => ("Effect", &self.effect, "None"),
        };
        let id = |action: &str| SharedString::from(format!("{title}-{action}"));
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
                        div().flex_1().min_w_0().truncate().child(
                            loaded
                                .as_ref()
                                .map_or(empty.to_owned(), |info| info.name.clone()),
                        ),
                    ),
            )
            .when(loaded.is_some(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(ui::button(id("editor"), "Editor").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.with_plugin(slot, open_editor, cx);
                            },
                        )))
                        .child(ui::button(id("save"), "Save").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.with_plugin(slot, save, cx);
                            },
                        )))
                        .child(ui::button(id("restore"), "Restore").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.with_plugin(slot, restore, cx);
                            },
                        )))
                        .child(div().flex_1())
                        .child(
                            ui::button(id("remove"), "Remove")
                                .on_click(cx.listener(move |this, _, _, cx| this.remove(slot, cx))),
                        ),
                )
            })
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_dim())
                            .child(self.status.clone()),
                    ),
            )
    }
}

/// Updates the panel from a task, unless the app is quitting or the panel is
/// gone. Returns whether it did.
fn update(
    panel: &WeakEntity<PluginPanel>,
    rack: &Rack,
    cx: &mut AsyncApp,
    f: impl FnOnce(&mut PluginPanel, &mut Context<PluginPanel>),
) -> bool {
    !rack.is_closing() && panel.update(cx, f).is_ok()
}

/// Loads a plugin, unless finding it has failed, and shows the outcome.
async fn load_and_show(
    panel: &WeakEntity<PluginPanel>,
    rack: &Rack,
    info: Result<PluginInfo, String>,
    cx: &mut AsyncApp,
) {
    cx.background_executor().timer(LOADING_PAUSE).await;
    update(panel, rack, cx, |panel, _| panel.blocked = true);
    let result = info.and_then(|info| load(rack, info));
    update(panel, rack, cx, |panel, cx| panel.show_result(result, cx));
    cx.background_executor().timer(LOADING_PAUSE).await;
    update(panel, rack, cx, |panel, _| {
        panel.loading = false;
        panel.blocked = false;
    });
}

fn slot_for(kind: PluginKind) -> Slot {
    match kind {
        PluginKind::Instrument => Slot::Instrument,
        PluginKind::Effect => Slot::Effect,
    }
}

/// Loads a plugin into its slot and shows its editor. Calls plugin code.
fn load(rack: &Rack, info: PluginInfo) -> Result<PluginInfo, String> {
    let sample_rate = rack
        .engine(|engine| Some(engine.output().sample_rate))
        .ok_or("there is no audio output")?;
    let (plugin, processor) =
        Plugin::load(&info, AudioConfig { sample_rate }).map_err(|error| error.to_string())?;
    let slot = slot_for(info.kind());
    rack.insert(slot, plugin, processor);
    if let Some(plugin) = rack.plugin(slot)
        && let Err(error) = plugin.open_editor()
    {
        // Still usable without an editor.
        eprintln!("{}: {error}", info.name);
    }
    Ok(info)
}

fn open_editor(plugin: &Plugin) -> Result<String, String> {
    plugin
        .open_editor()
        .map(|()| format!("Opened {}", plugin.info().name))
        .map_err(|error| format!("No editor: {error}"))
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
        .join("Library/Application Support/LoinDaw/plugin-state")
        .join(format!("{name}-{id:032x}.vst3state"))
}

fn save(plugin: &Plugin) -> Result<String, String> {
    let state = plugin
        .save_state()
        .map_err(|error| format!("Not saved: {error}"))?;
    write_file(&state_path(plugin.info()), &state).map_err(|e| format!("Not saved: {e}"))?;
    let name = &plugin.info().name;
    Ok(format!("Saved {name}, {} bytes", state.len()))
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

fn restore(plugin: &Plugin) -> Result<String, String> {
    let state = std::fs::read(state_path(plugin.info())).map_err(|error| match error.kind() {
        ErrorKind::NotFound => "Nothing saved yet".to_owned(),
        _ => format!("Not restored: {error}"),
    })?;
    plugin
        .load_state(&state)
        .map(|()| format!("Restored {}", plugin.info().name))
        .map_err(|error| format!("Not restored: {error}"))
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

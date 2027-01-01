//! A single, modeless Settings window. All device calls are on the UI thread.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, Global, KeyDownEvent, Pixels, Render, Size,
    Stateful, Task, TitlebarOptions, Window, WindowOptions, div, prelude::*, px, relative, size,
};
use moss_midi_input::{InputId, InputInfo, Message};
use moss_project_model::InputChannels;
use moss_project_session::{SavedServer, TestedInput};
use moss_ui_kit::words::{self, Text};

const LINK_HINT: Text = n!(
    "Copy Link is for people you trust. Anyone with the link can open the listed projects of that \
     server and share new ones on it."
);
/// Short, and for everybody. It leads to the long one for a Linux server.
const SERVER_GUIDE: &str = "docs/en/guide/sharing-server.md";
const LINUX_GUIDE: &str = "docs/en/guide/linux.md";
const REALTIME_SECTION: &str = "real-time-audio-priority";
const REALTIME_NOTE: Text = n!(
    "Moss did not get real-time priority for audio in this project, so sound may drop out when \
     the computer is busy."
);

use crate::commands::{Command, ToggleMusicalTyping, as_mac};
use crate::interface_size::{self, SIZES};
use crate::macos::{self, MicrophoneAccess};
use crate::musical_typing;
use crate::piano_roll::key_name;
use crate::settings::plugins_tab::PluginsTab;
use crate::settings::{
    AudioSettings, BUFFER_SIZES, COLORS, DELAYS, MoveAutomation, Settings, input_name,
};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{application, updates, widgets, widgets::theme};

const WIDTH: f32 = 720.0;
pub const MIN_SIZE: Size<Pixels> = size(px(WIDTH), px(Tab::General.height()));
/// Two rows. More inputs than that are reached by scrolling.
const INPUT_METERS: f32 = 72.0;

const POLL: Duration = Duration::from_millis(50);
/// How long a test waits before it says why the meters do not move, in polls.
const QUIET: u32 = 3_000 / POLL.as_millis() as u32;
const PRIVACY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// What a test of the input has found so far. Its time is counted in polls.
#[derive(Default)]
struct InputTest {
    input: TestedInput,
    /// In a row.
    without_buffer: u32,
    /// Until the last buffer, those between two buffers too.
    with_buffer: u32,
    was_heard: bool,
}

impl InputTest {
    fn poll(&mut self, input: TestedInput, is_heard: bool) {
        if input.buffers == self.input.buffers {
            self.without_buffer += 1;
        } else {
            // A long buffer takes several polls. Before the first one, and while nothing arrives,
            // they do not count.
            self.with_buffer += match self.without_buffer {
                polls if self.with_buffer > 0 && polls < QUIET => polls + 1,
                _ => 1,
            };
            self.without_buffer = 0;
        }
        self.input = input;
        self.was_heard |= is_heard;
    }

    fn problem(&self) -> Option<&'static str> {
        if self.without_buffer >= QUIET {
            return Some(t!(
                "Nothing arrives from the device, not even silence. Connect it again, or choose \
                 another input device."
            ));
        }
        // Who has been heard may pause.
        let is_silent = self.with_buffer >= QUIET && !self.was_heard;
        is_silent.then(|| match cfg!(target_os = "macos") {
            // It gives silence to a program that may not use the microphone.
            true => t!(
                "The device sends no sound, or too little to see. Check the socket. Check the \
                 gain, and the phantom power (48 V) if the microphone needs it, also in the mixer \
                 app of the interface. Moss must be allowed in System Settings → Privacy & \
                 Security → Microphone."
            ),
            false => t!(
                "The device sends no sound, or too little to see. Check the socket. Check the \
                 gain, and the phantom power (48 V) if the microphone needs it, also in the mixer \
                 app of the interface."
            ),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub channels: u32,
    pub sample_rate: f64,
    pub is_default: bool,
}

pub trait Devices {
    fn profile(&self) -> Option<&moss_project_session::Profile> {
        None
    }

    fn read_live(&self, _settings: &mut Settings, _: &App) {}

    fn apply_settings(&self, _settings: &Settings, _: &mut App) -> Result<(), String> {
        Ok(())
    }
    fn output_problem(&self, _: &App) -> Option<String> {
        None
    }
    fn midi_problem(&self) -> Option<&str> {
        None
    }
    /// The system refused real-time priority to the audio of the open project.
    fn realtime_denied(&self, _: &App) -> bool {
        false
    }
    fn outputs(&self) -> Vec<DeviceInfo>;
    fn inputs(&self) -> Vec<DeviceInfo>;
    fn output_latency_ms(&self, cx: &App) -> Option<f64>;
    fn roundtrip_ms(&self, _: &App) -> Option<f64> {
        None
    }
    /// Keep the old configuration on error. Selecting an input must not open it.
    fn apply_audio(&self, audio: &AudioSettings, cx: &mut App) -> Result<(), String>;
    /// The same device was chosen once more.
    fn choose_again(&self, output: bool, cx: &mut App) -> Result<(), String>;
    /// Only stop the test. A recording track may still need the microphone.
    fn test_input(&self, on: bool, cx: &mut App) -> Result<(), String>;
    /// The highest level of each input since the last call.
    fn input_levels(&self, cx: &App) -> Vec<f32>;
    /// What the tested input has delivered. `None` when the test is over, as after its project
    /// was closed.
    fn tested_input(&self, cx: &App) -> Option<TestedInput>;
    fn microphone(&self) -> MicrophoneAccess;
    fn midi_inputs(&self) -> Vec<InputInfo>;
    fn set_midi_disabled(&self, ids: &[InputId]);
}

struct Preferences {
    folder: Option<PathBuf>,
    current: Entity<Settings>,
    devices: Rc<dyn Devices>,
    message: Option<String>,
    opening: bool,
}

impl Global for Preferences {}

/// Call at startup with the same MIDI handle used for playing. Observe the
/// returned entity for recording and collaboration changes, even after close.
pub fn install(folder: PathBuf, devices: Rc<dyn Devices>, cx: &mut App) -> Entity<Settings> {
    let (settings, folder, message) = match Settings::load(&folder) {
        Ok((settings, message)) => (settings, Some(folder), message),
        Err(e) => (
            Settings::default(),
            None,
            Some(t!(
                "Cannot read settings. Check permissions on {folder} and restart Moss. {error}",
                folder = folder.display(),
                error = e
            )),
        ),
    };
    devices.set_midi_disabled(&disabled_ids(&settings));
    let message = match devices.apply_settings(&settings, cx) {
        Ok(()) => message,
        Err(error) => Some(format!(
            "{} {}",
            message.unwrap_or_default(),
            words::say(&error)
        )),
    };
    let current = cx.new(|_| settings);
    cx.set_global(Preferences {
        folder,
        current: current.clone(),
        devices,
        message,
        opening: false,
    });
    current
}

pub(crate) fn move_automation(cx: &App) -> MoveAutomation {
    cx.try_global::<Preferences>()
        .map(|prefs| prefs.current.read(cx).move_automation)
        .unwrap_or_default()
}

/// Applies a change at once and keeps it. Also for commands outside of this window. The error is
/// in English, for [`say`](words::say).
pub fn change_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let prefs = cx.global::<Preferences>();
    let (devices, current) = (prefs.devices.clone(), prefs.current.clone());
    let mut next = current.read(cx).clone();
    // The last click in People, or an agent, may be newer than the last tick.
    devices.read_live(&mut next, cx);
    change(&mut next);
    devices.apply_settings(&next, cx)?;
    current.update(cx, |settings, cx| {
        *settings = next;
        cx.notify();
    });
    save_settings(cx)
}

/// Whether the New Track window shows its Details.
pub fn shows_new_track_details(cx: &App) -> bool {
    let prefs = cx.try_global::<Preferences>();
    prefs.is_some_and(|prefs| prefs.current.read(cx).new_track_details)
}

/// The error is in English, too.
pub fn save_settings(cx: &App) -> Result<(), String> {
    let prefs = cx.global::<Preferences>();
    let Some(folder) = &prefs.folder else {
        return Ok(());
    };
    prefs.current.read(cx).save(folder).map_err(|e| {
        n!(
            "Cannot save settings. Check permissions on {folder}. {error}",
            folder = folder.display(),
            error = e
        )
    })
}

/// What is chosen for calls in the project's window, and for recordings and the keyboard
/// transpose by an agent. Returns whether it is new, and then [`save_settings`] has to follow.
pub fn keep_live_settings(cx: &mut App, preferences: &moss_project_session::Preferences) -> bool {
    let Some(current) = cx.try_global::<Preferences>().map(|it| it.current.clone()) else {
        return false;
    };
    let mut next = current.read(cx).clone();
    next.set_live(preferences);
    if next == *current.read(cx) {
        return false;
    }
    current.update(cx, |settings, cx| {
        *settings = next;
        cx.notify();
    });
    true
}

fn disabled_ids(settings: &Settings) -> Vec<InputId> {
    settings.disabled_midi.keys().copied().collect()
}

pub(crate) fn agent_profile(cx: &App) -> Option<&std::path::Path> {
    let prefs = cx.try_global::<Preferences>()?;
    prefs
        .current
        .read(cx)
        .agents
        .then_some(prefs.folder.as_deref())?
}

pub fn open(cx: &mut App) {
    open_tab(cx, None);
}
pub(crate) fn open_agents(cx: &mut App) {
    open_tab(cx, Some(Tab::Agents));
}
/// Where a server is added and chosen.
pub(crate) fn open_sharing(cx: &mut App) {
    open_tab(cx, Some(Tab::Sharing));
}
fn open_tab(cx: &mut App, tab: Option<Tab>) {
    if let Some(handle) = cx
        .windows()
        .iter()
        .find_map(|w| w.downcast::<SettingsWindow>())
    {
        let _ = handle.update(cx, |view, window, cx| {
            if let Some(tab) = tab {
                view.select(tab, window, cx);
            }
            window.activate_window()
        });
        return;
    }
    // GPUI creates the window asynchronously. Two commands may arrive first.
    let prefs = cx.global_mut::<Preferences>();
    if prefs.opening {
        return;
    }
    prefs.opening = true;
    let options = WindowOptions {
        window_bounds: Some(interface_size::centered(MIN_SIZE, cx)),
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some(t!("Settings").into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        crate::macos::colour_title_bar(window, theme::window());
        cx.new(|cx| {
            let mut view = SettingsWindow::new(window, cx);
            if let Some(tab) = tab {
                view.select(tab, window, cx);
            }
            view
        })
    });
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| cx.global_mut::<Preferences>().opening = false);
        if let Err(e) = result {
            eprintln!("Couldn't open Settings. Try reopening Moss. {e}");
        }
    })
    .detach();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Audio,
    Midi,
    Automation,
    Plugins,
    Agents,
    Sharing,
}

impl Tab {
    const fn height(self) -> f32 {
        match self {
            // Without the row Interface Size.
            Self::General if SIZES.len() == 1 => 432.0,
            Self::General => 520.0,
            Self::Automation => 130.0,
            Self::Audio => 600.0,
            Self::Midi => 416.0,
            Self::Plugins => 504.0,
            Self::Agents => 464.,
            Self::Sharing => 472.,
        }
    }
}

pub(crate) struct SettingsWindow {
    focus: FocusHandle,
    current: Entity<Settings>,
    devices: Rc<dyn Devices>,
    tab: Tab,
    popup: Option<&'static str>,
    name: Entity<TextField>,
    delay: Entity<TextField>,
    adding: bool,
    failed: Option<SavedServer>,
    address: Entity<TextField>,
    key: Entity<TextField>,
    check: Option<Task<()>>,
    server_message: Option<String>,
    plugins: Entity<PluginsTab>,
    message: Option<String>,
    outputs: Vec<DeviceInfo>,
    inputs: Vec<DeviceInfo>,
    latency: Option<f64>,
    roundtrip: Option<f64>,
    output_problem: Option<String>,
    realtime_denied: bool,
    access: MicrophoneAccess,
    testing: bool,
    levels: Vec<f32>,
    input_test: InputTest,
    midi: Vec<InputInfo>,
    flashes: BTreeMap<InputId, u8>,
    _poll: Task<()>,
}

impl SettingsWindow {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let prefs = cx.global::<Preferences>();
        let devices = prefs.devices.clone();
        cx.observe_window_activation(window, |this, _, cx| {
            if this.tab == Tab::Sharing {
                cx.notify();
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if this.testing {
                let _ = this.devices.test_input(false, cx);
            }
        })
        .detach();
        let prefs = cx.global::<Preferences>();
        let current = prefs.current.clone();
        cx.observe(&current, |_, _, cx| cx.notify()).detach();
        let name = current.read(cx).name.clone();
        let delay = current.read(cx).recording_delay.to_string();
        let name = cx.new(|cx| TextField::with_value(name, cx));
        let delay = cx.new(|cx| TextField::with_value(delay, cx));
        let profile = devices.profile();
        let unsaved = profile.is_some_and(|p| p.server_unsaved());
        let address = cx.new(|cx| {
            let mut field = TextField::new(t!("Server link or host:port"), cx);
            field.set_sensitive(true);
            field
        });
        let key = cx.new(|cx| {
            let mut field = TextField::new(t!("Optional"), cx);
            field.set_masked(true);
            field
        });
        for field in [&name, &delay, &address, &key] {
            cx.subscribe_in(
                field,
                window,
                |this, field, event, window, cx| match event {
                    TextFieldEvent::Changed => this.edit(field, cx),
                    TextFieldEvent::Confirmed if field == &this.address || field == &this.key => {
                        this.check_draft(cx)
                    }
                    TextFieldEvent::Confirmed => this.focus.focus(window, cx),
                    TextFieldEvent::Cancelled => this.close(window, cx),
                },
            )
            .detach();
        }
        let poll = cx.spawn(async move |this, cx| {
            let mut tick = 0;
            loop {
                cx.background_executor().timer(POLL).await;
                tick = (tick + 1) % 10;
                if this
                    .update(cx, |this, cx| this.refresh(tick == 0, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            focus,
            devices,
            current,
            name,
            delay,
            adding: false,
            failed: None,
            address,
            key,
            check: None,
            server_message: unsaved.then(|| {
                t!(
                    "Settings not saved. Enter a server address or select This {computer} only.",
                    computer = computer!(Title)
                )
            }),
            plugins: cx.new(PluginsTab::new),
            tab: Tab::General,
            popup: None,
            message: None,
            outputs: Vec::new(),
            inputs: Vec::new(),
            latency: None,
            roundtrip: None,
            output_problem: None,
            realtime_denied: false,
            access: MicrophoneAccess::Unknown,
            testing: false,
            levels: Vec::new(),
            input_test: InputTest::default(),
            midi: Vec::new(),
            flashes: BTreeMap::new(),
            _poll: poll,
        }
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        self.message = (change_settings(cx, change).err()).map(|error| words::say(&error));
        cx.notify();
    }

    fn edit(&mut self, field: &Entity<TextField>, cx: &mut Context<Self>) {
        if field == &self.address || field == &self.key {
            if !self.adding {
                return;
            }
            self.check = None;
            self.failed = None;
            self.server_message = None;
            // Even a partially typed key belongs to the previous address.
            if field == &self.address {
                self.key
                    .update(cx, |field, cx| field.set_value(String::new(), false, cx));
            }
            cx.notify();
            return;
        }
        let text = field.read(cx).text();
        if field == &self.name {
            let name = text.to_owned();
            self.change(cx, |s| s.name = name);
        } else if let Ok(samples) = text.parse::<i32>()
            && DELAYS.contains(&samples)
        {
            self.change(cx, |s| s.recording_delay = samples);
        } else {
            field.update(cx, |field, cx| {
                field.is_wrong = true;
                cx.notify();
            });
            cx.notify();
        }
    }

    fn apply(&mut self, audio: AudioSettings, cx: &mut Context<Self>) {
        let before = &self.current.read(cx).audio;
        if audio == *before {
            return;
        }
        let opens_input =
            audio.input != before.input || audio.buffer_frames != before.buffer_frames;
        match self.devices.clone().apply_audio(&audio, cx) {
            Ok(()) => {
                self.change(cx, |s| {
                    // It is a channel of the device.
                    if s.audio.input != audio.input {
                        s.call_input = None;
                    }
                    s.audio = audio;
                });
                if opens_input {
                    self.begin_test();
                }
                self.refresh(true, cx);
            }
            Err(error) => {
                let error = words::say(&error);
                self.message = Some(t!("Kept the previous audio settings. {error}", error));
                cx.notify();
            }
        }
    }

    /// Nothing differs in the settings, but the device can have been away, and what the system
    /// uses can be another one by now.
    fn choose_again(&mut self, output: bool, cx: &mut Context<Self>) {
        let result = self.devices.clone().choose_again(output, cx);
        if !output && result.is_ok() {
            self.begin_test();
        }
        self.message = result.err().map(|error| words::say(&error));
        self.refresh(true, cx);
        cx.notify();
    }

    /// Forgets what was found, also with another device.
    fn begin_test(&mut self) {
        self.levels.clear();
        self.input_test = InputTest::default();
    }

    fn test(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.testing == on {
            return;
        }
        if on && macos::must_ask_for_microphone() {
            let answer = macos::ask_for_microphone(cx);
            return cx
                .spawn(async move |this, cx| {
                    let access = answer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.access = access;
                        if access == MicrophoneAccess::Granted && this.tab == Tab::Audio {
                            this.test(true, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
        }
        match self.devices.clone().test_input(on, cx) {
            Ok(()) => {
                self.testing = on;
                self.begin_test();
                self.message = None;
            }
            Err(error) => self.message = Some(words::say(&error)),
        }
        self.access = self.devices.microphone();
        // The permission dialog may have completed during test_input.
        if on && self.access == MicrophoneAccess::Denied && self.testing {
            self.test(false, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.test(false, cx);
        window.remove_window();
    }

    fn select(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.popup = None;
        if tab != Tab::Audio {
            self.test(false, cx);
            if self.testing {
                // Keep the Stop Test button available if the device refused.
                cx.notify();
                return;
            }
        }
        if self.tab != tab {
            let mut wanted = size(window.viewport_size().width, px(tab.height()));
            if let Some(largest) = interface_size::room(window, cx) {
                wanted.height = wanted.height.min(largest.height);
            }
            window.resize(wanted);
            self.tab = tab;
        }
        self.refresh(true, cx);
        cx.notify();
    }

    fn refresh(&mut self, slow: bool, cx: &mut Context<Self>) {
        match self.tab {
            Tab::General | Tab::Automation | Tab::Plugins | Tab::Sharing => {}
            Tab::Agents => {
                if slow {
                    cx.notify();
                }
            }
            Tab::Midi => self.refresh_midi(cx),
            Tab::Audio => {
                if slow {
                    self.refresh_devices(cx);
                }
                if self.testing {
                    let Some(input) = self.devices.tested_input(cx) else {
                        self.testing = false;
                        self.begin_test();
                        return cx.notify();
                    };
                    // The device was lost, or opened again.
                    if input.stream != self.input_test.input.stream {
                        self.begin_test();
                        cx.notify();
                    }
                    let mut levels = self.devices.input_levels(cx);
                    for (index, level) in levels.iter_mut().enumerate() {
                        let before = self.levels.get(index).copied().unwrap_or_default();
                        *level = level.clamp(0.0, 1.0).max(before * 0.85);
                        if *level < 0.001 {
                            *level = 0.0;
                        }
                    }
                    let problem = self.input_test.problem();
                    let is_heard = levels.iter().any(|level| *level > 0.0);
                    self.input_test.poll(input, is_heard);
                    if self.levels != levels || self.input_test.problem() != problem {
                        self.levels = levels;
                        cx.notify();
                    }
                }
            }
        }
    }

    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let outputs = self.devices.outputs();
        let inputs = self.devices.inputs();
        let latency = self.devices.output_latency_ms(cx);
        let roundtrip = self.devices.roundtrip_ms(cx);
        let problem = self.devices.output_problem(cx);
        let problem = problem.map(|problem| words::say(&problem));
        let realtime_denied = self.devices.realtime_denied(cx);
        let access = self.devices.microphone();
        if outputs != self.outputs
            || inputs != self.inputs
            || problem != self.output_problem
            || realtime_denied != self.realtime_denied
            || latency != self.latency
            || roundtrip != self.roundtrip
            || access != self.access
        {
            self.outputs = outputs;
            self.inputs = inputs;
            self.latency = latency;
            self.roundtrip = roundtrip;
            self.output_problem = problem;
            self.realtime_denied = realtime_denied;
            self.access = access;
            if access == MicrophoneAccess::Denied {
                self.test(false, cx);
            }
            cx.notify();
        }
    }

    fn refresh_midi(&mut self, cx: &mut Context<Self>) {
        let inputs = self.devices.midi_inputs();
        let lit = self.flashes.len();
        self.flashes.retain(|_, remaining| {
            *remaining -= 1;
            *remaining > 0
        });
        if lit != self.flashes.len() {
            cx.notify();
        }
        if inputs == self.midi {
            return;
        }
        for input in &inputs {
            if input.last_activity.is_some()
                && self
                    .midi
                    .iter()
                    .any(|old| old.id == input.id && old.last_activity != input.last_activity)
            {
                self.flashes.insert(input.id, 4);
            }
            if let Some(name) = self.current.read(cx).disabled_midi.get(&input.id)
                && name != &input.name
            {
                self.change(cx, |s| {
                    s.disabled_midi.insert(input.id, input.name.clone());
                });
            }
        }
        self.midi = inputs;
        cx.notify();
    }

    fn toggle_midi(&mut self, id: InputId, name: String, cx: &mut Context<Self>) {
        self.change(cx, |s| {
            if s.disabled_midi.remove(&id).is_none() {
                s.disabled_midi.insert(id, name);
            }
        });
        self.devices
            .set_midi_disabled(&disabled_ids(self.current.read(cx)));
    }
}

/// A message of a keyboard, for somebody who looks whether it arrives.
fn describe(message: Message) -> String {
    match message {
        Message::NoteOn { key, velocity } => {
            t!("Note {key} ({velocity})", key = key_name(key), velocity)
        }
        Message::NoteOff { key, .. } => t!("Note {key} up", key = key_name(key)),
        Message::PolyPressure { key, pressure } => {
            t!(
                "Pressure on {key} ({pressure})",
                key = key_name(key),
                pressure
            )
        }
        Message::Control { controller, value } => match (controller, value >= 64) {
            (1, _) => t!("Modulation ({value})", value),
            (7, _) => t!("Volume ({value})", value),
            (11, _) => t!("Expression ({value})", value),
            (64, true) => t!("Sustain pedal down ({value})", value),
            (64, false) => t!("Sustain pedal up ({value})", value),
            (66, true) => t!("Sostenuto pedal down ({value})", value),
            (66, false) => t!("Sostenuto pedal up ({value})", value),
            (67, true) => t!("Soft pedal down ({value})", value),
            (67, false) => t!("Soft pedal up ({value})", value),
            _ => t!("Controller {controller} ({value})", controller, value),
        },
        Message::ProgramChange(number) => {
            t!("Program {number}", number = u16::from(number) + 1)
        }
        Message::ChannelPressure(value) => t!("Pressure ({value})", value),
        Message::PitchBend(value) => t!("Pitch bend ({value})", value = format!("{value:+}")),
    }
}

fn section(title: &'static str) -> Div {
    section_with(title, None::<Div>)
}

/// Something at the right end of the title.
fn section_with(title: &'static str, more: Option<impl IntoElement>) -> Div {
    div().flex().flex_col().gap_2().child(
        div()
            .flex()
            .justify_between()
            .text_color(theme::text_dim())
            .text_xs()
            .child(title)
            .children(more)
            .border_b_1()
            .border_color(theme::border())
            .pb_1(),
    )
}

fn row(label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_none().w(px(124.0)).text_right().child(label))
}

fn hint(label: impl Into<gpui::SharedString>) -> Div {
    div()
        .min_w_0()
        .text_xs()
        .text_color(theme::text_dim())
        .child(label.into())
}

fn realtime_note() -> Stateful<Div> {
    let guide = div()
        .id("realtime-guide")
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_xs()
        .text_color(theme::accent())
        .hover(|link| link.underline())
        .child(icon(Icon::Help, 14.0, theme::accent()))
        .child(widgets::text(
            "realtime-guide",
            t!("How to allow real-time audio"),
        ))
        .tooltip(widgets::tip(t!("Opens the guide on GitHub")))
        .on_click(|_, _, cx| cx.open_url(&realtime_guide()));
    div()
        .id("realtime-note")
        .role(gpui::Role::Note)
        .aria_label(REALTIME_NOTE.look_up())
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .child(hint(REALTIME_NOTE.look_up()))
        .child(guide)
}

fn realtime_guide() -> String {
    format!("{}#{REALTIME_SECTION}", crate::updates::page(LINUX_GUIDE))
}

/// Elsewhere `midi_problem` says that there are none yet.
const HAS_MIDI_INPUTS: bool = cfg!(target_os = "macos");

fn no_midi_hint() -> String {
    let key = Command::of::<ToggleMusicalTyping>().key_hint();
    match HAS_MIDI_INPUTS {
        true => t!(
            "Connect a MIDI keyboard and turn it on, or use your computer keyboard ({key}).",
            key
        ),
        false => t!("Use your computer keyboard ({key}).", key),
    }
}

impl SettingsWindow {
    fn general(&self, cx: &Context<Self>) -> Div {
        let selected = self.current.read(cx).color;
        let colors = (0..COLORS).map(|i| {
            let id = format!("color-{i}");
            div()
                .id(gpui::SharedString::from(id.clone()))
                .debug_selector(|| id)
                .cursor_pointer()
                .size(px(28.0))
                .rounded_full()
                .border_2()
                .border_color(if selected == Some(i) {
                    theme::text()
                } else {
                    theme::panel()
                })
                .p(px(3.0))
                .child(div().size_full().rounded_full().bg(theme::track(i).wave))
                .on_click(cx.listener(move |this, _, _, cx| this.change(cx, |s| s.color = Some(i))))
        });
        let updates = widgets::checkbox("updates", self.current.read(cx).update_by_itself)
            .child(t!("Update Moss automatically"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.change(cx, |s| s.update_by_itself = !s.update_by_itself);
            }));
        section(t!("My Info"))
            .child(
                row(t!("Name" as my_info))
                    .mt_2()
                    .child(div().w(px(272.0)).child(self.name.clone())),
            )
            .child(row(t!("Color")).child(div().flex().gap_2().children(colors)))
            .child(row("").child(hint(t!(
                "Only people you share a project with see your name and color. \
                 If you choose none, you get one that nobody else has."
            ))))
            .child(div().h_4())
            .child(section(t!("Language")))
            .child(self.language(cx))
            .child(div().h_4())
            .children(self.interface_size(cx))
            .child(section(t!("Updates")))
            .child(row("").child(updates))
            .child(row("").child(hint(t!(
                "This is Moss {version}. It changes to a new version when you quit.",
                version = updates::Version::current()
            ))))
    }

    /// Nothing where there is only one size.
    fn interface_size(&self, cx: &Context<Self>) -> Option<Div> {
        let offered = interface_size::offered(cx);
        let has_all = offered.len() == SIZES.len();
        let selected = interface_size::running(cx);
        let choices = offered.iter().map(|it| (*it, format!("{it}%"))).collect();
        let menu = self.menu(
            "interface-size",
            choices,
            &selected,
            cx,
            |this, size, cx| {
                this.change(cx, |s| s.interface_size = size);
                // The same one again counts if there was no room for it until now.
                let chosen = this.current.read(cx).interface_size;
                cx.defer(move |cx| interface_size::apply(chosen, cx));
            },
        );
        let row = row("").child(div().w(px(272.0)).child(menu));
        let hint = widgets::text(
            "interface-size-hint",
            t!("Larger sizes need a larger screen."),
        )
        .text_xs()
        .text_color(theme::text_dim());
        (SIZES.len() > 1).then(|| {
            section(t!("Interface Size"))
                .child(row.children((!has_all).then_some(hint)))
                .child(div().h_4())
        })
    }

    /// The names of the languages stay as they are, so that everybody finds the way back.
    fn language(&self, cx: &Context<Self>) -> Div {
        let choice = self.current.read(cx).language.as_deref();
        let next = words::chosen(choice);
        let languages: Vec<_> = words::languages().collect();
        let of_system = languages.iter().find(|(code, _)| *code == words::system());
        let system = of_system.map(|(_, name)| t!("System ({language})", language = name));
        let mut choices = vec![(None, system.unwrap_or_default())];
        choices.extend((languages.iter()).map(|(code, name)| (Some(*code), (*name).to_owned())));
        // Another Moss may know the code. This one goes with the computer then.
        let selected = choice.filter(|it| *it == next).map(|_| next);
        let menu = self.menu("language", choices, &selected, cx, |this, code, cx| {
            let before = this.current.read(cx).language.clone();
            this.change(cx, |s| s.language = code.map(str::to_owned));
            // The next Moss reads the file, so without it there is nothing to promise.
            if this.message.is_some() || cx.global::<Preferences>().folder.is_none() {
                this.current.update(cx, |s, _| s.language = before);
            }
        });
        let row = row("").child(div().w(px(272.0)).child(menu));
        if next == words::running() {
            return row;
        }
        match updates::can_restart(cx) {
            true => row.child(
                widgets::button("restart", t!("Restart"))
                    .on_click(|_, _, cx| cx.defer(application::restart)),
            ),
            false => row.child(
                widgets::text("language-later", t!("Counts from the next start of Moss."))
                    .text_xs()
                    .text_color(theme::text_dim()),
            ),
        }
    }

    fn menu<T: PartialEq + Clone + 'static>(
        &self,
        id: &'static str,
        choices: Vec<(T, String)>,
        selected: &T,
        cx: &Context<Self>,
        change: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Div {
        widgets::popup(
            id,
            choices,
            selected,
            self.popup == Some(id),
            None,
            cx.listener(move |this, choice: &Option<T>, window, cx| {
                this.focus.focus(window, cx);
                this.popup = if this.popup.is_some() { None } else { Some(id) };
                if let Some(choice) = choice {
                    change(this, choice.clone(), cx);
                }
                cx.notify();
            }),
        )
    }

    fn device_row(&self, output: bool, cx: &Context<Self>) -> Div {
        let audio = &self.current.read(cx).audio;
        let (label, id, devices, selected) = if output {
            (t!("Output Device"), "output", &self.outputs, &audio.output)
        } else {
            (t!("Input Device"), "input", &self.inputs, &audio.input)
        };
        let default = devices.iter().find(|d| d.is_default);
        let system = default.map_or_else(
            || t!("System Setting").into(),
            |d| t!("System Setting ({name})", name = d.name),
        );
        let mut choices = vec![(None, system)];
        choices.extend(devices.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
        let device = match selected {
            Some(id) => devices.iter().find(|d| &d.id == id),
            None => default,
        };
        let menu = self.menu(id, choices, selected, cx, move |this, value, cx| {
            let mut audio = this.current.read(cx).audio.clone();
            if value == *(if output { &audio.output } else { &audio.input }) {
                return this.choose_again(output, cx);
            }
            if output {
                audio.output = value;
            } else {
                audio.input = value;
                audio.input_channel = 0;
                audio.input_is_stereo = false;
            }
            this.apply(audio, cx);
        });
        let mut details = Vec::new();
        if let Some(device) = device
            && device.sample_rate > 0.0
        {
            details.push(format!("{} kHz", device.sample_rate / 1000.0));
        }
        if output
            && self.roundtrip.is_none()
            && let Some(ms) = self.latency
        {
            details.push(format!("{ms:.1} ms"));
        }
        let details = gpui::SharedString::from(details.join(" · "));
        let hint = hint(details.clone());
        #[cfg(feature = "drive")]
        let hint = match output {
            true => hint,
            false => widgets::findable(hint.relative(), "input-details", details),
        };
        row(label).child(div().w(px(320.0)).child(menu)).child(hint)
    }

    fn input_test(&self, cx: &Context<Self>) -> Div {
        if self.access == MicrophoneAccess::Denied {
            return row("").child(
                div()
                    .debug_selector(|| "mic-denied".into())
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child(hint(t!(
                        "Allow Moss in System Settings → Privacy & Security → Microphone."
                    )))
                    .child(
                        widgets::button("privacy", t!("Open System Settings…"))
                            .on_click(|_, _, cx| cx.open_url(PRIVACY)),
                    ),
            );
        }
        let label = if self.testing {
            t!("Stop Test")
        } else {
            t!("Test Input")
        };
        row("")
            .child(
                widgets::toggle("test-input", label, self.testing)
                    .w(px(98.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.test(!this.testing, cx);
                        cx.notify();
                    })),
            )
            .child(self.input_meters(cx))
    }

    /// One for each input, so that everybody finds the number of theirs.
    fn input_meters(&self, cx: &Context<Self>) -> Stateful<Div> {
        // A device can open with fewer channels than it names.
        let channels = match self.levels.len() {
            0 => self.input_channels(cx).into(),
            opened => opened,
        };
        let meter = |index: usize| {
            let level = self.levels.get(index).copied().unwrap_or_default();
            let color = match level >= 0.99 {
                true => theme::alarm(),
                false => theme::accent(),
            };
            let bar = div()
                .relative()
                .w(px(6.0))
                .h(px(22.0))
                .rounded_sm()
                .overflow_hidden()
                .bg(theme::lcd())
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .w_full()
                        .h(relative(level.sqrt()))
                        .bg(color),
                );
            #[cfg(feature = "drive")]
            let bar = widgets::findable(bar, format!("input-meter-{index}"), format!("{level:.2}"));
            div()
                .debug_selector(|| format!("input-meter-{index}"))
                .w(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .child(bar)
                .child(
                    div()
                        .text_size(px(10.0))
                        .line_height(px(13.0))
                        .text_color(theme::text_dim())
                        .child((index + 1).to_string()),
                )
        };
        div()
            .id("input-meters")
            .debug_selector(|| "input-meters".into())
            .w(px(324.0))
            .max_h(px(INPUT_METERS))
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .gap_y(px(2.0))
            .children((0..channels).map(meter))
    }

    /// Of the chosen device, and 1 if it is not there now.
    fn input_channels(&self, cx: &Context<Self>) -> u16 {
        let chosen = &self.current.read(cx).audio.input;
        let device = self.inputs.iter().find(|device| match chosen {
            Some(id) => device.id == *id,
            None => device.is_default,
        });
        device.map_or(1, |device| device.channels.try_into().unwrap_or(u16::MAX))
    }

    fn audio(&self, cx: &Context<Self>) -> Div {
        let settings = self.current.read(cx);
        let sizes = BUFFER_SIZES.map(|n| (n, t!("{n} Samples", n))).into();
        let buffer = self.menu(
            "buffer",
            sizes,
            &settings.audio.buffer_frames,
            cx,
            |this, n, cx| {
                let mut audio = this.current.read(cx).audio.clone();
                audio.buffer_frames = n;
                this.apply(audio, cx);
            },
        );
        let (single, pairs) = InputChannels::choices(self.input_channels(cx));
        let inputs = single.into_iter().chain(pairs);
        let input = self.menu(
            "default-input",
            inputs.map(|input| (input, input_name(input))).collect(),
            &settings.audio.default_input(),
            cx,
            |this, input, cx| {
                let mut audio = this.current.read(cx).audio.clone();
                audio.input_channel = input.first;
                audio.input_is_stereo = input.stereo;
                this.apply(audio, cx);
            },
        );
        let (single, pairs) = InputChannels::choices(self.input_channels(cx));
        let mut calls = vec![(None, t!("Default Input").to_owned())];
        calls.extend((single.into_iter().chain(pairs)).map(|it| (Some(it), input_name(it))));
        let call_input = self.menu(
            "call-input",
            calls,
            &settings.call_input,
            cx,
            |this, input, cx| this.change(cx, |s| s.call_input = input),
        );
        let mut grids = vec![(None, t!("Off").into())];
        for n in [4, 8, 16, 32] {
            grids.push((
                Some(moss_project_model::TICKS_PER_WHOLE / n),
                format!("1/{n}"),
            ));
        }
        let quantize = self.menu(
            "input-quantize",
            grids,
            &settings.input_quantize,
            cx,
            |this, grid, cx| this.change(cx, |s| s.input_quantize = grid),
        );
        let bars = [0, 1, 2].map(|bars| match bars {
            0 => (bars, t!("Off").into()),
            _ => (bars, t!(bars, "{n} Bar" | "{n} Bars")),
        });
        let count_in = self.menu(
            "count-in",
            bars.into(),
            &settings.count_in_bars,
            cx,
            |this, n, cx| this.change(cx, |s| s.count_in_bars = n),
        );
        let monitoring = widgets::checkbox("software-monitoring", settings.software_monitoring)
            .child(t!("Software Monitoring"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.change(cx, |s| s.software_monitoring = !s.software_monitoring);
            }));
        let trip = self.roundtrip.zip(self.latency).map(|(ms, output)| {
            row("").child(hint(t!(
                "Roundtrip {total} ms ({output} ms output)",
                total = format!("{ms:.1}"),
                output = format!("{output:.1}")
            )))
        });
        let click = widgets::checkbox("metronome", settings.metronome_while_recording)
            .child(t!("Metronome while recording"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.change(cx, |s| {
                    s.metronome_while_recording = !s.metronome_while_recording;
                })
            }));
        let delay = row(t!("Recording Delay"))
            .child(
                div()
                    .w(px(88.0))
                    .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                        if !this.delay.focus_handle(cx).is_focused(window) {
                            // Select the number for replacement, including its sign.
                            let value = this.current.read(cx).recording_delay.to_string();
                            this.delay.update(cx, |field, cx| {
                                *field = TextField::with_value(value, cx);
                                field.focus_handle(cx).focus(window, cx);
                                cx.notify();
                            });
                            cx.stop_propagation();
                        }
                    }))
                    .child(self.delay.clone()),
            )
            .child(hint(t!("samples")))
            .when(self.delay.read(cx).is_wrong, |row| {
                row.child(hint(t!("Enter −5000 to 5000.")).text_color(theme::alarm()))
            });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                section(t!("Devices"))
                    .child(self.device_row(true, cx))
                    .child(self.device_row(false, cx))
                    .child(self.input_test(cx))
                    .children(self.input_test.problem().map(|problem| {
                        row("").child(
                            widgets::text("input-quiet", problem)
                                .id("input-quiet")
                                .role(gpui::Role::Note)
                                .aria_label(problem)
                                .text_xs()
                                .text_color(theme::text_dim()),
                        )
                    }))
                    .child(
                        row(t!("Default Input"))
                            .child(div().w(px(150.)).child(input))
                            .child(hint(t!("Tracks choose their own in the channel strip."))),
                    )
                    .child(
                        row(t!("Call Input"))
                            .child(div().w(px(150.)).child(call_input))
                            .child(hint(t!("Your voice, in shared projects."))),
                    )
                    .child(row(t!("I/O Buffer Size")).child(div().w(px(150.0)).child(buffer)))
                    .children(trip)
                    .child(row("").child(monitoring))
                    .when(self.realtime_denied, |section| {
                        section.child(row("").child(realtime_note()))
                    }),
            )
            .child(
                section(t!("Recording"))
                    .child(row(t!("Count-in")).child(div().w(px(150.0)).child(count_in)))
                    .child(row(t!("MIDI Quantize")).child(div().w(px(150.)).child(quantize)))
                    .child(row("").child(click))
                    .child(delay),
            )
    }

    fn automation(&self, cx: &Context<Self>) -> Div {
        let selected = self.current.read(cx).move_automation;
        let choices = MoveAutomation::ALL.map(|it| (it, it.label().look_up().to_owned()));
        let menu = self.menu(
            "move-automation",
            choices.into(),
            &selected,
            cx,
            |this, it, cx| this.change(cx, |s| s.move_automation = it),
        );
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap_3()
            .child(t!("Move track automation with regions"))
            .child(
                div()
                    .id("automation-choice")
                    .debug_selector(|| format!("move-automation-{}", selected.label().0))
                    .w(px(150.))
                    .child(menu),
            )
    }

    fn midi(&self, cx: &Context<Self>) -> Div {
        let disabled = &self.current.read(cx).disabled_midi;
        let mut list = div()
            .id("midi-inputs")
            .flex()
            .flex_col()
            .max_h(px(260.0))
            .overflow_y_scroll();
        for input in &self.midi {
            let id = input.id;
            let name = input.name.clone();
            let lit = input.online && self.flashes.contains_key(&id);
            let state = match input.last_message {
                _ if !input.online => t!("Offline").into(),
                Some(message) => describe(message),
                None => input.manufacturer.clone(),
            };
            let line = widgets::checkbox(format!("midi-{id}"), !disabled.contains_key(&id))
                .flex_none()
                .h(px(34.0))
                .px_2()
                .rounded_md()
                .hover(|s| s.bg(theme::lane()))
                .child(div().flex_1().truncate().child(input.name.clone()))
                .child(hint(state).w(px(188.0)).truncate())
                .child(div().size(px(9.0)).rounded_full().bg(if lit {
                    theme::accent()
                } else {
                    theme::control()
                }))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_midi(id, name.clone(), cx)),
                );
            list = list.child(line);
            if let Some(error) = input.error {
                list = list.child(hint(words::say(&error.to_string())).text_color(theme::cycle()));
            }
        }
        let transpose = musical_typing::transpose_control(
            self.current.read(cx).keyboard_transpose,
            cx.listener(|this, semitones: &i8, _, cx| {
                this.change(cx, |s| s.keyboard_transpose = *semitones);
            }),
        );
        let keyboard = section(t!("Keyboard"))
            .child(row(t!("Keyboard Transpose")).child(transpose))
            .child(row("").child(hint(t!(
                "Moves what you play on MIDI keyboards and with Musical Typing. You hear and \
                 record the new notes."
            ))));
        let inputs = section(t!("Inputs"))
            .children(
                self.devices
                    .midi_problem()
                    .map(|s| hint(words::say(s)).text_color(theme::cycle())),
            )
            .child(list)
            .when(!self.midi.iter().any(|input| input.online), |section| {
                let none = div().py_4().debug_selector(|| "no-midi".into());
                section.child(none.child(no_midi_hint()))
            })
            .when(HAS_MIDI_INPUTS, |section| {
                section.child(hint(t!(
                    "New keyboards are used automatically. Press a key or a pedal to see whether \
                     it arrives here."
                )))
            });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(keyboard)
            .child(inputs)
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = widgets::tabs(
            &[
                (Tab::General, n!("General").0),
                (Tab::Audio, n!("Audio").0),
                (Tab::Midi, n!("MIDI").0),
                (Tab::Automation, n!("Automation").0),
                (Tab::Plugins, n!("Plug-ins").0),
                (Tab::Agents, n!("Agents").0),
                (Tab::Sharing, n!("Sharing").0),
            ],
            self.tab,
            cx.listener(|this, tab, window, cx| this.select(*tab, window, cx)),
        );
        let contents = match self.tab {
            Tab::General => self.general(cx),
            Tab::Audio => self.audio(cx),
            Tab::Midi => self.midi(cx),
            Tab::Automation => self.automation(cx),
            Tab::Plugins => div().child(self.plugins.clone()),
            Tab::Agents => self.agents(cx),
            Tab::Sharing => self.sharing(cx),
        };
        let notice = cx
            .global::<Preferences>()
            .message
            .iter()
            .chain(self.message.iter())
            .chain(
                self.output_problem
                    .iter()
                    .filter(|_| self.tab == Tab::Audio),
            );
        div()
            .map(widgets::without_menu_key)
            .track_focus(&self.focus)
            .on_action(|_: &crate::commands::Settings, window, _| window.activate_window())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && widgets::is_held(event, cx) {
                    return cx.stop_propagation();
                }
                if key.key == "escape" && this.tab == Tab::Plugins {
                    if this.plugins.read(cx).has_menu() {
                        return;
                    }
                    if this.plugins.update(cx, |tab, cx| tab.close_list(cx)) {
                        return cx.stop_propagation();
                    }
                }
                if key.key == "escape" || (as_mac(key.modifiers).platform && key.key == "w") {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .font(widgets::font())
            .text_size(px(13.0))
            .text_color(theme::text())
            .child(
                div()
                    .flex_none()
                    .py_3()
                    .bg(theme::window())
                    .border_b_1()
                    .border_color(theme::border())
                    .child(tabs),
            )
            .child(
                div()
                    .id("settings-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .py_4()
                    .child(contents),
            )
            // Below what scrolls, so that nobody has to look for it.
            .children(notice.map(|s| {
                let problem = widgets::text("settings-problem", s.clone());
                let problem = problem.flex_none().px_6().py_3().border_t_1();
                problem
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::cycle())
            }))
    }
}

#[cfg(any(test, feature = "capture"))]
mod fixtures {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct Fake {
        pub profile: Option<moss_project_session::Profile>,
        pub audio: RefCell<AudioSettings>,
        /// Whether it was the output each time.
        pub chosen_again: RefCell<Vec<bool>>,
        pub tests: RefCell<Vec<bool>>,
        pub levels: RefCell<Option<Vec<f32>>>,
        pub tested: Cell<TestedInput>,
        /// The device delivers no more buffers.
        pub stalled: Cell<bool>,
        /// The project with the test is closed.
        pub is_closed: Cell<bool>,
        pub input_channels: Option<u32>,
        pub denied: Cell<bool>,
        /// No audio device can be opened.
        pub refuses: Cell<bool>,
        /// The open project does not take a new setting.
        pub settings_refused: Cell<bool>,
        pub realtime_denied: Cell<bool>,
        pub inputs: RefCell<Vec<InputInfo>>,
        pub disabled: RefCell<Vec<InputId>>,
    }

    fn device(id: &str, name: &str, is_default: bool) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            channels: 2,
            sample_rate: 48_000.0,
            is_default,
        }
    }

    pub fn keyboard() -> InputInfo {
        InputInfo {
            id: -7,
            name: "Stage Keys".into(),
            manufacturer: "Studio".into(),
            enabled: true,
            online: true,
            last_activity: None,
            last_message: None,
            error: None,
        }
    }

    impl Devices for Fake {
        fn profile(&self) -> Option<&moss_project_session::Profile> {
            self.profile.as_ref()
        }
        fn apply_settings(&self, _: &Settings, _: &mut App) -> Result<(), String> {
            match self.settings_refused.get() {
                true => Err("Reconnect the USB interface.".into()),
                false => Ok(()),
            }
        }
        fn outputs(&self) -> Vec<DeviceInfo> {
            vec![
                device("one", "MacBook Pro Speakers", true),
                device("two", "USB Interface", false),
            ]
        }

        fn inputs(&self) -> Vec<DeviceInfo> {
            let mut mic = device("mic", "MacBook Pro Microphone", true);
            mic.channels = self.input_channels.unwrap_or(mic.channels);
            vec![mic]
        }

        fn output_latency_ms(&self, _: &App) -> Option<f64> {
            Some(4.8)
        }

        fn realtime_denied(&self, _: &App) -> bool {
            self.realtime_denied.get()
        }

        fn apply_audio(&self, audio: &AudioSettings, _: &mut App) -> Result<(), String> {
            if audio.output.as_deref() == Some("two") || self.refuses.get() {
                return Err("Reconnect the USB interface.".into());
            }
            self.audio.replace(audio.clone());
            Ok(())
        }

        fn choose_again(&self, output: bool, _: &mut App) -> Result<(), String> {
            self.chosen_again.borrow_mut().push(output);
            match self.refuses.get() {
                true => Err("Reconnect the USB interface.".into()),
                false => Ok(()),
            }
        }

        fn test_input(&self, on: bool, _: &mut App) -> Result<(), String> {
            self.tests.borrow_mut().push(on);
            Ok(())
        }

        fn input_levels(&self, _: &App) -> Vec<f32> {
            self.levels.borrow().clone().unwrap_or_else(|| vec![0.64])
        }

        fn tested_input(&self, _: &App) -> Option<TestedInput> {
            let mut tested = self.tested.get();
            tested.buffers += u64::from(!self.stalled.get());
            self.tested.set(tested);
            (!self.is_closed.get()).then_some(tested)
        }

        fn microphone(&self) -> MicrophoneAccess {
            if self.denied.get() {
                MicrophoneAccess::Denied
            } else {
                MicrophoneAccess::Unknown
            }
        }

        fn midi_inputs(&self) -> Vec<InputInfo> {
            self.inputs.borrow().clone()
        }

        fn set_midi_disabled(&self, ids: &[InputId]) {
            self.disabled.replace(ids.to_vec());
        }
    }
}

/// MOSS_CAPTURE_SETTINGS=audio moss --mute --capture /path/to/audio.png 0
/// Use a test window and fake devices before startup can open any hardware.
#[cfg(feature = "capture")]
pub fn capture(args: &crate::args::Args, tab: &str) -> std::process::ExitCode {
    use std::process::ExitCode;
    let Some((path, _)) = &args.capture else {
        eprintln!("Supply --mute --capture PATH 0 to capture Settings.");
        return ExitCode::FAILURE;
    };
    if !args.mute {
        eprintln!("Supply --mute to capture Settings.");
        return ExitCode::FAILURE;
    }
    let folder = std::env::temp_dir().join(format!("moss-sharing-preview-{}", std::process::id()));
    let profile = if tab.starts_with("sharing") {
        let prepare = || -> Result<_, moss_project_session::SessionError> {
            std::fs::create_dir(&folder).map_err(|e| {
                moss_project_session::SessionError::Io("Cannot create the preview folder", e)
            })?;
            let (profile, _) = moss_project_session::Profile::open(&folder)?;
            if matches!(tab, "sharing" | "sharing-form") {
                profile.set_server("studio.moss.test:8443", &"ab".repeat(32))?;
                profile.add_server(SavedServer::parse("band.moss.test:443", &"cd".repeat(32))?)?;
            }
            Ok(profile)
        };
        match prepare() {
            Ok(profile) => Some(profile),
            Err(error) => {
                eprintln!("Cannot prepare Sharing. {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let silence = match tab {
        "audio-nothing" => Some(false),
        "audio-silence" => Some(true),
        _ => None,
    };
    let devices = Rc::new(fixtures::Fake {
        profile,
        input_channels: silence.map(|_| 12),
        ..Default::default()
    });
    if let Some(silence) = silence {
        devices.levels.replace(Some(vec![0.0; 12]));
        devices.stalled.set(!silence);
    }
    devices.inputs.borrow_mut().push(fixtures::keyboard());
    devices.denied.set(tab == "denied");
    let empty = tab == "library-empty";
    let (form, added) = (tab.ends_with("-form"), tab == "sharing-added");
    let width = if tab == "library-narrow" {
        520.0
    } else {
        WIDTH
    };
    let tab = match tab {
        "library" | "library-empty" | "library-narrow" => Tab::Plugins,
        "general" => Tab::General,
        "agents" => Tab::Agents,
        _ if tab.starts_with("sharing") => Tab::Sharing,
        "midi" => Tab::Midi,
        "automation" => Tab::Automation,
        _ => Tab::Audio,
    };
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    if tab == Tab::Plugins
        && let Err(e) = cx.update(|cx| crate::settings::plugins_tab::preview::install(empty, cx))
    {
        eprintln!("Cannot prepare the plug-in preview. {e}");
        return ExitCode::FAILURE;
    }
    let result = cx
        .open_window(size(px(width), px(tab.height())), |window, cx| {
            let current = cx.new(|_| {
                let mut settings = Settings::default();
                settings.name = "Sam".into();
                settings
            });
            cx.set_global(Preferences {
                current,
                devices,
                folder: None,
                message: None,
                opening: false,
            });
            cx.new(|cx| {
                let mut view = SettingsWindow::new(window, cx);
                view.tab = tab;
                view.adding = form;
                if added && let Ok(server) = SavedServer::parse("studio.moss.test:8443", "") {
                    view.save_server(server, cx);
                }
                view.refresh(true, cx);
                if silence.is_some() {
                    view.testing = true;
                    for _ in 0..=QUIET {
                        view.refresh(false, cx);
                    }
                }
                view
            })
        })
        .and_then(|window| {
            cx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                window.render_to_image()
            })?
        });
    if tab == Tab::Sharing {
        let _ = std::fs::remove_dir_all(folder);
    }
    match result.and_then(|image| Ok(image.save(path)?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Cannot capture Settings. {e}");
            ExitCode::FAILURE
        }
    }
}

const CLAUDE_COMMAND: &str = "claude mcp add --scope user --transport stdio moss --";

fn quoted(path: &std::path::Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
impl SettingsWindow {
    fn reset_server_form(&mut self, cx: &mut Context<Self>) {
        self.adding = false;
        self.check = None;
        self.failed = None;
        self.server_message = None;
        for field in [&self.address, &self.key] {
            field.update(cx, |field, cx| field.set_value(String::new(), false, cx));
        }
        cx.notify();
    }

    fn save_server(&mut self, server: SavedServer, cx: &mut Context<Self>) {
        let Some(profile) = self.devices.profile() else {
            return;
        };
        let address = server.address().to_string();
        match profile.add_server(server) {
            Ok(()) => {
                let is_chosen = profile.server_address() == address;
                self.reset_server_form(cx);
                self.server_message = Some(match is_chosen {
                    true => t!(
                        "Added {address}. To share a project, click Share in the project window.",
                        address
                    ),
                    false => t!("Added {address}. To use it, choose it above.", address),
                });
            }
            Err(error) => {
                let error = words::say(&error.to_string());
                self.server_message = Some(t!("Settings not saved. {error}", error));
            }
        }
        cx.notify();
    }

    fn check_draft(&mut self, cx: &mut Context<Self>) {
        let address = self.address.read(cx).text();
        let key = self.key.read(cx).text();
        // Settings normally requires TLS. Hidden tests use the same checked
        // loopback address as a server link, with a separate key field.
        #[cfg(feature = "drive")]
        let link = (cx.has_global::<crate::drive::Hidden>()
            && address
                .parse::<std::net::SocketAddrV4>()
                .is_ok_and(|a| *a.ip() == std::net::Ipv4Addr::LOCALHOST))
        .then(|| format!("moss+server://{address}/{key}"));
        #[cfg(feature = "drive")]
        let address = link.as_deref().unwrap_or(address);
        let result = SavedServer::parse(address, key);
        match result {
            Ok(server) => self.check_server(server, true, cx),
            Err(error) => {
                self.server_message = Some(words::say(&error.to_string()));
                cx.notify();
            }
        }
    }

    fn check_server(&mut self, server: SavedServer, add: bool, cx: &mut Context<Self>) {
        let Some(profile) = self.devices.profile() else {
            return;
        };
        let tls = profile.tls_options();
        self.failed = None;
        self.server_message = Some(t!("Checking {address}…", address = server.address()));
        self.check = Some(cx.spawn(async move |this, cx| {
            let (server, result) = cx
                .background_spawn(async move {
                    let result = server.check(&tls);
                    (server, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.check = None;
                match result {
                    Ok(()) => {
                        let message = t!("Connected to {address}.", address = server.address());
                        if add {
                            return this.save_server(server, cx);
                        }
                        this.server_message = Some(message);
                    }
                    Err(error) => {
                        this.server_message = Some(words::say(&error.to_string()));
                        if add {
                            this.failed = Some(server);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn server_form(&self, cx: &Context<Self>) -> Div {
        let link = self
            .address
            .read(cx)
            .text()
            .trim()
            .starts_with("moss+server://");
        let mut form = div().flex().flex_col().gap_2().py_1().child(
            row(t!("Link or Address")).child(
                div()
                    .debug_selector(|| "server-address".into())
                    .w(px(344.))
                    .child(self.address.clone()),
            ),
        );
        if !link {
            form = form
                .child(
                    row(t!("Key" as server_key))
                        .child(
                            widgets::findable(div().relative(), "server-key", "")
                                .debug_selector(|| "server-key".into())
                                .w(px(344.))
                                .child(self.key.clone()),
                        )
                        .child(widgets::button("paste-server-key", t!("Paste")).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(text) =
                                    cx.read_from_clipboard().and_then(|item| item.text())
                                {
                                    this.key.update(cx, |field, cx| {
                                        field.set_value(text.trim().to_owned(), true, cx)
                                    });
                                }
                            }),
                        )),
                )
                .child(row("").child(hint(t!(
                    "Leave the key empty if the server doesn’t need one."
                ))));
        }
        form.child(
            row("")
                .child(
                    widgets::button("cancel-server", t!("Cancel")).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.reset_server_form(cx);
                        },
                    )),
                )
                .when(self.check.is_none(), |row| {
                    row.child(
                        widgets::primary("check-server", t!("Check & Add"))
                            .on_click(cx.listener(|this, _, _, cx| this.check_draft(cx))),
                    )
                })
                .when(self.failed.is_some(), |row| {
                    row.child(widgets::button("add-anyway", t!("Add Anyway")).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(server) = this.failed.clone() {
                                this.save_server(server, cx);
                            }
                        }),
                    ))
                }),
        )
    }

    fn server_row(&self, i: usize, server: SavedServer, cx: &Context<Self>) -> Div {
        let address = server.address().to_string();
        let check = server.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .py_1()
            .child(
                widgets::text("saved-server", address.clone())
                    .flex_1()
                    .truncate(),
            )
            .children(server.link().map(|link| {
                widgets::button(format!("copy-link-{i}"), t!("Copy Link"))
                    .tooltip(widgets::tip(LINK_HINT.look_up()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.to_string()));
                        this.server_message = Some(t!("Server link copied.").into());
                        cx.notify();
                    }))
            }))
            .child(
                widgets::button(format!("check-server-{i}"), t!("Check")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.check_server(check.clone(), false, cx);
                    },
                )),
            )
            .child(
                widgets::button(format!("remove-server-{i}"), t!("Remove")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(profile) = this.devices.profile() {
                            this.check = None;
                            this.server_message = (profile.remove_server(&address).err())
                                .map(|error| words::say(&error.to_string()));
                            cx.notify();
                        }
                    },
                )),
            )
    }

    fn sharing(&self, cx: &Context<Self>) -> Div {
        let Some(profile) = self.devices.profile() else {
            return hint(t!("Open a Moss profile to change sharing settings."));
        };
        let servers = profile.servers();
        let only_here = t!("This {computer} only", computer = computer!(Title));
        let mut choices = vec![(String::new(), only_here)];
        choices.extend(servers.iter().map(|s| {
            let address = s.address().to_string();
            (address.clone(), address)
        }));
        // Without a server, there is nothing to choose.
        let menu = (!servers.is_empty() || profile.server_unsaved()).then(|| {
            let menu = self.menu(
                "share-through",
                choices,
                &profile.server_address(),
                cx,
                |this, address, cx| {
                    if let Some(profile) = this.devices.profile() {
                        this.server_message = (profile.choose_server(&address).err())
                            .map(|error| words::say(&error.to_string()));
                        cx.notify();
                    }
                },
            );
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(t!("Share projects through"))
                        .child(div().w(px(332.)).child(menu)),
                )
                .child(hint(t!(
                    "A project that is on a server stays there, even if you remove the server \
                     here. One that is shared on this {computer} can move: click Share in its \
                     window.",
                    computer = computer!()
                )))
        });
        let keyed = servers.iter().any(|s| s.link().is_some());
        let is_empty = servers.is_empty();
        let rows = servers
            .into_iter()
            .enumerate()
            .map(|(i, server)| self.server_row(i, server, cx));
        let guide = div()
            .id("server-guide")
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_color(theme::accent())
            .hover(|link| link.underline())
            .child(icon(Icon::Help, 14.0, theme::accent()))
            .child(widgets::text(
                "server-guide",
                t!("How to set up a sharing server"),
            ))
            .tooltip(widgets::tip(t!("Opens the guide on GitHub")))
            .on_click(|_, _, cx| cx.open_url(&crate::updates::page(SERVER_GUIDE)));
        let own =
            section_with(t!("Your Servers"), Some(guide))
                .when(!self.adding, |page| {
                    page.child(hint(t!(
                        "A sharing server keeps a copy of the projects that you share, so that \
                         people on other computers can work on them with you."
                    )))
                })
                .when(is_empty && !self.adding, |page| {
                    page.child(hint(t!(
                        "You can run one on a computer that stays on, also on this {computer}. Or \
                         add the link of a server that somebody has sent you.",
                        computer = computer!()
                    )))
                })
                .when(self.adding, |page| page.child(self.server_form(cx)))
                .children(
                    self.server_message
                        .clone()
                        .map(|message| hint(message).text_color(theme::text())),
                )
                .children(rows)
                .when(keyed && !self.adding, |page| {
                    page.child(hint(LINK_HINT.look_up()))
                })
                .when(!self.adding, |page| {
                    let add = match is_empty {
                        true => widgets::primary("add-server", t!("Add Server…")),
                        false => widgets::button("add-server", t!("Add Server…")),
                    };
                    page.child(div().flex().child(add.on_click(cx.listener(
                        |this, _, window, cx| {
                            this.reset_server_form(cx);
                            this.adding = true;
                            this.address.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        },
                    ))))
                });
        let moss = section(t!("Moss Server")).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_color(theme::text_dim())
                .child(t!("Share without a server of your own."))
                .child(hint(t!("Coming soon"))),
        );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .children(menu)
            .child(own)
            .child(moss)
    }

    fn agents(&self, cx: &Context<Self>) -> Div {
        let on = self.current.read(cx).agents;
        let status = cx
            .try_global::<crate::agents::Status>()
            .cloned()
            .unwrap_or_default();
        let toggle = widgets::checkbox("allow-agents", on)
            .child(t!(
                "Let agents on this {computer} work in Moss",
                computer = computer!()
            ))
            .on_click(cx.listener(|this, _, _, cx| this.change(cx, |s| s.agents = !s.agents)));
        let mut page = section(t!("Project Access"))
            .child(toggle)
            .child(hint(t!(
                "Moss asks once per client name in this project. Undo agent edits in History."
            )))
            .when(status.declined_plugins, |page| {
                page.child(
                    widgets::button(
                        "retry-plugins",
                        t!("Allow declined plug-in requests to ask again"),
                    )
                    .on_click(|_, _, cx| {
                        if let Some(w) = crate::application::project(cx).cloned() {
                            w.update(cx, |w, cx| w.agents.plugins.retry(cx))
                        }
                    }),
                )
            })
            .child(section(t!("Connect a Client")).mt_3())
            .child(hint(t!(
                "Run one command in Terminal, then restart the client."
            )));
        if let Ok(path) = std::env::current_exe() {
            let profile = cx
                .global::<Preferences>()
                .folder
                .as_deref()
                .map(|p| format!(" --profile {}", quoted(p)))
                .unwrap_or_default();
            for (client, prefix, id) in [
                ("Claude Code", CLAUDE_COMMAND, "claude"),
                ("Codex", "codex mcp add moss --", "codex"),
            ] {
                let command = format!("{prefix} {} mcp{profile}", quoted(&path));
                page = page.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_1()
                        .child(div().w(px(90.)).flex_none().child(client))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme::text_dim())
                                .text_ellipsis()
                                .child(command.clone()),
                        )
                        .child(
                            widgets::button(format!("copy-{id}"), t!("Copy"))
                                .tooltip(widgets::tip(command.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        command.clone(),
                                    ));
                                    this.message =
                                        Some(t!("Copied the command for {client}.", client));
                                    cx.notify();
                                })),
                        ),
                );
            }
        } else {
            page = page.child(hint(t!("Reopen Moss to find its path.")));
        }
        page = page.child(section(t!("Connected Now")).mt_3());
        if let Some(reason) = status.problem {
            page = page.child(hint(reason));
        }
        if status.connected.is_empty() {
            page = page.child(hint(t!("No agents connected.")));
        }
        for (id, name) in status.connected {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(widgets::text("agent-name", name))
                    .child(
                        widgets::button(format!("disconnect-{id}"), t!("Disconnect")).on_click(
                            cx.listener(move |_, _, _, cx| {
                                crate::agents::access(cx, id, false);
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{Fake, keyboard};
    use super::*;
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_a_mac_is_told_to_connect_a_midi_keyboard() {
        let hint = match std::env::consts::OS {
            "macos" => {
                "Connect a MIDI keyboard and turn it on, or use your computer keyboard (⌘K)."
            }
            _ => "Use your computer keyboard (Ctrl+K).",
        };
        assert_eq!(no_midi_hint(), hint);
    }

    #[gpui::test]
    fn command_w_closes_the_window(cx: &mut TestAppContext) {
        let rig = Rig::new(cx);
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-w"));
        assert!(rig.cx.windows().is_empty());
    }

    /// Without that, a second press within a second would count as a held key.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn the_settings_hear_that_a_key_comes_up(cx: &mut TestAppContext) {
        let rig = Rig::new(cx);
        rig.cx.update(|_, cx| crate::app_menu::pretend_x11(cx));
        let is_held = |cx: &VisualTestContext| cx.read(|cx| cx.global::<widgets::Repeats>().0);
        for _ in 0..2 {
            rig.cx.simulate_keystrokes("enter");
            assert!(!is_held(rig.cx));
            rig.cx.simulate_keystrokes("enter");
            assert!(is_held(rig.cx));
            let keystroke = crate::commands::pressed_keystroke("enter");
            rig.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        }
    }

    #[test]
    fn claude_connects_in_every_folder() {
        assert!(CLAUDE_COMMAND.contains("--scope user "));
    }

    struct Rig<'a> {
        view: Entity<SettingsWindow>,
        devices: Rc<Fake>,
        folder: TempFolder,
        cx: &'a mut VisualTestContext,
    }

    /// Goes when the test ends, also when it fails.
    struct TempFolder(PathBuf);

    impl std::ops::Deref for TempFolder {
        type Target = PathBuf;

        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Rc<Fake>, TempFolder) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "moss-settings-ui-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // An earlier process with the same number may have left one behind.
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        let folder = TempFolder(folder);
        let devices = Rc::new(Fake {
            profile: Some(moss_project_session::Profile::open(&folder).unwrap().0),
            ..Default::default()
        });
        let mut settings = Settings::default();
        settings.name = "A".into();
        settings.disabled_midi.insert(42, "Unplugged".into());
        settings.save(&folder).unwrap();
        cx.update(|cx| {
            crate::commands::bind_keys(cx);
            install(folder.clone(), devices.clone(), cx);
        });
        (devices, folder)
    }

    impl<'a> Rig<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            let (devices, folder) = setup(cx);
            let (view, cx) = cx.add_window_view(SettingsWindow::new);
            cx.simulate_resize(size(px(WIDTH), px(Tab::Audio.height())));
            Self {
                view,
                devices,
                folder,
                cx,
            }
        }

        fn click(&mut self, id: &'static str) {
            let bounds = self
                .cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            self.cx
                .simulate_click(bounds.center(), Modifiers::default());
        }

        fn right_click(&mut self, id: &'static str) {
            let at = self.cx.debug_bounds(id).unwrap().center();
            let none = Modifiers::default();
            self.cx.simulate_mouse_down(at, MouseButton::Right, none);
            self.cx.simulate_mouse_up(at, MouseButton::Right, none);
        }

        fn shows(&mut self, id: &'static str) -> bool {
            self.cx.debug_bounds(id).is_some()
        }

        /// What the table of plug-ins shows.
        fn choose(&mut self, choice: &'static str) {
            self.click("shown-plugins");
            self.click(choice);
        }

        /// How many plug-ins the table shows.
        fn status(&mut self) -> String {
            self.cx.read(|cx| {
                let library = crate::settings::plugins_tab::library(cx).unwrap();
                let tab = self.view.read(cx).plugins.read(cx);
                tab.status(library.read(cx))
            })
        }

        /// The names of the marked plug-ins.
        fn marked(&mut self) -> Vec<String> {
            self.cx.read(|cx| {
                let marked = self.view.read(cx).plugins.read(cx).marked();
                marked.into_iter().map(str::to_owned).collect()
            })
        }

        fn tick(&mut self) {
            self.cx.executor().advance_clock(POLL);
            self.cx.run_until_parked();
        }

        /// Another stream of the input begins, and has delivered so much by the next poll.
        fn reopen_input(&self, buffers: u64) {
            let stream = self.devices.tested.get().stream + 1;
            self.devices.tested.set(TestedInput { stream, buffers });
        }

        fn saved(&self) -> Settings {
            Settings::load(&self.folder).unwrap().0
        }

        /// How many times the window shows `label` to a screen reader.
        fn labelled(&mut self, label: &str) -> usize {
            let tree = self.cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.debug_a11y_tree_json().unwrap()
            });
            let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
            let nodes = tree["nodes"].as_object().unwrap().values();
            nodes.filter(|node| node["aria"]["label"] == label).count()
        }
    }

    #[gpui::test]
    fn clearing_a_draft_keeps_the_saved_destination(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices
            .profile()
            .unwrap()
            .set_server("original.test:8443", "")
            .unwrap();
        rig.click("Sharing");
        rig.click("add-server");
        rig.click("server-address");
        rig.cx.simulate_input("relay.moss.test:8443");
        rig.click("server-key");
        rig.cx.simulate_input(&"ab".repeat(32));
        rig.click("server-address");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));
        let profile = rig.devices.profile().unwrap();
        assert_eq!(profile.server_address(), "original.test:8443");
        assert!(profile.server_key().is_empty());
        assert_eq!(profile.servers().len(), 1);
    }

    #[cfg(not(windows))]
    #[gpui::test]
    fn the_same_size_of_the_interface_counts_when_there_is_room_again(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        let room = |width: f32, cx: &mut VisualTestContext| {
            let room = size(px(width), px(1000.));
            cx.update(|_, cx| cx.set_global(interface_size::Screen(room)));
        };
        room(1500., rig.cx);
        rig.cx.update(|_, cx| {
            change_settings(cx, |s| s.interface_size = 150).unwrap();
            let settings = cx.global::<Preferences>().current.clone();
            interface_size::follow(&settings, cx);
        });
        let running = |rig: &Rig| rig.cx.read(interface_size::running);
        assert_eq!(running(&rig), 125);
        // The Dock is gone, about which GPUI says nothing.
        room(1900., rig.cx);
        rig.click("General");
        rig.click("interface-size");
        rig.click("interface-size-3");
        assert_eq!((running(&rig), rig.saved().interface_size), (150, 150));

        rig.devices.settings_refused.set(true);
        rig.click("interface-size");
        rig.click("interface-size-1");
        assert_eq!((running(&rig), rig.saved().interface_size), (150, 150));
    }

    /// Tests speak English, on every computer.
    #[gpui::test]
    fn another_language_waits_for_the_next_start(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("General");
        assert!(!rig.shows("restart") && !rig.shows("language-later"));
        // Nobody can open this Moss again, as for one on Linux or without its app.
        for (choice, code, is_later) in [
            ("language-2", Some("zh-Hans"), true),
            ("language-1", Some("en"), false),
            ("language-2", Some("zh-Hans"), true),
            ("language-0", None, false),
        ] {
            rig.click("language");
            rig.click(choice);
            assert_eq!(rig.saved().language.as_deref(), code);
            assert_eq!(rig.shows("language-later"), is_later, "{choice}");
            assert!(!rig.shows("restart"));
        }
        rig.cx.update(|_, cx| updates::tests::let_restart(cx));
        rig.click("language");
        rig.click("language-2");
        assert!(rig.shows("restart") && !rig.shows("language-later"));
    }

    #[gpui::test]
    fn a_language_that_is_not_saved_promises_nothing(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("General");
        let size = size(px(WIDTH), px(Tab::General.height()));
        rig.cx.simulate_resize(size);
        let file = rig.folder.join("settings.txt");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        rig.click("language");
        rig.click("language-2");
        assert_eq!(
            rig.cx
                .read(|cx| rig.view.read(cx).current.read(cx).language.clone()),
            None
        );
        assert!(!rig.shows("language-later"));
        let problem = rig.cx.debug_bounds("settings-problem").unwrap();
        assert!(problem.bottom() <= size.height, "{problem:?}");
        std::fs::remove_dir(&file).unwrap();
        rig.click("language");
        rig.click("language-2");
        assert_eq!(rig.saved().language.as_deref(), Some("zh-Hans"));
        assert!(rig.shows("language-later") && !rig.shows("settings-problem"));
    }

    #[gpui::test]
    fn a_language_promises_nothing_when_the_settings_could_not_be_read(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("General");
        // As after a start that could not read them. Then nothing is saved.
        rig.cx
            .update(|_, cx| cx.global_mut::<Preferences>().folder = None);
        rig.click("language");
        rig.click("language-2");
        let chosen = rig
            .cx
            .read(|cx| rig.view.read(cx).current.read(cx).language.clone());
        assert_eq!(chosen, None);
        assert!(!rig.shows("language-later"));
    }

    #[gpui::test]
    fn the_language_of_another_moss_stays_until_there_is_a_choice(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("General");
        let change = |cx: &mut App| change_settings(cx, |s| s.language = Some("tlh".into()));
        rig.cx.update(|_, cx| change(cx)).unwrap();
        rig.cx.run_until_parked();
        assert!(!rig.shows("language-later"));
        rig.click("updates");
        assert_eq!(rig.saved().language.as_deref(), Some("tlh"));
        rig.click("language");
        rig.click("language-1");
        assert_eq!(rig.saved().language.as_deref(), Some("en"));
    }

    #[gpui::test]
    fn check_cannot_hide_a_save_failure(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new(cx);
        let server = moss_sharing::Server::start(rig.folder.join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.devices
            .profile()
            .unwrap()
            .set_tls_options(relay.options());
        rig.click("Sharing");
        rig.click("add-server");
        std::fs::create_dir(rig.folder.join("profile.new")).unwrap();
        rig.click("server-address");
        rig.cx.simulate_input(&relay.address().to_string());
        rig.click("check-server");
        rig.cx.run_until_parked();
        let message = rig
            .cx
            .read(|cx| rig.view.read(cx).server_message.clone().unwrap());
        assert!(
            message.contains("not saved") && message.contains("profile"),
            "{message}"
        );
    }

    #[gpui::test]
    fn check_verifies_the_loopback_relay_and_rejects_an_untrusted_root(cx: &mut TestAppContext) {
        if !moss_sharing::test_relay::available() {
            return;
        }
        let mut rig = Rig::new(cx);
        let server = moss_sharing::Server::start(rig.folder.join("relay"), 0).unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        rig.click("Sharing");
        rig.click("add-server");
        rig.click("server-address");
        rig.cx.simulate_input(&relay.address().to_string());
        for trusted in [true, false] {
            let mut tls = relay.options();
            if !trusted {
                tls.extra_root_pem = None;
            }
            rig.devices.profile().unwrap().set_tls_options(tls);
            rig.click(if trusted {
                "check-server"
            } else {
                "check-server-0"
            });
            rig.cx.run_until_parked();
            let message = rig
                .cx
                .read(|cx| rig.view.read(cx).server_message.clone().unwrap());
            assert_eq!(message.contains("Added"), trusted, "{message}");
            assert_eq!(
                message.contains("could not verify the certificate"),
                !trusted,
                "{message}"
            );
        }
        assert_eq!(
            std::fs::read_dir(rig.folder.join("relay")).unwrap().count(),
            1
        );
    }

    #[gpui::test]
    fn a_masked_key_has_no_undo_or_redo(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Sharing");
        rig.click("add-server");
        rig.click("server-key");
        rig.cx.simulate_input(&"ab".repeat(32));
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace cmd-z"));
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().is_empty())
        );
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-shift-z"));
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().is_empty())
        );
    }

    #[gpui::test]
    fn changing_address_discards_even_an_unsaved_key(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Sharing");
        rig.click("add-server");
        rig.click("server-key");
        rig.cx.simulate_input(&"ab".repeat(32));
        assert_eq!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().len()),
            64
        );
        rig.click("server-address");
        rig.cx.simulate_input("relay.moss.test:8443");
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().is_empty())
        );
        rig.click("server-key");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-z cmd-shift-z"));
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().is_empty())
        );
        assert!(rig.devices.profile().unwrap().server_key().is_empty());
    }

    #[gpui::test]
    fn sharing_checks_the_address_and_masks_the_pasted_key(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Sharing");
        assert!(rig.cx.debug_bounds("server-key").is_none());
        rig.click("add-server");
        rig.click("server-address");
        rig.cx.simulate_input("127.0.0.1:8443");
        rig.click("check-server");
        assert!(rig.cx.read(|cx| {
            rig.view
                .read(cx)
                .server_message
                .as_ref()
                .unwrap()
                .contains("DNS")
        }));
        rig.click("server-address");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        rig.cx.simulate_input("relay.moss.test:8443");
        let key = "ab".repeat(32);
        rig.cx
            .write_to_clipboard(gpui::ClipboardItem::new_string(format!(" {key}\n")));
        rig.click("paste-server-key");
        let profile = rig.devices.profile().unwrap();
        assert!(profile.servers().is_empty());
        assert_eq!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).text().to_owned()),
            key
        );
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).key.read(cx).is_sensitive())
        );
        rig.click("server-key");
        rig.cx
            .write_to_clipboard(gpui::ClipboardItem::new_string("untouched".into()));
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-c"));
        assert_eq!(
            rig.cx.read_from_clipboard().unwrap().text().unwrap(),
            "untouched"
        );
        rig.click("cancel-server");
        assert!(rig.devices.profile().unwrap().server_address().is_empty());
        assert!(rig.cx.debug_bounds("server-key").is_none());
    }

    #[gpui::test]
    fn retry_is_visible_only_while_a_plugin_request_is_declined(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Agents");
        for declined in [false, true, false] {
            rig.view.update(rig.cx, |_, cx| {
                cx.set_global(crate::agents::Status {
                    declined_plugins: declined,
                    ..Default::default()
                });
                cx.notify();
            });
            rig.cx.run_until_parked();
            assert_eq!(rig.cx.debug_bounds("retry-plugins").is_some(), declined);
        }
    }

    #[gpui::test]
    fn opens_and_searches_plugins(cx: &mut TestAppContext) {
        let (devices, folder) = setup(cx);
        let library = crate::settings::plugins_tab::preview::fixture(&folder, false).unwrap();
        cx.update(|cx| crate::settings::plugins_tab::share(library, cx));
        let (view, cx) = cx.add_window_view(SettingsWindow::new);
        cx.simulate_resize(size(px(WIDTH), px(Tab::Plugins.height())));
        let mut rig = Rig {
            view,
            devices,
            folder,
            cx,
        };
        rig.click("Plug-ins");
        assert!(rig.cx.debug_bounds("plugin-16").is_none());
        rig.click("text-field");
        rig.cx.simulate_input("nothing here");
        assert!(rig.cx.debug_bounds("empty-plugins").is_some());
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        rig.cx.simulate_input("sundial chorus");
        rig.click("use-0");
        let library = rig
            .cx
            .read(|cx| crate::settings::plugins_tab::library(cx).unwrap());
        let chorus = 2_u128.to_be_bytes();
        assert!(rig.cx.read(|cx| library.read(cx).find(chorus).is_none()));
        rig.click("use-0");
        assert!(rig.cx.read(|cx| library.read(cx).find(chorus).is_some()));
        rig.click("plugin-0");
        assert!(!rig.shows("remove-plugin"));
        rig.click("scan-again");
        assert_eq!(rig.cx.read(|cx| library.read(cx).progress().scanning), 1);
        let settle = |rig: &mut Rig<'_>| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while rig.cx.read(|cx| library.read(cx).progress().scanning) != 0 {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
                rig.tick();
            }
        };
        settle(&mut rig);
        rig.click("continue-scan");
        assert!(!rig.cx.read(|cx| library.read(cx).progress().paused));
        settle(&mut rig);
        rig.click("scan-failed");
        assert_eq!(rig.cx.read(|cx| library.read(cx).progress().scanning), 3);
        settle(&mut rig);
    }

    /// The tab with the plug-ins, among them two in one bundle, and the key of Air Chorus.
    fn with_favorites(
        cx: &mut TestAppContext,
    ) -> (Rig<'_>, Rc<moss_project_session::Profile>, String) {
        let (devices, folder) = setup(cx);
        let kit = folder.join("Kit.vst3/Contents/Resources");
        std::fs::create_dir_all(&kit).unwrap();
        let classes = [(90, "Kit Echo"), (91, "Kit Hall")].map(|(number, name)| {
            format!(
                "{{CID: '{number:032x}', Category: 'Audio Module Class', Name: '{name}', \
                 Vendor: 'Sundial', Version: '1', 'Sub Categories': ['Fx']}}"
            )
        });
        let json = format!("{{Classes: [{}]}}", classes.join(","));
        std::fs::write(kit.join("moduleinfo.json"), json).unwrap();
        let library = crate::settings::plugins_tab::preview::fixture(&folder, false).unwrap();
        let chorus = library.find(2_u128.to_be_bytes()).unwrap().id.to_string();
        let own = folder.join("favorites");
        std::fs::create_dir(&own).unwrap();
        let profile = Rc::new(moss_project_session::Profile::open(&own).unwrap().0);
        cx.update(|cx| {
            crate::favorites::install(profile.clone(), cx);
            crate::settings::plugins_tab::share(library, cx);
        });
        let (view, cx) = cx.add_window_view(SettingsWindow::new);
        cx.simulate_resize(size(px(WIDTH), px(Tab::Plugins.height())));
        let mut rig = Rig {
            view,
            devices,
            folder,
            cx,
        };
        rig.click("Plug-ins");
        (rig, profile, chorus)
    }

    #[gpui::test]
    fn escape_closes_the_plugin_list_then_settings_one_press_at_a_time(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        let library = crate::settings::plugins_tab::preview::fixture(&rig.folder, true).unwrap();
        rig.cx
            .update(|_, cx| crate::settings::plugins_tab::share(library, cx));
        rig.click("Plug-ins");
        let escape = |cx: &mut VisualTestContext, is_held| {
            cx.simulate_event(KeyDownEvent {
                keystroke: crate::commands::pressed_keystroke("escape"),
                is_held,
                prefer_character_input: false,
            });
        };
        rig.click("shown-plugins");
        assert!(rig.shows("shown-plugins-0"));
        escape(rig.cx, true);
        assert!(rig.shows("shown-plugins-0"));
        escape(rig.cx, false);
        assert!(!rig.shows("shown-plugins-0"));
        escape(rig.cx, true);
        assert_eq!(rig.cx.windows().len(), 1);
        escape(rig.cx, false);
        assert!(rig.cx.windows().is_empty());
    }

    #[gpui::test]
    fn plugins_are_starred_and_grouped(cx: &mut TestAppContext) {
        let (mut rig, profile, chorus) = with_favorites(cx);
        rig.click("star-Air Chorus");
        assert!(profile.plugin_favorites().current().is_starred(&chorus));
        // Those that come with Moss have a list of their own.
        rig.choose("shown-plugins-1");
        rig.click("star-EQ");
        let gone = "clap:00000000000000000000000000000000";
        let star = |_: &mut Window, cx: &mut App| crate::favorites::toggle_star(gone, cx);
        rig.cx.update(star).unwrap();
        rig.choose("shown-plugins-2");
        assert_eq!(rig.status(), "3 plug-ins, 1 not available");
        assert!(rig.shows("plugin-1") && !rig.shows("plugin-2"));

        // A new group is shown at once, and a second one can go before it.
        for name in ["Vocals", "Drums"] {
            rig.click("edit-plugin-groups");
            rig.click("new-plugin-group");
            rig.cx.simulate_input(name);
            rig.cx.simulate_keystrokes("enter");
        }
        assert_eq!(rig.status(), "0 plug-ins");
        assert!(rig.shows("empty-plugins"));
        rig.click("edit-plugin-groups");
        rig.click("plugin-group-up");
        let names = |profile: &moss_project_session::Profile| {
            let favorites = profile.plugin_favorites().current();
            let names = favorites
                .groups()
                .iter()
                .map(|group| group.name().to_owned());
            names.collect::<Vec<_>>()
        };
        assert_eq!(names(&profile), ["Drums", "Vocals"]);
        rig.click("edit-plugin-groups");
        rig.click("rename-plugin-group");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        rig.cx.simulate_input("Kit");
        rig.cx.simulate_keystrokes("enter");
        assert_eq!(names(&profile), ["Kit", "Vocals"]);

        rig.choose("shown-plugins-1");
        rig.right_click("star-EQ");
        rig.click("in-group-0");
        rig.choose("shown-plugins-3");
        assert_eq!(rig.status(), "1 plug-in");
        // Escape closes one thing after the other, and the window last.
        rig.click("edit-plugin-groups");
        rig.cx.simulate_keystrokes("escape");
        assert!(!rig.shows("new-plugin-group"));
        rig.click("shown-plugins");
        rig.cx.simulate_keystrokes("escape");
        assert!(!rig.shows("shown-plugins-0") && rig.shows("plugin-0"));
        rig.click("edit-plugin-groups");
        rig.click("delete-plugin-group");
        assert_eq!(names(&profile), ["Vocals"]);
        // The table goes back to the installed ones, whose scan waits for an answer.
        assert_eq!(rig.status(), "Paused   17 of 18 bundles");
    }

    #[gpui::test]
    fn the_menu_and_the_star_of_a_plugin_are_for_that_one(cx: &mut TestAppContext) {
        let (mut rig, profile, chorus) = with_favorites(cx);
        rig.click("text-field");
        rig.cx.simulate_input("kit");
        rig.right_click("star-Kit Echo");
        // The switch and the scan are for the whole bundle, but the menu is not.
        assert_eq!(rig.marked(), ["Kit Echo"]);
        rig.cx.simulate_keystrokes("escape");
        assert!(!rig.shows("favorite") && rig.shows("plugin-1"));
        rig.click("plugin-0");
        assert_eq!(rig.marked(), ["Kit Echo", "Kit Hall"]);
        rig.right_click("star-Kit Echo");
        rig.cx.simulate_keystrokes("down enter");
        assert_eq!(profile.plugin_favorites().current().starred().len(), 1);
        rig.click("text-field");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-a backspace"));

        // Among the favorites a second click takes the first one back.
        rig.click("star-Air Chorus");
        rig.choose("shown-plugins-2");
        let star = rig.cx.debug_bounds("star-Air Chorus").unwrap().center();
        for (is_on, status) in [(false, "1 plug-in"), (true, "2 plug-ins")] {
            rig.cx.simulate_click(star, Modifiers::default());
            assert_eq!(rig.status(), status);
            let favorites = profile.plugin_favorites().current();
            assert_eq!(favorites.is_starred(&chorus), is_on);
        }
        rig.click("star-Air Chorus");
        rig.choose("shown-plugins-2");
        assert!(rig.shows("star-Kit Echo") && !rig.shows("star-Air Chorus"));

        // The shown group is still known after a change of upper and lower case.
        for name in ["Drums", "vocals"] {
            rig.click("edit-plugin-groups");
            rig.click("new-plugin-group");
            rig.cx.simulate_input(name);
            rig.cx.simulate_keystrokes("enter");
        }
        let rename = |_: &mut Window, cx: &mut App| {
            crate::favorites::change(cx, |favorites| favorites.rename_group("vocals", "Vocals"))
        };
        rig.cx.update(rename).unwrap();
        rig.click("edit-plugin-groups");
        rig.click("plugin-group-up");
        let favorites = profile.plugin_favorites().current();
        assert_eq!(favorites.groups()[0].name(), "Vocals");
    }

    #[gpui::test]
    fn the_call_input_goes_only_with_its_device(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("call-input");
        rig.click("call-input-2");
        let second = Some(InputChannels {
            first: 1,
            stereo: false,
        });
        assert_eq!(rig.saved().call_input, second);
        for refuses in [true, false] {
            rig.devices.refuses.set(refuses);
            rig.click("input");
            rig.click("input-1");
            let saved = rig.saved();
            assert_eq!(saved.audio.input.is_none(), refuses);
            assert_eq!(saved.call_input, second.filter(|_| refuses));
        }
    }

    #[gpui::test]
    fn edits_take_effect_before_close(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("text-field");
        rig.cx.simulate_input("lex");
        rig.click("color-6");
        assert_eq!(rig.saved().name, "Alex");
        assert_eq!(rig.saved().color, Some(6));
        rig.click("Audio");
        rig.click("metronome");
        rig.click("count-in");
        rig.click("count-in-2");
        rig.click("default-input");
        rig.click("default-input-2");
        rig.click("input-quantize");
        rig.click("input-quantize-3");
        rig.click("text-field");
        rig.cx.simulate_input("-5000");
        let saved = rig.saved();
        assert_eq!(saved.count_in_bars, 2);
        assert!(!saved.metronome_while_recording);
        assert_eq!(saved.recording_delay, -5000);
        assert!(saved.audio.input_is_stereo);
        assert_eq!(
            saved.input_quantize,
            Some(moss_project_model::TICKS_PER_WHOLE / 16)
        );
        rig.cx.simulate_input("1");
        assert_eq!(rig.saved(), saved);
        rig.cx.read(|cx| {
            let view = rig.view.read(cx);
            assert!(view.delay.read(cx).is_wrong);
            assert_eq!(*view.current.read(cx), saved);
        });
        rig.click("Automation");
        rig.click("move-automation");
        rig.click("move-automation-1");
        assert_eq!(rig.saved().move_automation, MoveAutomation::Always);
        rig.cx.simulate_keystrokes("escape");
        assert!(rig.cx.windows().is_empty());
    }

    #[gpui::test]
    fn switch_audio_only_after_success(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("input");
        rig.click("input-1");
        rig.click("buffer");
        rig.click("buffer-0");
        rig.click("output");
        rig.click("output-1");
        let old = AudioSettings {
            output: Some("one".into()),
            input: Some("mic".into()),
            buffer_frames: 32,
            ..AudioSettings::default()
        };
        assert_eq!(rig.saved().audio, old);
        assert_eq!(*rig.devices.audio.borrow(), old);
        rig.click("output");
        rig.click("output-2");
        rig.cx.read(|cx| {
            let view = rig.view.read(cx);
            assert!(view.message.as_ref().unwrap().contains("Reconnect"));
            assert_eq!(view.current.read(cx).audio, old);
        });
        assert_eq!(rig.saved().audio, old);
        rig.click("output");
        rig.click("output-0");
        assert_eq!(rig.saved().audio.output, None);
        assert!(rig.devices.tests.borrow().is_empty());
    }

    /// The device can have been away, and "System Setting" can be another one by now.
    #[gpui::test]
    fn a_device_can_be_chosen_again(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("default-input");
        rig.click("default-input-1");
        let saved = rig.saved();
        for (menu, choice) in [("input", "input-0"), ("output", "output-0")] {
            for refuses in [true, false] {
                rig.devices.refuses.set(refuses);
                rig.click(menu);
                rig.click(choice);
                assert_eq!(rig.shows("settings-problem"), refuses, "{menu}");
            }
        }
        assert_eq!(
            *rig.devices.chosen_again.borrow(),
            [false, false, true, true]
        );
        // It is the same device, so its second channel stays the default.
        assert_eq!(rig.saved(), saved);
    }

    #[gpui::test]
    fn test_input_is_opt_in_and_stops_when_hidden(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        assert!(rig.devices.tests.borrow().is_empty());
        rig.click("test-input");
        rig.tick();
        assert_eq!(rig.cx.read(|cx| rig.view.read(cx).levels.clone()), [0.64]);
        rig.click("General");
        assert_eq!(*rig.devices.tests.borrow(), [true, false]);
        rig.devices.denied.set(true);
        rig.click("Audio");
        assert!(rig.cx.debug_bounds("privacy").is_some());
        assert!(rig.cx.debug_bounds("test-input").is_none());
        rig.devices.denied.set(false);
        for _ in 0..10 {
            rig.tick();
        }
        rig.click("test-input");
        rig.click("General");
        rig.click("text-field");
        rig.cx
            .simulate_keystrokes(&crate::commands::pressed("cmd-w"));
        assert!(rig.cx.windows().is_empty());
        assert_eq!(*rig.devices.tests.borrow(), [true, false, true, false]);
    }

    #[gpui::test]
    fn silence_is_named_after_three_seconds_until_a_sound_has_come(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.cx.simulate_accessibility_activation();
        rig.devices.levels.replace(Some(vec![0.0005; 2]));
        rig.click("Audio");
        rig.click("test-input");
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        assert!(!rig.shows("input-quiet"));
        rig.tick();
        assert!(rig.shows("input-quiet"));
        let mut silence = "The device sends no sound, or too little to see. Check the socket. \
                           Check the gain, and the phantom power (48 V) if the microphone needs \
                           it, also in the mixer app of the interface."
            .to_owned();
        // Elsewhere there is no such place, and a forbidden input does not open at all.
        if std::env::consts::OS == "macos" {
            silence +=
                " Moss must be allowed in System Settings → Privacy & Security → Microphone.";
        }
        assert_eq!(rig.labelled(&silence), 1);
        rig.devices.levels.replace(Some(vec![0.0, 0.64]));
        rig.tick();
        assert!(!rig.shows("input-quiet"));
        rig.devices.levels.replace(Some(vec![0.0; 2]));
        for _ in 0..2 * QUIET {
            rig.tick();
        }
        assert!(!rig.shows("input-quiet"));
    }

    /// 4096 frames last 85 ms.
    #[gpui::test]
    fn silence_is_named_as_soon_if_a_buffer_lasts_longer_than_a_poll(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.click("Audio");
        rig.click("test-input");
        rig.tick();
        for poll in 1..=QUIET {
            assert!(!rig.shows("input-quiet"), "{poll}");
            rig.devices.stalled.set(poll % 2 == 1);
            rig.tick();
        }
        assert!(rig.shows("input-quiet"));
    }

    /// Bluetooth headphones can take seconds until their first buffer.
    #[gpui::test]
    fn the_time_until_a_device_begins_is_no_silence(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.devices.stalled.set(true);
        rig.click("Audio");
        rig.click("test-input");
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        rig.devices.stalled.set(false);
        for poll in 1..=QUIET {
            assert!(!rig.shows("input-quiet"), "{poll}");
            rig.tick();
        }
        assert!(rig.shows("input-quiet"));
    }

    #[gpui::test]
    fn a_device_that_sends_nothing_is_named_each_time(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.cx.simulate_accessibility_activation();
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.devices.stalled.set(true);
        rig.click("Audio");
        rig.click("test-input");
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        assert!(!rig.shows("input-quiet"));
        rig.tick();
        let nothing = "Nothing arrives from the device, not even silence. Connect it again, or \
                       choose another input device.";
        assert_eq!(rig.labelled(nothing), 1);
        rig.devices.stalled.set(false);
        rig.tick();
        assert!(!rig.shows("input-quiet"));
        rig.devices.stalled.set(true);
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        assert!(!rig.shows("input-quiet"));
        rig.tick();
        assert_eq!(rig.labelled(nothing), 1);
    }

    #[gpui::test]
    fn a_new_input_test_forgets_the_one_before(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("test-input");
        rig.tick();
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.devices.stalled.set(true);
        for _ in 0..QUIET {
            rig.tick();
        }
        assert!(rig.shows("input-quiet"));
        rig.click("test-input");
        rig.devices.stalled.set(false);
        rig.click("test-input");
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        assert!(!rig.shows("input-quiet"));
        rig.tick();
        assert!(rig.shows("input-quiet"));
    }

    #[gpui::test]
    fn another_device_or_buffer_size_begins_the_test_anew(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.devices.stalled.set(true);
        rig.click("Audio");
        rig.click("test-input");
        // The same device once more opens it again.
        let device = ("input", "input-1");
        for (menu, choice) in [device, device, ("buffer", "buffer-0")] {
            for _ in 0..QUIET {
                rig.tick();
            }
            assert!(rig.shows("input-quiet"));
            rig.click(menu);
            rig.click(choice);
            for _ in 0..QUIET / 2 {
                rig.tick();
            }
            assert!(!rig.shows("input-quiet"));
        }
        assert_eq!(*rig.devices.tests.borrow(), [true]);
    }

    #[gpui::test]
    fn another_output_or_default_input_leaves_the_input_test_alone(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices.levels.replace(Some(vec![0.0; 2]));
        rig.devices.stalled.set(true);
        rig.click("Audio");
        rig.click("test-input");
        for _ in 0..QUIET {
            rig.tick();
        }
        for (menu, choice) in [
            ("output", "output-1"),
            ("output", "output-1"),
            ("default-input", "default-input-1"),
        ] {
            rig.click(menu);
            rig.click(choice);
            assert!(rig.shows("input-quiet"), "{menu}");
        }
        assert_eq!(rig.saved().audio.output.as_deref(), Some("one"));
        assert_eq!(*rig.devices.chosen_again.borrow(), [true]);
        assert_eq!(rig.saved().audio.input_channel, 1);
    }

    #[gpui::test]
    fn a_device_that_is_lost_is_not_called_silent(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.devices.levels.replace(Some(vec![0.0]));
        rig.reopen_input(0);
        rig.click("Audio");
        rig.click("test-input");
        for _ in 0..QUIET - 1 {
            rig.tick();
        }
        rig.devices.tested.take();
        rig.devices.stalled.set(true);
        rig.tick();
        assert!(!rig.shows("input-quiet"));
    }

    #[gpui::test]
    fn a_device_that_comes_back_silent_is_named_although_it_was_heard(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("test-input");
        // The new stream can have delivered more than the old one by the next poll.
        for buffers in [0, 500] {
            rig.devices.levels.take();
            rig.reopen_input(100);
            rig.tick();
            rig.devices.levels.replace(Some(vec![0.0]));
            rig.reopen_input(buffers);
            for _ in 0..=QUIET {
                rig.tick();
            }
            assert!(rig.shows("input-quiet"), "{buffers}");
        }
    }

    #[gpui::test]
    fn an_input_test_ends_with_its_project(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("test-input");
        rig.tick();
        rig.devices.is_closed.set(true);
        rig.tick();
        let testing = rig.cx.read(|cx| rig.view.read(cx).testing);
        assert!(!testing);
        assert!(!rig.shows("input-quiet"));
    }

    #[gpui::test]
    fn there_are_as_many_meters_as_inputs_that_could_be_opened(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        assert!(rig.shows("input-meter-1"));
        rig.click("test-input");
        rig.tick();
        assert!(rig.shows("input-meter-0") && !rig.shows("input-meter-1"));
    }

    #[gpui::test]
    fn a_refused_real_time_priority_shows_one_note_on_the_audio_tab(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.cx.simulate_accessibility_activation();
        rig.click("Audio");
        for _ in 0..10 {
            rig.tick();
        }
        assert_eq!(rig.labelled(REALTIME_NOTE.look_up()), 0);
        rig.devices.realtime_denied.set(true);
        for _ in 0..10 {
            rig.tick();
        }
        assert_eq!(rig.labelled(REALTIME_NOTE.look_up()), 1);
        rig.click("realtime-guide");
        assert_eq!(
            rig.cx.opened_url().unwrap(),
            "https://github.com/MiaoYinMusic/moss/blob/main/docs/en/guide/linux.md\
             #real-time-audio-priority"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join(LINUX_GUIDE).is_file());
        rig.click("General");
        assert_eq!(rig.labelled(REALTIME_NOTE.look_up()), 0);
    }

    #[gpui::test]
    fn denial_during_a_test_stops_the_meter(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("Audio");
        rig.click("test-input");
        rig.tick();
        rig.devices.denied.set(true);
        for _ in 0..10 {
            rig.tick();
        }
        assert_eq!(*rig.devices.tests.borrow(), [true, false]);
        assert!(rig.cx.read(|cx| rig.view.read(cx).levels.is_empty()));
        assert!(rig.cx.debug_bounds("privacy").is_some());
    }

    #[test]
    fn messages_of_a_keyboard_have_names() {
        let pedal = |value| Message::Control {
            controller: 64,
            value,
        };
        assert_eq!(describe(pedal(127)), "Sustain pedal down (127)");
        assert_eq!(describe(pedal(0)), "Sustain pedal up (0)");
        let (key, velocity) = (60, 90);
        assert_eq!(describe(Message::NoteOn { key, velocity }), "Note C3 (90)");
        assert_eq!(describe(Message::PitchBend(-8192)), "Pitch bend (-8192)");
    }

    #[gpui::test]
    fn the_keyboard_transpose_is_set_without_a_project(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        rig.click("MIDI");
        for (button, semitones) in [
            ("transpose-up", 1),
            ("transpose-up", 2),
            ("transpose-down", 1),
            ("transpose-down", 0),
            ("transpose-down", -1),
        ] {
            rig.click(button);
            assert_eq!(rig.saved().keyboard_transpose, semitones);
            assert_eq!(
                rig.saved().preferences().keyboard_transpose,
                rig.saved().keyboard_transpose
            );
        }
    }

    #[gpui::test]
    fn hotplug_activity_and_disabled_ids(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        assert_eq!(*rig.devices.disabled.borrow(), [42]);
        rig.click("MIDI");
        assert!(rig.cx.debug_bounds("no-midi").is_some());
        rig.devices.inputs.borrow_mut().push(keyboard());
        rig.tick();
        assert!(rig.cx.debug_bounds("no-midi").is_none());
        rig.devices.inputs.borrow_mut()[0].last_activity = Some(1);
        rig.tick();
        assert!(
            rig.cx
                .read(|cx| rig.view.read(cx).flashes.contains_key(&-7))
        );
        for _ in 0..4 {
            rig.tick();
        }
        assert!(rig.cx.read(|cx| rig.view.read(cx).flashes.is_empty()));
        rig.click("midi--7");
        assert_eq!(*rig.devices.disabled.borrow(), [-7, 42]);
        rig.devices.inputs.borrow_mut().clear();
        rig.tick();
        assert!(rig.cx.debug_bounds("no-midi").is_some());
        assert_eq!(rig.saved().disabled_midi[&-7], "Stage Keys");
        let mut renamed = keyboard();
        renamed.name = "Keys 2".into();
        rig.devices.inputs.borrow_mut().push(renamed);
        rig.tick();
        assert_eq!(rig.saved().disabled_midi[&-7], "Keys 2");
        rig.click("midi--7");
        assert_eq!(*rig.devices.disabled.borrow(), [42]);
    }

    #[gpui::test]
    fn sharing_explains_how_to_get_a_server(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        // The window cannot change itself while this holds it.
        rig.cx.update(|_, cx| cx.defer(open_sharing));
        rig.cx.run_until_parked();
        assert!(rig.cx.debug_bounds("add-server").is_some());
        assert!(rig.cx.debug_bounds("share-through").is_none());
        rig.click("server-guide");
        assert_eq!(
            rig.cx.opened_url().unwrap(),
            "https://github.com/MiaoYinMusic/moss/blob/main/docs/en/guide/sharing-server.md"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join(SERVER_GUIDE).is_file());
    }

    #[gpui::test]
    fn a_server_link_can_be_checked_copied_chosen_or_forgotten(cx: &mut TestAppContext) {
        let mut rig = Rig::new(cx);
        let server =
            moss_sharing::Server::start_with_key(rig.folder.join("relay"), 0, Some([3; 32]))
                .unwrap();
        let link = moss_sharing::ServerLink {
            address: server.address().into(),
            key: [3; 32],
        };
        rig.click("Sharing");
        rig.click("add-server");
        rig.cx.simulate_input(&link.to_string());
        assert!(rig.cx.debug_bounds("server-key").is_none());
        rig.click("check-server");
        rig.cx.run_until_parked();
        assert_eq!(rig.devices.profile().unwrap().servers().len(), 1);
        rig.click("copy-link-0");
        assert_eq!(
            rig.cx.read_from_clipboard().unwrap().text().unwrap(),
            link.to_string()
        );
        rig.click("share-through");
        rig.click("share-through-0");
        assert!(rig.devices.profile().unwrap().chosen_server().is_none());
        rig.click("share-through");
        rig.click("share-through-1");
        assert_eq!(
            rig.devices.profile().unwrap().server_address(),
            server.address().to_string()
        );
        rig.click("remove-server-0");
        assert!(rig.devices.profile().unwrap().servers().is_empty());
        let wrong = moss_sharing::ServerLink {
            key: [4; 32],
            ..link
        };
        rig.click("add-server");
        rig.cx.simulate_input(&wrong.to_string());
        rig.click("check-server");
        rig.cx.run_until_parked();
        assert!(rig.devices.profile().unwrap().servers().is_empty());
        assert!(rig.cx.read(|cx| {
            !rig.view
                .read(cx)
                .server_message
                .as_ref()
                .unwrap()
                .contains(&"04".repeat(32))
        }));
        rig.click("add-anyway");
        assert_eq!(
            rig.devices.profile().unwrap().servers()[0].link(),
            Some(wrong)
        );
    }
}

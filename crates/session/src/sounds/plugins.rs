//! Between a session and plugins, so that tests need none.

use std::cell::RefCell;
use std::collections::HashMap;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use moss_engine::AudioProcessor;
use moss_host::{AudioConfig, Health, KeyPress, PluginError, PluginInfo, PluginProcess, Timing};
use moss_host::{ParameterInfo, TimedEdit};
use moss_model::Plugin;

/// What a plugin will answer. The request is under way already or starts with the
/// first poll; a session polls it in each tick. Dropping it cancels nothing but
/// the loading of a plugin.
pub type Reply<T> = Pin<Box<dyn Future<Output = Result<T, PluginError>>>>;

/// Looks whether the answer is there. Ask in every tick until it is, and not again
/// afterwards.
pub(crate) fn answer<T>(reply: &mut Reply<T>) -> Option<Result<T, PluginError>> {
    // Nobody has to be woken: the next tick comes anyway.
    match reply.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(answer) => Some(answer),
        Poll::Pending => None,
    }
}

/// Finds and starts plugins. All calls come from the main thread and must not
/// wait.
pub trait PluginHost {
    /// Whether this computer has the plugin. May change while the search for
    /// plugins goes on.
    fn is_installed(&self, plugin: &Plugin) -> bool;

    /// Whether it is installed in the very version that the project names. Another
    /// one may sound different, so it must not render in the name of somebody who is
    /// not there.
    fn has_same_version(&self, plugin: &Plugin) -> bool {
        self.is_installed(plugin)
    }

    /// Starts a plugin of its own with its first settings.
    ///
    /// `offline` is for a render: its processor is used on another thread, and it
    /// may take as long as it needs.
    fn load_routed(
        &self,
        plugin: &Plugin,
        config: AudioConfig,
        offline: bool,
        _side_chain: bool,
        _outputs: u16,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        self.load(plugin, config, offline)
    }

    fn load(
        &self,
        plugin: &Plugin,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)>;
}

/// The main thread's half of a plugin. See [`PluginProcess`], which is the real
/// one. Dropping it closes the plugin once its processor is gone, too.
pub trait LoadedPlugin {
    fn output_names(&self) -> &[String] {
        &[]
    }
    fn has_side_chain(&self) -> bool {
        false
    }
    fn health(&self) -> Health;
    /// Goes up with every change of the settings.
    fn changes(&self) -> u32;
    fn save_state(&self) -> Reply<Vec<u8>>;
    fn load_state(&self, state: Vec<u8>) -> Reply<()>;
    fn open_editor(&self) -> Reply<()>;
    fn close_editor(&self) -> Reply<()>;
    fn is_editor_open(&self) -> bool;
    fn take_keys(&self) -> Vec<KeyPress>;
    fn take_quit_request(&self) -> bool;
    /// In samples. Can be any number.
    fn latency(&self) -> u32;
    fn timing(&self) -> Timing;

    fn take_edits(&self) -> Vec<TimedEdit> {
        Vec::new()
    }
    fn parameter_revision(&self) -> u32 {
        0
    }
    fn parameters(&self) -> Reply<Vec<ParameterInfo>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn parameter_values(&self, _ids: &[u32]) -> Reply<Vec<f64>> {
        unavailable()
    }
    fn text_of(&self, _id: u32, _value: f64) -> Reply<String> {
        unavailable()
    }
    fn set_parameter(&self, _id: u32, _value: f64) -> Reply<()> {
        unavailable()
    }
}

fn unavailable<T: 'static>() -> Reply<T> {
    Box::pin(std::future::ready(Err(PluginError::Refused(
        "This plug-in has no parameters.".into(),
    ))))
}

impl LoadedPlugin for PluginProcess {
    fn output_names(&self) -> &[String] {
        self.output_names()
    }
    fn has_side_chain(&self) -> bool {
        self.has_side_chain()
    }
    fn take_edits(&self) -> Vec<TimedEdit> {
        self.take_edits()
    }
    fn parameter_revision(&self) -> u32 {
        self.parameter_revision()
    }
    fn parameters(&self) -> Reply<Vec<ParameterInfo>> {
        Box::pin(self.parameters())
    }
    fn parameter_values(&self, ids: &[u32]) -> Reply<Vec<f64>> {
        Box::pin(self.parameter_values(ids))
    }
    fn text_of(&self, id: u32, value: f64) -> Reply<String> {
        Box::pin(self.text_of(id, value))
    }
    fn set_parameter(&self, id: u32, value: f64) -> Reply<()> {
        Box::pin(self.set_parameter(id, value))
    }

    fn health(&self) -> Health {
        self.health()
    }

    fn changes(&self) -> u32 {
        self.changes()
    }

    fn save_state(&self) -> Reply<Vec<u8>> {
        Box::pin(self.save_state())
    }

    fn load_state(&self, state: Vec<u8>) -> Reply<()> {
        Box::pin(self.load_state(state))
    }

    fn open_editor(&self) -> Reply<()> {
        Box::pin(self.open_editor())
    }

    fn close_editor(&self) -> Reply<()> {
        Box::pin(self.close_editor())
    }

    fn is_editor_open(&self) -> bool {
        self.is_editor_open()
    }

    fn take_keys(&self) -> Vec<KeyPress> {
        self.take_keys()
    }

    fn take_quit_request(&self) -> bool {
        self.take_quit_request()
    }

    fn latency(&self) -> u32 {
        self.latency()
    }

    fn timing(&self) -> Timing {
        self.timing()
    }
}

/// The VST3 plugins of this computer, each in a process of its own.
///
/// The window searches for them and says here what it has found.
#[derive(Default)]
pub struct SystemPlugins {
    installed: RefCell<HashMap<[u8; 16], PluginInfo>>,
}

impl SystemPlugins {
    /// Adds what a bundle contains. A plugin that is known already is replaced.
    pub fn add(&self, found: impl IntoIterator<Item = PluginInfo>) {
        let found = found.into_iter().map(|info| (info.class_id, info));
        self.installed.borrow_mut().extend(found);
    }

    /// As a project remembers it.
    pub fn describe(info: &PluginInfo) -> Plugin {
        Plugin {
            class_id: info.class_id,
            name: info.name.clone(),
            vendor: info.vendor.clone(),
            version: info.version.clone(),
            is_instrument: info.is_instrument(),
        }
    }
}

impl PluginHost for SystemPlugins {
    fn is_installed(&self, plugin: &Plugin) -> bool {
        self.installed.borrow().contains_key(&plugin.class_id)
    }

    fn has_same_version(&self, plugin: &Plugin) -> bool {
        let installed = self.installed.borrow();
        let found = installed.get(&plugin.class_id);
        found.is_some_and(|info| info.version == plugin.version)
    }

    fn load(
        &self,
        plugin: &Plugin,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        self.load_routed(plugin, config, offline, false, 0)
    }

    fn load_routed(
        &self,
        plugin: &Plugin,
        config: AudioConfig,
        offline: bool,
        side_chain: bool,
        outputs: u16,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let info = self.installed.borrow().get(&plugin.class_id).cloned();
        let name = plugin.name.clone();
        Box::pin(async move {
            let info = info.ok_or_else(|| {
                PluginError::NotStarted(format!("{name} is not installed on this Mac"))
            })?;
            let (process, processor) =
                PluginProcess::load_with_outputs(&info, config, offline, side_chain, outputs)
                    .await?;
            Ok((Box::new(process) as Box<dyn LoadedPlugin>, processor))
        })
    }
}

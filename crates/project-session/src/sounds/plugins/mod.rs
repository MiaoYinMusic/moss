//! Between a session and plugins, so that tests need none.

pub(super) mod built_in_effects;
pub(super) mod live_instance;
pub(super) mod parameter_recording;
pub(super) mod parameters;
pub(super) mod processor_connection;
pub(super) mod slots;
pub(super) mod state_saver;

use std::cell::RefCell;
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use moss_audio_engine::AudioProcessor;
use moss_plugin_host::{
    AudioConfig, Health, KeyPress, PluginError, PluginInfo, PluginProcess, Timing,
};
use moss_plugin_host::{Format, PluginId};
use moss_plugin_host::{ParameterInfo, TimedEdit};
use moss_project_model::{Device, Plugin, PluginFormat};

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
    fn build(&self, _plugin: &Device) -> Option<([u8; 16], u64)> {
        None
    }
    fn stats_path(&self, _id: PluginId, _build: ([u8; 16], u64)) -> Option<std::path::PathBuf> {
        None
    }
    fn revision(&self) -> u64 {
        0
    }

    /// The cached scan only. Do not load a plug-in to answer this.
    fn installed(&self) -> Vec<Device>;

    /// Whether this computer has the plugin. May change while the search for
    /// plugins goes on.
    fn is_installed(&self, plugin: &Device) -> bool;

    /// Whether the search can still find it. Only asked for one that is not installed.
    fn is_searching(&self, _plugin: &Device) -> bool {
        false
    }

    /// Whether it is installed in the very version that the project names. Another
    /// one may sound different, so it must not render in the name of somebody who is
    /// not there.
    fn has_same_version(&self, plugin: &Device) -> bool {
        self.is_installed(plugin)
    }

    /// Starts a plugin of its own with its first settings.
    ///
    /// `offline` is for a render: its processor is used on another thread, and it
    /// may take as long as it needs.
    fn load_routed(
        &self,
        plugin: &Device,
        config: AudioConfig,
        offline: bool,
        _side_chain: bool,
        _outputs: u16,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        self.load(plugin, config, offline)
    }

    fn load(
        &self,
        plugin: &Device,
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
    /// Whether it has an input for notes.
    fn takes_notes(&self) -> bool {
        false
    }
    /// Whether it has an output for notes.
    fn sends_notes(&self) -> bool {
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
    fn takes_notes(&self) -> bool {
        self.takes_notes()
    }
    fn sends_notes(&self) -> bool {
        self.sends_notes()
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

/// The plugins of this computer, each in a process of its own.
///
/// The window searches for them and says here what it has found.
#[derive(Default)]
pub struct SystemPlugins {
    builds: RefCell<HashMap<PluginId, ([u8; 16], u64)>>,
    revision: std::cell::Cell<u64>,
    installed: RefCell<HashMap<PluginId, PluginInfo>>,
    searching: RefCell<Vec<Format>>,
    check: RefCell<Option<Rc<Check>>>,
}

/// Asked before and after each load. An answer that fails keeps the plug-in from
/// starting, or ends it.
type Check = dyn Fn(&PluginInfo) -> Option<Reply<()>>;

/// Opens files between two checks, since they can change after the first one.
async fn open_checked<T>(
    check: impl Fn() -> Option<Reply<()>>,
    open: impl Future<Output = Result<T, PluginError>>,
) -> Result<T, PluginError> {
    if let Some(before) = check() {
        before.await?;
    }
    let opened = open.await?;
    if let Some(after) = check() {
        after.await?;
    }
    Ok(opened)
}

impl SystemPlugins {
    /// For the builds that agents add: their files must still be the ones that
    /// the person allowed.
    pub fn check_before_load(&self, check: impl Fn(&PluginInfo) -> Option<Reply<()>> + 'static) {
        self.check.replace(Some(Rc::new(check)));
    }

    pub fn set_builds(&self, entries: &[(PluginInfo, [u8; 16], u64)]) {
        let installed = self.installed.borrow();
        let next = entries
            .iter()
            .filter(|(p, _, _)| installed.get(&p.id) == Some(p))
            .map(|(p, hash, n)| (p.id, (*hash, *n)))
            .collect();
        if *self.builds.borrow() != next {
            self.builds.replace(next);
            self.revision.set(self.revision.get() + 1);
        }
    }

    pub fn id(device: &Device) -> Option<PluginId> {
        identity(device)
    }

    /// Adds what a bundle contains. A plugin that is known already is replaced.
    pub fn add(&self, found: impl IntoIterator<Item = PluginInfo>) {
        let found = found.into_iter().map(|info| (info.id, info));
        self.installed.borrow_mut().extend(found);
    }

    /// Replace the list when a registration disappears or is disabled.
    pub fn refresh(&self, found: impl IntoIterator<Item = PluginInfo>) {
        self.installed.borrow_mut().clear();
        self.add(found);
    }

    /// The formats of which more can still be found.
    pub fn set_searching(&self, formats: impl IntoIterator<Item = Format>) {
        self.searching.replace(formats.into_iter().collect());
    }

    /// As a project remembers it.
    pub fn describe(info: &PluginInfo) -> Device {
        let (format, id, class_id) = match info.id.format {
            Format::AudioUnit => (PluginFormat::AudioUnit, String::new(), info.id.class),
            Format::Vst3 => (PluginFormat::Vst3, String::new(), info.id.class),
            Format::Clap => (
                PluginFormat::Clap,
                info.clap_id.clone(),
                PluginId::clap(&info.clap_id).class,
            ),
        };
        Device::Plugin(Plugin {
            format,
            id,
            class_id,
            name: info.name.clone(),
            vendor: info.vendor.clone(),
            version: info.version.clone(),
            is_instrument: info.is_instrument(),
        })
    }
}

fn identity(device: &Device) -> Option<PluginId> {
    let p = device.plugin()?;
    match p.format {
        PluginFormat::Vst3 => Some(PluginId::vst3(p.class_id)),
        PluginFormat::AudioUnit => Some(PluginId::audio_unit(p.class_id)),
        PluginFormat::Clap => Some(PluginId::clap(&p.id)),
        PluginFormat::Other(_) => None,
    }
}

impl PluginHost for SystemPlugins {
    fn build(&self, plugin: &Device) -> Option<([u8; 16], u64)> {
        self.builds.borrow().get(&identity(plugin)?).copied()
    }
    fn stats_path(&self, id: PluginId, build: ([u8; 16], u64)) -> Option<std::path::PathBuf> {
        if self.builds.borrow().get(&id) != Some(&build) {
            return None;
        }
        Some(
            self.installed
                .borrow()
                .get(&id)?
                .path
                .with_file_name(format!("{id}.stats")),
        )
    }
    fn revision(&self) -> u64 {
        self.revision.get()
    }

    fn installed(&self) -> Vec<Device> {
        self.installed
            .borrow()
            .values()
            .map(Self::describe)
            .collect()
    }

    fn is_installed(&self, plugin: &Device) -> bool {
        identity(plugin).is_some_and(|id| self.installed.borrow().contains_key(&id))
    }

    fn is_searching(&self, plugin: &Device) -> bool {
        identity(plugin).is_some_and(|id| self.searching.borrow().contains(&id.format))
    }

    fn has_same_version(&self, plugin: &Device) -> bool {
        let installed = self.installed.borrow();
        identity(plugin)
            .and_then(|id| installed.get(&id))
            .is_some_and(|info| plugin.plugin().is_some_and(|p| info.version == p.version))
    }

    fn load(
        &self,
        plugin: &Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        self.load_routed(plugin, config, offline, false, 0)
    }

    fn load_routed(
        &self,
        plugin: &Device,
        config: AudioConfig,
        offline: bool,
        side_chain: bool,
        outputs: u16,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let info = identity(plugin).and_then(|id| self.installed.borrow().get(&id).cloned());
        let check = self.check.borrow().clone();
        let name = plugin.name().to_owned();
        Box::pin(async move {
            let info = info.ok_or_else(|| {
                PluginError::NotStarted(format!(
                    "{name} is not installed on this {computer}",
                    computer = crate::computer!()
                ))
            })?;
            let open =
                PluginProcess::load_with_outputs(&info, config, offline, side_chain, outputs);
            let check = || check.as_ref()?(&info);
            let (process, processor) = open_checked(check, open).await?;
            Ok((Box::new(process) as Box<dyn LoadedPlugin>, processor))
        })
    }
}

#[test]
fn take_over_requires_the_installed_format_even_when_name_and_class_match() {
    let info = PluginInfo {
        path: "Keys.vst3".into(),
        id: (*b"aumukeysMssT\0\0\0\0").into(),
        clap_id: String::new(),
        name: "Keys".into(),
        vendor: "Test".into(),
        version: "1".into(),
        categories: "Instrument".into(),
    };
    let unit = PluginInfo {
        path: "au:fixture".into(),
        id: PluginId::audio_unit(info.id.class),
        ..info.clone()
    };
    let vst = SystemPlugins::describe(&info);
    let au = SystemPlugins::describe(&unit);
    let host = SystemPlugins::default();
    host.add([info]);
    assert!(host.is_installed(&vst));
    assert!(!host.is_installed(&au));
    assert!(!host.has_same_version(&au));
    host.refresh([unit]);
    assert!(host.has_same_version(&au));
    assert!(!host.is_installed(&vst));
}

#[test]
fn clap_identity_comes_from_the_public_id_on_both_sides() {
    let id = "com.u-he.diva";
    let expected = PluginId::clap(id);
    let mut info = PluginInfo {
        path: "Diva.clap".into(),
        id: expected,
        clap_id: id.into(),
        name: "Diva".into(),
        vendor: "u-he".into(),
        version: "1".into(),
        categories: "Instrument".into(),
    };
    info.id.class = [0; 16];
    let mut device = SystemPlugins::describe(&info);
    assert_eq!(identity(&device), Some(expected));
    let Device::Plugin(p) = &mut device else {
        panic!()
    };
    assert_eq!(p.class_id, expected.class);
    p.class_id = [1; 16];
    let bytes = postcard::to_stdvec(&device).unwrap();
    let read: Device = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(read.plugin().unwrap().class_id, expected.class);
    let host = SystemPlugins::default();
    info.id = expected;
    host.add([info]);
    assert!(host.has_same_version(&read));
}

#[test]
fn a_failed_check_keeps_the_plugin_from_starting() {
    let info = PluginInfo {
        path: "Gain.clap".into(),
        id: PluginId::clap("org.gain"),
        clap_id: "org.gain".into(),
        name: "Gain".into(),
        vendor: "Me".into(),
        version: "1".into(),
        categories: "Fx".into(),
    };
    let host = SystemPlugins::default();
    host.add([info.clone()]);
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = asked.clone();
    host.check_before_load(move |p| {
        seen.set(seen.get() + 1);
        let refused = async { Err(PluginError::NotAllowed("Gain changed".into())) };
        (p.path == info.path).then(|| Box::pin(refused) as Reply<()>)
    });
    let config = AudioConfig {
        sample_rate: crate::SAMPLE_RATE,
        buffer_frames: 512,
    };
    let device = SystemPlugins::describe(&host.installed.borrow()[&PluginId::clap("org.gain")]);
    let mut reply = host.load(&device, config, false);
    // A process would take longer than the first poll.
    let Some(Err(PluginError::NotAllowed(why))) = answer(&mut reply) else {
        panic!("the check must answer first");
    };
    assert_eq!((why.as_str(), asked.get()), ("Gain changed", 1));
}

#[test]
fn files_that_change_while_a_plugin_opens_end_it() {
    let is_changed = std::cell::Cell::new(false);
    let process = Rc::new(());
    let check = || {
        let answer = match is_changed.get() {
            true => Err(PluginError::NotAllowed("Gain changed".into())),
            false => Ok(()),
        };
        Some(Box::pin(std::future::ready(answer)) as Reply<()>)
    };
    let open = |changes| {
        let (process, is_changed) = (process.clone(), &is_changed);
        async move {
            is_changed.set(changes);
            Ok(process)
        }
    };
    for changes in [false, true] {
        let mut loading = std::pin::pin!(open_checked(check, open(changes)));
        let answer = loading
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        let Poll::Ready(answer) = answer else {
            panic!("nothing waits");
        };
        assert_eq!(answer.is_err(), changes);
        assert_eq!(Rc::strong_count(&process), if changes { 1 } else { 2 });
    }
}

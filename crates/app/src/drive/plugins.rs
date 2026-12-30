//! The plugins of a hidden Moss. They sound as always, but their windows, which
//! belong to other processes, would still appear on the screen. So they only say
//! that they are open.

use std::cell::Cell;
use std::rc::Rc;

use moss_audio_engine::AudioProcessor;
use moss_plugin_host::{ParameterInfo, TimedEdit, Timing};
use moss_project_session::{AudioConfig, Health, KeyPress, LoadedPlugin, PluginHost, Reply};

pub struct WithoutWindows(pub Rc<dyn PluginHost>);

impl PluginHost for WithoutWindows {
    fn build(&self, plugin: &moss_project_model::Device) -> Option<([u8; 16], u64)> {
        self.0.build(plugin)
    }

    fn stats_path(
        &self,
        id: moss_plugin_host::PluginId,
        build: ([u8; 16], u64),
    ) -> Option<std::path::PathBuf> {
        self.0.stats_path(id, build)
    }

    fn revision(&self) -> u64 {
        self.0.revision()
    }

    fn installed(&self) -> Vec<moss_project_model::Device> {
        self.0.installed()
    }

    fn is_installed(&self, plugin: &moss_project_model::Device) -> bool {
        self.0.is_installed(plugin)
    }

    fn is_searching(&self, plugin: &moss_project_model::Device) -> bool {
        self.0.is_searching(plugin)
    }

    fn has_same_version(&self, plugin: &moss_project_model::Device) -> bool {
        self.0.has_same_version(plugin)
    }

    fn load(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let loading = self.0.load(plugin, config, offline);
        // EditorWindow suppresses ordering the actual child window on screen.
        if matches!(
            plugin.plugin_key(),
            Some(moss_project_model::PluginKey::AudioUnit(_))
        ) && std::env::var_os("MOSS_TEST_HIDDEN_EDITOR").is_some()
        {
            return loading;
        }
        Box::pin(async move {
            let (plugin, processor) = loading.await?;
            let is_open = Cell::new(false);
            let plugin: Box<dyn LoadedPlugin> = Box::new(WithoutWindow { plugin, is_open });
            Ok((plugin, processor))
        })
    }
}

#[test]
fn hiding_windows_does_not_make_another_version_a_match() {
    use moss_project_session::{PluginInfo, SystemPlugins};

    let info = PluginInfo {
        id: [1; 16].into(),
        clap_id: String::new(),
        name: "Keys".into(),
        categories: "Instrument".into(),
        vendor: "Test".into(),
        path: "Keys.vst3".into(),
        version: "2".into(),
    };
    let mut saved = SystemPlugins::describe(&info);
    let installed = Rc::new(SystemPlugins::default());
    installed.add([info]);
    let hidden = WithoutWindows(installed);
    assert!(hidden.has_same_version(&saved));
    let moss_project_model::Device::Plugin(p) = &mut saved else {
        panic!()
    };
    p.version = "1".into();
    assert!(hidden.is_installed(&saved));
    assert!(!hidden.has_same_version(&saved));
}

struct WithoutWindow {
    plugin: Box<dyn LoadedPlugin>,
    is_open: Cell<bool>,
}

impl WithoutWindow {
    fn pretend(&self, is_open: bool) -> Reply<()> {
        self.is_open.set(is_open);
        Box::pin(std::future::ready(Ok(())))
    }
}

impl LoadedPlugin for WithoutWindow {
    fn open_editor(&self) -> Reply<()> {
        self.pretend(true)
    }

    fn close_editor(&self) -> Reply<()> {
        self.pretend(false)
    }

    fn is_editor_open(&self) -> bool {
        self.is_open.get()
    }

    fn health(&self) -> Health {
        self.plugin.health()
    }

    fn changes(&self) -> u32 {
        self.plugin.changes()
    }

    fn save_state(&self) -> Reply<Vec<u8>> {
        self.plugin.save_state()
    }

    fn load_state(&self, state: Vec<u8>) -> Reply<()> {
        self.plugin.load_state(state)
    }

    fn take_keys(&self) -> Vec<KeyPress> {
        self.plugin.take_keys()
    }

    fn take_quit_request(&self) -> bool {
        self.plugin.take_quit_request()
    }

    fn latency(&self) -> u32 {
        self.plugin.latency()
    }

    fn timing(&self) -> Timing {
        self.plugin.timing()
    }

    fn take_edits(&self) -> Vec<TimedEdit> {
        self.plugin.take_edits()
    }

    fn parameter_revision(&self) -> u32 {
        self.plugin.parameter_revision()
    }

    fn parameters(&self) -> Reply<Vec<ParameterInfo>> {
        self.plugin.parameters()
    }

    fn parameter_values(&self, ids: &[u32]) -> Reply<Vec<f64>> {
        self.plugin.parameter_values(ids)
    }

    fn text_of(&self, id: u32, value: f64) -> Reply<String> {
        self.plugin.text_of(id, value)
    }

    fn set_parameter(&self, id: u32, value: f64) -> Reply<()> {
        self.plugin.set_parameter(id, value)
    }
}

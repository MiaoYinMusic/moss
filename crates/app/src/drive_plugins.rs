//! The plugins of a hidden Moss. They sound as always, but their windows, which
//! belong to other processes, would still appear on the screen. So they only say
//! that they are open.

use std::cell::Cell;
use std::rc::Rc;

use moss_engine::AudioProcessor;
use moss_host::Timing;
use moss_model::Plugin;
use moss_session::{AudioConfig, Health, KeyPress, LoadedPlugin, PluginHost, Reply};

pub struct WithoutWindows(pub Rc<dyn PluginHost>);

impl PluginHost for WithoutWindows {
    fn is_installed(&self, plugin: &Plugin) -> bool {
        self.0.is_installed(plugin)
    }

    fn has_same_version(&self, plugin: &Plugin) -> bool {
        self.0.has_same_version(plugin)
    }

    fn load(
        &self,
        plugin: &Plugin,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let loading = self.0.load(plugin, config, offline);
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
    use moss_session::{PluginInfo, SystemPlugins};

    let info = PluginInfo {
        class_id: [1; 16],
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
    saved.version = "1".into();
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
}

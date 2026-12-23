//! CLAP hosting in the child. The audio thread gives up the whole layout
//! before the main thread deactivates a plugin.
#[allow(dead_code)]
mod abi;
mod audio;
pub(crate) mod bundle;
mod editor;
mod events;
mod host;
mod parameters;
mod state;

use crate::{
    AudioConfig, HostError, PluginId, PluginInfo, hosted::Hosted, parameters::Catalog,
    parameters::gestures::EditQueue, process::KeyQueue,
};
use abi::*;
use audio::{Layout, Processor};
use parameters::Parameters;
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::Ordering::{Acquire, Relaxed, Release},
};

// Keep the requested name and the type of its result together.
macro_rules! extensions {
    ($($method:ident: $ty:ty = $name:ident),* $(,)?) => {
        impl Plugin {
            $(
                fn $method(&self) -> Option<&$ty> {
                    // SAFETY: initialized plugin. Each extension table has its
                    // declared type and remains valid until destroy.
                    unsafe { self.get_extension?(self, $name.as_ptr()).cast::<$ty>().as_ref() }
                }
            )*
        }
    };
}

extensions!(
    params: PluginParams = EXT_PARAMS,
    state: PluginState = EXT_STATE,
    audio_ports: PluginAudioPorts = EXT_AUDIO_PORTS,
    note_ports: PluginNotePorts = EXT_NOTE_PORTS,
    gui: PluginGui = EXT_GUI,
    latency: PluginLatency = EXT_LATENCY,
    tail: PluginTail = EXT_TAIL,
    render: PluginRender = EXT_RENDER,
    timers: PluginTimerSupport = EXT_TIMER_SUPPORT,
);

#[cfg(not(test))]
use crate::main_thread::MainThreadDrop as Owner;
// Unit tests have their own main thread, outside AppKit.
#[cfg(test)]
type Owner<T> = Box<T>;
type Shared = Arc<Owner<Instance>>;
type Flush = unsafe extern "C" fn(*const Plugin, *const InputEvents, *const OutputEvents);

struct Instance {
    _module: Option<Rc<bundle::Module>>,
    _host: Box<Host>,
    requests: Box<host::Requests>,
    raw: *const Plugin,
    rate: f64,
    frames: usize,
    flush: Option<Flush>,
}

impl Instance {
    fn plugin(&self) -> &Plugin {
        // SAFETY: checked on creation, owned until destroy.
        unsafe { &*self.raw }
    }
    fn deactivate(&self) {
        if self.requests.active.swap(false, Acquire)
            && let Some(call) = self.plugin().deactivate
        {
            // SAFETY: main thread after audio has stopped.
            unsafe { call(self.raw) }
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.deactivate();
        if let Some(destroy) = self.plugin().destroy {
            // SAFETY: last owner on main, inactive, host still alive.
            unsafe { destroy(self.raw) }
        }
        self.requests.print_logs();
    }
}

pub(crate) struct Main {
    info: PluginInfo,
    offline: bool,
    parameters: RefCell<Rc<Parameters>>,
    revision: Cell<u32>,
    latency: Cell<u32>,
    tail: Cell<u32>,
    side_chain: Cell<bool>,
    note_ports: Cell<u32>,
    names: Vec<String>,
    edits: RefCell<rtrb::Producer<(u32, f64)>>,
    stopped: RefCell<rtrb::Consumer<Layout>>,
    ready: RefCell<rtrb::Producer<Layout>>,
    failed: Cell<bool>,
    /// The last activation itself asked for this one.
    again: Cell<bool>,
    keys: Cell<Option<&'static KeyQueue>>,
    editor: RefCell<Option<Rc<editor::Editor>>>,
    instance: Shared,
}

pub(crate) fn load(
    info: &PluginInfo,
    config: AudioConfig,
    offline: bool,
) -> Result<(Main, Box<Processor>), HostError> {
    let module = bundle::load(&info.path)?;
    // SAFETY: factory remains valid while the module is held.
    let factory = unsafe { &*module.factory };
    create(info, config, offline, factory, Some(module))
}

fn create(
    info: &PluginInfo,
    config: AudioConfig,
    offline: bool,
    factory: &PluginFactory,
    module: Option<Rc<bundle::Module>>,
) -> Result<(Main, Box<Processor>), HostError> {
    if !bundle::valid_id(&info.clap_id) || PluginId::clap(&info.clap_id) != info.id {
        return Err(HostError::Load("invalid CLAP id".into()));
    }
    let id =
        CString::new(info.clap_id.as_str()).map_err(|_| HostError::Unsupported("valid CLAP id"))?;
    let requests = host::Requests::new();
    let host = requests.host();
    let create = factory
        .create_plugin
        .ok_or(HostError::Unsupported("CLAP factory method"))?;
    // SAFETY: host and requests are stable through destroy, id through creation.
    let raw = unsafe { create(factory, &*host, id.as_ptr()) };
    if raw.is_null() {
        return Err(HostError::Load("CLAP creation failed".into()));
    }
    let mut instance = Instance {
        _module: module,
        _host: host,
        requests,
        raw,
        rate: config.sample_rate,
        frames: (config.buffer_frames as usize).clamp(1, moss_audio_engine::MAX_BLOCK),
        flush: None,
    };
    let p = instance.plugin();
    if p.destroy.is_none()
        || p.activate.is_none()
        || p.deactivate.is_none()
        || p.start_processing.is_none()
        || p.stop_processing.is_none()
        || p.process.is_none()
    {
        return Err(HostError::Unsupported("complete CLAP interface"));
    }
    // SAFETY: first call on the newly created plugin, main thread.
    if !unsafe { p.init.is_some_and(|init| init(p)) } {
        return Err(HostError::Load("CLAP init failed".into()));
    }
    instance.flush = p.params().and_then(|ext| ext.flush);
    #[allow(clippy::arc_with_non_send_sync)]
    let instance = Arc::new(Owner::new(instance));
    let (edits, rx) = rtrb::RingBuffer::new(1);
    let (stopped_tx, stopped) = rtrb::RingBuffer::new(1);
    let (ready, ready_rx) = rtrb::RingBuffer::new(1);
    let mut main = Main {
        info: info.clone(),
        offline,
        parameters: RefCell::default(),
        revision: Cell::default(),
        latency: Cell::default(),
        tail: Cell::default(),
        side_chain: Cell::default(),
        note_ports: Cell::default(),
        names: vec![],
        edits: RefCell::new(edits),
        stopped: RefCell::new(stopped),
        ready: RefCell::new(ready),
        failed: Cell::default(),
        again: Cell::default(),
        keys: Cell::default(),
        editor: RefCell::default(),
        instance,
    };
    let layout = main.activate()?;
    main.names = layout.names();
    let processor = Processor::new(
        main.instance.clone(),
        layout,
        offline,
        ready_rx,
        stopped_tx,
        rx,
    );
    Ok((main, Box::new(processor)))
}

impl Main {
    fn params(&self) -> Rc<Parameters> {
        self.parameters.borrow().clone()
    }
    fn p(&self) -> &Plugin {
        self.instance.plugin()
    }
    fn requests(&self) -> &host::Requests {
        &self.instance.requests
    }

    fn refresh(&self) {
        let parameters = Parameters::read(self.p());
        self.parameters.replace(Rc::new(parameters));
        self.revision.set(self.revision.get().wrapping_add(1));
    }

    fn activate(&self) -> Result<Layout, HostError> {
        let p = self.p();
        if let Some(set) = p.render().and_then(|r| r.set) {
            let mode = if self.offline {
                RENDER_OFFLINE
            } else {
                RENDER_REALTIME
            };
            // SAFETY: main thread before activation.
            unsafe { set(p, mode) };
        }
        self.requests().rescan.store(0, Relaxed);
        self.refresh();
        let layout = Layout::new(p, !self.info.is_instrument(), self.params().ranges.clone())?;
        // SAFETY: inactive plugin, main thread. Accept every engine block size.
        if !unsafe {
            p.activate.is_some_and(|call| {
                call(
                    p,
                    self.instance.rate,
                    1,
                    moss_audio_engine::MAX_BLOCK as u32,
                )
            })
        } {
            return Err(HostError::Load("CLAP activation failed".into()));
        }
        self.requests().active.store(true, Release);
        self.side_chain.set(layout.side_chain());
        self.note_ports.set(layout.note_ports());
        self.read_timing();
        Ok(layout)
    }

    fn read_timing(&self) {
        let p = self.p();
        if self.requests().active.load(Acquire) {
            // SAFETY: main thread, active plugin.
            self.latency.set(
                p.latency()
                    .and_then(|a| a.get)
                    .map_or(0, |get| unsafe { get(p) }),
            );
        }
        // SAFETY: main thread, initialized plugin.
        let tail = p
            .tail()
            .and_then(|t| t.get)
            .map_or(0, |get| unsafe { get(p) });
        // An endless tail must still let an offline bounce finish.
        self.tail.set(if tail >= i32::MAX as u32 {
            (30. * self.instance.rate) as u32
        } else {
            tail
        });
    }

    fn service(&self) {
        let r = self.requests();
        let p = self.p();
        r.print_logs();
        if r.callback.swap(false, Acquire)
            && let Some(call) = p.on_main_thread
        {
            // SAFETY: requested callback, main thread.
            unsafe { call(p) }
        }
        for id in r.due() {
            if r.registered(id)
                && let Some(call) = p.timers().and_then(|t| t.on_timer)
            {
                // SAFETY: main run loop, still registered, timer list released.
                unsafe { call(p, id) }
            }
        }
        let stopped = self.stopped.borrow_mut().pop().is_ok();
        if stopped {
            self.instance.deactivate();
            // What was asked for until now is met by this activation.
            r.restart.store(false, Release);
            match self.activate() {
                Ok(layout) => {
                    // Some ask again in every activation and would never play.
                    let asks = r.restart.load(Acquire);
                    if asks && self.again.replace(!self.again.get()) {
                        r.restart.store(false, Release)
                    } else if !asks {
                        self.again.set(false)
                    }
                    r.resume.store(true, Release);
                    let _ = self.ready.borrow_mut().push(layout);
                }
                Err(e) => {
                    self.failed.set(true);
                    let _ = std::io::Write::write_fmt(
                        &mut std::io::stderr(),
                        format_args!("CLAP restart failed: {e}\n"),
                    );
                }
            }
        } else {
            let flags = r.rescan.swap(0, Acquire);
            if flags & PARAM_RESCAN_INFO != 0 {
                self.refresh()
            } else if flags != 0 {
                self.revision.set(self.revision.get().wrapping_add(1))
            }
        }
        if r.timing.swap(false, Acquire) {
            self.read_timing()
        }
    }
}

impl Hosted for Main {
    fn connect(&self, keys: &'static KeyQueue) {
        self.keys.set(Some(keys))
    }
    fn has_failed(&self) -> bool {
        self.failed.get()
    }
    fn needs_audio(&self) -> bool {
        let r = self.requests();
        !self.failed.get()
            && (r.restart.load(Acquire)
                || r.resume.load(Acquire)
                || r.flush.load(Acquire)
                || r.process.load(Acquire))
    }
    fn latency(&self) -> u32 {
        self.latency.get()
    }
    fn tail_frames(&self) -> u32 {
        self.tail.get()
    }
    fn has_side_chain(&self) -> bool {
        self.side_chain.get()
    }
    fn note_ports(&self) -> u32 {
        self.note_ports.get()
    }
    fn output_names(&self) -> &[String] {
        &self.names
    }
    fn changes(&self) -> u32 {
        self.requests().changes.load(Relaxed)
    }
    fn parameter_revision(&self) -> u32 {
        self.revision.get()
    }
    fn setting(&self) -> bool {
        let r = self.requests();
        // A state can request new ports. Do not release the first offline
        // block until its replacement layout is ready.
        r.setting.load(Acquire) || (!self.failed.get() && r.restart.load(Acquire))
    }
    fn take_refusal(&self) -> bool {
        self.requests().refused.swap(false, Relaxed)
    }
    fn idle(&self, queue: &EditQueue) {
        self.service();
        for edit in self.requests().edits.take() {
            queue.push(edit);
        }
        self.follow_editor();
    }
    fn catalog(&self) -> Rc<Catalog> {
        self.params().catalog.clone()
    }
    fn values(&self, ids: &[u32]) -> Result<Vec<f64>, String> {
        self.params().values(self.p(), ids)
    }
    fn text_of(&self, id: u32, n: f64) -> Result<String, String> {
        self.params().text(self.p(), id, n)
    }
    fn value_of(&self, id: u32, s: &str) -> Result<f64, String> {
        self.params().parse(self.p(), id, s)
    }
    fn set_parameter(&self, id: u32, n: f64) -> Result<(), String> {
        let range = self.params().range(id)?;
        if range.readonly || range.plain(n).is_none() {
            return Err("Invalid or read-only parameter".into());
        }
        if self.failed.get() || self.instance.flush.is_none() {
            return Err("The plug-in cannot receive parameter changes.".into());
        }
        let r = self.requests();
        if r.setting.swap(true, Acquire) {
            return Err("The plug-in is busy.".into());
        }
        if self.edits.borrow_mut().push((id, n)).is_err() {
            r.setting.store(false, Release);
            return Err("The plug-in is busy.".into());
        }
        r.changes.fetch_add(1, Relaxed);
        Ok(())
    }
    fn save_state(&self) -> Result<Vec<u8>, HostError> {
        state::save(self.p(), self.info.id)
    }
    fn load_state(&self, bytes: &[u8], queue: &EditQueue) -> Result<(), HostError> {
        self.idle(queue);
        let r = self.requests();
        // Once more afterwards: a block can have used it up meanwhile.
        r.loaded.store(true, Release);
        let result = state::load(self.p(), self.info.id, bytes);
        r.loaded.store(true, Release);
        r.flush.store(true, Release);
        result?;
        self.refresh();
        self.read_timing();
        Ok(())
    }
    fn open_editor(&self, keys: &'static KeyQueue) -> Result<(), HostError> {
        self.show(keys)
    }
    fn close_editor(&self) {
        self.close()
    }
    fn is_editor_open(&self) -> bool {
        self.visible()
    }
}

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;

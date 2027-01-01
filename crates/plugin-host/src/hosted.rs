//! The two halves of a plug-in in the child. Only loading selects a format.
use moss_audio_engine::AudioProcessor;
use std::rc::Rc;

use crate::parameters::Catalog;
use crate::parameters::gestures::EditQueue;
use crate::{AudioConfig, Format, HostError, PluginInfo};

pub(crate) trait Hosted {
    fn connect(&self, _keys: &'static crate::process::KeyQueue) {}
    fn needs_audio(&self) -> bool {
        false
    }
    /// It will never play again.
    fn has_failed(&self) -> bool {
        false
    }
    fn parameter_revision(&self) -> u32;
    fn tail_frames(&self) -> u32 {
        0
    }
    fn setting(&self) -> bool {
        false
    }
    fn take_refusal(&self) -> bool {
        false
    }
    /// Whether it has an input for another track to steer it.
    fn has_side_chain(&self) -> bool {
        false
    }
    /// See [`note_ports`](crate::process::note_ports).
    fn note_ports(&self) -> u32;
    /// All stereo outputs, the main one first. Empty if there is only that.
    fn output_names(&self) -> &[String] {
        &[]
    }
    fn latency(&self) -> u32;
    fn changes(&self) -> u32;
    fn idle(&self, queue: &EditQueue);
    fn catalog(&self) -> Rc<Catalog>;
    fn values(&self, ids: &[u32]) -> Result<Vec<f64>, String>;
    fn text_of(&self, id: u32, value: f64) -> Result<String, String>;
    fn value_of(&self, id: u32, text: &str) -> Result<f64, String>;
    fn set_parameter(&self, id: u32, value: f64) -> Result<(), String>;
    fn open_editor(&self, keys: &'static crate::process::KeyQueue) -> Result<(), HostError>;
    fn close_editor(&self);
    fn is_editor_open(&self) -> bool;
    /// False while the processor still owes edits needed by a snapshot.
    fn prepare_save(&self, _queue: &EditQueue) -> bool {
        true
    }
    fn save_state(&self) -> Result<Vec<u8>, HostError>;
    /// True reserves the next call to `load_state`.
    fn prepare_load(&self) -> bool {
        true
    }
    fn load_state(&self, state: &[u8], queue: &EditQueue) -> Result<(), HostError>;
}

pub(crate) trait HostedProcessor: AudioProcessor {
    /// Whether the plug-in has refused the last block, which is silent then.
    fn has_refused(&self) -> bool {
        false
    }
    fn flush(&mut self) {}
    fn stop(&mut self) {}
}

impl HostedProcessor for crate::vst3::processor::Processor {
    fn has_refused(&self) -> bool {
        self.refused
    }
    fn flush(&mut self) {
        self.flush_if_idle();
    }
}

type Loaded = (Rc<dyn Hosted>, Box<dyn HostedProcessor>);

pub(crate) fn load(
    info: &PluginInfo,
    config: AudioConfig,
    offline: bool,
    side_chain: bool,
    outputs: u16,
) -> Result<Loaded, HostError> {
    match info.id.format {
        Format::Vst3 => {
            let (plugin, processor) =
                crate::vst3::controller::Plugin::load(info, config, offline, side_chain, outputs)?;
            Ok((Rc::new(plugin), processor))
        }
        Format::Clap => {
            let (plugin, processor) = crate::clap::load(info, config, offline)?;
            Ok((Rc::new(plugin), processor))
        }
        Format::AudioUnit => {
            let (plugin, processor) = crate::audio_units::Plugin::load(info, config, offline)?;
            Ok((Rc::new(plugin), processor))
        }
    }
}

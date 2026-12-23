//! The COM objects that a VST3 host provides to plugins.
//!
//! COM methods take `&self`, so state lives in cells. A panic in one of these
//! methods would abort the process; arguments come from the plugin and are
//! checked.

mod events;
mod handler;
mod host;
mod parameters;
mod stream;

use vst3::{Class, ComWrapper, Interface};

pub use events::{EventList, SentEvents};
pub use handler::ComponentHandler;
pub use host::HostApplication;
pub use parameters::ParameterChanges;
pub use stream::MemoryStream;

/// A borrowed interface pointer, valid while `object` lives.
pub fn interface<C: Class, I: Interface>(object: &ComWrapper<C>) -> *mut I {
    object
        .as_com_ref::<I>()
        .expect("the interface is in the class's list")
        .as_ptr()
}

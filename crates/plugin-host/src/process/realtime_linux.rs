use std::time::Duration;

/// Plug-ins are not loaded on Linux and Windows yet, so no plug-in thread asks for this.
pub fn make_realtime(_period: Duration) -> bool {
    false
}

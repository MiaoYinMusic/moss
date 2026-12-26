//! Plug-ins are not loaded on Linux and Windows yet, so a plug-in process only says so.

pub fn run() -> ! {
    eprintln!("moss-host: plug-ins are not available on this system yet");
    std::process::exit(1)
}

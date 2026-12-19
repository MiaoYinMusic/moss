//! Plug-ins are not loaded on Linux yet, so a plug-in process only says so.

pub fn run() -> ! {
    eprintln!("moss-host: plug-ins are not available on Linux yet");
    std::process::exit(1)
}

//! Linux has no default plug-in folders, not even from `CLAP_PATH`.
#![cfg(target_os = "linux")]

use moss_plugin_host::default_plugin_dirs;

#[test]
fn linux_has_no_default_plugin_folders_even_with_clap_path() {
    // SAFETY: the only test in this binary, so no other thread reads the environment.
    unsafe { std::env::set_var("CLAP_PATH", "/opt/clap:/usr/lib/clap") };

    assert_eq!(default_plugin_dirs(), Vec::<std::path::PathBuf>::new());
}

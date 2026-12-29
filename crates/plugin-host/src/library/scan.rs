//! Find bundles and request isolated scans.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::{env, fs, process};

use crate::library::scan_process::{self, Outcome};
use crate::process::executable;
use crate::{PluginInfo, vst3::bundle};

/// Set only for scan children. Its value is the bundle to scan.
const SCAN_VARIABLE: &str = "MOSS_SCAN_BUNDLE";

/// Why a bundle is not usable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// The bundle has no code for this Mac's processor.
    WrongArchitecture,
    TimedOut,
    /// The child process died while loading the bundle. Contains how.
    Crashed(String),
    /// The bundle was rejected, or the scan could not be run. Contains why.
    Failed(String),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::WrongArchitecture => f.write_str("not built for this Mac's processor"),
            ScanError::TimedOut => f.write_str("did not finish loading in time"),
            ScanError::Crashed(how) => write!(f, "crashed while loading ({how})"),
            ScanError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ScanError {}

/// The system-wide VST3 folder.
pub fn default_plugin_dir() -> &'static Path {
    Path::new("/Library/Audio/Plug-Ins/VST3")
}

/// Lists VST3 and CLAP bundles below `root`, sorted by file name. Runs no plugin
/// code. Folders that cannot be read are skipped. Any thread.
pub fn find_bundles(root: &Path) -> Vec<PathBuf> {
    let mut bundles = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_bundle = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("vst3"));
            if is_bundle || is_clap(&path) {
                if path.is_dir() {
                    bundles.push(path);
                }
            } else if entry.file_type().is_ok_and(|t| t.is_dir()) {
                // Linked folders are not followed, they could form a cycle.
                folders.push(path);
            }
        }
    }
    bundles.sort_by_cached_key(|path| {
        let name = path.file_name().unwrap_or_default();
        (name.to_string_lossy().to_lowercase(), path.clone())
    });
    bundles
}

/// Lists the plugins in a bundle by loading it in a child process, which is
/// killed after `timeout`. Any thread; blocks.
///
/// The child is this same program, so `main` must begin with
/// [`run_child_if_requested`](crate::run_child_if_requested).
pub fn scan_bundle(path: &Path, timeout: Duration) -> Result<Vec<PluginInfo>, ScanError> {
    scan(path, timeout, None)
}

pub fn scan_build(
    path: &Path,
    timeout: Duration,
) -> Result<Vec<PluginInfo>, (ScanError, Vec<String>)> {
    scan_build_until_cancelled(path, timeout, &AtomicBool::new(false))
}

pub fn scan_build_until_cancelled(
    path: &Path,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Vec<PluginInfo>, (ScanError, Vec<String>)> {
    let deadline = std::time::Instant::now() + timeout;
    let log = Default::default();
    let pipe = crate::plugin_check::capture(&log)
        .map_err(|e| (ScanError::Failed(e.to_string()), vec![]))?;
    scan(path, timeout, Some((pipe, cancelled)))
        .map_err(|e| (e, crate::plugin_check::last_lines(&log, deadline)))
}

fn scan(
    path: &Path,
    timeout: Duration,
    stderr: Option<(std::process::Stdio, &AtomicBool)>,
) -> Result<Vec<PluginInfo>, ScanError> {
    let failed = |e: std::io::Error| ScanError::Failed(format!("the scan could not run: {e}"));
    if env::var_os(SCAN_VARIABLE).is_some() {
        // Without this check, a program that forgets the call in `main` would
        // start copies of itself without end.
        return Err(ScanError::Failed(
            "main() must call run_child_if_requested() first".into(),
        ));
    }
    if bundle::is_for_another_architecture(path) {
        return Err(ScanError::WrongArchitecture);
    }
    let mut command = executable::in_english().map_err(failed)?;
    command.env(SCAN_VARIABLE, path);
    let result = if let Some((stderr, cancelled)) = stderr {
        let result =
            scan_process::run_with_stderr(command, timeout, stderr, cancelled).map_err(failed)?;
        match result.status {
            None => return Err(ScanError::TimedOut),
            Some(status) if !status.success() => {
                return Err(ScanError::Crashed(status.to_string()));
            }
            _ => result,
        }
    } else {
        scan_process::run(command, timeout).map_err(failed)?
    };
    interpret(path, result)
}

/// In `main()`: if this process was started by [`scan_bundle`], scans the bundle,
/// reports the result and exits.
pub fn run_child_if_requested() {
    if let Some(bundle) = env::var_os(SCAN_VARIABLE) {
        crate::file_limit::restore();
        background_priority();
        scan_process::exit_with_parent();
        report_classes(&bundle);
        bundle::shutdown();
        process::exit(0);
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn background_priority() {
    // SAFETY: the QoS hint applies only to this thread, at a valid priority.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn background_priority() {}

pub(crate) fn is_clap(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
}

#[cfg(target_os = "macos")]
fn report_classes(bundle: &OsStr) {
    if Path::new(bundle)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("component"))
    {
        match crate::audio_units::registry::bundle_units(Path::new(bundle)) {
            Ok(units) => {
                for unit in units {
                    let p = unit.info;
                    scan_process::report(&[
                        "unit",
                        &class_id_to_hex(&p.id.class),
                        &p.name,
                        &p.vendor,
                        &p.version,
                        &p.categories,
                    ]);
                }
                scan_process::report(&["done"]);
            }
            Err(e) => scan_process::report(&["failed", &e.to_string()]),
        }
        return;
    }
    if is_clap(Path::new(bundle)) {
        match crate::clap::bundle::scan(Path::new(bundle)) {
            Ok(plugins) => {
                for p in plugins {
                    scan_process::report(&[
                        "clap",
                        &p.clap_id,
                        &p.name,
                        &p.vendor,
                        &p.version,
                        &p.categories,
                    ]);
                }
                scan_process::report(&["done"]);
            }
            Err(e) => scan_process::report(&["failed", &e.to_string()]),
        }
        return;
    }
    let classes = bundle::load(Path::new(bundle)).map(|module| module.audio_classes());
    match classes {
        Ok(classes) => {
            for class in classes {
                scan_process::report(&[
                    "class",
                    &class_id_to_hex(&class.id),
                    &class.name,
                    &class.vendor,
                    &class.version,
                    &class.categories,
                ]);
            }
            scan_process::report(&["done"]);
        }
        Err(error) => scan_process::report(&["failed", &error.to_string()]),
    }
}

#[cfg(not(target_os = "macos"))]
fn report_classes(_bundle: &OsStr) {
    scan_process::report(&["failed", "plug-ins are not available on this system yet"]);
}

fn interpret(path: &Path, outcome: Outcome) -> Result<Vec<PluginInfo>, ScanError> {
    let mut plugins = Vec::new();
    for record in &outcome.records {
        let fields: Vec<&str> = record.iter().map(String::as_str).collect();
        match fields[..] {
            [
                kind @ ("class" | "unit"),
                id,
                name,
                vendor,
                version,
                categories,
            ] => {
                let Some(class_id) = class_id_from_hex(id) else {
                    return Err(ScanError::Failed("the scan result is damaged".into()));
                };
                plugins.push(PluginInfo {
                    path: path.to_owned(),
                    id: if kind == "unit" {
                        crate::PluginId::audio_unit(class_id)
                    } else {
                        class_id.into()
                    },
                    clap_id: String::new(),
                    name: name.into(),
                    vendor: vendor.into(),
                    version: version.into(),
                    categories: categories.into(),
                });
            }
            #[cfg(target_os = "macos")]
            ["clap", id, name, vendor, version, categories]
                if crate::clap::bundle::valid_id(id) =>
            {
                plugins.push(PluginInfo {
                    path: path.to_owned(),
                    id: crate::PluginId::clap(id),
                    clap_id: id.into(),
                    name: name.into(),
                    vendor: vendor.into(),
                    version: version.into(),
                    categories: categories.into(),
                })
            }
            ["failed", why] => return Err(ScanError::Failed(why.into())),
            // Crashing or hanging after this point, while the child shuts down,
            // does not make the list wrong.
            ["done"] => return Ok(plugins),
            _ => {}
        }
    }
    Err(match outcome.status {
        None => ScanError::TimedOut,
        Some(status) => ScanError::Crashed(status.to_string()),
    })
}

fn class_id_to_hex(id: &[u8; 16]) -> String {
    format!("{:032x}", u128::from_be_bytes(*id))
}

pub(crate) fn class_id_from_hex(hex: &str) -> Option<[u8; 16]> {
    let id = u128::from_str_radix(hex, 16).ok()?;
    (hex.len() == 32).then(|| id.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    use std::process::ExitStatus;

    const CLASS_ID: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 254, 255];

    fn records(records: &[&[&str]]) -> Vec<Vec<String>> {
        records
            .iter()
            .map(|fields| fields.iter().map(|f| (*f).to_owned()).collect())
            .collect()
    }

    fn class_record() -> Vec<Vec<String>> {
        let id = class_id_to_hex(&CLASS_ID);
        records(&[&["class", &id, "Synth", "Vendor", "1.0", "Instrument"]])
    }

    fn scan(records: Vec<Vec<String>>, status: Option<i32>) -> Result<Vec<PluginInfo>, ScanError> {
        let status = status.map(|raw| ExitStatus::from_raw(raw as _));
        interpret(Path::new("a.vst3"), Outcome { records, status })
    }

    #[test]
    fn class_ids_round_trip() {
        assert_eq!(
            class_id_from_hex(&class_id_to_hex(&CLASS_ID)),
            Some(CLASS_ID)
        );
        assert_eq!(class_id_from_hex("00"), None);
        assert_eq!(class_id_from_hex("xx"), None);
    }

    #[test]
    fn a_complete_list_counts_however_the_child_ended() {
        let complete = [class_record(), records(&[&["done"]])].concat();
        for status in [Some(0), Some(11), None] {
            let plugins = scan(complete.clone(), status).unwrap();
            assert_eq!(plugins.len(), 1);
            assert_eq!(plugins[0].id, CLASS_ID.into());
            assert_eq!(plugins[0].name, "Synth");
        }
    }

    #[test]
    fn an_incomplete_list_is_an_error() {
        assert_eq!(scan(class_record(), None), Err(ScanError::TimedOut));
        assert!(matches!(
            scan(class_record(), Some(11)),
            Err(ScanError::Crashed(how)) if how.contains("11")
        ));
        assert_eq!(
            scan(records(&[&["failed", "no factory"]]), Some(0)),
            Err(ScanError::Failed("no factory".into()))
        );
    }

    /// A folder that is deleted when the test ends.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_bundles_in_nested_folders() {
        let dir = TempDir(env::temp_dir().join(format!("moss-host-{}", process::id())));
        let root = &dir.0;
        // An earlier process with the same number may have left one behind.
        let _ = fs::remove_dir_all(root);
        for folder in [
            "beta.vst3/Contents/inner.vst3",
            "Vendor/Deep/Alpha.VST3",
            "Vendor/gamma.vst3",
            "Empty",
            "Vendor/Z.CLAP",
        ] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("file.vst3"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("Empty/cycle")).unwrap();

        let expected = [
            "Vendor/Deep/Alpha.VST3",
            "beta.vst3",
            "Vendor/gamma.vst3",
            "Vendor/Z.CLAP",
        ];
        assert_eq!(find_bundles(root), expected.map(|p| root.join(p)));
        assert!(find_bundles(&root.join("missing")).is_empty());
    }
}
